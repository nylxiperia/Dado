package runtime

import (
	"context"
	"dado/internal/ast"
	dado_rt "dado/internal/dadort/rt"
	"dado/internal/loader"
	"io"
	"sort"
	"sync"
	"sync/atomic"
	"time"
)

const maxInterpPerfTopRows = 20

type rtPerfSlot struct {
	name      string
	calls     atomic.Int64
	totalNs   atomic.Int64
	selfNs    atomic.Int64
	cowClones atomic.Int64
	cowElems  atomic.Int64
	bridgeNs  atomic.Int64
	boxWaitNs atomic.Int64
	_pad      [8]int64
}

type perfCollector struct {
	units     []rtPerfSlot
	idxByUID  map[ast.UnitID]int
	startTime time.Time
	fmtName   string
	flushOnce sync.Once
}

type rtPerfFrame struct {
	unitIdx     int
	startTime   time.Time
	childNs     int64
	outer       bool
	isSpawnRoot bool
	parent      *rtPerfFrame
}

func perfUnitLabel(uid ast.UnitID) string {
	if uid.PackageID == loader.PkgStdlib {
		return ""
	}
	if uid.PackageID == "" || uid.PackageID == loader.PkgMain {
		return uid.FullName
	}
	if dep := loader.DepNameOf(uid.PackageID); dep != "" {
		return dep + "::" + uid.FullName
	}
	return uid.PackageID + "::" + uid.FullName
}

// EnablePerf 在解释器共享状态上启用零大锁分片原子性能探针（次底层规范 §1）。
func (rt *Runtime) EnablePerf(fmtName string) {
	if fmtName == "" {
		fmtName = "text"
	}
	type pair struct {
		uid   ast.UnitID
		label string
	}
	var pairs []pair
	seen := make(map[ast.UnitID]bool)
	for _, u := range rt.Prog.Units {
		if u == nil || u.PackageID == loader.PkgStdlib {
			continue
		}
		switch u.Kind {
		case ast.UnitPack, ast.UnitApp, ast.UnitTest, ast.UnitData:
		default:
			continue
		}
		uid := u.ID()
		if seen[uid] {
			continue
		}
		lbl := perfUnitLabel(uid)
		if lbl == "" {
			continue
		}
		seen[uid] = true
		pairs = append(pairs, pair{uid: uid, label: lbl})
	}
	sort.Slice(pairs, func(i, j int) bool { return pairs[i].label < pairs[j].label })
	slots := make([]rtPerfSlot, len(pairs))
	idxMap := make(map[ast.UnitID]int, len(pairs))
	for i, p := range pairs {
		slots[i].name = p.label
		idxMap[p.uid] = i
	}
	rt.shared.perf = &perfCollector{
		units:     slots,
		idxByUID:  idxMap,
		startTime: time.Now(),
		fmtName:   fmtName,
	}
}

func (rt *Runtime) perfEnterUnit(uid ast.UnitID) *rtPerfFrame {
	pc := rt.shared.perf
	if pc == nil {
		return nil
	}
	idx, ok := pc.idxByUID[uid]
	if !ok {
		return nil
	}
	parent := rt.perfFrame
	outer := true
	for cur := parent; cur != nil; cur = cur.parent {
		if !cur.isSpawnRoot && cur.unitIdx == idx {
			outer = false
			break
		}
	}
	f := &rtPerfFrame{
		unitIdx:   idx,
		startTime: time.Now(),
		outer:     outer,
		parent:    parent,
	}
	pc.units[idx].calls.Add(1)
	rt.perfFrame = f
	return f
}

func (rt *Runtime) perfExitUnit(f *rtPerfFrame) {
	if f == nil {
		return
	}
	pc := rt.shared.perf
	rt.perfFrame = f.parent
	if pc == nil {
		return
	}
	dur := time.Since(f.startTime).Nanoseconds()
	if dur < 0 {
		dur = 0
	}
	if f.parent != nil {
		f.parent.childNs += dur
	}
	self := dur - f.childNs
	if self < 0 {
		self = 0
	}
	slot := &pc.units[f.unitIdx]
	if f.isSpawnRoot {
		if self > 0 {
			slot.selfNs.Add(self)
			slot.totalNs.Add(self)
		}
		return
	}
	slot.selfNs.Add(self)
	if f.outer {
		slot.totalNs.Add(dur)
	}
}

