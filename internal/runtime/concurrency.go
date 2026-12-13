package runtime

import (
	"context"
	"dado/internal/checker"
	"dado/internal/loader"
	"errors"
	"fmt"
	"sync"
	"sync/atomic"
	"time"
)

// errTaskCancelled 表示协作式取消信号（由任务组边界或可阻塞原语转为结构化 core.Fail）
var errTaskCancelled = errors.New("task cancelled")

type taskGroup struct {
	ctx     context.Context
	cancel  context.CancelFunc
	wg      sync.WaitGroup
	timedUp func() bool

	mu       sync.Mutex
	closed   bool
	firstErr Value
	jobs     []*taskJob
}

func (g *taskGroup) recordFirstErr(errVal Value) {
	frozen := Freeze(errVal)
	g.mu.Lock()
	if g.firstErr == nil {
		g.firstErr = frozen
	}
	g.mu.Unlock()
}

func (g *taskGroup) getFirstErr() Value {
	g.mu.Lock()
	defer g.mu.Unlock()
	if g.firstErr == nil {
		return nil
	}
	return g.firstErr
}

func (g *taskGroup) isClosed() bool {
	g.mu.Lock()
	c := g.closed
	g.mu.Unlock()
	return c
}

type taskJob struct {
	done             chan struct{}
	res              Value // *ResVal（关闭 done 前写入）
	aborted          bool  // 子任务触发硬中止/panic（关闭 done 前写入）
	failFast         bool
	failedBeforeExit bool        // fail_fast 子任务在任务组正常退出前主动失败
	observed         atomic.Bool // task.await 已观测到最终结果
}

type syncBox struct {
	mu  sync.Mutex
	val Value
}

type chanSender struct {
	val  Value
	done chan bool // true = 已送达，false = 通道已关闭
}

type chanRecvResult struct {
	val Value
	ok  bool
}

type chanReceiver struct {
	done chan chanRecvResult
}

type syncChan struct {
	mu       sync.Mutex
	closed   bool
	cap      int
	buf      []Value
	sendWait []*chanSender
	recvWait []*chanReceiver
}

func (c *syncChan) removeSenderLocked(target *chanSender) bool {
	for i, s := range c.sendWait {
		if s == target {
			c.sendWait = append(c.sendWait[:i], c.sendWait[i+1:]...)
			return true
		}
	}
	return false
}

func (c *syncChan) removeReceiverLocked(target *chanReceiver) bool {
	for i, r := range c.recvWait {
		if r == target {
			c.recvWait = append(c.recvWait[:i], c.recvWait[i+1:]...)
			return true
		}
	}
	return false
}

func (c *syncChan) closeChan() {
	c.mu.Lock()
	if !c.closed {
		c.closed = true
		for _, s := range c.sendWait {
			s.done <- false
		}
		c.sendWait = nil
		for _, r := range c.recvWait {
			r.done <- chanRecvResult{ok: false}
		}
		c.recvWait = nil
	}
	c.mu.Unlock()
}

func (rt *Runtime) newHandleID(prefix string) string {
	n := rt.shared.handleSeq.Add(1)
	return fmt.Sprintf("%s_%d", prefix, n)
}

func (rt *Runtime) isCancelled() bool {
	return rt.Ctx != nil && rt.Ctx.Err() != nil
}

func (rt *Runtime) cancelFail(msg string) *RecordVal {
	if rt.Ctx != nil && errors.Is(rt.Ctx.Err(), context.DeadlineExceeded) {
		return MakeCoreFail("TASK_TIMEOUT", msg, nil)
	}
	return MakeCoreFail("TASK_CANCELLED", msg, nil)
}

func isCancelFailVal(v Value) bool {
	failRec, isRec := v.(*RecordVal)
	if !isRec || failRec.TypeName != "core.Fail" {
		return false
	}
	codeVal, ok := failRec.Fields["code"].(*StrVal)
	return ok && codeVal.V == "TASK_CANCELLED"
}

