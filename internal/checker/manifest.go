package checker

import (
	"dado/internal/ast"
	"dado/internal/loader"
	"strings"
)

// ManifestInfo 保存从项目根目录 dado.dado 静态解析出的清单信息（中层规范 4.2 & 5）
type ManifestInfo struct {
	Name         string
	Version      string
	Deps         map[string]string
	Aliases      map[string]string
	Bridges      map[string]map[string]string // target -> bridgeFullName -> hostSymbol
	Linters      []string
	LinterConfig map[string]map[string]string // linterName -> cfgKey -> cfgVal
	LinterUnits  []*ast.Unit                  // 校验通过后的第 2 层质检包列表
}

func (c *Checker) checkManifestAndBridges(target string) {
	if target == "" {
		target = "go"
	}
	manifestTy, hasManifestTy := c.res.Types[stdlibID("dado.Manifest")]

	// 1. 校验所有包（主项目与带 dado.dado 的外部依赖）的清单与别名表
	pkgManifests := make(map[string]*ManifestInfo)
	for _, pkgID := range c.prog.PackageOrder {
		pkg := c.prog.Packages[pkgID]
		if pkg == nil || pkg.ManifestUnit == nil {
			continue
		}
		u := pkg.ManifestUnit
		if !hasManifestTy {
			continue
		}
		prevU, prevRet, prevTest, prevData, prevTP := c.curU, c.curRet, c.inTest, c.inData, c.typeParams
		c.curU = u
		c.curRet = nil
		c.inTest = false
		c.inData = true
		c.typeParams = nil

		actualTy := c.checkExpr(NewScope(nil, false), u.DataExpr, manifestTy)
		c.checkDataStaticConst(u.DataExpr)
		if !IsAssignable(manifestTy, actualTy) {
			c.errorf(u.Span, "INVALID_MANIFEST", "dado.dado 清单类型必须为 dado.Manifest，实际得到 %s", actualTy)
		} else {
			mi := c.extractManifestInfo(u.DataExpr)
			pkgManifests[pkgID] = mi
			if pkgID == loader.PkgMain {
				c.res.Manifest = mi
			}
			// 校验该包 aliases 声明合法性
			c.validatePackageAliases(pkg, mi, u)
		}

		c.curU, c.curRet, c.inTest, c.inData, c.typeParams = prevU, prevRet, prevTest, prevData, prevTP
	}

	// 2. 校验每个非 stdlib 包声明的外部 bridge 并在 res.Bridges[UnitID] 中登记宿主符号
	for _, pkgID := range c.prog.PackageOrder {
		if pkgID == loader.PkgStdlib {
			continue
		}
		pkg := c.prog.Packages[pkgID]
		if pkg == nil {
			continue
		}
		var extBridges []*ast.Unit
		for _, u := range c.prog.Units {
			if u.Kind == ast.UnitBridge && u.PackageID == pkgID {
				extBridges = append(extBridges, u)
			}
		}
		mi := pkgManifests[pkgID]
		mainMi := c.res.Manifest
		if len(extBridges) > 0 {
			// 允许由本包 dado.dado 或主项目 dado.dado（针对无独立清单的本地依赖）提供 bridges[target]
			var targetBindings map[string]string
			var srcUnit *ast.Unit
			if mi != nil && mi.Bridges[target] != nil {
				targetBindings = mi.Bridges[target]
				srcUnit = pkg.ManifestUnit
			} else if pkgID != loader.PkgMain && pkg.ManifestUnit == nil && mainMi != nil && mainMi.Bridges[target] != nil {
				targetBindings = mainMi.Bridges[target]
				srcUnit = c.prog.ManifestUnit
			}
			if targetBindings == nil {
				if pkg.ManifestUnit == nil && (pkgID == loader.PkgMain || c.prog.ManifestUnit == nil) {
					c.errorf(extBridges[0].Span, "BRIDGE_MANIFEST_REQUIRED", "项目声明了外部 bridge（如 %s），必须在项目根目录提供 dado.dado 显式多宿主接线表", extBridges[0].FullName())
				} else {
					for _, b := range extBridges {
						c.errorf(b.Span, "BRIDGE_UNWIRED", "bridge %s 未在 dado.dado 的 bridges[%q] 接线表中声明宿主绑定", b.FullName(), target)
					}
				}
				continue
			}
			for _, b := range extBridges {
				full := b.FullName()
				sym, ok := targetBindings[full]
				if !ok {
					c.errorf(b.Span, "BRIDGE_UNWIRED", "bridge %s 未在 dado.dado 的 bridges[%q] 接线表中声明宿主绑定", full, target)
				} else if strings.TrimSpace(sym) == "" {
					c.errorf(srcUnit.Span, "BRIDGE_EMPTY_SYMBOL", "dado.dado 中 bridges[%q][%q] 的宿主符号不能为空", target, full)
				} else {
					c.res.Bridges[b.ID()] = sym
				}
			}
		}

		// 3. 校验 dado.dado 的 bridges[target] 不引用不存在、非 bridge 或内置 stdlib 原语
		if mi != nil {
			if targetBindings, ok := mi.Bridges[target]; ok {
				for bridgeName, sym := range targetBindings {
					if strings.TrimSpace(sym) == "" {
						c.errorf(pkg.ManifestUnit.Span, "BRIDGE_EMPTY_SYMBOL", "dado.dado 中 bridges[%q][%q] 的宿主符号不能为空", target, bridgeName)
					}
					out := c.prog.ResolveInPkg(pkgID, bridgeName)
					if out.Kind == loader.ResolveInternalForbidden {
						c.errorf(pkg.ManifestUnit.Span, "INTERNAL_UNIT_FORBIDDEN", "dado.dado 的 bridges[%q] 禁止绑定外部依赖的私有内部单元 %q（src/internal/ 仅限所属包内部可见）", target, bridgeName)
					} else if out.Kind == loader.ResolveNotFound || out.Kind == loader.ResolveAmbiguous || out.Unit == nil || out.Unit.Kind != ast.UnitBridge {
						c.errorf(pkg.ManifestUnit.Span, "BRIDGE_UNKNOWN_UNIT", "dado.dado 的 bridges[%q] 引用了不存在或非 bridge 的单元 %q", target, bridgeName)
					} else if out.Unit.PackageID == loader.PkgStdlib {
						c.errorf(pkg.ManifestUnit.Span, "BRIDGE_STDLIB_FORBIDDEN", "dado.dado 禁止重绑定内置标准库原子原语 %q", bridgeName)
					} else {
						if _, exists := c.res.Bridges[out.Unit.ID()]; !exists {
							c.res.Bridges[out.Unit.ID()] = sym
						}
					}
				}
			}
		}
	}

	// 4. 分层前移校验自定义 bridge 的 FFI 契约与 Go 宿主目录/符号（底层规范 3.3 第 1 项）
	c.validateExternalBridges(target)
}

