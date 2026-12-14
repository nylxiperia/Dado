package irbuild

import (
	"dado/internal/ast"
	"dado/internal/checker"
	"dado/internal/loader"
	"fmt"
	gotoken "go/token"
	"sort"
	"strings"
	"unicode"
	"unicode/utf8"
)

// PkgBridgeSchema 描述单个包（含其 dado.dado 绑定的全部 Go bridge）的完整强类型 host/go/ 架构。
// 供 dado build（生成 dado_bridge_gen.go 与 main/bridges.go 转换器）和 dado find --host go 共享单一真相源。
type PkgBridgeSchema struct {
	PkgID      string
	Bridges    []PkgBridgeEntry
	NamedTypes map[ast.UnitID]*BridgeGenType
	AnonTypes  map[string]*BridgeGenType
	TypeOrder  []*BridgeGenType
}

type PkgBridgeParam struct {
	DadoName string
	DadoType checker.Type
}

type PkgBridgeEntry struct {
	UID      ast.UnitID
	FullName string
	HostFunc string
	Params   []PkgBridgeParam
	RetType  checker.Type
}

type BridgeGenType struct {
	Kind           string // "Record", "AnonRec", "Enum"
	Key            string
	UID            ast.UnitID // AnonRec 为零值
	GoName         string
	TypeParams     []string // Go 泛型参数名（如 ["T"]）
	DadoTypeParams []string // 原始 Dado 泛型参数名（与 TypeParams 1:1 对应）
	HasHandle      bool
	Fields         []BridgeGenField
	Variants       []BridgeGenVariant
	RawType        checker.Type
}

type BridgeGenField struct {
	DadoName  string
	GoName    string
	DadoType  checker.Type
	HostBoxed bool
}

type BridgeGenVariant struct {
	DadoName  string
	GoName    string
	Kind      ast.VariantKind
	TupleType checker.Type
	Fields    []BridgeGenField
}

// validateBridgeTypeAccess 针对单个 bridgeU 校验 ty 及其传递可达类型是否满足跨边界安全约束（特别是跨包/跨领域 sealed type）。
// 每个 bridgeU 必须使用独立的 visitedUID，避免被同包先前处理的合法同领域桥接短路放行。
func validateBridgeTypeAccess(bridgeU *ast.Unit, checked *checker.Result, ty checker.Type, seen map[checker.Type]bool, visitedUID map[ast.UnitID]bool) error {
	if ty == nil || checker.IsInvalid(ty) || checker.IsUnknown(ty) {
		return nil
	}
	if seen[ty] {
		return nil
	}
	seen[ty] = true
	switch t := ty.(type) {
	case *checker.PrimType, *checker.TypeParam:
		return nil
	case *checker.ListType:
		return validateBridgeTypeAccess(bridgeU, checked, t.Elem, seen, visitedUID)
	case *checker.MapType:
		if err := validateBridgeTypeAccess(bridgeU, checked, t.Key, seen, visitedUID); err != nil {
			return err
		}
		return validateBridgeTypeAccess(bridgeU, checked, t.Val, seen, visitedUID)
	case *checker.OptType:
		return validateBridgeTypeAccess(bridgeU, checked, t.Inner, seen, visitedUID)
	case *checker.ResType:
		if err := validateBridgeTypeAccess(bridgeU, checked, t.Ok, seen, visitedUID); err != nil {
			return err
		}
		return validateBridgeTypeAccess(bridgeU, checked, t.Err, seen, visitedUID)
	case *checker.FnType:
		return fmt.Errorf("[BRIDGE_FN_FORBIDDEN] 自定义 host/go/ bridge %s 禁止传递函数类型 %s", bridgeU.FullName(), t.String())
	case *checker.RecordType:
		if t.PackageID == loader.PkgStdlib {
			switch t.FullName {
			case "bytes.Bytes", "core.Fail", "sys.ExecResult":
				return nil
			case "task.Group", "task.Job", "sync.Box", "sync.Chan", "sync.Case", "fs.File":
				return fmt.Errorf("[BRIDGE_BUILTIN_HANDLE_FORBIDDEN] 自定义 host/go/ bridge %s 禁止将内置运行时句柄 %s 跨 FFI 边界传递", bridgeU.FullName(), t.FullName)
			}
		}
		if t.IsHandle {
			return nil
		}
		if t.FullName == "" {
			for _, f := range t.Fields {
				if err := validateBridgeTypeAccess(bridgeU, checked, f.Type, seen, visitedUID); err != nil {
					return err
				}
			}
			return nil
		}
		if t.Sealed && (t.PackageID != bridgeU.PackageID || t.Area != bridgeU.Area) {
			return fmt.Errorf("[BRIDGE_SEALED_FORBIDDEN] bridge %s 禁止跨包或跨领域传递非句柄 sealed type %s（仅允许同包同领域 %s.* 过桥）", bridgeU.FullName(), t.FullName, bridgeU.Area)
		}
		for _, ta := range t.TypeArgs {
			if err := validateBridgeTypeAccess(bridgeU, checked, ta, seen, visitedUID); err != nil {
				return err
			}
		}
		uid := t.UnitID()
		if !visitedUID[uid] {
			visitedUID[uid] = true
			tmpl := t
			if raw, ok := checked.Types[uid].(*checker.RecordType); ok && raw != nil {
				tmpl = raw
			}
			for _, f := range tmpl.Fields {
				if err := validateBridgeTypeAccess(bridgeU, checked, f.Type, seen, visitedUID); err != nil {
					return err
				}
			}
		}
		return nil
	case *checker.EnumType:
		if t.PackageID == loader.PkgStdlib {
			switch t.FullName {
			case "fs.OpenMode", "core.Node", "sync.SendStatus":
				return nil
			case "sync.RecvStatus":
				for _, ta := range t.TypeArgs {
					if err := validateBridgeTypeAccess(bridgeU, checked, ta, seen, visitedUID); err != nil {
						return err
					}
				}
				return nil
			}
		}
		for _, ta := range t.TypeArgs {
			if err := validateBridgeTypeAccess(bridgeU, checked, ta, seen, visitedUID); err != nil {
				return err
			}
		}
		uid := t.UnitID()
		if !visitedUID[uid] {
			visitedUID[uid] = true
			tmpl := t
			if raw, ok := checked.Types[uid].(*checker.EnumType); ok && raw != nil {
				tmpl = raw
			}
			for _, v := range tmpl.Variants {
				if v.Kind == ast.VariantTuple {
					if err := validateBridgeTypeAccess(bridgeU, checked, v.TupleType, seen, visitedUID); err != nil {
						return err
					}
				} else if v.Kind == ast.VariantRecord {
					for _, f := range v.Fields {
						if err := validateBridgeTypeAccess(bridgeU, checked, f.Type, seen, visitedUID); err != nil {
							return err
						}
					}
				}
			}
		}
		return nil
	}
	return nil
}

