package format

import (
	"dado/internal/ast"
	"dado/internal/parser"
	"dado/internal/token"
	"math"
	"strconv"
	"strings"
)

const maxLineWidth = 80

// Source 格式化单个 Dado 源码文件（零配置唯一风格），保留全部注释与字面量保真（次中层规范 4.1）。
func Source(file, src string) (string, []string) {
	unit, comments, errs := parser.ParseFileWithComments(file, src)
	if len(errs) > 0 || unit == nil {
		return "", errs
	}
	return Unit(unit, comments), nil
}

// Unit 将已解析（或经安全 AST 改写）的单元连同原始注释格式化为唯一规范源码。
func Unit(unit *ast.Unit, comments []token.Comment) string {
	if unit == nil {
		return ""
	}
	f := &formatter{
		comments: comments,
	}
	f.formatUnit(unit)
	f.flushTrailingEOFComments(unit.EndSpan.Line)
	out := f.buf.String()
	if out != "" && !strings.HasSuffix(out, "\n") {
		out += "\n"
	}
	return out
}

type formatter struct {
	buf         strings.Builder
	comments    []token.Comment
	cIdx        int
	inFStr      bool // 在 f"..." 插值表达式内强制单行
	noBraceCtor bool // 在控制流头部禁止裸花括号构造（必要时自动补圆括号）
	probe       bool // 仅用于探测单行宽度的只读模式（不消耗注释）
}

func (f *formatter) makeProbe(noBraceCtor bool) *formatter {
	return &formatter{
		inFStr:      f.inFStr,
		noBraceCtor: noBraceCtor,
		probe:       true,
	}
}

func (f *formatter) writeIndent(level int) {
	for i := 0; i < level; i++ {
		f.buf.WriteString("  ")
	}
}

// hasCommentInside 检查 [startLine, endLine) 区间内是否存在未消费的 // 注释。
// 因 Dado 仅支持 // 行注释，位于关闭符 endLine 同行的注释必在关闭符之后，绝不处于容器内部。
func (f *formatter) hasCommentInside(startLine, endLine int) bool {
	if f.probe || startLine <= 0 || endLine <= startLine {
		return false
	}
	for i := f.cIdx; i < len(f.comments); i++ {
		ln := f.comments[i].Span.Line
		if ln >= endLine {
			break
		}
		if ln >= startLine {
			return true
		}
	}
	return false
}

func (f *formatter) hasAnyCommentBefore(line int) bool {
	if f.probe || line <= 0 || f.cIdx >= len(f.comments) {
		return false
	}
	return f.comments[f.cIdx].Span.Line < line
}

// emitInlineComment 输出位于 line 同行的行尾注释（若有）；若游标落后存在更早的未消费注释则独立成行输出，绝不拼接为 code // c1 // c2。
func (f *formatter) emitInlineComment(line int) {
	if f.probe || line <= 0 {
		return
	}
	onCodeLine := true
	for f.cIdx < len(f.comments) {
		c := f.comments[f.cIdx]
		if c.Span.Line > line {
			break
		}
		if c.Span.Line == line && c.Inline && onCodeLine {
			f.buf.WriteByte(' ')
			f.buf.WriteString(c.Text)
			f.cIdx++
			onCodeLine = false
			break
		}
		f.buf.WriteByte('\n')
		f.buf.WriteString(c.Text)
		f.cIdx++
		onCodeLine = false
	}
}

// emitLeadingComments 输出位于 nextStartLine 之前的所有独立行注释，并按最多 1 个空行规则保留原空行。
func (f *formatter) emitLeadingComments(nextStartLine, prevEndLine, indent int, allowBlank bool) {
	if f.probe || nextStartLine <= 0 {
		return
	}
	for f.cIdx < len(f.comments) && f.comments[f.cIdx].Span.Line < nextStartLine {
		c := f.comments[f.cIdx]
		if allowBlank && prevEndLine > 0 && c.Span.Line > prevEndLine+1 {
			f.buf.WriteByte('\n')
		}
		f.writeIndent(indent)
		f.buf.WriteString(c.Text)
		f.buf.WriteByte('\n')
		prevEndLine = c.Span.Line
		allowBlank = true
		f.cIdx++
	}
	if allowBlank && prevEndLine > 0 && nextStartLine > prevEndLine+1 {
		f.buf.WriteByte('\n')
	}
}

// emitDanglingComments 输出位于容器关闭符 endLine 之前的块尾悬挂注释。
func (f *formatter) emitDanglingComments(endLine, prevEndLine, innerIndent int, hasPrev bool) {
	if f.probe || endLine <= 0 {
		return
	}
	for f.cIdx < len(f.comments) && f.comments[f.cIdx].Span.Line < endLine {
		c := f.comments[f.cIdx]
		if hasPrev && prevEndLine > 0 && c.Span.Line > prevEndLine+1 {
			f.buf.WriteByte('\n')
		}
		f.writeIndent(innerIndent)
		f.buf.WriteString(c.Text)
		f.buf.WriteByte('\n')
		prevEndLine = c.Span.Line
		hasPrev = true
		f.cIdx++
	}
}

func (f *formatter) flushTrailingEOFComments(unitEndLine int) {
	if f.probe {
		return
	}
	prevEnd := unitEndLine
	for f.cIdx < len(f.comments) {
		c := f.comments[f.cIdx]
		if prevEnd > 0 && c.Span.Line > prevEnd+1 {
			f.buf.WriteByte('\n')
		}
		f.buf.WriteString(c.Text)
		f.buf.WriteByte('\n')
		prevEnd = c.Span.Line
		f.cIdx++
	}
}

// ---------- 顶层单元排版 ----------

func (f *formatter) formatUnit(u *ast.Unit) {
	// 文件顶部前导注释
	f.emitLeadingComments(u.Span.Line, 0, 0, false)

	// 单元头行
	if u.Sealed {
		f.buf.WriteString("sealed ")
	}
	f.buf.WriteString(string(u.Kind))
	f.buf.WriteByte(' ')
	f.buf.WriteString(u.Area)
	f.buf.WriteByte('.')
	f.buf.WriteString(u.Name)
	if len(u.TypeParams) > 0 {
		f.buf.WriteByte('[')
		f.buf.WriteString(strings.Join(u.TypeParams, ", "))
		f.buf.WriteByte(']')
	}
	f.buf.WriteByte(' ')
	f.writeQuotedStr(u.Doc)

	switch u.Kind {
	case ast.UnitType:
		tdSpan := u.TypeDef.GetSpan()
		if tdSpan.Line > u.Span.Line {
			f.emitInlineComment(u.Span.Line)
		}
		f.buf.WriteByte('\n')
		f.emitLeadingComments(tdSpan.Line, u.Span.Line, 0, false)
		tdEnd := f.formatTypeDef(u.TypeDef)
		if len(u.Defaults) == 0 || u.DefaultsSpan.Line > tdEnd {
			f.emitInlineComment(tdEnd)
		}
		f.buf.WriteByte('\n')
		if len(u.Defaults) > 0 {
			f.emitLeadingComments(u.DefaultsSpan.Line, tdEnd, 0, true)
			f.formatDefaults(u.Defaults, u.DefaultsSpan, u.DefaultsEndSpan)
			f.emitInlineComment(u.DefaultsEndSpan.Line)
			f.buf.WriteByte('\n')
		}

	case ast.UnitData:
		eSpan := u.DataExpr.GetSpan()
		if eSpan.Line > u.Span.Line {
			f.emitInlineComment(u.Span.Line)
		}
		f.buf.WriteByte('\n')
		f.emitLeadingComments(eSpan.Line, u.Span.Line, 0, false)
		f.formatExpr(u.DataExpr, 0)
		f.emitInlineComment(exprEndLine(u.DataExpr))
		f.buf.WriteByte('\n')

	case ast.UnitPack, ast.UnitBridge, ast.UnitApp:
		if u.InSpan.Line > u.Span.Line {
			f.emitInlineComment(u.Span.Line)
		}
		f.buf.WriteByte('\n')
		f.emitLeadingComments(u.InSpan.Line, u.Span.Line, 1, false)
		f.writeIndent(1)
		f.buf.WriteString("in ")
		f.formatParams(u.Params, u.InSpan.Line, u.InEndSpan.Line, 1)
		if u.OutSpan.Line > u.InEndSpan.Line {
			f.emitInlineComment(u.InEndSpan.Line)
		}
		f.buf.WriteByte('\n')

		f.emitLeadingComments(u.OutSpan.Line, u.InEndSpan.Line, 1, false)
		f.writeIndent(1)
		f.buf.WriteString("out ")
		f.formatTypeExpr(u.ReturnType, 1)
		outEnd := maxInt(u.OutSpan.Line, typeEndLine(u.ReturnType))
		if u.Body == nil || u.Body.Span.Line > outEnd {
			f.emitInlineComment(outEnd)
		}
		f.buf.WriteByte('\n')

		if u.Body != nil {
			f.emitLeadingComments(u.Body.Span.Line, outEnd, 0, false)
			f.formatBlock(u.Body, 0, false)
			f.emitInlineComment(u.Body.EndSpan.Line)
			f.buf.WriteByte('\n')
		}

	case ast.UnitTest:
		if u.Body.Span.Line > u.Span.Line && f.hasAnyCommentBefore(u.Body.Span.Line) {
			f.emitInlineComment(u.Span.Line)
			f.buf.WriteByte('\n')
			f.emitLeadingComments(u.Body.Span.Line, u.Span.Line, 0, false)
		} else {
			f.buf.WriteByte(' ')
		}
		f.formatBlock(u.Body, 0, false)
		f.emitInlineComment(u.Body.EndSpan.Line)
		f.buf.WriteByte('\n')
	}
}

