package checker

import (
	"dado/internal/ast"
	"dado/internal/loader"
	"dado/internal/token"
	"fmt"
	"strings"
)

const maxAutoAdapterDepth = 12

type AutoArgKind int

const (
	AutoArgLocal AutoArgKind = iota
	AutoArgData
	AutoArgPackCall
	AutoArgSynthCodec
)

// ResolvedAutoArg 记录编译期静态解析好的 = auto 转接头求值方案（供纯度分析、运行时与 IR 构建直接执行）
type ResolvedAutoArg struct {
	Kind      AutoArgKind
	Name      string                      // Local 变量名 / 展示名
	TargetID  ast.UnitID                  // AutoArgData / AutoArgPackCall 的全局规范 UnitID
	TypeArgs  []Type                      // 泛型 data / pack 转接头的实例化类型参数
	SubArgs   map[string]*ResolvedAutoArg // PackCall 子 auto 参数或 SynthCodec 嵌套自定义子 Codec
	CodecType Type                        // AutoArgSynthCodec 目标类型
}

type TypeDefaults map[ast.UnitID]ast.UnitID // contract UnitID -> impl UnitID

func stdlibID(fullName string) ast.UnitID {
	return ast.UnitID{PackageID: loader.PkgStdlib, FullName: fullName}
}

// initBuiltinDefaults 注册语言内置基础类型与容器类型的标准默认转接头（仅在对应 stdlib 单元存在时生效）
func (c *Checker) initBuiltinDefaults() {
	reg := func(typeKey, contract, impl string) {
		cID := stdlibID(contract)
		iID := stdlibID(impl)
		if _, ok1 := c.prog.ByID[cID]; !ok1 {
			return
		}
		if _, ok2 := c.prog.ByID[iID]; !ok2 {
			return
		}
		if c.res.TypeDefaults[typeKey] == nil {
			c.res.TypeDefaults[typeKey] = make(TypeDefaults)
		}
		c.res.TypeDefaults[typeKey][cID] = iID
	}
	reg("int", "core.Ord", "int.ord")
	reg("float", "core.Ord", "float.ord")
	reg("str", "core.Ord", "str.ord")
	reg("bool", "core.Ord", "bool.ord")
	reg("list", "core.Ord", "list.ord_of")
	reg("int", "core.Display", "int.display")
	reg("float", "core.Display", "float.display")
	reg("bool", "core.Display", "bool.display")
	reg("str", "core.Display", "str.display")
}

