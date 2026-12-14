package checker

import (
	"dado/internal/ast"
	"dado/internal/loader"
	"fmt"
	"strings"
)

type Type interface {
	String() string
	typeNode()
}

type PrimKind string

const (
	PrimInt   PrimKind = "int"
	PrimFloat PrimKind = "float"
	PrimBool  PrimKind = "bool"
	PrimStr   PrimKind = "str"
	PrimUnit  PrimKind = "()"
)

type PrimType struct {
	Kind PrimKind
}

func (*PrimType) typeNode()        {}
func (p *PrimType) String() string { return string(p.Kind) }

var (
	TypeInt     = &PrimType{Kind: PrimInt}
	TypeFloat   = &PrimType{Kind: PrimFloat}
	TypeBool    = &PrimType{Kind: PrimBool}
	TypeStr     = &PrimType{Kind: PrimStr}
	TypeUnit    = &PrimType{Kind: PrimUnit}
	TypeInvalid = &InvalidType{}
	TypeUnknown = &UnknownType{} // 仅用于 ok/err/none 分支互推的内部未定占位，不可逃逸
)

type InvalidType struct{}

func (*InvalidType) typeNode()      {}
func (*InvalidType) String() string { return "<invalid>" }

type UnknownType struct{}

func (*UnknownType) typeNode()      {}
func (*UnknownType) String() string { return "<unknown>" }

// TypeParam 表示泛型类型参数（如 T / K / V）
type TypeParam struct {
	Name string
}

func (*TypeParam) typeNode()        {}
func (p *TypeParam) String() string { return p.Name }

type ListType struct {
	Elem Type
}

func (*ListType) typeNode()        {}
func (l *ListType) String() string { return fmt.Sprintf("list[%s]", l.Elem.String()) }

type MapType struct {
	Key Type
	Val Type
}

func (*MapType) typeNode()        {}
func (m *MapType) String() string { return fmt.Sprintf("map[%s, %s]", m.Key.String(), m.Val.String()) }

type FieldType struct {
	Name string
	Type Type
}

type RecordType struct {
	FullName   string // 空表示匿名 rec { ... }
	Area       string
	PackageID  string // 所属库，用于规矩 C 跨库 sealed 隔离
	Sealed     bool
	IsHandle   bool     // 宿主/并发句柄（禁止 == / map 键 / 自动合成 Codec）
	TypeParams []string // 模板类型参数
	TypeArgs   []Type   // 实例化实参
	Fields     []FieldType
}

func (*RecordType) typeNode() {}
func (r *RecordType) String() string {
	if r.FullName != "" {
		if len(r.TypeArgs) > 0 {
			parts := make([]string, len(r.TypeArgs))
			for i, a := range r.TypeArgs {
				parts[i] = a.String()
			}
			return fmt.Sprintf("%s[%s]", r.FullName, strings.Join(parts, ", "))
		}
		if len(r.TypeParams) > 0 {
			return fmt.Sprintf("%s[%s]", r.FullName, strings.Join(r.TypeParams, ", "))
		}
		return r.FullName
	}
	if len(r.Fields) == 0 {
		return "rec {}"
	}
	parts := make([]string, len(r.Fields))
	for i, f := range r.Fields {
		parts[i] = fmt.Sprintf("%s: %s", f.Name, f.Type.String())
	}
	return "rec { " + strings.Join(parts, ", ") + " }"
}

func (r *RecordType) UnitID() ast.UnitID {
	return ast.UnitID{PackageID: r.PackageID, FullName: r.FullName}
}

func (r *RecordType) FieldByName(name string) (FieldType, bool) {
	for _, f := range r.Fields {
		if f.Name == name {
			return f, true
		}
	}
	return FieldType{}, false
}

type EnumVariantType struct {
	Name      string
	Kind      ast.VariantKind
	TupleType Type        // VariantTuple
	Fields    []FieldType // VariantRecord
}

func (v *EnumVariantType) FieldByName(name string) (FieldType, bool) {
	for _, f := range v.Fields {
		if f.Name == name {
			return f, true
		}
	}
	return FieldType{}, false
}

type EnumType struct {
	FullName   string
	Area       string
	PackageID  string
	TypeParams []string
	TypeArgs   []Type
	Variants   []EnumVariantType
}

func (*EnumType) typeNode() {}
func (e *EnumType) String() string {
	if len(e.TypeArgs) > 0 {
		parts := make([]string, len(e.TypeArgs))
		for i, a := range e.TypeArgs {
			parts[i] = a.String()
		}
		return fmt.Sprintf("%s[%s]", e.FullName, strings.Join(parts, ", "))
	}
	if len(e.TypeParams) > 0 {
		return fmt.Sprintf("%s[%s]", e.FullName, strings.Join(e.TypeParams, ", "))
	}
	return e.FullName
}

