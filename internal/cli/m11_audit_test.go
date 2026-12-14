package cli_test

import (
	"os"
	"path/filepath"
	stdruntime "runtime"
	"strings"
	"testing"
)

func m11AuditManifest(name string) string {
	return `data dado.manifest "M11 审计回归测试项目"
dado.Manifest {
  name: "` + name + `",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`
}

func TestM11_Audit_P0_1_SettleOverflowObserved_Parity(t *testing.T) {
	dir := t.TempDir()
	writeFilesAt(t, dir, map[string]string{
		"dado.dado": m11AuditManifest("m11-p0-1"),
		"src/demo/run.dado": `app demo.run "验证 257 与 1,000 次 task.settle 硬中止全部观测与部分观测双端一致"
  in  ()
  out str!
{
  // 1. 257 个全部硬中止并被 task.settle 全部观测 -> 必须返回 ok 列表且全部为 TASK_ABORTED
  let mut jobs257: list[fn() -> int!] = list {}
  let mut i = 0
  while i < 257 {
    list.push(
      mut items: jobs257,
      val: fn() -> int! {
        let emp: list[int] = list {}
        ok(list.at(items: emp, at: 0))
      },
    )
    i = i + 1
  }
  let res257 = task.settle(jobs257)
  let mut cnt257 = 0
  for r in res257 {
    match r {
      err(let e) => {
        if e.code == "TASK_ABORTED" {
          cnt257 = cnt257 + 1
        }
      },
      ok(_) => (),
    }
  }

  // 2. 1,000 个全部硬中止并被 task.settle 全部观测 -> 绝不误报 TASK_ABORTED
  let mut jobs1000: list[fn() -> int!] = list {}
  let mut k = 0
  while k < 1000 {
    list.push(
      mut items: jobs1000,
      val: fn() -> int! {
        ok(1 / 0)
      },
    )
    k = k + 1
  }
  let res1000 = task.settle(jobs1000)
  let mut cnt1000 = 0
  for r in res1000 {
    match r {
      err(let e) => {
        if e.code == "TASK_ABORTED" {
          cnt1000 = cnt1000 + 1
        }
      },
      ok(_) => (),
    }
  }

  // 3. 部分观测：257 个硬中止仅观测前 256 个 -> 剩余 1 个溢出未观测必须触发 TASK_ABORTED
  let part_code = match task.scope(body: fn(g: task.Group) -> int! {
    let mut js: list[task.Job[int]] = list {}
    let mut m = 0
    while m < 257 {
      let j = task.spawn(
        group: g,
        work: fn() -> int! {
          ok(1 / 0)
        },
        fail_fast: false,
      )
      list.push(mut items: js, val: j)
      m = m + 1
    }
    let mut a = 0
    while a < 256 {
      match task.await(list.at(items: js, at: a)) {
        ok(_) => (),
        err(_) => (),
      }
      a = a + 1
    }
    ok(256)
  }) {
    ok(_) => "SWALLOWED",
    err(let e) => e.code,
  }

  ok(f"c257={cnt257},c1000={cnt1000},part={part_code}")
}
`,
	})

	out, _ := assertParity(t, dir, "demo.run")
	if !strings.Contains(out, "c257=257,c1000=1000,part=TASK_ABORTED") {
		t.Fatalf("P0-1 预期输出不符: %q", out)
	}
}

func TestM11_Audit_P0_2_RecvStatusCLI_And_GenericPackCodec_Parity(t *testing.T) {
	dir := t.TempDir()
	writeFilesAt(t, dir, map[string]string{
		"dado.dado": m11AuditManifest("m11-p0-2"),
		"src/demo/encode_status.dado": `pack demo.encode_status[T] "泛型 pack 内使用自动合成 Codec 编解码 sync.RecvStatus[T]"
  in  (val: sync.RecvStatus[T], codec: core.Codec[T] = auto)
  out str!
{
  let j = json.encode(val)
  let d = ddon.encode(val)
  let dj: sync.RecvStatus[T] = json.decode[sync.RecvStatus[T]](j)?
  let dd: sync.RecvStatus[T] = ddon.decode[sync.RecvStatus[T]](d)?
  let rj = json.encode(dj)
  let rd = ddon.encode(dd)
  ok(f"j={j}|rj={rj}|d_same={d == rd}")
}
`,
		"src/demo/run.dado": `app demo.run "验证 RecvStatus[int] 作为 app CLI 参数及泛型 pack 合成 Codec 双端一致"
  in  (st: sync.RecvStatus[int])
  out str!
{
  let tag = match st {
    .Empty => "empty",
    .Closed => "closed",
    .Val(let v) => f"val:{v}",
  }
  let enc_int = demo.encode_status[int](sync.RecvStatus.Val(42))?
  let enc_str = demo.encode_status[str](sync.RecvStatus.Empty)?
  let enc_cli = demo.encode_status[int](st)?
  ok(f"tag={tag};int={enc_int};str={enc_str};cli={enc_cli}")
}
`,
	})

	out1, _ := assertParity(t, dir, "demo.run", "--st", "Empty")
	if !strings.Contains(out1, "tag=empty;") || !strings.Contains(out1, "d_same=true") {
		t.Fatalf("P0-2 (--st Empty) 预期输出不符: %q", out1)
	}
	out2, _ := assertParity(t, dir, "demo.run", "--st", "sync.RecvStatus.Closed")
	if !strings.Contains(out2, "tag=closed;") || !strings.Contains(out2, "d_same=true") {
		t.Fatalf("P0-2 (--st Closed) 预期输出不符: %q", out2)
	}
}

