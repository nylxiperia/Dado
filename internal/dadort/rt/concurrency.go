package dado_rt

import (
	"context"
	"errors"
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

type jobStatus interface {
	isObserved() bool
	isAborted() bool
	isFailFastFailed() bool
	errFail() (CoreFail, bool)
}

type TaskGroup struct {
	ctx     context.Context
	cancel  context.CancelFunc
	wg      sync.WaitGroup
	timedUp func() bool

	mu       sync.Mutex
	closed   bool
	firstErr *CoreFail
	jobs     []jobStatus
}

func (g *TaskGroup) DadoDebugStr() string { return "<handle task.Group>" }
func (g *TaskGroup) DadoString() string   { return "<handle task.Group>" }
func (g *TaskGroup) DadoFreeze()          {}

func (g *TaskGroup) recordFirstErr(f CoreFail) {
	FreezeVal(f)
	g.mu.Lock()
	if g.firstErr == nil {
		cp := f
		g.firstErr = &cp
	}
	g.mu.Unlock()
}

func (g *TaskGroup) getFirstErr() *CoreFail {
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
	done             chan struct{}
	res              Res[T, CoreFail]
	aborted          bool
	failFast         bool
	failedBeforeExit bool
	observed         atomic.Bool
}

func (j *TaskJob[T]) DadoDebugStr() string  { return "<handle task.Job>" }
func (j *TaskJob[T]) DadoString() string    { return "<handle task.Job>" }
func (j *TaskJob[T]) DadoFreeze()           {}
func (j *TaskJob[T]) isObserved() bool      { return j.observed.Load() }
func (j *TaskJob[T]) isAborted() bool       { return j.aborted }
func (j *TaskJob[T]) isFailFastFailed() bool { return j.failFast && j.failedBeforeExit }
func (j *TaskJob[T]) errFail() (CoreFail, bool) {
	if !j.res.IsOk() {
		return j.res.UnwrapErr(), true
	}
	return CoreFail{}, false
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
		var unobservedAbort *CoreFail
		var unobservedFailFast *CoreFail
		grp.mu.Lock()
		jobs := append([]jobStatus(nil), grp.jobs...)
		grp.mu.Unlock()
		for _, j := range jobs {
			if j.isObserved() {
				continue
			}
			if f, isErr := j.errFail(); isErr {
				if j.isAborted() && unobservedAbort == nil {
					cp := f
					unobservedAbort = &cp
				} else if j.isFailFastFailed() && unobservedFailFast == nil {
					cp := f
					unobservedFailFast = &cp
				}
			}
		}
		if unobservedAbort != nil {
			return Err[T, CoreFail](*unobservedAbort)
		}
		if unobservedFailFast != nil {
			return Err[T, CoreFail](*unobservedFailFast)
		}
		return out
	}

	if fe := grp.getFirstErr(); fe != nil {
		if out.UnwrapErr().F_code == "TASK_CANCELLED" {
			return Err[T, CoreFail](*fe)
		}
	}
	if grp.timedUp() && out.UnwrapErr().F_code == "TASK_CANCELLED" {
		return Err[T, CoreFail](MakeFail("TASK_TIMEOUT", "任务组执行超时", None[CoreFail]()))
	}
	return out
}

func TaskSpawn[T any](_ context.Context, group *TaskGroup, work func(context.Context) Res[T, CoreFail], failFast bool) *TaskJob[T] {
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
	group.wg.Add(1)
	group.jobs = append(group.jobs, job)
	group.mu.Unlock()

	go func() {
		defer group.wg.Done()
		defer close(job.done)

		var out Res[T, CoreFail]
		var abortMsg *string
		func() {
			defer func() {
				if r := recover(); r != nil {
					s := FormatAbort(r)
					abortMsg = &s
				}
			}()
			out = work(WithFreshDepth(group.ctx))
		}()

		if abortMsg != nil {
			fail := MakeFail("TASK_ABORTED", *abortMsg, None[CoreFail]())
			job.aborted = true
			job.res = Err[T, CoreFail](fail)
			if failFast {
				group.recordFirstErr(fail)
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
				job.failedBeforeExit = true
				group.recordFirstErr(out.UnwrapErr())
			}
			group.cancel()
		}
	}()
	return job
}