func (e *EnumType) UnitID() ast.UnitID {
	return ast.UnitID{PackageID: e.PackageID, FullName: e.FullName}
}

func (e *EnumType) VariantByName(v string) (*EnumVariantType, bool) {
	for i := range e.Variants {
		if e.Variants[i].Name == v {
			return &e.Variants[i], true
		}
	}
	return nil, false
}

type ParamType struct {
	Mut        bool
	Name       string
	Type       Type
	HasDefault bool
	IsAuto     bool
}

type FnType struct {
	TypeParams []string // 非空表示泛型包名片或第 3 阶显式 fn[T] 图纸
	Params     []ParamType
	Return     Type
	// 泛型函数体隐含的类型安全约束，在实例化时校验
	EqParams  map[string]bool // 对该类型参数做过 == / !=
	KeyParams map[string]bool // 将该类型参数用作 map 键
	ErrParams map[string]bool // 将该类型参数用作 T ! E 错误类型
}

func (*FnType) typeNode() {}

// Rank3Key 为第 3 阶多态 fn[T] 生成 α-规范化唯一签名键（用于闭世界接口收集）
func Rank3Key(ft *FnType) string {
	if ft == nil || len(ft.TypeParams) == 0 {
		return ""
	}
	m := make(map[string]Type, len(ft.TypeParams))
	normTP := make([]string, len(ft.TypeParams))
	for i, tp := range ft.TypeParams {
		name := fmt.Sprintf("$R3_%d", i)
		normTP[i] = name
		m[tp] = &TypeParam{Name: name}
	}
	normParams := make([]ParamType, len(ft.Params))
	for i, p := range ft.Params {
		normParams[i] = ParamType{
			Mut:  p.Mut,
			Name: p.Name,
			Type: Substitute(p.Type, m),
		}
	}
	norm := &FnType{
		TypeParams: normTP,
		Params:     normParams,
		Return:     Substitute(ft.Return, m),
	}
	return CanonicalTypeKey(norm)
}
func (f *FnType) String() string {
	parts := make([]string, len(f.Params))
	for i, p := range f.Params {
		prefix := ""
		if p.Mut {
			prefix = "mut "
		}
		if p.Name != "" {
			parts[i] = fmt.Sprintf("%s%s: %s", prefix, p.Name, p.Type.String())
		} else {
			parts[i] = fmt.Sprintf("%s%s", prefix, p.Type.String())
		}
	}
	tp := ""
	if len(f.TypeParams) > 0 {
		tp = "[" + strings.Join(f.TypeParams, ", ") + "]"
	}
	return fmt.Sprintf("fn%s(%s) -> %s", tp, strings.Join(parts, ", "), f.Return.String())
}

type OptType struct {
	Inner Type
}

func (*OptType) typeNode()        {}
func (o *OptType) String() string { return o.Inner.String() + "?" }

type ResType struct {
	Ok  Type
	Err Type // 默认为 core.Fail
}

func (*ResType) typeNode() {}
func (r *ResType) String() string {
	if r.Err == nil || IsCoreFail(r.Err) {
		return r.Ok.String() + "!"
	}
	return fmt.Sprintf("%s ! %s", r.Ok.String(), r.Err.String())
}

func IsCoreFail(t Type) bool {
	rec, ok := t.(*RecordType)
	return ok && rec.FullName == "core.Fail" && (rec.PackageID == "" || rec.PackageID == loader.PkgStdlib)
}

