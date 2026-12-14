package irbuild

import (
	"dado/internal/ast"
	"dado/internal/checker"
	"dado/internal/loader"
	"fmt"
	"path/filepath"
	"strings"
)

// BridgeImport 描述需要拷贝并导入的自定义 host/go/ 子包
type BridgeImport struct {
	PkgID       string
	Alias       string
	ImportPath  string
	HostGoDir   string
	HostPkgName string
	BridgeGenGo string // 构建期全包非 DCE 生成的 dado_bridge_gen.go 源码
}

// BridgeConv 递归描述单个类型在 Dado 与 host/go/ 强类型 ABI 之间的封送与安检方案
type BridgeConv struct {
	Kind      string // Direct, Str, Bytes, CoreFail, ExecResult, OpenMode, SendStatus, RecvStatus, Node, Handle, TypeParam, Struct, Opt, Res, List, Map
	DadoTy    *TypeRef
	PkgID     string
	TypeName  string
	TPIdx     int
	HelperIn  string
	HelperOut string
	DadoArgs  []TypeRef
	HostArgs  []string
	ArgConvs  []BridgeConv
	DadoA     *TypeRef
	DadoB     *TypeRef
	HostA     string
	HostB     string
	SubA      *BridgeConv
	SubB      *BridgeConv
}

type BridgeHelperField struct {
	DadoFieldGo string
	HostFieldGo string
	DadoBoxed   bool
	HostBoxed   bool
	HostIsOpt   bool
	Conv        BridgeConv
}

type BridgeHelperVariant struct {
	Kind      string // Unit, Tuple, Record
	DadoVarGo string
	HostVarGo string
	DadoBoxed bool
	TupleConv *BridgeConv
	Fields    []BridgeHelperField
}

type BridgeHelper struct {
	Kind          string // Record, AnonRec, Enum
	InName        string
	OutName       string
	PkgAlias      string
	DadoTy        TypeRef
	HostTy        string
	NumTypeParams int
	Fields        []BridgeHelperField
	Variants      []BridgeHelperVariant
}

type BridgeParam struct {
	GoName string
	DadoTy TypeRef
	Conv   BridgeConv
}

type BridgeDecl struct {
	GoName           string
	FullName         string
	PkgAlias         string
	HostFunc         string
	Params           []BridgeParam
	RetTy            TypeRef
	RetHostTy        string
	RetConv          BridgeConv
	RetIsCoreFailRes bool
	RetOkTy          TypeRef
}

type bridgeHelperPair struct {
	inName  string
	outName string
}

type bridgeConvCtx struct {
	bridgeU      *ast.Unit
	pkgAlias     string
	schema       *PkgBridgeSchema
	tpIndex      map[string]int
	tpDadoMap    map[string]string // mangled "TP_T" -> "DT_0"
	tpHostMap    map[string]string // raw "T" -> "HT_0"
	validatedUID map[ast.UnitID]bool
}

