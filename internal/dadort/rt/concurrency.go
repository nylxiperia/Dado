package dado_rt

import (
	"context"
	"errors"
	"fmt"
	"math"
	"sync"
	"sync/atomic"
	"time"
)

func clampMsDuration(ms int64) time.Duration {
	const maxMs = math.MaxInt64 / int64(time.Millisecond)
	if ms > maxMs {
		ms = maxMs
	}
	return time.Duration(ms) * time.Millisecond
}

// ---------- 结构化并发 task.* ----------

const maxUnobserved = 256

const (
	overflowNone uint8 = iota
	overflowAbort
	overflowFailFast
)

type activeBoxKey struct{}

type activeBoxNode struct {
	box  any
	prev *activeBoxNode
}

func hasActiveBox(ctx context.Context, box any) bool {
	if ctx == nil || box == nil {
		return false
	}
	for cur, _ := ctx.Value(activeBoxKey{}).(*activeBoxNode); cur != nil; cur = cur.prev {
		if cur.box == box {
			return true
		}
	}
	return false
}

func withActiveBox(ctx context.Context, box any) context.Context {
	if ctx == nil {
		ctx = context.Background()
	}
	prev, _ := ctx.Value(activeBoxKey{}).(*activeBoxNode)
	return context.WithValue(ctx, activeBoxKey{}, &activeBoxNode{box: box, prev: prev})
}

type unobservedFail struct {
	fail    CoreFail
	trace   *ErrTrace
	aborted bool
}

type tracedFail struct {
	fail  CoreFail
	trace *ErrTrace
}

type TaskGroup struct {
	ctx     context.Context
	cancel  context.CancelFunc
	wg      sync.WaitGroup
	timedUp func() bool

	mu                     sync.Mutex
	closed                 bool
	firstErr               *tracedFail
	nextJobID              uint64
	unobserved             map[uint64]unobservedFail
	stickyAbort            *unobservedFail
	stickyAbortJobID       uint64
	stickyAbortObserved    bool
	overflowAbortCount     int
	stickyFailFast         *unobservedFail
	stickyFailFastJobID    uint64
	stickyFailFastObserved bool
	overflowFailFastCount  int
}

func (g *TaskGroup) DadoDebugStr() string { return "<handle task.Group>" }
func (g *TaskGroup) DadoString() string   { return "<handle task.Group>" }
func (g *TaskGroup) DadoFreeze()          {}

func (g *TaskGroup) UnobservedLen() int {
	g.mu.Lock()
	n := len(g.unobserved)
	g.mu.Unlock()
	return n
}

func (g *TaskGroup) recordUnobserved(jobID uint64, f CoreFail, trace *ErrTrace, aborted bool) uint8 {
	FreezeVal(f)
	g.mu.Lock()
	defer g.mu.Unlock()
	if g.unobserved == nil {
		g.unobserved = make(map[uint64]unobservedFail)
	}
	if len(g.unobserved) < maxUnobserved {
		g.unobserved[jobID] = unobservedFail{fail: f, trace: trace, aborted: aborted}
		return overflowNone
	}
	if aborted {
		g.overflowAbortCount++
		if g.stickyAbort == nil {
			cp := unobservedFail{fail: f, trace: trace, aborted: true}
			g.stickyAbort = &cp
			g.stickyAbortJobID = jobID
			g.stickyAbortObserved = false
		}
		return overflowAbort
	}
	g.overflowFailFastCount++
	if g.stickyFailFast == nil {
		cp := unobservedFail{fail: f, trace: trace, aborted: false}
		g.stickyFailFast = &cp
		g.stickyFailFastJobID = jobID
		g.stickyFailFastObserved = false
	}
	return overflowFailFast
}

func (g *TaskGroup) markObserved(jobID uint64, overflowKind uint8) {
	g.mu.Lock()
	if g.unobserved != nil {
		delete(g.unobserved, jobID)
	}
	switch overflowKind {
	case overflowAbort:
		if g.stickyAbort != nil && jobID == g.stickyAbortJobID {
			g.stickyAbortObserved = true
		}
		if g.overflowAbortCount > 0 {
			g.overflowAbortCount--
			if g.overflowAbortCount == 0 {
				g.stickyAbort = nil
				g.stickyAbortJobID = 0
				g.stickyAbortObserved = false
			}
		}
	case overflowFailFast:
		if g.stickyFailFast != nil && jobID == g.stickyFailFastJobID {
			g.stickyFailFastObserved = true
		}
		if g.overflowFailFastCount > 0 {
			g.overflowFailFastCount--
			if g.overflowFailFastCount == 0 {
				g.stickyFailFast = nil
				g.stickyFailFastJobID = 0
				g.stickyFailFastObserved = false
			}
		}
	}
	g.mu.Unlock()
}

