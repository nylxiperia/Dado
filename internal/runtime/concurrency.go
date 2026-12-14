package runtime

import (
	"context"
	"dado/internal/ast"
	"dado/internal/checker"
	"dado/internal/loader"
	"errors"
	"fmt"
	"math"
	"math/rand/v2"
	"sort"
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

// errTaskCancelled 表示协作式取消信号（由任务组边界或可阻塞原语转为结构化 core.Fail）
var errTaskCancelled = errors.New("task cancelled")

const maxUnobserved = 256

const (
	overflowNone uint8 = iota
	overflowAbort
	overflowFailFast
)

type activeBoxKey struct{}

type activeBoxNode struct {
	box  *syncBox
	prev *activeBoxNode
}

func hasActiveBox(ctx context.Context, box *syncBox) bool {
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

func withActiveBox(ctx context.Context, box *syncBox) context.Context {
	if ctx == nil {
		ctx = context.Background()
	}
	prev, _ := ctx.Value(activeBoxKey{}).(*activeBoxNode)
	return context.WithValue(ctx, activeBoxKey{}, &activeBoxNode{box: box, prev: prev})
}

type unobservedFail struct {
	errVal  Value
	trace   *ErrTrace
	aborted bool
}

type taskGroup struct {
	ctx     context.Context
	cancel  context.CancelFunc
	wg      sync.WaitGroup
	timedUp func() bool

	mu                     sync.Mutex
	closed                 bool
	firstErr               Value
	firstErrTrace          *ErrTrace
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

func (g *taskGroup) recordUnobserved(jobID uint64, errVal Value, trace *ErrTrace, aborted bool) uint8 {
	frozen := Freeze(errVal)
	g.mu.Lock()
	defer g.mu.Unlock()
	if g.unobserved == nil {
		g.unobserved = make(map[uint64]unobservedFail)
	}
	if len(g.unobserved) < maxUnobserved {
		g.unobserved[jobID] = unobservedFail{errVal: frozen, trace: trace, aborted: aborted}
		return overflowNone
	}
	if aborted {
		g.overflowAbortCount++
		if g.stickyAbort == nil {
			cp := unobservedFail{errVal: frozen, trace: trace, aborted: true}
			g.stickyAbort = &cp
			g.stickyAbortJobID = jobID
			g.stickyAbortObserved = false
		}
		return overflowAbort
	}
	g.overflowFailFastCount++
	if g.stickyFailFast == nil {
		cp := unobservedFail{errVal: frozen, trace: trace, aborted: false}
		g.stickyFailFast = &cp
		g.stickyFailFastJobID = jobID
		g.stickyFailFastObserved = false
	}
	return overflowFailFast
}

func (g *taskGroup) markObserved(jobID uint64, overflowKind uint8) {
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

func (g *taskGroup) recordFirstErr(errVal Value, trace *ErrTrace) {
	frozen := Freeze(errVal)
	g.mu.Lock()
	if g.firstErr == nil {
		g.firstErr = frozen
		g.firstErrTrace = trace
	}
	g.mu.Unlock()
}

func (g *taskGroup) getFirstErr() (Value, *ErrTrace) {
	g.mu.Lock()
	defer g.mu.Unlock()
	if g.firstErr == nil {
		return nil, nil
	}
	return g.firstErr, g.firstErrTrace
}

func (g *taskGroup) isClosed() bool {
	g.mu.Lock()
	c := g.closed
	g.mu.Unlock()
	return c
}

type taskJob struct {
	id           uint64
	group        *taskGroup
	done         chan struct{}
	res          Value // *ResVal（关闭 done 前写入）
	aborted      bool  // 子任务触发硬中止/panic（关闭 done 前写入）
	failFast     bool
	overflowKind uint8       // 进入溢出区的类别（关闭 done 前写入）
	observed     atomic.Bool // task.await 仅在 <-done 成功后置位
}

type syncBox struct {
	mu  sync.RWMutex
	val Value
}

var nextSyncChanID atomic.Uint64

type waitToken struct {
	ready   chan struct{}
	claimed atomic.Bool
	winIdx  int // 仅由赢得 claimed CAS 的协程在 close(ready) 前写入
}

func newWaitToken() *waitToken {
	return &waitToken{ready: make(chan struct{}), winIdx: -1}
}

type chanSender struct {
	val       Value
	tok       *waitToken
	caseIdx   int
	delivered bool // true = 已送达，false = 通道已关闭
}

type chanReceiver struct {
	tok     *waitToken
	caseIdx int
	val     Value
	ok      bool // true = 收到值，false = 通道已关闭
}

type syncChan struct {
	id       uint64
	readOnly bool
	onClose  func()
	mu       sync.Mutex
	closed   bool
	cap      int
	buf      []Value // cap > 0 时按需分配的定长环形缓冲
	head     int
	count    int
	sendWait []*chanSender
	recvWait []*chanReceiver
}

type syncCase struct {
	isSend bool
	ch     *syncChan
	val    Value // 仅 isSend == true（已在 sync.on_send 构造时冻结）
	fn     *FnVal
}

func (c *syncChan) removeSenderLocked(target *chanSender) bool {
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

func (c *syncChan) removeReceiverLocked(target *chanReceiver) bool {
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

func (c *syncChan) removeWaitersByTokenLocked(tok *waitToken) {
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

func (c *syncChan) popLiveReceiverLocked() *chanReceiver {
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

func (c *syncChan) popLiveSenderLocked() *chanSender {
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

func (c *syncChan) trySendLocked(frozen Value) (sent bool, closed bool) {
	if c.closed {
		return false, true
	}
	if r := c.popLiveReceiverLocked(); r != nil {
		r.val = frozen
		r.ok = true
		r.tok.winIdx = r.caseIdx
		close(r.tok.ready)
		return true, false
	}
	if c.count < c.cap {
		if c.buf == nil {
			c.buf = make([]Value, c.cap)
		}
		tail := (c.head + c.count) % c.cap
		c.buf[tail] = frozen
		c.count++
		return true, false
	}
	return false, false
}

func (c *syncChan) tryRecvLocked() (val Value, gotVal bool, closed bool) {
	if c.count > 0 {
		v := c.buf[c.head]
		c.buf[c.head] = nil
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
		return nil, false, true
	}
	return nil, false, false
}

func (c *syncChan) closeLockedWake() func() {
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

func (c *syncChan) closeChan() {
	c.mu.Lock()
	cb := c.closeLockedWake()
	c.mu.Unlock()
	if cb != nil {
		cb()
	}
}

// closeChansAtomic 按全局通道 ID 去重升序加锁，原子批量关闭所有停机订阅通道（消除部分已关观察窗口）。
func closeChansAtomic(chans []*syncChan) {
	if len(chans) == 0 {
		return
	}
	sort.Slice(chans, func(i, j int) bool { return chans[i].id < chans[j].id })
	uniq := chans[:0]
	for _, ch := range chans {
		if ch != nil && (len(uniq) == 0 || uniq[len(uniq)-1].id != ch.id) {
			uniq = append(uniq, ch)
		}
	}
	for _, ch := range uniq {
		ch.mu.Lock()
	}
	for _, ch := range uniq {
		_ = ch.closeLockedWake()
	}
	for i := len(uniq) - 1; i >= 0; i-- {
		uniq[i].mu.Unlock()
	}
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
	return ok && (codeVal.V == "TASK_CANCELLED" || codeVal.V == "TASK_TIMEOUT")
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
	case "sync.box_get":
		box := args["box"].(*HandleVal).Data.(*syncBox)
		if hasActiveBox(rt.Ctx, box) {
			return nil, true, fmt.Errorf("[BOX_REENTRANT] 禁止在 sync.box_update 回调内对同一个 sync.Box 重入调用 sync.box_get")
		}
		if rt.shared.perf != nil && rt.perfFrame != nil {
			t0 := time.Now()
			box.mu.RLock()
			rt.perfRecordBoxWait(time.Since(t0).Nanoseconds())
		} else {
			box.mu.RLock()
		}
		v := box.val
		box.mu.RUnlock()
		return v, true, nil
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
		c := &syncChan{id: nextSyncChanID.Add(1), cap: int(capN)}
		return &HandleVal{PackageID: loader.PkgStdlib, TypeName: "sync.Chan", ID: rt.newHandleID("chan"), Data: c}, true, nil
	case "sync.chan_try_send":
		v, err := rt.primSyncChanTrySend(args["ch"].(*HandleVal), args["val"])
		return v, true, err
	case "sync.chan_try_recv":
		v, err := rt.primSyncChanTryRecv(args["ch"].(*HandleVal))
		return v, true, err
	case "sync.chan_send":
		tm, _ := args["timeout_ms"].(*OptVal)
		v, err := rt.primSyncChanSend(args["ch"].(*HandleVal), args["val"], tm)
		return v, true, err
	case "sync.chan_recv":
		tm, _ := args["timeout_ms"].(*OptVal)
		v, err := rt.primSyncChanRecv(args["ch"].(*HandleVal), tm)
		return v, true, err
	case "sync.chan_close":
		c := args["ch"].(*HandleVal).Data.(*syncChan)
		c.closeChan()
		return Unit, true, nil
	case "sync.on_recv":
		v, err := rt.primSyncOnRecv(args["ch"].(*HandleVal), args["f"].(*FnVal))
		return v, true, err
	case "sync.on_send":
		v, err := rt.primSyncOnSend(args["ch"].(*HandleVal), args["val"], args["f"].(*FnVal))
		return v, true, err
	case "sync.select":
		tm, _ := args["timeout_ms"].(*OptVal)
		v, err := rt.primSyncSelect(args["cases"].(*ListVal), tm)
		return v, true, err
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
		ctx, cancel = context.WithTimeout(parentCtx, clampMsDuration(timeoutMs))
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
				if rootErr, rootTrace := grp.getFirstErr(); rootErr != nil {
					return &ResVal{IsOk: false, Val: rootErr, Trace: rootTrace}, nil
				}
				if grp.timedUp() && failCodeOf(rv.Val) == "TASK_CANCELLED" {
					return &ResVal{IsOk: false, Val: MakeCoreFail("TASK_TIMEOUT", "任务组执行超时", nil)}, nil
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

func failCodeOf(v Value) string {
	if failRec, isRec := v.(*RecordVal); isRec && failRec.TypeName == "core.Fail" {
		if codeVal, ok := failRec.Fields["code"].(*StrVal); ok {
			return codeVal.V
		}
	}
	return ""
}

// unobservedChildError 在全部子任务结束后检查是否存在未被 await 观测到的硬中止或 fail_fast 失败
func (g *taskGroup) unobservedChildError() *ResVal {
	g.mu.Lock()
	defer g.mu.Unlock()
	var abortID uint64
	var abortErr Value
	var abortTrace *ErrTrace
	var ffID uint64
	var ffErr Value
	var ffTrace *ErrTrace
	for id, uf := range g.unobserved {
		if uf.aborted {
			if abortErr == nil || id < abortID {
				abortID = id
				abortErr = uf.errVal
				abortTrace = uf.trace
			}
		} else {
			if ffErr == nil || id < ffID {
				ffID = id
				ffErr = uf.errVal
				ffTrace = uf.trace
			}
		}
	}
	if abortErr != nil {
		return &ResVal{IsOk: false, Val: abortErr, Trace: abortTrace}
	}
	if g.overflowAbortCount > 0 {
		if g.stickyAbort != nil && !g.stickyAbortObserved {
			return &ResVal{IsOk: false, Val: g.stickyAbort.errVal, Trace: g.stickyAbort.trace}
		}
		return &ResVal{
			IsOk: false,
			Val:  MakeCoreFail("TASK_ABORTED", fmt.Sprintf("存在 %d 个未观测溢出硬中止子任务", g.overflowAbortCount), nil),
		}
	}
	if ffErr != nil {
		return &ResVal{IsOk: false, Val: ffErr, Trace: ffTrace}
	}
	if g.overflowFailFastCount > 0 {
		if g.stickyFailFast != nil && !g.stickyFailFastObserved {
			return &ResVal{IsOk: false, Val: g.stickyFailFast.errVal, Trace: g.stickyFailFast.trace}
		}
		return &ResVal{
			IsOk: false,
			Val:  MakeCoreFail("TASK_FAILED", fmt.Sprintf("存在 %d 个未观测溢出 fail_fast 失败子任务", g.overflowFailFastCount), nil),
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
	grp.nextJobID++
	jobID := grp.nextJobID
	job := &taskJob{id: jobID, group: grp, done: make(chan struct{}), failFast: failFast}
	grp.wg.Add(1)
	grp.mu.Unlock()

	childRT, spawnPF := rt.withCtxForSpawn(grp.ctx)
	go func() {
		defer grp.wg.Done()
		defer close(job.done)

		var out Value
		var runErr error
		func() {
			defer childRT.perfExitUnit(spawnPF)
			defer func() {
				if r := recover(); r != nil {
					runErr = fmt.Errorf("子任务异常: %v", r)
				}
			}()
			out, runErr = childRT.invokeFn(work, map[string]Value{}, nil, nil)
		}()

		if runErr != nil {
			if errors.Is(runErr, errTaskCancelled) {
				fail := childRT.cancelFail("子任务响应取消或超时")
				job.res = &ResVal{IsOk: false, Val: fail}
				if failFast {
					if !grp.isClosed() {
						job.overflowKind = grp.recordUnobserved(job.id, fail, nil, false)
						grp.recordFirstErr(fail, nil)
					}
					grp.cancel()
				}
			} else {
				fail := MakeCoreFail("TASK_ABORTED", fmt.Sprintf("子任务触发硬中止: %v", runErr), nil)
				job.aborted = true
				job.res = &ResVal{IsOk: false, Val: fail}
				// 必须在 close(job.done) 之前登记未观测硬中止（happens-before 保证）
				job.overflowKind = grp.recordUnobserved(job.id, fail, nil, true)
				if failFast {
					grp.recordFirstErr(fail, nil)
					grp.cancel()
				}
			}
			return
		}
		if rv, ok := out.(*ResVal); ok {
			frozen := Freeze(rv)
			job.res = frozen
			if failFast && !rv.IsOk {
				if !isCancelFailVal(rv.Val) || !grp.isClosed() {
					job.overflowKind = grp.recordUnobserved(job.id, rv.Val, rv.Trace, false)
					grp.recordFirstErr(rv.Val, rv.Trace)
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

func observeTaskJob(job *taskJob) {
	if job.observed.CompareAndSwap(false, true) && job.group != nil {
		job.group.markObserved(job.id, job.overflowKind)
	}
}

func (rt *Runtime) primTaskAwait(jobHandle *HandleVal) (Value, error) {
	job := jobHandle.Data.(*taskJob)
	// 非阻塞优先检查：已完成的结果绝不被 select 随机丢弃
	select {
	case <-job.done:
		observeTaskJob(job)
		return job.res, nil
	default:
	}
	if rt.Ctx != nil {
		select {
		case <-job.done:
			observeTaskJob(job)
			return job.res, nil
		case <-rt.Ctx.Done():
			select {
			case <-job.done:
				observeTaskJob(job)
				return job.res, nil
			default:
				return &ResVal{IsOk: false, Val: rt.cancelFail("等待子任务时收到取消/超时信号")}, nil
			}
		}
	}
	<-job.done
	observeTaskJob(job)
	return job.res, nil
}

func (rt *Runtime) primTaskSleepMs(ms int64) (Value, error) {
	if ms <= 0 {
		if rt.isCancelled() {
			return &ResVal{IsOk: false, Val: rt.cancelFail("休眠前任务已取消")}, nil
		}
		return &ResVal{IsOk: true, Val: Unit}, nil
	}
	timer := time.NewTimer(clampMsDuration(ms))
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
	if hasActiveBox(rt.Ctx, box) {
		return nil, fmt.Errorf("[BOX_REENTRANT] 禁止在 sync.box_update 回调内对同一个 sync.Box 重入调用 sync.box_update")
	}
	if rt.shared.perf != nil && rt.perfFrame != nil {
		t0 := time.Now()
		box.mu.Lock()
		rt.perfRecordBoxWait(time.Since(t0).Nanoseconds())
	} else {
		box.mu.Lock()
	}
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

	prevCtx := rt.Ctx
	rt.Ctx = withActiveBox(prevCtx, box)
	defer func() { rt.Ctx = prevCtx }()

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

func parseOptTimeout(tm *OptVal) (hasTimeout bool, ms int64) {
	if tm == nil || !tm.IsSome {
		return false, 0
	}
	return true, tm.Val.(*IntVal).V
}

func waitOnToken(ctx context.Context, tok *waitToken, hasTimeout bool, ms int64) (ready bool, cancelled bool, timedOut bool) {
	select {
	case <-tok.ready:
		return true, false, false
	default:
	}
	var timer *time.Timer
	var timerC <-chan time.Time
	if hasTimeout && ms > 0 {
		timer = time.NewTimer(clampMsDuration(ms))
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

func makeSendStatus(variant string) *EnumVal {
	return &EnumVal{
		PackageID: loader.PkgStdlib,
		TypeName:  "sync.SendStatus",
		Variant:   variant,
		Kind:      ast.VariantUnit,
	}
}

func makeRecvStatusUnit(variant string) *EnumVal {
	return &EnumVal{
		PackageID: loader.PkgStdlib,
		TypeName:  "sync.RecvStatus",
		Variant:   variant,
		Kind:      ast.VariantUnit,
	}
}

func makeRecvStatusVal(v Value) *EnumVal {
	return &EnumVal{
		PackageID: loader.PkgStdlib,
		TypeName:  "sync.RecvStatus",
		Variant:   "Val",
		Kind:      ast.VariantTuple,
		TupleVal:  v,
	}
}

func (rt *Runtime) primSyncChanTrySend(chHandle *HandleVal, val Value) (Value, error) {
	c := chHandle.Data.(*syncChan)
	if c.readOnly {
		return nil, fmt.Errorf("[CHAN_READONLY] 禁止向只读停机通道写入数据")
	}
	frozen := Freeze(val)
	c.mu.Lock()
	sent, closed := c.trySendLocked(frozen)
	c.mu.Unlock()
	if closed {
		return makeSendStatus("Closed"), nil
	}
	if sent {
		return makeSendStatus("Sent"), nil
	}
	return makeSendStatus("Full"), nil
}

func (rt *Runtime) primSyncChanTryRecv(chHandle *HandleVal) (Value, error) {
	c := chHandle.Data.(*syncChan)
	c.mu.Lock()
	v, gotVal, closed := c.tryRecvLocked()
	c.mu.Unlock()
	if gotVal {
		return makeRecvStatusVal(v), nil
	}
	if closed {
		return makeRecvStatusUnit("Closed"), nil
	}
	return makeRecvStatusUnit("Empty"), nil
}

func (rt *Runtime) primSyncChanSend(chHandle *HandleVal, val Value, tm *OptVal) (Value, error) {
	c := chHandle.Data.(*syncChan)
	if c.readOnly {
		return nil, fmt.Errorf("[CHAN_READONLY] 禁止向只读停机通道写入数据")
	}
	hasTimeout, ms := parseOptTimeout(tm)
	if hasTimeout && ms < 0 {
		return &ResVal{IsOk: false, Val: MakeCoreFail("CHAN_INVALID_TIMEOUT", fmt.Sprintf("timeout_ms 不能为负数: %d", ms), nil)}, nil
	}
	frozen := Freeze(val)

	c.mu.Lock()
	sent, closed := c.trySendLocked(frozen)
	if closed {
		c.mu.Unlock()
		return &ResVal{IsOk: false, Val: MakeCoreFail("CHAN_CLOSED", "通道已关闭，无法发送数据", nil)}, nil
	}
	if sent {
		c.mu.Unlock()
		return &ResVal{IsOk: true, Val: Unit}, nil
	}
	if rt.Ctx != nil && rt.Ctx.Err() != nil {
		c.mu.Unlock()
		return &ResVal{IsOk: false, Val: rt.cancelFail("向通道发送时任务已取消或超时")}, nil
	}
	if hasTimeout && ms == 0 {
		c.mu.Unlock()
		return &ResVal{IsOk: false, Val: MakeCoreFail("CHAN_TIMEOUT", "向通道发送超时", nil)}, nil
	}
	tok := newWaitToken()
	w := &chanSender{val: frozen, tok: tok, caseIdx: 0}
	c.sendWait = append(c.sendWait, w)
	c.mu.Unlock()

	ready, cancelled, _ := waitOnToken(rt.Ctx, tok, hasTimeout, ms)
	if !ready {
		c.mu.Lock()
		c.removeSenderLocked(w)
		c.mu.Unlock()
		if cancelled {
			return &ResVal{IsOk: false, Val: rt.cancelFail("向通道发送时任务已取消或超时")}, nil
		}
		return &ResVal{IsOk: false, Val: MakeCoreFail("CHAN_TIMEOUT", "向通道发送超时", nil)}, nil
	}
	if !w.delivered {
		return &ResVal{IsOk: false, Val: MakeCoreFail("CHAN_CLOSED", "通道在发送期间被关闭", nil)}, nil
	}
	return &ResVal{IsOk: true, Val: Unit}, nil
}

func (rt *Runtime) primSyncChanRecv(chHandle *HandleVal, tm *OptVal) (Value, error) {
	c := chHandle.Data.(*syncChan)
	hasTimeout, ms := parseOptTimeout(tm)
	if hasTimeout && ms < 0 {
		return &ResVal{IsOk: false, Val: MakeCoreFail("CHAN_INVALID_TIMEOUT", fmt.Sprintf("timeout_ms 不能为负数: %d", ms), nil)}, nil
	}

	c.mu.Lock()
	v, gotVal, closed := c.tryRecvLocked()
	if gotVal {
		c.mu.Unlock()
		return &ResVal{IsOk: true, Val: &OptVal{IsSome: true, Val: v}}, nil
	}
	if closed {
		c.mu.Unlock()
		return &ResVal{IsOk: true, Val: &OptVal{IsSome: false}}, nil
	}
	if rt.Ctx != nil && rt.Ctx.Err() != nil {
		c.mu.Unlock()
		return &ResVal{IsOk: false, Val: rt.cancelFail("从通道接收时任务已取消或超时")}, nil
	}
	if hasTimeout && ms == 0 {
		c.mu.Unlock()
		return &ResVal{IsOk: false, Val: MakeCoreFail("CHAN_TIMEOUT", "从通道接收超时", nil)}, nil
	}
	tok := newWaitToken()
	r := &chanReceiver{tok: tok, caseIdx: 0}
	c.recvWait = append(c.recvWait, r)
	c.mu.Unlock()

	ready, cancelled, _ := waitOnToken(rt.Ctx, tok, hasTimeout, ms)
	if !ready {
		c.mu.Lock()
		c.removeReceiverLocked(r)
		c.mu.Unlock()
		if cancelled {
			return &ResVal{IsOk: false, Val: rt.cancelFail("从通道接收时任务已取消或超时")}, nil
		}
		return &ResVal{IsOk: false, Val: MakeCoreFail("CHAN_TIMEOUT", "从通道接收超时", nil)}, nil
	}
	if !r.ok {
		return &ResVal{IsOk: true, Val: &OptVal{IsSome: false}}, nil
	}
	return &ResVal{IsOk: true, Val: &OptVal{IsSome: true, Val: r.val}}, nil
}

func (rt *Runtime) primSyncOnRecv(chHandle *HandleVal, fn *FnVal) (Value, error) {
	c := chHandle.Data.(*syncChan)
	sc := &syncCase{isSend: false, ch: c, fn: fn}
	return &HandleVal{
		PackageID: loader.PkgStdlib,
		TypeName:  "sync.Case",
		ID:        rt.newHandleID("case"),
		Data:      sc,
	}, nil
}

func (rt *Runtime) primSyncOnSend(chHandle *HandleVal, val Value, fn *FnVal) (Value, error) {
	c := chHandle.Data.(*syncChan)
	if c.readOnly {
		return nil, fmt.Errorf("[CHAN_READONLY] 禁止向只读停机通道构造发送分支")
	}
	sc := &syncCase{isSend: true, ch: c, val: Freeze(val), fn: fn}
	return &HandleVal{
		PackageID: loader.PkgStdlib,
		TypeName:  "sync.Case",
		ID:        rt.newHandleID("case"),
		Data:      sc,
	}, nil
}

func (rt *Runtime) invokeSelectCallback(fn *FnVal, arg Value) (Value, error) {
	var res Value
	var cbErr error
	panicked := false
	var panicVal any
	func() {
		defer func() {
			if r := recover(); r != nil {
				panicked = true
				panicVal = r
			}
		}()
		res, cbErr = rt.invokeFnSingleArg(fn, arg)
	}()
	if panicked {
		return nil, fmt.Errorf("[SELECT_CALLBACK_ABORT] sync.select 回调触发异常: %v", panicVal)
	}
	if cbErr != nil {
		return nil, cbErr
	}
	return &ResVal{IsOk: true, Val: &OptVal{IsSome: true, Val: Freeze(res)}}, nil
}

func (rt *Runtime) primSyncSelect(caseList *ListVal, tm *OptVal) (Value, error) {
	hasTimeout, ms := parseOptTimeout(tm)
	if hasTimeout && ms < 0 {
		return &ResVal{IsOk: false, Val: MakeCoreFail("CHAN_INVALID_TIMEOUT", fmt.Sprintf("timeout_ms 不能为负数: %d", ms), nil)}, nil
	}

	n := len(caseList.Elems)
	if n == 0 {
		if !hasTimeout {
			return &ResVal{IsOk: false, Val: MakeCoreFail("CHAN_SELECT_EMPTY", "sync.select 的分支列表不能为空", nil)}, nil
		}
		if rt.Ctx != nil && rt.Ctx.Err() != nil {
			return &ResVal{IsOk: false, Val: rt.cancelFail("sync.select 被取消或超时")}, nil
		}
		if ms == 0 {
			return &ResVal{IsOk: true, Val: &OptVal{IsSome: false}}, nil
		}
		timer := time.NewTimer(clampMsDuration(ms))
		defer timer.Stop()
		if rt.Ctx != nil {
			select {
			case <-rt.Ctx.Done():
				return &ResVal{IsOk: false, Val: rt.cancelFail("sync.select 被取消或超时")}, nil
			case <-timer.C:
				if rt.Ctx.Err() != nil {
					return &ResVal{IsOk: false, Val: rt.cancelFail("sync.select 被取消或超时")}, nil
				}
				return &ResVal{IsOk: true, Val: &OptVal{IsSome: false}}, nil
			}
		}
		<-timer.C
		return &ResVal{IsOk: true, Val: &OptVal{IsSome: false}}, nil
	}

	cases := make([]*syncCase, n)
	uniq := make([]*syncChan, 0, n)
	for i, el := range caseList.Elems {
		sc := el.(*HandleVal).Data.(*syncCase)
		cases[i] = sc
		uniq = append(uniq, sc.ch)
	}
	sort.Slice(uniq, func(i, j int) bool { return uniq[i].id < uniq[j].id })
	// 去重，彻底避免同一通道多次出现在 cases 中自锁死锁
	dedup := uniq[:0]
	for _, ch := range uniq {
		if len(dedup) == 0 || dedup[len(dedup)-1].id != ch.id {
			dedup = append(dedup, ch)
		}
	}
	uniq = dedup

	lockAll := func() {
		for _, ch := range uniq {
			ch.mu.Lock()
		}
	}
	unlockAll := func() {
		for i := len(uniq) - 1; i >= 0; i-- {
			uniq[i].mu.Unlock()
		}
	}

	start := rand.IntN(n)
	lockAll()
	// 快路径：按随机起始偏移公平轮询所有分支
	for i := 0; i < n; i++ {
		idx := (start + i) % n
		sc := cases[idx]
		if sc.isSend {
			sent, closed := sc.ch.trySendLocked(sc.val)
			if sent || closed {
				unlockAll()
				return rt.invokeSelectCallback(sc.fn, &BoolVal{V: sent})
			}
		} else {
			v, gotVal, closed := sc.ch.tryRecvLocked()
			if gotVal || closed {
				unlockAll()
				var arg Value
				if gotVal {
					arg = &OptVal{IsSome: true, Val: v}
				} else {
					arg = &OptVal{IsSome: false}
				}
				return rt.invokeSelectCallback(sc.fn, arg)
			}
		}
	}

	// 优先级：已就绪 > ctx 已取消 > timeout_ms == some(0) > 挂起等待
	if rt.Ctx != nil && rt.Ctx.Err() != nil {
		unlockAll()
		return &ResVal{IsOk: false, Val: rt.cancelFail("sync.select 被取消或超时")}, nil
	}
	if hasTimeout && ms == 0 {
		unlockAll()
		return &ResVal{IsOk: true, Val: &OptVal{IsSome: false}}, nil
	}

	tok := newWaitToken()
	senders := make([]*chanSender, n)
	receivers := make([]*chanReceiver, n)
	for i := 0; i < n; i++ {
		idx := (start + i) % n
		sc := cases[idx]
		if sc.isSend {
			w := &chanSender{val: sc.val, tok: tok, caseIdx: idx}
			sc.ch.sendWait = append(sc.ch.sendWait, w)
			senders[idx] = w
		} else {
			r := &chanReceiver{tok: tok, caseIdx: idx}
			sc.ch.recvWait = append(sc.ch.recvWait, r)
			receivers[idx] = r
		}
	}
	unlockAll()

	ready, cancelled, _ := waitOnToken(rt.Ctx, tok, hasTimeout, ms)

	// 退出必清理所有未命中分支上残留的等待节点（按唯一通道单次原地过滤，O(N) 避免重复 Case 的 O(N²)）
	lockAll()
	for _, ch := range uniq {
		ch.removeWaitersByTokenLocked(tok)
	}
	unlockAll()

	if !ready {
		if cancelled {
			return &ResVal{IsOk: false, Val: rt.cancelFail("sync.select 等待期间被取消或超时")}, nil
		}
		return &ResVal{IsOk: true, Val: &OptVal{IsSome: false}}, nil
	}

	winIdx := tok.winIdx
	sc := cases[winIdx]
	if sc.isSend {
		return rt.invokeSelectCallback(sc.fn, &BoolVal{V: senders[winIdx].delivered})
	}
	r := receivers[winIdx]
	var arg Value
	if r.ok {
		arg = &OptVal{IsSome: true, Val: r.val}
	} else {
		arg = &OptVal{IsSome: false}
	}
	return rt.invokeSelectCallback(sc.fn, arg)
}

// isStdlibHandleType 返回内置并发句柄类型集合（供 checker 标记 IsHandle）
func init() {
	_ = checker.TypeUnit
}
