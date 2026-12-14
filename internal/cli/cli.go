package cli

import (
	"context"
	"dado/internal/ast"
	"dado/internal/checker"
	"dado/internal/fix"
	"dado/internal/irbuild"
	"dado/internal/loader"
	"dado/internal/runtime"
	"encoding/json"
	"fmt"
	"io"
	"os"
	"os/signal"
	"path/filepath"
	"sort"
	"strconv"
	"strings"
	"sync"
	"syscall"
	"time"
)

type Options struct {
	Stdin  io.Reader
	Stdout io.Writer
	Stderr io.Writer
}

type outputFormat int

const (
	fmtText outputFormat = iota
	fmtData
	fmtJSON
)

func parsePerfFlag(arg string) (matched bool, perfFmt string, err error) {
	if arg == "--perf" {
		return true, "text", nil
	}
	if !strings.HasPrefix(arg, "--perf=") {
		return false, "", nil
	}
	v := strings.ToLower(strings.TrimSpace(strings.TrimPrefix(arg, "--perf=")))
	switch v {
	case "text", "data", "json":
		return true, v, nil
	default:
		return true, "", fmt.Errorf("--perf 仅支持 text、data 或 json 格式，实际得到: %q", strings.TrimPrefix(arg, "--perf="))
	}
}

func Run(args []string, opts Options) int {
	// 规范 6.2 & 次底层规范 §1.1：dado 自身全局参数（--dir / --target / --no-fix / --perf）严格解析于子命令之前，
	// 保证 `dado [--perf] [--dir <path>] run <app> ...` 中 <app> 之后的全部参数 100% 透传给目标 app
	globalDir := "."
	hasGlobalDir := false
	globalTarget := "go"
	hasGlobalTarget := false
	noFix := false
	perfEnabled := false
	perfFmt := "text"
	i := 0
	for i < len(args) {
		if args[i] == "--dir" {
			if i+1 >= len(args) {
				fmt.Fprintln(opts.Stderr, "参数 --dir 缺少路径值")
				return 1
			}
			globalDir = args[i+1]
			hasGlobalDir = true
			i += 2
			continue
		}
		if strings.HasPrefix(args[i], "--dir=") {
			globalDir = strings.TrimPrefix(args[i], "--dir=")
			hasGlobalDir = true
			i++
			continue
		}
		if args[i] == "--target" {
			if i+1 >= len(args) {
				fmt.Fprintln(opts.Stderr, "参数 --target 缺少宿主目标名")
				return 1
			}
			globalTarget = args[i+1]
			hasGlobalTarget = true
			i += 2
			continue
		}
		if strings.HasPrefix(args[i], "--target=") {
			globalTarget = strings.TrimPrefix(args[i], "--target=")
			hasGlobalTarget = true
			i++
			continue
		}
		if args[i] == "--no-fix" {
			noFix = true
			i++
			continue
		}
		if matched, pf, err := parsePerfFlag(args[i]); matched {
			if err != nil {
				fmt.Fprintln(opts.Stderr, err)
				return 1
			}
			perfEnabled = true
			perfFmt = pf
			i++
			continue
		}
		break
	}

	if i >= len(args) {
		printUsage(opts.Stderr)
		return 1
	}

	cmd := args[i]
	rest := args[i+1:]
	if perfEnabled && cmd != "run" && cmd != "test" && cmd != "build" {
		fmt.Fprintf(opts.Stderr, "--perf 仅支持 run、test 与 build 子命令（不支持 %s）\n", cmd)
		return 1
	}

	switch cmd {
	case "check":
		dir, target, outFmt, extra := extractCommonFlags(globalDir, hasGlobalDir, globalTarget, hasGlobalTarget, rest)
		frozen := false
		var badExtra []string
		for _, a := range extra {
			if a == "--frozen" {
				frozen = true
			} else if a == "--no-fix" {
				noFix = true
			} else {
				badExtra = append(badExtra, a)
			}
		}
		if len(badExtra) > 0 {
			fmt.Fprintf(opts.Stderr, "check 不接受多余参数: %v\n", badExtra)
			return 1
		}
		return cmdCheck(dir, target, frozen, noFix, outFmt, opts)
	case "find":
		dir, target, outFmt, extra := extractCommonFlags(globalDir, hasGlobalDir, globalTarget, hasGlobalTarget, rest)
		fOpts, err := parseFindOptions(extra)
		if err != nil {
			fmt.Fprintf(opts.Stderr, "find 参数错误: %v\n", err)
			return 1
		}
		fOpts.outFmt = outFmt
		return cmdFind(dir, target, fOpts, opts)
	case "callers":
		dir, target, outFmt, extra := extractCommonFlags(globalDir, hasGlobalDir, globalTarget, hasGlobalTarget, rest)
		if len(extra) != 1 {
			fmt.Fprintln(opts.Stderr, "用法: dado [--dir <项目目录>] callers <领域.名称 | 领域.类型.成员> [--data | --json]")
			return 1
		}
		return cmdCallers(dir, target, extra[0], outFmt, opts)
	case "fmt":
		hasExplicitDir := hasGlobalDir
		for _, a := range rest {
			if a == "--dir" || strings.HasPrefix(a, "--dir=") {
				hasExplicitDir = true
				break
			}
		}
		dir, _, outFmt, extra := extractCommonFlags(globalDir, hasGlobalDir, globalTarget, hasGlobalTarget, rest)
		checkOnly := false
		var paths []string
		for _, a := range extra {
			if a == "--check" {
				checkOnly = true
			} else if strings.HasPrefix(a, "-") {
				fmt.Fprintf(opts.Stderr, "fmt 未知选项: %s\n", a)
				return 1
			} else {
				paths = append(paths, a)
			}
		}
		return cmdFmt(dir, hasExplicitDir, checkOnly, paths, outFmt, opts)
	case "init":
		dir, _, _, extra := extractCommonFlags(globalDir, hasGlobalDir, globalTarget, hasGlobalTarget, rest)
		isLib := false
		var posArgs []string
		for _, a := range extra {
			if a == "-h" || a == "--help" {
				printInitUsage(opts.Stdout)
				return 0
			}
			if a == "--lib" {
				isLib = true
				continue
			}
			if strings.HasPrefix(a, "-") {
				fmt.Fprintf(opts.Stderr, "init 未知选项: %s\n", a)
				return 1
			}
			posArgs = append(posArgs, a)
		}
		if len(posArgs) != 1 {
			printInitUsage(opts.Stderr)
			return 1
		}
		return cmdInit(dir, posArgs[0], isLib, opts)
	case "test":
		dir, target, outFmt, extra := extractCommonFlags(globalDir, hasGlobalDir, globalTarget, hasGlobalTarget, rest)
		var posExtra []string
		for _, a := range extra {
			if a == "--no-fix" {
				noFix = true
				continue
			}
			if matched, pf, err := parsePerfFlag(a); matched {
				if err != nil {
					fmt.Fprintln(opts.Stderr, err)
					return 1
				}
				perfEnabled = true
				perfFmt = pf
				continue
			}
			if strings.HasPrefix(a, "-") {
				fmt.Fprintf(opts.Stderr, "test 未知选项: %s\n", a)
				return 1
			}
			posExtra = append(posExtra, a)
		}
		if len(posExtra) > 1 {
			fmt.Fprintf(opts.Stderr, "test 最多接受 1 个名称或前缀过滤参数，得到: %v\n", posExtra)
			return 1
		}
		filter := ""
		if len(posExtra) == 1 {
			filter = posExtra[0]
		}
		return cmdTest(dir, target, filter, noFix, perfEnabled, perfFmt, outFmt, opts)
	case "build":
		dir, target, outFmt, extra := extractCommonFlags(globalDir, hasGlobalDir, globalTarget, hasGlobalTarget, rest)
		var buildArgs []string
		for _, a := range extra {
			if a == "--no-fix" {
				noFix = true
				continue
			}
			if matched, pf, err := parsePerfFlag(a); matched {
				if err != nil {
					fmt.Fprintln(opts.Stderr, err)
					return 1
				}
				perfEnabled = true
				perfFmt = pf
				continue
			}
			buildArgs = append(buildArgs, a)
		}
		bo, err := parseBuildOptions(buildArgs)
		if err != nil {
			fmt.Fprintf(opts.Stderr, "build 参数错误: %v\n", err)
			return 1
		}
		bo.outFmt = outFmt
		bo.perfEnabled = perfEnabled
		return cmdBuild(dir, target, noFix, bo, opts)
	case "run":
		// 严格透传：run <app> 之后所有参数 100% 原封不动交给目标 app，绝不拦截 --dir / --target / --data / --no-fix / --perf
		if len(rest) < 1 {
			fmt.Fprintln(opts.Stderr, "用法: dado [--dir <项目目录>] [--target <宿主>] [--no-fix] [--perf[=text|data|json]] run <领域.app名> [--参数名 值 ...]")
			return 1
		}
		return cmdRun(globalDir, globalTarget, rest[0], noFix, perfEnabled, perfFmt, rest[1:], opts)
	case "-h", "--help", "help":
		printUsage(opts.Stdout)
		return 0
	default:
		fmt.Fprintf(opts.Stderr, "未知子命令: %s\n", cmd)
		printUsage(opts.Stderr)
		return 1
	}
}

