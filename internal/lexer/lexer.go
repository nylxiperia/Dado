package lexer

import (
	"dado/internal/token"
	"fmt"
	"strings"
	"unicode"
	"unicode/utf8"
)

type fstrFrame struct {
	inExpr     bool // false=文本段，true=插值表达式 {...}
	braceDepth int  // {...} 内部嵌套的普通花括号层数
	startLine  int
	startCol   int
}

type Lexer struct {
	file            string
	src             string
	pos             int
	line            int
	col             int
	errors          []string
	fstrStack       []fstrFrame
	CollectComments bool
	comments        []token.Comment
	lastTokenLine   int
}

func New(file, src string) *Lexer {
	return NewWithOptions(file, src, false)
}

func NewWithOptions(file, src string, collectComments bool) *Lexer {
	src = strings.TrimPrefix(src, "\uFEFF")
	return &Lexer{
		file:            file,
		src:             src,
		line:            1,
		col:             1,
		CollectComments: collectComments,
	}
}

func (l *Lexer) Comments() []token.Comment {
	return l.comments
}

func (l *Lexer) Errors() []string {
	return l.errors
}

func (l *Lexer) Tokenize() []token.Token {
	var toks []token.Token
	for {
		tok := l.nextToken()
		if tok.Kind != token.EOF {
			l.lastTokenLine = tok.Span.Line
		}
		toks = append(toks, tok)
		if tok.Kind == token.EOF {
			break
		}
	}
	return toks
}

func (l *Lexer) peek() byte {
	if l.pos >= len(l.src) {
		return 0
	}
	return l.src[l.pos]
}

func (l *Lexer) peekNext() byte {
	if l.pos+1 >= len(l.src) {
		return 0
	}
	return l.src[l.pos+1]
}

func (l *Lexer) advance() byte {
	ch := l.src[l.pos]
	l.pos++
	if ch == '\n' {
		l.line++
		l.col = 1
	} else {
		l.col++
	}
	return ch
}

func (l *Lexer) skipWhitespaceAndComments() {
	for l.pos < len(l.src) {
		ch := l.peek()
		if ch == ' ' || ch == '\t' {
			l.advance()
			continue
		}
		if ch == '\r' || ch == '\n' {
			if len(l.fstrStack) > 0 {
				l.errors = append(l.errors, fmt.Sprintf("%s:%d:%d: [INVALID_FSTRING] 插值字符串仅支持单行，禁止裸换行", l.file, l.line, l.col))
				l.fstrStack = nil
			}
			l.advance()
			continue
		}
		if ch == '/' && l.peekNext() == '/' {
			if len(l.fstrStack) > 0 {
				l.errors = append(l.errors, fmt.Sprintf("%s:%d:%d: [INVALID_FSTRING] 插值字符串内禁止 // 注释", l.file, l.line, l.col))
				l.fstrStack = nil
			}
			cStartLine, cStartCol, cStartPos := l.line, l.col, l.pos
			for l.pos < len(l.src) && l.peek() != '\n' {
				l.advance()
			}
			if l.CollectComments {
				cEndPos := l.pos
				raw := l.src[cStartPos:cEndPos]
				trimmed := strings.TrimRight(raw, "\r")
				cEndPos = cStartPos + len(trimmed)
				l.comments = append(l.comments, token.Comment{
					Text: trimmed,
					Span: token.Span{
						File:   l.file,
						Line:   cStartLine,
						Col:    cStartCol,
						EndCol: cStartCol + utf8.RuneCountInString(trimmed),
					},
					StartByte: cStartPos,
					EndByte:   cEndPos,
					Inline:    l.lastTokenLine == cStartLine,
				})
			}
			continue
		}
		break
	}
}