// CanonicalTypeKey 生成包含 PackageID 的全局唯一规范类型键（防止跨外部库同名类型键冲突）
func CanonicalTypeKey(t Type) string {
	if t == nil {
		return "<nil>"
	}
	switch x := t.(type) {
	case *PrimType:
		return string(x.Kind)
	case *TypeParam:
		return x.Name
	case *ListType:
		return "list[" + CanonicalTypeKey(x.Elem) + "]"
	case *MapType:
		return "map[" + CanonicalTypeKey(x.Key) + "," + CanonicalTypeKey(x.Val) + "]"
	case *OptType:
		return CanonicalTypeKey(x.Inner) + "?"
	case *ResType:
		return CanonicalTypeKey(x.Ok) + "!" + CanonicalTypeKey(x.Err)
	case *RecordType:
		if x.FullName != "" {
			base := x.UnitID().String()
			if len(x.TypeArgs) > 0 {
				parts := make([]string, len(x.TypeArgs))
				for i, a := range x.TypeArgs {
					parts[i] = CanonicalTypeKey(a)
				}
				return base + "[" + strings.Join(parts, ",") + "]"
			}
			return base
		}
		parts := make([]string, len(x.Fields))
		for i, f := range x.Fields {
			parts[i] = f.Name + ":" + CanonicalTypeKey(f.Type)
		}
		return "rec{" + strings.Join(parts, ",") + "}"
	case *EnumType:
		base := x.UnitID().String()
		if len(x.TypeArgs) > 0 {
			parts := make([]string, len(x.TypeArgs))
			for i, a := range x.TypeArgs {
				parts[i] = CanonicalTypeKey(a)
			}
			return base + "[" + strings.Join(parts, ",") + "]"
		}
		return base
	case *FnType:
		var sb strings.Builder
		sb.WriteString("fn")
		if len(x.TypeParams) > 0 {
			sb.WriteString("[")
			sb.WriteString(strings.Join(x.TypeParams, ","))
			sb.WriteString("]")
		}
		sb.WriteString("(")
		for i, p := range x.Params {
			if i > 0 {
				sb.WriteString(",")
			}
			if p.Mut {
				sb.WriteString("mut ")
			}
			if len(x.Params) >= 2 && p.Name != "" {
				sb.WriteString(p.Name)
				sb.WriteString(":")
			}
			sb.WriteString(CanonicalTypeKey(p.Type))
		}
		sb.WriteString(")->")
		sb.WriteString(CanonicalTypeKey(x.Return))
		return sb.String()
	default:
		return t.String()
	}
}

// FormatTypeWithOrigin 将类型格式化为带来源前缀（<dep>:: 或 main::）的可读文本，用于跨依赖同名类型冲突报错
func FormatTypeWithOrigin(t Type) string {
	if t == nil {
		return "<nil>"
	}
	qualName := func(pkgID, full string) string {
		if dn := loader.DepNameOf(pkgID); dn != "" {
			return dn + "::" + full
		}
		if pkgID == loader.PkgMain {
			return "main::" + full
		}
		return full
	}
	switch x := t.(type) {
	case *ListType:
		return "list[" + FormatTypeWithOrigin(x.Elem) + "]"
	case *MapType:
		return "map[" + FormatTypeWithOrigin(x.Key) + ", " + FormatTypeWithOrigin(x.Val) + "]"
	case *OptType:
		return FormatTypeWithOrigin(x.Inner) + "?"
	case *ResType:
		if IsCoreFail(x.Err) {
			return FormatTypeWithOrigin(x.Ok) + "!"
		}
		return FormatTypeWithOrigin(x.Ok) + " ! " + FormatTypeWithOrigin(x.Err)
	case *RecordType:
		if x.FullName != "" {
			base := qualName(x.PackageID, x.FullName)
			if len(x.TypeArgs) > 0 {
				parts := make([]string, len(x.TypeArgs))
				for i, a := range x.TypeArgs {
					parts[i] = FormatTypeWithOrigin(a)
				}
				return fmt.Sprintf("%s[%s]", base, strings.Join(parts, ", "))
			}
			if len(x.TypeParams) > 0 {
				return fmt.Sprintf("%s[%s]", base, strings.Join(x.TypeParams, ", "))
			}
			return base
		}
		if len(x.Fields) == 0 {
			return "rec {}"
		}
		parts := make([]string, len(x.Fields))
		for i, f := range x.Fields {
			parts[i] = fmt.Sprintf("%s: %s", f.Name, FormatTypeWithOrigin(f.Type))
		}
		return "rec { " + strings.Join(parts, ", ") + " }"
	case *EnumType:
		base := qualName(x.PackageID, x.FullName)
		if len(x.TypeArgs) > 0 {
			parts := make([]string, len(x.TypeArgs))
			for i, a := range x.TypeArgs {
				parts[i] = FormatTypeWithOrigin(a)
			}
			return fmt.Sprintf("%s[%s]", base, strings.Join(parts, ", "))
		}
		if len(x.TypeParams) > 0 {
			return fmt.Sprintf("%s[%s]", base, strings.Join(x.TypeParams, ", "))
		}
		return base
	case *FnType:
		var sb strings.Builder
		sb.WriteString("fn")
		if len(x.TypeParams) > 0 {
			sb.WriteString("[" + strings.Join(x.TypeParams, ", ") + "]")
		}
		sb.WriteString("(")
		for i, p := range x.Params {
			if i > 0 {
				sb.WriteString(", ")
			}
			if p.Mut {
				sb.WriteString("mut ")
			}
			if len(x.Params) >= 2 && p.Name != "" {
				sb.WriteString(p.Name + ": ")
			}
			sb.WriteString(FormatTypeWithOrigin(p.Type))
		}
		sb.WriteString(") -> ")
		sb.WriteString(FormatTypeWithOrigin(x.Return))
		return sb.String()
	default:
		return t.String()
	}
}

