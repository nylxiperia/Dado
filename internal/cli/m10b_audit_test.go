package cli_test

import (
	"os"
	"path/filepath"
	stdruntime "runtime"
	"strings"
	"testing"
	"time"
)

func TestM10bAuditRemediations(t *testing.T) {
	// 1-5: 桥接 ABI 与安全跳板（COW 隔离、sync.Box 回滚、to_node 硬中止不被误吞、非法 UTF-8 清洗、Handle.ID 与拷贝防篡改、禁 stdlib 句柄、Node 环路/深度/空 Inner/枚举 Map 键、泛型 UnitPack Codec、fs.OpenMode Codec、manifest 缺 host 报错）
	t.Run("Group1_BridgeABI_COW_Handle_Node_Codec", func(t *testing.T) {
		dir := t.TempDir()
		writeFilesAt(t, dir, map[string]string{
			"dado.dado": `data dado.manifest "g1"
dado.Manifest {
  name: "g1-abi",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map {
    "go": map {
      "abi.mutate_containers": "MutateContainers",
      "abi.send_boom": "SendBoom",
      "abi.panic_bad_utf8": "PanicBadUTF8",
      "abi.panic_bad_utf8_res": "PanicBadUTF8Res",
      "abi.bad_handle_empty_id": "BadHandleEmptyID",
      "abi.tamper_handle": "TamperHandle",
      "abi.check_handle_intact": "CheckHandleIntact",
      "abi.bad_node_nil_some": "BadNodeNilSome",
      "abi.bad_node_cycle": "BadNodeCycle",
      "abi.bad_node_kind": "BadNodeKind",
      "abi.bad_node_depth": "BadNodeDepth",
      "abi.enum_map_roundtrip": "EnumMapRoundtrip",
      "abi.wrap_secret": "WrapSecret",
    },
  },
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
			"src/abi/tok.dado": `sealed type abi.Tok "自定义句柄" {}`,
			"src/abi/role.dado": `type abi.Role "枚举键"
enum {
  Guest,
  Admin { level: int },
}
`,
			"src/abi/mode_cfg.dado": `type abi.ModeCfg "含 fs.OpenMode 的透明记录"
{
  mode: fs.OpenMode,
  tag: str,
}
`,
			"src/abi/boom_rec.dado": `type abi.BoomRec "自定义 to_node 会除零硬中止的类型"
{
  n: int,
}
defaults {
  core.Codec: abi.boom_codec,
}
`,
			"src/abi/boom_codec.dado": `pack abi.boom_codec "故意触发除零硬中止的 Codec"
  in ()
  out core.Codec[abi.BoomRec]
{
  core.Codec[abi.BoomRec] {
    to_node: fn(x: abi.BoomRec) -> core.Node {
      let _ = 1 / x.n
      core.Node.Int(x.n)
    },
    from_node: fn(nd: core.Node) -> abi.BoomRec! {
      let _ = nd
      ok(abi.BoomRec { n: 1 })
    },
  }
}
`,
			"src/abi/secret_box.dado": `sealed type abi.SecretBox[T] "带泛型自定义 UnitPack Codec 的 sealed 类型"
{
  inner: T,
}
defaults {
  core.Codec: abi.secret_box_codec,
}
`,
			"src/abi/make_secret.dado": `pack abi.make_secret[T] "构造 SecretBox"
  in (val: T)
  out abi.SecretBox[T]
{
  abi.SecretBox[T] { inner: val }
}
`,
			"src/abi/read_secret.dado": `pack abi.read_secret[T] "读取 SecretBox"
  in (b: abi.SecretBox[T])
  out T
{
  b.inner
}
`,
			"src/abi/secret_box_codec.dado": `pack abi.secret_box_codec[T] "带 = auto 子 Codec 的泛型 UnitPack Codec"
  in (inner_c: core.Codec[T] = auto)
  out core.Codec[abi.SecretBox[T]]
{
  core.Codec[abi.SecretBox[T]] {
    to_node: fn(x: abi.SecretBox[T]) -> core.Node {
      inner_c.to_node(x.inner)
    },
    from_node: fn(nd: core.Node) -> abi.SecretBox[T]! {
      let v = inner_c.from_node(nd)?
      ok(abi.SecretBox[T] { inner: v })
    },
  }
}
`,
			"src/abi/mutate_containers.dado":   `bridge abi.mutate_containers "宿主尝试原地篡改 List/Map" in (xs: list[int], m: map[str, int]) out int`,
			"src/abi/send_boom.dado":           `bridge abi.send_boom "接收触发除零 to_node 的显式 core.Node" in (nd: core.Node) out int!`,
			"src/abi/panic_bad_utf8.dado":      `bridge abi.panic_bad_utf8 "非 ! 宿主 panic 非法 UTF-8" in () out int`,
			"src/abi/panic_bad_utf8_res.dado":  `bridge abi.panic_bad_utf8_res "T! 宿主 panic 非法 UTF-8" in () out int!`,
			"src/abi/bad_handle_empty_id.dado": `bridge abi.bad_handle_empty_id "返回空 ID 句柄" in () out abi.Tok`,
			"src/abi/tamper_handle.dado":       `bridge abi.tamper_handle "返回后尝试在宿主侧篡改原指针" in () out abi.Tok`,
			"src/abi/check_handle_intact.dado": `bridge abi.check_handle_intact "检查传入句柄未被宿主篡改" in (t: abi.Tok) out str`,
			"src/abi/bad_node_nil_some.dado":   `bridge abi.bad_node_nil_some "返回 Inner==nil 的 NodeSome" in () out core.Node`,
			"src/abi/bad_node_cycle.dado":      `bridge abi.bad_node_cycle "返回环路 Node" in () out core.Node`,
			"src/abi/bad_node_kind.dado":       `bridge abi.bad_node_kind "返回非法 NodeKind" in () out core.Node`,
			"src/abi/bad_node_depth.dado":      `bridge abi.bad_node_depth "返回超深度 Node" in () out core.Node`,
			"src/abi/enum_map_roundtrip.dado":  `bridge abi.enum_map_roundtrip "跨桥接查找并插入枚举键 Map" in (m: map[abi.Role, int], probe: abi.Role) out map[abi.Role, int]`,
			"src/abi/wrap_secret.dado":         `bridge abi.wrap_secret "泛型 UnitPack Codec 往返" in (b: abi.SecretBox[int]) out abi.SecretBox[int]`,
			"host/go/abi.go": `package abihost

import (
	"context"
	"dado_gen/dado_rt"
	"sync"
)

func MutateContainers(ctx context.Context, xs dado_rt.List[int64], m dado_rt.Map[string, int64]) int64 {
	// 尝试通过 Elems()、Entries()、ListSet、MapSet 破坏 Dado 侧值语义与 COW
	es := xs.Elems()
	if len(es) > 0 {
		es[0] = 9999
	}
	dado_rt.ListSet(ctx, &xs, 0, 8888)
	dado_rt.ListPush(ctx, &xs, 7777)

	me := m.Entries()
	if len(me) > 0 {
		me[0].Val = 9999
	}
	dado_rt.MapSet(ctx, &m, "a", 8888)
	dado_rt.MapSet(ctx, &m, "evil", 7777)
	return int64(len(es))
}

func SendBoom(_ context.Context, _ dado_rt.Node) dado_rt.Res[int64, dado_rt.CoreFail] {
	return dado_rt.Ok[int64, dado_rt.CoreFail](1)
}

func PanicBadUTF8(_ context.Context) int64 {
	panic(string([]byte{0xff, 0xfe, 'X'}))
}

func PanicBadUTF8Res(_ context.Context) dado_rt.Res[int64, dado_rt.CoreFail] {
	panic(string([]byte{0xff, 0xfe, 'Y'}))
}

func BadHandleEmptyID(_ context.Context) *dado_rt.Handle {
	return &dado_rt.Handle{ID: "", PackageID: DadoPackageID, TypeName: "abi.Tok", Data: "x"}
}

var (
	savedMu sync.Mutex
	savedH  *dado_rt.Handle
)

func TamperHandle(_ context.Context) *dado_rt.Handle {
	h := dado_rt.NewHandle(DadoPackageID, "abi.Tok", "ok-data")
	savedMu.Lock()
	savedH = h
	savedMu.Unlock()
	return h
}

func CheckHandleIntact(_ context.Context, h *dado_rt.Handle) string {
	// 先篡改之前保存的原始指针，再篡改本次入参，验证 Dado 侧句柄完全免疫
	savedMu.Lock()
	if savedH != nil {
		savedH.PackageID = "forged"
		savedH.ID = ""
		savedH.Data = "corrupted"
	}
	savedMu.Unlock()
	res := h.PackageID + ":" + h.TypeName + ":" + h.Data.(string)
	h.PackageID = "mutated-arg"
	h.Data = "mutated-data"
	return res
}

func BadNodeNilSome(_ context.Context) dado_rt.Node {
	return dado_rt.Node{Kind: dado_rt.NodeSome, Inner: nil}
}

func BadNodeCycle(_ context.Context) dado_rt.Node {
	n := dado_rt.Node{Kind: dado_rt.NodeSome}
	n.Inner = &n
	return n
}

func BadNodeKind(_ context.Context) dado_rt.Node {
	return dado_rt.Node{Kind: dado_rt.NodeKind(999)}
}

func BadNodeDepth(_ context.Context) dado_rt.Node {
	cur := dado_rt.NodeIntVal(1)
	for i := 0; i < 600; i++ {
		cur = dado_rt.NodeSomeVal(cur)
	}
	return cur
}

func EnumMapRoundtrip(ctx context.Context, m dado_rt.Map[Role, int64], probe Role) dado_rt.Map[Role, int64] {
	v := m.Get(probe)
	var base int64 = -1
	if v.IsSome() {
		base = v.Unwrap()
	}
	dado_rt.MapSet(ctx, &m, probe, base+100)
	return m
}

func WrapSecret(_ context.Context, b SecretBox[int64]) SecretBox[int64] {
	return SecretBox[int64]{Inner: b.Inner * 3}
}
`,
			"src/main/cli.dado": `app main.cli "Group1 验证"
  in (which: str)
  out str
{
  if which == "cow_and_box" {
    let xs: list[int] = list { 10, 20 }
    let m: map[str, int] = map { "a": 1, "b": 2 }
    let _ = abi.mutate_containers(xs: xs, m: m)
    let b = sync.box_new(list { 5, 6 })
    match task.scope(body: fn(g: task.Group) -> ()! {
      let _ = g
      sync.box_update(box: b, f: fn(mut s: list[int]) -> () {
        let _ = abi.mutate_containers(xs: s, m: m)
        list.push(mut items: s, val: 99)
        let _ = list.at(items: s, at: 999)
      })
      ok(())
    }) {
      ok(_) => (),
      err(_) => (),
    }
    let snap = sync.box_update(box: b, f: fn(mut s: list[int]) -> list[int] { s })
    let v0 = list.at(items: xs, at: 0)
    let ma = map.get(items: m, key: "a") ?? -1
    let ml = map.len(m)
    let bl = list.len(snap)
    let b0 = list.at(items: snap, at: 0)
    ret f"xs0={v0};xsLen={list.len(xs)};ma={ma};ml={ml};bl={bl};b0={b0}"
  }
  if which == "to_node_abort" {
    let r = task.scope(body: fn(g: task.Group) -> int! {
      let _ = g
      let c = abi.boom_codec()
      abi.send_boom(c.to_node(abi.BoomRec { n: 0 }))
    })
    ret match r {
      err(let f) => f"{f.code}:{f.msg}",
      ok(_) => "unexpected",
    }
  }
  if which == "utf8_panic" {
    let r1 = abi.panic_bad_utf8_res()
    let s1 = match r1 {
      err(let f) => f"{f.code}:{str.contains(text: f.msg, sub: "Y")}",
      ok(_) => "bad",
    }
    let r2 = task.scope(body: fn(g: task.Group) -> int! {
      let _ = g
      ok(abi.panic_bad_utf8())
    })
    let s2 = match r2 {
      err(let f) => f"{f.code}:{str.contains(text: f.msg, sub: "X")}",
      ok(_) => "bad",
    }
    ret f"{s1}|{s2}"
  }
  if which == "handle_immut" {
    let h = abi.tamper_handle()
    let s1 = abi.check_handle_intact(h)
    let s2 = abi.check_handle_intact(h)
    ret f"{s1}|{s2}"
  }
  if which == "enum_map" {
    let k1 = abi.Role.Guest
    let k2 = abi.Role.Admin { level: 7 }
    let m: map[abi.Role, int] = map { k1: 10, k2: 25 }
    let m2 = abi.enum_map_roundtrip(m: m, probe: abi.Role.Admin { level: 7 })
    let g1 = map.get(items: m2, key: abi.Role.Guest) ?? -1
    let g2 = map.get(items: m2, key: abi.Role.Admin { level: 7 }) ?? -1
    ret f"g1={g1};g2={g2}"
  }
  if which == "generic_codec_and_openmode" {
    let sb = abi.make_secret(14)
    let sb2 = abi.wrap_secret(sb)
    let cfg = abi.ModeCfg { mode: fs.OpenMode.Append, tag: "ok" }
    let enc = ddon.encode(cfg)
    let dec = match ddon.decode[abi.ModeCfg](enc) {
      ok(let c2) => match c2.mode {
        .Append => f"Append:{c2.tag}",
        _ => "other",
      },
      err(let e) => f"err:{e.msg}",
    }
    ret f"secret={abi.read_secret(sb2)};{dec}"
  }
  let res = task.scope(body: fn(g: task.Group) -> str! {
    let _ = g
    if which == "empty_id" {
      let _ = abi.bad_handle_empty_id()
    } else if which == "nil_some" {
      let _ = abi.bad_node_nil_some()
    } else if which == "cycle" {
      let _ = abi.bad_node_cycle()
    } else if which == "kind" {
      let _ = abi.bad_node_kind()
    } else {
      let _ = abi.bad_node_depth()
    }
    ok("unreachable")
  })
  match res {
    err(let f) => f"{f.code}:{f.msg}",
    ok(let s) => s,
  }
}
`,
		})

		checks := []struct {
			which string
			want  string
		}{
			{"cow_and_box", "xs0=10;xsLen=2;ma=1;ml=2;bl=2;b0=5"},
			{"to_node_abort", "[DIV_BY_ZERO]"},
			{"utf8_panic", "BRIDGE_PANIC:true|TASK_ABORTED:true"},
			{"handle_immut", "main:abi.Tok:ok-data|main:abi.Tok:ok-data"},
			{"enum_map", "g1=10;g2=125"},
			{"generic_codec_and_openmode", "secret=42;Append:ok"},
			{"empty_id", "[BRIDGE_INVALID_HANDLE]"},
			{"nil_some", "[BRIDGE_CONTRACT_VIOLATION]"},
			{"cycle", "[BRIDGE_CONTRACT_VIOLATION]"},
			{"kind", "[BRIDGE_CONTRACT_VIOLATION]"},
			{"depth", "[BRIDGE_CONTRACT_VIOLATION]"},
		}
		for _, tc := range checks {
			code, out, errOut := runCLI("--dir", dir, "run", "main.cli", "--which", tc.which)
			if code != 0 || !strings.Contains(out, tc.want) {
				t.Fatalf("Group1 用例 %q 失败: code=%d want=%q out=%q err=%q", tc.which, code, tc.want, out, errOut)
			}
			if tc.which == "to_node_abort" && strings.Contains(out, "BRIDGE_PANIC") {
				t.Fatalf("to_node 除零硬中止绝不可被吞成 BRIDGE_PANIC，实际: %q", out)
			}
		}

		// 反例 1：自定义 host/go/ bridge 禁止直接传递标准库句柄（fs.File / sync.Box）
		badHandleDir := t.TempDir()
		writeFilesAt(t, badHandleDir, map[string]string{
			"dado.dado": `data dado.manifest "bad"
dado.Manifest {
  name: "bad-std-handle",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map { "go": map { "x.take_box": "TakeBox" } },
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
			"src/x/take_box.dado": `bridge x.take_box "禁止传 sync.Box" in (b: sync.Box[int]) out int`,
			"host/go/x.go":        `package xhost`,
			"src/main/cli.dado": `app main.cli "bad" in () out int {
  let b = sync.box_new(1)
  x.take_box(b)
}
`,
		})
		if code, _, errOut := runCLI("--dir", badHandleDir, "build"); code == 0 || !strings.Contains(errOut, "禁止将内置运行时句柄") {
			t.Fatalf("期望拒绝标准库句柄跨自定义桥接，实际 code=%d err=%s", code, errOut)
		}

		// 反例 2：dado.dado 中含点号桥接项缺少 "host" 必须报错
		badManDir := t.TempDir()
		writeFilesAt(t, badManDir, map[string]string{
			"dado.dado": `data dado.manifest "bad"
dado.Manifest {
  name: "bad-man",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map { "x.foo": map { "func": "Foo" } },
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
			"src/main/cli.dado": `app main.cli "x" in () out int { 1 }`,
		})
		if code, _, errOut := runCLI("--dir", badManDir, "check"); code == 0 || !strings.Contains(errOut, "BRIDGE_INVALID_ENTRY") {
			t.Fatalf("期望 bridges 缺 host 报 BRIDGE_INVALID_ENTRY，实际 code=%d err=%s", code, errOut)
		}
	})

	// 6-8: 原生语义对齐解释器（for 循环闭包 [1, 2]、无限递归 STACK_OVERFLOW 隔离、通配符 match、同名 [T] 默认参数、管道与 f-string 求值顺序、大非 ASCII quote O(N)）
	t.Run("Group2_NativeParity_ForClosure_StackDepth_EvalOrder_Quote", func(t *testing.T) {
		dir := t.TempDir()
		bigCN := strings.Repeat("中文测试🚀\"\\\n", 1500) // >10k chars non-ASCII + escapes
		writeFilesAt(t, dir, map[string]string{
			"dado.dado": `data dado.manifest "g2"
dado.Manifest {
  name: "g2-parity",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
			"src/p/inf.dado": `pack p.inf "无限递归"
  in (n: int)
  out int
{
  1 + p.inf(n + 1)
}
`,
			"src/p/inner.dado": `pack p.inner[T] "带泛型默认参数的内层包"
  in (x: T, extra: list[T] = list {})
  out list[T]
{
  let mut res = extra
  list.push(mut items: res, val: x)
  res
}
`,
			"src/p/outer.dado": `pack p.outer[T] "外层同名 [T] 调内层 [T] 默认参数（传 list[T]）"
  in (v: T)
  out list[list[T]]
{
  p.inner(x: list { v })
}
`,
			"src/p/tag.dado": `type p.Tag "带副作用 Display 的类型"
{
  id: int,
}
defaults {
  core.Display: p.tag_disp,
}
`,
			"src/p/tag_disp.dado": `pack p.tag_disp "Display 提供者"
  in ()
  out core.Display[p.Tag]
{
  sys.print("disp")
  core.Display[p.Tag] {
    to_str: fn(t: p.Tag) -> str { f"T{t.id}" },
  }
}
`,
			"src/p/make_tag.dado": `pack p.make_tag "先打印 expr 再构造 Tag"
  in ()
  out p.Tag
{
  sys.print("expr")
  p.Tag { id: 7 }
}
`,
			"src/p/pipe_left.dado": `pack p.pipe_left "管道左值"
  in ()
  out int
{
  sys.print("left")
  10
}
`,
			"src/p/pipe_factory.dado": `pack p.pipe_factory "管道右侧工厂"
  in ()
  out rec { f: fn(int) -> int }
{
  sys.print("factory")
  rec { f: fn(x: int) -> int { x + 5 } }
}
`,
			"src/main/cli.dado": `app main.cli "Group2 原生语义对照"
  in ()
  out str
{
  // 1) for 循环闭包捕获必须为 [1, 2]
  let mut fns: list[fn() -> int] = list {}
  let nums = list { 1, 2 }
  for x in nums {
    list.push(mut items: fns, val: fn() -> int { x })
  }
  let c0 = list.at(items: fns, at: 0)()
  let c1 = list.at(items: fns, at: 1)()

  // 2) 通配符 match
  let wm = match 42 { _ => 1 }

  // 3) 同名泛型 [T] 调内层 [T] 默认参数
  let nested = p.outer(9)
  let nv = list.at(items: list.at(items: nested, at: 0), at: 0)

  // 4) 管道与 f-string 求值顺序（通过 sys.print 顺序验证）
  let pv = p.pipe_left() |> p.pipe_factory().f
  let fs_s = f"{p.make_tag()}"

  // 5) 无限递归在 task.scope 内隔离为 STACK_OVERFLOW
  let ovf = match task.scope(body: fn(g: task.Group) -> int! {
    let _ = g
    ok(p.inf(0))
  }) {
    err(let f) => str.contains(text: f.msg, sub: "STACK_OVERFLOW"),
    ok(_) => false,
  }

  // 6) 大非 ASCII 字符串转义正确性
  let big = ` + "`" + "" + "`" + `"placeholder"
  let _ = big
  f"for={c0},{c1};wm={wm};nv={nv};pv={pv};fs={fs_s};ovf={ovf}"
}
`,
		})
		// 把大非 ASCII 字符串写入独立 data 文件验证 goemit.quote 性能与往返正确性
		// 构造合法 Dado 字符串字面量
		escaped := strings.NewReplacer(`\`, `\\`, `"`, `\"`, "\n", `\n`).Replace(bigCN)
		writeFilesAt(t, dir, map[string]string{
			"src/p/big_cn.dado": "data p.big_cn \"大非 ASCII 字符串\"\n\"" + escaped + "\"\n",
			"src/main/cli.dado": `app main.cli "Group2 原生语义对照"
  in ()
  out str
{
  let mut fns: list[fn() -> int] = list {}
  let nums = list { 1, 2 }
  for x in nums {
    list.push(mut items: fns, val: fn() -> int { x })
  }
  let c0 = list.at(items: fns, at: 0)()
  let c1 = list.at(items: fns, at: 1)()
  let wm = match 42 { _ => 1 }
  let nested = p.outer(9)
  let nv = list.at(items: list.at(items: nested, at: 0), at: 0)
  let pv = p.pipe_left() |> p.pipe_factory().f
  let fs_s = f"{p.make_tag()}"
  let ovf = match task.scope(body: fn(g: task.Group) -> int! {
    let _ = g
    ok(p.inf(0))
  }) {
    err(let f) => str.contains(text: f.msg, sub: "STACK_OVERFLOW"),
    ok(_) => false,
  }
  let blen = str.len_chars(p.big_cn)
  f"for={c0},{c1};wm={wm};nv={nv};pv={pv};fs={fs_s};ovf={ovf};blen={blen}"
}
`,
		})

		// 解释器结果
		iCode, iOut, iErr := runCLI("--dir", dir, "run", "main.cli")
		if iCode != 0 {
			t.Fatalf("解释器运行失败: code=%d out=%s err=%s", iCode, iOut, iErr)
		}

		// 原生构建（验证大非 ASCII 字符串转译耗时合理 + go.mod >= 1.22）
		keepDir := filepath.Join(t.TempDir(), "g2_gen")
		binName := "g2_app"
		if stdruntime.GOOS == "windows" {
			binName += ".exe"
		}
		binPath := filepath.Join(t.TempDir(), binName)
		t0 := time.Now()
		bCode, bOut, bErr := runCLI("--dir", dir, "build", "-o", binPath, "--keep-gen", keepDir)
		elapsed := time.Since(t0)
		if bCode != 0 {
			t.Fatalf("Group2 dado build 失败: code=%d out=%s err=%s", bCode, bOut, bErr)
		}
		if elapsed > 30*time.Second {
			t.Fatalf("含 12k 非 ASCII 字符串构建耗时异常过长: %v", elapsed)
		}
		modBytes, err := os.ReadFile(filepath.Join(keepDir, "go.mod"))
		if err != nil || !strings.Contains(string(modBytes), "go 1.22") {
			t.Fatalf("期望生成 go.mod 包含 go 1.22，实际 err=%v content=%s", err, string(modBytes))
		}

		nCode, nOut, nErr := runNativeBin(t, binPath, dir)
		if nCode != 0 {
			t.Fatalf("Group2 原生运行失败: code=%d out=%s err=%s", nCode, nOut, nErr)
		}
		if strings.TrimSpace(iOut) != strings.TrimSpace(nOut) {
			t.Fatalf("解释器与原生输出不一致！\n解释器:\n%s\n原生:\n%s", iOut, nOut)
		}
		// 显式核对关键求值顺序与值
		lines := strings.Split(strings.TrimSpace(nOut), "\n")
		if len(lines) != 5 || strings.TrimSpace(lines[0]) != "left" || strings.TrimSpace(lines[1]) != "factory" ||
			strings.TrimSpace(lines[2]) != "expr" || strings.TrimSpace(lines[3]) != "disp" {
			t.Fatalf("管道或 f-string 求值顺序错误，实际输出:\n%s", nOut)
		}
		if !strings.Contains(lines[4], "for=1,2;wm=1;nv=9;pv=15;fs=T7;ovf=true;blen=12000") {
			t.Fatalf("核心结果断言不符: %s", lines[4])
		}
	})

	// 9-10: 原生 dado test 顶层 ?、assert.fail("") 必判 FAIL、间接断言精准行号、子进程异常退出核对
	t.Run("Group3_NativeTest_TopTry_EmptyFail_IndirectLoc", func(t *testing.T) {
		dir := t.TempDir()
		writeFilesAt(t, dir, map[string]string{
			"dado.dado": `data dado.manifest "g3"
dado.Manifest {
  name: "g3-test",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map { "go": map { "t.ping": "Ping" } },
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
			"src/t/ping.dado": `bridge t.ping "触发原生测试路径" in () out int!`,
			"host/go/t.go": `package thost

import (
	"context"
	"dado_gen/dado_rt"
)

func Ping(_ context.Context) dado_rt.Res[int64, dado_rt.CoreFail] {
	return dado_rt.Ok[int64, dado_rt.CoreFail](42)
}
`,
			"src/t/try_ok_test.dado": `test t.try_ok_test "顶层 ? 成功"
{
  let v = t.ping()?
  assert.eq(actual: v, expect: 42)
}
`,
			"src/t/try_err_test.dado": `test t.try_err_test "顶层 ? 遇到 err 失败"
{
  let bad: int! = err(core.fail(code: "E_BOOM", msg: "fail-via-try"))
  let _ = bad?
}
`,
			"src/t/empty_fail_test.dado": `test t.empty_fail_test "assert.fail 空串绝不能误判 PASS"
{
  assert.fail("")
}
`,
			"src/t/indirect_fail_test.dado": `test t.indirect_fail_test "间接调用 assert.fail 报告准确行号"
{
  let f = assert.fail
  f("indirect-boom")
}
`,
			"src/t/stack_overflow_test.dado": `test t.stack_overflow_test "无限递归被测试 runner 优雅捕获为 FAIL"
{
  let rec_f = fn(n: int) -> int { n }
  let _ = rec_f(1)
  let _ = t.ping()?
  let _ = t.inf_loop(0)
}
`,
			"src/t/inf_loop.dado": `pack t.inf_loop "无限递归" in (n: int) out int { 1 + t.inf_loop(n + 1) }`,
		})

		// 1) try_ok_test 通过
		code, out, errOut := runCLI("--dir", dir, "test", "t.try_ok_test")
		if code != 0 || !strings.Contains(out, "PASS t.try_ok_test") {
			t.Fatalf("try_ok_test 应通过: code=%d out=%s err=%s", code, out, errOut)
		}
		// 2) try_err_test 失败并含错误详情
		code, _, errOut = runCLI("--dir", dir, "test", "t.try_err_test")
		if code == 0 || !strings.Contains(errOut, "测试中 ? 遇到错误") || !strings.Contains(errOut, "E_BOOM") {
			t.Fatalf("try_err_test 应失败并带 E_BOOM: code=%d err=%s", code, errOut)
		}
		// 3) assert.fail("") 绝不能误报 PASS
		code, out, errOut = runCLI("--dir", dir, "test", "t.empty_fail_test")
		if code == 0 || strings.Contains(out, "PASS t.empty_fail_test") || !strings.Contains(errOut, "FAIL t.empty_fail_test") {
			t.Fatalf("assert.fail(\"\") 必须判 FAIL: code=%d out=%s err=%s", code, out, errOut)
		}
		// 4) 间接断言报告精准行号 src/t/indirect_fail_test.dado:4
		code, _, errOut = runCLI("--dir", dir, "test", "t.indirect_fail_test")
		if code == 0 || !strings.Contains(errOut, "src/t/indirect_fail_test.dado:4:") || !strings.Contains(errOut, "indirect-boom") {
			t.Fatalf("间接断言应报告准确行号 src/t/indirect_fail_test.dado:4: code=%d err=%s", code, errOut)
		}
		// 5) 无限递归在原生测试中被捕获为 FAIL STACK_OVERFLOW，不崩进程
		code, _, errOut = runCLI("--dir", dir, "test", "t.stack_overflow_test")
		if code == 0 || !strings.Contains(errOut, "STACK_OVERFLOW") {
			t.Fatalf("无限递归测试应优雅 FAIL 并含 STACK_OVERFLOW: code=%d err=%s", code, errOut)
		}
	})

	// 11-12: 带空格/#! 路径 replace + 纯消费主项目加载 main/host/go/go.mod + 修改本地 replace 失效缓存 + 拒绝 package main/dado_pkg_gen.go + --keep-gen 保护
	t.Run("Group4_GoMod_SpecialPath_PureConsumer_CacheInvalidation_KeepGen", func(t *testing.T) {
		base := t.TempDir()
		// 路径含空格与 #! 特殊字符
		repModDir := filepath.Join(base, "my #mod!dir")
		depDir := filepath.Join(base, "dep_only")
		mainDir := filepath.Join(base, "consumer_main")

		writeFilesAt(t, repModDir, map[string]string{
			"go.mod": "module example.com/specmod\n\ngo 1.22\n",
			"s.go":   "package specmod\n\nfunc Val() string { return \"rep-v1\" }\n",
		})
		writeFilesAt(t, depDir, map[string]string{
			"dado.dado": `data dado.manifest "dep_only"
dado.Manifest {
  name: "dep_only",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map { "go": map { "d.val": "GetVal" } },
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
			"src/d/val.dado": `bridge d.val "读取 specmod" in () out str`,
			"host/go/go.mod": "module dep_only_host\n\ngo 1.22\n\nrequire example.com/specmod v1.0.0\n",
			"host/go/d.go": `package deponly

import (
	"context"
	"example.com/specmod"
)

func GetVal(_ context.Context) string { return specmod.Val() }
`,
		})

		// 主项目自身完全不声明任何 bridge，仅消费 dep_only，但在 main/host/go/go.mod 提供 replace
		writeFilesAt(t, mainDir, map[string]string{
			"dado.dado": `data dado.manifest "consumer"
dado.Manifest {
  name: "consumer",
  version: "0.1.0",
  deps: map { "dep_only": "path:../dep_only" },
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
			"host/go/go.mod": "module consumer_host\n\ngo 1.22\n\nreplace example.com/specmod => \"../../../my #mod!dir\"\n",
			"src/main/cli.dado": `app main.cli "纯消费主项目"
  in ()
  out str
{
  d.val()
}
`,
		})

		// 1) 首次 dado run：纯消费主项目的 main/host/go/go.mod 生效且含空格/#! 的 replace 成功构建运行
		code, out1, err1 := runCLI("--dir", mainDir, "run", "main.cli")
		if code != 0 || strings.TrimSpace(out1) != "rep-v1" {
			t.Fatalf("纯消费主项目 + 特殊路径 replace 首次运行失败: code=%d out=%q err=%q", code, out1, err1)
		}

		// 2) 修改本地 replace 指向目录中的源码 -> 必须触发缓存失效产出 rep-v2
		if err := os.WriteFile(filepath.Join(repModDir, "s.go"), []byte("package specmod\n\nfunc Val() string { return \"rep-v2\" }\n"), 0644); err != nil {
			t.Fatal(err)
		}
		code, out2, err2 := runCLI("--dir", mainDir, "run", "main.cli")
		if code != 0 || strings.TrimSpace(out2) != "rep-v2" {
			t.Fatalf("修改本地 replace 目录后应触发缓存失效输出 rep-v2: code=%d out=%q err=%q", code, out2, err2)
		}

		// 3) 破坏缓存产物后，.meta 校验自动察觉并重新编译通过
		cacheRoot := filepath.Join(mainDir, ".dado", "cache")
		var cachedBin string
		_ = filepath.WalkDir(cacheRoot, func(p string, d os.DirEntry, e error) error {
			if e == nil && !d.IsDir() && (d.Name() == "bin" || d.Name() == "bin.exe") {
				cachedBin = p
			}
			return nil
		})
		if cachedBin == "" {
			t.Fatalf("未找到缓存二进制")
		}
		if err := os.WriteFile(cachedBin, []byte("corrupted"), 0644); err != nil {
			t.Fatal(err)
		}
		code, out3, err3 := runCLI("--dir", mainDir, "run", "main.cli")
		if code != 0 || strings.TrimSpace(out3) != "rep-v2" {
			t.Fatalf("损坏缓存后应自动检测并重编成功: code=%d out=%q err=%q", code, out3, err3)
		}

		// 4) --keep-gen 校验必须早于 --emit-ir，且合法重建时不删除目录内用户自定义文件
		unmarkedDir := filepath.Join(base, "unmarked")
		if err := os.MkdirAll(unmarkedDir, 0755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(filepath.Join(unmarkedDir, "keep_me.txt"), []byte("precious"), 0644); err != nil {
			t.Fatal(err)
		}
		irOut := filepath.Join(base, "should_not_exist.ir.json")
		code, _, bErr := runCLI("--dir", mainDir, "build", "--keep-gen", unmarkedDir, "--emit-ir", irOut)
		if code == 0 || !strings.Contains(bErr, ".dado-gen-marker") {
			t.Fatalf("期望拒绝无标记非空 --keep-gen: code=%d err=%s", code, bErr)
		}
		if _, statErr := os.Stat(irOut); statErr == nil {
			t.Fatalf("--keep-gen 校验失败后绝不应创建 --emit-ir 文件 %s", irOut)
		}

		goodKeep := filepath.Join(base, "good_keep")
		binOut := filepath.Join(base, "consumer.exe")
		code, _, bErr = runCLI("--dir", mainDir, "build", "-o", binOut, "--keep-gen", goodKeep)
		if code != 0 {
			t.Fatalf("首次 --keep-gen 构建失败: %s", bErr)
		}
		userNote := filepath.Join(goodKeep, "my_note.txt")
		if err := os.WriteFile(userNote, []byte("keep-this"), 0644); err != nil {
			t.Fatal(err)
		}
		code, _, bErr = runCLI("--dir", mainDir, "build", "-o", binOut, "--keep-gen", goodKeep)
		if code != 0 {
			t.Fatalf("二次 --keep-gen 构建失败: %s", bErr)
		}
		if raw, err := os.ReadFile(userNote); err != nil || string(raw) != "keep-this" {
			t.Fatalf("重建 --keep-gen 不应误删目录内用户自建文件: err=%v raw=%q", err, string(raw))
		}

		// 5) 拒绝 host/go/ 中使用 package main 或自定义 dado_pkg_gen.go
		badPkgMain := t.TempDir()
		writeFilesAt(t, badPkgMain, map[string]string{
			"dado.dado": `data dado.manifest "bm"
dado.Manifest {
  name: "bm", version: "0.1.0",
  deps: map[str, str] {}, aliases: map[str, str] {},
  bridges: map { "go": map { "x.f": "F" } },
  linters: list[str] {}, linter_config: map[str, map[str, str]] {},
}
`,
			"src/x/f.dado":      `bridge x.f "f" in () out int`,
			"src/main/cli.dado": `app main.cli "c" in () out int { x.f() }`,
			"host/go/m.go":      "package main\nimport \"context\"\nfunc F(_ context.Context) int64 { return 1 }\n",
		})
		if code, _, bErr := runCLI("--dir", badPkgMain, "build"); code == 0 || !strings.Contains(bErr, "package main") {
			t.Fatalf("期望拒绝 host/go/ 中的 package main: code=%d err=%s", code, bErr)
		}

		badGenName := t.TempDir()
		writeFilesAt(t, badGenName, map[string]string{
			"dado.dado": `data dado.manifest "bg"
dado.Manifest {
  name: "bg", version: "0.1.0",
  deps: map[str, str] {}, aliases: map[str, str] {},
  bridges: map { "go": map { "x.f": "F" } },
  linters: list[str] {}, linter_config: map[str, map[str, str]] {},
}
`,
			"src/x/f.dado":            `bridge x.f "f" in () out int`,
			"src/main/cli.dado":       `app main.cli "c" in () out int { x.f() }`,
			"host/go/dado_pkg_gen.go": "package xhost\nimport \"context\"\nfunc F(_ context.Context) int64 { return 1 }\n",
		})
		if code, _, bErr := runCLI("--dir", badGenName, "build"); code == 0 || !strings.Contains(bErr, "dado_pkg_gen.go") {
			t.Fatalf("期望拒绝 host/go/ 中重名 dado_pkg_gen.go: code=%d err=%s", code, bErr)
		}
	})
}
