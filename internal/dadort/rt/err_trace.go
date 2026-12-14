package dado_rt

import (
	"fmt"
	"strings"
)

const (
	MaxErrTraceFrames  = 64
	HalfErrTraceFrames = 32
)

// ErrFrame 记录单次 ? 命中 err 时的静态源码位置与调用标签（与解释器 runtime.ErrFrame 1:1 对称）。
type ErrFrame struct {
	File     string
	Line     int
	Unit     string
	PkgLabel string
	Call     string
}

// ErrTrace 是挂在 Res[T, E] 上的不可变隐藏错误传播链（源头 -> 外层）。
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

// FormatErrTrace 将错误传播链格式化为稳定可读的多行文本（与解释器 100% 一字不差）。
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

func formatCoreFailCauses(errVal any) string {
	cf, ok := errVal.(CoreFail)
	if !ok || !Unbox(cf.F_cause).IsSome() {
		return ""
	}
	var b strings.Builder
	b.WriteString("因果链 (cause):")
	cur := cf
	for depth := 0; depth < 64; depth++ {
		fmt.Fprintf(&b, "\n  - [%s] %s", cur.F_code, cur.F_msg)
		ca := Unbox(cur.F_cause)
		if !ca.IsSome() {
			break
		}
		if depth == 63 {
			b.WriteString("\n  ... (更多 cause 链已截断)")
			break
		}
		cur = ca.Unwrap()
	}
	return b.String()
}

// FormatTestTryErr 生成 dado test 顶层 ? 失败的诊断文本（含因果链与错误传播链，与解释器一字不差）。
func FormatTestTryErr(errVal any, trace *ErrTrace) string {
	msg := "测试中 ? 遇到错误: " + DebugStr(errVal)
	if causes := formatCoreFailCauses(errVal); causes != "" {
		msg += "\n" + causes
	}
	if tr := FormatErrTrace(trace); tr != "" {
		msg += "\n" + tr
	}
	return msg
}

type resErrTracer interface {
	IsResErr() bool
	ErrTrace() *ErrTrace
}

// DisplayAppResultWithTrace 格式化 app 顶层返回值并提取隐藏 ? 错误传播链（stdout 与 stderr 严格分流）。
func DisplayAppResultWithTrace(v any) (text string, traceText string, shouldPrint bool, isErrRes bool) {
	text, shouldPrint, isErrRes = DisplayAppResult(v)
	if isErrRes {
		if rt, ok := v.(resErrTracer); ok {
			traceText = FormatErrTrace(rt.ErrTrace())
		}
	}
	return text, traceText, shouldPrint, isErrRes
}
