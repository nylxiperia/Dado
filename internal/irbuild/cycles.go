package irbuild

import (
	"dado/internal/ast"
	"dado/internal/checker"
	"dado/internal/loader"
	"sort"
)

// ---------- M14b-3：类型递归环检测与精准 COW 冻结判定（零 reflect / 零 unsafe） ----------

const maxTypeWalkDepth = 32

func isUnboxedStdlibType(uid ast.UnitID) bool {
	if uid.PackageID != loader.PkgStdlib {
		return false
	}
	switch uid.FullName {
	case "core.Node", "bytes.Bytes", "sys.ExecResult", "fs.OpenMode",
		"sync.SendStatus", "sync.RecvStatus",
		"task.Group", "task.Job", "sync.Box", "sync.Chan", "sync.Case", "fs.File":
		return true
	}
	return false
}

// canReachOwnerType 判断从 ty 出发经值内联容器（Opt / Res / AnonRec / 具名 Record，以及 includeEnum 为 true 时的用户 Enum）
// 是否可到达 ownerUID（跨过 List / Map / Fn / Handle 等天然堆间接引用层时自动截断；带非均匀泛型展开深度保护）。
func canReachOwnerType(checked *checker.Result, ty checker.Type, ownerUID ast.UnitID, includeEnum bool, visited map[string]bool, depth int) bool {
	if ty == nil || ownerUID.IsZero() || isUnboxedStdlibType(ownerUID) {
		return false
	}
	if depth > maxTypeWalkDepth {
		return true
	}
	switch t := ty.(type) {
	case *checker.PrimType, *checker.TypeParam, *checker.ListType, *checker.MapType, *checker.FnType:
		return false
	case *checker.OptType:
		return canReachOwnerType(checked, t.Inner, ownerUID, includeEnum, visited, depth)
	case *checker.ResType:
		return canReachOwnerType(checked, t.Ok, ownerUID, includeEnum, visited, depth) ||
			canReachOwnerType(checked, t.Err, ownerUID, includeEnum, visited, depth)
	case *checker.RecordType:
		if t.IsHandle {
			return false
		}
		if t.FullName == "" {
			for _, f := range t.Fields {
				if canReachOwnerType(checked, f.Type, ownerUID, includeEnum, visited, depth+1) {
					return true
				}
			}
			return false
		}
		uid := t.UnitID()
		if uid == ownerUID {
			return true
		}
		if isUnboxedStdlibType(uid) {
			return false
		}
		// core.Fail 内部 F_cause 已固定使用 *Opt[CoreFail] 破环，不会继续放大外层结构体大小
		if uid.PackageID == loader.PkgStdlib && uid.FullName == "core.Fail" {
			return false
		}
		visitKey := "R:" + uid.PackageID + "::" + uid.FullName + "|" + checker.CanonicalTypeKey(t)
		if visited[visitKey] {
			return false
		}
		visited[visitKey] = true
		var tmpl *checker.RecordType
		if checked != nil {
			tmpl, _ = checked.Types[uid].(*checker.RecordType)
		}
		if tmpl == nil {
			for _, f := range t.Fields {
				if canReachOwnerType(checked, f.Type, ownerUID, includeEnum, visited, depth+1) {
					return true
				}
			}
			return false
		}
		sub := makeTypeArgMap(tmpl.TypeParams, t.TypeArgs)
		for _, f := range tmpl.Fields {
			ft := f.Type
			if len(sub) > 0 {
				ft = checker.Substitute(ft, sub)
			}
			if canReachOwnerType(checked, ft, ownerUID, includeEnum, visited, depth+1) {
				return true
			}
		}
		return false
	case *checker.EnumType:
		if !includeEnum {
			// Go interface 本身已是固定双字宽间接层，host/go/ dado_bridge_gen.go 中枚举无需额外加指针
			return false
		}
		uid := t.UnitID()
		if uid == ownerUID {
			return true
		}
		if isUnboxedStdlibType(uid) {
			return false
		}
		visitKey := "E:" + uid.PackageID + "::" + uid.FullName + "|" + checker.CanonicalTypeKey(t)
		if visited[visitKey] {
			return false
		}
		visited[visitKey] = true
		var tmpl *checker.EnumType
		if checked != nil {
			tmpl, _ = checked.Types[uid].(*checker.EnumType)
		}
		if tmpl == nil {
			return false
		}
		sub := makeTypeArgMap(tmpl.TypeParams, t.TypeArgs)
		for _, v := range tmpl.Variants {
			if v.Kind == ast.VariantTuple && v.TupleType != nil {
				vt := v.TupleType
				if len(sub) > 0 {
					vt = checker.Substitute(vt, sub)
				}
				if canReachOwnerType(checked, vt, ownerUID, includeEnum, visited, depth+1) {
					return true
				}
			} else if v.Kind == ast.VariantRecord {
				for _, f := range v.Fields {
					ft := f.Type
					if len(sub) > 0 {
						ft = checker.Substitute(ft, sub)
					}
					if canReachOwnerType(checked, ft, ownerUID, includeEnum, visited, depth+1) {
						return true
					}
				}
			}
		}
		return false
	}
	return false
}