func (f *formatter) emitInlineCommentIfBefore(line, endLine int) {
	if line < endLine {
		f.emitInlineComment(line)
	}
}

func (f *formatter) formatTypeDef(td ast.TypeDef) int {
	switch d := td.(type) {
	case *ast.RecordTypeDef:
		if len(d.Fields) == 0 && !f.hasCommentInside(d.Span.Line, d.EndSpan.Line) {
			f.buf.WriteString("{}")
			return d.EndSpan.Line
		}
		f.buf.WriteByte('{')
		f.emitInlineCommentIfBefore(d.Span.Line, d.EndSpan.Line)
		f.buf.WriteByte('\n')
		prevEnd := d.Span.Line
		for i, field := range d.Fields {
			f.emitLeadingComments(field.Span.Line, prevEnd, 1, i > 0)
			f.writeIndent(1)
			f.buf.WriteString(field.Name)
			f.buf.WriteString(": ")
			f.formatTypeExpr(field.Type, 1)
			f.buf.WriteByte(',')
			fEnd := maxInt(field.Span.Line, typeEndLine(field.Type))
			nextLine := d.EndSpan.Line
			if i+1 < len(d.Fields) {
				nextLine = d.Fields[i+1].Span.Line
			}
			f.emitInlineCommentIfBefore(fEnd, nextLine)
			f.buf.WriteByte('\n')
			prevEnd = fEnd
		}
		f.emitDanglingComments(d.EndSpan.Line, prevEnd, 1, len(d.Fields) > 0)
		f.buf.WriteByte('}')
		return d.EndSpan.Line

	case *ast.EnumTypeDef:
		f.buf.WriteString("enum {")
		f.emitInlineCommentIfBefore(d.Span.Line, d.EndSpan.Line)
		f.buf.WriteByte('\n')
		prevEnd := d.Span.Line
		for i, v := range d.Variants {
			f.emitLeadingComments(v.Span.Line, prevEnd, 1, i > 0)
			f.writeIndent(1)
			f.buf.WriteString(v.Name)
			switch v.Kind {
			case ast.VariantTuple:
				f.buf.WriteByte('(')
				f.formatTypeExpr(v.TupleType, 1)
				f.buf.WriteByte(')')
			case ast.VariantRecord:
				if len(v.Fields) == 0 && !f.hasCommentInside(v.Span.Line, v.EndSpan.Line) {
					f.buf.WriteString(" {}")
				} else {
					inline := f.tryFormatRecordFieldsInline(v.Fields)
					if !f.hasCommentInside(v.Span.Line, v.EndSpan.Line) && inline != "" && len(v.Fields) <= 3 && len(v.Name)+len(inline) <= 64 {
						f.buf.WriteString(" { ")
						f.buf.WriteString(inline)
						f.buf.WriteString(" }")
					} else {
						f.buf.WriteString(" {")
						f.emitInlineCommentIfBefore(v.Span.Line, v.EndSpan.Line)
						f.buf.WriteByte('\n')
						fpPrev := v.Span.Line
						for j, fld := range v.Fields {
							f.emitLeadingComments(fld.Span.Line, fpPrev, 2, j > 0)
							f.writeIndent(2)
							f.buf.WriteString(fld.Name)
							f.buf.WriteString(": ")
							f.formatTypeExpr(fld.Type, 2)
							f.buf.WriteByte(',')
							fldEnd := maxInt(fld.Span.Line, typeEndLine(fld.Type))
							nextFLine := v.EndSpan.Line
							if j+1 < len(v.Fields) {
								nextFLine = v.Fields[j+1].Span.Line
							}
							f.emitInlineCommentIfBefore(fldEnd, nextFLine)
							f.buf.WriteByte('\n')
							fpPrev = fldEnd
						}
						f.emitDanglingComments(v.EndSpan.Line, fpPrev, 2, len(v.Fields) > 0)
						f.writeIndent(1)
						f.buf.WriteByte('}')
					}
				}
			}
			f.buf.WriteByte(',')
			nextVLine := d.EndSpan.Line
			if i+1 < len(d.Variants) {
				nextVLine = d.Variants[i+1].Span.Line
			}
			f.emitInlineCommentIfBefore(v.EndSpan.Line, nextVLine)
			f.buf.WriteByte('\n')
			prevEnd = v.EndSpan.Line
		}
		f.emitDanglingComments(d.EndSpan.Line, prevEnd, 1, len(d.Variants) > 0)
		f.buf.WriteByte('}')
		return d.EndSpan.Line

	case *ast.AliasTypeDef:
		f.formatTypeExpr(d.Target, 0)
		return maxInt(d.Span.Line, typeEndLine(d.Target))
	}
	return td.GetSpan().Line
}

func (f *formatter) formatDefaults(entries []ast.DefaultEntry, startSp, endSp token.Span) {
	f.buf.WriteString("defaults {")
	f.emitInlineCommentIfBefore(startSp.Line, endSp.Line)
	f.buf.WriteByte('\n')
	prevEnd := startSp.Line
	for i, e := range entries {
		f.emitLeadingComments(e.Span.Line, prevEnd, 1, i > 0)
		f.writeIndent(1)
		f.buf.WriteString(e.ContractArea)
		f.buf.WriteByte('.')
		f.buf.WriteString(e.ContractName)
		f.buf.WriteString(": ")
		f.buf.WriteString(e.ImplArea)
		f.buf.WriteByte('.')
		f.buf.WriteString(e.ImplName)
		f.buf.WriteByte(',')
		nextLine := endSp.Line
		if i+1 < len(entries) {
			nextLine = entries[i+1].Span.Line
		}
		f.emitInlineCommentIfBefore(e.Span.Line, nextLine)
		f.buf.WriteByte('\n')
		prevEnd = e.Span.Line
	}
	f.emitDanglingComments(endSp.Line, prevEnd, 1, len(entries) > 0)
	f.buf.WriteByte('}')
}