func (rt *Runtime) callConcurrencyPrimitive(name string, args map[string]Value) (Value, bool, error) {
	switch name {
	case "task.scope":
		v, err := rt.primTaskScope(args["body"].(*FnVal), args["timeout_ms"].(*IntVal).V)
		return v, true, err
	case "task.spawn":
		ff := false
		if b, ok := args["fail_fast"].(*BoolVal); ok {
			ff = b.V
		}
		v, err := rt.primTaskSpawn(args["group"].(*HandleVal), args["work"].(*FnVal), ff)
		return v, true, err
	case "task.await":
		v, err := rt.primTaskAwait(args["job"].(*HandleVal))
		return v, true, err
	case "task.cancel":
		grp := args["group"].(*HandleVal).Data.(*taskGroup)
		grp.cancel()
		return Unit, true, nil
	case "task.is_cancelled":
		return &BoolVal{V: rt.isCancelled()}, true, nil
	case "task.sleep_ms":
		v, err := rt.primTaskSleepMs(args["ms"].(*IntVal).V)
		return v, true, err
	case "sync.box_new":
		box := &syncBox{val: Freeze(args["val"])}
		return &HandleVal{PackageID: loader.PkgStdlib, TypeName: "sync.Box", ID: rt.newHandleID("box"), Data: box}, true, nil
	case "sync.box_update":
		v, err := rt.primSyncBoxUpdate(args["box"].(*HandleVal), args["f"].(*FnVal))
		return v, true, err
	case "sync.chan_new":
		capN := args["cap"].(*IntVal).V
		if capN < 0 {
			capN = 0
		}
		if capN > 65536 {
			capN = 65536
		}
		c := &syncChan{cap: int(capN)}
		return &HandleVal{PackageID: loader.PkgStdlib, TypeName: "sync.Chan", ID: rt.newHandleID("chan"), Data: c}, true, nil
	case "sync.chan_send":
		v, err := rt.primSyncChanSend(args["ch"].(*HandleVal), args["val"])
		return v, true, err
	case "sync.chan_recv":
		v, err := rt.primSyncChanRecv(args["ch"].(*HandleVal))
		return v, true, err
	case "sync.chan_close":
		c := args["ch"].(*HandleVal).Data.(*syncChan)
		c.closeChan()
		return Unit, true, nil
	}
	return nil, false, nil
}

// primTaskScope 落实包工头责任制与硬中止隔离边界（规范 6.1）
func (rt *Runtime) primTaskScope(body *FnVal, timeoutMs int64) (Value, error) {
	parentCtx := rt.Ctx
	if parentCtx == nil {
		parentCtx = context.Background()
	}
	var ctx context.Context
	var cancel context.CancelFunc
	if timeoutMs > 0 {
		ctx, cancel = context.WithTimeout(parentCtx, time.Duration(timeoutMs)*time.Millisecond)
	} else {
		ctx, cancel = context.WithCancel(parentCtx)
	}
	grp := &taskGroup{
		ctx:    ctx,
		cancel: cancel,
		timedUp: func() bool {
			return errors.Is(ctx.Err(), context.DeadlineExceeded)
		},
	}
	scopeHandle := &HandleVal{
		PackageID: loader.PkgStdlib,
		TypeName:  "task.Group",
		ID:        rt.newHandleID("group"),
		Data:      grp,
	}

	childRT := rt.withCtx(ctx)
	var out Value
	var bodyErr error

	// 执行任务组主体并捕获内部 Go panic（硬中止隔离）
	func() {
		defer func() {
			if r := recover(); r != nil {
				bodyErr = fmt.Errorf("任务组内触发异常: %v", r)
			}
		}()
		// 无论正常返回、? 提前退出、超时还是硬中止，先置 closed 拒绝逃逸派生，再取消并等待全部子任务彻底关停
		defer func() {
			grp.mu.Lock()
			grp.closed = true
			grp.mu.Unlock()
			cancel()
			grp.wg.Wait()
		}()
		out, bodyErr = childRT.invokeFnSingleArg(body, scopeHandle)
	}()

	if bodyErr != nil {
		if errors.Is(bodyErr, errTaskCancelled) {
			return &ResVal{IsOk: false, Val: childRT.cancelFail("任务组已取消或超时")}, nil
		}
		return &ResVal{
			IsOk: false,
			Val:  MakeCoreFail("TASK_ABORTED", fmt.Sprintf("任务组捕获硬中止: %v", bodyErr), nil),
		}, nil
	}
	if rv, ok := out.(*ResVal); ok {
		if !rv.IsOk {
			if isCancelFailVal(rv.Val) {
				if rootErr := grp.getFirstErr(); rootErr != nil {
					return &ResVal{IsOk: false, Val: rootErr}, nil
				}
			}
			return rv, nil
		}
		if unobsErr := grp.unobservedChildError(); unobsErr != nil {
			return unobsErr, nil
		}
		return rv, nil
	}
	if unobsErr := grp.unobservedChildError(); unobsErr != nil {
		return unobsErr, nil
	}
	return &ResVal{IsOk: true, Val: out}, nil
}

