package runtime

import (
	"context"
	"dado/internal/ast"
	"dado/internal/checker"
	"dado/internal/loader"
	"dado/internal/token"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
)

type Env struct {
	Parent *Env
	Vars   map[string]Value
}

func NewEnv(parent *Env) *Env {
	return &Env{Parent: parent, Vars: make(map[string]Value)}
}

func (e *Env) Define(name string, v Value) {
	e.Vars[name] = v
}

func (e *Env) Get(name string) (Value, bool) {
	for cur := e; cur != nil; cur = cur.Parent {
		if v, ok := cur.Vars[name]; ok {
			return v, true
		}
	}
	return nil, false
}

func (e *Env) Set(name string, v Value) bool {
	for cur := e; cur != nil; cur = cur.Parent {
		if _, ok := cur.Vars[name]; ok {
			cur.Vars[name] = v
			return true
		}
	}
	return false
}

func (e *Env) Snapshot() *Env {
	if e == nil {
		return nil
	}
	cp := &Env{Parent: e.Parent.Snapshot(), Vars: make(map[string]Value, len(e.Vars))}
	for k, v := range e.Vars {
		cp.Vars[k] = Freeze(v)
	}
	return cp
}

type mutTarget struct {
	env    *Env
	root   string
	fields []string
}

func (m *mutTarget) readUnfrozen() (Value, bool) {
	cur, ok := m.env.Get(m.root)
	if !ok {
		return nil, false
	}
	for _, f := range m.fields {
		rec, isRec := cur.(*RecordVal)
		if !isRec {
			return nil, false
		}
		fv, exists := rec.Fields[f]
		if !exists {
			return nil, false
		}
		cur = fv
	}
	return cur, true
}

func (m *mutTarget) writeBack(newVal Value) {
	if len(m.fields) == 0 {
		m.env.Set(m.root, newVal)
		return
	}
	rootVal, ok := m.env.Get(m.root)
	if !ok {
		return
	}
	updated := setRecordFieldPath(rootVal, m.fields, newVal)
	m.env.Set(m.root, updated)
}

func setRecordFieldPath(obj Value, fields []string, newVal Value) Value {
	rec, ok := obj.(*RecordVal)
	if !ok || len(fields) == 0 {
		return obj
	}
	target := rec
	if rec.shared.Load() {
		target = rec.shallowClone()
	}
	if len(fields) == 1 {
		target.Fields[fields[0]] = newVal
		return target
	}
	target.Fields[fields[0]] = setRecordFieldPath(target.Fields[fields[0]], fields[1:], newVal)
	return target
}

type flowKind int

const (
	flowNone flowKind = iota
	flowRet
	flowBreak
	flowContinue
	flowTryErr
)

type evalSignal struct {
	kind  flowKind
	val   Value
	trace *ErrTrace
}

type HostBridgeFn func(rt *Runtime, args map[string]Value, mutTargets map[string]*mutTarget) (Value, error)

type sharedState struct {
	stdoutMu  sync.Mutex
	stdinMu   sync.Mutex
	dataMu    sync.RWMutex
	dataCache map[ast.UnitID]Value
	handleSeq atomic.Int64
	shutdown  *ShutdownController
	perf      *perfCollector
}

type callFrame struct {
	packageID string
	file      string
	line      int
}

const maxCallDepth = 2048

type Runtime struct {
	Prog          *loader.Program
	Checked       *checker.Result
	Target        string
	Stdin         io.Reader
	Stdout        io.Writer
	Stderr        io.Writer
	Args          []string
	WorkDir       string
	HostRegistry  map[string]HostBridgeFn
	Ctx           context.Context
	abortOnCancel bool // 仅第 2 层质检包隔离边界开启，在循环/调用入口处抢占超时退出
	shared        *sharedState
	curPkgID      string
	curUnit       *ast.Unit
	typeSub       map[string]checker.Type
	frames        []callFrame
	callDepth     int
	perfFrame     *rtPerfFrame
}

func New(prog *loader.Program, checked *checker.Result) *Runtime {
	return &Runtime{
		Prog:         prog,
		Checked:      checked,
		Target:       "go",
		Stdin:        os.Stdin,
		Stdout:       os.Stdout,
		Stderr:       os.Stderr,
		WorkDir:      prog.RootDir,
		HostRegistry: defaultGoHostRegistry(),
		Ctx:          context.Background(),
		shared: &sharedState{
			dataCache: make(map[ast.UnitID]Value),
			shutdown:  NewShutdownController(),
		},
	}
}

func (rt *Runtime) withCtx(ctx context.Context) *Runtime {
	cpFrames := make([]callFrame, len(rt.frames))
	copy(cpFrames, rt.frames)
	return &Runtime{
		Prog:          rt.Prog,
		Checked:       rt.Checked,
		Target:        rt.Target,
		Stdin:         rt.Stdin,
		Stdout:        rt.Stdout,
		Stderr:        rt.Stderr,
		Args:          rt.Args,
		WorkDir:       rt.WorkDir,
		HostRegistry:  rt.HostRegistry,
		Ctx:           ctx,
		abortOnCancel: rt.abortOnCancel,
		shared:        rt.shared,
		curPkgID:      rt.curPkgID,
		curUnit:       rt.curUnit,
		typeSub:       rt.typeSub,
		frames:        cpFrames,
		perfFrame:     rt.perfFrame,
	}
}

func (rt *Runtime) formatLoc(file string, line int) string {
	if file == "" || line <= 0 {
		return ""
	}
	disp := file
	if rt.WorkDir != "" {
		if rel, err := filepath.Rel(rt.WorkDir, file); err == nil && rel != "" && !strings.HasPrefix(rel, "..") {
			disp = filepath.ToSlash(rel)
		}
	}
	return fmt.Sprintf("%s:%d", disp, line)
}

// deepestUserCallLoc 向上回溯调用栈，返回最深的非 stdlib 调用位置（file:line）
func (rt *Runtime) deepestUserCallLoc() string {
	for i := len(rt.frames) - 1; i >= 0; i-- {
		f := rt.frames[i]
		if f.packageID != loader.PkgStdlib && f.file != "" && f.line > 0 {
			return rt.formatLoc(f.file, f.line)
		}
	}
	return ""
}

func (rt *Runtime) RunApp(appName string, args map[string]Value) (Value, error) {
	u, ok := rt.Prog.ByID[ast.UnitID{PackageID: loader.PkgMain, FullName: appName}]
	if !ok || u.Kind != ast.UnitApp {
		return nil, fmt.Errorf("未找到 app 入口: %s", appName)
	}
	return rt.invokeUnit(u, args, nil)
}

func (rt *Runtime) InvokePack(pkgID, fullName string, args map[string]Value) (Value, error) {
	u, ok := rt.Prog.ByID[ast.UnitID{PackageID: pkgID, FullName: fullName}]
	if !ok {
		return nil, fmt.Errorf("未找到 pack 单元: %s", fullName)
	}
	return rt.invokeUnit(u, args, nil)
}

func (rt *Runtime) RunTest(u *ast.Unit) error {
	var pf *rtPerfFrame
	if rt.shared.perf != nil {
		pf = rt.perfEnterUnit(u.ID())
		defer rt.perfExitUnit(pf)
	}
	prevPkg := rt.curPkgID
	prevUnit := rt.curUnit
	rt.curPkgID = u.PackageID
	rt.curUnit = u
	rt.frames = append(rt.frames, callFrame{packageID: u.PackageID, file: u.File, line: u.Span.Line})
	defer func() {
		rt.frames = rt.frames[:len(rt.frames)-1]
		rt.curPkgID = prevPkg
		rt.curUnit = prevUnit
	}()
	env := NewEnv(nil)
	_, sig, err := rt.evalBlock(env, u.Body, nil)
	if err != nil {
		return err
	}
	if sig.kind == flowTryErr {
		return fmt.Errorf("%s", rt.formatTestTryErr(sig.val, sig.trace))
	}
	return nil
}

