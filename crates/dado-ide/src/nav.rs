use dado_lang::abi::CapabilityRegistry;
use dado_lang::ast::*;
use dado_lang::loader::Program;
use serde::Serialize;
use serde_json::Value as JsonValue;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Serialize)]
pub struct CellMapInfo {
    pub id: String,
    pub file: String,
    pub line: usize,
    pub cap: Vec<String>,
    pub r#in: String,
    pub out: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProgramMap {
    pub entry: String,
    pub kind: String,
    pub types: Vec<String>,
    pub fns: Vec<String>,
    pub cells: Vec<CellMapInfo>,
    pub edges: Vec<String>,
}

pub fn extract_map(prog: &Program) -> ProgramMap {
    let entry_mod = prog.modules.get(&prog.entry_file);
    let types: Vec<String> = prog
        .modules
        .values()
        .flat_map(|m| m.types.iter())
        .map(|t| format!("{}={}", t.name, t.ty.display_compact()))
        .collect();
    let fns: Vec<String> = prog
        .modules
        .values()
        .flat_map(|m| m.fns.iter().map(|f| f.name.clone()))
        .collect();
    let cells: Vec<CellMapInfo> = prog
        .canon_cells
        .values()
        .map(|(p, c)| CellMapInfo {
            id: c.name.clone(),
            file: short_file(p),
            line: c.span.line,
            cap: c.caps.iter().map(|(n, _)| n.clone()).collect(),
            r#in: c
                .inputs
                .iter()
                .map(|f| format!("{}:{}", f.name, f.ty.display_compact()))
                .collect::<Vec<_>>()
                .join(","),
            out: c
                .outputs
                .iter()
                .map(|f| format!("{}:{}", f.name, f.ty.display_compact()))
                .collect::<Vec<_>>()
                .join(","),
        })
        .collect();

    if let Some(m) = entry_mod {
        if let Some(w) = m.wires.first() {
            let mut edges = Vec::new();
            let entry_wkey = Program::canon_key(&prog.entry_file, &w.name);
            let mut visited_wires = BTreeSet::new();
            visited_wires.insert(entry_wkey.clone());
            let mut queue: Vec<String> = vec![entry_wkey.clone()];
            while let Some(wkey) = queue.pop() {
                if let Some((wpath, cur_w)) = prog.canon_wires.get(&wkey) {
                    let Some(sc) = prog.scope_for(wpath) else {
                        continue;
                    };
                    let mut callable_units: BTreeSet<String> = sc.cells.keys().cloned().collect();
                    callable_units.extend(sc.wires.keys().cloned());
                    let prefix = if wkey == entry_wkey {
                        "in".to_string()
                    } else {
                        cur_w.name.clone()
                    };
                    let mut var_source: BTreeMap<String, String> = BTreeMap::new();
                    for inp in &cur_w.inputs {
                        var_source.insert(inp.name.clone(), format!("{}.{}", prefix, inp.name));
                    }
                    let before = edges.len();
                    collect_wire_edges(
                        &cur_w.body,
                        &callable_units,
                        &mut var_source,
                        "",
                        &mut edges,
                    );
                    for edge in &edges[before..] {
                        for (other_local, other_wkey) in &sc.wires {
                            if !visited_wires.contains(other_wkey)
                                && (edge.contains(&format!("->{}.", other_local))
                                    || edge.contains(&format!("->{}->", other_local))
                                    || edge.ends_with(&format!("->{}", other_local)))
                            {
                                visited_wires.insert(other_wkey.clone());
                                queue.push(other_wkey.clone());
                            }
                        }
                    }
                }
            }
            return ProgramMap {
                entry: w.name.clone(),
                kind: "wire".into(),
                types,
                fns,
                cells,
                edges,
            };
        }
        if let Some(c) = m.cells.first() {
            return ProgramMap {
                entry: c.name.clone(),
                kind: "cell".into(),
                types,
                fns,
                cells,
                edges: vec![format!("in->{}->out", c.name)],
            };
        }
    }

    ProgramMap {
        entry: "none".into(),
        kind: "empty".into(),
        types,
        fns,
        cells,
        edges: vec![],
    }
}

fn short_file(p: &std::path::Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| p.display().to_string())
}

