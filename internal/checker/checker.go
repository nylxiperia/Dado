package checker

import (
	"dado/internal/ast"
	"dado/internal/loader"
	"dado/internal/token"
	"fmt"
	"math"
	"sort"
	"strings"
)

type Binding struct {
	Name              string
	Type              Type
	Mut               bool
	IsAuto            bool
	CapturedOutsideFn bool
}

type Scope struct {
	Parent    *Scope
	Vars      map[string]*Binding
	Order     []string
	IsFnBound bool // 标记匿名函数边界，用于拦截捕获外层 mut 变量
}

func NewScope(parent *Scope, isFnBound bool) *Scope {
	return &Scope{
		Parent:    parent,
		Vars:      make(map[string]*Binding),
		IsFnBound: isFnBound,
	}
}

func (s *Scope) Define(b *Binding) {
	if _, exists := s.Vars[b.Name]; !exists {
		s.Order = append(s.Order, b.Name)
	}
	s.Vars[b.Name] = b
}

// Lookup 查找绑定；若跨越了匿名函数边界找到外层 mut 变量，返回带 CapturedOutsideFn=true 的副本
func (s *Scope) Lookup(name string) (*Binding, bool) {
	crossedFn := false
	for cur := s; cur != nil; cur = cur.Parent {
		if b, ok := cur.Vars[name]; ok {
			if crossedFn && b.Mut {
				cp := *b
				cp.CapturedOutsideFn = true
				return &cp, true
			}
			return b, true
		}
		if cur.IsFnBound {
			crossedFn = true
		}
	}
	return nil, false
}

// LookupAuto 在当前词法作用域链按确定性顺序查找未被内层遮蔽、且类型为 needTy 的 = auto 参数
func (s *Scope) LookupAuto(needTy Type) (*Binding, bool) {
	shadowed := make(map[string]bool)
	crossedFn := false
	for cur := s; cur != nil; cur = cur.Parent {
		for i := len(cur.Order) - 1; i >= 0; i-- {
			name := cur.Order[i]
			if shadowed[name] {
				continue
			}
			shadowed[name] = true
			b := cur.Vars[name]
			if b != nil && b.IsAuto && !(crossedFn && b.Mut) && TypesEqual(b.Type, needTy) {
				return b, true
			}
		}
		if cur.IsFnBound {
			crossedFn = true
		}
	}
	return nil, false
}

type Diagnostic struct {
	Span    token.Span
	Code    string
	Message string
}

func (d Diagnostic) String() string {
	return fmt.Sprintf("%s: [%s] %s", d.Span.String(), d.Code, d.Message)
}

// AdaptedFnInfo 记录带尾部默认/= auto 参数的 pack/bridge 适配为少参 fn 名片的编译期方案（规范 3.3）
type AdaptedFnInfo struct {
	TargetID      ast.UnitID
	UnitName      string
	TypeArgs      []Type
	KeptParams    []string
	OmittedParams []string
	ResolvedAutos map[string]*ResolvedAutoArg
}

// MemberRole 表示 Type.field / Enum.Variant 的精确语义使用角色（次中层规范 4.2）
type MemberRole string

const (
	MemberRead      MemberRole = "读取"
	MemberWrite     MemberRole = "修改"
	MemberConstruct MemberRole = "构造"
	MemberMatch     MemberRole = "匹配"
)

// MemberKey 以规范 TypeID（剥离泛型类型实参）与成员名作为唯一主键
type MemberKey struct {
	TypeID ast.UnitID
	Member string
}

// MemberRef 记录单条类型字段或枚举变体的引用位置与角色
type MemberRef struct {
	CallerID   ast.UnitID
	CallerName string
	CallerKind ast.UnitKind
	File       string
	Line       int
	Role       MemberRole
}

type Result struct {
	Types               map[ast.UnitID]Type     // type UnitID -> resolved Type (template)
	UnitSigs            map[ast.UnitID]*FnType  // pack/bridge/app UnitID -> FnType
	DataTypes           map[ast.UnitID]Type     // data UnitID -> Type (template)
	DataTypeParams      map[ast.UnitID][]string // data UnitID -> TypeParams
	TypeDefaults        map[string]TypeDefaults // typeKey -> contract UnitID -> impl UnitID
	AutoArgs            map[ast.Expr]map[string]*ResolvedAutoArg
	AdaptedFns          map[ast.Expr]*AdaptedFnInfo       // FieldExpr/GenericInstExpr -> 尾部默认/= auto 适配方案
	UnitAutoRefs        map[ast.UnitID][]*ResolvedAutoArg // unit UnitID -> resolved auto adapters (供纯度穿透与 callers)
	ExprTypes           map[ast.Expr]Type                 // 表达式类型表
	LetTypes            map[*ast.LetStmt]Type             // let 绑定声明/推导类型表（支持 Never 赋值等场景）
	ExprUnits           map[ast.Expr]ast.UnitID           // 表达式解析出的规范 UnitID（供运行时零歧义查找）
	CallTypeArgs        map[ast.Expr][]Type               // 泛型调用解析出的类型实参（供 IR 生成）
	InstTypeArgs        map[ast.Expr][]Type               // 泛型值/data/显式实例化解析出的类型实参（供 IR 生成）
	Rank3Insts          map[string][][]Type               // 第 3 阶 fn[T] 闭世界具体调用类型实参集合
	PatUnits            map[ast.Pattern]ast.UnitID        // 模式中具名记录类型解析出的规范 UnitID
	PureCheckTargets    map[ast.Expr]ast.UnitID           // assert.is_pure(area.name) 目标单元 UnitID
	Bridges             map[ast.UnitID]string             // 目标宿主下的外部 bridge UnitID -> 宿主符号名
	ResolvedMainSymbols map[string]string                 // 主项目直接依赖解析出的符号绑定（供 dado.lock.dado 锁定）
	Manifest            *ManifestInfo                     // 项目根目录 dado.dado 清单（若有）
	Purity              map[ast.UnitID]*PurityInfo
	Callers             map[ast.UnitID][]CallerRef
	MemberRefs          map[MemberKey][]MemberRef // Type.field / Enum.Variant 精准成员引用侧表
	Diagnostics         []Diagnostic
}

type pendingTypeInst struct {
	shell  Type
	typeID ast.UnitID
	args   []Type
	span   token.Span
}

type deferredGenericInst struct {
	callerFn *FnType
	calleeFn *FnType
	mapping  map[string]Type
	span     token.Span
}

type deferredRank3Check struct {
	expected *FnType
	actual   *FnType
	span     token.Span
	msg      string
}

type deferredDataFn struct {
	unit       *ast.Unit
	lit        *ast.FnLit
	ft         *FnType
	typeParams map[string]bool
}

type deferredDataAdapt struct {
	unit       *ast.Unit
	info       *AdaptedFnInfo
	autoParams []ParamType
	span       token.Span
}

func findAutoArgPackCall(a *ResolvedAutoArg) (string, bool) {
	if a == nil {
		return "", false
	}
	if a.Kind == AutoArgPackCall {
		return a.Name, true
	}
	for _, sub := range a.SubArgs {
		if name, ok := findAutoArgPackCall(sub); ok {
			return name, true
		}
	}
	return "", false
}

type Checker struct {
	prog       *loader.Program
	res        *Result
	coreFail   *RecordType
	curU       *ast.Unit
	curRet     Type
	fnSigStack []*FnType       // 当前作用域链上的泛型函数签名栈，用于收集 EqParams/KeyParams/ErrParams
	typeParams map[string]bool // 当前作用域内的泛型类型参数集合
	inTest     bool
	inLoop     bool
	inData     bool
	inDefault  bool
	deferCheck bool // Pass 1d / Pass 2a 期间延迟校验跨泛型约束，待全项目收敛后统一验证

	typeUnits        map[ast.UnitID]*ast.Unit
	typeVisiting     map[ast.UnitID]bool
	typeResolved     map[ast.UnitID]bool
	pendingTypeInsts []pendingTypeInst

	dataUnits          map[ast.UnitID]*ast.Unit
	dataVisiting       map[ast.UnitID]bool
	dataDone           map[ast.UnitID]bool
	deferredDataFns    []deferredDataFn
	deferredDataAdapts []deferredDataAdapt

	deferredInsts     []deferredGenericInst
	deferredRank3     []deferredRank3Check
	memberRefSeen     map[MemberKey]map[string]bool
	mutLeafFieldExprs map[*ast.FieldExpr]bool
}

func (c *Checker) recordMemberRef(typeID ast.UnitID, member string, line int, role MemberRole) {
	if typeID.IsZero() || member == "" || c.curU == nil {
		return
	}
	key := MemberKey{TypeID: typeID, Member: member}
	fromID := c.curU.ID()
	dedupKey := fmt.Sprintf("%s:%d:%s", fromID.String(), line, string(role))
	if c.memberRefSeen[key] == nil {
		c.memberRefSeen[key] = make(map[string]bool)
	}
	if c.memberRefSeen[key][dedupKey] {
		return
	}
	c.memberRefSeen[key][dedupKey] = true
	c.res.MemberRefs[key] = append(c.res.MemberRefs[key], MemberRef{
		CallerID:   fromID,
		CallerName: c.curU.FullName(),
		CallerKind: c.curU.Kind,
		File:       c.curU.File,
		Line:       line,
		Role:       role,
	})
}

func (c *Checker) checkMutArgExpr(scope *Scope, arg *ast.CallArg, expected Type) Type {
	if arg.Mut {
		if fe, ok := arg.Value.(*ast.FieldExpr); ok {
			c.mutLeafFieldExprs[fe] = true
			defer delete(c.mutLeafFieldExprs, fe)
		}
	}
	return c.checkExpr(scope, arg.Value, expected)
}

func (c *Checker) curFnSig() *FnType {
	if len(c.fnSigStack) == 0 {
		return nil
	}
	return c.fnSigStack[len(c.fnSigStack)-1]
}

func (c *Checker) pushFnSig(fn *FnType) {
	c.fnSigStack = append(c.fnSigStack, fn)
}

func (c *Checker) popFnSig() {
	if len(c.fnSigStack) > 0 {
		c.fnSigStack = c.fnSigStack[:len(c.fnSigStack)-1]
	}
}

func (c *Checker) recordParamConstraint(tpName string, kind string) {
	for i := len(c.fnSigStack) - 1; i >= 0; i-- {
		fn := c.fnSigStack[i]
		if fn == nil {
			continue
		}
		for _, p := range fn.TypeParams {
			if p == tpName {
				switch kind {
				case "eq":
					if fn.EqParams == nil {
						fn.EqParams = make(map[string]bool)
					}
					fn.EqParams[tpName] = true
				case "key":
					if fn.KeyParams == nil {
						fn.KeyParams = make(map[string]bool)
					}
					fn.KeyParams[tpName] = true
				case "err":
					if fn.ErrParams == nil {
						fn.ErrParams = make(map[string]bool)
					}
					fn.ErrParams[tpName] = true
				}
				return
			}
		}
	}
}

func (c *Checker) curPkgID() string {
	if c.curU != nil && c.curU.PackageID != "" {
		return c.curU.PackageID
	}
	return loader.PkgMain
}

func (c *Checker) resolveUnitInPkgDetailed(pkgID, fullName string, sp token.Span) (*ast.Unit, bool, bool) {
	out := c.prog.ResolveInPkg(pkgID, fullName)
	switch out.Kind {
	case loader.ResolveAmbiguous:
		c.errorf(sp, "AMBIGUOUS_SYMBOL", "符号 %s 在多个直接依赖中存在冲突（候选依赖: %s）；请在 dado.dado 的 aliases 中显式指定映射（例如 %q: \"%s::%s\"）",
			fullName, strings.Join(out.Candidates, ", "), fullName, out.Candidates[0], fullName)
		return nil, false, true
	case loader.ResolveInternalForbidden:
		depHint := out.DepName
		if len(out.Candidates) > 1 {
			depHint = strings.Join(out.Candidates, ", ")
		}
		c.errorf(sp, "INTERNAL_UNIT_FORBIDDEN", "禁止跨包访问外部依赖 (%s) 的私有内部单元 %s（src/internal/ 仅限所属包内部可见）", depHint, fullName)
		return nil, false, true
	case loader.ResolveNotFound:
		return nil, false, false
	default:
		if pkgID == loader.PkgMain && (out.Kind == loader.ResolveDirectDep || out.Kind == loader.ResolveLockedDep) && out.DepName != "" {
			c.res.ResolvedMainSymbols[fullName] = out.DepName + "::" + out.Unit.FullName()
		}
		return out.Unit, true, false
	}
}

func (c *Checker) resolveUnitInPkg(pkgID, fullName string, sp token.Span) (*ast.Unit, bool) {
	u, ok, _ := c.resolveUnitInPkgDetailed(pkgID, fullName, sp)
	return u, ok
}

func (c *Checker) resolveUnitDetailed(fullName string, sp token.Span) (*ast.Unit, bool, bool) {
	return c.resolveUnitInPkgDetailed(c.curPkgID(), fullName, sp)
}

func (c *Checker) resolveUnit(fullName string, sp token.Span) (*ast.Unit, bool) {
	u, ok, _ := c.resolveUnitInPkgDetailed(c.curPkgID(), fullName, sp)
	return u, ok
}

func Check(prog *loader.Program) *Result {
	return CheckWithTarget(prog, "go")
}

func CheckWithTarget(prog *loader.Program, target string) *Result {
	c := &Checker{
		prog: prog,
		res: &Result{
			Types:               make(map[ast.UnitID]Type),
			UnitSigs:            make(map[ast.UnitID]*FnType),
			DataTypes:           make(map[ast.UnitID]Type),
			DataTypeParams:      make(map[ast.UnitID][]string),
			TypeDefaults:        make(map[string]TypeDefaults),
			AutoArgs:            make(map[ast.Expr]map[string]*ResolvedAutoArg),
			AdaptedFns:          make(map[ast.Expr]*AdaptedFnInfo),
			UnitAutoRefs:        make(map[ast.UnitID][]*ResolvedAutoArg),
			ExprTypes:           make(map[ast.Expr]Type),
			LetTypes:            make(map[*ast.LetStmt]Type),
			ExprUnits:           make(map[ast.Expr]ast.UnitID),
			CallTypeArgs:        make(map[ast.Expr][]Type),
			InstTypeArgs:        make(map[ast.Expr][]Type),
			Rank3Insts:          make(map[string][][]Type),
			PatUnits:            make(map[ast.Pattern]ast.UnitID),
			PureCheckTargets:    make(map[ast.Expr]ast.UnitID),
			Bridges:             make(map[ast.UnitID]string),
			ResolvedMainSymbols: make(map[string]string),
			Purity:              make(map[ast.UnitID]*PurityInfo),
			Callers:             make(map[ast.UnitID][]CallerRef),
			MemberRefs:          make(map[MemberKey][]MemberRef),
		},
		typeUnits:         make(map[ast.UnitID]*ast.Unit),
		typeVisiting:      make(map[ast.UnitID]bool),
		typeResolved:      make(map[ast.UnitID]bool),
		dataUnits:         make(map[ast.UnitID]*ast.Unit),
		dataVisiting:      make(map[ast.UnitID]bool),
		dataDone:          make(map[ast.UnitID]bool),
		memberRefSeen:     make(map[MemberKey]map[string]bool),
		mutLeafFieldExprs: make(map[*ast.FieldExpr]bool),
	}

	// Pass 1a: 预注册所有 type 壳与 data 索引（规范主键 UnitID = (PackageID, FullName)）
	for _, u := range prog.Units {
		uid := u.ID()
		switch u.Kind {
		case ast.UnitType:
			c.typeUnits[uid] = u
			switch td := u.TypeDef.(type) {
			case *ast.RecordTypeDef:
				isHandle := (u.PackageID == loader.PkgStdlib && (u.FullName() == "task.Group" || u.FullName() == "task.Job" || u.FullName() == "sync.Box" || u.FullName() == "sync.Chan" || u.FullName() == "sync.Case" || u.FullName() == "fs.File")) ||
					(u.Sealed && (len(td.Fields) == 0 || (len(td.Fields) == 1 && td.Fields[0].Name == "_handle")))
				c.res.Types[uid] = &RecordType{
					FullName:   u.FullName(),
					Area:       u.Area,
					PackageID:  u.PackageID,
					Sealed:     u.Sealed,
					IsHandle:   isHandle,
					TypeParams: u.TypeParams,
				}
			case *ast.EnumTypeDef:
				c.res.Types[uid] = &EnumType{
					FullName:   u.FullName(),
					Area:       u.Area,
					PackageID:  u.PackageID,
					TypeParams: u.TypeParams,
				}
			}
		case ast.UnitData:
			c.dataUnits[uid] = u
			if len(u.TypeParams) > 0 {
				c.res.DataTypeParams[uid] = u.TypeParams
			}
		}
	}

	// 先解析标准库 core.Fail，使后续所有 T! 简写均可引用它
	coreFailID := stdlibID("core.Fail")
	if _, ok := c.typeUnits[coreFailID]; ok {
		c.ensureTypeResolved(coreFailID, token.Span{})
		if rec, ok := c.res.Types[coreFailID].(*RecordType); ok {
			c.coreFail = rec
		}
	}

	// Pass 1b: 按需解析全部 type 字段、带数据 enum 变体与别名（无文件顺序依赖）
	for _, u := range prog.Units {
		if u.Kind == ast.UnitType {
			c.ensureTypeResolved(u.ID(), u.Span)
		}
	}
	// Pass 1b-backfill: 回填递归/互递归泛型 type 实例化壳的完整字段与变体，并补检实例化后的类型约束
	c.backfillPendingTypeInsts()

	// Pass 1b+: 最小不动点检测原生递归类型是否有有限终止出口（规范 2.1）与非均匀多态膨胀环检测
	c.checkInhabitedTypes()
	c.checkPolymorphicTypeCycles()

	// Pass 1c: 注册全部 pack / bridge / app 签名（含泛型 [T]）
	for _, u := range prog.Units {
		if u.Kind != ast.UnitPack && u.Kind != ast.UnitBridge && u.Kind != ast.UnitApp {
			continue
		}
		if u.Kind == ast.UnitApp {
			for _, p := range u.Params {
				if p.IsAuto {
					c.errorf(p.Span, "APP_AUTO_FORBIDDEN", "app 入口 %s 的参数 %q 来自命令行，不支持声明 = auto 自动转接头", u.FullName(), p.Name)
				}
			}
		}
		for _, p := range u.Params {
			if p.IsAuto && p.Mut {
				c.errorf(p.Span, "AUTO_MUT_FORBIDDEN", "参数 %q 声明为 = auto 自动转接头时不能同时标记 mut", p.Name)
			}
		}
		c.curU = u
		c.typeParams = makeTypeParamSet(u.TypeParams)
		sig := c.buildFnType(u.TypeParams, u.Params, u.ReturnType)
		c.res.UnitSigs[u.ID()] = sig
		c.typeParams = nil
	}

	// Pass 1d: 预注册内置默认转接头并按需检查全部 data 静数据包（其中纯 fn(...) 体延后至 defaults 就绪后校验）
	c.initBuiltinDefaults()
	c.deferCheck = true
	for _, u := range prog.Units {
		if u.Kind == ast.UnitData {
			c.ensureDataChecked(u.ID(), u.Span)
		}
	}

	// Pass 1e: 校验所有 type 底部的 defaults { ... } 登记（单一真相源）
	c.validateTypeDefaults()

	// Pass 1e+: 校验公开单元签名（含类型别名、data 与 defaults 契约/子依赖）严禁泄漏 src/internal/ 私有类型（底层规范 2.3）
	c.checkInternalTypeLeaks()

	// Pass 1f: 统一校验 data 内延迟的顶层 AdaptedFn (= auto 解析) 与纯 fn(...) 函数体（此时所有 builtin 与用户 type defaults 已 100% 就绪）
	for _, da := range c.deferredDataAdapts {
		c.curU = da.unit
		c.inData = true
		c.inTest = false
		c.inLoop = false
		for _, p := range da.autoParams {
			resolved := c.resolveAutoParam(nil, p.Name, p.Type, da.span)
			if resolved != nil {
				if packName, hasCall := findAutoArgPackCall(resolved); hasCall {
					c.errorf(da.span, "DATA_CALL_FORBIDDEN", "data 静数据包禁止在适配点触发条件组合转接头包 %s 调用", packName)
					continue
				}
				if da.info.ResolvedAutos == nil {
					da.info.ResolvedAutos = make(map[string]*ResolvedAutoArg)
				}
				da.info.ResolvedAutos[p.Name] = resolved
			}
		}
	}
	c.deferredDataAdapts = nil
	c.inData = false
	for _, df := range c.deferredDataFns {
		c.curU = df.unit
		c.inData = false
		c.inTest = false
		c.inLoop = false
		c.typeParams = df.typeParams
		fnScope := NewScope(nil, true)
		for i, p := range df.lit.Params {
			fnScope.Define(&Binding{Name: p.Name, Type: df.ft.Params[i].Type, Mut: p.Mut})
		}
		c.curRet = df.ft.Return
		bodyTy := c.checkBlock(fnScope, df.lit.Body, df.ft.Return)
		if !blockAlwaysReturns(df.lit.Body) {
			c.checkAssignableWithRank3(df.ft.Return, bodyTy, exprSpan(df.lit.Body, df.lit.Span), fmt.Sprintf("匿名函数返回类型期望 %s，实际得到 %s", df.ft.Return, bodyTy))
		}
		c.curRet = nil
		c.typeParams = nil
	}
	c.deferredDataFns = nil

	// Pass 2a: 先检查全部泛型 pack / bridge（收集全项目 EqParams / KeyParams / ErrParams 约束，消除文件字母序依赖）
	var genericUnits, nonGenericUnits []*ast.Unit
	appendOrdered := func(filter func(*ast.Unit) bool) []*ast.Unit {
		var list []*ast.Unit
		for _, u := range prog.Units {
			if u.PackageID == loader.PkgStdlib && filter(u) {
				list = append(list, u)
			}
		}
		for _, u := range prog.Units {
			if u.PackageID != loader.PkgStdlib && filter(u) {
				list = append(list, u)
			}
		}
		return list
	}
	genericUnits = appendOrdered(func(u *ast.Unit) bool {
		return (u.Kind == ast.UnitPack || u.Kind == ast.UnitBridge) && len(u.TypeParams) > 0
	})
	nonGenericUnits = appendOrdered(func(u *ast.Unit) bool {
		return !((u.Kind == ast.UnitPack || u.Kind == ast.UnitBridge) && len(u.TypeParams) > 0) &&
			(u.Kind == ast.UnitPack || u.Kind == ast.UnitBridge || u.Kind == ast.UnitApp || u.Kind == ast.UnitTest)
	})

	checkUnitBody := func(u *ast.Unit) {
		c.curU = u
		c.inData = false
		c.typeParams = makeTypeParamSet(u.TypeParams)
		switch u.Kind {
		case ast.UnitPack, ast.UnitApp:
			c.inTest = false
			sig := c.res.UnitSigs[u.ID()]
			c.curRet = sig.Return
			c.pushFnSig(sig)
			scope := NewScope(nil, false)
			for i, p := range u.Params {
				pTy := sig.Params[i].Type
				if p.Default != nil {
					prevRet, prevTest, prevDef := c.curRet, c.inTest, c.inDefault
					c.curRet = nil
					c.inTest = false
					c.inDefault = true
					defTy := c.checkExpr(NewScope(nil, false), p.Default, pTy)
					c.curRet, c.inTest, c.inDefault = prevRet, prevTest, prevDef
					c.checkAssignableWithRank3(pTy, defTy, exprSpan(p.Default, p.Span), fmt.Sprintf("参数 %q 默认值类型 %s 与参数类型 %s 不兼容", p.Name, defTy, pTy))
				}
				scope.Define(&Binding{Name: p.Name, Type: pTy, Mut: p.Mut, IsAuto: p.IsAuto})
			}
			bodyTy := c.checkBlock(scope, u.Body, sig.Return)
			if !blockAlwaysReturns(u.Body) {
				c.checkAssignableWithRank3(sig.Return, bodyTy, exprSpan(u.Body, u.Span), fmt.Sprintf("%s %s 返回类型期望 %s，实际得到 %s", u.Kind, u.FullName(), sig.Return, bodyTy))
			}
			c.popFnSig()
		case ast.UnitBridge:
			sig := c.res.UnitSigs[u.ID()]
			c.pushFnSig(sig)
			for i, p := range u.Params {
				if p.Default != nil {
					pTy := sig.Params[i].Type
					prevRet, prevTest, prevDef := c.curRet, c.inTest, c.inDefault
					c.curRet = nil
					c.inTest = false
					c.inDefault = true
					defTy := c.checkExpr(NewScope(nil, false), p.Default, pTy)
					c.curRet, c.inTest, c.inDefault = prevRet, prevTest, prevDef
					c.checkAssignableWithRank3(pTy, defTy, exprSpan(p.Default, p.Span), fmt.Sprintf("参数 %q 默认值类型 %s 与参数类型 %s 不兼容", p.Name, defTy, pTy))
				}
			}
			c.popFnSig()
		case ast.UnitTest:
			c.inTest = true
			c.curRet = nil
			scope := NewScope(nil, false)
			c.checkBlock(scope, u.Body, TypeUnit)
		}
		c.typeParams = nil
	}

	for _, u := range genericUnits {
		checkUnitBody(u)
	}

	// Pass 2a-converge: 不动点收敛全项目泛型间传递约束，并统一验证 Pass 1d / 2a 延迟的泛型实例化与第 3 阶赋值
	c.convergeAndVerifyDeferred()
	c.deferCheck = false

	// Pass 2b: 检查全部非泛型 pack / bridge / app / test（此时全项目泛型约束已 100% 收敛）
	for _, u := range nonGenericUnits {
		checkUnitBody(u)
	}

	// Pass 2c: 校验项目根目录 dado.dado 清单与外部 bridge 显式多宿主接线完整度
	c.checkManifestAndBridges(target)

	// Pass 3: 纯度 / bridge 穿透推导与 callers 索引
	analyzeProject(prog, c.res)
	for k := range c.res.MemberRefs {
		refs := c.res.MemberRefs[k]
		sort.Slice(refs, func(i, j int) bool {
			if refs[i].File != refs[j].File {
				return refs[i].File < refs[j].File
			}
			if refs[i].Line != refs[j].Line {
				return refs[i].Line < refs[j].Line
			}
			if refs[i].Role != refs[j].Role {
				return refs[i].Role < refs[j].Role
			}
			return refs[i].CallerName < refs[j].CallerName
		})
	}

	// Pass 4: 校验第 2 层可插拔纯 Dado 质检包签名与纯计算守卫（[LINTER_IMPURE]）
	c.checkLinters()

	return c.res
}

