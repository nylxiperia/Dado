package dadort_test

import (
	"context"
	"os"
	"path/filepath"
	stdruntime "runtime"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	rt "dado/internal/dadort/rt"
)

func TestM11_RT_A1_BoundedTaskGroup(t *testing.T) {
	// 1. 10,000 次正常 task.spawn：结束后 unobserved 表严格为空
	var capturedGrp *rt.TaskGroup
	res := rt.TaskScope[int64](context.Background(), func(ctx context.Context, grp *rt.TaskGroup) rt.Res[int64, rt.CoreFail] {
		capturedGrp = grp
		var doneCount atomic.Int64
		for i := 0; i < 10000; i++ {
			v := int64(i)
			job := rt.TaskSpawn[int64](ctx, grp, func(_ context.Context) rt.Res[int64, rt.CoreFail] {
				doneCount.Add(1)
				return rt.Ok[int64, rt.CoreFail](v)
			}, false)
			if i%500 == 0 {
				r := rt.TaskAwait(ctx, job)
				if !r.IsOk() {
					return rt.Err[int64, rt.CoreFail](r.UnwrapErr())
				}
			}
		}
		return rt.Ok[int64, rt.CoreFail](doneCount.Load())
	}, 0)
	if !res.IsOk() {
		t.Fatalf("10,000 次 spawn 不应失败: %v", res.UnwrapErr())
	}
	if capturedGrp.UnobservedLen() != 0 {
		t.Fatalf("期望 10,000 次正常 spawn 后 unobserved 为 0，实际为 %d", capturedGrp.UnobservedLen())
	}

	// 2. fail_fast: false 下超过 300 次未观测硬中止：unobserved 长度严格 <= 256 且退出仍报 TASK_ABORTED
	var abortGrp *rt.TaskGroup
	abortRes := rt.TaskScope[int64](context.Background(), func(ctx context.Context, grp *rt.TaskGroup) rt.Res[int64, rt.CoreFail] {
		abortGrp = grp
		for i := 0; i < 320; i++ {
			rt.TaskSpawn[int64](ctx, grp, func(_ context.Context) rt.Res[int64, rt.CoreFail] {
				rt.RaiseAbort("boom-unobserved")
				return rt.Ok[int64, rt.CoreFail](0)
			}, false)
		}
		return rt.Ok[int64, rt.CoreFail](1)
	}, 0)
	if abortRes.IsOk() || abortRes.UnwrapErr().F_code != "TASK_ABORTED" {
		t.Fatalf("期望返回 TASK_ABORTED，实际: ok=%v err=%v", abortRes.IsOk(), abortRes.UnwrapErr())
	}
	if n := abortGrp.UnobservedLen(); n > 256 {
		t.Fatalf("unobserved 表长度突破上限 256: %d", n)
	}

	// 3. 外层 ctx 取消使 TaskAwait 提前返回后，子任务随后硬中止绝不被静默吞掉
	parentRes := rt.TaskScope[int64](context.Background(), func(ctx context.Context, grp *rt.TaskGroup) rt.Res[int64, rt.CoreFail] {
		gate := rt.SyncChanNew[rt.Unit](ctx, 0)
		job := rt.TaskSpawn[int64](ctx, grp, func(_ context.Context) rt.Res[int64, rt.CoreFail] {
			// 等待外层 await 已因短 ctx 取消返回后再硬中止
			_ = rt.SyncChanRecv(context.Background(), gate, rt.None[int64]())
			rt.RaiseAbort("late-abort-after-cancelled-await")
			return rt.Ok[int64, rt.CoreFail](0)
		}, false)

		shortCtx, cancelShort := context.WithTimeout(ctx, 15*time.Millisecond)
		defer cancelShort()
		aw := rt.TaskAwait(shortCtx, job)
		if aw.IsOk() {
			t.Errorf("期望短 ctx await 提前超时返回错误")
		}
		// 放行子任务让其触发硬中止，body 返回 ok(1)
		rt.SyncChanClose(ctx, gate)
		return rt.Ok[int64, rt.CoreFail](1)
	}, 0)
	if parentRes.IsOk() || parentRes.UnwrapErr().F_code != "TASK_ABORTED" {
		t.Fatalf("外层 await 被取消后子任务硬中止被静默吞掉: ok=%v err=%v", parentRes.IsOk(), parentRes.UnwrapErr())
	}
}

