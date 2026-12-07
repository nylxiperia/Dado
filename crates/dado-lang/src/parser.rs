use crate::ast::*;
use crate::diag::{Diagnostic, RepairReceipt, Span, edit_distance};
use crate::lexer::{FStrSegment, Token, TokenKind, lex};
use std::collections::BTreeSet;

pub struct ParseResult {
    pub module: Module,
    pub repairs: Vec<RepairReceipt>,
    pub diags: Vec<Diagnostic>,
}

pub fn parse_source(file: &str, src: &str) -> ParseResult {
    let lexed = lex(file, src);
    let mut p = Parser {
        file: file.to_string(),
        tokens: lexed.tokens,
        pos: 0,
        repairs: lexed.repairs,
        diags: lexed.diags,
        declared_scopes: Vec::new(),
    };
    let module = p.parse_module();
    ParseResult {
        module,
        repairs: p.repairs,
        diags: p.diags,
    }
}

struct Parser {
    file: String,
    tokens: Vec<Token>,
    pos: usize,
    repairs: Vec<RepairReceipt>,
    diags: Vec<Diagnostic>,
    declared_scopes: Vec<BTreeSet<String>>,
}

impl Parser {
    fn push_scope(&mut self) {
        self.declared_scopes.push(BTreeSet::new());
    }

    fn pop_scope(&mut self) {
        self.declared_scopes.pop();
    }

    fn declare_var(&mut self, name: &str) {
        if let Some(top) = self.declared_scopes.last_mut() {
            top.insert(name.to_string());
        }
    }

    fn is_declared(&self, name: &str) -> bool {
        self.declared_scopes.iter().rev().any(|s| s.contains(name))
    }

    fn extract_mut_path(&self, expr: &Expr) -> Option<(String, Vec<PathSeg>)> {
        let (root, path) = extract_path_raw(expr)?;
        if self.is_declared(&root) {
            Some((root, path))
        } else {
            None
        }
    }
    fn prev_line(&self) -> usize {
        if self.pos > 0 {
            self.tokens[self.pos - 1].end_line
        } else {
            0
        }
    }

    fn peek(&self) -> &Token {
        self.tokens.get(self.pos).unwrap_or_else(|| self.tokens.last().unwrap())
    }

    fn peek_at(&self, offset: usize) -> &Token {
        self.tokens
            .get(self.pos + offset)
            .unwrap_or_else(|| self.tokens.last().unwrap())
    }

    fn bump(&mut self) -> Token {
        let tok = self.peek().clone();
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
        tok
    }

    fn at(&self, kind: &TokenKind) -> bool {
        &self.peek().kind == kind
    }

    fn eat(&mut self, kind: &TokenKind) -> bool {
        if self.at(kind) {
            self.bump();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, kind: &TokenKind, what: &str) -> bool {
        if self.at(kind) {
            self.bump();
            true
        } else {
            let sp = self.peek().span;
            self.diags.push(Diagnostic::error(
                "SYN001",
                &self.file,
                sp,
                format!("expected {}", what),
            ));
            false
        }
    }

    fn at_ident(&self, word: &str) -> bool {
        matches!(&self.peek().kind, TokenKind::Ident(s) if s == word)
    }

    fn is_ident_or_ctx_at(&self, offset: usize) -> bool {
        matches!(
            self.peek_at(offset).kind,
            TokenKind::Ident(_) | TokenKind::In | TokenKind::Type | TokenKind::Err
        )
    }

    fn parse_ident_or_ctx(&mut self, what: &str) -> Option<(String, Span)> {
        let tok = self.peek().clone();
        let name = match &tok.kind {
            TokenKind::Ident(s) => Some(s.clone()),
            TokenKind::In => Some("in".into()),
            TokenKind::Type => Some("type".into()),
            TokenKind::Err => Some("err".into()),
            _ => None,
        };
        if let Some(n) = name {
            self.bump();
            Some((n, tok.span))
        } else {
            self.diags.push(Diagnostic::error(
                "SYN002",
                &self.file,
                tok.span,
                format!("expected {}", what),
            ));
            None
        }
    }

    fn parse_module(&mut self) -> Module {
        let mut uses = Vec::new();
        let mut types = Vec::new();
        let mut fns = Vec::new();
        let mut cells = Vec::new();
        let mut wires = Vec::new();

        while !self.at(&TokenKind::Eof) {
            // Contextual Tier 1 top-level reflexes & 1-edit keyword typo repair
            if let TokenKind::Ident(w) = self.peek().kind.clone() {
                let sp = self.peek().span;
                if matches!(w.as_str(), "def" | "func" | "function") {
                    self.repairs.push(RepairReceipt {
                        line: sp.line,
                        from: w,
                        to: "fn".into(),
                        rule: "fn_reflex".into(),
                    });
                    self.tokens[self.pos].kind = TokenKind::Fn;
                } else if !matches!(w.as_str(), "cell" | "wire") {
                    let top_kws = ["use", "type", "fn", "cell", "wire"];
                    let matches: Vec<&str> = top_kws
                        .iter()
                        .copied()
                        .filter(|kw| edit_distance(&w, kw) == 1)
                        .collect();
                    if matches.len() == 1 {
                        let fixed = matches[0];
                        self.repairs.push(RepairReceipt {
                            line: sp.line,
                            from: w,
                            to: fixed.into(),
                            rule: "kw_typo".into(),
                        });
                        self.tokens[self.pos].kind = match fixed {
                            "use" => TokenKind::Use,
                            "type" => TokenKind::Type,
                            "fn" => TokenKind::Fn,
                            "cell" => TokenKind::Ident("cell".into()),
                            "wire" => TokenKind::Ident("wire".into()),
                            _ => unreachable!(),
                        };
                    }
                }
            }

            if self.at_ident("cell") {
                if let Some(c) = self.parse_cell_decl() {
                    cells.push(c);
                }
                continue;
            }
            if self.at_ident("wire") {
                if let Some(w) = self.parse_wire_decl() {
                    wires.push(w);
                }
                continue;
            }

            match self.peek().kind {
                TokenKind::Use => {
                    if let Some(u) = self.parse_use() {
                        uses.push(u);
                    }
                }
                TokenKind::Type => {
                    if let Some(t) = self.parse_type_decl() {
                        types.push(t);
                    }
                }
                TokenKind::Fn => {
                    if let Some(f) = self.parse_fn_decl() {
                        fns.push(f);
                    }
                }
                _ => {
                    let tok = self.bump();
                    self.diags.push(Diagnostic::error(
                        "SYN003",
                        &self.file,
                        tok.span,
                        "expected top-level declaration (use, type, fn, cell, wire)",
                    ));
                }
            }
        }

        Module {
            file: self.file.clone(),
            uses,
            types,
            fns,
            cells,
            wires,
        }
    }

    fn parse_use(&mut self) -> Option<UseDecl> {
        let span = self.bump().span;
        let path = match self.bump().kind {
            TokenKind::Str(s) => s,
            _ => {
                self.diags.push(Diagnostic::error(
                    "SYN004",
                    &self.file,
                    span,
                    "expected module path string after 'use'",
                ));
                return None;
            }
        };
        let mut names = Vec::new();
        if self.expect(&TokenKind::LBrace, "'{' after use path") {
            while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
                if let Some((n, _)) = self.parse_ident_or_ctx("imported symbol") {
                    names.push(n);
                } else {
                    self.bump();
                }
                self.eat(&TokenKind::Comma);
            }
            self.expect(&TokenKind::RBrace, "'}' closing use list");
        }
        Some(UseDecl { path, names, span })
    }

    fn parse_type_decl(&mut self) -> Option<TypeDecl> {
        let span = self.bump().span;
        let (name, _) = self.parse_ident_or_ctx("type name")?;
        self.expect(&TokenKind::Eq, "'=' in type declaration");
        let ty = self.parse_type_expr()?;
        Some(TypeDecl { name, ty, span })
    }