// BuildPkgBridgeSchema 为包 pkgID 的全部 Go 绑定 bridge 构建全包非 DCE 强类型架构（底层规范 2.1）。
func BuildPkgBridgeSchema(prog *loader.Program, checked *checker.Result, pkgID string) (*PkgBridgeSchema, error) {
	return buildPkgBridgeSchema(prog, checked, pkgID, false)
}

// BuildPkgBridgeSchemaBestEffort 为 dado find --host go 构建尽力而为的包级强类型架构：
// 若同包存在单个非法 bridge（如跨领域 sealed / 含 fn 参数），仅跳过该非法项，不静默丢弃同包其余合法 bridge。
func BuildPkgBridgeSchemaBestEffort(prog *loader.Program, checked *checker.Result, pkgID string) *PkgBridgeSchema {
	s, _ := buildPkgBridgeSchema(prog, checked, pkgID, true)
	return s
}

func buildPkgBridgeSchema(prog *loader.Program, checked *checker.Result, pkgID string, bestEffort bool) (*PkgBridgeSchema, error) {
	s := &PkgBridgeSchema{
		PkgID:      pkgID,
		NamedTypes: make(map[ast.UnitID]*BridgeGenType),
		AnonTypes:  make(map[string]*BridgeGenType),
	}

	var bridgeUnits []*ast.Unit
	for _, u := range prog.Units {
		if u.Kind != ast.UnitBridge || u.PackageID != pkgID {
			continue
		}
		if sym, ok := checked.Bridges[u.ID()]; ok && strings.TrimSpace(sym) != "" {
			bridgeUnits = append(bridgeUnits, u)
		}
	}
	sort.Slice(bridgeUnits, func(i, j int) bool {
		return bridgeUnits[i].FullName() < bridgeUnits[j].FullName()
	})

	// 1. 收集所有 bridge 的签名与传递可达类型（每个 bridgeU 独立校验跨领域 sealed，绝不被先前合法桥接短路）
	namedSet := make(map[ast.UnitID]bool)
	anonMap := make(map[string]*anonCollectItem)

	var collectReachable func(ty checker.Type, seen map[checker.Type]bool, buNamed map[ast.UnitID]bool, buAnon map[string]*anonCollectItem)
	collectReachable = func(ty checker.Type, seen map[checker.Type]bool, buNamed map[ast.UnitID]bool, buAnon map[string]*anonCollectItem) {
		if ty == nil || checker.IsInvalid(ty) || checker.IsUnknown(ty) {
			return
		}
		if seen[ty] {
			return
		}
		seen[ty] = true
		switch t := ty.(type) {
		case *checker.PrimType, *checker.TypeParam, *checker.FnType:
			return
		case *checker.ListType:
			collectReachable(t.Elem, seen, buNamed, buAnon)
		case *checker.MapType:
			collectReachable(t.Key, seen, buNamed, buAnon)
			collectReachable(t.Val, seen, buNamed, buAnon)
		case *checker.OptType:
			collectReachable(t.Inner, seen, buNamed, buAnon)
		case *checker.ResType:
			collectReachable(t.Ok, seen, buNamed, buAnon)
			collectReachable(t.Err, seen, buNamed, buAnon)
		case *checker.RecordType:
			if t.PackageID == loader.PkgStdlib {
				return
			}
			if t.IsHandle {
				return
			}
			if t.FullName == "" {
				key, freeTPs := anonRecordKeyAndTPs(t)
				if _, exists := anonMap[key]; !exists {
					if _, existsLocal := buAnon[key]; !existsLocal {
						buAnon[key] = &anonCollectItem{key: key, rec: t, freeTPs: freeTPs}
					}
				}
				for _, f := range t.Fields {
					collectReachable(f.Type, seen, buNamed, buAnon)
				}
				return
			}
			uid := t.UnitID()
			for _, ta := range t.TypeArgs {
				collectReachable(ta, seen, buNamed, buAnon)
			}
			if !namedSet[uid] && !buNamed[uid] {
				buNamed[uid] = true
				tmpl := t
				if raw, ok := checked.Types[uid].(*checker.RecordType); ok && raw != nil {
					tmpl = raw
				}
				for _, f := range tmpl.Fields {
					collectReachable(f.Type, seen, buNamed, buAnon)
				}
			}
		case *checker.EnumType:
			if t.PackageID == loader.PkgStdlib {
				if t.FullName == "sync.RecvStatus" {
					for _, ta := range t.TypeArgs {
						collectReachable(ta, seen, buNamed, buAnon)
					}
				}
				return
			}
			uid := t.UnitID()
			for _, ta := range t.TypeArgs {
				collectReachable(ta, seen, buNamed, buAnon)
			}
			if !namedSet[uid] && !buNamed[uid] {
				buNamed[uid] = true
				tmpl := t
				if raw, ok := checked.Types[uid].(*checker.EnumType); ok && raw != nil {
					tmpl = raw
				}
				for _, v := range tmpl.Variants {
					if v.Kind == ast.VariantTuple {
						collectReachable(v.TupleType, seen, buNamed, buAnon)
					} else if v.Kind == ast.VariantRecord {
						for _, f := range v.Fields {
							collectReachable(f.Type, seen, buNamed, buAnon)
						}
					}
				}
			}
		}
	}

	for _, bu := range bridgeUnits {
		uid := bu.ID()
		sig := checked.UnitSigs[uid]
		if sig == nil {
			continue
		}
		if bestEffort {
			if len(bu.TypeParams) > 0 {
				continue
			}
			hasMut := false
			for _, p := range bu.Params {
				if p.Mut {
					hasMut = true
					break
				}
			}
			if hasMut {
				continue
			}
		}
		hostFunc := checked.Bridges[uid]
		if hostFunc == "DadoPackageID" {
			if bestEffort {
				continue
			}
			return nil, fmt.Errorf("[BRIDGE_RESERVED_GO_SYMBOL] bridge %s 禁止绑定保留宿主符号 %q（该常量由编译器自动注入）", bu.FullName(), hostFunc)
		}
		entry := PkgBridgeEntry{
			UID:      uid,
			FullName: bu.FullName(),
			HostFunc: hostFunc,
			Params:   make([]PkgBridgeParam, len(bu.Params)),
			RetType:  sig.Return,
		}
		visitedUID := make(map[ast.UnitID]bool)
		var bridgeErr error
		for i, p := range bu.Params {
			pTy := sig.Params[i].Type
			entry.Params[i] = PkgBridgeParam{DadoName: p.Name, DadoType: pTy}
			if err := validateBridgeTypeAccess(bu, checked, pTy, make(map[checker.Type]bool), visitedUID); err != nil {
				bridgeErr = err
				break
			}
		}
		if bridgeErr == nil {
			if err := validateBridgeTypeAccess(bu, checked, sig.Return, make(map[checker.Type]bool), visitedUID); err != nil {
				bridgeErr = err
			}
		}
		if bridgeErr != nil {
			if bestEffort {
				continue
			}
			return nil, bridgeErr
		}
		buNamed := make(map[ast.UnitID]bool)
		buAnon := make(map[string]*anonCollectItem)
		for _, p := range entry.Params {
			collectReachable(p.DadoType, make(map[checker.Type]bool), buNamed, buAnon)
		}
		collectReachable(entry.RetType, make(map[checker.Type]bool), buNamed, buAnon)
		for nUID := range buNamed {
			namedSet[nUID] = true
		}
		for k, item := range buAnon {
			if _, exists := anonMap[k]; !exists {
				anonMap[k] = item
			}
		}
		s.Bridges = append(s.Bridges, entry)
	}

	// 2. 确定性排序并分配无冲突导出类型名（底层规范 2.1）
	namedUIDs := make([]ast.UnitID, 0, len(namedSet))
	for uid := range namedSet {
		namedUIDs = append(namedUIDs, uid)
	}
	sort.Slice(namedUIDs, func(i, j int) bool {
		return namedUIDs[i].String() < namedUIDs[j].String()
	})

	shortCounts := make(map[string]int)
	areaShortCounts := make(map[string]int)
	for _, uid := range namedUIDs {
		sn := bridgeShortTypeName(uid)
		shortCounts[sn]++
		areaShortCounts[bridgeAreaShortTypeName(uid)]++
	}

	usedNames := map[string]bool{
		"DadoPackageID": true,
	}
	for _, br := range s.Bridges {
		if br.HostFunc != "" {
			usedNames[br.HostFunc] = true
		}
	}
	allocUniqueName := func(base string) string {
		if !usedNames[base] {
			usedNames[base] = true
			return base
		}
		for n := 2; ; n++ {
			cand := fmt.Sprintf("%s_%d", base, n)
			if !usedNames[cand] {
				usedNames[cand] = true
				return cand
			}
		}
	}

	for _, uid := range namedUIDs {
		sn := bridgeShortTypeName(uid)
		var base string
		if shortCounts[sn] == 1 {
			base = sn
		} else {
			asn := bridgeAreaShortTypeName(uid)
			if areaShortCounts[asn] == 1 {
				base = asn
			} else {
				base = bridgePkgAreaShortTypeName(uid)
			}
		}
		goName := allocUniqueName(base)

		rawTy := checked.Types[uid]
		switch t := rawTy.(type) {
		case *checker.RecordType:
			goTPs := makeBridgeTypeParams(t.TypeParams)
			fields := assignExportFields(t.Fields)
			for fi := range fields {
				fields[fi].HostBoxed = isRecordFieldHostBoxed(checked, uid, fields[fi].DadoName)
			}
			gt := &BridgeGenType{
				Kind:           "Record",
				Key:            uid.String(),
				UID:            uid,
				GoName:         goName,
				TypeParams:     goTPs,
				DadoTypeParams: append([]string(nil), t.TypeParams...),
				HasHandle:      typeContainsHandle(t, checked, make(map[string]bool)),
				Fields:         fields,
				RawType:        t,
			}
			s.NamedTypes[uid] = gt
			s.TypeOrder = append(s.TypeOrder, gt)
		case *checker.EnumType:
			goTPs := makeBridgeTypeParams(t.TypeParams)
			gt := &BridgeGenType{
				Kind:           "Enum",
				Key:            uid.String(),
				UID:            uid,
				GoName:         goName,
				TypeParams:     goTPs,
				DadoTypeParams: append([]string(nil), t.TypeParams...),
				HasHandle:      typeContainsHandle(t, checked, make(map[string]bool)),
				RawType:        t,
			}
			s.NamedTypes[uid] = gt
			s.TypeOrder = append(s.TypeOrder, gt)
		}
	}

	// 匿名记录按规范键排序并分配名称
	anonKeys := make([]string, 0, len(anonMap))
	for k := range anonMap {
		anonKeys = append(anonKeys, k)
	}
	sort.Strings(anonKeys)
	for _, k := range anonKeys {
		item := anonMap[k]
		sortedFields := make([]checker.FieldType, len(item.rec.Fields))
		copy(sortedFields, item.rec.Fields)
		sort.Slice(sortedFields, func(i, j int) bool { return sortedFields[i].Name < sortedFields[j].Name })
		base := "RecEmpty"
		if len(sortedFields) > 0 {
			var sb strings.Builder
			sb.WriteString("Rec")
			for _, f := range sortedFields {
				sb.WriteString(exportIdentSegment(f.Name))
			}
			base = sb.String()
		}
		goName := allocUniqueName(base)
		goTPs := makeBridgeTypeParams(item.freeTPs)
		gt := &BridgeGenType{
			Kind:           "AnonRec",
			Key:            k,
			GoName:         goName,
			TypeParams:     goTPs,
			DadoTypeParams: append([]string(nil), item.freeTPs...),
			HasHandle:      typeContainsHandle(item.rec, checked, make(map[string]bool)),
			Fields:         assignExportFields(sortedFields),
			RawType:        item.rec,
		}
		s.AnonTypes[k] = gt
		s.TypeOrder = append(s.TypeOrder, gt)
	}

	// 第二阶段为枚举变体分配名称（确保不与顶层类型名冲突）
	for _, gt := range s.TypeOrder {
		if gt.Kind != "Enum" {
			continue
		}
		et := gt.RawType.(*checker.EnumType)
		variants := make([]BridgeGenVariant, len(et.Variants))
		for i, v := range et.Variants {
			vBase := gt.GoName + exportIdentSegment(v.Name)
			vGoName := allocUniqueName(vBase)
			bv := BridgeGenVariant{
				DadoName: v.Name,
				GoName:   vGoName,
				Kind:     v.Kind,
			}
			switch v.Kind {
			case ast.VariantTuple:
				bv.TupleType = v.TupleType
			case ast.VariantRecord:
				bv.Fields = assignExportFields(v.Fields)
			}
			variants[i] = bv
		}
		gt.Variants = variants
	}

	return s, nil
}

