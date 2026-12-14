package runtime

import (
	"dado/internal/ast"
	"dado/internal/checker"
	"dado/internal/loader"
	"fmt"
	"math"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"time"
	"unicode/utf8"
)

// defaultGoHostRegistry 注册 Go 宿主侧可供 dado.dado 显式绑定的原生符号表（不再写死业务 bridge 名）
func defaultGoHostRegistry() map[string]HostBridgeFn {
	return map[string]HostBridgeFn{
		"go.io.println": func(rt *Runtime, args map[string]Value, _ map[string]*mutTarget) (Value, error) {
			rt.shared.stdoutMu.Lock()
			defer rt.shared.stdoutMu.Unlock()
			var text string
			if v, ok := args["text"].(*StrVal); ok {
				text = v.V
			} else if v, ok := args["msg"].(*StrVal); ok {
				text = v.V
			}
			fmt.Fprintln(rt.Stdout, text)
			return Unit, nil
		},
		"go.time.now_ms": func(_ *Runtime, _ map[string]Value, _ map[string]*mutTarget) (Value, error) {
			return &IntVal{V: time.Now().UTC().UnixMilli()}, nil
		},
		"go.fs.read_text": func(rt *Runtime, args map[string]Value, _ map[string]*mutTarget) (Value, error) {
			p := args["path"].(*StrVal).V
			target := p
			if !filepath.IsAbs(target) && rt.WorkDir != "" {
				candidate := filepath.Join(rt.WorkDir, p)
				if _, err := os.Stat(candidate); err == nil {
					target = candidate
				}
			}
			data, err := os.ReadFile(target)
			if err != nil {
				return &ResVal{IsOk: false, Val: MakeCoreFail("IO_READ", err.Error(), nil)}, nil
			}
			return &ResVal{IsOk: true, Val: &StrVal{V: string(data)}}, nil
		},
		"go.os.env_get": func(_ *Runtime, args map[string]Value, _ map[string]*mutTarget) (Value, error) {
			key := args["key"].(*StrVal).V
			if val, ok := os.LookupEnv(key); ok {
				return &OptVal{IsSome: true, Val: &StrVal{V: val}}, nil
			}
			return &OptVal{IsSome: false}, nil
		},
		// 测试专用违约宿主符号：用于端到端验证 bridge 门口运行时安检
		"go.test.bad_type": func(_ *Runtime, _ map[string]Value, _ map[string]*mutTarget) (Value, error) {
			return &StrVal{V: "wrong-type"}, nil
		},
		"go.test.bad_utf8": func(_ *Runtime, _ map[string]Value, _ map[string]*mutTarget) (Value, error) {
			return &StrVal{V: string([]byte{0xff, 0xfe, 0xfd})}, nil
		},
		"go.test.nil_val": func(_ *Runtime, _ map[string]Value, _ map[string]*mutTarget) (Value, error) {
			return nil, nil
		},
		"go.test.overflow_int": func(_ *Runtime, _ map[string]Value, _ map[string]*mutTarget) (Value, error) {
			return &HostOverflowIntVal{Raw: "9223372036854775808"}, nil
		},
		"go.test.panic": func(_ *Runtime, _ map[string]Value, _ map[string]*mutTarget) (Value, error) {
			panic("simulated host crash")
		},
		"go.test.bad_handle": func(_ *Runtime, _ map[string]Value, _ map[string]*mutTarget) (Value, error) {
			return &HandleVal{TypeName: "forged.Handle", ID: "999"}, nil
		},
		"go.test.wrong_pkg_record": func(_ *Runtime, _ map[string]Value, _ map[string]*mutTarget) (Value, error) {
			return &RecordVal{
				PackageID: "dep:other",
				TypeName:  "b.Item",
				Order:     []string{"v"},
				Fields:    map[string]Value{"v": &IntVal{V: 1}},
			}, nil
		},
		"go.test.wrong_pkg_enum": func(_ *Runtime, _ map[string]Value, _ map[string]*mutTarget) (Value, error) {
			return &EnumVal{
				PackageID: "dep:other",
				TypeName:  "b.State",
				Variant:   "Ok",
				Kind:      ast.VariantUnit,
			}, nil
		},
		"go.test.wrong_pkg_handle": func(_ *Runtime, _ map[string]Value, _ map[string]*mutTarget) (Value, error) {
			return &HandleVal{
				PackageID: "dep:other",
				TypeName:  "b.MyHandle",
				ID:        "fake-handle",
			}, nil
		},
	}
}

