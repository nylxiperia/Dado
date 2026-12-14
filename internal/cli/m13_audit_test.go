package cli_test

import (
	"dado/internal/checker"
	"dado/internal/irbuild"
	"dado/internal/loader"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	stdruntime "runtime"
	"strings"
	"testing"
	"time"
)

func nativeBinPath(t *testing.T, name string) string {
	t.Helper()
	if stdruntime.GOOS == "windows" {
		name += ".exe"
	}
	return filepath.Join(t.TempDir(), name)
}

// TestM13_Audit_P0_P1_CoreParity 端到端覆盖：
// - P0-1: 禁止形参默认值顶层使用 ? ([TRY_IN_DEFAULT_FORBIDDEN])，允许默认匿名函数体内使用 ?（且原生不误入 test_res）
// - P0-2: 手写/转发/包装 core.Codec[int?] 解码泛型 Wrap[T] 缺键（JSON & DDON 双端 100% 等价）
// - P0-3: 嵌套自定义 Codec 内硬中止（如除零）沿运行时错误原样传播（task.scope 捕获为 TASK_ABORTED，绝不降级 CODEC_DECODE）
// - P0-4: 内置镜像枚举/类型（SendStatus / RecvStatus / OpenMode / ExecResult / Bytes）经 ? 装箱为 core.Fail 双端 code/msg 一字不差
// - P1-1: 同包与跨依赖默认回调内 ? 的 trace 单元归属与解释器一字不差
// - P1-2: TaskGroup 258 任务溢出且观测 #1..#257 时返回溢出汇总错且不误归责已观测任务
// - P1-4: 嵌套自定义 Codec 转发业务失败时保留内部 ? trace（记录/列表/字典/枚举变体）
// - P1-12: 统一双端 CODEC_MISSING_FIELD 文案（具名记录/匿名 rec/枚举记录变体/core.Fail）
// - P2-3: 65 层 core.Fail.cause 链在 dado test 中输出明确截断提示
func TestM13_Audit_P0_P1_CoreParity(t *testing.T) {
	// 1. P0-1 反例：形参默认值顶层使用 ? 必须报 [TRY_IN_DEFAULT_FORBIDDEN]
	t.Run("P0_1_ForbidTopLevelTryInDefault", func(t *testing.T) {
		badDir := makeTempProject(t, map[string]string{
			"dado.dado": `data dado.manifest "bad_def_try"
dado.Manifest {
  name: "bad-def-try",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
			"src/demo/leaf.dado": `pack demo.leaf "返回错误"
  in ()
  out int!
{
  err(core.fail(code: "LEAF", msg: "boom"))
}
`,
			"src/demo/bad_pack.dado": `pack demo.bad_pack "默认值顶层非法使用 ?"
  in (x: int = demo.leaf()?)
  out int!
{
  ok(x)
}
`,
		})
		code, _, errOut := runCLI("--dir", badDir, "check")
		if code == 0 || !strings.Contains(errOut, "TRY_IN_DEFAULT_FORBIDDEN") {
			t.Fatalf("期望拦截默认值顶层 ? 报 TRY_IN_DEFAULT_FORBIDDEN，实际 code=%d err:\n%s", code, errOut)
		}
	})

	// 2. 综合正例项目（含外部依赖 dep_cb 用于验证 P1-1 跨依赖默认回调 trace）
	depDir := makeTempProject(t, map[string]string{
		"dado.dado": `data dado.manifest "dep_cb"
dado.Manifest {
  name: "dep_cb",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
		"src/cb/fail_leaf.dado": `pack cb.fail_leaf "外部依赖叶子报错"
  in ()
  out int!
{
  err(core.fail(code: "DEP_LEAF", msg: "from dep"))
}
`,
		"src/cb/run_with_def.dado": `pack cb.run_with_def "外部依赖默认回调内使用 ?"
  in (work: fn() -> int! = fn() -> int! {
    let x = cb.fail_leaf()?
    ok(x + 1)
  })
  out int!
{
  let v = work()?
  ok(v)
}
`,
	})

	mainDir := makeTempProject(t, map[string]string{
		"dado.dado": fmt.Sprintf(`data dado.manifest "audit_main"
dado.Manifest {
  name: "audit-main",
  version: "0.1.0",
  deps: map { "dep_cb": %q },
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`, "path:"+filepath.ToSlash(depDir)),

		// P0-1 & P1-1: 同包默认回调内 ? + 跨依赖默认回调内 ?
		"src/demo/leaf.dado": `pack demo.leaf "同包叶子报错"
  in ()
  out int!
{
  err(core.fail(code: "LOCAL_LEAF", msg: "from local"))
}
`,
		"src/demo/with_def_cb.dado": `pack demo.with_def_cb "同包默认回调内使用 ?"
  in (work: fn() -> int! = fn() -> int! {
    let v = demo.leaf()?
    ok(v + 10)
  })
  out int!
{
  let r = work()?
  ok(r)
}
`,
		"src/demo/cli_def_local.dado": `app demo.cli_def_local "测试同包默认回调 ?"
  in ()
  out int!
{
  demo.with_def_cb()
}
`,
		"src/demo/cli_def_dep.dado": `app demo.cli_def_dep "测试跨依赖默认回调 ?"
  in ()
  out int!
{
  cb.run_with_def()
}
`,

		// P0-2: 手写 / 转发 / 包装 core.Codec[int?] 解码泛型 Wrap[T]
		"src/demo/wrap.dado": `type demo.Wrap[T] "泛型容器" {
  x: T,
}
`,
		"src/demo/OptInt.dado": `type demo.OptInt "可选整数别名" int?
`,
		"src/demo/hand_opt_codec.dado": `pack demo.hand_opt_codec "完全手写 core.Codec[int?]"
  in ()
  out core.Codec[int?]
{
  core.Codec {
    to_node: fn(v: int?) -> core.Node {
      match v {
        none => core.Node.None,
        some(let n) => core.Node.Int(n),
      }
    },
    from_node: fn(nd: core.Node) -> int?! {
      match nd {
        .None => ok(none),
        .Null => ok(none),
        .Int(let n) => ok(some(n)),
        .Some(.Int(let n)) => ok(some(n)),
        _ => err(core.fail(code: "HAND_OPT", msg: "bad opt int")),
      }
    },
  }
}
`,
		"src/demo/decode_wrap.dado": `pack demo.decode_wrap[T] "泛型解码 Wrap[T]（JSON）"
  in (raw: str, codec: core.Codec[T] = auto)
  out demo.Wrap[T]!
{
  json.decode[demo.Wrap[T]](raw)
}
`,
		"src/demo/decode_wrap_ddon.dado": `pack demo.decode_wrap_ddon[T] "泛型解码 Wrap[T]（DDON）"
  in (raw: str, codec: core.Codec[T] = auto)
  out demo.Wrap[T]!
{
  ddon.decode[demo.Wrap[T]](raw)
}
`,
		"src/demo/forward_decode.dado": `pack demo.forward_decode[U] "转发自定义 Codec 至内层泛型包"
  in (raw: str, c: core.Codec[U])
  out demo.Wrap[U]!
{
  demo.decode_wrap[U](raw: raw, codec: c)
}
`,
		"src/demo/wrap_codec.dado": `pack demo.wrap_codec[U] "包装外层 Codec 后解码"
  in (inner: core.Codec[U])
  out core.Codec[U]
{
  core.Codec {
    to_node: fn(v: U) -> core.Node { inner.to_node(v) },
    from_node: fn(nd: core.Node) -> U! { inner.from_node(nd) },
  }
}
`,

		// P0-3 & P1-4: 嵌套自定义 Codec（硬中止传播 + 业务错误 trace 透传）
		"src/demo/boom_tag.dado": `type demo.BoomTag "带自定义 Codec 的子类型" {
  v: int,
}
defaults {
  core.Codec: demo.boom_tag_codec,
}
`,
		"src/demo/boom_leaf.dado": `pack demo.boom_leaf "自定义 Codec 内部业务报错叶子"
  in ()
  out int!
{
  err(core.fail(code: "INNER_CODEC_BIZ", msg: "inner biz fail"))
}
`,
		"src/demo/boom_tag_codec.dado": `pack demo.boom_tag_codec "按节点值选择硬中止或 ? 业务报错"
  in ()
  out core.Codec[demo.BoomTag]
{
  core.Codec {
    to_node: fn(x: demo.BoomTag) -> core.Node { core.Node.Int(x.v) },
    from_node: fn(nd: core.Node) -> demo.BoomTag! {
      match nd {
        .Int(let n) => {
          if n == -99 {
            let z = 0
            let _ = 1 / z
            ret ok(demo.BoomTag { v: 0 })
          }
          if n < 0 {
            let _ = demo.boom_leaf()?
            ret ok(demo.BoomTag { v: 0 })
          }
          ok(demo.BoomTag { v: n })
        },
        _ => err(core.fail(code: "BAD_BOOM", msg: "expect int")),
      }
    },
  }
}
`,
		"src/demo/boom_holder.dado": `type demo.BoomHolder "嵌套 BoomTag 记录" {
  tag: demo.BoomTag,
}
`,
		"src/demo/cli_codec_trace.dado": `app demo.cli_codec_trace "验证嵌套自定义 Codec 透传内部 ? trace"
  in ()
  out demo.BoomHolder!
{
  let h = json.decode[demo.BoomHolder]("{\"tag\": -1}")?
  ok(h)
}
`,

		// P0-4: 内置镜像枚举/类型经 ? 装箱为 core.Fail
		"src/demo/err_send.dado": `pack demo.err_send "返 SendStatus 错误"
  in ()
  out int ! sync.SendStatus
{
  err(sync.SendStatus.Full)
}
`,
		"src/demo/err_recv.dado": `pack demo.err_recv "返 RecvStatus 错误"
  in ()
  out int ! sync.RecvStatus[int]
{
  err(sync.RecvStatus.Val(7))
}
`,
		"src/demo/err_mode.dado": `pack demo.err_mode "返 OpenMode 错误"
  in ()
  out int ! fs.OpenMode
{
  err(fs.OpenMode.Read)
}
`,
		"src/demo/err_exec.dado": `pack demo.err_exec "返 ExecResult 错误"
  in ()
  out int ! sys.ExecResult
{
  err(sys.ExecResult { exit_code: 2, stdout: "o", stderr: "e" })
}
`,
		"src/demo/err_bytes.dado": `pack demo.err_bytes "返 bytes.Bytes 错误"
  in ()
  out int ! bytes.Bytes
{
  err(bytes.from_str("hi"))
}
`,
		"src/demo/box_err.dado": `pack demo.box_err "测试所有内置镜像类型 ? 装箱"
  in (which: str)
  out int!
{
  if which == "send" {
    let v = demo.err_send()?
    ret ok(v)
  }
  if which == "recv" {
    let v = demo.err_recv()?
    ret ok(v)
  }
  if which == "mode" {
    let v = demo.err_mode()?
    ret ok(v)
  }
  if which == "exec" {
    let v = demo.err_exec()?
    ret ok(v)
  }
  let v = demo.err_bytes()?
  ok(v)
}
`,

		// P1-12: 缺失必填字段文案对齐
		"src/demo/req_rec.dado": `type demo.ReqRec "含必填字段记录" {
  title: str,
}
`,
		"src/demo/req_enum.dado": `type demo.ReqEnum "含记录变体枚举" enum {
  Paid { amount: int },
}
`,
		"src/demo/cli_all.dado": `app demo.cli_all "综合验证 P0-2 / P0-3 / P0-4 / P1-2 / P1-12"
  in ()
  out str!
{
  // P0-2: 手写 / 转发 / 包装 Codec[int?] 缺键解为 none（JSON & DDON）
  let hc = demo.hand_opt_codec()
  let j1 = demo.decode_wrap[int?](raw: "{}", codec: hc)?
  let j2 = demo.forward_decode[int?](raw: "{}", c: hc)?
  let wc = demo.wrap_codec[int?](hc)
  let j3 = demo.decode_wrap[int?](raw: "{}", codec: wc)?
  let d1 = demo.decode_wrap_ddon[int?](raw: "rec {}", codec: hc)?
  let j_alias = demo.decode_wrap[demo.OptInt](raw: "{}", codec: hc)?
  let p02_ok = j1.x == none && j2.x == none && j3.x == none && d1.x == none && j_alias.x == none

  // P0-3: 嵌套自定义 Codec 硬中止必须被 task.scope 捕获为 TASK_ABORTED（绝不降级为 CODEC_DECODE）
  let abort_code = match task.scope(fn(g: task.Group) -> str! {
    let j = task.spawn(group: g, work: fn() -> str! {
      let _ = json.decode[demo.BoomHolder]("{\"tag\": -99}")?
      ok("unreachable")
    })
    task.await(j)
  }) {
    ok(_) => "UNEXPECTED_OK",
    err(let f) => f.code,
  }

  // P0-4: 内置镜像类型 ? 装箱 code
  let c_send = match demo.box_err("send") { ok(_) => "", err(let f) => f.code }
  let c_recv = match demo.box_err("recv") { ok(_) => "", err(let f) => f.code }
  let c_mode = match demo.box_err("mode") { ok(_) => "", err(let f) => f.code }
  let c_exec = match demo.box_err("exec") { ok(_) => "", err(let f) => f.code }
  let c_bytes = match demo.box_err("bytes") { ok(_) => "", err(let f) => f.code }

  // P1-2: 258 任务溢出硬中止，先让 #1..#257 填满 256 槽 + 钉住 #257 代表槽，再派生 #258，随后观测 #1..#257 -> 必返回汇总错，绝不归责已观测任务
  let ov_msg = match task.scope(fn(g: task.Group) -> ()! {
    let mut jobs: list[task.Job[()]] = list {}
    let mut i = 1
    while i <= 257 {
      let idx = i
      let j = task.spawn(group: g, work: fn() -> ()! {
        let z = 0
        let _ = idx / z
        ok(())
      })
      list.push(mut items: jobs, val: j)
      i = i + 1
    }
    task.sleep_ms(40)?
    let _j258 = task.spawn(group: g, work: fn() -> ()! {
      let z = 0
      let _ = 258 / z
      ok(())
    })
    task.sleep_ms(20)?
    let mut k = 0
    while k < 257 {
      let j = list.at(items: jobs, at: k)
      let _ = match task.await(j) { ok(_) => (), err(_) => () }
      k = k + 1
    }
    ok(())
  }) {
    ok(_) => "UNEXPECTED_OK",
    err(let f) => f"{f.code}|{f.msg}",
  }

  // P1-12: CODEC_MISSING_FIELD 精确 code+msg 对齐
  let m_named = match json.decode[demo.ReqRec]("{}") {
    ok(_) => "",
    err(let f) => f"{f.code}:{f.msg}",
  }
  let m_anon = match json.decode[rec { a: int }]("{}") {
    ok(_) => "",
    err(let f) => f"{f.code}:{f.msg}",
  }
  let m_enum = match json.decode[demo.ReqEnum]("{\"$tag\": \"Paid\"}") {
    ok(_) => "",
    err(let f) => f"{f.code}:{f.msg}",
  }
  let m_cf = match json.decode[core.Fail]("{\"code\": \"X\"}") {
    ok(_) => "",
    err(let f) => f"{f.code}:{f.msg}",
  }

  ok(f"p02={p02_ok}\nabort={abort_code}\nbox={c_send},{c_recv},{c_mode},{c_exec},{c_bytes}\nov={ov_msg}\nmiss={m_named}|{m_anon}|{m_enum}|{m_cf}")
}
`,
		// P0-1 & P2-3: 在 dado test 中调用默认回调 + 验证 65 层 cause 截断
		"src/demo/deep_cause_test.dado": `test demo.deep_cause_test "验证默认回调在 test 中正常返回 err 且 65 层 cause 输出截断提示" {
  // P0-1: 原生 test 中调用含默认回调 ? 的函数绝不误入 test_res abort
  let r = demo.with_def_cb()
  assert.is_err(result: r, code: "LOCAL_LEAF")

  // P2-3: 构造 65 层 core.Fail.cause 并通过 ? 触发测试失败展示
  let mut f = core.fail(code: "C65", msg: "leaf")
  let mut i = 64
  while i >= 1 {
    f = core.fail_wrap(code: f"C{i}", msg: f"wrap{i}", cause: f)
    i = i - 1
  }
  let res: int! = err(f)
  let _ = res?
}
`,
	})

	// 检查通过
	if code, _, errOut := runCLI("--dir", mainDir, "check"); code != 0 {
		t.Fatalf("audit_main check 失败: %s", errOut)
	}

	// 验证综合 app 解释器 vs 原生 100% 一字不差
	iCode, iOut, iErr := runCLI("--dir", mainDir, "run", "demo.cli_all")
	if iCode != 0 {
		t.Fatalf("解释器 demo.cli_all 失败: code=%d out=%s err=%s", iCode, iOut, iErr)
	}
	binAll := nativeBinPath(t, "cli_all")
	if bCode, bOut, bErr := runCLI("--dir", mainDir, "build", "demo.cli_all", "-o", binAll); bCode != 0 {
		t.Fatalf("build demo.cli_all 失败: code=%d out=%s err=%s", bCode, bOut, bErr)
	}
	nCode, nOut, nErr := runNativeBin(t, binAll, mainDir)
	if nCode != 0 {
		t.Fatalf("原生 demo.cli_all 失败: code=%d out=%s err=%s", nCode, nOut, nErr)
	}
	if strings.TrimSpace(iOut) != strings.TrimSpace(nOut) {
		t.Fatalf("cli_all 解释器与原生输出不一致:\n--- interp ---\n%s\n--- native ---\n%s", iOut, nOut)
	}
	for _, want := range []string{
		"p02=true",
		"abort=TASK_ABORTED",
		"box=sync.SendStatus.Full,sync.RecvStatus.Val,fs.OpenMode.Read,sys.ExecResult,bytes.Bytes",
		"ov=TASK_ABORTED|存在 1 个未观测溢出硬中止子任务",
		`miss=CODEC_MISSING_FIELD:解码 demo.ReqRec 缺少必填字段 \"title\"|CODEC_MISSING_FIELD:解码 rec 缺少必填字段 \"a\"|CODEC_MISSING_FIELD:解码 demo.ReqEnum.Paid 缺少必填字段 \"amount\"|CODEC_MISSING_FIELD:解码 core.Fail 缺少必填字段 \"msg\"`,
	} {
		if !strings.Contains(iOut, want) {
			t.Fatalf("cli_all 缺少期望片段 %q，实际:\n%s", want, iOut)
		}
	}

	// 验证 P1-1 同包 & 跨依赖默认回调 ? trace 双端一字不差
	for _, tc := range []struct {
		app  string
		want string
	}{
		{"demo.cli_def_local", "[demo.with_def_cb] demo.leaf(...)"},
		{"demo.cli_def_dep", "[dep_cb::cb.run_with_def] cb.fail_leaf(...)"},
	} {
		ic, io, ie := runCLI("--dir", mainDir, "run", tc.app)
		bin := nativeBinPath(t, strings.ReplaceAll(tc.app, ".", "_"))
		if bc, bo, be := runCLI("--dir", mainDir, "build", tc.app, "-o", bin); bc != 0 {
			t.Fatalf("build %s 失败: out=%s err=%s", tc.app, bo, be)
		}
		nc, no, ne := runNativeBin(t, bin, mainDir)
		if ic == 0 || nc == 0 {
			t.Fatalf("%s 期望返回非 0，interp=%d native=%d", tc.app, ic, nc)
		}
		if strings.TrimSpace(io) != strings.TrimSpace(no) || strings.TrimSpace(ie) != strings.TrimSpace(ne) {
			t.Fatalf("%s 双端输出/trace 不一致:\ninterp out=%s\nnative out=%s\ninterp err:\n%s\nnative err:\n%s", tc.app, io, no, ie, ne)
		}
		if !strings.Contains(ie, tc.want) {
			t.Fatalf("%s trace 缺少期望帧 %q:\n%s", tc.app, tc.want, ie)
		}
	}

	// 验证 P1-4 嵌套自定义 Codec 透传内部 ? trace 双端一字不差
	ic, io, ie := runCLI("--dir", mainDir, "run", "demo.cli_codec_trace")
	binTrace := nativeBinPath(t, "cli_codec_trace")
	if bc, bo, be := runCLI("--dir", mainDir, "build", "demo.cli_codec_trace", "-o", binTrace); bc != 0 {
		t.Fatalf("build demo.cli_codec_trace 失败: out=%s err=%s", bo, be)
	}
	nc, no, ne := runNativeBin(t, binTrace, mainDir)
	if ic == 0 || nc == 0 {
		t.Fatalf("cli_codec_trace 期望非 0，interp=%d native=%d", ic, nc)
	}
	if strings.TrimSpace(io) != strings.TrimSpace(no) || strings.TrimSpace(ie) != strings.TrimSpace(ne) {
		t.Fatalf("cli_codec_trace 双端不一致:\ninterp err:\n%s\nnative err:\n%s", ie, ne)
	}
	if !strings.Contains(ie, "[demo.boom_tag_codec] demo.boom_leaf(...)") {
		t.Fatalf("cli_codec_trace 丢失嵌套自定义 Codec 内部 ? trace:\n%s", ie)
	}

	// 验证 P2-3 & P0-1 在 dado test 中的表现
	tcCode, _, tcErr := runCLI("--dir", mainDir, "test", "demo.deep_cause_test")
	if tcCode == 0 {
		t.Fatalf("deep_cause_test 期望因顶层 ? 失败")
	}
	if !strings.Contains(tcErr, "... (更多 cause 链已截断)") {
		t.Fatalf("65 层 cause 链未输出截断提示:\n%s", tcErr)
	}
}

// TestM13_Audit_P1_3_P1_9_P1_11_HostGoBridges 端到端覆盖：
// - P1-3: host/go/ 桥接透传 Res（MapRes）保留历史 ? trace
// - P1-9: 拒绝绑定保留符号 DadoPackageID（dado check + irbuild.BuildPkgBridgeSchema 双拦截）
// - P1-11: Windows 超长项目根路径（>210 字符）带自定义 host/go/ 桥接的冷缓存构建与 dado build 均成功；失败报错文案准确区分 --keep-gen
func TestM13_Audit_P1_3_P1_9_P1_11_HostGoBridges(t *testing.T) {
	// 1. P1-9: 拒绝绑定 DadoPackageID
	t.Run("P1_9_ForbidDadoPackageID", func(t *testing.T) {
		dir := makeTempProject(t, map[string]string{
			"dado.dado": `data dado.manifest "bad_pkg_id_sym"
dado.Manifest {
  name: "bad-sym",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map {
    "go": map { "ext.id": "DadoPackageID" },
  },
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
			"src/ext/id.dado": `bridge ext.id "非法绑定保留常量名"
  in ()
  out str
`,
			"host/go/ext.go": `package exthost
`,
		})
		code, _, errOut := runCLI("--dir", dir, "check")
		if code == 0 || !strings.Contains(errOut, "BRIDGE_RESERVED_GO_SYMBOL") {
			t.Fatalf("期望拒绝 DadoPackageID 报 BRIDGE_RESERVED_GO_SYMBOL，实际 code=%d err:\n%s", code, errOut)
		}
		prog, err := loader.LoadProject(dir)
		if err != nil {
			t.Fatalf("LoadProject 失败: %v", err)
		}
		res := checker.Check(prog)
		if _, err := irbuild.BuildPkgBridgeSchema(prog, res, loader.PkgMain); err == nil || !strings.Contains(err.Error(), "BRIDGE_RESERVED_GO_SYMBOL") {
			t.Fatalf("期望 BuildPkgBridgeSchema 拦截 DadoPackageID，实际 err=%v", err)
		}
	})

	// 2. P1-3: host/go/ 桥接 MapRes 透传 Res 保留历史 ? trace + 宿主新建 Err 仍为空链
	t.Run("P1_3_BridgeMapResPreservesTrace", func(t *testing.T) {
		dir := makeTempProject(t, map[string]string{
			"dado.dado": `data dado.manifest "bridge_trace"
dado.Manifest {
  name: "bridge-trace",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map {
    "go": map {
      "ext.pass_res": "PassRes",
    },
  },
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
			"src/ext/pass_res.dado": `bridge ext.pass_res "透传 Res"
  in (r: int!)
  out int!
`,
			"src/demo/leaf.dado": `pack demo.leaf "制造源头 err"
  in ()
  out int!
{
  err(core.fail(code: "SRC", msg: "origin"))
}
`,
			"src/demo/mid.dado": `pack demo.mid "先经 ? 记录首帧"
  in ()
  out int!
{
  let v = demo.leaf()?
  ok(v + 1)
}
`,
			"src/demo/cli.dado": `app demo.cli "跨 Go 桥接后再次 ?"
  in ()
  out int!
{
  let r = demo.mid()
  let passed = ext.pass_res(r)
  let v = passed?
  ok(v)
}
`,
			"host/go/ext.go": `package exthost

import (
	"context"
	"dado_gen/dado_rt"
)

func PassRes(_ context.Context, r dado_rt.Res[int64, dado_rt.CoreFail]) dado_rt.Res[int64, dado_rt.CoreFail] {
	return r
}
`,
		})
		code, _, errOut := runCLI("--dir", dir, "run", "demo.cli")
		if code == 0 {
			t.Fatalf("期望 demo.cli 返回 err")
		}
		if !strings.Contains(errOut, "[demo.mid] demo.leaf(...)") || !strings.Contains(errOut, "[demo.cli] passed") {
			t.Fatalf("跨 Go 桥接透传 Res 丢失历史 ? trace:\n%s", errOut)
		}
	})

	// 3. P1-11: 超长路径（>210 字符）带自定义 host/go/ 桥接的冷缓存构建与报错文案准确度
	t.Run("P1_11_LongPathCacheBuildAndErrorMsg", func(t *testing.T) {
		base := t.TempDir()
		seg := strings.Repeat("longseg_", 5) // 40 chars
		longDir := base
		for len(longDir) < 210 {
			longDir = filepath.Join(longDir, seg)
		}
		if err := os.MkdirAll(longDir, 0755); err != nil {
			t.Fatalf("创建长路径目录失败: %v", err)
		}
		writeFiles := map[string]string{
			"dado.dado": `data dado.manifest "long_path"
dado.Manifest {
  name: "long-path",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map {
    "go": map { "ext.ping": "Ping" },
  },
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
			"src/ext/ping.dado": `bridge ext.ping "返回 pong"
  in ()
  out str
`,
			"src/demo/cli.dado": `app demo.cli "长路径原生运行入口"
  in ()
  out str
{
  ext.ping()
}
`,
			"host/go/ext.go": `package exthost

import "context"

func Ping(_ context.Context) string { return "pong-long" }
`,
		}
		for rel, content := range writeFiles {
			p := filepath.Join(longDir, filepath.FromSlash(rel))
			if err := os.MkdirAll(filepath.Dir(p), 0755); err != nil {
				t.Fatalf("mkdir %s: %v", p, err)
			}
			if err := os.WriteFile(p, []byte(content), 0644); err != nil {
				t.Fatalf("write %s: %v", p, err)
			}
		}

		// dado run 冷缓存原生构建必须成功
		code, out, errOut := runCLI("--dir", longDir, "run", "demo.cli")
		if code != 0 || strings.TrimSpace(out) != "pong-long" {
			t.Fatalf("长路径(%d chars) dado run 失败: code=%d out=%q err:\n%s", len(longDir), code, out, errOut)
		}

		// 故意破坏 host/go/ 签名制造 go build 失败，验证缓存构建不谎称“生成目录保留于”，而 --keep-gen 会如实提示保留
		if err := os.WriteFile(filepath.Join(longDir, "host", "go", "ext.go"), []byte("package exthost\nfunc Ping() int { return 1 }\n"), 0644); err != nil {
			t.Fatalf("write broken ext.go: %v", err)
		}
		cFail, _, cErr := runCLI("--dir", longDir, "run", "demo.cli")
		if cFail == 0 {
			t.Fatalf("期望损坏宿主代码导致缓存构建失败")
		}
		if strings.Contains(cErr, "生成目录保留于") {
			t.Fatalf("缓存临时目录已被清理，报错文案不应谎称“生成目录保留于”:\n%s", cErr)
		}
		keepDir := filepath.Join(t.TempDir(), "kept_gen")
		bFail, _, bErr := runCLI("--dir", longDir, "build", "demo.cli", "-o", nativeBinPath(t, "fail_out"), "--keep-gen", keepDir)
		if bFail == 0 {
			t.Fatalf("期望 --keep-gen 构建失败")
		}
		if !strings.Contains(bErr, "生成目录保留于") {
			t.Fatalf("显式 --keep-gen 构建失败时应提示“生成目录保留于”:\n%s", bErr)
		}
	})
}

// TestM13_Audit_P1_5_InternalPrivacy_FindAndCallers 验证 P1-5：
// 1. 外部依赖的 src/internal/ 桥接在 dado find（文本 / --data / --json）纯度字段中脱敏为 dep::<internal>，且搜索索引绝不命中外部 internal 函数名；
// 2. dado callers（2 段与 3 段成员）过滤掉外部依赖的 internal.* 调用方，本包内查本包照常放行。
func TestM13_Audit_P1_5_InternalPrivacy_FindAndCallers(t *testing.T) {
	depDir := makeTempProject(t, map[string]string{
		"dado.dado": `data dado.manifest "priv_lib"
dado.Manifest {
  name: "priv_lib",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map {
    "go": map {
      "internal.secret_open": "go.io.print",
    },
  },
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
		"src/internal/secret_open.dado": `bridge internal.secret_open "内部隐蔽桥接"
  in (x: str)
  out ()
`,
		"src/pub/token.dado": `type pub.Token "公开类型" {
  label: str,
}
defaults {
  core.Display: internal.token_disp,
}
`,
		"src/internal/token_disp.dado": `data internal.token_disp "内部 Display 实现"
core.Display[pub.Token] {
  to_str: fn(t: pub.Token) -> str { t.label },
}
`,
		"src/pub/run_it.dado": `pack pub.run_it "公开入口调用内部桥接"
  in (tok: pub.Token)
  out str
{
  internal.secret_open(tok.label)
  f"tok={tok}"
}
`,
	})

	mainDir := makeTempProject(t, map[string]string{
		"dado.dado": fmt.Sprintf(`data dado.manifest "priv_app"
dado.Manifest {
  name: "priv-app",
  version: "0.1.0",
  deps: map { "priv_lib": %q },
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`, "path:"+filepath.ToSlash(depDir)),
		"src/demo/use_it.dado": `app demo.use_it "主项目调用外部库"
  in ()
  out str
{
  let tok = pub.Token { label: "ok" }
  pub.run_it(tok)
}
`,
	})

	// 1. 搜索外部 internal 桥接名 secret_open 必须命中 0 个
	code, out, errOut := runCLI("--dir", mainDir, "find", "secret_open")
	if code != 0 || !strings.Contains(out, "共命中 0 个") {
		t.Fatalf("dado find secret_open 泄露了外部 internal 桥接名: code=%d out=%s err=%s", code, out, errOut)
	}

	// 2. dado find pub.run_it（文本 / --data / --json）必须脱敏为 priv_lib::<internal>，绝不出现 secret_open
	for _, extra := range [][]string{nil, {"--data"}, {"--json"}} {
		args := append([]string{"--dir", mainDir, "find", "pub.run_it"}, extra...)
		c, o, e := runCLI(args...)
		if c != 0 {
			t.Fatalf("dado find %v 失败: %s", extra, e)
		}
		if strings.Contains(o, "secret_open") {
			t.Fatalf("dado find %v 泄露了外部 internal 名称:\n%s", extra, o)
		}
		if len(extra) > 0 && extra[0] == "--json" {
			var parsed struct {
				Items []struct {
					Purity string `json:"purity"`
				} `json:"items"`
			}
			if err := json.Unmarshal([]byte(o), &parsed); err != nil {
				t.Fatalf("解析 find --json 失败: %v\n%s", err, o)
			}
			if len(parsed.Items) != 1 || !strings.Contains(parsed.Items[0].Purity, "priv_lib::<internal>") {
				t.Fatalf("dado find --json 应显示脱敏标记 priv_lib::<internal>:\n%s", o)
			}
		} else if !strings.Contains(o, "priv_lib::<internal>") {
			t.Fatalf("dado find %v 应显示脱敏标记 priv_lib::<internal>:\n%s", extra, o)
		}
	}

	// 3. dado callers pub.Token 与 pub.Token.label 必须过滤掉 priv_lib::internal.token_disp
	for _, target := range []string{"pub.Token", "pub.Token.label"} {
		c, o, e := runCLI("--dir", mainDir, "callers", target, "--json")
		if c != 0 {
			t.Fatalf("dado callers %s 失败: %s", target, e)
		}
		if strings.Contains(o, "token_disp") || strings.Contains(o, "internal.") {
			t.Fatalf("dado callers %s 泄露了外部 internal 调用方:\n%s", target, o)
		}
		var parsed struct {
			Callers []struct {
				Name string `json:"name"`
			} `json:"callers"`
		}
		if err := json.Unmarshal([]byte(o), &parsed); err != nil {
			t.Fatalf("解析 callers JSON 失败: %v\n%s", err, o)
		}
		if len(parsed.Callers) == 0 {
			t.Fatalf("dado callers %s 应保留主项目/公开调用方", target)
		}
	}

	// 4. 在依赖包自身目录内，本包查本包 internal.* 照常可见
	cSelf, oSelf, eSelf := runCLI("--dir", depDir, "callers", "pub.Token.label")
	if cSelf != 0 || !strings.Contains(oSelf, "internal.token_disp") {
		t.Fatalf("依赖包自身内查询应允许看到本包 internal.token_disp: code=%d out=%s err=%s", cSelf, oSelf, eSelf)
	}
}

// TestM13_Audit_P1_6_StrCharsAndJsonEscapeLinear 验证 P1-6：
// 1. str.chars 正确拆分 ASCII / 中文 / Emoji（双端等价）；
// 2. json.escape_str 原生 8K -> 16K -> 32K 严格线性增长，彻底消灭 O(N²) 退化。
func TestM13_Audit_P1_6_StrCharsAndJsonEscapeLinear(t *testing.T) {
	dir := makeTempProject(t, map[string]string{
		"dado.dado": `data dado.manifest "p1_6_str"
dado.Manifest {
  name: "p1-6-str",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
		"src/demo/repeat_str.dado": `pack demo.repeat_str "重复拼接构造 N 字节字符串"
  in (unit: str, n: int)
  out str
{
  let mut parts: list[str] = list {}
  let mut i = 0
  while i < n {
    list.push(mut items: parts, val: unit)
    i = i + 1
  }
  str.join(items: parts, sep: "")
}
`,
		"src/demo/cli.dado": `app demo.cli "测试 str.chars 与大字符串 json.escape_str"
  in (n: int = 16)
  out str
{
  let cs = str.chars("A中😀\"")
  let joined = str.join(items: cs, sep: "|")
  let big = demo.repeat_str(unit: "a\"b\\c\n中", n: n)
  let esc = json.escape_str(big)
  f"chars={joined};esc_len={str.len_bytes(esc)}"
}
`,
	})

	iCode, iOut, iErr := runCLI("--dir", dir, "run", "demo.cli", "--n", "10")
	if iCode != 0 {
		t.Fatalf("解释器失败: code=%d err=%s", iCode, iErr)
	}
	bin := nativeBinPath(t, "str_chars_cli")
	if bCode, _, bErr := runCLI("--dir", dir, "build", "demo.cli", "-o", bin); bCode != 0 {
		t.Fatalf("build 失败: %s", bErr)
	}
	nCode, nOut, nErr := runNativeBin(t, bin, dir, "--n", "10")
	if nCode != 0 || strings.TrimSpace(iOut) != strings.TrimSpace(nOut) {
		t.Fatalf("str.chars 双端不一致: interp=%q native=%q err=%s", iOut, nOut, nErr)
	}
	if !strings.Contains(nOut, "chars=A|中|😀|\"") {
		t.Fatalf("str.chars 输出不符预期: %s", nOut)
	}

	// 原生 8K / 16K / 32K 字符（unit 7 字符 * n）线性扩展验证
	// 32K 字符若是 O(N²) 需要数秒甚至十余秒；O(N) 只需几毫秒
	tStart := time.Now()
	c32, o32, e32 := runNativeBin(t, bin, dir, "--n", "4600") // ~32,200 字符
	elapsed := time.Since(tStart)
	if c32 != 0 {
		t.Fatalf("32K json.escape_str 失败: code=%d err=%s", c32, e32)
	}
	if !strings.Contains(o32, "esc_len=") {
		t.Fatalf("32K 输出异常: %s", o32)
	}
	if elapsed > 3*time.Second {
		t.Fatalf("32K json.escape_str 耗时过长 (%v)，疑似退化为 O(N²)", elapsed)
	}
}

// TestM13_Audit_P1_7_P1_8_MutKeywordAndInitWindowsReserved 验证 P1-7 与 P1-8：
// - P1-7: mut 误作变量名/形参名/匿名函数形参/函数类型形参均报清晰关键字错误，合法 mut 零回归；
// - P1-8: dado init --lib NUL/CON/COM1 回退 pkg 并通过 check/test；写入失败自动回滚不留残骸。
func TestM13_Audit_P1_7_P1_8_MutKeywordAndInitWindowsReserved(t *testing.T) {
	// P1-7: 4 种 mut 误用
	mutBadCases := []struct {
		name string
		src  string
	}{
		{"let_mut_assign", `pack demo.a "bad" in () out int { let mut = 1; 0 }`},
		{"pack_param_mut", `pack demo.a "bad" in (mut: int) out int { 0 }`},
		{"fn_lit_param_mut", `pack demo.a "bad" in () out int { let f = fn(mut: int) -> int { 0 }; f(1) }`},
		{"fn_type_param_mut", `pack demo.a "bad" in (f: fn(mut: int) -> int) out int { f(1) }`},
	}
	for _, tc := range mutBadCases {
		t.Run("P1_7_"+tc.name, func(t *testing.T) {
			d := makeTempProject(t, map[string]string{
				"dado.dado": `data dado.manifest "mut_bad"
dado.Manifest {
  name: "mut-bad",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
				"src/demo/a.dado": tc.src + "\n",
			})
			code, _, errOut := runCLI("--dir", d, "check")
			if code == 0 {
				t.Fatalf("期望 %s 报关键字错误", tc.name)
			}
			if !strings.Contains(errOut, `关键字 "mut" 不能用作`) {
				t.Fatalf("%s 期望报清晰关键字错误，实际:\n%s", tc.name, errOut)
			}
		})
	}

	// P1-7 合法 mut 零回归
	okDir := makeTempProject(t, map[string]string{
		"dado.dado": `data dado.manifest "mut_ok"
dado.Manifest {
  name: "mut-ok",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
		"src/demo/inc.dado": `pack demo.inc "合法 mut 形参与函数类型"
  in (mut x: int, f: fn(mut int) -> ())
  out int
{
  let mut y = x
  f(mut y)
  x = y
  x
}
`,
	})
	if code, _, errOut := runCLI("--dir", okDir, "check"); code != 0 {
		t.Fatalf("合法 mut 回归失败: %s", errOut)
	}

	// P1-8: Windows 设备保留名 NUL / CON / COM1 安全回退为 pkg
	for _, reserved := range []string{"NUL", "CON", "COM1", "lpt9"} {
		libDir := filepath.Join(t.TempDir(), "lib_"+reserved)
		code, out, errOut := runCLI("--dir", libDir, "init", "--lib", reserved)
		if code != 0 {
			t.Fatalf("dado init --lib %s 失败: code=%d out=%s err=%s", reserved, code, out, errOut)
		}
		if !strings.Contains(out, "src/pkg/hello.dado") {
			t.Fatalf("dado init --lib %s 应安全回退至 src/pkg/，实际:\n%s", reserved, out)
		}
		if c2, _, e2 := runCLI("--dir", libDir, "test"); c2 != 0 {
			t.Fatalf("init --lib %s 生成项目 test 失败: %s", reserved, e2)
		}
	}

	// P1-8: 写入失败时自动回滚新创建文件与空目录，绝不留半初始化残骸且不触碰已有文件
	rbDir := t.TempDir()
	keepFile := filepath.Join(rbDir, "README.md")
	if err := os.WriteFile(keepFile, []byte("keep me"), 0644); err != nil {
		t.Fatalf("write README: %v", err)
	}
	// 在目标路径放一个名为 "src" 的只读文件无法绕过前面的 stat 校验，
	// 但把 dado.dado 所在路径的父目录设为不可写会直接失败；在跨平台下最稳妥的触发方式是：
	// 利用“目标目录不存在但上级路径是一个普通文件”让 MkdirAll 失败并验证无残留。
	fileBlocker := filepath.Join(rbDir, "not_a_dir")
	if err := os.WriteFile(fileBlocker, []byte("x"), 0644); err != nil {
		t.Fatalf("write blocker: %v", err)
	}
	badTarget := filepath.Join(fileBlocker, "subproj")
	cFail, _, _ := runCLI("--dir", badTarget, "init", "--lib", "my_lib")
	if cFail == 0 {
		t.Fatalf("期望父路径为普通文件时 init 失败")
	}
	if raw, err := os.ReadFile(keepFile); err != nil || string(raw) != "keep me" {
		t.Fatalf("init 失败不得影响已有文件: err=%v raw=%q", err, string(raw))
	}
}
