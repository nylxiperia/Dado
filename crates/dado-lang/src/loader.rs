use crate::ast::{CellDecl, EnumVariant, FnDecl, Module, TypeDecl, TypeExpr, WireDecl};
use crate::diag::{Diagnostic, RepairReceipt};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

/// Pure source-loading abstraction so `dado-lang` can run in-memory / WASM without requiring OS FS.
pub trait SourceLoader {
    fn canonicalize(&self, path: &Path) -> PathBuf;
    fn read_to_string(&self, path: &Path) -> Result<String, String>;
    fn resolve_use(&self, from_file: &Path, spec: &str) -> Result<PathBuf, String> {
        if spec.starts_with('@') {
            return Err(format!(
                "package import '{}' requires a dado.toml [packages] entry",
                spec
            ));
        }
        let base_dir = from_file.parent().unwrap_or_else(|| Path::new("."));
        Ok(base_dir.join(spec))
    }
}

/// Default OS filesystem loader convenience wrapper.
pub struct OsSourceLoader;

impl SourceLoader for OsSourceLoader {
    fn canonicalize(&self, path: &Path) -> PathBuf {
        std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
    }

    fn read_to_string(&self, path: &Path) -> Result<String, String> {
        std::fs::read_to_string(path).map_err(|e| e.to_string())
    }
}

/// Per-module lexical visibility table mapping unqualified names visible in that module
/// (local declarations + explicit `use` imports) to globally unique canonical symbol keys.
#[derive(Debug, Clone, Default)]
pub struct ModuleScope {
    pub types: BTreeMap<String, String>,
    pub fns: BTreeMap<String, String>,
    pub cells: BTreeMap<String, String>,
    pub wires: BTreeMap<String, String>,
    /// Resolved target module path for each `use` declaration in `module.uses` (by index).
    pub use_targets: Vec<Option<PathBuf>>,
}

impl ModuleScope {
    pub fn has_callable(&self, name: &str) -> bool {
        self.fns.contains_key(name) || self.cells.contains_key(name) || self.wires.contains_key(name)
    }

    pub fn lookup_callable(&self, name: &str) -> Option<&str> {
        self.fns
            .get(name)
            .or_else(|| self.cells.get(name))
            .or_else(|| self.wires.get(name))
            .map(|s| s.as_str())
    }
}

#[derive(Debug, Clone)]
pub struct Program {
    pub entry_file: PathBuf,
    pub modules: BTreeMap<PathBuf, Module>,
    /// Per-module lexical visibility scopes.
    pub scopes: BTreeMap<PathBuf, ModuleScope>,
    /// All type declarations keyed by canonical symbol key, with nested `TypeExpr::Named`
    /// already qualified using each type's declaring module scope.
    pub canon_types: BTreeMap<String, TypeDecl>,
    /// All pure fn declarations keyed by canonical symbol key.
    pub canon_fns: BTreeMap<String, (PathBuf, FnDecl)>,
    /// All cell declarations keyed by canonical symbol key.
    pub canon_cells: BTreeMap<String, (PathBuf, CellDecl)>,
    /// All wire declarations keyed by canonical symbol key.
    pub canon_wires: BTreeMap<String, (PathBuf, WireDecl)>,
    /// Flat compatibility maps (entry-module visible symbols prioritized, then non-colliding symbols).
    pub types: BTreeMap<String, TypeDecl>,
    pub fns: BTreeMap<String, FnDecl>,
    pub cells: BTreeMap<String, (PathBuf, CellDecl)>,
    pub wires: BTreeMap<String, (PathBuf, WireDecl)>,
    pub repairs: Vec<RepairReceipt>,
    pub diags: Vec<Diagnostic>,
}

