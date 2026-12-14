package irbuild

import (
	"dado/internal/ast"
	"dado/internal/checker"
	"dado/internal/loader"
	"fmt"
	"sort"
)

// lowerCodecAutoArg 将编译器静态合成的 core.Codec[T] 解析为闭合强类型 CodecExpr，并登记所需 CodecDecl 配方（零 reflect）。
func (b *builder) lowerCodecAutoArg(arg *checker.ResolvedAutoArg, scope *localScope) CodecExpr {
	// 确保 core.Node 与 core.Codec 类型被纳入生成集合
	b.hasCoreNode = true
	b.hasCodecs = true
	b.enqueueType(ast.UnitID{PackageID: loader.PkgStdlib, FullName: "core.Node"})
	b.enqueueType(ast.UnitID{PackageID: loader.PkgStdlib, FullName: "core.Codec"})

	subMap := make(map[string]CodecExpr)
	if arg.SubArgs != nil {
		// 按确定性顺序处理自定义子 Codec
		keys := make([]string, 0, len(arg.SubArgs))
		for k := range arg.SubArgs {
			keys = append(keys, k)
		}
		sort.Strings(keys)
		for _, k := range keys {
			sub := arg.SubArgs[k]
			lowered := b.lowerAutoArgAsCodecExpr(sub, scope)
			outKey := k
			if len(b.typeSub) > 0 {
				if rawSubTy := b.lookupTypeByCanonicalKey(arg.CodecType, k); rawSubTy != nil {
					outKey = checker.CanonicalTypeKey(b.subType(rawSubTy))
				}
			}
			subMap[outKey] = lowered
		}
	}
	return b.buildCodecExprForType(b.subType(arg.CodecType), subMap, nil)
}