func (g *TaskGroup) unobservedChildError() *tracedFail {
	g.mu.Lock()
	defer g.mu.Unlock()
	var abortID uint64
	var abortFail *tracedFail
	var ffID uint64
	var ffFail *tracedFail
	for id, uf := range g.unobserved {
		if uf.aborted {
			if abortFail == nil || id < abortID {
				abortID = id
				abortFail = &tracedFail{fail: uf.fail, trace: uf.trace}
			}
		} else {
			if ffFail == nil || id < ffID {
				ffID = id
				ffFail = &tracedFail{fail: uf.fail, trace: uf.trace}
			}
		}
	}
	if abortFail != nil {
		return abortFail
	}
	if g.overflowAbortCount > 0 {
		if g.stickyAbort != nil && !g.stickyAbortObserved {
			return &tracedFail{fail: g.stickyAbort.fail, trace: g.stickyAbort.trace}
		}
		return &tracedFail{
			fail: MakeFail("TASK_ABORTED", fmt.Sprintf("存在 %d 个未观测溢出硬中止子任务", g.overflowAbortCount), None[CoreFail]()),
		}
	}
	if ffFail != nil {
		return ffFail
	}
	if g.overflowFailFastCount > 0 {
		if g.stickyFailFast != nil && !g.stickyFailFastObserved {
			return &tracedFail{fail: g.stickyFailFast.fail, trace: g.stickyFailFast.trace}
		}
		return &tracedFail{
			fail: MakeFail("TASK_FAILED", fmt.Sprintf("存在 %d 个未观测溢出 fail_fast 失败子任务", g.overflowFailFastCount), None[CoreFail]()),
		}
	}
	return nil
}

func (g *TaskGroup) recordFirstErr(f CoreFail, trace *ErrTrace) {
	FreezeVal(f)
	g.mu.Lock()
	if g.firstErr == nil {
		g.firstErr = &tracedFail{fail: f, trace: trace}
	}
	g.mu.Unlock()
}

func (g *TaskGroup) getFirstErr() *tracedFail {
	g.mu.Lock()
	defer g.mu.Unlock()
	if g.firstErr == nil {
		return nil
	}
	cp := *g.firstErr
	return &cp
}

func (g *TaskGroup) isClosed() bool {
	g.mu.Lock()
	c := g.closed
	g.mu.Unlock()
	return c
}

type TaskJob[T any] struct {
	id           uint64
	group        *TaskGroup
	done         chan struct{}
	res          Res[T, CoreFail]
	aborted      bool
	failFast     bool
	overflowKind uint8
	observed     atomic.Bool
}

func (j *TaskJob[T]) DadoDebugStr() string { return "<handle task.Job>" }
func (j *TaskJob[T]) DadoString() string   { return "<handle task.Job>" }
func (j *TaskJob[T]) DadoFreeze()          {}

func (j *TaskJob[T]) markObserved() {
	if j.observed.CompareAndSwap(false, true) && j.group != nil {
		j.group.markObserved(j.id, j.overflowKind)
	}
}

func cancelFail(ctx context.Context, msg string) CoreFail {
	if ctx != nil && errors.Is(ctx.Err(), context.DeadlineExceeded) {
		return MakeFail("TASK_TIMEOUT", msg, None[CoreFail]())
	}
	return MakeFail("TASK_CANCELLED", msg, None[CoreFail]())
}