fn norm_path_key(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('\\', "/");
    let stripped_owned;
    let stripped = if raw.len() >= 8 && raw.as_bytes()[..8].eq_ignore_ascii_case(b"//?/unc/") {
        stripped_owned = format!("//{}", &raw[8..]);
        stripped_owned.as_str()
    } else {
        raw.strip_prefix("//?/").unwrap_or(&raw)
    };
    let (prefix, body) = if stripped.len() >= 2 && stripped.as_bytes()[1] == b':' {
        let drive = &stripped[..2];
        let rest = &stripped[2..];
        if let Some(after_slash) = rest.strip_prefix('/') {
            (format!("{}/", drive), after_slash)
        } else {
            (drive.to_string(), rest)
        }
    } else if let Some(rest) = stripped.strip_prefix("//") {
        ("//".to_string(), rest)
    } else if let Some(rest) = stripped.strip_prefix('/') {
        ("/".to_string(), rest)
    } else {
        (String::new(), stripped)
    };
    let mut stack: Vec<&str> = Vec::new();
    for seg in body.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                if stack.last().is_some_and(|s| *s != "..") {
                    stack.pop();
                } else if prefix.is_empty() {
                    stack.push("..");
                }
            }
            s => stack.push(s),
        }
    }
    let joined = format!("{}{}", prefix, stack.join("/"));
    if cfg!(windows) {
        joined.to_lowercase()
    } else {
        joined
    }
}

impl Program {
    pub fn canon_key(path: &Path, name: &str) -> String {
        format!("{}::{}", path.display(), name)
    }

    pub fn short_sym_name(canon_key: &str) -> &str {
        canon_key
            .rsplit_once("::")
            .map(|(_, n)| n)
            .unwrap_or(canon_key)
    }

    pub fn qualify_type_expr(ty: &TypeExpr, scope: &ModuleScope) -> TypeExpr {
        match ty {
            TypeExpr::Named(n) => {
                let resolved = scope.types.get(n).cloned().unwrap_or_else(|| n.clone());
                TypeExpr::Named(resolved)
            }
            TypeExpr::List(inner) => TypeExpr::List(Box::new(Self::qualify_type_expr(inner, scope))),
            TypeExpr::Optional(inner) => {
                TypeExpr::Optional(Box::new(Self::qualify_type_expr(inner, scope)))
            }
            TypeExpr::Fallible(inner) => {
                TypeExpr::Fallible(Box::new(Self::qualify_type_expr(inner, scope)))
            }
            TypeExpr::Map(k, v) => TypeExpr::Map(
                Box::new(Self::qualify_type_expr(k, scope)),
                Box::new(Self::qualify_type_expr(v, scope)),
            ),
            TypeExpr::Record(fs) => TypeExpr::Record(
                fs.iter()
                    .map(|(k, v)| (k.clone(), Self::qualify_type_expr(v, scope)))
                    .collect(),
            ),
            TypeExpr::TaggedEnum(vs) => TypeExpr::TaggedEnum(
                vs.iter()
                    .map(|v| EnumVariant {
                        name: v.name.clone(),
                        payload: v.payload.as_ref().map(|p| Self::qualify_type_expr(p, scope)),
                    })
                    .collect(),
            ),
            other => other.clone(),
        }
    }

    pub fn scope_for(&self, path: &Path) -> Option<&ModuleScope> {
        self.scopes.get(path)
    }

    pub fn entry_scope(&self) -> Option<&ModuleScope> {
        self.scopes.get(&self.entry_file)
    }

    pub fn resolve_entry_or_unique_fn(&self, name: &str) -> Option<String> {
        if self.canon_fns.contains_key(name) {
            return Some(name.to_string());
        }
        if let Some(sc) = self.entry_scope() {
            if let Some(ck) = sc.fns.get(name) {
                return Some(ck.clone());
            }
        }
        let mut hits = self
            .canon_fns
            .iter()
            .filter(|(_, (_, f))| f.name == name)
            .map(|(ck, _)| ck.clone());
        let first = hits.next()?;
        if hits.next().is_none() {
            Some(first)
        } else {
            None
        }
    }