type anonCollectItem struct {
	key     string
	rec     *checker.RecordType
	freeTPs []string
}

func anonRecordKeyAndTPs(rec *checker.RecordType) (string, []string) {
	sortedFields := make([]checker.FieldType, len(rec.Fields))
	copy(sortedFields, rec.Fields)
	sort.Slice(sortedFields, func(i, j int) bool { return sortedFields[i].Name < sortedFields[j].Name })

	tpIdx := make(map[string]int)
	var freeTPs []string
	var canon func(t checker.Type) string
	canon = func(t checker.Type) string {
		if t == nil {
			return "nil"
		}
		switch x := t.(type) {
		case *checker.TypeParam:
			idx, ok := tpIdx[x.Name]
			if !ok {
				idx = len(freeTPs)
				tpIdx[x.Name] = idx
				freeTPs = append(freeTPs, x.Name)
			}
			return fmt.Sprintf("#%d", idx)
		case *checker.PrimType:
			return string(x.Kind)
		case *checker.ListType:
			return "list[" + canon(x.Elem) + "]"
		case *checker.MapType:
			return "map[" + canon(x.Key) + "," + canon(x.Val) + "]"
		case *checker.OptType:
			return canon(x.Inner) + "?"
		case *checker.ResType:
			return canon(x.Ok) + "!" + canon(x.Err)
		case *checker.RecordType:
			if x.FullName != "" {
				if len(x.TypeArgs) == 0 {
					return x.UnitID().String()
				}
				args := make([]string, len(x.TypeArgs))
				for i, a := range x.TypeArgs {
					args[i] = canon(a)
				}
				return x.UnitID().String() + "[" + strings.Join(args, ",") + "]"
			}
			sf := make([]checker.FieldType, len(x.Fields))
			copy(sf, x.Fields)
			sort.Slice(sf, func(i, j int) bool { return sf[i].Name < sf[j].Name })
			ps := make([]string, len(sf))
			for i, f := range sf {
				ps[i] = f.Name + ":" + canon(f.Type)
			}
			return "rec{" + strings.Join(ps, ";") + "}"
		case *checker.EnumType:
			if len(x.TypeArgs) == 0 {
				return x.UnitID().String()
			}
			args := make([]string, len(x.TypeArgs))
			for i, a := range x.TypeArgs {
				args[i] = canon(a)
			}
			return x.UnitID().String() + "[" + strings.Join(args, ",") + "]"
		}
		return checker.CanonicalTypeKey(t)
	}
	parts := make([]string, len(sortedFields))
	for i, f := range sortedFields {
		parts[i] = f.Name + ":" + canon(f.Type)
	}
	return "anon(" + strings.Join(parts, ";") + ")", freeTPs
}

