package fix

import (
	"dado/internal/ast"
	"dado/internal/checker"
	"dado/internal/loader"
	"dado/internal/token"
)

type pkgTarget struct {
	area string
	name string
}

// stdlibSynonymMap 严格对照 internal/stdlib/src/ 真实封面映射高频误写。
// 仅当原 area.name 在本工程、显式别名、外部依赖与标准库中均不存在时才触发。
var stdlibSynonymMap = map[string]pkgTarget{
	// str
	"str.length":      {area: "str", name: "len_chars"},
	"str.len":         {area: "str", name: "len_chars"},
	"str.lower":       {area: "str", name: "to_lower"},
	"str.toLowerCase": {area: "str", name: "to_lower"},
	"str.upper":       {area: "str", name: "to_upper"},
	"str.toUpperCase": {area: "str", name: "to_upper"},
	"str.startsWith":  {area: "str", name: "starts_with"},
	"str.endsWith":    {area: "str", name: "ends_with"},

	// list
	"list.length":  {area: "list", name: "len"},
	"list.append":  {area: "list", name: "push"},
	"list.isEmpty": {area: "list", name: "is_empty"},

	// map
	"map.length":       {area: "map", name: "len"},
	"map.size":         {area: "map", name: "len"},
	"map.contains":     {area: "map", name: "has"},
	"map.contains_key": {area: "map", name: "has"},
	"map.has_key":      {area: "map", name: "has"},
	"map.delete":       {area: "map", name: "del"},
	"map.remove":       {area: "map", name: "del"},

	// json / ddon
	"json.parse":     {area: "json", name: "decode"},
	"json.from_str":  {area: "json", name: "decode"},
	"json.stringify": {area: "json", name: "encode"},
	"json.to_str":    {area: "json", name: "encode"},
	"ddon.parse":     {area: "ddon", name: "decode"},
	"ddon.stringify": {area: "ddon", name: "encode"},

	// int / float
	"int.parse":      {area: "str", name: "to_int"},
	"int.from_str":   {area: "str", name: "to_int"},
	"float.parse":    {area: "str", name: "to_float"},
	"float.from_str": {area: "str", name: "to_float"},

	// bytes
	"bytes.length": {area: "bytes", name: "len"},
	"bytes.decode": {area: "bytes", name: "to_str"},
	"bytes.encode": {area: "bytes", name: "from_str"},

	// fs
	"fs.read_file":  {area: "fs", name: "read_text"},
	"fs.write_file": {area: "fs", name: "write_text"},
	"fs.delete":     {area: "fs", name: "remove"},
	"fs.unlink":     {area: "fs", name: "remove"},
	"fs.join":       {area: "fs", name: "path_join"},

	// sys
	"sys.println":  {area: "sys", name: "print"},
	"sys.eprintln": {area: "sys", name: "eprint"},
	"sys.getenv":   {area: "sys", name: "env"},
	"sys.now":      {area: "sys", name: "clock_now"},
}

type methodRewrite struct {
	pkgArea       string
	pkgName       string
	recvParamName string
	recvMut       bool
	extraParams   []string
}

