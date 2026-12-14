package dado_rt

import (
	"bytes"
	"context"
	"errors"
	"fmt"
	"io"
	"math"
	"os"
	"os/exec"
	"runtime"
	"sort"
	"strconv"
	"strings"
	"sync"
	"time"
	"unicode/utf8"
)

// ---------- fs.OpenMode ----------

type OpenMode interface {
	DadoValue
	openModeName() string
}

type OpenModeRead struct{}
type OpenModeWrite struct{}
type OpenModeAppend struct{}
type OpenModeReadWrite struct{}

func (OpenModeRead) openModeName() string      { return "Read" }
func (OpenModeWrite) openModeName() string     { return "Write" }
func (OpenModeAppend) openModeName() string    { return "Append" }
func (OpenModeReadWrite) openModeName() string { return "ReadWrite" }

func (OpenModeRead) DadoEqual(o any) bool      { _, ok := o.(OpenModeRead); return ok }
func (OpenModeWrite) DadoEqual(o any) bool     { _, ok := o.(OpenModeWrite); return ok }
func (OpenModeAppend) DadoEqual(o any) bool    { _, ok := o.(OpenModeAppend); return ok }
func (OpenModeReadWrite) DadoEqual(o any) bool { _, ok := o.(OpenModeReadWrite); return ok }

func (OpenModeRead) DadoHash() uint64      { return HashString("stdlib::fs.OpenMode.Read") }
func (OpenModeWrite) DadoHash() uint64     { return HashString("stdlib::fs.OpenMode.Write") }
func (OpenModeAppend) DadoHash() uint64    { return HashString("stdlib::fs.OpenMode.Append") }
func (OpenModeReadWrite) DadoHash() uint64 { return HashString("stdlib::fs.OpenMode.ReadWrite") }

func (OpenModeRead) DadoDebugStr() string      { return "fs.OpenMode.Read" }
func (OpenModeWrite) DadoDebugStr() string     { return "fs.OpenMode.Write" }
func (OpenModeAppend) DadoDebugStr() string    { return "fs.OpenMode.Append" }
func (OpenModeReadWrite) DadoDebugStr() string { return "fs.OpenMode.ReadWrite" }

func (OpenModeRead) DadoString() string      { return "fs.OpenMode.Read" }
func (OpenModeWrite) DadoString() string     { return "fs.OpenMode.Write" }
func (OpenModeAppend) DadoString() string    { return "fs.OpenMode.Append" }
func (OpenModeReadWrite) DadoString() string { return "fs.OpenMode.ReadWrite" }

func (OpenModeRead) DadoErrCode() string      { return "fs.OpenMode.Read" }
func (OpenModeWrite) DadoErrCode() string     { return "fs.OpenMode.Write" }
func (OpenModeAppend) DadoErrCode() string    { return "fs.OpenMode.Append" }
func (OpenModeReadWrite) DadoErrCode() string { return "fs.OpenMode.ReadWrite" }

func (OpenModeRead) DadoFreeze()      {}
func (OpenModeWrite) DadoFreeze()     {}
func (OpenModeAppend) DadoFreeze()    {}
func (OpenModeReadWrite) DadoFreeze() {}

// ---------- fs.File 围栏句柄 ----------

type FSFile struct {
	mu        sync.Mutex
	f         *os.File
	closed    bool
	dirty     bool
	syncCount int
	mode      string
}

func (fh *FSFile) DadoDebugStr() string { return "<handle fs.File>" }
func (fh *FSFile) DadoString() string   { return "<handle fs.File>" }
func (fh *FSFile) DadoFreeze()          {}

func (fh *FSFile) SyncCount() int {
	fh.mu.Lock()
	n := fh.syncCount
	fh.mu.Unlock()
	return n
}

func (fh *FSFile) close(syncFirst bool) error {
	fh.mu.Lock()
	defer fh.mu.Unlock()
	if fh.closed {
		return nil
	}
	fh.closed = true
	var firstErr error
	if syncFirst && fh.dirty && fh.mode != "Read" && fh.f != nil {
		fh.syncCount++
		if err := fh.f.Sync(); err != nil {
			firstErr = err
		} else {
			fh.dirty = false
		}
	}
	if fh.f != nil {
		if err := fh.f.Close(); err != nil && firstErr == nil {
			firstErr = err
		}
		fh.f = nil
	}
	return firstErr
}

// ---------- fs.* 原语 ----------