// validateTypeDefaults 校验所有 type 单元底部 defaults { ... } 登记的默认转接头（在类型定义所在的 PackageID 内解析）
func (c *Checker) validateTypeDefaults() {
	coreCodecID := stdlibID("core.Codec")
	for _, u := range c.prog.Units {
		if u.Kind != ast.UnitType || len(u.Defaults) == 0 {
			continue
		}
		uID := u.ID()
		typeKey := uID.String()
		full := u.FullName()
		if _, isAlias := u.TypeDef.(*ast.AliasTypeDef); isAlias {
			c.errorf(u.Span, "ALIAS_DEFAULTS_FORBIDDEN", "类型别名 %s 不能挂载 defaults 默认转接头（请在底层具名 type 上登记）", full)
			continue
		}
		if c.res.TypeDefaults[typeKey] == nil {
			c.res.TypeDefaults[typeKey] = make(TypeDefaults)
		}
		seen := make(map[ast.UnitID]bool)
		selfType := c.selfTemplateType(u)

		prevU := c.curU
		c.curU = u
		for _, d := range u.Defaults {
			cFull := d.ContractFullName()
			iFull := d.ImplFullName()

			cUnit, cOk, cAmb := c.resolveUnitInPkgDetailed(u.PackageID, cFull, d.Span)
			if cAmb {
				continue
			}
			if !cOk || cUnit.Kind != ast.UnitType || len(cUnit.TypeParams) == 0 {
				c.errorf(d.Span, "INVALID_DEFAULT_CONTRACT", "defaults 键 %s 必须是已定义的泛型契约 type", cFull)
				continue
			}
			cID := cUnit.ID()
			if seen[cID] {
				c.errorf(d.Span, "DUPLICATE_DEFAULT", "类型 %s 的 defaults 中重复登记了契约 %s", full, cFull)
				continue
			}
			seen[cID] = true

			iUnit, iOk, iAmb := c.resolveUnitInPkgDetailed(u.PackageID, iFull, d.Span)
			if iAmb {
				continue
			}
			if !iOk || (iUnit.Kind != ast.UnitData && iUnit.Kind != ast.UnitPack) {
				c.errorf(d.Span, "INVALID_DEFAULT_IMPL", "defaults 转接头实现 %s 必须是已定义的 data 或 pack", iFull)
				continue
			}
			iID := iUnit.ID()
			// 规范 3.3：sealed type 的自定义 core.Codec 必须位于同库同领域，严防越权拆封或伪造
			if u.Sealed && cID == coreCodecID {
				if iUnit.Area != u.Area || iUnit.PackageID != u.PackageID {
					c.errorf(d.Span, "SEALED_CODEC_AREA_MISMATCH", "sealed type %s 登记的自定义 core.Codec (%s) 必须位于同库同领域 %s.*", full, iFull, u.Area)
					continue
				}
			}

			var retTy Type
			var implTP []string
			switch iUnit.Kind {
			case ast.UnitData:
				retTy = c.res.DataTypes[iID]
				implTP = iUnit.TypeParams
			case ast.UnitPack:
				sig := c.res.UnitSigs[iID]
				if sig == nil {
					continue
				}
				for _, p := range sig.Params {
					if p.Mut {
						c.errorf(d.Span, "INVALID_DEFAULT_IMPL", "defaults 条件组合包 %s 不允许包含 mut 参数 %q", iFull, p.Name)
					}
					if !p.IsAuto && !p.HasDefault {
						c.errorf(d.Span, "INVALID_DEFAULT_IMPL", "defaults 条件组合包 %s 的参数 %q 必须声明为 = auto 或带默认值", iFull, p.Name)
					}
				}
				retTy = sig.Return
				implTP = sig.TypeParams
			}

			retContractID, retArgs, ok := decomposeContractType(retTy)
			if !ok || retContractID != cID || len(retArgs) == 0 {
				c.errorf(d.Span, "DEFAULT_TYPE_MISMATCH", "类型 %s 登记的 %s 实现 %s 类型为 %s，不是 %s[...]", full, cFull, iFull, retTy, cFull)
				continue
			}
			// 多参契约（如 core.Iter[C, T]）固定校验第 1 类型参数必须与当前 type 匹配
			tpSet := makeTypeParamSet(implTP)
			mapping := make(map[string]Type)
			if !UnifyGeneric(retArgs[0], selfType, tpSet, mapping) {
				c.errorf(d.Span, "DEFAULT_TYPE_MISMATCH", "类型 %s 登记的 %s 实现 %s 第 1 类型参数为 %s，与目标类型 %s 不匹配", full, cFull, iFull, retArgs[0], selfType)
				continue
			}
			c.res.TypeDefaults[typeKey][cID] = iID
		}
		c.curU = prevU
	}
}

func (c *Checker) selfTemplateType(u *ast.Unit) Type {
	base := c.res.Types[u.ID()]
	if len(u.TypeParams) == 0 {
		return base
	}
	tpArgs := make([]Type, len(u.TypeParams))
	for i, name := range u.TypeParams {
		tpArgs[i] = &TypeParam{Name: name}
	}
	switch t := base.(type) {
	case *RecordType:
		return &RecordType{FullName: t.FullName, Area: t.Area, PackageID: t.PackageID, Sealed: t.Sealed, IsHandle: t.IsHandle, TypeParams: t.TypeParams, TypeArgs: tpArgs, Fields: t.Fields}
	case *EnumType:
		return &EnumType{FullName: t.FullName, Area: t.Area, PackageID: t.PackageID, TypeParams: t.TypeParams, TypeArgs: tpArgs, Variants: t.Variants}
	default:
		return base
	}
}