    fn parse_type_expr(&mut self) -> Option<TypeExpr> {
        let tok = self.peek().clone();
        let mut base = match tok.kind {
            TokenKind::LBrace => {
                self.bump();
                let mut fields = Vec::new();
                while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
                    let (fname, _) = self.parse_ident_or_ctx("field name")?;
                    self.expect(&TokenKind::Colon, "':' after field name");
                    let fty = self.parse_type_expr()?;
                    fields.push((fname, fty));
                    self.eat(&TokenKind::Comma);
                }
                self.expect(&TokenKind::RBrace, "'}' closing record type");
                TypeExpr::Record(fields)
            }
            TokenKind::Ident(ref name) => {
                let name = name.clone();
                self.bump();
                match name.as_str() {
                    "int" => {
                        let range = if self.eat(&TokenKind::LParen) {
                            let lo = self.parse_signed_int()?;
                            self.expect(&TokenKind::DotDot, "'..' in int range");
                            let hi = self.parse_signed_int()?;
                            self.expect(&TokenKind::RParen, "')' closing int range");
                            Some((lo, hi))
                        } else {
                            None
                        };
                        TypeExpr::Int(range)
                    }
                    "float" => TypeExpr::Float,
                    "bool" => TypeExpr::Bool,
                    "str" => {
                        let non_empty = if self.eat(&TokenKind::LParen) {
                            let mut ne = false;
                            if let TokenKind::Ident(c) = &self.peek().kind {
                                if c == "non_empty" {
                                    ne = true;
                                    self.bump();
                                }
                            }
                            self.expect(&TokenKind::RParen, "')' closing str constraint");
                            ne
                        } else {
                            false
                        };
                        TypeExpr::Str(non_empty)
                    }
                    "path" => TypeExpr::Path,
                    "any" => TypeExpr::Any,
                    "enum" => {
                        self.expect(&TokenKind::LParen, "'(' after enum");
                        self.eat(&TokenKind::Bar); // optional leading '|'
                        if self.at(&TokenKind::RParen) || self.at(&TokenKind::Eof) {
                            self.expect(&TokenKind::RParen, "')' closing enum");
                            TypeExpr::Enum(Vec::new())
                        } else if matches!(self.peek().kind, TokenKind::Str(_)) {
                            let mut vals = Vec::new();
                            while !self.at(&TokenKind::RParen) && !self.at(&TokenKind::Eof) {
                                let t = self.bump();
                                match t.kind {
                                    TokenKind::Str(s) => vals.push(s),
                                    TokenKind::Ident(_)
                                    | TokenKind::In
                                    | TokenKind::Type
                                    | TokenKind::Err => {
                                        self.diags.push(Diagnostic::error(
                                            "SYN005",
                                            &self.file,
                                            t.span,
                                            "cannot mix string literals and variant identifiers in enum",
                                        ));
                                    }
                                    _ => {
                                        self.diags.push(Diagnostic::error(
                                            "SYN005",
                                            &self.file,
                                            t.span,
                                            "expected string literal in enum",
                                        ));
                                    }
                                }
                                self.eat(&TokenKind::Bar);
                                self.eat(&TokenKind::Comma);
                            }
                            self.expect(&TokenKind::RParen, "')' closing enum");
                            TypeExpr::Enum(vals)
                        } else {
                            let mut variants = Vec::new();
                            let mut seen_names = BTreeSet::new();
                            while !self.at(&TokenKind::RParen) && !self.at(&TokenKind::Eof) {
                                if matches!(self.peek().kind, TokenKind::Str(_)) {
                                    let t = self.bump();
                                    self.diags.push(Diagnostic::error(
                                        "SYN005",
                                        &self.file,
                                        t.span,
                                        "cannot mix string literals and variant identifiers in enum",
                                    ));
                                    self.eat(&TokenKind::Bar);
                                    self.eat(&TokenKind::Comma);
                                    continue;
                                }
                                let Some((vname, vspan)) = self.parse_ident_or_ctx("enum variant name") else {
                                    self.bump();
                                    self.eat(&TokenKind::Bar);
                                    self.eat(&TokenKind::Comma);
                                    continue;
                                };
                                if !seen_names.insert(vname.clone()) {
                                    self.diags.push(Diagnostic::error(
                                        "SYN005",
                                        &self.file,
                                        vspan,
                                        format!("duplicate enum variant '{}'", vname),
                                    ));
                                }
                                let payload = if self.eat(&TokenKind::LParen) {
                                    let pty = self.parse_type_expr();
                                    self.expect(&TokenKind::RParen, "')' closing variant payload");
                                    pty
                                } else {
                                    None
                                };
                                variants.push(EnumVariant { name: vname, payload });
                                self.eat(&TokenKind::Bar);
                                self.eat(&TokenKind::Comma);
                            }
                            self.expect(&TokenKind::RParen, "')' closing enum");
                            TypeExpr::TaggedEnum(variants)
                        }
                    }
                    "list" => {
                        self.expect(&TokenKind::Lt, "'<' after list");
                        let inner = self.parse_type_expr()?;
                        self.expect(&TokenKind::Gt, "'>' closing list<T>");
                        TypeExpr::List(Box::new(inner))
                    }
                    "map" => {
                        self.expect(&TokenKind::Lt, "'<' after map");
                        let k = self.parse_type_expr()?;
                        self.expect(&TokenKind::Comma, "',' in map<K, V>");
                        let v = self.parse_type_expr()?;
                        self.expect(&TokenKind::Gt, "'>' closing map<K, V>");
                        TypeExpr::Map(Box::new(k), Box::new(v))
                    }
                    _ => TypeExpr::Named(name),
                }
            }
            _ => {
                self.diags.push(Diagnostic::error(
                    "SYN005",
                    &self.file,
                    tok.span,
                    "expected type expression",
                ));
                return None;
            }
        };