func FSReadText(ctx context.Context, path string) Res[string, CoreFail] {
	if _pbt := PerfBridgeStart(); !_pbt.IsZero() {
		defer PerfBridgeEnd(ctx, _pbt)
	}
	data, err := os.ReadFile(path)
	if err != nil {
		return Err[string, CoreFail](MakeFail("FS_READ", err.Error(), None[CoreFail]()))
	}
	if !utf8.Valid(data) {
		return Err[string, CoreFail](MakeFail("FS_INVALID_UTF8", fmt.Sprintf("文件 %s 不是合法 UTF-8 编码", path), None[CoreFail]()))
	}
	return Ok[string, CoreFail](string(data))
}

func FSWriteText(ctx context.Context, path, text string) Res[Unit, CoreFail] {
	if _pbt := PerfBridgeStart(); !_pbt.IsZero() {
		defer PerfBridgeEnd(ctx, _pbt)
	}
	if err := os.WriteFile(path, []byte(text), 0644); err != nil {
		return Err[Unit, CoreFail](MakeFail("FS_WRITE", err.Error(), None[CoreFail]()))
	}
	return Ok[Unit, CoreFail](Unit{})
}

func FSReadBytes(ctx context.Context, path string) Res[Bytes, CoreFail] {
	if _pbt := PerfBridgeStart(); !_pbt.IsZero() {
		defer PerfBridgeEnd(ctx, _pbt)
	}
	data, err := os.ReadFile(path)
	if err != nil {
		return Err[Bytes, CoreFail](MakeFail("FS_READ", err.Error(), None[CoreFail]()))
	}
	return Ok[Bytes, CoreFail](Bytes{Data: data})
}

func FSWriteBytes(ctx context.Context, path string, raw Bytes) Res[Unit, CoreFail] {
	if _pbt := PerfBridgeStart(); !_pbt.IsZero() {
		defer PerfBridgeEnd(ctx, _pbt)
	}
	if err := os.WriteFile(path, raw.Data, 0644); err != nil {
		return Err[Unit, CoreFail](MakeFail("FS_WRITE", err.Error(), None[CoreFail]()))
	}
	return Ok[Unit, CoreFail](Unit{})
}

func FSExists(ctx context.Context, path string) bool {
	if _pbt := PerfBridgeStart(); !_pbt.IsZero() {
		defer PerfBridgeEnd(ctx, _pbt)
	}
	_, err := os.Stat(path)
	return err == nil
}

func FSListDir(ctx context.Context, path string) Res[List[string], CoreFail] {
	if _pbt := PerfBridgeStart(); !_pbt.IsZero() {
		defer PerfBridgeEnd(ctx, _pbt)
	}
	entries, err := os.ReadDir(path)
	if err != nil {
		return Err[List[string], CoreFail](MakeFail("FS_LIST_DIR", err.Error(), None[CoreFail]()))
	}
	names := make([]string, len(entries))
	for i, en := range entries {
		names[i] = strings.ToValidUTF8(en.Name(), "\uFFFD")
	}
	sort.Strings(names)
	return Ok[List[string], CoreFail](NewList(names...))
}

func FSMkdirAll(ctx context.Context, path string) Res[Unit, CoreFail] {
	if _pbt := PerfBridgeStart(); !_pbt.IsZero() {
		defer PerfBridgeEnd(ctx, _pbt)
	}
	if err := os.MkdirAll(path, 0755); err != nil {
		return Err[Unit, CoreFail](MakeFail("FS_MKDIR", err.Error(), None[CoreFail]()))
	}
	return Ok[Unit, CoreFail](Unit{})
}

func FSRemove(ctx context.Context, path string) Res[Unit, CoreFail] {
	if _pbt := PerfBridgeStart(); !_pbt.IsZero() {
		defer PerfBridgeEnd(ctx, _pbt)
	}
	if err := os.Remove(path); err != nil {
		return Err[Unit, CoreFail](MakeFail("FS_REMOVE", err.Error(), None[CoreFail]()))
	}
	return Ok[Unit, CoreFail](Unit{})
}

func FSRename(ctx context.Context, from, to string) Res[Unit, CoreFail] {
	if _pbt := PerfBridgeStart(); !_pbt.IsZero() {
		defer PerfBridgeEnd(ctx, _pbt)
	}
	if err := os.Rename(from, to); err != nil {
		return Err[Unit, CoreFail](MakeFail("FS_RENAME", err.Error(), None[CoreFail]()))
	}
	return Ok[Unit, CoreFail](Unit{})
}

