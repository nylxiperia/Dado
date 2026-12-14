package parser

import (
	"dado/internal/ast"
	"dado/internal/lexer"
	"dado/internal/token"
	"fmt"
	"math"
	"strconv"
)

type Parser struct {
	toks        []token.Token
	pos         int
	errors      []string
	noBraceCtor bool // 控制流头部禁止裸花括号构造（list/map/rec/Type { ... }）
}

func ParseFile(file, src string) (*ast.Unit, []string) {
	unit, _, errs := parseFileInternal(file, src, false)
	return unit, errs
}

// ParseFileWithComments 在启用词法器 CollectComments 模式下解析文件，返回完整注释列表（供 dado fmt 使用）
func ParseFileWithComments(file, src string) (*ast.Unit, []token.Comment, []string) {
	return parseFileInternal(file, src, true)
}

func parseFileInternal(file, src string, collectComments bool) (*ast.Unit, []token.Comment, []string) {
	l := lexer.NewWithOptions(file, src, collectComments)
	toks := l.Tokenize()
	p := &Parser{toks: toks}
	p.errors = append(p.errors, l.Errors()...)
	unit := p.parseUnit()
	if unit != nil {
		unit.File = file
	}
	return unit, l.Comments(), p.errors
}

func (p *Parser) cur() token.Token {
	if p.pos >= len(p.toks) {
		return p.toks[len(p.toks)-1]
	}
	return p.toks[p.pos]
}

func (p *Parser) prev() token.Token {
	if p.pos == 0 {
		return p.toks[0]
	}
	return p.toks[p.pos-1]
}

func (p *Parser) peek(offset int) token.Token {
	idx := p.pos + offset
	if idx >= len(p.toks) {
		return p.toks[len(p.toks)-1]
	}
	return p.toks[idx]
}

func (p *Parser) advance() token.Token {
	tok := p.cur()
	if p.pos < len(p.toks)-1 {
		p.pos++
	}
	return tok
}

func (p *Parser) match(k token.Kind) bool {
	if p.cur().Kind == k {
		p.advance()
		return true
	}
	return false
}

func (p *Parser) expect(k token.Kind) (token.Token, bool) {
	if p.cur().Kind == k {
		return p.advance(), true
	}
	p.errorf(p.cur().Span, "期望 %q，实际得到 %q (%s)", k, p.cur().Literal, p.cur().Kind)
	return p.cur(), false
}

// expectIdentNoKeyword 期望标识符；若命中保留关键字则仅报 1 条清晰错误、消费该 token 并返回占位标识符继续解析，防止级联解析雪崩（底层规范 3.3）。
func (p *Parser) expectIdentNoKeyword(role string) (token.Token, bool) {
	tok := p.cur()
	if tok.Kind == token.IDENT {
		return p.advance(), true
	}
	if token.IsKeyword(tok.Kind) {
		p.errorf(tok.Span, "关键字 %q 不能用作%s", tok.Literal, role)
		p.advance()
		return token.Token{Kind: token.IDENT, Literal: "__invalid_" + tok.Literal, Span: tok.Span}, true
	}
	p.errorf(tok.Span, "期望%s，实际得到 %q (%s)", role, tok.Literal, tok.Kind)
	return tok, false
}

func (p *Parser) errorf(sp token.Span, format string, args ...any) {
	p.errors = append(p.errors, fmt.Sprintf("%s: 语法错误: %s", sp.String(), fmt.Sprintf(format, args...)))
}

func (p *Parser) errorCodef(sp token.Span, code, format string, args ...any) {
	p.errors = append(p.errors, fmt.Sprintf("%s: [%s] %s", sp.String(), code, fmt.Sprintf(format, args...)))
}

func (p *Parser) sameLine() bool {
	if p.pos == 0 {
		return true
	}
	return p.cur().Span.Line == p.prev().Span.Line
}

// ---------- 顶层 6 类单元解析 ----------

func (p *Parser) parseUnit() *ast.Unit {
	if p.cur().Kind == token.EOF {
		p.errorf(p.cur().Span, "空文件：每个 .dado 文件必须包含一个顶层单元声明")
		return nil
	}

	startSpan := p.cur().Span
	sealed := false
	if p.cur().Kind == token.SEALED {
		sealed = true
		p.advance()
		if p.cur().Kind != token.TYPE {
			p.errorf(p.cur().Span, "sealed 仅可用于 type 声明（sealed type）")
			return nil
		}
	}

	var kind ast.UnitKind
	switch p.cur().Kind {
	case token.TYPE:
		kind = ast.UnitType
	case token.DATA:
		kind = ast.UnitData
	case token.PACK:
		kind = ast.UnitPack
	case token.BRIDGE:
		kind = ast.UnitBridge
	case token.APP:
		kind = ast.UnitApp
	case token.TEST:
		kind = ast.UnitTest
	default:
		p.errorf(p.cur().Span, "顶层声明必须为 type / sealed type / data / pack / bridge / app / test，实际得到 %q", p.cur().Literal)
		return nil
	}
	p.advance()

	areaTok, ok := p.expect(token.IDENT)
	if !ok {
		return nil
	}
	if _, ok := p.expect(token.DOT); !ok {
		return nil
	}
	var nameTok token.Token
	if p.cur().Kind == token.IDENT || p.cur().Kind == token.TRUE || p.cur().Kind == token.FALSE {
		nameTok = p.advance()
	} else {
		var ok bool
		nameTok, ok = p.expect(token.IDENT)
		if !ok {
			return nil
		}
	}

	// 可选泛型参数列表 [T, U]（支持 type / data / pack / bridge）
	var typeParams []string
	if p.cur().Kind == token.LBRACKET && p.sameLine() {
		if kind == ast.UnitApp || kind == ast.UnitTest {
			p.errorCodef(p.cur().Span, "GENERIC_NOT_ALLOWED", "%s 单元不支持声明泛型参数", kind)
		}
		typeParams = p.parseTypeParamList()
	}

	docTok, ok := p.expect(token.STRING)
	if !ok {
		return nil
	}

	unit := &ast.Unit{
		Kind:       kind,
		Sealed:     sealed,
		Area:       areaTok.Literal,
		Name:       nameTok.Literal,
		TypeParams: typeParams,
		Doc:        docTok.Literal,
		Span:       startSpan,
	}

	switch kind {
	case ast.UnitType:
		unit.TypeDef = p.parseTypeDef()
		if p.cur().Kind == token.DEFAULTS {
			unit.DefaultsSpan = p.cur().Span
			unit.Defaults = p.parseDefaultsBlock()
			unit.DefaultsEndSpan = p.prev().Span
		}
	case ast.UnitData:
		unit.DataExpr = p.parseExpr()
	case ast.UnitPack, ast.UnitBridge, ast.UnitApp:
		unit.InSpan = p.cur().Span
		unit.Params = p.parseInClause()
		unit.InEndSpan = p.prev().Span
		unit.OutSpan = p.cur().Span
		unit.ReturnType = p.parseOutClause()
		if kind == ast.UnitBridge {
			if p.cur().Kind == token.LBRACE {
				p.errorf(p.cur().Span, "bridge 桥接包仅声明封面契约，不能包含 Dado 逻辑体")
			}
		} else {
			unit.Body = p.parseBlock()
		}
	case ast.UnitTest:
		unit.Body = p.parseBlock()
	}
	unit.EndSpan = p.prev().Span

	if p.cur().Kind != token.EOF {
		p.errorf(p.cur().Span, "一包一文件约束：单元结束后出现多余标记 %q", p.cur().Literal)
	}
	return unit
}