func makeTypeParamSet(params []string) map[string]bool {
	if len(params) == 0 {
		return nil
	}
	m := make(map[string]bool, len(params))
	for _, p := range params {
		m[p] = true
	}
	return m
}

func (c *Checker) ensureTypeResolved(uid ast.UnitID, refSpan token.Span) Type {
	if c.typeResolved[uid] {
		return c.res.Types[uid]
	}
	u, ok := c.typeUnits[uid]
	if !ok {
		return c.res.Types[uid]
	}
	fullName := u.FullName()
	if c.typeVisiting[uid] {
		if _, isAlias := u.TypeDef.(*ast.AliasTypeDef); isAlias {
			c.errorf(refSpan, "TYPE_CYCLE", "类型别名 %s 存在循环定义", fullName)
			return TypeInvalid
		}
		return c.res.Types[uid]
	}

	c.typeVisiting[uid] = true
	prevU, prevTP := c.curU, c.typeParams
	c.curU = u
	c.typeParams = makeTypeParamSet(u.TypeParams)

	switch td := u.TypeDef.(type) {
	case *ast.RecordTypeDef:
		rec := c.res.Types[uid].(*RecordType)
		seen := make(map[string]bool)
		for _, f := range td.Fields {
			if seen[f.Name] {
				c.errorf(f.Span, "DUPLICATE_FIELD", "类型 %s 中存在重复字段 %q", fullName, f.Name)
				continue
			}
			seen[f.Name] = true
			rec.Fields = append(rec.Fields, FieldType{
				Name: f.Name,
				Type: c.resolveTypeExpr(f.Type),
			})
		}
	case *ast.EnumTypeDef:
		if u.Sealed {
			c.errorf(u.Span, "SEALED_NON_RECORD", "sealed 仅用于封存记录类型（record）内部字段，enum 无需 sealed")
		}
		en := c.res.Types[uid].(*EnumType)
		seen := make(map[string]bool)
		for _, v := range td.Variants {
			if seen[v.Name] {
				c.errorf(v.Span, "DUPLICATE_VARIANT", "枚举 %s 中存在重复变体 %q", fullName, v.Name)
				continue
			}
			seen[v.Name] = true
			ev := EnumVariantType{Name: v.Name, Kind: v.Kind}
			switch v.Kind {
			case ast.VariantTuple:
				ev.TupleType = c.resolveTypeExpr(v.TupleType)
			case ast.VariantRecord:
				fSeen := make(map[string]bool)
				for _, f := range v.Fields {
					if fSeen[f.Name] {
						c.errorf(f.Span, "DUPLICATE_FIELD", "枚举变体 %s.%s 存在重复字段 %q", fullName, v.Name, f.Name)
						continue
					}
					fSeen[f.Name] = true
					ev.Fields = append(ev.Fields, FieldType{Name: f.Name, Type: c.resolveTypeExpr(f.Type)})
				}
			}
			en.Variants = append(en.Variants, ev)
		}
	case *ast.AliasTypeDef:
		if u.Sealed {
			c.errorf(u.Span, "SEALED_NON_RECORD", "sealed 仅用于封存记录类型（record）内部字段")
		}
		c.res.Types[uid] = c.resolveTypeExpr(td.Target)
	}

	c.curU, c.typeParams = prevU, prevTP
	delete(c.typeVisiting, uid)
	c.typeResolved[uid] = true
	return c.res.Types[uid]
}

func typeInstKey(uid ast.UnitID, args []Type) string {
	base := uid.String()
	if len(args) == 0 {
		return base
	}
	parts := make([]string, len(args))
	for i, a := range args {
		parts[i] = CanonicalTypeKey(a)
	}
	return fmt.Sprintf("%s[%s]", base, strings.Join(parts, ","))
}

// backfillPendingTypeInsts 在 Pass 1b 所有 type 模板填充完毕后，回填递归/互递归泛型实例壳的完整字段与变体
func (c *Checker) backfillPendingTypeInsts() {
	if len(c.pendingTypeInsts) == 0 {
		return
	}
	memo := make(map[string]Type, len(c.pendingTypeInsts))
	for _, p := range c.pendingTypeInsts {
		memo[typeInstKey(p.typeID, p.args)] = p.shell
	}
	for _, p := range c.pendingTypeInsts {
		u := c.typeUnits[p.typeID]
		if u == nil {
			continue
		}
		mapping := make(map[string]Type, len(u.TypeParams))
		for i, name := range u.TypeParams {
			if i < len(p.args) {
				mapping[name] = p.args[i]
			}
		}
		switch sh := p.shell.(type) {
		case *RecordType:
			tmpl, ok := c.res.Types[p.typeID].(*RecordType)
			if !ok {
				continue
			}
			sh.Fields = make([]FieldType, len(tmpl.Fields))
			for i, f := range tmpl.Fields {
				sh.Fields[i] = FieldType{
					Name: f.Name,
					Type: c.subWithTemplates(f.Type, mapping, memo, 1),
				}
			}
		case *EnumType:
			tmpl, ok := c.res.Types[p.typeID].(*EnumType)
			if !ok {
				continue
			}
			sh.Variants = make([]EnumVariantType, len(tmpl.Variants))
			for i, v := range tmpl.Variants {
				nv := EnumVariantType{Name: v.Name, Kind: v.Kind}
				if v.Kind == ast.VariantTuple {
					nv.TupleType = c.subWithTemplates(v.TupleType, mapping, memo, 1)
				} else if v.Kind == ast.VariantRecord {
					nv.Fields = make([]FieldType, len(v.Fields))
					for j, f := range v.Fields {
						nv.Fields[j] = FieldType{
							Name: f.Name,
							Type: c.subWithTemplates(f.Type, mapping, memo, 1),
						}
					}
				}
				sh.Variants[i] = nv
			}
		}
	}
	// 补检所有在 Pass 1b 中实例化的泛型 type 的 MapKey / ErrType 安全约束
	for _, p := range c.pendingTypeInsts {
		c.validateInstantiatedType(p.shell, p.span)
	}
	c.pendingTypeInsts = nil
}

func (c *Checker) instantiateTypeFromTemplate(uid ast.UnitID, args []Type, memo map[string]Type, depth int) Type {
	key := typeInstKey(uid, args)
	if existing, ok := memo[key]; ok {
		return existing
	}
	u := c.typeUnits[uid]
	tmpl := c.res.Types[uid]
	if u == nil || tmpl == nil {
		return TypeInvalid
	}
	mapping := make(map[string]Type, len(u.TypeParams))
	for i, name := range u.TypeParams {
		if i < len(args) {
			mapping[name] = args[i]
		}
	}
	switch t := tmpl.(type) {
	case *RecordType:
		inst := &RecordType{
			FullName:  t.FullName,
			Area:      t.Area,
			PackageID: t.PackageID,
			Sealed:    t.Sealed,
			IsHandle:  t.IsHandle,
			TypeArgs:  args,
		}
		memo[key] = inst
		if depth > 16 {
			return inst
		}
		inst.Fields = make([]FieldType, len(t.Fields))
		for i, f := range t.Fields {
			inst.Fields[i] = FieldType{Name: f.Name, Type: c.subWithTemplates(f.Type, mapping, memo, depth+1)}
		}
		return inst
	case *EnumType:
		inst := &EnumType{
			FullName:  t.FullName,
			Area:      t.Area,
			PackageID: t.PackageID,
			TypeArgs:  args,
		}
		memo[key] = inst
		if depth > 16 {
			return inst
		}
		inst.Variants = make([]EnumVariantType, len(t.Variants))
		for i, v := range t.Variants {
			nv := EnumVariantType{Name: v.Name, Kind: v.Kind}
			if v.Kind == ast.VariantTuple {
				nv.TupleType = c.subWithTemplates(v.TupleType, mapping, memo, depth+1)
			} else if v.Kind == ast.VariantRecord {
				nv.Fields = make([]FieldType, len(v.Fields))
				for j, f := range v.Fields {
					nv.Fields[j] = FieldType{Name: f.Name, Type: c.subWithTemplates(f.Type, mapping, memo, depth+1)}
				}
			}
			inst.Variants[i] = nv
		}
		return inst
	default:
		return Substitute(tmpl, mapping)
	}
}

func (c *Checker) subWithTemplates(t Type, mapping map[string]Type, memo map[string]Type, depth int) Type {
	if t == nil || IsInvalid(t) || IsUnknown(t) {
		return t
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
		return &ListType{Elem: c.subWithTemplates(x.Elem, mapping, memo, depth)}
	case *MapType:
		return &MapType{
			Key: c.subWithTemplates(x.Key, mapping, memo, depth),
			Val: c.subWithTemplates(x.Val, mapping, memo, depth),
		}
	case *OptType:
		return &OptType{Inner: c.subWithTemplates(x.Inner, mapping, memo, depth)}
	case *ResType:
		return &ResType{
			Ok:  c.subWithTemplates(x.Ok, mapping, memo, depth),
			Err: c.subWithTemplates(x.Err, mapping, memo, depth),
		}
	case *RecordType:
		if x.FullName != "" {
			if len(x.TypeArgs) > 0 {
				newArgs := make([]Type, len(x.TypeArgs))
				for i, a := range x.TypeArgs {
					newArgs[i] = c.subWithTemplates(a, mapping, memo, depth)
				}
				return c.instantiateTypeFromTemplate(x.UnitID(), newArgs, memo, depth)
			}
			if len(x.TypeParams) > 0 {
				newArgs := make([]Type, len(x.TypeParams))
				for i, name := range x.TypeParams {
					if rep, ok := mapping[name]; ok {
						newArgs[i] = rep
					} else {
						newArgs[i] = &TypeParam{Name: name}
					}
				}
				return c.instantiateTypeFromTemplate(x.UnitID(), newArgs, memo, depth)
			}
			return x
		}
		cp := &RecordType{Fields: make([]FieldType, len(x.Fields))}
		for i, f := range x.Fields {
			cp.Fields[i] = FieldType{Name: f.Name, Type: c.subWithTemplates(f.Type, mapping, memo, depth)}
		}
		return cp
	case *EnumType:
		if len(x.TypeArgs) > 0 {
			newArgs := make([]Type, len(x.TypeArgs))
			for i, a := range x.TypeArgs {
				newArgs[i] = c.subWithTemplates(a, mapping, memo, depth)
			}
			return c.instantiateTypeFromTemplate(x.UnitID(), newArgs, memo, depth)
		}
		if len(x.TypeParams) > 0 {
			newArgs := make([]Type, len(x.TypeParams))
			for i, name := range x.TypeParams {
				if rep, ok := mapping[name]; ok {
					newArgs[i] = rep
				} else {
					newArgs[i] = &TypeParam{Name: name}
				}
			}
			return c.instantiateTypeFromTemplate(x.UnitID(), newArgs, memo, depth)
		}
		return x
	case *FnType:
		subMap := mapping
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
		}
		cp := &FnType{
			TypeParams: x.TypeParams,
			Params:     make([]ParamType, len(x.Params)),
			Return:     c.subWithTemplates(x.Return, subMap, memo, depth),
			EqParams:   x.EqParams,
			KeyParams:  x.KeyParams,
			ErrParams:  x.ErrParams,
		}
		for i, p := range x.Params {
			cp.Params[i] = ParamType{
				Mut:        p.Mut,
				Name:       p.Name,
				Type:       c.subWithTemplates(p.Type, subMap, memo, depth),
				HasDefault: p.HasDefault,
			}
		}
		return cp
	default:
		return t
	}
}

// validateInstantiatedType 递归检查已实例化泛型类型/数据中的 map 键与 T ! E 错误类型安全约束
func (c *Checker) validateInstantiatedType(t Type, sp token.Span) {
	c.validateInstantiatedTypeRec(t, sp, make(map[Type]bool), nil)
}

func (c *Checker) validateInstantiatedTypeRec(t Type, sp token.Span, seen map[Type]bool, bound map[string]bool) {
	if t == nil || IsInvalid(t) || IsUnknown(t) || seen[t] {
		return
	}
	seen[t] = true
	switch x := t.(type) {
	case *ListType:
		c.validateInstantiatedTypeRec(x.Elem, sp, seen, bound)
	case *MapType:
		foundTP := make(map[string]bool)
		collectTypeParamsInto(x.Key, foundTP, make(map[Type]bool))
		for name := range foundTP {
			if !bound[name] {
				c.recordParamConstraint(name, "key")
			}
		}
		if !IsMapKeyAllowed(x.Key) {
			c.errorf(sp, "INVALID_MAP_KEY", "类型 %s 不能作为 map 键（禁止 float / fn / 句柄，支持 int / bool / str / enum）", x.Key)
		}
		c.validateInstantiatedTypeRec(x.Key, sp, seen, bound)
		c.validateInstantiatedTypeRec(x.Val, sp, seen, bound)
	case *OptType:
		c.validateInstantiatedTypeRec(x.Inner, sp, seen, bound)
	case *ResType:
		if x.Err != nil {
			if tp, isTP := x.Err.(*TypeParam); isTP {
				if !bound[tp.Name] {
					c.recordParamConstraint(tp.Name, "err")
				}
			} else if !IsValidErrType(x.Err) {
				c.errorf(sp, "INVALID_ERR_TYPE", "T ! E 的错误类型 %s 不合法：禁止基本类型或匿名/函数类型，必须使用具名错误 type", x.Err)
			}
		}
		c.validateInstantiatedTypeRec(x.Ok, sp, seen, bound)
		c.validateInstantiatedTypeRec(x.Err, sp, seen, bound)
	case *RecordType:
		for _, f := range x.Fields {
			c.validateInstantiatedTypeRec(f.Type, sp, seen, bound)
		}
	case *EnumType:
		for _, v := range x.Variants {
			if v.Kind == ast.VariantTuple {
				c.validateInstantiatedTypeRec(v.TupleType, sp, seen, bound)
			}
			for _, f := range v.Fields {
				c.validateInstantiatedTypeRec(f.Type, sp, seen, bound)
			}
		}
	case *FnType:
		subBound := bound
		if len(x.TypeParams) > 0 {
			subBound = make(map[string]bool, len(bound)+len(x.TypeParams))
			for k, v := range bound {
				subBound[k] = v
			}
			for _, tp := range x.TypeParams {
				subBound[tp] = true
			}
		}
		for _, p := range x.Params {
			c.validateInstantiatedTypeRec(p.Type, sp, seen, subBound)
		}
		c.validateInstantiatedTypeRec(x.Return, sp, seen, subBound)
	}
}

// checkInhabitedTypes 最小不动点检验：拦截所有无终止出口的死递归类型（含泛型外壳如 bad.Box[bad.Loop]）
func (c *Checker) checkInhabitedTypes() {
	finite := make(map[ast.UnitID]bool)

	var isFinite func(t Type, visiting map[Type]bool) bool
	isFinite = func(t Type, visiting map[Type]bool) bool {
		if t == nil || IsInvalid(t) || IsUnknown(t) {
			return true
		}
		switch x := t.(type) {
		case *PrimType, *TypeParam, *ListType, *MapType, *OptType, *FnType:
			return true
		case *ResType:
			return isFinite(x.Ok, visiting) || isFinite(x.Err, visiting)
		case *RecordType:
			if x.FullName != "" && len(x.TypeArgs) == 0 {
				return finite[x.UnitID()]
			}
			if visiting[x] {
				return false
			}
			visiting[x] = true
			defer delete(visiting, x)
			for _, f := range x.Fields {
				if !isFinite(f.Type, visiting) {
					return false
				}
			}
			return true
		case *EnumType:
			if len(x.TypeArgs) == 0 {
				return finite[x.UnitID()]
			}
			if visiting[x] {
				return false
			}
			visiting[x] = true
			defer delete(visiting, x)
			for _, v := range x.Variants {
				switch v.Kind {
				case ast.VariantUnit:
					return true
				case ast.VariantTuple:
					if isFinite(v.TupleType, visiting) {
						return true
					}
				case ast.VariantRecord:
					vOk := true
					for _, f := range v.Fields {
						if !isFinite(f.Type, visiting) {
							vOk = false
							break
						}
					}
					if vOk {
						return true
					}
				}
			}
			return false
		default:
			return true
		}
	}

	changed := true
	for changed {
		changed = false
		for uid, u := range c.typeUnits {
			if finite[uid] {
				continue
			}
			switch t := c.res.Types[uid].(type) {
			case *RecordType:
				allOk := true
				for _, f := range t.Fields {
					if !isFinite(f.Type, make(map[Type]bool)) {
						allOk = false
						break
					}
				}
				if allOk {
					finite[uid] = true
					changed = true
				}
			case *EnumType:
				anyOk := false
				for _, v := range t.Variants {
					switch v.Kind {
					case ast.VariantUnit:
						anyOk = true
					case ast.VariantTuple:
						if isFinite(v.TupleType, make(map[Type]bool)) {
							anyOk = true
						}
					case ast.VariantRecord:
						vOk := true
						for _, f := range v.Fields {
							if !isFinite(f.Type, make(map[Type]bool)) {
								vOk = false
								break
							}
						}
						if vOk {
							anyOk = true
						}
					}
					if anyOk {
						break
					}
				}
				if anyOk {
					finite[uid] = true
					changed = true
				}
			default:
				_ = u
				finite[uid] = true
				changed = true
			}
		}
	}

	for _, u := range c.prog.Units {
		if u.Kind != ast.UnitType {
			continue
		}
		uid := u.ID()
		switch c.res.Types[uid].(type) {
		case *RecordType, *EnumType:
			if !finite[uid] {
				c.errorf(u.Span, "INFINITE_RECURSIVE_TYPE", "类型 %s 为无终止出口的死递归类型，无法构造有限值（请通过 enum 纯出口变体、T? 或 list[T] 提供终止出口）", u.FullName())
			}
		}
	}
}

