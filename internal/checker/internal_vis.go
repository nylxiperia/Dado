package checker

import (
	"dado/internal/ast"
	"dado/internal/loader"
	"dado/internal/token"
	"fmt"
)

// checkInternalTypeLeaks 校验所有公开单元（u.Area != "internal"）的对外签名、类型别名、data 与 defaults 契约/子依赖
// 均不得直接或递归泄漏 src/internal/ 领域的私有类型（底层规范 2.3）。
func (c *Checker) checkInternalTypeLeaks() {
	for _, u := range c.prog.Units {
		if u.PackageID == loader.PkgStdlib || u.Area == "internal" || u.Kind == ast.UnitTest || u.FullName() == "dado.manifest" {
			continue
		}
		reported := make(map[string]bool)
		reportLeak := func(sp token.Span, ctxDesc, leakedName string) {
			key := ctxDesc + "|" + leakedName
			if reported[key] {
				return
			}
			reported[key] = true
			c.errorf(sp, "INTERNAL_TYPE_LEAK", "公开单元 %s 的%s禁止泄漏内部类型 %s（src/internal/ 仅限所属包内部可见）", u.FullName(), ctxDesc, leakedName)
		}

		var walkType func(ty Type, seen map[Type]bool, sp token.Span, ctxDesc string)
		walkType = func(ty Type, seen map[Type]bool, sp token.Span, ctxDesc string) {
			if ty == nil || IsInvalid(ty) || IsUnknown(ty) {
				return
			}
			if seen[ty] {
				return
			}
			seen[ty] = true
			switch t := ty.(type) {
			case *RecordType:
				if t.Area == "internal" {
					reportLeak(sp, ctxDesc, t.FullName)
					return
				}
				for _, ta := range t.TypeArgs {
					walkType(ta, seen, sp, ctxDesc)
				}
				if t.FullName == "" {
					for _, f := range t.Fields {
						walkType(f.Type, seen, sp, ctxDesc)
					}
				}
			case *EnumType:
				if t.Area == "internal" {
					reportLeak(sp, ctxDesc, t.FullName)
					return
				}
				for _, ta := range t.TypeArgs {
					walkType(ta, seen, sp, ctxDesc)
				}
			case *ListType:
				walkType(t.Elem, seen, sp, ctxDesc)
			case *MapType:
				walkType(t.Key, seen, sp, ctxDesc)
				walkType(t.Val, seen, sp, ctxDesc)
			case *OptType:
				walkType(t.Inner, seen, sp, ctxDesc)
			case *ResType:
				walkType(t.Ok, seen, sp, ctxDesc)
				walkType(t.Err, seen, sp, ctxDesc)
			case *FnType:
				for _, p := range t.Params {
					walkType(p.Type, seen, sp, ctxDesc)
				}
				walkType(t.Return, seen, sp, ctxDesc)
			}
		}

		// 同时检查 AST TypeExpr，防止指向基本类型别名的内部别名（如 type internal.B = int; type pub.A = internal.B）逃逸
		var walkTypeExpr func(te ast.TypeExpr, pkgID string, sp token.Span, ctxDesc string)
		walkTypeExpr = func(te ast.TypeExpr, pkgID string, sp token.Span, ctxDesc string) {
			if te == nil {
				return
			}
			switch t := te.(type) {
			case *ast.NamedTypeExpr:
				if t.Area == "internal" {
					out := c.prog.ResolveInPkg(pkgID, t.FullName())
					if out.Unit != nil && out.Unit.Area == "internal" {
						reportLeak(sp, ctxDesc, t.FullName())
					}
				}
				for _, ta := range t.TypeArgs {
					walkTypeExpr(ta, pkgID, sp, ctxDesc)
				}
			case *ast.ListTypeExpr:
				walkTypeExpr(t.Elem, pkgID, sp, ctxDesc)
			case *ast.MapTypeExpr:
				walkTypeExpr(t.Key, pkgID, sp, ctxDesc)
				walkTypeExpr(t.Val, pkgID, sp, ctxDesc)
			case *ast.RecordTypeExpr:
				for _, f := range t.Fields {
					walkTypeExpr(f.Type, pkgID, sp, ctxDesc)
				}
			case *ast.FnTypeExpr:
				for _, p := range t.Params {
					walkTypeExpr(p.Type, pkgID, sp, ctxDesc)
				}
				walkTypeExpr(t.Return, pkgID, sp, ctxDesc)
			case *ast.OptTypeExpr:
				walkTypeExpr(t.Inner, pkgID, sp, ctxDesc)
			case *ast.ResTypeExpr:
				walkTypeExpr(t.Ok, pkgID, sp, ctxDesc)
				walkTypeExpr(t.Err, pkgID, sp, ctxDesc)
			}
		}

		checkSigType := func(te ast.TypeExpr, ty Type, sp token.Span, ctxDesc string) {
			walkTypeExpr(te, u.PackageID, sp, ctxDesc)
			walkType(ty, make(map[Type]bool), sp, ctxDesc)
		}

		switch u.Kind {
		case ast.UnitPack, ast.UnitBridge, ast.UnitApp:
			sig := c.res.UnitSigs[u.ID()]
			if sig == nil {
				continue
			}
			for i, p := range u.Params {
				var pTy Type
				if i < len(sig.Params) {
					pTy = sig.Params[i].Type
				}
				checkSigType(p.Type, pTy, p.Span, fmt.Sprintf("参数 %q 类型", p.Name))
			}
			checkSigType(u.ReturnType, sig.Return, u.Span, "返回类型")

		case ast.UnitData:
			checkSigType(u.ReturnType, c.res.DataTypes[u.ID()], u.Span, "声明类型")

		case ast.UnitType:
			switch td := u.TypeDef.(type) {
			case *ast.AliasTypeDef:
				checkSigType(td.Target, c.res.Types[u.ID()], u.Span, "类型别名目标")
			case *ast.RecordTypeDef:
				rec, _ := c.res.Types[u.ID()].(*RecordType)
				for i, f := range td.Fields {
					var fTy Type
					if rec != nil && i < len(rec.Fields) {
						fTy = rec.Fields[i].Type
					}
					checkSigType(f.Type, fTy, f.Span, fmt.Sprintf("字段 %q 类型", f.Name))
				}
			case *ast.EnumTypeDef:
				en, _ := c.res.Types[u.ID()].(*EnumType)
				for i, v := range td.Variants {
					var vSpec *EnumVariantType
					if en != nil && i < len(en.Variants) {
						vSpec = &en.Variants[i]
					}
					if v.Kind == ast.VariantTuple {
						var tt Type
						if vSpec != nil {
							tt = vSpec.TupleType
						}
						checkSigType(v.TupleType, tt, v.Span, fmt.Sprintf("变体 %s 载荷类型", v.Name))
					} else if v.Kind == ast.VariantRecord {
						for j, f := range v.Fields {
							var fTy Type
							if vSpec != nil && j < len(vSpec.Fields) {
								fTy = vSpec.Fields[j].Type
							}
							checkSigType(f.Type, fTy, f.Span, fmt.Sprintf("变体 %s 字段 %q 类型", v.Name, f.Name))
						}
					}
				}
			}

			// 校验公开 type 的 defaults：允许实现单元本身位于本包 internal.*，但契约类型及 = auto 子依赖不得泄漏 internal 类型
			for _, d := range u.Defaults {
				cOut := c.prog.ResolveInPkg(u.PackageID, d.ContractFullName())
				if cOut.Unit != nil && cOut.Unit.Area == "internal" {
					reportLeak(d.Span, "defaults 契约", cOut.Unit.FullName())
				}
				iOut := c.prog.ResolveInPkg(u.PackageID, d.ImplFullName())
				if iOut.Unit == nil {
					continue
				}
				iID := iOut.Unit.ID()
				switch iOut.Unit.Kind {
				case ast.UnitData:
					walkType(c.res.DataTypes[iID], make(map[Type]bool), d.Span, fmt.Sprintf("defaults 契约 (%s)", d.ContractFullName()))
				case ast.UnitPack:
					if sig := c.res.UnitSigs[iID]; sig != nil {
						walkType(sig.Return, make(map[Type]bool), d.Span, fmt.Sprintf("defaults 契约 (%s)", d.ContractFullName()))
						for _, p := range sig.Params {
							if p.IsAuto {
								walkType(p.Type, make(map[Type]bool), d.Span, fmt.Sprintf("defaults 实现 %s 的 = auto 子依赖 %q", d.ImplFullName(), p.Name))
							}
						}
					}
				}
			}
		}
	}
}
