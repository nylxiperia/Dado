package checker

import (
	"dado/internal/ast"
	"dado/internal/loader"
	"sort"
	"strconv"
	"strings"
)

type PurityInfo struct {
	Bridges             []string
	HasHigherOrderParam bool
}

func (p *PurityInfo) IsPure() bool {
	return len(p.Bridges) == 0
}

func (p *PurityInfo) Label() string {
	if len(p.Bridges) == 0 {
		if p.HasHigherOrderParam {
			return "纯计算 (高阶回调)"
		}
		return "纯计算"
	}
	return "涉及: " + strings.Join(p.Bridges, ", ")
}

type CallerRef struct {
	CallerID   ast.UnitID
	CallerName string
	CallerKind ast.UnitKind
	File       string
	Line       int
}

type directCallDep struct {
	callee   ast.UnitID
	supplied map[string]bool
}

type depCollector struct {
	refDeps  map[ast.UnitID]bool
	callDeps []directCallDep
}

func newDepCollector() *depCollector {
	return &depCollector{refDeps: make(map[ast.UnitID]bool)}
}

func cloneLocals(src map[string]bool) map[string]bool {
	cp := make(map[string]bool, len(src)+4)
	for k, v := range src {
		cp[k] = v
	}
	return cp
}

func formatBridgeLabel(id ast.UnitID) string {
	if dep := loader.DepNameOf(id.PackageID); dep != "" {
		return dep + "::" + id.FullName
	}
	return id.FullName
}