// callBridge 统一调度内置原子原语与 dado.dado 显式接线外部宿主 bridge，并对所有返回值执行严格运行时门口安检（规范 5.2）
func (rt *Runtime) callBridge(u *ast.Unit, args map[string]Value, mutTargets map[string]*mutTarget, callRetTy checker.Type) (val Value, err error) {
	name := u.FullName()
	uid := u.ID()
	expectedRet := callRetTy
	if expectedRet == nil {
		if sig := rt.Checked.UnitSigs[uid]; sig != nil {
			expectedRet = sig.Return
		}
	}

	// 门口异常捕获：宿主代码 panic 绝不击穿解释器，转为具名 bridge 错误或 core.Fail
	defer func() {
		if r := recover(); r != nil {
			if resTy, ok := expectedRet.(*checker.ResType); ok && checker.IsCoreFail(resTy.Err) {
				val = &ResVal{
					IsOk: false,
					Val:  MakeCoreFail("BRIDGE_PANIC", fmt.Sprintf("bridge %s 宿主异常: %v", name, r), nil),
				}
				err = nil
			} else {
				val = nil
				err = fmt.Errorf("[BRIDGE_CONTRACT_VIOLATION] bridge %s 触发宿主异常: %v", name, r)
			}
		}
	}()

	if u.PackageID == loader.PkgStdlib {
		val, err = rt.callStdlibPrimitive(name, args, mutTargets, expectedRet)
	} else {
		target := rt.Target
		if target == "" {
			target = "go"
		}
		sym, ok := rt.Checked.Bridges[uid]
		if !ok || sym == "" {
			return nil, fmt.Errorf("[BRIDGE_UNWIRED] bridge %s 未在 dado.dado 的 bridges[%q] 接线表中声明绑定", name, target)
		}
		hostFn, exists := rt.HostRegistry[sym]
		if !exists {
			return nil, fmt.Errorf("[BRIDGE_HOST_SYMBOL_MISSING] bridge %s 绑定的宿主符号 %q 未在 %s 宿主运行时注册", name, sym, target)
		}
		t0 := rt.perfBridgeStart()
		val, err = hostFn(rt, args, mutTargets)
		rt.perfBridgeEnd(t0)
	}
	if err != nil {
		return nil, err
	}

	// 门口运行时安检：严格核验穿过 bridge 返回 Dado 世界的值（非空、类型、64 位整数范围、UTF-8、句柄标签）
	if expectedRet != nil {
		if vErr := rt.inspectBridgeValue(name, val, expectedRet); vErr != nil {
			return nil, vErr
		}
	}
	return val, nil
}

// inspectAnyValue 在泛型参数未完全具体化时对任意值做递归深查（非空、非溢出、合法 UTF-8）
func (rt *Runtime) inspectAnyValue(bridgeName string, val Value) error {
	if val == nil {
		return fmt.Errorf("[BRIDGE_CONTRACT_VIOLATION] bridge %s 违反返回契约：返回了空指针 (nil)", bridgeName)
	}
	if ov, isOv := val.(*HostOverflowIntVal); isOv {
		return fmt.Errorf("[BRIDGE_INT64_OVERFLOW] bridge %s 违反返回契约：宿主整数 %s 超出 64 位有符号整数范围", bridgeName, ov.Raw)
	}
	switch x := val.(type) {
	case *StrVal:
		if !utf8.ValidString(x.V) {
			return fmt.Errorf("[BRIDGE_INVALID_UTF8] bridge %s 违反返回契约：字符串包含非法 UTF-8 字节序列", bridgeName)
		}
	case *ListVal:
		for _, el := range x.Elems {
			if err := rt.inspectAnyValue(bridgeName, el); err != nil {
				return err
			}
		}
	case *MapVal:
		for _, en := range x.Entries {
			if err := rt.inspectAnyValue(bridgeName, en.Key); err != nil {
				return err
			}
			if err := rt.inspectAnyValue(bridgeName, en.Val); err != nil {
				return err
			}
		}
	case *OptVal:
		if x.IsSome {
			return rt.inspectAnyValue(bridgeName, x.Val)
		}
	case *ResVal:
		return rt.inspectAnyValue(bridgeName, x.Val)
	case *RecordVal:
		for _, k := range x.Order {
			if err := rt.inspectAnyValue(bridgeName, x.Fields[k]); err != nil {
				return err
			}
		}
	case *EnumVal:
		if x.Kind == ast.VariantTuple {
			return rt.inspectAnyValue(bridgeName, x.TupleVal)
		}
		if x.Kind == ast.VariantRecord {
			for _, k := range x.Order {
				if err := rt.inspectAnyValue(bridgeName, x.Fields[k]); err != nil {
					return err
				}
			}
		}
	}
	return nil
}

