package irbuild

import (
	"dado/internal/ast"
	"dado/internal/checker"
	"dado/internal/loader"
	"fmt"
	"strconv"
	"strings"
)

func (b *builder) resolveExprType(e ast.Expr, expected checker.Type) checker.Type {
	if e == nil {
		return expected
	}
	et := b.subType(b.checked.ExprTypes[e])
	if et != nil && !checker.IsInvalid(et) && !checker.ContainsUnknown(et) {
		return et
	}
	if expected != nil && !checker.IsInvalid(expected) && !checker.ContainsUnknown(expected) {
		return expected
	}
	if et != nil {
		return et
	}
	return checker.TypeUnit
}

func (b *builder) lowerBlock(blk *ast.BlockExpr, parent *localScope, expected checker.Type, curRet checker.Type) Block {
	if blk == nil {
		return Block{Ty: b.lowerType(expected)}
	}
	scope := newLocalScope(parent)
	stmts := make([]Stmt, 0, len(blk.Stmts))
	for _, st := range blk.Stmts {
		stmts = append(stmts, b.lowerStmt(st, scope, curRet))
	}
	var tail *Expr
	outTy := expected
	if blk.Tail != nil {
		te := b.lowerExpr(blk.Tail, scope, expected, curRet)
		tail = &te
		outTy = b.resolveExprType(blk.Tail, expected)
	} else {
		outTy = checker.TypeUnit
	}
	return Block{
		Stmts: stmts,
		Tail:  tail,
		Ty:    b.lowerType(outTy),
	}
}

func (b *builder) lowerStmt(st ast.Stmt, scope *localScope, curRet checker.Type) Stmt {
	switch s := st.(type) {
	case *ast.LetStmt:
		annTy := b.subType(b.checked.LetTypes[s])
		valTy := b.resolveExprType(s.Value, annTy)
		if annTy != nil && !checker.IsInvalid(annTy) && !checker.ContainsUnknown(annTy) {
			valTy = annTy
		}
		val := b.lowerExpr(s.Value, scope, valTy, curRet)
		if s.Name == "_" {
			return Stmt{
				Kind:      "Let",
				GoName:    "_",
				Ty:        b.lowerType(valTy),
				Val:       val,
				IsDiscard: true,
			}
		}
		goName := b.nextLocal(s.Name)
		scope.define(s.Name, localBinding{goName: goName, isMutPtr: false, ty: valTy})
		return Stmt{
			Kind:      "Let",
			GoName:    goName,
			Ty:        b.lowerType(valTy),
			Val:       val,
			IsDiscard: false,
		}
	case *ast.AssignStmt:
		targetTy := b.resolveExprType(s.Target, nil)
		tgt := b.lowerExpr(s.Target, scope, targetTy, curRet)
		val := b.lowerExpr(s.Value, scope, targetTy, curRet)
		return Stmt{
			Kind:   "Assign",
			Target: &tgt,
			Val:    val,
		}
	case *ast.ExprStmt:
		e := b.lowerExpr(s.Expr, scope, nil, curRet)
		return Stmt{
			Kind: "Expr",
			Val:  e,
		}
	}
	return Stmt{Kind: "Expr", Val: Expr{Kind: "UnitLit", Ty: TypeRef{Kind: "Unit"}}}
}