func (p *Parser) parseTypeParamList() []string {
	sp := p.cur().Span
	p.expect(token.LBRACKET)
	var params []string
	seen := make(map[string]bool)
	for p.cur().Kind != token.RBRACKET && p.cur().Kind != token.EOF {
		tok, ok := p.expect(token.IDENT)
		if !ok {
			p.advance()
			continue
		}
		if seen[tok.Literal] {
			p.errorCodef(tok.Span, "DUPLICATE_TYPE_PARAM", "存在重复的泛型类型参数 %q", tok.Literal)
		}
		seen[tok.Literal] = true
		params = append(params, tok.Literal)
		if !p.match(token.COMMA) {
			break
		}
	}
	p.expect(token.RBRACKET)
	if len(params) == 0 {
		p.errorf(sp, "泛型参数列表 [] 不能为空")
	}
	return params
}

func (p *Parser) parseTypeDef() ast.TypeDef {
	sp := p.cur().Span
	switch p.cur().Kind {
	case token.LBRACE:
		fields, endSp := p.parseRecordFields()
		return &ast.RecordTypeDef{Fields: fields, Span: sp, EndSpan: endSp}
	case token.ENUM:
		p.advance()
		p.expect(token.LBRACE)
		var variants []ast.EnumVariantDef
		for p.cur().Kind != token.RBRACE && p.cur().Kind != token.EOF {
			vTok, ok := p.expect(token.IDENT)
			if !ok {
				break
			}
			vDef := ast.EnumVariantDef{
				Name:    vTok.Literal,
				Kind:    ast.VariantUnit,
				Span:    vTok.Span,
				EndSpan: vTok.Span,
			}
			if p.cur().Kind == token.LPAREN && p.sameLine() {
				p.advance()
				vDef.Kind = ast.VariantTuple
				vDef.TupleType = p.parseTypeExpr()
				rp, _ := p.expect(token.RPAREN)
				vDef.EndSpan = rp.Span
			} else if p.cur().Kind == token.LBRACE && p.sameLine() {
				vDef.Kind = ast.VariantRecord
				vDef.Fields, vDef.EndSpan = p.parseRecordFields()
			}
			variants = append(variants, vDef)
			if !p.match(token.COMMA) {
				if p.cur().Kind != token.RBRACE && p.sameLine() {
					p.errorf(p.cur().Span, "enum 变体之间缺少逗号或换行")
				}
			}
		}
		rb, _ := p.expect(token.RBRACE)
		if len(variants) == 0 {
			p.errorf(sp, "enum 至少需要定义一个分类变体")
		}
		return &ast.EnumTypeDef{Variants: variants, Span: sp, EndSpan: rb.Span}
	default:
		target := p.parseTypeExpr()
		return &ast.AliasTypeDef{Target: target, Span: sp}
	}
}

func (p *Parser) parseRecordFields() ([]ast.RecordField, token.Span) {
	p.expect(token.LBRACE)
	var fields []ast.RecordField
	for p.cur().Kind != token.RBRACE && p.cur().Kind != token.EOF {
		nameTok, ok := p.expectIdentNoKeyword("字段名")
		if !ok {
			p.advance()
			continue
		}
		p.expect(token.COLON)
		ty := p.parseTypeExpr()
		fields = append(fields, ast.RecordField{
			Name: nameTok.Literal,
			Type: ty,
			Span: nameTok.Span,
		})
		p.match(token.COMMA)
	}
	rb, _ := p.expect(token.RBRACE)
	return fields, rb.Span
}

func (p *Parser) parseDefaultsBlock() []ast.DefaultEntry {
	p.expect(token.DEFAULTS)
	p.expect(token.LBRACE)
	var entries []ast.DefaultEntry
	for p.cur().Kind != token.RBRACE && p.cur().Kind != token.EOF {
		sp := p.cur().Span
		cArea, ok := p.expect(token.IDENT)
		if !ok {
			p.advance()
			continue
		}
		p.expect(token.DOT)
		cName, _ := p.expect(token.IDENT)
		p.expect(token.COLON)
		iArea, _ := p.expect(token.IDENT)
		p.expect(token.DOT)
		iName, _ := p.expect(token.IDENT)
		entries = append(entries, ast.DefaultEntry{
			ContractArea: cArea.Literal,
			ContractName: cName.Literal,
			ImplArea:     iArea.Literal,
			ImplName:     iName.Literal,
			Span:         sp,
		})
		if !p.match(token.COMMA) {
			if p.cur().Kind != token.RBRACE && p.sameLine() {
				p.errorf(p.cur().Span, "defaults 条目之间缺少逗号或换行")
			}
		}
	}
	p.expect(token.RBRACE)
	return entries
}

func (p *Parser) parseInClause() []ast.Param {
	p.expect(token.IN)
	return p.parseParamList()
}

func (p *Parser) parseParamList() []ast.Param {
	p.expect(token.LPAREN)
	var params []ast.Param
	for p.cur().Kind != token.RPAREN && p.cur().Kind != token.EOF {
		sp := p.cur().Span
		isMut := false
		if p.cur().Kind == token.MUT && p.peek(1).Kind != token.COLON && p.peek(1).Kind != token.ASSIGN {
			isMut = true
			p.advance()
		}
		nameTok, ok := p.expectIdentNoKeyword("参数名")
		if !ok {
			p.advance()
			continue
		}
		p.expect(token.COLON)
		ty := p.parseTypeExpr()
		var def ast.Expr
		isAuto := false
		if p.match(token.ASSIGN) {
			if p.cur().Kind == token.IDENT && p.cur().Literal == "auto" && (p.peek(1).Kind == token.COMMA || p.peek(1).Kind == token.RPAREN) {
				p.advance()
				isAuto = true
			} else {
				def = p.parseExpr()
			}
		}
		params = append(params, ast.Param{
			Mut:     isMut,
			Name:    nameTok.Literal,
			Type:    ty,
			Default: def,
			IsAuto:  isAuto,
			Span:    sp,
		})
		if !p.match(token.COMMA) {
			break
		}
	}
	p.expect(token.RPAREN)
	return params
}

