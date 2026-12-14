package irbuild

import (
	"dado/internal/ast"
	"dado/internal/checker"
	"dado/internal/loader"
	"fmt"
	"path/filepath"
	"sort"
	"strings"
)

type localBinding struct {
	goName   string
	isMutPtr bool
	ty       checker.Type
}

type localScope struct {
	parent *localScope
	vars   map[string]localBinding
}

func newLocalScope(parent *localScope) *localScope {
	return &localScope{parent: parent, vars: make(map[string]localBinding)}
}

func (s *localScope) define(name string, b localBinding) {
	s.vars[name] = b
}

func (s *localScope) lookup(name string) (localBinding, bool) {
	for cur := s; cur != nil; cur = cur.parent {
		if b, ok := cur.vars[name]; ok {
			return b, true
		}
	}
	return localBinding{}, false
}

type builder struct {
	prog    *loader.Program
	checked *checker.Result

	localSeq int

	hasCoreNode   bool
	hasCodecs     bool
	hasNodeBridge bool
	isTestRunner  bool
	inTestTop     bool
	curUnitPkgID  string
	curUnit       *ast.Unit
	typeSub       map[string]checker.Type

	unitQueued map[ast.UnitID]bool
	unitQueue  []ast.UnitID
	units      []UnitDecl

	typeQueued map[ast.UnitID]bool
	typeQueue  []ast.UnitID
	types      []TypeDecl

	anonSeen map[string]bool
	anonRecs []AnonRecDecl

	rank3Names        map[string]string
	rank3Templates    map[string]*checker.FnType
	rank3Entries      map[string][]rank3InstEntry
	rank3Ifaces       []Rank3Iface
	rank3AdapterNames map[string]string
	rank3Adapters     []Rank3Adapter

	codecNames map[string]string
	codecs     []CodecDecl

	bridgeImportMap map[string]string
	pkgSchemas      map[string]*PkgBridgeSchema
	bridgeImports   []BridgeImport
	bridgeHelperMap map[string]bridgeHelperPair
	bridgeHelpers   []BridgeHelper
	bridges         []BridgeDecl

	buildErr error
}

// Build 从已检查通过的 Program + checker.Result 构建面向指定 app 的闭合 Typed IR（单真相前端）。
func Build(prog *loader.Program, checked *checker.Result, appName string) (*Program, error) {
	return BuildWithPerf(prog, checked, appName, false)
}

func BuildWithPerf(prog *loader.Program, checked *checker.Result, appName string, perfEnabled bool) (*Program, error) {
	appUID := ast.UnitID{PackageID: loader.PkgMain, FullName: appName}
	appUnit, ok := prog.ByID[appUID]
	if !ok || appUnit.Kind != ast.UnitApp {
		return nil, fmt.Errorf("未找到 app 入口: %s", appName)
	}
	appSig := checked.UnitSigs[appUID]
	if appSig == nil {
		return nil, fmt.Errorf("app %s 缺少已解析签名", appName)
	}

	b := newBuilder(prog, checked)

	// 从目标 app 入口开始闭包可达性分析（自动剪枝未使用的 test / lint / 无关包）
	b.enqueueUnit(appUID)
	if err := b.drainQueues(); err != nil {
		return nil, err
	}

	// 组装 app CLI 参数元数据
	appParams := b.buildAppParams(appUnit, appSig)
	appRetType := b.lowerType(appSig.Return)

	// 若 app 参数默认值或返回值触发了额外单元或类型，继续排空双队列
	if err := b.drainQueues(); err != nil {
		return nil, err
	}

	b.sortOutputs()
	perfUnits := b.analyzeCallGraphAndPerf(perfEnabled)

	return &Program{
		AppName:       appName,
		AppGoName:     MangleUnit(appUID),
		AppParams:     appParams,
		AppRetType:    appRetType,
		HasCoreNode:   b.hasCoreNode,
		HasCodecs:     b.hasCodecs,
		HasNodeBridge: b.hasNodeBridge,
		PerfEnabled:   perfEnabled,
		PerfUnits:     perfUnits,
		Types:         b.types,
		AnonRecs:      b.anonRecs,
		Rank3Ifaces:   b.rank3Ifaces,
		Rank3Adapters: b.rank3Adapters,
		Codecs:        b.codecs,
		BridgeImports: b.bridgeImports,
		BridgeHelpers: b.bridgeHelpers,
		Bridges:       b.bridges,
		Units:         b.units,
	}, nil
}

