package runtime

import (
	"context"
	"dado/internal/ast"
	"dado/internal/loader"
	"errors"
	"fmt"
	"sort"
	"strings"
	"time"
)

// LintIssueResult 表示第 2 层纯 Dado 质检包返回的一条结构化诊断（中层规范 5）
type LintIssueResult struct {
	Linter   string `json:"linter"`
	Severity string `json:"severity"` // "Warn" | "Error"
	Code     string `json:"code"`
	File     string `json:"file"`
	Line     int    `json:"line"`
	Msg      string `json:"msg"`
}

func (li LintIssueResult) String() string {
	loc := li.File
	if li.Line > 0 {
		loc = fmt.Sprintf("%s:%d", li.File, li.Line)
	}
	return fmt.Sprintf("%s: [%s/%s] %s", loc, li.Severity, li.Code, li.Msg)
}

func countSourceLines(src string) int64 {
	if src == "" {
		return 0
	}
	norm := strings.ReplaceAll(src, "\r\n", "\n")
	norm = strings.TrimSuffix(norm, "\n")
	if norm == "" {
		return 0
	}
	return int64(strings.Count(norm, "\n") + 1)
}

// RunLinter 在独立硬中止与超时隔离边界内执行单个纯 Dado 第 2 层质检包，崩溃/超时转为 [LINTER_CRASH]（中层规范 5）
func (rt *Runtime) RunLinter(linterUnit *ast.Unit, targetUnit *ast.Unit, relFile string, isPure bool, cfg map[string]string, timeout time.Duration) ([]LintIssueResult, error) {
	if timeout <= 0 {
		timeout = 2 * time.Second
	}

	paramVals := make([]Value, len(targetUnit.Params))
	for i, p := range targetUnit.Params {
		paramVals[i] = &StrVal{V: p.Name}
	}
	unitInfo := Freeze(&RecordVal{
		PackageID: loader.PkgStdlib,
		TypeName:  "dado.UnitInfo",
		Order:     []string{"name", "kind", "file", "doc", "lines", "params", "is_pure", "source"},
		Fields: map[string]Value{
			"name":    &StrVal{V: targetUnit.FullName()},
			"kind":    &StrVal{V: string(targetUnit.Kind)},
			"file":    &StrVal{V: relFile},
			"doc":     &StrVal{V: targetUnit.Doc},
			"lines":   &IntVal{V: countSourceLines(targetUnit.Source)},
			"params":  &ListVal{Elems: paramVals},
			"is_pure": &BoolVal{V: isPure},
			"source":  &StrVal{V: targetUnit.Source},
		},
	})

	cfgEntries := make([]MapEntryVal, 0, len(cfg))
	cfgKeys := make([]string, 0, len(cfg))
	for k := range cfg {
		cfgKeys = append(cfgKeys, k)
	}
	sort.Strings(cfgKeys)
	for _, k := range cfgKeys {
		cfgEntries = append(cfgEntries, MapEntryVal{
			Key: &StrVal{V: k},
			Val: &StrVal{V: cfg[k]},
		})
	}
	cfgVal := Freeze(NewMapVal(cfgEntries))

	ctx, cancel := context.WithTimeout(context.Background(), timeout)
	defer cancel()

	childRT := rt.withCtx(ctx)
	childRT.abortOnCancel = true

	type lintOutcome struct {
		val Value
		err error
	}
	done := make(chan lintOutcome, 1)
	go func() {
		var out Value
		var err error
		func() {
			defer func() {
				if r := recover(); r != nil {
					err = fmt.Errorf("质检包 panic: %v", r)
				}
			}()
			out, err = childRT.invokeUnit(linterUnit, map[string]Value{
				"unit": unitInfo,
				"cfg":  cfgVal,
			}, nil)
		}()
		done <- lintOutcome{val: out, err: err}
	}()

	var outcome lintOutcome
	select {
	case outcome = <-done:
	case <-ctx.Done():
		// 通知循环抢占退出并短暂等待 goroutine 回收，绝不阻塞主进程
		select {
		case outcome = <-done:
		case <-time.After(200 * time.Millisecond):
			return nil, fmt.Errorf("[LINTER_CRASH] 质检包 %s 扫描 %s 超时（超过 %s）", linterUnit.FullName(), targetUnit.FullName(), timeout)
		}
	}

	if outcome.err != nil {
		if errors.Is(outcome.err, errTaskCancelled) || errors.Is(ctx.Err(), context.DeadlineExceeded) {
			return nil, fmt.Errorf("[LINTER_CRASH] 质检包 %s 扫描 %s 超时（超过 %s）", linterUnit.FullName(), targetUnit.FullName(), timeout)
		}
		return nil, fmt.Errorf("[LINTER_CRASH] 质检包 %s 扫描 %s 触发硬中止: %v", linterUnit.FullName(), targetUnit.FullName(), outcome.err)
	}

	lv, ok := outcome.val.(*ListVal)
	if !ok {
		return nil, fmt.Errorf("[LINTER_CRASH] 质检包 %s 未返回 list[dado.LintIssue]", linterUnit.FullName())
	}

	issues := make([]LintIssueResult, 0, len(lv.Elems))
	for _, el := range lv.Elems {
		rec, ok := el.(*RecordVal)
		if !ok {
			return nil, fmt.Errorf("[LINTER_CRASH] 质检包 %s 返回了非法 dado.LintIssue 元素", linterUnit.FullName())
		}
		sev := "Warn"
		if ev, ok := rec.Fields["severity"].(*EnumVal); ok {
			sev = ev.Variant
		}
		code := ""
		if sv, ok := rec.Fields["code"].(*StrVal); ok {
			code = sv.V
		}
		file := relFile
		if sv, ok := rec.Fields["file"].(*StrVal); ok && sv.V != "" {
			file = sv.V
		}
		line := 1
		if iv, ok := rec.Fields["line"].(*IntVal); ok {
			line = int(iv.V)
		}
		msg := ""
		if sv, ok := rec.Fields["msg"].(*StrVal); ok {
			msg = sv.V
		}
		issues = append(issues, LintIssueResult{
			Linter:   linterUnit.FullName(),
			Severity: sev,
			Code:     code,
			File:     file,
			Line:     line,
			Msg:      msg,
		})
	}
	return issues, nil
}