func (p *Parser) parseOutClause() ast.TypeExpr {
	p.expect(token.OUT)
	return p.parseTypeExpr()
}

// ---------- TypeExpr ----------

func (p *Parser) parseTypeExpr() ast.TypeExpr {
	base := p.parseBaseTypeExpr()
	for {
		if p.cur().Kind == token.QUESTION && p.sameLine() {
			tok := p.advance()
			base = &ast.OptTypeExpr{Inner: base, Span: tok.Span}
			continue
		}
		if p.cur().Kind == token.COALESCE && p.sameLine() {
			tok := p.advance()
			base = &ast.OptTypeExpr{Inner: &ast.OptTypeExpr{Inner: base, Span: tok.Span}, Span: tok.Span}
			continue
		}
		if p.cur().Kind == token.BANG && p.sameLine() {
			bangTok := p.advance()
			var errTy ast.TypeExpr
			if p.sameLine() && (p.cur().Kind == token.IDENT || p.cur().Kind == token.REC || p.cur().Kind == token.FN || p.cur().Kind == token.LPAREN) {
				errTy = p.parseBaseTypeExpr()
			}
			base = &ast.ResTypeExpr{Ok: base, Err: errTy, Span: bangTok.Span}
			continue
		}
		break
	}
	return base
}

func (p *Parser) parseTypeArgList() []ast.TypeExpr {
	p.expect(token.LBRACKET)
	var args []ast.TypeExpr
	for p.cur().Kind != token.RBRACKET && p.cur().Kind != token.EOF {
		args = append(args, p.parseTypeExpr())
		if !p.match(token.COMMA) {
			break
		}
	}
	p.expect(token.RBRACKET)
	return args
}

func (p *Parser) parseBaseTypeExpr() ast.TypeExpr {
	sp := p.cur().Span
	switch p.cur().Kind {
	case token.LPAREN:
		p.advance()
		p.expect(token.RPAREN)
		return &ast.UnitTypeExpr{Span: sp}
	case token.REC:
		p.advance()
		fields, endSp := p.parseRecordFields()
		return &ast.RecordTypeExpr{Fields: fields, Span: sp, EndSpan: endSp}
	case token.LBRACE:
		p.errorCodef(sp, "REC_KEYWORD_REQUIRED", "匿名记录类型必须写作 rec { ... }，不能省略 rec 前缀")
		fields, endSp := p.parseRecordFields()
		return &ast.RecordTypeExpr{Fields: fields, Span: sp, EndSpan: endSp}
	case token.FN:
		return p.parseFnTypeExpr()
	case token.IDENT:
		tok := p.advance()
		if tok.Literal == "list" && p.cur().Kind == token.LBRACKET {
			p.advance()
			elem := p.parseTypeExpr()
			p.expect(token.RBRACKET)
			return &ast.ListTypeExpr{Elem: elem, Span: sp}
		}
		if tok.Literal == "map" && p.cur().Kind == token.LBRACKET {
			p.advance()
			k := p.parseTypeExpr()
			p.expect(token.COMMA)
			v := p.parseTypeExpr()
			p.expect(token.RBRACKET)
			return &ast.MapTypeExpr{Key: k, Val: v, Span: sp}
		}
		if (tok.Literal == "list" || tok.Literal == "map") && p.cur().Kind == token.LT {
			p.errorCodef(p.cur().Span, "GENERIC_BRACKET_REQUIRED", "泛型类型参数统一使用方括号 [...]（例如 %s[...]），< > 专用于大小比较", tok.Literal)
			p.advance()
			return &ast.NamedTypeExpr{Name: "<invalid>", Span: sp}
		}
		if p.match(token.DOT) {
			nameTok, _ := p.expect(token.IDENT)
			var typeArgs []ast.TypeExpr
			if p.cur().Kind == token.LBRACKET && p.sameLine() {
				typeArgs = p.parseTypeArgList()
			}
			return &ast.NamedTypeExpr{Area: tok.Literal, Name: nameTok.Literal, TypeArgs: typeArgs, Span: sp}
		}
		return &ast.NamedTypeExpr{Name: tok.Literal, Span: sp}
	default:
		p.errorf(sp, "期望类型表达式，实际得到 %q", p.cur().Literal)
		p.advance()
		return &ast.NamedTypeExpr{Name: "<invalid>", Span: sp}
	}
}

func (p *Parser) parseFnTypeExpr() ast.TypeExpr {
	sp := p.cur().Span
	p.expect(token.FN)
	var typeParams []string
	if p.cur().Kind == token.LBRACKET && p.sameLine() {
		typeParams = p.parseTypeParamList()
	}
	p.expect(token.LPAREN)
	var params []ast.FnParamType
	for p.cur().Kind != token.RPAREN && p.cur().Kind != token.EOF {
		pSpan := p.cur().Span
		isMut := false
		if p.cur().Kind == token.MUT && p.peek(1).Kind != token.COLON {
			isMut = true
			p.advance()
		}
		if p.cur().Kind == token.IDENT && p.peek(1).Kind == token.COLON {
			nameTok := p.advance()
			p.advance() // ':'
			ty := p.parseTypeExpr()
			params = append(params, ast.FnParamType{Mut: isMut, Name: nameTok.Literal, Type: ty, Span: pSpan})
		} else if token.IsKeyword(p.cur().Kind) && p.peek(1).Kind == token.COLON {
			nameTok, _ := p.expectIdentNoKeyword("参数名")
			p.advance() // ':'
			ty := p.parseTypeExpr()
			params = append(params, ast.FnParamType{Mut: isMut, Name: nameTok.Literal, Type: ty, Span: pSpan})
		} else {
			ty := p.parseTypeExpr()
			params = append(params, ast.FnParamType{Mut: isMut, Type: ty, Span: pSpan})
		}
		if !p.match(token.COMMA) {
			break
		}
	}
	p.expect(token.RPAREN)
	p.expect(token.ARROW)
	ret := p.parseTypeExpr()
	return &ast.FnTypeExpr{TypeParams: typeParams, Params: params, Return: ret, Span: sp}
}

// ---------- Block & Stmt ----------