func printUsage(w io.Writer) {
	fmt.Fprintln(w, "Dado v2 极简内核 CLI")
	fmt.Fprintln(w, "用法:")
	fmt.Fprintln(w, "  dado [--dir <path>] init [--lib] <项目名>   （在 --dir 默认当前目录原地初始化，不自动创建 <项目名>/ 子目录）")
	fmt.Fprintln(w, "  dado [--dir <path>] fmt [--check] [path...]")
	fmt.Fprintln(w, "  dado [--dir <path>] [--no-fix] check [--frozen] [--target <host>] [--data|--json]")
	fmt.Fprintln(w, "  dado [--dir <path>] find [关键词...] [--kind <kind>] [--in <Type>] [--out <Type>] [--host go] [--limit N] [--page P] [--all] [--data|--json]")
	fmt.Fprintln(w, "  dado [--dir <path>] callers <领域.名称 | 领域.类型.成员> [--data|--json]")
	fmt.Fprintln(w, "  dado [--dir <path>] [--no-fix] [--perf[=text|data|json]] test [名称或前缀] [--target <host>] [--data|--json]")
	fmt.Fprintln(w, "  dado [--dir <path>] [--target <host>] [--no-fix] [--perf[=text|data|json]] run <app名> [--参数 值 ...]")
	fmt.Fprintln(w, "  dado [--dir <path>] [--no-fix] [--perf] build [<app名>] [-o <输出路径>] [--os <linux|windows|darwin>] [--arch <amd64|arm64>] [--emit-ir <文件>] [--keep-gen <目录>] [--data|--json]")
	fmt.Fprintln(w, "全局选项:")
	fmt.Fprintln(w, "  --no-fix                  禁用 check/test/run/build 遇到方言或笔误时的自动规范化写盘（只读模式）")
	fmt.Fprintln(w, "  --perf[=text|data|json]   开启业务包性能热力图与 COW/bridge/锁等待采样（run/test 直接输出至 stderr；build 编译探针二进制响应 DADO_PERF=1|text|data|json）")
}

func printInitUsage(w io.Writer) {
	fmt.Fprintln(w, "用法: dado [--dir <项目目录>] init [--lib] <项目名>")
	fmt.Fprintln(w, "说明:")
	fmt.Fprintln(w, "  - 在 --dir（默认当前目录）原地初始化项目骨架，不自动创建 <项目名>/ 子目录")
	fmt.Fprintln(w, "  - 默认生成带 app 入口的应用骨架（src/main/cli.dado）")
	fmt.Fprintln(w, "  - 传入 --lib 时生成无 app 入口的复用库骨架（根据项目名自动推导安全领域名 src/<area>/hello.dado）")
}

func extractCommonFlags(defaultDir string, hasGlobalDir bool, defaultTarget string, hasGlobalTarget bool, args []string) (string, string, outputFormat, []string) {
	dir := defaultDir
	target := defaultTarget
	outFmt := fmtText
	var out []string
	for i := 0; i < len(args); i++ {
		if !hasGlobalDir && args[i] == "--dir" && i+1 < len(args) {
			dir = args[i+1]
			i++
			continue
		}
		if !hasGlobalDir && strings.HasPrefix(args[i], "--dir=") {
			dir = strings.TrimPrefix(args[i], "--dir=")
			continue
		}
		if !hasGlobalTarget && args[i] == "--target" && i+1 < len(args) {
			target = args[i+1]
			i++
			continue
		}
		if !hasGlobalTarget && strings.HasPrefix(args[i], "--target=") {
			target = strings.TrimPrefix(args[i], "--target=")
			continue
		}
		if args[i] == "--data" {
			outFmt = fmtData
			continue
		}
		if args[i] == "--json" {
			outFmt = fmtJSON
			continue
		}
		out = append(out, args[i])
	}
	return dir, target, outFmt, out
}

type findOptions struct {
	keywords     []string
	kindFilter   string
	inFilter     string
	outFilter    string
	hostTarget   string
	limit        int
	page         int
	includeTests bool
	outFmt       outputFormat
}

func parseFindOptions(args []string) (findOptions, error) {
	fo := findOptions{page: 1}
	for i := 0; i < len(args); i++ {
		a := args[i]
		switch {
		case a == "--all":
			fo.includeTests = true
		case a == "--kind":
			if i+1 >= len(args) {
				return fo, fmt.Errorf("--kind 缺少单元类别（如 pack/type/data/bridge/app/test）")
			}
			fo.kindFilter = strings.ToLower(strings.TrimSpace(args[i+1]))
			i++
		case strings.HasPrefix(a, "--kind="):
			fo.kindFilter = strings.ToLower(strings.TrimSpace(strings.TrimPrefix(a, "--kind=")))
		case a == "--in":
			if i+1 >= len(args) {
				return fo, fmt.Errorf("--in 缺少类型名")
			}
			fo.inFilter = args[i+1]
			i++
		case strings.HasPrefix(a, "--in="):
			fo.inFilter = strings.TrimPrefix(a, "--in=")
		case a == "--out":
			if i+1 >= len(args) {
				return fo, fmt.Errorf("--out 缺少类型名")
			}
			fo.outFilter = args[i+1]
			i++
		case strings.HasPrefix(a, "--out="):
			fo.outFilter = strings.TrimPrefix(a, "--out=")
		case a == "--host":
			if i+1 >= len(args) {
				return fo, fmt.Errorf("--host 缺少目标宿主名（如 go）")
			}
			h := strings.ToLower(strings.TrimSpace(args[i+1]))
			if h != "go" {
				return fo, fmt.Errorf("--host 目前仅支持 go，实际得到: %q", args[i+1])
			}
			fo.hostTarget = h
			i++
		case strings.HasPrefix(a, "--host="):
			rawH := strings.TrimPrefix(a, "--host=")
			h := strings.ToLower(strings.TrimSpace(rawH))
			if h != "go" {
				return fo, fmt.Errorf("--host 目前仅支持 go，实际得到: %q", rawH)
			}
			fo.hostTarget = h
		case a == "--limit":
			if i+1 >= len(args) {
				return fo, fmt.Errorf("--limit 缺少整数值")
			}
			n, err := strconv.Atoi(args[i+1])
			if err != nil || n < 0 {
				return fo, fmt.Errorf("--limit 必须为非负整数: %q", args[i+1])
			}
			fo.limit = n
			i++
		case strings.HasPrefix(a, "--limit="):
			n, err := strconv.Atoi(strings.TrimPrefix(a, "--limit="))
			if err != nil || n < 0 {
				return fo, fmt.Errorf("--limit 必须为非负整数")
			}
			fo.limit = n
		case a == "--page":
			if i+1 >= len(args) {
				return fo, fmt.Errorf("--page 缺少正整数页码")
			}
			n, err := strconv.Atoi(args[i+1])
			if err != nil || n < 1 {
				return fo, fmt.Errorf("--page 必须为 >= 1 的整数: %q", args[i+1])
			}
			fo.page = n
			i++
		case strings.HasPrefix(a, "--page="):
			n, err := strconv.Atoi(strings.TrimPrefix(a, "--page="))
			if err != nil || n < 1 {
				return fo, fmt.Errorf("--page 必须为 >= 1 的整数")
			}
			fo.page = n
		case strings.HasPrefix(a, "--"):
			return fo, fmt.Errorf("未知参数 %s", a)
		default:
			for _, tok := range strings.Fields(a) {
				fo.keywords = append(fo.keywords, strings.ToLower(tok))
			}
		}
	}
	return fo, nil
}

