package cli

import (
	"crypto/sha256"
	"dado/internal/ast"
	"dado/internal/checker"
	"dado/internal/compiler_go"
	"dado/internal/dadort"
	"dado/internal/irbuild"
	"dado/internal/loader"
	"dado/internal/stdlib"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"io"
	"io/fs"
	"os"
	"os/exec"
	"os/signal"
	"path/filepath"
	stdruntime "runtime"
	"runtime/debug"
	"sort"
	"strings"
	"sync"
	"syscall"
	"time"
)

// hasCustomHostGoBridges 判断当前项目或其外部依赖是否包含真实 host/go/ 自定义桥接源码。
// 仅使用内置 stdlib（或无 host/go/ 目录的解释器内置 mock）时返回 false，继续走毫秒级解释器快路径。
func hasCustomHostGoBridges(prog *loader.Program, hostTarget string) bool {
	if hostTarget != "" && hostTarget != "go" {
		return false
	}
	pkgHasExtBridge := make(map[string]bool)
	for _, u := range prog.Units {
		if u.Kind == ast.UnitBridge && u.PackageID != loader.PkgStdlib {
			pkgHasExtBridge[u.PackageID] = true
		}
	}
	for pkgID := range pkgHasExtBridge {
		pkg := prog.Packages[pkgID]
		if pkg == nil || pkg.RootDir == "" {
			continue
		}
		if dirHasGoFiles(filepath.Join(pkg.RootDir, "host", "go")) {
			return true
		}
	}
	return false
}

func dirHasGoFiles(dir string) bool {
	entries, err := os.ReadDir(dir)
	if err != nil {
		return false
	}
	for _, e := range entries {
		if !e.IsDir() && strings.HasSuffix(e.Name(), ".go") && !strings.HasSuffix(e.Name(), "_test.go") {
			return true
		}
	}
	return false
}

// buildNativeBinary 统一驱动：校验 genDir -> Typed IR 内存直传 -> 纯 Dado 转译 -> host/go/ 拷贝与 go.mod MVS 合并 -> go build。
func buildNativeBinary(
	irProg *irbuild.Program,
	genDir, rawKeepGen, projectDir string,
	isExplicitGen bool,
	retainGenDir bool,
	absOutBin string,
	emitIRPath string,
) (emitMs int64, goBuildMs int64, err error) {
	return buildNativeBinaryTarget(irProg, genDir, rawKeepGen, projectDir, isExplicitGen, retainGenDir, absOutBin, emitIRPath, "", "")
}

func withGoTargetEnv(baseEnv []string, targetOS, targetArch string) []string {
	if targetOS == "" && targetArch == "" {
		return nil
	}
	goos := targetOS
	if goos == "" {
		goos = stdruntime.GOOS
	}
	goarch := targetArch
	if goarch == "" {
		goarch = stdruntime.GOARCH
	}
	out := make([]string, 0, len(baseEnv)+2)
	for _, kv := range baseEnv {
		if strings.HasPrefix(kv, "GOOS=") || strings.HasPrefix(kv, "GOARCH=") {
			continue
		}
		out = append(out, kv)
	}
	out = append(out, "GOOS="+goos, "GOARCH="+goarch)
	return out
}