func (b *builder) processExtBridge(uid ast.UnitID, u *ast.Unit) {
	sig := b.checked.UnitSigs[uid]
	if sig == nil {
		b.buildErr = fmt.Errorf("自定义 bridge %s 缺少已解析签名", uid.FullName)
		return
	}
	if len(u.TypeParams) > 0 {
		b.buildErr = fmt.Errorf("自定义 host/go/ bridge %s 暂不支持泛型类型参数，请通过具体类型或 core.Node 跨边界传输", uid.FullName)
		return
	}
	hostSym, ok := b.checked.Bridges[uid]
	if !ok || strings.TrimSpace(hostSym) == "" {
		b.buildErr = fmt.Errorf("bridge %s 未在 dado.dado 的 bridges[\"go\"] 中声明宿主函数映射", uid.FullName)
		return
	}
	if !checker.IsValidGoExportedIdent(hostSym) {
		b.buildErr = fmt.Errorf("bridge %s 绑定的 Go 宿主函数名 %q 必须是导出的 Go 标识符（首字母大写，不含路径或标点）", uid.FullName, hostSym)
		return
	}

	pkg := b.prog.Packages[uid.PackageID]
	if pkg == nil || pkg.RootDir == "" {
		b.buildErr = fmt.Errorf("bridge %s 所属包 %s 缺少源码根目录，无法定位 host/go/", uid.FullName, uid.PackageID)
		return
	}
	hostGoDir := filepath.Join(pkg.RootDir, "host", "go")
	hostPkgName, errCode, errMsg := checker.InspectHostGoDir(hostGoDir)
	if errCode != "" {
		b.buildErr = fmt.Errorf("[%s] bridge %s 所在包 %s 的 Go 宿主目录校验失败：%s", errCode, uid.FullName, uid.PackageID, errMsg)
		return
	}

	alias, schema := b.ensureBridgeImport(uid.PackageID, hostGoDir, hostPkgName)
	if b.buildErr != nil {
		return
	}

	convCtx := &bridgeConvCtx{
		bridgeU:      u,
		pkgAlias:     alias,
		schema:       schema,
		validatedUID: make(map[ast.UnitID]bool),
	}

	params := make([]BridgeParam, len(u.Params))
	for i, p := range u.Params {
		if p.Mut {
			b.buildErr = fmt.Errorf("自定义 host/go/ bridge %s 的参数 %q 暂不支持 mut 借改，请改用返回值或句柄", uid.FullName, p.Name)
			return
		}
		pTy := sig.Params[i].Type
		conv := b.buildBridgeConv(convCtx, pTy)
		if b.buildErr != nil {
			return
		}
		params[i] = BridgeParam{
			GoName: b.nextLocal(p.Name),
			DadoTy: b.lowerType(pTy),
			Conv:   conv,
		}
	}

	retConv := b.buildBridgeConv(convCtx, sig.Return)
	if b.buildErr != nil {
		return
	}
	retIsCF := false
	var retOkTy TypeRef
	if rt, isRes := sig.Return.(*checker.ResType); isRes && checker.IsCoreFail(rt.Err) {
		retIsCF = true
		retOkTy = b.lowerType(rt.Ok)
	}

	b.bridges = append(b.bridges, BridgeDecl{
		GoName:           MangleUnit(uid),
		FullName:         uid.FullName,
		PkgAlias:         alias,
		HostFunc:         hostSym,
		Params:           params,
		RetTy:            b.lowerType(sig.Return),
		RetHostTy:        schema.FormatHostType(sig.Return, alias, nil),
		RetConv:          retConv,
		RetIsCoreFailRes: retIsCF,
		RetOkTy:          retOkTy,
	})
}

func (b *builder) ensureBridgeImport(pkgID, hostGoDir, hostPkgName string) (string, *PkgBridgeSchema) {
	if alias, exists := b.bridgeImportMap[pkgID]; exists {
		return alias, b.pkgSchemas[pkgID]
	}
	// 全包非 DCE 铁律：为进入 BridgeImports 的包基于其全部 Go 绑定 bridge 生成完整 dado_bridge_gen.go
	schema, err := BuildPkgBridgeSchema(b.prog, b.checked, pkgID)
	if err != nil {
		b.buildErr = err
		return "", nil
	}
	alias := MangleBridgePkg(pkgID)
	b.bridgeImportMap[pkgID] = alias
	b.pkgSchemas[pkgID] = schema
	b.bridgeImports = append(b.bridgeImports, BridgeImport{
		PkgID:       pkgID,
		Alias:       alias,
		ImportPath:  "dado_gen/bridges/" + alias,
		HostGoDir:   hostGoDir,
		HostPkgName: hostPkgName,
		BridgeGenGo: RenderPkgBridgeGenGo(schema, hostPkgName),
	})
	return alias, schema
}

func (b *builder) lowerTypeForBridgeHelper(ty checker.Type, tpDadoMap map[string]string) TypeRef {
	tr := b.lowerType(ty)
	if len(tpDadoMap) == 0 {
		return tr
	}
	return rewriteTypeParamNames(tr, tpDadoMap)
}

