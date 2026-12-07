mod bundle;
mod project;

use bundle::{detect_embedded_bundle, load_bundled_program, pack_program, write_standalone_binary};
use dado_cli::runtime::cli_synth::{entry_signature, parse_tool_args, synthesize_schema};
use dado_cli::runtime::{
    MAX_INVOKE_TIMEOUT_MS, MIN_INVOKE_TIMEOUT_MS, MockStore, RunMode, RuntimeHost, builtin_packs,
    probe_sidecar_manifest,
};
use dado_ide::{
    TraceFilter, TraceRecorder, extract_map, find_defs, find_refs, inspect_symbol, rename_symbol,
    swap_cell_with,
};
use dado_lang::abi::{CapabilityHost, CapabilityRegistry};
use dado_lang::ast::Module;
use dado_lang::checker::check_program;
use dado_lang::diag::{Diagnostic, RepairReceipt, Span, truncate_chars};
use dado_lang::loader::{Program, SourceLoader, load_program, load_program_with};
use dado_lang::parser::format_module;
use dado_lang::value::Value;
use dado_lang::vm::Vm;
use project::{
    CapabilityEntry, DadoManifest, PackageEntry, ProjectContext, ProjectMeta,
    find_used_external_packs, is_valid_pkg_alias, resolve_path, save_manifest_file,
};
use serde_json::Value as JsonValue;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

fn main() -> ExitCode {
    std::thread::Builder::new()
        .name("dado-main".into())
        .stack_size(16 * 1024 * 1024)
        .spawn(run_main)
        .map(|h| h.join().unwrap_or_else(|_| ExitCode::from(1)))
        .unwrap_or_else(|_| run_main())
}

