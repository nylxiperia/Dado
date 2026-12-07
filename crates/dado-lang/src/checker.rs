use crate::abi::CapabilityRegistry;
use crate::ast::*;
use crate::bytecode::BuiltinId;
use crate::diag::{Diagnostic, RepairReceipt, Span, edit_distance};
use crate::loader::{ModuleScope, Program};
use std::collections::{BTreeMap, BTreeSet};

const RESERVED_CLI_FIELDS: &[&str] = &[
    "help", "schema", "format", "max_chars", "write_fix", "profile", "frontend",
];

const PURE_BUILTINS: &[&str] = &[
    "ok", "str", "int", "float",
    "map", "flat_map", "filter_map", "filter",
    "take", "skip", "slice", "reverse", "unique",
    "sum", "sort_by", "fold",
    "any", "all", "find", "group_by",
    "keys", "values", "entries",
];

pub struct CheckReport {
    pub diags: Vec<Diagnostic>,
    pub repairs: Vec<RepairReceipt>,
    pub auto_added_caps: Vec<String>,
    pub effective_caps: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
enum Ty {
    Never,
    NoneLit,
    Any,
    Int,
    Float,
    Bool,
    Str,
    Path,
    Enum(Vec<String>),
    TaggedEnum {
        name: Option<String>,
        variants: Vec<(String, Option<Ty>)>,
    },
    List(Box<Ty>),
    Map(Box<Ty>, Box<Ty>),
    Record(Vec<(String, Ty)>),
    Named(String),
    Optional(Box<Ty>),
    Fallible(Box<Ty>),
    ErrObj,
}

impl Ty {
    fn from_ast(t: &TypeExpr) -> Self {
        match t {
            TypeExpr::Int(_) => Ty::Int,
            TypeExpr::Float => Ty::Float,
            TypeExpr::Bool => Ty::Bool,
            TypeExpr::Str(_) => Ty::Str,
            TypeExpr::Path => Ty::Path,
            TypeExpr::Any => Ty::Any,
            TypeExpr::Enum(vs) => Ty::Enum(vs.clone()),
            TypeExpr::TaggedEnum(vs) => Ty::TaggedEnum {
                name: None,
                variants: vs
                    .iter()
                    .map(|v| (v.name.clone(), v.payload.as_ref().map(Ty::from_ast)))
                    .collect(),
            },
            TypeExpr::List(inner) => Ty::List(Box::new(Ty::from_ast(inner))),
            TypeExpr::Map(k, v) => Ty::Map(Box::new(Ty::from_ast(k)), Box::new(Ty::from_ast(v))),
            TypeExpr::Record(fs) => {
                Ty::Record(fs.iter().map(|(k, v)| (k.clone(), Ty::from_ast(v))).collect())
            }
            TypeExpr::Named(n) => Ty::Named(n.clone()),
            TypeExpr::Optional(inner) => Ty::Optional(Box::new(Ty::from_ast(inner))),
            TypeExpr::Fallible(inner) => Ty::Fallible(Box::new(Ty::from_ast(inner))),
        }
    }

    fn from_ast_in_scope(t: &TypeExpr, mod_scope: &ModuleScope) -> Self {
        match t {
            TypeExpr::Int(_) => Ty::Int,
            TypeExpr::Float => Ty::Float,
            TypeExpr::Bool => Ty::Bool,
            TypeExpr::Str(_) => Ty::Str,
            TypeExpr::Path => Ty::Path,
            TypeExpr::Any => Ty::Any,
            TypeExpr::Enum(vs) => Ty::Enum(vs.clone()),
            TypeExpr::TaggedEnum(vs) => Ty::TaggedEnum {
                name: None,
                variants: vs
                    .iter()
                    .map(|v| {
                        (
                            v.name.clone(),
                            v.payload
                                .as_ref()
                                .map(|p| Ty::from_ast_in_scope(p, mod_scope)),
                        )
                    })
                    .collect(),
            },
            TypeExpr::List(inner) => {
                Ty::List(Box::new(Ty::from_ast_in_scope(inner, mod_scope)))
            }
            TypeExpr::Map(k, v) => Ty::Map(
                Box::new(Ty::from_ast_in_scope(k, mod_scope)),
                Box::new(Ty::from_ast_in_scope(v, mod_scope)),
            ),
            TypeExpr::Record(fs) => Ty::Record(
                fs.iter()
                    .map(|(k, v)| (k.clone(), Ty::from_ast_in_scope(v, mod_scope)))
                    .collect(),
            ),
            TypeExpr::Named(n) => Ty::Named(
                mod_scope
                    .types
                    .get(n)
                    .cloned()
                    .unwrap_or_else(|| n.clone()),
            ),
            TypeExpr::Optional(inner) => {
                Ty::Optional(Box::new(Ty::from_ast_in_scope(inner, mod_scope)))
            }
            TypeExpr::Fallible(inner) => {
                Ty::Fallible(Box::new(Ty::from_ast_in_scope(inner, mod_scope)))
            }
        }
    }

    fn display_compact(&self) -> String {
        match self {
            Ty::Never => "never".into(),
            Ty::NoneLit => "none".into(),
            Ty::Any => "any".into(),
            Ty::Int => "int".into(),
            Ty::Float => "float".into(),
            Ty::Bool => "bool".into(),
            Ty::Str => "str".into(),
            Ty::Path => "path".into(),
            Ty::Enum(vs) => format!(
                "enum({})",
                vs.iter().map(|s| format!("\"{}\"", s)).collect::<Vec<_>>().join("|")
            ),
            Ty::TaggedEnum { name: Some(n), .. } => Program::short_sym_name(n).to_string(),
            Ty::TaggedEnum { name: None, variants } => format!(
                "enum({})",
                variants
                    .iter()
                    .map(|(n, p)| match p {
                        Some(t) => format!("{}({})", n, t.display_compact()),
                        None => n.clone(),
                    })
                    .collect::<Vec<_>>()
                    .join("|")
            ),
            Ty::List(t) => format!("list<{}>", t.display_compact()),
            Ty::Map(k, v) => format!("map<{},{}>", k.display_compact(), v.display_compact()),
            Ty::Record(fs) => {
                let inner = fs
                    .iter()
                    .map(|(k, v)| format!("{}:{}", k, v.display_compact()))
                    .collect::<Vec<_>>()
                    .join(",");
                format!("{{{}}}", inner)
            }
            Ty::Named(n) => Program::short_sym_name(n).to_string(),
            Ty::Optional(t) => format!("{}?", t.display_compact()),
            Ty::Fallible(t) => format!("{}!", t.display_compact()),
            Ty::ErrObj => "err".into(),
        }
    }
}

#[derive(Debug, Clone)]
struct VarInfo {
    ty: Ty,
    mutable: bool,
}

#[derive(Debug, Clone)]
struct FnSig {
    params: Vec<(String, Ty)>,
    ret_ty: Option<Ty>,
}

#[derive(Debug, Clone)]
struct UnitSig {
    inputs: Vec<(String, Ty, bool)>, // (name, ty, has_default)
    outputs: Vec<(String, Ty)>,
}

/// Pure static checker parameterized ONLY by `&dyn CapabilityRegistry` (zero hardcoded packs!).
pub fn check_program(
    prog: &mut Program,
    registry: &dyn CapabilityRegistry,
    allow_auto_caps: bool,
) -> CheckReport {
    let mut diags = Vec::new();
    let mut repairs = Vec::new();
    let mut auto_added_caps: BTreeSet<String> = BTreeSet::new();
    let mut all_caps: BTreeSet<String> = BTreeSet::new();

    let empty_scope = ModuleScope::default();
    let scopes_snapshot: BTreeMap<std::path::PathBuf, ModuleScope> = prog.scopes.clone();

    // Build read-only canonical type & signature tables for module-scoped body checking.
    let types_snapshot: BTreeMap<String, TypeDecl> = prog.canon_types.clone();
    let fn_sigs: BTreeMap<String, FnSig> = prog
        .canon_fns
        .iter()
        .map(|(k, (path, f))| {
            let sc = scopes_snapshot.get(path).unwrap_or(&empty_scope);
            (
                k.clone(),
                FnSig {
                    params: f
                        .params
                        .iter()
                        .map(|(n, t)| (n.clone(), Ty::from_ast_in_scope(t, sc)))
                        .collect(),
                    ret_ty: f.ret_ty.as_ref().map(|t| Ty::from_ast_in_scope(t, sc)),
                },
            )
        })
        .collect();
    let cell_sigs: BTreeMap<String, UnitSig> = prog
        .canon_cells
        .iter()
        .map(|(k, (path, c))| {
            let sc = scopes_snapshot.get(path).unwrap_or(&empty_scope);
            (
                k.clone(),
                UnitSig {
                    inputs: c
                        .inputs
                        .iter()
                        .map(|f| {
                            (
                                f.name.clone(),
                                Ty::from_ast_in_scope(&f.ty, sc),
                                f.default.is_some(),
                            )
                        })
                        .collect(),
                    outputs: c
                        .outputs
                        .iter()
                        .map(|f| (f.name.clone(), Ty::from_ast_in_scope(&f.ty, sc)))
                        .collect(),
                },
            )
        })
        .collect();
    let wire_sigs: BTreeMap<String, UnitSig> = prog
        .canon_wires
        .iter()
        .map(|(k, (path, w))| {
            let sc = scopes_snapshot.get(path).unwrap_or(&empty_scope);
            (
                k.clone(),
                UnitSig {
                    inputs: w
                        .inputs
                        .iter()
                        .map(|f| {
                            (
                                f.name.clone(),
                                Ty::from_ast_in_scope(&f.ty, sc),
                                f.default.is_some(),
                            )
                        })
                        .collect(),
                    outputs: w
                        .outputs
                        .iter()
                        .map(|f| (f.name.clone(), Ty::from_ast_in_scope(&f.ty, sc)))
                        .collect(),
                },
            )
        })
        .collect();

    // 0. Reject cyclic type definitions (`TYP000`) and unknown named types (`TYP001`) per module scope.
    for (path, module) in &prog.modules {
        let tfile = path.display().to_string();
        let sc = scopes_snapshot.get(path).unwrap_or(&empty_scope);
        for tdecl in &module.types {
            let tkey = Program::canon_key(path, &tdecl.name);
            let mut visiting = BTreeSet::new();
            if has_type_cycle(&tkey, &types_snapshot, &mut visiting) {
                diags.push(Diagnostic::error(
                    "TYP000",
                    &tfile,
                    tdecl.span,
                    format!("cyclic type definition '{}'", tdecl.name),
                ));
            }
            check_type_expr_known(&tdecl.ty, sc, &tfile, tdecl.span, &mut diags);
        }
    }

    // 1. Validate pure functions: TYP001 on signature, NO caps, NO cell calls, body static checks.
    let fn_keys: Vec<String> = prog.canon_fns.keys().cloned().collect();
    for fk in fn_keys {
        if let Some((path, mut f)) = prog.canon_fns.remove(&fk) {
            let fn_file = path.display().to_string();
            let sc = scopes_snapshot.get(&path).unwrap_or(&empty_scope);
            for (_, pty) in &f.params {
                check_type_expr_known(pty, sc, &fn_file, f.span, &mut diags);
            }
            if let Some(rty) = &f.ret_ty {
                check_type_expr_known(rty, sc, &fn_file, f.span, &mut diags);
            }

            let expected_ret = f.ret_ty.as_ref().map(|t| Ty::from_ast_in_scope(t, sc));
            let mut init_scope = BTreeMap::new();
            for (pname, pty) in &f.params {
                init_scope.insert(
                    pname.clone(),
                    VarInfo {
                        ty: Ty::from_ast_in_scope(pty, sc),
                        mutable: false,
                    },
                );
            }

            let used_caps = {
                let mut ctx = WalkCtx {
                    file: fn_file.clone(),
                    scope: ScopeKind::PureFn,
                    mod_scope: sc,
                    registry,
                    types: &types_snapshot,
                    fn_sigs: &fn_sigs,
                    cell_sigs: &cell_sigs,
                    wire_sigs: &wire_sigs,
                    scopes: vec![init_scope],
                    lambda_scope_floor: 0,
                    lambda_ret_tys: None,
                    expected_ret: expected_ret.clone(),
                    used_caps: BTreeSet::new(),
                    called_wires: BTreeSet::new(),
                    loop_depth: 0,
                    repairs: &mut repairs,
                    diags: &mut diags,
                };
                let body_ty = ctx.walk_block(&mut f.body, None);
                if let Some(want_ret) = &expected_ret {
                    let span = f.body.tail.as_ref().map(|t| t.span).unwrap_or(f.span);
                    ctx.check_ret_compat(&body_ty, want_ret, span, &format!("fn '{}'", f.name));
                }
                ctx.used_caps
            };
            for c in &used_caps {
                diags.push(Diagnostic::error(
                    "ISO003",
                    &fn_file,
                    f.span,
                    format!("pure fn '{}' cannot use capability '{}'", f.name, c),
                ));
            }
            prog.canon_fns.insert(fk, (path, f));
        }
    }

    // 2. Validate cells: TYP001, reserved CLI fields, pure input defaults, hard isolation, cap & type checks.
    let cell_keys: Vec<String> = prog.canon_cells.keys().cloned().collect();
    for ck in cell_keys {
        if let Some((path, mut cell)) = prog.canon_cells.remove(&ck) {
            let file = path.display().to_string();
            let sc = scopes_snapshot.get(&path).unwrap_or(&empty_scope);
            for inp in &cell.inputs {
                check_type_expr_known(&inp.ty, sc, &file, inp.span, &mut diags);
            }
            for outp in &cell.outputs {
                check_type_expr_known(&outp.ty, sc, &file, outp.span, &mut diags);
            }
            check_reserved_fields(&cell.inputs, &file, &mut diags);
            check_default_exprs(
                &mut cell.inputs,
                &file,
                sc,
                registry,
                &types_snapshot,
                &fn_sigs,
                &cell_sigs,
                &wire_sigs,
                &mut repairs,
                &mut diags,
            );

            let declared_caps: Vec<String> = cell.caps.iter().map(|(c, _)| c.clone()).collect();
            for c in &declared_caps {
                all_caps.insert(c.clone());
            }

            let mut init_scope = BTreeMap::new();
            for inp in &cell.inputs {
                init_scope.insert(
                    inp.name.clone(),
                    VarInfo {
                        ty: Ty::from_ast_in_scope(&inp.ty, sc),
                        mutable: false,
                    },
                );
            }
            let expected_ret = if cell.outputs.is_empty() {
                None
            } else {
                Some(Ty::Fallible(Box::new(Ty::Record(
                    cell.outputs
                        .iter()
                        .map(|o| (o.name.clone(), Ty::from_ast_in_scope(&o.ty, sc)))
                        .collect(),
                ))))
            };

            let mut ctx = WalkCtx {
                file: file.clone(),
                scope: ScopeKind::Cell(cell.name.clone()),
                mod_scope: sc,
                registry,
                types: &types_snapshot,
                fn_sigs: &fn_sigs,
                cell_sigs: &cell_sigs,
                wire_sigs: &wire_sigs,
                scopes: vec![init_scope],
                lambda_scope_floor: 0,
                lambda_ret_tys: None,
                expected_ret: expected_ret.clone(),
                used_caps: BTreeSet::new(),
                called_wires: BTreeSet::new(),
                loop_depth: 0,
                repairs: &mut repairs,
                diags: &mut diags,
            };
            let body_ty = ctx.walk_block(&mut cell.run, None);
            if let Some(want_ret) = &expected_ret {
                let span = cell.run.tail.as_ref().map(|t| t.span).unwrap_or(cell.span);
                ctx.check_ret_compat(&body_ty, want_ret, span, &format!("cell '{}'", cell.name));
            }

            for req_cap in &ctx.used_caps {
                all_caps.insert(req_cap.clone());
                let satisfied = declared_caps
                    .iter()
                    .any(|d| registry.cap_satisfies(d, req_cap));
                if !satisfied {
                    if allow_auto_caps {
                        auto_added_caps.insert(req_cap.clone());
                        cell.caps.push((req_cap.clone(), cell.span));
                    } else {
                        diags.push(
                            Diagnostic::error(
                                "CAP001",
                                &file,
                                cell.span,
                                format!(
                                    "cell '{}' uses '{}' without declaring 'cap {}'",
                                    cell.name, req_cap, req_cap
                                ),
                            )
                            .with_patch(
                                cell.span,
                                format!("cap {}", req_cap),
                                format!("declare missing capability '{}'", req_cap),
                            ),
                        );
                    }
                }
            }

            prog.canon_cells.insert(ck, (path, cell));
        }
    }

    // 3. Validate wires: TYP001, reserved CLI fields, pure defaults, NO direct caps, NO wire cycles, type checks.
    let mut wire_graph: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let wire_keys: Vec<String> = prog.canon_wires.keys().cloned().collect();
    for wk in wire_keys {
        if let Some((path, mut wire)) = prog.canon_wires.remove(&wk) {
            let file = path.display().to_string();
            let sc = scopes_snapshot.get(&path).unwrap_or(&empty_scope);
            for inp in &wire.inputs {
                check_type_expr_known(&inp.ty, sc, &file, inp.span, &mut diags);
            }
            for outp in &wire.outputs {
                check_type_expr_known(&outp.ty, sc, &file, outp.span, &mut diags);
            }
            check_reserved_fields(&wire.inputs, &file, &mut diags);
            check_default_exprs(
                &mut wire.inputs,
                &file,
                sc,
                registry,
                &types_snapshot,
                &fn_sigs,
                &cell_sigs,
                &wire_sigs,
                &mut repairs,
                &mut diags,
            );

            let mut init_scope = BTreeMap::new();
            for inp in &wire.inputs {
                init_scope.insert(
                    inp.name.clone(),
                    VarInfo {
                        ty: Ty::from_ast_in_scope(&inp.ty, sc),
                        mutable: false,
                    },
                );
            }
            let expected_ret = if wire.outputs.is_empty() {
                None
            } else {
                Some(Ty::Fallible(Box::new(Ty::Record(
                    wire.outputs
                        .iter()
                        .map(|o| (o.name.clone(), Ty::from_ast_in_scope(&o.ty, sc)))
                        .collect(),
                ))))
            };

            let mut ctx = WalkCtx {
                file: file.clone(),
                scope: ScopeKind::Wire,
                mod_scope: sc,
                registry,
                types: &types_snapshot,
                fn_sigs: &fn_sigs,
                cell_sigs: &cell_sigs,
                wire_sigs: &wire_sigs,
                scopes: vec![init_scope],
                lambda_scope_floor: 0,
                lambda_ret_tys: None,
                expected_ret: expected_ret.clone(),
                used_caps: BTreeSet::new(),
                called_wires: BTreeSet::new(),
                loop_depth: 0,
                repairs: &mut repairs,
                diags: &mut diags,
            };
            let body_ty = ctx.walk_block(&mut wire.body, None);
            if let Some(want_ret) = &expected_ret {
                let span = wire.body.tail.as_ref().map(|t| t.span).unwrap_or(wire.span);
                ctx.check_ret_compat(&body_ty, want_ret, span, &format!("wire '{}'", wire.name));
            }
            wire_graph.insert(wk.clone(), ctx.called_wires);

            for req_cap in &ctx.used_caps {
                diags.push(Diagnostic::error(
                    "ISO002",
                    &file,
                    wire.span,
                    format!(
                        "wire '{}' cannot call capability '{}' directly; move side effects into a cell",
                        wire.name, req_cap
                    ),
                ));
            }
            prog.canon_wires.insert(wk, (path, wire));
        }
    }

    for (wkey, (wpath, wdecl)) in &prog.canon_wires {
        let mut visiting = BTreeSet::new();
        if has_wire_cycle(wkey, &wire_graph, &mut visiting) {
            diags.push(Diagnostic::error(
                "WIR001",
                wpath.display().to_string(),
                wdecl.span,
                format!("cyclic wire composition detected involving '{}'", wdecl.name),
            ));
        }
    }

    // Sync repaired AST back into loaded modules for `dado fix`
    for (path, module) in prog.modules.iter_mut() {
        for c in module.cells.iter_mut() {
            let ck = Program::canon_key(path, &c.name);
            if let Some((_, updated)) = prog.canon_cells.get(&ck) {
                *c = updated.clone();
            }
        }
        for w in module.wires.iter_mut() {
            let wk = Program::canon_key(path, &w.name);
            if let Some((_, updated)) = prog.canon_wires.get(&wk) {
                *w = updated.clone();
            }
        }
        for f in module.fns.iter_mut() {
            let fk = Program::canon_key(path, &f.name);
            if let Some((_, updated)) = prog.canon_fns.get(&fk) {
                *f = updated.clone();
            }
        }
    }
    prog.rebuild_flat_compat();

    CheckReport {
        diags,
        repairs,
        auto_added_caps: auto_added_caps.into_iter().collect(),
        effective_caps: all_caps.into_iter().collect(),
    }
}

fn best_suggestion<'a>(
    needle: &str,
    candidates: impl IntoIterator<Item = &'a str>,
) -> Option<String> {
    let max_dist = if needle.len() <= 2 { 1 } else { 2 };
    let mut best: Option<(usize, &str)> = None;
    for cand in candidates {
        if cand == needle {
            continue;
        }
        let d = edit_distance(needle, cand);
        if d <= max_dist {
            match best {
                None => best = Some((d, cand)),
                Some((bd, bc)) if d < bd || (d == bd && cand < bc) => best = Some((d, cand)),
                _ => {}
            }
        }
    }
    best.map(|(_, s)| s.to_string())
}

