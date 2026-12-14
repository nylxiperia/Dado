package dado_rt

import (
	"bytes"
	"context"
	"fmt"
	"hash/fnv"
	"math"
	"strconv"
	"strings"
)

type Unit struct{}

func (Unit) DadoEqual(other any) bool {
	_, ok := other.(Unit)
	return ok
}

func (Unit) DadoHash() uint64     { return 0x9e3779b97f4a7c15 }
func (Unit) DadoDebugStr() string { return "()" }
func (Unit) DadoString() string   { return "()" }
func (Unit) DadoFreeze()          {}

// Abort 表示 Dado 运行时硬中止（溢出、除零、越界、assert 失败等），可被 task.scope / sync.box_update 隔离捕获。
type Abort struct {
	Msg string
}

func (a Abort) Error() string { return a.Msg }

func RaiseAbort(msg string) {
	panic(Abort{Msg: strings.ToValidUTF8(msg, "\uFFFD")})
}

func InternalAbort(_ context.Context, msg string) Unit {
	RaiseAbort(msg)
	return Unit{}
}

func FormatAbort(r any) string {
	if a, ok := r.(Abort); ok {
		return strings.ToValidUTF8(a.Msg, "\uFFFD")
	}
	return strings.ToValidUTF8(fmt.Sprintf("%v", r), "\uFFFD")
}

// ---------- 调用栈深度保护（对齐解释器 maxCallDepth = 2048，按任务/goroutine 隔离） ----------

const MaxCallDepth = 2048

type callDepthKey struct{}

type CallDepth struct {
	n int
}

func WithFreshDepth(ctx context.Context) context.Context {
	if ctx == nil {
		ctx = context.Background()
	}
	return context.WithValue(ctx, callDepthKey{}, &CallDepth{})
}

func EnterCall(ctx context.Context) (context.Context, *CallDepth) {
	if ctx == nil {
		ctx = context.Background()
	}
	d, ok := ctx.Value(callDepthKey{}).(*CallDepth)
	if !ok || d == nil {
		d = &CallDepth{n: 1}
		return context.WithValue(ctx, callDepthKey{}, d), d
	}
	d.n++
	if d.n > MaxCallDepth {
		d.n--
		RaiseAbort(fmt.Sprintf("[STACK_OVERFLOW] 调用栈深度超过上限 (%d)，疑似发生无限递归", MaxCallDepth))
	}
	return ctx, d
}

func ExitCall(d *CallDepth) {
	if d != nil && d.n > 0 {
		d.n--
	}
}

func Zero[T any]() T {
	var z T
	return z
}

func Box[T any](v T) *T {
	return &v
}

func Unbox[T any](p *T) T {
	if p == nil {
		var z T
		return z
	}
	return *p
}

func CloneBox[T any](p **T) *T {
	if *p == nil {
		var z T
		*p = &z
		return *p
	}
	cp := **p
	*p = &cp
	return *p
}

func UnboxBridgeNonNil[T any](bridgeName string, p *T) T {
	if p == nil {
		RaiseAbort(fmt.Sprintf("[BRIDGE_CONTRACT_VIOLATION] bridge %s 返回了空递归结构体指针", bridgeName))
	}
	return *p
}

type DadoEqualer interface {
	DadoEqual(other any) bool
}

type DadoHasher interface {
	DadoHash() uint64
}

type DadoDebugger interface {
	DadoDebugStr() string
}

type DadoStringer interface {
	DadoString() string
}

type DadoErrCoder interface {
	DadoErrCode() string
}

type Freezable interface {
	DadoFreeze()
}

type DadoValue interface {
	DadoEqualer
	DadoHasher
	DadoDebugger
	DadoStringer
	Freezable
}

func FreezeVal(v any) {
	if f, ok := v.(Freezable); ok && f != nil {
		f.DadoFreeze()
	}
}

func Equal(a, b any) bool {
	if a == nil && b == nil {
		return true
	}
	if a == nil || b == nil {
		return false
	}
	switch x := a.(type) {
	case int64:
		y, ok := b.(int64)
		return ok && x == y
	case float64:
		y, ok := b.(float64)
		return ok && x == y
	case bool:
		y, ok := b.(bool)
		return ok && x == y
	case string:
		y, ok := b.(string)
		return ok && x == y
	case []byte:
		y, ok := b.([]byte)
		return ok && bytes.Equal(x, y)
	case Unit:
		_, ok := b.(Unit)
		return ok
	case DadoEqualer:
		return x.DadoEqual(b)
	}
	return false
}

func HashCombine(seed, v uint64) uint64 {
	return seed ^ (v + 0x9e3779b97f4a7c15 + (seed << 6) + (seed >> 2))
}

func HashString(s string) uint64 {
	h := fnv.New64a()
	_, _ = h.Write([]byte(s))
	return h.Sum64()
}

