package runtime

import (
	"dado/internal/ast"
	"dado/internal/checker"
	"dado/internal/loader"
	"fmt"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"unicode/utf8"
)

type Value interface {
	String() string
	valNode()
}

type IntVal struct{ V int64 }

func (*IntVal) valNode()         {}
func (v *IntVal) String() string { return strconv.FormatInt(v.V, 10) }

type FloatVal struct{ V float64 }

func (*FloatVal) valNode()         {}
func (v *FloatVal) String() string { return strconv.FormatFloat(v.V, 'g', -1, 64) }

type BoolVal struct{ V bool }

func (*BoolVal) valNode()         {}
func (v *BoolVal) String() string { return strconv.FormatBool(v.V) }

type StrVal struct {
	V          string
	asciiState atomic.Int32 // 0: 未知，1: 纯 ASCII，2: 含非 ASCII 字节（单调缓存，-race 安全）
	runesOnce  sync.Once    // 仅非 ASCII 字符串被按字符索引时惰性缓存 rune 切片，避免 O(N²) 重复扫描
	runes      []rune
}

func (v *StrVal) getRunes() []rune {
	v.runesOnce.Do(func() {
		v.runes = []rune(v.V)
	})
	return v.runes
}

func (*StrVal) valNode()         {}
func (v *StrVal) String() string { return v.V }

func (v *StrVal) isASCII() bool {
	if st := v.asciiState.Load(); st != 0 {
		return st == 1
	}
	for i := 0; i < len(v.V); i++ {
		if v.V[i] >= utf8.RuneSelf {
			v.asciiState.Store(2)
			return false
		}
	}
	v.asciiState.Store(1)
	return true
}

type UnitVal struct{}

func (*UnitVal) valNode()         {}
func (v *UnitVal) String() string { return "()" }

var Unit = &UnitVal{}

// EnumVal 支持 0 数据纯标签、1 数据圆括号与 2+ 数据具名花括号变体
type EnumVal struct {
	PackageID string
	TypeName  string
	Variant   string
	Kind      ast.VariantKind
	TupleVal  Value            // VariantTuple
	Order     []string         // VariantRecord
	Fields    map[string]Value // VariantRecord
}

func (*EnumVal) valNode() {}
func (v *EnumVal) String() string {
	base := v.TypeName + "." + v.Variant
	switch v.Kind {
	case ast.VariantTuple:
		return fmt.Sprintf("%s(%s)", base, formatVal(v.TupleVal))
	case ast.VariantRecord:
		if len(v.Order) == 0 {
			return base + " {}"
		}
		parts := make([]string, 0, len(v.Order))
		for _, k := range v.Order {
			parts = append(parts, fmt.Sprintf("%s: %s", k, formatVal(v.Fields[k])))
		}
		return fmt.Sprintf("%s { %s }", base, strings.Join(parts, ", "))
	default:
		return base
	}
}

type OptVal struct {
	IsSome bool
	Val    Value
}

func (*OptVal) valNode() {}
func (v *OptVal) String() string {
	if !v.IsSome {
		return "none"
	}
	return fmt.Sprintf("some(%s)", formatVal(v.Val))
}

type ResVal struct {
	IsOk  bool
	Val   Value
	Trace *ErrTrace // 隐藏不可变夹层（ok 路径恒为 nil；== / Codec / match 忽略）
}

func (*ResVal) valNode() {}
func (v *ResVal) String() string {
	if v.IsOk {
		return fmt.Sprintf("ok(%s)", formatVal(v.Val))
	}
	return fmt.Sprintf("err(%s)", formatVal(v.Val))
}

type ListVal struct {
	Elems  []Value
	shared atomic.Bool // 单调原子标记：false -> true 永不回退，支撑线程安全写时拷贝 COW（规范 6.1）
}

func (*ListVal) valNode() {}
func (v *ListVal) String() string {
	if len(v.Elems) == 0 {
		return "list {}"
	}
	parts := make([]string, len(v.Elems))
	for i, e := range v.Elems {
		parts[i] = formatVal(e)
	}
	return "list { " + strings.Join(parts, ", ") + " }"
}

type MapEntryVal struct {
	Key Value
	Val Value
}