fn check_type_expr_known(
    ty: &TypeExpr,
    mod_scope: &ModuleScope,
    file: &str,
    span: Span,
    diags: &mut Vec<Diagnostic>,
) {
    match ty {
        TypeExpr::Named(n) => {
            if !mod_scope.types.contains_key(n) {
                let sug = best_suggestion(n, mod_scope.types.keys().map(|k| k.as_str()));
                let msg = match sug {
                    Some(s) => format!("unknown type '{}'; did you mean '{}'?", n, s),
                    None => format!("unknown type '{}'", n),
                };
                diags.push(Diagnostic::error("TYP001", file, span, msg));
            }
        }
        TypeExpr::List(t) | TypeExpr::Optional(t) | TypeExpr::Fallible(t) => {
            check_type_expr_known(t, mod_scope, file, span, diags);
        }
        TypeExpr::Map(k, v) => {
            check_type_expr_known(k, mod_scope, file, span, diags);
            check_type_expr_known(v, mod_scope, file, span, diags);
        }
        TypeExpr::Record(fs) => {
            for (_, t) in fs {
                check_type_expr_known(t, mod_scope, file, span, diags);
            }
        }
        TypeExpr::TaggedEnum(vs) => {
            for v in vs {
                if let Some(p) = &v.payload {
                    check_type_expr_known(p, mod_scope, file, span, diags);
                }
            }
        }
        _ => {}
    }
}

fn resolve_ty(ty: &Ty, types: &BTreeMap<String, TypeDecl>) -> Ty {
    let mut cur = ty.clone();
    let mut visiting = BTreeSet::new();
    while let Ty::Named(n) = &cur {
        if !visiting.insert(n.clone()) {
            return Ty::Any;
        }
        if let Some(decl) = types.get(n) {
            if let TypeExpr::TaggedEnum(vs) = &decl.ty {
                return Ty::TaggedEnum {
                    name: Some(n.clone()),
                    variants: vs
                        .iter()
                        .map(|v| (v.name.clone(), v.payload.as_ref().map(Ty::from_ast)))
                        .collect(),
                };
            }
            cur = Ty::from_ast(&decl.ty);
        } else {
            return Ty::Any;
        }
    }
    cur
}

fn is_optional_ty(ty: &Ty, types: &BTreeMap<String, TypeDecl>) -> bool {
    matches!(resolve_ty(ty, types), Ty::Optional(_))
}

fn check_assignable(
    got: &Ty,
    want: &Ty,
    types: &BTreeMap<String, TypeDecl>,
    depth: usize,
) -> Result<(), String> {
    if depth > 24 {
        return Ok(());
    }
    let g = resolve_ty(got, types);
    let w = resolve_ty(want, types);
    if matches!(g, Ty::Never | Ty::Any) || matches!(w, Ty::Any) {
        return Ok(());
    }
    if matches!(g, Ty::NoneLit) {
        return match w {
            Ty::Optional(_) => Ok(()),
            Ty::Fallible(inner) => check_assignable(&Ty::NoneLit, &inner, types, depth + 1),
            _ => Err(format!("expected {}, got none", want.display_compact())),
        };
    }
    if let Ty::Optional(wi) = &w {
        return match &g {
            Ty::Optional(gi) => check_assignable(gi, wi, types, depth + 1),
            _ => check_assignable(&g, wi, types, depth + 1),
        };
    }
    if let Ty::Fallible(wi) = &w {
        return match &g {
            Ty::ErrObj => Ok(()),
            Ty::Fallible(gi) => check_assignable(gi, wi, types, depth + 1),
            _ => check_assignable(&g, wi, types, depth + 1),
        };
    }
    match (&g, &w) {
        (Ty::ErrObj, Ty::ErrObj) => Ok(()),
        (Ty::Int, Ty::Int | Ty::Float) => Ok(()),
        (Ty::Float, Ty::Float) => Ok(()),
        (Ty::Bool, Ty::Bool) => Ok(()),
        (Ty::Str | Ty::Path | Ty::Enum(_), Ty::Str | Ty::Path | Ty::Enum(_)) => Ok(()),
        (
            Ty::TaggedEnum { name: gn, variants: gvs },
            Ty::TaggedEnum { name: wn, variants: wvs },
        ) => {
            if let (Some(g_name), Some(w_name)) = (gn, wn) {
                if g_name == w_name {
                    Ok(())
                } else {
                    Err(format!(
                        "expected {}, got {}",
                        want.display_compact(),
                        got.display_compact()
                    ))
                }
            } else if gvs.len() == wvs.len()
                && gvs.iter().all(|(gvn, gvp)| {
                    wvs.iter().any(|(wvn, wvp)| {
                        gvn == wvn
                            && match (gvp, wvp) {
                                (None, None) => true,
                                (Some(gp), Some(wp)) => {
                                    check_assignable(gp, wp, types, depth + 1).is_ok()
                                }
                                _ => false,
                            }
                    })
                })
            {
                Ok(())
            } else {
                Err(format!(
                    "expected {}, got {}",
                    want.display_compact(),
                    got.display_compact()
                ))
            }
        }
        (Ty::List(ge), Ty::List(we)) => check_assignable(ge, we, types, depth + 1),
        (Ty::Map(gk, gv), Ty::Map(wk, wv)) => {
            check_assignable(gk, wk, types, depth + 1)?;
            check_assignable(gv, wv, types, depth + 1)
        }
        (Ty::Record(gfs), Ty::Map(wk, wv)) => {
            check_assignable(&Ty::Str, wk, types, depth + 1)?;
            for (fname, fty) in gfs {
                check_assignable(fty, wv, types, depth + 1)
                    .map_err(|e| format!("field '{}': {}", fname, e))?;
            }
            Ok(())
        }
        (Ty::Map(_, gv), Ty::Record(wfs)) => {
            for (wname, wty) in wfs {
                if !is_optional_ty(wty, types) {
                    return Err(format!("missing required field '{}'", wname));
                }
                check_assignable(gv, wty, types, depth + 1)
                    .map_err(|e| format!("field '{}': {}", wname, e))?;
            }
            Ok(())
        }
        (Ty::Record(gfs), Ty::Record(wfs)) => {
            for (wname, wty) in wfs {
                if let Some((_, gty)) = gfs.iter().find(|(k, _)| k == wname) {
                    check_assignable(gty, wty, types, depth + 1)
                        .map_err(|e| format!("field '{}': {}", wname, e))?;
                } else if !is_optional_ty(wty, types) {
                    return Err(format!("missing required field '{}'", wname));
                }
            }
            Ok(())
        }
        _ => Err(format!(
            "expected {}, got {}",
            want.display_compact(),
            got.display_compact()
        )),
    }
}

fn unify_ty(a: &Ty, b: &Ty, types: &BTreeMap<String, TypeDecl>, depth: usize) -> Ty {
    if depth > 16 {
        return Ty::Any;
    }
    if matches!(a, Ty::Never) {
        return b.clone();
    }
    if matches!(b, Ty::Never) {
        return a.clone();
    }
    if matches!(a, Ty::Any) || matches!(b, Ty::Any) {
        return Ty::Any;
    }
    if a == b {
        return a.clone();
    }
    let ra = resolve_ty(a, types);
    let rb = resolve_ty(b, types);
    if matches!(ra, Ty::Any) || matches!(rb, Ty::Any) {
        return Ty::Any;
    }
    match (&ra, &rb) {
        (Ty::ErrObj, Ty::ErrObj) => Ty::ErrObj,
        (Ty::ErrObj, Ty::Fallible(_)) => rb,
        (Ty::Fallible(_), Ty::ErrObj) => ra,
        (Ty::ErrObj, _) => Ty::Fallible(Box::new(rb)),
        (_, Ty::ErrObj) => Ty::Fallible(Box::new(ra)),
        (Ty::NoneLit, Ty::NoneLit) => Ty::NoneLit,
        (Ty::NoneLit, Ty::Optional(_)) => rb,
        (Ty::Optional(_), Ty::NoneLit) => ra,
        (Ty::NoneLit, _) => Ty::Optional(Box::new(rb)),
        (_, Ty::NoneLit) => Ty::Optional(Box::new(ra)),
        (Ty::Optional(ai), Ty::Optional(bi)) => {
            Ty::Optional(Box::new(unify_ty(ai, bi, types, depth + 1)))
        }
        (Ty::Optional(ai), _) => Ty::Optional(Box::new(unify_ty(ai, &rb, types, depth + 1))),
        (_, Ty::Optional(bi)) => Ty::Optional(Box::new(unify_ty(&ra, bi, types, depth + 1))),
        (Ty::Fallible(ai), Ty::Fallible(bi)) => {
            Ty::Fallible(Box::new(unify_ty(ai, bi, types, depth + 1)))
        }
        (Ty::Fallible(ai), _) => Ty::Fallible(Box::new(unify_ty(ai, &rb, types, depth + 1))),
        (_, Ty::Fallible(bi)) => Ty::Fallible(Box::new(unify_ty(&ra, bi, types, depth + 1))),
        (Ty::Int, Ty::Int) => Ty::Int,
        (Ty::Int, Ty::Float) | (Ty::Float, Ty::Int) | (Ty::Float, Ty::Float) => Ty::Float,
        (Ty::Bool, Ty::Bool) => Ty::Bool,
        (Ty::Str, Ty::Str) => Ty::Str,
        (Ty::Path, Ty::Path) => Ty::Path,
        (Ty::Str | Ty::Path | Ty::Enum(_), Ty::Str | Ty::Path | Ty::Enum(_)) => Ty::Str,
        (
            Ty::TaggedEnum { name: Some(an), .. },
            Ty::TaggedEnum { name: Some(bn), .. },
        ) if an == bn => Ty::Named(an.clone()),
        (Ty::List(ae), Ty::List(be)) => Ty::List(Box::new(unify_ty(ae, be, types, depth + 1))),
        (Ty::Map(ak, av), Ty::Map(bk, bv)) => Ty::Map(
            Box::new(unify_ty(ak, bk, types, depth + 1)),
            Box::new(unify_ty(av, bv, types, depth + 1)),
        ),
        (Ty::Record(af), Ty::Record(bf)) => {
            if af.len() == bf.len() {
                let mut merged = Vec::with_capacity(af.len());
                let mut all_match = true;
                for (k, at) in af {
                    if let Some((_, bt)) = bf.iter().find(|(bk, _)| bk == k) {
                        merged.push((k.clone(), unify_ty(at, bt, types, depth + 1)));
                    } else {
                        all_match = false;
                        break;
                    }
                }
                if all_match {
                    return Ty::Record(merged);
                }
            }
            Ty::Any
        }
        _ => Ty::Any,
    }
}

fn is_numeric_or_any(ty: &Ty) -> bool {
    matches!(ty, Ty::Int | Ty::Float | Ty::Any | Ty::Never)
}