func loadAndCheck(dir, target string, allowFix, emitNotice bool, stderr io.Writer) (*loader.Program, *checker.Result, []string, bool) {
	prog, loadErrs := loader.LoadProject(dir)
	var res *checker.Result
	if len(loadErrs) == 0 {
		res = checker.CheckWithTarget(prog, target)
		if len(res.Diagnostics) == 0 {
			// 快路径：0 报错，零额外扫描、零磁盘写入
			return prog, res, nil, true
		}
	}

	var fixedFiles []string
	if allowFix {
		fixedFiles = fix.AutoFixProject(dir, target)
		if len(fixedFiles) > 0 {
			// 先落盘再从头重新加载与完整检查，确保所有剩余报错、测试断言与 ? 链行号 100% 对应磁盘最新源码
			prog, loadErrs = loader.LoadProject(dir)
			res = nil
			if len(loadErrs) == 0 {
				res = checker.CheckWithTarget(prog, target)
				if len(res.Diagnostics) == 0 {
					// 洗完后 0 报错：彻底安静
					return prog, res, nil, true
				}
			}
		}
	}

	if len(fixedFiles) > 0 && emitNotice && stderr != nil {
		fmt.Fprintf(stderr, "已自动规范化 %s，以下行号对应最新文件内容\n", strings.Join(fixedFiles, ", "))
	}

	if len(loadErrs) > 0 {
		if stderr != nil {
			for _, e := range loadErrs {
				fmt.Fprintln(stderr, e)
			}
		}
		return prog, nil, loadErrs, false
	}
	var diagStrs []string
	for _, d := range res.Diagnostics {
		s := d.String()
		diagStrs = append(diagStrs, s)
		if stderr != nil {
			fmt.Fprintln(stderr, s)
		}
	}
	return prog, res, diagStrs, false
}

// loadForQuery 支持局部编译/解析报错时降级基于已解析封面照常工作（规范 6.2）
func loadForQuery(dir, target string, stderr io.Writer) (*loader.Program, *checker.Result, int, bool) {
	prog, loadErrs := loader.LoadProject(dir)
	if prog == nil || len(prog.Units) == 0 {
		for _, e := range loadErrs {
			fmt.Fprintln(stderr, e)
		}
		return prog, nil, len(loadErrs), false
	}
	res := checker.CheckWithTarget(prog, target)
	errCount := len(loadErrs)
	if errCount == 0 {
		errCount = len(res.Diagnostics)
	}
	if errCount > 0 {
		fmt.Fprintf(stderr, "警告: 项目存在 %d 处解析/校验错误，已降级基于已解析封面继续查询\n", errCount)
	}
	return prog, res, errCount, true
}

func linterTimeoutFromEnv() time.Duration {
	if raw := strings.TrimSpace(os.Getenv("DADO_LINTER_TIMEOUT_MS")); raw != "" {
		if ms, err := strconv.Atoi(raw); err == nil && ms > 0 {
			return time.Duration(ms) * time.Millisecond
		}
	}
	return 2 * time.Second
}

func cmdCheck(dir, target string, frozen, noFix bool, outFmt outputFormat, opts Options) int {
	var errWriter io.Writer = opts.Stderr
	if outFmt != fmtText {
		errWriter = nil
	}
	prog, res, errs, ok := loadAndCheck(dir, target, !frozen && !noFix, outFmt == fmtText, errWriter)
	unitCount := 0
	if prog != nil {
		unitCount = len(prog.Units)
	}

	var lintIssues []runtime.LintIssueResult
	if ok && prog != nil && res != nil && (!noFix || frozen) {
		// 1. 若存在外部依赖，维护或校验 dado.lock.dado（无外部 deps 绝不生成；--no-fix 只读模式下绝不写删锁文件）
		if _, lockErr := loader.SyncLockFile(prog, res.ResolvedMainSymbols, frozen); lockErr != nil {
			ok = false
			errs = append(errs, lockErr.Error())
			if errWriter != nil {
				fmt.Fprintln(errWriter, lockErr.Error())
			}
		}
	}

	if ok && prog != nil && res != nil && res.Manifest != nil && len(res.Manifest.LinterUnits) > 0 {
		// 2. 第 2 层可插拔纯 Dado 质检包：仅在第 1 层静态校验通过后执行，且只扫描主项目 PkgMain 单元
		rt := runtime.New(prog, res)
		rt.Target = target
		rt.Stdout = io.Discard
		timeout := linterTimeoutFromEnv()

		var mainUnits []*ast.Unit
		for _, u := range prog.Units {
			if u.PackageID == loader.PkgMain {
				mainUnits = append(mainUnits, u)
			}
		}
		sort.Slice(mainUnits, func(i, j int) bool { return mainUnits[i].FullName() < mainUnits[j].FullName() })

		for idx, lu := range res.Manifest.LinterUnits {
			lKey := lu.FullName()
			if idx < len(res.Manifest.Linters) {
				lKey = res.Manifest.Linters[idx]
			}
			cfg := res.Manifest.LinterConfig[lKey]
			if cfg == nil {
				cfg = res.Manifest.LinterConfig[lu.FullName()]
			}
			for _, mu := range mainUnits {
				relFile := mu.File
				if rel, err := filepath.Rel(prog.RootDir, mu.File); err == nil && rel != "" {
					relFile = filepath.ToSlash(rel)
				}
				isPure := true
				if pi := res.Purity[mu.ID()]; pi != nil {
					isPure = pi.IsPure()
				}
				issues, lErr := rt.RunLinter(lu, mu, relFile, isPure, cfg, timeout)
				if lErr != nil {
					ok = false
					errs = append(errs, lErr.Error())
					if errWriter != nil {
						fmt.Fprintln(errWriter, lErr.Error())
					}
					continue
				}
				for _, iss := range issues {
					lintIssues = append(lintIssues, iss)
					if iss.Severity == "Error" {
						ok = false
						errs = append(errs, iss.String())
						if errWriter != nil {
							fmt.Fprintln(errWriter, iss.String())
						}
					} else if outFmt == fmtText {
						fmt.Fprintln(opts.Stderr, iss.String())
					}
				}
			}
		}
	}

	switch outFmt {
	case fmtData:
		diagItems := make([]string, len(errs))
		for i, e := range errs {
			diagItems[i] = ddonQuote(e)
		}
		lintItems := make([]string, len(lintIssues))
		for i, li := range lintIssues {
			lintItems[i] = fmt.Sprintf("rec { linter: %s, severity: %s, code: %s, file: %s, line: %d, msg: %s }",
				ddonQuote(li.Linter), ddonQuote(li.Severity), ddonQuote(li.Code), ddonQuote(li.File), li.Line, ddonQuote(li.Msg))
		}
		fmt.Fprintf(opts.Stdout, "rec { ok: %t, unit_count: %d, target: %s, diagnostics: %s, lint_issues: %s }\n",
			ok, unitCount, ddonQuote(target), ddonList(diagItems), ddonList(lintItems))
	case fmtJSON:
		if errs == nil {
			errs = []string{}
		}
		if lintIssues == nil {
			lintIssues = []runtime.LintIssueResult{}
		}
		payload := map[string]any{
			"ok":          ok,
			"unit_count":  unitCount,
			"target":      target,
			"diagnostics": errs,
			"lint_issues": lintIssues,
		}
		b, _ := json.MarshalIndent(payload, "", "  ")
		fmt.Fprintln(opts.Stdout, string(b))
	default:
		if ok {
			fmt.Fprintf(opts.Stdout, "OK: 已通过全部校验（共 %d 个单元）\n", unitCount)
		}
	}
	if !ok {
		return 1
	}
	return 0
}