func typeContainsHandle(ty checker.Type, checked *checker.Result, seen map[string]bool) bool {
	if ty == nil {
		return false
	}
	switch t := ty.(type) {
	case *checker.RecordType:
		if t.IsHandle {
			return true
		}
		if t.PackageID == loader.PkgStdlib {
			switch t.FullName {
			case "bytes.Bytes", "core.Fail", "sys.ExecResult":
				return false
			case "task.Group", "task.Job", "sync.Box", "sync.Chan", "sync.Case", "fs.File":
				return true
			}
		}
		for _, ta := range t.TypeArgs {
			if typeContainsHandle(ta, checked, seen) {
				return true
			}
		}
		if t.FullName != "" {
			k := t.UnitID().String()
			if seen[k] {
				return false
			}
			seen[k] = true
			if tmpl, ok := checked.Types[t.UnitID()].(*checker.RecordType); ok && tmpl != nil {
				for _, f := range tmpl.Fields {
					if typeContainsHandle(f.Type, checked, seen) {
						return true
					}
				}
				return false
			}
		}
		for _, f := range t.Fields {
			if typeContainsHandle(f.Type, checked, seen) {
				return true
			}
		}
		return false
	case *checker.EnumType:
		if t.PackageID == loader.PkgStdlib {
			switch t.FullName {
			case "fs.OpenMode", "core.Node", "sync.SendStatus":
				return false
			case "sync.RecvStatus":
				for _, ta := range t.TypeArgs {
					if typeContainsHandle(ta, checked, seen) {
						return true
					}
				}
				return false
			}
		}
		for _, ta := range t.TypeArgs {
			if typeContainsHandle(ta, checked, seen) {
				return true
			}
		}
		k := t.UnitID().String()
		if seen[k] {
			return false
		}
		seen[k] = true
		tmpl := t
		if raw, ok := checked.Types[t.UnitID()].(*checker.EnumType); ok && raw != nil {
			tmpl = raw
		}
		for _, v := range tmpl.Variants {
			if v.Kind == ast.VariantTuple && typeContainsHandle(v.TupleType, checked, seen) {
				return true
			}
			if v.Kind == ast.VariantRecord {
				for _, f := range v.Fields {
					if typeContainsHandle(f.Type, checked, seen) {
						return true
					}
				}
			}
		}
		return false
	case *checker.ListType:
		return typeContainsHandle(t.Elem, checked, seen)
	case *checker.MapType:
		return typeContainsHandle(t.Key, checked, seen) || typeContainsHandle(t.Val, checked, seen)
	case *checker.OptType:
		return typeContainsHandle(t.Inner, checked, seen)
	case *checker.ResType:
		return typeContainsHandle(t.Ok, checked, seen) || typeContainsHandle(t.Err, checked, seen)
	}
	return false
}

