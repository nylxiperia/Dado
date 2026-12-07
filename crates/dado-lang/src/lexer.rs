use crate::diag::{Diagnostic, RepairReceipt, Span};

#[derive(Debug, Clone, PartialEq)]
pub enum FStrSegment {
    Lit(String),
    ExprSrc(String, usize, usize, usize),
}

#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    // Hard keywords (15 + 3 literals; `cell`, `wire`, `out`, `cap`, `run` are contextual)
    Type,
    Fn,
    In,
    Use,
    Let,
    Mut,
    If,
    Else,
    Match,
    For,
    While,
    Break,
    Continue,
    Ret,
    Err,
    True,
    False,
    None,

    // Literals & Identifiers
    Ident(String),
    Int(i64),
    Float(f64),
    Str(String),
    FStr(Vec<FStrSegment>),

    // Delimiters
    LBrace,
    RBrace,
    LParen,
    RParen,
    LBracket,
    RBracket,
    Comma,
    Colon,
    Dot,
    DotDot,    // ..
    DotDotDot, // ...

    // Operators
    Pipe,        // |>
    Arrow,       // ->
    FatArrow,    // =>
    Eq,          // =
    EqEq,        // ==
    BangEq,      // !=
    Lt,          // <
    Le,          // <=
    Gt,          // >
    Ge,          // >=
    Plus,        // +
    Minus,       // -
    Star,        // *
    Slash,       // /
    Percent,     // %
    Bang,        // !
    AndAnd,      // &&
    OrOr,        // ||
    Question,    // ?
    QuestionQ,   // ??
    BangQ,       // !?
    Bar,         // |

    Eof,
}

#[derive(Debug, Clone)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
    pub end_line: usize,
}

impl Token {
    fn new(kind: TokenKind, span: Span) -> Self {
        Self { kind, end_line: span.line, span }
    }
    fn with_end_line(kind: TokenKind, span: Span, end_line: usize) -> Self {
        Self { kind, span, end_line }
    }
}

pub struct LexResult {
    pub tokens: Vec<Token>,
    pub repairs: Vec<RepairReceipt>,
    pub diags: Vec<Diagnostic>,
}