// FormatMismatchPair 当两个不兼容类型表面打印名相同时（如跨依赖同名 util.Id），自动补上 <dep>:: / main:: 来源前缀
func FormatMismatchPair(a, b Type) (string, string) {
	if a == nil || b == nil {
		return fmt.Sprint(a), fmt.Sprint(b)
	}
	sa, sb := a.String(), b.String()
	if sa == sb {
		return FormatTypeWithOrigin(a), FormatTypeWithOrigin(b)
	}
	return sa, sb
}

func IsInvalid(t Type) bool {
	if t == nil {
		return true
	}
	_, ok := t.(*InvalidType)
	return ok
}

func IsUnknown(t Type) bool {
	_, ok := t.(*UnknownType)
	return ok
}

func ContainsUnknown(t Type) bool {
	return containsUnknownRec(t, make(map[Type]bool))
}

func containsUnknownRec(t Type, seen map[Type]bool) bool {
	if t == nil || IsInvalid(t) {
		return false
	}
	if IsUnknown(t) {
		return true
	}
	if seen[t] {
		return false
	}
	seen[t] = true
	switch x := t.(type) {
	case *ListType:
		return containsUnknownRec(x.Elem, seen)
	case *MapType:
		return containsUnknownRec(x.Key, seen) || containsUnknownRec(x.Val, seen)
	case *OptType:
		return containsUnknownRec(x.Inner, seen)
	case *ResType:
		return containsUnknownRec(x.Ok, seen) || containsUnknownRec(x.Err, seen)
	case *RecordType:
		for _, a := range x.TypeArgs {
			if containsUnknownRec(a, seen) {
				return true
			}
		}
		for _, f := range x.Fields {
			if containsUnknownRec(f.Type, seen) {
				return true
			}
		}
	case *EnumType:
		for _, a := range x.TypeArgs {
			if containsUnknownRec(a, seen) {
				return true
			}
		}
		for _, v := range x.Variants {
			if v.Kind == ast.VariantTuple && containsUnknownRec(v.TupleType, seen) {
				return true
			}
			for _, f := range v.Fields {
				if containsUnknownRec(f.Type, seen) {
					return true
				}
			}
		}
	case *FnType:
		for _, p := range x.Params {
			if containsUnknownRec(p.Type, seen) {
				return true
			}
		}
		return containsUnknownRec(x.Return, seen)
	}
	return false
}

// Substitute 泛型类型替换（带缓存支持递归泛型类型不死循环）
func Substitute(t Type, mapping map[string]Type) Type {
	if len(mapping) == 0 || t == nil {
		return t
	}
	return substituteRec(t, mapping, make(map[Type]Type))
}