fn collect_wire_edges(
    block: &Block,
    cell_names: &BTreeSet<String>,
    var_source: &mut BTreeMap<String, String>,
    edge_tag: &str,
    edges: &mut Vec<String>,
) {
    let arrow = if edge_tag.is_empty() {
        "->".to_string()
    } else {
        format!("-{}->", edge_tag)
    };
    for s in &block.stmts {
        match s {
            Stmt::Let { name, value, .. } => {
                if let Some(callee) = extract_cell_call_edges(value, cell_names, var_source, &arrow, edges) {
                    var_source.insert(name.clone(), callee);
                }
            }
            Stmt::Assign { name, path, value, .. } => {
                for seg in path {
                    if let PathSeg::Index(idx) = seg {
                        extract_cell_call_edges(idx, cell_names, var_source, &arrow, edges);
                    }
                }
                if let Some(callee) = extract_cell_call_edges(value, cell_names, var_source, &arrow, edges) {
                    if path.is_empty() {
                        var_source.insert(name.clone(), callee);
                    }
                }
            }
            Stmt::IndexAssign { index, value, .. } => {
                extract_cell_call_edges(index, cell_names, var_source, &arrow, edges);
                extract_cell_call_edges(value, cell_names, var_source, &arrow, edges);
            }
            Stmt::Push { path, value, .. } => {
                for seg in path {
                    if let PathSeg::Index(idx) = seg {
                        extract_cell_call_edges(idx, cell_names, var_source, &arrow, edges);
                    }
                }
                extract_cell_call_edges(value, cell_names, var_source, &arrow, edges);
            }
            Stmt::Ret { value, .. } => {
                if let Some(callee) = extract_cell_call_edges(value, cell_names, var_source, &arrow, edges) {
                    edges.push(format!("{}{}out", callee, arrow));
                } else {
                    extract_out_edges(value, var_source, &arrow, edges);
                }
            }
            Stmt::For { body, .. } | Stmt::While { body, .. } => {
                collect_wire_edges(body, cell_names, var_source, "*", edges)
            }
            Stmt::Break { .. } | Stmt::Continue { .. } => {}
            Stmt::Expr(e) => walk_wire_expr_for_branches(e, cell_names, var_source, edge_tag, edges),
        }
    }
    if let Some(tail) = &block.tail {
        if let Some(callee) = extract_cell_call_edges(tail, cell_names, var_source, &arrow, edges) {
            edges.push(format!("{}{}out", callee, arrow));
        } else {
            extract_out_edges(tail, var_source, &arrow, edges);
        }
    }
}

fn walk_wire_expr_for_branches(
    e: &Expr,
    cell_names: &BTreeSet<String>,
    var_source: &mut BTreeMap<String, String>,
    edge_tag: &str,
    edges: &mut Vec<String>,
) {
    match &e.kind {
        ExprKind::If { then_block, else_block, .. } => {
            collect_wire_edges(then_block, cell_names, var_source, "?", edges);
            if let Some(eb) = else_block {
                collect_wire_edges(eb, cell_names, var_source, "?", edges);
            }
        }
        ExprKind::Match { arms, .. } => {
            for a in arms {
                extract_cell_call_edges(&a.body, cell_names, var_source, "-?->", edges);
                extract_out_edges(&a.body, var_source, "-?->", edges);
            }
        }
        _ => {
            let arrow = if edge_tag.is_empty() { "->".to_string() } else { format!("-{}->", edge_tag) };
            extract_cell_call_edges(e, cell_names, var_source, &arrow, edges);
        }
    }
}

fn extract_cell_call_edges(
    e: &Expr,
    cell_names: &BTreeSet<String>,
    var_source: &BTreeMap<String, String>,
    arrow: &str,
    edges: &mut Vec<String>,
) -> Option<String> {
    match &e.kind {
        ExprKind::Try(inner) => extract_cell_call_edges(inner, cell_names, var_source, arrow, edges),
        ExprKind::Call { callee, args, .. } => {
            if let ExprKind::Ident(cname) = &callee.kind {
                if cell_names.contains(cname) {
                    for a in args {
                        let dst = a.name.as_deref().unwrap_or("arg");
                        if let Some(src) = expr_source_label(&a.value, var_source) {
                            edges.push(format!("{}{}{}.{}", src, arrow, cname, dst));
                        }
                    }
                    return Some(cname.clone());
                }
            }
            None
        }
        _ => None,
    }
}

