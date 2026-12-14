//go:build windows

package cli

import (
	"os"
	"os/exec"
)

func configureNativeChildProc(_ *exec.Cmd) {}

// Windows 不支持向子进程原生投递 POSIX SIGTERM；控制台 Ctrl-C（CTRL_C_EVENT / os.Interrupt）
// 会由系统自动广播至同控制台进程组中的子进程。
func forwardNativeChildSignal(_ *os.Process, _ os.Signal) error {
	return nil
}
