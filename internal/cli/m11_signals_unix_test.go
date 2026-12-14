//go:build !windows

package cli_test

import (
	"bufio"
	"bytes"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"syscall"
	"testing"
	"time"
)

func buildDadoCLIForSignalTest(t *testing.T) string {
	t.Helper()
	bin := filepath.Join(t.TempDir(), "dado_test_cli")
	cmd := exec.Command("go", "build", "-o", bin, "../../cmd/dado")
	if out, err := cmd.CombinedOutput(); err != nil {
		t.Fatalf("编译 dado CLI 失败: %v\n%s", err, string(out))
	}
	return bin
}

func waitLine(t *testing.T, ch <-chan string, wantSub string, timeout time.Duration) string {
	t.Helper()
	deadline := time.After(timeout)
	for {
		select {
		case line, ok := <-ch:
			if !ok {
				t.Fatalf("stdout 提前结束，未等到 %q", wantSub)
			}
			if strings.Contains(line, wantSub) {
				return line
			}
		case <-deadline:
			t.Fatalf("等待输出 %q 超时", wantSub)
		}
	}
}

func startLineReader(r *bufio.Scanner) <-chan string {
	ch := make(chan string, 32)
	go func() {
		defer close(ch)
		for r.Scan() {
			ch <- r.Text()
		}
	}()
	return ch
}