func substituteRec(t Type, mapping map[string]Type, cache map[Type]Type) Type {
	if t == nil || IsInvalid(t) || IsUnknown(t) {
		return t
	}
	if cached, ok := cache[t]; ok {
		return cached
	}
	switch x := t.(type) {
	case *PrimType:
		return x
	case *TypeParam:
		if rep, ok := mapping[x.Name]; ok {
			return rep
		}
		return x
	case *ListType:
		return &ListType{Elem: substituteRec(x.Elem, mapping, cache)}
	case *MapType:
		return &MapType{
			Key: substituteRec(x.Key, mapping, cache),
			Val: substituteRec(x.Val, mapping, cache),
		}
	case *OptType:
		return &OptType{Inner: substituteRec(x.Inner, mapping, cache)}
	case *ResType:
		return &ResType{
			Ok:  substituteRec(x.Ok, mapping, cache),
			Err: substituteRec(x.Err, mapping, cache),
		}
	case *RecordType:
		cp := &RecordType{
			FullName:  x.FullName,
			Area:      x.Area,
			PackageID: x.PackageID,
			Sealed:    x.Sealed,
			IsHandle:  x.IsHandle,
		}
		if len(x.TypeArgs) > 0 {
			cp.TypeArgs = make([]Type, len(x.TypeArgs))
			for i, a := range x.TypeArgs {
				cp.TypeArgs[i] = substituteRec(a, mapping, cache)
			}
		} else if len(x.TypeParams) > 0 {
			allBound := true
			args := make([]Type, len(x.TypeParams))
			for i, name := range x.TypeParams {
				if rep, ok := mapping[name]; ok {
					args[i] = rep
				} else {
					args[i] = &TypeParam{Name: name}
					allBound = false
				}
			}
			cp.TypeArgs = args
			if !allBound {
				cp.TypeParams = x.TypeParams
			}
		}
		cache[t] = cp
		cp.Fields = make([]FieldType, len(x.Fields))
		for i, f := range x.Fields {
			cp.Fields[i] = FieldType{Name: f.Name, Type: substituteRec(f.Type, mapping, cache)}
		}
		return cp
	case *EnumType:
		cp := &EnumType{
			FullName:  x.FullName,
			Area:      x.Area,
			PackageID: x.PackageID,
		}
		if len(x.TypeArgs) > 0 {
			cp.TypeArgs = make([]Type, len(x.TypeArgs))
			for i, a := range x.TypeArgs {
				cp.TypeArgs[i] = substituteRec(a, mapping, cache)
			}
		} else if len(x.TypeParams) > 0 {
			allBound := true
			args := make([]Type, len(x.TypeParams))
			for i, name := range x.TypeParams {
				if rep, ok := mapping[name]; ok {
					args[i] = rep
				} else {
					args[i] = &TypeParam{Name: name}
					allBound = false
				}
			}
			cp.TypeArgs = args
			if !allBound {
				cp.TypeParams = x.TypeParams
			}
		}
		cache[t] = cp
		cp.Variants = make([]EnumVariantType, len(x.Variants))
		for i, v := range x.Variants {
			nv := EnumVariantType{Name: v.Name, Kind: v.Kind}
			if v.Kind == ast.VariantTuple {
				nv.TupleType = substituteRec(v.TupleType, mapping, cache)
			} else if v.Kind == ast.VariantRecord {
				nv.Fields = make([]FieldType, len(v.Fields))
				for j, f := range v.Fields {
					nv.Fields[j] = FieldType{Name: f.Name, Type: substituteRec(f.Type, mapping, cache)}
				}
			}
			cp.Variants[i] = nv
		}
		return cp
	case *FnType:
		// 遮蔽内层 fn[T] 自己声明的同名类型参数，遮蔽时使用独立 subCache 防止与外层缓存串台
		subMap := mapping
		subCache := cache
		if len(x.TypeParams) > 0 {
			subMap = make(map[string]Type, len(mapping))
			shadow := make(map[string]bool, len(x.TypeParams))
			for _, tp := range x.TypeParams {
				shadow[tp] = true
			}
			for k, v := range mapping {
				if !shadow[k] {
					subMap[k] = v
				}
			}
			subCache = make(map[Type]Type)
		}
		cp := &FnType{
			TypeParams: x.TypeParams,
			Params:     make([]ParamType, len(x.Params)),
			Return:     substituteRec(x.Return, subMap, subCache),
			EqParams:   x.EqParams,
			KeyParams:  x.KeyParams,
			ErrParams:  x.ErrParams,
		}
		for i, p := range x.Params {
			cp.Params[i] = ParamType{
				Mut:        p.Mut,
				Name:       p.Name,
				Type:       substituteRec(p.Type, subMap, subCache),
				HasDefault: p.HasDefault,
				IsAuto:     p.IsAuto,
			}
		}
		return cp
	default:
		return t
	}
}

// InstantiateFn 将泛型 FnType 用具体类型实参实例化为无 TypeParams 的具体 FnType
func InstantiateFn(fn *FnType, typeArgs []Type) *FnType {
	mapping := make(map[string]Type, len(fn.TypeParams))
	for i, name := range fn.TypeParams {
		if i < len(typeArgs) {
			mapping[name] = typeArgs[i]
		}
	}
	res := &FnType{
		Params: make([]ParamType, len(fn.Params)),
		Return: Substitute(fn.Return, mapping),
	}
	for i, p := range fn.Params {
		res.Params[i] = ParamType{
			Mut:        p.Mut,
			Name:       p.Name,
			Type:       Substitute(p.Type, mapping),
			HasDefault: p.HasDefault,
			IsAuto:     p.IsAuto,
		}
	}
	return res
}