func (p *Parser) parseBlock() *ast.BlockExpr {
	sp := p.cur().Span
	p.expect(token.LBRACE)
	var stmts []ast.Stmt
	for p.cur().Kind != token.RBRACE && p.cur().Kind != token.EOF {
		stmt := p.parseStmt()
		if stmt != nil {
			stmts = append(stmts, stmt)
		}
	}
	rb, _ := p.expect(token.RBRACE)

	var tail ast.Expr
	if len(stmts) > 0 {
		if es, ok := stmts[len(stmts)-1].(*ast.ExprStmt); ok {
			tail = es.Expr
			stmts = stmts[:len(stmts)-1]
		}
	}
	return &ast.BlockExpr{Stmts: stmts, Tail: tail, Span: sp, EndSpan: rb.Span}
}

func (p *Parser) parseStmt() ast.Stmt {
	if p.cur().Kind == token.LET {
		return p.parseLetStmt()
	}
	sp := p.cur().Span
	expr := p.parseExpr()
	if expr == nil {
		p.advance()
		return nil
	}
	if p.cur().Kind == token.ASSIGN && p.sameLine() {
		p.advance()
		val := p.parseExpr()
		return &ast.AssignStmt{Target: expr, Value: val, Span: sp, EndSpan: p.prev().Span}
	}
	return &ast.ExprStmt{Expr: expr, Span: sp, EndSpan: p.prev().Span}
}

func (p *Parser) parseLetStmt() *ast.LetStmt {
	sp := p.cur().Span
	p.expect(token.LET)
	isMut := false
	if p.cur().Kind == token.MUT && p.peek(1).Kind != token.ASSIGN && p.peek(1).Kind != token.COLON {
		isMut = true
		p.advance()
	}
	nameTok, _ := p.expectIdentNoKeyword("变量名")
	var ty ast.TypeExpr
	if p.match(token.COLON) {
		ty = p.parseTypeExpr()
	}
	p.expect(token.ASSIGN)
	val := p.parseExpr()
	return &ast.LetStmt{
		Mut:     isMut,
		Name:    nameTok.Literal,
		Type:    ty,
		Value:   val,
		Span:    sp,
		EndSpan: p.prev().Span,
	}
}

// ---------- Expr (Pratt) ----------

const (
	precLowest = iota
	precPipe     // |> (左结合，允许跨行续接)
	precCoalesce // ?? (右结合，优先级高于 |>)
	precOr       // ||
	precAnd      // &&
	precCompare  // == != < <= > >= (禁止连写比较)
	precAdd      // + -
	precMul      // * / %
)

func isOrderCompare(k token.Kind) bool {
	return k == token.LT || k == token.LE || k == token.GT || k == token.GE
}

func (p *Parser) infixPrec() int {
	k := p.cur().Kind
	if k == token.PIPE {
		return precPipe
	}
	if !p.sameLine() {
		return precLowest
	}
	switch k {
	case token.COALESCE:
		return precCoalesce
	case token.OR:
		return precOr
	case token.AND:
		return precAnd
	case token.EQ, token.NE, token.LT, token.LE, token.GT, token.GE:
		return precCompare
	case token.PLUS, token.MINUS:
		return precAdd
	case token.STAR, token.SLASH, token.PERCENT:
		return precMul
	default:
		return precLowest
	}
}

func (p *Parser) parseExpr() ast.Expr {
	return p.parsePrecedence(precLowest)
}

func (p *Parser) parseExprNoBraceCtor() ast.Expr {
	old := p.noBraceCtor
	p.noBraceCtor = true
	expr := p.parseExpr()
	p.noBraceCtor = old
	return expr
}

func (p *Parser) parsePrecedence(minPrec int) ast.Expr {
	left := p.parseUnary()
	if left == nil {
		return nil
	}
	for {
		prec := p.infixPrec()
		if prec <= minPrec {
			break
		}
		opTok := p.advance()

		nextMinPrec := prec
		if opTok.Kind == token.COALESCE {
			nextMinPrec = prec - 1
		}
		right := p.parsePrecedence(nextMinPrec)

		if isOrderCompare(opTok.Kind) {
			if lb, ok := left.(*ast.BinaryExpr); ok && isOrderCompare(lb.Op) {
				p.errorCodef(opTok.Span, "CHAINED_COMPARE_FORBIDDEN", "禁止连写大小比较（如 a < b < c），请写作 (a < b) && (b < c)")
			}
		}

		if opTok.Kind == token.PIPE {
			left = &ast.PipeExpr{Left: left, Right: right, Span: opTok.Span}
		} else {
			left = &ast.BinaryExpr{Op: opTok.Kind, Left: left, Right: right, Span: opTok.Span}
		}
	}
	return left
}

func (p *Parser) parseUnary() ast.Expr {
	sp := p.cur().Span
	// 中层规范 2.3：在解析器层折叠 -9223372036854775808 为合法 math.MinInt64（不破坏二元减法 a-1，保留运行时 -min_i 溢出拦截）
	if p.cur().Kind == token.MINUS && p.peek(1).Kind == token.INT && p.peek(1).Literal == "9223372036854775808" {
		p.advance()
		p.advance()
		return &ast.IntLit{Value: math.MinInt64, Span: sp}
	}
	if p.cur().Kind == token.MINUS || p.cur().Kind == token.BANG {
		op := p.advance().Kind
		x := p.parseUnary()
		return &ast.UnaryExpr{Op: op, X: x, Span: sp}
	}
	return p.parsePostfix()
}

// extractRecordOrVariantTarget 从表达式中提取：
// 1. area.Type 或 area.Type[T] -> (NamedTypeExpr, variant="")
// 2. area.Enum.Variant 或 area.Enum[T].Variant -> (NamedTypeExpr, variant="Variant")
func extractRecordOrVariantTarget(expr ast.Expr) (*ast.NamedTypeExpr, string, bool) {
	switch e := expr.(type) {
	case *ast.FieldExpr:
		// 情况 A: area.Type
		if id, ok := e.X.(*ast.IdentExpr); ok {
			return &ast.NamedTypeExpr{Area: id.Name, Name: e.Field, Span: id.Span}, "", true
		}
		// 情况 B: area.Enum.Variant
		if inner, ok := e.X.(*ast.FieldExpr); ok {
			if areaID, ok := inner.X.(*ast.IdentExpr); ok {
				return &ast.NamedTypeExpr{Area: areaID.Name, Name: inner.Field, Span: areaID.Span}, e.Field, true
			}
		}
		// 情况 C: area.Enum[T].Variant
		if gi, ok := e.X.(*ast.GenericInstExpr); ok {
			if inner, ok := gi.X.(*ast.FieldExpr); ok {
				if areaID, ok := inner.X.(*ast.IdentExpr); ok {
					return &ast.NamedTypeExpr{Area: areaID.Name, Name: inner.Field, TypeArgs: gi.TypeArgs, Span: areaID.Span}, e.Field, true
				}
			}
		}
	case *ast.GenericInstExpr:
		// 情况 D: area.Type[T]
		if inner, ok := e.X.(*ast.FieldExpr); ok {
			if areaID, ok := inner.X.(*ast.IdentExpr); ok {
				return &ast.NamedTypeExpr{Area: areaID.Name, Name: inner.Field, TypeArgs: e.TypeArgs, Span: areaID.Span}, "", true
			}
		}
	}
	return nil, "", false
}