func (f *formatter) formatParams(params []ast.Param, startLine, endLine, indent int) {
	if len(params) == 0 && !f.hasCommentInside(startLine, endLine) {
		f.buf.WriteString("()")
		return
	}
	if !f.hasCommentInside(startLine, endLine) {
		inline := f.tryFormatParamsInline(params)
		if inline != "" && (f.inFStr || len(inline)+indent*2+5 <= maxLineWidth) {
			f.buf.WriteByte('(')
			f.buf.WriteString(inline)
			f.buf.WriteByte(')')
			return
		}
	}
	f.buf.WriteByte('(')
	f.emitInlineCommentIfBefore(startLine, endLine)
	f.buf.WriteByte('\n')
	prevEnd := startLine
	for i, p := range params {
		f.emitLeadingComments(p.Span.Line, prevEnd, indent+1, i > 0)
		f.writeIndent(indent + 1)
		f.formatSingleParam(p, indent+1)
		f.buf.WriteByte(',')
		pEnd := paramEndLine(p)
		nextLine := endLine
		if i+1 < len(params) {
			nextLine = params[i+1].Span.Line
		}
		f.emitInlineCommentIfBefore(pEnd, nextLine)
		f.buf.WriteByte('\n')
		prevEnd = pEnd
	}
	f.emitDanglingComments(endLine, prevEnd, indent+1, len(params) > 0)
	f.writeIndent(indent)
	f.buf.WriteByte(')')
}

func (f *formatter) tryFormatParamsInline(params []ast.Param) string {
	p := f.makeProbe(false)
	for i, pm := range params {
		if i > 0 {
			p.buf.WriteString(", ")
		}
		p.formatSingleParam(pm, 0)
	}
	s := p.buf.String()
	if strings.Contains(s, "\n") {
		return ""
	}
	return s
}

func (f *formatter) formatSingleParam(p ast.Param, indent int) {
	if p.Mut {
		f.buf.WriteString("mut ")
	}
	f.buf.WriteString(p.Name)
	f.buf.WriteString(": ")
	f.formatTypeExpr(p.Type, indent)
	if p.IsAuto {
		f.buf.WriteString(" = auto")
	} else if p.Default != nil {
		f.buf.WriteString(" = ")
		f.formatExpr(p.Default, indent)
	}
}

// ---------- TypeExpr 排版 ----------

func (f *formatter) tryFormatRecordFieldsInline(fields []ast.RecordField) string {
	p := f.makeProbe(false)
	for i, fld := range fields {
		if i > 0 {
			p.buf.WriteString(", ")
		}
		p.buf.WriteString(fld.Name)
		p.buf.WriteString(": ")
		p.formatTypeExpr(fld.Type, 0)
	}
	s := p.buf.String()
	if strings.Contains(s, "\n") {
		return ""
	}
	return s
}

func (f *formatter) formatTypeExpr(te ast.TypeExpr, indent int) {
	switch t := te.(type) {
	case *ast.NamedTypeExpr:
		if t.Area != "" {
			f.buf.WriteString(t.Area)
			f.buf.WriteByte('.')
		}
		f.buf.WriteString(t.Name)
		if len(t.TypeArgs) > 0 {
			f.buf.WriteByte('[')
			for i, a := range t.TypeArgs {
				if i > 0 {
					f.buf.WriteString(", ")
				}
				f.formatTypeExpr(a, indent)
			}
			f.buf.WriteByte(']')
		}
	case *ast.UnitTypeExpr:
		f.buf.WriteString("()")
	case *ast.ListTypeExpr:
		f.buf.WriteString("list[")
		f.formatTypeExpr(t.Elem, indent)
		f.buf.WriteByte(']')
	case *ast.MapTypeExpr:
		f.buf.WriteString("map[")
		f.formatTypeExpr(t.Key, indent)
		f.buf.WriteString(", ")
		f.formatTypeExpr(t.Val, indent)
		f.buf.WriteByte(']')
	case *ast.RecordTypeExpr:
		if len(t.Fields) == 0 && !f.hasCommentInside(t.Span.Line, t.EndSpan.Line) {
			f.buf.WriteString("rec {}")
			return
		}
		inline := f.tryFormatRecordFieldsInline(t.Fields)
		if !f.hasCommentInside(t.Span.Line, t.EndSpan.Line) && inline != "" && (f.inFStr || len(inline)+indent*2+8 <= maxLineWidth) {
			f.buf.WriteString("rec { ")
			f.buf.WriteString(inline)
			f.buf.WriteString(" }")
			return
		}
		f.buf.WriteString("rec {")
		f.emitInlineCommentIfBefore(t.Span.Line, t.EndSpan.Line)
		f.buf.WriteByte('\n')
		prevEnd := t.Span.Line
		for i, fld := range t.Fields {
			f.emitLeadingComments(fld.Span.Line, prevEnd, indent+1, i > 0)
			f.writeIndent(indent + 1)
			f.buf.WriteString(fld.Name)
			f.buf.WriteString(": ")
			f.formatTypeExpr(fld.Type, indent+1)
			f.buf.WriteByte(',')
			fEnd := maxInt(fld.Span.Line, typeEndLine(fld.Type))
			nextLine := t.EndSpan.Line
			if i+1 < len(t.Fields) {
				nextLine = t.Fields[i+1].Span.Line
			}
			f.emitInlineCommentIfBefore(fEnd, nextLine)
			f.buf.WriteByte('\n')
			prevEnd = fEnd
		}
		f.emitDanglingComments(t.EndSpan.Line, prevEnd, indent+1, len(t.Fields) > 0)
		f.writeIndent(indent)
		f.buf.WriteByte('}')
	case *ast.FnTypeExpr:
		f.buf.WriteString("fn")
		if len(t.TypeParams) > 0 {
			f.buf.WriteByte('[')
			f.buf.WriteString(strings.Join(t.TypeParams, ", "))
			f.buf.WriteByte(']')
		}
		f.buf.WriteByte('(')
		for i, p := range t.Params {
			if i > 0 {
				f.buf.WriteString(", ")
			}
			if p.Mut {
				f.buf.WriteString("mut ")
			}
			if p.Name != "" {
				f.buf.WriteString(p.Name)
				f.buf.WriteString(": ")
			}
			f.formatTypeExpr(p.Type, indent)
		}
		f.buf.WriteString(") -> ")
		f.formatTypeExpr(t.Return, indent)
	case *ast.OptTypeExpr:
		f.formatTypeExpr(t.Inner, indent)
		f.buf.WriteByte('?')
	case *ast.ResTypeExpr:
		f.formatTypeExpr(t.Ok, indent)
		if t.Err == nil {
			f.buf.WriteByte('!')
		} else {
			f.buf.WriteString(" ! ")
			f.formatTypeExpr(t.Err, indent)
		}
	}
}

// ---------- Block & Stmt 排版 ----------

func (f *formatter) formatBlock(b *ast.BlockExpr, indent int, allowInlineEmpty bool) {
	if len(b.Stmts) == 0 && b.Tail == nil && !f.hasCommentInside(b.Span.Line, b.EndSpan.Line) {
		f.buf.WriteString("{}")
		return
	}
	if f.inFStr {
		f.buf.WriteString("{ ")
		for i, st := range b.Stmts {
			if i > 0 {
				f.buf.WriteByte(' ')
			}
			f.formatStmt(st, indent)
		}
		if b.Tail != nil {
			if len(b.Stmts) > 0 {
				f.buf.WriteByte(' ')
			}
			f.formatExpr(b.Tail, indent)
		}
		f.buf.WriteString(" }")
		return
	}
	f.buf.WriteByte('{')
	f.emitInlineCommentIfBefore(b.Span.Line, b.EndSpan.Line)
	f.buf.WriteByte('\n')
	prevEnd := b.Span.Line
	hasPrev := false
	for i, st := range b.Stmts {
		stStart := st.GetSpan().Line
		f.emitLeadingComments(stStart, prevEnd, indent+1, hasPrev)
		f.writeIndent(indent + 1)
		f.formatStmt(st, indent+1)
		stEnd := stmtEndLine(st)
		nextLine := b.EndSpan.Line
		if i+1 < len(b.Stmts) {
			nextLine = b.Stmts[i+1].GetSpan().Line
		} else if b.Tail != nil {
			nextLine = b.Tail.GetSpan().Line
		}
		f.emitInlineCommentIfBefore(stEnd, nextLine)
		f.buf.WriteByte('\n')
		prevEnd = stEnd
		hasPrev = true
	}
	if b.Tail != nil {
		tStart := b.Tail.GetSpan().Line
		f.emitLeadingComments(tStart, prevEnd, indent+1, hasPrev)
		f.writeIndent(indent + 1)
		f.formatExpr(b.Tail, indent+1)
		tEnd := exprEndLine(b.Tail)
		f.emitInlineCommentIfBefore(tEnd, b.EndSpan.Line)
		f.buf.WriteByte('\n')
		prevEnd = tEnd
		hasPrev = true
	}
	f.emitDanglingComments(b.EndSpan.Line, prevEnd, indent+1, hasPrev)
	f.writeIndent(indent)
	f.buf.WriteByte('}')
}