func typeContainsParamName(ty Type, name string) bool {
	if ty == nil {
		return false
	}
	switch t := ty.(type) {
	case *TypeParam:
		return t.Name == name
	case *OptType:
		return typeContainsParamName(t.Inner, name)
	case *ResType:
		return typeContainsParamName(t.Ok, name) || typeContainsParamName(t.Err, name)
	case *ListType:
		return typeContainsParamName(t.Elem, name)
	case *MapType:
		return typeContainsParamName(t.Key, name) || typeContainsParamName(t.Val, name)
	case *FnType:
		for _, p := range t.Params {
			if typeContainsParamName(p.Type, name) {
				return true
			}
		}
		return typeContainsParamName(t.Return, name)
	case *RecordType:
		if t.FullName == "" {
			for _, f := range t.Fields {
				if typeContainsParamName(f.Type, name) {
					return true
				}
			}
			return false
		}
		for _, a := range t.TypeArgs {
			if typeContainsParamName(a, name) {
				return true
			}
		}
		return false
	case *EnumType:
		for _, a := range t.TypeArgs {
			if typeContainsParamName(a, name) {
				return true
			}
		}
		return false
	}
	return false
}

func typeProperlyContainsParam(ty Type, name string) bool {
	if tp, ok := ty.(*TypeParam); ok && tp.Name == name {
		return false
	}
	return typeContainsParamName(ty, name)
}

func typeArgsContainAnyParam(args []Type, params []string) bool {
	for _, a := range args {
		for _, p := range params {
			if typeContainsParamName(a, p) {
				return true
			}
		}
	}
	return false
}

// checkPolymorphicTypeCycles 拦截非均匀多态膨胀递归类型（如 type Nest[T] { deeper: Nest[T?]? }），
// 保持双端（解释器与 Go 1.25 原生泛型单态化）100% 语义等价，同时放行均匀递归 Chain[T] 与置换递归 Swap[A, B]。
func (c *Checker) checkPolymorphicTypeCycles() {
	const maxPolyExpandDepth = 20
	for _, u := range c.prog.Units {
		if u.Kind != ast.UnitType || len(u.TypeParams) == 0 {
			continue
		}
		rootUID := u.ID()
		rootParams := u.TypeParams
		tmpl := c.res.Types[rootUID]
		if tmpl == nil {
			continue
		}

		visited := make(map[string]bool)
		selfArgs := make([]Type, len(rootParams))
		for i, rp := range rootParams {
			selfArgs[i] = &TypeParam{Name: rp}
		}
		switch rt := tmpl.(type) {
		case *RecordType:
			initInst := *rt
			initInst.TypeArgs = selfArgs
			visited["R:"+rootUID.PackageID+"::"+rootUID.FullName+"|"+CanonicalTypeKey(&initInst)] = true
		case *EnumType:
			initInst := *rt
			initInst.TypeArgs = selfArgs
			visited["E:"+rootUID.PackageID+"::"+rootUID.FullName+"|"+CanonicalTypeKey(&initInst)] = true
		default:
			continue
		}

		var hasExpandingCycle func(ty Type, depth int) bool
		hasExpandingCycle = func(ty Type, depth int) bool {
			if ty == nil || IsInvalid(ty) || IsUnknown(ty) {
				return false
			}
			if depth > maxPolyExpandDepth {
				for _, rp := range rootParams {
					if typeContainsParamName(ty, rp) {
						return true
					}
				}
				return false
			}
			switch t := ty.(type) {
			case *PrimType, *TypeParam:
				return false
			case *OptType:
				return hasExpandingCycle(t.Inner, depth)
			case *ResType:
				return hasExpandingCycle(t.Ok, depth) || hasExpandingCycle(t.Err, depth)
			case *ListType:
				return hasExpandingCycle(t.Elem, depth)
			case *MapType:
				return hasExpandingCycle(t.Key, depth) || hasExpandingCycle(t.Val, depth)
			case *FnType:
				for _, p := range t.Params {
					if hasExpandingCycle(p.Type, depth) {
						return true
					}
				}
				return hasExpandingCycle(t.Return, depth)
			case *RecordType:
				for _, a := range t.TypeArgs {
					if hasExpandingCycle(a, depth) {
						return true
					}
				}
				if t.IsHandle {
					return false
				}
				if t.FullName == "" {
					for _, f := range t.Fields {
						if hasExpandingCycle(f.Type, depth) {
							return true
						}
					}
					return false
				}
				uid := t.UnitID()
				if uid == rootUID {
					for i, a := range t.TypeArgs {
						if i < len(rootParams) && typeProperlyContainsParam(a, rootParams[i]) {
							return true
						}
					}
				}
				if !typeArgsContainAnyParam(t.TypeArgs, rootParams) {
					return false
				}
				vKey := "R:" + uid.PackageID + "::" + uid.FullName + "|" + CanonicalTypeKey(t)
				if visited[vKey] {
					return false
				}
				visited[vKey] = true
				tu := c.prog.ByID[uid]
				rtTmpl, _ := c.res.Types[uid].(*RecordType)
				if tu == nil || rtTmpl == nil || len(tu.TypeParams) != len(t.TypeArgs) {
					return false
				}
				sub := make(map[string]Type, len(tu.TypeParams))
				for i, pn := range tu.TypeParams {
					sub[pn] = t.TypeArgs[i]
				}
				for _, f := range rtTmpl.Fields {
					if hasExpandingCycle(Substitute(f.Type, sub), depth+1) {
						return true
					}
				}
				return false
			case *EnumType:
				for _, a := range t.TypeArgs {
					if hasExpandingCycle(a, depth) {
						return true
					}
				}
				uid := t.UnitID()
				if uid == rootUID {
					for i, a := range t.TypeArgs {
						if i < len(rootParams) && typeProperlyContainsParam(a, rootParams[i]) {
							return true
						}
					}
				}
				if !typeArgsContainAnyParam(t.TypeArgs, rootParams) {
					return false
				}
				vKey := "E:" + uid.PackageID + "::" + uid.FullName + "|" + CanonicalTypeKey(t)
				if visited[vKey] {
					return false
				}
				visited[vKey] = true
				tu := c.prog.ByID[uid]
				etTmpl, _ := c.res.Types[uid].(*EnumType)
				if tu == nil || etTmpl == nil || len(tu.TypeParams) != len(t.TypeArgs) {
					return false
				}
				sub := make(map[string]Type, len(tu.TypeParams))
				for i, pn := range tu.TypeParams {
					sub[pn] = t.TypeArgs[i]
				}
				for _, v := range etTmpl.Variants {
					if v.Kind == ast.VariantTuple && v.TupleType != nil {
						if hasExpandingCycle(Substitute(v.TupleType, sub), depth+1) {
							return true
						}
					} else if v.Kind == ast.VariantRecord {
						for _, f := range v.Fields {
							if hasExpandingCycle(Substitute(f.Type, sub), depth+1) {
								return true
							}
						}
					}
				}
				return false
			}
			return false
		}

		triggered := false
		switch rt := tmpl.(type) {
		case *RecordType:
			for _, f := range rt.Fields {
				if hasExpandingCycle(f.Type, 1) {
					triggered = true
					break
				}
			}
		case *EnumType:
			for _, v := range rt.Variants {
				if v.Kind == ast.VariantTuple && v.TupleType != nil && hasExpandingCycle(v.TupleType, 1) {
					triggered = true
					break
				}
				if v.Kind == ast.VariantRecord {
					for _, f := range v.Fields {
						if hasExpandingCycle(f.Type, 1) {
							triggered = true
							break
						}
					}
					if triggered {
						break
					}
				}
			}
		}
		if triggered {
			c.errorf(u.Span, "POLYMORPHIC_TYPE_CYCLE", "泛型类型 %s 存在无限膨胀的多态实例化递归环（递归自引用时类型实参不可包裹自身类型参数）", u.FullName())
		}
	}
}

func (c *Checker) ensureDataChecked(uid ast.UnitID, refSpan token.Span) Type {
	if c.dataDone[uid] {
		return c.res.DataTypes[uid]
	}
	u, ok := c.dataUnits[uid]
	if !ok {
		return TypeInvalid
	}
	if c.dataVisiting[uid] {
		c.errorf(refSpan, "DATA_CYCLE", "data 静数据包 %s 存在循环引用", u.FullName())
		return TypeInvalid
	}

	c.dataVisiting[uid] = true
	prevU, prevRet, prevTest, prevData, prevTP := c.curU, c.curRet, c.inTest, c.inData, c.typeParams
	c.curU = u
	c.curRet = nil
	c.inTest = false
	c.inData = true
	c.typeParams = makeTypeParamSet(u.TypeParams)

	ty := c.checkExpr(NewScope(nil, false), u.DataExpr, nil)
	c.checkDataStaticConst(u.DataExpr)
	c.res.DataTypes[uid] = ty

	c.curU, c.curRet, c.inTest, c.inData, c.typeParams = prevU, prevRet, prevTest, prevData, prevTP
	delete(c.dataVisiting, uid)
	c.dataDone[uid] = true
	return ty
}

func (c *Checker) checkDataStaticConst(expr ast.Expr) (int64, bool) {
	if expr == nil {
		return 0, false
	}
	switch e := expr.(type) {
	case *ast.IntLit:
		return e.Value, true
	case *ast.UnaryExpr:
		v, ok := c.checkDataStaticConst(e.X)
		if e.Op == token.MINUS && ok {
			if v == math.MinInt64 {
				c.errorf(e.Span, "INT_OVERFLOW", "data 常量取负溢出: -(%d)", v)
				return 0, false
			}
			return -v, true
		}
		return 0, false
	case *ast.BinaryExpr:
		lv, lok := c.checkDataStaticConst(e.Left)
		rv, rok := c.checkDataStaticConst(e.Right)
		if !lok || !rok {
			return 0, false
		}
		switch e.Op {
		case token.PLUS:
			if (rv > 0 && lv > math.MaxInt64-rv) || (rv < 0 && lv < math.MinInt64-rv) {
				c.errorf(e.Span, "INT_OVERFLOW", "data 常量整数加法溢出: %d + %d", lv, rv)
				return 0, false
			}
			return lv + rv, true
		case token.MINUS:
			if (rv < 0 && lv > math.MaxInt64+rv) || (rv > 0 && lv < math.MinInt64+rv) {
				c.errorf(e.Span, "INT_OVERFLOW", "data 常量整数减法溢出: %d - %d", lv, rv)
				return 0, false
			}
			return lv - rv, true
		case token.STAR:
			if lv == 0 || rv == 0 {
				return 0, true
			}
			if (lv == math.MinInt64 && rv == -1) || (rv == math.MinInt64 && lv == -1) {
				c.errorf(e.Span, "INT_OVERFLOW", "data 常量整数乘法溢出: %d * %d", lv, rv)
				return 0, false
			}
			res := lv * rv
			if res/lv != rv {
				c.errorf(e.Span, "INT_OVERFLOW", "data 常量整数乘法溢出: %d * %d", lv, rv)
				return 0, false
			}
			return res, true
		case token.SLASH:
			if rv == 0 {
				c.errorf(e.Span, "DIV_BY_ZERO", "data 常量整数除零错误: %d / 0", lv)
				return 0, false
			}
			if lv == math.MinInt64 && rv == -1 {
				c.errorf(e.Span, "INT_OVERFLOW", "data 常量整数除法溢出: %d / -1", lv)
				return 0, false
			}
			return lv / rv, true
		case token.PERCENT:
			if rv == 0 {
				c.errorf(e.Span, "DIV_BY_ZERO", "data 常量整数取模除零错误: %d %% 0", lv)
				return 0, false
			}
			if lv == math.MinInt64 && rv == -1 {
				return 0, true
			}
			return lv % rv, true
		}
	case *ast.ListLit:
		for _, el := range e.Elems {
			c.checkDataStaticConst(el)
		}
	case *ast.MapLit:
		for _, en := range e.Entries {
			c.checkDataStaticConst(en.Key)
			c.checkDataStaticConst(en.Value)
		}
	case *ast.RecordLit:
		for _, f := range e.Fields {
			c.checkDataStaticConst(f.Value)
		}
	case *ast.SomeExpr:
		c.checkDataStaticConst(e.X)
	case *ast.OkExpr:
		c.checkDataStaticConst(e.X)
	case *ast.ErrExpr:
		c.checkDataStaticConst(e.X)
	}
	return 0, false
}

func (c *Checker) errorf(sp token.Span, code, format string, args ...any) {
	c.res.Diagnostics = append(c.res.Diagnostics, Diagnostic{
		Span:    sp,
		Code:    code,
		Message: fmt.Sprintf(format, args...),
	})
}

func (c *Checker) buildFnType(typeParams []string, params []ast.Param, ret ast.TypeExpr) *FnType {
	ft := &FnType{
		TypeParams: typeParams,
		EqParams:   make(map[string]bool),
		KeyParams:  make(map[string]bool),
		ErrParams:  make(map[string]bool),
	}
	c.pushFnSig(ft)
	seen := make(map[string]bool)
	for _, p := range params {
		if seen[p.Name] {
			c.errorf(p.Span, "DUPLICATE_PARAM", "存在重复形参 %q", p.Name)
		}
		seen[p.Name] = true
		ft.Params = append(ft.Params, ParamType{
			Mut:        p.Mut,
			Name:       p.Name,
			Type:       c.resolveTypeExpr(p.Type),
			HasDefault: p.Default != nil || p.IsAuto,
			IsAuto:     p.IsAuto,
		})
	}
	ft.Return = c.resolveTypeExpr(ret)
	c.popFnSig()
	return ft
}

func (c *Checker) resolveTypeExpr(te ast.TypeExpr) Type {
	if te == nil {
		return TypeInvalid
	}
	switch t := te.(type) {
	case *ast.UnitTypeExpr:
		return TypeUnit
	case *ast.NamedTypeExpr:
		if t.Area == "" {
			if c.typeParams != nil && c.typeParams[t.Name] {
				if len(t.TypeArgs) > 0 {
					c.errorf(t.Span, "HKT_FORBIDDEN", "泛型类型参数 %s 不支持再次应用类型参数（不做第 4 阶 HKT）", t.Name)
				}
				return &TypeParam{Name: t.Name}
			}
			switch t.Name {
			case "int":
				return TypeInt
			case "float":
				return TypeFloat
			case "bool":
				return TypeBool
			case "str":
				return TypeStr
			default:
				c.errorf(t.Span, "UNKNOWN_TYPE", "未知基础类型或类型参数 %q（用户自定义类型请使用 领域.名称）", t.Name)
				return TypeInvalid
			}
		}
		full := t.FullName()
		u, found, ambig := c.resolveUnitDetailed(full, t.Span)
		if !found {
			if !ambig {
				c.errorf(t.Span, "UNKNOWN_TYPE", "未找到类型 %s", full)
			}
			return TypeInvalid
		}
		if u.Kind != ast.UnitType {
			c.errorf(t.Span, "UNKNOWN_TYPE", "%s 不是类型定义（当前为 %s）", full, u.Kind)
			return TypeInvalid
		}
		uid := u.ID()
		base := c.ensureTypeResolved(uid, t.Span)
		return c.applyTypeArgsToType(base, uid, t.TypeArgs, t.Span)
	case *ast.ListTypeExpr:
		return &ListType{Elem: c.resolveTypeExpr(t.Elem)}
	case *ast.MapTypeExpr:
		kt := c.resolveTypeExpr(t.Key)
		foundTP := make(map[string]bool)
		collectTypeParamsInto(kt, foundTP, make(map[Type]bool))
		for name := range foundTP {
			c.recordParamConstraint(name, "key")
		}
		if !IsMapKeyAllowed(kt) {
			c.errorf(typeExprSpan(t.Key, t.Span), "INVALID_MAP_KEY", "类型 %s 不能作为 map 键（禁止 float / fn / 句柄，支持 int / bool / str / enum）", kt)
		}
		return &MapType{Key: kt, Val: c.resolveTypeExpr(t.Val)}
	case *ast.RecordTypeExpr:
		rec := &RecordType{}
		seen := make(map[string]bool)
		for _, f := range t.Fields {
			if seen[f.Name] {
				c.errorf(f.Span, "DUPLICATE_FIELD", "匿名记录中存在重复字段 %q", f.Name)
				continue
			}
			seen[f.Name] = true
			rec.Fields = append(rec.Fields, FieldType{Name: f.Name, Type: c.resolveTypeExpr(f.Type)})
		}
		return rec
	case *ast.FnTypeExpr:
		// 支持第 3 阶显式 fn[T](...) -> ... 图纸，并同步记录 KeyParams / ErrParams 约束
		prevTP := c.typeParams
		if len(t.TypeParams) > 0 {
			merged := make(map[string]bool, len(prevTP)+len(t.TypeParams))
			for k, v := range prevTP {
				merged[k] = v
			}
			for _, tp := range t.TypeParams {
				merged[tp] = true
			}
			c.typeParams = merged
		}
		ft := &FnType{
			TypeParams: t.TypeParams,
			EqParams:   make(map[string]bool),
			KeyParams:  make(map[string]bool),
			ErrParams:  make(map[string]bool),
		}
		if len(t.TypeParams) > 0 {
			c.pushFnSig(ft)
		}
		seen := make(map[string]bool)
		for _, p := range t.Params {
			if len(t.Params) >= 2 && p.Name == "" {
				c.errorf(p.Span, "FN_TYPE_PARAM_NAME_REQUIRED", "2 个及以上参数的 fn 图纸必须写明参数名（例如 fn(a: int, b: int) -> int）")
			}
			if p.Name != "" {
				if seen[p.Name] {
					c.errorf(p.Span, "DUPLICATE_PARAM", "fn 图纸中存在重复参数名 %q", p.Name)
				}
				seen[p.Name] = true
			}
			ft.Params = append(ft.Params, ParamType{
				Mut:  p.Mut,
				Name: p.Name,
				Type: c.resolveTypeExpr(p.Type),
			})
		}
		ft.Return = c.resolveTypeExpr(t.Return)
		if len(t.TypeParams) > 0 {
			c.popFnSig()
		}
		c.typeParams = prevTP
		return ft
	case *ast.OptTypeExpr:
		return &OptType{Inner: c.resolveTypeExpr(t.Inner)}
	case *ast.ResTypeExpr:
		okTy := c.resolveTypeExpr(t.Ok)
		var errTy Type = c.coreFail
		if t.Err != nil {
			errTy = c.resolveTypeExpr(t.Err)
			if tp, isTP := errTy.(*TypeParam); isTP {
				c.recordParamConstraint(tp.Name, "err")
			} else if !IsValidErrType(errTy) {
				c.errorf(typeExprSpan(t.Err, t.Span), "INVALID_ERR_TYPE", "T ! E 的错误类型 %s 不合法：禁止基本类型或匿名/函数类型，必须使用具名错误 type", errTy)
			}
		}
		return &ResType{Ok: okTy, Err: errTy}
	default:
		return TypeInvalid
	}
}

func (c *Checker) applyTypeArgsToType(base Type, uid ast.UnitID, rawArgs []ast.TypeExpr, sp token.Span) Type {
	var expectedParams []string
	if u, ok := c.typeUnits[uid]; ok {
		expectedParams = u.TypeParams
	}
	full := uid.FullName
	if len(expectedParams) == 0 {
		if len(rawArgs) > 0 {
			c.errorf(sp, "NOT_GENERIC", "类型 %s 不是泛型类型，不能传入类型参数", full)
		}
		return base
	}
	if len(rawArgs) != len(expectedParams) {
		c.errorf(sp, "TYPE_ARG_COUNT_MISMATCH", "泛型类型 %s 期望 %d 个类型参数，实际传入 %d 个", full, len(expectedParams), len(rawArgs))
		return TypeInvalid
	}
	resolvedArgs := make([]Type, len(rawArgs))
	mapping := make(map[string]Type, len(expectedParams))
	for i, a := range rawArgs {
		rt := c.resolveTypeExpr(a)
		resolvedArgs[i] = rt
		mapping[expectedParams[i]] = rt
	}
	// Pass 1b 解析 type 阶段：对具名泛型 record/enum 先返回共享壳，待 Pass 1b 全部模板就绪后统一回填完整字段/变体
	if len(c.typeVisiting) > 0 {
		switch b := base.(type) {
		case *RecordType:
			key := typeInstKey(uid, resolvedArgs)
			for _, p := range c.pendingTypeInsts {
				if typeInstKey(p.typeID, p.args) == key {
					return p.shell
				}
			}
			sh := &RecordType{FullName: b.FullName, Area: b.Area, PackageID: b.PackageID, Sealed: b.Sealed, IsHandle: b.IsHandle, TypeArgs: resolvedArgs}
			c.pendingTypeInsts = append(c.pendingTypeInsts, pendingTypeInst{shell: sh, typeID: uid, args: resolvedArgs, span: sp})
			return sh
		case *EnumType:
			key := typeInstKey(uid, resolvedArgs)
			for _, p := range c.pendingTypeInsts {
				if typeInstKey(p.typeID, p.args) == key {
					return p.shell
				}
			}
			sh := &EnumType{FullName: b.FullName, Area: b.Area, PackageID: b.PackageID, TypeArgs: resolvedArgs}
			c.pendingTypeInsts = append(c.pendingTypeInsts, pendingTypeInst{shell: sh, typeID: uid, args: resolvedArgs, span: sp})
			return sh
		}
	}
	var inst Type
	switch base.(type) {
	case *RecordType, *EnumType:
		inst = c.instantiateTypeFromTemplate(uid, resolvedArgs, make(map[string]Type), 0)
	default:
		inst = Substitute(base, mapping)
	}
	c.validateInstantiatedType(inst, sp)
	return inst
}

func exprSpan(e ast.Expr, fallback token.Span) token.Span {
	if e == nil {
		return fallback
	}
	return e.GetSpan()
}

func typeExprSpan(t ast.TypeExpr, fallback token.Span) token.Span {
	if t == nil {
		return fallback
	}
	return t.GetSpan()
}

func (c *Checker) checkBlock(parent *Scope, block *ast.BlockExpr, expected Type) Type {
	if block == nil {
		return TypeInvalid
	}
	scope := NewScope(parent, false)
	for _, stmt := range block.Stmts {
		c.checkStmt(scope, stmt)
	}
	if block.Tail == nil {
		c.res.ExprTypes[block] = TypeUnit
		return TypeUnit
	}
	tailTy := c.checkExpr(scope, block.Tail, expected)
	if expected != nil && TypesEqual(expected, TypeUnit) {
		if _, isRes := tailTy.(*ResType); isRes && !isControlFlowExpr(block.Tail) {
			c.errorf(exprSpan(block.Tail, block.Span), "UNUSED_RESULT", "禁止静默丢弃可能失败的结果 (%s)，请使用 ? 传播、赋值给变量或 match 处理", tailTy)
		}
	}
	c.res.ExprTypes[block] = tailTy
	return tailTy
}