func (p *Parser) parsePostfix() ast.Expr {
	expr := p.parsePrimary()
	if expr == nil {
		return nil
	}
	for {
		// 规范 1.2：新行以 '.' / '(' / '{' / '[' 开头绝不拼接到上一行末尾
		if !p.sameLine() {
			return expr
		}
		switch p.cur().Kind {
		case token.DOT:
			dotTok := p.advance()
			var fieldTok token.Token
			if p.cur().Kind == token.IDENT || p.cur().Kind == token.TRUE || p.cur().Kind == token.FALSE {
				fieldTok = p.advance()
			} else {
				fieldTok, _ = p.expect(token.IDENT)
			}
			expr = &ast.FieldExpr{X: expr, Field: fieldTok.Literal, Span: dotTok.Span}
		case token.LPAREN:
			args, endSp := p.parseCallArgs()
			expr = &ast.CallExpr{Callee: expr, Args: args, Span: expr.GetSpan(), EndSpan: endSp}
		case token.LBRACKET:
			// 规范 1.1：[ ... ] 100% 专用于泛型类型实参，若内部是字面量（如 xs[0] / m["a"]）明确报下标已移除
			lbTok := p.cur()
			nextK := p.peek(1).Kind
			if nextK == token.INT || nextK == token.FLOAT || nextK == token.STRING || nextK == token.TRUE || nextK == token.FALSE || nextK == token.MINUS {
				p.advance()
				p.errorCodef(lbTok.Span, "INDEX_SYNTAX_REMOVED", "方括号 [...] 专用于泛型类型参数，已移除下标语法；请改用 list.at / list.get / map.get")
				depth := 1
				for depth > 0 && p.cur().Kind != token.EOF {
					if p.cur().Kind == token.LBRACKET {
						depth++
					} else if p.cur().Kind == token.RBRACKET {
						depth--
					}
					p.advance()
				}
				return expr
			}
			typeArgs := p.parseTypeArgList()
			expr = &ast.GenericInstExpr{X: expr, TypeArgs: typeArgs, Span: lbTok.Span}
		case token.QUESTION:
			qTok := p.advance()
			expr = &ast.TryExpr{X: expr, Span: qTok.Span}
		case token.LBRACE:
			// 具名记录或枚举具名变体构造：area.Type { ... } / area.Type[T] { ... } / area.Enum.Variant { ... }
			typeName, variant, ok := extractRecordOrVariantTarget(expr)
			if !ok {
				return expr
			}
			if p.noBraceCtor {
				if p.looksLikeRecordBody() {
					label := typeName.FullName()
					if variant != "" {
						label += "." + variant
					}
					p.errorCodef(p.cur().Span, "CTRL_HEAD_BRACE_FORBIDDEN", "控制流头部禁止裸花括号构造 %s { ... }，请先用 let 暂存或用 (...) 包裹", label)
					_, _ = p.parseRecordLitFields()
				}
				return expr
			}
			fields, endSp := p.parseRecordLitFields()
			expr = &ast.RecordLit{
				TypeName: typeName,
				Variant:  variant,
				Fields:   fields,
				Span:     typeName.Span,
				EndSpan:  endSp,
			}
		default:
			return expr
		}
	}
}

func (p *Parser) looksLikeRecordBody() bool {
	return p.cur().Kind == token.LBRACE && p.peek(1).Kind == token.IDENT && p.peek(2).Kind == token.COLON
}

func (p *Parser) parseCallArgs() ([]ast.CallArg, token.Span) {
	p.expect(token.LPAREN)
	old := p.noBraceCtor
	p.noBraceCtor = false
	defer func() { p.noBraceCtor = old }()

	var args []ast.CallArg
	for p.cur().Kind != token.RPAREN && p.cur().Kind != token.EOF {
		sp := p.cur().Span
		isMut := p.match(token.MUT)
		if p.cur().Kind == token.IDENT && p.peek(1).Kind == token.COLON {
			nameTok := p.advance()
			p.advance() // ':'
			var val ast.Expr
			shorthand := false
			if p.cur().Kind == token.COMMA || p.cur().Kind == token.RPAREN {
				val = &ast.IdentExpr{Name: nameTok.Literal, Span: nameTok.Span}
				shorthand = true
			} else {
				val = p.parseExpr()
			}
			args = append(args, ast.CallArg{
				Mut:       isMut,
				Name:      nameTok.Literal,
				Value:     val,
				Shorthand: shorthand,
				Span:      sp,
				EndSpan:   p.prev().Span,
			})
		} else {
			val := p.parseExpr()
			args = append(args, ast.CallArg{
				Mut:     isMut,
				Value:   val,
				Span:    sp,
				EndSpan: p.prev().Span,
			})
		}
		if !p.match(token.COMMA) {
			break
		}
	}
	rp, _ := p.expect(token.RPAREN)
	return args, rp.Span
}

func (p *Parser) parseRecordLitFields() ([]ast.RecordFieldInit, token.Span) {
	p.expect(token.LBRACE)
	old := p.noBraceCtor
	p.noBraceCtor = false
	defer func() { p.noBraceCtor = old }()

	var fields []ast.RecordFieldInit
	for p.cur().Kind != token.RBRACE && p.cur().Kind != token.EOF {
		nameTok, ok := p.expectIdentNoKeyword("字段名")
		if !ok {
			p.advance()
			continue
		}
		p.expect(token.COLON)
		var val ast.Expr
		shorthand := false
		if p.cur().Kind == token.COMMA || p.cur().Kind == token.RBRACE {
			val = &ast.IdentExpr{Name: nameTok.Literal, Span: nameTok.Span}
			shorthand = true
		} else {
			val = p.parseExpr()
		}
		fields = append(fields, ast.RecordFieldInit{
			Name:      nameTok.Literal,
			Value:     val,
			Shorthand: shorthand,
			Span:      nameTok.Span,
			EndSpan:   p.prev().Span,
		})
		if !p.match(token.COMMA) {
			if p.cur().Kind != token.RBRACE && p.sameLine() {
				p.errorf(p.cur().Span, "记录字面量字段之间缺少逗号或换行")
			}
		}
	}
	rb, _ := p.expect(token.RBRACE)
	return fields, rb.Span
}