// inspectBridgeValue 对 bridge 返回值做递归契约安检（规范 5.2）
func (rt *Runtime) inspectBridgeValue(bridgeName string, val Value, expected checker.Type) error {
	if val == nil {
		return fmt.Errorf("[BRIDGE_CONTRACT_VIOLATION] bridge %s 违反返回契约：返回了空指针 (nil)", bridgeName)
	}
	if ov, isOv := val.(*HostOverflowIntVal); isOv {
		return fmt.Errorf("[BRIDGE_INT64_OVERFLOW] bridge %s 违反返回契约：宿主整数 %s 超出 64 位有符号整数范围", bridgeName, ov.Raw)
	}
	if expected == nil || checker.IsInvalid(expected) || checker.IsUnknown(expected) {
		return rt.inspectAnyValue(bridgeName, val)
	}
	switch t := expected.(type) {
	case *checker.TypeParam:
		return rt.inspectAnyValue(bridgeName, val)
	case *checker.FnType:
		if _, ok := val.(*FnVal); !ok {
			return fmt.Errorf("[BRIDGE_CONTRACT_VIOLATION] bridge %s 违反返回契约：期望函数名片 %s，实际得到 %T", bridgeName, t, val)
		}
		return nil
	case *checker.PrimType:
		switch t.Kind {
		case checker.PrimInt:
			if _, ok := val.(*IntVal); !ok {
				return fmt.Errorf("[BRIDGE_CONTRACT_VIOLATION] bridge %s 违反返回契约：期望 int，实际得到 %T (%s)", bridgeName, val, val)
			}
		case checker.PrimFloat:
			if _, ok := val.(*FloatVal); !ok {
				return fmt.Errorf("[BRIDGE_CONTRACT_VIOLATION] bridge %s 违反返回契约：期望 float，实际得到 %T (%s)", bridgeName, val, val)
			}
		case checker.PrimBool:
			if _, ok := val.(*BoolVal); !ok {
				return fmt.Errorf("[BRIDGE_CONTRACT_VIOLATION] bridge %s 违反返回契约：期望 bool，实际得到 %T (%s)", bridgeName, val, val)
			}
		case checker.PrimStr:
			sv, ok := val.(*StrVal)
			if !ok {
				return fmt.Errorf("[BRIDGE_CONTRACT_VIOLATION] bridge %s 违反返回契约：期望 str，实际得到 %T (%s)", bridgeName, val, val)
			}
			if !utf8.ValidString(sv.V) {
				return fmt.Errorf("[BRIDGE_INVALID_UTF8] bridge %s 违反返回契约：返回字符串包含非法 UTF-8 字节序列", bridgeName)
			}
		case checker.PrimUnit:
			if _, ok := val.(*UnitVal); !ok {
				return fmt.Errorf("[BRIDGE_CONTRACT_VIOLATION] bridge %s 违反返回契约：期望 ()，实际得到 %T (%s)", bridgeName, val, val)
			}
		}
		return nil
	case *checker.OptType:
		ov, ok := val.(*OptVal)
		if !ok {
			return fmt.Errorf("[BRIDGE_CONTRACT_VIOLATION] bridge %s 违反返回契约：期望 %s，实际得到 %T", bridgeName, t, val)
		}
		if ov.IsSome {
			return rt.inspectBridgeValue(bridgeName, ov.Val, t.Inner)
		}
		return nil
	case *checker.ResType:
		rv, ok := val.(*ResVal)
		if !ok {
			return fmt.Errorf("[BRIDGE_CONTRACT_VIOLATION] bridge %s 违反返回契约：期望 %s，实际得到 %T", bridgeName, t, val)
		}
		if rv.IsOk {
			return rt.inspectBridgeValue(bridgeName, rv.Val, t.Ok)
		}
		return rt.inspectBridgeValue(bridgeName, rv.Val, t.Err)
	case *checker.ListType:
		lv, ok := val.(*ListVal)
		if !ok {
			return fmt.Errorf("[BRIDGE_CONTRACT_VIOLATION] bridge %s 违反返回契约：期望 %s，实际得到 %T", bridgeName, t, val)
		}
		for _, el := range lv.Elems {
			if err := rt.inspectBridgeValue(bridgeName, el, t.Elem); err != nil {
				return err
			}
		}
		return nil
	case *checker.MapType:
		mv, ok := val.(*MapVal)
		if !ok {
			return fmt.Errorf("[BRIDGE_CONTRACT_VIOLATION] bridge %s 违反返回契约：期望 %s，实际得到 %T", bridgeName, t, val)
		}
		for _, en := range mv.Entries {
			if err := rt.inspectBridgeValue(bridgeName, en.Key, t.Key); err != nil {
				return err
			}
			if err := rt.inspectBridgeValue(bridgeName, en.Val, t.Val); err != nil {
				return err
			}
		}
		return nil
	case *checker.RecordType:
		if t.IsHandle {
			hv, ok := val.(*HandleVal)
			if !ok {
				return fmt.Errorf("[BRIDGE_INVALID_HANDLE] bridge %s 违反返回契约：期望句柄 %s，实际得到 %T", bridgeName, t.FullName, val)
			}
			if hv.TypeName != t.FullName || (t.PackageID != "" && hv.PackageID != t.PackageID) || hv.ID == "" {
				return fmt.Errorf("[BRIDGE_INVALID_HANDLE] bridge %s 违反返回契约：句柄标签 %q (%s) 与期望类型 %s (%s) 不匹配", bridgeName, hv.TypeName, hv.PackageID, t.FullName, t.PackageID)
			}
			return nil
		}
		if hv, isHandle := val.(*HandleVal); isHandle {
			return fmt.Errorf("[BRIDGE_INVALID_HANDLE] bridge %s 违反返回契约：期望普通记录 %s，实际宿主返回了伪造句柄 %q", bridgeName, t.FullName, hv.TypeName)
		}
		rv, ok := val.(*RecordVal)
		if !ok {
			return fmt.Errorf("[BRIDGE_CONTRACT_VIOLATION] bridge %s 违反返回契约：期望记录 %s，实际得到 %T", bridgeName, t, val)
		}
		if t.FullName != "" && (rv.TypeName != t.FullName || (t.PackageID != "" && rv.PackageID != t.PackageID)) {
			return fmt.Errorf("[BRIDGE_CONTRACT_VIOLATION] bridge %s 违反返回契约：期望记录 %s (%s)，实际得到 %s (%s)", bridgeName, t.FullName, t.PackageID, rv.TypeName, rv.PackageID)
		}
		for _, f := range t.Fields {
			fv, exists := rv.Fields[f.Name]
			if !exists {
				return fmt.Errorf("[BRIDGE_CONTRACT_VIOLATION] bridge %s 违反返回契约：记录 %s 缺少字段 %q", bridgeName, t, f.Name)
			}
			if err := rt.inspectBridgeValue(bridgeName, fv, f.Type); err != nil {
				return err
			}
		}
		return nil
	case *checker.EnumType:
		ev, ok := val.(*EnumVal)
		if !ok || ev.TypeName != t.FullName || (t.PackageID != "" && ev.PackageID != t.PackageID) {
			return fmt.Errorf("[BRIDGE_CONTRACT_VIOLATION] bridge %s 违反返回契约：期望枚举 %s (%s)，实际得到 %T", bridgeName, t.FullName, t.PackageID, val)
		}
		vSpec, exists := t.VariantByName(ev.Variant)
		if !exists {
			return fmt.Errorf("[BRIDGE_CONTRACT_VIOLATION] bridge %s 违反返回契约：枚举 %s 不存在变体 %q", bridgeName, t.FullName, ev.Variant)
		}
		if ev.Kind != vSpec.Kind {
			return fmt.Errorf("[BRIDGE_CONTRACT_VIOLATION] bridge %s 违反返回契约：枚举变体 %s.%s 载荷形态与定义不匹配", bridgeName, t.FullName, ev.Variant)
		}
		switch vSpec.Kind {
		case ast.VariantTuple:
			return rt.inspectBridgeValue(bridgeName, ev.TupleVal, vSpec.TupleType)
		case ast.VariantRecord:
			for _, f := range vSpec.Fields {
				fv, exists := ev.Fields[f.Name]
				if !exists {
					return fmt.Errorf("[BRIDGE_CONTRACT_VIOLATION] bridge %s 违反返回契约：枚举变体 %s.%s 缺少字段 %q", bridgeName, t.FullName, ev.Variant, f.Name)
				}
				if err := rt.inspectBridgeValue(bridgeName, fv, f.Type); err != nil {
					return err
				}
			}
		}
		return nil
	}
	return nil
}