func TestM11_Audit_P0_3_ConcurrentSynthCodecInSelectCase_Parity(t *testing.T) {
	dir := t.TempDir()
	writeFilesAt(t, dir, map[string]string{
		"dado.dado": m11AuditManifest("m11-p0-3"),
		"src/demo/tag.dado": `sealed type demo.Tag "带自定义 Codec 的密封标签类型" {
  val: str,
}
defaults {
  core.Codec: demo.tag_codec,
}
`,
		"src/demo/tag_codec.dado": `data demo.tag_codec "demo.Tag 的自定义 Codec"
core.Codec[demo.Tag] {
  to_node: fn(t: demo.Tag) -> core.Node {
    core.Node.Str(t.val)
  },
  from_node: fn(nd: core.Node) -> demo.Tag! {
    match nd {
      .Str(let s) => ok(demo.Tag { val: s }),
      _ => err(core.Fail { code: "TAG_ERR", msg: "expect str", cause: none }),
    }
  },
}
`,
		"src/demo/item.dado": `type demo.Item "包含嵌套自定义 Codec 的透明记录" {
  id: int,
  tag: demo.Tag,
}
`,
		"src/demo/make_item.dado": `pack demo.make_item "构造 demo.Item"
  in  (id: int, s: str)
  out demo.Item
{
  demo.Item { id: id, tag: demo.Tag { val: s } }
}
`,
		"src/demo/run.dado": `app demo.run "共享合成 Codec 捕获进可复用 sync.Case 并在多任务并发执行（-race 验证）"
  in  ()
  out str!
{
  let ch = sync.chan_new[demo.Item](32)
  // 显式捕获同一份合成 core.Codec[demo.Item] 到可复用 sync.Case 的回调闭包中
  let codec: core.Codec[demo.Item] = demo.get_codec[demo.Item]()
  let recv_case = sync.on_recv[demo.Item, str](
    ch: ch,
    f: fn(opt: demo.Item?) -> str {
      match opt {
        some(let it) => {
          let nd = codec.to_node(it)
          match codec.from_node(nd) {
            ok(let back) => f"{back.id}:{back.tag.val}",
            err(_) => "ERR",
          }
        },
        none => "CLOSED",
      }
    },
  )

  let ok_cnt = sync.box_new(0)
  let _ = task.scope(body: fn(g: task.Group) -> ()! {
    let mut workers: list[task.Job[()]] = list {}
    let mut w = 0
    while w < 8 {
      let wid = w
      let j = task.spawn(group: g, work: fn() -> ()! {
        let mut i = 0
        while i < 12 {
          let it = demo.make_item(id: wid * 100 + i, s: f"w{wid}_{i}")
          sync.chan_send(ch: ch, val: it)?
          match sync.select(cases: list { recv_case }, timeout_ms: some(2000))? {
            some(let got) => {
              if got != "ERR" && got != "CLOSED" {
                sync.box_update(box: ok_cnt, f: fn(mut n: int) -> () { n = n + 1 })
              }
            },
            none => (),
          }
          i = i + 1
        }
        ok(())
      })
      list.push(mut items: workers, val: j)
      w = w + 1
    }
    for j in workers {
      task.await(j)?
    }
    ok(())
  })?

  ok(f"ok={sync.box_get(ok_cnt)}")
}
`,
		"src/demo/get_codec.dado": `pack demo.get_codec[T] "获取自动合成的 core.Codec[T]"
  in  (codec: core.Codec[T] = auto)
  out core.Codec[T]
{
  codec
}
`,
	})

	out, _ := assertParity(t, dir, "demo.run")
	if !strings.Contains(out, "ok=96") {
		t.Fatalf("P0-3 并发合成 Codec 预期 ok=96，实际: %q", out)
	}
}