type findItem struct {
	Kind        string   `json:"kind"`
	Name        string   `json:"name"`
	DisplayName string   `json:"display_name"`
	Package     string   `json:"package"`
	Aliases     []string `json:"aliases,omitempty"`
	Conflict    bool     `json:"conflict,omitempty"`
	Doc         string   `json:"doc"`
	Sig         string   `json:"sig"`
	Purity      string   `json:"purity"`
	IsPure      bool     `json:"is_pure"`
	Callers     int      `json:"callers"`
	File        string   `json:"file"`
	Defaults    []string `json:"defaults,omitempty"`
	HostGo      string   `json:"host_go,omitempty"`
}

// redactExternalInternalPurity 在 dado find 面向主项目展示与检索索引中脱敏外部依赖的 src/internal/ 桥接名，
// 保持纯度结论（不纯）与公开桥接可见，同时绝不泄露或索引外部 dep::internal.* 内部函数名。
func redactExternalInternalPurity(pi *checker.PurityInfo) string {
	if pi == nil {
		return ""
	}
	if len(pi.Bridges) == 0 {
		return pi.Label()
	}
	seen := make(map[string]bool, len(pi.Bridges))
	out := make([]string, 0, len(pi.Bridges))
	for _, b := range pi.Bridges {
		label := b
		if idx := strings.Index(b, "::"); idx > 0 && strings.HasPrefix(b[idx+2:], "internal.") {
			label = b[:idx] + "::<internal>"
		}
		if !seen[label] {
			seen[label] = true
			out = append(out, label)
		}
	}
	sort.Strings(out)
	return "涉及: " + strings.Join(out, ", ")
}

func isExternalInternalCaller(prog *loader.Program, callerID ast.UnitID) bool {
	if callerID.PackageID == "" || callerID.PackageID == loader.PkgMain || callerID.PackageID == loader.PkgStdlib {
		return false
	}
	if u := prog.ByID[callerID]; u != nil {
		return u.Area == "internal"
	}
	return strings.HasPrefix(callerID.FullName, "internal.")
}

