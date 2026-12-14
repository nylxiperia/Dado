package irbuild

import (
	"dado/internal/ast"
	"dado/internal/loader"
	"dado/internal/runtime"
)

// ToRuntimeValue 将 Go 侧构造的 Typed IR 直接在内存中零序列化转换为 ir.Program 的 runtime.Value（次中层规范 §3.1）。
func ToRuntimeValue(p *Program) runtime.Value {
	return runtime.Freeze(recVal("ir.Program",
		"app_name", strV(p.AppName),
		"app_go_name", strV(p.AppGoName),
		"app_params", listV(mapSlice(p.AppParams, paramDeclToVal)),
		"app_ret_type", typeRefToVal(p.AppRetType),
		"has_core_node", boolV(p.HasCoreNode),
		"has_codecs", boolV(p.HasCodecs),
		"has_node_bridge", boolV(p.HasNodeBridge),
		"is_test_runner", boolV(p.IsTestRunner),
		"perf_enabled", boolV(p.PerfEnabled),
		"perf_units", strListV(p.PerfUnits),
		"tests", listV(mapSlice(p.Tests, testEntryToVal)),
		"types", listV(mapSlice(p.Types, typeDeclToVal)),
		"anon_recs", listV(mapSlice(p.AnonRecs, anonRecDeclToVal)),
		"rank3_ifaces", listV(mapSlice(p.Rank3Ifaces, rank3IfaceToVal)),
		"rank3_adapters", listV(mapSlice(p.Rank3Adapters, rank3AdapterToVal)),
		"codecs", listV(mapSlice(p.Codecs, codecDeclToVal)),
		"bridge_imports", listV(mapSlice(p.BridgeImports, bridgeImportToVal)),
		"bridge_helpers", listV(mapSlice(p.BridgeHelpers, bridgeHelperToVal)),
		"bridges", listV(mapSlice(p.Bridges, bridgeDeclToVal)),
		"units", listV(mapSlice(p.Units, unitDeclToVal)),
	))
}

func strV(s string) runtime.Value            { return &runtime.StrVal{V: s} }
func intV(n int64) runtime.Value             { return &runtime.IntVal{V: n} }
func boolV(b bool) runtime.Value             { return &runtime.BoolVal{V: b} }
func listV(es []runtime.Value) runtime.Value { return &runtime.ListVal{Elems: es} }
func noneV() runtime.Value                   { return &runtime.OptVal{IsSome: false} }
func someV(v runtime.Value) runtime.Value    { return &runtime.OptVal{IsSome: true, Val: v} }

func mapSlice[T any](xs []T, fn func(T) runtime.Value) []runtime.Value {
	out := make([]runtime.Value, len(xs))
	for i, x := range xs {
		out[i] = fn(x)
	}
	return out
}

func strListV(xs []string) runtime.Value {
	out := make([]runtime.Value, len(xs))
	for i, s := range xs {
		out[i] = strV(s)
	}
	return listV(out)
}

func intListV(xs []int) runtime.Value {
	out := make([]runtime.Value, len(xs))
	for i, n := range xs {
		out[i] = intV(int64(n))
	}
	return listV(out)
}

func recVal(typeName string, kv ...any) runtime.Value {
	n := len(kv) / 2
	order := make([]string, n)
	fields := make(map[string]runtime.Value, n)
	for i := 0; i < n; i++ {
		k := kv[i*2].(string)
		v := kv[i*2+1].(runtime.Value)
		order[i] = k
		fields[k] = v
	}
	pkg := loader.PkgMain
	if typeName == "" {
		pkg = ""
	}
	return &runtime.RecordVal{
		PackageID: pkg,
		TypeName:  typeName,
		Order:     order,
		Fields:    fields,
	}
}

func enumUnitV(typeName, variant string) runtime.Value {
	return &runtime.EnumVal{
		PackageID: loader.PkgMain,
		TypeName:  typeName,
		Variant:   variant,
		Kind:      ast.VariantUnit,
	}
}

func enumTupleV(typeName, variant string, inner runtime.Value) runtime.Value {
	return &runtime.EnumVal{
		PackageID: loader.PkgMain,
		TypeName:  typeName,
		Variant:   variant,
		Kind:      ast.VariantTuple,
		TupleVal:  inner,
	}
}

func enumRecV(typeName, variant string, kv ...any) runtime.Value {
	n := len(kv) / 2
	order := make([]string, n)
	fields := make(map[string]runtime.Value, n)
	for i := 0; i < n; i++ {
		k := kv[i*2].(string)
		v := kv[i*2+1].(runtime.Value)
		order[i] = k
		fields[k] = v
	}
	return &runtime.EnumVal{
		PackageID: loader.PkgMain,
		TypeName:  typeName,
		Variant:   variant,
		Kind:      ast.VariantRecord,
		Order:     order,
		Fields:    fields,
	}
}

