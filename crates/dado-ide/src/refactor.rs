use dado_lang::ast::*;
use dado_lang::loader::Program;
use dado_lang::parser::format_module;
use serde_json::Value as JsonValue;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

const KEYWORDS: &[&str] = &[
    "type", "fn", "in", "use", "let", "mut", "if", "else",
    "match", "for", "while", "break", "continue", "ret", "err", "true", "false", "none",
];

fn is_valid_ident(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else { return false };
    if !(first.is_ascii_alphabetic() || first == '_') {
        return false;
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_') && !KEYWORDS.contains(&s)
}

#[derive(Clone, Copy)]
struct RenameFlags {
    types: bool,
    tagged_enum: bool,
    callables: bool,
}

fn resolves_to_tagged_enum(name: &str, types: &BTreeMap<String, TypeDecl>) -> bool {
    let mut cur = name;
    let mut visiting = BTreeSet::new();
    while visiting.insert(cur) {
        let Some(decl) = types.get(cur) else {
            return false;
        };
        match &decl.ty {
            TypeExpr::TaggedEnum(_) => return true,
            TypeExpr::Named(next) => cur = next.as_str(),
            _ => return false,
        }
    }
    false
}

/// AST-aware cross-file semantic rename for `type`, `fn`, `cell`, or `wire`,
/// respecting module scope isolation (never touches unrelated modules' private same-named symbols).
/// Preview-only unless `apply == true`!
pub fn rename_symbol(prog: &mut Program, old: &str, new: &str, apply: bool) -> JsonValue {
    if !is_valid_ident(new) {
        return serde_json::json!({
            "ok": false,
            "code": "REF001",
            "msg": format!("invalid or reserved target identifier '{}'", new)
        });
    }

    // 1. Resolve canonical target(s): prioritize entry file's scope; fallback to unique symbol across modules.
    let entry_sc = prog.entry_scope();
    let mut target_type_key = entry_sc.and_then(|sc| sc.types.get(old).cloned());
    let mut target_callable_key =
        entry_sc.and_then(|sc| sc.lookup_callable(old).map(|s| s.to_string()));

    if target_type_key.is_none() && target_callable_key.is_none() {
        let type_hits: Vec<String> = prog
            .canon_types
            .iter()
            .filter(|(_, t)| t.name == old)
            .map(|(k, _)| k.clone())
            .collect();
        let mut callable_hits: Vec<String> = Vec::new();
        for (k, (_, f)) in &prog.canon_fns {
            if f.name == old {
                callable_hits.push(k.clone());
            }
        }
        for (k, (_, c)) in &prog.canon_cells {
            if c.name == old {
                callable_hits.push(k.clone());
            }
        }
        for (k, (_, w)) in &prog.canon_wires {
            if w.name == old {
                callable_hits.push(k.clone());
            }
        }
        if type_hits.len() > 1 || callable_hits.len() > 1 {
            return serde_json::json!({
                "ok": false,
                "code": "REF004",
                "msg": format!("symbol '{}' is defined privately in multiple modules; pass the declaring file", old)
            });
        }
        target_type_key = type_hits.into_iter().next();
        target_callable_key = callable_hits.into_iter().next();
    }

    if target_type_key.is_none() && target_callable_key.is_none() {
        return serde_json::json!({
            "ok": false,
            "code": "REF002",
            "msg": format!("top-level symbol '{}' not found", old)
        });
    }

    let type_decl_mod: Option<PathBuf> = target_type_key.as_ref().and_then(|tk| {
        prog.modules
            .keys()
            .find(|p| Program::canon_key(p, old) == *tk)
            .cloned()
    });
    let callable_decl_mod: Option<PathBuf> = target_callable_key.as_ref().and_then(|ck| {
        prog.canon_fns
            .get(ck)
            .map(|(p, _)| p.clone())
            .or_else(|| prog.canon_cells.get(ck).map(|(p, _)| p.clone()))
            .or_else(|| prog.canon_wires.get(ck).map(|(p, _)| p.clone()))
    });

    // 2. Determine affected modules and check collisions ONLY in modules where the target is visible.
    let mut affected: BTreeMap<PathBuf, (bool, bool)> = BTreeMap::new();
    for (path, sc) in &prog.scopes {
        let sees_type = target_type_key
            .as_ref()
            .is_some_and(|tk| sc.types.get(old) == Some(tk));
        let sees_callable = target_callable_key
            .as_ref()
            .is_some_and(|ck| sc.lookup_callable(old) == Some(ck.as_str()));
        if sees_type || sees_callable {
            if sc.types.contains_key(new) || sc.has_callable(new) {
                return serde_json::json!({
                    "ok": false,
                    "code": "REF003",
                    "msg": format!("target symbol '{}' already exists in '{}'", new, path.display())
                });
            }
            affected.insert(path.clone(), (sees_type, sees_callable));
        }
    }

    let is_tagged_enum = target_type_key
        .as_deref()
        .is_some_and(|tk| resolves_to_tagged_enum(tk, &prog.canon_types));
    let scopes_snap = prog.scopes.clone();
    let mut changes_by_file: BTreeMap<PathBuf, usize> = BTreeMap::new();

    for (path, m) in prog.modules.iter_mut() {
        let Some(&(sees_type, sees_callable)) = affected.get(path) else {
            continue;
        };
        let flags = RenameFlags {
            types: sees_type,
            tagged_enum: sees_type && is_tagged_enum,
            callables: sees_callable,
        };
        let is_type_decl_mod = type_decl_mod.as_ref() == Some(path);
        let is_callable_decl_mod = callable_decl_mod.as_ref() == Some(path);
        let sc_opt = scopes_snap.get(path);
        let mut count = 0usize;
        for (u_idx, u) in m.uses.iter_mut().enumerate() {
            let target_mod = sc_opt
                .and_then(|sc| sc.use_targets.get(u_idx))
                .and_then(|o| o.as_ref());
            let matches_use = target_mod.is_some_and(|tp| {
                (sees_type && type_decl_mod.as_ref() == Some(tp))
                    || (sees_callable && callable_decl_mod.as_ref() == Some(tp))
            });
            if matches_use {
                for n in &mut u.names {
                    if n == old {
                        *n = new.to_string();
                        count += 1;
                    }
                }
            }
        }
        for t in &mut m.types {
            if flags.types && is_type_decl_mod && t.name == old {
                t.name = new.to_string();
                count += 1;
            }
            if flags.types {
                count += rename_in_type(&mut t.ty, old, new);
            }
        }
        for f in &mut m.fns {
            if flags.callables && is_callable_decl_mod && f.name == old {
                f.name = new.to_string();
                count += 1;
            }
            let mut shadowed = BTreeSet::new();
            for (pname, pty) in &mut f.params {
                shadowed.insert(pname.clone());
                if flags.types {
                    count += rename_in_type(pty, old, new);
                }
            }
            if flags.types {
                if let Some(rt) = &mut f.ret_ty {
                    count += rename_in_type(rt, old, new);
                }
            }
            count += rename_in_block(&mut f.body, old, new, flags, &shadowed);
        }
        for c in &mut m.cells {
            if flags.callables && is_callable_decl_mod && c.name == old {
                c.name = new.to_string();
                count += 1;
            }
            let mut shadowed = BTreeSet::new();
            for inp in &mut c.inputs {
                if flags.types {
                    count += rename_in_type(&mut inp.ty, old, new);
                }
                if let Some(d) = &mut inp.default {
                    count += rename_in_expr(d, old, new, flags, &shadowed);
                }
                shadowed.insert(inp.name.clone());
            }
            if flags.types {
                for out in &mut c.outputs {
                    count += rename_in_type(&mut out.ty, old, new);
                }
            }
            count += rename_in_block(&mut c.run, old, new, flags, &shadowed);
        }
        for w in &mut m.wires {
            if flags.callables && is_callable_decl_mod && w.name == old {
                w.name = new.to_string();
                count += 1;
            }
            let mut shadowed = BTreeSet::new();
            for inp in &mut w.inputs {
                if flags.types {
                    count += rename_in_type(&mut inp.ty, old, new);
                }
                if let Some(d) = &mut inp.default {
                    count += rename_in_expr(d, old, new, flags, &shadowed);
                }
                shadowed.insert(inp.name.clone());
            }
            if flags.types {
                for out in &mut w.outputs {
                    count += rename_in_type(&mut out.ty, old, new);
                }
            }
            count += rename_in_block(&mut w.body, old, new, flags, &shadowed);
        }

        if count > 0 {
            changes_by_file.insert(path.clone(), count);
        }
    }

    if apply {
        for (path, _) in &changes_by_file {
            if let Some(m) = prog.modules.get(path) {
                let formatted = format_module(m);
                if let Err(e) = std::fs::write(path, formatted) {
                    return serde_json::json!({
                        "ok": false,
                        "code": "REF_IO",
                        "msg": format!("failed to write {}: {}", path.display(), e)
                    });
                }
            }
        }
    }

    let files: Vec<JsonValue> = changes_by_file
        .iter()
        .map(|(p, n)| serde_json::json!({"file": p.display().to_string(), "edits": n}))
        .collect();
    serde_json::json!({
        "ok": true,
        "op": "rename",
        "mode": if apply { "apply" } else { "preview" },
        "from": old,
        "to": new,
        "files": files
    })
}

fn rename_in_type(ty: &mut TypeExpr, old: &str, new: &str) -> usize {
    match ty {
        TypeExpr::Named(n) if n == old => {
            *n = new.to_string();
            1
        }
        TypeExpr::List(t) | TypeExpr::Optional(t) | TypeExpr::Fallible(t) => rename_in_type(t, old, new),
        TypeExpr::Map(k, v) => rename_in_type(k, old, new) + rename_in_type(v, old, new),
        TypeExpr::Record(fs) => fs.iter_mut().map(|(_, t)| rename_in_type(t, old, new)).sum(),
        TypeExpr::TaggedEnum(vs) => vs
            .iter_mut()
            .filter_map(|v| v.payload.as_mut())
            .map(|p| rename_in_type(p, old, new))
            .sum(),
        _ => 0,
    }
}

fn rename_in_path(
    path: &mut [PathSeg],
    old: &str,
    new: &str,
    flags: RenameFlags,
    shadowed: &BTreeSet<String>,
) -> usize {
    let mut c = 0;
    for seg in path {
        if let PathSeg::Index(idx) = seg {
            c += rename_in_expr(idx, old, new, flags, shadowed);
        }
    }
    c
}

fn rename_in_block(
    b: &mut Block,
    old: &str,
    new: &str,
    flags: RenameFlags,
    outer_shadowed: &BTreeSet<String>,
) -> usize {
    let mut shadowed = outer_shadowed.clone();
    let mut c = 0;
    for s in &mut b.stmts {
        match s {
            Stmt::Let { name, ty, value, .. } => {
                if flags.types {
                    if let Some(t) = ty {
                        c += rename_in_type(t, old, new);
                    }
                }
                c += rename_in_expr(value, old, new, flags, &shadowed);
                shadowed.insert(name.clone());
            }
            Stmt::Assign { name, path, value, .. } => {
                if flags.callables && name == old && !shadowed.contains(name) {
                    *name = new.to_string();
                    c += 1;
                }
                c += rename_in_path(path, old, new, flags, &shadowed);
                c += rename_in_expr(value, old, new, flags, &shadowed);
            }
            Stmt::Push { target, path, value, .. } => {
                if flags.callables && target == old && !shadowed.contains(target) {
                    *target = new.to_string();
                    c += 1;
                }
                c += rename_in_path(path, old, new, flags, &shadowed);
                c += rename_in_expr(value, old, new, flags, &shadowed);
            }
            Stmt::Ret { value, .. } => {
                c += rename_in_expr(value, old, new, flags, &shadowed)
            }
            Stmt::IndexAssign { target, index, value, .. } => {
                if flags.callables && target == old && !shadowed.contains(target) {
                    *target = new.to_string();
                    c += 1;
                }
                c += rename_in_expr(index, old, new, flags, &shadowed);
                c += rename_in_expr(value, old, new, flags, &shadowed);
            }
            Stmt::For { var, iter, body, .. } => {
                c += rename_in_expr(iter, old, new, flags, &shadowed);
                let mut inner = shadowed.clone();
                inner.insert(var.clone());
                c += rename_in_block(body, old, new, flags, &inner);
            }
            Stmt::While { cond, body, .. } => {
                c += rename_in_expr(cond, old, new, flags, &shadowed);
                c += rename_in_block(body, old, new, flags, &shadowed);
            }
            Stmt::Break { .. } | Stmt::Continue { .. } => {}
            Stmt::Expr(e) => c += rename_in_expr(e, old, new, flags, &shadowed),
        }
    }
    if let Some(t) = &mut b.tail {
        c += rename_in_expr(t, old, new, flags, &shadowed);
    }
    c
}

fn rename_in_expr(
    e: &mut Expr,
    old: &str,
    new: &str,
    flags: RenameFlags,
    shadowed: &BTreeSet<String>,
) -> usize {
    match &mut e.kind {
        ExprKind::Call { callee, type_arg, args } => {
            let mut c = 0;
            if flags.types {
                if let Some(ta) = type_arg {
                    c += rename_in_type(ta, old, new);
                }
            }
            match &mut callee.kind {
                ExprKind::Ident(n) => {
                    if flags.callables && n == old && !shadowed.contains(n) {
                        *n = new.to_string();
                        c += 1;
                    }
                }
                _ => {
                    c += rename_in_expr(callee, old, new, flags, shadowed);
                }
            }
            for a in args {
                c += rename_in_expr(&mut a.value, old, new, flags, shadowed);
            }
            c
        }
        ExprKind::FStr(parts) => parts
            .iter_mut()
            .map(|p| match p {
                FStrPart::Expr(sub) => rename_in_expr(sub, old, new, flags, shadowed),
                FStrPart::Lit(_) => 0,
            })
            .sum(),
        ExprKind::List(xs) => xs.iter_mut().map(|x| rename_in_expr(x, old, new, flags, shadowed)).sum(),
        ExprKind::Record(fs) => fs
            .iter_mut()
            .map(|entry| match entry {
                RecordEntry::Field(_, v) | RecordEntry::Spread(v) => rename_in_expr(v, old, new, flags, shadowed),
            })
            .sum(),
        ExprKind::Unary { expr, .. } | ExprKind::Try(expr) => rename_in_expr(expr, old, new, flags, shadowed),
        ExprKind::Binary { left, right, .. } => {
            rename_in_expr(left, old, new, flags, shadowed) + rename_in_expr(right, old, new, flags, shadowed)
        }
        ExprKind::Field { target, .. } => {
            if let ExprKind::Ident(n) = &mut target.kind {
                if flags.tagged_enum && n == old && !shadowed.contains(n.as_str()) {
                    *n = new.to_string();
                    return 1;
                }
            }
            rename_in_expr(target, old, new, flags, shadowed)
        }
        ExprKind::Index { target, index } => {
            rename_in_expr(target, old, new, flags, shadowed) + rename_in_expr(index, old, new, flags, shadowed)
        }
        ExprKind::Slice { target, start, end } => {
            rename_in_expr(target, old, new, flags, shadowed)
                + start
                    .as_mut()
                    .map(|s| rename_in_expr(s, old, new, flags, shadowed))
                    .unwrap_or(0)
                + end
                    .as_mut()
                    .map(|en| rename_in_expr(en, old, new, flags, shadowed))
                    .unwrap_or(0)
        }
        ExprKind::Remove { target, path, key } => {
            let mut c = 0;
            if flags.callables && target == old && !shadowed.contains(target) {
                *target = new.to_string();
                c += 1;
            }
            c + rename_in_path(path, old, new, flags, shadowed)
                + rename_in_expr(key, old, new, flags, shadowed)
        }
        ExprKind::Pop { target, path } => {
            let mut c = 0;
            if flags.callables && target == old && !shadowed.contains(target) {
                *target = new.to_string();
                c += 1;
            }
            c + rename_in_path(path, old, new, flags, shadowed)
        }
        ExprKind::ErrVal { code, detail } => {
            rename_in_expr(code, old, new, flags, shadowed)
                + detail
                    .as_mut()
                    .map(|d| rename_in_expr(d, old, new, flags, shadowed))
                    .unwrap_or(0)
        }
        ExprKind::Lambda { params, body } => {
            let mut inner = shadowed.clone();
            for p in params {
                inner.insert(p.clone());
            }
            rename_in_expr(body, old, new, flags, &inner)
        }
        ExprKind::If { cond, then_block, else_block } => {
            rename_in_expr(cond, old, new, flags, shadowed)
                + rename_in_block(then_block, old, new, flags, shadowed)
                + else_block
                    .as_mut()
                    .map(|eb| rename_in_block(eb, old, new, flags, shadowed))
                    .unwrap_or(0)
        }
        ExprKind::Match { subject, arms } => {
            rename_in_expr(subject, old, new, flags, shadowed)
                + arms
                    .iter_mut()
                    .map(|a| {
                        let mut arm_c = 0;
                        let mut inner = shadowed.clone();
                        match &mut a.pat {
                            MatchPat::Ok(b) | MatchPat::Err(b) | MatchPat::Some(b) => {
                                inner.insert(b.clone());
                            }
                            MatchPat::Variant { enum_name, bind, .. } => {
                                if flags.types && enum_name == old {
                                    *enum_name = new.to_string();
                                    arm_c += 1;
                                }
                                if let Some(b) = bind {
                                    if b != "_" {
                                        inner.insert(b.clone());
                                    }
                                }
                            }
                            _ => {}
                        }
                        arm_c + rename_in_expr(&mut a.body, old, new, flags, &inner)
                    })
                    .sum::<usize>()
        }
        ExprKind::Block(b) => rename_in_block(b, old, new, flags, shadowed),
        _ => 0,
    }
}

fn path_calls_symbol(path: &[PathSeg], sym: &str) -> bool {
    path.iter().any(|seg| match seg {
        PathSeg::Field(_) => false,
        PathSeg::Index(idx) => expr_calls_symbol(idx, sym),
    })
}

fn block_calls_symbol(b: &Block, sym: &str) -> bool {
    b.stmts.iter().any(|s| match s {
        Stmt::Let { value, .. } | Stmt::Ret { value, .. } | Stmt::Expr(value) => {
            expr_calls_symbol(value, sym)
        }
        Stmt::Assign { path, value, .. } | Stmt::Push { path, value, .. } => {
            path_calls_symbol(path, sym) || expr_calls_symbol(value, sym)
        }
        Stmt::IndexAssign { index, value, .. } => {
            expr_calls_symbol(index, sym) || expr_calls_symbol(value, sym)
        }
        Stmt::For { iter, body, .. } => expr_calls_symbol(iter, sym) || block_calls_symbol(body, sym),
        Stmt::While { cond, body, .. } => expr_calls_symbol(cond, sym) || block_calls_symbol(body, sym),
        Stmt::Break { .. } | Stmt::Continue { .. } => false,
    }) || b.tail.as_ref().map(|t| expr_calls_symbol(t, sym)).unwrap_or(false)
}

fn expr_calls_symbol(e: &Expr, sym: &str) -> bool {
    match &e.kind {
        ExprKind::Call { callee, args, .. } => {
            matches!(&callee.kind, ExprKind::Ident(n) if n == sym)
                || expr_calls_symbol(callee, sym)
                || args.iter().any(|a| expr_calls_symbol(&a.value, sym))
        }
        ExprKind::Try(x) | ExprKind::Unary { expr: x, .. } | ExprKind::Field { target: x, .. } => {
            expr_calls_symbol(x, sym)
        }
        ExprKind::Binary { left, right, .. } | ExprKind::Index { target: left, index: right } => {
            expr_calls_symbol(left, sym) || expr_calls_symbol(right, sym)
        }
        ExprKind::Slice { target, start, end } => {
            expr_calls_symbol(target, sym)
                || start.as_deref().map(|s| expr_calls_symbol(s, sym)).unwrap_or(false)
                || end.as_deref().map(|en| expr_calls_symbol(en, sym)).unwrap_or(false)
        }
        ExprKind::Remove { path, key, .. } => path_calls_symbol(path, sym) || expr_calls_symbol(key, sym),
        ExprKind::Pop { path, .. } => path_calls_symbol(path, sym),
        ExprKind::FStr(parts) => parts.iter().any(|p| match p {
            FStrPart::Expr(sub) => expr_calls_symbol(sub, sym),
            FStrPart::Lit(_) => false,
        }),
        ExprKind::List(xs) => xs.iter().any(|x| expr_calls_symbol(x, sym)),
        ExprKind::Record(fs) => fs.iter().any(|entry| match entry {
            RecordEntry::Field(_, v) | RecordEntry::Spread(v) => expr_calls_symbol(v, sym),
        }),
        ExprKind::Lambda { body, .. } => expr_calls_symbol(body, sym),
        ExprKind::If { cond, then_block, else_block } => {
            expr_calls_symbol(cond, sym)
                || block_calls_symbol(then_block, sym)
                || else_block.as_ref().map(|eb| block_calls_symbol(eb, sym)).unwrap_or(false)
        }
        ExprKind::Match { subject, arms } => {
            expr_calls_symbol(subject, sym) || arms.iter().any(|a| expr_calls_symbol(&a.body, sym))
        }
        ExprKind::Block(b) => block_calls_symbol(b, sym),
        _ => false,
    }
}

/// Lego Hot-Swap (`dado refactor swap`): swap `old_cell` -> `new_cell` inside a `wire`,
/// verifying full input & output slot compatibility and preserving sibling imports/wires!
pub fn swap_cell(
    prog: &mut Program,
    wire_name: &str,
    old_cell: &str,
    new_cell: &str,
    new_use_path: Option<&str>,
    apply: bool,
) -> JsonValue {
    swap_cell_with(
        prog,
        &dado_lang::loader::OsSourceLoader,
        wire_name,
        old_cell,
        new_cell,
        new_use_path,
        apply,
    )
}

pub fn swap_cell_with(
    prog: &mut Program,
    loader: &dyn dado_lang::loader::SourceLoader,
    wire_name: &str,
    old_cell: &str,
    new_cell: &str,
    new_use_path: Option<&str>,
    apply: bool,
) -> JsonValue {
    let Some((wire_path, _)) = prog
        .resolve_entry_or_unique_wire(wire_name)
        .and_then(|wk| prog.canon_wires.get(&wk).cloned())
        .or_else(|| prog.wires.get(wire_name).cloned())
    else {
        return serde_json::json!({"ok": false, "code": "SWP001", "msg": format!("wire '{}' not found", wire_name)});
    };
    let wire_sc = prog.scope_for(&wire_path);
    let Some((_, old_decl)) = wire_sc
        .and_then(|sc| sc.cells.get(old_cell))
        .and_then(|ck| prog.canon_cells.get(ck).cloned())
    else {
        return serde_json::json!({"ok": false, "code": "SWP002", "msg": format!("old cell '{}' not found", old_cell)});
    };

    // Load replacement cell strictly from `new_use_path` when given, or from `wire_sc` when omitted.
    let new_decl = if let Some(rel) = new_use_path {
        let full = match loader.resolve_use(&wire_path, rel) {
            Ok(p) => p,
            Err(e) => {
                return serde_json::json!({
                    "ok": false,
                    "code": "SWP_DIAG",
                    "msg": e
                });
            }
        };
        let sub_prog = dado_lang::loader::load_program_with(loader, &full);
        if !sub_prog.diags.is_empty() {
            return serde_json::json!({
                "ok": false,
                "code": "SWP_DIAG",
                "msg": format!("replacement module '{}' has syntax/load errors", rel),
                "diagnostics": sub_prog.diags
            });
        }
        match sub_prog
            .modules
            .get(&sub_prog.entry_file)
            .and_then(|m| m.cells.iter().find(|c| c.name == new_cell))
        {
            Some(d) => d.clone(),
            None => {
                return serde_json::json!({
                    "ok": false,
                    "code": "SWP003",
                    "msg": format!("replacement cell '{}' not found in '{}'", new_cell, rel)
                });
            }
        }
    } else if let Some((_, decl)) = wire_sc
        .and_then(|sc| sc.cells.get(new_cell))
        .and_then(|ck| prog.canon_cells.get(ck))
    {
        decl.clone()
    } else {
        return serde_json::json!({
            "ok": false,
            "code": "SWP003",
            "msg": format!("replacement cell '{}' not loaded; pass --use-path <path>", new_cell)
        });
    };

    // Full Lego slot compatibility check: input types + default preservation + output types!
    let old_in_map: BTreeMap<&str, (String, bool)> = old_decl
        .inputs
        .iter()
        .map(|f| (f.name.as_str(), (f.ty.display_compact(), f.default.is_some())))
        .collect();
    let new_out_map: BTreeMap<&str, String> = new_decl
        .outputs
        .iter()
        .map(|f| (f.name.as_str(), f.ty.display_compact()))
        .collect();

    let mut incompatibilities = Vec::new();
    for new_in in &new_decl.inputs {
        let new_ty = new_in.ty.display_compact();
        match old_in_map.get(new_in.name.as_str()) {
            Some((old_ty, old_has_def)) => {
                if old_ty != &new_ty {
                    incompatibilities.push(format!(
                        "input slot '{}' type mismatch: old={}, new={}",
                        new_in.name, old_ty, new_ty
                    ));
                }
                if *old_has_def
                    && new_in.default.is_none()
                    && !matches!(new_in.ty, TypeExpr::Optional(_))
                {
                    incompatibilities.push(format!(
                        "input slot '{}' dropped default value required by callers",
                        new_in.name
                    ));
                }
            }
            None => {
                if new_in.default.is_none() && !matches!(new_in.ty, TypeExpr::Optional(_)) {
                    incompatibilities.push(format!("new cell requires extra input '{}'", new_in.name));
                }
            }
        }
    }
    for old_out in &old_decl.outputs {
        match new_out_map.get(old_out.name.as_str()) {
            None => incompatibilities.push(format!("new cell missing output slot '{}'", old_out.name)),
            Some(nty) if *nty != old_out.ty.display_compact() => incompatibilities.push(format!(
                "output slot '{}' type mismatch: old={}, new={}",
                old_out.name,
                old_out.ty.display_compact(),
                nty
            )),
            _ => {}
        }
    }

    if !incompatibilities.is_empty() {
        return serde_json::json!({
            "ok": false,
            "code": "SWP_INCOMPAT",
            "wire": wire_name,
            "old_cell": old_cell,
            "new_cell": new_cell,
            "incompatibilities": incompatibilities
        });
    }

    let mut call_edits = 0usize;
    if let Some(m) = prog.modules.get_mut(&wire_path) {
        let old_used_elsewhere = m
            .wires
            .iter()
            .any(|w| w.name != wire_name && block_calls_symbol(&w.body, old_cell));

        if let Some(rel) = new_use_path {
            // Safely update imports without clobbering sibling symbols or sibling wires!
            let mut in_place_rewritten = false;
            if !old_used_elsewhere {
                for u in &mut m.uses {
                    if u.names.len() == 1 && u.names[0] == old_cell {
                        u.path = rel.to_string();
                        u.names[0] = new_cell.to_string();
                        in_place_rewritten = true;
                        break;
                    } else if u.names.iter().any(|n| n == old_cell) {
                        u.names.retain(|n| n != old_cell);
                        break;
                    }
                }
            }
            if !in_place_rewritten {
                if let Some(existing) = m.uses.iter_mut().find(|u| u.path == rel) {
                    if !existing.names.iter().any(|n| n == new_cell) {
                        existing.names.push(new_cell.to_string());
                    }
                } else {
                    m.uses.push(UseDecl {
                        path: rel.to_string(),
                        names: vec![new_cell.to_string()],
                        span: dado_lang::diag::Span::default(),
                    });
                }
            }
        }

        let swap_flags = RenameFlags {
            types: false,
            tagged_enum: false,
            callables: true,
        };
        for w in &mut m.wires {
            if w.name == wire_name {
                let mut shadowed = BTreeSet::new();
                for inp in &w.inputs {
                    shadowed.insert(inp.name.clone());
                }
                call_edits += rename_in_block(&mut w.body, old_cell, new_cell, swap_flags, &shadowed);
            }
        }
        if apply {
            let formatted = format_module(m);
            if let Err(e) = std::fs::write(&wire_path, formatted) {
                return serde_json::json!({"ok": false, "code": "SWP_IO", "msg": e.to_string()});
            }
        }
    }

    serde_json::json!({
        "ok": true,
        "op": "swap",
        "mode": if apply { "apply" } else { "preview" },
        "wire": wire_name,
        "old_cell": old_cell,
        "new_cell": new_cell,
        "slot_compatible": true,
        "call_edits": call_edits,
        "file": wire_path.display().to_string()
    })
}