// lookupMethodRewrite 严格依据 internal/stdlib/src/ 封面签名将核心内置类型方法调用映射为包调用。
func lookupMethodRewrite(recvTy checker.Type, method string) (methodRewrite, bool) {
	switch t := recvTy.(type) {
	case *checker.PrimType:
		switch t.Kind {
		case checker.PrimStr:
			switch method {
			case "trim":
				return methodRewrite{pkgArea: "str", pkgName: "trim", recvParamName: "text"}, true
			case "len", "length":
				return methodRewrite{pkgArea: "str", pkgName: "len_chars", recvParamName: "text"}, true
			case "to_lower", "lower", "toLowerCase":
				return methodRewrite{pkgArea: "str", pkgName: "to_lower", recvParamName: "text"}, true
			case "to_upper", "upper", "toUpperCase":
				return methodRewrite{pkgArea: "str", pkgName: "to_upper", recvParamName: "text"}, true
			case "chars":
				return methodRewrite{pkgArea: "str", pkgName: "chars", recvParamName: "text"}, true
			case "to_int":
				return methodRewrite{pkgArea: "str", pkgName: "to_int", recvParamName: "text"}, true
			case "to_float":
				return methodRewrite{pkgArea: "str", pkgName: "to_float", recvParamName: "text"}, true
			case "contains":
				return methodRewrite{pkgArea: "str", pkgName: "contains", recvParamName: "text", extraParams: []string{"sub"}}, true
			case "starts_with", "startsWith":
				return methodRewrite{pkgArea: "str", pkgName: "starts_with", recvParamName: "text", extraParams: []string{"prefix"}}, true
			case "ends_with", "endsWith":
				return methodRewrite{pkgArea: "str", pkgName: "ends_with", recvParamName: "text", extraParams: []string{"suffix"}}, true
			case "split":
				return methodRewrite{pkgArea: "str", pkgName: "split", recvParamName: "text", extraParams: []string{"sep"}}, true
			case "replace":
				return methodRewrite{pkgArea: "str", pkgName: "replace", recvParamName: "text", extraParams: []string{"old", "new"}}, true
			}
		case checker.PrimInt:
			switch method {
			case "to_str", "toString":
				return methodRewrite{pkgArea: "int", pkgName: "to_str", recvParamName: "val"}, true
			case "to_float":
				return methodRewrite{pkgArea: "int", pkgName: "to_float", recvParamName: "val"}, true
			}
		case checker.PrimFloat:
			switch method {
			case "to_str", "toString":
				return methodRewrite{pkgArea: "float", pkgName: "to_str", recvParamName: "val"}, true
			case "to_int":
				return methodRewrite{pkgArea: "float", pkgName: "to_int", recvParamName: "val"}, true
			}
		case checker.PrimBool:
			switch method {
			case "to_str", "toString":
				return methodRewrite{pkgArea: "bool", pkgName: "to_str", recvParamName: "val"}, true
			}
		}

	case *checker.ListType:
		switch method {
		case "len", "length":
			return methodRewrite{pkgArea: "list", pkgName: "len", recvParamName: "items"}, true
		case "is_empty", "isEmpty":
			return methodRewrite{pkgArea: "list", pkgName: "is_empty", recvParamName: "items"}, true
		case "first":
			return methodRewrite{pkgArea: "list", pkgName: "first", recvParamName: "items"}, true
		case "last":
			return methodRewrite{pkgArea: "list", pkgName: "last", recvParamName: "items"}, true
		case "reverse":
			return methodRewrite{pkgArea: "list", pkgName: "reverse", recvParamName: "items"}, true
		case "get":
			return methodRewrite{pkgArea: "list", pkgName: "get", recvParamName: "items", extraParams: []string{"at"}}, true
		case "at":
			return methodRewrite{pkgArea: "list", pkgName: "at", recvParamName: "items", extraParams: []string{"at"}}, true
		case "map":
			return methodRewrite{pkgArea: "list", pkgName: "map", recvParamName: "items", extraParams: []string{"f"}}, true
		case "filter":
			return methodRewrite{pkgArea: "list", pkgName: "filter", recvParamName: "items", extraParams: []string{"pred"}}, true
		case "join":
			if pt, ok := t.Elem.(*checker.PrimType); ok && pt.Kind == checker.PrimStr {
				return methodRewrite{pkgArea: "str", pkgName: "join", recvParamName: "items", extraParams: []string{"sep"}}, true
			}
		case "push", "append":
			return methodRewrite{pkgArea: "list", pkgName: "push", recvParamName: "items", recvMut: true, extraParams: []string{"val"}}, true
		case "pop":
			return methodRewrite{pkgArea: "list", pkgName: "pop", recvParamName: "items", recvMut: true}, true
		}

	case *checker.MapType:
		switch method {
		case "len", "length":
			return methodRewrite{pkgArea: "map", pkgName: "len", recvParamName: "items"}, true
		case "keys":
			return methodRewrite{pkgArea: "map", pkgName: "keys", recvParamName: "items"}, true
		case "get":
			return methodRewrite{pkgArea: "map", pkgName: "get", recvParamName: "items", extraParams: []string{"key"}}, true
		case "has", "contains", "contains_key":
			return methodRewrite{pkgArea: "map", pkgName: "has", recvParamName: "items", extraParams: []string{"key"}}, true
		case "set":
			return methodRewrite{pkgArea: "map", pkgName: "set", recvParamName: "items", recvMut: true, extraParams: []string{"key", "val"}}, true
		case "del", "delete", "remove":
			return methodRewrite{pkgArea: "map", pkgName: "del", recvParamName: "items", recvMut: true, extraParams: []string{"key"}}, true
		}

	case *checker.RecordType:
		if t.PackageID == loader.PkgStdlib && t.FullName == "bytes.Bytes" {
			switch method {
			case "len", "length":
				return methodRewrite{pkgArea: "bytes", pkgName: "len", recvParamName: "raw"}, true
			case "to_str":
				return methodRewrite{pkgArea: "bytes", pkgName: "to_str", recvParamName: "raw"}, true
			case "at":
				return methodRewrite{pkgArea: "bytes", pkgName: "at", recvParamName: "raw", extraParams: []string{"at"}}, true
			case "slice":
				return methodRewrite{pkgArea: "bytes", pkgName: "slice", recvParamName: "raw", extraParams: []string{"start", "end"}}, true
			}
		}

	case *checker.OptType:
		switch method {
		case "unwrap_or", "unwrapOr":
			return methodRewrite{pkgArea: "opt", pkgName: "unwrap_or", recvParamName: "val", extraParams: []string{"fallback"}}, true
		case "map":
			return methodRewrite{pkgArea: "opt", pkgName: "map", recvParamName: "val", extraParams: []string{"f"}}, true
		}

	case *checker.ResType:
		switch method {
		case "is_ok", "isOk":
			return methodRewrite{pkgArea: "res", pkgName: "is_ok", recvParamName: "result"}, true
		case "is_err", "isErr":
			return methodRewrite{pkgArea: "res", pkgName: "is_err", recvParamName: "result"}, true
		case "map":
			return methodRewrite{pkgArea: "res", pkgName: "map", recvParamName: "result", extraParams: []string{"f"}}, true
		}
	}
	return methodRewrite{}, false
}