func (b *builder) lowerExpr(expr ast.Expr, scope *localScope, expected checker.Type, curRet checker.Type) Expr {
	if expr == nil {
		return Expr{Kind: "UnitLit", Ty: TypeRef{Kind: "Unit"}}
	}

	// 优先处理尾部默认/= auto 参数的单向适配（AdaptedFnInfo）
	if info, isAdapted := b.checked.AdaptedFns[expr]; isAdapted {
		return b.lowerAdaptedFn(expr, info, scope, expected)
	}

	switch e := expr.(type) {
	case *ast.IntLit:
		return Expr{Kind: "IntLit", IntVal: e.Value, Ty: TypeRef{Kind: "Int"}}
	case *ast.FloatLit:
		raw := e.Raw
		if raw == "" {
			raw = strconv.FormatFloat(e.Value, 'g', -1, 64)
		}
		return Expr{Kind: "FloatLit", FloatRaw: raw, Ty: TypeRef{Kind: "Float"}}
	case *ast.BoolLit:
		return Expr{Kind: "BoolLit", BoolVal: e.Value, Ty: TypeRef{Kind: "Bool"}}
	case *ast.StrLit:
		return Expr{Kind: "StrLit", StrVal: e.Value, Ty: TypeRef{Kind: "Str"}}
	case *ast.UnitLit:
		return Expr{Kind: "UnitLit", Ty: TypeRef{Kind: "Unit"}}
	case *ast.FStringExpr:
		return b.lowerFString(e, scope, curRet)
	case *ast.NoneLit:
		optTy := b.resolveExprType(e, expected)
		innerTy := checker.Type(checker.TypeUnit)
		if ot, ok := optTy.(*checker.OptType); ok {
			innerTy = ot.Inner
		}
		return Expr{Kind: "NoneLit", InnerTy: b.lowerType(innerTy), Ty: b.lowerType(optTy)}
	case *ast.SomeExpr:
		optTy := b.resolveExprType(e, expected)
		var innerExp checker.Type
		if ot, ok := optTy.(*checker.OptType); ok {
			innerExp = ot.Inner
		}
		v := b.lowerExpr(e.X, scope, innerExp, curRet)
		innerTy := b.resolveExprType(e.X, innerExp)
		return Expr{Kind: "SomeExpr", Val: &v, InnerTy: b.lowerType(innerTy), Ty: b.lowerType(optTy)}
	case *ast.OkExpr:
		resTy := b.resolveExprType(e, expected)
		var okExp, errExp checker.Type
		if rt, ok := resTy.(*checker.ResType); ok {
			okExp, errExp = rt.Ok, rt.Err
		}
		v := b.lowerExpr(e.X, scope, okExp, curRet)
		okTy := b.resolveExprType(e.X, okExp)
		return Expr{Kind: "OkExpr", Val: &v, OkTy: b.lowerType(okTy), ErrTy: b.lowerType(errExp), Ty: b.lowerType(resTy)}
	case *ast.ErrExpr:
		resTy := b.resolveExprType(e, expected)
		var okExp, errExp checker.Type
		if rt, ok := resTy.(*checker.ResType); ok {
			okExp, errExp = rt.Ok, rt.Err
		}
		v := b.lowerExpr(e.X, scope, errExp, curRet)
		errTy := b.resolveExprType(e.X, errExp)
		return Expr{Kind: "ErrExpr", Val: &v, OkTy: b.lowerType(okExp), ErrTy: b.lowerType(errTy), Ty: b.lowerType(resTy)}

	case *ast.IdentExpr:
		lb, ok := scope.lookup(e.Name)
		if !ok {
			return Expr{Kind: "UnitLit", Ty: TypeRef{Kind: "Unit"}}
		}
		// 若是第 3 阶 fn[T] 局部变量被隐式实例化为具体 fn(...)：生成方法值引用 v.Call_k
		if fnTy, isFn := lb.ty.(*checker.FnType); isFn && len(fnTy.TypeParams) > 0 {
			if rawInst, hasInst := b.checked.InstTypeArgs[e]; hasInst && len(rawInst) > 0 {
				instArgs := b.subTypes(rawInst)
				mName := b.rank3MethodFor(fnTy, instArgs)
				base := Expr{Kind: "Local", GoName: lb.goName, IsMutPtr: lb.isMutPtr, Ty: b.lowerType(lb.ty)}
				instFn := checker.InstantiateFn(fnTy, instArgs)
				return Expr{Kind: "Rank3MethodRef", Callee: &base, MethodName: mName, Ty: b.lowerType(instFn)}
			}
		}
		return Expr{Kind: "Local", GoName: lb.goName, IsMutPtr: lb.isMutPtr, Ty: b.lowerType(lb.ty)}

	case *ast.FieldExpr:
		return b.lowerFieldExpr(e, scope, expected, curRet)

	case *ast.GenericInstExpr:
		return b.lowerGenericInstExpr(e, scope, expected, curRet)

	case *ast.UnaryExpr:
		et := b.resolveExprType(e, expected)
		v := b.lowerExpr(e.X, scope, et, curRet)
		return Expr{Kind: "Unary", Op: string(e.Op), Val: &v, Ty: b.lowerType(et)}

	case *ast.BinaryExpr:
		et := b.resolveExprType(e, expected)
		lTy := b.resolveExprType(e.Left, nil)
		rTy := b.resolveExprType(e.Right, lTy)
		if checker.ContainsUnknown(lTy) {
			lTy = rTy
		}
		if e.Op == "??" {
			lExp := &checker.OptType{Inner: et}
			l := b.lowerExpr(e.Left, scope, lExp, curRet)
			r := b.lowerExpr(e.Right, scope, et, curRet)
			return Expr{Kind: "Coalesce", Left: &l, Right: &r, Ty: b.lowerType(et)}
		}
		l := b.lowerExpr(e.Left, scope, lTy, curRet)
		r := b.lowerExpr(e.Right, scope, rTy, curRet)
		return Expr{
			Kind:      "Binary",
			Op:        string(e.Op),
			Left:      &l,
			Right:     &r,
			OperandTy: b.lowerType(lTy),
			Ty:        b.lowerType(et),
		}

	case *ast.TryExpr:
		xTy := b.resolveExprType(e.X, nil)
		v := b.lowerExpr(e.X, scope, xTy, curRet)
		outTy := b.resolveExprType(e, expected)
		tf := b.makeTryFrame(e)
		if b.inTestTop && curRet == nil {
			// test 顶层上下文的 ?：遇 err 时直接以带错误详情与传播链的可捕获 Abort 终止当前测试
			return Expr{
				Kind:     "Try",
				Val:      &v,
				TryKind:  "test_res",
				TryFrame: tf,
				OkTy:     TypeRef{Kind: "Unit"},
				ErrTy:    TypeRef{Kind: "Unit"},
				Ty:       b.lowerType(outTy),
			}
		}
		switch xTy.(type) {
		case *checker.OptType:
			var retOk checker.Type = checker.TypeUnit
			if ro, ok := curRet.(*checker.OptType); ok {
				retOk = ro.Inner
			}
			return Expr{
				Kind:     "Try",
				Val:      &v,
				TryKind:  "opt",
				TryFrame: tf,
				OkTy:     b.lowerType(retOk),
				ErrTy:    TypeRef{Kind: "Unit"},
				Ty:       b.lowerType(outTy),
			}
		default:
			var retOk, retErr checker.Type = checker.TypeUnit, checker.TypeUnit
			wrapCF := false
			if rr, ok := curRet.(*checker.ResType); ok {
				retOk, retErr = rr.Ok, rr.Err
				wrapCF = checker.IsCoreFail(rr.Err)
			}
			return Expr{
				Kind:         "Try",
				Val:          &v,
				TryKind:      "res",
				WrapCoreFail: wrapCF,
				TryFrame:     tf,
				OkTy:         b.lowerType(retOk),
				ErrTy:        b.lowerType(retErr),
				Ty:           b.lowerType(outTy),
			}
		}

	case *ast.ListLit:
		lt := b.resolveExprType(e, expected)
		var elemTy checker.Type = checker.TypeUnit
		if l, ok := lt.(*checker.ListType); ok {
			elemTy = l.Elem
		}
		elems := make([]Expr, len(e.Elems))
		for i, el := range e.Elems {
			elems[i] = b.lowerExpr(el, scope, elemTy, curRet)
		}
		return Expr{Kind: "ListLit", InnerTy: b.lowerType(elemTy), Elems: elems, Ty: b.lowerType(lt)}

	case *ast.MapLit:
		mt := b.resolveExprType(e, expected)
		var kTy, vTy checker.Type = checker.TypeUnit, checker.TypeUnit
		if m, ok := mt.(*checker.MapType); ok {
			kTy, vTy = m.Key, m.Val
		}
		entries := make([]MapEntry, len(e.Entries))
		for i, en := range e.Entries {
			entries[i] = MapEntry{
				K: b.lowerExpr(en.Key, scope, kTy, curRet),
				V: b.lowerExpr(en.Value, scope, vTy, curRet),
			}
		}
		return Expr{
			Kind:    "MapLit",
			OkTy:    b.lowerType(kTy),
			ErrTy:   b.lowerType(vTy),
			Entries: entries,
			Ty:      b.lowerType(mt),
		}

	case *ast.RecordLit:
		return b.lowerRecordLit(e, scope, expected, curRet)

	case *ast.PipeExpr:
		return b.lowerPipeExpr(e, scope, expected, curRet)

	case *ast.CallExpr:
		return b.lowerCallExpr(e, nil, scope, expected, curRet, e)

	case *ast.FnLit:
		ft, _ := b.resolveExprType(e, expected).(*checker.FnType)
		fnScope := newLocalScope(scope)
		params := make([]ParamDecl, len(e.Params))
		for i, p := range e.Params {
			var pTy checker.Type = checker.TypeUnit
			if ft != nil && i < len(ft.Params) {
				pTy = ft.Params[i].Type
			}
			goName := b.nextLocal(p.Name)
			fnScope.define(p.Name, localBinding{goName: goName, isMutPtr: p.Mut, ty: pTy})
			params[i] = ParamDecl{Name: p.Name, GoName: goName, IsMut: p.Mut, Ty: b.lowerType(pTy)}
		}
		var retTy checker.Type = checker.TypeUnit
		if ft != nil {
			retTy = ft.Return
		}
		prevTestTop := b.inTestTop
		b.inTestTop = false
		body := b.lowerBlock(e.Body, fnScope, retTy, retTy)
		b.inTestTop = prevTestTop
		return Expr{
			Kind:   "FnLit",
			Params: params,
			RetTy:  b.lowerType(retTy),
			Block:  &body,
			Ty:     b.lowerType(ft),
		}

	case *ast.BlockExpr:
		blk := b.lowerBlock(e, scope, expected, curRet)
		return Expr{Kind: "BlockExpr", Block: &blk, Ty: blk.Ty}

	case *ast.IfExpr:
		et := b.resolveExprType(e, expected)
		cond := b.lowerExpr(e.Cond, scope, checker.TypeBool, curRet)
		thenBlk := b.lowerBlock(e.Then, scope, et, curRet)
		var elseBlk *Block
		if e.Else != nil {
			if eb, isBlk := e.Else.(*ast.BlockExpr); isBlk {
				lb := b.lowerBlock(eb, scope, et, curRet)
				elseBlk = &lb
			} else {
				ee := b.lowerExpr(e.Else, scope, et, curRet)
				lb := Block{Tail: &ee, Ty: b.lowerType(et)}
				elseBlk = &lb
			}
		}
		return Expr{
			Kind:    "IfExpr",
			Cond:    &cond,
			ThenBlk: &thenBlk,
			ElseBlk: elseBlk,
			Ty:      b.lowerType(et),
		}

	case *ast.MatchExpr:
		et := b.resolveExprType(e, expected)
		tTy := b.resolveExprType(e.Target, nil)
		tgt := b.lowerExpr(e.Target, scope, tTy, curRet)
		arms := make([]MatchArm, len(e.Arms))
		for i, arm := range e.Arms {
			armScope := newLocalScope(scope)
			pat := b.lowerPattern(arm.Pattern, tTy, armScope)
			var guard *Expr
			if arm.Guard != nil {
				ge := b.lowerExpr(arm.Guard, armScope, checker.TypeBool, curRet)
				guard = &ge
			}
			body := b.lowerExpr(arm.Body, armScope, et, curRet)
			arms[i] = MatchArm{Pat: pat, Guard: guard, Body: body}
		}
		return Expr{
			Kind:     "MatchExpr",
			Target:   &tgt,
			TargetTy: b.lowerType(tTy),
			Arms:     arms,
			Ty:       b.lowerType(et),
		}

	case *ast.WhileExpr:
		cond := b.lowerExpr(e.Cond, scope, checker.TypeBool, curRet)
		body := b.lowerBlock(e.Body, scope, checker.TypeUnit, curRet)
		return Expr{Kind: "WhileExpr", Cond: &cond, Block: &body, Ty: TypeRef{Kind: "Unit"}}

	case *ast.ForExpr:
		iterTy := b.resolveExprType(e.Iter, nil)
		iter := b.lowerExpr(e.Iter, scope, iterTy, curRet)
		var elemTy checker.Type = checker.TypeUnit
		isMap := false
		if lt, ok := iterTy.(*checker.ListType); ok {
			elemTy = lt.Elem
		} else if mt, ok := iterTy.(*checker.MapType); ok {
			elemTy = mt.Key
			isMap = true
		}
		loopScope := newLocalScope(scope)
		varGo := b.nextLocal(e.Var)
		if e.Var != "_" {
			loopScope.define(e.Var, localBinding{goName: varGo, isMutPtr: false, ty: elemTy})
		} else {
			varGo = "_"
		}
		body := b.lowerBlock(e.Body, loopScope, checker.TypeUnit, curRet)
		return Expr{
			Kind:   "ForExpr",
			GoName: varGo,
			Iter:   &iter,
			IsMap:  isMap,
			Block:  &body,
			Ty:     TypeRef{Kind: "Unit"},
		}

	case *ast.RetExpr:
		var val *Expr
		if e.Value != nil {
			v := b.lowerExpr(e.Value, scope, curRet, curRet)
			val = &v
		}
		return Expr{Kind: "RetExpr", Val: val, RetTy: b.lowerType(curRet), Ty: b.lowerType(expected)}

	case *ast.BreakExpr:
		return Expr{Kind: "BreakExpr", Ty: b.lowerType(expected)}

	case *ast.ContinueExpr:
		return Expr{Kind: "ContinueExpr", Ty: b.lowerType(expected)}
	}
	return Expr{Kind: "UnitLit", Ty: TypeRef{Kind: "Unit"}}
}

