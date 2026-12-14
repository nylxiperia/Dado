package runtime

import (
	"bytes"
	"context"
	"dado/internal/loader"
	"errors"
	"fmt"
	"io"
	"math"
	"os"
	"os/exec"
	"path/filepath"
	stdruntime "runtime"
	"sort"
	"strings"
	"sync"
	"time"
	"unicode/utf8"
)

type fsFileHandle struct {
	mu        sync.Mutex
	f         *os.File
	closed    bool
	dirty     bool
	syncCount int
	mode      string // "Read", "Write", "Append", "ReadWrite"
}

func (fh *fsFileHandle) closeLocked(syncFirst bool) error {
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

func (fh *fsFileHandle) close(syncFirst bool) error {
	fh.mu.Lock()
	defer fh.mu.Unlock()
	return fh.closeLocked(syncFirst)
}

func (rt *Runtime) resolveFSPath(raw string) string {
	if raw == "" {
		return ""
	}
	// 严禁调用 filepath.Clean / filepath.Join，避免提前折叠 missing/../a.txt 这类经由不存在中间目录的相对路径，
	// 保证解释器与原生二进制直调 os.* 的路径解析语义 100% 一致。
	if filepath.IsAbs(raw) || filepath.VolumeName(raw) != "" || rt.WorkDir == "" {
		return raw
	}
	if cwd, err := os.Getwd(); err == nil {
		if absWD, err2 := filepath.Abs(rt.WorkDir); err2 == nil && absWD == cwd {
			return raw
		}
	}
	if strings.HasSuffix(rt.WorkDir, string(filepath.Separator)) || strings.HasSuffix(rt.WorkDir, "/") {
		return rt.WorkDir + raw
	}
	return rt.WorkDir + string(filepath.Separator) + raw
}

func makeBytesVal(data []byte) *RecordVal {
	elems := make([]Value, len(data))
	for i, b := range data {
		elems[i] = &IntVal{V: int64(b)}
	}
	return &RecordVal{
		PackageID: loader.PkgStdlib,
		TypeName:  "bytes.Bytes",
		Order:     []string{"raw"},
		Fields:    map[string]Value{"raw": &ListVal{Elems: elems}},
	}
}

func extractBytesFromVal(v Value) []byte {
	rec := v.(*RecordVal)
	elems := rec.Fields["raw"].(*ListVal).Elems
	buf := make([]byte, len(elems))
	for i, el := range elems {
		buf[i] = byte(el.(*IntVal).V)
	}
	return buf
}

// callIOPrimitive 实现次中层规范 §1 & §2 的官方内置最小 fs.* / sys.* 原子原语
func (rt *Runtime) callIOPrimitive(name string, args map[string]Value) (Value, bool, error) {
	if name != "fs.with_open" && (strings.HasPrefix(name, "fs.") || strings.HasPrefix(name, "sys.")) {
		if t0 := rt.perfBridgeStart(); !t0.IsZero() {
			defer rt.perfBridgeEnd(t0)
		}
	}
	switch name {
	// ---------- fs.* 便捷一次性操作 ----------
	case "fs.read_text":
		p := rt.resolveFSPath(args["path"].(*StrVal).V)
		data, err := os.ReadFile(p)
		if err != nil {
			return &ResVal{IsOk: false, Val: MakeCoreFail("FS_READ", err.Error(), nil)}, true, nil
		}
		if !utf8.Valid(data) {
			return &ResVal{IsOk: false, Val: MakeCoreFail("FS_INVALID_UTF8", fmt.Sprintf("文件 %s 不是合法 UTF-8 编码", p), nil)}, true, nil
		}
		return &ResVal{IsOk: true, Val: &StrVal{V: string(data)}}, true, nil

	case "fs.write_text":
		p := rt.resolveFSPath(args["path"].(*StrVal).V)
		text := args["text"].(*StrVal).V
		if err := os.WriteFile(p, []byte(text), 0644); err != nil {
			return &ResVal{IsOk: false, Val: MakeCoreFail("FS_WRITE", err.Error(), nil)}, true, nil
		}
		return &ResVal{IsOk: true, Val: Unit}, true, nil

	case "fs.read_bytes":
		p := rt.resolveFSPath(args["path"].(*StrVal).V)
		data, err := os.ReadFile(p)
		if err != nil {
			return &ResVal{IsOk: false, Val: MakeCoreFail("FS_READ", err.Error(), nil)}, true, nil
		}
		return &ResVal{IsOk: true, Val: makeBytesVal(data)}, true, nil

	case "fs.write_bytes":
		p := rt.resolveFSPath(args["path"].(*StrVal).V)
		data := extractBytesFromVal(args["raw"])
		if err := os.WriteFile(p, data, 0644); err != nil {
			return &ResVal{IsOk: false, Val: MakeCoreFail("FS_WRITE", err.Error(), nil)}, true, nil
		}
		return &ResVal{IsOk: true, Val: Unit}, true, nil

	// ---------- fs.* 目录与元信息 ----------
	case "fs.exists":
		p := rt.resolveFSPath(args["path"].(*StrVal).V)
		_, err := os.Stat(p)
		return &BoolVal{V: err == nil}, true, nil

	case "fs.list_dir":
		p := rt.resolveFSPath(args["path"].(*StrVal).V)
		entries, err := os.ReadDir(p)
		if err != nil {
			return &ResVal{IsOk: false, Val: MakeCoreFail("FS_LIST_DIR", err.Error(), nil)}, true, nil
		}
		names := make([]string, len(entries))
		for i, en := range entries {
			names[i] = strings.ToValidUTF8(en.Name(), "\uFFFD")
		}
		sort.Strings(names)
		elems := make([]Value, len(names))
		for i, nm := range names {
			elems[i] = &StrVal{V: nm}
		}
		return &ResVal{IsOk: true, Val: &ListVal{Elems: elems}}, true, nil

	case "fs.mkdir_all":
		p := rt.resolveFSPath(args["path"].(*StrVal).V)
		if err := os.MkdirAll(p, 0755); err != nil {
			return &ResVal{IsOk: false, Val: MakeCoreFail("FS_MKDIR", err.Error(), nil)}, true, nil
		}
		return &ResVal{IsOk: true, Val: Unit}, true, nil

	case "fs.remove":
		p := rt.resolveFSPath(args["path"].(*StrVal).V)
		if err := os.Remove(p); err != nil {
			return &ResVal{IsOk: false, Val: MakeCoreFail("FS_REMOVE", err.Error(), nil)}, true, nil
		}
		return &ResVal{IsOk: true, Val: Unit}, true, nil

	case "fs.rename":
		src := rt.resolveFSPath(args["from"].(*StrVal).V)
		dst := rt.resolveFSPath(args["to"].(*StrVal).V)
		if err := os.Rename(src, dst); err != nil {
			return &ResVal{IsOk: false, Val: MakeCoreFail("FS_RENAME", err.Error(), nil)}, true, nil
		}
		return &ResVal{IsOk: true, Val: Unit}, true, nil

	// ---------- fs.* 围栏流式句柄 ----------
	case "fs.with_open":
		syncOnClose := false
		if sv, ok := args["sync"].(*BoolVal); ok {
			syncOnClose = sv.V
		}
		v, err := rt.primFSWithOpen(args["path"].(*StrVal).V, args["mode"].(*EnumVal), args["f"].(*FnVal), syncOnClose)
		return v, true, err

	case "fs.read":
		hv := args["file"].(*HandleVal)
		fh, ok := hv.Data.(*fsFileHandle)
		if !ok {
			return &ResVal{IsOk: false, Val: MakeCoreFail("FS_INVALID_HANDLE", "非法 fs.File 句柄", nil)}, true, nil
		}
		maxBytes := args["max_bytes"].(*IntVal).V
		if maxBytes < 0 {
			return &ResVal{IsOk: false, Val: MakeCoreFail("FS_INVALID_ARG", fmt.Sprintf("max_bytes 不能为负数: %d", maxBytes), nil)}, true, nil
		}
		fh.mu.Lock()
		defer fh.mu.Unlock()
		if fh.closed || fh.f == nil {
			return &ResVal{IsOk: false, Val: MakeCoreFail("FS_CLOSED", "文件句柄已关闭或已离开 fs.with_open 围栏", nil)}, true, nil
		}
		if maxBytes == 0 {
			return &ResVal{IsOk: true, Val: makeBytesVal(nil)}, true, nil
		}
		data, err := io.ReadAll(io.LimitReader(fh.f, maxBytes))
		if err != nil {
			return &ResVal{IsOk: false, Val: MakeCoreFail("FS_READ", err.Error(), nil)}, true, nil
		}
		return &ResVal{IsOk: true, Val: makeBytesVal(data)}, true, nil

	case "fs.write":
		hv := args["file"].(*HandleVal)
		fh, ok := hv.Data.(*fsFileHandle)
		if !ok {
			return &ResVal{IsOk: false, Val: MakeCoreFail("FS_INVALID_HANDLE", "非法 fs.File 句柄", nil)}, true, nil
		}
		data := extractBytesFromVal(args["raw"])
		fh.mu.Lock()
		defer fh.mu.Unlock()
		if fh.closed || fh.f == nil {
			return &ResVal{IsOk: false, Val: MakeCoreFail("FS_CLOSED", "文件句柄已关闭或已离开 fs.with_open 围栏", nil)}, true, nil
		}
		n, err := fh.f.Write(data)
		if n > 0 || err == nil {
			fh.dirty = true
		}
		if err != nil {
			return &ResVal{IsOk: false, Val: MakeCoreFail("FS_WRITE", err.Error(), nil)}, true, nil
		}
		return &ResVal{IsOk: true, Val: &IntVal{V: int64(n)}}, true, nil

	case "fs.flush":
		hv := args["file"].(*HandleVal)
		fh, ok := hv.Data.(*fsFileHandle)
		if !ok {
			return &ResVal{IsOk: false, Val: MakeCoreFail("FS_INVALID_HANDLE", "非法 fs.File 句柄", nil)}, true, nil
		}
		fh.mu.Lock()
		defer fh.mu.Unlock()
		if fh.closed || fh.f == nil {
			return &ResVal{IsOk: false, Val: MakeCoreFail("FS_CLOSED", "文件句柄已关闭或已离开 fs.with_open 围栏", nil)}, true, nil
		}
		if fh.mode != "Read" {
			fh.syncCount++
			if err := fh.f.Sync(); err != nil {
				return &ResVal{IsOk: false, Val: MakeCoreFail("FS_FLUSH", err.Error(), nil)}, true, nil
			}
			fh.dirty = false
		}
		return &ResVal{IsOk: true, Val: Unit}, true, nil

	// ---------- sys.* 终端、环境与子进程 ----------
	case "sys.print":
		w := rt.Stdout
		if w == nil {
			w = os.Stdout
		}
		rt.shared.stdoutMu.Lock()
		defer rt.shared.stdoutMu.Unlock()
		fmt.Fprintln(w, args["text"].(*StrVal).V)
		return Unit, true, nil

	case "sys.eprint":
		w := rt.Stderr
		if w == nil {
			w = os.Stderr
		}
		rt.shared.stdoutMu.Lock()
		defer rt.shared.stdoutMu.Unlock()
		fmt.Fprintln(w, args["text"].(*StrVal).V)
		return Unit, true, nil

	case "sys.read_stdin":
		r := rt.Stdin
		if r == nil {
			r = os.Stdin
		}
		rt.shared.stdinMu.Lock()
		data, err := io.ReadAll(r)
		rt.shared.stdinMu.Unlock()
		if err != nil {
			return &ResVal{IsOk: false, Val: MakeCoreFail("SYS_STDIN", err.Error(), nil)}, true, nil
		}
		if !utf8.Valid(data) {
			return &ResVal{IsOk: false, Val: MakeCoreFail("SYS_INVALID_UTF8", "标准输入包含非法 UTF-8 字节", nil)}, true, nil
		}
		return &ResVal{IsOk: true, Val: &StrVal{V: string(data)}}, true, nil

	case "sys.env":
		key := args["key"].(*StrVal).V
		if val, ok := os.LookupEnv(key); ok {
			return &OptVal{IsSome: true, Val: &StrVal{V: strings.ToValidUTF8(val, "\uFFFD")}}, true, nil
		}
		return &OptVal{IsSome: false}, true, nil

	case "sys.args":
		elems := make([]Value, len(rt.Args))
		for i, a := range rt.Args {
			elems[i] = &StrVal{V: strings.ToValidUTF8(a, "\uFFFD")}
		}
		return &ListVal{Elems: elems}, true, nil

	case "sys.clock_now":
		return &IntVal{V: time.Now().UnixMilli()}, true, nil

	case "sys.cpu_count":
		n := int64(stdruntime.NumCPU())
		if n < 1 {
			n = 1
		}
		return &IntVal{V: n}, true, nil

	case "sys.exec":
		v, err := rt.primSysExec(args["cmd"].(*StrVal).V, args["args"].(*ListVal), args["timeout_ms"].(*IntVal).V)
		return v, true, err

	case "sys.stop_chan":
		ch := rt.shared.shutdown.Subscribe()
		return &HandleVal{
			PackageID: loader.PkgStdlib,
			TypeName:  "sync.Chan",
			ID:        rt.newHandleID("stop_chan"),
			Data:      ch,
		}, true, nil
	}
	return nil, false, nil
}

// primFSWithOpen 实现统一围栏防泄漏文件回调：默认 sync: false 仅可靠关闭，sync: true 时按脏标记刷盘并关闭；err/硬中止无条件关闭且保留主错误
func (rt *Runtime) primFSWithOpen(rawPath string, modeEnum *EnumVal, cb *FnVal, syncOnClose bool) (Value, error) {
	p := rt.resolveFSPath(rawPath)
	var flag int
	switch modeEnum.Variant {
	case "Read":
		flag = os.O_RDONLY
	case "Write":
		flag = os.O_CREATE | os.O_WRONLY | os.O_TRUNC
	case "Append":
		flag = os.O_CREATE | os.O_WRONLY | os.O_APPEND
	case "ReadWrite":
		flag = os.O_CREATE | os.O_RDWR
	default:
		return &ResVal{IsOk: false, Val: MakeCoreFail("FS_OPEN", fmt.Sprintf("未知打开模式: %s", modeEnum.Variant), nil)}, nil
	}

	tOpen := rt.perfBridgeStart()
	f, err := os.OpenFile(p, flag, 0644)
	rt.perfBridgeEnd(tOpen)
	if err != nil {
		return &ResVal{IsOk: false, Val: MakeCoreFail("FS_OPEN", err.Error(), nil)}, nil
	}

	// Write 模式发生新建或截断，dirty 初值为 true；其余模式初值为 false
	fh := &fsFileHandle{f: f, mode: modeEnum.Variant, dirty: modeEnum.Variant == "Write"}
	closeTimed := func(syncFirst bool) error {
		tc := rt.perfBridgeStart()
		cerr := fh.close(syncFirst)
		rt.perfBridgeEnd(tc)
		return cerr
	}
	handle := &HandleVal{
		PackageID: loader.PkgStdlib,
		TypeName:  "fs.File",
		ID:        rt.newHandleID("file"),
		Data:      fh,
	}

	// 若回调触发 Go panic，无条件关闭句柄并保持原 panic 传播
	var out Value
	var cbErr error
	func() {
		defer func() {
			if r := recover(); r != nil {
				_ = closeTimed(false)
				panic(r)
			}
		}()
		out, cbErr = rt.invokeFnSingleArg(cb, handle)
	}()

	// 若回调触发运行时硬中止，无条件关闭句柄并保留主硬中止错误
	if cbErr != nil {
		_ = closeTimed(false)
		return nil, cbErr
	}

	// 若回调返回业务 err(e)，无条件关闭句柄并保留主错误不被关闭错误覆盖
	if rv, isRes := out.(*ResVal); isRes && !rv.IsOk {
		_ = closeTimed(false)
		return out, nil
	}

	// 回调正常返回 ok(v)：按 syncOnClose 与 dirty 标记决定是否刷盘，再关闭；失败则转为 err(core.Fail) 上报
	if closeErr := closeTimed(syncOnClose); closeErr != nil {
		return &ResVal{IsOk: false, Val: MakeCoreFail("FS_CLOSE", closeErr.Error(), nil)}, nil
	}
	return out, nil
}

// primSysExec 直接通过 exec.CommandContext 执行外部子进程（禁止 shell 拼接），继承 rt.Ctx 与超时并清理 UTF-8
func (rt *Runtime) primSysExec(cmdName string, argList *ListVal, timeoutMs int64) (Value, error) {
	if cmdName == "" {
		return &ResVal{IsOk: false, Val: MakeCoreFail("SYS_EXEC", "命令名不能为空", nil)}, nil
	}
	if timeoutMs < 0 {
		return &ResVal{IsOk: false, Val: MakeCoreFail("SYS_EXEC", fmt.Sprintf("timeout_ms 不能为负数: %d", timeoutMs), nil)}, nil
	}

	goArgs := make([]string, len(argList.Elems))
	for i, el := range argList.Elems {
		goArgs[i] = el.(*StrVal).V
	}

	parentCtx := rt.Ctx
	if parentCtx == nil {
		parentCtx = context.Background()
	}
	ctx := parentCtx
	var cancel context.CancelFunc
	const maxTimeoutMs = math.MaxInt64 / int64(time.Millisecond)
	if timeoutMs > 0 {
		dMs := timeoutMs
		if dMs > maxTimeoutMs {
			dMs = maxTimeoutMs
		}
		ctx, cancel = context.WithTimeout(parentCtx, time.Duration(dMs)*time.Millisecond)
		defer cancel()
	}

	cmd := exec.CommandContext(ctx, cmdName, goArgs...)
	if rt.WorkDir != "" {
		cmd.Dir = rt.WorkDir
	}
	cmd.WaitDelay = 200 * time.Millisecond

	var outBuf, errBuf bytes.Buffer
	cmd.Stdout = &outBuf
	cmd.Stderr = &errBuf

	runErr := cmd.Run()
	if runErr != nil && ctx.Err() != nil {
		if errors.Is(ctx.Err(), context.DeadlineExceeded) {
			if timeoutMs > 0 && parentCtx.Err() == nil {
				return &ResVal{IsOk: false, Val: MakeCoreFail("SYS_EXEC_TIMEOUT", fmt.Sprintf("执行命令 %q 超时（超过 %dms）", cmdName, timeoutMs), nil)}, nil
			}
			return &ResVal{IsOk: false, Val: MakeCoreFail("SYS_EXEC_TIMEOUT", fmt.Sprintf("执行命令 %q 超时（上级任务组已到达截止时间）", cmdName), nil)}, nil
		}
		return &ResVal{IsOk: false, Val: MakeCoreFail("SYS_EXEC_CANCELLED", fmt.Sprintf("执行命令 %q 已取消", cmdName), nil)}, nil
	}

	exitCode := 0
	if runErr != nil {
		var exitErr *exec.ExitError
		if errors.As(runErr, &exitErr) {
			exitCode = exitErr.ExitCode()
		} else {
			return &ResVal{IsOk: false, Val: MakeCoreFail("SYS_EXEC", runErr.Error(), nil)}, nil
		}
	}

	stdoutStr := strings.ToValidUTF8(outBuf.String(), "\uFFFD")
	stderrStr := strings.ToValidUTF8(errBuf.String(), "\uFFFD")
	return &ResVal{
		IsOk: true,
		Val: &RecordVal{
			PackageID: loader.PkgStdlib,
			TypeName:  "sys.ExecResult",
			Order:     []string{"exit_code", "stdout", "stderr"},
			Fields: map[string]Value{
				"exit_code": &IntVal{V: int64(exitCode)},
				"stdout":    &StrVal{V: stdoutStr},
				"stderr":    &StrVal{V: stderrStr},
			},
		},
	}, nil
}
