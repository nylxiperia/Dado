package irbuild

import (
	"dado/internal/ast"
	"dado/internal/checker"
	"dado/internal/loader"
	"fmt"
	"sort"
)

// ---------- Go 侧 IR 结构定义（与 internal/compiler_go/src/ir/*.dado 1:1 精确同构） ----------

type TypeRef struct {
	Kind        string // Int, Float, Bool, Str, Unit, Bytes, CoreFail, ExecResult, OpenMode, SendStatus, RecvStatus, TypeParam, List, Map, Opt, Res, Named, AnonRec, Handle, Fn, Rank3
	Name        string // TypeParam / Rank3 go_name
	GoName      string // Named / AnonRec go_name
	HandleKind  string // TaskGroup, TaskJob, SyncBox, SyncChan, SyncCase, FSFile
	NeedsFreeze bool
	Inner       *TypeRef
	KeyTy       *TypeRef
	ValTy       *TypeRef
	OkTy        *TypeRef
	ErrTy       *TypeRef
	TypeArgs    []TypeRef
	FnParams    []FnParam
	FnRet       *TypeRef
}

type FnParam struct {
	IsMut bool
	Ty    TypeRef
}

type FieldDecl struct {
	Name        string
	GoName      string
	Ty          TypeRef
	NeedsFreeze bool
	IsBoxed     bool
}

type VariantDecl struct {
	Name             string
	GoName           string
	Kind             string // unit, tuple, record
	TupleTy          *TypeRef
	TupleNeedsFreeze bool
	TupleIsBoxed     bool
	Fields           []FieldDecl
}

type TypeDecl struct {
	Kind       string // record, enum
	FullName   string
	ErrCode    string
	GoName     string
	IsSealed   bool
	TypeParams []string
	Fields     []FieldDecl
	Variants   []VariantDecl
}

type AnonRecDecl struct {
	GoName   string
	Fields   []string
	GoFields []string
}

type Rank3Method struct {
	MethodName string
	Params     []FnParam
	RetTy      TypeRef
}

type Rank3Iface struct {
	GoName  string
	Methods []Rank3Method
}

type Rank3AdapterMethod struct {
	MethodName string
	Params     []FnParam
	RetTy      TypeRef
	TypeArgs   []TypeRef
}

type Rank3Adapter struct {
	GoName        string
	IfaceName     string
	TargetGo      string
	IsVariantCtor bool
	IsBoxed       bool
	VariantGo     string
	Methods       []Rank3AdapterMethod
}

type CodecExpr struct {
	Kind     string // Prim, Param, Local, List, Map, Opt, Res, Call, CustomData, CustomPack
	Name     string // Prim/Param/Local
	GoName   string // Call/CustomData/CustomPack
	TyA      *TypeRef
	TyB      *TypeRef
	SubA     *CodecExpr
	SubB     *CodecExpr
	TypeArgs []TypeRef
	SubArgs  []CodecExpr
	PackArgs []Expr
}

type CodecField struct {
	Name    string
	GoName  string
	Ty      TypeRef
	IsBoxed bool
	Codec   CodecExpr
}

type CodecVariant struct {
	Name         string
	GoName       string
	Kind         string // unit, tuple, record
	TupleIsBoxed bool
	TupleTy      *TypeRef
	TupleCodec   *CodecExpr
	Fields       []CodecField
}

type CodecSubParam struct {
	GoName string
	Ty     TypeRef
}

type CodecDecl struct {
	GoName     string
	Kind       string // record, anon_rec, enum
	TypeName   string
	TargetTy   TypeRef
	TypeParams []string
	SubParams  []CodecSubParam
	Fields     []CodecField
	Variants   []CodecVariant
}

type CLIVariant struct {
	Name   string
	GoName string
}

type ParamDecl struct {
	Name        string
	GoName      string
	IsMut       bool
	Ty          TypeRef
	HasDefault  bool
	DefaultExpr *Expr
	CLIKind     string // int, float, bool, str, enum, ""
	CLIEnumGo   string
	CLIVariants []CLIVariant
}

type Stmt struct {
	Kind      string // Let, Assign, Expr
	GoName    string
	Ty        TypeRef
	Target    *Expr
	Val       Expr
	IsDiscard bool
}