func (c *Checker) checkStmt(scope *Scope, stmt ast.Stmt) {
	switch s := stmt.(type) {
	case *ast.LetStmt:
		var annTy Type
		if s.Type != nil {
			annTy = c.resolveTypeExpr(s.Type)
		}
		valTy := c.checkExpr(scope, s.Value, annTy)
		if annTy != nil {
			c.checkAssignableWithRank3(annTy, valTy, exprSpan(s.Value, s.Span), fmt.Sprintf("变量 %q 声明类型为 %s，实际值为 %s", s.Name, annTy, valTy))
		} else {
			if ContainsUnknown(valTy) {
				c.errorf(exprSpan(s.Value, s.Span), "TYPE_INFERENCE_NEEDED", "无法完整推导 %s 的类型（none / ok / err 缺少类型上下文，请显式标注类型）", valTy)
			}
			// 规范 3.1：裸泛型 pack/bridge 包名片不能在无显式标注时直接赋值（不靠猜泛化推导）
			if fn, isFn := valTy.(*FnType); isFn && len(fn.TypeParams) > 0 && c.isBareGenericUnitExpr(scope, s.Value) {
				c.errorf(exprSpan(s.Value, s.Span), "GENERIC_EXPLICIT_TYPE_REQUIRED", "泛型包名片 %s 必须显式实例化（如 f[int]）或显式标注第 3 阶 fn[T] 图纸", fn)
			}
		}
		if s.Name == "_" {
			if _, isRes := valTy.(*ResType); isRes {
				c.errorf(s.Span, "UNUSED_RESULT", "禁止通过 let _ = ... 静默丢弃可能失败的结果 (%s)，请使用 ? 传播或 match 处理", valTy)
			}
			return
		}
		if annTy != nil {
			c.res.LetTypes[s] = annTy
			scope.Define(&Binding{Name: s.Name, Type: annTy, Mut: s.Mut})
		} else {
			c.res.LetTypes[s] = valTy
			scope.Define(&Binding{Name: s.Name, Type: valTy, Mut: s.Mut})
		}
	case *ast.AssignStmt:
		path, ok := c.extractMutPath(s.Target)
		if !ok {
			c.checkExpr(scope, s.Value, nil)
			return
		}
		binding, found := scope.Lookup(path.Root)
		if !found {
			c.errorf(path.Span, "UNKNOWN_IDENT", "未声明的变量 %q", path.Root)
			c.checkExpr(scope, s.Value, nil)
			return
		}
		if !binding.Mut {
			c.errorf(path.Span, "MUT_IMMUTABLE", "不可变变量 %q 不能重新赋值（需使用 let mut 或 mut 形参）", path.Root)
		}
		if binding.CapturedOutsideFn {
			c.errorf(path.Span, "MUT_CLOSURE_CAPTURE", "匿名动作禁止捕获并修改外层 mut 变量 %q", path.Root)
		}
		var rhsAcc argAccess
		collectExprAccess(scope, s.Value, &rhsAcc)
		for _, w := range rhsAcc.writes {
			if pathsOverlap(path, w) {
				c.errorf(w.Span, "MUT_ALIAS_CONFLICT", "赋值右侧借改了与左侧目标 %q 重叠的路径 %q", path.String(), w.String())
			}
		}
		var targetTy Type
		if fe, isField := s.Target.(*ast.FieldExpr); isField {
			c.mutLeafFieldExprs[fe] = true
			targetTy = c.checkExpr(scope, s.Target, nil)
			delete(c.mutLeafFieldExprs, fe)
		} else {
			targetTy = c.checkExpr(scope, s.Target, nil)
		}
		valTy := c.checkExpr(scope, s.Value, targetTy)
		c.checkAssignableWithRank3(targetTy, valTy, exprSpan(s.Value, s.Span), fmt.Sprintf("赋值类型不匹配：期望 %s，实际得到 %s", targetTy, valTy))
	case *ast.ExprStmt:
		ty := c.checkExpr(scope, s.Expr, nil)
		if _, isRes := ty.(*ResType); isRes && !isControlFlowExpr(s.Expr) {
			c.errorf(exprSpan(s.Expr, s.Span), "UNUSED_RESULT", "禁止静默丢弃可能失败的结果 (%s)，请使用 ? 传播、赋值给变量或 match 处理", ty)
		}
	}
}

func isControlFlowExpr(e ast.Expr) bool {
	switch e.(type) {
	case *ast.RetExpr, *ast.BreakExpr, *ast.ContinueExpr:
		return true
	default:
		return false
	}
}

func blockAlwaysReturns(b *ast.BlockExpr) bool {
	if b == nil {
		return false
	}
	for _, s := range b.Stmts {
		if es, ok := s.(*ast.ExprStmt); ok {
			if _, isRet := es.Expr.(*ast.RetExpr); isRet {
				return true
			}
		}
	}
	if b.Tail != nil {
		if _, isRet := b.Tail.(*ast.RetExpr); isRet {
			return true
		}
	}
	return false
}

func (c *Checker) checkExpr(scope *Scope, expr ast.Expr, expected Type) Type {
	if expr == nil {
		return TypeInvalid
	}
	ty := c.checkExprInner(scope, expr, expected)
	c.res.ExprTypes[expr] = ty
	return ty
}

func (c *Checker) checkExprInner(scope *Scope, expr ast.Expr, expected Type) Type {
	switch e := expr.(type) {
	case *ast.IntLit:
		return TypeInt
	case *ast.FloatLit:
		return TypeFloat
	case *ast.BoolLit:
		return TypeBool
	case *ast.StrLit:
		return TypeStr
	case *ast.FStringExpr:
		return c.checkFStringExpr(scope, e)
	case *ast.UnitLit:
		return TypeUnit
	case *ast.NoneLit:
		if opt, ok := expected.(*OptType); ok {
			return opt
		}
		return &OptType{Inner: TypeUnknown}
	case *ast.IdentExpr:
		b, ok := scope.Lookup(e.Name)
		if !ok {
			c.errorf(e.Span, "UNKNOWN_IDENT", "未找到标识符 %q", e.Name)
			return TypeInvalid
		}
		if b.CapturedOutsideFn {
			c.errorf(e.Span, "MUT_CLOSURE_CAPTURE", "匿名动作禁止捕获外层 mut 变量 %q（请先复制为不可变快照再捕获）", e.Name)
		}
		return c.adaptGenericFnValue(e, b.Type, expected, e.Span)
	case *ast.FieldExpr:
		return c.checkFieldExpr(scope, e, expected)
	case *ast.GenericInstExpr:
		return c.checkGenericInstExpr(scope, e, expected)
	case *ast.RecordLit:
		return c.checkRecordLit(scope, e, expected)
	case *ast.ListLit:
		return c.checkListLit(scope, e, expected)
	case *ast.MapLit:
		return c.checkMapLit(scope, e, expected)
	case *ast.FnLit:
		return c.checkFnLit(scope, e)
	case *ast.CallExpr:
		if c.inData {
			c.errorf(e.Span, "DATA_CALL_FORBIDDEN", "data 静数据包彻底纯静态，严禁调用任何 pack / bridge 或执行函数")
			return TypeInvalid
		}
		return c.checkCallExpr(scope, e, nil, expected, e)
	case *ast.PipeExpr:
		if c.inData {
			c.errorf(e.Span, "DATA_CALL_FORBIDDEN", "data 静数据包彻底纯静态，严禁使用流水线 |> 调用函数")
			return TypeInvalid
		}
		return c.checkPipeExpr(scope, e, expected)
	case *ast.UnaryExpr:
		xt := c.checkExpr(scope, e.X, nil)
		switch e.Op {
		case token.MINUS:
			if !TypesEqual(xt, TypeInt) && !TypesEqual(xt, TypeFloat) {
				c.errorf(e.Span, "TYPE_MISMATCH", "一元负号仅支持 int 或 float，实际得到 %s", xt)
				return TypeInvalid
			}
			return xt
		case token.BANG:
			if !TypesEqual(xt, TypeBool) {
				c.errorf(e.Span, "TYPE_MISMATCH", "逻辑非 ! 仅支持 bool，实际得到 %s", xt)
				return TypeBool
			}
			return TypeBool
		}
		return TypeInvalid
	case *ast.BinaryExpr:
		return c.checkBinaryExpr(scope, e)
	case *ast.TryExpr:
		if c.inData {
			c.errorf(e.Span, "DATA_NON_STATIC", "data 静数据包不允许使用 ?")
			return TypeInvalid
		}
		return c.checkTryExpr(scope, e)
	case *ast.OkExpr:
		var okExp Type
		var errTy Type = TypeUnknown
		if res, ok := expected.(*ResType); ok {
			okExp = res.Ok
			errTy = res.Err
		}
		vt := c.checkExpr(scope, e.X, okExp)
		return &ResType{Ok: vt, Err: errTy}
	case *ast.ErrExpr:
		var okTy Type = TypeUnknown
		var errExp Type
		if res, ok := expected.(*ResType); ok {
			okTy = res.Ok
			errExp = res.Err
		}
		et := c.checkExpr(scope, e.X, errExp)
		if !IsValidErrType(et) {
			c.errorf(e.Span, "RAW_STRING_ERROR", "err(...) 必须传入 core.Fail 或具名领域错误 type，禁止裸字符串或基本类型 (%s)", et)
		}
		return &ResType{Ok: okTy, Err: et}
	case *ast.SomeExpr:
		var innerExp Type
		if opt, ok := expected.(*OptType); ok {
			innerExp = opt.Inner
		}
		vt := c.checkExpr(scope, e.X, innerExp)
		return &OptType{Inner: vt}
	case *ast.BlockExpr:
		if c.inData {
			c.errorf(e.Span, "DATA_NON_STATIC", "data 静数据包不允许包含执行代码块")
			return TypeInvalid
		}
		return c.checkBlock(scope, e, expected)
	case *ast.IfExpr:
		if c.inData {
			c.errorf(e.Span, "DATA_NON_STATIC", "data 静数据包不允许包含 if 控制流")
			return TypeInvalid
		}
		return c.checkIfExpr(scope, e, expected)
	case *ast.MatchExpr:
		if c.inData {
			c.errorf(e.Span, "DATA_NON_STATIC", "data 静数据包不允许包含 match 控制流")
			return TypeInvalid
		}
		return c.checkMatchExpr(scope, e, expected)
	case *ast.ForExpr:
		if c.inData {
			c.errorf(e.Span, "DATA_NON_STATIC", "data 静数据包不允许包含循环")
			return TypeInvalid
		}
		return c.checkForExpr(scope, e)
	case *ast.WhileExpr:
		if c.inData {
			c.errorf(e.Span, "DATA_NON_STATIC", "data 静数据包不允许包含循环")
			return TypeInvalid
		}
		condTy := c.checkExpr(scope, e.Cond, TypeBool)
		if !TypesEqual(condTy, TypeBool) {
			c.errorf(exprSpan(e.Cond, e.Span), "TYPE_MISMATCH", "while 条件必须为 bool，实际得到 %s", condTy)
		}
		prevLoop := c.inLoop
		c.inLoop = true
		c.checkBlock(scope, e.Body, TypeUnit)
		c.inLoop = prevLoop
		return TypeUnit
	case *ast.RetExpr:
		if c.curRet == nil {
			c.errorf(e.Span, "INVALID_RET", "当前上下文不允许使用 ret")
			return TypeInvalid
		}
		if e.Value == nil {
			if !TypesEqual(c.curRet, TypeUnit) {
				c.errorf(e.Span, "TYPE_MISMATCH", "ret 缺少返回值，期望 %s", c.curRet)
			}
			return TypeUnknown
		}
		vt := c.checkExpr(scope, e.Value, c.curRet)
		c.checkAssignableWithRank3(c.curRet, vt, exprSpan(e.Value, e.Span), fmt.Sprintf("ret 返回类型不匹配：期望 %s，实际得到 %s", c.curRet, vt))
		return TypeUnknown
	case *ast.BreakExpr:
		if !c.inLoop {
			c.errorf(e.Span, "INVALID_BREAK", "break 只能在 for / while 循环内使用")
		}
		return TypeUnknown
	case *ast.ContinueExpr:
		if !c.inLoop {
			c.errorf(e.Span, "INVALID_CONTINUE", "continue 只能在 for / while 循环内使用")
		}
		return TypeUnknown
	default:
		return TypeInvalid
	}
}

// adaptGenericFnValue 当泛型函数名片被赋给具体目标 fn(...) 时，自动用目标期望类型完成实例化；
// 若目标期望是第 3 阶 fn[T] 或无期望，保持泛型形态供上层校验
func (c *Checker) adaptGenericFnValue(expr ast.Expr, ty Type, expected Type, sp token.Span) Type {
	fn, isFn := ty.(*FnType)
	if !isFn || len(fn.TypeParams) == 0 {
		return ty
	}
	expFn, hasExp := expected.(*FnType)
	if !hasExp || len(expFn.TypeParams) > 0 {
		return ty
	}
	if len(fn.Params) != len(expFn.Params) {
		return ty
	}
	tpSet := makeTypeParamSet(fn.TypeParams)
	mapping := make(map[string]Type)
	for i := range fn.Params {
		if !UnifyGeneric(fn.Params[i].Type, expFn.Params[i].Type, tpSet, mapping) {
			return ty
		}
	}
	if !UnifyGeneric(fn.Return, expFn.Return, tpSet, mapping) {
		return ty
	}
	typeArgs := make([]Type, len(fn.TypeParams))
	for i, name := range fn.TypeParams {
		v, ok := mapping[name]
		if !ok {
			return ty
		}
		typeArgs[i] = v
	}
	c.verifyGenericConstraints(fn, mapping, sp)
	if expr != nil {
		c.res.InstTypeArgs[expr] = typeArgs
		if _, isIdent := expr.(*ast.IdentExpr); isIdent {
			if rk := Rank3Key(fn); rk != "" {
				c.res.Rank3Insts[rk] = append(c.res.Rank3Insts[rk], typeArgs)
			}
		}
	}
	return InstantiateFn(fn, typeArgs)
}

// directPackBridgeUnit 若表达式是直接的 pack/bridge 引用（area.name 或 area.name[...]），返回其规范 UnitID
func (c *Checker) directPackBridgeUnit(scope *Scope, expr ast.Expr) (ast.UnitID, bool) {
	if gi, ok := expr.(*ast.GenericInstExpr); ok {
		expr = gi.X
	}
	fe, ok := expr.(*ast.FieldExpr)
	if !ok {
		return ast.UnitID{}, false
	}
	id, ok := fe.X.(*ast.IdentExpr)
	if !ok {
		return ast.UnitID{}, false
	}
	if _, isLocal := scope.Lookup(id.Name); isLocal {
		return ast.UnitID{}, false
	}
	full := id.Name + "." + fe.Field
	out := c.prog.ResolveInPkg(c.curPkgID(), full)
	if out.Unit == nil || (out.Unit.Kind != ast.UnitPack && out.Unit.Kind != ast.UnitBridge) {
		return ast.UnitID{}, false
	}
	return out.Unit.ID(), true
}

// tryAdaptPackBridgeFn 规范 3.3：在具有预期 FnType 的位置，对直接引用的 pack/bridge 单向适配省略尾部默认/= auto 参数（不污染 TypesEqual）
func (c *Checker) tryAdaptPackBridgeFn(scope *Scope, expr ast.Expr, targetID ast.UnitID, fnTy *FnType, expected Type, sp token.Span) Type {
	if fnTy == nil {
		return TypeInvalid
	}
	expFn, hasExp := expected.(*FnType)
	if !hasExp {
		return fnTy
	}
	if len(fnTy.Params) <= len(expFn.Params) {
		return c.adaptGenericFnValue(expr, fnTy, expected, sp)
	}

	k := len(expFn.Params)
	// 被省略的尾部连续参数必须全部具备默认值或 = auto
	for i := k; i < len(fnTy.Params); i++ {
		if !fnTy.Params[i].HasDefault && !fnTy.Params[i].IsAuto {
			return fnTy
		}
	}

	// 第 3 阶多态 fn[T] 仍严禁省略 = auto 参数（维持次顶层规范 3.2 健全性）
	if len(expFn.TypeParams) > 0 {
		for i := k; i < len(fnTy.Params); i++ {
			if fnTy.Params[i].IsAuto {
				c.errorf(sp, "AUTO_PARAM_RANK3_FORBIDDEN", "带 = auto 自动转接头参数的泛型包 %s 不得伪装成省略该参数的第 3 阶名片 %s", fnTy, expFn)
				return TypeInvalid
			}
		}
		if len(fnTy.TypeParams) != len(expFn.TypeParams) {
			return fnTy
		}
		cand := &FnType{
			TypeParams: append([]string(nil), fnTy.TypeParams...),
			Params:     append([]ParamType(nil), fnTy.Params[:k]...),
			Return:     fnTy.Return,
			EqParams:   fnTy.EqParams,
			KeyParams:  fnTy.KeyParams,
			ErrParams:  fnTy.ErrParams,
		}
		if !TypesEqual(expFn, cand) {
			return fnTy
		}
		kept := make([]string, k)
		for i := 0; i < k; i++ {
			kept[i] = fnTy.Params[i].Name
		}
		omitted := make([]string, len(fnTy.Params)-k)
		for i := k; i < len(fnTy.Params); i++ {
			omitted[i-k] = fnTy.Params[i].Name
		}
		c.res.AdaptedFns[expr] = &AdaptedFnInfo{
			TargetID:      targetID,
			UnitName:      targetID.FullName,
			KeptParams:    kept,
			OmittedParams: omitted,
		}
		return cand
	}

	// 预期为具体 FnType：校验保留的前 k 个形参 Mut 与名片命名规则（k == 1 忽略形参名，k >= 2 严格一致）
	for i := 0; i < k; i++ {
		if fnTy.Params[i].Mut != expFn.Params[i].Mut {
			return fnTy
		}
		if k >= 2 && fnTy.Params[i].Name != expFn.Params[i].Name {
			return fnTy
		}
	}

	activeFn := fnTy
	var genericMapping map[string]Type
	var adaptedTypeArgs []Type
	if existing, ok := c.res.InstTypeArgs[expr]; ok && len(existing) > 0 {
		adaptedTypeArgs = existing
	}
	if len(fnTy.TypeParams) > 0 {
		tpSet := makeTypeParamSet(fnTy.TypeParams)
		mapping := make(map[string]Type)
		for i := 0; i < k; i++ {
			if !UnifyGeneric(fnTy.Params[i].Type, expFn.Params[i].Type, tpSet, mapping) {
				return fnTy
			}
		}
		if !UnifyGeneric(fnTy.Return, expFn.Return, tpSet, mapping) {
			return fnTy
		}
		typeArgs := make([]Type, len(fnTy.TypeParams))
		for i, name := range fnTy.TypeParams {
			v, ok := mapping[name]
			if !ok || ContainsUnknown(v) {
				return fnTy
			}
			typeArgs[i] = v
		}
		activeFn = InstantiateFn(fnTy, typeArgs)
		genericMapping = mapping
		adaptedTypeArgs = typeArgs
	}

	for i := 0; i < k; i++ {
		if !TypesEqual(expFn.Params[i].Type, activeFn.Params[i].Type) {
			return fnTy
		}
	}
	if !TypesEqual(expFn.Return, activeFn.Return) {
		return fnTy
	}
	// 先确认参数与返回类型全部匹配，再校验泛型约束与返回类型实例化合法性（避免失败适配误报噪声）
	if genericMapping != nil {
		c.verifyGenericConstraints(fnTy, genericMapping, sp)
		c.validateInstantiatedType(activeFn.Return, sp)
	}

	kept := make([]string, k)
	for i := 0; i < k; i++ {
		kept[i] = activeFn.Params[i].Name
	}
	omitted := make([]string, len(activeFn.Params)-k)
	for i := k; i < len(activeFn.Params); i++ {
		omitted[i-k] = activeFn.Params[i].Name
	}
	info := &AdaptedFnInfo{
		TargetID:      targetID,
		UnitName:      targetID.FullName,
		TypeArgs:      adaptedTypeArgs,
		KeptParams:    kept,
		OmittedParams: omitted,
	}

	// 在适配点静态解析所有被省略的尾部 = auto 转接头（data 顶层延后到 Pass 1f validateTypeDefaults 之后解析）
	var deferredAutos []ParamType
	for i := k; i < len(activeFn.Params); i++ {
		p := activeFn.Params[i]
		if !p.IsAuto {
			continue
		}
		if c.inData {
			deferredAutos = append(deferredAutos, p)
			continue
		}
		resolved := c.resolveAutoParam(scope, p.Name, p.Type, sp)
		if resolved != nil {
			if info.ResolvedAutos == nil {
				info.ResolvedAutos = make(map[string]*ResolvedAutoArg)
			}
			info.ResolvedAutos[p.Name] = resolved
		}
	}
	if len(deferredAutos) > 0 {
		c.deferredDataAdapts = append(c.deferredDataAdapts, deferredDataAdapt{
			unit:       c.curU,
			info:       info,
			autoParams: deferredAutos,
			span:       sp,
		})
	}
	c.res.AdaptedFns[expr] = info
	return &FnType{
		Params: append([]ParamType(nil), activeFn.Params[:k]...),
		Return: activeFn.Return,
	}
}

