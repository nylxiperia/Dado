package cli

import (
	"dado/internal/format"
	"fmt"
	"os"
	"path/filepath"
	"strings"
)

func cmdInit(dir, projectName string, opts Options) int {
	name := strings.TrimSpace(projectName)
	if name == "" {
		fmt.Fprintln(opts.Stderr, "项目名称不能为空；用法: dado [--dir <项目目录>] init <项目名>")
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

	mainAreaDir := filepath.Join(srcDir, "main")

	quotedName := ddonQuote(name)
	greeting := ddonQuote("hello from " + name)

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

	files := []struct {
		path      string
		raw       string
		formatted string
	}{
		{path: manifestPath, raw: rawManifest},
		{path: filepath.Join(mainAreaDir, "cli.dado"), raw: rawCLI},
		{path: filepath.Join(mainAreaDir, "cli_test.dado"), raw: rawTest},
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

	if err := os.MkdirAll(mainAreaDir, 0755); err != nil {
		fmt.Fprintf(opts.Stderr, "创建目录失败: %v\n", err)
		return 1
	}

	for _, f := range files {
		if err := os.WriteFile(f.path, []byte(f.formatted), 0644); err != nil {
			fmt.Fprintf(opts.Stderr, "写入文件 %s 失败: %v\n", f.path, err)
			return 1
		}
	}

	fmt.Fprintf(opts.Stdout, "已初始化 Dado 项目 %q (%s)\n", name, targetDir)
	fmt.Fprintln(opts.Stdout, "  dado.dado")
	fmt.Fprintln(opts.Stdout, "  src/main/cli.dado")
	fmt.Fprintln(opts.Stdout, "  src/main/cli_test.dado")
	return 0
}