fn is_str_like_or_any(ty: &Ty) -> bool {
    matches!(ty, Ty::Str | Ty::Path | Ty::Enum(_) | Ty::Any | Ty::Never)
}

fn is_bool_or_any(ty: &Ty) -> bool {
    matches!(ty, Ty::Bool | Ty::Any | Ty::Never)
}

fn is_int_or_any(ty: &Ty) -> bool {
    matches!(ty, Ty::Int | Ty::Any | Ty::Never)
}

fn path_contains_try(path: &[PathSeg]) -> bool {
    path.iter().any(|seg| match seg {
        PathSeg::Field(_) => false,
        PathSeg::Index(e) => expr_contains_try(e),
    })
}

fn expr_contains_try(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Try(_) => true,
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Bool(_)
        | ExprKind::Str(_)
        | ExprKind::None
        | ExprKind::Ident(_)
        | ExprKind::Lambda { .. } => false,
        ExprKind::Pop { path, .. } => path_contains_try(path),
        ExprKind::FStr(parts) => parts.iter().any(|p| match p {
            FStrPart::Expr(sub) => expr_contains_try(sub),
            FStrPart::Lit(_) => false,
        }),
        ExprKind::List(xs) => xs.iter().any(expr_contains_try),
        ExprKind::Record(fs) => fs.iter().any(|ent| match ent {
            RecordEntry::Field(_, v) | RecordEntry::Spread(v) => expr_contains_try(v),
        }),
        ExprKind::Unary { expr, .. } | ExprKind::Field { target: expr, .. } => {
            expr_contains_try(expr)
        }
        ExprKind::Binary { op, left, right } => {
            if *op == BinOp::ErrFallback {
                expr_contains_try(right)
            } else {
                expr_contains_try(left) || expr_contains_try(right)
            }
        }
        ExprKind::Index { target, index } => expr_contains_try(target) || expr_contains_try(index),
        ExprKind::Slice { target, start, end } => {
            expr_contains_try(target)
                || start.as_ref().is_some_and(|s| expr_contains_try(s))
                || end.as_ref().is_some_and(|en| expr_contains_try(en))
        }
        ExprKind::Remove { path, key, .. } => path_contains_try(path) || expr_contains_try(key),
        ExprKind::Call { callee, args, .. } => {
            expr_contains_try(callee) || args.iter().any(|a| expr_contains_try(&a.value))
        }
        ExprKind::ErrVal { code, detail } => {
            expr_contains_try(code) || detail.as_ref().is_some_and(|d| expr_contains_try(d))
        }
        ExprKind::If { cond, then_block, else_block } => {
            expr_contains_try(cond)
                || block_contains_try(then_block)
                || else_block.as_ref().is_some_and(block_contains_try)
        }
        ExprKind::Match { subject, arms } => {
            expr_contains_try(subject) || arms.iter().any(|a| expr_contains_try(&a.body))
        }
        ExprKind::Block(b) => block_contains_try(b),
    }
}

fn block_contains_try(b: &Block) -> bool {
    for s in &b.stmts {
        let hit = match s {
            Stmt::Let { value, .. } | Stmt::Ret { value, .. } => expr_contains_try(value),
            Stmt::Assign { path, value, .. } | Stmt::Push { path, value, .. } => {
                path_contains_try(path) || expr_contains_try(value)
            }
            Stmt::IndexAssign { index, value, .. } => {
                expr_contains_try(index) || expr_contains_try(value)
            }
            Stmt::For { iter, body, .. } => expr_contains_try(iter) || block_contains_try(body),
            Stmt::While { cond, body, .. } => expr_contains_try(cond) || block_contains_try(body),
            Stmt::Break { .. } | Stmt::Continue { .. } => false,
            Stmt::Expr(e) => expr_contains_try(e),
        };
        if hit {
            return true;
        }
    }
    b.tail.as_ref().is_some_and(|t| expr_contains_try(t))
}

/// Parse an `OpSpec::sig_doc` string (e.g. `"fs.find(dir: path, glob: str) -> list<path>!"`)
/// into `(param_types, return_type)`, substituting generic `T` with `type_arg`.
fn parse_op_sig(sig_doc: &str, type_arg: Option<&Ty>) -> Option<(BTreeMap<String, Ty>, Ty)> {
    let s = sig_doc.trim();
    if s.is_empty() {
        return None;
    }
    let open = s.find('(')?;
    let mut depth = 0usize;
    let mut close = None;
    for (idx, ch) in s[open..].char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    close = Some(open + idx);
                    break;
                }
            }
            _ => {}
        }
    }
    let close = close?;
    let params_str = &s[open + 1..close];
    let mut param_tys = BTreeMap::new();
    for part in split_top_level(params_str, ',') {
        let p = part.trim();
        if p.is_empty() {
            continue;
        }
        if let Some(colon) = p.find(':') {
            let raw_name = p[..colon].trim();
            let is_opt = raw_name.ends_with('?');
            let pname = raw_name.trim_end_matches('?').trim();
            let pty_raw = parse_sig_ty(p[colon + 1..].trim(), type_arg);
            let pty = if is_opt && !matches!(pty_raw, Ty::Optional(_)) {
                Ty::Optional(Box::new(pty_raw))
            } else {
                pty_raw
            };
            param_tys.insert(pname.to_string(), pty);
        }
    }

    let rest = s[close + 1..].trim();
    let ret_ty = if let Some(arrow) = rest.find("->") {
        parse_sig_ty(rest[arrow + 2..].trim(), type_arg)
    } else {
        Ty::Any
    };
    Some((param_tys, ret_ty))
}

fn split_top_level(s: &str, sep: char) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (i, ch) in s.char_indices() {
        match ch {
            '<' | '{' | '(' | '[' => depth += 1,
            '>' | '}' | ')' | ']' => depth = depth.saturating_sub(1),
            c if c == sep && depth == 0 => {
                out.push(&s[start..i]);
                start = i + ch.len_utf8();
            }
            _ => {}
        }
    }
    out.push(&s[start..]);
    out
}

fn parse_sig_ty(raw: &str, type_arg: Option<&Ty>) -> Ty {
    let s = raw.trim();
    if let Some(inner) = s.strip_suffix('!') {
        return Ty::Fallible(Box::new(parse_sig_ty(inner, type_arg)));
    }
    if let Some(inner) = s.strip_suffix('?') {
        return Ty::Optional(Box::new(parse_sig_ty(inner, type_arg)));
    }
    if s == "T" {
        return type_arg.cloned().unwrap_or(Ty::Any);
    }
    match s {
        "int" => return Ty::Int,
        "float" => return Ty::Float,
        "bool" => return Ty::Bool,
        "str" => return Ty::Str,
        "path" => return Ty::Path,
        "any" => return Ty::Any,
        "record" => return Ty::Map(Box::new(Ty::Str), Box::new(Ty::Any)),
        _ => {}
    }
    if let Some(rest) = s.strip_prefix("list<").and_then(|x| x.strip_suffix('>')) {
        return Ty::List(Box::new(parse_sig_ty(rest, type_arg)));
    }
    if let Some(rest) = s.strip_prefix("map<").and_then(|x| x.strip_suffix('>')) {
        let parts = split_top_level(rest, ',');
        if parts.len() == 2 {
            return Ty::Map(
                Box::new(parse_sig_ty(parts[0], type_arg)),
                Box::new(parse_sig_ty(parts[1], type_arg)),
            );
        }
    }
    if let Some(rest) = s.strip_prefix('{').and_then(|x| x.strip_suffix('}')) {
        let mut fields = Vec::new();
        for part in split_top_level(rest, ',') {
            let p = part.trim();
            if p.is_empty() {
                continue;
            }
            if let Some(colon) = p.find(':') {
                let k = p[..colon].trim();
                let v = parse_sig_ty(p[colon + 1..].trim(), type_arg);
                fields.push((k.to_string(), v));
            } else {
                fields.push((p.to_string(), Ty::Any));
            }
        }
        return Ty::Record(fields);
    }
    Ty::Any
}

fn has_wire_cycle(
    name: &str,
    graph: &BTreeMap<String, BTreeSet<String>>,
    visiting: &mut BTreeSet<String>,
) -> bool {
    if !visiting.insert(name.to_string()) {
        return true;
    }
    let cyclic = graph
        .get(name)
        .map(|targets| targets.iter().any(|t| has_wire_cycle(t, graph, visiting)))
        .unwrap_or(false);
    visiting.remove(name);
    cyclic
}

fn has_type_cycle(
    name: &str,
    types: &BTreeMap<String, TypeDecl>,
    visiting: &mut BTreeSet<String>,
) -> bool {
    if !visiting.insert(name.to_string()) {
        return true;
    }
    let cyclic = types
        .get(name)
        .map(|d| type_expr_has_cycle(&d.ty, types, visiting))
        .unwrap_or(false);
    visiting.remove(name);
    cyclic
}

fn type_expr_has_cycle(
    ty: &TypeExpr,
    types: &BTreeMap<String, TypeDecl>,
    visiting: &mut BTreeSet<String>,
) -> bool {
    match ty {
        TypeExpr::Named(n) => has_type_cycle(n, types, visiting),
        TypeExpr::Optional(t) | TypeExpr::Fallible(t) => {
            type_expr_has_cycle(t, types, visiting)
        }
        // Guarded recursion through TaggedEnum payloads, List, Map, and Record fields is valid.
        _ => false,
    }
}

#[allow(clippy::too_many_arguments)]
fn check_default_exprs(
    fields: &mut [FieldSpec],
    file: &str,
    mod_scope: &ModuleScope,
    registry: &dyn CapabilityRegistry,
    types: &BTreeMap<String, TypeDecl>,
    fn_sigs: &BTreeMap<String, FnSig>,
    cell_sigs: &BTreeMap<String, UnitSig>,
    wire_sigs: &BTreeMap<String, UnitSig>,
    repairs: &mut Vec<RepairReceipt>,
    diags: &mut Vec<Diagnostic>,
) {
    let mut seen_inputs: BTreeMap<String, VarInfo> = BTreeMap::new();
    for f in fields {
        let f_ty = Ty::from_ast_in_scope(&f.ty, mod_scope);
        if let Some(def) = &mut f.default {
            let used_caps = {
                let mut ctx = WalkCtx {
                    file: file.to_string(),
                    scope: ScopeKind::PureFn,
                    mod_scope,
                    registry,
                    types,
                    fn_sigs,
                    cell_sigs,
                    wire_sigs,
                    scopes: vec![seen_inputs.clone()],
                    lambda_scope_floor: 0,
                    lambda_ret_tys: None,
                    expected_ret: None,
                    used_caps: BTreeSet::new(),
                    called_wires: BTreeSet::new(),
                    loop_depth: 0,
                    repairs,
                    diags,
                };
                let def_ty = ctx.walk_expr(def, None);
                if let Err(reason) = check_assignable(&def_ty, &f_ty, types, 0) {
                    ctx.diags.push(
                        Diagnostic::error(
                            "TYP002",
                            file,
                            def.span,
                            format!("input default '{}': {}", f.name, reason),
                        )
                        .with_types(def_ty.display_compact(), f_ty.display_compact()),
                    );
                }
                ctx.used_caps
            };
            for c in used_caps {
                diags.push(Diagnostic::error(
                    "ISO003",
                    file,
                    f.span,
                    format!("input default '{}' cannot use capability '{}'", f.name, c),
                ));
            }
        }
        seen_inputs.insert(f.name.clone(), VarInfo { ty: f_ty, mutable: false });
    }
}

fn check_reserved_fields(fields: &[FieldSpec], file: &str, diags: &mut Vec<Diagnostic>) {
    for f in fields {
        if RESERVED_CLI_FIELDS.contains(&f.name.as_str()) {
            diags.push(Diagnostic::error(
                "CLI001",
                file,
                f.span,
                format!("input field '{}' collides with reserved CLI flag", f.name),
            ));
        }
    }
}

enum ScopeKind {
    PureFn,
    Cell(String),
    Wire,
}

struct WalkCtx<'a> {
    file: String,
    scope: ScopeKind,
    mod_scope: &'a ModuleScope,
    registry: &'a dyn CapabilityRegistry,
    types: &'a BTreeMap<String, TypeDecl>,
    fn_sigs: &'a BTreeMap<String, FnSig>,
    cell_sigs: &'a BTreeMap<String, UnitSig>,
    wire_sigs: &'a BTreeMap<String, UnitSig>,
    scopes: Vec<BTreeMap<String, VarInfo>>,
    lambda_scope_floor: usize,
    lambda_ret_tys: Option<Vec<Ty>>,
    expected_ret: Option<Ty>,
    used_caps: BTreeSet<String>,
    called_wires: BTreeSet<String>,
    loop_depth: usize,
    repairs: &'a mut Vec<RepairReceipt>,
    diags: &'a mut Vec<Diagnostic>,
}

impl<'a> WalkCtx<'a> {
    fn lookup_var(&self, name: &str) -> Option<&VarInfo> {
        for frame in self.scopes.iter().rev() {
            if let Some(info) = frame.get(name) {
                return Some(info);
            }
        }
        None
    }

    fn lookup_var_with_depth(&self, name: &str) -> Option<(usize, &VarInfo)> {
        for (idx, frame) in self.scopes.iter().enumerate().rev() {
            if let Some(info) = frame.get(name) {
                return Some((idx, info));
            }
        }
        None
    }

    fn declare_var(&mut self, name: String, ty: Ty, mutable: bool) {
        if let Some(top) = self.scopes.last_mut() {
            top.insert(name, VarInfo { ty, mutable });
        }
    }

    fn is_known_ident(&self, name: &str) -> bool {
        self.lookup_var(name).is_some()
            || self.mod_scope.fns.contains_key(name)
            || self.mod_scope.cells.contains_key(name)
            || self.mod_scope.wires.contains_key(name)
            || BuiltinId::from_name(name).is_some()
            || self.registry.packs().iter().any(|p| p == name)
    }

    fn suggest_ident(&self, needle: &str, include_packs: bool) -> Option<String> {
        let mut cands: Vec<&str> = Vec::new();
        for frame in &self.scopes {
            for k in frame.keys() {
                cands.push(k.as_str());
            }
        }
        for k in self.mod_scope.fns.keys() {
            cands.push(k.as_str());
        }
        for k in self.mod_scope.cells.keys() {
            cands.push(k.as_str());
        }
        for k in self.mod_scope.wires.keys() {
            cands.push(k.as_str());
        }
        for &b in PURE_BUILTINS {
            cands.push(b);
        }
        if include_packs {
            for p in self.registry.packs() {
                cands.push(p.as_str());
            }
        }
        best_suggestion(needle, cands)
    }

    fn suggest_local_var(&self, needle: &str) -> Option<String> {
        let mut cands: Vec<&str> = Vec::new();
        for frame in &self.scopes {
            for k in frame.keys() {
                cands.push(k.as_str());
            }
        }
        best_suggestion(needle, cands)
    }

    fn emit_nam001(&mut self, name: &str, span: Span, locals_only: bool) {
        let sug = if locals_only {
            self.suggest_local_var(name)
        } else {
            self.suggest_ident(name, true)
        };
        let msg = match sug {
            Some(s) => format!("undefined identifier '{}'; did you mean '{}'?", name, s),
            None => format!("undefined identifier '{}'", name),
        };
        self.diags.push(Diagnostic::error("NAM001", &self.file, span, msg));
    }

    fn emit_mut001(&mut self, name: &str, span: Span, action: &str) {
        self.diags.push(Diagnostic::error(
            "MUT001",
            &self.file,
            span,
            format!(
                "cannot {} immutable variable '{}'; declare with 'let mut {} = ...'",
                action, name, name
            ),
        ));
    }

    fn emit_typ002(&mut self, span: Span, msg: String, got: Option<&Ty>, want: Option<&Ty>) {
        let mut d = Diagnostic::error("TYP002", &self.file, span, msg);
        if let (Some(g), Some(w)) = (got, want) {
            d = d.with_types(g.display_compact(), w.display_compact());
        }
        self.diags.push(d);
    }

    fn check_ret_compat(&mut self, got: &Ty, want: &Ty, span: Span, ctx_label: &str) {
        if let Err(reason) = check_assignable(got, want, self.types, 0) {
            self.emit_typ002(
                span,
                format!("return type mismatch in {}: {}", ctx_label, reason),
                Some(got),
                Some(want),
            );
        }
    }