func buildNativeBinaryTarget(
	irProg *irbuild.Program,
	genDir, rawKeepGen, projectDir string,
	isExplicitGen bool,
	retainGenDir bool,
	absOutBin string,
	emitIRPath string,
	targetOS, targetArch string,
) (emitMs int64, goBuildMs int64, err error) {
	// 优先校验 --keep-gen 目录安全性（早于 --emit-ir 与任何写盘操作）
	if err := validateGenDir(genDir, rawKeepGen, projectDir, isExplicitGen); err != nil {
		return 0, 0, fmt.Errorf("准备构建目录失败: %w", err)
	}

	irVal := irbuild.ToRuntimeValue(irProg)

	if emitIRPath != "" {
		if mkErr := os.MkdirAll(filepath.Dir(emitIRPath), 0755); mkErr != nil {
			return 0, 0, fmt.Errorf("创建 IR 输出目录失败: %w", mkErr)
		}
		var raw []byte
		if strings.HasSuffix(strings.ToLower(emitIRPath), ".json") {
			raw, err = json.MarshalIndent(irProg, "", "  ")
			if err != nil {
				return 0, 0, fmt.Errorf("序列化 IR 文件失败: %w", err)
			}
		} else {
			raw = []byte(irVal.String() + "\n")
		}
		if wErr := os.WriteFile(emitIRPath, raw, 0644); wErr != nil {
			return 0, 0, fmt.Errorf("写入 IR 文件失败: %w", wErr)
		}
	}

	tEmitStart := time.Now()
	genFiles, err := compiler_go.EmitGoFiles(irVal)
	if err != nil {
		return 0, 0, fmt.Errorf("Go 转译失败: %w", err)
	}
	emitMs = time.Since(tEmitStart).Milliseconds()

	if err := prepareGenDir(genDir, rawKeepGen, projectDir, isExplicitGen); err != nil {
		return emitMs, 0, fmt.Errorf("准备构建目录失败: %w", err)
	}
	rtDir := filepath.Join(genDir, "dado_rt")
	if err := os.MkdirAll(rtDir, 0755); err != nil {
		return emitMs, 0, fmt.Errorf("创建 dado_rt 目录失败: %w", err)
	}
	if err := writeEmbeddedRT(rtDir); err != nil {
		return emitMs, 0, fmt.Errorf("释放 dado_rt 运行库失败: %w", err)
	}

	goModText, goSumText, err := stageHostGoBridges(genDir, projectDir, irProg.BridgeImports)
	if err != nil {
		return emitMs, 0, err
	}
	if err := os.WriteFile(filepath.Join(genDir, "go.mod"), []byte(goModText), 0644); err != nil {
		return emitMs, 0, fmt.Errorf("写入 go.mod 失败: %w", err)
	}
	managedEntries := []string{"dado_rt", "go.mod"}
	if len(irProg.BridgeImports) > 0 {
		managedEntries = append(managedEntries, "bridges")
	}
	if goSumText != "" {
		if err := os.WriteFile(filepath.Join(genDir, "go.sum"), []byte(goSumText), 0644); err != nil {
			return emitMs, 0, fmt.Errorf("写入 go.sum 失败: %w", err)
		}
		managedEntries = append(managedEntries, "go.sum")
	}
	genNames := make([]string, 0, len(genFiles))
	for name := range genFiles {
		genNames = append(genNames, name)
	}
	sort.Strings(genNames)
	for _, name := range genNames {
		if err := os.WriteFile(filepath.Join(genDir, name), []byte(genFiles[name]), 0644); err != nil {
			return emitMs, 0, fmt.Errorf("写入生成文件 %s 失败: %w", name, err)
		}
		managedEntries = append(managedEntries, name)
	}
	if err := writeGenMarker(genDir, managedEntries); err != nil {
		return emitMs, 0, fmt.Errorf("写入生成目录标记失败: %w", err)
	}

	if err := os.MkdirAll(filepath.Dir(absOutBin), 0755); err != nil {
		return emitMs, 0, fmt.Errorf("创建输出目录失败: %w", err)
	}

	tGoStart := time.Now()
	cmd := exec.Command("go", "build", "-ldflags=-s -w", "-o", absOutBin, ".")
	cmd.Dir = genDir
	if env := withGoTargetEnv(os.Environ(), targetOS, targetArch); env != nil {
		cmd.Env = env
	}
	outBytes, err := cmd.CombinedOutput()
	goBuildMs = time.Since(tGoStart).Milliseconds()
	if err != nil {
		if retainGenDir {
			return emitMs, goBuildMs, fmt.Errorf("go build 编译失败（生成目录保留于 %s）:\n%s\n%w", genDir, string(outBytes), err)
		}
		return emitMs, goBuildMs, fmt.Errorf("go build 编译失败:\n%s\n%w", string(outBytes), err)
	}
	return emitMs, goBuildMs, nil
}