func FSWithOpen[T any](ctx context.Context, path string, mode OpenMode, f func(context.Context, *FSFile) Res[T, CoreFail], syncOnClose bool) Res[T, CoreFail] {
	modeName := mode.openModeName()
	var flag int
	switch modeName {
	case "Read":
		flag = os.O_RDONLY
	case "Write":
		flag = os.O_CREATE | os.O_WRONLY | os.O_TRUNC
	case "Append":
		flag = os.O_CREATE | os.O_WRONLY | os.O_APPEND
	case "ReadWrite":
		flag = os.O_CREATE | os.O_RDWR
	default:
		return Err[T, CoreFail](MakeFail("FS_OPEN", fmt.Sprintf("未知打开模式: %s", modeName), None[CoreFail]()))
	}
	openStart := PerfBridgeStart()
	osFile, err := os.OpenFile(path, flag, 0644)
	PerfBridgeEnd(ctx, openStart)
	if err != nil {
		return Err[T, CoreFail](MakeFail("FS_OPEN", err.Error(), None[CoreFail]()))
	}
	// Write 模式发生新建或截断，dirty 初值为 true；其余模式初值为 false
	fh := &FSFile{f: osFile, mode: modeName, dirty: modeName == "Write"}
	closeTimed := func(syncFirst bool) error {
		cs := PerfBridgeStart()
		cerr := fh.close(syncFirst)
		PerfBridgeEnd(ctx, cs)
		return cerr
	}
	var res Res[T, CoreFail]
	panicked := true
	defer func() {
		if panicked {
			_ = closeTimed(false)
		}
	}()
	res = f(ctx, fh)
	panicked = false
	if res.IsOk() {
		if closeErr := closeTimed(syncOnClose); closeErr != nil {
			return Err[T, CoreFail](MakeFail("FS_CLOSE", closeErr.Error(), None[CoreFail]()))
		}
		return res
	}
	_ = closeTimed(false)
	return res
}

func FSRead(ctx context.Context, file *FSFile, maxBytes int64) Res[Bytes, CoreFail] {
	if _pbt := PerfBridgeStart(); !_pbt.IsZero() {
		defer PerfBridgeEnd(ctx, _pbt)
	}
	if file == nil {
		return Err[Bytes, CoreFail](MakeFail("FS_INVALID_HANDLE", "非法 fs.File 句柄", None[CoreFail]()))
	}
	if maxBytes < 0 {
		return Err[Bytes, CoreFail](MakeFail("FS_INVALID_ARG", fmt.Sprintf("max_bytes 不能为负数: %d", maxBytes), None[CoreFail]()))
	}
	file.mu.Lock()
	defer file.mu.Unlock()
	if file.closed || file.f == nil {
		return Err[Bytes, CoreFail](MakeFail("FS_CLOSED", "文件句柄已关闭或已离开 fs.with_open 围栏", None[CoreFail]()))
	}
	if maxBytes == 0 {
		return Ok[Bytes, CoreFail](Bytes{})
	}
	data, err := io.ReadAll(io.LimitReader(file.f, maxBytes))
	if err != nil {
		return Err[Bytes, CoreFail](MakeFail("FS_READ", err.Error(), None[CoreFail]()))
	}
	return Ok[Bytes, CoreFail](Bytes{Data: data})
}

func FSWrite(ctx context.Context, file *FSFile, raw Bytes) Res[int64, CoreFail] {
	if _pbt := PerfBridgeStart(); !_pbt.IsZero() {
		defer PerfBridgeEnd(ctx, _pbt)
	}
	if file == nil {
		return Err[int64, CoreFail](MakeFail("FS_INVALID_HANDLE", "非法 fs.File 句柄", None[CoreFail]()))
	}
	file.mu.Lock()
	defer file.mu.Unlock()
	if file.closed || file.f == nil {
		return Err[int64, CoreFail](MakeFail("FS_CLOSED", "文件句柄已关闭或已离开 fs.with_open 围栏", None[CoreFail]()))
	}
	n, err := file.f.Write(raw.Data)
	if n > 0 || err == nil {
		file.dirty = true
	}
	if err != nil {
		return Err[int64, CoreFail](MakeFail("FS_WRITE", err.Error(), None[CoreFail]()))
	}
	return Ok[int64, CoreFail](int64(n))
}