type localBinding struct {
	stmt     *ast.LetStmt // 非 nil 表示当前函数内可升级 mut 的局部 let 声明
	paramMut bool         // true 表示显式声明为 mut 的函数/闭包形参
}

type varScope struct {
	parent    *varScope
	isFnBound bool
	vars      map[string]localBinding
}

func newVarScope(parent *varScope, isFnBound bool) *varScope {
	return &varScope{
		parent:    parent,
		isFnBound: isFnBound,
		vars:      make(map[string]localBinding),
	}
}

func (s *varScope) define(name string, stmt *ast.LetStmt) {
	if name == "" || name == "_" {
		return
	}
	s.vars[name] = localBinding{stmt: stmt}
}

func (s *varScope) defineParam(name string, isMut bool) {
	if name == "" || name == "_" {
		return
	}
	s.vars[name] = localBinding{paramMut: isMut}
}

func (s *varScope) isLocal(name string) bool {
	for cur := s; cur != nil; cur = cur.parent {
		if _, ok := cur.vars[name]; ok {
			return true
		}
	}
	return false
}

// lookupWithinFn 仅在当前函数/闭包边界内查找局部绑定，绝不跨 FnLit 边界触碰外层捕获变量。
func (s *varScope) lookupWithinFn(name string) (localBinding, bool) {
	for cur := s; cur != nil; cur = cur.parent {
		if b, ok := cur.vars[name]; ok {
			return b, true
		}
		if cur.isFnBound {
			return localBinding{}, false
		}
	}
	return localBinding{}, false
}

type l2Fixer struct {
	prog    *loader.Program
	res     *checker.Result
	unit    *ast.Unit
	changed bool
}

// fixUnitLayer2 对单个主工程单元执行第 2 层语义纠偏（绝不修改对外封面签名与函数形参）。
func fixUnitLayer2(prog *loader.Program, res *checker.Result, u *ast.Unit) bool {
	if u == nil {
		return false
	}
	f := &l2Fixer{prog: prog, res: res, unit: u}

	// Pass A: 同义词纠偏 + 方法调用转包调用 + 2+ 参数自动补齐命名参数
	rootScope := newVarScope(nil, true)
	for _, p := range u.Params {
		rootScope.defineParam(p.Name, p.Mut)
	}
	switch u.Kind {
	case ast.UnitPack, ast.UnitApp, ast.UnitTest:
		if u.Body != nil {
			f.walkBlockExpr(u.Body, rootScope)
		}
	case ast.UnitData:
		if u.DataExpr != nil {
			f.walkExpr(u.DataExpr, rootScope, false)
		}
	}

	// Pass B: 同作用域局部变量补 mut（在 Pass A 后执行以同步覆盖方法改写与命名补全引入的 mut 实参）
	mutScope := newVarScope(nil, true)
	for _, p := range u.Params {
		mutScope.defineParam(p.Name, p.Mut)
	}
	switch u.Kind {
	case ast.UnitPack, ast.UnitApp, ast.UnitTest:
		if u.Body != nil {
			f.upgradeMutBlock(u.Body, mutScope)
		}
	case ast.UnitData:
		if u.DataExpr != nil {
			f.upgradeMutExpr(u.DataExpr, mutScope)
		}
	}

	return f.changed
}

func (f *l2Fixer) walkBlockExpr(b *ast.BlockExpr, parent *varScope) {
	if b == nil {
		return
	}
	sc := newVarScope(parent, false)
	for _, st := range b.Stmts {
		switch s := st.(type) {
		case *ast.LetStmt:
			f.walkExpr(s.Value, sc, false)
			sc.define(s.Name, s)
		case *ast.AssignStmt:
			f.walkExpr(s.Target, sc, false)
			f.walkExpr(s.Value, sc, false)
		case *ast.ExprStmt:
			f.walkExpr(s.Expr, sc, false)
		}
	}
	if b.Tail != nil {
		f.walkExpr(b.Tail, sc, false)
	}
}