func TestM11_RT_A2_ShutdownController(t *testing.T) {
	// 路径 1：从未订阅 sys.stop_chan()
	sc1 := rt.NewShutdownController()
	ctx1, cancel1 := context.WithCancel(context.Background())
	defer cancel1()
	if force := sc1.OnSignal(cancel1); force {
		t.Fatalf("路径 1 第 1 次信号不应强制退出")
	}
	if ctx1.Err() == nil {
		t.Fatalf("路径 1 第 1 次信号应取消根 ctx")
	}
	if force := sc1.OnSignal(cancel1); !force {
		t.Fatalf("路径 1 第 2 次信号应返回 forceExit=true")
	}

	// 路径 2：订阅过 sys.stop_chan()
	sc2 := rt.NewShutdownController()
	ctx2, cancel2 := context.WithCancel(context.Background())
	defer cancel2()
	subA := sc2.Subscribe()
	subB := sc2.Subscribe()
	if sc2.ActiveSubscribers() != 2 {
		t.Fatalf("期望 2 个活跃订阅者，实际 %d", sc2.ActiveSubscribers())
	}

	// 关闭 subA 仅退订自己，不影响 subB 与全局停机状态
	rt.SyncChanClose(ctx2, subA)
	if sc2.ActiveSubscribers() != 1 {
		t.Fatalf("退订 subA 后期望剩余 1 个订阅者，实际 %d", sc2.ActiveSubscribers())
	}
	if st := rt.SyncChanTryRecv(ctx2, subA); !rt.Equal(st, rt.RecvStatusClosed[rt.Unit]{}) {
		t.Fatalf("subA 关闭后应为 Closed，实际 %v", st)
	}
	if st := rt.SyncChanTryRecv(ctx2, subB); !rt.Equal(st, rt.RecvStatusEmpty[rt.Unit]{}) {
		t.Fatalf("subA 关闭不应影响 subB，实际 %v", st)
	}

	// 第 1 次信号：关闭 subB，但根 ctx 必须保持存活
	if force := sc2.OnSignal(cancel2); force {
		t.Fatalf("路径 2 第 1 次信号不应强制退出")
	}
	if ctx2.Err() != nil {
		t.Fatalf("路径 2 第 1 次信号绝不能取消根 ctx")
	}
	if st := rt.SyncChanTryRecv(ctx2, subB); !rt.Equal(st, rt.RecvStatusClosed[rt.Unit]{}) {
		t.Fatalf("第 1 次信号后 subB 应已关闭，实际 %v", st)
	}

	// 已进入打烊阶段后再订阅，直接返回已关闭通道
	subLate := sc2.Subscribe()
	if st := rt.SyncChanTryRecv(ctx2, subLate); !rt.Equal(st, rt.RecvStatusClosed[rt.Unit]{}) {
		t.Fatalf("打烊后新订阅通道应立即处于 Closed，实际 %v", st)
	}

	// 对只读停机通道（即便已关闭）调 send/try_send/on_send 一律硬中止 [CHAN_READONLY]
	assertReadOnlyAbort := func(label string, fn func()) {
		t.Helper()
		defer func() {
			r := recover()
			if r == nil {
				t.Fatalf("%s 应当触发 [CHAN_READONLY] 硬中止", label)
			}
			if msg := rt.FormatAbort(r); msg == "" || msg[:15] != "[CHAN_READONLY]" {
				t.Fatalf("%s 期望 [CHAN_READONLY]，实际: %s", label, msg)
			}
		}()
		fn()
	}
	assertReadOnlyAbort("chan_send", func() { rt.SyncChanSend(ctx2, subLate, rt.Unit{}, rt.None[int64]()) })
	assertReadOnlyAbort("chan_try_send", func() { rt.SyncChanTrySend(ctx2, subLate, rt.Unit{}) })
	assertReadOnlyAbort("on_send", func() {
		rt.SyncOnSend(ctx2, subLate, rt.Unit{}, func(_ context.Context, _ bool) int64 { return 0 })
	})

	// 第 2 次信号：升级取消根 ctx
	if force := sc2.OnSignal(cancel2); force {
		t.Fatalf("路径 2 第 2 次信号不应强制退出")
	}
	if ctx2.Err() == nil {
		t.Fatalf("路径 2 第 2 次信号应取消根 ctx")
	}
	// 第 3 次信号：强制退出
	if force := sc2.OnSignal(cancel2); !force {
		t.Fatalf("路径 2 第 3 次信号应返回 forceExit=true")
	}
}

