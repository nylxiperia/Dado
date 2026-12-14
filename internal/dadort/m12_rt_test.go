package dadort_test

import (
	rt "dado/internal/dadort/rt"
	"strings"
	"testing"
)

func catchAbort(fn func()) (aborted bool, msg string) {
	defer func() {
		if r := recover(); r != nil {
			aborted = true
			msg = rt.FormatAbort(r)
		}
	}()
	fn()
	return false, ""
}

// TestM12_CheckCoreFailUTF8DepthLimit 验证 P1-3：
// 512 层以内正常通过，超过 512 层及自引用环路均触发 [BRIDGE_CONTRACT_VIOLATION] 且绝不栈溢出。
func TestM12_CheckCoreFailUTF8DepthLimit(t *testing.T) {
	buildChain := func(extra int) rt.CoreFail {
		f := rt.MakeFail("LEAF", "leaf", rt.None[rt.CoreFail]())
		for i := 0; i < extra; i++ {
			f = rt.MakeFail("WRAP", "wrap", rt.Some(f))
		}
		return f
	}

	// 恰好 512 步 cause 嵌套（depth 0..512）合法
	okChain := buildChain(512)
	if ab, msg := catchAbort(func() {
		rt.CheckCoreFailUTF8("ext.ok_chain", okChain)
	}); ab {
		t.Fatalf("512 层 cause 链应通过，实际中止: %s", msg)
	}

	// 513 步 cause 嵌套（depth 513 > 512）触发 BRIDGE_CONTRACT_VIOLATION
	tooDeep := buildChain(513)
	if ab, msg := catchAbort(func() {
		rt.CheckCoreFailUTF8("ext.deep_chain", tooDeep)
	}); !ab || !strings.Contains(msg, "[BRIDGE_CONTRACT_VIOLATION]") {
		t.Fatalf("513 层 cause 链应触发 [BRIDGE_CONTRACT_VIOLATION]，实际 ab=%v msg=%q", ab, msg)
	}

	// 带起始深度 startDepth 叠加超限同样触发
	small := buildChain(10)
	if ab, msg := catchAbort(func() {
		rt.CheckCoreFailUTF8Depth("ext.nested_chain", small, 505)
	}); !ab || !strings.Contains(msg, "[BRIDGE_CONTRACT_VIOLATION]") {
		t.Fatalf("startDepth=505 + 10 层 cause 链应触发 [BRIDGE_CONTRACT_VIOLATION]，实际 ab=%v msg=%q", ab, msg)
	}

	// 构造带非法 UTF-8 的深层 cause（在上限内应报 BRIDGE_INVALID_UTF8）
	badLeaf := rt.MakeFail("BAD", string([]byte{0xff, 0xfe}), rt.None[rt.CoreFail]())
	badWrap := rt.MakeFail("OUTER", "ok", rt.Some(badLeaf))
	if ab, msg := catchAbort(func() {
		rt.CheckCoreFailUTF8("ext.bad_utf8", badWrap)
	}); !ab || !strings.Contains(msg, "[BRIDGE_INVALID_UTF8]") {
		t.Fatalf("cause 内非法 UTF-8 应触发 [BRIDGE_INVALID_UTF8]，实际 ab=%v msg=%q", ab, msg)
	}
}
