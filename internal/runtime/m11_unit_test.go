package runtime

import (
	"context"
	"dado/internal/ast"
	"dado/internal/checker"
	"dado/internal/loader"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func TestM11_Interpreter_A1_A2_A4_WhiteBox(t *testing.T) {
	// 1. A1: taskGroup 有界未观测表白盒验证（<= 256 与溢出计数扣减清空 stickyAbort）
	g := &taskGroup{}
	overflowKinds := make([]uint8, 321)
	for i := uint64(1); i <= 320; i++ {
		overflowKinds[i] = g.recordUnobserved(i, MakeCoreFail("TASK_ABORTED", "err", nil), nil, true)
	}
	if len(g.unobserved) != maxUnobserved {
		t.Fatalf("期望 unobserved 长度严格等于上限 %d，实际 %d", maxUnobserved, len(g.unobserved))
	}
	if g.stickyAbort == nil || g.overflowAbortCount != 64 {
		t.Fatalf("期望溢出后 stickyAbort 非空且 overflowAbortCount=64，实际 count=%d", g.overflowAbortCount)
	}
	// 清掉 map 中全部 256 项后，stickyAbort 仍能保底检出
	for i := uint64(1); i <= 256; i++ {
		g.markObserved(i, overflowKinds[i])
	}
	if len(g.unobserved) != 0 {
		t.Fatalf("全部标记观测后 unobserved 应为空，实际 %d", len(g.unobserved))
	}
	if rv := g.unobservedChildError(); rv == nil || rv.IsOk {
		t.Fatalf("清完前 256 项后仍应由 stickyAbort 返回未观测硬中止")
	}
	// 观测 63 个溢出任务后仍剩 1 个未观测，stickyAbort 必须保留
	for i := uint64(257); i <= 319; i++ {
		g.markObserved(i, overflowKinds[i])
	}
	if g.overflowAbortCount != 1 || g.stickyAbort == nil {
		t.Fatalf("剩余 1 个溢出未观测时 stickyAbort 不得清空: count=%d", g.overflowAbortCount)
	}
	// 观测完最后一个溢出任务后，stickyAbort 必须归零清空
	g.markObserved(320, overflowKinds[320])
	if g.overflowAbortCount != 0 || g.stickyAbort != nil {
		t.Fatalf("全部溢出任务观测完毕后应清空 stickyAbort: count=%d sticky=%v", g.overflowAbortCount, g.stickyAbort)
	}
	if rv := g.unobservedChildError(); rv != nil {
		t.Fatalf("全部 320 项均已观测后不应再报未观测错误: %v", rv)
	}

	// 1a. P1-2: 258 任务溢出且观测 #1..#257（含代表溢出任务 #257），未观测 #258 时不得归责已观测任务 #257
	g2 := &taskGroup{}
	tr257 := AppendErrTrace(nil, ErrFrame{File: "src/a/b.dado", Line: 257, Unit: "a.b", Call: "job257"})
	kinds2 := make([]uint8, 259)
	for i := uint64(1); i <= 258; i++ {
		var tr *ErrTrace
		if i == 257 {
			tr = tr257
		}
		kinds2[i] = g2.recordUnobserved(i, MakeCoreFail("TASK_ABORTED", "job-"+string(rune('0'+(i%10))), nil), tr, true)
	}
	for i := uint64(1); i <= 257; i++ {
		g2.markObserved(i, kinds2[i])
	}
	unobs2 := g2.unobservedChildError()
	if unobs2 == nil || unobs2.IsOk {
		t.Fatalf("存在 1 个未观测溢出任务 #258 时应返回错误")
	}
	if unobs2.Trace != nil {
		t.Fatalf("代表任务 #257 已被观测，不应误沿用其 trace: %+v", unobs2.Trace)
	}
	failRec := unobs2.Val.(*RecordVal)
	if failRec.Fields["code"].(*StrVal).V != "TASK_ABORTED" || failRec.Fields["msg"].(*StrVal).V != "存在 1 个未观测溢出硬中止子任务" {
		t.Fatalf("溢出汇总错误不符预期: %v", failRec)
	}

	// P2-3: 解释器 64 层与 65 层 cause 链截断验证
	makeInterpChain := func(depth int) *RecordVal {
		cur := MakeCoreFail("E_LEAF", "leaf", nil)
		for i := depth - 1; i >= 1; i-- {
			cur = MakeCoreFail("E_WRAP", "wrap", cur)
		}
		return cur
	}
	if s := formatCoreFailCausesVal(makeInterpChain(64)); s == "" {
		t.Fatalf("64 层 cause 链不应为空")
	} else if strings.Contains(s, "更多 cause 链已截断") {
		t.Fatalf("64 层 cause 链不应截断")
	}
	if s := formatCoreFailCausesVal(makeInterpChain(65)); !strings.Contains(s, "... (更多 cause 链已截断)") {
		t.Fatalf("65 层 cause 链应输出截断提示:\n%s", s)
	}

	// 1b. P1-5: 全部订阅者提前退订后，第 1 次信号直接取消根 ctx（不进入空打烊）
	scEmpty := NewShutdownController()
	ctxEmpty, cancelEmpty := context.WithCancel(context.Background())
	defer cancelEmpty()
	s1 := scEmpty.Subscribe()
	s2 := scEmpty.Subscribe()
	s1.closeChan()
	s2.closeChan()
	if scEmpty.ActiveSubscribers() != 0 {
		t.Fatalf("全部退订后期望活跃订阅者为 0，实际 %d", scEmpty.ActiveSubscribers())
	}
	if force := scEmpty.OnSignal(cancelEmpty); force {
		t.Fatalf("全员退订后第 1 次信号不应强制退出")
	}
	if ctxEmpty.Err() == nil {
		t.Fatalf("全员退订后第 1 次信号应直接取消根 ctx，绝不进入空打烊")
	}
	if force := scEmpty.OnSignal(cancelEmpty); !force {
		t.Fatalf("全员退订后第 2 次信号应返回 forceExit=true")
	}

	// 1c. P2-1: 带缓冲 syncChan 定长环形缓冲 FIFO 绕回验证
	ringCh := &syncChan{id: nextSyncChanID.Add(1), cap: 3}
	for round := int64(0); round < 200; round++ {
		for k := int64(0); k < 3; k++ {
			v := &IntVal{V: round*10 + k}
			ringCh.mu.Lock()
			sent, closed := ringCh.trySendLocked(v)
			ringCh.mu.Unlock()
			if !sent || closed {
				t.Fatalf("环形缓冲写入失败 round=%d k=%d", round, k)
			}
		}
		for k := int64(0); k < 3; k++ {
			ringCh.mu.Lock()
			got, ok, closed := ringCh.tryRecvLocked()
			ringCh.mu.Unlock()
			if !ok || closed || got.(*IntVal).V != round*10+k {
				t.Fatalf("环形缓冲读取序错乱 round=%d k=%d got=%v", round, k, got)
			}
		}
	}

	// 2. A2: 解释器端两级停机控制器 + 实际运行 Dado 服务优雅排空验证
	dir := t.TempDir()
	files := map[string]string{
		"dado.dado": `data dado.manifest "m11 shutdown test"
dado.Manifest {
  name: "m11-stop",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
		"src/svc/main.dado": `app svc.main "订阅 stop_chan 并验证第 1 次信号仅关闭停机通道且根 ctx 仍存活"
  in  ()
  out str!
{
  let stop = sys.stop_chan()
  let _ = sync.chan_recv(ch: stop, timeout_ms: some(5000))?
  // 第 1 次信号后根 ctx 不得被取消
  let cancelled_after_first = task.is_cancelled()
  // 已进入打烊后再订阅必须立即返回已关闭通道
  let late = sys.stop_chan()
  let late_closed = match sync.chan_try_recv(late) {
    .Closed => true,
    _ => false,
  }
  ok(f"cancelled={cancelled_after_first},late_closed={late_closed}")
}
`,
	}
	for rel, content := range files {
		full := filepath.Join(dir, filepath.FromSlash(rel))
		if err := os.MkdirAll(filepath.Dir(full), 0755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(full, []byte(content), 0644); err != nil {
			t.Fatal(err)
		}
	}
	prog, loadErrs := loader.LoadProject(dir)
	if len(loadErrs) > 0 {
		t.Fatalf("LoadProject 失败: %v", loadErrs)
	}
	res := checker.Check(prog)
	if len(res.Diagnostics) > 0 {
		t.Fatalf("Check 失败: %v", res.Diagnostics)
	}

	rt := New(prog, res)
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	rt.Ctx = ctx

	doneCh := make(chan Value, 1)
	errCh := make(chan error, 1)
	go func() {
		v, err := rt.RunApp("svc.main", map[string]Value{})
		if err != nil {
			errCh <- err
			return
		}
		doneCh <- v
	}()

	// 等待服务完成订阅
	deadline := time.Now().Add(3 * time.Second)
	for rt.Shutdown().ActiveSubscribers() == 0 {
		if time.Now().After(deadline) {
			t.Fatalf("等待服务订阅 sys.stop_chan 超时")
		}
		time.Sleep(5 * time.Millisecond)
	}

	// 投递第 1 次信号：关闭 stop_chan，但根 ctx 存活
	if force := rt.HandleShutdownSignal(cancel); force {
		t.Fatalf("第 1 次信号不应强制退出")
	}
	if ctx.Err() != nil {
		t.Fatalf("第 1 次信号不应取消根 ctx")
	}

	select {
	case err := <-errCh:
		t.Fatalf("RunApp 失败: %v", err)
	case v := <-doneCh:
		rv, ok := v.(*ResVal)
		if !ok || !rv.IsOk {
			t.Fatalf("期望 ok(...), 实际 %v", v)
		}
		if got := rv.Val.(*StrVal).V; got != "cancelled=false,late_closed=true" {
			t.Fatalf("优雅停机状态异常: got %q", got)
		}
	case <-time.After(3 * time.Second):
		t.Fatalf("等待优雅停机退出超时")
	}

	// 第 2 次信号取消根 ctx，第 3 次信号返回 forceExit=true
	if force := rt.HandleShutdownSignal(cancel); force {
		t.Fatalf("第 2 次信号不应强制退出")
	}
	if ctx.Err() == nil {
		t.Fatalf("第 2 次信号应取消根 ctx")
	}
	if force := rt.HandleShutdownSignal(cancel); !force {
		t.Fatalf("第 3 次信号应强制退出")
	}

	// 3. A4: 解释器 fsFileHandle dirty 与 syncCount 精准去重验证
	p := filepath.Join(dir, "interp_wal.log")
	f, err := os.OpenFile(p, os.O_CREATE|os.O_WRONLY|os.O_TRUNC, 0644)
	if err != nil {
		t.Fatal(err)
	}
	fh := &fsFileHandle{f: f, mode: "Write", dirty: true}
	if err := fh.close(false); err != nil {
		t.Fatal(err)
	}
	if fh.syncCount != 0 {
		t.Fatalf("sync=false 关闭不应触发 fsync，实际 syncCount=%d", fh.syncCount)
	}

	f2, err := os.OpenFile(p, os.O_CREATE|os.O_WRONLY|os.O_TRUNC, 0644)
	if err != nil {
		t.Fatal(err)
	}
	fh2 := &fsFileHandle{f: f2, mode: "Write", dirty: true}
	// 模拟 fs.flush 清零 dirty 后再 sync=true 关闭 -> 总共只同步 1 次
	hv := &HandleVal{PackageID: loader.PkgStdlib, TypeName: "fs.File", ID: "f2", Data: fh2}
	if _, _, err := rt.callIOPrimitive("fs.flush", map[string]Value{"file": hv}); err != nil {
		t.Fatal(err)
	}
	if err := fh2.close(true); err != nil {
		t.Fatal(err)
	}
	if fh2.syncCount != 1 {
		t.Fatalf("flush 后 sync=true 关闭应去重，期望 syncCount=1，实际 %d", fh2.syncCount)
	}

	// 4. P0-4: resolveFSPath 绝不提前折叠 missing/../a.txt
	rtIso := &Runtime{WorkDir: dir}
	if got := rtIso.resolveFSPath("missing/../a.txt"); got != dir+string(filepath.Separator)+"missing/../a.txt" {
		t.Fatalf("resolveFSPath 不应提前折叠 missing/..: got %q", got)
	}
	absRaw := filepath.Join(dir, "missing") + string(filepath.Separator) + ".." + string(filepath.Separator) + "a.txt"
	if got := rtIso.resolveFSPath(absRaw); got != absRaw {
		t.Fatalf("resolveFSPath 绝对路径不应提前折叠: got %q want %q", got, absRaw)
	}
	_ = ast.UnitApp
}
