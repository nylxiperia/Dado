package dado_rt

import (
	"context"
	"fmt"
	"math/rand/v2"
	"sort"
	"time"
)

// ---------- sync.Case[R] 与零关键字/零 reflect/零 unsafe 多路等待 sync.select ----------

type lockableChan interface {
	chanID() uint64
	lock()
	unlock()
	removeByTokenLocked(tok *waitToken)
}

type selectArm[R any] interface {
	ch() lockableChan
	tryFastLocked() (bool, func(context.Context) R)
	enqueueLocked(tok *waitToken, caseIdx int) func(context.Context) R
}

type SyncCase[R any] struct {
	arm selectArm[R]
}

func (c *SyncCase[R]) DadoDebugStr() string { return "<handle sync.Case>" }
func (c *SyncCase[R]) DadoString() string   { return "<handle sync.Case>" }
func (c *SyncCase[R]) DadoFreeze()          {}

type recvArm[T any, R any] struct {
	c *SyncChan[T]
	f func(context.Context, Opt[T]) R
}

func (a *recvArm[T, R]) ch() lockableChan { return a.c }

func (a *recvArm[T, R]) tryFastLocked() (bool, func(context.Context) R) {
	v, gotVal, closed := a.c.tryRecvLocked()
	if gotVal {
		return true, func(ctx context.Context) R { return a.f(ctx, Some(v)) }
	}
	if closed {
		return true, func(ctx context.Context) R { return a.f(ctx, None[T]()) }
	}
	return false, nil
}

func (a *recvArm[T, R]) enqueueLocked(tok *waitToken, caseIdx int) func(context.Context) R {
	w := &chanReceiver[T]{tok: tok, caseIdx: caseIdx}
	a.c.recvWait = append(a.c.recvWait, w)
	return func(ctx context.Context) R {
		if !w.ok {
			return a.f(ctx, None[T]())
		}
		return a.f(ctx, Some(w.val))
	}
}

type sendArm[T any, R any] struct {
	c   *SyncChan[T]
	val T
	f   func(context.Context, bool) R
}

func (a *sendArm[T, R]) ch() lockableChan { return a.c }

func (a *sendArm[T, R]) tryFastLocked() (bool, func(context.Context) R) {
	sent, closed := a.c.trySendLocked(a.val)
	if closed {
		return true, func(ctx context.Context) R { return a.f(ctx, false) }
	}
	if sent {
		return true, func(ctx context.Context) R { return a.f(ctx, true) }
	}
	return false, nil
}

func (a *sendArm[T, R]) enqueueLocked(tok *waitToken, caseIdx int) func(context.Context) R {
	w := &chanSender[T]{val: a.val, tok: tok, caseIdx: caseIdx}
	a.c.sendWait = append(a.c.sendWait, w)
	return func(ctx context.Context) R {
		return a.f(ctx, w.delivered)
	}
}

func SyncOnRecv[T any, R any](_ context.Context, ch *SyncChan[T], f func(context.Context, Opt[T]) R) *SyncCase[R] {
	return &SyncCase[R]{arm: &recvArm[T, R]{c: ch, f: f}}
}

func SyncOnSend[T any, R any](_ context.Context, ch *SyncChan[T], val T, f func(context.Context, bool) R) *SyncCase[R] {
	if ch.readOnly {
		RaiseAbort("[CHAN_READONLY] 禁止向只读停机通道构造发送分支")
	}
	FreezeVal(val)
	return &SyncCase[R]{arm: &sendArm[T, R]{c: ch, val: val, f: f}}
}

func collectSortedUniqueChans[R any](es []*SyncCase[R]) []lockableChan {
	uniq := make([]lockableChan, 0, len(es))
	for _, c := range es {
		uniq = append(uniq, c.arm.ch())
	}
	sort.Slice(uniq, func(i, j int) bool { return uniq[i].chanID() < uniq[j].chanID() })
	dedup := uniq[:0]
	for _, ch := range uniq {
		if len(dedup) == 0 || dedup[len(dedup)-1].chanID() != ch.chanID() {
			dedup = append(dedup, ch)
		}
	}
	return dedup
}