func (f *l2Fixer) walkExpr(expr ast.Expr, sc *varScope, pipedCall bool) {
	if expr == nil {
		return
	}
	switch e := expr.(type) {
	case *ast.FieldExpr:
		f.tryFixStdlibSynonym(e, sc)
		f.walkExpr(e.X, sc, false)

	case *ast.GenericInstExpr:
		f.walkExpr(e.X, sc, false)

	case *ast.CallExpr:
		for i := range e.Args {
			f.walkExpr(e.Args[i].Value, sc, false)
		}
		if !pipedCall {
			if fe, ok := e.Callee.(*ast.FieldExpr); ok {
				// 先自底向上递归改写接收者链并传播返回类型，使任意深度链式方法调用单轮一次收敛
				f.walkExpr(fe.X, sc, false)
				if f.tryRewriteMethodCall(e, fe, sc) {
					return
				}
				f.tryFixStdlibSynonym(fe, sc)
				f.tryCompleteNamedArgs(e, sc, false)
				return
			}
		}
		f.walkExpr(e.Callee, sc, false)
		f.tryCompleteNamedArgs(e, sc, pipedCall)

	case *ast.PipeExpr:
		f.walkExpr(e.Left, sc, false)
		if call, ok := e.Right.(*ast.CallExpr); ok {
			f.walkExpr(call, sc, true)
		} else {
			f.walkExpr(e.Right, sc, false)
		}

	case *ast.RecordLit:
		for i := range e.Fields {
			f.walkExpr(e.Fields[i].Value, sc, false)
		}

	case *ast.ListLit:
		for _, el := range e.Elems {
			f.walkExpr(el, sc, false)
		}

	case *ast.MapLit:
		for i := range e.Entries {
			f.walkExpr(e.Entries[i].Key, sc, false)
			f.walkExpr(e.Entries[i].Value, sc, false)
		}

	case *ast.FnLit:
		fnSc := newVarScope(sc, true)
		for _, p := range e.Params {
			fnSc.defineParam(p.Name, p.Mut)
		}
		f.walkBlockExpr(e.Body, fnSc)

	case *ast.UnaryExpr:
		f.walkExpr(e.X, sc, false)

	case *ast.BinaryExpr:
		f.walkExpr(e.Left, sc, false)
		f.walkExpr(e.Right, sc, false)

	case *ast.TryExpr:
		f.walkExpr(e.X, sc, false)

	case *ast.OkExpr:
		f.walkExpr(e.X, sc, false)

	case *ast.ErrExpr:
		f.walkExpr(e.X, sc, false)

	case *ast.SomeExpr:
		f.walkExpr(e.X, sc, false)

	case *ast.FStringExpr:
		for i := range e.Parts {
			if e.Parts[i].IsExpr {
				f.walkExpr(e.Parts[i].Expr, sc, false)
			}
		}

	case *ast.BlockExpr:
		f.walkBlockExpr(e, sc)

	case *ast.IfExpr:
		f.walkExpr(e.Cond, sc, false)
		f.walkBlockExpr(e.Then, sc)
		f.walkExpr(e.Else, sc, false)

	case *ast.MatchExpr:
		f.walkExpr(e.Target, sc, false)
		for i := range e.Arms {
			armSc := newVarScope(sc, false)
			definePatternBinds(e.Arms[i].Pattern, armSc)
			if e.Arms[i].Guard != nil {
				f.walkExpr(e.Arms[i].Guard, armSc, false)
			}
			f.walkExpr(e.Arms[i].Body, armSc, false)
		}

	case *ast.ForExpr:
		f.walkExpr(e.Iter, sc, false)
		loopSc := newVarScope(sc, false)
		loopSc.define(e.Var, nil)
		f.walkBlockExpr(e.Body, loopSc)

	case *ast.WhileExpr:
		f.walkExpr(e.Cond, sc, false)
		f.walkBlockExpr(e.Body, sc)

	case *ast.RetExpr:
		f.walkExpr(e.Value, sc, false)
	}
}

// tryFixStdlibSynonym 规则 2.1：高频标准库同义词纠偏（仅原符号在全项目与显式别名中均不存在时触发）。
func (f *l2Fixer) tryFixStdlibSynonym(fe *ast.FieldExpr, sc *varScope) bool {
	id, ok := fe.X.(*ast.IdentExpr)
	if !ok {
		return false
	}
	if sc.isLocal(id.Name) {
		return false
	}
	full := id.Name + "." + fe.Field
	target, hasSyn := stdlibSynonymMap[full]
	if !hasSyn {
		return false
	}
	if pkg := f.prog.Packages[f.unit.PackageID]; pkg != nil {
		if _, hasExplicitAlias := pkg.Aliases[full]; hasExplicitAlias {
			return false
		}
	}
	if f.prog.ResolveInPkg(f.unit.PackageID, full).Kind != loader.ResolveNotFound {
		return false
	}
	if sc.isLocal(target.area) {
		return false
	}
	id.Name = target.area
	fe.Field = target.name
	f.changed = true
	return true
}

