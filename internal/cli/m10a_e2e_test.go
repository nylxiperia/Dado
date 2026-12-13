package cli_test

import (
	"bytes"
	"encoding/json"
	"os"
	"os/exec"
	"path/filepath"
	stdruntime "runtime"
	"strings"
	"testing"
)

func runNativeBin(t *testing.T, binPath, workDir string, args ...string) (int, string, string) {
	t.Helper()
	cmd := exec.Command(binPath, args...)
	cmd.Dir = workDir
	var stdout, stderr bytes.Buffer
	cmd.Stdout = &stdout
	cmd.Stderr = &stderr
	err := cmd.Run()
	code := 0
	if err != nil {
		if ee, ok := err.(*exec.ExitError); ok {
			code = ee.ExitCode()
		} else {
			t.Fatalf("执行原生二进制 %s 失败: %v", binPath, err)
		}
	}
	return code, stdout.String(), stderr.String()
}

func assertParity(t *testing.T, dir, appName string, cliArgs ...string) (string, string) {
	t.Helper()
	// 1. 解释器运行
	runArgs := append([]string{"--dir", dir, "run", appName}, cliArgs...)
	iCode, iOut, iErr := runCLI(runArgs...)

	// 2. dado build 编译为原生可执行文件
	binName := strings.ReplaceAll(appName, ".", "_")
	if stdruntime.GOOS == "windows" {
		binName += ".exe"
	}
	binPath := filepath.Join(dir, ".dado", "bin", binName)
	bCode, bOut, bErr := runCLI("--dir", dir, "build", appName, "-o", binPath)
	if bCode != 0 {
		t.Fatalf("dado build %s 失败: code=%d\nout:\n%s\nerr:\n%s", appName, bCode, bOut, bErr)
	}

	// 3. 原生二进制运行并比对退出码与标准输出
	nCode, nOut, nErr := runNativeBin(t, binPath, dir, cliArgs...)
	if iCode != nCode {
		t.Fatalf("app %s 退出码不一致: 解释器=%d (out=%q err=%q) vs 原生=%d (out=%q err=%q)",
			appName, iCode, iOut, iErr, nCode, nOut, nErr)
	}
	iNorm := strings.ReplaceAll(iOut, "\r\n", "\n")
	nNorm := strings.ReplaceAll(nOut, "\r\n", "\n")
	if iNorm != nNorm {
		t.Fatalf("app %s stdout 不一致:\n--- 解释器 ---\n%s\n--- 原生 ---\n%s\n(iErr=%s | nErr=%s)",
			appName, iNorm, nNorm, iErr, nErr)
	}
	return nOut, nErr
}

