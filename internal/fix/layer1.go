package fix

import (
	"dado/internal/token"
	"sort"
	"strings"
	"unicode"
	"unicode/utf8"
)

// CleanLayer1 对原始 Dado 源码执行第 1 层（词法/预解析级）方言与笔误清洗。
// 严格跳过字符串字面量、f"..." 文本段与注释，绝不破坏有效代码语义。
func CleanLayer1(src string) (string, bool) {
	changed := false

	out, c1 := cleanHashComments(src)
	if c1 {
		changed = true
	}

	out, c2 := stripTopImports(out)
	if c2 {
		changed = true
	}

	out, c3 := cleanDialectTokens(out)
	if c3 {
		changed = true
	}

	return out, changed
}

type l1FStrFrame struct {
	inExpr     bool
	braceDepth int
}

// cleanHashComments 将行首或空白后的 # 注释清洗为 // 注释，严格跳过字符串、f"..." 及 // 注释。
func cleanHashComments(src string) (string, bool) {
	var b strings.Builder
	b.Grow(len(src) + 16)
	changed := false
	var fstack []l1FStrFrame

	i := 0
	n := len(src)
	for i < n {
		if len(fstack) > 0 && !fstack[len(fstack)-1].inExpr {
			ch := src[i]
			if ch == '\\' && i+1 < n {
				b.WriteString(src[i : i+2])
				i += 2
				continue
			}
			if ch == '"' {
				b.WriteByte(ch)
				fstack = fstack[:len(fstack)-1]
				i++
				continue
			}
			if ch == '\n' || ch == '\r' {
				b.WriteByte(ch)
				fstack = nil
				i++
				continue
			}
			if ch == '{' {
				if i+1 < n && src[i+1] == '{' {
					b.WriteString("{{")
					i += 2
					continue
				}
				b.WriteByte(ch)
				fstack[len(fstack)-1].inExpr = true
				fstack[len(fstack)-1].braceDepth = 0
				i++
				continue
			}
			if ch == '}' && i+1 < n && src[i+1] == '}' {
				b.WriteString("}}")
				i += 2
				continue
			}
			b.WriteByte(ch)
			i++
			continue
		}

		ch := src[i]
		// // 注释原样保留至行尾
		if ch == '/' && i+1 < n && src[i+1] == '/' {
			start := i
			for i < n && src[i] != '\n' {
				i++
			}
			b.WriteString(src[start:i])
			continue
		}
		// f"..." 插值字符串起始（严格位于标识符起始边界，防止误将 diff"..." 当作 f"..."）
		if ch == 'f' && i+1 < n && src[i+1] == '"' && !hasPrecedingIdentRune(src, i) {
			b.WriteString(`f"`)
			fstack = append(fstack, l1FStrFrame{inExpr: false})
			i += 2
			continue
		}
		// 普通字符串字面量原样跳过
		if ch == '"' {
			start := i
			i++
			for i < n {
				if src[i] == '\\' && i+1 < n {
					i += 2
					continue
				}
				if src[i] == '"' {
					i++
					break
				}
				if src[i] == '\n' {
					break
				}
				i++
			}
			b.WriteString(src[start:i])
			continue
		}
		// 完整扫描标识符，保持与词法器一致的 token 边界
		r, sz := utf8.DecodeRuneInString(src[i:])
		if r == '_' || unicode.IsLetter(r) {
			start := i
			i += sz
			for i < n {
				r2, sz2 := utf8.DecodeRuneInString(src[i:])
				if r2 == '_' || unicode.IsLetter(r2) || unicode.IsDigit(r2) {
					i += sz2
				} else {
					break
				}
			}
			b.WriteString(src[start:i])
			continue
		}
		// f"..." 表达式段内跟踪花括号深度
		if len(fstack) > 0 {
			if ch == '{' {
				fstack[len(fstack)-1].braceDepth++
				b.WriteByte(ch)
				i++
				continue
			}
			if ch == '}' {
				top := &fstack[len(fstack)-1]
				if top.braceDepth > 0 {
					top.braceDepth--
				} else {
					top.inExpr = false
				}
				b.WriteByte(ch)
				i++
				continue
			}
			if ch == '\n' || ch == '\r' {
				fstack = nil
				b.WriteByte(ch)
				i++
				continue
			}
			b.WriteByte(ch)
			i++
			continue
		}
		// 行首或空白后的 # ... -> // ...
		if ch == '#' && (i == 0 || src[i-1] == '\n' || src[i-1] == '\r' || src[i-1] == ' ' || src[i-1] == '\t') {
			b.WriteString("//")
			changed = true
			i++
			start := i
			for i < n && src[i] != '\n' {
				i++
			}
			b.WriteString(src[start:i])
			continue
		}

		b.WriteByte(ch)
		i++
	}
	if !changed {
		return src, false
	}
	return b.String(), true
}

func hasPrecedingIdentRune(src string, pos int) bool {
	if pos <= 0 {
		return false
	}
	r, _ := utf8.DecodeLastRuneInString(src[:pos])
	return r == '_' || unicode.IsLetter(r) || unicode.IsDigit(r)
}