func (rt *Runtime) withCtxForSpawn(ctx context.Context) (*Runtime, *rtPerfFrame) {
	child := rt.withCtx(ctx)
	pc := rt.shared.perf
	if pc == nil || rt.perfFrame == nil {
		child.perfFrame = nil
		return child, nil
	}
	f := &rtPerfFrame{
		unitIdx:     rt.perfFrame.unitIdx,
		startTime:   time.Now(),
		isSpawnRoot: true,
	}
	child.perfFrame = f
	return child, f
}

func (rt *Runtime) perfRecordCOW(elems int) {
	pc := rt.shared.perf
	if pc == nil || rt.perfFrame == nil {
		return
	}
	slot := &pc.units[rt.perfFrame.unitIdx]
	slot.cowClones.Add(1)
	if elems > 0 {
		slot.cowElems.Add(int64(elems))
	}
}

func (rt *Runtime) perfBridgeStart() time.Time {
	if rt.shared.perf == nil || rt.perfFrame == nil {
		return time.Time{}
	}
	return time.Now()
}

func (rt *Runtime) perfBridgeEnd(start time.Time) {
	if start.IsZero() {
		return
	}
	pc := rt.shared.perf
	if pc == nil || rt.perfFrame == nil {
		return
	}
	dur := time.Since(start).Nanoseconds()
	if dur > 0 {
		pc.units[rt.perfFrame.unitIdx].bridgeNs.Add(dur)
	}
}

func (rt *Runtime) perfRecordBoxWait(waitNs int64) {
	if waitNs <= 0 {
		return
	}
	pc := rt.shared.perf
	if pc == nil || rt.perfFrame == nil {
		return
	}
	pc.units[rt.perfFrame.unitIdx].boxWaitNs.Add(waitNs)
}

// FlushPerf 幂等输出整场运行累积的 Top 20 热力图到指定 stderr writer（严禁污染 stdout）。
func (rt *Runtime) FlushPerf(w io.Writer) {
	pc := rt.shared.perf
	if pc == nil || w == nil {
		return
	}
	pc.flushOnce.Do(func() {
		wallNs := time.Since(pc.startTime).Nanoseconds()
		if wallNs < 0 {
			wallNs = 0
		}
		var rows []dado_rt.PerfRow
		var totalSelfNs int64
		for i := range pc.units {
			s := &pc.units[i]
			calls := s.calls.Load()
			tot := s.totalNs.Load()
			self := s.selfNs.Load()
			cc := s.cowClones.Load()
			ce := s.cowElems.Load()
			br := s.bridgeNs.Load()
			bw := s.boxWaitNs.Load()
			if calls == 0 && tot == 0 && self == 0 && cc == 0 && br == 0 && bw == 0 {
				continue
			}
			totalSelfNs += self
			rows = append(rows, dado_rt.PerfRow{
				Unit:      s.name,
				Calls:     calls,
				TotalNs:   tot,
				SelfNs:    self,
				CowClones: cc,
				CowElems:  ce,
				BridgeNs:  br,
				BoxWaitNs: bw,
			})
		}
		sort.Slice(rows, func(i, j int) bool {
			if rows[i].SelfNs != rows[j].SelfNs {
				return rows[i].SelfNs > rows[j].SelfNs
			}
			if rows[i].TotalNs != rows[j].TotalNs {
				return rows[i].TotalNs > rows[j].TotalNs
			}
			if rows[i].Calls != rows[j].Calls {
				return rows[i].Calls > rows[j].Calls
			}
			return rows[i].Unit < rows[j].Unit
		})
		totalUnits := len(rows)
		if len(rows) > maxInterpPerfTopRows {
			rows = rows[:maxInterpPerfTopRows]
		}
		_, _ = io.WriteString(w, dado_rt.FormatPerfReport(pc.fmtName, wallNs, totalSelfNs, totalUnits, rows))
	})
}
