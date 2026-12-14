package irbuild

import (
	"dado/internal/ast"
	"dado/internal/checker"
	"dado/internal/loader"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func makeTempBridgeProject(t *testing.T, files map[string]string) string {
	t.Helper()
	dir := t.TempDir()
	for rel, content := range files {
		full := filepath.Join(dir, filepath.FromSlash(rel))
		if err := os.MkdirAll(filepath.Dir(full), 0o755); err != nil {
			t.Fatalf("mkdir %s: %v", full, err)
		}
		if err := os.WriteFile(full, []byte(content), 0o644); err != nil {
			t.Fatalf("write %s: %v", full, err)
		}
	}
	return dir
}

// TestBridgeSchema_CrossAreaSealedSecondLineOfDefense 验证 P1-1：
// 同包先处理合法同领域桥接 a.ok(a.Wrap) 后，绝不能因 namedSet / bridgeHelperMap 缓存短路放行跨领域非法桥接 b.steal(a.Wrap)。
func TestBridgeSchema_CrossAreaSealedSecondLineOfDefense(t *testing.T) {
	dir := makeTempBridgeProject(t, map[string]string{
		"dado.dado": `data dado.manifest "sealed_defense"
dado.Manifest {
  name: "sealed_defense",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map {
    "go": map {
      "a.allow": "AAllow",
      "b.steal": "BSteal",
      "a.allow_enum": "AAllowEnum",
      "b.steal_enum": "BStealEnum",
    },
  },
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}`,
		"src/a/secret.dado": `sealed type a.Secret "领域 a 秘密" { token: str }`,
		"src/a/wrap.dado":   `type a.Wrap "包装秘密" { sec: a.Secret }`,
		"src/a/wrap_enum.dado": `type a.WrapEnum "枚举包装秘密" enum {
  Empty,
  Hold(a.Secret),
}`,
		"src/a/allow.dado":      `bridge a.allow "合法同域" in (w: a.Wrap) out int`,
		"src/b/steal.dado":      `bridge b.steal "非法跨域" in (w: a.Wrap) out int`,
		"src/a/allow_enum.dado": `bridge a.allow_enum "合法同域枚举" in (e: a.WrapEnum) out int`,
		"src/b/steal_enum.dado": `bridge b.steal_enum "非法跨域枚举" in (e: a.WrapEnum) out int`,
		"src/demo/main.dado": `app demo.main "入口" in () out int {
  let w = a.Wrap { sec: a.Secret { token: "k" } }
  let _ = a.allow(w)
  b.steal(w)
}`,
		"host/go/host.go": "package hostpkg\n",
	})

	prog, loadErrs := loader.LoadProject(dir)
	if len(loadErrs) > 0 {
		t.Fatalf("load failed: %v", loadErrs)
	}
	res := checker.Check(prog)

	// 1) BuildPkgBridgeSchema 必须直接拦截 b.steal（不被先处理的 a.allow 短路）
	if _, err := BuildPkgBridgeSchema(prog, res, loader.PkgMain); err == nil || !strings.Contains(err.Error(), "[BRIDGE_SEALED_FORBIDDEN]") {
		t.Fatalf("BuildPkgBridgeSchema 应报 [BRIDGE_SEALED_FORBIDDEN]，实际 err=%v", err)
	}

	// 2) irbuild.Build 同样必须拦截
	if _, err := Build(prog, res, "demo.main"); err == nil || !strings.Contains(err.Error(), "[BRIDGE_SEALED_FORBIDDEN]") {
		t.Fatalf("irbuild.Build 应报 [BRIDGE_SEALED_FORBIDDEN]，实际 err=%v", err)
	}

	// 3) BuildPkgBridgeSchemaBestEffort 应跳过非法桥接，同时保留同包合法桥接 a.allow / a.allow_enum（P2-3）
	best := BuildPkgBridgeSchemaBestEffort(prog, res, loader.PkgMain)
	if best == nil {
		t.Fatalf("BuildPkgBridgeSchemaBestEffort 不应返回 nil")
	}
	okUID := ast.UnitID{PackageID: loader.PkgMain, FullName: "a.allow"}
	stealUID := ast.UnitID{PackageID: loader.PkgMain, FullName: "b.steal"}
	if info := RenderBridgeFindInfo(best, okUID); !strings.Contains(info, "func AAllow(") {
		t.Fatalf("合法桥接 a.allow 不应被同包非法桥接牵连丢弃，实际 info=%q", info)
	}
	if info := RenderBridgeFindInfo(best, stealUID); info != "" {
		t.Fatalf("非法桥接 b.steal 不应出现在 best-effort schema 中，实际 info=%q", info)
	}

	// 4) 直接验证 buildBridgeConv 在 bridgeHelperMap 已被 a.allow / a.allow_enum 预填充缓存时，对 b.steal / b.steal_enum 仍拦截
	b := newBuilder(prog, res)
	aOkU := prog.ByID[okUID]
	bStealU := prog.ByID[stealUID]
	aOkEnumU := prog.ByID[ast.UnitID{PackageID: loader.PkgMain, FullName: "a.allow_enum"}]
	bStealEnumU := prog.ByID[ast.UnitID{PackageID: loader.PkgMain, FullName: "b.steal_enum"}]

	// 先让 a.ok 与 a.ok_enum 填充 bridgeHelperMap 缓存
	b.buildBridgeConv(&bridgeConvCtx{
		bridgeU:      aOkU,
		pkgAlias:     "bg_main",
		schema:       best,
		validatedUID: make(map[ast.UnitID]bool),
	}, res.UnitSigs[okUID].Params[0].Type)
	if b.buildErr != nil {
		t.Fatalf("合法同领域 a.ok 不应报错: %v", b.buildErr)
	}
	b.buildBridgeConv(&bridgeConvCtx{
		bridgeU:      aOkEnumU,
		pkgAlias:     "bg_main",
		schema:       best,
		validatedUID: make(map[ast.UnitID]bool),
	}, res.UnitSigs[aOkEnumU.ID()].Params[0].Type)
	if b.buildErr != nil {
		t.Fatalf("合法同领域 a.ok_enum 不应报错: %v", b.buildErr)
	}

	// 现在 bridgeHelperMap 已经缓存了 a.Wrap 和 a.WrapEnum，b.steal 仍必须报错
	b.buildBridgeConv(&bridgeConvCtx{
		bridgeU:      bStealU,
		pkgAlias:     "bg_main",
		schema:       best,
		validatedUID: make(map[ast.UnitID]bool),
	}, res.UnitSigs[stealUID].Params[0].Type)
	if b.buildErr == nil || !strings.Contains(b.buildErr.Error(), "[BRIDGE_SEALED_FORBIDDEN]") {
		t.Fatalf("bridgeHelperMap 命中缓存时 b.steal 仍应报 [BRIDGE_SEALED_FORBIDDEN]，实际 err=%v", b.buildErr)
	}

	// 同理校验 Enum 缓存命中
	b.buildErr = nil
	b.buildBridgeConv(&bridgeConvCtx{
		bridgeU:      bStealEnumU,
		pkgAlias:     "bg_main",
		schema:       best,
		validatedUID: make(map[ast.UnitID]bool),
	}, res.UnitSigs[bStealEnumU.ID()].Params[0].Type)
	if b.buildErr == nil || !strings.Contains(b.buildErr.Error(), "[BRIDGE_SEALED_FORBIDDEN]") {
		t.Fatalf("bridgeHelperMap 命中缓存时 b.steal_enum 仍应报 [BRIDGE_SEALED_FORBIDDEN]，实际 err=%v", b.buildErr)
	}
}

// TestBridgeSchema_GenericEnumMarkerAndFindParamEscape 验证 P2-2 与 P2-3：
// 1) 泛型枚举接口标记方法绑定类型参数 isEither(*L, *R)；
// 2) RenderBridgeFindInfo 对 ctx 及 Go 关键字形参追加 _ 展示。
func TestBridgeSchema_GenericEnumMarkerAndFindParamEscape(t *testing.T) {
	dir := makeTempBridgeProject(t, map[string]string{
		"dado.dado": `data dado.manifest "gen_enum_kw"
dado.Manifest {
  name: "gen_enum_kw",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map {
    "go": map {
      "api.choose": "Choose",
    },
  },
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}`,
		"src/api/either.dado": `type api.Either[L, R] "二选一" enum {
  Left(L),
  Right(R),
}`,
		"src/api/choose.dado": `bridge api.choose "带关键字形参与泛型枚举"
  in (ctx: int, range: str, select: bool)
  out api.Either[int, str]`,
		"host/go/api.go": "package apihost\n",
	})

	prog, loadErrs := loader.LoadProject(dir)
	if len(loadErrs) > 0 {
		t.Fatalf("load failed: %v", loadErrs)
	}
	res := checker.Check(prog)
	if len(res.Diagnostics) > 0 {
		t.Fatalf("check failed: %v", res.Diagnostics)
	}

	sc, err := BuildPkgBridgeSchema(prog, res, loader.PkgMain)
	if err != nil {
		t.Fatalf("BuildPkgBridgeSchema failed: %v", err)
	}
	gen := RenderPkgBridgeGenGo(sc, "apihost")
	for _, want := range []string{
		"type Either[L any, R any] interface {\n\tisEither(*L, *R)\n}",
		"func (EitherLeft[L, R]) isEither(*L, *R) {}",
		"func (EitherRight[L, R]) isEither(*L, *R) {}",
	} {
		if !strings.Contains(gen, want) {
			t.Fatalf("dado_bridge_gen.go 缺少 %q:\n%s", want, gen)
		}
	}

	info := RenderBridgeFindInfo(sc, ast.UnitID{PackageID: loader.PkgMain, FullName: "api.choose"})
	wantSig := "func Choose(ctx context.Context, ctx_ int64, range_ string, select_ bool) Either[int64, string]"
	if !strings.Contains(info, wantSig) {
		t.Fatalf("RenderBridgeFindInfo 未正确转义 ctx/Go 关键字形参:\nwant: %s\ngot:\n%s", wantSig, info)
	}
}