// ---------- 内嵌工具链与可执行文件指纹（单次预计算） ----------

var (
	toolchainFPOnce sync.Once
	toolchainFPVal  string
	toolchainFPErr  error
)

func getToolchainFingerprint() (string, error) {
	toolchainFPOnce.Do(func() {
		h := sha256.New()
		hashEmbedFS := func(label string, efs fs.FS) error {
			var paths []string
			if err := fs.WalkDir(efs, ".", func(p string, d fs.DirEntry, err error) error {
				if err != nil {
					return err
				}
				if !d.IsDir() {
					paths = append(paths, p)
				}
				return nil
			}); err != nil {
				return err
			}
			sort.Strings(paths)
			for _, p := range paths {
				raw, err := fs.ReadFile(efs, p)
				if err != nil {
					return err
				}
				fmt.Fprintf(h, "E|%s|%s|%d\n", label, p, len(raw))
				_, _ = h.Write(raw)
				_, _ = h.Write([]byte("\n"))
			}
			return nil
		}
		if err := hashEmbedFS("dadort", dadort.FS); err != nil {
			toolchainFPErr = err
			return
		}
		if err := hashEmbedFS("compiler_go", compiler_go.FS); err != nil {
			toolchainFPErr = err
			return
		}
		if err := hashEmbedFS("stdlib", stdlib.FS); err != nil {
			toolchainFPErr = err
			return
		}
		if exePath, err := os.Executable(); err == nil && exePath != "" {
			if raw, rErr := os.ReadFile(exePath); rErr == nil {
				sum := sha256.Sum256(raw)
				fmt.Fprintf(h, "EXE|%x\n", sum)
			}
		}
		if bi, ok := debug.ReadBuildInfo(); ok && bi != nil {
			fmt.Fprintf(h, "BI|%s|%s\n", bi.GoVersion, bi.Main.Sum)
			for _, s := range bi.Settings {
				fmt.Fprintf(h, "BS|%s=%s\n", s.Key, s.Value)
			}
		}
		toolchainFPVal = hex.EncodeToString(h.Sum(nil))
	})
	return toolchainFPVal, toolchainFPErr
}

