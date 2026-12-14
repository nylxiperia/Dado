package runtime

import (
	"dado/internal/ast"
	"dado/internal/checker"
	"dado/internal/loader"
	"fmt"
)

func makeCodecErrRes(code, msg string) *ResVal {
	return &ResVal{IsOk: false, Val: MakeCoreFail(code, msg, nil)}
}

// synthesizeCodec 为透明 type 合成 core.Codec[T] = { to_node, from_node }（规范 3.3）
// 编译器/运行时内核 0 行 JSON 代码，仅做 Dado Value <-> core.Node 通用结构树转换。
// 严禁捕获创建者 *Runtime，每次调用必须使用传入的当前协程 *Runtime 以免并发数据竞态。
func synthesizeCodec(targetTy checker.Type, subCodecs map[string]Value, typeSub map[string]checker.Type) *RecordVal {
	toNodeFn := &FnVal{
		NativeName: "to_node[" + targetTy.String() + "]",
		Native: func(callRT *Runtime, arg Value) (Value, error) {
			return callRT.encodeToNode(arg, targetTy, subCodecs)
		},
	}
	fromNodeFn := &FnVal{
		NativeName: "from_node[" + targetTy.String() + "]",
		Native: func(callRT *Runtime, arg Value) (Value, error) {
			v, errRes, err := callRT.decodeFromNode(arg, targetTy, subCodecs, typeSub)
			if err != nil {
				return nil, err
			}
			if errRes != nil {
				return errRes, nil
			}
			return &ResVal{IsOk: true, Val: v}, nil
		},
	}
	return &RecordVal{
		PackageID: loader.PkgStdlib,
		TypeName:  "core.Codec",
		Order:     []string{"to_node", "from_node"},
		Fields: map[string]Value{
			"to_node":   toNodeFn,
			"from_node": fromNodeFn,
		},
	}
}

func (rt *Runtime) callCustomCodecToNode(codecVal Value, v Value) (Value, error) {
	rec, ok := codecVal.(*RecordVal)
	if !ok {
		return nil, fmt.Errorf("自定义 core.Codec 不是记录类型")
	}
	fn, ok := rec.Fields["to_node"].(*FnVal)
	if !ok {
		return nil, fmt.Errorf("自定义 core.Codec 缺少 to_node 函数")
	}
	return rt.invokeFnSingleArg(fn, v)
}

func (rt *Runtime) callCustomCodecFromNode(codecVal Value, node Value) (Value, *ResVal, error) {
	rec, ok := codecVal.(*RecordVal)
	if !ok {
		return nil, makeCodecErrRes("CODEC_ERROR", "自定义 core.Codec 不是记录类型"), nil
	}
	fn, ok := rec.Fields["from_node"].(*FnVal)
	if !ok {
		return nil, makeCodecErrRes("CODEC_ERROR", "自定义 core.Codec 缺少 from_node 函数"), nil
	}
	res, err := rt.invokeFnSingleArg(fn, node)
	if err != nil {
		return nil, nil, err
	}
	rv, ok := res.(*ResVal)
	if !ok {
		return nil, makeCodecErrRes("CODEC_ERROR", "自定义 core.Codec.from_node 未返回 T!"), nil
	}
	if !rv.IsOk {
		if _, ok := rv.Val.(*RecordVal); ok {
			return nil, rv, nil
		}
		return nil, &ResVal{IsOk: false, Val: MakeCoreFail("CODEC_ERROR", fmt.Sprintf("%s", rv.Val), nil), Trace: rv.Trace}, nil
	}
	return rv.Val, nil, nil
}

func (rt *Runtime) invokeFnSingleArg(fn *FnVal, arg Value) (Value, error) {
	if fn.Native != nil {
		return fn.Native(rt, Freeze(arg))
	}
	names := rt.paramNamesOf(fn)
	argsMap := make(map[string]Value)
	if len(names) > 0 {
		argsMap[names[0]] = Freeze(arg)
	}
	return rt.invokeFn(fn, argsMap, nil, nil)
}

func makeNodeUnit(variant string) *EnumVal {
	return &EnumVal{PackageID: loader.PkgStdlib, TypeName: "core.Node", Variant: variant, Kind: ast.VariantUnit}
}

func makeNodeTuple(variant string, inner Value) *EnumVal {
	return &EnumVal{PackageID: loader.PkgStdlib, TypeName: "core.Node", Variant: variant, Kind: ast.VariantTuple, TupleVal: inner}
}