// MapVal 保持严格插入顺序遍历（宪法 4.3），并为 str/int 键维护内部哈希快路径索引（次中层规范 3.1）
type MapVal struct {
	Entries []MapEntryVal
	strIdx  map[string]int
	intIdx  map[int64]int
	shared  atomic.Bool // 单调原子标记：false -> true 永不回退（规范 6.1）
}

// NewMapVal 从已有条目构建 MapVal 并预热 str/int 键哈希索引（适用于不可变/冻结前一次性构造）
func NewMapVal(entries []MapEntryVal) *MapVal {
	mv := &MapVal{Entries: entries}
	if len(entries) > 0 {
		switch entries[0].Key.(type) {
		case *StrVal:
			mv.strIdx = make(map[string]int, len(entries))
			for i, e := range entries {
				if s, ok := e.Key.(*StrVal); ok {
					mv.strIdx[s.V] = i
				}
			}
		case *IntVal:
			mv.intIdx = make(map[int64]int, len(entries))
			for i, e := range entries {
				if n, ok := e.Key.(*IntVal); ok {
					mv.intIdx[n.V] = i
				}
			}
		}
	}
	return mv
}

func (*MapVal) valNode() {}
func (v *MapVal) String() string {
	if len(v.Entries) == 0 {
		return "map {}"
	}
	parts := make([]string, len(v.Entries))
	for i, e := range v.Entries {
		parts[i] = fmt.Sprintf("%s: %s", formatVal(e.Key), formatVal(e.Val))
	}
	return "map { " + strings.Join(parts, ", ") + " }"
}

func (m *MapVal) Get(key Value) (Value, bool) {
	if s, ok := key.(*StrVal); ok && m.strIdx != nil {
		if idx, exists := m.strIdx[s.V]; exists {
			return m.Entries[idx].Val, true
		}
		return nil, false
	}
	if n, ok := key.(*IntVal); ok && m.intIdx != nil {
		if idx, exists := m.intIdx[n.V]; exists {
			return m.Entries[idx].Val, true
		}
		return nil, false
	}
	for _, e := range m.Entries {
		if Equal(e.Key, key) {
			return e.Val, true
		}
	}
	return nil, false
}

func (m *MapVal) shallowClone() *MapVal {
	cp := make([]MapEntryVal, len(m.Entries))
	copy(cp, m.Entries)
	out := &MapVal{Entries: cp}
	if m.strIdx != nil {
		idx := make(map[string]int, len(m.strIdx))
		for k, v := range m.strIdx {
			idx[k] = v
		}
		out.strIdx = idx
	}
	if m.intIdx != nil {
		idx := make(map[int64]int, len(m.intIdx))
		for k, v := range m.intIdx {
			idx[k] = v
		}
		out.intIdx = idx
	}
	return out
}

func (m *MapVal) Set(key, val Value) {
	fk := Freeze(key)
	fv := Freeze(val)
	if s, ok := fk.(*StrVal); ok {
		if m.strIdx == nil {
			m.strIdx = make(map[string]int, len(m.Entries)+1)
			for i, e := range m.Entries {
				if es, ok2 := e.Key.(*StrVal); ok2 {
					m.strIdx[es.V] = i
				}
			}
		}
		if idx, exists := m.strIdx[s.V]; exists {
			m.Entries[idx].Val = fv
			return
		}
		m.strIdx[s.V] = len(m.Entries)
		m.Entries = append(m.Entries, MapEntryVal{Key: fk, Val: fv})
		return
	}
	if n, ok := fk.(*IntVal); ok {
		if m.intIdx == nil {
			m.intIdx = make(map[int64]int, len(m.Entries)+1)
			for i, e := range m.Entries {
				if en, ok2 := e.Key.(*IntVal); ok2 {
					m.intIdx[en.V] = i
				}
			}
		}
		if idx, exists := m.intIdx[n.V]; exists {
			m.Entries[idx].Val = fv
			return
		}
		m.intIdx[n.V] = len(m.Entries)
		m.Entries = append(m.Entries, MapEntryVal{Key: fk, Val: fv})
		return
	}
	for i, e := range m.Entries {
		if Equal(e.Key, fk) {
			m.Entries[i].Val = fv
			return
		}
	}
	m.Entries = append(m.Entries, MapEntryVal{Key: fk, Val: fv})
}