// computeNativeCacheKey 计算涵盖内嵌工具链、探针开关、环境变量、全部 .dado 源码、清单、锁文件、host/go/ 及主项目本地 replace 目录的内容指纹（128 位）。
func computeNativeCacheKey(prog *loader.Program, mode string, perfEnabled bool) (string, error) {
	tfp, err := getToolchainFingerprint()
	if err != nil {
		return "", fmt.Errorf("计算工具链指纹失败: %w", err)
	}
	h := sha256.New()
	fmt.Fprintf(h, "v=3\nmode=%s\nperf=%t\ntoolchain=%s\ngo=%s\nos=%s/%s\ngoflags=%s\ncgo=%s\n",
		mode, perfEnabled, tfp, stdruntime.Version(), stdruntime.GOOS, stdruntime.GOARCH,
		os.Getenv("GOFLAGS"), os.Getenv("CGO_ENABLED"))

	for _, pkgID := range prog.PackageOrder {
		if pkgID == loader.PkgStdlib {
			continue
		}
		pkg := prog.Packages[pkgID]
		if pkg == nil {
			continue
		}
		fmt.Fprintf(h, "pkg=%s\n", pkgID)
		if pkg.ManifestUnit != nil && pkg.ManifestUnit.File != "" {
			if err := hashFileInto(h, "manifest", pkg.ManifestUnit.File); err != nil {
				return "", err
			}
		}
		names := make([]string, 0, len(pkg.UnitsByName))
		for n := range pkg.UnitsByName {
			names = append(names, n)
		}
		sort.Strings(names)
		for _, n := range names {
			u := pkg.UnitsByName[n]
			if u != nil && u.File != "" {
				if err := hashFileInto(h, "unit:"+n, u.File); err != nil {
					return "", err
				}
			}
		}
		hostGoDir := filepath.Join(pkg.RootDir, "host", "go")
		if err := hashDirRecursiveIfExists(h, "hostgo", hostGoDir); err != nil {
			return "", err
		}
	}

	// 将主项目 host/go/go.mod 中本地 replace 指向的目录内容递归纳入缓存指纹
	if prog.RootDir != "" {
		mainHostGo := filepath.Join(prog.RootDir, "host", "go")
		mainGoMod := filepath.Join(mainHostGo, "go.mod")
		rawMod, rErr := os.ReadFile(mainGoMod)
		if rErr != nil {
			if !os.IsNotExist(rErr) {
				return "", fmt.Errorf("读取 %s 失败: %w", filepath.ToSlash(mainGoMod), rErr)
			}
		} else {
			pm, pErr := parseGoModText(string(rawMod))
			if pErr != nil {
				return "", fmt.Errorf("解析 %s 失败: %w", filepath.ToSlash(mainGoMod), pErr)
			}
			var repDirs []string
			seenDir := make(map[string]bool)
			for _, rep := range pm.Replaces {
				if rep.OldPath == "dado_gen" || !isLocalReplaceTarget(rep.NewPath, rep.NewVer) {
					continue
				}
				target := rep.NewPath
				if !filepath.IsAbs(target) {
					target = filepath.Join(mainHostGo, target)
				}
				if abs, aErr := filepath.Abs(target); aErr == nil {
					target = filepath.Clean(abs)
				}
				if !seenDir[target] {
					seenDir[target] = true
					repDirs = append(repDirs, target)
				}
			}
			sort.Strings(repDirs)
			for _, rd := range repDirs {
				if err := hashDirRecursiveIfExists(h, "localrep:"+filepath.ToSlash(rd), rd); err != nil {
					return "", err
				}
			}
		}
	}

	if prog.LockPath != "" {
		if _, statErr := os.Stat(prog.LockPath); statErr == nil {
			if err := hashFileInto(h, "lock", prog.LockPath); err != nil {
				return "", err
			}
		}
	}
	return hex.EncodeToString(h.Sum(nil))[:32], nil
}

func hashDirRecursiveIfExists(h io.Writer, prefix, dir string) error {
	fi, err := os.Stat(dir)
	if err != nil {
		if os.IsNotExist(err) {
			return nil
		}
		return fmt.Errorf("访问目录 %s 失败: %w", filepath.ToSlash(dir), err)
	}
	if !fi.IsDir() {
		return nil
	}
	var rels []string
	if err := filepath.WalkDir(dir, func(path string, d fs.DirEntry, wErr error) error {
		if wErr != nil {
			return wErr
		}
		if d.IsDir() {
			if d.Name() == ".git" {
				return filepath.SkipDir
			}
			return nil
		}
		rel, rErr := filepath.Rel(dir, path)
		if rErr != nil {
			return rErr
		}
		rels = append(rels, filepath.ToSlash(rel))
		return nil
	}); err != nil {
		return fmt.Errorf("遍历目录 %s 失败: %w", filepath.ToSlash(dir), err)
	}
	sort.Strings(rels)
	for _, rel := range rels {
		if err := hashFileInto(h, prefix+":"+rel, filepath.Join(dir, filepath.FromSlash(rel))); err != nil {
			return err
		}
	}
	return nil
}

func hashFileInto(h io.Writer, label, path string) error {
	raw, err := os.ReadFile(path)
	if err != nil {
		return fmt.Errorf("读取文件 %s 计算缓存哈希失败: %w", filepath.ToSlash(path), err)
	}
	fmt.Fprintf(h, "F|%s|%d\n", label, len(raw))
	_, _ = h.Write(raw)
	_, _ = h.Write([]byte("\n"))
	return nil
}

type cacheBinMeta struct {
	Key    string `json:"key"`
	Size   int64  `json:"size"`
	SHA256 string `json:"sha256"`
}

