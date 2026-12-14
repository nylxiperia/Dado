package cli_test

import (
	"encoding/json"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
)

func writeFilesAt(t *testing.T, root string, files map[string]string) {
	t.Helper()
	for rel, content := range files {
		full := filepath.Join(root, filepath.FromSlash(rel))
		if err := os.MkdirAll(filepath.Dir(full), 0755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(full, []byte(content), 0644); err != nil {
			t.Fatal(err)
		}
	}
}

func runGit(t *testing.T, dir string, args ...string) string {
	t.Helper()
	cmd := exec.Command("git", args...)
	cmd.Dir = dir
	out, err := cmd.CombinedOutput()
	if err != nil {
		t.Fatalf("git %v 失败: %v\n%s", args, err, string(out))
	}
	return strings.TrimSpace(string(out))
}

func TestM7MultiProjectDepsLockfileAndLinters(t *testing.T) {
	t.Run("UnitID_Isolation_OnDemandConflict_Aliases_Sealed_Defaults_ErrorPrefix_FindBadges", func(t *testing.T) {
		ws := t.TempDir()
		libADir := filepath.Join(ws, "lib_a")
		libBDir := filepath.Join(ws, "lib_b")
		mainDir := filepath.Join(ws, "main_app")

		// 两个独立外部依赖 lib_a 与 lib_b 均定义同名 util.Id（各自挂不同 defaults 排序）、util.pad、util.Err
		writeFilesAt(t, libADir, map[string]string{
			"src/util/id.dado": `type util.Id "A 库的 ID" {
  raw: int,
}
defaults {
  core.Ord: util.id_ord,
}`,
			"src/util/id_ord.dado": `data util.id_ord "A 库升序"
core.Ord[util.Id] {
  cmp: fn(a: util.Id, b: util.Id) -> int {
    if a.raw < b.raw { -1 } else if a.raw > b.raw { 1 } else { 0 }
  },
}`,
			"src/util/pad.dado":           `pack util.pad "A 库填充" in (s: str) out str { "A:" + s }`,
			"src/util/conflict_only.dado": `pack util.conflict_only "未设别名的冲突符号" in () out int { 1 }`,
			"src/util/err.dado":           `type util.Err "A 库领域错误" enum { Bad }`,
			"src/util/fail_it.dado":       `pack util.fail_it "返回 A 库领域错误" in () out int ! util.Err { err(util.Err.Bad) }`,
			"src/sec/token.dado":          `sealed type sec.Token "A 库封存令牌" { secret: str }`,
			"src/sec/make.dado":           `pack sec.make "构造封存令牌" in (s: str) out sec.Token { sec.Token { secret: s } }`,
			"src/util/internal_test.dado": `test util.internal_test "外部依赖内部测试，应被 dado find 隐藏" {
  assert.eq(actual: util.pad("x"), expect: "A:x")
}`,
		})

		writeFilesAt(t, libBDir, map[string]string{
			"src/util/id.dado": `type util.Id "B 库的 ID" {
  raw: int,
}
defaults {
  core.Ord: util.id_ord,
}`,
			"src/util/id_ord.dado": `data util.id_ord "B 库降序"
core.Ord[util.Id] {
  cmp: fn(a: util.Id, b: util.Id) -> int {
    if a.raw > b.raw { -1 } else if a.raw < b.raw { 1 } else { 0 }
  },
}`,
			"src/util/pad.dado":           `pack util.pad "B 库填充" in (s: str) out str { "B:" + s }`,
			"src/util/conflict_only.dado": `pack util.conflict_only "未设别名的冲突符号" in () out int { 2 }`,
		})

		// 1. 按需冲突：主项目未引用 util.pad / util.conflict_only 时，双库和平共处，check 直接通过
		writeFilesAt(t, mainDir, map[string]string{
			"dado.dado": `data dado.manifest "主项目清单"
dado.Manifest {
  name: "main_app",
  version: "0.1.0",
  deps: map {
    "lib_a": "path:../lib_a",
    "lib_b": "path:../lib_b",
  },
  aliases: map {
    "a.Id":       "lib_a::util.Id",
    "b.Id":       "lib_b::util.Id",
    "a.pad":      "lib_a::util.pad",
    "b.pad":      "lib_b::util.pad",
    "a.fail_it":  "lib_a::util.fail_it",
    "my.Token":   "lib_a::sec.Token",
    "my.make_tk": "lib_a::sec.make",
  },
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}`,
			"src/m/wrap_err.dado": `pack m.wrap_err "跨库领域错误经 ? 装入 core.Fail 携带 <dep>:: 前缀"
  in  ()
  out int!
{
  let n = a.fail_it()?
  ok(n)
}`,
			"src/m/use_test.dado": `test m.use_test "双库同名类型隔离、独立 defaults、aliases 与跨库错误前缀" {
  assert.eq(actual: a.pad("hi"), expect: "A:hi")
  assert.eq(actual: b.pad("hi"), expect: "B:hi")

  // lib_a.util.Id 走升序 defaults；lib_b.util.Id 走降序 defaults，绝不串台
  let sa = list.sort(list { a.Id { raw: 3 }, a.Id { raw: 1 }, a.Id { raw: 2 } })
  assert.eq(actual: list.at(items: sa, at: 0).raw, expect: 1)
  assert.eq(actual: list.at(items: sa, at: 2).raw, expect: 3)

  let sb = list.sort(list { b.Id { raw: 3 }, b.Id { raw: 1 }, b.Id { raw: 2 } })
  assert.eq(actual: list.at(items: sb, at: 0).raw, expect: 3)
  assert.eq(actual: list.at(items: sb, at: 2).raw, expect: 1)

  // 跨库领域错误经 ? 装入 core.Fail 带 lib_a:: 前缀
  let res = m.wrap_err()
  assert.is_err(result: res, code: "lib_a::util.Err.Bad")

  // 经 alias 可持有 sealed type 值，但不破坏封存边界
  let _tk: my.Token = my.make_tk("s3cr3t")
}`,
		})

		code, out, errOut := runCLI("--dir", mainDir, "test")
		if code != 0 {
			t.Fatalf("m.use_test 应通过，实际:\n%s\n%s", out, errOut)
		}

		// dado find 标注 [dep:lib_a] / [alias: a.pad] / [冲突]，且隐藏外部依赖内部 test
		code, out, _ = runCLI("--dir", mainDir, "find", "util.")
		if code != 0 {
			t.Fatalf("dado find 失败:\n%s", out)
		}
		if !strings.Contains(out, "[dep:lib_a]") || !strings.Contains(out, "[alias: a.pad]") {
			t.Fatalf("dado find 应标注 [dep:lib_a] 与 [alias: a.pad]，实际:\n%s", out)
		}
		if !strings.Contains(out, "[冲突]") {
			t.Fatalf("dado find 应对未消歧的 util.conflict_only 标注 [冲突]，实际:\n%s", out)
		}
		if strings.Contains(out, "internal_test") {
			t.Fatalf("dado find 应隐藏外部依赖内部 test，实际:\n%s", out)
		}

		// 反例 1：把 a.Id 当作 b.Id 传入（同名 util.Id 不同 PackageID 绝不判为同一类型）
		badTypeDir := filepath.Join(ws, "bad_type_id")
		writeFilesAt(t, badTypeDir, map[string]string{
			"dado.dado": `data dado.manifest "跨库同名类型隔离反例"
dado.Manifest {
  name: "bad_type_id",
  version: "0.1.0",
  deps: map { "lib_a": "path:../lib_a", "lib_b": "path:../lib_b" },
  aliases: map { "a.Id": "lib_a::util.Id", "b.Id": "lib_b::util.Id" },
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}`,
			"src/m/bad.dado": `pack m.bad "试图混用两库同名 util.Id" in (x: a.Id) out b.Id { x }`,
		})
		code, _, errOut = runCLI("--dir", badTypeDir, "check")
		if code == 0 || !strings.Contains(errOut, "TYPE_MISMATCH") {
			t.Fatalf("混用两库同名 util.Id 应报 TYPE_MISMATCH，实际 code=%d:\n%s", code, errOut)
		}

		// 反例 2：直接引用未消歧的冲突符号 util.conflict_only -> [AMBIGUOUS_SYMBOL] 且点名 lib_a, lib_b
		ambigDir := filepath.Join(ws, "bad_ambig")
		writeFilesAt(t, ambigDir, map[string]string{
			"dado.dado": `data dado.manifest "按需冲突反例"
dado.Manifest {
  name: "bad_ambig",
  version: "0.1.0",
  deps: map { "lib_a": "path:../lib_a", "lib_b": "path:../lib_b" },
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}`,
			"src/m/bad.dado": `pack m.bad "未消歧冲突引用" in () out int { util.conflict_only() }`,
		})
		code, _, errOut = runCLI("--dir", ambigDir, "check")
		if code == 0 || !strings.Contains(errOut, "[AMBIGUOUS_SYMBOL]") || !strings.Contains(errOut, "lib_a") || !strings.Contains(errOut, "lib_b") {
			t.Fatalf("未消歧冲突应报 [AMBIGUOUS_SYMBOL] 并列出 lib_a, lib_b，实际 code=%d:\n%s", code, errOut)
		}

		// 反例 3：aliases 绝不改变 sealed type 归属 (PackageID, Area)
		sealedDir := filepath.Join(ws, "bad_sealed_alias")
		writeFilesAt(t, sealedDir, map[string]string{
			"dado.dado": `data dado.manifest "别名不破 sealed 反例"
dado.Manifest {
  name: "bad_sealed_alias",
  version: "0.1.0",
  deps: map { "lib_a": "path:../lib_a" },
  aliases: map { "sec.AliasTok": "lib_a::sec.Token" },
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}`,
			"src/sec/hack.dado": `pack sec.hack "试图通过同领域别名拆封外部 sealed type" in (t: sec.AliasTok) out str { t.secret }`,
		})
		code, _, errOut = runCLI("--dir", sealedDir, "check")
		if code == 0 || !strings.Contains(errOut, "[SEALED_ACCESS]") {
			t.Fatalf("通过 aliases 越库拆封 sealed type 应报 [SEALED_ACCESS]，实际 code=%d:\n%s", code, errOut)
		}
	})

	t.Run("Lockfile_NoDepsNoLock_AutoLockProtection_And_Frozen", func(t *testing.T) {
		ws := t.TempDir()

		// 1. 无外部 deps 时绝不生成 dado.lock.dado
		noDepDir := filepath.Join(ws, "no_dep")
		writeFilesAt(t, noDepDir, map[string]string{
			"dado.dado": `data dado.manifest "无外部依赖"
dado.Manifest {
  name: "no_dep",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}`,
			"src/a/one.dado": `pack a.one "简单包" in () out int { 1 }`,
		})
		code, _, errOut := runCLI("--dir", noDepDir, "check")
		if code != 0 {
			t.Fatalf("no_dep check 失败:\n%s", errOut)
		}
		if _, err := os.Stat(filepath.Join(noDepDir, "dado.lock.dado")); !os.IsNotExist(err) {
			t.Fatalf("无外部 deps 时绝不应生成 dado.lock.dado")
		}

		// 2. 初始只有 lib_a，dado check 生成 dado.lock.dado 锁定 util.pad -> lib_a::util.pad
		libADir := filepath.Join(ws, "lib_a")
		libBDir := filepath.Join(ws, "lib_b")
		appDir := filepath.Join(ws, "app_proj")
		writeFilesAt(t, libADir, map[string]string{
			"src/util/pad.dado": `pack util.pad "A" in (s: str) out str { "A:" + s }`,
		})
		writeFilesAt(t, libBDir, map[string]string{
			"src/util/pad.dado":  `pack util.pad "B" in (s: str) out str { "B:" + s }`,
			"src/extra/one.dado": `pack extra.one "B 独有" in () out int { 1 }`,
		})
		writeFilesAt(t, appDir, map[string]string{
			"dado.dado": `data dado.manifest "初始仅依赖 lib_a"
dado.Manifest {
  name: "app_proj",
  version: "0.1.0",
  deps: map { "lib_a": "path:../lib_a" },
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}`,
			"src/m/use_test.dado": `test m.use_test "既有代码直接调用 util.pad" {
  assert.eq(actual: util.pad("ok"), expect: "A:ok")
}`,
		})

		// --frozen 在缺少锁文件时直接报错且不写盘
		code, _, errOut = runCLI("--dir", appDir, "check", "--frozen")
		if code == 0 || !strings.Contains(errOut, "[LOCKFILE_MISSING]") {
			t.Fatalf("缺少锁文件时 --frozen 应报 [LOCKFILE_MISSING]，实际 code=%d:\n%s", code, errOut)
		}

		// 正常 dado check 自动生成 dado.lock.dado
		code, _, errOut = runCLI("--dir", appDir, "check")
		if code != 0 {
			t.Fatalf("app_proj 首次 check 失败:\n%s", errOut)
		}
		lockBytes, err := os.ReadFile(filepath.Join(appDir, "dado.lock.dado"))
		if err != nil {
			t.Fatalf("期望自动生成 dado.lock.dado: %v", err)
		}
		if !strings.Contains(string(lockBytes), `"util.pad": "lib_a::util.pad"`) {
			t.Fatalf("dado.lock.dado 应锁定 util.pad -> lib_a::util.pad，实际:\n%s", string(lockBytes))
		}

		// 锁文件一致时 --frozen 绿灯通过
		code, _, errOut = runCLI("--dir", appDir, "check", "--frozen")
		if code != 0 {
			t.Fatalf("锁文件一致时 --frozen 应通过，实际:\n%s", errOut)
		}

		// 未来新增带同名 util.pad 的 lib_b：
		// - --frozen 应报错 [LOCKFILE_OUTDATED] 且不改写锁文件
		// - 正常 check 借助锁文件保护老代码 util.pad 不报错，且 test 依然跑 lib_a 的 A:ok！
		writeFilesAt(t, appDir, map[string]string{
			"dado.dado": `data dado.manifest "新增 lib_b"
dado.Manifest {
  name: "app_proj",
  version: "0.1.0",
  deps: map { "lib_a": "path:../lib_a", "lib_b": "path:../lib_b" },
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}`,
		})
		code, _, errOut = runCLI("--dir", appDir, "check", "--frozen")
		if code == 0 || !strings.Contains(errOut, "[LOCKFILE_OUTDATED]") {
			t.Fatalf("新增依赖后 --frozen 应报 [LOCKFILE_OUTDATED]，实际 code=%d:\n%s", code, errOut)
		}
		code, out, errOut := runCLI("--dir", appDir, "check")
		if code != 0 {
			t.Fatalf("借助 dado.lock.dado 锁定表，新增含同名包的 lib_b 不应破坏既有 util.pad 引用，实际:\n%s\n%s", out, errOut)
		}
		code, out, errOut = runCLI("--dir", appDir, "test")
		if code != 0 {
			t.Fatalf("新增 lib_b 后既有测试应仍解析到 lib_a::util.pad，实际:\n%s\n%s", out, errOut)
		}
	})

	t.Run("GitDep_DiamondDedup_VersionConflict_And_Cycle", func(t *testing.T) {
		ws := t.TempDir()
		repoDir := filepath.Join(ws, "shared_repo")
		writeFilesAt(t, repoDir, map[string]string{
			"src/shared/tag.dado": `type shared.Tag "菱形共享类型" { label: str }`,
			"src/shared/ver.dado": `pack shared.ver "共享版本" in () out str { "v1" }`,
		})
		runGit(t, repoDir, "init")
		runGit(t, repoDir, "config", "user.email", "test@dado.local")
		runGit(t, repoDir, "config", "user.name", "Dado Test")
		runGit(t, repoDir, "add", ".")
		runGit(t, repoDir, "commit", "-m", "v1")
		shaV1 := runGit(t, repoDir, "rev-parse", "HEAD")
		runGit(t, repoDir, "tag", "v1")

		writeFilesAt(t, repoDir, map[string]string{
			"src/shared/ver.dado": `pack shared.ver "共享版本" in () out str { "v2" }`,
		})
		runGit(t, repoDir, "add", ".")
		runGit(t, repoDir, "commit", "-m", "v2")
		runGit(t, repoDir, "tag", "v2")

		repoURL := "file://" + filepath.ToSlash(repoDir)
		if !strings.HasPrefix(repoURL, "file:///") {
			repoURL = "file:///" + filepath.ToSlash(repoDir)
		}

		// 1. 菱形依赖合并：main -> (dep_a, dep_b) -> shared@v1，两处 shared.Tag 合并为同一 PackageID
		depADir := filepath.Join(ws, "dep_a")
		depBDir := filepath.Join(ws, "dep_b")
		diaMain := filepath.Join(ws, "dia_main")
		writeFilesAt(t, depADir, map[string]string{
			"dado.dado": fmt.Sprintf(`data dado.manifest "dep_a"
dado.Manifest {
  name: "dep_a",
  version: "0.1.0",
  deps: map { "shared": "git:%s@v1" },
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}`, repoURL),
			"src/da/make.dado": `pack da.make "构造共享 Tag" in () out shared.Tag { shared.Tag { label: shared.ver() } }`,
		})
		writeFilesAt(t, depBDir, map[string]string{
			"dado.dado": fmt.Sprintf(`data dado.manifest "dep_b"
dado.Manifest {
  name: "dep_b",
  version: "0.1.0",
  deps: map { "shared": "git:%s@v1" },
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}`, repoURL),
			"src/db/read.dado": `pack db.read "读取共享 Tag" in (t: shared.Tag) out str { t.label }`,
		})
		writeFilesAt(t, diaMain, map[string]string{
			"dado.dado": `data dado.manifest "菱形主项目"
dado.Manifest {
  name: "dia_main",
  version: "0.1.0",
  deps: map { "dep_a": "path:../dep_a", "dep_b": "path:../dep_b" },
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}`,
			"src/m/dia_test.dado": `test m.dia_test "验证菱形 git 依赖合并与类型同一性" {
  let t = da.make()
  assert.eq(actual: db.read(t), expect: "v1")
}`,
		})

		code, out, errOut := runCLI("--dir", diaMain, "check")
		if code != 0 {
			t.Fatalf("菱形 git 依赖 check 应通过，实际:\n%s\n%s", out, errOut)
		}
		lockBytes, err := os.ReadFile(filepath.Join(diaMain, "dado.lock.dado"))
		if err != nil {
			t.Fatalf("期望生成 dado.lock.dado: %v", err)
		}
		if !strings.Contains(string(lockBytes), shaV1) {
			t.Fatalf("dado.lock.dado 应记录精确 git commit SHA %s，实际:\n%s", shaV1, string(lockBytes))
		}
		code, out, errOut = runCLI("--dir", diaMain, "test")
		if code != 0 {
			t.Fatalf("菱形 git 依赖 test 应通过，实际:\n%s\n%s", out, errOut)
		}
		code, _, errOut = runCLI("--dir", diaMain, "check", "--frozen")
		if code != 0 {
			t.Fatalf("菱形 git 依赖 --frozen 应通过，实际:\n%s", errOut)
		}

		// 2. 菱形版本冲突：dep_b2 依赖 shared@v2 -> [DEP_VERSION_CONFLICT]
		depB2Dir := filepath.Join(ws, "dep_b2")
		conflictMain := filepath.Join(ws, "conflict_main")
		writeFilesAt(t, depB2Dir, map[string]string{
			"dado.dado": fmt.Sprintf(`data dado.manifest "dep_b2"
dado.Manifest {
  name: "dep_b2",
  version: "0.1.0",
  deps: map { "shared": "git:%s@v2" },
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}`, repoURL),
			"src/db/read.dado": `pack db.read "v2" in () out str { shared.ver() }`,
		})
		writeFilesAt(t, conflictMain, map[string]string{
			"dado.dado": `data dado.manifest "版本冲突主项目"
dado.Manifest {
  name: "conflict_main",
  version: "0.1.0",
  deps: map { "dep_a": "path:../dep_a", "dep_b2": "path:../dep_b2" },
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}`,
			"src/m/ok.dado": `pack m.ok "占位" in () out int { 0 }`,
		})
		code, _, errOut = runCLI("--dir", conflictMain, "check")
		if code == 0 || !strings.Contains(errOut, "[DEP_VERSION_CONFLICT]") {
			t.Fatalf("菱形版本冲突应报 [DEP_VERSION_CONFLICT]，实际 code=%d:\n%s", code, errOut)
		}

		// 3. 包级循环依赖：cyc_x -> cyc_y -> cyc_x -> [DEP_CYCLE]
		cycX := filepath.Join(ws, "cyc_x")
		cycY := filepath.Join(ws, "cyc_y")
		cycMain := filepath.Join(ws, "cyc_main")
		writeFilesAt(t, cycX, map[string]string{
			"dado.dado": `data dado.manifest "cyc_x"
dado.Manifest {
  name: "cyc_x",
  version: "0.1.0",
  deps: map { "cyc_y": "path:../cyc_y" },
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}`,
			"src/x/a.dado": `pack x.a "x" in () out int { 1 }`,
		})
		writeFilesAt(t, cycY, map[string]string{
			"dado.dado": `data dado.manifest "cyc_y"
dado.Manifest {
  name: "cyc_y",
  version: "0.1.0",
  deps: map { "cyc_x": "path:../cyc_x" },
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}`,
			"src/y/b.dado": `pack y.b "y" in () out int { 2 }`,
		})
		writeFilesAt(t, cycMain, map[string]string{
			"dado.dado": `data dado.manifest "cyc_main"
dado.Manifest {
  name: "cyc_main",
  version: "0.1.0",
  deps: map { "cyc_x": "path:../cyc_x" },
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}`,
			"src/m/ok.dado": `pack m.ok "占位" in () out int { 0 }`,
		})
		code, _, errOut = runCLI("--dir", cycMain, "check")
		if code == 0 || !strings.Contains(errOut, "[DEP_CYCLE]") {
			t.Fatalf("包级循环依赖应报 [DEP_CYCLE]，实际 code=%d:\n%s", code, errOut)
		}
	})

	t.Run("Layer2_PureDadoLinters_MaxLines_Impure_Crash_Timeout", func(t *testing.T) {
		ws := t.TempDir()
		extDep := filepath.Join(ws, "ext_long_dep")
		// 外部依赖里放一个很长的包：验证第 2 层质检包只扫 PkgMain，不扫外部依赖
		longBody := "pack ext.long \"外部长包\" in () out int {\n" + strings.Repeat("  let _ = 1\n", 25) + "  0\n}\n"
		writeFilesAt(t, extDep, map[string]string{
			"src/ext/long.dado": longBody,
		})

		// 1. Warn 模式：超过 warn=5 未超过 error=30 -> 打印 Warn 且退出码 0；同时验证 --data / --json 输出
		mainWarn := filepath.Join(ws, "lint_warn")
		main12Lines := "pack m.mid \"12行包\" in () out int {\n" + strings.Repeat("  let _ = 1\n", 9) + "  0\n}\n"
		longTest := "test m.big_test \"长测试默认被 lint.max_lines 跳过\" {\n" + strings.Repeat("  assert.true(true)\n", 25) + "}\n"
		writeFilesAt(t, mainWarn, map[string]string{
			"dado.dado": `data dado.manifest "质检 Warn 验收"
dado.Manifest {
  name: "lint_warn",
  version: "0.1.0",
  deps: map { "ext": "path:../ext_long_dep" },
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list { "lint.max_lines" },
  linter_config: map {
    "lint.max_lines": map { "warn": "5", "error": "20" },
  },
}`,
			"src/m/mid.dado":      main12Lines,
			"src/m/big_test.dado": longTest,
		})
		code, out, errOut := runCLI("--dir", mainWarn, "check")
		if code != 0 || !strings.Contains(errOut, "[Warn/MAX_LINES]") || strings.Contains(errOut, "ext.long") || strings.Contains(errOut, "m.big_test") {
			t.Fatalf("Warn 应返回退出码 0、仅告警 m.mid 且跳过 ext.long 与 m.big_test，实际 code=%d\nout:\n%s\nerr:\n%s", code, out, errOut)
		}
		// --json 与 --data 结构化输出包含 lint_issues
		code, jsonOut, _ := runCLI("--dir", mainWarn, "check", "--json")
		if code != 0 {
			t.Fatalf("check --json Warn 应返回 0，实际:\n%s", jsonOut)
		}
		var payload struct {
			OK         bool `json:"ok"`
			LintIssues []struct {
				Severity string `json:"severity"`
				Code     string `json:"code"`
			} `json:"lint_issues"`
		}
		if err := json.Unmarshal([]byte(jsonOut), &payload); err != nil || !payload.OK || len(payload.LintIssues) != 1 || payload.LintIssues[0].Severity != "Warn" {
			t.Fatalf("check --json lint_issues 不符合预期: %v\n%s", err, jsonOut)
		}
		code, dataOut, _ := runCLI("--dir", mainWarn, "check", "--data")
		if code != 0 || !strings.Contains(dataOut, "lint_issues:") || !strings.Contains(dataOut, "MAX_LINES") {
			t.Fatalf("check --data 应含 lint_issues，实际:\n%s", dataOut)
		}

		// 2. Error 模式：error=8 时 12 行包触发 [Error/MAX_LINES] 且退出码非 0
		mainErr := filepath.Join(ws, "lint_err")
		writeFilesAt(t, mainErr, map[string]string{
			"dado.dado": `data dado.manifest "质检 Error 验收"
dado.Manifest {
  name: "lint_err",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list { "lint.max_lines" },
  linter_config: map {
    "lint.max_lines": map { "warn": "5", "error": "8" },
  },
}`,
			"src/m/mid.dado": main12Lines,
		})
		code, _, errOut = runCLI("--dir", mainErr, "check")
		if code == 0 || !strings.Contains(errOut, "[Error/MAX_LINES]") {
			t.Fatalf("超过 error 上限应返回非 0 并打印 [Error/MAX_LINES]，实际 code=%d:\n%s", code, errOut)
		}

		// 3. 不纯质检包被静态拦截：[LINTER_IMPURE]
		impureDir := filepath.Join(ws, "lint_impure")
		writeFilesAt(t, impureDir, map[string]string{
			"dado.dado": `data dado.manifest "非纯质检包反例"
dado.Manifest {
  name: "lint_impure",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list { "my.bad_lint" },
  linter_config: map[str, map[str, str]] {},
}`,
			"src/my/bad_lint.dado": `pack my.bad_lint "含外部副作用的非法质检包"
  in  (unit: dado.UnitInfo, cfg: map[str, str])
  out list[dado.LintIssue]
{
  let _ = sys.clock_now()
  list[dado.LintIssue] {}
}`,
		})
		code, _, errOut = runCLI("--dir", impureDir, "check")
		if code == 0 || !strings.Contains(errOut, "[LINTER_IMPURE]") {
			t.Fatalf("非纯质检包应报 [LINTER_IMPURE]，实际 code=%d:\n%s", code, errOut)
		}

		// 4. 质检包硬中止崩溃隔离：[LINTER_CRASH]
		crashDir := filepath.Join(ws, "lint_crash")
		writeFilesAt(t, crashDir, map[string]string{
			"dado.dado": `data dado.manifest "质检包崩溃隔离验收"
dado.Manifest {
  name: "lint_crash",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list { "my.crash_lint" },
  linter_config: map[str, map[str, str]] {},
}`,
			"src/my/crash_lint.dado": `pack my.crash_lint "故意触发 list.at 越界硬中止"
  in  (unit: dado.UnitInfo, cfg: map[str, str])
  out list[dado.LintIssue]
{
  let _ = list.at(items: list { 1 }, at: 99)
  list[dado.LintIssue] {}
}`,
		})
		code, _, errOut = runCLI("--dir", crashDir, "check")
		if code == 0 || !strings.Contains(errOut, "[LINTER_CRASH]") {
			t.Fatalf("质检包硬中止应被隔离为 [LINTER_CRASH]，实际 code=%d:\n%s", code, errOut)
		}

		// 5. 质检包死循环超时隔离：[LINTER_CRASH]
		timeoutDir := filepath.Join(ws, "lint_timeout")
		writeFilesAt(t, timeoutDir, map[string]string{
			"dado.dado": `data dado.manifest "质检包死循环超时隔离验收"
dado.Manifest {
  name: "lint_timeout",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list { "my.spin_lint" },
  linter_config: map[str, map[str, str]] {},
}`,
			"src/my/spin_lint.dado": `pack my.spin_lint "故意死循环"
  in  (unit: dado.UnitInfo, cfg: map[str, str])
  out list[dado.LintIssue]
{
  while true {
  }
  list[dado.LintIssue] {}
}`,
		})
		t.Setenv("DADO_LINTER_TIMEOUT_MS", "150")
		code, _, errOut = runCLI("--dir", timeoutDir, "check")
		if code == 0 || !strings.Contains(errOut, "[LINTER_CRASH]") || !strings.Contains(errOut, "超时") {
			t.Fatalf("死循环质检包应触发超时隔离 [LINTER_CRASH]，实际 code=%d:\n%s", code, errOut)
		}
	})
}

func TestM7AuditFixes(t *testing.T) {
	t.Run("P1-1_Git参数注入拦截", func(t *testing.T) {
		cases := []struct {
			name string
			spec string
		}{
			{"URL以短横线开头", "git:--upload-pack=evil@main"},
			{"Ref以短横线开头", "git:file:///tmp/repo@--option"},
		}
		for _, tc := range cases {
			t.Run(tc.name, func(t *testing.T) {
				dir := t.TempDir()
				writeFilesAt(t, dir, map[string]string{
					"dado.dado": fmt.Sprintf(`data dado.manifest "测试"
dado.Manifest {
  name: "bad_git",
  version: "0.1.0",
  deps: map { "evil": %q },
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}`, tc.spec),
					"src/a/one.dado": `pack a.one "简单" in () out int { 1 }`,
				})
				code, _, errOut := runCLI("--dir", dir, "check")
				if code == 0 || !strings.Contains(errOut, "[INVALID_DEP_SPEC]") {
					t.Fatalf("期望拦截 %s 报 [INVALID_DEP_SPEC]，实际 code=%d:\n%s", tc.spec, code, errOut)
				}
			})
		}
	})

	t.Run("P1-2_外部依赖test不触发冲突也不被主项目解析", func(t *testing.T) {
		ws := t.TempDir()
		libA := filepath.Join(ws, "lib_a")
		libB := filepath.Join(ws, "lib_b")
		appDir := filepath.Join(ws, "app")
		writeFilesAt(t, libA, map[string]string{
			"src/util/ping.dado": `pack util.ping "正式包" in () out int { 42 }`,
		})
		writeFilesAt(t, libB, map[string]string{
			"src/util/ping.dado":      `test util.ping "外部库内部测试不应参与解析" { assert.true(true) }`,
			"src/util/only_test.dado": `test util.only_test "外部库独有测试" { assert.true(true) }`,
		})
		writeFilesAt(t, appDir, map[string]string{
			"dado.dado": `data dado.manifest "主项目"
dado.Manifest {
  name: "app",
  version: "0.1.0",
  deps: map { "lib_a": "path:../lib_a", "lib_b": "path:../lib_b" },
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}`,
			"src/m/ok_test.dado": `test m.ok_test "直接调用 util.ping 不应与 lib_b 的 test 冲突" {
  assert.eq(actual: util.ping(), expect: 42)
}`,
		})
		code, _, errOut := runCLI("--dir", appDir, "test")
		if code != 0 {
			t.Fatalf("lib_b 内部 test 不应与 lib_a 正式包冲突，实际失败:\n%s", errOut)
		}

		// 尝试引用仅在 lib_b 中作为 test 存在的 util.only_test，应报未定义
		writeFilesAt(t, appDir, map[string]string{
			"src/m/bad.dado": `pack m.bad "试图引用外部 test" in () out () { util.only_test() }`,
		})
		code, _, errOut = runCLI("--dir", appDir, "check")
		if code == 0 || !strings.Contains(errOut, "[UNKNOWN_SYMBOL]") {
			t.Fatalf("外部依赖内部 test 不可被主项目解析，期望 [UNKNOWN_SYMBOL]，实际 code=%d:\n%s", code, errOut)
		}
	})

	t.Run("P1-3_Bridge门口安检核对PackageID", func(t *testing.T) {
		cases := []struct {
			name     string
			files    map[string]string
			wantCode string
		}{
			{
				name: "RecordVal跨库伪造",
				files: map[string]string{
					"dado.dado": `data dado.manifest "测试"
dado.Manifest {
  name: "g",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map { "go": map { "b.evil": "go.test.wrong_pkg_record" } },
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}`,
					"src/b/item.dado": `type b.Item "本地记录" { v: int }`,
					"src/b/evil.dado": `bridge b.evil "伪造跨库记录" in () out b.Item`,
					"src/b/t_test.dado": `test b.t_test "验证" {
  let _ = b.evil()
}`,
				},
				wantCode: "[BRIDGE_CONTRACT_VIOLATION]",
			},
			{
				name: "EnumVal跨库伪造",
				files: map[string]string{
					"dado.dado": `data dado.manifest "测试"
dado.Manifest {
  name: "g",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map { "go": map { "b.evil": "go.test.wrong_pkg_enum" } },
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}`,
					"src/b/state.dado": `type b.State "本地枚举" enum { Ok, Fail }`,
					"src/b/evil.dado":  `bridge b.evil "伪造跨库枚举" in () out b.State`,
					"src/b/t_test.dado": `test b.t_test "验证" {
  let _ = b.evil()
}`,
				},
				wantCode: "[BRIDGE_CONTRACT_VIOLATION]",
			},
			{
				name: "HandleVal跨库伪造",
				files: map[string]string{
					"dado.dado": `data dado.manifest "测试"
dado.Manifest {
  name: "g",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map { "go": map { "b.evil": "go.test.wrong_pkg_handle" } },
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}`,
					"src/b/my_handle.dado": `sealed type b.MyHandle "自定义句柄" {}`,
					"src/b/evil.dado":      `bridge b.evil "伪造跨库句柄" in () out b.MyHandle`,
					"src/b/t_test.dado": `test b.t_test "验证" {
  let _ = b.evil()
}`,
				},
				wantCode: "[BRIDGE_INVALID_HANDLE]",
			},
		}
		for _, tc := range cases {
			t.Run(tc.name, func(t *testing.T) {
				root := makeTempProject(t, tc.files)
				code, out, errOut := runCLI("--dir", root, "test")
				combined := out + errOut
				if code == 0 || !strings.Contains(combined, tc.wantCode) {
					t.Fatalf("期望拦截跨库伪造报 %s，实际 code=%d:\n%s", tc.wantCode, code, combined)
				}
			})
		}
	})

	t.Run("P1-4_无限递归Linter安全隔离为LINTER_CRASH", func(t *testing.T) {
		dir := t.TempDir()
		writeFilesAt(t, dir, map[string]string{
			"dado.dado": `data dado.manifest "递归质检隔离"
dado.Manifest {
  name: "rec_lint",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list { "my.rec_lint" },
  linter_config: map[str, map[str, str]] {},
}`,
			"src/my/dive.dado": `pack my.dive "无限递归辅助包"
  in  (n: int)
  out int
{
  my.dive(n + 1)
}`,
			"src/my/rec_lint.dado": `pack my.rec_lint "触发无限递归"
  in  (unit: dado.UnitInfo, cfg: map[str, str])
  out list[dado.LintIssue]
{
  let _ = my.dive(0)
  list[dado.LintIssue] {}
}`,
		})
		code, _, errOut := runCLI("--dir", dir, "check")
		if code == 0 || !strings.Contains(errOut, "[LINTER_CRASH]") || !strings.Contains(errOut, "[STACK_OVERFLOW]") {
			t.Fatalf("无限递归 linter 应被隔离为 [LINTER_CRASH] + [STACK_OVERFLOW]，实际 code=%d:\n%s", code, errOut)
		}
	})

	t.Run("P2-5_全删deps后清理或拒绝残留dado_lock_dado", func(t *testing.T) {
		ws := t.TempDir()
		libA := filepath.Join(ws, "lib_a")
		appDir := filepath.Join(ws, "app")
		writeFilesAt(t, libA, map[string]string{
			"src/util/one.dado": `pack util.one "A" in () out int { 1 }`,
		})
		writeFilesAt(t, appDir, map[string]string{
			"dado.dado": `data dado.manifest "有依赖"
dado.Manifest {
  name: "app",
  version: "0.1.0",
  deps: map { "lib_a": "path:../lib_a" },
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}`,
			"src/m/use.dado": `pack m.use "使用依赖" in () out int { util.one() }`,
		})
		if code, _, errOut := runCLI("--dir", appDir, "check"); code != 0 {
			t.Fatalf("首次 check 失败:\n%s", errOut)
		}
		lockPath := filepath.Join(appDir, "dado.lock.dado")
		if _, err := os.Stat(lockPath); err != nil {
			t.Fatalf("期望生成 dado.lock.dado: %v", err)
		}

		// 删除全部 deps，改用本地代码
		writeFilesAt(t, appDir, map[string]string{
			"dado.dado": `data dado.manifest "清空依赖"
dado.Manifest {
  name: "app",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}`,
			"src/m/use.dado": `pack m.use "不再依赖外部" in () out int { 2 }`,
		})

		// --frozen 应报 [LOCKFILE_OUTDATED] 且不删除锁文件
		code, _, errOut := runCLI("--dir", appDir, "check", "--frozen")
		if code == 0 || !strings.Contains(errOut, "[LOCKFILE_OUTDATED]") {
			t.Fatalf("全删 deps 后残留锁文件在 --frozen 下应报 [LOCKFILE_OUTDATED]，实际 code=%d:\n%s", code, errOut)
		}
		if _, err := os.Stat(lockPath); err != nil {
			t.Fatalf("--frozen 不应删除锁文件: %v", err)
		}

		// 非 --frozen 正常 check 自动清理残留 dado.lock.dado
		code, _, errOut = runCLI("--dir", appDir, "check")
		if code != 0 {
			t.Fatalf("清空 deps 后正常 check 应通过，实际:\n%s", errOut)
		}
		if _, err := os.Stat(lockPath); !os.IsNotExist(err) {
			t.Fatalf("清空 deps 后正常 check 应自动删除残留 dado.lock.dado")
		}
	})

	t.Run("P2-1与P3_FnType跨库CanonicalKey与跨库TYPE_MISMATCH带前缀", func(t *testing.T) {
		ws := t.TempDir()
		libA := filepath.Join(ws, "lib_a")
		libB := filepath.Join(ws, "lib_b")
		appDir := filepath.Join(ws, "app")
		writeFilesAt(t, libA, map[string]string{
			"src/util/id.dado": `type util.Id "A的ID" { v: int }`,
		})
		writeFilesAt(t, libB, map[string]string{
			"src/util/id.dado": `type util.Id "B的ID" { v: int }`,
		})
		writeFilesAt(t, appDir, map[string]string{
			"dado.dado": `data dado.manifest "跨库类型报错带前缀"
dado.Manifest {
  name: "app",
  version: "0.1.0",
  deps: map { "lib_a": "path:../lib_a", "lib_b": "path:../lib_b" },
  aliases: map {
    "a.Id": "lib_a::util.Id",
    "b.Id": "lib_b::util.Id",
  },
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}`,
			"src/box/wrap.dado": `type box.Wrap[T] "泛型容器" { f: T }`,
			"src/m/bad.dado": `pack m.bad "跨库同名类型混用"
  in  (x: a.Id, fa: box.Wrap[fn(a.Id) -> int])
  out b.Id
{
  let _: box.Wrap[fn(b.Id) -> int] = fa
  x
}`,
		})
		code, _, errOut := runCLI("--dir", appDir, "check")
		if code == 0 {
			t.Fatalf("跨库同名类型混用应报 TYPE_MISMATCH")
		}
		if !strings.Contains(errOut, "lib_a::util.Id") || !strings.Contains(errOut, "lib_b::util.Id") {
			t.Fatalf("跨库 TYPE_MISMATCH 应带 lib_a::util.Id 与 lib_b::util.Id 前缀，实际:\n%s", errOut)
		}
	})

	t.Run("P2-4_Git缓存目录上游分支前进后自动更新到最新提交", func(t *testing.T) {
		if _, err := exec.LookPath("git"); err != nil {
			t.Skip("环境未安装 git，跳过")
		}
		ws := t.TempDir()
		repoDir := filepath.Join(ws, "git_branch_lib")
		writeFilesAt(t, repoDir, map[string]string{
			"src/g/ver.dado": `pack g.ver "v1" in () out int { 1 }`,
		})
		runGit(t, repoDir, "init")
		runGit(t, repoDir, "config", "user.email", "test@dado.dev")
		runGit(t, repoDir, "config", "user.name", "Dado Tester")
		runGit(t, repoDir, "add", ".")
		runGit(t, repoDir, "commit", "-m", "v1")
		branchName := strings.TrimSpace(runGit(t, repoDir, "rev-parse", "--abbrev-ref", "HEAD"))
		sha1 := strings.TrimSpace(runGit(t, repoDir, "rev-parse", "HEAD"))

		appDir := filepath.Join(ws, "app")
		repoURL := "file://" + filepath.ToSlash(repoDir)
		writeFilesAt(t, appDir, map[string]string{
			"dado.dado": fmt.Sprintf(`data dado.manifest "追踪远程分支"
dado.Manifest {
  name: "app",
  version: "0.1.0",
  deps: map { "glib": "git:%s@%s" },
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}`, repoURL, branchName),
			"src/m/v_test.dado": `test m.v_test "验证 v1" { assert.eq(actual: g.ver(), expect: 1) }`,
		})
		if code, _, errOut := runCLI("--dir", appDir, "test"); code != 0 {
			t.Fatalf("v1 test 失败:\n%s", errOut)
		}

		// 上游同一分支推进新提交 v2
		writeFilesAt(t, repoDir, map[string]string{
			"src/g/ver.dado": `pack g.ver "v2" in () out int { 2 }`,
		})
		runGit(t, repoDir, "add", ".")
		runGit(t, repoDir, "commit", "-m", "v2")
		sha2 := strings.TrimSpace(runGit(t, repoDir, "rev-parse", "HEAD"))
		if sha1 == sha2 {
			t.Fatalf("期望新提交哈希不同")
		}

		writeFilesAt(t, appDir, map[string]string{
			"src/m/v_test.dado": `test m.v_test "验证 v2" { assert.eq(actual: g.ver(), expect: 2) }`,
		})
		if code, _, errOut := runCLI("--dir", appDir, "test"); code != 0 {
			t.Fatalf("缓存目录在分支推进后应自动检出 origin/%s 最新提交，实际失败:\n%s", branchName, errOut)
		}
		if code, _, errOut := runCLI("--dir", appDir, "check"); code != 0 {
			t.Fatalf("v2 check 失败:\n%s", errOut)
		}
		lockBytes, _ := os.ReadFile(filepath.Join(appDir, "dado.lock.dado"))
		if !strings.Contains(string(lockBytes), sha2) {
			t.Fatalf("dado.lock.dado 应更新为新 commit %s，实际:\n%s", sha2, string(lockBytes))
		}
	})

	t.Run("P2-3与P3_旧deps目录不覆盖传递依赖与歧义泛型不重复报错", func(t *testing.T) {
		ws := t.TempDir()
		sharedV1 := filepath.Join(ws, "shared_v1")
		midDir := filepath.Join(ws, "mid")
		appDir := filepath.Join(ws, "app_conflict")
		writeFilesAt(t, sharedV1, map[string]string{
			"src/s/val.dado": `pack s.val "v1" in () out int { 1 }`,
		})
		writeFilesAt(t, midDir, map[string]string{
			"dado.dado": `data dado.manifest "中间库"
dado.Manifest {
  name: "mid",
  version: "0.1.0",
  deps: map { "shared": "path:../shared_v1" },
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}`,
			"src/mid/get.dado": `pack mid.get "调用 shared" in () out int { s.val() }`,
		})
		writeFilesAt(t, appDir, map[string]string{
			"dado.dado": `data dado.manifest "主项目"
dado.Manifest {
  name: "app_conflict",
  version: "0.1.0",
  deps: map { "mid": "path:../mid" },
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}`,
			"deps/shared/src/s/val.dado": `pack s.val "不同源同名本地目录" in () out int { 2 }`,
			"src/m/use.dado":             `pack m.use "使用" in () out int { mid.get() }`,
		})
		code, _, errOut := runCLI("--dir", appDir, "check")
		if code == 0 || !strings.Contains(errOut, "[DEP_VERSION_CONFLICT]") {
			t.Fatalf("旧 deps/shared 与传递依赖 shared 不同源时应报 [DEP_VERSION_CONFLICT]，实际 code=%d:\n%s", code, errOut)
		}

		// 歧义泛型包引用只报 1 条 [AMBIGUOUS_SYMBOL]
		ambDir := filepath.Join(ws, "amb_generic")
		lib1 := filepath.Join(ws, "g1")
		lib2 := filepath.Join(ws, "g2")
		writeFilesAt(t, lib1, map[string]string{
			"src/u/id.dado": `pack u.id[T] "g1" in (x: T) out T { x }`,
		})
		writeFilesAt(t, lib2, map[string]string{
			"src/u/id.dado": `pack u.id[T] "g2" in (x: T) out T { x }`,
		})
		writeFilesAt(t, ambDir, map[string]string{
			"dado.dado": `data dado.manifest "歧义泛型"
dado.Manifest {
  name: "amb_generic",
  version: "0.1.0",
  deps: map { "g1": "path:../g1", "g2": "path:../g2" },
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}`,
			"src/m/use.dado": `pack m.use "显式泛型歧义调用" in () out int {
  let f = u.id[int]
  f(1)
}`,
		})
		code, _, errOut = runCLI("--dir", ambDir, "check")
		if code == 0 {
			t.Fatalf("期望报 [AMBIGUOUS_SYMBOL]")
		}
		if cnt := strings.Count(errOut, "[AMBIGUOUS_SYMBOL]"); cnt != 1 {
			t.Fatalf("歧义泛型引用应只报 1 次 [AMBIGUOUS_SYMBOL]，实际报了 %d 次:\n%s", cnt, errOut)
		}
	})
}