func typeRefToVal(t TypeRef) runtime.Value {
	switch t.Kind {
	case "Int", "Float", "Bool", "Str", "Unit", "Bytes", "CoreFail", "ExecResult", "OpenMode", "SendStatus":
		return enumUnitV("ir.TypeRef", t.Kind)
	case "RecvStatus":
		return enumTupleV("ir.TypeRef", "RecvStatus", typeRefToVal(*t.Inner))
	case "TypeParam":
		return enumTupleV("ir.TypeRef", "TypeParam", strV(t.Name))
	case "List":
		return enumTupleV("ir.TypeRef", "List", typeRefToVal(*t.Inner))
	case "Map":
		return enumRecV("ir.TypeRef", "Map", "k", typeRefToVal(*t.KeyTy), "v", typeRefToVal(*t.ValTy))
	case "Opt":
		return enumTupleV("ir.TypeRef", "Opt", typeRefToVal(*t.Inner))
	case "Res":
		return enumRecV("ir.TypeRef", "Res", "ok_ty", typeRefToVal(*t.OkTy), "err_ty", typeRefToVal(*t.ErrTy))
	case "Named":
		return enumRecV("ir.TypeRef", "Named", "go_name", strV(t.GoName), "type_args", listV(mapSlice(t.TypeArgs, typeRefToVal)), "needs_freeze", boolV(t.NeedsFreeze))
	case "AnonRec":
		return enumRecV("ir.TypeRef", "AnonRec", "go_name", strV(t.GoName), "type_args", listV(mapSlice(t.TypeArgs, typeRefToVal)), "needs_freeze", boolV(t.NeedsFreeze))
	case "Handle":
		return enumRecV("ir.TypeRef", "Handle", "kind", strV(t.HandleKind), "type_args", listV(mapSlice(t.TypeArgs, typeRefToVal)))
	case "Fn":
		return enumRecV("ir.TypeRef", "Fn", "params", listV(mapSlice(t.FnParams, fnParamToVal)), "ret_ty", typeRefToVal(*t.FnRet))
	case "Rank3":
		return enumTupleV("ir.TypeRef", "Rank3", strV(t.Name))
	}
	return enumUnitV("ir.TypeRef", "Unit")
}

func fnParamToVal(p FnParam) runtime.Value {
	return recVal("ir.FnParam", "is_mut", boolV(p.IsMut), "ty", typeRefToVal(p.Ty))
}

func fieldDeclToVal(f FieldDecl) runtime.Value {
	return recVal("ir.FieldDecl",
		"name", strV(f.Name),
		"go_name", strV(f.GoName),
		"ty", typeRefToVal(f.Ty),
		"needs_freeze", boolV(f.NeedsFreeze),
		"is_boxed", boolV(f.IsBoxed),
	)
}

func variantDeclToVal(v VariantDecl) runtime.Value {
	tOpt := noneV()
	if v.TupleTy != nil {
		tOpt = someV(typeRefToVal(*v.TupleTy))
	}
	return recVal("ir.VariantDecl",
		"name", strV(v.Name),
		"go_name", strV(v.GoName),
		"kind", strV(v.Kind),
		"tuple_ty", tOpt,
		"tuple_needs_freeze", boolV(v.TupleNeedsFreeze),
		"tuple_is_boxed", boolV(v.TupleIsBoxed),
		"fields", listV(mapSlice(v.Fields, fieldDeclToVal)),
	)
}

func typeDeclToVal(d TypeDecl) runtime.Value {
	return recVal("ir.TypeDecl",
		"kind", strV(d.Kind),
		"full_name", strV(d.FullName),
		"err_code", strV(d.ErrCode),
		"go_name", strV(d.GoName),
		"is_sealed", boolV(d.IsSealed),
		"type_params", strListV(d.TypeParams),
		"fields", listV(mapSlice(d.Fields, fieldDeclToVal)),
		"variants", listV(mapSlice(d.Variants, variantDeclToVal)),
	)
}

func anonRecDeclToVal(d AnonRecDecl) runtime.Value {
	return recVal("ir.AnonRecDecl",
		"go_name", strV(d.GoName),
		"fields", strListV(d.Fields),
		"go_fields", strListV(d.GoFields),
	)
}