// ---------- 机械确定性导出命名规则（底层规范 2.1） ----------

// exportFieldBase 按 '_' 分段首字母大写（不做缩写词特例）；
// 首字符非 unicode.IsUpper（中文、前导 '_' 等）统一加 F_ 前缀；与 Dado* 方法撞名追加 '_'。
func exportFieldBase(name string) string {
	if name == "" {
		return "F_"
	}
	if strings.HasPrefix(name, "_") {
		return "F_" + sanitizeGoIdentTail(name)
	}
	parts := strings.Split(name, "_")
	var b strings.Builder
	for _, seg := range parts {
		if seg == "" {
			continue
		}
		r, size := utf8.DecodeRuneInString(seg)
		b.WriteRune(unicode.ToUpper(r))
		b.WriteString(seg[size:])
	}
	res := b.String()
	if res == "" {
		return "F_"
	}
	first, _ := utf8.DecodeRuneInString(res)
	if !unicode.IsUpper(first) {
		res = "F_" + res
	}
	switch res {
	case "DadoEqual", "DadoHash", "DadoDebugStr", "DadoString", "DadoFreeze":
		res += "_"
	}
	return res
}

func sanitizeGoIdentTail(s string) string {
	var b strings.Builder
	for _, r := range s {
		if unicode.IsLetter(r) || unicode.IsDigit(r) || r == '_' {
			b.WriteRune(r)
		} else {
			fmt.Fprintf(&b, "_x%x_", r)
		}
	}
	return b.String()
}

func exportIdentSegment(name string) string {
	if name == "" {
		return "X"
	}
	if strings.HasPrefix(name, "_") {
		return "F_" + sanitizeGoIdentTail(name)
	}
	parts := strings.Split(name, "_")
	var b strings.Builder
	for _, seg := range parts {
		if seg == "" {
			continue
		}
		r, size := utf8.DecodeRuneInString(seg)
		b.WriteRune(unicode.ToUpper(r))
		b.WriteString(seg[size:])
	}
	res := sanitizeGoIdentTail(b.String())
	if res == "" {
		return "X"
	}
	first, _ := utf8.DecodeRuneInString(res)
	if !unicode.IsUpper(first) {
		res = "F_" + res
	}
	return res
}

func assignExportFields(fields []checker.FieldType) []BridgeGenField {
	used := make(map[string]bool, len(fields))
	out := make([]BridgeGenField, len(fields))
	for i, f := range fields {
		base := exportFieldBase(f.Name)
		cand := base
		if used[cand] {
			for n := 2; ; n++ {
				try := fmt.Sprintf("%s_%d", base, n)
				if !used[try] {
					cand = try
					break
				}
			}
		}
		used[cand] = true
		out[i] = BridgeGenField{
			DadoName: f.Name,
			GoName:   cand,
			DadoType: f.Type,
		}
	}
	return out
}

func makeBridgeTypeParams(dadoTPs []string) []string {
	if len(dadoTPs) == 0 {
		return nil
	}
	out := make([]string, len(dadoTPs))
	used := map[string]bool{"any": true, "comparable": true, "dado_rt": true, "context": true}
	for i, tp := range dadoTPs {
		cand := tp
		if !checker.IsValidGoExportedIdent(cand) || used[cand] {
			cand = "TP_" + exportIdentSegment(tp)
		}
		if used[cand] {
			for n := 2; ; n++ {
				try := fmt.Sprintf("%s_%d", cand, n)
				if !used[try] {
					cand = try
					break
				}
			}
		}
		used[cand] = true
		out[i] = cand
	}
	return out
}

func bridgeShortTypeName(uid ast.UnitID) string {
	dot := strings.IndexByte(uid.FullName, '.')
	namePart := uid.FullName
	if dot >= 0 && dot+1 < len(uid.FullName) {
		namePart = uid.FullName[dot+1:]
	}
	return exportIdentSegment(namePart)
}

func bridgeAreaShortTypeName(uid ast.UnitID) string {
	dot := strings.IndexByte(uid.FullName, '.')
	if dot <= 0 {
		return exportIdentSegment(uid.FullName)
	}
	return exportIdentSegment(uid.FullName[:dot]) + exportIdentSegment(uid.FullName[dot+1:])
}

