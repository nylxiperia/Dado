package cli_test

import (
	"encoding/json"
	"os"
	"path/filepath"
	stdruntime "runtime"
	"strings"
	"testing"
)

// TestM13_C1_ResErrTrace_InterpreterAndNativeParity 验证 C1：
// 1. 多层普通函数 + core.Fail + 自定义 enum 错误 + 跨 task.spawn/task.await/sync.Chan 透传；
// 2. ok 路径无 trace，== / json.encode 忽略 trace；
// 3. app 顶层 err 保持 stdout 零变更、trace 输出至 stderr；解释器与原生一字不差；
// 4. dado test 顶层 ? 失败（文本 / --data / --json）包含因果链与传播链且保留 4 字段 schema；
// 5. 超过 64 帧的深层递归 ? 精确保留前 32 帧 + 后 32 帧与 Dropped。
func TestM13_C1_ResErrTrace_InterpreterAndNativeParity(t *testing.T) {
	dir := makeTempProject(t, map[string]string{
		"dado.dado": `data dado.manifest "m13_c1"
dado.Manifest {
  name: "m13-c1",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
		"src/demo/err.dado": `type demo.Err "自定义领域错误" enum {
  NotFound(str),
  Forbidden,
}
`,
		"src/demo/leaf_domain.dado": `pack demo.leaf_domain "返回领域错误"
  in (id: str)
  out int ! demo.Err
{
  err(demo.Err.NotFound(id))
}
`,
		"src/demo/mid_domain.dado": `pack demo.mid_domain "同域传递 ?"
  in (id: str)
  out int ! demo.Err
{
  let v = demo.leaf_domain(id)?
  ok(v + 1)
}
`,
		"src/demo/wrap_core.dado": `pack demo.wrap_core "领域错误跨 ? 转为 core.Fail"
  in (id: str)
  out int!
{
  let v = demo.mid_domain(id)?
  ok(v * 2)
}
`,
		"src/demo/via_chan.dado": `pack demo.via_chan "跨 task.spawn + sync.Chan + task.await 透传错误链"
  in (id: str)
  out int!
{
  let ch = sync.chan_new[int!](1)
  task.scope(fn(g: task.Group) -> int! {
    let j = task.spawn(group: g, work: fn() -> ()! {
      let r = demo.wrap_core(id)
      sync.chan_send(ch: ch, val: r)?
      ok(())
    })
    let got = sync.chan_recv(ch)?
    let _ = task.await(j)?
    match got {
      some(let r) => {
        let v = r?
        ok(v)
      },
      none => err(core.fail(code: "CLOSED", msg: "closed")),
    }
  })
}
`,
		"src/demo/rec_try.dado": `pack demo.rec_try "70 层递归 ? 触发前 32 + 后 32 截断"
  in (n: int)
  out int!
{
  if n <= 0 {
    ret err(core.fail(code: "DEEP_LEAF", msg: "leaf"))
  }
  let v = demo.rec_try(n - 1)?
  ok(v + 1)
}
`,
		"src/demo/run_trace.dado": `app demo.run_trace "顶层返回带跨协程传播链的 err"
  in ()
  out int!
{
  let v = demo.via_chan("u42")?
  ok(v)
}
`,
		"src/demo/run_deep.dado": `app demo.run_deep "顶层返回超 64 帧截断的 err"
  in ()
  out int!
{
  let v = demo.rec_try(70)?
  ok(v)
}
`,
		"src/demo/run_direct.dado": `app demo.run_direct "直接返回 err 无 ? 时 stderr 应为空"
  in ()
  out int!
{
  err(core.fail(code: "DIRECT", msg: "no try"))
}
`,
		"src/demo/eq_json_test.dado": `test demo.eq_json_test "验证 == 与 json.encode 忽略隐藏 trace" {
  let traced = demo.mid_domain("abc")
  let plain: int ! demo.Err = err(demo.Err.NotFound("abc"))
  assert.eq(actual: traced, expect: plain)
  let j1 = json.encode(traced)
  let j2 = json.encode(plain)
  assert.eq(actual: j1, expect: j2)
}
`,
		"src/demo/fail_cause_test.dado": `test demo.fail_cause_test "测试顶层 ? 失败展示因果链与传播链" {
  let inner = core.fail(code: "DB_CONN", msg: "refused")
  let outer = core.fail_wrap(code: "LOAD_USER", msg: "failed", cause: inner)
  let r: int! = err(outer)
  let _ = r?
}
`,
		"src/demo/fail_chan_test.dado": `test demo.fail_chan_test "测试顶层 ? 展示跨协程传播链" {
  let _ = demo.via_chan("u99")?
}
`,
	})

	// 1. 正常单测（== 与 json.encode 忽略 trace）
	if code, out, errOut := runCLI("--dir", dir, "test", "demo.eq_json_test"); code != 0 {
		t.Fatalf("eq_json_test 失败: code=%d out=%s err=%s", code, out, errOut)
	}

	// 2. app 顶层 err: 对比解释器 vs 原生 stdout / stderr 一字不差
	buildAndCompare := func(appName string, wantErr bool) (string, string) {
		t.Helper()
		iCode, iOut, iErr := runCLI("--dir", dir, "run", appName)
		binName := strings.ReplaceAll(appName, ".", "_")
		if stdruntime.GOOS == "windows" {
			binName += ".exe"
		}
		binPath := filepath.Join(t.TempDir(), binName)
		if bCode, bOut, bErr := runCLI("--dir", dir, "build", appName, "-o", binPath); bCode != 0 {
			t.Fatalf("build %s 失败: code=%d out=%s err=%s", appName, bCode, bOut, bErr)
		}
		nCode, nOut, nErr := runNativeBin(t, binPath, dir)
		if wantErr {
			if iCode == 0 || nCode == 0 {
				t.Fatalf("%s 期望非 0 退出码，实际 interp=%d native=%d", appName, iCode, nCode)
			}
		} else if iCode != 0 || nCode != 0 {
			t.Fatalf("%s 期望 0 退出码，实际 interp=%d native=%d", appName, iCode, nCode)
		}
		if iOut != nOut {
			t.Fatalf("%s stdout 解释器与原生不一致:\n--- interp ---\n%q\n--- native ---\n%q", appName, iOut, nOut)
		}
		if iErr != nErr {
			t.Fatalf("%s stderr 解释器与原生不一致:\n--- interp ---\n%q\n--- native ---\n%q", appName, iErr, nErr)
		}
		return iOut, iErr
	}

	out1, err1 := buildAndCompare("demo.run_trace", true)
	if !strings.HasPrefix(strings.TrimSpace(out1), "err(core.Fail {") || strings.Contains(out1, "错误传播链") {
		t.Fatalf("stdout 必须保持原 err(...) 零变更，不含传播链:\n%s", out1)
	}
	for _, want := range []string{
		"错误传播链 (?):",
		"[demo.mid_domain] demo.leaf_domain(...)",
		"[demo.wrap_core] demo.mid_domain(...)",
		"[demo.via_chan] r",
		"[demo.run_trace] demo.via_chan(...)",
	} {
		if !strings.Contains(err1, want) {
			t.Fatalf("stderr 跨协程传播链缺少 %q:\n%s", want, err1)
		}
	}

	outDirect, errDirect := buildAndCompare("demo.run_direct", true)
	if !strings.Contains(outDirect, "DIRECT") {
		t.Fatalf("run_direct stdout 异常: %q", outDirect)
	}
	if strings.TrimSpace(errDirect) != "" {
		t.Fatalf("无 ? 传播时 stderr 应为空，实际: %q", errDirect)
	}

	_, errDeep := buildAndCompare("demo.run_deep", true)
	if !strings.Contains(errDeep, "... (省略中间 7 帧) ...") || !strings.Contains(errDeep, "71. src/demo/run_deep.dado") {
		t.Fatalf("70+1=71 帧深层递归应省略中间 7 帧并在第 71 帧落到 run_deep:\n%s", errDeep)
	}

	// 3. dado test 顶层 ? 失败（文本 / --data / --json，保持 4 字段 schema）
	tCode, _, tErr := runCLI("--dir", dir, "test", "demo.fail_cause_test")
	if tCode == 0 || !strings.Contains(tErr, "因果链 (cause):") || !strings.Contains(tErr, "[DB_CONN] refused") || !strings.Contains(tErr, "错误传播链 (?):") {
		t.Fatalf("fail_cause_test 应展示因果链与传播链: code=%d err=%s", tCode, tErr)
	}

	jCode, jOut, _ := runCLI("--dir", dir, "test", "demo.fail_chan_test", "--json")
	if jCode == 0 {
		t.Fatalf("fail_chan_test 应失败")
	}
	var parsed struct {
		OK      bool                      `json:"ok"`
		Results []map[string]any          `json:"results"`
	}
	if err := json.Unmarshal([]byte(jOut), &parsed); err != nil {
		t.Fatalf("test --json 输出不是合法 JSON: %v\n%s", err, jOut)
	}
	if len(parsed.Results) != 1 || len(parsed.Results[0]) != 4 {
		t.Fatalf("testItem 必须严格保持 4 字段 schema，实际: %v", parsed.Results)
	}
	errField, _ := parsed.Results[0]["error"].(string)
	if !strings.Contains(errField, "[demo.mid_domain]") || !strings.Contains(errField, "[demo.fail_chan_test]") {
		t.Fatalf("test --json error 字段缺少跨协程传播链:\n%s", errField)
	}

	dCode, dOut, _ := runCLI("--dir", dir, "test", "demo.fail_chan_test", "--data")
	if dCode == 0 || !strings.Contains(dOut, "错误传播链") {
		t.Fatalf("test --data 缺少传播链: code=%d out=%s", dCode, dOut)
	}
}

// TestM13_C2_CodecOptionalMissingFields 验证 C2：
// JSON 与 DDON 双格式覆盖普通 Record、匿名 rec、枚举记录变体、core.Fail 缺 cause、泛型 Wrap[int?] 与 Wrap[int]（必填仍报错），双端等价。
func TestM13_C2_CodecOptionalMissingFields(t *testing.T) {
	dir := makeTempProject(t, map[string]string{
		"dado.dado": `data dado.manifest "m13_c2"
dado.Manifest {
  name: "m13-c2",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
		"src/demo/patch.dado": `type demo.Patch "可选更新" {
  id: int,
  title: str?,
  note: str??,
}
`,
		"src/demo/action.dado": `type demo.Action "枚举记录变体" enum {
  Update { id: int, tag: str? },
  Noop,
}
`,
		"src/demo/wrap.dado": `type demo.Wrap[T] "泛型包装" {
  k: str,
  v: T,
}
`,
		"src/demo/dec_wrap.dado": `pack demo.dec_wrap[T] "泛型解码包装"
  in (raw: str, codec: core.Codec[T] = auto)
  out demo.Wrap[T]!
{
  json.decode[demo.Wrap[T]](raw)
}
`,
		"src/demo/dec_wrap_ddon.dado": `pack demo.dec_wrap_ddon[T] "泛型 DDON 解码包装"
  in (raw: str, codec: core.Codec[T] = auto)
  out demo.Wrap[T]!
{
  ddon.decode[demo.Wrap[T]](raw)
}
`,
		"src/demo/run.dado": `app demo.run "双端等价执行 C2 全场景"
  in ()
  out str!
{
  // 1. 普通 Record: JSON & DDON 省略 T? 与 T??
  let p1 = json.decode[demo.Patch]("{\"id\": 7}")?
  let p2 = ddon.decode[demo.Patch]("rec { id: 7 }")?
  let p3 = json.decode[demo.Patch]("{\"id\": 7, \"title\": null, \"note\": null}")?
  let want_p = demo.Patch { id: 7, title: none, note: none }
  if p1 != want_p || p2 != p1 || p3 != p1 {
    ret err(core.fail(code: "MISMATCH", msg: "patch"))
  }

  // 必填 id 缺失仍严格报 CODEC_MISSING_FIELD
  let miss_req = json.decode[demo.Patch]("{\"title\": \"x\"}")
  let req_code = match miss_req {
    ok(_) => "UNEXPECTED_OK",
    err(let f) => f.code,
  }
  if req_code != "CODEC_MISSING_FIELD" {
    ret err(core.fail(code: "MISMATCH", msg: req_code))
  }

  // 2. 匿名 rec { a: int? }
  let ar1 = json.decode[rec { a: int? }]("{}")?
  let ar2 = ddon.decode[rec { a: int? }]("rec {}")?
  if ar1.a != none || ar2.a != none {
    ret err(core.fail(code: "MISMATCH", msg: "anon"))
  }

  // 3. 枚举记录变体省略 tag: str?
  let ev1 = json.decode[demo.Action]("{\"$tag\": \"Update\", \"id\": 3}")?
  let ev2 = ddon.decode[demo.Action](".Update { id: 3 }")?
  let want_ev = demo.Action.Update { id: 3, tag: none }
  if ev1 != want_ev || ev2 != ev1 {
    ret err(core.fail(code: "MISMATCH", msg: "enum"))
  }

  // 4. core.Fail 缺 cause
  let cf1 = json.decode[core.Fail]("{\"code\": \"E1\", \"msg\": \"bad\"}")?
  let cf2 = ddon.decode[core.Fail]("rec { code: \"E1\", msg: \"bad\" }")?
  let want_cf = core.Fail { code: "E1", msg: "bad", cause: none }
  if cf1 != want_cf || cf2 != cf1 {
    ret err(core.fail(code: "MISMATCH", msg: "core.Fail"))
  }

  // 5. 泛型 pack 内 Wrap[int?] 缺键解为 none，Wrap[int] 缺键严格报 CODEC_MISSING_FIELD
  let w_opt1 = demo.dec_wrap[int?]("{\"k\": \"a\"}")?
  let w_opt2 = demo.dec_wrap_ddon[int?]("rec { k: \"a\" }")?
  let want_w = demo.Wrap[int?] { k: "a", v: none }
  if w_opt1 != want_w || w_opt2 != w_opt1 {
    ret err(core.fail(code: "MISMATCH", msg: "generic_opt"))
  }

  let w_req = demo.dec_wrap[int]("{\"k\": \"a\"}")
  let w_req_code = match w_req {
    ok(_) => "UNEXPECTED_OK",
    err(let f) => f.code,
  }
  if w_req_code != "CODEC_MISSING_FIELD" {
    ret err(core.fail(code: "MISMATCH", msg: w_req_code))
  }

  ok("C2_ALL_OK")
}
`,
	})

	iCode, iOut, iErr := runCLI("--dir", dir, "run", "demo.run")
	if iCode != 0 || strings.TrimSpace(iOut) != `ok("C2_ALL_OK")` {
		t.Fatalf("解释器 C2 失败: code=%d out=%q err=%s", iCode, iOut, iErr)
	}
	binName := "c2_bin"
	if stdruntime.GOOS == "windows" {
		binName += ".exe"
	}
	binPath := filepath.Join(t.TempDir(), binName)
	if bCode, bOut, bErr := runCLI("--dir", dir, "build", "demo.run", "-o", binPath); bCode != 0 {
		t.Fatalf("dado build C2 失败: code=%d out=%s err=%s", bCode, bOut, bErr)
	}
	nCode, nOut, nErr := runNativeBin(t, binPath, dir)
	if nCode != 0 || nOut != iOut {
		t.Fatalf("原生 C2 与解释器不一致: code=%d out=%q (want %q) err=%s", nCode, nOut, iOut, nErr)
	}
}

// TestM13_C3_ToolchainStdlibAndParserRecovery 验证 C3 全部 5 项工具链与标准库精修。
func TestM13_C3_ToolchainStdlibAndParserRecovery(t *testing.T) {
	// C3-3: 关键字误作标识符防解析雪崩（仅报 1 条清晰中文错，绝无 35+ 级联报错）
	t.Run("ParserKeywordRecoveryNoAvalanche", func(t *testing.T) {
		cases := []struct {
			name string
			src  string
			want string
		}{
			{
				name: "let_mut_out",
				src: `pack demo.bad "t" in () out int {
  let mut out = 1
  let a = 2
  let b = 3
  a + b
}`,
				want: `关键字 "out" 不能用作变量名`,
			},
			{
				name: "for_in_in",
				src: `pack demo.bad "t" in (xs: list[int]) out int {
  for in in xs {
    let _ = 1
  }
  0
}`,
				want: `关键字 "in" 不能用作循环变量名`,
			},
			{
				name: "fn_param_out",
				src: `pack demo.bad "t" in () out int {
  let f = fn(out: int) -> int { 1 }
  f(2)
}`,
				want: `关键字 "out" 不能用作参数名`,
			},
			{
				name: "match_let_kw",
				src: `pack demo.bad "t" in (x: int?) out int {
  match x {
    some(let out) => 1,
    none => 0,
  }
}`,
				want: `关键字 "out" 不能用作绑定变量名`,
			},
			{
				name: "type_field_kw",
				src: `type demo.Bad "t" {
  out: int,
  name: str,
}`,
				want: `关键字 "out" 不能用作字段名`,
			},
		}
		for _, tc := range cases {
			t.Run(tc.name, func(t *testing.T) {
				file := "src/demo/bad.dado"
				if tc.name == "type_field_kw" {
					file = "src/demo/bad.dado"
				}
				dir := makeTempProject(t, map[string]string{file: tc.src})
				code, _, errOut := runCLI("--dir", dir, "check")
				if code == 0 || !strings.Contains(errOut, tc.want) {
					t.Fatalf("%s 期望包含 %q，实际 code=%d err=%s", tc.name, tc.want, code, errOut)
				}
				lines := 0
				for _, ln := range strings.Split(strings.TrimSpace(errOut), "\n") {
					if strings.TrimSpace(ln) != "" {
						lines++
					}
				}
				if lines > 2 {
					t.Fatalf("%s 发生解析雪崩（共 %d 行错误）:\n%s", tc.name, lines, errOut)
				}
			})
		}
	})

	// C3-4: dado find 封面卡紧凑展示 defaults
	t.Run("FindCompactDefaults", func(t *testing.T) {
		dir := makeTempProject(t, map[string]string{
			"src/demo/item.dado": `type demo.Item "带 defaults 的类型" {
  id: int,
}
defaults {
  core.Display: demo.item_disp,
  core.Ord: demo.item_ord,
}`,
			"src/demo/plain.dado": `type demo.Plain "无 defaults 的类型" { v: int }`,
			"src/demo/item_disp.dado": `data demo.item_disp "展示"
core.Display[demo.Item] { to_str: fn(x: demo.Item) -> str { int.to_str(x.id) } }`,
			"src/demo/item_ord.dado": `data demo.item_ord "排序"
core.Ord[demo.Item] { cmp: fn(a: demo.Item, b: demo.Item) -> int { a.id - b.id } }`,
		})

		code, out, errOut := runCLI("--dir", dir, "find", "demo.Item")
		if code != 0 {
			t.Fatalf("find 失败: code=%d err=%s", code, errOut)
		}
		if !strings.Contains(out, "[defaults: core.Display, core.Ord]") {
			t.Fatalf("find 封面卡缺少紧凑 defaults 标签:\n%s", out)
		}

		_, plainOut, _ := runCLI("--dir", dir, "find", "demo.Plain")
		if strings.Contains(plainOut, "[defaults:") {
			t.Fatalf("无 defaults 的类型不应输出 [defaults:]:\n%s", plainOut)
		}

		_, dataOut, _ := runCLI("--dir", dir, "find", "--data", "demo.Item")
		if !strings.Contains(dataOut, `defaults: list { "core.Display", "core.Ord" }`) {
			t.Fatalf("find --data 缺少 defaults 字段:\n%s", dataOut)
		}

		_, jsonOut, _ := runCLI("--dir", dir, "find", "--json", "demo.Item")
		if !strings.Contains(jsonOut, `"defaults"`) || !strings.Contains(jsonOut, `"core.Display"`) {
			t.Fatalf("find --json 缺少 defaults 字段:\n%s", jsonOut)
		}
	})

	// C3-5: dado init --lib 两种参数顺序 + 安全领域名推导 + --help 清晰说明
	t.Run("InitLibAndHelp", func(t *testing.T) {
		// 帮助文案检查
		hCode, hOut, _ := runCLI("--help")
		if hCode != 0 || !strings.Contains(hOut, "原地初始化") || !strings.Contains(hOut, "--lib") {
			t.Fatalf("dado --help 缺少原地初始化与 --lib 说明:\n%s", hOut)
		}
		ihCode, ihOut, _ := runCLI("init", "--help")
		if ihCode != 0 || !strings.Contains(ihOut, "原地初始化") || !strings.Contains(ihOut, "--lib") {
			t.Fatalf("dado init --help 缺少原地初始化与 --lib 说明:\n%s", ihOut)
		}

		// 1) dado init my-http --lib -> 领域名 my_http
		d1 := t.TempDir()
		if code, _, errOut := runCLI("--dir", d1, "init", "my-http", "--lib"); code != 0 {
			t.Fatalf("init my-http --lib 失败: code=%d err=%s", code, errOut)
		}
		if _, err := os.Stat(filepath.Join(d1, "src", "my_http", "hello.dado")); err != nil {
			t.Fatalf("期望生成 src/my_http/hello.dado: %v", err)
		}
		if _, err := os.Stat(filepath.Join(d1, "src", "main")); !os.IsNotExist(err) {
			t.Fatalf("--lib 不应生成 src/main")
		}
		for _, sub := range [][]string{{"fmt", "--check"}, {"check"}, {"test"}} {
			args := append([]string{"--dir", d1}, sub...)
			if code, out, errOut := runCLI(args...); code != 0 {
				t.Fatalf("my-http %v 失败: code=%d out=%s err=%s", sub, code, out, errOut)
			}
		}

		// 2) dado init --lib core (撞 stdlib 领域名 -> 回退 pkg)
		d2 := t.TempDir()
		if code, _, errOut := runCLI("--dir", d2, "init", "--lib", "core"); code != 0 {
			t.Fatalf("init --lib core 失败: code=%d err=%s", code, errOut)
		}
		if _, err := os.Stat(filepath.Join(d2, "src", "pkg", "hello.dado")); err != nil {
			t.Fatalf("撞 stdlib 领域名 core 应回退 src/pkg/hello.dado: %v", err)
		}
		for _, sub := range [][]string{{"fmt", "--check"}, {"check"}, {"test"}} {
			args := append([]string{"--dir", d2}, sub...)
			if code, out, errOut := runCLI(args...); code != 0 {
				t.Fatalf("core-lib %v 失败: code=%d out=%s err=%s", sub, code, out, errOut)
			}
		}

		// 3) dado init --lib internal & --lib match (避开 internal 与关键字 -> 回退 pkg)
		for _, bad := range []string{"internal", "match", "123"} {
			d := t.TempDir()
			if code, _, errOut := runCLI("--dir", d, "init", "--lib", bad); code != 0 {
				t.Fatalf("init --lib %s 失败: code=%d err=%s", bad, code, errOut)
			}
			if _, err := os.Stat(filepath.Join(d, "src", "pkg", "hello.dado")); err != nil {
				t.Fatalf("init --lib %s 应安全回退 src/pkg/hello.dado: %v", bad, err)
			}
		}
	})

	// C3-6: str.to_lower / str.to_upper（ASCII + Unicode + 纯度）与 json.escape_str O(N) 长串正确性
	t.Run("StrCaseAndJsonEscapeON", func(t *testing.T) {
		dir := makeTempProject(t, map[string]string{
			"src/demo/run.dado": `app demo.run "双端验证 str.to_lower/to_upper 与长串 json.escape_str"
  in ()
  out str!
{
  if str.to_lower("Hello, DADO!") != "hello, dado!" {
    ret err(core.fail(code: "FAIL", msg: "to_lower ascii"))
  }
  if str.to_upper("Hello, dado!") != "HELLO, DADO!" {
    ret err(core.fail(code: "FAIL", msg: "to_upper ascii"))
  }
  if str.to_lower("ÜBER-Σ") != "über-σ" {
    ret err(core.fail(code: "FAIL", msg: "to_lower uni"))
  }
  if str.to_upper("über-σ") != "ÜBER-Σ" {
    ret err(core.fail(code: "FAIL", msg: "to_upper uni"))
  }

  // 构造 8000 字符含引号/反斜杠/换行的长串验证 json.escape_str O(N) 与往返正确性
  let mut chunks: list[str] = list {}
  let mut i = 0
  while i < 1000 {
    list.push(mut items: chunks, val: "ab\"c\\d\ne")
    i = i + 1
  }
  let big = str.join(items: chunks, sep: "")
  let enc = json.encode(big)
  let dec = json.decode[str](enc)?
  if dec != big {
    ret err(core.fail(code: "FAIL", msg: "json escape roundtrip"))
  }
  ok("C3_6_OK")
}
`,
			"src/demo/pure_test.dado": `test demo.pure_test "验证 str.to_lower/to_upper 为纯计算" {
  assert.is_pure(str.to_lower)
  assert.is_pure(str.to_upper)
}
`,
		})

		if code, out, errOut := runCLI("--dir", dir, "test"); code != 0 {
			t.Fatalf("pure_test 失败: code=%d out=%s err=%s", code, out, errOut)
		}
		iCode, iOut, iErr := runCLI("--dir", dir, "run", "demo.run")
		if iCode != 0 || strings.TrimSpace(iOut) != `ok("C3_6_OK")` {
			t.Fatalf("解释器 C3-6 失败: code=%d out=%q err=%s", iCode, iOut, iErr)
		}
		binName := "c3_6_bin"
		if stdruntime.GOOS == "windows" {
			binName += ".exe"
		}
		binPath := filepath.Join(t.TempDir(), binName)
		if bCode, bOut, bErr := runCLI("--dir", dir, "build", "demo.run", "-o", binPath); bCode != 0 {
			t.Fatalf("dado build C3-6 失败: code=%d out=%s err=%s", bCode, bOut, bErr)
		}
		nCode, nOut, nErr := runNativeBin(t, binPath, dir)
		if nCode != 0 || nOut != iOut {
			t.Fatalf("原生 C3-6 失败: code=%d out=%q (want %q) err=%s", nCode, nOut, iOut, nErr)
		}
	})
}