func (rt *Runtime) evalData(uid ast.UnitID) (Value, error) {
	rt.shared.dataMu.RLock()
	if v, ok := rt.shared.dataCache[uid]; ok {
		rt.shared.dataMu.RUnlock()
		return v, nil
	}
	rt.shared.dataMu.RUnlock()
	u, ok := rt.Prog.ByID[uid]
	if !ok {
		return nil, fmt.Errorf("运行时未找到 data 单元 %s", uid)
	}
	var pf *rtPerfFrame
	if rt.shared.perf != nil && u.PackageID != loader.PkgStdlib {
		pf = rt.perfEnterUnit(uid)
		defer rt.perfExitUnit(pf)
	}
	prevPkg := rt.curPkgID
	prevUnit := rt.curUnit
	rt.curPkgID = u.PackageID
	rt.curUnit = u
	defer func() {
		rt.curPkgID = prevPkg
		rt.curUnit = prevUnit
	}()
	v, _, err := rt.evalExpr(NewEnv(nil), u.DataExpr, nil)
	if err != nil {
		return nil, err
	}
	frozen := Freeze(v)
	rt.shared.dataMu.Lock()
	rt.shared.dataCache[uid] = frozen
	rt.shared.dataMu.Unlock()
	return frozen, nil
}

func (rt *Runtime) subTypes(ts []checker.Type) []checker.Type {
	if len(ts) == 0 || len(rt.typeSub) == 0 {
		return ts
	}
	out := make([]checker.Type, len(ts))
	for i, t := range ts {
		out[i] = checker.Substitute(t, rt.typeSub)
	}
	return out
}

func buildTypeSub(params []string, args []checker.Type) map[string]checker.Type {
	if len(params) == 0 || len(args) != len(params) {
		return nil
	}
	m := make(map[string]checker.Type, len(params))
	for i, p := range params {
		m[p] = args[i]
	}
	return m
}

func (rt *Runtime) invokeUnit(u *ast.Unit, args map[string]Value, mutTargets map[string]*mutTarget) (Value, error) {
	return rt.invokeUnitWithRet(u, args, mutTargets, nil)
}

func (rt *Runtime) invokeUnitWithRet(u *ast.Unit, args map[string]Value, mutTargets map[string]*mutTarget, callRetTy checker.Type) (Value, error) {
	return rt.invokeUnitWithTypes(u, args, mutTargets, callRetTy, nil)
}

func (rt *Runtime) invokeUnitWithTypes(u *ast.Unit, args map[string]Value, mutTargets map[string]*mutTarget, callRetTy checker.Type, callTA []checker.Type) (Value, error) {
	if rt.abortOnCancel && rt.Ctx != nil && rt.Ctx.Err() != nil {
		return nil, errTaskCancelled
	}
	if len(rt.frames) >= maxCallDepth || rt.callDepth >= maxCallDepth {
		return nil, fmt.Errorf("[STACK_OVERFLOW] 调用栈深度超过上限 (%d)，疑似发生无限递归", maxCallDepth)
	}
	rt.callDepth++
	defer func() { rt.callDepth-- }()
	prevPkg := rt.curPkgID
	prevUnit := rt.curUnit
	prevTypeSub := rt.typeSub
	rt.curPkgID = u.PackageID
	rt.curUnit = u
	rt.typeSub = buildTypeSub(u.TypeParams, callTA)
	defer func() {
		rt.curPkgID = prevPkg
		rt.curUnit = prevUnit
		rt.typeSub = prevTypeSub
	}()
	if rt.shared.perf != nil && u.Kind != ast.UnitBridge && u.PackageID != loader.PkgStdlib {
		pf := rt.perfEnterUnit(u.ID())
		defer rt.perfExitUnit(pf)
	}
	if u.Kind == ast.UnitBridge {
		fullArgs := make(map[string]Value, len(u.Params))
		for k, v := range args {
			fullArgs[k] = v
		}
		for _, p := range u.Params {
			if _, supplied := fullArgs[p.Name]; !supplied && p.Default != nil {
				v, _, err := rt.evalExpr(NewEnv(nil), p.Default, nil)
				if err != nil {
					return nil, err
				}
				fullArgs[p.Name] = v
			}
		}
		return rt.callBridge(u, fullArgs, mutTargets, callRetTy)
	}

	fnEnv := NewEnv(nil)
	sig := rt.Checked.UnitSigs[u.ID()]
	for _, p := range u.Params {
		val, supplied := args[p.Name]
		if !supplied && p.Default != nil {
			var err error
			val, _, err = rt.evalExpr(NewEnv(nil), p.Default, nil)
			if err != nil {
				return nil, err
			}
		}
		fnEnv.Define(p.Name, val)
	}

	writeBackMut := func() {
		for pName, target := range mutTargets {
			if latest, ok := fnEnv.Get(pName); ok {
				target.writeBack(latest)
			}
		}
	}

	var expectedRet checker.Type
	if sig != nil {
		expectedRet = sig.Return
	}
	val, flow, err := rt.evalBlock(fnEnv, u.Body, expectedRet)
	writeBackMut()
	if err != nil {
		return nil, err
	}
	if flow.kind == flowRet {
		return flow.val, nil
	}
	if flow.kind == flowTryErr {
		return rt.wrapTryErr(flow.val, flow.trace, expectedRet), nil
	}
	return val, nil
}

func (rt *Runtime) invokeClosure(fn *FnVal, args map[string]Value, mutTargets map[string]*mutTarget) (Value, error) {
	if rt.abortOnCancel && rt.Ctx != nil && rt.Ctx.Err() != nil {
		return nil, errTaskCancelled
	}
	if len(rt.frames) >= maxCallDepth || rt.callDepth >= maxCallDepth {
		return nil, fmt.Errorf("[STACK_OVERFLOW] 调用栈深度超过上限 (%d)，疑似发生无限递归", maxCallDepth)
	}
	rt.callDepth++
	defer func() { rt.callDepth-- }()
	if fn.PackageID != "" || fn.EnclosingUnit != nil || fn.TypeSub != nil {
		prevPkg := rt.curPkgID
		prevUnit := rt.curUnit
		prevTypeSub := rt.typeSub
		if fn.PackageID != "" {
			rt.curPkgID = fn.PackageID
		}
		if fn.EnclosingUnit != nil {
			rt.curUnit = fn.EnclosingUnit
		}
		if fn.TypeSub != nil {
			rt.typeSub = fn.TypeSub
		}
		defer func() {
			rt.curPkgID = prevPkg
			rt.curUnit = prevUnit
			rt.typeSub = prevTypeSub
		}()
	}
	fnEnv := NewEnv(fn.Closure.Snapshot())
	for _, p := range fn.Lit.Params {
		val, supplied := args[p.Name]
		if !supplied && p.Default != nil {
			var err error
			val, _, err = rt.evalExpr(fnEnv, p.Default, nil)
			if err != nil {
				return nil, err
			}
		}
		fnEnv.Define(p.Name, val)
	}

	writeBackMut := func() {
		for pName, target := range mutTargets {
			if latest, ok := fnEnv.Get(pName); ok {
				target.writeBack(latest)
			}
		}
	}

	var expectedRet checker.Type
	if t, ok := rt.Checked.ExprTypes[fn.Lit].(*checker.FnType); ok {
		expectedRet = t.Return
	}
	val, flow, err := rt.evalBlock(fnEnv, fn.Lit.Body, expectedRet)
	writeBackMut()
	if err != nil {
		return nil, err
	}
	if flow.kind == flowRet {
		return flow.val, nil
	}
	if flow.kind == flowTryErr {
		return rt.wrapTryErr(flow.val, flow.trace, expectedRet), nil
	}
	return val, nil
}