func (f *formatter) formatStmt(st ast.Stmt, indent int) {
	switch s := st.(type) {
	case *ast.LetStmt:
		f.buf.WriteString("let ")
		if s.Mut {
			f.buf.WriteString("mut ")
		}
		f.buf.WriteString(s.Name)
		if s.Type != nil {
			f.buf.WriteString(": ")
			f.formatTypeExpr(s.Type, indent)
		}
		f.buf.WriteString(" = ")
		f.formatExpr(s.Value, indent)
	case *ast.AssignStmt:
		f.formatExpr(s.Target, indent)
		f.buf.WriteString(" = ")
		f.formatExpr(s.Value, indent)
	case *ast.ExprStmt:
		f.formatExpr(s.Expr, indent)
	}
}

// ---------- Expr 排版 ----------

func exprPrec(e ast.Expr) int {
	switch x := e.(type) {
	case *ast.RetExpr:
		return 0
	case *ast.PipeExpr:
		return 1
	case *ast.BinaryExpr:
		switch x.Op {
		case token.COALESCE:
			return 2
		case token.OR:
			return 3
		case token.AND:
			return 4
		case token.EQ, token.NE, token.LT, token.LE, token.GT, token.GE:
			return 5
		case token.PLUS, token.MINUS:
			return 6
		case token.STAR, token.SLASH, token.PERCENT:
			return 7
		}
	case *ast.UnaryExpr:
		return 8
	}
	return 9
}

func isCompareOp(k token.Kind) bool {
	return k == token.EQ || k == token.NE || k == token.LT || k == token.LE || k == token.GT || k == token.GE
}

func (f *formatter) formatExpr(expr ast.Expr, indent int) {
	if expr == nil {
		return
	}
	switch e := expr.(type) {
	case *ast.IntLit:
		f.buf.WriteString(strconv.FormatInt(e.Value, 10))
	case *ast.FloatLit:
		if e.Raw != "" {
			f.buf.WriteString(e.Raw)
		} else {
			s := strconv.FormatFloat(e.Value, 'g', -1, 64)
			if !strings.ContainsAny(s, ".eE") {
				s += ".0"
			}
			f.buf.WriteString(s)
		}
	case *ast.BoolLit:
		if e.Value {
			f.buf.WriteString("true")
		} else {
			f.buf.WriteString("false")
		}
	case *ast.StrLit:
		f.writeQuotedStr(e.Value)
	case *ast.FStringExpr:
		f.formatFString(e)
	case *ast.NoneLit:
		f.buf.WriteString("none")
	case *ast.UnitLit:
		f.buf.WriteString("()")
	case *ast.IdentExpr:
		f.buf.WriteString(e.Name)
	case *ast.FieldExpr:
		if needsPostfixParens(e.X) {
			f.buf.WriteByte('(')
			f.formatExprInner(e.X, indent)
			f.buf.WriteByte(')')
		} else {
			f.formatExpr(e.X, indent)
		}
		f.buf.WriteByte('.')
		f.buf.WriteString(e.Field)
	case *ast.GenericInstExpr:
		if needsPostfixParens(e.X) {
			f.buf.WriteByte('(')
			f.formatExprInner(e.X, indent)
			f.buf.WriteByte(')')
		} else {
			f.formatExpr(e.X, indent)
		}
		f.buf.WriteByte('[')
		for i, a := range e.TypeArgs {
			if i > 0 {
				f.buf.WriteString(", ")
			}
			f.formatTypeExpr(a, indent)
		}
		f.buf.WriteByte(']')
	case *ast.TryExpr:
		if needsPostfixParens(e.X) {
			f.buf.WriteByte('(')
			f.formatExprInner(e.X, indent)
			f.buf.WriteByte(')')
		} else {
			f.formatExpr(e.X, indent)
		}
		f.buf.WriteByte('?')
	case *ast.OkExpr:
		f.buf.WriteString("ok(")
		f.formatExprInner(e.X, indent)
		f.buf.WriteByte(')')
	case *ast.ErrExpr:
		f.buf.WriteString("err(")
		f.formatExprInner(e.X, indent)
		f.buf.WriteByte(')')
	case *ast.SomeExpr:
		f.buf.WriteString("some(")
		f.formatExprInner(e.X, indent)
		f.buf.WriteByte(')')
	case *ast.UnaryExpr:
		f.buf.WriteString(string(e.Op))
		needP := false
		switch x := e.X.(type) {
		case *ast.BinaryExpr, *ast.PipeExpr, *ast.IfExpr, *ast.MatchExpr, *ast.FnLit, *ast.ForExpr, *ast.WhileExpr, *ast.RetExpr:
			needP = true
		case *ast.UnaryExpr:
			if e.Op == token.MINUS && x.Op == token.MINUS {
				needP = true
			}
		case *ast.IntLit:
			if e.Op == token.MINUS && x.Value == math.MinInt64 {
				needP = true
			}
		}
		if needP {
			f.buf.WriteByte('(')
			f.formatExprInner(e.X, indent)
			f.buf.WriteByte(')')
		} else {
			f.formatExpr(e.X, indent)
		}
	case *ast.BinaryExpr:
		f.formatBinaryExpr(e, indent)
	case *ast.PipeExpr:
		f.formatPipeExpr(e, indent)
	case *ast.RecordLit:
		if f.noBraceCtor {
			f.buf.WriteByte('(')
			f.formatRecordLitInner(e, indent)
			f.buf.WriteByte(')')
		} else {
			f.formatRecordLitInner(e, indent)
		}
	case *ast.ListLit:
		if f.noBraceCtor {
			f.buf.WriteByte('(')
			f.formatListLitInner(e, indent)
			f.buf.WriteByte(')')
		} else {
			f.formatListLitInner(e, indent)
		}
	case *ast.MapLit:
		if f.noBraceCtor {
			f.buf.WriteByte('(')
			f.formatMapLitInner(e, indent)
			f.buf.WriteByte(')')
		} else {
			f.formatMapLitInner(e, indent)
		}
	case *ast.CallExpr:
		f.formatCallExpr(e, indent)
	case *ast.FnLit:
		f.formatFnLit(e, indent)
	case *ast.BlockExpr:
		f.formatBlock(e, indent, false)
	case *ast.IfExpr:
		f.formatIfExpr(e, indent)
	case *ast.MatchExpr:
		f.formatMatchExpr(e, indent)
	case *ast.ForExpr:
		f.buf.WriteString("for ")
		f.buf.WriteString(e.Var)
		f.buf.WriteString(" in ")
		f.formatExprCtrlHead(e.Iter, indent)
		f.buf.WriteByte(' ')
		f.formatBlock(e.Body, indent, false)
	case *ast.WhileExpr:
		f.buf.WriteString("while ")
		f.formatExprCtrlHead(e.Cond, indent)
		f.buf.WriteByte(' ')
		f.formatBlock(e.Body, indent, false)
	case *ast.RetExpr:
		f.buf.WriteString("ret")
		if e.Value != nil {
			f.buf.WriteByte(' ')
			f.formatExpr(e.Value, indent)
		}
	case *ast.BreakExpr:
		f.buf.WriteString("break")
	case *ast.ContinueExpr:
		f.buf.WriteString("continue")
	}
}

func (f *formatter) formatExprInner(e ast.Expr, indent int) {
	old := f.noBraceCtor
	f.noBraceCtor = false
	f.formatExpr(e, indent)
	f.noBraceCtor = old
}

func (f *formatter) formatExprCtrlHead(e ast.Expr, indent int) {
	old := f.noBraceCtor
	f.noBraceCtor = true
	f.formatExpr(e, indent)
	f.noBraceCtor = old
}