func (m *MapVal) Delete(key Value) {
	idx := -1
	if s, ok := key.(*StrVal); ok && m.strIdx != nil {
		var exists bool
		idx, exists = m.strIdx[s.V]
		if !exists {
			return
		}
		delete(m.strIdx, s.V)
	} else if n, ok := key.(*IntVal); ok && m.intIdx != nil {
		var exists bool
		idx, exists = m.intIdx[n.V]
		if !exists {
			return
		}
		delete(m.intIdx, n.V)
	} else {
		for i, e := range m.Entries {
			if Equal(e.Key, key) {
				idx = i
				break
			}
		}
		if idx < 0 {
			return
		}
	}
	copy(m.Entries[idx:], m.Entries[idx+1:])
	m.Entries[len(m.Entries)-1] = MapEntryVal{}
	m.Entries = m.Entries[:len(m.Entries)-1]
	if m.strIdx != nil {
		for j := idx; j < len(m.Entries); j++ {
			if es, ok := m.Entries[j].Key.(*StrVal); ok {
				m.strIdx[es.V] = j
			}
		}
	}
	if m.intIdx != nil {
		for j := idx; j < len(m.Entries); j++ {
			if en, ok := m.Entries[j].Key.(*IntVal); ok {
				m.intIdx[en.V] = j
			}
		}
	}
}

type RecordVal struct {
	PackageID string // 具名记录所属 PackageID（匿名 rec 为空）
	TypeName  string // 空表示匿名 rec { ... }
	Order     []string
	Fields    map[string]Value
	shared    atomic.Bool // 单调原子标记：false -> true 永不回退（规范 6.1）
}

func (r *RecordVal) shallowClone() *RecordVal {
	fields := make(map[string]Value, len(r.Fields))
	for k, v := range r.Fields {
		fields[k] = v
	}
	return &RecordVal{PackageID: r.PackageID, TypeName: r.TypeName, Order: r.Order, Fields: fields}
}

func (*RecordVal) valNode() {}
func (v *RecordVal) String() string {
	parts := make([]string, 0, len(v.Order))
	for _, name := range v.Order {
		parts = append(parts, fmt.Sprintf("%s: %s", name, formatVal(v.Fields[name])))
	}
	if v.TypeName != "" {
		if len(parts) == 0 {
			return v.TypeName + " {}"
		}
		return fmt.Sprintf("%s { %s }", v.TypeName, strings.Join(parts, ", "))
	}
	if len(parts) == 0 {
		return "rec {}"
	}
	return fmt.Sprintf("rec { %s }", strings.Join(parts, ", "))
}

// AdaptedFnVal 表示带尾部默认/= auto 参数的 pack/bridge 单向适配为少参 fn 名片后的运行时包装器（规范 3.3）
type AdaptedFnVal struct {
	Target     *ast.Unit        // 被适配的目标 pack / bridge
	KeptParams []string         // 保留的前 k 个目标真实形参名（支持 1 参别名重映射）
	AutoVals   map[string]Value // 在适配点捕获的尾部 = auto 转接头快照
	TypeArgs   []checker.Type   // 适配点解析并替换后的泛型类型实参
}

// FnVal 统一表示顶层 pack/bridge/app 名片、匿名闭包、1 数据枚举变体构造器、适配名片或编译器合成原生函数（core.Codec）
type FnVal struct {
	UnitName      string
	Unit          *ast.Unit
	Lit           *ast.FnLit
	Closure       *Env
	PackageID     string                  // 匿名闭包定义所在的包 ID（用于标准库回调内精确回溯调用栈）
	EnclosingUnit *ast.Unit               // 匿名闭包所在外层单元（用于 ? 错误传播链记录单元名）
	TypeSub       map[string]checker.Type // 闭包捕获的外层泛型类型参数替换表
	BoundTypeArgs []checker.Type          // GenericInstExpr 显式绑定的泛型类型实参
	VariantPkgID  string                  // 1 数据枚举变体所属包 ID
	VariantEnum   string                  // 非空表示 1 数据枚举变体构造器（如 pay.Status.Failed）
	VariantName   string
	NativeName    string
	Native        func(rt *Runtime, arg Value) (Value, error)
	Adapted       *AdaptedFnVal
}