func FSFlush(ctx context.Context, file *FSFile) Res[Unit, CoreFail] {
	if _pbt := PerfBridgeStart(); !_pbt.IsZero() {
		defer PerfBridgeEnd(ctx, _pbt)
	}
	if file == nil {
		return Err[Unit, CoreFail](MakeFail("FS_INVALID_HANDLE", "非法 fs.File 句柄", None[CoreFail]()))
	}
	file.mu.Lock()
	defer file.mu.Unlock()
	if file.closed || file.f == nil {
		return Err[Unit, CoreFail](MakeFail("FS_CLOSED", "文件句柄已关闭或已离开 fs.with_open 围栏", None[CoreFail]()))
	}
	if file.mode != "Read" {
		file.syncCount++
		if err := file.f.Sync(); err != nil {
			return Err[Unit, CoreFail](MakeFail("FS_FLUSH", err.Error(), None[CoreFail]()))
		}
		file.dirty = false
	}
	return Ok[Unit, CoreFail](Unit{})
}

// ---------- sys.* 原语与 CLI 参数解析 ----------

type ExecResult struct {
	F_exit_ucode int64
	F_stdout     string
	F_stderr     string
}

func (r ExecResult) DadoEqual(other any) bool {
	o, ok := other.(ExecResult)
	return ok && r.F_exit_ucode == o.F_exit_ucode && r.F_stdout == o.F_stdout && r.F_stderr == o.F_stderr
}

func (r ExecResult) DadoHash() uint64 {
	h := HashString("stdlib::sys.ExecResult")
	h = HashCombine(h, HashValue(r.F_exit_ucode))
	h = HashCombine(h, HashString(r.F_stdout))
	h = HashCombine(h, HashString(r.F_stderr))
	return h
}

func (r ExecResult) DadoDebugStr() string {
	return fmt.Sprintf("sys.ExecResult { exit_code: %d, stdout: %s, stderr: %s }",
		r.F_exit_ucode, DebugStr(r.F_stdout), DebugStr(r.F_stderr))
}

func (r ExecResult) DadoString() string {
	return fmt.Sprintf("sys.ExecResult { exit_code: %d, stdout: %s, stderr: %s }",
		r.F_exit_ucode, FormatVal(r.F_stdout), FormatVal(r.F_stderr))
}

func (r ExecResult) DadoErrCode() string { return "sys.ExecResult" }

func (r ExecResult) DadoFreeze() {}

var (
	stdoutMu sync.Mutex
	stdinMu  sync.Mutex
	cliArgs  []string
)

func SetCLIArgs(args []string) {
	cliArgs = append([]string(nil), args...)
}

func SysPrint(ctx context.Context, text string) Unit {
	if _pbt := PerfBridgeStart(); !_pbt.IsZero() {
		defer PerfBridgeEnd(ctx, _pbt)
	}
	stdoutMu.Lock()
	defer stdoutMu.Unlock()
	fmt.Fprintln(os.Stdout, text)
	return Unit{}
}

func SysEprint(ctx context.Context, text string) Unit {
	if _pbt := PerfBridgeStart(); !_pbt.IsZero() {
		defer PerfBridgeEnd(ctx, _pbt)
	}
	stdoutMu.Lock()
	defer stdoutMu.Unlock()
	fmt.Fprintln(os.Stderr, text)
	return Unit{}
}

func SysReadStdin(ctx context.Context) Res[string, CoreFail] {
	if _pbt := PerfBridgeStart(); !_pbt.IsZero() {
		defer PerfBridgeEnd(ctx, _pbt)
	}
	stdinMu.Lock()
	data, err := io.ReadAll(os.Stdin)
	stdinMu.Unlock()
	if err != nil {
		return Err[string, CoreFail](MakeFail("SYS_STDIN", err.Error(), None[CoreFail]()))
	}
	if !utf8.Valid(data) {
		return Err[string, CoreFail](MakeFail("SYS_INVALID_UTF8", "标准输入包含非法 UTF-8 字节", None[CoreFail]()))
	}
	return Ok[string, CoreFail](string(data))
}

func SysEnv(ctx context.Context, key string) Opt[string] {
	if _pbt := PerfBridgeStart(); !_pbt.IsZero() {
		defer PerfBridgeEnd(ctx, _pbt)
	}
	if val, ok := os.LookupEnv(key); ok {
		return Some(strings.ToValidUTF8(val, "\uFFFD"))
	}
	return None[string]()
}

func SysArgs(ctx context.Context) List[string] {
	if _pbt := PerfBridgeStart(); !_pbt.IsZero() {
		defer PerfBridgeEnd(ctx, _pbt)
	}
	if len(cliArgs) == 0 {
		return List[string]{}
	}
	out := make([]string, len(cliArgs))
	for i, a := range cliArgs {
		out[i] = strings.ToValidUTF8(a, "\uFFFD")
	}
	return NewList(out...)
}