fn run_main() -> ExitCode {
    // Check if running as a standalone compiled Dado CLI (`dado build` output)
    match detect_embedded_bundle() {
        Ok(Some(payload)) => return run_standalone_bundle(payload),
        Ok(None) => {}
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "BUNDLE_CORRUPT", "msg": e}));
            return ExitCode::from(1);
        }
    }

    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args[0] == "--help" || args[0] == "-h" {
        print_usage();
        return ExitCode::SUCCESS;
    }

    let cmd = args[0].as_str();
    let rest = &args[1..];
    match cmd {
        "run" => cmd_run(rest),
        "ast" => cmd_ast(rest),
        "run-ast" => cmd_run_ast(rest),
        "build" => cmd_build(rest),
        "check" => cmd_check(rest),
        "fix" => cmd_fix(rest),
        "init" => cmd_init(rest),
        "add" => cmd_add(rest),
        "remove" => cmd_remove(rest),
        "list" => cmd_list(rest),
        "map" => cmd_map(rest),
        "def" => cmd_def(rest),
        "refs" => cmd_refs(rest),
        "inspect" => cmd_inspect(rest),
        "trace" => cmd_trace(rest),
        "refactor" => cmd_refactor(rest),
        "test" => cmd_test(rest),
        "doc" => cmd_doc(rest),
        _ => {
            println!(
                "{}",
                serde_json::json!({
                    "ok": false,
                    "code": "CLI_CMD",
                    "msg": format!("unknown subcommand '{}'", cmd),
                    "commands": [
                        "run","ast","run-ast","build","check","fix","init","add","remove","list",
                        "map","def","refs","inspect","trace","refactor","test","doc"
                    ]
                })
            );
            ExitCode::from(2)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum FrontendKind {
    Rust,
    #[default]
    Selfhost,
}

fn default_frontend() -> FrontendKind {
    match std::env::var("DADO_FRONTEND") {
        Ok(v) => match v.trim().to_ascii_lowercase().as_str() {
            "rust" => FrontendKind::Rust,
            "selfhost" | "" => FrontendKind::Selfhost,
            _ => FrontendKind::Selfhost,
        },
        Err(_) => FrontendKind::Selfhost,
    }
}

fn parse_frontend_val(v: &str) -> Result<FrontendKind, String> {
    match v {
        "rust" => Ok(FrontendKind::Rust),
        "selfhost" => Ok(FrontendKind::Selfhost),
        other => Err(format!("invalid '--frontend' value '{}' (use 'selfhost' or 'rust')", other)),
    }
}

fn env_profile_stderr_enabled() -> bool {
    matches!(
        std::env::var("DADO_PROFILE").ok().as_deref(),
        Some("1") | Some("stderr")
    )
}

fn env_profile_frontend_enabled() -> bool {
    matches!(
        std::env::var("DADO_PROFILE_FRONTEND").ok().as_deref(),
        Some("1") | Some("stderr")
    )
}

fn emit_profile_stderr(report: &dado_lang::profile::VmProfileReport) {
    eprintln!("{}", serde_json::json!({ "profile": report }));
}

struct TempFileGuard(PathBuf);
impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn find_selfhost_bin() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("DADO_SELFHOST_BIN") {
        let pb = PathBuf::from(p);
        if pb.is_file() {
            return Some(pb);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let ext = if cfg!(windows) { ".exe" } else { "" };
            let cand = dir.join(format!("dado-selfhost{}", ext));
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

const EMBEDDED_SELFHOST_MAIN: &str = include_str!("../../../selfhost/main.dado");
const EMBEDDED_SELFHOST_IO: &str = include_str!("../../../selfhost/cells/io.dado");
const EMBEDDED_SELFHOST_LEXER: &str = include_str!("../../../selfhost/cells/lexer.dado");
const EMBEDDED_SELFHOST_PARSER: &str = include_str!("../../../selfhost/cells/parser.dado");
const EMBEDDED_SELFHOST_CHECKER: &str = include_str!("../../../selfhost/cells/checker.dado");
const EMBEDDED_SELFHOST_FORMATTER: &str = include_str!("../../../selfhost/cells/formatter.dado");
const EMBEDDED_SELFHOST_IDE: &str = include_str!("../../../selfhost/cells/ide.dado");

fn find_selfhost_source() -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe() {
        for anc in exe.ancestors() {
            let cand = anc.join("selfhost").join("main.dado");
            let ws_marker = anc.join("crates").join("dado-cli").join("Cargo.toml");
            if cand.is_file() && ws_marker.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

fn load_embedded_selfhost_program() -> Program {
    let mut files = BTreeMap::new();
    files.insert("/main.dado".to_string(), EMBEDDED_SELFHOST_MAIN.to_string());
    files.insert("/cells/io.dado".to_string(), EMBEDDED_SELFHOST_IO.to_string());
    files.insert("/cells/lexer.dado".to_string(), EMBEDDED_SELFHOST_LEXER.to_string());
    files.insert("/cells/parser.dado".to_string(), EMBEDDED_SELFHOST_PARSER.to_string());
    files.insert("/cells/checker.dado".to_string(), EMBEDDED_SELFHOST_CHECKER.to_string());
    files.insert("/cells/formatter.dado".to_string(), EMBEDDED_SELFHOST_FORMATTER.to_string());
    files.insert("/cells/ide.dado".to_string(), EMBEDDED_SELFHOST_IDE.to_string());
    let loader = bundle::InMemorySourceLoader { files };
    load_program_with(&loader, Path::new("/main.dado"))
}

fn load_selfhost_program() -> Result<Program, String> {
    let sh_prog = if let Some(sh_src) = find_selfhost_source() {
        load_program(&sh_src)
    } else {
        load_embedded_selfhost_program()
    };
    if !sh_prog.diags.is_empty() {
        return Err(format!("selfhost compiler source has diagnostics: {:?}", sh_prog.diags));
    }
    Ok(sh_prog)
}

/// Strictly sandboxed capability host for running the in-process selfhost frontend:
/// allows ONLY pure packs (`txt`, `data`, `path`), read-only `fs.read`/`fs.exists`/`fs.stat`
/// (with `@pkg` symlink containment enforced BEFORE reading), and `fs.write` exclusively
/// to the single pre-allocated in-memory virtual AST path (zero host disk writes!).
struct SelfhostSandboxHost {
    inner: RuntimeHost,
    in_memory_ast_path: Option<String>,
    captured_ast_json: Option<String>,
    pkg_prefixes: Vec<(String, PathBuf)>,
}

impl SelfhostSandboxHost {
    fn new_in_memory(in_memory_ast_path: String, canon_pkg_roots: &BTreeMap<String, PathBuf>) -> Self {
        let pkg_prefixes = canon_pkg_roots
            .values()
            .map(|r| {
                let s = r.to_string_lossy().replace('\\', "/");
                let clean = s.strip_prefix("//?/").unwrap_or(&s).to_string();
                let norm = if cfg!(windows) { clean.to_lowercase() } else { clean };
                (norm, r.clone())
            })
            .collect();
        Self {
            inner: RuntimeHost::new(RunMode::Run, MockStore::default()),
            in_memory_ast_path: Some(in_memory_ast_path),
            captured_ast_json: None,
            pkg_prefixes,
        }
    }

    fn new_pkg_checker(canon_pkg_roots: &BTreeMap<String, PathBuf>) -> Self {
        let pkg_prefixes = canon_pkg_roots
            .values()
            .map(|r| {
                let s = r.to_string_lossy().replace('\\', "/");
                let clean = s.strip_prefix("//?/").unwrap_or(&s).to_string();
                let norm = if cfg!(windows) { clean.to_lowercase() } else { clean };
                (norm, r.clone())
            })
            .collect();
        Self {
            inner: RuntimeHost::new(RunMode::Run, MockStore::default()),
            in_memory_ast_path: None,
            captured_ast_json: None,
            pkg_prefixes,
        }
    }

    fn check_pkg_containment(&self, raw_path: &str) -> Result<(), (String, String)> {
        if self.pkg_prefixes.is_empty() {
            return Ok(());
        }
        let norm_in = raw_path.replace('\\', "/");
        let clean_in = norm_in.strip_prefix("//?/").unwrap_or(&norm_in);
        let cmp_in = if cfg!(windows) {
            clean_in.to_lowercase()
        } else {
            clean_in.to_string()
        };
        for (prefix, canon_root) in &self.pkg_prefixes {
            let matches_pkg = cmp_in == *prefix
                || cmp_in
                    .strip_prefix(prefix.as_str())
                    .map(|r| r.starts_with('/'))
                    .unwrap_or(false);
            if matches_pkg {
                let target = Path::new(raw_path);
                if target.exists() {
                    let canon = std::fs::canonicalize(target).map_err(|e| {
                        ("MOD004".into(), format!("cannot resolve package path '{}': {}", raw_path, e))
                    })?;
                    if !canon.starts_with(canon_root) {
                        return Err((
                            "MOD004".into(),
                            format!("package import '{}' escapes package root via symlink", raw_path),
                        ));
                    }
                }
            }
        }
        Ok(())
    }
}

impl CapabilityHost for SelfhostSandboxHost {
    fn registry(&self) -> &dyn CapabilityRegistry {
        self.inner.registry()
    }
    fn committed_ops(&self) -> usize {
        0
    }
    fn invoke(
        &mut self,
        pack: &str,
        op: &str,
        args: &BTreeMap<String, Value>,
    ) -> Result<Value, (String, String)> {
        match (pack, op) {
            ("txt", _) | ("data", _) | ("path", _) => self.inner.invoke(pack, op, args),
            ("fs", "read") | ("fs", "exists") | ("fs", "stat") => {
                if let Some(p) = args.get("path").and_then(|v| v.as_str()) {
                    self.check_pkg_containment(p)
                        .map_err(|(_, m)| ("SELFHOST_MOD004".into(), m))?;
                }
                self.inner.invoke(pack, op, args)
            }
            ("fs", "write") => {
                let p = args
                    .get("path")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| ("ARG_ERR".into(), "missing fs.write path".into()))?;
                if let Some(ref virtual_path) = self.in_memory_ast_path {
                    if p == virtual_path {
                        let text = args
                            .get("text")
                            .and_then(|v| v.as_str())
                            .ok_or_else(|| ("ARG_ERR".into(), "missing fs.write text".into()))?;
                        let bytes = text.len() as i64;
                        self.captured_ast_json = Some(text.to_string());
                        let mut rec = BTreeMap::new();
                        rec.insert("path".into(), Value::path(p));
                        rec.insert("bytes".into(), Value::Int(bytes));
                        return Ok(Value::Ok(Box::new(Value::record(rec))));
                    }
                }
                Err((
                    "SELFHOST_SANDBOX".into(),
                    format!("selfhost frontend forbidden from writing '{}'", p),
                ))
            }
            _ => Err((
                "SELFHOST_SANDBOX".into(),
                format!("selfhost frontend is not permitted to invoke '{}.{}'", pack, op),
            )),
        }
    }

    fn invoke_slice(
        &mut self,
        pack: &str,
        op: &str,
        args: &[(&str, Value)],
    ) -> Result<Value, (String, String)> {
        match (pack, op) {
            ("txt", _) | ("data", _) | ("path", _) => self.inner.invoke_slice(pack, op, args),
            _ => {
                let mut map = BTreeMap::new();
                for (k, v) in args {
                    map.insert((*k).to_string(), v.clone());
                }
                self.invoke(pack, op, &map)
            }
        }
    }

    fn invoke_op(
        &mut self,
        op_id: usize,
        pack: &str,
        op: &str,
        args: &[(&str, Value)],
    ) -> Result<Value, (String, String)> {
        match (pack, op) {
            ("txt", _) | ("data", _) | ("path", _) => self.inner.invoke_op(op_id, pack, op, args),
            _ => self.invoke_slice(pack, op, args),
        }
    }
}

fn create_secure_temp_ast_file(seed: &str) -> Result<PathBuf, String> {
    use std::fs::OpenOptions;
    static TEMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let pid = std::process::id();
    for _ in 0..8 {
        let seq = TEMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let hash = blake3::hash(format!("{}:{}:{}:{}", pid, seq, nanos, seed).as_bytes());
        let hex = &hash.to_hex()[..24];
        let path = std::env::temp_dir().join(format!("dado_sh_{}_{}.ast.json", pid, hex));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(_) => return Ok(path),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("cannot create temp AST file: {}", e)),
        }
    }
    Err("failed to allocate unique temp AST file".into())
}

fn build_selfhost_context_inputs(ctx: &ProjectContext) -> Result<(JsonValue, JsonValue, BTreeMap<String, PathBuf>), String> {
    let mut pkg_map = serde_json::Map::new();
    let mut canon_pkg_roots = BTreeMap::new();
    for (alias, pkg) in &ctx.manifest.packages {
        let raw_root = resolve_path(&ctx.manifest_dir, &pkg.path);
        let canon = std::fs::canonicalize(&raw_root)
            .map_err(|e| format!("package '@{}' root '{}' not found: {}", alias, raw_root.display(), e))?;
        let root_s = canon.to_string_lossy().replace('\\', "/");
        let clean_root = root_s.strip_prefix("//?/").unwrap_or(&root_s).to_string();
        let mut obj = serde_json::Map::new();
        obj.insert("root".into(), JsonValue::String(clean_root));
        obj.insert("is_file".into(), JsonValue::Bool(canon.is_file()));
        if let Some(ent) = &pkg.entry {
            obj.insert("entry".into(), JsonValue::String(ent.clone()));
        }
        pkg_map.insert(alias.clone(), JsonValue::Object(obj));
        canon_pkg_roots.insert(alias.clone(), canon);
    }

    let mut packs_map = serde_json::Map::new();
    for ls in &ctx.sidecars {
        let mut ops_map = serde_json::Map::new();
        for op in &ls.op_specs {
            let mut o = serde_json::Map::new();
            match &op.cap {
                Some(c) => { o.insert("cap".into(), JsonValue::String(c.clone())); }
                None => { o.insert("cap".into(), JsonValue::Null); }
            }
            o.insert("pure".into(), JsonValue::Bool(op.effect == dado_lang::abi::EffectTag::Pure));
            if let Ok(eff_v) = serde_json::to_value(op.effect) {
                o.insert("effect".into(), eff_v);
            }
            o.insert("sig".into(), JsonValue::String(op.sig_doc.clone()));
            o.insert(
                "params".into(),
                JsonValue::Array(op.params.iter().cloned().map(JsonValue::String).collect()),
            );
            o.insert(
                "optional_params".into(),
                JsonValue::Array(op.optional_params.iter().cloned().map(JsonValue::String).collect()),
            );
            match &op.pipe_param {
                Some(pp) => { o.insert("pipe_param".into(), JsonValue::String(pp.clone())); }
                None => { o.insert("pipe_param".into(), JsonValue::Null); }
            }
            o.insert("fallible".into(), JsonValue::Bool(op.fallible));
            ops_map.insert(op.op.clone(), JsonValue::Object(o));
        }
        packs_map.insert(ls.manifest.pack.clone(), JsonValue::Object(ops_map));
    }

    Ok((JsonValue::Object(pkg_map), JsonValue::Object(packs_map), canon_pkg_roots))
}

fn load_ctx_and_prog_with_frontend(
    file: &Path,
    frontend: FrontendKind,
) -> Result<(ProjectContext, dado_lang::loader::Program), String> {
    let (ctx, prog, _) = load_ctx_and_prog_with_selfhost_opts(file, frontend, false)?;
    Ok((ctx, prog))
}

fn load_ctx_and_prog_with_selfhost_opts(
    file: &Path,
    frontend: FrontendKind,
    want_formatted: bool,
) -> Result<(ProjectContext, dado_lang::loader::Program, Option<BTreeMap<PathBuf, String>>), String> {
    let ctx = ProjectContext::discover_for_file(file)?;
    if frontend == FrontendKind::Rust {
        let loader = ctx.source_loader();
        let prog = load_program_with(&loader, file);
        return Ok((ctx, prog, None));
    }

    if !file.is_file() {
        let mut prog = Program::from_modules(file.to_path_buf(), BTreeMap::new());
        prog.diags.push(Diagnostic::error(
            "MOD002",
            file.display().to_string(),
            Span::default(),
            format!("cannot read module '{}': file does not exist", file.display()),
        ));
        return Ok((ctx, prog, None));
    }

    let abs_file = std::fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
    let file_s = abs_file.to_string_lossy().replace('\\', "/");
    let clean_file = file_s.strip_prefix("//?/").unwrap_or(&file_s).to_string();

    let (pkg_roots_json, extra_packs_json, canon_pkg_roots) = build_selfhost_context_inputs(&ctx)?;
    let prefer_inproc_sandbox = !canon_pkg_roots.is_empty();

    let (sh_out_json, raw_ast_opt): (JsonValue, Option<String>) = if !prefer_inproc_sandbox && find_selfhost_bin().is_some() {
        let sh_bin = find_selfhost_bin().unwrap();
        let tmp_ast = create_secure_temp_ast_file(&clean_file)?;
        let _guard = TempFileGuard(tmp_ast.clone());
        let tmp_ast_s = tmp_ast.to_string_lossy().replace('\\', "/");
        let mut cmd = std::process::Command::new(&sh_bin);
        cmd.arg("--");
        cmd.arg(format!("--file={}", clean_file));
        cmd.arg(format!("--out_ast={}", tmp_ast_s));
        cmd.arg(format!("--format_out={}", if want_formatted { "true" } else { "false" }));
        cmd.arg("--allow_repairs=true");
        cmd.arg(format!("--case_insensitive={}", if cfg!(windows) { "true" } else { "false" }));
        if pkg_roots_json.as_object().map(|m| !m.is_empty()).unwrap_or(false) {
            cmd.arg(format!("--pkg_roots={}", pkg_roots_json));
        }
        if extra_packs_json.as_object().map(|m| !m.is_empty()).unwrap_or(false) {
            cmd.arg(format!("--extra_packs={}", extra_packs_json));
        }
        let prof_frontend = env_profile_frontend_enabled();
        if prof_frontend {
            cmd.env("DADO_PROFILE", "1");
        } else {
            cmd.env_remove("DADO_PROFILE");
        }
        let output = cmd
            .output()
            .map_err(|e| format!("failed to run selfhost frontend '{}': {}", sh_bin.display(), e))?;
        if prof_frontend && !output.stderr.is_empty() {
            use std::io::Write;
            let _ = std::io::stderr().write_all(&output.stderr);
        }
        let parsed: JsonValue = serde_json::from_slice(&output.stdout).map_err(|e| {
            format!(
                "invalid JSON from selfhost frontend '{}': {} (stderr: {})",
                sh_bin.display(),
                e,
                String::from_utf8_lossy(&output.stderr).trim()
            )
        })?;
        if parsed.get("ok").and_then(|v| v.as_bool()) != Some(true) {
            return Err(format!("selfhost frontend execution error: {}", parsed));
        }
        let out_j = parsed["out"].clone();
        let ast_raw = if out_j.get("ok").and_then(|v| v.as_bool()) == Some(true) {
            Some(
                std::fs::read_to_string(&tmp_ast)
                    .map_err(|e| format!("cannot read selfhost AST output '{}': {}", tmp_ast.display(), e))?,
            )
        } else {
            None
        };
        (out_j, ast_raw)
    } else {
        let sh_prog = load_selfhost_program()?;
        const VIRTUAL_AST_PATH: &str = "__dado_inproc_ast__.json";
        let mut host = SelfhostSandboxHost::new_in_memory(VIRTUAL_AST_PATH.to_string(), &canon_pkg_roots);
        let mut inputs = BTreeMap::new();
        inputs.insert("file".into(), Value::path(&clean_file));
        inputs.insert("out_ast".into(), Value::path(VIRTUAL_AST_PATH));
        inputs.insert("single_file".into(), Value::Bool(false));
        inputs.insert("format_out".into(), Value::Bool(want_formatted));
        inputs.insert("allow_repairs".into(), Value::Bool(true));
        inputs.insert("case_insensitive".into(), Value::Bool(cfg!(windows)));
        if pkg_roots_json.as_object().map(|m| !m.is_empty()).unwrap_or(false) {
            inputs.insert("pkg_roots".into(), Value::from_json(&pkg_roots_json));
        }
        if extra_packs_json.as_object().map(|m| !m.is_empty()).unwrap_or(false) {
            inputs.insert("extra_packs".into(), Value::from_json(&extra_packs_json));
        }
        let prof_frontend = env_profile_frontend_enabled();
        let (res, prof_opt) = Vm::run_entry_profiled(&sh_prog, &mut host, inputs, prof_frontend);
        if prof_frontend {
            if let Some(ref prof) = prof_opt {
                emit_profile_stderr(prof);
            }
        }
        let val = match res {
            Ok(v) => v,
            Err(f) if f.code == "SELFHOST_MOD004" => {
                let mut prog = Program::from_modules(PathBuf::from(&clean_file), BTreeMap::new());
                prog.diags.push(Diagnostic::error("MOD004", &clean_file, Span::default(), f.msg));
                return Ok((ctx, prog, None));
            }
            Err(f) => return Err(format!("selfhost VM fault [{}]: {}", f.code, f.msg)),
        };
        (val.to_json(), host.captured_ast_json)
    };

    let pkg_checker = SelfhostSandboxHost::new_pkg_checker(&canon_pkg_roots);
    // Defense-in-depth: validate every file path attempted by the selfhost loader (including failed reads)
    // BEFORE returning any diagnostics, repairs, or AST payload.
    if let Err((code, msg)) = check_loaded_files_pkg_containment(&sh_out_json, &pkg_checker) {
        let mut prog = Program::from_modules(PathBuf::from(&clean_file), BTreeMap::new());
        prog.diags.push(Diagnostic::error(code, &clean_file, Span::default(), msg));
        return Ok((ctx, prog, None));
    }
    if sh_out_json.get("ok").and_then(|v| v.as_bool()) != Some(true) {
        let mut prog = Program::from_modules(PathBuf::from(&clean_file), BTreeMap::new());
        // Defense-in-depth against symlink read-oracle: if any diagnostic refers to a file under a @pkg
        // prefix whose canonical path escapes the package root, scrub all diagnostics to MOD004.
        if let Some(arr) = sh_out_json.get("diags").and_then(|v| v.as_array()) {
            for d in arr {
                let df = d.get("file").and_then(|v| v.as_str()).unwrap_or(&clean_file);
                if let Err((code, msg)) = pkg_checker.check_pkg_containment(df) {
                    prog.diags.clear();
                    prog.diags.push(Diagnostic::error(code, &clean_file, Span::default(), msg));
                    return Ok((ctx, prog, None));
                }
                let code = d.get("code").and_then(|v| v.as_str()).unwrap_or("SELFHOST");
                let msg = d.get("msg").and_then(|v| v.as_str()).unwrap_or("selfhost compile error");
                let line = d.get("line").and_then(|v| v.as_u64()).unwrap_or(1) as usize;
                let col = d.get("col").and_then(|v| v.as_u64()).unwrap_or(1) as usize;
                let offset = d.get("offset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                let len = d.get("len").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                prog.diags.push(Diagnostic::error(
                    code,
                    df,
                    Span { offset, len, line, col },
                    msg,
                ));
            }
        }
        match parse_selfhost_repairs(&sh_out_json, &clean_file, &pkg_checker) {
            Ok(rs) => prog.repairs = rs,
            Err((code, msg)) => {
                prog.diags.clear();
                prog.repairs.clear();
                prog.diags.push(Diagnostic::error(code, &clean_file, Span::default(), msg));
                return Ok((ctx, prog, None));
            }
        }
        if prog.diags.is_empty() {
            prog.diags.push(Diagnostic::error(
                "SELFHOST",
                &clean_file,
                Span::default(),
                "selfhost frontend reported compilation failure",
            ));
        }
        return Ok((ctx, prog, None));
    }

    let raw = raw_ast_opt.ok_or_else(|| "selfhost frontend did not emit AST JSON".to_string())?;
    #[derive(serde::Deserialize)]
    struct SelfhostAstFile {
        #[serde(default)]
        entry: Option<String>,
        modules: BTreeMap<String, Module>,
    }
    let parsed_ast: SelfhostAstFile = serde_json::from_str(&raw)
        .map_err(|e| format!("invalid AST JSON emitted by selfhost frontend: {}", e))?;
    let entry_s = parsed_ast.entry.as_deref().unwrap_or(&clean_file);
    let mods_map = parsed_ast.modules;

    // Defense-in-depth: verify every @pkg import target canonicalizes inside its declared package root
    let loader = ctx.source_loader();
    if !canon_pkg_roots.is_empty() {
        for m in mods_map.values() {
            for u in &m.uses {
                if let Some(rest) = u.path.strip_prefix('@') {
                    let pkg_name = rest.split('/').next().unwrap_or(rest);
                    if let Some(root) = canon_pkg_roots.get(pkg_name) {
                        let resolved = loader.resolve_use(Path::new(&m.file), &u.path)
                            .map_err(|e| format!("MOD004: {}", e))?;
                        let canon = std::fs::canonicalize(&resolved)
                            .map_err(|e| format!("MOD004: cannot resolve '{}': {}", u.path, e))?;
                        if !canon.starts_with(root) {
                            return Err(format!("MOD004: package import '{}' escapes package root", u.path));
                        }
                    }
                }
            }
        }
    }

    let path_map: BTreeMap<PathBuf, Module> = mods_map
        .into_iter()
        .map(|(k, v)| (PathBuf::from(k), v))
        .collect();
    let mut prog = Program::from_modules_with(PathBuf::from(entry_s), path_map, &loader);
    match parse_selfhost_repairs(&sh_out_json, &clean_file, &pkg_checker) {
        Ok(rs) => prog.repairs = rs,
        Err((code, msg)) => {
            prog.diags.push(Diagnostic::error(code, &clean_file, Span::default(), msg));
            return Ok((ctx, prog, None));
        }
    }

    let formatted_map = if want_formatted {
        let mut fm = BTreeMap::new();
        if let Some(obj) = sh_out_json.get("formatted_modules").and_then(|v| v.as_object()) {
            for (k, v) in obj {
                if let Some(src) = v.as_str() {
                    fm.insert(PathBuf::from(k), src.to_string());
                }
            }
        } else if let Some(src) = sh_out_json.get("formatted").and_then(|v| v.as_str()) {
            fm.insert(PathBuf::from(entry_s), src.to_string());
        }
        Some(fm)
    } else {
        None
    };

    Ok((ctx, prog, formatted_map))
}

enum SelfhostIdeOutcome {
    Result(JsonValue),
    Diagnostics(Vec<Diagnostic>),
}

struct SelfhostIdeRun {
    ctx: ProjectContext,
    result: JsonValue,
    loaded_files: Vec<String>,
}

enum SelfhostIdeRequestOutcome {
    Result(SelfhostIdeRun),
    Diagnostics(Vec<Diagnostic>),
}

fn norm_path_cmp_key(raw: &str) -> String {
    let s = raw.replace('\\', "/");
    let clean = s.strip_prefix("//?/").unwrap_or(&s);
    if cfg!(windows) {
        clean.to_lowercase()
    } else {
        clean.to_string()
    }
}

fn check_loaded_files_pkg_containment(
    sh_out_json: &JsonValue,
    pkg_checker: &SelfhostSandboxHost,
) -> Result<(), (String, String)> {
    if let Some(arr) = sh_out_json.get("loaded_files").and_then(|v| v.as_array()) {
        for item in arr {
            if let Some(f) = item.as_str() {
                pkg_checker.check_pkg_containment(f)?;
            }
        }
    }
    Ok(())
}

fn check_ide_result_pkg_containment(
    val: &JsonValue,
    pkg_checker: &SelfhostSandboxHost,
) -> Result<(), (String, String)> {
    if let Some(f) = val.get("file").and_then(|v| v.as_str()) {
        pkg_checker.check_pkg_containment(f)?;
    }
    for key in ["defs", "refs", "files", "diagnostics"] {
        if let Some(arr) = val.get(key).and_then(|v| v.as_array()) {
            for item in arr {
                if let Some(f) = item.get("file").and_then(|v| v.as_str()) {
                    pkg_checker.check_pkg_containment(f)?;
                }
            }
        }
    }
    if let Some(obj) = val.get("updated_files").and_then(|v| v.as_object()) {
        for k in obj.keys() {
            pkg_checker.check_pkg_containment(k)?;
        }
    }
    Ok(())
}

fn parse_selfhost_repairs(
    sh_out_json: &JsonValue,
    clean_file: &str,
    pkg_checker: &SelfhostSandboxHost,
) -> Result<Vec<RepairReceipt>, (String, String)> {
    let mut repairs = Vec::new();
    if let Some(arr) = sh_out_json.get("repairs").and_then(|v| v.as_array()) {
        for r in arr {
            let rf = r.get("file").and_then(|v| v.as_str()).unwrap_or(clean_file);
            pkg_checker.check_pkg_containment(rf)?;
            let line = r.get("line").and_then(|v| v.as_u64()).unwrap_or(1) as usize;
            let from = r.get("from").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let to = r.get("to").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let rule = r
                .get("rule")
                .or_else(|| r.get("kind"))
                .and_then(|v| v.as_str())
                .unwrap_or("tier1")
                .to_string();
            repairs.push(RepairReceipt { line, from, to, rule });
        }
    }
    Ok(repairs)
}

fn parse_selfhost_diags(
    sh_out_json: &JsonValue,
    clean_file: &str,
    pkg_checker: &SelfhostSandboxHost,
) -> Vec<Diagnostic> {
    let mut diags = Vec::new();
    if let Some(arr) = sh_out_json.get("diags").and_then(|v| v.as_array()) {
        for d in arr {
            let df = d.get("file").and_then(|v| v.as_str()).unwrap_or(clean_file);
            if let Err((code, msg)) = pkg_checker.check_pkg_containment(df) {
                return vec![Diagnostic::error(code, clean_file, Span::default(), msg)];
            }
            let code = d.get("code").and_then(|v| v.as_str()).unwrap_or("SELFHOST");
            let msg = d.get("msg").and_then(|v| v.as_str()).unwrap_or("selfhost compile error");
            let line = d.get("line").and_then(|v| v.as_u64()).unwrap_or(1) as usize;
            let col = d.get("col").and_then(|v| v.as_u64()).unwrap_or(1) as usize;
            let offset = d.get("offset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            let len = d.get("len").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            diags.push(Diagnostic::error(
                code,
                df,
                Span { offset, len, line, col },
                msg,
            ));
        }
    }
    if diags.is_empty() {
        diags.push(Diagnostic::error(
            "SELFHOST",
            clean_file,
            Span::default(),
            "selfhost frontend reported compilation failure",
        ));
    }
    diags
}

fn run_selfhost_ide_request(
    file: &Path,
    ide_req_json: &JsonValue,
) -> Result<SelfhostIdeRequestOutcome, String> {
    let ctx = ProjectContext::discover_for_file(file)?;
    if !file.is_file() {
        return Ok(SelfhostIdeRequestOutcome::Diagnostics(vec![Diagnostic::error(
            "MOD002",
            file.display().to_string(),
            Span::default(),
            format!("cannot read module '{}': file does not exist", file.display()),
        )]));
    }

    let abs_file = std::fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
    let file_s = abs_file.to_string_lossy().replace('\\', "/");
    let clean_file = file_s.strip_prefix("//?/").unwrap_or(&file_s).to_string();

    let (pkg_roots_json, extra_packs_json, canon_pkg_roots) = build_selfhost_context_inputs(&ctx)?;
    let prefer_inproc_sandbox = !canon_pkg_roots.is_empty();

    let sh_out_json: JsonValue = if !prefer_inproc_sandbox && find_selfhost_bin().is_some() {
        let sh_bin = find_selfhost_bin().unwrap();
        let mut cmd = std::process::Command::new(&sh_bin);
        cmd.arg("--");
        cmd.arg(format!("--file={}", clean_file));
        cmd.arg(format!("--ide_req={}", ide_req_json));
        cmd.arg(format!("--case_insensitive={}", if cfg!(windows) { "true" } else { "false" }));
        if pkg_roots_json.as_object().map(|m| !m.is_empty()).unwrap_or(false) {
            cmd.arg(format!("--pkg_roots={}", pkg_roots_json));
        }
        if extra_packs_json.as_object().map(|m| !m.is_empty()).unwrap_or(false) {
            cmd.arg(format!("--extra_packs={}", extra_packs_json));
        }
        let prof_frontend = env_profile_frontend_enabled();
        if prof_frontend {
            cmd.env("DADO_PROFILE", "1");
        } else {
            cmd.env_remove("DADO_PROFILE");
        }
        let output = cmd
            .output()
            .map_err(|e| format!("failed to run selfhost frontend '{}': {}", sh_bin.display(), e))?;
        if prof_frontend && !output.stderr.is_empty() {
            use std::io::Write;
            let _ = std::io::stderr().write_all(&output.stderr);
        }
        let parsed: JsonValue = serde_json::from_slice(&output.stdout).map_err(|e| {
            format!(
                "invalid JSON from selfhost frontend '{}': {} (stderr: {})",
                sh_bin.display(),
                e,
                String::from_utf8_lossy(&output.stderr).trim()
            )
        })?;
        if parsed.get("ok").and_then(|v| v.as_bool()) != Some(true) {
            return Err(format!("selfhost frontend execution error: {}", parsed));
        }
        parsed["out"].clone()
    } else {
        let sh_prog = load_selfhost_program()?;
        let mut host = SelfhostSandboxHost::new_pkg_checker(&canon_pkg_roots);
        let mut inputs = BTreeMap::new();
        inputs.insert("file".into(), Value::path(&clean_file));
        inputs.insert("single_file".into(), Value::Bool(false));
        inputs.insert("format_out".into(), Value::Bool(false));
        inputs.insert("case_insensitive".into(), Value::Bool(cfg!(windows)));
        inputs.insert("ide_req".into(), Value::from_json(ide_req_json));
        if pkg_roots_json.as_object().map(|m| !m.is_empty()).unwrap_or(false) {
            inputs.insert("pkg_roots".into(), Value::from_json(&pkg_roots_json));
        }
        if extra_packs_json.as_object().map(|m| !m.is_empty()).unwrap_or(false) {
            inputs.insert("extra_packs".into(), Value::from_json(&extra_packs_json));
        }
        let prof_frontend = env_profile_frontend_enabled();
        let (res, prof_opt) = Vm::run_entry_profiled(&sh_prog, &mut host, inputs, prof_frontend);
        if prof_frontend {
            if let Some(ref prof) = prof_opt {
                emit_profile_stderr(prof);
            }
        }
        let val = match res {
            Ok(v) => v,
            Err(f) if f.code == "SELFHOST_MOD004" => {
                return Ok(SelfhostIdeRequestOutcome::Diagnostics(vec![Diagnostic::error(
                    "MOD004",
                    &clean_file,
                    Span::default(),
                    f.msg,
                )]));
            }
            Err(f) => return Err(format!("selfhost VM fault [{}]: {}", f.code, f.msg)),
        };
        val.to_json()
    };

    let pkg_checker = SelfhostSandboxHost::new_pkg_checker(&canon_pkg_roots);
    if let Err((code, msg)) = check_loaded_files_pkg_containment(&sh_out_json, &pkg_checker) {
        return Ok(SelfhostIdeRequestOutcome::Diagnostics(vec![Diagnostic::error(
            code,
            &clean_file,
            Span::default(),
            msg,
        )]));
    }
    if sh_out_json.get("ok").and_then(|v| v.as_bool()) != Some(true) {
        return Ok(SelfhostIdeRequestOutcome::Diagnostics(parse_selfhost_diags(
            &sh_out_json,
            &clean_file,
            &pkg_checker,
        )));
    }

    let ide_res = sh_out_json.get("ide_result").cloned().unwrap_or(JsonValue::Null);
    if ide_res.is_null() {
        return Err(
            "selfhost frontend did not return 'ide_result' (rebuild dado-selfhost binary with selfhost/cells/ide.dado)"
                .into(),
        );
    }
    if let Err((code, msg)) = check_ide_result_pkg_containment(&ide_res, &pkg_checker) {
        return Ok(SelfhostIdeRequestOutcome::Diagnostics(vec![Diagnostic::error(
            code,
            &clean_file,
            Span::default(),
            msg,
        )]));
    }
    let loaded_files = sh_out_json
        .get("loaded_files")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    Ok(SelfhostIdeRequestOutcome::Result(SelfhostIdeRun {
        ctx,
        result: ide_res,
        loaded_files,
    }))
}

fn run_selfhost_ide_query(
    file: &Path,
    action: &str,
    symbol: Option<&str>,
) -> Result<SelfhostIdeOutcome, String> {
    let mut ide_req_obj = serde_json::Map::new();
    ide_req_obj.insert("action".into(), JsonValue::String(action.to_string()));
    if let Some(sym) = symbol {
        ide_req_obj.insert("symbol".into(), JsonValue::String(sym.to_string()));
    }
    let ide_req_json = JsonValue::Object(ide_req_obj);
    match run_selfhost_ide_request(file, &ide_req_json)? {
        SelfhostIdeRequestOutcome::Result(run) => Ok(SelfhostIdeOutcome::Result(run.result)),
        SelfhostIdeRequestOutcome::Diagnostics(diags) => Ok(SelfhostIdeOutcome::Diagnostics(diags)),
    }
}

fn parse_ide_args(rest: &[String]) -> Result<(Vec<String>, FrontendKind), String> {
    let mut positional = Vec::new();
    let mut frontend = default_frontend();
    let mut passthrough = false;
    let mut i = 0usize;
    while i < rest.len() {
        let a = &rest[i];
        if passthrough {
            positional.push(a.clone());
            i += 1;
            continue;
        }
        if a == "--" {
            passthrough = true;
            i += 1;
            continue;
        }
        if let Some(fe) = a.strip_prefix("--frontend=") {
            frontend = parse_frontend_val(fe)?;
        } else if a == "--frontend" {
            if i + 1 >= rest.len() {
                return Err("missing value for '--frontend'".into());
            }
            i += 1;
            frontend = parse_frontend_val(&rest[i])?;
        } else if a.starts_with("--") {
            return Err(format!("unknown flag '{}'", a));
        } else {
            positional.push(a.clone());
        }
        i += 1;
    }
    Ok((positional, frontend))
}

fn load_ctx_and_prog_rust(file: &Path) -> Result<(ProjectContext, dado_lang::loader::Program), String> {
    load_ctx_and_prog_with_frontend(file, FrontendKind::Rust)
}

fn run_standalone_bundle(payload: bundle::BundlePayload) -> ExitCode {
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    let mut flags = RunFlags::default();
    let mut tool_args = Vec::new();
    let mut passthrough = false;
    let mut i = 0usize;
    while i < raw_args.len() {
        let a = &raw_args[i];
        if passthrough {
            tool_args.push(a.clone());
            i += 1;
            continue;
        }
        if a == "--" {
            passthrough = true;
            i += 1;
            continue;
        }
        if a == "--schema" {
            flags.schema = true;
        } else if a == "--help" || a == "-h" {
            flags.help = true;
        } else if a == "--profile" {
            flags.profile = true;
        } else if let Some(n) = a.strip_prefix("--max-chars=") {
            match n.parse::<usize>() {
                Ok(v) if v > 0 => flags.max_chars = Some(v),
                _ => {
                    println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": format!("invalid '--max-chars' value '{}'", n)}));
                    return ExitCode::from(2);
                }
            }
        } else if a == "--max-chars" {
            if i + 1 >= raw_args.len() {
                println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": "missing value for '--max-chars'"}));
                return ExitCode::from(2);
            }
            i += 1;
            match raw_args[i].parse::<usize>() {
                Ok(v) if v > 0 => flags.max_chars = Some(v),
                _ => {
                    println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": format!("invalid '--max-chars' value '{}'", raw_args[i])}));
                    return ExitCode::from(2);
                }
            }
        } else {
            tool_args.push(a.clone());
            if a.starts_with("--") && !a.contains('=') && i + 1 < raw_args.len() && !raw_args[i + 1].starts_with("--") {
                i += 1;
                tool_args.push(raw_args[i].clone());
            }
        }
        i += 1;
    }

    let mut prog = load_bundled_program(&payload);
    let ctx = ProjectContext::empty(PathBuf::from("."));
    execute_loaded_program(&ctx, &mut prog, flags, &tool_args, false)
}

fn print_usage() {
    let help = serde_json::json!({
        "sdk": "dado",
        "version": "0.5.0",
        "default_frontend": "selfhost",
        "frontend_env": "DADO_FRONTEND=selfhost|rust (overridden by --frontend=selfhost|rust)",
        "architecture": {
            "lang": "dado-lang (pure core, dynamic ABI, Arc COW VM)",
            "ide": "dado-ide (map, def, refs, inspect, trace, refactor)",
            "cli": "dado-cli (minimal built-in runtime, sidecar protocol, @pkg manager, bundler)",
            "selfhost": "selfhost/ (default 7-module self-hosted compiler, formatter & headless IDE written in Dado, embedded in dado binary)"
        },
        "commands": {
            "run": "dado run <file.dado> [--frontend=selfhost|rust] [--schema] [--profile] [--max-chars=N] [--write-fix (rust only)] [--arg val...]",
            "ast": "dado ast <file.dado> [--entry-only] [--frontend=selfhost|rust]",
            "run-ast": "dado run-ast <ast.json> [--schema] [--arg val...]",
            "build": "dado build <file.dado> [--frontend=selfhost|rust] [-o <output_bin>]",
            "check": "dado check <file.dado> [--frontend=selfhost|rust]",
            "fix": "dado fix <file.dado> [--frontend=selfhost|rust]",
            "init": "dado init [project_name]",
            "add": "dado add <path> [--name <alias>] [--sidecar] [--timeout-ms <ms>] [--entry <file>] [--arg <val>...]",
            "remove": "dado remove <alias>",
            "list": "dado list [dir]",
            "map": "dado map <file.dado> [--frontend=selfhost|rust]",
            "def": "dado def <file.dado> <symbol> [--frontend=selfhost|rust]",
            "refs": "dado refs <file.dado> <symbol> [--frontend=selfhost|rust]",
            "inspect": "dado inspect <file.dado> <symbol> [--frontend=selfhost|rust]",
            "trace": "dado trace <file.dado> [--frontend=selfhost|rust] [--cell <name>] [--line <N>] [--watch a,b] [--max-steps <K>] [-- --arg val...]",
            "refactor": "dado refactor rename <file.dado> <old> <new> [--apply] [--frontend=selfhost|rust] | swap <file.dado> <wire> <old_cell> <new_cell> [--use-path <p>] [--apply] [--frontend=selfhost|rust]",
            "test": "dado test <file.dado> <cell>|--cell <cell> --in '<json>|@-|@file.json' [--mock-cap <file.json>] [--frontend=selfhost|rust] | dado test <file.dado> --fn <fn> [--args|--in '<json>'] [--expect '<json>'] [--cases <file.json>] [--frontend=selfhost|rust]",
            "doc": "dado doc [pack]"
        }
    });
    println!("{}", serde_json::to_string_pretty(&help).unwrap());
}

#[derive(Default)]
struct RunFlags {
    schema: bool,
    help: bool,
    write_fix: bool,
    profile: bool,
    max_chars: Option<usize>,
    frontend: FrontendKind,
}

fn split_dado_and_tool_flags(rest: &[String]) -> Result<(PathBuf, RunFlags, Vec<String>), String> {
    if rest.is_empty() {
        return Err("missing <file.dado> argument".into());
    }
    let file = PathBuf::from(&rest[0]);
    let mut flags = RunFlags {
        frontend: default_frontend(),
        ..RunFlags::default()
    };
    let mut tool_args = Vec::new();
    let mut passthrough = false;

    let mut i = 1usize;
    while i < rest.len() {
        let a = &rest[i];
        if passthrough {
            tool_args.push(a.clone());
            i += 1;
            continue;
        }
        if a == "--" {
            passthrough = true;
            i += 1;
            continue;
        }
        if a == "--schema" {
            flags.schema = true;
        } else if a == "--help" {
            flags.help = true;
        } else if a == "--write-fix" {
            flags.write_fix = true;
        } else if a == "--profile" {
            flags.profile = true;
        } else if let Some(fe) = a.strip_prefix("--frontend=") {
            flags.frontend = parse_frontend_val(fe)?;
        } else if a == "--frontend" {
            if i + 1 >= rest.len() {
                return Err("missing value for '--frontend'".into());
            }
            i += 1;
            flags.frontend = parse_frontend_val(&rest[i])?;
        } else if let Some(n) = a.strip_prefix("--max-chars=") {
            match n.parse::<usize>() {
                Ok(v) if v > 0 => flags.max_chars = Some(v),
                _ => return Err(format!("invalid '--max-chars' value '{}'", n)),
            }
        } else if a == "--max-chars" {
            if i + 1 >= rest.len() {
                return Err("missing value for '--max-chars'".into());
            }
            i += 1;
            match rest[i].parse::<usize>() {
                Ok(v) if v > 0 => flags.max_chars = Some(v),
                _ => return Err(format!("invalid '--max-chars' value '{}'", rest[i])),
            }
        } else {
            tool_args.push(a.clone());
        }
        i += 1;
    }
    Ok((file, flags, tool_args))
}

fn emit_json(v: &JsonValue, max_chars: Option<usize>) {
    let raw = serde_json::to_string(v).unwrap();
    if let Some(limit) = max_chars {
        let (kept, trunc) = truncate_chars(&raw, limit);
        if trunc > 0 {
            println!("{}", serde_json::json!({"truncated_chars": trunc, "preview": kept}));
            return;
        }
    }
    println!("{}", raw);
}

fn compact_repairs(rs: &[RepairReceipt]) -> Vec<String> {
    rs.iter().map(|r| r.compact()).collect()
}

fn cmd_ast(rest: &[String]) -> ExitCode {
    if rest.is_empty() {
        println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": "usage: dado ast <file.dado> [--entry-only] [--frontend=selfhost|rust]"}));
        return ExitCode::from(2);
    }
    let file = Path::new(&rest[0]);
    let mut entry_only = false;
    let mut frontend = default_frontend();
    let mut i = 1usize;
    while i < rest.len() {
        if rest[i] == "--entry-only" {
            entry_only = true;
        } else if let Some(fe) = rest[i].strip_prefix("--frontend=") {
            match parse_frontend_val(fe) {
                Ok(k) => frontend = k,
                Err(e) => {
                    println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": e}));
                    return ExitCode::from(2);
                }
            }
        } else if rest[i] == "--frontend" {
            if i + 1 >= rest.len() {
                println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": "missing value for '--frontend'"}));
                return ExitCode::from(2);
            }
            i += 1;
            match parse_frontend_val(&rest[i]) {
                Ok(k) => frontend = k,
                Err(e) => {
                    println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": e}));
                    return ExitCode::from(2);
                }
            }
        } else {
            println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": format!("unknown flag '{}' for dado ast", rest[i])}));
            return ExitCode::from(2);
        }
        i += 1;
    }
    let (ctx, mut prog) = match load_ctx_and_prog_with_frontend(file, frontend) {
        Ok(x) => x,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "PRJ_ERR", "msg": e}));
            return ExitCode::from(1);
        }
    };
    let registry = match ctx.build_registry() {
        Ok(r) => r,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "CAP_REG", "msg": e}));
            return ExitCode::from(1);
        }
    };
    let report = check_program(&mut prog, &registry, false);
    let mut diags = prog.diags.clone();
    diags.extend(report.diags);
    if !diags.is_empty() {
        println!("{}", serde_json::json!({"ok": false, "diagnostics": diags}));
        return ExitCode::from(1);
    }
    if entry_only {
        if let Some(m) = prog.modules.get(&prog.entry_file) {
            println!("{}", serde_json::to_string(m).unwrap());
            return ExitCode::SUCCESS;
        }
    }
    let modules: BTreeMap<String, &Module> = prog
        .modules
        .iter()
        .map(|(p, m)| (p.to_string_lossy().replace('\\', "/"), m))
        .collect();
    let mut resp = serde_json::json!({
        "ok": true,
        "entry": prog.entry_file.to_string_lossy().replace('\\', "/"),
        "modules": modules
    });
    if frontend == FrontendKind::Selfhost {
        resp["frontend"] = serde_json::json!("selfhost");
    }
    println!("{}", resp);
    ExitCode::SUCCESS
}