func (b *builder) lowerAutoArgAsCodecExpr(arg *checker.ResolvedAutoArg, scope *localScope) CodecExpr {
	if arg == nil {
		return CodecExpr{Kind: "Prim", Name: "unit"}
	}
	switch arg.Kind {
	case checker.AutoArgLocal:
		if info, ok := scope.lookup(arg.Name); ok {
			return CodecExpr{Kind: "Local", Name: info.goName}
		}
		return CodecExpr{Kind: "Local", Name: MangleLocal(arg.Name, 0)}
	case checker.AutoArgData:
		b.enqueueUnit(arg.TargetID)
		return CodecExpr{
			Kind:     "CustomData",
			GoName:   MangleUnit(arg.TargetID),
			TypeArgs: b.lowerTypeList(b.subTypes(arg.TypeArgs), nil),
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
		var packArgs []Expr
		if u != nil && activeSig != nil {
			for i, p := range u.Params {
				pTy := activeSig.Params[i].Type
				if p.IsAuto && arg.SubArgs != nil {
					if sub, ok := arg.SubArgs[p.Name]; ok {
						packArgs = append(packArgs, b.lowerResolvedAutoArg(sub, pTy, scope))
						continue
					}
				}
				if p.Default != nil {
					var de Expr
					b.withTypeSub(sig.TypeParams, ta, func() {
						de = b.lowerExpr(p.Default, nil, pTy, nil)
					})
					packArgs = append(packArgs, de)
				}
			}
		}
		var retTR *TypeRef
		if activeSig != nil {
			r := b.lowerType(activeSig.Return)
			retTR = &r
		} else {
			r := TypeRef{Kind: "Unit"}
			retTR = &r
		}
		return CodecExpr{
			Kind:     "CustomPack",
			GoName:   MangleUnit(arg.TargetID),
			TyA:      retTR,
			TypeArgs: b.lowerTypeList(ta, nil),
			PackArgs: packArgs,
		}
	case checker.AutoArgSynthCodec:
		return b.lowerCodecAutoArg(arg, scope)
	}
	return CodecExpr{Kind: "Prim", Name: "unit"}
}

func (b *builder) buildCodecExprForType(ty checker.Type, customSubs map[string]CodecExpr, activeParams map[string]string) CodecExpr {
	if ty == nil {
		return CodecExpr{Kind: "Prim", Name: "unit"}
	}
	ck := checker.CanonicalTypeKey(ty)
	if customSubs != nil {
		if ce, ok := customSubs[ck]; ok {
			return ce
		}
	}
	switch t := ty.(type) {
	case *checker.PrimType:
		switch t.Kind {
		case checker.PrimInt:
			return CodecExpr{Kind: "Prim", Name: "int"}
		case checker.PrimFloat:
			return CodecExpr{Kind: "Prim", Name: "float"}
		case checker.PrimBool:
			return CodecExpr{Kind: "Prim", Name: "bool"}
		case checker.PrimStr:
			return CodecExpr{Kind: "Prim", Name: "str"}
		default:
			return CodecExpr{Kind: "Prim", Name: "unit"}
		}
	case *checker.TypeParam:
		if activeParams != nil {
			if pn, ok := activeParams[t.Name]; ok {
				return CodecExpr{Kind: "Param", Name: pn}
			}
		}
		if b.buildErr == nil {
			b.buildErr = fmt.Errorf("无法为自由类型参数 %s 合成 core.Codec：缺少对应转接头", t.Name)
		}
		return CodecExpr{Kind: "Prim", Name: "unit"}
	case *checker.ListType:
		elTy := b.lowerType(t.Elem)
		elC := b.buildCodecExprForType(t.Elem, customSubs, activeParams)
		return CodecExpr{Kind: "List", TyA: &elTy, SubA: &elC}
	case *checker.MapType:
		kTy := b.lowerType(t.Key)
		vTy := b.lowerType(t.Val)
		kC := b.buildCodecExprForType(t.Key, customSubs, activeParams)
		vC := b.buildCodecExprForType(t.Val, customSubs, activeParams)
		return CodecExpr{Kind: "Map", TyA: &kTy, TyB: &vTy, SubA: &kC, SubB: &vC}
	case *checker.OptType:
		inTy := b.lowerType(t.Inner)
		inC := b.buildCodecExprForType(t.Inner, customSubs, activeParams)
		return CodecExpr{Kind: "Opt", TyA: &inTy, SubA: &inC}
	case *checker.ResType:
		okTy := b.lowerType(t.Ok)
		errTy := b.lowerType(t.Err)
		okC := b.buildCodecExprForType(t.Ok, customSubs, activeParams)
		errC := b.buildCodecExprForType(t.Err, customSubs, activeParams)
		return CodecExpr{Kind: "Res", TyA: &okTy, TyB: &errTy, SubA: &okC, SubB: &errC}
	case *checker.RecordType:
		if t.PackageID == loader.PkgStdlib && t.FullName == "bytes.Bytes" {
			return CodecExpr{Kind: "Prim", Name: "bytes"}
		}
		if t.PackageID == loader.PkgStdlib && t.FullName == "core.Fail" {
			return CodecExpr{Kind: "Prim", Name: "core_fail"}
		}
		return b.ensureCompositeCodec(t, customSubs, activeParams)
	case *checker.EnumType:
		if t.PackageID == loader.PkgStdlib && t.FullName == "core.Node" {
			return CodecExpr{Kind: "Prim", Name: "node"}
		}
		return b.ensureCompositeCodec(t, customSubs, activeParams)
	}
	return CodecExpr{Kind: "Prim", Name: "unit"}
}

// ensureCompositeCodec 为具体/带参的透明 RecordType、AnonRec 或 EnumType 生成去重的闭合 CodecDecl 配方函数（带防环）。
func (b *builder) ensureCompositeCodec(ty checker.Type, customSubs map[string]CodecExpr, activeParams map[string]string) CodecExpr {
	// 收集当前类型内部实际可达的非 TypeParam 自定义子 Codec 键（自由 TypeParam 走专属 sc_tp_i 槽位，避免重复参数与 C__unit 降级）
	ck := checker.CanonicalTypeKey(ty)
	var customKeys []string
	customKeySet := make(map[string]bool)
	customSubTypes := make(map[string]checker.Type)
	if customSubs != nil {
		for k := range customSubs {
			if k == ck {
				continue
			}
			if subTy := b.lookupTypeByCanonicalKey(ty, k); subTy != nil {
				if _, isTP := subTy.(*checker.TypeParam); isTP {
					continue
				}
				customKeys = append(customKeys, k)
				customKeySet[k] = true
				customSubTypes[k] = subTy
			}
		}
		sort.Strings(customKeys)
	}
	var freeTPs []string
	tpSet := make(map[string]bool)
	collectTypeParamsOrdered(ty, tpSet, &freeTPs, make(map[checker.Type]bool))

	var tpCodecParams []string
	tpCodecSet := make(map[string]bool)
	collectCodecLeafTypeParams(ty, ck, customKeySet, tpCodecSet, &tpCodecParams, make(map[checker.Type]bool))

	// 构建唯一配方键
	recipeKey := ck
	for _, tp := range tpCodecParams {
		recipeKey += "|tp:" + tp
	}
	for _, k := range customKeys {
		recipeKey += "|sub:" + k
	}

	if goName, exists := b.codecNames[recipeKey]; exists {
		return b.makeCodecCallExpr(goName, freeTPs, tpCodecParams, customKeys, customSubs, activeParams)
	}

	goName := fmt.Sprintf("C_t%d", len(b.codecNames)+1)
	b.codecNames[recipeKey] = goName

	// 准备配方自身的 TypeParams 与 SubParams
	declTPs := make([]string, len(freeTPs))
	for i, tp := range freeTPs {
		declTPs[i] = MangleTypeParam(tp)
	}
	innerActive := make(map[string]string, len(tpCodecParams))
	var subParams []CodecSubParam
	for i, tp := range tpCodecParams {
		mtp := MangleTypeParam(tp)
		pName := fmt.Sprintf("sc_tp_%d", i)
		innerActive[tp] = pName
		subParams = append(subParams, CodecSubParam{
			GoName: pName,
			Ty:     TypeRef{Kind: "TypeParam", Name: mtp},
		})
	}
	innerCustom := make(map[string]CodecExpr, len(customKeys))
	for i, k := range customKeys {
		pName := fmt.Sprintf("sc_cust_%d", i)
		innerCustom[k] = CodecExpr{Kind: "Param", Name: pName}
		subTy := customSubTypes[k]
		subParams = append(subParams, CodecSubParam{
			GoName: pName,
			Ty:     b.lowerType(subTy),
		})
	}

	targetTR := b.lowerType(ty)
	decl := CodecDecl{
		GoName:     goName,
		TargetTy:   targetTR,
		TypeParams: declTPs,
		SubParams:  subParams,
	}

	switch t := ty.(type) {
	case *checker.RecordType:
		if t.FullName == "" {
			decl.Kind = "anon_rec"
			decl.TypeName = ""
			sorted := make([]checker.FieldType, len(t.Fields))
			copy(sorted, t.Fields)
			sort.Slice(sorted, func(i, j int) bool { return sorted[i].Name < sorted[j].Name })
			for _, f := range sorted {
				decl.Fields = append(decl.Fields, CodecField{
					Name:   f.Name,
					GoName: MangleField(f.Name),
					Ty:     b.lowerType(f.Type),
					Codec:  b.buildCodecExprForType(f.Type, innerCustom, innerActive),
				})
			}
		} else {
			decl.Kind = "record"
			decl.TypeName = t.FullName
			recUID := t.UnitID()
			for _, f := range t.Fields {
				decl.Fields = append(decl.Fields, CodecField{
					Name:    f.Name,
					GoName:  MangleField(f.Name),
					Ty:      b.lowerType(f.Type),
					IsBoxed: isRecordFieldDadoBoxed(b.checked, recUID, f.Name),
					Codec:   b.buildCodecExprForType(f.Type, innerCustom, innerActive),
				})
			}
		}
	case *checker.EnumType:
		decl.Kind = "enum"
		decl.TypeName = t.FullName
		uid := t.UnitID()
		for _, v := range t.Variants {
			cv := CodecVariant{
				Name:   v.Name,
				GoName: MangleEnumVariant(uid, v.Name),
			}
			switch v.Kind {
			case ast.VariantUnit:
				cv.Kind = "unit"
			case ast.VariantTuple:
				cv.Kind = "tuple"
				tt := b.lowerType(v.TupleType)
				tc := b.buildCodecExprForType(v.TupleType, innerCustom, innerActive)
				cv.TupleIsBoxed = isEnumTupleDadoBoxed(b.checked, uid, v.Name)
				cv.TupleTy = &tt
				cv.TupleCodec = &tc
			case ast.VariantRecord:
				cv.Kind = "record"
				for _, f := range v.Fields {
					cv.Fields = append(cv.Fields, CodecField{
						Name:    f.Name,
						GoName:  MangleField(f.Name),
						Ty:      b.lowerType(f.Type),
						IsBoxed: isEnumFieldDadoBoxed(b.checked, uid, v.Name, f.Name),
						Codec:   b.buildCodecExprForType(f.Type, innerCustom, innerActive),
					})
				}
			}
			decl.Variants = append(decl.Variants, cv)
		}
	}

	b.codecs = append(b.codecs, decl)
	return b.makeCodecCallExpr(goName, freeTPs, tpCodecParams, customKeys, customSubs, activeParams)
}

func (b *builder) makeCodecCallExpr(goName string, freeTPs, tpCodecParams, customKeys []string, customSubs map[string]CodecExpr, activeParams map[string]string) CodecExpr {
	typeArgs := make([]TypeRef, len(freeTPs))
	for i, tp := range freeTPs {
		typeArgs[i] = TypeRef{Kind: "TypeParam", Name: MangleTypeParam(tp)}
	}
	subArgs := make([]CodecExpr, 0, len(tpCodecParams)+len(customKeys))
	for _, tp := range tpCodecParams {
		if activeParams != nil {
			if pn, ok := activeParams[tp]; ok {
				subArgs = append(subArgs, CodecExpr{Kind: "Param", Name: pn})
				continue
			}
		}
		if customSubs != nil {
			if ce, ok := customSubs[tp]; ok {
				subArgs = append(subArgs, ce)
				continue
			}
		}
		if b.buildErr == nil {
			b.buildErr = fmt.Errorf("无法为自由类型参数 %s 合成 %s 的 core.Codec：缺少对应转接头", tp, goName)
		}
		subArgs = append(subArgs, CodecExpr{Kind: "Prim", Name: "unit"})
	}
	for _, k := range customKeys {
		subArgs = append(subArgs, customSubs[k])
	}
	return CodecExpr{
		Kind:     "Call",
		GoName:   goName,
		TypeArgs: typeArgs,
		SubArgs:  subArgs,
	}
}

// collectCodecLeafTypeParams 收集在跳过 customKeySet 委托子类型后，字段/变体载荷中实际作为编码叶子出现的 TypeParam。
func collectCodecLeafTypeParams(t checker.Type, rootKey string, customKeySet map[string]bool, seenTP map[string]bool, order *[]string, seenType map[checker.Type]bool) {
	if t == nil || seenType[t] {
		return
	}
	ck := checker.CanonicalTypeKey(t)
	if ck != rootKey && customKeySet[ck] {
		return
	}
	seenType[t] = true
	switch x := t.(type) {
	case *checker.TypeParam:
		if !seenTP[x.Name] {
			seenTP[x.Name] = true
			*order = append(*order, x.Name)
		}
	case *checker.ListType:
		collectCodecLeafTypeParams(x.Elem, rootKey, customKeySet, seenTP, order, seenType)
	case *checker.MapType:
		collectCodecLeafTypeParams(x.Key, rootKey, customKeySet, seenTP, order, seenType)
		collectCodecLeafTypeParams(x.Val, rootKey, customKeySet, seenTP, order, seenType)
	case *checker.OptType:
		collectCodecLeafTypeParams(x.Inner, rootKey, customKeySet, seenTP, order, seenType)
	case *checker.ResType:
		collectCodecLeafTypeParams(x.Ok, rootKey, customKeySet, seenTP, order, seenType)
		collectCodecLeafTypeParams(x.Err, rootKey, customKeySet, seenTP, order, seenType)
	case *checker.RecordType:
		if x.PackageID == loader.PkgStdlib && (x.FullName == "bytes.Bytes" || x.FullName == "core.Fail") {
			return
		}
		for _, f := range x.Fields {
			collectCodecLeafTypeParams(f.Type, rootKey, customKeySet, seenTP, order, seenType)
		}
	case *checker.EnumType:
		if x.PackageID == loader.PkgStdlib && x.FullName == "core.Node" {
			return
		}
		for _, v := range x.Variants {
			if v.TupleType != nil {
				collectCodecLeafTypeParams(v.TupleType, rootKey, customKeySet, seenTP, order, seenType)
			}
			for _, f := range v.Fields {
				collectCodecLeafTypeParams(f.Type, rootKey, customKeySet, seenTP, order, seenType)
			}
		}
	}
}

func collectTypeParamsOrdered(t checker.Type, seenTP map[string]bool, order *[]string, seenType map[checker.Type]bool) {
	if t == nil || seenType[t] {
		return
	}
	seenType[t] = true
	switch x := t.(type) {
	case *checker.TypeParam:
		if !seenTP[x.Name] {
			seenTP[x.Name] = true
			*order = append(*order, x.Name)
		}
	case *checker.ListType:
		collectTypeParamsOrdered(x.Elem, seenTP, order, seenType)
	case *checker.MapType:
		collectTypeParamsOrdered(x.Key, seenTP, order, seenType)
		collectTypeParamsOrdered(x.Val, seenTP, order, seenType)
	case *checker.OptType:
		collectTypeParamsOrdered(x.Inner, seenTP, order, seenType)
	case *checker.ResType:
		collectTypeParamsOrdered(x.Ok, seenTP, order, seenType)
		collectTypeParamsOrdered(x.Err, seenTP, order, seenType)
	case *checker.RecordType:
		for _, a := range x.TypeArgs {
			collectTypeParamsOrdered(a, seenTP, order, seenType)
		}
		for _, f := range x.Fields {
			collectTypeParamsOrdered(f.Type, seenTP, order, seenType)
		}
	case *checker.EnumType:
		for _, a := range x.TypeArgs {
			collectTypeParamsOrdered(a, seenTP, order, seenType)
		}
		for _, v := range x.Variants {
			if v.TupleType != nil {
				collectTypeParamsOrdered(v.TupleType, seenTP, order, seenType)
			}
			for _, f := range v.Fields {
				collectTypeParamsOrdered(f.Type, seenTP, order, seenType)
			}
		}
	}
}

func (b *builder) lookupTypeByCanonicalKey(root checker.Type, wantKey string) checker.Type {
	var found checker.Type
	seen := make(map[checker.Type]bool)
	var walk func(checker.Type)
	walk = func(t checker.Type) {
		if t == nil || found != nil || seen[t] {
			return
		}
		seen[t] = true
		if checker.CanonicalTypeKey(t) == wantKey {
			found = t
			return
		}
		switch x := t.(type) {
		case *checker.ListType:
			walk(x.Elem)
		case *checker.MapType:
			walk(x.Key)
			walk(x.Val)
		case *checker.OptType:
			walk(x.Inner)
		case *checker.ResType:
			walk(x.Ok)
			walk(x.Err)
		case *checker.RecordType:
			for _, a := range x.TypeArgs {
				walk(a)
			}
			for _, f := range x.Fields {
				walk(f.Type)
			}
		case *checker.EnumType:
			for _, a := range x.TypeArgs {
				walk(a)
			}
			for _, v := range x.Variants {
				walk(v.TupleType)
				for _, f := range v.Fields {
					walk(f.Type)
				}
			}
		}
	}
	walk(root)
	return found
}