// stripTopImports 清理文件顶部单元头（pack/type/sealed/data/bridge/app/test）之前误写的 import / use 行。
func stripTopImports(src string) (string, bool) {
	var b strings.Builder
	b.Grow(len(src))
	changed := false
	inMultiImport := false

	pos := 0
	n := len(src)
	for pos < n {
		lineStart := pos
		for pos < n && src[pos] != '\n' {
			pos++
		}
		lineEnd := pos
		hasNL := false
		if pos < n && src[pos] == '\n' {
			hasNL = true
			pos++
		}
		rawLine := src[lineStart:lineEnd]
		lineNoCR := strings.TrimSuffix(rawLine, "\r")
		trimmed := strings.TrimSpace(lineNoCR)

		if inMultiImport {
			changed = true
			codePart, commentPart := splitLineComment(lineNoCR)
			if strings.HasPrefix(strings.TrimSpace(codePart), ")") {
				inMultiImport = false
			}
			if commentPart != "" {
				b.WriteString(commentPart)
				if hasNL {
					b.WriteByte('\n')
				}
			}
			continue
		}

		if trimmed == "" || strings.HasPrefix(trimmed, "//") {
			b.WriteString(src[lineStart:pos])
			continue
		}

		if isUnitHeaderStart(trimmed) {
			b.WriteString(src[lineStart:])
			break
		}

		codePart, commentPart := splitLineComment(lineNoCR)
		codeTrim := strings.TrimSpace(codePart)

		if isTopImportLine(codeTrim) {
			changed = true
			if strings.HasPrefix(codeTrim, "import") {
				rest := strings.TrimSpace(codeTrim[len("import"):])
				if strings.HasPrefix(rest, "(") && !strings.Contains(rest, ")") {
					inMultiImport = true
				}
			}
			if commentPart != "" {
				b.WriteString(commentPart)
				if hasNL {
					b.WriteByte('\n')
				}
			}
			continue
		}

		// 遇到其他非空非注释行，停止扫描顶部导入区
		b.WriteString(src[lineStart:])
		break
	}

	if !changed {
		return src, false
	}
	return b.String(), true
}

func isUnitHeaderStart(trimmed string) bool {
	headers := []string{"pack", "type", "sealed", "data", "bridge", "app", "test"}
	for _, kw := range headers {
		if trimmed == kw {
			return true
		}
		if strings.HasPrefix(trimmed, kw) && len(trimmed) > len(kw) {
			next := trimmed[len(kw)]
			if next == ' ' || next == '\t' {
				return true
			}
		}
	}
	return false
}

func isTopImportLine(codeTrim string) bool {
	if strings.HasPrefix(codeTrim, "import") && len(codeTrim) > len("import") {
		c := codeTrim[len("import")]
		if c == ' ' || c == '\t' || c == '"' || c == '(' {
			return true
		}
	}
	if strings.HasPrefix(codeTrim, "use") && len(codeTrim) > len("use") {
		c := codeTrim[len("use")]
		if c == ' ' || c == '\t' {
			rest := strings.TrimSpace(codeTrim[len("use"):])
			if rest != "" {
				r, _ := utf8.DecodeRuneInString(rest)
				if r == '_' || r == ':' || r == '"' || unicode.IsLetter(r) {
					return true
				}
			}
		}
	}
	return false
}

// splitLineComment 将单行切分为代码部分与尾随 // 注释（跳过字符串内的 //）。
func splitLineComment(line string) (string, string) {
	inStr := false
	for i := 0; i < len(line); i++ {
		ch := line[i]
		if inStr {
			if ch == '\\' && i+1 < len(line) {
				i++
				continue
			}
			if ch == '"' {
				inStr = false
			}
			continue
		}
		if ch == '"' {
			inStr = true
			continue
		}
		if ch == '/' && i+1 < len(line) && line[i+1] == '/' {
			return line[:i], line[i:]
		}
	}
	return line, ""
}

type l1Kind int

const (
	l1Ident l1Kind = iota
	l1Num
	l1Str
	l1FStrStart
	l1FStrExprStart
	l1FStrExprEnd
	l1FStrEnd
	l1Op
	l1Punct
)

type l1Tok struct {
	kind   l1Kind
	text   string
	start  int
	end    int
	line   int
	inFStr bool
}

