package dado_rt

import (
	"context"
	"os"
	"os/signal"
	"sort"
	"sync"
	"syscall"
)

// ShutdownController 管理进程级零超时两级自然排空优雅停机状态机（底层规范 §1.2）。
type ShutdownController struct {
	mu        sync.Mutex
	draining  bool
	cancelled bool
	nextSubID uint64
	subs      map[uint64]*SyncChan[Unit]
}

func NewShutdownController() *ShutdownController {
	return &ShutdownController{}
}

func (sc *ShutdownController) Subscribe() *SyncChan[Unit] {
	sc.mu.Lock()
	ch := &SyncChan[Unit]{
		id:       nextChanID.Add(1),
		cap:      0,
		readOnly: true,
	}
	if sc.draining || sc.cancelled {
		ch.closed = true
		sc.mu.Unlock()
		return ch
	}
	if sc.subs == nil {
		sc.subs = make(map[uint64]*SyncChan[Unit])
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

func (sc *ShutdownController) Unsubscribe(subID uint64) {
	sc.mu.Lock()
	if sc.subs != nil {
		delete(sc.subs, subID)
	}
	sc.mu.Unlock()
}

func (sc *ShutdownController) ActiveSubscribers() int {
	sc.mu.Lock()
	n := len(sc.subs)
	sc.mu.Unlock()
	return n
}

// closeStopChansAtomic 按全局通道 ID 去重升序加锁，原子批量关闭所有活跃停机订阅通道（消除部分已关观察窗口）。
func closeStopChansAtomic(chans []*SyncChan[Unit]) {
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

// OnSignal 处理一次停机信号，返回 forceExit == true 表示应当强制退出（退出码 130）。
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
		subs := make([]*SyncChan[Unit], 0, len(sc.subs))
		for _, ch := range sc.subs {
			subs = append(subs, ch)
		}
		sc.subs = nil
		sc.mu.Unlock()
		closeStopChansAtomic(subs)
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

var defaultShutdown = NewShutdownController()

// SysStopChan 对应标准库 bridge sys.stop_chan() -> sync.Chan[()]。
func SysStopChan(ctx context.Context) *SyncChan[Unit] {
	if _pbt := PerfBridgeStart(); !_pbt.IsZero() {
		defer PerfBridgeEnd(ctx, _pbt)
	}
	return defaultShutdown.Subscribe()
}

// SetupProcessSignals 为原生 main() 安装局部可清理的两级停机信号处理器。
func SetupProcessSignals(parent context.Context) (context.Context, func()) {
	if parent == nil {
		parent = context.Background()
	}
	ctx, cancel := context.WithCancel(parent)
	sigCh := make(chan os.Signal, 4)
	signal.Notify(sigCh, os.Interrupt, syscall.SIGTERM)
	done := make(chan struct{})
	var once sync.Once
	var wg sync.WaitGroup
	wg.Add(1)
	go func() {
		defer wg.Done()
		for {
			select {
			case <-done:
				return
			case <-sigCh:
				if defaultShutdown.OnSignal(cancel) {
					signal.Stop(sigCh)
					FlushPerf()
					os.Exit(130)
				}
			}
		}
	}()
	cleanup := func() {
		once.Do(func() {
			signal.Stop(sigCh)
			close(done)
			wg.Wait()
			cancel()
		})
	}
	return ctx, cleanup
}