func makeTypeArgMap(params []string, args []checker.Type) map[string]checker.Type {
	if len(params) == 0 || len(args) != len(params) {
		return nil
	}
	m := make(map[string]checker.Type, len(params))
	for i, p := range params {
		m[p] = args[i]
	}
	return m
}

func isRecordFieldDadoBoxed(checked *checker.Result, uid ast.UnitID, fieldName string) bool {
	if uid.IsZero() || checked == nil {
		return false
	}
	if uid.PackageID == loader.PkgStdlib && uid.FullName == "core.Fail" {
		return fieldName == "cause"
	}
	tmpl, _ := checked.Types[uid].(*checker.RecordType)
	if tmpl == nil || tmpl.IsHandle {
		return false
	}
	f, ok := tmpl.FieldByName(fieldName)
	if !ok {
		return false
	}
	return canReachOwnerType(checked, f.Type, uid, true, make(map[string]bool), 0)
}

func isRecordFieldHostBoxed(checked *checker.Result, uid ast.UnitID, fieldName string) bool {
	if uid.IsZero() || checked == nil {
		return false
	}
	tmpl, _ := checked.Types[uid].(*checker.RecordType)
	if tmpl == nil || tmpl.IsHandle {
		return false
	}
	f, ok := tmpl.FieldByName(fieldName)
	if !ok {
		return false
	}
	return canReachOwnerType(checked, f.Type, uid, false, make(map[string]bool), 0)
}

func isEnumTupleDadoBoxed(checked *checker.Result, uid ast.UnitID, variantName string) bool {
	if uid.IsZero() || checked == nil || isUnboxedStdlibType(uid) {
		return false
	}
	tmpl, _ := checked.Types[uid].(*checker.EnumType)
	if tmpl == nil {
		return false
	}
	v, ok := tmpl.VariantByName(variantName)
	if !ok || v.Kind != ast.VariantTuple || v.TupleType == nil {
		return false
	}
	return canReachOwnerType(checked, v.TupleType, uid, true, make(map[string]bool), 0)
}

func isEnumFieldDadoBoxed(checked *checker.Result, uid ast.UnitID, variantName, fieldName string) bool {
	if uid.IsZero() || checked == nil || isUnboxedStdlibType(uid) {
		return false
	}
	tmpl, _ := checked.Types[uid].(*checker.EnumType)
	if tmpl == nil {
		return false
	}
	v, ok := tmpl.VariantByName(variantName)
	if !ok || v.Kind != ast.VariantRecord {
		return false
	}
	f, ok := v.FieldByName(fieldName)
	if !ok {
		return false
	}
	return canReachOwnerType(checked, f.Type, uid, true, make(map[string]bool), 0)
}