func (b *builder) lowerFString(e *ast.FStringExpr, scope *localScope, curRet checker.Type) Expr {
	if len(e.Parts) == 0 {
		return Expr{Kind: "StrLit", StrVal: "", Ty: TypeRef{Kind: "Str"}}
	}
	elems := make([]Expr, 0, len(e.Parts))
	autos := b.checked.AutoArgs[e]
	for i, part := range e.Parts {
		if !part.IsExpr {
			if part.Text != "" {
				elems = append(elems, Expr{Kind: "StrLit", StrVal: part.Text, Ty: TypeRef{Kind: "Str"}})
			}
			continue
		}
		exprTy := b.resolveExprType(part.Expr, nil)
		valExpr := b.lowerExpr(part.Expr, scope, exprTy, curRet)
		if autos != nil {
			if dispAuto, ok := autos[fmt.Sprintf("%d", i)]; ok && dispAuto != nil {
				// core.Display[T] 记录字段 to_str: fn(T) -> str
				dispUID := ast.UnitID{PackageID: loader.PkgStdlib, FullName: "core.Display"}
				dispRec := &checker.RecordType{
					FullName:   "core.Display",
					Area:       "core",
					PackageID:  loader.PkgStdlib,
					TypeParams: []string{"T"},
					TypeArgs:   []checker.Type{exprTy},
				}
				dispVal := b.lowerResolvedAutoArg(dispAuto, dispRec, scope)
				b.enqueueType(dispUID)
				toStrFn := Expr{
					Kind:    "Field",
					Target:  &dispVal,
					GoField: MangleField("to_str"),
					Ty: TypeRef{
						Kind:     "Fn",
						FnParams: []FnParam{{Ty: b.lowerType(exprTy)}},
						FnRet:    &TypeRef{Kind: "Str"},
					},
				}
				elems = append(elems, Expr{
					Kind:   "Call",
					Callee: &toStrFn,
					CallArgs: []CallArg{{
						Val:         valExpr,
						NeedsFreeze: needsFreezeType(exprTy),
					}},
					// 先求值插值表达式（槽位 0），再求值 Display 提供者（-1），与解释器严格一致
					EvalOrder: []int{0, -1},
					Ty:        TypeRef{Kind: "Str"},
				})
				continue
			}
		}
		elems = append(elems, valExpr)
	}
	if len(elems) == 0 {
		return Expr{Kind: "StrLit", StrVal: "", Ty: TypeRef{Kind: "Str"}}
	}
	if len(elems) == 1 {
		return elems[0]
	}
	listVal := Expr{Kind: "ListLit", InnerTy: TypeRef{Kind: "Str"}, Elems: elems, Ty: TypeRef{Kind: "List", Inner: &TypeRef{Kind: "Str"}}}
	joinCallee := Expr{Kind: "FnRef", GoName: "dado_rt.StrJoin", Ty: TypeRef{Kind: "Str"}}
	return Expr{
		Kind:   "Call",
		Callee: &joinCallee,
		CallArgs: []CallArg{
			{Val: listVal, NeedsFreeze: false},
			{Val: Expr{Kind: "StrLit", StrVal: "", Ty: TypeRef{Kind: "Str"}}, NeedsFreeze: false},
		},
		Ty: TypeRef{Kind: "Str"},
	}
}