func TestM11_RT_A3_Select_Unbuffered_RaceStress(t *testing.T) {
	ctx := context.Background()
	chA := rt.SyncChanNew[int64](ctx, 0)
	chB := rt.SyncChanNew[int64](ctx, 0)

	const workers = 8
	const msgsPerWorker = 40
	var recMu sync.Mutex
	sentVals := make(map[int64]int)
	recvVals := make(map[int64]int)

	var wg sync.WaitGroup
	// 互发互收 + 同通道重复出现（on_recv + on_send）+ 并发关闭
	for w := 0; w < workers; w++ {
		wg.Add(1)
		go func(id int) {
			defer wg.Done()
			for i := 0; i < msgsPerWorker; i++ {
				v := int64(id*1000 + i)
				cases := rt.NewList(
					rt.SyncOnSend(ctx, chA, v, func(_ context.Context, ok bool) int64 {
						if ok {
							recMu.Lock()
							sentVals[v]++
							recMu.Unlock()
						}
						return 1
					}),
					rt.SyncOnRecv(ctx, chA, func(_ context.Context, opt rt.Opt[int64]) int64 {
						if opt.IsSome() {
							recMu.Lock()
							recvVals[opt.Unwrap()]++
							recMu.Unlock()
						}
						return 2
					}),
					rt.SyncOnSend(ctx, chB, v, func(_ context.Context, ok bool) int64 {
						if ok {
							recMu.Lock()
							sentVals[v]++
							recMu.Unlock()
						}
						return 3
					}),
					rt.SyncOnRecv(ctx, chB, func(_ context.Context, opt rt.Opt[int64]) int64 {
						if opt.IsSome() {
							recMu.Lock()
							recvVals[opt.Unwrap()]++
							recMu.Unlock()
						}
						return 4
					}),
				)
				r := rt.SyncSelect(ctx, cases, rt.Some(int64(20)))
				if !r.IsOk() {
					t.Errorf("select 不应返回错误: %v", r.UnwrapErr())
					return
				}
			}
		}(w)
	}

	// 中途并发关闭 chB 验证 chan_close 与 select CAS 跳僵尸无竞态、无二次关闭
	time.Sleep(10 * time.Millisecond)
	rt.SyncChanClose(ctx, chB)
	wg.Wait()
	rt.SyncChanClose(ctx, chA)

	if len(sentVals) != len(recvVals) {
		t.Fatalf("无缓冲通道守恒破坏: sent keys=%d != recv keys=%d", len(sentVals), len(recvVals))
	}
	for k, sc := range sentVals {
		if rc := recvVals[k]; rc != sc {
			t.Fatalf("消息值 %d 发送/接收次数不一致: sent=%d recv=%d", k, sc, rc)
		}
	}
}

