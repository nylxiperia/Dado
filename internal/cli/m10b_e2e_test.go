package cli_test

import (
	"encoding/json"
	"os"
	"path/filepath"
	stdruntime "runtime"
	"strings"
	"testing"
)

func TestM10bHostGoBridgesAndAutoNative(t *testing.T) {
	// 1. 项目自身 + 外部 path: 依赖均含 host/go/（同名 bridge.go 隔离不冲突），覆盖全部 ABI 类型 + 单文件零依赖运行
	t.Run("HostGo_FullABI_And_ExternalPathDep", func(t *testing.T) {
		base := t.TempDir()
		kvDir := filepath.Join(base, "kvlib")
		mainDir := filepath.Join(base, "app")

		writeFilesAt(t, kvDir, map[string]string{
			"dado.dado": `data dado.manifest "kvlib"
dado.Manifest {
  name: "kvlib",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map { "go": map { "kv.open": "Open", "kv.put_user": "PutUser", "kv.get_user": "GetUser", "kv.echo_bytes": "EchoBytes", "kv.sum_map": "SumMap" } },
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
			"src/kv/store.dado": `sealed type kv.Store "外部 Go 句柄：内存 KV 存储"
{
}
`,
			"src/kv/role.dado": `type kv.Role "用户角色枚举"
enum {
  Guest,
  Admin { level: int },
}
`,
			"src/kv/user.dado": `type kv.User "跨 dado_rt.Node 封送的用户记录"
{
  name: str,
  age: int,
  role: kv.Role,
}
`,
			"src/kv/open.dado": `bridge kv.open "打开一个新 KV 存储句柄"
  in (prefix: str)
  out kv.Store
`,
			"src/kv/put_user.dado": `bridge kv.put_user "将用户对象经 dado_rt.Node 写入存储"
  in (store: kv.Store, key: str, user: kv.User)
  out ()!
`,
			"src/kv/get_user.dado": `bridge kv.get_user "读取用户对象（返 Opt）"
  in (store: kv.Store, key: str)
  out kv.User?
`,
			"src/kv/echo_bytes.dado": `bridge kv.echo_bytes "透传 bytes.Bytes <-> []byte"
  in (raw: bytes.Bytes)
  out bytes.Bytes
`,
			"src/kv/sum_map.dado": `bridge kv.sum_map "原生直传 List 与 Map"
  in (keys: list[str], m: map[str, int])
  out int
`,
			"host/go/bridge.go": `package kvbridge

import (
	"context"
	"dado_gen/dado_rt"
	"sync"
)

type memStore struct {
	mu     sync.Mutex
	prefix string
	items  map[string]dado_rt.Node
}

func Open(_ context.Context, prefix string) *dado_rt.Handle {
	return dado_rt.NewHandle(DadoPackageID, "kv.Store", &memStore{
		prefix: prefix,
		items:  make(map[string]dado_rt.Node),
	})
}

func PutUser(_ context.Context, h *dado_rt.Handle, key string, user dado_rt.Node) dado_rt.Res[dado_rt.Unit, dado_rt.CoreFail] {
	st := h.Data.(*memStore)
	st.mu.Lock()
	defer st.mu.Unlock()
	// 在 Go 侧读取并微调 name 字段（加 prefix）验证 Node 结构可读可写
	fields := append([]dado_rt.NodeField(nil), user.Fields...)
	for i := range fields {
		if fields[i].Name == "name" && fields[i].Val.Kind == dado_rt.NodeStr {
			fields[i].Val = dado_rt.NodeStrVal(st.prefix + fields[i].Val.Str)
		}
	}
	st.items[key] = dado_rt.NodeRecordVal(user.TypeName, fields...)
	return dado_rt.Ok[dado_rt.Unit, dado_rt.CoreFail](dado_rt.Unit{})
}

func GetUser(_ context.Context, h *dado_rt.Handle, key string) dado_rt.Opt[dado_rt.Node] {
	st := h.Data.(*memStore)
	st.mu.Lock()
	defer st.mu.Unlock()
	nd, ok := st.items[key]
	if !ok {
		return dado_rt.None[dado_rt.Node]()
	}
	return dado_rt.Some(nd)
}

func EchoBytes(_ context.Context, raw []byte) []byte {
	out := append([]byte(nil), raw...)
	for i := range out {
		out[i] ^= 0x20
	}
	return out
}

func SumMap(_ context.Context, keys dado_rt.List[string], m dado_rt.Map[string, int64]) int64 {
	var sum int64
	for _, k := range keys.Elems() {
		if v := m.Get(k); v.IsSome() {
			sum += v.Unwrap()
		}
	}
	return sum
}
`,
		})

		writeFilesAt(t, mainDir, map[string]string{
			// 同时验证 §3.3 的 "ext.greet": map { "host": "go", "func": "Greet" } 清单格式
			"dado.dado": `data dado.manifest "main app"
dado.Manifest {
  name: "main-hostgo",
  version: "0.1.0",
  deps: map { "kvlib": "path:../kvlib" },
  aliases: map[str, str] {},
  bridges: map { "ext.greet": map { "host": "go", "func": "Greet" } },
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
			"src/ext/greet.dado": `bridge ext.greet "主项目自身 host/go/ 问候"
  in (name: str, count: int)
  out str
`,
			// 与 kvlib 同名 host/go/bridge.go，验证隔离复制无冲突
			"host/go/bridge.go": `package mainbridge

import (
	"context"
	"fmt"
)

func Greet(_ context.Context, name string, count int64) string {
	return fmt.Sprintf("hi:%s#%d", name, count)
}
`,
			"src/main/cli.dado": `app main.cli "全 ABI 混编入口"
  in ()
  out str!
{
  let st = kv.open("vip:")
  let hdbg = core.debug_str(st)
  let u = kv.User { name: "alice", age: 30, role: kv.Role.Admin { level: 9 } }
  kv.put_user(store: st, key: "u1", user: u)?
  let got = match kv.get_user(store: st, key: "u1") {
    some(let u2) => {
      let lv = match u2.role {
        .Admin { let level } => level,
        .Guest => 0,
      }
      f"{u2.name}/{u2.age}/{lv}"
    },
    none => "missing",
  }
  let miss = match kv.get_user(store: st, key: "none") {
    some(_) => "hit",
    none => "none",
  }
  let raw = bytes.from_str("abc")
  let echoed = bytes.to_str(kv.echo_bytes(raw))?
  let sum = kv.sum_map(keys: list { "a", "c" }, m: map { "a": 10, "b": 20, "c": 30 })
  let g = ext.greet(name: "dado", count: 2)
  ok(f"h={hdbg};u={got};miss={miss};bytes={echoed};sum={sum};g={g}")
}
`,
		})

		binName := "standalone_app"
		if stdruntime.GOOS == "windows" {
			binName += ".exe"
		}
		isolatedDir := t.TempDir()
		binPath := filepath.Join(isolatedDir, binName)
		code, bOut, bErr := runCLI("--dir", mainDir, "build", "-o", binPath)
		if code != 0 {
			t.Fatalf("dado build 失败: code=%d\nout:\n%s\nerr:\n%s", code, bOut, bErr)
		}

		// 在完全无关的空目录执行单文件二进制，验证零外部运行依赖
		nCode, nOut, nErr := runNativeBin(t, binPath, isolatedDir)
		want := `ok("h=<handle kv.Store>;u=vip:alice/30/9;miss=none;bytes=ABC;sum=40;g=hi:dado#2")`
		if nCode != 0 || strings.TrimSpace(nOut) != want {
			t.Fatalf("单文件二进制输出不符: code=%d err=%s\nwant: %s\ngot:  %s", nCode, nErr, want, strings.TrimSpace(nOut))
		}
	})

	// 2. 安全跳板验收：panic 捕获（T! -> BRIDGE_PANIC / 非 ! -> Abort）、非法 UTF-8、错误 Handle 标签、畸形 Node
	t.Run("Trampoline_Safety_Panic_UTF8_Handle_Contract", func(t *testing.T) {
		dir := t.TempDir()
		writeFilesAt(t, dir, map[string]string{
			"dado.dado": `data dado.manifest "safety"
dado.Manifest {
  name: "trampoline-safety",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map {
    "go": map {
      "sec.panic_res": "PanicRes",
      "sec.panic_raw": "PanicRaw",
      "sec.bad_utf8": "BadUTF8",
      "sec.bad_handle_pkg": "BadHandlePkg",
      "sec.bad_handle_nil": "BadHandleNil",
      "sec.bad_node": "BadNode",
    },
  },
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
			"src/sec/conn.dado": `sealed type sec.Conn "句柄" {}`,
			"src/sec/item.dado": `type sec.Item "结构" { id: int }`,
			"src/sec/panic_res.dado": `bridge sec.panic_res "T! 宿主 panic" in () out int!`,
			"src/sec/panic_raw.dado": `bridge sec.panic_raw "非 ! 宿主 panic" in () out int`,
			"src/sec/bad_utf8.dado": `bridge sec.bad_utf8 "返回非法 UTF-8" in () out str`,
			"src/sec/bad_handle_pkg.dado": `bridge sec.bad_handle_pkg "错误 PackageID 句柄" in () out sec.Conn`,
			"src/sec/bad_handle_nil.dado": `bridge sec.bad_handle_nil "空句柄" in () out sec.Conn`,
			"src/sec/bad_node.dado": `bridge sec.bad_node "畸形 Node" in () out sec.Item`,
			"host/go/evil.go": `package evil

import (
	"context"
	"dado_gen/dado_rt"
)

func PanicRes(_ context.Context) dado_rt.Res[int64, dado_rt.CoreFail] {
	panic("boom-res")
}

func PanicRaw(_ context.Context) int64 {
	panic("boom-raw")
}

func BadUTF8(_ context.Context) string {
	return string([]byte{0xff, 0xfe})
}

func BadHandlePkg(_ context.Context) *dado_rt.Handle {
	return dado_rt.NewHandle("dep:forged", "sec.Conn", nil)
}

func BadHandleNil(_ context.Context) *dado_rt.Handle {
	return nil
}

func BadNode(_ context.Context) dado_rt.Node {
	return dado_rt.NodeRecordVal("sec.Item", dado_rt.NodeField{Name: "id", Val: dado_rt.NodeStrVal("not-an-int")})
}
`,
			"src/main/cli.dado": `app main.cli "跳板安检验证"
  in (which: str)
  out str
{
  if which == "panic_res" {
    ret match sec.panic_res() {
      err(let f) => f"code={f.code};has_boom={str.contains(text: f.msg, sub: "boom-res")}",
      ok(_) => "unexpected",
    }
  }
  let res = task.scope(
    body: fn(g: task.Group) -> str! {
      let _ = g
      if which == "panic_raw" {
        let _ = sec.panic_raw()
      } else if which == "bad_utf8" {
        let _ = sec.bad_utf8()
      } else if which == "bad_handle_pkg" {
        let _ = sec.bad_handle_pkg()
      } else if which == "bad_handle_nil" {
        let _ = sec.bad_handle_nil()
      } else {
        let _ = sec.bad_node()
      }
      ok("unreachable")
    },
  )
  match res {
    err(let f) => f"{f.code}:{f.msg}",
    ok(let s) => s,
  }
}
`,
		})

		cases := []struct {
			which string
			want  string
		}{
			{"panic_res", "code=BRIDGE_PANIC;has_boom=true"},
			{"panic_raw", "[BRIDGE_PANIC]"},
			{"bad_utf8", "[BRIDGE_INVALID_UTF8]"},
			{"bad_handle_pkg", "[BRIDGE_INVALID_HANDLE]"},
			{"bad_handle_nil", "[BRIDGE_INVALID_HANDLE]"},
			{"bad_node", "[BRIDGE_CONTRACT_VIOLATION]"},
		}
		for _, tc := range cases {
			code, out, errOut := runCLI("--dir", dir, "run", "main.cli", "--which", tc.which)
			if code != 0 || !strings.Contains(out, tc.want) {
				t.Fatalf("安全跳板用例 %q 失败: code=%d want=%q out=%q err=%q", tc.which, code, tc.want, out, errOut)
			}
		}
	})

	// 3. 多依赖 host/go/go.mod Go MVS 合并 + 拒绝传递依赖本地 replace
	t.Run("GoMod_MVS_Merge_And_RejectTransitiveLocalReplace", func(t *testing.T) {
		base := t.TempDir()
		sharedModDir := filepath.Join(base, "shared_gomod")
		indModDir := filepath.Join(base, "ind_gomod")
		depADir := filepath.Join(base, "dep_a")
		depBDir := filepath.Join(base, "dep_b")
		mainDir := filepath.Join(base, "main")

		// 本地模拟第三方 Go 模块（仅通过主项目 host/go/go.mod 的 replace 离线解析）
		writeFilesAt(t, sharedModDir, map[string]string{
			"go.mod": "module example.com/shared\n\ngo 1.21\n",
			"shared.go": `package shared

func Tag() string { return "shared-v1.5" }
`,
		})
		writeFilesAt(t, indModDir, map[string]string{
			"go.mod": "module example.com/ind\n\ngo 1.21\n",
			"ind.go": `package ind

const OK = true
`,
		})

		writeFilesAt(t, depADir, map[string]string{
			"dado.dado": `data dado.manifest "dep_a"
dado.Manifest {
  name: "dep_a",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map { "go": map { "a.tag": "TagA" } },
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
			"src/a/tag.dado": `bridge a.tag "A" in () out str`,
			"host/go/go.mod": `module dep_a_host

go 1.21

require (
	example.com/shared v1.2.0
	example.com/ind v0.9.0 // indirect
)
`,
			"host/go/a.go": `package depahost

import (
	"context"
	"example.com/shared"
)

func TagA(_ context.Context) string { return "A:" + shared.Tag() }
`,
		})

		writeFilesAt(t, depBDir, map[string]string{
			"dado.dado": `data dado.manifest "dep_b"
dado.Manifest {
  name: "dep_b",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map { "go": map { "b.tag": "TagB" } },
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
			"src/b/tag.dado": `bridge b.tag "B" in () out str`,
			"host/go/go.mod": `module dep_b_host

go 1.22

require (
	example.com/shared v1.5.0
	example.com/ind v0.9.0
)
`,
			"host/go/b.go": `package depbhost

import (
	"context"
	"example.com/shared"
)

func TagB(_ context.Context) string { return "B:" + shared.Tag() }
`,
		})

		writeFilesAt(t, mainDir, map[string]string{
			"dado.dado": `data dado.manifest "main"
dado.Manifest {
  name: "mvs-main",
  version: "0.1.0",
  deps: map { "dep_a": "path:../dep_a", "dep_b": "path:../dep_b" },
  aliases: map[str, str] {},
  bridges: map { "go": map { "m.ping": "Ping" } },
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
			"src/m/ping.dado": `bridge m.ping "M" in () out str`,
			"host/go/go.mod": `module main_host

go 1.21

require example.com/shared v1.1.0

replace (
	example.com/shared => ../../../shared_gomod
	example.com/ind => ../../../ind_gomod
)
`,
			"host/go/m.go": `package mainhost

import "context"

func Ping(_ context.Context) string { return "M" }
`,
			"src/main/cli.dado": `app main.cli "MVS 合并测试"
  in ()
  out str
{
  f"{a.tag()}|{b.tag()}|{m.ping()}"
}
`,
		})

		keepDir := filepath.Join(base, "kept_mvs")
		binOut := filepath.Join(base, "mvs_app.exe")
		code, bOut, bErr := runCLI("--dir", mainDir, "build", "-o", binOut, "--keep-gen", keepDir)
		if code != 0 {
			t.Fatalf("MVS 合并构建失败: code=%d out=%s err=%s", code, bOut, bErr)
		}
		mergedMod, err := os.ReadFile(filepath.Join(keepDir, "go.mod"))
		if err != nil {
			t.Fatal(err)
		}
		modText := string(mergedMod)
		if !strings.Contains(modText, "go 1.22") {
			t.Fatalf("期望合并 go 版本取最大值 1.22，实际 go.mod:\n%s", modText)
		}
		if !strings.Contains(modText, "example.com/shared v1.5.0") {
			t.Fatalf("期望 MVS 选中最高版本 v1.5.0，实际 go.mod:\n%s", modText)
		}
		if strings.Contains(modText, "example.com/ind v0.9.0 // indirect") || !strings.Contains(modText, "example.com/ind v0.9.0\n") {
			t.Fatalf("期望 direct 覆盖 indirect，实际 go.mod:\n%s", modText)
		}
		nCode, nOut, nErr := runNativeBin(t, binOut, mainDir)
		if nCode != 0 || strings.TrimSpace(nOut) != "A:shared-v1.5|B:shared-v1.5|M" {
			t.Fatalf("MVS 编译程序运行不符: code=%d out=%q err=%q", nCode, nOut, nErr)
		}

		// 反例：传递依赖 host/go/go.mod 中出现本地 replace 必须直接拒绝
		if err := os.WriteFile(filepath.Join(depADir, "host", "go", "go.mod"), []byte(`module dep_a_host

go 1.21

require example.com/shared v1.2.0

replace example.com/shared => ../../shared_gomod
`), 0644); err != nil {
			t.Fatal(err)
		}
		code, _, bErr = runCLI("--dir", mainDir, "build", "-o", binOut)
		if code == 0 || !strings.Contains(bErr, "DEP_LOCAL_REPLACE_FORBIDDEN") {
			t.Fatalf("期望拒绝传递依赖本地 replace 并报 DEP_LOCAL_REPLACE_FORBIDDEN，实际 code=%d err=%s", code, bErr)
		}
	})

	// 4. dado run 缓存复用与失效 + dado test 自动切原生（前缀过滤 / --data / --json / 精准 file:line / assert.is_pure）
	t.Run("AutoSwitch_DadoRun_CacheReuse_And_DadoTest", func(t *testing.T) {
		dir := t.TempDir()
		writeFilesAt(t, dir, map[string]string{
			"dado.dado": `data dado.manifest "auto-native"
dado.Manifest {
  name: "auto-native",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map { "go": map { "ext.tag": "Tag" } },
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
			"src/ext/tag.dado": `bridge ext.tag "宿主标签" in () out str`,
			"src/ext/pure_add.dado": `pack ext.pure_add "纯计算" in (a: int, b: int) out int { a + b }`,
			"host/go/tag.go": `package taghost

import "context"

func Tag(_ context.Context) string { return "v1" }
`,
			"src/main/cli.dado": `app main.cli "自动切原生运行"
  in ()
  out str
{
  let args = sys.args()
  f"{ext.tag()}:{str.join(items: args, sep: ",")}"
}
`,
			"src/ext/pass_test.dado": `test ext.pass_test "原生桥接通过测试"
{
  assert.eq(actual: ext.tag(), expect: "v1")
  assert.eq(actual: list.len(sys.args()), expect: 0)
  assert.is_pure(ext.pure_add)
}
`,
			"src/ext/fail_test.dado": `test ext.fail_test "原生断言精准定位行号"
{
  let got = ext.tag()
  assert.eq(actual: got, expect: "expected-v2")
}
`,
			"src/ext/impure_test.dado": `test ext.impure_test "原生纯度断言红灯"
{
  assert.is_pure(ext.tag)
}
`,
		})

		// 1) dado run 自动编译缓存并透传 sys.args()
		code, out1, err1 := runCLI("--dir", dir, "run", "main.cli", "alpha", "beta")
		if code != 0 || strings.TrimSpace(out1) != "v1:alpha,beta" {
			t.Fatalf("首次 dado run 失败: code=%d out=%q err=%q", code, out1, err1)
		}
		// 检查缓存二进制已落盘并记录其 mtime
		cacheRoot := filepath.Join(dir, ".dado", "cache")
		var binPath string
		_ = filepath.WalkDir(cacheRoot, func(p string, d os.DirEntry, e error) error {
			if e == nil && !d.IsDir() && (d.Name() == "bin" || d.Name() == "bin.exe") {
				binPath = p
			}
			return nil
		})
		if binPath == "" {
			t.Fatalf("期望在 %s 下生成缓存二进制", cacheRoot)
		}
		fi1, err := os.Stat(binPath)
		if err != nil {
			t.Fatal(err)
		}

		// 2) 二次 dado run 命中缓存，mtime 保持不变
		code, out2, err2 := runCLI("--dir", dir, "run", "main.cli", "gamma")
		if code != 0 || strings.TrimSpace(out2) != "v1:gamma" {
			t.Fatalf("缓存命中 dado run 失败: code=%d out=%q err=%q", code, out2, err2)
		}
		fi2, err := os.Stat(binPath)
		if err != nil {
			t.Fatal(err)
		}
		if !fi1.ModTime().Equal(fi2.ModTime()) {
			t.Fatalf("期望二次 dado run 命中缓存不重编，mtime 变化: %v -> %v", fi1.ModTime(), fi2.ModTime())
		}

		// 3) dado test 前缀过滤 + 通过
		code, tOut, tErr := runCLI("--dir", dir, "test", "ext.pass")
		if code != 0 || !strings.Contains(tOut, "PASS ext.pass_test") || strings.Contains(tOut, "ext.fail_test") {
			t.Fatalf("原生 dado test 前缀过滤失败: code=%d out=%s err=%s", code, tOut, tErr)
		}

		// 4) dado test 失败精准定位用户文件行号 + actual/expect
		code, _, tErr = runCLI("--dir", dir, "test", "ext.fail_test")
		if code == 0 || !strings.Contains(tErr, "src/ext/fail_test.dado:4:") || !strings.Contains(tErr, `"v1"`) || !strings.Contains(tErr, `"expected-v2"`) {
			t.Fatalf("期望精准报告 src/ext/fail_test.dado:4 及 actual/expect，实际 code=%d err=%s", code, tErr)
		}

		// 5) dado test assert.is_pure 红灯拦截
		code, _, tErr = runCLI("--dir", dir, "test", "ext.impure_test")
		if code == 0 || !strings.Contains(tErr, "src/ext/impure_test.dado:3:") || !strings.Contains(tErr, "assert.is_pure") {
			t.Fatalf("期望 assert.is_pure 在原生测试中精准红灯，实际 code=%d err=%s", code, tErr)
		}

		// 6) dado test --data 与 --json 输出格式验证
		code, dOut, _ := runCLI("--dir", dir, "test", "ext.pass", "--data")
		if code != 0 || !strings.Contains(dOut, "ok: true") || !strings.Contains(dOut, "passed: 1") || !strings.Contains(dOut, "diagnostics: list {}") {
			t.Fatalf("原生 dado test --data 格式不符: code=%d out=%s", code, dOut)
		}
		code, jOut, _ := runCLI("--dir", dir, "test", "--json")
		if code == 0 {
			t.Fatalf("全跑含失败用例应返回非 0，实际 code=0 out=%s", jOut)
		}
		var jRes struct {
			OK      bool `json:"ok"`
			Passed  int  `json:"passed"`
			Failed  int  `json:"failed"`
			Total   int  `json:"total"`
			Results []struct {
				Name   string `json:"name"`
				Passed bool   `json:"passed"`
				Error  string `json:"error"`
			} `json:"results"`
		}
		if err := json.Unmarshal([]byte(jOut), &jRes); err != nil || jRes.OK || jRes.Passed != 1 || jRes.Failed != 2 || jRes.Total != 3 {
			t.Fatalf("原生 dado test --json 解析不符: err=%v parsed=%+v raw=%s", err, jRes, jOut)
		}

		// 7) 修改 host/go/ 源码后缓存自动失效并产出新结果
		if err := os.WriteFile(filepath.Join(dir, "host", "go", "tag.go"), []byte(`package taghost

import "context"

func Tag(_ context.Context) string { return "v2" }
`), 0644); err != nil {
			t.Fatal(err)
		}
		code, out3, err3 := runCLI("--dir", dir, "run", "main.cli", "delta")
		if code != 0 || strings.TrimSpace(out3) != "v2:delta" {
			t.Fatalf("修改 host/go/ 后期望自动失效重编输出 v2:delta，实际 code=%d out=%q err=%q", code, out3, err3)
		}
	})
}