func (b *builder) lowerFieldExpr(e *ast.FieldExpr, scope *localScope, expected checker.Type, curRet checker.Type) Expr {
	// 1. 检查是否为枚举变体引用（area.Enum.Variant / area.Enum[T].Variant）
	if uid, ok := b.checked.ExprUnits[e]; ok {
		if u, exists := b.prog.ByID[uid]; exists {
			switch u.Kind {
			case ast.UnitType:
				if enumTmpl, isEnum := b.checked.Types[uid].(*checker.EnumType); isEnum {
					return b.lowerEnumVariantRef(e, uid, enumTmpl, expected)
				}
			case ast.UnitData:
				b.enqueueUnit(uid)
				et := b.resolveExprType(e, expected)
				ta := b.lowerTypeList(b.subTypes(b.checked.InstTypeArgs[e]), nil)
				return Expr{Kind: "DataRef", GoName: MangleUnit(uid), TypeArgs: ta, Ty: b.lowerType(et)}
			case ast.UnitPack, ast.UnitBridge, ast.UnitApp:
				// 检查是否被赋给第 3 阶多态 fn[T]
				if expFn, isExpFn := expected.(*checker.FnType); isExpFn && len(expFn.TypeParams) > 0 {
					adapterGo := b.ensureRank3Adapter(expFn, uid, false, "")
					return Expr{Kind: "Rank3Wrap", AdapterGo: adapterGo, Ty: b.lowerType(expFn)}
				}
				goName := MangleUnit(uid)
				if stdGo, isStd := stdlibBridgeGoName(uid); isStd {
					goName = stdGo
				} else {
					b.enqueueUnit(uid)
				}
				et := b.resolveExprType(e, expected)
				ta := b.lowerTypeList(b.subTypes(b.checked.InstTypeArgs[e]), nil)
				return Expr{Kind: "FnRef", GoName: goName, TypeArgs: ta, Ty: b.lowerType(et)}
			}
		}
	}

	// 2. 普通记录字段访问
	objTy := b.resolveExprType(e.X, nil)
	obj := b.lowerExpr(e.X, scope, objTy, curRet)
	fieldTy := b.resolveExprType(e, expected)
	isBoxed := false
	if rec, isRec := objTy.(*checker.RecordType); isRec && rec.FullName != "" {
		isBoxed = isRecordFieldDadoBoxed(b.checked, rec.UnitID(), e.Field)
	}
	fe := Expr{
		Kind:    "Field",
		Target:  &obj,
		GoField: MangleField(e.Field),
		IsBoxed: isBoxed,
		Ty:      b.lowerType(fieldTy),
	}
	// 若字段本身是第 3 阶 fn[T] 且被隐式实例化为具体函数：生成方法值引用
	if rec, isRec := objTy.(*checker.RecordType); isRec {
		if spec, ok := rec.FieldByName(e.Field); ok {
			if fnTy, isFn := spec.Type.(*checker.FnType); isFn && len(fnTy.TypeParams) > 0 {
				if rawInst, hasInst := b.checked.InstTypeArgs[e]; hasInst && len(rawInst) > 0 {
					instArgs := b.subTypes(rawInst)
					mName := b.rank3MethodFor(fnTy, instArgs)
					fe.Ty = b.lowerType(fnTy)
					return Expr{Kind: "Rank3MethodRef", Callee: &fe, MethodName: mName, Ty: b.lowerType(fieldTy)}
				}
			}
		}
	}
	return fe
}

func isBuiltinRuntimeEnum(uid ast.UnitID) bool {
	if uid.PackageID != loader.PkgStdlib {
		return false
	}
	switch uid.FullName {
	case "fs.OpenMode", "sync.SendStatus", "sync.RecvStatus":
		return true
	}
	return false
}

func (b *builder) lowerEnumVariantRef(e *ast.FieldExpr, uid ast.UnitID, enumTmpl *checker.EnumType, expected checker.Type) Expr {
	v, _ := enumTmpl.VariantByName(e.Field)
	if v == nil {
		return Expr{Kind: "UnitLit", Ty: TypeRef{Kind: "Unit"}}
	}
	if !isBuiltinRuntimeEnum(uid) {
		b.enqueueType(uid)
	}
	varGo := MangleEnumVariant(uid, v.Name)

	et := b.resolveExprType(e, expected)
	switch v.Kind {
	case ast.VariantUnit:
		var ta []TypeRef
		if enumTy, ok := et.(*checker.EnumType); ok {
			ta = b.lowerTypeList(enumTy.TypeArgs, nil)
		}
		return Expr{Kind: "EnumUnit", VariantGo: varGo, TypeArgs: ta, Ty: b.lowerType(et)}
	case ast.VariantTuple:
		// 检查是否作为第 3 阶 fn[T] 值传递
		if expFn, isExpFn := expected.(*checker.FnType); isExpFn && len(expFn.TypeParams) > 0 {
			adapterGo := b.ensureRank3Adapter(expFn, uid, true, v.Name)
			return Expr{Kind: "Rank3Wrap", AdapterGo: adapterGo, Ty: b.lowerType(expFn)}
		}
		// 一等函数值：fn(T) -> Enum
		fnTy, _ := et.(*checker.FnType)
		var paramTy, retTy checker.Type = v.TupleType, enumTmpl
		var ta []TypeRef
		if fnTy != nil && len(fnTy.Params) == 1 {
			paramTy = fnTy.Params[0].Type
			retTy = fnTy.Return
			if rtEnum, ok := fnTy.Return.(*checker.EnumType); ok {
				ta = b.lowerTypeList(rtEnum.TypeArgs, nil)
			}
		}
		return Expr{
			Kind:      "EnumTupleCtor",
			VariantGo: varGo,
			TypeArgs:  ta,
			ParamTy:   b.lowerType(paramTy),
			RetTy:     b.lowerType(retTy),
			IsBoxed:   isEnumTupleDadoBoxed(b.checked, uid, v.Name),
			Ty:        b.lowerType(et),
		}
	}
	return Expr{Kind: "UnitLit", Ty: TypeRef{Kind: "Unit"}}
}

func (b *builder) lowerGenericInstExpr(e *ast.GenericInstExpr, scope *localScope, expected checker.Type, curRet checker.Type) Expr {
	resolved := b.subTypes(b.checked.InstTypeArgs[e])
	if uid, ok := b.checked.ExprUnits[e]; ok {
		if u, exists := b.prog.ByID[uid]; exists {
			et := b.resolveExprType(e, expected)
			ta := b.lowerTypeList(resolved, nil)
			if u.Kind == ast.UnitData {
				b.enqueueUnit(uid)
				return Expr{Kind: "DataRef", GoName: MangleUnit(uid), TypeArgs: ta, Ty: b.lowerType(et)}
			}
			goName := MangleUnit(uid)
			if stdGo, isStd := stdlibBridgeGoName(uid); isStd {
				goName = stdGo
			} else {
				b.enqueueUnit(uid)
			}
			return Expr{Kind: "FnRef", GoName: goName, TypeArgs: ta, Ty: b.lowerType(et)}
		}
	}
	// 对第 3 阶 fn[T] 变量显式实例化：picker[int] -> v_picker.Call_k
	baseTy := b.resolveExprType(e.X, nil)
	if baseFn, ok := baseTy.(*checker.FnType); ok && len(baseFn.TypeParams) > 0 && len(resolved) > 0 {
		base := b.lowerExpr(e.X, scope, baseTy, curRet)
		mName := b.rank3MethodFor(baseFn, resolved)
		et := b.resolveExprType(e, expected)
		return Expr{Kind: "Rank3MethodRef", Callee: &base, MethodName: mName, Ty: b.lowerType(et)}
	}
	return b.lowerExpr(e.X, scope, expected, curRet)
}