func scanL1Tokens(src string) []l1Tok {
	var toks []l1Tok
	var fstack []l1FStrFrame
	i := 0
	n := len(src)
	line := 1

	for i < n {
		// f"..." 文本段：仅定位插值起始 { 与结束 "
		if len(fstack) > 0 && !fstack[len(fstack)-1].inExpr {
			ch := src[i]
			if ch == '\\' && i+1 < n {
				i += 2
				continue
			}
			if ch == '"' {
				toks = append(toks, l1Tok{kind: l1FStrEnd, text: `"`, start: i, end: i + 1, line: line, inFStr: true})
				fstack = fstack[:len(fstack)-1]
				i++
				continue
			}
			if ch == '\n' {
				fstack = nil
				line++
				i++
				continue
			}
			if ch == '\r' {
				fstack = nil
				i++
				continue
			}
			if ch == '{' {
				if i+1 < n && src[i+1] == '{' {
					i += 2
					continue
				}
				toks = append(toks, l1Tok{kind: l1FStrExprStart, text: "{", start: i, end: i + 1, line: line, inFStr: true})
				fstack[len(fstack)-1].inExpr = true
				fstack[len(fstack)-1].braceDepth = 0
				i++
				continue
			}
			if ch == '}' && i+1 < n && src[i+1] == '}' {
				i += 2
				continue
			}
			i++
			continue
		}

		ch := src[i]
		if ch == ' ' || ch == '\t' || ch == '\r' {
			i++
			continue
		}
		if ch == '\n' {
			fstack = nil
			line++
			i++
			continue
		}
		if ch == '/' && i+1 < n && src[i+1] == '/' {
			for i < n && src[i] != '\n' {
				i++
			}
			continue
		}

		inF := len(fstack) > 0

		// f"..." 起始
		if ch == 'f' && i+1 < n && src[i+1] == '"' {
			toks = append(toks, l1Tok{kind: l1FStrStart, text: `f"`, start: i, end: i + 2, line: line, inFStr: inF})
			fstack = append(fstack, l1FStrFrame{inExpr: false})
			i += 2
			continue
		}

		// 普通字符串
		if ch == '"' {
			start := i
			i++
			for i < n {
				if src[i] == '\\' && i+1 < n {
					i += 2
					continue
				}
				if src[i] == '"' {
					i++
					break
				}
				if src[i] == '\n' {
					break
				}
				i++
			}
			toks = append(toks, l1Tok{kind: l1Str, text: src[start:i], start: start, end: i, line: line, inFStr: inF})
			continue
		}

		// 数字字面量
		if ch >= '0' && ch <= '9' {
			start := i
			for i < n && src[i] >= '0' && src[i] <= '9' {
				i++
			}
			if i+1 < n && src[i] == '.' && src[i+1] >= '0' && src[i+1] <= '9' {
				i++
				for i < n && src[i] >= '0' && src[i] <= '9' {
					i++
				}
			}
			if i < n && (src[i] == 'e' || src[i] == 'E') {
				j := i + 1
				if j < n && (src[j] == '+' || src[j] == '-') {
					j++
				}
				if j < n && src[j] >= '0' && src[j] <= '9' {
					i = j
					for i < n && src[i] >= '0' && src[i] <= '9' {
						i++
					}
				}
			}
			toks = append(toks, l1Tok{kind: l1Num, text: src[start:i], start: start, end: i, line: line, inFStr: inF})
			continue
		}

		// 标识符 / 关键字
		r, sz := utf8.DecodeRuneInString(src[i:])
		if r == '_' || unicode.IsLetter(r) {
			start := i
			i += sz
			for i < n {
				r2, sz2 := utf8.DecodeRuneInString(src[i:])
				if r2 == '_' || unicode.IsLetter(r2) || unicode.IsDigit(r2) {
					i += sz2
				} else {
					break
				}
			}
			toks = append(toks, l1Tok{kind: l1Ident, text: src[start:i], start: start, end: i, line: line, inFStr: inF})
			continue
		}

		// 3 字符运算符
		if i+2 < n {
			tri := src[i : i+3]
			if tri == "===" || tri == "!==" {
				toks = append(toks, l1Tok{kind: l1Op, text: tri, start: i, end: i + 3, line: line, inFStr: inF})
				i += 3
				continue
			}
		}

		// 2 字符运算符
		if i+1 < n {
			bi := src[i : i+2]
			switch bi {
			case "==", "!=", "<=", ">=", "&&", "||", "|>", "??", "->", "=>", "+=", "-=", "*=", "/=":
				toks = append(toks, l1Tok{kind: l1Op, text: bi, start: i, end: i + 2, line: line, inFStr: inF})
				i += 2
				continue
			}
		}

		// f"..." 表达式段内花括号
		if inF && ch == '{' {
			fstack[len(fstack)-1].braceDepth++
			toks = append(toks, l1Tok{kind: l1Punct, text: "{", start: i, end: i + 1, line: line, inFStr: true})
			i++
			continue
		}
		if inF && ch == '}' {
			top := &fstack[len(fstack)-1]
			if top.braceDepth > 0 {
				top.braceDepth--
				toks = append(toks, l1Tok{kind: l1Punct, text: "}", start: i, end: i + 1, line: line, inFStr: true})
			} else {
				top.inExpr = false
				toks = append(toks, l1Tok{kind: l1FStrExprEnd, text: "}", start: i, end: i + 1, line: line, inFStr: true})
			}
			i++
			continue
		}

		// 单字符符号
		toks = append(toks, l1Tok{kind: l1Punct, text: src[i : i+1], start: i, end: i + 1, line: line, inFStr: inF})
		i++
	}
	return toks
}

type byteEdit struct {
	start int
	end   int
	repl  string
}

type l1BraceKind int

const (
	l1BraceCode l1BraceKind = iota
	l1BraceMatch
	l1BraceTypeDecl
	l1BraceDataLit
)

type l1BraceFrame struct {
	kind           l1BraceKind
	parenDepth     int
	bracketDepth   int
	inMatchArmBody bool
}

type l1ParenKind int

const (
	l1ParenNormal l1ParenKind = iota
	l1ParenFnParams
	l1ParenUnitIn
)

type l1ParenFrame struct {
	kind         l1ParenKind
	isTypeFn     bool // true 表示类型位置 fn(...) -> ... 的形参括号，绝不写入值闭包形参栈
	inDefault    bool // in (...) / fn(...) 中遇到 = 后进入默认值表达式区
	expectParam  bool // 下一个 ident 为形参名
	braceDepth   int
	bracketDepth int
}

type l1FnHead struct {
	braceDepth   int
	parenDepth   int
	bracketDepth int
	inRetType    bool
	params       []string
}

