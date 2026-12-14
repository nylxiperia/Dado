package checker

import (
	"dado/internal/ast"
	"dado/internal/loader"
	"dado/internal/token"
	"fmt"
	goparser "go/parser"
	gotoken "go/token"
	"os"
	"path/filepath"
	"strings"
	"unicode"
)

// IsBuiltinMockHostSymbol 判断宿主符号是否属于解释器内置测试模拟注册表（底层规范 3.3 第 1 项）。
func IsBuiltinMockHostSymbol(sym string) bool {
	return strings.HasPrefix(sym, "go.test.") ||
		strings.HasPrefix(sym, "go.io.") ||
		strings.HasPrefix(sym, "go.time.") ||
		strings.HasPrefix(sym, "go.fs.") ||
		strings.HasPrefix(sym, "go.os.")
}

// IsValidGoExportedIdent 判断标识符是否为合法的导出 Go 标识符（首字符大写且仅含字母/数字/下划线）。
func IsValidGoExportedIdent(s string) bool {
	if s == "" {
		return false
	}
	for i, r := range s {
		if i == 0 {
			if !unicode.IsUpper(r) {
				return false
			}
		} else {
			if !unicode.IsLetter(r) && !unicode.IsDigit(r) && r != '_' {
				return false
			}
		}
	}
	return true
}

// InspectHostGoDir 校验包根目录下的 host/go/ 目录结构：
// 1. 至少包含 1 个顶层非 _test.go 的 .go 源文件；
// 2. 禁止手写保留文件名 dado_pkg_gen.go 与 dado_bridge_gen.go；
// 3. 所有顶层非 _test.go 文件必须属于同一非 main 包名。
func InspectHostGoDir(hostGoDir string) (pkgName string, errCode string, errMsg string) {
	entries, err := os.ReadDir(hostGoDir)
	if err != nil {
		return "", "BRIDGE_HOST_DIR_MISSING", fmt.Sprintf("缺少 host/go/ 目录 (%s)", filepath.ToSlash(hostGoDir))
	}
	fset := gotoken.NewFileSet()
	for _, e := range entries {
		if e.IsDir() {
			continue
		}
		name := e.Name()
		if strings.EqualFold(name, "dado_pkg_gen.go") || strings.EqualFold(name, "dado_bridge_gen.go") {
			return "", "BRIDGE_RESERVED_FILE", fmt.Sprintf("host/go/ 禁止自定义保留文件名 %s（该文件由 Dado 编译器自动生成）", name)
		}
		if !strings.HasSuffix(name, ".go") || strings.HasSuffix(name, "_test.go") {
			continue
		}
		fullPath := filepath.Join(hostGoDir, name)
		f, pErr := goparser.ParseFile(fset, fullPath, nil, goparser.PackageClauseOnly)
		if pErr != nil {
			return "", "BRIDGE_HOST_GO_INVALID", fmt.Sprintf("解析 host/go/ 源文件 %s 失败: %v", filepath.ToSlash(fullPath), pErr)
		}
		if f.Name.Name == "main" {
			return "", "BRIDGE_HOST_PKG_MAIN", fmt.Sprintf("host/go/ 顶层源码 (%s) 禁止使用 package main，请改为非 main 包名以供桥接导入", filepath.ToSlash(fullPath))
		}
		if pkgName == "" {
			pkgName = f.Name.Name
		} else if pkgName != f.Name.Name {
			return "", "BRIDGE_HOST_PKG_CONFLICT", fmt.Sprintf("host/go/ 顶层存在多个不同的 Go 包名 (%s vs %s)", pkgName, f.Name.Name)
		}
	}
	if pkgName == "" {
		return "", "BRIDGE_HOST_DIR_MISSING", fmt.Sprintf("host/go/ 目录 (%s) 中未找到任何非 _test.go 的 .go 源文件", filepath.ToSlash(hostGoDir))
	}
	return pkgName, "", ""
}

