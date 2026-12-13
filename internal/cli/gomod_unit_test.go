package cli

import (
	"dado/internal/irbuild"
	"dado/internal/loader"
	"path/filepath"
	"strings"
	"testing"
)

func TestGoModParserAndSemverUnit(t *testing.T) {
	// 1. 词法化解析：支持 require(、require\t(、单行括号块、引号路径、带 // 的字符串
	src := `module "example.com/my mod"

go 1.22

require(
	example.com/a v1.0.0
	"example.com/b" v2.0.0 // indirect
)
require	( example.com/c v0.1.0 )
require ( example.com/d v0.2.0 ) // indirect

replace (
	example.com/a => "./dir with space/a#1!x"
	example.com/b v2.0.0 => example.com/b2 v2.1.0
)
replace ( example.com/c => "../c dir" )
`
	pm, err := parseGoModText(src)
	if err != nil {
		t.Fatalf("parseGoModText 意外失败: %v", err)
	}
	if pm.GoVersion != "1.22" {
		t.Fatalf("期望 GoVersion=1.22，实际 %q", pm.GoVersion)
	}
	if len(pm.Requires) != 4 {
		t.Fatalf("期望 4 条 require，实际 %+v", pm.Requires)
	}
	if pm.Requires[1].Module != "example.com/b" || !pm.Requires[1].Indirect {
		t.Fatalf("require[1] 不符: %+v", pm.Requires[1])
	}
	if pm.Requires[2].Module != "example.com/c" || pm.Requires[2].Indirect {
		t.Fatalf("require[2] 不符: %+v", pm.Requires[2])
	}
	if pm.Requires[3].Module != "example.com/d" || !pm.Requires[3].Indirect {
		t.Fatalf("require[3] 不符: %+v", pm.Requires[3])
	}
	if len(pm.Replaces) != 3 || pm.Replaces[0].NewPath != "./dir with space/a#1!x" || pm.Replaces[1].NewVer != "v2.1.0" || pm.Replaces[2].NewPath != "../c dir" {
		t.Fatalf("replaces 解析不符: %+v", pm.Replaces)
	}

	// 2. 损坏语法必须报错
	badCases := []string{
		"module x\nrequire (\n\texample.com/a v1.0.0\n",
		"module x\nrequire example.com/a\n",
		"module x\nreplace example.com/a\n",
		"module x\n)\n",
		"module x\nrequire \"unclosed v1.0.0\n",
	}
	for _, bad := range badCases {
		if _, err := parseGoModText(bad); err == nil {
			t.Fatalf("期望损坏 go.mod 报错，但成功解析:\n%s", bad)
		}
	}

	// 3. 严格 SemVer 预发布段比较（含 "-1" 非数字段、大整数无溢出）
	if compareSemver("v1.0.0-1", "v1.0.0--1") >= 0 {
		t.Fatalf("SemVer 要求纯数字预发布段 '1' < 非数字段 '-1'")
	}
	if compareSemver("v1.0.0-alpha.2", "v1.0.0-alpha.10") >= 0 {
		t.Fatalf("SemVer 要求 alpha.2 < alpha.10")
	}
	if compareSemver("v1.0.0-999999999999999999999999999", "v1.0.0-1000000000000000000000000000") >= 0 {
		t.Fatalf("超大数字预发布段比较应无溢出")
	}
	if compareSemver("v1.0.0-rc.1", "v1.0.0") >= 0 {
		t.Fatalf("预发布版本应小于正式版本")
	}

	// 4. 合并检查：非 PkgMain 的远程 replace 同样禁止；PkgMain 重复冲突 replace 报错；特殊路径正确加引号
	if _, err := mergeGoModSources([]GoModSource{{
		pkgID: "dep:lib_x",
		parsed: parsedGoMod{
			Replaces: []goModReplace{{OldPath: "example.com/a", NewPath: "example.com/b", NewVer: "v1.2.3"}},
		},
	}}); err == nil || !strings.Contains(err.Error(), "DEP_LOCAL_REPLACE_FORBIDDEN") {
		t.Fatalf("期望拒绝外部依赖的远程 replace，实际 err=%v", err)
	}
	if _, err := mergeGoModSources([]GoModSource{{
		pkgID: loader.PkgMain,
		parsed: parsedGoMod{
			Replaces: []goModReplace{
				{OldPath: "example.com/a", NewPath: "example.com/b", NewVer: "v1.0.0"},
				{OldPath: "example.com/a", NewPath: "example.com/c", NewVer: "v2.0.0"},
			},
		},
	}}); err == nil || !strings.Contains(err.Error(), "GOMOD_REPLACE_CONFLICT") {
		t.Fatalf("期望拦截 PkgMain 冲突 replace，实际 err=%v", err)
	}
	outMod, err := mergeGoModSources([]GoModSource{{
		pkgID: loader.PkgMain,
		parsed: parsedGoMod{
			Replaces: []goModReplace{{OldPath: "example.com/a", NewPath: "/tmp/my #dir!1/mod"}},
		},
	}})
	if err != nil || !strings.Contains(outMod, `"/tmp/my #dir!1/mod"`) {
		t.Fatalf("期望对含空格与 #! 的 replace 路径正确加引号，err=%v out=\n%s", err, outMod)
	}

	// 5. sameOrAncestorPath 修复 "..foo" 子目录误判
	root := filepath.Join(t.TempDir(), "proj")
	if !sameOrAncestorPath(root, filepath.Join(root, "..foo")) {
		t.Fatalf("期望 sameOrAncestorPath(%s, %s/..foo) 为 true", root, root)
	}
	if sameOrAncestorPath(filepath.Join(root, "sub"), root) {
		t.Fatalf("期望子目录不是父目录的祖先")
	}

	// 6. MangleBridgePkg 全小写单射，杜绝大小写碰撞
	s1 := irbuild.MangleBridgePkg("dep:Foo")
	s2 := irbuild.MangleBridgePkg("dep:foo")
	if s1 == s2 || strings.ToLower(s1) != s1 || strings.ToLower(s2) != s2 {
		t.Fatalf("MangleBridgePkg 必须全小写且单射无大小写碰撞: %q vs %q", s1, s2)
	}
}