fn cmd_run_ast(rest: &[String]) -> ExitCode {
    let (file, flags, tool_args) = match split_dado_and_tool_flags(rest) {
        Ok(x) => x,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": e}));
            return ExitCode::from(2);
        }
    };
    if flags.write_fix {
        println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": "'--write-fix' is forbidden on 'dado run-ast'"}));
        return ExitCode::from(2);
    }
    let raw = match std::fs::read_to_string(&file) {
        Ok(s) => s,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "AST_IO", "msg": format!("cannot read '{}': {}", file.display(), e)}));
            return ExitCode::from(1);
        }
    };
    let val: JsonValue = match serde_json::from_str(&raw) {
        Ok(v) => v,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "AST_JSON", "msg": e.to_string()}));
            return ExitCode::from(1);
        }
    };

    let ctx = match ProjectContext::discover_for_file(&file) {
        Ok(c) => c,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "PRJ_ERR", "msg": e}));
            return ExitCode::from(1);
        }
    };
    let loader = ctx.source_loader();

    let mut prog = if val.get("modules").is_some() && val.get("entry").is_some() {
        let entry_s = val["entry"].as_str().unwrap_or("main.dado");
        let mods_val = val["modules"].clone();
        let mods_map: BTreeMap<String, Module> = match serde_json::from_value(mods_val) {
            Ok(m) => m,
            Err(e) => {
                println!("{}", serde_json::json!({"ok": false, "code": "AST_SCHEMA", "msg": e.to_string()}));
                return ExitCode::from(1);
            }
        };
        let path_map: BTreeMap<PathBuf, Module> = mods_map
            .into_iter()
            .map(|(k, v)| (PathBuf::from(k), v))
            .collect();
        Program::from_modules_with(PathBuf::from(entry_s), path_map, &loader)
    } else {
        let m: Module = match serde_json::from_value(val) {
            Ok(m) => m,
            Err(e) => {
                println!("{}", serde_json::json!({"ok": false, "code": "AST_SCHEMA", "msg": e.to_string()}));
                return ExitCode::from(1);
            }
        };
        let entry_p = if m.file.is_empty() {
            file.clone()
        } else {
            PathBuf::from(&m.file)
        };
        let mut map = BTreeMap::new();
        map.insert(entry_p.clone(), m);
        Program::from_modules_with(entry_p, map, &loader)
    };

    execute_loaded_program(&ctx, &mut prog, flags, &tool_args, true)
}