type Block struct {
	Stmts []Stmt
	Tail  *Expr
	Ty    TypeRef
}

type CallArg struct {
	IsMut       bool
	Val         Expr
	IsDirectPtr bool
	NeedsFreeze bool
}

type FieldInit struct {
	GoName      string
	Val         Expr
	NeedsFreeze bool
	IsBoxed     bool
}

type MapEntry struct {
	K Expr
	V Expr
}

type FieldPat struct {
	GoName  string
	IsBoxed bool
	Pat     Pattern
}

type Pattern struct {
	Kind         string // Wild, Bind, None, Some, Ok, Err, Lit, Enum, Record
	GoName       string
	Ty           TypeRef
	Inner        *Pattern
	InnerTy      *TypeRef
	LitExpr      *Expr
	VariantGo    string
	TypeArgs     []TypeRef
	EnumKind     string // unit, tuple, record
	TupleIsBoxed bool
	Fields       []FieldPat
}

type MatchArm struct {
	Pat   Pattern
	Guard *Expr
	Body  Expr
}

type AutoCapture struct {
	GoName string
	Ty     TypeRef
	Val    Expr
}

type TryFrame struct {
	File string
	Line int
	Unit string
	Pkg  string
	Call string
}

type Expr struct {
	Kind         string
	IntVal       int64
	FloatRaw     string
	BoolVal      bool
	StrVal       string
	GoName       string
	GoField      string
	VariantGo    string
	MethodName   string
	AdapterGo    string
	Op           string
	TryKind      string // opt, res, test_res
	WrapCoreFail bool
	TryFrame     TryFrame
	IsMutPtr     bool
	IsMap        bool
	IsBoxed      bool
	NeedsFreeze  bool
	Ty           TypeRef
	InnerTy      TypeRef
	OkTy         TypeRef
	ErrTy        TypeRef
	OperandTy    TypeRef
	ParamTy      TypeRef
	RetTy        TypeRef
	TargetTy     TypeRef
	TypeArgs     []TypeRef
	Val          *Expr
	Left         *Expr
	Right        *Expr
	Target       *Expr
	Callee       *Expr
	Cond         *Expr
	Iter         *Expr
	Elems        []Expr
	Entries      []MapEntry
	Fields       []FieldInit
	CallArgs     []CallArg
	EvalOrder    []int
	AssertLoc    string
	Params       []ParamDecl
	KeptParams   []ParamDecl
	Captures     []AutoCapture
	Block        *Block
	ThenBlk      *Block
	ElseBlk      *Block
	Arms         []MatchArm
	Codec        *CodecExpr
}

type UnitDecl struct {
	Kind           string // pack, app, data, test
	GoName         string
	PerfLabel      string `json:"-"`
	TypeParams     []string
	Params         []ParamDecl
	RetType        TypeRef
	SkipDepthCheck bool
	PerfIdx        int
	Body           *Block
	DataExpr       *Expr
}

type TestEntry struct {
	Name   string
	Doc    string
	GoName string
}

type Program struct {
	AppName       string
	AppGoName     string
	AppParams     []ParamDecl
	AppRetType    TypeRef
	HasCoreNode   bool
	HasCodecs     bool
	HasNodeBridge bool
	IsTestRunner  bool
	PerfEnabled   bool
	PerfUnits     []string
	Tests         []TestEntry
	Types         []TypeDecl
	AnonRecs      []AnonRecDecl
	Rank3Ifaces   []Rank3Iface
	Rank3Adapters []Rank3Adapter
	Codecs        []CodecDecl
	BridgeImports []BridgeImport
	BridgeHelpers []BridgeHelper
	Bridges       []BridgeDecl
	Units         []UnitDecl
}

// ---------- 类型降低与去重登记 ----------

func (b *builder) needsFreeze(ty checker.Type) bool {
	return typeNeedsFreezeChecked(b.checked, ty, make(map[string]bool))
}

func needsFreezeType(ty checker.Type) bool {
	switch t := ty.(type) {
	case *checker.PrimType:
		return false
	case *checker.RecordType:
		if t.IsHandle || (t.PackageID == loader.PkgStdlib && (t.FullName == "bytes.Bytes" || t.FullName == "sys.ExecResult")) {
			return false
		}
		return true
	case *checker.EnumType:
		if t.PackageID == loader.PkgStdlib && (t.FullName == "fs.OpenMode" || t.FullName == "sync.SendStatus") {
			return false
		}
		return true
	case *checker.FnType:
		return false
	default:
		return true
	}
}

