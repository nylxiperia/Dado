package runtime

import (
	"dado/internal/ast"
	"dado/internal/loader"
	"fmt"
	"strings"
)

const (
	MaxErrTraceFrames  = 64
	HalfErrTraceFrames = 32
)

// ErrFrame 记录单次 ? 命中 err 时的静态源码位置与调用标签（与 dado_rt.ErrFrame 1:1 对称）。
type ErrFrame struct {
	File     string // 相对源路径，如 "src/api/handle_get.dado"
	Line     int    // 1-based 行号
	Unit     string // 所在单元全名，如 "api.handle_get"
	PkgLabel string // 主项目为空，外部依赖为依赖名（如 "dado_http"）
	Call     string // 共享 ast.TryCallLabel(e.X) 生成的静态短标签
}

// ErrTrace 是挂在 ResVal 上的不可变隐藏错误传播链（源头 -> 外层）。
type ErrTrace struct {
	Frames  []ErrFrame
	Dropped int
}

// AppendErrTrace 不可变追加一帧；超过 64 帧时保留前 32 帧（源头侧）+ 后 32 帧（外层侧）并累加 Dropped。
func AppendErrTrace(prev *ErrTrace, frame ErrFrame) *ErrTrace {
	if prev == nil || len(prev.Frames) == 0 {
		return &ErrTrace{Frames: []ErrFrame{frame}}
	}
	if len(prev.Frames) < MaxErrTraceFrames {
		next := make([]ErrFrame, len(prev.Frames)+1)
		copy(next, prev.Frames)
		next[len(prev.Frames)] = frame
		return &ErrTrace{Frames: next, Dropped: prev.Dropped}
	}
	next := make([]ErrFrame, MaxErrTraceFrames)
	copy(next[:HalfErrTraceFrames], prev.Frames[:HalfErrTraceFrames])
	copy(next[HalfErrTraceFrames:MaxErrTraceFrames-1], prev.Frames[HalfErrTraceFrames+1:MaxErrTraceFrames])
	next[MaxErrTraceFrames-1] = frame
	return &ErrTrace{
		Frames:  next,
		Dropped: prev.Dropped + 1,
	}
}

// FormatErrTrace 将错误传播链格式化为稳定可读的多行文本（解释器与原生 100% 一字不差）。
func FormatErrTrace(t *ErrTrace) string {
	if t == nil || len(t.Frames) == 0 {
		return ""
	}
	var b strings.Builder
	b.WriteString("错误传播链 (?):")
	formatLine := func(idx int, f ErrFrame) {
		b.WriteString("\n  ")
		fmt.Fprintf(&b, "%d. %s:%d", idx, f.File, f.Line)
		if f.Unit != "" {
			if f.PkgLabel != "" {
				fmt.Fprintf(&b, " [%s::%s]", f.PkgLabel, f.Unit)
			} else {
				fmt.Fprintf(&b, " [%s]", f.Unit)
			}
		}
		if f.Call != "" {
			fmt.Fprintf(&b, " %s", f.Call)
		}
	}
	if t.Dropped > 0 && len(t.Frames) > HalfErrTraceFrames {
		for i := 0; i < HalfErrTraceFrames; i++ {
			formatLine(i+1, t.Frames[i])
		}
		fmt.Fprintf(&b, "\n  ... (省略中间 %d 帧) ...", t.Dropped)
		for i := HalfErrTraceFrames; i < len(t.Frames); i++ {
			formatLine(i+1+t.Dropped, t.Frames[i])
		}
	} else {
		for i, f := range t.Frames {
			formatLine(i+1, f)
		}
	}
	return b.String()
}

func (rt *Runtime) makeErrFrame(e *ast.TryExpr) ErrFrame {
	var file, unitName, pkgLabel string
	var line int
	if e != nil {
		file = e.Span.File
		line = e.Span.Line
	}
	pkgID := rt.curPkgID
	if rt.curUnit != nil {
		unitName = rt.curUnit.FullName()
		if pkgID == "" {
			pkgID = rt.curUnit.PackageID
		}
		if file == "" {
			file = rt.curUnit.File
		}
	}
	var pkgRootDir string
	if pkgID != "" && rt.Prog != nil {
		if pkg := rt.Prog.Packages[pkgID]; pkg != nil {
			pkgRootDir = pkg.RootDir
		}
	}
	if pkgID == loader.PkgStdlib {
		pkgLabel = "stdlib"
	} else if dep := loader.DepNameOf(pkgID); dep != "" {
		pkgLabel = dep
	}
	progRoot := ""
	if rt.Prog != nil {
		progRoot = rt.Prog.RootDir
	}
	relFile := ast.RelSourceFile(progRoot, pkgRootDir, file)
	call := ""
	if e != nil {
		call = ast.TryCallLabel(e.X)
	}
	return ErrFrame{
		File:     relFile,
		Line:     line,
		Unit:     unitName,
		PkgLabel: pkgLabel,
		Call:     call,
	}
}

func formatCoreFailCausesVal(errVal Value) string {
	rec, ok := errVal.(*RecordVal)
	if !ok || rec.TypeName != "core.Fail" || (rec.PackageID != "" && rec.PackageID != loader.PkgStdlib) {
		return ""
	}
	causeOpt, ok := rec.Fields["cause"].(*OptVal)
	if !ok || !causeOpt.IsSome {
		return ""
	}
	var b strings.Builder
	b.WriteString("因果链 (cause):")
	cur := rec
	for depth := 0; depth < 64 && cur != nil; depth++ {
		code := ""
		msg := ""
		if cs, ok := cur.Fields["code"].(*StrVal); ok {
			code = cs.V
		}
		if ms, ok := cur.Fields["msg"].(*StrVal); ok {
			msg = ms.V
		}
		fmt.Fprintf(&b, "\n  - [%s] %s", code, msg)
		opt, ok := cur.Fields["cause"].(*OptVal)
		if !ok || !opt.IsSome {
			break
		}
		next, ok := opt.Val.(*RecordVal)
		if !ok || next.TypeName != "core.Fail" {
			break
		}
		if depth == 63 {
			b.WriteString("\n  ... (更多 cause 链已截断)")
			break
		}
		cur = next
	}
	return b.String()
}

func (rt *Runtime) formatTestTryErr(errVal Value, trace *ErrTrace) string {
	msg := "测试中 ? 遇到错误: " + rt.sanitizeValue(errVal)
	if causes := formatCoreFailCausesVal(errVal); causes != "" {
		msg += "\n" + causes
	}
	if tr := FormatErrTrace(trace); tr != "" {
		msg += "\n" + tr
	}
	return msg
}