// BuildTests 构建面向主项目全部 test 单元的原生测试引导程序 Typed IR（次中层规范 §3.3）。
func BuildTests(prog *loader.Program, checked *checker.Result) (*Program, error) {
	return BuildTestsWithPerf(prog, checked, false)
}

func BuildTestsWithPerf(prog *loader.Program, checked *checker.Result, perfEnabled bool) (*Program, error) {
	b := newBuilder(prog, checked)
	b.isTestRunner = true
	var testUnits []*ast.Unit
	for _, u := range prog.Units {
		if u.Kind == ast.UnitTest && u.PackageID == loader.PkgMain {
			testUnits = append(testUnits, u)
		}
	}
	sort.Slice(testUnits, func(i, j int) bool { return testUnits[i].FullName() < testUnits[j].FullName() })

	tests := make([]TestEntry, 0, len(testUnits))
	for _, u := range testUnits {
		uid := u.ID()
		b.enqueueUnit(uid)
		tests = append(tests, TestEntry{
			Name:   u.FullName(),
			Doc:    u.Doc,
			GoName: MangleUnit(uid),
		})
	}
	if err := b.drainQueues(); err != nil {
		return nil, err
	}
	b.sortOutputs()
	perfUnits := b.analyzeCallGraphAndPerf(perfEnabled)

	return &Program{
		AppName:       "dado.test_runner",
		AppGoName:     "dado_test_runner",
		AppRetType:    TypeRef{Kind: "Unit"},
		HasCoreNode:   b.hasCoreNode,
		HasCodecs:     b.hasCodecs,
		HasNodeBridge: b.hasNodeBridge,
		IsTestRunner:  true,
		PerfEnabled:   perfEnabled,
		PerfUnits:     perfUnits,
		Tests:         tests,
		Types:         b.types,
		AnonRecs:      b.anonRecs,
		Rank3Ifaces:   b.rank3Ifaces,
		Rank3Adapters: b.rank3Adapters,
		Codecs:        b.codecs,
		BridgeImports: b.bridgeImports,
		BridgeHelpers: b.bridgeHelpers,
		Bridges:       b.bridges,
		Units:         b.units,
	}, nil
}

func newBuilder(prog *loader.Program, checked *checker.Result) *builder {
	return &builder{
		prog:              prog,
		checked:           checked,
		unitQueued:        make(map[ast.UnitID]bool),
		typeQueued:        make(map[ast.UnitID]bool),
		anonSeen:          make(map[string]bool),
		rank3Names:        make(map[string]string),
		rank3Templates:    make(map[string]*checker.FnType),
		rank3Entries:      make(map[string][]rank3InstEntry),
		rank3AdapterNames: make(map[string]string),
		codecNames:        make(map[string]string),
		bridgeImportMap:   make(map[string]string),
		pkgSchemas:        make(map[string]*PkgBridgeSchema),
		bridgeHelperMap:   make(map[string]bridgeHelperPair),
	}
}

func (b *builder) sortOutputs() {
	sort.Slice(b.types, func(i, j int) bool { return b.types[i].GoName < b.types[j].GoName })
	sort.Slice(b.anonRecs, func(i, j int) bool { return b.anonRecs[i].GoName < b.anonRecs[j].GoName })
	sort.Slice(b.units, func(i, j int) bool { return b.units[i].GoName < b.units[j].GoName })
	sort.Slice(b.bridgeImports, func(i, j int) bool { return b.bridgeImports[i].Alias < b.bridgeImports[j].Alias })
	sort.Slice(b.bridgeHelpers, func(i, j int) bool { return b.bridgeHelpers[i].InName < b.bridgeHelpers[j].InName })
	sort.Slice(b.bridges, func(i, j int) bool { return b.bridges[i].GoName < b.bridges[j].GoName })
}