    pub fn resolve_entry_or_unique_cell(&self, name: &str) -> Option<String> {
        if self.canon_cells.contains_key(name) {
            return Some(name.to_string());
        }
        if let Some(sc) = self.entry_scope() {
            if let Some(ck) = sc.cells.get(name) {
                return Some(ck.clone());
            }
        }
        let mut hits = self
            .canon_cells
            .iter()
            .filter(|(_, (_, c))| c.name == name)
            .map(|(ck, _)| ck.clone());
        let first = hits.next()?;
        if hits.next().is_none() {
            Some(first)
        } else {
            None
        }
    }

    pub fn resolve_entry_or_unique_wire(&self, name: &str) -> Option<String> {
        if self.canon_wires.contains_key(name) {
            return Some(name.to_string());
        }
        if let Some(sc) = self.entry_scope() {
            if let Some(ck) = sc.wires.get(name) {
                return Some(ck.clone());
            }
        }
        let mut hits = self
            .canon_wires
            .iter()
            .filter(|(_, (_, w))| w.name == name)
            .map(|(ck, _)| ck.clone());
        let first = hits.next()?;
        if hits.next().is_none() {
            Some(first)
        } else {
            None
        }
    }

    fn empty(entry_file: PathBuf) -> Self {
        Self {
            entry_file,
            modules: BTreeMap::new(),
            scopes: BTreeMap::new(),
            canon_types: BTreeMap::new(),
            canon_fns: BTreeMap::new(),
            canon_cells: BTreeMap::new(),
            canon_wires: BTreeMap::new(),
            types: BTreeMap::new(),
            fns: BTreeMap::new(),
            cells: BTreeMap::new(),
            wires: BTreeMap::new(),
            repairs: Vec::new(),
            diags: Vec::new(),
        }
    }

    /// Construct a runnable `Program` directly from parsed/deserialized `Module` ASTs
    /// (enables self-hosted `.dado` compiler frontends to feed JSON ASTs directly into the Rust VM).
    pub fn from_modules(entry_file: PathBuf, modules: BTreeMap<PathBuf, Module>) -> Self {
        let mut prog = Self::empty(entry_file);
        prog.modules = modules;
        prog.finalize_scopes(None);
        prog
    }

    /// Zero-clone runtime-only constructor for precompiled bootstrap/embedded ASTs that are
    /// only executed by `Vm` (moves `fns`/`cells`/`wires`/`types` directly into `canon_*`
    /// without keeping 3x cloned AST copies in `modules` and flat compat maps).
    pub fn from_modules_runtime(entry_file: PathBuf, modules: BTreeMap<PathBuf, Module>) -> Self {
        let mut prog = Self::empty(entry_file);
        prog.finalize_scopes_moving(modules);
        prog
    }

    /// Like `from_modules`, but uses `loader` to resolve `@pkg` and relative `use` imports into
    /// exact module scopes.
    pub fn from_modules_with(
        entry_file: PathBuf,
        modules: BTreeMap<PathBuf, Module>,
        loader: &dyn SourceLoader,
    ) -> Self {
        let mut prog = Self::empty(entry_file);
        prog.modules = modules;
        prog.finalize_scopes(Some(loader));
        prog
    }

    pub fn rebuild_flat_compat(&mut self) {
        self.types.clear();
        self.fns.clear();
        self.cells.clear();
        self.wires.clear();

        if let Some(entry_sc) = self.scopes.get(&self.entry_file) {
            for (name, ck) in &entry_sc.types {
                if let Some(t) = self.canon_types.get(ck) {
                    self.types.insert(name.clone(), t.clone());
                }
            }
            for (name, ck) in &entry_sc.fns {
                if let Some((_, f)) = self.canon_fns.get(ck) {
                    self.fns.insert(name.clone(), f.clone());
                }
            }
            for (name, ck) in &entry_sc.cells {
                if let Some((p, c)) = self.canon_cells.get(ck) {
                    self.cells.insert(name.clone(), (p.clone(), c.clone()));
                }
            }
            for (name, ck) in &entry_sc.wires {
                if let Some((p, w)) = self.canon_wires.get(ck) {
                    self.wires.insert(name.clone(), (p.clone(), w.clone()));
                }
            }
        }

        for t in self.canon_types.values() {
            self.types.entry(t.name.clone()).or_insert_with(|| t.clone());
        }
        for (_, f) in self.canon_fns.values() {
            self.fns.entry(f.name.clone()).or_insert_with(|| f.clone());
        }
        for (p, c) in self.canon_cells.values() {
            self.cells
                .entry(c.name.clone())
                .or_insert_with(|| (p.clone(), c.clone()));
        }
        for (p, w) in self.canon_wires.values() {
            self.wires
                .entry(w.name.clone())
                .or_insert_with(|| (p.clone(), w.clone()));
        }
    }

