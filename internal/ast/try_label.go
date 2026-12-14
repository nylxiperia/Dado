package ast

import (
	"path/filepath"
	"strings"
)

// TryCallLabel 为 ? 表达式的被测子表达式生成静态短标签（绝不含运行时变量值）。
// 由解释器与 irbuild 共享，保证解释器与原生二进制的 ErrFrame.Call 一字不差。
func TryCallLabel(expr Expr) string {
	if expr == nil {
		return "expr"
	}
	switch e := expr.(type) {
	case *CallExpr:
		return formatCalleeLabel(e.Callee) + "(...)"
	case *PipeExpr:
		if e.Right != nil {
			return "|> " + TryCallLabel(e.Right)
		}
		return "|>"
	case *FieldExpr:
		return formatCalleeLabel(e)
	case *IdentExpr:
		return e.Name
	case *GenericInstExpr:
		return formatCalleeLabel(e.X)
	case *TryExpr:
		return TryCallLabel(e.X) + "?"
	case *IfExpr:
		return "if ..."
	case *MatchExpr:
		return "match ..."
	case *BlockExpr:
		return "{ ... }"
	case *ErrExpr:
		return "err(...)"
	case *OkExpr:
		return "ok(...)"
	default:
		return "expr"
	}
}

func formatCalleeLabel(expr Expr) string {
	switch e := expr.(type) {
	case *IdentExpr:
		return e.Name
	case *FieldExpr:
		return formatCalleeLabel(e.X) + "." + e.Field
	case *GenericInstExpr:
		return formatCalleeLabel(e.X)
	case *CallExpr:
		return formatCalleeLabel(e.Callee) + "(...)"
	default:
		return "fn"
	}
}

// RelSourceFile 将源文件路径归一化为相对包根目录（或主项目根目录）的正斜杠短路径。
// 由解释器与 irbuild 共享，保证双端 ErrFrame.File 一字不差。
func RelSourceFile(progRootDir, pkgRootDir, file string) string {
	if file == "" {
		return ""
	}
	base := pkgRootDir
	if base == "" {
		base = progRootDir
	}
	if base != "" {
		if rel, err := filepath.Rel(base, file); err == nil && rel != "" && !strings.HasPrefix(rel, "..") {
			return filepath.ToSlash(rel)
		}
	}
	return filepath.ToSlash(file)
}