func (l *Lexer) nextToken() token.Token {
	if len(l.fstrStack) > 0 && !l.fstrStack[len(l.fstrStack)-1].inExpr {
		return l.readFStrSegment()
	}
	l.skipWhitespaceAndComments()
	startLine, startCol := l.line, l.col
	if l.pos >= len(l.src) {
		if len(l.fstrStack) > 0 {
			top := l.fstrStack[len(l.fstrStack)-1]
			l.errors = append(l.errors, fmt.Sprintf("%s:%d:%d: [INVALID_FSTRING] 插值字符串未闭合", l.file, top.startLine, top.startCol))
			l.fstrStack = nil
		}
		return token.Token{
			Kind: token.EOF,
			Span: token.Span{File: l.file, Line: startLine, Col: startCol, EndCol: startCol},
		}
	}

	ch := l.peek()
	makeTok := func(k token.Kind, lit string) token.Token {
		return token.Token{
			Kind:    k,
			Literal: lit,
			Span:    token.Span{File: l.file, Line: startLine, Col: startCol, EndCol: l.col},
		}
	}

	// 双字符运算符
	next := l.peekNext()
	switch {
	case ch == '=' && next == '=':
		l.advance()
		l.advance()
		return makeTok(token.EQ, "==")
	case ch == '!' && next == '=':
		l.advance()
		l.advance()
		return makeTok(token.NE, "!=")
	case ch == '<' && next == '=':
		l.advance()
		l.advance()
		return makeTok(token.LE, "<=")
	case ch == '>' && next == '=':
		l.advance()
		l.advance()
		return makeTok(token.GE, ">=")
	case ch == '&' && next == '&':
		l.advance()
		l.advance()
		return makeTok(token.AND, "&&")
	case ch == '|' && next == '|':
		l.advance()
		l.advance()
		return makeTok(token.OR, "||")
	case ch == '|' && next == '>':
		l.advance()
		l.advance()
		return makeTok(token.PIPE, "|>")
	case ch == '?' && next == '?':
		l.advance()
		l.advance()
		return makeTok(token.COALESCE, "??")
	case ch == '-' && next == '>':
		l.advance()
		l.advance()
		return makeTok(token.ARROW, "->")
	case ch == '=' && next == '>':
		l.advance()
		l.advance()
		return makeTok(token.FATARROW, "=>")
	case ch == 'f' && next == '"':
		l.advance()
		l.advance()
		l.fstrStack = append(l.fstrStack, fstrFrame{
			inExpr:    false,
			startLine: startLine,
			startCol:  startCol,
		})
		return makeTok(token.FSTR_START, `f"`)
	}

	// 单字符运算符与分隔符
	switch ch {
	case '+':
		l.advance()
		return makeTok(token.PLUS, "+")
	case '-':
		l.advance()
		return makeTok(token.MINUS, "-")
	case '*':
		l.advance()
		return makeTok(token.STAR, "*")
	case '/':
		l.advance()
		return makeTok(token.SLASH, "/")
	case '%':
		l.advance()
		return makeTok(token.PERCENT, "%")
	case '=':
		l.advance()
		return makeTok(token.ASSIGN, "=")
	case '<':
		l.advance()
		return makeTok(token.LT, "<")
	case '>':
		l.advance()
		return makeTok(token.GT, ">")
	case '!':
		l.advance()
		return makeTok(token.BANG, "!")
	case '?':
		l.advance()
		return makeTok(token.QUESTION, "?")
	case '(':
		l.advance()
		return makeTok(token.LPAREN, "(")
	case ')':
		l.advance()
		return makeTok(token.RPAREN, ")")
	case '{':
		l.advance()
		if len(l.fstrStack) > 0 {
			l.fstrStack[len(l.fstrStack)-1].braceDepth++
		}
		return makeTok(token.LBRACE, "{")
	case '}':
		l.advance()
		if len(l.fstrStack) > 0 {
			top := &l.fstrStack[len(l.fstrStack)-1]
			if top.braceDepth > 0 {
				top.braceDepth--
				return makeTok(token.RBRACE, "}")
			}
			top.inExpr = false
			return makeTok(token.FSTR_EXPR_END, "}")
		}
		return makeTok(token.RBRACE, "}")
	case '[':
		l.advance()
		return makeTok(token.LBRACKET, "[")
	case ']':
		l.advance()
		return makeTok(token.RBRACKET, "]")
	case ',':
		l.advance()
		return makeTok(token.COMMA, ",")
	case ':':
		l.advance()
		return makeTok(token.COLON, ":")
	case '.':
		l.advance()
		return makeTok(token.DOT, ".")
	case '"':
		return l.readString(startLine, startCol)
	}

	if ch >= '0' && ch <= '9' {
		return l.readNumber(startLine, startCol)
	}

	r, _ := utf8.DecodeRuneInString(l.src[l.pos:])
	if r == '_' || unicode.IsLetter(r) {
		return l.readIdent(startLine, startCol)
	}

	l.advance()
	l.errors = append(l.errors, fmt.Sprintf("%s:%d:%d: 非法字符 %q", l.file, startLine, startCol, ch))
	return makeTok(token.ILLEGAL, string(ch))
}