    fn walk_path_indices(&mut self, path: &mut [PathSeg]) -> Vec<Option<(Ty, Span)>> {
        let mut out = Vec::with_capacity(path.len());
        for seg in path {
            match seg {
                PathSeg::Field(_) => out.push(None),
                PathSeg::Index(idx_expr) => {
                    let ty = self.walk_expr(idx_expr, None);
                    out.push(Some((ty, idx_expr.span)));
                }
            }
        }
        out
    }

    fn resolve_mut_path_ty(
        &mut self,
        root_ty: &Ty,
        path: &[PathSeg],
        idx_tys: &[Option<(Ty, Span)>],
        span: Span,
    ) -> Ty {
        let mut cur = root_ty.clone();
        for (seg, idx_info) in path.iter().zip(idx_tys.iter()) {
            let rt = resolve_ty(&cur, self.types);
            match seg {
                PathSeg::Field(fname) => {
                    cur = match rt {
                        Ty::Any | Ty::Never => Ty::Any,
                        Ty::Map(_, v) => *v,
                        Ty::Record(fields) => {
                            if let Some((_, fty)) = fields.iter().find(|(k, _)| k == fname) {
                                fty.clone()
                            } else {
                                let sug =
                                    best_suggestion(fname, fields.iter().map(|(k, _)| k.as_str()));
                                let msg = match sug {
                                    Some(s) => format!(
                                        "record has no field '{}'; did you mean '{}'?",
                                        fname, s
                                    ),
                                    None => format!(
                                        "record has no field '{}' (available: {})",
                                        fname,
                                        fields
                                            .iter()
                                            .map(|(k, _)| k.as_str())
                                            .collect::<Vec<_>>()
                                            .join(", ")
                                    ),
                                };
                                self.diags.push(Diagnostic::error("FLD002", &self.file, span, msg));
                                Ty::Any
                            }
                        }
                        Ty::Fallible(_) => {
                            self.diags.push(Diagnostic::error(
                                "FLD002",
                                &self.file,
                                span,
                                format!(
                                    "cannot access '.{}' on fallible type '{}' (unwrap with '?' or '!?')",
                                    fname,
                                    cur.display_compact()
                                ),
                            ));
                            Ty::Any
                        }
                        Ty::Optional(_) => {
                            self.diags.push(Diagnostic::error(
                                "FLD002",
                                &self.file,
                                span,
                                format!(
                                    "cannot access '.{}' on optional type '{}' (unwrap with '??')",
                                    fname,
                                    cur.display_compact()
                                ),
                            ));
                            Ty::Any
                        }
                        _ => {
                            self.diags.push(Diagnostic::error(
                                "FLD002",
                                &self.file,
                                span,
                                format!(
                                    "type '{}' has no field '{}'",
                                    cur.display_compact(),
                                    fname
                                ),
                            ));
                            Ty::Any
                        }
                    };
                }
                PathSeg::Index(idx_expr) => {
                    let (idx_ty, idx_span) = idx_info.as_ref().expect("index type walked");
                    let ri = resolve_ty(idx_ty, self.types);
                    cur = match rt {
                        Ty::Any | Ty::Never => Ty::Any,
                        Ty::List(elem) => {
                            if !is_int_or_any(&ri) {
                                self.emit_typ002(
                                    *idx_span,
                                    format!(
                                        "list index must be int, got {}",
                                        idx_ty.display_compact()
                                    ),
                                    Some(idx_ty),
                                    Some(&Ty::Int),
                                );
                            }
                            *elem
                        }
                        Ty::Map(kty, vty) => {
                            let rk = resolve_ty(&kty, self.types);
                            if !is_str_like_or_any(&ri)
                                && check_assignable(&ri, &rk, self.types, 0).is_err()
                            {
                                self.emit_typ002(
                                    *idx_span,
                                    format!(
                                        "map key must be str, got {}",
                                        idx_ty.display_compact()
                                    ),
                                    Some(idx_ty),
                                    Some(&Ty::Str),
                                );
                            }
                            *vty
                        }
                        Ty::Record(fields) => {
                            if !is_str_like_or_any(&ri) {
                                self.emit_typ002(
                                    *idx_span,
                                    format!(
                                        "record key must be str, got {}",
                                        idx_ty.display_compact()
                                    ),
                                    Some(idx_ty),
                                    Some(&Ty::Str),
                                );
                                Ty::Any
                            } else if let ExprKind::Str(lit) = &idx_expr.kind {
                                fields
                                    .iter()
                                    .find(|(k, _)| k == lit)
                                    .map(|(_, ft)| ft.clone())
                                    .unwrap_or(Ty::Any)
                            } else {
                                Ty::Any
                            }
                        }
                        other => {
                            self.emit_typ002(
                                *idx_span,
                                format!(
                                    "cannot index-assign into type {}",
                                    other.display_compact()
                                ),
                                Some(&other),
                                None,
                            );
                            Ty::Any
                        }
                    };
                }
            }
        }
        cur
    }

    fn walk_block(&mut self, b: &mut Block, piped_ty: Option<&Ty>) -> Ty {
        self.scopes.push(BTreeMap::new());
        let mut diverged = false;
        let mut last_stmt_ty = Ty::NoneLit;

        for s in &mut b.stmts {
            match s {
                Stmt::Let { name, mutable, ty, value, span } => {
                    if let Some(annot) = ty {
                        check_type_expr_known(annot, self.mod_scope, &self.file, *span, self.diags);
                    }
                    let val_ty = self.walk_expr(value, None);
                    let bound_ty = if let Some(annot) = ty {
                        let want = Ty::from_ast_in_scope(annot, self.mod_scope);
                        if let Err(reason) = check_assignable(&val_ty, &want, self.types, 0) {
                            self.emit_typ002(
                                *span,
                                format!("let '{}': {}", name, reason),
                                Some(&val_ty),
                                Some(&want),
                            );
                        }
                        want
                    } else if *mutable && matches!(value.kind, ExprKind::None) {
                        Ty::Any
                    } else {
                        val_ty
                    };
                    self.declare_var(name.clone(), bound_ty, *mutable);
                    last_stmt_ty = Ty::NoneLit;
                }
                Stmt::Assign { name, path, value, span } => {
                    let idx_tys = self.walk_path_indices(path);
                    let val_ty = self.walk_expr(value, None);
                    match self.lookup_var_with_depth(name).map(|(d, i)| (d, i.clone())) {
                        None => self.emit_nam001(name, *span, true),
                        Some((d, info)) if !info.mutable || d < self.lambda_scope_floor => {
                            let action = if path.is_empty() { "reassign" } else { "mutate" };
                            self.emit_mut001(name, *span, action)
                        }
                        Some((_, info)) => {
                            let leaf_ty = if path.is_empty() {
                                info.ty
                            } else {
                                self.resolve_mut_path_ty(&info.ty, path, &idx_tys, *span)
                            };
                            if let Err(reason) = check_assignable(&val_ty, &leaf_ty, self.types, 0) {
                                self.emit_typ002(
                                    *span,
                                    format!("assignment to '{}': {}", name, reason),
                                    Some(&val_ty),
                                    Some(&leaf_ty),
                                );
                            }
                        }
                    }
                    last_stmt_ty = Ty::NoneLit;
                }
                Stmt::IndexAssign { target, index, value, span } => {
                    let idx_ty = self.walk_expr(index, None);
                    let val_ty = self.walk_expr(value, None);
                    match self.lookup_var_with_depth(target).map(|(d, i)| (d, i.clone())) {
                        None => self.emit_nam001(target, *span, true),
                        Some((d, info)) if !info.mutable || d < self.lambda_scope_floor => {
                            self.emit_mut001(target, *span, "mutate")
                        }
                        Some((_, info)) => {
                            let rt = resolve_ty(&info.ty, self.types);
                            let ri = resolve_ty(&idx_ty, self.types);
                            match rt {
                                Ty::Any | Ty::Never => {}
                                Ty::List(elem) => {
                                    if !is_int_or_any(&ri) {
                                        self.emit_typ002(
                                            index.span,
                                            format!(
                                                "list index must be int, got {}",
                                                idx_ty.display_compact()
                                            ),
                                            Some(&idx_ty),
                                            Some(&Ty::Int),
                                        );
                                    }
                                    if let Err(reason) = check_assignable(&val_ty, &elem, self.types, 0) {
                                        self.emit_typ002(
                                            value.span,
                                            format!("list element assignment: {}", reason),
                                            Some(&val_ty),
                                            Some(&elem),
                                        );
                                    }
                                }
                                Ty::Map(kty, vty) => {
                                    let rk = resolve_ty(&kty, self.types);
                                    if !is_str_like_or_any(&ri)
                                        && check_assignable(&ri, &rk, self.types, 0).is_err()
                                    {
                                        self.emit_typ002(
                                            index.span,
                                            format!(
                                                "map key must be str, got {}",
                                                idx_ty.display_compact()
                                            ),
                                            Some(&idx_ty),
                                            Some(&Ty::Str),
                                        );
                                    }
                                    if let Err(reason) = check_assignable(&val_ty, &vty, self.types, 0) {
                                        self.emit_typ002(
                                            value.span,
                                            format!("map value assignment: {}", reason),
                                            Some(&val_ty),
                                            Some(&vty),
                                        );
                                    }
                                }
                                Ty::Record(fields) => {
                                    if !is_str_like_or_any(&ri) {
                                        self.emit_typ002(
                                            index.span,
                                            format!(
                                                "record key must be str, got {}",
                                                idx_ty.display_compact()
                                            ),
                                            Some(&idx_ty),
                                            Some(&Ty::Str),
                                        );
                                    } else if let ExprKind::Str(lit) = &index.kind {
                                        if let Some((_, fty)) = fields.iter().find(|(k, _)| k == lit) {
                                            if let Err(reason) =
                                                check_assignable(&val_ty, fty, self.types, 0)
                                            {
                                                self.emit_typ002(
                                                    value.span,
                                                    format!("field '{}': {}", lit, reason),
                                                    Some(&val_ty),
                                                    Some(fty),
                                                );
                                            }
                                        }
                                    }
                                }
                                other => {
                                    self.emit_typ002(
                                        *span,
                                        format!(
                                            "cannot index-assign into type {}",
                                            other.display_compact()
                                        ),
                                        Some(&other),
                                        None,
                                    );
                                }
                            }
                        }
                    }
                    last_stmt_ty = Ty::NoneLit;
                }
                Stmt::Push { target, path, value, span } => {
                    let idx_tys = self.walk_path_indices(path);
                    let val_ty = self.walk_expr(value, None);
                    match self.lookup_var_with_depth(target).map(|(d, i)| (d, i.clone())) {
                        None => self.emit_nam001(target, *span, true),
                        Some((d, info)) if !info.mutable || d < self.lambda_scope_floor => {
                            self.emit_mut001(target, *span, "push to")
                        }
                        Some((_, info)) => {
                            let leaf_ty = if path.is_empty() {
                                info.ty
                            } else {
                                self.resolve_mut_path_ty(&info.ty, path, &idx_tys, *span)
                            };
                            let rt = resolve_ty(&leaf_ty, self.types);
                            match rt {
                                Ty::Any | Ty::Never => {}
                                Ty::List(elem) => {
                                    if let Err(reason) = check_assignable(&val_ty, &elem, self.types, 0) {
                                        self.emit_typ002(
                                            value.span,
                                            format!("push to '{}': {}", target, reason),
                                            Some(&val_ty),
                                            Some(&elem),
                                        );
                                    }
                                }
                                other => {
                                    self.emit_typ002(
                                        *span,
                                        format!(
                                            "cannot call '.push()' on non-list type {}",
                                            other.display_compact()
                                        ),
                                        Some(&other),
                                        Some(&Ty::List(Box::new(Ty::Any))),
                                    );
                                }
                            }
                        }
                    }
                    last_stmt_ty = Ty::NoneLit;
                }
                Stmt::Ret { value, span } => {
                    let val_ty = self.walk_expr(value, None);
                    if let Some(want) = self.expected_ret.clone() {
                        self.check_ret_compat(&val_ty, &want, *span, "ret");
                    } else if let Some(rets) = self.lambda_ret_tys.as_mut() {
                        rets.push(val_ty);
                    }
                    diverged = true;
                    last_stmt_ty = Ty::Never;
                }
                Stmt::For { var, iter, body, span } => {
                    let iter_ty = self.walk_expr(iter, None);
                    let ri = resolve_ty(&iter_ty, self.types);
                    let elem_ty = match ri {
                        Ty::List(elem) => *elem,
                        Ty::Any | Ty::Never => Ty::Any,
                        other => {
                            self.emit_typ002(
                                *span,
                                format!(
                                    "for-loop iterable must be list, got {}",
                                    other.display_compact()
                                ),
                                Some(&other),
                                Some(&Ty::List(Box::new(Ty::Any))),
                            );
                            Ty::Any
                        }
                    };
                    self.scopes.push(BTreeMap::new());
                    self.declare_var(var.clone(), elem_ty, false);
                    self.loop_depth += 1;
                    self.walk_block(body, None);
                    self.loop_depth -= 1;
                    self.scopes.pop();
                    last_stmt_ty = Ty::NoneLit;
                }
                Stmt::While { cond, body, .. } => {
                    let cond_ty = self.walk_expr(cond, None);
                    let rc = resolve_ty(&cond_ty, self.types);
                    if !is_bool_or_any(&rc) {
                        self.emit_typ002(
                            cond.span,
                            format!("while condition must be bool, got {}", cond_ty.display_compact()),
                            Some(&cond_ty),
                            Some(&Ty::Bool),
                        );
                    }
                    self.loop_depth += 1;
                    self.walk_block(body, None);
                    self.loop_depth -= 1;
                    last_stmt_ty = Ty::NoneLit;
                }
                Stmt::Break { span } => {
                    if self.loop_depth == 0 {
                        self.diags.push(Diagnostic::error(
                            "CTL001",
                            &self.file,
                            *span,
                            "'break' is only valid inside a 'while' or 'for' loop",
                        ));
                    }
                    diverged = true;
                    last_stmt_ty = Ty::Never;
                }
                Stmt::Continue { span } => {
                    if self.loop_depth == 0 {
                        self.diags.push(Diagnostic::error(
                            "CTL001",
                            &self.file,
                            *span,
                            "'continue' is only valid inside a 'while' or 'for' loop",
                        ));
                    }
                    diverged = true;
                    last_stmt_ty = Ty::Never;
                }
                Stmt::Expr(e) => {
                    let et = self.walk_expr(e, None);
                    if matches!(et, Ty::Never) {
                        diverged = true;
                    }
                    last_stmt_ty = et;
                }
            }
        }

        let res = if let Some(t) = &mut b.tail {
            self.walk_expr(t, piped_ty)
        } else if diverged {
            Ty::Never
        } else {
            let _ = last_stmt_ty;
            Ty::NoneLit
        };

        self.scopes.pop();
        res
    }