func (c *Checker) validatePackageAliases(pkg *loader.PackageInfo, mi *ManifestInfo, mUnit *ast.Unit) {
	if mi == nil || len(mi.Aliases) == 0 {
		return
	}
	for localName, targetSpec := range mi.Aliases {
		dot := strings.Index(localName, ".")
		if dot <= 0 || dot == len(localName)-1 || strings.Contains(localName[dot+1:], ".") {
			c.errorf(mUnit.Span, "INVALID_ALIAS", "dado.dado 中别名键 %q 必须为两级命名 area.name", localName)
			continue
		}
		if _, isStd := c.prog.ByID[stdlibID(localName)]; isStd {
			c.errorf(mUnit.Span, "INVALID_ALIAS", "dado.dado 中别名 %q 禁止覆盖内置标准库符号", localName)
			continue
		}
		if _, isSelf := pkg.UnitsByName[localName]; isSelf {
			c.errorf(mUnit.Span, "INVALID_ALIAS", "dado.dado 中别名 %q 与本包已定义单元撞名", localName)
			continue
		}
		depName, targetName, ok := loader.ParseDepSymbol(targetSpec)
		if !ok {
			c.errorf(mUnit.Span, "INVALID_ALIAS", "dado.dado 中别名 %q 的目标 %q 必须使用 \"<dep>::area.name\" 格式", localName, targetSpec)
			continue
		}
		depPkgID, hasDep := pkg.Deps[depName]
		if !hasDep {
			c.errorf(mUnit.Span, "INVALID_ALIAS", "dado.dado 中别名 %q 引用了未在 deps 中声明的依赖 %q", localName, depName)
			continue
		}
		targetU, exists := c.prog.ByID[ast.UnitID{PackageID: depPkgID, FullName: targetName}]
		if !exists {
			c.errorf(mUnit.Span, "INVALID_ALIAS", "dado.dado 中别名 %q 指向的单元 %s 在依赖 %q 中不存在", localName, targetName, depName)
			continue
		}
		if targetU.Kind == ast.UnitTest {
			c.errorf(mUnit.Span, "INVALID_ALIAS", "dado.dado 中别名 %q 禁止引用外部依赖的 test 单元 %s", localName, targetName)
			continue
		}
		if targetU.Area == "internal" {
			c.errorf(mUnit.Span, "INTERNAL_UNIT_FORBIDDEN", "dado.dado 中别名 %q 禁止引用外部依赖 %q 的私有内部单元 %s（src/internal/ 仅限所属包内部可见）", localName, depName, targetName)
			continue
		}
	}
}