func (b *builder) formatUserLoc(file string, line int) string {
	if file == "" || line <= 0 {
		return ""
	}
	display := file
	if b.prog != nil && b.prog.RootDir != "" {
		if rel, err := filepath.Rel(b.prog.RootDir, file); err == nil && rel != "" && !strings.HasPrefix(rel, "..") {
			display = rel
		}
	}
	return fmt.Sprintf("%s:%d", filepath.ToSlash(display), line)
}

func (b *builder) drainQueues() error {
	for len(b.unitQueue) > 0 || len(b.typeQueue) > 0 {
		for len(b.unitQueue) > 0 {
			uid := b.unitQueue[0]
			b.unitQueue = b.unitQueue[1:]
			b.processUnit(uid)
			if b.buildErr != nil {
				return b.buildErr
			}
		}
		for len(b.typeQueue) > 0 {
			tid := b.typeQueue[0]
			b.typeQueue = b.typeQueue[1:]
			b.processTypeDecl(tid)
			if b.buildErr != nil {
				return b.buildErr
			}
		}
	}
	return nil
}

func (b *builder) subType(t checker.Type) checker.Type {
	if t == nil || len(b.typeSub) == 0 {
		return t
	}
	return checker.Substitute(t, b.typeSub)
}

func (b *builder) subTypes(ts []checker.Type) []checker.Type {
	if len(ts) == 0 || len(b.typeSub) == 0 {
		return ts
	}
	out := make([]checker.Type, len(ts))
	for i, t := range ts {
		out[i] = checker.Substitute(t, b.typeSub)
	}
	return out
}

func (b *builder) withUnitContext(u *ast.Unit, fn func()) {
	prevPkg := b.curUnitPkgID
	prevUnit := b.curUnit
	prevTestTop := b.inTestTop
	if u != nil {
		b.curUnitPkgID = u.PackageID
		b.curUnit = u
	}
	b.inTestTop = false
	fn()
	b.curUnitPkgID = prevPkg
	b.curUnit = prevUnit
	b.inTestTop = prevTestTop
}

func (b *builder) withTypeSub(params []string, resolvedArgs []checker.Type, fn func()) {
	prev := b.typeSub
	if len(params) == 0 || len(resolvedArgs) != len(params) {
		b.typeSub = nil
	} else {
		next := make(map[string]checker.Type, len(params))
		for i, p := range params {
			next[p] = resolvedArgs[i]
		}
		b.typeSub = next
	}
	fn()
	b.typeSub = prev
}

func (b *builder) nextLocal(name string) string {
	b.localSeq++
	return MangleLocal(name, b.localSeq)
}

func (b *builder) enqueueUnit(uid ast.UnitID) {
	if uid.IsZero() || b.unitQueued[uid] {
		return
	}
	b.unitQueued[uid] = true
	b.unitQueue = append(b.unitQueue, uid)
}

func perfCanonicalUnitLabel(uid ast.UnitID) string {
	if uid.PackageID == loader.PkgStdlib {
		return ""
	}
	if uid.PackageID == "" || uid.PackageID == loader.PkgMain {
		return uid.FullName
	}
	if dep := loader.DepNameOf(uid.PackageID); dep != "" {
		return dep + "::" + uid.FullName
	}
	return uid.PackageID + "::" + uid.FullName
}