func rewriteTypeParamNames(tr TypeRef, tpMap map[string]string) TypeRef {
	if tr.Kind == "TypeParam" {
		if mapped, ok := tpMap[tr.Name]; ok {
			tr.Name = mapped
		}
		return tr
	}
	if tr.Inner != nil {
		cp := rewriteTypeParamNames(*tr.Inner, tpMap)
		tr.Inner = &cp
	}
	if tr.KeyTy != nil {
		cp := rewriteTypeParamNames(*tr.KeyTy, tpMap)
		tr.KeyTy = &cp
	}
	if tr.ValTy != nil {
		cp := rewriteTypeParamNames(*tr.ValTy, tpMap)
		tr.ValTy = &cp
	}
	if tr.OkTy != nil {
		cp := rewriteTypeParamNames(*tr.OkTy, tpMap)
		tr.OkTy = &cp
	}
	if tr.ErrTy != nil {
		cp := rewriteTypeParamNames(*tr.ErrTy, tpMap)
		tr.ErrTy = &cp
	}
	if len(tr.TypeArgs) > 0 {
		args := make([]TypeRef, len(tr.TypeArgs))
		for i, a := range tr.TypeArgs {
			args[i] = rewriteTypeParamNames(a, tpMap)
		}
		tr.TypeArgs = args
	}
	if len(tr.FnParams) > 0 {
		ps := make([]FnParam, len(tr.FnParams))
		for i, p := range tr.FnParams {
			ps[i] = FnParam{IsMut: p.IsMut, Ty: rewriteTypeParamNames(p.Ty, tpMap)}
		}
		tr.FnParams = ps
	}
	if tr.FnRet != nil {
		cp := rewriteTypeParamNames(*tr.FnRet, tpMap)
		tr.FnRet = &cp
	}
	return tr
}