fn cmd_run(rest: &[String]) -> ExitCode {
    let (file, flags, tool_args) = match split_dado_and_tool_flags(rest) {
        Ok(x) => x,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": e}));
            return ExitCode::from(2);
        }
    };
    if flags.frontend == FrontendKind::Selfhost && flags.write_fix {
        println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": "'--write-fix' is forbidden with the selfhost frontend (use 'dado fix' or '--frontend=rust')"}));
        return ExitCode::from(2);
    }

    let strict_caps = flags.frontend == FrontendKind::Selfhost;
    let (ctx, mut prog) = match load_ctx_and_prog_with_frontend(&file, flags.frontend) {
        Ok(x) => x,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "PRJ_ERR", "msg": e}));
            return ExitCode::from(1);
        }
    };
    execute_loaded_program(&ctx, &mut prog, flags, &tool_args, strict_caps)
}

fn execute_loaded_program(
    ctx: &ProjectContext,
    prog: &mut dado_lang::loader::Program,
    flags: RunFlags,
    tool_args: &[String],
    strict_caps: bool,
) -> ExitCode {
    let registry = match ctx.build_registry() {
        Ok(r) => r,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "CAP_REG", "msg": e}));
            return ExitCode::from(1);
        }
    };
    let report = check_program(prog, &registry, !strict_caps);

    let mut all_diags = prog.diags.clone();
    all_diags.extend(report.diags.clone());
    let mut all_repairs = prog.repairs.clone();
    all_repairs.extend(report.repairs.clone());

    if !all_diags.is_empty() {
        println!(
            "{}",
            serde_json::json!({
                "ok": false,
                "code": all_diags[0].code,
                "repairs": compact_repairs(&all_repairs),
                "diagnostics": all_diags
            })
        );
        return ExitCode::from(1);
    }

    if flags.write_fix && !all_repairs.is_empty() {
        if let Some(entry_mod) = prog.modules.get(&prog.entry_file) {
            let formatted = format_module(entry_mod);
            let _ = std::fs::write(&prog.entry_file, formatted);
        }
    }

    let Some(sig) = entry_signature(prog) else {
        println!("{}", serde_json::json!({"ok": false, "code": "RUN002", "msg": "no entry cell/wire"}));
        return ExitCode::from(1);
    };

    if flags.schema || flags.help {
        emit_json(&synthesize_schema(&sig, &prog.canon_types), flags.max_chars);
        return ExitCode::SUCCESS;
    }

    let inputs = match parse_tool_args(tool_args, &sig.inputs, &prog.canon_types) {
        Ok(m) => m,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "IN_ARG", "msg": e, "schema": synthesize_schema(&sig, &prog.canon_types)}));
            return ExitCode::from(2);
        }
    };

    let mut host = match ctx.build_host(RunMode::Run, MockStore::default()) {
        Ok(h) => h,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "CAP_HOST", "msg": e}));
            return ExitCode::from(1);
        }
    };
    let env_profile = env_profile_stderr_enabled();
    let (res, prof_opt) =
        Vm::run_entry_profiled(prog, &mut host, inputs, flags.profile || env_profile);
    if env_profile {
        if let Some(ref prof) = prof_opt {
            emit_profile_stderr(prof);
        }
    }
    match res {
        Ok(val) => {
            let mut out = serde_json::json!({ "ok": true, "mode": "run", "out": val.to_json() });
            if !all_repairs.is_empty() {
                out["repairs"] = serde_json::json!(compact_repairs(&all_repairs));
            }
            if !report.auto_added_caps.is_empty() {
                out["auto_added_caps"] = serde_json::json!(report.auto_added_caps);
            }
            if !host.rt_host.ops_counts.is_empty() {
                out["ops"] = serde_json::json!(host.rt_host.ops_counts);
            }
            if flags.profile {
                if let Some(prof) = prof_opt {
                    out["profile"] = serde_json::to_value(prof).unwrap();
                }
            }
            emit_json(&out, flags.max_chars);
            ExitCode::SUCCESS
        }
        Err(fault) => {
            let mut fv = serde_json::to_value(fault).unwrap();
            if flags.profile {
                if let Some(prof) = prof_opt {
                    fv["profile"] = serde_json::to_value(prof).unwrap();
                }
            }
            emit_json(&fv, flags.max_chars);
            ExitCode::from(1)
        }
    }
}

fn cmd_build(rest: &[String]) -> ExitCode {
    if rest.is_empty() {
        println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": "usage: dado build <file.dado> [--frontend=selfhost|rust] [-o <output_bin>]"}));
        return ExitCode::from(2);
    }
    let started = std::time::Instant::now();
    let entry_path = PathBuf::from(&rest[0]);
    let mut out_path: Option<PathBuf> = None;
    let mut frontend = default_frontend();
    let mut i = 1usize;
    while i < rest.len() {
        if (rest[i] == "-o" || rest[i] == "--out") && i + 1 < rest.len() {
            i += 1;
            out_path = Some(PathBuf::from(&rest[i]));
        } else if let Some(v) = rest[i].strip_prefix("--out=") {
            out_path = Some(PathBuf::from(v));
        } else if let Some(fe) = rest[i].strip_prefix("--frontend=") {
            match parse_frontend_val(fe) {
                Ok(k) => frontend = k,
                Err(e) => {
                    println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": e}));
                    return ExitCode::from(2);
                }
            }
        } else if rest[i] == "--frontend" {
            if i + 1 >= rest.len() {
                println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": "missing value for '--frontend'"}));
                return ExitCode::from(2);
            }
            i += 1;
            match parse_frontend_val(&rest[i]) {
                Ok(k) => frontend = k,
                Err(e) => {
                    println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": e}));
                    return ExitCode::from(2);
                }
            }
        } else {
            println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": format!("unknown build flag '{}'", rest[i])}));
            return ExitCode::from(2);
        }
        i += 1;
    }

    let (ctx, mut prog) = match load_ctx_and_prog_with_frontend(&entry_path, frontend) {
        Ok(x) => x,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "PRJ_ERR", "msg": e}));
            return ExitCode::from(1);
        }
    };
    let registry = match ctx.build_registry() {
        Ok(r) => r,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "CAP_REG", "msg": e}));
            return ExitCode::from(1);
        }
    };
    let report = check_program(&mut prog, &registry, false);
    let mut all_diags = prog.diags.clone();
    all_diags.extend(report.diags.clone());
    if !all_diags.is_empty() {
        println!("{}", serde_json::json!({"ok": false, "code": "BLD001", "diagnostics": all_diags}));
        return ExitCode::from(1);
    }

    let sidecar_packs = ctx.sidecar_pack_names();
    let used_ext = find_used_external_packs(&prog, &report.effective_caps, &registry, &sidecar_packs);
    if !used_ext.is_empty() {
        println!(
            "{}",
            serde_json::json!({
                "ok": false,
                "code": "BLD002",
                "msg": format!(
                    "program uses external sidecar pack(s) [{}] which cannot be embedded in a standalone binary; run via 'dado run'",
                    used_ext.join(", ")
                ),
                "external_packs": used_ext
            })
        );
        return ExitCode::from(1);
    }

    let Some(sig) = entry_signature(&prog) else {
        println!("{}", serde_json::json!({"ok": false, "code": "BLD002", "msg": "no entry cell or wire found to build"}));
        return ExitCode::from(1);
    };

    let target_path = out_path.unwrap_or_else(|| {
        let ext = if cfg!(windows) { ".exe" } else { "" };
        PathBuf::from(format!("{}{}", sig.name, ext))
    });

    let mut all_repairs = prog.repairs.clone();
    all_repairs.extend(report.repairs.clone());

    let loader = ctx.source_loader();
    let payload = match pack_program(&prog, &loader) {
        Ok(p) => p,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "BLD_PACK", "msg": e}));
            return ExitCode::from(1);
        }
    };
    match write_standalone_binary(&payload, &target_path) {
        Ok(size_bytes) => {
            let mut resp = serde_json::json!({
                "ok": true,
                "op": "build",
                "tool": sig.name,
                "kind": sig.kind,
                "output": target_path.display().to_string(),
                "modules": payload.files.len(),
                "size_bytes": size_bytes,
                "caps": report.effective_caps,
                "build_ms": started.elapsed().as_millis()
            });
            if frontend == FrontendKind::Selfhost {
                resp["frontend"] = serde_json::json!("selfhost");
            }
            if !all_repairs.is_empty() {
                resp["repairs"] = serde_json::json!(compact_repairs(&all_repairs));
            }
            println!("{}", resp);
            ExitCode::SUCCESS
        }
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "BLD_IO", "msg": e}));
            ExitCode::from(1)
        }
    }
}

