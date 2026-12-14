package cli_test

import (
	"bytes"
	"encoding/json"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
)

func runNativeBinWithEnv(t *testing.T, binPath, workDir string, extraEnv []string, args ...string) (int, string, string) {
	t.Helper()
	cmd := exec.Command(binPath, args...)
	cmd.Dir = workDir
	base := make([]string, 0, len(os.Environ())+len(extraEnv))
	for _, kv := range os.Environ() {
		if strings.HasPrefix(kv, "DADO_PERF=") {
			continue
		}
		base = append(base, kv)
	}
	cmd.Env = append(base, extraEnv...)
	var stdout, stderr bytes.Buffer
	cmd.Stdout = &stdout
	cmd.Stderr = &stderr
	err := cmd.Run()
	code := 0
	if err != nil {
		if ee, ok := err.(*exec.ExitError); ok {
			code = ee.ExitCode()
		} else {
			t.Fatalf("执行原生二进制失败: %v", err)
		}
	}
	return code, stdout.String(), stderr.String()
}

type perfJSONReport struct {
	WallNs      int64 `json:"wall_ns"`
	TotalSelfNs int64 `json:"total_self_ns"`
	TotalUnits  int   `json:"total_units"`
	Units       []struct {
		Unit      string `json:"unit"`
		Calls     int64  `json:"calls"`
		TotalNs   int64  `json:"total_ns"`
		SelfNs    int64  `json:"self_ns"`
		CowClones int64  `json:"cow_clones"`
		CowElems  int64  `json:"cow_elems"`
		BridgeNs  int64  `json:"bridge_ns"`
		BoxWaitNs int64  `json:"box_wait_ns"`
	} `json:"units"`
}