func (rt *Runtime) wrapTryErr(errVal Value, trace *ErrTrace, expectedRet checker.Type) Value {
	if resTy, ok := expectedRet.(*checker.ResType); ok && checker.IsCoreFail(resTy.Err) {
		if rec, isRec := errVal.(*RecordVal); !isRec || rec.TypeName != "core.Fail" || (rec.PackageID != "" && rec.PackageID != loader.PkgStdlib) {
			code := "DOMAIN_ERR"
			msg := rt.sanitizeValue(errVal)
			if ev, isEnum := errVal.(*EnumVal); isEnum {
				code = ev.TypeName + "." + ev.Variant
				if dep := loader.DepNameOf(ev.PackageID); dep != "" {
					code = dep + "::" + code
				}
			} else if r, isR := errVal.(*RecordVal); isR && r.TypeName != "" {
				code = r.TypeName
				if dep := loader.DepNameOf(r.PackageID); dep != "" {
					code = dep + "::" + code
				}
			}
			return &ResVal{IsOk: false, Val: MakeCoreFail(code, msg, nil), Trace: trace}
		}
	}
	return &ResVal{IsOk: false, Val: Freeze(errVal), Trace: trace}
}

// sanitizeValue 递归格式化值，任意层级遇到 sealed type 均截断脱敏，绝不泄漏内部字段
func (rt *Runtime) sanitizeValue(v Value) string {
	if v == nil {
		return "<nil>"
	}
	switch x := v.(type) {
	case *RecordVal:
		if x.TypeName != "" {
			if spec, ok := rt.Checked.Types[ast.UnitID{PackageID: x.PackageID, FullName: x.TypeName}].(*checker.RecordType); ok && spec.Sealed {
				return x.TypeName + " (sealed)"
			}
		}
		parts := make([]string, 0, len(x.Order))
		for _, k := range x.Order {
			parts = append(parts, fmt.Sprintf("%s: %s", k, rt.sanitizeValue(x.Fields[k])))
		}
		if x.TypeName != "" {
			if len(parts) == 0 {
				return x.TypeName + " {}"
			}
			return fmt.Sprintf("%s { %s }", x.TypeName, strings.Join(parts, ", "))
		}
		if len(parts) == 0 {
			return "rec {}"
		}
		return fmt.Sprintf("rec { %s }", strings.Join(parts, ", "))
	case *EnumVal:
		base := x.TypeName + "." + x.Variant
		switch x.Kind {
		case ast.VariantTuple:
			return fmt.Sprintf("%s(%s)", base, rt.sanitizeValue(x.TupleVal))
		case ast.VariantRecord:
			if len(x.Order) == 0 {
				return base + " {}"
			}
			parts := make([]string, 0, len(x.Order))
			for _, k := range x.Order {
				parts = append(parts, fmt.Sprintf("%s: %s", k, rt.sanitizeValue(x.Fields[k])))
			}
			return fmt.Sprintf("%s { %s }", base, strings.Join(parts, ", "))
		default:
			return base
		}
	case *ListVal:
		if len(x.Elems) == 0 {
			return "list {}"
		}
		parts := make([]string, len(x.Elems))
		for i, el := range x.Elems {
			parts[i] = rt.sanitizeValue(el)
		}
		return "list { " + strings.Join(parts, ", ") + " }"
	case *MapVal:
		if len(x.Entries) == 0 {
			return "map {}"
		}
		parts := make([]string, len(x.Entries))
		for i, en := range x.Entries {
			parts[i] = fmt.Sprintf("%s: %s", rt.sanitizeValue(en.Key), rt.sanitizeValue(en.Val))
		}
		return "map { " + strings.Join(parts, ", ") + " }"
	case *OptVal:
		if !x.IsSome {
			return "none"
		}
		return fmt.Sprintf("some(%s)", rt.sanitizeValue(x.Val))
	case *ResVal:
		if x.IsOk {
			return fmt.Sprintf("ok(%s)", rt.sanitizeValue(x.Val))
		}
		return fmt.Sprintf("err(%s)", rt.sanitizeValue(x.Val))
	case *HandleVal:
		return fmt.Sprintf("<handle %s>", x.TypeName)
	case *FnVal:
		return "<fn>"
	default:
		return formatVal(v)
	}
}

func (rt *Runtime) evalBlock(parent *Env, block *ast.BlockExpr, expectedRet checker.Type) (Value, evalSignal, error) {
	env := NewEnv(parent)
	for _, stmt := range block.Stmts {
		sig, err := rt.evalStmt(env, stmt, expectedRet)
		if err != nil || sig.kind != flowNone {
			return Unit, sig, err
		}
	}
	if block.Tail == nil {
		return Unit, evalSignal{}, nil
	}
	return rt.evalExpr(env, block.Tail, expectedRet)
}

func (rt *Runtime) evalStmt(env *Env, stmt ast.Stmt, expectedRet checker.Type) (evalSignal, error) {
	switch s := stmt.(type) {
	case *ast.LetStmt:
		val, sig, err := rt.evalExpr(env, s.Value, expectedRet)
		if err != nil || sig.kind != flowNone {
			return sig, err
		}
		if s.Name != "_" {
			env.Define(s.Name, val)
		}
		return evalSignal{}, nil
	case *ast.AssignStmt:
		val, sig, err := rt.evalExpr(env, s.Value, expectedRet)
		if err != nil || sig.kind != flowNone {
			return sig, err
		}
		target := rt.resolveMutTarget(env, s.Target)
		if target == nil {
			return evalSignal{}, fmt.Errorf("%s: 无效赋值目标", s.Target.GetSpan())
		}
		target.writeBack(val)
		return evalSignal{}, nil
	case *ast.ExprStmt:
		_, sig, err := rt.evalExpr(env, s.Expr, expectedRet)
		return sig, err
	}
	return evalSignal{}, nil
}

func (rt *Runtime) resolveMutTarget(env *Env, expr ast.Expr) *mutTarget {
	var fields []string
	cur := expr
	for {
		switch e := cur.(type) {
		case *ast.IdentExpr:
			for i, j := 0, len(fields)-1; i < j; i, j = i+1, j-1 {
				fields[i], fields[j] = fields[j], fields[i]
			}
			return &mutTarget{env: env, root: e.Name, fields: fields}
		case *ast.FieldExpr:
			fields = append(fields, e.Field)
			cur = e.X
		default:
			return nil
		}
	}
}