// unobservedChildError 在全部子任务结束后检查是否存在未被 await 观测到的硬中止或 fail_fast 失败
func (g *taskGroup) unobservedChildError() *ResVal {
	for _, j := range g.jobs {
		if !j.observed.Load() && j.aborted {
			if rv, ok := j.res.(*ResVal); ok && !rv.IsOk {
				return rv
			}
		}
	}
	for _, j := range g.jobs {
		if !j.observed.Load() && j.failFast && j.failedBeforeExit {
			if rv, ok := j.res.(*ResVal); ok && !rv.IsOk {
				return rv
			}
		}
	}
	return nil
}

// primTaskSpawn 在指定任务组内派生子任务（硬中止与 panic 隔离为结构化 core.Fail）
func (rt *Runtime) primTaskSpawn(scopeHandle *HandleVal, work *FnVal, failFast bool) (Value, error) {
	grp := scopeHandle.Data.(*taskGroup)
	grp.mu.Lock()
	if grp.closed {
		grp.mu.Unlock()
		job := &taskJob{
			done:     make(chan struct{}),
			failFast: failFast,
			res:      &ResVal{IsOk: false, Val: MakeCoreFail("TASK_CANCELLED", "任务组已关闭，禁止向已退出任务组派生新子任务", nil)},
		}
		close(job.done)
		return &HandleVal{
			PackageID: loader.PkgStdlib,
			TypeName:  "task.Job",
			ID:        rt.newHandleID("job"),
			Data:      job,
		}, nil
	}
	job := &taskJob{done: make(chan struct{}), failFast: failFast}
	grp.jobs = append(grp.jobs, job)
	grp.wg.Add(1)
	grp.mu.Unlock()

	childRT := rt.withCtx(grp.ctx)
	go func() {
		defer grp.wg.Done()
		defer close(job.done)

		var out Value
		var runErr error
		func() {
			defer func() {
				if r := recover(); r != nil {
					runErr = fmt.Errorf("子任务异常: %v", r)
				}
			}()
			out, runErr = childRT.invokeFn(work, map[string]Value{}, nil, nil)
		}()

		if runErr != nil {
			if errors.Is(runErr, errTaskCancelled) {
				job.res = &ResVal{IsOk: false, Val: childRT.cancelFail("子任务响应取消或超时")}
			} else {
				job.aborted = true
				job.res = &ResVal{
					IsOk: false,
					Val:  MakeCoreFail("TASK_ABORTED", fmt.Sprintf("子任务触发硬中止: %v", runErr), nil),
				}
			}
			if failFast {
				if job.aborted || !grp.isClosed() {
					job.failedBeforeExit = true
					grp.recordFirstErr(job.res.(*ResVal).Val)
				}
				grp.cancel()
			}
			return
		}
		if rv, ok := out.(*ResVal); ok {
			job.res = Freeze(rv)
			if failFast && !rv.IsOk {
				if !isCancelFailVal(rv.Val) || !grp.isClosed() {
					job.failedBeforeExit = true
					grp.recordFirstErr(rv.Val)
				}
				grp.cancel()
			}
			return
		}
		job.res = Freeze(&ResVal{IsOk: true, Val: out})
	}()

	return &HandleVal{
		PackageID: loader.PkgStdlib,
		TypeName:  "task.Job",
		ID:        rt.newHandleID("job"),
		Data:      job,
	}, nil
}

func (rt *Runtime) primTaskAwait(jobHandle *HandleVal) (Value, error) {
	job := jobHandle.Data.(*taskJob)
	// 非阻塞优先检查：已完成的结果绝不被 select 随机丢弃
	select {
	case <-job.done:
		job.observed.Store(true)
		return job.res, nil
	default:
	}
	if rt.Ctx != nil {
		select {
		case <-job.done:
			job.observed.Store(true)
			return job.res, nil
		case <-rt.Ctx.Done():
			return &ResVal{IsOk: false, Val: rt.cancelFail("等待子任务时收到取消/超时信号")}, nil
		}
	}
	<-job.done
	job.observed.Store(true)
	return job.res, nil
}