func TestM11_RT_A4_BytesIndependentCopy_And_WithOpenDirtySync(t *testing.T) {
	ctx := context.Background()

	// 1. M14 §2.2：bytes.slice 为 O(1) 纯零拷贝共享不可变底层切片，bytes.clone 显式拷贝独立副本
	orig := rt.Bytes{Data: []byte("abcdef")}
	sl := rt.BytesSlice(ctx, orig, 1, 4)
	cl := rt.BytesClone(ctx, sl)
	orig.Data[2] = 'Z'
	if string(sl.Data) != "bZd" {
		t.Fatalf("bytes.slice 期望零拷贝共享底层数组: got %q, want %q", string(sl.Data), "bZd")
	}
	if string(cl.Data) != "bcd" {
		t.Fatalf("bytes.clone 必须返回独立拷贝: got %q, want %q", string(cl.Data), "bcd")
	}

	// 2. fs.with_open sync: false / sync: true / Write 截断 dirty=true / fs.flush 去重验证
	dir := t.TempDir()
	p := filepath.Join(dir, "wal.log")

	// (a) Write + sync: false -> SyncCount == 0
	var fh1 *rt.FSFile
	r1 := rt.FSWithOpen(ctx, p, rt.OpenModeWrite{}, func(c context.Context, f *rt.FSFile) rt.Res[rt.Unit, rt.CoreFail] {
		fh1 = f
		_ = rt.FSWrite(c, f, rt.Bytes{Data: []byte("hello")})
		return rt.Ok[rt.Unit, rt.CoreFail](rt.Unit{})
	}, false)
	if !r1.IsOk() || fh1.SyncCount() != 0 {
		t.Fatalf("sync=false 不应触发 fsync: ok=%v syncCount=%d", r1.IsOk(), fh1.SyncCount())
	}

	// (b) Write（未写字节，但发生截断 -> dirty 初值为 true）+ sync: true -> SyncCount == 1
	var fh2 *rt.FSFile
	r2 := rt.FSWithOpen(ctx, p, rt.OpenModeWrite{}, func(_ context.Context, f *rt.FSFile) rt.Res[rt.Unit, rt.CoreFail] {
		fh2 = f
		return rt.Ok[rt.Unit, rt.CoreFail](rt.Unit{})
	}, true)
	if !r2.IsOk() || fh2.SyncCount() != 1 {
		t.Fatalf("Write 截断 + sync=true 应触发 1 次 fsync: ok=%v syncCount=%d", r2.IsOk(), fh2.SyncCount())
	}

	// (c) ReadWrite 未写入（dirty=false）+ sync: true -> SyncCount == 0
	var fh3 *rt.FSFile
	r3 := rt.FSWithOpen(ctx, p, rt.OpenModeReadWrite{}, func(_ context.Context, f *rt.FSFile) rt.Res[rt.Unit, rt.CoreFail] {
		fh3 = f
		return rt.Ok[rt.Unit, rt.CoreFail](rt.Unit{})
	}, true)
	if !r3.IsOk() || fh3.SyncCount() != 0 {
		t.Fatalf("ReadWrite 无写入 + sync=true 应跳过 fsync: ok=%v syncCount=%d", r3.IsOk(), fh3.SyncCount())
	}

	// (d) Write + fs.write + fs.flush + sync: true -> flush 置 dirty=false，退出时去重，总 SyncCount == 1
	var fh4 *rt.FSFile
	r4 := rt.FSWithOpen(ctx, p, rt.OpenModeWrite{}, func(c context.Context, f *rt.FSFile) rt.Res[rt.Unit, rt.CoreFail] {
		fh4 = f
		_ = rt.FSWrite(c, f, rt.Bytes{Data: []byte("flushed")})
		if fl := rt.FSFlush(c, f); !fl.IsOk() {
			return fl
		}
		return rt.Ok[rt.Unit, rt.CoreFail](rt.Unit{})
	}, true)
	if !r4.IsOk() || fh4.SyncCount() != 1 {
		t.Fatalf("flush 后退出 sync=true 应去重仅 1 次 fsync: ok=%v syncCount=%d", r4.IsOk(), fh4.SyncCount())
	}
	raw, err := os.ReadFile(p)
	if err != nil || string(raw) != "flushed" {
		t.Fatalf("读取文件内容异常: %q err=%v", string(raw), err)
	}
}