// checkLinters 在纯度分析完成后校验主项目 dado.dado 登记的第 2 层纯 Dado 质检包（中层规范 5）
func (c *Checker) checkLinters() {
	if c.res.Manifest == nil || len(c.res.Manifest.Linters) == 0 || c.prog.ManifestUnit == nil {
		return
	}
	unitInfoTy := c.res.Types[stdlibID("dado.UnitInfo")]
	lintIssueTy := c.res.Types[stdlibID("dado.LintIssue")]
	if unitInfoTy == nil || lintIssueTy == nil {
		return
	}
	expectedSig := &FnType{
		Params: []ParamType{
			{Name: "unit", Type: unitInfoTy},
			{Name: "cfg", Type: &MapType{Key: TypeStr, Val: TypeStr}},
		},
		Return: &ListType{Elem: lintIssueTy},
	}

	mSpan := c.prog.ManifestUnit.Span
	for _, lName := range c.res.Manifest.Linters {
		out := c.prog.ResolveInPkg(loader.PkgMain, lName)
		if out.Kind == loader.ResolveInternalForbidden {
			c.errorf(mSpan, "INTERNAL_UNIT_FORBIDDEN", "质检包 %s 属于外部依赖的私有内部单元（src/internal/ 仅限所属包内部可见）", lName)
			continue
		}
		if out.Kind == loader.ResolveAmbiguous {
			c.errorf(mSpan, "AMBIGUOUS_SYMBOL", "质检包 %s 在多个直接依赖中存在冲突（%s），请在 aliases 中显式指定", lName, strings.Join(out.Candidates, ", "))
			continue
		}
		if out.Unit == nil || out.Unit.Kind != ast.UnitPack {
			c.errorf(mSpan, "LINTER_UNKNOWN", "dado.dado 登记的质检包 %q 不存在或不是 pack", lName)
			continue
		}
		u := out.Unit
		if out.Kind == loader.ResolveDirectDep || out.Kind == loader.ResolveLockedDep {
			c.res.ResolvedMainSymbols[lName] = out.DepName + "::" + u.FullName()
		}
		sig := c.res.UnitSigs[u.ID()]
		if sig == nil || len(sig.TypeParams) > 0 || !TypesEqual(expectedSig, sig) {
			c.errorf(mSpan, "LINTER_INVALID_SIG", "质检包 %s 签名必须为 in (unit: dado.UnitInfo, cfg: map[str, str]) out list[dado.LintIssue]，实际为 %s", lName, sig)
			continue
		}
		pi := c.res.Purity[u.ID()]
		if pi == nil || !pi.IsPure() {
			label := "未知"
			if pi != nil {
				label = pi.Label()
			}
			c.errorf(mSpan, "LINTER_IMPURE", "质检包 %s 非纯计算（%s），第 2 层质检包必须为 [纯计算] 以确保 dado check 零外部副作用", lName, label)
			continue
		}
		c.res.Manifest.LinterUnits = append(c.res.Manifest.LinterUnits, u)
	}
}

func (c *Checker) resolveStaticExpr(expr ast.Expr, seen map[ast.UnitID]bool) ast.Expr {
	if expr == nil {
		return nil
	}
	if fe, ok := expr.(*ast.FieldExpr); ok {
		if id, ok := fe.X.(*ast.IdentExpr); ok {
			full := id.Name + "." + fe.Field
			out := c.prog.ResolveInPkg(c.curPkgID(), full)
			if out.Unit != nil && out.Unit.Kind == ast.UnitData && !seen[out.Unit.ID()] {
				uid := out.Unit.ID()
				seen[uid] = true
				res := c.resolveStaticExpr(out.Unit.DataExpr, seen)
				delete(seen, uid)
				return res
			}
		}
		if base := c.resolveStaticExpr(fe.X, seen); base != nil {
			if rec, ok := base.(*ast.RecordLit); ok {
				for _, f := range rec.Fields {
					if f.Name == fe.Field {
						return c.resolveStaticExpr(f.Value, seen)
					}
				}
			}
		}
	}
	return expr
}

func (c *Checker) evalStaticStr(expr ast.Expr, seen map[ast.UnitID]bool) (string, bool) {
	expr = c.resolveStaticExpr(expr, seen)
	switch e := expr.(type) {
	case *ast.StrLit:
		return e.Value, true
	case *ast.BinaryExpr:
		if e.Op == "+" {
			l, ok1 := c.evalStaticStr(e.Left, seen)
			r, ok2 := c.evalStaticStr(e.Right, seen)
			if ok1 && ok2 {
				return l + r, true
			}
		}
	}
	return "", false
}