func (b *builder) buildBridgeConv(ctx *bridgeConvCtx, ty checker.Type) BridgeConv {
	switch t := ty.(type) {
	case *checker.TypeParam:
		if ctx.tpIndex != nil {
			if idx, ok := ctx.tpIndex[t.Name]; ok {
				return BridgeConv{Kind: "TypeParam", TPIdx: idx}
			}
		}
		return BridgeConv{Kind: "Direct"}
	case *checker.PrimType:
		if t.Kind == checker.PrimStr {
			return BridgeConv{Kind: "Str"}
		}
		return BridgeConv{Kind: "Direct"}
	case *checker.ListType:
		elC := b.buildBridgeConv(ctx, t.Elem)
		elT := b.lowerTypeForBridgeHelper(t.Elem, ctx.tpDadoMap)
		return BridgeConv{
			Kind:  "List",
			DadoA: &elT,
			HostA: ctx.schema.FormatHostType(t.Elem, ctx.pkgAlias, ctx.tpHostMap),
			SubA:  &elC,
		}
	case *checker.MapType:
		kC := b.buildBridgeConv(ctx, t.Key)
		vC := b.buildBridgeConv(ctx, t.Val)
		kT := b.lowerTypeForBridgeHelper(t.Key, ctx.tpDadoMap)
		vT := b.lowerTypeForBridgeHelper(t.Val, ctx.tpDadoMap)
		return BridgeConv{
			Kind:  "Map",
			DadoA: &kT,
			DadoB: &vT,
			HostA: ctx.schema.FormatHostType(t.Key, ctx.pkgAlias, ctx.tpHostMap),
			HostB: ctx.schema.FormatHostType(t.Val, ctx.pkgAlias, ctx.tpHostMap),
			SubA:  &kC,
			SubB:  &vC,
		}
	case *checker.OptType:
		inC := b.buildBridgeConv(ctx, t.Inner)
		inT := b.lowerTypeForBridgeHelper(t.Inner, ctx.tpDadoMap)
		return BridgeConv{
			Kind:  "Opt",
			DadoA: &inT,
			HostA: ctx.schema.FormatHostType(t.Inner, ctx.pkgAlias, ctx.tpHostMap),
			SubA:  &inC,
		}
	case *checker.ResType:
		okC := b.buildBridgeConv(ctx, t.Ok)
		errC := b.buildBridgeConv(ctx, t.Err)
		okT := b.lowerTypeForBridgeHelper(t.Ok, ctx.tpDadoMap)
		errT := b.lowerTypeForBridgeHelper(t.Err, ctx.tpDadoMap)
		return BridgeConv{
			Kind:  "Res",
			DadoA: &okT,
			DadoB: &errT,
			HostA: ctx.schema.FormatHostType(t.Ok, ctx.pkgAlias, ctx.tpHostMap),
			HostB: ctx.schema.FormatHostType(t.Err, ctx.pkgAlias, ctx.tpHostMap),
			SubA:  &okC,
			SubB:  &errC,
		}
	case *checker.RecordType:
		if t.PackageID == loader.PkgStdlib {
			switch t.FullName {
			case "bytes.Bytes":
				return BridgeConv{Kind: "Bytes"}
			case "core.Fail":
				return BridgeConv{Kind: "CoreFail"}
			case "sys.ExecResult":
				return BridgeConv{Kind: "ExecResult"}
			case "task.Group", "task.Job", "sync.Box", "sync.Chan", "sync.Case", "fs.File":
				b.buildErr = fmt.Errorf("自定义 host/go/ bridge %s 禁止将内置运行时句柄 %s 跨 FFI 边界传递", ctx.bridgeU.FullName(), t.FullName)
				return BridgeConv{Kind: "Direct"}
			}
		}
		if t.IsHandle {
			dt := b.lowerTypeForBridgeHelper(t, ctx.tpDadoMap)
			return BridgeConv{
				Kind:     "Handle",
				DadoTy:   &dt,
				PkgID:    t.PackageID,
				TypeName: t.FullName,
			}
		}
		if t.FullName == "" {
			if ctx.validatedUID == nil {
				ctx.validatedUID = make(map[ast.UnitID]bool)
			}
			if err := validateBridgeTypeAccess(ctx.bridgeU, b.checked, t, make(map[checker.Type]bool), ctx.validatedUID); err != nil {
				b.buildErr = err
				return BridgeConv{Kind: "Direct"}
			}
			key, freeTPs := anonRecordKeyAndTPs(t)
			gt := ctx.schema.AnonTypes[key]
			if gt == nil {
				b.buildErr = fmt.Errorf("bridge %s 的匿名记录类型未能生成宿主结构映射", ctx.bridgeU.FullName())
				return BridgeConv{Kind: "Direct"}
			}
			pair := b.ensureBridgeHelper(ctx.bridgeU, ctx.pkgAlias, ctx.schema, gt, ctx.validatedUID)
			if len(freeTPs) == 0 {
				return BridgeConv{Kind: "Struct", HelperIn: pair.inName, HelperOut: pair.outName}
			}
			targs := make([]checker.Type, len(freeTPs))
			for i, tp := range freeTPs {
				targs[i] = &checker.TypeParam{Name: tp}
			}
			return b.buildStructConvWithArgs(ctx, pair, targs)
		}
		if t.Sealed && (t.PackageID != ctx.bridgeU.PackageID || t.Area != ctx.bridgeU.Area) {
			b.buildErr = fmt.Errorf("[BRIDGE_SEALED_FORBIDDEN] bridge %s 禁止跨包或跨领域传递非句柄 sealed type %s", ctx.bridgeU.FullName(), t.FullName)
			return BridgeConv{Kind: "Direct"}
		}
		if ctx.validatedUID == nil {
			ctx.validatedUID = make(map[ast.UnitID]bool)
		}
		if !ctx.validatedUID[t.UnitID()] {
			if err := validateBridgeTypeAccess(ctx.bridgeU, b.checked, t, make(map[checker.Type]bool), ctx.validatedUID); err != nil {
				b.buildErr = err
				return BridgeConv{Kind: "Direct"}
			}
		}
		gt := ctx.schema.NamedTypes[t.UnitID()]
		if gt == nil {
			b.buildErr = fmt.Errorf("bridge %s 的记录类型 %s 未能生成宿主结构映射", ctx.bridgeU.FullName(), t.FullName)
			return BridgeConv{Kind: "Direct"}
		}
		pair := b.ensureBridgeHelper(ctx.bridgeU, ctx.pkgAlias, ctx.schema, gt, ctx.validatedUID)
		targs := t.TypeArgs
		if len(targs) == 0 && len(gt.DadoTypeParams) > 0 {
			targs = make([]checker.Type, len(gt.DadoTypeParams))
			for i, tp := range gt.DadoTypeParams {
				targs[i] = &checker.TypeParam{Name: tp}
			}
		}
		return b.buildStructConvWithArgs(ctx, pair, targs)
	case *checker.EnumType:
		if t.PackageID == loader.PkgStdlib {
			switch t.FullName {
			case "fs.OpenMode":
				return BridgeConv{Kind: "OpenMode"}
			case "sync.SendStatus":
				return BridgeConv{Kind: "SendStatus"}
			case "sync.RecvStatus":
				var innerTy checker.Type = checker.TypeUnit
				if len(t.TypeArgs) == 1 {
					innerTy = t.TypeArgs[0]
				}
				inC := b.buildBridgeConv(ctx, innerTy)
				inT := b.lowerTypeForBridgeHelper(innerTy, ctx.tpDadoMap)
				return BridgeConv{
					Kind:  "RecvStatus",
					DadoA: &inT,
					HostA: ctx.schema.FormatHostType(innerTy, ctx.pkgAlias, ctx.tpHostMap),
					SubA:  &inC,
				}
			case "core.Node":
				b.hasCoreNode = true
				b.hasNodeBridge = true
				b.enqueueType(ast.UnitID{PackageID: loader.PkgStdlib, FullName: "core.Node"})
				return BridgeConv{Kind: "Node"}
			}
		}
		if ctx.validatedUID == nil {
			ctx.validatedUID = make(map[ast.UnitID]bool)
		}
		if !ctx.validatedUID[t.UnitID()] {
			if err := validateBridgeTypeAccess(ctx.bridgeU, b.checked, t, make(map[checker.Type]bool), ctx.validatedUID); err != nil {
				b.buildErr = err
				return BridgeConv{Kind: "Direct"}
			}
		}
		gt := ctx.schema.NamedTypes[t.UnitID()]
		if gt == nil {
			b.buildErr = fmt.Errorf("bridge %s 的枚举类型 %s 未能生成宿主接口映射", ctx.bridgeU.FullName(), t.FullName)
			return BridgeConv{Kind: "Direct"}
		}
		pair := b.ensureBridgeHelper(ctx.bridgeU, ctx.pkgAlias, ctx.schema, gt, ctx.validatedUID)
		targs := t.TypeArgs
		if len(targs) == 0 && len(gt.DadoTypeParams) > 0 {
			targs = make([]checker.Type, len(gt.DadoTypeParams))
			for i, tp := range gt.DadoTypeParams {
				targs[i] = &checker.TypeParam{Name: tp}
			}
		}
		return b.buildStructConvWithArgs(ctx, pair, targs)
	case *checker.FnType:
		b.buildErr = fmt.Errorf("自定义 host/go/ bridge %s 暂不支持函数类型 %s 跨 FFI 边界传递", ctx.bridgeU.FullName(), t.String())
		return BridgeConv{Kind: "Direct"}
	}
	return BridgeConv{Kind: "Direct"}
}

