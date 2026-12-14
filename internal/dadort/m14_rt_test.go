package dadort_test

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"sync"
	"testing"
	"time"

	rt "dado/internal/dadort/rt"
)

type m14Point struct {
	X int64
	Y int64
}

func TestM14_RT_BytesSliceZeroCopyAndClone(t *testing.T) {
	backing := make([]byte, 4096)
	for i := range backing {
		backing[i] = byte(i % 251)
	}
	raw := rt.NewBytes(backing)
	ctx := context.Background()

	var sub rt.Bytes
	sliceAllocs := testing.AllocsPerRun(200, func() {
		sub = rt.BytesSlice(ctx, raw, 128, 512)
	})
	if sliceAllocs != 0 {
		t.Fatalf("期望 BytesSlice 零堆分配 (0 allocs)，实际 %.2f allocs", sliceAllocs)
	}
	if len(sub.Data) != 384 || &sub.Data[0] != &raw.Data[128] {
		t.Fatalf("期望 BytesSlice 直接共享不可变底层切片零拷贝")
	}

	cloned := rt.BytesClone(ctx, sub)
	if len(cloned.Data) != len(sub.Data) || !rt.Equal(cloned, sub) {
		t.Fatalf("BytesClone 内容不一致")
	}
	if &cloned.Data[0] == &sub.Data[0] {
		t.Fatalf("期望 BytesClone 分配独立底层字节副本以释放原缓冲")
	}
}

func TestM14_RT_InlineOptResZeroAlloc(t *testing.T) {
	var sinkOpt rt.Opt[int64]
	var sinkRes rt.Res[m14Point, rt.CoreFail]

	optAllocs := testing.AllocsPerRun(200, func() {
		sinkOpt = rt.Some(int64(1_000_000))
		if !sinkOpt.IsSome() || sinkOpt.Unwrap() != 1_000_000 {
			t.Fatal("Opt 值异常")
		}
		sinkOpt = rt.None[int64]()
	})
	if optAllocs != 0 {
		t.Fatalf("期望值内联 Opt[int64] 0 堆分配，实际 %.2f allocs", optAllocs)
	}

	baseFail := rt.CoreFail{F_code: "E_DEMO", F_msg: "bad"}
	resAllocs := testing.AllocsPerRun(200, func() {
		sinkRes = rt.Ok[m14Point, rt.CoreFail](m14Point{X: 7, Y: 9})
		if !sinkRes.IsOk() || sinkRes.ErrTrace() != nil || sinkRes.UnwrapOk().X != 7 {
			t.Fatal("Res Ok 值异常")
		}
		sinkRes = rt.Err[m14Point, rt.CoreFail](baseFail)
		if !sinkRes.IsResErr() || sinkRes.UnwrapErr().F_code != "E_DEMO" {
			t.Fatal("Res Err 值异常")
		}
	})
	if resAllocs != 0 {
		t.Fatalf("期望值内联 Res[Point, CoreFail] 0 堆分配，实际 %.2f allocs", resAllocs)
	}

	// 验证 DadoOptMarker、相等/哈希（忽略隐藏 ErrTrace）与 ForwardErr 透传
	var marker any = rt.None[string]()
	if _, ok := marker.(rt.DadoOptMarker); !ok {
		t.Fatalf("值内联 Opt 必须继续实现 DadoOptMarker")
	}
	tr := rt.AppendErrTrace(nil, rt.ErrFrame{File: "src/a/b.dado", Line: 10, Unit: "a.b", Call: "c.d"})
	r1 := rt.ErrWithTrace[int64, rt.CoreFail](baseFail, tr)
	r2 := rt.Err[int64, rt.CoreFail](baseFail)
	if !rt.Equal(r1, r2) || rt.HashValue(r1) != rt.HashValue(r2) {
		t.Fatalf("隐藏 ErrTrace 不得影响 Res 相等比较或哈希")
	}
	fwd := rt.ForwardErr[string](r1)
	if fwd.ErrTrace() == nil || len(fwd.ErrTrace().Frames) != 1 {
		t.Fatalf("ForwardErr 必须保留原 ErrTrace")
	}
}