func TaskAwait[T any](ctx context.Context, job *TaskJob[T]) Res[T, CoreFail] {
	select {
	case <-job.done:
		job.observed.Store(true)
		return job.res
	default:
	}
	if ctx != nil {
		select {
		case <-job.done:
			job.observed.Store(true)
			return job.res
		case <-ctx.Done():
			select {
			case <-job.done:
				job.observed.Store(true)
				return job.res
			default:
				return Err[T, CoreFail](cancelFail(ctx, "等待子任务时已被取消或超时"))
			}
		}
	}
	<-job.done
	job.observed.Store(true)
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

// ---------- sync.Box[T] (O(1) 拷贝 + panic 自动回滚) ----------

type SyncBox[T any] struct {
	mu  sync.Mutex
	val T
}

func (b *SyncBox[T]) DadoDebugStr() string { return "<handle sync.Box>" }
func (b *SyncBox[T]) DadoString() string   { return "<handle sync.Box>" }
func (b *SyncBox[T]) DadoFreeze()          {}

func SyncBoxNew[T any](_ context.Context, val T) *SyncBox[T] {
	FreezeVal(val)
	return &SyncBox[T]{val: val}
}

func SyncBoxUpdate[T any, R any](ctx context.Context, box *SyncBox[T], f func(context.Context, *T) R) R {
	box.mu.Lock()
	defer box.mu.Unlock()
	tmp := box.val // 值拷贝；底层 List/Map 已冻结，遇硬中止直接丢弃 tmp 即 O(1) 回滚
	res := f(ctx, &tmp)
	FreezeVal(tmp)
	box.val = tmp
	FreezeVal(res)
	return res
}

// ---------- sync.Chan[T] (无数据竞态互斥队列，支持取消与关闭) ----------

type chanSender[T any] struct {
	val  T
	done chan bool
}

type chanRecvResult[T any] struct {
	val T
	ok  bool
}

type chanReceiver[T any] struct {
	done chan chanRecvResult[T]
}

type SyncChan[T any] struct {
	mu       sync.Mutex
	closed   bool
	cap      int
	buf      []T
	sendWait []*chanSender[T]
	recvWait []*chanReceiver[T]
}

func (c *SyncChan[T]) DadoDebugStr() string { return "<handle sync.Chan>" }
func (c *SyncChan[T]) DadoString() string   { return "<handle sync.Chan>" }
func (c *SyncChan[T]) DadoFreeze()          {}

func SyncChanNew[T any](_ context.Context, capN int64) *SyncChan[T] {
	if capN < 0 {
		capN = 0
	}
	if capN > 65536 {
		capN = 65536
	}
	return &SyncChan[T]{cap: int(capN)}
}

func (c *SyncChan[T]) removeSenderLocked(target *chanSender[T]) bool {
	for i, s := range c.sendWait {
		if s == target {
			c.sendWait = append(c.sendWait[:i], c.sendWait[i+1:]...)
			return true
		}
	}
	return false
}

func (c *SyncChan[T]) removeReceiverLocked(target *chanReceiver[T]) bool {
	for i, r := range c.recvWait {
		if r == target {
			c.recvWait = append(c.recvWait[:i], c.recvWait[i+1:]...)
			return true
		}
	}
	return false
}

func SyncChanClose[T any](_ context.Context, ch *SyncChan[T]) Unit {
	ch.mu.Lock()
	if !ch.closed {
		ch.closed = true
		for _, s := range ch.sendWait {
			s.done <- false
		}
		ch.sendWait = nil
		for _, r := range ch.recvWait {
			r.done <- chanRecvResult[T]{ok: false}
		}
		ch.recvWait = nil
	}
	ch.mu.Unlock()
	return Unit{}
}

func SyncChanSend[T any](ctx context.Context, ch *SyncChan[T], val T) Res[Unit, CoreFail] {
	FreezeVal(val)
	if TaskIsCancelled(ctx) {
		return Err[Unit, CoreFail](cancelFail(ctx, "发送至通道前任务已取消"))
	}
	ch.mu.Lock()
	if ch.closed {
		ch.mu.Unlock()
		return Err[Unit, CoreFail](MakeFail("CHAN_CLOSED", "通道已关闭，无法发送数据", None[CoreFail]()))
	}
	if len(ch.recvWait) > 0 {
		r := ch.recvWait[0]
		ch.recvWait = ch.recvWait[1:]
		ch.mu.Unlock()
		r.done <- chanRecvResult[T]{val: val, ok: true}
		return Ok[Unit, CoreFail](Unit{})
	}
	if len(ch.buf) < ch.cap {
		ch.buf = append(ch.buf, val)
		ch.mu.Unlock()
		return Ok[Unit, CoreFail](Unit{})
	}
	waiter := &chanSender[T]{val: val, done: make(chan bool, 1)}
	ch.sendWait = append(ch.sendWait, waiter)
	ch.mu.Unlock()

	select {
	case delivered := <-waiter.done:
		if !delivered {
			return Err[Unit, CoreFail](MakeFail("CHAN_CLOSED", "通道已关闭，无法发送数据", None[CoreFail]()))
		}
		return Ok[Unit, CoreFail](Unit{})
	default:
	}

	if ctx != nil {
		select {
		case delivered := <-waiter.done:
			if !delivered {
				return Err[Unit, CoreFail](MakeFail("CHAN_CLOSED", "通道已关闭，无法发送数据", None[CoreFail]()))
			}
			return Ok[Unit, CoreFail](Unit{})
		case <-ctx.Done():
			ch.mu.Lock()
			removed := ch.removeSenderLocked(waiter)
			ch.mu.Unlock()
			if removed {
				return Err[Unit, CoreFail](cancelFail(ctx, "发送至通道时任务已取消"))
			}
			if !<-waiter.done {
				return Err[Unit, CoreFail](MakeFail("CHAN_CLOSED", "通道已关闭，无法发送数据", None[CoreFail]()))
			}
			return Ok[Unit, CoreFail](Unit{})
		}
	}
	if !<-waiter.done {
		return Err[Unit, CoreFail](MakeFail("CHAN_CLOSED", "通道已关闭，无法发送数据", None[CoreFail]()))
	}
	return Ok[Unit, CoreFail](Unit{})
}

func SyncChanRecv[T any](ctx context.Context, ch *SyncChan[T]) Res[Opt[T], CoreFail] {
	ch.mu.Lock()
	if len(ch.buf) > 0 {
		v := ch.buf[0]
		ch.buf = ch.buf[1:]
		if len(ch.sendWait) > 0 {
			s := ch.sendWait[0]
			ch.sendWait = ch.sendWait[1:]
			ch.buf = append(ch.buf, s.val)
			ch.mu.Unlock()
			s.done <- true
			return Ok[Opt[T], CoreFail](Some(v))
		}
		ch.mu.Unlock()
		return Ok[Opt[T], CoreFail](Some(v))
	}
	if len(ch.sendWait) > 0 {
		s := ch.sendWait[0]
		ch.sendWait = ch.sendWait[1:]
		ch.mu.Unlock()
		s.done <- true
		return Ok[Opt[T], CoreFail](Some(s.val))
	}
	if ch.closed {
		ch.mu.Unlock()
		return Ok[Opt[T], CoreFail](None[T]())
	}
	if TaskIsCancelled(ctx) {
		ch.mu.Unlock()
		return Err[Opt[T], CoreFail](cancelFail(ctx, "从通道接收前任务已取消"))
	}
	waiter := &chanReceiver[T]{done: make(chan chanRecvResult[T], 1)}
	ch.recvWait = append(ch.recvWait, waiter)
	ch.mu.Unlock()

	if ctx != nil {
		select {
		case res := <-waiter.done:
			if !res.ok {
				return Ok[Opt[T], CoreFail](None[T]())
			}
			return Ok[Opt[T], CoreFail](Some(res.val))
		case <-ctx.Done():
			ch.mu.Lock()
			removed := ch.removeReceiverLocked(waiter)
			ch.mu.Unlock()
			if removed {
				return Err[Opt[T], CoreFail](cancelFail(ctx, "从通道接收时任务已取消"))
			}
			res := <-waiter.done
			if !res.ok {
				return Ok[Opt[T], CoreFail](None[T]())
			}
			return Ok[Opt[T], CoreFail](Some(res.val))
		}
	}
	res := <-waiter.done
	if !res.ok {
		return Ok[Opt[T], CoreFail](None[T]())
	}
	return Ok[Opt[T], CoreFail](Some(res.val))
}