// TestM11_UnixSignals_NativeAndCLI_E2E 验证真实 OS SIGTERM 信号全链路（非 Windows 平台执行）：
// 1. 原生二进制路径 1（未订阅 stop_chan：1 次 SIGTERM 取消根 ctx 退出）与路径 2（订阅 stop_chan：1 次打烊、2 次取消根 ctx、3 次退 130）；
// 2. dado run 托管含 host/go/ 原生子进程（runNativeApp）收到 SIGTERM 不双次投递、优雅排空且无孤儿进程；
// 3. dado run 解释器模式（cmdRun）收到 SIGTERM 正常两级排空。
func TestM11_UnixSignals_NativeAndCLI_E2E(t *testing.T) {
	dadoBin := buildDadoCLIForSignalTest(t)

	// ---- 1a. 原生二进制路径 1：未订阅 sys.stop_chan()，1 次 SIGTERM 直接取消根 ctx 退出 ----
	t.Run("native_path1_direct_cancel", func(t *testing.T) {
		dir := t.TempDir()
		writeFilesAt(t, dir, map[string]string{
			"dado.dado": m11AuditManifest("sig-path1"),
			"src/svc/main.dado": `app svc.main "路径 1：未订阅 stop_chan，第 1 次 SIGTERM 取消根 ctx"
  in  ()
  out str!
{
  sys.print("READY_P1")
  let r = task.sleep_ms(30000)
  let code = match r {
    ok(_) => "OK",
    err(let e) => e.code,
  }
  sys.print(f"DONE_P1:{code}")
  ok("done")
}
`,
		})
		outBin := filepath.Join(dir, "app_p1")
		if code, out, errOut := runCLI("--dir", dir, "build", "svc.main", "-o", outBin); code != 0 {
			t.Fatalf("build 失败: out=%s err=%s", out, errOut)
		}
		cmd := exec.Command(outBin)
		stdout, err := cmd.StdoutPipe()
		if err != nil {
			t.Fatal(err)
		}
		if err := cmd.Start(); err != nil {
			t.Fatal(err)
		}
		lines := startLineReader(bufio.NewScanner(stdout))
		waitLine(t, lines, "READY_P1", 5*time.Second)

		if err := cmd.Process.Signal(syscall.SIGTERM); err != nil {
			t.Fatalf("发送 SIGTERM 失败: %v", err)
		}
		waitLine(t, lines, "DONE_P1:TASK_CANCELLED", 5*time.Second)
		if err := cmd.Wait(); err != nil {
			t.Fatalf("路径 1 应优雅退出 0，实际: %v", err)
		}
	})

	// ---- 1b. 原生二进制路径 2：1 次 SIGTERM 仅关 stop_chan（根 ctx 存活），2 次取消根 ctx，3 次强退 130 ----
	t.Run("native_path2_three_stage", func(t *testing.T) {
		dir := t.TempDir()
		writeFilesAt(t, dir, map[string]string{
			"dado.dado": m11AuditManifest("sig-path2"),
			"src/svc/main.dado": `app svc.main "路径 2：三阶段 SIGTERM（打烊 -> 取消根 ctx -> 强退 130）"
  in  ()
  out ()!
{
  let stop = sys.stop_chan()
  sys.print("READY_P2")
  let _ = sync.chan_recv(ch: stop, timeout_ms: some(15000))?
  sys.print(f"STAGE1:cancelled={task.is_cancelled()}")
  // 等待第 2 次 SIGTERM 取消根 ctx
  match task.sleep_ms(15000) {
    ok(_) => (),
    err(let e) => sys.print(f"STAGE2:{e.code}"),
  }
  // 模拟卡死不退，等待第 3 次 SIGTERM 强退 130
  let ch = sync.chan_new[int](0)
  while true {
    match sync.chan_try_recv(ch) {
      _ => (),
    }
  }
  ok(())
}
`,
		})
		outBin := filepath.Join(dir, "app_p2")
		if code, out, errOut := runCLI("--dir", dir, "build", "svc.main", "-o", outBin); code != 0 {
			t.Fatalf("build 失败: out=%s err=%s", out, errOut)
		}
		cmd := exec.Command(outBin)
		stdout, err := cmd.StdoutPipe()
		if err != nil {
			t.Fatal(err)
		}
		if err := cmd.Start(); err != nil {
			t.Fatal(err)
		}
		lines := startLineReader(bufio.NewScanner(stdout))
		waitLine(t, lines, "READY_P2", 5*time.Second)

		// 第 1 次 SIGTERM：礼貌打烊，根 ctx 必须保持存活
		_ = cmd.Process.Signal(syscall.SIGTERM)
		waitLine(t, lines, "STAGE1:cancelled=false", 5*time.Second)

		// 第 2 次 SIGTERM：取消根 ctx
		_ = cmd.Process.Signal(syscall.SIGTERM)
		waitLine(t, lines, "STAGE2:TASK_CANCELLED", 5*time.Second)

		// 第 3 次 SIGTERM：强制退出码 130
		time.Sleep(20 * time.Millisecond)
		_ = cmd.Process.Signal(syscall.SIGTERM)
		err = cmd.Wait()
		ee, ok := err.(*exec.ExitError)
		if !ok || ee.ExitCode() != 130 {
			t.Fatalf("第 3 次 SIGTERM 期望退出码 130，实际 err=%v", err)
		}
	})

	// ---- 2. dado run 托管含 host/go/ 原生子进程（runNativeApp）收到 SIGTERM 优雅排空无孤儿 ----
	t.Run("cli_run_native_host_go_sigterm", func(t *testing.T) {
		dir := t.TempDir()
		pidFile := filepath.Join(dir, "child.pid")
		writeFilesAt(t, dir, map[string]string{
			"dado.dado": `data dado.manifest "sig native host/go"
dado.Manifest {
  name: "sig-hostgo",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map[str, map[str, str]] {
    "ext.pid": map { "host": "go", "func": "GetPID" },
  },
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
			"host/go/ext.go": `package ext

import (
	"context"
	"os"
)

func GetPID(_ context.Context) int64 {
	return int64(os.Getpid())
}
`,
			"src/ext/pid.dado": `bridge ext.pid "返回子进程 PID"
  in  ()
  out int
`,
			"src/svc/main.dado": `app svc.main "托管原生子进程优雅排空"
  in  ()
  out ()!
{
  let stop = sys.stop_chan()
  fs.write_text(path: "child.pid", text: int.to_str(ext.pid()))?
  sys.print("READY_NATIVE_RUN")
  let _ = sync.chan_recv(ch: stop, timeout_ms: some(15000))?
  // 确认未因双次投递提前取消根 ctx
  let alive = !task.is_cancelled()
  task.sleep_ms(30)?
  sys.print(f"DRAINED_NATIVE:alive={alive}")
  ok(())
}
`,
		})

		cmd := exec.Command(dadoBin, "--dir", dir, "run", "svc.main")
		stdout, err := cmd.StdoutPipe()
		if err != nil {
			t.Fatal(err)
		}
		var stderrBuf bytes.Buffer
		cmd.Stderr = &stderrBuf
		if err := cmd.Start(); err != nil {
			t.Fatal(err)
		}
		lines := startLineReader(bufio.NewScanner(stdout))
		waitLine(t, lines, "READY_NATIVE_RUN", 30*time.Second)

		if err := cmd.Process.Signal(syscall.SIGTERM); err != nil {
			t.Fatalf("向 dado run 发送 SIGTERM 失败: %v", err)
		}
		waitLine(t, lines, "DRAINED_NATIVE:alive=true", 10*time.Second)
		if err := cmd.Wait(); err != nil {
			t.Fatalf("dado run 托管原生子进程应优雅退出 0，实际: %v\nstderr=%s", err, stderrBuf.String())
		}

		// 核验子进程已彻底退出无孤儿
		rawPID, err := os.ReadFile(pidFile)
		if err != nil {
			t.Fatalf("读取 child.pid 失败: %v", err)
		}
		childPID, err := strconv.Atoi(strings.TrimSpace(string(rawPID)))
		if err != nil || childPID <= 0 {
			t.Fatalf("非法 childPID: %q", string(rawPID))
		}
		if err := syscall.Kill(childPID, 0); err != syscall.ESRCH {
			t.Fatalf("子进程 %d 疑似残留为孤儿进程: kill(0) err=%v", childPID, err)
		}
	})

	// ---- 3. dado run 解释器模式（cmdRun）收到 SIGTERM 正常两级排空 ----
	t.Run("cli_run_interpreter_sigterm", func(t *testing.T) {
		dir := t.TempDir()
		writeFilesAt(t, dir, map[string]string{
			"dado.dado": m11AuditManifest("sig-interp"),
			"src/svc/main.dado": `app svc.main "解释器模式两级优雅排空"
  in  ()
  out ()!
{
  let stop = sys.stop_chan()
  sys.print("READY_INTERP")
  let _ = sync.chan_recv(ch: stop, timeout_ms: some(15000))?
  let alive = !task.is_cancelled()
  task.sleep_ms(20)?
  sys.print(f"DRAINED_INTERP:alive={alive}")
  ok(())
}
`,
		})

		cmd := exec.Command(dadoBin, "--dir", dir, "run", "svc.main")
		stdout, err := cmd.StdoutPipe()
		if err != nil {
			t.Fatal(err)
		}
		var stderrBuf bytes.Buffer
		cmd.Stderr = &stderrBuf
		if err := cmd.Start(); err != nil {
			t.Fatal(err)
		}
		lines := startLineReader(bufio.NewScanner(stdout))
		waitLine(t, lines, "READY_INTERP", 10*time.Second)

		if err := cmd.Process.Signal(syscall.SIGTERM); err != nil {
			t.Fatalf("向解释器 dado run 发送 SIGTERM 失败: %v", err)
		}
		waitLine(t, lines, "DRAINED_INTERP:alive=true", 10*time.Second)
		if err := cmd.Wait(); err != nil {
			t.Fatalf("解释器模式应优雅退出 0，实际: %v\nstderr=%s", err, stderrBuf.String())
		}
	})
}