func TaskScope[T any](parentCtx context.Context, body func(context.Context, *TaskGroup) Res[T, CoreFail], timeoutMs int64) Res[T, CoreFail] {
	if parentCtx == nil {
		parentCtx = context.Background()
	}
	var ctx context.Context
	var cancel context.CancelFunc
	if timeoutMs > 0 {
		ctx, cancel = context.WithTimeout(parentCtx, clampMsDuration(timeoutMs))
	} else {
		ctx, cancel = context.WithCancel(parentCtx)
	}
	grp := &TaskGroup{
		ctx:    ctx,
		cancel: cancel,
		timedUp: func() bool {
			return errors.Is(ctx.Err(), context.DeadlineExceeded)
		},
	}

	var out Res[T, CoreFail]
	var bodyAbort *string

	func() {
		defer func() {
			if r := recover(); r != nil {
				s := FormatAbort(r)
				bodyAbort = &s
			}
		}()
		defer func() {
			grp.mu.Lock()
			grp.closed = true
			grp.mu.Unlock()
			cancel()
			grp.wg.Wait()
		}()
		out = body(ctx, grp)
	}()

	if bodyAbort != nil {
		return Err[T, CoreFail](MakeFail("TASK_ABORTED", *bodyAbort, None[CoreFail]()))
	}

	if out.IsOk() {
		// 检查是否存在未被 await 观测到的子任务硬中止或 fail_fast 失败
		if unobs := grp.unobservedChildError(); unobs != nil {
			return ErrWithTrace[T, CoreFail](unobs.fail, unobs.trace)
		}
		return out
	}

	errCode := out.UnwrapErr().F_code
	if errCode == "TASK_CANCELLED" || errCode == "TASK_TIMEOUT" {
		if fe := grp.getFirstErr(); fe != nil {
			return ErrWithTrace[T, CoreFail](fe.fail, fe.trace)
		}
		if grp.timedUp() && errCode == "TASK_CANCELLED" {
			return Err[T, CoreFail](MakeFail("TASK_TIMEOUT", "任务组执行超时", None[CoreFail]()))
		}
	}
	return out
}

func TaskSpawn[T any](spawnCtx context.Context, group *TaskGroup, work func(context.Context) Res[T, CoreFail], failFast bool) *TaskJob[T] {
	job := &TaskJob[T]{
		done:     make(chan struct{}),
		failFast: failFast,
	}
	group.mu.Lock()
	if group.closed {
		group.mu.Unlock()
		job.res = Err[T, CoreFail](MakeFail("TASK_CANCELLED", "任务组已退出，拒绝派生新子任务", None[CoreFail]()))
		close(job.done)
		return job
	}
	group.nextJobID++
	job.id = group.nextJobID
	job.group = group
	group.wg.Add(1)
	group.mu.Unlock()

	ownerPerfUnit := perfActiveUnitIdx(spawnCtx, group.ctx)
	go func() {
		defer group.wg.Done()
		defer close(job.done)

		var out Res[T, CoreFail]
		var abortMsg *string
		func() {
			childCtx, spawnPF := perfEnterSpawnRoot(WithFreshDepth(group.ctx), ownerPerfUnit)
			defer PerfExitUnit(spawnPF)
			defer func() {
				if r := recover(); r != nil {
					s := FormatAbort(r)
					abortMsg = &s
				}
			}()
			out = work(childCtx)
		}()

		if abortMsg != nil {
			fail := MakeFail("TASK_ABORTED", *abortMsg, None[CoreFail]())
			job.aborted = true
			job.res = Err[T, CoreFail](fail)
			// 必须在 close(job.done) 之前登记未观测硬中止（happens-before 保证）
			job.overflowKind = group.recordUnobserved(job.id, fail, nil, true)
			if failFast {
				group.recordFirstErr(fail, nil)
				group.cancel()
			}
			return
		}
		FreezeVal(out)
		job.res = out
		if !out.IsOk() && failFast {
			errCode := out.UnwrapErr().F_code
			isCancelErr := errCode == "TASK_CANCELLED" || errCode == "TASK_TIMEOUT"
			if !isCancelErr || !group.isClosed() {
				job.overflowKind = group.recordUnobserved(job.id, out.UnwrapErr(), out.ErrTrace(), false)
				group.recordFirstErr(out.UnwrapErr(), out.ErrTrace())
			}
			group.cancel()
		}
	}()
	return job
}

func TaskAwait[T any](ctx context.Context, job *TaskJob[T]) Res[T, CoreFail] {
	select {
	case <-job.done:
		job.markObserved()
		return job.res
	default:
	}
	if ctx != nil {
		select {
		case <-job.done:
			job.markObserved()
			return job.res
		case <-ctx.Done():
			select {
			case <-job.done:
				job.markObserved()
				return job.res
			default:
				return Err[T, CoreFail](cancelFail(ctx, "等待子任务时已被取消或超时"))
			}
		}
	}
	<-job.done
	job.markObserved()
	return job.res
}