fn extract_out_edges(e: &Expr, var_source: &BTreeMap<String, String>, arrow: &str, edges: &mut Vec<String>) {
    if let ExprKind::Record(fields) = &e.kind {
        for entry in fields {
            match entry {
                RecordEntry::Field(k, v) => {
                    if let Some(src) = expr_source_label(v, var_source) {
                        edges.push(format!("{}{}out.{}", src, arrow, k));
                    }
                }
                RecordEntry::Spread(v) => {
                    if let Some(src) = expr_source_label(v, var_source) {
                        edges.push(format!("{}{}out", src, arrow));
                    }
                }
            }
        }
    }
}

fn expr_source_label(e: &Expr, var_source: &BTreeMap<String, String>) -> Option<String> {
    match &e.kind {
        ExprKind::Ident(id) => var_source.get(id).cloned(),
        ExprKind::Field { target, field } => {
            if let ExprKind::Ident(id) = &target.kind {
                if let Some(base) = var_source.get(id) {
                    return Some(format!("{}.{}", base, field));
                }
            }
            None
        }
        _ => None,
    }
}

// ---------------- Go-to-Definition (`dado def`) ----------------

#[derive(Debug, Clone, Serialize)]
pub struct DefHit {
    pub kind: String,
    pub name: String,
    pub file: String,
    pub line: usize,
    pub col: usize,
    pub sig: String,
}

pub fn find_defs(prog: &Program, symbol: &str) -> JsonValue {
    let mut defs = Vec::new();

    // Support `unit.field` or `EnumType.Variant` lookup (e.g., `ranker.top`, `Expr.Int`)
    if let Some((unit, field)) = symbol.split_once('.') {
        for (path, m) in &prog.modules {
            let f = path.display().to_string();
            for t in &m.types {
                if t.name == unit {
                    if let TypeExpr::TaggedEnum(vs) = &t.ty {
                        for v in vs {
                            if v.name == field {
                                let sig = match &v.payload {
                                    Some(p) => format!("{}.{}({})", t.name, v.name, p.display_compact()),
                                    None => format!("{}.{}", t.name, v.name),
                                };
                                defs.push(DefHit {
                                    kind: "enum_variant".into(),
                                    name: symbol.into(),
                                    file: f.clone(),
                                    line: t.span.line.max(1),
                                    col: t.span.col.max(1),
                                    sig,
                                });
                            }
                        }
                    }
                }
            }
            for c in &m.cells {
                if c.name == unit {
                    for inp in &c.inputs {
                        if inp.name == field {
                            defs.push(DefHit {
                                kind: "cell_in".into(),
                                name: symbol.into(),
                                file: f.clone(),
                                line: inp.span.line.max(1),
                                col: inp.span.col.max(1),
                                sig: format!("{}: {}", inp.name, inp.ty.display_compact()),
                            });
                        }
                    }
                    for out in &c.outputs {
                        if out.name == field {
                            defs.push(DefHit {
                                kind: "cell_out".into(),
                                name: symbol.into(),
                                file: f.clone(),
                                line: out.span.line.max(1),
                                col: out.span.col.max(1),
                                sig: format!("{}: {}", out.name, out.ty.display_compact()),
                            });
                        }
                    }
                }
            }
            for w in &m.wires {
                if w.name == unit {
                    for inp in &w.inputs {
                        if inp.name == field {
                            defs.push(DefHit {
                                kind: "wire_in".into(),
                                name: symbol.into(),
                                file: f.clone(),
                                line: inp.span.line.max(1),
                                col: inp.span.col.max(1),
                                sig: format!("{}: {}", inp.name, inp.ty.display_compact()),
                            });
                        }
                    }
                    for out in &w.outputs {
                        if out.name == field {
                            defs.push(DefHit {
                                kind: "wire_out".into(),
                                name: symbol.into(),
                                file: f.clone(),
                                line: out.span.line.max(1),
                                col: out.span.col.max(1),
                                sig: format!("{}: {}", out.name, out.ty.display_compact()),
                            });
                        }
                    }
                }
            }
        }
    }

    for (path, m) in &prog.modules {
        let f = path.display().to_string();
        for t in &m.types {
            if t.name == symbol {
                defs.push(DefHit {
                    kind: "type".into(),
                    name: t.name.clone(),
                    file: f.clone(),
                    line: t.span.line.max(1),
                    col: t.span.col.max(1),
                    sig: format!("type {} = {}", t.name, t.ty.display_compact()),
                });
            }
        }
        for fun in &m.fns {
            if fun.name == symbol {
                let ps = fun
                    .params
                    .iter()
                    .map(|(n, ty)| format!("{}:{}", n, ty.display_compact()))
                    .collect::<Vec<_>>()
                    .join(",");
                defs.push(DefHit {
                    kind: "fn".into(),
                    name: fun.name.clone(),
                    file: f.clone(),
                    line: fun.span.line.max(1),
                    col: fun.span.col.max(1),
                    sig: format!("fn {}({})", fun.name, ps),
                });
            }
        }
        for c in &m.cells {
            if c.name == symbol {
                defs.push(DefHit {
                    kind: "cell".into(),
                    name: c.name.clone(),
                    file: f.clone(),
                    line: c.span.line.max(1),
                    col: c.span.col.max(1),
                    sig: format!(
                        "cell {} in({{{}}}) out({{{}}})",
                        c.name,
                        c.inputs.iter().map(|i| i.name.as_str()).collect::<Vec<_>>().join(","),
                        c.outputs.iter().map(|o| o.name.as_str()).collect::<Vec<_>>().join(",")
                    ),
                });
            }
        }
        for w in &m.wires {
            if w.name == symbol {
                defs.push(DefHit {
                    kind: "wire".into(),
                    name: w.name.clone(),
                    file: f.clone(),
                    line: w.span.line.max(1),
                    col: w.span.col.max(1),
                    sig: format!("wire {}", w.name),
                });
            }
        }
    }

    serde_json::json!({
        "ok": !defs.is_empty(),
        "symbol": symbol,
        "count": defs.len(),
        "defs": defs
    })
}