func decomposeContractType(t Type) (contractID ast.UnitID, args []Type, ok bool) {
	switch x := t.(type) {
	case *RecordType:
		if x.FullName != "" && len(x.TypeArgs) > 0 {
			return x.UnitID(), x.TypeArgs, true
		}
	case *EnumType:
		if x.FullName != "" && len(x.TypeArgs) > 0 {
			return x.UnitID(), x.TypeArgs, true
		}
	}
	return ast.UnitID{}, nil, false
}

func typeDefaultKey(t Type) string {
	switch x := t.(type) {
	case *PrimType:
		return string(x.Kind)
	case *ListType:
		return "list"
	case *MapType:
		return "map"
	case *OptType:
		return "opt"
	case *ResType:
		return "res"
	case *RecordType:
		if x.FullName == "" {
			return ""
		}
		return x.UnitID().String()
	case *EnumType:
		if x.FullName == "" {
			return ""
		}
		return x.UnitID().String()
	default:
		return ""
	}
}

type autoErr struct {
	code string
	msg  string
}

func (c *Checker) resolveAutoParam(scope *Scope, paramName string, needTy Type, callSpan token.Span) *ResolvedAutoArg {
	if IsInvalid(needTy) || ContainsUnknown(needTy) {
		return nil
	}
	res, aerr := c.resolveAutoRec(scope, paramName, needTy, nil, callSpan)
	if aerr != nil {
		c.errorf(callSpan, aerr.code, "%s", aerr.msg)
		return nil
	}
	return res
}

func (c *Checker) resolveAutoRec(scope *Scope, rootParam string, needTy Type, stack []string, callSpan token.Span) (*ResolvedAutoArg, *autoErr) {
	contractID, typeArgs, ok := decomposeContractType(needTy)
	if !ok {
		return nil, &autoErr{
			code: "AUTO_ADAPTER_INVALID_CONTRACT",
			msg:  fmt.Sprintf("无法自动配对参数 %q：期望类型 %s 不是具名泛型契约\n  解决方式：请为 = auto 参数声明具名泛型契约（如 core.Ord[T] 或 core.Codec[T]）", rootParam, needTy),
		}
	}

	needKey := CanonicalTypeKey(needTy)
	needDisplay := needTy.String()
	// 1. 环路检测
	for _, prev := range stack {
		if prev == needKey {
			chain := strings.Join(append(append([]string{}, stack...), needKey), " -> ")
			return nil, &autoErr{
				code: "AUTO_ADAPTER_CYCLE",
				msg:  fmt.Sprintf("无法自动配对参数 %q 所需的 %s：检测到默认转接头循环依赖\n  循环路径：%s", rootParam, needDisplay, chain),
			}
		}
	}
	// 2. 递归深度上限检测
	if len(stack) >= maxAutoAdapterDepth {
		chain := strings.Join(append(append([]string{}, stack...), needKey), " -> ")
		return nil, &autoErr{
			code: "AUTO_ADAPTER_DEPTH",
			msg:  fmt.Sprintf("无法自动配对参数 %q 所需的 %s：泛型条件组合超过最大递归深度 (%d)\n  解析链路：%s", rootParam, needDisplay, maxAutoAdapterDepth, chain),
		}
	}

	// 3. 优先检查当前词法作用域中的 = auto 参数（支持手动覆盖向下游透传与泛型包内自传）
	if scope != nil {
		if b, found := scope.LookupAuto(needTy); found {
			return &ResolvedAutoArg{Kind: AutoArgLocal, Name: b.Name}, nil
		}
	}

	// 4. 单一真相源：固定按第 1 类型参数（如 core.Iter[C, T] 的 C）所属 type 查找 defaults
	arg0 := typeArgs[0]
	typeKey := typeDefaultKey(arg0)
	if typeKey != "" {
		if defs := c.res.TypeDefaults[typeKey]; defs != nil {
			if implID, exists := defs[contractID]; exists {
				return c.resolveRegisteredImpl(scope, rootParam, needTy, implID, append(stack, needKey), callSpan)
			}
		}
	}

	// 5. 编译器为透明 type 自动合成 core.Codec[T]（规范 3.3）
	if contractID == stdlibID("core.Codec") && len(typeArgs) == 1 {
		if _, isTP := arg0.(*TypeParam); !isTP {
			return c.synthesizeCodecAutoArg(scope, rootParam, arg0, append(stack, needKey), callSpan)
		}
	}

	// 6. 未找到：精准 2 行人话报错（点名卡在哪个具体类型缺少哪份契约）
	if len(stack) > 0 {
		chain := strings.Join(append(append([]string{}, stack...), needDisplay), " -> ")
		return nil, &autoErr{
			code: "AUTO_ADAPTER_MISSING",
			msg:  fmt.Sprintf("无法自动配对参数 %q：类型 %s 缺少默认 %s 转接头\n  组合链路：%s", rootParam, arg0, contractID.FullName, chain),
		}
	}
	return nil, &autoErr{
		code: "AUTO_ADAPTER_MISSING",
		msg:  fmt.Sprintf("无法自动配对参数 %q：类型 %s 未登记默认 %s 转接头\n  解决方式：在 %s 的 defaults 中登记 %s，或在调用点手动传入 %s: ...", rootParam, arg0, contractID.FullName, arg0, contractID.FullName, rootParam),
	}
}