func TaskCancel(_ context.Context, group *TaskGroup) Unit {
	if group != nil && group.cancel != nil {
		group.cancel()
	}
	return Unit{}
}

func TaskIsCancelled(ctx context.Context) bool {
	return ctx != nil && ctx.Err() != nil
}

func TaskSleepMs(ctx context.Context, ms int64) Res[Unit, CoreFail] {
	if ms <= 0 {
		if TaskIsCancelled(ctx) {
			return Err[Unit, CoreFail](cancelFail(ctx, "休眠前任务已取消"))
		}
		return Ok[Unit, CoreFail](Unit{})
	}
	timer := time.NewTimer(clampMsDuration(ms))
	defer timer.Stop()
	if ctx != nil {
		select {
		case <-timer.C:
			return Ok[Unit, CoreFail](Unit{})
		case <-ctx.Done():
			return Err[Unit, CoreFail](cancelFail(ctx, "休眠期间任务被取消或超时"))
		}
	}
	<-timer.C
	return Ok[Unit, CoreFail](Unit{})
}

// ---------- sync.Box[T] (读写共享锁 + O(1) 拷贝 + panic 自动回滚) ----------

type SyncBox[T any] struct {
	mu  sync.RWMutex
	val T
}

func (b *SyncBox[T]) DadoDebugStr() string { return "<handle sync.Box>" }
func (b *SyncBox[T]) DadoString() string   { return "<handle sync.Box>" }
func (b *SyncBox[T]) DadoFreeze()          {}

func SyncBoxNew[T any](_ context.Context, val T) *SyncBox[T] {
	FreezeVal(val)
	return &SyncBox[T]{val: val}
}

func SyncBoxGet[T any](ctx context.Context, box *SyncBox[T]) T {
	if hasActiveBox(ctx, box) {
		RaiseAbort("[BOX_REENTRANT] 禁止在 sync.box_update 回调内对同一个 sync.Box 重入调用 sync.box_get")
	}
	if perfActive.Load() {
		t0 := time.Now()
		box.mu.RLock()
		PerfRecordBoxWait(ctx, time.Since(t0).Nanoseconds())
	} else {
		box.mu.RLock()
	}
	v := box.val
	box.mu.RUnlock()
	return v
}

func SyncBoxUpdate[T any, R any](ctx context.Context, box *SyncBox[T], f func(context.Context, *T) R) R {
	if hasActiveBox(ctx, box) {
		RaiseAbort("[BOX_REENTRANT] 禁止在 sync.box_update 回调内对同一个 sync.Box 重入调用 sync.box_update")
	}
	if perfActive.Load() {
		t0 := time.Now()
		box.mu.Lock()
		PerfRecordBoxWait(ctx, time.Since(t0).Nanoseconds())
	} else {
		box.mu.Lock()
	}
	defer box.mu.Unlock()
	tmp := box.val // 值拷贝；底层 List/Map 已冻结，遇硬中止直接丢弃 tmp 即 O(1) 回滚
	res := f(withActiveBox(ctx, box), &tmp)
	FreezeVal(tmp)
	box.val = tmp
	FreezeVal(res)
	return res
}

// ---------- sync.SendStatus & sync.RecvStatus[T] ----------

type SendStatus interface {
	DadoValue
	sendStatusMarker()
}

type SendStatusSent struct{}
type SendStatusFull struct{}
type SendStatusClosed struct{}

func (SendStatusSent) sendStatusMarker()   {}
func (SendStatusFull) sendStatusMarker()   {}
func (SendStatusClosed) sendStatusMarker() {}

func (SendStatusSent) DadoEqual(o any) bool   { _, ok := o.(SendStatusSent); return ok }
func (SendStatusFull) DadoEqual(o any) bool   { _, ok := o.(SendStatusFull); return ok }
func (SendStatusClosed) DadoEqual(o any) bool { _, ok := o.(SendStatusClosed); return ok }