func makeNodeRecord(typeName string, fields []Value) *EnumVal {
	return &EnumVal{
		PackageID: loader.PkgStdlib,
		TypeName:  "core.Node",
		Variant:   "Record",
		Kind:      ast.VariantRecord,
		Order:     []string{"type_name", "fields"},
		Fields: map[string]Value{
			"type_name": &StrVal{V: typeName},
			"fields":    &ListVal{Elems: fields},
		},
	}
}

func makeNodeVariant(typeName, tag string, payload Value) *EnumVal {
	var opt Value
	if payload == nil {
		opt = &OptVal{IsSome: false}
	} else {
		opt = &OptVal{IsSome: true, Val: payload}
	}
	return &EnumVal{
		PackageID: loader.PkgStdlib,
		TypeName:  "core.Node",
		Variant:   "Variant",
		Kind:      ast.VariantRecord,
		Order:     []string{"type_name", "tag", "payload"},
		Fields: map[string]Value{
			"type_name": &StrVal{V: typeName},
			"tag":       &StrVal{V: tag},
			"payload":   opt,
		},
	}
}

func (rt *Runtime) encodeToNode(val Value, ty checker.Type, subCodecs map[string]Value) (Value, error) {
	if subCodecs != nil {
		if custom, ok := subCodecs[checker.CanonicalTypeKey(ty)]; ok {
			return rt.callCustomCodecToNode(custom, val)
		}
	}
	switch t := ty.(type) {
	case *checker.PrimType:
		switch t.Kind {
		case checker.PrimInt:
			return makeNodeTuple("Int", Freeze(val)), nil
		case checker.PrimFloat:
			return makeNodeTuple("Float", Freeze(val)), nil
		case checker.PrimBool:
			return makeNodeTuple("Bool", Freeze(val)), nil
		case checker.PrimStr:
			return makeNodeTuple("Str", Freeze(val)), nil
		case checker.PrimUnit:
			return makeNodeUnit("Null"), nil
		}
	case *checker.OptType:
		ov := val.(*OptVal)
		if !ov.IsSome {
			return makeNodeUnit("None"), nil
		}
		inner, err := rt.encodeToNode(ov.Val, t.Inner, subCodecs)
		if err != nil {
			return nil, err
		}
		return makeNodeTuple("Some", inner), nil
	case *checker.ListType:
		lv := val.(*ListVal)
		elems := make([]Value, len(lv.Elems))
		for i, el := range lv.Elems {
			n, err := rt.encodeToNode(el, t.Elem, subCodecs)
			if err != nil {
				return nil, err
			}
			elems[i] = n
		}
		return makeNodeTuple("List", &ListVal{Elems: elems}), nil
	case *checker.MapType:
		mv := val.(*MapVal)
		entries := make([]Value, len(mv.Entries))
		for i, e := range mv.Entries {
			kn, err := rt.encodeToNode(e.Key, t.Key, subCodecs)
			if err != nil {
				return nil, err
			}
			vn, err := rt.encodeToNode(e.Val, t.Val, subCodecs)
			if err != nil {
				return nil, err
			}
			entries[i] = &RecordVal{
				Order:  []string{"k", "v"},
				Fields: map[string]Value{"k": kn, "v": vn},
			}
		}
		return makeNodeTuple("Map", &ListVal{Elems: entries}), nil
	case *checker.ResType:
		rv := val.(*ResVal)
		if rv.IsOk {
			inner, err := rt.encodeToNode(rv.Val, t.Ok, subCodecs)
			if err != nil {
				return nil, err
			}
			return makeNodeVariant("Res", "ok", inner), nil
		}
		inner, err := rt.encodeToNode(rv.Val, t.Err, subCodecs)
		if err != nil {
			return nil, err
		}
		return makeNodeVariant("Res", "err", inner), nil
	case *checker.RecordType:
		if t.FullName == "bytes.Bytes" {
			return makeNodeTuple("Bytes", Freeze(val)), nil
		}
		rv := val.(*RecordVal)
		fields := make([]Value, 0, len(t.Fields))
		for _, f := range t.Fields {
			fn, err := rt.encodeToNode(rv.Fields[f.Name], f.Type, subCodecs)
			if err != nil {
				return nil, err
			}
			fields = append(fields, &RecordVal{
				Order:  []string{"name", "val"},
				Fields: map[string]Value{"name": &StrVal{V: f.Name}, "val": fn},
			})
		}
		return makeNodeRecord(t.FullName, fields), nil
	case *checker.EnumType:
		if t.FullName == "core.Node" {
			return Freeze(val), nil
		}
		ev := val.(*EnumVal)
		vSpec, exists := t.VariantByName(ev.Variant)
		if !exists {
			return nil, fmt.Errorf("编码枚举 %s 失败：未知变体 %q", t.FullName, ev.Variant)
		}
		switch vSpec.Kind {
		case ast.VariantUnit:
			return makeNodeVariant(t.FullName, ev.Variant, nil), nil
		case ast.VariantTuple:
			pn, err := rt.encodeToNode(ev.TupleVal, vSpec.TupleType, subCodecs)
			if err != nil {
				return nil, err
			}
			return makeNodeVariant(t.FullName, ev.Variant, pn), nil
		case ast.VariantRecord:
			fields := make([]Value, 0, len(vSpec.Fields))
			for _, f := range vSpec.Fields {
				fn, err := rt.encodeToNode(ev.Fields[f.Name], f.Type, subCodecs)
				if err != nil {
					return nil, err
				}
				fields = append(fields, &RecordVal{
					Order:  []string{"name", "val"},
					Fields: map[string]Value{"name": &StrVal{V: f.Name}, "val": fn},
				})
			}
			return makeNodeVariant(t.FullName, ev.Variant, makeNodeRecord("", fields)), nil
		}
	}
	return nil, fmt.Errorf("无法编码类型 %s 为 core.Node", ty)
}

