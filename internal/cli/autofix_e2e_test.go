package cli_test

import (
	"encoding/json"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"testing"
	"time"
)

func TestAutoFixCrossLayerEndToEnd(t *testing.T) {
	t.Run("dado_test_跨层联动静默通过且落盘规范", func(t *testing.T) {
		root := makeTempProject(t, map[string]string{
			"src/demo/flow_test.dado": `# 顶部井号注释
import "str"
use std::collections::HashMap;

test demo.flow_test "跨层清洗端到端" {
  // 块内注释
  const xs = list[int] {} # 列表初始化注释
  xs.push(1)
  xs.append(2)
  var sum = 0
  for x in xs {
    sum += x * 2
  }
  const s = "  Hello  ".trim().to_lower()
  const ok_eq = xs.len() === 2 && s !== "HELLO"
  assert.true(ok_eq)
  assert.eq(sum, 6)
  assert.eq(xs |> list.get(1), some(2))
  let add: fn(a: int, b: int) -> int = fn(a: int, b: int) -> int { a + b }
  assert.eq(add(3, 4), 7)
}
`,
		})

		code, out, errOut := runCLI("--dir", root, "test")
		if code != 0 {
			t.Fatalf("期望自动清洗后 dado test 一次通过，实际 code=%d\nstdout:\n%s\nstderr:\n%s", code, out, errOut)
		}
		// 洗完 0 报错必须彻底安静，stderr 无任何多余提示
		if strings.TrimSpace(errOut) != "" {
			t.Fatalf("清洗通过后 stderr 应完全安静，实际:\n%s", errOut)
		}
		if !strings.Contains(out, "PASS demo.flow_test") {
			t.Fatalf("期望 PASS 输出，实际:\n%s", out)
		}

		// 验证磁盘源码已规范化且全部注释 100% 保留
		raw, err := os.ReadFile(filepath.Join(root, "src/demo/flow_test.dado"))
		if err != nil {
			t.Fatal(err)
		}
		got := string(raw)
		for _, want := range []string{
			"// 顶部井号注释",
			"// 块内注释",
			"// 列表初始化注释",
			"let mut xs = list[int] {}",
			"list.push(mut items: xs, val: 1)",
			"list.push(mut items: xs, val: 2)",
			"let mut sum = 0",
			"list.len(xs) == 2",
			"assert.eq(actual: sum, expect: 6)",
			"list.get(at: 1)",
			"add(a: 3, b: 4)",
		} {
			if !strings.Contains(got, want) {
				t.Fatalf("落盘源码缺少预期片段 %q:\n%s", want, got)
			}
		}
		if strings.Contains(got, `import "str"`) || strings.Contains(got, `use std::`) {
			t.Fatalf("顶部 import/use 应已删除:\n%s", got)
		}

		// 落盘后必须通过 dado fmt --check
		fmtCode, fmtOut, fmtErr := runCLI("--dir", root, "fmt", "--check")
		if fmtCode != 0 {
			t.Fatalf("自动规范化后应通过 dado fmt --check，实际 out=%s err=%s", fmtOut, fmtErr)
		}

		// 幂等性与快路径零写盘验证：回拨 mtime 后再次运行 check，mtime 与内容绝不变化
		filePath := filepath.Join(root, "src/demo/flow_test.dado")
		oldTime := time.Now().Add(-10 * time.Second).Truncate(time.Second)
		if err := os.Chtimes(filePath, oldTime, oldTime); err != nil {
			t.Fatal(err)
		}
		stBefore, _ := os.Stat(filePath)
		code2, _, errOut2 := runCLI("--dir", root, "check")
		if code2 != 0 || strings.TrimSpace(errOut2) != "" {
			t.Fatalf("第二次 check 应直接走快路径通过，code=%d err=%s", code2, errOut2)
		}
		stAfter, _ := os.Stat(filePath)
		if !stAfter.ModTime().Equal(stBefore.ModTime()) {
			t.Fatalf("快路径不应改写磁盘文件，mtime 从 %v 变为 %v", stBefore.ModTime(), stAfter.ModTime())
		}
	})

	t.Run("dado_run_与_dado_build_静默清洗并正确透传参数", func(t *testing.T) {
		root := makeTempProject(t, map[string]string{
			"src/demo/cli.dado": `# app 方言测试
import "sys"

app demo.cli "示例入口"
  in ()
  out int!
{
  const args = sys.args()
  const p = fs.join(list { "tmp_dir", "note.txt" })
  fs.mkdir_all("tmp_dir")?
  fs.write_file(p, "  hello  ")?
  const content = fs.read_file(p)?.trim()
  fs.delete(p)?
  fs.unlink("tmp_dir")?
  if content === "hello" {
    sys.println(f"args={args.len()}")
    return ok(args.len())
  } elif content !== "" {
    return ok(99)
  } else {
    return ok(0)
  }
}
`,
		})

		// 1. dado run 自动清洗并透传 --no-fix 给目标 app（位于 run <app> 之后绝不被 CLI 吞掉）
		code, out, errOut := runCLI("--dir", root, "run", "demo.cli", "--no-fix", "hello")
		if code != 0 || strings.TrimSpace(errOut) != "" {
			t.Fatalf("dado run 应静默通过，code=%d\nout:\n%s\nerr:\n%s", code, out, errOut)
		}
		if !strings.Contains(out, "args=2") || !strings.Contains(out, "ok(2)") {
			t.Fatalf("期望透传 2 个参数并输出 ok(2)，实际:\n%s", out)
		}

		// 2. 新建带方言项目验证 dado build 也能自动清洗并编译出原生可执行文件
		buildRoot := makeTempProject(t, map[string]string{
			"src/demo/main.dado": `import "str"
app demo.main "原生编译自动清洗"
  in ()
  out int
{
  const xs = list[int] {}
  xs.push(10)
  xs.push(20)
  var total = 0
  for v in xs {
    total += v
  }
  return total
}
`,
		})
		outBin := filepath.Join(t.TempDir(), "demo_main_bin")
		if filepath.Ext(os.Args[0]) == ".exe" {
			outBin += ".exe"
		}
		bCode, bOut, bErr := runCLI("--dir", buildRoot, "build", "demo.main", "-o", outBin)
		if bCode != 0 || strings.TrimSpace(bErr) != "" {
			t.Fatalf("dado build 应静默清洗并编译成功，code=%d\nout:\n%s\nerr:\n%s", bCode, bOut, bErr)
		}
		runCode, runOut, runErrOut := runNativeBin(t, outBin, buildRoot)
		if runCode != 0 || strings.TrimSpace(runOut) != "30" {
			t.Fatalf("原生二进制运行结果应为 30，实际 code=%d out=%q err=%q", runCode, runOut, runErrOut)
		}
	})
}