func (rt *Runtime) primTaskSleepMs(ms int64) (Value, error) {
	if ms <= 0 {
		if rt.isCancelled() {
			return &ResVal{IsOk: false, Val: rt.cancelFail("休眠前任务已取消")}, nil
		}
		return &ResVal{IsOk: true, Val: Unit}, nil
	}
	timer := time.NewTimer(time.Duration(ms) * time.Millisecond)
	defer timer.Stop()
	if rt.Ctx != nil {
		select {
		case <-timer.C:
			return &ResVal{IsOk: true, Val: Unit}, nil
		case <-rt.Ctx.Done():
			return &ResVal{IsOk: false, Val: rt.cancelFail("休眠被任务组取消/超时中断")}, nil
		}
	}
	<-timer.C
	return &ResVal{IsOk: true, Val: Unit}, nil
}

// primSyncBoxUpdate 授予独占 mut 回调访问：正常/业务 err 返回提交修改，遇硬中止/panic 解锁并 O(1) 回滚至冻结快照（规范 6.1）
func (rt *Runtime) primSyncBoxUpdate(boxHandle *HandleVal, fn *FnVal) (Value, error) {
	box := boxHandle.Data.(*syncBox)
	box.mu.Lock()
	defer box.mu.Unlock()

	snapshot := Freeze(box.val)
	holderEnv := NewEnv(nil)
	holderEnv.Define("__box_val", snapshot)

	names := rt.paramNamesOf(fn)
	pName := "val"
	if len(names) > 0 {
		pName = names[0]
	}
	argsMap := map[string]Value{pName: snapshot}
	mutTargets := map[string]*mutTarget{
		pName: {env: holderEnv, root: "__box_val"},
	}

	var res Value
	var runErr error
	panicked := false
	var panicVal any
	func() {
		defer func() {
			if r := recover(); r != nil {
				panicked = true
				panicVal = r
			}
		}()
		res, runErr = rt.invokeFn(fn, argsMap, mutTargets, nil)
	}()

	if panicked {
		// 硬中止/panic：O(1) 回滚至冻结的进入前快照
		box.val = snapshot
		return nil, fmt.Errorf("[SYNC_BOX_ABORT] sync.box_update 回调异常并已回滚: %v", panicVal)
	}
	if runErr != nil {
		// 硬中止（list.at 越界、整数溢出、除零、取消等）：O(1) 回滚至进入前完好快照
		box.val = snapshot
		return nil, runErr
	}
	// 正常返回或业务 err(...) 均提交修改，提交前冻结确保跨协程只读共享安全
	if updated, ok := holderEnv.Get("__box_val"); ok {
		box.val = Freeze(updated)
	}
	return Freeze(res), nil
}

func (rt *Runtime) primSyncChanSend(chHandle *HandleVal, val Value) (Value, error) {
	c := chHandle.Data.(*syncChan)
	frozen := Freeze(val)

	c.mu.Lock()
	if c.closed {
		c.mu.Unlock()
		return &ResVal{IsOk: false, Val: MakeCoreFail("CHAN_CLOSED", "无法向已关闭的 sync.Chan 发送消息", nil)}, nil
	}
	// 非阻塞优先路径：有等待接收者或缓冲区未满时直接投递
	if len(c.recvWait) > 0 {
		r := c.recvWait[0]
		c.recvWait = c.recvWait[1:]
		r.done <- chanRecvResult{val: frozen, ok: true}
		c.mu.Unlock()
		return &ResVal{IsOk: true, Val: Unit}, nil
	}
	if len(c.buf) < c.cap {
		c.buf = append(c.buf, frozen)
		c.mu.Unlock()
		return &ResVal{IsOk: true, Val: Unit}, nil
	}
	if rt.Ctx != nil && rt.Ctx.Err() != nil {
		c.mu.Unlock()
		return &ResVal{IsOk: false, Val: rt.cancelFail("向 sync.Chan 发送消息时被取消/超时")}, nil
	}
	w := &chanSender{val: frozen, done: make(chan bool, 1)}
	c.sendWait = append(c.sendWait, w)
	c.mu.Unlock()

	select {
	case sent := <-w.done:
		if !sent {
			return &ResVal{IsOk: false, Val: MakeCoreFail("CHAN_CLOSED", "sync.Chan 在发送期间被关闭", nil)}, nil
		}
		return &ResVal{IsOk: true, Val: Unit}, nil
	default:
	}

	if rt.Ctx != nil {
		select {
		case sent := <-w.done:
			if !sent {
				return &ResVal{IsOk: false, Val: MakeCoreFail("CHAN_CLOSED", "sync.Chan 在发送期间被关闭", nil)}, nil
			}
			return &ResVal{IsOk: true, Val: Unit}, nil
		case <-rt.Ctx.Done():
			c.mu.Lock()
			removed := c.removeSenderLocked(w)
			c.mu.Unlock()
			if !removed {
				sent := <-w.done
				if !sent {
					return &ResVal{IsOk: false, Val: MakeCoreFail("CHAN_CLOSED", "sync.Chan 在发送期间被关闭", nil)}, nil
				}
				return &ResVal{IsOk: true, Val: Unit}, nil
			}
			return &ResVal{IsOk: false, Val: rt.cancelFail("向 sync.Chan 发送消息时被取消/超时")}, nil
		}
	}
	sent := <-w.done
	if !sent {
		return &ResVal{IsOk: false, Val: MakeCoreFail("CHAN_CLOSED", "sync.Chan 在发送期间被关闭", nil)}, nil
	}
	return &ResVal{IsOk: true, Val: Unit}, nil
}