func (SendStatusSent) DadoHash() uint64   { return HashString("stdlib::sync.SendStatus.Sent") }
func (SendStatusFull) DadoHash() uint64   { return HashString("stdlib::sync.SendStatus.Full") }
func (SendStatusClosed) DadoHash() uint64 { return HashString("stdlib::sync.SendStatus.Closed") }

func (SendStatusSent) DadoDebugStr() string   { return "sync.SendStatus.Sent" }
func (SendStatusFull) DadoDebugStr() string   { return "sync.SendStatus.Full" }
func (SendStatusClosed) DadoDebugStr() string { return "sync.SendStatus.Closed" }

func (SendStatusSent) DadoString() string   { return "sync.SendStatus.Sent" }
func (SendStatusFull) DadoString() string   { return "sync.SendStatus.Full" }
func (SendStatusClosed) DadoString() string { return "sync.SendStatus.Closed" }

func (SendStatusSent) DadoErrCode() string   { return "sync.SendStatus.Sent" }
func (SendStatusFull) DadoErrCode() string   { return "sync.SendStatus.Full" }
func (SendStatusClosed) DadoErrCode() string { return "sync.SendStatus.Closed" }

func (SendStatusSent) DadoFreeze()   {}
func (SendStatusFull) DadoFreeze()   {}
func (SendStatusClosed) DadoFreeze() {}

type RecvStatus[T any] interface {
	DadoValue
	recvStatusMarker()
}

type RecvStatusVal[T any] struct {
	V T
}
type RecvStatusEmpty[T any] struct{}
type RecvStatusClosed[T any] struct{}

func (RecvStatusVal[T]) recvStatusMarker()    {}
func (RecvStatusEmpty[T]) recvStatusMarker()  {}
func (RecvStatusClosed[T]) recvStatusMarker() {}

func (v RecvStatusVal[T]) DadoEqual(o any) bool {
	x, ok := o.(RecvStatusVal[T])
	return ok && Equal(v.V, x.V)
}
func (RecvStatusEmpty[T]) DadoEqual(o any) bool  { _, ok := o.(RecvStatusEmpty[T]); return ok }
func (RecvStatusClosed[T]) DadoEqual(o any) bool { _, ok := o.(RecvStatusClosed[T]); return ok }

func (v RecvStatusVal[T]) DadoHash() uint64 {
	return HashCombine(HashString("stdlib::sync.RecvStatus.Val"), HashValue(v.V))
}
func (RecvStatusEmpty[T]) DadoHash() uint64  { return HashString("stdlib::sync.RecvStatus.Empty") }
func (RecvStatusClosed[T]) DadoHash() uint64 { return HashString("stdlib::sync.RecvStatus.Closed") }

func (v RecvStatusVal[T]) DadoDebugStr() string {
	return "sync.RecvStatus.Val(" + DebugStr(v.V) + ")"
}
func (RecvStatusEmpty[T]) DadoDebugStr() string  { return "sync.RecvStatus.Empty" }
func (RecvStatusClosed[T]) DadoDebugStr() string { return "sync.RecvStatus.Closed" }

func (v RecvStatusVal[T]) DadoString() string {
	return "sync.RecvStatus.Val(" + FormatVal(v.V) + ")"
}
func (RecvStatusEmpty[T]) DadoString() string  { return "sync.RecvStatus.Empty" }
func (RecvStatusClosed[T]) DadoString() string { return "sync.RecvStatus.Closed" }

func (v RecvStatusVal[T]) DadoErrCode() string  { return "sync.RecvStatus.Val" }
func (RecvStatusEmpty[T]) DadoErrCode() string  { return "sync.RecvStatus.Empty" }
func (RecvStatusClosed[T]) DadoErrCode() string { return "sync.RecvStatus.Closed" }

func (v RecvStatusVal[T]) DadoFreeze()  { FreezeVal(v.V) }
func (RecvStatusEmpty[T]) DadoFreeze()  {}
func (RecvStatusClosed[T]) DadoFreeze() {}

// ---------- sync.Chan[T] (无数据竞态互斥队列，与 sync.select 共用 waiter + CAS 协议) ----------

var nextChanID atomic.Uint64

type waitToken struct {
	ready   chan struct{}
	claimed atomic.Bool
	winIdx  int // 仅由赢得 claimed CAS 的协程在 close(ready) 前写入
}