// tryRewriteMethodCall 规则 2.2：核心内置类型方法调用转包调用（绝不误改记录真实字段与不可写接收者）。
func (f *l2Fixer) tryRewriteMethodCall(call *ast.CallExpr, fe *ast.FieldExpr, sc *varScope) bool {
	recv := fe.X

	// 若接收者为未绑定标识符且可解析为全局单元，说明本就是包调用，绝不当作方法调用
	if id, isID := recv.(*ast.IdentExpr); isID && !sc.isLocal(id.Name) {
		if f.prog.ResolveInPkg(f.unit.PackageID, id.Name+"."+fe.Field).Kind != loader.ResolveNotFound {
			return false
		}
	}

	recvTy := f.res.ExprTypes[recv]
	if recvTy == nil || checker.IsInvalid(recvTy) {
		return false
	}

	// 若接收者为记录类型且真实拥有同名字段（例如闭包字段 obj.trim()），绝不改写
	if rec, isRec := recvTy.(*checker.RecordType); isRec {
		if _, hasField := rec.FieldByName(fe.Field); hasField {
			return false
		}
	}

	rw, ok := lookupMethodRewrite(recvTy, fe.Field)
	if !ok {
		return false
	}
	if sc.isLocal(rw.pkgArea) {
		return false
	}
	// 变异方法仅当接收者为当前函数内可写左值（局部 let 变量或显式 mut 形参）时改写，
	// 绝不对临时表达式、非 mut 形参、for 循环变量、match 绑定或跨闭包外层变量改写
	if rw.recvMut && !isAssignableLValue(recv, sc) {
		return false
	}
	if len(call.Args) != len(rw.extraParams) {
		return false
	}

	var newArgs []ast.CallArg
	recvArg := ast.CallArg{
		Mut:     rw.recvMut,
		Value:   recv,
		Span:    recv.GetSpan(),
		EndSpan: exprEndSpan(recv),
	}
	if len(rw.extraParams) == 0 {
		if rw.recvMut {
			recvArg.Name = rw.recvParamName
		}
		newArgs = []ast.CallArg{recvArg}
	} else {
		recvArg.Name = rw.recvParamName
		newArgs = make([]ast.CallArg, 0, 1+len(call.Args))
		newArgs = append(newArgs, recvArg)

		allPos := true
		allNamed := true
		for _, a := range call.Args {
			if a.Name != "" {
				allPos = false
			} else {
				allNamed = false
			}
		}
		if allPos {
			for i, a := range call.Args {
				a.Name = rw.extraParams[i]
				a.Shorthand = false
				newArgs = append(newArgs, a)
			}
		} else if allNamed {
			allowed := make(map[string]bool, len(rw.extraParams))
			for _, pn := range rw.extraParams {
				allowed[pn] = true
			}
			seen := make(map[string]bool, len(call.Args))
			for _, a := range call.Args {
				if !allowed[a.Name] || seen[a.Name] {
					return false
				}
				seen[a.Name] = true
				newArgs = append(newArgs, a)
			}
		} else {
			return false
		}
	}

	call.Callee = &ast.FieldExpr{
		X:     &ast.IdentExpr{Name: rw.pkgArea, Span: recv.GetSpan()},
		Field: rw.pkgName,
		Span:  fe.Span,
	}
	call.Args = newArgs
	if retTy := f.inferRewrittenMethodReturnType(rw, newArgs); retTy != nil {
		f.res.ExprTypes[call] = retTy
	}
	f.changed = true
	return true
}

func (f *l2Fixer) inferRewrittenMethodReturnType(rw methodRewrite, args []ast.CallArg) checker.Type {
	out := f.prog.ResolveInPkg(f.unit.PackageID, rw.pkgArea+"."+rw.pkgName)
	if out.Unit == nil {
		return nil
	}
	sig := f.res.UnitSigs[out.Unit.ID()]
	if sig == nil || sig.Return == nil {
		return nil
	}
	if len(sig.TypeParams) == 0 {
		return sig.Return
	}
	if _, isPrim := sig.Return.(*checker.PrimType); isPrim {
		return sig.Return
	}
	tpSet := make(map[string]bool, len(sig.TypeParams))
	for _, tp := range sig.TypeParams {
		tpSet[tp] = true
	}
	mapping := make(map[string]checker.Type, len(sig.TypeParams))
	for i, a := range args {
		var pSpec *checker.ParamType
		if a.Name != "" {
			for idx := range sig.Params {
				if sig.Params[idx].Name == a.Name {
					pSpec = &sig.Params[idx]
					break
				}
			}
		} else if i < len(sig.Params) {
			pSpec = &sig.Params[i]
		}
		if pSpec == nil {
			continue
		}
		argTy := f.res.ExprTypes[a.Value]
		if argTy == nil || checker.IsInvalid(argTy) || checker.IsUnknown(argTy) {
			continue
		}
		_ = checker.UnifyGeneric(pSpec.Type, argTy, tpSet, mapping)
	}
	for _, tp := range sig.TypeParams {
		resolved, ok := mapping[tp]
		if !ok || resolved == nil || checker.IsInvalid(resolved) || checker.IsUnknown(resolved) {
			return nil
		}
	}
	return checker.Substitute(sig.Return, mapping)
}