func verifyCachedBin(binPath, metaPath, wantKey string) bool {
	fi, err := os.Stat(binPath)
	if err != nil || fi.IsDir() {
		return false
	}
	rawMeta, err := os.ReadFile(metaPath)
	if err != nil {
		return false
	}
	var meta cacheBinMeta
	if err := json.Unmarshal(rawMeta, &meta); err != nil {
		return false
	}
	if meta.Key != wantKey || meta.Size != fi.Size() || meta.SHA256 == "" {
		return false
	}
	rawBin, err := os.ReadFile(binPath)
	if err != nil {
		return false
	}
	sum := sha256.Sum256(rawBin)
	return hex.EncodeToString(sum[:]) == meta.SHA256
}

func writeCacheMeta(binPath, metaPath, key string) error {
	rawBin, err := os.ReadFile(binPath)
	if err != nil {
		return err
	}
	sum := sha256.Sum256(rawBin)
	meta := cacheBinMeta{
		Key:    key,
		Size:   int64(len(rawBin)),
		SHA256: hex.EncodeToString(sum[:]),
	}
	rawMeta, err := json.Marshal(meta)
	if err != nil {
		return err
	}
	tmpMeta := metaPath + fmt.Sprintf(".tmp.%d.%d", os.Getpid(), time.Now().UnixNano())
	if err := os.WriteFile(tmpMeta, rawMeta, 0644); err != nil {
		return err
	}
	if err := os.Rename(tmpMeta, metaPath); err != nil {
		_ = os.Remove(tmpMeta)
		return err
	}
	return nil
}

func withPerfChildEnv(baseEnv []string, perfEnabled bool, perfFmt string) []string {
	out := make([]string, 0, len(baseEnv)+1)
	for _, kv := range baseEnv {
		if strings.HasPrefix(kv, "DADO_PERF=") {
			continue
		}
		out = append(out, kv)
	}
	if perfEnabled {
		if perfFmt == "" {
			perfFmt = "text"
		}
		out = append(out, "DADO_PERF="+perfFmt)
	}
	return out
}

func ensureCachedNativeBin(prog *loader.Program, res *checker.Result, mode, appName string, perfEnabled bool) (string, bool, error) {
	key, err := computeNativeCacheKey(prog, mode, perfEnabled)
	if err != nil {
		return "", false, err
	}
	slug := sanitizeBuildSlug(mode)
	if perfEnabled {
		slug += "_perf"
	}
	slug += "_" + key
	cacheDir := filepath.Join(prog.RootDir, ".dado", "cache", slug)
	binName := "bin"
	if stdruntime.GOOS == "windows" {
		binName += ".exe"
	}
	binPath, err := filepath.Abs(filepath.Join(cacheDir, binName))
	if err != nil {
		return "", false, err
	}
	metaPath := binPath + ".meta"
	if verifyCachedBin(binPath, metaPath, key) {
		return binPath, true, nil
	}

	var irProg *irbuild.Program
	if mode == "test" {
		irProg, err = irbuild.BuildTestsWithPerf(prog, res, perfEnabled)
	} else {
		irProg, err = irbuild.BuildWithPerf(prog, res, appName, perfEnabled)
	}
	if err != nil {
		return "", false, fmt.Errorf("IR 构建失败: %w", err)
	}

	// 每次冷启动构建使用短系统临时目录，既避免并发进程互相删除，又防止 Windows 长项目路径叠加超长导致 go build 失败
	genDir, err := os.MkdirTemp("", "dado-gen-*")
	if err != nil {
		return "", false, fmt.Errorf("创建临时构建目录失败: %w", err)
	}
	defer os.RemoveAll(genDir)

	tmpBin := binPath + fmt.Sprintf(".tmp.%d.%d", os.Getpid(), time.Now().UnixNano())
	if _, _, err := buildNativeBinary(irProg, genDir, "", prog.RootDir, false, false, tmpBin, ""); err != nil {
		_ = os.Remove(tmpBin)
		return "", false, err
	}
	if err := os.Rename(tmpBin, binPath); err != nil {
		// 并发命中时目标可能已被其他进程写好
		if verifyCachedBin(binPath, metaPath, key) {
			_ = os.Remove(tmpBin)
			return binPath, true, nil
		}
		_ = os.Remove(tmpBin)
		return "", false, err
	}
	_ = writeCacheMeta(binPath, metaPath, key)
	return binPath, false, nil
}