func needsPostfixParens(x ast.Expr) bool {
	switch e := x.(type) {
	case *ast.BinaryExpr, *ast.PipeExpr, *ast.UnaryExpr, *ast.FnLit, *ast.IfExpr, *ast.MatchExpr, *ast.ForExpr, *ast.WhileExpr, *ast.RetExpr:
		return true
	case *ast.IntLit:
		return e.Value < 0
	}
	return false
}

func (f *formatter) formatBinaryExpr(e *ast.BinaryExpr, indent int) {
	myPrec := exprPrec(e)
	leftPrec := exprPrec(e.Left)
	rightPrec := exprPrec(e.Right)

	leftParens := leftPrec < myPrec
	if e.Op == token.COALESCE && leftPrec == myPrec {
		// ?? 右结合：(a ?? b) ?? c 必须保留左括号
		leftParens = true
	}
	if isCompareOp(e.Op) {
		if lb, ok := e.Left.(*ast.BinaryExpr); ok && isCompareOp(lb.Op) {
			leftParens = true
		}
	}

	rightParens := rightPrec < myPrec
	if rightPrec == myPrec {
		switch e.Op {
		case token.PLUS, token.MINUS, token.STAR, token.SLASH, token.PERCENT:
			rightParens = true
		case token.EQ, token.NE, token.LT, token.LE, token.GT, token.GE:
			rightParens = true
		}
	}

	if leftParens {
		f.buf.WriteByte('(')
		f.formatExprInner(e.Left, indent)
		f.buf.WriteByte(')')
	} else {
		f.formatExpr(e.Left, indent)
	}
	f.buf.WriteByte(' ')
	f.buf.WriteString(string(e.Op))
	f.buf.WriteByte(' ')
	if rightParens {
		f.buf.WriteByte('(')
		f.formatExprInner(e.Right, indent)
		f.buf.WriteByte(')')
	} else {
		f.formatExpr(e.Right, indent)
	}
}

func (f *formatter) formatPipeExpr(e *ast.PipeExpr, indent int) {
	// 展平左结合管道链
	var stages []ast.Expr
	var collect func(ast.Expr)
	collect = func(cur ast.Expr) {
		if pe, ok := cur.(*ast.PipeExpr); ok {
			collect(pe.Left)
			stages = append(stages, pe.Right)
		} else {
			stages = append(stages, cur)
		}
	}
	collect(e)

	startLine := stages[0].GetSpan().Line
	endLine := exprEndLine(stages[len(stages)-1])

	if f.inFStr {
		for i, st := range stages {
			if i > 0 {
				f.buf.WriteString(" |> ")
			}
			f.formatPipeStage(st, i > 0, indent)
		}
		return
	}

	if !f.hasCommentInside(startLine, endLine) {
		p := f.makeProbe(f.noBraceCtor)
		for i, st := range stages {
			if i > 0 {
				p.buf.WriteString(" |> ")
			}
			p.formatPipeStage(st, i > 0, 0)
		}
		s := p.buf.String()
		if !strings.Contains(s, "\n") && len(s)+indent*2 <= maxLineWidth {
			f.buf.WriteString(s)
			return
		}
	}

	f.formatPipeStage(stages[0], false, indent)
	prevEnd := exprEndLine(stages[0])
	for i := 1; i < len(stages); i++ {
		stStart := stages[i].GetSpan().Line
		f.emitInlineCommentIfBefore(prevEnd, stStart)
		f.buf.WriteByte('\n')
		f.emitLeadingComments(stStart, prevEnd, indent+1, false)
		f.writeIndent(indent + 1)
		f.buf.WriteString("|> ")
		f.formatPipeStage(stages[i], true, indent+1)
		prevEnd = exprEndLine(stages[i])
	}
}

func (f *formatter) formatPipeStage(st ast.Expr, isRight bool, indent int) {
	if _, isRet := st.(*ast.RetExpr); isRet {
		f.buf.WriteByte('(')
		f.formatExprInner(st, indent)
		f.buf.WriteByte(')')
		return
	}
	if isRight {
		if _, isPipe := st.(*ast.PipeExpr); isPipe {
			f.buf.WriteByte('(')
			f.formatExprInner(st, indent)
			f.buf.WriteByte(')')
			return
		}
	}
	f.formatExpr(st, indent)
}

func (f *formatter) formatRecordLitInner(e *ast.RecordLit, indent int) {
	oldNoBrace := f.noBraceCtor
	f.noBraceCtor = false
	defer func() { f.noBraceCtor = oldNoBrace }()

	var prefix strings.Builder
	if e.TypeName == nil {
		prefix.WriteString("rec")
	} else {
		p := f.makeProbe(false)
		p.formatTypeExpr(e.TypeName, 0)
		prefix.WriteString(p.buf.String())
		if e.Variant != "" {
			prefix.WriteByte('.')
			prefix.WriteString(e.Variant)
		}
	}
	head := prefix.String()

	if len(e.Fields) == 0 && !f.hasCommentInside(e.Span.Line, e.EndSpan.Line) {
		f.buf.WriteString(head)
		f.buf.WriteString(" {}")
		return
	}

	if f.inFStr || !f.hasCommentInside(e.Span.Line, e.EndSpan.Line) {
		p := f.makeProbe(false)
		for i, fld := range e.Fields {
			if i > 0 {
				p.buf.WriteString(", ")
			}
			p.formatRecordFieldInit(fld, 0)
		}
		inline := p.buf.String()
		if f.inFStr || (!strings.Contains(inline, "\n") && len(head)+len(inline)+4+indent*2 <= maxLineWidth) {
			f.buf.WriteString(head)
			f.buf.WriteString(" { ")
			f.buf.WriteString(inline)
			f.buf.WriteString(" }")
			return
		}
	}

	f.buf.WriteString(head)
	f.buf.WriteString(" {")
	f.emitInlineCommentIfBefore(e.Span.Line, e.EndSpan.Line)
	f.buf.WriteByte('\n')
	prevEnd := e.Span.Line
	for i, fld := range e.Fields {
		f.emitLeadingComments(fld.Span.Line, prevEnd, indent+1, i > 0)
		f.writeIndent(indent + 1)
		f.formatRecordFieldInit(fld, indent+1)
		f.buf.WriteByte(',')
		fEnd := fld.EndSpan.Line
		if fEnd <= 0 {
			fEnd = exprEndLine(fld.Value)
		}
		nextLine := e.EndSpan.Line
		if i+1 < len(e.Fields) {
			nextLine = e.Fields[i+1].Span.Line
		}
		f.emitInlineCommentIfBefore(fEnd, nextLine)
		f.buf.WriteByte('\n')
		prevEnd = fEnd
	}
	f.emitDanglingComments(e.EndSpan.Line, prevEnd, indent+1, len(e.Fields) > 0)
	f.writeIndent(indent)
	f.buf.WriteByte('}')
}

func (f *formatter) formatRecordFieldInit(fld ast.RecordFieldInit, indent int) {
	f.buf.WriteString(fld.Name)
	f.buf.WriteByte(':')
	if !fld.Shorthand {
		f.buf.WriteByte(' ')
		f.formatExpr(fld.Value, indent)
	}
}