func (b *builder) processUnit(uid ast.UnitID) {
	u, ok := b.prog.ByID[uid]
	if !ok {
		return
	}
	perfLabel := perfCanonicalUnitLabel(uid)
	prevPkg := b.curUnitPkgID
	prevUnit := b.curUnit
	b.curUnitPkgID = uid.PackageID
	b.curUnit = u
	defer func() {
		b.curUnitPkgID = prevPkg
		b.curUnit = prevUnit
	}()

	switch u.Kind {
	case ast.UnitBridge:
		if _, isStd := stdlibBridgeGoName(uid); isStd {
			return
		}
		b.processExtBridge(uid, u)
		return
	case ast.UnitData:
		dt := b.checked.DataTypes[uid]
		tp := make([]string, len(u.TypeParams))
		for i, p := range u.TypeParams {
			tp[i] = MangleTypeParam(p)
		}
		expr := b.lowerExpr(u.DataExpr, nil, dt, nil)
		b.units = append(b.units, UnitDecl{
			Kind:       "data",
			GoName:     MangleUnit(uid),
			PerfLabel:  perfLabel,
			PerfIdx:    -1,
			TypeParams: tp,
			RetType:    b.lowerType(dt),
			DataExpr:   &expr,
		})
	case ast.UnitTest:
		scope := newLocalScope(nil)
		prevTestTop := b.inTestTop
		b.inTestTop = true
		blk := b.lowerBlock(u.Body, scope, checker.TypeUnit, nil)
		b.inTestTop = prevTestTop
		b.units = append(b.units, UnitDecl{
			Kind:      "test",
			GoName:    MangleUnit(uid),
			PerfLabel: perfLabel,
			PerfIdx:   -1,
			RetType:   TypeRef{Kind: "Unit"},
			Body:      &blk,
		})
	case ast.UnitPack, ast.UnitApp:
		sig := b.checked.UnitSigs[uid]
		if sig == nil {
			return
		}
		tp := make([]string, len(sig.TypeParams))
		for i, p := range sig.TypeParams {
			tp[i] = MangleTypeParam(p)
		}
		scope := newLocalScope(nil)
		params := make([]ParamDecl, len(u.Params))
		for i, p := range u.Params {
			pTy := sig.Params[i].Type
			goName := b.nextLocal(p.Name)
			scope.define(p.Name, localBinding{goName: goName, isMutPtr: p.Mut, ty: pTy})
			params[i] = ParamDecl{
				Name:       p.Name,
				GoName:     goName,
				IsMut:      p.Mut,
				Ty:         b.lowerType(pTy),
				HasDefault: p.Default != nil,
			}
		}
		blk := b.lowerBlock(u.Body, scope, sig.Return, sig.Return)
		kind := "pack"
		if u.Kind == ast.UnitApp {
			kind = "app"
		}
		b.units = append(b.units, UnitDecl{
			Kind:       kind,
			GoName:     MangleUnit(uid),
			PerfLabel:  perfLabel,
			PerfIdx:    -1,
			TypeParams: tp,
			Params:     params,
			RetType:    b.lowerType(sig.Return),
			Body:       &blk,
		})
	}
}

func (b *builder) buildAppParams(u *ast.Unit, sig *checker.FnType) []ParamDecl {
	out := make([]ParamDecl, len(u.Params))
	for i, p := range u.Params {
		pTy := sig.Params[i].Type
		pd := ParamDecl{
			Name:       p.Name,
			GoName:     MangleLocal("arg_"+p.Name, i+1),
			IsMut:      p.Mut,
			Ty:         b.lowerType(pTy),
			HasDefault: p.Default != nil,
		}
		if p.Default != nil {
			var de Expr
			b.withUnitContext(u, func() {
				de = b.lowerExpr(p.Default, nil, pTy, nil)
			})
			pd.DefaultExpr = &de
		}
		switch t := pTy.(type) {
		case *checker.PrimType:
			switch t.Kind {
			case checker.PrimInt:
				pd.CLIKind = "int"
			case checker.PrimFloat:
				pd.CLIKind = "float"
			case checker.PrimBool:
				pd.CLIKind = "bool"
			case checker.PrimStr:
				pd.CLIKind = "str"
			}
		case *checker.EnumType:
			pd.CLIKind = "enum"
			pd.CLIEnumGo = t.FullName
			for _, v := range t.Variants {
				if v.Kind == ast.VariantUnit {
					vGo := MangleEnumVariant(t.UnitID(), v.Name)
					pd.CLIVariants = append(pd.CLIVariants, CLIVariant{Name: v.Name, GoName: vGo})
				}
			}
		}
		out[i] = pd
	}
	return out
}