        loop {
            if self.eat(&TokenKind::Question) {
                base = TypeExpr::Optional(Box::new(base));
            } else if self.eat(&TokenKind::Bang) {
                base = TypeExpr::Fallible(Box::new(base));
            } else {
                break;
            }
        }
        Some(base)
    }

    fn parse_signed_int(&mut self) -> Option<i64> {
        let neg = self.eat(&TokenKind::Minus);
        let tok = self.bump();
        if let TokenKind::Int(v) = tok.kind {
            Some(if neg { -v } else { v })
        } else {
            self.diags.push(Diagnostic::error("SYN006", &self.file, tok.span, "expected integer bound"));
            None
        }
    }

    fn parse_fn_decl(&mut self) -> Option<FnDecl> {
        let span = self.bump().span;
        let (name, _) = self.parse_ident_or_ctx("function name")?;
        self.expect(&TokenKind::LParen, "'(' after fn name");
        let mut params = Vec::new();
        while !self.at(&TokenKind::RParen) && !self.at(&TokenKind::Eof) {
            let (pname, _) = self.parse_ident_or_ctx("param name")?;
            let pty = if self.eat(&TokenKind::Colon) {
                self.parse_type_expr().unwrap_or(TypeExpr::Any)
            } else {
                TypeExpr::Any
            };
            params.push((pname, pty));
            self.eat(&TokenKind::Comma);
        }
        self.expect(&TokenKind::RParen, "')' closing fn params");
        let ret_ty = if self.eat(&TokenKind::Arrow) {
            self.parse_type_expr()
        } else {
            None
        };
        self.push_scope();
        for (pname, _) in &params {
            self.declare_var(pname);
        }
        let body = self.parse_block();
        self.pop_scope();
        let body = body?;
        Some(FnDecl { name, params, ret_ty, body, span })
    }

    fn parse_field_specs(&mut self) -> Vec<FieldSpec> {
        let mut specs = Vec::new();
        if !self.expect(&TokenKind::LBrace, "'{' opening field block") {
            return specs;
        }
        while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
            let Some((name, span)) = self.parse_ident_or_ctx("field name") else {
                self.bump();
                continue;
            };
            self.expect(&TokenKind::Colon, "':' after field name");
            let ty = self.parse_type_expr().unwrap_or(TypeExpr::Any);
            let default = if self.eat(&TokenKind::Eq) {
                self.parse_expr()
            } else {
                None
            };
            specs.push(FieldSpec { name, ty, default, span });
            self.eat(&TokenKind::Comma);
        }
        self.expect(&TokenKind::RBrace, "'}' closing field block");
        specs
    }

    fn parse_cell_decl(&mut self) -> Option<CellDecl> {
        let span = self.bump().span;
        let (name, _) = self.parse_ident_or_ctx("cell name")?;
        self.expect(&TokenKind::LBrace, "'{' opening cell body");
        let mut caps = Vec::new();
        let mut inputs = Vec::new();
        let mut outputs = Vec::new();
        let mut run = None;

        while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
            if self.at_ident("cap") {
                let cap_tok = self.bump();
                let nxt = self.peek();
                let next_is_header = nxt.kind == TokenKind::In
                    || (matches!(&nxt.kind, TokenKind::Ident(s) if s == "out" || s == "run")
                        && self.peek_at(1).kind == TokenKind::LBrace);
                if nxt.span.line != cap_tok.span.line || next_is_header || !self.is_ident_or_ctx_at(0) {
                    self.diags.push(Diagnostic::error(
                        "SYN002",
                        &self.file,
                        nxt.span,
                        "expected capability name after 'cap'",
                    ));
                } else {
                    loop {
                        let Some((mut cap_name, csp)) = self.parse_ident_or_ctx("capability name") else {
                            break;
                        };
                        while self.eat(&TokenKind::Dot) {
                            if let Some((sub, _)) = self.parse_ident_or_ctx("capability sub-name") {
                                cap_name.push('.');
                                cap_name.push_str(&sub);
                            }
                        }
                        caps.push((cap_name, csp));
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                    }
                }
            } else if self.at(&TokenKind::In) {
                self.bump();
                inputs = self.parse_field_specs();
            } else if self.at_ident("out") && self.peek_at(1).kind == TokenKind::LBrace {
                self.bump();
                outputs = self.parse_field_specs();
            } else if self.at_ident("run") && self.peek_at(1).kind == TokenKind::LBrace {
                self.bump();
                self.push_scope();
                for inp in &inputs {
                    self.declare_var(&inp.name);
                }
                run = self.parse_block();
                self.pop_scope();
            } else {
                let tok = self.bump();
                self.diags.push(Diagnostic::error(
                    "SYN007",
                    &self.file,
                    tok.span,
                    "expected 'cap', 'in', 'out', or 'run' inside cell",
                ));
            }
        }
        self.expect(&TokenKind::RBrace, "'}' closing cell");
        let run = run.unwrap_or(Block { stmts: vec![], tail: None, span });
        Some(CellDecl { name, caps, inputs, outputs, run, span })
    }

    fn parse_wire_decl(&mut self) -> Option<WireDecl> {
        let span = self.bump().span;
        let (name, _) = self.parse_ident_or_ctx("wire name")?;
        self.expect(&TokenKind::LBrace, "'{' opening wire");
        let mut inputs = Vec::new();
        let mut outputs = Vec::new();
        let mut has_in = false;
        let mut has_out = false;
        let mut has_run = false;
        let mut stmts = Vec::new();
        let mut tail = None;

        self.push_scope();
        while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
            let same_hdr_line = self.peek().span.line == self.peek_at(1).span.line;
            if stmts.is_empty() && !has_in && self.at(&TokenKind::In) && self.peek_at(1).kind == TokenKind::LBrace && same_hdr_line {
                has_in = true;
                self.bump();
                inputs = self.parse_field_specs();
                for inp in &inputs {
                    self.declare_var(&inp.name);
                }
                continue;
            }
            if stmts.is_empty() && !has_out && self.at_ident("out") && self.peek_at(1).kind == TokenKind::LBrace && same_hdr_line {
                has_out = true;
                self.bump();
                outputs = self.parse_field_specs();
                continue;
            }
            if stmts.is_empty() && !has_run && self.at_ident("run") && self.peek_at(1).kind == TokenKind::LBrace && same_hdr_line {
                has_run = true;
                let sp = self.bump().span;
                self.repairs.push(RepairReceipt {
                    line: sp.line,
                    from: "run{...}".into(),
                    to: "...".into(),
                    rule: "wire_unwrap_run".into(),
                });
                if let Some(b) = self.parse_block() {
                    stmts.extend(b.stmts);
                    tail = b.tail;
                }
                continue;
            }
            if let Some(st) = self.parse_stmt() {
                if self.at(&TokenKind::RBrace) {
                    if let Stmt::Expr(e) = st {
                        tail = Some(Box::new(e));
                        break;
                    }
                }
                stmts.push(st);
            } else {
                self.bump();
            }
        }
        self.pop_scope();
        self.expect(&TokenKind::RBrace, "'}' closing wire");
        Some(WireDecl {
            name,
            inputs,
            outputs,
            body: Block { stmts, tail, span },
            span,
        })
    }

    fn parse_block(&mut self) -> Option<Block> {
        let span = self.peek().span;
        if !self.expect(&TokenKind::LBrace, "'{' opening block") {
            return None;
        }
        self.push_scope();
        let mut stmts = Vec::new();
        let mut tail = None;
        while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
            if let Some(st) = self.parse_stmt() {
                if self.at(&TokenKind::RBrace) {
                    if let Stmt::Expr(e) = st {
                        tail = Some(Box::new(e));
                        break;
                    }
                }
                stmts.push(st);
            } else {
                self.bump();
            }
        }
        self.pop_scope();
        self.expect(&TokenKind::RBrace, "'}' closing block");
        Some(Block { stmts, tail, span })
    }

    fn parse_stmt(&mut self) -> Option<Stmt> {
        // Contextual Tier 1 reflexes in statement position ONLY (never hijacks field/var names!)
        if let TokenKind::Ident(w) = self.peek().kind.clone() {
            let sp = self.peek().span;
            if matches!(w.as_str(), "const" | "var" | "val")
                && matches!(self.peek_at(1).kind, TokenKind::Ident(_))
                && matches!(self.peek_at(2).kind, TokenKind::Eq | TokenKind::Colon)
            {
                self.repairs.push(RepairReceipt {
                    line: sp.line,
                    from: w,
                    to: "let".into(),
                    rule: "let_reflex".into(),
                });
                self.tokens[self.pos].kind = TokenKind::Let;
            } else if w == "return"
                && !matches!(
                    self.peek_at(1).kind,
                    TokenKind::Eq | TokenKind::Dot | TokenKind::LParen | TokenKind::Comma | TokenKind::RBrace
                )
            {
                self.repairs.push(RepairReceipt {
                    line: sp.line,
                    from: "return".into(),
                    to: "ret".into(),
                    rule: "ret_reflex".into(),
                });
                self.tokens[self.pos].kind = TokenKind::Ret;
            }
        }

        match self.peek().kind {
            TokenKind::Let => {
                let span = self.bump().span;
                let mutable = self.eat(&TokenKind::Mut);
                let (name, _) = self.parse_ident_or_ctx("variable name")?;
                let ty = if self.eat(&TokenKind::Colon) {
                    self.parse_type_expr()
                } else {
                    None
                };
                self.expect(&TokenKind::Eq, "'=' in let binding");
                let value = self.parse_expr()?;
                self.declare_var(&name);
                Some(Stmt::Let { name, mutable, ty, value, span })
            }
            TokenKind::Ret => {
                let span = self.bump().span;
                let value = self.parse_expr()?;
                Some(Stmt::Ret { value, span })
            }
            TokenKind::For => {
                let span = self.bump().span;
                let (var, _) = self.parse_ident_or_ctx("loop variable")?;
                self.expect(&TokenKind::In, "'in' in for loop");
                let iter = self.parse_expr()?;
                self.push_scope();
                self.declare_var(&var);
                let body = self.parse_block();
                self.pop_scope();
                let body = body?;
                Some(Stmt::For { var, iter, body, span })
            }
            TokenKind::While => {
                let span = self.bump().span;
                let cond = self.parse_expr()?;
                let body = self.parse_block()?;
                Some(Stmt::While { cond, body, span })
            }
            TokenKind::Break => {
                let span = self.bump().span;
                Some(Stmt::Break { span })
            }
            TokenKind::Continue => {
                let span = self.bump().span;
                Some(Stmt::Continue { span })
            }
            _ => {
                // Reassignment `x = expr` if `x` is already declared, else Tier 1 `implicit_let` reflex
                if let TokenKind::Ident(_) = self.peek().kind {
                    if self.peek_at(1).kind == TokenKind::Eq {
                        let tok = self.bump();
                        let name = match tok.kind {
                            TokenKind::Ident(s) => s,
                            _ => unreachable!(),
                        };
                        self.bump(); // '='
                        let value = self.parse_expr()?;
                        if self.is_declared(&name) {
                            return Some(Stmt::Assign { name, path: Vec::new(), value, span: tok.span });
                        }
                        self.repairs.push(RepairReceipt {
                            line: tok.span.line,
                            from: format!("{}=", name),
                            to: format!("let {}=", name),
                            rule: "implicit_let".into(),
                        });
                        self.declare_var(&name);
                        return Some(Stmt::Let { name, mutable: false, ty: None, value, span: tok.span });
                    }
                }
                let e = self.parse_expr()?;
                // Path / index assignment: `ident ( .field | [expr] )+ = rhs`
                if self.at(&TokenKind::Eq) {
                    if let Some((root, mut path)) = extract_path_raw(&e) {
                        if !path.is_empty() {
                            self.bump(); // '='
                            let value = self.parse_expr()?;
                            if path.len() == 1 && matches!(path[0], PathSeg::Index(_)) {
                                let PathSeg::Index(index) = path.pop().unwrap() else {
                                    unreachable!()
                                };
                                return Some(Stmt::IndexAssign {
                                    target: root,
                                    index,
                                    value,
                                    span: e.span,
                                });
                            }
                            return Some(Stmt::Assign {
                                name: root,
                                path,
                                value,
                                span: e.span,
                            });
                        }
                    }
                }
                // Local mutable list append `path.push(v)` (Tier 1 synonym: `path.append(v)` on declared non-`fs` var with 1 positional arg)
                let push_candidate = match &e.kind {
                    ExprKind::Call { callee, type_arg: None, args } => {
                        if let ExprKind::Field { target, field } = &callee.kind {
                            if let Some((root, path)) = self.extract_mut_path(target) {
                                if field == "push" {
                                    Some((root, path, false))
                                } else if field == "append"
                                    && root != "fs"
                                    && args.len() == 1
                                    && args[0].name.is_none()
                                {
                                    Some((root, path, true))
                                } else {
                                    None
                                }
                            } else {
                                None
                            }
                        } else {
                            None
                        }
                    }
                    _ => None,
                };
                if let Some((target, path, is_append_syn)) = push_candidate {
                    let span = e.span;
                    let ExprKind::Call { args, .. } = e.kind else {
                        unreachable!()
                    };
                    if is_append_syn {
                        let pstr = fmt_mut_path(&target, &path);
                        self.repairs.push(RepairReceipt {
                            line: span.line,
                            from: format!("{}.append(...)", pstr),
                            to: format!("{}.push(...)", pstr),
                            rule: "std_synonym".into(),
                        });
                    }
                    let value = if args.len() == 1 && args[0].name.is_none() {
                        args.into_iter().next().unwrap().value
                    } else {
                        let pstr = fmt_mut_path(&target, &path);
                        self.diags.push(Diagnostic::error(
                            "SYN011",
                            &self.file,
                            span,
                            format!("'{}.push(value)' expects 1 positional argument", pstr),
                        ));
                        args.into_iter()
                            .next()
                            .map(|a| a.value)
                            .unwrap_or(Expr { kind: ExprKind::None, span })
                    };
                    return Some(Stmt::Push { target, path, value, span });
                }
                Some(Stmt::Expr(e))
            }
        }
    }

    fn parse_expr(&mut self) -> Option<Expr> {
        self.parse_bp(1)
    }

    fn infix_bp(kind: &TokenKind) -> Option<(u8, u8, BinOp)> {
        match kind {
            TokenKind::BangQ => Some((3, 4, BinOp::ErrFallback)),
            TokenKind::QuestionQ => Some((3, 4, BinOp::Coalesce)),
            TokenKind::OrOr => Some((5, 6, BinOp::Or)),
            TokenKind::AndAnd => Some((7, 8, BinOp::And)),
            TokenKind::EqEq => Some((9, 10, BinOp::Eq)),
            TokenKind::BangEq => Some((9, 10, BinOp::Ne)),
            TokenKind::Lt => Some((11, 12, BinOp::Lt)),
            TokenKind::Le => Some((11, 12, BinOp::Le)),
            TokenKind::Gt => Some((11, 12, BinOp::Gt)),
            TokenKind::Ge => Some((11, 12, BinOp::Ge)),
            TokenKind::Plus => Some((13, 14, BinOp::Add)),
            TokenKind::Minus => Some((13, 14, BinOp::Sub)),
            TokenKind::Star => Some((15, 16, BinOp::Mul)),
            TokenKind::Slash => Some((15, 16, BinOp::Div)),
            TokenKind::Percent => Some((15, 16, BinOp::Mod)),
            // Pipe binds tighter than arithmetic, comparisons, logic, ?? and !? so `xs |> sum() > 0` and `p |> fs.read() !? ""` work naturally!
            TokenKind::Pipe => Some((17, 18, BinOp::Pipe)),
            _ => None,
        }
    }

    fn parse_bp(&mut self, min_bp: u8) -> Option<Expr> {
        let mut lhs = self.parse_prefix()?;

        loop {
            // Postfix operators: `.`, `[`, `(`, `<T>(`, `?`
            if self.eat(&TokenKind::Dot) {
                let (field, fsp) = self.parse_ident_or_ctx("field name")?;
                if (field == "pop" || field == "remove")
                    && self.at(&TokenKind::LParen)
                    && self.peek().span.line == self.prev_line()
                {
                    if let Some((target, path)) = self.extract_mut_path(&lhs) {
                        if field == "pop" {
                            let args = self.parse_call_args()?;
                            if !args.is_empty() {
                                let pstr = fmt_mut_path(&target, &path);
                                self.diags.push(Diagnostic::error(
                                    "SYN011",
                                    &self.file,
                                    fsp,
                                    format!("'{}.pop()' takes no arguments", pstr),
                                ));
                            }
                            lhs = Expr {
                                span: lhs.span,
                                kind: ExprKind::Pop { target, path },
                            };
                            continue;
                        }
                        if field == "remove" {
                            let args = self.parse_call_args()?;
                            let key = if args.len() == 1 && args[0].name.is_none() {
                                args.into_iter().next().unwrap().value
                            } else {
                                let pstr = fmt_mut_path(&target, &path);
                                self.diags.push(Diagnostic::error(
                                    "SYN011",
                                    &self.file,
                                    fsp,
                                    format!("'{}.remove(key)' expects 1 positional key argument", pstr),
                                ));
                                args.into_iter()
                                    .next()
                                    .map(|a| a.value)
                                    .unwrap_or(Expr { kind: ExprKind::None, span: fsp })
                            };
                            lhs = Expr {
                                span: lhs.span,
                                kind: ExprKind::Remove {
                                    target,
                                    path,
                                    key: Box::new(key),
                                },
                            };
                            continue;
                        }
                    }
                }
                lhs = Expr {
                    span: Span::new(lhs.span.line, lhs.span.col, lhs.span.offset, fsp.offset + fsp.len - lhs.span.offset),
                    kind: ExprKind::Field { target: Box::new(lhs), field },
                };
                continue;
            }
            if self.at(&TokenKind::LBracket) && self.peek().span.line == self.prev_line() {
                self.bump();
                if self.eat(&TokenKind::DotDot) {
                    let end = if self.at(&TokenKind::RBracket) {
                        None
                    } else {
                        Some(Box::new(self.parse_expr()?))
                    };
                    self.expect(&TokenKind::RBracket, "']' closing slice");
                    lhs = Expr {
                        span: lhs.span,
                        kind: ExprKind::Slice { target: Box::new(lhs), start: None, end },
                    };
                } else {
                    let first = self.parse_expr()?;
                    if self.eat(&TokenKind::DotDot) {
                        let end = if self.at(&TokenKind::RBracket) {
                            None
                        } else {
                            Some(Box::new(self.parse_expr()?))
                        };
                        self.expect(&TokenKind::RBracket, "']' closing slice");
                        lhs = Expr {
                            span: lhs.span,
                            kind: ExprKind::Slice {
                                target: Box::new(lhs),
                                start: Some(Box::new(first)),
                                end,
                            },
                        };
                    } else {
                        self.expect(&TokenKind::RBracket, "']' closing index");
                        lhs = Expr {
                            span: lhs.span,
                            kind: ExprKind::Index { target: Box::new(lhs), index: Box::new(first) },
                        };
                    }
                }
                continue;
            }
            if self.eat(&TokenKind::Question) {
                lhs = Expr {
                    span: lhs.span,
                    kind: ExprKind::Try(Box::new(lhs)),
                };
                continue;
            }
            if self.at(&TokenKind::Lt) && self.peek().span.line == self.prev_line() && self.looks_like_generic_call() {
                self.bump(); // <
                let targ = self.parse_type_expr();
                self.expect(&TokenKind::Gt, "'>' closing type arg");
                let args = self.parse_call_args()?;
                lhs = Expr {
                    span: lhs.span,
                    kind: ExprKind::Call { callee: Box::new(lhs), type_arg: targ, args },
                };
                continue;
            }
            if self.at(&TokenKind::LParen) && self.peek().span.line == self.prev_line() {
                let args = self.parse_call_args()?;
                if let ExprKind::Ident(ref name) = lhs.kind {
                    if name == "len" && !self.is_declared("len") && args.len() == 1 && args[0].name.is_none() {
                        let line = lhs.span.line;
                        self.repairs.push(RepairReceipt {
                            line,
                            from: "len(x)".into(),
                            to: "x.len".into(),
                            rule: "std_synonym".into(),
                        });
                        lhs = Expr {
                            span: lhs.span,
                            kind: ExprKind::Field {
                                target: Box::new(args.into_iter().next().unwrap().value),
                                field: "len".into(),
                            },
                        };
                        continue;
                    }
                }
                lhs = Expr {
                    span: lhs.span,
                    kind: ExprKind::Call { callee: Box::new(lhs), type_arg: None, args },
                };
                continue;
            }

            // Contextual Tier 1 infix reflexes: `and` -> `&&`, `or` -> `||`
            if let TokenKind::Ident(ref w) = self.peek().kind {
                if (w == "and" || w == "or")
                    && !self.is_declared(w)
                    && !matches!(
                        self.peek_at(1).kind,
                        TokenKind::Eq
                            | TokenKind::RBrace
                            | TokenKind::RParen
                            | TokenKind::RBracket
                            | TokenKind::Comma
                            | TokenKind::Eof
                    )
                {
                    let w_owned = w.clone();
                    let sp = self.peek().span;
                    let (fixed_kind, to_str) = if w_owned == "and" {
                        (TokenKind::AndAnd, "&&")
                    } else {
                        (TokenKind::OrOr, "||")
                    };
                    self.repairs.push(RepairReceipt {
                        line: sp.line,
                        from: w_owned,
                        to: to_str.into(),
                        rule: "logic_reflex".into(),
                    });
                    self.tokens[self.pos].kind = fixed_kind;
                }
            }

            let Some((lbp, rbp, op)) = Self::infix_bp(&self.peek().kind) else {
                break;
            };
            if lbp < min_bp {
                break;
            }
            self.bump();
            let rhs = self.parse_bp(rbp)?;
            let span = lhs.span;
            lhs = Expr {
                kind: ExprKind::Binary { op, left: Box::new(lhs), right: Box::new(rhs) },
                span,
            };
        }

        Some(lhs)
    }

    fn looks_like_generic_call(&self) -> bool {
        if !self.at(&TokenKind::Lt) {
            return false;
        }
        let mut angle_depth = 0usize;
        let mut paren_depth = 0usize;
        let mut bracket_depth = 0usize;
        let mut brace_depth = 0usize;
        let mut k = 0usize;
        while self.pos + k < self.tokens.len() {
            let nested = paren_depth > 0 || bracket_depth > 0 || brace_depth > 0;
            match self.peek_at(k).kind {
                TokenKind::LParen => paren_depth += 1,
                TokenKind::RParen => {
                    if paren_depth == 0 {
                        return false;
                    }
                    paren_depth -= 1;
                }
                TokenKind::LBracket => bracket_depth += 1,
                TokenKind::RBracket => {
                    if bracket_depth == 0 {
                        return false;
                    }
                    bracket_depth -= 1;
                }
                TokenKind::LBrace => brace_depth += 1,
                TokenKind::RBrace => {
                    if brace_depth == 0 {
                        return false;
                    }
                    brace_depth -= 1;
                }
                TokenKind::Lt if !nested => angle_depth += 1,
                TokenKind::Gt if !nested => {
                    angle_depth = angle_depth.saturating_sub(1);
                    if angle_depth == 0 {
                        return self.peek_at(k + 1).kind == TokenKind::LParen;
                    }
                }
                // Expression-only tokens cannot appear inside a type argument
                TokenKind::AndAnd
                | TokenKind::OrOr
                | TokenKind::EqEq
                | TokenKind::BangEq
                | TokenKind::Le
                | TokenKind::Ge
                | TokenKind::Plus
                | TokenKind::Minus
                | TokenKind::Star
                | TokenKind::Slash
                | TokenKind::Percent
                | TokenKind::Pipe
                | TokenKind::FatArrow
                | TokenKind::QuestionQ
                | TokenKind::BangQ
                | TokenKind::Eq
                | TokenKind::Eof => return false,
                _ => {}
            }
            k += 1;
            if k > 40 {
                return false;
            }
        }
        false
    }

    fn parse_call_args(&mut self) -> Option<Vec<CallArg>> {
        self.expect(&TokenKind::LParen, "'(' opening call args");
        let mut args = Vec::new();
        while !self.at(&TokenKind::RParen) && !self.at(&TokenKind::Eof) {
            let is_named = matches!(
                self.peek().kind,
                TokenKind::Ident(_)
                    | TokenKind::In
                    | TokenKind::Type
                    | TokenKind::Err
            ) && self.peek_at(1).kind == TokenKind::Colon;

            if is_named {
                let (name, span) = self.parse_ident_or_ctx("arg name")?;
                self.bump(); // ':'
                let value = if self.at(&TokenKind::Comma) || self.at(&TokenKind::RParen) {
                    Expr { kind: ExprKind::Ident(name.clone()), span }
                } else {
                    self.parse_expr()?
                };
                args.push(CallArg { name: Some(name), value, span });
            } else {
                let value = self.parse_expr()?;
                let span = value.span;
                args.push(CallArg { name: None, value, span });
            }
            self.eat(&TokenKind::Comma);
        }
        self.expect(&TokenKind::RParen, "')' closing call args");
        Some(args)
    }

    fn parse_prefix(&mut self) -> Option<Expr> {
        let tok = self.peek().clone();
        match tok.kind {
            TokenKind::Int(v) => {
                self.bump();
                Some(Expr { kind: ExprKind::Int(v), span: tok.span })
            }
            TokenKind::Float(v) => {
                self.bump();
                Some(Expr { kind: ExprKind::Float(v), span: tok.span })
            }
            TokenKind::True => {
                self.bump();
                Some(Expr { kind: ExprKind::Bool(true), span: tok.span })
            }
            TokenKind::False => {
                self.bump();
                Some(Expr { kind: ExprKind::Bool(false), span: tok.span })
            }
            TokenKind::None => {
                self.bump();
                Some(Expr { kind: ExprKind::None, span: tok.span })
            }
            TokenKind::Str(s) => {
                self.bump();
                Some(Expr { kind: ExprKind::Str(s), span: tok.span })
            }
            TokenKind::FStr(segs) => {
                self.bump();
                let mut parts = Vec::new();
                for seg in segs {
                    match seg {
                        FStrSegment::Lit(s) => parts.push(FStrPart::Lit(s)),
                        FStrSegment::ExprSrc(esrc, eline, ecol, eoff) => {
                            let sub_lex = lex(&self.file, &esrc);
                            for mut r in sub_lex.repairs {
                                r.line = eline + r.line.saturating_sub(1);
                                self.repairs.push(r);
                            }
                            for mut d in sub_lex.diags {
                                let orig_line = d.line;
                                d.line = eline + orig_line.saturating_sub(1);
                                if orig_line == 1 {
                                    d.col = ecol + d.col.saturating_sub(1);
                                }
                                self.diags.push(d);
                            }
                            let mut sub_p = Parser {
                                file: self.file.clone(),
                                tokens: sub_lex.tokens,
                                pos: 0,
                                repairs: Vec::new(),
                                diags: Vec::new(),
                                declared_scopes: self.declared_scopes.clone(),
                            };
                            if let Some(mut sub_expr) = sub_p.parse_expr() {
                                if !sub_p.at(&TokenKind::Eof) {
                                    self.diags.push(Diagnostic::error(
                                        "SYN010",
                                        &self.file,
                                        tok.span,
                                        "unexpected trailing tokens in f-string interpolation",
                                    ));
                                }
                                shift_expr_spans(&mut sub_expr, eline.saturating_sub(1), ecol, eoff);
                                parts.push(FStrPart::Expr(sub_expr));
                            }
                            for mut r in sub_p.repairs {
                                r.line = eline + r.line.saturating_sub(1);
                                self.repairs.push(r);
                            }
                            for mut d in sub_p.diags {
                                let orig_line = d.line;
                                d.line = eline + orig_line.saturating_sub(1);
                                if orig_line == 1 {
                                    d.col = ecol + d.col.saturating_sub(1);
                                }
                                self.diags.push(d);
                            }
                        }
                    }
                }
                Some(Expr { kind: ExprKind::FStr(parts), span: tok.span })
            }
            TokenKind::Bang => {
                self.bump();
                let e = self.parse_bp(19)?;
                Some(Expr { kind: ExprKind::Unary { op: UnaryOp::Not, expr: Box::new(e) }, span: tok.span })
            }
            TokenKind::Minus => {
                self.bump();
                let e = self.parse_bp(19)?;
                Some(Expr { kind: ExprKind::Unary { op: UnaryOp::Neg, expr: Box::new(e) }, span: tok.span })
            }
            TokenKind::Err => {
                self.bump();
                self.expect(&TokenKind::LParen, "'(' after err");
                let code = self.parse_expr()?;
                let detail = if self.eat(&TokenKind::Comma) {
                    Some(Box::new(self.parse_expr()?))
                } else {
                    None
                };
                self.expect(&TokenKind::RParen, "')' closing err(...)");
                Some(Expr { kind: ExprKind::ErrVal { code: Box::new(code), detail }, span: tok.span })
            }
            TokenKind::If => {
                self.bump();
                let cond = self.parse_expr()?;
                let then_block = self.parse_block()?;
                let else_block = if self.eat(&TokenKind::Else) {
                    if self.at(&TokenKind::If) {
                        let nested = self.parse_prefix()?;
                        let sp = nested.span;
                        Some(Block { stmts: vec![], tail: Some(Box::new(nested)), span: sp })
                    } else {
                        self.parse_block()
                    }
                } else if matches!(&self.peek().kind, TokenKind::Ident(w) if w == "elif") {
                    // Contextual Tier 1 reflex: `elif` -> `else if`
                    let sp = self.bump().span;
                    self.repairs.push(RepairReceipt {
                        line: sp.line,
                        from: "elif".into(),
                        to: "else if".into(),
                        rule: "elif_reflex".into(),
                    });
                    let nested = self.parse_if_after_kw(sp)?;
                    Some(Block { stmts: vec![], tail: Some(Box::new(nested)), span: sp })
                } else {
                    None
                };
                Some(Expr {
                    kind: ExprKind::If { cond: Box::new(cond), then_block, else_block },
                    span: tok.span,
                })
            }
            TokenKind::Match => {
                self.bump();
                let subject = self.parse_expr()?;
                self.expect(&TokenKind::LBrace, "'{' opening match");
                let mut arms = Vec::new();
                while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
                    let arm_span = self.peek().span;
                    let pat = self.parse_match_pat()?;
                    self.expect(&TokenKind::FatArrow, "'=>' in match arm");
                    self.push_scope();
                    match &pat {
                        MatchPat::Ok(b) | MatchPat::Err(b) | MatchPat::Some(b) => {
                            self.declare_var(b);
                        }
                        MatchPat::Variant { bind: Some(b), .. } if b != "_" => {
                            self.declare_var(b);
                        }
                        _ => {}
                    }
                    let body = self.parse_expr();
                    self.pop_scope();
                    let body = body?;
                    arms.push(MatchArm { pat, body, span: arm_span });
                    self.eat(&TokenKind::Comma);
                }
                self.expect(&TokenKind::RBrace, "'}' closing match");
                Some(Expr { kind: ExprKind::Match { subject: Box::new(subject), arms }, span: tok.span })
            }
            TokenKind::LBracket => {
                self.bump();
                let mut items = Vec::new();
                while !self.at(&TokenKind::RBracket) && !self.at(&TokenKind::Eof) {
                    items.push(self.parse_expr()?);
                    self.eat(&TokenKind::Comma);
                }
                self.expect(&TokenKind::RBracket, "']' closing list");
                Some(Expr { kind: ExprKind::List(items), span: tok.span })
            }
            TokenKind::LBrace => {
                if self.looks_like_record_lit() {
                    self.bump();
                    let mut fields = Vec::new();
                    while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
                        if self.eat(&TokenKind::DotDotDot) {
                            let spread_expr = self.parse_expr()?;
                            fields.push(RecordEntry::Spread(spread_expr));
                            self.eat(&TokenKind::Comma);
                            continue;
                        }
                        let (k, ksp, was_str) = if let TokenKind::Str(s) = &self.peek().kind {
                            let s = s.clone();
                            let sp = self.bump().span;
                            (s, sp, true)
                        } else {
                            let (n, sp) = self.parse_ident_or_ctx("record field")?;
                            (n, sp, false)
                        };
                        self.expect(&TokenKind::Colon, "':' in record literal");
                        let v = if !was_str && (self.at(&TokenKind::Comma) || self.at(&TokenKind::RBrace)) {
                            Expr { kind: ExprKind::Ident(k.clone()), span: ksp }
                        } else {
                            self.parse_expr()?
                        };
                        fields.push(RecordEntry::Field(k, v));
                        self.eat(&TokenKind::Comma);
                    }
                    self.expect(&TokenKind::RBrace, "'}' closing record");
                    Some(Expr { kind: ExprKind::Record(fields), span: tok.span })
                } else {
                    let b = self.parse_block()?;
                    Some(Expr { kind: ExprKind::Block(b), span: tok.span })
                }
            }
            TokenKind::LParen => {
                if self.looks_like_paren_lambda() {
                    self.bump(); // '('
                    let mut params = Vec::new();
                    while !self.at(&TokenKind::RParen) && !self.at(&TokenKind::Eof) {
                        let (p, _) = self.parse_ident_or_ctx("lambda param")?;
                        params.push(p);
                        self.eat(&TokenKind::Comma);
                    }
                    self.expect(&TokenKind::RParen, "')' closing lambda params");
                    self.expect(&TokenKind::FatArrow, "'=>' in lambda");
                    self.push_scope();
                    for p in &params {
                        self.declare_var(p);
                    }
                    let body = self.parse_expr();
                    self.pop_scope();
                    let body = body?;
                    Some(Expr { kind: ExprKind::Lambda { params, body: Box::new(body) }, span: tok.span })
                } else {
                    self.bump();
                    let inner = self.parse_expr()?;
                    self.expect(&TokenKind::RParen, "')' closing grouped expr");
                    Some(inner)
                }
            }
            TokenKind::Ident(s) => {
                // Contextual Tier 1 prefix reflexes: True/False/None/null/nil and prefix `not expr`
                if s == "True" || s == "False" {
                    let b = s == "True";
                    self.bump();
                    self.repairs.push(RepairReceipt {
                        line: tok.span.line,
                        from: s,
                        to: b.to_string(),
                        rule: "bool_reflex".into(),
                    });
                    return Some(Expr { kind: ExprKind::Bool(b), span: tok.span });
                }
                if matches!(s.as_str(), "None" | "null" | "nil") {
                    self.bump();
                    self.repairs.push(RepairReceipt {
                        line: tok.span.line,
                        from: s,
                        to: "none".into(),
                        rule: "none_reflex".into(),
                    });
                    return Some(Expr { kind: ExprKind::None, span: tok.span });
                }
                if s == "not"
                    && matches!(
                        self.peek_at(1).kind,
                        TokenKind::Ident(_)
                            | TokenKind::True
                            | TokenKind::False
                            | TokenKind::LParen
                            | TokenKind::Bang
                    )
                {
                    self.bump();
                    self.repairs.push(RepairReceipt {
                        line: tok.span.line,
                        from: "not".into(),
                        to: "!".into(),
                        rule: "logic_reflex".into(),
                    });
                    let e = self.parse_bp(19)?;
                    return Some(Expr {
                        kind: ExprKind::Unary { op: UnaryOp::Not, expr: Box::new(e) },
                        span: tok.span,
                    });
                }

                if self.peek_at(1).kind == TokenKind::FatArrow {
                    self.bump();
                    self.bump(); // =>
                    self.push_scope();
                    self.declare_var(&s);
                    let body = self.parse_expr();
                    self.pop_scope();
                    let body = body?;
                    Some(Expr { kind: ExprKind::Lambda { params: vec![s], body: Box::new(body) }, span: tok.span })
                } else {
                    self.bump();
                    Some(Expr { kind: ExprKind::Ident(s), span: tok.span })
                }
            }
            _ => {
                self.diags.push(Diagnostic::error(
                    "SYN008",
                    &self.file,
                    tok.span,
                    "unexpected token in expression",
                ));
                None
            }
        }
    }

    fn parse_if_after_kw(&mut self, span: Span) -> Option<Expr> {
        let cond = self.parse_expr()?;
        let then_block = self.parse_block()?;
        let else_block = if self.eat(&TokenKind::Else) {
            if self.at(&TokenKind::If) {
                let nested = self.parse_prefix()?;
                let sp = nested.span;
                Some(Block { stmts: vec![], tail: Some(Box::new(nested)), span: sp })
            } else {
                self.parse_block()
            }
        } else if matches!(&self.peek().kind, TokenKind::Ident(w) if w == "elif") {
            let sp = self.bump().span;
            self.repairs.push(RepairReceipt {
                line: sp.line,
                from: "elif".into(),
                to: "else if".into(),
                rule: "elif_reflex".into(),
            });
            let nested = self.parse_if_after_kw(sp)?;
            Some(Block { stmts: vec![], tail: Some(Box::new(nested)), span: sp })
        } else {
            None
        };
        Some(Expr {
            kind: ExprKind::If { cond: Box::new(cond), then_block, else_block },
            span,
        })
    }

    fn looks_like_record_lit(&self) -> bool {
        if self.peek_at(1).kind == TokenKind::RBrace
            || self.peek_at(1).kind == TokenKind::DotDotDot
        {
            return true;
        }
        let first_is_key = matches!(
            self.peek_at(1).kind,
            TokenKind::Ident(_)
                | TokenKind::Str(_)
                | TokenKind::In
                | TokenKind::Type
                | TokenKind::Err
        );
        first_is_key && self.peek_at(2).kind == TokenKind::Colon
    }

    fn looks_like_paren_lambda(&self) -> bool {
        let mut k = 1usize;
        if self.peek_at(k).kind == TokenKind::RParen {
            return self.peek_at(k + 1).kind == TokenKind::FatArrow;
        }
        loop {
            if !matches!(self.peek_at(k).kind, TokenKind::Ident(_)) {
                return false;
            }
            k += 1;
            if self.peek_at(k).kind == TokenKind::Comma {
                k += 1;
                continue;
            }
            return self.peek_at(k).kind == TokenKind::RParen
                && self.peek_at(k + 1).kind == TokenKind::FatArrow;
        }
    }

    fn parse_match_pat(&mut self) -> Option<MatchPat> {
        let tok = self.bump();
        match tok.kind {
            TokenKind::None => Some(MatchPat::None),
            TokenKind::True => Some(MatchPat::Bool(true)),
            TokenKind::False => Some(MatchPat::Bool(false)),
            TokenKind::Int(v) => Some(MatchPat::Int(v)),
            TokenKind::Minus => {
                let next = self.bump();
                if let TokenKind::Int(v) = next.kind {
                    Some(MatchPat::Int(-v))
                } else {
                    self.diags.push(Diagnostic::error(
                        "SYN009",
                        &self.file,
                        next.span,
                        "expected integer after '-' in match pattern",
                    ));
                    None
                }
            }
            TokenKind::Str(s) => Some(MatchPat::Str(s)),
            TokenKind::Err => {
                self.expect(&TokenKind::LParen, "'(' after err pattern");
                let (v, _) = self.parse_ident_or_ctx("err binding")?;
                self.expect(&TokenKind::RParen, "')' closing err pattern");
                Some(MatchPat::Err(v))
            }
            TokenKind::Ident(s) => {
                if s != "_" && self.eat(&TokenKind::Dot) {
                    let (variant, _) = self.parse_ident_or_ctx("variant name")?;
                    let bind = if self.eat(&TokenKind::LParen) {
                        let (b, _) = self.parse_ident_or_ctx("variant binding")?;
                        self.expect(&TokenKind::RParen, "')' closing variant pattern");
                        Some(b)
                    } else {
                        None
                    };
                    Some(MatchPat::Variant {
                        enum_name: s,
                        variant,
                        bind,
                    })
                } else {
                    match s.as_str() {
                        "_" => Some(MatchPat::Wild),
                        "ok" => {
                            self.expect(&TokenKind::LParen, "'(' after ok pattern");
                            let (v, _) = self.parse_ident_or_ctx("ok binding")?;
                            self.expect(&TokenKind::RParen, "')' closing ok pattern");
                            Some(MatchPat::Ok(v))
                        }
                        "some" => {
                            self.expect(&TokenKind::LParen, "'(' after some pattern");
                            let (v, _) = self.parse_ident_or_ctx("some binding")?;
                            self.expect(&TokenKind::RParen, "')' closing some pattern");
                            Some(MatchPat::Some(v))
                        }
                        _ => {
                            self.diags.push(Diagnostic::error(
                                "SYN009",
                                &self.file,
                                tok.span,
                                format!("unknown match pattern '{}'", s),
                            ));
                            None
                        }
                    }
                }
            }
            _ => {
                self.diags.push(Diagnostic::error("SYN009", &self.file, tok.span, "invalid match pattern"));
                None
            }
        }
    }
}

