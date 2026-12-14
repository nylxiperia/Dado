package token

import "fmt"

type Kind string

const (
	ILLEGAL Kind = "ILLEGAL"
	EOF     Kind = "EOF"

	IDENT           Kind = "IDENT"
	INT             Kind = "INT"
	FLOAT           Kind = "FLOAT"
	STRING          Kind = "STRING"
	FSTR_START      Kind = "FSTR_START"
	FSTR_TEXT       Kind = "FSTR_TEXT"
	FSTR_EXPR_START Kind = "FSTR_EXPR_START"
	FSTR_EXPR_END   Kind = "FSTR_EXPR_END"
	FSTR_END        Kind = "FSTR_END"

	// 宪法 5.1 精简 27 核心关键字
	PACK     Kind = "pack"
	TYPE     Kind = "type"
	SEALED   Kind = "sealed"
	DATA     Kind = "data"
	BRIDGE   Kind = "bridge"
	APP      Kind = "app"
	TEST     Kind = "test"
	ENUM     Kind = "enum"
	REC      Kind = "rec"
	DEFAULTS Kind = "defaults"
	IN       Kind = "in"
	OUT      Kind = "out"
	LET      Kind = "let"
	MUT      Kind = "mut"
	IF       Kind = "if"
	ELSE     Kind = "else"
	MATCH    Kind = "match"
	FOR      Kind = "for"
	WHILE    Kind = "while"
	BREAK    Kind = "break"
	CONTINUE Kind = "continue"
	RET      Kind = "ret"
	OK       Kind = "ok"
	ERR      Kind = "err"
	SOME     Kind = "some"
	NONE     Kind = "none"
	FN       Kind = "fn"

	// 布尔值字面量
	TRUE  Kind = "true"
	FALSE Kind = "false"

	// 运算符与分隔符
	PLUS     Kind = "+"
	MINUS    Kind = "-"
	STAR     Kind = "*"
	SLASH    Kind = "/"
	PERCENT  Kind = "%"
	ASSIGN   Kind = "="
	EQ       Kind = "=="
	NE       Kind = "!="
	LT       Kind = "<"
	LE       Kind = "<="
	GT       Kind = ">"
	GE       Kind = ">="
	AND      Kind = "&&"
	OR       Kind = "||"
	BANG     Kind = "!"
	QUESTION Kind = "?"
	COALESCE Kind = "??"
	PIPE     Kind = "|>"
	ARROW    Kind = "->"
	FATARROW Kind = "=>"

	LPAREN   Kind = "("
	RPAREN   Kind = ")"
	LBRACE   Kind = "{"
	RBRACE   Kind = "}"
	LBRACKET Kind = "["
	RBRACKET Kind = "]"
	COMMA    Kind = ","
	COLON    Kind = ":"
	DOT      Kind = "."
)

var keywords = map[string]Kind{
	"pack":     PACK,
	"type":     TYPE,
	"sealed":   SEALED,
	"data":     DATA,
	"bridge":   BRIDGE,
	"app":      APP,
	"test":     TEST,
	"enum":     ENUM,
	"rec":      REC,
	"defaults": DEFAULTS,
	"in":       IN,
	"out":      OUT,
	"let":      LET,
	"mut":      MUT,
	"if":       IF,
	"else":     ELSE,
	"match":    MATCH,
	"for":      FOR,
	"while":    WHILE,
	"break":    BREAK,
	"continue": CONTINUE,
	"ret":      RET,
	"ok":       OK,
	"err":      ERR,
	"some":     SOME,
	"none":     NONE,
	"fn":       FN,
	"true":     TRUE,
	"false":    FALSE,
}

func LookupIdent(s string) Kind {
	if k, ok := keywords[s]; ok {
		return k
	}
	return IDENT
}

// IsKeyword 判断 token.Kind 是否为 Dado 保留关键字（含 27 核心关键字与 true/false）
func IsKeyword(k Kind) bool {
	_, ok := keywords[string(k)]
	return ok
}

type Span struct {
	File   string
	Line   int
	Col    int
	EndCol int
}

func (s Span) String() string {
	if s.File == "" {
		return fmt.Sprintf("%d:%d", s.Line, s.Col)
	}
	return fmt.Sprintf("%s:%d:%d", s.File, s.Line, s.Col)
}

type Token struct {
	Kind    Kind
	Literal string
	Span    Span
}

// Comment 记录词法器在 CollectComments 模式下收集到的 // 注释（次中层规范 4.1）
type Comment struct {
	Text      string // 含 "//" 前缀，不含末尾 \r/\n
	Span      Span
	StartByte int
	EndByte   int
	Inline    bool // true 表示该注释与前一个非注释 token 位于同一行（行尾注释）
}