fn cmd_init(rest: &[String]) -> ExitCode {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let manifest_path = cwd.join("dado.toml");
    if manifest_path.exists() {
        println!("{}", serde_json::json!({"ok": false, "code": "PRJ_EXISTS", "msg": "dado.toml already exists in current directory"}));
        return ExitCode::from(1);
    }
    let name = rest
        .first()
        .cloned()
        .unwrap_or_else(|| {
            cwd.file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "dado-app".into())
        });
    let manifest = DadoManifest {
        project: ProjectMeta {
            name: name.clone(),
            entry: Some("main.dado".into()),
        },
        packages: BTreeMap::new(),
        capabilities: BTreeMap::new(),
    };
    if let Err(e) = save_manifest_file(&manifest_path, &manifest) {
        println!("{}", serde_json::json!({"ok": false, "code": "PRJ_IO", "msg": e}));
        return ExitCode::from(1);
    }
    let main_path = cwd.join("main.dado");
    let mut created_main = false;
    if !main_path.exists() {
        let mut safe_name = String::new();
        for ch in name.chars() {
            match ch {
                '\\' => safe_name.push_str("\\\\"),
                '"' => safe_name.push_str("\\\""),
                '{' => safe_name.push_str("{{"),
                '}' => safe_name.push_str("}}"),
                '\n' => safe_name.push_str("\\n"),
                '\r' => safe_name.push_str("\\r"),
                '\t' => safe_name.push_str("\\t"),
                c if (c as u32) < 0x20 => {}
                c => safe_name.push(c),
            }
        }
        let starter = format!(
            "cell main {{\n  in  {{ name: str = \"world\" }}\n  out {{ message: str }}\n  run {{\n    {{ message: f\"hello {{name}} from {}\" }}\n  }}\n}}\n",
            safe_name
        );
        if std::fs::write(&main_path, starter).is_ok() {
            created_main = true;
        }
    }
    println!(
        "{}",
        serde_json::json!({
            "ok": true,
            "op": "init",
            "name": name,
            "manifest": manifest_path.display().to_string(),
            "created_main": created_main
        })
    );
    ExitCode::SUCCESS
}

fn cmd_add(rest: &[String]) -> ExitCode {
    if rest.is_empty() {
        println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": "usage: dado add <path> [--name <alias>] [--sidecar] [--entry <file>] [--arg <val>...]"}));
        return ExitCode::from(2);
    }
    let target_raw = &rest[0];
    let mut alias_opt: Option<String> = None;
    let mut force_sidecar = false;
    let mut entry_opt: Option<String> = None;
    let mut sidecar_args: Vec<String> = Vec::new();
    let mut timeout_ms_opt: Option<u64> = None;
    let mut i = 1usize;
    while i < rest.len() {
        if rest[i] == "--name" && i + 1 < rest.len() {
            i += 1;
            alias_opt = Some(rest[i].clone());
        } else if let Some(v) = rest[i].strip_prefix("--name=") {
            alias_opt = Some(v.to_string());
        } else if rest[i] == "--sidecar" {
            force_sidecar = true;
        } else if rest[i] == "--timeout-ms" && i + 1 < rest.len() {
            i += 1;
            match rest[i].parse::<u64>() {
                Ok(v) if (MIN_INVOKE_TIMEOUT_MS..=MAX_INVOKE_TIMEOUT_MS).contains(&v) => {
                    timeout_ms_opt = Some(v);
                }
                _ => {
                    println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": format!("'--timeout-ms' must be {}..={}", MIN_INVOKE_TIMEOUT_MS, MAX_INVOKE_TIMEOUT_MS)}));
                    return ExitCode::from(2);
                }
            }
        } else if let Some(v) = rest[i].strip_prefix("--timeout-ms=") {
            match v.parse::<u64>() {
                Ok(ms) if (MIN_INVOKE_TIMEOUT_MS..=MAX_INVOKE_TIMEOUT_MS).contains(&ms) => {
                    timeout_ms_opt = Some(ms);
                }
                _ => {
                    println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": format!("'--timeout-ms' must be {}..={}", MIN_INVOKE_TIMEOUT_MS, MAX_INVOKE_TIMEOUT_MS)}));
                    return ExitCode::from(2);
                }
            }
        } else if rest[i] == "--entry" && i + 1 < rest.len() {
            i += 1;
            entry_opt = Some(rest[i].clone());
        } else if let Some(v) = rest[i].strip_prefix("--entry=") {
            entry_opt = Some(v.to_string());
        } else if rest[i] == "--arg" && i + 1 < rest.len() {
            i += 1;
            sidecar_args.push(rest[i].clone());
        } else if let Some(v) = rest[i].strip_prefix("--arg=") {
            sidecar_args.push(v.to_string());
        } else {
            println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": format!("unknown flag '{}' for dado add", rest[i])}));
            return ExitCode::from(2);
        }
        i += 1;
    }

    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let (manifest_path, manifest_dir, mut manifest) = match find_or_prepare_manifest(&cwd) {
        Ok(x) => x,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "PRJ_ERR", "msg": e}));
            return ExitCode::from(1);
        }
    };

    let target_path = resolve_path(&cwd, target_raw);
    if !target_path.exists() {
        println!("{}", serde_json::json!({"ok": false, "code": "ADD_NOT_FOUND", "msg": format!("target '{}' does not exist", target_raw)}));
        return ExitCode::from(1);
    }

    let is_dado_file = target_path.is_file()
        && target_path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("dado"))
            .unwrap_or(false);
    let treat_as_sidecar = force_sidecar || (target_path.is_file() && !is_dado_file);

    let stored_path = relative_or_normalized(&manifest_dir, &target_path);

    if treat_as_sidecar {
        let (sm, specs) = match probe_sidecar_manifest(
            &target_path,
            &sidecar_args,
            Some(&manifest_dir),
            alias_opt.as_deref(),
        ) {
            Ok(x) => x,
            Err(e) => {
                println!("{}", serde_json::json!({"ok": false, "code": "SIDECAR_INVALID", "msg": e}));
                return ExitCode::from(1);
            }
        };
        let pack_name = sm.pack.clone();
        if manifest.packages.contains_key(&pack_name) {
            println!("{}", serde_json::json!({"ok": false, "code": "ADD_COLLISION", "msg": format!("name '{}' is already used by a package", pack_name)}));
            return ExitCode::from(1);
        }
        manifest.capabilities.insert(
            pack_name.clone(),
            CapabilityEntry {
                sidecar: stored_path.clone(),
                args: sidecar_args,
                timeout_ms: timeout_ms_opt,
            },
        );
        if let Err(e) = save_manifest_file(&manifest_path, &manifest) {
            println!("{}", serde_json::json!({"ok": false, "code": "PRJ_IO", "msg": e}));
            return ExitCode::from(1);
        }
        let op_names: Vec<String> = specs.iter().map(|s| format!("{}.{}", s.pack, s.op)).collect();
        println!(
            "{}",
            serde_json::json!({
                "ok": true,
                "op": "add",
                "kind": "capability",
                "pack": pack_name,
                "sidecar": stored_path,
                "ops": op_names,
                "manifest": manifest_path.display().to_string()
            })
        );
        return ExitCode::SUCCESS;
    }

    // Reusable `.dado` package
    if target_path.is_dir() {
        let has_dado = std::fs::read_dir(&target_path)
            .ok()
            .map(|rd| {
                rd.filter_map(|e| e.ok()).any(|e| {
                    e.path()
                        .extension()
                        .and_then(|x| x.to_str())
                        .map(|x| x.eq_ignore_ascii_case("dado"))
                        .unwrap_or(false)
                })
            })
            .unwrap_or(false);
        if !has_dado && entry_opt.is_none() {
            println!("{}", serde_json::json!({"ok": false, "code": "ADD_EMPTY", "msg": format!("directory '{}' contains no .dado files (pass --entry if nested)", target_raw)}));
            return ExitCode::from(1);
        }
    }

    let alias = alias_opt.unwrap_or_else(|| {
        target_path
            .file_stem()
            .or_else(|| target_path.file_name())
            .map(|n| n.to_string_lossy().to_lowercase().replace(' ', "_"))
            .unwrap_or_else(|| "pkg".into())
    });
    if !is_valid_pkg_alias(&alias) {
        println!("{}", serde_json::json!({"ok": false, "code": "ADD_ALIAS", "msg": format!("invalid package alias '{}' (use lowercase letters, digits, '_', '-')", alias)}));
        return ExitCode::from(2);
    }
    if manifest.capabilities.contains_key(&alias) {
        println!("{}", serde_json::json!({"ok": false, "code": "ADD_COLLISION", "msg": format!("name '{}' is already used by a capability pack", alias)}));
        return ExitCode::from(1);
    }

    manifest.packages.insert(
        alias.clone(),
        PackageEntry {
            path: stored_path.clone(),
            entry: entry_opt,
        },
    );
    if let Err(e) = save_manifest_file(&manifest_path, &manifest) {
        println!("{}", serde_json::json!({"ok": false, "code": "PRJ_IO", "msg": e}));
        return ExitCode::from(1);
    }
    println!(
        "{}",
        serde_json::json!({
            "ok": true,
            "op": "add",
            "kind": "package",
            "name": alias,
            "import": format!("@{}", alias),
            "path": stored_path,
            "manifest": manifest_path.display().to_string()
        })
    );
    ExitCode::SUCCESS
}

fn cmd_remove(rest: &[String]) -> ExitCode {
    if rest.is_empty() {
        println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": "usage: dado remove <alias>"}));
        return ExitCode::from(2);
    }
    let alias = &rest[0];
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let ctx = match ProjectContext::discover_from_dir(&cwd) {
        Ok(c) => c,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "PRJ_ERR", "msg": e}));
            return ExitCode::from(1);
        }
    };
    let Some(manifest_path) = ctx.manifest_path else {
        println!("{}", serde_json::json!({"ok": false, "code": "PRJ_NOT_FOUND", "msg": "no dado.toml found"}));
        return ExitCode::from(1);
    };
    let mut manifest = ctx.manifest;
    let removed_kind = if manifest.packages.remove(alias).is_some() {
        "package"
    } else if manifest.capabilities.remove(alias).is_some() {
        "capability"
    } else {
        println!("{}", serde_json::json!({"ok": false, "code": "REM_NOT_FOUND", "msg": format!("'{}' not found in dado.toml", alias)}));
        return ExitCode::from(1);
    };
    if let Err(e) = save_manifest_file(&manifest_path, &manifest) {
        println!("{}", serde_json::json!({"ok": false, "code": "PRJ_IO", "msg": e}));
        return ExitCode::from(1);
    }
    println!(
        "{}",
        serde_json::json!({
            "ok": true,
            "op": "remove",
            "kind": removed_kind,
            "name": alias,
            "manifest": manifest_path.display().to_string()
        })
    );
    ExitCode::SUCCESS
}

fn cmd_list(rest: &[String]) -> ExitCode {
    let dir = rest
        .first()
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let ctx = match ProjectContext::discover_from_dir(&dir) {
        Ok(c) => c,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "PRJ_ERR", "msg": e}));
            return ExitCode::from(1);
        }
    };
    let pkgs: Vec<JsonValue> = ctx
        .manifest
        .packages
        .iter()
        .map(|(k, v)| serde_json::json!({"name": k, "import": format!("@{}", k), "path": v.path, "entry": v.entry}))
        .collect();
    let caps: Vec<JsonValue> = ctx
        .sidecars
        .iter()
        .map(|s| {
            serde_json::json!({
                "pack": s.manifest.pack,
                "sidecar": s.config.bin.display().to_string(),
                "ops": s.op_specs.iter().map(|o| o.op.clone()).collect::<Vec<_>>()
            })
        })
        .collect();
    println!(
        "{}",
        serde_json::json!({
            "ok": true,
            "manifest": ctx.manifest_path.map(|p| p.display().to_string()),
            "builtin_packs": builtin_packs(),
            "packages": pkgs,
            "capabilities": caps
        })
    );
    ExitCode::SUCCESS
}

fn find_or_prepare_manifest(cwd: &Path) -> Result<(PathBuf, PathBuf, DadoManifest), String> {
    let mut cur = Some(cwd);
    while let Some(dir) = cur {
        let candidate = dir.join("dado.toml");
        if candidate.is_file() {
            let raw = std::fs::read_to_string(&candidate).map_err(|e| e.to_string())?;
            let m: DadoManifest = toml::from_str(&raw).map_err(|e| e.to_string())?;
            return Ok((candidate, dir.to_path_buf(), m));
        }
        cur = dir.parent();
    }
    let manifest_path = cwd.join("dado.toml");
    let name = cwd
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "dado-app".into());
    let m = DadoManifest {
        project: ProjectMeta {
            name,
            entry: None,
        },
        packages: BTreeMap::new(),
        capabilities: BTreeMap::new(),
    };
    Ok((manifest_path, cwd.to_path_buf(), m))
}

fn relative_or_normalized(base_dir: &Path, target: &Path) -> String {
    let canon_base = std::fs::canonicalize(base_dir).unwrap_or_else(|_| base_dir.to_path_buf());
    let canon_target = std::fs::canonicalize(target).unwrap_or_else(|_| target.to_path_buf());
    if let Ok(rel) = canon_target.strip_prefix(&canon_base) {
        format!("./{}", rel.to_string_lossy().replace('\\', "/"))
    } else {
        target.to_string_lossy().replace('\\', "/")
    }
}