func cleanDialectTokens(src string) (string, bool) {
	toks := scanL1Tokens(src)
	if len(toks) == 0 {
		return src, false
	}

	var edits []byteEdit
	var unitKind string
	inUnitHeader := true
	inUnitTypeParams := false
	inUnitOutType := false

	var braceStack []l1BraceFrame
	var parenStack []l1ParenFrame
	var fnHeadStack []l1FnHead
	topLevelBracketDepth := 0
	totalBracketDepth := 0

	var scopeStack []map[string]bool
	pushScope := func() {
		scopeStack = append(scopeStack, make(map[string]bool))
	}
	popScope := func() {
		if len(scopeStack) > 1 {
			scopeStack = scopeStack[:len(scopeStack)-1]
		}
	}
	resetTopScope := func() {
		if len(scopeStack) > 1 {
			scopeStack[len(scopeStack)-1] = make(map[string]bool)
		}
	}
	defineLocal := func(name string) {
		if name == "" || name == "_" || len(scopeStack) == 0 {
			return
		}
		scopeStack[len(scopeStack)-1][name] = true
	}
	isBound := func(name string) bool {
		for k := len(scopeStack) - 1; k >= 0; k-- {
			if scopeStack[k][name] {
				return true
			}
		}
		return false
	}
	pushScope() // 顶层单元作用域

	// 追踪 if / while / for / match / else 控制流头部（及 for 的待注入循环变量）
	ctrlHeadKind := "" // "if" | "while" | "for" | "match" | "else"
	ctrlHeadBrace := 0
	ctrlHeadParen := 0
	ctrlHeadBracket := 0
	pendingForVar := ""

	// 追踪 fn[...](...) -> 以便在 match 内绝不误改 fn 的 -> 返回箭头，并按栈隔离值闭包形参
	awaitFnParen := false
	awaitFnIsType := false
	fnTypeBracketDepth := 0
	justClosedFnParams := false
	justClosedValueFnParams := false

	// 追踪 let/const/var 语句的类型标注区（冒号后、等号前）
	inLetTypeAnn := false
	letTypeAnnBrace := 0
	letTypeAnnParen := 0
	letTypeAnnBracket := 0

	curBraceKind := func() l1BraceKind {
		if unitKind == "type" {
			return l1BraceTypeDecl
		}
		if len(braceStack) == 0 {
			return l1BraceDataLit
		}
		return braceStack[len(braceStack)-1].kind
	}
	curParenDepth := func() int {
		if len(braceStack) == 0 {
			return len(parenStack)
		}
		return braceStack[len(braceStack)-1].parenDepth
	}
	curBracketDepth := func() int {
		if len(braceStack) == 0 {
			return topLevelBracketDepth
		}
		return braceStack[len(braceStack)-1].bracketDepth
	}
	inParamNameOrTypePos := func() bool {
		if len(parenStack) == 0 {
			return false
		}
		top := parenStack[len(parenStack)-1]
		return (top.kind == l1ParenUnitIn || top.kind == l1ParenFnParams) && !top.inDefault
	}
	inActiveFnRetType := func() bool {
		if len(fnHeadStack) == 0 {
			return false
		}
		top := fnHeadStack[len(fnHeadStack)-1]
		return top.inRetType && len(braceStack) >= top.braceDepth
	}
	inTypePos := func() bool {
		return curBraceKind() == l1BraceTypeDecl ||
			inUnitTypeParams ||
			inUnitOutType ||
			inParamNameOrTypePos() ||
			inLetTypeAnn ||
			totalBracketDepth > 0 ||
			inActiveFnRetType()
	}

	// 识别文件顶部单元类型
	if toks[0].kind == l1Ident {
		switch toks[0].text {
		case "pack", "type", "data", "bridge", "app", "test":
			unitKind = toks[0].text
		case "sealed":
			if len(toks) > 1 && toks[1].text == "type" {
				unitKind = "type"
			}
		}
	}

	prevText := func(i int) string {
		if i <= 0 {
			return ""
		}
		return toks[i-1].text
	}
	nextText := func(i int) string {
		if i+1 >= len(toks) {
			return ""
		}
		return toks[i+1].text
	}

	valueDialectMap := map[string]string{
		"True":  "true",
		"False": "false",
		"None":  "none",
		"null":  "none",
		"nil":   "none",
	}

	for i := 0; i < len(toks); i++ {
		tok := toks[i]
		prev := prevText(i)
		next := nextText(i)

		// match 顶层无逗号换行进入下一条分支时，自动重置上一条分支的模式绑定作用域
		if len(braceStack) > 0 && braceStack[len(braceStack)-1].kind == l1BraceMatch &&
			braceStack[len(braceStack)-1].inMatchArmBody &&
			curParenDepth() == 0 && curBracketDepth() == 0 &&
			tok.text != "}" && tok.text != "," &&
			i > 0 && tok.line > toks[i-1].line &&
			!isTrailingContinueOp(toks[i-1].text) && tok.text != "|>" && tok.text != "else" {
			braceStack[len(braceStack)-1].inMatchArmBody = false
			resetTopScope()
		}

		// 处理 match 内的 -> 箭头（须在清除 justClosedFnParams 前检查）及值闭包 -> 返回类型进入标记
		if tok.text == "->" {
			if curBraceKind() == l1BraceMatch && curParenDepth() == 0 && curBracketDepth() == 0 && !justClosedFnParams {
				edits = append(edits, byteEdit{start: tok.start, end: tok.end, repl: "=>"})
				if len(braceStack) > 0 && braceStack[len(braceStack)-1].kind == l1BraceMatch {
					braceStack[len(braceStack)-1].inMatchArmBody = true
				}
				if ctrlHeadKind != "" && len(braceStack) == ctrlHeadBrace && curParenDepth() == ctrlHeadParen && curBracketDepth() == ctrlHeadBracket {
					ctrlHeadKind = ""
					pendingForVar = ""
				}
			} else if justClosedValueFnParams && len(fnHeadStack) > 0 {
				fnHeadStack[len(fnHeadStack)-1].inRetType = true
			}
			justClosedFnParams = false
			justClosedValueFnParams = false
			continue
		}

		justClosedFnParams = false
		justClosedValueFnParams = false

		// data 单元头在顶层文档字符串之后即结束，后续即为 DataExpr（可为纯 fn 闭包或数据字面量）
		if inUnitHeader && unitKind == "data" && tok.kind == l1Str &&
			len(braceStack) == 0 && len(parenStack) == 0 && totalBracketDepth == 0 {
			inUnitHeader = false
			continue
		}

		// 跟踪 pack / bridge / app 顶层 out 返回类型区
		if inUnitHeader && (unitKind == "pack" || unitKind == "bridge" || unitKind == "app") &&
			len(braceStack) == 0 && len(parenStack) == 0 && totalBracketDepth == 0 && tok.text == "out" {
			inUnitOutType = true
			continue
		}

		// match 顶层 => 与 , 的分支状态与作用域隔离，以及清理失效的 ctrlHead / fnHead
		if tok.text == "=>" && len(braceStack) > 0 && braceStack[len(braceStack)-1].kind == l1BraceMatch &&
			curParenDepth() == 0 && curBracketDepth() == 0 {
			braceStack[len(braceStack)-1].inMatchArmBody = true
		}
		if tok.text == "," && len(braceStack) > 0 && braceStack[len(braceStack)-1].kind == l1BraceMatch &&
			curParenDepth() == 0 && curBracketDepth() == 0 {
			braceStack[len(braceStack)-1].inMatchArmBody = false
			resetTopScope()
		}
		if (tok.text == "=>" || tok.text == "=" || tok.text == "," || tok.text == ";") &&
			ctrlHeadKind != "" && len(braceStack) == ctrlHeadBrace && curParenDepth() == ctrlHeadParen && curBracketDepth() == ctrlHeadBracket {
			if tok.text == "=>" {
				ctrlHeadKind = ""
				pendingForVar = ""
			}
		}
		if tok.text == "=>" || tok.text == "=" || tok.text == "," || tok.text == ";" {
			for len(fnHeadStack) > 0 {
				top := fnHeadStack[len(fnHeadStack)-1]
				if len(braceStack) == top.braceDepth && curParenDepth() == top.parenDepth && curBracketDepth() == top.bracketDepth {
					fnHeadStack = fnHeadStack[:len(fnHeadStack)-1]
				} else {
					break
				}
			}
		}

		// 跟踪 fn 关键字后的可选 [T] 与 (
		if awaitFnParen {
			if tok.text == "[" {
				fnTypeBracketDepth++
			} else if tok.text == "]" && fnTypeBracketDepth > 0 {
				fnTypeBracketDepth--
			} else if fnTypeBracketDepth == 0 && tok.text != "(" {
				awaitFnParen = false
			}
		}

		// 跟踪单元泛型参数 [T, U]
		if inUnitHeader && !inUnitOutType && len(braceStack) == 0 && len(parenStack) == 0 {
			if tok.text == "[" {
				inUnitTypeParams = true
			} else if tok.text == "]" {
				inUnitTypeParams = false
			} else if inUnitTypeParams && tok.kind == l1Ident {
				defineLocal(tok.text)
			}
		}

		// 跟踪括号栈与参数作用域
		switch tok.text {
		case "(":
			pk := l1ParenNormal
			isTypeFn := false
			if awaitFnParen && fnTypeBracketDepth == 0 {
				pk = l1ParenFnParams
				isTypeFn = awaitFnIsType
				awaitFnParen = false
			} else if inUnitHeader && !inUnitOutType && len(braceStack) == 0 && prev == "in" {
				pk = l1ParenUnitIn
			}
			parenStack = append(parenStack, l1ParenFrame{
				kind:         pk,
				isTypeFn:     isTypeFn,
				expectParam:  pk == l1ParenUnitIn || pk == l1ParenFnParams,
				braceDepth:   len(braceStack),
				bracketDepth: curBracketDepth(),
			})
			if len(braceStack) > 0 {
				braceStack[len(braceStack)-1].parenDepth++
			}
			continue
		case ")":
			if len(parenStack) > 0 {
				top := parenStack[len(parenStack)-1]
				parenStack = parenStack[:len(parenStack)-1]
				if top.kind == l1ParenFnParams {
					justClosedFnParams = true
					justClosedValueFnParams = !top.isTypeFn
				}
			}
			if len(braceStack) > 0 && braceStack[len(braceStack)-1].parenDepth > 0 {
				braceStack[len(braceStack)-1].parenDepth--
			}
			for len(fnHeadStack) > 0 && curParenDepth() < fnHeadStack[len(fnHeadStack)-1].parenDepth {
				fnHeadStack = fnHeadStack[:len(fnHeadStack)-1]
			}
			continue
		case "[":
			totalBracketDepth++
			if len(braceStack) > 0 {
				braceStack[len(braceStack)-1].bracketDepth++
			} else {
				topLevelBracketDepth++
			}
			continue
		case "]":
			if totalBracketDepth > 0 {
				totalBracketDepth--
			}
			if len(braceStack) > 0 && braceStack[len(braceStack)-1].bracketDepth > 0 {
				braceStack[len(braceStack)-1].bracketDepth--
			} else if len(braceStack) == 0 && topLevelBracketDepth > 0 {
				topLevelBracketDepth--
			}
			for len(fnHeadStack) > 0 && curBracketDepth() < fnHeadStack[len(fnHeadStack)-1].bracketDepth {
				fnHeadStack = fnHeadStack[:len(fnHeadStack)-1]
			}
			continue
		case "{":
			if tok.kind == l1FStrExprStart {
				continue
			}

			// 1. 判断是否命中值闭包 fn(...) -> RetType { body } 的函数体起始（须排除返回类型中的 rec { ... }）
			matchedFnBody := false
			var fnBodyParams []string
			if len(fnHeadStack) > 0 {
				top := fnHeadStack[len(fnHeadStack)-1]
				if len(braceStack) == top.braceDepth && curParenDepth() == top.parenDepth && curBracketDepth() == top.bracketDepth && prev != "rec" {
					matchedFnBody = true
					fnBodyParams = top.params
					fnHeadStack = fnHeadStack[:len(fnHeadStack)-1]
				}
			}

			// 2. 判断是否为单元头最终落地到单元体（必须不在圆括号/方括号内，且排除 out rec { ... } 中的记录类型花括号）
			isUnitBodyBrace := inUnitHeader && len(braceStack) == 0 && len(parenStack) == 0 && totalBracketDepth == 0 &&
				!(inUnitOutType && prev == "rec")

			var bk l1BraceKind
			var injectForVar string
			if unitKind == "type" {
				bk = l1BraceTypeDecl
				if isUnitBodyBrace {
					inUnitHeader = false
				}
			} else if matchedFnBody {
				bk = l1BraceCode
				if isUnitBodyBrace {
					inUnitHeader = false
					inUnitOutType = false
				}
			} else if (inUnitOutType || inActiveFnRetType() || inParamNameOrTypePos() || inLetTypeAnn) && prev == "rec" {
				bk = l1BraceTypeDecl
			} else if isUnitBodyBrace {
				inUnitHeader = false
				inUnitOutType = false
				bk = l1BraceCode
			} else {
				bk = classifyLBrace(
					toks, i,
					ctrlHeadKind, ctrlHeadBrace, ctrlHeadParen, ctrlHeadBracket,
					len(braceStack), curParenDepth(), curBracketDepth(),
				)
				if ctrlHeadKind != "" && len(braceStack) == ctrlHeadBrace && curParenDepth() == ctrlHeadParen && curBracketDepth() == ctrlHeadBracket {
					if ctrlHeadKind == "for" {
						injectForVar = pendingForVar
					}
					ctrlHeadKind = ""
					pendingForVar = ""
				}
			}

			braceStack = append(braceStack, l1BraceFrame{kind: bk})
			if bk == l1BraceCode || bk == l1BraceMatch {
				pushScope()
				if matchedFnBody {
					for _, pn := range fnBodyParams {
						defineLocal(pn)
					}
				}
				if injectForVar != "" {
					defineLocal(injectForVar)
				}
			}
			continue
		case "}":
			if tok.kind == l1FStrExprEnd {
				continue
			}
			if len(braceStack) > 0 {
				top := braceStack[len(braceStack)-1]
				braceStack = braceStack[:len(braceStack)-1]
				if top.kind == l1BraceCode || top.kind == l1BraceMatch {
					popScope()
				}
			}
			if inLetTypeAnn && len(braceStack) < letTypeAnnBrace {
				inLetTypeAnn = false
			}
			for len(fnHeadStack) > 0 && len(braceStack) < fnHeadStack[len(fnHeadStack)-1].braceDepth {
				fnHeadStack = fnHeadStack[:len(fnHeadStack)-1]
			}
			continue
		}

		// 在 in (...) / fn(...) 内部追踪参数名与默认值分隔
		if len(parenStack) > 0 {
			top := &parenStack[len(parenStack)-1]
			if (top.kind == l1ParenUnitIn || top.kind == l1ParenFnParams) &&
				len(braceStack) == top.braceDepth && curBracketDepth() == top.bracketDepth {
				if tok.text == "," {
					top.inDefault = false
					top.expectParam = true
				} else if tok.text == "=" {
					top.inDefault = true
					top.expectParam = false
				} else if top.expectParam && tok.kind == l1Ident && tok.text != "mut" && next == ":" {
					if top.kind == l1ParenFnParams {
						if !top.isTypeFn && len(fnHeadStack) > 0 {
							fnIdx := len(fnHeadStack) - 1
							fnHeadStack[fnIdx].params = append(fnHeadStack[fnIdx].params, tok.text)
						}
					} else {
						defineLocal(tok.text)
					}
					top.expectParam = false
				}
			}
		}

		// 记录 let 变量声明进当前作用域；for 循环变量暂存至其块作用域入栈时再注入，严防泄漏至外层
		if tok.kind == l1Ident && tok.text != "mut" {
			if prev == "let" || (prev == "mut" && i >= 2 && toks[i-2].text == "let") {
				defineLocal(tok.text)
			} else if prev == "for" && ctrlHeadKind == "for" {
				pendingForVar = tok.text
			}
		}
		if tok.text == ":" && curBraceKind() == l1BraceCode && curParenDepth() == 0 && curBracketDepth() == 0 {
			// 检测 let [mut] x: <Type> = ... 或 const/var x: <Type> = ...
			isDeclColon := false
			if i >= 2 && (toks[i-2].text == "let" || toks[i-2].text == "const" || toks[i-2].text == "var") {
				isDeclColon = true
			} else if i >= 3 && toks[i-2].text == "mut" && toks[i-3].text == "let" {
				isDeclColon = true
			}
			if isDeclColon {
				inLetTypeAnn = true
				letTypeAnnBrace = len(braceStack)
				letTypeAnnParen = curParenDepth()
				letTypeAnnBracket = curBracketDepth()
			}
		} else if inLetTypeAnn && len(braceStack) == letTypeAnnBrace && curParenDepth() == letTypeAnnParen && curBracketDepth() == letTypeAnnBracket {
			if tok.text == "=" || (i > 0 && tok.line > toks[i-1].line) {
				inLetTypeAnn = false
			}
		}

		// 跟踪控制流头部关键字与 fn 闭包/函数类型
		if tok.kind == l1Ident {
			switch tok.text {
			case "if", "while", "for", "match", "else":
				if prev != "." && next != ":" {
					ctrlHeadKind = tok.text
					ctrlHeadBrace = len(braceStack)
					ctrlHeadParen = curParenDepth()
					ctrlHeadBracket = curBracketDepth()
					if tok.text == "for" {
						pendingForVar = ""
					}
				}
			case "fn":
				if prev != "." && next != ":" {
					isTypeFn := inTypePos()
					awaitFnParen = true
					awaitFnIsType = isTypeFn
					fnTypeBracketDepth = 0
					if !isTypeFn {
						fnHeadStack = append(fnHeadStack, l1FnHead{
							braceDepth:   len(braceStack),
							parenDepth:   curParenDepth(),
							bracketDepth: curBracketDepth(),
						})
					}
				}
			}
		}

		// ---------- 规则 1.2a: === -> ==, !== -> != ----------
		if tok.text == "===" {
			edits = append(edits, byteEdit{start: tok.start, end: tok.end, repl: "=="})
			continue
		}
		if tok.text == "!==" {
			edits = append(edits, byteEdit{start: tok.start, end: tok.end, repl: "!="})
			continue
		}

		// ---------- 规则 1.2b: elseif / elif -> else if ----------
		if tok.kind == l1Ident && (tok.text == "elseif" || tok.text == "elif") {
			if prev == "}" && !isBound(tok.text) && next != ":" && next != "." && next != "=" {
				edits = append(edits, byteEdit{start: tok.start, end: tok.end, repl: "else if"})
				ctrlHeadKind = "if"
				ctrlHeadBrace = len(braceStack)
				ctrlHeadParen = curParenDepth()
				ctrlHeadBracket = curBracketDepth()
			}
			continue
		}

		// ---------- 规则 1.2c: 语句位置 return -> ret ----------
		if tok.kind == l1Ident && tok.text == "return" {
			if !isBound("return") &&
				prev != "." && prev != "let" && prev != "mut" && prev != "for" &&
				next != ":" && next != "=" && next != "." &&
				curBraceKind() != l1BraceTypeDecl && curBraceKind() != l1BraceDataLit &&
				!inTypePos() {
				atStmtPos := prev == "{" || prev == "=>" || prev == "->" || prev == "??" || prev == ";" ||
					(i > 0 && tok.line > toks[i-1].line && curBraceKind() == l1BraceCode && curParenDepth() == 0 && curBracketDepth() == 0)
				if atStmtPos {
					edits = append(edits, byteEdit{start: tok.start, end: tok.end, repl: "ret"})
				}
			}
			continue
		}

		// ---------- 规则 1.2d: 语句开头 const x / var x -> let x / let mut x ----------
		if tok.kind == l1Ident && (tok.text == "const" || tok.text == "var") {
			if curBraceKind() == l1BraceCode && curParenDepth() == 0 && curBracketDepth() == 0 &&
				(prev == "{" || prev == ";" || (i > 0 && tok.line > toks[i-1].line)) &&
				i+2 < len(toks) && toks[i+1].kind == l1Ident && toks[i+1].line == tok.line &&
				!token.IsKeyword(token.LookupIdent(toks[i+1].text)) &&
				hasDeclAssignAhead(toks, i+1) {
				if tok.text == "const" {
					edits = append(edits, byteEdit{start: tok.start, end: tok.end, repl: "let"})
				} else {
					edits = append(edits, byteEdit{start: tok.start, end: tok.end, repl: "let mut"})
				}
				defineLocal(toks[i+1].text)
			}
			continue
		}

		// ---------- 规则 1.2e: 独立值位置 True/False/None/null/nil ----------
		if tok.kind == l1Ident {
			if repl, ok := valueDialectMap[tok.text]; ok {
				sameLineCallParen := next == "(" && i+1 < len(toks) && toks[i+1].line == tok.line
				if !isBound(tok.text) &&
					!inTypePos() &&
					prev != "." && prev != "let" && prev != "mut" && prev != "for" &&
					prev != "type" && prev != "sealed" && prev != "data" && prev != "pack" &&
					prev != "bridge" && prev != "app" && prev != "test" && prev != "out" &&
					next != ":" && next != "." && !sameLineCallParen && next != "=" {
					edits = append(edits, byteEdit{start: tok.start, end: tok.end, repl: repl})
				}
				continue
			}
		}

		// ---------- 规则 1.5: 简单局部复合赋值 <ident> += / -= / *= / /= <rhs> ----------
		if tok.kind == l1Op && (tok.text == "+=" || tok.text == "-=" || tok.text == "*=" || tok.text == "/=") {
			if curBraceKind() == l1BraceCode && curParenDepth() == 0 && curBracketDepth() == 0 &&
				i >= 1 && toks[i-1].kind == l1Ident && !token.IsKeyword(token.LookupIdent(toks[i-1].text)) &&
				toks[i-1].line == tok.line {
				lhs := toks[i-1]
				lhsAtStmtStart := i == 1 || toks[i-2].text == "{" || toks[i-2].text == ";" || lhs.line > toks[i-2].line
				if lhsAtStmtStart {
					rhsEnd := findCompoundRhsEnd(toks, i+1)
					if rhsEnd >= i+1 {
						binOp := tok.text[:1]
						edits = append(edits, byteEdit{
							start: tok.start,
							end:   tok.end,
							repl:  "= " + lhs.text + " " + binOp + " (",
						})
						edits = append(edits, byteEdit{
							start: toks[rhsEnd].end,
							end:   toks[rhsEnd].end,
							repl:  ")",
						})
					}
				}
			}
			continue
		}
	}

	if len(edits) == 0 {
		return src, false
	}
	return applyByteEdits(src, edits), true
}

