package fix

import (
	"dado/internal/checker"
	"dado/internal/format"
	"dado/internal/loader"
	"dado/internal/parser"
	"io/fs"
	"os"
	"path/filepath"
	"sort"
	"strings"
)

const maxLayer2Rounds = 8

// AutoFixProject 对主项目自有 .dado 文件执行双层自动清洗（先第 1 层预解析方言清洗，再第 2 层 AST+类型迭代收敛，最多 8 轮）。
// 严禁触碰外部依赖（deps）与 .dado/ 缓存目录；任何包含词法/语法错误而无法完整解析的文件绝不写回磁盘。
// 返回本轮实际改写过磁盘内容的文件列表（相对 projectDir 的正斜杠路径，已排序）。
func AutoFixProject(dir, target string) []string {
	files := collectMainProjectFiles(dir)
	if len(files) == 0 {
		return nil
	}

	origContents := make(map[string]string, len(files))
	curContents := make(map[string]string, len(files))
	fileSet := make(map[string]bool, len(files))
	for _, f := range files {
		raw, err := os.ReadFile(f)
		if err != nil {
			continue
		}
		s := string(raw)
		origContents[f] = s
		curContents[f] = s
		fileSet[f] = true
	}

	// 阶段 1：第 1 层词法/预解析方言清洗（仅当清洗后可 0 报错解析时才规范格式化并落盘）
	for _, f := range files {
		orig, ok := curContents[f]
		if !ok {
			continue
		}
		cleaned, changed := CleanLayer1(orig)
		if !changed {
			continue
		}
		unit, comments, errs := parser.ParseFileWithComments(f, cleaned)
		if len(errs) > 0 || unit == nil {
			// 安全红线：清洗后仍无法解析的文件绝不把半成品写回磁盘
			continue
		}
		formatted := format.Unit(unit, comments)
		if f2, errs2 := format.Source(f, formatted); len(errs2) == 0 && f2 != "" {
			formatted = f2
		} else if len(errs2) > 0 {
			continue
		}
		if formatted != orig {
			if err := os.WriteFile(f, []byte(formatted), 0644); err == nil {
				curContents[f] = formatted
			}
		}
	}

	// 阶段 2：第 2 层 AST + 类型感知语义纠偏（最多迭代 8 轮直至收敛）
	for round := 0; round < maxLayer2Rounds; round++ {
		prog, loadErrs := loader.LoadProject(dir)
		if prog == nil {
			break
		}
		res := checker.CheckWithTarget(prog, target)
		if len(loadErrs) == 0 && len(res.Diagnostics) == 0 {
			break
		}

		roundChanged := false
		for _, u := range prog.Units {
			if u.PackageID != loader.PkgMain {
				continue
			}
			absFile, err := filepath.Abs(u.File)
			if err != nil || !fileSet[absFile] {
				continue
			}
			// 安全红线（P0-1）：先校验 u.Source 自身 0 词法/语法错误，严禁将 Parser 错误恢复产出的残缺 AST 写回磁盘
			_, comments, parseErrs := parser.ParseFileWithComments(u.File, u.Source)
			if len(parseErrs) > 0 {
				continue
			}
			if !fixUnitLayer2(prog, res, u) {
				continue
			}

			formatted := format.Unit(u, comments)
			f2, errs2 := format.Source(u.File, formatted)
			if len(errs2) > 0 || f2 == "" {
				// 安全兜底：绝不写入无法解析的源码
				continue
			}
			formatted = f2
			if formatted != curContents[absFile] {
				if err := os.WriteFile(absFile, []byte(formatted), 0644); err == nil {
					curContents[absFile] = formatted
					roundChanged = true
				}
			}
		}
		if !roundChanged {
			break
		}
	}

	var modified []string
	absDir, _ := filepath.Abs(dir)
	for _, f := range files {
		orig, ok := origContents[f]
		if !ok {
			continue
		}
		if curContents[f] != orig {
			disp := filepath.ToSlash(f)
			if absDir != "" {
				if rel, err := filepath.Rel(absDir, f); err == nil && rel != "" && !strings.HasPrefix(rel, "..") {
					disp = filepath.ToSlash(rel)
				}
			}
			modified = append(modified, disp)
		}
	}
	sort.Strings(modified)
	return modified
}

// collectMainProjectFiles 严格收集主项目自有 .dado 文件（根目录 dado.dado 与 src/**/*.dado），
// 绝不包含 deps/、.dado/、.git/ 或 dado.lock.dado。
func collectMainProjectFiles(dir string) []string {
	seen := make(map[string]bool)
	var files []string
	addFile := func(p string) {
		abs, err := filepath.Abs(p)
		if err != nil {
			abs = p
		}
		if !seen[abs] {
			seen[abs] = true
			files = append(files, abs)
		}
	}

	manifestPath := filepath.Join(dir, "dado.dado")
	if info, err := os.Stat(manifestPath); err == nil && !info.IsDir() {
		addFile(manifestPath)
	}

	srcDir := filepath.Join(dir, "src")
	if info, err := os.Stat(srcDir); err == nil && info.IsDir() {
		_ = filepath.WalkDir(srcDir, func(p string, d fs.DirEntry, err error) error {
			if err != nil {
				return nil
			}
			name := d.Name()
			if d.IsDir() {
				if p != srcDir && (name == "deps" || name == ".dado" || name == ".git") {
					return filepath.SkipDir
				}
				return nil
			}
			if strings.HasSuffix(name, ".dado") && name != "dado.lock.dado" {
				addFile(p)
			}
			return nil
		})
	}
	sort.Strings(files)
	return files
}