fn cmd_check(rest: &[String]) -> ExitCode {
    if rest.is_empty() {
        println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": "missing <file.dado>"}));
        return ExitCode::from(2);
    }
    let mut frontend = default_frontend();
    let mut i = 1usize;
    while i < rest.len() {
        if let Some(fe) = rest[i].strip_prefix("--frontend=") {
            match parse_frontend_val(fe) {
                Ok(k) => frontend = k,
                Err(e) => {
                    println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": e}));
                    return ExitCode::from(2);
                }
            }
        } else if rest[i] == "--frontend" {
            if i + 1 >= rest.len() {
                println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": "missing value for '--frontend'"}));
                return ExitCode::from(2);
            }
            i += 1;
            match parse_frontend_val(&rest[i]) {
                Ok(k) => frontend = k,
                Err(e) => {
                    println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": e}));
                    return ExitCode::from(2);
                }
            }
        } else {
            println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": format!("unknown flag '{}' for dado check", rest[i])}));
            return ExitCode::from(2);
        }
        i += 1;
    }
    let (ctx, mut prog) = match load_ctx_and_prog_with_frontend(Path::new(&rest[0]), frontend) {
        Ok(x) => x,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "PRJ_ERR", "msg": e}));
            return ExitCode::from(1);
        }
    };
    let registry = match ctx.build_registry() {
        Ok(r) => r,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "CAP_REG", "msg": e}));
            return ExitCode::from(1);
        }
    };
    let report = check_program(&mut prog, &registry, false);
    let mut diags = prog.diags;
    diags.extend(report.diags);
    let mut repairs = prog.repairs;
    repairs.extend(report.repairs);
    let ok = diags.is_empty();
    let mut resp = serde_json::json!({
        "ok": ok,
        "caps": report.effective_caps,
        "repairs": compact_repairs(&repairs),
        "diagnostics": diags
    });
    if frontend == FrontendKind::Selfhost {
        resp["frontend"] = serde_json::json!("selfhost");
    }
    println!("{}", resp);
    if ok { ExitCode::SUCCESS } else { ExitCode::from(1) }
}

fn cmd_fix(rest: &[String]) -> ExitCode {
    if rest.is_empty() {
        println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": "usage: dado fix <file.dado> [--frontend=selfhost|rust]"}));
        return ExitCode::from(2);
    }
    let mut frontend = default_frontend();
    let mut i = 1usize;
    while i < rest.len() {
        if let Some(fe) = rest[i].strip_prefix("--frontend=") {
            match parse_frontend_val(fe) {
                Ok(k) => frontend = k,
                Err(e) => {
                    println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": e}));
                    return ExitCode::from(2);
                }
            }
        } else if rest[i] == "--frontend" {
            if i + 1 >= rest.len() {
                println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": "missing value for '--frontend'"}));
                return ExitCode::from(2);
            }
            i += 1;
            match parse_frontend_val(&rest[i]) {
                Ok(k) => frontend = k,
                Err(e) => {
                    println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": e}));
                    return ExitCode::from(2);
                }
            }
        } else {
            println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": format!("unknown flag '{}' for dado fix", rest[i])}));
            return ExitCode::from(2);
        }
        i += 1;
    }

    let (ctx, mut prog, sh_formatted) = match load_ctx_and_prog_with_selfhost_opts(
        Path::new(&rest[0]),
        frontend,
        frontend == FrontendKind::Selfhost,
    ) {
        Ok(x) => x,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "PRJ_ERR", "msg": e}));
            return ExitCode::from(1);
        }
    };
    let registry = match ctx.build_registry() {
        Ok(r) => r,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "CAP_REG", "msg": e}));
            return ExitCode::from(1);
        }
    };
    let allow_auto_caps = frontend == FrontendKind::Rust;
    let report = check_program(&mut prog, &registry, allow_auto_caps);
    let mut diags = prog.diags.clone();
    diags.extend(report.diags.clone());
    let mut repairs = prog.repairs.clone();
    repairs.extend(report.repairs.clone());

    if !diags.is_empty() {
        println!("{}", serde_json::json!({"ok": false, "diagnostics": diags}));
        return ExitCode::from(1);
    }

    let mut written = Vec::new();
    let mut skipped_pkg_files = Vec::new();
    for (path, module) in &prog.modules {
        if ctx.is_package_module(path) {
            skipped_pkg_files.push(path.display().to_string());
            continue;
        }
        let formatted = if frontend == FrontendKind::Selfhost {
            match sh_formatted.as_ref().and_then(|m| m.get(path)) {
                Some(s) => s.clone(),
                None => format_module(module),
            }
        } else {
            format_module(module)
        };
        if let Err(e) = std::fs::write(path, formatted) {
            println!("{}", serde_json::json!({"ok": false, "code": "FIX_IO", "msg": e.to_string()}));
            return ExitCode::from(1);
        }
        written.push(path.display().to_string());
    }
    let mut resp = serde_json::json!({
        "ok": true,
        "fixed_files": written,
        "skipped_package_files": skipped_pkg_files,
        "repairs": compact_repairs(&repairs),
        "auto_added_caps": report.auto_added_caps
    });
    if frontend == FrontendKind::Selfhost {
        resp["frontend"] = serde_json::json!("selfhost");
    }
    println!("{}", resp);
    ExitCode::SUCCESS
}

fn cmd_map(rest: &[String]) -> ExitCode {
    let (pos, frontend) = match parse_ide_args(rest) {
        Ok(x) => x,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": e}));
            return ExitCode::from(2);
        }
    };
    if pos.is_empty() {
        println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": "missing <file.dado>"}));
        return ExitCode::from(2);
    }
    if frontend == FrontendKind::Selfhost {
        return match run_selfhost_ide_query(Path::new(&pos[0]), "map", None) {
            Ok(SelfhostIdeOutcome::Result(out)) => {
                println!("{}", out);
                ExitCode::SUCCESS
            }
            Ok(SelfhostIdeOutcome::Diagnostics(diags)) => {
                println!("{}", serde_json::json!({"ok": false, "diagnostics": diags}));
                ExitCode::from(1)
            }
            Err(e) => {
                println!("{}", serde_json::json!({"ok": false, "code": "PRJ_ERR", "msg": e}));
                ExitCode::from(1)
            }
        };
    }
    let (ctx, mut prog) = match load_ctx_and_prog_rust(Path::new(&pos[0])) {
        Ok(x) => x,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "PRJ_ERR", "msg": e}));
            return ExitCode::from(1);
        }
    };
    let registry = match ctx.build_registry() {
        Ok(r) => r,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "CAP_REG", "msg": e}));
            return ExitCode::from(1);
        }
    };
    let report = check_program(&mut prog, &registry, true);
    let mut diags = prog.diags.clone();
    diags.extend(report.diags);
    if !diags.is_empty() {
        println!("{}", serde_json::json!({"ok": false, "diagnostics": diags}));
        return ExitCode::from(1);
    }
    println!("{}", serde_json::to_string(&extract_map(&prog)).unwrap());
    ExitCode::SUCCESS
}

fn cmd_def(rest: &[String]) -> ExitCode {
    let (pos, frontend) = match parse_ide_args(rest) {
        Ok(x) => x,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": e}));
            return ExitCode::from(2);
        }
    };
    if pos.len() < 2 {
        println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": "usage: dado def <file.dado> <symbol> [--frontend=selfhost|rust]"}));
        return ExitCode::from(2);
    }
    if frontend == FrontendKind::Selfhost {
        return match run_selfhost_ide_query(Path::new(&pos[0]), "def", Some(&pos[1])) {
            Ok(SelfhostIdeOutcome::Result(out)) => {
                let ok = out["ok"].as_bool().unwrap_or(false);
                println!("{}", out);
                if ok { ExitCode::SUCCESS } else { ExitCode::from(1) }
            }
            Ok(SelfhostIdeOutcome::Diagnostics(diags)) => {
                println!("{}", serde_json::json!({"ok": false, "diagnostics": diags}));
                ExitCode::from(1)
            }
            Err(e) => {
                println!("{}", serde_json::json!({"ok": false, "code": "PRJ_ERR", "msg": e}));
                ExitCode::from(1)
            }
        };
    }
    let (_, prog) = match load_ctx_and_prog_rust(Path::new(&pos[0])) {
        Ok(x) => x,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "PRJ_ERR", "msg": e}));
            return ExitCode::from(1);
        }
    };
    if !prog.diags.is_empty() {
        println!("{}", serde_json::json!({"ok": false, "diagnostics": prog.diags}));
        return ExitCode::from(1);
    }
    let out = find_defs(&prog, &pos[1]);
    let ok = out["ok"].as_bool().unwrap_or(false);
    println!("{}", out);
    if ok { ExitCode::SUCCESS } else { ExitCode::from(1) }
}

fn cmd_refs(rest: &[String]) -> ExitCode {
    let (pos, frontend) = match parse_ide_args(rest) {
        Ok(x) => x,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": e}));
            return ExitCode::from(2);
        }
    };
    if pos.len() < 2 {
        println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": "usage: dado refs <file.dado> <symbol> [--frontend=selfhost|rust]"}));
        return ExitCode::from(2);
    }
    if frontend == FrontendKind::Selfhost {
        return match run_selfhost_ide_query(Path::new(&pos[0]), "refs", Some(&pos[1])) {
            Ok(SelfhostIdeOutcome::Result(out)) => {
                println!("{}", out);
                ExitCode::SUCCESS
            }
            Ok(SelfhostIdeOutcome::Diagnostics(diags)) => {
                println!("{}", serde_json::json!({"ok": false, "diagnostics": diags}));
                ExitCode::from(1)
            }
            Err(e) => {
                println!("{}", serde_json::json!({"ok": false, "code": "PRJ_ERR", "msg": e}));
                ExitCode::from(1)
            }
        };
    }
    let (_, prog) = match load_ctx_and_prog_rust(Path::new(&pos[0])) {
        Ok(x) => x,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "PRJ_ERR", "msg": e}));
            return ExitCode::from(1);
        }
    };
    if !prog.diags.is_empty() {
        println!("{}", serde_json::json!({"ok": false, "diagnostics": prog.diags}));
        return ExitCode::from(1);
    }
    let out = find_refs(&prog, &pos[1]);
    println!("{}", out);
    ExitCode::SUCCESS
}

fn cmd_inspect(rest: &[String]) -> ExitCode {
    let (pos, frontend) = match parse_ide_args(rest) {
        Ok(x) => x,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": e}));
            return ExitCode::from(2);
        }
    };
    if pos.len() < 2 {
        println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": "usage: dado inspect <file.dado> <symbol> [--frontend=selfhost|rust]"}));
        return ExitCode::from(2);
    }
    if frontend == FrontendKind::Selfhost {
        return match run_selfhost_ide_query(Path::new(&pos[0]), "inspect", Some(&pos[1])) {
            Ok(SelfhostIdeOutcome::Result(out)) => {
                let ok = out["ok"].as_bool().unwrap_or(false);
                println!("{}", out);
                if ok { ExitCode::SUCCESS } else { ExitCode::from(1) }
            }
            Ok(SelfhostIdeOutcome::Diagnostics(diags)) => {
                println!("{}", serde_json::json!({"ok": false, "diagnostics": diags}));
                ExitCode::from(1)
            }
            Err(e) => {
                println!("{}", serde_json::json!({"ok": false, "code": "PRJ_ERR", "msg": e}));
                ExitCode::from(1)
            }
        };
    }
    let (ctx, prog) = match load_ctx_and_prog_rust(Path::new(&pos[0])) {
        Ok(x) => x,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "PRJ_ERR", "msg": e}));
            return ExitCode::from(1);
        }
    };
    if !prog.diags.is_empty() {
        println!("{}", serde_json::json!({"ok": false, "diagnostics": prog.diags}));
        return ExitCode::from(1);
    }
    let registry = match ctx.build_registry() {
        Ok(r) => r,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "CAP_REG", "msg": e}));
            return ExitCode::from(1);
        }
    };
    let out = inspect_symbol(&prog, &registry, &pos[1]);
    let ok = out["ok"].as_bool().unwrap_or(false);
    println!("{}", out);
    if ok { ExitCode::SUCCESS } else { ExitCode::from(1) }
}