// UnifyGeneric 根据泛型模板 pattern 与实参类型 actual 自动推导类型参数映射
func UnifyGeneric(pattern, actual Type, typeParamSet map[string]bool, mapping map[string]Type) bool {
	if IsInvalid(pattern) || IsInvalid(actual) || IsUnknown(actual) {
		return true
	}
	switch p := pattern.(type) {
	case *TypeParam:
		if typeParamSet[p.Name] {
			if existing, ok := mapping[p.Name]; ok {
				merged, ok := UnifyBranchTypes(existing, actual)
				if !ok {
					return false
				}
				mapping[p.Name] = merged
				return true
			}
			mapping[p.Name] = actual
			return true
		}
		ap, ok := actual.(*TypeParam)
		return ok && p.Name == ap.Name
	case *ListType:
		a, ok := actual.(*ListType)
		return ok && UnifyGeneric(p.Elem, a.Elem, typeParamSet, mapping)
	case *MapType:
		a, ok := actual.(*MapType)
		return ok && UnifyGeneric(p.Key, a.Key, typeParamSet, mapping) && UnifyGeneric(p.Val, a.Val, typeParamSet, mapping)
	case *OptType:
		a, ok := actual.(*OptType)
		return ok && UnifyGeneric(p.Inner, a.Inner, typeParamSet, mapping)
	case *ResType:
		a, ok := actual.(*ResType)
		return ok && UnifyGeneric(p.Ok, a.Ok, typeParamSet, mapping) && UnifyGeneric(p.Err, a.Err, typeParamSet, mapping)
	case *RecordType:
		a, ok := actual.(*RecordType)
		if !ok {
			return false
		}
		if p.FullName != "" || a.FullName != "" {
			if p.FullName != a.FullName || p.PackageID != a.PackageID || len(p.TypeArgs) != len(a.TypeArgs) {
				return false
			}
			for i := range p.TypeArgs {
				if !UnifyGeneric(p.TypeArgs[i], a.TypeArgs[i], typeParamSet, mapping) {
					return false
				}
			}
			return true
		}
		if len(p.Fields) != len(a.Fields) {
			return false
		}
		for _, pf := range p.Fields {
			af, exists := a.FieldByName(pf.Name)
			if !exists || !UnifyGeneric(pf.Type, af.Type, typeParamSet, mapping) {
				return false
			}
		}
		return true
	case *EnumType:
		a, ok := actual.(*EnumType)
		if !ok || p.FullName != a.FullName || p.PackageID != a.PackageID || len(p.TypeArgs) != len(a.TypeArgs) {
			return false
		}
		for i := range p.TypeArgs {
			if !UnifyGeneric(p.TypeArgs[i], a.TypeArgs[i], typeParamSet, mapping) {
				return false
			}
		}
		return true
	case *FnType:
		a, ok := actual.(*FnType)
		if !ok || len(p.Params) != len(a.Params) || len(p.TypeParams) != len(a.TypeParams) {
			return false
		}
		for i := range p.Params {
			if p.Params[i].Mut != a.Params[i].Mut {
				return false
			}
			if !UnifyGeneric(p.Params[i].Type, a.Params[i].Type, typeParamSet, mapping) {
				return false
			}
		}
		return UnifyGeneric(p.Return, a.Return, typeParamSet, mapping)
	default:
		return TypesEqual(pattern, actual)
	}
}

// UnifyBranchTypes 在 if/match 无 expected 时合并两个分支类型
func UnifyBranchTypes(a, b Type) (Type, bool) {
	if IsInvalid(a) {
		return b, true
	}
	if IsInvalid(b) {
		return a, true
	}
	if IsUnknown(a) {
		return b, true
	}
	if IsUnknown(b) {
		return a, true
	}
	switch x := a.(type) {
	case *OptType:
		y, ok := b.(*OptType)
		if !ok {
			return nil, false
		}
		inner, ok := UnifyBranchTypes(x.Inner, y.Inner)
		if !ok {
			return nil, false
		}
		return &OptType{Inner: inner}, true
	case *ResType:
		y, ok := b.(*ResType)
		if !ok {
			return nil, false
		}
		okT, ok1 := UnifyBranchTypes(x.Ok, y.Ok)
		errT, ok2 := UnifyBranchTypes(x.Err, y.Err)
		if !ok1 || !ok2 {
			return nil, false
		}
		return &ResType{Ok: okT, Err: errT}, true
	case *ListType:
		y, ok := b.(*ListType)
		if !ok {
			return nil, false
		}
		el, ok := UnifyBranchTypes(x.Elem, y.Elem)
		if !ok {
			return nil, false
		}
		return &ListType{Elem: el}, true
	case *MapType:
		y, ok := b.(*MapType)
		if !ok {
			return nil, false
		}
		k, ok1 := UnifyBranchTypes(x.Key, y.Key)
		v, ok2 := UnifyBranchTypes(x.Val, y.Val)
		if !ok1 || !ok2 {
			return nil, false
		}
		return &MapType{Key: k, Val: v}, true
	default:
		if TypesEqual(a, b) {
			return a, true
		}
		return nil, false
	}
}

