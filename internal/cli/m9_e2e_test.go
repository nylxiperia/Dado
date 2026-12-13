package cli_test

import (
	"dado/internal/format"
	"dado/internal/lexer"
	"encoding/json"
	"io/fs"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func extractCommentTexts(file, src string) []string {
	l := lexer.NewWithOptions(file, src, true)
	l.Tokenize()
	cs := l.Comments()
	out := make([]string, len(cs))
	for i, c := range cs {
		out[i] = c.Text
	}
	return out
}

func copyDirRecursive(t *testing.T, src, dst string) {
	t.Helper()
	err := filepath.WalkDir(src, func(p string, d fs.DirEntry, err error) error {
		if err != nil {
			return err
		}
		rel, err := filepath.Rel(src, p)
		if err != nil {
			return err
		}
		target := filepath.Join(dst, rel)
		if d.IsDir() {
			return os.MkdirAll(target, 0755)
		}
		data, err := os.ReadFile(p)
		if err != nil {
			return err
		}
		return os.WriteFile(target, data, 0644)
	})
	if err != nil {
		t.Fatalf("复制目录 %s -> %s 失败: %v", src, dst, err)
	}
}

func TestM9FmtCallersInit(t *testing.T) {
	// 1. dado fmt 核心不变量：保注释、保 1.0、保 f"{{...}}"、保同名简写、保优先级与控制流括号、压缩空行、幂等、--check 与忽略 deps/lock
	t.Run("Fmt_Fidelity_Idempotence_And_Check", func(t *testing.T) {
		dir := t.TempDir()
		rawOrder := `// 文件头注释：订单状态定义


type  shop.Status  "状态枚举"
enum {
  Pending, // 等待支付
  // 失败变体注释
  Failed(str), // 失败原因
  Paid { amount: int, tx_id: str }, // 已支付
  // 块尾悬挂注释
}

// 文件尾注释
`
		rawPack := `// 主逻辑包注释
pack shop.demo "格式化保真测试"
  in (amount: int, flag: bool = true)
  out str
{
  // 浮点 1.0 与科学计数法保真
  let f1 = 1.0 // 行尾浮点注释
  let f2 = 1e5
  let min_i = -9223372036854775808



  // 多个连续空行应被压缩为至多 1 行
  let r = rec { amount:, f1:, f2:, min_i: }
  let calc = (amount + 1) * 2
  let sub = amount - (1 - 2)
  let c0: int?? = none
  let c1: int? = none
  let c2: int? = some(3)
  let coal = (c0 ?? c1) ?? 9
  let coal_r = c1 ?? c2 ?? 9

  // 控制流头部花括号构造必须保留圆括号
  let hit = if (list { 1, 2 }) == (list { 1, 2 }) {
    true
  } else {
    false
  }

  // 插值字符串 {{ / }} 转义与内部 match / rec 保真
  let msg = f"val={{ {r.amount} }} hit={hit} tag={match calc { 2 => "two", _ => "other" }} coal={coal + coal_r}"
  let same = shop.helper(amount:)
  // 块尾注释
  f"{msg}:{same}"
}
`
		rawHelper := `pack shop.helper "辅助包"
  in (amount: int)
  out int
{
  amount
}
`
		// 故意放进 deps/ 与 dado.lock.dado，验证 dado fmt 默认不碰它们
		untouchedDep := "pack   depa.keep   \"不该被 fmt 改写\"\n  in ()\n  out int\n{\n  1\n}\n"
		untouchedLock := "data   dado.lock   \"锁文件\"\nrec { version: 1 }\n"

		writeFilesAt(t, dir, map[string]string{
			"dado.dado": `data dado.manifest "清单"
dado.Manifest { name: "fmt-test", version: "0.1.0", deps: map[str, str] {}, aliases: map[str, str] {}, bridges: map[str, map[str, str]] {}, linters: list[str] {}, linter_config: map[str, map[str, str]] {} }`,
			"src/shop/status.dado": rawOrder,
			"src/shop/demo.dado":   rawPack,
			"src/shop/helper.dado": rawHelper,
			"deps/a/src/depa/keep.dado": untouchedDep,
			"dado.lock.dado":            untouchedLock,
		})

		// 1a. 格式化前 --check 应返回非 0 并列出有差异文件，且不含 deps / dado.lock.dado
		code, out, errOut := runCLI("--dir", dir, "fmt", "--check")
		if code == 0 {
			t.Fatalf("未格式化前 dado fmt --check 应返回非 0，实际 code=0 out=%s", out)
		}
		if errOut != "" {
			t.Fatalf("dado fmt --check 不应产生 stderr 报错: %s", errOut)
		}
		if !strings.Contains(out, "src/shop/status.dado") || !strings.Contains(out, "src/shop/demo.dado") || !strings.Contains(out, "dado.dado") {
			t.Fatalf("dado fmt --check 输出缺少预期文件:\n%s", out)
		}
		if strings.Contains(out, "deps/") || strings.Contains(out, "dado.lock.dado") {
			t.Fatalf("dado fmt --check 不应包含 deps 或 dado.lock.dado:\n%s", out)
		}

		// 1b. 执行原地格式化
		code, out, errOut = runCLI("--dir", dir, "fmt")
		if code != 0 {
			t.Fatalf("dado fmt 失败: code=%d out=%s err=%s", code, out, errOut)
		}

		// 1c. 再次 --check 必须 0 差异（验证幂等），并验证 --data / --json 输出
		code, out, errOut = runCLI("--dir", dir, "fmt", "--check")
		if code != 0 || strings.TrimSpace(out) != "" {
			t.Fatalf("格式化后 dado fmt --check 应返回 0 且无差异: code=%d out=%q err=%s", code, out, errOut)
		}
		code, out, errOut = runCLI("--dir", dir, "fmt", "--check", "--data")
		if code != 0 || !strings.Contains(out, "ok: true") || !strings.Contains(out, "changed: list {}") {
			t.Fatalf("dado fmt --check --data 异常: code=%d out=%q err=%s", code, out, errOut)
		}

		// 1d. 验证 deps 与 dado.lock.dado 原封未动
		gotDep, _ := os.ReadFile(filepath.Join(dir, "deps/a/src/depa/keep.dado"))
		if string(gotDep) != untouchedDep {
			t.Fatalf("dado fmt 不应改动 deps/ 文件")
		}
		gotLock, _ := os.ReadFile(filepath.Join(dir, "dado.lock.dado"))
		if string(gotLock) != untouchedLock {
			t.Fatalf("dado fmt 不应改动 dado.lock.dado")
		}

		// 1e. 校验保真细节：100% 注释、1.0、1e5、{{ / }}、amount:、无超过 1 个连续空行
		gotStatusBytes, _ := os.ReadFile(filepath.Join(dir, "src/shop/status.dado"))
		gotStatus := string(gotStatusBytes)
		origStatusComments := extractCommentTexts("status.dado", rawOrder)
		gotStatusComments := extractCommentTexts("status.dado", gotStatus)
		if strings.Join(origStatusComments, "\n") != strings.Join(gotStatusComments, "\n") {
			t.Fatalf("status.dado 注释丢失或变动:\n期望=%v\n实际=%v\n源码:\n%s", origStatusComments, gotStatusComments, gotStatus)
		}
		if !strings.Contains(gotStatus, "Pending, // 等待支付") {
			t.Fatalf("行尾注释未保留在 Pending 行:\n%s", gotStatus)
		}

		gotPackBytes, _ := os.ReadFile(filepath.Join(dir, "src/shop/demo.dado"))
		gotPack := string(gotPackBytes)
		origPackComments := extractCommentTexts("demo.dado", rawPack)
		gotPackComments := extractCommentTexts("demo.dado", gotPack)
		if strings.Join(origPackComments, "\n") != strings.Join(gotPackComments, "\n") {
			t.Fatalf("demo.dado 注释丢失或变动:\n期望=%v\n实际=%v\n源码:\n%s", origPackComments, gotPackComments, gotPack)
		}
		for _, must := range []string{
			"let f1 = 1.0 // 行尾浮点注释",
			"let f2 = 1e5",
			"let min_i = -9223372036854775808",
			"rec { amount:, f1:, f2:, min_i: }",
			"shop.helper(amount:)",
			"(amount + 1) * 2",
			"amount - (1 - 2)",
			"(c0 ?? c1) ?? 9",
			"c1 ?? c2 ?? 9",
			"if (list { 1, 2 }) == (list { 1, 2 })",
			`f"val={{ {r.amount} }} hit={hit} tag={match calc { 2 => "two", _ => "other" }} coal={coal + coal_r}"`,
		} {
			if !strings.Contains(gotPack, must) {
				t.Fatalf("格式化输出缺少保真片段 %q:\n%s", must, gotPack)
			}
		}
		if strings.Contains(gotPack, "\n\n\n") {
			t.Fatalf("连续空行未压缩为最多 1 行:\n%s", gotPack)
		}

		// 1f. 格式化后项目必须通过 dado check（先移除无关 deps/a 避免旧版 deps 扫描影响，或用有效 dado check）
		_ = os.RemoveAll(filepath.Join(dir, "deps"))
		_ = os.Remove(filepath.Join(dir, "dado.lock.dado"))
		code, out, errOut = runCLI("--dir", dir, "check")
		if code != 0 {
			t.Fatalf("格式化后 dado check 失败:\nout=%s\nerr=%s\ndemo.dado:\n%s", out, errOut, gotPack)
		}

		// 1g. 语法错误文件：dado fmt 应报错返回非 0 且不破坏原文件
		brokenPath := filepath.Join(dir, "src/shop/broken.dado")
		brokenSrc := "pack shop.broken \"坏文件\"\n  in ()\n  out int\n{\n  let x = \n}\n"
		if err := os.WriteFile(brokenPath, []byte(brokenSrc), 0644); err != nil {
			t.Fatal(err)
		}
		code, _, errOut = runCLI("--dir", dir, "fmt", brokenPath)
		if code == 0 || errOut == "" {
			t.Fatalf("语法错误文件 dado fmt 应返回非 0 并报错")
		}
		afterBroken, _ := os.ReadFile(brokenPath)
		if string(afterBroken) != brokenSrc {
			t.Fatalf("语法错误文件不应被 dado fmt 覆写")
		}
	})

	// 2. 对仓库全部真实源码（stdlib + examples/demo + examples/mini_lang）做幂等与 100% 保注释压测，
	// 并在临时副本上验证格式化后 check & test 全绿
	t.Run("Fmt_AllRepoSources_Idempotent_And_CheckGreen", func(t *testing.T) {
		repoRoot, err := filepath.Abs("../..")
		if err != nil {
			t.Fatal(err)
		}
		roots := []string{
			filepath.Join(repoRoot, "internal", "stdlib", "src"),
			filepath.Join(repoRoot, "examples", "demo"),
			filepath.Join(repoRoot, "examples", "mini_lang"),
		}
		checkedFiles := 0
		for _, r := range roots {
			err := filepath.WalkDir(r, func(p string, d fs.DirEntry, err error) error {
				if err != nil {
					return err
				}
				if d.IsDir() {
					if d.Name() == "negative" {
						return filepath.SkipDir
					}
					return nil
				}
				if !strings.HasSuffix(d.Name(), ".dado") || d.Name() == "dado.lock.dado" {
					return nil
				}
				rawBytes, err := os.ReadFile(p)
				if err != nil {
					return err
				}
				raw := string(rawBytes)
				first, errs := format.Source(p, raw)
				if len(errs) > 0 {
					t.Errorf("首次格式化 %s 失败: %v", p, errs)
					return nil
				}
				second, errs := format.Source(p, first)
				if len(errs) > 0 {
					t.Errorf("二次格式化 %s 失败: %v\nfirst:\n%s", p, errs, first)
					return nil
				}
				if first != second {
					t.Errorf("格式化 %s 不满足幂等:\n--- first ---\n%s\n--- second ---\n%s", p, first, second)
				}
				origC := extractCommentTexts(p, raw)
				firstC := extractCommentTexts(p, first)
				if strings.Join(origC, "\n") != strings.Join(firstC, "\n") {
					t.Errorf("格式化 %s 丢失/改动注释:\norig=%v\nfirst=%v", p, origC, firstC)
				}
				checkedFiles++
				return nil
			})
			if err != nil {
				t.Fatal(err)
			}
		}
		if checkedFiles < 120 {
			t.Fatalf("预期扫描 >=120 个仓库 .dado 文件，实际仅 %d", checkedFiles)
		}

		// 在临时副本上原地格式化 examples/demo 与 examples/mini_lang 并验证 fmt --check / check / test 全部绿灯
		for _, ex := range []string{"demo", "mini_lang"} {
			tmpEx := filepath.Join(t.TempDir(), ex)
			copyDirRecursive(t, filepath.Join(repoRoot, "examples", ex), tmpEx)
			if code, out, errOut := runCLI("--dir", tmpEx, "fmt"); code != 0 {
				t.Fatalf("examples/%s fmt 失败: out=%s err=%s", ex, out, errOut)
			}
			if code, out, errOut := runCLI("--dir", tmpEx, "fmt", "--check"); code != 0 {
				t.Fatalf("examples/%s fmt --check 失败: out=%s err=%s", ex, out, errOut)
			}
			if code, out, errOut := runCLI("--dir", tmpEx, "check"); code != 0 {
				t.Fatalf("examples/%s 格式化后 check 失败: out=%s err=%s", ex, out, errOut)
			}
			if code, out, errOut := runCLI("--dir", tmpEx, "test"); code != 0 {
				t.Fatalf("examples/%s 格式化后 test 失败: out=%s err=%s", ex, out, errOut)
			}
		}
	})

	// 3. 升级版 dado callers：3 段式 Type.field & Enum.Variant、4 角色、同名字段隔离、泛型剥离、跨库与别名、降级模式、4 段报错、--data/--json
	t.Run("Callers_TypeField_And_EnumVariant", func(t *testing.T) {
		root := t.TempDir()
		depADir := filepath.Join(root, "dep_a")
		depBDir := filepath.Join(root, "dep_b")
		mainDir := filepath.Join(root, "main_proj")

		writeFilesAt(t, depADir, map[string]string{
			"src/ext/item.dado": `type ext.Item "依赖 A 商品"
{
  price: int,
}
`,
		})
		writeFilesAt(t, depBDir, map[string]string{
			"src/ext/item.dado": `type ext.Item "依赖 B 商品"
{
  price: int,
}
`,
		})
		writeFilesAt(t, mainDir, map[string]string{
			"dado.dado": `data dado.manifest "主项目清单"
dado.Manifest {
  name: "callers-m9",
  version: "0.1.0",
  deps: map {
    "lib_a": "path:../dep_a",
    "lib_b": "path:../dep_b",
  },
  aliases: map {
    "local.ItemA": "lib_a::ext.Item",
  },
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
			"src/shop/order.dado": `type shop.Order "订单"
{
  id: str,
  amount: int,
}
`,
			"src/shop/invoice.dado": `type shop.Invoice "发票（含同名 amount 字段用于验证隔离）"
{
  amount: int,
}
`,
			"src/shop/box.dado": `type shop.Box[T] "泛型容器"
{
  val: T,
}
`,
			"src/shop/status.dado": `type shop.Status "支付状态"
enum {
  Pending,
  Failed(str),
  Paid { amount: int },
}
`,
			"src/shop/inc.dado": `pack shop.inc "原地自增"
  in (mut n: int)
  out ()
{
  n = n + 1
}
`,
			"src/shop/use_all.dado": `pack shop.use_all "覆盖读取/修改/构造/匹配四种角色"
  in (s: shop.Status)
  out int
{
  let mut o = shop.Order {
    id: "o1",
    amount: 10,
  }
  let inv = shop.Invoice { amount: 99 }
  o.amount = o.amount + inv.amount
  shop.inc(mut n: o.amount)
  let matched = match o {
    rec { let amount } => amount,
  }
  let bi = shop.Box[int] { val: 7 }
  let bs = shop.Box[str] { val: "hi" }
  let _ = bs.val
  let st_ok = shop.Status.Paid { amount: 5 }
  let st_fail = shop.Status.Failed("bad")
  let _ = shop.Status.Pending
  let _ = st_ok
  let _ = st_fail
  let tag = match s {
    .Pending => 0,
    .Failed(let _) => 1,
    .Paid { let amount } => amount,
  }
  let item_a = local.ItemA { price: 42 }
  matched + bi.val + tag + item_a.price
}
`,
		})

		// 3a. 精准查询 shop.Order.amount：必须涵盖 构造/读取/修改/匹配 4 种角色，且绝不混入 shop.Invoice.amount（第 9 行）
		code, out, errOut := runCLI("--dir", mainDir, "callers", "shop.Order.amount")
		if code != 0 {
			t.Fatalf("callers shop.Order.amount 失败: out=%s err=%s", out, errOut)
		}
		for _, want := range []string{"[构造]", "[读取]", "[修改]", "[匹配]"} {
			if !strings.Contains(out, want) {
				t.Fatalf("callers shop.Order.amount 缺少角色 %s:\n%s", want, out)
			}
		}
		// 第 10 行是 o.amount = o.amount + inv.amount，应同时含读取与修改；第 9 行 inv 构造绝不出现
		if strings.Contains(out, "use_all.dado:9 ") {
			t.Fatalf("shop.Order.amount 不应混入 shop.Invoice.amount（第 9 行）:\n%s", out)
		}
		if !strings.Contains(out, "use_all.dado:10  [读取]") || !strings.Contains(out, "use_all.dado:10  [修改]") {
			t.Fatalf("o.amount = o.amount + ... 应同时报出读取与修改:\n%s", out)
		}
		if !strings.Contains(out, "use_all.dado:11  [修改]") {
			t.Fatalf("shop.inc(mut n: o.amount) 应报出修改:\n%s", out)
		}

		// 3b. 查询 shop.Invoice.amount：仅命中第 9 行构造与第 10 行读取
		code, out, errOut = runCLI("--dir", mainDir, "callers", "shop.Invoice.amount")
		if code != 0 {
			t.Fatalf("callers shop.Invoice.amount 失败: err=%s", errOut)
		}
		if !strings.Contains(out, "use_all.dado:9  [构造]") || !strings.Contains(out, "use_all.dado:10  [读取]") || strings.Contains(out, "[修改]") {
			t.Fatalf("shop.Invoice.amount 命中不精确:\n%s", out)
		}

		// 3c. 泛型实例化自动剥离类型实参：shop.Box.val 同时命中 Box[int] 和 Box[str]
		code, out, errOut = runCLI("--dir", mainDir, "callers", "shop.Box.val", "--json")
		if code != 0 {
			t.Fatalf("callers shop.Box.val --json 失败: err=%s", errOut)
		}
		var boxJSON struct {
			Target  string `json:"target"`
			Kind    string `json:"kind"`
			Total   int    `json:"total"`
			Callers []struct {
				Line int    `json:"line"`
				Role string `json:"role"`
			} `json:"callers"`
		}
		if err := json.Unmarshal([]byte(out), &boxJSON); err != nil {
			t.Fatalf("解析 callers JSON 失败: %v\nout=%s", err, out)
		}
		if boxJSON.Kind != "member" || boxJSON.Total != 4 {
			t.Fatalf("shop.Box.val 应命中 4 处（2 次构造 + 2 次读取），实际 total=%d out=%s", boxJSON.Total, out)
		}

		// 3d. 枚举变体 3 段式查询（构造 + 匹配，含 .Paid 点简写）+ --data 输出
		code, out, errOut = runCLI("--dir", mainDir, "callers", "shop.Status.Paid", "--data")
		if code != 0 {
			t.Fatalf("callers shop.Status.Paid --data 失败: err=%s", errOut)
		}
		if !strings.Contains(out, `kind: "member"`) || !strings.Contains(out, `role: "构造"`) || !strings.Contains(out, `role: "匹配"`) {
			t.Fatalf("shop.Status.Paid --data 输出不符合预期:\n%s", out)
		}

		// 3e. 跨库 <dep>:: 与本地 aliases 查询，及未消歧冲突报错
		code, out, errOut = runCLI("--dir", mainDir, "callers", "lib_a::ext.Item.price")
		if code != 0 || !strings.Contains(out, "[构造]") || !strings.Contains(out, "[读取]") {
			t.Fatalf("callers lib_a::ext.Item.price 失败: code=%d out=%s err=%s", code, out, errOut)
		}
		code, out, errOut = runCLI("--dir", mainDir, "callers", "local.ItemA.price")
		if code != 0 || !strings.Contains(out, "[构造]") || !strings.Contains(out, "[读取]") {
			t.Fatalf("callers 别名 local.ItemA.price 失败: code=%d out=%s err=%s", code, out, errOut)
		}
		// lib_b::ext.Item.price 应为 0 引用（绝不与 lib_a 混淆！）
		code, out, errOut = runCLI("--dir", mainDir, "callers", "lib_b::ext.Item.price")
		if code != 0 || !strings.Contains(out, "当前无引用方") {
			t.Fatalf("lib_b::ext.Item.price 应与 lib_a 严格隔离无引用: code=%d out=%s err=%s", code, out, errOut)
		}
		// 裸查冲突符号 ext.Item.price 应报歧义冲突
		code, _, errOut = runCLI("--dir", mainDir, "callers", "ext.Item.price")
		if code == 0 || !strings.Contains(errOut, "冲突") {
			t.Fatalf("冲突 3 段式查询应报错提示 <dep>::: code=%d err=%s", code, errOut)
		}

		// 3f. 4 段路径报错提示
		code, _, errOut = runCLI("--dir", mainDir, "callers", "shop.Status.Paid.amount")
		if code == 0 || !strings.Contains(errOut, "4 段") {
			t.Fatalf("4 段式 callers 应给出清晰报错提示: code=%d err=%s", code, errOut)
		}

		// 3g. 降级查询模式：破坏另一个不相关文件后，callers 仍能查出 shop.Order.amount 并标 degraded: true
		writeFilesAt(t, mainDir, map[string]string{
			"src/shop/broken.dado": `pack shop.broken "故意写坏"
  in ()
  out int
{
  let bad: int = "not an int"
  bad
}
`,
		})
		code, out, errOut = runCLI("--dir", mainDir, "callers", "shop.Order.amount", "--data")
		if code != 0 {
			t.Fatalf("降级模式下 callers 应照常工作: code=%d out=%s err=%s", code, out, errOut)
		}
		if !strings.Contains(out, "degraded: true") || !strings.Contains(out, `role: "修改"`) {
			t.Fatalf("降级模式 callers --data 输出不符合预期:\n%s", out)
		}
	})

	// 4. dado init <name>：开箱四连绿（check / test / run / fmt --check）、允许 .git/README/.gitignore、防覆盖已有 dado.dado 或 src/
	t.Run("Init_Scaffold_FourGreen_And_NoOverwrite", func(t *testing.T) {
		dir := t.TempDir()
		// 预先创建 .git / README.md / .gitignore，验证允许初始化
		if err := os.MkdirAll(filepath.Join(dir, ".git"), 0755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(filepath.Join(dir, "README.md"), []byte("# demo\n"), 0644); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(filepath.Join(dir, ".gitignore"), []byte("*.exe\n"), 0644); err != nil {
			t.Fatal(err)
		}

		projName := "pack-订单服务"
		code, out, errOut := runCLI("--dir", dir, "init", projName)
		if code != 0 {
			t.Fatalf("dado init 失败: code=%d out=%s err=%s", code, out, errOut)
		}

		// 开箱四连绿：1. check  2. test  3. run main.cli  4. fmt --check
		if code, out, errOut = runCLI("--dir", dir, "check"); code != 0 {
			t.Fatalf("init 后 dado check 失败: out=%s err=%s", out, errOut)
		}
		if code, out, errOut = runCLI("--dir", dir, "test"); code != 0 {
			t.Fatalf("init 后 dado test 失败: out=%s err=%s", out, errOut)
		}
		if code, out, errOut = runCLI("--dir", dir, "run", "main.cli"); code != 0 || !strings.Contains(out, projName) {
			t.Fatalf("init 后 dado run main.cli 失败: code=%d out=%q err=%s", code, out, errOut)
		}
		if code, out, errOut = runCLI("--dir", dir, "fmt", "--check"); code != 0 {
			t.Fatalf("init 后 dado fmt --check 失败: out=%s err=%s", out, errOut)
		}

		// 防覆盖 1：已有 dado.dado 时拒绝覆盖
		code, _, errOut = runCLI("--dir", dir, "init", "other")
		if code == 0 || !strings.Contains(errOut, "dado.dado") {
			t.Fatalf("已有 dado.dado 时 init 应拒绝覆盖: code=%d err=%s", code, errOut)
		}

		// 防覆盖 2：仅存在 src/ 时也拒绝覆盖
		dir2 := t.TempDir()
		if err := os.MkdirAll(filepath.Join(dir2, "src"), 0755); err != nil {
			t.Fatal(err)
		}
		code, _, errOut = runCLI("--dir", dir2, "init", "other")
		if code == 0 || !strings.Contains(errOut, "src/") {
			t.Fatalf("已有 src/ 时 init 应拒绝覆盖: code=%d err=%s", code, errOut)
		}
	})

	// 5. M9 独立审计 P0/P1/P2 回归测试
	t.Run("M9_Audit_Regressions", func(t *testing.T) {
		dir := t.TempDir()
		writeFilesAt(t, dir, map[string]string{
			"dado.dado": `data dado.manifest "测试"
dado.Manifest {
  name: "m9_audit",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
			"src/demo/order.dado": `type demo.Order "订单"
{
  amount: int,
}
`,
			"src/demo/order_alias.dado": `type demo.OrderAlias "订单别名"
demo.Order
`,
			"src/demo/st.dado": `type demo.St "状态"
enum {
  Idle,
  Paid { cents: int },
}
`,
			"src/demo/st_alias.dado": `type demo.StAlias "状态别名"
demo.St
`,
			"src/demo/calc.dado": `pack demo.calc "审计算术与语法边界"
  in (a: int, b: int, c: int)
  out int
{
  // P0: + / * 右子树括号保真
  let x1 = 2 * (3 / 2)
  let x2 = 2 * (5 % 3)
  let x3 = 9223372036854775807 + (1 - 1)
  let x4 = a + (b + c)
  // P1b: f"..." 内含语句块强制单行
  let msg = f"val={ { let t = x1 + x2 t } }"
  // P1c: FnLit 参数列表内悬挂注释（不得拼接为 code // c1 // c2）
  let f = fn(
    v: int, // 参数注释
    // 参数列表悬挂注释
  ) -> int {
    v + 1
  }
  let _ = msg
  let _ = x3
  f(x4)
}
`,
			"src/demo/ret_prec.dado": `pack demo.ret_prec "ret 优先级与管道括号保真"
  in (flag: bool)
  out int
{
  let opt: int? = none
  if flag {
    let x = opt ?? (ret 10)
    let _ = x
  }
  0
}
`,
			"src/demo/id.dado": `pack demo.id "恒等"
  in (x: int)
  out int
{
  x
}
`,
			"src/demo/alias_use.dado": `pack demo.alias_use "通过别名构造记录与枚举"
  in ()
  out int
{
  let o = demo.OrderAlias { amount: 42 }
  let s1 = demo.StAlias.Idle
  let s2 = demo.StAlias.Paid { cents: 99 }
  let _ = s1
  let _ = s2
  o.amount
}
`,
			"src/demo/audit_test.dado": `test demo.audit_test "验证 P0 算术语义与 f-string 块" {
  assert.eq(actual: demo.calc(a: 1, b: 2, c: 3), expect: 7)
  assert.eq(actual: demo.ret_prec(true), expect: 10)
  assert.eq(actual: demo.ret_prec(false), expect: 0)
  assert.eq(actual: demo.alias_use(), expect: 42)
}
`,
		})

		// 运行 dado fmt 并校验格式产物、幂等性、以及 check/test 全绿
		code, out, errOut := runCLI("--dir", dir, "fmt")
		if code != 0 {
			t.Fatalf("fmt 失败: code=%d out=%s err=%s", code, out, errOut)
		}
		if code, out, errOut = runCLI("--dir", dir, "fmt", "--check"); code != 0 {
			t.Fatalf("fmt 非幂等: out=%s err=%s", out, errOut)
		}
		calcBytes, err := os.ReadFile(filepath.Join(dir, "src/demo/calc.dado"))
		if err != nil {
			t.Fatal(err)
		}
		calcSrc := string(calcBytes)
		for _, want := range []string{
			"2 * (3 / 2)",
			"2 * (5 % 3)",
			"9223372036854775807 + (1 - 1)",
			"a + (b + c)",
			`f"val={ { let t = x1 + x2 t } }"`,
			"// 参数注释",
			"// 参数列表悬挂注释",
		} {
			if !strings.Contains(calcSrc, want) {
				t.Fatalf("calc.dado 格式化丢失或破坏 %q:\n%s", want, calcSrc)
			}
		}
		if strings.Contains(calcSrc, "// 参数注释 // 参数列表悬挂注释") {
			t.Fatalf("注释被非法拼接到同一行:\n%s", calcSrc)
		}
		retBytes, err := os.ReadFile(filepath.Join(dir, "src/demo/ret_prec.dado"))
		if err != nil {
			t.Fatal(err)
		}
		retSrc := string(retBytes)
		if !strings.Contains(retSrc, "opt ?? (ret 10)") {
			t.Fatalf("ret_prec.dado 丢失括号:\n%s", retSrc)
		}
		// 语法级校验：(ret 10) + 2、(ret 20) |> demo.id、1 |> (ret 30) 均保留括号且幂等
		retSyntaxSrc := "pack demo.r \"r\"\n  in ()\n  out int\n{\n  let a = (ret 10) + 2\n  let b = (ret 20) |> demo.id\n  let c = 1 |> (ret 30)\n  a\n}\n"
		fmtRet1, ferrs := format.Source("r.dado", retSyntaxSrc)
		if len(ferrs) > 0 {
			t.Fatalf("retSyntaxSrc 格式化失败: %v", ferrs)
		}
		for _, want := range []string{"(ret 10) + 2", "(ret 20) |> demo.id", "1 |> (ret 30)"} {
			if !strings.Contains(fmtRet1, want) {
				t.Fatalf("retSyntaxSrc 丢失括号 %q:\n%s", want, fmtRet1)
			}
		}
		fmtRet2, ferrs := format.Source("r.dado", fmtRet1)
		if len(ferrs) > 0 || fmtRet2 != fmtRet1 {
			t.Fatalf("retSyntaxSrc 格式化非幂等: errs=%v\n1:\n%s\n2:\n%s", ferrs, fmtRet1, fmtRet2)
		}

		if code, out, errOut = runCLI("--dir", dir, "check"); code != 0 {
			t.Fatalf("格式化后 check 失败: out=%s err=%s", out, errOut)
		}
		if code, out, errOut = runCLI("--dir", dir, "test"); code != 0 {
			t.Fatalf("格式化后 test 失败: out=%s err=%s", out, errOut)
		}

		// P1d: 通过 type alias 构造的成员引用必须归入底层规范 TypeID
		code, out, errOut = runCLI("--dir", dir, "callers", "demo.Order.amount")
		if code != 0 || !strings.Contains(out, "demo.alias_use") || !strings.Contains(out, "[构造]") {
			t.Fatalf("通过 alias 构造 demo.Order.amount 漏记:\ncode=%d out=%s err=%s", code, out, errOut)
		}
		code, out, errOut = runCLI("--dir", dir, "callers", "demo.St.Idle")
		if code != 0 || !strings.Contains(out, "demo.alias_use") || !strings.Contains(out, "[构造]") {
			t.Fatalf("通过 alias 构造 demo.St.Idle 漏记:\ncode=%d out=%s err=%s", code, out, errOut)
		}
		code, out, errOut = runCLI("--dir", dir, "callers", "demo.St.Paid")
		if code != 0 || !strings.Contains(out, "demo.alias_use") || !strings.Contains(out, "[构造]") {
			t.Fatalf("通过 alias 构造 demo.St.Paid 漏记:\ncode=%d out=%s err=%s", code, out, errOut)
		}

		// P2: 降级模式下对未知调用传 mut 参数仍记录 [修改]
		writeFilesAt(t, dir, map[string]string{
			"src/demo/broken_mut.dado": `pack demo.broken_mut "降级 mut 修改测试"
  in (mut o: demo.Order)
  out ()
{
  no_such.proc(mut x: o.amount)
  ()
}
`,
		})
		code, out, errOut = runCLI("--dir", dir, "callers", "demo.Order.amount")
		if code != 0 || !strings.Contains(out, "demo.broken_mut") || !strings.Contains(out, "[修改]") {
			t.Fatalf("降级模式 mut 实参未保持 [修改] 角色:\ncode=%d out=%s err=%s", code, out, errOut)
		}

		// P2: dado init 拒绝普通文件 targetDir 且拒绝控制字符不留残骸
		regFile := filepath.Join(t.TempDir(), "not_a_dir")
		if err := os.WriteFile(regFile, []byte("x"), 0644); err != nil {
			t.Fatal(err)
		}
		if code, _, errOut = runCLI("--dir", regFile, "init", "okname"); code == 0 {
			t.Fatalf("targetDir 为普通文件时 init 应失败")
		}
		ctrlDir := filepath.Join(t.TempDir(), "fresh")
		if code, _, errOut = runCLI("--dir", ctrlDir, "init", "bad\x01name"); code == 0 {
			t.Fatalf("含控制字符项目名 init 应失败")
		}
		if _, err := os.Stat(ctrlDir); !os.IsNotExist(err) {
			t.Fatalf("init 失败后不应创建目录 %s", ctrlDir)
		}

		// P2: 显式 --dir 下 fmt 相对路径不回退 CWD
		cwdFile := filepath.Join(t.TempDir(), "only_in_other.dado")
		if err := os.WriteFile(cwdFile, []byte("data demo.x \"x\"\n1\n"), 0644); err != nil {
			t.Fatal(err)
		}
		oldWd, _ := os.Getwd()
		_ = os.Chdir(filepath.Dir(cwdFile))
		defer func() { _ = os.Chdir(oldWd) }()
		emptyDir := t.TempDir()
		code, _, errOut = runCLI("--dir", emptyDir, "fmt", "only_in_other.dado")
		if code == 0 {
			t.Fatalf("显式 --dir 下找不到文件时不应回退 CWD: err=%s", errOut)
		}
	})
}