func TestM10aBuildAndNativeParity(t *testing.T) {
	// 1. 纯 Dado Go 转译器自身自检（dado check 含 lint.max_lines + fmt --check）
	t.Run("CompilerGo_SelfCheck_And_Fmt", func(t *testing.T) {
		compDir := filepath.Join("..", "compiler_go")
		if code, out, errOut := runCLI("--dir", compDir, "check"); code != 0 {
			t.Fatalf("内嵌纯 Dado 转译器 dado check 失败: code=%d out=%s err=%s", code, out, errOut)
		}
		if code, out, errOut := runCLI("--dir", compDir, "fmt", "--check"); code != 0 {
			t.Fatalf("内嵌纯 Dado 转译器 dado fmt --check 失败: code=%d out=%s err=%s", code, out, errOut)
		}
	})

	// 2. 核心语义 100% 解释器 vs 原生二进制对照：算术/COW/mut+?/递归enum作map键/深度==/sealed脱敏/json&ddon/泛型/Rank-3/AdaptedFn/中文与Go关键字
	t.Run("CoreSemantics_InterpreterVsNative_Parity", func(t *testing.T) {
		dir := t.TempDir()
		writeFilesAt(t, dir, map[string]string{
			"dado.dado": `data dado.manifest "M10a 全特性语义对照项目"
dado.Manifest {
  name: "m10a-parity",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
			// 递归 enum（作 map 键 + 深度 == + JSON/DDON 编解码）
			"src/tree/node.dado": `type tree.Node "递归树"
enum {
  Leaf(int),
  Branch { left: tree.Node, right: tree.Node },
}
`,
			// sealed type（验证 core.debug_str 脱敏与自定义同领域 Codec）
			"src/sec/token.dado": `sealed type sec.Token "加密令牌"
{
  raw: str,
}
defaults {
  core.Codec: sec.token_codec,
}
`,
			"src/sec/new_token.dado": `pack sec.new_token "构造令牌"
  in (raw: str)
  out sec.Token
{
  sec.Token { raw: raw }
}
`,
			"src/sec/token_codec.dado": `data sec.token_codec "自定义令牌 Codec"
core.Codec[sec.Token] {
  to_node: fn(t: sec.Token) -> core.Node { core.Node.Str("tok:" + t.raw) },
  from_node: fn(n: core.Node) -> sec.Token! {
    match n {
      .Str(let s) => ok(sec.Token { raw: str.replace(text: s, old: "tok:", new: "") }),
      _ => err(core.fail(code: "BAD_TOK", msg: "期望字符串")),
    }
  },
}
`,
			// 嵌套 COW 测试类型 + 中文与 Go 关键字字段名
			"src/cow/inner.dado": `type cow.Inner "内层记录"
{
  items: list[int],
  func: int,
  数量: int,
}
`,
			"src/cow/box.dado": `type cow.Box "外层记录"
{
  inner: cow.Inner,
  select: str,
}
`,
			"src/cow/err_type.dado": `type cow.Err "领域错误"
enum {
  Bad(sec.Token),
}
`,
			"src/cow/mut_then_fail.dado": `pack cow.mut_then_fail "mut 修改后 ? 提前失败保留改动"
  in (mut b: cow.Box, tok: sec.Token)
  out int!
{
  list.push(mut items: b.inner.items, val: 77)
  b.inner.数量 = 88
  let r: int ! cow.Err = err(cow.Err.Bad(tok))
  let x = r?
  ok(x)
}
`,
			// 第 3 阶多态 fn[T] 与泛型包
			"src/poly/id.dado": `pack poly.id[T] "多态恒等"
  in (x: T)
  out T
{
  x
}
`,
			"src/poly/apply_both.dado": `pack poly.apply_both "第 3 阶多态回调调用"
  in (f: fn[T](T) -> T)
  out rec { n: int, s: str }
{
  let funcs: list[fn[T](T) -> T] = list { f }
  let g = list.at(items: funcs, at: 0)
  let fi: fn(int) -> int = g[int]
  rec { n: fi(41) + 1, s: g("ok") }
}
`,
			// AdaptedFn：验证默认参数每次重算（动态表达式） + auto 捕获
			"src/poly/format_with_default.dado": `pack poly.format_with_default "带默认参数与 auto 转接头"
  in (x: int, tag: str = "def", disp: core.Display[int] = auto)
  out str
{
  let s = disp.to_str(x)
  f"{tag}:{s}"
}
`,
			"src/poly/tick.dado": `pack poly.tick "动态默认参数时间戳"
  in (x: int, ts: int = sys.clock_now())
  out int
{
  x + ts
}
`,
			// 主测试 app
			"src/main/parity.dado": `app main.parity "全语义对照入口"
  in ()
  out str
{
  // 1. 算术边界（MinInt64 % -1 == 0、浮点比较）
  let min_i = -9223372036854775808
  let mod_ok = min_i % -1 == 0

  // 2. COW 嵌套 mut 防串台 + Go 关键字/中文字段名
  let mut a = cow.Box {
    inner: cow.Inner { items: list { 1, 2 }, func: 10, 数量: 3 },
    select: "chan",
  }
  let mut b = a
  list.push(mut items: b.inner.items, val: 99)
  b.inner.func = 20
  b.inner.数量 = 30
  let cow_ok = list.len(a.inner.items) == 2 && list.len(b.inner.items) == 3 && a.inner.func == 10 && a.inner.数量 == 3 && b.inner.数量 == 30

  // 3. mut + ? 保留改动 + sealed 脱敏
  let tok = sec.new_token("super-secret-123")
  let fail_res = cow.mut_then_fail(mut b: b, tok: tok)
  let err_info = match fail_res {
    err(let f) => f"{f.code}|{f.msg}",
    ok(_) => "unexpected",
  }
  let mut_kept = list.len(b.inner.items) == 4 && b.inner.数量 == 88

  // 4. 递归 enum 作 map 键 + 深度 == + 插入顺序
  let t1 = tree.Node.Branch { left: tree.Node.Leaf(1), right: tree.Node.Leaf(2) }
  let t2 = tree.Node.Branch { left: tree.Node.Leaf(1), right: tree.Node.Leaf(2) }
  let t3 = tree.Node.Leaf(9)
  let mut tm: map[tree.Node, str] = map {}
  map.set(mut items: tm, key: t3, val: "nine")
  map.set(mut items: tm, key: t1, val: "branch")
  let map_hit = map.get(items: tm, key: t2) ?? "miss"
  let map_eq = t1 == t2 && t1 != t3
  let mut key_order = ""
  for k in tm {
    match k {
      .Leaf(let n) => { key_order = key_order + f"L{n}," },
      .Branch {} => { key_order = key_order + "B," },
    }
  }

  // 5. JSON & DDON 往返（含递归 enum、T?、T!、sealed 自定义 Codec）
  let j_tree = json.encode(t1)
  let t_back = match json.decode[tree.Node](j_tree) {
    ok(let v) => v == t1,
    err(_) => false,
  }
  let d_tok = ddon.encode(tok)
  let tok_back = match ddon.decode[sec.Token](d_tok) {
    ok(let v) => v == tok,
    err(_) => false,
  }
  let r_val: int! = ok(123)
  let r_round = match json.decode[int!](json.encode(r_val)) {
    ok(let v) => v == r_val,
    err(_) => false,
  }

  // 6. 第 3 阶 fn[T] + AdaptedFn（验证动态默认参数每次调用重算）+ 泛型条件组合 list.sort
  let r3 = poly.apply_both(poly.id)
  let adapted: fn(int) -> str = poly.format_with_default
  let ad_s = adapted(7)
  let ticker: fn(int) -> int = poly.tick
  let t_a = ticker(0)
  let _ = match task.sleep_ms(15) {
    ok(_) => (),
    err(_) => (),
  }
  let t_b = ticker(0)
  let ad_recalc = t_b > t_a
  let sorted = list.sort(list { list { 2, 1 }, list { 1, 9 }, list { 2, 0 } })
  let sort_ok = list.at(items: list.at(items: sorted, at: 0), at: 0) == 1 && list.at(items: list.at(items: sorted, at: 1), at: 1) == 0

  // 7. core.debug_str 对 sealed、fn 脱敏
  let dbg_tok = core.debug_str(tok)
  let dbg_fn = core.debug_str(adapted)

  // 8. 嵌套 match 内 break/continue 精确命中外层循环
  let mut sum = 0
  let mut i = 0
  while i < 10 {
    i = i + 1
    match i {
      3 => continue,
      6 => break,
      _ => { sum = sum + i },
    }
  }

  f"mod={mod_ok};cow={cow_ok};mut_kept={mut_kept};err={err_info};map={map_hit}/{map_eq}/{key_order};codec={t_back}/{tok_back}/{r_round};r3={r3.n}/{r3.s};ad={ad_s}/{ad_recalc};sort={sort_ok};dbg={dbg_tok}/{dbg_fn};loop={sum}"
}
`,
		})

		out, _ := assertParity(t, dir, "main.parity")
		for _, want := range []string{
			"mod=true",
			"cow=true",
			"mut_kept=true",
			"err=cow.Err.Bad|cow.Err.Bad(sec.Token (sealed))",
			"map=branch/true/L9,B,",
			"codec=true/true/true",
			"r3=42/ok",
			"ad=def:7/true",
			"sort=true",
			"dbg=sec.Token (sealed)/<fn>",
			"loop=12",
		} {
			if !strings.Contains(out, want) {
				t.Fatalf("输出缺少期望片段 %q:\n%s", want, out)
			}
		}
		if strings.Contains(out, "super-secret-123") {
			t.Fatalf("sealed 内部值发生泄漏:\n%s", out)
		}
	})

	// 3. 溢出/除零硬中止对照（整数溢出、浮点除零）
	t.Run("AbortParity_OverflowAndDivZero", func(t *testing.T) {
		dir := t.TempDir()
		writeFilesAt(t, dir, map[string]string{
			"dado.dado": `data dado.manifest "硬中止测试"
dado.Manifest {
  name: "m10a-abort",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
			"src/main/ovf.dado": `app main.ovf "整数溢出"
  in (x: int)
  out int
{
  x + 1
}
`,
			"src/main/fdiv.dado": `app main.fdiv "浮点除零"
  in (x: float)
  out float
{
  1.0 / x
}
`,
		})

		_, nErr1 := assertParity(t, dir, "main.ovf", "--x", "9223372036854775807")
		if !strings.Contains(nErr1, "[INT_OVERFLOW]") {
			t.Fatalf("原生二进制未报 [INT_OVERFLOW]: %s", nErr1)
		}
		_, nErr2 := assertParity(t, dir, "main.fdiv", "--x", "0")
		if !strings.Contains(nErr2, "[DIV_BY_ZERO]") {
			t.Fatalf("原生二进制未报 [DIV_BY_ZERO]: %s", nErr2)
		}
	})

	// 4. 并发 task.scope + sync.Box 硬中止 O(1) 回滚 + sync.Chan + fs.with_open 围栏逃逸 FS_CLOSED + sys.args() 透传
	t.Run("Concurrency_FSWithOpen_SysArgs_Parity", func(t *testing.T) {
		dir := t.TempDir()
		writeFilesAt(t, dir, map[string]string{
			"dado.dado": `data dado.manifest "并发与 IO 对照"
dado.Manifest {
  name: "m10a-io-conc",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
			"src/main/conc_io.dado": `app main.conc_io "并发回滚与文件围栏"
  in (tag: str)
  out str!
{
  // 1. sync.Box 硬中止 O(1) 回滚 + task.scope 隔离
  let box = sync.box_new(list { 1, 2 })
  let scoped = task.scope(body: fn(g: task.Group) -> int! {
    let j = task.spawn(group: g, work: fn() -> int! {
      sync.box_update(box: box, f: fn(mut xs: list[int]) -> int {
        list.push(mut items: xs, val: 999)
        list.at(items: xs, at: 100)
      })
      ok(1)
    })
    task.await(j)
  })
  let abort_code = match scoped {
    err(let f) => f.code,
    ok(_) => "NO_ABORT",
  }
  let rolled_back = sync.box_get(box) == list { 1, 2 }

  // 2. sync.Chan 生产消费与关闭
  let ch: sync.Chan[int] = sync.chan_new(2)
  sync.chan_send(ch: ch, val: 10)?
  sync.chan_send(ch: ch, val: 20)?
  sync.chan_close(ch)
  let c1 = sync.chan_recv(ch)? ?? -1
  let c2 = sync.chan_recv(ch)? ?? -1
  let c3 = sync.chan_recv(ch)? ?? -1

  // 3. fs.with_open 写入/刷盘/读取 + 句柄逃逸报 FS_CLOSED
  let fname = f"tmp_{tag}.txt"
  let escaped = fs.with_open(path: fname, mode: fs.OpenMode.Write, f: fn(file: fs.File) -> fs.File! {
    let _ = fs.write(file: file, raw: bytes.from_str("hello-native"))?
    fs.flush(file)?
    ok(file)
  })?
  let esc_code = match fs.read(file: escaped, max_bytes: 16) {
    err(let f) => f.code,
    ok(_) => "STILL_OPEN",
  }
  let content = fs.read_text(fname)?
  fs.remove(fname)?

  // 4. sys.args() 透传（经 -- 分隔）
  let extra = str.join(items: sys.args(), sep: "|")
  ok(f"abort={abort_code};rb={rolled_back};ch={c1},{c2},{c3};fs={content}/{esc_code};args={extra}")
}
`,
		})

		out, _ := assertParity(t, dir, "main.conc_io", "--tag", "p1", "--", "alpha", "--beta")
		want := `ok("abort=TASK_ABORTED;rb=true;ch=10,20,-1;fs=hello-native/FS_CLOSED;args=alpha|--beta")`
		if !strings.Contains(out, want) {
			t.Fatalf("并发与 IO 对照输出不符合预期:\n得到: %s\n期望包含: %s", out, want)
		}
	})

	// 5. 多项目同名 UnitID 隔离 + 跨库 ? <dep>:: 前缀 + AdaptedFn 每次重算默认参数 + --emit-ir / --keep-gen / --data / --json
	t.Run("MultiDep_UnitID_Isolation_And_BuildFlags", func(t *testing.T) {
		base := t.TempDir()
		libA := filepath.Join(base, "lib_a")
		libB := filepath.Join(base, "lib_b")
		mainDir := filepath.Join(base, "app")

		writeFilesAt(t, libA, map[string]string{
			"dado.dado": `data dado.manifest "A"
dado.Manifest {
  name: "lib-a",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
			"src/util/id.dado": `type util.Id "A 的 ID"
{
  v: int,
}
`,
			"src/util/fail_a.dado": `pack util.fail_a "A 失败"
  in ()
  out int ! util.Id
{
  err(util.Id { v: 1 })
}
`,
		})

		writeFilesAt(t, libB, map[string]string{
			"dado.dado": `data dado.manifest "B"
dado.Manifest {
  name: "lib-b",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
			"src/util/id.dado": `type util.Id "B 的 ID"
{
  v: str,
}
`,
			"src/util/make_b.dado": `pack util.make_b "B 构造"
  in (s: str)
  out util.Id
{
  util.Id { v: s }
}
`,
		})

		writeFilesAt(t, mainDir, map[string]string{
			"dado.dado": `data dado.manifest "主项目"
dado.Manifest {
  name: "main-app",
  version: "0.1.0",
  deps: map {
    "lib_a": "path:../lib_a",
    "lib_b": "path:../lib_b",
  },
  aliases: map {
    "a.Id": "lib_a::util.Id",
    "b.Id": "lib_b::util.Id",
  },
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
			"src/main/wrap_a.dado": `pack main.wrap_a "包装 A 错误"
  in ()
  out int!
{
  let x = util.fail_a()?
  ok(x)
}
`,
			"src/main/cli.dado": `app main.cli "跨库同名类型测试"
  in ()
  out str
{
  let id_a = a.Id { v: 42 }
  let id_b = util.make_b("hi")
  let code = match main.wrap_a() {
    err(let f) => f.code,
    ok(_) => "ok",
  }
  f"a={id_a.v};b={id_b.v};err={code}"
}
`,
		})

		out, _ := assertParity(t, mainDir, "main.cli")
		if strings.TrimSpace(out) != "a=42;b=hi;err=lib_a::util.Id" {
			t.Fatalf("跨库同名 UnitID 输出不符合预期: %q", out)
		}

		// 验证省略 app 名自动选取唯一 app + --emit-ir (json & ddon) + --keep-gen + --data + --json
		irJSON := filepath.Join(base, "out.ir.json")
		irDDON := filepath.Join(base, "out.ir.ddon")
		keepDir := filepath.Join(base, "kept_gen")
		binOut := filepath.Join(base, "auto_app.exe")

		code, bOut, bErr := runCLI("--dir", mainDir, "build", "-o", binOut, "--emit-ir", irJSON, "--keep-gen", keepDir, "--data")
		if code != 0 || !strings.Contains(bOut, "ok: true") || !strings.Contains(bOut, `app: "main.cli"`) {
			t.Fatalf("build --data 失败: code=%d out=%s err=%s", code, bOut, bErr)
		}
		if _, err := os.Stat(filepath.Join(keepDir, "main.go")); err != nil {
			t.Fatalf("--keep-gen 未保留 main.go: %v", err)
		}
		rawIR, err := os.ReadFile(irJSON)
		if err != nil {
			t.Fatalf("未生成 --emit-ir JSON: %v", err)
		}
		var parsed map[string]any
		if err := json.Unmarshal(rawIR, &parsed); err != nil || parsed["AppName"] != "main.cli" {
			t.Fatalf("--emit-ir JSON 无效: err=%v raw=%s", err, string(rawIR[:min(200, len(rawIR))]))
		}

		code, bOut, bErr = runCLI("--dir", mainDir, "build", "-o", binOut, "--emit-ir", irDDON, "--json")
		if code != 0 || !strings.Contains(bOut, `"ok": true`) {
			t.Fatalf("build --json 失败: code=%d out=%s err=%s", code, bOut, bErr)
		}
		if info, err := os.Stat(irDDON); err != nil || info.Size() == 0 {
			t.Fatalf("未生成 --emit-ir DDON: err=%v", err)
		}
	})

	t.Run("M10a_Audit_Regressions", func(t *testing.T) {
		// 1. P0-1: 仅使用 core.Node 不使用 Codec
		nodeOnlyDir := t.TempDir()
		writeFilesAt(t, nodeOnlyDir, map[string]string{
			"dado.dado": `data dado.manifest "only core.Node"
dado.Manifest {
  name: "node-only",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
			"src/main/cli.dado": `app main.cli "仅使用 core.Node"
  in ()
  out str
{
  let nd = core.Node.Str("hello-node")
  match nd {
    .Str(let s) => s,
    _ => "other",
  }
}
`,
		})
		out, _ := assertParity(t, nodeOnlyDir, "main.cli")
		if strings.TrimSpace(out) != "hello-node" {
			t.Fatalf("P0-1 core.Node 输出不符: %q", out)
		}

		// 2. P0-2 + P0-3 + P0-4 + P1-1 + P1-2 + P1-5 + P2 综合回归
		regDir := t.TempDir()
		writeFilesAt(t, regDir, map[string]string{
			"dado.dado": `data dado.manifest "m10a regressions"
dado.Manifest {
  name: "m10a-reg",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
			"src/reg/with_def.dado": `pack reg.with_def[T] "泛型默认参数含 T"
  in (x: T, xs: list[T] = list {})
  out list[T]
{
  let mut res = xs
  list.push(mut items: res, val: x)
  res
}
`,
			"src/reg/pair.dado": `type reg.Pair "测试记录构造求值顺序"
{
  first: int,
  second: int,
}
`,
			"src/reg/log_step.dado": `pack reg.log_step "记录求值顺序并返回序号"
  in (box: sync.Box[list[str]], tag: str, v: int)
  out int
{
  sync.box_update(
    box: box,
    f: fn(mut xs: list[str]) -> int {
      list.push(mut items: xs, val: tag)
      v
    },
  )
}
`,
			"src/reg/take_two.dado": `pack reg.take_two "按形参顺序返回差值"
  in (first: int, second: int)
  out int
{
  first * 10 + second
}
`,
			"src/reg/never_test.dado": `pack reg.never_test "测试 Never 发散表达式"
  in (c: bool)
  out int
{
  let _ = c && (ret 99)
  let x: int = if !c { ret 42 } else { 1 }
  let mut k = 0
  while k < 3 {
    if k == 1 {
      let _ = list[int] { break }
    }
    k = k + 1
  }
  let _ = if k > 10 {
    let dead: int = ret 77
    dead + 1
  } else {
    0
  }
  let _ = if k > 10 { some(ret 88) } else { some(k) }
  x + k
}
`,
			"src/reg/secret_a.dado": `sealed type reg.SecretA "自定义 Codec A"
{
  v: int,
}
defaults {
  core.Codec: reg.codec_a,
}
`,
			"src/reg/codec_a.dado": `pack reg.codec_a "SecretA 的自定义 Codec（带 prelude 参数）"
  in (prefix: str = if true { "A:" } else { "B:" })
  out core.Codec[reg.SecretA]
{
  core.Codec[reg.SecretA] {
    to_node: fn(x: reg.SecretA) -> core.Node { core.Node.Str(f"{prefix}{x.v}") },
    from_node: fn(nd: core.Node) -> reg.SecretA! {
      match nd {
        .Str(let s) => {
          let raw = str.slice_chars(text: s, start: 2, end: str.len_chars(s))
          let n = str.to_int(raw)?
          ok(reg.SecretA { v: n })
        },
        _ => err(core.fail(code: "BAD", msg: "bad")),
      }
    },
  }
}
`,
			"src/reg/secret_b.dado": `sealed type reg.SecretB "自定义 Codec B"
{
  s: str,
}
defaults {
  core.Codec: reg.codec_b,
}
`,
			"src/reg/codec_b.dado": `data reg.codec_b "SecretB 自定义 Codec"
core.Codec[reg.SecretB] {
  to_node: fn(x: reg.SecretB) -> core.Node { core.Node.Str(x.s) },
  from_node: fn(nd: core.Node) -> reg.SecretB! {
    match nd {
      .Str(let s) => ok(reg.SecretB { s: s }),
      _ => err(core.fail(code: "BAD", msg: "bad")),
    }
  },
}
`,
			"src/reg/wrap_a.dado": `type reg.WrapA "仅包含 SecretA"
{
  a: reg.SecretA,
}
`,
			"src/reg/outer.dado": `type reg.Outer "包含 WrapA 与 SecretB（检验 P1-1 过滤无关子 Codec）"
{
  wa: reg.WrapA,
  b: reg.SecretB,
}
`,
			"src/reg/make_outer.dado": `pack reg.make_outer "同领域构造 Outer"
  in (v: int, s: str)
  out reg.Outer
{
  reg.Outer {
    wa: reg.WrapA { a: reg.SecretA { v: v } },
    b: reg.SecretB { s: s },
  }
}
`,
			"src/reg/show_outer.dado": `pack reg.show_outer "同领域读取 Outer"
  in (o: reg.Outer)
  out str
{
  f"{o.wa.a.v}/{o.b.s}"
}
`,
			"src/reg/def_seed.dado": `data reg.def_seed "仅被 app 默认参数引用的 data"
100
`,
			"src/reg/def_calc.dado": `pack reg.def_calc "仅被 app 默认参数引用的 pack"
  in ()
  out int
{
  reg.def_seed + 23
}
`,
			"src/reg/gen_mode.dado": `type reg.GenMode[T] "泛型枚举作 app CLI 参数"
enum {
  Fast,
  Slow(T),
}
`,
			"src/main/cli.dado": `app main.cli "M10a 审计回归综合入口"
  in (
    mut n: int = reg.def_calc(),
    mode: reg.GenMode[int] = reg.GenMode.Fast,
  )
  out str!
{
  // P0-2: 泛型默认参数含 T（直接调用 + AdaptedFn）
  let l1 = reg.with_def(x: 7)
  let adapt_f: fn(int) -> list[int] = reg.with_def[int]
  let l2 = adapt_f(9)

  // P0-3: 从左到右求值顺序（Binary / List / Record / Call）
  let box = sync.box_new(list[str] {})
  let bin_v = reg.log_step(box: box, tag: "B1", v: 1) + {
    let t = reg.log_step(box: box, tag: "B2", v: 2)
    t
  }
  let _ = list {
    reg.log_step(box: box, tag: "L1", v: 1),
    { reg.log_step(box: box, tag: "L2", v: 2) },
  }
  let _ = reg.Pair {
    second: reg.log_step(box: box, tag: "R1", v: 1),
    first: { reg.log_step(box: box, tag: "R2", v: 2) },
  }
  let call_v = reg.take_two(
    second: reg.log_step(box: box, tag: "C1", v: 1),
    first: reg.log_step(box: box, tag: "C2", v: 2),
  )
  let trace = sync.box_update(
    box: box,
    f: fn(mut xs: list[str]) -> str { str.join(items: xs, sep: ",") },
  )

  // P0-4: Never 发散表达式
  let nev1 = reg.never_test(true)
  let nev2 = reg.never_test(false)

  // P1-1 + P1-5: 嵌套自定义子 Codec（不降级无关子键）+ CustomPack prelude
  let o = reg.make_outer(v: 5, s: "ok")
  let j = json.encode(o)
  let o2 = json.decode[reg.Outer](j)?
  let o2_s = reg.show_outer(o2)

  // P2: C__core_fail 缺少字段报错 CODEC_MISSING_FIELD
  let cf_code = match json.decode[core.Fail]("{}") {
    err(let f) => f.code,
    ok(_) => "unexpected",
  }

  // P2: 超大 timeout_ms 不溢出 time.Duration
  let sc = task.scope(
    body: fn(g: task.Group) -> int! {
      let _ = g
      ok(1)
    },
    timeout_ms: 9223372036854775807,
  )?

  // P2: mut app 参数 + 泛型枚举 CLI 参数
  n = n + 1
  let mode_s = match mode {
    .Fast => "Fast",
    .Slow(_) => "Slow",
  }
  ok(f"def={list.at(items: l1, at: 0)}/{list.at(items: l2, at: 0)};bin={bin_v};call={call_v};trace={trace};nev={nev1}/{nev2};codec={o2_s};cf={cf_code};sc={sc};n={n};m={mode_s}")
}
`,
		})
		out, _ = assertParity(t, regDir, "main.cli", "--mode", "Fast")
		want := "ok(\"def=7/9;bin=3;call=21;trace=B1,B2,L1,L2,R1,R2,C1,C2;nev=99/42;codec=5/ok;cf=CODEC_MISSING_FIELD;sc=1;n=124;m=Fast\")"
		if strings.TrimSpace(out) != want {
			t.Fatalf("M10a 回归综合输出不符:\nwant: %s\ngot:  %s", want, strings.TrimSpace(out))
		}

		// 3. P1-3: --keep-gen 安全校验（禁止 . / .. / 项目目录 / 无标记非空目录）
		unmarked := filepath.Join(t.TempDir(), "user_files")
		if err := os.MkdirAll(unmarked, 0755); err != nil {
			t.Fatal(err)
		}
		sentinel := filepath.Join(unmarked, "important.txt")
		if err := os.WriteFile(sentinel, []byte("keep me"), 0644); err != nil {
			t.Fatal(err)
		}
		binTmp := filepath.Join(t.TempDir(), "out.exe")
		for _, badKeep := range []string{".", "..", regDir, unmarked} {
			code, _, bErr := runCLI("--dir", regDir, "build", "main.cli", "-o", binTmp, "--keep-gen", badKeep)
			if code == 0 {
				t.Fatalf("期望 --keep-gen %q 被安全拦截，但构建成功了", badKeep)
			}
			if !strings.Contains(bErr, "准备构建目录失败") {
				t.Fatalf("期望 --keep-gen %q 报准备构建目录失败，实际: %s", badKeep, bErr)
			}
		}
		if raw, err := os.ReadFile(sentinel); err != nil || string(raw) != "keep me" {
			t.Fatalf("无标记目录中的用户文件不应被删除: err=%v raw=%q", err, string(raw))
		}

		// 4. P1-4: 泛型包体内用开放类型参数调用第 3 阶 fn[T] 必须显式报错（不静默回退 Call_0）
		r3Dir := t.TempDir()
		writeFilesAt(t, r3Dir, map[string]string{
			"dado.dado": `data dado.manifest "open rank3"
dado.Manifest {
  name: "open-r3",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
			"src/r3/id.dado": `pack r3.id[T] "恒等"
  in (x: T)
  out T
{
  x
}
`,
			"src/r3/apply.dado": `pack r3.apply[U] "开放类型参数调用 Rank-3"
  in (f: fn[T](T) -> T, x: U)
  out U
{
  f(x)
}
`,
			"src/main/cli.dado": `app main.cli "入口"
  in ()
  out int
{
  r3.apply(f: r3.id, x: 42)
}
`,
		})
		code, _, bErr := runCLI("--dir", r3Dir, "build", "main.cli", "-o", binTmp)
		if code == 0 || !strings.Contains(bErr, "开放类型参数") {
			t.Fatalf("P1-4 期望显式拒绝开放类型参数调用第 3 阶 fn[T]，实际 code=%d err=%s", code, bErr)
		}
	})
}