func (c *Checker) extractManifestInfo(expr ast.Expr) *ManifestInfo {
	info := &ManifestInfo{
		Deps:         make(map[string]string),
		Aliases:      make(map[string]string),
		Bridges:      make(map[string]map[string]string),
		LinterConfig: make(map[string]map[string]string),
	}
	seen := make(map[ast.UnitID]bool)
	rec, ok := c.resolveStaticExpr(expr, seen).(*ast.RecordLit)
	if !ok {
		return info
	}
	for _, f := range rec.Fields {
		switch f.Name {
		case "name":
			if s, ok := c.evalStaticStr(f.Value, seen); ok {
				info.Name = s
			}
		case "version":
			if s, ok := c.evalStaticStr(f.Value, seen); ok {
				info.Version = s
			}
		case "deps":
			if m, ok := c.resolveStaticExpr(f.Value, seen).(*ast.MapLit); ok {
				for _, e := range m.Entries {
					ks, ok1 := c.evalStaticStr(e.Key, seen)
					vs, ok2 := c.evalStaticStr(e.Value, seen)
					if ok1 && ok2 {
						info.Deps[ks] = vs
					}
				}
			}
		case "aliases":
			if m, ok := c.resolveStaticExpr(f.Value, seen).(*ast.MapLit); ok {
				for _, e := range m.Entries {
					ks, ok1 := c.evalStaticStr(e.Key, seen)
					vs, ok2 := c.evalStaticStr(e.Value, seen)
					if ok1 && ok2 {
						info.Aliases[ks] = vs
					}
				}
			}
		case "bridges":
			if outer, ok := c.resolveStaticExpr(f.Value, seen).(*ast.MapLit); ok {
				for _, te := range outer.Entries {
					outerKey, ok1 := c.evalStaticStr(te.Key, seen)
					inner, ok2 := c.resolveStaticExpr(te.Value, seen).(*ast.MapLit)
					if !ok1 || !ok2 {
						continue
					}
					bm := make(map[string]string)
					for _, be := range inner.Entries {
						bk, ok3 := c.evalStaticStr(be.Key, seen)
						bv, ok4 := c.evalStaticStr(be.Value, seen)
						if ok3 && ok4 {
							bm[bk] = bv
						}
					}
					// 兼容两种合法格式：
					// 1. 按宿主分表（M3/M7）："go": map { "ext.greet": "Greet" }
					// 2. 按桥接声明（§3.3）："ext.greet": map { "host": "go", "func": "Greet" }
					if strings.Contains(outerKey, ".") {
						hostName := strings.TrimSpace(bm["host"])
						funcName := strings.TrimSpace(bm["func"])
						if hostName == "" {
							c.errorf(te.Key.GetSpan(), "BRIDGE_INVALID_ENTRY", "dado.dado 中 bridges[%q] 缺少必填的 \"host\" 字段", outerKey)
						} else {
							if info.Bridges[hostName] == nil {
								info.Bridges[hostName] = make(map[string]string)
							}
							info.Bridges[hostName][outerKey] = funcName
						}
					} else {
						if info.Bridges[outerKey] == nil {
							info.Bridges[outerKey] = make(map[string]string)
						}
						for bk, bv := range bm {
							info.Bridges[outerKey][bk] = bv
						}
					}
				}
			}
		case "linters":
			if l, ok := c.resolveStaticExpr(f.Value, seen).(*ast.ListLit); ok {
				for _, el := range l.Elems {
					if s, ok := c.evalStaticStr(el, seen); ok {
						info.Linters = append(info.Linters, s)
					}
				}
			}
		case "linter_config":
			if outer, ok := c.resolveStaticExpr(f.Value, seen).(*ast.MapLit); ok {
				for _, le := range outer.Entries {
					lName, ok1 := c.evalStaticStr(le.Key, seen)
					inner, ok2 := c.resolveStaticExpr(le.Value, seen).(*ast.MapLit)
					if !ok1 || !ok2 {
						continue
					}
					cm := make(map[string]string)
					for _, ce := range inner.Entries {
						ck, ok3 := c.evalStaticStr(ce.Key, seen)
						cv, ok4 := c.evalStaticStr(ce.Value, seen)
						if ok3 && ok4 {
							cm[ck] = cv
						}
					}
					info.LinterConfig[lName] = cm
				}
			}
		}
	}
	return info
}