// callStdlibPrimitive 仅保留不可再减的最小 Go 原子内置原语
func (rt *Runtime) callStdlibPrimitive(name string, args map[string]Value, mutTargets map[string]*mutTarget, expectedRet checker.Type) (Value, error) {
	switch name {
	// 1. 原始类型转换与调试脱敏原子原语
	case "core.debug_str":
		return &StrVal{V: rt.sanitizeValue(args["val"])}, nil
	case "core.with_cleanup":
		return rt.primCoreWithCleanup(args["work"].(*FnVal), args["cleanup"].(*FnVal), expectedRet)
	case "int.to_str":
		return &StrVal{V: strconv.FormatInt(args["val"].(*IntVal).V, 10)}, nil
	case "int.to_float":
		return &FloatVal{V: float64(args["val"].(*IntVal).V)}, nil
	case "float.to_str":
		return &StrVal{V: strconv.FormatFloat(args["val"].(*FloatVal).V, 'g', -1, 64)}, nil
	case "float.to_int":
		f := args["val"].(*FloatVal).V
		if math.IsNaN(f) || math.IsInf(f, 0) {
			return nil, fmt.Errorf("[FLOAT_CONVERT] float.to_int 无法转换 NaN 或 Inf")
		}
		return &IntVal{V: int64(f)}, nil
	case "str.to_int":
		s := args["text"].(*StrVal).V
		n, err := strconv.ParseInt(strings.TrimSpace(s), 10, 64)
		if err != nil {
			return &ResVal{IsOk: false, Val: MakeCoreFail("PARSE_INT", fmt.Sprintf("无法将 %q 转为 int", s), nil)}, nil
		}
		return &ResVal{IsOk: true, Val: &IntVal{V: n}}, nil
	case "str.to_float":
		s := args["text"].(*StrVal).V
		f, err := strconv.ParseFloat(strings.TrimSpace(s), 64)
		if err != nil || math.IsNaN(f) || math.IsInf(f, 0) {
			return &ResVal{IsOk: false, Val: MakeCoreFail("PARSE_FLOAT", fmt.Sprintf("无法将 %q 转为有限 float", s), nil)}, nil
		}
		return &ResVal{IsOk: true, Val: &FloatVal{V: f}}, nil

	// 2. 字符串 UTF-8 底层原子原语
	case "str.len_chars":
		sv := args["text"].(*StrVal)
		if sv.isASCII() {
			return &IntVal{V: int64(len(sv.V))}, nil
		}
		return &IntVal{V: int64(len(sv.getRunes()))}, nil
	case "str.chars":
		sv := args["text"].(*StrVal)
		s := sv.V
		if len(s) == 0 {
			return &ListVal{}, nil
		}
		if sv.isASCII() {
			elems := make([]Value, len(s))
			for i := 0; i < len(s); i++ {
				ch := &StrVal{V: s[i : i+1]}
				ch.asciiState.Store(1)
				elems[i] = ch
			}
			return &ListVal{Elems: elems}, nil
		}
		runes := sv.getRunes()
		elems := make([]Value, len(runes))
		for i, r := range runes {
			ch := &StrVal{V: string(r)}
			if r < utf8.RuneSelf {
				ch.asciiState.Store(1)
			} else {
				ch.asciiState.Store(2)
			}
			elems[i] = ch
		}
		return &ListVal{Elems: elems}, nil
	case "str.len_bytes":
		return &IntVal{V: int64(len(args["text"].(*StrVal).V))}, nil
	case "str.to_lower":
		return &StrVal{V: strings.ToLower(args["text"].(*StrVal).V)}, nil
	case "str.to_upper":
		return &StrVal{V: strings.ToUpper(args["text"].(*StrVal).V)}, nil
	case "str.slice_chars":
		sv := args["text"].(*StrVal)
		s := sv.V
		start := args["start"].(*IntVal).V
		end := args["end"].(*IntVal).V
		if sv.isASCII() {
			// 纯 ASCII O(1) 字节切片快路径（次中层规范 3.1）
			n := int64(len(s))
			if start < 0 || end < 0 || start > end || end > n {
				return nil, fmt.Errorf("[INDEX_OUT_OF_BOUNDS] str.slice_chars 区间越界: start=%d, end=%d, len=%d", start, end, n)
			}
			out := &StrVal{V: s[start:end]}
			out.asciiState.Store(1)
			return out, nil
		}
		runes := sv.getRunes()
		n := int64(len(runes))
		if start < 0 || end < 0 || start > end || end > n {
			return nil, fmt.Errorf("[INDEX_OUT_OF_BOUNDS] str.slice_chars 区间越界: start=%d, end=%d, len=%d", start, end, n)
		}
		return &StrVal{V: string(runes[start:end])}, nil
	case "str.from_code":
		code := args["code"].(*IntVal).V
		if code < 0 || code > utf8.MaxRune || !utf8.ValidRune(rune(code)) {
			return &ResVal{IsOk: false, Val: MakeCoreFail("INVALID_CODEPOINT", fmt.Sprintf("非法 Unicode 码点: %d", code), nil)}, nil
		}
		return &ResVal{IsOk: true, Val: &StrVal{V: string(rune(code))}}, nil
	case "str.code_at":
		sv := args["text"].(*StrVal)
		s := sv.V
		idx := args["at"].(*IntVal).V
		if idx < 0 {
			return &OptVal{IsSome: false}, nil
		}
		if sv.isASCII() {
			// 纯 ASCII O(1) 字节快路径（次中层规范 3.1）
			if idx >= int64(len(s)) {
				return &OptVal{IsSome: false}, nil
			}
			return &OptVal{IsSome: true, Val: &IntVal{V: int64(s[idx])}}, nil
		}
		runes := sv.getRunes()
		if idx >= int64(len(runes)) {
			return &OptVal{IsSome: false}, nil
		}
		return &OptVal{IsSome: true, Val: &IntVal{V: int64(runes[idx])}}, nil
	case "str.join":
		lv := args["items"].(*ListVal)
		sep := args["sep"].(*StrVal).V
		if len(lv.Elems) == 0 {
			return &StrVal{V: ""}, nil
		}
		total := len(sep) * (len(lv.Elems) - 1)
		for _, el := range lv.Elems {
			total += len(el.(*StrVal).V)
		}
		var sb strings.Builder
		sb.Grow(total)
		for i, el := range lv.Elems {
			if i > 0 {
				sb.WriteString(sep)
			}
			sb.WriteString(el.(*StrVal).V)
		}
		return &StrVal{V: sb.String()}, nil

	// 3. 字节序列原子原语（sealed type bytes.Bytes）
	case "bytes.len":
		rec := args["raw"].(*RecordVal)
		return &IntVal{V: int64(len(rec.Fields["raw"].(*ListVal).Elems))}, nil
	case "bytes.at":
		rec := args["raw"].(*RecordVal)
		elems := rec.Fields["raw"].(*ListVal).Elems
		idx := args["at"].(*IntVal).V
		if idx < 0 || idx >= int64(len(elems)) {
			return nil, fmt.Errorf("[INDEX_OUT_OF_BOUNDS] bytes.at 下标越界: at=%d, len=%d", idx, len(elems))
		}
		return Freeze(elems[idx]), nil
	case "bytes.from_str":
		rawBytes := []byte(args["text"].(*StrVal).V)
		elems := make([]Value, len(rawBytes))
		for i, b := range rawBytes {
			elems[i] = &IntVal{V: int64(b)}
		}
		return &RecordVal{
			PackageID: loader.PkgStdlib,
			TypeName:  "bytes.Bytes",
			Order:     []string{"raw"},
			Fields:    map[string]Value{"raw": &ListVal{Elems: elems}},
		}, nil
	case "bytes.from_list":
		lv := args["items"].(*ListVal)
		elems := make([]Value, len(lv.Elems))
		for i, el := range lv.Elems {
			b := el.(*IntVal).V
			if b < 0 || b > 255 {
				return &ResVal{IsOk: false, Val: MakeCoreFail("BYTE_OUT_OF_RANGE", fmt.Sprintf("字节值越界: %d (要求 0..255)", b), nil)}, nil
			}
			elems[i] = &IntVal{V: b}
		}
		return &ResVal{
			IsOk: true,
			Val: &RecordVal{
				PackageID: loader.PkgStdlib,
				TypeName:  "bytes.Bytes",
				Order:     []string{"raw"},
				Fields:    map[string]Value{"raw": &ListVal{Elems: elems}},
			},
		}, nil
	case "bytes.to_str":
		rec := args["raw"].(*RecordVal)
		elems := rec.Fields["raw"].(*ListVal).Elems
		buf := make([]byte, len(elems))
		for i, el := range elems {
			buf[i] = byte(el.(*IntVal).V)
		}
		if !utf8.Valid(buf) {
			return &ResVal{IsOk: false, Val: MakeCoreFail("INVALID_UTF8", "字节序列不是合法 UTF-8 编码", nil)}, nil
		}
		return &ResVal{IsOk: true, Val: &StrVal{V: string(buf)}}, nil
	case "bytes.concat":
		lv := args["items"].(*ListVal)
		total := 0
		for _, el := range lv.Elems {
			rec := el.(*RecordVal)
			n := len(rec.Fields["raw"].(*ListVal).Elems)
			if n > math.MaxInt-total {
				return nil, fmt.Errorf("[INT_OVERFLOW] bytes.concat 总字节长度溢出")
			}
			total += n
		}
		out := make([]Value, 0, total)
		for _, el := range lv.Elems {
			rec := el.(*RecordVal)
			out = append(out, rec.Fields["raw"].(*ListVal).Elems...)
		}
		return &RecordVal{
			PackageID: loader.PkgStdlib,
			TypeName:  "bytes.Bytes",
			Order:     []string{"raw"},
			Fields:    map[string]Value{"raw": &ListVal{Elems: out}},
		}, nil
	case "bytes.slice":
		rec := args["raw"].(*RecordVal)
		elems := rec.Fields["raw"].(*ListVal).Elems
		start := args["start"].(*IntVal).V
		end := args["end"].(*IntVal).V
		n := int64(len(elems))
		if start < 0 || end < 0 || start > end || end > n {
			return nil, fmt.Errorf("[INDEX_OUT_OF_BOUNDS] bytes.slice 区间越界: start=%d, end=%d, len=%d", start, end, n)
		}
		var sub []Value
		if start < end {
			sub = elems[start:end:end]
		}
		return &RecordVal{
			PackageID: loader.PkgStdlib,
			TypeName:  "bytes.Bytes",
			Order:     []string{"raw"},
			Fields:    map[string]Value{"raw": &ListVal{Elems: sub}},
		}, nil
	case "internal.__dado_bytes_clone":
		rec := args["raw"].(*RecordVal)
		elems := rec.Fields["raw"].(*ListVal).Elems
		var cp []Value
		if len(elems) > 0 {
			cp = make([]Value, len(elems))
			copy(cp, elems)
		}
		return &RecordVal{
			PackageID: loader.PkgStdlib,
			TypeName:  "bytes.Bytes",
			Order:     []string{"raw"},
			Fields:    map[string]Value{"raw": &ListVal{Elems: cp}},
		}, nil
	case "internal.__dado_rt_abort":
		return nil, fmt.Errorf("%s", args["msg"].(*StrVal).V)

	// 4. 容器底层原子原语
	case "list.len":
		return &IntVal{V: int64(len(args["items"].(*ListVal).Elems))}, nil
	case "list.at":
		lv := args["items"].(*ListVal)
		idx := args["at"].(*IntVal).V
		if idx < 0 || idx >= int64(len(lv.Elems)) {
			return nil, fmt.Errorf("[INDEX_OUT_OF_BOUNDS] list.at 下标越界: at=%d, len=%d", idx, len(lv.Elems))
		}
		return Freeze(lv.Elems[idx]), nil
	case "list.push":
		lv := args["items"].(*ListVal)
		val := Freeze(args["val"])
		if lv.shared.Load() {
			rt.perfRecordCOW(len(lv.Elems))
			cp := make([]Value, len(lv.Elems), len(lv.Elems)+1)
			copy(cp, lv.Elems)
			lv = &ListVal{Elems: append(cp, val)}
		} else {
			lv.Elems = append(lv.Elems, val)
		}
		if t := mutTargets["items"]; t != nil {
			t.writeBack(lv)
		}
		return Unit, nil
	case "list.pop":
		lv := args["items"].(*ListVal)
		if len(lv.Elems) == 0 {
			return &OptVal{IsSome: false}, nil
		}
		last := Freeze(lv.Elems[len(lv.Elems)-1])
		if lv.shared.Load() {
			rt.perfRecordCOW(len(lv.Elems) - 1)
			cp := make([]Value, len(lv.Elems)-1)
			copy(cp, lv.Elems[:len(lv.Elems)-1])
			lv = &ListVal{Elems: cp}
		} else {
			lv.Elems[len(lv.Elems)-1] = nil
			lv.Elems = lv.Elems[:len(lv.Elems)-1]
		}
		if t := mutTargets["items"]; t != nil {
			t.writeBack(lv)
		}
		return &OptVal{IsSome: true, Val: last}, nil
	case "list.set":
		lv := args["items"].(*ListVal)
		idx := args["at"].(*IntVal).V
		if idx < 0 || idx >= int64(len(lv.Elems)) {
			return nil, fmt.Errorf("[INDEX_OUT_OF_BOUNDS] list.set 下标越界: at=%d, len=%d", idx, len(lv.Elems))
		}
		val := Freeze(args["val"])
		if lv.shared.Load() {
			rt.perfRecordCOW(len(lv.Elems))
			cp := make([]Value, len(lv.Elems))
			copy(cp, lv.Elems)
			cp[idx] = val
			lv = &ListVal{Elems: cp}
		} else {
			lv.Elems[idx] = val
		}
		if t := mutTargets["items"]; t != nil {
			t.writeBack(lv)
		}
		return Unit, nil
	case "map.len":
		return &IntVal{V: int64(len(args["items"].(*MapVal).Entries))}, nil
	case "map.get":
		v, ok := args["items"].(*MapVal).Get(args["key"])
		if !ok {
			return &OptVal{IsSome: false}, nil
		}
		return &OptVal{IsSome: true, Val: Freeze(v)}, nil
	case "map.set":
		mv := args["items"].(*MapVal)
		if mv.shared.Load() {
			rt.perfRecordCOW(len(mv.Entries))
			mv = mv.shallowClone()
		}
		mv.Set(args["key"], args["val"])
		if t := mutTargets["items"]; t != nil {
			t.writeBack(mv)
		}
		return Unit, nil
	case "map.del":
		mv := args["items"].(*MapVal)
		if _, exists := mv.Get(args["key"]); !exists {
			return Unit, nil
		}
		if mv.shared.Load() {
			rt.perfRecordCOW(len(mv.Entries))
			mv = mv.shallowClone()
		}
		mv.Delete(args["key"])
		if t := mutTargets["items"]; t != nil {
			t.writeBack(mv)
		}
		return Unit, nil
	case "map.keys":
		mv := args["items"].(*MapVal)
		keys := make([]Value, len(mv.Entries))
		for i, e := range mv.Entries {
			keys[i] = Freeze(e.Key)
		}
		return &ListVal{Elems: keys}, nil

	// 5. 测试失败原子原语（回溯至最深非 stdlib 帧精准报告用户测试行号）
	case "assert.fail":
		msg := args["msg"].(*StrVal).V
		if loc := rt.deepestUserCallLoc(); loc != "" {
			return nil, fmt.Errorf("%s: %s", loc, msg)
		}
		return nil, fmt.Errorf("%s", msg)

	// 6. 官方最小 IO（fs.* / sys.*）与结构化并发原语
	default:
		if v, handled, err := rt.callIOPrimitive(name, args); handled {
			return v, err
		}
		if v, handled, err := rt.callConcurrencyPrimitive(name, args); handled {
			return v, err
		}
		return nil, fmt.Errorf("未实现的内置原子原语: %s", name)
	}
}