func lockChans(chans []lockableChan) {
	for _, ch := range chans {
		ch.lock()
	}
}

func unlockChans(chans []lockableChan) {
	for i := len(chans) - 1; i >= 0; i-- {
		chans[i].unlock()
	}
}

func SyncSelect[R any](ctx context.Context, cases List[*SyncCase[R]], timeoutMs Opt[int64]) Res[Opt[R], CoreFail] {
	if timeoutMs.IsSome() && timeoutMs.Unwrap() < 0 {
		return Err[Opt[R], CoreFail](MakeFail("CHAN_INVALID_TIMEOUT", fmt.Sprintf("timeout_ms 不能为负数: %d", timeoutMs.Unwrap()), None[CoreFail]()))
	}
	es := cases.rawElems()
	n := len(es)
	if n == 0 {
		if !timeoutMs.IsSome() {
			return Err[Opt[R], CoreFail](MakeFail("CHAN_SELECT_EMPTY", "sync.select 的分支列表不能为空", None[CoreFail]()))
		}
		if TaskIsCancelled(ctx) {
			return Err[Opt[R], CoreFail](cancelFail(ctx, "sync.select 被取消或超时"))
		}
		ms := timeoutMs.Unwrap()
		if ms == 0 {
			return Ok[Opt[R], CoreFail](None[R]())
		}
		timer := time.NewTimer(clampMsDuration(ms))
		defer timer.Stop()
		if ctx != nil {
			select {
			case <-ctx.Done():
				return Err[Opt[R], CoreFail](cancelFail(ctx, "sync.select 被取消或超时"))
			case <-timer.C:
				if ctx.Err() != nil {
					return Err[Opt[R], CoreFail](cancelFail(ctx, "sync.select 被取消或超时"))
				}
				return Ok[Opt[R], CoreFail](None[R]())
			}
		}
		<-timer.C
		return Ok[Opt[R], CoreFail](None[R]())
	}

	uniq := collectSortedUniqueChans(es)
	start := rand.IntN(n)

	lockChans(uniq)
	var fastInvoke func(context.Context) R
	for i := 0; i < n; i++ {
		idx := (start + i) % n
		if ok, inv := es[idx].arm.tryFastLocked(); ok {
			fastInvoke = inv
			break
		}
	}
	if fastInvoke != nil {
		unlockChans(uniq)
		r := fastInvoke(ctx)
		FreezeVal(r)
		return Ok[Opt[R], CoreFail](Some(r))
	}

	if TaskIsCancelled(ctx) {
		unlockChans(uniq)
		return Err[Opt[R], CoreFail](cancelFail(ctx, "sync.select 被取消或超时"))
	}
	if timeoutMs.IsSome() && timeoutMs.Unwrap() == 0 {
		unlockChans(uniq)
		return Ok[Opt[R], CoreFail](None[R]())
	}

	tok := newWaitToken()
	invokes := make([]func(context.Context) R, n)
	for i := 0; i < n; i++ {
		idx := (start + i) % n
		invokes[idx] = es[idx].arm.enqueueLocked(tok, idx)
	}
	unlockChans(uniq)

	ready, cancelled, _ := waitOnToken(ctx, tok, timeoutMs)

	// 按唯一通道单次原地过滤退出残留的等待节点，避免重复 Case 的 O(N²) 清理
	lockChans(uniq)
	for _, ch := range uniq {
		ch.removeByTokenLocked(tok)
	}
	unlockChans(uniq)

	if !ready {
		if cancelled {
			return Err[Opt[R], CoreFail](cancelFail(ctx, "sync.select 等待期间被取消或超时"))
		}
		return Ok[Opt[R], CoreFail](None[R]())
	}

	r := invokes[tok.winIdx](ctx)
	FreezeVal(r)
	return Ok[Opt[R], CoreFail](Some(r))
}