func (rt *Runtime) decodeFromNode(nodeVal Value, ty checker.Type, subCodecs map[string]Value, typeSub map[string]checker.Type) (Value, *ResVal, error) {
	if subCodecs != nil {
		if custom, ok := subCodecs[checker.CanonicalTypeKey(ty)]; ok {
			return rt.callCustomCodecFromNode(custom, nodeVal)
		}
	}
	node, ok := nodeVal.(*EnumVal)
	if !ok || node.TypeName != "core.Node" {
		return nil, makeCodecErrRes("CODEC_DECODE", fmt.Sprintf("期望 core.Node，实际得到 %s", nodeVal)), nil
	}

	switch t := ty.(type) {
	case *checker.PrimType:
		switch t.Kind {
		case checker.PrimInt:
			if node.Variant == "Int" {
				return Freeze(node.TupleVal), nil, nil
			}
			return nil, makeCodecErrRes("CODEC_TYPE_MISMATCH", fmt.Sprintf("期望 int，实际节点为 core.Node.%s", node.Variant)), nil
		case checker.PrimFloat:
			if node.Variant == "Float" {
				return Freeze(node.TupleVal), nil, nil
			}
			if node.Variant == "Int" {
				return &FloatVal{V: float64(node.TupleVal.(*IntVal).V)}, nil, nil
			}
			return nil, makeCodecErrRes("CODEC_TYPE_MISMATCH", fmt.Sprintf("期望 float，实际节点为 core.Node.%s", node.Variant)), nil
		case checker.PrimBool:
			if node.Variant == "Bool" {
				return Freeze(node.TupleVal), nil, nil
			}
			return nil, makeCodecErrRes("CODEC_TYPE_MISMATCH", fmt.Sprintf("期望 bool，实际节点为 core.Node.%s", node.Variant)), nil
		case checker.PrimStr:
			if node.Variant == "Str" {
				return Freeze(node.TupleVal), nil, nil
			}
			return nil, makeCodecErrRes("CODEC_TYPE_MISMATCH", fmt.Sprintf("期望 str，实际节点为 core.Node.%s", node.Variant)), nil
		case checker.PrimUnit:
			if node.Variant == "Null" {
				return Unit, nil, nil
			}
			return nil, makeCodecErrRes("CODEC_TYPE_MISMATCH", fmt.Sprintf("期望 () / Null，实际节点为 core.Node.%s", node.Variant)), nil
		}

	case *checker.OptType:
		if node.Variant == "None" || node.Variant == "Null" {
			return &OptVal{IsSome: false}, nil, nil
		}
		if node.Variant == "Some" {
			v, failRes, err := rt.decodeFromNode(node.TupleVal, t.Inner, subCodecs, typeSub)
			if err != nil || failRes != nil {
				return nil, failRes, err
			}
			return &OptVal{IsSome: true, Val: v}, nil, nil
		}
		// 兼容 JSON 直接值（如 JSON 里的 42 直接解码为 int? -> some(42)）
		v, failRes, err := rt.decodeFromNode(nodeVal, t.Inner, subCodecs, typeSub)
		if err != nil || failRes != nil {
			return nil, failRes, err
		}
		return &OptVal{IsSome: true, Val: v}, nil, nil

	case *checker.ListType:
		if node.Variant != "List" {
			return nil, makeCodecErrRes("CODEC_TYPE_MISMATCH", fmt.Sprintf("期望 list（core.Node.List），实际得到 core.Node.%s", node.Variant)), nil
		}
		lv := node.TupleVal.(*ListVal)
		elems := make([]Value, len(lv.Elems))
		for i, el := range lv.Elems {
			v, failRes, err := rt.decodeFromNode(el, t.Elem, subCodecs, typeSub)
			if err != nil || failRes != nil {
				return nil, failRes, err
			}
			elems[i] = v
		}
		return &ListVal{Elems: elems}, nil, nil

	case *checker.MapType:
		if node.Variant == "Map" {
			lv := node.TupleVal.(*ListVal)
			mv := &MapVal{}
			for _, item := range lv.Elems {
				entry := item.(*RecordVal)
				kv, failRes, err := rt.decodeFromNode(entry.Fields["k"], t.Key, subCodecs, typeSub)
				if err != nil || failRes != nil {
					return nil, failRes, err
				}
				vv, failRes, err := rt.decodeFromNode(entry.Fields["v"], t.Val, subCodecs, typeSub)
				if err != nil || failRes != nil {
					return nil, failRes, err
				}
				mv.Set(kv, vv)
			}
			return mv, nil, nil
		}
		if node.Variant == "Record" {
			// 允许将 JSON 对象（Record 节点）解码为 map[str, V]
			lv := node.Fields["fields"].(*ListVal)
			mv := &MapVal{}
			for _, item := range lv.Elems {
				fRec := item.(*RecordVal)
				kv, failRes, err := rt.decodeFromNode(makeNodeTuple("Str", fRec.Fields["name"]), t.Key, subCodecs, typeSub)
				if err != nil || failRes != nil {
					return nil, failRes, err
				}
				vv, failRes, err := rt.decodeFromNode(fRec.Fields["val"], t.Val, subCodecs, typeSub)
				if err != nil || failRes != nil {
					return nil, failRes, err
				}
				mv.Set(kv, vv)
			}
			return mv, nil, nil
		}
		return nil, makeCodecErrRes("CODEC_TYPE_MISMATCH", fmt.Sprintf("期望 map（core.Node.Map），实际得到 core.Node.%s", node.Variant)), nil

	case *checker.ResType:
		var tag string
		var payload Value
		switch node.Variant {
		case "Variant":
			tag = node.Fields["tag"].(*StrVal).V
			payOpt := node.Fields["payload"].(*OptVal)
			if payOpt.IsSome {
				payload = payOpt.Val
			}
		case "Record", "Map":
			fm, fail := extractNodeFieldMap(node)
			if fail != nil {
				return nil, &ResVal{IsOk: false, Val: fail}, nil
			}
			tagNode, ok := fm["$tag"]
			if !ok {
				return nil, makeCodecErrRes("CODEC_MISSING_TAG", "解码 T! 缺少 $tag 字段"), nil
			}
			tagEnum, ok := tagNode.(*EnumVal)
			if !ok || tagEnum.Variant != "Str" {
				return nil, makeCodecErrRes("CODEC_TYPE_MISMATCH", "T! 的 $tag 必须为字符串"), nil
			}
			tag = tagEnum.TupleVal.(*StrVal).V
			if valNode, hasVal := fm["$val"]; hasVal {
				payload = valNode
			} else {
				payload = nodeVal
			}
		default:
			return nil, makeCodecErrRes("CODEC_TYPE_MISMATCH", fmt.Sprintf("期望 T! 变体或对象节点，实际得到 core.Node.%s", node.Variant)), nil
		}
		if payload == nil {
			return nil, makeCodecErrRes("CODEC_MISSING_PAYLOAD", "T! 节点缺少载荷"), nil
		}
		if tag == "ok" {
			v, failRes, err := rt.decodeFromNode(payload, t.Ok, subCodecs, typeSub)
			if err != nil || failRes != nil {
				return nil, failRes, err
			}
			return &ResVal{IsOk: true, Val: v}, nil, nil
		}
		if tag == "err" {
			v, failRes, err := rt.decodeFromNode(payload, t.Err, subCodecs, typeSub)
			if err != nil || failRes != nil {
				return nil, failRes, err
			}
			return &ResVal{IsOk: false, Val: v}, nil, nil
		}
		return nil, makeCodecErrRes("CODEC_UNKNOWN_VARIANT", fmt.Sprintf("未知 T! 标签 %q", tag)), nil

	case *checker.RecordType:
		if t.FullName == "bytes.Bytes" {
			if node.Variant == "Bytes" {
				return Freeze(node.TupleVal), nil, nil
			}
			if node.Variant == "List" {
				lv := node.TupleVal.(*ListVal)
				elems := make([]Value, len(lv.Elems))
				for i, el := range lv.Elems {
					en, ok := el.(*EnumVal)
					if !ok || en.Variant != "Int" {
						return nil, makeCodecErrRes("CODEC_TYPE_MISMATCH", "bytes.Bytes 数组元素必须为整数"), nil
					}
					bv := en.TupleVal.(*IntVal).V
					if bv < 0 || bv > 255 {
						return nil, makeCodecErrRes("CODEC_RANGE", fmt.Sprintf("字节值越界: %d (要求 0..255)", bv)), nil
					}
					elems[i] = &IntVal{V: bv}
				}
				return &RecordVal{
					PackageID: loader.PkgStdlib,
					TypeName:  "bytes.Bytes",
					Order:     []string{"raw"},
					Fields:    map[string]Value{"raw": &ListVal{Elems: elems}},
				}, nil, nil
			}
			return nil, makeCodecErrRes("CODEC_TYPE_MISMATCH", fmt.Sprintf("期望 bytes.Bytes，实际得到 core.Node.%s", node.Variant)), nil
		}
		fieldMap, fail := extractNodeFieldMap(node)
		if fail != nil {
			return nil, &ResVal{IsOk: false, Val: fail}, nil
		}
		rec := &RecordVal{
			PackageID: t.PackageID,
			TypeName:  t.FullName,
			Order:     make([]string, 0, len(t.Fields)),
			Fields:    make(map[string]Value, len(t.Fields)),
		}
		dispName := t.FullName
		if dispName == "" {
			dispName = "rec"
		}
		for _, f := range t.Fields {
			fvNode, exists := fieldMap[f.Name]
			if !exists {
				if isOptionalCodecField(f.Type, typeSub) {
					rec.Order = append(rec.Order, f.Name)
					rec.Fields[f.Name] = &OptVal{IsSome: false}
					continue
				}
				return nil, makeCodecErrRes("CODEC_MISSING_FIELD", fmt.Sprintf("解码 %s 缺少必填字段 %q", dispName, f.Name)), nil
			}
			fv, failRes, err := rt.decodeFromNode(fvNode, f.Type, subCodecs, typeSub)
			if err != nil || failRes != nil {
				return nil, failRes, err
			}
			rec.Order = append(rec.Order, f.Name)
			rec.Fields[f.Name] = fv
		}
		return rec, nil, nil

	case *checker.EnumType:
		if t.FullName == "core.Node" {
			return Freeze(nodeVal), nil, nil
		}
		var tag string
		var payload Value
		switch node.Variant {
		case "Variant":
			tag = node.Fields["tag"].(*StrVal).V
			payOpt := node.Fields["payload"].(*OptVal)
			if payOpt.IsSome {
				payload = payOpt.Val
			}
		case "Str":
			// 兼容 JSON 纯标签字符串（如 "Pending"）
			tag = node.TupleVal.(*StrVal).V
		case "Record", "Map":
			// 兼容 JSON 变体对象：{"$tag": "Failed", "$val": "..."} 或 {"$tag": "Paid", "amount": 100, ...}
			fm, fail := extractNodeFieldMap(node)
			if fail != nil {
				return nil, &ResVal{IsOk: false, Val: fail}, nil
			}
			tagNode, ok := fm["$tag"]
			if !ok {
				return nil, makeCodecErrRes("CODEC_MISSING_TAG", fmt.Sprintf("解码枚举 %s 缺少 $tag 字段", t.FullName)), nil
			}
			tagEnum, ok := tagNode.(*EnumVal)
			if !ok || tagEnum.Variant != "Str" {
				return nil, makeCodecErrRes("CODEC_TYPE_MISMATCH", fmt.Sprintf("枚举 %s 的 $tag 必须为字符串", t.FullName)), nil
			}
			tag = tagEnum.TupleVal.(*StrVal).V
			if valNode, hasVal := fm["$val"]; hasVal {
				payload = valNode
			} else {
				payload = nodeVal
			}
		default:
			return nil, makeCodecErrRes("CODEC_TYPE_MISMATCH", fmt.Sprintf("期望枚举 %s 节点，实际得到 core.Node.%s", t.FullName, node.Variant)), nil
		}

		vSpec, exists := t.VariantByName(tag)
		if !exists {
			return nil, makeCodecErrRes("CODEC_UNKNOWN_VARIANT", fmt.Sprintf("枚举 %s 不存在变体 %q", t.FullName, tag)), nil
		}
		switch vSpec.Kind {
		case ast.VariantUnit:
			return &EnumVal{PackageID: t.PackageID, TypeName: t.FullName, Variant: tag, Kind: ast.VariantUnit}, nil, nil
		case ast.VariantTuple:
			if payload == nil {
				return nil, makeCodecErrRes("CODEC_MISSING_PAYLOAD", fmt.Sprintf("枚举变体 %s.%s 缺少载荷", t.FullName, tag)), nil
			}
			pv, failRes, err := rt.decodeFromNode(payload, vSpec.TupleType, subCodecs, typeSub)
			if err != nil || failRes != nil {
				return nil, failRes, err
			}
			return &EnumVal{PackageID: t.PackageID, TypeName: t.FullName, Variant: tag, Kind: ast.VariantTuple, TupleVal: pv}, nil, nil
		case ast.VariantRecord:
			if payload == nil {
				return nil, makeCodecErrRes("CODEC_MISSING_PAYLOAD", fmt.Sprintf("枚举记录变体 %s.%s 缺少字段载荷", t.FullName, tag)), nil
			}
			payEnum, ok := payload.(*EnumVal)
			if !ok {
				return nil, makeCodecErrRes("CODEC_TYPE_MISMATCH", fmt.Sprintf("枚举记录变体 %s.%s 载荷不是 core.Node", t.FullName, tag)), nil
			}
			fm, fail := extractNodeFieldMap(payEnum)
			if fail != nil {
				return nil, &ResVal{IsOk: false, Val: fail}, nil
			}
			ev := &EnumVal{
				PackageID: t.PackageID,
				TypeName:  t.FullName,
				Variant:   tag,
				Kind:      ast.VariantRecord,
				Order:     make([]string, 0, len(vSpec.Fields)),
				Fields:    make(map[string]Value, len(vSpec.Fields)),
			}
			for _, f := range vSpec.Fields {
				fvNode, exists := fm[f.Name]
				if !exists {
					if isOptionalCodecField(f.Type, typeSub) {
						ev.Order = append(ev.Order, f.Name)
						ev.Fields[f.Name] = &OptVal{IsSome: false}
						continue
					}
					return nil, makeCodecErrRes("CODEC_MISSING_FIELD", fmt.Sprintf("解码 %s.%s 缺少必填字段 %q", t.FullName, tag, f.Name)), nil
				}
				fv, failRes, err := rt.decodeFromNode(fvNode, f.Type, subCodecs, typeSub)
				if err != nil || failRes != nil {
					return nil, failRes, err
				}
				ev.Order = append(ev.Order, f.Name)
				ev.Fields[f.Name] = fv
			}
			return ev, nil, nil
		}
	}
	return nil, makeCodecErrRes("CODEC_DECODE", fmt.Sprintf("无法解码为类型 %s", ty)), nil
}