// TypesEqual 严格类型等价判断（支持第 3 阶 fn[T] α-等价防变量捕获；校验泛型约束一致；2+ 参数 FnType 校验参数名；mut 纳入身份）
func TypesEqual(a, b Type) bool {
	return typesEqualRec(a, b, 0)
}

func typesEqualRec(a, b Type, alphaDepth int) bool {
	if a == b {
		return true
	}
	if IsInvalid(a) || IsInvalid(b) {
		return true
	}
	switch x := a.(type) {
	case *PrimType:
		y, ok := b.(*PrimType)
		return ok && x.Kind == y.Kind
	case *TypeParam:
		y, ok := b.(*TypeParam)
		return ok && x.Name == y.Name
	case *ListType:
		y, ok := b.(*ListType)
		return ok && typesEqualRec(x.Elem, y.Elem, alphaDepth)
	case *MapType:
		y, ok := b.(*MapType)
		return ok && typesEqualRec(x.Key, y.Key, alphaDepth) && typesEqualRec(x.Val, y.Val, alphaDepth)
	case *EnumType:
		y, ok := b.(*EnumType)
		if !ok || x.FullName != y.FullName || x.PackageID != y.PackageID {
			return false
		}
		if len(x.TypeArgs) != len(y.TypeArgs) {
			return false
		}
		for i := range x.TypeArgs {
			if !typesEqualRec(x.TypeArgs[i], y.TypeArgs[i], alphaDepth) {
				return false
			}
		}
		return true
	case *RecordType:
		y, ok := b.(*RecordType)
		if !ok {
			return false
		}
		if x.FullName != "" || y.FullName != "" {
			if x.FullName != y.FullName || x.PackageID != y.PackageID || len(x.TypeArgs) != len(y.TypeArgs) {
				return false
			}
			for i := range x.TypeArgs {
				if !typesEqualRec(x.TypeArgs[i], y.TypeArgs[i], alphaDepth) {
					return false
				}
			}
			return true
		}
		if len(x.Fields) != len(y.Fields) {
			return false
		}
		for _, xf := range x.Fields {
			yf, exists := y.FieldByName(xf.Name)
			if !exists || !typesEqualRec(xf.Type, yf.Type, alphaDepth) {
				return false
			}
		}
		return true
	case *OptType:
		y, ok := b.(*OptType)
		return ok && typesEqualRec(x.Inner, y.Inner, alphaDepth)
	case *ResType:
		y, ok := b.(*ResType)
		return ok && typesEqualRec(x.Ok, y.Ok, alphaDepth) && typesEqualRec(x.Err, y.Err, alphaDepth)
	case *FnType:
		y, ok := b.(*FnType)
		if !ok || len(x.Params) != len(y.Params) || len(x.TypeParams) != len(y.TypeParams) {
			return false
		}
		xCmp, yCmp := x, y
		if len(x.TypeParams) > 0 {
			// 校验多态函数双方泛型安全约束兼容（防止通过第 3 阶 fn[T] 抹掉 Eq/Key/Err 约束）
			for i := range x.TypeParams {
				xn, yn := x.TypeParams[i], y.TypeParams[i]
				if x.EqParams[xn] != y.EqParams[yn] || x.KeyParams[xn] != y.KeyParams[yn] || x.ErrParams[xn] != y.ErrParams[yn] {
					return false
				}
			}
			// 双方同时重命名为互不冲突的新鲜名称，杜绝自由变量捕获
			xRen := make(map[string]Type, len(x.TypeParams))
			yRen := make(map[string]Type, len(y.TypeParams))
			freshNames := make([]string, len(x.TypeParams))
			for i := range x.TypeParams {
				fn := fmt.Sprintf("#alpha_%d_%d", alphaDepth, i)
				freshNames[i] = fn
				xRen[x.TypeParams[i]] = &TypeParam{Name: fn}
				yRen[y.TypeParams[i]] = &TypeParam{Name: fn}
			}
			xCmp = &FnType{
				TypeParams: freshNames,
				Params:     make([]ParamType, len(x.Params)),
				Return:     Substitute(x.Return, xRen),
			}
			for i, p := range x.Params {
				xCmp.Params[i] = ParamType{Mut: p.Mut, Name: p.Name, Type: Substitute(p.Type, xRen), HasDefault: p.HasDefault}
			}
			yCmp = &FnType{
				TypeParams: freshNames,
				Params:     make([]ParamType, len(y.Params)),
				Return:     Substitute(y.Return, yRen),
			}
			for i, p := range y.Params {
				yCmp.Params[i] = ParamType{Mut: p.Mut, Name: p.Name, Type: Substitute(p.Type, yRen), HasDefault: p.HasDefault}
			}
			alphaDepth++
		}
		checkNames := len(xCmp.Params) >= 2
		for i := range xCmp.Params {
			if xCmp.Params[i].Mut != yCmp.Params[i].Mut {
				return false
			}
			if checkNames && xCmp.Params[i].Name != yCmp.Params[i].Name {
				return false
			}
			if !typesEqualRec(xCmp.Params[i].Type, yCmp.Params[i].Type, alphaDepth) {
				return false
			}
		}
		return typesEqualRec(xCmp.Return, yCmp.Return, alphaDepth)
	default:
		return false
	}
}