func (b *builder) lowerType(ty checker.Type) TypeRef {
	if ty == nil || checker.IsInvalid(ty) || checker.IsUnknown(ty) {
		return TypeRef{Kind: "Unit"}
	}
	switch t := ty.(type) {
	case *checker.PrimType:
		switch t.Kind {
		case checker.PrimInt:
			return TypeRef{Kind: "Int"}
		case checker.PrimFloat:
			return TypeRef{Kind: "Float"}
		case checker.PrimBool:
			return TypeRef{Kind: "Bool"}
		case checker.PrimStr:
			return TypeRef{Kind: "Str"}
		default:
			return TypeRef{Kind: "Unit"}
		}
	case *checker.TypeParam:
		return TypeRef{Kind: "TypeParam", Name: MangleTypeParam(t.Name)}
	case *checker.ListType:
		el := b.lowerType(t.Elem)
		return TypeRef{Kind: "List", Inner: &el}
	case *checker.MapType:
		k := b.lowerType(t.Key)
		v := b.lowerType(t.Val)
		return TypeRef{Kind: "Map", KeyTy: &k, ValTy: &v}
	case *checker.OptType:
		in := b.lowerType(t.Inner)
		return TypeRef{Kind: "Opt", Inner: &in}
	case *checker.ResType:
		okT := b.lowerType(t.Ok)
		errT := b.lowerType(t.Err)
		return TypeRef{Kind: "Res", OkTy: &okT, ErrTy: &errT}
	case *checker.RecordType:
		if t.FullName == "" {
			return b.lowerAnonRecType(t)
		}
		if t.PackageID == loader.PkgStdlib {
			switch t.FullName {
			case "bytes.Bytes":
				return TypeRef{Kind: "Bytes"}
			case "core.Fail":
				return TypeRef{Kind: "CoreFail"}
			case "sys.ExecResult":
				return TypeRef{Kind: "ExecResult"}
			case "task.Group":
				return TypeRef{Kind: "Handle", HandleKind: "TaskGroup"}
			case "task.Job":
				return TypeRef{Kind: "Handle", HandleKind: "TaskJob", TypeArgs: b.lowerTypeList(t.TypeArgs, t.TypeParams)}
			case "sync.Box":
				return TypeRef{Kind: "Handle", HandleKind: "SyncBox", TypeArgs: b.lowerTypeList(t.TypeArgs, t.TypeParams)}
			case "sync.Chan":
				return TypeRef{Kind: "Handle", HandleKind: "SyncChan", TypeArgs: b.lowerTypeList(t.TypeArgs, t.TypeParams)}
			case "sync.Case":
				return TypeRef{Kind: "Handle", HandleKind: "SyncCase", TypeArgs: b.lowerTypeList(t.TypeArgs, t.TypeParams)}
			case "fs.File":
				return TypeRef{Kind: "Handle", HandleKind: "FSFile"}
			}
		}
		uid := t.UnitID()
		b.enqueueType(uid)
		return TypeRef{
			Kind:        "Named",
			GoName:      MangleUnit(uid),
			TypeArgs:    b.lowerTypeList(t.TypeArgs, t.TypeParams),
			NeedsFreeze: b.needsFreeze(t),
		}
	case *checker.EnumType:
		if t.PackageID == loader.PkgStdlib {
			switch t.FullName {
			case "fs.OpenMode":
				return TypeRef{Kind: "OpenMode"}
			case "sync.SendStatus":
				return TypeRef{Kind: "SendStatus"}
			case "sync.RecvStatus":
				ta := b.lowerTypeList(t.TypeArgs, t.TypeParams)
				in := TypeRef{Kind: "Unit"}
				if len(ta) == 1 {
					in = ta[0]
				}
				return TypeRef{Kind: "RecvStatus", Inner: &in}
			}
		}
		uid := t.UnitID()
		if uid.PackageID == loader.PkgStdlib && uid.FullName == "core.Node" {
			b.hasCoreNode = true
		}
		b.enqueueType(uid)
		return TypeRef{
			Kind:        "Named",
			GoName:      MangleUnit(uid),
			TypeArgs:    b.lowerTypeList(t.TypeArgs, t.TypeParams),
			NeedsFreeze: b.needsFreeze(t),
		}
	case *checker.FnType:
		if len(t.TypeParams) > 0 {
			ifaceName := b.ensureRank3Iface(t)
			return TypeRef{Kind: "Rank3", Name: ifaceName}
		}
		params := make([]FnParam, len(t.Params))
		for i, p := range t.Params {
			params[i] = FnParam{IsMut: p.Mut, Ty: b.lowerType(p.Type)}
		}
		ret := b.lowerType(t.Return)
		return TypeRef{Kind: "Fn", FnParams: params, FnRet: &ret}
	}
	return TypeRef{Kind: "Unit"}
}