func rank3IfaceToVal(r Rank3Iface) runtime.Value {
	return recVal("ir.Rank3Iface",
		"go_name", strV(r.GoName),
		"methods", listV(mapSlice(r.Methods, func(m Rank3Method) runtime.Value {
			return recVal("ir.Rank3Method",
				"method_name", strV(m.MethodName),
				"params", listV(mapSlice(m.Params, fnParamToVal)),
				"ret_ty", typeRefToVal(m.RetTy),
			)
		})),
	)
}

func rank3AdapterToVal(a Rank3Adapter) runtime.Value {
	return recVal("ir.Rank3Adapter",
		"go_name", strV(a.GoName),
		"iface_name", strV(a.IfaceName),
		"target_go", strV(a.TargetGo),
		"is_variant_ctor", boolV(a.IsVariantCtor),
		"is_boxed", boolV(a.IsBoxed),
		"variant_go", strV(a.VariantGo),
		"methods", listV(mapSlice(a.Methods, func(m Rank3AdapterMethod) runtime.Value {
			return recVal("ir.Rank3AdapterMethod",
				"method_name", strV(m.MethodName),
				"params", listV(mapSlice(m.Params, fnParamToVal)),
				"ret_ty", typeRefToVal(m.RetTy),
				"type_args", listV(mapSlice(m.TypeArgs, typeRefToVal)),
			)
		})),
	)
}

func codecExprToVal(c CodecExpr) runtime.Value {
	switch c.Kind {
	case "Prim":
		return enumTupleV("ir.CodecExpr", "Prim", strV(c.Name))
	case "Param":
		return enumTupleV("ir.CodecExpr", "Param", strV(c.Name))
	case "Local":
		return enumTupleV("ir.CodecExpr", "Local", strV(c.Name))
	case "List":
		return enumRecV("ir.CodecExpr", "List", "elem_ty", typeRefToVal(*c.TyA), "elem", codecExprToVal(*c.SubA))
	case "Map":
		return enumRecV("ir.CodecExpr", "Map", "key_ty", typeRefToVal(*c.TyA), "val_ty", typeRefToVal(*c.TyB), "k", codecExprToVal(*c.SubA), "v", codecExprToVal(*c.SubB))
	case "Opt":
		return enumRecV("ir.CodecExpr", "Opt", "inner_ty", typeRefToVal(*c.TyA), "inner", codecExprToVal(*c.SubA))
	case "Res":
		return enumRecV("ir.CodecExpr", "Res", "ok_ty", typeRefToVal(*c.TyA), "err_ty", typeRefToVal(*c.TyB), "ok_c", codecExprToVal(*c.SubA), "err_c", codecExprToVal(*c.SubB))
	case "Call":
		return enumRecV("ir.CodecExpr", "Call", "go_name", strV(c.GoName), "type_args", listV(mapSlice(c.TypeArgs, typeRefToVal)), "sub_args", listV(mapSlice(c.SubArgs, codecExprToVal)))
	case "CustomData":
		return enumRecV("ir.CodecExpr", "CustomData", "go_name", strV(c.GoName), "type_args", listV(mapSlice(c.TypeArgs, typeRefToVal)))
	case "CustomPack":
		rt := TypeRef{Kind: "Unit"}
		if c.TyA != nil {
			rt = *c.TyA
		}
		return enumRecV("ir.CodecExpr", "CustomPack", "go_name", strV(c.GoName), "ret_ty", typeRefToVal(rt), "type_args", listV(mapSlice(c.TypeArgs, typeRefToVal)), "args", listV(mapSlice(c.PackArgs, exprToVal)))
	}
	return enumTupleV("ir.CodecExpr", "Prim", strV("unit"))
}

func codecFieldToVal(f CodecField) runtime.Value {
	return recVal("ir.CodecField",
		"name", strV(f.Name),
		"go_name", strV(f.GoName),
		"ty", typeRefToVal(f.Ty),
		"is_boxed", boolV(f.IsBoxed),
		"codec", codecExprToVal(f.Codec),
	)
}

func codecVariantToVal(v CodecVariant) runtime.Value {
	tOpt := noneV()
	if v.TupleTy != nil {
		tOpt = someV(typeRefToVal(*v.TupleTy))
	}
	cOpt := noneV()
	if v.TupleCodec != nil {
		cOpt = someV(codecExprToVal(*v.TupleCodec))
	}
	return recVal("ir.CodecVariant",
		"name", strV(v.Name),
		"go_name", strV(v.GoName),
		"kind", strV(v.Kind),
		"tuple_is_boxed", boolV(v.TupleIsBoxed),
		"tuple_ty", tOpt,
		"tuple_codec", cOpt,
		"fields", listV(mapSlice(v.Fields, codecFieldToVal)),
	)
}