func TestAutoFixPartialFailureNoticeLineAccuracyAndSchemas(t *testing.T) {
	t.Run("洗完仍有真错_文本模式单行提示且行号100%对齐最新磁盘", func(t *testing.T) {
		root := makeTempProject(t, map[string]string{
			"src/demo/bad.dado": `import "str"
import "list"
use std::fmt;

pack demo.bad "前部删import后部留真实类型错误"
  in (s: str)
  out int
{
  const n = s.len()
  return "not_an_int"
}
`,
		})

		code, _, errOut := runCLI("--dir", root, "check")
		if code == 0 {
			t.Fatalf("存在真实类型不匹配，应返回非 0")
		}
		lines := strings.Split(strings.TrimSpace(errOut), "\n")
		if len(lines) < 2 {
			t.Fatalf("期望首行极简提示 + 错误诊断，实际:\n%s", errOut)
		}
		if !strings.HasPrefix(lines[0], "已自动规范化 src/demo/bad.dado，以下行号对应最新文件内容") {
			t.Fatalf("首行提示不符合预期:\n%s", lines[0])
		}

		// 检查磁盘最新文件中 ret "not_an_int" 所在真实行号，断言诊断行号 100% 一致
		diskBytes, err := os.ReadFile(filepath.Join(root, "src/demo/bad.dado"))
		if err != nil {
			t.Fatal(err)
		}
		diskLines := strings.Split(string(diskBytes), "\n")
		wantLine := -1
		for idx, ln := range diskLines {
			if strings.Contains(ln, `ret "not_an_int"`) {
				wantLine = idx + 1
				break
			}
		}
		if wantLine <= 0 {
			t.Fatalf("磁盘文件中未找到 ret \"not_an_int\":\n%s", string(diskBytes))
		}
		wantRef := ":" + strconv.Itoa(wantLine) + ":"
		// 用标准 strconv 格式比对
		wantLineStr := filepath.FromSlash("src/demo/bad.dado")
		if !strings.Contains(errOut, wantLineStr) || !strings.Contains(errOut, "[TYPE_MISMATCH]") {
			t.Fatalf("期望包含 TYPE_MISMATCH 与文件路径，实际:\n%s", errOut)
		}
		// 精确验证 :wantLine: 出现在 TYPE_MISMATCH 行
		matchedLine := false
		for _, dl := range lines[1:] {
			if strings.Contains(dl, "[TYPE_MISMATCH]") && strings.Contains(dl, wantRef) {
				matchedLine = true
				break
			}
		}
		if !matchedLine {
			t.Fatalf("诊断行号未精确对应磁盘第 %d 行（wantRef=%s），诊断:\n%s\n磁盘内容:\n%s", wantLine, wantRef, errOut, string(diskBytes))
		}
	})

	t.Run("data与json模式结构100%不变且无多余提示", func(t *testing.T) {
		mk := func() string {
			return makeTempProject(t, map[string]string{
				"src/demo/bad.dado": `import "str"
pack demo.bad "真错"
  in (s: str)
  out int
{
  const n = s.len()
  return "wrong"
}
`,
			})
		}

		// check --json
		r1 := mk()
		code, out, errOut := runCLI("--dir", r1, "check", "--json")
		if code == 0 {
			t.Fatalf("期望失败")
		}
		if strings.TrimSpace(errOut) != "" {
			t.Fatalf("--json 模式下 stderr 不应输出修复提示，实际:\n%s", errOut)
		}
		var payload map[string]any
		if err := json.Unmarshal([]byte(out), &payload); err != nil {
			t.Fatalf("check --json 输出应为合法 JSON: %v\n%s", err, out)
		}
		if len(payload) != 5 {
			t.Fatalf("check --json 字段数应严格保持 5 个不变，实际: %v", payload)
		}
		for _, k := range []string{"ok", "unit_count", "target", "diagnostics", "lint_issues"} {
			if _, ok := payload[k]; !ok {
				t.Fatalf("check --json 缺少字段 %q", k)
			}
		}

		// check --data
		r2 := mk()
		code, out, errOut = runCLI("--dir", r2, "check", "--data")
		if code == 0 || strings.TrimSpace(errOut) != "" {
			t.Fatalf("check --data 应返回非 0 且 stderr 为空，code=%d err=%s", code, errOut)
		}
		if !strings.HasPrefix(strings.TrimSpace(out), "rec { ok: false, unit_count:") {
			t.Fatalf("check --data 结构被破坏:\n%s", out)
		}

		// test --data
		r3 := mk()
		code, out, errOut = runCLI("--dir", r3, "test", "--data")
		if code == 0 || strings.TrimSpace(errOut) != "" {
			t.Fatalf("test --data 应返回非 0 且 stderr 为空，code=%d err=%s", code, errOut)
		}
		if !strings.HasPrefix(strings.TrimSpace(out), "rec { ok: false, passed: 0, failed: 0, total: 0, diagnostics:") {
			t.Fatalf("test --data 结构被破坏:\n%s", out)
		}
	})
}