func (b *builder) lowerTypeList(args []checker.Type, fallbackParams []string) []TypeRef {
	if len(args) > 0 {
		out := make([]TypeRef, len(args))
		for i, a := range args {
			out[i] = b.lowerType(a)
		}
		return out
	}
	if len(fallbackParams) > 0 {
		out := make([]TypeRef, len(fallbackParams))
		for i, p := range fallbackParams {
			out[i] = TypeRef{Kind: "TypeParam", Name: MangleTypeParam(p)}
		}
		return out
	}
	return nil
}

func (b *builder) lowerAnonRecType(t *checker.RecordType) TypeRef {
	sorted := make([]checker.FieldType, len(t.Fields))
	copy(sorted, t.Fields)
	sort.Slice(sorted, func(i, j int) bool { return sorted[i].Name < sorted[j].Name })

	names := make([]string, len(sorted))
	goFields := make([]string, len(sorted))
	typeArgs := make([]TypeRef, len(sorted))
	for i, f := range sorted {
		names[i] = f.Name
		goFields[i] = MangleField(f.Name)
		typeArgs[i] = b.lowerType(f.Type)
	}
	goName := MangleAnonRec(names)
	if !b.anonSeen[goName] {
		b.anonSeen[goName] = true
		b.anonRecs = append(b.anonRecs, AnonRecDecl{
			GoName:   goName,
			Fields:   names,
			GoFields: goFields,
		})
	}
	return TypeRef{Kind: "AnonRec", GoName: goName, TypeArgs: typeArgs, NeedsFreeze: b.needsFreeze(t)}
}

func (b *builder) enqueueType(uid ast.UnitID) {
	if uid.IsZero() || b.typeQueued[uid] {
		return
	}
	if uid.PackageID == loader.PkgStdlib {
		switch uid.FullName {
		case "bytes.Bytes", "core.Fail", "sys.ExecResult", "fs.OpenMode",
			"sync.SendStatus", "sync.RecvStatus",
			"task.Group", "task.Job", "sync.Box", "sync.Chan", "sync.Case", "fs.File":
			return
		}
	}
	b.typeQueued[uid] = true
	b.typeQueue = append(b.typeQueue, uid)
}