func bridgePkgAreaShortTypeName(uid ast.UnitID) string {
	pkgLabel := loader.DepNameOf(uid.PackageID)
	if pkgLabel == "" {
		pkgLabel = uid.PackageID
	}
	return exportIdentSegment(pkgLabel) + bridgeAreaShortTypeName(uid)
}

// ---------- Host Go 类型名格式化与 dado_bridge_gen.go 渲染 ----------

// FormatHostType 将 Dado 类型渲染为目标 host/go/ 包（pkgAlias == "" 表示包内，否则为 <pkgAlias>.）下的精确 Go 类型字符串。
func (s *PkgBridgeSchema) FormatHostType(ty checker.Type, pkgAlias string, tpMap map[string]string) string {
	qual := func(name string) string {
		if pkgAlias != "" {
			return pkgAlias + "." + name
		}
		return name
	}
	switch t := ty.(type) {
	case *checker.TypeParam:
		if tpMap != nil {
			if mapped, ok := tpMap[t.Name]; ok {
				return mapped
			}
		}
		return t.Name
	case *checker.PrimType:
		switch t.Kind {
		case checker.PrimInt:
			return "int64"
		case checker.PrimFloat:
			return "float64"
		case checker.PrimBool:
			return "bool"
		case checker.PrimStr:
			return "string"
		default:
			return "dado_rt.Unit"
		}
	case *checker.ListType:
		return fmt.Sprintf("dado_rt.List[%s]", s.FormatHostType(t.Elem, pkgAlias, tpMap))
	case *checker.MapType:
		return fmt.Sprintf("dado_rt.Map[%s, %s]", s.FormatHostType(t.Key, pkgAlias, tpMap), s.FormatHostType(t.Val, pkgAlias, tpMap))
	case *checker.OptType:
		return fmt.Sprintf("dado_rt.Opt[%s]", s.FormatHostType(t.Inner, pkgAlias, tpMap))
	case *checker.ResType:
		return fmt.Sprintf("dado_rt.Res[%s, %s]", s.FormatHostType(t.Ok, pkgAlias, tpMap), s.FormatHostType(t.Err, pkgAlias, tpMap))
	case *checker.RecordType:
		if t.PackageID == loader.PkgStdlib {
			switch t.FullName {
			case "bytes.Bytes":
				return "[]byte"
			case "core.Fail":
				return "dado_rt.CoreFail"
			case "sys.ExecResult":
				return "dado_rt.ExecResult"
			}
		}
		if t.IsHandle {
			return "*dado_rt.Handle"
		}
		if t.FullName == "" {
			key, freeTPs := anonRecordKeyAndTPs(t)
			gt := s.AnonTypes[key]
			if gt == nil {
				return "dado_rt.Node"
			}
			if len(gt.TypeParams) == 0 {
				return qual(gt.GoName)
			}
			args := make([]string, len(freeTPs))
			for i, tp := range freeTPs {
				if tpMap != nil && tpMap[tp] != "" {
					args[i] = tpMap[tp]
				} else {
					args[i] = tp
				}
			}
			return fmt.Sprintf("%s[%s]", qual(gt.GoName), strings.Join(args, ", "))
		}
		gt := s.NamedTypes[t.UnitID()]
		if gt == nil {
			return "dado_rt.Node"
		}
		if len(t.TypeArgs) > 0 {
			args := make([]string, len(t.TypeArgs))
			for i, ta := range t.TypeArgs {
				args[i] = s.FormatHostType(ta, pkgAlias, tpMap)
			}
			return fmt.Sprintf("%s[%s]", qual(gt.GoName), strings.Join(args, ", "))
		}
		if len(gt.TypeParams) > 0 {
			args := make([]string, len(gt.DadoTypeParams))
			for i, dtp := range gt.DadoTypeParams {
				if tpMap != nil && tpMap[dtp] != "" {
					args[i] = tpMap[dtp]
				} else {
					args[i] = gt.TypeParams[i]
				}
			}
			return fmt.Sprintf("%s[%s]", qual(gt.GoName), strings.Join(args, ", "))
		}
		return qual(gt.GoName)
	case *checker.EnumType:
		if t.PackageID == loader.PkgStdlib {
			switch t.FullName {
			case "fs.OpenMode":
				return "dado_rt.OpenMode"
			case "core.Node":
				return "dado_rt.Node"
			case "sync.SendStatus":
				return "dado_rt.SendStatus"
			case "sync.RecvStatus":
				if len(t.TypeArgs) == 1 {
					return fmt.Sprintf("dado_rt.RecvStatus[%s]", s.FormatHostType(t.TypeArgs[0], pkgAlias, tpMap))
				}
				return "dado_rt.RecvStatus[dado_rt.Unit]"
			}
		}
		gt := s.NamedTypes[t.UnitID()]
		if gt == nil {
			return "dado_rt.Node"
		}
		if len(t.TypeArgs) > 0 {
			args := make([]string, len(t.TypeArgs))
			for i, ta := range t.TypeArgs {
				args[i] = s.FormatHostType(ta, pkgAlias, tpMap)
			}
			return fmt.Sprintf("%s[%s]", qual(gt.GoName), strings.Join(args, ", "))
		}
		if len(gt.TypeParams) > 0 {
			args := make([]string, len(gt.DadoTypeParams))
			for i, dtp := range gt.DadoTypeParams {
				if tpMap != nil && tpMap[dtp] != "" {
					args[i] = tpMap[dtp]
				} else {
					args[i] = gt.TypeParams[i]
				}
			}
			return fmt.Sprintf("%s[%s]", qual(gt.GoName), strings.Join(args, ", "))
		}
		return qual(gt.GoName)
	}
	return "dado_rt.Node"
}

func makeTPMapForGenType(gt *BridgeGenType) map[string]string {
	if len(gt.TypeParams) == 0 {
		return nil
	}
	m := make(map[string]string, len(gt.TypeParams))
	for i := range gt.TypeParams {
		m[gt.DadoTypeParams[i]] = gt.TypeParams[i]
	}
	return m
}