func TestM11_Audit_P0_4_FSRenamePathEdges_Parity(t *testing.T) {
	dir := t.TempDir()
	writeFilesAt(t, dir, map[string]string{
		"dado.dado": m11AuditManifest("m11-p0-4"),
		"src/demo/run.dado": `app demo.run "验证 fs.rename 路径解析、不存在中间目录、目录目标与覆盖语义双端 100% 等价"
  in  ()
  out str!
{
  // 1. 准备基础文件与目录
  fs.mkdir_all("sub_dir")?
  fs.write_text(path: "a.txt", text: "alpha")?
  fs.write_text(path: "b.txt", text: "beta")?

  // 2. 原子覆盖已存在普通文件
  fs.rename(from: "a.txt", to: "b.txt")?
  let b_text = fs.read_text("b.txt")?
  let a_gone = !fs.exists("a.txt")

  // 3. 源不存在 -> FS_RENAME
  let miss_src = match fs.rename(from: "no_such.txt", to: "c.txt") {
    ok(_) => "OK",
    err(let e) => e.code,
  }

  // 4. 目标父目录不存在 -> FS_RENAME
  let miss_dst = match fs.rename(from: "b.txt", to: "no_dir/c.txt") {
    ok(_) => "OK",
    err(let e) => e.code,
  }

  // 5. 目标为已存在目录 -> FS_RENAME
  let dst_dir = match fs.rename(from: "b.txt", to: "sub_dir") {
    ok(_) => "OK",
    err(let e) => e.code,
  }

  // 6. 经过不存在中间目录 missing/../b.txt 的相对路径：解释器与原生必须完全同果（Unix 下均为 FS_RENAME）
  fs.write_text(path: "src_rel.txt", text: "rel")?
  let dotdot = match fs.rename(from: "missing/../src_rel.txt", to: "dst_rel.txt") {
    ok(_) => "OK",
    err(let e) => e.code,
  }
  // 清理避免第二次原生运行残留状态干扰
  match fs.remove("b.txt") { ok(_) => (), err(_) => () }
  match fs.remove("src_rel.txt") { ok(_) => (), err(_) => () }
  match fs.remove("dst_rel.txt") { ok(_) => (), err(_) => () }
  match fs.remove("sub_dir") { ok(_) => (), err(_) => () }

  ok(f"b={b_text},gone={a_gone},ms={miss_src},md={miss_dst},dd={dst_dir},dotdot={dotdot}")
}
`,
	})

	out, _ := assertParity(t, dir, "demo.run")
	wantPrefix := "b=alpha,gone=true,ms=FS_RENAME,md=FS_RENAME,dd=FS_RENAME,dotdot="
	if !strings.Contains(out, wantPrefix) {
		t.Fatalf("P0-4 fs.rename 边界结果不符: %q", out)
	}
	if stdruntime.GOOS != "windows" && !strings.Contains(out, "dotdot=FS_RENAME") {
		t.Fatalf("Unix 下 missing/../src_rel.txt 必须返回 FS_RENAME: %q", out)
	}
	// 确认目录清理后无残余
	if _, err := os.Stat(filepath.Join(dir, "dst_rel.txt")); err == nil {
		t.Fatalf("测试清理后 dst_rel.txt 不应残留")
	}
}