fn extract_path_raw(expr: &Expr) -> Option<(String, Vec<PathSeg>)> {
    let mut rev_segs = Vec::new();
    let mut cur = expr;
    loop {
        match &cur.kind {
            ExprKind::Ident(name) => {
                rev_segs.reverse();
                return Some((name.clone(), rev_segs));
            }
            ExprKind::Field { target, field } => {
                rev_segs.push(PathSeg::Field(field.clone()));
                cur = target;
            }
            ExprKind::Index { target, index } => {
                rev_segs.push(PathSeg::Index((**index).clone()));
                cur = target;
            }
            _ => return None,
        }
    }
}

fn fmt_mut_path(root: &str, path: &[PathSeg]) -> String {
    let mut s = root.to_string();
    for seg in path {
        match seg {
            PathSeg::Field(f) => {
                s.push('.');
                s.push_str(f);
            }
            PathSeg::Index(idx) => {
                s.push('[');
                s.push_str(&fmt_expr(idx));
                s.push(']');
            }
        }
    }
    s
}

/// Shared Dado string literal escaper (guaranteed round-trip with `lexer.rs`).
pub fn escape_dado_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Canonical source pretty-printer used by `dado fix` (precedence-preserving & float-safe).
pub fn format_module(m: &Module) -> String {
    let mut out = String::new();
    for u in &m.uses {
        out.push_str(&format!("use {} {{ {} }}\n", escape_dado_str(&u.path), u.names.join(", ")));
    }
    if !m.uses.is_empty() {
        out.push('\n');
    }
    for t in &m.types {
        out.push_str(&format!("type {} = {}\n", t.name, fmt_type(&t.ty)));
    }
    if !m.types.is_empty() {
        out.push('\n');
    }
    for f in &m.fns {
        let ps = f
            .params
            .iter()
            .map(|(n, ty)| format!("{}: {}", n, fmt_type(ty)))
            .collect::<Vec<_>>()
            .join(", ");
        let rt = f
            .ret_ty
            .as_ref()
            .map(|t| format!(" -> {}", fmt_type(t)))
            .unwrap_or_default();
        out.push_str(&format!("fn {}({}){} {{\n", f.name, ps, rt));
        fmt_block_inner(&f.body, 2, &mut out);
        out.push_str("}\n\n");
    }
    for c in &m.cells {
        out.push_str(&format!("cell {} {{\n", c.name));
        if !c.caps.is_empty() {
            let cs = c.caps.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>().join(", ");
            out.push_str(&format!("  cap {}\n", cs));
        }
        if !c.inputs.is_empty() {
            out.push_str("  in  { ");
            out.push_str(&fmt_fields(&c.inputs));
            out.push_str(" }\n");
        }
        if !c.outputs.is_empty() {
            out.push_str("  out { ");
            out.push_str(&fmt_fields(&c.outputs));
            out.push_str(" }\n");
        }
        out.push_str("  run {\n");
        fmt_block_inner(&c.run, 4, &mut out);
        out.push_str("  }\n}\n\n");
    }
    for w in &m.wires {
        out.push_str(&format!("wire {} {{\n", w.name));
        if !w.inputs.is_empty() {
            out.push_str("  in  { ");
            out.push_str(&fmt_fields(&w.inputs));
            out.push_str(" }\n");
        }
        if !w.outputs.is_empty() {
            out.push_str("  out { ");
            out.push_str(&fmt_fields(&w.outputs));
            out.push_str(" }\n");
        }
        fmt_block_inner(&w.body, 2, &mut out);
        out.push_str("}\n\n");
    }
    out.trim_end().to_string() + "\n"
}