func (rt *Runtime) evalExpr(env *Env, expr ast.Expr, expectedRet checker.Type) (Value, evalSignal, error) {
	switch e := expr.(type) {
	case *ast.IntLit:
		return &IntVal{V: e.Value}, evalSignal{}, nil
	case *ast.FloatLit:
		return &FloatVal{V: e.Value}, evalSignal{}, nil
	case *ast.BoolLit:
		return &BoolVal{V: e.Value}, evalSignal{}, nil
	case *ast.StrLit:
		return &StrVal{V: e.Value}, evalSignal{}, nil
	case *ast.FStringExpr:
		return rt.evalFStringExpr(env, e, expectedRet)
	case *ast.NoneLit:
		return &OptVal{IsSome: false}, evalSignal{}, nil
	case *ast.UnitLit:
		return Unit, evalSignal{}, nil
	case *ast.IdentExpr:
		v, ok := env.Get(e.Name)
		if !ok {
			return nil, evalSignal{}, fmt.Errorf("%s: 运行时未找到变量 %q", e.Span, e.Name)
		}
		return Freeze(v), evalSignal{}, nil
	case *ast.GenericInstExpr:
		// 泛型类型实参在编译期已校验完毕；记录实参映射供运行时合成 Codec 精确识别真实字段类型
		if info := rt.Checked.AdaptedFns[e]; info != nil {
			fn, err := rt.makeAdaptedFnVal(env, info)
			return fn, evalSignal{}, err
		}
		v, sig, err := rt.evalExpr(env, e.X, expectedRet)
		if err != nil || sig.kind != flowNone {
			return v, sig, err
		}
		if fn, ok := v.(*FnVal); ok {
			if instArgs := rt.subTypes(rt.Checked.InstTypeArgs[e]); len(instArgs) > 0 {
				cp := *fn
				cp.BoundTypeArgs = instArgs
				return &cp, evalSignal{}, nil
			}
		}
		return v, evalSignal{}, nil
	case *ast.FieldExpr:
		return rt.evalFieldExpr(env, e, expectedRet)
	case *ast.RecordLit:
		return rt.evalRecordLit(env, e, expectedRet)
	case *ast.ListLit:
		elems := make([]Value, 0, len(e.Elems))
		for _, el := range e.Elems {
			v, sig, err := rt.evalExpr(env, el, expectedRet)
			if err != nil || sig.kind != flowNone {
				return Unit, sig, err
			}
			elems = append(elems, Freeze(v))
		}
		return &ListVal{Elems: elems}, evalSignal{}, nil
	case *ast.MapLit:
		mv := &MapVal{}
		for _, entry := range e.Entries {
			k, sig, err := rt.evalExpr(env, entry.Key, expectedRet)
			if err != nil || sig.kind != flowNone {
				return Unit, sig, err
			}
			v, sig, err := rt.evalExpr(env, entry.Value, expectedRet)
			if err != nil || sig.kind != flowNone {
				return Unit, sig, err
			}
			mv.Set(k, v)
		}
		return mv, evalSignal{}, nil
	case *ast.FnLit:
		return &FnVal{Lit: e, Closure: env.Snapshot(), PackageID: rt.curPkgID, EnclosingUnit: rt.curUnit, TypeSub: rt.typeSub}, evalSignal{}, nil
	case *ast.CallExpr:
		return rt.evalCallExpr(env, e, nil, expectedRet, e)
	case *ast.PipeExpr:
		return rt.evalPipeExpr(env, e, expectedRet)
	case *ast.UnaryExpr:
		v, sig, err := rt.evalExpr(env, e.X, expectedRet)
		if err != nil || sig.kind != flowNone {
			return Unit, sig, err
		}
		switch e.Op {
		case token.MINUS:
			if iv, ok := v.(*IntVal); ok {
				n, err := checkedNeg(iv.V)
				if err != nil {
					return nil, evalSignal{}, err
				}
				return &IntVal{V: n}, evalSignal{}, nil
			}
			return &FloatVal{V: -v.(*FloatVal).V}, evalSignal{}, nil
		case token.BANG:
			return &BoolVal{V: !v.(*BoolVal).V}, evalSignal{}, nil
		}
	case *ast.BinaryExpr:
		return rt.evalBinaryExpr(env, e, expectedRet)
	case *ast.TryExpr:
		v, sig, err := rt.evalExpr(env, e.X, expectedRet)
		if err != nil || sig.kind != flowNone {
			return Unit, sig, err
		}
		rv := v.(*ResVal)
		if !rv.IsOk {
			tr := AppendErrTrace(rv.Trace, rt.makeErrFrame(e))
			return Unit, evalSignal{kind: flowTryErr, val: Freeze(rv.Val), trace: tr}, nil
		}
		return Freeze(rv.Val), evalSignal{}, nil
	case *ast.OkExpr:
		v, sig, err := rt.evalExpr(env, e.X, expectedRet)
		if err != nil || sig.kind != flowNone {
			return Unit, sig, err
		}
		return &ResVal{IsOk: true, Val: Freeze(v)}, evalSignal{}, nil
	case *ast.ErrExpr:
		v, sig, err := rt.evalExpr(env, e.X, expectedRet)
		if err != nil || sig.kind != flowNone {
			return Unit, sig, err
		}
		return &ResVal{IsOk: false, Val: Freeze(v)}, evalSignal{}, nil
	case *ast.SomeExpr:
		v, sig, err := rt.evalExpr(env, e.X, expectedRet)
		if err != nil || sig.kind != flowNone {
			return Unit, sig, err
		}
		return &OptVal{IsSome: true, Val: Freeze(v)}, evalSignal{}, nil
	case *ast.BlockExpr:
		return rt.evalBlock(env, e, expectedRet)
	case *ast.IfExpr:
		cVal, sig, err := rt.evalExpr(env, e.Cond, expectedRet)
		if err != nil || sig.kind != flowNone {
			return Unit, sig, err
		}
		if cVal.(*BoolVal).V {
			return rt.evalBlock(env, e.Then, expectedRet)
		}
		if e.Else == nil {
			return Unit, evalSignal{}, nil
		}
		return rt.evalExpr(env, e.Else, expectedRet)
	case *ast.MatchExpr:
		return rt.evalMatchExpr(env, e, expectedRet)
	case *ast.ForExpr:
		return rt.evalForExpr(env, e, expectedRet)
	case *ast.WhileExpr:
		return rt.evalWhileExpr(env, e, expectedRet)
	case *ast.RetExpr:
		if e.Value == nil {
			return Unit, evalSignal{kind: flowRet, val: Unit}, nil
		}
		v, sig, err := rt.evalExpr(env, e.Value, expectedRet)
		if err != nil || sig.kind != flowNone {
			return Unit, sig, err
		}
		return Unit, evalSignal{kind: flowRet, val: v}, nil
	case *ast.BreakExpr:
		return Unit, evalSignal{kind: flowBreak}, nil
	case *ast.ContinueExpr:
		return Unit, evalSignal{kind: flowContinue}, nil
	}
	return nil, evalSignal{}, fmt.Errorf("%s: 未支持的表达式求值", expr.GetSpan())
}