func (p *Parser) parsePrimary() ast.Expr {
	tok := p.cur()
	switch tok.Kind {
	case token.INT:
		p.advance()
		v, err := strconv.ParseInt(tok.Literal, 10, 64)
		if err != nil {
			p.errorf(tok.Span, "整数超出 64 位有符号范围: %s", tok.Literal)
		}
		return &ast.IntLit{Value: v, Span: tok.Span}
	case token.FLOAT:
		p.advance()
		v, err := strconv.ParseFloat(tok.Literal, 64)
		if err != nil {
			p.errorf(tok.Span, "非法浮点数: %s", tok.Literal)
		}
		return &ast.FloatLit{Value: v, Raw: tok.Literal, Span: tok.Span}
	case token.STRING:
		p.advance()
		return &ast.StrLit{Value: tok.Literal, Span: tok.Span}
	case token.FSTR_START:
		return p.parseFStringExpr()
	case token.TRUE:
		p.advance()
		return &ast.BoolLit{Value: true, Span: tok.Span}
	case token.FALSE:
		p.advance()
		return &ast.BoolLit{Value: false, Span: tok.Span}
	case token.NONE:
		p.advance()
		return &ast.NoneLit{Span: tok.Span}
	case token.LPAREN:
		p.advance()
		if p.match(token.RPAREN) {
			return &ast.UnitLit{Span: tok.Span}
		}
		old := p.noBraceCtor
		p.noBraceCtor = false
		expr := p.parseExpr()
		p.noBraceCtor = old
		p.expect(token.RPAREN)
		return expr
	case token.LBRACE:
		return p.parseBlock()
	case token.REC:
		p.advance()
		if p.noBraceCtor {
			p.errorCodef(tok.Span, "CTRL_HEAD_BRACE_FORBIDDEN", "控制流头部禁止裸花括号构造 rec { ... }，请先用 let 暂存或用 (...) 包裹")
		}
		fields, endSp := p.parseRecordLitFields()
		return &ast.RecordLit{Fields: fields, Span: tok.Span, EndSpan: endSp}
	case token.IF:
		return p.parseIfExpr()
	case token.MATCH:
		return p.parseMatchExpr()
	case token.FOR:
		return p.parseForExpr()
	case token.WHILE:
		return p.parseWhileExpr()
	case token.RET:
		p.advance()
		var val ast.Expr
		if p.cur().Kind != token.RBRACE && p.cur().Kind != token.FSTR_EXPR_END && p.cur().Kind != token.EOF && p.cur().Span.Line == tok.Span.Line {
			val = p.parseExpr()
		}
		return &ast.RetExpr{Value: val, Span: tok.Span}
	case token.BREAK:
		p.advance()
		return &ast.BreakExpr{Span: tok.Span}
	case token.CONTINUE:
		p.advance()
		return &ast.ContinueExpr{Span: tok.Span}
	case token.OK:
		p.advance()
		p.expect(token.LPAREN)
		old := p.noBraceCtor
		p.noBraceCtor = false
		x := p.parseExpr()
		p.noBraceCtor = old
		p.expect(token.RPAREN)
		return &ast.OkExpr{X: x, Span: tok.Span}
	case token.ERR:
		p.advance()
		p.expect(token.LPAREN)
		old := p.noBraceCtor
		p.noBraceCtor = false
		x := p.parseExpr()
		p.noBraceCtor = old
		p.expect(token.RPAREN)
		return &ast.ErrExpr{X: x, Span: tok.Span}
	case token.SOME:
		p.advance()
		p.expect(token.LPAREN)
		old := p.noBraceCtor
		p.noBraceCtor = false
		x := p.parseExpr()
		p.noBraceCtor = old
		p.expect(token.RPAREN)
		return &ast.SomeExpr{X: x, Span: tok.Span}
	case token.FN:
		return p.parseFnLit()
	case token.IDENT:
		// list { ... } 或 list[T] { ... }
		if tok.Literal == "list" {
			if p.peek(1).Kind == token.LBRACKET && p.peek(1).Span.Line == tok.Span.Line {
				p.advance()
				p.advance() // '['
				elemTy := p.parseTypeExpr()
				p.expect(token.RBRACKET)
				if p.noBraceCtor {
					p.errorCodef(tok.Span, "CTRL_HEAD_BRACE_FORBIDDEN", "控制流头部禁止裸花括号构造 list[...] { ... }，请先用 let 暂存或用 (...) 包裹")
				}
				return p.parseListLit(elemTy, tok.Span)
			}
			if p.peek(1).Kind == token.LBRACE && p.peek(1).Span.Line == tok.Span.Line {
				p.advance()
				if p.noBraceCtor {
					p.errorCodef(tok.Span, "CTRL_HEAD_BRACE_FORBIDDEN", "控制流头部禁止裸花括号构造 list { ... }，请先用 let 暂存或用 (...) 包裹")
				}
				return p.parseListLit(nil, tok.Span)
			}
		}
		// map { ... } 或 map[K, V] { ... }
		if tok.Literal == "map" {
			if p.peek(1).Kind == token.LBRACKET && p.peek(1).Span.Line == tok.Span.Line {
				p.advance()
				p.advance() // '['
				kTy := p.parseTypeExpr()
				p.expect(token.COMMA)
				vTy := p.parseTypeExpr()
				p.expect(token.RBRACKET)
				if p.noBraceCtor {
					p.errorCodef(tok.Span, "CTRL_HEAD_BRACE_FORBIDDEN", "控制流头部禁止裸花括号构造 map[...] { ... }，请先用 let 暂存或用 (...) 包裹")
				}
				return p.parseMapLit(kTy, vTy, tok.Span)
			}
			if p.peek(1).Kind == token.LBRACE && p.peek(1).Span.Line == tok.Span.Line {
				p.advance()
				if p.noBraceCtor {
					p.errorCodef(tok.Span, "CTRL_HEAD_BRACE_FORBIDDEN", "控制流头部禁止裸花括号构造 map { ... }，请先用 let 暂存或用 (...) 包裹")
				}
				return p.parseMapLit(nil, nil, tok.Span)
			}
		}
		p.advance()
		return &ast.IdentExpr{Name: tok.Literal, Span: tok.Span}
	case token.LBRACKET:
		p.errorCodef(tok.Span, "LIST_BRACE_REQUIRED", "列表构造统一使用 list { ... }，方括号 [...] 专用于泛型类型参数")
		p.advance()
		return nil
	default:
		p.errorf(tok.Span, "意外标记 %q (%s)，期望表达式", tok.Literal, tok.Kind)
		return nil
	}
}