func (b *builder) processTypeDecl(uid ast.UnitID) {
	ty, ok := b.checked.Types[uid]
	if !ok {
		return
	}
	goName := MangleUnit(uid)
	errCode := uid.FullName
	if dep := loader.DepNameOf(uid.PackageID); dep != "" {
		errCode = dep + "::" + errCode
	}
	switch t := ty.(type) {
	case *checker.RecordType:
		tp := make([]string, len(t.TypeParams))
		for i, p := range t.TypeParams {
			tp[i] = MangleTypeParam(p)
		}
		if t.IsHandle {
			b.types = append(b.types, TypeDecl{
				Kind:       "handle",
				FullName:   t.FullName,
				ErrCode:    errCode,
				GoName:     goName,
				IsSealed:   true,
				TypeParams: tp,
			})
			return
		}
		fields := make([]FieldDecl, len(t.Fields))
		for i, f := range t.Fields {
			fields[i] = FieldDecl{
				Name:        f.Name,
				GoName:      MangleField(f.Name),
				Ty:          b.lowerType(f.Type),
				NeedsFreeze: b.needsFreeze(f.Type),
				IsBoxed:     isRecordFieldDadoBoxed(b.checked, uid, f.Name),
			}
		}
		b.types = append(b.types, TypeDecl{
			Kind:       "record",
			FullName:   t.FullName,
			ErrCode:    errCode,
			GoName:     goName,
			IsSealed:   t.Sealed,
			TypeParams: tp,
			Fields:     fields,
		})
	case *checker.EnumType:
		tp := make([]string, len(t.TypeParams))
		for i, p := range t.TypeParams {
			tp[i] = MangleTypeParam(p)
		}
		variants := make([]VariantDecl, len(t.Variants))
		for i, v := range t.Variants {
			vd := VariantDecl{
				Name:   v.Name,
				GoName: MangleEnumVariant(uid, v.Name),
			}
			switch v.Kind {
			case ast.VariantUnit:
				vd.Kind = "unit"
			case ast.VariantTuple:
				vd.Kind = "tuple"
				tt := b.lowerType(v.TupleType)
				vd.TupleTy = &tt
				vd.TupleNeedsFreeze = b.needsFreeze(v.TupleType)
				vd.TupleIsBoxed = isEnumTupleDadoBoxed(b.checked, uid, v.Name)
			case ast.VariantRecord:
				vd.Kind = "record"
				vd.Fields = make([]FieldDecl, len(v.Fields))
				for j, f := range v.Fields {
					vd.Fields[j] = FieldDecl{
						Name:        f.Name,
						GoName:      MangleField(f.Name),
						Ty:          b.lowerType(f.Type),
						NeedsFreeze: b.needsFreeze(f.Type),
						IsBoxed:     isEnumFieldDadoBoxed(b.checked, uid, v.Name, f.Name),
					}
				}
			}
			variants[i] = vd
		}
		b.types = append(b.types, TypeDecl{
			Kind:       "enum",
			FullName:   t.FullName,
			ErrCode:    errCode,
			GoName:     goName,
			TypeParams: tp,
			Variants:   variants,
		})
	}
}

// ---------- 第 3 阶多态 fn[T] 闭世界接口与适配器收集 ----------

type rank3InstEntry struct {
	key      string
	typeArgs []checker.Type
	method   string
}

func (b *builder) ensureRank3Iface(ft *checker.FnType) string {
	rk := checker.Rank3Key(ft)
	if name, ok := b.rank3Names[rk]; ok {
		return name
	}
	idx := len(b.rank3Names) + 1
	goName := fmt.Sprintf("R3_%d", idx)
	b.rank3Names[rk] = goName
	b.rank3Templates[rk] = ft

	// 收集该 Rank-3 签名在闭世界中的全部具体类型实参元组（去重）
	rawInsts := b.checked.Rank3Insts[rk]
	seen := make(map[string]bool)
	var entries []rank3InstEntry
	var methods []Rank3Method
	for _, ta := range rawInsts {
		if containsTypeParamSlice(ta) {
			continue
		}
		tKey := typeSliceKey(ta)
		if seen[tKey] {
			continue
		}
		seen[tKey] = true
		mName := fmt.Sprintf("Call_%d", len(entries))
		entries = append(entries, rank3InstEntry{key: tKey, typeArgs: ta, method: mName})

		instFn := checker.InstantiateFn(ft, ta)
		ps := make([]FnParam, len(instFn.Params))
		for i, p := range instFn.Params {
			ps[i] = FnParam{IsMut: p.Mut, Ty: b.lowerType(p.Type)}
		}
		methods = append(methods, Rank3Method{
			MethodName: mName,
			Params:     ps,
			RetTy:      b.lowerType(instFn.Return),
		})
	}
	b.rank3Entries[rk] = entries
	b.rank3Ifaces = append(b.rank3Ifaces, Rank3Iface{
		GoName:  goName,
		Methods: methods,
	})
	return goName
}

func (b *builder) rank3MethodFor(ft *checker.FnType, typeArgs []checker.Type) string {
	rk := checker.Rank3Key(ft)
	b.ensureRank3Iface(ft)
	tKey := typeSliceKey(typeArgs)
	for _, en := range b.rank3Entries[rk] {
		if en.key == tKey {
			return en.method
		}
	}
	if b.buildErr == nil {
		if containsTypeParamSlice(typeArgs) {
			b.buildErr = fmt.Errorf("dado build 暂不支持在泛型包体内用开放类型参数调用第 3 阶多态函数 %s（类型实参 %s 含未实例化类型参数）", ft.String(), tKey)
		} else {
			b.buildErr = fmt.Errorf("未在闭世界收集到第 3 阶多态函数 %s 的实例化元组 [%s]", ft.String(), tKey)
		}
	}
	return "Call_0"
}

