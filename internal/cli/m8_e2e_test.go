package cli_test

import (
	"bytes"
	"dado/internal/cli"
	"fmt"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
)

func runCLIWithStdin(stdin string, args ...string) (int, string, string) {
	var outBuf, errBuf bytes.Buffer
	code := cli.Run(args, cli.Options{
		Stdin:  strings.NewReader(stdin),
		Stdout: &outBuf,
		Stderr: &errBuf,
	})
	return code, outBuf.String(), errBuf.String()
}

func TestM8MinimalIOFencedHandlesAndPerfFastPaths(t *testing.T) {
	t.Run("FS_OneShot_DirOps_And_PurePathJoin", func(t *testing.T) {
		dir := t.TempDir()
		// 写入一个含非法 UTF-8 字节的文件，验证 fs.read_text 返回业务错 FS_INVALID_UTF8 而非硬中止
		if err := os.WriteFile(filepath.Join(dir, "bad_utf8.bin"), []byte{0xff, 0xfe, 0x00, 0x80}, 0644); err != nil {
			t.Fatal(err)
		}

		writeFilesAt(t, dir, map[string]string{
			"src/io/fs_test.dado": `test io.fs_test "验证 fs 便捷读写、目录操作、相对路径解析与纯 Dado fs.path_join" {
  // 1. 纯 Dado fs.path_join 规范化与纯度
  assert.is_pure(fs.path_join)
  assert.eq(actual: fs.path_join(list[str] {}), expect: "")
  assert.eq(actual: fs.path_join(list { "", "" }), expect: "")
  assert.eq(actual: fs.path_join(list { "/" }), expect: "/")
  assert.eq(actual: fs.path_join(list { "/a/", "/b", "c.txt" }), expect: "/a/b/c.txt")
  assert.eq(actual: fs.path_join(list { "a\\", "/b\\c/", "", "d.dado" }), expect: "a/b/c/d.dado")

  // 2. mkdir_all / exists / write_text / read_text / list_dir / remove（全部相对 WorkDir）
  let sub = fs.path_join(list { "nested", "sub" })
  assert.false(fs.exists(sub))
  fs.mkdir_all(sub)?
  assert.true(fs.exists(sub))

  let f1 = fs.path_join(list { sub, "z_last.txt" })
  let f2 = fs.path_join(list { sub, "a_first.txt" })
  fs.write_text(path: f1, text: "你好 Dado v2")?
  fs.write_text(path: f2, text: "alpha")?
  assert.eq(actual: fs.read_text(f1)?, expect: "你好 Dado v2")

  let entries = fs.list_dir(sub)?
  assert.eq(actual: entries, expect: list { "a_first.txt", "z_last.txt" })

  // 3. 原始字节读写（含非 UTF-8 字节）与 fs.read_text 拒绝非法 UTF-8
  let bin_path = fs.path_join(list { sub, "raw.bin" })
  let raw = bytes.from_list(list { 0, 65, 255, 128 })?
  fs.write_bytes(path: bin_path, raw: raw)?
  let read_back = fs.read_bytes(bin_path)?
  assert.eq(actual: bytes.len(read_back), expect: 4)
  assert.eq(actual: bytes.at(raw: read_back, at: 2), expect: 255)
  assert.is_err(result: fs.read_text("bad_utf8.bin"), code: "FS_INVALID_UTF8")

  // 4. 清理文件与空目录
  fs.remove(f1)?
  fs.remove(f2)?
  fs.remove(bin_path)?
  assert.false(fs.exists(f1))
  fs.remove(sub)?
  assert.false(fs.exists(sub))
}`,
		})

		code, out, errOut := runCLI("--dir", dir, "test")
		if code != 0 {
			t.Fatalf("io.fs_test 失败:\nout=%s\nerr=%s", out, errOut)
		}
	})

	t.Run("FS_WithOpen_FencedCleanup_EscapeFSClosed_And_ConcurrentRace", func(t *testing.T) {
		dir := t.TempDir()
		writeFilesAt(t, dir, map[string]string{
			"src/io/with_open_test.dado": `test io.with_open_test "验证 fs.with_open 正常/业务错/硬中止自动关闭、逃逸 FS_CLOSED 与并发 -race" {
  // 1. Write -> Append -> Read 分块读取 + 退出自动刷盘关闭（Windows 下立即 fs.remove 成功即 OS 级证明句柄已释放）
  let p = "stream_ok.txt"
  let written = fs.with_open(path: p, mode: fs.OpenMode.Write, f: fn(file: fs.File) -> int! {
    assert.eq(actual: core.debug_str(file), expect: "<handle fs.File>")
    let n = fs.write(file: file, raw: bytes.from_str("hello "))?
    fs.flush(file)?
    ok(n)
  })?
  assert.eq(actual: written, expect: 6)

  let _ = fs.with_open(path: p, mode: fs.OpenMode.Append, f: fn(file: fs.File) -> ()! {
    let _ = fs.write(file: file, raw: bytes.from_str("world"))?
    ok(())
  })?

  let full = fs.with_open(path: p, mode: fs.OpenMode.Read, f: fn(file: fs.File) -> str! {
    let c1 = fs.read(file: file, max_bytes: 5)?
    let c2 = fs.read(file: file, max_bytes: 100)?
    let c3 = fs.read(file: file, max_bytes: 10)?
    assert.eq(actual: bytes.len(c3), expect: 0)
    ok(bytes.to_str(c1)? + bytes.to_str(c2)?)
  })?
  assert.eq(actual: full, expect: "hello world")
  fs.remove(p)?

  // 2. 回调返回业务 err(e)：无条件关闭句柄且保留主错误
  let p_err = "stream_err.txt"
  let err_res = fs.with_open(path: p_err, mode: fs.OpenMode.Write, f: fn(file: fs.File) -> int! {
    let _ = fs.write(file: file, raw: bytes.from_str("partial"))?
    err(core.fail(code: "BIZ_ABORT", msg: "主业务错误"))
  })
  assert.is_err(result: err_res, code: "BIZ_ABORT")
  fs.remove(p_err)?

  // 3. 回调触发硬中止（经 task.scope 隔离）：无条件关闭句柄且保留主硬中止
  let p_abort = "stream_abort.txt"
  let abort_res = task.scope(body: fn(g: task.Group) -> int! {
    let j = task.spawn(group: g, work: fn() -> int! {
      fs.with_open(path: p_abort, mode: fs.OpenMode.Write, f: fn(file: fs.File) -> int! {
        let _ = fs.write(file: file, raw: bytes.from_str("boom"))?
        let _ = list.at(items: list { 1 }, at: 99)
        ok(0)
      })
    })
    task.await(j)
  })
  assert.is_err(result: abort_res, code: "TASK_ABORTED")
  fs.remove(p_abort)?

  // 4. 句柄逃出闭包后再次读写/刷盘均返回 err(FS_CLOSED)
  let p_esc = "stream_escape.txt"
  let stash = sync.box_new[fs.File?](none)
  let _ = fs.with_open(path: p_esc, mode: fs.OpenMode.ReadWrite, f: fn(file: fs.File) -> ()! {
    let _ = sync.box_update(box: stash, f: fn(mut cur: fs.File?) -> () {
      cur = some(file)
    })
    ok(())
  })?
  let leaked = sync.box_update(box: stash, f: fn(mut cur: fs.File?) -> fs.File? { cur })
  match leaked {
    some(let f) => {
      assert.is_err(result: fs.read(file: f, max_bytes: 8), code: "FS_CLOSED")
      assert.is_err(result: fs.write(file: f, raw: bytes.from_str("x")), code: "FS_CLOSED")
      assert.is_err(result: fs.flush(f), code: "FS_CLOSED")
    }
    none => assert.fail("预期拿到逃逸句柄")
  }
  fs.remove(p_esc)?

  // 5. 并发跨任务共享同一 fs.File 写入（底层 sync.Mutex 保障 -race 安全）
  let p_race = "stream_race.txt"
  let total_bytes = fs.with_open(path: p_race, mode: fs.OpenMode.Write, f: fn(file: fs.File) -> int! {
    task.scope(body: fn(g: task.Group) -> int! {
      let j1 = task.spawn(group: g, work: fn() -> int! {
        fs.write(file: file, raw: bytes.from_str("AAAA"))
      })
      let j2 = task.spawn(group: g, work: fn() -> int! {
        fs.write(file: file, raw: bytes.from_str("BBBB"))
      })
      ok(task.await(j1)? + task.await(j2)?)
    })
  })?
  assert.eq(actual: total_bytes, expect: 8)
  assert.eq(actual: str.len_bytes(fs.read_text(p_race)?), expect: 8)
  fs.remove(p_race)?
}`,
		})

		code, out, errOut := runCLI("--dir", dir, "test")
		if code != 0 {
			t.Fatalf("io.with_open_test 失败:\nout=%s\nerr=%s", out, errOut)
		}
	})

	t.Run("FS_File_IsHandle_SecurityChecks", func(t *testing.T) {
		cases := []struct {
			name     string
			src      string
			wantCode string
		}{
			{
				name: "fs.File禁止做相等比较",
				src: `pack h.bad "反例" in (a: fs.File, b: fs.File) out bool { a == b }`,
				wantCode: "[NOT_EQUATABLE]",
			},
			{
				name: "fs.File禁止作map键",
				src: `pack h.bad "反例" in () out int {
  let m: map[fs.File, int] = map {}
  map.len(m)
}`,
				wantCode: "[INVALID_MAP_KEY]",
			},
			{
				name: "fs.File禁止自动合成Codec",
				src: `pack h.bad "反例" in (f: fs.File) out str { json.encode(f) }`,
				wantCode: "[CODEC_FORBIDDEN_HANDLE]",
			},
		}
		for _, tc := range cases {
			t.Run(tc.name, func(t *testing.T) {
				dir := t.TempDir()
				writeFilesAt(t, dir, map[string]string{"src/h/bad.dado": tc.src})
				code, _, errOut := runCLI("--dir", dir, "check")
				if code == 0 || !strings.Contains(errOut, tc.wantCode) {
					t.Fatalf("期望报错 %s，实际 code=%d:\n%s", tc.wantCode, code, errOut)
				}
			})
		}
	})

	t.Run("Sys_Print_Eprint_Stdin_Env_Args_And_Exec", func(t *testing.T) {
		dir := t.TempDir()
		t.Setenv("DADO_M8_TEST_ENV", "hello_env_42")

		// 跨平台超时测试命令
		sleepCmd := "sleep"
		sleepArgs := `list { "2" }`
		if runtime.GOOS == "windows" {
			sleepCmd = "powershell"
			sleepArgs = `list { "-NoProfile", "-Command", "Start-Sleep -Milliseconds 1500" }`
		}

		writeFilesAt(t, dir, map[string]string{
			"src/cliapp/raw_cli.dado": `app cliapp.raw_cli "无形参 app：全量透传参数到 sys.args() 并读 stdin / 打印 stderr"
  in  ()
  out str!
{
  let input = sys.read_stdin()?
  let args = sys.args()
  sys.print("OUT:" + str.join(items: args, sep: "|"))
  sys.eprint("ERR:" + input)
  ok("done")
}`,
			"src/cliapp/named_cli.dado": `app cliapp.named_cli "有形参 app：-- 之前解析具名参数，-- 之后透传给 sys.args()"
  in  (mode: str)
  out str
{
  mode + ":" + str.join(items: sys.args(), sep: ",")
}`,
			"src/cliapp/sys_test.dado": fmt.Sprintf(`test cliapp.sys_test "验证 sys.env / sys.clock_now / sys.args(test为空) / sys.exec 无注入与超时" {
  // 1. sys.args() 在 test 中恒为空列表
  assert.eq(actual: sys.args(), expect: list[str] {})

  // 2. sys.env 与 sys.clock_now
  assert.eq(actual: sys.env("DADO_M8_TEST_ENV"), expect: some("hello_env_42"))
  assert.is_none(sys.env("DADO_M8_DEFINITELY_MISSING_XYZ"))
  assert.true(sys.clock_now() > 0)

  // 3. sys.exec 正常执行（直接 exec，无 shell）
  let ok_res = sys.exec(cmd: "go", args: list { "env", "GOOS" })?
  assert.eq(actual: ok_res.exit_code, expect: 0)
  assert.true(str.len_bytes(str.trim(ok_res.stdout)) > 0)

  // 4. 防命令注入：分号与管道符作为普通参数传入，绝不触发 shell 执行
  let safe_res = sys.exec(cmd: "go", args: list { "env", "GOOS;echo_SHOULD_NOT_RUN" })?
  assert.eq(actual: safe_res.exit_code, expect: 0)
  assert.false(str.contains(text: safe_res.stdout, sub: "SHOULD_NOT_RUN"))

  // 5. 非零退出码返回 ok(ExecResult{ exit_code != 0 })
  let nz_res = sys.exec(cmd: "go", args: list { "tool", "definitely_not_a_tool_xyz" })?
  assert.true(nz_res.exit_code != 0)

  // 6. 超时返回 err(SYS_EXEC_TIMEOUT)
  let to_res = sys.exec(cmd: %q, args: %s, timeout_ms: 150)
  assert.is_err(result: to_res, code: "SYS_EXEC_TIMEOUT")
}`, sleepCmd, sleepArgs),
		})

		// 运行 sys_test
		code, out, errOut := runCLI("--dir", dir, "test")
		if code != 0 {
			t.Fatalf("cliapp.sys_test 失败:\nout=%s\nerr=%s", out, errOut)
		}

		// 运行无形参 app：透传自由参数 + 注入 Stdin + 检查 Stdout/Stderr
		code, out, errOut = runCLIWithStdin("from_stdin_line", "--dir", dir, "run", "cliapp.raw_cli", "subcmd", "--raw-flag", "-v", "42")
		if code != 0 {
			t.Fatalf("cliapp.raw_cli 失败:\nout=%s\nerr=%s", out, errOut)
		}
		if !strings.Contains(out, "OUT:subcmd|--raw-flag|-v|42") {
			t.Fatalf("raw_cli stdout 应包含透传 sys.args()，实际:\n%s", out)
		}
		if !strings.Contains(errOut, "ERR:from_stdin_line") {
			t.Fatalf("raw_cli stderr 应包含 sys.eprint 输出的 stdin 内容，实际:\n%s", errOut)
		}

		// 运行有形参 app + -- 分隔符透传
		code, out, errOut = runCLI("--dir", dir, "run", "cliapp.named_cli", "--mode", "fast", "--", "extra1", "--flag2")
		if code != 0 {
			t.Fatalf("cliapp.named_cli (带 --) 失败:\nout=%s\nerr=%s", out, errOut)
		}
		if strings.TrimSpace(out) != "fast:extra1,--flag2" {
			t.Fatalf("named_cli 带 -- 时 sys.args() 应仅包含 -- 之后参数，实际:\n%s", out)
		}

		// 运行有形参 app 无 -- 分隔符
		code, out, errOut = runCLI("--dir", dir, "run", "cliapp.named_cli", "--mode", "slow")
		if code != 0 {
			t.Fatalf("cliapp.named_cli (无 --) 失败:\nout=%s\nerr=%s", out, errOut)
		}
		if strings.TrimSpace(out) != "slow:--mode,slow" {
			t.Fatalf("named_cli 无 -- 时 sys.args() 应可见原始参数，实际:\n%s", out)
		}
	})

	t.Run("PuritySealing_Blocks_FS_And_Sys_In_AssertIsPure_And_Linters", func(t *testing.T) {
		impureCalls := []struct {
			name string
			body string
			want string
		}{
			{"fs.exists", `let _ = fs.exists("a.txt")`, "fs.exists"},
			{"sys.env", `let _ = sys.env("PATH")`, "sys.env"},
			{"sys.args", `let _ = sys.args()`, "sys.args"},
			{"sys.print", `sys.print("hi")`, "sys.print"},
		}
		for _, tc := range impureCalls {
			t.Run("assert.is_pure拦截_"+tc.name, func(t *testing.T) {
				dir := t.TempDir()
				writeFilesAt(t, dir, map[string]string{
					"src/p/work.dado": fmt.Sprintf(`pack p.work "调用 %s" in () out int {
  %s
  1
}`, tc.name, tc.body),
					"src/p/pure_test.dado": `test p.pure_test "应红灯拦截" { assert.is_pure(p.work) }`,
				})
				code, _, errOut := runCLI("--dir", dir, "test")
				if code == 0 || !strings.Contains(errOut, tc.want) {
					t.Fatalf("assert.is_pure 应对 %s 失败并点名，实际 code=%d:\n%s", tc.name, code, errOut)
				}
			})

			t.Run("linter拦截_"+tc.name, func(t *testing.T) {
				dir := t.TempDir()
				writeFilesAt(t, dir, map[string]string{
					"dado.dado": `data dado.manifest "质检包不纯拦截"
dado.Manifest {
  name: "impure_io_lint",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list { "my.io_lint" },
  linter_config: map[str, map[str, str]] {},
}`,
					"src/my/io_lint.dado": fmt.Sprintf(`pack my.io_lint "企图在质检包内调用 %s"
  in  (unit: dado.UnitInfo, cfg: map[str, str])
  out list[dado.LintIssue]
{
  %s
  list[dado.LintIssue] {}
}`, tc.name, tc.body),
				})
				code, _, errOut := runCLI("--dir", dir, "check")
				if code == 0 || !strings.Contains(errOut, "[LINTER_IMPURE]") {
					t.Fatalf("质检包调用 %s 应报 [LINTER_IMPURE]，实际 code=%d:\n%s", tc.name, code, errOut)
				}
			})
		}
	})

	t.Run("PerfFastPaths_StrJoin_MapValHashIndex_And_StrASCIIUnicode", func(t *testing.T) {
		dir := t.TempDir()
		writeFilesAt(t, dir, map[string]string{
			"src/perf/fast_test.dado": `test perf.fast_test "验证 str.join O(N)、MapVal str/int 哈希索引保序与 COW/-race、str.slice_chars/code_at ASCII 与 Unicode" {
  // 1. str.join 大规模拼接 O(N) 且保持纯计算
  assert.is_pure(str.join)
  let mut lines: list[str] = list {}
  let mut i = 0
  while i < 5000 {
    list.push(mut items: lines, val: "line")
    i = i + 1
  }
  let joined = str.join(items: lines, sep: ",")
  assert.eq(actual: str.len_bytes(joined), expect: 5000 * 4 + 4999)
  assert.eq(actual: str.join(items: list[str] {}, sep: ","), expect: "")

  // 2. MapVal str 键哈希索引：严格保插入序、覆盖不改序、删除后索引同步、COW 副本隔离
  let mut ms: map[str, int] = map {}
  let mut k = 0
  while k < 1000 {
    map.set(mut items: ms, key: f"k{k}", val: k)
    k = k + 1
  }
  assert.eq(actual: map.len(ms), expect: 1000)
  assert.eq(actual: map.get(items: ms, key: "k0"), expect: some(0))
  assert.eq(actual: map.get(items: ms, key: "k999"), expect: some(999))
  assert.is_none(map.get(items: ms, key: "missing"))

  // 覆盖 k1 不改变顺序，删除 k0 后 k1/k2/k999 仍精准命中
  map.set(mut items: ms, key: "k1", val: 1001)
  let ms_snap = ms
  map.del(mut items: ms, key: "k0")
  assert.eq(actual: map.len(ms), expect: 999)
  assert.is_none(map.get(items: ms, key: "k0"))
  assert.eq(actual: map.get(items: ms, key: "k1"), expect: some(1001))
  assert.eq(actual: map.get(items: ms, key: "k999"), expect: some(999))
  let ks = map.keys(ms)
  assert.eq(actual: list.at(items: ks, at: 0), expect: "k1")
  assert.eq(actual: list.at(items: ks, at: 1), expect: "k2")

  // COW 隔离：ms_snap 仍完整保留 k0 且原值未受影响
  assert.eq(actual: map.len(ms_snap), expect: 1000)
  assert.eq(actual: map.get(items: ms_snap, key: "k0"), expect: some(0))

  // 3. MapVal int 键哈希索引 + 并发只读 -race
  let mut mi: map[int, str] = map {}
  let mut j = 0
  while j < 500 {
    map.set(mut items: mi, key: j, val: f"v{j}")
    j = j + 1
  }
  map.del(mut items: mi, key: 0)
  assert.eq(actual: map.get(items: mi, key: 1), expect: some("v1"))
  assert.eq(actual: map.get(items: mi, key: 499), expect: some("v499"))
  let mi_snap = mi
  let sum_ok = task.scope(body: fn(g: task.Group) -> int! {
    let t1 = task.spawn(group: g, work: fn() -> int! {
      assert.eq(actual: map.get(items: mi_snap, key: 250), expect: some("v250"))
      ok(1)
    })
    let t2 = task.spawn(group: g, work: fn() -> int! {
      assert.eq(actual: map.get(items: ms_snap, key: "k500"), expect: some(500))
      ok(1)
    })
    ok(task.await(t1)? + task.await(t2)?)
  })?
  assert.eq(actual: sum_ok, expect: 2)

  // 4. str.slice_chars / str.code_at 纯 ASCII 快路径与多字节 Unicode / Emoji 回归
  let ascii = "abcdef"
  assert.eq(actual: str.slice_chars(text: ascii, start: 1, end: 4), expect: "bcd")
  assert.eq(actual: str.slice_chars(text: ascii, start: 6, end: 6), expect: "")
  assert.eq(actual: str.code_at(text: ascii, at: 0), expect: some(97))
  assert.is_none(str.code_at(text: ascii, at: 6))

  let uni = "你好🌍Dado"
  assert.eq(actual: str.len_chars(uni), expect: 7)
  assert.eq(actual: str.slice_chars(text: uni, start: 0, end: 2), expect: "你好")
  assert.eq(actual: str.slice_chars(text: uni, start: 2, end: 3), expect: "🌍")
  assert.eq(actual: str.slice_chars(text: uni, start: 3, end: 7), expect: "Dado")
  assert.eq(actual: str.slice_chars(text: uni, start: 7, end: 7), expect: "")
  assert.eq(actual: str.code_at(text: uni, at: 0), expect: some(20320))
  assert.eq(actual: str.code_at(text: uni, at: 2), expect: some(127757))
  assert.eq(actual: str.code_at(text: uni, at: 3), expect: some(68))
  assert.is_none(str.code_at(text: uni, at: 7))

  // 越界硬中止校验（经 task.scope 捕获）
  let oob_ascii = task.scope(body: fn(g: task.Group) -> str! {
    let job = task.spawn(group: g, work: fn() -> str! {
      ok(str.slice_chars(text: ascii, start: 2, end: 9))
    })
    task.await(job)
  })
  assert.is_err(result: oob_ascii, code: "TASK_ABORTED")

  let oob_uni = task.scope(body: fn(g: task.Group) -> str! {
    let job = task.spawn(group: g, work: fn() -> str! {
      ok(str.slice_chars(text: uni, start: 5, end: 4))
    })
    task.await(job)
  })
  assert.is_err(result: oob_uni, code: "TASK_ABORTED")
}`,
		})

		code, out, errOut := runCLI("--dir", dir, "test")
		if code != 0 {
			t.Fatalf("perf.fast_test 失败:\nout=%s\nerr=%s", out, errOut)
		}
	})

	t.Run("m8_audit_regressions", func(t *testing.T) {
		dir := t.TempDir()
		writeFilesAt(t, dir, map[string]string{
			"src/audit/regress_test.dado": `test audit.regress_test "M8 审计 4 项回归：ASCII O(1) 缓存、with_open 返 ok(file) 逃逸、Read flush、大 max_bytes、MapVal 重插顺序、并发 read_stdin 与超大 timeout_ms" {
  // 1. 5 万字符 ASCII 扫描（验证 *StrVal.isASCII O(1) 缓存，否则 O(N^2) 会非常慢）
  let mut chunks: list[str] = list {}
  let mut i = 0
  while i < 5000 {
    list.push(mut items: chunks, val: "abcdefghij")
    i = i + 1
  }
  let big = str.join(items: chunks, sep: "")
  assert.eq(actual: str.len_chars(big), expect: 50000)
  let mut j = 0
  let mut hits = 0
  while j < 50000 {
    match str.code_at(text: big, at: j) {
      some(97) => { hits = hits + 1 },
      _ => {},
    }
    j = j + 1
  }
  assert.eq(actual: hits, expect: 5000)
  assert.eq(actual: str.slice_chars(text: big, start: 49990, end: 50000), expect: "abcdefghij")

  // 2. fs.with_open 直接返回 ok(file) 逃逸：离开围栏后操作必报 FS_CLOSED
  let p = "audit_escape.txt"
  assert.is_ok(fs.write_text(path: p, text: "hello"))
  let leaked_res = fs.with_open(path: p, mode: fs.OpenMode.Read, f: fn(file: fs.File) -> fs.File! {
    // Read 模式调用 fs.flush 应成功不报错
    fs.flush(file)?
    // 大 max_bytes 不 OOM
    let raw = fs.read(file:, max_bytes: 1000000000000)?
    let txt = bytes.to_str(raw)?
    assert.eq(actual: txt, expect: "hello")
    ok(file)
  })
  match leaked_res {
    ok(let f) => {
      assert.is_err(result: fs.read(file: f, max_bytes: 1), code: "FS_CLOSED")
      assert.is_err(result: fs.flush(f), code: "FS_CLOSED")
    },
    err(let e) => {
      assert.fail(f"意外失败: {e.code}")
    },
  }
  assert.is_ok(fs.remove(p))

  // 3. MapVal 删中间键后再重插同一键，应移至插入顺序末尾
  let mut ms = map { "a": 1, "b": 2, "c": 3 }
  map.del(mut items: ms, key: "b")
  map.set(mut items: ms, key: "b", val: 20)
  assert.eq(actual: map.keys(ms), expect: list { "a", "c", "b" })
  assert.eq(actual: map.get(items: ms, key: "b"), expect: some(20))

  let mut mi = map { 1: "a", 2: "b", 3: "c" }
  map.del(mut items: mi, key: 2)
  map.set(mut items: mi, key: 2, val: "B")
  assert.eq(actual: map.keys(mi), expect: list { 1, 3, 2 })
  assert.eq(actual: map.get(items: mi, key: 2), expect: some("B"))

  // 4. 并发 task.spawn 调用 sys.read_stdin()（-race 安全）
  let r_stdin = task.scope(body: fn(g: task.Group) -> int! {
    let j1 = task.spawn(group: g, work: fn() -> str! { sys.read_stdin() })
    let j2 = task.spawn(group: g, work: fn() -> str! { sys.read_stdin() })
    let s1 = task.await(j1)?
    let s2 = task.await(j2)?
    ok(str.len_bytes(s1) + str.len_bytes(s2))
  })
  assert.eq(actual: r_stdin, expect: ok(11))

  // 5. sys.exec 超大 timeout_ms 不溢出为负数导致误超时
  let ex_res = sys.exec(cmd: "go", args: list { "version" }, timeout_ms: 9223372036854775807)
  match ex_res {
    ok(let r) => {
      assert.eq(actual: r.exit_code, expect: 0)
      assert.contains(text: r.stdout, sub: "go version")
    },
    err(let e) => {
      assert.fail(f"超大 timeout_ms 意外失败: {e.code} {e.msg}")
    },
  }
}`,
			"src/audit/sep_app.dado": `app audit.sep_app "测试 --sep -- 不会被误判为分隔符"
in (sep: str)
out str {
  let rest = sys.args()
  f"sep={sep}|rest={str.join(items: rest, sep: ",")}"
}`,
		})

		code, out, errOut := runCLIWithStdin("hello stdin", "--dir", dir, "test")
		if code != 0 {
			t.Fatalf("audit.regress_test 失败:\nout=%s\nerr=%s", out, errOut)
		}

		// 验证 --sep "--" 的值被当作 sep 的值，后面的 -- 才是真正的透传分隔符
		code, out, errOut = runCLI("--dir", dir, "run", "audit.sep_app", "--sep", "--", "--", "a", "--b")
		if code != 0 || strings.TrimSpace(out) != "sep=--|rest=a,--b" {
			t.Fatalf("--sep \"--\" 透传验证失败: code=%d out=%q err=%s", code, out, errOut)
		}
		// 无额外分隔符时 --sep "--" 也不报错
		code, out, errOut = runCLI("--dir", dir, "run", "audit.sep_app", "--sep", "--")
		if code != 0 || strings.TrimSpace(out) != "sep=--|rest=--sep,--" {
			t.Fatalf("--sep \"--\" 无分隔符验证失败: code=%d out=%q err=%s", code, out, errOut)
		}
	})
}