// analyzeProject 执行基于规范 UnitID 与词法作用域的精准纯度穿透与 callers 引用分析（中层规范 4.1 & 6.2）
func analyzeProject(prog *loader.Program, res *Result) {
	callerSeen := make(map[ast.UnitID]map[string]bool)
	bodyDeps := make(map[ast.UnitID]*depCollector)
	paramDefDeps := make(map[ast.UnitID]map[string]*depCollector)

	addCaller := func(from *ast.Unit, target ast.UnitID, line int) {
		if target.IsZero() {
			return
		}
		if _, exists := prog.ByID[target]; !exists {
			return
		}
		fromID := from.ID()
		if fromID == target {
			return
		}
		if callerSeen[target] == nil {
			callerSeen[target] = make(map[string]bool)
		}
		dedupKey := fromID.String() + ":" + strconv.Itoa(line)
		if !callerSeen[target][dedupKey] {
			callerSeen[target][dedupKey] = true
			res.Callers[target] = append(res.Callers[target], CallerRef{
				CallerID:   fromID,
				CallerName: from.FullName(),
				CallerKind: from.Kind,
				File:       from.File,
				Line:       line,
			})
		}
	}

	resolveInUnit := func(from *ast.Unit, fullName string) (ast.UnitID, bool) {
		out := prog.ResolveInPkg(from.PackageID, fullName)
		if out.Unit != nil {
			return out.Unit.ID(), true
		}
		return ast.UnitID{}, false
	}

	resolveGlobalRef := func(from *ast.Unit, expr ast.Expr, locals map[string]bool) (ast.UnitID, int, bool) {
		if id, ok := res.ExprUnits[expr]; ok && !id.IsZero() {
			return id, expr.GetSpan().Line, true
		}
		if gi, ok := expr.(*ast.GenericInstExpr); ok {
			expr = gi.X
			if id, ok := res.ExprUnits[expr]; ok && !id.IsZero() {
				return id, expr.GetSpan().Line, true
			}
		}
		fe, ok := expr.(*ast.FieldExpr)
		if !ok {
			return ast.UnitID{}, 0, false
		}
		id, ok := fe.X.(*ast.IdentExpr)
		if !ok || locals[id.Name] {
			return ast.UnitID{}, 0, false
		}
		full := id.Name + "." + fe.Field
		if uid, exists := resolveInUnit(from, full); exists {
			return uid, fe.Span.Line, true
		}
		return ast.UnitID{}, 0, false
	}

	var walkExpr func(from *ast.Unit, expr ast.Expr, locals map[string]bool, dc *depCollector)
	walkExpr = func(from *ast.Unit, expr ast.Expr, locals map[string]bool, dc *depCollector) {
		if expr == nil {
			return
		}
		switch e := expr.(type) {
		case *ast.FieldExpr:
			if info := res.AdaptedFns[e]; info != nil {
				addCaller(from, info.TargetID, e.Span.Line)
				if dc != nil {
					supplied := make(map[string]bool, len(info.KeptParams))
					for _, kp := range info.KeptParams {
						supplied[kp] = true
					}
					dc.callDeps = append(dc.callDeps, directCallDep{callee: info.TargetID, supplied: supplied})
				}
				for _, autoRef := range info.ResolvedAutos {
					walkAutoRefs(autoRef, func(target ast.UnitID) {
						addCaller(from, target, e.Span.Line)
						if dc != nil {
							dc.refDeps[target] = true
						}
					})
				}
				return
			}
			if id, ok := e.X.(*ast.IdentExpr); ok {
				if !locals[id.Name] {
					full := id.Name + "." + e.Field
					if uid, exists := resolveInUnit(from, full); exists {
						addCaller(from, uid, e.Span.Line)
						if dc != nil && uid != from.ID() {
							dc.refDeps[uid] = true
						}
						return
					}
				}
				return
			}
			// 3 段枚举变体引用：area.Enum.Variant
			if inner, ok := e.X.(*ast.FieldExpr); ok {
				if id, ok := inner.X.(*ast.IdentExpr); ok && !locals[id.Name] {
					fullType := id.Name + "." + inner.Field
					if uid, exists := resolveInUnit(from, fullType); exists {
						addCaller(from, uid, inner.Span.Line)
						return
					}
				}
			}
			walkExpr(from, e.X, locals, dc)
		case *ast.GenericInstExpr:
			if info := res.AdaptedFns[e]; info != nil {
				for _, a := range e.TypeArgs {
					walkTypeRefs(a, func(name string, line int) {
						if uid, ok := resolveInUnit(from, name); ok {
							addCaller(from, uid, line)
						}
					})
				}
				addCaller(from, info.TargetID, e.Span.Line)
				if dc != nil {
					supplied := make(map[string]bool, len(info.KeptParams))
					for _, kp := range info.KeptParams {
						supplied[kp] = true
					}
					dc.callDeps = append(dc.callDeps, directCallDep{callee: info.TargetID, supplied: supplied})
				}
				for _, autoRef := range info.ResolvedAutos {
					walkAutoRefs(autoRef, func(target ast.UnitID) {
						addCaller(from, target, e.Span.Line)
						if dc != nil {
							dc.refDeps[target] = true
						}
					})
				}
				return
			}
			walkExpr(from, e.X, locals, dc)
			for _, a := range e.TypeArgs {
				walkTypeRefs(a, func(name string, line int) {
					if uid, ok := resolveInUnit(from, name); ok {
						addCaller(from, uid, line)
					}
				})
			}
		case *ast.RecordLit:
			if e.TypeName != nil && e.TypeName.Area != "" {
				if uid, ok := resolveInUnit(from, e.TypeName.FullName()); ok {
					addCaller(from, uid, e.Span.Line)
				}
				for _, a := range e.TypeName.TypeArgs {
					walkTypeRefs(a, func(name string, line int) {
						if uid, ok := resolveInUnit(from, name); ok {
							addCaller(from, uid, line)
						}
					})
				}
			}
			for _, f := range e.Fields {
				walkExpr(from, f.Value, locals, dc)
			}
		case *ast.ListLit:
			walkTypeRefs(e.ElemType, func(name string, line int) {
				if uid, ok := resolveInUnit(from, name); ok {
					addCaller(from, uid, line)
				}
			})
			for _, el := range e.Elems {
				walkExpr(from, el, locals, dc)
			}
		case *ast.MapLit:
			walkTypeRefs(e.KeyType, func(name string, line int) {
				if uid, ok := resolveInUnit(from, name); ok {
					addCaller(from, uid, line)
				}
			})
			walkTypeRefs(e.ValType, func(name string, line int) {
				if uid, ok := resolveInUnit(from, name); ok {
					addCaller(from, uid, line)
				}
			})
			for _, entry := range e.Entries {
				walkExpr(from, entry.Key, locals, dc)
				walkExpr(from, entry.Value, locals, dc)
			}
		case *ast.FStringExpr:
			autoMap := res.AutoArgs[e]
			for i, part := range e.Parts {
				if !part.IsExpr {
					continue
				}
				walkExpr(from, part.Expr, locals, dc)
				if autoMap != nil {
					if autoRef := autoMap[strconv.Itoa(i)]; autoRef != nil {
						walkAutoRefs(autoRef, func(target ast.UnitID) {
							addCaller(from, target, part.Span.Line)
							if dc != nil {
								dc.refDeps[target] = true
							}
						})
					}
				}
			}
		case *ast.FnLit:
			fnLocals := cloneLocals(locals)
			for _, p := range e.Params {
				walkTypeRefs(p.Type, func(name string, line int) {
					if uid, ok := resolveInUnit(from, name); ok {
						addCaller(from, uid, line)
					}
				})
				fnLocals[p.Name] = true
			}
			walkTypeRefs(e.ReturnType, func(name string, line int) {
				if uid, ok := resolveInUnit(from, name); ok {
					addCaller(from, uid, line)
				}
			})
			walkExpr(from, e.Body, fnLocals, dc)
		case *ast.CallExpr:
			if target, line, isDirect := resolveGlobalRef(from, e.Callee, locals); isDirect {
				addCaller(from, target, line)
				if gi, ok := e.Callee.(*ast.GenericInstExpr); ok {
					for _, a := range gi.TypeArgs {
						walkTypeRefs(a, func(name string, l int) {
							if uid, ok := resolveInUnit(from, name); ok {
								addCaller(from, uid, l)
							}
						})
					}
				}
				if dc != nil {
					supplied := make(map[string]bool)
					tu := prog.ByID[target]
					for i, a := range e.Args {
						if a.Name != "" {
							supplied[a.Name] = true
						} else if tu != nil && i < len(tu.Params) {
							supplied[tu.Params[i].Name] = true
						}
					}
					dc.callDeps = append(dc.callDeps, directCallDep{callee: target, supplied: supplied})
				}
			} else {
				walkExpr(from, e.Callee, locals, dc)
			}
			for _, a := range e.Args {
				walkExpr(from, a.Value, locals, dc)
			}
		case *ast.PipeExpr:
			walkExpr(from, e.Left, locals, dc)
			switch r := e.Right.(type) {
			case *ast.CallExpr:
				if target, line, isDirect := resolveGlobalRef(from, r.Callee, locals); isDirect {
					addCaller(from, target, line)
					if gi, ok := r.Callee.(*ast.GenericInstExpr); ok {
						for _, a := range gi.TypeArgs {
							walkTypeRefs(a, func(name string, l int) {
								if uid, ok := resolveInUnit(from, name); ok {
									addCaller(from, uid, l)
								}
							})
						}
					}
					if dc != nil {
						supplied := make(map[string]bool)
						tu := prog.ByID[target]
						if tu != nil && len(tu.Params) > 0 {
							supplied[tu.Params[0].Name] = true
						}
						for _, a := range r.Args {
							if a.Name != "" {
								supplied[a.Name] = true
							}
						}
						dc.callDeps = append(dc.callDeps, directCallDep{callee: target, supplied: supplied})
					}
				} else {
					walkExpr(from, r.Callee, locals, dc)
				}
				for _, a := range r.Args {
					walkExpr(from, a.Value, locals, dc)
				}
			default:
				if target, line, isDirect := resolveGlobalRef(from, r, locals); isDirect {
					addCaller(from, target, line)
					if gi, ok := r.(*ast.GenericInstExpr); ok {
						for _, a := range gi.TypeArgs {
							walkTypeRefs(a, func(name string, l int) {
								if uid, ok := resolveInUnit(from, name); ok {
									addCaller(from, uid, l)
								}
							})
						}
					}
					if dc != nil {
						supplied := make(map[string]bool)
						if tu := prog.ByID[target]; tu != nil && len(tu.Params) > 0 {
							supplied[tu.Params[0].Name] = true
						}
						dc.callDeps = append(dc.callDeps, directCallDep{callee: target, supplied: supplied})
					}
				} else {
					walkExpr(from, r, locals, dc)
				}
			}
		case *ast.UnaryExpr:
			walkExpr(from, e.X, locals, dc)
		case *ast.BinaryExpr:
			walkExpr(from, e.Left, locals, dc)
			walkExpr(from, e.Right, locals, dc)
		case *ast.TryExpr:
			walkExpr(from, e.X, locals, dc)
		case *ast.OkExpr:
			walkExpr(from, e.X, locals, dc)
		case *ast.ErrExpr:
			walkExpr(from, e.X, locals, dc)
		case *ast.SomeExpr:
			walkExpr(from, e.X, locals, dc)
		case *ast.BlockExpr:
			blkLocals := cloneLocals(locals)
			for _, s := range e.Stmts {
				switch st := s.(type) {
				case *ast.LetStmt:
					walkTypeRefs(st.Type, func(name string, line int) {
						if uid, ok := resolveInUnit(from, name); ok {
							addCaller(from, uid, line)
						}
					})
					walkExpr(from, st.Value, blkLocals, dc)
					if st.Name != "_" {
						blkLocals[st.Name] = true
					}
				case *ast.AssignStmt:
					walkExpr(from, st.Target, blkLocals, dc)
					walkExpr(from, st.Value, blkLocals, dc)
				case *ast.ExprStmt:
					walkExpr(from, st.Expr, blkLocals, dc)
				}
			}
			walkExpr(from, e.Tail, blkLocals, dc)
		case *ast.IfExpr:
			walkExpr(from, e.Cond, locals, dc)
			walkExpr(from, e.Then, locals, dc)
			walkExpr(from, e.Else, locals, dc)
		case *ast.MatchExpr:
			walkExpr(from, e.Target, locals, dc)
			for _, arm := range e.Arms {
				walkPatRefs(arm.Pattern, func(name string, line int) {
					if uid, ok := resolveInUnit(from, name); ok {
						addCaller(from, uid, line)
					}
				})
				armLocals := cloneLocals(locals)
				collectPatBinds(arm.Pattern, armLocals)
				walkExpr(from, arm.Guard, armLocals, dc)
				walkExpr(from, arm.Body, armLocals, dc)
			}
		case *ast.ForExpr:
			walkExpr(from, e.Iter, locals, dc)
			loopLocals := cloneLocals(locals)
			loopLocals[e.Var] = true
			walkExpr(from, e.Body, loopLocals, dc)
		case *ast.WhileExpr:
			walkExpr(from, e.Cond, locals, dc)
			walkExpr(from, e.Body, locals, dc)
		case *ast.RetExpr:
			walkExpr(from, e.Value, locals, dc)
		}
	}

	for _, u := range prog.Units {
		uid := u.ID()
		res.Purity[uid] = &PurityInfo{}
		dc := newDepCollector()
		bodyDeps[uid] = dc

		if sig, ok := res.UnitSigs[uid]; ok {
			for _, p := range sig.Params {
				if !p.HasDefault && containsFnType(p.Type) {
					res.Purity[uid].HasHigherOrderParam = true
				}
			}
		}

		switch u.Kind {
		case ast.UnitType:
			switch td := u.TypeDef.(type) {
			case *ast.RecordTypeDef:
				for _, f := range td.Fields {
					walkTypeRefs(f.Type, func(name string, line int) {
						if tid, ok := resolveInUnit(u, name); ok {
							addCaller(u, tid, line)
						}
					})
				}
			case *ast.EnumTypeDef:
				for _, v := range td.Variants {
					if v.Kind == ast.VariantTuple {
						walkTypeRefs(v.TupleType, func(name string, line int) {
							if tid, ok := resolveInUnit(u, name); ok {
								addCaller(u, tid, line)
							}
						})
					}
					for _, f := range v.Fields {
						walkTypeRefs(f.Type, func(name string, line int) {
							if tid, ok := resolveInUnit(u, name); ok {
								addCaller(u, tid, line)
							}
						})
					}
				}
			case *ast.AliasTypeDef:
				walkTypeRefs(td.Target, func(name string, line int) {
					if tid, ok := resolveInUnit(u, name); ok {
						addCaller(u, tid, line)
					}
				})
			}
			for _, d := range u.Defaults {
				if cid, ok := resolveInUnit(u, d.ContractFullName()); ok {
					addCaller(u, cid, d.Span.Line)
				}
				if iid, ok := resolveInUnit(u, d.ImplFullName()); ok {
					addCaller(u, iid, d.Span.Line)
				}
			}
		case ast.UnitData:
			walkExpr(u, u.DataExpr, make(map[string]bool), dc)
		case ast.UnitPack, ast.UnitBridge, ast.UnitApp:
			unitLocals := make(map[string]bool, len(u.Params))
			for _, p := range u.Params {
				walkTypeRefs(p.Type, func(name string, line int) {
					if tid, ok := resolveInUnit(u, name); ok {
						addCaller(u, tid, line)
					}
				})
				unitLocals[p.Name] = true
				if p.Default != nil {
					if paramDefDeps[uid] == nil {
						paramDefDeps[uid] = make(map[string]*depCollector)
					}
					pdc := newDepCollector()
					paramDefDeps[uid][p.Name] = pdc
					walkExpr(u, p.Default, make(map[string]bool), pdc)
				}
			}
			walkTypeRefs(u.ReturnType, func(name string, line int) {
				if tid, ok := resolveInUnit(u, name); ok {
					addCaller(u, tid, line)
				}
			})
			if u.Body != nil {
				walkExpr(u, u.Body, unitLocals, dc)
			}
		case ast.UnitTest:
			if u.Body != nil {
				walkExpr(u, u.Body, make(map[string]bool), dc)
			}
		}

		// 纯度分析自动穿透已解析的 = auto 默认转接头
		for _, autoRef := range res.UnitAutoRefs[uid] {
			walkAutoRefs(autoRef, func(target ast.UnitID) {
				addCaller(u, target, u.Span.Line)
				if target != uid {
					dc.refDeps[target] = true
				}
			})
		}
	}

	// 不动点传播：分离 bodyBridges 与 paramDefBridges，使覆盖默认参数不继承旧默认 bridge 污染
	bodyBridges := make(map[ast.UnitID]map[ast.UnitID]bool)
	paramDefBridges := make(map[ast.UnitID]map[string]map[ast.UnitID]bool)
	totalBridges := make(map[ast.UnitID]map[ast.UnitID]bool)

	for _, u := range prog.Units {
		uid := u.ID()
		bodyBridges[uid] = make(map[ast.UnitID]bool)
		totalBridges[uid] = make(map[ast.UnitID]bool)
		if u.Kind == ast.UnitBridge && (u.PackageID != loader.PkgStdlib || isImpureStdlibBridge(u.FullName())) {
			bodyBridges[uid][uid] = true
			totalBridges[uid][uid] = true
		}
		if pdefs := paramDefDeps[uid]; pdefs != nil {
			paramDefBridges[uid] = make(map[string]map[ast.UnitID]bool, len(pdefs))
			for pName := range pdefs {
				paramDefBridges[uid][pName] = make(map[ast.UnitID]bool)
			}
		}
	}

	mergeCollector := func(dst map[ast.UnitID]bool, dc *depCollector) bool {
		if dc == nil {
			return false
		}
		changed := false
		for dep := range dc.refDeps {
			du := prog.ByID[dep]
			if du == nil || du.Kind == ast.UnitType {
				continue
			}
			for b := range totalBridges[dep] {
				if !dst[b] {
					dst[b] = true
					changed = true
				}
			}
		}
		for _, cd := range dc.callDeps {
			du := prog.ByID[cd.callee]
			if du == nil || du.Kind == ast.UnitType {
				continue
			}
			for b := range bodyBridges[cd.callee] {
				if !dst[b] {
					dst[b] = true
					changed = true
				}
			}
			// 仅继承未被调用点显式覆盖的默认参数所涉及的 bridge
			if pmaps := paramDefBridges[cd.callee]; pmaps != nil {
				for pName, pb := range pmaps {
					if cd.supplied[pName] {
						continue
					}
					for b := range pb {
						if !dst[b] {
							dst[b] = true
							changed = true
						}
					}
				}
			}
		}
		return changed
	}

	changed := true
	for changed {
		changed = false
		for _, u := range prog.Units {
			if u.Kind == ast.UnitType {
				continue
			}
			uid := u.ID()
			if mergeCollector(bodyBridges[uid], bodyDeps[uid]) {
				changed = true
			}
			for pName, pdc := range paramDefDeps[uid] {
				if mergeCollector(paramDefBridges[uid][pName], pdc) {
					changed = true
				}
			}
			for b := range bodyBridges[uid] {
				if !totalBridges[uid][b] {
					totalBridges[uid][b] = true
					changed = true
				}
			}
			for _, pb := range paramDefBridges[uid] {
				for b := range pb {
					if !totalBridges[uid][b] {
						totalBridges[uid][b] = true
						changed = true
					}
				}
			}
		}
	}

	for _, u := range prog.Units {
		uid := u.ID()
		var bs []string
		for b := range totalBridges[uid] {
			bs = append(bs, formatBridgeLabel(b))
		}
		sort.Strings(bs)
		res.Purity[uid].Bridges = bs
	}

	for target, refs := range res.Callers {
		sort.Slice(refs, func(i, j int) bool {
			if refs[i].CallerName != refs[j].CallerName {
				return refs[i].CallerName < refs[j].CallerName
			}
			return refs[i].Line < refs[j].Line
		})
		res.Callers[target] = refs
	}
}