// tryUnifyAdaptedArg 在泛型高阶调用推导阶段协助推导被省略尾部默认参数的 pack/bridge 实参（如 list.map(items:, f: list.sort)）
func (c *Checker) tryUnifyAdaptedArg(scope *Scope, argExpr ast.Expr, vt Type, pSpecTy Type, tpSet map[string]bool, mapping map[string]Type) {
	if _, isDirect := c.directPackBridgeUnit(scope, argExpr); !isDirect {
		return
	}
	pFn, isP := pSpecTy.(*FnType)
	vFn, isV := vt.(*FnType)
	if !isP || !isV || len(pFn.TypeParams) > 0 || len(vFn.Params) <= len(pFn.Params) {
		return
	}
	k := len(pFn.Params)
	for i := k; i < len(vFn.Params); i++ {
		if !vFn.Params[i].HasDefault && !vFn.Params[i].IsAuto {
			return
		}
	}
	for i := 0; i < k; i++ {
		if vFn.Params[i].Mut != pFn.Params[i].Mut {
			return
		}
		if k >= 2 && vFn.Params[i].Name != pFn.Params[i].Name {
			return
		}
	}
	activeV := vFn
	if len(vFn.TypeParams) > 0 {
		vSet := makeTypeParamSet(vFn.TypeParams)
		vMap := make(map[string]Type)
		for i := 0; i < k; i++ {
			knownP := Substitute(pFn.Params[i].Type, mapping)
			if !containsAnyTypeParam(knownP, tpSet) {
				UnifyGeneric(vFn.Params[i].Type, knownP, vSet, vMap)
			}
		}
		vArgs := make([]Type, len(vFn.TypeParams))
		for i, name := range vFn.TypeParams {
			tv, ok := vMap[name]
			if !ok {
				return
			}
			vArgs[i] = tv
		}
		activeV = InstantiateFn(vFn, vArgs)
	}
	for i := 0; i < k; i++ {
		UnifyGeneric(pFn.Params[i].Type, activeV.Params[i].Type, tpSet, mapping)
	}
	UnifyGeneric(pFn.Return, activeV.Return, tpSet, mapping)
}

func (c *Checker) checkAssignableWithRank3(expected, actual Type, sp token.Span, msg string) {
	if c.detectNestedAutoRank3Violation(expected, actual, sp, make(map[Type]bool)) {
		return
	}
	if !IsAssignable(expected, actual) {
		if expected != nil && actual != nil && expected.String() == actual.String() {
			c.errorf(sp, "TYPE_MISMATCH", "%s（跨库同名类型不可混用：期望 %s，实际得到 %s）", msg, FormatTypeWithOrigin(expected), FormatTypeWithOrigin(actual))
		} else {
			c.errorf(sp, "TYPE_MISMATCH", "%s", msg)
		}
		return
	}
	if c.deferCheck {
		c.collectNestedRank3Checks(expected, actual, sp, msg, make(map[Type]bool))
	}
}

func (c *Checker) detectNestedAutoRank3Violation(expected, actual Type, sp token.Span, seen map[Type]bool) bool {
	if expected == nil || actual == nil || IsInvalid(expected) || IsInvalid(actual) || seen[expected] {
		return false
	}
	seen[expected] = true
	switch e := expected.(type) {
	case *FnType:
		af, ok := actual.(*FnType)
		if ok && len(e.TypeParams) > 0 && len(af.TypeParams) > 0 && len(af.Params) > len(e.Params) {
			for _, p := range af.Params {
				if p.IsAuto {
					c.errorf(sp, "AUTO_PARAM_RANK3_FORBIDDEN", "带 = auto 自动转接头参数的泛型包 %s 不得伪装成省略该参数的第 3 阶名片 %s", af, e)
					return true
				}
			}
		}
		if ok && len(e.Params) == len(af.Params) {
			for i := range e.Params {
				if c.detectNestedAutoRank3Violation(e.Params[i].Type, af.Params[i].Type, sp, seen) {
					return true
				}
			}
			return c.detectNestedAutoRank3Violation(e.Return, af.Return, sp, seen)
		}
	case *ListType:
		if a, ok := actual.(*ListType); ok {
			return c.detectNestedAutoRank3Violation(e.Elem, a.Elem, sp, seen)
		}
	case *MapType:
		if a, ok := actual.(*MapType); ok {
			return c.detectNestedAutoRank3Violation(e.Key, a.Key, sp, seen) || c.detectNestedAutoRank3Violation(e.Val, a.Val, sp, seen)
		}
	case *OptType:
		if a, ok := actual.(*OptType); ok {
			return c.detectNestedAutoRank3Violation(e.Inner, a.Inner, sp, seen)
		}
	case *ResType:
		if a, ok := actual.(*ResType); ok {
			return c.detectNestedAutoRank3Violation(e.Ok, a.Ok, sp, seen) || c.detectNestedAutoRank3Violation(e.Err, a.Err, sp, seen)
		}
	case *RecordType:
		if a, ok := actual.(*RecordType); ok {
			for _, ef := range e.Fields {
				if af, exists := a.FieldByName(ef.Name); exists {
					if c.detectNestedAutoRank3Violation(ef.Type, af.Type, sp, seen) {
						return true
					}
				}
			}
		}
	}
	return false
}

func (c *Checker) collectNestedRank3Checks(expected, actual Type, sp token.Span, msg string, seen map[Type]bool) {
	if expected == nil || actual == nil || IsInvalid(expected) || IsInvalid(actual) || seen[expected] {
		return
	}
	seen[expected] = true
	switch e := expected.(type) {
	case *FnType:
		af, ok := actual.(*FnType)
		if !ok {
			return
		}
		if len(e.TypeParams) > 0 && len(af.TypeParams) > 0 {
			c.deferredRank3 = append(c.deferredRank3, deferredRank3Check{expected: e, actual: af, span: sp, msg: msg})
		}
		if len(e.Params) == len(af.Params) {
			for i := range e.Params {
				c.collectNestedRank3Checks(e.Params[i].Type, af.Params[i].Type, sp, msg, seen)
			}
			c.collectNestedRank3Checks(e.Return, af.Return, sp, msg, seen)
		}
	case *ListType:
		if a, ok := actual.(*ListType); ok {
			c.collectNestedRank3Checks(e.Elem, a.Elem, sp, msg, seen)
		}
	case *MapType:
		if a, ok := actual.(*MapType); ok {
			c.collectNestedRank3Checks(e.Key, a.Key, sp, msg, seen)
			c.collectNestedRank3Checks(e.Val, a.Val, sp, msg, seen)
		}
	case *OptType:
		if a, ok := actual.(*OptType); ok {
			c.collectNestedRank3Checks(e.Inner, a.Inner, sp, msg, seen)
		}
	case *ResType:
		if a, ok := actual.(*ResType); ok {
			c.collectNestedRank3Checks(e.Ok, a.Ok, sp, msg, seen)
			c.collectNestedRank3Checks(e.Err, a.Err, sp, msg, seen)
		}
	case *RecordType:
		if a, ok := actual.(*RecordType); ok {
			for _, ef := range e.Fields {
				if af, exists := a.FieldByName(ef.Name); exists {
					c.collectNestedRank3Checks(ef.Type, af.Type, sp, msg, seen)
				}
			}
		}
	}
}

func (c *Checker) verifyGenericConstraints(fn *FnType, mapping map[string]Type, sp token.Span) {
	if c.deferCheck {
		cpMap := make(map[string]Type, len(mapping))
		for k, v := range mapping {
			cpMap[k] = v
		}
		c.deferredInsts = append(c.deferredInsts, deferredGenericInst{
			callerFn: c.curFnSig(),
			calleeFn: fn,
			mapping:  cpMap,
			span:     sp,
		})
		return
	}
	c.verifyGenericConstraintsNow(c.curFnSig(), fn, mapping, sp)
}

func (c *Checker) verifyGenericConstraintsNow(callerFn, fn *FnType, mapping map[string]Type, sp token.Span) {
	for tp := range fn.EqParams {
		if concrete, ok := mapping[tp]; ok {
			if callerFn != nil {
				found := make(map[string]bool)
				collectTypeParamsInto(concrete, found, make(map[Type]bool))
				for name := range found {
					if callerFn.EqParams == nil {
						callerFn.EqParams = make(map[string]bool)
					}
					callerFn.EqParams[name] = true
				}
			}
			if !IsEquatable(concrete) {
				c.errorf(sp, "NOT_EQUATABLE", "泛型参数 %s=%s 不支持 == / != 比较（函数名片 fn 与句柄不可比较相等）", tp, concrete)
			}
		}
	}
	for tp := range fn.KeyParams {
		if concrete, ok := mapping[tp]; ok {
			if callerFn != nil {
				found := make(map[string]bool)
				collectTypeParamsInto(concrete, found, make(map[Type]bool))
				for name := range found {
					if callerFn.KeyParams == nil {
						callerFn.KeyParams = make(map[string]bool)
					}
					callerFn.KeyParams[name] = true
				}
			}
			if !IsMapKeyAllowed(concrete) {
				c.errorf(sp, "INVALID_MAP_KEY", "泛型参数 %s=%s 不能作为 map 键（禁止 float / fn / 句柄）", tp, concrete)
			}
		}
	}
	for tp := range fn.ErrParams {
		if concrete, ok := mapping[tp]; ok {
			if ctp, isTP := concrete.(*TypeParam); isTP {
				if callerFn != nil {
					if callerFn.ErrParams == nil {
						callerFn.ErrParams = make(map[string]bool)
					}
					callerFn.ErrParams[ctp.Name] = true
				}
			} else if !IsValidErrType(concrete) {
				c.errorf(sp, "INVALID_ERR_TYPE", "泛型参数 %s=%s 不能作为 T ! E 错误类型（禁止基本类型或匿名/函数类型）", tp, concrete)
			}
		}
	}
}

// convergeAndVerifyDeferred 在所有泛型函数体检查完成后，以不动点收敛泛型间传递约束并统一验证延迟实例化与第 3 阶赋值
func (c *Checker) convergeAndVerifyDeferred() {
	changed := true
	for changed {
		changed = false
		for _, inst := range c.deferredInsts {
			if inst.callerFn == nil {
				continue
			}
			for tp := range inst.calleeFn.EqParams {
				if concrete, ok := inst.mapping[tp]; ok {
					found := make(map[string]bool)
					collectTypeParamsInto(concrete, found, make(map[Type]bool))
					for name := range found {
						if !inst.callerFn.EqParams[name] {
							if inst.callerFn.EqParams == nil {
								inst.callerFn.EqParams = make(map[string]bool)
							}
							inst.callerFn.EqParams[name] = true
							changed = true
						}
					}
				}
			}
			for tp := range inst.calleeFn.KeyParams {
				if concrete, ok := inst.mapping[tp]; ok {
					found := make(map[string]bool)
					collectTypeParamsInto(concrete, found, make(map[Type]bool))
					for name := range found {
						if !inst.callerFn.KeyParams[name] {
							if inst.callerFn.KeyParams == nil {
								inst.callerFn.KeyParams = make(map[string]bool)
							}
							inst.callerFn.KeyParams[name] = true
							changed = true
						}
					}
				}
			}
			for tp := range inst.calleeFn.ErrParams {
				if concrete, ok := inst.mapping[tp]; ok {
					if ctp, isTP := concrete.(*TypeParam); isTP {
						if !inst.callerFn.ErrParams[ctp.Name] {
							if inst.callerFn.ErrParams == nil {
								inst.callerFn.ErrParams = make(map[string]bool)
							}
							inst.callerFn.ErrParams[ctp.Name] = true
							changed = true
						}
					}
				}
			}
		}
	}
	for _, inst := range c.deferredInsts {
		c.verifyGenericConstraintsNow(inst.callerFn, inst.calleeFn, inst.mapping, inst.span)
	}
	for _, chk := range c.deferredRank3 {
		if !TypesEqual(chk.expected, chk.actual) {
			c.errorf(chk.span, "TYPE_MISMATCH", "%s（泛型安全约束不兼容）", chk.msg)
		}
	}
	c.deferredInsts = nil
	c.deferredRank3 = nil
}

func (c *Checker) checkGenericInstExpr(scope *Scope, e *ast.GenericInstExpr, expected Type) Type {
	// 1. 泛型 data：area.name[T]
	if fe, ok := e.X.(*ast.FieldExpr); ok {
		if areaID, ok := fe.X.(*ast.IdentExpr); ok {
			if _, isLocal := scope.Lookup(areaID.Name); !isLocal {
				full := areaID.Name + "." + fe.Field
				u, exists, ambiguous := c.resolveUnitDetailed(full, e.Span)
				if ambiguous {
					return TypeInvalid
				}
				if exists && u.Kind == ast.UnitData {
					uid := u.ID()
					c.res.ExprUnits[e] = uid
					c.res.ExprUnits[fe] = uid
					dataTy := c.ensureDataChecked(uid, e.Span)
					if len(u.TypeParams) == 0 {
						c.errorf(e.Span, "NOT_GENERIC", "data %s 不是泛型静数据包", full)
						return dataTy
					}
					if len(e.TypeArgs) != len(u.TypeParams) {
						c.errorf(e.Span, "TYPE_ARG_COUNT_MISMATCH", "data %s 期望 %d 个类型参数，实际传入 %d 个", full, len(u.TypeParams), len(e.TypeArgs))
						return TypeInvalid
					}
					mapping := make(map[string]Type, len(u.TypeParams))
					resolved := make([]Type, len(u.TypeParams))
					for i, a := range e.TypeArgs {
						rt := c.resolveTypeExpr(a)
						mapping[u.TypeParams[i]] = rt
						resolved[i] = rt
					}
					inst := Substitute(dataTy, mapping)
					c.validateInstantiatedType(inst, e.Span)
					c.res.InstTypeArgs[e] = resolved
					return inst
				}
			}
		}
	}

	// 2. 泛型 pack / bridge / 第 3 阶 fn[T] 值：list.first[int] / picker[int]
	baseTy := c.checkExpr(scope, e.X, nil)
	if IsInvalid(baseTy) {
		return TypeInvalid
	}
	fn, isFn := baseTy.(*FnType)
	if !isFn || len(fn.TypeParams) == 0 {
		// 如果用户对 list / map / str 写了 xs[i]，明确报下标已移除
		switch baseTy.(type) {
		case *ListType, *MapType:
			c.errorf(e.Span, "INDEX_SYNTAX_REMOVED", "方括号 [...] 专用于泛型类型参数，已移除下标语法；请改用 list.at / list.get / map.get")
		default:
			if TypesEqual(baseTy, TypeStr) {
				c.errorf(e.Span, "INDEX_SYNTAX_REMOVED", "方括号 [...] 专用于泛型类型参数，已移除下标语法；字符串访问请改用 str.char_at")
			} else {
				c.errorf(e.Span, "NOT_GENERIC", "目标类型 %s 不是泛型函数，不能应用类型参数 [...]", baseTy)
			}
		}
		return TypeInvalid
	}
	if len(e.TypeArgs) != len(fn.TypeParams) {
		c.errorf(e.Span, "TYPE_ARG_COUNT_MISMATCH", "泛型函数期望 %d 个类型参数，实际传入 %d 个", len(fn.TypeParams), len(e.TypeArgs))
		return TypeInvalid
	}
	resolved := make([]Type, len(e.TypeArgs))
	mapping := make(map[string]Type, len(fn.TypeParams))
	for i, a := range e.TypeArgs {
		rt := c.resolveTypeExpr(a)
		resolved[i] = rt
		mapping[fn.TypeParams[i]] = rt
	}
	c.verifyGenericConstraints(fn, mapping, e.Span)
	inst := InstantiateFn(fn, resolved)
	c.validateInstantiatedType(inst.Return, e.Span)
	c.res.InstTypeArgs[e] = resolved
	if targetID, ok := c.directPackBridgeUnit(scope, e.X); ok {
		c.res.ExprUnits[e] = targetID
		return c.tryAdaptPackBridgeFn(scope, e, targetID, inst, expected, e.Span)
	}
	if len(fn.TypeParams) > 0 {
		rk := Rank3Key(fn)
		if rk != "" {
			c.res.Rank3Insts[rk] = append(c.res.Rank3Insts[rk], resolved)
		}
	}
	return inst
}

// checkEnumVariantRef 解析枚举变体表达式：area.Enum.Variant 或 area.Enum[T].Variant
func (c *Checker) checkEnumVariantRef(scope *Scope, e *ast.FieldExpr, expected Type) (Type, bool) {
	var areaName, enumName string
	var explicitTypeArgs []ast.TypeExpr
	switch base := e.X.(type) {
	case *ast.FieldExpr:
		if areaID, ok := base.X.(*ast.IdentExpr); ok {
			if _, isLocal := scope.Lookup(areaID.Name); !isLocal {
				areaName, enumName = areaID.Name, base.Field
			}
		}
	case *ast.GenericInstExpr:
		if inner, ok := base.X.(*ast.FieldExpr); ok {
			if areaID, ok := inner.X.(*ast.IdentExpr); ok {
				if _, isLocal := scope.Lookup(areaID.Name); !isLocal {
					areaName, enumName = areaID.Name, inner.Field
					explicitTypeArgs = base.TypeArgs
				}
			}
		}
	}
	if areaName == "" {
		return nil, false
	}

	fullType := areaName + "." + enumName
	typeU, found, ambig := c.resolveUnitDetailed(fullType, e.Span)
	if !found {
		if ambig {
			return TypeInvalid, true
		}
		return nil, false
	}
	if typeU.Kind != ast.UnitType {
		return nil, false
	}
	typeID := typeU.ID()
	c.ensureTypeResolved(typeID, e.Span)
	enumTmpl, ok := c.res.Types[typeID].(*EnumType)
	if !ok {
		return nil, false
	}
	c.res.ExprUnits[e] = typeID

	var enumTy *EnumType
	if len(explicitTypeArgs) > 0 {
		applied := c.applyTypeArgsToType(enumTmpl, typeID, explicitTypeArgs, e.Span)
		et, ok := applied.(*EnumType)
		if !ok {
			return TypeInvalid, true
		}
		enumTy = et
	} else if len(enumTmpl.TypeParams) > 0 {
		if expEnum, ok := expected.(*EnumType); ok && expEnum.UnitID() == typeID && len(expEnum.TypeArgs) == len(enumTmpl.TypeParams) {
			mapping := make(map[string]Type, len(enumTmpl.TypeParams))
			for i, name := range enumTmpl.TypeParams {
				mapping[name] = expEnum.TypeArgs[i]
			}
			enumTy = Substitute(enumTmpl, mapping).(*EnumType)
			c.validateInstantiatedType(enumTy, e.Span)
		} else {
			enumTy = enumTmpl
		}
	} else {
		enumTy = enumTmpl
	}

	v, exists := enumTy.VariantByName(e.Field)
	if !exists {
		c.errorf(e.Span, "UNKNOWN_VARIANT", "枚举 %s 不存在变体 %q", fullType, e.Field)
		return TypeInvalid, true
	}
	c.recordMemberRef(enumTy.UnitID(), v.Name, e.Span.Line, MemberConstruct)

	switch v.Kind {
	case ast.VariantUnit:
		if len(enumTy.TypeParams) > 0 && len(enumTy.TypeArgs) == 0 {
			c.errorf(e.Span, "GENERIC_EXPLICIT_TYPE_REQUIRED", "泛型枚举变体 %s.%s 缺少类型参数（请写作 %s[T].%s 或标注目标类型）", fullType, v.Name, fullType, v.Name)
			return TypeInvalid, true
		}
		return enumTy, true
	case ast.VariantTuple:
		// 1 数据变体构造器：当作 1 参函数供 CallExpr 调用（支持泛型自动推导，如 box.Maybe.Just(42)）
		var fnTP []string
		var retTy Type = enumTy
		if len(enumTy.TypeParams) > 0 && len(enumTy.TypeArgs) == 0 {
			fnTP = enumTy.TypeParams
			tpArgs := make([]Type, len(enumTy.TypeParams))
			for i, name := range enumTy.TypeParams {
				tpArgs[i] = &TypeParam{Name: name}
			}
			retTy = &EnumType{
				FullName:   enumTy.FullName,
				Area:       enumTy.Area,
				PackageID:  enumTy.PackageID,
				TypeParams: enumTy.TypeParams,
				TypeArgs:   tpArgs,
				Variants:   enumTy.Variants,
			}
		}
		fnVal := &FnType{
			TypeParams: fnTP,
			Params:     []ParamType{{Name: "val", Type: v.TupleType}},
			Return:     retTy,
		}
		return c.adaptGenericFnValue(e, fnVal, expected, e.Span), true
	case ast.VariantRecord:
		c.errorf(e.Span, "VARIANT_FIELDS_REQUIRED", "枚举记录变体 %s.%s 必须使用花括号初始化字段（例如 %s.%s { ... }）", fullType, v.Name, fullType, v.Name)
		return TypeInvalid, true
	}
	return TypeInvalid, true
}