func (b *builder) lowerRecordLit(e *ast.RecordLit, scope *localScope, expected checker.Type, curRet checker.Type) Expr {
	et := b.resolveExprType(e, expected)
	// 1. 枚举记录变体：Enum.Variant { ... }（按源码字段顺序求值以严格保真从左到右副作用顺序）
	if e.Variant != "" {
		enumTy, ok := et.(*checker.EnumType)
		if !ok {
			return Expr{Kind: "UnitLit", Ty: TypeRef{Kind: "Unit"}}
		}
		uid := enumTy.UnitID()
		b.enqueueType(uid)
		vSpec, _ := enumTy.VariantByName(e.Variant)
		var inits []FieldInit
		if vSpec != nil {
			for _, fi := range e.Fields {
				sf, found := vSpec.FieldByName(fi.Name)
				if !found {
					continue
				}
				inits = append(inits, FieldInit{
					GoName:      MangleField(sf.Name),
					Val:         b.lowerExpr(fi.Value, scope, sf.Type, curRet),
					NeedsFreeze: b.needsFreeze(sf.Type),
					IsBoxed:     isEnumFieldDadoBoxed(b.checked, uid, e.Variant, sf.Name),
				})
			}
		}
		return Expr{
			Kind:      "EnumRecord",
			VariantGo: MangleEnumVariant(uid, e.Variant),
			TypeArgs:  b.lowerTypeList(enumTy.TypeArgs, nil),
			Fields:    inits,
			Ty:        b.lowerType(enumTy),
		}
	}

	// 2. 具名记录或匿名记录 rec { ... }（按源码字段顺序求值以严格保真从左到右副作用顺序）
	recTy, ok := et.(*checker.RecordType)
	if !ok {
		return Expr{Kind: "UnitLit", Ty: TypeRef{Kind: "Unit"}}
	}
	if recTy.FullName == "" {
		tr := b.lowerAnonRecType(recTy)
		inits := make([]FieldInit, 0, len(e.Fields))
		for _, fi := range e.Fields {
			sf, found := recTy.FieldByName(fi.Name)
			if !found {
				continue
			}
			inits = append(inits, FieldInit{
				GoName:      MangleField(sf.Name),
				Val:         b.lowerExpr(fi.Value, scope, sf.Type, curRet),
				NeedsFreeze: b.needsFreeze(sf.Type),
			})
		}
		return Expr{
			Kind:     "RecordLit",
			GoName:   tr.GoName,
			TypeArgs: tr.TypeArgs,
			Fields:   inits,
			Ty:       tr,
		}
	}

	uid := recTy.UnitID()
	goName := MangleUnit(uid)
	if uid.PackageID == loader.PkgStdlib {
		switch uid.FullName {
		case "core.Fail":
			goName = "dado_rt.CoreFail"
		case "sys.ExecResult":
			goName = "dado_rt.ExecResult"
		default:
			b.enqueueType(uid)
		}
	} else {
		b.enqueueType(uid)
	}
	inits := make([]FieldInit, 0, len(e.Fields))
	for _, fi := range e.Fields {
		sf, found := recTy.FieldByName(fi.Name)
		if !found {
			continue
		}
		inits = append(inits, FieldInit{
			GoName:      MangleField(sf.Name),
			Val:         b.lowerExpr(fi.Value, scope, sf.Type, curRet),
			NeedsFreeze: b.needsFreeze(sf.Type),
			IsBoxed:     isRecordFieldDadoBoxed(b.checked, uid, sf.Name),
		})
	}
	return Expr{
		Kind:     "RecordLit",
		GoName:   goName,
		TypeArgs: b.lowerTypeList(recTy.TypeArgs, nil),
		Fields:   inits,
		Ty:       b.lowerType(recTy),
	}
}

func (b *builder) lowerPipeExpr(e *ast.PipeExpr, scope *localScope, expected checker.Type, curRet checker.Type) Expr {
	if ce, isCall := e.Right.(*ast.CallExpr); isCall {
		return b.lowerCallExpr(ce, e.Left, scope, expected, curRet, ce)
	}
	synth := &ast.CallExpr{Callee: e.Right, Span: e.Span}
	return b.lowerCallExpr(synth, e.Left, scope, expected, curRet, e)
}

func (b *builder) isDirectMutPtrArg(argExpr ast.Expr, scope *localScope) bool {
	id, ok := argExpr.(*ast.IdentExpr)
	if !ok {
		return false
	}
	lb, exists := scope.lookup(id.Name)
	return exists && lb.isMutPtr
}