func TestM11_RT_Audit_OverflowObserved_And_LiveBounded(t *testing.T) {
	// P0-1: 257 与 1,000 个硬中止子任务全部 await 观测后，TaskScope 必须返回 ok(...)
	for _, total := range []int{257, 1000} {
		var grpRef *rt.TaskGroup
		res := rt.TaskScope[int64](context.Background(), func(ctx context.Context, grp *rt.TaskGroup) rt.Res[int64, rt.CoreFail] {
			grpRef = grp
			jobs := make([]*rt.TaskJob[int64], total)
			for i := 0; i < total; i++ {
				jobs[i] = rt.TaskSpawn[int64](ctx, grp, func(_ context.Context) rt.Res[int64, rt.CoreFail] {
					rt.RaiseAbort("settle-boom")
					return rt.Ok[int64, rt.CoreFail](0)
				}, false)
			}
			abortedCnt := int64(0)
			for _, j := range jobs {
				r := rt.TaskAwait(ctx, j)
				if !r.IsOk() && r.UnwrapErr().F_code == "TASK_ABORTED" {
					abortedCnt++
				}
			}
			if n := grp.UnobservedLen(); n != 0 {
				t.Errorf("total=%d 全部 await 后退出前 unobserved 应为 0，实际 %d", total, n)
			}
			return rt.Ok[int64, rt.CoreFail](abortedCnt)
		}, 0)
		if !res.IsOk() || res.UnwrapOk() != int64(total) {
			t.Fatalf("total=%d 全部观测后应返回 ok(%d)，实际 ok=%v val=%v err=%v", total, total, res.IsOk(), res.UnwrapOk(), res.UnwrapErr())
		}
		if grpRef.UnobservedLen() != 0 {
			t.Fatalf("total=%d 结束后 unobserved 应为 0", total)
		}
	}

	// P0-1 部分观测：257 个硬中止任务仅观测 256 个（残留 1 个溢出未观测）-> 仍必须报 TASK_ABORTED
	partRes := rt.TaskScope[int64](context.Background(), func(ctx context.Context, grp *rt.TaskGroup) rt.Res[int64, rt.CoreFail] {
		jobs := make([]*rt.TaskJob[int64], 257)
		for i := 0; i < 257; i++ {
			jobs[i] = rt.TaskSpawn[int64](ctx, grp, func(_ context.Context) rt.Res[int64, rt.CoreFail] {
				rt.RaiseAbort("partial-boom")
				return rt.Ok[int64, rt.CoreFail](0)
			}, false)
		}
		// 仅观测前 256 个（包含至少 1 个未观测溢出或未观测条目）
		for i := 0; i < 256; i++ {
			_ = rt.TaskAwait(ctx, jobs[i])
		}
		return rt.Ok[int64, rt.CoreFail](256)
	}, 0)
	if partRes.IsOk() || partRes.UnwrapErr().F_code != "TASK_ABORTED" {
		t.Fatalf("257 项仅观测 256 项时必须报 TASK_ABORTED，实际 ok=%v err=%v", partRes.IsOk(), partRes.UnwrapErr())
	}

	// P1-9: 同一长驻 TaskScope 退出前实时有界验证：
	// (a) 10,000 次正常任务结束后，在退出前实时断言 UnobservedLen() == 0
	liveOk := rt.TaskScope[int64](context.Background(), func(ctx context.Context, grp *rt.TaskGroup) rt.Res[int64, rt.CoreFail] {
		const batches = 200
		const perBatch = 50
		var wg sync.WaitGroup
		for b := 0; b < batches; b++ {
			wg.Add(perBatch)
			for i := 0; i < perBatch; i++ {
				rt.TaskSpawn[int64](ctx, grp, func(_ context.Context) rt.Res[int64, rt.CoreFail] {
					defer wg.Done()
					return rt.Ok[int64, rt.CoreFail](1)
				}, false)
			}
			wg.Wait()
		}
		if n := grp.UnobservedLen(); n != 0 {
			t.Errorf("退出前 10,000 次正常任务后 unobserved 应为 0，实际 %d", n)
		}
		return rt.Ok[int64, rt.CoreFail](10000)
	}, 0)
	if !liveOk.IsOk() {
		t.Fatalf("长驻正常任务验证失败: %v", liveOk.UnwrapErr())
	}

	// (b) 50,000 次分批受控未观测硬中止：退出前实时断言 UnobservedLen() <= 256 且 GC 后堆平稳
	stdruntime.GC()
	var mBefore, mAfter stdruntime.MemStats
	stdruntime.ReadMemStats(&mBefore)
	liveAbort := rt.TaskScope[int64](context.Background(), func(ctx context.Context, grp *rt.TaskGroup) rt.Res[int64, rt.CoreFail] {
		const batches = 500
		const perBatch = 100
		var wg sync.WaitGroup
		for b := 0; b < batches; b++ {
			wg.Add(perBatch)
			for i := 0; i < perBatch; i++ {
				rt.TaskSpawn[int64](ctx, grp, func(_ context.Context) rt.Res[int64, rt.CoreFail] {
					defer wg.Done()
					rt.RaiseAbort("bounded-stress")
					return rt.Ok[int64, rt.CoreFail](0)
				}, false)
			}
			wg.Wait()
			if n := grp.UnobservedLen(); n > 256 {
				t.Errorf("第 %d 批结束后退出前 unobserved 突破 256 上限: %d", b, n)
				break
			}
		}
		stdruntime.GC()
		stdruntime.ReadMemStats(&mAfter)
		return rt.Ok[int64, rt.CoreFail](1)
	}, 0)
	if liveAbort.IsOk() || liveAbort.UnwrapErr().F_code != "TASK_ABORTED" {
		t.Fatalf("50,000 次未观测硬中止应返回 TASK_ABORTED，实际 ok=%v err=%v", liveAbort.IsOk(), liveAbort.UnwrapErr())
	}
	if mAfter.HeapAlloc > mBefore.HeapAlloc+64*1024*1024 {
		t.Fatalf("50,000 次未观测硬中止后活跃堆异常膨胀: before=%d after=%d", mBefore.HeapAlloc, mAfter.HeapAlloc)
	}
}