// typeNeedsFreezeChecked 递归判断 ty 是否可能包含需要 COW 冻结的容器（List / Map / 未具象化 TypeParam）。
// 纯值结构体、纯值枚举、CoreFail、Opt[纯值]、Res[纯值, CoreFail] 均返回 false，从而彻底免除 any(...) 接口装箱堆分配。
func typeNeedsFreezeChecked(checked *checker.Result, ty checker.Type, seen map[string]bool, depth int) bool {
	if ty == nil {
		return false
	}
	if depth > maxTypeWalkDepth {
		return true
	}
	switch t := ty.(type) {
	case *checker.PrimType, *checker.FnType:
		return false
	case *checker.TypeParam, *checker.ListType, *checker.MapType:
		return true
	case *checker.OptType:
		return typeNeedsFreezeChecked(checked, t.Inner, seen, depth)
	case *checker.ResType:
		return typeNeedsFreezeChecked(checked, t.Ok, seen, depth) || typeNeedsFreezeChecked(checked, t.Err, seen, depth)
	case *checker.RecordType:
		if t.IsHandle {
			return false
		}
		if t.PackageID == loader.PkgStdlib {
			switch t.FullName {
			case "bytes.Bytes", "core.Fail", "sys.ExecResult":
				return false
			}
		}
		key := "R:" + checker.CanonicalTypeKey(t)
		if seen[key] {
			return false
		}
		seen[key] = true
		if len(t.Fields) > 0 || t.FullName == "" || checked == nil {
			for _, f := range t.Fields {
				if typeNeedsFreezeChecked(checked, f.Type, seen, depth+1) {
					return true
				}
			}
			return false
		}
		tmpl, _ := checked.Types[t.UnitID()].(*checker.RecordType)
		if tmpl == nil {
			return false
		}
		sub := makeTypeArgMap(tmpl.TypeParams, t.TypeArgs)
		for _, f := range tmpl.Fields {
			ft := f.Type
			if len(sub) > 0 {
				ft = checker.Substitute(ft, sub)
			}
			if typeNeedsFreezeChecked(checked, ft, seen, depth+1) {
				return true
			}
		}
		return false
	case *checker.EnumType:
		if t.PackageID == loader.PkgStdlib {
			switch t.FullName {
			case "fs.OpenMode", "sync.SendStatus":
				return false
			case "core.Node":
				return true
			}
		}
		key := "E:" + checker.CanonicalTypeKey(t)
		if seen[key] {
			return false
		}
		seen[key] = true
		if len(t.Variants) > 0 || checked == nil {
			for _, v := range t.Variants {
				if v.Kind == ast.VariantTuple && typeNeedsFreezeChecked(checked, v.TupleType, seen, depth+1) {
					return true
				}
				for _, f := range v.Fields {
					if typeNeedsFreezeChecked(checked, f.Type, seen, depth+1) {
						return true
					}
				}
			}
			return false
		}
		tmpl, _ := checked.Types[t.UnitID()].(*checker.EnumType)
		if tmpl == nil {
			return false
		}
		sub := makeTypeArgMap(tmpl.TypeParams, t.TypeArgs)
		for _, v := range tmpl.Variants {
			if v.Kind == ast.VariantTuple && v.TupleType != nil {
				vt := v.TupleType
				if len(sub) > 0 {
					vt = checker.Substitute(vt, sub)
				}
				if typeNeedsFreezeChecked(checked, vt, seen, depth+1) {
					return true
				}
			}
			for _, f := range v.Fields {
				ft := f.Type
				if len(sub) > 0 {
					ft = checker.Substitute(ft, sub)
				}
				if typeNeedsFreezeChecked(checked, ft, seen, depth+1) {
					return true
				}
			}
		}
		return false
	}
	return true
}

// ---------- M14b-1：全程序调用图构建、Tarjan SCC 递归环检测与栈深度计数免除 ----------

const stackElideDepthBudget = 256

func isStaticKnownFnExpr(e Expr) bool {
	switch e.Kind {
	case "FnLit", "FnRef", "AdaptedFn", "Rank3Wrap", "EnumTupleCtor":
		return true
	}
	return false
}

func isSyncCallbackRuntimeBridge(goName string) bool {
	switch goName {
	case "dado_rt.CoreWithCleanup", "dado_rt.SyncBoxUpdate", "dado_rt.FSWithOpen",
		"dado_rt.TaskScope", "dado_rt.SyncOnRecv", "dado_rt.SyncOnSend":
		return true
	}
	return false
}

