package cli

import (
	"dado/internal/ast"
	"dado/internal/dadort"
	"dado/internal/irbuild"
	"dado/internal/loader"
	"encoding/json"
	"fmt"
	"io/fs"
	"os"
	"path/filepath"
	stdruntime "runtime"
	"sort"
	"strings"
	"time"
)

type buildOptions struct {
	appName     string
	outputBin   string
	emitIR      string
	keepGen     string
	targetOS    string
	targetArch  string
	perfEnabled bool
	outFmt      outputFormat
}

func validateTargetOS(raw string) (string, error) {
	v := strings.ToLower(strings.TrimSpace(raw))
	switch v {
	case "linux", "windows", "darwin":
		return v, nil
	default:
		return "", fmt.Errorf("--os 仅支持 linux、windows 或 darwin，实际得到: %q", raw)
	}
}

func validateTargetArch(raw string) (string, error) {
	v := strings.ToLower(strings.TrimSpace(raw))
	switch v {
	case "amd64", "arm64":
		return v, nil
	default:
		return "", fmt.Errorf("--arch 仅支持 amd64 或 arm64，实际得到: %q", raw)
	}
}

func parseBuildOptions(args []string) (buildOptions, error) {
	var bo buildOptions
	var pos []string
	for i := 0; i < len(args); i++ {
		a := args[i]
		switch {
		case a == "-o" || a == "--output":
			if i+1 >= len(args) {
				return bo, fmt.Errorf("%s 缺少输出二进制路径", a)
			}
			bo.outputBin = args[i+1]
			i++
		case strings.HasPrefix(a, "-o="):
			bo.outputBin = strings.TrimPrefix(a, "-o=")
		case strings.HasPrefix(a, "--output="):
			bo.outputBin = strings.TrimPrefix(a, "--output=")
		case a == "--emit-ir":
			if i+1 >= len(args) {
				return bo, fmt.Errorf("--emit-ir 缺少输出文件路径")
			}
			bo.emitIR = args[i+1]
			i++
		case strings.HasPrefix(a, "--emit-ir="):
			bo.emitIR = strings.TrimPrefix(a, "--emit-ir=")
		case a == "--keep-gen":
			if i+1 >= len(args) {
				return bo, fmt.Errorf("--keep-gen 缺少目录路径")
			}
			bo.keepGen = args[i+1]
			i++
		case strings.HasPrefix(a, "--keep-gen="):
			bo.keepGen = strings.TrimPrefix(a, "--keep-gen=")
		case a == "--os":
			if i+1 >= len(args) {
				return bo, fmt.Errorf("--os 缺少目标操作系统（linux|windows|darwin）")
			}
			v, err := validateTargetOS(args[i+1])
			if err != nil {
				return bo, err
			}
			bo.targetOS = v
			i++
		case strings.HasPrefix(a, "--os="):
			v, err := validateTargetOS(strings.TrimPrefix(a, "--os="))
			if err != nil {
				return bo, err
			}
			bo.targetOS = v
		case a == "--arch":
			if i+1 >= len(args) {
				return bo, fmt.Errorf("--arch 缺少目标架构（amd64|arm64）")
			}
			v, err := validateTargetArch(args[i+1])
			if err != nil {
				return bo, err
			}
			bo.targetArch = v
			i++
		case strings.HasPrefix(a, "--arch="):
			v, err := validateTargetArch(strings.TrimPrefix(a, "--arch="))
			if err != nil {
				return bo, err
			}
			bo.targetArch = v
		case strings.HasPrefix(a, "-"):
			return bo, fmt.Errorf("build 未知选项: %s", a)
		default:
			pos = append(pos, a)
		}
	}
	if len(pos) > 1 {
		return bo, fmt.Errorf("build 最多指定 1 个 app 入口名，实际得到: %v", pos)
	}
	if len(pos) == 1 {
		bo.appName = pos[0]
	}
	return bo, nil
}