func (b *builder) lowerCallExpr(e *ast.CallExpr, pipedExpr ast.Expr, scope *localScope, expected checker.Type, curRet checker.Type, callNode ast.Expr) Expr {
	// 0. 特殊处理纯度断言 assert.is_pure(area.name)：编译期求值，不纯则编译为 AssertFail
	if callNode != nil && b.checked.PureCheckTargets != nil {
		if pureTarget, ok := b.checked.PureCheckTargets[callNode]; ok {
			pi := b.checked.Purity[pureTarget]
			if pi == nil || pi.IsPure() {
				return Expr{Kind: "UnitLit", Ty: TypeRef{Kind: "Unit"}}
			}
			loc := ""
			if b.curUnitPkgID != loader.PkgStdlib {
				sp := callNode.GetSpan()
				loc = b.formatUserLoc(sp.File, sp.Line)
			}
			failCallee := Expr{Kind: "FnRef", GoName: "dado_rt.AssertFail", Ty: TypeRef{Kind: "Unit"}}
			msg := fmt.Sprintf("断言失败 assert.is_pure: %s 非纯计算（%s）", pureTarget.FullName, pi.Label())
			return Expr{
				Kind:      "Call",
				Callee:    &failCallee,
				CallArgs:  []CallArg{{Val: Expr{Kind: "StrLit", StrVal: msg, Ty: TypeRef{Kind: "Str"}}}},
				EvalOrder: []int{0},
				AssertLoc: loc,
				Ty:        TypeRef{Kind: "Unit"},
			}
		}
	}

	outTy := b.resolveExprType(callNode, expected)

	// 1. 直接调用 1 数据枚举变体构造器：area.Enum.Variant(x) -> EnumTuple
	if fe, isFE := e.Callee.(*ast.FieldExpr); isFE {
		if uid, ok := b.checked.ExprUnits[fe]; ok {
			if u, exists := b.prog.ByID[uid]; exists && u.Kind == ast.UnitType {
				if enumTy, isEnum := outTy.(*checker.EnumType); isEnum {
					vSpec, _ := enumTy.VariantByName(fe.Field)
					if vSpec != nil && vSpec.Kind == ast.VariantTuple {
						b.enqueueType(uid)
						var argExpr ast.Expr
						if pipedExpr != nil {
							argExpr = pipedExpr
						} else if len(e.Args) == 1 {
							argExpr = e.Args[0].Value
						}
						v := b.lowerExpr(argExpr, scope, vSpec.TupleType, curRet)
						return Expr{
							Kind:        "EnumTuple",
							VariantGo:   MangleEnumVariant(uid, vSpec.Name),
							TypeArgs:    b.lowerTypeList(enumTy.TypeArgs, nil),
							Val:         &v,
							NeedsFreeze: b.needsFreeze(vSpec.TupleType),
							IsBoxed:     isEnumTupleDadoBoxed(b.checked, uid, vSpec.Name),
							Ty:          b.lowerType(enumTy),
						}
					}
				}
			}
		}
	}

	// 2. 直接调用 pack / bridge / app（支持默认参数与 = auto 完整补全）
	if targetUID, isDirect := b.directCallableUnit(e.Callee, scope); isDirect {
		u := b.prog.ByID[targetUID]
		sig := b.checked.UnitSigs[targetUID]
		var callTA []checker.Type
		if ta, ok := b.checked.CallTypeArgs[callNode]; ok && len(ta) > 0 {
			callTA = ta
		} else if ta, ok := b.checked.InstTypeArgs[e.Callee]; ok && len(ta) > 0 {
			callTA = ta
		}
		callTA = b.subTypes(callTA)
		activeSig := sig
		if len(sig.TypeParams) > 0 && len(callTA) == len(sig.TypeParams) {
			activeSig = checker.InstantiateFn(sig, callTA)
		}

		goName := MangleUnit(targetUID)
		if stdGo, isStd := stdlibBridgeGoName(targetUID); isStd {
			goName = stdGo
		} else {
			b.enqueueUnit(targetUID)
		}
		noFreeze := isReadOnlyNoFreezeBridge(targetUID)

		// 将 piped / 实参 / = auto / = default 映射到形参槽位，同时记录精确从左到右求值顺序
		supplied := make([]*ast.CallArg, len(u.Params))
		evalOrder := make([]int, 0, len(u.Params))
		inOrder := make([]bool, len(u.Params))
		var pipedSlot bool
		if pipedExpr != nil && len(u.Params) > 0 {
			pipedSlot = true
			evalOrder = append(evalOrder, 0)
			inOrder[0] = true
		}
		for i := range e.Args {
			a := &e.Args[i]
			pIdx := -1
			if a.Name != "" {
				for j, p := range u.Params {
					if p.Name == a.Name {
						pIdx = j
						break
					}
				}
			} else if pipedExpr == nil {
				pIdx = i
			}
			if pIdx >= 0 && pIdx < len(supplied) {
				supplied[pIdx] = a
				if !inOrder[pIdx] {
					evalOrder = append(evalOrder, pIdx)
					inOrder[pIdx] = true
				}
			}
		}
		for i := range u.Params {
			if !inOrder[i] {
				evalOrder = append(evalOrder, i)
			}
		}

		autos := b.checked.AutoArgs[callNode]
		callArgs := make([]CallArg, len(u.Params))
		for i, p := range u.Params {
			pTy := activeSig.Params[i].Type
			nf := !noFreeze && !p.Mut && needsFreezeType(pTy)
			if i == 0 && pipedSlot {
				callArgs[i] = CallArg{
					IsMut:       false,
					Val:         b.lowerExpr(pipedExpr, scope, pTy, curRet),
					NeedsFreeze: nf,
				}
			} else if supplied[i] != nil {
				a := supplied[i]
				callArgs[i] = CallArg{
					IsMut:       p.Mut,
					Val:         b.lowerExpr(a.Value, scope, pTy, curRet),
					IsDirectPtr: p.Mut && b.isDirectMutPtrArg(a.Value, scope),
					NeedsFreeze: nf,
				}
			} else if p.IsAuto && autos != nil && autos[p.Name] != nil {
				callArgs[i] = CallArg{
					IsMut:       false,
					Val:         b.lowerResolvedAutoArg(autos[p.Name], pTy, scope),
					NeedsFreeze: false,
				}
			} else if p.Default != nil {
				var de Expr
				b.withUnitContext(u, func() {
					b.withTypeSub(sig.TypeParams, callTA, func() {
						de = b.lowerExpr(p.Default, nil, pTy, nil)
					})
				})
				callArgs[i] = CallArg{
					IsMut:       false,
					Val:         de,
					NeedsFreeze: nf,
				}
			}
		}

		assertLoc := ""
		if b.curUnitPkgID != loader.PkgStdlib && targetUID.PackageID == loader.PkgStdlib && strings.HasPrefix(targetUID.FullName, "assert.") {
			sp := callNode.GetSpan()
			assertLoc = b.formatUserLoc(sp.File, sp.Line)
		}

		calleeExpr := Expr{
			Kind:     "FnRef",
			GoName:   goName,
			TypeArgs: b.lowerTypeList(callTA, nil),
			Ty:       b.lowerType(activeSig),
		}
		return Expr{
			Kind:      "Call",
			Callee:    &calleeExpr,
			CallArgs:  callArgs,
			EvalOrder: evalOrder,
			AssertLoc: assertLoc,
			Ty:        b.lowerType(outTy),
		}
	}

	// 3. 间接调用：局部函数值 / 闭包 / 记录字段函数 / 第 3 阶 fn[T]
	calleeTy := b.resolveExprType(e.Callee, nil)
	fnTy, _ := calleeTy.(*checker.FnType)
	if fnTy == nil {
		return Expr{Kind: "UnitLit", Ty: b.lowerType(outTy)}
	}

	assertLoc := ""
	if b.isTestRunner && b.curUnitPkgID != loader.PkgStdlib && callNode != nil {
		sp := callNode.GetSpan()
		assertLoc = b.formatUserLoc(sp.File, sp.Line)
	}

	// 3a. 第 3 阶 fn[T] 隐式实例化调用：f(1) -> f.Call_0(ctx, 1)
	if len(fnTy.TypeParams) > 0 {
		callTA := b.subTypes(b.checked.CallTypeArgs[callNode])
		activeSig := checker.InstantiateFn(fnTy, callTA)
		mName := b.rank3MethodFor(fnTy, callTA)
		calleeExpr := b.lowerExpr(e.Callee, scope, calleeTy, curRet)
		callArgs, evalOrder := b.lowerIndirectCallArgs(activeSig, e.Args, pipedExpr, scope, curRet)
		if pipedExpr != nil && len(evalOrder) > 0 && evalOrder[0] == 0 {
			// 管道调用先求值左值（槽位 0），再求值右侧 callee（-1），最后其余实参
			eo := make([]int, 0, len(evalOrder)+1)
			eo = append(eo, 0, -1)
			eo = append(eo, evalOrder[1:]...)
			evalOrder = eo
		}
		return Expr{
			Kind:       "Rank3Call",
			Callee:     &calleeExpr,
			MethodName: mName,
			CallArgs:   callArgs,
			EvalOrder:  evalOrder,
			AssertLoc:  assertLoc,
			Ty:         b.lowerType(outTy),
		}
	}

	// 3b. 普通 FnType 间接调用
	calleeExpr := b.lowerExpr(e.Callee, scope, calleeTy, curRet)
	callArgs, evalOrder := b.lowerIndirectCallArgs(fnTy, e.Args, pipedExpr, scope, curRet)
	if pipedExpr != nil && len(evalOrder) > 0 && evalOrder[0] == 0 {
		eo := make([]int, 0, len(evalOrder)+1)
		eo = append(eo, 0, -1)
		eo = append(eo, evalOrder[1:]...)
		evalOrder = eo
	}
	return Expr{
		Kind:      "Call",
		Callee:    &calleeExpr,
		CallArgs:  callArgs,
		EvalOrder: evalOrder,
		AssertLoc: assertLoc,
		Ty:        b.lowerType(outTy),
	}
}