    fn walk_expr(&mut self, e: &mut Expr, piped_ty: Option<&Ty>) -> Ty {
        let span = e.span;
        match &mut e.kind {
            ExprKind::Int(_) => Ty::Int,
            ExprKind::Float(_) => Ty::Float,
            ExprKind::Bool(_) => Ty::Bool,
            ExprKind::Str(_) => Ty::Str,
            ExprKind::None => Ty::NoneLit,
            ExprKind::Ident(name) => {
                if let Some(info) = self.lookup_var(name) {
                    info.ty.clone()
                } else if self.is_known_ident(name) {
                    Ty::Any
                } else {
                    let n = name.clone();
                    self.emit_nam001(&n, span, false);
                    Ty::Any
                }
            }
            ExprKind::Pop { target, path } => {
                let idx_tys = self.walk_path_indices(path);
                let tname = target.clone();
                match self.lookup_var_with_depth(&tname).map(|(d, i)| (d, i.clone())) {
                    None => {
                        self.emit_nam001(&tname, span, true);
                        Ty::Any
                    }
                    Some((d, info)) if !info.mutable || d < self.lambda_scope_floor => {
                        self.emit_mut001(&tname, span, "pop from");
                        Ty::Any
                    }
                    Some((_, info)) => {
                        let leaf_ty = if path.is_empty() {
                            info.ty
                        } else {
                            self.resolve_mut_path_ty(&info.ty, path, &idx_tys, span)
                        };
                        match resolve_ty(&leaf_ty, self.types) {
                            Ty::List(elem) => Ty::Optional(elem),
                            Ty::Any | Ty::Never => Ty::Any,
                            other => {
                                self.emit_typ002(
                                    span,
                                    format!(
                                        "cannot call '.pop()' on non-list type {}",
                                        other.display_compact()
                                    ),
                                    Some(&other),
                                    Some(&Ty::List(Box::new(Ty::Any))),
                                );
                                Ty::Any
                            }
                        }
                    }
                }
            }
            ExprKind::Remove { target, path, key } => {
                let idx_tys = self.walk_path_indices(path);
                let k_ty = self.walk_expr(key, None);
                let rk = resolve_ty(&k_ty, self.types);
                if !is_str_like_or_any(&rk) {
                    self.emit_typ002(
                        key.span,
                        format!("remove key must be str, got {}", k_ty.display_compact()),
                        Some(&k_ty),
                        Some(&Ty::Str),
                    );
                }
                let tname = target.clone();
                match self.lookup_var_with_depth(&tname).map(|(d, i)| (d, i.clone())) {
                    None => {
                        self.emit_nam001(&tname, span, true);
                        Ty::Any
                    }
                    Some((d, info)) if !info.mutable || d < self.lambda_scope_floor => {
                        self.emit_mut001(&tname, span, "remove from");
                        Ty::Any
                    }
                    Some((_, info)) => {
                        let leaf_ty = if path.is_empty() {
                            info.ty
                        } else {
                            self.resolve_mut_path_ty(&info.ty, path, &idx_tys, span)
                        };
                        match resolve_ty(&leaf_ty, self.types) {
                            Ty::Map(_, v) => {
                                if matches!(*v, Ty::Any) {
                                    Ty::Any
                                } else {
                                    Ty::Optional(v)
                                }
                            }
                            Ty::Record(fields) => {
                                if let ExprKind::Str(lit) = &key.kind {
                                    if let Some((_, fty)) = fields.iter().find(|(k, _)| k == lit) {
                                        return Ty::Optional(Box::new(fty.clone()));
                                    }
                                }
                                let mut unified: Option<Ty> = None;
                                for (_, fty) in &fields {
                                    unified = Some(match unified {
                                        None => fty.clone(),
                                        Some(prev) => unify_ty(&prev, fty, self.types, 0),
                                    });
                                }
                                Ty::Optional(Box::new(unified.unwrap_or(Ty::Any)))
                            }
                            Ty::Any | Ty::Never => Ty::Any,
                            other => {
                                self.emit_typ002(
                                    span,
                                    format!(
                                        "cannot call '.remove()' on type {}",
                                        other.display_compact()
                                    ),
                                    Some(&other),
                                    Some(&Ty::Map(Box::new(Ty::Str), Box::new(Ty::Any))),
                                );
                                Ty::Any
                            }
                        }
                    }
                }
            }
            ExprKind::FStr(parts) => {
                for p in parts {
                    if let FStrPart::Expr(sub) = p {
                        self.walk_expr(sub, None);
                    }
                }
                Ty::Str
            }
            ExprKind::List(xs) => {
                if xs.is_empty() {
                    return Ty::List(Box::new(Ty::Any));
                }
                let mut acc: Option<Ty> = None;
                for x in xs {
                    let xt = self.walk_expr(x, None);
                    acc = Some(match acc {
                        None => xt,
                        Some(prev) => unify_ty(&prev, &xt, self.types, 0),
                    });
                }
                Ty::List(Box::new(acc.unwrap_or(Ty::Any)))
            }
            ExprKind::Record(fs) => {
                if fs.is_empty() {
                    return Ty::Map(Box::new(Ty::Str), Box::new(Ty::Any));
                }
                let mut fields_map: BTreeMap<String, Ty> = BTreeMap::new();
                let mut order: Vec<String> = Vec::new();
                let mut has_dynamic_spread = false;
                for entry in fs {
                    match entry {
                        RecordEntry::Field(k, v) => {
                            let vt = self.walk_expr(v, None);
                            if !fields_map.contains_key(k) {
                                order.push(k.clone());
                            }
                            fields_map.insert(k.clone(), vt);
                        }
                        RecordEntry::Spread(v) => {
                            let st = self.walk_expr(v, None);
                            let rs = resolve_ty(&st, self.types);
                            match rs {
                                Ty::Record(sfs) => {
                                    for (sk, sv) in sfs {
                                        if !fields_map.contains_key(&sk) {
                                            order.push(sk.clone());
                                        }
                                        fields_map.insert(sk, sv);
                                    }
                                }
                                Ty::Map(_, _) | Ty::Any | Ty::Never => {
                                    has_dynamic_spread = true;
                                }
                                other => {
                                    self.emit_typ002(
                                        v.span,
                                        format!(
                                            "record spread expects record or map, got {}",
                                            other.display_compact()
                                        ),
                                        Some(&other),
                                        None,
                                    );
                                    has_dynamic_spread = true;
                                }
                            }
                        }
                    }
                }
                if has_dynamic_spread {
                    Ty::Any
                } else {
                    Ty::Record(
                        order
                            .into_iter()
                            .filter_map(|k| fields_map.remove(&k).map(|v| (k, v)))
                            .collect(),
                    )
                }
            }
            ExprKind::Unary { op, expr } => {
                let inner_ty = self.walk_expr(expr, None);
                let ri = resolve_ty(&inner_ty, self.types);
                match op {
                    UnaryOp::Not => {
                        if !is_bool_or_any(&ri) {
                            self.emit_typ002(
                                span,
                                format!("operator '!' requires bool, got {}", inner_ty.display_compact()),
                                Some(&inner_ty),
                                Some(&Ty::Bool),
                            );
                        }
                        Ty::Bool
                    }
                    UnaryOp::Neg => {
                        if !is_numeric_or_any(&ri) {
                            self.emit_typ002(
                                span,
                                format!(
                                    "unary '-' requires int or float, got {}",
                                    inner_ty.display_compact()
                                ),
                                Some(&inner_ty),
                                Some(&Ty::Float),
                            );
                            Ty::Any
                        } else if matches!(ri, Ty::Float) {
                            Ty::Float
                        } else if matches!(ri, Ty::Int) {
                            Ty::Int
                        } else {
                            Ty::Any
                        }
                    }
                }
            }
            ExprKind::Binary { op, left, right } => {
                let op = *op;
                if op == BinOp::Pipe {
                    let lt = self.walk_expr(left, None);
                    return self.walk_expr(right, Some(&lt));
                }
                let lt = self.walk_expr(left, None);
                let rt = self.walk_expr(right, None);
                let rl = resolve_ty(&lt, self.types);
                let rr = resolve_ty(&rt, self.types);

                match op {
                    BinOp::And | BinOp::Or => {
                        if !is_bool_or_any(&rl) {
                            self.emit_typ002(
                                left.span,
                                format!(
                                    "operator '{}' requires bool operands, got {}",
                                    op.as_str(),
                                    lt.display_compact()
                                ),
                                Some(&lt),
                                Some(&Ty::Bool),
                            );
                        }
                        if !is_bool_or_any(&rr) {
                            self.emit_typ002(
                                right.span,
                                format!(
                                    "operator '{}' requires bool operands, got {}",
                                    op.as_str(),
                                    rt.display_compact()
                                ),
                                Some(&rt),
                                Some(&Ty::Bool),
                            );
                        }
                        Ty::Bool
                    }
                    BinOp::Eq | BinOp::Ne => Ty::Bool,
                    BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                        let both_num = is_numeric_or_any(&rl) && is_numeric_or_any(&rr);
                        let both_str = is_str_like_or_any(&rl) && is_str_like_or_any(&rr);
                        if !(both_num || both_str) {
                            self.emit_typ002(
                                span,
                                format!(
                                    "operator '{}' cannot compare {} and {}",
                                    op.as_str(),
                                    lt.display_compact(),
                                    rt.display_compact()
                                ),
                                Some(&lt),
                                Some(&rt),
                            );
                        }
                        Ty::Bool
                    }
                    BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Mod => {
                        if !is_numeric_or_any(&rl) || !is_numeric_or_any(&rr) {
                            self.emit_typ002(
                                span,
                                format!(
                                    "operator '{}' requires numeric operands, got {} and {}",
                                    op.as_str(),
                                    lt.display_compact(),
                                    rt.display_compact()
                                ),
                                Some(&lt),
                                Some(&rt),
                            );
                            Ty::Any
                        } else if matches!(rl, Ty::Float) || matches!(rr, Ty::Float) {
                            Ty::Float
                        } else if matches!(rl, Ty::Any | Ty::Never) || matches!(rr, Ty::Any | Ty::Never) {
                            Ty::Any
                        } else {
                            Ty::Int
                        }
                    }
                    BinOp::Add => match (&rl, &rr) {
                        (Ty::Int, Ty::Int) => Ty::Int,
                        (Ty::Int, Ty::Float) | (Ty::Float, Ty::Int) | (Ty::Float, Ty::Float) => {
                            Ty::Float
                        }
                        (Ty::Str | Ty::Path | Ty::Enum(_), Ty::Str | Ty::Path | Ty::Enum(_)) => {
                            Ty::Str
                        }
                        (Ty::List(a), Ty::List(b)) => {
                            Ty::List(Box::new(unify_ty(a, b, self.types, 0)))
                        }
                        (Ty::Any | Ty::Never, Ty::Any | Ty::Never) => Ty::Any,
                        (Ty::Any | Ty::Never, Ty::Int | Ty::Float)
                        | (Ty::Int | Ty::Float, Ty::Any | Ty::Never) => {
                            if matches!(rl, Ty::Float) || matches!(rr, Ty::Float) {
                                Ty::Float
                            } else {
                                Ty::Any
                            }
                        }
                        (Ty::Any | Ty::Never, Ty::Str | Ty::Path | Ty::Enum(_))
                        | (Ty::Str | Ty::Path | Ty::Enum(_), Ty::Any | Ty::Never) => Ty::Str,
                        (Ty::Any | Ty::Never, Ty::List(b)) => Ty::List(b.clone()),
                        (Ty::List(a), Ty::Any | Ty::Never) => Ty::List(a.clone()),
                        _ => {
                            self.emit_typ002(
                                span,
                                format!(
                                    "operator '+' cannot combine {} and {}",
                                    lt.display_compact(),
                                    rt.display_compact()
                                ),
                                Some(&lt),
                                Some(&rt),
                            );
                            Ty::Any
                        }
                    },
                    BinOp::Coalesce => match rl {
                        Ty::Optional(inner) => {
                            if matches!(*inner, Ty::Any) && !matches!(rr, Ty::NoneLit) {
                                rt
                            } else {
                                unify_ty(&inner, &rt, self.types, 0)
                            }
                        }
                        Ty::NoneLit => rt,
                        Ty::Any => {
                            if matches!(rr, Ty::NoneLit) {
                                Ty::Any
                            } else {
                                rt
                            }
                        }
                        _ => unify_ty(&lt, &rt, self.types, 0),
                    },
                    BinOp::ErrFallback => match rl {
                        Ty::Fallible(inner) => {
                            if matches!(*inner, Ty::Any | Ty::Never) {
                                rt
                            } else {
                                unify_ty(&inner, &rt, self.types, 0)
                            }
                        }
                        Ty::Any => rt,
                        _ => unify_ty(&lt, &rt, self.types, 0),
                    },
                    BinOp::Pipe => unreachable!(),
                }
            }
            ExprKind::Field { target, field } => {
                if let ExprKind::Ident(tname) = &target.kind {
                    if self.lookup_var(tname).is_none()
                        && !self.registry.packs().iter().any(|p| p == tname)
                    {
                        if let Some(tkey) = self.mod_scope.types.get(tname).cloned() {
                            if let Ty::TaggedEnum { variants, .. } =
                                resolve_ty(&Ty::Named(tkey.clone()), self.types)
                            {
                                let tname_owned = tname.clone();
                                let vname = field.clone();
                                if let Some((_, payload_opt)) =
                                    variants.iter().find(|(vn, _)| vn == &vname)
                                {
                                    if payload_opt.is_some() {
                                        self.emit_typ002(
                                            span,
                                            format!(
                                                "variant '{}.{}' requires a payload argument",
                                                tname_owned, vname
                                            ),
                                            None,
                                            None,
                                        );
                                    }
                                } else {
                                    let sug = best_suggestion(
                                        &vname,
                                        variants.iter().map(|(vn, _)| vn.as_str()),
                                    );
                                    let msg = match sug {
                                        Some(s) => format!(
                                            "enum '{}' has no variant '{}'; did you mean '{}'?",
                                            tname_owned, vname, s
                                        ),
                                        None => {
                                            format!("enum '{}' has no variant '{}'", tname_owned, vname)
                                        }
                                    };
                                    self.emit_typ002(span, msg, None, None);
                                }
                                return Ty::Named(tkey);
                            }
                        }
                    }
                }
                let t_ty = self.walk_expr(target, None);
                let rt = resolve_ty(&t_ty, self.types);
                let fname = field.as_str();
                match rt {
                    Ty::Any | Ty::Never => {
                        if fname == "len" {
                            Ty::Int
                        } else {
                            Ty::Any
                        }
                    }
                    Ty::Map(_, v) => {
                        if fname == "len" {
                            Ty::Int
                        } else if matches!(*v, Ty::Any) {
                            Ty::Any
                        } else {
                            Ty::Optional(v)
                        }
                    }
                    Ty::Record(fields) => {
                        if let Some((_, fty)) = fields.iter().find(|(k, _)| k == fname) {
                            fty.clone()
                        } else if fname == "len" {
                            Ty::Int
                        } else {
                            let sug =
                                best_suggestion(fname, fields.iter().map(|(k, _)| k.as_str()));
                            let msg = match sug {
                                Some(s) => format!(
                                    "record has no field '{}'; did you mean '{}'?",
                                    fname, s
                                ),
                                None => format!(
                                    "record has no field '{}' (available: {})",
                                    fname,
                                    fields
                                        .iter()
                                        .map(|(k, _)| k.as_str())
                                        .collect::<Vec<_>>()
                                        .join(", ")
                                ),
                            };
                            self.diags.push(Diagnostic::error("FLD002", &self.file, span, msg));
                            Ty::Any
                        }
                    }
                    Ty::List(_) | Ty::Str | Ty::Path | Ty::Enum(_) => {
                        if fname == "len" {
                            Ty::Int
                        } else {
                            self.diags.push(Diagnostic::error(
                                "FLD002",
                                &self.file,
                                span,
                                format!(
                                    "type '{}' has no field '{}'",
                                    t_ty.display_compact(),
                                    fname
                                ),
                            ));
                            Ty::Any
                        }
                    }
                    Ty::ErrObj => match fname {
                        "code" => Ty::Str,
                        "detail" => Ty::Any,
                        _ => {
                            self.diags.push(Diagnostic::error(
                                "FLD002",
                                &self.file,
                                span,
                                format!("type 'err' has no field '{}' (available: code, detail)", fname),
                            ));
                            Ty::Any
                        }
                    },
                    Ty::Fallible(_) => {
                        self.diags.push(Diagnostic::error(
                            "FLD002",
                            &self.file,
                            span,
                            format!(
                                "cannot access '.{}' on fallible type '{}' (unwrap with '?' or '!?')",
                                fname,
                                t_ty.display_compact()
                            ),
                        ));
                        Ty::Any
                    }
                    Ty::Optional(_) => {
                        self.diags.push(Diagnostic::error(
                            "FLD002",
                            &self.file,
                            span,
                            format!(
                                "cannot access '.{}' on optional type '{}' (unwrap with '??')",
                                fname,
                                t_ty.display_compact()
                            ),
                        ));
                        Ty::Any
                    }
                    _ => {
                        self.diags.push(Diagnostic::error(
                            "FLD002",
                            &self.file,
                            span,
                            format!(
                                "type '{}' has no field '{}'",
                                t_ty.display_compact(),
                                fname
                            ),
                        ));
                        Ty::Any
                    }
                }
            }
            ExprKind::Index { target, index } => {
                let t_ty = self.walk_expr(target, None);
                let i_ty = self.walk_expr(index, None);
                let rt = resolve_ty(&t_ty, self.types);
                let ri = resolve_ty(&i_ty, self.types);
                match rt {
                    Ty::Any | Ty::Never => Ty::Any,
                    Ty::List(elem) => {
                        if !is_int_or_any(&ri) {
                            self.emit_typ002(
                                index.span,
                                format!("list index must be int, got {}", i_ty.display_compact()),
                                Some(&i_ty),
                                Some(&Ty::Int),
                            );
                        }
                        *elem
                    }
                    Ty::Str | Ty::Path | Ty::Enum(_) => {
                        if !is_int_or_any(&ri) {
                            self.emit_typ002(
                                index.span,
                                format!("string index must be int, got {}", i_ty.display_compact()),
                                Some(&i_ty),
                                Some(&Ty::Int),
                            );
                        }
                        Ty::Str
                    }
                    Ty::Map(kty, vty) => {
                        let rk = resolve_ty(&kty, self.types);
                        if !is_str_like_or_any(&ri)
                            && check_assignable(&ri, &rk, self.types, 0).is_err()
                        {
                            self.emit_typ002(
                                index.span,
                                format!("map key must be str, got {}", i_ty.display_compact()),
                                Some(&i_ty),
                                Some(&Ty::Str),
                            );
                        }
                        *vty
                    }
                    Ty::Record(fields) => {
                        if !is_str_like_or_any(&ri) {
                            self.emit_typ002(
                                index.span,
                                format!("record index must be str, got {}", i_ty.display_compact()),
                                Some(&i_ty),
                                Some(&Ty::Str),
                            );
                            Ty::Any
                        } else if let ExprKind::Str(lit) = &index.kind {
                            fields
                                .iter()
                                .find(|(k, _)| k == lit)
                                .map(|(_, ft)| ft.clone())
                                .unwrap_or(Ty::Any)
                        } else {
                            Ty::Any
                        }
                    }
                    other => {
                        self.emit_typ002(
                            span,
                            format!("cannot index into type {}", other.display_compact()),
                            Some(&other),
                            None,
                        );
                        Ty::Any
                    }
                }
            }
            ExprKind::Slice { target, start, end } => {
                let t_ty = self.walk_expr(target, None);
                if let Some(s) = start {
                    let st = self.walk_expr(s, None);
                    let rs = resolve_ty(&st, self.types);
                    if !is_int_or_any(&rs) {
                        self.emit_typ002(
                            s.span,
                            format!("slice start must be int, got {}", st.display_compact()),
                            Some(&st),
                            Some(&Ty::Int),
                        );
                    }
                }
                if let Some(en) = end {
                    let et = self.walk_expr(en, None);
                    let re = resolve_ty(&et, self.types);
                    if !is_int_or_any(&re) {
                        self.emit_typ002(
                            en.span,
                            format!("slice end must be int, got {}", et.display_compact()),
                            Some(&et),
                            Some(&Ty::Int),
                        );
                    }
                }
                let rt = resolve_ty(&t_ty, self.types);
                match rt {
                    Ty::List(elem) => Ty::List(elem),
                    Ty::Str | Ty::Path | Ty::Enum(_) => Ty::Str,
                    Ty::Any | Ty::Never => Ty::Any,
                    other => {
                        self.emit_typ002(
                            span,
                            format!(
                                "cannot slice type {} (expected list or str)",
                                other.display_compact()
                            ),
                            Some(&other),
                            None,
                        );
                        Ty::Any
                    }
                }
            }
            ExprKind::Try(inner) => {
                let t = self.walk_expr(inner, piped_ty);
                match resolve_ty(&t, self.types) {
                    Ty::Fallible(ok_ty) => *ok_ty,
                    Ty::ErrObj => Ty::Never,
                    Ty::Any | Ty::Never => Ty::Any,
                    _ => t,
                }
            }
            ExprKind::ErrVal { code, detail } => {
                let c_ty = self.walk_expr(code, None);
                let rc = resolve_ty(&c_ty, self.types);
                if !is_str_like_or_any(&rc) {
                    self.emit_typ002(
                        code.span,
                        format!("err code must be str, got {}", c_ty.display_compact()),
                        Some(&c_ty),
                        Some(&Ty::Str),
                    );
                }
                if let Some(d) = detail {
                    self.walk_expr(d, None);
                }
                Ty::Fallible(Box::new(Ty::Never))
            }
            ExprKind::Lambda { params, body } => {
                self.walk_lambda_with_params(params, body, &[]);
                Ty::Any
            }
            ExprKind::If { cond, then_block, else_block } => {
                let cond_ty = self.walk_expr(cond, None);
                let rc = resolve_ty(&cond_ty, self.types);
                if !is_bool_or_any(&rc) {
                    self.emit_typ002(
                        cond.span,
                        format!("if condition must be bool, got {}", cond_ty.display_compact()),
                        Some(&cond_ty),
                        Some(&Ty::Bool),
                    );
                }
                let t_ty = self.walk_block(then_block, None);
                if let Some(eb) = else_block {
                    let e_ty = self.walk_block(eb, None);
                    unify_ty(&t_ty, &e_ty, self.types, 0)
                } else {
                    unify_ty(&t_ty, &Ty::NoneLit, self.types, 0)
                }
            }
            ExprKind::Match { subject, arms } => {
                let subj_ty = self.walk_expr(subject, None);
                let rs = resolve_ty(&subj_ty, self.types);
                let mut acc: Option<Ty> = None;
                let mut has_wild = false;
                let mut covered_variants: BTreeSet<String> = BTreeSet::new();
                for arm in arms {
                    self.scopes.push(BTreeMap::new());
                    match &arm.pat {
                        MatchPat::Ok(v) => {
                            let inner = match &rs {
                                Ty::Fallible(ok_t) => (**ok_t).clone(),
                                _ => Ty::Any,
                            };
                            self.declare_var(v.clone(), inner, false);
                        }
                        MatchPat::Err(v) => {
                            self.declare_var(v.clone(), Ty::ErrObj, false);
                        }
                        MatchPat::Some(v) => {
                            let inner = match &rs {
                                Ty::Optional(opt_t) => (**opt_t).clone(),
                                Ty::Any => Ty::Any,
                                other => other.clone(),
                            };
                            self.declare_var(v.clone(), inner, false);
                        }
                        MatchPat::Variant { enum_name, variant, bind } => {
                            let Some(ekey) = self.mod_scope.types.get(enum_name).cloned() else {
                                let sug = best_suggestion(
                                    enum_name,
                                    self.mod_scope.types.keys().map(|k| k.as_str()),
                                );
                                let msg = match sug {
                                    Some(s) => format!(
                                        "unknown type '{}'; did you mean '{}'?",
                                        enum_name, s
                                    ),
                                    None => format!("unknown type '{}'", enum_name),
                                };
                                self.diags.push(Diagnostic::error("TYP001", &self.file, arm.span, msg));
                                if let Some(b) = bind {
                                    if b != "_" {
                                        self.declare_var(b.clone(), Ty::Any, false);
                                    }
                                }
                                let arm_ty = self.walk_expr(&mut arm.body, None);
                                self.scopes.pop();
                                acc = Some(match acc {
                                    None => arm_ty,
                                    Some(prev) => unify_ty(&prev, &arm_ty, self.types, 0),
                                });
                                continue;
                            };
                            {
                                let pat_ty = resolve_ty(&Ty::Named(ekey.clone()), self.types);
                                if let Ty::TaggedEnum { name: pat_canon, variants: pat_variants } = pat_ty {
                                    let subj_matches = match &rs {
                                        Ty::TaggedEnum { name: subj_canon, .. } => {
                                            if subj_canon == &pat_canon {
                                                true
                                            } else {
                                                self.emit_typ002(
                                                    arm.span,
                                                    format!(
                                                        "match pattern '{}.{}' does not match subject type '{}'",
                                                        enum_name,
                                                        variant,
                                                        subj_ty.display_compact()
                                                    ),
                                                    Some(&Ty::Named(ekey.clone())),
                                                    Some(&subj_ty),
                                                );
                                                false
                                            }
                                        }
                                        Ty::Any | Ty::Never => true,
                                        _ => {
                                            self.emit_typ002(
                                                arm.span,
                                                format!(
                                                    "match pattern '{}.{}' cannot match subject of type '{}'",
                                                    enum_name,
                                                    variant,
                                                    subj_ty.display_compact()
                                                ),
                                                Some(&Ty::Named(ekey.clone())),
                                                Some(&subj_ty),
                                            );
                                            false
                                        }
                                    };
                                    if let Some((_, payload_opt)) =
                                        pat_variants.iter().find(|(vn, _)| vn == variant)
                                    {
                                        match (payload_opt, bind) {
                                            (Some(pty), Some(b)) => {
                                                if b != "_" {
                                                    self.declare_var(b.clone(), pty.clone(), false);
                                                }
                                            }
                                            (None, None) => {}
                                            (Some(_), None) => {
                                                self.emit_typ002(
                                                    arm.span,
                                                    format!(
                                                        "variant pattern '{}.{}' requires a payload binding, e.g. '{}.{}(x)'",
                                                        enum_name, variant, enum_name, variant
                                                    ),
                                                    None,
                                                    None,
                                                );
                                            }
                                            (None, Some(b)) => {
                                                self.emit_typ002(
                                                    arm.span,
                                                    format!(
                                                        "unit variant pattern '{}.{}' does not have a payload",
                                                        enum_name, variant
                                                    ),
                                                    None,
                                                    None,
                                                );
                                                if b != "_" {
                                                    self.declare_var(b.clone(), Ty::Any, false);
                                                }
                                            }
                                        }
                                        if subj_matches {
                                            covered_variants.insert(variant.clone());
                                        }
                                    } else {
                                        let sug = best_suggestion(
                                            variant,
                                            pat_variants.iter().map(|(vn, _)| vn.as_str()),
                                        );
                                        let msg = match sug {
                                            Some(s) => format!(
                                                "enum '{}' has no variant '{}'; did you mean '{}'?",
                                                enum_name, variant, s
                                            ),
                                            None => format!(
                                                "enum '{}' has no variant '{}'",
                                                enum_name, variant
                                            ),
                                        };
                                        self.emit_typ002(arm.span, msg, None, None);
                                        if let Some(b) = bind {
                                            if b != "_" {
                                                self.declare_var(b.clone(), Ty::Any, false);
                                            }
                                        }
                                    }
                                } else {
                                    self.emit_typ002(
                                        arm.span,
                                        format!("type '{}' is not a tagged enum", enum_name),
                                        None,
                                        None,
                                    );
                                    if let Some(b) = bind {
                                        if b != "_" {
                                            self.declare_var(b.clone(), Ty::Any, false);
                                        }
                                    }
                                }
                            }
                        }
                        MatchPat::Wild => {
                            has_wild = true;
                        }
                        MatchPat::None
                        | MatchPat::Str(_)
                        | MatchPat::Int(_)
                        | MatchPat::Bool(_) => {}
                    }
                    let arm_ty = self.walk_expr(&mut arm.body, None);
                    self.scopes.pop();
                    acc = Some(match acc {
                        None => arm_ty,
                        Some(prev) => unify_ty(&prev, &arm_ty, self.types, 0),
                    });
                }
                if !has_wild {
                    if let Ty::TaggedEnum { name: subj_canon, variants: subj_variants } = &rs {
                        let missing: Vec<&str> = subj_variants
                            .iter()
                            .filter(|(vn, _)| !covered_variants.contains(vn))
                            .map(|(vn, _)| vn.as_str())
                            .collect();
                        if !missing.is_empty() {
                            let label = subj_canon
                                .as_deref()
                                .map(|n| Program::short_sym_name(n).to_string())
                                .unwrap_or_else(|| subj_ty.display_compact());
                            self.diags.push(Diagnostic::error(
                                "MAT002",
                                &self.file,
                                span,
                                format!(
                                    "non-exhaustive match on '{}': missing variant(s): {}",
                                    label,
                                    missing.join(", ")
                                ),
                            ));
                        }
                    }
                }
                acc.unwrap_or(Ty::NoneLit)
            }
            ExprKind::Block(b) => self.walk_block(b, None),
            ExprKind::Call { callee, type_arg, args } => {
                if let Some(ta) = type_arg {
                    check_type_expr_known(ta, self.mod_scope, &self.file, span, self.diags);
                }
                let type_arg_ty = type_arg
                    .as_ref()
                    .map(|ta| Ty::from_ast_in_scope(ta, self.mod_scope));
                self.walk_call(callee, type_arg_ty.as_ref(), args, piped_ty, span)
            }
        }
    }

    fn walk_lambda_with_params(
        &mut self,
        params: &[String],
        body: &mut Expr,
        param_tys: &[Ty],
    ) -> Ty {
        let prev_depth = self.loop_depth;
        let prev_ret = self.expected_ret.take();
        let prev_floor = self.lambda_scope_floor;
        let prev_lambda_rets = self.lambda_ret_tys.replace(Vec::new());
        self.loop_depth = 0;
        self.lambda_scope_floor = self.scopes.len();
        self.scopes.push(BTreeMap::new());
        for (i, p) in params.iter().enumerate() {
            let pty = param_tys.get(i).cloned().unwrap_or(Ty::Any);
            self.declare_var(p.clone(), pty, false);
        }
        let body_ty = self.walk_expr(body, None);
        self.scopes.pop();
        self.loop_depth = prev_depth;
        self.expected_ret = prev_ret;
        self.lambda_scope_floor = prev_floor;
        let collected_rets = self.lambda_ret_tys.take().unwrap_or_default();
        self.lambda_ret_tys = prev_lambda_rets;
        let mut out_ty = body_ty;
        for rt in collected_rets {
            out_ty = unify_ty(&out_ty, &rt, self.types, 0);
        }
        out_ty
    }

    fn walk_call(
        &mut self,
        callee: &mut Expr,
        type_arg: Option<&Ty>,
        args: &mut [CallArg],
        piped_ty: Option<&Ty>,
        span: Span,
    ) -> Ty {
        // 1. Direct Ident callee: builtin / cell / wire / fn / local closure / unknown CAL001
        if let ExprKind::Ident(callee_name) = &callee.kind {
            let name = callee_name.clone();

            // 1a. Pure builtin (23)
            if let Some(bid) = BuiltinId::from_name(&name) {
                return self.walk_builtin_call(bid, args, piped_ty, span);
            }

            // Evaluate all argument expressions
            let mut arg_tys: Vec<(Option<String>, Ty, Span)> = Vec::with_capacity(args.len());
            for a in args.iter_mut() {
                let t = self.walk_expr(&mut a.value, None);
                arg_tys.push((a.name.clone(), t, a.span));
            }

            // 1b. Cell or Wire call (resolved in current module's lexical scope)
            let cell_key = self.mod_scope.cells.get(&name).cloned();
            let wire_key = self.mod_scope.wires.get(&name).cloned();
            if cell_key.is_some() || wire_key.is_some() {
                match &self.scope {
                    ScopeKind::Cell(c) => {
                        self.diags.push(Diagnostic::error(
                            "ISO001",
                            &self.file,
                            span,
                            format!(
                                "cell '{}' cannot call cell/wire '{}' directly; connect them in a wire",
                                c, name
                            ),
                        ));
                    }
                    ScopeKind::PureFn => {
                        self.diags.push(Diagnostic::error(
                            "ISO003",
                            &self.file,
                            span,
                            format!("pure fn cannot call cell/wire '{}'", name),
                        ));
                    }
                    ScopeKind::Wire => {
                        if let Some(wk) = &wire_key {
                            self.called_wires.insert(wk.clone());
                        }
                    }
                }
                let unit_sig = cell_key
                    .as_deref()
                    .and_then(|ck| self.cell_sigs.get(ck))
                    .or_else(|| wire_key.as_deref().and_then(|wk| self.wire_sigs.get(wk)))
                    .cloned();
                if let Some(sig) = unit_sig {
                    self.check_unit_call_args(&name, &sig, &arg_tys, span);
                    let out_ty = if sig.outputs.is_empty() {
                        Ty::Any
                    } else {
                        Ty::Record(sig.outputs)
                    };
                    return Ty::Fallible(Box::new(out_ty));
                }
                return Ty::Fallible(Box::new(Ty::Any));
            }

            // 1c. Pure fn call (resolved in current module's lexical scope)
            if let Some(fkey) = self.mod_scope.fns.get(&name) {
                if let Some(fsig) = self.fn_sigs.get(fkey).cloned() {
                    self.check_fn_call_args(&name, &fsig, &arg_tys, piped_ty, span);
                    return fsig.ret_ty.unwrap_or(Ty::Any);
                }
            }

            // 1d. Local variable (closure / dynamic callable)
            if self.lookup_var(&name).is_some() {
                return Ty::Any;
            }

            // 1e. Unknown callable -> CAL001
            let sug = self.suggest_ident(&name, false);
            let msg = match sug {
                Some(s) => format!(
                    "unknown function, cell, or wire '{}'; did you mean '{}'?",
                    name, s
                ),
                None => format!("unknown function, cell, or wire '{}'", name),
            };
            self.diags.push(Diagnostic::error("CAL001", &self.file, span, msg));
            return Ty::Any;
        }

        // 2. Capability pack call: `pack.op(...)` resolved purely through `&dyn CapabilityRegistry`
        if let ExprKind::Field { target, field } = &mut callee.kind {
            if let ExprKind::Ident(pack) = &target.kind {
                if self.lookup_var(pack).is_none() && self.registry.packs().iter().any(|p| p == pack) {
                    let pack_name = pack.clone();
                    let mut arg_tys: Vec<(Option<String>, Ty, Span)> =
                        Vec::with_capacity(args.len());
                    for a in args.iter_mut() {
                        let t = self.walk_expr(&mut a.value, None);
                        arg_tys.push((a.name.clone(), t, a.span));
                    }

                    if self.registry.lookup_op(&pack_name, field).is_none() {
                        if let Some((rp, ro)) = self.registry.lookup_synonym(&pack_name, field) {
                            self.repairs.push(RepairReceipt {
                                line: span.line,
                                from: format!("{}.{}", pack_name, field),
                                to: format!("{}.{}", rp, ro),
                                rule: "std_synonym".into(),
                            });
                            *field = ro;
                        } else {
                            let candidates: Vec<String> = self
                                .registry
                                .ops()
                                .iter()
                                .filter(|s| {
                                    s.pack == pack_name.as_str() && edit_distance(field, &s.op) == 1
                                })
                                .map(|s| s.op.clone())
                                .collect();
                            if candidates.len() == 1 {
                                let fixed = candidates[0].clone();
                                self.repairs.push(RepairReceipt {
                                    line: span.line,
                                    from: format!("{}.{}", pack_name, field),
                                    to: format!("{}.{}", pack_name, fixed),
                                    rule: "std_typo".into(),
                                });
                                *field = fixed;
                            } else {
                                self.diags.push(Diagnostic::error(
                                    "STD001",
                                    &self.file,
                                    span,
                                    format!("unknown capability operation '{}.{}'", pack_name, field),
                                ));
                                return Ty::Any;
                            }
                        }
                    }

                    if let Some(spec) = self.registry.lookup_op(&pack_name, field).cloned() {
                        if let Some(cap) = spec.cap.as_deref() {
                            self.used_caps.insert(cap.to_string());
                        }

                        let is_pipe_rhs = piped_ty.is_some();
                        let expected_params: Vec<&str> = spec
                            .params
                            .iter()
                            .map(|p| p.as_str())
                            .filter(|p| {
                                !(is_pipe_rhs && spec.pipe_param.as_deref() == Some(*p))
                            })
                            .collect();

                        let named_set: BTreeSet<&str> = args
                            .iter()
                            .filter_map(|a| a.name.as_deref())
                            .collect();
                        let missing_required: Vec<&str> = expected_params
                            .iter()
                            .copied()
                            .filter(|p| !named_set.contains(p))
                            .collect();
                        let unnamed_indices: Vec<usize> = args
                            .iter()
                            .enumerate()
                            .filter_map(|(idx, a)| if a.name.is_none() { Some(idx) } else { None })
                            .collect();
                        let mut emitted_arg001 = false;
                        if !unnamed_indices.is_empty() {
                            if missing_required.len() == 1 && unnamed_indices.len() == 1 {
                                let fill_name = missing_required[0].to_string();
                                args[unnamed_indices[0]].name = Some(fill_name.clone());
                                arg_tys[unnamed_indices[0]].0 = Some(fill_name);
                            } else {
                                if missing_required.len() > 1 {
                                    let sug = missing_required
                                        .iter()
                                        .map(|p| format!("{}: ...", p))
                                        .collect::<Vec<_>>()
                                        .join(", ");
                                    self.diags.push(
                                        Diagnostic::error(
                                            "ARG001",
                                            &self.file,
                                            span,
                                            format!(
                                                "multi-arg call '{}.{}' requires named arguments ({})",
                                                pack_name, field, sug
                                            ),
                                        )
                                        .with_patch(
                                            span,
                                            format!("{}.{}({})", pack_name, field, sug),
                                            "use explicit named arguments",
                                        ),
                                    );
                                } else {
                                    self.diags.push(Diagnostic::error(
                                        "ARG001",
                                        &self.file,
                                        span,
                                        format!(
                                            "call '{}.{}' has unexpected positional argument(s); use named arguments",
                                            pack_name, field
                                        ),
                                    ));
                                }
                                emitted_arg001 = true;
                            }
                        }

                        // Parse signature doc (if present) for parameter & return type checks
                        let parsed_sig = parse_op_sig(&spec.sig_doc, type_arg);
                        let all_valid_params: Vec<&str> = spec
                            .params
                            .iter()
                            .chain(spec.optional_params.iter())
                            .map(|s| s.as_str())
                            .collect();

                        // Check named args exist and match param types
                        let mut provided: BTreeSet<String> = BTreeSet::new();
                        if let (Some(pt), Some(pp)) = (piped_ty, spec.pipe_param.as_deref()) {
                            if !arg_tys.iter().any(|(n, _, _)| n.as_deref() == Some(pp)) {
                                provided.insert(pp.to_string());
                                if let Some((param_tys, _)) = &parsed_sig {
                                    if let Some(want) = param_tys.get(pp) {
                                        if let Err(reason) =
                                            check_assignable(pt, want, self.types, 0)
                                        {
                                            self.emit_typ002(
                                                span,
                                                format!(
                                                    "call '{}.{}' piped argument '{}': {}",
                                                    pack_name, field, pp, reason
                                                ),
                                                Some(pt),
                                                Some(want),
                                            );
                                        }
                                    }
                                }
                            }
                        }

                        for (aname_opt, aty, aspan) in &arg_tys {
                            if let Some(aname) = aname_opt {
                                if !all_valid_params.contains(&aname.as_str()) {
                                    let sug = best_suggestion(
                                        aname,
                                        all_valid_params.iter().copied(),
                                    );
                                    let msg = match sug {
                                        Some(s) => format!(
                                            "'{}.{}' has no parameter '{}'; did you mean '{}'?",
                                            pack_name, field, aname, s
                                        ),
                                        None => format!(
                                            "'{}.{}' has no parameter '{}'",
                                            pack_name, field, aname
                                        ),
                                    };
                                    self.emit_typ002(*aspan, msg, None, None);
                                } else {
                                    provided.insert(aname.clone());
                                    if let Some((param_tys, _)) = &parsed_sig {
                                        if let Some(want) = param_tys.get(aname) {
                                            if let Err(reason) =
                                                check_assignable(aty, want, self.types, 0)
                                            {
                                                self.emit_typ002(
                                                    *aspan,
                                                    format!(
                                                        "call '{}.{}' parameter '{}': {}",
                                                        pack_name, field, aname, reason
                                                    ),
                                                    Some(aty),
                                                    Some(want),
                                                );
                                            }
                                        }
                                    }
                                }
                            }
                        }

                        if !emitted_arg001 {
                            for req in &spec.params {
                                if !provided.contains(req) {
                                    self.emit_typ002(
                                        span,
                                        format!(
                                            "missing required parameter '{}' for '{}.{}'",
                                            req, pack_name, field
                                        ),
                                        None,
                                        None,
                                    );
                                }
                            }
                        }

                        if let Some((_, ret_ty)) = parsed_sig {
                            return ret_ty;
                        }
                        return if spec.fallible {
                            Ty::Fallible(Box::new(Ty::Any))
                        } else {
                            Ty::Any
                        };
                    }
                    return Ty::Any;
                }
                // 2b. Tagged enum variant constructor: `EnumType.Variant(payload)`
                if self.lookup_var(pack).is_none() {
                    if let Some(tkey) = self.mod_scope.types.get(pack).cloned() {
                        if let Ty::TaggedEnum { variants, .. } =
                            resolve_ty(&Ty::Named(tkey.clone()), self.types)
                        {
                            let tname = pack.clone();
                            let vname = field.clone();
                            let mut arg_tys: Vec<(Option<String>, Ty, Span)> =
                                Vec::with_capacity(args.len());
                            for a in args.iter_mut() {
                                let t = self.walk_expr(&mut a.value, None);
                                arg_tys.push((a.name.clone(), t, a.span));
                            }
                            if let Some((_, payload_opt)) =
                                variants.iter().find(|(vn, _)| vn == &vname)
                            {
                                match payload_opt {
                                    None => {
                                        self.emit_typ002(
                                            span,
                                            format!(
                                                "unit variant '{}.{}' does not take a payload argument",
                                                tname, vname
                                            ),
                                            None,
                                            None,
                                        );
                                    }
                                    Some(want_ty) => {
                                        if piped_ty.is_some()
                                            || arg_tys.len() != 1
                                            || arg_tys[0].0.is_some()
                                        {
                                            self.emit_typ002(
                                                span,
                                                format!(
                                                    "variant '{}.{}' expects 1 positional payload argument",
                                                    tname, vname
                                                ),
                                                None,
                                                Some(want_ty),
                                            );
                                        } else if let Err(reason) =
                                            check_assignable(&arg_tys[0].1, want_ty, self.types, 0)
                                        {
                                            self.emit_typ002(
                                                arg_tys[0].2,
                                                format!(
                                                    "variant '{}.{}' payload: {}",
                                                    tname, vname, reason
                                                ),
                                                Some(&arg_tys[0].1),
                                                Some(want_ty),
                                            );
                                        }
                                    }
                                }
                            } else {
                                let sug = best_suggestion(
                                    &vname,
                                    variants.iter().map(|(vn, _)| vn.as_str()),
                                );
                                let msg = match sug {
                                    Some(s) => format!(
                                        "enum '{}' has no variant '{}'; did you mean '{}'?",
                                        tname, vname, s
                                    ),
                                    None => format!("enum '{}' has no variant '{}'", tname, vname),
                                };
                                self.emit_typ002(span, msg, None, None);
                            }
                            return Ty::Named(tkey);
                        }
                    }
                }
            }
        }

        // 3. Fallback: dynamic callee expression
        self.walk_expr(callee, None);
        for a in args.iter_mut() {
            self.walk_expr(&mut a.value, None);
        }
        Ty::Any
    }

    fn check_unit_call_args(
        &mut self,
        unit_name: &str,
        sig: &UnitSig,
        arg_tys: &[(Option<String>, Ty, Span)],
        span: Span,
    ) {
        let mut provided: BTreeSet<String> = BTreeSet::new();
        for (aname_opt, aty, aspan) in arg_tys {
            let Some(aname) = aname_opt else {
                self.emit_typ002(
                    *aspan,
                    format!("call to '{}' requires named arguments", unit_name),
                    None,
                    None,
                );
                continue;
            };
            if let Some((_, want, _)) = sig.inputs.iter().find(|(n, _, _)| n == aname) {
                provided.insert(aname.clone());
                if let Err(reason) = check_assignable(aty, want, self.types, 0) {
                    self.emit_typ002(
                        *aspan,
                        format!("call '{}' argument '{}': {}", unit_name, aname, reason),
                        Some(aty),
                        Some(want),
                    );
                }
            } else {
                let sug = best_suggestion(
                    aname,
                    sig.inputs.iter().map(|(n, _, _)| n.as_str()),
                );
                let msg = match sug {
                    Some(s) => format!(
                        "'{}' has no input '{}'; did you mean '{}'?",
                        unit_name, aname, s
                    ),
                    None => format!("'{}' has no input '{}'", unit_name, aname),
                };
                self.emit_typ002(*aspan, msg, None, None);
            }
        }
        for (iname, ity, has_def) in &sig.inputs {
            if !provided.contains(iname) && !has_def && !is_optional_ty(ity, self.types) {
                self.emit_typ002(
                    span,
                    format!("missing required input '{}' for '{}'", iname, unit_name),
                    None,
                    Some(ity),
                );
            }
        }
    }

    fn check_fn_call_args(
        &mut self,
        fn_name: &str,
        sig: &FnSig,
        arg_tys: &[(Option<String>, Ty, Span)],
        piped_ty: Option<&Ty>,
        span: Span,
    ) {
        let total_provided = arg_tys.len() + if piped_ty.is_some() { 1 } else { 0 };
        if total_provided > sig.params.len() {
            self.emit_typ002(
                span,
                format!(
                    "fn '{}' expects at most {} argument(s), got {}",
                    fn_name,
                    sig.params.len(),
                    total_provided
                ),
                None,
                None,
            );
        }

        let mut named: BTreeMap<&str, (&Ty, Span)> = BTreeMap::new();
        let mut pos: Vec<(&Ty, Span)> = Vec::new();
        for (aname_opt, aty, aspan) in arg_tys {
            if let Some(aname) = aname_opt {
                if !sig.params.iter().any(|(pn, _)| pn == aname) {
                    let sug = best_suggestion(
                        aname,
                        sig.params.iter().map(|(pn, _)| pn.as_str()),
                    );
                    let msg = match sug {
                        Some(s) => format!(
                            "fn '{}' has no parameter '{}'; did you mean '{}'?",
                            fn_name, aname, s
                        ),
                        None => format!("fn '{}' has no parameter '{}'", fn_name, aname),
                    };
                    self.emit_typ002(*aspan, msg, None, None);
                } else {
                    named.insert(aname.as_str(), (aty, *aspan));
                }
            } else {
                pos.push((aty, *aspan));
            }
        }

        let mut pos_cursor = 0usize;
        for (p_idx, (pname, pty)) in sig.params.iter().enumerate() {
            let bound: Option<(&Ty, Span)> = if let Some(&pair) = named.get(pname.as_str()) {
                Some(pair)
            } else if p_idx == 0 && piped_ty.is_some() {
                piped_ty.map(|pt| (pt, span))
            } else if pos_cursor < pos.len() {
                let pair = pos[pos_cursor];
                pos_cursor += 1;
                Some(pair)
            } else {
                None
            };
            match bound {
                Some((got_ty, arg_span)) => {
                    if let Err(reason) = check_assignable(got_ty, pty, self.types, 0) {
                        self.emit_typ002(
                            arg_span,
                            format!("fn '{}' parameter '{}': {}", fn_name, pname, reason),
                            Some(got_ty),
                            Some(pty),
                        );
                    }
                }
                None => {
                    if !is_optional_ty(pty, self.types) {
                        self.emit_typ002(
                            span,
                            format!("missing required argument '{}' for fn '{}'", pname, fn_name),
                            None,
                            Some(pty),
                        );
                    }
                }
            }
        }
    }

    fn walk_builtin_call(
        &mut self,
        bid: BuiltinId,
        args: &mut [CallArg],
        piped_ty: Option<&Ty>,
        span: Span,
    ) -> Ty {
        let has_pipe = piped_ty.is_some();
        let find_named = |args: &[CallArg], k: &str| -> Option<usize> {
            args.iter()
                .enumerate()
                .rev()
                .find(|(_, a)| a.name.as_deref() == Some(k))
                .map(|(i, _)| i)
        };
        let find_pos = |args: &[CallArg], nth: usize| -> Option<usize> {
            args.iter()
                .enumerate()
                .filter(|(_, a)| a.name.is_none())
                .nth(nth)
                .map(|(i, _)| i)
        };

        let list_explicit = has_pipe || find_named(args, "items").is_some();
        let list_arg_idx = if has_pipe {
            None
        } else {
            find_named(args, "items").or_else(|| find_pos(args, 0))
        };
        let second_arg_idx = if list_explicit {
            find_pos(args, 0)
        } else {
            find_pos(args, 1)
        };

        // Helper: walk non-closure args, or walk closure args with contextual param types.
        match bid {
            BuiltinId::Ok => {
                let mut v_ty = piped_ty.cloned().unwrap_or(Ty::NoneLit);
                for (i, a) in args.iter_mut().enumerate() {
                    let t = self.walk_expr(&mut a.value, None);
                    if !has_pipe && i == 0 {
                        v_ty = t;
                    }
                }
                Ty::Fallible(Box::new(v_ty))
            }
            BuiltinId::Str => {
                for a in args.iter_mut() {
                    self.walk_expr(&mut a.value, None);
                }
                Ty::Str
            }
            BuiltinId::Int => {
                for a in args.iter_mut() {
                    self.walk_expr(&mut a.value, None);
                }
                Ty::Fallible(Box::new(Ty::Int))
            }
            BuiltinId::Float => {
                for a in args.iter_mut() {
                    self.walk_expr(&mut a.value, None);
                }
                Ty::Fallible(Box::new(Ty::Float))
            }
            BuiltinId::Reverse | BuiltinId::Unique => {
                let bname = if bid == BuiltinId::Reverse { "reverse" } else { "unique" };
                let mut item_ty = piped_ty.cloned();
                for (i, a) in args.iter_mut().enumerate() {
                    let t = self.walk_expr(&mut a.value, None);
                    if Some(i) == list_arg_idx {
                        item_ty = Some(t);
                    }
                }
                let elem = self.expect_list_arg(bname, item_ty.as_ref(), span);
                Ty::List(Box::new(elem))
            }
            BuiltinId::Take | BuiltinId::Skip => {
                let bname = if bid == BuiltinId::Take { "take" } else { "skip" };
                let n_idx = find_named(args, "n").or(second_arg_idx);
                let mut item_ty = piped_ty.cloned();
                let mut n_ty: Option<(Ty, Span)> = None;
                for (i, a) in args.iter_mut().enumerate() {
                    let t = self.walk_expr(&mut a.value, None);
                    if Some(i) == list_arg_idx {
                        item_ty = Some(t.clone());
                    }
                    if Some(i) == n_idx {
                        n_ty = Some((t, a.span));
                    }
                }
                let elem = self.expect_list_arg(bname, item_ty.as_ref(), span);
                if let Some((nt, nspan)) = n_ty {
                    let rn = resolve_ty(&nt, self.types);
                    if !is_int_or_any(&rn) {
                        self.emit_typ002(
                            nspan,
                            format!("{} 'n' must be int, got {}", bname, nt.display_compact()),
                            Some(&nt),
                            Some(&Ty::Int),
                        );
                    }
                }
                Ty::List(Box::new(elem))
            }
            BuiltinId::Slice => {
                let start_pos_idx = if list_explicit { 0 } else { 1 };
                let has_named_start = find_named(args, "start").is_some();
                let start_idx = find_named(args, "start").or_else(|| find_pos(args, start_pos_idx));
                let end_pos_idx = if has_named_start {
                    start_pos_idx
                } else {
                    start_pos_idx + 1
                };
                let end_idx = find_named(args, "end").or_else(|| find_pos(args, end_pos_idx));
                let mut target_ty = piped_ty.cloned();
                let mut start_ty: Option<(Ty, Span)> = None;
                let mut end_ty: Option<(Ty, Span)> = None;
                for (i, a) in args.iter_mut().enumerate() {
                    let t = self.walk_expr(&mut a.value, None);
                    if Some(i) == list_arg_idx {
                        target_ty = Some(t.clone());
                    }
                    if Some(i) == start_idx {
                        start_ty = Some((t.clone(), a.span));
                    }
                    if Some(i) == end_idx {
                        end_ty = Some((t, a.span));
                    }
                }
                for (label, opt) in [("start", start_ty), ("end", end_ty)] {
                    if let Some((bt, bspan)) = opt {
                        let rb = resolve_ty(&bt, self.types);
                        let ok = match &rb {
                            Ty::Int | Ty::Any | Ty::Never | Ty::NoneLit => true,
                            Ty::Optional(inner) => is_int_or_any(&resolve_ty(inner, self.types)),
                            _ => false,
                        };
                        if !ok {
                            self.emit_typ002(
                                bspan,
                                format!("slice '{}' must be int, got {}", label, bt.display_compact()),
                                Some(&bt),
                                Some(&Ty::Int),
                            );
                        }
                    }
                }
                match target_ty.as_ref().map(|t| resolve_ty(t, self.types)) {
                    Some(Ty::List(e)) => Ty::List(e),
                    Some(Ty::Str | Ty::Path | Ty::Enum(_)) => Ty::Str,
                    Some(Ty::Any | Ty::Never) | None => Ty::Any,
                    Some(other) => {
                        self.emit_typ002(
                            span,
                            format!("slice expects list or str, got {}", other.display_compact()),
                            Some(&other),
                            None,
                        );
                        Ty::Any
                    }
                }
            }
            BuiltinId::Keys | BuiltinId::Values | BuiltinId::Entries => {
                let bname = match bid {
                    BuiltinId::Keys => "keys",
                    BuiltinId::Values => "values",
                    _ => "entries",
                };
                let rec_idx = if has_pipe {
                    None
                } else {
                    find_named(args, "rec").or_else(|| find_pos(args, 0))
                };
                let mut rec_ty = piped_ty.cloned();
                for (i, a) in args.iter_mut().enumerate() {
                    let t = self.walk_expr(&mut a.value, None);
                    if Some(i) == rec_idx {
                        rec_ty = Some(t);
                    }
                }
                let val_ty = match rec_ty.as_ref().map(|t| resolve_ty(t, self.types)) {
                    Some(Ty::Record(_)) => Ty::Any,
                    Some(Ty::Map(_, v)) => *v,
                    Some(Ty::Any | Ty::Never) | None => Ty::Any,
                    Some(other) => {
                        self.emit_typ002(
                            span,
                            format!(
                                "{} expects record or map, got {}",
                                bname,
                                other.display_compact()
                            ),
                            Some(&other),
                            None,
                        );
                        Ty::Any
                    }
                };
                match bid {
                    BuiltinId::Keys => Ty::List(Box::new(Ty::Str)),
                    BuiltinId::Values => Ty::List(Box::new(val_ty)),
                    _ => Ty::List(Box::new(Ty::Record(vec![
                        ("key".into(), Ty::Str),
                        ("value".into(), val_ty),
                    ]))),
                }
            }
            BuiltinId::Map
            | BuiltinId::FlatMap
            | BuiltinId::FilterMap
            | BuiltinId::Filter
            | BuiltinId::Any
            | BuiltinId::All
            | BuiltinId::Find
            | BuiltinId::GroupBy
            | BuiltinId::SortBy
            | BuiltinId::Sum => {
                let (bname, fn_param) = match bid {
                    BuiltinId::Map => ("map", "fn"),
                    BuiltinId::FlatMap => ("flat_map", "fn"),
                    BuiltinId::FilterMap => ("filter_map", "fn"),
                    BuiltinId::Filter => ("filter", "fn"),
                    BuiltinId::Any => ("any", "fn"),
                    BuiltinId::All => ("all", "fn"),
                    BuiltinId::Find => ("find", "fn"),
                    BuiltinId::GroupBy => ("group_by", "by"),
                    BuiltinId::SortBy => ("sort_by", "by"),
                    BuiltinId::Sum => ("sum", "by"),
                    _ => unreachable!(),
                };
                let cb_idx = find_named(args, fn_param).or(second_arg_idx);
                let desc_idx = if bid == BuiltinId::SortBy {
                    find_named(args, "desc")
                } else {
                    None
                };

                // First evaluate the list arg (and any non-callback args) so we know element type!
                let mut item_ty = piped_ty.cloned();
                for (i, a) in args.iter_mut().enumerate() {
                    if Some(i) == cb_idx {
                        continue;
                    }
                    let t = self.walk_expr(&mut a.value, None);
                    if Some(i) == list_arg_idx {
                        item_ty = Some(t.clone());
                    }
                    if Some(i) == desc_idx {
                        let rd = resolve_ty(&t, self.types);
                        if !is_bool_or_any(&rd) {
                            self.emit_typ002(
                                a.span,
                                format!("sort_by 'desc' must be bool, got {}", t.display_compact()),
                                Some(&t),
                                Some(&Ty::Bool),
                            );
                        }
                    }
                }
                let elem_ty = self.expect_list_arg(bname, item_ty.as_ref(), span);

                // Now evaluate callback with contextual element type!
                let mut cb_ret: Option<Ty> = None;
                let mut cb_fallible = false;
                let mut cb_span = span;
                if let Some(ci) = cb_idx {
                    cb_span = args[ci].span;
                    if let ExprKind::Lambda { params, body } = &mut args[ci].value.kind {
                        cb_fallible = expr_contains_try(body);
                        let p = params.clone();
                        let rt = self.walk_lambda_with_params(&p, body, &[elem_ty.clone()]);
                        if matches!(bid, BuiltinId::Sum | BuiltinId::SortBy) {
                            cb_ret = Some(rt);
                        } else if let Ty::Fallible(inner) = resolve_ty(&rt, self.types) {
                            cb_fallible = true;
                            cb_ret = Some(*inner);
                        } else {
                            cb_ret = Some(rt);
                        }
                    } else {
                        self.walk_expr(&mut args[ci].value, None);
                    }
                }

                let wrap = |t: Ty, fallible: bool| -> Ty {
                    if fallible { Ty::Fallible(Box::new(t)) } else { t }
                };

                match bid {
                    BuiltinId::Map => wrap(Ty::List(Box::new(cb_ret.unwrap_or(Ty::Any))), cb_fallible),
                    BuiltinId::FlatMap => {
                        let inner_elem = match cb_ret.as_ref().map(|t| resolve_ty(t, self.types)) {
                            Some(Ty::List(u)) => *u,
                            Some(Ty::Any | Ty::Never) | None => Ty::Any,
                            Some(other) => {
                                self.emit_typ002(
                                    cb_span,
                                    format!(
                                        "flat_map closure must return list, got {}",
                                        other.display_compact()
                                    ),
                                    Some(&other),
                                    Some(&Ty::List(Box::new(Ty::Any))),
                                );
                                Ty::Any
                            }
                        };
                        wrap(Ty::List(Box::new(inner_elem)), cb_fallible)
                    }
                    BuiltinId::FilterMap => {
                        let kept = match cb_ret.as_ref().map(|t| resolve_ty(t, self.types)) {
                            Some(Ty::Optional(u)) => *u,
                            Some(Ty::NoneLit) | None => Ty::Any,
                            Some(other) => other,
                        };
                        wrap(Ty::List(Box::new(kept)), cb_fallible)
                    }
                    BuiltinId::Filter => {
                        if let Some(rt) = &cb_ret {
                            let rr = resolve_ty(rt, self.types);
                            if !is_bool_or_any(&rr) {
                                self.emit_typ002(
                                    cb_span,
                                    format!(
                                        "filter predicate must return bool, got {}",
                                        rt.display_compact()
                                    ),
                                    Some(rt),
                                    Some(&Ty::Bool),
                                );
                            }
                        }
                        wrap(Ty::List(Box::new(elem_ty)), cb_fallible)
                    }
                    BuiltinId::Any | BuiltinId::All => {
                        if let Some(rt) = &cb_ret {
                            let rr = resolve_ty(rt, self.types);
                            if !is_bool_or_any(&rr) {
                                self.emit_typ002(
                                    cb_span,
                                    format!(
                                        "{} predicate must return bool, got {}",
                                        bname,
                                        rt.display_compact()
                                    ),
                                    Some(rt),
                                    Some(&Ty::Bool),
                                );
                            }
                        }
                        wrap(Ty::Bool, cb_fallible)
                    }
                    BuiltinId::Find => {
                        if let Some(rt) = &cb_ret {
                            let rr = resolve_ty(rt, self.types);
                            if !is_bool_or_any(&rr) {
                                self.emit_typ002(
                                    cb_span,
                                    format!(
                                        "find predicate must return bool, got {}",
                                        rt.display_compact()
                                    ),
                                    Some(rt),
                                    Some(&Ty::Bool),
                                );
                            }
                        }
                        wrap(Ty::Optional(Box::new(elem_ty)), cb_fallible)
                    }
                    BuiltinId::GroupBy => {
                        wrap(Ty::Map(Box::new(Ty::Str), Box::new(Ty::List(Box::new(elem_ty)))), cb_fallible)
                    }
                    BuiltinId::SortBy => {
                        if let Some(rt) = &cb_ret {
                            if matches!(resolve_ty(rt, self.types), Ty::Fallible(_)) {
                                self.emit_typ002(
                                    cb_span,
                                    format!(
                                        "sort_by key cannot be fallible type {} (unwrap with '?' or '!?')",
                                        rt.display_compact()
                                    ),
                                    Some(rt),
                                    None,
                                );
                            }
                        }
                        Ty::List(Box::new(elem_ty))
                    }
                    BuiltinId::Sum => {
                        let num_ty = cb_ret.unwrap_or(elem_ty);
                        let rn = resolve_ty(&num_ty, self.types);
                        if !is_numeric_or_any(&rn) {
                            self.emit_typ002(
                                cb_span,
                                format!(
                                    "sum expects numeric values, got {}",
                                    num_ty.display_compact()
                                ),
                                Some(&num_ty),
                                Some(&Ty::Float),
                            );
                            Ty::Any
                        } else if matches!(rn, Ty::Float) {
                            Ty::Float
                        } else if matches!(rn, Ty::Int) {
                            Ty::Int
                        } else {
                            Ty::Any
                        }
                    }
                    _ => unreachable!(),
                }
            }
            BuiltinId::Fold => {
                let init_idx = find_named(args, "init");
                let fn_idx = find_named(args, "fn");
                let mut item_ty = piped_ty.cloned();
                let mut init_ty = Ty::Any;
                for (i, a) in args.iter_mut().enumerate() {
                    if Some(i) == fn_idx {
                        continue;
                    }
                    let t = self.walk_expr(&mut a.value, None);
                    if Some(i) == list_arg_idx {
                        item_ty = Some(t.clone());
                    }
                    if Some(i) == init_idx {
                        init_ty = if matches!(t, Ty::NoneLit) { Ty::Any } else { t };
                    }
                }
                let elem_ty = self.expect_list_arg("fold", item_ty.as_ref(), span);
                let mut cb_ret: Option<Ty> = None;
                let mut cb_fallible = false;
                if let Some(fi) = fn_idx {
                    if let ExprKind::Lambda { params, body } = &mut args[fi].value.kind {
                        cb_fallible = expr_contains_try(body);
                        let p = params.clone();
                        let rt = self.walk_lambda_with_params(
                            &p,
                            body,
                            &[init_ty.clone(), elem_ty],
                        );
                        if let Ty::Fallible(inner) = resolve_ty(&rt, self.types) {
                            cb_fallible = true;
                            cb_ret = Some(*inner);
                        } else {
                            cb_ret = Some(rt);
                        }
                    } else {
                        self.walk_expr(&mut args[fi].value, None);
                    }
                }
                let res = match cb_ret {
                    Some(rt) => unify_ty(&init_ty, &rt, self.types, 0),
                    None => init_ty,
                };
                if cb_fallible { Ty::Fallible(Box::new(res)) } else { res }
            }
        }
    }

    fn expect_list_arg(&mut self, bname: &str, ty: Option<&Ty>, span: Span) -> Ty {
        match ty.map(|t| resolve_ty(t, self.types)) {
            Some(Ty::List(e)) => *e,
            Some(Ty::Any | Ty::Never) | None => Ty::Any,
            Some(other) => {
                self.emit_typ002(
                    span,
                    format!("{} expects list, got {}", bname, other.display_compact()),
                    Some(&other),
                    Some(&Ty::List(Box::new(Ty::Any))),
                );
                Ty::Any
            }
        }
    }
}