func cmdBuild(dir, hostTarget string, noFix bool, bo buildOptions, opts Options) int {
	tStart := time.Now()
	prog, res, _, ok := loadAndCheck(dir, hostTarget, !noFix, bo.outFmt == fmtText, opts.Stderr)
	if !ok {
		return 1
	}

	// 自动选取唯一 app 或校验显式指定的 app
	appName := bo.appName
	if appName == "" {
		var apps []string
		for _, u := range prog.Units {
			if u.Kind == ast.UnitApp && u.PackageID == loader.PkgMain {
				apps = append(apps, u.FullName())
			}
		}
		sort.Strings(apps)
		if len(apps) == 0 {
			fmt.Fprintln(opts.Stderr, "构建失败：主项目未定义任何 app 入口")
			return 1
		}
		if len(apps) > 1 {
			fmt.Fprintf(opts.Stderr, "构建失败：项目存在多个 app 入口（%s），请显式指定：dado build <app_name>\n", strings.Join(apps, ", "))
			return 1
		}
		appName = apps[0]
	}

	// 1. Go 单真相前端构建闭合 Typed IR（可选注入 --perf 探针）
	irProg, err := irbuild.BuildWithPerf(prog, res, appName, bo.perfEnabled)
	if err != nil {
		fmt.Fprintf(opts.Stderr, "IR 构建失败: %v\n", err)
		return 1
	}

	irPath := bo.emitIR
	if irPath != "" && !filepath.IsAbs(irPath) && dir != "" && dir != "." {
		irPath = filepath.Join(dir, irPath)
	}

	isExplicitGen := bo.keepGen != ""
	genDir := bo.keepGen
	if genDir == "" {
		tmpGen, mkErr := os.MkdirTemp("", "dado-build-*")
		if mkErr != nil {
			fmt.Fprintf(opts.Stderr, "创建临时构建目录失败: %v\n", mkErr)
			return 1
		}
		defer os.RemoveAll(tmpGen)
		genDir = tmpGen
	} else if !filepath.IsAbs(genDir) && dir != "" && dir != "." {
		genDir = filepath.Join(dir, genDir)
	}

	effectiveOS := bo.targetOS
	if effectiveOS == "" {
		effectiveOS = stdruntime.GOOS
	}
	outBin := bo.outputBin
	if outBin == "" {
		base := strings.ReplaceAll(appName, ".", "_")
		if effectiveOS == "windows" {
			base += ".exe"
		}
		outBin = filepath.Join(dir, base)
	} else if !filepath.IsAbs(outBin) && dir != "" && dir != "." {
		outBin = filepath.Join(dir, outBin)
	}
	absOutBin, err := filepath.Abs(outBin)
	if err != nil {
		fmt.Fprintf(opts.Stderr, "解析输出路径失败: %v\n", err)
		return 1
	}

	// 2-4. 纯 Dado 转译 + host/go/ 隔离拷贝与 go.mod MVS 合并 + go build（默认附带 -ldflags="-s -w" 及可选交叉编译目标）
	emitMs, goBuildMs, err := buildNativeBinaryTarget(irProg, genDir, bo.keepGen, dir, isExplicitGen, isExplicitGen, absOutBin, irPath, bo.targetOS, bo.targetArch)
	if err != nil {
		fmt.Fprintf(opts.Stderr, "%v\n", err)
		return 1
	}

	totalMs := time.Since(tStart).Milliseconds()
	switch bo.outFmt {
	case fmtData:
		fmt.Fprintf(opts.Stdout, "rec { ok: true, app: %s, output: %s, emit_ms: %d, go_build_ms: %d, total_ms: %d }\n",
			ddonQuote(appName), ddonQuote(filepath.ToSlash(absOutBin)), emitMs, goBuildMs, totalMs)
	case fmtJSON:
		b, _ := json.MarshalIndent(map[string]any{
			"ok":          true,
			"app":         appName,
			"output":      filepath.ToSlash(absOutBin),
			"emit_ms":     emitMs,
			"go_build_ms": goBuildMs,
			"total_ms":    totalMs,
		}, "", "  ")
		fmt.Fprintln(opts.Stdout, string(b))
	default:
		fmt.Fprintf(opts.Stdout, "OK: 已编译 %s -> %s (纯 Dado 转译 %dms, go build %dms, 总计 %dms)\n",
			appName, filepath.ToSlash(absOutBin), emitMs, goBuildMs, totalMs)
	}
	return 0
}

const (
	dadoGenMarkerFile   = ".dado-gen-marker"
	dadoGenMarkerHeader = "dado-generated-build-dir"
)

func validateGenDir(genDir, rawKeepGen, projectDir string, isExplicit bool) error {
	absGen, err := filepath.Abs(genDir)
	if err != nil {
		return err
	}
	absGen = filepath.Clean(absGen)
	if absGen == filepath.Dir(absGen) {
		return fmt.Errorf("禁止将构建目录指向文件系统根目录: %s", absGen)
	}
	if isExplicit {
		trimmed := strings.TrimSpace(rawKeepGen)
		if trimmed == "." || trimmed == ".." {
			return fmt.Errorf("--keep-gen 禁止指向 %q", trimmed)
		}
		absProj, err := filepath.Abs(projectDir)
		if err != nil {
			return err
		}
		absProj = filepath.Clean(absProj)
		if sameOrAncestorPath(absGen, absProj) {
			return fmt.Errorf("--keep-gen 禁止指向项目目录或其父目录: %s", absGen)
		}
		if fi, statErr := os.Stat(absGen); statErr == nil {
			if !fi.IsDir() {
				return fmt.Errorf("--keep-gen 目标路径已存在且不是目录: %s", absGen)
			}
			entries, readErr := os.ReadDir(absGen)
			if readErr != nil {
				return readErr
			}
			if len(entries) > 0 {
				markerPath := filepath.Join(absGen, dadoGenMarkerFile)
				raw, mErr := os.ReadFile(markerPath)
				if mErr != nil || !isValidGenMarker(string(raw)) {
					return fmt.Errorf("--keep-gen 目录非空且缺少合法 %s 标记，拒绝清空以防误删: %s", dadoGenMarkerFile, absGen)
				}
			}
		}
	}
	return nil
}