// validateExternalBridges 实现底层规范 3.3 第 1 项的分层前移校验：
// 第一层（目标无关 FFI 契约）：始终在 dado check 强制执行；
// 第二层（Go 宿主目录与符号校验）：仅 target == "go" 且非内置模拟注册表时强制执行。
func (c *Checker) validateExternalBridges(target string) {
	if target == "" {
		target = "go"
	}

	byPkg := make(map[string][]*ast.Unit)
	for _, u := range c.prog.Units {
		if u.Kind != ast.UnitBridge || u.PackageID == loader.PkgStdlib {
			continue
		}
		byPkg[u.PackageID] = append(byPkg[u.PackageID], u)
		c.validateBridgeLayer1(u)
	}

	if target != "go" {
		return
	}

	for _, pkgID := range c.prog.PackageOrder {
		if pkgID == loader.PkgStdlib {
			continue
		}
		bridges := byPkg[pkgID]
		pkg := c.prog.Packages[pkgID]
		if pkg == nil || pkg.RootDir == "" {
			continue
		}
		hostGoDir := filepath.Join(pkg.RootDir, "host", "go")
		fi, statErr := os.Stat(hostGoDir)
		hostDirExists := statErr == nil && fi.IsDir()

		if len(bridges) == 0 {
			// 若包未声明任何 bridge 但存在含 .go 文件的 host/go/，仍拦截误放保留文件 / package main / 多包名冲突
			if hostDirExists {
				_, errCode, errMsg := InspectHostGoDir(hostGoDir)
				if errCode != "" && errCode != "BRIDGE_HOST_DIR_MISSING" {
					sp := token.Span{File: hostGoDir, Line: 1, Col: 1}
					if pkg.ManifestUnit != nil {
						sp = pkg.ManifestUnit.Span
					}
					c.errorf(sp, errCode, "包 %s 的 Go 宿主目录校验失败：%s", pkgID, errMsg)
				}
			}
			continue
		}

		var wired []*ast.Unit
		allBuiltinMock := true
		for _, b := range bridges {
			if sym, ok := c.res.Bridges[b.ID()]; ok && strings.TrimSpace(sym) != "" {
				wired = append(wired, b)
				if !IsBuiltinMockHostSymbol(sym) {
					allBuiltinMock = false
				}
			}
		}

		// 若尚未完成 dado.dado 接线且无 host/go/ 目录，不重复刷屏（前面已报 BRIDGE_MANIFEST_REQUIRED / BRIDGE_UNWIRED）
		if len(wired) == 0 && !hostDirExists {
			continue
		}
		// 解释器内置测试模拟注册表豁免：包目录无 host/go/ 且全部映射为 go.test.*/go.io.*/go.time.*/go.fs.*/go.os.*
		if !hostDirExists && len(wired) > 0 && allBuiltinMock {
			continue
		}

		// 严格执行第二层 Go 宿主符号与 host/go/ 目录校验
		for _, b := range wired {
			sym := c.res.Bridges[b.ID()]
			if sym == "DadoPackageID" {
				c.errorf(b.Span, "BRIDGE_RESERVED_GO_SYMBOL", "bridge %s 禁止绑定保留宿主符号 %q（该常量由编译器自动注入）", b.FullName(), sym)
			} else if !IsValidGoExportedIdent(sym) {
				c.errorf(b.Span, "BRIDGE_INVALID_GO_SYMBOL", "bridge %s 绑定的 Go 宿主函数名 %q 必须是导出的 Go 标识符（首字母大写，仅含字母/数字/下划线）", b.FullName(), sym)
			}
		}
		_, errCode, errMsg := InspectHostGoDir(hostGoDir)
		if errCode != "" {
			c.errorf(bridges[0].Span, errCode, "bridge %s 所在包 %s 的 Go 宿主目录校验失败：%s", bridges[0].FullName(), pkgID, errMsg)
		}
	}
}