func (c *Checker) checkFieldExpr(scope *Scope, e *ast.FieldExpr, expected Type) Type {
	// 1. 枚举变体：area.Enum.Variant 或 area.Enum[T].Variant
	if ty, handled := c.checkEnumVariantRef(scope, e, expected); handled {
		return ty
	}

	// 2. 全局单元引用：area.name（当 area 不是局部变量时）
	if areaID, ok := e.X.(*ast.IdentExpr); ok {
		if _, isLocal := scope.Lookup(areaID.Name); !isLocal {
			fullName := areaID.Name + "." + e.Field
			if fullName == "dado.manifest" {
				c.errorf(e.Span, "MANIFEST_IMPORT_FORBIDDEN", "项目根目录清单 dado.dado (dado.manifest) 仅由构建/工具期读取，禁止被业务代码导入或引用")
				return TypeInvalid
			}
			if u, exists, ambig := c.resolveUnitDetailed(fullName, e.Span); exists {
				uid := u.ID()
				c.res.ExprUnits[e] = uid
				if u.Area == "assert" && u.PackageID == loader.PkgStdlib && c.curU != nil && c.curU.Kind != ast.UnitTest && c.curU.Area != "assert" {
					c.errorf(e.Span, "ASSERT_OUTSIDE_TEST", "%s 仅允许在 test 测试包中使用", fullName)
				}
				if uid == stdlibID("assert.is_pure") {
					c.errorf(e.Span, "INVALID_ASSERT_IS_PURE", "assert.is_pure 是编译期纯度守卫，仅支持直接调用 assert.is_pure(area.name)，禁止作为普通函数值引用")
					return TypeInvalid
				}
				switch u.Kind {
				case ast.UnitApp:
					if c.curU == nil || c.curU.Kind != ast.UnitTest {
						c.errorf(e.Span, "APP_CALL_FORBIDDEN", "app 入口 %s 仅允许在 test 测试包中调用，%s 严禁反向引用或调用 app", fullName, c.curU.Kind)
						return TypeInvalid
					}
					return c.res.UnitSigs[uid]
				case ast.UnitPack, ast.UnitBridge:
					return c.tryAdaptPackBridgeFn(scope, e, uid, c.res.UnitSigs[uid], expected, e.Span)
				case ast.UnitData:
					dt := c.ensureDataChecked(uid, e.Span)
					if len(u.TypeParams) > 0 {
						// 若有期望类型上下文，尝试自动实例化泛型 data（如 let xs: list[int] = list.empty）
						if expected != nil {
							tpSet := makeTypeParamSet(u.TypeParams)
							mapping := make(map[string]Type)
							if UnifyGeneric(dt, expected, tpSet, mapping) && len(mapping) == len(u.TypeParams) {
								resolved := make([]Type, len(u.TypeParams))
								for i, name := range u.TypeParams {
									resolved[i] = mapping[name]
								}
								inst := Substitute(dt, mapping)
								c.validateInstantiatedType(inst, e.Span)
								c.res.InstTypeArgs[e] = resolved
								return inst
							}
						}
						c.errorf(e.Span, "GENERIC_EXPLICIT_TYPE_REQUIRED", "泛型 data %s 需要显式类型参数（例如 %s[int]）", fullName, fullName)
						return TypeInvalid
					}
					return dt
				case ast.UnitType:
					c.errorf(e.Span, "TYPE_AS_VALUE", "%s 是类型图纸，不能直接当作值使用", fullName)
					return TypeInvalid
				case ast.UnitTest:
					c.errorf(e.Span, "TEST_AS_VALUE", "%s 是测试包，不能被业务代码引用", fullName)
					return TypeInvalid
				}
			} else if ambig {
				return TypeInvalid
			}
			c.errorf(e.Span, "UNKNOWN_SYMBOL", "未找到全局单元 %s", fullName)
			return TypeInvalid
		}
	}

	// 3. 普通记录字段访问（含规矩 C 跨库 sealed 封条校验）
	objTy := c.checkExpr(scope, e.X, nil)
	if IsInvalid(objTy) {
		return TypeInvalid
	}
	rec, ok := objTy.(*RecordType)
	if !ok {
		c.errorf(e.Span, "NOT_A_RECORD", "类型 %s 不是记录类型，无法访问字段 %q", objTy, e.Field)
		return TypeInvalid
	}
	if rec.Sealed && c.curU != nil && (c.curU.Area != rec.Area || c.curU.PackageID != rec.PackageID) {
		c.errorf(e.Span, "SEALED_ACCESS", "类型 %s 为 sealed type，仅同库（%s）%s.* 领域可拆封内部字段 %q（当前位于 %s/%s.*）", rec.FullName, rec.PackageID, rec.Area, e.Field, c.curU.PackageID, c.curU.Area)
		return TypeInvalid
	}
	field, ok := rec.FieldByName(e.Field)
	if !ok {
		c.errorf(e.Span, "UNKNOWN_FIELD", "记录类型 %s 不存在字段 %q", rec, e.Field)
		return TypeInvalid
	}
	if rec.FullName != "" {
		role := MemberRead
		if c.mutLeafFieldExprs[e] {
			role = MemberWrite
		}
		c.recordMemberRef(rec.UnitID(), field.Name, e.Span.Line, role)
	}
	return c.adaptGenericFnValue(e, field.Type, expected, e.Span)
}

func (c *Checker) checkRecordLit(scope *Scope, e *ast.RecordLit, expected Type) Type {
	if len(e.Fields) >= 2 {
		vals := make([]ast.Expr, len(e.Fields))
		for i, f := range e.Fields {
			vals[i] = f.Value
		}
		c.checkMutExprSiblings(scope, vals...)
	}

	// 情况 1：枚举具名记录变体构造 area.Enum.Variant { ... } / area.Enum[T].Variant { ... }
	if e.Variant != "" && e.TypeName != nil {
		return c.checkVariantRecordLit(scope, e, expected)
	}

	// 情况 2：具名记录构造 area.Type { ... } / area.Type[T] { ... }
	if e.TypeName != nil {
		full := e.TypeName.FullName()
		typeU, found, ambig := c.resolveUnitDetailed(full, e.Span)
		if !found {
			if !ambig {
				c.errorf(e.Span, "UNKNOWN_TYPE", "未找到记录类型 %s", full)
			}
			return TypeInvalid
		}
		if typeU.Kind != ast.UnitType {
			c.errorf(e.Span, "NOT_A_RECORD", "%s 不是记录类型，不能使用记录字面量构造", full)
			return TypeInvalid
		}
		typeID := typeU.ID()
		c.ensureTypeResolved(typeID, e.Span)
		t, ok := c.res.Types[typeID]
		if !ok {
			c.errorf(e.Span, "UNKNOWN_TYPE", "未找到记录类型 %s", full)
			return TypeInvalid
		}
		recTmpl, ok := t.(*RecordType)
		if !ok {
			c.errorf(e.Span, "NOT_A_RECORD", "%s 不是记录类型，不能使用记录字面量构造", full)
			return TypeInvalid
		}
		c.res.ExprUnits[e] = typeID
		if recTmpl.Sealed && c.curU != nil && (c.curU.Area != recTmpl.Area || c.curU.PackageID != recTmpl.PackageID) {
			c.errorf(e.Span, "SEALED_ACCESS", "类型 %s 为 sealed type，仅同库（%s）%s.* 领域可构造实例（当前位于 %s/%s.*）", recTmpl.FullName, recTmpl.PackageID, recTmpl.Area, c.curU.PackageID, c.curU.Area)
		}

		var rec *RecordType
		if len(e.TypeName.TypeArgs) > 0 {
			applied := c.applyTypeArgsToType(recTmpl, typeID, e.TypeName.TypeArgs, e.Span)
			r, ok := applied.(*RecordType)
			if !ok {
				return TypeInvalid
			}
			rec = r
		} else if len(recTmpl.TypeParams) > 0 {
			// 自动从期望类型或字段实参推导泛型记录参数
			mapping := make(map[string]Type)
			tpSet := makeTypeParamSet(recTmpl.TypeParams)
			if expRec, ok := expected.(*RecordType); ok && expRec.UnitID() == typeID && len(expRec.TypeArgs) == len(recTmpl.TypeParams) {
				for i, name := range recTmpl.TypeParams {
					mapping[name] = expRec.TypeArgs[i]
				}
			}
			if len(mapping) < len(recTmpl.TypeParams) {
				fieldTypes := make([]Type, len(e.Fields))
				for i, f := range e.Fields {
					if spec, exists := recTmpl.FieldByName(f.Name); exists && !isContextDependentExpr(f.Value) {
						vt := c.checkExpr(scope, f.Value, nil)
						fieldTypes[i] = vt
						if !UnifyGeneric(spec.Type, vt, tpSet, mapping) {
							c.tryUnifyAdaptedArg(scope, f.Value, vt, spec.Type, tpSet, mapping)
						}
					}
				}
				for pass := 0; len(mapping) < len(recTmpl.TypeParams) && pass < len(e.Fields); pass++ {
					before := len(mapping)
					for i, f := range e.Fields {
						if fieldTypes[i] == nil {
							continue
						}
						if spec, exists := recTmpl.FieldByName(f.Name); exists {
							c.tryUnifyAdaptedArg(scope, f.Value, fieldTypes[i], spec.Type, tpSet, mapping)
						}
					}
					if len(mapping) == before {
						break
					}
				}
			}
			resolvedArgs := make([]Type, len(recTmpl.TypeParams))
			for i, name := range recTmpl.TypeParams {
				v, ok := mapping[name]
				if !ok || ContainsUnknown(v) {
					c.errorf(e.Span, "GENERIC_INFER_FAILED", "无法推导泛型记录 %s 的类型参数 %s，请显式写作 %s[...]", full, name, full)
					return TypeInvalid
				}
				resolvedArgs[i] = v
			}
			rec = c.instantiateTypeFromTemplate(typeID, resolvedArgs, make(map[string]Type), 0).(*RecordType)
			c.validateInstantiatedType(rec, e.Span)
		} else {
			rec = recTmpl
		}

		c.checkFieldsAgainstSpec(scope, rec.FullName, rec.Fields, e.Fields, e.Span)
		for _, f := range e.Fields {
			if _, exists := rec.FieldByName(f.Name); exists {
				c.recordMemberRef(rec.UnitID(), f.Name, f.Span.Line, MemberConstruct)
			}
		}
		return rec
	}

	// 情况 3：匿名记录 rec { ... }
	var expRec *RecordType
	if r, ok := expected.(*RecordType); ok && r.FullName == "" {
		expRec = r
	}
	anon := &RecordType{}
	seen := make(map[string]bool)
	for _, f := range e.Fields {
		if seen[f.Name] {
			c.errorf(f.Span, "DUPLICATE_FIELD", "匿名记录重复初始化字段 %q", f.Name)
			continue
		}
		seen[f.Name] = true
		var fieldExp Type
		if expRec != nil {
			if spec, ok := expRec.FieldByName(f.Name); ok {
				fieldExp = spec.Type
			}
		}
		vt := c.checkExpr(scope, f.Value, fieldExp)
		if fieldExp == nil {
			if fn, isFn := vt.(*FnType); isFn && len(fn.TypeParams) > 0 && c.isBareGenericUnitExpr(scope, f.Value) {
				c.errorf(exprSpan(f.Value, f.Span), "GENERIC_EXPLICIT_TYPE_REQUIRED", "泛型包名片放入匿名记录字段 %q 时必须显式实例化或标注第 3 阶 fn[T]", f.Name)
			}
		}
		anon.Fields = append(anon.Fields, FieldType{Name: f.Name, Type: vt})
	}
	return anon
}

func (c *Checker) checkVariantRecordLit(scope *Scope, e *ast.RecordLit, expected Type) Type {
	full := e.TypeName.FullName()
	typeU, found, ambig := c.resolveUnitDetailed(full, e.Span)
	if !found {
		if !ambig {
			c.errorf(e.Span, "UNKNOWN_TYPE", "未找到枚举类型 %s", full)
		}
		return TypeInvalid
	}
	if typeU.Kind != ast.UnitType {
		c.errorf(e.Span, "UNKNOWN_TYPE", "%s 不是枚举类型", full)
		return TypeInvalid
	}
	typeID := typeU.ID()
	c.ensureTypeResolved(typeID, e.Span)
	enumTmpl, ok := c.res.Types[typeID].(*EnumType)
	if !ok {
		c.errorf(e.Span, "UNKNOWN_TYPE", "未找到枚举类型 %s", full)
		return TypeInvalid
	}
	c.res.ExprUnits[e] = typeID

	var enumTy *EnumType
	if len(e.TypeName.TypeArgs) > 0 {
		applied := c.applyTypeArgsToType(enumTmpl, typeID, e.TypeName.TypeArgs, e.Span)
		et, ok := applied.(*EnumType)
		if !ok {
			return TypeInvalid
		}
		enumTy = et
	} else if len(enumTmpl.TypeParams) > 0 {
		mapping := make(map[string]Type)
		tpSet := makeTypeParamSet(enumTmpl.TypeParams)
		if expEnum, ok := expected.(*EnumType); ok && expEnum.UnitID() == typeID && len(expEnum.TypeArgs) == len(enumTmpl.TypeParams) {
			for i, name := range enumTmpl.TypeParams {
				mapping[name] = expEnum.TypeArgs[i]
			}
		}
		if len(mapping) < len(enumTmpl.TypeParams) {
			if vTmpl, exists := enumTmpl.VariantByName(e.Variant); exists && vTmpl.Kind == ast.VariantRecord {
				fieldTypes := make([]Type, len(e.Fields))
				for i, f := range e.Fields {
					if spec, ok := vTmpl.FieldByName(f.Name); ok && !isContextDependentExpr(f.Value) {
						vt := c.checkExpr(scope, f.Value, nil)
						fieldTypes[i] = vt
						if !UnifyGeneric(spec.Type, vt, tpSet, mapping) {
							c.tryUnifyAdaptedArg(scope, f.Value, vt, spec.Type, tpSet, mapping)
						}
					}
				}
				for pass := 0; len(mapping) < len(enumTmpl.TypeParams) && pass < len(e.Fields); pass++ {
					before := len(mapping)
					for i, f := range e.Fields {
						if fieldTypes[i] == nil {
							continue
						}
						if spec, ok := vTmpl.FieldByName(f.Name); ok {
							c.tryUnifyAdaptedArg(scope, f.Value, fieldTypes[i], spec.Type, tpSet, mapping)
						}
					}
					if len(mapping) == before {
						break
					}
				}
			}
		}
		resolvedArgs := make([]Type, len(enumTmpl.TypeParams))
		for i, name := range enumTmpl.TypeParams {
			v, ok := mapping[name]
			if !ok || ContainsUnknown(v) {
				c.errorf(e.Span, "GENERIC_INFER_FAILED", "无法推导泛型枚举 %s.%s 的类型参数 %s，请显式写作 %s[...].%s", full, e.Variant, name, full, e.Variant)
				return TypeInvalid
			}
			resolvedArgs[i] = v
		}
		enumTy = c.instantiateTypeFromTemplate(typeID, resolvedArgs, make(map[string]Type), 0).(*EnumType)
		c.validateInstantiatedType(enumTy, e.Span)
	} else {
		enumTy = enumTmpl
	}

	v, exists := enumTy.VariantByName(e.Variant)
	if !exists {
		c.errorf(e.Span, "UNKNOWN_VARIANT", "枚举 %s 不存在变体 %q", full, e.Variant)
		return TypeInvalid
	}
	c.recordMemberRef(enumTy.UnitID(), v.Name, e.Span.Line, MemberConstruct)
	if v.Kind != ast.VariantRecord {
		c.errorf(e.Span, "VARIANT_KIND_MISMATCH", "枚举变体 %s.%s 不是具名字段变体，不能使用 { ... } 构造", full, e.Variant)
		return TypeInvalid
	}
	c.checkFieldsAgainstSpec(scope, full+"."+e.Variant, v.Fields, e.Fields, e.Span)
	return enumTy
}

func (c *Checker) checkFieldsAgainstSpec(scope *Scope, label string, specs []FieldType, inits []ast.RecordFieldInit, sp token.Span) {
	specMap := make(map[string]Type, len(specs))
	for _, s := range specs {
		specMap[s.Name] = s.Type
	}
	provided := make(map[string]bool)
	for _, f := range inits {
		if provided[f.Name] {
			c.errorf(f.Span, "DUPLICATE_FIELD", "%s 重复初始化字段 %q", label, f.Name)
			continue
		}
		provided[f.Name] = true
		specTy, exists := specMap[f.Name]
		if !exists {
			c.errorf(f.Span, "UNKNOWN_FIELD", "%s 不存在字段 %q", label, f.Name)
			c.checkExpr(scope, f.Value, nil)
			continue
		}
		vt := c.checkExpr(scope, f.Value, specTy)
		c.checkAssignableWithRank3(specTy, vt, exprSpan(f.Value, f.Span), fmt.Sprintf("%s 字段 %q 期望 %s，实际得到 %s", label, f.Name, specTy, vt))
	}
	for _, s := range specs {
		if !provided[s.Name] {
			c.errorf(sp, "MISSING_FIELD", "构造 %s 缺少必需字段 %q", label, s.Name)
		}
	}
}

func (c *Checker) checkListLit(scope *Scope, e *ast.ListLit, expected Type) Type {
	if len(e.Elems) >= 2 {
		c.checkMutExprSiblings(scope, e.Elems...)
	}
	var elemTy Type
	explicitElem := false
	if e.ElemType != nil {
		elemTy = c.resolveTypeExpr(e.ElemType)
		explicitElem = true
	} else if lt, ok := expected.(*ListType); ok {
		elemTy = lt.Elem
		explicitElem = true
	}
	for _, el := range e.Elems {
		et := c.checkExpr(scope, el, elemTy)
		if !explicitElem {
			if fn, isFn := et.(*FnType); isFn && len(fn.TypeParams) > 0 && c.isBareGenericUnitExpr(scope, el) {
				c.errorf(exprSpan(el, e.Span), "GENERIC_EXPLICIT_TYPE_REQUIRED", "未标注元素类型的 list 中禁止直接放入未实例化的泛型包名片 %s（不靠猜泛化推导）", fn)
			}
		}
		if elemTy == nil {
			elemTy = et
		} else {
			if merged, ok := UnifyBranchTypes(elemTy, et); ok && !explicitElem {
				elemTy = merged
			} else {
				c.checkAssignableWithRank3(elemTy, et, exprSpan(el, e.Span), fmt.Sprintf("列表元素类型期望 %s，实际得到 %s", elemTy, et))
			}
		}
	}
	if elemTy == nil {
		c.errorf(e.Span, "EMPTY_CONTAINER_NEEDS_TYPE", "空列表无法从上下文推导元素类型，请显式补明类型（例如 list[int] {}）")
		return TypeInvalid
	}
	return &ListType{Elem: elemTy}
}

func (c *Checker) checkMapLit(scope *Scope, e *ast.MapLit, expected Type) Type {
	if len(e.Entries) > 0 {
		siblings := make([]ast.Expr, 0, len(e.Entries)*2)
		for _, en := range e.Entries {
			siblings = append(siblings, en.Key, en.Value)
		}
		c.checkMutExprSiblings(scope, siblings...)
	}
	var kTy, vTy Type
	explicitVal := false
	if e.KeyType != nil {
		kTy = c.resolveTypeExpr(e.KeyType)
	} else if mt, ok := expected.(*MapType); ok {
		kTy = mt.Key
	}
	if e.ValType != nil {
		vTy = c.resolveTypeExpr(e.ValType)
		explicitVal = true
	} else if mt, ok := expected.(*MapType); ok {
		vTy = mt.Val
		explicitVal = true
	}
	for _, entry := range e.Entries {
		ek := c.checkExpr(scope, entry.Key, kTy)
		ev := c.checkExpr(scope, entry.Value, vTy)
		if !explicitVal {
			if fn, isFn := ev.(*FnType); isFn && len(fn.TypeParams) > 0 && c.isBareGenericUnitExpr(scope, entry.Value) {
				c.errorf(exprSpan(entry.Value, e.Span), "GENERIC_EXPLICIT_TYPE_REQUIRED", "未标注值类型的 map 中禁止直接放入未实例化的泛型包名片 %s", fn)
			}
		}
		if kTy == nil {
			kTy = ek
		} else if !TypesEqual(kTy, ek) {
			ks, eks := FormatMismatchPair(kTy, ek)
			c.errorf(exprSpan(entry.Key, e.Span), "TYPE_MISMATCH", "map 键类型期望 %s，实际得到 %s", ks, eks)
		}
		if vTy == nil {
			vTy = ev
		} else if merged, ok := UnifyBranchTypes(vTy, ev); ok && !explicitVal {
			vTy = merged
		} else {
			c.checkAssignableWithRank3(vTy, ev, exprSpan(entry.Value, e.Span), fmt.Sprintf("map 值类型期望 %s，实际得到 %s", vTy, ev))
		}
	}
	if kTy == nil || vTy == nil {
		c.errorf(e.Span, "EMPTY_CONTAINER_NEEDS_TYPE", "空字典无法从上下文推导键值类型，请显式补明类型（例如 map[str, int] {}）")
		return TypeInvalid
	}
	foundTP := make(map[string]bool)
	collectTypeParamsInto(kTy, foundTP, make(map[Type]bool))
	for name := range foundTP {
		c.recordParamConstraint(name, "key")
	}
	if !IsMapKeyAllowed(kTy) {
		c.errorf(e.Span, "INVALID_MAP_KEY", "类型 %s 不能作为 map 键（禁止 float / fn / 句柄）", kTy)
	}
	return &MapType{Key: kTy, Val: vTy}
}

func (c *Checker) checkFnLit(parent *Scope, e *ast.FnLit) Type {
	for _, p := range e.Params {
		if p.Default != nil || p.IsAuto {
			c.errorf(p.Span, "FN_LIT_DEFAULT_FORBIDDEN", "匿名函数 fn(...) 不支持声明默认参数或 = auto（参数 %q）", p.Name)
		}
	}
	ft := c.buildFnType(nil, e.Params, e.ReturnType)
	if c.inData {
		// data 静数据包中的纯 fn(...) 延后至 Pass 1f（所有 type defaults 登记完成后）再校验函数体
		tpCopy := make(map[string]bool, len(c.typeParams))
		for k, v := range c.typeParams {
			tpCopy[k] = v
		}
		c.deferredDataFns = append(c.deferredDataFns, deferredDataFn{
			unit:       c.curU,
			lit:        e,
			ft:         ft,
			typeParams: tpCopy,
		})
		return ft
	}
	fnScope := NewScope(parent, true)
	for i, p := range e.Params {
		fnScope.Define(&Binding{Name: p.Name, Type: ft.Params[i].Type, Mut: p.Mut})
	}
	prevRet, prevLoop, prevData, prevDef, prevTest := c.curRet, c.inLoop, c.inData, c.inDefault, c.inTest
	c.curRet = ft.Return
	c.inLoop = false
	c.inData = false
	c.inDefault = false
	c.inTest = false
	bodyTy := c.checkBlock(fnScope, e.Body, ft.Return)
	if !blockAlwaysReturns(e.Body) {
		c.checkAssignableWithRank3(ft.Return, bodyTy, exprSpan(e.Body, e.Span), fmt.Sprintf("匿名函数返回类型期望 %s，实际得到 %s", ft.Return, bodyTy))
	}
	c.curRet, c.inLoop, c.inData, c.inDefault, c.inTest = prevRet, prevLoop, prevData, prevDef, prevTest
	return ft
}

func (c *Checker) checkPipeExpr(scope *Scope, e *ast.PipeExpr, expected Type) Type {
	leftTy := c.checkExpr(scope, e.Left, nil)
	switch r := e.Right.(type) {
	case *ast.CallExpr:
		return c.checkCallExpr(scope, r, &pipedArg{expr: e.Left, ty: leftTy}, expected, r)
	default:
		synthetic := &ast.CallExpr{
			Callee: r,
			Args:   nil,
			Span:   e.Span,
		}
		return c.checkCallExpr(scope, synthetic, &pipedArg{expr: e.Left, ty: leftTy}, expected, e)
	}
}

type pipedArg struct {
	expr ast.Expr
	ty   Type
}

func isContextDependentExpr(e ast.Expr) bool {
	switch x := e.(type) {
	case *ast.NoneLit, *ast.OkExpr, *ast.ErrExpr:
		return true
	case *ast.ListLit:
		return x.ElemType == nil && len(x.Elems) == 0
	case *ast.MapLit:
		return x.KeyType == nil && len(x.Entries) == 0
	}
	return false
}

