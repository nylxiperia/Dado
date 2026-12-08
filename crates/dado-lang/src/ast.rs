#![allow(dead_code)]
use crate::diag::Span;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Module {
    #[serde(default)]
    pub file: String,
    #[serde(default)]
    pub uses: Vec<UseDecl>,
    #[serde(default)]
    pub types: Vec<TypeDecl>,
    #[serde(default)]
    pub effects: Vec<EffectDecl>,
    #[serde(default)]
    pub fns: Vec<FnDecl>,
    #[serde(default)]
    pub cells: Vec<CellDecl>,
    #[serde(default)]
    pub wires: Vec<WireDecl>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EffectOpDecl {
    pub name: String,
    #[serde(default)]
    pub params: Vec<(String, TypeExpr)>,
    pub ret_ty: TypeExpr,
    #[serde(default)]
    pub span: Span,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EffectDecl {
    pub name: String,
    #[serde(default)]
    pub ops: Vec<EffectOpDecl>,
    #[serde(default)]
    pub span: Span,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HandleClause {
    pub effect: String,
    pub op: String,
    #[serde(default)]
    pub params: Vec<String>,
    pub resume: String,
    pub body: Expr,
    #[serde(default)]
    pub span: Span,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UseDecl {
    pub path: String,
    pub names: Vec<String>,
    #[serde(default)]
    pub span: Span,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TypeDecl {
    pub name: String,
    #[serde(default)]
    pub type_params: Vec<String>,
    pub ty: TypeExpr,
    #[serde(default)]
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EnumVariant {
    pub name: String,
    #[serde(default)]
    pub payload: Option<TypeExpr>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum TypeExpr {
    Int(Option<(i64, i64)>),
    Float,
    Bool,
    Str(bool), // true = non_empty
    Bytes,
    Path,
    Any,
    Enum(Vec<String>),
    TaggedEnum(Vec<EnumVariant>),
    List(Box<TypeExpr>),
    Map(Box<TypeExpr>, Box<TypeExpr>),
    Record(Vec<(String, TypeExpr)>),
    Named(String),
    App(String, Vec<TypeExpr>),
    Optional(Box<TypeExpr>),
    Fallible(Box<TypeExpr>),
    Handle(String),
}

impl TypeExpr {
    pub fn display_compact(&self) -> String {
        match self {
            TypeExpr::Int(Some((lo, hi))) => format!("int({}..{})", lo, hi),
            TypeExpr::Int(None) => "int".into(),
            TypeExpr::Float => "float".into(),
            TypeExpr::Bool => "bool".into(),
            TypeExpr::Str(true) => "str(non_empty)".into(),
            TypeExpr::Str(false) => "str".into(),
            TypeExpr::Bytes => "bytes".into(),
            TypeExpr::Path => "path".into(),
            TypeExpr::Any => "any".into(),
            TypeExpr::Enum(vs) => format!(
                "enum({})",
                vs.iter().map(|s| format!("\"{}\"", s)).collect::<Vec<_>>().join("|")
            ),
            TypeExpr::TaggedEnum(vs) => format!(
                "enum({})",
                vs.iter()
                    .map(|v| match &v.payload {
                        Some(p) => format!("{}({})", v.name, p.display_compact()),
                        None => v.name.clone(),
                    })
                    .collect::<Vec<_>>()
                    .join("|")
            ),
            TypeExpr::List(t) => format!("list<{}>", t.display_compact()),
            TypeExpr::Map(k, v) => format!("map<{},{}>", k.display_compact(), v.display_compact()),
            TypeExpr::Record(fs) => {
                let inner = fs
                    .iter()
                    .map(|(k, v)| format!("{}:{}", k, v.display_compact()))
                    .collect::<Vec<_>>()
                    .join(",");
                format!("{{{}}}", inner)
            }
            TypeExpr::Named(n) => n.rsplit_once("::").map(|(_, s)| s).unwrap_or(n).to_string(),
            TypeExpr::App(n, args) => {
                let short = n.rsplit_once("::").map(|(_, s)| s).unwrap_or(n);
                let inner = args
                    .iter()
                    .map(|a| a.display_compact())
                    .collect::<Vec<_>>()
                    .join(",");
                format!("{}<{}>", short, inner)
            }
            TypeExpr::Optional(t) => format!("{}?", t.display_compact()),
            TypeExpr::Fallible(t) => format!("{}!", t.display_compact()),
            TypeExpr::Handle(tag) => format!("handle<{}>", tag),
        }
    }

    pub fn display_canon(&self) -> String {
        match self {
            TypeExpr::Int(Some((lo, hi))) => format!("int({}..{})", lo, hi),
            TypeExpr::Int(None) => "int".into(),
            TypeExpr::Float => "float".into(),
            TypeExpr::Bool => "bool".into(),
            TypeExpr::Str(true) => "str(non_empty)".into(),
            TypeExpr::Str(false) => "str".into(),
            TypeExpr::Bytes => "bytes".into(),
            TypeExpr::Path => "path".into(),
            TypeExpr::Any => "any".into(),
            TypeExpr::Enum(vs) => format!(
                "enum({})",
                vs.iter().map(|s| format!("\"{}\"", s)).collect::<Vec<_>>().join("|")
            ),
            TypeExpr::TaggedEnum(vs) => format!(
                "enum({})",
                vs.iter()
                    .map(|v| match &v.payload {
                        Some(p) => format!("{}({})", v.name, p.display_canon()),
                        None => v.name.clone(),
                    })
                    .collect::<Vec<_>>()
                    .join("|")
            ),
            TypeExpr::List(t) => format!("list<{}>", t.display_canon()),
            TypeExpr::Map(k, v) => format!("map<{},{}>", k.display_canon(), v.display_canon()),
            TypeExpr::Record(fs) => {
                let inner = fs
                    .iter()
                    .map(|(k, v)| format!("{}:{}", k, v.display_canon()))
                    .collect::<Vec<_>>()
                    .join(",");
                format!("{{{}}}", inner)
            }
            TypeExpr::Named(n) => n.clone(),
            TypeExpr::App(n, args) => {
                let inner = args
                    .iter()
                    .map(|a| a.display_canon())
                    .collect::<Vec<_>>()
                    .join(",");
                format!("{}<{}>", n, inner)
            }
            TypeExpr::Optional(t) => format!("{}?", t.display_canon()),
            TypeExpr::Fallible(t) => format!("{}!", t.display_canon()),
            TypeExpr::Handle(tag) => format!("handle<{}>", tag),
        }
    }

    pub fn depth(&self) -> usize {
        match self {
            TypeExpr::List(t) | TypeExpr::Optional(t) | TypeExpr::Fallible(t) => 1 + t.depth(),
            TypeExpr::Map(k, v) => 1 + k.depth().max(v.depth()),
            TypeExpr::Record(fs) => 1 + fs.iter().map(|(_, v)| v.depth()).max().unwrap_or(0),
            TypeExpr::TaggedEnum(vs) => {
                1 + vs
                    .iter()
                    .filter_map(|v| v.payload.as_ref().map(|p| p.depth()))
                    .max()
                    .unwrap_or(0)
            }
            TypeExpr::App(_, args) => 1 + args.iter().map(|a| a.depth()).max().unwrap_or(0),
            _ => 1,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FieldSpec {
    pub name: String,
    pub ty: TypeExpr,
    #[serde(default)]
    pub default: Option<Expr>,
    #[serde(default)]
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternSpec {
    pub abi: String,
    pub symbol: String,
    pub cap: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FnDecl {
    pub name: String,
    #[serde(default)]
    pub type_params: Vec<String>,
    #[serde(default)]
    pub params: Vec<(String, TypeExpr)>,
    #[serde(default)]
    pub ret_ty: Option<TypeExpr>,
    #[serde(default)]
    pub effects: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extern_spec: Option<ExternSpec>,
    pub body: Block,
    #[serde(default)]
    pub span: Span,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CellDecl {
    pub name: String,
    #[serde(default)]
    pub caps: Vec<(String, Span)>,
    #[serde(default)]
    pub inputs: Vec<FieldSpec>,
    #[serde(default)]
    pub outputs: Vec<FieldSpec>,
    pub run: Block,
    #[serde(default)]
    pub span: Span,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WireDecl {
    pub name: String,
    #[serde(default)]
    pub inputs: Vec<FieldSpec>,
    #[serde(default)]
    pub outputs: Vec<FieldSpec>,
    pub body: Block,
    #[serde(default)]
    pub span: Span,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Block {
    #[serde(default)]
    pub stmts: Vec<Stmt>,
    #[serde(default)]
    pub tail: Option<Box<Expr>>,
    #[serde(default)]
    pub span: Span,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum PathSeg {
    Field(String),
    Index(Expr),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Stmt {
    Let {
        name: String,
        #[serde(default)]
        mutable: bool,
        #[serde(default)]
        ty: Option<TypeExpr>,
        value: Expr,
        #[serde(default)]
        span: Span,
    },
    Assign {
        name: String,
        #[serde(default)]
        path: Vec<PathSeg>,
        value: Expr,
        #[serde(default)]
        span: Span,
    },
    IndexAssign {
        target: String,
        index: Expr,
        value: Expr,
        #[serde(default)]
        span: Span,
    },
    Push {
        target: String,
        #[serde(default)]
        path: Vec<PathSeg>,
        value: Expr,
        #[serde(default)]
        span: Span,
    },
    Ret {
        value: Expr,
        #[serde(default)]
        span: Span,
    },
    For {
        var: String,
        iter: Expr,
        body: Block,
        #[serde(default)]
        span: Span,
    },
    While {
        cond: Expr,
        body: Block,
        #[serde(default)]
        span: Span,
    },
    Break {
        #[serde(default)]
        span: Span,
    },
    Continue {
        #[serde(default)]
        span: Span,
    },
    Expr(Expr),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CallArg {
    #[serde(default)]
    pub name: Option<String>,
    pub value: Expr,
    #[serde(default)]
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BinOp {
    Or,
    And,
    BitOr,
    BitXor,
    BitAnd,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Shl,
    Shr,
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Coalesce,    // ??
    ErrFallback, // !?
    Pipe,        // |>
}

impl BinOp {
    pub fn as_str(&self) -> &'static str {
        match self {
            BinOp::Or => "||",
            BinOp::And => "&&",
            BinOp::BitOr => "|",
            BinOp::BitXor => "^",
            BinOp::BitAnd => "&",
            BinOp::Eq => "==",
            BinOp::Ne => "!=",
            BinOp::Lt => "<",
            BinOp::Le => "<=",
            BinOp::Gt => ">",
            BinOp::Ge => ">=",
            BinOp::Shl => "<<",
            BinOp::Shr => ">>",
            BinOp::Add => "+",
            BinOp::Sub => "-",
            BinOp::Mul => "*",
            BinOp::Div => "/",
            BinOp::Mod => "%",
            BinOp::Coalesce => "??",
            BinOp::ErrFallback => "!?",
            BinOp::Pipe => "|>",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum UnaryOp {
    Not,
    Neg,
    BitNot,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum MatchPat {
    Ok(String),
    Err(String),
    Some(String),
    None,
    Str(String),
    Int(i64),
    Bool(bool),
    Variant {
        enum_name: String,
        variant: String,
        #[serde(default)]
        bind: Option<String>,
    },
    Wild,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MatchArm {
    pub pat: MatchPat,
    pub body: Expr,
    #[serde(default)]
    pub span: Span,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Expr {
    pub kind: ExprKind,
    #[serde(default)]
    pub span: Span,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum FStrPart {
    Lit(String),
    Expr(Expr),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum RecordEntry {
    Field(String, Expr),
    Spread(Expr),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ExprKind {
    Int(i64),
    Float(f64),
    Bool(bool),
    Str(String),
    FStr(Vec<FStrPart>),
    None,
    Ident(String),
    List(Vec<Expr>),
    Record(Vec<RecordEntry>),
    Unary {
        op: UnaryOp,
        expr: Box<Expr>,
    },
    Binary {
        op: BinOp,
        left: Box<Expr>,
        right: Box<Expr>,
    },
    Field {
        target: Box<Expr>,
        field: String,
    },
    Index {
        target: Box<Expr>,
        index: Box<Expr>,
    },
    Slice {
        target: Box<Expr>,
        #[serde(default)]
        start: Option<Box<Expr>>,
        #[serde(default)]
        end: Option<Box<Expr>>,
    },
    Pop {
        target: String,
        #[serde(default)]
        path: Vec<PathSeg>,
    },
    Remove {
        target: String,
        #[serde(default)]
        path: Vec<PathSeg>,
        key: Box<Expr>,
    },
    Call {
        callee: Box<Expr>,
        #[serde(default)]
        type_arg: Option<TypeExpr>,
        #[serde(default)]
        type_args: Vec<TypeExpr>,
        #[serde(default)]
        args: Vec<CallArg>,
    },
    Try(Box<Expr>), // expr?
    ErrVal {
        code: Box<Expr>,
        #[serde(default)]
        detail: Option<Box<Expr>>,
    },
    Lambda {
        params: Vec<String>,
        body: Box<Expr>,
    },
    If {
        cond: Box<Expr>,
        then_block: Block,
        #[serde(default)]
        else_block: Option<Block>,
    },
    Match {
        subject: Box<Expr>,
        arms: Vec<MatchArm>,
    },
    Handle {
        body: Block,
        clauses: Vec<HandleClause>,
    },
    Block(Block),
}

/// Effective type arguments for `ExprKind::Call`: uses `type_args` when non-empty,
/// otherwise falls back to legacy single `type_arg`.
pub fn effective_type_args<'a>(
    type_arg: &'a Option<TypeExpr>,
    type_args: &'a [TypeExpr],
) -> Vec<&'a TypeExpr> {
    if !type_args.is_empty() {
        type_args.iter().collect()
    } else if let Some(t) = type_arg {
        vec![t]
    } else {
        Vec::new()
    }
}

/// First effective type argument for single-type-arg calls such as `data.from_json<T>`.
pub fn first_type_arg<'a>(
    type_arg: &'a Option<TypeExpr>,
    type_args: &'a [TypeExpr],
) -> Option<&'a TypeExpr> {
    if !type_args.is_empty() {
        type_args.first()
    } else {
        type_arg.as_ref()
    }
}

// ============================================================================
// Compact zero-dependency binary AST codec (string-interned LEB128 format)
// Used by `dado-cli/build.rs` to pre-encode `selfhost/bootstrap.ast.json.gz`
// into a fast-loading embedded binary snapshot (`OUT_DIR/bootstrap.ast.bin`).
// ============================================================================

const BIN_AST_MAGIC: &[u8; 8] = b"DADOAST5";

struct BinWriter {
    buf: Vec<u8>,
    strings: Vec<String>,
    str_map: std::collections::HashMap<String, usize>,
}

impl BinWriter {
    fn new() -> Self {
        Self {
            buf: Vec::with_capacity(256 * 1024),
            strings: Vec::with_capacity(4096),
            str_map: std::collections::HashMap::with_capacity(4096),
        }
    }

    #[inline]
    fn write_u8(&mut self, v: u8) {
        self.buf.push(v);
    }

    #[inline]
    fn write_bool(&mut self, v: bool) {
        self.buf.push(u8::from(v));
    }

    #[inline]
    fn write_u64(&mut self, mut v: u64) {
        while v >= 0x80 {
            self.buf.push(((v as u8) & 0x7f) | 0x80);
            v >>= 7;
        }
        self.buf.push(v as u8);
    }

    #[inline]
    fn write_usize(&mut self, v: usize) {
        self.write_u64(v as u64);
    }

    #[inline]
    fn write_i64(&mut self, v: i64) {
        let zz = ((v << 1) ^ (v >> 63)) as u64;
        self.write_u64(zz);
    }

    #[inline]
    fn write_f64(&mut self, v: f64) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    #[inline]
    fn write_str(&mut self, s: &str) {
        let id = if let Some(&idx) = self.str_map.get(s) {
            idx
        } else {
            let idx = self.strings.len();
            self.strings.push(s.to_string());
            self.str_map.insert(s.to_string(), idx);
            idx
        };
        self.write_usize(id);
    }

    #[inline]
    fn write_span(&mut self, sp: &Span) {
        self.write_usize(sp.offset);
        self.write_usize(sp.len);
        self.write_usize(sp.line);
        self.write_usize(sp.col);
    }

    fn write_opt_str(&mut self, s: &Option<String>) {
        match s {
            Some(v) => {
                self.write_bool(true);
                self.write_str(v);
            }
            None => self.write_bool(false),
        }
    }

    fn write_type_expr(&mut self, ty: &TypeExpr) {
        match ty {
            TypeExpr::Int(range) => {
                self.write_u8(0);
                match range {
                    Some((lo, hi)) => {
                        self.write_bool(true);
                        self.write_i64(*lo);
                        self.write_i64(*hi);
                    }
                    None => self.write_bool(false),
                }
            }
            TypeExpr::Float => self.write_u8(1),
            TypeExpr::Bool => self.write_u8(2),
            TypeExpr::Str(ne) => {
                self.write_u8(3);
                self.write_bool(*ne);
            }
            TypeExpr::Path => self.write_u8(4),
            TypeExpr::Any => self.write_u8(5),
            TypeExpr::Enum(vs) => {
                self.write_u8(6);
                self.write_usize(vs.len());
                for v in vs {
                    self.write_str(v);
                }
            }
            TypeExpr::TaggedEnum(vs) => {
                self.write_u8(7);
                self.write_usize(vs.len());
                for v in vs {
                    self.write_str(&v.name);
                    match &v.payload {
                        Some(p) => {
                            self.write_bool(true);
                            self.write_type_expr(p);
                        }
                        None => self.write_bool(false),
                    }
                }
            }
            TypeExpr::List(inner) => {
                self.write_u8(8);
                self.write_type_expr(inner);
            }
            TypeExpr::Map(k, v) => {
                self.write_u8(9);
                self.write_type_expr(k);
                self.write_type_expr(v);
            }
            TypeExpr::Record(fs) => {
                self.write_u8(10);
                self.write_usize(fs.len());
                for (k, v) in fs {
                    self.write_str(k);
                    self.write_type_expr(v);
                }
            }
            TypeExpr::Named(n) => {
                self.write_u8(11);
                self.write_str(n);
            }
            TypeExpr::Optional(inner) => {
                self.write_u8(12);
                self.write_type_expr(inner);
            }
            TypeExpr::Fallible(inner) => {
                self.write_u8(13);
                self.write_type_expr(inner);
            }
            TypeExpr::Bytes => self.write_u8(14),
            TypeExpr::App(name, args) => {
                self.write_u8(15);
                self.write_str(name);
                self.write_usize(args.len());
                for a in args {
                    self.write_type_expr(a);
                }
            }
            TypeExpr::Handle(tag) => {
                self.write_u8(16);
                self.write_str(tag);
            }
        }
    }

    fn write_field_spec(&mut self, f: &FieldSpec) {
        self.write_str(&f.name);
        self.write_type_expr(&f.ty);
        match &f.default {
            Some(e) => {
                self.write_bool(true);
                self.write_expr(e);
            }
            None => self.write_bool(false),
        }
        self.write_span(&f.span);
    }

    fn write_path_segs(&mut self, segs: &[PathSeg]) {
        self.write_usize(segs.len());
        for seg in segs {
            match seg {
                PathSeg::Field(f) => {
                    self.write_u8(0);
                    self.write_str(f);
                }
                PathSeg::Index(e) => {
                    self.write_u8(1);
                    self.write_expr(e);
                }
            }
        }
    }

    fn write_block(&mut self, b: &Block) {
        self.write_usize(b.stmts.len());
        for s in &b.stmts {
            self.write_stmt(s);
        }
        match &b.tail {
            Some(t) => {
                self.write_bool(true);
                self.write_expr(t);
            }
            None => self.write_bool(false),
        }
        self.write_span(&b.span);
    }

    fn write_stmt(&mut self, s: &Stmt) {
        match s {
            Stmt::Let { name, mutable, ty, value, span } => {
                self.write_u8(0);
                self.write_str(name);
                self.write_bool(*mutable);
                match ty {
                    Some(t) => {
                        self.write_bool(true);
                        self.write_type_expr(t);
                    }
                    None => self.write_bool(false),
                }
                self.write_expr(value);
                self.write_span(span);
            }
            Stmt::Assign { name, path, value, span } => {
                self.write_u8(1);
                self.write_str(name);
                self.write_path_segs(path);
                self.write_expr(value);
                self.write_span(span);
            }
            Stmt::IndexAssign { target, index, value, span } => {
                self.write_u8(2);
                self.write_str(target);
                self.write_expr(index);
                self.write_expr(value);
                self.write_span(span);
            }
            Stmt::Push { target, path, value, span } => {
                self.write_u8(3);
                self.write_str(target);
                self.write_path_segs(path);
                self.write_expr(value);
                self.write_span(span);
            }
            Stmt::Ret { value, span } => {
                self.write_u8(4);
                self.write_expr(value);
                self.write_span(span);
            }
            Stmt::For { var, iter, body, span } => {
                self.write_u8(5);
                self.write_str(var);
                self.write_expr(iter);
                self.write_block(body);
                self.write_span(span);
            }
            Stmt::While { cond, body, span } => {
                self.write_u8(6);
                self.write_expr(cond);
                self.write_block(body);
                self.write_span(span);
            }
            Stmt::Break { span } => {
                self.write_u8(7);
                self.write_span(span);
            }
            Stmt::Continue { span } => {
                self.write_u8(8);
                self.write_span(span);
            }
            Stmt::Expr(e) => {
                self.write_u8(9);
                self.write_expr(e);
            }
        }
    }

    fn write_expr(&mut self, e: &Expr) {
        match &e.kind {
            ExprKind::Int(v) => {
                self.write_u8(0);
                self.write_i64(*v);
            }
            ExprKind::Float(v) => {
                self.write_u8(1);
                self.write_f64(*v);
            }
            ExprKind::Bool(b) => {
                self.write_u8(2);
                self.write_bool(*b);
            }
            ExprKind::Str(s) => {
                self.write_u8(3);
                self.write_str(s);
            }
            ExprKind::FStr(parts) => {
                self.write_u8(4);
                self.write_usize(parts.len());
                for p in parts {
                    match p {
                        FStrPart::Lit(s) => {
                            self.write_u8(0);
                            self.write_str(s);
                        }
                        FStrPart::Expr(sub) => {
                            self.write_u8(1);
                            self.write_expr(sub);
                        }
                    }
                }
            }
            ExprKind::None => self.write_u8(5),
            ExprKind::Ident(s) => {
                self.write_u8(6);
                self.write_str(s);
            }
            ExprKind::List(xs) => {
                self.write_u8(7);
                self.write_usize(xs.len());
                for x in xs {
                    self.write_expr(x);
                }
            }
            ExprKind::Record(es) => {
                self.write_u8(8);
                self.write_usize(es.len());
                for en in es {
                    match en {
                        RecordEntry::Field(k, v) => {
                            self.write_u8(0);
                            self.write_str(k);
                            self.write_expr(v);
                        }
                        RecordEntry::Spread(v) => {
                            self.write_u8(1);
                            self.write_expr(v);
                        }
                    }
                }
            }
            ExprKind::Unary { op, expr } => {
                self.write_u8(9);
                self.write_u8(match op {
                    UnaryOp::Not => 0,
                    UnaryOp::Neg => 1,
                    UnaryOp::BitNot => 2,
                });
                self.write_expr(expr);
            }
            ExprKind::Binary { op, left, right } => {
                self.write_u8(10);
                self.write_u8(match op {
                    BinOp::Or => 0,
                    BinOp::And => 1,
                    BinOp::Eq => 2,
                    BinOp::Ne => 3,
                    BinOp::Lt => 4,
                    BinOp::Le => 5,
                    BinOp::Gt => 6,
                    BinOp::Ge => 7,
                    BinOp::Add => 8,
                    BinOp::Sub => 9,
                    BinOp::Mul => 10,
                    BinOp::Div => 11,
                    BinOp::Mod => 12,
                    BinOp::Coalesce => 13,
                    BinOp::ErrFallback => 14,
                    BinOp::Pipe => 15,
                    BinOp::BitAnd => 16,
                    BinOp::BitOr => 17,
                    BinOp::BitXor => 18,
                    BinOp::Shl => 19,
                    BinOp::Shr => 20,
                });
                self.write_expr(left);
                self.write_expr(right);
            }
            ExprKind::Field { target, field } => {
                self.write_u8(11);
                self.write_expr(target);
                self.write_str(field);
            }
            ExprKind::Index { target, index } => {
                self.write_u8(12);
                self.write_expr(target);
                self.write_expr(index);
            }
            ExprKind::Slice { target, start, end } => {
                self.write_u8(13);
                self.write_expr(target);
                match start {
                    Some(s) => {
                        self.write_bool(true);
                        self.write_expr(s);
                    }
                    None => self.write_bool(false),
                }
                match end {
                    Some(en) => {
                        self.write_bool(true);
                        self.write_expr(en);
                    }
                    None => self.write_bool(false),
                }
            }
            ExprKind::Pop { target, path } => {
                self.write_u8(14);
                self.write_str(target);
                self.write_path_segs(path);
            }
            ExprKind::Remove { target, path, key } => {
                self.write_u8(15);
                self.write_str(target);
                self.write_path_segs(path);
                self.write_expr(key);
            }
            ExprKind::Call { callee, type_arg, type_args, args } => {
                self.write_u8(16);
                self.write_expr(callee);
                match type_arg {
                    Some(t) => {
                        self.write_bool(true);
                        self.write_type_expr(t);
                    }
                    None => self.write_bool(false),
                }
                self.write_usize(type_args.len());
                for t in type_args {
                    self.write_type_expr(t);
                }
                self.write_usize(args.len());
                for a in args {
                    self.write_opt_str(&a.name);
                    self.write_expr(&a.value);
                    self.write_span(&a.span);
                }
            }
            ExprKind::Try(inner) => {
                self.write_u8(17);
                self.write_expr(inner);
            }
            ExprKind::ErrVal { code, detail } => {
                self.write_u8(18);
                self.write_expr(code);
                match detail {
                    Some(d) => {
                        self.write_bool(true);
                        self.write_expr(d);
                    }
                    None => self.write_bool(false),
                }
            }
            ExprKind::Lambda { params, body } => {
                self.write_u8(19);
                self.write_usize(params.len());
                for p in params {
                    self.write_str(p);
                }
                self.write_expr(body);
            }
            ExprKind::If { cond, then_block, else_block } => {
                self.write_u8(20);
                self.write_expr(cond);
                self.write_block(then_block);
                match else_block {
                    Some(eb) => {
                        self.write_bool(true);
                        self.write_block(eb);
                    }
                    None => self.write_bool(false),
                }
            }
            ExprKind::Match { subject, arms } => {
                self.write_u8(21);
                self.write_expr(subject);
                self.write_usize(arms.len());
                for arm in arms {
                    match &arm.pat {
                        MatchPat::Ok(s) => {
                            self.write_u8(0);
                            self.write_str(s);
                        }
                        MatchPat::Err(s) => {
                            self.write_u8(1);
                            self.write_str(s);
                        }
                        MatchPat::Some(s) => {
                            self.write_u8(2);
                            self.write_str(s);
                        }
                        MatchPat::None => self.write_u8(3),
                        MatchPat::Str(s) => {
                            self.write_u8(4);
                            self.write_str(s);
                        }
                        MatchPat::Int(n) => {
                            self.write_u8(5);
                            self.write_i64(*n);
                        }
                        MatchPat::Bool(b) => {
                            self.write_u8(6);
                            self.write_bool(*b);
                        }
                        MatchPat::Variant { enum_name, variant, bind } => {
                            self.write_u8(7);
                            self.write_str(enum_name);
                            self.write_str(variant);
                            self.write_opt_str(bind);
                        }
                        MatchPat::Wild => self.write_u8(8),
                    }
                    self.write_expr(&arm.body);
                    self.write_span(&arm.span);
                }
            }
            ExprKind::Block(b) => {
                self.write_u8(22);
                self.write_block(b);
            }
            ExprKind::Handle { body, clauses } => {
                self.write_u8(23);
                self.write_block(body);
                self.write_usize(clauses.len());
                for cl in clauses {
                    self.write_str(&cl.effect);
                    self.write_str(&cl.op);
                    self.write_usize(cl.params.len());
                    for p in &cl.params {
                        self.write_str(p);
                    }
                    self.write_str(&cl.resume);
                    self.write_expr(&cl.body);
                    self.write_span(&cl.span);
                }
            }
        }
        self.write_span(&e.span);
    }

    fn write_module(&mut self, m: &Module) {
        self.write_str(&m.file);
        self.write_usize(m.uses.len());
        for u in &m.uses {
            self.write_str(&u.path);
            self.write_usize(u.names.len());
            for n in &u.names {
                self.write_str(n);
            }
            self.write_span(&u.span);
        }
        self.write_usize(m.types.len());
        for t in &m.types {
            self.write_str(&t.name);
            self.write_usize(t.type_params.len());
            for tp in &t.type_params {
                self.write_str(tp);
            }
            self.write_type_expr(&t.ty);
            self.write_span(&t.span);
        }
        self.write_usize(m.effects.len());
        for eff in &m.effects {
            self.write_str(&eff.name);
            self.write_usize(eff.ops.len());
            for op in &eff.ops {
                self.write_str(&op.name);
                self.write_usize(op.params.len());
                for (pn, pt) in &op.params {
                    self.write_str(pn);
                    self.write_type_expr(pt);
                }
                self.write_type_expr(&op.ret_ty);
                self.write_span(&op.span);
            }
            self.write_span(&eff.span);
        }
        self.write_usize(m.fns.len());
        for f in &m.fns {
            self.write_str(&f.name);
            self.write_usize(f.type_params.len());
            for tp in &f.type_params {
                self.write_str(tp);
            }
            self.write_usize(f.params.len());
            for (pn, pt) in &f.params {
                self.write_str(pn);
                self.write_type_expr(pt);
            }
            match &f.ret_ty {
                Some(rt) => {
                    self.write_bool(true);
                    self.write_type_expr(rt);
                }
                None => self.write_bool(false),
            }
            self.write_usize(f.effects.len());
            for eff in &f.effects {
                self.write_str(eff);
            }
            match &f.extern_spec {
                Some(es) => {
                    self.write_bool(true);
                    self.write_str(&es.abi);
                    self.write_str(&es.symbol);
                    self.write_str(&es.cap);
                }
                None => self.write_bool(false),
            }
            self.write_block(&f.body);
            self.write_span(&f.span);
        }
        self.write_usize(m.cells.len());
        for c in &m.cells {
            self.write_str(&c.name);
            self.write_usize(c.caps.len());
            for (cn, sp) in &c.caps {
                self.write_str(cn);
                self.write_span(sp);
            }
            self.write_usize(c.inputs.len());
            for inp in &c.inputs {
                self.write_field_spec(inp);
            }
            self.write_usize(c.outputs.len());
            for outp in &c.outputs {
                self.write_field_spec(outp);
            }
            self.write_block(&c.run);
            self.write_span(&c.span);
        }
        self.write_usize(m.wires.len());
        for w in &m.wires {
            self.write_str(&w.name);
            self.write_usize(w.inputs.len());
            for inp in &w.inputs {
                self.write_field_spec(inp);
            }
            self.write_usize(w.outputs.len());
            for outp in &w.outputs {
                self.write_field_spec(outp);
            }
            self.write_block(&w.body);
            self.write_span(&w.span);
        }
    }
}

struct BinReader<'a> {
    data: &'a [u8],
    pos: usize,
    strings: Vec<&'a str>,
}

impl<'a> BinReader<'a> {
    #[inline]
    fn read_u8(&mut self) -> Result<u8, String> {
        if self.pos >= self.data.len() {
            return Err("unexpected EOF in binary AST".into());
        }
        let b = self.data[self.pos];
        self.pos += 1;
        Ok(b)
    }

    #[inline]
    fn read_bool(&mut self) -> Result<bool, String> {
        Ok(self.read_u8()? != 0)
    }

    #[inline]
    fn read_u64(&mut self) -> Result<u64, String> {
        let mut out = 0u64;
        let mut shift = 0u32;
        loop {
            let b = self.read_u8()?;
            out |= ((b & 0x7f) as u64) << shift;
            if (b & 0x80) == 0 {
                return Ok(out);
            }
            shift += 7;
            if shift >= 64 {
                return Err("varint overflow in binary AST".into());
            }
        }
    }

    #[inline]
    fn read_usize(&mut self) -> Result<usize, String> {
        Ok(self.read_u64()? as usize)
    }

    #[inline]
    fn read_i64(&mut self) -> Result<i64, String> {
        let zz = self.read_u64()?;
        Ok(((zz >> 1) as i64) ^ -((zz & 1) as i64))
    }

    #[inline]
    fn read_f64(&mut self) -> Result<f64, String> {
        if self.pos + 8 > self.data.len() {
            return Err("unexpected EOF reading f64".into());
        }
        let mut arr = [0u8; 8];
        arr.copy_from_slice(&self.data[self.pos..self.pos + 8]);
        self.pos += 8;
        Ok(f64::from_le_bytes(arr))
    }

    #[inline]
    fn read_str(&mut self) -> Result<String, String> {
        let id = self.read_usize()?;
        self.strings
            .get(id)
            .map(|s| (*s).to_string())
            .ok_or_else(|| format!("invalid string id {} in binary AST", id))
    }

    #[inline]
    fn read_opt_str(&mut self) -> Result<Option<String>, String> {
        if self.read_bool()? {
            Ok(Some(self.read_str()?))
        } else {
            Ok(None)
        }
    }

    #[inline]
    fn read_span(&mut self) -> Result<Span, String> {
        Ok(Span {
            offset: self.read_usize()?,
            len: self.read_usize()?,
            line: self.read_usize()?,
            col: self.read_usize()?,
        })
    }

    fn read_type_expr(&mut self) -> Result<TypeExpr, String> {
        match self.read_u8()? {
            0 => {
                let range = if self.read_bool()? {
                    Some((self.read_i64()?, self.read_i64()?))
                } else {
                    None
                };
                Ok(TypeExpr::Int(range))
            }
            1 => Ok(TypeExpr::Float),
            2 => Ok(TypeExpr::Bool),
            3 => Ok(TypeExpr::Str(self.read_bool()?)),
            4 => Ok(TypeExpr::Path),
            5 => Ok(TypeExpr::Any),
            6 => {
                let n = self.read_usize()?;
                let mut vs = Vec::with_capacity(n);
                for _ in 0..n {
                    vs.push(self.read_str()?);
                }
                Ok(TypeExpr::Enum(vs))
            }
            7 => {
                let n = self.read_usize()?;
                let mut vs = Vec::with_capacity(n);
                for _ in 0..n {
                    let name = self.read_str()?;
                    let payload = if self.read_bool()? {
                        Some(self.read_type_expr()?)
                    } else {
                        None
                    };
                    vs.push(EnumVariant { name, payload });
                }
                Ok(TypeExpr::TaggedEnum(vs))
            }
            8 => Ok(TypeExpr::List(Box::new(self.read_type_expr()?))),
            9 => Ok(TypeExpr::Map(
                Box::new(self.read_type_expr()?),
                Box::new(self.read_type_expr()?),
            )),
            10 => {
                let n = self.read_usize()?;
                let mut fs = Vec::with_capacity(n);
                for _ in 0..n {
                    fs.push((self.read_str()?, self.read_type_expr()?));
                }
                Ok(TypeExpr::Record(fs))
            }
            11 => Ok(TypeExpr::Named(self.read_str()?)),
            12 => Ok(TypeExpr::Optional(Box::new(self.read_type_expr()?))),
            13 => Ok(TypeExpr::Fallible(Box::new(self.read_type_expr()?))),
            14 => Ok(TypeExpr::Bytes),
            15 => {
                let name = self.read_str()?;
                let n = self.read_usize()?;
                let mut args = Vec::with_capacity(n);
                for _ in 0..n {
                    args.push(self.read_type_expr()?);
                }
                Ok(TypeExpr::App(name, args))
            }
            16 => Ok(TypeExpr::Handle(self.read_str()?)),
            t => Err(format!("invalid TypeExpr tag {} in binary AST", t)),
        }
    }

    fn read_field_spec(&mut self) -> Result<FieldSpec, String> {
        let name = self.read_str()?;
        let ty = self.read_type_expr()?;
        let default = if self.read_bool()? {
            Some(self.read_expr()?)
        } else {
            None
        };
        let span = self.read_span()?;
        Ok(FieldSpec { name, ty, default, span })
    }

    fn read_path_segs(&mut self) -> Result<Vec<PathSeg>, String> {
        let n = self.read_usize()?;
        let mut out = Vec::with_capacity(n);
        for _ in 0..n {
            match self.read_u8()? {
                0 => out.push(PathSeg::Field(self.read_str()?)),
                1 => out.push(PathSeg::Index(self.read_expr()?)),
                t => return Err(format!("invalid PathSeg tag {} in binary AST", t)),
            }
        }
        Ok(out)
    }

    fn read_block(&mut self) -> Result<Block, String> {
        let n = self.read_usize()?;
        let mut stmts = Vec::with_capacity(n);
        for _ in 0..n {
            stmts.push(self.read_stmt()?);
        }
        let tail = if self.read_bool()? {
            Some(Box::new(self.read_expr()?))
        } else {
            None
        };
        let span = self.read_span()?;
        Ok(Block { stmts, tail, span })
    }

    fn read_stmt(&mut self) -> Result<Stmt, String> {
        match self.read_u8()? {
            0 => {
                let name = self.read_str()?;
                let mutable = self.read_bool()?;
                let ty = if self.read_bool()? {
                    Some(self.read_type_expr()?)
                } else {
                    None
                };
                let value = self.read_expr()?;
                let span = self.read_span()?;
                Ok(Stmt::Let { name, mutable, ty, value, span })
            }
            1 => {
                let name = self.read_str()?;
                let path = self.read_path_segs()?;
                let value = self.read_expr()?;
                let span = self.read_span()?;
                Ok(Stmt::Assign { name, path, value, span })
            }
            2 => {
                let target = self.read_str()?;
                let index = self.read_expr()?;
                let value = self.read_expr()?;
                let span = self.read_span()?;
                Ok(Stmt::IndexAssign { target, index, value, span })
            }
            3 => {
                let target = self.read_str()?;
                let path = self.read_path_segs()?;
                let value = self.read_expr()?;
                let span = self.read_span()?;
                Ok(Stmt::Push { target, path, value, span })
            }
            4 => {
                let value = self.read_expr()?;
                let span = self.read_span()?;
                Ok(Stmt::Ret { value, span })
            }
            5 => {
                let var = self.read_str()?;
                let iter = self.read_expr()?;
                let body = self.read_block()?;
                let span = self.read_span()?;
                Ok(Stmt::For { var, iter, body, span })
            }
            6 => {
                let cond = self.read_expr()?;
                let body = self.read_block()?;
                let span = self.read_span()?;
                Ok(Stmt::While { cond, body, span })
            }
            7 => Ok(Stmt::Break { span: self.read_span()? }),
            8 => Ok(Stmt::Continue { span: self.read_span()? }),
            9 => Ok(Stmt::Expr(self.read_expr()?)),
            t => Err(format!("invalid Stmt tag {} in binary AST", t)),
        }
    }

    fn read_expr(&mut self) -> Result<Expr, String> {
        let kind = match self.read_u8()? {
            0 => ExprKind::Int(self.read_i64()?),
            1 => ExprKind::Float(self.read_f64()?),
            2 => ExprKind::Bool(self.read_bool()?),
            3 => ExprKind::Str(self.read_str()?),
            4 => {
                let n = self.read_usize()?;
                let mut parts = Vec::with_capacity(n);
                for _ in 0..n {
                    match self.read_u8()? {
                        0 => parts.push(FStrPart::Lit(self.read_str()?)),
                        1 => parts.push(FStrPart::Expr(self.read_expr()?)),
                        t => return Err(format!("invalid FStrPart tag {}", t)),
                    }
                }
                ExprKind::FStr(parts)
            }
            5 => ExprKind::None,
            6 => ExprKind::Ident(self.read_str()?),
            7 => {
                let n = self.read_usize()?;
                let mut xs = Vec::with_capacity(n);
                for _ in 0..n {
                    xs.push(self.read_expr()?);
                }
                ExprKind::List(xs)
            }
            8 => {
                let n = self.read_usize()?;
                let mut es = Vec::with_capacity(n);
                for _ in 0..n {
                    match self.read_u8()? {
                        0 => es.push(RecordEntry::Field(self.read_str()?, self.read_expr()?)),
                        1 => es.push(RecordEntry::Spread(self.read_expr()?)),
                        t => return Err(format!("invalid RecordEntry tag {}", t)),
                    }
                }
                ExprKind::Record(es)
            }
            9 => {
                let op = match self.read_u8()? {
                    0 => UnaryOp::Not,
                    1 => UnaryOp::Neg,
                    2 => UnaryOp::BitNot,
                    t => return Err(format!("invalid UnaryOp tag {}", t)),
                };
                ExprKind::Unary {
                    op,
                    expr: Box::new(self.read_expr()?),
                }
            }
            10 => {
                let op = match self.read_u8()? {
                    0 => BinOp::Or,
                    1 => BinOp::And,
                    2 => BinOp::Eq,
                    3 => BinOp::Ne,
                    4 => BinOp::Lt,
                    5 => BinOp::Le,
                    6 => BinOp::Gt,
                    7 => BinOp::Ge,
                    8 => BinOp::Add,
                    9 => BinOp::Sub,
                    10 => BinOp::Mul,
                    11 => BinOp::Div,
                    12 => BinOp::Mod,
                    13 => BinOp::Coalesce,
                    14 => BinOp::ErrFallback,
                    15 => BinOp::Pipe,
                    16 => BinOp::BitAnd,
                    17 => BinOp::BitOr,
                    18 => BinOp::BitXor,
                    19 => BinOp::Shl,
                    20 => BinOp::Shr,
                    t => return Err(format!("invalid BinOp tag {}", t)),
                };
                ExprKind::Binary {
                    op,
                    left: Box::new(self.read_expr()?),
                    right: Box::new(self.read_expr()?),
                }
            }
            11 => ExprKind::Field {
                target: Box::new(self.read_expr()?),
                field: self.read_str()?,
            },
            12 => ExprKind::Index {
                target: Box::new(self.read_expr()?),
                index: Box::new(self.read_expr()?),
            },
            13 => {
                let target = Box::new(self.read_expr()?);
                let start = if self.read_bool()? {
                    Some(Box::new(self.read_expr()?))
                } else {
                    None
                };
                let end = if self.read_bool()? {
                    Some(Box::new(self.read_expr()?))
                } else {
                    None
                };
                ExprKind::Slice { target, start, end }
            }
            14 => ExprKind::Pop {
                target: self.read_str()?,
                path: self.read_path_segs()?,
            },
            15 => ExprKind::Remove {
                target: self.read_str()?,
                path: self.read_path_segs()?,
                key: Box::new(self.read_expr()?),
            },
            16 => {
                let callee = Box::new(self.read_expr()?);
                let type_arg = if self.read_bool()? {
                    Some(self.read_type_expr()?)
                } else {
                    None
                };
                let n_ta = self.read_usize()?;
                let mut type_args = Vec::with_capacity(n_ta);
                for _ in 0..n_ta {
                    type_args.push(self.read_type_expr()?);
                }
                let n = self.read_usize()?;
                let mut args = Vec::with_capacity(n);
                for _ in 0..n {
                    let name = self.read_opt_str()?;
                    let value = self.read_expr()?;
                    let span = self.read_span()?;
                    args.push(CallArg { name, value, span });
                }
                ExprKind::Call { callee, type_arg, type_args, args }
            }
            17 => ExprKind::Try(Box::new(self.read_expr()?)),
            18 => {
                let code = Box::new(self.read_expr()?);
                let detail = if self.read_bool()? {
                    Some(Box::new(self.read_expr()?))
                } else {
                    None
                };
                ExprKind::ErrVal { code, detail }
            }
            19 => {
                let n = self.read_usize()?;
                let mut params = Vec::with_capacity(n);
                for _ in 0..n {
                    params.push(self.read_str()?);
                }
                let body = Box::new(self.read_expr()?);
                ExprKind::Lambda { params, body }
            }
            20 => {
                let cond = Box::new(self.read_expr()?);
                let then_block = self.read_block()?;
                let else_block = if self.read_bool()? {
                    Some(self.read_block()?)
                } else {
                    None
                };
                ExprKind::If { cond, then_block, else_block }
            }
            21 => {
                let subject = Box::new(self.read_expr()?);
                let n = self.read_usize()?;
                let mut arms = Vec::with_capacity(n);
                for _ in 0..n {
                    let pat = match self.read_u8()? {
                        0 => MatchPat::Ok(self.read_str()?),
                        1 => MatchPat::Err(self.read_str()?),
                        2 => MatchPat::Some(self.read_str()?),
                        3 => MatchPat::None,
                        4 => MatchPat::Str(self.read_str()?),
                        5 => MatchPat::Int(self.read_i64()?),
                        6 => MatchPat::Bool(self.read_bool()?),
                        7 => MatchPat::Variant {
                            enum_name: self.read_str()?,
                            variant: self.read_str()?,
                            bind: self.read_opt_str()?,
                        },
                        8 => MatchPat::Wild,
                        t => return Err(format!("invalid MatchPat tag {}", t)),
                    };
                    let body = self.read_expr()?;
                    let span = self.read_span()?;
                    arms.push(MatchArm { pat, body, span });
                }
                ExprKind::Match { subject, arms }
            }
            22 => ExprKind::Block(self.read_block()?),
            23 => {
                let body = self.read_block()?;
                let n = self.read_usize()?;
                let mut clauses = Vec::with_capacity(n);
                for _ in 0..n {
                    let effect = self.read_str()?;
                    let op = self.read_str()?;
                    let np = self.read_usize()?;
                    let mut params = Vec::with_capacity(np);
                    for _ in 0..np {
                        params.push(self.read_str()?);
                    }
                    let resume = self.read_str()?;
                    let body = self.read_expr()?;
                    let span = self.read_span()?;
                    clauses.push(HandleClause {
                        effect,
                        op,
                        params,
                        resume,
                        body,
                        span,
                    });
                }
                ExprKind::Handle { body, clauses }
            }
            t => return Err(format!("invalid ExprKind tag {} in binary AST", t)),
        };
        let span = self.read_span()?;
        Ok(Expr { kind, span })
    }

    fn read_module(&mut self) -> Result<Module, String> {
        let file = self.read_str()?;
        let n_uses = self.read_usize()?;
        let mut uses = Vec::with_capacity(n_uses);
        for _ in 0..n_uses {
            let path = self.read_str()?;
            let nn = self.read_usize()?;
            let mut names = Vec::with_capacity(nn);
            for _ in 0..nn {
                names.push(self.read_str()?);
            }
            let span = self.read_span()?;
            uses.push(UseDecl { path, names, span });
        }
        let n_types = self.read_usize()?;
        let mut types = Vec::with_capacity(n_types);
        for _ in 0..n_types {
            let name = self.read_str()?;
            let ntp = self.read_usize()?;
            let mut type_params = Vec::with_capacity(ntp);
            for _ in 0..ntp {
                type_params.push(self.read_str()?);
            }
            let ty = self.read_type_expr()?;
            let span = self.read_span()?;
            types.push(TypeDecl { name, type_params, ty, span });
        }
        let n_effects = self.read_usize()?;
        let mut effects = Vec::with_capacity(n_effects);
        for _ in 0..n_effects {
            let name = self.read_str()?;
            let n_ops = self.read_usize()?;
            let mut ops = Vec::with_capacity(n_ops);
            for _ in 0..n_ops {
                let op_name = self.read_str()?;
                let np = self.read_usize()?;
                let mut params = Vec::with_capacity(np);
                for _ in 0..np {
                    params.push((self.read_str()?, self.read_type_expr()?));
                }
                let ret_ty = self.read_type_expr()?;
                let span = self.read_span()?;
                ops.push(EffectOpDecl {
                    name: op_name,
                    params,
                    ret_ty,
                    span,
                });
            }
            let span = self.read_span()?;
            effects.push(EffectDecl { name, ops, span });
        }
        let n_fns = self.read_usize()?;
        let mut fns = Vec::with_capacity(n_fns);
        for _ in 0..n_fns {
            let name = self.read_str()?;
            let ntp = self.read_usize()?;
            let mut type_params = Vec::with_capacity(ntp);
            for _ in 0..ntp {
                type_params.push(self.read_str()?);
            }
            let np = self.read_usize()?;
            let mut params = Vec::with_capacity(np);
            for _ in 0..np {
                params.push((self.read_str()?, self.read_type_expr()?));
            }
            let ret_ty = if self.read_bool()? {
                Some(self.read_type_expr()?)
            } else {
                None
            };
            let neff = self.read_usize()?;
            let mut fn_effects = Vec::with_capacity(neff);
            for _ in 0..neff {
                fn_effects.push(self.read_str()?);
            }
            let extern_spec = if self.read_bool()? {
                Some(ExternSpec {
                    abi: self.read_str()?,
                    symbol: self.read_str()?,
                    cap: self.read_str()?,
                })
            } else {
                None
            };
            let body = self.read_block()?;
            let span = self.read_span()?;
            fns.push(FnDecl {
                name,
                type_params,
                params,
                ret_ty,
                effects: fn_effects,
                extern_spec,
                body,
                span,
            });
        }
        let n_cells = self.read_usize()?;
        let mut cells = Vec::with_capacity(n_cells);
        for _ in 0..n_cells {
            let name = self.read_str()?;
            let nc = self.read_usize()?;
            let mut caps = Vec::with_capacity(nc);
            for _ in 0..nc {
                caps.push((self.read_str()?, self.read_span()?));
            }
            let ni = self.read_usize()?;
            let mut inputs = Vec::with_capacity(ni);
            for _ in 0..ni {
                inputs.push(self.read_field_spec()?);
            }
            let no = self.read_usize()?;
            let mut outputs = Vec::with_capacity(no);
            for _ in 0..no {
                outputs.push(self.read_field_spec()?);
            }
            let run = self.read_block()?;
            let span = self.read_span()?;
            cells.push(CellDecl { name, caps, inputs, outputs, run, span });
        }
        let n_wires = self.read_usize()?;
        let mut wires = Vec::with_capacity(n_wires);
        for _ in 0..n_wires {
            let name = self.read_str()?;
            let ni = self.read_usize()?;
            let mut inputs = Vec::with_capacity(ni);
            for _ in 0..ni {
                inputs.push(self.read_field_spec()?);
            }
            let no = self.read_usize()?;
            let mut outputs = Vec::with_capacity(no);
            for _ in 0..no {
                outputs.push(self.read_field_spec()?);
            }
            let body = self.read_block()?;
            let span = self.read_span()?;
            wires.push(WireDecl { name, inputs, outputs, body, span });
        }
        Ok(Module { file, uses, types, effects, fns, cells, wires })
    }
}

/// Encode `(entry, modules)` into a compact string-interned binary AST blob.
pub fn encode_bootstrap_bin(
    entry: &str,
    modules: &std::collections::BTreeMap<String, Module>,
) -> Vec<u8> {
    let mut w = BinWriter::new();
    w.write_str(entry);
    w.write_usize(modules.len());
    for (k, m) in modules {
        w.write_str(k);
        w.write_module(m);
    }
    let mut out = Vec::with_capacity(8 + w.strings.len() * 12 + w.buf.len());
    out.extend_from_slice(BIN_AST_MAGIC);
    // Write string table header directly into `out`.
    fn push_varint(dst: &mut Vec<u8>, mut v: u64) {
        while v >= 0x80 {
            dst.push(((v as u8) & 0x7f) | 0x80);
            v >>= 7;
        }
        dst.push(v as u8);
    }
    push_varint(&mut out, w.strings.len() as u64);
    for s in &w.strings {
        push_varint(&mut out, s.len() as u64);
        out.extend_from_slice(s.as_bytes());
    }
    out.extend_from_slice(&w.buf);
    out
}

/// Decode a compact binary AST blob produced by `encode_bootstrap_bin`.
pub fn decode_bootstrap_bin(
    data: &[u8],
) -> Result<(String, std::collections::BTreeMap<String, Module>), String> {
    if data.len() < 8 || &data[..8] != BIN_AST_MAGIC {
        return Err("invalid binary AST magic header".into());
    }
    let mut r = BinReader {
        data,
        pos: 8,
        strings: Vec::new(),
    };
    let n_strings = r.read_usize()?;
    let mut strings = Vec::with_capacity(n_strings);
    for _ in 0..n_strings {
        let slen = r.read_usize()?;
        if r.pos + slen > r.data.len() {
            return Err("unexpected EOF reading string table".into());
        }
        let s = std::str::from_utf8(&r.data[r.pos..r.pos + slen])
            .map_err(|e| format!("invalid UTF-8 in binary AST string table: {}", e))?;
        r.pos += slen;
        strings.push(s);
    }
    r.strings = strings;
    let entry = r.read_str()?;
    let n_mods = r.read_usize()?;
    let mut modules = std::collections::BTreeMap::new();
    for _ in 0..n_mods {
        let k = r.read_str()?;
        let m = r.read_module()?;
        modules.insert(k, m);
    }
    Ok((entry, modules))
}