pub fn lex(file: &str, src: &str) -> LexResult {
    let bytes = src.as_bytes();
    let mut i = 0usize;
    let mut line = 1usize;
    let mut col = 1usize;
    let mut tokens = Vec::new();
    let mut repairs = Vec::new();
    let mut diags = Vec::new();

    while i < bytes.len() {
        let b = bytes[i];

        if b == b' ' || b == b'\t' || b == b'\r' {
            i += 1;
            col += 1;
            continue;
        }
        if b == b'\n' {
            i += 1;
            line += 1;
            col = 1;
            continue;
        }

        // Line comments: //
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
                col += 1;
            }
            continue;
        }

        // Tier 1 reflex: Python `#` comment -> `//`
        if b == b'#' {
            repairs.push(RepairReceipt {
                line,
                from: "#".into(),
                to: "//".into(),
                rule: "comment_reflex".into(),
            });
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
                col += 1;
            }
            continue;
        }

        // Tier 1 reflex: stray semicolon `;`
        if b == b';' {
            repairs.push(RepairReceipt {
                line,
                from: ";".into(),
                to: "".into(),
                rule: "drop_semicolon".into(),
            });
            i += 1;
            col += 1;
            continue;
        }

        let start = i;
        let start_line = line;
        let start_col = col;

        // Interpolated f-string f"..."
        if b == b'f' && i + 1 < bytes.len() && bytes[i + 1] == b'"' {
            i += 2;
            col += 2;
            let mut segs: Vec<FStrSegment> = Vec::new();
            let mut cur_lit = String::new();
            let mut closed = false;
            while i < bytes.len() {
                let c = bytes[i];
                if c == b'"' {
                    if !cur_lit.is_empty() {
                        segs.push(FStrSegment::Lit(std::mem::take(&mut cur_lit)));
                    }
                    i += 1;
                    col += 1;
                    closed = true;
                    break;
                }
                if c == b'\\' && i + 1 < bytes.len() {
                    let next_ch = src[i + 1..].chars().next().unwrap();
                    match next_ch {
                        'n' => { cur_lit.push('\n'); i += 2; col += 2; }
                        'r' => { cur_lit.push('\r'); i += 2; col += 2; }
                        't' => { cur_lit.push('\t'); i += 2; col += 2; }
                        'b' => { cur_lit.push('\u{0008}'); i += 2; col += 2; }
                        'f' => { cur_lit.push('\u{000C}'); i += 2; col += 2; }
                        '\\' => { cur_lit.push('\\'); i += 2; col += 2; }
                        '"' => { cur_lit.push('"'); i += 2; col += 2; }
                        '\'' => { cur_lit.push('\''); i += 2; col += 2; }
                        'u' => {
                            if let Some(hex) = src.get(i + 2..i + 6) {
                                if let Ok(code) = u32::from_str_radix(hex, 16) {
                                    if let Some(uch) = char::from_u32(code) {
                                        cur_lit.push(uch);
                                        i += 6;
                                        col += 6;
                                        continue;
                                    }
                                }
                            }
                            cur_lit.push('\\');
                            cur_lit.push('u');
                            i += 2;
                            col += 2;
                        }
                        other => {
                            cur_lit.push('\\');
                            cur_lit.push(other);
                            i += 1 + other.len_utf8();
                            if other == '\n' {
                                line += 1;
                                col = 1;
                            } else {
                                col += 2;
                            }
                        }
                    }
                    continue;
                }
                if c == b'{' {
                    if i + 1 < bytes.len() && bytes[i + 1] == b'{' {
                        cur_lit.push('{');
                        i += 2;
                        col += 2;
                        continue;
                    }
                    if !cur_lit.is_empty() {
                        segs.push(FStrSegment::Lit(std::mem::take(&mut cur_lit)));
                    }
                    let expr_open_line = line;
                    let expr_open_col = col;
                    let expr_open_off = i;
                    i += 1;
                    col += 1;
                    let expr_start = i;
                    let expr_line = line;
                    let expr_col = col;
                    let mut depth = 1usize;
                    let mut expr_end = None;
                    let mut fstr_stack: Vec<usize> = Vec::new();
                    let mut in_str: Option<u8> = None;
                    let mut in_raw = false;
                    while i < bytes.len() {
                        let ch_b = bytes[i];
                        if let Some(q) = in_str {
                            if !in_raw && ch_b == b'\\' && i + 1 < bytes.len() {
                                let esc = src[i + 1..].chars().next().unwrap();
                                i += 1 + esc.len_utf8();
                                if esc == '\n' { line += 1; col = 1; } else { col += 2; }
                                continue;
                            }
                            if ch_b == q {
                                in_str = None;
                                in_raw = false;
                                i += 1;
                                col += 1;
                                continue;
                            }
                        } else if fstr_stack.last().copied() == Some(depth) {
                            // Inside literal text of a nested f"..."
                            if ch_b == b'\\' && i + 1 < bytes.len() {
                                let esc = src[i + 1..].chars().next().unwrap();
                                i += 1 + esc.len_utf8();
                                if esc == '\n' { line += 1; col = 1; } else { col += 2; }
                                continue;
                            }
                            if ch_b == b'"' {
                                fstr_stack.pop();
                                i += 1;
                                col += 1;
                                continue;
                            }
                            if ch_b == b'{' {
                                if i + 1 < bytes.len() && bytes[i + 1] == b'{' {
                                    i += 2;
                                    col += 2;
                                    continue;
                                }
                                depth += 1;
                                i += 1;
                                col += 1;
                                continue;
                            }
                            if ch_b == b'}' && i + 1 < bytes.len() && bytes[i + 1] == b'}' {
                                i += 2;
                                col += 2;
                                continue;
                            }
                        } else {
                            // Normal expression context inside `{...}`
                            if (ch_b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/') || ch_b == b'#' {
                                while i < bytes.len() && bytes[i] != b'\n' {
                                    let ch = src[i..].chars().next().unwrap();
                                    i += ch.len_utf8();
                                    col += 1;
                                }
                                continue;
                            }
                            if ch_b == b'f' && i + 1 < bytes.len() && bytes[i + 1] == b'"' {
                                fstr_stack.push(depth);
                                i += 2;
                                col += 2;
                                continue;
                            }
                            if ch_b == b'r' && i + 1 < bytes.len() && bytes[i + 1] == b'"' {
                                in_str = Some(b'"');
                                in_raw = true;
                                i += 2;
                                col += 2;
                                continue;
                            }
                            if ch_b == b'"' || ch_b == b'\'' {
                                in_str = Some(ch_b);
                                in_raw = false;
                                i += 1;
                                col += 1;
                                continue;
                            }
                            if ch_b == b'{' {
                                depth += 1;
                                i += 1;
                                col += 1;
                                continue;
                            }
                            if ch_b == b'}' {
                                depth -= 1;
                                if depth == 0 {
                                    expr_end = Some(i);
                                    i += 1;
                                    col += 1;
                                    break;
                                }
                                i += 1;
                                col += 1;
                                continue;
                            }
                        }
                        let ch = src[i..].chars().next().unwrap();
                        if ch == '\n' { line += 1; col = 1; } else { col += 1; }
                        i += ch.len_utf8();
                    }
                    match expr_end {
                        Some(end_idx) => {
                            let esrc = src[expr_start..end_idx].to_string();
                            if esrc.trim().is_empty() {
                                diags.push(Diagnostic::error(
                                    "LEX004",
                                    file,
                                    Span::new(expr_open_line, expr_open_col, expr_open_off, i - expr_open_off),
                                    "empty interpolation '{}' in f-string",
                                ));
                            } else {
                                segs.push(FStrSegment::ExprSrc(esrc, expr_line, expr_col, expr_start));
                            }
                        }
                        None => {
                            diags.push(Diagnostic::error(
                                "LEX004",
                                file,
                                Span::new(expr_open_line, expr_open_col, expr_open_off, i - expr_open_off),
                                "unterminated '{...}' interpolation in f-string",
                            ));
                            break;
                        }
                    }
                    continue;
                }
                if c == b'}' {
                    if i + 1 < bytes.len() && bytes[i + 1] == b'}' {
                        cur_lit.push('}');
                        i += 2;
                        col += 2;
                        continue;
                    }
                    diags.push(Diagnostic::error(
                        "LEX004",
                        file,
                        Span::new(line, col, i, 1),
                        "unmatched '}' in f-string; use '}}' for a literal brace",
                    ));
                    i += 1;
                    col += 1;
                    continue;
                }
                let ch = src[i..].chars().next().unwrap();
                if ch == '\n' { line += 1; col = 1; } else { col += 1; }
                cur_lit.push(ch);
                i += ch.len_utf8();
            }
            if !closed {
                diags.push(Diagnostic::error(
                    "LEX001",
                    file,
                    Span::new(start_line, start_col, start, i - start),
                    "unterminated f-string literal",
                ));
            } else {
                tokens.push(Token::with_end_line(
                    TokenKind::FStr(segs),
                    Span::new(start_line, start_col, start, i - start),
                    line,
                ));
            }
            continue;
        }

        // Raw string r"..."
        if b == b'r' && i + 1 < bytes.len() && bytes[i + 1] == b'"' {
            i += 2;
            col += 2;
            let content_start = i;
            let mut closed = false;
            while i < bytes.len() {
                if bytes[i] == b'"' {
                    let s = src[content_start..i].to_string();
                    i += 1;
                    col += 1;
                    tokens.push(Token::with_end_line(
                        TokenKind::Str(s),
                        Span::new(start_line, start_col, start, i - start),
                        line,
                    ));
                    closed = true;
                    break;
                }
                let ch = src[i..].chars().next().unwrap();
                if ch == '\n' {
                    line += 1;
                    col = 1;
                } else {
                    col += 1;
                }
                i += ch.len_utf8();
            }
            if !closed {
                diags.push(Diagnostic::error(
                    "LEX001",
                    file,
                    Span::new(start_line, start_col, start, i - start),
                    "unterminated raw string",
                ));
            }
            continue;
        }

        // Double-quoted string (or single-quoted string -> Tier 1 repair)
        if b == b'"' || b == b'\'' {
            let quote = b;
            if quote == b'\'' {
                repairs.push(RepairReceipt {
                    line,
                    from: "'...'".into(),
                    to: "\"...\"".into(),
                    rule: "single_quote_str".into(),
                });
            }
            i += 1;
            col += 1;
            let mut s = String::new();
            let mut closed = false;
            while i < bytes.len() {
                let c = bytes[i];
                if c == quote {
                    i += 1;
                    col += 1;
                    closed = true;
                    break;
                }
                if c == b'\\' && i + 1 < bytes.len() {
                    let next_ch = src[i + 1..].chars().next().unwrap();
                    match next_ch {
                        'n' => { s.push('\n'); i += 2; col += 2; }
                        'r' => { s.push('\r'); i += 2; col += 2; }
                        't' => { s.push('\t'); i += 2; col += 2; }
                        'b' => { s.push('\u{0008}'); i += 2; col += 2; }
                        'f' => { s.push('\u{000C}'); i += 2; col += 2; }
                        '\\' => { s.push('\\'); i += 2; col += 2; }
                        '"' => { s.push('"'); i += 2; col += 2; }
                        '\'' => { s.push('\''); i += 2; col += 2; }
                        'u' => {
                            if let Some(hex) = src.get(i + 2..i + 6) {
                                if let Ok(code) = u32::from_str_radix(hex, 16) {
                                    if let Some(uch) = char::from_u32(code) {
                                        s.push(uch);
                                        i += 6;
                                        col += 6;
                                        continue;
                                    }
                                }
                            }
                            s.push('\\');
                            s.push('u');
                            i += 2;
                            col += 2;
                        }
                        other => {
                            s.push('\\');
                            s.push(other);
                            i += 1 + other.len_utf8();
                            if other == '\n' {
                                line += 1;
                                col = 1;
                            } else {
                                col += 2;
                            }
                        }
                    }
                    continue;
                }
                let ch = src[i..].chars().next().unwrap();
                if ch == '\n' {
                    line += 1;
                    col = 1;
                } else {
                    col += 1;
                }
                s.push(ch);
                i += ch.len_utf8();
            }
            if !closed {
                diags.push(Diagnostic::error(
                    "LEX001",
                    file,
                    Span::new(start_line, start_col, start, i - start),
                    "unterminated string literal",
                ));
            } else {
                tokens.push(Token::with_end_line(
                    TokenKind::Str(s),
                    Span::new(start_line, start_col, start, i - start),
                    line,
                ));
            }
            continue;
        }

        // Numbers
        if b.is_ascii_digit() {
            let mut is_float = false;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
                col += 1;
            }
            if i + 1 < bytes.len() && bytes[i] == b'.' && bytes[i + 1].is_ascii_digit() {
                is_float = true;
                i += 1;
                col += 1;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                    col += 1;
                }
            }
            let text = &src[start..i];
            let span = Span::new(line, start_col, start, i - start);
            if is_float {
                match text.parse::<f64>() {
                    Ok(v) => tokens.push(Token::new(TokenKind::Float(v), span)),
                    Err(_) => diags.push(Diagnostic::error("LEX002", file, span, "invalid float literal")),
                }
            } else {
                match text.parse::<i64>() {
                    Ok(v) => tokens.push(Token::new(TokenKind::Int(v), span)),
                    Err(_) => diags.push(Diagnostic::error("LEX002", file, span, "invalid integer literal")),
                }
            }
            continue;
        }

        // Identifiers & Keywords (common identifiers like val/var/const/and/or/not/return/def/elif are handled contextually in parser!)
        if b.is_ascii_alphabetic() || b == b'_' {
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
                col += 1;
            }
            let word = &src[start..i];
            let span = Span::new(line, start_col, start, i - start);
            let kind = match word {
                "type" => TokenKind::Type,
                "fn" => TokenKind::Fn,
                "in" => TokenKind::In,
                "use" => TokenKind::Use,
                "let" => TokenKind::Let,
                "mut" => TokenKind::Mut,
                "if" => TokenKind::If,
                "else" => TokenKind::Else,
                "match" => TokenKind::Match,
                "for" => TokenKind::For,
                "while" => TokenKind::While,
                "break" => TokenKind::Break,
                "continue" => TokenKind::Continue,
                "ret" => TokenKind::Ret,
                "err" => TokenKind::Err,
                "true" => TokenKind::True,
                "false" => TokenKind::False,
                "none" => TokenKind::None,
                _ => TokenKind::Ident(word.to_string()),
            };
            tokens.push(Token::new(kind, span));
            continue;
        }

        // Three-character operator `...`
        if i + 2 < bytes.len() && bytes[i] == b'.' && bytes[i + 1] == b'.' && bytes[i + 2] == b'.' {
            tokens.push(Token::new(
                TokenKind::DotDotDot,
                Span::new(line, start_col, start, 3),
            ));
            i += 3;
            col += 3;
            continue;
        }

        // Two-character operators
        let two = if i + 1 < bytes.len() { Some((bytes[i], bytes[i + 1])) } else { None };
        let two_kind = match two {
            Some((b'|', b'>')) => Some(TokenKind::Pipe),
            Some((b'-', b'>')) => Some(TokenKind::Arrow),
            Some((b'=', b'>')) => Some(TokenKind::FatArrow),
            Some((b'=', b'=')) => Some(TokenKind::EqEq),
            Some((b'!', b'=')) => Some(TokenKind::BangEq),
            Some((b'<', b'=')) => Some(TokenKind::Le),
            Some((b'>', b'=')) => Some(TokenKind::Ge),
            Some((b'&', b'&')) => Some(TokenKind::AndAnd),
            Some((b'|', b'|')) => Some(TokenKind::OrOr),
            Some((b'?', b'?')) => Some(TokenKind::QuestionQ),
            Some((b'!', b'?')) => Some(TokenKind::BangQ),
            Some((b'.', b'.')) => Some(TokenKind::DotDot),
            _ => None,
        };
        if let Some(kind) = two_kind {
            tokens.push(Token::new(kind, Span::new(line, start_col, start, 2)));
            i += 2;
            col += 2;
            continue;
        }

        // Single-character punctuation & operators
        let one_kind = match b {
            b'{' => Some(TokenKind::LBrace),
            b'}' => Some(TokenKind::RBrace),
            b'(' => Some(TokenKind::LParen),
            b')' => Some(TokenKind::RParen),
            b'[' => Some(TokenKind::LBracket),
            b']' => Some(TokenKind::RBracket),
            b',' => Some(TokenKind::Comma),
            b':' => Some(TokenKind::Colon),
            b'.' => Some(TokenKind::Dot),
            b'=' => Some(TokenKind::Eq),
            b'<' => Some(TokenKind::Lt),
            b'>' => Some(TokenKind::Gt),
            b'+' => Some(TokenKind::Plus),
            b'-' => Some(TokenKind::Minus),
            b'*' => Some(TokenKind::Star),
            b'/' => Some(TokenKind::Slash),
            b'%' => Some(TokenKind::Percent),
            b'!' => Some(TokenKind::Bang),
            b'?' => Some(TokenKind::Question),
            b'|' => Some(TokenKind::Bar),
            _ => None,
        };
        if let Some(kind) = one_kind {
            tokens.push(Token::new(kind, Span::new(line, start_col, start, 1)));
            i += 1;
            col += 1;
            continue;
        }

        let ch = src[i..].chars().next().unwrap();
        diags.push(Diagnostic::error(
            "LEX003",
            file,
            Span::new(line, start_col, start, ch.len_utf8()),
            format!("unexpected character '{}'", ch),
        ));
        i += ch.len_utf8();
        col += 1;
    }

    tokens.push(Token::new(
        TokenKind::Eof,
        Span::new(line, col, i, 0),
    ));

    LexResult { tokens, repairs, diags }
}