// 64 位有符号整数溢出与除零检测（宪法 4.3）

func checkedAdd(a, b int64) (int64, error) {
	if (b > 0 && a > math.MaxInt64-b) || (b < 0 && a < math.MinInt64-b) {
		return 0, fmt.Errorf("[INT_OVERFLOW] 整数加法溢出: %d + %d", a, b)
	}
	return a + b, nil
}

func checkedSub(a, b int64) (int64, error) {
	if (b < 0 && a > math.MaxInt64+b) || (b > 0 && a < math.MinInt64+b) {
		return 0, fmt.Errorf("[INT_OVERFLOW] 整数减法溢出: %d - %d", a, b)
	}
	return a - b, nil
}

func checkedMul(a, b int64) (int64, error) {
	if a == 0 || b == 0 {
		return 0, nil
	}
	if (a == math.MinInt64 && b == -1) || (b == math.MinInt64 && a == -1) {
		return 0, fmt.Errorf("[INT_OVERFLOW] 整数乘法溢出: %d * %d", a, b)
	}
	res := a * b
	if res/a != b {
		return 0, fmt.Errorf("[INT_OVERFLOW] 整数乘法溢出: %d * %d", a, b)
	}
	return res, nil
}

func checkedDiv(a, b int64) (int64, error) {
	if b == 0 {
		return 0, fmt.Errorf("[DIV_BY_ZERO] 整数除零错误: %d / 0", a)
	}
	if a == math.MinInt64 && b == -1 {
		return 0, fmt.Errorf("[INT_OVERFLOW] 整数除法溢出: %d / -1", a)
	}
	return a / b, nil
}