func cmdFind(dir, target string, fo findOptions, opts Options) int {
	prog, res, errCount, ok := loadForQuery(dir, target, opts.Stderr)
	if !ok {
		return 1
	}

	inFilter := normalizeTypeSigForFilter(fo.inFilter)
	outFilter := normalizeTypeSigForFilter(fo.outFilter)
	depConflicts := prog.MainDepConflicts()
	pkgSchemas := make(map[string]*irbuild.PkgBridgeSchema)

	var matched []findItem
	for _, u := range prog.Units {
		// 规范 4.2 & 底层规范 2.3：隐藏外部依赖内部的 test 与 src/internal/ 私有单元
		if (u.Kind == ast.UnitTest || u.Area == "internal") && u.PackageID != loader.PkgMain {
			continue
		}
		kindLabel := string(u.Kind)
		if u.Sealed {
			kindLabel = "sealed type"
		}
		if fo.kindFilter != "" {
			if fo.kindFilter == "type" {
				if u.Kind != ast.UnitType {
					continue
				}
			} else if strings.ToLower(kindLabel) != fo.kindFilter {
				continue
			}
		} else if !fo.includeTests && u.Kind == ast.UnitTest {
			continue
		}
		if inFilter != "" && !unitMatchesInType(u, res, inFilter) {
			continue
		}
		if outFilter != "" && !unitMatchesOutType(u, res, outFilter) {
			continue
		}

		uid := u.ID()
		sigStr := formatUnitSignature(u, res)
		purityLabel := ""
		isPure := true
		if u.Kind == ast.UnitPack || u.Kind == ast.UnitApp || u.Kind == ast.UnitBridge || u.Kind == ast.UnitData {
			if pi := res.Purity[uid]; pi != nil {
				purityLabel = redactExternalInternalPurity(pi)
				isPure = pi.IsPure()
			}
		}

		depName := loader.DepNameOf(u.PackageID)
		aliases := prog.MainAliasesForUnit(uid)
		isConflict := false
		if mainPkg := prog.Packages[loader.PkgMain]; mainPkg != nil && u.PackageID != loader.PkgMain && u.PackageID != loader.PkgStdlib {
			if cands, has := depConflicts[u.FullName()]; has {
				for _, c := range cands {
					if mainPkg.Deps[c] == u.PackageID {
						isConflict = true
						break
					}
				}
			}
		}

		extraHay := ""
		if depName != "" {
			extraHay += " dep:" + depName + " " + depName + "::" + u.FullName()
		}
		if len(aliases) > 0 {
			extraHay += " " + strings.Join(aliases, " ")
		}
		if isConflict {
			extraHay += " 冲突"
		}

		haystack := strings.ToLower(kindLabel + " " + u.FullName() + " " + u.Doc + " " + sigStr + " " + purityLabel + extraHay)
		allMatch := true
		for _, kw := range fo.keywords {
			if !strings.Contains(haystack, kw) {
				allMatch = false
				break
			}
		}
		if !allMatch {
			continue
		}

		displayFile := u.File
		if u.PackageID == loader.PkgMain {
			if rel, err := filepath.Rel(prog.RootDir, u.File); err == nil && rel != "" {
				displayFile = filepath.ToSlash(rel)
			}
		} else if depName != "" {
			if pkg := prog.Packages[u.PackageID]; pkg != nil && pkg.RootDir != "" {
				if rel, err := filepath.Rel(pkg.RootDir, u.File); err == nil && rel != "" {
					displayFile = depName + "/" + filepath.ToSlash(rel)
				}
			}
		}
		nameDisp := u.FullName()
		if len(u.TypeParams) > 0 {
			nameDisp += "[" + strings.Join(u.TypeParams, ", ") + "]"
		}
		bizCallers := 0
		for _, r := range res.Callers[uid] {
			if r.CallerKind != ast.UnitTest && !isExternalInternalCaller(prog, r.CallerID) {
				bizCallers++
			}
		}
		hostGoInfo := ""
		if fo.hostTarget == "go" && u.Kind == ast.UnitBridge && u.PackageID != loader.PkgStdlib {
			sc, cached := pkgSchemas[u.PackageID]
			if !cached {
				sc = irbuild.BuildPkgBridgeSchemaBestEffort(prog, res, u.PackageID)
				pkgSchemas[u.PackageID] = sc
			}
			if sc != nil {
				hostGoInfo = irbuild.RenderBridgeFindInfo(sc, uid)
			}
		}
		var typeDefaults []string
		if u.Kind == ast.UnitType {
			if defs := res.TypeDefaults[uid.String()]; len(defs) > 0 {
				typeDefaults = make([]string, 0, len(defs))
				for cID := range defs {
					label := cID.FullName
					if dep := loader.DepNameOf(cID.PackageID); dep != "" {
						label = dep + "::" + label
					}
					typeDefaults = append(typeDefaults, label)
				}
				sort.Strings(typeDefaults)
			}
		}
		matched = append(matched, findItem{
			Kind:        kindLabel,
			Name:        u.FullName(),
			DisplayName: nameDisp,
			Package:     u.PackageID,
			Aliases:     aliases,
			Conflict:    isConflict,
			Doc:         u.Doc,
			Sig:         sigStr,
			Purity:      purityLabel,
			IsPure:      isPure,
			Callers:     bizCallers,
			File:        displayFile,
			Defaults:    typeDefaults,
			HostGo:      hostGoInfo,
		})
	}

	// 规范 6.2：按被调用热度（调用次数）降序排列，热度相同时按全名与包 ID 升序
	sort.Slice(matched, func(i, j int) bool {
		if matched[i].Callers != matched[j].Callers {
			return matched[i].Callers > matched[j].Callers
		}
		if matched[i].Name != matched[j].Name {
			return matched[i].Name < matched[j].Name
		}
		return matched[i].Package < matched[j].Package
	})

	total := len(matched)
	paged := matched
	totalPages := 1
	if fo.limit > 0 {
		totalPages = (total + fo.limit - 1) / fo.limit
		if totalPages == 0 {
			totalPages = 1
		}
		start := (fo.page - 1) * fo.limit
		if start >= total {
			paged = nil
		} else {
			end := start + fo.limit
			if end > total {
				end = total
			}
			paged = matched[start:end]
		}
	}

	switch fo.outFmt {
	case fmtData:
		items := make([]string, len(paged))
		for i, it := range paged {
			aliasStrs := make([]string, len(it.Aliases))
			for j, a := range it.Aliases {
				aliasStrs[j] = ddonQuote(a)
			}
			extraParts := ""
			if len(it.Defaults) > 0 {
				defStrs := make([]string, len(it.Defaults))
				for j, d := range it.Defaults {
					defStrs[j] = ddonQuote(d)
				}
				extraParts += fmt.Sprintf(", defaults: %s", ddonList(defStrs))
			}
			if it.HostGo != "" {
				extraParts += fmt.Sprintf(", host_go: %s", ddonQuote(it.HostGo))
			}
			items[i] = fmt.Sprintf("rec { kind: %s, name: %s, package: %s, aliases: %s, conflict: %t, doc: %s, sig: %s, purity: %s, is_pure: %t, callers: %d, file: %s%s }",
				ddonQuote(it.Kind), ddonQuote(it.DisplayName), ddonQuote(it.Package), ddonList(aliasStrs), it.Conflict,
				ddonQuote(it.Doc), ddonQuote(it.Sig), ddonQuote(it.Purity), it.IsPure, it.Callers, ddonQuote(it.File), extraParts)
		}
		fmt.Fprintf(opts.Stdout, "rec { total: %d, page: %d, limit: %d, degraded: %t, items: %s }\n",
			total, fo.page, fo.limit, errCount > 0, ddonList(items))
	case fmtJSON:
		if paged == nil {
			paged = []findItem{}
		}
		payload := map[string]any{
			"total":    total,
			"page":     fo.page,
			"limit":    fo.limit,
			"degraded": errCount > 0,
			"items":    paged,
		}
		b, _ := json.MarshalIndent(payload, "", "  ")
		fmt.Fprintln(opts.Stdout, string(b))
	default:
		if total == 0 {
			fmt.Fprintln(opts.Stdout, "共命中 0 个封面卡片")
			return 0
		}
		if fo.limit > 0 {
			fmt.Fprintf(opts.Stdout, "共命中 %d 个（第 %d/%d 页，每页 %d 个）\n", total, fo.page, totalPages, fo.limit)
		} else {
			fmt.Fprintf(opts.Stdout, "共命中 %d 个\n", total)
		}
		for _, it := range paged {
			tagStr := ""
			if depName := loader.DepNameOf(it.Package); depName != "" {
				tagStr += " [dep:" + depName + "]"
			}
			if len(it.Aliases) > 0 {
				tagStr += " [alias: " + strings.Join(it.Aliases, ", ") + "]"
			}
			if it.Conflict {
				tagStr += " [冲突]"
			}
			if it.Purity != "" {
				tagStr += " [" + it.Purity + "]"
			}
			if len(it.Defaults) > 0 {
				tagStr += " [defaults: " + strings.Join(it.Defaults, ", ") + "]"
			}
			tagStr += fmt.Sprintf(" [被调 %d 次]", it.Callers)
			fmt.Fprintf(opts.Stdout, "%-11s %-28s %q%s\n", it.Kind, it.DisplayName, it.Doc, tagStr)
			if it.Sig != "" {
				fmt.Fprintf(opts.Stdout, "            %s  (%s)\n", it.Sig, it.File)
			} else {
				fmt.Fprintf(opts.Stdout, "            (%s)\n", it.File)
			}
			if it.HostGo != "" {
				fmt.Fprint(opts.Stdout, it.HostGo)
			}
		}
	}
	return 0
}

// normalizeTypeSigForFilter 归一化类型签名中的空白（使 "int ! eval.Err" 与 "int!eval.Err"、"map[str, int]" 与 "map[str,int]" 等价）
func normalizeTypeSigForFilter(s string) string {
	s = strings.ToLower(strings.TrimSpace(s))
	if s == "" {
		return ""
	}
	var b strings.Builder
	b.Grow(len(s))
	for _, r := range s {
		if r == ' ' || r == '\t' || r == '\n' || r == '\r' {
			continue
		}
		b.WriteRune(r)
	}
	return b.String()
}

func unitMatchesInType(u *ast.Unit, res *checker.Result, filter string) bool {
	sig := res.UnitSigs[u.ID()]
	if sig == nil {
		return false
	}
	for _, p := range sig.Params {
		if p.Type != nil && strings.Contains(normalizeTypeSigForFilter(p.Type.String()), filter) {
			return true
		}
	}
	return false
}

func unitMatchesOutType(u *ast.Unit, res *checker.Result, filter string) bool {
	uid := u.ID()
	if sig := res.UnitSigs[uid]; sig != nil && sig.Return != nil {
		return strings.Contains(normalizeTypeSigForFilter(sig.Return.String()), filter)
	}
	if u.Kind == ast.UnitData {
		if dt, ok := res.DataTypes[uid]; ok && dt != nil {
			return strings.Contains(normalizeTypeSigForFilter(dt.String()), filter)
		}
	}
	return false
}