fn cmd_trace(rest: &[String]) -> ExitCode {
    if rest.is_empty() {
        println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": "usage: dado trace <file.dado> [--frontend=selfhost|rust] [--cell <name>] [--line <N>] [--watch a,b] [--max-steps <K>] [-- --arg val...]"}));
        return ExitCode::from(2);
    }
    let file = PathBuf::from(&rest[0]);
    let mut filter = TraceFilter::default();
    let mut frontend = default_frontend();
    let mut tool_args = Vec::new();
    let mut passthrough = false;
    let mut i = 1usize;
    while i < rest.len() {
        let a = &rest[i];
        if passthrough {
            tool_args.push(a.clone());
            i += 1;
            continue;
        }
        if a == "--" {
            passthrough = true;
            i += 1;
            continue;
        }
        if let Some(fe) = a.strip_prefix("--frontend=") {
            match parse_frontend_val(fe) {
                Ok(k) => frontend = k,
                Err(e) => {
                    println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": e}));
                    return ExitCode::from(2);
                }
            }
        } else if a == "--frontend" {
            if i + 1 >= rest.len() {
                println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": "missing value for '--frontend'"}));
                return ExitCode::from(2);
            }
            i += 1;
            match parse_frontend_val(&rest[i]) {
                Ok(k) => frontend = k,
                Err(e) => {
                    println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": e}));
                    return ExitCode::from(2);
                }
            }
        } else if a == "--cell" {
            if i + 1 >= rest.len() {
                println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": "missing value for '--cell'"}));
                return ExitCode::from(2);
            }
            i += 1;
            filter.cell = Some(rest[i].clone());
        } else if let Some(v) = a.strip_prefix("--cell=") {
            filter.cell = Some(v.to_string());
        } else if a == "--line" {
            if i + 1 >= rest.len() {
                println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": "missing value for '--line'"}));
                return ExitCode::from(2);
            }
            i += 1;
            match rest[i].parse::<usize>() {
                Ok(n) if n > 0 => filter.breakpoint_line = Some(n),
                _ => {
                    println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": format!("invalid '--line' value '{}'", rest[i])}));
                    return ExitCode::from(2);
                }
            }
        } else if let Some(v) = a.strip_prefix("--line=") {
            match v.parse::<usize>() {
                Ok(n) if n > 0 => filter.breakpoint_line = Some(n),
                _ => {
                    println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": format!("invalid '--line' value '{}'", v)}));
                    return ExitCode::from(2);
                }
            }
        } else if a == "--max-steps" {
            if i + 1 >= rest.len() {
                println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": "missing value for '--max-steps'"}));
                return ExitCode::from(2);
            }
            i += 1;
            match rest[i].parse::<usize>() {
                Ok(n) if n > 0 => filter.max_events = n.clamp(1, 200),
                _ => {
                    println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": format!("invalid '--max-steps' value '{}'", rest[i])}));
                    return ExitCode::from(2);
                }
            }
        } else if let Some(v) = a.strip_prefix("--max-steps=") {
            match v.parse::<usize>() {
                Ok(n) if n > 0 => filter.max_events = n.clamp(1, 200),
                _ => {
                    println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": format!("invalid '--max-steps' value '{}'", v)}));
                    return ExitCode::from(2);
                }
            }
        } else if a == "--watch" {
            if i + 1 >= rest.len() {
                println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": "missing value for '--watch'"}));
                return ExitCode::from(2);
            }
            i += 1;
            filter.watch = rest[i].split(',').filter(|s| !s.is_empty()).map(|s| s.to_string()).collect();
        } else if let Some(v) = a.strip_prefix("--watch=") {
            filter.watch = v.split(',').filter(|s| !s.is_empty()).map(|s| s.to_string()).collect::<BTreeSet<_>>();
        } else {
            tool_args.push(a.clone());
        }
        i += 1;
    }

    let (ctx, mut prog) = match load_ctx_and_prog_with_frontend(&file, frontend) {
        Ok(x) => x,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "PRJ_ERR", "msg": e}));
            return ExitCode::from(1);
        }
    };
    let registry = match ctx.build_registry() {
        Ok(r) => r,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "CAP_REG", "msg": e}));
            return ExitCode::from(1);
        }
    };
    let report = check_program(&mut prog, &registry, frontend == FrontendKind::Rust);
    let mut all_diags = prog.diags.clone();
    all_diags.extend(report.diags);
    if !all_diags.is_empty() {
        println!("{}", serde_json::json!({"ok": false, "diagnostics": all_diags}));
        return ExitCode::from(1);
    }

    if let Some(ref target_cell) = filter.cell {
        let valid = !target_cell.is_empty()
            && (prog.resolve_entry_or_unique_cell(target_cell).is_some()
                || prog.resolve_entry_or_unique_wire(target_cell).is_some()
                || prog.cells.contains_key(target_cell)
                || prog.wires.contains_key(target_cell));
        if !valid {
            println!("{}", serde_json::json!({
                "ok": false,
                "code": "IDE_NOT_FOUND",
                "msg": format!("unknown cell/wire '{}' for --cell", target_cell)
            }));
            return ExitCode::from(2);
        }
    }

    let Some(sig) = entry_signature(&prog) else {
        println!("{}", serde_json::json!({"ok": false, "code": "RUN002", "msg": "no entry cell/wire"}));
        return ExitCode::from(1);
    };
    let inputs = match parse_tool_args(&tool_args, &sig.inputs, &prog.canon_types) {
        Ok(m) => m,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "IN_ARG", "msg": e}));
            return ExitCode::from(2);
        }
    };

    let mut host = match ctx.build_host(RunMode::TestMock, MockStore::default()) {
        Ok(h) => h,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "CAP_HOST", "msg": e}));
            return ExitCode::from(1);
        }
    };
    let mut recorder = TraceRecorder::new(filter);
    let env_profile = env_profile_stderr_enabled();
    let (res, prof_opt) = {
        let mut vm = Vm::new_with_profile(&prog, &mut host, &mut recorder, env_profile);
        let r = vm.run_entry(inputs);
        let p = vm.profile_report();
        (r, p)
    };
    if env_profile {
        if let Some(ref prof) = prof_opt {
            emit_profile_stderr(prof);
        }
    }

    match res {
        Ok(val) => {
            println!(
                "{}",
                serde_json::json!({
                    "ok": true,
                    "mode": "trace",
                    "out": val.compact_summary(),
                    "events": recorder.events,
                    "truncated": recorder.truncated()
                })
            );
            ExitCode::SUCCESS
        }
        Err(fault) => {
            println!(
                "{}",
                serde_json::json!({
                    "ok": false,
                    "fault": fault,
                    "events": recorder.events,
                    "truncated": recorder.truncated()
                })
            );
            ExitCode::from(1)
        }
    }
}

fn apply_selfhost_refactor_writes(
    ctx: &ProjectContext,
    loaded_files: &[String],
    updated_files: Option<&JsonValue>,
    code_prefix: &str,
) -> Result<(), (String, String)> {
    let Some(obj) = updated_files.and_then(|v| v.as_object()) else {
        return Ok(());
    };
    let loaded_set: BTreeSet<String> = loaded_files.iter().map(|s| norm_path_cmp_key(s)).collect();
    let mut writes: Vec<(PathBuf, String)> = Vec::with_capacity(obj.len());
    for (raw_path, src_val) in obj {
        let Some(src) = src_val.as_str() else {
            return Err((
                format!("{}_IO", code_prefix),
                format!("invalid refactored source payload for '{}'", raw_path),
            ));
        };
        let p = PathBuf::from(raw_path);
        if ctx.is_package_module(&p) {
            return Err((
                format!("{}_PKG", code_prefix),
                format!("refusing to modify read-only @pkg module '{}'", p.display()),
            ));
        }
        if !loaded_set.contains(&norm_path_cmp_key(raw_path)) {
            return Err((
                format!("{}_IO", code_prefix),
                format!("refusing to write path '{}' outside loaded program", p.display()),
            ));
        }
        writes.push((p, src.to_string()));
    }
    for (p, src) in writes {
        if let Err(e) = std::fs::write(&p, src) {
            return Err((
                format!("{}_IO", code_prefix),
                format!("failed to write {}: {}", p.display(), e),
            ));
        }
    }
    Ok(())
}

fn cmd_refactor(rest: &[String]) -> ExitCode {
    if rest.is_empty() {
        println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": "usage: dado refactor rename|swap ..."}));
        return ExitCode::from(2);
    }
    match rest[0].as_str() {
        "rename" => {
            let mut pos = Vec::new();
            let mut apply = false;
            let mut frontend = default_frontend();
            let mut passthrough = false;
            let mut i = 1usize;
            while i < rest.len() {
                let a = &rest[i];
                if passthrough {
                    pos.push(a.clone());
                } else if a == "--" {
                    passthrough = true;
                } else if a == "--apply" {
                    apply = true;
                } else if a == "--dry-run" {
                    apply = false;
                } else if let Some(fe) = a.strip_prefix("--frontend=") {
                    match parse_frontend_val(fe) {
                        Ok(k) => frontend = k,
                        Err(e) => {
                            println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": e}));
                            return ExitCode::from(2);
                        }
                    }
                } else if a == "--frontend" {
                    if i + 1 >= rest.len() {
                        println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": "missing value for '--frontend'"}));
                        return ExitCode::from(2);
                    }
                    i += 1;
                    match parse_frontend_val(&rest[i]) {
                        Ok(k) => frontend = k,
                        Err(e) => {
                            println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": e}));
                            return ExitCode::from(2);
                        }
                    }
                } else if a.starts_with("--") {
                    println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": format!("unknown flag '{}' for dado refactor rename", a)}));
                    return ExitCode::from(2);
                } else {
                    pos.push(a.clone());
                }
                i += 1;
            }
            if pos.len() != 3 {
                println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": "usage: dado refactor rename <file.dado> <old> <new> [--apply] [--frontend=selfhost|rust]"}));
                return ExitCode::from(2);
            }
            if frontend == FrontendKind::Selfhost {
                let ide_req = serde_json::json!({
                    "action": "rename",
                    "from": pos[1],
                    "to": pos[2],
                    "apply": apply
                });
                return match run_selfhost_ide_request(Path::new(&pos[0]), &ide_req) {
                    Ok(SelfhostIdeRequestOutcome::Result(mut run)) => {
                        let updated_files = run
                            .result
                            .as_object_mut()
                            .and_then(|o| o.remove("updated_files"));
                        let ok = run.result["ok"].as_bool().unwrap_or(false);
                        if ok && apply {
                            if let Err((code, msg)) = apply_selfhost_refactor_writes(
                                &run.ctx,
                                &run.loaded_files,
                                updated_files.as_ref(),
                                "REF",
                            ) {
                                println!("{}", serde_json::json!({"ok": false, "code": code, "msg": msg}));
                                return ExitCode::from(1);
                            }
                        }
                        println!("{}", run.result);
                        if ok { ExitCode::SUCCESS } else { ExitCode::from(1) }
                    }
                    Ok(SelfhostIdeRequestOutcome::Diagnostics(diags)) => {
                        println!("{}", serde_json::json!({"ok": false, "diagnostics": diags}));
                        ExitCode::from(1)
                    }
                    Err(e) => {
                        println!("{}", serde_json::json!({"ok": false, "code": "PRJ_ERR", "msg": e}));
                        ExitCode::from(1)
                    }
                };
            }
            let (_, mut prog) = match load_ctx_and_prog_rust(Path::new(&pos[0])) {
                Ok(x) => x,
                Err(e) => {
                    println!("{}", serde_json::json!({"ok": false, "code": "PRJ_ERR", "msg": e}));
                    return ExitCode::from(1);
                }
            };
            if !prog.diags.is_empty() {
                println!("{}", serde_json::json!({"ok": false, "diagnostics": prog.diags}));
                return ExitCode::from(1);
            }
            let out = rename_symbol(&mut prog, &pos[1], &pos[2], apply);
            let ok = out["ok"].as_bool().unwrap_or(false);
            println!("{}", out);
            if ok { ExitCode::SUCCESS } else { ExitCode::from(1) }
        }
        "swap" => {
            let mut pos = Vec::new();
            let mut apply = false;
            let mut use_path: Option<String> = None;
            let mut frontend = default_frontend();
            let mut passthrough = false;
            let mut i = 1usize;
            while i < rest.len() {
                let a = &rest[i];
                if passthrough {
                    pos.push(a.clone());
                } else if a == "--" {
                    passthrough = true;
                } else if a == "--apply" {
                    apply = true;
                } else if a == "--dry-run" {
                    apply = false;
                } else if a == "--use-path" {
                    if i + 1 >= rest.len() {
                        println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": "missing value for '--use-path'"}));
                        return ExitCode::from(2);
                    }
                    i += 1;
                    use_path = Some(rest[i].clone());
                } else if let Some(v) = a.strip_prefix("--use-path=") {
                    use_path = Some(v.to_string());
                } else if let Some(fe) = a.strip_prefix("--frontend=") {
                    match parse_frontend_val(fe) {
                        Ok(k) => frontend = k,
                        Err(e) => {
                            println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": e}));
                            return ExitCode::from(2);
                        }
                    }
                } else if a == "--frontend" {
                    if i + 1 >= rest.len() {
                        println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": "missing value for '--frontend'"}));
                        return ExitCode::from(2);
                    }
                    i += 1;
                    match parse_frontend_val(&rest[i]) {
                        Ok(k) => frontend = k,
                        Err(e) => {
                            println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": e}));
                            return ExitCode::from(2);
                        }
                    }
                } else if a.starts_with("--") {
                    println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": format!("unknown flag '{}' for dado refactor swap", a)}));
                    return ExitCode::from(2);
                } else {
                    pos.push(a.clone());
                }
                i += 1;
            }
            if pos.len() != 4 {
                println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": "usage: dado refactor swap <file.dado> <wire> <old_cell> <new_cell> [--use-path <p>] [--apply] [--frontend=selfhost|rust]"}));
                return ExitCode::from(2);
            }
            if frontend == FrontendKind::Selfhost {
                let mut ide_req_obj = serde_json::Map::new();
                ide_req_obj.insert("action".into(), JsonValue::String("swap".into()));
                ide_req_obj.insert("wire".into(), JsonValue::String(pos[1].clone()));
                ide_req_obj.insert("old_cell".into(), JsonValue::String(pos[2].clone()));
                ide_req_obj.insert("new_cell".into(), JsonValue::String(pos[3].clone()));
                ide_req_obj.insert("apply".into(), JsonValue::Bool(apply));
                if let Some(ref up) = use_path {
                    ide_req_obj.insert("use_path".into(), JsonValue::String(up.clone()));
                }
                let ide_req = JsonValue::Object(ide_req_obj);
                return match run_selfhost_ide_request(Path::new(&pos[0]), &ide_req) {
                    Ok(SelfhostIdeRequestOutcome::Result(mut run)) => {
                        let updated_files = run
                            .result
                            .as_object_mut()
                            .and_then(|o| o.remove("updated_files"));
                        let ok = run.result["ok"].as_bool().unwrap_or(false);
                        if ok && apply {
                            if let Err((code, msg)) = apply_selfhost_refactor_writes(
                                &run.ctx,
                                &run.loaded_files,
                                updated_files.as_ref(),
                                "SWP",
                            ) {
                                println!("{}", serde_json::json!({"ok": false, "code": code, "msg": msg}));
                                return ExitCode::from(1);
                            }
                        }
                        println!("{}", run.result);
                        if ok { ExitCode::SUCCESS } else { ExitCode::from(1) }
                    }
                    Ok(SelfhostIdeRequestOutcome::Diagnostics(diags)) => {
                        println!("{}", serde_json::json!({"ok": false, "diagnostics": diags}));
                        ExitCode::from(1)
                    }
                    Err(e) => {
                        println!("{}", serde_json::json!({"ok": false, "code": "PRJ_ERR", "msg": e}));
                        ExitCode::from(1)
                    }
                };
            }
            let (ctx, mut prog) = match load_ctx_and_prog_rust(Path::new(&pos[0])) {
                Ok(x) => x,
                Err(e) => {
                    println!("{}", serde_json::json!({"ok": false, "code": "PRJ_ERR", "msg": e}));
                    return ExitCode::from(1);
                }
            };
            if !prog.diags.is_empty() {
                println!("{}", serde_json::json!({"ok": false, "diagnostics": prog.diags}));
                return ExitCode::from(1);
            }
            let loader = ctx.source_loader();
            let out = swap_cell_with(&mut prog, &loader, &pos[1], &pos[2], &pos[3], use_path.as_deref(), apply);
            let ok = out["ok"].as_bool().unwrap_or(false);
            println!("{}", out);
            if ok { ExitCode::SUCCESS } else { ExitCode::from(1) }
        }
        other => {
            println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": format!("unknown refactor op '{}'; expected 'rename' or 'swap'", other)}));
            ExitCode::from(2)
        }
    }
}

fn resolve_json_arg(raw: &str) -> Result<String, String> {
    if raw == "@-" {
        use std::io::Read;
        let mut buf = String::new();
        std::io::stdin()
            .read_to_string(&mut buf)
            .map_err(|e| e.to_string())?;
        Ok(buf)
    } else if let Some(path) = raw.strip_prefix('@') {
        std::fs::read_to_string(path).map_err(|e| format!("cannot read '@{}': {}", path, e))
    } else {
        Ok(raw.to_string())
    }
}