func codecDeclToVal(d CodecDecl) runtime.Value {
	return recVal("ir.CodecDecl",
		"go_name", strV(d.GoName),
		"kind", strV(d.Kind),
		"type_name", strV(d.TypeName),
		"target_ty", typeRefToVal(d.TargetTy),
		"type_params", strListV(d.TypeParams),
		"sub_params", listV(mapSlice(d.SubParams, func(sp CodecSubParam) runtime.Value {
			return recVal("", "go_name", strV(sp.GoName), "ty", typeRefToVal(sp.Ty))
		})),
		"fields", listV(mapSlice(d.Fields, codecFieldToVal)),
		"variants", listV(mapSlice(d.Variants, codecVariantToVal)),
	)
}

func paramDeclToVal(p ParamDecl) runtime.Value {
	dOpt := noneV()
	if p.DefaultExpr != nil {
		dOpt = someV(exprToVal(*p.DefaultExpr))
	}
	return recVal("ir.ParamDecl",
		"name", strV(p.Name),
		"go_name", strV(p.GoName),
		"is_mut", boolV(p.IsMut),
		"ty", typeRefToVal(p.Ty),
		"has_default", boolV(p.HasDefault),
		"default_expr", dOpt,
		"cli_kind", strV(p.CLIKind),
		"cli_enum_go", strV(p.CLIEnumGo),
		"cli_variants", listV(mapSlice(p.CLIVariants, func(v CLIVariant) runtime.Value {
			return recVal("", "name", strV(v.Name), "go_name", strV(v.GoName))
		})),
	)
}

func stmtToVal(s Stmt) runtime.Value {
	switch s.Kind {
	case "Let":
		return enumRecV("ir.Stmt", "Let", "go_name", strV(s.GoName), "ty", typeRefToVal(s.Ty), "val", exprToVal(s.Val), "is_discard", boolV(s.IsDiscard))
	case "Assign":
		return enumRecV("ir.Stmt", "Assign", "target", exprToVal(*s.Target), "val", exprToVal(s.Val))
	default:
		return enumTupleV("ir.Stmt", "Expr", exprToVal(s.Val))
	}
}

func blockToVal(b Block) runtime.Value {
	tOpt := noneV()
	if b.Tail != nil {
		tOpt = someV(exprToVal(*b.Tail))
	}
	return recVal("ir.Block",
		"stmts", listV(mapSlice(b.Stmts, stmtToVal)),
		"tail", tOpt,
		"ty", typeRefToVal(b.Ty),
	)
}

func callArgToVal(a CallArg) runtime.Value {
	return recVal("ir.CallArg",
		"is_mut", boolV(a.IsMut),
		"val", exprToVal(a.Val),
		"is_direct_ptr", boolV(a.IsDirectPtr),
		"needs_freeze", boolV(a.NeedsFreeze),
	)
}

func fieldInitToVal(f FieldInit) runtime.Value {
	return recVal("ir.FieldInit",
		"go_name", strV(f.GoName),
		"val", exprToVal(f.Val),
		"needs_freeze", boolV(f.NeedsFreeze),
		"is_boxed", boolV(f.IsBoxed),
	)
}

func mapEntryToVal(m MapEntry) runtime.Value {
	return recVal("ir.MapEntry", "k", exprToVal(m.K), "v", exprToVal(m.V))
}

func fieldPatToVal(f FieldPat) runtime.Value {
	return recVal("ir.FieldPat", "go_name", strV(f.GoName), "is_boxed", boolV(f.IsBoxed), "pat", patternToVal(f.Pat))
}