func newWaitToken() *waitToken {
	return &waitToken{ready: make(chan struct{}), winIdx: -1}
}

func waitOnToken(ctx context.Context, tok *waitToken, timeoutMs Opt[int64]) (ready bool, cancelled bool, timedOut bool) {
	select {
	case <-tok.ready:
		return true, false, false
	default:
	}
	var timer *time.Timer
	var timerC <-chan time.Time
	if timeoutMs.IsSome() && timeoutMs.Unwrap() > 0 {
		timer = time.NewTimer(clampMsDuration(timeoutMs.Unwrap()))
		defer timer.Stop()
		timerC = timer.C
	}
	var ctxDone <-chan struct{}
	if ctx != nil {
		ctxDone = ctx.Done()
	}
	select {
	case <-tok.ready:
		return true, false, false
	case <-ctxDone:
		if tok.claimed.CompareAndSwap(false, true) {
			return false, true, false
		}
		<-tok.ready
		return true, false, false
	case <-timerC:
		ctxCancelled := ctx != nil && ctx.Err() != nil
		if tok.claimed.CompareAndSwap(false, true) {
			if ctxCancelled {
				return false, true, false
			}
			return false, false, true
		}
		<-tok.ready
		return true, false, false
	}
}

type chanSender[T any] struct {
	val       T
	tok       *waitToken
	caseIdx   int
	delivered bool
}

type chanReceiver[T any] struct {
	tok     *waitToken
	caseIdx int
	val     T
	ok      bool
}

type SyncChan[T any] struct {
	id       uint64
	readOnly bool
	onClose  func()
	mu       sync.Mutex
	closed   bool
	cap      int
	buf      []T // cap > 0 时按需分配的定长环形缓冲
	head     int
	count    int
	sendWait []*chanSender[T]
	recvWait []*chanReceiver[T]
}

func (c *SyncChan[T]) DadoDebugStr() string { return "<handle sync.Chan>" }
func (c *SyncChan[T]) DadoString() string   { return "<handle sync.Chan>" }
func (c *SyncChan[T]) DadoFreeze()          {}
func (c *SyncChan[T]) chanID() uint64       { return c.id }
func (c *SyncChan[T]) lock()                { c.mu.Lock() }
func (c *SyncChan[T]) unlock()              { c.mu.Unlock() }

func (c *SyncChan[T]) removeByTokenLocked(tok *waitToken) {
	if len(c.sendWait) > 0 {
		dst := c.sendWait[:0]
		for _, s := range c.sendWait {
			if s.tok != tok {
				dst = append(dst, s)
			}
		}
		for i := len(dst); i < len(c.sendWait); i++ {
			c.sendWait[i] = nil
		}
		c.sendWait = dst
	}
	if len(c.recvWait) > 0 {
		dst := c.recvWait[:0]
		for _, r := range c.recvWait {
			if r.tok != tok {
				dst = append(dst, r)
			}
		}
		for i := len(dst); i < len(c.recvWait); i++ {
			c.recvWait[i] = nil
		}
		c.recvWait = dst
	}
}

func SyncChanNew[T any](_ context.Context, capN int64) *SyncChan[T] {
	if capN < 0 {
		capN = 0
	}
	if capN > 65536 {
		capN = 65536
	}
	return &SyncChan[T]{id: nextChanID.Add(1), cap: int(capN)}
}

func (c *SyncChan[T]) removeSenderLocked(target *chanSender[T]) bool {
	for i, s := range c.sendWait {
		if s == target {
			copy(c.sendWait[i:], c.sendWait[i+1:])
			c.sendWait[len(c.sendWait)-1] = nil
			c.sendWait = c.sendWait[:len(c.sendWait)-1]
			return true
		}
	}
	return false
}

func (c *SyncChan[T]) removeReceiverLocked(target *chanReceiver[T]) bool {
	for i, r := range c.recvWait {
		if r == target {
			copy(c.recvWait[i:], c.recvWait[i+1:])
			c.recvWait[len(c.recvWait)-1] = nil
			c.recvWait = c.recvWait[:len(c.recvWait)-1]
			return true
		}
	}
	return false
}

func (c *SyncChan[T]) popLiveReceiverLocked() *chanReceiver[T] {
	for len(c.recvWait) > 0 {
		r := c.recvWait[0]
		c.recvWait[0] = nil
		c.recvWait = c.recvWait[1:]
		if r.tok.claimed.CompareAndSwap(false, true) {
			return r
		}
	}
	c.recvWait = nil
	return nil
}