func formatUnitSignature(u *ast.Unit, res *checker.Result) string {
	uid := u.ID()
	switch u.Kind {
	case ast.UnitPack, ast.UnitBridge, ast.UnitApp:
		sig := res.UnitSigs[uid]
		if sig == nil {
			return ""
		}
		var ps []string
		for _, p := range sig.Params {
			s := ""
			if p.Mut {
				s += "mut "
			}
			s += p.Name + ": " + p.Type.String()
			if p.IsAuto {
				s += " = auto"
			} else if p.HasDefault {
				s += " = ..."
			}
			ps = append(ps, s)
		}
		return fmt.Sprintf("in (%s) -> out %s", strings.Join(ps, ", "), sig.Return.String())
	case ast.UnitData:
		if dt, ok := res.DataTypes[uid]; ok {
			return "type " + dt.String()
		}
	case ast.UnitType:
		switch u.TypeDef.(type) {
		case *ast.EnumTypeDef:
			if en, ok := res.Types[uid].(*checker.EnumType); ok {
				vs := make([]string, len(en.Variants))
				for i, v := range en.Variants {
					switch v.Kind {
					case ast.VariantUnit:
						vs[i] = v.Name
					case ast.VariantTuple:
						vs[i] = fmt.Sprintf("%s(%s)", v.Name, v.TupleType.String())
					case ast.VariantRecord:
						fs := make([]string, len(v.Fields))
						for j, f := range v.Fields {
							fs[j] = f.Name + ": " + f.Type.String()
						}
						vs[i] = fmt.Sprintf("%s { %s }", v.Name, strings.Join(fs, ", "))
					}
				}
				return "enum { " + strings.Join(vs, ", ") + " }"
			}
		case *ast.RecordTypeDef:
			if rec, ok := res.Types[uid].(*checker.RecordType); ok {
				if rec.Sealed {
					return "sealed { ... }"
				}
				var fs []string
				for _, f := range rec.Fields {
					fs = append(fs, f.Name+": "+f.Type.String())
				}
				return "{ " + strings.Join(fs, ", ") + " }"
			}
		case *ast.AliasTypeDef:
			if t, ok := res.Types[uid]; ok {
				return t.String()
			}
		}
	}
	return ""
}

type callerItem struct {
	Kind string `json:"kind"`
	Name string `json:"name"`
	File string `json:"file"`
	Line int    `json:"line"`
	Role string `json:"role,omitempty"`
}

func cmdCallers(dir, hostTarget, target string, outFmt outputFormat, opts Options) int {
	depName, unitFullName, member, segments, errMsg := loader.ParseCallersTarget(target)
	if errMsg != "" {
		fmt.Fprintln(opts.Stderr, errMsg)
		return 1
	}

	prog, res, errCount, ok := loadForQuery(dir, hostTarget, opts.Stderr)
	if !ok {
		return 1
	}

	var targetU *ast.Unit
	if depName != "" {
		if mainPkg := prog.Packages[loader.PkgMain]; mainPkg != nil {
			if depPkgID, exists := mainPkg.Deps[depName]; exists {
				targetU = prog.ByID[ast.UnitID{PackageID: depPkgID, FullName: unitFullName}]
			}
		}
		if targetU == nil {
			targetU = prog.ByID[ast.UnitID{PackageID: "dep:" + depName, FullName: unitFullName}]
		}
		if targetU != nil && targetU.Area == "internal" && targetU.PackageID != loader.PkgMain {
			fmt.Fprintf(opts.Stderr, "[INTERNAL_UNIT_FORBIDDEN] 禁止查询外部依赖 %q 的私有内部单元 %s（src/internal/ 仅限所属包内部可见）\n", depName, unitFullName)
			return 1
		}
	} else {
		out := prog.ResolveInPkg(loader.PkgMain, unitFullName)
		if out.Kind == loader.ResolveInternalForbidden {
			fmt.Fprintf(opts.Stderr, "[INTERNAL_UNIT_FORBIDDEN] 禁止查询外部依赖的私有内部单元 %s（src/internal/ 仅限所属包内部可见）\n", unitFullName)
			return 1
		}
		if out.Kind == loader.ResolveAmbiguous {
			fmt.Fprintf(opts.Stderr, "单元 %q 在多个直接依赖中存在冲突（%s），请使用 <dep>::%s 指定目标\n", unitFullName, strings.Join(out.Candidates, ", "), target)
			return 1
		}
		targetU = out.Unit
	}
	if targetU == nil {
		fmt.Fprintf(opts.Stderr, "未找到单元 %q\n", unitFullName)
		return 1
	}

	// 3 段式成员查询：<area.Type.field> 或 <area.Enum.Variant>（次中层规范 4.2）
	if segments == 3 {
		if targetU.Kind != ast.UnitType {
			fmt.Fprintf(opts.Stderr, "%q 不是 type 类型单元，无法查询成员 %q\n", unitFullName, member)
			return 1
		}
		ty, hasTy := res.Types[targetU.ID()]
		if !hasTy || ty == nil {
			fmt.Fprintf(opts.Stderr, "类型 %q 尚未完成解析，无法查询成员 %q\n", unitFullName, member)
			return 1
		}
		var memberKey checker.MemberKey
		switch t := ty.(type) {
		case *checker.RecordType:
			if _, exists := t.FieldByName(member); !exists {
				fmt.Fprintf(opts.Stderr, "记录类型 %s 不存在字段 %q\n", t.FullName, member)
				return 1
			}
			memberKey = checker.MemberKey{TypeID: t.UnitID(), Member: member}
		case *checker.EnumType:
			if _, exists := t.VariantByName(member); !exists {
				fmt.Fprintf(opts.Stderr, "枚举类型 %s 不存在变体 %q\n", t.FullName, member)
				return 1
			}
			memberKey = checker.MemberKey{TypeID: t.UnitID(), Member: member}
		default:
			fmt.Fprintf(opts.Stderr, "类型 %q 不是记录或枚举类型，不支持成员查询\n", unitFullName)
			return 1
		}

		mrefs := res.MemberRefs[memberKey]
		items := make([]callerItem, 0, len(mrefs))
		for _, r := range mrefs {
			if r.CallerName == "" || isExternalInternalCaller(prog, r.CallerID) {
				continue
			}
			displayFile := r.File
			if rel, err := filepath.Rel(prog.RootDir, r.File); err == nil && rel != "" && !strings.HasPrefix(rel, "..") {
				displayFile = filepath.ToSlash(rel)
			}
			items = append(items, callerItem{
				Kind: string(r.CallerKind),
				Name: r.CallerName,
				File: displayFile,
				Line: r.Line,
				Role: string(r.Role),
			})
		}

		switch outFmt {
		case fmtData:
			entries := make([]string, len(items))
			for i, it := range items {
				entries[i] = fmt.Sprintf("rec { kind: %s, name: %s, file: %s, line: %d, role: %s }",
					ddonQuote(it.Kind), ddonQuote(it.Name), ddonQuote(it.File), it.Line, ddonQuote(it.Role))
			}
			fmt.Fprintf(opts.Stdout, "rec { target: %s, kind: \"member\", total: %d, degraded: %t, callers: %s }\n",
				ddonQuote(target), len(items), errCount > 0, ddonList(entries))
		case fmtJSON:
			payload := map[string]any{
				"target":   target,
				"kind":     "member",
				"total":    len(items),
				"degraded": errCount > 0,
				"callers":  items,
			}
			b, _ := json.MarshalIndent(payload, "", "  ")
			fmt.Fprintln(opts.Stdout, string(b))
		default:
			if len(items) == 0 {
				fmt.Fprintf(opts.Stdout, "%s 当前无引用方\n", target)
				return 0
			}
			fmt.Fprintf(opts.Stdout, "%s 的引用方（共 %d 处）:\n", target, len(items))
			for _, it := range items {
				fmt.Fprintf(opts.Stdout, "  %-6s %-26s %s:%d  [%s]\n", it.Kind, it.Name, it.File, it.Line, it.Role)
			}
		}
		return 0
	}

	// 2 段式单元查询：<area.name>
	refs := res.Callers[targetU.ID()]
	items := make([]callerItem, 0, len(refs))
	for _, r := range refs {
		if r.CallerName == "" || isExternalInternalCaller(prog, r.CallerID) {
			continue
		}
		displayFile := r.File
		if rel, err := filepath.Rel(prog.RootDir, r.File); err == nil && rel != "" && !strings.HasPrefix(rel, "..") {
			displayFile = filepath.ToSlash(rel)
		}
		items = append(items, callerItem{
			Kind: string(r.CallerKind),
			Name: r.CallerName,
			File: displayFile,
			Line: r.Line,
		})
	}

	switch outFmt {
	case fmtData:
		entries := make([]string, len(items))
		for i, it := range items {
			entries[i] = fmt.Sprintf("rec { kind: %s, name: %s, file: %s, line: %d }",
				ddonQuote(it.Kind), ddonQuote(it.Name), ddonQuote(it.File), it.Line)
		}
		fmt.Fprintf(opts.Stdout, "rec { target: %s, total: %d, degraded: %t, callers: %s }\n",
			ddonQuote(target), len(items), errCount > 0, ddonList(entries))
	case fmtJSON:
		payload := map[string]any{
			"target":   target,
			"total":    len(items),
			"degraded": errCount > 0,
			"callers":  items,
		}
		b, _ := json.MarshalIndent(payload, "", "  ")
		fmt.Fprintln(opts.Stdout, string(b))
	default:
		if len(items) == 0 {
			fmt.Fprintf(opts.Stdout, "%s 当前无调用方\n", target)
			return 0
		}
		fmt.Fprintf(opts.Stdout, "%s 的调用/引用方（共 %d 处）:\n", target, len(items))
		for _, it := range items {
			fmt.Fprintf(opts.Stdout, "  %-6s %-26s %s:%d\n", it.Kind, it.Name, it.File, it.Line)
		}
	}
	return 0
}