func patternToVal(p Pattern) runtime.Value {
	switch p.Kind {
	case "Wild":
		return enumUnitV("ir.Pattern", "Wild")
	case "Bind":
		return enumRecV("ir.Pattern", "Bind", "go_name", strV(p.GoName), "ty", typeRefToVal(p.Ty))
	case "None":
		return enumUnitV("ir.Pattern", "None")
	case "Some":
		return enumRecV("ir.Pattern", "Some", "inner", patternToVal(*p.Inner), "inner_ty", typeRefToVal(*p.InnerTy))
	case "Ok":
		return enumRecV("ir.Pattern", "Ok", "inner", patternToVal(*p.Inner), "inner_ty", typeRefToVal(*p.InnerTy))
	case "Err":
		return enumRecV("ir.Pattern", "Err", "inner", patternToVal(*p.Inner), "inner_ty", typeRefToVal(*p.InnerTy))
	case "Lit":
		return enumTupleV("ir.Pattern", "Lit", exprToVal(*p.LitExpr))
	case "Enum":
		inOpt := noneV()
		if p.Inner != nil {
			inOpt = someV(patternToVal(*p.Inner))
		}
		tyOpt := noneV()
		if p.InnerTy != nil {
			tyOpt = someV(typeRefToVal(*p.InnerTy))
		}
		return enumRecV("ir.Pattern", "Enum",
			"variant_go", strV(p.VariantGo),
			"type_args", listV(mapSlice(p.TypeArgs, typeRefToVal)),
			"kind", strV(p.EnumKind),
			"tuple_is_boxed", boolV(p.TupleIsBoxed),
			"inner", inOpt,
			"inner_ty", tyOpt,
			"fields", listV(mapSlice(p.Fields, fieldPatToVal)),
		)
	case "Record":
		return enumRecV("ir.Pattern", "Record", "fields", listV(mapSlice(p.Fields, fieldPatToVal)))
	}
	return enumUnitV("ir.Pattern", "Wild")
}

func matchArmToVal(a MatchArm) runtime.Value {
	gOpt := noneV()
	if a.Guard != nil {
		gOpt = someV(exprToVal(*a.Guard))
	}
	return recVal("ir.MatchArm", "pat", patternToVal(a.Pat), "guard", gOpt, "body", exprToVal(a.Body))
}

func autoCaptureToVal(c AutoCapture) runtime.Value {
	return recVal("ir.AutoCapture", "go_name", strV(c.GoName), "ty", typeRefToVal(c.Ty), "val", exprToVal(c.Val))
}