func (f *formatter) formatListLitInner(e *ast.ListLit, indent int) {
	oldNoBrace := f.noBraceCtor
	f.noBraceCtor = false
	defer func() { f.noBraceCtor = oldNoBrace }()

	head := "list"
	if e.ElemType != nil {
		p := f.makeProbe(false)
		p.buf.WriteString("list[")
		p.formatTypeExpr(e.ElemType, 0)
		p.buf.WriteByte(']')
		head = p.buf.String()
	}

	if len(e.Elems) == 0 && !f.hasCommentInside(e.Span.Line, e.EndSpan.Line) {
		f.buf.WriteString(head)
		f.buf.WriteString(" {}")
		return
	}

	if f.inFStr || !f.hasCommentInside(e.Span.Line, e.EndSpan.Line) {
		p := f.makeProbe(false)
		for i, el := range e.Elems {
			if i > 0 {
				p.buf.WriteString(", ")
			}
			p.formatExpr(el, 0)
		}
		inline := p.buf.String()
		if f.inFStr || (!strings.Contains(inline, "\n") && len(head)+len(inline)+4+indent*2 <= maxLineWidth) {
			f.buf.WriteString(head)
			f.buf.WriteString(" { ")
			f.buf.WriteString(inline)
			f.buf.WriteString(" }")
			return
		}
	}

	f.buf.WriteString(head)
	f.buf.WriteString(" {")
	f.emitInlineCommentIfBefore(e.Span.Line, e.EndSpan.Line)
	f.buf.WriteByte('\n')
	prevEnd := e.Span.Line
	for i, el := range e.Elems {
		elStart := el.GetSpan().Line
		f.emitLeadingComments(elStart, prevEnd, indent+1, i > 0)
		f.writeIndent(indent + 1)
		f.formatExpr(el, indent+1)
		f.buf.WriteByte(',')
		elEnd := exprEndLine(el)
		nextLine := e.EndSpan.Line
		if i+1 < len(e.Elems) {
			nextLine = e.Elems[i+1].GetSpan().Line
		}
		f.emitInlineCommentIfBefore(elEnd, nextLine)
		f.buf.WriteByte('\n')
		prevEnd = elEnd
	}
	f.emitDanglingComments(e.EndSpan.Line, prevEnd, indent+1, len(e.Elems) > 0)
	f.writeIndent(indent)
	f.buf.WriteByte('}')
}

func (f *formatter) formatMapLitInner(e *ast.MapLit, indent int) {
	oldNoBrace := f.noBraceCtor
	f.noBraceCtor = false
	defer func() { f.noBraceCtor = oldNoBrace }()

	head := "map"
	if e.KeyType != nil && e.ValType != nil {
		p := f.makeProbe(false)
		p.buf.WriteString("map[")
		p.formatTypeExpr(e.KeyType, 0)
		p.buf.WriteString(", ")
		p.formatTypeExpr(e.ValType, 0)
		p.buf.WriteByte(']')
		head = p.buf.String()
	}

	if len(e.Entries) == 0 && !f.hasCommentInside(e.Span.Line, e.EndSpan.Line) {
		f.buf.WriteString(head)
		f.buf.WriteString(" {}")
		return
	}

	if f.inFStr || !f.hasCommentInside(e.Span.Line, e.EndSpan.Line) {
		p := f.makeProbe(false)
		for i, en := range e.Entries {
			if i > 0 {
				p.buf.WriteString(", ")
			}
			p.formatExpr(en.Key, 0)
			p.buf.WriteString(": ")
			p.formatExpr(en.Value, 0)
		}
		inline := p.buf.String()
		if f.inFStr || (!strings.Contains(inline, "\n") && len(head)+len(inline)+4+indent*2 <= maxLineWidth) {
			f.buf.WriteString(head)
			f.buf.WriteString(" { ")
			f.buf.WriteString(inline)
			f.buf.WriteString(" }")
			return
		}
	}

	f.buf.WriteString(head)
	f.buf.WriteString(" {")
	f.emitInlineCommentIfBefore(e.Span.Line, e.EndSpan.Line)
	f.buf.WriteByte('\n')
	prevEnd := e.Span.Line
	for i, en := range e.Entries {
		f.emitLeadingComments(en.Span.Line, prevEnd, indent+1, i > 0)
		f.writeIndent(indent + 1)
		f.formatExpr(en.Key, indent+1)
		f.buf.WriteString(": ")
		f.formatExpr(en.Value, indent+1)
		f.buf.WriteByte(',')
		enEnd := en.EndSpan.Line
		if enEnd <= 0 {
			enEnd = exprEndLine(en.Value)
		}
		nextLine := e.EndSpan.Line
		if i+1 < len(e.Entries) {
			nextLine = e.Entries[i+1].Span.Line
		}
		f.emitInlineCommentIfBefore(enEnd, nextLine)
		f.buf.WriteByte('\n')
		prevEnd = enEnd
	}
	f.emitDanglingComments(e.EndSpan.Line, prevEnd, indent+1, len(e.Entries) > 0)
	f.writeIndent(indent)
	f.buf.WriteByte('}')
}

func (f *formatter) formatCallExpr(e *ast.CallExpr, indent int) {
	if needsPostfixParens(e.Callee) {
		f.buf.WriteByte('(')
		f.formatExprInner(e.Callee, indent)
		f.buf.WriteByte(')')
	} else {
		f.formatExpr(e.Callee, indent)
	}

	oldNoBrace := f.noBraceCtor
	f.noBraceCtor = false
	defer func() { f.noBraceCtor = oldNoBrace }()

	if len(e.Args) == 0 && !f.hasCommentInside(e.Span.Line, e.EndSpan.Line) {
		f.buf.WriteString("()")
		return
	}

	// 检查实参列表之间（非回调体内部）是否存在注释，决定单行还是多行展开
	hasArgListComment := f.hasCallArgListComment(e)
	if f.inFStr {
		f.buf.WriteByte('(')
		for i, arg := range e.Args {
			if i > 0 {
				f.buf.WriteString(", ")
			}
			f.formatCallArg(arg, indent)
		}
		f.buf.WriteByte(')')
		return
	}

	if !hasArgListComment {
		// 情况 A：全部参数都能紧凑放在单行（且宽度不超标）
		p := f.makeProbe(false)
		for i, arg := range e.Args {
			if i > 0 {
				p.buf.WriteString(", ")
			}
			p.formatCallArg(arg, 0)
		}
		inline := p.buf.String()
		if !strings.Contains(inline, "\n") && len(inline)+indent*2+12 <= maxLineWidth {
			f.buf.WriteByte('(')
			for i, arg := range e.Args {
				if i > 0 {
					f.buf.WriteString(", ")
				}
				f.formatCallArg(arg, indent)
			}
			f.buf.WriteByte(')')
			return
		}
		// 情况 B：末尾参数为块/匿名函数/match/容器，且前面参数均为单行简短参数（如 task.scope(body: fn(...) { ... })）
		if len(e.Args) >= 1 && isTrailingBlockArg(e.Args[len(e.Args)-1].Value) {
			prefixOK := true
			prefixLen := 0
			for i := 0; i < len(e.Args)-1; i++ {
				pa := f.makeProbe(false)
				pa.formatCallArg(e.Args[i], 0)
				s := pa.buf.String()
				if strings.Contains(s, "\n") {
					prefixOK = false
					break
				}
				prefixLen += len(s) + 2
			}
			if prefixOK && prefixLen+indent*2 <= 64 {
				f.buf.WriteByte('(')
				for i, arg := range e.Args {
					if i > 0 {
						f.buf.WriteString(", ")
					}
					f.formatCallArg(arg, indent)
				}
				f.buf.WriteByte(')')
				return
			}
		}
	}

	// 多行参数展开（带尾随逗号）
	f.buf.WriteByte('(')
	f.emitInlineCommentIfBefore(e.Span.Line, e.EndSpan.Line)
	f.buf.WriteByte('\n')
	prevEnd := e.Span.Line
	for i, arg := range e.Args {
		f.emitLeadingComments(arg.Span.Line, prevEnd, indent+1, i > 0)
		f.writeIndent(indent + 1)
		f.formatCallArg(arg, indent+1)
		f.buf.WriteByte(',')
		aEnd := arg.EndSpan.Line
		if aEnd <= 0 {
			aEnd = exprEndLine(arg.Value)
		}
		nextLine := e.EndSpan.Line
		if i+1 < len(e.Args) {
			nextLine = e.Args[i+1].Span.Line
		}
		f.emitInlineCommentIfBefore(aEnd, nextLine)
		f.buf.WriteByte('\n')
		prevEnd = aEnd
	}
	f.emitDanglingComments(e.EndSpan.Line, prevEnd, indent+1, len(e.Args) > 0)
	f.writeIndent(indent)
	f.buf.WriteByte(')')
}

func isTrailingBlockArg(e ast.Expr) bool {
	switch e.(type) {
	case *ast.FnLit, *ast.BlockExpr, *ast.MatchExpr, *ast.RecordLit, *ast.ListLit, *ast.MapLit:
		return true
	}
	return false
}