func HashValue(v any) uint64 {
	if v == nil {
		return 0
	}
	switch x := v.(type) {
	case int64:
		return uint64(x) * 0x9e3779b97f4a7c15
	case bool:
		if x {
			return 0x517cc1b727220a95
		}
		return 0x2545f4914f6cdd1d
	case string:
		return HashString(x)
	case []byte:
		h := fnv.New64a()
		_, _ = h.Write(x)
		return h.Sum64()
	case Unit:
		return 0x9e3779b97f4a7c15
	case DadoHasher:
		return x.DadoHash()
	}
	return 0
}

// DebugStr 与解释器 sanitizeValue 100% 对齐：对 sealed type 脱敏、句柄输出 <handle ...>、函数输出 <fn>（零 reflect）。
func DebugStr(v any) string {
	if v == nil {
		return "<nil>"
	}
	switch x := v.(type) {
	case int64:
		return strconv.FormatInt(x, 10)
	case float64:
		return strconv.FormatFloat(x, 'g', -1, 64)
	case bool:
		return strconv.FormatBool(x)
	case string:
		return strconv.Quote(x)
	case Unit:
		return "()"
	case DadoDebugger:
		return x.DadoDebugStr()
	default:
		return "<fn>"
	}
}

// FormatVal 与解释器 formatVal 对齐（容器内部字段/元素打印，字符串带引号）。
func FormatVal(v any) string {
	if v == nil {
		return "<nil>"
	}
	switch x := v.(type) {
	case int64:
		return strconv.FormatInt(x, 10)
	case float64:
		return strconv.FormatFloat(x, 'g', -1, 64)
	case bool:
		return strconv.FormatBool(x)
	case string:
		return strconv.Quote(x)
	case Unit:
		return "()"
	case DadoStringer:
		return x.DadoString()
	default:
		return "<fn>"
	}
}

// DisplayAppResult 格式化 app 顶层返回值（与 dado run 100% 对齐）。
func DisplayAppResult(v any) (text string, shouldPrint bool, isErrRes bool) {
	if _, isUnit := v.(Unit); isUnit {
		return "", false, false
	}
	if rc, ok := v.(interface{ IsResErr() bool }); ok {
		isErrRes = rc.IsResErr()
	}
	if s, isStr := v.(string); isStr {
		return s, true, false
	}
	return FormatVal(v), true, isErrRes
}

// CoreFail 对应内置标准类型 core.Fail（F_cause 使用指针间接层适配内联 Opt[T]）
type CoreFail struct {
	F_code  string
	F_msg   string
	F_cause *Opt[CoreFail]
}

func MakeFail(code, msg string, cause Opt[CoreFail]) CoreFail {
	if !cause.IsSome() {
		return CoreFail{F_code: code, F_msg: msg}
	}
	return CoreFail{F_code: code, F_msg: msg, F_cause: Box(cause)}
}

// CloneCoreFail 深拷贝 CoreFail 的 F_cause 指针链（无 cause 时零堆分配），用于跨 host/go/ 桥接边界双向隔离指针。
func CloneCoreFail(f CoreFail) CoreFail {
	ca := Unbox(f.F_cause)
	if !ca.IsSome() {
		return CoreFail{F_code: f.F_code, F_msg: f.F_msg}
	}
	return CoreFail{
		F_code:  f.F_code,
		F_msg:   f.F_msg,
		F_cause: Box(Some(CloneCoreFail(ca.Unwrap()))),
	}
}

func (f CoreFail) DadoEqual(other any) bool {
	o, ok := other.(CoreFail)
	if !ok {
		return false
	}
	return f.F_code == o.F_code && f.F_msg == o.F_msg && Unbox(f.F_cause).DadoEqual(Unbox(o.F_cause))
}

func (f CoreFail) DadoHash() uint64 {
	h := HashString("stdlib::core.Fail")
	h = HashCombine(h, HashString(f.F_code))
	h = HashCombine(h, HashString(f.F_msg))
	h = HashCombine(h, Unbox(f.F_cause).DadoHash())
	return h
}

func (f CoreFail) DadoDebugStr() string {
	return fmt.Sprintf("core.Fail { code: %s, msg: %s, cause: %s }",
		DebugStr(f.F_code), DebugStr(f.F_msg), Unbox(f.F_cause).DadoDebugStr())
}

func (f CoreFail) DadoString() string {
	return fmt.Sprintf("core.Fail { code: %s, msg: %s, cause: %s }",
		FormatVal(f.F_code), FormatVal(f.F_msg), Unbox(f.F_cause).DadoString())
}

func (f CoreFail) DadoErrCode() string { return "core.Fail" }
func (f CoreFail) DadoFreeze()         {}

// WrapTryErr 将任意领域错误按 ? 规则装入 core.Fail（保留完整领域前缀与外部依赖 <dep>:: 前缀，并对 sealed 脱敏）。
func WrapTryErr(errVal any) CoreFail {
	if cf, ok := errVal.(CoreFail); ok {
		return cf
	}
	code := "DOMAIN_ERR"
	if ec, ok := errVal.(DadoErrCoder); ok {
		code = ec.DadoErrCode()
	}
	return MakeFail(code, DebugStr(errVal), None[CoreFail]())
}

