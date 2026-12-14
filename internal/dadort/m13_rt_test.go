package dadort_test

import (
	rt "dado/internal/dadort/rt"
	"dado/internal/runtime"
	"fmt"
	"strings"
	"testing"
)

// TestM13_ErrTraceTruncationParity 验证解释器与原生 ErrTrace 64 帧截断（前 32 + 后 32 + Dropped）完全一致。
func TestM13_ErrTraceTruncationParity(t *testing.T) {
	var rtTr *rt.ErrTrace
	var interpTr *runtime.ErrTrace

	for i := 1; i <= 80; i++ {
		fNative := rt.ErrFrame{
			File: "src/demo/chain.dado",
			Line: i,
			Unit: fmt.Sprintf("demo.step_%d", i),
			Call: fmt.Sprintf("demo.step_%d(...)", i-1),
		}
		fInterp := runtime.ErrFrame{
			File: fNative.File,
			Line: fNative.Line,
			Unit: fNative.Unit,
			Call: fNative.Call,
		}
		rtTr = rt.AppendErrTrace(rtTr, fNative)
		interpTr = runtime.AppendErrTrace(interpTr, fInterp)
	}

	if len(rtTr.Frames) != 64 || rtTr.Dropped != 16 {
		t.Fatalf("原生截断错误: len=%d dropped=%d", len(rtTr.Frames), rtTr.Dropped)
	}
	if len(interpTr.Frames) != 64 || interpTr.Dropped != 16 {
		t.Fatalf("解释器截断错误: len=%d dropped=%d", len(interpTr.Frames), interpTr.Dropped)
	}
	// 验证前 32 帧为 1..32，后 32 帧为 49..80
	if rtTr.Frames[0].Line != 1 || rtTr.Frames[31].Line != 32 || rtTr.Frames[32].Line != 49 || rtTr.Frames[63].Line != 80 {
		t.Fatalf("前 32 + 后 32 帧边界不符: [0]=%d [31]=%d [32]=%d [63]=%d",
			rtTr.Frames[0].Line, rtTr.Frames[31].Line, rtTr.Frames[32].Line, rtTr.Frames[63].Line)
	}

	sNative := rt.FormatErrTrace(rtTr)
	sInterp := runtime.FormatErrTrace(interpTr)
	if sNative != sInterp {
		t.Fatalf("解释器与原生 FormatErrTrace 输出不一致:\n--- interp ---\n%s\n--- native ---\n%s", sInterp, sNative)
	}
	if !strings.Contains(sNative, "... (省略中间 16 帧) ...") {
		t.Fatalf("截断提示缺失:\n%s", sNative)
	}
	if !strings.Contains(sNative, "32. src/demo/chain.dado:32") || !strings.Contains(sNative, "49. src/demo/chain.dado:49") || !strings.Contains(sNative, "80. src/demo/chain.dado:80") {
		t.Fatalf("截断序号不准确:\n%s", sNative)
	}

	// 验证 == 与 DadoHash 忽略 trace
	r1 := rt.Err[int64, string]("boom")
	r2 := rt.ErrWithTrace[int64, string]("boom", rtTr)
	if !rt.Equal(r1, r2) {
		t.Fatalf("Res == 必须忽略隐藏 trace")
	}
	if r1.DadoHash() != r2.DadoHash() {
		t.Fatalf("Res DadoHash 必须忽略隐藏 trace")
	}
	if rt.Ok[int64, string](42).ErrTrace() != nil {
		t.Fatalf("ok 路径 trace 必须恒为 nil")
	}
}

func TestM13_AuditUnit_DadoErrCode_MapRes_CauseCap(t *testing.T) {
	// P0-4: 内置镜像类型 DadoErrCode()
	cases := []struct {
		v    any
		want string
	}{
		{rt.SendStatusSent{}, "sync.SendStatus.Sent"},
		{rt.SendStatusFull{}, "sync.SendStatus.Full"},
		{rt.SendStatusClosed{}, "sync.SendStatus.Closed"},
		{rt.RecvStatusVal[int64]{V: 7}, "sync.RecvStatus.Val"},
		{rt.RecvStatusEmpty[int64]{}, "sync.RecvStatus.Empty"},
		{rt.RecvStatusClosed[int64]{}, "sync.RecvStatus.Closed"},
		{rt.OpenModeRead{}, "fs.OpenMode.Read"},
		{rt.OpenModeWrite{}, "fs.OpenMode.Write"},
		{rt.OpenModeAppend{}, "fs.OpenMode.Append"},
		{rt.OpenModeReadWrite{}, "fs.OpenMode.ReadWrite"},
		{rt.ExecResult{F_exit_ucode: 1, F_stdout: "a", F_stderr: "b"}, "sys.ExecResult"},
		{rt.Bytes{Data: []byte{1, 2}}, "bytes.Bytes"},
	}
	for _, tc := range cases {
		cf := rt.WrapTryErr(tc.v)
		if cf.F_code != tc.want {
			t.Fatalf("WrapTryErr(%T) code=%q, want %q", tc.v, cf.F_code, tc.want)
		}
	}

	// P1-3: MapRes 保留隐藏 ErrTrace
	tr := rt.AppendErrTrace(nil, rt.ErrFrame{File: "src/a/b.dado", Line: 10, Unit: "a.b", Call: "a.leaf()"})
	rErr := rt.ErrWithTrace[int64, string]("bad", tr)
	mapped := rt.MapRes(rErr, func(x int64) int64 { return x + 1 }, func(s string) string { return "wrap:" + s })
	if mapped.IsOk() || mapped.UnwrapErr() != "wrap:bad" {
		t.Fatalf("MapRes 映射错误载荷异常: %+v", mapped)
	}
	if mapped.ErrTrace() != tr {
		t.Fatalf("MapRes 丢失原 Res 的 ErrTrace")
	}

	// P2-3: 64 层 cause 不截断，65 层 cause 输出明确截断提示（解释器与原生对齐）
	makeNativeChain := func(depth int) rt.CoreFail {
		cur := rt.MakeFail(fmt.Sprintf("E%d", depth), fmt.Sprintf("m%d", depth), rt.None[rt.CoreFail]())
		for i := depth - 1; i >= 1; i-- {
			cur = rt.MakeFail(fmt.Sprintf("E%d", i), fmt.Sprintf("m%d", i), rt.Some(cur))
		}
		return cur
	}
	s64 := rt.FormatTestTryErr(makeNativeChain(64), nil)
	if strings.Contains(s64, "更多 cause 链已截断") {
		t.Fatalf("64 层 cause 不应截断:\n%s", s64)
	}
	s65 := rt.FormatTestTryErr(makeNativeChain(65), nil)
	if !strings.Contains(s65, "... (更多 cause 链已截断)") {
		t.Fatalf("65 层 cause 应输出截断提示:\n%s", s65)
	}
}