// IsAssignable 严格类型匹配：零隐式转换、零隐式 T -> T? 自动套壳；仅允许未定占位（none/ok/err）收敛
func IsAssignable(expected, actual Type) bool {
	if IsInvalid(expected) || IsInvalid(actual) {
		return true
	}
	if IsUnknown(actual) || IsUnknown(expected) {
		return true
	}
	if eo, ok := expected.(*OptType); ok {
		if ao, ok := actual.(*OptType); ok {
			return IsAssignable(eo.Inner, ao.Inner)
		}
		return false
	}
	if er, ok := expected.(*ResType); ok {
		if ar, ok := actual.(*ResType); ok {
			return IsAssignable(er.Ok, ar.Ok) && IsAssignable(er.Err, ar.Err)
		}
		return false
	}
	return TypesEqual(expected, actual)
}

// IsMapKeyAllowed 允许 int / bool / str / 无不可键载荷的 enum 作 map 键，禁止 float / fn / 句柄
func IsMapKeyAllowed(t Type) bool {
	return isMapKeyAllowedRec(t, make(map[Type]bool))
}

func isMapKeyAllowedRec(t Type, seen map[Type]bool) bool {
	if IsInvalid(t) {
		return true
	}
	if seen[t] {
		return true
	}
	seen[t] = true
	switch x := t.(type) {
	case *TypeParam:
		// 泛型体内放行，由 KeyParams 在调用实例化时校验具体类型
		return true
	case *PrimType:
		return x.Kind == PrimInt || x.Kind == PrimBool || x.Kind == PrimStr
	case *RecordType:
		if x.IsHandle {
			return false
		}
		if x.PackageID == loader.PkgStdlib && x.FullName == "bytes.Bytes" {
			return true
		}
		for _, f := range x.Fields {
			if !isMapKeyAllowedRec(f.Type, seen) {
				return false
			}
		}
		return true
	case *EnumType:
		for _, v := range x.Variants {
			if v.Kind == ast.VariantTuple && !isMapKeyAllowedRec(v.TupleType, seen) {
				return false
			}
			for _, f := range v.Fields {
				if !isMapKeyAllowedRec(f.Type, seen) {
					return false
				}
			}
		}
		return true
	default:
		return false
	}
}

// IsEquatable 递归检查类型是否允许 == / !=（禁止 fn 及含 fn 的复合类型）
func IsEquatable(t Type) bool {
	return isEquatableRec(t, make(map[Type]bool))
}

func isEquatableRec(t Type, seen map[Type]bool) bool {
	if IsInvalid(t) {
		return true
	}
	if seen[t] {
		return true
	}
	seen[t] = true
	switch x := t.(type) {
	case *PrimType, *TypeParam:
		return true
	case *FnType:
		return false
	case *ListType:
		return isEquatableRec(x.Elem, seen)
	case *MapType:
		return isEquatableRec(x.Key, seen) && isEquatableRec(x.Val, seen)
	case *OptType:
		return isEquatableRec(x.Inner, seen)
	case *ResType:
		return isEquatableRec(x.Ok, seen) && isEquatableRec(x.Err, seen)
	case *RecordType:
		if x.IsHandle {
			return false
		}
		for _, f := range x.Fields {
			if !isEquatableRec(f.Type, seen) {
				return false
			}
		}
		return true
	case *EnumType:
		for _, v := range x.Variants {
			if v.Kind == ast.VariantTuple && !isEquatableRec(v.TupleType, seen) {
				return false
			}
			for _, f := range v.Fields {
				if !isEquatableRec(f.Type, seen) {
					return false
				}
			}
		}
		return true
	default:
		return false
	}
}

// IsValidErrType 规范 4.2：T ! E 禁止基本类型或匿名/函数类型，仅允许具名 enum/record（或泛型体内 TypeParam）
func IsValidErrType(t Type) bool {
	if IsInvalid(t) {
		return true
	}
	switch x := t.(type) {
	case *TypeParam:
		return true
	case *EnumType:
		return x.FullName != ""
	case *RecordType:
		return x.FullName != ""
	default:
		return false
	}
}