    fn finalize_scopes(&mut self, loader: Option<&dyn SourceLoader>) {
        self.scopes.clear();
        self.canon_types.clear();
        self.canon_fns.clear();
        self.canon_cells.clear();
        self.canon_wires.clear();

        // Build normalized path lookup table for matching resolved use targets against loaded module keys.
        let mut norm_to_key: HashMap<String, PathBuf> = HashMap::new();
        for k in self.modules.keys() {
            norm_to_key.insert(norm_path_key(k), k.clone());
        }
        // Align entry_file with actual key in self.modules if casing/slashes differ.
        if !self.modules.contains_key(&self.entry_file) {
            if let Some(matched) = norm_to_key.get(&norm_path_key(&self.entry_file)) {
                self.entry_file = matched.clone();
            }
        }

        // Pass 1: Register each module's own top-level declarations and detect intra-module DUP001.
        for (path, module) in &self.modules {
            let file_s = path.display().to_string();
            let mut scope = ModuleScope::default();
            for t in &module.types {
                if scope.types.contains_key(&t.name) {
                    self.diags.push(Diagnostic::error(
                        "DUP001",
                        &file_s,
                        t.span,
                        format!("duplicate type definition '{}'", t.name),
                    ));
                } else {
                    let ck = Self::canon_key(path, &t.name);
                    scope.types.insert(t.name.clone(), ck);
                }
            }
            for f in &module.fns {
                if scope.has_callable(&f.name) {
                    self.diags.push(Diagnostic::error(
                        "DUP001",
                        &file_s,
                        f.span,
                        format!("duplicate fn definition '{}'", f.name),
                    ));
                } else {
                    let ck = Self::canon_key(path, &f.name);
                    scope.fns.insert(f.name.clone(), ck.clone());
                    self.canon_fns.insert(ck, (path.clone(), f.clone()));
                }
            }
            for c in &module.cells {
                if scope.has_callable(&c.name) {
                    self.diags.push(Diagnostic::error(
                        "DUP001",
                        &file_s,
                        c.span,
                        format!("duplicate cell definition '{}'", c.name),
                    ));
                } else {
                    let ck = Self::canon_key(path, &c.name);
                    scope.cells.insert(c.name.clone(), ck.clone());
                    self.canon_cells.insert(ck, (path.clone(), c.clone()));
                }
            }
            for w in &module.wires {
                if scope.has_callable(&w.name) {
                    self.diags.push(Diagnostic::error(
                        "DUP001",
                        &file_s,
                        w.span,
                        format!("duplicate wire definition '{}'", w.name),
                    ));
                } else {
                    let ck = Self::canon_key(path, &w.name);
                    scope.wires.insert(w.name.clone(), ck.clone());
                    self.canon_wires.insert(ck, (path.clone(), w.clone()));
                }
            }
            self.scopes.insert(path.clone(), scope);
        }

        // Pass 2: Resolve each module's `use` imports into its ModuleScope (checking MOD003 & DUP001).
        let mod_paths: Vec<PathBuf> = self.modules.keys().cloned().collect();
        for path in &mod_paths {
            let file_s = path.display().to_string();
            let uses = self.modules[path].uses.clone();
            let mut scope = self.scopes.remove(path).unwrap_or_default();
            for u in &uses {
                let resolved_target: Option<PathBuf> = {
                    let via_loader = loader.and_then(|l| {
                        let raw = l.resolve_use(path, &u.path).ok()?;
                        let canon = l.canonicalize(&raw);
                        if self.modules.contains_key(&canon) {
                            Some(canon)
                        } else {
                            norm_to_key
                                .get(&norm_path_key(&canon))
                                .or_else(|| norm_to_key.get(&norm_path_key(&raw)))
                                .cloned()
                        }
                    });
                    via_loader.or_else(|| {
                        if u.path.starts_with('@') {
                            return None;
                        }
                        let base_dir = path.parent().unwrap_or_else(|| Path::new("."));
                        let joined = base_dir.join(&u.path);
                        norm_to_key.get(&norm_path_key(&joined)).cloned()
                    })
                };
                scope.use_targets.push(resolved_target.clone());
                let Some(target_path) = resolved_target else {
                    continue;
                };
                let Some(dep_mod) = self.modules.get(&target_path) else {
                    continue;
                };
                for sym in &u.names {
                    let has_type = dep_mod.types.iter().any(|t| &t.name == sym);
                    let has_fn = dep_mod.fns.iter().any(|f| &f.name == sym);
                    let has_cell = dep_mod.cells.iter().any(|c| &c.name == sym);
                    let has_wire = dep_mod.wires.iter().any(|w| &w.name == sym);
                    if !has_type && !has_fn && !has_cell && !has_wire {
                        self.diags.push(Diagnostic::error(
                            "MOD003",
                            &file_s,
                            u.span,
                            format!("symbol '{}' not found in '{}'", sym, u.path),
                        ));
                        continue;
                    }
                    let target_ck = Self::canon_key(&target_path, sym);
                    if has_type {
                        if scope.types.contains_key(sym) {
                            self.diags.push(Diagnostic::error(
                                "DUP001",
                                &file_s,
                                u.span,
                                format!("duplicate imported type '{}'", sym),
                            ));
                        } else {
                            scope.types.insert(sym.clone(), target_ck.clone());
                        }
                    }
                    if has_fn {
                        if scope.has_callable(sym) {
                            self.diags.push(Diagnostic::error(
                                "DUP001",
                                &file_s,
                                u.span,
                                format!("duplicate imported fn '{}'", sym),
                            ));
                        } else {
                            scope.fns.insert(sym.clone(), target_ck.clone());
                        }
                    }
                    if has_cell {
                        if scope.has_callable(sym) {
                            self.diags.push(Diagnostic::error(
                                "DUP001",
                                &file_s,
                                u.span,
                                format!("duplicate imported cell '{}'", sym),
                            ));
                        } else {
                            scope.cells.insert(sym.clone(), target_ck.clone());
                        }
                    }
                    if has_wire {
                        if scope.has_callable(sym) {
                            self.diags.push(Diagnostic::error(
                                "DUP001",
                                &file_s,
                                u.span,
                                format!("duplicate imported wire '{}'", sym),
                            ));
                        } else {
                            scope.wires.insert(sym.clone(), target_ck);
                        }
                    }
                }
            }
            self.scopes.insert(path.clone(), scope);
        }

        // Pass 3: Populate canon_types with nested TypeExpr::Named qualified in each declaring module's scope.
        for (path, module) in &self.modules {
            let Some(scope) = self.scopes.get(path) else {
                continue;
            };
            for t in &module.types {
                let ck = Self::canon_key(path, &t.name);
                if !self.canon_types.contains_key(&ck) {
                    let mut qt = t.clone();
                    qt.ty = Self::qualify_type_expr(&t.ty, scope);
                    self.canon_types.insert(ck, qt);
                }
            }
        }

        self.rebuild_flat_compat();
    }