func formatTPDecl(tps []string) string {
	if len(tps) == 0 {
		return ""
	}
	parts := make([]string, len(tps))
	for i, tp := range tps {
		parts[i] = tp + " any"
	}
	return "[" + strings.Join(parts, ", ") + "]"
}

func formatTPUse(tps []string) string {
	if len(tps) == 0 {
		return ""
	}
	return "[" + strings.Join(tps, ", ") + "]"
}

// RenderPkgBridgeGenGo 渲染完整的 .dado/build/bridges/<alias>/dado_bridge_gen.go（全包非 DCE）。
func RenderPkgBridgeGenGo(s *PkgBridgeSchema, goPkgName string) string {
	var b strings.Builder
	b.WriteString("// Code generated by Dado compiler; DO NOT EDIT.\n")
	fmt.Fprintf(&b, "package %s\n\n", goPkgName)
	b.WriteString("import (\n\t\"context\"\n\t\"dado_gen/dado_rt\"\n)\n\n")
	b.WriteString("var (\n\t_ context.Context\n\t_ dado_rt.Unit\n)\n")

	for _, gt := range s.TypeOrder {
		b.WriteByte('\n')
		s.renderGenType(&b, gt, true)
	}

	if len(s.Bridges) > 0 {
		b.WriteString("\n// Compile-time bridge function signature assertions\n")
		for _, br := range s.Bridges {
			params := make([]string, 0, len(br.Params)+1)
			params = append(params, "context.Context")
			for _, p := range br.Params {
				params = append(params, s.FormatHostType(p.DadoType, "", nil))
			}
			retS := s.FormatHostType(br.RetType, "", nil)
			fmt.Fprintf(&b, "var _ func(%s) %s = %s\n", strings.Join(params, ", "), retS, br.HostFunc)
		}
	}
	return b.String()
}

func (s *PkgBridgeSchema) renderGenType(b *strings.Builder, gt *BridgeGenType, withMethods bool) {
	tpMap := makeTPMapForGenType(gt)
	tpDecl := formatTPDecl(gt.TypeParams)
	tpUse := formatTPUse(gt.TypeParams)

	switch gt.Kind {
	case "Record", "AnonRec":
		if len(gt.Fields) == 0 {
			fmt.Fprintf(b, "type %s%s struct{}\n", gt.GoName, tpDecl)
		} else {
			fmt.Fprintf(b, "type %s%s struct {\n", gt.GoName, tpDecl)
			for _, f := range gt.Fields {
				ht := s.FormatHostType(f.DadoType, "", tpMap)
				if f.HostBoxed {
					ht = "*" + ht
				}
				fmt.Fprintf(b, "\t%s %s\n", f.GoName, ht)
			}
			b.WriteString("}\n")
		}
		if withMethods && !gt.HasHandle {
			recv := gt.GoName + tpUse
			fmt.Fprintf(b, "\nfunc (v %s) DadoEqual(other any) bool {\n", recv)
			fmt.Fprintf(b, "\to, ok := other.(%s)\n", recv)
			b.WriteString("\tif !ok {\n\t\treturn false\n\t}\n")
			if len(gt.Fields) == 0 {
				b.WriteString("\t_ = o\n\treturn true\n}\n")
			} else {
				conds := make([]string, len(gt.Fields))
				for i, f := range gt.Fields {
					if f.HostBoxed {
						conds[i] = fmt.Sprintf("dado_rt.Equal(dado_rt.Unbox(v.%s), dado_rt.Unbox(o.%s))", f.GoName, f.GoName)
					} else {
						conds[i] = fmt.Sprintf("dado_rt.Equal(v.%s, o.%s)", f.GoName, f.GoName)
					}
				}
				fmt.Fprintf(b, "\treturn %s\n}\n", strings.Join(conds, " && "))
			}
			fmt.Fprintf(b, "\nfunc (v %s) DadoHash() uint64 {\n", recv)
			fmt.Fprintf(b, "\th := dado_rt.HashString(%q)\n", gt.Key)
			for _, f := range gt.Fields {
				if f.HostBoxed {
					fmt.Fprintf(b, "\th = dado_rt.HashCombine(h, dado_rt.HashValue(dado_rt.Unbox(v.%s)))\n", f.GoName)
				} else {
					fmt.Fprintf(b, "\th = dado_rt.HashCombine(h, dado_rt.HashValue(v.%s))\n", f.GoName)
				}
			}
			b.WriteString("\treturn h\n}\n")
		}
	case "Enum":
		marker := "is" + gt.GoName
		markerParams := ""
		if len(gt.TypeParams) > 0 {
			pts := make([]string, len(gt.TypeParams))
			for i, tp := range gt.TypeParams {
				pts[i] = "*" + tp
			}
			markerParams = strings.Join(pts, ", ")
		}
		fmt.Fprintf(b, "type %s%s interface {\n\t%s(%s)\n}\n", gt.GoName, tpDecl, marker, markerParams)
		for _, v := range gt.Variants {
			b.WriteByte('\n')
			vRecv := v.GoName + tpUse
			switch v.Kind {
			case ast.VariantUnit:
				fmt.Fprintf(b, "type %s%s struct{}\n", v.GoName, tpDecl)
			case ast.VariantTuple:
				fmt.Fprintf(b, "type %s%s struct {\n\tValue %s\n}\n", v.GoName, tpDecl, s.FormatHostType(v.TupleType, "", tpMap))
			case ast.VariantRecord:
				if len(v.Fields) == 0 {
					fmt.Fprintf(b, "type %s%s struct{}\n", v.GoName, tpDecl)
				} else {
					fmt.Fprintf(b, "type %s%s struct {\n", v.GoName, tpDecl)
					for _, f := range v.Fields {
						fmt.Fprintf(b, "\t%s %s\n", f.GoName, s.FormatHostType(f.DadoType, "", tpMap))
					}
					b.WriteString("}\n")
				}
			}
			if withMethods {
				fmt.Fprintf(b, "func (%s) %s(%s) {}\n", vRecv, marker, markerParams)
				if !gt.HasHandle {
					fmt.Fprintf(b, "func (v %s) DadoEqual(other any) bool {\n", vRecv)
					switch v.Kind {
					case ast.VariantUnit:
						fmt.Fprintf(b, "\t_, ok := other.(%s)\n\treturn ok\n}\n", vRecv)
					case ast.VariantTuple:
						fmt.Fprintf(b, "\to, ok := other.(%s)\n\treturn ok && dado_rt.Equal(v.Value, o.Value)\n}\n", vRecv)
					case ast.VariantRecord:
						fmt.Fprintf(b, "\to, ok := other.(%s)\n\tif !ok {\n\t\treturn false\n\t}\n", vRecv)
						if len(v.Fields) == 0 {
							b.WriteString("\t_ = o\n\treturn true\n}\n")
						} else {
							conds := make([]string, len(v.Fields))
							for i, f := range v.Fields {
								conds[i] = fmt.Sprintf("dado_rt.Equal(v.%s, o.%s)", f.GoName, f.GoName)
							}
							fmt.Fprintf(b, "\treturn %s\n}\n", strings.Join(conds, " && "))
						}
					}
					fmt.Fprintf(b, "func (v %s) DadoHash() uint64 {\n", vRecv)
					fmt.Fprintf(b, "\th := dado_rt.HashString(%q)\n", gt.Key+"::"+v.DadoName)
					switch v.Kind {
					case ast.VariantTuple:
						b.WriteString("\th = dado_rt.HashCombine(h, dado_rt.HashValue(v.Value))\n")
					case ast.VariantRecord:
						for _, f := range v.Fields {
							fmt.Fprintf(b, "\th = dado_rt.HashCombine(h, dado_rt.HashValue(v.%s))\n", f.GoName)
						}
					}
					b.WriteString("\treturn h\n}\n")
				}
			}
		}
	}
}