func isImpureStdlibBridge(full string) bool {
	return strings.HasPrefix(full, "task.") || strings.HasPrefix(full, "sync.") || strings.HasPrefix(full, "fs.") || strings.HasPrefix(full, "sys.")
}

func collectPatBinds(pat ast.Pattern, dst map[string]bool) {
	if pat == nil {
		return
	}
	switch p := pat.(type) {
	case *ast.BindPat:
		dst[p.Name] = true
	case *ast.SomePat:
		collectPatBinds(p.Inner, dst)
	case *ast.OkPat:
		collectPatBinds(p.Inner, dst)
	case *ast.ErrPat:
		collectPatBinds(p.Inner, dst)
	case *ast.EnumPat:
		collectPatBinds(p.Inner, dst)
		for _, fp := range p.Fields {
			collectPatBinds(fp.Pat, dst)
		}
	case *ast.RecordPat:
		for _, fp := range p.Fields {
			collectPatBinds(fp.Pat, dst)
		}
	}
}

func containsFnType(t Type) bool {
	return containsFnTypeRec(t, make(map[Type]bool))
}

func containsFnTypeRec(t Type, seen map[Type]bool) bool {
	if t == nil || seen[t] {
		return false
	}
	seen[t] = true
	switch x := t.(type) {
	case *FnType:
		return true
	case *RecordType:
		for _, f := range x.Fields {
			if containsFnTypeRec(f.Type, seen) {
				return true
			}
		}
	case *EnumType:
		for _, v := range x.Variants {
			if v.Kind == ast.VariantTuple && containsFnTypeRec(v.TupleType, seen) {
				return true
			}
			for _, f := range v.Fields {
				if containsFnTypeRec(f.Type, seen) {
					return true
				}
			}
		}
	case *ListType:
		return containsFnTypeRec(x.Elem, seen)
	case *MapType:
		return containsFnTypeRec(x.Val, seen)
	case *OptType:
		return containsFnTypeRec(x.Inner, seen)
	case *ResType:
		return containsFnTypeRec(x.Ok, seen) || containsFnTypeRec(x.Err, seen)
	}
	return false
}