type testItem struct {
	Name   string `json:"name"`
	Doc    string `json:"doc"`
	Passed bool   `json:"passed"`
	Error  string `json:"error"`
}

func cmdTest(dir, hostTarget, filter string, noFix bool, perfEnabled bool, perfFmt string, outFmt outputFormat, opts Options) int {
	var errWriter io.Writer = opts.Stderr
	if outFmt != fmtText {
		errWriter = nil
	}
	prog, res, errs, ok := loadAndCheck(dir, hostTarget, !noFix, outFmt == fmtText, errWriter)
	if !ok {
		if outFmt == fmtData {
			diagItems := make([]string, len(errs))
			for i, e := range errs {
				diagItems[i] = ddonQuote(e)
			}
			fmt.Fprintf(opts.Stdout, "rec { ok: false, passed: 0, failed: 0, total: 0, diagnostics: %s, results: list {} }\n", ddonList(diagItems))
		} else if outFmt == fmtJSON {
			b, _ := json.MarshalIndent(map[string]any{"ok": false, "passed": 0, "failed": 0, "total": 0, "diagnostics": errs, "results": []testItem{}}, "", "  ")
			fmt.Fprintln(opts.Stdout, string(b))
		}
		return 1
	}
	// 次中层规范 §3.3：检测到项目或外部依赖包含自定义 host/go/ 桥接时，自动切至缓存原生测试引导运行
	if hasCustomHostGoBridges(prog, hostTarget) {
		return runNativeTests(prog, res, filter, perfEnabled, perfFmt, outFmt, opts)
	}
	rt := runtime.New(prog, res)
	if perfEnabled {
		rt.EnablePerf(perfFmt)
	}
	rt.Target = hostTarget
	if opts.Stdin != nil {
		rt.Stdin = opts.Stdin
	}
	rt.Args = nil // 规范 2.2：dado test 中 sys.args() 恒返回 list {}
	if outFmt == fmtText {
		rt.Stdout = opts.Stdout
		rt.Stderr = opts.Stderr
	} else {
		rt.Stdout = io.Discard
		rt.Stderr = io.Discard
	}

	// 仅运行主项目的 test（支持按全名或前缀过滤单跑）
	var tests []*ast.Unit
	for _, u := range prog.Units {
		if u.Kind == ast.UnitTest && u.PackageID == loader.PkgMain {
			if filter == "" || u.FullName() == filter || strings.HasPrefix(u.FullName(), filter) {
				tests = append(tests, u)
			}
		}
	}
	sort.Slice(tests, func(i, j int) bool { return tests[i].FullName() < tests[j].FullName() })
	if filter != "" && len(tests) == 0 {
		msg := fmt.Sprintf("未匹配到名称或前缀为 %q 的测试包", filter)
		if outFmt == fmtData {
			fmt.Fprintf(opts.Stdout, "rec { ok: false, passed: 0, failed: 0, total: 0, diagnostics: list { %s }, results: list {} }\n", ddonQuote(msg))
		} else if outFmt == fmtJSON {
			b, _ := json.MarshalIndent(map[string]any{"ok": false, "passed": 0, "failed": 0, "total": 0, "diagnostics": []string{msg}, "results": []testItem{}}, "", "  ")
			fmt.Fprintln(opts.Stdout, string(b))
		} else {
			fmt.Fprintln(opts.Stderr, msg)
		}
		return 1
	}

	passed, failed := 0, 0
	results := make([]testItem, 0, len(tests))
	for _, t := range tests {
		err := rt.RunTest(t)
		if err != nil {
			failed++
			results = append(results, testItem{Name: t.FullName(), Doc: t.Doc, Passed: false, Error: err.Error()})
			if outFmt == fmtText {
				fmt.Fprintf(opts.Stderr, "FAIL %s: %v\n", t.FullName(), err)
			}
		} else {
			passed++
			results = append(results, testItem{Name: t.FullName(), Doc: t.Doc, Passed: true})
			if outFmt == fmtText {
				fmt.Fprintf(opts.Stdout, "PASS %s (%s)\n", t.FullName(), t.Doc)
			}
		}
	}

	if perfEnabled {
		rt.FlushPerf(opts.Stderr)
	}

	switch outFmt {
	case fmtData:
		entries := make([]string, len(results))
		for i, r := range results {
			entries[i] = fmt.Sprintf("rec { name: %s, doc: %s, passed: %t, error: %s }",
				ddonQuote(r.Name), ddonQuote(r.Doc), r.Passed, ddonQuote(r.Error))
		}
		fmt.Fprintf(opts.Stdout, "rec { ok: %t, passed: %d, failed: %d, total: %d, diagnostics: list {}, results: %s }\n",
			failed == 0, passed, failed, len(tests), ddonList(entries))
	case fmtJSON:
		payload := map[string]any{
			"ok":          failed == 0,
			"passed":      passed,
			"failed":      failed,
			"total":       len(tests),
			"diagnostics": []string{},
			"results":     results,
		}
		b, _ := json.MarshalIndent(payload, "", "  ")
		fmt.Fprintln(opts.Stdout, string(b))
	default:
		fmt.Fprintf(opts.Stdout, "\n测试汇总: %d 通过, %d 失败（共 %d 个）\n", passed, failed, len(tests))
	}
	if failed > 0 {
		return 1
	}
	return 0
}