func exprToVal(e Expr) runtime.Value {
	switch e.Kind {
	case "IntLit":
		return enumTupleV("ir.Expr", "IntLit", intV(e.IntVal))
	case "FloatLit":
		return enumTupleV("ir.Expr", "FloatLit", strV(e.FloatRaw))
	case "BoolLit":
		return enumTupleV("ir.Expr", "BoolLit", boolV(e.BoolVal))
	case "StrLit":
		return enumTupleV("ir.Expr", "StrLit", strV(e.StrVal))
	case "UnitLit":
		return enumUnitV("ir.Expr", "UnitLit")
	case "NoneLit":
		return enumTupleV("ir.Expr", "NoneLit", typeRefToVal(e.InnerTy))
	case "SomeExpr":
		return enumRecV("ir.Expr", "SomeExpr", "val", exprToVal(*e.Val), "inner_ty", typeRefToVal(e.InnerTy))
	case "OkExpr":
		return enumRecV("ir.Expr", "OkExpr", "val", exprToVal(*e.Val), "ok_ty", typeRefToVal(e.OkTy), "err_ty", typeRefToVal(e.ErrTy))
	case "ErrExpr":
		return enumRecV("ir.Expr", "ErrExpr", "val", exprToVal(*e.Val), "ok_ty", typeRefToVal(e.OkTy), "err_ty", typeRefToVal(e.ErrTy))
	case "Local":
		return enumRecV("ir.Expr", "Local", "go_name", strV(e.GoName), "is_mut_ptr", boolV(e.IsMutPtr), "ty", typeRefToVal(e.Ty))
	case "DataRef":
		return enumRecV("ir.Expr", "DataRef", "go_name", strV(e.GoName), "type_args", listV(mapSlice(e.TypeArgs, typeRefToVal)), "ty", typeRefToVal(e.Ty))
	case "FnRef":
		return enumRecV("ir.Expr", "FnRef", "go_name", strV(e.GoName), "type_args", listV(mapSlice(e.TypeArgs, typeRefToVal)), "ty", typeRefToVal(e.Ty))
	case "Field":
		return enumRecV("ir.Expr", "Field", "target", exprToVal(*e.Target), "go_field", strV(e.GoField), "is_boxed", boolV(e.IsBoxed), "ty", typeRefToVal(e.Ty))
	case "Unary":
		return enumRecV("ir.Expr", "Unary", "op", strV(e.Op), "val", exprToVal(*e.Val), "ty", typeRefToVal(e.Ty))
	case "Binary":
		return enumRecV("ir.Expr", "Binary", "op", strV(e.Op), "left", exprToVal(*e.Left), "right", exprToVal(*e.Right), "operand_ty", typeRefToVal(e.OperandTy), "ty", typeRefToVal(e.Ty))
	case "Coalesce":
		return enumRecV("ir.Expr", "Coalesce", "left", exprToVal(*e.Left), "right", exprToVal(*e.Right), "ty", typeRefToVal(e.Ty))
	case "Try":
		return enumTupleV("ir.Expr", "Try", recVal("ir.TryInfo",
			"val", exprToVal(*e.Val),
			"kind", strV(e.TryKind),
			"wrap_core_fail", boolV(e.WrapCoreFail),
			"frame", recVal("ir.TryFrame",
				"file", strV(e.TryFrame.File),
				"line", intV(int64(e.TryFrame.Line)),
				"unit", strV(e.TryFrame.Unit),
				"pkg", strV(e.TryFrame.Pkg),
				"call", strV(e.TryFrame.Call),
			),
			"ret_ok_ty", typeRefToVal(e.OkTy),
			"ret_err_ty", typeRefToVal(e.ErrTy),
			"out_ty", typeRefToVal(e.Ty),
		))
	case "ListLit":
		return enumRecV("ir.Expr", "ListLit", "elem_ty", typeRefToVal(e.InnerTy), "elems", listV(mapSlice(e.Elems, exprToVal)))
	case "MapLit":
		return enumRecV("ir.Expr", "MapLit", "key_ty", typeRefToVal(e.OkTy), "val_ty", typeRefToVal(e.ErrTy), "entries", listV(mapSlice(e.Entries, mapEntryToVal)))
	case "RecordLit":
		return enumRecV("ir.Expr", "RecordLit", "go_name", strV(e.GoName), "type_args", listV(mapSlice(e.TypeArgs, typeRefToVal)), "fields", listV(mapSlice(e.Fields, fieldInitToVal)), "ty", typeRefToVal(e.Ty))
	case "EnumUnit":
		return enumRecV("ir.Expr", "EnumUnit", "variant_go", strV(e.VariantGo), "type_args", listV(mapSlice(e.TypeArgs, typeRefToVal)), "ty", typeRefToVal(e.Ty))
	case "EnumTuple":
		return enumTupleV("ir.Expr", "EnumTuple", recVal("ir.EnumTupleInfo", "variant_go", strV(e.VariantGo), "type_args", listV(mapSlice(e.TypeArgs, typeRefToVal)), "val", exprToVal(*e.Val), "needs_freeze", boolV(e.NeedsFreeze), "is_boxed", boolV(e.IsBoxed), "ty", typeRefToVal(e.Ty)))
	case "EnumTupleCtor":
		return enumRecV("ir.Expr", "EnumTupleCtor", "variant_go", strV(e.VariantGo), "type_args", listV(mapSlice(e.TypeArgs, typeRefToVal)), "param_ty", typeRefToVal(e.ParamTy), "ret_ty", typeRefToVal(e.RetTy), "is_boxed", boolV(e.IsBoxed))
	case "EnumRecord":
		return enumRecV("ir.Expr", "EnumRecord", "variant_go", strV(e.VariantGo), "type_args", listV(mapSlice(e.TypeArgs, typeRefToVal)), "fields", listV(mapSlice(e.Fields, fieldInitToVal)), "ty", typeRefToVal(e.Ty))
	case "Call":
		return enumRecV("ir.Expr", "Call", "callee", exprToVal(*e.Callee), "args", listV(mapSlice(e.CallArgs, callArgToVal)), "eval_order", intListV(e.EvalOrder), "assert_loc", strV(e.AssertLoc), "ty", typeRefToVal(e.Ty))
	case "Rank3Wrap":
		return enumRecV("ir.Expr", "Rank3Wrap", "adapter_go", strV(e.AdapterGo), "ty", typeRefToVal(e.Ty))
	case "Rank3Call":
		return enumRecV("ir.Expr", "Rank3Call", "callee", exprToVal(*e.Callee), "method_name", strV(e.MethodName), "args", listV(mapSlice(e.CallArgs, callArgToVal)), "eval_order", intListV(e.EvalOrder), "assert_loc", strV(e.AssertLoc), "ty", typeRefToVal(e.Ty))
	case "Rank3MethodRef":
		return enumRecV("ir.Expr", "Rank3MethodRef", "callee", exprToVal(*e.Callee), "method_name", strV(e.MethodName), "ty", typeRefToVal(e.Ty))
	case "FnLit":
		return enumRecV("ir.Expr", "FnLit", "params", listV(mapSlice(e.Params, paramDeclToVal)), "ret_ty", typeRefToVal(e.RetTy), "body", blockToVal(*e.Block), "ty", typeRefToVal(e.Ty))
	case "AdaptedFn":
		return enumTupleV("ir.Expr", "AdaptedFn", recVal("ir.AdaptedInfo", "target_go", strV(e.GoName), "type_args", listV(mapSlice(e.TypeArgs, typeRefToVal)), "kept_params", listV(mapSlice(e.KeptParams, paramDeclToVal)), "captures", listV(mapSlice(e.Captures, autoCaptureToVal)), "call_args", listV(mapSlice(e.CallArgs, callArgToVal)), "ret_ty", typeRefToVal(e.RetTy), "ty", typeRefToVal(e.Ty)))
	case "SynthCodec":
		return enumRecV("ir.Expr", "SynthCodec", "codec", codecExprToVal(*e.Codec), "ty", typeRefToVal(e.Ty))
	case "BlockExpr":
		return enumTupleV("ir.Expr", "BlockExpr", blockToVal(*e.Block))
	case "IfExpr":
		elOpt := noneV()
		if e.ElseBlk != nil {
			elOpt = someV(blockToVal(*e.ElseBlk))
		}
		return enumRecV("ir.Expr", "IfExpr", "cond", exprToVal(*e.Cond), "then_blk", blockToVal(*e.ThenBlk), "else_blk", elOpt, "ty", typeRefToVal(e.Ty))
	case "MatchExpr":
		return enumRecV("ir.Expr", "MatchExpr", "target", exprToVal(*e.Target), "target_ty", typeRefToVal(e.TargetTy), "arms", listV(mapSlice(e.Arms, matchArmToVal)), "ty", typeRefToVal(e.Ty))
	case "WhileExpr":
		return enumRecV("ir.Expr", "WhileExpr", "cond", exprToVal(*e.Cond), "body", blockToVal(*e.Block))
	case "ForExpr":
		return enumRecV("ir.Expr", "ForExpr", "var_go", strV(e.GoName), "iter", exprToVal(*e.Iter), "is_map", boolV(e.IsMap), "body", blockToVal(*e.Block))
	case "RetExpr":
		vOpt := noneV()
		if e.Val != nil {
			vOpt = someV(exprToVal(*e.Val))
		}
		return enumRecV("ir.Expr", "RetExpr", "val", vOpt, "ret_ty", typeRefToVal(e.RetTy))
	case "BreakExpr":
		return enumUnitV("ir.Expr", "BreakExpr")
	case "ContinueExpr":
		return enumUnitV("ir.Expr", "ContinueExpr")
	}
	return enumUnitV("ir.Expr", "UnitLit")
}