func (c *Checker) resolveRegisteredImpl(scope *Scope, rootParam string, needTy Type, implID ast.UnitID, nextStack []string, callSpan token.Span) (*ResolvedAutoArg, *autoErr) {
	u, ok := c.prog.ByID[implID]
	if !ok {
		return nil, &autoErr{
			code: "AUTO_ADAPTER_MISSING",
			msg:  fmt.Sprintf("无法自动配对参数 %q：默认转接头 %s 不存在\n  请检查对应 type 的 defaults 登记", rootParam, implID.FullName),
		}
	}
	implName := implID.FullName
	switch u.Kind {
	case ast.UnitData:
		dt := c.res.DataTypes[implID]
		var dataTypeArgs []Type
		if len(u.TypeParams) > 0 {
			tpSet := makeTypeParamSet(u.TypeParams)
			mapping := make(map[string]Type)
			if !UnifyGeneric(dt, needTy, tpSet, mapping) || len(mapping) != len(u.TypeParams) {
				return nil, &autoErr{
					code: "AUTO_ADAPTER_MISMATCH",
					msg:  fmt.Sprintf("无法自动配对参数 %q：默认转接头 %s (%s) 与期望契约 %s 不匹配\n  请检查对应 type 的 defaults 登记", rootParam, implName, dt, needTy),
				}
			}
			dataTypeArgs = make([]Type, len(u.TypeParams))
			for i, name := range u.TypeParams {
				dataTypeArgs[i] = mapping[name]
			}
			inst := Substitute(dt, mapping)
			if !TypesEqual(inst, needTy) {
				return nil, &autoErr{
					code: "AUTO_ADAPTER_MISMATCH",
					msg:  fmt.Sprintf("无法自动配对参数 %q：默认转接头 %s (%s) 与期望契约 %s 不匹配\n  请检查对应 type 的 defaults 登记", rootParam, implName, inst, needTy),
				}
			}
			c.validateInstantiatedType(inst, callSpan)
		} else if !TypesEqual(dt, needTy) {
			return nil, &autoErr{
				code: "AUTO_ADAPTER_MISMATCH",
				msg:  fmt.Sprintf("无法自动配对参数 %q：默认转接头 %s (%s) 与期望契约 %s 不匹配\n  请检查对应 type 的 defaults 登记", rootParam, implName, dt, needTy),
			}
		}
		return &ResolvedAutoArg{Kind: AutoArgData, Name: implName, TargetID: implID, TypeArgs: dataTypeArgs}, nil

	case ast.UnitPack:
		sig := c.res.UnitSigs[implID]
		if sig == nil {
			return nil, &autoErr{code: "AUTO_ADAPTER_MISSING", msg: fmt.Sprintf("转接头包 %s 缺少签名", implName)}
		}
		instSig := sig
		var packTypeArgs []Type
		if len(sig.TypeParams) > 0 {
			tpSet := makeTypeParamSet(sig.TypeParams)
			mapping := make(map[string]Type)
			if !UnifyGeneric(sig.Return, needTy, tpSet, mapping) {
				return nil, &autoErr{
					code: "AUTO_ADAPTER_MISMATCH",
					msg:  fmt.Sprintf("无法自动配对参数 %q：条件组合包 %s 返回 %s，无法匹配 %s\n  请检查对应 type 的 defaults 登记", rootParam, implName, sig.Return, needTy),
				}
			}
			typeArgs := make([]Type, len(sig.TypeParams))
			for i, name := range sig.TypeParams {
				v, ok := mapping[name]
				if !ok || ContainsUnknown(v) {
					return nil, &autoErr{
						code: "AUTO_ADAPTER_MISMATCH",
						msg:  fmt.Sprintf("无法自动配对参数 %q：无法为条件组合包 %s 推导类型参数 %s\n  期望契约：%s", rootParam, implName, name, needTy),
					}
				}
				typeArgs[i] = v
			}
			c.verifyGenericConstraints(sig, mapping, callSpan)
			instSig = InstantiateFn(sig, typeArgs)
			packTypeArgs = typeArgs
		}
		if !TypesEqual(instSig.Return, needTy) {
			return nil, &autoErr{
				code: "AUTO_ADAPTER_MISMATCH",
				msg:  fmt.Sprintf("无法自动配对参数 %q：条件组合包 %s 返回 %s，与期望 %s 不匹配\n  请检查对应 type 的 defaults 登记", rootParam, implName, instSig.Return, needTy),
			}
		}
		subArgs := make(map[string]*ResolvedAutoArg)
		for _, p := range instSig.Params {
			if p.IsAuto {
				sub, err := c.resolveAutoRec(scope, rootParam, p.Type, nextStack, callSpan)
				if err != nil {
					return nil, err
				}
				subArgs[p.Name] = sub
			}
		}
		return &ResolvedAutoArg{
			Kind:     AutoArgPackCall,
			Name:     implName,
			TargetID: implID,
			TypeArgs: packTypeArgs,
			SubArgs:  subArgs,
		}, nil
	}
	return nil, &autoErr{code: "AUTO_ADAPTER_MISSING", msg: fmt.Sprintf("转接头 %s 类型不支持", implName)}
}

