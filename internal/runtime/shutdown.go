package runtime

import (
	"context"
	"sync"
)

// ShutdownController 管理零超时两级自然排空优雅停机状态机（底层规范 §1.2）。
type ShutdownController struct {
	mu        sync.Mutex
	draining  bool
	cancelled bool
	nextSubID uint64
	subs      map[uint64]*syncChan
}

func NewShutdownController() *ShutdownController {
	return &ShutdownController{}
}

// Subscribe 分配一个新的独立只读停机订阅通道；若进程已进入打烊阶段，直接返回已关闭通道。
func (sc *ShutdownController) Subscribe() *syncChan {
	sc.mu.Lock()
	ch := &syncChan{
		id:       nextSyncChanID.Add(1),
		cap:      0,
		readOnly: true,
	}
	if sc.draining || sc.cancelled {
		ch.closed = true
		sc.mu.Unlock()
		return ch
	}
	if sc.subs == nil {
		sc.subs = make(map[uint64]*syncChan)
	}
	sc.nextSubID++
	subID := sc.nextSubID
	sc.subs[subID] = ch
	ch.onClose = func() {
		sc.Unsubscribe(subID)
	}
	sc.mu.Unlock()
	return ch
}

// Unsubscribe 仅摘除单个订阅通道释放内存，不影响全局停机状态及其他订阅者。
func (sc *ShutdownController) Unsubscribe(subID uint64) {
	sc.mu.Lock()
	if sc.subs != nil {
		delete(sc.subs, subID)
	}
	sc.mu.Unlock()
}

// ActiveSubscribers 返回当前活跃订阅者数量（用于单测验证退订无泄漏）。
func (sc *ShutdownController) ActiveSubscribers() int {
	sc.mu.Lock()
	n := len(sc.subs)
	sc.mu.Unlock()
	return n
}

// OnSignal 处理一次停机信号，返回 forceExit == true 表示应当解除信号拦截并强制退出（退出码 130）。
func (sc *ShutdownController) OnSignal(cancelRoot context.CancelFunc) (forceExit bool) {
	sc.mu.Lock()
	if !sc.draining && len(sc.subs) == 0 {
		// 路径 1：从未订阅 sys.stop_chan()，或全部订阅者已提前退订（绝不进入唤醒 0 个协程的空打烊）
		if !sc.cancelled {
			sc.cancelled = true
			sc.draining = true
			sc.mu.Unlock()
			if cancelRoot != nil {
				cancelRoot()
			}
			return false
		}
		sc.mu.Unlock()
		return true
	}
	// 路径 2：存在活跃订阅者或已进入打烊阶段（长驻服务两级停机）
	if !sc.draining {
		sc.draining = true
		subs := make([]*syncChan, 0, len(sc.subs))
		for _, ch := range sc.subs {
			subs = append(subs, ch)
		}
		sc.subs = nil
		sc.mu.Unlock()
		closeChansAtomic(subs)
		return false
	}
	if !sc.cancelled {
		sc.cancelled = true
		sc.mu.Unlock()
		if cancelRoot != nil {
			cancelRoot()
		}
		return false
	}
	sc.mu.Unlock()
	return true
}

// HandleShutdownSignal 供进程入口或单测向当前 Runtime 实例投递一次停机信号。
func (rt *Runtime) HandleShutdownSignal(cancelRoot context.CancelFunc) bool {
	return rt.shared.shutdown.OnSignal(cancelRoot)
}

// Shutdown 返回当前 Runtime 共享的停机控制器（供单测核验订阅者计数与状态）。
func (rt *Runtime) Shutdown() *ShutdownController {
	return rt.shared.shutdown
}