func TestAutoFixReadOnlyGuardsAndExternalDepsIsolation(t *testing.T) {
	dirtySrc := `import "str"
pack demo.dirty "含方言"
  in (s: str)
  out int
{
  const xs = list[int] {}
  xs.push(s.len())
  return xs.len()
}
`
	dirtyTest := `test demo.dirty_test "测试" {
  assert.eq(demo.dirty("hi"), 1)
}
`
	dirtyApp := `app demo.dirty_app "入口"
  in ()
  out int
{
  demo.dirty("hi")
}
`

	assertUnchanged := func(t *testing.T, root, rel, orig string) {
		t.Helper()
		got, err := os.ReadFile(filepath.Join(root, filepath.FromSlash(rel)))
		if err != nil {
			t.Fatal(err)
		}
		if string(got) != orig {
			t.Fatalf("只读模式下文件 %s 被意外改写!\n期望:\n%s\n实际:\n%s", rel, orig, string(got))
		}
	}

	t.Run("check_frozen与全局no_fix均严格只读", func(t *testing.T) {
		root := makeTempProject(t, map[string]string{
			"src/demo/dirty.dado":      dirtySrc,
			"src/demo/dirty_test.dado": dirtyTest,
			"src/demo/dirty_app.dado":  dirtyApp,
		})

		if code, _, _ := runCLI("--dir", root, "check", "--frozen"); code == 0 {
			t.Fatalf("check --frozen 应对未规范化方言报错")
		}
		assertUnchanged(t, root, "src/demo/dirty.dado", dirtySrc)

		if code, _, _ := runCLI("--no-fix", "--dir", root, "check"); code == 0 {
			t.Fatalf("--no-fix check 应对未规范化方言报错")
		}
		assertUnchanged(t, root, "src/demo/dirty.dado", dirtySrc)

		if code, _, _ := runCLI("--dir", root, "--no-fix", "test"); code == 0 {
			t.Fatalf("--no-fix test 应对未规范化方言报错")
		}
		assertUnchanged(t, root, "src/demo/dirty.dado", dirtySrc)

		if code, _, _ := runCLI("--dir", root, "--no-fix", "run", "demo.dirty_app"); code == 0 {
			t.Fatalf("--no-fix run 应对未规范化方言报错")
		}
		assertUnchanged(t, root, "src/demo/dirty.dado", dirtySrc)

		if code, _, _ := runCLI("--dir", root, "--no-fix", "build", "demo.dirty_app"); code == 0 {
			t.Fatalf("--no-fix build 应对未规范化方言报错")
		}
		assertUnchanged(t, root, "src/demo/dirty.dado", dirtySrc)
	})

	t.Run("find_callers_fmt_check永远只读不触发清洗", func(t *testing.T) {
		root := makeTempProject(t, map[string]string{
			"src/demo/dirty.dado": dirtySrc,
		})
		_, _, _ = runCLI("--dir", root, "find", "dirty")
		assertUnchanged(t, root, "src/demo/dirty.dado", dirtySrc)

		_, _, _ = runCLI("--dir", root, "callers", "demo.dirty")
		assertUnchanged(t, root, "src/demo/dirty.dado", dirtySrc)

		_, _, _ = runCLI("--dir", root, "fmt", "--check")
		assertUnchanged(t, root, "src/demo/dirty.dado", dirtySrc)
	})

	t.Run("外部deps依赖库文件绝不被自动修改", func(t *testing.T) {
		depDir := makeTempProject(t, map[string]string{
			"src/ext/bad.dado": `pack ext.bad "外部依赖含方言"
  in (s: str)
  out int
{
  s.len()
}
`,
		})
		depOrig, _ := os.ReadFile(filepath.Join(depDir, "src/ext/bad.dado"))

		mainDir := makeTempProject(t, map[string]string{
			"dado.dado": `data dado.manifest "主项目"
dado.Manifest {
  name: "app",
  version: "0.1.0",
  deps: map[str, str] { "extlib": "path:` + filepath.ToSlash(depDir) + `" },
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
			"src/main/use.dado": `pack main.use "调用外部库"
  in (s: str)
  out int
{
  ext.bad(s)
}
`,
		})

		code, _, _ := runCLI("--dir", mainDir, "check")
		if code == 0 {
			t.Fatalf("外部依赖含未修复错误，check 应失败且绝不修改外部依赖")
		}
		depAfter, _ := os.ReadFile(filepath.Join(depDir, "src/ext/bad.dado"))
		if string(depAfter) != string(depOrig) {
			t.Fatalf("外部依赖文件绝不应被修改!\n期望:\n%s\n实际:\n%s", string(depOrig), string(depAfter))
		}
	})
}