func runNativeApp(prog *loader.Program, res *checker.Result, appName string, perfEnabled bool, perfFmt string, cliArgs []string, opts Options) int {
	binPath, _, err := ensureCachedNativeBin(prog, res, "app:"+appName, appName, perfEnabled)
	if err != nil {
		fmt.Fprintf(opts.Stderr, "原生桥接编译失败: %v\n", err)
		return 1
	}
	cmd := exec.Command(binPath, cliArgs...)
	cmd.Dir = prog.RootDir
	cmd.Env = withPerfChildEnv(os.Environ(), perfEnabled, perfFmt)
	configureNativeChildProc(cmd)
	if opts.Stdin != nil {
		cmd.Stdin = opts.Stdin
	} else {
		cmd.Stdin = os.Stdin
	}
	cmd.Stdout = opts.Stdout
	cmd.Stderr = opts.Stderr
	// 底层规范 §1.2：安装局部可清理信号处理器，转发 SIGTERM 并在收到 os.Interrupt 时等待子进程完成两级停机
	sigCh := make(chan os.Signal, 4)
	signal.Notify(sigCh, os.Interrupt, syscall.SIGTERM)
	defer signal.Stop(sigCh)

	if err := cmd.Start(); err != nil {
		fmt.Fprintf(opts.Stderr, "执行原生程序失败: %v\n", err)
		return 1
	}
	proc := cmd.Process
	waitDone := make(chan struct{})
	var fwWg sync.WaitGroup
	fwWg.Add(1)
	go func() {
		defer fwWg.Done()
		for {
			select {
			case <-waitDone:
				return
			case sig := <-sigCh:
				if err := forwardNativeChildSignal(proc, sig); err != nil {
					fmt.Fprintf(opts.Stderr, "向原生子进程转发停机信号失败: %v\n", err)
				}
			}
		}
	}()
	runErr := cmd.Wait()
	close(waitDone)
	fwWg.Wait()
	if runErr != nil {
		if ee, ok := runErr.(*exec.ExitError); ok {
			return ee.ExitCode()
		}
		fmt.Fprintf(opts.Stderr, "执行原生程序失败: %v\n", runErr)
		return 1
	}
	return 0
}