func (c *Checker) checkCallExpr(scope *Scope, e *ast.CallExpr, piped *pipedArg, expected Type, callNode ast.Expr) Type {
	// 规范 6.2：test 纯度守卫 assert.is_pure(area.name) 支持直接校验任意 pack/bridge/app/data（含泛型包）
	if fe, ok := e.Callee.(*ast.FieldExpr); ok {
		if id, ok := fe.X.(*ast.IdentExpr); ok && id.Name == "assert" && fe.Field == "is_pure" {
			if _, isLocal := scope.Lookup("assert"); !isLocal {
				return c.checkAssertIsPure(scope, e, piped, callNode)
			}
		}
	}
	calleeTy := c.checkExpr(scope, e.Callee, nil)
	if IsInvalid(calleeTy) {
		for i := range e.Args {
			if e.Args[i].Mut {
				c.checkMutArgExpr(scope, &e.Args[i], nil)
			} else {
				c.checkExpr(scope, e.Args[i].Value, nil)
			}
		}
		return TypeInvalid
	}
	fnTy, ok := calleeTy.(*FnType)
	if !ok {
		c.errorf(e.Span, "NOT_CALLABLE", "类型 %s 不是可调用包或函数", calleeTy)
		return TypeInvalid
	}

	return c.checkCallArgsAgainstSig(scope, e.Callee, fnTy, e.Args, piped, expected, e.Span, callNode)
}

func (c *Checker) checkAssertIsPure(scope *Scope, e *ast.CallExpr, piped *pipedArg, callNode ast.Expr) Type {
	if c.curU == nil || (c.curU.Kind != ast.UnitTest && c.curU.Area != "assert") {
		c.errorf(e.Span, "ASSERT_OUTSIDE_TEST", "assert.is_pure 仅允许在 test 测试包中使用")
		return TypeUnit
	}
	var targetExpr ast.Expr
	if piped != nil && len(e.Args) == 0 {
		targetExpr = piped.expr
	} else if piped == nil && len(e.Args) == 1 {
		if e.Args[0].Name != "" && e.Args[0].Name != "target" {
			c.errorf(e.Args[0].Span, "UNKNOWN_PARAM", "assert.is_pure 不存在参数 %q（期望 target）", e.Args[0].Name)
			return TypeUnit
		}
		targetExpr = e.Args[0].Value
	} else {
		c.errorf(e.Span, "INVALID_ASSERT_IS_PURE", "assert.is_pure 必须且只能传入 1 个全局单元名（例如 assert.is_pure(billing.calc_discount)）")
		return TypeUnit
	}
	fe, ok := targetExpr.(*ast.FieldExpr)
	if !ok {
		c.errorf(exprSpan(targetExpr, e.Span), "INVALID_ASSERT_IS_PURE", "assert.is_pure 参数必须是全局单元引用 area.name")
		return TypeUnit
	}
	id, ok := fe.X.(*ast.IdentExpr)
	if !ok {
		c.errorf(exprSpan(targetExpr, e.Span), "INVALID_ASSERT_IS_PURE", "assert.is_pure 参数必须是全局单元引用 area.name")
		return TypeUnit
	}
	if _, isLocal := scope.Lookup(id.Name); isLocal {
		c.errorf(exprSpan(targetExpr, e.Span), "INVALID_ASSERT_IS_PURE", "assert.is_pure 参数必须是全局单元引用 area.name，不能是局部变量 %q", id.Name)
		return TypeUnit
	}
	full := id.Name + "." + fe.Field
	u, exists, ambig := c.resolveUnitDetailed(full, exprSpan(targetExpr, e.Span))
	if !exists {
		if !ambig {
			c.errorf(exprSpan(targetExpr, e.Span), "UNKNOWN_SYMBOL", "assert.is_pure 目标 %s 不是已定义的 pack / bridge / app / data 单元", full)
		}
		return TypeUnit
	}
	if u.Kind != ast.UnitPack && u.Kind != ast.UnitBridge && u.Kind != ast.UnitApp && u.Kind != ast.UnitData {
		c.errorf(exprSpan(targetExpr, e.Span), "UNKNOWN_SYMBOL", "assert.is_pure 目标 %s 不是已定义的 pack / bridge / app / data 单元", full)
		return TypeUnit
	}
	if callNode != nil {
		c.res.PureCheckTargets[callNode] = u.ID()
	}
	return TypeUnit
}

func (c *Checker) checkCallArgsAgainstSig(scope *Scope, callee ast.Expr, fnTy *FnType, args []ast.CallArg, piped *pipedArg, expected Type, callSpan token.Span, callNode ast.Expr) Type {
	// 1. 静态 mut 互斥检查（覆盖 callee、写-写、写-读、嵌套子表达式重叠）
	c.checkMutCallArgs(scope, callee, args, piped)

	paramCount := len(fnTy.Params)
	totalArgs := len(args)
	if piped != nil {
		totalArgs++
	}

	// 2. 规范 1.3：2+ 实参强制命名；1 实参或单独 |> 绑定第 1 形参
	if totalArgs >= 2 {
		var pNames []string
		for _, p := range fnTy.Params {
			if p.Name != "" {
				pNames = append(pNames, p.Name)
			}
		}
		hint := ""
		if len(pNames) > 0 {
			hint = fmt.Sprintf("；期望形参名: %s", strings.Join(pNames, ", "))
		}
		for _, a := range args {
			if a.Name == "" {
				c.errorf(a.Span, "NAMED_ARG_REQUIRED", "传入 2 个及以上实参时必须全部命名传参（例如 name: value%s）", hint)
			}
		}
	}

	// 3. 将所有实参映射到形参索引
	type boundArg struct {
		pIdx  int
		arg   *ast.CallArg
		piped *pipedArg
	}
	supplied := make(map[int]bool)
	var bindings []boundArg

	if piped != nil {
		if paramCount == 0 {
			c.errorf(callSpan, "PIPE_NO_SLOT", "目标函数无形参，无法接收 |> 左侧值")
		} else {
			supplied[0] = true
			if fnTy.Params[0].Mut {
				c.errorf(callSpan, "MUT_REQUIRED", "管道 |> 不能隐式绑定到 mut 形参 %q", fnTy.Params[0].Name)
			}
			bindings = append(bindings, boundArg{pIdx: 0, piped: piped})
		}
	}

	for i := range args {
		a := &args[i]
		pIdx := -1
		if a.Name != "" {
			for idx, p := range fnTy.Params {
				if p.Name == a.Name {
					pIdx = idx
					break
				}
			}
			if pIdx < 0 {
				// 1 参 FnType 允许别名参数名，如果只有一个形参且未命名/别名为 1 参调用
				if paramCount == 1 && totalArgs == 1 && fnTy.Params[0].Name == "" {
					pIdx = 0
				} else {
					c.errorf(a.Span, "UNKNOWN_PARAM", "函数不存在名为 %q 的参数", a.Name)
					if a.Mut {
						c.checkMutArgExpr(scope, a, nil)
					} else {
						c.checkExpr(scope, a.Value, nil)
					}
					continue
				}
			}
		} else {
			if i >= paramCount {
				c.errorf(a.Span, "TOO_MANY_ARGS", "参数过多：期望最多 %d 个参数", paramCount)
				if a.Mut {
					c.checkMutArgExpr(scope, a, nil)
				} else {
					c.checkExpr(scope, a.Value, nil)
				}
				continue
			}
			pIdx = i
		}
		if supplied[pIdx] {
			c.errorf(a.Span, "DUPLICATE_ARG", "参数 %q 被重复传入", fnTy.Params[pIdx].Name)
		}
		supplied[pIdx] = true

		pSpec := fnTy.Params[pIdx]
		if pSpec.Mut && !a.Mut {
			c.errorf(a.Span, "MUT_REQUIRED", "参数 %q 声明为 mut，调用点必须显式标出 mut", pSpec.Name)
		}
		if !pSpec.Mut && a.Mut {
			c.errorf(a.Span, "UNEXPECTED_MUT", "参数 %q 未声明为 mut，调用点不能加 mut", pSpec.Name)
		}
		bindings = append(bindings, boundArg{pIdx: pIdx, arg: a})
	}

	// 4. 若是泛型函数调用，两遍自动推导 TypeParams
	activeSig := fnTy
	if len(fnTy.TypeParams) > 0 {
		tpSet := makeTypeParamSet(fnTy.TypeParams)
		mapping := make(map[string]Type)

		// 第 1 遍：从非上下文依赖实参（含 piped）推导泛型参数（不向内层透传当前尚未解出的 TypeParam）
		checkedEarly := make(map[int]Type)
		for idx, b := range bindings {
			pSpec := fnTy.Params[b.pIdx]
			if b.piped != nil {
				if !UnifyGeneric(pSpec.Type, b.piped.ty, tpSet, mapping) {
					c.tryUnifyAdaptedArg(scope, b.piped.expr, b.piped.ty, pSpec.Type, tpSet, mapping)
				}
			} else if !isContextDependentExpr(b.arg.Value) {
				hint := Substitute(pSpec.Type, mapping)
				if containsAnyTypeParam(hint, tpSet) {
					hint = nil
				}
				vt := c.checkMutArgExpr(scope, b.arg, hint)
				checkedEarly[idx] = vt
				if !UnifyGeneric(pSpec.Type, vt, tpSet, mapping) {
					c.tryUnifyAdaptedArg(scope, b.arg.Value, vt, pSpec.Type, tpSet, mapping)
				}
			}
		}
		// 逆序具名参数回退轮：其他参数绑定完后，补跑直引 pack/bridge 的 AdaptedFn 泛型推导（如 list.map(f: list.sort, items: ...)）
		for pass := 0; len(mapping) < len(fnTy.TypeParams) && pass < len(bindings); pass++ {
			before := len(mapping)
			for idx, b := range bindings {
				pSpec := fnTy.Params[b.pIdx]
				if b.piped != nil {
					c.tryUnifyAdaptedArg(scope, b.piped.expr, b.piped.ty, pSpec.Type, tpSet, mapping)
				} else if vt, ok := checkedEarly[idx]; ok {
					c.tryUnifyAdaptedArg(scope, b.arg.Value, vt, pSpec.Type, tpSet, mapping)
				}
			}
			if len(mapping) == before {
				break
			}
		}
		// 若有外部 expected 返回类型，仅用它补全实参未能推导出的剩余类型参数
		if expected != nil {
			UnifyGeneric(fnTy.Return, expected, tpSet, mapping)
		}
		// 第 2 遍：用已推导出的类型检查依赖上下文的实参（如 none / list {} / ok(x)）
		for idx, b := range bindings {
			if b.piped != nil {
				continue
			}
			if _, done := checkedEarly[idx]; done {
				continue
			}
			hint := Substitute(fnTy.Params[b.pIdx].Type, mapping)
			if containsAnyTypeParam(hint, tpSet) {
				hint = nil
			}
			vt := c.checkMutArgExpr(scope, b.arg, hint)
			checkedEarly[idx] = vt
			UnifyGeneric(fnTy.Params[b.pIdx].Type, vt, tpSet, mapping)
		}

		typeArgs := make([]Type, len(fnTy.TypeParams))
		allBound := true
		for i, name := range fnTy.TypeParams {
			concrete, ok := mapping[name]
			if !ok || ContainsUnknown(concrete) {
				c.errorf(callSpan, "GENERIC_INFER_FAILED", "无法自动推导泛型参数 %s，请显式填入类型实参（例如 f[...]）", name)
				allBound = false
				typeArgs[i] = TypeInvalid
			} else {
				typeArgs[i] = concrete
			}
		}
		if allBound {
			c.verifyGenericConstraints(fnTy, mapping, callSpan)
			if callNode != nil {
				c.res.CallTypeArgs[callNode] = typeArgs
			}
			if _, isDirect := c.directPackBridgeUnit(scope, callee); !isDirect {
				if rk := Rank3Key(fnTy); rk != "" {
					c.res.Rank3Insts[rk] = append(c.res.Rank3Insts[rk], typeArgs)
				}
			}
		}
		activeSig = InstantiateFn(fnTy, typeArgs)
		if allBound {
			c.validateInstantiatedType(activeSig.Return, callSpan)
		}

		// 最终校验每个实参与实例化后的形参严格匹配
		for idx, b := range bindings {
			pSpec := activeSig.Params[b.pIdx]
			var vt Type
			var sp token.Span
			if b.piped != nil {
				vt = b.piped.ty
				sp = exprSpan(b.piped.expr, callSpan)
				if allBound && !IsInvalid(vt) {
					if _, isExpFn := pSpec.Type.(*FnType); isExpFn {
						if _, isDirect := c.directPackBridgeUnit(scope, b.piped.expr); isDirect && !TypesEqual(pSpec.Type, vt) {
							vt = c.checkExpr(scope, b.piped.expr, pSpec.Type)
						}
					}
				}
			} else {
				vt = checkedEarly[idx]
				sp = exprSpan(b.arg.Value, b.arg.Span)
				if allBound && !IsInvalid(vt) {
					if _, isExpFn := pSpec.Type.(*FnType); isExpFn {
						if _, isDirect := c.directPackBridgeUnit(scope, b.arg.Value); isDirect && !TypesEqual(pSpec.Type, vt) {
							vt = c.checkExpr(scope, b.arg.Value, pSpec.Type)
						}
					}
				}
			}
			c.checkAssignableWithRank3(pSpec.Type, vt, sp, fmt.Sprintf("参数 %q 期望 %s，实际得到 %s", pSpec.Name, pSpec.Type, vt))
		}
	} else {
		// 非泛型函数：直接带期望类型检查每个实参
		for _, b := range bindings {
			pSpec := activeSig.Params[b.pIdx]
			if b.piped != nil {
				vt := b.piped.ty
				if !IsInvalid(vt) {
					if _, isExpFn := pSpec.Type.(*FnType); isExpFn {
						if _, isDirect := c.directPackBridgeUnit(scope, b.piped.expr); isDirect && !TypesEqual(pSpec.Type, vt) {
							vt = c.checkExpr(scope, b.piped.expr, pSpec.Type)
						}
					}
				}
				c.checkAssignableWithRank3(pSpec.Type, vt, exprSpan(b.piped.expr, callSpan), fmt.Sprintf("管道 |> 注入第 1 参数 %q 期望 %s，实际得到 %s", pSpec.Name, pSpec.Type, vt))
			} else {
				vt := c.checkMutArgExpr(scope, b.arg, pSpec.Type)
				c.checkAssignableWithRank3(pSpec.Type, vt, exprSpan(b.arg.Value, b.arg.Span), fmt.Sprintf("参数 %q 期望 %s，实际得到 %s", pSpec.Name, pSpec.Type, vt))
			}
		}
	}

	// 5. 校验所有必填参数均已提供，并为省略的 = auto 参数自动配对转接头
	for i, p := range activeSig.Params {
		if supplied[i] {
			continue
		}
		if p.IsAuto {
			resolved := c.resolveAutoParam(scope, p.Name, p.Type, callSpan)
			if resolved != nil && callNode != nil {
				if c.res.AutoArgs[callNode] == nil {
					c.res.AutoArgs[callNode] = make(map[string]*ResolvedAutoArg)
				}
				c.res.AutoArgs[callNode][p.Name] = resolved
				if c.curU != nil {
					c.res.UnitAutoRefs[c.curU.ID()] = append(c.res.UnitAutoRefs[c.curU.ID()], resolved)
				}
			}
			continue
		}
		if !p.HasDefault {
			c.errorf(callSpan, "MISSING_ARG", "缺少必填参数 %q (%s)", p.Name, p.Type)
		}
	}
	return activeSig.Return
}

func (c *Checker) checkBinaryExpr(scope *Scope, e *ast.BinaryExpr) Type {
	c.checkMutExprSiblings(scope, e.Left, e.Right)
	switch e.Op {
	case token.COALESCE:
		lt := c.checkExpr(scope, e.Left, nil)
		if IsInvalid(lt) {
			return c.checkExpr(scope, e.Right, nil)
		}
		opt, ok := lt.(*OptType)
		if !ok {
			c.errorf(e.Span, "TYPE_MISMATCH", "空合并 ?? 左侧必须为 T? 可选类型，实际得到 %s", lt)
			return c.checkExpr(scope, e.Right, nil)
		}
		rt := c.checkExpr(scope, e.Right, opt.Inner)
		c.checkAssignableWithRank3(opt.Inner, rt, exprSpan(e.Right, e.Span), fmt.Sprintf("?? 右侧兜底值期望 %s，实际得到 %s", opt.Inner, rt))
		if IsUnknown(opt.Inner) {
			return rt
		}
		return opt.Inner
	case token.AND, token.OR:
		lt := c.checkExpr(scope, e.Left, TypeBool)
		rt := c.checkExpr(scope, e.Right, TypeBool)
		if !IsAssignable(TypeBool, lt) || !IsAssignable(TypeBool, rt) {
			c.errorf(e.Span, "TYPE_MISMATCH", "逻辑运算 %s 两端必须均为 bool，实际得到 %s 和 %s", e.Op, lt, rt)
		}
		return TypeBool
	case token.EQ, token.NE:
		lt := c.checkExpr(scope, e.Left, nil)
		rt := c.checkExpr(scope, e.Right, lt)
		if !IsAssignable(lt, rt) && !IsAssignable(rt, lt) {
			ls, rs := FormatMismatchPair(lt, rt)
			c.errorf(e.Span, "TYPE_MISMATCH", "比较运算 %s 禁止跨类型比较：%s 与 %s", e.Op, ls, rs)
		} else {
			c.recordOrCheckEquatable(lt, e.Span, e.Op)
		}
		return TypeBool
	case token.LT, token.LE, token.GT, token.GE:
		lt := c.checkExpr(scope, e.Left, nil)
		rt := c.checkExpr(scope, e.Right, lt)
		if !TypesEqual(lt, rt) || (!TypesEqual(lt, TypeInt) && !TypesEqual(lt, TypeFloat) && !TypesEqual(lt, TypeStr)) {
			c.errorf(e.Span, "TYPE_MISMATCH", "大小比较 %s 要求两端同为 int / float / str，实际得到 %s 和 %s", e.Op, lt, rt)
		}
		return TypeBool
	case token.PLUS:
		lt := c.checkExpr(scope, e.Left, nil)
		rt := c.checkExpr(scope, e.Right, lt)
		if !TypesEqual(lt, rt) || (!TypesEqual(lt, TypeInt) && !TypesEqual(lt, TypeFloat) && !TypesEqual(lt, TypeStr)) {
			c.errorf(e.Span, "TYPE_MISMATCH", "加法/拼接 + 要求两端同为 int / float / str（零隐式转换），实际得到 %s 和 %s", lt, rt)
			return TypeInvalid
		}
		return lt
	case token.MINUS, token.STAR, token.SLASH:
		lt := c.checkExpr(scope, e.Left, nil)
		rt := c.checkExpr(scope, e.Right, lt)
		if !TypesEqual(lt, rt) || (!TypesEqual(lt, TypeInt) && !TypesEqual(lt, TypeFloat)) {
			c.errorf(e.Span, "TYPE_MISMATCH", "算术运算 %s 要求两端同为 int 或 float（零隐式转换），实际得到 %s 和 %s", e.Op, lt, rt)
			return TypeInvalid
		}
		return lt
	case token.PERCENT:
		lt := c.checkExpr(scope, e.Left, TypeInt)
		rt := c.checkExpr(scope, e.Right, TypeInt)
		if !TypesEqual(lt, TypeInt) || !TypesEqual(rt, TypeInt) {
			c.errorf(e.Span, "TYPE_MISMATCH", "取模 %% 要求两端均为 int，实际得到 %s 和 %s", lt, rt)
			return TypeInt
		}
		return TypeInt
	default:
		return TypeInvalid
	}
}

func (c *Checker) recordOrCheckEquatable(t Type, sp token.Span, op token.Kind) {
	if !IsEquatable(t) {
		c.errorf(sp, "NOT_EQUATABLE", "禁止对类型 %s 做 %s 比较（函数名片 fn 与句柄不可比较相等）", t, op)
		return
	}
	found := make(map[string]bool)
	collectTypeParamsInto(t, found, make(map[Type]bool))
	for name := range found {
		c.recordParamConstraint(name, "eq")
	}
}

func containsAnyTypeParam(t Type, tpSet map[string]bool) bool {
	if t == nil || len(tpSet) == 0 {
		return false
	}
	found := make(map[string]bool)
	collectTypeParamsInto(t, found, make(map[Type]bool))
	for k := range found {
		if tpSet[k] {
			return true
		}
	}
	return false
}

func collectTypeParamsInto(t Type, dst map[string]bool, seen map[Type]bool) {
	if t == nil || seen[t] {
		return
	}
	seen[t] = true
	switch x := t.(type) {
	case *TypeParam:
		dst[x.Name] = true
	case *ListType:
		collectTypeParamsInto(x.Elem, dst, seen)
	case *MapType:
		collectTypeParamsInto(x.Key, dst, seen)
		collectTypeParamsInto(x.Val, dst, seen)
	case *OptType:
		collectTypeParamsInto(x.Inner, dst, seen)
	case *ResType:
		collectTypeParamsInto(x.Ok, dst, seen)
		collectTypeParamsInto(x.Err, dst, seen)
	case *RecordType:
		for _, a := range x.TypeArgs {
			collectTypeParamsInto(a, dst, seen)
		}
		for _, f := range x.Fields {
			collectTypeParamsInto(f.Type, dst, seen)
		}
	case *EnumType:
		for _, a := range x.TypeArgs {
			collectTypeParamsInto(a, dst, seen)
		}
		for _, v := range x.Variants {
			if v.Kind == ast.VariantTuple {
				collectTypeParamsInto(v.TupleType, dst, seen)
			}
			for _, f := range v.Fields {
				collectTypeParamsInto(f.Type, dst, seen)
			}
		}
	case *FnType:
		for _, p := range x.Params {
			collectTypeParamsInto(p.Type, dst, seen)
		}
		collectTypeParamsInto(x.Return, dst, seen)
	}
}

