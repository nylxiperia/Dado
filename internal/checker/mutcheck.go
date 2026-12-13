package checker

import (
	"dado/internal/ast"
	"dado/internal/token"
	"strings"
)

// mutPath 表示一个局部变量的静态路径，例如 a 或 a.b.c
type mutPath struct {
	Root     string
	Segments []string
	Span     token.Span
}

func (p mutPath) String() string {
	return strings.Join(p.Segments, ".")
}

// pathsOverlap 判断两个路径是否重叠（相同、或一方是另一方的前缀）
func pathsOverlap(a, b mutPath) bool {
	n := len(a.Segments)
	if len(b.Segments) < n {
		n = len(b.Segments)
	}
	for i := 0; i < n; i++ {
		if a.Segments[i] != b.Segments[i] {
			return false
		}
	}
	return true
}

// extractMutPath 提取合法的可借改静态路径 ident(.field)*
func (c *Checker) extractMutPath(expr ast.Expr) (mutPath, bool) {
	if p, ok := tryExtractPath(expr); ok {
		return p, true
	}
	c.errorf(exprSpan(expr, token.Span{}), "MUT_INVALID_TARGET", "mut 借改目标必须是局部可变变量或其静态字段路径")
	return mutPath{}, false
}

func tryExtractPath(expr ast.Expr) (mutPath, bool) {
	var segs []string
	cur := expr
	for {
		switch e := cur.(type) {
		case *ast.IdentExpr:
			segs = append(segs, e.Name)
			for i, j := 0, len(segs)-1; i < j; i, j = i+1, j-1 {
				segs[i], segs[j] = segs[j], segs[i]
			}
			return mutPath{Root: segs[0], Segments: segs, Span: expr.GetSpan()}, true
		case *ast.FieldExpr:
			segs = append(segs, e.Field)
			cur = e.X
		default:
			return mutPath{}, false
		}
	}
}

// argAccess 记录单个实参（含其嵌套子表达式）对局部变量的读路径和 mut 借改写路径
type argAccess struct {
	writes []mutPath
	reads  []mutPath
}

// collectExprAccess 递归收集表达式中对当前 scope 内局部变量的读路径和嵌套 mut 写路径
func collectExprAccess(scope *Scope, expr ast.Expr, out *argAccess) {
	if expr == nil {
		return
	}
	// 先尝试作为完整静态局部路径 ident(.field)* 处理，避免把 a.b 拆重成 a 和 a.b
	if p, ok := tryExtractPath(expr); ok {
		if _, isLocal := scope.Lookup(p.Root); isLocal {
			out.reads = append(out.reads, p)
		}
		return
	}
	switch e := expr.(type) {
	case *ast.FieldExpr:
		collectExprAccess(scope, e.X, out)
	case *ast.GenericInstExpr:
		collectExprAccess(scope, e.X, out)
	case *ast.RecordLit:
		for _, f := range e.Fields {
			collectExprAccess(scope, f.Value, out)
		}
	case *ast.ListLit:
		for _, el := range e.Elems {
			collectExprAccess(scope, el, out)
		}
	case *ast.MapLit:
		for _, en := range e.Entries {
			collectExprAccess(scope, en.Key, out)
			collectExprAccess(scope, en.Value, out)
		}
	case *ast.FStringExpr:
		for _, part := range e.Parts {
			if part.IsExpr {
				collectExprAccess(scope, part.Expr, out)
			}
		}
	case *ast.FnLit:
		// 闭包禁止捕获 mut 变量（已在 checkExpr 检查），不跨越闭包边界计入调用别名
		return
	case *ast.CallExpr:
		collectExprAccess(scope, e.Callee, out)
		for _, a := range e.Args {
			if a.Mut {
				if p, ok := tryExtractPath(a.Value); ok {
					if _, isLocal := scope.Lookup(p.Root); isLocal {
						out.writes = append(out.writes, p)
					}
				}
			} else {
				collectExprAccess(scope, a.Value, out)
			}
		}
	case *ast.PipeExpr:
		collectExprAccess(scope, e.Left, out)
		collectExprAccess(scope, e.Right, out)
	case *ast.UnaryExpr:
		collectExprAccess(scope, e.X, out)
	case *ast.BinaryExpr:
		collectExprAccess(scope, e.Left, out)
		collectExprAccess(scope, e.Right, out)
	case *ast.TryExpr:
		collectExprAccess(scope, e.X, out)
	case *ast.OkExpr:
		collectExprAccess(scope, e.X, out)
	case *ast.ErrExpr:
		collectExprAccess(scope, e.X, out)
	case *ast.SomeExpr:
		collectExprAccess(scope, e.X, out)
	case *ast.BlockExpr:
		for _, s := range e.Stmts {
			switch st := s.(type) {
			case *ast.LetStmt:
				collectExprAccess(scope, st.Value, out)
			case *ast.AssignStmt:
				if p, ok := tryExtractPath(st.Target); ok {
					if _, isLocal := scope.Lookup(p.Root); isLocal {
						out.writes = append(out.writes, p)
					}
				}
				collectExprAccess(scope, st.Value, out)
			case *ast.ExprStmt:
				collectExprAccess(scope, st.Expr, out)
			}
		}
		collectExprAccess(scope, e.Tail, out)
	case *ast.IfExpr:
		collectExprAccess(scope, e.Cond, out)
		collectExprAccess(scope, e.Then, out)
		collectExprAccess(scope, e.Else, out)
	case *ast.MatchExpr:
		collectExprAccess(scope, e.Target, out)
		for _, arm := range e.Arms {
			collectExprAccess(scope, arm.Guard, out)
			collectExprAccess(scope, arm.Body, out)
		}
	case *ast.ForExpr:
		collectExprAccess(scope, e.Iter, out)
		collectExprAccess(scope, e.Body, out)
	case *ast.WhileExpr:
		collectExprAccess(scope, e.Cond, out)
		collectExprAccess(scope, e.Body, out)
	case *ast.RetExpr:
		collectExprAccess(scope, e.Value, out)
	}
}