func emitNativeTestFailure(outFmt outputFormat, opts Options, msg string) int {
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

func runNativeTests(prog *loader.Program, res *checker.Result, filter string, perfEnabled bool, perfFmt string, outFmt outputFormat, opts Options) int {
	var expectedNames []string
	expectedSet := make(map[string]bool)
	for _, u := range prog.Units {
		if u.Kind == ast.UnitTest && u.PackageID == loader.PkgMain {
			if filter == "" || u.FullName() == filter || strings.HasPrefix(u.FullName(), filter) {
				expectedNames = append(expectedNames, u.FullName())
				expectedSet[u.FullName()] = true
			}
		}
	}
	sort.Strings(expectedNames)
	if filter != "" && len(expectedNames) == 0 {
		return emitNativeTestFailure(outFmt, opts, fmt.Sprintf("未匹配到名称或前缀为 %q 的测试包", filter))
	}

	binPath, _, err := ensureCachedNativeBin(prog, res, "test", "", perfEnabled)
	if err != nil {
		return emitNativeTestFailure(outFmt, opts, fmt.Sprintf("原生测试引导编译失败: %v", err))
	}

	resFile, err := os.CreateTemp("", "dado-native-test-*.json")
	if err != nil {
		return emitNativeTestFailure(outFmt, opts, fmt.Sprintf("创建临时测试结果文件失败: %v", err))
	}
	resPath := resFile.Name()
	_ = resFile.Close()
	defer os.Remove(resPath)

	var perfPath string
	if perfEnabled {
		pf, pfErr := os.CreateTemp("", "dado-native-perf-*.out")
		if pfErr != nil {
			return emitNativeTestFailure(outFmt, opts, fmt.Sprintf("创建临时性能采样文件失败: %v", pfErr))
		}
		perfPath = pf.Name()
		_ = pf.Close()
		defer os.Remove(perfPath)
	}

	args := []string{"--result-file", resPath}
	if filter != "" {
		args = append(args, "--filter", filter)
	}
	if perfPath != "" {
		args = append(args, "--perf-out", perfPath)
	}
	cmd := exec.Command(binPath, args...)
	cmd.Dir = prog.RootDir
	cmd.Env = withPerfChildEnv(os.Environ(), perfEnabled, perfFmt)
	if opts.Stdin != nil {
		cmd.Stdin = opts.Stdin
	}
	if outFmt == fmtText {
		cmd.Stdout = opts.Stdout
		cmd.Stderr = opts.Stderr
	} else {
		cmd.Stdout = io.Discard
		cmd.Stderr = io.Discard
	}
	runErr := cmd.Run()
	if perfPath != "" && opts.Stderr != nil {
		if perfRaw, pErr := os.ReadFile(perfPath); pErr == nil && len(perfRaw) > 0 {
			_, _ = opts.Stderr.Write(perfRaw)
		}
	}

	raw, readErr := os.ReadFile(resPath)
	if readErr != nil || len(raw) == 0 {
		return emitNativeTestFailure(outFmt, opts, fmt.Sprintf("原生测试执行异常（未产出结果文件）: %v", runErr))
	}

	var results []testItem
	if err := json.Unmarshal(raw, &results); err != nil {
		return emitNativeTestFailure(outFmt, opts, fmt.Sprintf("解析原生测试结果失败: %v", err))
	}

	// 核对结果完整性：防测试进程崩溃/提前退出导致部分用例丢失
	seen := make(map[string]bool, len(results))
	for _, r := range results {
		seen[r.Name] = true
	}
	var missing []string
	for _, name := range expectedNames {
		if !seen[name] {
			missing = append(missing, name)
		}
	}
	if len(missing) > 0 || len(results) != len(expectedNames) {
		return emitNativeTestFailure(outFmt, opts, fmt.Sprintf("原生测试结果不完整（期望 %d 项，实际 %d 项，缺失 %v，子进程状态: %v）",
			len(expectedNames), len(results), missing, runErr))
	}

	passed, failed := 0, 0
	for _, r := range results {
		if r.Passed {
			passed++
			if outFmt == fmtText {
				fmt.Fprintf(opts.Stdout, "PASS %s (%s)\n", r.Name, r.Doc)
			}
		} else {
			failed++
			if outFmt == fmtText {
				fmt.Fprintf(opts.Stderr, "FAIL %s: %s\n", r.Name, r.Error)
			}
		}
	}

	// 校验子进程退出状态与汇总结果一致（0 失败但子进程异常退出视为失败）
	if failed == 0 && runErr != nil {
		return emitNativeTestFailure(outFmt, opts, fmt.Sprintf("原生测试子进程异常退出（所有结果虽标通过但退出码非 0）: %v", runErr))
	}

	switch outFmt {
	case fmtData:
		entries := make([]string, len(results))
		for i, r := range results {
			entries[i] = fmt.Sprintf("rec { name: %s, doc: %s, passed: %t, error: %s }",
				ddonQuote(r.Name), ddonQuote(r.Doc), r.Passed, ddonQuote(r.Error))
		}
		fmt.Fprintf(opts.Stdout, "rec { ok: %t, passed: %d, failed: %d, total: %d, diagnostics: list {}, results: %s }\n",
			failed == 0, passed, failed, len(results), ddonList(entries))
	case fmtJSON:
		payload := map[string]any{
			"ok":          failed == 0,
			"passed":      passed,
			"failed":      failed,
			"total":       len(results),
			"diagnostics": []string{},
			"results":     results,
		}
		b, _ := json.MarshalIndent(payload, "", "  ")
		fmt.Fprintln(opts.Stdout, string(b))
	default:
		fmt.Fprintf(opts.Stdout, "\n测试汇总: %d 通过, %d 失败（共 %d 个）\n", passed, failed, len(results))
	}
	if failed > 0 {
		return 1
	}
	return 0
}