func (c *SyncChan[T]) popLiveSenderLocked() *chanSender[T] {
	for len(c.sendWait) > 0 {
		s := c.sendWait[0]
		c.sendWait[0] = nil
		c.sendWait = c.sendWait[1:]
		if s.tok.claimed.CompareAndSwap(false, true) {
			return s
		}
	}
	c.sendWait = nil
	return nil
}

func (c *SyncChan[T]) trySendLocked(val T) (sent bool, closed bool) {
	if c.closed {
		return false, true
	}
	if r := c.popLiveReceiverLocked(); r != nil {
		r.val = val
		r.ok = true
		r.tok.winIdx = r.caseIdx
		close(r.tok.ready)
		return true, false
	}
	if c.count < c.cap {
		if c.buf == nil {
			c.buf = make([]T, c.cap)
		}
		tail := (c.head + c.count) % c.cap
		c.buf[tail] = val
		c.count++
		return true, false
	}
	return false, false
}

func (c *SyncChan[T]) tryRecvLocked() (val T, gotVal bool, closed bool) {
	if c.count > 0 {
		v := c.buf[c.head]
		var zero T
		c.buf[c.head] = zero
		c.head = (c.head + 1) % c.cap
		c.count--
		if s := c.popLiveSenderLocked(); s != nil {
			tail := (c.head + c.count) % c.cap
			c.buf[tail] = s.val
			c.count++
			s.delivered = true
			s.tok.winIdx = s.caseIdx
			close(s.tok.ready)
		}
		return v, true, false
	}
	if s := c.popLiveSenderLocked(); s != nil {
		v := s.val
		s.delivered = true
		s.tok.winIdx = s.caseIdx
		close(s.tok.ready)
		return v, true, false
	}
	if c.closed {
		var zero T
		return zero, false, true
	}
	var zero T
	return zero, false, false
}

func (c *SyncChan[T]) closeLockedWake() func() {
	if c.closed {
		return nil
	}
	c.closed = true
	cb := c.onClose
	c.onClose = nil
	for _, s := range c.sendWait {
		if s.tok.claimed.CompareAndSwap(false, true) {
			s.delivered = false
			s.tok.winIdx = s.caseIdx
			close(s.tok.ready)
		}
	}
	c.sendWait = nil
	for _, r := range c.recvWait {
		if r.tok.claimed.CompareAndSwap(false, true) {
			r.ok = false
			r.tok.winIdx = r.caseIdx
			close(r.tok.ready)
		}
	}
	c.recvWait = nil
	return cb
}

func (c *SyncChan[T]) closeChan() {
	c.mu.Lock()
	cb := c.closeLockedWake()
	c.mu.Unlock()
	if cb != nil {
		cb()
	}
}

func SyncChanClose[T any](_ context.Context, ch *SyncChan[T]) Unit {
	ch.closeChan()
	return Unit{}
}

func SyncChanTrySend[T any](_ context.Context, ch *SyncChan[T], val T) SendStatus {
	if ch.readOnly {
		RaiseAbort("[CHAN_READONLY] 禁止向只读停机通道写入数据")
	}
	FreezeVal(val)
	ch.mu.Lock()
	sent, closed := ch.trySendLocked(val)
	ch.mu.Unlock()
	if closed {
		return SendStatusClosed{}
	}
	if sent {
		return SendStatusSent{}
	}
	return SendStatusFull{}
}

func SyncChanTryRecv[T any](_ context.Context, ch *SyncChan[T]) RecvStatus[T] {
	ch.mu.Lock()
	v, gotVal, closed := ch.tryRecvLocked()
	ch.mu.Unlock()
	if gotVal {
		return RecvStatusVal[T]{V: v}
	}
	if closed {
		return RecvStatusClosed[T]{}
	}
	return RecvStatusEmpty[T]{}
}