func SysClockNow(ctx context.Context) int64 {
	if _pbt := PerfBridgeStart(); !_pbt.IsZero() {
		defer PerfBridgeEnd(ctx, _pbt)
	}
	return time.Now().UnixMilli()
}

func SysCpuCount(ctx context.Context) int64 {
	if _pbt := PerfBridgeStart(); !_pbt.IsZero() {
		defer PerfBridgeEnd(ctx, _pbt)
	}
	n := int64(runtime.NumCPU())
	if n < 1 {
		return 1
	}
	return n
}

func SysExec(parentCtx context.Context, cmd string, args List[string], timeoutMs int64) Res[ExecResult, CoreFail] {
	if _pbt := PerfBridgeStart(); !_pbt.IsZero() {
		defer PerfBridgeEnd(parentCtx, _pbt)
	}
	if strings.TrimSpace(cmd) == "" {
		return Err[ExecResult, CoreFail](MakeFail("SYS_EXEC", "命令名不能为空", None[CoreFail]()))
	}
	if parentCtx == nil {
		parentCtx = context.Background()
	}
	ctx := parentCtx
	var cancel context.CancelFunc
	if timeoutMs > 0 {
		const maxTimeoutMs = math.MaxInt64 / int64(time.Millisecond)
		durMs := timeoutMs
		if durMs > maxTimeoutMs {
			durMs = maxTimeoutMs
		}
		ctx, cancel = context.WithTimeout(parentCtx, time.Duration(durMs)*time.Millisecond)
		defer cancel()
	}
	c := exec.CommandContext(ctx, cmd, args.rawElems()...)
	c.WaitDelay = 200 * time.Millisecond
	var stdoutBuf, stderrBuf bytes.Buffer
	c.Stdout = &stdoutBuf
	c.Stderr = &stderrBuf

	runErr := c.Run()
	if runErr != nil && ctx.Err() != nil {
		if errors.Is(ctx.Err(), context.DeadlineExceeded) {
			if timeoutMs > 0 {
				return Err[ExecResult, CoreFail](MakeFail("SYS_EXEC_TIMEOUT", fmt.Sprintf("子进程 %s 执行超时（%dms）", cmd, timeoutMs), None[CoreFail]()))
			}
			return Err[ExecResult, CoreFail](MakeFail("SYS_EXEC_TIMEOUT", fmt.Sprintf("子进程 %s 因任务组超时已终止", cmd), None[CoreFail]()))
		}
		return Err[ExecResult, CoreFail](MakeFail("SYS_EXEC_CANCELLED", fmt.Sprintf("子进程 %s 已被取消", cmd), None[CoreFail]()))
	}
	exitCode := int64(0)
	if runErr != nil {
		var exitErr *exec.ExitError
		if errors.As(runErr, &exitErr) {
			exitCode = int64(exitErr.ExitCode())
		} else {
			return Err[ExecResult, CoreFail](MakeFail("SYS_EXEC", runErr.Error(), None[CoreFail]()))
		}
	}
	return Ok[ExecResult, CoreFail](ExecResult{
		F_exit_ucode: exitCode,
		F_stdout:     strings.ToValidUTF8(stdoutBuf.String(), "\uFFFD"),
		F_stderr:     strings.ToValidUTF8(stderrBuf.String(), "\uFFFD"),
	})
}

func ParseNamedCLIArgs(args []string) (map[string]string, []string, bool, error) {
	m := make(map[string]string)
	for i := 0; i < len(args); i++ {
		tok := args[i]
		if tok == "--" {
			return m, args[i+1:], true, nil
		}
		if !strings.HasPrefix(tok, "--") {
			return nil, nil, false, fmt.Errorf("app 参数必须采用具名形式 --参数名 值，得到 %q", tok)
		}
		trimmed := strings.TrimPrefix(tok, "--")
		if eqIdx := strings.IndexByte(trimmed, '='); eqIdx >= 0 {
			m[trimmed[:eqIdx]] = trimmed[eqIdx+1:]
			continue
		}
		if i+1 >= len(args) {
			return nil, nil, false, fmt.Errorf("参数 --%s 缺少值", trimmed)
		}
		m[trimmed] = args[i+1]
		i++
	}
	return m, nil, false, nil
}

func ParseIntCLI(raw string) (int64, error)   { return strconv.ParseInt(raw, 10, 64) }
func ParseFloatCLI(raw string) (float64, error) { return strconv.ParseFloat(raw, 64) }
func ParseBoolCLI(raw string) (bool, error)   { return strconv.ParseBool(raw) }