func TestM14_Perf_DualBackend_ZeroProbe_And_Formats(t *testing.T) {
	dir := makeTempProject(t, map[string]string{
		"dado.dado": `data dado.manifest "m14-perf"
dado.Manifest {
  name: "m14-perf",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
		"src/work/hot.dado": `pack work.hot "热点业务包：触发 COW、fs bridge 与 sync.Box 锁竞争"
  in (rounds: int, tmp_file: str)
  out int!
{
  let base = list { 10, 20, 30, 40, 50 }
  let mut acc = 0
  let mut i = 0
  while i < rounds {
    let mut cp = base
    list.push(mut items: cp, val: i)
    acc = acc + list.len(cp)
    i = i + 1
  }
  fs.write_text(path: tmp_file, text: int.to_str(acc))?
  let txt = fs.read_text(path: tmp_file)?
  let parsed = str.to_int(txt)?

  let box = sync.box_new(0)
  let _ = task.scope(
    body: fn(g: task.Group) -> ()! {
      let mut w = 0
      while w < 4 {
        let _ = task.spawn(
          group: g,
          work: fn() -> ()! {
            let mut k = 0
            while k < 15 {
              sync.box_update(
                box: box,
                f: fn(mut v: int) -> () {
                  match task.sleep_ms(1) { ok(_) => (), err(_) => () }
                  v = v + 1
                },
              )
              k = k + 1
            }
            ok(())
          },
          fail_fast: true,
        )
        w = w + 1
      }
      ok(())
    },
  )?
  ok(parsed + sync.box_get(box))
}
`,
		"src/work/cli.dado": `app work.cli "性能测试入口（验证应用参数透传不被 --perf 抢占）"
  in (rounds: int = 8, tag: str = "ok")
  out str!
{
  let n = work.hot(rounds: rounds, tmp_file: "perf_tmp.txt")?
  ok(f"{tag}:{n}")
}
`,
		"src/work/hot_test.dado": `test work.hot_test "验证 dado --perf test 不污染 stdout 结构化输出"
{
  let n = work.hot(rounds: 6, tmp_file: "perf_test_tmp.txt")?
  assert.eq(actual: n, expect: 96)
}
`,
	})

	// 1. 解释器 dado --perf run（含应用自身参数，且验证应用参数若名为 --tag 不受干扰）
	code, out, errOut := runCLI("--perf", "--dir", dir, "run", "work.cli", "--rounds", "5", "--tag", "run_ok")
	if code != 0 {
		t.Fatalf("dado --perf run 失败: code=%d out=%s err=%s", code, out, errOut)
	}
	if strings.TrimSpace(out) != `ok("run_ok:90")` {
		t.Fatalf("stdout 被污染或结果错误: %q", out)
	}
	if !strings.Contains(errOut, "Dado Perf") || !strings.Contains(errOut, "work.hot") || !strings.Contains(errOut, "█") {
		t.Fatalf("stderr 缺少文本热力图或 4 格热度条:\n%s", errOut)
	}
	if strings.Contains(errOut, "list.push") || strings.Contains(errOut, "int.to_str") {
		t.Fatalf("内置 stdlib 微包不应单独上榜:\n%s", errOut)
	}

	// 2. 解释器 dado --perf=json test --json 与对称后置 dado test --perf=data --data（stdout 纯净可解析）
	tCode, tOut, tErr := runCLI("--perf=json", "--dir", dir, "test", "--json")
	if tCode != 0 {
		t.Fatalf("dado --perf=json test --json 失败: out=%s err=%s", tOut, tErr)
	}
	var testSummary map[string]any
	if err := json.Unmarshal([]byte(tOut), &testSummary); err != nil {
		t.Fatalf("dado test --json 的 stdout 被污染，无法解析 JSON: %v\nout=%s", err, tOut)
	}
	var interpPerf perfJSONReport
	if err := json.Unmarshal([]byte(tErr), &interpPerf); err != nil {
		t.Fatalf("解释器 --perf=json stderr 解析失败: %v\nerr=%s", err, tErr)
	}
	foundHot := false
	for _, u := range interpPerf.Units {
		if u.Unit == "work.hot" {
			foundHot = true
			if u.Calls != 1 || u.CowClones != 6 || u.CowElems != 30 || u.BridgeNs <= 0 || u.SelfNs <= 0 {
				t.Fatalf("解释器 work.hot 指标不准确: %+v", u)
			}
		}
	}
	if !foundHot {
		t.Fatalf("解释器热力图未找到 work.hot: %+v", interpPerf)
	}

	dCode, dOut, dErr := runCLI("--dir", dir, "test", "--perf=data", "--data")
	if dCode != 0 || !strings.HasPrefix(strings.TrimSpace(dOut), "rec { ok: true") || !strings.HasPrefix(strings.TrimSpace(dErr), "rec { wall_ns:") {
		t.Fatalf("dado test --perf=data --data 输出异常:\nout=%s\nerr=%s", dOut, dErr)
	}

	// 3. 普通 dado build 必须零探针代码；dado --perf build 注入探针并响应 DADO_PERF=1|text|data|json
	plainGen := filepath.Join(t.TempDir(), "plain_gen")
	plainBin := nativeBinPath(t, "plain_bin")
	if bCode, bOut, bErr := runCLI("--dir", dir, "build", "work.cli", "--keep-gen", plainGen, "-o", plainBin); bCode != 0 {
		t.Fatalf("普通 build 失败: out=%s err=%s", bOut, bErr)
	}
	plainUnitsGo, err := os.ReadFile(filepath.Join(plainGen, "units.go"))
	if err != nil {
		t.Fatal(err)
	}
	plainMainGo, err := os.ReadFile(filepath.Join(plainGen, "main.go"))
	if err != nil {
		t.Fatal(err)
	}
	if strings.Contains(string(plainUnitsGo), "PerfEnterUnit") || strings.Contains(string(plainMainGo), "InitPerfFromEnv") {
		t.Fatalf("普通 dado build 生成代码不得包含任何 --perf 探针调用")
	}
	// 普通二进制即便设置 DADO_PERF=1 也绝不输出热力图
	pCode, pOut, pErr := runNativeBinWithEnv(t, plainBin, dir, []string{"DADO_PERF=1"}, "--rounds", "4")
	if pCode != 0 || strings.TrimSpace(pErr) != "" || strings.TrimSpace(pOut) != `ok("ok:84")` {
		t.Fatalf("普通二进制在 DADO_PERF=1 下应零探针输出: code=%d out=%q err=%q", pCode, pOut, pErr)
	}

	perfGen := filepath.Join(t.TempDir(), "perf_gen")
	perfBin := nativeBinPath(t, "perf_bin")
	if bCode, bOut, bErr := runCLI("--perf", "--dir", dir, "build", "work.cli", "--keep-gen", perfGen, "-o", perfBin); bCode != 0 {
		t.Fatalf("dado --perf build 失败: out=%s err=%s", bOut, bErr)
	}
	// 未传 DADO_PERF 时保持静默
	sCode, sOut, sErr := runNativeBinWithEnv(t, perfBin, dir, nil, "--rounds", "4")
	if sCode != 0 || strings.TrimSpace(sErr) != "" || strings.TrimSpace(sOut) != `ok("ok:84")` {
		t.Fatalf("未设置 DADO_PERF 时应静默: code=%d out=%q err=%q", sCode, sOut, sErr)
	}
	// DADO_PERF=json 输出完整结构化指标
	jCode, jOut, jErr := runNativeBinWithEnv(t, perfBin, dir, []string{"DADO_PERF=json"}, "--rounds", "5")
	if jCode != 0 || strings.TrimSpace(jOut) != `ok("ok:90")` {
		t.Fatalf("原生 DADO_PERF=json 运行失败: code=%d out=%q err=%q", jCode, jOut, jErr)
	}
	var natPerf perfJSONReport
	if err := json.Unmarshal([]byte(jErr), &natPerf); err != nil {
		t.Fatalf("原生 DADO_PERF=json 解析失败: %v\nerr=%s", err, jErr)
	}
	foundNatHot := false
	for _, u := range natPerf.Units {
		if u.Unit == "work.hot" {
			foundNatHot = true
			if u.Calls != 1 || u.CowClones != 5 || u.CowElems != 25 || u.BridgeNs <= 0 || u.BoxWaitNs <= 0 {
				t.Fatalf("原生 work.hot 指标不准确: %+v", u)
			}
		}
	}
	if !foundNatHot {
		t.Fatalf("原生热力图未找到 work.hot: %+v", natPerf)
	}
}

func TestM14_Perf_HostGoCacheIsolation(t *testing.T) {
	dir := makeTempProject(t, map[string]string{
		"dado.dado": `data dado.manifest "m14-host-perf"
dado.Manifest {
  name: "m14-host-perf",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map {
    "go": map {
      "ext.slow_add": "SlowAdd",
    },
  },
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
		"host/go/go.mod": "module host_perf\n\ngo 1.25.0\n",
		"host/go/ext.go": `package host_go

import (
	"context"
	"time"
)

func SlowAdd(_ context.Context, a, b int64) int64 {
	time.Sleep(2 * time.Millisecond)
	return a + b
}
`,
		"src/ext/slow_add.dado": `bridge ext.slow_add "宿主慢速加法" in (a: int, b: int) out int`,
		"src/demo/main.dado": `app demo.main "调用外部桥接"
  in ()
  out int
{
  ext.slow_add(a: 20, b: 22)
}
`,
		"src/demo/main_test.dado": `test demo.main_test "测试原生 host/go + --perf"
{
  assert.eq(actual: ext.slow_add(a: 1, b: 2), expect: 3)
}
`,
	})

	// 先跑无 --perf 填充普通缓存，再跑 --perf=json 验证缓存键完全隔离且记录 bridge_ns
	if c, out, errOut := runCLI("--dir", dir, "run", "demo.main"); c != 0 || strings.TrimSpace(out) != "42" || strings.TrimSpace(errOut) != "" {
		t.Fatalf("普通 host/go run 异常: c=%d out=%q err=%q", c, out, errOut)
	}
	c, out, errOut := runCLI("--perf=json", "--dir", dir, "run", "demo.main")
	if c != 0 || strings.TrimSpace(out) != "42" {
		t.Fatalf("host/go --perf=json run 失败: c=%d out=%q err=%q", c, out, errOut)
	}
	var rep perfJSONReport
	if err := json.Unmarshal([]byte(errOut), &rep); err != nil || len(rep.Units) == 0 || rep.Units[0].BridgeNs <= 0 {
		t.Fatalf("host/go --perf 缓存未隔离或 bridge_ns 未采集: err=%v raw=%s", err, errOut)
	}
	// 再跑普通 run，确认不会被 --perf 缓存反向污染
	if c2, out2, err2 := runCLI("--dir", dir, "run", "demo.main"); c2 != 0 || strings.TrimSpace(err2) != "" || strings.TrimSpace(out2) != "42" {
		t.Fatalf("普通缓存在 --perf 后被污染: c=%d out=%q err=%q", c2, out2, err2)
	}
	// 验证含 host/go 的 dado --perf=json test --json 同样不污染 stdout
	tc, tOut, tErr := runCLI("--perf=json", "--dir", dir, "test", "--json")
	if tc != 0 {
		t.Fatalf("host/go --perf test --json 失败: out=%s err=%s", tOut, tErr)
	}
	var ts map[string]any
	if err := json.Unmarshal([]byte(tOut), &ts); err != nil {
		t.Fatalf("host/go test stdout JSON 被污染: %v\nout=%s", err, tOut)
	}
	var trep perfJSONReport
	if err := json.Unmarshal([]byte(tErr), &trep); err != nil || len(trep.Units) == 0 {
		t.Fatalf("host/go test stderr perf JSON 缺失: %v\nerr=%s", err, tErr)
	}
}

func TestM14_StackDepthElision_And_OverflowParity(t *testing.T) {
	dir := makeTempProject(t, map[string]string{
		"dado.dado": `data dado.manifest "m14-stack"
dado.Manifest {
  name: "m14-stack",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
		"src/math/leaf.dado": `pack math.leaf "无递归纯叶子包" in (x: int) out int { x * 2 + 1 }`,
		"src/math/mid.dado":  `pack math.mid "无递归中间包" in (x: int) out int { math.leaf(x) + 3 }`,
		"src/math/rec_inf.dado": `pack math.rec_inf "无限递归包" in (n: int) out int {
  if n < 0 { 0 } else { math.rec_inf(n + 1) + 1 }
}`,
		"src/math/entry.dado": `app math.entry "根据 mode 测试正常免栈计数或递归爆栈"
  in (boom: bool = false)
  out int
{
  if boom { math.rec_inf(1) } else { math.mid(20) }
}
`,
	})

	genDir := filepath.Join(t.TempDir(), "stack_gen")
	binPath := nativeBinPath(t, "stack_bin")
	if c, o, e := runCLI("--dir", dir, "build", "math.entry", "--keep-gen", genDir, "-o", binPath); c != 0 {
		t.Fatalf("build 失败: %s\n%s", o, e)
	}
	unitsRaw, err := os.ReadFile(filepath.Join(genDir, "units.go"))
	if err != nil {
		t.Fatal(err)
	}
	unitsSrc := string(unitsRaw)
	// math.leaf / math.mid 处于有界无环子图，必须跳过 EnterCall；math.rec_inf 处于递归环，必须保留 EnterCall
	if strings.Count(unitsSrc, "dado_rt.EnterCall") != 1 {
		t.Fatalf("期望仅递归环 math.rec_inf 保留 1 处 EnterCall，实际 units.go:\n%s", unitsSrc)
	}

	assertParity(t, dir, "math.entry", "--boom", "false")

	iCode, _, iErr := runCLI("--dir", dir, "run", "math.entry", "--boom", "true")
	nCode, _, nErr := runNativeBin(t, binPath, dir, "--boom", "true")
	if iCode == 0 || nCode == 0 || iCode != nCode {
		t.Fatalf("递归溢出退出码不一致: interp=%d native=%d", iCode, nCode)
	}
	if !strings.Contains(iErr, "[STACK_OVERFLOW]") || !strings.Contains(nErr, "[STACK_OVERFLOW]") {
		t.Fatalf("双端均须稳定触发 [STACK_OVERFLOW]:\ninterp=%s\nnative=%s", iErr, nErr)
	}
}

func TestM14_BytesSliceClone_And_RecursiveTypesParity(t *testing.T) {
	dir := makeTempProject(t, map[string]string{
		"dado.dado": `data dado.manifest "m14-types"
dado.Manifest {
  name: "m14-types",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
		"src/tree/node.dado": `type tree.Node "直接自递归链表结构体（经 Opt 递归）"
{
  val: int,
  next: tree.Node?,
}
`,
		"src/tree/expr.dado": `type tree.Expr "互递归与多载荷递归枚举"
enum {
  Num(int),
  Neg(tree.Expr),
  Add { left: tree.Expr, right: tree.Expr },
}
`,
		"src/tree/eval.dado": `pack tree.eval "求值递归枚举"
  in (e: tree.Expr)
  out int
{
  match e {
    .Num(let n) => n,
    .Neg(let x) => -tree.eval(x),
    .Add { let left, let right } => tree.eval(left) + tree.eval(right),
  }
}
`,
		"src/tree/sum_nodes.dado": `pack tree.sum_nodes "求和递归链表"
  in (n: tree.Node?)
  out int
{
  match n {
    none => 0,
    some(let cur) => cur.val + tree.sum_nodes(cur.next),
  }
}
`,
		"src/tree/bump_head.dado": `pack tree.bump_head "通过 mut 参数修改装箱递归字段（验证值语义隔离）"
  in (mut n: tree.Node)
  out ()
{
  n.next = some(tree.Node { val: 99, next: none })
}
`,
		"src/tree/cli.dado": `app tree.cli "综合验证 bytes.slice/clone、递归类型值语义、相等哈希与 JSON/DDON Codec"
  in ()
  out str!
{
  let raw = bytes.from_str("hello-dado-m14-zero-copy")
  let sl = bytes.slice(raw: raw, start: 6, end: 14)
  let cl = bytes.clone(sl)
  let s1 = bytes.to_str(sl)?
  let s2 = bytes.to_str(cl)?

  let mut a = tree.Node {
    val: 1,
    next: some(tree.Node { val: 2, next: none }),
  }
  let b = a
  tree.bump_head(mut n: a)

  let mut m: map[tree.Node, str] = map {}
  map.set(mut items: m, key: b, val: "orig")
  let hit = map.get(items: m, key: b) ?? "miss"

  let ex = tree.Expr.Add {
    left: tree.Expr.Num(10),
    right: tree.Expr.Neg(tree.Expr.Num(3)),
  }
  let js = json.encode(val: a)
  let a2 = json.decode[tree.Node](js)?
  let dd = ddon.encode(val: ex)
  let ex2 = ddon.decode[tree.Expr](dd)?

  ok(f"{s1}|{s2}|{sl == cl}|{tree.sum_nodes(some(a))}|{tree.sum_nodes(some(b))}|{hit}|{a == a2}|{tree.eval(ex2)}")
}
`,
		"src/tree/purity_test.dado": `test tree.purity_test "验证 bytes.clone 为纯计算且双端测试一致"
{
  assert.is_pure(bytes.clone)
  let b = bytes.from_str("abcdef")
  let s = bytes.slice(raw: b, start: 1, end: 4)
  let c = bytes.clone(s)
  assert.eq(actual: c, expect: bytes.from_str("bcd"))
}
`,
	})

	if tc, tOut, tErr := runCLI("--dir", dir, "test"); tc != 0 {
		t.Fatalf("tree test 失败: out=%s err=%s", tOut, tErr)
	}
	out, _ := assertParity(t, dir, "tree.cli")
	if strings.TrimSpace(out) != `ok("dado-m14|dado-m14|true|100|3|orig|true|7")` {
		t.Fatalf("递归类型与 bytes.clone 双端结果不符: %s", out)
	}
}

func TestM14_BuildStrip_CrossCompile_ParMap_And_Flight(t *testing.T) {
	dir := makeTempProject(t, map[string]string{
		"dado.dado": `data dado.manifest "m14-conc"
dado.Manifest {
  name: "m14-conc",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
		"src/conc/main.dado": `app conc.main "综合验证 sys.cpu_count、task.par_map 保序/取消/硬中止与 sync.Flight 100 并发合并/崩溃唤醒"
  in (mode: str = "all")
  out str!
{
  if mode == "neg_workers" {
    let _ = task.par_map(items: list { 1, 2 }, f: fn(x: int) -> int { x }, workers: -1)
    ret ok("unreachable")
  }
  if mode == "worker_abort" {
    let r = task.scope(
      body: fn(_g: task.Group) -> list[int]! {
        ok(task.par_map(
          items: list { 1, 2, 3, 4, 5, 6 },
          f: fn(x: int) -> int {
            if x == 4 { 10 / 0 } else { x * 2 }
          },
          workers: 3,
        ))
      },
    )
    ret match r {
      ok(_) => ok("unexpected_ok"),
      err(let e) => ok(e.code),
    }
  }

  let cpu = sys.cpu_count()
  let mut inputs: list[int] = list {}
  let mut i = 0
  while i < 32 {
    list.push(mut items: inputs, val: i)
    i = i + 1
  }
  let mapped = task.par_map(
    items: inputs,
    f: fn(x: int) -> int {
      if x % 3 == 0 {
        match task.sleep_ms(2) { ok(_) => (), err(_) => () }
      }
      x * x + 1
    },
    workers: 0,
  )
  let mut order_ok = list.len(mapped) == 32 && cpu >= 1
  let mut idx = 0
  while idx < 32 {
    if list.at(items: mapped, at: idx) != idx * idx + 1 {
      order_ok = false
    }
    idx = idx + 1
  }

  // 1. sync.Flight: 100 个并发同键请求必须只执行 1 次 work()
  let fl = sync.flight_new[str, list[int]]()
  let runs = sync.box_new(0)
  let gate = sync.chan_new[()](cap: 0)
  let ready = sync.box_new(0)
  let hundred = task.scope(
    body: fn(g: task.Group) -> int! {
      let mut jobs: list[task.Job[list[int]]] = list {}
      let mut k = 0
      while k < 100 {
        let j = task.spawn(
          group: g,
          work: fn() -> list[int]! {
            sync.flight_do(
              flight: fl,
              key: "hot_key",
              work: fn() -> list[int]! {
                sync.box_update(box: runs, f: fn(mut c: int) -> () { c = c + 1 })
                let _ = sync.chan_recv(ch: gate)?
                ok(list { 7, 8, 9 })
              },
            )
          },
        )
        list.push(mut items: jobs, val: j)
        sync.box_update(box: ready, f: fn(mut c: int) -> () { c = c + 1 })
        k = k + 1
      }
      match task.sleep_ms(15) { ok(_) => (), err(_) => () }
      sync.chan_close(gate)
      let mut sum = 0
      for j in jobs {
        let mut arr = task.await(j)?
        list.push(mut items: arr, val: 10)
        sum = sum + list.len(arr)
      }
      ok(sum)
    },
  )?

  // 2. sync.Flight: 领跑者触发硬中止时清理槽位并唤醒全部等待者（FLIGHT_LEADER_ABORTED），且后续重试可恢复成功
  let fl2 = sync.flight_new[str, int]()
  let gate2 = sync.chan_new[()](cap: 0)
  let leader_started = sync.chan_new[()](cap: 1)
  let abort_wake = task.scope(
    body: fn(g: task.Group) -> str! {
      let leader = task.spawn(
        group: g,
        work: fn() -> int! {
          sync.flight_do(
            flight: fl2,
            key: "boom",
            work: fn() -> int! {
              let _ = sync.chan_try_send(ch: leader_started, val: ())
              let _ = sync.chan_recv(ch: gate2)?
              ok(1 / 0)
            },
          )
        },
      )
      let _ = sync.chan_recv(ch: leader_started)?
      let mut waiters: list[task.Job[int]] = list {}
      let mut w = 0
      while w < 8 {
        list.push(
          mut items: waiters,
          val: task.spawn(
            group: g,
            work: fn() -> int! {
              sync.flight_do(flight: fl2, key: "boom", work: fn() -> int! { ok(999) })
            },
          ),
        )
        w = w + 1
      }
      match task.sleep_ms(10) { ok(_) => (), err(_) => () }
      sync.chan_close(gate2)
      let lr = task.await(leader)
      let lcode = match lr { ok(_) => "OK", err(let e) => e.code }
      let mut all_woken = true
      for wj in waiters {
        match task.await(wj) {
          ok(_) => { all_woken = false },
          err(let e) => if e.code != "FLIGHT_LEADER_ABORTED" { all_woken = false },
        }
      }
      let retry = sync.flight_do(flight: fl2, key: "boom", work: fn() -> int! { ok(55) })?
      ok(f"{lcode}:{all_woken}:{retry}")
    },
  )?

  // 3. sync.Flight: 等待者自身 task.scope 超时取消时可独立退出，不影响领跑者
  let fl3 = sync.flight_new[str, int]()
  let gate3 = sync.chan_new[()](cap: 0)
  let started3 = sync.chan_new[()](cap: 1)
  let waiter_cancel = task.scope(
    body: fn(g: task.Group) -> str! {
      let leader = task.spawn(
        group: g,
        work: fn() -> int! {
          sync.flight_do(
            flight: fl3,
            key: "slow",
            work: fn() -> int! {
              let _ = sync.chan_try_send(ch: started3, val: ())
              let _ = sync.chan_recv(ch: gate3)?
              ok(88)
            },
          )
        },
      )
      let _ = sync.chan_recv(ch: started3)?
      let sub = task.scope(
        timeout_ms: 15,
        body: fn(_sg: task.Group) -> int! {
          sync.flight_do(flight: fl3, key: "slow", work: fn() -> int! { ok(0) })
        },
      )
      let sub_code = match sub { ok(_) => "OK", err(let e) => e.code }
      sync.chan_close(gate3)
      let lv = task.await(leader)?
      ok(f"{sub_code}:{lv}")
    },
  )?

  ok(f"{order_ok}|{sync.box_get(runs)}|{hundred}|{abort_wake}|{waiter_cancel}")
}
`,
	})

	out, _ := assertParity(t, dir, "conc.main")
	if strings.TrimSpace(out) != `ok("true|1|400|TASK_ABORTED:true:55|TASK_TIMEOUT:88")` {
		t.Fatalf("task.par_map / sync.Flight 双端结果不符: %s", out)
	}

	// 验证 workers < 0 硬中止与子任务硬中止收敛双端等价
	iCode, _, iErr := runCLI("--dir", dir, "run", "conc.main", "--mode", "neg_workers")
	binPath := filepath.Join(dir, ".dado", "bin", "conc_main")
	if _, err := os.Stat(binPath + ".exe"); err == nil {
		binPath += ".exe"
	}
	nCode, _, nErr := runNativeBin(t, binPath, dir, "--mode", "neg_workers")
	if iCode == 0 || nCode == 0 || !strings.Contains(iErr, "[INVALID_WORKERS]") || !strings.Contains(nErr, "[INVALID_WORKERS]") {
		t.Fatalf("workers < 0 未触发确定性硬中止: i=(%d,%s) n=(%d,%s)", iCode, iErr, nCode, nErr)
	}
	wOut, _ := assertParity(t, dir, "conc.main", "--mode", "worker_abort")
	if strings.TrimSpace(wOut) != `ok("TASK_ABORTED")` {
		t.Fatalf("task.par_map 子任务硬中止收敛结果异常: %s", wOut)
	}

	// 验证交叉编译：linux/amd64 (ELF), windows/amd64 (PE MZ + 默认 .exe), darwin/arm64 (Mach-O) 及非法参数拦截
	outDir := t.TempDir()
	linuxBin := filepath.Join(outDir, "app_linux_amd64")
	if c, o, e := runCLI("--dir", dir, "build", "conc.main", "--os", "linux", "--arch", "amd64", "-o", linuxBin); c != 0 {
		t.Fatalf("交叉编译 linux/amd64 失败: %s\n%s", o, e)
	}
	rawLinux, err := os.ReadFile(linuxBin)
	if err != nil || len(rawLinux) < 4 || string(rawLinux[:4]) != "\x7fELF" {
		t.Fatalf("linux/amd64 产物不是合法 ELF 二进制")
	}

	winBin := filepath.Join(outDir, "app_win_amd64.exe")
	if c, o, e := runCLI("--dir", dir, "build", "conc.main", "--os", "windows", "--arch", "amd64", "-o", winBin); c != 0 {
		t.Fatalf("交叉编译 windows/amd64 失败: %s\n%s", o, e)
	}
	rawWin, err := os.ReadFile(winBin)
	if err != nil || len(rawWin) < 2 || string(rawWin[:2]) != "MZ" {
		t.Fatalf("windows/amd64 产物不是合法 PE (MZ) 二进制")
	}

	darwinBin := filepath.Join(outDir, "app_darwin_arm64")
	if c, o, e := runCLI("--dir", dir, "build", "conc.main", "--os", "darwin", "--arch", "arm64", "-o", darwinBin); c != 0 {
		t.Fatalf("交叉编译 darwin/arm64 失败: %s\n%s", o, e)
	}
	rawDarwin, err := os.ReadFile(darwinBin)
	if err != nil || len(rawDarwin) < 4 || string(rawDarwin[:4]) != "\xcf\xfa\xed\xfe" {
		t.Fatalf("darwin/arm64 产物不是合法 64-bit Mach-O 二进制")
	}

	if c, _, e := runCLI("--dir", dir, "build", "conc.main", "--os", "plan9"); c == 0 || !strings.Contains(e, "--os") {
		t.Fatalf("非法 --os 未报错拦截: code=%d err=%s", c, e)
	}
	if c, _, e := runCLI("--dir", dir, "build", "conc.main", "--arch", "386"); c == 0 || !strings.Contains(e, "--arch") {
		t.Fatalf("非法 --arch 未报错拦截: code=%d err=%s", c, e)
	}
}