// synthesizeCodecAutoArg 传递性检查类型是否可自动合成 core.Codec[T]（带 visited 集合支持递归类型；拦截 fn / 句柄 / 未授权 sealed type）
func (c *Checker) synthesizeCodecAutoArg(scope *Scope, rootParam string, targetTy Type, stack []string, callSpan token.Span) (*ResolvedAutoArg, *autoErr) {
	subCodecs := make(map[string]*ResolvedAutoArg)
	seen := make(map[Type]bool)
	coreCodecID := stdlibID("core.Codec")

	var check func(t Type, path string) *autoErr
	check = func(t Type, path string) *autoErr {
		if t == nil || IsInvalid(t) || IsUnknown(t) {
			return nil
		}
		if seen[t] {
			return nil
		}
		switch x := t.(type) {
		case *PrimType:
			return nil
		case *TypeParam:
			// 泛型体内若外层参数提供了 core.Codec[T] = auto，可将其作为嵌套子 Codec 使用
			if scope != nil {
				codecTmpl, ok := c.res.Types[coreCodecID]
				if ok {
					needSub := Substitute(codecTmpl, map[string]Type{"T": x})
					if b, found := scope.LookupAuto(needSub); found {
						subCodecs[CanonicalTypeKey(x)] = &ResolvedAutoArg{Kind: AutoArgLocal, Name: b.Name}
						return nil
					}
				}
			}
			return &autoErr{
				code: "AUTO_ADAPTER_MISSING",
				msg:  fmt.Sprintf("无法自动合成 %s 的 core.Codec：字段 %s 包含未定泛型参数 %s\n  解决方式：在当前包形参声明 codec: core.Codec[%s] = auto", targetTy, path, x.Name, x.Name),
			}
		case *FnType:
			return &autoErr{
				code: "CODEC_FORBIDDEN_FN",
				msg:  fmt.Sprintf("拒绝为 %s 自动合成 core.Codec：字段 %s 包含不可序列化的函数名片 %s\n  函数名片禁止参与通用拆装（防执行态泄露）", targetTy, path, x),
			}
		case *ListType:
			return check(x.Elem, path+"[]")
		case *MapType:
			if err := check(x.Key, path+".<key>"); err != nil {
				return err
			}
			return check(x.Val, path+".<val>")
		case *OptType:
			return check(x.Inner, path+"?")
		case *ResType:
			if err := check(x.Ok, path+".ok"); err != nil {
				return err
			}
			return check(x.Err, path+".err")
		case *RecordType:
			if x.IsHandle {
				return &autoErr{
					code: "CODEC_FORBIDDEN_HANDLE",
					msg:  fmt.Sprintf("拒绝为 %s 自动合成 core.Codec：字段 %s 包含宿主/并发句柄 %s\n  句柄不可序列化或伪造", targetTy, path, x),
				}
			}
			if x.UnitID() == stdlibID("bytes.Bytes") {
				return nil
			}
			// 若嵌套类型本身在 defaults 中登记了自定义 core.Codec，委托给它（特别是已授权的 sealed type）
			if x.FullName != "" && x != targetTy {
				if defs := c.res.TypeDefaults[x.UnitID().String()]; defs != nil {
					if implID, exists := defs[coreCodecID]; exists {
						codecTmpl := c.res.Types[coreCodecID]
						needSub := Substitute(codecTmpl, map[string]Type{"T": x})
						sub, err := c.resolveRegisteredImpl(scope, rootParam, needSub, implID, stack, callSpan)
						if err != nil {
							return err
						}
						subCodecs[CanonicalTypeKey(x)] = sub
						return nil
					}
				}
			}
			if x.Sealed {
				return &autoErr{
					code: "CODEC_SEALED_FORBIDDEN",
					msg:  fmt.Sprintf("拒绝为 %s 自动合成 core.Codec：传递性夹带未授权的 sealed type %s（路径 %s）\n  解决方式：在 %s 同领域 defaults 中显式登记自定义 core.Codec", targetTy, x.FullName, path, x.FullName),
				}
			}
			seen[x] = true
			for _, f := range x.Fields {
				if err := check(f.Type, path+"."+f.Name); err != nil {
					return err
				}
			}
			return nil
		case *EnumType:
			if x.UnitID() == stdlibID("core.Node") {
				return nil
			}
			if x.FullName != "" && x != targetTy {
				if defs := c.res.TypeDefaults[x.UnitID().String()]; defs != nil {
					if implID, exists := defs[coreCodecID]; exists {
						codecTmpl := c.res.Types[coreCodecID]
						needSub := Substitute(codecTmpl, map[string]Type{"T": x})
						sub, err := c.resolveRegisteredImpl(scope, rootParam, needSub, implID, stack, callSpan)
						if err != nil {
							return err
						}
						subCodecs[CanonicalTypeKey(x)] = sub
						return nil
					}
				}
			}
			seen[x] = true
			for _, v := range x.Variants {
				if v.Kind == ast.VariantTuple {
					if err := check(v.TupleType, path+"."+v.Name); err != nil {
						return err
					}
				} else if v.Kind == ast.VariantRecord {
					for _, f := range v.Fields {
						if err := check(f.Type, path+"."+v.Name+"."+f.Name); err != nil {
							return err
						}
					}
				}
			}
			return nil
		}
		return nil
	}

	if err := check(targetTy, targetTy.String()); err != nil {
		return nil, err
	}
	return &ResolvedAutoArg{
		Kind:      AutoArgSynthCodec,
		CodecType: targetTy,
		SubArgs:   subCodecs,
	}, nil
}