// ---------------- Find-All-References (`dado refs`) ----------------

#[derive(Debug, Clone, Serialize)]
pub struct RefHit {
    pub file: String,
    pub line: usize,
    pub context: String,
    pub kind: String,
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

pub fn find_refs(prog: &Program, symbol: &str) -> JsonValue {
    let entry_sc = prog.entry_scope();
    let target_type_key = entry_sc.and_then(|sc| sc.types.get(symbol).cloned());
    let target_callable_key = entry_sc.and_then(|sc| sc.lookup_callable(symbol).map(|s| s.to_string()));
    let scoped_filter = target_type_key.is_some() || target_callable_key.is_some();

    let mut hits = Vec::new();
    for (path, m) in &prog.modules {
        let f = path.display().to_string();
        let sc_opt = prog.scope_for(path);
        let mod_type_key = sc_opt.and_then(|sc| sc.types.get(symbol).cloned());
        let mod_callable_key = sc_opt.and_then(|sc| sc.lookup_callable(symbol).map(|s| s.to_string()));

        let match_t = target_type_key.is_some() && mod_type_key == target_type_key;
        let match_c = target_callable_key.is_some() && mod_callable_key == target_callable_key;
        if scoped_filter && !match_t && !match_c {
            continue;
        }

        let has_t = mod_type_key.is_some();
        let has_c = mod_callable_key.is_some();
        let search_types = if scoped_filter { match_t } else { has_t };
        let search_callables = if scoped_filter { match_c } else { has_c };
        let is_tagged_enum = search_types
            && mod_type_key
                .as_deref()
                .is_some_and(|tk| resolves_to_tagged_enum(tk, &prog.canon_types));
        let flags = RefSearchFlags {
            types: search_types,
            callables: search_callables,
            is_tagged_enum,
        };

        for (u_idx, u) in m.uses.iter().enumerate() {
            if u.names.iter().any(|n| n == symbol) {
                if scoped_filter {
                    let target_path_opt = sc_opt.and_then(|sc| sc.use_targets.get(u_idx)).and_then(|o| o.as_ref());
                    let matches_target = target_path_opt.is_some_and(|tp| {
                        let ck = Program::canon_key(tp, symbol);
                        target_type_key.as_deref() == Some(ck.as_str())
                            || target_callable_key.as_deref() == Some(ck.as_str())
                    });
                    if !matches_target {
                        continue;
                    }
                }
                hits.push(RefHit {
                    file: f.clone(),
                    line: u.span.line,
                    context: "module".into(),
                    kind: "use_import".into(),
                });
            }
        }
        if flags.types {
            for t in &m.types {
                collect_type_refs(&t.ty, symbol, &f, t.span.line, &format!("type:{}", t.name), &mut hits);
            }
        }
        for fun in &m.fns {
            let ctx = format!("fn:{}", fun.name);
            let mut shadowed = BTreeSet::new();
            for (pname, pty) in &fun.params {
                shadowed.insert(pname.clone());
                if flags.types {
                    collect_type_refs(pty, symbol, &f, fun.span.line, &ctx, &mut hits);
                }
            }
            if flags.types {
                if let Some(rt) = &fun.ret_ty {
                    collect_type_refs(rt, symbol, &f, fun.span.line, &ctx, &mut hits);
                }
            }
            collect_block_refs(&fun.body, symbol, flags, &shadowed, &f, &ctx, &mut hits);
        }
        for c in &m.cells {
            let ctx = format!("cell:{}", c.name);
            let mut shadowed = BTreeSet::new();
            for inp in &c.inputs {
                if flags.types {
                    collect_type_refs(&inp.ty, symbol, &f, inp.span.line, &ctx, &mut hits);
                }
                if let Some(d) = &inp.default {
                    collect_expr_refs(d, symbol, flags, &shadowed, &f, &ctx, &mut hits);
                }
                shadowed.insert(inp.name.clone());
            }
            if flags.types {
                for out in &c.outputs {
                    collect_type_refs(&out.ty, symbol, &f, out.span.line, &ctx, &mut hits);
                }
            }
            collect_block_refs(&c.run, symbol, flags, &shadowed, &f, &ctx, &mut hits);
        }
        for w in &m.wires {
            let ctx = format!("wire:{}", w.name);
            let mut shadowed = BTreeSet::new();
            for inp in &w.inputs {
                if flags.types {
                    collect_type_refs(&inp.ty, symbol, &f, inp.span.line, &ctx, &mut hits);
                }
                if let Some(d) = &inp.default {
                    collect_expr_refs(d, symbol, flags, &shadowed, &f, &ctx, &mut hits);
                }
                shadowed.insert(inp.name.clone());
            }
            if flags.types {
                for out in &w.outputs {
                    collect_type_refs(&out.ty, symbol, &f, out.span.line, &ctx, &mut hits);
                }
            }
            collect_block_refs(&w.body, symbol, flags, &shadowed, &f, &ctx, &mut hits);
        }
    }

    const MAX_REFS: usize = 50;
    let total = hits.len();
    let truncated = total.saturating_sub(MAX_REFS);
    hits.truncate(MAX_REFS);
    serde_json::json!({
        "ok": true,
        "symbol": symbol,
        "count": total,
        "truncated": truncated,
        "refs": hits
    })
}

fn collect_type_refs(ty: &TypeExpr, sym: &str, file: &str, line: usize, ctx: &str, out: &mut Vec<RefHit>) {
    match ty {
        TypeExpr::Named(n) if n == sym => out.push(RefHit {
            file: file.into(),
            line,
            context: ctx.into(),
            kind: "type_ref".into(),
        }),
        TypeExpr::List(t) | TypeExpr::Optional(t) | TypeExpr::Fallible(t) => {
            collect_type_refs(t, sym, file, line, ctx, out)
        }
        TypeExpr::Map(k, v) => {
            collect_type_refs(k, sym, file, line, ctx, out);
            collect_type_refs(v, sym, file, line, ctx, out);
        }
        TypeExpr::Record(fs) => {
            for (_, t) in fs {
                collect_type_refs(t, sym, file, line, ctx, out);
            }
        }
        TypeExpr::TaggedEnum(vs) => {
            for v in vs {
                if let Some(p) = &v.payload {
                    collect_type_refs(p, sym, file, line, ctx, out);
                }
            }
        }
        _ => {}
    }
}

#[derive(Copy, Clone)]
struct RefSearchFlags {
    types: bool,
    callables: bool,
    is_tagged_enum: bool,
}

#[allow(clippy::too_many_arguments)]
fn collect_path_refs(
    path: &[PathSeg],
    sym: &str,
    flags: RefSearchFlags,
    shadowed: &BTreeSet<String>,
    file: &str,
    ctx: &str,
    out: &mut Vec<RefHit>,
) {
    for seg in path {
        if let PathSeg::Index(idx) = seg {
            collect_expr_refs(idx, sym, flags, shadowed, file, ctx, out);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn collect_block_refs(
    b: &Block,
    sym: &str,
    flags: RefSearchFlags,
    outer_shadowed: &BTreeSet<String>,
    file: &str,
    ctx: &str,
    out: &mut Vec<RefHit>,
) {
    let mut shadowed = outer_shadowed.clone();
    for s in &b.stmts {
        match s {
            Stmt::Let { name, ty, value, span, .. } => {
                if flags.types {
                    if let Some(t) = ty {
                        collect_type_refs(t, sym, file, span.line, ctx, out);
                    }
                }
                collect_expr_refs(value, sym, flags, &shadowed, file, ctx, out);
                shadowed.insert(name.clone());
            }
            Stmt::Assign { name, path, value, span } => {
                if flags.callables && name == sym && !shadowed.contains(name) {
                    out.push(RefHit {
                        file: file.into(),
                        line: span.line,
                        context: ctx.into(),
                        kind: "ident_ref".into(),
                    });
                }
                collect_path_refs(path, sym, flags, &shadowed, file, ctx, out);
                collect_expr_refs(value, sym, flags, &shadowed, file, ctx, out);
            }
            Stmt::Push { target, path, value, span } => {
                if flags.callables && target == sym && !shadowed.contains(target) {
                    out.push(RefHit {
                        file: file.into(),
                        line: span.line,
                        context: ctx.into(),
                        kind: "ident_ref".into(),
                    });
                }
                collect_path_refs(path, sym, flags, &shadowed, file, ctx, out);
                collect_expr_refs(value, sym, flags, &shadowed, file, ctx, out);
            }
            Stmt::Ret { value, .. } => {
                collect_expr_refs(value, sym, flags, &shadowed, file, ctx, out)
            }
            Stmt::IndexAssign { target, index, value, span } => {
                if flags.callables && target == sym && !shadowed.contains(target) {
                    out.push(RefHit {
                        file: file.into(),
                        line: span.line,
                        context: ctx.into(),
                        kind: "ident_ref".into(),
                    });
                }
                collect_expr_refs(index, sym, flags, &shadowed, file, ctx, out);
                collect_expr_refs(value, sym, flags, &shadowed, file, ctx, out);
            }
            Stmt::For { var, iter, body, .. } => {
                collect_expr_refs(iter, sym, flags, &shadowed, file, ctx, out);
                let mut inner = shadowed.clone();
                inner.insert(var.clone());
                collect_block_refs(body, sym, flags, &inner, file, ctx, out);
            }
            Stmt::While { cond, body, .. } => {
                collect_expr_refs(cond, sym, flags, &shadowed, file, ctx, out);
                collect_block_refs(body, sym, flags, &shadowed, file, ctx, out);
            }
            Stmt::Break { .. } | Stmt::Continue { .. } => {}
            Stmt::Expr(e) => collect_expr_refs(e, sym, flags, &shadowed, file, ctx, out),
        }
    }
    if let Some(t) = &b.tail {
        collect_expr_refs(t, sym, flags, &shadowed, file, ctx, out);
    }
}

#[allow(clippy::too_many_arguments)]
fn collect_expr_refs(
    e: &Expr,
    sym: &str,
    flags: RefSearchFlags,
    shadowed: &BTreeSet<String>,
    file: &str,
    ctx: &str,
    out: &mut Vec<RefHit>,
) {
    match &e.kind {
        ExprKind::Ident(n) if flags.callables && n == sym && !shadowed.contains(n) => out.push(RefHit {
            file: file.into(),
            line: e.span.line,
            context: ctx.into(),
            kind: "ident_ref".into(),
        }),
        ExprKind::Call { callee, type_arg, args } => {
            if flags.types {
                if let Some(ta) = type_arg {
                    collect_type_refs(ta, sym, file, e.span.line, ctx, out);
                }
            }
            match &callee.kind {
                ExprKind::Ident(n) => {
                    if flags.callables && n == sym && !shadowed.contains(n) {
                        out.push(RefHit {
                            file: file.into(),
                            line: e.span.line,
                            context: ctx.into(),
                            kind: "call".into(),
                        });
                    }
                }
                ExprKind::Field { target, .. } if matches!(&target.kind, ExprKind::Ident(_)) => {
                    if let ExprKind::Ident(n) = &target.kind {
                        if flags.is_tagged_enum && n == sym && !shadowed.contains(n) {
                            out.push(RefHit {
                                file: file.into(),
                                line: e.span.line,
                                context: ctx.into(),
                                kind: "type_ref".into(),
                            });
                        }
                    }
                }
                _ => collect_expr_refs(callee, sym, flags, shadowed, file, ctx, out),
            }
            for a in args {
                collect_expr_refs(&a.value, sym, flags, shadowed, file, ctx, out);
            }
        }
        ExprKind::FStr(parts) => {
            for p in parts {
                if let FStrPart::Expr(sub) = p {
                    collect_expr_refs(sub, sym, flags, shadowed, file, ctx, out);
                }
            }
        }
        ExprKind::List(xs) => xs.iter().for_each(|x| collect_expr_refs(x, sym, flags, shadowed, file, ctx, out)),
        ExprKind::Record(fs) => fs.iter().for_each(|entry| match entry {
            RecordEntry::Field(_, v) | RecordEntry::Spread(v) => {
                collect_expr_refs(v, sym, flags, shadowed, file, ctx, out)
            }
        }),
        ExprKind::Unary { expr, .. } | ExprKind::Try(expr) => collect_expr_refs(expr, sym, flags, shadowed, file, ctx, out),
        ExprKind::Binary { left, right, .. } => {
            collect_expr_refs(left, sym, flags, shadowed, file, ctx, out);
            collect_expr_refs(right, sym, flags, shadowed, file, ctx, out);
        }
        ExprKind::Field { target, .. } => {
            if let ExprKind::Ident(n) = &target.kind {
                if flags.is_tagged_enum && n == sym && !shadowed.contains(n) {
                    out.push(RefHit {
                        file: file.into(),
                        line: e.span.line,
                        context: ctx.into(),
                        kind: "type_ref".into(),
                    });
                    return;
                }
            }
            collect_expr_refs(target, sym, flags, shadowed, file, ctx, out);
        }
        ExprKind::Index { target, index } => {
            collect_expr_refs(target, sym, flags, shadowed, file, ctx, out);
            collect_expr_refs(index, sym, flags, shadowed, file, ctx, out);
        }
        ExprKind::Slice { target, start, end } => {
            collect_expr_refs(target, sym, flags, shadowed, file, ctx, out);
            if let Some(s) = start {
                collect_expr_refs(s, sym, flags, shadowed, file, ctx, out);
            }
            if let Some(en) = end {
                collect_expr_refs(en, sym, flags, shadowed, file, ctx, out);
            }
        }
        ExprKind::Pop { target, path } => {
            if flags.callables && target == sym && !shadowed.contains(target) {
                out.push(RefHit {
                    file: file.into(),
                    line: e.span.line,
                    context: ctx.into(),
                    kind: "ident_ref".into(),
                });
            }
            collect_path_refs(path, sym, flags, shadowed, file, ctx, out);
        }
        ExprKind::Remove { target, path, key } => {
            if flags.callables && target == sym && !shadowed.contains(target) {
                out.push(RefHit {
                    file: file.into(),
                    line: e.span.line,
                    context: ctx.into(),
                    kind: "ident_ref".into(),
                });
            }
            collect_path_refs(path, sym, flags, shadowed, file, ctx, out);
            collect_expr_refs(key, sym, flags, shadowed, file, ctx, out);
        }
        ExprKind::ErrVal { code, detail } => {
            collect_expr_refs(code, sym, flags, shadowed, file, ctx, out);
            if let Some(d) = detail {
                collect_expr_refs(d, sym, flags, shadowed, file, ctx, out);
            }
        }
        ExprKind::Lambda { params, body } => {
            let mut inner = shadowed.clone();
            for p in params {
                inner.insert(p.clone());
            }
            collect_expr_refs(body, sym, flags, &inner, file, ctx, out);
        }
        ExprKind::If { cond, then_block, else_block } => {
            collect_expr_refs(cond, sym, flags, shadowed, file, ctx, out);
            collect_block_refs(then_block, sym, flags, shadowed, file, ctx, out);
            if let Some(eb) = else_block {
                collect_block_refs(eb, sym, flags, shadowed, file, ctx, out);
            }
        }
        ExprKind::Match { subject, arms } => {
            collect_expr_refs(subject, sym, flags, shadowed, file, ctx, out);
            for a in arms {
                let mut inner = shadowed.clone();
                match &a.pat {
                    MatchPat::Ok(b) | MatchPat::Err(b) | MatchPat::Some(b) => {
                        inner.insert(b.clone());
                    }
                    MatchPat::Variant { enum_name, bind, .. } => {
                        if flags.types && enum_name == sym {
                            out.push(RefHit {
                                file: file.into(),
                                line: a.span.line,
                                context: ctx.into(),
                                kind: "match_pat".into(),
                            });
                        }
                        if let Some(b) = bind {
                            if b != "_" {
                                inner.insert(b.clone());
                            }
                        }
                    }
                    _ => {}
                }
                collect_expr_refs(&a.body, sym, flags, &inner, file, ctx, out);
            }
        }
        ExprKind::Block(b) => collect_block_refs(b, sym, flags, shadowed, file, ctx, out),
        _ => {}
    }
}

// ---------------- Hover / Contract Introspection (`dado inspect`) ----------------

pub fn inspect_symbol(prog: &Program, registry: &dyn CapabilityRegistry, symbol: &str) -> JsonValue {
    // 1. Capability pack op (e.g. `fs.write`)
    if let Some((pack, op)) = symbol.split_once('.') {
        if let Some(spec) = registry.lookup_op(pack, op) {
            return serde_json::json!({
                "ok": true,
                "kind": "cap_op",
                "name": symbol,
                "cap": spec.cap,
                "effect": spec.effect,
                "params": spec.params,
                "optional_params": spec.optional_params,
                "pipe_param": spec.pipe_param,
                "fallible": spec.fallible,
                "sig": spec.sig_doc
            });
        }
    }

    // 2. Cell contract
    if let Some((path, c)) = prog.cells.get(symbol) {
        let inputs: Vec<JsonValue> = c
            .inputs
            .iter()
            .map(|f| serde_json::json!({"name": f.name, "type": f.ty.display_compact(), "has_default": f.default.is_some()}))
            .collect();
        let outputs: Vec<JsonValue> = c
            .outputs
            .iter()
            .map(|f| serde_json::json!({"name": f.name, "type": f.ty.display_compact()}))
            .collect();
        return serde_json::json!({
            "ok": true,
            "kind": "cell",
            "name": c.name,
            "file": path.display().to_string(),
            "line": c.span.line,
            "caps": c.caps.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>(),
            "in": inputs,
            "out": outputs
        });
    }

    // 3. Wire contract
    if let Some((path, w)) = prog.wires.get(symbol) {
        let inputs: Vec<JsonValue> = w
            .inputs
            .iter()
            .map(|f| serde_json::json!({"name": f.name, "type": f.ty.display_compact(), "has_default": f.default.is_some()}))
            .collect();
        let outputs: Vec<JsonValue> = w
            .outputs
            .iter()
            .map(|f| serde_json::json!({"name": f.name, "type": f.ty.display_compact()}))
            .collect();
        return serde_json::json!({
            "ok": true,
            "kind": "wire",
            "name": w.name,
            "file": path.display().to_string(),
            "line": w.span.line,
            "in": inputs,
            "out": outputs
        });
    }

    // 4. Type definition
    if let Some(t) = prog.types.get(symbol) {
        let type_file = prog
            .entry_scope()
            .and_then(|sc| sc.types.get(symbol))
            .and_then(|ck| {
                prog.modules
                    .keys()
                    .find(|p| Program::canon_key(p, symbol) == *ck)
            })
            .or_else(|| {
                prog.modules
                    .iter()
                    .find(|(_, m)| m.types.iter().any(|td| td.name == symbol))
                    .map(|(p, _)| p)
            })
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        return serde_json::json!({
            "ok": true,
            "kind": "type",
            "name": t.name,
            "file": type_file,
            "line": t.span.line.max(1),
            "def": t.ty.display_compact()
        });
    }

    // 5. Pure fn definition
    let fn_hit = prog
        .entry_scope()
        .and_then(|sc| sc.fns.get(symbol))
        .and_then(|ck| prog.canon_fns.get(ck))
        .or_else(|| prog.canon_fns.values().find(|(_, f)| f.name == symbol));
    if let Some((path, f)) = fn_hit {
        return serde_json::json!({
            "ok": true,
            "kind": "fn",
            "name": f.name,
            "file": path.display().to_string(),
            "line": f.span.line.max(1),
            "params": f.params.iter().map(|(n, ty)| format!("{}:{}", n, ty.display_compact())).collect::<Vec<_>>(),
            "ret": f.ret_ty.as_ref().map(|t| t.display_compact())
        });
    }

    serde_json::json!({
        "ok": false,
        "code": "IDE_NOT_FOUND",
        "symbol": symbol,
        "msg": format!("symbol '{}' not found in loaded program or capability registry", symbol)
    })
}
