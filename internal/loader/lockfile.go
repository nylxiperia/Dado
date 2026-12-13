package loader

import (
	"dado/internal/ast"
	"dado/internal/parser"
	"fmt"
	"os"
	"sort"
	"strconv"
	"strings"
)

// LockDep 记录 dado.lock.dado 中单个外部依赖的精确来源与 Git 提交 SHA
type LockDep struct {
	Source string
	Commit string
}

// LockFile 表示项目根目录自动维护的 dado.lock.dado 锁文件（中层规范 4.2）
type LockFile struct {
	Deps    map[string]LockDep // depName -> {source, commit}
	Symbols map[string]string  // "area.name" -> "depName::area.name"
}

func newLockFile() *LockFile {
	return &LockFile{
		Deps:    make(map[string]LockDep),
		Symbols: make(map[string]string),
	}
}

// ParseLockFile 解析已有 dado.lock.dado（使用标准 Dado 解析器，纯静态数据格式）
func ParseLockFile(path string) (*LockFile, []string) {
	raw, err := os.ReadFile(path)
	if err != nil {
		return nil, []string{fmt.Sprintf("%s: 读取锁文件失败: %v", path, err)}
	}
	u, parseErrs := parser.ParseFile(path, string(raw))
	if len(parseErrs) > 0 || u == nil || u.Kind != ast.UnitData || u.FullName() != "dado.lock" {
		if len(parseErrs) == 0 {
			parseErrs = append(parseErrs, fmt.Sprintf("%s: [INVALID_LOCKFILE] dado.lock.dado 必须声明为 data dado.lock", path))
		}
		return nil, parseErrs
	}
	lf := newLockFile()
	rec, ok := u.DataExpr.(*ast.RecordLit)
	if !ok {
		return lf, []string{fmt.Sprintf("%s: [INVALID_LOCKFILE] dado.lock.dado 顶层必须为 rec { deps: ..., symbols: ... }", path)}
	}
	for _, f := range rec.Fields {
		switch f.Name {
		case "deps":
			if m, ok := f.Value.(*ast.MapLit); ok {
				for _, en := range m.Entries {
					k, ok1 := en.Key.(*ast.StrLit)
					vRec, ok2 := en.Value.(*ast.RecordLit)
					if !ok1 || !ok2 {
						continue
					}
					var ld LockDep
					for _, df := range vRec.Fields {
						if sl, ok := df.Value.(*ast.StrLit); ok {
							switch df.Name {
							case "source":
								ld.Source = sl.Value
							case "commit":
								ld.Commit = sl.Value
							}
						}
					}
					lf.Deps[k.Value] = ld
				}
			}
		case "symbols":
			if m, ok := f.Value.(*ast.MapLit); ok {
				for _, en := range m.Entries {
					k, ok1 := en.Key.(*ast.StrLit)
					v, ok2 := en.Value.(*ast.StrLit)
					if ok1 && ok2 {
						lf.Symbols[k.Value] = v.Value
					}
				}
			}
		}
	}
	return lf, nil
}

// FormatLockFile 将 LockFile 确定性序列化为按字母序排列的标准 Dado 纯数据文件
func FormatLockFile(lf *LockFile) string {
	var sb strings.Builder
	sb.WriteString("data dado.lock \"Dado 自动生成的依赖与符号绑定锁文件\"\n")
	sb.WriteString("rec {\n")

	depKeys := make([]string, 0, len(lf.Deps))
	for k := range lf.Deps {
		depKeys = append(depKeys, k)
	}
	sort.Strings(depKeys)
	if len(depKeys) == 0 {
		sb.WriteString("  deps: map[str, rec { source: str, commit: str }] {},\n")
	} else {
		sb.WriteString("  deps: map[str, rec { source: str, commit: str }] {\n")
		for _, k := range depKeys {
			d := lf.Deps[k]
			sb.WriteString(fmt.Sprintf("    %s: rec { source: %s, commit: %s },\n",
				strconv.Quote(k), strconv.Quote(d.Source), strconv.Quote(d.Commit)))
		}
		sb.WriteString("  },\n")
	}

	symKeys := make([]string, 0, len(lf.Symbols))
	for k := range lf.Symbols {
		symKeys = append(symKeys, k)
	}
	sort.Strings(symKeys)
	if len(symKeys) == 0 {
		sb.WriteString("  symbols: map[str, str] {},\n")
	} else {
		sb.WriteString("  symbols: map[str, str] {\n")
		for _, k := range symKeys {
			sb.WriteString(fmt.Sprintf("    %s: %s,\n", strconv.Quote(k), strconv.Quote(lf.Symbols[k])))
		}
		sb.WriteString("  },\n")
	}

	sb.WriteString("}\n")
	return sb.String()
}