func (c *Checker) validateBridgeLayer1(u *ast.Unit) {
	if len(u.TypeParams) > 0 {
		c.errorf(u.Span, "BRIDGE_GENERIC_FORBIDDEN", "自定义 bridge %s 不支持泛型类型参数，请通过具体类型或 core.Node 跨 FFI 边界传输", u.FullName())
	}
	for _, p := range u.Params {
		if p.Mut {
			c.errorf(p.Span, "BRIDGE_MUT_FORBIDDEN", "自定义 bridge %s 的参数 %q 不支持 mut 借改，请改用返回值或句柄", u.FullName(), p.Name)
		}
	}
	sig := c.res.UnitSigs[u.ID()]
	if sig == nil {
		return
	}
	reported := make(map[string]bool)
	for i, p := range sig.Params {
		sp := u.Span
		if i < len(u.Params) {
			sp = u.Params[i].Span
		}
		c.validateBridgeType(u, p.Type, sp, make(map[Type]bool), reported)
	}
	c.validateBridgeType(u, sig.Return, u.Span, make(map[Type]bool), reported)
}

func (c *Checker) validateBridgeType(u *ast.Unit, ty Type, sp token.Span, seen map[Type]bool, reported map[string]bool) {
	if ty == nil || IsInvalid(ty) || IsUnknown(ty) {
		return
	}
	if seen[ty] {
		return
	}
	seen[ty] = true

	reportOnce := func(code, key, format string, args ...any) {
		rk := code + "|" + key
		if reported[rk] {
			return
		}
		reported[rk] = true
		c.errorf(sp, code, format, args...)
	}

	switch t := ty.(type) {
	case *FnType:
		reportOnce("BRIDGE_FN_FORBIDDEN", t.String(), "自定义 bridge %s 禁止将函数回调类型 %s 跨 FFI 边界传递", u.FullName(), t.String())
	case *RecordType:
		if t.PackageID == loader.PkgStdlib {
			switch t.FullName {
			case "bytes.Bytes", "core.Fail", "sys.ExecResult":
				return
			case "task.Group", "task.Job", "sync.Box", "sync.Chan", "sync.Case", "fs.File":
				reportOnce("BRIDGE_BUILTIN_HANDLE_FORBIDDEN", t.FullName, "自定义 bridge %s 禁止将内置运行时句柄 %s 跨 FFI 边界传递", u.FullName(), t.FullName)
				return
			}
		}
		if t.IsHandle {
			// 自定义空句柄 sealed type 允许在 Record/Enum/List/Map/Opt/Res 中自由嵌套过桥
			return
		}
		if t.Sealed && (t.PackageID != u.PackageID || t.Area != u.Area) {
			reportOnce("BRIDGE_SEALED_FORBIDDEN", t.UnitID().String(), "bridge %s 禁止跨包或跨领域传递非句柄 sealed type %s（仅允许同包同领域 %s.* 过桥）", u.FullName(), t.FullName, u.Area)
			return
		}
		for _, ta := range t.TypeArgs {
			c.validateBridgeType(u, ta, sp, seen, reported)
		}
		for _, f := range t.Fields {
			c.validateBridgeType(u, f.Type, sp, seen, reported)
		}
	case *EnumType:
		if t.PackageID == loader.PkgStdlib {
			switch t.FullName {
			case "fs.OpenMode", "core.Node", "sync.SendStatus":
				return
			case "sync.RecvStatus":
				for _, ta := range t.TypeArgs {
					c.validateBridgeType(u, ta, sp, seen, reported)
				}
				return
			}
		}
		for _, ta := range t.TypeArgs {
			c.validateBridgeType(u, ta, sp, seen, reported)
		}
		for _, v := range t.Variants {
			if v.Kind == ast.VariantTuple {
				c.validateBridgeType(u, v.TupleType, sp, seen, reported)
			} else if v.Kind == ast.VariantRecord {
				for _, f := range v.Fields {
					c.validateBridgeType(u, f.Type, sp, seen, reported)
				}
			}
		}
	case *ListType:
		c.validateBridgeType(u, t.Elem, sp, seen, reported)
	case *MapType:
		c.validateBridgeType(u, t.Key, sp, seen, reported)
		c.validateBridgeType(u, t.Val, sp, seen, reported)
	case *OptType:
		c.validateBridgeType(u, t.Inner, sp, seen, reported)
	case *ResType:
		c.validateBridgeType(u, t.Ok, sp, seen, reported)
		c.validateBridgeType(u, t.Err, sp, seen, reported)
	}
}
