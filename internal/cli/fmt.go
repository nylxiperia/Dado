package cli

import (
	"dado/internal/format"
	"encoding/json"
	"fmt"
	"io/fs"
	"os"
	"path/filepath"
	"sort"
	"strings"
)

func cmdFmt(dir string, explicitDir bool, checkOnly bool, paths []string, outFmt outputFormat, opts Options) int {
	files, err := collectFmtTargets(dir, explicitDir, paths)
	if err != nil {
		fmt.Fprintf(opts.Stderr, "fmt 收集目标失败: %v\n", err)
		return 1
	}

	var changed []string
	var parseErrs []string

	for _, filePath := range files {
		rawBytes, err := os.ReadFile(filePath)
		if err != nil {
			parseErrs = append(parseErrs, fmt.Sprintf("%s: 读取失败: %v", filePath, err))
			continue
		}
		orig := string(rawBytes)
		formatted, errs := format.Source(filePath, orig)
		if len(errs) > 0 {
			parseErrs = append(parseErrs, errs...)
			continue
		}
		if orig != formatted {
			display := displayRelPath(dir, filePath)
			changed = append(changed, display)
			if !checkOnly {
				if err := os.WriteFile(filePath, []byte(formatted), 0644); err != nil {
					parseErrs = append(parseErrs, fmt.Sprintf("%s: 写入失败: %v", filePath, err))
				}
			}
		}
	}

	if len(parseErrs) > 0 {
		if outFmt == fmtText {
			for _, e := range parseErrs {
				fmt.Fprintln(opts.Stderr, e)
			}
		} else {
			emitFmtStructured(outFmt, false, checkOnly, changed, parseErrs, opts)
		}
		return 1
	}

	ok := !checkOnly || len(changed) == 0
	switch outFmt {
	case fmtData, fmtJSON:
		emitFmtStructured(outFmt, ok, checkOnly, changed, nil, opts)
	default:
		for _, f := range changed {
			fmt.Fprintln(opts.Stdout, f)
		}
	}

	if !ok {
		return 1
	}
	return 0
}

func emitFmtStructured(outFmt outputFormat, ok, checkOnly bool, changed, errs []string, opts Options) {
	if changed == nil {
		changed = []string{}
	}
	if errs == nil {
		errs = []string{}
	}
	if outFmt == fmtData {
		chItems := make([]string, len(changed))
		for i, c := range changed {
			chItems[i] = ddonQuote(c)
		}
		errItems := make([]string, len(errs))
		for i, e := range errs {
			errItems[i] = ddonQuote(e)
		}
		fmt.Fprintf(opts.Stdout, "rec { ok: %t, check: %t, changed: %s, diagnostics: %s }\n",
			ok, checkOnly, ddonList(chItems), ddonList(errItems))
		return
	}
	b, _ := json.MarshalIndent(map[string]any{
		"ok":          ok,
		"check":       checkOnly,
		"changed":     changed,
		"diagnostics": errs,
	}, "", "  ")
	fmt.Fprintln(opts.Stdout, string(b))
}

func displayRelPath(baseDir, filePath string) string {
	if baseDir != "" {
		if rel, err := filepath.Rel(baseDir, filePath); err == nil && rel != "" && !strings.HasPrefix(rel, "..") {
			return filepath.ToSlash(rel)
		}
	}
	return filepath.ToSlash(filePath)
}

func collectFmtTargets(dir string, explicitDir bool, paths []string) ([]string, error) {
	seen := make(map[string]bool)
	var files []string
	addFile := func(p string) {
		abs, err := filepath.Abs(p)
		if err == nil {
			p = abs
		}
		if !seen[p] {
			seen[p] = true
			files = append(files, p)
		}
	}

	walkDir := func(root string) error {
		return filepath.WalkDir(root, func(p string, d fs.DirEntry, err error) error {
			if err != nil {
				return err
			}
			name := d.Name()
			if d.IsDir() {
				if p != root && (name == "deps" || name == ".dado" || name == ".git") {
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

	if len(paths) == 0 {
		// 默认扫描项目根目录 dado.dado 与 src/**/*.dado，绝不触碰 deps 与 dado.lock.dado
		manifestPath := filepath.Join(dir, "dado.dado")
		if info, err := os.Stat(manifestPath); err == nil && !info.IsDir() {
			addFile(manifestPath)
		}
		srcDir := filepath.Join(dir, "src")
		if info, err := os.Stat(srcDir); err == nil && info.IsDir() {
			if err := walkDir(srcDir); err != nil {
				return nil, err
			}
		}
	} else {
		for _, raw := range paths {
			target := raw
			if !filepath.IsAbs(target) && dir != "" && dir != "." {
				candidate := filepath.Join(dir, target)
				if explicitDir {
					target = candidate
				} else if _, err := os.Stat(candidate); err == nil {
					target = candidate
				}
			}
			info, err := os.Stat(target)
			if err != nil {
				return nil, fmt.Errorf("路径不存在: %s", raw)
			}
			if info.IsDir() {
				if err := walkDir(target); err != nil {
					return nil, err
				}
			} else {
				if filepath.Base(target) == "dado.lock.dado" {
					continue
				}
				addFile(target)
			}
		}
	}

	sort.Strings(files)
	return files, nil
}