func TestM11_RT_Audit_Shutdown_BoxReentrant_ScopePriority_RingChan(t *testing.T) {
	ctx := context.Background()

	// P1-5a: 全部订阅者提前退订后再来第 1 次信号 -> 直接取消根 ctx（绝不空打烊）
	sc := rt.NewShutdownController()
	sCtx, sCancel := context.WithCancel(context.Background())
	defer sCancel()
	sub1 := sc.Subscribe()
	sub2 := sc.Subscribe()
	rt.SyncChanClose(sCtx, sub1)
	rt.SyncChanClose(sCtx, sub2)
	if sc.ActiveSubscribers() != 0 {
		t.Fatalf("全部退订后期望活跃数为 0，实际 %d", sc.ActiveSubscribers())
	}
	if force := sc.OnSignal(sCancel); force {
		t.Fatalf("全员退订后第 1 次信号不应强制退出")
	}
	if sCtx.Err() == nil {
		t.Fatalf("全员退订后第 1 次信号应直接取消根 ctx")
	}
	if force := sc.OnSignal(sCancel); !force {
		t.Fatalf("全员退订后第 2 次信号应强制退出")
	}

	// P1-5b: 批量原子关闭多订阅者（一旦观测到 subA 关闭，subB 必须同样已关闭）
	scBatch := rt.NewShutdownController()
	subs := make([]*rt.SyncChan[rt.Unit], 8)
	for i := range subs {
		subs[i] = scBatch.Subscribe()
	}
	var atomicityViolation atomic.Bool
	var obsWg sync.WaitGroup
	obsWg.Add(1)
	go func() {
		defer obsWg.Done()
		for {
			if rt.Equal(rt.SyncChanTryRecv(ctx, subs[0]), rt.RecvStatusClosed[rt.Unit]{}) {
				for j := 1; j < len(subs); j++ {
					if !rt.Equal(rt.SyncChanTryRecv(ctx, subs[j]), rt.RecvStatusClosed[rt.Unit]{}) {
						atomicityViolation.Store(true)
					}
				}
				return
			}
			stdruntime.Gosched()
		}
	}()
	time.Sleep(2 * time.Millisecond)
	_, batchCancel := context.WithCancel(context.Background())
	defer batchCancel()
	scBatch.OnSignal(batchCancel)
	obsWg.Wait()
	if atomicityViolation.Load() {
		t.Fatalf("批量原子关闭违约：观测到 subs[0] 已关但其他订阅者仍处于 Empty")
	}

	// P1-6: TaskScope 退出错误裁决：body 返回 TASK_TIMEOUT 且 fail_fast 记录了 firstErr -> 优先返回 firstErr
	rFirst := rt.TaskScope[int64](ctx, func(c context.Context, grp *rt.TaskGroup) rt.Res[int64, rt.CoreFail] {
		rt.TaskSpawn[int64](c, grp, func(_ context.Context) rt.Res[int64, rt.CoreFail] {
			return rt.Err[int64, rt.CoreFail](rt.MakeFail("ROOT_CAUSE", "fail fast root", rt.None[rt.CoreFail]()))
		}, true)
		_ = rt.TaskSleepMs(c, 50)
		return rt.Err[int64, rt.CoreFail](rt.MakeFail("TASK_TIMEOUT", "simulated timeout", rt.None[rt.CoreFail]()))
	}, 0)
	if rFirst.IsOk() || rFirst.UnwrapErr().F_code != "ROOT_CAUSE" {
		t.Fatalf("body 返回 TASK_TIMEOUT 时存在 firstErr 应替换为 ROOT_CAUSE，实际 ok=%v err=%v", rFirst.IsOk(), rFirst.UnwrapErr())
	}

	// P1-8: sync.Box 同箱重入确定性硬中止 [BOX_REENTRANT] 并 O(1) 回滚，跨箱嵌套正常
	boxA := rt.SyncBoxNew[int64](ctx, 10)
	boxB := rt.SyncBoxNew[int64](ctx, 20)
	nestedSum := rt.SyncBoxUpdate(ctx, boxA, func(c context.Context, a *int64) int64 {
		*a = *a + 5
		return rt.SyncBoxUpdate(c, boxB, func(_ context.Context, b *int64) int64 {
			*b = *b + 3
			return *a + *b
		})
	})
	if nestedSum != 38 || rt.SyncBoxGet(ctx, boxA) != 15 || rt.SyncBoxGet(ctx, boxB) != 23 {
		t.Fatalf("跨箱嵌套 box_update 应正常提交: sum=%d a=%d b=%d", nestedSum, rt.SyncBoxGet(ctx, boxA), rt.SyncBoxGet(ctx, boxB))
	}
	reentGet := rt.TaskScope[int64](ctx, func(c context.Context, _ *rt.TaskGroup) rt.Res[int64, rt.CoreFail] {
		v := rt.SyncBoxUpdate(c, boxA, func(c2 context.Context, a *int64) int64 {
			*a = 999
			return rt.SyncBoxGet(c2, boxA)
		})
		return rt.Ok[int64, rt.CoreFail](v)
	}, 0)
	if reentGet.IsOk() || !strings.Contains(reentGet.UnwrapErr().F_msg, "[BOX_REENTRANT]") {
		t.Fatalf("同箱重入 box_get 应报 [BOX_REENTRANT]，实际 ok=%v err=%v", reentGet.IsOk(), reentGet.UnwrapErr())
	}
	if rt.SyncBoxGet(ctx, boxA) != 15 {
		t.Fatalf("同箱重入中止后应 O(1) 回滚为 15，实际 %d", rt.SyncBoxGet(ctx, boxA))
	}
	reentUpd := rt.TaskScope[int64](ctx, func(c context.Context, _ *rt.TaskGroup) rt.Res[int64, rt.CoreFail] {
		v := rt.SyncBoxUpdate(c, boxA, func(c2 context.Context, a *int64) int64 {
			*a = 888
			return rt.SyncBoxUpdate(c2, boxA, func(_ context.Context, a2 *int64) int64 { return *a2 })
		})
		return rt.Ok[int64, rt.CoreFail](v)
	}, 0)
	if reentUpd.IsOk() || !strings.Contains(reentUpd.UnwrapErr().F_msg, "[BOX_REENTRANT]") {
		t.Fatalf("同箱重入 box_update 应报 [BOX_REENTRANT]，实际 ok=%v err=%v", reentUpd.IsOk(), reentUpd.UnwrapErr())
	}
	if rt.SyncBoxGet(ctx, boxA) != 15 {
		t.Fatalf("同箱重入 box_update 中止后应 O(1) 回滚为 15，实际 %d", rt.SyncBoxGet(ctx, boxA))
	}

	// P2-1: 带缓冲 SyncChan 定长环形缓冲绕回验证
	ring := rt.SyncChanNew[int64](ctx, 3)
	for round := int64(0); round < 300; round++ {
		for k := int64(0); k < 3; k++ {
			if st := rt.SyncChanTrySend(ctx, ring, round*10+k); !rt.Equal(st, rt.SendStatusSent{}) {
				t.Fatalf("ring send failed round=%d k=%d st=%v", round, k, st)
			}
		}
		if st := rt.SyncChanTrySend(ctx, ring, -1); !rt.Equal(st, rt.SendStatusFull{}) {
			t.Fatalf("ring full check failed st=%v", st)
		}
		for k := int64(0); k < 3; k++ {
			st := rt.SyncChanTryRecv(ctx, ring)
			if !rt.Equal(st, rt.RecvStatusVal[int64]{V: round*10 + k}) {
				t.Fatalf("ring recv mismatch round=%d k=%d got=%v", round, k, st)
			}
		}
		if st := rt.SyncChanTryRecv(ctx, ring); !rt.Equal(st, rt.RecvStatusEmpty[int64]{}) {
			t.Fatalf("ring empty check failed st=%v", st)
		}
	}
}
