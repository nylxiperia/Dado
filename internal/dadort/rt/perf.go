package dado_rt

import (
	"context"
	"encoding/json"
	"fmt"
	"io"
	"math"
	"os"
	"sort"
	"strings"
	"sync"
	"sync/atomic"
	"time"
)

const maxPerfTopRows = 20

type perfCtxKey struct{}

// perfUnitSlot 按缓存行对齐填充，彻底消除多核高并发原子累加伪共享。
type perfUnitSlot struct {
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

type perfRegistry struct {
	units     []perfUnitSlot
	startTime time.Time
	fmtName   string
	outPath   string
	customOut io.Writer
	flushOnce sync.Once
}

// PerfFrame 持有单次业务单元（或派生协程根归属）的探针栈帧。
type PerfFrame struct {
	reg         *perfRegistry
	unitIdx     int
	startTime   time.Time
	childNs     int64
	outer       bool
	isSpawnRoot bool
	parent      *PerfFrame
}

var (
	perfActive atomic.Bool
	perfReg    atomic.Pointer[perfRegistry]
)

func parsePerfFormatEnv(raw string) (enabled bool, fmtName string, valid bool) {
	v := strings.ToLower(strings.TrimSpace(raw))
	switch v {
	case "", "0", "false", "off", "no":
		return false, "", true
	case "1", "true", "text":
		return true, "text", true
	case "data":
		return true, "data", true
	case "json":
		return true, "json", true
	default:
		return false, "", false
	}
}

// InitPerfFromEnv 供 --perf 编译的独立原生二进制启动时按 DADO_PERF=1|text|data|json 初始化探针。
func InitPerfFromEnv(units []string) {
	InitPerfFromEnvWithFile(units, "")
}

// InitPerfFromEnvWithFile 供原生测试引导或独立程序初始化探针，可选将热力表写入指定路径。
func InitPerfFromEnvWithFile(units []string, outPath string) {
	raw := os.Getenv("DADO_PERF")
	enabled, fmtName, valid := parsePerfFormatEnv(raw)
	if !valid {
		fmt.Fprintf(os.Stderr, "无效的 DADO_PERF 值 %q（仅支持 1|text|data|json）\n", raw)
		os.Exit(1)
	}
	if !enabled {
		perfActive.Store(false)
		perfReg.Store(nil)
		return
	}
	reg := newPerfRegistry(units, fmtName, outPath, nil)
	perfReg.Store(reg)
	perfActive.Store(true)
}

// EnablePerf 供运行时单测直接开启热力图采集并指定输出流。
func EnablePerf(units []string, fmtName string, out io.Writer) {
	if fmtName == "" {
		fmtName = "text"
	}
	reg := newPerfRegistry(units, fmtName, "", out)
	perfReg.Store(reg)
	perfActive.Store(true)
}

// ResetPerfForTest 供单测清理全局探针状态。
func ResetPerfForTest() {
	perfActive.Store(false)
	perfReg.Store(nil)
}

func newPerfRegistry(units []string, fmtName, outPath string, customOut io.Writer) *perfRegistry {
	slots := make([]perfUnitSlot, len(units))
	for i, nm := range units {
		slots[i].name = nm
	}
	return &perfRegistry{
		units:     slots,
		startTime: time.Now(),
		fmtName:   fmtName,
		outPath:   outPath,
		customOut: customOut,
	}
}

func PerfEnterUnit(ctx context.Context, unitIdx int) (context.Context, *PerfFrame) {
	if !perfActive.Load() {
		return ctx, nil
	}
	reg := perfReg.Load()
	if reg == nil || unitIdx < 0 || unitIdx >= len(reg.units) {
		return ctx, nil
	}
	if ctx == nil {
		ctx = context.Background()
	}
	parent, _ := ctx.Value(perfCtxKey{}).(*PerfFrame)
	outer := true
	for cur := parent; cur != nil; cur = cur.parent {
		if !cur.isSpawnRoot && cur.unitIdx == unitIdx {
			outer = false
			break
		}
	}
	f := &PerfFrame{
		reg:       reg,
		unitIdx:   unitIdx,
		startTime: time.Now(),
		outer:     outer,
		parent:    parent,
	}
	reg.units[unitIdx].calls.Add(1)
	return context.WithValue(ctx, perfCtxKey{}, f), f
}

func PerfExitUnit(f *PerfFrame) {
	if f == nil || f.reg == nil {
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
	slot := &f.reg.units[f.unitIdx]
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

func perfActiveUnitIdx(primaryCtx, fallbackCtx context.Context) int {
	if !perfActive.Load() {
		return -1
	}
	if primaryCtx != nil {
		if f, _ := primaryCtx.Value(perfCtxKey{}).(*PerfFrame); f != nil {
			return f.unitIdx
		}
	}
	if fallbackCtx != nil {
		if f, _ := fallbackCtx.Value(perfCtxKey{}).(*PerfFrame); f != nil {
			return f.unitIdx
		}
	}
	return -1
}

func perfEnterSpawnRoot(baseCtx context.Context, ownerUnitIdx int) (context.Context, *PerfFrame) {
	if baseCtx == nil {
		baseCtx = context.Background()
	}
	if !perfActive.Load() {
		return baseCtx, nil
	}
	reg := perfReg.Load()
	if reg == nil {
		return baseCtx, nil
	}
	if ownerUnitIdx < 0 || ownerUnitIdx >= len(reg.units) {
		return context.WithValue(baseCtx, perfCtxKey{}, (*PerfFrame)(nil)), nil
	}
	f := &PerfFrame{
		reg:         reg,
		unitIdx:     ownerUnitIdx,
		startTime:   time.Now(),
		isSpawnRoot: true,
	}
	return context.WithValue(baseCtx, perfCtxKey{}, f), f
}

func PerfRecordCOW(ctx context.Context, elems int) {
	if !perfActive.Load() || ctx == nil {
		return
	}
	f, _ := ctx.Value(perfCtxKey{}).(*PerfFrame)
	if f == nil || f.reg == nil {
		return
	}
	slot := &f.reg.units[f.unitIdx]
	slot.cowClones.Add(1)
	if elems > 0 {
		slot.cowElems.Add(int64(elems))
	}
}

func PerfBridgeStart() time.Time {
	if !perfActive.Load() {
		return time.Time{}
	}
	return time.Now()
}

func PerfBridgeEnd(ctx context.Context, start time.Time) {
	if start.IsZero() || !perfActive.Load() || ctx == nil {
		return
	}
	f, _ := ctx.Value(perfCtxKey{}).(*PerfFrame)
	if f == nil || f.reg == nil {
		return
	}
	dur := time.Since(start).Nanoseconds()
	if dur > 0 {
		f.reg.units[f.unitIdx].bridgeNs.Add(dur)
	}
}

func PerfRecordBoxWait(ctx context.Context, waitNs int64) {
	if waitNs <= 0 || !perfActive.Load() || ctx == nil {
		return
	}
	f, _ := ctx.Value(perfCtxKey{}).(*PerfFrame)
	if f == nil || f.reg == nil {
		return
	}
	f.reg.units[f.unitIdx].boxWaitNs.Add(waitNs)
}

type PerfRow struct {
	Unit      string `json:"unit"`
	Calls     int64  `json:"calls"`
	TotalNs   int64  `json:"total_ns"`
	SelfNs    int64  `json:"self_ns"`
	CowClones int64  `json:"cow_clones"`
	CowElems  int64  `json:"cow_elems"`
	BridgeNs  int64  `json:"bridge_ns"`
	BoxWaitNs int64  `json:"box_wait_ns"`
}

type perfPayload struct {
	WallNs      int64     `json:"wall_ns"`
	TotalSelfNs int64     `json:"total_self_ns"`
	TotalUnits  int       `json:"total_units"`
	Units       []PerfRow `json:"units"`
}

func FlushPerf() {
	if !perfActive.Load() {
		return
	}
	reg := perfReg.Load()
	if reg == nil {
		return
	}
	reg.flushOnce.Do(func() {
		wallNs := time.Since(reg.startTime).Nanoseconds()
		if wallNs < 0 {
			wallNs = 0
		}
		var rows []PerfRow
		var totalSelfNs int64
		for i := range reg.units {
			s := &reg.units[i]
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
			rows = append(rows, PerfRow{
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
		if len(rows) > maxPerfTopRows {
			rows = rows[:maxPerfTopRows]
		}
		formatted := FormatPerfReport(reg.fmtName, wallNs, totalSelfNs, totalUnits, rows)
		if reg.outPath != "" {
			_ = os.WriteFile(reg.outPath, []byte(formatted), 0644)
			return
		}
		w := reg.customOut
		if w == nil {
			w = os.Stderr
		}
		_, _ = io.WriteString(w, formatted)
	})
}

func perfHeatBar(selfNs, maxSelfNs int64) string {
	if maxSelfNs <= 0 || selfNs <= 0 {
		return "░░░░"
	}
	filled := int(math.Round(4.0 * float64(selfNs) / float64(maxSelfNs)))
	if filled < 0 {
		filled = 0
	}
	if filled > 4 {
		filled = 4
	}
	switch filled {
	case 4:
		return "████"
	case 3:
		return "███░"
	case 2:
		return "██░░"
	case 1:
		return "█░░░"
	default:
		return "░░░░"
	}
}

func formatDurNs(ns int64) string {
	if ns < 1000 {
		return fmt.Sprintf("%dns", ns)
	}
	if ns < 1_000_000 {
		return fmt.Sprintf("%.2fus", float64(ns)/1000.0)
	}
	if ns < 1_000_000_000 {
		return fmt.Sprintf("%.2fms", float64(ns)/1_000_000.0)
	}
	return fmt.Sprintf("%.2fs", float64(ns)/1_000_000_000.0)
}

func perfDDONQuote(s string) string {
	var b strings.Builder
	b.Grow(len(s) + 2)
	b.WriteByte('"')
	for _, r := range s {
		switch r {
		case '"':
			b.WriteString(`\"`)
		case '\\':
			b.WriteString(`\\`)
		case '\n':
			b.WriteString(`\n`)
		case '\r':
			b.WriteString(`\r`)
		case '\t':
			b.WriteString(`\t`)
		default:
			if r >= 0 && r < 0x20 {
				fmt.Fprintf(&b, `\u%04x`, r)
			} else {
				b.WriteRune(r)
			}
		}
	}
	b.WriteByte('"')
	return b.String()
}

func FormatPerfReport(fmtName string, wallNs, totalSelfNs int64, totalUnits int, rows []PerfRow) string {
	switch fmtName {
	case "json":
		if rows == nil {
			rows = []PerfRow{}
		}
		b, _ := json.MarshalIndent(perfPayload{
			WallNs:      wallNs,
			TotalSelfNs: totalSelfNs,
			TotalUnits:  totalUnits,
			Units:       rows,
		}, "", "  ")
		return string(b) + "\n"
	case "data":
		items := make([]string, len(rows))
		for i, r := range rows {
			items[i] = fmt.Sprintf(
				"rec { unit: %s, calls: %d, total_ns: %d, self_ns: %d, cow_clones: %d, cow_elems: %d, bridge_ns: %d, box_wait_ns: %d }",
				perfDDONQuote(r.Unit), r.Calls, r.TotalNs, r.SelfNs, r.CowClones, r.CowElems, r.BridgeNs, r.BoxWaitNs,
			)
		}
		listStr := "list {}"
		if len(items) > 0 {
			listStr = "list { " + strings.Join(items, ", ") + " }"
		}
		return fmt.Sprintf(
			"rec { wall_ns: %d, total_self_ns: %d, total_units: %d, units: %s }\n",
			wallNs, totalSelfNs, totalUnits, listStr,
		)
	default:
		var b strings.Builder
		fmt.Fprintf(&b, "=== Dado Perf 热力图 (Top %d, 总耗时 %s, 业务净耗时 %s, 活跃单元 %d) ===\n",
			maxPerfTopRows, formatDurNs(wallNs), formatDurNs(totalSelfNs), totalUnits)
		if len(rows) == 0 {
			b.WriteString("  (无活跃业务包采样记录)\n")
			return b.String()
		}
		maxSelf := rows[0].SelfNs
		unitWidth := 16
		for _, r := range rows {
			if len(r.Unit) > unitWidth {
				unitWidth = len(r.Unit)
			}
		}
		fmt.Fprintf(&b, "  %-4s  %-*s  %6s  %10s  %10s  %8s  %12s  %10s  %10s\n",
			"热度", unitWidth, "单元", "占比", "self", "total", "calls", "cow(次/元素)", "bridge", "box_wait")
		for _, r := range rows {
			pct := 0.0
			if totalSelfNs > 0 {
				pct = 100.0 * float64(r.SelfNs) / float64(totalSelfNs)
			}
			cowStr := fmt.Sprintf("%d/%d", r.CowClones, r.CowElems)
			fmt.Fprintf(&b, "  %s  %-*s  %5.1f%%  %10s  %10s  %8d  %12s  %10s  %10s\n",
				perfHeatBar(r.SelfNs, maxSelf),
				unitWidth, r.Unit,
				pct,
				formatDurNs(r.SelfNs),
				formatDurNs(r.TotalNs),
				r.Calls,
				cowStr,
				formatDurNs(r.BridgeNs),
				formatDurNs(r.BoxWaitNs),
			)
		}
		return b.String()
	}
}