func (b *builder) analyzeCallGraphAndPerf(perfEnabled bool) []string {
	unitIdxByGo := make(map[string]int, len(b.units))
	for i := range b.units {
		unitIdxByGo[b.units[i].GoName] = i
		b.units[i].PerfIdx = -1
	}

	adapterTarget := make(map[string]string, len(b.rank3Adapters))
	for _, a := range b.rank3Adapters {
		if !a.IsVariantCtor {
			adapterTarget[a.GoName] = a.TargetGo
		}
	}

	edges := make([][]int, len(b.units))
	hasIndirect := make([]bool, len(b.units))

	for i := range b.units {
		u := &b.units[i]
		edgeSet := make(map[int]bool)
		addTarget := func(goName string) {
			if idx, ok := unitIdxByGo[goName]; ok {
				edgeSet[idx] = true
			}
		}
		var walkBlock func(blk *Block)
		var walkExpr func(e Expr)
		var walkPat func(p Pattern)
		var walkCodec func(ce CodecExpr)
		walkPat = func(p Pattern) {
			if p.LitExpr != nil {
				walkExpr(*p.LitExpr)
			}
			if p.Inner != nil {
				walkPat(*p.Inner)
			}
			for _, fp := range p.Fields {
				walkPat(fp.Pat)
			}
		}
		walkCodec = func(ce CodecExpr) {
			switch ce.Kind {
			case "Local", "Param":
				hasIndirect[i] = true
			case "CustomData", "CustomPack":
				addTarget(ce.GoName)
				for _, pa := range ce.PackArgs {
					walkExpr(pa)
				}
			case "List", "Opt":
				if ce.SubA != nil {
					walkCodec(*ce.SubA)
				}
			case "Map", "Res":
				if ce.SubA != nil {
					walkCodec(*ce.SubA)
				}
				if ce.SubB != nil {
					walkCodec(*ce.SubB)
				}
			case "Call":
				for _, sa := range ce.SubArgs {
					walkCodec(sa)
				}
			}
		}
		walkBlock = func(blk *Block) {
			if blk == nil {
				return
			}
			for _, st := range blk.Stmts {
				if st.Target != nil {
					walkExpr(*st.Target)
				}
				walkExpr(st.Val)
			}
			if blk.Tail != nil {
				walkExpr(*blk.Tail)
			}
		}
		walkExpr = func(e Expr) {
			switch e.Kind {
			case "DataRef", "FnRef":
				addTarget(e.GoName)
			case "Rank3Wrap":
				if tgt, ok := adapterTarget[e.AdapterGo]; ok {
					addTarget(tgt)
				}
			case "Rank3MethodRef":
				hasIndirect[i] = true
				if e.Target != nil {
					walkExpr(*e.Target)
				}
				if e.Callee != nil {
					walkExpr(*e.Callee)
				}
			case "Rank3Call":
				hasIndirect[i] = true
				if e.Callee != nil {
					walkExpr(*e.Callee)
				}
				for _, a := range e.CallArgs {
					walkExpr(a.Val)
				}
			case "Call":
				if e.Callee != nil {
					if e.Callee.Kind == "FnRef" {
						addTarget(e.Callee.GoName)
						if e.Callee.GoName == "dado_rt.SyncSelect" {
							hasIndirect[i] = true
						} else if isSyncCallbackRuntimeBridge(e.Callee.GoName) {
							for _, a := range e.CallArgs {
								if (a.Val.Ty.Kind == "Fn" || a.Val.Ty.Kind == "Rank3") && !isStaticKnownFnExpr(a.Val) {
									hasIndirect[i] = true
									break
								}
							}
						}
					} else {
						hasIndirect[i] = true
						walkExpr(*e.Callee)
					}
				}
				for _, a := range e.CallArgs {
					walkExpr(a.Val)
				}
			case "AdaptedFn":
				addTarget(e.GoName)
				for _, c := range e.Captures {
					walkExpr(c.Val)
				}
				for _, a := range e.CallArgs {
					walkExpr(a.Val)
				}
			case "SynthCodec":
				if e.Codec != nil {
					walkCodec(*e.Codec)
				}
			case "SomeExpr", "OkExpr", "ErrExpr", "Unary", "Try", "EnumTuple":
				if e.Val != nil {
					walkExpr(*e.Val)
				}
			case "Field":
				if e.Target != nil {
					walkExpr(*e.Target)
				}
				if e.Callee != nil {
					walkExpr(*e.Callee)
				}
			case "Binary", "Coalesce":
				if e.Left != nil {
					walkExpr(*e.Left)
				}
				if e.Right != nil {
					walkExpr(*e.Right)
				}
			case "ListLit":
				for _, el := range e.Elems {
					walkExpr(el)
				}
			case "MapLit":
				for _, en := range e.Entries {
					walkExpr(en.K)
					walkExpr(en.V)
				}
			case "RecordLit", "EnumRecord":
				for _, fi := range e.Fields {
					walkExpr(fi.Val)
				}
			case "FnLit", "BlockExpr":
				walkBlock(e.Block)
			case "IfExpr":
				if e.Cond != nil {
					walkExpr(*e.Cond)
				}
				walkBlock(e.ThenBlk)
				walkBlock(e.ElseBlk)
			case "MatchExpr":
				if e.Target != nil {
					walkExpr(*e.Target)
				}
				for _, arm := range e.Arms {
					walkPat(arm.Pat)
					if arm.Guard != nil {
						walkExpr(*arm.Guard)
					}
					walkExpr(arm.Body)
				}
			case "WhileExpr":
				if e.Cond != nil {
					walkExpr(*e.Cond)
				}
				walkBlock(e.Block)
			case "ForExpr":
				if e.Iter != nil {
					walkExpr(*e.Iter)
				}
				walkBlock(e.Block)
			case "RetExpr":
				if e.Val != nil {
					walkExpr(*e.Val)
				}
			}
		}

		if u.Body != nil {
			walkBlock(u.Body)
		}
		if u.DataExpr != nil {
			walkExpr(*u.DataExpr)
		}
		for _, p := range u.Params {
			if p.DefaultExpr != nil {
				walkExpr(*p.DefaultExpr)
			}
		}
		if len(edgeSet) > 0 {
			adj := make([]int, 0, len(edgeSet))
			for idx := range edgeSet {
				adj = append(adj, idx)
			}
			sort.Ints(adj)
			edges[i] = adj
		}
	}

	// Tarjan SCC 识别所有递归环（含自递归与互递归）
	n := len(b.units)
	dfn := make([]int, n)
	low := make([]int, n)
	onStack := make([]bool, n)
	inCycle := make([]bool, n)
	var stack []int
	timer := 0

	var tarjan func(v int)
	tarjan = func(v int) {
		timer++
		dfn[v] = timer
		low[v] = timer
		stack = append(stack, v)
		onStack[v] = true
		for _, w := range edges[v] {
			if w == v {
				inCycle[v] = true
			}
			if dfn[w] == 0 {
				tarjan(w)
				if low[w] < low[v] {
					low[v] = low[w]
				}
			} else if onStack[w] && dfn[w] < low[v] {
				low[v] = dfn[w]
			}
		}
		if low[v] == dfn[v] {
			var comp []int
			for {
				top := stack[len(stack)-1]
				stack = stack[:len(stack)-1]
				onStack[top] = false
				comp = append(comp, top)
				if top == v {
					break
				}
			}
			if len(comp) > 1 {
				for _, node := range comp {
					inCycle[node] = true
				}
			}
		}
	}
	for i := 0; i < n; i++ {
		if dfn[i] == 0 {
			tarjan(i)
		}
	}

	// 在无环子图上计算 heightDown 与 depthUp（确保经过该单元的无环静态调用链长度严格 < stackElideDepthBudget = 256）
	heightMemo := make([]int, n)
	for i := range heightMemo {
		heightMemo[i] = -1
	}
	var calcHeight func(v int) int
	calcHeight = func(v int) int {
		if inCycle[v] {
			return stackElideDepthBudget
		}
		if heightMemo[v] >= 0 {
			return heightMemo[v]
		}
		heightMemo[v] = 0
		best := 0
		for _, w := range edges[v] {
			if inCycle[w] {
				continue
			}
			h := 1 + calcHeight(w)
			if h > best {
				best = h
			}
		}
		heightMemo[v] = best
		return best
	}

	revEdges := make([][]int, n)
	for v, adj := range edges {
		if inCycle[v] {
			continue
		}
		for _, w := range adj {
			if !inCycle[w] {
				revEdges[w] = append(revEdges[w], v)
			}
		}
	}
	depthMemo := make([]int, n)
	for i := range depthMemo {
		depthMemo[i] = -1
	}
	var calcDepthUp func(v int) int
	calcDepthUp = func(v int) int {
		if inCycle[v] {
			return stackElideDepthBudget
		}
		if depthMemo[v] >= 0 {
			return depthMemo[v]
		}
		depthMemo[v] = 0
		best := 0
		for _, p := range revEdges[v] {
			d := 1 + calcDepthUp(p)
			if d > best {
				best = d
			}
		}
		depthMemo[v] = best
		return best
	}

	var perfUnits []string
	for i := range b.units {
		u := &b.units[i]
		if u.Kind != "data" && !inCycle[i] && !hasIndirect[i] {
			if calcDepthUp(i)+calcHeight(i) < stackElideDepthBudget {
				u.SkipDepthCheck = true
			}
		}
		if perfEnabled && u.PerfLabel != "" {
			u.PerfIdx = len(perfUnits)
			perfUnits = append(perfUnits, u.PerfLabel)
		}
	}
	return perfUnits
}