func (b *builder) buildStructConvWithArgs(ctx *bridgeConvCtx, pair bridgeHelperPair, targs []checker.Type) BridgeConv {
	if len(targs) == 0 {
		return BridgeConv{
			Kind:      "Struct",
			HelperIn:  pair.inName,
			HelperOut: pair.outName,
		}
	}
	dadoArgs := make([]TypeRef, len(targs))
	hostArgs := make([]string, len(targs))
	argConvs := make([]BridgeConv, len(targs))
	for i, ta := range targs {
		dadoArgs[i] = b.lowerTypeForBridgeHelper(ta, ctx.tpDadoMap)
		hostArgs[i] = ctx.schema.FormatHostType(ta, ctx.pkgAlias, ctx.tpHostMap)
		argConvs[i] = b.buildBridgeConv(ctx, ta)
	}
	return BridgeConv{
		Kind:      "Struct",
		HelperIn:  pair.inName,
		HelperOut: pair.outName,
		DadoArgs:  dadoArgs,
		HostArgs:  hostArgs,
		ArgConvs:  argConvs,
	}
}

func (b *builder) ensureBridgeHelper(bridgeU *ast.Unit, pkgAlias string, schema *PkgBridgeSchema, gt *BridgeGenType, validatedUID map[ast.UnitID]bool) bridgeHelperPair {
	cacheKey := pkgAlias + "::" + gt.Key
	if pair, exists := b.bridgeHelperMap[cacheKey]; exists {
		return pair
	}
	pair := bridgeHelperPair{
		inName:  "BIn_" + pkgAlias + "__" + gt.GoName,
		outName: "BOut_" + pkgAlias + "__" + gt.GoName,
	}
	// 先占位登记再递归处理字段/变体，确保自递归与互递归类型安全终止
	b.bridgeHelperMap[cacheKey] = pair

	numTP := len(gt.DadoTypeParams)
	subCtx := &bridgeConvCtx{
		bridgeU:      bridgeU,
		pkgAlias:     pkgAlias,
		schema:       schema,
		validatedUID: validatedUID,
	}
	var hostTPArgs []string
	var dadoTPArgs []TypeRef
	if numTP > 0 {
		subCtx.tpIndex = make(map[string]int, numTP)
		subCtx.tpDadoMap = make(map[string]string, numTP)
		subCtx.tpHostMap = make(map[string]string, numTP)
		hostTPArgs = make([]string, numTP)
		dadoTPArgs = make([]TypeRef, numTP)
		for i, dtp := range gt.DadoTypeParams {
			dtName := fmt.Sprintf("DT_%d", i)
			htName := fmt.Sprintf("HT_%d", i)
			subCtx.tpIndex[dtp] = i
			subCtx.tpDadoMap[MangleTypeParam(dtp)] = dtName
			subCtx.tpHostMap[dtp] = htName
			hostTPArgs[i] = htName
			dadoTPArgs[i] = TypeRef{Kind: "TypeParam", Name: dtName}
		}
	}

	var dadoTy TypeRef
	if gt.Kind == "AnonRec" {
		dadoTy = b.lowerTypeForBridgeHelper(gt.RawType, subCtx.tpDadoMap)
	} else {
		b.enqueueType(gt.UID)
		dadoTy = TypeRef{
			Kind:     "Named",
			GoName:   MangleUnit(gt.UID),
			TypeArgs: dadoTPArgs,
		}
	}

	hostTy := pkgAlias + "." + gt.GoName
	if numTP > 0 {
		hostTy += "[" + strings.Join(hostTPArgs, ", ") + "]"
	}

	helper := BridgeHelper{
		Kind:          gt.Kind,
		InName:        pair.inName,
		OutName:       pair.outName,
		PkgAlias:      pkgAlias,
		DadoTy:        dadoTy,
		HostTy:        hostTy,
		NumTypeParams: numTP,
	}

	switch gt.Kind {
	case "Record", "AnonRec":
		helper.Fields = make([]BridgeHelperField, len(gt.Fields))
		for i, f := range gt.Fields {
			_, isOpt := f.DadoType.(*checker.OptType)
			helper.Fields[i] = BridgeHelperField{
				DadoFieldGo: MangleField(f.DadoName),
				HostFieldGo: f.GoName,
				DadoBoxed:   gt.Kind == "Record" && isRecordFieldDadoBoxed(b.checked, gt.UID, f.DadoName),
				HostBoxed:   f.HostBoxed,
				HostIsOpt:   isOpt,
				Conv:        b.buildBridgeConv(subCtx, f.DadoType),
			}
		}
	case "Enum":
		helper.Variants = make([]BridgeHelperVariant, len(gt.Variants))
		for i, v := range gt.Variants {
			hv := BridgeHelperVariant{
				DadoVarGo: MangleEnumVariant(gt.UID, v.DadoName),
				HostVarGo: v.GoName,
			}
			switch v.Kind {
			case ast.VariantUnit:
				hv.Kind = "Unit"
			case ast.VariantTuple:
				hv.Kind = "Tuple"
				hv.DadoBoxed = isEnumTupleDadoBoxed(b.checked, gt.UID, v.DadoName)
				tc := b.buildBridgeConv(subCtx, v.TupleType)
				hv.TupleConv = &tc
			case ast.VariantRecord:
				hv.Kind = "Record"
				hv.Fields = make([]BridgeHelperField, len(v.Fields))
				for j, f := range v.Fields {
					_, isOpt := f.DadoType.(*checker.OptType)
					hv.Fields[j] = BridgeHelperField{
						DadoFieldGo: MangleField(f.DadoName),
						HostFieldGo: f.GoName,
						DadoBoxed:   isEnumFieldDadoBoxed(b.checked, gt.UID, v.DadoName, f.DadoName),
						HostBoxed:   f.HostBoxed,
						HostIsOpt:   isOpt,
						Conv:        b.buildBridgeConv(subCtx, f.DadoType),
					}
				}
			}
			helper.Variants[i] = hv
		}
	}

	b.bridgeHelpers = append(b.bridgeHelpers, helper)
	return pair
}