func formatBridgeFindParamName(name string) string {
	if name == "ctx" || gotoken.Lookup(name).IsKeyword() {
		return name + "_"
	}
	return name
}

// RenderBridgeFindInfo 为 dado find --host go 渲染单个自定义 bridge 的 Go 函数期望签名及涉及的自动注入类型定义。
func RenderBridgeFindInfo(s *PkgBridgeSchema, bridgeUID ast.UnitID) string {
	var target *PkgBridgeEntry
	for i := range s.Bridges {
		if s.Bridges[i].UID == bridgeUID {
			target = &s.Bridges[i]
			break
		}
	}
	if target == nil {
		return ""
	}
	var b strings.Builder
	params := make([]string, 0, len(target.Params)+1)
	params = append(params, "ctx context.Context")
	for _, p := range target.Params {
		params = append(params, fmt.Sprintf("%s %s", formatBridgeFindParamName(p.DadoName), s.FormatHostType(p.DadoType, "", nil)))
	}
	retS := s.FormatHostType(target.RetType, "", nil)
	fmt.Fprintf(&b, "    go: func %s(%s) %s\n", target.HostFunc, strings.Join(params, ", "), retS)

	// 仅收集该 bridge 实际涉及的自动注入结构体/枚举
	usedKeys := make(map[string]bool)
	var mark func(ty checker.Type, seen map[checker.Type]bool)
	mark = func(ty checker.Type, seen map[checker.Type]bool) {
		if ty == nil || seen[ty] {
			return
		}
		seen[ty] = true
		switch t := ty.(type) {
		case *checker.ListType:
			mark(t.Elem, seen)
		case *checker.MapType:
			mark(t.Key, seen)
			mark(t.Val, seen)
		case *checker.OptType:
			mark(t.Inner, seen)
		case *checker.ResType:
			mark(t.Ok, seen)
			mark(t.Err, seen)
		case *checker.RecordType:
			if t.IsHandle || t.PackageID == loader.PkgStdlib {
				return
			}
			if t.FullName == "" {
				k, _ := anonRecordKeyAndTPs(t)
				if gt := s.AnonTypes[k]; gt != nil && !usedKeys[gt.Key] {
					usedKeys[gt.Key] = true
					for _, f := range gt.Fields {
						mark(f.DadoType, seen)
					}
				}
				return
			}
			for _, ta := range t.TypeArgs {
				mark(ta, seen)
			}
			if gt := s.NamedTypes[t.UnitID()]; gt != nil && !usedKeys[gt.Key] {
				usedKeys[gt.Key] = true
				for _, f := range gt.Fields {
					mark(f.DadoType, seen)
				}
			}
		case *checker.EnumType:
			if t.PackageID == loader.PkgStdlib {
				for _, ta := range t.TypeArgs {
					mark(ta, seen)
				}
				return
			}
			for _, ta := range t.TypeArgs {
				mark(ta, seen)
			}
			if gt := s.NamedTypes[t.UnitID()]; gt != nil && !usedKeys[gt.Key] {
				usedKeys[gt.Key] = true
				for _, v := range gt.Variants {
					if v.Kind == ast.VariantTuple {
						mark(v.TupleType, seen)
					}
					for _, f := range v.Fields {
						mark(f.DadoType, seen)
					}
				}
			}
		}
	}
	for _, p := range target.Params {
		mark(p.DadoType, make(map[checker.Type]bool))
	}
	mark(target.RetType, make(map[checker.Type]bool))

	for _, gt := range s.TypeOrder {
		if !usedKeys[gt.Key] {
			continue
		}
		var tb strings.Builder
		s.renderGenType(&tb, gt, false)
		for _, ln := range strings.Split(strings.TrimRight(tb.String(), "\n"), "\n") {
			if ln == "" {
				continue
			}
			b.WriteString("      " + ln + "\n")
		}
	}
	return b.String()
}