func (c *Checker) checkTryExpr(scope *Scope, e *ast.TryExpr) Type {
	xt := c.checkExpr(scope, e.X, nil)
	if IsInvalid(xt) {
		return TypeInvalid
	}
	res, ok := xt.(*ResType)
	if !ok {
		c.errorf(e.Span, "TRY_NON_RESULT", "? 只能用于 T! / T ! E 失败类型，实际得到 %s", xt)
		return TypeInvalid
	}
	if c.inDefault {
		c.errorf(e.Span, "TRY_IN_DEFAULT_FORBIDDEN", "禁止在形参默认值顶层表达式中使用 ?（如需失败传播请放入匿名函数体内）")
		return res.Ok
	}
	if c.inTest && c.curRet == nil {
		return res.Ok
	}
	outerRes, ok := c.curRet.(*ResType)
	if !ok {
		c.errorf(e.Span, "TRY_IN_NON_FALLIBLE", "当前函数返回类型 %s 不含失败通道（T!），不能使用 ? 向上传播", c.curRet)
		return res.Ok
	}
	if !TypesEqual(res.Err, outerRes.Err) && !IsCoreFail(outerRes.Err) {
		c.errorf(e.Span, "TRY_ERR_MISMATCH", "? 传播的错误类型 %s 与外层返回错误类型 %s 不兼容（不同领域错误间不隐式互转）", res.Err, outerRes.Err)
	}
	return res.Ok
}

func (c *Checker) checkIfExpr(scope *Scope, e *ast.IfExpr, expected Type) Type {
	ct := c.checkExpr(scope, e.Cond, TypeBool)
	if !TypesEqual(ct, TypeBool) {
		c.errorf(exprSpan(e.Cond, e.Span), "TYPE_MISMATCH", "if 条件必须为 bool，实际得到 %s", ct)
	}
	if e.Else == nil {
		c.checkBlock(scope, e.Then, TypeUnit)
		return TypeUnit
	}
	thenTy := c.checkBlock(scope, e.Then, expected)
	var elseTy Type
	switch el := e.Else.(type) {
	case *ast.BlockExpr:
		elseTy = c.checkBlock(scope, el, expected)
	case *ast.IfExpr:
		elseTy = c.checkIfExpr(scope, el, expected)
	default:
		elseTy = c.checkExpr(scope, e.Else, expected)
	}
	unified, ok := UnifyBranchTypes(thenTy, elseTy)
	if !ok {
		ts, es := FormatMismatchPair(thenTy, elseTy)
		c.errorf(e.Span, "TYPE_MISMATCH", "if / else 两个分支类型不一致：%s 与 %s", ts, es)
		return TypeInvalid
	}
	return unified
}

// ---------- 深度嵌套 match 拆包 + if 守卫 + 全覆盖/死分支/重复分支校验 ----------

func (c *Checker) checkPattern(armScope *Scope, pat ast.Pattern, targetTy Type, boundVars map[string]bool) (irrefutable bool) {
	switch p := pat.(type) {
	case *ast.WildcardPat:
		return true
	case *ast.BindPat:
		if boundVars[p.Name] {
			c.errorf(p.Span, "DUPLICATE_PATTERN_BIND", "同一 match 分支模式中重复绑定变量 %q", p.Name)
		}
		boundVars[p.Name] = true
		armScope.Define(&Binding{Name: p.Name, Type: targetTy})
		return true
	case *ast.LitPat:
		lt := c.checkExpr(armScope, p.Value, targetTy)
		if !TypesEqual(lt, targetTy) {
			c.errorf(p.Span, "PATTERN_MISMATCH", "字面量模式类型 %s 与匹配目标类型 %s 不匹配", lt, targetTy)
		}
		return false
	case *ast.NonePat:
		if _, ok := targetTy.(*OptType); !ok && !IsInvalid(targetTy) {
			c.errorf(p.Span, "PATTERN_MISMATCH", "none 模式只能匹配 T?，实际目标类型为 %s", targetTy)
		}
		return false
	case *ast.SomePat:
		optTy, ok := targetTy.(*OptType)
		if !ok {
			if !IsInvalid(targetTy) {
				c.errorf(p.Span, "PATTERN_MISMATCH", "some(...) 模式只能匹配 T?，实际目标类型为 %s", targetTy)
			}
			return false
		}
		c.checkPattern(armScope, p.Inner, optTy.Inner, boundVars)
		return false
	case *ast.OkPat:
		resTy, ok := targetTy.(*ResType)
		if !ok {
			if !IsInvalid(targetTy) {
				c.errorf(p.Span, "PATTERN_MISMATCH", "ok(...) 模式只能匹配 T!，实际目标类型为 %s", targetTy)
			}
			return false
		}
		c.checkPattern(armScope, p.Inner, resTy.Ok, boundVars)
		return false
	case *ast.ErrPat:
		resTy, ok := targetTy.(*ResType)
		if !ok {
			if !IsInvalid(targetTy) {
				c.errorf(p.Span, "PATTERN_MISMATCH", "err(...) 模式只能匹配 T!，实际目标类型为 %s", targetTy)
			}
			return false
		}
		c.checkPattern(armScope, p.Inner, resTy.Err, boundVars)
		return false
	case *ast.EnumPat:
		enumTy, ok := targetTy.(*EnumType)
		if !ok {
			if !IsInvalid(targetTy) {
				c.errorf(p.Span, "PATTERN_MISMATCH", "枚举简写模式 .%s 不能匹配非枚举类型 %s", p.Variant, targetTy)
			}
			return false
		}
		v, exists := enumTy.VariantByName(p.Variant)
		if !exists {
			c.errorf(p.Span, "UNKNOWN_VARIANT", "枚举 %s 不存在变体 .%s", enumTy.FullName, p.Variant)
			return false
		}
		c.recordMemberRef(enumTy.UnitID(), v.Name, p.Span.Line, MemberMatch)
		if p.Kind != v.Kind {
			c.errorf(p.Span, "PATTERN_MISMATCH", "枚举变体 %s.%s 的拆包形态与定义不匹配", enumTy.FullName, p.Variant)
			return false
		}
		switch v.Kind {
		case ast.VariantTuple:
			c.checkPattern(armScope, p.Inner, v.TupleType, boundVars)
		case ast.VariantRecord:
			seen := make(map[string]bool)
			for _, fp := range p.Fields {
				if seen[fp.Name] {
					c.errorf(fp.Span, "DUPLICATE_FIELD", "变体 .%s 拆包中重复匹配字段 %q", p.Variant, fp.Name)
					continue
				}
				seen[fp.Name] = true
				spec, ok := v.FieldByName(fp.Name)
				if !ok {
					c.errorf(fp.Span, "UNKNOWN_FIELD", "变体 %s.%s 不存在字段 %q", enumTy.FullName, p.Variant, fp.Name)
					continue
				}
				c.checkPattern(armScope, fp.Pat, spec.Type, boundVars)
			}
		}
		return false
	case *ast.RecordPat:
		recTy, ok := targetTy.(*RecordType)
		if !ok {
			if !IsInvalid(targetTy) {
				c.errorf(p.Span, "PATTERN_MISMATCH", "记录拆包模式不能匹配非记录类型 %s", targetTy)
			}
			return false
		}
		if p.TypeName != nil {
			patU, found, ambig := c.resolveUnitDetailed(p.TypeName.FullName(), p.Span)
			if !found {
				if !ambig {
					c.errorf(p.Span, "UNKNOWN_TYPE", "未找到记录拆包类型 %s", p.TypeName.FullName())
				}
				return false
			}
			c.res.PatUnits[p] = patU.ID()
			if recTy.UnitID() != patU.ID() {
				c.errorf(p.Span, "PATTERN_MISMATCH", "记录拆包类型 %s 与目标类型 %s 不匹配", p.TypeName.FullName(), recTy)
				return false
			}
		}
		if recTy.Sealed && c.curU != nil && (c.curU.Area != recTy.Area || c.curU.PackageID != recTy.PackageID) {
			c.errorf(p.Span, "SEALED_ACCESS", "sealed type %s 仅同库 %s.* 领域可拆包", recTy.FullName, recTy.Area)
			return false
		}
		allIrref := true
		seen := make(map[string]bool)
		for _, fp := range p.Fields {
			if seen[fp.Name] {
				c.errorf(fp.Span, "DUPLICATE_FIELD", "记录拆包中重复匹配字段 %q", fp.Name)
				continue
			}
			seen[fp.Name] = true
			spec, ok := recTy.FieldByName(fp.Name)
			if !ok {
				c.errorf(fp.Span, "UNKNOWN_FIELD", "记录类型 %s 不存在字段 %q", recTy, fp.Name)
				continue
			}
			if recTy.FullName != "" {
				c.recordMemberRef(recTy.UnitID(), spec.Name, fp.Span.Line, MemberMatch)
			}
			if !c.checkPattern(armScope, fp.Pat, spec.Type, boundVars) {
				allIrref = false
			}
		}
		return allIrref
	}
	return false
}

func (c *Checker) isBareGenericUnitExpr(scope *Scope, e ast.Expr) bool {
	fe, ok := e.(*ast.FieldExpr)
	if !ok {
		return false
	}
	// 2 段：area.pack / area.bridge
	if id, ok := fe.X.(*ast.IdentExpr); ok {
		if scope != nil {
			if _, isLocal := scope.Lookup(id.Name); isLocal {
				return false
			}
		}
		out := c.prog.ResolveInPkg(c.curPkgID(), id.Name+"."+fe.Field)
		return out.Unit != nil && len(out.Unit.TypeParams) > 0
	}
	// 3 段：area.Enum.Variant（未显式写 area.Enum[T].Variant）
	if inner, ok := fe.X.(*ast.FieldExpr); ok {
		if id, ok := inner.X.(*ast.IdentExpr); ok {
			if scope != nil {
				if _, isLocal := scope.Lookup(id.Name); isLocal {
					return false
				}
			}
			out := c.prog.ResolveInPkg(c.curPkgID(), id.Name+"."+inner.Field)
			return out.Unit != nil && out.Unit.Kind == ast.UnitType && len(out.Unit.TypeParams) > 0
		}
	}
	return false
}

// ---------- Maranget 模式矩阵：支持任意层嵌套、记录/变体记录、有限字段全覆盖与重复/死分支精准判定 ----------

var patWild = &ast.WildcardPat{}

func isWildPat(p ast.Pattern) bool {
	if p == nil {
		return true
	}
	switch p.(type) {
	case *ast.WildcardPat, *ast.BindPat:
		return true
	default:
		return false
	}
}

func expandFieldPats(fields []FieldType, pats []ast.FieldPat) []ast.Pattern {
	byName := make(map[string]ast.Pattern, len(pats))
	for _, fp := range pats {
		byName[fp.Name] = fp.Pat
	}
	out := make([]ast.Pattern, len(fields))
	for i, f := range fields {
		if p, ok := byName[f.Name]; ok {
			out[i] = p
		} else {
			out[i] = patWild
		}
	}
	return out
}

func wildSlice(n int) []ast.Pattern {
	out := make([]ast.Pattern, n)
	for i := range out {
		out[i] = patWild
	}
	return out
}

func concatRow(prefix, tail []ast.Pattern) []ast.Pattern {
	r := make([]ast.Pattern, 0, len(prefix)+len(tail))
	r = append(r, prefix...)
	r = append(r, tail...)
	return r
}

func concatTypes(prefix, tail []Type) []Type {
	ts := make([]Type, 0, len(prefix)+len(tail))
	ts = append(ts, prefix...)
	ts = append(ts, tail...)
	return ts
}

// patCtor 表示模式矩阵第 0 列的构造子标签
type patCtor struct {
	kind     string // "none", "some", "ok", "err", "enum", "lit"
	name     string // enum variant name or litPatKey
	subTypes []Type
}

func ctorForPattern(p ast.Pattern, t Type) (patCtor, []ast.Pattern, bool) {
	switch x := p.(type) {
	case *ast.NonePat:
		return patCtor{kind: "none"}, nil, true
	case *ast.SomePat:
		var innerT Type = TypeInvalid
		if ot, ok := t.(*OptType); ok {
			innerT = ot.Inner
		}
		return patCtor{kind: "some", subTypes: []Type{innerT}}, []ast.Pattern{x.Inner}, true
	case *ast.OkPat:
		var okT Type = TypeInvalid
		if rt, ok := t.(*ResType); ok {
			okT = rt.Ok
		}
		return patCtor{kind: "ok", subTypes: []Type{okT}}, []ast.Pattern{x.Inner}, true
	case *ast.ErrPat:
		var errT Type = TypeInvalid
		if rt, ok := t.(*ResType); ok {
			errT = rt.Err
		}
		return patCtor{kind: "err", subTypes: []Type{errT}}, []ast.Pattern{x.Inner}, true
	case *ast.EnumPat:
		et, ok := t.(*EnumType)
		if !ok {
			return patCtor{kind: "enum", name: x.Variant}, nil, true
		}
		v, exists := et.VariantByName(x.Variant)
		if !exists {
			return patCtor{kind: "enum", name: x.Variant}, nil, true
		}
		switch v.Kind {
		case ast.VariantUnit:
			return patCtor{kind: "enum", name: v.Name}, nil, true
		case ast.VariantTuple:
			return patCtor{kind: "enum", name: v.Name, subTypes: []Type{v.TupleType}}, []ast.Pattern{x.Inner}, true
		case ast.VariantRecord:
			ft := make([]Type, len(v.Fields))
			for i, f := range v.Fields {
				ft[i] = f.Type
			}
			return patCtor{kind: "enum", name: v.Name, subTypes: ft}, expandFieldPats(v.Fields, x.Fields), true
		}
	case *ast.LitPat:
		return patCtor{kind: "lit", name: litPatKey(x.Value)}, nil, true
	}
	return patCtor{}, nil, false
}

func allFiniteCtors(t Type) ([]patCtor, bool) {
	switch x := t.(type) {
	case *OptType:
		return []patCtor{
			{kind: "none"},
			{kind: "some", subTypes: []Type{x.Inner}},
		}, true
	case *ResType:
		return []patCtor{
			{kind: "ok", subTypes: []Type{x.Ok}},
			{kind: "err", subTypes: []Type{x.Err}},
		}, true
	case *EnumType:
		if len(x.Variants) == 0 {
			return nil, false
		}
		ctors := make([]patCtor, 0, len(x.Variants))
		for _, v := range x.Variants {
			switch v.Kind {
			case ast.VariantUnit:
				ctors = append(ctors, patCtor{kind: "enum", name: v.Name})
			case ast.VariantTuple:
				ctors = append(ctors, patCtor{kind: "enum", name: v.Name, subTypes: []Type{v.TupleType}})
			case ast.VariantRecord:
				ft := make([]Type, len(v.Fields))
				for i, f := range v.Fields {
					ft[i] = f.Type
				}
				ctors = append(ctors, patCtor{kind: "enum", name: v.Name, subTypes: ft})
			}
		}
		return ctors, true
	case *PrimType:
		if x.Kind == PrimBool {
			return []patCtor{
				{kind: "lit", name: "bool:true"},
				{kind: "lit", name: "bool:false"},
			}, true
		}
	}
	return nil, false
}

func specializeMatrix(matrix [][]ast.Pattern, c patCtor, col0Ty Type) [][]ast.Pattern {
	var out [][]ast.Pattern
	arity := len(c.subTypes)
	for _, row := range matrix {
		p0 := row[0]
		if isWildPat(p0) {
			out = append(out, concatRow(wildSlice(arity), row[1:]))
			continue
		}
		rc, subPats, ok := ctorForPattern(p0, col0Ty)
		if ok && rc.kind == c.kind && rc.name == c.name && len(subPats) == arity {
			out = append(out, concatRow(subPats, row[1:]))
		}
	}
	return out
}

func defaultMatrix(matrix [][]ast.Pattern) [][]ast.Pattern {
	var out [][]ast.Pattern
	for _, row := range matrix {
		if isWildPat(row[0]) {
			out = append(out, row[1:])
		}
	}
	return out
}

func isRowUseful(matrix [][]ast.Pattern, row []ast.Pattern, colTypes []Type) bool {
	if len(matrix) == 0 {
		return true
	}
	if len(colTypes) == 0 {
		return false
	}
	p0 := row[0]
	t0 := colTypes[0]
	if IsInvalid(t0) {
		return false
	}

	// 快速路径：若矩阵所有行与当前行的第 0 列均为通配符，直接消除第 0 列（避免在递归记录/枚举上无意义展开）
	allWild := isWildPat(p0)
	if allWild {
		for _, r := range matrix {
			if !isWildPat(r[0]) {
				allWild = false
				break
			}
		}
		if allWild {
			return isRowUseful(defaultMatrix(matrix), row[1:], colTypes[1:])
		}
	}

	// 记录类型：展开为字段子列（支持开放字段匹配与有限字段全覆盖）
	if recTy, isRec := t0.(*RecordType); isRec {
		ft := make([]Type, len(recTy.Fields))
		for i, f := range recTy.Fields {
			ft[i] = f.Type
		}
		expandRec := func(p ast.Pattern) []ast.Pattern {
			if rp, ok := p.(*ast.RecordPat); ok {
				return expandFieldPats(recTy.Fields, rp.Fields)
			}
			return wildSlice(len(recTy.Fields))
		}
		expMat := make([][]ast.Pattern, len(matrix))
		for i, r := range matrix {
			expMat[i] = concatRow(expandRec(r[0]), r[1:])
		}
		return isRowUseful(expMat, concatRow(expandRec(p0), row[1:]), concatTypes(ft, colTypes[1:]))
	}

	// 具体构造子：按该构造子特化矩阵
	if !isWildPat(p0) {
		ctor, subPats, ok := ctorForPattern(p0, t0)
		if !ok {
			return true
		}
		specMat := specializeMatrix(matrix, ctor, t0)
		return isRowUseful(specMat, concatRow(subPats, row[1:]), concatTypes(ctor.subTypes, colTypes[1:]))
	}

	// 通配符/绑定：有限构造子类型逐一检查是否存在未被覆盖的构造子，否则用 defaultMatrix
	if ctors, finite := allFiniteCtors(t0); finite {
		for _, ctor := range ctors {
			specMat := specializeMatrix(matrix, ctor, t0)
			if isRowUseful(specMat, concatRow(wildSlice(len(ctor.subTypes)), row[1:]), concatTypes(ctor.subTypes, colTypes[1:])) {
				return true
			}
		}
		return false
	}
	return isRowUseful(defaultMatrix(matrix), row[1:], colTypes[1:])
}

func isPatternUseful(prev []ast.Pattern, pat ast.Pattern, targetTy Type) bool {
	mat := make([][]ast.Pattern, len(prev))
	for i, p := range prev {
		mat[i] = []ast.Pattern{p}
	}
	return isRowUseful(mat, []ast.Pattern{pat}, []Type{targetTy})
}

func isPatternListExhaustive(pats []ast.Pattern, targetTy Type) bool {
	if IsInvalid(targetTy) {
		return true
	}
	if len(pats) == 0 {
		return false
	}
	mat := make([][]ast.Pattern, len(pats))
	for i, p := range pats {
		mat[i] = []ast.Pattern{p}
	}
	return !isRowUseful(mat, []ast.Pattern{patWild}, []Type{targetTy})
}

func (c *Checker) checkMatchExpr(scope *Scope, e *ast.MatchExpr, expected Type) Type {
	targetTy := c.checkExpr(scope, e.Target, nil)
	if len(e.Arms) == 0 {
		c.errorf(e.Span, "MATCH_EMPTY", "match 至少需要一个分支")
		return TypeInvalid
	}

	var unguardedPats []ast.Pattern
	var resultTy Type
	for _, arm := range e.Arms {
		alreadyExhausted := isPatternListExhaustive(unguardedPats, targetTy)

		armScope := NewScope(scope, false)
		c.checkPattern(armScope, arm.Pattern, targetTy, make(map[string]bool))

		hasGuard := arm.Guard != nil
		if hasGuard {
			gt := c.checkExpr(armScope, arm.Guard, TypeBool)
			if !TypesEqual(gt, TypeBool) {
				c.errorf(exprSpan(arm.Guard, arm.Span), "TYPE_MISMATCH", "match 分支守卫 if 条件必须为 bool，实际得到 %s", gt)
			}
		}

		if alreadyExhausted {
			c.errorf(arm.Span, "MATCH_UNREACHABLE_ARM", "match 存在不可达的死分支（前面分支已完全覆盖所有可能）")
		} else if !isPatternUseful(unguardedPats, arm.Pattern, targetTy) {
			c.errorf(arm.Span, "MATCH_DUPLICATE_ARM", "match 中存在已被前面无守卫分支完全覆盖的重复/死分支")
		}

		// 规范 2.2：仅无 if 守卫的分支计入覆盖集合
		if !hasGuard {
			unguardedPats = append(unguardedPats, arm.Pattern)
		}

		armTy := c.checkExpr(armScope, arm.Body, expected)
		if resultTy == nil {
			resultTy = armTy
		} else {
			merged, ok := UnifyBranchTypes(resultTy, armTy)
			if !ok {
				rs, as := FormatMismatchPair(resultTy, armTy)
				c.errorf(arm.Span, "TYPE_MISMATCH", "match 分支返回类型不一致：前分支为 %s，当前分支为 %s", rs, as)
			} else {
				resultTy = merged
			}
		}
	}

	if !IsInvalid(targetTy) && !isPatternListExhaustive(unguardedPats, targetTy) {
		c.errorf(e.Span, "MATCH_NON_EXHAUSTIVE", "类型 %s 的 match 未完全覆盖所有分支（注意带 if 守卫或部分约束的分支不视为完全覆盖）", targetTy)
	}

	if resultTy == nil {
		return TypeUnit
	}
	return resultTy
}

func litPatKey(e ast.Expr) string {
	switch l := e.(type) {
	case *ast.IntLit:
		return fmt.Sprintf("int:%d", l.Value)
	case *ast.StrLit:
		return fmt.Sprintf("str:%q", l.Value)
	case *ast.BoolLit:
		return fmt.Sprintf("bool:%t", l.Value)
	default:
		return ""
	}
}

func (c *Checker) checkForExpr(scope *Scope, e *ast.ForExpr) Type {
	iterTy := c.checkExpr(scope, e.Iter, nil)
	var elemTy Type = TypeInvalid
	switch t := iterTy.(type) {
	case *ListType:
		elemTy = t.Elem
	case *MapType:
		elemTy = t.Key
	default:
		if !IsInvalid(iterTy) {
			c.errorf(exprSpan(e.Iter, e.Span), "NOT_ITERABLE", "for 循环目标必须为 list[T] 或 map[K, V]，实际得到 %s", iterTy)
		}
	}
	loopScope := NewScope(scope, false)
	loopScope.Define(&Binding{Name: e.Var, Type: elemTy, Mut: false})
	prevLoop := c.inLoop
	c.inLoop = true
	c.checkBlock(loopScope, e.Body, TypeUnit)
	c.inLoop = prevLoop
	return TypeUnit
}