// tryCompleteNamedArgs 规则 2.3：2+ 参纯位置调用自动补齐命名参数（含安全 mut 左值与非尾部默认参数消歧）。
func (f *l2Fixer) tryCompleteNamedArgs(call *ast.CallExpr, sc *varScope, piped bool) bool {
	offset := 0
	if piped {
		offset = 1
	}
	totalArgs := len(call.Args) + offset
	if totalArgs < 2 || len(call.Args) == 0 {
		return false
	}
	// 必须全部为位置参数；混用位置与命名参数绝不瞎猜
	for _, a := range call.Args {
		if a.Name != "" {
			return false
		}
	}

	fnTy := f.resolveCallFnType(call.Callee)
	if fnTy == nil {
		return false
	}
	if piped && (len(fnTy.Params) == 0 || fnTy.Params[0].Mut) {
		return false
	}

	// 计算非 auto 参数个数（且确认不存在 auto 参数之后又跟非 auto 参数的歧义布局）
	maxNonAuto := 0
	seenAuto := false
	for _, p := range fnTy.Params {
		if p.IsAuto {
			seenAuto = true
		} else {
			if seenAuto {
				return false
			}
			maxNonAuto++
		}
	}
	if totalArgs > maxNonAuto {
		return false
	}
	// 确认所有被省略的尾部参数均为默认参数或 = auto
	for k := totalArgs; k < len(fnTy.Params); k++ {
		if !fnTy.Params[k].HasDefault && !fnTy.Params[k].IsAuto {
			return false
		}
	}
	// 确认所有目标形参均具名
	for i := range call.Args {
		p := fnTy.Params[offset+i]
		if p.Name == "" || p.IsAuto {
			return false
		}
	}

	// 若省略了部分默认参数且前段区间中也包含默认参数（如 sys.exec(cmd, args = ..., timeout_ms = ...)），
	// 必须校验按前缀位对齐类型兼容且不存在其他等价合法子序列，严禁错位补名或瞎猜
	hasEarlierDefault := false
	for i := range call.Args {
		if fnTy.Params[offset+i].HasDefault {
			hasEarlierDefault = true
			break
		}
	}
	if totalArgs < maxNonAuto && hasEarlierDefault {
		if !f.isUniquePrefixDefaultMatch(fnTy, offset, maxNonAuto, call.Args) {
			return false
		}
	}

	for i := range call.Args {
		p := fnTy.Params[offset+i]
		call.Args[i].Name = p.Name
		call.Args[i].Shorthand = false
		if p.Mut && !call.Args[i].Mut && isAssignableLValue(call.Args[i].Value, sc) {
			call.Args[i].Mut = true
		}
	}
	f.changed = true
	return true
}

func (f *l2Fixer) isUniquePrefixDefaultMatch(fnTy *checker.FnType, offset, maxNonAuto int, args []ast.CallArg) bool {
	if maxNonAuto-offset > 16 {
		return false
	}
	argTys := make([]checker.Type, len(args))
	for i, a := range args {
		ty := f.res.ExprTypes[a.Value]
		if ty == nil || checker.IsInvalid(ty) || checker.IsUnknown(ty) {
			return false
		}
		argTys[i] = ty
	}

	tpSet := make(map[string]bool, len(fnTy.TypeParams))
	for _, tp := range fnTy.TypeParams {
		tpSet[tp] = true
	}

	matchesSubseq := func(paramIndices []int) bool {
		mapping := make(map[string]checker.Type, len(fnTy.TypeParams))
		for i, pIdx := range paramIndices {
			p := fnTy.Params[pIdx]
			if !p.Mut && args[i].Mut {
				return false
			}
			if !checker.UnifyGeneric(p.Type, argTys[i], tpSet, mapping) {
				return false
			}
		}
		return true
	}

	prefix := make([]int, len(args))
	for i := range args {
		prefix[i] = offset + i
	}
	if !matchesSubseq(prefix) {
		return false
	}

	// 检查是否存在跳过前段默认参数、但同样覆盖全部必填参数且类型兼容的替代子序列
	altFound := false
	cur := make([]int, 0, len(args))
	var search func(pIdx int)
	search = func(pIdx int) {
		if altFound {
			return
		}
		if pIdx == maxNonAuto {
			if len(cur) != len(args) {
				return
			}
			isPrefix := true
			for i, idx := range cur {
				if idx != offset+i {
					isPrefix = false
					break
				}
			}
			if !isPrefix && matchesSubseq(cur) {
				altFound = true
			}
			return
		}
		remSlots := len(args) - len(cur)
		remParams := maxNonAuto - pIdx
		// 选当前形参 pIdx
		if remSlots > 0 && remSlots <= remParams {
			cur = append(cur, pIdx)
			search(pIdx + 1)
			cur = cur[:len(cur)-1]
		}
		// 跳过当前形参（仅允许跳过带默认值的可选形参）
		if fnTy.Params[pIdx].HasDefault && remSlots <= remParams-1 {
			search(pIdx + 1)
		}
	}
	search(offset)
	return !altFound
}