func cmdRun(dir, hostTarget, appName string, noFix bool, perfEnabled bool, perfFmt string, cliArgs []string, opts Options) int {
	prog, res, _, ok := loadAndCheck(dir, hostTarget, !noFix, true, opts.Stderr)
	if !ok {
		return 1
	}
	u, exists := prog.ByID[ast.UnitID{PackageID: loader.PkgMain, FullName: appName}]
	if !exists || u.Kind != ast.UnitApp {
		fmt.Fprintf(opts.Stderr, "未找到 app 入口: %s\n", appName)
		return 1
	}
	// 次中层规范 §3.3：检测到项目或外部依赖包含自定义 host/go/ 桥接时，自动经内容哈希缓存编译并运行原生二进制
	if hasCustomHostGoBridges(prog, hostTarget) {
		return runNativeApp(prog, res, appName, perfEnabled, perfFmt, cliArgs, opts)
	}
	sig := res.UnitSigs[u.ID()]
	valArgs := make(map[string]runtime.Value)
	var passThroughArgs []string

	// 次中层规范 2.2：app 无形参时跳过具名 flag 解析将全部原始参数透传给 sys.args()；
	// app 有形参时按具名 --param val 解析至可选 -- 分隔符为止，-- 之后（或全部原始参数）暴露给 sys.args()
	if len(sig.Params) == 0 {
		passThroughArgs = append([]string(nil), cliArgs...)
	} else {
		rawMap, rest, hasSep, err := parseNamedCLIArgs(cliArgs)
		if err != nil {
			fmt.Fprintf(opts.Stderr, "参数解析失败: %v\n", err)
			return 1
		}
		if hasSep {
			passThroughArgs = append([]string(nil), rest...)
		} else {
			passThroughArgs = append([]string(nil), cliArgs...)
		}

		paramByName := make(map[string]checker.ParamType)
		for _, p := range sig.Params {
			paramByName[p.Name] = p
		}
		for k := range rawMap {
			if _, ok := paramByName[k]; !ok {
				fmt.Fprintf(opts.Stderr, "app %s 不存在参数 --%s\n", appName, k)
				return 1
			}
		}
		for _, p := range sig.Params {
			raw, provided := rawMap[p.Name]
			if !provided {
				if p.HasDefault {
					continue
				}
				fmt.Fprintf(opts.Stderr, "app %s 缺少必填参数 --%s (%s)\n", appName, p.Name, p.Type)
				return 1
			}
			v, err := convertCLIValue(raw, p.Type)
			if err != nil {
				fmt.Fprintf(opts.Stderr, "参数 --%s 值 %q 无法解析为 %s: %v\n", p.Name, raw, p.Type, err)
				return 1
			}
			valArgs[p.Name] = v
		}
	}

	rt := runtime.New(prog, res)
	rt.Target = hostTarget
	if opts.Stdin != nil {
		rt.Stdin = opts.Stdin
	}
	rt.Stdout = opts.Stdout
	rt.Stderr = opts.Stderr
	rt.Args = passThroughArgs
	if perfEnabled {
		rt.EnablePerf(perfFmt)
		defer rt.FlushPerf(opts.Stderr)
	}

	// 底层规范 §1.2：解释器入口安装局部可清理的两级停机信号处理器（defer signal.Stop 防污染 Go 单测）
	runCtx, cancelRun := context.WithCancel(context.Background())
	rt.Ctx = runCtx
	sigCh := make(chan os.Signal, 4)
	signal.Notify(sigCh, os.Interrupt, syscall.SIGTERM)
	sigDone := make(chan struct{})
	var sigWg sync.WaitGroup
	sigWg.Add(1)
	go func() {
		defer sigWg.Done()
		for {
			select {
			case <-sigDone:
				return
			case <-sigCh:
				if rt.HandleShutdownSignal(cancelRun) {
					signal.Stop(sigCh)
					if perfEnabled {
						rt.FlushPerf(opts.Stderr)
					}
					os.Exit(130)
				}
			}
		}
	}()
	defer func() {
		signal.Stop(sigCh)
		close(sigDone)
		sigWg.Wait()
		cancelRun()
	}()

	val, err := rt.RunApp(appName, valArgs)
	if err != nil {
		fmt.Fprintf(opts.Stderr, "运行时错误: %v\n", err)
		return 1
	}
	if _, isUnit := val.(*runtime.UnitVal); !isUnit {
		fmt.Fprintln(opts.Stdout, val.String())
	}
	if rv, isRes := val.(*runtime.ResVal); isRes && !rv.IsOk {
		if traceText := runtime.FormatErrTrace(rv.Trace); traceText != "" {
			fmt.Fprintln(opts.Stderr, traceText)
		}
		return 1
	}
	return 0
}

func ddonQuote(s string) string {
	var b strings.Builder
	b.Grow(len(s) + 2)
	b.WriteByte('"')
	for _, r := range s {
		switch r {
		case '"':
			b.WriteString(`\"`)
		case '\\':
			b.WriteString(`\\`)
		case '\b':
			b.WriteString(`\b`)
		case '\f':
			b.WriteString(`\f`)
		case '\n':
			b.WriteString(`\n`)
		case '\r':
			b.WriteString(`\r`)
		case '\t':
			b.WriteString(`\t`)
		default:
			if r >= 0 && r < 0x20 {
				fmt.Fprintf(&b, `\u%04x`, r)
			} else {
				b.WriteRune(r)
			}
		}
	}
	b.WriteByte('"')
	return b.String()
}

func ddonList(items []string) string {
	if len(items) == 0 {
		return "list {}"
	}
	return "list { " + strings.Join(items, ", ") + " }"
}

func parseNamedCLIArgs(args []string) (map[string]string, []string, bool, error) {
	m := make(map[string]string)
	for i := 0; i < len(args); i++ {
		tok := args[i]
		if tok == "--" {
			return m, args[i+1:], true, nil
		}
		if !strings.HasPrefix(tok, "--") {
			return nil, nil, false, fmt.Errorf("app 参数必须采用具名形式 --参数名 值，得到 %q", tok)
		}
		trimmed := strings.TrimPrefix(tok, "--")
		if eqIdx := strings.IndexByte(trimmed, '='); eqIdx >= 0 {
			m[trimmed[:eqIdx]] = trimmed[eqIdx+1:]
			continue
		}
		if i+1 >= len(args) {
			return nil, nil, false, fmt.Errorf("参数 --%s 缺少值", trimmed)
		}
		m[trimmed] = args[i+1]
		i++
	}
	return m, nil, false, nil
}

func convertCLIValue(raw string, ty checker.Type) (runtime.Value, error) {
	switch t := ty.(type) {
	case *checker.PrimType:
		switch t.Kind {
		case checker.PrimInt:
			n, err := strconv.ParseInt(raw, 10, 64)
			if err != nil {
				return nil, err
			}
			return &runtime.IntVal{V: n}, nil
		case checker.PrimFloat:
			f, err := strconv.ParseFloat(raw, 64)
			if err != nil {
				return nil, err
			}
			return &runtime.FloatVal{V: f}, nil
		case checker.PrimBool:
			b, err := strconv.ParseBool(raw)
			if err != nil {
				return nil, err
			}
			return &runtime.BoolVal{V: b}, nil
		case checker.PrimStr:
			return &runtime.StrVal{V: raw}, nil
		}
	case *checker.EnumType:
		variant := raw
		prefix := t.FullName + "."
		if strings.HasPrefix(raw, prefix) {
			variant = strings.TrimPrefix(raw, prefix)
		}
		vSpec, ok := t.VariantByName(variant)
		if !ok {
			var names []string
			for _, v := range t.Variants {
				names = append(names, v.Name)
			}
			return nil, fmt.Errorf("枚举 %s 仅允许变体: %s", t.FullName, strings.Join(names, ", "))
		}
		if vSpec.Kind != ast.VariantUnit {
			return nil, fmt.Errorf("CLI 暂不支持直接解析带数据枚举变体 %s.%s", t.FullName, variant)
		}
		return &runtime.EnumVal{PackageID: t.PackageID, TypeName: t.FullName, Variant: variant, Kind: ast.VariantUnit}, nil
	}
	return nil, fmt.Errorf("CLI 暂不支持直接解析类型 %s", ty)
}