func unitDeclToVal(u UnitDecl) runtime.Value {
	bOpt := noneV()
	if u.Body != nil {
		bOpt = someV(blockToVal(*u.Body))
	}
	dOpt := noneV()
	if u.DataExpr != nil {
		dOpt = someV(exprToVal(*u.DataExpr))
	}
	return recVal("ir.UnitDecl",
		"kind", strV(u.Kind),
		"go_name", strV(u.GoName),
		"type_params", strListV(u.TypeParams),
		"params", listV(mapSlice(u.Params, paramDeclToVal)),
		"ret_type", typeRefToVal(u.RetType),
		"skip_depth_check", boolV(u.SkipDepthCheck),
		"perf_idx", intV(int64(u.PerfIdx)),
		"body", bOpt,
		"data_expr", dOpt,
	)
}

func testEntryToVal(t TestEntry) runtime.Value {
	return recVal("ir.TestEntry", "name", strV(t.Name), "doc", strV(t.Doc), "go_name", strV(t.GoName))
}

func bridgeImportToVal(bi BridgeImport) runtime.Value {
	return recVal("ir.BridgeImport", "alias", strV(bi.Alias), "import_path", strV(bi.ImportPath))
}

func bridgeConvToVal(c BridgeConv) runtime.Value {
	switch c.Kind {
	case "Direct", "Str", "Bytes", "CoreFail", "ExecResult", "OpenMode", "SendStatus", "Node":
		return enumUnitV("ir.BridgeConv", c.Kind)
	case "RecvStatus":
		return enumRecV("ir.BridgeConv", "RecvStatus",
			"dado_inner", typeRefToVal(*c.DadoA),
			"host_inner", strV(c.HostA),
			"inner", bridgeConvToVal(*c.SubA),
		)
	case "Handle":
		return enumRecV("ir.BridgeConv", "Handle",
			"dado_ty", typeRefToVal(*c.DadoTy),
			"pkg_id", strV(c.PkgID),
			"type_name", strV(c.TypeName),
		)
	case "TypeParam":
		return enumRecV("ir.BridgeConv", "TypeParam",
			"idx", intV(int64(c.TPIdx)),
		)
	case "Struct":
		return enumRecV("ir.BridgeConv", "Struct",
			"helper_in", strV(c.HelperIn),
			"helper_out", strV(c.HelperOut),
			"dado_args", listV(mapSlice(c.DadoArgs, typeRefToVal)),
			"host_args", strListV(c.HostArgs),
			"arg_convs", listV(mapSlice(c.ArgConvs, bridgeConvToVal)),
		)
	case "Opt":
		return enumRecV("ir.BridgeConv", "Opt",
			"dado_inner", typeRefToVal(*c.DadoA),
			"host_inner", strV(c.HostA),
			"inner", bridgeConvToVal(*c.SubA),
		)
	case "Res":
		return enumRecV("ir.BridgeConv", "Res",
			"dado_ok", typeRefToVal(*c.DadoA),
			"dado_err", typeRefToVal(*c.DadoB),
			"host_ok", strV(c.HostA),
			"host_err", strV(c.HostB),
			"ok_c", bridgeConvToVal(*c.SubA),
			"err_c", bridgeConvToVal(*c.SubB),
		)
	case "List":
		return enumRecV("ir.BridgeConv", "List",
			"dado_elem", typeRefToVal(*c.DadoA),
			"host_elem", strV(c.HostA),
			"elem", bridgeConvToVal(*c.SubA),
		)
	case "Map":
		return enumRecV("ir.BridgeConv", "Map",
			"dado_k", typeRefToVal(*c.DadoA),
			"dado_v", typeRefToVal(*c.DadoB),
			"host_k", strV(c.HostA),
			"host_v", strV(c.HostB),
			"k", bridgeConvToVal(*c.SubA),
			"v", bridgeConvToVal(*c.SubB),
		)
	}
	return enumUnitV("ir.BridgeConv", "Direct")
}