// hasCallArgListComment 判断 CallExpr 的参数列表间隙（不含各参数表达式内部，例如 fn 体内部）是否存在注释。
func (f *formatter) hasCallArgListComment(e *ast.CallExpr) bool {
	if f.probe || e.Span.Line <= 0 || e.EndSpan.Line <= e.Span.Line {
		return false
	}
	for i := f.cIdx; i < len(f.comments); i++ {
		ln := f.comments[i].Span.Line
		if ln >= e.EndSpan.Line {
			break
		}
		if ln < e.Span.Line {
			continue
		}
		insideArg := false
		for _, arg := range e.Args {
			aStart := arg.Span.Line
			aEnd := arg.EndSpan.Line
			if aEnd <= 0 {
				aEnd = exprEndLine(arg.Value)
			}
			if aEnd > aStart && ln >= aStart && ln < aEnd {
				insideArg = true
				break
			}
		}
		if !insideArg {
			return true
		}
	}
	return false
}

func (f *formatter) formatCallArg(arg ast.CallArg, indent int) {
	if arg.Mut {
		f.buf.WriteString("mut ")
	}
	if arg.Name != "" {
		f.buf.WriteString(arg.Name)
		f.buf.WriteByte(':')
		if !arg.Shorthand {
			f.buf.WriteByte(' ')
			f.formatExpr(arg.Value, indent)
		}
	} else {
		f.formatExpr(arg.Value, indent)
	}
}

func (f *formatter) formatFnLit(e *ast.FnLit, indent int) {
	f.buf.WriteString("fn")
	paramsEnd := e.ParamsEndSpan.Line
	if paramsEnd <= 0 {
		paramsEnd = e.Span.Line
		if len(e.Params) > 0 {
			paramsEnd = paramEndLine(e.Params[len(e.Params)-1])
		}
	}
	f.formatParams(e.Params, e.Span.Line, paramsEnd, indent)
	f.buf.WriteString(" -> ")
	f.formatTypeExpr(e.ReturnType, indent)
	f.buf.WriteByte(' ')
	// 短单表达式匿名函数可尝试单行（如 fn(x: int) -> int { x + 1 }），但在非 f"..." 中若含语句或超长或有注释则多行
	if len(e.Body.Stmts) == 0 && e.Body.Tail != nil && !f.hasCommentInside(e.Body.Span.Line, e.Body.EndSpan.Line) && isSimpleSingleLineExpr(e.Body.Tail) {
		p := f.makeProbe(false)
		p.formatExpr(e.Body.Tail, 0)
		ts := p.buf.String()
		if f.inFStr || (!strings.Contains(ts, "\n") && len(ts) <= 40) {
			f.buf.WriteString("{ ")
			f.buf.WriteString(ts)
			f.buf.WriteString(" }")
			return
		}
	}
	f.formatBlock(e.Body, indent, false)
}

func isSimpleSingleLineExpr(e ast.Expr) bool {
	switch e.(type) {
	case *ast.BlockExpr, *ast.IfExpr, *ast.MatchExpr, *ast.ForExpr, *ast.WhileExpr, *ast.FnLit:
		return false
	}
	return true
}

func (f *formatter) formatIfExpr(e *ast.IfExpr, indent int) {
	// 带 else 且两侧均为简单单表达式块时，允许紧凑单行 `if cond { a } else { b }`
	if elseBlk, ok := e.Else.(*ast.BlockExpr); ok {
		if len(e.Then.Stmts) == 0 && e.Then.Tail != nil && isSimpleSingleLineExpr(e.Then.Tail) &&
			len(elseBlk.Stmts) == 0 && elseBlk.Tail != nil && isSimpleSingleLineExpr(elseBlk.Tail) &&
			!f.hasCommentInside(e.Span.Line, e.EndSpan.Line) {
			p := f.makeProbe(false)
			p.buf.WriteString("if ")
			p.formatExprCtrlHead(e.Cond, 0)
			p.buf.WriteString(" { ")
			p.formatExpr(e.Then.Tail, 0)
			p.buf.WriteString(" } else { ")
			p.formatExpr(elseBlk.Tail, 0)
			p.buf.WriteString(" }")
			s := p.buf.String()
			if f.inFStr || (!strings.Contains(s, "\n") && len(s)+indent*2 <= maxLineWidth) {
				f.buf.WriteString(s)
				return
			}
		}
	}

	f.buf.WriteString("if ")
	f.formatExprCtrlHead(e.Cond, indent)
	f.buf.WriteByte(' ')
	f.formatBlock(e.Then, indent, false)
	if e.Else != nil {
		elseStart := e.Else.GetSpan().Line
		if f.hasAnyCommentBefore(elseStart) {
			f.emitInlineComment(e.Then.EndSpan.Line)
			f.buf.WriteByte('\n')
			f.emitLeadingComments(elseStart, e.Then.EndSpan.Line, indent, false)
			f.writeIndent(indent)
			f.buf.WriteString("else ")
		} else {
			f.buf.WriteString(" else ")
		}
		switch el := e.Else.(type) {
		case *ast.IfExpr:
			f.formatIfExpr(el, indent)
		case *ast.BlockExpr:
			f.formatBlock(el, indent, false)
		}
	}
}

func (f *formatter) formatMatchExpr(e *ast.MatchExpr, indent int) {
	if f.inFStr {
		f.buf.WriteString("match ")
		f.formatExprCtrlHead(e.Target, indent)
		f.buf.WriteString(" { ")
		for i, arm := range e.Arms {
			if i > 0 {
				f.buf.WriteString(", ")
			}
			f.formatPattern(arm.Pattern)
			if arm.Guard != nil {
				f.buf.WriteString(" if ")
				f.formatExprCtrlHead(arm.Guard, indent)
			}
			f.buf.WriteString(" => ")
			f.formatExpr(arm.Body, indent)
		}
		f.buf.WriteString(" }")
		return
	}
	f.buf.WriteString("match ")
	f.formatExprCtrlHead(e.Target, indent)
	f.buf.WriteString(" {")
	f.emitInlineCommentIfBefore(e.Span.Line, e.EndSpan.Line)
	f.buf.WriteByte('\n')
	prevEnd := e.Span.Line
	for i, arm := range e.Arms {
		f.emitLeadingComments(arm.Span.Line, prevEnd, indent+1, i > 0)
		f.writeIndent(indent + 1)
		f.formatPattern(arm.Pattern)
		if arm.Guard != nil {
			f.buf.WriteString(" if ")
			f.formatExprCtrlHead(arm.Guard, indent+1)
		}
		f.buf.WriteString(" => ")
		f.formatExpr(arm.Body, indent+1)
		f.buf.WriteByte(',')
		aEnd := arm.EndSpan.Line
		if aEnd <= 0 {
			aEnd = exprEndLine(arm.Body)
		}
		nextALine := e.EndSpan.Line
		if i+1 < len(e.Arms) {
			nextALine = e.Arms[i+1].Span.Line
		}
		f.emitInlineCommentIfBefore(aEnd, nextALine)
		f.buf.WriteByte('\n')
		prevEnd = aEnd
	}
	f.emitDanglingComments(e.EndSpan.Line, prevEnd, indent+1, len(e.Arms) > 0)
	f.writeIndent(indent)
	f.buf.WriteByte('}')
}

func (f *formatter) formatPattern(pat ast.Pattern) {
	switch p := pat.(type) {
	case *ast.WildcardPat:
		f.buf.WriteByte('_')
	case *ast.BindPat:
		f.buf.WriteString("let ")
		f.buf.WriteString(p.Name)
	case *ast.NonePat:
		f.buf.WriteString("none")
	case *ast.SomePat:
		f.buf.WriteString("some(")
		f.formatPattern(p.Inner)
		f.buf.WriteByte(')')
	case *ast.OkPat:
		f.buf.WriteString("ok(")
		f.formatPattern(p.Inner)
		f.buf.WriteByte(')')
	case *ast.ErrPat:
		f.buf.WriteString("err(")
		f.formatPattern(p.Inner)
		f.buf.WriteByte(')')
	case *ast.LitPat:
		f.formatExpr(p.Value, 0)
	case *ast.EnumPat:
		f.buf.WriteByte('.')
		f.buf.WriteString(p.Variant)
		switch p.Kind {
		case ast.VariantTuple:
			f.buf.WriteByte('(')
			f.formatPattern(p.Inner)
			f.buf.WriteByte(')')
		case ast.VariantRecord:
			f.formatFieldPats(p.Fields)
		}
	case *ast.RecordPat:
		if p.TypeName == nil {
			f.buf.WriteString("rec")
		} else {
			f.formatTypeExpr(p.TypeName, 0)
		}
		f.formatFieldPats(p.Fields)
	}
}