func (b *builder) lowerIndirectCallArgs(sig *checker.FnType, args []ast.CallArg, pipedExpr ast.Expr, scope *localScope, curRet checker.Type) ([]CallArg, []int) {
	n := len(sig.Params)
	callArgs := make([]CallArg, n)
	supplied := make([]*ast.CallArg, n)
	evalOrder := make([]int, 0, n)
	inOrder := make([]bool, n)
	if pipedExpr != nil && n > 0 {
		pTy := sig.Params[0].Type
		callArgs[0] = CallArg{
			Val:         b.lowerExpr(pipedExpr, scope, pTy, curRet),
			NeedsFreeze: needsFreezeType(pTy),
		}
		evalOrder = append(evalOrder, 0)
		inOrder[0] = true
	}
	for i := range args {
		a := &args[i]
		pIdx := -1
		if a.Name != "" {
			for j, p := range sig.Params {
				if p.Name == a.Name {
					pIdx = j
					break
				}
			}
			// 1 参 FnType 忽略形参名（别名映射到槽位 0）
			if pIdx < 0 && n == 1 && pipedExpr == nil {
				pIdx = 0
			}
		} else if pipedExpr == nil {
			pIdx = i
		}
		if pIdx >= 0 && pIdx < n {
			supplied[pIdx] = a
			if !inOrder[pIdx] {
				evalOrder = append(evalOrder, pIdx)
				inOrder[pIdx] = true
			}
		}
	}
	for i := 0; i < n; i++ {
		if !inOrder[i] {
			evalOrder = append(evalOrder, i)
		}
	}
	for i, p := range sig.Params {
		if i == 0 && pipedExpr != nil {
			continue
		}
		if a := supplied[i]; a != nil {
			callArgs[i] = CallArg{
				IsMut:       p.Mut,
				Val:         b.lowerExpr(a.Value, scope, p.Type, curRet),
				IsDirectPtr: p.Mut && b.isDirectMutPtrArg(a.Value, scope),
				NeedsFreeze: !p.Mut && needsFreezeType(p.Type),
			}
		}
	}
	return callArgs, evalOrder
}

func (b *builder) directCallableUnit(callee ast.Expr, scope *localScope) (ast.UnitID, bool) {
	if gi, ok := callee.(*ast.GenericInstExpr); ok {
		if uid, has := b.checked.ExprUnits[gi]; has {
			if u, exists := b.prog.ByID[uid]; exists && (u.Kind == ast.UnitPack || u.Kind == ast.UnitBridge || u.Kind == ast.UnitApp) {
				return uid, true
			}
		}
		return ast.UnitID{}, false
	}
	if fe, ok := callee.(*ast.FieldExpr); ok {
		if id, isID := fe.X.(*ast.IdentExpr); isID {
			if _, isLocal := scope.lookup(id.Name); isLocal {
				return ast.UnitID{}, false
			}
		}
		if uid, has := b.checked.ExprUnits[fe]; has {
			if u, exists := b.prog.ByID[uid]; exists && (u.Kind == ast.UnitPack || u.Kind == ast.UnitBridge || u.Kind == ast.UnitApp) {
				return uid, true
			}
		}
	}
	return ast.UnitID{}, false
}

func (b *builder) lowerResolvedAutoArg(arg *checker.ResolvedAutoArg, needTy checker.Type, scope *localScope) Expr {
	if arg == nil {
		return Expr{Kind: "UnitLit", Ty: b.lowerType(needTy)}
	}
	switch arg.Kind {
	case checker.AutoArgLocal:
		if lb, ok := scope.lookup(arg.Name); ok {
			return Expr{Kind: "Local", GoName: lb.goName, IsMutPtr: lb.isMutPtr, Ty: b.lowerType(needTy)}
		}
		return Expr{Kind: "Local", GoName: MangleLocal(arg.Name, 0), Ty: b.lowerType(needTy)}
	case checker.AutoArgData:
		b.enqueueUnit(arg.TargetID)
		return Expr{
			Kind:     "DataRef",
			GoName:   MangleUnit(arg.TargetID),
			TypeArgs: b.lowerTypeList(b.subTypes(arg.TypeArgs), nil),
			Ty:       b.lowerType(needTy),
		}
	case checker.AutoArgPackCall:
		b.enqueueUnit(arg.TargetID)
		u := b.prog.ByID[arg.TargetID]
		sig := b.checked.UnitSigs[arg.TargetID]
		ta := b.subTypes(arg.TypeArgs)
		activeSig := sig
		if sig != nil && len(sig.TypeParams) > 0 && len(ta) == len(sig.TypeParams) {
			activeSig = checker.InstantiateFn(sig, ta)
		}
		callArgs := make([]CallArg, len(u.Params))
		for i, p := range u.Params {
			pTy := activeSig.Params[i].Type
			if p.IsAuto && arg.SubArgs != nil && arg.SubArgs[p.Name] != nil {
				callArgs[i] = CallArg{Val: b.lowerResolvedAutoArg(arg.SubArgs[p.Name], pTy, scope)}
			} else if p.Default != nil {
				var de Expr
				b.withUnitContext(u, func() {
					b.withTypeSub(sig.TypeParams, ta, func() {
						de = b.lowerExpr(p.Default, nil, pTy, nil)
					})
				})
				callArgs[i] = CallArg{Val: de}
			}
		}
		callee := Expr{
			Kind:     "FnRef",
			GoName:   MangleUnit(arg.TargetID),
			TypeArgs: b.lowerTypeList(ta, nil),
			Ty:       b.lowerType(activeSig),
		}
		return Expr{
			Kind:     "Call",
			Callee:   &callee,
			CallArgs: callArgs,
			Ty:       b.lowerType(needTy),
		}
	case checker.AutoArgSynthCodec:
		ce := b.lowerCodecAutoArg(arg, scope)
		return Expr{Kind: "SynthCodec", Codec: &ce, Ty: b.lowerType(needTy)}
	}
	return Expr{Kind: "UnitLit", Ty: b.lowerType(needTy)}
}

// lowerAdaptedFn 遵循规范 §3.2：外层 IIFE 立即捕获 = auto，内层闭包每次调用重新求值省略的 = default 表达式。
func (b *builder) lowerAdaptedFn(expr ast.Expr, info *checker.AdaptedFnInfo, scope *localScope, expected checker.Type) Expr {
	u := b.prog.ByID[info.TargetID]
	sig := b.checked.UnitSigs[info.TargetID]
	ta := b.subTypes(info.TypeArgs)
	activeSig := sig
	if sig != nil && len(sig.TypeParams) > 0 && len(ta) == len(sig.TypeParams) {
		activeSig = checker.InstantiateFn(sig, ta)
	}
	targetGo := MangleUnit(info.TargetID)
	if stdGo, isStd := stdlibBridgeGoName(info.TargetID); isStd {
		targetGo = stdGo
	} else {
		b.enqueueUnit(info.TargetID)
	}

	k := len(info.KeptParams)
	keptParams := make([]ParamDecl, k)
	for i := 0; i < k; i++ {
		p := activeSig.Params[i]
		keptParams[i] = ParamDecl{
			Name:   p.Name,
			GoName: b.nextLocal("ap_" + p.Name),
			IsMut:  p.Mut,
			Ty:     b.lowerType(p.Type),
		}
	}

	var captures []AutoCapture
	callArgs := make([]CallArg, len(u.Params))
	for i, p := range u.Params {
		pTy := activeSig.Params[i].Type
		if i < k {
			kp := keptParams[i]
			callArgs[i] = CallArg{
				IsMut:       kp.IsMut,
				Val:         Expr{Kind: "Local", GoName: kp.GoName, IsMutPtr: kp.IsMut, Ty: kp.Ty},
				IsDirectPtr: kp.IsMut,
				NeedsFreeze: false,
			}
		} else if p.IsAuto && info.ResolvedAutos != nil && info.ResolvedAutos[p.Name] != nil {
			capGo := b.nextLocal("auto_" + p.Name)
			capVal := b.lowerResolvedAutoArg(info.ResolvedAutos[p.Name], pTy, scope)
			captures = append(captures, AutoCapture{
				GoName: capGo,
				Ty:     b.lowerType(pTy),
				Val:    capVal,
			})
			callArgs[i] = CallArg{
				Val: Expr{Kind: "Local", GoName: capGo, Ty: b.lowerType(pTy)},
			}
		} else if p.Default != nil {
			// 在内层闭包体中每次调用重新求值默认表达式（绝不提前冻结）
			var de Expr
			b.withUnitContext(u, func() {
				b.withTypeSub(sig.TypeParams, ta, func() {
					de = b.lowerExpr(p.Default, nil, pTy, nil)
				})
			})
			callArgs[i] = CallArg{
				Val:         de,
				NeedsFreeze: needsFreezeType(pTy),
			}
		}
	}

	et := b.resolveExprType(expr, expected)
	return Expr{
		Kind:       "AdaptedFn",
		GoName:     targetGo,
		TypeArgs:   b.lowerTypeList(ta, nil),
		KeptParams: keptParams,
		Captures:   captures,
		CallArgs:   callArgs,
		RetTy:      b.lowerType(activeSig.Return),
		Ty:         b.lowerType(et),
	}
}