fn fmt_type(ty: &TypeExpr) -> String {
    match ty {
        TypeExpr::Enum(vs) => format!(
            "enum({})",
            vs.iter().map(|s| escape_dado_str(s)).collect::<Vec<_>>().join("|")
        ),
        TypeExpr::TaggedEnum(vs) => format!(
            "enum({})",
            vs.iter()
                .map(|v| match &v.payload {
                    Some(p) => format!("{}({})", v.name, fmt_type(p)),
                    None => v.name.clone(),
                })
                .collect::<Vec<_>>()
                .join(" | ")
        ),
        TypeExpr::List(t) => format!("list<{}>", fmt_type(t)),
        TypeExpr::Map(k, v) => format!("map<{}, {}>", fmt_type(k), fmt_type(v)),
        TypeExpr::Record(fs) => {
            let inner = fs
                .iter()
                .map(|(k, v)| format!("{}: {}", k, fmt_type(v)))
                .collect::<Vec<_>>()
                .join(", ");
            format!("{{ {} }}", inner)
        }
        TypeExpr::Optional(t) => format!("{}?", fmt_type(t)),
        TypeExpr::Fallible(t) => format!("{}!", fmt_type(t)),
        _ => ty.display_compact(),
    }
}

fn fmt_fields(fs: &[FieldSpec]) -> String {
    fs.iter()
        .map(|f| {
            let mut s = format!("{}: {}", f.name, fmt_type(&f.ty));
            if let Some(d) = &f.default {
                s.push_str(" = ");
                s.push_str(&fmt_expr(d));
            }
            s
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn fmt_block_inner(b: &Block, indent: usize, out: &mut String) {
    let pad = " ".repeat(indent);
    for s in &b.stmts {
        match s {
            Stmt::Let { name, mutable, ty, value, .. } => {
                let m = if *mutable { "mut " } else { "" };
                let ts = ty.as_ref().map(|t| format!(": {}", fmt_type(t))).unwrap_or_default();
                out.push_str(&format!("{}let {}{}{} = {}\n", pad, m, name, ts, fmt_expr(value)));
            }
            Stmt::Assign { name, path, value, .. } => {
                out.push_str(&format!("{}{} = {}\n", pad, fmt_mut_path(name, path), fmt_expr(value)));
            }
            Stmt::IndexAssign { target, index, value, .. } => {
                out.push_str(&format!("{}{}[{}] = {}\n", pad, target, fmt_expr(index), fmt_expr(value)));
            }
            Stmt::Push { target, path, value, .. } => {
                out.push_str(&format!("{}{}.push({})\n", pad, fmt_mut_path(target, path), fmt_expr(value)));
            }
            Stmt::Ret { value, .. } => {
                out.push_str(&format!("{}ret {}\n", pad, fmt_expr(value)));
            }
            Stmt::For { var, iter, body, .. } => {
                out.push_str(&format!("{}for {} in {} {{\n", pad, var, fmt_expr(iter)));
                fmt_block_inner(body, indent + 2, out);
                out.push_str(&format!("{}}}\n", pad));
            }
            Stmt::While { cond, body, .. } => {
                out.push_str(&format!("{}while {} {{\n", pad, fmt_expr(cond)));
                fmt_block_inner(body, indent + 2, out);
                out.push_str(&format!("{}}}\n", pad));
            }
            Stmt::Break { .. } => {
                out.push_str(&format!("{}break\n", pad));
            }
            Stmt::Continue { .. } => {
                out.push_str(&format!("{}continue\n", pad));
            }
            Stmt::Expr(e) => {
                out.push_str(&format!("{}{}\n", pad, fmt_expr(e)));
            }
        }
    }
    if let Some(t) = &b.tail {
        out.push_str(&format!("{}{}\n", pad, fmt_expr(t)));
    }
}

fn binop_prec(op: BinOp) -> u8 {
    match op {
        BinOp::ErrFallback | BinOp::Coalesce => 3,
        BinOp::Or => 5,
        BinOp::And => 7,
        BinOp::Eq | BinOp::Ne => 9,
        BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => 11,
        BinOp::Add | BinOp::Sub => 13,
        BinOp::Mul | BinOp::Div | BinOp::Mod => 15,
        BinOp::Pipe => 17,
    }
}

fn expr_prec(e: &Expr) -> u8 {
    match &e.kind {
        ExprKind::Lambda { .. } => 1,
        ExprKind::Binary { op, .. } => binop_prec(*op),
        ExprKind::Unary { .. } => 19,
        ExprKind::Field { .. }
        | ExprKind::Index { .. }
        | ExprKind::Slice { .. }
        | ExprKind::Pop { .. }
        | ExprKind::Remove { .. }
        | ExprKind::Call { .. }
        | ExprKind::Try(_) => 21,
        _ => 25,
    }
}

pub fn fmt_expr(e: &Expr) -> String {
    fmt_expr_prec(e, 0)
}

fn fmt_expr_prec(e: &Expr, min_prec: u8) -> String {
    let my_prec = expr_prec(e);
    let raw = match &e.kind {
        ExprKind::Int(v) => v.to_string(),
        ExprKind::Float(v) => {
            if v.fract() == 0.0 && v.is_finite() {
                format!("{:.1}", v)
            } else {
                v.to_string()
            }
        }
        ExprKind::Bool(b) => b.to_string(),
        ExprKind::Str(s) => escape_dado_str(s),
        ExprKind::FStr(parts) => {
            let mut out = String::from("f\"");
            for part in parts {
                match part {
                    FStrPart::Lit(s) => {
                        for ch in s.chars() {
                            match ch {
                                '"' => out.push_str("\\\""),
                                '\\' => out.push_str("\\\\"),
                                '\n' => out.push_str("\\n"),
                                '\r' => out.push_str("\\r"),
                                '\t' => out.push_str("\\t"),
                                '{' => out.push_str("{{"),
                                '}' => out.push_str("}}"),
                                c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
                                c => out.push(c),
                            }
                        }
                    }
                    FStrPart::Expr(expr) => {
                        let s = fmt_expr(expr);
                        out.push('{');
                        if s.starts_with('{') {
                            out.push(' ');
                        }
                        out.push_str(&s);
                        if s.ends_with('}') {
                            out.push(' ');
                        }
                        out.push('}');
                    }
                }
            }
            out.push('"');
            out
        }
        ExprKind::None => "none".into(),
        ExprKind::Ident(s) => s.clone(),
        ExprKind::List(xs) => format!("[{}]", xs.iter().map(fmt_expr).collect::<Vec<_>>().join(", ")),
        ExprKind::Record(fs) => {
            let inner = fs
                .iter()
                .map(|entry| match entry {
                    RecordEntry::Spread(expr) => format!("...{}", fmt_expr(expr)),
                    RecordEntry::Field(k, v) => {
                        let is_kw = matches!(
                            k.as_str(),
                            "type" | "fn" | "in" | "use"
                                | "let" | "mut" | "if" | "else" | "match" | "for" | "while"
                                | "break" | "continue" | "ret" | "err" | "true" | "false" | "none"
                        );
                        let key_is_ident = !k.is_empty()
                            && !is_kw
                            && k.chars().next().map(|c| c.is_ascii_alphabetic() || c == '_').unwrap_or(false)
                            && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
                        let key_s = if key_is_ident { k.clone() } else { escape_dado_str(k) };
                        match &v.kind {
                            ExprKind::Ident(id) if key_is_ident && id == k => format!("{}:", key_s),
                            _ => format!("{}: {}", key_s, fmt_expr(v)),
                        }
                    }
                })
                .collect::<Vec<_>>()
                .join(", ");
            format!("{{ {} }}", inner)
        }
        ExprKind::Unary { op, expr } => {
            let sym = match op {
                UnaryOp::Not => "!",
                UnaryOp::Neg => "-",
            };
            format!("{}{}", sym, fmt_expr_prec(expr, 19))
        }
        ExprKind::Binary { op, left, right } => {
            let p = binop_prec(*op);
            // Left child needs >= p; right child needs > p to preserve left-associativity (e.g. a - (b - c))
            format!("{} {} {}", fmt_expr_prec(left, p), op.as_str(), fmt_expr_prec(right, p + 1))
        }
        ExprKind::Field { target, field } => format!("{}.{}", fmt_expr_prec(target, 21), field),
        ExprKind::Index { target, index } => format!("{}[{}]", fmt_expr_prec(target, 21), fmt_expr(index)),
        ExprKind::Slice { target, start, end } => {
            let s = start.as_deref().map(fmt_expr).unwrap_or_default();
            let e_str = end.as_deref().map(fmt_expr).unwrap_or_default();
            format!("{}[{}..{}]", fmt_expr_prec(target, 21), s, e_str)
        }
        ExprKind::Pop { target, path } => format!("{}.pop()", fmt_mut_path(target, path)),
        ExprKind::Remove { target, path, key } => format!("{}.remove({})", fmt_mut_path(target, path), fmt_expr(key)),
        ExprKind::Call { callee, type_arg, args } => {
            let ta = type_arg.as_ref().map(|t| format!("<{}>", fmt_type(t))).unwrap_or_default();
            let a = args
                .iter()
                .map(|arg| match &arg.name {
                    Some(n) => match &arg.value.kind {
                        ExprKind::Ident(id) if id == n => format!("{}:", n),
                        _ => format!("{}: {}", n, fmt_expr(&arg.value)),
                    },
                    None => fmt_expr(&arg.value),
                })
                .collect::<Vec<_>>()
                .join(", ");
            format!("{}{}({})", fmt_expr_prec(callee, 21), ta, a)
        }
        ExprKind::Try(inner) => format!("{}?", fmt_expr_prec(inner, 21)),
        ExprKind::ErrVal { code, detail } => match detail {
            Some(d) => format!("err({}, {})", fmt_expr(code), fmt_expr(d)),
            None => format!("err({})", fmt_expr(code)),
        },
        ExprKind::Lambda { params, body } => {
            if params.len() == 1 {
                format!("{} => {}", params[0], fmt_expr(body))
            } else {
                format!("({}) => {}", params.join(", "), fmt_expr(body))
            }
        }
        ExprKind::If { cond, then_block, else_block } => {
            let mut s = format!("if {} {{\n", fmt_expr(cond));
            fmt_block_inner(then_block, 4, &mut s);
            s.push_str("  }");
            if let Some(eb) = else_block {
                s.push_str(" else {\n");
                fmt_block_inner(eb, 4, &mut s);
                s.push_str("  }");
            }
            s
        }
        ExprKind::Match { subject, arms } => {
            let mut s = format!("match {} {{ ", fmt_expr(subject));
            let parts: Vec<String> = arms
                .iter()
                .map(|a| {
                    let p = match &a.pat {
                        MatchPat::Ok(v) => format!("ok({})", v),
                        MatchPat::Err(v) => format!("err({})", v),
                        MatchPat::Some(v) => format!("some({})", v),
                        MatchPat::None => "none".into(),
                        MatchPat::Str(st) => escape_dado_str(st),
                        MatchPat::Int(n) => n.to_string(),
                        MatchPat::Bool(b) => b.to_string(),
                        MatchPat::Variant { enum_name, variant, bind } => match bind {
                            Some(b) => format!("{}.{}({})", enum_name, variant, b),
                            None => format!("{}.{}", enum_name, variant),
                        },
                        MatchPat::Wild => "_".into(),
                    };
                    format!("{} => {}", p, fmt_expr(&a.body))
                })
                .collect();
            s.push_str(&parts.join(", "));
            s.push_str(" }");
            s
        }
        ExprKind::Block(b) => {
            let mut s = "{\n".to_string();
            fmt_block_inner(b, 4, &mut s);
            s.push_str("  }");
            s
        }
    };

    if my_prec < min_prec {
        format!("({})", raw)
    } else {
        raw
    }
}

fn shift_span(sp: &mut Span, delta_lines: usize, ecol: usize, eoff: usize) {
    let orig_line = sp.line;
    sp.line += delta_lines;
    if orig_line == 1 {
        sp.col = ecol + sp.col.saturating_sub(1);
    }
    sp.offset += eoff;
}

fn shift_path_spans(path: &mut [PathSeg], delta_lines: usize, ecol: usize, eoff: usize) {
    for seg in path {
        if let PathSeg::Index(idx) = seg {
            shift_expr_spans(idx, delta_lines, ecol, eoff);
        }
    }
}

fn shift_block_spans(b: &mut Block, delta_lines: usize, ecol: usize, eoff: usize) {
    if delta_lines == 0 && ecol <= 1 && eoff == 0 {
        return;
    }
    shift_span(&mut b.span, delta_lines, ecol, eoff);
    for s in &mut b.stmts {
        match s {
            Stmt::Let { value, span, .. } => {
                shift_span(span, delta_lines, ecol, eoff);
                shift_expr_spans(value, delta_lines, ecol, eoff);
            }
            Stmt::Assign { path, value, span, .. }
            | Stmt::Push { path, value, span, .. } => {
                shift_span(span, delta_lines, ecol, eoff);
                shift_path_spans(path, delta_lines, ecol, eoff);
                shift_expr_spans(value, delta_lines, ecol, eoff);
            }
            Stmt::IndexAssign { index, value, span, .. } => {
                shift_span(span, delta_lines, ecol, eoff);
                shift_expr_spans(index, delta_lines, ecol, eoff);
                shift_expr_spans(value, delta_lines, ecol, eoff);
            }
            Stmt::Ret { value, span } => {
                shift_span(span, delta_lines, ecol, eoff);
                shift_expr_spans(value, delta_lines, ecol, eoff);
            }
            Stmt::For { iter, body, span, .. } => {
                shift_span(span, delta_lines, ecol, eoff);
                shift_expr_spans(iter, delta_lines, ecol, eoff);
                shift_block_spans(body, delta_lines, ecol, eoff);
            }
            Stmt::While { cond, body, span } => {
                shift_span(span, delta_lines, ecol, eoff);
                shift_expr_spans(cond, delta_lines, ecol, eoff);
                shift_block_spans(body, delta_lines, ecol, eoff);
            }
            Stmt::Break { span } | Stmt::Continue { span } => {
                shift_span(span, delta_lines, ecol, eoff);
            }
            Stmt::Expr(e) => shift_expr_spans(e, delta_lines, ecol, eoff),
        }
    }
    if let Some(t) = &mut b.tail {
        shift_expr_spans(t, delta_lines, ecol, eoff);
    }
}

fn shift_expr_spans(e: &mut Expr, delta_lines: usize, ecol: usize, eoff: usize) {
    if delta_lines == 0 && ecol <= 1 && eoff == 0 {
        return;
    }
    shift_span(&mut e.span, delta_lines, ecol, eoff);
    match &mut e.kind {
        ExprKind::FStr(parts) => {
            for p in parts {
                if let FStrPart::Expr(sub) = p {
                    shift_expr_spans(sub, delta_lines, ecol, eoff);
                }
            }
        }
        ExprKind::List(xs) => xs.iter_mut().for_each(|x| shift_expr_spans(x, delta_lines, ecol, eoff)),
        ExprKind::Record(es) => es.iter_mut().for_each(|en| match en {
            RecordEntry::Field(_, v) | RecordEntry::Spread(v) => shift_expr_spans(v, delta_lines, ecol, eoff),
        }),
        ExprKind::Unary { expr, .. } | ExprKind::Try(expr) | ExprKind::Field { target: expr, .. } => {
            shift_expr_spans(expr, delta_lines, ecol, eoff);
        }
        ExprKind::Binary { left, right, .. } | ExprKind::Index { target: left, index: right } => {
            shift_expr_spans(left, delta_lines, ecol, eoff);
            shift_expr_spans(right, delta_lines, ecol, eoff);
        }
        ExprKind::Slice { target, start, end } => {
            shift_expr_spans(target, delta_lines, ecol, eoff);
            if let Some(s) = start {
                shift_expr_spans(s, delta_lines, ecol, eoff);
            }
            if let Some(en) = end {
                shift_expr_spans(en, delta_lines, ecol, eoff);
            }
        }
        ExprKind::Remove { path, key, .. } => {
            shift_path_spans(path, delta_lines, ecol, eoff);
            shift_expr_spans(key, delta_lines, ecol, eoff);
        }
        ExprKind::Pop { path, .. } => shift_path_spans(path, delta_lines, ecol, eoff),
        ExprKind::Call { callee, args, .. } => {
            shift_expr_spans(callee, delta_lines, ecol, eoff);
            for a in args {
                shift_span(&mut a.span, delta_lines, ecol, eoff);
                shift_expr_spans(&mut a.value, delta_lines, ecol, eoff);
            }
        }
        ExprKind::ErrVal { code, detail } => {
            shift_expr_spans(code, delta_lines, ecol, eoff);
            if let Some(d) = detail {
                shift_expr_spans(d, delta_lines, ecol, eoff);
            }
        }
        ExprKind::Lambda { body, .. } => shift_expr_spans(body, delta_lines, ecol, eoff),
        ExprKind::If { cond, then_block, else_block } => {
            shift_expr_spans(cond, delta_lines, ecol, eoff);
            shift_block_spans(then_block, delta_lines, ecol, eoff);
            if let Some(eb) = else_block {
                shift_block_spans(eb, delta_lines, ecol, eoff);
            }
        }
        ExprKind::Match { subject, arms } => {
            shift_expr_spans(subject, delta_lines, ecol, eoff);
            for a in arms {
                shift_span(&mut a.span, delta_lines, ecol, eoff);
                shift_expr_spans(&mut a.body, delta_lines, ecol, eoff);
            }
        }
        ExprKind::Block(b) => shift_block_spans(b, delta_lines, ecol, eoff),
        _ => {}
    }
}