func SyncChanSend[T any](ctx context.Context, ch *SyncChan[T], val T, timeoutMs Opt[int64]) Res[Unit, CoreFail] {
	if ch.readOnly {
		RaiseAbort("[CHAN_READONLY] 禁止向只读停机通道写入数据")
	}
	if timeoutMs.IsSome() && timeoutMs.Unwrap() < 0 {
		return Err[Unit, CoreFail](MakeFail("CHAN_INVALID_TIMEOUT", fmt.Sprintf("timeout_ms 不能为负数: %d", timeoutMs.Unwrap()), None[CoreFail]()))
	}
	FreezeVal(val)
	ch.mu.Lock()
	sent, closed := ch.trySendLocked(val)
	if closed {
		ch.mu.Unlock()
		return Err[Unit, CoreFail](MakeFail("CHAN_CLOSED", "通道已关闭，无法发送数据", None[CoreFail]()))
	}
	if sent {
		ch.mu.Unlock()
		return Ok[Unit, CoreFail](Unit{})
	}
	if TaskIsCancelled(ctx) {
		ch.mu.Unlock()
		return Err[Unit, CoreFail](cancelFail(ctx, "向通道发送时任务已取消或超时"))
	}
	if timeoutMs.IsSome() && timeoutMs.Unwrap() == 0 {
		ch.mu.Unlock()
		return Err[Unit, CoreFail](MakeFail("CHAN_TIMEOUT", "向通道发送超时", None[CoreFail]()))
	}
	tok := newWaitToken()
	waiter := &chanSender[T]{val: val, tok: tok, caseIdx: 0}
	ch.sendWait = append(ch.sendWait, waiter)
	ch.mu.Unlock()

	ready, cancelled, _ := waitOnToken(ctx, tok, timeoutMs)
	if !ready {
		ch.mu.Lock()
		ch.removeSenderLocked(waiter)
		ch.mu.Unlock()
		if cancelled {
			return Err[Unit, CoreFail](cancelFail(ctx, "向通道发送时任务已取消或超时"))
		}
		return Err[Unit, CoreFail](MakeFail("CHAN_TIMEOUT", "向通道发送超时", None[CoreFail]()))
	}
	if !waiter.delivered {
		return Err[Unit, CoreFail](MakeFail("CHAN_CLOSED", "通道在发送期间被关闭", None[CoreFail]()))
	}
	return Ok[Unit, CoreFail](Unit{})
}

func SyncChanRecv[T any](ctx context.Context, ch *SyncChan[T], timeoutMs Opt[int64]) Res[Opt[T], CoreFail] {
	if timeoutMs.IsSome() && timeoutMs.Unwrap() < 0 {
		return Err[Opt[T], CoreFail](MakeFail("CHAN_INVALID_TIMEOUT", fmt.Sprintf("timeout_ms 不能为负数: %d", timeoutMs.Unwrap()), None[CoreFail]()))
	}
	ch.mu.Lock()
	v, gotVal, closed := ch.tryRecvLocked()
	if gotVal {
		ch.mu.Unlock()
		return Ok[Opt[T], CoreFail](Some(v))
	}
	if closed {
		ch.mu.Unlock()
		return Ok[Opt[T], CoreFail](None[T]())
	}
	if TaskIsCancelled(ctx) {
		ch.mu.Unlock()
		return Err[Opt[T], CoreFail](cancelFail(ctx, "从通道接收时任务已取消或超时"))
	}
	if timeoutMs.IsSome() && timeoutMs.Unwrap() == 0 {
		ch.mu.Unlock()
		return Err[Opt[T], CoreFail](MakeFail("CHAN_TIMEOUT", "从通道接收超时", None[CoreFail]()))
	}
	tok := newWaitToken()
	waiter := &chanReceiver[T]{tok: tok, caseIdx: 0}
	ch.recvWait = append(ch.recvWait, waiter)
	ch.mu.Unlock()

	ready, cancelled, _ := waitOnToken(ctx, tok, timeoutMs)
	if !ready {
		ch.mu.Lock()
		ch.removeReceiverLocked(waiter)
		ch.mu.Unlock()
		if cancelled {
			return Err[Opt[T], CoreFail](cancelFail(ctx, "从通道接收时任务已取消或超时"))
		}
		return Err[Opt[T], CoreFail](MakeFail("CHAN_TIMEOUT", "从通道接收超时", None[CoreFail]()))
	}
	if !waiter.ok {
		return Ok[Opt[T], CoreFail](None[T]())
	}
	return Ok[Opt[T], CoreFail](Some(waiter.val))
}
