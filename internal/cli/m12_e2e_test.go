package cli_test

import (
	"os"
	"path/filepath"
	stdruntime "runtime"
	"strings"
	"testing"
)

func TestM12_B1B2_TypedHostGoBridges(t *testing.T) {
	t.Run("FullTypedABI_HandleInRecord_Generic_Recursive_Alias_FieldNaming_MapKeys_NonDCE_FindHostGo", func(t *testing.T) {
		base := t.TempDir()
		libDir := filepath.Join(base, "httplib")
		mainDir := filepath.Join(base, "app")

		writeFilesAt(t, libDir, map[string]string{
			"dado.dado": `data dado.manifest "httplib"
dado.Manifest {
  name: "httplib",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map {
    "go": map {
      "http.next_req": "NextReq",
      "http.reply": "Reply",
      "http.eval_expr": "EvalExpr",
      "http.bad_ptr_expr": "BadPtrExpr",
      "http.bad_nil_expr": "BadNilExpr",
      "http.deep_chain": "DeepChain",
      "http.page_map": "PageMap",
      "http.echo_weird": "EchoWeird",
      "http.route_lookup": "RouteLookup",
      "http.unused_beta": "UnusedBeta",
      "http.seal_roundtrip": "SealRoundtrip",
      "http.disambig": "Disambig",
    },
  },
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
			"src/http/responder.dado": `sealed type http.Responder "自定义空句柄：HTTP 响应句柄" {}`,
			"src/http/req.dado": `type http.Req "请求头"
{
  req_id: str,
  path: str,
}
`,
			"src/http/req_alias.dado": `type http.ReqAlias "请求别名" http.Req`,
			"src/http/incoming.dado": `type http.Incoming "句柄与数据自由混装的组合记录"
{
  req: http.ReqAlias,
  handle: http.Responder,
}
`,
			"src/http/expr.dado": `type http.Expr "递归枚举（含无载荷、单载荷 Value 与记录载荷）"
enum {
  Zero,
  Lit(int),
  Add { left: http.Expr, right: http.Expr },
}
`,
			"src/http/chain.dado": `type http.Chain "通过 Opt 自递归的记录（用于测试 512 深度保护）"
{
  val: int,
  next: http.Chain?,
}
`,
			"src/http/page.dado": `type http.Page[T] "泛型具名记录"
{
  items: list[T],
  total: int,
}
`,
			"src/http/weird.dado": `type http.Weird "中文、前导下划线、DadoEqual 冲突与 a_b/a__b 碰撞测试"
{
  名称: str,
  _hidden: int,
  dado_equal: bool,
  a_b: int,
  a__b: int,
}
`,
			"src/http/route_key.dado": `type http.RouteKey "含 bytes.Bytes 的无句柄 Map 键记录"
{
  method: str,
  raw_path: bytes.Bytes,
}
`,
			"src/http/beta_only.dado": `type http.BetaOnly "仅被未被主项目调用的 bridge 使用的结构体（验证全包非 DCE 生成）"
{
  tag: str,
}
`,
			"src/http/local_secret.dado": `sealed type http.LocalSecret "同包同领域非句柄 sealed 类型（允许同区过桥）"
{
  token: str,
}
`,
			"src/http/make_secret.dado": `pack http.make_secret "构造同领域 LocalSecret"
  in (token: str)
  out http.LocalSecret
{
  http.LocalSecret { token: token }
}
`,
			"src/http/read_secret.dado": `pack http.read_secret "读取同领域 LocalSecret"
  in (s: http.LocalSecret)
  out str
{
  s.token
}
`,
			"src/http/item.dado":  `type http.Item "http 领域同名 Item" { a: int }`,
			"src/store/item.dado": `type store.Item "store 领域同名 Item" { b: str }`,
			"src/http/next_req.dado": `bridge http.next_req "拉取含句柄的组合请求"
  in (path: str)
  out http.Incoming!
`,
			"src/http/reply.dado": `bridge http.reply "通过句柄返回响应"
  in (handle: http.Responder, body: str)
  out str
`,
			"src/http/eval_expr.dado": `bridge http.eval_expr "往返并加工递归枚举"
  in (e: http.Expr)
  out http.Expr
`,
			"src/http/bad_ptr_expr.dado": `bridge http.bad_ptr_expr "返回指针变体枚举环触发契约违约"
  in ()
  out http.Expr
`,
			"src/http/bad_nil_expr.dado": `bridge http.bad_nil_expr "返回 nil 枚举接口触发契约违约"
  in ()
  out http.Expr
`,
			"src/http/deep_chain.dado": `bridge http.deep_chain "返回超过 512 层的嵌套记录触发深度上限"
  in ()
  out http.Chain
`,
			"src/http/page_map.dado": `bridge http.page_map "泛型具名 Page[T] 与匿名 rec 往返"
  in (p: http.Page[int], meta: rec { label: str, weight: int })
  out http.Page[str]
`,
			"src/http/echo_weird.dado": `bridge http.echo_weird "特殊导出字段名往返"
  in (w: http.Weird)
  out http.Weird
`,
			"src/http/route_lookup.dado": `bridge http.route_lookup "无句柄 Record 作 dado_rt.Map 键查找与写入"
  in (m: map[http.RouteKey, int], probe: http.RouteKey)
  out map[http.RouteKey, int]
`,
			"src/http/unused_beta.dado": `bridge http.unused_beta "主项目不调用，验证 dado_bridge_gen.go 全包非 DCE 生成"
  in (b: http.BetaOnly)
  out http.BetaOnly
`,
			"src/http/seal_roundtrip.dado": `bridge http.seal_roundtrip "同包同领域非句柄 sealed 往返"
  in (s: http.LocalSecret)
  out http.LocalSecret
`,
			"src/http/disambig.dado": `bridge http.disambig "跨领域同名短类型消歧"
  in (x: http.Item, y: store.Item)
  out str
`,
			"host/go/http_host.go": `package httphost

import (
	"context"
	"dado_gen/dado_rt"
	"fmt"
)

type respState struct {
	reqID string
}

func NextReq(_ context.Context, path string) dado_rt.Res[Incoming, dado_rt.CoreFail] {
	h := dado_rt.NewHandle(DadoPackageID, "http.Responder", &respState{reqID: "req-42"})
	return dado_rt.Ok[Incoming, dado_rt.CoreFail](Incoming{
		Req:    Req{ReqId: "req-42", Path: path},
		Handle: h,
	})
}

func Reply(_ context.Context, h *dado_rt.Handle, body string) string {
	st := h.Data.(*respState)
	return st.reqID + ":" + body
}

func EvalExpr(_ context.Context, e Expr) Expr {
	return ExprAdd{
		Left:  e,
		Right: ExprLit{Value: 10},
	}
}

func BadPtrExpr(_ context.Context) Expr {
	// 故意返回指针变体环：值类型 switch 必须立刻在 default 拦住并报 BRIDGE_CONTRACT_VIOLATION
	cy := &ExprAdd{}
	cy.Left = cy
	cy.Right = ExprZero{}
	return cy
}

func BadNilExpr(_ context.Context) Expr {
	return nil
}

func DeepChain(_ context.Context) Chain {
	cur := Chain{Val: 0, Next: dado_rt.Box(dado_rt.None[Chain]())}
	for i := 1; i <= 520; i++ {
		cur = Chain{Val: int64(i), Next: dado_rt.Box(dado_rt.Some(cur))}
	}
	return cur
}

func PageMap(_ context.Context, p Page[int64], meta RecLabelWeight) Page[string] {
	es := p.Items.Elems()
	out := make([]string, len(es))
	for i, v := range es {
		out[i] = fmt.Sprintf("%s:%d", meta.Label, v+meta.Weight)
	}
	return Page[string]{
		Items: dado_rt.NewList(out...),
		Total: p.Total,
	}
}

func EchoWeird(_ context.Context, w Weird) Weird {
	return Weird{
		F_名称:       w.F_名称 + "!",
		F__hidden:  w.F__hidden + 1,
		DadoEqual_: !w.DadoEqual_,
		AB:         w.AB * 2,
		AB_2:       w.AB_2 * 3,
	}
}

func RouteLookup(ctx context.Context, m dado_rt.Map[RouteKey, int64], probe RouteKey) dado_rt.Map[RouteKey, int64] {
	base := int64(0)
	if v := m.Get(probe); v.IsSome() {
		base = v.Unwrap()
	}
	dado_rt.MapSet(ctx, &m, probe, base+100)
	return m
}

// 主项目故意不调用 UnusedBeta，若 dado_bridge_gen.go 被 DCE 裁剪掉 BetaOnly 则此处会编译失败！
func UnusedBeta(_ context.Context, b BetaOnly) BetaOnly {
	return BetaOnly{Tag: b.Tag + "!"}
}

func SealRoundtrip(_ context.Context, s LocalSecret) LocalSecret {
	return LocalSecret{Token: "ok:" + s.Token}
}

func Disambig(_ context.Context, x HttpItem, y StoreItem) string {
	return fmt.Sprintf("%d:%s", x.A, y.B)
}
`,
		})

		writeFilesAt(t, mainDir, map[string]string{
			"dado.dado": `data dado.manifest "app"
dado.Manifest {
  name: "m12-typed-app",
  version: "0.1.0",
  deps: map { "httplib": "path:../httplib" },
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
			"src/main/eval_local.dado": `pack main.eval_local "计算递归表达式值"
  in (e: http.Expr)
  out int
{
  match e {
    .Zero => 0,
    .Lit(let n) => n,
    .Add { let left, let right } => main.eval_local(left) + main.eval_local(right),
  }
}
`,
			"src/main/cli.dado": `app main.cli "验证强类型 host/go/ 全部特性"
  in (mode: str)
  out str!
{
  if mode == "ok" {
    let inc = http.next_req("/hello")?
    let rep = http.reply(handle: inc.handle, body: inc.req.path)

    let e = http.eval_expr(http.Expr.Add { left: http.Expr.Lit(5), right: http.Expr.Zero })
    let ev = main.eval_local(e)

    let pg = http.page_map(p: http.Page[int] { items: list { 1, 2 }, total: 2 }, meta: rec { label: "k", weight: 10 })
    let pg_s = str.join(items: pg.items, sep: ",")

    let w = http.echo_weird(http.Weird { 名称: "甲", _hidden: 7, dado_equal: true, a_b: 4, a__b: 5 })

    let rk = http.RouteKey { method: "GET", raw_path: bytes.from_str("/v1") }
    let rm: map[http.RouteKey, int] = map { rk: 23 }
    let rm2 = http.route_lookup(m: rm, probe: http.RouteKey { method: "GET", raw_path: bytes.from_str("/v1") })
    let rv = map.get(items: rm2, key: http.RouteKey { method: "GET", raw_path: bytes.from_str("/v1") }) ?? -1

    let sec = http.seal_roundtrip(http.make_secret("tok"))
    let dis = http.disambig(x: http.Item { a: 9 }, y: store.Item { b: "ok" })

    ret ok(f"rep={rep};ev={ev};pg={pg_s}/{pg.total};w={w.名称}/{w._hidden}/{w.dado_equal}/{w.a_b}/{w.a__b};rv={rv};sec={http.read_secret(sec)};dis={dis}")
  }
  let res = task.scope(body: fn(g: task.Group) -> str! {
    let _ = g
    if mode == "ptr_cycle" {
      let _ = http.bad_ptr_expr()
    } else if mode == "nil_enum" {
      let _ = http.bad_nil_expr()
    } else {
      let _ = http.deep_chain()
    }
    ok("unreachable")
  })
  match res {
    err(let f) => ok(f"{f.code}:{f.msg}"),
    ok(let s) => ok(s),
  }
}
`,
		})

		// 1. 验证 dado find 默认 0 Go 噪声，--host go 输出 Go 签名与自动注入结构体
		code, fOut, fErr := runCLI("--dir", mainDir, "find", "http.next_req")
		if code != 0 {
			t.Fatalf("dado find 失败: code=%d err=%s", code, fErr)
		}
		if strings.Contains(fOut, "context.Context") || strings.Contains(fOut, "type Incoming struct") {
			t.Fatalf("默认 dado find 绝不可输出 Go 噪声:\n%s", fOut)
		}

		code, fgOut, fgErr := runCLI("--dir", mainDir, "find", "--host", "go", "http.next_req")
		if code != 0 {
			t.Fatalf("dado find --host go 失败: code=%d err=%s", code, fgErr)
		}
		for _, want := range []string{"go: func NextReq(ctx context.Context, path string) dado_rt.Res[Incoming, dado_rt.CoreFail]", "type Incoming struct", "Handle *dado_rt.Handle", "type Req struct", "ReqId string"} {
			if !strings.Contains(fgOut, want) {
				t.Fatalf("dado find --host go 缺少 %q，实际输出:\n%s", want, fgOut)
			}
		}

		// 2. 验证 dado build 成功（且 UnusedBeta 未被调用时 BetaOnly 仍被非 DCE 全包生成）
		binName := "m12_app"
		if stdruntime.GOOS == "windows" {
			binName += ".exe"
		}
		binPath := filepath.Join(t.TempDir(), binName)
		code, bOut, bErr := runCLI("--dir", mainDir, "build", "-o", binPath)
		if code != 0 {
			t.Fatalf("dado build 失败: code=%d\nout:\n%s\nerr:\n%s", code, bOut, bErr)
		}

		// 确认用户源码目录 host/go/ 零生成文件污染
		if _, err := os.Stat(filepath.Join(libDir, "host", "go", "dado_bridge_gen.go")); !os.IsNotExist(err) {
			t.Fatalf("用户 host/go/ 目录不应落地 dado_bridge_gen.go")
		}

		// 3. 运行原生二进制验证全部正例 + 指针环/nil枚举/512深度保护
		nCode, nOut, nErr := runNativeBin(t, binPath, mainDir, "--mode", "ok")
		want := `ok("rep=req-42:/hello;ev=15;pg=k:11,k:12/2;w=甲!/8/false/8/15;rv=123;sec=ok:tok;dis=9:ok")`
		if nCode != 0 || strings.TrimSpace(nOut) != want {
			t.Fatalf("强类型桥接正例输出不符: code=%d err=%s\nwant: %s\ngot:  %s", nCode, nErr, want, strings.TrimSpace(nOut))
		}

		for _, negMode := range []string{"ptr_cycle", "nil_enum", "deep_chain"} {
			nc, no, ne := runNativeBin(t, binPath, mainDir, "--mode", negMode)
			if nc != 0 || !strings.Contains(no, "[BRIDGE_CONTRACT_VIOLATION]") {
				t.Fatalf("负例 %s 期望触发 BRIDGE_CONTRACT_VIOLATION，实际 code=%d out=%q err=%q", negMode, nc, no, ne)
			}
		}

		// 4. 改字段名编译报错测试：修改 Dado 字段 req_id -> request_id，Go 桥接未同步应立刻编译失败
		if err := os.WriteFile(filepath.Join(libDir, "src", "http", "req.dado"), []byte("type http.Req \"请求头\"\n{\n  request_id: str,\n  path: str,\n}\n"), 0644); err != nil {
			t.Fatal(err)
		}
		code, _, bErr = runCLI("--dir", mainDir, "build", "-o", binPath)
		if code == 0 || !strings.Contains(bErr, "ReqId") {
			t.Fatalf("Dado 改字段名后 Go 桥接未同步应触发编译报错提及 ReqId，实际 code=%d err=%s", code, bErr)
		}
	})

	t.Run("CrossAreaAndCrossPkg_SealedForbidden", func(t *testing.T) {
		// 跨领域非句柄 sealed type 过桥必须在 dado check 阶段报 [BRIDGE_SEALED_FORBIDDEN]
		dir1 := t.TempDir()
		writeFilesAt(t, dir1, map[string]string{
			"dado.dado": `data dado.manifest "s1"
dado.Manifest {
  name: "s1", version: "0.1.0",
  deps: map[str, str] {}, aliases: map[str, str] {},
  bridges: map { "go": map { "api.steal": "Steal" } },
  linters: list[str] {}, linter_config: map[str, map[str, str]] {},
}
`,
			"src/auth/token.dado": `sealed type auth.Token "非句柄 sealed" { raw: str }`,
			"src/api/steal.dado":  `bridge api.steal "跨领域传非句柄 sealed" in (t: auth.Token) out int`,
			"host/go/api.go":      "package apihost\nimport \"context\"\nfunc Steal(_ context.Context, _ any) int64 { return 0 }\n",
		})
		if code, _, errOut := runCLI("--dir", dir1, "check"); code == 0 || !strings.Contains(errOut, "[BRIDGE_SEALED_FORBIDDEN]") {
			t.Fatalf("跨领域非句柄 sealed 应报 [BRIDGE_SEALED_FORBIDDEN]，实际 code=%d err=%s", code, errOut)
		}

		// 跨包同领域非句柄 sealed type 过桥同样必须报 [BRIDGE_SEALED_FORBIDDEN]
		base := t.TempDir()
		depDir := filepath.Join(base, "authlib")
		mainDir := filepath.Join(base, "mainapp")
		writeFilesAt(t, depDir, map[string]string{
			"dado.dado": `data dado.manifest "authlib"
dado.Manifest {
  name: "authlib", version: "0.1.0",
  deps: map[str, str] {}, aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {}, linter_config: map[str, map[str, str]] {},
}
`,
			"src/auth/token.dado": `sealed type auth.Token "外部库非句柄 sealed" { raw: str }`,
		})
		writeFilesAt(t, mainDir, map[string]string{
			"dado.dado": `data dado.manifest "mainapp"
dado.Manifest {
  name: "mainapp", version: "0.1.0",
  deps: map { "authlib": "path:../authlib" }, aliases: map[str, str] {},
  bridges: map { "go": map { "auth.steal": "Steal" } },
  linters: list[str] {}, linter_config: map[str, map[str, str]] {},
}
`,
			"src/auth/steal.dado": `bridge auth.steal "跨包传非句柄 sealed" in (t: auth.Token) out int`,
			"host/go/auth.go":     "package authhost\nimport \"context\"\nfunc Steal(_ context.Context, _ any) int64 { return 0 }\n",
		})
		if code, _, errOut := runCLI("--dir", mainDir, "check"); code == 0 || !strings.Contains(errOut, "[BRIDGE_SEALED_FORBIDDEN]") {
			t.Fatalf("跨包非句柄 sealed 应报 [BRIDGE_SEALED_FORBIDDEN]，实际 code=%d err=%s", code, errOut)
		}
	})
}

func TestM12_B3_CoreWithCleanup_Parity_And_Purity(t *testing.T) {
	dir := t.TempDir()
	writeFilesAt(t, dir, map[string]string{
		"dado.dado": `data dado.manifest "cleanup"
dado.Manifest {
  name: "m12-cleanup",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
		"src/demo/pure_clean.dado": `pack demo.pure_clean "纯计算 with_cleanup"
  in (x: int)
  out int
{
  core.with_cleanup(
    work: fn() -> int { x + 1 },
    cleanup: fn() -> () { () },
  )
}
`,
		"src/demo/impure_clean.dado": `pack demo.impure_clean "不纯 cleanup 穿透纯度"
  in (x: int)
  out int
{
  core.with_cleanup(
    work: fn() -> int { x + 1 },
    cleanup: fn() -> () {
      let _ = sys.clock_now()
      ()
    },
  )
}
`,
		"src/demo/run.dado": `app demo.run "双端等价验证 core.with_cleanup 五大场景"
  in ()
  out str
{
  // 1. 正常返回
  let c1 = sync.box_new(0)
  let r1 = core.with_cleanup(
    work: fn() -> int { 42 },
    cleanup: fn() -> () {
      sync.box_update(box: c1, f: fn(mut n: int) -> () { n = n + 1 })
    },
  )
  let n1 = sync.box_get(c1)

  // 2. 业务 err(...)
  let c2 = sync.box_new(0)
  let r2 = core.with_cleanup(
    work: fn() -> int! { err(core.fail(code: "BIZ", msg: "bad")) },
    cleanup: fn() -> () {
      sync.box_update(box: c2, f: fn(mut n: int) -> () { n = n + 1 })
    },
  )
  let s2 = match r2 {
    ok(_) => "ok",
    err(let f) => f.code,
  }
  let n2 = sync.box_get(c2)

  // 3. work 硬中止（且 T = int!，验证解释器绝不误吞为 BRIDGE_PANIC）
  let c3 = sync.box_new(0)
  let r3 = task.scope(body: fn(g: task.Group) -> int! {
    let _ = g
    core.with_cleanup(
      work: fn() -> int! {
        let z = 0
        ok(1 / z)
      },
      cleanup: fn() -> () {
        sync.box_update(box: c3, f: fn(mut n: int) -> () { n = n + 1 })
      },
    )
  })
  let s3 = match r3 {
    ok(_) => "ok",
    err(let f) => f"{f.code}:{f.msg}",
  }
  let n3 = sync.box_get(c3)

  // 4. work 正常 + cleanup 硬中止
  let r4 = task.scope(body: fn(g: task.Group) -> int! {
    let _ = g
    ok(core.with_cleanup(
      work: fn() -> int { 7 },
      cleanup: fn() -> () {
        let xs: list[int] = list {}
        let _ = list.at(items: xs, at: 0)
        ()
      },
    ))
  })
  let s4 = match r4 {
    ok(_) => "ok",
    err(let f) => f"{f.code}:{f.msg}",
  }

  // 5. 双重硬中止（保留 work 原始硬中止并按统一格式追加 cleanup 失败摘要）
  let r5 = task.scope(body: fn(g: task.Group) -> int! {
    let _ = g
    ok(core.with_cleanup(
      work: fn() -> int {
        let z = 0
        1 / z
      },
      cleanup: fn() -> () {
        let xs: list[int] = list {}
        let _ = list.at(items: xs, at: 9)
        ()
      },
    ))
  })
  let s5 = match r5 {
    ok(_) => "ok",
    err(let f) => f"{f.code}:{f.msg}",
  }

  f"r1={r1}/{n1}|r2={s2}/{n2}|r3={n3}/{s3}|r4={s4}|r5={s5}"
}
`,
		"src/demo/pure_test.dado": `test demo.pure_test "纯度穿透断言" {
  assert.is_pure(demo.pure_clean)
  assert.eq(actual: demo.pure_clean(41), expect: 42)
}
`,
	})

	// 纯度与 test 检查
	if code, out, errOut := runCLI("--dir", dir, "test"); code != 0 {
		t.Fatalf("pure_test 失败: code=%d out=%s err=%s", code, out, errOut)
	}
	code, fOut, _ := runCLI("--dir", dir, "find", "demo.impure_clean")
	if code != 0 || !strings.Contains(fOut, "sys.clock_now") {
		t.Fatalf("impure_clean 应穿透标记 sys.clock_now，实际:\n%s", fOut)
	}

	// 解释器运行
	iCode, iOut, iErr := runCLI("--dir", dir, "run", "demo.run")
	if iCode != 0 {
		t.Fatalf("解释器运行失败: code=%d err=%s", iCode, iErr)
	}

	// 原生编译运行
	binName := "cleanup_bin"
	if stdruntime.GOOS == "windows" {
		binName += ".exe"
	}
	binPath := filepath.Join(t.TempDir(), binName)
	if code, _, bErr := runCLI("--dir", dir, "build", "demo.run", "-o", binPath); code != 0 {
		t.Fatalf("dado build 失败: code=%d err=%s", code, bErr)
	}
	nCode, nOut, nErr := runNativeBin(t, binPath, dir)
	if nCode != 0 {
		t.Fatalf("原生运行失败: code=%d err=%s", nCode, nErr)
	}

	gotI := strings.ReplaceAll(strings.TrimSpace(iOut), "TASK_ABORTED:任务组捕获硬中止: ", "TASK_ABORTED:")
	gotN := strings.TrimSpace(nOut)
	if gotI != gotN {
		t.Fatalf("core.with_cleanup 解释器与原生输出必须 100%% 等价!\ninterp: %s\nnative: %s", gotI, gotN)
	}
	if strings.Contains(gotI, "BRIDGE_PANIC") {
		t.Fatalf("work 硬中止 (T = int!) 绝不可被误吞为 BRIDGE_PANIC:\n%s", gotI)
	}
	for _, must := range []string{
		"r1=42/1",
		"r2=BIZ/1",
		"r3=1/TASK_ABORTED:[DIV_BY_ZERO]",
		"r4=TASK_ABORTED:[INDEX_OUT_OF_BOUNDS]",
		"r5=TASK_ABORTED:[DIV_BY_ZERO]",
		"cleanup 同样触发硬中止: [INDEX_OUT_OF_BOUNDS]",
	} {
		if !strings.Contains(gotI, must) {
			t.Fatalf("输出缺少 %q:\n%s", must, gotI)
		}
	}

	// 负例：assert.is_pure 拒绝不纯 cleanup 的 demo.impure_clean
	negDir := t.TempDir()
	writeFilesAt(t, negDir, map[string]string{
		"src/demo/impure_clean.dado": `pack demo.impure_clean "不纯"
  in (x: int)
  out int
{
  core.with_cleanup(
    work: fn() -> int { x },
    cleanup: fn() -> () {
      let _ = sys.clock_now()
      ()
    },
  )
}
`,
		"src/demo/bad_test.dado": `test demo.bad_test "应拒绝" {
  assert.is_pure(demo.impure_clean)
}
`,
	})
	if code, out, errOut := runCLI("--dir", negDir, "test"); code == 0 || !strings.Contains(out+errOut, "sys.clock_now") {
		t.Fatalf("不纯 cleanup 应被 assert.is_pure 拒绝，实际 code=%d out=%s err=%s", code, out, errOut)
	}
}

func TestM12_B3_InternalVisibilityIsolation(t *testing.T) {
	t.Run("ValidEncapsulation_MultiDepNoConflict_WithServerNative_FindAndCallers", func(t *testing.T) {
		base := t.TempDir()
		libADir := filepath.Join(base, "http_lib")
		libBDir := filepath.Join(base, "aux_lib")
		mainDir := filepath.Join(base, "main_app")

		// http_lib: internal.listen/close 桥接 + 公开 http.with_server 围栏 + 公开 type defaults 使用 internal 实现 + 公开 pack 默认参数调 internal + internal_audit 公开领域
		writeFilesAt(t, libADir, map[string]string{
			"dado.dado": `data dado.manifest "http_lib"
dado.Manifest {
  name: "http_lib",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map { "go": map { "internal.listen": "Listen", "internal.close": "Close", "internal.get_port": "GetPort" } },
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
			"src/internal/srv_handle.dado": `sealed type internal.SrvHandle "内部句柄" {}`,
			"src/internal/listen.dado":     `bridge internal.listen "内部监听" in (port: int) out internal.SrvHandle`,
			"src/internal/close.dado":      `bridge internal.close "内部关闭" in (h: internal.SrvHandle) out ()`,
			"src/internal/get_port.dado":   `bridge internal.get_port "读取端口" in (h: internal.SrvHandle) out int`,
			"src/internal/helper.dado":     `pack internal.helper "与 aux_lib 同名内部辅助" in () out str { "http-internal" }`,
			"src/internal/req_disp.dado": `data internal.req_disp "公开契约的内部实现"
core.Display[http.ReqInfo] {
  to_str: fn(r: http.ReqInfo) -> str { f"Req({r.tag})" },
}
`,
			"src/http/req_info.dado": `type http.ReqInfo "公开类型，defaults 实现放 internal.*"
{
  tag: str,
}
defaults {
  core.Display: internal.req_disp,
}
`,
			"src/http/with_server.dado": `pack http.with_server[T] "公开围栏：封装内部 listen/close 并借 core.with_cleanup 保证关闭"
  in (port: int, f: fn(int) -> T, label: str = internal.helper())
  out rec { label: str, val: T }
{
  let h = internal.listen(port)
  let res = core.with_cleanup(
    work: fn() -> T { f(internal.get_port(h)) },
    cleanup: fn() -> () { internal.close(h) },
  )
  rec { label: label, val: res }
}
`,
			"src/internal_audit/ping.dado": `pack internal_audit.ping "前缀 internal_ 不是 internal，保持公开"
  in ()
  out str
{
  "audit-ok"
}
`,
			"host/go/srv.go": `package httplibhost

import (
	"context"
	"dado_gen/dado_rt"
	"sync/atomic"
)

type srvState struct {
	port   int64
	closed atomic.Bool
}

func Listen(_ context.Context, port int64) *dado_rt.Handle {
	return dado_rt.NewHandle(DadoPackageID, "internal.SrvHandle", &srvState{port: port})
}

func GetPort(_ context.Context, h *dado_rt.Handle) int64 {
	return h.Data.(*srvState).port
}

func Close(_ context.Context, h *dado_rt.Handle) dado_rt.Unit {
	h.Data.(*srvState).closed.Store(true)
	return dado_rt.Unit{}
}
`,
		})

		// aux_lib 也有同名 src/internal/helper.dado，必须与 http_lib 零冲突
		writeFilesAt(t, libBDir, map[string]string{
			"dado.dado": `data dado.manifest "aux_lib"
dado.Manifest {
  name: "aux_lib",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
			"src/internal/helper.dado": `pack internal.helper "aux_lib 私有辅助" in () out str { "aux-internal" }`,
			"src/aux/tag.dado":         `pack aux.tag "公开包装" in () out str { internal.helper() }`,
		})

		// main_app 自己也有 src/internal/local_fn.dado
		writeFilesAt(t, mainDir, map[string]string{
			"dado.dado": `data dado.manifest "main_app"
dado.Manifest {
  name: "main_app",
  version: "0.1.0",
  deps: map { "http_lib": "path:../http_lib", "aux_lib": "path:../aux_lib" },
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
			"src/internal/local_fn.dado": `pack internal.local_fn "主项目自身私有包" in () out str { "main-internal" }`,
			"src/main/cli.dado": `app main.cli "验证合法封装与原生运行"
  in ()
  out str
{
  let r = http.with_server(port: 8080, f: fn(p: int) -> str { f"port={p}" })
  let disp = f"{http.ReqInfo { tag: "hi" }}"
  f"{r.label}|{r.val}|{disp}|{aux.tag()}|{internal_audit.ping()}|{internal.local_fn()}"
}
`,
		})

		// 1. check 与原生 run 均应绿灯
		if code, _, errOut := runCLI("--dir", mainDir, "check"); code != 0 {
			t.Fatalf("合法 internal 封装 dado check 失败: code=%d err=%s", code, errOut)
		}
		code, out, errOut := runCLI("--dir", mainDir, "run", "main.cli")
		want := "http-internal|port=8080|Req(hi)|aux-internal|audit-ok|main-internal"
		if code != 0 || strings.TrimSpace(out) != want {
			t.Fatalf("原生 run 失败: code=%d err=%s\nwant: %s\ngot:  %s", code, errOut, want, strings.TrimSpace(out))
		}

		// 2. dado find 隐藏外部依赖 internal.*，但保留主项目自身 internal.local_fn 且不报 [冲突]
		code, fOut, fErr := runCLI("--dir", mainDir, "find", "internal.")
		if code != 0 {
			t.Fatalf("dado find 失败: code=%d err=%s", code, fErr)
		}
		if !strings.Contains(fOut, "internal.local_fn") {
			t.Fatalf("dado find 应保留主项目自身 internal.local_fn:\n%s", fOut)
		}
		if strings.Contains(fOut, "[冲突]") {
			t.Fatalf("多外部库各自 src/internal/ 绝不可报 [冲突]:\n%s", fOut)
		}
		// 通过 --json 精确核验绝无任何外部依赖的 internal.* 单元卡片暴露
		code, fJSON, fJErr := runCLI("--dir", mainDir, "find", "--json", "internal.")
		if code != 0 {
			t.Fatalf("dado find --json 失败: code=%d err=%s", code, fJErr)
		}
		for _, forbidden := range []string{`"name": "internal.helper"`, `"name": "internal.listen"`, `"name": "internal.SrvHandle"`} {
			if strings.Contains(fJSON, forbidden) {
				t.Fatalf("dado find --json 应彻底隐藏外部依赖的 %s:\n%s", forbidden, fJSON)
			}
		}

		// 3. dado callers 拒绝查询外部依赖 internal.*，允许查询本包 internal.local_fn
		if code, _, errOut := runCLI("--dir", mainDir, "callers", "http_lib::internal.listen"); code == 0 || !strings.Contains(errOut, "[INTERNAL_UNIT_FORBIDDEN]") {
			t.Fatalf("dado callers 应拒绝 http_lib::internal.listen，实际 code=%d err=%s", code, errOut)
		}
		if code, _, errOut := runCLI("--dir", mainDir, "callers", "internal.helper"); code == 0 || !strings.Contains(errOut, "[INTERNAL_UNIT_FORBIDDEN]") {
			t.Fatalf("dado callers 应拒绝外部依赖 internal.helper，实际 code=%d err=%s", code, errOut)
		}
		if code, cOut, cErr := runCLI("--dir", mainDir, "callers", "internal.local_fn"); code != 0 || !strings.Contains(cOut, "main.cli") {
			t.Fatalf("dado callers 应允许查询本包 internal.local_fn，实际 code=%d out=%s err=%s", code, cOut, cErr)
		}
	})

	t.Run("CrossPkgAccess_Reports_INTERNAL_UNIT_FORBIDDEN", func(t *testing.T) {
		base := t.TempDir()
		depDir := filepath.Join(base, "dep")
		writeFilesAt(t, depDir, map[string]string{
			"dado.dado": `data dado.manifest "dep"
dado.Manifest {
  name: "dep", version: "0.1.0",
  deps: map[str, str] {}, aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {}, linter_config: map[str, map[str, str]] {},
}
`,
			"src/internal/secret.dado": `type internal.Secret "私有" { v: int }`,
			"src/internal/work.dado":   `pack internal.work "私有函数" in () out int { 1 }`,
		})

		cases := []struct {
			name  string
			files map[string]string
		}{
			{
				name: "直接调用外部internal函数",
				files: map[string]string{
					"dado.dado": `data dado.manifest "m"
dado.Manifest { name: "m", version: "0.1.0", deps: map { "dep": "path:../dep" }, aliases: map[str, str] {}, bridges: map[str, map[str, str]] {}, linters: list[str] {}, linter_config: map[str, map[str, str]] {} }`,
					"src/m/use.dado": `pack m.use "bad" in () out int { internal.work() }`,
				},
			},
			{
				name: "引用外部internal类型",
				files: map[string]string{
					"dado.dado": `data dado.manifest "m"
dado.Manifest { name: "m", version: "0.1.0", deps: map { "dep": "path:../dep" }, aliases: map[str, str] {}, bridges: map[str, map[str, str]] {}, linters: list[str] {}, linter_config: map[str, map[str, str]] {} }`,
					"src/m/use.dado": `pack m.use "bad" in (s: internal.Secret) out int { 1 }`,
				},
			},
			{
				name: "aliases映射外部internal单元",
				files: map[string]string{
					"dado.dado": `data dado.manifest "m"
dado.Manifest { name: "m", version: "0.1.0", deps: map { "dep": "path:../dep" }, aliases: map { "pub.work": "dep::internal.work" }, bridges: map[str, map[str, str]] {}, linters: list[str] {}, linter_config: map[str, map[str, str]] {} }`,
					"src/m/use.dado": `pack m.use "bad" in () out int { pub.work() }`,
				},
			},
		}
		for _, tc := range cases {
			t.Run(tc.name, func(t *testing.T) {
				mainDir := filepath.Join(base, tc.name)
				writeFilesAt(t, mainDir, tc.files)
				if code, _, errOut := runCLI("--dir", mainDir, "check"); code == 0 || !strings.Contains(errOut, "[INTERNAL_UNIT_FORBIDDEN]") {
					t.Fatalf("期望 %s 报 [INTERNAL_UNIT_FORBIDDEN]，实际 code=%d err=%s", tc.name, code, errOut)
				}
			})
		}
	})

	t.Run("PublicSignatureLeak_Reports_INTERNAL_TYPE_LEAK", func(t *testing.T) {
		cases := []struct {
			name  string
			files map[string]string
		}{
			{
				name: "公开pack参数泄漏",
				files: map[string]string{
					"src/internal/s.dado": `type internal.S "私有" { v: int }`,
					"src/pub/f.dado":      `pack pub.f "泄漏" in (s: internal.S) out int { s.v }`,
				},
			},
			{
				name: "公开pack返回列表嵌套泄漏",
				files: map[string]string{
					"src/internal/s.dado": `type internal.S "私有" { v: int }`,
					"src/pub/f.dado":      `pack pub.f "泄漏" in () out list[internal.S] { list { internal.S { v: 1 } } }`,
				},
			},
			{
				name: "公开type字段泄漏",
				files: map[string]string{
					"src/internal/s.dado": `type internal.S "私有" { v: int }`,
					"src/pub/box.dado":    `type pub.Box "泄漏" { inner: internal.S }`,
				},
			},
			{
				name: "公开类型别名泄漏记录",
				files: map[string]string{
					"src/internal/s.dado": `type internal.S "私有" { v: int }`,
					"src/pub/a.dado":      `type pub.A "公开别名" internal.S`,
				},
			},
			{
				name: "公开类型别名泄漏基本类型内部别名",
				files: map[string]string{
					"src/internal/b.dado": `type internal.B "内部基本类型别名" int`,
					"src/pub/a.dado":      `type pub.A "公开别名" internal.B`,
				},
			},
			{
				name: "公开data类型泄漏",
				files: map[string]string{
					"src/internal/s.dado": `type internal.S "私有" { v: int }`,
					"src/pub/d.dado":      `data pub.d "泄漏" internal.S { v: 1 }`,
				},
			},
			{
				name: "公开type_defaults契约泄漏",
				files: map[string]string{
					"src/internal/c.dado": `type internal.C[T] "内部契约" { run: fn(T) -> int }`,
					"src/internal/impl.dado": `data internal.impl "实现"
internal.C[pub.X] { run: fn(x: pub.X) -> int { x.n } }`,
					"src/pub/x.dado": `type pub.X "泄漏" { n: int }
defaults {
  internal.C: internal.impl,
}`,
				},
			},
			{
				name: "公开type_defaults_auto子依赖泄漏",
				files: map[string]string{
					"src/internal/sub.dado": `type internal.Sub[T] "内部子契约" { f: fn(T) -> int }`,
					"src/internal/disp_of.dado": `pack internal.disp_of[T] "带内部 auto 子依赖"
  in (s: internal.Sub[T] = auto)
  out core.Display[pub.Wrap[T]]
{
  core.Display[pub.Wrap[T]] { to_str: fn(w: pub.Wrap[T]) -> str { int.to_str(s.f(w.v)) } }
}`,
					"src/pub/wrap.dado": `type pub.Wrap[T] "泄漏子依赖" { v: T }
defaults {
  core.Display: internal.disp_of,
}`,
				},
			},
		}
		for _, tc := range cases {
			t.Run(tc.name, func(t *testing.T) {
				dir := makeTempProject(t, tc.files)
				if code, _, errOut := runCLI("--dir", dir, "check"); code == 0 || !strings.Contains(errOut, "[INTERNAL_TYPE_LEAK]") {
					t.Fatalf("期望 %s 报 [INTERNAL_TYPE_LEAK]，实际 code=%d err=%s", tc.name, code, errOut)
				}
			})
		}
	})
}

func TestM12_C3_LayeredDadoCheckBridgeValidation(t *testing.T) {
	cases := []struct {
		name     string
		args     []string
		files    map[string]string
		wantCode string
	}{
		{
			name: "Layer1_禁泛型bridge",
			files: map[string]string{
				"dado.dado": `data dado.manifest "x"
dado.Manifest { name: "x", version: "0.1.0", deps: map[str, str] {}, aliases: map[str, str] {}, bridges: map { "go": map { "ext.id": "Id" } }, linters: list[str] {}, linter_config: map[str, map[str, str]] {} }`,
				"src/ext/id.dado": `bridge ext.id[T] "泛型" in (x: T) out T`,
				"host/go/ext.go":  "package exthost\n",
			},
			wantCode: "[BRIDGE_GENERIC_FORBIDDEN]",
		},
		{
			name: "Layer1_禁mut参数",
			files: map[string]string{
				"dado.dado": `data dado.manifest "x"
dado.Manifest { name: "x", version: "0.1.0", deps: map[str, str] {}, aliases: map[str, str] {}, bridges: map { "go": map { "ext.inc": "Inc" } }, linters: list[str] {}, linter_config: map[str, map[str, str]] {} }`,
				"src/ext/inc.dado": `bridge ext.inc "mut" in (mut x: int) out ()`,
				"host/go/ext.go":   "package exthost\n",
			},
			wantCode: "[BRIDGE_MUT_FORBIDDEN]",
		},
		{
			name: "Layer1_禁fn回调",
			files: map[string]string{
				"dado.dado": `data dado.manifest "x"
dado.Manifest { name: "x", version: "0.1.0", deps: map[str, str] {}, aliases: map[str, str] {}, bridges: map { "go": map { "ext.cb": "Cb" } }, linters: list[str] {}, linter_config: map[str, map[str, str]] {} }`,
				"src/ext/cb.dado": `bridge ext.cb "fn" in (f: fn(int) -> int) out int`,
				"host/go/ext.go":  "package exthost\n",
			},
			wantCode: "[BRIDGE_FN_FORBIDDEN]",
		},
		{
			name: "Layer1_禁内置fsFile句柄",
			files: map[string]string{
				"dado.dado": `data dado.manifest "x"
dado.Manifest { name: "x", version: "0.1.0", deps: map[str, str] {}, aliases: map[str, str] {}, bridges: map { "go": map { "ext.f": "F" } }, linters: list[str] {}, linter_config: map[str, map[str, str]] {} }`,
				"src/ext/f.dado": `bridge ext.f "fs.File" in (f: fs.File) out int`,
				"host/go/ext.go": "package exthost\n",
			},
			wantCode: "[BRIDGE_BUILTIN_HANDLE_FORBIDDEN]",
		},
		{
			name: "Layer2_非法Go导出标识符",
			files: map[string]string{
				"dado.dado": `data dado.manifest "x"
dado.Manifest { name: "x", version: "0.1.0", deps: map[str, str] {}, aliases: map[str, str] {}, bridges: map { "go": map { "ext.f": "notExported" } }, linters: list[str] {}, linter_config: map[str, map[str, str]] {} }`,
				"src/ext/f.dado": `bridge ext.f "bad" in () out int`,
				"host/go/ext.go": "package exthost\n",
			},
			wantCode: "[BRIDGE_INVALID_GO_SYMBOL]",
		},
		{
			name: "Layer2_缺host_go目录",
			files: map[string]string{
				"dado.dado": `data dado.manifest "x"
dado.Manifest { name: "x", version: "0.1.0", deps: map[str, str] {}, aliases: map[str, str] {}, bridges: map { "go": map { "ext.f": "MyFunc" } }, linters: list[str] {}, linter_config: map[str, map[str, str]] {} }`,
				"src/ext/f.dado": `bridge ext.f "no host/go" in () out int`,
			},
			wantCode: "[BRIDGE_HOST_DIR_MISSING]",
		},
		{
			name: "Layer2_host_go仅含test文件",
			files: map[string]string{
				"dado.dado": `data dado.manifest "x"
dado.Manifest { name: "x", version: "0.1.0", deps: map[str, str] {}, aliases: map[str, str] {}, bridges: map { "go": map { "ext.f": "MyFunc" } }, linters: list[str] {}, linter_config: map[str, map[str, str]] {} }`,
				"src/ext/f.dado":      `bridge ext.f "only test" in () out int`,
				"host/go/ext_test.go": "package exthost\n",
			},
			wantCode: "[BRIDGE_HOST_DIR_MISSING]",
		},
		{
			name: "Layer2_host_go禁package_main",
			files: map[string]string{
				"dado.dado": `data dado.manifest "x"
dado.Manifest { name: "x", version: "0.1.0", deps: map[str, str] {}, aliases: map[str, str] {}, bridges: map { "go": map { "ext.f": "MyFunc" } }, linters: list[str] {}, linter_config: map[str, map[str, str]] {} }`,
				"src/ext/f.dado": `bridge ext.f "main" in () out int`,
				"host/go/ext.go": "package main\n",
			},
			wantCode: "[BRIDGE_HOST_PKG_MAIN]",
		},
		{
			name: "Layer2_host_go多包名冲突",
			files: map[string]string{
				"dado.dado": `data dado.manifest "x"
dado.Manifest { name: "x", version: "0.1.0", deps: map[str, str] {}, aliases: map[str, str] {}, bridges: map { "go": map { "ext.f": "MyFunc" } }, linters: list[str] {}, linter_config: map[str, map[str, str]] {} }`,
				"src/ext/f.dado": `bridge ext.f "conflict" in () out int`,
				"host/go/a.go":   "package pkga\n",
				"host/go/b.go":   "package pkgb\n",
			},
			wantCode: "[BRIDGE_HOST_PKG_CONFLICT]",
		},
		{
			name: "Layer2_禁手写保留名dado_bridge_gen.go",
			files: map[string]string{
				"dado.dado": `data dado.manifest "x"
dado.Manifest { name: "x", version: "0.1.0", deps: map[str, str] {}, aliases: map[str, str] {}, bridges: map { "go": map { "ext.f": "MyFunc" } }, linters: list[str] {}, linter_config: map[str, map[str, str]] {} }`,
				"src/ext/f.dado":             `bridge ext.f "reserved" in () out int`,
				"host/go/dado_bridge_gen.go": "package exthost\n",
			},
			wantCode: "[BRIDGE_RESERVED_FILE]",
		},
	}

	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			dir := makeTempProject(t, tc.files)
			args := append([]string{"--dir", dir, "check"}, tc.args...)
			code, _, errOut := runCLI(args...)
			if code == 0 || !strings.Contains(errOut, tc.wantCode) {
				t.Fatalf("期望 %s 在 dado check 阶段报 %s，实际 code=%d err=%s", tc.name, tc.wantCode, code, errOut)
			}
		})
	}

	// 正例：内置模拟注册表（go.time.now_ms 等，且无 host/go/）仍豁免 Layer 2 通过 dado check；非 go target 跳过 Layer 2
	t.Run("MockRegistryExemption_And_NonGoTarget", func(t *testing.T) {
		mockDir := makeTempProject(t, map[string]string{
			"dado.dado": `data dado.manifest "mock"
dado.Manifest { name: "mock", version: "0.1.0", deps: map[str, str] {}, aliases: map[str, str] {}, bridges: map { "go": map { "ext.now": "go.time.now_ms" }, "ts": map { "ext.now": "Date.now" } }, linters: list[str] {}, linter_config: map[str, map[str, str]] {} }`,
			"src/ext/now.dado": `bridge ext.now "模拟时钟" in () out int`,
		})
		if code, _, errOut := runCLI("--dir", mockDir, "check"); code != 0 {
			t.Fatalf("内置模拟注册表应豁免 Layer 2，实际 code=%d err=%s", code, errOut)
		}
		if code, _, errOut := runCLI("--dir", mockDir, "check", "--target", "ts"); code != 0 {
			t.Fatalf("--target ts 应跳过 Go Layer 2 校验，实际 code=%d err=%s", code, errOut)
		}
	})
}