func walkTypeRefs(te ast.TypeExpr, visit func(fullName string, line int)) {
	if te == nil {
		return
	}
	switch t := te.(type) {
	case *ast.NamedTypeExpr:
		if t.Area != "" {
			visit(t.FullName(), t.Span.Line)
		}
		for _, a := range t.TypeArgs {
			walkTypeRefs(a, visit)
		}
	case *ast.ListTypeExpr:
		walkTypeRefs(t.Elem, visit)
	case *ast.MapTypeExpr:
		walkTypeRefs(t.Key, visit)
		walkTypeRefs(t.Val, visit)
	case *ast.RecordTypeExpr:
		for _, f := range t.Fields {
			walkTypeRefs(f.Type, visit)
		}
	case *ast.FnTypeExpr:
		for _, p := range t.Params {
			walkTypeRefs(p.Type, visit)
		}
		walkTypeRefs(t.Return, visit)
	case *ast.OptTypeExpr:
		walkTypeRefs(t.Inner, visit)
	case *ast.ResTypeExpr:
		walkTypeRefs(t.Ok, visit)
		walkTypeRefs(t.Err, visit)
	}
}

func walkAutoRefs(a *ResolvedAutoArg, visit func(target ast.UnitID)) {
	if a == nil {
		return
	}
	if (a.Kind == AutoArgData || a.Kind == AutoArgPackCall) && !a.TargetID.IsZero() {
		visit(a.TargetID)
	}
	for _, sub := range a.SubArgs {
		walkAutoRefs(sub, visit)
	}
}

func walkPatRefs(pat ast.Pattern, visit func(fullName string, line int)) {
	if pat == nil {
		return
	}
	switch p := pat.(type) {
	case *ast.SomePat:
		walkPatRefs(p.Inner, visit)
	case *ast.OkPat:
		walkPatRefs(p.Inner, visit)
	case *ast.ErrPat:
		walkPatRefs(p.Inner, visit)
	case *ast.EnumPat:
		walkPatRefs(p.Inner, visit)
		for _, fp := range p.Fields {
			walkPatRefs(fp.Pat, visit)
		}
	case *ast.RecordPat:
		if p.TypeName != nil && p.TypeName.Area != "" {
			visit(p.TypeName.FullName(), p.Span.Line)
		}
		for _, fp := range p.Fields {
			walkPatRefs(fp.Pat, visit)
		}
	}
}