func (*FnVal) valNode() {}
func (v *FnVal) String() string {
	if v.Adapted != nil {
		return "<adapted " + v.Adapted.Target.FullName() + ">"
	}
	if v.UnitName != "" {
		return "<pack " + v.UnitName + ">"
	}
	if v.VariantEnum != "" {
		return "<variant " + v.VariantEnum + "." + v.VariantName + ">"
	}
	if v.NativeName != "" {
		return "<codec " + v.NativeName + ">"
	}
	return "<fn>"
}

// HandleVal 表示宿主/并发句柄（按句柄语义传递，不深拷贝，用于门口句柄标签安检与 M4 并发原语）
type HandleVal struct {
	PackageID string
	TypeName  string
	ID        string
	Data      any
}

func (*HandleVal) valNode()         {}
func (v *HandleVal) String() string { return fmt.Sprintf("<handle %s#%s>", v.TypeName, v.ID) }

// HostOverflowIntVal 仅用于测试外部宿主返回超出 64 位有符号整数范围时的门口安检拦截
type HostOverflowIntVal struct {
	Raw string
}

func (*HostOverflowIntVal) valNode()         {}
func (v *HostOverflowIntVal) String() string { return v.Raw }

func formatVal(v Value) string {
	if s, ok := v.(*StrVal); ok {
		return strconv.Quote(s.V)
	}
	if v == nil {
		return "<nil>"
	}
	return v.String()
}

// Freeze 单调标记容器及其可达子容器为共享只读（false -> true 永不回退），遇已冻结节点立即止步（规范 6.1）
func Freeze(v Value) Value {
	if v == nil {
		return nil
	}
	switch x := v.(type) {
	case *ListVal:
		if x.shared.Load() {
			return x
		}
		for _, el := range x.Elems {
			Freeze(el)
		}
		x.shared.Store(true)
	case *MapVal:
		if x.shared.Load() {
			return x
		}
		for _, en := range x.Entries {
			Freeze(en.Key)
			Freeze(en.Val)
		}
		x.shared.Store(true)
	case *RecordVal:
		if x.shared.Load() {
			return x
		}
		for _, fv := range x.Fields {
			Freeze(fv)
		}
		x.shared.Store(true)
	case *EnumVal:
		if x.Kind == ast.VariantTuple {
			Freeze(x.TupleVal)
		} else if x.Kind == ast.VariantRecord {
			for _, fv := range x.Fields {
				Freeze(fv)
			}
		}
	case *OptVal:
		if x.IsSome {
			Freeze(x.Val)
		}
	case *ResVal:
		Freeze(x.Val)
	}
	return v
}

// Clone 递归深拷贝值，彻底贯彻值语义防串台底线（宪法 3.2）
func Clone(v Value) Value {
	if v == nil {
		return nil
	}
	switch x := v.(type) {
	case *IntVal:
		return &IntVal{V: x.V}
	case *FloatVal:
		return &FloatVal{V: x.V}
	case *BoolVal:
		return &BoolVal{V: x.V}
	case *StrVal:
		return &StrVal{V: x.V}
	case *UnitVal:
		return Unit
	case *EnumVal:
		cp := &EnumVal{PackageID: x.PackageID, TypeName: x.TypeName, Variant: x.Variant, Kind: x.Kind}
		if x.Kind == ast.VariantTuple {
			cp.TupleVal = Clone(x.TupleVal)
		} else if x.Kind == ast.VariantRecord {
			cp.Order = make([]string, len(x.Order))
			copy(cp.Order, x.Order)
			cp.Fields = make(map[string]Value, len(x.Fields))
			for k, fv := range x.Fields {
				cp.Fields[k] = Clone(fv)
			}
		}
		return cp
	case *OptVal:
		if !x.IsSome {
			return &OptVal{IsSome: false}
		}
		return &OptVal{IsSome: true, Val: Clone(x.Val)}
	case *ResVal:
		return &ResVal{IsOk: x.IsOk, Val: Clone(x.Val), Trace: x.Trace}
	case *ListVal:
		cp := make([]Value, len(x.Elems))
		for i, e := range x.Elems {
			cp[i] = Clone(e)
		}
		return &ListVal{Elems: cp}
	case *MapVal:
		cp := make([]MapEntryVal, len(x.Entries))
		for i, e := range x.Entries {
			cp[i] = MapEntryVal{Key: Clone(e.Key), Val: Clone(e.Val)}
		}
		return NewMapVal(cp)
	case *RecordVal:
		order := make([]string, len(x.Order))
		copy(order, x.Order)
		fields := make(map[string]Value, len(x.Fields))
		for k, fv := range x.Fields {
			fields[k] = Clone(fv)
		}
		return &RecordVal{PackageID: x.PackageID, TypeName: x.TypeName, Order: order, Fields: fields}
	case *FnVal:
		return x
	default:
		return v
	}
}