    fn finalize_scopes_moving(&mut self, mut modules: BTreeMap<PathBuf, Module>) {
        self.scopes.clear();
        self.canon_types.clear();
        self.canon_fns.clear();
        self.canon_cells.clear();
        self.canon_wires.clear();

        let mut norm_to_key: HashMap<String, PathBuf> = HashMap::with_capacity(modules.len());
        for k in modules.keys() {
            norm_to_key.insert(norm_path_key(k), k.clone());
        }
        if !modules.contains_key(&self.entry_file) {
            if let Some(matched) = norm_to_key.get(&norm_path_key(&self.entry_file)) {
                self.entry_file = matched.clone();
            }
        }

        // Preserve entry module's first wire/cell name in a lightweight stub for `CompiledProgram::compile`.
        let mut entry_stub = Module {
            file: String::new(),
            uses: Vec::new(),
            types: Vec::new(),
            fns: Vec::new(),
            cells: Vec::new(),
            wires: Vec::new(),
        };
        let mut has_entry = false;

        // Track per-module declared symbol sets & pending uses/types so we move all AST bodies once.
        let mut mod_uses: Vec<(PathBuf, Vec<crate::ast::UseDecl>)> = Vec::with_capacity(modules.len());
        let mut mod_types: Vec<(PathBuf, Vec<TypeDecl>)> = Vec::with_capacity(modules.len());
        let mut declared_syms: HashMap<PathBuf, (HashMap<String, u8>,)> =
            HashMap::with_capacity(modules.len());

        // Pass 1: Move fns/cells/wires directly into canon_* and register local scopes.
        for (path, mut module) in std::mem::take(&mut modules) {
            let file_s = path.display().to_string();
            let mut scope = ModuleScope::default();
            let mut decl_bits: HashMap<String, u8> = HashMap::new(); // bit0=type, 1=fn, 2=cell, 3=wire

            if path == self.entry_file {
                has_entry = true;
                entry_stub.file = module.file.clone();
                if let Some(w) = module.wires.first() {
                    entry_stub.wires.push(WireDecl {
                        name: w.name.clone(),
                        inputs: Vec::new(),
                        outputs: Vec::new(),
                        body: crate::ast::Block {
                            stmts: Vec::new(),
                            tail: None,
                            span: w.span,
                        },
                        span: w.span,
                    });
                } else if let Some(c) = module.cells.first() {
                    entry_stub.cells.push(CellDecl {
                        name: c.name.clone(),
                        caps: Vec::new(),
                        inputs: Vec::new(),
                        outputs: Vec::new(),
                        run: crate::ast::Block {
                            stmts: Vec::new(),
                            tail: None,
                            span: c.span,
                        },
                        span: c.span,
                    });
                }
            }

            for t in &module.types {
                if scope.types.contains_key(&t.name) {
                    self.diags.push(Diagnostic::error(
                        "DUP001",
                        &file_s,
                        t.span,
                        format!("duplicate type definition '{}'", t.name),
                    ));
                } else {
                    let ck = Self::canon_key(&path, &t.name);
                    scope.types.insert(t.name.clone(), ck);
                    *decl_bits.entry(t.name.clone()).or_insert(0) |= 1;
                }
            }
            for f in std::mem::take(&mut module.fns) {
                if scope.has_callable(&f.name) {
                    self.diags.push(Diagnostic::error(
                        "DUP001",
                        &file_s,
                        f.span,
                        format!("duplicate fn definition '{}'", f.name),
                    ));
                } else {
                    let ck = Self::canon_key(&path, &f.name);
                    *decl_bits.entry(f.name.clone()).or_insert(0) |= 2;
                    scope.fns.insert(f.name.clone(), ck.clone());
                    self.canon_fns.insert(ck, (path.clone(), f));
                }
            }
            for c in std::mem::take(&mut module.cells) {
                if scope.has_callable(&c.name) {
                    self.diags.push(Diagnostic::error(
                        "DUP001",
                        &file_s,
                        c.span,
                        format!("duplicate cell definition '{}'", c.name),
                    ));
                } else {
                    let ck = Self::canon_key(&path, &c.name);
                    *decl_bits.entry(c.name.clone()).or_insert(0) |= 4;
                    scope.cells.insert(c.name.clone(), ck.clone());
                    self.canon_cells.insert(ck, (path.clone(), c));
                }
            }
            for w in std::mem::take(&mut module.wires) {
                if scope.has_callable(&w.name) {
                    self.diags.push(Diagnostic::error(
                        "DUP001",
                        &file_s,
                        w.span,
                        format!("duplicate wire definition '{}'", w.name),
                    ));
                } else {
                    let ck = Self::canon_key(&path, &w.name);
                    *decl_bits.entry(w.name.clone()).or_insert(0) |= 8;
                    scope.wires.insert(w.name.clone(), ck.clone());
                    self.canon_wires.insert(ck, (path.clone(), w));
                }
            }
            mod_uses.push((path.clone(), std::mem::take(&mut module.uses)));
            mod_types.push((path.clone(), std::mem::take(&mut module.types)));
            declared_syms.insert(path.clone(), (decl_bits,));
            self.scopes.insert(path, scope);
        }

        if has_entry {
            self.modules.insert(self.entry_file.clone(), entry_stub);
        }

        // Pass 2: Resolve relative `use` imports into ModuleScope.
        for (path, uses) in mod_uses {
            let file_s = path.display().to_string();
            let mut scope = self.scopes.remove(&path).unwrap_or_default();
            for u in &uses {
                let resolved_target: Option<PathBuf> = if u.path.starts_with('@') {
                    None
                } else {
                    let base_dir = path.parent().unwrap_or_else(|| Path::new("."));
                    let joined = base_dir.join(&u.path);
                    norm_to_key.get(&norm_path_key(&joined)).cloned()
                };
                scope.use_targets.push(resolved_target.clone());
                let Some(target_path) = resolved_target else {
                    continue;
                };
                let Some((dep_bits,)) = declared_syms.get(&target_path) else {
                    continue;
                };
                for sym in &u.names {
                    let bits = dep_bits.get(sym).copied().unwrap_or(0);
                    if bits == 0 {
                        self.diags.push(Diagnostic::error(
                            "MOD003",
                            &file_s,
                            u.span,
                            format!("symbol '{}' not found in '{}'", sym, u.path),
                        ));
                        continue;
                    }
                    let target_ck = Self::canon_key(&target_path, sym);
                    if (bits & 1) != 0 {
                        if scope.types.contains_key(sym) {
                            self.diags.push(Diagnostic::error(
                                "DUP001",
                                &file_s,
                                u.span,
                                format!("duplicate imported type '{}'", sym),
                            ));
                        } else {
                            scope.types.insert(sym.clone(), target_ck.clone());
                        }
                    }
                    if (bits & 2) != 0 {
                        if scope.has_callable(sym) {
                            self.diags.push(Diagnostic::error(
                                "DUP001",
                                &file_s,
                                u.span,
                                format!("duplicate imported fn '{}'", sym),
                            ));
                        } else {
                            scope.fns.insert(sym.clone(), target_ck.clone());
                        }
                    }
                    if (bits & 4) != 0 {
                        if scope.has_callable(sym) {
                            self.diags.push(Diagnostic::error(
                                "DUP001",
                                &file_s,
                                u.span,
                                format!("duplicate imported cell '{}'", sym),
                            ));
                        } else {
                            scope.cells.insert(sym.clone(), target_ck.clone());
                        }
                    }
                    if (bits & 8) != 0 {
                        if scope.has_callable(sym) {
                            self.diags.push(Diagnostic::error(
                                "DUP001",
                                &file_s,
                                u.span,
                                format!("duplicate imported wire '{}'", sym),
                            ));
                        } else {
                            scope.wires.insert(sym.clone(), target_ck);
                        }
                    }
                }
            }
            self.scopes.insert(path, scope);
        }

        // Pass 3: Populate canon_types by moving TypeDecls.
        for (path, types) in mod_types {
            let Some(scope) = self.scopes.get(&path) else {
                continue;
            };
            for mut t in types {
                let ck = Self::canon_key(&path, &t.name);
                if !self.canon_types.contains_key(&ck) {
                    t.ty = Self::qualify_type_expr(&t.ty, scope);
                    self.canon_types.insert(ck, t);
                }
            }
        }
    }
}
