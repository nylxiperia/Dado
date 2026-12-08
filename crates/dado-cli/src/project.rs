use dado_cli::runtime::{
    CompositeHost, LoadedSidecar, MAX_INVOKE_TIMEOUT_MS, MIN_INVOKE_TIMEOUT_MS, MockStore,
    RunMode, RuntimeHost, RuntimeRegistry, SidecarConfig, probe_sidecar_manifest,
};
use dado_lang::abi::{CapabilityRegistry, CompositeRegistry};
use dado_lang::loader::SourceLoader;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ExternBuildConfig {
    #[serde(default)]
    pub c_sources: Vec<String>,
    #[serde(default)]
    pub include_dirs: Vec<String>,
    #[serde(default)]
    pub link_libs: Vec<String>,
}

impl ExternBuildConfig {
    pub fn is_empty(&self) -> bool {
        self.c_sources.is_empty()
            && self.include_dirs.is_empty()
            && self.link_libs.is_empty()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResolvedExternBuild {
    pub c_sources: Vec<PathBuf>,
    pub include_dirs: Vec<PathBuf>,
    pub link_libs: Vec<String>,
}

impl ResolvedExternBuild {
    #[allow(dead_code)]
    pub fn is_empty(&self) -> bool {
        self.c_sources.is_empty()
            && self.include_dirs.is_empty()
            && self.link_libs.is_empty()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DadoManifest {
    #[serde(default)]
    pub project: ProjectMeta,
    #[serde(default)]
    pub packages: BTreeMap<String, PackageEntry>,
    #[serde(default)]
    pub capabilities: BTreeMap<String, CapabilityEntry>,
    #[serde(default, rename = "extern", skip_serializing_if = "ExternBuildConfig::is_empty")]
    pub extern_cfg: ExternBuildConfig,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProjectMeta {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub entry: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackageEntry {
    pub path: String,
    #[serde(default)]
    pub entry: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CapabilityEntry {
    pub sidecar: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct ProjectContext {
    pub manifest_path: Option<PathBuf>,
    pub manifest_dir: PathBuf,
    pub manifest: DadoManifest,
    pub sidecars: Vec<LoadedSidecar>,
}

impl ProjectContext {
    pub fn empty(base_dir: PathBuf) -> Self {
        Self {
            manifest_path: None,
            manifest_dir: base_dir,
            manifest: DadoManifest::default(),
            sidecars: Vec::new(),
        }
    }

    pub fn discover_for_file(file: &Path) -> Result<Self, String> {
        let abs = std::fs::canonicalize(file).unwrap_or_else(|_| {
            if file.is_absolute() {
                file.to_path_buf()
            } else {
                std::env::current_dir()
                    .unwrap_or_else(|_| PathBuf::from("."))
                    .join(file)
            }
        });
        let start_dir = if abs.is_dir() {
            abs
        } else {
            abs.parent()
                .map(|p| p.to_path_buf())
                .unwrap_or_else(|| PathBuf::from("."))
        };
        Self::discover_from_dir(&start_dir)
    }

    pub fn discover_from_dir(start_dir: &Path) -> Result<Self, String> {
        let mut cur = Some(start_dir);
        while let Some(dir) = cur {
            let candidate = dir.join("dado.toml");
            if candidate.is_file() {
                return Self::load_manifest_file(&candidate);
            }
            cur = dir.parent();
        }
        Ok(Self::empty(start_dir.to_path_buf()))
    }

    pub fn load_manifest_file(manifest_path: &Path) -> Result<Self, String> {
        let raw = std::fs::read_to_string(manifest_path)
            .map_err(|e| format!("cannot read '{}': {}", manifest_path.display(), e))?;
        let manifest: DadoManifest = toml::from_str(&raw)
            .map_err(|e| format!("invalid dado.toml '{}': {}", manifest_path.display(), e))?;
        let manifest_dir = manifest_path
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| PathBuf::from("."));

        let mut sidecars = Vec::new();
        for (alias, cap_cfg) in &manifest.capabilities {
            if let Some(ms) = cap_cfg.timeout_ms {
                if ms < MIN_INVOKE_TIMEOUT_MS || ms > MAX_INVOKE_TIMEOUT_MS {
                    return Err(format!(
                        "capability '{}' timeout_ms {} out of range ({}..={})",
                        alias, ms, MIN_INVOKE_TIMEOUT_MS, MAX_INVOKE_TIMEOUT_MS
                    ));
                }
            }
            let bin = resolve_path(&manifest_dir, &cap_cfg.sidecar);
            let (sm, specs) = probe_sidecar_manifest(
                &bin,
                &cap_cfg.args,
                Some(&manifest_dir),
                Some(alias.as_str()),
            )?;
            sidecars.push(LoadedSidecar {
                config: SidecarConfig {
                    alias: alias.clone(),
                    bin,
                    args: cap_cfg.args.clone(),
                    cwd: Some(manifest_dir.clone()),
                    timeout_ms: cap_cfg.timeout_ms,
                },
                manifest: sm,
                op_specs: specs,
            });
        }

        Ok(Self {
            manifest_path: Some(manifest_path.to_path_buf()),
            manifest_dir,
            manifest,
            sidecars,
        })
    }

    pub fn build_registry(&self) -> Result<CompositeRegistry, String> {
        let mut reg = CompositeRegistry::new(Box::new(RuntimeRegistry::new()));
        for ls in &self.sidecars {
            reg.add_pack(ls.manifest.pack.clone(), ls.op_specs.clone())?;
        }
        Ok(reg)
    }

    pub fn build_host(
        &self,
        mode: RunMode,
        mocks: MockStore,
    ) -> Result<CompositeHost, String> {
        let rt_host = RuntimeHost::new(mode, mocks);
        CompositeHost::new(rt_host, self.sidecars.clone())
    }

    pub fn source_loader(&self) -> PackageSourceLoader {
        PackageSourceLoader {
            manifest_dir: self.manifest_dir.clone(),
            packages: self.manifest.packages.clone(),
        }
    }

    pub fn sidecar_pack_names(&self) -> Vec<String> {
        self.sidecars.iter().map(|s| s.manifest.pack.clone()).collect()
    }

    pub fn is_package_module(&self, path: &Path) -> bool {
        let canon_p = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        for pkg in self.manifest.packages.values() {
            let raw_root = resolve_path(&self.manifest_dir, &pkg.path);
            let canon_root = std::fs::canonicalize(&raw_root).unwrap_or(raw_root);
            if canon_p == canon_root || canon_p.starts_with(&canon_root) {
                return true;
            }
        }
        false
    }

    /// Collect and strictly validate `[extern]` C build inputs from the project manifest
    /// and any `@pkg` dependency whose modules appear in `loaded_files`.
    pub fn collect_extern_build_inputs(
        &self,
        loaded_files: &[PathBuf],
    ) -> Result<ResolvedExternBuild, String> {
        let mut sources_to_collect: Vec<(PathBuf, ExternBuildConfig)> = Vec::new();
        if !self.manifest.extern_cfg.is_empty() {
            sources_to_collect.push((self.manifest_dir.clone(), self.manifest.extern_cfg.clone()));
        }

        if !self.manifest.packages.is_empty() && !loaded_files.is_empty() {
            let canon_loaded: Vec<PathBuf> = loaded_files
                .iter()
                .map(|p| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()))
                .collect();
            for (pkg_alias, pkg) in &self.manifest.packages {
                let raw_root = resolve_path(&self.manifest_dir, &pkg.path);
                let Ok(canon_root) = std::fs::canonicalize(&raw_root) else {
                    continue;
                };
                if !canon_root.is_dir() {
                    continue;
                }
                let pkg_used = canon_loaded
                    .iter()
                    .any(|f| f == &canon_root || f.starts_with(&canon_root));
                if !pkg_used {
                    continue;
                }
                let pkg_manifest_path = canon_root.join("dado.toml");
                if !pkg_manifest_path.is_file() {
                    continue;
                }
                let raw_toml = std::fs::read_to_string(&pkg_manifest_path).map_err(|e| {
                    format!(
                        "cannot read package '@{}' manifest '{}': {}",
                        pkg_alias,
                        pkg_manifest_path.display(),
                        e
                    )
                })?;
                let pkg_manifest: DadoManifest = toml::from_str(&raw_toml).map_err(|e| {
                    format!(
                        "invalid package '@{}' manifest '{}': {}",
                        pkg_alias,
                        pkg_manifest_path.display(),
                        e
                    )
                })?;
                if !pkg_manifest.extern_cfg.is_empty() {
                    sources_to_collect.push((canon_root, pkg_manifest.extern_cfg));
                }
            }
        }

        let mut out = ResolvedExternBuild::default();
        for (root_dir, cfg) in sources_to_collect {
            let canon_root = std::fs::canonicalize(&root_dir).map_err(|e| {
                format!(
                    "cannot canonicalize [extern] manifest root '{}': {}",
                    root_dir.display(),
                    e
                )
            })?;
            for raw_src in &cfg.c_sources {
                let canon_src =
                    validate_contained_extern_path(&canon_root, raw_src, false, "c_sources")?;
                if !out.c_sources.contains(&canon_src) {
                    out.c_sources.push(canon_src);
                }
            }
            for raw_inc in &cfg.include_dirs {
                let canon_inc =
                    validate_contained_extern_path(&canon_root, raw_inc, true, "include_dirs")?;
                if !out.include_dirs.contains(&canon_inc) {
                    out.include_dirs.push(canon_inc);
                }
            }
            for lib in &cfg.link_libs {
                if !is_valid_link_lib(lib) {
                    return Err(format!(
                        "invalid [extern] link_libs entry '{}': must be non-empty, not start with '-', and contain only [A-Za-z0-9_.-]",
                        lib
                    ));
                }
                if !out.link_libs.contains(lib) {
                    out.link_libs.push(lib.clone());
                }
            }
        }

        Ok(out)
    }
}

pub fn is_valid_link_lib(lib: &str) -> bool {
    !lib.is_empty()
        && !lib.starts_with('-')
        && lib
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

fn validate_contained_extern_path(
    canon_root: &Path,
    raw: &str,
    expect_dir: bool,
    field_name: &str,
) -> Result<PathBuf, String> {
    if raw.is_empty() || raw.contains('\0') {
        return Err(format!(
            "invalid [extern] {} entry '{}': path must be non-empty",
            field_name, raw
        ));
    }
    let rel = Path::new(raw);
    if rel.is_absolute() {
        return Err(format!(
            "[extern] {} path '{}' must be relative to manifest root",
            field_name, raw
        ));
    }
    for comp in rel.components() {
        if matches!(
            comp,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        ) {
            return Err(format!(
                "[extern] {} path '{}' cannot traverse outside manifest root",
                field_name, raw
            ));
        }
    }
    let joined = canon_root.join(rel);
    let canon = std::fs::canonicalize(&joined).map_err(|e| {
        format!(
            "[extern] {} path '{}' not found under '{}': {}",
            field_name,
            raw,
            canon_root.display(),
            e
        )
    })?;
    if !canon.starts_with(canon_root) {
        return Err(format!(
            "[extern] {} path '{}' escapes manifest root '{}' via symlink or traversal",
            field_name,
            raw,
            canon_root.display()
        ));
    }
    if expect_dir && !canon.is_dir() {
        return Err(format!(
            "[extern] {} path '{}' is not a directory",
            field_name, raw
        ));
    }
    if !expect_dir && !canon.is_file() {
        return Err(format!(
            "[extern] {} path '{}' is not a file",
            field_name, raw
        ));
    }
    Ok(canon)
}

pub fn resolve_path(base_dir: &Path, raw: &str) -> PathBuf {
    let p = PathBuf::from(raw);
    if p.is_absolute() {
        p
    } else {
        base_dir.join(p)
    }
}

pub fn is_valid_pkg_alias(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_lowercase() || first == '_') {
        return false;
    }
    chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

/// Package-aware `SourceLoader` supporting `use "@pkg"` and `use "@pkg/sub.dado"`
/// with strict canonical containment inside each package's root directory (anti-traversal).
pub struct PackageSourceLoader {
    pub manifest_dir: PathBuf,
    pub packages: BTreeMap<String, PackageEntry>,
}

impl SourceLoader for PackageSourceLoader {
    fn canonicalize(&self, path: &Path) -> PathBuf {
        std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
    }

    fn read_to_string(&self, path: &Path) -> Result<String, String> {
        std::fs::read_to_string(path).map_err(|e| e.to_string())
    }

    fn resolve_use(&self, from_file: &Path, spec: &str) -> Result<PathBuf, String> {
        if let Some(rest) = spec.strip_prefix('@') {
            let (pkg_name, sub_opt) = match rest.split_once('/') {
                Some((p, s)) => (p, Some(s)),
                None => (rest, None),
            };
            let Some(pkg) = self.packages.get(pkg_name) else {
                return Err(format!(
                    "unknown package '@{}' (add it to dado.toml via 'dado add')",
                    pkg_name
                ));
            };
            let raw_root = resolve_path(&self.manifest_dir, &pkg.path);
            let canon_root = std::fs::canonicalize(&raw_root).map_err(|e| {
                format!(
                    "package '@{}' root '{}' not found: {}",
                    pkg_name,
                    raw_root.display(),
                    e
                )
            })?;

            // Package can be either a single `.dado` file or a directory of `.dado` files
            if canon_root.is_file() {
                if sub_opt.is_some() {
                    return Err(format!(
                        "package '@{}' points to a single file; import it as '@{}'",
                        pkg_name, pkg_name
                    ));
                }
                return Ok(canon_root);
            }

            let candidate = if let Some(sub) = sub_opt {
                let sub_path = Path::new(sub);
                for comp in sub_path.components() {
                    if matches!(
                        comp,
                        Component::ParentDir | Component::RootDir | Component::Prefix(_)
                    ) {
                        return Err(format!(
                            "package import '{}' cannot traverse outside package root",
                            spec
                        ));
                    }
                }
                let joined = canon_root.join(sub_path);
                if joined.extension().is_none() && !joined.is_file() {
                    joined.with_extension("dado")
                } else {
                    joined
                }
            } else if let Some(entry) = &pkg.entry {
                let entry_path = Path::new(entry);
                for comp in entry_path.components() {
                    if matches!(
                        comp,
                        Component::ParentDir | Component::RootDir | Component::Prefix(_)
                    ) {
                        return Err(format!(
                            "package '@{}' entry '{}' cannot escape package root",
                            pkg_name, entry
                        ));
                    }
                }
                canon_root.join(entry_path)
            } else {
                let mut found = None;
                for name in ["mod.dado", "lib.dado", "main.dado"] {
                    let c = canon_root.join(name);
                    if c.is_file() {
                        found = Some(c);
                        break;
                    }
                }
                found.ok_or_else(|| {
                    format!(
                        "package '@{}' has no mod.dado/lib.dado/main.dado entry; specify '@{}/file.dado'",
                        pkg_name, pkg_name
                    )
                })?
            };

            let canon_target = std::fs::canonicalize(&candidate).map_err(|e| {
                format!("cannot resolve package module '{}': {}", spec, e)
            })?;
            if !canon_target.starts_with(&canon_root) {
                return Err(format!(
                    "package import '{}' escapes package root via symlink or path traversal",
                    spec
                ));
            }
            return Ok(canon_target);
        }

        let base_dir = from_file.parent().unwrap_or_else(|| Path::new("."));
        Ok(base_dir.join(spec))
    }
}

pub fn save_manifest_file(manifest_path: &Path, manifest: &DadoManifest) -> Result<(), String> {
    let text = toml::to_string_pretty(manifest).map_err(|e| e.to_string())?;
    std::fs::write(manifest_path, text).map_err(|e| e.to_string())
}

pub fn find_used_external_packs(
    prog: &dado_lang::loader::Program,
    effective_caps: &[String],
    registry: &dyn CapabilityRegistry,
    sidecar_packs: &[String],
) -> Vec<String> {
    use dado_lang::ast::{Block, Expr, ExprKind, FStrPart, PathSeg, RecordEntry, Stmt};
    use std::collections::BTreeSet;
    let sidecar_set: BTreeSet<&str> = sidecar_packs.iter().map(|s| s.as_str()).collect();
    if sidecar_set.is_empty() {
        return Vec::new();
    }
    let mut found: BTreeSet<String> = BTreeSet::new();
    for cap in effective_caps {
        for p in &sidecar_set {
            if registry.cap_satisfies(p, cap) || cap == *p {
                found.insert((*p).to_string());
            }
        }
    }
    fn walk_path(path: &[PathSeg], set: &BTreeSet<&str>, out: &mut BTreeSet<String>) {
        for seg in path {
            if let PathSeg::Index(idx) = seg {
                walk_expr(idx, set, out);
            }
        }
    }
    fn walk_expr(e: &Expr, set: &BTreeSet<&str>, out: &mut BTreeSet<String>) {
        match &e.kind {
            ExprKind::Call { callee, args, .. } => {
                if let ExprKind::Field { target, .. } = &callee.kind {
                    if let ExprKind::Ident(pack) = &target.kind {
                        if set.contains(pack.as_str()) {
                            out.insert(pack.clone());
                        }
                    }
                }
                walk_expr(callee, set, out);
                for a in args {
                    walk_expr(&a.value, set, out);
                }
            }
            ExprKind::FStr(parts) => {
                for p in parts {
                    if let FStrPart::Expr(sub) = p {
                        walk_expr(sub, set, out);
                    }
                }
            }
            ExprKind::List(xs) => xs.iter().for_each(|x| walk_expr(x, set, out)),
            ExprKind::Record(es) => es.iter().for_each(|en| match en {
                RecordEntry::Field(_, v) | RecordEntry::Spread(v) => walk_expr(v, set, out),
            }),
            ExprKind::Unary { expr, .. } | ExprKind::Try(expr) | ExprKind::Field { target: expr, .. } => {
                walk_expr(expr, set, out)
            }
            ExprKind::Binary { left, right, .. } | ExprKind::Index { target: left, index: right } => {
                walk_expr(left, set, out);
                walk_expr(right, set, out);
            }
            ExprKind::Slice { target, start, end } => {
                walk_expr(target, set, out);
                if let Some(s) = start {
                    walk_expr(s, set, out);
                }
                if let Some(en) = end {
                    walk_expr(en, set, out);
                }
            }
            ExprKind::Remove { path, key, .. } => {
                walk_path(path, set, out);
                walk_expr(key, set, out);
            }
            ExprKind::Pop { path, .. } => walk_path(path, set, out),
            ExprKind::ErrVal { code, detail } => {
                walk_expr(code, set, out);
                if let Some(d) = detail {
                    walk_expr(d, set, out);
                }
            }
            ExprKind::Lambda { body, .. } => walk_expr(body, set, out),
            ExprKind::If { cond, then_block, else_block } => {
                walk_expr(cond, set, out);
                walk_block(then_block, set, out);
                if let Some(eb) = else_block {
                    walk_block(eb, set, out);
                }
            }
            ExprKind::Match { subject, arms } => {
                walk_expr(subject, set, out);
                for a in arms {
                    walk_expr(&a.body, set, out);
                }
            }
            ExprKind::Handle { body, clauses } => {
                walk_block(body, set, out);
                for cl in clauses {
                    walk_expr(&cl.body, set, out);
                }
            }
            ExprKind::Block(b) => walk_block(b, set, out),
            _ => {}
        }
    }
    fn walk_block(b: &Block, set: &BTreeSet<&str>, out: &mut BTreeSet<String>) {
        for s in &b.stmts {
            match s {
                Stmt::Let { value, .. } | Stmt::Ret { value, .. } | Stmt::Expr(value) => {
                    walk_expr(value, set, out)
                }
                Stmt::Assign { path, value, .. } | Stmt::Push { path, value, .. } => {
                    walk_path(path, set, out);
                    walk_expr(value, set, out);
                }
                Stmt::IndexAssign { index, value, .. } => {
                    walk_expr(index, set, out);
                    walk_expr(value, set, out);
                }
                Stmt::For { iter, body, .. } => {
                    walk_expr(iter, set, out);
                    walk_block(body, set, out);
                }
                Stmt::While { cond, body, .. } => {
                    walk_expr(cond, set, out);
                    walk_block(body, set, out);
                }
                Stmt::Break { .. } | Stmt::Continue { .. } => {}
            }
        }
        if let Some(t) = &b.tail {
            walk_expr(t, set, out);
        }
    }
    for (_, f) in prog.canon_fns.values() {
        walk_block(&f.body, &sidecar_set, &mut found);
    }
    for (_, c) in prog.canon_cells.values() {
        for inp in &c.inputs {
            if let Some(d) = &inp.default {
                walk_expr(d, &sidecar_set, &mut found);
            }
        }
        walk_block(&c.run, &sidecar_set, &mut found);
    }
    for (_, w) in prog.canon_wires.values() {
        for inp in &w.inputs {
            if let Some(d) = &inp.default {
                walk_expr(d, &sidecar_set, &mut found);
            }
        }
        walk_block(&w.body, &sidecar_set, &mut found);
    }
    found.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_temp_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "dado_proj_ext_{}_{}_{}",
            tag,
            std::process::id(),
            nanos
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn test_extern_manifest_collect_pkg_and_security_rejections() {
        let root = mk_temp_dir("ok");
        let app_bridge = root.join("bridge");
        let app_inc = app_bridge.join("include");
        std::fs::create_dir_all(&app_inc).unwrap();
        let app_c = app_bridge.join("app.c");
        std::fs::write(&app_c, "int dado_app_ping(void) { return 1; }\n").unwrap();

        // Loaded package `@ui` with its own `[extern]`
        let ui_dir = root.join("vendor").join("ui");
        std::fs::create_dir_all(ui_dir.join("inc")).unwrap();
        let ui_mod = ui_dir.join("mod.dado");
        std::fs::write(&ui_mod, "fn dummy(x: int) -> int { x }\n").unwrap();
        let ui_c = ui_dir.join("ui_bridge.c");
        std::fs::write(&ui_c, "int dado_ui_ping(void) { return 2; }\n").unwrap();
        std::fs::write(
            ui_dir.join("dado.toml"),
            r#"
[project]
name = "ui"

[extern]
c_sources = ["ui_bridge.c"]
include_dirs = ["inc"]
link_libs = ["user32", "gtk-3", "foo.lib"]
"#,
        )
        .unwrap();

        // Unloaded package `@unused` with broken `[extern]` — must NOT be collected!
        let unused_dir = root.join("vendor").join("unused");
        std::fs::create_dir_all(&unused_dir).unwrap();
        std::fs::write(
            unused_dir.join("dado.toml"),
            "[extern]\nc_sources = [\"../escape.c\"]\n",
        )
        .unwrap();

        let manifest_path = root.join("dado.toml");
        std::fs::write(
            &manifest_path,
            r#"
[project]
name = "demo"
entry = "main.dado"

[packages]
ui = { path = "./vendor/ui" }
unused = { path = "./vendor/unused" }

[extern]
c_sources = ["bridge/app.c"]
include_dirs = ["bridge/include"]
link_libs = ["sqlite3", "ws2_32"]
"#,
        )
        .unwrap();

        let ctx = ProjectContext::load_manifest_file(&manifest_path).unwrap();
        let resolved = ctx
            .collect_extern_build_inputs(&[root.join("main.dado"), ui_mod.clone()])
            .unwrap();
        assert_eq!(resolved.c_sources.len(), 2);
        assert_eq!(resolved.c_sources[0], std::fs::canonicalize(&app_c).unwrap());
        assert_eq!(resolved.c_sources[1], std::fs::canonicalize(&ui_c).unwrap());
        assert_eq!(resolved.include_dirs.len(), 2);
        assert_eq!(
            resolved.link_libs,
            vec!["sqlite3", "ws2_32", "user32", "gtk-3", "foo.lib"]
        );

        // Path traversal `..` rejected
        let mut bad_trav = ctx.clone();
        bad_trav.manifest.extern_cfg.c_sources = vec!["../outside.c".into()];
        assert!(bad_trav.collect_extern_build_inputs(&[]).is_err());

        // Absolute path rejected
        let mut bad_abs = ctx.clone();
        bad_abs.manifest.extern_cfg.c_sources = vec![app_c.to_string_lossy().into_owned()];
        assert!(bad_abs.collect_extern_build_inputs(&[]).is_err());

        // Missing file rejected
        let mut bad_missing = ctx.clone();
        bad_missing.manifest.extern_cfg.c_sources = vec!["bridge/does_not_exist.c".into()];
        assert!(bad_missing.collect_extern_build_inputs(&[]).is_err());

        // File passed as include_dir rejected
        let mut bad_inc = ctx.clone();
        bad_inc.manifest.extern_cfg.include_dirs = vec!["bridge/app.c".into()];
        assert!(bad_inc.collect_extern_build_inputs(&[]).is_err());

        // Link library flag/shell injection rejected
        for bad_lib in ["", "-lm", "-L/evil", "foo;rm", "foo bar", "a/b", "a\\b"] {
            assert!(!is_valid_link_lib(bad_lib), "expected invalid lib: {}", bad_lib);
            let mut bad_ctx = ctx.clone();
            bad_ctx.manifest.extern_cfg.link_libs = vec![bad_lib.into()];
            assert!(bad_ctx.collect_extern_build_inputs(&[]).is_err());
        }

        let _ = std::fs::remove_dir_all(&root);
    }
}
