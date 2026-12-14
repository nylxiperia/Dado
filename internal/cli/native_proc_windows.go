//go:build windows

package cli

import (
	"errors"
	"os"
	"os/exec"
	"syscall"
)

func configureNativeChildProc(_ *exec.Cmd) {}

func forwardNativeChildSignal(proc *os.Process, sig os.Signal) error {
	if proc == nil {
		return nil
	}
	if sig == syscall.SIGTERM {
		err := proc.Signal(syscall.SIGTERM)
		if err != nil && errors.Is(err, os.ErrProcessDone) {
			return nil
		}
		return err
	}
	return nil
}
