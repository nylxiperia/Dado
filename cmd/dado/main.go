package main

import (
	"dado/internal/cli"
	"os"
)

func main() {
	code := cli.Run(os.Args[1:], cli.Options{
		Stdin:  os.Stdin,
		Stdout: os.Stdout,
		Stderr: os.Stderr,
	})
	os.Exit(code)
}