func TestM11_Audit_P1_6_P1_7_P1_8_ScopePriority_CodecErrors_BoxReentrant_Parity(t *testing.T) {
	dir := t.TempDir()
	writeFilesAt(t, dir, map[string]string{
		"dado.dado": m11AuditManifest("m11-p1-all"),
		"src/demo/run.dado": `app demo.run "验证 TaskScope 退出优先级、枚举/Bytes Codec 错误码与 sync.Box 重入中止双端等价"
  in  ()
  out str!
{
  // 1. P1-6: body 返回普通业务 err("BIZ_ERR") 且后台存在未观测硬中止 -> 双端一致保留 BIZ_ERR
  let biz_vs_abort = match task.scope(body: fn(g: task.Group) -> int! {
    let _ = task.spawn(group: g, work: fn() -> int! {
      ok(1 / 0)
    }, fail_fast: false)
    let _ = task.sleep_ms(15)?
    err(core.Fail { code: "BIZ_ERR", msg: "business error", cause: none })
  }) {
    ok(_) => "OK",
    err(let e) => e.code,
  }

  // 2. P1-6: body 返回 TASK_TIMEOUT 且 fail_fast 子任务已有 firstErr -> 双端一致替换为 ROOT_ERR
  let timeout_vs_ff = match task.scope(body: fn(g: task.Group) -> int! {
    let _ = task.spawn(group: g, work: fn() -> int! {
      err(core.Fail { code: "ROOT_ERR", msg: "root fail", cause: none })
    }, fail_fast: true)
    match task.sleep_ms(30) {
      ok(_) => (),
      err(_) => (),
    }
    err(core.Fail { code: "TASK_TIMEOUT", msg: "timeout", cause: none })
  }) {
    ok(_) => "OK",
    err(let e) => e.code,
  }

  // 3. P1-7: SendStatus / RecvStatus JSON + DDON 往返 & 非法输入错误码双端一致
  let ss_j = json.encode(sync.SendStatus.Full)
  let ss_back: sync.SendStatus = json.decode[sync.SendStatus](ss_j)?
  let rs_d = ddon.encode(sync.RecvStatus.Val(77))
  let rs_back: sync.RecvStatus[int] = ddon.decode[sync.RecvStatus[int]](rs_d)?
  let rt_ok = ss_back == sync.SendStatus.Full && rs_back == sync.RecvStatus.Val(77)

  let e_miss_tag = match json.decode[sync.SendStatus]("{}") {
    ok(_) => "OK",
    err(let e) => e.code,
  }
  let e_bad_tag = match json.decode[sync.SendStatus]("{\"$tag\": 123}") {
    ok(_) => "OK",
    err(let e) => e.code,
  }
  let e_res_tag = match json.decode[int!]("{\"$tag\": 123}") {
    ok(_) => "OK",
    err(let e) => e.code,
  }
  let e_bytes_type = match json.decode[bytes.Bytes]("[\"x\"]") {
    ok(_) => "OK",
    err(let e) => e.code,
  }
  let e_bytes_range = match json.decode[bytes.Bytes]("[256]") {
    ok(_) => "OK",
    err(let e) => e.code,
  }

  // 4. P1-8: sync.Box 同箱重入确定性硬中止 [BOX_REENTRANT] + O(1) 回滚 + 跨箱嵌套成功
  let b1 = sync.box_new(10)
  let b2 = sync.box_new(20)
  let cross_sum = sync.box_update(
    box: b1,
    f: fn(mut x: int) -> int {
      x = x + 5
      let cur_x = x
      sync.box_update(box: b2, f: fn(mut y: int) -> int {
        y = y + 3
        cur_x + y
      })
    },
  )
  let re_get = match task.scope(body: fn(_g: task.Group) -> int! {
    ok(sync.box_update(box: b1, f: fn(mut x: int) -> int {
      x = 999
      sync.box_get(b1)
    }))
  }) {
    ok(_) => "OK",
    err(let e) => f"{e.code}:{str.contains(text: e.msg, sub: "[BOX_REENTRANT]")}",
  }
  let re_upd = match task.scope(body: fn(_g: task.Group) -> int! {
    ok(sync.box_update(box: b1, f: fn(mut x: int) -> int {
      x = 888
      sync.box_update(box: b1, f: fn(mut z: int) -> int { z })
    }))
  }) {
    ok(_) => "OK",
    err(let e) => f"{e.code}:{str.contains(text: e.msg, sub: "[BOX_REENTRANT]")}",
  }
  let b1_after = sync.box_get(b1)

  ok(f"biz={biz_vs_abort},ff={timeout_vs_ff},rt={rt_ok},mt={e_miss_tag},bt={e_bad_tag},rtg={e_res_tag},bty={e_bytes_type},brg={e_bytes_range},cs={cross_sum},rg={re_get},ru={re_upd},b1={b1_after}")
}
`,
	})

	out, _ := assertParity(t, dir, "demo.run")
	want := "biz=BIZ_ERR,ff=ROOT_ERR,rt=true,mt=CODEC_MISSING_TAG,bt=CODEC_TYPE_MISMATCH,rtg=CODEC_TYPE_MISMATCH,bty=CODEC_TYPE_MISMATCH,brg=CODEC_RANGE,cs=38,rg=TASK_ABORTED:true,ru=TASK_ABORTED:true,b1=15"
	if !strings.Contains(out, want) {
		t.Fatalf("P1-6/7/8 预期输出不符:\ngot:  %q\nwant: %q", out, want)
	}
}
