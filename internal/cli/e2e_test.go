package cli_test

import (
	"bytes"
	"dado/internal/cli"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func demoDir(t *testing.T) string {
	t.Helper()
	dir, err := filepath.Abs(filepath.Join("..", "..", "examples", "demo"))
	if err != nil {
		t.Fatal(err)
	}
	return dir
}

func runCLI(args ...string) (int, string, string) {
	var outBuf, errBuf bytes.Buffer
	code := cli.Run(args, cli.Options{Stdout: &outBuf, Stderr: &errBuf})
	return code, outBuf.String(), errBuf.String()
}

func TestDemoCheckFindCallersTestRun(t *testing.T) {
	dir := demoDir(t)

	// 1. dado check
	code, out, errOut := runCLI("--dir", dir, "check")
	if code != 0 {
		t.Fatalf("dado check failed (code=%d): %s", code, errOut)
	}
	if !strings.Contains(out, "OK:") {
		t.Fatalf("unexpected check output: %s", out)
	}

	// 2. dado find（验证排除 test + 纯度自动推导穿透）
	code, out, errOut = runCLI("--dir", dir, "find")
	if code != 0 {
		t.Fatalf("dado find failed: %s", errOut)
	}
	if strings.Contains(out, "calc_discount_test") || strings.Contains(out, "dispatch_test") {
		t.Fatalf("dado find 默认不应包含 test 单元:\n%s", out)
	}
	mustContain := []string{
		`billing.calc_discount`,
		`[涉及: sys.clock_now]`,
		`router.dispatch`,
		`[涉及: fs.read_text, sys.clock_now]`,
		`router.cli`,
		`[涉及: fs.read_text, sys.clock_now, sys.print]`,
		`shop.level_label`,
		`[纯计算]`,
		`sealed type cart.Box`,
		`enum { Normal, Vip, Black }`,
		// M2: 标准库去特权化后 100% 自动进入 dado find 搜索池
		`core.Fail`,
		`list.first[T]`,
		`list.map[A, B]`,
		`map.has[K, V]`,
		`str.trim`,
		`bool.to_str`,
		`assert.eq[T]`,
		`sealed type bytes.Bytes`,
		// M2: demo 新增带数据 enum、原生递归、第 3 阶 fn[T] 与规矩 C 扩充包
		`pay.Status`,
		`pay.Picker`,
		`calc.Expr`,
		`list.sum`,
	}
	for _, s := range mustContain {
		if !strings.Contains(out, s) {
			t.Errorf("dado find 输出缺少 %q:\n%s", s, out)
		}
	}

	// 3. dado callers
	code, out, errOut = runCLI("--dir", dir, "callers", "billing.calc_discount")
	if code != 0 {
		t.Fatalf("dado callers failed: %s", errOut)
	}
	if !strings.Contains(out, "shop.cli") || !strings.Contains(out, "billing.calc_discount_test") {
		t.Fatalf("dado callers 结果不完整:\n%s", out)
	}

	// 4. dado test（覆盖值语义防串台、list.at/list.get/map.get、?? 右结合、map 插入顺序、mut + ? 保留改动）
	code, out, errOut = runCLI("--dir", dir, "test")
	if code != 0 {
		t.Fatalf("dado test failed: stdout=%s\nstderr=%s", out, errOut)
	}
	if !strings.Contains(out, "PASS billing.calc_discount_test") ||
		!strings.Contains(out, "PASS cart.semantics_test") ||
		!strings.Contains(out, "PASS pay.m2_test") ||
		!strings.Contains(out, "PASS router.dispatch_test") {
		t.Fatalf("dado test 未运行全部测试包:\n%s", out)
	}

	// 5. dado --dir <dir> run shop.cli
	code, out, errOut = runCLI("--dir", dir, "run", "shop.cli", "--amount", "100", "--level", "Black")
	if code != 0 {
		t.Fatalf("dado run shop.cli failed: %s", errOut)
	}
	if !strings.Contains(out, "rec { final_price: 75 }") {
		t.Fatalf("shop.cli 结果异常: %s", out)
	}

	// 6. dado --dir <dir> run router.cli
	code, out, errOut = runCLI("--dir", dir, "run", "router.cli", "--path", "banner", "--payload", "e2e")
	if code != 0 {
		t.Fatalf("dado run router.cli failed: %s", errOut)
	}
	if !strings.Contains(out, "Welcome to Dado v2! [e2e]") {
		t.Fatalf("router.cli 结果异常: %s", out)
	}
}

func makeTempProject(t *testing.T, files map[string]string) string {
	t.Helper()
	root := t.TempDir()
	for rel, content := range files {
		full := filepath.Join(root, filepath.FromSlash(rel))
		if err := os.MkdirAll(filepath.Dir(full), 0o755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(full, []byte(content), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	return root
}

func readNegativeFile(t *testing.T, name string) string {
	t.Helper()
	p := filepath.Join(demoDir(t), "negative", name)
	raw, err := os.ReadFile(p)
	if err != nil {
		t.Fatal(err)
	}
	return string(raw)
}

func TestNegativeM1Rules(t *testing.T) {
	baseMutHelpers := map[string]string{
		"src/neg/holder.dado": `type neg.Holder "测试载体"
{
  count: int
}`,
		"src/neg/swap_two.dado": `pack neg.swap_two "交换两个可变整数"
  in  (mut a: int, mut b: int)
  out ()
{
  let tmp = a
  a = b
  b = tmp
}`,
		"src/neg/touch_both.dado": `pack neg.touch_both "同时借改结构体与其字段"
  in  (mut h: neg.Holder, mut c: int)
  out ()
{
  c = c + 1
  h.count = h.count + 1
}`,
		"src/neg/add_to_holder.dado": `pack neg.add_to_holder "按增量更新结构体计数"
  in  (mut h: neg.Holder, delta: int)
  out ()
{
  h.count = h.count + delta
}`,
		"src/neg/inc_ret.dado": `pack neg.inc_ret "自增并返回新值"
  in  (mut n: int)
  out int
{
  n = n + 1
  n
}`,
		"src/neg/sum_two.dado": `pack neg.sum_two "求和"
  in  (a: int, b: int)
  out int
{
  a + b
}`,
	}

	cloneWith := func(extra map[string]string) map[string]string {
		m := make(map[string]string, len(baseMutHelpers)+len(extra))
		for k, v := range baseMutHelpers {
			m[k] = v
		}
		for k, v := range extra {
			m[k] = v
		}
		return m
	}

	cases := []struct {
		name     string
		files    map[string]string
		wantCode string
	}{
		// --- M1 四括号一符一用与语法骨架 ---
		{
			name:     "方括号下标语法彻底移除",
			files:    cloneWith(map[string]string{"src/neg/mut_index.dado": readNegativeFile(t, "mut_index.dado")}),
			wantCode: "[INDEX_SYNTAX_REMOVED]",
		},
		{
			name: "泛型仍用尖括号报错",
			files: map[string]string{
				"src/neg/bad_gen.dado": `pack neg.bad_gen "反例" in (xs: list<int>) out int { 0 }`,
			},
			wantCode: "[GENERIC_BRACKET_REQUIRED]",
		},
		{
			name: "匿名记录类型省略rec报错",
			files: map[string]string{
				"src/neg/bad_rec.dado": `pack neg.bad_rec "反例" in () out { x: int } { rec { x: 1 } }`,
			},
			wantCode: "[REC_KEYWORD_REQUIRED]",
		},
		{
			name: "空容器无上下文推导报错",
			files: map[string]string{
				"src/neg/empty_list.dado": `pack neg.empty_list "反例" in () out int { let xs = list {} 0 }`,
			},
			wantCode: "[EMPTY_CONTAINER_NEEDS_TYPE]",
		},
		{
			name: "控制流头部禁裸花括号构造_for",
			files: map[string]string{
				"src/neg/ctrl_for.dado": `pack neg.ctrl_for "反例"
  in ()
  out int
{
  for x in list { 1, 2 } {
    let y = x
  }
  0
}`,
			},
			wantCode: "[CTRL_HEAD_BRACE_FORBIDDEN]",
		},
		{
			name: "控制流头部禁裸花括号构造_if",
			files: map[string]string{
				"src/neg/ctrl_if.dado": `pack neg.ctrl_if "反例"
  in ()
  out int
{
  if rec { a: 1 } == rec { a: 1 } { 1 } else { 0 }
}`,
			},
			wantCode: "[CTRL_HEAD_BRACE_FORBIDDEN]",
		},
		{
			name: "禁止连写大小比较",
			files: map[string]string{
				"src/neg/chain_cmp.dado": `pack neg.chain_cmp "反例" in (a: int, b: int, c: int) out bool { a < b < c }`,
			},
			wantCode: "[CHAINED_COMPARE_FORBIDDEN]",
		},

		// --- M1 语义与边界漏洞清零 ---
		{
			name: "砍掉隐式T到T问号自动套壳",
			files: map[string]string{
				"src/neg/imp_opt.dado": `pack neg.imp_opt "反例" in () out int? { 42 }`,
			},
			wantCode: "[TYPE_MISMATCH]",
		},
		{
			name: "FnType_2参以上未写参数名报错",
			files: map[string]string{
				"src/neg/bin_op.dado": `type neg.BinOp "反例" fn(int, int) -> int`,
			},
			wantCode: "[FN_TYPE_PARAM_NAME_REQUIRED]",
		},
		{
			name: "FnType_2参以上参数名纳入类型身份",
			files: map[string]string{
				"src/neg/op.dado":  `type neg.Op "二元运算" fn(left: int, right: int) -> int`,
				"src/neg/add.dado": `pack neg.add "加法" in (a: int, b: int) out int { a + b }`,
				"src/neg/use.dado": `pack neg.use "反例" in () out neg.Op { neg.add }`,
			},
			wantCode: "[TYPE_MISMATCH]",
		},
		{
			name: "FnType_mut纳入类型身份",
			files: map[string]string{
				"src/neg/cb.dado":   `type neg.Cb "回调" fn(mut x: int) -> ()`,
				"src/neg/pure.dado": `pack neg.pure "只读" in (x: int) out () { () }`,
				"src/neg/use.dado":  `pack neg.use "反例" in () out neg.Cb { neg.pure }`,
			},
			wantCode: "[TYPE_MISMATCH]",
		},
		{
			name: "2参及以上强制命名传参",
			files: map[string]string{
				"src/math/add.dado": `pack math.add "加法" in (a: int, b: int) out int { a + b }`,
				"src/math/bad.dado": `pack math.bad "反例" in () out int { math.add(1, 2) }`,
			},
			wantCode: "[NAMED_ARG_REQUIRED]",
		},
		{
			name: "管道附加实参也强制命名",
			files: map[string]string{
				"src/math/add.dado": `pack math.add "加法" in (a: int, b: int) out int { a + b }`,
				"src/math/bad.dado": `pack math.bad "反例" in () out int { 1 |> math.add(2) }`,
			},
			wantCode: "[NAMED_ARG_REQUIRED]",
		},
		{
			name: "test中assert.eq严格强制命名",
			files: map[string]string{
				"src/demo/bad_test.dado": `test demo.bad_test "反例" { assert.eq(1, 1) }`,
			},
			wantCode: "[NAMED_ARG_REQUIRED]",
		},
		{
			name: "match禁止裸标识符",
			files: map[string]string{
				"src/shop/level.dado": `type shop.Level "等级" enum { Normal, Vip }`,
				"src/shop/bad.dado": `pack shop.bad "反例" in (lv: shop.Level) out int {
  match lv {
    Normal => 1,
    .Vip   => 2,
  }
}`,
			},
			wantCode: "[MATCH_BARE_IDENT]",
		},
		{
			name: "match枚举漏分支",
			files: map[string]string{
				"src/shop/level.dado": `type shop.Level "等级" enum { Normal, Vip, Black }`,
				"src/shop/bad.dado": `pack shop.bad "漏分支" in (lv: shop.Level) out int {
  match lv {
    .Normal => 1,
    .Vip    => 2,
  }
}`,
			},
			wantCode: "[MATCH_NON_EXHAUSTIVE]",
		},
		{
			name: "match重复分支报错",
			files: map[string]string{
				"src/shop/level.dado": `type shop.Level "等级" enum { Normal, Vip }`,
				"src/shop/bad.dado": `pack shop.bad "重复分支" in (lv: shop.Level) out int {
  match lv {
    .Normal => 1,
    .Normal => 2,
    .Vip    => 3,
  }
}`,
			},
			wantCode: "[MATCH_DUPLICATE_ARM]",
		},
		{
			name: "match死分支报错",
			files: map[string]string{
				"src/shop/level.dado": `type shop.Level "等级" enum { Normal, Vip }`,
				"src/shop/bad.dado": `pack shop.bad "死分支" in (lv: shop.Level) out int {
  match lv {
    .Normal => 1,
    .Vip    => 2,
    _       => 3,
  }
}`,
			},
			wantCode: "[MATCH_UNREACHABLE_ARM]",
		},
		{
			name: "data彻底纯静态_禁调pack",
			files: map[string]string{
				"src/cfg/one.dado": `pack cfg.one "返回1" in () out int { 1 }`,
				"src/cfg/val.dado": `data cfg.val "反例" cfg.one()`,
			},
			wantCode: "[DATA_CALL_FORBIDDEN]",
		},
		{
			name: "data禁止循环引用",
			files: map[string]string{
				"src/cfg/a.dado": `data cfg.a "循环A" cfg.b`,
				"src/cfg/b.dado": `data cfg.b "循环B" cfg.a`,
			},
			wantCode: "[DATA_CYCLE]",
		},
		{
			name: "data编译期常量除零检测",
			files: map[string]string{
				"src/cfg/bad.dado": `data cfg.bad "反例" 10 / 0`,
			},
			wantCode: "[DIV_BY_ZERO]",
		},
		{
			name: "pack严禁调用app",
			files: map[string]string{
				"src/shop/cli.dado":    `app shop.cli "入口" in () out int { 1 }`,
				"src/shop/helper.dado": `pack shop.helper "反例" in () out int { shop.cli() }`,
			},
			wantCode: "[APP_CALL_FORBIDDEN]",
		},
		{
			name:     "mut同变量重复借改",
			files:    cloneWith(map[string]string{"src/neg/mut_alias.dado": readNegativeFile(t, "mut_alias.dado")}),
			wantCode: "[MUT_ALIAS_CONFLICT]",
		},
		{
			name:     "mut重叠字段路径借改",
			files:    cloneWith(map[string]string{"src/neg/mut_overlap.dado": readNegativeFile(t, "mut_overlap.dado")}),
			wantCode: "[MUT_ALIAS_CONFLICT]",
		},
		{
			name:     "mut同调用读写重叠冲突",
			files:    cloneWith(map[string]string{"src/neg/mut_rw_conflict.dado": readNegativeFile(t, "mut_rw_conflict.dado")}),
			wantCode: "[MUT_ALIAS_CONFLICT]",
		},
		{
			name: "mut嵌套子表达式借改与另一参数读取重叠",
			files: cloneWith(map[string]string{
				"src/neg/nested_rw.dado": `pack neg.nested_rw "反例"
  in ()
  out int
{
  let mut x = 1
  neg.sum_two(a: neg.inc_ret(mut n: x), b: x)
}`,
			}),
			wantCode: "[MUT_ALIAS_CONFLICT]",
		},
		{
			name:     "匿名闭包禁止捕获mut变量",
			files:    cloneWith(map[string]string{"src/neg/mut_closure.dado": readNegativeFile(t, "mut_closure.dado")}),
			wantCode: "[MUT_CLOSURE_CAPTURE]",
		},
		{
			name: "sealed跨领域拆封字段",
			files: map[string]string{
				"src/cart/box.dado":           `sealed type cart.Box "封存" { items: map[str, int] }`,
				"src/shop/breach_sealed.dado": readNegativeFile(t, "breach_sealed.dado"),
			},
			wantCode: "[SEALED_ACCESS]",
		},
		{
			name: "禁止基本类型作T!E错误类型",
			files: map[string]string{
				"src/job/bad.dado": `pack job.bad "反例" in () out int ! str { ok(1) }`,
			},
			wantCode: "[INVALID_ERR_TYPE]",
		},
		{
			name: "禁止fn作map键",
			files: map[string]string{
				"src/job/bad.dado": `data job.bad "反例" map[fn(int) -> int, int] {}`,
			},
			wantCode: "[INVALID_MAP_KEY]",
		},
		{
			name: "禁止float作map键",
			files: map[string]string{
				"src/job/bad.dado": `data job.bad "反例" map[float, int] {}`,
			},
			wantCode: "[INVALID_MAP_KEY]",
		},
		{
			name: "禁止fn做相等比较",
			files: map[string]string{
				"src/job/f.dado":   `pack job.f "函数" in (x: int) out int { x }`,
				"src/job/bad.dado": `pack job.bad "反例" in () out bool { job.f == job.f }`,
			},
			wantCode: "[NOT_EQUATABLE]",
		},
		{
			name: "if无else禁止静默丢弃T!",
			files: map[string]string{
				"src/job/may_fail.dado": `pack job.may_fail "可能失败" in () out int! { ok(1) }`,
				"src/job/bad.dado": `pack job.bad "反例" in (flag: bool) out int {
  if flag {
    job.may_fail()
  }
  0
}`,
			},
			wantCode: "[UNUSED_RESULT]",
		},
		{
			name: "let下划线禁止静默丢弃T!",
			files: map[string]string{
				"src/job/may_fail.dado": `pack job.may_fail "可能失败" in () out int! { ok(1) }`,
				"src/job/bad.dado": `pack job.bad "反例" in () out int {
  let _ = job.may_fail()
  0
}`,
			},
			wantCode: "[UNUSED_RESULT]",
		},
		{
			name: "零隐式类型转换",
			files: map[string]string{
				"src/num/mix.dado": `pack num.mix "反例" in () out float { 1 + 1.5 }`,
			},
			wantCode: "[TYPE_MISMATCH]",
		},
	}

	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			root := makeTempProject(t, tc.files)
			args := []string{"--dir", root, "check"}
			if tc.wantCode == "[NAMED_ARG_REQUIRED]" {
				args = append(args, "--frozen")
			}
			code, _, errOut := runCLI(args...)
			if code == 0 {
				t.Fatalf("期望报错 %s，但 dado check 竟然通过了", tc.wantCode)
			}
			if !strings.Contains(errOut, tc.wantCode) {
				t.Fatalf("期望错误码 %s，实际输出:\n%s", tc.wantCode, errOut)
			}
		})
	}
}

func TestPositiveM1NewFeaturesAndRuntimeSafety(t *testing.T) {
	// 1. data 跨文件逆字母序引用（a.dado 引用 z.dado）+ 包间相互递归 + test 调用 app + for (list {...}) + 换行不拼接
	root := makeTempProject(t, map[string]string{
		"src/cfg/a_first.dado": `data cfg.a_first "按字母序排在前面，但引用 z_last" cfg.z_last + 10`,
		"src/cfg/z_last.dado":  `data cfg.z_last "按字母序排在后面" 32`,
		"src/parity/is_even.dado": `pack parity.is_even "判断非负整数是否为偶数"
  in (n: int)
  out bool
{
  if n == 0 { true } else { parity.is_odd(n - 1) }
}`,
		"src/parity/is_odd.dado": `pack parity.is_odd "判断非负整数是否为奇数"
  in (n: int)
  out bool
{
  if n == 0 { false } else { parity.is_even(n - 1) }
}`,
		"src/echo/cli.dado": `app echo.cli "接收 --dir 参数的 app（验证 dado --dir 与 app --dir 彻底隔离）"
  in  (dir: str)
  out str
{
  "app-got-dir:" + dir
}`,
		"src/echo/all_test.dado": `test echo.all_test "验证 data 无顺序依赖、test 调用 app、括号包裹控制流容器、换行不拼接与 let 兜底"
{
  assert.eq(actual: cfg.a_first, expect: 42)
  assert.true(parity.is_even(10))
  assert.true(parity.is_odd(9))
  assert.eq(actual: echo.cli("/var/data"), expect: "app-got-dir:/var/data")

  // 圆括号包裹 list 构造可在 for 头部合法使用
  let mut sum = 0
  for x in (list { 10, 20, 12 }) {
    sum = sum + x
  }
  assert.eq(actual: sum, expect: 42)

  // 新行以 '-' 开头绝不拼接为上一行的减法
  let a = 10
  let b = {
    a
    -5
  }
  assert.eq(actual: b, expect: -5)

  // match 显式 let 兜底
  let label = match 99 {
    1     => "one",
    let n => "other:" + int.to_str(n),
  }
  assert.eq(actual: label, expect: "other:99")
}`,
	})

	code, out, errOut := runCLI("--dir", root, "test")
	if code != 0 {
		t.Fatalf("M1 正例测试失败: out=%s err=%s", out, errOut)
	}

	// 2. 验证 dado --dir <root> run echo.cli --dir /custom/path 严格透传 --dir 给 app
	code, out, errOut = runCLI("--dir", root, "run", "echo.cli", "--dir", "/custom/path")
	if code != 0 {
		t.Fatalf("dado run 透传 --dir 失败: code=%d err=%s", code, errOut)
	}
	if strings.TrimSpace(out) != "app-got-dir:/custom/path" {
		t.Fatalf("dado run 透传结果错误: got=%q", out)
	}

	// 3. 验证 list.at 越界与负数下标硬中止
	oobRoot := makeTempProject(t, map[string]string{
		"src/num/oob.dado": `app num.oob "越界硬中止测试" in (idx: int) out int {
  let xs = list { 10, 20 }
  list.at(items: xs, at: idx)
}`,
	})
	for _, idx := range []string{"-1", "2"} {
		code, _, errOut = runCLI("--dir", oobRoot, "run", "num.oob", "--idx", idx)
		if code == 0 || !strings.Contains(errOut, "[INDEX_OUT_OF_BOUNDS]") {
			t.Fatalf("list.at(at: %s) 期望 [INDEX_OUT_OF_BOUNDS]，实际 code=%d err=%s", idx, code, errOut)
		}
	}

	// 4. 验证 64 位整数除零与溢出显式硬中止
	divZeroRoot := makeTempProject(t, map[string]string{
		"src/num/crash.dado": `app num.crash "除零测试" in () out int { 10 / 0 }`,
	})
	code, _, errOut = runCLI("--dir", divZeroRoot, "run", "num.crash")
	if code == 0 || !strings.Contains(errOut, "[DIV_BY_ZERO]") {
		t.Fatalf("期望除零错误 [DIV_BY_ZERO]，实际 code=%d err=%s", code, errOut)
	}

	overflowRoot := makeTempProject(t, map[string]string{
		"src/num/ovf.dado": `app num.ovf "溢出测试" in () out int { 9223372036854775807 + 1 }`,
	})
	code, _, errOut = runCLI("--dir", overflowRoot, "run", "num.ovf")
	if code == 0 || !strings.Contains(errOut, "[INT_OVERFLOW]") {
		t.Fatalf("期望溢出错误 [INT_OVERFLOW]，实际 code=%d err=%s", code, errOut)
	}
}

func TestM1Audit8BugFixes(t *testing.T) {
	// Bug 1 (1 参 FnType 别名参数名具名调用 + mut 写回),
	// Bug 2 (自引用类型 containsFnType 不爆栈),
	// Bug 3 (test 中嵌套块/if-else 捕获 T! 不误报 UNUSED_RESULT),
	// Bug 7 (NaN 的 < <= > >= 全部返回 false),
	// Bug 8 (if/match 分支互推 + wrapTryErr 递归脱敏嵌套 sealed 字段)
	posRoot := makeTempProject(t, map[string]string{
		"src/bug/mut_cb.dado": `type bug.MutCb "1 参 mut 回调（参数名 target）" fn(mut target: int) -> ()`,
		"src/bug/bump.dado": `pack bug.bump "自增（形参名 n 与 MutCb 的 target 不同）"
  in  (mut n: int)
  out ()
{
  n = n + 10
}`,
		"src/bug/run_cb.dado": `pack bug.run_cb "按 FnType 的参数名 target 具名调用 1 参 mut 回调"
  in  (cb: bug.MutCb, mut x: int)
  out ()
{
  cb(mut target: x)
}`,
		"src/bug/node.dado": `type bug.Node "自引用记录类型（验证 containsFnType 防环不爆栈）"
{
  val: int,
  next: bug.Node?,
}`,
		"src/bug/secret.dado": `sealed type bug.Secret "封存敏感凭证"
{
  token: str
}`,
		"src/bug/make_secret.dado": `pack bug.make_secret "构造封存凭证" in (t: str) out bug.Secret { bug.Secret { token: t } }`,
		"src/bug/wrap_err.dado": `type bug.WrapErr "嵌套包含 sealed 字段的透明错误记录"
{
  label: str,
  sec: bug.Secret,
}`,
		"src/bug/fail_nested.dado": `pack bug.fail_nested "返回嵌套 sealed 的领域错误"
  in ()
  out int ! bug.WrapErr
{
  err(bug.WrapErr { label: "auth", sec: bug.make_secret("TOP_SECRET_999") })
}`,
		"src/bug/promote.dado": `pack bug.promote "经 ? 传播装入 core.Fail（必须递归脱敏 sealed 字段）"
  in ()
  out int!
{
  let v = bug.fail_nested()?
  ok(v)
}`,
		"src/bug/all_test.dado": `test bug.all_test "回归验证 M1 审计 8 项 Bug 修复"
{
  // Bug 1: 1 参 FnType 具名调用（target -> n）不 panic 且保留 mut 写回
  let mut counter = 5
  bug.run_cb(cb: bug.bump, mut x: counter)
  assert.eq(actual: counter, expect: 15)

  // Bug 2: 自引用类型构造正常、分析不爆栈
  let nd = bug.Node { val: 1, next: none }
  assert.eq(actual: nd.val, expect: 1)

  // Bug 3: test 中 let 捕获 if-else / 嵌套块的 T! 结果不误报 UNUSED_RESULT
  let flag = true
  let captured: int! = if flag { ok(7) } else { ok(8) }
  assert.eq(actual: captured?, expect: 7)
  let captured_blk: int! = { ok(9) }
  assert.eq(actual: captured_blk?, expect: 9)

  // Bug 7: NaN 的 < <= > >= 全部为 false（通过 0.0 / 0.0 触发或 Go 运行时浮点语义）
  // 构造 IEEE 754 NaN: 1.0e308 * 10.0 = +Inf, (+Inf) - (+Inf) = NaN
  let inf = 1.0e308 * 10.0
  let nan = inf - inf
  assert.eq(actual: nan < 1.0, expect: false)
  assert.eq(actual: nan <= 1.0, expect: false)
  assert.eq(actual: nan > 1.0, expect: false)
  assert.eq(actual: nan >= 1.0, expect: false)
  assert.eq(actual: nan <= nan, expect: false)
  assert.eq(actual: nan >= nan, expect: false)
  assert.eq(actual: nan == nan, expect: false)
  assert.eq(actual: nan != nan, expect: true)

  // Bug 8a: if/match 无 expected 时分支类型互推
  let inferred_opt = if flag { some(123) } else { none }
  let inferred_opt2 = if flag { none } else { some(456) }
  assert.eq(actual: inferred_opt ?? 0, expect: 123)
  assert.eq(actual: inferred_opt2 ?? 0, expect: 0)

  let inferred_res = if flag { ok(42) } else { err(core.Fail { code: "E", msg: "m", cause: none }) }
  assert.eq(actual: inferred_res?, expect: 42)

  // Bug 8b: wrapTryErr 递归脱敏嵌套 sealed 字段，绝不泄漏 TOP_SECRET_999
  let promoted = bug.promote()
  let msg = match promoted {
    ok(_)      => "",
    err(let f) => f.msg,
  }
  assert.true(str.contains(text: msg, sub: "bug.Secret (sealed)"))
  assert.eq(actual: str.contains(text: msg, sub: "TOP_SECRET_999"), expect: false)
}`,
	})

	code, out, errOut := runCLI("--dir", posRoot, "test")
	if code != 0 {
		t.Fatalf("M1 审计正例回归失败: out=%s\nerr=%s", out, errOut)
	}

	// 反例回归：Bug 4 (FnLit 默认参数), Bug 5 (Callee & 兄弟表达式 mut 互斥),
	// Bug 6 (let _: T = wrong), Bug 8 (ok/err 不偷借外层 c.curRet)
	negCases := []struct {
		name     string
		files    map[string]string
		wantCode string
	}{
		{
			name: "Bug4_匿名函数禁止默认参数",
			files: map[string]string{
				"src/b/bad.dado": `pack b.bad "反例" in () out int {
  let f = fn(x: int = 1) -> int { x }
  f(2)
}`,
			},
			wantCode: "[FN_LIT_DEFAULT_FORBIDDEN]",
		},
		{
			name: "Bug5a_Callee字段读取与mut参数重叠",
			files: map[string]string{
				"src/b/obj.dado": `type b.Obj "对象" { cb: fn(mut o: b.Obj) -> () }`,
				"src/b/bad.dado": `pack b.bad "反例" in (mut obj: b.Obj) out () {
  obj.cb(mut o: obj)
}`,
			},
			wantCode: "[MUT_ALIAS_CONFLICT]",
		},
		{
			name: "Bug5b_Callee子调用借改与外层调用参数重叠",
			files: map[string]string{
				"src/b/pick.dado": `pack b.pick "借改并返回回调" in (mut n: int) out fn(mut a: int) -> () {
  n = n + 1
  fn(mut a: int) -> () { a = a + 1 }
}`,
				"src/b/bad.dado": `pack b.bad "反例" in () out int {
  let mut x = 1
  b.pick(mut n: x)(mut a: x)
  x
}`,
			},
			wantCode: "[MUT_ALIAS_CONFLICT]",
		},
		{
			name: "Bug5c_二元运算兄弟表达式读写重叠",
			files: map[string]string{
				"src/b/inc.dado": `pack b.inc "自增" in (mut n: int) out int { n = n + 1 n }`,
				"src/b/bad.dado": `pack b.bad "反例" in () out int {
  let mut x = 1
  x + b.inc(mut n: x)
}`,
			},
			wantCode: "[MUT_ALIAS_CONFLICT]",
		},
		{
			name: "Bug5d_容器字面量兄弟元素读写重叠",
			files: map[string]string{
				"src/b/inc.dado": `pack b.inc "自增" in (mut n: int) out int { n = n + 1 n }`,
				"src/b/bad.dado": `pack b.bad "反例" in () out list[int] {
  let mut x = 1
  list { x, b.inc(mut n: x) }
}`,
			},
			wantCode: "[MUT_ALIAS_CONFLICT]",
		},
		{
			name: "Bug6_let下划线显式类型注解不跳过校验",
			files: map[string]string{
				"src/b/bad.dado": `pack b.bad "反例" in () out () {
  let _: int = "wrong"
  ()
}`,
			},
			wantCode: "[TYPE_MISMATCH]",
		},
		{
			name: "Bug8_ok无expected不偷借外层curRet",
			files: map[string]string{
				"src/b/bad.dado": `pack b.bad "反例" in () out str! {
  let r = ok(1)
  ok("hi")
}`,
			},
			wantCode: "[TYPE_INFERENCE_NEEDED]",
		},
	}

	for _, tc := range negCases {
		t.Run(tc.name, func(t *testing.T) {
			root := makeTempProject(t, tc.files)
			code, _, errOut := runCLI("--dir", root, "check")
			if code == 0 {
				t.Fatalf("期望报错 %s，但 dado check 通过了", tc.wantCode)
			}
			if !strings.Contains(errOut, tc.wantCode) {
				t.Fatalf("期望错误码 %s，实际输出:\n%s", tc.wantCode, errOut)
			}
		})
	}
}

func TestM2PositiveAndNegative(t *testing.T) {
	// 1. M2 综合正例：泛型 type/data/enum/pack、第 3 阶 fn[T] 放显式标注列表、跨库 dep sealed 凭证透传、规矩 C 扩充
	posRoot := makeTempProject(t, map[string]string{
		"deps/ext/src/ext/token.dado": `sealed type ext.Token "外部依赖封存凭证"
{
  raw: str
}`,
		"deps/ext/src/ext/make_token.dado": `pack ext.make_token "外部依赖构造凭证"
  in  (s: str)
  out ext.Token
{
  ext.Token { raw: s }
}`,
		"deps/ext/src/ext/token_len.dado": `pack ext.token_len "外部依赖读取凭证长度"
  in  (t: ext.Token)
  out int
{
  str.len_chars(t.raw)
}`,
		"src/api/page.dado": `type api.Page[T] "泛型分页结果"
{
  items: list[T],
  total: int,
}`,
		"src/api/maybe.dado": `type api.Maybe[T] "泛型带数据枚举"
enum {
  Empty,
  One(T),
  Pair { a: T, b: T },
}`,
		"src/api/empty_list.dado": `data api.empty_list[T] "泛型空列表静数据包"
list[T] {}`,
		"src/api/picker.dado": `type api.Picker "第 3 阶显式泛型名片"
fn[T](list[T]) -> T?`,
		"src/api/m2_test.dado": `test api.m2_test "验证泛型 type/data/enum、第 3 阶集合、外部依赖 sealed 传递"
{
  let pg = api.Page { items: list { 10, 20 }, total: 2 }
  assert.eq(actual: pg.total, expect: 2)
  assert.eq(actual: list.first(pg.items), expect: some(10))

  let emp = api.empty_list[int]
  assert.true(list.is_empty(emp))

  let m1 = api.Maybe.One(7)
  let m2: api.Maybe[int] = api.Maybe[int].Empty
  let m3 = api.Maybe.Pair { a: 3, b: 4 }
  let sum_m = fn(m: api.Maybe[int]) -> int {
    match m {
      .Empty           => 0,
      .One(let v)      => v,
      .Pair { let a, let b } => a + b,
    }
  }
  assert.eq(actual: sum_m(m1) + sum_m(m2) + sum_m(m3), expect: 14)

  // 第 3 阶显式 fn[T] 放入显式标注的 list[api.Picker]
  let pickers: list[api.Picker] = list { list.first }
  let p = list.at(items: pickers, at: 0)
  assert.eq(actual: p(list { "hi" }), expect: some("hi"))

  // 外部依赖 sealed 凭证透传
  let tk = ext.make_token("abc123")
  assert.eq(actual: ext.token_len(tk), expect: 6)
}`,
	})

	code, out, errOut := runCLI("--dir", posRoot, "test")
	if code != 0 {
		t.Fatalf("M2 综合正例测试失败: out=%s\nerr=%s", out, errOut)
	}

	// 2. M2 全量反例测试
	negCases := []struct {
		name     string
		files    map[string]string
		wantCode string
	}{
		{
			name: "无出口死递归记录报错",
			files: map[string]string{
				"src/bad/loop.dado": `type bad.Loop "死递归" { self: bad.Loop }`,
			},
			wantCode: "[INFINITE_RECURSIVE_TYPE]",
		},
		{
			name: "互相无出口死递归记录报错",
			files: map[string]string{
				"src/bad/a.dado": `type bad.A "A" { b: bad.B }`,
				"src/bad/b.dado": `type bad.B "B" { a: bad.A }`,
			},
			wantCode: "[INFINITE_RECURSIVE_TYPE]",
		},
		{
			name: "无出口死递归枚举报错",
			files: map[string]string{
				"src/bad/wrap.dado": `type bad.Wrap "无出口枚举" enum { More(bad.Wrap) }`,
			},
			wantCode: "[INFINITE_RECURSIVE_TYPE]",
		},
		{
			name: "match带if守卫不视为完全覆盖",
			files: map[string]string{
				"src/p/st.dado": `type p.St "状态" enum { Pending, Paid { amount: int } }`,
				"src/p/bad.dado": `pack p.bad "守卫漏兜底" in (s: p.St) out int {
  match s {
    .Pending => 0,
    .Paid { let amount } if amount > 0 => amount,
  }
}`,
			},
			wantCode: "[MATCH_NON_EXHAUSTIVE]",
		},
		{
			name: "match开放字段部分约束不视为完全覆盖",
			files: map[string]string{
				"src/p/st.dado": `type p.St "状态" enum { Pending, Paid { amount: int } }`,
				"src/p/bad.dado": `pack p.bad "部分约束漏兜底" in (s: p.St) out int {
  match s {
    .Pending => 0,
    .Paid { amount: 0 } => 1,
  }
}`,
			},
			wantCode: "[MATCH_NON_EXHAUSTIVE]",
		},
		{
			name: "match无条件全覆盖变体后再写同变体报重复分支",
			files: map[string]string{
				"src/p/st.dado": `type p.St "状态" enum { Pending, Paid { amount: int, tx: str } }`,
				"src/p/bad.dado": `pack p.bad "死分支" in (s: p.St) out int {
  match s {
    .Pending => 0,
    .Paid { let amount } => amount,
    .Paid {} => 1,
  }
}`,
			},
			wantCode: "[MATCH_UNREACHABLE_ARM]",
		},
		{
			name: "泛型包名片裸赋值不靠猜报错",
			files: map[string]string{
				"src/g/bad.dado": `pack g.bad "反例" in () out int {
  let f = list.first
  0
}`,
			},
			wantCode: "[GENERIC_EXPLICIT_TYPE_REQUIRED]",
		},
		{
			name: "泛型包名片放入未标注集合禁止自动泛化推导",
			files: map[string]string{
				"src/g/bad.dado": `pack g.bad "反例" in () out int {
  let fs = list { list.first }
  0
}`,
			},
			wantCode: "[GENERIC_EXPLICIT_TYPE_REQUIRED]",
		},
		{
			name: "去特权化后assert.eq传入fn依然拦住NOT_EQUATABLE",
			files: map[string]string{
				"src/g/f.dado":        `pack g.f "函数" in (x: int) out int { x }`,
				"src/g/bad_test.dado": `test g.bad_test "反例" { assert.eq(actual: g.f, expect: g.f) }`,
			},
			wantCode: "[NOT_EQUATABLE]",
		},
		{
			name: "规矩C_主项目禁止撞名覆盖标准库包",
			files: map[string]string{
				"src/list/first.dado": `pack list.first[T] "试图撞名覆盖" in (items: list[T]) out T? { none }`,
			},
			wantCode: "[DUPLICATE_UNIT]",
		},
		{
			name: "规矩C_双外部依赖同名按需冲突报错",
			files: map[string]string{
				"deps/a/src/shared/ping.dado": `pack shared.ping "A" in () out int { 1 }`,
				"deps/b/src/shared/ping.dado": `pack shared.ping "B" in () out int { 2 }`,
				"src/use/call.dado":           `pack use.call "引用冲突符号" in () out int { shared.ping() }`,
			},
			wantCode: "[AMBIGUOUS_SYMBOL]",
		},
		{
			name: "规矩C_主项目同领域严禁拆封标准库sealed_bytes",
			files: map[string]string{
				"src/bytes/hack.dado": `pack bytes.hack "试图越库拆封 bytes.Bytes"
  in  (b: bytes.Bytes)
  out int
{
  list.len(b.raw)
}`,
			},
			wantCode: "[SEALED_ACCESS]",
		},
		{
			name: "规矩C_主项目同领域严禁拆封外部依赖sealed_type",
			files: map[string]string{
				"deps/ext/src/ext/token.dado": `sealed type ext.Token "外部依赖封存" { raw: str }`,
				"src/ext/hack.dado": `pack ext.hack "主项目同领域越库拆封"
  in  (t: ext.Token)
  out str
{
  t.raw
}`,
			},
			wantCode: "[SEALED_ACCESS]",
		},
	}

	for _, tc := range negCases {
		t.Run(tc.name, func(t *testing.T) {
			root := makeTempProject(t, tc.files)
			args := []string{"--dir", root, "check"}
			if tc.wantCode == "[NAMED_ARG_REQUIRED]" {
				args = append(args, "--frozen")
			}
			code, _, errOut := runCLI(args...)
			if code == 0 {
				t.Fatalf("期望报错 %s，但 dado check 竟然通过了", tc.wantCode)
			}
			if !strings.Contains(errOut, tc.wantCode) {
				t.Fatalf("期望错误码 %s，实际输出:\n%s", tc.wantCode, errOut)
			}
		})
	}
}

func TestM2Audit7BugFixes(t *testing.T) {
	// 正例回归：
	// - Bug 1: 泛型递归 enum (tree.Node[T]) 与泛型递归 record (box.Node[T]) 完整实例化与运行
	// - Bug 5: 纯 Dado assert.is_err_eq[T, E] 断言领域错误
	// - Bug 6: 有限类型字段拆全覆盖 (.Done { ok: true } + .Done { ok: false })
	// - Bug 7: 泛型单值变体 api.Maybe.One 赋给具体 fn(int)->api.Maybe[int]；RecordLit 有 expected 不预检；callers 统计 RecordPat
	posRoot := makeTempProject(t, map[string]string{
		"src/tree/node.dado": `type tree.Node[T] "泛型递归二叉树"
enum {
  Leaf(T),
  Branch { left: tree.Node[T], right: tree.Node[T] },
}`,
		"src/tree/sum.dado": `pack tree.sum "求整数二叉树节点总和"
  in  (n: tree.Node[int])
  out int
{
  match n {
    .Leaf(let v)                  => v,
    .Branch { let left, let right } => tree.sum(left) + tree.sum(right),
  }
}`,
		"src/box/node.dado": `type box.Node[T] "泛型递归链表"
{
  val: T,
  next: box.Node[T]?,
}`,
		"src/box/len.dado": `pack box.len[T] "链表长度"
  in  (n: box.Node[T])
  out int
{
  match n.next {
    none         => 1,
    some(let nx) => 1 + box.len(nx),
  }
}`,
		"src/api/err.dado": `type api.Err "领域错误"
enum {
  NotFound,
  Limit(int),
}`,
		"src/api/status.dado": `type api.Status "有限字段枚举"
enum {
  Idle,
  Done { flag: bool },
}`,
		"src/api/maybe.dado": `type api.Maybe[T] "泛型枚举"
enum {
  Empty,
  One(T),
}`,
		"src/api/page.dado": `type api.Page[T] "泛型记录"
{
  items: list[T],
}`,
		"src/api/describe_page.dado": `pack api.describe_page "通过 RecordPat 匹配类型"
  in  (p: api.Page[int])
  out int
{
  match p {
    api.Page { let items } => list.len(items),
  }
}`,
		"src/api/m2_audit_test.dado": `test api.m2_audit_test "验证 M2 审计 7 项正例回归"
{
  // Bug 1: tree.Node[int] & box.Node[str]
  let t = tree.Node[int].Branch {
    left: tree.Node.Leaf(10),
    right: tree.Node[int].Branch { left: tree.Node.Leaf(20), right: tree.Node.Leaf(12) },
  }
  assert.eq(actual: tree.sum(t), expect: 42)

  let ln = box.Node { val: "a", next: some(box.Node { val: "b", next: none }) }
  assert.eq(actual: box.len(ln), expect: 2)

  // Bug 5: assert.is_err_eq
  let r: int ! api.Err = err(api.Err.Limit(5))
  assert.is_err_eq(result: r, expect: api.Err.Limit(5))

  // Bug 6: 有限字段全覆盖
  let st = api.Status.Done { flag: true }
  let code = match st {
    .Idle                => 0,
    .Done { flag: true } => 1,
    .Done { flag: false } => 2,
  }
  assert.eq(actual: code, expect: 1)

  // Bug 7a: 泛型单值变体自动适配具体 fn(int) -> api.Maybe[int]
  let wrap_int: fn(int) -> api.Maybe[int] = api.Maybe.One
  assert.eq(actual: wrap_int(9), expect: api.Maybe.One(9))

  // Bug 7b: RecordLit 有 expected 不重复以 nil 预检空 list {}
  let empty_pg: api.Page[int] = api.Page { items: list {} }
  assert.eq(actual: api.describe_page(empty_pg), expect: 0)
}`,
	})

	code, out, errOut := runCLI("--dir", posRoot, "test")
	if code != 0 {
		t.Fatalf("M2 审计正例测试失败: out=%s\nerr=%s", out, errOut)
	}
	// Bug 7d: dado callers 不漏统计 RecordPat.TypeName
	code, out, errOut = runCLI("--dir", posRoot, "callers", "api.Page")
	if code != 0 || !strings.Contains(out, "api.describe_page") {
		t.Fatalf("callers 应包含通过 RecordPat 引用 api.Page 的 api.describe_page, out=%s err=%s", out, errOut)
	}

	// 反例回归：精准拦住 7 处审计漏洞
	negCases := []struct {
		name     string
		files    map[string]string
		wantCode string
	}{
		{
			name: "Bug2_泛型外壳绕过无限死递归检查",
			files: map[string]string{
				"src/bad/box.dado":  `type bad.Box[T] "盒" { val: T }`,
				"src/bad/loop.dado": `type bad.Loop "套壳死递归" { self: bad.Box[bad.Loop] }`,
			},
			wantCode: "[INFINITE_RECURSIVE_TYPE]",
		},
		{
			name: "Bug3a_第3阶fn[T]不能抹掉Eq约束",
			files: map[string]string{
				"src/api/cmp_fn.dado": `type api.CmpFn "无Eq约束第3阶" fn[T](a: T, b: T) -> bool`,
				"src/z/eq_it.dado": `pack z.eq_it[T] "使用==" in (a: T, b: T) out bool { a == b }`,
				"src/a/bad.dado": `pack a.bad "试图抹掉Eq约束" in () out int {
  let f: api.CmpFn = z.eq_it
  0
}`,
			},
			wantCode: "[TYPE_MISMATCH]",
		},
		{
			name: "Bug3b_字母序靠前caller调字母序靠后generic仍拦Eq约束",
			files: map[string]string{
				"src/a/caller.dado": `pack a.caller "先检查" in (f: fn(int) -> int) out bool {
  z.eq_it(a: f, b: f)
}`,
				"src/z/eq_it.dado": `pack z.eq_it[T] "后检查" in (a: T, b: T) out bool { a == b }`,
			},
			wantCode: "[NOT_EQUATABLE]",
		},
		{
			name: "Bug3c_泛型type实例化拦float作map键",
			files: map[string]string{
				"src/bad/tbl.dado": `type bad.Tbl[K, V] "泛型表" { items: map[K, V] }`,
				"src/bad/use.dado": `pack bad.use "非法键" in (t: bad.Tbl[float, int]) out int { 0 }`,
			},
			wantCode: "[INVALID_MAP_KEY]",
		},
		{
			name: "Bug3c_泛型type实例化拦基本类型作错误类型",
			files: map[string]string{
				"src/bad/box.dado": `type bad.Box[E] "泛型结果" { res: int ! E }`,
				"src/bad/use.dado": `pack bad.use "非法错" in (b: bad.Box[str]) out int { 0 }`,
			},
			wantCode: "[INVALID_ERR_TYPE]",
		},
		{
			name: "Bug3c_泛型data实例化拦float作map键",
			files: map[string]string{
				"src/api/empty_map.dado": `data api.empty_map[K, V] "泛型空表" map[K, V] {}`,
				"src/api/bad.dado": `pack api.bad "非法键" in () out int {
  let m = api.empty_map[float, int]
  map.len(m)
}`,
			},
			wantCode: "[INVALID_MAP_KEY]",
		},
		{
			name: "Bug4_第3阶fn[T]alpha等价禁止自由变量捕获",
			files: map[string]string{
				"src/a/bad.dado": `pack a.bad[U] "外层U" in (f: fn[T](T) -> U) out int {
  let g: fn[U](U) -> U = f
  0
}`,
			},
			wantCode: "[TYPE_MISMATCH]",
		},
		{
			name: "Bug6a_match变体记录重复分支报错",
			files: map[string]string{
				"src/p/st.dado": `type p.St "状态" enum { Paid { amount: int, tx: str } }`,
				"src/p/bad.dado": `pack p.bad "重复记录变体分支" in (s: p.St) out int {
  match s {
    .Paid { amount: 0 } => 1,
    .Paid { amount: 0 } => 2,
    .Paid {}            => 3,
  }
}`,
			},
			wantCode: "[MATCH_DUPLICATE_ARM]",
		},
		{
			name: "Bug6b_match记录模式重复分支报错",
			files: map[string]string{
				"src/p/order.dado": `type p.Order "订单" { id: str, amount: int }`,
				"src/p/bad.dado": `pack p.bad "重复记录分支" in (o: p.Order) out int {
  match o {
    p.Order { id: "a" } => 1,
    p.Order { id: "a" } => 2,
    _                   => 3,
  }
}`,
			},
			wantCode: "[MATCH_DUPLICATE_ARM]",
		},
		{
			name: "Bug6c_同一match模式内重复绑定变量报错",
			files: map[string]string{
				"src/p/st.dado": `type p.St "状态" enum { Paid { amount: int, tx: str } }`,
				"src/p/bad.dado": `pack p.bad "重复绑定" in (s: p.St) out int {
  match s {
    .Paid { amount: let x, tx: let x } => 1,
  }
}`,
			},
			wantCode: "[DUPLICATE_PATTERN_BIND]",
		},
		{
			name: "Bug6d_记录拆包禁止let下划线",
			files: map[string]string{
				"src/p/st.dado": `type p.St "状态" enum { Paid { amount: int } }`,
				"src/p/bad.dado": `pack p.bad "let下划线" in (s: p.St) out int {
  match s {
    .Paid { let _ } => 1,
  }
}`,
			},
			wantCode: "请勿写 let _",
		},
		{
			name: "Bug7a_裸泛型3段枚举变体引用报错",
			files: map[string]string{
				"src/api/maybe.dado": `type api.Maybe[T] "泛型枚举" enum { Empty, One(T) }`,
				"src/api/bad.dado": `pack api.bad "裸3段变体" in () out int {
  let f = api.Maybe.One
  0
}`,
			},
			wantCode: "[GENERIC_EXPLICIT_TYPE_REQUIRED]",
		},
		{
			name: "Bug7c_match守卫中mut读写冲突拦截",
			files: map[string]string{
				"src/m/inc.dado": "pack m.inc \"递增\" in (mut n: int) out bool {\n  n = n + 1\n  true\n}",
				"src/m/use.dado": `pack m.use "双参" in (a: bool, b: int) out int { b }`,
				"src/m/bad.dado": `pack m.bad "守卫冲突" in () out int {
  let mut x = 1
  m.use(
    a: match 1 {
      1 if m.inc(mut n: x) => true,
      _                    => false,
    },
    b: x,
  )
}`,
			},
			wantCode: "[MUT_ALIAS_CONFLICT]",
		},
		{
			name: "Bug7d_深层unknown禁止通过泛型推导逃逸",
			files: map[string]string{
				"src/g/bad.dado": `pack g.bad "深层unknown" in () out int {
  list.len(list { none })
}`,
			},
			wantCode: "[GENERIC_INFER_FAILED]",
		},
	}

	for _, tc := range negCases {
		t.Run(tc.name, func(t *testing.T) {
			root := makeTempProject(t, tc.files)
			args := []string{"--dir", root, "check"}
			if tc.wantCode == "[NAMED_ARG_REQUIRED]" {
				args = append(args, "--frozen")
			}
			code, _, errOut := runCLI(args...)
			if code == 0 {
				t.Fatalf("期望报错 %s，但 dado check 竟然通过了", tc.wantCode)
			}
			if !strings.Contains(errOut, tc.wantCode) {
				t.Fatalf("期望错误码 %s，实际输出:\n%s", tc.wantCode, errOut)
			}
		})
	}
}

func TestM3PositiveAndNegative(t *testing.T) {
	// 1. M3 综合正例：
	// - type defaults + = auto 自动配对、手动覆盖向下游透传、用户泛型条件组合、多参契约按第 1 参数查找
	// - 纯度分析穿透默认转接头
	// - core.Codec[T] 自动合成（递归 enum / T?? / 非 str 键 map / bytes.Bytes / 授权 sealed type 自定义 Codec）
	// - dado.dado 显式接线 + 可失败 bridge 触发宿主 panic 包装为 core.Fail(BRIDGE_PANIC)
	posRoot := makeTempProject(t, map[string]string{
		"dado.dado": `data dado.manifest "M3 正例清单"
dado.Manifest {
  name: "m3-pos",
  version: "0.3.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map {
    "go": map {
      "ext.fallible_crash": "go.test.panic",
    },
  },
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}`,
		"src/ext/fallible_crash.dado": `bridge ext.fallible_crash "测试宿主 panic 转为 core.Fail" in () out int!`,
		// 带 IO 副作用的默认转接头（用于验证纯度穿透）
		"src/logx/tag.dado": `type logx.Tag "带副作用默认排序的类型"
{
  k: int,
}
defaults {
  core.Ord: logx.tag_ord,
}`,
		"src/logx/tag_ord.dado": `pack logx.tag_ord "带时钟调用的默认排序转接头"
  in  ()
  out core.Ord[logx.Tag]
{
  let _ts = sys.clock_now()
  core.Ord[logx.Tag] {
    cmp: fn(a: logx.Tag, b: logx.Tag) -> int {
      if a.k < b.k { -1 } else if a.k > b.k { 1 } else { 0 }
    },
  }
}`,
		"src/logx/sort_tags.dado": `pack logx.sort_tags "排序 Tag（纯度分析应穿透到 sys.clock_now）"
  in  (xs: list[logx.Tag])
  out list[logx.Tag]
{
  list.sort(xs)
}`,
		// 用户自定义泛型容器条件组合 + 多参契约（core.Iter[C, T] 按第 1 参数 C 查找）
		"src/api/iter.dado": `type api.Iter[C, T] "多参迭代器契约"
{
  first: fn(C) -> T?,
}`,
		"src/box/wrap.dado": `type box.Wrap[T] "泛型容器"
{
  val: T,
}
defaults {
  core.Ord: box.wrap_ord_of,
  api.Iter: box.wrap_iter,
}`,
		"src/box/wrap_ord_of.dado": `pack box.wrap_ord_of[T] "条件组合 Wrap[T] 排序转接头"
  in  (ord: core.Ord[T] = auto)
  out core.Ord[box.Wrap[T]]
{
  core.Ord[box.Wrap[T]] {
    cmp: fn(a: box.Wrap[T], b: box.Wrap[T]) -> int {
      ord.cmp(a: a.val, b: b.val)
    },
  }
}`,
		"src/box/wrap_iter.dado": `pack box.wrap_iter[T] "为 Wrap[T] 提供多参契约 Iter"
  in  ()
  out api.Iter[box.Wrap[T], T]
{
  api.Iter[box.Wrap[T], T] {
    first: fn(c: box.Wrap[T]) -> T? { some(c.val) },
  }
}`,
		"src/box/head_of.dado": `pack box.head_of[C, T] "通过多参契约读取首元素"
  in  (col: C, it: api.Iter[C, T] = auto)
  out T?
{
  it.first(col)
}`,
		// 手动覆盖向下游透传测试
		"src/box/sort_wrapper.dado": `pack box.sort_wrapper[T] "中转包装：验证手动覆盖的 ord 自动向下游透传"
  in  (xs: list[T], ord: core.Ord[T] = auto)
  out list[T]
{
  list.sort(xs)
}`,
		// 同领域授权自定义 core.Codec 的 sealed type（及嵌套在透明外层类型中）
		"src/sec/token.dado": `sealed type sec.Token "带同领域自定义 Codec 的封存凭证"
{
  secret: str,
}
defaults {
  core.Codec: sec.token_codec,
}`,
		"src/sec/make_token.dado": `pack sec.make_token "构造封存凭证"
  in  (s: str)
  out sec.Token
{
  sec.Token { secret: s }
}`,
		"src/sec/token_codec.dado": `data sec.token_codec "同领域授权的脱敏 Codec"
core.Codec[sec.Token] {
  to_node: fn(t: sec.Token) -> core.Node {
    core.Node.Str("tok:" + t.secret)
  },
  from_node: fn(n: core.Node) -> sec.Token! {
    match n {
      .Str(let s) => ok(sec.Token { secret: str.slice_chars(text: s, start: 4, end: str.len_chars(s)) }),
      _           => err(core.Fail { code: "BAD_TOKEN", msg: "期望字符串节点", cause: none }),
    }
  },
}`,
		"src/svc/envelope.dado": `type svc.Envelope "夹带已授权 sealed type 的透明外层类型"
{
  title: str,
  token: sec.Token,
  raw: bytes.Bytes,
}`,
		"src/svc/m3_test.dado": `test svc.m3_test "端到端验证 M3 全部核心能力"
{
  // 1. 用户泛型条件组合：list[box.Wrap[int]]
  let ws = list { box.Wrap { val: 30 }, box.Wrap { val: 10 }, box.Wrap { val: 20 } }
  let sw = list.sort(ws)
  assert.eq(actual: list.at(items: sw, at: 0).val, expect: 10)
  assert.eq(actual: list.at(items: sw, at: 2).val, expect: 30)

  // 2. 手动覆盖向下游透传（反序比较器）
  let desc = core.Ord[int] {
    cmp: fn(a: int, b: int) -> int {
      if a > b { -1 } else if a < b { 1 } else { 0 }
    },
  }
  let desc_nums = box.sort_wrapper(xs: list { 1, 5, 3 }, ord: desc)
  assert.eq(actual: desc_nums, expect: list { 5, 3, 1 })

  // 3. 多参契约 api.Iter[box.Wrap[str], str] 按第 1 参数查找
  let first_w = box.head_of[box.Wrap[str], str](box.Wrap { val: "ok" })
  assert.eq(actual: first_w, expect: some("ok"))

  // 4. 授权 sealed type 嵌套于透明类型，经纯 Dado json / ddon 往返
  let env = svc.Envelope {
    title: "hello",
    token: sec.make_token("xyz"),
    raw: bytes.from_str("hi"),
  }
  let j = json.encode(env)
  assert.true(str.contains(text: j, sub: "tok:xyz"))
  let env_j = json.decode[svc.Envelope](j)?
  assert.eq(actual: env_j, expect: env)

  let d = ddon.encode(env)
  let env_d = ddon.decode[svc.Envelope](d)?
  assert.eq(actual: env_d, expect: env)

  // 5. 可失败 bridge 宿主 panic 捕获并包装为 core.Fail(BRIDGE_PANIC)
  assert.is_err(result: ext.fallible_crash(), code: "BRIDGE_PANIC")
}`,
	})

	code, out, errOut := runCLI("--dir", posRoot, "test")
	if code != 0 {
		t.Fatalf("M3 综合正例测试失败: out=%s\nerr=%s", out, errOut)
	}
	// 验证纯度分析穿透了默认转接头
	code, findOut, errOut := runCLI("--dir", posRoot, "find", "sort_tags")
	if code != 0 || !strings.Contains(findOut, "涉及: sys.clock_now") {
		t.Fatalf("纯度分析应穿透 = auto 默认转接头并标出 [涉及: sys.clock_now], out=%s err=%s", findOut, errOut)
	}

	// 2. M3 编译期反例测试
	negCases := []struct {
		name     string
		files    map[string]string
		args     []string
		wantCode string
	}{
		{
			name: "缺少默认转接头报2行精准错误_嵌套链路",
			files: map[string]string{
				"src/a/item.dado": `type a.Item "未登记Ord" { v: int }`,
				"src/a/bad.dado": `pack a.bad "排序缺少Ord" in (xs: list[list[a.Item]]) out list[list[a.Item]] {
  list.sort(xs)
}`,
			},
			wantCode: "[AUTO_ADAPTER_MISSING]",
		},
		{
			name: "默认转接头循环依赖检测",
			files: map[string]string{
				"src/c/a.dado": `type c.A "A" { v: int }
defaults { core.Ord: c.a_ord }`,
				"src/c/b.dado": `type c.B "B" { v: int }
defaults { core.Ord: c.b_ord }`,
				"src/c/a_ord.dado": `pack c.a_ord "依赖B" in (ob: core.Ord[c.B] = auto) out core.Ord[c.A] {
  core.Ord[c.A] { cmp: fn(a: c.A, b: c.A) -> int { 0 } }
}`,
				"src/c/b_ord.dado": `pack c.b_ord "依赖A" in (oa: core.Ord[c.A] = auto) out core.Ord[c.B] {
  core.Ord[c.B] { cmp: fn(a: c.B, b: c.B) -> int { 0 } }
}`,
				"src/c/bad.dado": `pack c.bad "触发环路" in (xs: list[c.A]) out list[c.A] { list.sort(xs) }`,
			},
			wantCode: "[AUTO_ADAPTER_CYCLE]",
		},
		{
			name: "泛型条件组合超递归深度上限报错",
			files: map[string]string{
				"src/d/box.dado": `type d.Box[T] "无限增长契约" { v: T }
defaults { core.Ord: d.box_ord }`,
				"src/d/box_ord.dado": `pack d.box_ord[T] "依赖更深一层Box" in (o: core.Ord[d.Box[list[T]]] = auto) out core.Ord[d.Box[T]] {
  core.Ord[d.Box[T]] { cmp: fn(a: d.Box[T], b: d.Box[T]) -> int { 0 } }
}`,
				"src/d/bad.dado": `pack d.bad "触发深度上限" in (xs: list[d.Box[int]]) out list[d.Box[int]] { list.sort(xs) }`,
			},
			wantCode: "[AUTO_ADAPTER_DEPTH]",
		},
		{
			name: "带auto参数的泛型包禁止伪装成省略该参数的第3阶fn[T]",
			files: map[string]string{
				"src/a/sorter.dado": `type a.Sorter "省略ord参数的第3阶名片" fn[T](list[T]) -> list[T]`,
				"src/a/bad.dado": `pack a.bad "伪装第3阶" in () out int {
  let s: a.Sorter = list.sort
  0
}`,
			},
			wantCode: "[AUTO_PARAM_RANK3_FORBIDDEN]",
		},
		{
			name: "含fn的类型拒绝自动合成core.Codec",
			files: map[string]string{
				"src/a/holder.dado": `type a.Holder "含函数名片" { cb: fn(int) -> int }`,
				"src/a/bad.dado":    `pack a.bad "序列化fn" in (h: a.Holder) out str { json.encode(h) }`,
			},
			wantCode: "[CODEC_FORBIDDEN_FN]",
		},
		{
			name: "传递性夹带未授权sealed_type拒绝自动合成core.Codec",
			files: map[string]string{
				"src/sec/vault.dado": `sealed type sec.Vault "未授权封存类型" { key: str }`,
				"src/a/wrap.dado":    `type a.Wrap "外层透明类型" { v: sec.Vault }`,
				"src/a/bad.dado":     `pack a.bad "试图偷窥sealed" in (w: a.Wrap) out str { json.encode(w) }`,
			},
			wantCode: "[CODEC_SEALED_FORBIDDEN]",
		},
		{
			name: "sealed_type禁止登记跨领域自定义core.Codec",
			files: map[string]string{
				"src/sec/vault.dado": `sealed type sec.Vault "封存类型" { key: str }
defaults { core.Codec: other.bad_codec }`,
				"src/other/bad_codec.dado": `data other.bad_codec "跨领域伪造"
core.Codec[sec.Vault] {
  to_node: fn(v: sec.Vault) -> core.Node { core.Node.Null },
  from_node: fn(n: core.Node) -> sec.Vault! { err(core.Fail { code: "NO", msg: "no", cause: none }) },
}`,
			},
			wantCode: "[SEALED_CODEC_AREA_MISMATCH]",
		},
		{
			name: "业务pack严禁导入或引用dado.manifest",
			files: map[string]string{
				"dado.dado": `data dado.manifest "清单"
dado.Manifest { name: "x", version: "0.1", deps: map[str, str] {}, aliases: map[str, str] {}, bridges: map[str, map[str, str]] {}, linters: list[str] {}, linter_config: map[str, map[str, str]] {} }`,
				"src/a/bad.dado": `pack a.bad "试图读取清单" in () out str { dado.manifest.name }`,
			},
			wantCode: "[MANIFEST_IMPORT_FORBIDDEN]",
		},
		{
			name: "声明外部bridge但缺少dado.dado报错",
			files: map[string]string{
				"src/ext/ping.dado": `bridge ext.ping "外部桥" in () out int`,
			},
			wantCode: "[BRIDGE_MANIFEST_REQUIRED]",
		},
		{
			name: "dado.dado中缺少目标宿主接线报错",
			files: map[string]string{
				"dado.dado": `data dado.manifest "清单"
dado.Manifest {
  name: "x",
  version: "0.1",
  deps: map[str, str] {},
  bridges: map { "go": map[str, str] {} },
  linters: list[str] {},
}`,
				"src/ext/ping.dado": `bridge ext.ping "漏接线" in () out int`,
			},
			wantCode: "[BRIDGE_UNWIRED]",
		},
		{
			name: "切换--target_ts时未接线报错",
			files: map[string]string{
				"dado.dado": `data dado.manifest "清单"
dado.Manifest {
  name: "x",
  version: "0.1",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map { "go": map { "ext.ping": "go.time.now_ms" } },
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}`,
				"src/ext/ping.dado": `bridge ext.ping "仅接了go" in () out int`,
			},
			args:     []string{"--target", "ts"},
			wantCode: "[BRIDGE_UNWIRED]",
		},
		{
			name: "dado.dado引用不存在的bridge单元报错",
			files: map[string]string{
				"dado.dado": `data dado.manifest "清单"
dado.Manifest {
  name: "x",
  version: "0.1",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map { "go": map { "ghost.fn": "go.time.now_ms" } },
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}`,
				"src/a/nop.dado": `pack a.nop "占位" in () out int { 1 }`,
			},
			wantCode: "[BRIDGE_UNKNOWN_UNIT]",
		},
	}

	for _, tc := range negCases {
		t.Run(tc.name, func(t *testing.T) {
			root := makeTempProject(t, tc.files)
			cliArgs := append([]string{"--dir", root, "check"}, tc.args...)
			code, _, errOut := runCLI(cliArgs...)
			if code == 0 {
				t.Fatalf("期望报错 %s，但 dado check 竟然通过了", tc.wantCode)
			}
			if !strings.Contains(errOut, tc.wantCode) {
				t.Fatalf("期望错误码 %s，实际输出:\n%s", tc.wantCode, errOut)
			}
		})
	}

	// 3. M3 运行时 bridge 门口安检反例（类型违约、非法 UTF-8、空指针 nil、64 位整数溢出、非法句柄、非可失败 panic）
	runtimeGuardCases := []struct {
		name     string
		sig      string
		sym      string
		wantCode string
	}{
		{"bridge返回类型违约", `bridge b.evil "错类型" in () out int`, "go.test.bad_type", "[BRIDGE_CONTRACT_VIOLATION]"},
		{"bridge返回非法UTF8", `bridge b.evil "脏UTF8" in () out str`, "go.test.bad_utf8", "[BRIDGE_INVALID_UTF8]"},
		{"bridge返回空指针nil", `bridge b.evil "空指针" in () out int`, "go.test.nil_val", "[BRIDGE_CONTRACT_VIOLATION]"},
		{"bridge返回64位整数溢出", `bridge b.evil "超64位" in () out int`, "go.test.overflow_int", "[BRIDGE_INT64_OVERFLOW]"},
		{"bridge返回伪造句柄标签", `bridge b.evil "假句柄" in () out b.Box`, "go.test.bad_handle", "[BRIDGE_INVALID_HANDLE]"},
		{"非可失败bridge触发宿主panic", `bridge b.evil "炸服" in () out int`, "go.test.panic", "[BRIDGE_CONTRACT_VIOLATION]"},
	}

	for _, tc := range runtimeGuardCases {
		t.Run("门口安检_"+tc.name, func(t *testing.T) {
			root := makeTempProject(t, map[string]string{
				"dado.dado": fmt.Sprintf(`data dado.manifest "安检测试清单"
dado.Manifest {
  name: "guard",
  version: "0.1",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map { "go": map { "b.evil": %q } },
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}`, tc.sym),
				"src/b/box.dado":  `type b.Box "类型" { id: str }`,
				"src/b/evil.dado": tc.sig,
				"src/b/run_test.dado": `test b.run_test "调用违约bridge" {
  let _x = b.evil()
}`,
			})
			code, _, errOut := runCLI("--dir", root, "test")
			if code == 0 {
				t.Fatalf("期望门口安检拦下 %s，但测试竟然通过了", tc.wantCode)
			}
			if !strings.Contains(errOut, tc.wantCode) || !strings.Contains(errOut, "b.evil") {
				t.Fatalf("期望报错包含 %s 且点名 b.evil，实际输出:\n%s", tc.wantCode, errOut)
			}
		})
	}
}

func TestM3Audit7BugFixes(t *testing.T) {
	// 正例回归：
	// - Bug 3: json.decode[T!] 往返成功（ok / err）
	// - Bug 4: data 内纯 fn(...) 正常使用内置及用户 type defaults 的 = auto 转接头
	// - Bug 5: 内层 let ord = 123 遮蔽外层 = auto 参数时不崩溃（自动回退到 type 默认）；x: int = auto + 1 正常解析
	// - Bug 6: RFC 8259 JSON \b/\f/控制字符转义/UTF-16 代理对(\uD83D\uDE00)/拒绝前导零与 1./NaN 安全编码为 null
	// - Bug 7: dado.dado 支持静态常量表达式与 data 引用折叠
	posRoot := makeTempProject(t, map[string]string{
		"dado.dado": `data dado.manifest "静态表达式清单"
dado.Manifest {
  name: "m3-" + "audit",
  version: cfg.ver,
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map {
    "go": map {
      "ext.clock_now": "go.time." + "now_ms",
    },
  },
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}`,
		"src/cfg/ver.dado":       `data cfg.ver "版本号" "0.3.1"`,
		"src/ext/clock_now.dado": `bridge ext.clock_now "时钟" in () out int`,
		"src/svc/item.dado": `type svc.Item "带默认排序"
{
  v: int,
}
defaults {
  core.Ord: svc.item_ord,
}`,
		"src/svc/item_ord.dado": `data svc.item_ord "排序"
core.Ord[svc.Item] {
  cmp: fn(a: svc.Item, b: svc.Item) -> int {
    if a.v < b.v { -1 } else if a.v > b.v { 1 } else { 0 }
  },
}`,
		"src/svc/data_auto.dado": `data svc.data_auto "data内纯fn使用=auto"
fn(xs: list[svc.Item]) -> list[svc.Item] {
  list.sort(xs)
}`,
		"src/svc/shadow_auto.dado": `pack svc.shadow_auto "内层遮蔽ord不崩溃"
  in  (xs: list[int], ord: core.Ord[int] = auto)
  out list[int]
{
  let ord = 123
  let _use = ord
  list.sort(xs)
}`,
		"src/auto/val.dado": `data auto.val "以auto为领域的常量" 10`,
		"src/svc/default_expr.dado": `pack svc.default_expr "非auto默认表达式"
  in  (x: int = auto.val + 1)
  out int
{
  x
}`,
		"src/svc/audit_test.dado": `test svc.audit_test "验证 M3 审计 7 项正例回归"
{
  // Bug 3: json.decode[int!] 往返
  let r1: int! = ok(42)
  let r1_back = json.decode[int!](json.encode(r1))?
  assert.eq(actual: r1_back, expect: r1)
  let r2: int! = err(core.Fail { code: "E1", msg: "boom", cause: none })
  let r2_back = json.decode[int!](json.encode(r2))?
  assert.eq(actual: r2_back, expect: r2)

  // Bug 4: data 内纯 fn 使用 = auto
  let sorted_items = svc.data_auto(list { svc.Item { v: 3 }, svc.Item { v: 1 } })
  assert.eq(actual: list.at(items: sorted_items, at: 0).v, expect: 1)

  // Bug 5: 遮蔽 ord 不崩 + 非 auto 默认表达式
  let s_nums = svc.shadow_auto(list { 3, 1, 2 })
  assert.eq(actual: s_nums, expect: list { 1, 2, 3 })
  assert.eq(actual: svc.default_expr(), expect: 11)

  // Bug 6: RFC 8259 JSON 细节
  let emoji = json.decode[str]("\"\\uD83D\\uDE00\"")?
  assert.eq(actual: emoji, expect: "😀")
  let bf = json.decode[str]("\"\\b\\f\"")?
  assert.eq(actual: json.encode(bf), expect: "\"\\b\\f\"")
  let ctrl = str.from_code(1)?
  assert.eq(actual: json.encode(ctrl), expect: "\"\\u0001\"")
  assert.is_err(result: json.decode[int]("01"), code: "JSON_PARSE")
  assert.is_err(result: json.decode[int]("-01"), code: "JSON_PARSE")
  assert.is_err(result: json.decode[float]("1."), code: "JSON_PARSE")
  let inf = 1.0e308 * 10.0
  let nan_val = inf - inf
  assert.eq(actual: json.encode(inf), expect: "null")
  assert.eq(actual: json.encode(nan_val), expect: "null")

  // Bug 7: 静态折叠后的 bridge 正常调用
  let ts = ext.clock_now()
  assert.true(ts > 0)
}`,
	})

	code, out, errOut := runCLI("--dir", posRoot, "test")
	if code != 0 {
		t.Fatalf("M3 审计正例测试失败: out=%s\nerr=%s", out, errOut)
	}

	// 反例回归：
	negCases := []struct {
		name     string
		files    map[string]string
		wantCode string
	}{
		{
			name: "Bug4a_AliasTypeDef禁止挂defaults",
			files: map[string]string{
				"src/a/num.dado": `type a.Num "别名" int
defaults { core.Ord: int.ord }`,
			},
			wantCode: "[ALIAS_DEFAULTS_FORBIDDEN]",
		},
		{
			name: "Bug4b_defaults实现包禁止mut参数",
			files: map[string]string{
				"src/a/x.dado": `type a.X "类型" { v: int }
defaults { core.Ord: a.x_ord }`,
				"src/a/x_ord.dado": `pack a.x_ord "带mut参数" in (mut o: core.Ord[int] = auto) out core.Ord[a.X] {
  core.Ord[a.X] { cmp: fn(a: a.X, b: a.X) -> int { 0 } }
}`,
			},
			wantCode: "[INVALID_DEFAULT_IMPL]",
		},
		{
			name: "Bug5_app禁止声明=auto参数",
			files: map[string]string{
				"src/a/cli.dado": `app a.cli "非法app" in (ord: core.Ord[int] = auto) out int { 0 }`,
			},
			wantCode: "[APP_AUTO_FORBIDDEN]",
		},
		{
			name: "Bug7a_dado.dado禁止重绑定stdlib内置原语",
			files: map[string]string{
				"dado.dado": `data dado.manifest "非法重绑定"
dado.Manifest {
  name: "bad",
  version: "0.1",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map { "go": map { "int.to_str": "go.time.now_ms" } },
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}`,
				"src/a/nop.dado": `pack a.nop "占位" in () out int { 1 }`,
			},
			wantCode: "[BRIDGE_STDLIB_FORBIDDEN]",
		},
		{
			name: "Bug7b_嵌套泛型map键递归收集KeyParams",
			files: map[string]string{
				"src/a/maybe.dado": `type a.Maybe[T] "枚举" enum { Empty, One(T) }`,
				"src/z/mk.dado": `pack z.mk[U] "嵌套键" in (k: a.Maybe[U]) out map[a.Maybe[U], int] {
  map { k: 1 }
}`,
				"src/a/bad.dado": `pack a.bad "传float作嵌套键" in () out int {
  let m = z.mk(a.Maybe.One(1.5))
  map.len(m)
}`,
			},
			wantCode: "[INVALID_MAP_KEY]",
		},
		{
			name: "Bug7c_AssignStmt拦截带auto参数泛型包伪装第3阶",
			files: map[string]string{
				"src/a/sorter.dado": `type a.Sorter "第3阶" fn[T](list[T]) -> list[T]`,
				"src/a/id.dado":     `pack a.id[T] "恒等" in (xs: list[T]) out list[T] { xs }`,
				"src/a/bad.dado": `pack a.bad "赋值绕过" in () out int {
  let mut s: a.Sorter = a.id
  s = list.sort
  0
}`,
			},
			wantCode: "[AUTO_PARAM_RANK3_FORBIDDEN]",
		},
	}

	for _, tc := range negCases {
		t.Run(tc.name, func(t *testing.T) {
			root := makeTempProject(t, tc.files)
			code, _, errOut := runCLI("--dir", root, "check")
			if code == 0 {
				t.Fatalf("期望报错 %s，但 dado check 通过了", tc.wantCode)
			}
			if !strings.Contains(errOut, tc.wantCode) {
				t.Fatalf("期望错误码 %s，实际输出:\n%s", tc.wantCode, errOut)
			}
		})
	}
}

func TestM4ConcurrencyAndCLITools(t *testing.T) {
	// 1. M4 并发综合正例（在 -race 下运行）：
	// - 任务组退出无条件取消并等待全部子任务（零孤儿任务）
	// - 超时取消（TASK_TIMEOUT）
	// - task.all 一错即停自动取消慢兄弟任务
	// - task.settle 隔离 list.at 越界、整数溢出、除零与违约 bridge 硬中止
	// - sync.Box 多任务并发更新无竞态；业务 err 提交；硬中止自动解锁并回滚至进入前完好快照
	// - sync.Chan 阻塞收发、关闭排空与取消中断
	// - 作用域精准纯度（同名局部 sys 不误报）+ 覆盖默认参数不继承旧默认 bridge + assert.is_pure
	posRoot := makeTempProject(t, map[string]string{
		"dado.dado": `data dado.manifest "M4 并发与工具面测试清单"
dado.Manifest {
  name: "m4-suite",
  version: "0.4.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map {
    "go": map {
      "ext.bad_utf8": "go.test.bad_utf8",
    },
  },
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}`,
		"src/ext/bad_utf8.dado":  `bridge ext.bad_utf8 "返回非法UTF8触发门口安检硬中止" in () out str`,
		"src/svc/fixed_clock.dado": `pack svc.fixed_clock "固定时钟（纯计算）" in () out int { 1000 }`,
		"src/svc/calc_with_clock.dado": `pack svc.calc_with_clock "带默认外部时钟参数的计价包"
  in  (base: int, now_fn: fn() -> int = sys.clock_now)
  out int
{
  base + now_fn()
}`,
		"src/svc/pure_override.dado": `pack svc.pure_override "显式覆盖默认时钟参数，不继承 sys.clock_now 污染"
  in  (x: int)
  out int
{
  svc.calc_with_clock(base: x, now_fn: svc.fixed_clock)
}`,
		"src/svc/impure_default.dado": `pack svc.impure_default "未覆盖默认时钟参数，继承 sys.clock_now"
  in  (x: int)
  out int
{
  svc.calc_with_clock(x)
}`,
		"src/svc/shadow_sys.dado": `pack svc.shadow_sys "局部变量 sys 遮蔽全局领域，保持纯计算且不计入 callers"
  in  ()
  out int
{
  let sys = rec { clock_now: fn() -> int { 77 } }
  sys.clock_now()
}`,
		"src/svc/conc_test.dado": `test svc.conc_test "验证结构化并发、硬中止隔离、sync.Box 回滚、sync.Chan 与纯度守卫"
{
  // A. 作用域精准纯度与默认参数覆盖纯度守卫
  assert.is_pure(svc.fixed_clock)
  assert.is_pure(svc.pure_override)
  assert.is_pure(svc.shadow_sys)
  assert.eq(actual: svc.pure_override(5), expect: 1005)
  assert.eq(actual: svc.shadow_sys(), expect: 77)

  // B. 任务组包工头责任制：提前 ? 退出时无条件取消并等待慢子任务彻底收尾（绝不留孤儿任务）
  let cleanup = sync.box_new(false)
  let early = task.scope(fn(g: task.Group) -> int! {
    let _slow = task.spawn(group: g, work: fn() -> ()! {
      let r = task.sleep_ms(5000)
      sync.box_update(box: cleanup, f: fn(mut done: bool) -> () { done = true })
      r
    })
    task.sleep_ms(15)?
    err(core.Fail { code: "EARLY_STOP", msg: "主任务提前退出", cause: none })
  })
  assert.is_err(result: early, code: "EARLY_STOP")
  // task.scope 返回那一刻，慢子任务一定已被取消且完成收尾
  assert.true(sync.box_get(cleanup))

  // C. 超时取消：timeout_ms 触发 TASK_TIMEOUT
  let timed = task.scope(
    body: fn(g: task.Group) -> int! {
      let j = task.spawn(group: g, work: fn() -> int! {
        task.sleep_ms(5000)?
        ok(1)
      })
      task.await(j)
    },
    timeout_ms: 40,
  )
  assert.is_err(result: timed, code: "TASK_TIMEOUT")

  // D. task.all 一错即停：失败分支立刻叫停慢兄弟
  let sib_stopped = sync.box_new(false)
  let all_fail = task.all(list {
    fn() -> int! {
      let r = task.sleep_ms(5000)
      sync.box_update(box: sib_stopped, f: fn(mut v: bool) -> () { v = true })
      r?
      ok(1)
    },
    fn() -> int! {
      task.sleep_ms(15)?
      err(core.Fail { code: "BOOM", msg: "快速失败", cause: none })
    },
  })
  assert.is_err(result: all_fail, code: "BOOM")
  assert.true(sync.box_get(sib_stopped))

  // E. task.settle 隔离全部硬中止类型（越界、除零、整数溢出、违约 bridge）
  let settled = task.settle(list {
    fn() -> int! { ok(100) },
    fn() -> int! {
      let xs: list[int] = list {}
      ok(list.at(items: xs, at: 3))
    },
    fn() -> int! { ok(10 / 0) },
    fn() -> int! { ok(9223372036854775807 + 1) },
    fn() -> int! {
      let _s = ext.bad_utf8()
      ok(0)
    },
  })
  assert.eq(actual: list.len(settled), expect: 5)
  assert.is_ok(list.at(items: settled, at: 0))
  assert.eq(actual: list.at(items: settled, at: 0)?, expect: 100)
  assert.is_err(result: list.at(items: settled, at: 1), code: "TASK_ABORTED")
  assert.is_err(result: list.at(items: settled, at: 2), code: "TASK_ABORTED")
  assert.is_err(result: list.at(items: settled, at: 3), code: "TASK_ABORTED")
  assert.is_err(result: list.at(items: settled, at: 4), code: "TASK_ABORTED")

  // F. sync.Box 并发原子累加（-race 验证）+ 业务 err 提交 + 硬中止解锁并完整回滚
  let counter = sync.box_new(0)
  let _ = task.scope(fn(g: task.Group) -> ()! {
    let mut jobs: list[task.Job[()]] = list {}
    let mut k = 0
    while k < 8 {
      let j = task.spawn(group: g, work: fn() -> ()! {
        let mut t = 0
        while t < 25 {
          sync.box_update(box: counter, f: fn(mut n: int) -> () { n = n + 1 })
          t = t + 1
        }
        ok(())
      })
      list.push(mut items: jobs, val: j)
      k = k + 1
    }
    for j in jobs {
      task.await(j)?
    }
    ok(())
  })?
  assert.eq(actual: sync.box_get(counter), expect: 200)

  // 业务 err 提交修改
  let biz_err: int! = sync.box_update(
    box: counter,
    f: fn(mut n: int) -> int! {
      n = n + 5
      err(core.Fail { code: "BIZ", msg: "业务返回错误但保留已改值", cause: none })
    },
  )
  assert.is_err(result: biz_err, code: "BIZ")
  assert.eq(actual: sync.box_get(counter), expect: 205)

  // 硬中止（越界）自动解锁并回滚至 205
  let abort_res = task.scope(fn(g: task.Group) -> int! {
    let j = task.spawn(group: g, work: fn() -> int! {
      sync.box_update(
        box: counter,
        f: fn(mut n: int) -> int! {
          n = 999999
          let emp: list[int] = list {}
          ok(list.at(items: emp, at: 0))
        },
      )
    })
    task.await(j)
  })
  assert.is_err(result: abort_res, code: "TASK_ABORTED")
  assert.eq(actual: sync.box_get(counter), expect: 205)
  // 确认锁已释放，后续更新正常执行
  sync.box_update(box: counter, f: fn(mut n: int) -> () { n = n + 1 })
  assert.eq(actual: sync.box_get(counter), expect: 206)

  // G. sync.Chan 阻塞取消响应
  let blocked_ch = sync.chan_new[int](0)
  let recv_timeout = task.scope(
    body: fn(g: task.Group) -> int?! {
      let j = task.spawn(group: g, work: fn() -> int?! {
        sync.chan_recv(blocked_ch)
      })
      task.await(j)
    },
    timeout_ms: 35,
  )
  assert.is_err(result: recv_timeout, code: "TASK_TIMEOUT")
}`,
	})

	code, out, errOut := runCLI("--dir", posRoot, "test")
	if code != 0 {
		t.Fatalf("M4 并发与纯度正例测试失败: out=%s\nerr=%s", out, errOut)
	}

	// 验证作用域精准 callers：svc.shadow_sys 不应出现在 sys.clock_now 的调用方中
	code, callOut, errOut := runCLI("--dir", posRoot, "callers", "sys.clock_now")
	if code != 0 {
		t.Fatalf("callers sys.clock_now 失败: %s", errOut)
	}
	if strings.Contains(callOut, "svc.shadow_sys") {
		t.Fatalf("作用域精准 callers 不应把局部变量遮蔽的 svc.shadow_sys 算作 sys.clock_now 调用方:\n%s", callOut)
	}
	if !strings.Contains(callOut, "svc.calc_with_clock") {
		t.Fatalf("callers sys.clock_now 应包含 svc.calc_with_clock:\n%s", callOut)
	}

	// 验证 dado find 空格分词、--in / --out、热度排序、--limit / --page 与 --data / --json
	code, findMulti, errOut := runCLI("--dir", posRoot, "find", "时钟 覆盖")
	if code != 0 || !strings.Contains(findMulti, "svc.pure_override") || strings.Contains(findMulti, "svc.fixed_clock") {
		t.Fatalf("空格分词 find 应精准命中 svc.pure_override, out=%s err=%s", findMulti, errOut)
	}
	code, findInOut, errOut := runCLI("--dir", posRoot, "find", "--in", "int", "--out", "int", "--limit", "2", "--page", "1")
	if code != 0 || !strings.Contains(findInOut, "第 1/") || !strings.Contains(findInOut, "被调 ") {
		t.Fatalf("find --in/--out/--limit/--page 输出异常: out=%s err=%s", findInOut, errOut)
	}
	code, findData, errOut := runCLI("--dir", posRoot, "find", "svc.", "--data")
	if code != 0 || !strings.HasPrefix(strings.TrimSpace(findData), "rec { total:") || !strings.Contains(findData, "svc.pure_override") {
		t.Fatalf("find --data 输出应为 Dado 原生 DDON 格式: out=%s err=%s", findData, errOut)
	}
	code, checkData, errOut := runCLI("--dir", posRoot, "check", "--data")
	if code != 0 || !strings.Contains(checkData, "ok: true") {
		t.Fatalf("check --data 输出异常: out=%s err=%s", checkData, errOut)
	}
	code, testData, errOut := runCLI("--dir", posRoot, "test", "--data")
	if code != 0 || !strings.Contains(testData, "passed: 1") {
		t.Fatalf("test --data 输出异常: out=%s err=%s", testData, errOut)
	}
	code, callersJSON, errOut := runCLI("--dir", posRoot, "callers", "sys.clock_now", "--json")
	if code != 0 || !strings.Contains(callersJSON, `"target": "sys.clock_now"`) {
		t.Fatalf("callers --json 输出异常: out=%s err=%s", callersJSON, errOut)
	}

	// 2. 验证 assert.is_pure 对不纯包（直接/默认参数涉及外部 bridge）测试红灯失败
	impureTestRoot := makeTempProject(t, map[string]string{
		"dado.dado": `data dado.manifest "清单"
dado.Manifest {
  name: "impure",
  version: "0.1",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}`,
		"src/svc/calc.dado":      `pack svc.calc "带默认时钟" in (x: int, now: fn() -> int = sys.clock_now) out int { x + now() }`,
		"src/svc/use_def.dado":   `pack svc.use_def "使用默认时钟" in (x: int) out int { svc.calc(x) }`,
		"src/svc/fail_test.dado": `test svc.fail_test "不纯包应断言失败" { assert.is_pure(svc.use_def) }`,
	})
	code, _, errOut = runCLI("--dir", impureTestRoot, "test")
	if code == 0 || !strings.Contains(errOut, "assert.is_pure") || !strings.Contains(errOut, "sys.clock_now") {
		t.Fatalf("assert.is_pure 应对涉及 sys.clock_now 的包红灯失败, code=%d err=%s", code, errOut)
	}

	// 3. 验证局部编译/语法报错时，dado find 与 dado callers 降级照常工作不罢工
	brokenRoot := makeTempProject(t, map[string]string{
		"src/good/add.dado": `pack good.add "正常加法包" in (a: int, b: int) out int { a + b }`,
		"src/good/use.dado": `pack good.use "调用正常加法包" in () out int { good.add(a: 1, b: 2) }`,
		"src/bad/broken.dado": `pack bad.broken "故意写坏语法与类型" in (x: int) out int {
  let y: str = 123
  {{{
}`,
	})
	code, _, _ = runCLI("--dir", brokenRoot, "check")
	if code == 0 {
		t.Fatalf("故意写坏文件的项目 check 必须失败")
	}
	code, degFind, degFindErr := runCLI("--dir", brokenRoot, "find", "good.add", "--data")
	if code != 0 || !strings.Contains(degFind, "good.add") || !strings.Contains(degFind, "degraded: true") {
		t.Fatalf("局部报错时 dado find 应降级照常返回 good.add, code=%d out=%s err=%s", code, degFind, degFindErr)
	}
	code, degCallers, degCallersErr := runCLI("--dir", brokenRoot, "callers", "good.add", "--data")
	if code != 0 || !strings.Contains(degCallers, "good.use") || !strings.Contains(degCallers, "degraded: true") {
		t.Fatalf("局部报错时 dado callers 应降级照常返回 good.use, code=%d out=%s err=%s", code, degCallers, degCallersErr)
	}

	// 4. 句柄静态禁区反例（禁止 == / map 键 / 自动合成 core.Codec）与 assert.is_pure 仅限 test
	negCases := []struct {
		name     string
		files    map[string]string
		wantCode string
	}{
		{
			name: "句柄sync.Box禁止做相等比较",
			files: map[string]string{
				"src/h/bad.dado": `pack h.bad "比较句柄" in () out bool {
  let a = sync.box_new(1)
  let b = sync.box_new(1)
  a == b
}`,
			},
			wantCode: "[NOT_EQUATABLE]",
		},
		{
			name: "句柄sync.Chan禁止作map键",
			files: map[string]string{
				"src/h/bad.dado": `pack h.bad "句柄作键" in () out int {
  let c = sync.chan_new[int](1)
  let m = map { c: 1 }
  map.len(m)
}`,
			},
			wantCode: "[INVALID_MAP_KEY]",
		},
		{
			name: "句柄sync.Box禁止自动合成core.Codec",
			files: map[string]string{
				"src/h/wrap.dado": `type h.Wrap "夹带句柄" { b: sync.Box[int] }`,
				"src/h/bad.dado":  `pack h.bad "序列化句柄" in (w: h.Wrap) out str { json.encode(w) }`,
			},
			wantCode: "[CODEC_FORBIDDEN_HANDLE]",
		},
		{
			name: "assert.is_pure禁止在pack中使用",
			files: map[string]string{
				"src/h/bad.dado": `pack h.bad "非test用is_pure" in () out () { assert.is_pure(int.to_str) }`,
			},
			wantCode: "[ASSERT_OUTSIDE_TEST]",
		},
	}

	for _, tc := range negCases {
		t.Run(tc.name, func(t *testing.T) {
			root := makeTempProject(t, tc.files)
			code, _, errOut := runCLI("--dir", root, "check")
			if code == 0 {
				t.Fatalf("期望报错 %s，但 dado check 通过了", tc.wantCode)
			}
			if !strings.Contains(errOut, tc.wantCode) {
				t.Fatalf("期望错误码 %s，实际输出:\n%s", tc.wantCode, errOut)
			}
		})
	}
}

func TestM4AuditFinalClosureFixes(t *testing.T) {
	// 1. 残缺语法下 dado check / find / callers 绝不空指针 panic 且正常降级
	t.Run("残缺语法不panic且降级工作", func(t *testing.T) {
		root := makeTempProject(t, map[string]string{
			"src/good/add.dado": `pack good.add "正常加法" in (a: int, b: int) out int { a + b }`,
			"src/good/use.dado": `pack good.use "调用加法" in () out int { good.add(a: 1, b: 2) }`,
			"src/bad/broken1.dado": `pack bad.broken1 "缺右侧表达式" in () out int {
  let y: int = }
  1
}`,
			"src/bad/broken2.dado": `pack bad.broken2 "缺实参与条件" in () out int {
  let _ = good.add(a: )
  if { 1 }
  while { 1 }
  for x in { 1 }
  0
}`,
		})
		code, _, _ := runCLI("--dir", root, "check")
		if code == 0 {
			t.Fatalf("残缺语法项目 dado check 应返回非 0")
		}
		code, findOut, findErr := runCLI("--dir", root, "find", "good.add", "--data")
		if code != 0 || !strings.Contains(findOut, "good.add") || !strings.Contains(findOut, "degraded: true") {
			t.Fatalf("残缺语法下 dado find 应降级返回 good.add, code=%d out=%s err=%s", code, findOut, findErr)
		}
		code, callersOut, callersErr := runCLI("--dir", root, "callers", "good.add", "--data")
		if code != 0 || !strings.Contains(callersOut, "good.use") || !strings.Contains(callersOut, "degraded: true") {
			t.Fatalf("残缺语法下 dado callers 应降级返回 good.use, code=%d out=%s err=%s", code, callersOut, callersErr)
		}
	})

	// 2 & 3 & 4 & 8: 运行时并发安全、防孤儿、chan_send/chan_close 竞态压测、未 await 子任务错误不静默吞错、str.join 与 ddon 拆包验证
	t.Run("并发封箱修复与纯Dado标准库回归", func(t *testing.T) {
		root := makeTempProject(t, map[string]string{
			"src/cc/item.dado": `type cc.Item "测试数据结构" enum {
  Empty,
  Num(int),
  Detail { name: str, raw: bytes.Bytes, tags: list[str], extra: map[int, str] },
}`,
			"src/cc/closure_test.dado": `test cc.closure_test "验证逃逸group防孤儿、chan竞态、未await硬中止传播、str.join与ddon拆包" {
  // (A) 逃逸 task.Group 句柄：退出 scope 后再 spawn 必须直接返回 TASK_CANCELLED 且不执行 work
  let saved = sync.box_new[task.Group?](none)
  let ran_orphan = sync.box_new(false)
  let r_escape = task.scope(body: fn(g: task.Group) -> ()! {
    sync.box_update(box: saved, f: fn(mut cur: task.Group?) -> () {
      cur = some(g)
    })
    ok(())
  })
  assert.is_ok(r_escape)
  match sync.box_get(saved) {
    some(let dead_g) => {
      let j = task.spawn(group: dead_g, work: fn() -> int! {
        sync.box_update(box: ran_orphan, f: fn(mut v: bool) -> () { v = true })
        ok(999)
      })
      let res = task.await(j)
      match res {
        err(let f) => assert.eq(actual: f.code, expect: "TASK_CANCELLED"),
        ok(_)      => assert.fail("向已关闭 task.Group spawn 不应成功"),
      }
      assert.eq(actual: sync.box_get(ran_orphan), expect: false)
    },
    none => assert.fail("应已保存 group 句柄"),
  }

  // (B) sync.chan_send 与 sync.chan_close 并发压测（验证 -race 零竞态 + 缓冲排空）
  let ch = sync.chan_new[int](1)
  let r_race = task.scope(body: fn(g: task.Group) -> ()! {
    let mut jobs: list[task.Job[int]] = list {}
    let mut s = 0
    while s < 6 {
      let idx = s
      let j = task.spawn(group: g, work: fn() -> int! {
        let mut k = 0
        let mut sent = 0
        while k < 20 {
          match sync.chan_send(ch: ch, val: idx * 100 + k) {
            ok(_)      => { sent = sent + 1 },
            err(let f) => {
              assert.eq(actual: f.code, expect: "CHAN_CLOSED")
              break
            },
          }
          k = k + 1
        }
        ok(sent)
      })
      list.push(mut items: jobs, val: j)
      s = s + 1
    }
    let recv_job = task.spawn(group: g, work: fn() -> int! {
      let mut got = 0
      while true {
        match sync.chan_recv(ch)? {
          some(_) => { got = got + 1 },
          none    => break,
        }
      }
      ok(got)
    })
    let closer = task.spawn(group: g, work: fn() -> ()! {
      let _ = task.sleep_ms(10)?
      sync.chan_close(ch)
      ok(())
    })
    let mut total_sent = 0
    for j in jobs {
      let n = task.await(j)?
      total_sent = total_sent + n
    }
    let _ = task.await(closer)?
    let total_got = task.await(recv_job)?
    assert.eq(actual: total_got, expect: total_sent)
    ok(())
  })
  assert.is_ok(r_race)

  // (C1) 未 await 子任务触发硬中止：scope 绝不静默吞错
  let r_unobs_abort = task.scope(body: fn(g: task.Group) -> int! {
    let _ = task.spawn(group: g, work: fn() -> int! {
      let xs = list { 1 }
      ok(list.at(items: xs, at: 99))
    })
    let _ = task.sleep_ms(20)?
    ok(42)
  })
  match r_unobs_abort {
    err(let f) => assert.eq(actual: f.code, expect: "TASK_ABORTED"),
    ok(_)      => assert.fail("未 await 子任务硬中止不应被 scope 静默吞掉"),
  }

  // (C2) 未 await 的 fail_fast 子任务主动返回业务错误：scope 绝不静默吞错
  let r_unobs_ff = task.scope(body: fn(g: task.Group) -> int! {
    let _ = task.spawn(group: g, fail_fast: true, work: fn() -> int! {
      err(core.Fail { code: "CHILD_BOOM", msg: "boom", cause: none })
    })
    match task.sleep_ms(5) {
      ok(_)  => (),
      err(_) => (),
    }
    ok(42)
  })
  match r_unobs_ff {
    err(let f) => assert.eq(actual: f.code, expect: "CHILD_BOOM"),
    ok(_)      => assert.fail("未 await 的 fail_fast 业务错误不应被 scope 静默吞掉"),
  }

  // (C3) 正常退出取消正在休眠的后台 fail_fast 子任务，不误报错误
  let r_clean_exit = task.scope(body: fn(g: task.Group) -> int! {
    let _ = task.spawn(group: g, fail_fast: true, work: fn() -> int! {
      let _ = task.sleep_ms(5000)?
      ok(1)
    })
    ok(77)
  })
  match r_clean_exit {
    ok(let v) => assert.eq(actual: v, expect: 77),
    err(let f) => assert.fail("正常退出取消后台休眠子任务不应报错: " + f.code),
  }

  // (C4) task.settle 全部 await 后行为不变（已观测硬中止不导致外层 scope 失败）
  let settled = task.settle(list {
    fn() -> int! {
      let xs = list { 1 }
      ok(list.at(items: xs, at: 10))
    },
    fn() -> int! { ok(88) },
  })
  assert.eq(actual: list.len(settled), expect: 2)
  assert.is_err(result: list.at(items: settled, at: 0), code: "TASK_ABORTED")
  assert.is_ok(list.at(items: settled, at: 1))

  // (D) 纯 Dado str.join + 拆分后的 ddon/json 编解码往返验证
  assert.eq(actual: str.join(items: list[str] {}, sep: ","), expect: "")
  assert.eq(actual: str.join(items: list { "a" }, sep: ","), expect: "a")
  assert.eq(actual: str.join(items: list { "a", "b", "c" }, sep: " | "), expect: "a | b | c")

  let sample = cc.Item.Detail {
    name: "hello\nworld",
    raw: bytes.from_list(list { 1, 2, 255 })?,
    tags: list { "x", "y" },
    extra: map { 1: "one", 2: "two" },
  }
  let dd = ddon.encode(sample)
  let sample2 = ddon.decode[cc.Item](dd)?
  assert.eq(actual: sample2, expect: sample)

  let js = json.encode(cc.Item.Num(123))
  let num2 = json.decode[cc.Item](js)?
  assert.eq(actual: num2, expect: cc.Item.Num(123))

  let empty_dd = ddon.decode[cc.Item](".Empty")?
  assert.eq(actual: empty_dd, expect: cc.Item.Empty)
}`,
		})
		code, out, errOut := runCLI("--dir", root, "test", "--data")
		if code != 0 {
			t.Fatalf("封箱并发与标准库测试失败: code=%d\nout=%s\nerr=%s", code, out, errOut)
		}
		// Item 7c: test --data 必须统一包含 diagnostics 字段
		if !strings.Contains(out, "diagnostics: list {}") {
			t.Fatalf("dado test --data 成功时应包含 diagnostics: list {}，实际:\n%s", out)
		}
		// 验证 stdlib 并发原语纯度标记不再误标 [纯计算]，纯计算小包仍标 [纯计算]
		for _, impure := range []string{"task.sleep_ms", "sync.box_new", "sync.chan_send", "task.scope", "task.spawn", "task.all"} {
			c2, fOut, _ := runCLI("--dir", root, "find", impure)
			if c2 != 0 || !strings.Contains(fOut, "[涉及:") {
				t.Fatalf("%s 应标记为 [涉及: ...] 而非纯计算，实际:\n%s", impure, fOut)
			}
		}
		for _, pure := range []string{"str.join", "ddon.parse_fields", "ddon.parse_variant", "ddon.parse_list", "ddon.parse_bytes", "ddon.parse_map", "list.len"} {
			c2, fOut, _ := runCLI("--dir", root, "find", pure)
			if c2 != 0 || !strings.Contains(fOut, "[纯计算]") {
				t.Fatalf("%s 应标记为 [纯计算]，实际:\n%s", pure, fOut)
			}
		}
	})

	// 5 & 7: 泛型约束 2 处漏网 + assert.is_pure 禁止作为普通值引用
	t.Run("泛型约束漏网与assert.is_pure值引用拦截", func(t *testing.T) {
		cases := []struct {
			name     string
			files    map[string]string
			wantCode string
		}{
			{
				name: "KeyParams递归传递f[U]调g[Maybe[U]]传float",
				files: map[string]string{
					"src/a/maybe.dado": `type a.Maybe[T] "可选" enum { None, Some(T) }`,
					"src/a/g.dado":     `pack a.g[K] "建map" in (k: K) out int { map.len(map { k: 1 }) }`,
					"src/a/f.dado":     `pack a.f[U] "包装转发" in (u: U) out int { a.g(a.Maybe.Some(u)) }`,
					"src/a/use.dado":   `pack a.use "传float" in () out int { a.f(1.5) }`,
				},
				wantCode: "[INVALID_MAP_KEY]",
			},
			{
				name: "泛型变体无标注调用校验返回类型约束",
				files: map[string]string{
					"src/a/bad.dado": `type a.Bad[T] "非法键" enum { Tag(T), M(map[T, int]) }`,
					"src/a/use.dado": `pack a.use "无标注变体" in () out int {
  let _ = a.Bad.Tag(1.5)
  0
}`,
				},
				wantCode: "[INVALID_MAP_KEY]",
			},
			{
				name: "assert.is_pure禁止作为一等函数值引用",
				files: map[string]string{
					"src/a/p_test.dado": `test a.p_test "值引用is_pure" {
  let f: fn(int) -> () = assert.is_pure
  f(1)
}`,
				},
				wantCode: "[INVALID_ASSERT_IS_PURE]",
			},
		}
		for _, tc := range cases {
			t.Run(tc.name, func(t *testing.T) {
				root := makeTempProject(t, tc.files)
				code, _, errOut := runCLI("--dir", root, "check")
				if code == 0 {
					t.Fatalf("期望报错 %s，但 dado check 通过了", tc.wantCode)
				}
				if !strings.Contains(errOut, tc.wantCode) {
					t.Fatalf("期望错误码 %s，实际:\n%s", tc.wantCode, errOut)
				}
			})
		}
	})

	// 6 & 7a: 递归包带默认 bridge 参数不得绕过 assert.is_pure；task/sync 原语也不得通过 assert.is_pure
	t.Run("递归默认bridge与并发原语纯度守卫", func(t *testing.T) {
		baseFiles := map[string]string{
			"dado.dado": `data dado.manifest "测试清单" dado.Manifest {
  name: "pure_rec",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}`,
			"src/p/rec_leak.dado": `pack p.rec_leak "自调用漏传默认bridge"
  in  (n: int, now: int = sys.clock_now())
  out int
{
  if n <= 0 { ret now }
  p.rec_leak(n - 1)
}`,
			"src/p/caller_leak.dado": `pack p.caller_leak "顶层覆盖但内部递归未覆盖" in () out int {
  p.rec_leak(n: 2, now: 100)
}`,
			"src/p/rec_clean.dado": `pack p.rec_clean "自调用显式透传now"
  in  (n: int, now: int = sys.clock_now())
  out int
{
  if n <= 0 { ret now }
  p.rec_clean(n: n - 1, now: now)
}`,
			"src/p/caller_clean.dado": `pack p.caller_clean "全链路覆盖为纯计算" in () out int {
  p.rec_clean(n: 2, now: 100)
}`,
		}

		// 1. 干净透传的递归调用应通过 assert.is_pure
		cleanFiles := make(map[string]string)
		for k, v := range baseFiles {
			cleanFiles[k] = v
		}
		cleanFiles["src/p/ok_test.dado"] = `test p.ok_test "全链路纯计算通过" {
  assert.is_pure(p.caller_clean)
}`
		rootClean := makeTempProject(t, cleanFiles)
		code, out, errOut := runCLI("--dir", rootClean, "test")
		if code != 0 {
			t.Fatalf("全链路覆盖默认参数的递归调用应为纯计算, code=%d out=%s err=%s", code, out, errOut)
		}

		// 2. 递归自调用漏传 now 的包不得通过 assert.is_pure
		leakFiles := make(map[string]string)
		for k, v := range baseFiles {
			leakFiles[k] = v
		}
		leakFiles["src/p/leak_test.dado"] = `test p.leak_test "递归漏传默认bridge应红灯" {
  assert.is_pure(p.caller_leak)
}`
		rootLeak := makeTempProject(t, leakFiles)
		code, _, errOut = runCLI("--dir", rootLeak, "test")
		if code == 0 || !strings.Contains(errOut, "sys.clock_now") {
			t.Fatalf("递归漏传默认 bridge 应导致 assert.is_pure 红灯并点名 sys.clock_now, code=%d err=%s", code, errOut)
		}

		// 3. task.sleep_ms 也不得通过 assert.is_pure
		sleepFiles := map[string]string{
			"src/p/s_test.dado": `test p.s_test "sleep_ms不纯" { assert.is_pure(task.sleep_ms) }`,
		}
		rootSleep := makeTempProject(t, sleepFiles)
		code, _, errOut = runCLI("--dir", rootSleep, "test")
		if code == 0 || !strings.Contains(errOut, "task.sleep_ms") {
			t.Fatalf("task.sleep_ms 应导致 assert.is_pure 红灯, code=%d err=%s", code, errOut)
		}
	})

	// 7c: ddonQuote RFC 8259 转义端到端验证（控制字符与中文在 --data 输出中符合 RFC 8259 且可被纯 Dado ddon.decode_node 解析）
	t.Run("ddonQuote符合RFC8259转义", func(t *testing.T) {
		root := makeTempProject(t, map[string]string{
			"src/q/esc_test.dado": `test q.esc_test "中文\t引号\"斜杠\\" {
  let msg = "err" + str.from_code(1)? + str.from_code(8)? + str.from_code(12)? + "\n尾"
  assert.fail(msg)
}
`,
		})
		code, dataOut, _ := runCLI("--dir", root, "test", "--data")
		if code == 0 {
			t.Fatalf("期望 test 失败以检查 error 字段转义")
		}
		if !strings.Contains(dataOut, "diagnostics: list {}") {
			t.Fatalf("test --data 应包含 diagnostics: list {}，实际:\n%s", dataOut)
		}
		if !strings.Contains(dataOut, `\u0001\b\f\n尾`) || !strings.Contains(dataOut, `中文\t引号\"斜杠\\`) {
			t.Fatalf("ddonQuote 输出不符合 RFC 8259 转义，实际:\n%s", dataOut)
		}
	})
}

func TestM5StdlibConventionsAndToolchain(t *testing.T) {
	// 1. 纯 Dado 新标准库全套功能 + 统一参数名 + 越界语义 + MinInt64 解析器折叠 + core.debug_str 脱敏确定性
	t.Run("M5标准库全套与MinInt64及debug_str", func(t *testing.T) {
		root := makeTempProject(t, map[string]string{
			"src/sec/vault.dado": `sealed type sec.Vault "封存秘密" { pin: str }`,
			"src/sec/make.dado":  `pack sec.make "构造封存秘密" in (p: str) out sec.Vault { sec.Vault { pin: p } }`,
			"src/m5/int_fn.dado": `type m5.IntFn "整数一元函数" fn(int) -> int`,
			"src/m5/min_const.dado": `data m5.min_const "64位最小有符号整数常量"
-9223372036854775808`,
			"src/m5/all_test.dado": `test m5.all_test "M5 标准库、越界语义、core.debug_str 与 MinInt64 全量测试" {
  // 1. core.fail & core.fail_wrap
  let f1 = core.fail(code: "E1", msg: "root")
  assert.eq(actual: f1.code, expect: "E1")
  assert.is_none(f1.cause)
  let f2 = core.fail_wrap(code: "E2", msg: "wrap", cause: f1)
  assert.eq(actual: f2.code, expect: "E2")
  assert.is_some(f2.cause)

  // 2. str.is_* (严格 ASCII + 空串返回 false)
  assert.false(str.is_digit(""))
  assert.true(str.is_digit("0123456789"))
  assert.false(str.is_digit("12a"))
  assert.false(str.is_digit("٣"))
  assert.false(str.is_alpha(""))
  assert.true(str.is_alpha("abcXYZ"))
  assert.false(str.is_alpha("abc1"))
  assert.false(str.is_alpha("中文"))
  assert.false(str.is_alnum(""))
  assert.true(str.is_alnum("Az09"))
  assert.false(str.is_alnum("a_1"))
  assert.false(str.is_ws(""))
  assert.true(str.is_ws(" \t\n\r"))
  assert.false(str.is_ws(" a"))

  // 3. str.starts_with / ends_with / split / replace
  assert.true(str.starts_with(text: "hello world", prefix: "hello"))
  assert.true(str.starts_with(text: "hello", prefix: ""))
  assert.false(str.starts_with(text: "hi", prefix: "hello"))
  assert.true(str.ends_with(text: "hello world", suffix: "world"))
  assert.true(str.ends_with(text: "hello", suffix: ""))
  assert.false(str.ends_with(text: "hi", suffix: "hello"))

  assert.eq(actual: str.split(text: "a,b,", sep: ","), expect: list { "a", "b", "" })
  assert.eq(actual: str.split(text: "a--b--c", sep: "--"), expect: list { "a", "b", "c" })
  assert.eq(actual: str.split(text: "ab中", sep: ""), expect: list { "a", "b", "中" })
  assert.eq(actual: str.split(text: "", sep: ""), expect: list[str] {})

  assert.eq(actual: str.replace(text: "a-b-c", old: "-", new: "::"), expect: "a::b::c")
  assert.eq(actual: str.replace(text: "aaa", old: "aa", new: "X"), expect: "Xa")
  assert.eq(actual: str.replace(text: "keep", old: "", new: "X"), expect: "keep")

  // 4. list.set (直接返 ()) / list.try_set / str.slice_chars / str.try_slice_chars
  let mut xs = list { 10, 20, 30 }
  list.set(mut items: xs, at: 1, val: 99)
  assert.eq(actual: xs, expect: list { 10, 99, 30 })
  assert.is_ok(list.try_set(mut items: xs, at: 2, val: 88))
  assert.eq(actual: xs, expect: list { 10, 99, 88 })
  assert.is_err(result: list.try_set(mut items: xs, at: -1, val: 0), code: "OUT_OF_BOUNDS")
  assert.is_err(result: list.try_set(mut items: xs, at: 3, val: 0), code: "OUT_OF_BOUNDS")

  assert.eq(actual: str.slice_chars(text: "你好世界", start: 1, end: 3), expect: "好世")
  assert.eq(actual: str.try_slice_chars(text: "你好世界", start: 1, end: 3), expect: some("好世"))
  assert.is_none(str.try_slice_chars(text: "你好", start: -1, end: 1))
  assert.is_none(str.try_slice_chars(text: "你好", start: 2, end: 1))
  assert.is_none(str.try_slice_chars(text: "你好", start: 0, end: 5))

  // 硬中止边界隔离验证：list.set 越界 & str.slice_chars 越界/负下标/起止倒挂一律硬中止
  let aborts = task.settle(list {
    fn() -> int! {
      let mut a = list { 1 }
      list.set(mut items: a, at: 5, val: 2)
      ok(0)
    },
    fn() -> int! {
      let _ = str.slice_chars(text: "abc", start: -1, end: 2)
      ok(0)
    },
    fn() -> int! {
      let _ = str.slice_chars(text: "abc", start: 2, end: 1)
      ok(0)
    },
    fn() -> int! {
      let _ = str.slice_chars(text: "abc", start: 0, end: 9)
      ok(0)
    },
  })
  assert.is_err(result: list.at(items: aborts, at: 0), code: "TASK_ABORTED")
  assert.is_err(result: list.at(items: aborts, at: 1), code: "TASK_ABORTED")
  assert.is_err(result: list.at(items: aborts, at: 2), code: "TASK_ABORTED")
  assert.is_err(result: list.at(items: aborts, at: 3), code: "TASK_ABORTED")

  // 5. list.last / concat / fold / enumerate / zip / reverse
  assert.eq(actual: list.last(list { 1, 2, 3 }), expect: some(3))
  assert.is_none(list.last(list[int] {}))
  assert.eq(actual: list.concat(a: list { 1, 2 }, b: list { 3, 4 }), expect: list { 1, 2, 3, 4 })
  let sum = list.fold(items: list { 1, 2, 3, 4 }, init: 0, f: fn(acc: int, val: int) -> int { acc + val })
  assert.eq(actual: sum, expect: 10)
  assert.eq(actual: list.enumerate(list { "a", "b" }), expect: list { rec { at: 0, val: "a" }, rec { at: 1, val: "b" } })
  assert.eq(actual: list.zip(a: list { 1, 2, 3 }, b: list { "x", "y" }), expect: list { rec { left: 1, right: "x" }, rec { left: 2, right: "y" } })
  assert.eq(actual: list.reverse(list { 1, 2, 3 }), expect: list { 3, 2, 1 })

  // 6. assert.is_some / is_none 支持 fn 与句柄（无 EqParams 限制）+ assert.contains
  let box_h = sync.box_new(1)
  let opt_box: sync.Box[int]? = some(box_h)
  let no_fn: m5.IntFn? = none
  assert.is_some(opt_box)
  assert.is_none(no_fn)
  assert.contains(text: "hello dado v2", sub: "dado")

  // 7. core.debug_str 脱敏 sealed + 确定性句柄/函数展示（不泄密也不泄编号）
  let v = sec.make("TOP_SECRET_999")
  let dv = core.debug_str(v)
  assert.eq(actual: dv, expect: "sec.Vault (sealed)")
  assert.false(str.contains(text: dv, sub: "TOP_SECRET_999"))
  assert.eq(actual: core.debug_str(box_h), expect: "<handle sync.Box>")
  assert.eq(actual: core.debug_str(fn(x: int) -> int { x }), expect: "<fn>")
  assert.is_pure(core.debug_str)

  // 8. 解析器折叠 -9223372036854775808，不破坏 a-1，且运行时 -min_i 仍触发溢出
  let min_i = -9223372036854775808
  assert.eq(actual: min_i, expect: m5.min_const)
  assert.eq(actual: int.to_str(min_i), expect: "-9223372036854775808")
  let ten = 10
  assert.eq(actual: ten-1, expect: 9)
  let neg_res = task.settle(list {
    fn() -> int! { ok(-min_i) },
  })
  assert.is_err(result: list.at(items: neg_res, at: 0), code: "TASK_ABORTED")
}`,
		})
		code, out, errOut := runCLI("--dir", root, "test")
		if code != 0 {
			t.Fatalf("M5 标准库与基础回归测试失败: code=%d\nout=%s\nerr=%s", code, out, errOut)
		}
		// 校验所有新增纯 Dado 标准包均可被 dado find 搜到且标为 [纯计算]
		for _, name := range []string{
			"core.fail", "core.fail_wrap", "core.debug_str",
			"list.try_set", "str.try_slice_chars",
			"str.is_digit", "str.is_alpha", "str.is_alnum", "str.is_ws",
			"str.starts_with", "str.ends_with", "str.split", "str.replace",
			"list.last", "list.concat", "list.fold", "list.enumerate", "list.zip", "list.reverse",
		} {
			fc, fOut, _ := runCLI("--dir", root, "find", name)
			if fc != 0 || !strings.Contains(fOut, name) || !strings.Contains(fOut, "[纯计算") {
				t.Fatalf("新增标准包 %s 应被 dado find 搜到并标为 [纯计算]，实际:\n%s", name, fOut)
			}
		}
	})

	// 2. assert.fail 精准回溯至用户测试行号 + 打印 actual/expect + 并发安全 + dado test 过滤单跑
	t.Run("测试精准行号_值打印与前缀过滤单跑", func(t *testing.T) {
		root := makeTempProject(t, map[string]string{
			"src/t/fail_direct_test.dado": `test t.fail_direct_test "直接断言失败定位精确行号" {
  let a = 1 + 2
  assert.eq(actual: a, expect: 42)
}`,
			"src/t/fail_helper_test.dado": `test t.fail_helper_test "经闭包辅助断言失败定位最深非stdlib帧" {
  let check_val = fn(n: int) -> () {
    assert.eq(actual: n, expect: 99)
  }
  check_val(7)
}`,
			"src/t/pass_test.dado": `test t.pass_test "通过测试" {
  assert.eq(actual: 1, expect: 1)
}`,
			"src/other/pass_test.dado": `test other.pass_test "另一领域测试" {
  assert.true(true)
}`,
		})
		// 1) 单跑指定失败测试：必须报 src/t/fail_direct_test.dado:3 且打印 actual = 3 / expect = 42
		code, _, errOut := runCLI("--dir", root, "test", "t.fail_direct_test")
		if code == 0 {
			t.Fatalf("t.fail_direct_test 应失败")
		}
		if !strings.Contains(errOut, "src/t/fail_direct_test.dado:3") || !strings.Contains(errOut, "actual = 3") || !strings.Contains(errOut, "expect = 42") {
			t.Fatalf("assert.eq 失败应精确报告用户测试行号与实际/期望值，实际:\n%s", errOut)
		}
		if strings.Contains(errOut, "stdlib/src/assert/eq.dado") {
			t.Fatalf("报错不应停在 stdlib/src/assert/eq.dado，实际:\n%s", errOut)
		}

		// 2) 单跑闭包辅助失败测试：应定位到最深非 stdlib 帧 src/t/fail_helper_test.dado:3
		code, _, errOut = runCLI("--dir", root, "test", "t.fail_helper_test")
		if code == 0 || !strings.Contains(errOut, "src/t/fail_helper_test.dado:3") || !strings.Contains(errOut, "actual = 7") {
			t.Fatalf("经闭包辅助断言失败应定位到 src/t/fail_helper_test.dado:3，实际:\n%s", errOut)
		}

		// 3) 按前缀过滤单跑 other. 仅跑 1 个且全通过
		code, out, errOut := runCLI("--dir", root, "test", "other.")
		if code != 0 || !strings.Contains(out, "other.pass_test") || !strings.Contains(out, "共 1 个") {
			t.Fatalf("按前缀 other. 过滤单跑失败: code=%d out=%s err=%s", code, out, errOut)
		}

		// 4) 过滤不命中任何测试时必须返回非 0 报错
		code, _, errOut = runCLI("--dir", root, "test", "no_such_prefix.")
		if code == 0 || !strings.Contains(errOut, "未匹配到") {
			t.Fatalf("未匹配测试过滤应返回非 0 报错: code=%d err=%s", code, errOut)
		}
	})

	// 3. dado find 默认隐藏 test + 热度排除 test + --kind test + --in/--out 空白归一化 + NAMED_ARG 形参名提示 + 降级错误数对齐
	t.Run("find热度排纯_签名归一化_具名提示与降级计数对齐", func(t *testing.T) {
		root := makeTempProject(t, map[string]string{
			"src/e/err.dado": `type e.Err "领域错误" enum { Bad }`,
			"src/e/work.dado": `pack e.work "业务函数"
  in  (cfg: map[str, int], n: int)
  out int ! e.Err
{
  ok(map.len(cfg) + n)
}`,
			"src/e/work_test.dado": `test e.work_test "只被测试调用不应污染业务热度" {
  assert.is_pure(e.work)
  let r = e.work(cfg: map { "a": 1 }, n: 2)
  assert.is_ok(r)
}`,
		})
		// 默认 find 隐藏 test，且 e.work 业务被调次数为 0（排除 test 与 assert.is_pure）
		code, out, _ := runCLI("--dir", root, "find", "e.work")
		if code != 0 || strings.Contains(out, "e.work_test") {
			t.Fatalf("默认 dado find 应隐藏 test，实际:\n%s", out)
		}
		if !strings.Contains(out, "[被调 0 次]") {
			t.Fatalf("只被 test 调用的包在 dado find 中应为 [被调 0 次]，实际:\n%s", out)
		}
		// 显式 --kind test 只搜 test
		code, out, _ = runCLI("--dir", root, "find", "--kind", "test", "e.work")
		if code != 0 || !strings.Contains(out, "e.work_test") || strings.Contains(out, "pack        e.work ") {
			t.Fatalf("dado find --kind test 应只返回 test，实际:\n%s", out)
		}
		// dado callers 仍照常列出 test
		code, out, _ = runCLI("--dir", root, "callers", "e.work")
		if code != 0 || !strings.Contains(out, "e.work_test") {
			t.Fatalf("dado callers 仍应列出 test 调用方，实际:\n%s", out)
		}
		// --in / --out 归一化空白（"map[str,int]" 与 "int!e.Err"）
		code, out, _ = runCLI("--dir", root, "find", "--in", "map[str,int]", "--out", "int!e.Err")
		if code != 0 || !strings.Contains(out, "e.work") {
			t.Fatalf("--in/--out 归一化空白应命中 e.work，实际:\n%s", out)
		}

		// [NAMED_ARG_REQUIRED] 应打印真实形参名
		badArgRoot := makeTempProject(t, map[string]string{
			"src/b/call.dado": `pack b.call "漏命名" in () out str? { str.char_at("abc", 0) }`,
		})
		code, _, errOut := runCLI("--dir", badArgRoot, "check", "--frozen")
		if code == 0 || !strings.Contains(errOut, "[NAMED_ARG_REQUIRED]") || !strings.Contains(errOut, "期望形参名: text, at") {
			t.Fatalf("[NAMED_ARG_REQUIRED] 应打印真实形参名 text, at，实际:\n%s", errOut)
		}

		// 旧参数名 index:/value: 被彻底移除（报 UNKNOWN_PARAM）
		oldParamRoot := makeTempProject(t, map[string]string{
			"src/b/old.dado": `pack b.old "旧参数名" in () out int { list.at(items: list { 1 }, index: 0) }`,
		})
		code, _, errOut = runCLI("--dir", oldParamRoot, "check")
		if code == 0 || !strings.Contains(errOut, "[UNKNOWN_PARAM]") {
			t.Fatalf("旧参数名 index: 应报 [UNKNOWN_PARAM]，实际:\n%s", errOut)
		}

		// 正数 9223372036854775808 仍报溢出
		overflowLitRoot := makeTempProject(t, map[string]string{
			"src/b/ov.dado": `pack b.ov "正溢出字面量" in () out int { 9223372036854775808 }`,
		})
		code, _, errOut = runCLI("--dir", overflowLitRoot, "check")
		if code == 0 || !strings.Contains(errOut, "超出 64 位有符号范围") {
			t.Fatalf("正数 9223372036854775808 应报 64 位溢出，实际:\n%s", errOut)
		}

		// 对齐 check 与 find 降级错误数口径
		brokenRoot := makeTempProject(t, map[string]string{
			"src/g/ok_fn.dado": `pack g.ok_fn "正常" in () out int { 1 }`,
			"src/g/bad.dado":   `pack g.bad "语法坏" in () out int { let y: int = }`,
		})
		_, checkData, _ := runCLI("--dir", brokenRoot, "check", "--json")
		var checkPayload struct {
			Diagnostics []string `json:"diagnostics"`
		}
		if err := json.Unmarshal([]byte(checkData), &checkPayload); err != nil {
			t.Fatalf("解析 check --json 失败: %v\n%s", err, checkData)
		}
		_, _, findWarn := runCLI("--dir", brokenRoot, "find", "g.ok_fn")
		wantWarn := fmt.Sprintf("项目存在 %d 处解析/校验错误", len(checkPayload.Diagnostics))
		if !strings.Contains(findWarn, wantWarn) {
			t.Fatalf("dado find 降级错误计数应与 check 对齐（期望包含 %q），实际 stderr:\n%s", wantWarn, findWarn)
		}
	})
}

func TestM5AuditFixes(t *testing.T) {
	t.Run("P1_StdlibCallbackAssertLineNumbersAndConcurrentRace", func(t *testing.T) {
		root := makeTempProject(t, map[string]string{
			"src/cb/map_fail_test.dado": `test cb.map_fail_test "list.map 闭包内断言行号" {
  let _ = list.map(items: list { 1 }, f: fn(x: int) -> int {
    let y = x + 1
    assert.eq(actual: y, expect: 99)
    y
  })
}`,
			"src/cb/box_fail_test.dado": `test cb.box_fail_test "sync.box_update 闭包内断言行号" {
  let b = sync.box_new(val: 10)
  let _ = sync.box_update(box: b, f: fn(mut cur: int) -> int {
    cur = cur + 1
    assert.eq(actual: cur, expect: 999)
    cur
  })
}`,
			"src/cb/scope_fail_test.dado": `test cb.scope_fail_test "task.scope 与 task.spawn 并发闭包内断言行号" {
  let r = task.scope(body: fn(g: task.Group) -> ()! {
    let j1 = task.spawn(group: g, work: fn() -> ()! {
      assert.eq(actual: 1, expect: 2)
      ok(())
    })
    let j2 = task.spawn(group: g, work: fn() -> ()! {
      assert.eq(actual: 3, expect: 4)
      ok(())
    })
    let _ = task.await(j1)?
    let _ = task.await(j2)?
    ok(())
  })
  assert.is_ok(r)
}`,
		})
		code, _, errOut := runCLI("--dir", root, "test", "cb.map_fail_test")
		if code == 0 || !strings.Contains(errOut, "src/cb/map_fail_test.dado:4:") {
			t.Fatalf("list.map 闭包内 assert.eq 应精准指向第 4 行，实际:\n%s", errOut)
		}
		code, _, errOut = runCLI("--dir", root, "test", "cb.box_fail_test")
		if code == 0 || !strings.Contains(errOut, "src/cb/box_fail_test.dado:5:") {
			t.Fatalf("sync.box_update 闭包内 assert.eq 应精准指向第 5 行，实际:\n%s", errOut)
		}
		code, _, errOut = runCLI("--dir", root, "test", "cb.scope_fail_test")
		if code == 0 || (!strings.Contains(errOut, "src/cb/scope_fail_test.dado:4:") && !strings.Contains(errOut, "src/cb/scope_fail_test.dado:8:")) {
			t.Fatalf("task.spawn 并发闭包内 assert.eq 应精准指向第 4 或第 8 行，实际:\n%s", errOut)
		}
	})

	t.Run("P2_P3_BoxNewVal_CharAtPack_VariantVal_AssertIsErr_Hex4_TestFlag", func(t *testing.T) {
		root := makeTempProject(t, map[string]string{
			"src/sec/secret.dado": `sealed type sec.Secret "内部密钥" {
  token: str,
}`,
			"src/sec/make.dado": `pack sec.make "构造密钥"
  in  (t: str)
  out sec.Secret
{
  sec.Secret { token: t }
}`,
			"src/m/ev.dado": `type m.Ev "事件" enum {
  Tag(int),
}`,
			"src/m/wrap.dado": `type m.Wrap "深层包裹密钥" {
  inner: list[sec.Secret],
}`,
			"src/m/int_fn.dado": `type m.IntFn "函数别名" fn(int) -> int`,
			"src/m/ok_test.dado": `test m.ok_test "M5 审计修复正向回归" {
  // sync.box_new 参数名 val:
  let b = sync.box_new(val: 42)
  let got = sync.box_update(box: b, f: fn(mut cur: int) -> int { cur })
  assert.eq(actual: got, expect: 42)

  // str.char_at 为纯 Dado pack 且防 MaxInt64+1 溢出
  assert.is_pure(str.char_at)
  assert.eq(actual: str.char_at(text: "abc", at: 9223372036854775807), expect: none)
  assert.eq(actual: str.char_at(text: "abc", at: -1), expect: none)
  assert.eq(actual: str.char_at(text: "你好", at: 1), expect: some("好"))

  // 单载荷枚举变体构造器形参名 val:
  let ev = m.Ev.Tag(val: 7)
  assert.eq(actual: ev, expect: m.Ev.Tag(7))

  // json.parse_hex4 负 pos 返回 err 而非硬中止
  let hex_res = json.parse_hex4(text: "0041", pos: -1)
  assert.is_err(result: hex_res, code: "JSON_PARSE")

  // 深层嵌套 sealed type 脱敏
  let w = m.Wrap { inner: list { sec.make("TOP_SECRET_999") } }
  let dbg = core.debug_str(w)
  assert.contains(text: dbg, sub: "sec.Secret (sealed)")
  assert.false(str.contains(text: dbg, sub: "TOP_SECRET_999"))
}`,
			"src/m/is_err_ok_test.dado": `test m.is_err_ok_test "assert.is_err 遇到 ok(v) 打印实际值" {
  let r: int! = ok(123)
  assert.is_err(result: r, code: "E1")
}`,
			"src/m/is_none_fn_test.dado": `test m.is_none_fn_test "assert.is_none(some(fn)) 确定性输出" {
  let f: m.IntFn? = some(fn(x: int) -> int { x })
  assert.is_none(f)
}`,
			"src/m/is_none_handle_test.dado": `test m.is_none_handle_test "assert.is_none(some(handle)) 确定性输出" {
  let h: sync.Box[int]? = some(sync.box_new(val: 1))
  assert.is_none(h)
}`,
			"src/m/min_div_test.dado": `test m.min_div_test "MinInt64 / -1 运行时溢出拦截" {
  let min_i = -9223372036854775808
  let d = -1
  let _ = min_i / d
}`,
		})
		code, out, errOut := runCLI("--dir", root, "test", "m.ok_test")
		if code != 0 {
			t.Fatalf("m.ok_test 应通过，实际:\n%s\n%s", out, errOut)
		}
		// dado find 显示 str.char_at 为 pack
		code, out, _ = runCLI("--dir", root, "find", "str.char_at")
		if code != 0 || !strings.Contains(out, "pack        str.char_at") {
			t.Fatalf("str.char_at 应为纯 Dado pack，实际:\n%s", out)
		}
		// assert.is_err 收到 ok(123) 打印 ok(123)
		code, _, errOut = runCLI("--dir", root, "test", "m.is_err_ok_test")
		if code == 0 || !strings.Contains(errOut, "ok(123)") {
			t.Fatalf("assert.is_err 失败应打印实际值 ok(123)，实际:\n%s", errOut)
		}
		// assert.is_none(some(fn)) 输出 <fn>
		code, _, errOut = runCLI("--dir", root, "test", "m.is_none_fn_test")
		if code == 0 || !strings.Contains(errOut, "<fn>") {
			t.Fatalf("assert.is_none(some(fn)) 应打印 <fn>，实际:\n%s", errOut)
		}
		// assert.is_none(some(handle)) 输出 <handle sync.Box> 且不带随机 ID
		code, _, errOut = runCLI("--dir", root, "test", "m.is_none_handle_test")
		if code == 0 || !strings.Contains(errOut, "<handle sync.Box>") || strings.Contains(errOut, "#") {
			t.Fatalf("assert.is_none(some(handle)) 应确定性输出 <handle sync.Box>，实际:\n%s", errOut)
		}
		// MinInt64 / -1 运行时溢出
		code, _, errOut = runCLI("--dir", root, "test", "m.min_div_test")
		if code == 0 || !strings.Contains(errOut, "整数") {
			t.Fatalf("MinInt64 / -1 应报整数除法溢出，实际:\n%s", errOut)
		}
		// dado test --unknown 报未知选项而非前缀未匹配
		code, _, errOut = runCLI("--dir", root, "test", "--unknown")
		if code == 0 || !strings.Contains(errOut, "未知选项") {
			t.Fatalf("dado test --unknown 应报未知选项，实际:\n%s", errOut)
		}

		// 反例：sync.box_new(init: 1) 与 m.Ev.Tag(value: 1) 均报 [UNKNOWN_PARAM]
		badNames := makeTempProject(t, map[string]string{
			"src/m/ev.dado": `type m.Ev "事件" enum { Tag(int) }`,
			"src/m/bad.dado": `pack m.bad "旧参数名" in () out int {
  let _ = sync.box_new(init: 1)
  let _ = m.Ev.Tag(value: 1)
  0
}`,
		})
		code, _, errOut = runCLI("--dir", badNames, "check")
		if code == 0 || strings.Count(errOut, "[UNKNOWN_PARAM]") < 2 {
			t.Fatalf("旧参数名 init:/value: 均应报 [UNKNOWN_PARAM]，实际:\n%s", errOut)
		}

		// 反例：-(9223372036854775808) 与 -9223372036854775809 均报溢出
		for _, expr := range []string{"-(9223372036854775808)", "-9223372036854775809"} {
			ovRoot := makeTempProject(t, map[string]string{
				"src/m/ov.dado": fmt.Sprintf(`pack m.ov "溢出" in () out int { %s }`, expr),
			})
			code, _, errOut = runCLI("--dir", ovRoot, "check")
			if code == 0 || !strings.Contains(errOut, "超出 64 位有符号范围") {
				t.Fatalf("表达式 %s 应报 64 位溢出，实际:\n%s", expr, errOut)
			}
		}

		// 类型校验错误场景下，dado check 与 dado find 降级错误数严格一致
		typeErrRoot := makeTempProject(t, map[string]string{
			"src/t/good.dado": `pack t.good "正常" in () out int { 1 }`,
			"src/t/bad1.dado": `pack t.bad1 "类型错1" in () out int { "wrong" }`,
			"src/t/bad2.dado": `pack t.bad2 "类型错2" in () out bool { 123 }`,
		})
		_, checkJSON, _ := runCLI("--dir", typeErrRoot, "check", "--json")
		var payload struct {
			Diagnostics []string `json:"diagnostics"`
		}
		if err := json.Unmarshal([]byte(checkJSON), &payload); err != nil {
			t.Fatalf("解析 check --json 失败: %v", err)
		}
		if len(payload.Diagnostics) != 2 {
			t.Fatalf("期望 2 处类型错误，实际 %d: %v", len(payload.Diagnostics), payload.Diagnostics)
		}
		_, _, findWarn := runCLI("--dir", typeErrRoot, "find", "t.good")
		if !strings.Contains(findWarn, "项目存在 2 处解析/校验错误") {
			t.Fatalf("类型错误下 dado find 错误数应与 check 一致(=2)，实际:\n%s", findWarn)
		}
	})
}

func TestM6InterpolatedStringsAdaptedFnsAndCOW(t *testing.T) {
	t.Run("FString_And_CoreDisplay", func(t *testing.T) {
		root := makeTempProject(t, map[string]string{
			"dado.dado": `data dado.manifest "测试清单"
dado.Manifest {
  name: "m6_fstr",
  version: "0.1.0",
  deps: map {},
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list {},
  linter_config: map[str, map[str, str]] {},
}`,
			"src/m/item.dado": `type m.Item "带自定义纯 Display 的记录" {
  id: str,
  qty: int,
}
defaults {
  core.Display: m.item_display,
}`,
			"src/m/item_display.dado": `data m.item_display "Item 展示转接头"
core.Display[m.Item] {
  to_str: fn(it: m.Item) -> str {
    f"{it.id}x{it.qty}"
  },
}`,
			"src/m/stamp.dado": `type m.Stamp "带非纯 Display 的记录" {
  tag: str,
}
defaults {
  core.Display: m.stamp_display,
}`,
			"src/m/stamp_display.dado": `data m.stamp_display "非纯展示转接头"
core.Display[m.Stamp] {
  to_str: fn(s: m.Stamp) -> str {
    let t = sys.clock_now()
    f"{s.tag}@{t}"
  },
}`,
			"src/m/format_pure.dado": `pack m.format_pure "纯计算插值字符串"
  in  (it: m.Item)
  out str
{
  let n = 42
  let pi = 3.5
  let ok_flag = true
  let name = "Dado"
  let nested = f"inner={rec { a: 7, b: 9 }.b}"
  f"item={it}, n={n}, pi={pi}, ok={ok_flag}, name={name}, brace={"{}"}, url=https://a.b/{n}, esc={{{name}}}, {nested}"
}`,
			"src/m/format_impure.dado": `pack m.format_impure "非纯 Display 穿透纯度"
  in  (s: m.Stamp)
  out str
{
  f"stamp={s}"
}`,
			"src/m/generic_show.dado": `pack m.generic_show[T] "泛型自动透传 core.Display"
  in  (val: T, disp: core.Display[T] = auto)
  out str
{
  f"[{val}]"
}`,
			"src/m/data_fn.dado": `data m.data_fn "data 内延后校验纯 fn 体内允许使用 f-string"
fn(x: int) -> str { f"val={x}" }`,
			"src/m/fstr_test.dado": `test m.fstr_test "插值字符串与 core.Display 正向验收" {
  assert.is_pure(m.format_pure)
  let it = m.Item { id: "sku1", qty: 3 }
  let got = m.format_pure(it)
  assert.eq(actual: got, expect: "item=sku1x3, n=42, pi=3.5, ok=true, name=Dado, brace={}, url=https://a.b/42, esc={Dado}, inner=9")
  assert.eq(actual: f"", expect: "")
  assert.eq(actual: f"plain", expect: "plain")
  assert.eq(actual: f"line1\nline2\t\"q\"\\b", expect: "line1\nline2\t\"q\"\\b")
  assert.eq(actual: f"nested={f"k={1 + 2}"}", expect: "nested=k=3")
  assert.eq(actual: f"slice={str.slice_chars(text: "abcdef", start: 1, end: 4)}", expect: "slice=bcd")
  assert.eq(actual: m.generic_show(99), expect: "[99]")
  assert.eq(actual: m.generic_show(it), expect: "[sku1x3]")
  assert.eq(actual: m.data_fn(7), expect: "val=7")
  let st = m.format_impure(m.Stamp { tag: "t" })
  assert.contains(text: st, sub: "stamp=t@")
}`,
		})

		code, out, errOut := runCLI("--dir", root, "test")
		if code != 0 {
			t.Fatalf("m.fstr_test 应通过，实际:\n%s\n%s", out, errOut)
		}
		// 纯度穿透：m.format_impure 必须标为非纯（涉及 sys.clock_now）
		code, out, _ = runCLI("--dir", root, "find", "m.format_impure")
		if code != 0 || !strings.Contains(out, "涉及: sys.clock_now") {
			t.Fatalf("非纯 Display 应穿透至 m.format_impure，实际:\n%s", out)
		}
		// callers 追踪：m.item_display 必须记录 m.format_pure
		code, out, _ = runCLI("--dir", root, "callers", "m.item_display")
		if code != 0 || !strings.Contains(out, "m.format_pure") {
			t.Fatalf("dado callers m.item_display 应包含 m.format_pure，实际:\n%s", out)
		}

		// 负例检查
		negCases := []struct {
			name     string
			files    map[string]string
			wantCode string
		}{
			{
				name: "NoDisplayOnPlainRecord",
				files: map[string]string{
					"src/p/raw.dado": `type p.Raw "无 Display 记录" { x: int }`,
					"src/p/bad.dado": `pack p.bad "缺 Display" in (r: p.Raw) out str { f"{r}" }`,
				},
				wantCode: "core.Display[p.Raw]",
			},
			{
				name: "PlusStillForbidsStrInt",
				files: map[string]string{
					"src/p/bad.dado": `pack p.bad "普通+禁混拼" in () out str { "a" + 1 }`,
				},
				wantCode: "TYPE_MISMATCH",
			},
			{
				name: "FStringInDataTopLevelForbidden",
				files: map[string]string{
					"src/p/bad.dado": `data p.bad "data 顶层禁 f-string" f"hello {1}"`,
				},
				wantCode: "DATA_CALL_FORBIDDEN",
			},
			{
				name: "EmptyBraces",
				files: map[string]string{
					"src/p/bad.dado": `pack p.bad "空插值" in () out str { f"a {} b" }`,
				},
				wantCode: "INVALID_FSTRING",
			},
			{
				name: "LoneRightBrace",
				files: map[string]string{
					"src/p/bad.dado": `pack p.bad "孤立右括号" in () out str { f"a } b" }`,
				},
				wantCode: "INVALID_FSTRING",
			},
			{
				name: "FormatSpecForbidden",
				files: map[string]string{
					"src/p/bad.dado": `pack p.bad "禁 :spec" in (x: float) out str { f"{x:.2f}" }`,
				},
				wantCode: "INVALID_FSTRING",
			},
			{
				name: "MultilineTextForbidden",
				files: map[string]string{
					"src/p/bad.dado": "pack p.bad \"多行文本\" in () out str { f\"a\nb\" }",
				},
				wantCode: "INVALID_FSTRING",
			},
			{
				name: "MultilineExprForbidden",
				files: map[string]string{
					"src/p/bad.dado": "pack p.bad \"多行表达式\" in (x: int) out str { f\"a {x\n}\" }",
				},
				wantCode: "INVALID_FSTRING",
			},
			{
				name: "CommentInExprForbidden",
				files: map[string]string{
					"src/p/bad.dado": "pack p.bad \"插值内禁注释\" in (x: int) out str { f\"a {x // c\n}\" }",
				},
				wantCode: "INVALID_FSTRING",
			},
			{
				name: "MutSiblingConflictInFString",
				files: map[string]string{
					"src/p/inc.dado": `pack p.inc "自增" in (mut n: int) out int {
  n = n + 1
  n
}`,
					"src/p/bad.dado": `pack p.bad "兄弟冲突" in () out str {
  let mut x = 1
  f"{x}-{p.inc(mut n: x)}"
}`,
				},
				wantCode: "MUT_ALIAS_CONFLICT",
			},
		}
		for _, tc := range negCases {
			t.Run(tc.name, func(t *testing.T) {
				r := makeTempProject(t, tc.files)
				c, _, eo := runCLI("--dir", r, "check")
				if c == 0 || !strings.Contains(eo, tc.wantCode) {
					t.Fatalf("用例 %s 期望包含 %q，实际 code=%d stderr:\n%s", tc.name, tc.wantCode, c, eo)
				}
			})
		}
	})

	t.Run("TrailingDefaultParam_AdaptedFnVal", func(t *testing.T) {
		root := makeTempProject(t, map[string]string{
			"dado.dado": `data dado.manifest "测试清单"
dado.Manifest {
  name: "m6_adapt",
  version: "0.1.0",
  deps: map {},
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list {},
  linter_config: map[str, map[str, str]] {},
}`,
			"src/h/greet.dado": `pack h.greet "带默认前缀的问候"
  in  (name: str, prefix: str = "Hi ")
  out str
{
  prefix + name
}`,
			"src/h/stamp.dado": `pack h.stamp "带副作用默认时间戳"
  in  (tag: str, ts: int = sys.clock_now())
  out rec { tag: str, ts: int }
{
  rec { tag:, ts: }
}`,
			"src/h/two_defs.dado": `pack h.two_defs "两默认参数：前非纯后纯"
  in  (x: int, ts: int = sys.clock_now(), suffix: str = "!")
  out str
{
  f"{x}:{ts}{suffix}"
}`,
			"src/h/inc.dado": `pack h.inc "带默认步长的 mut 自增"
  in  (mut cur: int, step: int = 5)
  out int
{
  cur = cur + step
  cur
}`,
			"src/h/use_impure_adapt.dado": `pack h.use_impure_adapt "适配省略非纯默认参数应传染非纯"
  in  ()
  out fn(str) -> rec { tag: str, ts: int }
{
  h.stamp
}`,
			"src/h/use_pure_adapt.dado": `pack h.use_pure_adapt "保留非纯参数、仅省略纯尾部参数应保持纯计算"
  in  ()
  out fn(x: int, ts: int) -> str
{
  h.two_defs
}`,
			"src/h/use_sort_adapt.dado": `pack h.use_sort_adapt "适配泛型 list.sort 到具体 fn"
  in  ()
  out fn(list[int]) -> list[int]
{
  list.sort
}`,
			"src/h/adapt_test.dado": `test h.adapt_test "尾部默认与 = auto 单向适配全面验证" {
  // 1. 纯度精确性验证
  assert.is_pure(h.use_pure_adapt)
  assert.is_pure(h.use_sort_adapt)

  // 2. 非泛型适配 + 1 参别名重映射
  let f1: fn(alias: str) -> str = h.greet
  assert.eq(actual: f1(alias: "Alice"), expect: "Hi Alice")
  assert.eq(actual: f1("Bob"), expect: "Hi Bob")

  // 3. 传入高阶泛型 list.map
  let xs = list.map(items: list { "A", "B" }, f: h.greet)
  assert.eq(actual: xs, expect: list { "Hi A", "Hi B" })

  // 4. 泛型 list.sort 省略 = auto 适配具体 fn（隐式推导 + 显式 [int] + 传入 list.map）
  let s1: fn(list[int]) -> list[int] = list.sort
  let s2: fn(list[int]) -> list[int] = list.sort[int]
  assert.eq(actual: s1(list { 3, 1, 2 }), expect: list { 1, 2, 3 })
  assert.eq(actual: s2(list { 9, 4, 7 }), expect: list { 4, 7, 9 })
  let sorted_all = list.map(items: list { list { 3, 1 }, list { 8, 2, 5 } }, f: list.sort)
  assert.eq(actual: sorted_all, expect: list { list { 1, 3 }, list { 2, 5, 8 } })

  // 5. 保留 2 参精确匹配 + 省略尾部第 3 参
  let f2 = h.use_pure_adapt()
  assert.eq(actual: f2(x: 7, ts: 100), expect: "7:100!")

  // 6. mut 回调适配传入 sync.box_update
  let b = sync.box_new(val: 10)
  let after = sync.box_update(box: b, f: h.inc)
  assert.eq(actual: after, expect: 15)

  // 7. 每次调用必须重新求值被省略的默认表达式（绝不冻结 sys.clock_now()）
  let stamper = h.use_impure_adapt()
  let r1 = stamper("a")
  let _ = task.sleep_ms(35)?
  let r2 = stamper("b")
  assert.true(r2.ts > r1.ts)
}`,
		})

		code, out, errOut := runCLI("--dir", root, "test")
		if code != 0 {
			t.Fatalf("h.adapt_test 应通过，实际:\n%s\n%s", out, errOut)
		}
		// 非纯默认参数省略后必须传播至 h.use_impure_adapt
		code, out, _ = runCLI("--dir", root, "find", "h.use_impure_adapt")
		if code != 0 || !strings.Contains(out, "涉及: sys.clock_now") {
			t.Fatalf("h.use_impure_adapt 应标为涉及 sys.clock_now，实际:\n%s", out)
		}
		// dado callers 应追踪到适配点解析的 int.ord
		code, out, _ = runCLI("--dir", root, "callers", "int.ord")
		if code != 0 || !strings.Contains(out, "h.use_sort_adapt") {
			t.Fatalf("dado callers int.ord 应包含 h.use_sort_adapt，实际:\n%s", out)
		}

		// 反例：严格单向适配（不污染 TypesEqual），禁止局部变量二次适配、禁止多态 fn[T] 省略 = auto、禁止参数名/mut 不匹配
		negAdapt := []struct {
			name     string
			files    map[string]string
			wantCode string
		}{
			{
				name: "LocalFnVarCannotBeAdapted",
				files: map[string]string{
					"src/p/g.dado": `pack p.g "问候" in (s: str, pre: str = "hi ") out str { pre + s }`,
					"src/p/bad.dado": `pack p.bad "局部变量不可二次适配" in () out fn(str) -> str {
  let raw = p.g
  raw
}`,
				},
				wantCode: "TYPE_MISMATCH",
			},
			{
				name: "Rank3PolyForbidsOmittingAuto",
				files: map[string]string{
					"src/p/bad.dado": `pack p.bad "第 3 阶 fn[T] 禁省略 = auto" in () out fn[T](list[T]) -> list[T] {
  list.sort
}`,
				},
				wantCode: "AUTO_PARAM_RANK3_FORBIDDEN",
			},
			{
				name: "TwoKeptParamNameMismatch",
				files: map[string]string{
					"src/p/g.dado": `pack p.g "三参" in (a: int, b: int, c: int = 0) out int { a + b + c }`,
					"src/p/bad.dado": `pack p.bad "2+ 参名不匹配" in () out fn(a: int, wrong: int) -> int {
  p.g
}`,
				},
				wantCode: "TYPE_MISMATCH",
			},
			{
				name: "OmitNonDefaultParamRejected",
				files: map[string]string{
					"src/p/g.dado": `pack p.g "无默认" in (a: int, b: int) out int { a + b }`,
					"src/p/bad.dado": `pack p.bad "省略必填参" in () out fn(int) -> int {
  p.g
}`,
				},
				wantCode: "TYPE_MISMATCH",
			},
		}
		for _, tc := range negAdapt {
			t.Run(tc.name, func(t *testing.T) {
				r := makeTempProject(t, tc.files)
				c, _, eo := runCLI("--dir", r, "check")
				if c == 0 || !strings.Contains(eo, tc.wantCode) {
					t.Fatalf("用例 %s 期望包含 %q，实际 code=%d stderr:\n%s", tc.name, tc.wantCode, c, eo)
				}
			})
		}
	})

	t.Run("MonotonicCOW_Isolation_And_ConcurrentRaceStress", func(t *testing.T) {
		root := makeTempProject(t, map[string]string{
			"src/c/shared_data.dado": `data c.shared_data "并发共享只读静态数据"
rec {
  nums: list { 10, 20, 30 },
  tags: map { "k1": "v1", "k2": "v2" },
}`,
			"src/c/cow_test.dado": `test c.cow_test "单调 COW 值语义隔离与多线程 -race 压测" {
  // 1. 列表/字典/嵌套记录路径 COW 值隔离
  let mut a = list { 1, 2 }
  let b = a
  list.push(mut items: a, val: 3)
  list.set(mut items: a, at: 0, val: 99)
  let _ = list.pop(mut items: a)
  assert.eq(actual: b, expect: list { 1, 2 })
  assert.eq(actual: a, expect: list { 99, 2 })

  let mut r1 = rec { xs: list { 10 }, m: map { "x": 1 }, n: 0 }
  let r2 = r1
  list.push(mut items: r1.xs, val: 20)
  map.set(mut items: r1.m, key: "y", val: 2)
  map.del(mut items: r1.m, key: "x")
  r1.n = 7
  assert.eq(actual: r2.xs, expect: list { 10 })
  assert.eq(actual: r2.m, expect: map { "x": 1 })
  assert.eq(actual: r2.n, expect: 0)
  assert.eq(actual: r1.xs, expect: list { 10, 20 })
  assert.eq(actual: r1.m, expect: map { "y": 2 })
  assert.eq(actual: r1.n, expect: 7)

  // 2. for 遍历入口冻结防循环内修改串台
  let mut items = list { 1, 2, 3 }
  let mut seen = list[int] {}
  for x in items {
    list.push(mut items: seen, val: x)
    list.push(mut items: items, val: x * 10)
  }
  assert.eq(actual: seen, expect: list { 1, 2, 3 })
  assert.eq(actual: list.len(items), expect: 6)

  // 3. 大规模均摊 O(1) list.push 正确性
  let mut big = list[int] {}
  let mut k = 0
  while k < 2000 {
    list.push(mut items: big, val: k)
    k = k + 1
  }
  assert.eq(actual: list.len(big), expect: 2000)
  assert.eq(actual: list.at(items: big, at: 1999), expect: 1999)

  // 4. 多协程并发共享 COW 容器 + sync.Chan + sync.Box O(1) 硬中止回滚 -race 压测
  let base_rec = rec { xs: list { 1, 2, 3 }, kv: map { "a": 1 } }
  let box = sync.box_new(val: rec { ok_count: 0, log: list[int] {}, kv: map[str, int] {} })
  let ch = sync.chan_new[list[int]](8)

  let sc = task.scope(body: fn(g: task.Group) -> ()! {
    let mut jobs = list[task.Job[()]] {}
    let mut w = 0
    while w < 8 {
      let wid = w
      let j = task.spawn(group: g, fail_fast: false, work: fn() -> ()! {
        // 并发修改各自捕获的 base_rec 与 dataCache 副本
        let mut local_r = base_rec
        list.push(mut items: local_r.xs, val: wid + 100)
        map.set(mut items: local_r.kv, key: f"w{wid}", val: wid)
        let mut d_nums = c.shared_data.nums
        list.push(mut items: d_nums, val: wid)
        assert.eq(actual: list.len(d_nums), expect: 4)

        // 并发通过 sync.Chan 传递容器后本地继续改写，绝不串台
        let mut msg = list { wid, wid * 2 }
        sync.chan_send(ch:, val: msg)?
        list.push(mut items: msg, val: 9999)

        // 偶数组正常提交 sync.Box；奇数组改完后硬中止验证 O(1) 冻结快照回滚
        if wid % 2 == 0 {
          sync.box_update(box:, f: fn(mut s: rec { ok_count: int, log: list[int], kv: map[str, int] }) -> () {
            s.ok_count = s.ok_count + 1
            list.push(mut items: s.log, val: wid)
            map.set(mut items: s.kv, key: f"k{wid}", val: wid)
          })
          ok(())
        } else {
          sync.box_update(box:, f: fn(mut s: rec { ok_count: int, log: list[int], kv: map[str, int] }) -> () {
            s.ok_count = s.ok_count + 999
            list.push(mut items: s.log, val: -1)
            map.set(mut items: s.kv, key: "corrupt", val: -1)
            let _ = list.at(items: s.log, at: 99999)
          })
          ok(())
        }
      })
      list.push(mut items: jobs, val: j)
      w = w + 1
    }

    let mut aborted = 0
    for jb in jobs {
      match task.await(jb) {
        ok(_) => {},
        err(let f) => {
          assert.eq(actual: f.code, expect: "TASK_ABORTED")
          aborted = aborted + 1
        },
      }
    }
    assert.eq(actual: aborted, expect: 4)

    // 确认 sync.Chan 收到 8 条未被发送方后续 push 污染的原始消息
    let mut got_msgs = 0
    while got_msgs < 8 {
      match sync.chan_recv(ch)? {
        some(let m) => {
          assert.eq(actual: list.len(m), expect: 2)
          got_msgs = got_msgs + 1
        },
        none => break,
      }
    }
    assert.eq(actual: got_msgs, expect: 8)
    ok(())
  })
  assert.is_ok(sc)

  // 原共享值与 dataCache 毫发无损，sync.Box 仅保留 4 次成功提交（0 脏数据）
  assert.eq(actual: base_rec.xs, expect: list { 1, 2, 3 })
  assert.eq(actual: base_rec.kv, expect: map { "a": 1 })
  assert.eq(actual: c.shared_data.nums, expect: list { 10, 20, 30 })
  let final_box = sync.box_update(box:, f: fn(mut s: rec { ok_count: int, log: list[int], kv: map[str, int] }) -> rec { ok_count: int, log: list[int], kv: map[str, int] } { s })
  assert.eq(actual: final_box.ok_count, expect: 4)
  assert.eq(actual: list.len(final_box.log), expect: 4)
  assert.eq(actual: map.has(items: final_box.kv, key: "corrupt"), expect: false)
}`,
		})
		code, out, errOut := runCLI("--dir", root, "test")
		if code != 0 {
			t.Fatalf("c.cow_test 应通过且 0 数据竞态，实际:\n%s\n%s", out, errOut)
		}
	})
}

func TestM6AuditFixes(t *testing.T) {
	t.Run("P2_1_FieldReadAndReadOnlyPrimNoParentFreeze", func(t *testing.T) {
		root := makeTempProject(t, map[string]string{
			"src/p/loop_test.dado": `test p.loop_test "循环内读 st.i 与只读容器原语不误冻结父记录与容器" {
  let mut st = rec { i: 0, buf: list[int] {}, kv: map[str, int] {} }
  while st.i < 3000 {
    list.push(mut items: st.buf, val: st.i)
    let _n = list.len(st.buf)
    let _first = list.at(items: st.buf, at: 0)
    st.i = st.i + 1
  }
  assert.eq(actual: list.len(st.buf), expect: 3000)
  assert.eq(actual: list.at(items: st.buf, at: 2999), expect: 2999)

  // 验证值语义防串台仍然 100% 严密：读出字段副本后修改原记录不串台
  let snap_buf = st.buf
  list.push(mut items: st.buf, val: 9999)
  assert.eq(actual: list.len(snap_buf), expect: 3000)
  assert.eq(actual: list.len(st.buf), expect: 3001)

  // 管道走只读容器原语也不误冻结
  let mut xs = list[int] {}
  let mut k = 0
  while k < 1000 {
    list.push(mut items: xs, val: k)
    let cur_len = xs |> list.len
    assert.eq(actual: cur_len, expect: k + 1)
    k = k + 1
  }
  let xs_copy = xs
  list.push(mut items: xs, val: -1)
  assert.eq(actual: list.len(xs_copy), expect: 1000)
  assert.eq(actual: list.len(xs), expect: 1001)

  // map.len / map.has / map.get 只读不误冻结
  let mut m = map[str, int] {}
  let mut j = 0
  while j < 500 {
    map.set(mut items: m, key: f"k{j}", val: j)
    assert.true(map.has(items: m, key: f"k{j}"))
    assert.eq(actual: map.get(items: m, key: f"k{j}"), expect: some(j))
    assert.eq(actual: map.len(m), expect: j + 1)
    j = j + 1
  }
  let m_copy = m
  map.set(mut items: m, key: "extra", val: 1)
  assert.eq(actual: map.len(m_copy), expect: 500)
  assert.eq(actual: map.len(m), expect: 501)
}`,
		})
		code, out, errOut := runCLI("--dir", root, "test")
		if code != 0 {
			t.Fatalf("p.loop_test 应通过，实际:\n%s\n%s", out, errOut)
		}
	})

	t.Run("P1_1_2_3_And_P2_2_P3_AdaptedFnAndFStringEdgeCases", func(t *testing.T) {
		root := makeTempProject(t, map[string]string{
			"src/d/item.dado": `type d.Item "自定义 Ord 类型" {
  score: int,
}
defaults {
  core.Ord: d.item_ord,
}`,
			"src/d/item_ord.dado": `data d.item_ord "Item 排序转接头"
core.Ord[d.Item] {
  cmp: fn(a: d.Item, b: d.Item) -> int {
    if a.score < b.score { -1 } else if a.score > b.score { 1 } else { 0 }
  },
}`,
			// P1-1: data 顶层 AdaptedFn 使用自定义类型 defaults（排在 Pass 1f 之后解析）
			"src/d/table.dado": `data d.table "data 顶层使用自定义类型 defaults 适配 list.sort"
map[str, fn(list[d.Item]) -> list[d.Item]] {
  "sort": list.sort,
}`,
			// P1-2: 管道 |> 注入 fn 回调（非泛型 + 泛型）
			"src/d/greet.dado": `pack d.greet "带默认前缀" in (s: str, pre: str = "Hi ") out str { pre + s }`,
			"src/d/apply_str.dado": `pack d.apply_str "非泛型接收 fn(str) -> str" in (f: fn(str) -> str, x: str) out str { f(x) }`,
			"src/d/apply_gen.dado": `pack d.apply_gen[T, U] "泛型接收 fn(T) -> U" in (f: fn(T) -> U, x: T) out U { f(x) }`,
			// P1-3: 泛型记录与泛型变体记录包含 AdaptedFn 字段
			"src/d/box_fn.dado": `type d.BoxFn[T] "泛型记录含回调" {
  op: fn(T) -> T,
  sample: T,
}`,
			"src/d/ev_fn.dado": `type d.EvFn[T] "泛型枚举含回调变体" enum {
  Run { op: fn(T) -> T, sample: T },
}`,
			// P2-2: 单载荷枚举构造器作为 fn(str) -> core.Node 回调通过 invokeFn 调用
			"src/d/wrap_tag.dado": `type d.WrapTag "自定义 Display 使用枚举构造器/单参回调" {
  v: str,
}
defaults {
  core.Display: d.wrap_display,
}`,
			"src/d/wrap_display.dado": `data d.wrap_display "Display 校验"
core.Display[d.WrapTag] {
  to_str: fn(w: d.WrapTag) -> str {
    match (d.to_node_via_cb(w.v)) {
      .Str(let s) => s,
      _ => "",
    }
  },
}`,
			"src/d/to_node_via_cb.dado": `pack d.to_node_via_cb "通过 sync.box_update/task.scope 等路径间接调用单载荷枚举构造器"
  in  (s: str)
  out core.Node
{
  let f: fn(str) -> core.Node = core.Node.Str
  let b = sync.box_new(val: s)
  sync.box_update(box: b, f: fn(mut cur: str) -> core.Node { f(cur) })
}`,
			"src/d/all_test.dado": `test d.all_test "M6 审计修复综合正向测试" {
  // P1-1: data 顶层 AdaptedFn + 自定义 defaults
  let sorter = map.get(items: d.table, key: "sort") ?? list.sort[d.Item]
  let sorted = sorter(list { d.Item { score: 3 }, d.Item { score: 1 }, d.Item { score: 2 } })
  assert.eq(actual: list.at(items: sorted, at: 0).score, expect: 1)

  // P1-2: |> 管道首参 AdaptedFn（非泛型 + 泛型）
  assert.eq(actual: d.greet |> d.apply_str(x: "Bob"), expect: "Hi Bob")
  assert.eq(actual: list.sort |> d.apply_gen(x: list { 4, 2, 3 }), expect: list { 2, 3, 4 })

  // P1-3: 逆序具名参数 list.map(f: list.sort, items: ...)
  let rev_sorted = list.map(f: list.sort, items: list { list { 5, 1 }, list { 9, 2 } })
  assert.eq(actual: rev_sorted, expect: list { list { 1, 5 }, list { 2, 9 } })

  // P1-3: 泛型记录与变体记录字段逆序推导 AdaptedFn
  let bf = d.BoxFn { op: list.sort, sample: list { 3, 1 } }
  assert.eq(actual: bf.op(bf.sample), expect: list { 1, 3 })
  let ef = d.EvFn.Run { op: list.sort, sample: list { 8, 4 } }
  match ef {
    .Run { let op, let sample } => assert.eq(actual: op(sample), expect: list { 4, 8 }),
  }

  // P2-2: invokeFn 调用单载荷枚举构造器（含 core.Display 内）
  assert.eq(actual: f"{d.WrapTag { v: "hello" }}", expect: "hello")

  // P3: f-string 嵌套块中 bare ret 合法解析（提前从当前闭包返回）
  let early = fn() -> () {
    let _ = f"x={{ret}}"
  }
  early()
}`,
		})
		code, out, errOut := runCLI("--dir", root, "test")
		if code != 0 {
			t.Fatalf("d.all_test 应通过，实际:\n%s\n%s", out, errOut)
		}

		// P1-1 反例：data 顶层深层嵌套 AutoArgPackCall（如 list[list[int]] -> list.ord_of）必须拦截
		deepPackRoot := makeTempProject(t, map[string]string{
			"src/d/bad.dado": `data d.bad "data 顶层深层 AutoArgPackCall"
map[str, fn(list[list[int]]) -> list[list[int]]] {
  "s": list.sort,
}`,
		})
		code, _, errOut = runCLI("--dir", deepPackRoot, "check")
		if code == 0 || !strings.Contains(errOut, "DATA_CALL_FORBIDDEN") {
			t.Fatalf("data 顶层深层 AutoArgPackCall 应报 DATA_CALL_FORBIDDEN，实际 code=%d:\n%s", code, errOut)
		}

		// P3 反例：f"..." 嵌套字符串中的裸 \r 拒绝
		crRoot := makeTempProject(t, map[string]string{
			"src/d/bad.dado": "pack d.bad \"嵌套串裸CR\" in () out str { f\"a={\"x\ry\"}\" }",
		})
		code, _, errOut = runCLI("--dir", crRoot, "check")
		if code == 0 || !strings.Contains(errOut, "INVALID_FSTRING") {
			t.Fatalf("f-string 嵌套字符串中裸 \\r 应报 INVALID_FSTRING，实际 code=%d:\n%s", code, errOut)
		}
	})
}