func classifyLBrace(
	toks []l1Tok, i int,
	ctrlHeadKind string, ctrlHeadBrace, ctrlHeadParen, ctrlHeadBracket int,
	curBrace, curParen, curBracket int,
) l1BraceKind {
	prev := ""
	if i > 0 {
		prev = toks[i-1].text
	}
	if prev == "defaults" || prev == "enum" {
		return l1BraceTypeDecl
	}
	if prev == "rec" || prev == "list" || prev == "map" {
		return l1BraceDataLit
	}
	if ctrlHeadKind != "" && curBrace == ctrlHeadBrace && curParen == ctrlHeadParen && curBracket == ctrlHeadBracket {
		if ctrlHeadKind == "match" {
			return l1BraceMatch
		}
		return l1BraceCode
	}
	if prev == "]" {
		return l1BraceDataLit
	}
	// area.Type { ... } 或 .Variant { ... }
	if i >= 2 && toks[i-1].kind == l1Ident && toks[i-2].text == "." {
		return l1BraceDataLit
	}
	return l1BraceCode
}

// hasDeclAssignAhead 校验 const/var 后的声明满足 <ident> = ... 或 <ident>: <Type> = ...
func hasDeclAssignAhead(toks []l1Tok, identIdx int) bool {
	if identIdx+1 >= len(toks) {
		return false
	}
	if toks[identIdx+1].text == "=" {
		return true
	}
	if toks[identIdx+1].text != ":" {
		return false
	}
	line := toks[identIdx].line
	depth := 0
	for j := identIdx + 2; j < len(toks); j++ {
		t := toks[j]
		if depth == 0 && t.line > line {
			return false
		}
		switch t.text {
		case "(", "[", "{":
			depth++
		case ")", "]", "}":
			if depth == 0 {
				return false
			}
			depth--
		case "=":
			if depth == 0 {
				return true
			}
		}
	}
	return false
}