func isValidGenMarker(content string) bool {
	first := strings.TrimSpace(strings.SplitN(content, "\n", 2)[0])
	return first == dadoGenMarkerHeader
}

func parseGenMarkerEntries(content string) ([]string, bool) {
	lines := strings.Split(strings.ReplaceAll(content, "\r\n", "\n"), "\n")
	if len(lines) == 0 || strings.TrimSpace(lines[0]) != dadoGenMarkerHeader {
		return nil, false
	}
	var entries []string
	for _, ln := range lines[1:] {
		t := strings.TrimSpace(ln)
		if t == "" || strings.Contains(t, "/") || strings.Contains(t, "\\") || t == "." || t == ".." {
			continue
		}
		entries = append(entries, t)
	}
	return entries, true
}

func writeGenMarker(genDir string, managedEntries []string) error {
	var b strings.Builder
	b.WriteString(dadoGenMarkerHeader + "\n")
	for _, e := range managedEntries {
		b.WriteString(e + "\n")
	}
	return os.WriteFile(filepath.Join(genDir, dadoGenMarkerFile), []byte(b.String()), 0644)
}

func prepareGenDir(genDir, rawKeepGen, projectDir string, isExplicit bool) error {
	if err := validateGenDir(genDir, rawKeepGen, projectDir, isExplicit); err != nil {
		return err
	}
	absGen, err := filepath.Abs(genDir)
	if err != nil {
		return err
	}
	absGen = filepath.Clean(absGen)
	if isExplicit {
		if fi, statErr := os.Stat(absGen); statErr == nil && fi.IsDir() {
			markerPath := filepath.Join(absGen, dadoGenMarkerFile)
			if raw, mErr := os.ReadFile(markerPath); mErr == nil {
				entries, ok := parseGenMarkerEntries(string(raw))
				if ok {
					if len(entries) > 0 {
						for _, name := range entries {
							if err := os.RemoveAll(filepath.Join(absGen, name)); err != nil {
								return err
							}
						}
					} else {
						// 兼容旧版空清单标记：仅清理已知生成项，绝不误删目录内用户文件
						for _, known := range []string{"dado_rt", "bridges", "go.mod", "go.sum"} {
							_ = os.RemoveAll(filepath.Join(absGen, known))
						}
						if dirEntries, rErr := os.ReadDir(absGen); rErr == nil {
							for _, de := range dirEntries {
								if !de.IsDir() && strings.HasSuffix(de.Name(), ".go") {
									_ = os.Remove(filepath.Join(absGen, de.Name()))
								}
							}
						}
					}
					_ = os.Remove(markerPath)
					return writeGenMarker(absGen, nil)
				}
			}
			// 空目录直接复用
			if dirEntries, rErr := os.ReadDir(absGen); rErr == nil && len(dirEntries) == 0 {
				return writeGenMarker(absGen, nil)
			}
		}
	}
	if err := os.RemoveAll(absGen); err != nil {
		return err
	}
	if err := os.MkdirAll(absGen, 0755); err != nil {
		return err
	}
	return writeGenMarker(absGen, nil)
}

func sameOrAncestorPath(candidate, target string) bool {
	rel, err := filepath.Rel(candidate, target)
	if err != nil {
		return false
	}
	rel = filepath.Clean(rel)
	if rel == "." {
		return true
	}
	if rel == ".." || strings.HasPrefix(rel, ".."+string(filepath.Separator)) {
		return false
	}
	return !filepath.IsAbs(rel)
}

func sanitizeBuildSlug(s string) string {
	var b strings.Builder
	for _, r := range s {
		if (r >= 'a' && r <= 'z') || (r >= 'A' && r <= 'Z') || (r >= '0' && r <= '9') || r == '_' || r == '-' {
			b.WriteRune(r)
		} else {
			b.WriteByte('_')
		}
	}
	return b.String()
}

func writeEmbeddedRT(rtDir string) error {
	return fs.WalkDir(dadort.FS, "rt", func(path string, d fs.DirEntry, err error) error {
		if err != nil || d.IsDir() {
			return err
		}
		raw, err := dadort.FS.ReadFile(path)
		if err != nil {
			return err
		}
		return os.WriteFile(filepath.Join(rtDir, filepath.Base(path)), raw, 0644)
	})
}