func (rt *Runtime) evalFieldExpr(env *Env, e *ast.FieldExpr, expectedRet checker.Type) (Value, evalSignal, error) {
	// 1. 枚举变体：area.Enum.Variant 或 area.Enum[T].Variant
	var areaName, enumName string
	switch base := e.X.(type) {
	case *ast.FieldExpr:
		if areaID, ok := base.X.(*ast.IdentExpr); ok {
			if _, isLocal := env.Get(areaID.Name); !isLocal {
				areaName, enumName = areaID.Name, base.Field
			}
		}
	case *ast.GenericInstExpr:
		if inner, ok := base.X.(*ast.FieldExpr); ok {
			if areaID, ok := inner.X.(*ast.IdentExpr); ok {
				if _, isLocal := env.Get(areaID.Name); !isLocal {
					areaName, enumName = areaID.Name, inner.Field
				}
			}
		}
	}
	if areaName != "" {
		typeID := rt.Checked.ExprUnits[e]
		if typeID.IsZero() {
			if out := rt.Prog.ResolveInPkg(rt.curPkgID, areaName+"."+enumName); out.Unit != nil {
				typeID = out.Unit.ID()
			}
		}
		if enumTy, exists := rt.Checked.Types[typeID].(*checker.EnumType); exists {
			if vSpec, ok := enumTy.VariantByName(e.Field); ok {
				if vSpec.Kind == ast.VariantTuple {
					return &FnVal{VariantPkgID: typeID.PackageID, VariantEnum: typeID.FullName, VariantName: e.Field}, evalSignal{}, nil
				}
				return &EnumVal{PackageID: typeID.PackageID, TypeName: typeID.FullName, Variant: e.Field, Kind: ast.VariantUnit}, evalSignal{}, nil
			}
		}
	}

	// 2. 全局单元引用 area.name（按编译期解析的规范 UnitID 零歧义调度）
	if areaID, ok := e.X.(*ast.IdentExpr); ok {
		if _, isLocal := env.Get(areaID.Name); !isLocal {
			uid := rt.Checked.ExprUnits[e]
			if uid.IsZero() {
				if out := rt.Prog.ResolveInPkg(rt.curPkgID, areaID.Name+"."+e.Field); out.Unit != nil {
					uid = out.Unit.ID()
				}
			}
			if u, ok := rt.Prog.ByID[uid]; ok {
				switch u.Kind {
				case ast.UnitData:
					v, err := rt.evalData(uid)
					return v, evalSignal{}, err
				case ast.UnitPack, ast.UnitBridge, ast.UnitApp:
					if info := rt.Checked.AdaptedFns[e]; info != nil {
						fn, err := rt.makeAdaptedFnVal(env, info)
						return fn, evalSignal{}, err
					}
					return &FnVal{UnitName: u.FullName(), Unit: u}, evalSignal{}, nil
				}
			}
		}
	}

	// 3. 记录字段访问：局部可寻址变量/字段链免冻结读取中间 RecordVal，仅冻结最终取出的字段值 fv
	var obj Value
	if t := rt.resolveMutTarget(env, e.X); t != nil {
		if cur, ok := t.readUnfrozen(); ok {
			obj = cur
		}
	}
	if obj == nil {
		var sig evalSignal
		var err error
		obj, sig, err = rt.evalExpr(env, e.X, expectedRet)
		if err != nil || sig.kind != flowNone {
			return Unit, sig, err
		}
	}
	rec, ok := obj.(*RecordVal)
	if !ok {
		return nil, evalSignal{}, fmt.Errorf("%s: 无法从非记录值 %s 访问字段 %q", e.Span, obj, e.Field)
	}
	fv, exists := rec.Fields[e.Field]
	if !exists {
		return nil, evalSignal{}, fmt.Errorf("%s: 记录中不存在字段 %q", e.Span, e.Field)
	}
	return Freeze(fv), evalSignal{}, nil
}

func (rt *Runtime) callFStringDisplay(toStrFn *FnVal, val Value, sp token.Span) (Value, error) {
	rt.frames = append(rt.frames, callFrame{
		packageID: rt.curPkgID,
		file:      sp.File,
		line:      sp.Line,
	})
	defer func() {
		rt.frames = rt.frames[:len(rt.frames)-1]
	}()
	return rt.invokeFnSingleArg(toStrFn, val)
}

func (rt *Runtime) evalFStringExpr(env *Env, e *ast.FStringExpr, expectedRet checker.Type) (Value, evalSignal, error) {
	var sb strings.Builder
	autoMap := rt.Checked.AutoArgs[e]
	for i, part := range e.Parts {
		if !part.IsExpr {
			sb.WriteString(part.Text)
			continue
		}
		val, sig, err := rt.evalExpr(env, part.Expr, expectedRet)
		if err != nil || sig.kind != flowNone {
			return Unit, sig, err
		}
		var resolved *checker.ResolvedAutoArg
		if autoMap != nil {
			resolved = autoMap[strconv.Itoa(i)]
		}
		if resolved == nil {
			return nil, evalSignal{}, fmt.Errorf("%s: 运行时缺少插值核心 core.Display 转接头", part.Span)
		}
		dispVal, err := rt.evalAutoArg(env, resolved)
		if err != nil {
			return nil, evalSignal{}, err
		}
		dispRec, ok := dispVal.(*RecordVal)
		if !ok {
			return nil, evalSignal{}, fmt.Errorf("%s: core.Display 转接头不是记录值", part.Span)
		}
		toStrFn, ok := dispRec.Fields["to_str"].(*FnVal)
		if !ok {
			return nil, evalSignal{}, fmt.Errorf("%s: core.Display.to_str 不是可调用函数", part.Span)
		}
		strVal, callErr := rt.callFStringDisplay(toStrFn, val, part.Span)
		if callErr != nil {
			return nil, evalSignal{}, callErr
		}
		sv, ok := strVal.(*StrVal)
		if !ok {
			return nil, evalSignal{}, fmt.Errorf("%s: core.Display.to_str 未返回 str", part.Span)
		}
		sb.WriteString(sv.V)
	}
	return &StrVal{V: sb.String()}, evalSignal{}, nil
}

func (rt *Runtime) evalRecordLit(env *Env, e *ast.RecordLit, expectedRet checker.Type) (Value, evalSignal, error) {
	if e.Variant != "" && e.TypeName != nil {
		typeID := rt.Checked.ExprUnits[e]
		if typeID.IsZero() {
			if out := rt.Prog.ResolveInPkg(rt.curPkgID, e.TypeName.FullName()); out.Unit != nil {
				typeID = out.Unit.ID()
			} else {
				typeID = ast.UnitID{PackageID: rt.curPkgID, FullName: e.TypeName.FullName()}
			}
		}
		ev := &EnumVal{
			PackageID: typeID.PackageID,
			TypeName:  typeID.FullName,
			Variant:   e.Variant,
			Kind:      ast.VariantRecord,
			Fields:    make(map[string]Value, len(e.Fields)),
		}
		for _, f := range e.Fields {
			v, sig, err := rt.evalExpr(env, f.Value, expectedRet)
			if err != nil || sig.kind != flowNone {
				return Unit, sig, err
			}
			ev.Order = append(ev.Order, f.Name)
			ev.Fields[f.Name] = Freeze(v)
		}
		return ev, evalSignal{}, nil
	}

	pkgID := ""
	typeName := ""
	if e.TypeName != nil {
		typeID := rt.Checked.ExprUnits[e]
		if typeID.IsZero() {
			if out := rt.Prog.ResolveInPkg(rt.curPkgID, e.TypeName.FullName()); out.Unit != nil {
				typeID = out.Unit.ID()
			} else {
				typeID = ast.UnitID{PackageID: rt.curPkgID, FullName: e.TypeName.FullName()}
			}
		}
		pkgID = typeID.PackageID
		typeName = typeID.FullName
	}
	rec := &RecordVal{
		PackageID: pkgID,
		TypeName:  typeName,
		Fields:    make(map[string]Value, len(e.Fields)),
	}
	for _, f := range e.Fields {
		v, sig, err := rt.evalExpr(env, f.Value, expectedRet)
		if err != nil || sig.kind != flowNone {
			return Unit, sig, err
		}
		rec.Order = append(rec.Order, f.Name)
		rec.Fields[f.Name] = Freeze(v)
	}
	return rec, evalSignal{}, nil
}

func isReadOnlyContainerPrim(fn *FnVal) bool {
	if fn == nil || fn.Unit == nil || fn.Unit.PackageID != loader.PkgStdlib {
		return false
	}
	switch fn.Unit.FullName() {
	case "list.len", "list.at", "map.len", "map.has", "map.get", "bytes.len", "bytes.at", "str.join":
		return true
	}
	return false
}

