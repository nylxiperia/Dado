package compiler_go_test

import (
	"dado/internal/checker"
	"dado/internal/loader"
	"testing"
)

func TestCompilerGoSelfCheck(t *testing.T) {
	prog, errs := loader.LoadProject(".")
	if len(errs) > 0 {
		t.Fatalf("加载 compiler_go 失败: %v", errs)
	}
	res := checker.Check(prog)
	if len(res.Diagnostics) > 0 {
		for _, d := range res.Diagnostics {
			t.Errorf("%s", d)
		}
		t.FailNow()
	}
}