// findCompoundRhsEnd 查找 <ident> += <rhs> 右侧完整表达式的最后一个 token 下标。
func findCompoundRhsEnd(toks []l1Tok, start int) int {
	if start >= len(toks) {
		return -1
	}
	if toks[start].text == "}" || toks[start].text == ";" || toks[start].text == ")" || toks[start].text == "]" {
		return -1
	}
	depth := 0
	last := -1
	for j := start; j < len(toks); j++ {
		t := toks[j]
		if depth == 0 && last >= start {
			prev := toks[last]
			if t.text == "}" || t.text == ";" || t.text == ")" || t.text == "]" || t.text == "," {
				break
			}
			if t.line > prev.line {
				// 仅在上一行以二元/前缀运算符结尾，或新行以 |> / else 开头时延续表达式
				if !isTrailingContinueOp(prev.text) && t.text != "|>" && t.text != "else" {
					break
				}
			}
		}
		switch t.text {
		case "(", "[", "{":
			if t.kind != l1FStrExprStart {
				depth++
			}
		case ")", "]", "}":
			if t.kind != l1FStrExprEnd {
				if depth == 0 {
					return last
				}
				depth--
			}
		}
		last = j
	}
	if depth != 0 {
		return -1
	}
	return last
}

func isTrailingContinueOp(op string) bool {
	switch op {
	case "+", "-", "*", "/", "%", "==", "!=", "===", "!==", "<", "<=", ">", ">=", "&&", "||", "??", "|>", "!":
		return true
	}
	return false
}

func applyByteEdits(src string, edits []byteEdit) string {
	// 稳定按 start 降序排列；同一位置时后出现的插在后面（反向应用需先应用较大索引）
	type indexedEdit struct {
		idx int
		e   byteEdit
	}
	list := make([]indexedEdit, len(edits))
	for i, e := range edits {
		list[i] = indexedEdit{idx: i, e: e}
	}
	sort.Slice(list, func(i, j int) bool {
		if list[i].e.start != list[j].e.start {
			return list[i].e.start > list[j].e.start
		}
		if list[i].e.end != list[j].e.end {
			return list[i].e.end > list[j].e.end
		}
		return list[i].idx > list[j].idx
	})
	out := src
	for _, it := range list {
		e := it.e
		if e.start < 0 || e.end > len(out) || e.start > e.end {
			continue
		}
		out = out[:e.start] + e.repl + out[e.end:]
	}
	return out
}