// Equal 永远按内容深度比较（宪法 4.3）
func Equal(a, b Value) bool {
	if a == nil || b == nil {
		return a == b
	}
	switch x := a.(type) {
	case *IntVal:
		y, ok := b.(*IntVal)
		return ok && x.V == y.V
	case *FloatVal:
		y, ok := b.(*FloatVal)
		return ok && x.V == y.V
	case *BoolVal:
		y, ok := b.(*BoolVal)
		return ok && x.V == y.V
	case *StrVal:
		y, ok := b.(*StrVal)
		return ok && x.V == y.V
	case *UnitVal:
		_, ok := b.(*UnitVal)
		return ok
	case *EnumVal:
		y, ok := b.(*EnumVal)
		if !ok || x.TypeName != y.TypeName || x.PackageID != y.PackageID || x.Variant != y.Variant || x.Kind != y.Kind {
			return false
		}
		switch x.Kind {
		case ast.VariantTuple:
			return Equal(x.TupleVal, y.TupleVal)
		case ast.VariantRecord:
			if len(x.Fields) != len(y.Fields) {
				return false
			}
			for k, xv := range x.Fields {
				yv, exists := y.Fields[k]
				if !exists || !Equal(xv, yv) {
					return false
				}
			}
		}
		return true
	case *OptVal:
		y, ok := b.(*OptVal)
		if !ok || x.IsSome != y.IsSome {
			return false
		}
		if !x.IsSome {
			return true
		}
		return Equal(x.Val, y.Val)
	case *ResVal:
		y, ok := b.(*ResVal)
		return ok && x.IsOk == y.IsOk && Equal(x.Val, y.Val)
	case *ListVal:
		y, ok := b.(*ListVal)
		if !ok || len(x.Elems) != len(y.Elems) {
			return false
		}
		for i := range x.Elems {
			if !Equal(x.Elems[i], y.Elems[i]) {
				return false
			}
		}
		return true
	case *MapVal:
		y, ok := b.(*MapVal)
		if !ok || len(x.Entries) != len(y.Entries) {
			return false
		}
		for _, xe := range x.Entries {
			yv, exists := y.Get(xe.Key)
			if !exists || !Equal(xe.Val, yv) {
				return false
			}
		}
		return true
	case *RecordVal:
		y, ok := b.(*RecordVal)
		if !ok || x.TypeName != y.TypeName || (x.TypeName != "" && x.PackageID != y.PackageID) || len(x.Fields) != len(y.Fields) {
			return false
		}
		for k, xv := range x.Fields {
			yv, exists := y.Fields[k]
			if !exists || !Equal(xv, yv) {
				return false
			}
		}
		return true
	default:
		return false
	}
}

func MakeCoreFail(code, msg string, cause Value) *RecordVal {
	cOpt := &OptVal{IsSome: false}
	if cause != nil {
		if o, ok := cause.(*OptVal); ok {
			cOpt = Freeze(o).(*OptVal)
		} else {
			cOpt = &OptVal{IsSome: true, Val: Freeze(cause)}
		}
	}
	return &RecordVal{
		PackageID: loader.PkgStdlib,
		TypeName:  "core.Fail",
		Order:     []string{"code", "msg", "cause"},
		Fields: map[string]Value{
			"code":  &StrVal{V: code},
			"msg":   &StrVal{V: msg},
			"cause": cOpt,
		},
	}
}
