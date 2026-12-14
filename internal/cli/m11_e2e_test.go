package cli_test

import (
	"io/fs"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestM11_ZeroReflectZeroUnsafe(t *testing.T) {
	// 核心运行时与原生代码生成严禁引入 Go reflect 或 unsafe
	roots := []string{
		filepath.Join("..", "dadort", "rt"),
		filepath.Join("..", "irbuild"),
		filepath.Join("..", "compiler_go"),
	}
	for _, root := range roots {
		err := filepath.WalkDir(root, func(path string, d fs.DirEntry, err error) error {
			if err != nil || d.IsDir() {
				return err
			}
			if !strings.HasSuffix(path, ".go") && !strings.HasSuffix(path, ".dado") {
				return nil
			}
			if strings.HasSuffix(path, "_test.go") {
				return nil
			}
			raw, rErr := os.ReadFile(path)
			if rErr != nil {
				return rErr
			}
			s := string(raw)
			if strings.Contains(s, `"reflect"`) || strings.Contains(s, `reflect.`) {
				t.Errorf("核心文件 %s 违规引用了 reflect", filepath.ToSlash(path))
			}
			if strings.Contains(s, `"unsafe"`) || strings.Contains(s, `unsafe.`) {
				t.Errorf("核心文件 %s 违规引用了 unsafe", filepath.ToSlash(path))
			}
			return nil
		})
		if err != nil {
			t.Fatalf("扫描目录 %s 失败: %v", root, err)
		}
	}
}

func TestM11_A1_BoundedTaskGroup_Parity(t *testing.T) {
	dir := t.TempDir()
	writeFilesAt(t, dir, map[string]string{
		"dado.dado": `data dado.manifest "M11 A1 有界零泄漏 TaskGroup 对照项目"
dado.Manifest {
  name: "m11-a1",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
		"src/demo/run.dado": `app demo.run "验证有界 TaskGroup：高量 spawn、超 256 次未观测硬中止与 await 取消不吞错"
  in  ()
  out str!
{
  // 1. 大量正常 spawn（无泄漏）
  let ok_cnt = task.scope(body: fn(g: task.Group) -> int! {
    let sum = sync.box_new(0)
    let mut i = 0
    while i < 500 {
      let _ = task.spawn(group: g, work: fn() -> ()! {
        sync.box_update(box: sum, f: fn(mut x: int) -> () { x = x + 1 })
        ok(())
      })
      i = i + 1
    }
    match task.sleep_ms(10) {
      ok(_) => (),
      err(_) => (),
    }
    ok(sync.box_get(sum))
  })?

  // 2. fail_fast: false 下 300 次未观测硬中止，超出 256 上限后仍准确报 TASK_ABORTED
  let abort_code = match task.scope(body: fn(g: task.Group) -> int! {
    let mut i = 0
    while i < 300 {
      let _ = task.spawn(group: g, work: fn() -> int! {
        let xs: list[int] = list { 1 }
        ok(list.at(items: xs, at: 9))
      }, fail_fast: false)
      i = i + 1
    }
    ok(0)
  }) {
    ok(_) => "UNEXPECTED_OK",
    err(let e) => e.code,
  }

  // 3. task.await 因内层超时提前返回后，子任务后续硬中止绝不被吞掉
  let late_code = match task.scope(body: fn(g: task.Group) -> int! {
    let gate = sync.chan_new[int](0)
    let job = task.spawn(group: g, work: fn() -> int! {
      match sync.chan_recv(ch: gate) {
        ok(_) => (),
        err(_) => (),
      }
      let xs: list[int] = list {}
      ok(list.at(items: xs, at: 0))
    }, fail_fast: false)
    match task.scope(body: fn(_inner: task.Group) -> int! {
      task.await(job)
    }, timeout_ms: 15) {
      ok(_) => (),
      err(_) => (),
    }
    sync.chan_close(gate)
    ok(42)
  }) {
    ok(_) => "SWALLOWED",
    err(let e) => e.code,
  }

  ok(f"ok_cnt={ok_cnt > 0},abort={abort_code},late={late_code}")
}
`,
	})

	out, _ := assertParity(t, dir, "demo.run")
	if !strings.Contains(out, "ok_cnt=true,abort=TASK_ABORTED,late=TASK_ABORTED") {
		t.Fatalf("A1 预期输出不符: %q", out)
	}
}

func TestM11_A2_StopChan_And_Purity_Parity(t *testing.T) {
	// 1. 双端对照：只读停机通道禁止写入（chan_send / chan_try_send / on_send 均硬中止 [CHAN_READONLY]），chan_close 仅关闭自身
	dir := t.TempDir()
	writeFilesAt(t, dir, map[string]string{
		"dado.dado": `data dado.manifest "M11 A2 stop_chan 对照项目"
dado.Manifest {
  name: "m11-a2",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
		"src/demo/run.dado": `app demo.run "验证 sys.stop_chan 只读硬中止与单订阅退订隔离"
  in  ()
  out str!
{
  let s1 = sys.stop_chan()
  let s2 = sys.stop_chan()

  // 关闭 s1 仅退订自己，不影响 s2
  sync.chan_close(s1)
  let s1_st = match sync.chan_try_recv(s1) {
    .Closed => "closed",
    .Empty => "empty",
    .Val(_) => "val",
  }
  let s2_st = match sync.chan_try_recv(s2) {
    .Closed => "closed",
    .Empty => "empty",
    .Val(_) => "val",
  }

  // 三种写入全部触发 [CHAN_READONLY] 硬中止（由 task.scope 捕获为 TASK_ABORTED 且消息含 [CHAN_READONLY]）
  let r_send = match task.scope(body: fn(_g: task.Group) -> ()! {
    sync.chan_send(ch: s2, val: ())
  }) {
    err(let e) => str.contains(text: e.msg, sub: "[CHAN_READONLY]"),
    ok(_) => false,
  }
  let r_try = match task.scope(body: fn(_g: task.Group) -> bool! {
    let _ = sync.chan_try_send(ch: s1, val: ())
    ok(true)
  }) {
    err(let e) => str.contains(text: e.msg, sub: "[CHAN_READONLY]"),
    ok(_) => false,
  }
  let r_on = match task.scope(body: fn(_g: task.Group) -> bool! {
    let _ = sync.on_send(ch: s2, val: (), f: fn(_ok: bool) -> int { 1 })
    ok(true)
  }) {
    err(let e) => str.contains(text: e.msg, sub: "[CHAN_READONLY]"),
    ok(_) => false,
  }

  sync.chan_close(s2)
  ok(f"s1={s1_st},s2={s2_st},ro={r_send},{r_try},{r_on}")
}
`,
	})
	out, _ := assertParity(t, dir, "demo.run")
	if !strings.Contains(out, "s1=closed,s2=empty,ro=true,true,true") {
		t.Fatalf("A2 stop_chan 预期输出不符: %q", out)
	}

	// 2. 纯度封口：assert.is_pure 与 linters 拒绝 sys.stop_chan 与 fs.rename
	impureDir := t.TempDir()
	writeFilesAt(t, impureDir, map[string]string{
		"dado.dado": `data dado.manifest "M11 纯度封口负例"
dado.Manifest {
  name: "m11-impure",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list { "lint.bad_stop" },
  linter_config: map[str, map[str, str]] {},
}
`,
		"src/lint/bad_stop.dado": `pack lint.bad_stop "企图调用 sys.stop_chan 的非法质检包"
  in  (unit: dado.UnitInfo, cfg: map[str, str])
  out list[dado.LintIssue]
{
  let _ = sys.stop_chan()
  list[dado.LintIssue] {}
}
`,
		"src/p/use_stop.dado": `pack p.use_stop "调用 stop_chan"
  in  ()
  out bool
{
  let s = sys.stop_chan()
  sync.chan_close(s)
  true
}
`,
		"src/p/use_rename.dado": `pack p.use_rename "调用 fs.rename"
  in  ()
  out ()!
{
  fs.rename(from: "a", to: "b")
}
`,
		"src/p/pure_test.dado": `test p.pure_test "验证 stop_chan 与 rename 非纯"
{
  assert.is_pure(p.use_stop)
  assert.is_pure(p.use_rename)
}
`,
	})
	if code, _, errOut := runCLI("--dir", impureDir, "check"); code == 0 || !strings.Contains(errOut, "LINTER_IMPURE") {
		t.Fatalf("期望 linter 使用 sys.stop_chan 触发 [LINTER_IMPURE]，实际 code=%d err=%s", code, errOut)
	}
	// 移除 linter 后验证 assert.is_pure 报错
	writeFilesAt(t, impureDir, map[string]string{
		"dado.dado": `data dado.manifest "M11 纯度测试"
dado.Manifest {
  name: "m11-impure",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
	})
	if code, _, errOut := runCLI("--dir", impureDir, "test", "p.pure_test"); code == 0 || !strings.Contains(errOut, "assert.is_pure") {
		t.Fatalf("期望 assert.is_pure(p.use_stop) 失败，实际 code=%d err=%s", code, errOut)
	}
}

func TestM11_A3_BoxRWLock_Status_Timeouts_Select_Parity(t *testing.T) {
	dir := t.TempDir()
	writeFilesAt(t, dir, map[string]string{
		"dado.dado": `data dado.manifest "M11 A3 并发与 sync.select 全特性对照"
dado.Manifest {
  name: "m11-a3",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
		"src/demo/run.dado": `app demo.run "全面验证 sync.Box 读写锁、SendStatus/RecvStatus[T]、超时优先级与 sync.select"
  in  ()
  out str!
{
  // 1. sync.Box 并发读（sync.box_get 走 RLock）+ 写 + 硬中止回滚
  let bx = sync.box_new(list { 1, 2, 3 })
  let box_ok = task.scope(body: fn(g: task.Group) -> bool! {
    let mut jobs: list[task.Job[int]] = list {}
    let mut i = 0
    while i < 8 {
      let j = task.spawn(group: g, work: fn() -> int! {
        let mut s = 0
        let mut k = 0
        while k < 50 {
          s = s + list.len(sync.box_get(bx))
          k = k + 1
        }
        ok(s)
      })
      list.push(mut items: jobs, val: j)
      i = i + 1
    }
    let w = task.spawn(group: g, work: fn() -> ()! {
      let mut k = 0
      while k < 20 {
        let cur = k
        sync.box_update(box: bx, f: fn(mut xs: list[int]) -> () {
          list.push(mut items: xs, val: cur)
        })
        k = k + 1
      }
      ok(())
    })
    let _ = task.await(w)?
    for j in jobs {
      let _ = task.await(j)?
    }
    ok(list.len(sync.box_get(bx)) == 23)
  })?
  // 触发硬中止验证回滚
  match task.scope(body: fn(_g: task.Group) -> ()! {
    sync.box_update(box: bx, f: fn(mut xs: list[int]) -> () {
      list.push(mut items: xs, val: 999)
      let _ = list.at(items: xs, at: 9999)
    })
    ok(())
  }) {
    ok(_) => (),
    err(_) => (),
  }
  let box_rollback = list.len(sync.box_get(bx)) == 23

  // 2. SendStatus / RecvStatus[T] 构造、深度 match、==、map 键、debug_str 与 JSON 编解码
  let ss1 = sync.SendStatus.Sent
  let ss2 = sync.SendStatus.Full
  let rs1: sync.RecvStatus[int] = sync.RecvStatus.Val(42)
  let rs2: sync.RecvStatus[int] = sync.RecvStatus.Empty
  let ss_eq = ss1 == sync.SendStatus.Sent && ss1 != ss2
  let rs_eq = rs1 == sync.RecvStatus.Val(42) && rs1 != rs2
  let mut smap: map[sync.RecvStatus[int], str] = map {}
  map.set(mut items: smap, key: rs1, val: "forty-two")
  map.set(mut items: smap, key: rs2, val: "empty")
  let map_hit = (map.get(items: smap, key: sync.RecvStatus.Val(42)) ?? "") == "forty-two"
  let dbg_s = f"{core.debug_str(ss1)}|{core.debug_str(rs1)}|{core.debug_str(rs2)}"
  let j_ss = json.encode(ss1)
  let d_ss = json.decode[sync.SendStatus](j_ss)?
  let j_rs = json.encode(rs1)
  let d_rs = json.decode[sync.RecvStatus[int]](j_rs)?
  let j_rs_e = json.encode(rs2)
  let d_rs_e = json.decode[sync.RecvStatus[int]](j_rs_e)?
  let codec_ok = d_ss == ss1 && d_rs == rs1 && d_rs_e == rs2

  // 3. chan_try_send / chan_try_recv & timeout_ms 优先级
  let c1 = sync.chan_new[int](1)
  let ts1 = sync.chan_try_send(ch: c1, val: 10)
  let ts2 = sync.chan_try_send(ch: c1, val: 20)
  let neg_code = match sync.chan_send(ch: c1, val: 30, timeout_ms: some(-1)) {
    err(let e) => e.code,
    ok(_) => "OK",
  }
  let zero_code = match sync.chan_send(ch: c1, val: 30, timeout_ms: some(0)) {
    err(let e) => e.code,
    ok(_) => "OK",
  }
  let pos_code = match sync.chan_send(ch: c1, val: 30, timeout_ms: some(15)) {
    err(let e) => e.code,
    ok(_) => "OK",
  }
  let tr1 = sync.chan_try_recv(c1)
  let tr2 = sync.chan_try_recv(c1)
  sync.chan_close(c1)
  let ts3 = sync.chan_try_send(ch: c1, val: 40)
  let tr3 = sync.chan_try_recv(c1)
  let try_ok = ts1 == sync.SendStatus.Sent && ts2 == sync.SendStatus.Full && ts3 == sync.SendStatus.Closed &&
    tr1 == sync.RecvStatus.Val(10) && tr2 == sync.RecvStatus.Empty && tr3 == sync.RecvStatus.Closed

  // 优先级铁律：已就绪（含已关闭）> 外层 ctx 已取消 > timeout_ms == some(0)
  let prio_ok = task.scope(body: fn(g: task.Group) -> bool! {
    let ready_ch = sync.chan_new[int](1)
    sync.chan_send(ch: ready_ch, val: 77)?
    let empty_ch = sync.chan_new[int](1)
    task.cancel(g)
    // ctx 已取消，但 ready_ch 有数据 -> 必须优先读到 some(77)
    let got_ready = match sync.chan_recv(ch: ready_ch, timeout_ms: some(0)) {
      ok(some(77)) => true,
      _ => false,
    }
    // ctx 已取消且 empty_ch 未就绪、timeout_ms: some(0) -> 必须优先报 TASK_CANCELLED 而非 CHAN_TIMEOUT
    let got_cancel = match sync.chan_recv(ch: empty_ch, timeout_ms: some(0)) {
      err(let e) => e.code == "TASK_CANCELLED",
      _ => false,
    }
    ok(got_ready && got_cancel)
  })?

  // 4. sync.select：异构通道 + Case 循环复用 + on_send 立即冻结 + 同通道重复不自锁 + 回调重入不死锁 + 回调硬中止冒泡 + 空 cases
  let ci = sync.chan_new[int](2)
  let cs = sync.chan_new[str](2)
  let cu = sync.chan_new[()](1)
  let mut payload = list { 1, 2 }
  let send_case = sync.on_send(ch: ci, val: list.len(payload), f: fn(sent: bool) -> str { f"sent:{sent}" })
  let mut list_ch = sync.chan_new[list[int]](1)
  let frozen_case = sync.on_send(ch: list_ch, val: payload, f: fn(sent: bool) -> str { f"list_sent:{sent}" })
  // 构造 on_send 后 mut 修改原列表，绝不串改待发值
  list.push(mut items: payload, val: 99)
  let _ = sync.select(cases: list { frozen_case })?
  let received_list = match sync.chan_recv(list_ch)? {
    some(let xs) => xs,
    none => list[int] {},
  }
  let freeze_ok = list.len(received_list) == 2 && list.len(payload) == 3

  // Case 在循环外构造并多次复用，涵盖异构通道
  sync.chan_send(ch: cs, val: "hi")?
  sync.chan_send(ch: ci, val: 100)?
  sync.chan_close(cu)
  let c_recv_i = sync.on_recv(ch: ci, f: fn(v: int?) -> str {
    match v {
      some(let n) => f"i:{n}",
      none => "i:closed",
    }
  })
  let c_recv_s = sync.on_recv(ch: cs, f: fn(v: str?) -> str {
    match v {
      some(let s) => f"s:{s}",
      none => "s:closed",
    }
  })
  let c_recv_u = sync.on_recv(ch: cu, f: fn(v: ()?) -> str {
    match v {
      some(_) => "u:val",
      none => "u:closed",
    }
  })
  let mut saw_i = false
  let mut saw_s = false
  let mut saw_u = false
  let mut step = 0
  while step < 30 {
    let picked = sync.select(cases: list { c_recv_i, c_recv_s, c_recv_u }, timeout_ms: some(0))?
    match picked {
      some("i:100") => { saw_i = true },
      some("s:hi") => { saw_s = true },
      some("u:closed") => { saw_u = true },
      _ => (),
    }
    step = step + 1
  }
  let reuse_ok = saw_i && saw_s && saw_u

  // 同通道重复出现在 cases（on_recv + on_send）无自锁 + 回调内再次操作同一通道不死锁
  let dup_ch = sync.chan_new[int](1)
  let dup_res = sync.select(cases: list {
    sync.on_recv(ch: dup_ch, f: fn(_v: int?) -> str { "r" }),
    sync.on_send(ch: dup_ch, val: 55, f: fn(ok_s: bool) -> str {
      // 回调内锁已释放，直接读取同一通道不死锁
      match sync.chan_try_recv(dup_ch) {
        .Val(let v) => f"reenter:{ok_s}:{v}",
        _ => "bad",
      }
    }),
  })?
  let dup_ok = dup_res == some("reenter:true:55")

  // 回调内部硬中止原样冒泡给 task.scope
  let cb_abort_ok = match task.scope(body: fn(_g: task.Group) -> str?! {
    sync.select(cases: list {
      sync.on_send(ch: dup_ch, val: 1, f: fn(_ok: bool) -> str {
        let xs: list[int] = list {}
        let _ = list.at(items: xs, at: 0)
        "never"
      }),
    })
  }) {
    err(let e) => e.code == "TASK_ABORTED",
    _ => false,
  }

  // 空 cases 行为
  let empty_none_code = match sync.select[int](cases: list[sync.Case[int]] {}) {
    err(let e) => e.code,
    _ => "BAD",
  }
  let empty_zero_ok = match sync.select[int](cases: list[sync.Case[int]] {}, timeout_ms: some(0)) {
    ok(none) => true,
    _ => false,
  }
  let empty_wait_ok = match sync.select[int](cases: list[sync.Case[int]] {}, timeout_ms: some(15)) {
    ok(none) => true,
    _ => false,
  }
  // 无缓冲 cap == 0 并发互发互收 + 并发关闭压测（双端同步校验消息守恒）
  let unbuf_ok = task.scope(body: fn(g: task.Group) -> bool! {
    let ua = sync.chan_new[int](0)
    let ub = sync.chan_new[int](0)
    let sent_box = sync.box_new(0)
    let recv_box = sync.box_new(0)
    let mut wjobs: list[task.Job[()]] = list {}
    let mut wi = 0
    while wi < 4 {
      let wid = wi
      let j = task.spawn(group: g, work: fn() -> ()! {
        let mut step_u = 0
        while step_u < 20 {
          let v = wid * 100 + step_u
          let _ = sync.select(cases: list {
            sync.on_send(ch: ua, val: v, f: fn(ok_s: bool) -> () {
              if ok_s {
                sync.box_update(box: sent_box, f: fn(mut n: int) -> () { n = n + 1 })
              }
            }),
            sync.on_recv(ch: ua, f: fn(opt_v: int?) -> () {
              match opt_v {
                some(_) => sync.box_update(box: recv_box, f: fn(mut n: int) -> () { n = n + 1 }),
                none => (),
              }
            }),
            sync.on_send(ch: ub, val: v, f: fn(ok_s: bool) -> () {
              if ok_s {
                sync.box_update(box: sent_box, f: fn(mut n: int) -> () { n = n + 1 })
              }
            }),
            sync.on_recv(ch: ub, f: fn(opt_v: int?) -> () {
              match opt_v {
                some(_) => sync.box_update(box: recv_box, f: fn(mut n: int) -> () { n = n + 1 }),
                none => (),
              }
            }),
          }, timeout_ms: some(10))?
          step_u = step_u + 1
        }
        ok(())
      })
      list.push(mut items: wjobs, val: j)
      wi = wi + 1
    }
    let _ = task.sleep_ms(5)?
    sync.chan_close(ub)
    for j in wjobs {
      let _ = task.await(j)?
    }
    sync.chan_close(ua)
    ok(sync.box_get(sent_box) == sync.box_get(recv_box))
  })?

  let case_dbg = core.debug_str(send_case)

  ok(f"box={box_ok},{box_rollback}|st={ss_eq},{rs_eq},{map_hit},{codec_ok}|dbg={dbg_s}|try={try_ok},{neg_code},{zero_code},{pos_code}|prio={prio_ok}|sel={freeze_ok},{reuse_ok},{dup_ok},{cb_abort_ok},{empty_none_code},{empty_zero_ok},{empty_wait_ok},{unbuf_ok}|cdbg={case_dbg}")
}
`,
	})
	out, _ := assertParity(t, dir, "demo.run")
	wantParts := []string{
		"box=true,true",
		"st=true,true,true,true",
		"dbg=sync.SendStatus.Sent|sync.RecvStatus.Val(42)|sync.RecvStatus.Empty",
		"try=true,CHAN_INVALID_TIMEOUT,CHAN_TIMEOUT,CHAN_TIMEOUT",
		"prio=true",
		"sel=true,true,true,true,CHAN_SELECT_EMPTY,true,true,true",
		"cdbg=<handle sync.Case>",
	}
	for _, wp := range wantParts {
		if !strings.Contains(out, wp) {
			t.Fatalf("A3 输出缺少 %q，完整输出:\n%s", wp, out)
		}
	}

	// 负例：sync.Case[R] 作为句柄禁止 ==、map 键与 json.encode（Codec）
	negDir := t.TempDir()
	writeFilesAt(t, negDir, map[string]string{
		"dado.dado": `data dado.manifest "M11 Case 句柄禁区负例"
dado.Manifest {
  name: "m11-case-neg",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
		"src/bad/eq_case.dado": `pack bad.eq_case "禁止对 sync.Case 做 =="
  in  (a: sync.Case[int], b: sync.Case[int])
  out bool
{
  a == b
}
`,
		"src/bad/codec_case.dado": `pack bad.codec_case "禁止对 sync.Case 合成 Codec"
  in  (c: sync.Case[int])
  out str
{
  json.encode(c)
}
`,
	})
	if code, _, errOut := runCLI("--dir", negDir, "check"); code == 0 || !strings.Contains(errOut, "sync.Case") {
		t.Fatalf("期望 sync.Case 的 == 与 Codec 校验报错，实际 code=%d err=%s", code, errOut)
	}

	// 负例：自定义 host/go/ bridge 禁止传递内置 sync.Case 句柄
	bridgeNegDir := t.TempDir()
	writeFilesAt(t, bridgeNegDir, map[string]string{
		"dado.dado": `data dado.manifest "M11 Case 跨自定义桥接负例"
dado.Manifest {
  name: "m11-case-bridge-neg",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map { "go": map { "ext.take_case": "TakeCase" } },
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
		"host/go/ext.go": `package ext
import "context"
func TakeCase(_ context.Context, _ any) int64 { return 0 }
`,
		"src/ext/take_case.dado": `bridge ext.take_case "非法接收 sync.Case"
  in  (c: sync.Case[int])
  out int
`,
		"src/demo/run.dado": `app demo.run "入口"
  in  ()
  out int
{
  let ch = sync.chan_new[int](1)
  let c = sync.on_recv(ch: ch, f: fn(_v: int?) -> int { 1 })
  ext.take_case(c)
}
`,
	})
	if code, _, errOut := runCLI("--dir", bridgeNegDir, "build", "demo.run", "-o", filepath.Join(bridgeNegDir, "out.bin")); code == 0 || !strings.Contains(errOut, "sync.Case") {
		t.Fatalf("期望自定义 host/go/ bridge 拒绝 sync.Case，实际 code=%d err=%s", code, errOut)
	}
}

func TestM11_A4_Bytes_And_FS_Parity(t *testing.T) {
	dir := t.TempDir()
	writeFilesAt(t, dir, map[string]string{
		"dado.dado": `data dado.manifest "M11 A4 bytes 与 fs 升级对照"
dado.Manifest {
  name: "m11-a4",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
		"src/demo/run.dado": `app demo.run "验证 bytes.concat/slice/try_slice、fs.rename 与 fs.with_open sync 默认值"
  in  ()
  out str!
{
  // 1. bytes.concat / bytes.slice / bytes.try_slice
  let b1 = bytes.from_str("hello")
  let b2 = bytes.from_str("-")
  let b3 = bytes.from_str("dado")
  let joined = bytes.concat(list { b1, b2, b3 })
  let joined_s = bytes.to_str(joined)?
  let empty_b = bytes.concat(list[bytes.Bytes] {})
  let sl = bytes.slice(raw: joined, start: 6, end: 10)
  let sl_s = bytes.to_str(sl)?
  let oob_abort = match task.scope(body: fn(_g: task.Group) -> bytes.Bytes! {
    ok(bytes.slice(raw: joined, start: 5, end: 2))
  }) {
    err(let e) => e.code == "TASK_ABORTED",
    _ => false,
  }
  let ts_ok = match bytes.try_slice(raw: joined, start: 0, end: 5) {
    some(let b) => match bytes.to_str(b) {
      ok("hello") => true,
      _ => false,
    },
    none => false,
  }
  let ts_none1 = match bytes.try_slice(raw: joined, start: -1, end: 2) {
    none => true,
    some(_) => false,
  }
  let ts_none2 = match bytes.try_slice(raw: joined, start: 0, end: 99) {
    none => true,
    some(_) => false,
  }

  // 2. fs.rename：新建重命名、原子覆盖已有文件、不存在源报 FS_RENAME
  fs.write_text(path: "r_src.txt", text: "v1")?
  fs.rename(from: "r_src.txt", to: "r_dst.txt")?
  let ren1 = !fs.exists("r_src.txt") && fs.read_text("r_dst.txt")? == "v1"
  fs.write_text(path: "r_src2.txt", text: "v2")?
  fs.rename(from: "r_src2.txt", to: "r_dst.txt")?
  let ren2 = fs.read_text("r_dst.txt")? == "v2"
  let ren_err = match fs.rename(from: "no_such_file.txt", to: "x.txt") {
    err(let e) => e.code,
    ok(_) => "OK",
  }

  // 3. fs.with_open：兼容 3 参默认 sync: false、显式 sync: true + flush 去重、硬中止关句柄防逃逸
  let _ = fs.with_open(path: "w1.txt", mode: fs.OpenMode.Write, f: fn(file: fs.File) -> int! {
    fs.write(file: file, raw: bytes.from_str("fast"))
  })?
  let _ = fs.with_open(path: "w2.txt", mode: fs.OpenMode.Write, f: fn(file: fs.File) -> ()! {
    let _ = fs.write(file: file, raw: bytes.from_str("durable"))?
    fs.flush(file)
  }, sync: true)?
  let w_ok = fs.read_text("w1.txt")? == "fast" && fs.read_text("w2.txt")? == "durable"

  let escaped: sync.Box[fs.File?] = sync.box_new(none)
  let abort_ok = match task.scope(body: fn(_g: task.Group) -> ()! {
    fs.with_open(path: "w3.txt", mode: fs.OpenMode.Write, f: fn(file: fs.File) -> ()! {
      sync.box_update(box: escaped, f: fn(mut slot: fs.File?) -> () {
        slot = some(file)
      })
      let xs: list[int] = list {}
      let _ = list.at(items: xs, at: 0)
      ok(())
    }, sync: true)
  }) {
    err(let e) => e.code == "TASK_ABORTED",
    _ => false,
  }
  let closed_code = match sync.box_get(escaped) {
    some(let f) => match fs.write(file: f, raw: bytes.from_str("x")) {
      err(let e) => e.code,
      ok(_) => "STILL_OPEN",
    },
    none => "NO_HANDLE",
  }

  // 清理测试文件保证多次对比完全一致
  fs.remove("r_dst.txt")?
  fs.remove("w1.txt")?
  fs.remove("w2.txt")?
  fs.remove("w3.txt")?

  ok(f"bytes={joined_s},{bytes.len(empty_b)},{sl_s},{oob_abort},{ts_ok},{ts_none1},{ts_none2}|ren={ren1},{ren2},{ren_err}|wo={w_ok},{abort_ok},{closed_code}")
}
`,
	})
	out, _ := assertParity(t, dir, "demo.run")
	want := "bytes=hello-dado,0,dado,true,true,true,true|ren=true,true,FS_RENAME|wo=true,true,FS_CLOSED"
	if !strings.Contains(out, want) {
		t.Fatalf("A4 输出不符:\ngot:  %q\nwant: %q", out, want)
	}
}