func (p *Parser) parseListLit(elemTy ast.TypeExpr, sp token.Span) *ast.ListLit {
	p.expect(token.LBRACE)
	old := p.noBraceCtor
	p.noBraceCtor = false
	defer func() { p.noBraceCtor = old }()

	var elems []ast.Expr
	for p.cur().Kind != token.RBRACE && p.cur().Kind != token.EOF {
		before := p.pos
		elems = append(elems, p.parseExpr())
		if !p.match(token.COMMA) {
			if p.cur().Kind != token.RBRACE && p.sameLine() {
				p.errorf(p.cur().Span, "list 字面量元素之间缺少逗号或换行")
			}
		}
		if p.pos == before {
			p.advance()
		}
	}
	rb, _ := p.expect(token.RBRACE)
	return &ast.ListLit{ElemType: elemTy, Elems: elems, Span: sp, EndSpan: rb.Span}
}

func (p *Parser) parseMapLit(kTy, vTy ast.TypeExpr, sp token.Span) *ast.MapLit {
	p.expect(token.LBRACE)
	old := p.noBraceCtor
	p.noBraceCtor = false
	defer func() { p.noBraceCtor = old }()

	var entries []ast.MapEntry
	for p.cur().Kind != token.RBRACE && p.cur().Kind != token.EOF {
		before := p.pos
		eSpan := p.cur().Span
		k := p.parseExpr()
		p.expect(token.COLON)
		v := p.parseExpr()
		entries = append(entries, ast.MapEntry{Key: k, Value: v, Span: eSpan, EndSpan: p.prev().Span})
		if !p.match(token.COMMA) {
			if p.cur().Kind != token.RBRACE && p.sameLine() {
				p.errorf(p.cur().Span, "map 字面量条目之间缺少逗号或换行")
			}
		}
		if p.pos == before {
			p.advance()
		}
	}
	rb, _ := p.expect(token.RBRACE)
	return &ast.MapLit{KeyType: kTy, ValType: vTy, Entries: entries, Span: sp, EndSpan: rb.Span}
}

func (p *Parser) parseFStringExpr() *ast.FStringExpr {
	sp := p.cur().Span
	p.expect(token.FSTR_START)
	oldNoBrace := p.noBraceCtor
	p.noBraceCtor = false
	defer func() { p.noBraceCtor = oldNoBrace }()

	var parts []ast.FStringPart
	for p.cur().Kind != token.FSTR_END && p.cur().Kind != token.EOF {
		switch p.cur().Kind {
		case token.FSTR_TEXT:
			tok := p.advance()
			parts = append(parts, ast.FStringPart{
				IsExpr: false,
				Text:   tok.Literal,
				Span:   tok.Span,
			})
		case token.FSTR_EXPR_START:
			startTok := p.advance()
			if p.cur().Kind == token.FSTR_EXPR_END {
				p.errorCodef(startTok.Span, "INVALID_FSTRING", "插值表达式 {} 不能为空")
				p.advance()
				continue
			}
			expr := p.parseExpr()
			if p.cur().Kind == token.COLON {
				p.errorCodef(p.cur().Span, "INVALID_FSTRING", "插值字符串禁止 :spec 格式说明符（请改用显式格式化包）")
				for p.cur().Kind != token.FSTR_EXPR_END && p.cur().Kind != token.FSTR_END && p.cur().Kind != token.EOF {
					p.advance()
				}
			} else if p.cur().Kind != token.FSTR_EXPR_END {
				p.errorCodef(p.cur().Span, "INVALID_FSTRING", "插值表达式未正常闭合，期望 '}'，实际得到 %q (%s)", p.cur().Literal, p.cur().Kind)
				for p.cur().Kind != token.FSTR_EXPR_END && p.cur().Kind != token.FSTR_END && p.cur().Kind != token.EOF {
					p.advance()
				}
			}
			if p.cur().Kind == token.FSTR_EXPR_END {
				p.advance()
			}
			parts = append(parts, ast.FStringPart{
				IsExpr: true,
				Expr:   expr,
				Span:   startTok.Span,
			})
		default:
			p.errorCodef(p.cur().Span, "INVALID_FSTRING", "插值字符串中出现意外标记 %q (%s)", p.cur().Literal, p.cur().Kind)
			p.advance()
		}
	}
	if p.cur().Kind == token.FSTR_END {
		p.advance()
	} else {
		p.errorCodef(sp, "INVALID_FSTRING", "插值字符串未闭合")
	}
	return &ast.FStringExpr{Parts: parts, Span: sp}
}

func (p *Parser) parseFnLit() *ast.FnLit {
	sp := p.cur().Span
	p.expect(token.FN)
	params := p.parseParamList()
	paramsEnd := p.prev().Span
	p.expect(token.ARROW)
	retTy := p.parseTypeExpr()
	body := p.parseBlock()
	return &ast.FnLit{Params: params, ParamsEndSpan: paramsEnd, ReturnType: retTy, Body: body, Span: sp, EndSpan: body.EndSpan}
}

func (p *Parser) parseIfExpr() *ast.IfExpr {
	sp := p.cur().Span
	p.expect(token.IF)
	cond := p.parseExprNoBraceCtor()
	thenBlock := p.parseBlock()
	endSp := thenBlock.EndSpan
	var elseExpr ast.Expr
	if p.match(token.ELSE) {
		if p.cur().Kind == token.IF {
			ei := p.parseIfExpr()
			elseExpr = ei
			endSp = ei.EndSpan
		} else {
			eb := p.parseBlock()
			elseExpr = eb
			endSp = eb.EndSpan
		}
	}
	return &ast.IfExpr{Cond: cond, Then: thenBlock, Else: elseExpr, Span: sp, EndSpan: endSp}
}

func (p *Parser) parseMatchExpr() *ast.MatchExpr {
	sp := p.cur().Span
	p.expect(token.MATCH)
	target := p.parseExprNoBraceCtor()
	p.expect(token.LBRACE)
	var arms []ast.MatchArm
	for p.cur().Kind != token.RBRACE && p.cur().Kind != token.EOF {
		aSpan := p.cur().Span
		pat := p.parsePattern()
		var guard ast.Expr
		if p.match(token.IF) {
			guard = p.parseExprNoBraceCtor()
		}
		p.expect(token.FATARROW)
		body := p.parseExpr()
		armEnd := p.prev().Span
		arms = append(arms, ast.MatchArm{Pattern: pat, Guard: guard, Body: body, Span: aSpan, EndSpan: armEnd})
		p.match(token.COMMA)
	}
	rb, _ := p.expect(token.RBRACE)
	return &ast.MatchExpr{Target: target, Arms: arms, Span: sp, EndSpan: rb.Span}
}