func bridgeHelperFieldToVal(f BridgeHelperField) runtime.Value {
	return recVal("ir.BridgeHelperField",
		"dado_field_go", strV(f.DadoFieldGo),
		"host_field_go", strV(f.HostFieldGo),
		"dado_boxed", boolV(f.DadoBoxed),
		"host_boxed", boolV(f.HostBoxed),
		"host_is_opt", boolV(f.HostIsOpt),
		"conv", bridgeConvToVal(f.Conv),
	)
}

func bridgeHelperVariantToVal(v BridgeHelperVariant) runtime.Value {
	tcOpt := noneV()
	if v.TupleConv != nil {
		tcOpt = someV(bridgeConvToVal(*v.TupleConv))
	}
	return recVal("ir.BridgeHelperVariant",
		"kind", strV(v.Kind),
		"dado_var_go", strV(v.DadoVarGo),
		"host_var_go", strV(v.HostVarGo),
		"dado_boxed", boolV(v.DadoBoxed),
		"tuple_conv", tcOpt,
		"fields", listV(mapSlice(v.Fields, bridgeHelperFieldToVal)),
	)
}

func bridgeHelperToVal(h BridgeHelper) runtime.Value {
	return recVal("ir.BridgeHelper",
		"kind", strV(h.Kind),
		"in_name", strV(h.InName),
		"out_name", strV(h.OutName),
		"pkg_alias", strV(h.PkgAlias),
		"dado_ty", typeRefToVal(h.DadoTy),
		"host_ty", strV(h.HostTy),
		"num_type_params", intV(int64(h.NumTypeParams)),
		"fields", listV(mapSlice(h.Fields, bridgeHelperFieldToVal)),
		"variants", listV(mapSlice(h.Variants, bridgeHelperVariantToVal)),
	)
}

func bridgeParamToVal(p BridgeParam) runtime.Value {
	return recVal("ir.BridgeParam",
		"go_name", strV(p.GoName),
		"dado_ty", typeRefToVal(p.DadoTy),
		"conv", bridgeConvToVal(p.Conv),
	)
}

func bridgeDeclToVal(d BridgeDecl) runtime.Value {
	return recVal("ir.BridgeDecl",
		"go_name", strV(d.GoName),
		"full_name", strV(d.FullName),
		"pkg_alias", strV(d.PkgAlias),
		"host_func", strV(d.HostFunc),
		"params", listV(mapSlice(d.Params, bridgeParamToVal)),
		"ret_ty", typeRefToVal(d.RetTy),
		"ret_host_ty", strV(d.RetHostTy),
		"ret_conv", bridgeConvToVal(d.RetConv),
		"ret_is_cf_res", boolV(d.RetIsCoreFailRes),
		"ret_ok_ty", typeRefToVal(d.RetOkTy),
	)
}