func (rt *Runtime) primSyncChanRecv(chHandle *HandleVal) (Value, error) {
	c := chHandle.Data.(*syncChan)

	c.mu.Lock()
	if len(c.buf) > 0 {
		v := c.buf[0]
		c.buf[0] = nil
		c.buf = c.buf[1:]
		if len(c.buf) == 0 {
			c.buf = c.buf[:0]
		}
		if len(c.sendWait) > 0 {
			s := c.sendWait[0]
			c.sendWait = c.sendWait[1:]
			c.buf = append(c.buf, s.val)
			s.done <- true
		}
		c.mu.Unlock()
		return &ResVal{IsOk: true, Val: &OptVal{IsSome: true, Val: v}}, nil
	}
	if len(c.sendWait) > 0 {
		s := c.sendWait[0]
		c.sendWait = c.sendWait[1:]
		v := s.val
		s.done <- true
		c.mu.Unlock()
		return &ResVal{IsOk: true, Val: &OptVal{IsSome: true, Val: v}}, nil
	}
	if c.closed {
		c.mu.Unlock()
		return &ResVal{IsOk: true, Val: &OptVal{IsSome: false}}, nil
	}
	if rt.Ctx != nil && rt.Ctx.Err() != nil {
		c.mu.Unlock()
		return &ResVal{IsOk: false, Val: rt.cancelFail("从 sync.Chan 接收消息时被取消/超时")}, nil
	}
	r := &chanReceiver{done: make(chan chanRecvResult, 1)}
	c.recvWait = append(c.recvWait, r)
	c.mu.Unlock()

	select {
	case res := <-r.done:
		if !res.ok {
			return &ResVal{IsOk: true, Val: &OptVal{IsSome: false}}, nil
		}
		return &ResVal{IsOk: true, Val: &OptVal{IsSome: true, Val: res.val}}, nil
	default:
	}

	if rt.Ctx != nil {
		select {
		case res := <-r.done:
			if !res.ok {
				return &ResVal{IsOk: true, Val: &OptVal{IsSome: false}}, nil
			}
			return &ResVal{IsOk: true, Val: &OptVal{IsSome: true, Val: res.val}}, nil
		case <-rt.Ctx.Done():
			c.mu.Lock()
			removed := c.removeReceiverLocked(r)
			c.mu.Unlock()
			if !removed {
				res := <-r.done
				if !res.ok {
					return &ResVal{IsOk: true, Val: &OptVal{IsSome: false}}, nil
				}
				return &ResVal{IsOk: true, Val: &OptVal{IsSome: true, Val: res.val}}, nil
			}
			return &ResVal{IsOk: false, Val: rt.cancelFail("从 sync.Chan 接收消息时被取消/超时")}, nil
		}
	}
	res := <-r.done
	if !res.ok {
		return &ResVal{IsOk: true, Val: &OptVal{IsSome: false}}, nil
	}
	return &ResVal{IsOk: true, Val: &OptVal{IsSome: true, Val: res.val}}, nil
}

// isStdlibHandleType 返回内置并发句柄类型集合（供 checker 标记 IsHandle）
func init() {
	_ = checker.TypeUnit
}