func (b *builder) ensureRank3Adapter(expFn *checker.FnType, targetUID ast.UnitID, isVariantCtor bool, variantName string) string {
	rk := checker.Rank3Key(expFn)
	ifaceName := b.ensureRank3Iface(expFn)
	targetGo := MangleUnit(targetUID)
	if !isVariantCtor {
		if stdGo, ok := stdlibBridgeGoName(targetUID); ok {
			targetGo = stdGo
		} else {
			b.enqueueUnit(targetUID)
		}
	} else {
		b.enqueueType(targetUID)
	}
	adaptKey := ifaceName + "|" + targetGo + "|" + variantName
	if name, ok := b.rank3AdapterNames[adaptKey]; ok {
		return name
	}
	goName := fmt.Sprintf("R3A_%d", len(b.rank3AdapterNames)+1)
	b.rank3AdapterNames[adaptKey] = goName

	entries := b.rank3Entries[rk]
	methods := make([]Rank3AdapterMethod, len(entries))
	for i, en := range entries {
		instFn := checker.InstantiateFn(expFn, en.typeArgs)
		ps := make([]FnParam, len(instFn.Params))
		for j, p := range instFn.Params {
			ps[j] = FnParam{IsMut: p.Mut, Ty: b.lowerType(p.Type)}
		}
		ta := make([]TypeRef, len(en.typeArgs))
		for j, t := range en.typeArgs {
			ta[j] = b.lowerType(t)
		}
		methods[i] = Rank3AdapterMethod{
			MethodName: en.method,
			Params:     ps,
			RetTy:      b.lowerType(instFn.Return),
			TypeArgs:   ta,
		}
	}
	varGo := ""
	isBoxed := false
	if isVariantCtor {
		varGo = MangleEnumVariant(targetUID, variantName)
		isBoxed = isEnumTupleDadoBoxed(b.checked, targetUID, variantName)
	}
	b.rank3Adapters = append(b.rank3Adapters, Rank3Adapter{
		GoName:        goName,
		IfaceName:     ifaceName,
		TargetGo:      targetGo,
		IsVariantCtor: isVariantCtor,
		IsBoxed:       isBoxed,
		VariantGo:     varGo,
		Methods:       methods,
	})
	return goName
}

func containsTypeParamSlice(ts []checker.Type) bool {
	for _, t := range ts {
		if containsTypeParamRec(t, make(map[checker.Type]bool)) {
			return true
		}
	}
	return false
}

func containsTypeParamRec(t checker.Type, seen map[checker.Type]bool) bool {
	if t == nil || seen[t] {
		return false
	}
	seen[t] = true
	switch x := t.(type) {
	case *checker.TypeParam:
		return true
	case *checker.ListType:
		return containsTypeParamRec(x.Elem, seen)
	case *checker.MapType:
		return containsTypeParamRec(x.Key, seen) || containsTypeParamRec(x.Val, seen)
	case *checker.OptType:
		return containsTypeParamRec(x.Inner, seen)
	case *checker.ResType:
		return containsTypeParamRec(x.Ok, seen) || containsTypeParamRec(x.Err, seen)
	case *checker.RecordType:
		for _, a := range x.TypeArgs {
			if containsTypeParamRec(a, seen) {
				return true
			}
		}
		if x.FullName == "" {
			for _, f := range x.Fields {
				if containsTypeParamRec(f.Type, seen) {
					return true
				}
			}
		}
	case *checker.EnumType:
		for _, a := range x.TypeArgs {
			if containsTypeParamRec(a, seen) {
				return true
			}
		}
	case *checker.FnType:
		for _, p := range x.Params {
			if containsTypeParamRec(p.Type, seen) {
				return true
			}
		}
		return containsTypeParamRec(x.Return, seen)
	}
	return false
}

func typeSliceKey(ts []checker.Type) string {
	out := ""
	for i, t := range ts {
		if i > 0 {
			out += ","
		}
		out += checker.CanonicalTypeKey(t)
	}
	return out
}