func (f *formatter) formatFieldPats(fields []ast.FieldPat) {
	if len(fields) == 0 {
		f.buf.WriteString(" {}")
		return
	}
	f.buf.WriteString(" { ")
	for i, fp := range fields {
		if i > 0 {
			f.buf.WriteString(", ")
		}
		if fp.Shorthand {
			f.buf.WriteString("let ")
			f.buf.WriteString(fp.Name)
		} else {
			f.buf.WriteString(fp.Name)
			f.buf.WriteString(": ")
			f.formatPattern(fp.Pat)
		}
	}
	f.buf.WriteString(" }")
}

// ---------- 字符串与插值字符串转义（保真 {{ / }}） ----------

func (f *formatter) writeQuotedStr(s string) {
	f.buf.WriteByte('"')
	f.buf.WriteString(escapeStrText(s))
	f.buf.WriteByte('"')
}

func escapeStrText(s string) string {
	var b strings.Builder
	b.Grow(len(s))
	for _, r := range s {
		switch r {
		case '\\':
			b.WriteString(`\\`)
		case '"':
			b.WriteString(`\"`)
		case '\n':
			b.WriteString(`\n`)
		case '\r':
			b.WriteString(`\r`)
		case '\t':
			b.WriteString(`\t`)
		default:
			b.WriteRune(r)
		}
	}
	return b.String()
}

// escapeFStrText 专用于 f"..." 文本段转义：在基础字符串转义之上精确还原 {{ 与 }}（次中层规范 4.1）。
func escapeFStrText(s string) string {
	var b strings.Builder
	b.Grow(len(s))
	for _, r := range s {
		switch r {
		case '\\':
			b.WriteString(`\\`)
		case '"':
			b.WriteString(`\"`)
		case '\n':
			b.WriteString(`\n`)
		case '\r':
			b.WriteString(`\r`)
		case '\t':
			b.WriteString(`\t`)
		case '{':
			b.WriteString(`{{`)
		case '}':
			b.WriteString(`}}`)
		default:
			b.WriteRune(r)
		}
	}
	return b.String()
}

func (f *formatter) formatFString(e *ast.FStringExpr) {
	oldInFStr := f.inFStr
	oldNoBrace := f.noBraceCtor
	f.inFStr = true
	f.noBraceCtor = false
	defer func() {
		f.inFStr = oldInFStr
		f.noBraceCtor = oldNoBrace
	}()

	f.buf.WriteString(`f"`)
	for _, part := range e.Parts {
		if !part.IsExpr {
			f.buf.WriteString(escapeFStrText(part.Text))
		} else {
			p := f.makeProbe(false)
			p.inFStr = true
			p.formatExpr(part.Expr, 0)
			exprStr := p.buf.String()
			if strings.HasPrefix(exprStr, "{") {
				f.buf.WriteString("{ ")
				f.buf.WriteString(exprStr)
				f.buf.WriteString(" }")
			} else {
				f.buf.WriteByte('{')
				f.buf.WriteString(exprStr)
				f.buf.WriteByte('}')
			}
		}
	}
	f.buf.WriteByte('"')
}

// ---------- 辅助行号计算 ----------

func maxInt(a, b int) int {
	if b > a {
		return b
	}
	return a
}

func paramEndLine(p ast.Param) int {
	end := maxInt(p.Span.Line, typeEndLine(p.Type))
	if p.Default != nil {
		end = maxInt(end, exprEndLine(p.Default))
	}
	return end
}

func stmtEndLine(st ast.Stmt) int {
	switch s := st.(type) {
	case *ast.LetStmt:
		if s.EndSpan.Line > 0 {
			return s.EndSpan.Line
		}
		return maxInt(s.Span.Line, exprEndLine(s.Value))
	case *ast.AssignStmt:
		if s.EndSpan.Line > 0 {
			return s.EndSpan.Line
		}
		return maxInt(s.Span.Line, exprEndLine(s.Value))
	case *ast.ExprStmt:
		if s.EndSpan.Line > 0 {
			return s.EndSpan.Line
		}
		return exprEndLine(s.Expr)
	}
	return st.GetSpan().Line
}

func typeEndLine(te ast.TypeExpr) int {
	if te == nil {
		return 0
	}
	switch t := te.(type) {
	case *ast.RecordTypeExpr:
		if t.EndSpan.Line > 0 {
			return t.EndSpan.Line
		}
	case *ast.OptTypeExpr:
		return maxInt(t.Span.Line, typeEndLine(t.Inner))
	case *ast.ResTypeExpr:
		end := maxInt(t.Span.Line, typeEndLine(t.Ok))
		if t.Err != nil {
			end = maxInt(end, typeEndLine(t.Err))
		}
		return end
	case *ast.ListTypeExpr:
		return maxInt(t.Span.Line, typeEndLine(t.Elem))
	case *ast.MapTypeExpr:
		return maxInt(t.Span.Line, maxInt(typeEndLine(t.Key), typeEndLine(t.Val)))
	case *ast.FnTypeExpr:
		return maxInt(t.Span.Line, typeEndLine(t.Return))
	case *ast.NamedTypeExpr:
		end := t.Span.Line
		for _, a := range t.TypeArgs {
			end = maxInt(end, typeEndLine(a))
		}
		return end
	}
	return te.GetSpan().Line
}

func exprEndLine(expr ast.Expr) int {
	if expr == nil {
		return 0
	}
	switch e := expr.(type) {
	case *ast.BlockExpr:
		return maxInt(e.Span.Line, e.EndSpan.Line)
	case *ast.RecordLit:
		return maxInt(e.Span.Line, e.EndSpan.Line)
	case *ast.ListLit:
		return maxInt(e.Span.Line, e.EndSpan.Line)
	case *ast.MapLit:
		return maxInt(e.Span.Line, e.EndSpan.Line)
	case *ast.CallExpr:
		return maxInt(e.Span.Line, e.EndSpan.Line)
	case *ast.FnLit:
		return maxInt(e.Span.Line, e.EndSpan.Line)
	case *ast.IfExpr:
		return maxInt(e.Span.Line, e.EndSpan.Line)
	case *ast.MatchExpr:
		return maxInt(e.Span.Line, e.EndSpan.Line)
	case *ast.ForExpr:
		return maxInt(e.Span.Line, e.EndSpan.Line)
	case *ast.WhileExpr:
		return maxInt(e.Span.Line, e.EndSpan.Line)
	case *ast.BinaryExpr:
		return maxInt(e.Span.Line, exprEndLine(e.Right))
	case *ast.PipeExpr:
		return maxInt(e.Span.Line, exprEndLine(e.Right))
	case *ast.UnaryExpr:
		return maxInt(e.Span.Line, exprEndLine(e.X))
	case *ast.OkExpr:
		return maxInt(e.Span.Line, exprEndLine(e.X))
	case *ast.ErrExpr:
		return maxInt(e.Span.Line, exprEndLine(e.X))
	case *ast.SomeExpr:
		return maxInt(e.Span.Line, exprEndLine(e.X))
	case *ast.RetExpr:
		if e.Value != nil {
			return maxInt(e.Span.Line, exprEndLine(e.Value))
		}
		return e.Span.Line
	case *ast.GenericInstExpr:
		end := e.Span.Line
		for _, a := range e.TypeArgs {
			end = maxInt(end, typeEndLine(a))
		}
		return end
	default:
		return e.GetSpan().Line
	}
}