func (rt *Runtime) evalPipeExpr(env *Env, e *ast.PipeExpr, expectedRet checker.Type) (Value, evalSignal, error) {
	// 若管道右侧为纯只读不逃逸容器原语且左侧可寻址，免冻结读取左侧容器避免误触发父容器 COW
	var leftVal Value
	var calleeExpr ast.Expr = e.Right
	if call, ok := e.Right.(*ast.CallExpr); ok {
		calleeExpr = call.Callee
	}
	if fe, ok := calleeExpr.(*ast.FieldExpr); ok {
		if id, ok := fe.X.(*ast.IdentExpr); ok {
			if _, isLocal := env.Get(id.Name); !isLocal {
				if out := rt.Prog.ResolveInPkg(rt.curPkgID, id.Name+"."+fe.Field); out.Unit != nil && isReadOnlyContainerPrim(&FnVal{Unit: out.Unit}) {
					if t := rt.resolveMutTarget(env, e.Left); t != nil {
						if cur, ok := t.readUnfrozen(); ok {
							leftVal = cur
						}
					}
				}
			}
		}
	}
	if leftVal == nil {
		var sig evalSignal
		var err error
		leftVal, sig, err = rt.evalExpr(env, e.Left, expectedRet)
		if err != nil || sig.kind != flowNone {
			return Unit, sig, err
		}
	}
	if call, ok := e.Right.(*ast.CallExpr); ok {
		return rt.evalCallExpr(env, call, leftVal, expectedRet, call)
	}
	synth := &ast.CallExpr{Callee: e.Right, Span: e.Span}
	return rt.evalCallExpr(env, synth, leftVal, expectedRet, e)
}

func (rt *Runtime) evalAutoArg(env *Env, a *checker.ResolvedAutoArg) (Value, error) {
	switch a.Kind {
	case checker.AutoArgLocal:
		v, ok := env.Get(a.Name)
		if !ok {
			return nil, fmt.Errorf("运行时未找到 = auto 局部转接头 %q", a.Name)
		}
		return Freeze(v), nil
	case checker.AutoArgData:
		return rt.evalData(a.TargetID)
	case checker.AutoArgPackCall:
		u, ok := rt.Prog.ByID[a.TargetID]
		if !ok {
			return nil, fmt.Errorf("运行时未找到条件组合转接头包 %s", a.TargetID)
		}
		subVals := make(map[string]Value, len(a.SubArgs))
		for k, sub := range a.SubArgs {
			sv, err := rt.evalAutoArg(env, sub)
			if err != nil {
				return nil, err
			}
			subVals[k] = sv
		}
		return rt.invokeUnitWithTypes(u, subVals, nil, nil, rt.subTypes(a.TypeArgs))
	case checker.AutoArgSynthCodec:
		var subVals map[string]Value
		if len(a.SubArgs) > 0 {
			subVals = make(map[string]Value, len(a.SubArgs))
			for k, sub := range a.SubArgs {
				sv, err := rt.evalAutoArg(env, sub)
				if err != nil {
					return nil, err
				}
				subVals[k] = Freeze(sv)
			}
		}
		return synthesizeCodec(a.CodecType, subVals, rt.typeSub), nil
	default:
		return nil, fmt.Errorf("未知的 auto 转接头求值类型")
	}
}

func (rt *Runtime) evalCallExpr(env *Env, e *ast.CallExpr, pipedVal Value, expectedRet checker.Type, callNode ast.Expr) (Value, evalSignal, error) {
	if callNode != nil && rt.Checked.PureCheckTargets != nil {
		if targetID, ok := rt.Checked.PureCheckTargets[callNode]; ok {
			if pi := rt.Checked.Purity[targetID]; pi != nil && !pi.IsPure() {
				if loc := rt.formatLoc(e.Span.File, e.Span.Line); loc != "" {
					return nil, evalSignal{}, fmt.Errorf("%s: 断言失败 assert.is_pure: %s 非纯计算（%s）", loc, targetID.FullName, pi.Label())
				}
				return nil, evalSignal{}, fmt.Errorf("断言失败 assert.is_pure: %s 非纯计算（%s）", targetID.FullName, pi.Label())
			}
			return Unit, evalSignal{}, nil
		}
	}
	calleeVal, sig, err := rt.evalExpr(env, e.Callee, expectedRet)
	if err != nil || sig.kind != flowNone {
		return Unit, sig, err
	}
	fn, ok := calleeVal.(*FnVal)
	if !ok {
		return nil, evalSignal{}, fmt.Errorf("%s: 目标 %s 不可调用", e.Span, calleeVal)
	}

	paramNames := rt.paramNamesOf(fn)
	argsMap := make(map[string]Value)
	mutTargets := make(map[string]*mutTarget)
	readOnlyPrim := isReadOnlyContainerPrim(fn)

	if pipedVal != nil && len(paramNames) > 0 {
		if readOnlyPrim {
			argsMap[paramNames[0]] = pipedVal
		} else {
			argsMap[paramNames[0]] = Freeze(pipedVal)
		}
	}

	for i, a := range e.Args {
		var v Value
		var t *mutTarget
		if a.Mut || readOnlyPrim {
			t = rt.resolveMutTarget(env, a.Value)
			if t != nil {
				if cur, ok := t.readUnfrozen(); ok {
					v = cur
				}
			}
		}
		if v == nil {
			var asig evalSignal
			var err error
			v, asig, err = rt.evalExpr(env, a.Value, expectedRet)
			if err != nil || asig.kind != flowNone {
				return Unit, asig, err
			}
			if !a.Mut && !readOnlyPrim {
				v = Freeze(v)
			}
		}
		pName := a.Name
		// 1 参 FnType 允许别名参数名，统一映射到被调方实际形参名 paramNames[0]
		if len(paramNames) == 1 && len(e.Args) == 1 && pipedVal == nil {
			pName = paramNames[0]
		} else if pName == "" && i < len(paramNames) {
			pName = paramNames[i]
		}
		argsMap[pName] = v
		if a.Mut && t != nil {
			mutTargets[pName] = t
		}
	}

	// 注入编译期静态配对好的 = auto 默认转接头参数
	if callNode != nil && rt.Checked.AutoArgs != nil {
		if autoMap := rt.Checked.AutoArgs[callNode]; autoMap != nil {
			for pName, resolved := range autoMap {
				if _, already := argsMap[pName]; !already {
					av, err := rt.evalAutoArg(env, resolved)
					if err != nil {
						return nil, evalSignal{}, err
					}
					argsMap[pName] = av
				}
			}
		}
	}

	if fn.Native != nil {
		var arg Value = Unit
		if len(paramNames) > 0 {
			arg = argsMap[paramNames[0]]
		}
		res, err := fn.Native(rt, arg)
		if err != nil {
			return nil, evalSignal{}, err
		}
		return res, evalSignal{}, nil
	}

	if fn.VariantEnum != "" {
		return &EnumVal{
			PackageID: fn.VariantPkgID,
			TypeName:  fn.VariantEnum,
			Variant:   fn.VariantName,
			Kind:      ast.VariantTuple,
			TupleVal:  Freeze(argsMap["val"]),
		}, evalSignal{}, nil
	}

	callSp := e.Span
	if callSp.Line == 0 && callNode != nil {
		callSp = callNode.GetSpan()
	}
	rt.frames = append(rt.frames, callFrame{
		packageID: rt.curPkgID,
		file:      callSp.File,
		line:      callSp.Line,
	})
	defer func() {
		rt.frames = rt.frames[:len(rt.frames)-1]
	}()

	var res Value
	var callRetTy checker.Type
	var callTA []checker.Type
	if callNode != nil && rt.Checked.ExprTypes != nil {
		callRetTy = rt.Checked.ExprTypes[callNode]
	}
	if callNode != nil && rt.Checked.CallTypeArgs != nil {
		callTA = rt.subTypes(rt.Checked.CallTypeArgs[callNode])
	}
	if len(callTA) == 0 && len(fn.BoundTypeArgs) > 0 {
		callTA = fn.BoundTypeArgs
	}
	res, err = rt.invokeFnWithTypes(fn, argsMap, mutTargets, callRetTy, callTA)
	if err != nil {
		return nil, evalSignal{}, err
	}
	return res, evalSignal{}, nil
}