fn cmd_test(rest: &[String]) -> ExitCode {
    if rest.len() < 2 {
        println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": "usage: dado test <file.dado> <cell>|--cell <cell> --in '<json>' [--mock-cap <file.json>] | dado test <file.dado> --fn <fn> [--args|--in '<json>'] [--expect '<json>'] [--cases <file.json>]"}));
        return ExitCode::from(2);
    }
    let file = Path::new(&rest[0]);
    let mut cell_name_opt: Option<String> = None;
    let mut fn_name_opt: Option<String> = None;
    let mut in_json = "{}".to_string();
    let mut expect_json_opt: Option<String> = None;
    let mut cases_arg_opt: Option<String> = None;
    let mut mock_file: Option<PathBuf> = None;
    let mut frontend = default_frontend();

    let mut i = 1usize;
    if !rest[1].starts_with('-') {
        cell_name_opt = Some(rest[1].clone());
        i = 2;
    }
    while i < rest.len() {
        let a = &rest[i];
        if a == "--fn" && i + 1 < rest.len() {
            i += 1;
            fn_name_opt = Some(rest[i].clone());
        } else if let Some(v) = a.strip_prefix("--fn=") {
            fn_name_opt = Some(v.to_string());
        } else if a == "--cell" && i + 1 < rest.len() {
            i += 1;
            cell_name_opt = Some(rest[i].clone());
        } else if let Some(v) = a.strip_prefix("--cell=") {
            cell_name_opt = Some(v.to_string());
        } else if (a == "--in" || a == "--args") && i + 1 < rest.len() {
            i += 1;
            in_json = rest[i].clone();
        } else if let Some(v) = a.strip_prefix("--in=").or_else(|| a.strip_prefix("--args=")) {
            in_json = v.to_string();
        } else if a == "--expect" && i + 1 < rest.len() {
            i += 1;
            expect_json_opt = Some(rest[i].clone());
        } else if let Some(v) = a.strip_prefix("--expect=") {
            expect_json_opt = Some(v.to_string());
        } else if a == "--cases" && i + 1 < rest.len() {
            i += 1;
            cases_arg_opt = Some(rest[i].clone());
        } else if let Some(v) = a.strip_prefix("--cases=") {
            cases_arg_opt = Some(v.to_string());
        } else if a == "--mock-cap" && i + 1 < rest.len() {
            i += 1;
            mock_file = Some(PathBuf::from(&rest[i]));
        } else if let Some(v) = a.strip_prefix("--mock-cap=") {
            mock_file = Some(PathBuf::from(v));
        } else if let Some(fe) = a.strip_prefix("--frontend=") {
            match parse_frontend_val(fe) {
                Ok(k) => frontend = k,
                Err(e) => {
                    println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": e}));
                    return ExitCode::from(2);
                }
            }
        } else if a == "--frontend" {
            if i + 1 >= rest.len() {
                println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": "missing value for '--frontend'"}));
                return ExitCode::from(2);
            }
            i += 1;
            match parse_frontend_val(&rest[i]) {
                Ok(k) => frontend = k,
                Err(e) => {
                    println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": e}));
                    return ExitCode::from(2);
                }
            }
        } else {
            println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": format!("unknown or incomplete flag '{}' for dado test", a)}));
            return ExitCode::from(2);
        }
        i += 1;
    }

    if fn_name_opt.is_some() && cell_name_opt.is_some() {
        println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": "cannot combine '--fn' with a cell/wire target"}));
        return ExitCode::from(2);
    }

    let (ctx, mut prog) = match load_ctx_and_prog_with_frontend(file, frontend) {
        Ok(x) => x,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "PRJ_ERR", "msg": e}));
            return ExitCode::from(1);
        }
    };
    let registry = match ctx.build_registry() {
        Ok(r) => r,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "CAP_REG", "msg": e}));
            return ExitCode::from(1);
        }
    };
    let report = check_program(&mut prog, &registry, false);
    let mut diags = prog.diags.clone();
    diags.extend(report.diags);
    if !diags.is_empty() {
        println!("{}", serde_json::json!({"ok": false, "diagnostics": diags}));
        return ExitCode::from(1);
    }

    // Pure `fn` direct testing mode: `dado test <file.dado> --fn <fn_name> ...`
    if let Some(fn_name) = fn_name_opt {
        let Some(canon_fn_key) = prog.resolve_entry_or_unique_fn(&fn_name) else {
            println!("{}", serde_json::json!({
                "ok": false,
                "code": "TEST_NOT_FOUND",
                "msg": format!("pure fn '{}' not found or ambiguous across modules", fn_name)
            }));
            return ExitCode::from(1);
        };

        struct FnTestCase {
            name: String,
            args: JsonValue,
            expect: Option<JsonValue>,
        }

        let mut cases: Vec<FnTestCase> = Vec::new();
        let batch_mode = cases_arg_opt.is_some();
        if let Some(cases_raw_arg) = cases_arg_opt {
            let cases_str = if cases_raw_arg == "@-" {
                match resolve_json_arg("@-") {
                    Ok(s) => s,
                    Err(e) => {
                        println!("{}", serde_json::json!({"ok": false, "code": "TEST_IO", "msg": e}));
                        return ExitCode::from(2);
                    }
                }
            } else if let Some(p) = cases_raw_arg.strip_prefix('@') {
                match std::fs::read_to_string(p) {
                    Ok(s) => s,
                    Err(e) => {
                        println!("{}", serde_json::json!({"ok": false, "code": "TEST_IO", "msg": format!("cannot read '{}': {}", p, e)}));
                        return ExitCode::from(2);
                    }
                }
            } else if Path::new(&cases_raw_arg).is_file() {
                match std::fs::read_to_string(&cases_raw_arg) {
                    Ok(s) => s,
                    Err(e) => {
                        println!("{}", serde_json::json!({"ok": false, "code": "TEST_IO", "msg": format!("cannot read '{}': {}", cases_raw_arg, e)}));
                        return ExitCode::from(2);
                    }
                }
            } else {
                cases_raw_arg
            };

            let parsed_cases: JsonValue = match serde_json::from_str(&cases_str) {
                Ok(v) => v,
                Err(e) => {
                    println!("{}", serde_json::json!({"ok": false, "code": "TEST_JSON", "msg": e.to_string()}));
                    return ExitCode::from(2);
                }
            };
            let Some(arr) = parsed_cases.as_array() else {
                println!("{}", serde_json::json!({"ok": false, "code": "TEST_JSON", "msg": "--cases must be a JSON array of test case objects"}));
                return ExitCode::from(2);
            };
            for (idx, item) in arr.iter().enumerate() {
                let Some(obj) = item.as_object() else {
                    println!("{}", serde_json::json!({"ok": false, "code": "TEST_JSON", "msg": format!("case #{} must be a JSON object", idx)}));
                    return ExitCode::from(2);
                };
                let cname = obj
                    .get("name")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| format!("case_{}", idx));
                let args_val = obj
                    .get("args")
                    .or_else(|| obj.get("in"))
                    .cloned()
                    .unwrap_or_else(|| serde_json::json!({}));
                let expect_val = obj.get("expect").cloned();
                cases.push(FnTestCase {
                    name: cname,
                    args: args_val,
                    expect: expect_val,
                });
            }
        } else {
            let resolved_in = match resolve_json_arg(&in_json) {
                Ok(s) => s,
                Err(e) => {
                    println!("{}", serde_json::json!({"ok": false, "code": "TEST_IO", "msg": e}));
                    return ExitCode::from(2);
                }
            };
            let parsed_args: JsonValue = match serde_json::from_str(&resolved_in) {
                Ok(v) => v,
                Err(e) => {
                    println!("{}", serde_json::json!({"ok": false, "code": "TEST_JSON", "msg": e.to_string()}));
                    return ExitCode::from(2);
                }
            };
            let expect_val = match expect_json_opt {
                Some(raw_exp) => {
                    let resolved_exp = match resolve_json_arg(&raw_exp) {
                        Ok(s) => s,
                        Err(e) => {
                            println!("{}", serde_json::json!({"ok": false, "code": "TEST_IO", "msg": e}));
                            return ExitCode::from(2);
                        }
                    };
                    match serde_json::from_str::<JsonValue>(&resolved_exp) {
                        Ok(v) => Some(v),
                        Err(e) => {
                            println!("{}", serde_json::json!({"ok": false, "code": "TEST_JSON", "msg": format!("invalid --expect JSON: {}", e)}));
                            return ExitCode::from(2);
                        }
                    }
                }
                None => None,
            };
            cases.push(FnTestCase {
                name: fn_name.clone(),
                args: parsed_args,
                expect: expect_val,
            });
        }

        let mut host = match ctx.build_host(RunMode::TestMock, MockStore::default()) {
            Ok(h) => h,
            Err(e) => {
                println!("{}", serde_json::json!({"ok": false, "code": "CAP_HOST", "msg": e}));
                return ExitCode::from(1);
            }
        };
        let mut noop = dado_lang::abi::NoopTraceHook;
        let env_profile = env_profile_stderr_enabled();
        let mut vm = Vm::new_with_profile(&prog, &mut host, &mut noop, env_profile);

        let mut passed = 0usize;
        let mut failed = 0usize;
        let mut case_reports = Vec::with_capacity(cases.len());
        let mut single_out: Option<JsonValue> = None;

        for case in &cases {
            let res = match &case.args {
                JsonValue::Array(arr) => {
                    let pos_vals: Vec<Value> = arr.iter().map(Value::from_json).collect();
                    vm.run_fn(&canon_fn_key, pos_vals)
                }
                JsonValue::Object(obj) => {
                    let mut map = BTreeMap::new();
                    for (k, v) in obj {
                        map.insert(k.clone(), Value::from_json(v));
                    }
                    vm.run_fn_named(&canon_fn_key, map)
                }
                other => vm.run_fn(&canon_fn_key, vec![Value::from_json(other)]),
            };
            match res {
                Ok(val) => {
                    let actual = val.to_json();
                    if let Some(ref expected) = case.expect {
                        if actual == *expected {
                            passed += 1;
                            if !batch_mode {
                                single_out = Some(actual.clone());
                            }
                            case_reports.push(serde_json::json!({
                                "name": case.name,
                                "ok": true,
                                "out": actual
                            }));
                        } else {
                            failed += 1;
                            case_reports.push(serde_json::json!({
                                "name": case.name,
                                "ok": false,
                                "expected": expected,
                                "actual": actual
                            }));
                        }
                    } else {
                        passed += 1;
                        if !batch_mode {
                            single_out = Some(actual.clone());
                        }
                        case_reports.push(serde_json::json!({
                            "name": case.name,
                            "ok": true,
                            "out": actual
                        }));
                    }
                }
                Err(fault) => {
                    failed += 1;
                    case_reports.push(serde_json::json!({
                        "name": case.name,
                        "ok": false,
                        "fault": fault
                    }));
                }
            }
        }

        if env_profile {
            if let Some(ref prof) = vm.profile_report() {
                emit_profile_stderr(prof);
            }
        }

        let all_ok = failed == 0;
        let mut resp = serde_json::json!({
            "ok": all_ok,
            "fn": fn_name,
            "passed": passed,
            "failed": failed,
            "total": passed + failed,
            "cases": case_reports
        });
        if !batch_mode {
            if let Some(out_v) = single_out {
                resp["out"] = out_v;
            }
        }
        println!("{}", resp);
        return if all_ok { ExitCode::SUCCESS } else { ExitCode::from(1) };
    }

    // Cell / Wire testing mode (default entry if no cell name provided)
    let cell_name = match cell_name_opt {
        Some(n) => n,
        None => match entry_signature(&prog) {
            Some(sig) => sig.name,
            None => {
                println!("{}", serde_json::json!({"ok": false, "code": "RUN002", "msg": "no cell, wire, or --fn target specified"}));
                return ExitCode::from(2);
            }
        },
    };

    let resolved_in = match resolve_json_arg(&in_json) {
        Ok(s) => s,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "TEST_IO", "msg": e}));
            return ExitCode::from(2);
        }
    };

    let parsed_in: JsonValue = match serde_json::from_str(&resolved_in) {
        Ok(v) => v,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "TEST_JSON", "msg": e.to_string()}));
            return ExitCode::from(2);
        }
    };
    let mut inputs = BTreeMap::new();
    if let Some(obj) = parsed_in.as_object() {
        for (k, v) in obj {
            inputs.insert(k.clone(), Value::from_json(v));
        }
    }

    let mocks = if let Some(mf) = mock_file {
        match std::fs::read_to_string(&mf)
            .map_err(|e| e.to_string())
            .and_then(|s| serde_json::from_str::<JsonValue>(&s).map_err(|e| e.to_string()))
            .and_then(|j| MockStore::from_json(&j))
        {
            Ok(ms) => ms,
            Err(e) => {
                println!("{}", serde_json::json!({"ok": false, "code": "MOCK_ERR", "msg": e}));
                return ExitCode::from(2);
            }
        }
    } else {
        MockStore::default()
    };

    let mut host = match ctx.build_host(RunMode::TestMock, mocks) {
        Ok(h) => h,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "CAP_HOST", "msg": e}));
            return ExitCode::from(1);
        }
    };
    let mut noop = dado_lang::abi::NoopTraceHook;
    let env_profile = env_profile_stderr_enabled();
    let (result, prof_opt) = {
        let mut vm = Vm::new_with_profile(&prog, &mut host, &mut noop, env_profile);
        let r = if let Some(ck) = prog.resolve_entry_or_unique_cell(&cell_name) {
            vm.run_cell(&ck, inputs)
        } else if let Some(wk) = prog.resolve_entry_or_unique_wire(&cell_name) {
            vm.run_wire(&wk, inputs)
        } else if prog.cells.contains_key(&cell_name) {
            vm.run_cell(&cell_name, inputs)
        } else {
            vm.run_wire(&cell_name, inputs)
        };
        let p = vm.profile_report();
        (r, p)
    };
    if env_profile {
        if let Some(ref prof) = prof_opt {
            emit_profile_stderr(prof);
        }
    }

    match result {
        Ok(val) => {
            println!(
                "{}",
                serde_json::json!({
                    "ok": true,
                    "cell": cell_name,
                    "out": val.to_json(),
                    "captured_ops": host.rt_host.captured_ops
                })
            );
            ExitCode::SUCCESS
        }
        Err(fault) => {
            println!("{}", serde_json::to_string(&fault).unwrap());
            ExitCode::from(1)
        }
    }
}

fn cmd_doc(rest: &[String]) -> ExitCode {
    let filter = rest.first().map(|s| s.as_str());
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let ctx = ProjectContext::discover_from_dir(&cwd).unwrap_or_else(|_| ProjectContext::empty(cwd));
    let registry = match ctx.build_registry() {
        Ok(r) => r,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "CAP_REG", "msg": e}));
            return ExitCode::from(1);
        }
    };
    let ops: Vec<JsonValue> = registry
        .ops()
        .iter()
        .filter(|s| filter.map(|f| s.pack == f).unwrap_or(true))
        .map(|s| {
            serde_json::json!({
                "op": format!("{}.{}", s.pack, s.op),
                "cap": s.cap,
                "effect": s.effect,
                "sig": s.sig_doc
            })
        })
        .collect();
    println!(
        "{}",
        serde_json::json!({
            "pack": filter.unwrap_or("all"),
            "packs": registry.packs(),
            "count": ops.len(),
            "ops": ops
        })
    );
    ExitCode::SUCCESS
}