func checkedMod(a, b int64) (int64, error) {
	if b == 0 {
		return 0, fmt.Errorf("[DIV_BY_ZERO] 整数取模除零错误: %d %% 0", a)
	}
	if a == math.MinInt64 && b == -1 {
		return 0, nil
	}
	return a % b, nil
}

func checkedNeg(a int64) (int64, error) {
	if a == math.MinInt64 {
		return 0, fmt.Errorf("[INT_OVERFLOW] 整数取负溢出: -(%d)", a)
	}
	return -a, nil
}

// primCoreWithCleanup 执行 work 并在退出前无条件执行一次 cleanup（正常、err、硬中止均生效且不掩盖主硬中止）。
// 内部用 recover() 将任何 panic 转为标准 error 返回，严禁漏给 callBridge 的 defer recover() 误吞为 BRIDGE_PANIC。
func (rt *Runtime) primCoreWithCleanup(work, cleanup *FnVal, expectedRet checker.Type) (Value, error) {
	var workVal Value
	var workErr error
	func() {
		defer func() {
			if r := recover(); r != nil {
				if e, ok := r.(error); ok {
					workErr = e
				} else {
					workErr = fmt.Errorf("%v", r)
				}
			}
		}()
		workVal, workErr = rt.invokeFn(work, nil, nil, expectedRet)
	}()

	var cleanErr error
	func() {
		defer func() {
			if r := recover(); r != nil {
				if e, ok := r.(error); ok {
					cleanErr = e
				} else {
					cleanErr = fmt.Errorf("%v", r)
				}
			}
		}()
		_, cleanErr = rt.invokeFn(cleanup, nil, nil, checker.TypeUnit)
	}()

	if workErr != nil {
		if cleanErr != nil {
			return nil, fmt.Errorf("%s (cleanup 同样触发硬中止: %s)", workErr.Error(), cleanErr.Error())
		}
		return nil, workErr
	}
	if cleanErr != nil {
		return nil, cleanErr
	}
	return workVal, nil
}