// BuildDesiredLockFile 根据当前已加载的外部依赖与主项目解析出的直接依赖符号表构造目标锁文件
func BuildDesiredLockFile(prog *Program, resolvedMainSymbols map[string]string) *LockFile {
	lf := newLockFile()
	for _, pkgID := range prog.PackageOrder {
		if !strings.HasPrefix(pkgID, "dep:") {
			continue
		}
		pkg := prog.Packages[pkgID]
		if pkg == nil {
			continue
		}
		lf.Deps[pkg.Name] = LockDep{
			Source: pkg.SourceSpec,
			Commit: pkg.GitCommit,
		}
	}
	for sym, target := range resolvedMainSymbols {
		lf.Symbols[sym] = target
	}
	return lf
}

// SyncLockFile 在有外部 deps 时维护 dado.lock.dado；无外部 deps 时绝不生成锁文件（残留旧锁文件时 --frozen 报错、非 frozen 自动清理）；--frozen 时禁止修改并在不一致时报错
func SyncLockFile(prog *Program, resolvedMainSymbols map[string]string, frozen bool) (bool, error) {
	if prog == nil {
		return false, nil
	}
	if !prog.HasExtDeps {
		if _, err := os.Stat(prog.LockPath); err == nil {
			if frozen {
				return false, fmt.Errorf("[LOCKFILE_OUTDATED] --frozen 模式下项目已无外部 deps，但仍残留旧锁文件 dado.lock.dado，请先本地运行 dado check 清理")
			}
			if rmErr := os.Remove(prog.LockPath); rmErr != nil {
				return false, fmt.Errorf("清理残留锁文件 dado.lock.dado 失败: %w", rmErr)
			}
			return true, nil
		}
		return false, nil
	}
	desired := BuildDesiredLockFile(prog, resolvedMainSymbols)
	desiredText := FormatLockFile(desired)

	existingBytes, readErr := os.ReadFile(prog.LockPath)
	if readErr != nil {
		if os.IsNotExist(readErr) {
			if frozen {
				return false, fmt.Errorf("[LOCKFILE_MISSING] --frozen 模式下缺少锁文件 dado.lock.dado，请先运行 dado check 生成并提交锁文件")
			}
			if err := os.WriteFile(prog.LockPath, []byte(desiredText), 0644); err != nil {
				return false, fmt.Errorf("写入锁文件 dado.lock.dado 失败: %w", err)
			}
			return true, nil
		}
		return false, fmt.Errorf("读取锁文件 dado.lock.dado 失败: %w", readErr)
	}

	existingNorm := strings.ReplaceAll(string(existingBytes), "\r\n", "\n")
	if existingNorm == desiredText {
		return false, nil
	}
	if frozen {
		return false, fmt.Errorf("[LOCKFILE_OUTDATED] --frozen 模式下检测到 dado.lock.dado 与当前依赖或符号绑定不一致，请先本地运行 dado check 更新锁文件")
	}
	if err := os.WriteFile(prog.LockPath, []byte(desiredText), 0644); err != nil {
		return false, fmt.Errorf("更新锁文件 dado.lock.dado 失败: %w", err)
	}
	return true, nil
}