func (b *builder) lowerPattern(pat ast.Pattern, targetTy checker.Type, armScope *localScope) Pattern {
	switch p := pat.(type) {
	case *ast.WildcardPat:
		return Pattern{Kind: "Wild"}
	case *ast.BindPat:
		goName := b.nextLocal(p.Name)
		armScope.define(p.Name, localBinding{goName: goName, isMutPtr: false, ty: targetTy})
		return Pattern{Kind: "Bind", GoName: goName, Ty: b.lowerType(targetTy)}
	case *ast.NonePat:
		return Pattern{Kind: "None"}
	case *ast.SomePat:
		var innerTy checker.Type = checker.TypeUnit
		if ot, ok := targetTy.(*checker.OptType); ok {
			innerTy = ot.Inner
		}
		in := b.lowerPattern(p.Inner, innerTy, armScope)
		it := b.lowerType(innerTy)
		return Pattern{Kind: "Some", Inner: &in, InnerTy: &it}
	case *ast.OkPat:
		var okTy checker.Type = checker.TypeUnit
		if rt, ok := targetTy.(*checker.ResType); ok {
			okTy = rt.Ok
		}
		in := b.lowerPattern(p.Inner, okTy, armScope)
		it := b.lowerType(okTy)
		return Pattern{Kind: "Ok", Inner: &in, InnerTy: &it}
	case *ast.ErrPat:
		var errTy checker.Type = checker.TypeUnit
		if rt, ok := targetTy.(*checker.ResType); ok {
			errTy = rt.Err
		}
		in := b.lowerPattern(p.Inner, errTy, armScope)
		it := b.lowerType(errTy)
		return Pattern{Kind: "Err", Inner: &in, InnerTy: &it}
	case *ast.LitPat:
		le := b.lowerExpr(p.Value, armScope, targetTy, nil)
		return Pattern{Kind: "Lit", LitExpr: &le}
	case *ast.EnumPat:
		enumTy, ok := targetTy.(*checker.EnumType)
		if !ok {
			return Pattern{Kind: "Wild"}
		}
		uid := enumTy.UnitID()
		if !isBuiltinRuntimeEnum(uid) {
			b.enqueueType(uid)
		}
		varGo := MangleEnumVariant(uid, p.Variant)
		vSpec, _ := enumTy.VariantByName(p.Variant)
		ta := b.lowerTypeList(enumTy.TypeArgs, nil)
		out := Pattern{
			Kind:      "Enum",
			VariantGo: varGo,
			TypeArgs:  ta,
		}
		switch p.Kind {
		case ast.VariantUnit:
			out.EnumKind = "unit"
		case ast.VariantTuple:
			out.EnumKind = "tuple"
			out.TupleIsBoxed = isEnumTupleDadoBoxed(b.checked, uid, p.Variant)
			var tTy checker.Type = checker.TypeUnit
			if vSpec != nil {
				tTy = vSpec.TupleType
			}
			in := b.lowerPattern(p.Inner, tTy, armScope)
			it := b.lowerType(tTy)
			out.Inner = &in
			out.InnerTy = &it
		case ast.VariantRecord:
			out.EnumKind = "record"
			for _, fp := range p.Fields {
				var fTy checker.Type = checker.TypeUnit
				if vSpec != nil {
					if sf, ok := vSpec.FieldByName(fp.Name); ok {
						fTy = sf.Type
					}
				}
				out.Fields = append(out.Fields, FieldPat{
					GoName:  MangleField(fp.Name),
					IsBoxed: isEnumFieldDadoBoxed(b.checked, uid, p.Variant, fp.Name),
					Pat:     b.lowerPattern(fp.Pat, fTy, armScope),
				})
			}
		}
		return out
	case *ast.RecordPat:
		recTy, _ := targetTy.(*checker.RecordType)
		var recUID ast.UnitID
		if recTy != nil && recTy.FullName != "" {
			recUID = recTy.UnitID()
		}
		fields := make([]FieldPat, len(p.Fields))
		for i, fp := range p.Fields {
			var fTy checker.Type = checker.TypeUnit
			if recTy != nil {
				if sf, ok := recTy.FieldByName(fp.Name); ok {
					fTy = sf.Type
				}
			}
			fields[i] = FieldPat{
				GoName:  MangleField(fp.Name),
				IsBoxed: isRecordFieldDadoBoxed(b.checked, recUID, fp.Name),
				Pat:     b.lowerPattern(fp.Pat, fTy, armScope),
			}
		}
		return Pattern{Kind: "Record", Fields: fields}
	}
	return Pattern{Kind: "Wild"}
}

func (b *builder) makeTryFrame(e *ast.TryExpr) TryFrame {
	var file, unitName, pkgLabel string
	var line int
	if e != nil {
		file = e.Span.File
		line = e.Span.Line
	}
	pkgID := b.curUnitPkgID
	if b.curUnit != nil {
		unitName = b.curUnit.FullName()
		if pkgID == "" {
			pkgID = b.curUnit.PackageID
		}
		if file == "" {
			file = b.curUnit.File
		}
	}
	var pkgRootDir string
	if pkgID != "" && b.prog != nil {
		if pkg := b.prog.Packages[pkgID]; pkg != nil {
			pkgRootDir = pkg.RootDir
		}
	}
	if pkgID == loader.PkgStdlib {
		pkgLabel = "stdlib"
	} else if dep := loader.DepNameOf(pkgID); dep != "" {
		pkgLabel = dep
	}
	progRoot := ""
	if b.prog != nil {
		progRoot = b.prog.RootDir
	}
	relFile := ast.RelSourceFile(progRoot, pkgRootDir, file)
	call := ""
	if e != nil {
		call = ast.TryCallLabel(e.X)
	}
	return TryFrame{
		File: relFile,
		Line: line,
		Unit: unitName,
		Pkg:  pkgLabel,
		Call: call,
	}
}