func (l *Lexer) readString(startLine, startCol int) token.Token {
	l.advance() // consume opening '"'
	var sb strings.Builder
	for l.pos < len(l.src) {
		ch := l.peek()
		if ch == '"' {
			l.advance()
			return token.Token{
				Kind:    token.STRING,
				Literal: sb.String(),
				Span:    token.Span{File: l.file, Line: startLine, Col: startCol, EndCol: l.col},
			}
		}
		if ch == '\n' || (ch == '\r' && len(l.fstrStack) > 0) {
			l.errors = append(l.errors, fmt.Sprintf("%s:%d:%d: 字符串字面量未闭合", l.file, startLine, startCol))
			if len(l.fstrStack) > 0 {
				l.errors = append(l.errors, fmt.Sprintf("%s:%d:%d: [INVALID_FSTRING] 插值字符串未闭合", l.file, l.fstrStack[0].startLine, l.fstrStack[0].startCol))
				l.fstrStack = nil
			}
			return token.Token{
				Kind:    token.ILLEGAL,
				Literal: sb.String(),
				Span:    token.Span{File: l.file, Line: startLine, Col: startCol, EndCol: l.col},
			}
		}
		if ch == '\\' {
			l.advance()
			if l.pos >= len(l.src) {
				break
			}
			esc := l.advance()
			switch esc {
			case 'n':
				sb.WriteByte('\n')
			case 'r':
				sb.WriteByte('\r')
			case 't':
				sb.WriteByte('\t')
			case '"':
				sb.WriteByte('"')
			case '\\':
				sb.WriteByte('\\')
			default:
				l.errors = append(l.errors, fmt.Sprintf("%s:%d:%d: 未知转义符 \\%c", l.file, l.line, l.col, esc))
				sb.WriteByte(esc)
			}
			continue
		}
		r, size := utf8.DecodeRuneInString(l.src[l.pos:])
		sb.WriteRune(r)
		l.pos += size
		l.col++
	}
	l.errors = append(l.errors, fmt.Sprintf("%s:%d:%d: 字符串字面量未闭合", l.file, startLine, startCol))
	if len(l.fstrStack) > 0 {
		l.errors = append(l.errors, fmt.Sprintf("%s:%d:%d: [INVALID_FSTRING] 插值字符串未闭合", l.file, l.fstrStack[0].startLine, l.fstrStack[0].startCol))
		l.fstrStack = nil
	}
	return token.Token{
		Kind:    token.ILLEGAL,
		Literal: sb.String(),
		Span:    token.Span{File: l.file, Line: startLine, Col: startCol, EndCol: l.col},
	}
}

