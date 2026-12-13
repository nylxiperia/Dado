package compiler_go

import (
	"dado/internal/checker"
	"dado/internal/loader"
	"dado/internal/runtime"
	"embed"
	"fmt"
	"sync"
)

//go:embed dado.dado src/*/*.dado
var FS embed.FS

var (
	initOnce sync.Once
	embProg  *loader.Program
	embRes   *checker.Result
	embErr   error
)

func loadEmbeddedTranspiler() (*loader.Program, *checker.Result, error) {
	initOnce.Do(func() {
		prog, errs := loader.LoadEmbeddedProject(FS)
		if len(errs) > 0 {
			embErr = fmt.Errorf("加载内嵌纯 Dado Go 转译器失败: %v", errs)
			return
		}
		res := checker.Check(prog)
		if len(res.Diagnostics) > 0 {
			embErr = fmt.Errorf("内嵌纯 Dado Go 转译器自检失败: %s", res.Diagnostics[0])
			return
		}
		embProg = prog
		embRes = res
	})
	return embProg, embRes, embErr
}

// EmitGoFiles 直接在内存中接收 ir.Program 的 runtime.Value，调用内嵌纯 Dado 转译器 goemit.emit_program 生成多文件 Go 源码。
func EmitGoFiles(irVal runtime.Value) (map[string]string, error) {
	prog, res, err := loadEmbeddedTranspiler()
	if err != nil {
		return nil, err
	}
	rt := runtime.New(prog, res)
	outVal, err := rt.InvokePack(loader.PkgMain, "goemit.emit_program", map[string]runtime.Value{
		"prog": irVal,
	})
	if err != nil {
		return nil, fmt.Errorf("纯 Dado Go 转译器执行失败: %w", err)
	}
	rec, ok := outVal.(*runtime.RecordVal)
	if !ok {
		return nil, fmt.Errorf("goemit.emit_program 未返回 ir.EmitResult")
	}
	mv, ok := rec.Fields["files"].(*runtime.MapVal)
	if !ok {
		return nil, fmt.Errorf("ir.EmitResult.files 不是 map[str, str]")
	}
	files := make(map[string]string, len(mv.Entries))
	for _, en := range mv.Entries {
		ks, ok1 := en.Key.(*runtime.StrVal)
		vs, ok2 := en.Val.(*runtime.StrVal)
		if ok1 && ok2 {
			files[ks.V] = vs.V
		}
	}
	return files, nil
}
