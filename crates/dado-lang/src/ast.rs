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
    pub fns: Vec<FnDecl>,
    #[serde(default)]
    pub cells: Vec<CellDecl>,
    #[serde(default)]
    pub wires: Vec<WireDecl>,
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
    Path,
    Any,
    Enum(Vec<String>),
    TaggedEnum(Vec<EnumVariant>),
    List(Box<TypeExpr>),
    Map(Box<TypeExpr>, Box<TypeExpr>),
    Record(Vec<(String, TypeExpr)>),
    Named(String),
    Optional(Box<TypeExpr>),
    Fallible(Box<TypeExpr>),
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
            TypeExpr::Optional(t) => format!("{}?", t.display_compact()),
            TypeExpr::Fallible(t) => format!("{}!", t.display_compact()),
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FnDecl {
    pub name: String,
    #[serde(default)]
    pub params: Vec<(String, TypeExpr)>,
    #[serde(default)]
    pub ret_ty: Option<TypeExpr>,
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
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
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
            BinOp::Eq => "==",
            BinOp::Ne => "!=",
            BinOp::Lt => "<",
            BinOp::Le => "<=",
            BinOp::Gt => ">",
            BinOp::Ge => ">=",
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
    Block(Block),
}