func TestM14_RT_SysCpuCountAndConcurrentPerfRace(t *testing.T) {
	if c := rt.SysCpuCount(context.Background()); c < 1 {
		t.Fatalf("期望 SysCpuCount >= 1，实际 %d", c)
	}

	defer rt.ResetPerfForTest()
	units := make([]string, 25)
	for i := range units {
		units[i] = fmt.Sprintf("bench.unit_%02d", i)
	}
	var buf bytes.Buffer
	rt.EnablePerf(units, "json", &buf)

	box := rt.SyncBoxNew(context.Background(), int64(0))
	baseList := rt.NewList[int64](1, 2, 3, 4)
	baseList.DadoFreeze()

	const goroutines = 64
	const loops = 25
	var wg sync.WaitGroup
	wg.Add(goroutines)
	for g := 0; g < goroutines; g++ {
		uIdx := g % len(units)
		go func(idx int) {
			defer wg.Done()
			for i := 0; i < loops; i++ {
				ctx, pf := rt.PerfEnterUnit(context.Background(), idx)
				// 触发一次共享列表写时拷贝 (4 个元素)
				cp := baseList
				rt.ListPush(ctx, &cp, int64(i))
				// 触发一次 bridge 计时与一次 sync.Box 更新锁等待统计
				bt := rt.PerfBridgeStart()
				time.Sleep(5 * time.Microsecond)
				rt.PerfBridgeEnd(ctx, bt)
				rt.SyncBoxUpdate(ctx, box, func(_ context.Context, v *int64) rt.Unit {
					*v = *v + 1
					return rt.Unit{}
				})
				rt.PerfExitUnit(pf)
			}
		}(uIdx)
	}
	wg.Wait()
	rt.FlushPerf()

	var report struct {
		WallNs      int64        `json:"wall_ns"`
		TotalSelfNs int64        `json:"total_self_ns"`
		TotalUnits  int          `json:"total_units"`
		Units       []rt.PerfRow `json:"units"`
	}
	if err := json.Unmarshal(buf.Bytes(), &report); err != nil {
		t.Fatalf("解析 perf JSON 失败: %v\nraw=%s", err, buf.String())
	}
	if report.TotalUnits != 25 || len(report.Units) != 20 {
		t.Fatalf("期望活跃单元 25 且截断输出 Top 20，实际 total_units=%d len=%d", report.TotalUnits, len(report.Units))
	}
	for i, r := range report.Units {
		if i > 0 && report.Units[i-1].SelfNs < r.SelfNs {
			t.Fatalf("热力图未按 self_ns 降序排列: %+v vs %+v", report.Units[i-1], r)
		}
		if r.Calls <= 0 || r.CowClones != r.Calls || r.CowElems != r.Calls*4 || r.BridgeNs <= 0 || r.TotalNs < r.SelfNs {
			t.Fatalf("热力图统计指标失真: %+v", r)
		}
	}
}

func TestM14_RT_CoreFailCloneAndMonotonicBridgeTimer(t *testing.T) {
	// 1. 无 cause 时 CloneCoreFail 零堆分配
	leaf := rt.MakeFail("E_LEAF", "leaf_msg", rt.None[rt.CoreFail]())
	var sink rt.CoreFail
	allocs := testing.AllocsPerRun(200, func() {
		sink = rt.CloneCoreFail(leaf)
	})
	if allocs != 0 || sink.F_code != "E_LEAF" || sink.F_cause != nil {
		t.Fatalf("无 cause 的 CloneCoreFail 期望 0 allocs，实际 %.2f allocs (%+v)", allocs, sink)
	}

	// 2. 含嵌套 cause 时 CloneCoreFail 与 CheckCoreFailUTF8 彻底隔离底层指针
	sharedCause := rt.Box(rt.Some(rt.MakeFail("E_CAUSE_ORIG", "orig", rt.None[rt.CoreFail]())))
	src := rt.CoreFail{F_code: "E_TOP", F_msg: "top", F_cause: sharedCause}
	clonedIn := rt.CloneCoreFail(src)
	checkedOut := rt.CheckCoreFailUTF8("host.test", src)

	// 模拟宿主侧事后原地篡改 *sharedCause
	*sharedCause = rt.Some(rt.MakeFail("E_TAMPERED", "tampered", rt.None[rt.CoreFail]()))

	if rt.Unbox(clonedIn.F_cause).Unwrap().F_code != "E_CAUSE_ORIG" {
		t.Fatalf("CloneCoreFail 未隔离 F_cause 指针: %+v", rt.Unbox(clonedIn.F_cause))
	}
	if rt.Unbox(checkedOut.F_cause).Unwrap().F_code != "E_CAUSE_ORIG" {
		t.Fatalf("CheckCoreFailUTF8 未隔离 F_cause 指针: %+v", rt.Unbox(checkedOut.F_cause))
	}

	// 3. 验证单调时钟 time.Time 探针启停
	defer rt.ResetPerfForTest()
	var buf bytes.Buffer
	rt.EnablePerf([]string{"demo.mono"}, "json", &buf)
	ctx, pf := rt.PerfEnterUnit(context.Background(), 0)
	bt := rt.PerfBridgeStart()
	if bt.IsZero() {
		t.Fatalf("开启 perf 时 PerfBridgeStart 必须返回非零单调 time.Time")
	}
	rt.PerfBridgeEnd(ctx, bt)
	rt.PerfExitUnit(pf)
}