func (f *l2Fixer) resolveCallFnType(callee ast.Expr) *checker.FnType {
	if ty, ok := f.res.ExprTypes[callee].(*checker.FnType); ok && ty != nil {
		return ty
	}
	// 同轮内刚被同义词改写的 pack/bridge（尚未重跑 checker）
	var fe *ast.FieldExpr
	switch c := callee.(type) {
	case *ast.FieldExpr:
		fe = c
	case *ast.GenericInstExpr:
		fe, _ = c.X.(*ast.FieldExpr)
	}
	if fe != nil {
		if id, ok := fe.X.(*ast.IdentExpr); ok {
			out := f.prog.ResolveInPkg(f.unit.PackageID, id.Name+"."+fe.Field)
			if out.Unit != nil && (out.Unit.Kind == ast.UnitPack || out.Unit.Kind == ast.UnitBridge || out.Unit.Kind == ast.UnitApp) {
				if sig := f.res.UnitSigs[out.Unit.ID()]; sig != nil {
					return sig
				}
			}
		}
	}
	return nil
}

// ---------- Pass B: 规则 2.4 同作用域局部变量补 mut ----------

func (f *l2Fixer) upgradeMutBlock(b *ast.BlockExpr, parent *varScope) {
	if b == nil {
		return
	}
	sc := newVarScope(parent, false)
	for _, st := range b.Stmts {
		switch s := st.(type) {
		case *ast.LetStmt:
			f.upgradeMutExpr(s.Value, sc)
			sc.define(s.Name, s)
		case *ast.AssignStmt:
			if root := rootIdentName(s.Target); root != "" {
				f.tryMarkMut(sc, root)
			}
			f.upgradeMutExpr(s.Value, sc)
		case *ast.ExprStmt:
			f.upgradeMutExpr(s.Expr, sc)
		}
	}
	if b.Tail != nil {
		f.upgradeMutExpr(b.Tail, sc)
	}
}

func (f *l2Fixer) upgradeMutExpr(expr ast.Expr, sc *varScope) {
	if expr == nil {
		return
	}
	switch e := expr.(type) {
	case *ast.FieldExpr:
		f.upgradeMutExpr(e.X, sc)
	case *ast.GenericInstExpr:
		f.upgradeMutExpr(e.X, sc)
	case *ast.CallExpr:
		f.upgradeMutExpr(e.Callee, sc)
		for i := range e.Args {
			if e.Args[i].Mut {
				if root := rootIdentName(e.Args[i].Value); root != "" {
					f.tryMarkMut(sc, root)
				}
			}
			f.upgradeMutExpr(e.Args[i].Value, sc)
		}
	case *ast.PipeExpr:
		f.upgradeMutExpr(e.Left, sc)
		f.upgradeMutExpr(e.Right, sc)
	case *ast.RecordLit:
		for i := range e.Fields {
			f.upgradeMutExpr(e.Fields[i].Value, sc)
		}
	case *ast.ListLit:
		for _, el := range e.Elems {
			f.upgradeMutExpr(el, sc)
		}
	case *ast.MapLit:
		for i := range e.Entries {
			f.upgradeMutExpr(e.Entries[i].Key, sc)
			f.upgradeMutExpr(e.Entries[i].Value, sc)
		}
	case *ast.FnLit:
		fnSc := newVarScope(sc, true)
		for _, p := range e.Params {
			fnSc.defineParam(p.Name, p.Mut)
		}
		f.upgradeMutBlock(e.Body, fnSc)
	case *ast.UnaryExpr:
		f.upgradeMutExpr(e.X, sc)
	case *ast.BinaryExpr:
		f.upgradeMutExpr(e.Left, sc)
		f.upgradeMutExpr(e.Right, sc)
	case *ast.TryExpr:
		f.upgradeMutExpr(e.X, sc)
	case *ast.OkExpr:
		f.upgradeMutExpr(e.X, sc)
	case *ast.ErrExpr:
		f.upgradeMutExpr(e.X, sc)
	case *ast.SomeExpr:
		f.upgradeMutExpr(e.X, sc)
	case *ast.FStringExpr:
		for i := range e.Parts {
			if e.Parts[i].IsExpr {
				f.upgradeMutExpr(e.Parts[i].Expr, sc)
			}
		}
	case *ast.BlockExpr:
		f.upgradeMutBlock(e, sc)
	case *ast.IfExpr:
		f.upgradeMutExpr(e.Cond, sc)
		f.upgradeMutBlock(e.Then, sc)
		f.upgradeMutExpr(e.Else, sc)
	case *ast.MatchExpr:
		f.upgradeMutExpr(e.Target, sc)
		for i := range e.Arms {
			armSc := newVarScope(sc, false)
			definePatternBinds(e.Arms[i].Pattern, armSc)
			if e.Arms[i].Guard != nil {
				f.upgradeMutExpr(e.Arms[i].Guard, armSc)
			}
			f.upgradeMutExpr(e.Arms[i].Body, armSc)
		}
	case *ast.ForExpr:
		f.upgradeMutExpr(e.Iter, sc)
		loopSc := newVarScope(sc, false)
		loopSc.define(e.Var, nil)
		f.upgradeMutBlock(e.Body, loopSc)
	case *ast.WhileExpr:
		f.upgradeMutExpr(e.Cond, sc)
		f.upgradeMutBlock(e.Body, sc)
	case *ast.RetExpr:
		f.upgradeMutExpr(e.Value, sc)
	}
}