func isOptionalCodecField(ty checker.Type, typeSub map[string]checker.Type) bool {
	if len(typeSub) > 0 {
		ty = checker.Substitute(ty, typeSub)
	}
	_, isOpt := ty.(*checker.OptType)
	return isOpt
}

func extractNodeFieldMap(node *EnumVal) (map[string]Value, *RecordVal) {
	out := make(map[string]Value)
	switch node.Variant {
	case "Record":
		lv := node.Fields["fields"].(*ListVal)
		for _, item := range lv.Elems {
			rec := item.(*RecordVal)
			name := rec.Fields["name"].(*StrVal).V
			out[name] = rec.Fields["val"]
		}
		return out, nil
	case "Map":
		lv := node.TupleVal.(*ListVal)
		for _, item := range lv.Elems {
			entry := item.(*RecordVal)
			kNode := entry.Fields["k"].(*EnumVal)
			if kNode.Variant != "Str" {
				return nil, MakeCoreFail("CODEC_TYPE_MISMATCH", "记录字段键必须为字符串", nil)
			}
			out[kNode.TupleVal.(*StrVal).V] = entry.Fields["v"]
		}
		return out, nil
	default:
		return nil, MakeCoreFail("CODEC_TYPE_MISMATCH", fmt.Sprintf("期望记录/对象节点，实际得到 core.Node.%s", node.Variant), nil)
	}
}
