//go:build !windows

package cli_test

import (
	"bufio"
	"bytes"
	"encoding/json"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"syscall"
	"testing"
	"time"
)

func TestM14_Perf_LongRunningGracefulShutdownFlush(t *testing.T) {
	dadoBin := buildDadoCLIForSignalTest(t)
	dir := t.TempDir()
	writeFilesAt(t, dir, map[string]string{
		"dado.dado": m11AuditManifest("m14-perf-shutdown"),
		"src/svc/loop.dado": `pack svc.loop "长驻服务热点工作函数"
  in (stop: sync.Chan[()])
  out int!
{
  let base = list { 1, 2, 3 }
  let mut cp = base
  list.push(mut items: cp, val: 4)
  sys.print("SVC_READY")
  let _ = sync.chan_recv(ch: stop)?
  ok(list.len(cp))
}
`,
		"src/svc/main.dado": `app svc.main "订阅 stop_chan 的长驻服务"
  in ()
  out str!
{
  let stop = sys.stop_chan()
  let n = svc.loop(stop)?
  sys.print(f"SVC_DRAINED:{n}")
  ok("bye")
}
`,
	})

	// 1. dado --perf build 独立长驻服务收到 SIGTERM 优雅排空退出前吐出完整热力图至 stderr，且不污染 stdout
	binPath := filepath.Join(dir, "svc_perf_bin")
	if c, o, e := runCLI("--perf", "--dir", dir, "build", "svc.main", "-o", binPath); c != 0 {
		t.Fatalf("dado --perf build 失败: %s\n%s", o, e)
	}
	t.Run("native_graceful_shutdown_perf_flush", func(t *testing.T) {
		cmd := exec.Command(binPath)
		cmd.Dir = dir
		cmd.Env = append(os.Environ(), "DADO_PERF=json")
		stdoutPipe, err := cmd.StdoutPipe()
		if err != nil {
			t.Fatal(err)
		}
		var stderrBuf bytes.Buffer
		cmd.Stderr = &stderrBuf
		if err := cmd.Start(); err != nil {
			t.Fatal(err)
		}
		lines := startLineReader(bufio.NewScanner(stdoutPipe))
		waitLine(t, lines, "SVC_READY", 5*time.Second)
		if err := cmd.Process.Signal(syscall.SIGTERM); err != nil {
			t.Fatal(err)
		}
		waitLine(t, lines, "SVC_DRAINED:4", 5*time.Second)
		if err := cmd.Wait(); err != nil {
			t.Fatalf("长驻服务优雅停机退出异常: %v\nstderr=%s", err, stderrBuf.String())
		}
		var rep perfJSONReport
		if err := json.Unmarshal(stderrBuf.Bytes(), &rep); err != nil {
			t.Fatalf("长驻服务停机 stderr 热力图 JSON 解析失败: %v\nraw=%s", err, stderrBuf.String())
		}
		found := false
		for _, u := range rep.Units {
			if u.Unit == "svc.loop" && u.Calls == 1 && u.CowClones == 1 && u.CowElems == 3 {
				found = true
			}
		}
		if !found {
			t.Fatalf("长驻服务停机热力图缺少 svc.loop 累积统计: %+v", rep)
		}
	})

	// 2. dado --perf=json run 解释器长驻服务收到 SIGTERM 优雅排空退出前吐出完整热力图至 stderr
	t.Run("interp_graceful_shutdown_perf_flush", func(t *testing.T) {
		cmd := exec.Command(dadoBin, "--perf=json", "--dir", dir, "run", "svc.main")
		cmd.Dir = dir
		stdoutPipe, err := cmd.StdoutPipe()
		if err != nil {
			t.Fatal(err)
		}
		var stderrBuf bytes.Buffer
		cmd.Stderr = &stderrBuf
		if err := cmd.Start(); err != nil {
			t.Fatal(err)
		}
		lines := startLineReader(bufio.NewScanner(stdoutPipe))
		waitLine(t, lines, "SVC_READY", 5*time.Second)
		if err := cmd.Process.Signal(syscall.SIGTERM); err != nil {
			t.Fatal(err)
		}
		waitLine(t, lines, "SVC_DRAINED:4", 5*time.Second)
		if err := cmd.Wait(); err != nil {
			t.Fatalf("解释器长驻服务停机异常: %v\nstderr=%s", err, stderrBuf.String())
		}
		if strings.Contains(stderrBuf.String(), "SVC_READY") {
			t.Fatalf("stdout/stderr 串流")
		}
		var rep perfJSONReport
		if err := json.Unmarshal(stderrBuf.Bytes(), &rep); err != nil || len(rep.Units) == 0 {
			t.Fatalf("解释器长驻服务停机未吐出热力图: err=%v raw=%s", err, stderrBuf.String())
		}
	})
}