func (f *l2Fixer) tryMarkMut(sc *varScope, name string) {
	b, ok := sc.lookupWithinFn(name)
	if !ok || b.stmt == nil || b.stmt.Mut {
		return
	}
	b.stmt.Mut = true
	f.changed = true
}

func definePatternBinds(pat ast.Pattern, sc *varScope) {
	if pat == nil {
		return
	}
	switch p := pat.(type) {
	case *ast.BindPat:
		sc.define(p.Name, nil)
	case *ast.EnumPat:
		if p.Inner != nil {
			definePatternBinds(p.Inner, sc)
		}
		for _, fp := range p.Fields {
			definePatternBinds(fp.Pat, sc)
		}
	case *ast.RecordPat:
		for _, fp := range p.Fields {
			definePatternBinds(fp.Pat, sc)
		}
	case *ast.SomePat:
		definePatternBinds(p.Inner, sc)
	case *ast.OkPat:
		definePatternBinds(p.Inner, sc)
	case *ast.ErrPat:
		definePatternBinds(p.Inner, sc)
	}
}

// isAssignableLValue 判断表达式是否为当前函数内合法可借改的局部左值（局部 let 变量或显式 mut 形参为根的静态路径）。
func isAssignableLValue(e ast.Expr, sc *varScope) bool {
	root := rootIdentName(e)
	if root == "" || sc == nil {
		return false
	}
	b, ok := sc.lookupWithinFn(root)
	return ok && (b.stmt != nil || b.paramMut)
}

func rootIdentName(e ast.Expr) string {
	switch x := e.(type) {
	case *ast.IdentExpr:
		return x.Name
	case *ast.FieldExpr:
		return rootIdentName(x.X)
	default:
		return ""
	}
}

func exprEndSpan(e ast.Expr) token.Span {
	if e == nil {
		return token.Span{}
	}
	switch x := e.(type) {
	case *ast.BlockExpr:
		return x.EndSpan
	case *ast.IfExpr:
		return x.EndSpan
	case *ast.MatchExpr:
		return x.EndSpan
	case *ast.ForExpr:
		return x.EndSpan
	case *ast.WhileExpr:
		return x.EndSpan
	case *ast.FnLit:
		return x.EndSpan
	case *ast.RecordLit:
		return x.EndSpan
	case *ast.ListLit:
		return x.EndSpan
	case *ast.MapLit:
		return x.EndSpan
	case *ast.CallExpr:
		return x.EndSpan
	case *ast.BinaryExpr:
		return exprEndSpan(x.Right)
	case *ast.PipeExpr:
		return exprEndSpan(x.Right)
	case *ast.UnaryExpr:
		return exprEndSpan(x.X)
	case *ast.TryExpr:
		return x.Span
	case *ast.OkExpr:
		return exprEndSpan(x.X)
	case *ast.ErrExpr:
		return exprEndSpan(x.X)
	case *ast.SomeExpr:
		return exprEndSpan(x.X)
	case *ast.FieldExpr:
		return x.Span
	default:
		return e.GetSpan()
	}
}