// ---------- 溢出/除零保真算术 ----------

func AddInt(a, b int64) int64 {
	if (b > 0 && a > math.MaxInt64-b) || (b < 0 && a < math.MinInt64-b) {
		RaiseAbort(fmt.Sprintf("[INT_OVERFLOW] 整数加法溢出: %d + %d", a, b))
	}
	return a + b
}

func SubInt(a, b int64) int64 {
	if (b < 0 && a > math.MaxInt64+b) || (b > 0 && a < math.MinInt64+b) {
		RaiseAbort(fmt.Sprintf("[INT_OVERFLOW] 整数减法溢出: %d - %d", a, b))
	}
	return a - b
}

func MulInt(a, b int64) int64 {
	if a == 0 || b == 0 {
		return 0
	}
	if (a == math.MinInt64 && b == -1) || (b == math.MinInt64 && a == -1) {
		RaiseAbort(fmt.Sprintf("[INT_OVERFLOW] 整数乘法溢出: %d * %d", a, b))
	}
	res := a * b
	if res/a != b {
		RaiseAbort(fmt.Sprintf("[INT_OVERFLOW] 整数乘法溢出: %d * %d", a, b))
	}
	return res
}

func DivInt(a, b int64) int64 {
	if b == 0 {
		RaiseAbort(fmt.Sprintf("[DIV_BY_ZERO] 整数除零错误: %d / 0", a))
	}
	if a == math.MinInt64 && b == -1 {
		RaiseAbort(fmt.Sprintf("[INT_OVERFLOW] 整数除法溢出: %d / -1", a))
	}
	return a / b
}

func ModInt(a, b int64) int64 {
	if b == 0 {
		RaiseAbort(fmt.Sprintf("[DIV_BY_ZERO] 整数取模除零错误: %d %% 0", a))
	}
	if a == math.MinInt64 && b == -1 {
		return 0
	}
	return a % b
}

func NegInt(a int64) int64 {
	if a == math.MinInt64 {
		RaiseAbort(fmt.Sprintf("[INT_OVERFLOW] 整数取负溢出: -(%d)", a))
	}
	return -a
}

func DivFloat(a, b float64) float64 {
	if b == 0 {
		RaiseAbort("[DIV_BY_ZERO] 浮点除零错误")
	}
	return a / b
}

// ---------- 基础原子转换原语 ----------

func CoreDebugStr[T any](_ context.Context, val T) string {
	return DebugStr(val)
}

func WithCleanup[T any](ctx context.Context, work func(context.Context) T, cleanup func(context.Context) Unit) T {
	var out T
	var workPanic any
	var workPanicked bool
	func() {
		defer func() {
			if r := recover(); r != nil {
				workPanic = r
				workPanicked = true
			}
		}()
		out = work(ctx)
	}()

	var cleanPanic any
	var cleanPanicked bool
	func() {
		defer func() {
			if r := recover(); r != nil {
				cleanPanic = r
				cleanPanicked = true
			}
		}()
		cleanup(ctx)
	}()

	if workPanicked {
		if cleanPanicked {
			RaiseAbort(fmt.Sprintf("%s (cleanup 同样触发硬中止: %s)", FormatAbort(workPanic), FormatAbort(cleanPanic)))
		}
		panic(workPanic)
	}
	if cleanPanicked {
		panic(cleanPanic)
	}
	return out
}

func IntToStr(_ context.Context, val int64) string {
	return strconv.FormatInt(val, 10)
}

func IntToFloat(_ context.Context, val int64) float64 {
	return float64(val)
}

func FloatToStr(_ context.Context, val float64) string {
	return strconv.FormatFloat(val, 'g', -1, 64)
}

func FloatToInt(_ context.Context, val float64) int64 {
	if math.IsNaN(val) || math.IsInf(val, 0) {
		RaiseAbort("[FLOAT_CONVERT] float.to_int 无法转换 NaN 或 Inf")
	}
	return int64(val)
}

func StrToInt(_ context.Context, text string) Res[int64, CoreFail] {
	n, err := strconv.ParseInt(strings.TrimSpace(text), 10, 64)
	if err != nil {
		return Err[int64, CoreFail](MakeFail("PARSE_INT", fmt.Sprintf("无法将 %q 转为 int", text), None[CoreFail]()))
	}
	return Ok[int64, CoreFail](n)
}

func StrToFloat(_ context.Context, text string) Res[float64, CoreFail] {
	f, err := strconv.ParseFloat(strings.TrimSpace(text), 64)
	if err != nil || math.IsNaN(f) || math.IsInf(f, 0) {
		return Err[float64, CoreFail](MakeFail("PARSE_FLOAT", fmt.Sprintf("无法将 %q 转为有限 float", text), None[CoreFail]()))
	}
	return Ok[float64, CoreFail](f)
}

func AssertFail(ctx context.Context, msg string) Unit {
	if loc := LocFromCtx(ctx); loc != "" {
		RaiseAbort(loc + ": " + msg)
	}
	RaiseAbort(msg)
	return Unit{}
}
