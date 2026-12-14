//go:build !windows

package cli

import (
	"errors"
	"os"
	"os/exec"
	"syscall"
)

// configureNativeChildProc 在 Unix 下将原生缓存子进程放入独立进程组，
// 防止父子同组收到群发 SIGTERM / SIGINT 时双次投递跳过第 1 级礼貌打烊。
func configureNativeChildProc(cmd *exec.Cmd) {
	cmd.SysProcAttr = &syscall.SysProcAttr{Setpgid: true}
}

func forwardNativeChildSignal(proc *os.Process, sig os.Signal) error {
	if proc == nil {
		return nil
	}
	if sig == os.Interrupt || sig == syscall.SIGTERM {
		err := proc.Signal(sig)
		if err != nil && (errors.Is(err, os.ErrProcessDone) || errors.Is(err, syscall.ESRCH)) {
			return nil
		}
		return err
	}
	return nil
}