func (rt *Runtime) makeAdaptedFnVal(env *Env, info *checker.AdaptedFnInfo) (*FnVal, error) {
	u, ok := rt.Prog.ByID[info.TargetID]
	if !ok {
		return nil, fmt.Errorf("运行时未找到适配目标包 %s", info.TargetID)
	}
	var autoVals map[string]Value
	if len(info.ResolvedAutos) > 0 {
		autoVals = make(map[string]Value, len(info.ResolvedAutos))
		for k, resolved := range info.ResolvedAutos {
			v, err := rt.evalAutoArg(env, resolved)
			if err != nil {
				return nil, err
			}
			autoVals[k] = Freeze(v)
		}
	}
	return &FnVal{
		Adapted: &AdaptedFnVal{
			Target:     u,
			KeptParams: info.KeptParams,
			AutoVals:   autoVals,
			TypeArgs:   rt.subTypes(info.TypeArgs),
		},
	}, nil
}

func (rt *Runtime) invokeFn(fn *FnVal, argsMap map[string]Value, mutTargets map[string]*mutTarget, callRetTy checker.Type) (Value, error) {
	return rt.invokeFnWithTypes(fn, argsMap, mutTargets, callRetTy, fn.BoundTypeArgs)
}

func (rt *Runtime) invokeFnWithTypes(fn *FnVal, argsMap map[string]Value, mutTargets map[string]*mutTarget, callRetTy checker.Type, callTA []checker.Type) (Value, error) {
	if fn.Adapted != nil {
		fullArgs := make(map[string]Value, len(fn.Adapted.Target.Params))
		for k, v := range argsMap {
			fullArgs[k] = v
		}
		for k, av := range fn.Adapted.AutoVals {
			fullArgs[k] = Freeze(av)
		}
		ta := fn.Adapted.TypeArgs
		if len(ta) == 0 {
			ta = callTA
		}
		// 未传入且非 = auto 的尾部默认参数由 invokeUnitWithTypes 在每次调用时重新求值，绝不冻结副作用表达式
		return rt.invokeUnitWithTypes(fn.Adapted.Target, fullArgs, mutTargets, callRetTy, ta)
	}
	if fn.Unit != nil {
		return rt.invokeUnitWithTypes(fn.Unit, argsMap, mutTargets, callRetTy, callTA)
	}
	if fn.Lit != nil {
		return rt.invokeClosure(fn, argsMap, mutTargets)
	}
	if fn.Native != nil {
		var arg Value = Unit
		for _, v := range argsMap {
			arg = v
			break
		}
		return fn.Native(rt, Freeze(arg))
	}
	if fn.VariantEnum != "" {
		return &EnumVal{
			PackageID: fn.VariantPkgID,
			TypeName:  fn.VariantEnum,
			Variant:   fn.VariantName,
			Kind:      ast.VariantTuple,
			TupleVal:  Freeze(argsMap["val"]),
		}, nil
	}
	return nil, fmt.Errorf("无效函数值")
}

func (rt *Runtime) paramNamesOf(fn *FnVal) []string {
	if fn.Adapted != nil {
		return fn.Adapted.KeptParams
	}
	if fn.Native != nil {
		return []string{"value"}
	}
	if fn.VariantEnum != "" {
		return []string{"val"}
	}
	if fn.Unit != nil {
		names := make([]string, len(fn.Unit.Params))
		for i, p := range fn.Unit.Params {
			names[i] = p.Name
		}
		return names
	}
	if fn.Lit != nil {
		names := make([]string, len(fn.Lit.Params))
		for i, p := range fn.Lit.Params {
			names[i] = p.Name
		}
		return names
	}
	return nil
}

func (rt *Runtime) evalBinaryExpr(env *Env, e *ast.BinaryExpr, expectedRet checker.Type) (Value, evalSignal, error) {
	switch e.Op {
	case token.AND:
		lv, sig, err := rt.evalExpr(env, e.Left, expectedRet)
		if err != nil || sig.kind != flowNone {
			return Unit, sig, err
		}
		if !lv.(*BoolVal).V {
			return &BoolVal{V: false}, evalSignal{}, nil
		}
		rv, sig, err := rt.evalExpr(env, e.Right, expectedRet)
		if err != nil || sig.kind != flowNone {
			return Unit, sig, err
		}
		return &BoolVal{V: rv.(*BoolVal).V}, evalSignal{}, nil
	case token.OR:
		lv, sig, err := rt.evalExpr(env, e.Left, expectedRet)
		if err != nil || sig.kind != flowNone {
			return Unit, sig, err
		}
		if lv.(*BoolVal).V {
			return &BoolVal{V: true}, evalSignal{}, nil
		}
		rv, sig, err := rt.evalExpr(env, e.Right, expectedRet)
		if err != nil || sig.kind != flowNone {
			return Unit, sig, err
		}
		return &BoolVal{V: rv.(*BoolVal).V}, evalSignal{}, nil
	case token.COALESCE:
		lv, sig, err := rt.evalExpr(env, e.Left, expectedRet)
		if err != nil || sig.kind != flowNone {
			return Unit, sig, err
		}
		opt := lv.(*OptVal)
		if opt.IsSome {
			return Freeze(opt.Val), evalSignal{}, nil
		}
		return rt.evalExpr(env, e.Right, expectedRet)
	}

	lv, sig, err := rt.evalExpr(env, e.Left, expectedRet)
	if err != nil || sig.kind != flowNone {
		return Unit, sig, err
	}
	rv, sig, err := rt.evalExpr(env, e.Right, expectedRet)
	if err != nil || sig.kind != flowNone {
		return Unit, sig, err
	}

	switch e.Op {
	case token.EQ:
		return &BoolVal{V: Equal(lv, rv)}, evalSignal{}, nil
	case token.NE:
		return &BoolVal{V: !Equal(lv, rv)}, evalSignal{}, nil
	case token.PLUS:
		switch l := lv.(type) {
		case *IntVal:
			n, err := checkedAdd(l.V, rv.(*IntVal).V)
			if err != nil {
				return nil, evalSignal{}, err
			}
			return &IntVal{V: n}, evalSignal{}, nil
		case *FloatVal:
			return &FloatVal{V: l.V + rv.(*FloatVal).V}, evalSignal{}, nil
		case *StrVal:
			return &StrVal{V: l.V + rv.(*StrVal).V}, evalSignal{}, nil
		}
	case token.MINUS:
		switch l := lv.(type) {
		case *IntVal:
			n, err := checkedSub(l.V, rv.(*IntVal).V)
			if err != nil {
				return nil, evalSignal{}, err
			}
			return &IntVal{V: n}, evalSignal{}, nil
		case *FloatVal:
			return &FloatVal{V: l.V - rv.(*FloatVal).V}, evalSignal{}, nil
		}
	case token.STAR:
		switch l := lv.(type) {
		case *IntVal:
			n, err := checkedMul(l.V, rv.(*IntVal).V)
			if err != nil {
				return nil, evalSignal{}, err
			}
			return &IntVal{V: n}, evalSignal{}, nil
		case *FloatVal:
			return &FloatVal{V: l.V * rv.(*FloatVal).V}, evalSignal{}, nil
		}
	case token.SLASH:
		switch l := lv.(type) {
		case *IntVal:
			n, err := checkedDiv(l.V, rv.(*IntVal).V)
			if err != nil {
				return nil, evalSignal{}, err
			}
			return &IntVal{V: n}, evalSignal{}, nil
		case *FloatVal:
			r := rv.(*FloatVal).V
			if r == 0 {
				return nil, evalSignal{}, fmt.Errorf("[DIV_BY_ZERO] 浮点除零错误")
			}
			return &FloatVal{V: l.V / r}, evalSignal{}, nil
		}
	case token.PERCENT:
		n, err := checkedMod(lv.(*IntVal).V, rv.(*IntVal).V)
		if err != nil {
			return nil, evalSignal{}, err
		}
		return &IntVal{V: n}, evalSignal{}, nil
	case token.LT, token.LE, token.GT, token.GE:
		return evalCompare(e.Op, lv, rv), evalSignal{}, nil
	}
	return nil, evalSignal{}, fmt.Errorf("%s: 不支持的二元运算 %s", e.Span, e.Op)
}