// checkMutAccessGroups 校验一组兄弟求值单元之间的 mut 写-写与写-读路径互斥
func (c *Checker) checkMutAccessGroups(accesses []argAccess) {
	for i := 0; i < len(accesses); i++ {
		for j := i + 1; j < len(accesses); j++ {
			for _, wi := range accesses[i].writes {
				for _, wj := range accesses[j].writes {
					if pathsOverlap(wi, wj) {
						c.errorf(wj.Span, "MUT_ALIAS_CONFLICT", "同一求值表达式中路径 %q 与 %q 同时被 mut 借改，违反路径互斥规则", wi.String(), wj.String())
					}
				}
				for _, rj := range accesses[j].reads {
					if pathsOverlap(wi, rj) {
						c.errorf(rj.Span, "MUT_ALIAS_CONFLICT", "同一求值表达式中路径 %q 被 mut 借改，另一子表达式同时读取重叠路径 %q，违反路径互斥规则", wi.String(), rj.String())
					}
				}
			}
			for _, wj := range accesses[j].writes {
				for _, ri := range accesses[i].reads {
					if pathsOverlap(wj, ri) {
						c.errorf(wj.Span, "MUT_ALIAS_CONFLICT", "同一求值表达式中路径 %q 被 mut 借改，另一子表达式同时读取重叠路径 %q，违反路径互斥规则", wj.String(), ri.String())
					}
				}
			}
		}
	}
}

// checkMutExprSiblings 校验二元运算或容器/记录字面量中兄弟子表达式间的读写互斥
func (c *Checker) checkMutExprSiblings(scope *Scope, exprs ...ast.Expr) {
	if len(exprs) < 2 {
		return
	}
	accesses := make([]argAccess, 0, len(exprs))
	hasWrite := false
	for _, ex := range exprs {
		var acc argAccess
		collectExprAccess(scope, ex, &acc)
		if len(acc.writes) > 0 {
			hasWrite = true
		}
		accesses = append(accesses, acc)
	}
	if hasWrite {
		c.checkMutAccessGroups(accesses)
	}
}

// checkMutCallArgs 规范 4.4：校验单次调用内 callee 与所有参数（含管道实参与嵌套子表达式）的 mut 写-写与写-读路径互斥
func (c *Checker) checkMutCallArgs(scope *Scope, callee ast.Expr, args []ast.CallArg, piped *pipedArg) {
	accesses := make([]argAccess, 0, len(args)+2)

	// 将 callee 本身纳入冲突检测（拦截 obj.cb(mut o: obj) 与 pick(mut n: x)(mut a: x)）
	if callee != nil {
		var calleeAcc argAccess
		collectExprAccess(scope, callee, &calleeAcc)
		accesses = append(accesses, calleeAcc)
	}

	if piped != nil {
		var acc argAccess
		collectExprAccess(scope, piped.expr, &acc)
		accesses = append(accesses, acc)
	}

	for _, arg := range args {
		var acc argAccess
		if arg.Mut {
			path, ok := c.extractMutPath(arg.Value)
			if ok {
				binding, found := scope.Lookup(path.Root)
				if !found {
					c.errorf(path.Span, "MUT_IMMUTABLE", "无法借改未声明或非局部目标 %q", path.Root)
				} else if !binding.Mut {
					c.errorf(path.Span, "MUT_IMMUTABLE", "变量 %q 不可变，不能以 mut 方式借改（需使用 let mut 或 mut 形参）", path.Root)
				} else if binding.CapturedOutsideFn {
					c.errorf(path.Span, "MUT_CLOSURE_CAPTURE", "匿名动作禁止捕获外层 mut 变量 %q", path.Root)
				} else {
					acc.writes = append(acc.writes, path)
				}
			}
		} else {
			collectExprAccess(scope, arg.Value, &acc)
		}
		accesses = append(accesses, acc)
	}

	c.checkMutAccessGroups(accesses)
}