func (l *Lexer) readFStrSegment() token.Token {
	startLine, startCol := l.line, l.col
	top := &l.fstrStack[len(l.fstrStack)-1]
	if l.pos >= len(l.src) {
		l.errors = append(l.errors, fmt.Sprintf("%s:%d:%d: [INVALID_FSTRING] 插值字符串未闭合", l.file, top.startLine, top.startCol))
		l.fstrStack = nil
		return token.Token{
			Kind: token.FSTR_END,
			Span: token.Span{File: l.file, Line: startLine, Col: startCol, EndCol: l.col},
		}
	}
	ch := l.peek()
	if ch == '"' {
		l.advance()
		l.fstrStack = l.fstrStack[:len(l.fstrStack)-1]
		return token.Token{
			Kind:    token.FSTR_END,
			Literal: `"`,
			Span:    token.Span{File: l.file, Line: startLine, Col: startCol, EndCol: l.col},
		}
	}
	if ch == '{' && l.peekNext() != '{' {
		l.advance()
		top.inExpr = true
		top.braceDepth = 0
		return token.Token{
			Kind:    token.FSTR_EXPR_START,
			Literal: "{",
			Span:    token.Span{File: l.file, Line: startLine, Col: startCol, EndCol: l.col},
		}
	}

	var sb strings.Builder
	for l.pos < len(l.src) {
		c := l.peek()
		if c == '"' {
			break
		}
		if c == '{' {
			if l.peekNext() == '{' {
				l.advance()
				l.advance()
				sb.WriteByte('{')
				continue
			}
			break
		}
		if c == '}' {
			if l.peekNext() == '}' {
				l.advance()
				l.advance()
				sb.WriteByte('}')
				continue
			}
			errLine, errCol := l.line, l.col
			l.advance()
			l.errors = append(l.errors, fmt.Sprintf("%s:%d:%d: [INVALID_FSTRING] 插值字符串中孤立的 '}' 必须转义为 '}}'", l.file, errLine, errCol))
			sb.WriteByte('}')
			continue
		}
		if c == '\n' || c == '\r' {
			l.errors = append(l.errors, fmt.Sprintf("%s:%d:%d: [INVALID_FSTRING] 插值字符串仅支持单行，禁止裸换行", l.file, l.line, l.col))
			l.fstrStack = nil
			return token.Token{
				Kind:    token.FSTR_END,
				Literal: sb.String(),
				Span:    token.Span{File: l.file, Line: startLine, Col: startCol, EndCol: l.col},
			}
		}
		if c == '\\' {
			l.advance()
			if l.pos >= len(l.src) {
				break
			}
			if l.peek() == '\n' || l.peek() == '\r' {
				l.errors = append(l.errors, fmt.Sprintf("%s:%d:%d: [INVALID_FSTRING] 插值字符串仅支持单行，禁止裸换行", l.file, l.line, l.col))
				l.fstrStack = nil
				return token.Token{
					Kind:    token.FSTR_END,
					Literal: sb.String(),
					Span:    token.Span{File: l.file, Line: startLine, Col: startCol, EndCol: l.col},
				}
			}
			esc := l.advance()
			switch esc {
			case 'n':
				sb.WriteByte('\n')
			case 'r':
				sb.WriteByte('\r')
			case 't':
				sb.WriteByte('\t')
			case '"':
				sb.WriteByte('"')
			case '\\':
				sb.WriteByte('\\')
			default:
				l.errors = append(l.errors, fmt.Sprintf("%s:%d:%d: 未知转义符 \\%c", l.file, l.line, l.col, esc))
				sb.WriteByte(esc)
			}
			continue
		}
		r, size := utf8.DecodeRuneInString(l.src[l.pos:])
		sb.WriteRune(r)
		l.pos += size
		l.col++
	}
	return token.Token{
		Kind:    token.FSTR_TEXT,
		Literal: sb.String(),
		Span:    token.Span{File: l.file, Line: startLine, Col: startCol, EndCol: l.col},
	}
}

func (l *Lexer) readNumber(startLine, startCol int) token.Token {
	start := l.pos
	isFloat := false
	for l.pos < len(l.src) && l.peek() >= '0' && l.peek() <= '9' {
		l.advance()
	}
	if l.pos < len(l.src) && l.peek() == '.' && l.peekNext() >= '0' && l.peekNext() <= '9' {
		isFloat = true
		l.advance()
		for l.pos < len(l.src) && l.peek() >= '0' && l.peek() <= '9' {
			l.advance()
		}
	}
	if l.pos < len(l.src) && (l.peek() == 'e' || l.peek() == 'E') {
		next := l.peekNext()
		if (next >= '0' && next <= '9') || ((next == '+' || next == '-') && l.pos+2 < len(l.src) && l.src[l.pos+2] >= '0' && l.src[l.pos+2] <= '9') {
			isFloat = true
			l.advance() // e/E
			if l.peek() == '+' || l.peek() == '-' {
				l.advance()
			}
			for l.pos < len(l.src) && l.peek() >= '0' && l.peek() <= '9' {
				l.advance()
			}
		}
	}
	lit := l.src[start:l.pos]
	kind := token.INT
	if isFloat {
		kind = token.FLOAT
	}
	return token.Token{
		Kind:    kind,
		Literal: lit,
		Span:    token.Span{File: l.file, Line: startLine, Col: startCol, EndCol: l.col},
	}
}

func (l *Lexer) readIdent(startLine, startCol int) token.Token {
	start := l.pos
	for l.pos < len(l.src) {
		r, size := utf8.DecodeRuneInString(l.src[l.pos:])
		if r == '_' || unicode.IsLetter(r) || unicode.IsDigit(r) {
			l.pos += size
			l.col++
		} else {
			break
		}
	}
	lit := l.src[start:l.pos]
	return token.Token{
		Kind:    token.LookupIdent(lit),
		Literal: lit,
		Span:    token.Span{File: l.file, Line: startLine, Col: startCol, EndCol: l.col},
	}
}