func evalCompare(op token.Kind, lv, rv Value) Value {
	if l, ok := lv.(*FloatVal); ok {
		r := rv.(*FloatVal).V
		switch op {
		case token.LT:
			return &BoolVal{V: l.V < r}
		case token.LE:
			return &BoolVal{V: l.V <= r}
		case token.GT:
			return &BoolVal{V: l.V > r}
		case token.GE:
			return &BoolVal{V: l.V >= r}
		}
		return &BoolVal{V: false}
	}
	var cmp int
	switch l := lv.(type) {
	case *IntVal:
		r := rv.(*IntVal).V
		if l.V < r {
			cmp = -1
		} else if l.V > r {
			cmp = 1
		}
	case *StrVal:
		r := rv.(*StrVal).V
		if l.V < r {
			cmp = -1
		} else if l.V > r {
			cmp = 1
		}
	}
	switch op {
	case token.LT:
		return &BoolVal{V: cmp < 0}
	case token.LE:
		return &BoolVal{V: cmp <= 0}
	case token.GT:
		return &BoolVal{V: cmp > 0}
	case token.GE:
		return &BoolVal{V: cmp >= 0}
	}
	return &BoolVal{V: false}
}

func (rt *Runtime) evalMatchExpr(env *Env, e *ast.MatchExpr, expectedRet checker.Type) (Value, evalSignal, error) {
	target, sig, err := rt.evalExpr(env, e.Target, expectedRet)
	if err != nil || sig.kind != flowNone {
		return Unit, sig, err
	}
	target = Freeze(target)
	for _, arm := range e.Arms {
		armEnv := NewEnv(env)
		if !matchPattern(armEnv, arm.Pattern, target) {
			continue
		}
		if arm.Guard != nil {
			gv, gsig, err := rt.evalExpr(armEnv, arm.Guard, expectedRet)
			if err != nil || gsig.kind != flowNone {
				return Unit, gsig, err
			}
			if !gv.(*BoolVal).V {
				continue
			}
		}
		return rt.evalExpr(armEnv, arm.Body, expectedRet)
	}
	return nil, evalSignal{}, fmt.Errorf("%s: match 未匹配到任何分支（值: %s）", e.Span, formatVal(target))
}

func matchPattern(env *Env, pat ast.Pattern, target Value) bool {
	switch p := pat.(type) {
	case *ast.WildcardPat:
		return true
	case *ast.BindPat:
		env.Define(p.Name, target)
		return true
	case *ast.EnumPat:
		ev, ok := target.(*EnumVal)
		if !ok || ev.Variant != p.Variant || ev.Kind != p.Kind {
			return false
		}
		switch p.Kind {
		case ast.VariantUnit:
			return true
		case ast.VariantTuple:
			return matchPattern(env, p.Inner, ev.TupleVal)
		case ast.VariantRecord:
			// 开放字段匹配：仅校验写出的字段，未写字段默认忽略
			for _, fp := range p.Fields {
				fv, exists := ev.Fields[fp.Name]
				if !exists || !matchPattern(env, fp.Pat, fv) {
					return false
				}
			}
			return true
		}
	case *ast.RecordPat:
		rec, ok := target.(*RecordVal)
		if !ok {
			return false
		}
		for _, fp := range p.Fields {
			fv, exists := rec.Fields[fp.Name]
			if !exists || !matchPattern(env, fp.Pat, fv) {
				return false
			}
		}
		return true
	case *ast.SomePat:
		ov, ok := target.(*OptVal)
		if !ok || !ov.IsSome {
			return false
		}
		return matchPattern(env, p.Inner, ov.Val)
	case *ast.NonePat:
		ov, ok := target.(*OptVal)
		return ok && !ov.IsSome
	case *ast.OkPat:
		rv, ok := target.(*ResVal)
		if !ok || !rv.IsOk {
			return false
		}
		return matchPattern(env, p.Inner, rv.Val)
	case *ast.ErrPat:
		rv, ok := target.(*ResVal)
		if !ok || rv.IsOk {
			return false
		}
		return matchPattern(env, p.Inner, rv.Val)
	case *ast.LitPat:
		switch l := p.Value.(type) {
		case *ast.IntLit:
			return Equal(target, &IntVal{V: l.Value})
		case *ast.StrLit:
			return Equal(target, &StrVal{V: l.Value})
		case *ast.BoolLit:
			return Equal(target, &BoolVal{V: l.Value})
		}
	}
	return false
}

func (rt *Runtime) evalForExpr(env *Env, e *ast.ForExpr, expectedRet checker.Type) (Value, evalSignal, error) {
	iterVal, sig, err := rt.evalExpr(env, e.Iter, expectedRet)
	if err != nil || sig.kind != flowNone {
		return Unit, sig, err
	}
	iterVal = Freeze(iterVal)
	var items []Value
	switch it := iterVal.(type) {
	case *ListVal:
		items = it.Elems
	case *MapVal:
		for _, entry := range it.Entries {
			items = append(items, entry.Key)
		}
	}
	for _, item := range items {
		if rt.abortOnCancel && rt.Ctx != nil && rt.Ctx.Err() != nil {
			return Unit, evalSignal{}, errTaskCancelled
		}
		loopEnv := NewEnv(env)
		loopEnv.Define(e.Var, item)
		_, bsig, err := rt.evalBlock(loopEnv, e.Body, expectedRet)
		if err != nil {
			return Unit, evalSignal{}, err
		}
		if bsig.kind == flowBreak {
			break
		}
		if bsig.kind == flowContinue {
			continue
		}
		if bsig.kind == flowRet || bsig.kind == flowTryErr {
			return Unit, bsig, nil
		}
	}
	return Unit, evalSignal{}, nil
}

func (rt *Runtime) evalWhileExpr(env *Env, e *ast.WhileExpr, expectedRet checker.Type) (Value, evalSignal, error) {
	for {
		if rt.abortOnCancel && rt.Ctx != nil && rt.Ctx.Err() != nil {
			return Unit, evalSignal{}, errTaskCancelled
		}
		cVal, sig, err := rt.evalExpr(env, e.Cond, expectedRet)
		if err != nil || sig.kind != flowNone {
			return Unit, sig, err
		}
		if !cVal.(*BoolVal).V {
			break
		}
		_, bsig, err := rt.evalBlock(env, e.Body, expectedRet)
		if err != nil {
			return Unit, evalSignal{}, err
		}
		if bsig.kind == flowBreak {
			break
		}
		if bsig.kind == flowContinue {
			continue
		}
		if bsig.kind == flowRet || bsig.kind == flowTryErr {
			return Unit, bsig, nil
		}
	}
	return Unit, evalSignal{}, nil
}