// ResolveBridgeCodec 供 irbuild 复用主线默认转接头与自动合成 core.Codec[T] 管线（不修改 res.Diagnostics）。
func ResolveBridgeCodec(prog *loader.Program, res *Result, ty Type) (*ResolvedAutoArg, error) {
	if prog == nil || res == nil || ty == nil {
		return nil, fmt.Errorf("缺少程序或类型信息")
	}
	coreCodecID := stdlibID("core.Codec")
	codecTmpl, ok := res.Types[coreCodecID]
	if !ok {
		return nil, fmt.Errorf("内置契约 core.Codec 未加载")
	}
	tmpRes := *res
	tmpRes.Diagnostics = nil
	c := &Checker{prog: prog, res: &tmpRes}
	needTy := Substitute(codecTmpl, map[string]Type{"T": ty})
	resolved, aerr := c.resolveAutoRec(nil, "bridge", needTy, nil, token.Span{})
	if aerr != nil {
		return nil, fmt.Errorf("[%s] %s", aerr.code, aerr.msg)
	}
	if len(tmpRes.Diagnostics) > 0 {
		d := tmpRes.Diagnostics[0]
		return nil, fmt.Errorf("[%s] %s", d.Code, d.Message)
	}
	return resolved, nil
}

// checkFStringExpr 校验单行插值字符串 f"..." 并为每个 {expr} 自动解析 core.Display[T]
func (c *Checker) checkFStringExpr(scope *Scope, e *ast.FStringExpr) Type {
	if c.inData {
		c.errorf(e.Span, "DATA_CALL_FORBIDDEN", "data 静数据包顶层静态表达式禁止使用插值字符串 f\"...\"（允许在 data 内的 fn(...) 函数体中使用）")
		return TypeInvalid
	}
	dispID := stdlibID("core.Display")
	dispTpl := c.res.Types[dispID]
	var exprs []ast.Expr
	for i, part := range e.Parts {
		if !part.IsExpr || part.Expr == nil {
			continue
		}
		exprs = append(exprs, part.Expr)
		exprTy := c.checkExpr(scope, part.Expr, nil)
		if IsInvalid(exprTy) {
			continue
		}
		if ContainsUnknown(exprTy) {
			c.errorf(part.Span, "TYPE_INFERENCE_FAILED", "插值表达式类型 %s 无法推导，请先明确具体类型", exprTy)
			continue
		}
		if dispTpl == nil {
			c.errorf(part.Span, "AUTO_ADAPTER_MISSING", "内置契约 core.Display 未加载")
			continue
		}
		needTy := c.instantiateTypeFromTemplate(dispID, []Type{exprTy}, make(map[string]Type), 0)
		resolved, aerr := c.resolveAutoRec(scope, "display", needTy, nil, part.Span)
		if aerr != nil {
			if aerr.code == "AUTO_ADAPTER_MISSING" {
				c.errorf(part.Span, "AUTO_ADAPTER_MISSING", "插值字符串无法格式化 %s：缺少默认 %s 转接头\n  解决方式：在 %s 的 defaults 中登记 core.Display，或先显式转换为 str", exprTy, needTy, exprTy)
			} else {
				c.errorf(part.Span, aerr.code, "%s", aerr.msg)
			}
			continue
		}
		if c.res.AutoArgs[e] == nil {
			c.res.AutoArgs[e] = make(map[string]*ResolvedAutoArg)
		}
		c.res.AutoArgs[e][fmt.Sprintf("%d", i)] = resolved
	}
	c.checkMutExprSiblings(scope, exprs...)
	return TypeStr
}