func TestM12_AuditSealingFixes(t *testing.T) {
	// P1-2: 类型名 & 枚举变体名与本包 Go 宿主函数名冲突时自动消歧（Reply -> Reply_2, StatusOk -> StatusOk_2）
	t.Run("P1_2_TypeAndVariantAvoidHostFuncName", func(t *testing.T) {
		dir := makeTempProject(t, map[string]string{
			"dado.dado": `data dado.manifest "host_name_clash"
dado.Manifest {
  name: "host_name_clash",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map {
    "go": map {
      "http.send_reply": "Reply",
      "http.get_status": "StatusOk",
    },
  },
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}`,
			"src/http/reply.dado": `type http.Reply "与宿主函数同名的记录" { msg: str }`,
			"src/http/status.dado": `type http.Status "变体名与宿主函数同名的枚举" enum {
  Ok,
  Err(str),
}`,
			"src/http/send_reply.dado": `bridge http.send_reply "同名桥接" in (msg: str) out http.Reply`,
			"src/http/get_status.dado": `bridge http.get_status "变体同名桥接" in () out http.Status`,
			"src/demo/main.dado": `app demo.main "入口" in () out () {
  let r = http.send_reply("hi")
  let s = http.get_status()
  let tag = match s {
    .Ok => "ok",
    .Err(let e) => e,
  }
  sys.print(f"{r.msg}:{tag}")
}`,
			"host/go/http_host.go": `package httphost

import "context"

func Reply(ctx context.Context, msg string) Reply_2 {
	return Reply_2{Msg: "echo:" + msg}
}

func StatusOk(ctx context.Context) Status {
	return StatusOk_2{}
}
`,
		})

		if code, _, errOut := runCLI("--dir", dir, "check"); code != 0 {
			t.Fatalf("dado check 失败: code=%d err=%s", code, errOut)
		}
		// P1-4: 验证 dado find --host go --data 含 host_go，而默认 dado find --data 不含 host_go
		code, findData, errOut := runCLI("--dir", dir, "find", "--host", "go", "--data", "http.send_reply")
		if code != 0 {
			t.Fatalf("dado find --host go --data 失败: code=%d err=%s", code, errOut)
		}
		if !strings.Contains(findData, "host_go: ") || !strings.Contains(findData, "Reply_2") {
			t.Fatalf("dado find --host go --data 应输出含 Reply_2 的 host_go 字段:\n%s", findData)
		}
		code, defaultData, errOut := runCLI("--dir", dir, "find", "--data", "http.send_reply")
		if code != 0 {
			t.Fatalf("dado find --data 失败: code=%d err=%s", code, errOut)
		}
		if strings.Contains(defaultData, "host_go:") {
			t.Fatalf("默认 dado find --data 不应输出 host_go 字段:\n%s", defaultData)
		}

		// 验证编译与原生运行（绝不报 Reply / StatusOk redeclared in this block）
		binName := "clash"
		if stdruntime.GOOS == "windows" {
			binName += ".exe"
		}
		binPath := filepath.Join(t.TempDir(), binName)
		if code, out, errOut := runCLI("--dir", dir, "build", "demo.main", "-o", binPath); code != 0 {
			t.Fatalf("dado build 失败: code=%d out=%s err=%s", code, out, errOut)
		}
		nCode, nOut, nErr := runNativeBin(t, binPath, dir)
		if nCode != 0 {
			t.Fatalf("原生执行失败: code=%d out=%s err=%s", nCode, nOut, nErr)
		}
		if strings.TrimSpace(nOut) != "echo:hi:ok" {
			t.Fatalf("期望输出 echo:hi:ok，实际: %q", nOut)
		}
	})

	// P1-3 E2E: 原生 host/go/ 返回 520 层 CoreFail.F_cause 链应被安全拦截为 [BRIDGE_CONTRACT_VIOLATION]
	t.Run("P1_3_DeepCoreFailChainAborted", func(t *testing.T) {
		dir := makeTempProject(t, map[string]string{
			"dado.dado": `data dado.manifest "deep_fail"
dado.Manifest {
  name: "deep_fail",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map { "go": map { "ext.deep_fail": "DeepFail" } },
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}`,
			"src/ext/deep_fail.dado": `bridge ext.deep_fail "返回超深错误链" in () out int!`,
			"src/demo/main.dado": `app demo.main "入口" in () out () {
  let res = task.scope(fn(g: task.Group) -> int! {
    let j = task.spawn(group: g, work: fn() -> int! { ext.deep_fail() })
    task.await(j)
  })
  match res {
    ok(_) => sys.print("unexpected_ok"),
    err(let e) => sys.print(e.msg),
  }
}`,
			"host/go/ext.go": `package exthost

import (
	"context"
	"dado_gen/dado_rt"
)

func DeepFail(ctx context.Context) dado_rt.Res[int64, dado_rt.CoreFail] {
	f := dado_rt.MakeFail("LEAF", "leaf", dado_rt.None[dado_rt.CoreFail]())
	for i := 0; i < 520; i++ {
		f = dado_rt.MakeFail("WRAP", "wrap", dado_rt.Some(f))
	}
	return dado_rt.Err[int64, dado_rt.CoreFail](f)
}
`,
		})

		binName := "deepfail"
		if stdruntime.GOOS == "windows" {
			binName += ".exe"
		}
		binPath := filepath.Join(t.TempDir(), binName)
		if code, out, errOut := runCLI("--dir", dir, "build", "demo.main", "-o", binPath); code != 0 {
			t.Fatalf("dado build 失败: code=%d out=%s err=%s", code, out, errOut)
		}
		nCode, nOut, nErr := runNativeBin(t, binPath, dir)
		if nCode != 0 {
			t.Fatalf("原生执行失败: code=%d out=%s err=%s", nCode, nOut, nErr)
		}
		if !strings.Contains(nOut, "[BRIDGE_CONTRACT_VIOLATION]") {
			t.Fatalf("520 层 CoreFail.F_cause 链应触发 [BRIDGE_CONTRACT_VIOLATION]，实际输出: %q", nOut)
		}
	})

	// P2-1: 包未声明 bridge 但存在含 .go 文件的 host/go/ 时，仍拦截保留文件 / package main / 多包名冲突（忽略空目录）
	t.Run("P2_1_HostGoDirCheckedEvenWithoutBridges", func(t *testing.T) {
		// 空 host/go/ 目录（或仅含 _test.go）允许通过
		emptyDir := makeTempProject(t, map[string]string{
			"src/demo/pass.dado":  `pack demo.pass "pass" in () out int { 1 }`,
			"host/go/foo_test.go": "package foo\n",
		})
		if code, _, errOut := runCLI("--dir", emptyDir, "check"); code != 0 {
			t.Fatalf("无 bridge 且 host/go/ 无非测试 .go 文件时应通过 check，实际 code=%d err=%s", code, errOut)
		}

		badCases := []struct {
			name     string
			files    map[string]string
			wantCode string
		}{
			{
				name: "保留文件",
				files: map[string]string{
					"src/demo/pass.dado":         `pack demo.pass "pass" in () out int { 1 }`,
					"host/go/dado_bridge_gen.go": "package myhost\n",
				},
				wantCode: "[BRIDGE_RESERVED_FILE]",
			},
			{
				name: "package_main",
				files: map[string]string{
					"src/demo/pass.dado": `pack demo.pass "pass" in () out int { 1 }`,
					"host/go/main.go":    "package main\n",
				},
				wantCode: "[BRIDGE_HOST_PKG_MAIN]",
			},
			{
				name: "多包名冲突",
				files: map[string]string{
					"src/demo/pass.dado": `pack demo.pass "pass" in () out int { 1 }`,
					"host/go/a.go":       "package a\n",
					"host/go/b.go":       "package b\n",
				},
				wantCode: "[BRIDGE_HOST_PKG_CONFLICT]",
			},
		}
		for _, bc := range badCases {
			t.Run(bc.name, func(t *testing.T) {
				d := makeTempProject(t, bc.files)
				if code, _, errOut := runCLI("--dir", d, "check"); code == 0 || !strings.Contains(errOut, bc.wantCode) {
					t.Fatalf("无 bridge 但 host/go/ 含 %s 应报 %s，实际 code=%d err=%s", bc.name, bc.wantCode, code, errOut)
				}
			})
		}
	})

	// P2-2 E2E: 泛型枚举接口标记方法绑定类型参数，跨泛型变体错配在 Go 编译期拦截
	t.Run("P2_2_GenericEnumVariantMismatchRejectedAtGoCompile", func(t *testing.T) {
		dir := makeTempProject(t, map[string]string{
			"dado.dado": `data dado.manifest "gen_enum_mismatch"
dado.Manifest {
  name: "gen_enum_mismatch",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map { "go": map { "api.get": "Get" } },
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}`,
			"src/api/either.dado": `type api.Either[L, R] "二选一" enum { Left(L), Right(R) }`,
			"src/api/get.dado":    `bridge api.get "取二选一" in () out api.Either[int, str]`,
			"src/demo/main.dado": `app demo.main "入口" in () out () {
  let _ = api.get()
}`,
			"host/go/api.go": `package apihost

import "context"

func Get(ctx context.Context) Either[int64, string] {
	// 故意错配第二泛型参数为 bool，必须被 Go 编译器在 isEither(*int64, *string) 处拦截
	return EitherLeft[int64, bool]{Value: 1}
}
`,
		})

		binName := "mismatch"
		if stdruntime.GOOS == "windows" {
			binName += ".exe"
		}
		binPath := filepath.Join(t.TempDir(), binName)
		if code, _, errOut := runCLI("--dir", dir, "build", "demo.main", "-o", binPath); code == 0 || !strings.Contains(errOut, "isEither") {
			t.Fatalf("跨泛型变体错配应在 Go 编译期被 isEither 拦截，实际 code=%d err=%s", code, errOut)
		}
	})

	// P2-3 CLI E2E: 同包存在非法桥接时，dado find --host go 仍输出其他合法桥接（且转义 ctx/关键字形参）
	t.Run("P2_3_FindHostGoDoesNotDropValidSiblingBridges", func(t *testing.T) {
		dir := makeTempProject(t, map[string]string{
			"dado.dado": `data dado.manifest "find_partial"
dado.Manifest {
  name: "find_partial",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map {
    "go": map {
      "a.good": "Good",
      "b.bad": "Bad",
    },
  },
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}`,
			"src/a/secret.dado": `sealed type a.Secret "私有" { k: str }`,
			"src/a/good.dado":   `bridge a.good "合法" in (ctx: int, range: str) out int`,
			"src/b/bad.dado":    `bridge b.bad "非法跨域" in (s: a.Secret) out int`,
			"host/go/h.go":      "package hpkg\n",
		})

		code, out, _ := runCLI("--dir", dir, "find", "--host", "go", "a.good")
		if code != 0 {
			t.Fatalf("dado find --host go 降级查询应返回 0，实际 code=%d", code)
		}
		want := "func Good(ctx context.Context, ctx_ int64, range_ string) int64"
		if !strings.Contains(out, want) {
			t.Fatalf("同包含非法桥接 b.bad 时，a.good 仍应正常输出 Go 签名:\nwant: %s\ngot:\n%s", want, out)
		}
	})
}