// parsePattern 遵循规范 2.2：
// - 任意层嵌套拆包：ok(some(.Paid { let amount }))
// - 开放字段匹配（无 `..`，空写 `.Paid {}`）
// - 枚举变体点号简写 `.Variant` / `.Failed(let reason)` / `.Paid { ... }`
// - 捕获变量必须显式写 `let x`，忽略兜底写 `_`
func (p *Parser) parsePattern() ast.Pattern {
	tok := p.cur()
	switch tok.Kind {
	case token.DOT:
		p.advance()
		varTok, _ := p.expect(token.IDENT)
		ep := &ast.EnumPat{
			Variant: varTok.Literal,
			Kind:    ast.VariantUnit,
			Span:    tok.Span,
		}
		if p.cur().Kind == token.LPAREN && p.sameLine() {
			p.advance()
			ep.Kind = ast.VariantTuple
			ep.Inner = p.parsePattern()
			p.expect(token.RPAREN)
		} else if p.cur().Kind == token.LBRACE && p.sameLine() {
			ep.Kind = ast.VariantRecord
			ep.Fields = p.parseFieldPats()
		}
		return ep
	case token.REC:
		p.advance()
		fields := p.parseFieldPats()
		return &ast.RecordPat{Fields: fields, Span: tok.Span}
	case token.LET:
		p.advance()
		nameTok, _ := p.expectIdentNoKeyword("绑定变量名")
		if nameTok.Literal == "_" {
			p.errorf(nameTok.Span, "忽略兜底请直接写 _，无需 let _")
			return &ast.WildcardPat{Span: tok.Span}
		}
		return &ast.BindPat{Name: nameTok.Literal, Span: tok.Span}
	case token.NONE:
		p.advance()
		return &ast.NonePat{Span: tok.Span}
	case token.SOME:
		p.advance()
		p.expect(token.LPAREN)
		inner := p.parsePattern()
		p.expect(token.RPAREN)
		return &ast.SomePat{Inner: inner, Span: tok.Span}
	case token.OK:
		p.advance()
		p.expect(token.LPAREN)
		inner := p.parsePattern()
		p.expect(token.RPAREN)
		return &ast.OkPat{Inner: inner, Span: tok.Span}
	case token.ERR:
		p.advance()
		p.expect(token.LPAREN)
		inner := p.parsePattern()
		p.expect(token.RPAREN)
		return &ast.ErrPat{Inner: inner, Span: tok.Span}
	case token.INT, token.STRING, token.TRUE, token.FALSE:
		val := p.parsePrimary()
		return &ast.LitPat{Value: val, Span: tok.Span}
	case token.MINUS:
		p.advance()
		intTok, _ := p.expect(token.INT)
		v, err := strconv.ParseInt("-"+intTok.Literal, 10, 64)
		if err != nil {
			p.errorf(tok.Span, "整数超出 64 位有符号范围: -%s", intTok.Literal)
		}
		return &ast.LitPat{Value: &ast.IntLit{Value: v, Span: tok.Span}, Span: tok.Span}
	case token.IDENT:
		if tok.Literal == "_" {
			p.advance()
			return &ast.WildcardPat{Span: tok.Span}
		}
		// 具名记录拆包：area.Type { let id, ... }
		if p.peek(1).Kind == token.DOT && p.peek(2).Kind == token.IDENT && p.peek(3).Kind == token.LBRACE {
			areaTok := p.advance()
			p.advance() // '.'
			nameTok := p.advance()
			fields := p.parseFieldPats()
			return &ast.RecordPat{
				TypeName: &ast.NamedTypeExpr{Area: areaTok.Literal, Name: nameTok.Literal, Span: areaTok.Span},
				Fields:   fields,
				Span:     tok.Span,
			}
		}
		p.errorCodef(tok.Span, "MATCH_BARE_IDENT", "match 分支禁止裸写标识符 %q：枚举变体请写 .%s，捕获变量请写 let %s，兜底请写 _", tok.Literal, tok.Literal, tok.Literal)
		p.advance()
		for p.cur().Kind == token.DOT && p.sameLine() {
			p.advance()
			if p.cur().Kind == token.IDENT {
				p.advance()
			}
		}
		return &ast.WildcardPat{Span: tok.Span}
	default:
		p.errorf(tok.Span, "无法识别的 match 模式 %q", tok.Literal)
		p.advance()
		return &ast.WildcardPat{Span: tok.Span}
	}
}

func (p *Parser) parseFieldPats() []ast.FieldPat {
	p.expect(token.LBRACE)
	var fields []ast.FieldPat
	for p.cur().Kind != token.RBRACE && p.cur().Kind != token.EOF {
		sp := p.cur().Span
		if p.cur().Kind == token.LET {
			// 同名简写 `{ let amount }` => `{ amount: let amount }`
			p.advance()
			nameTok, _ := p.expectIdentNoKeyword("绑定变量名")
			if nameTok.Literal == "_" {
				p.errorf(nameTok.Span, "忽略字段无需写出（开放字段匹配默认忽略），请勿写 let _")
				continue
			}
			fields = append(fields, ast.FieldPat{
				Name:      nameTok.Literal,
				Pat:       &ast.BindPat{Name: nameTok.Literal, Span: sp},
				Shorthand: true,
				Span:      sp,
			})
		} else {
			nameTok, ok := p.expectIdentNoKeyword("字段名")
			if !ok {
				p.advance()
				continue
			}
			p.expect(token.COLON)
			pat := p.parsePattern()
			fields = append(fields, ast.FieldPat{
				Name: nameTok.Literal,
				Pat:  pat,
				Span: sp,
			})
		}
		if !p.match(token.COMMA) {
			if p.cur().Kind != token.RBRACE && p.sameLine() {
				p.errorf(p.cur().Span, "记录拆包字段之间缺少逗号或换行")
			}
		}
	}
	p.expect(token.RBRACE)
	return fields
}

func (p *Parser) parseForExpr() *ast.ForExpr {
	sp := p.cur().Span
	p.expect(token.FOR)
	varTok, _ := p.expectIdentNoKeyword("循环变量名")
	p.expect(token.IN)
	iter := p.parseExprNoBraceCtor()
	body := p.parseBlock()
	return &ast.ForExpr{Var: varTok.Literal, Iter: iter, Body: body, Span: sp, EndSpan: body.EndSpan}
}

func (p *Parser) parseWhileExpr() *ast.WhileExpr {
	sp := p.cur().Span
	p.expect(token.WHILE)
	cond := p.parseExprNoBraceCtor()
	body := p.parseBlock()
	return &ast.WhileExpr{Cond: cond, Body: body, Span: sp, EndSpan: body.EndSpan}
}
