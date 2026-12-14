package cli

import (
	"dado/internal/format"
	"dado/internal/stdlib"
	"dado/internal/token"
	"fmt"
	"io/fs"
	"os"
	"path/filepath"
	"strings"
)

func isWindowsReservedDeviceName(s string) bool {
	switch s {
	case "con", "prn", "aux", "nul",
		"com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8", "com9",
		"lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9":
		return true
	}
	return false
}

// deriveSafeLibArea 根据项目名自动推导安全合法的 --lib 初始领域名（底层规范 3.3 第 5 项）：
// 转为小写 snake_case、剔除非 [a-z0-9_] 字符、避开 27 关键字、Windows 保留设备名、全部 stdlib 领域名及 "internal"，无效时回退 "pkg"。
func deriveSafeLibArea(projectName string) string {
	var b strings.Builder
	prevUnderscore := false
	for _, r := range strings.ToLower(strings.TrimSpace(projectName)) {
		if (r >= 'a' && r <= 'z') || (r >= '0' && r <= '9') {
			b.WriteRune(r)
			prevUnderscore = false
		} else if r == '_' || r == '-' || r == '.' || r == ' ' || r == '/' {
			if b.Len() > 0 && !prevUnderscore {
				b.WriteByte('_')
				prevUnderscore = true
			}
		}
	}
	area := strings.Trim(b.String(), "_")
	if area == "" {
		return "pkg"
	}
	if area[0] < 'a' || area[0] > 'z' {
		return "pkg"
	}
	if area == "internal" || isWindowsReservedDeviceName(area) || token.IsKeyword(token.LookupIdent(area)) {
		return "pkg"
	}
	if entries, err := fs.ReadDir(stdlib.FS, "src"); err == nil {
		for _, e := range entries {
			if e.IsDir() && e.Name() == area {
				return "pkg"
			}
		}
	}
	return area
}

func cmdInit(dir, projectName string, isLib bool, opts Options) int {
	name := strings.TrimSpace(projectName)
	if name == "" {
		printInitUsage(opts.Stderr)
		return 1
	}

	targetDir := dir
	if targetDir == "" {
		targetDir = "."
	}

	// 校验 targetDir 非普通文件
	if info, err := os.Stat(targetDir); err == nil && !info.IsDir() {
		fmt.Fprintf(opts.Stderr, "初始化中止：路径 %s 是普通文件而非目录\n", targetDir)
		return 1
	}

	// 拒绝包含控制字符的项目名（Dado 字符串字面量不接受控制字符与 \uXXXX 转义）
	for _, r := range name {
		if r < 0x20 || r == 0x7f {
			fmt.Fprintf(opts.Stderr, "初始化中止：项目名称不能包含控制字符 (%q)\n", name)
			return 1
		}
	}

	// 安全防误删：若目标目录已存在 dado.dado 或 src/，拒绝覆盖（允许已有 .git/、README.md、.gitignore 等）
	manifestPath := filepath.Join(targetDir, "dado.dado")
	if _, err := os.Stat(manifestPath); err == nil || !os.IsNotExist(err) {
		fmt.Fprintf(opts.Stderr, "初始化中止：目录 %s 已存在 dado.dado，拒绝覆盖\n", targetDir)
		return 1
	}
	srcDir := filepath.Join(targetDir, "src")
	if _, err := os.Stat(srcDir); err == nil || !os.IsNotExist(err) {
		fmt.Fprintf(opts.Stderr, "初始化中止：目录 %s 已存在 src/，拒绝覆盖\n", targetDir)
		return 1
	}

	quotedName := ddonQuote(name)
	rawManifest := fmt.Sprintf(`data dado.manifest "项目清单"
dado.Manifest {
  name: %s,
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`, quotedName)

	type genFile struct {
		rel       string
		path      string
		raw       string
		formatted string
	}

	var areaDir string
	var files []genFile
	if isLib {
		area := deriveSafeLibArea(name)
		areaDir = filepath.Join(srcDir, area)
		rawHello := fmt.Sprintf(`pack %s.hello "示例公开工具函数"
  in (name: str)
  out str
{
  f"hello, {name}"
}
`, area)
		rawTest := fmt.Sprintf(`test %s.hello_test "库冒烟测试" {
  assert.eq(actual: %s.hello("dado"), expect: "hello, dado")
}
`, area, area)
		files = []genFile{
			{rel: "dado.dado", path: manifestPath, raw: rawManifest},
			{rel: fmt.Sprintf("src/%s/hello.dado", area), path: filepath.Join(areaDir, "hello.dado"), raw: rawHello},
			{rel: fmt.Sprintf("src/%s/hello_test.dado", area), path: filepath.Join(areaDir, "hello_test.dado"), raw: rawTest},
		}
	} else {
		areaDir = filepath.Join(srcDir, "main")
		greeting := ddonQuote("hello from " + name)
		rawCLI := fmt.Sprintf(`app main.cli "命令行入口"
  in ()
  out str
{
  %s
}
`, greeting)
		rawTest := fmt.Sprintf(`test main.cli_test "命令行入口冒烟测试" {
  assert.eq(actual: main.cli(), expect: %s)
}
`, greeting)
		files = []genFile{
			{rel: "dado.dado", path: manifestPath, raw: rawManifest},
			{rel: "src/main/cli.dado", path: filepath.Join(areaDir, "cli.dado"), raw: rawCLI},
			{rel: "src/main/cli_test.dado", path: filepath.Join(areaDir, "cli_test.dado"), raw: rawTest},
		}
	}

	// 先在内存中完成全部 3 个文件的语法校验与格式化，确认无误后再触碰磁盘
	for i := range files {
		formatted, errs := format.Source(files[i].path, files[i].raw)
		if len(errs) > 0 {
			fmt.Fprintf(opts.Stderr, "生成文件 %s 失败: %v\n", files[i].path, errs)
			return 1
		}
		files[i].formatted = formatted
	}

	// 记录本次新创建的目录（仅在写入失败时按逆序清理空目录，绝不删除用户原有目录或文件）
	var createdDirs []string
	var collectMissingDirs func(p string)
	collectMissingDirs = func(p string) {
		clean := filepath.Clean(p)
		if _, err := os.Stat(clean); err == nil {
			return
		}
		parent := filepath.Dir(clean)
		if parent != clean {
			collectMissingDirs(parent)
		}
		createdDirs = append(createdDirs, clean)
	}
	collectMissingDirs(areaDir)

	var writtenFiles []string
	rollback := func() {
		for i := len(writtenFiles) - 1; i >= 0; i-- {
			_ = os.Remove(writtenFiles[i])
		}
		for i := len(createdDirs) - 1; i >= 0; i-- {
			_ = os.Remove(createdDirs[i])
		}
	}

	if err := os.MkdirAll(areaDir, 0755); err != nil {
		rollback()
		fmt.Fprintf(opts.Stderr, "创建目录失败: %v\n", err)
		return 1
	}

	for _, f := range files {
		if err := os.WriteFile(f.path, []byte(f.formatted), 0644); err != nil {
			rollback()
			fmt.Fprintf(opts.Stderr, "写入文件 %s 失败: %v\n", f.path, err)
			return 1
		}
		writtenFiles = append(writtenFiles, f.path)
	}

	if isLib {
		fmt.Fprintf(opts.Stdout, "已初始化 Dado 库项目 %q (%s)\n", name, targetDir)
	} else {
		fmt.Fprintf(opts.Stdout, "已初始化 Dado 项目 %q (%s)\n", name, targetDir)
	}
	for _, f := range files {
		fmt.Fprintf(opts.Stdout, "  %s\n", f.rel)
	}
	return 0
}
