mod bundle;
mod native_selfhost;
mod project;

use bundle::{
    atomic_write_file, detect_embedded_bundle, load_bundled_program, pack_program,
    write_standalone_binary,
};
use dado_cli::runtime::cli_synth::{entry_signature, parse_tool_args, synthesize_schema};
use dado_cli::runtime::{
    MAX_INVOKE_TIMEOUT_MS, MIN_INVOKE_TIMEOUT_MS, MockStore, RunMode, RuntimeHost, TraceFilter,
    TraceRecorder, builtin_packs, probe_sidecar_manifest,
};
use dado_lang::abi::{CapabilityHost, CapabilityRegistry};
use dado_lang::ast::Module;
use dado_lang::diag::{Diagnostic, RepairReceipt, Span, truncate_chars};
use dado_lang::loader::{Program, SourceLoader};
use dado_lang::value::Value;
use dado_lang::vm::Vm;
use flate2::read::GzDecoder;
use flate2::{Compression, GzBuilder};
use project::{
    CapabilityEntry, DadoManifest, ExternBuildConfig, PackageEntry, ProjectContext, ProjectMeta,
    find_used_external_packs, is_valid_pkg_alias, resolve_path, save_manifest_file,
};
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::OnceLock;

const EMBEDDED_BOOTSTRAP_AST_BIN: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/bootstrap.ast.bin"));
const EMBEDDED_DADO_RT_H: &str =
    include_str!(concat!(env!("OUT_DIR"), "/dado_rt_amalgamated.h"));
const EMBEDDED_DADO_EXTERN_H: &str = include_str!("runtime_c/dado_extern.h");
const MAX_BOOTSTRAP_AST_BYTES: u64 = 64 * 1024 * 1024;

static SELFHOST_PROGRAM: OnceLock<Result<Program, String>> = OnceLock::new();

#[derive(Debug, Clone, Serialize, Deserialize)]
struct BootstrapAst {
    entry: String,
    modules: BTreeMap<String, Module>,
}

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
        "bootstrap" => cmd_bootstrap(rest),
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
                        "run","ast","run-ast","build","bootstrap","check","fix","init","add","remove","list",
                        "map","def","refs","inspect","trace","refactor","test","doc"
                    ]
                })
            );
            ExitCode::from(2)
        }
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

fn strip_win_verbatim_prefix(raw: &str) -> String {
    let norm = raw.replace('\\', "/");
    if norm.len() >= 8 && norm.as_bytes()[..8].eq_ignore_ascii_case(b"//?/unc/") {
        format!("//{}", &norm[8..])
    } else if let Some(rest) = norm.strip_prefix("//?/") {
        rest.to_string()
    } else {
        norm
    }
}

fn strip_prefix_case_insensitive<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    let mut s_chars = s.char_indices().peekable();
    for p_ch in prefix.chars() {
        let (_, s_ch) = s_chars.next()?;
        if !s_ch.to_lowercase().eq(p_ch.to_lowercase()) {
            return None;
        }
    }
    let next_byte = s_chars.peek().map(|(idx, _)| *idx).unwrap_or(s.len());
    Some(&s[next_byte..])
}

fn norm_ast_key_for_dedup(raw: &str) -> (String, String) {
    let slash = strip_win_verbatim_prefix(raw);
    let (prefix, body) = if slash.len() >= 2 && slash.as_bytes()[1] == b':' {
        let drive = &slash[..2];
        let rest = &slash[2..];
        if let Some(after_slash) = rest.strip_prefix('/') {
            (format!("{}/", drive), after_slash)
        } else {
            (drive.to_string(), rest)
        }
    } else if let Some(rest) = slash.strip_prefix("//") {
        ("//".to_string(), rest)
    } else if let Some(rest) = slash.strip_prefix('/') {
        ("/".to_string(), rest)
    } else {
        (String::new(), slash.as_str())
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
    let collapsed = format!("{}{}", prefix, stack.join("/"));
    let cmp = if cfg!(windows) {
        collapsed.to_lowercase()
    } else {
        collapsed
    };
    (slash, cmp)
}

fn decode_bootstrap_ast_bytes(raw: &[u8]) -> Result<BootstrapAst, String> {
    if raw.len() >= 2 && raw[0] == 0x1f && raw[1] == 0x8b {
        let mut dec = GzDecoder::new(raw).take(MAX_BOOTSTRAP_AST_BYTES + 1);
        let mut out = Vec::new();
        dec.read_to_end(&mut out)
            .map_err(|e| format!("failed to decompress bootstrap AST: {}", e))?;
        if out.len() as u64 > MAX_BOOTSTRAP_AST_BYTES {
            return Err("bootstrap AST exceeds uncompressed size limit".into());
        }
        serde_json::from_slice(&out).map_err(|e| format!("invalid bootstrap AST JSON: {}", e))
    } else {
        if raw.len() as u64 > MAX_BOOTSTRAP_AST_BYTES {
            return Err("bootstrap AST exceeds size limit".into());
        }
        serde_json::from_slice(raw).map_err(|e| format!("invalid bootstrap AST JSON: {}", e))
    }
}

fn read_bounded_bootstrap_ast_file(path: &str) -> Result<Vec<u8>, String> {
    let f = std::fs::File::open(path)
        .map_err(|e| format!("cannot read DADO_BOOTSTRAP_AST '{}': {}", path, e))?;
    let mut limited = f.take(MAX_BOOTSTRAP_AST_BYTES + 1);
    let mut raw = Vec::new();
    limited
        .read_to_end(&mut raw)
        .map_err(|e| format!("cannot read DADO_BOOTSTRAP_AST '{}': {}", path, e))?;
    if raw.len() as u64 > MAX_BOOTSTRAP_AST_BYTES {
        return Err(format!(
            "DADO_BOOTSTRAP_AST '{}' exceeds maximum size limit ({} bytes)",
            path, MAX_BOOTSTRAP_AST_BYTES
        ));
    }
    Ok(raw)
}

fn bootstrap_ast_to_program(ast: BootstrapAst) -> Result<Program, String> {
    let path_map: BTreeMap<PathBuf, Module> = ast
        .modules
        .into_iter()
        .map(|(k, m)| (PathBuf::from(k), m))
        .collect();
    let prog = Program::from_modules_runtime(PathBuf::from(ast.entry), path_map);
    if !prog.diags.is_empty() {
        return Err(format!("bootstrap AST has diagnostics: {:?}", prog.diags));
    }
    Ok(prog)
}

/// Load and cache the precompiled self-hosted compiler AST in-process.
/// Uses `DADO_BOOTSTRAP_AST=<path>` ONLY when explicitly set in the environment
/// (for Stage 2 bootstrap cross-verification); never searches `cwd`.
fn load_selfhost_program() -> Result<&'static Program, String> {
    let res = SELFHOST_PROGRAM.get_or_init(|| {
        let ast = if let Some(override_path) =
            std::env::var("DADO_BOOTSTRAP_AST").ok().filter(|s| !s.trim().is_empty())
        {
            let raw = read_bounded_bootstrap_ast_file(&override_path)?;
            decode_bootstrap_ast_bytes(&raw)?
        } else {
            let (entry, modules) = dado_lang::ast::decode_bootstrap_bin(EMBEDDED_BOOTSTRAP_AST_BIN)?;
            BootstrapAst { entry, modules }
        };
        bootstrap_ast_to_program(ast)
    });
    match res {
        Ok(p) => Ok(p),
        Err(e) => Err(e.clone()),
    }
}

/// Strictly sandboxed capability host for running the in-process selfhost frontend:
/// allows ONLY pure packs (`txt`, `data`, `path`), read-only `fs.read`/`fs.exists`/`fs.stat`
/// (with `@pkg` symlink containment enforced BEFORE reading), and `fs.write` exclusively
/// to the single pre-allocated in-memory virtual AST path (zero host disk writes!).
pub(crate) struct SelfhostSandboxHost {
    inner: RuntimeHost,
    in_memory_ast_path: Option<String>,
    captured_ast_json: Option<String>,
    pkg_prefixes: Vec<(String, PathBuf)>,
}

impl SelfhostSandboxHost {
    fn make_pkg_prefixes(canon_pkg_roots: &BTreeMap<String, PathBuf>) -> Vec<(String, PathBuf)> {
        canon_pkg_roots
            .values()
            .map(|r| {
                let clean = strip_win_verbatim_prefix(&r.to_string_lossy());
                let norm = if cfg!(windows) { clean.to_lowercase() } else { clean };
                (norm, r.clone())
            })
            .collect()
    }

    fn new_in_memory(in_memory_ast_path: String, canon_pkg_roots: &BTreeMap<String, PathBuf>) -> Self {
        Self {
            inner: RuntimeHost::new(RunMode::Run, MockStore::default()),
            in_memory_ast_path: Some(in_memory_ast_path),
            captured_ast_json: None,
            pkg_prefixes: Self::make_pkg_prefixes(canon_pkg_roots),
        }
    }

    fn new_pkg_checker(canon_pkg_roots: &BTreeMap<String, PathBuf>) -> Self {
        Self {
            inner: RuntimeHost::new(RunMode::Run, MockStore::default()),
            in_memory_ast_path: None,
            captured_ast_json: None,
            pkg_prefixes: Self::make_pkg_prefixes(canon_pkg_roots),
        }
    }

    fn check_pkg_containment(&self, raw_path: &str) -> Result<(), (String, String)> {
        if self.pkg_prefixes.is_empty() {
            return Ok(());
        }
        let clean_in = strip_win_verbatim_prefix(raw_path);
        let cmp_in = if cfg!(windows) {
            clean_in.to_lowercase()
        } else {
            clean_in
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
            ("txt", _) | ("data", _) | ("path", _) | ("bytes", _) => self.inner.invoke(pack, op, args),
            ("fs", "read_bytes") | ("fs", "write_bytes") => Err((
                "CAP001".into(),
                format!("selfhost sandbox denies '{}.{}'", pack, op),
            )),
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
            ("txt", _) | ("data", _) | ("path", _) | ("bytes", _) => self.inner.invoke_slice(pack, op, args),
            ("fs", "read_bytes") | ("fs", "write_bytes") => Err((
                "CAP001".into(),
                format!("selfhost sandbox denies '{}.{}'", pack, op),
            )),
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
            ("txt", _) | ("data", _) | ("path", _) | ("bytes", _) => self.inner.invoke_op(op_id, pack, op, args),
            ("fs", "read_bytes") | ("fs", "write_bytes") => Err((
                "CAP001".into(),
                format!("selfhost sandbox denies '{}.{}'", pack, op),
            )),
            _ => self.invoke_slice(pack, op, args),
        }
    }

    fn invoke_extern(
        &mut self,
        _abi: &str,
        symbol: &str,
        _cap: &str,
        _args: &[(&str, Value)],
    ) -> Result<Value, (String, String)> {
        Err((
            "CAP001".into(),
            format!("selfhost sandbox denies @extern symbol '{}'", symbol),
        ))
    }
}

fn build_selfhost_context_inputs(
    ctx: &ProjectContext,
) -> Result<(JsonValue, JsonValue, BTreeMap<String, PathBuf>), String> {
    let mut pkg_map = serde_json::Map::new();
    let mut canon_pkg_roots = BTreeMap::new();
    for (alias, pkg) in &ctx.manifest.packages {
        let raw_root = resolve_path(&ctx.manifest_dir, &pkg.path);
        let canon = std::fs::canonicalize(&raw_root).map_err(|e| {
            format!("package '@{}' root '{}' not found: {}", alias, raw_root.display(), e)
        })?;
        let clean_root = strip_win_verbatim_prefix(&canon.to_string_lossy());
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
                Some(c) => {
                    o.insert("cap".into(), JsonValue::String(c.clone()));
                }
                None => {
                    o.insert("cap".into(), JsonValue::Null);
                }
            }
            o.insert(
                "pure".into(),
                JsonValue::Bool(op.effect == dado_lang::abi::EffectTag::Pure),
            );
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
                JsonValue::Array(
                    op.optional_params.iter().cloned().map(JsonValue::String).collect(),
                ),
            );
            match &op.pipe_param {
                Some(pp) => {
                    o.insert("pipe_param".into(), JsonValue::String(pp.clone()));
                }
                None => {
                    o.insert("pipe_param".into(), JsonValue::Null);
                }
            }
            o.insert("fallible".into(), JsonValue::Bool(op.fallible));
            ops_map.insert(op.op.clone(), JsonValue::Object(o));
        }
        packs_map.insert(ls.manifest.pack.clone(), JsonValue::Object(ops_map));
    }

    Ok((JsonValue::Object(pkg_map), JsonValue::Object(packs_map), canon_pkg_roots))
}

fn clean_abs_path_str(file: &Path) -> String {
    let abs_file = std::fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
    strip_win_verbatim_prefix(&abs_file.to_string_lossy())
}

enum SelfhostInvokeOutcome {
    Done {
        out_json: JsonValue,
        raw_ast: Option<String>,
    },
    PkgContainmentDenied(String),
}

#[allow(clippy::too_many_arguments)]
fn invoke_selfhost_compiler_vm(
    sh_prog: &Program,
    clean_file: &str,
    pkg_roots_json: &JsonValue,
    extra_packs_json: &JsonValue,
    canon_pkg_roots: &BTreeMap<String, PathBuf>,
    want_ast: bool,
    want_formatted: bool,
    want_c: bool,
    allow_repairs: bool,
) -> Result<SelfhostInvokeOutcome, String> {
    const VIRTUAL_AST_PATH: &str = "__dado_inproc_ast__.json";
    let mut host = if want_ast {
        SelfhostSandboxHost::new_in_memory(VIRTUAL_AST_PATH.to_string(), canon_pkg_roots)
    } else {
        SelfhostSandboxHost::new_pkg_checker(canon_pkg_roots)
    };
    let mut inputs = BTreeMap::new();
    inputs.insert("file".into(), Value::path(clean_file));
    if want_ast {
        inputs.insert("out_ast".into(), Value::path(VIRTUAL_AST_PATH));
    }
    inputs.insert("single_file".into(), Value::Bool(false));
    inputs.insert("format_out".into(), Value::Bool(want_formatted));
    if want_c {
        inputs.insert("emit_c".into(), Value::Bool(true));
    }
    inputs.insert("allow_repairs".into(), Value::Bool(allow_repairs));
    inputs.insert("case_insensitive".into(), Value::Bool(cfg!(windows)));
    if pkg_roots_json.as_object().map(|m| !m.is_empty()).unwrap_or(false) {
        inputs.insert("pkg_roots".into(), Value::from_json(pkg_roots_json));
    }
    if extra_packs_json.as_object().map(|m| !m.is_empty()).unwrap_or(false) {
        inputs.insert("extra_packs".into(), Value::from_json(extra_packs_json));
    }
    let prof_frontend = env_profile_frontend_enabled();
    let (res, prof_opt) = Vm::run_entry_profiled(sh_prog, &mut host, inputs, prof_frontend);
    if prof_frontend {
        if let Some(ref prof) = prof_opt {
            emit_profile_stderr(prof);
        }
    }
    match res {
        Ok(v) => Ok(SelfhostInvokeOutcome::Done {
            out_json: v.to_json(),
            raw_ast: host.captured_ast_json,
        }),
        Err(f) if f.code == "SELFHOST_MOD004" => Ok(SelfhostInvokeOutcome::PkgContainmentDenied(f.msg)),
        Err(f) => Err(format!("selfhost VM fault [{}]: {}", f.code, f.msg)),
    }
}

#[allow(clippy::too_many_arguments)]
fn invoke_selfhost_compiler_default(
    clean_file: &str,
    pkg_roots_json: &JsonValue,
    extra_packs_json: &JsonValue,
    canon_pkg_roots: &BTreeMap<String, PathBuf>,
    want_ast: bool,
    want_formatted: bool,
    want_c: bool,
    allow_repairs: bool,
) -> Result<SelfhostInvokeOutcome, String> {
    if native_selfhost::should_use_native_selfhost() {
        const VIRTUAL_AST_PATH: &str = "__dado_inproc_ast__.json";
        let mut host = if want_ast {
            SelfhostSandboxHost::new_in_memory(VIRTUAL_AST_PATH.to_string(), canon_pkg_roots)
        } else {
            SelfhostSandboxHost::new_pkg_checker(canon_pkg_roots)
        };
        let mut req = serde_json::Map::new();
        req.insert("file".into(), JsonValue::String(clean_file.to_string()));
        if want_ast {
            req.insert("out_ast".into(), JsonValue::String(VIRTUAL_AST_PATH.to_string()));
        }
        req.insert("single_file".into(), JsonValue::Bool(false));
        req.insert("format_out".into(), JsonValue::Bool(want_formatted));
        if want_c {
            req.insert("emit_c".into(), JsonValue::Bool(true));
        }
        req.insert("allow_repairs".into(), JsonValue::Bool(allow_repairs));
        req.insert("case_insensitive".into(), JsonValue::Bool(cfg!(windows)));
        if pkg_roots_json.as_object().map(|m| !m.is_empty()).unwrap_or(false) {
            req.insert("pkg_roots".into(), pkg_roots_json.clone());
        }
        if extra_packs_json.as_object().map(|m| !m.is_empty()).unwrap_or(false) {
            req.insert("extra_packs".into(), extra_packs_json.clone());
        }
        return match native_selfhost::invoke_native(&mut host, &JsonValue::Object(req)) {
            Ok(out_json) => Ok(SelfhostInvokeOutcome::Done {
                out_json,
                raw_ast: host.captured_ast_json,
            }),
            Err((code, msg)) if code == "SELFHOST_MOD004" => {
                Ok(SelfhostInvokeOutcome::PkgContainmentDenied(msg))
            }
            Err((code, msg)) => Err(format!("selfhost native fault [{}]: {}", code, msg)),
        };
    }
    let sh_prog = load_selfhost_program()?;
    invoke_selfhost_compiler_vm(
        sh_prog,
        clean_file,
        pkg_roots_json,
        extra_packs_json,
        canon_pkg_roots,
        want_ast,
        want_formatted,
        want_c,
        allow_repairs,
    )
}

struct CheckOutcome {
    diags: Vec<Diagnostic>,
    repairs: Vec<RepairReceipt>,
    effective_caps: Vec<String>,
}

/// Fast path for `dado check`: runs the full self-hosted lexer/parser/checker in-process with
/// `out_ast: none` (zero 4.28 MB AST JSON serialize/deserialize overhead), while preserving
/// every `@pkg` symlink containment guardrail, sidecar `extra_packs` context, and repair receipt.
fn check_via_selfhost(file: &Path) -> Result<CheckOutcome, String> {
    let ctx = ProjectContext::discover_for_file(file)?;
    if !file.is_file() {
        return Ok(CheckOutcome {
            diags: vec![Diagnostic::error(
                "MOD002",
                file.display().to_string(),
                Span::default(),
                format!("cannot read module '{}': file does not exist", file.display()),
            )],
            repairs: Vec::new(),
            effective_caps: Vec::new(),
        });
    }

    let clean_file = clean_abs_path_str(file);
    let (pkg_roots_json, extra_packs_json, canon_pkg_roots) = build_selfhost_context_inputs(&ctx)?;

    let sh_out_json = match invoke_selfhost_compiler_default(
        &clean_file,
        &pkg_roots_json,
        &extra_packs_json,
        &canon_pkg_roots,
        false,
        false,
        false,
        true,
    )? {
        SelfhostInvokeOutcome::Done { out_json, .. } => out_json,
        SelfhostInvokeOutcome::PkgContainmentDenied(msg) => {
            return Ok(CheckOutcome {
                diags: vec![Diagnostic::error("MOD004", &clean_file, Span::default(), msg)],
                repairs: Vec::new(),
                effective_caps: Vec::new(),
            });
        }
    };

    let pkg_checker = SelfhostSandboxHost::new_pkg_checker(&canon_pkg_roots);
    if let Err((code, msg)) = check_loaded_files_pkg_containment(&sh_out_json, &pkg_checker) {
        return Ok(CheckOutcome {
            diags: vec![Diagnostic::error(code, &clean_file, Span::default(), msg)],
            repairs: Vec::new(),
            effective_caps: Vec::new(),
        });
    }

    let effective_caps = extract_summary_caps(&sh_out_json);
    let repairs = match parse_selfhost_repairs(&sh_out_json, &clean_file, &pkg_checker) {
        Ok(rs) => rs,
        Err((code, msg)) => {
            return Ok(CheckOutcome {
                diags: vec![Diagnostic::error(code, &clean_file, Span::default(), msg)],
                repairs: Vec::new(),
                effective_caps: Vec::new(),
            });
        }
    };

    if sh_out_json.get("ok").and_then(|v| v.as_bool()) == Some(true) {
        return Ok(CheckOutcome {
            diags: Vec::new(),
            repairs,
            effective_caps,
        });
    }

    let mut diags = Vec::new();
    if let Some(arr) = sh_out_json.get("diags").and_then(|v| v.as_array()) {
        for d in arr {
            let df = d.get("file").and_then(|v| v.as_str()).unwrap_or(&clean_file);
            if let Err((code, msg)) = pkg_checker.check_pkg_containment(df) {
                return Ok(CheckOutcome {
                    diags: vec![Diagnostic::error(code, &clean_file, Span::default(), msg)],
                    repairs: Vec::new(),
                    effective_caps: Vec::new(),
                });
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
            &clean_file,
            Span::default(),
            "selfhost frontend reported compilation failure",
        ));
    }
    Ok(CheckOutcome {
        diags,
        repairs,
        effective_caps,
    })
}

struct LoadedProgram {
    ctx: ProjectContext,
    prog: Program,
    effective_caps: Vec<String>,
    formatted_modules: Option<BTreeMap<PathBuf, String>>,
    c_source: Option<String>,
}

fn extract_summary_caps(sh_out_json: &JsonValue) -> Vec<String> {
    let mut caps: BTreeSet<String> = BTreeSet::new();
    if let Some(arr) = sh_out_json
        .get("summary")
        .and_then(|s| s.get("caps"))
        .and_then(|v| v.as_array())
    {
        for c in arr {
            if let Some(s) = c.as_str() {
                caps.insert(s.to_string());
            }
        }
    }
    caps.into_iter().collect()
}

fn load_ctx_and_prog(file: &Path) -> Result<LoadedProgram, String> {
    load_ctx_and_prog_ex(file, false, false)
}

fn load_ctx_and_prog_with_opts(file: &Path, want_formatted: bool) -> Result<LoadedProgram, String> {
    load_ctx_and_prog_ex(file, want_formatted, false)
}

fn load_ctx_and_prog_ex(
    file: &Path,
    want_formatted: bool,
    want_c: bool,
) -> Result<LoadedProgram, String> {
    let ctx = ProjectContext::discover_for_file(file)?;
    if !file.is_file() {
        let mut prog = Program::from_modules(file.to_path_buf(), BTreeMap::new());
        prog.diags.push(Diagnostic::error(
            "MOD002",
            file.display().to_string(),
            Span::default(),
            format!("cannot read module '{}': file does not exist", file.display()),
        ));
        return Ok(LoadedProgram {
            ctx,
            prog,
            effective_caps: Vec::new(),
            formatted_modules: None,
            c_source: None,
        });
    }

    let clean_file = clean_abs_path_str(file);
    let (pkg_roots_json, extra_packs_json, canon_pkg_roots) = build_selfhost_context_inputs(&ctx)?;

    let (sh_out_json, raw_ast_opt) = match invoke_selfhost_compiler_default(
        &clean_file,
        &pkg_roots_json,
        &extra_packs_json,
        &canon_pkg_roots,
        true,
        want_formatted,
        want_c,
        true,
    )? {
        SelfhostInvokeOutcome::Done { out_json, raw_ast } => (out_json, raw_ast),
        SelfhostInvokeOutcome::PkgContainmentDenied(msg) => {
            let mut prog = Program::from_modules(PathBuf::from(&clean_file), BTreeMap::new());
            prog.diags.push(Diagnostic::error("MOD004", &clean_file, Span::default(), msg));
            return Ok(LoadedProgram {
                ctx,
                prog,
                effective_caps: Vec::new(),
                formatted_modules: None,
                c_source: None,
            });
        }
    };

    let pkg_checker = SelfhostSandboxHost::new_pkg_checker(&canon_pkg_roots);
    // Defense-in-depth: validate every file path attempted by the selfhost loader (including failed reads)
    // BEFORE returning any diagnostics, repairs, or AST payload.
    if let Err((code, msg)) = check_loaded_files_pkg_containment(&sh_out_json, &pkg_checker) {
        let mut prog = Program::from_modules(PathBuf::from(&clean_file), BTreeMap::new());
        prog.diags.push(Diagnostic::error(code, &clean_file, Span::default(), msg));
        return Ok(LoadedProgram {
            ctx,
            prog,
            effective_caps: Vec::new(),
            formatted_modules: None,
            c_source: None,
        });
    }

    let effective_caps = extract_summary_caps(&sh_out_json);

    if sh_out_json.get("ok").and_then(|v| v.as_bool()) != Some(true) {
        let mut prog = Program::from_modules(PathBuf::from(&clean_file), BTreeMap::new());
        // Defense-in-depth against symlink read-oracle: scrub diagnostics to MOD004 if any file escapes @pkg.
        if let Some(arr) = sh_out_json.get("diags").and_then(|v| v.as_array()) {
            for d in arr {
                let df = d.get("file").and_then(|v| v.as_str()).unwrap_or(&clean_file);
                if let Err((code, msg)) = pkg_checker.check_pkg_containment(df) {
                    prog.diags.clear();
                    prog.diags.push(Diagnostic::error(code, &clean_file, Span::default(), msg));
                    return Ok(LoadedProgram {
                        ctx,
                        prog,
                        effective_caps: Vec::new(),
                        formatted_modules: None,
                        c_source: None,
                    });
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
                return Ok(LoadedProgram {
                    ctx,
                    prog,
                    effective_caps: Vec::new(),
                    formatted_modules: None,
                    c_source: None,
                });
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
        return Ok(LoadedProgram {
            ctx,
            prog,
            effective_caps,
            formatted_modules: None,
            c_source: None,
        });
    }

    let raw = raw_ast_opt.ok_or_else(|| "selfhost frontend did not emit AST JSON".to_string())?;
    #[derive(Deserialize)]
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
                        let resolved = loader
                            .resolve_use(Path::new(&m.file), &u.path)
                            .map_err(|e| format!("MOD004: {}", e))?;
                        let canon = std::fs::canonicalize(&resolved)
                            .map_err(|e| format!("MOD004: cannot resolve '{}': {}", u.path, e))?;
                        if !canon.starts_with(root) {
                            return Err(format!(
                                "MOD004: package import '{}' escapes package root",
                                u.path
                            ));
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
            return Ok(LoadedProgram {
                ctx,
                prog,
                effective_caps,
                formatted_modules: None,
                c_source: None,
            });
        }
    }

    let formatted_modules = if want_formatted {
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

    let c_source = if want_c {
        sh_out_json
            .get("c_source")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
    } else {
        None
    };

    Ok(LoadedProgram {
        ctx,
        prog,
        effective_caps,
        formatted_modules,
        c_source,
    })
}

/// Statically verify an externally provided AST `Program` (used by `dado run-ast`)
/// by invoking the embedded self-hosted `check_program` cell in-process (enforces strict CAP001/ISO*/TYP*).
fn check_ast_program_via_selfhost(
    ctx: &ProjectContext,
    prog: &Program,
) -> Result<Vec<Diagnostic>, String> {
    let sh_prog = load_selfhost_program()?;
    let Some(ck_key) = sh_prog.resolve_entry_or_unique_cell("check_program") else {
        return Err("embedded selfhost compiler missing 'check_program' cell".into());
    };
    let (_, extra_packs_json, canon_pkg_roots) = build_selfhost_context_inputs(ctx)?;

    let mut mods_obj = serde_json::Map::new();
    let mut deps_obj = serde_json::Map::new();
    let mut seen_cmp: BTreeSet<String> = BTreeSet::new();
    let mut missing_use_diags: Vec<Diagnostic> = Vec::new();
    for (path, module) in &prog.modules {
        let (mk, cmp_mk) = norm_ast_key_for_dedup(&path.to_string_lossy());
        if mods_obj.contains_key(&mk) || !seen_cmp.insert(cmp_mk) {
            return Err(format!("duplicate normalized module key '{}'", mk));
        }
        let mut cloned = module.clone();
        if cloned.file.is_empty() {
            cloned.file = mk.clone();
        }
        let file_s = cloned.file.clone();
        mods_obj.insert(
            mk.clone(),
            serde_json::to_value(&cloned).map_err(|e| format!("AST serialize error: {}", e))?,
        );
        let mut dep_list = Vec::new();
        let scope_opt = prog.scopes.get(path);
        for (idx, u) in module.uses.iter().enumerate() {
            if let Some(target) = scope_opt
                .and_then(|sc| sc.use_targets.get(idx))
                .and_then(|t| t.as_ref())
            {
                dep_list.push(serde_json::json!({
                    "target": strip_win_verbatim_prefix(&target.to_string_lossy()),
                    "names": u.names,
                    "line": u.span.line,
                    "col": u.span.col,
                    "offset": u.span.offset,
                    "len": u.span.len,
                }));
            } else {
                missing_use_diags.push(Diagnostic::error(
                    "MOD002",
                    &file_s,
                    u.span,
                    format!("cannot resolve module import '{}' in AST", u.path),
                ));
            }
        }
        deps_obj.insert(mk, JsonValue::Array(dep_list));
    }
    if !missing_use_diags.is_empty() {
        return Ok(missing_use_diags);
    }

    let mut inputs = BTreeMap::new();
    inputs.insert("modules".into(), Value::from_json(&JsonValue::Object(mods_obj)));
    inputs.insert("module_deps".into(), Value::from_json(&JsonValue::Object(deps_obj)));
    if extra_packs_json.as_object().map(|m| !m.is_empty()).unwrap_or(false) {
        inputs.insert("extra_packs".into(), Value::from_json(&extra_packs_json));
    }
    inputs.insert("allow_repairs".into(), Value::Bool(false));

    let mut host = SelfhostSandboxHost::new_pkg_checker(&canon_pkg_roots);
    let mut noop = dado_lang::abi::NoopTraceHook;
    let mut vm = Vm::new_with_profile(sh_prog, &mut host, &mut noop, false);
    let val = vm
        .run_cell(&ck_key, inputs)
        .map_err(|f| format!("selfhost check_program VM fault [{}]: {}", f.code, f.msg))?;
    let out_json = val.to_json();
    if out_json.get("ok").and_then(|v| v.as_bool()) == Some(true) {
        return Ok(Vec::new());
    }
    let fallback_file = prog.entry_file.to_string_lossy().replace('\\', "/");
    let pkg_checker = SelfhostSandboxHost::new_pkg_checker(&canon_pkg_roots);
    Ok(parse_selfhost_diags(&out_json, &fallback_file, &pkg_checker))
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
    let clean = strip_win_verbatim_prefix(raw);
    if cfg!(windows) {
        clean.to_lowercase()
    } else {
        clean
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

    let clean_file = clean_abs_path_str(file);
    let (pkg_roots_json, extra_packs_json, canon_pkg_roots) = build_selfhost_context_inputs(&ctx)?;
    let mut host = SelfhostSandboxHost::new_pkg_checker(&canon_pkg_roots);
    let sh_out_json = if native_selfhost::should_use_native_selfhost() {
        let mut req = serde_json::Map::new();
        req.insert("file".into(), JsonValue::String(clean_file.clone()));
        req.insert("single_file".into(), JsonValue::Bool(false));
        req.insert("format_out".into(), JsonValue::Bool(false));
        req.insert("case_insensitive".into(), JsonValue::Bool(cfg!(windows)));
        req.insert("ide_req".into(), ide_req_json.clone());
        if pkg_roots_json.as_object().map(|m| !m.is_empty()).unwrap_or(false) {
            req.insert("pkg_roots".into(), pkg_roots_json.clone());
        }
        if extra_packs_json.as_object().map(|m| !m.is_empty()).unwrap_or(false) {
            req.insert("extra_packs".into(), extra_packs_json.clone());
        }
        match native_selfhost::invoke_native(&mut host, &JsonValue::Object(req)) {
            Ok(v) => v,
            Err((code, msg)) if code == "SELFHOST_MOD004" => {
                return Ok(SelfhostIdeRequestOutcome::Diagnostics(vec![Diagnostic::error(
                    "MOD004",
                    &clean_file,
                    Span::default(),
                    msg,
                )]));
            }
            Err((code, msg)) => return Err(format!("selfhost native fault [{}]: {}", code, msg)),
        }
    } else {
        let sh_prog = load_selfhost_program()?;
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
        let (res, prof_opt) = Vm::run_entry_profiled(sh_prog, &mut host, inputs, prof_frontend);
        if prof_frontend {
            if let Some(ref prof) = prof_opt {
                emit_profile_stderr(prof);
            }
        }
        match res {
            Ok(v) => v.to_json(),
            Err(f) if f.code == "SELFHOST_MOD004" => {
                return Ok(SelfhostIdeRequestOutcome::Diagnostics(vec![Diagnostic::error(
                    "MOD004",
                    &clean_file,
                    Span::default(),
                    f.msg,
                )]));
            }
            Err(f) => return Err(format!("selfhost VM fault [{}]: {}", f.code, f.msg)),
        }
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
        return Err("selfhost frontend did not return 'ide_result'".into());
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

fn parse_ide_args(rest: &[String]) -> Result<Vec<String>, String> {
    let mut positional = Vec::new();
    let mut passthrough = false;
    for a in rest {
        if passthrough {
            positional.push(a.clone());
            continue;
        }
        if a == "--" {
            passthrough = true;
            continue;
        }
        if a.starts_with("--") {
            return Err(format!("unknown flag '{}'", a));
        }
        positional.push(a.clone());
    }
    Ok(positional)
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
            if a.starts_with("--")
                && !a.contains('=')
                && i + 1 < raw_args.len()
                && !raw_args[i + 1].starts_with("--")
            {
                i += 1;
                tool_args.push(raw_args[i].clone());
            }
        }
        i += 1;
    }

    let prog = load_bundled_program(&payload);
    let ctx = ProjectContext::empty(PathBuf::from("."));
    execute_loaded_program(&ctx, &prog, flags, &tool_args)
}

fn print_usage() {
    let help = serde_json::json!({
        "sdk": "dado",
        "version": "0.10.0",
        "frontend": "selfhost",
        "selfhost_engine": native_selfhost::engine_name(),
        "architecture": {
            "lang": "dado-lang (pure 8-module microkernel: AST, bytecode compiler, Perceus Rc COW VM, dynamic ABI)",
            "cli": "dado-cli (minimal built-in runtime, trace hook, sidecar protocol, @pkg manager, AST bundler, native C99 AOT driver, embedded native selfhost bridge)",
            "selfhost": "selfhost/ (10-module self-hosted compiler, C99 AOT backend, formatter & headless IDE embedded as native C99 library from bootstrap.c.gz with bootstrap.ast.json.gz VM fallback)"
        },
        "commands": {
            "run": "dado run <file.dado> [--schema] [--profile] [--max-chars=N] [--arg val...]",
            "ast": "dado ast <file.dado> [--entry-only]",
            "run-ast": "dado run-ast <ast.json> [--schema] [--profile] [--max-chars=N] [--arg val...]",
            "build": "dado build <file.dado> [-o <output_bin>] [--native] [--emit-c <out.c>] [--cc <compiler>]",
            "bootstrap": "dado bootstrap [entry_file] [-o <out.ast.json.gz>]",
            "check": "dado check <file.dado>",
            "fix": "dado fix <file.dado>",
            "init": "dado init [project_name]",
            "add": "dado add <path> [--name <alias>] [--sidecar] [--timeout-ms <ms>] [--entry <file>] [--arg <val>...]",
            "remove": "dado remove <alias>",
            "list": "dado list [dir]",
            "map": "dado map <file.dado>",
            "def": "dado def <file.dado> <symbol>",
            "refs": "dado refs <file.dado> <symbol>",
            "inspect": "dado inspect <file.dado> <symbol>",
            "trace": "dado trace <file.dado> [--cell <name>] [--line <N>] [--watch a,b] [--max-steps <K>] [-- --arg val...]",
            "refactor": "dado refactor rename <file.dado> <old> <new> [--apply] | swap <file.dado> <wire> <old_cell> <new_cell> [--use-path <p>] [--apply]",
            "test": "dado test <file.dado> <cell>|--cell <cell> --in '<json>|@-|@file.json' [--mock-cap <file.json>] | dado test <file.dado> --fn <fn> [--args|--in '<json>'] [--expect '<json>'] [--cases <file.json>]",
            "doc": "dado doc [pack]"
        }
    });
    println!("{}", serde_json::to_string_pretty(&help).unwrap());
}

#[derive(Default)]
struct RunFlags {
    schema: bool,
    help: bool,
    profile: bool,
    max_chars: Option<usize>,
}

fn split_dado_and_tool_flags(rest: &[String]) -> Result<(PathBuf, RunFlags, Vec<String>), String> {
    if rest.is_empty() {
        return Err("missing <file.dado> argument".into());
    }
    let file = PathBuf::from(&rest[0]);
    let mut flags = RunFlags::default();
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
        } else if a == "--write-fix" || a.starts_with("--write-fix=") {
            return Err(
                "'--write-fix' has been removed; use 'dado fix' to write formatted files to disk"
                    .into(),
            );
        } else if a == "--frontend" || a.starts_with("--frontend=") {
            return Err(
                "'--frontend' has been removed in v0.6.0 (Dado uses the unified self-hosted frontend)"
                    .into(),
            );
        } else if a == "--profile" {
            flags.profile = true;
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
        println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": "usage: dado ast <file.dado> [--entry-only]"}));
        return ExitCode::from(2);
    }
    let file = Path::new(&rest[0]);
    let mut entry_only = false;
    for flag in &rest[1..] {
        if flag == "--entry-only" {
            entry_only = true;
        } else {
            println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": format!("unknown flag '{}' for dado ast", flag)}));
            return ExitCode::from(2);
        }
    }
    let loaded = match load_ctx_and_prog(file) {
        Ok(x) => x,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "PRJ_ERR", "msg": e}));
            return ExitCode::from(1);
        }
    };
    let prog = loaded.prog;
    if !prog.diags.is_empty() {
        println!("{}", serde_json::json!({"ok": false, "diagnostics": prog.diags}));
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
    let resp = serde_json::json!({
        "ok": true,
        "frontend": "selfhost",
        "entry": prog.entry_file.to_string_lossy().replace('\\', "/"),
        "modules": modules
    });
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

    let mut prog = if val.get("modules").is_some() || val.get("entry").is_some() {
        let Some(entry_s) = val
            .get("entry")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
        else {
            println!("{}", serde_json::json!({"ok": false, "code": "AST_SCHEMA", "msg": "'entry' must be a non-empty string"}));
            return ExitCode::from(1);
        };
        let Some(mods_val) = val.get("modules").cloned() else {
            println!("{}", serde_json::json!({"ok": false, "code": "AST_SCHEMA", "msg": "missing 'modules' object in AST"}));
            return ExitCode::from(1);
        };
        let mods_map: BTreeMap<String, Module> = match serde_json::from_value(mods_val) {
            Ok(m) => m,
            Err(e) => {
                println!("{}", serde_json::json!({"ok": false, "code": "AST_SCHEMA", "msg": e.to_string()}));
                return ExitCode::from(1);
            }
        };
        let mut seen_slash: BTreeSet<String> = BTreeSet::new();
        let mut seen_cmp: BTreeMap<String, String> = BTreeMap::new();
        let mut path_map: BTreeMap<PathBuf, Module> = BTreeMap::new();
        for (k, v) in mods_map {
            let (slash_k, cmp_k) = norm_ast_key_for_dedup(&k);
            if !seen_slash.insert(slash_k.clone()) || seen_cmp.contains_key(&cmp_k) {
                println!("{}", serde_json::json!({"ok": false, "code": "AST_SCHEMA", "msg": format!("duplicate normalized module key '{}'", k)}));
                return ExitCode::from(1);
            }
            seen_cmp.insert(cmp_k, slash_k.clone());
            path_map.insert(PathBuf::from(slash_k), v);
        }
        let (_, entry_cmp) = norm_ast_key_for_dedup(entry_s);
        let Some(matched_entry) = seen_cmp.get(&entry_cmp) else {
            println!("{}", serde_json::json!({"ok": false, "code": "AST_SCHEMA", "msg": format!("entry module '{}' not found in 'modules'", entry_s)}));
            return ExitCode::from(1);
        };
        Program::from_modules_with(PathBuf::from(matched_entry), path_map, &loader)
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

    if prog.diags.is_empty() {
        match check_ast_program_via_selfhost(&ctx, &prog) {
            Ok(diags) => prog.diags.extend(diags),
            Err(e) => {
                println!("{}", serde_json::json!({"ok": false, "code": "AST_CHECK", "msg": e}));
                return ExitCode::from(1);
            }
        }
    }

    execute_loaded_program(&ctx, &prog, flags, &tool_args)
}

fn cmd_run(rest: &[String]) -> ExitCode {
    let (file, flags, tool_args) = match split_dado_and_tool_flags(rest) {
        Ok(x) => x,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": e}));
            return ExitCode::from(2);
        }
    };
    let loaded = match load_ctx_and_prog(&file) {
        Ok(x) => x,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "PRJ_ERR", "msg": e}));
            return ExitCode::from(1);
        }
    };
    execute_loaded_program(&loaded.ctx, &loaded.prog, flags, &tool_args)
}

fn execute_loaded_program(
    ctx: &ProjectContext,
    prog: &Program,
    flags: RunFlags,
    tool_args: &[String],
) -> ExitCode {
    if !prog.diags.is_empty() {
        println!(
            "{}",
            serde_json::json!({
                "ok": false,
                "code": prog.diags[0].code,
                "repairs": compact_repairs(&prog.repairs),
                "diagnostics": prog.diags
            })
        );
        return ExitCode::from(1);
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
            if !prog.repairs.is_empty() {
                out["repairs"] = serde_json::json!(compact_repairs(&prog.repairs));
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

struct TempDirGuard(PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn create_exclusive_temp_dir(prefix: &str) -> Result<PathBuf, String> {
    static DIR_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let base = std::env::temp_dir();
    let pid = std::process::id();
    for _ in 0..64 {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = DIR_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let cand = base.join(format!("{}_{}_{}_{}", prefix, pid, nanos, seq));
        match std::fs::create_dir(&cand) {
            Ok(()) => return Ok(cand),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("cannot create temp build directory: {}", e)),
        }
    }
    Err("cannot create unique temp build directory after 64 attempts".to_string())
}

const NATIVE_CC_BASE_FLAGS: &[&str] = &[
    "-std=c99",
    "-O2",
    "-Wall",
    "-Wextra",
    "-Wno-unused-function",
    "-Wno-unused-parameter",
];

#[derive(Debug, Clone)]
struct CCompilerInfo {
    path: String,
    is_clang: bool,
    is_msvc_target: bool,
    version_banner: String,
}

fn strip_win_verbatim_path(p: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(s) = p.to_str() {
            if let Some(rest) = s.strip_prefix(r"\\?\") {
                if !rest.starts_with(r"UNC\") {
                    return PathBuf::from(rest);
                }
            }
        }
    }
    p.to_path_buf()
}

fn probe_c_compiler(cc: &str) -> Option<CCompilerInfo> {
    let out = std::process::Command::new(cc).arg("--version").output().ok()?;
    if !out.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let mut version_banner = stdout.trim().to_string();
    let stderr_trim = stderr.trim();
    if !stderr_trim.is_empty() {
        if !version_banner.is_empty() {
            version_banner.push('\n');
        }
        version_banner.push_str(stderr_trim);
    }
    let lower = version_banner.to_lowercase();
    let stem_lower = Path::new(cc)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_lowercase();
    let is_clang_cl = stem_lower == "clang-cl" || stem_lower.starts_with("clang-cl-");
    let is_clang = !is_clang_cl && lower.contains("clang");
    let is_msvc_target =
        lower.contains("msvc") && !lower.contains("gnu") && !lower.contains("mingw");
    Some(CCompilerInfo {
        path: cc.to_string(),
        is_clang,
        is_msvc_target,
        version_banner,
    })
}

fn detect_c_compiler(override_cc: Option<&str>) -> Result<CCompilerInfo, String> {
    if let Some(cc) = override_cc {
        if let Some(info) = probe_c_compiler(cc) {
            return Ok(info);
        }
        return Err(format!(
            "specified C compiler '{}' is not available or failed '--version'",
            cc
        ));
    }
    for cand in ["clang", "gcc", "cc"] {
        if let Some(info) = probe_c_compiler(cand) {
            return Ok(info);
        }
    }
    Err(
        "no C99 compiler found (tried clang, gcc, cc); install clang or gcc, or pass --cc <compiler>"
            .to_string(),
    )
}

fn compute_pch_cache_key(compiler: &CCompilerInfo, pch_flags: &[String]) -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"dado-pch-v1\0");
    hasher.update(compiler.path.as_bytes());
    hasher.update(b"\0");
    hasher.update(compiler.version_banner.as_bytes());
    hasher.update(b"\0");
    for flag in pch_flags {
        hasher.update(flag.as_bytes());
        hasher.update(b"\0");
    }
    hasher.update(b"\0");
    for env_name in [
        "CPATH",
        "C_INCLUDE_PATH",
        "INCLUDE",
        "SDKROOT",
        "MACOSX_DEPLOYMENT_TARGET",
    ] {
        if let Ok(val) = std::env::var(env_name) {
            hasher.update(env_name.as_bytes());
            hasher.update(b"=");
            hasher.update(val.as_bytes());
            hasher.update(b"\0");
        }
    }
    hasher.update(b"\0");
    hasher.update(&(EMBEDDED_DADO_RT_H.len() as u64).to_le_bytes());
    hasher.update(EMBEDDED_DADO_RT_H.as_bytes());
    let hex = hasher.finalize().to_hex();
    hex.as_str()[..32].to_string()
}

/// Atomically publish `tmp_path` to `final_path` without ever overwriting an existing `final_path`
/// (preserving mtime and preventing races with concurrent readers/compilers).
fn atomic_publish_no_replace(tmp_path: &Path, final_path: &Path) -> bool {
    match std::fs::hard_link(tmp_path, final_path) {
        Ok(()) => {
            let _ = std::fs::remove_file(tmp_path);
            true
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            let _ = std::fs::remove_file(tmp_path);
            true
        }
        Err(_) => {
            if final_path.is_file() {
                let _ = std::fs::remove_file(tmp_path);
                return true;
            }
            match std::fs::rename(tmp_path, final_path) {
                Ok(()) => true,
                Err(_) => {
                    let _ = std::fs::remove_file(tmp_path);
                    final_path.is_file()
                }
            }
        }
    }
}

#[cfg(unix)]
fn resolve_pch_cache_dir() -> Option<PathBuf> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    unsafe extern "C" {
        fn geteuid() -> u32;
    }
    let uid = unsafe { geteuid() };
    let base = std::env::var_os("XDG_CACHE_HOME")
        .filter(|v| !v.is_empty())
        .map(|v| PathBuf::from(v).join("dado").join("pch"))
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|v| !v.is_empty())
                .map(|v| PathBuf::from(v).join(".cache").join("dado").join("pch"))
        })
        .unwrap_or_else(|| std::env::temp_dir().join(format!("dado_pch_cache_{}", uid)));

    if let Some(parent) = base.parent() {
        std::fs::create_dir_all(parent).ok()?;
    }
    match std::fs::DirBuilder::new().mode(0o700).create(&base) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(_) => return None,
    }
    let meta = std::fs::symlink_metadata(&base).ok()?;
    if !meta.file_type().is_dir() || meta.uid() != uid {
        return None;
    }
    if (meta.mode() & 0o077) != 0 {
        let perms = std::fs::Permissions::from_mode(0o700);
        std::fs::set_permissions(&base, perms).ok()?;
    }
    Some(base)
}

#[cfg(not(unix))]
fn resolve_pch_cache_dir() -> Option<PathBuf> {
    let dir = strip_win_verbatim_path(&std::env::temp_dir().join("dado_pch_cache"));
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

fn ensure_clang_pch(compiler: &CCompilerInfo, pch_flags: &[String]) -> Option<PathBuf> {
    static PCH_TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    if !compiler.is_clang {
        return None;
    }
    let key = compute_pch_cache_key(compiler, pch_flags);
    let cache_dir = resolve_pch_cache_dir()?;

    let hdr_path = cache_dir.join(format!("rt_{}.h", key));
    let pch_path = cache_dir.join(format!("rt_{}.pch", key));
    if pch_path.is_file() && hdr_path.is_file() {
        return Some(pch_path);
    }
    if !hdr_path.is_file() && pch_path.is_file() {
        let _ = std::fs::remove_file(&pch_path);
    }

    let pid = std::process::id();
    let seq = PCH_TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let uniq = format!("{}_{}_{}", pid, seq, nanos);

    if !hdr_path.is_file() {
        let hdr_tmp = cache_dir.join(format!("rt_{}_{}.h.tmp", key, uniq));
        if std::fs::write(&hdr_tmp, EMBEDDED_DADO_RT_H.as_bytes()).is_err() {
            let _ = std::fs::remove_file(&hdr_tmp);
            return None;
        }
        if !atomic_publish_no_replace(&hdr_tmp, &hdr_path) {
            return None;
        }
    }

    let pch_tmp = cache_dir.join(format!("rt_{}_{}.pch.tmp", key, uniq));
    let out = std::process::Command::new(&compiler.path)
        .args(pch_flags)
        .args(["-x", "c-header"])
        .arg(&hdr_path)
        .arg("-o")
        .arg(&pch_tmp)
        .output()
        .ok()?;
    if !out.status.success() {
        let _ = std::fs::remove_file(&pch_tmp);
        return None;
    }
    if atomic_publish_no_replace(&pch_tmp, &pch_path) && pch_path.is_file() {
        Some(pch_path)
    } else {
        None
    }
}

fn append_native_linker_args(
    cmd: &mut std::process::Command,
    compiler: &CCompilerInfo,
    extern_build: &project::ResolvedExternBuild,
) {
    #[cfg(windows)]
    {
        if compiler.is_msvc_target {
            cmd.arg("-Wl,/STACK:16777216");
        } else {
            cmd.arg("-Wl,--stack,16777216");
        }
        for lib in &extern_build.link_libs {
            if compiler.is_msvc_target && lib.ends_with(".lib") {
                cmd.arg(format!("-Wl,{}", lib));
            } else {
                cmd.arg(format!("-l{}", lib));
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = compiler;
        cmd.arg("-lm");
        for lib in &extern_build.link_libs {
            if lib != "m" {
                cmd.arg(format!("-l{}", lib));
            }
        }
    }
}

fn cmd_build(rest: &[String]) -> ExitCode {
    if rest.is_empty() {
        println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": "usage: dado build <file.dado> [-o <output_bin>] [--native] [--emit-c <out.c>] [--cc <compiler>]"}));
        return ExitCode::from(2);
    }
    let started = std::time::Instant::now();
    let entry_path = PathBuf::from(&rest[0]);
    let mut out_path: Option<PathBuf> = None;
    let mut native_mode = false;
    let mut emit_c_path: Option<PathBuf> = None;
    let mut cc_override: Option<String> = None;
    let mut i = 1usize;
    while i < rest.len() {
        if rest[i] == "-o" || rest[i] == "--out" {
            if i + 1 >= rest.len() {
                println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": format!("missing value for '{}'", rest[i])}));
                return ExitCode::from(2);
            }
            i += 1;
            out_path = Some(PathBuf::from(&rest[i]));
        } else if let Some(v) = rest[i].strip_prefix("--out=") {
            if v.is_empty() {
                println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": "missing value for '--out'"}));
                return ExitCode::from(2);
            }
            out_path = Some(PathBuf::from(v));
        } else if rest[i] == "--native" {
            native_mode = true;
        } else if rest[i] == "--emit-c" {
            if i + 1 >= rest.len() {
                println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": "missing value for '--emit-c'"}));
                return ExitCode::from(2);
            }
            i += 1;
            emit_c_path = Some(PathBuf::from(&rest[i]));
        } else if let Some(v) = rest[i].strip_prefix("--emit-c=") {
            if v.is_empty() {
                println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": "missing value for '--emit-c'"}));
                return ExitCode::from(2);
            }
            emit_c_path = Some(PathBuf::from(v));
        } else if rest[i] == "--cc" {
            if i + 1 >= rest.len() {
                println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": "missing value for '--cc'"}));
                return ExitCode::from(2);
            }
            i += 1;
            cc_override = Some(rest[i].clone());
        } else if let Some(v) = rest[i].strip_prefix("--cc=") {
            if v.is_empty() {
                println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": "missing value for '--cc'"}));
                return ExitCode::from(2);
            }
            cc_override = Some(v.to_string());
        } else {
            println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": format!("unknown build flag '{}'", rest[i])}));
            return ExitCode::from(2);
        }
        i += 1;
    }

    if cc_override.is_some() && !native_mode {
        println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": "'--cc' can only be used together with '--native'"}));
        return ExitCode::from(2);
    }

    let want_c = native_mode || emit_c_path.is_some();
    let codegen_t0 = std::time::Instant::now();
    let loaded = match load_ctx_and_prog_ex(&entry_path, false, want_c) {
        Ok(x) => x,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "PRJ_ERR", "msg": e}));
            return ExitCode::from(1);
        }
    };
    let codegen_ms = codegen_t0.elapsed().as_millis();
    let ctx = loaded.ctx;
    let prog = loaded.prog;
    if !prog.diags.is_empty() {
        println!("{}", serde_json::json!({"ok": false, "code": "BLD001", "diagnostics": prog.diags}));
        return ExitCode::from(1);
    }

    let registry = match ctx.build_registry() {
        Ok(r) => r,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "CAP_REG", "msg": e}));
            return ExitCode::from(1);
        }
    };
    let sidecar_packs = ctx.sidecar_pack_names();
    let used_ext =
        find_used_external_packs(&prog, &loaded.effective_caps, &registry, &sidecar_packs);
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

    let extern_fns: Vec<(&str, &dado_lang::ast::ExternSpec)> = prog
        .canon_fns
        .values()
        .filter_map(|(_, f)| f.extern_spec.as_ref().map(|es| (f.name.as_str(), es)))
        .collect();

    if !want_c && !extern_fns.is_empty() {
        let syms: Vec<&str> = extern_fns.iter().map(|(_, es)| es.symbol.as_str()).collect();
        println!(
            "{}",
            serde_json::json!({
                "ok": false,
                "code": "BLD002",
                "msg": "extern declarations require native compilation ('dado build --native')",
                "extern_symbols": syms
            })
        );
        return ExitCode::from(1);
    }

    if want_c {
        if let Some((fname, es)) = extern_fns.iter().find(|(_, es)| es.abi != "c") {
            println!(
                "{}",
                serde_json::json!({
                    "ok": false,
                    "code": "BLD005",
                    "msg": format!(
                        "extern fn '{}' declares unsupported ABI '{}' for native C99 build (expected 'c')",
                        fname, es.abi
                    ),
                    "abi": es.abi,
                    "symbol": es.symbol
                })
            );
            return ExitCode::from(1);
        }

        let Some(c_body) = loaded.c_source else {
            println!("{}", serde_json::json!({"ok": false, "code": "BLD003", "msg": "selfhost C99 backend did not produce C source"}));
            return ExitCode::from(1);
        };
        let loaded_files: Vec<PathBuf> = prog.modules.keys().cloned().collect();
        let extern_build = match ctx.collect_extern_build_inputs(&loaded_files) {
            Ok(eb) => eb,
            Err(e) => {
                println!("{}", serde_json::json!({"ok": false, "code": "BLD003", "msg": e}));
                return ExitCode::from(1);
            }
        };
        let has_extern_units = !extern_fns.is_empty() || !extern_build.c_sources.is_empty();
        let build_full_c = |enable_extern: bool| -> String {
            let prefix = if enable_extern {
                "#ifndef DADO_ENABLE_EXTERN\n#define DADO_ENABLE_EXTERN 1\n#endif\n"
            } else {
                ""
            };
            let mut s = String::with_capacity(
                prefix.len() + EMBEDDED_DADO_RT_H.len() + c_body.len() + 2,
            );
            s.push_str(prefix);
            s.push_str(EMBEDDED_DADO_RT_H);
            s.push('\n');
            s.push_str(&c_body);
            s
        };

        if let Some(ref c_out) = emit_c_path {
            let full_c = build_full_c(has_extern_units);
            if let Err(e) = atomic_write_file(c_out, full_c.as_bytes(), "emitc", false) {
                println!("{}", serde_json::json!({"ok": false, "code": "BLD_IO", "msg": e}));
                return ExitCode::from(1);
            }
            if !native_mode {
                let mut resp = serde_json::json!({
                    "ok": true,
                    "op": "build",
                    "mode": "emit-c",
                    "frontend": "selfhost",
                    "tool": sig.name,
                    "kind": sig.kind,
                    "c_output": c_out.display().to_string(),
                    "modules": prog.modules.len(),
                    "c_bytes": full_c.len(),
                    "caps": loaded.effective_caps,
                    "codegen_ms": codegen_ms,
                    "build_ms": started.elapsed().as_millis()
                });
                if !prog.repairs.is_empty() {
                    resp["repairs"] = serde_json::json!(compact_repairs(&prog.repairs));
                }
                println!("{}", resp);
                return ExitCode::SUCCESS;
            }
        }

        let compiler = match detect_c_compiler(cc_override.as_deref()) {
            Ok(c) => c,
            Err(e) => {
                println!("{}", serde_json::json!({"ok": false, "code": "BLD003", "msg": e}));
                return ExitCode::from(1);
            }
        };

        let target_path = out_path.unwrap_or_else(|| {
            let ext = if cfg!(windows) { ".exe" } else { "" };
            PathBuf::from(format!("{}{}", sig.name, ext))
        });
        if let Some(parent) = target_path.parent() {
            if !parent.as_os_str().is_empty() {
                if let Err(e) = std::fs::create_dir_all(parent) {
                    println!("{}", serde_json::json!({"ok": false, "code": "BLD_IO", "msg": format!("cannot create output directory '{}': {}", parent.display(), e)}));
                    return ExitCode::from(1);
                }
            }
        }

        let tmp_dir = match create_exclusive_temp_dir("dado_native") {
            Ok(d) => d,
            Err(e) => {
                println!("{}", serde_json::json!({"ok": false, "code": "BLD_IO", "msg": e}));
                return ExitCode::from(1);
            }
        };
        let _guard = TempDirGuard(tmp_dir.clone());
        if has_extern_units {
            let tmp_extern_h = tmp_dir.join("dado_extern.h");
            if let Err(e) = std::fs::write(&tmp_extern_h, EMBEDDED_DADO_EXTERN_H.as_bytes()) {
                println!("{}", serde_json::json!({"ok": false, "code": "BLD_IO", "msg": format!("cannot write temp dado_extern.h: {}", e)}));
                return ExitCode::from(1);
            }
        }
        let tmp_bin = tmp_dir.join(if cfg!(windows) { "prog.exe" } else { "prog" });

        let cc_t0 = std::time::Instant::now();
        let mut common_cc_flags: Vec<String> = NATIVE_CC_BASE_FLAGS
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        if has_extern_units {
            common_cc_flags.push("-DDADO_ENABLE_EXTERN=1".to_string());
        }

        let mut pch_used_path: Option<PathBuf> = None;
        let mut cc_out_opt: Option<std::process::Output> = None;

        if let Some(pch_path) = ensure_clang_pch(&compiler, &common_cc_flags) {
            let tmp_body_c = tmp_dir.join("prog_body.c");
            if std::fs::write(&tmp_body_c, c_body.as_bytes()).is_ok() {
                let pch_attempt: Option<std::process::Output> =
                    if extern_build.c_sources.is_empty() {
                        let mut cmd = std::process::Command::new(&compiler.path);
                        cmd.args(&common_cc_flags);
                        cmd.arg("-include-pch").arg(&pch_path);
                        if has_extern_units {
                            cmd.arg("-I").arg(strip_win_verbatim_path(&tmp_dir));
                        }
                        for inc_dir in &extern_build.include_dirs {
                            cmd.arg("-I").arg(strip_win_verbatim_path(inc_dir));
                        }
                        cmd.arg("-o").arg(strip_win_verbatim_path(&tmp_bin));
                        cmd.arg(strip_win_verbatim_path(&tmp_body_c));
                        append_native_linker_args(&mut cmd, &compiler, &extern_build);
                        cmd.output().ok()
                    } else {
                        let tmp_obj =
                            tmp_dir.join(if compiler.is_msvc_target { "prog.obj" } else { "prog.o" });
                        let mut obj_cmd = std::process::Command::new(&compiler.path);
                        obj_cmd.args(&common_cc_flags);
                        obj_cmd.arg("-include-pch").arg(&pch_path);
                        obj_cmd.arg("-c");
                        obj_cmd.arg("-o").arg(strip_win_verbatim_path(&tmp_obj));
                        obj_cmd.arg(strip_win_verbatim_path(&tmp_body_c));
                        match obj_cmd.output() {
                            Ok(o) if o.status.success() => {
                                let mut link_cmd = std::process::Command::new(&compiler.path);
                                link_cmd.args(NATIVE_CC_BASE_FLAGS);
                                if has_extern_units {
                                    link_cmd.arg("-I").arg(strip_win_verbatim_path(&tmp_dir));
                                }
                                for inc_dir in &extern_build.include_dirs {
                                    link_cmd.arg("-I").arg(strip_win_verbatim_path(inc_dir));
                                }
                                link_cmd.arg("-o").arg(strip_win_verbatim_path(&tmp_bin));
                                link_cmd.arg(strip_win_verbatim_path(&tmp_obj));
                                for c_src in &extern_build.c_sources {
                                    link_cmd.arg(strip_win_verbatim_path(c_src));
                                }
                                append_native_linker_args(&mut link_cmd, &compiler, &extern_build);
                                link_cmd.output().ok()
                            }
                            Ok(o) => Some(o),
                            Err(_) => None,
                        }
                    };

                if let Some(o) = pch_attempt {
                    if o.status.success() {
                        cc_out_opt = Some(o);
                    } else {
                        pch_used_path = Some(pch_path);
                    }
                } else {
                    pch_used_path = Some(pch_path);
                }
            }
        }

        let cc_out = match cc_out_opt {
            Some(o) => o,
            None => {
                let full_c_fallback = build_full_c(has_extern_units);
                let tmp_c = tmp_dir.join("prog.c");
                if let Err(e) = std::fs::write(&tmp_c, full_c_fallback.as_bytes()) {
                    println!("{}", serde_json::json!({"ok": false, "code": "BLD_IO", "msg": format!("cannot write temp C source: {}", e)}));
                    return ExitCode::from(1);
                }
                let mut cmd = std::process::Command::new(&compiler.path);
                cmd.args(&common_cc_flags);
                if has_extern_units {
                    cmd.arg("-I").arg(strip_win_verbatim_path(&tmp_dir));
                }
                for inc_dir in &extern_build.include_dirs {
                    cmd.arg("-I").arg(strip_win_verbatim_path(inc_dir));
                }
                cmd.arg("-o").arg(strip_win_verbatim_path(&tmp_bin));
                cmd.arg(strip_win_verbatim_path(&tmp_c));
                for c_src in &extern_build.c_sources {
                    cmd.arg(strip_win_verbatim_path(c_src));
                }
                append_native_linker_args(&mut cmd, &compiler, &extern_build);
                let out = match cmd.output() {
                    Ok(o) => o,
                    Err(e) => {
                        println!("{}", serde_json::json!({"ok": false, "code": "BLD003", "msg": format!("failed to invoke C compiler '{}': {}", compiler.path, e)}));
                        return ExitCode::from(1);
                    }
                };
                if out.status.success() {
                    if let Some(stale_pch) = pch_used_path {
                        let _ = std::fs::remove_file(stale_pch);
                    }
                }
                out
            }
        };
        let cc_ms = cc_t0.elapsed().as_millis();
        if !cc_out.status.success() {
            let stderr_s = String::from_utf8_lossy(&cc_out.stderr).to_string();
            let stdout_s = String::from_utf8_lossy(&cc_out.stdout).to_string();
            println!(
                "{}",
                serde_json::json!({
                    "ok": false,
                    "code": "BLD004",
                    "compiler": compiler.path,
                    "msg": "C compiler failed to build native binary",
                    "stderr": stderr_s,
                    "stdout": stdout_s
                })
            );
            return ExitCode::from(1);
        }

        let bin_bytes = match std::fs::read(&tmp_bin) {
            Ok(b) => b,
            Err(e) => {
                println!("{}", serde_json::json!({"ok": false, "code": "BLD_IO", "msg": format!("cannot read compiled native binary: {}", e)}));
                return ExitCode::from(1);
            }
        };
        if let Err(e) = atomic_write_file(&target_path, &bin_bytes, "native", true) {
            println!("{}", serde_json::json!({"ok": false, "code": "BLD_IO", "msg": e}));
            return ExitCode::from(1);
        }

        let size_bytes = bin_bytes.len() as u64;
        let mut resp = serde_json::json!({
            "ok": true,
            "op": "build",
            "mode": "native",
            "frontend": "selfhost",
            "compiler": compiler.path,
            "tool": sig.name,
            "kind": sig.kind,
            "output": target_path.display().to_string(),
            "modules": prog.modules.len(),
            "size_bytes": size_bytes,
            "caps": loaded.effective_caps,
            "codegen_ms": codegen_ms,
            "cc_ms": cc_ms,
            "build_ms": started.elapsed().as_millis()
        });
        if let Some(ref c_out) = emit_c_path {
            resp["c_output"] = serde_json::json!(c_out.display().to_string());
        }
        if !prog.repairs.is_empty() {
            resp["repairs"] = serde_json::json!(compact_repairs(&prog.repairs));
        }
        println!("{}", resp);
        return ExitCode::SUCCESS;
    }

    let target_path = out_path.unwrap_or_else(|| {
        let ext = if cfg!(windows) { ".exe" } else { "" };
        PathBuf::from(format!("{}{}", sig.name, ext))
    });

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
                "frontend": "selfhost",
                "tool": sig.name,
                "kind": sig.kind,
                "output": target_path.display().to_string(),
                "modules": payload.modules.len(),
                "size_bytes": size_bytes,
                "caps": loaded.effective_caps,
                "build_ms": started.elapsed().as_millis()
            });
            if !prog.repairs.is_empty() {
                resp["repairs"] = serde_json::json!(compact_repairs(&prog.repairs));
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

/// Pure-Rust RFC 6234 SHA-256 (zero external crate dependencies) for bootstrap fixed-point receipts.
fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = Vec::with_capacity(((data.len() + 9 + 63) / 64) * 64);
    msg.extend_from_slice(data);
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes(chunk[i * 4..i * 4 + 4].try_into().unwrap());
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (slot, delta) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *slot = slot.wrapping_add(delta);
        }
    }
    let mut hex = String::with_capacity(64);
    for word in h {
        hex.push_str(&format!("{:08x}", word));
    }
    hex
}

fn determine_bootstrap_base_prefix(entry_path: &Path, clean_entry: &str) -> String {
    if !entry_path.is_absolute() {
        if let Ok(cwd) = std::env::current_dir() {
            let cwd_s = clean_abs_path_str(&cwd);
            let cwd_pref = if cwd_s.ends_with('/') {
                cwd_s
            } else {
                format!("{}/", cwd_s)
            };
            let matches = if cfg!(windows) {
                strip_prefix_case_insensitive(clean_entry, &cwd_pref).is_some()
            } else {
                clean_entry.starts_with(&cwd_pref)
            };
            if matches {
                return cwd_pref;
            }
        }
    }
    if let Some((dir, _)) = clean_entry.rsplit_once('/') {
        if dir.ends_with("/selfhost") {
            if let Some((parent, _)) = dir.rsplit_once('/') {
                return format!("{}/", parent);
            }
        }
        return format!("{}/", dir);
    }
    String::new()
}

fn strip_base_prefix(raw: &str, base_prefix: &str) -> Result<String, String> {
    let clean = strip_win_verbatim_prefix(raw);
    let clean_base = strip_win_verbatim_prefix(base_prefix);
    let rel: &str = if !clean_base.is_empty() {
        if cfg!(windows) {
            strip_prefix_case_insensitive(&clean, &clean_base).unwrap_or(clean.as_str())
        } else {
            clean.strip_prefix(clean_base.as_str()).unwrap_or(clean.as_str())
        }
    } else {
        clean.as_str()
    };
    let mut trimmed = rel;
    while let Some(rest) = trimmed.strip_prefix("./") {
        trimmed = rest;
    }
    if trimmed.is_empty()
        || trimmed.starts_with('/')
        || (trimmed.len() >= 2 && trimmed.as_bytes()[1] == b':')
        || trimmed.split('/').any(|seg| seg == "..")
    {
        return Err(format!(
            "cannot relativize bootstrap path '{}' against base '{}' (host absolute or '..' paths are forbidden in bootstrap snapshots)",
            raw, base_prefix
        ));
    }
    Ok(trimmed.to_string())
}

fn validate_bootstrap_use_path(module_rel: &str, use_path: &str) -> Result<(), String> {
    let clean = strip_win_verbatim_prefix(use_path);
    if clean.is_empty()
        || clean.starts_with('@')
        || clean.starts_with('/')
        || (clean.len() >= 2 && clean.as_bytes()[1] == b':')
    {
        return Err(format!(
            "bootstrap snapshot forbids absolute or @pkg use path '{}' in '{}'",
            use_path, module_rel
        ));
    }
    let mut depth: i32 = module_rel
        .rsplit_once('/')
        .map(|(dir, _)| dir.split('/').filter(|s| !s.is_empty() && *s != ".").count() as i32)
        .unwrap_or(0);
    for seg in clean.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                depth -= 1;
                if depth < 0 {
                    return Err(format!(
                        "bootstrap snapshot forbids escaping '..' use path '{}' in '{}'",
                        use_path, module_rel
                    ));
                }
            }
            _ => depth += 1,
        }
    }
    Ok(())
}

fn canonicalize_bootstrap_ast(
    raw_ast_json: &str,
    base_prefix: &str,
) -> Result<(BootstrapAst, String), String> {
    let parsed: BootstrapAst = serde_json::from_str(raw_ast_json)
        .map_err(|e| format!("invalid AST JSON emitted during bootstrap: {}", e))?;
    let entry = strip_base_prefix(&parsed.entry, base_prefix)?;
    let mut modules = BTreeMap::new();
    for (k, mut m) in parsed.modules {
        let rk = strip_base_prefix(&k, base_prefix)?;
        m.file = strip_base_prefix(&m.file, base_prefix)?;
        for u in &m.uses {
            validate_bootstrap_use_path(&rk, &u.path)?;
        }
        if modules.contains_key(&rk) {
            return Err(format!("duplicate canonical bootstrap module key '{}'", rk));
        }
        modules.insert(rk, m);
    }
    if !modules.contains_key(&entry) {
        return Err(format!(
            "canonical bootstrap entry '{}' not found in modules",
            entry
        ));
    }
    let clean_ast = BootstrapAst { entry, modules };
    let canonical_json = serde_json::to_string(&clean_ast)
        .map_err(|e| format!("failed to serialize canonical bootstrap AST: {}", e))?;
    Ok((clean_ast, canonical_json))
}

fn derive_bootstrap_c_gz_path(ast_gz_path: &Path) -> PathBuf {
    let s = ast_gz_path.to_string_lossy();
    if let Some(stem) = s.strip_suffix(".ast.json.gz") {
        PathBuf::from(format!("{}.c.gz", stem))
    } else if let Some(stem) = s.strip_suffix(".gz") {
        PathBuf::from(format!("{}.c.gz", stem))
    } else {
        PathBuf::from(format!("{}.c.gz", s))
    }
}

fn cmd_bootstrap(rest: &[String]) -> ExitCode {
    let mut entry_path = PathBuf::from("selfhost/main.dado");
    let mut out_path = PathBuf::from("selfhost/bootstrap.ast.json.gz");
    let mut seen_entry = false;
    let mut i = 0usize;
    while i < rest.len() {
        let a = &rest[i];
        if a == "-o" || a == "--out" {
            if i + 1 >= rest.len() {
                println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": format!("missing value for '{}'", a)}));
                return ExitCode::from(2);
            }
            i += 1;
            out_path = PathBuf::from(&rest[i]);
        } else if let Some(v) = a.strip_prefix("--out=") {
            if v.is_empty() {
                println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": "missing value for '--out'"}));
                return ExitCode::from(2);
            }
            out_path = PathBuf::from(v);
        } else if a.starts_with('-') {
            println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": format!("unknown flag '{}' for dado bootstrap (usage: dado bootstrap [entry_file] [-o <out.gz>])", a)}));
            return ExitCode::from(2);
        } else if !seen_entry {
            entry_path = PathBuf::from(a);
            seen_entry = true;
        } else {
            println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": format!("unexpected argument '{}' for dado bootstrap", a)}));
            return ExitCode::from(2);
        }
        i += 1;
    }

    if !entry_path.is_file() {
        println!("{}", serde_json::json!({"ok": false, "code": "MOD002", "msg": format!("cannot read entry file '{}'", entry_path.display())}));
        return ExitCode::from(1);
    }

    let ctx = match ProjectContext::discover_for_file(&entry_path) {
        Ok(c) => c,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "PRJ_ERR", "msg": e}));
            return ExitCode::from(1);
        }
    };
    let clean_entry = clean_abs_path_str(&entry_path);
    let base_prefix = determine_bootstrap_base_prefix(&entry_path, &clean_entry);
    let (pkg_roots_json, extra_packs_json, canon_pkg_roots) = match build_selfhost_context_inputs(&ctx) {
        Ok(x) => x,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "PRJ_ERR", "msg": e}));
            return ExitCode::from(1);
        }
    };
    let pkg_checker = SelfhostSandboxHost::new_pkg_checker(&canon_pkg_roots);

    // Stage 1: compile entry_file with current embedded (native or VM) or DADO_BOOTSTRAP_AST Stage 0 compiler
    let (s1_out, s1_raw_opt) = match invoke_selfhost_compiler_default(
        &clean_entry,
        &pkg_roots_json,
        &extra_packs_json,
        &canon_pkg_roots,
        true,
        false,
        false,
        false,
    ) {
        Ok(SelfhostInvokeOutcome::Done { out_json, raw_ast }) => (out_json, raw_ast),
        Ok(SelfhostInvokeOutcome::PkgContainmentDenied(msg)) => {
            println!("{}", serde_json::json!({"ok": false, "code": "MOD004", "msg": msg}));
            return ExitCode::from(1);
        }
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "BOOT_STAGE1", "msg": e}));
            return ExitCode::from(1);
        }
    };
    if let Err((code, msg)) = check_loaded_files_pkg_containment(&s1_out, &pkg_checker) {
        println!("{}", serde_json::json!({"ok": false, "code": code, "msg": msg}));
        return ExitCode::from(1);
    }
    if s1_out.get("ok").and_then(|v| v.as_bool()) != Some(true) {
        let diags = parse_selfhost_diags(&s1_out, &clean_entry, &pkg_checker);
        println!("{}", serde_json::json!({"ok": false, "code": "BOOT_STAGE1", "diagnostics": diags}));
        return ExitCode::from(1);
    }
    let Some(s1_raw) = s1_raw_opt else {
        println!("{}", serde_json::json!({"ok": false, "code": "BOOT_STAGE1", "msg": "Stage 1 compiler did not emit AST JSON"}));
        return ExitCode::from(1);
    };
    let mut tokens = s1_out.get("token_count").and_then(|v| v.as_u64()).unwrap_or(0);
    let (s1_ast, s1_canon_json) = match canonicalize_bootstrap_ast(&s1_raw, &base_prefix) {
        Ok(x) => x,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "BOOT_PATH", "msg": e}));
            return ExitCode::from(1);
        }
    };
    let stage1_prog = match bootstrap_ast_to_program(s1_ast) {
        Ok(p) => p,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "BOOT_STAGE1", "msg": e}));
            return ExitCode::from(1);
        }
    };

    // Stage 2: compile entry_file with Stage 1 AST compiler (in Rust VM to execute freshly compiled Stage 1)
    let (s2_out, s2_raw_opt) = match invoke_selfhost_compiler_vm(
        &stage1_prog,
        &clean_entry,
        &pkg_roots_json,
        &extra_packs_json,
        &canon_pkg_roots,
        true,
        false,
        false,
        false,
    ) {
        Ok(SelfhostInvokeOutcome::Done { out_json, raw_ast }) => (out_json, raw_ast),
        Ok(SelfhostInvokeOutcome::PkgContainmentDenied(msg)) => {
            println!("{}", serde_json::json!({"ok": false, "code": "MOD004", "msg": msg}));
            return ExitCode::from(1);
        }
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "BOOT_STAGE2", "msg": e}));
            return ExitCode::from(1);
        }
    };
    if let Err((code, msg)) = check_loaded_files_pkg_containment(&s2_out, &pkg_checker) {
        println!("{}", serde_json::json!({"ok": false, "code": code, "msg": msg}));
        return ExitCode::from(1);
    }
    if s2_out.get("ok").and_then(|v| v.as_bool()) != Some(true) {
        let diags = parse_selfhost_diags(&s2_out, &clean_entry, &pkg_checker);
        println!("{}", serde_json::json!({"ok": false, "code": "BOOT_STAGE2", "diagnostics": diags}));
        return ExitCode::from(1);
    }
    let Some(s2_raw) = s2_raw_opt else {
        println!("{}", serde_json::json!({"ok": false, "code": "BOOT_STAGE2", "msg": "Stage 2 compiler did not emit AST JSON"}));
        return ExitCode::from(1);
    };
    tokens = s2_out.get("token_count").and_then(|v| v.as_u64()).unwrap_or(tokens);
    let (s2_ast, s2_canon_json) = match canonicalize_bootstrap_ast(&s2_raw, &base_prefix) {
        Ok(x) => x,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "BOOT_PATH", "msg": e}));
            return ExitCode::from(1);
        }
    };

    // Fast path: Stage 1 == Stage 2 (2-stage fixed point).
    // Evolution path: if Stage 1 != Stage 2 (compiler AST emission changed), automatically
    // run Stage 3 with Stage 2 compiler and verify Stage 2 == Stage 3 fixed point.
    let (final_ast, final_canon_json, final_prog, stages) =
        if s1_raw == s2_raw && s1_canon_json == s2_canon_json {
            (s2_ast, s2_canon_json, stage1_prog, 2usize)
        } else {
            let stage2_prog = match bootstrap_ast_to_program(s2_ast) {
                Ok(p) => p,
                Err(e) => {
                    println!("{}", serde_json::json!({"ok": false, "code": "BOOT_STAGE2", "msg": e}));
                    return ExitCode::from(1);
                }
            };
            let (s3_out, s3_raw_opt) = match invoke_selfhost_compiler_vm(
                &stage2_prog,
                &clean_entry,
                &pkg_roots_json,
                &extra_packs_json,
                &canon_pkg_roots,
                true,
                false,
                false,
                false,
            ) {
                Ok(SelfhostInvokeOutcome::Done { out_json, raw_ast }) => (out_json, raw_ast),
                Ok(SelfhostInvokeOutcome::PkgContainmentDenied(msg)) => {
                    println!("{}", serde_json::json!({"ok": false, "code": "MOD004", "msg": msg}));
                    return ExitCode::from(1);
                }
                Err(e) => {
                    println!("{}", serde_json::json!({"ok": false, "code": "BOOT_STAGE3", "msg": e}));
                    return ExitCode::from(1);
                }
            };
            if let Err((code, msg)) = check_loaded_files_pkg_containment(&s3_out, &pkg_checker) {
                println!("{}", serde_json::json!({"ok": false, "code": code, "msg": msg}));
                return ExitCode::from(1);
            }
            if s3_out.get("ok").and_then(|v| v.as_bool()) != Some(true) {
                let diags = parse_selfhost_diags(&s3_out, &clean_entry, &pkg_checker);
                println!("{}", serde_json::json!({"ok": false, "code": "BOOT_STAGE3", "diagnostics": diags}));
                return ExitCode::from(1);
            }
            let Some(s3_raw) = s3_raw_opt else {
                println!("{}", serde_json::json!({"ok": false, "code": "BOOT_STAGE3", "msg": "Stage 3 compiler did not emit AST JSON"}));
                return ExitCode::from(1);
            };
            tokens = s3_out.get("token_count").and_then(|v| v.as_u64()).unwrap_or(tokens);
            let (s3_ast, s3_canon_json) = match canonicalize_bootstrap_ast(&s3_raw, &base_prefix) {
                Ok(x) => x,
                Err(e) => {
                    println!("{}", serde_json::json!({"ok": false, "code": "BOOT_PATH", "msg": e}));
                    return ExitCode::from(1);
                }
            };
            if s2_raw != s3_raw || s2_canon_json != s3_canon_json {
                println!(
                    "{}",
                    serde_json::json!({
                        "ok": false,
                        "code": "BOOT_FIXED_POINT",
                        "fixed_point": false,
                        "stages": 3,
                        "stage1_sha256": sha256_hex(s1_canon_json.as_bytes()),
                        "stage2_sha256": sha256_hex(s2_canon_json.as_bytes()),
                        "stage3_sha256": sha256_hex(s3_canon_json.as_bytes()),
                        "msg": "Stage 2 and Stage 3 bootstrap AST outputs diverged (fixed point failed)"
                    })
                );
                return ExitCode::from(1);
            }
            (s3_ast, s3_canon_json, stage2_prog, 3usize)
        };

    // Emit deterministic pure C99 snapshot using the converged selfhost compiler
    let c_out = match invoke_selfhost_compiler_vm(
        &final_prog,
        &clean_entry,
        &pkg_roots_json,
        &extra_packs_json,
        &canon_pkg_roots,
        false,
        false,
        true,
        false,
    ) {
        Ok(SelfhostInvokeOutcome::Done { out_json, .. }) => out_json,
        Ok(SelfhostInvokeOutcome::PkgContainmentDenied(msg)) => {
            println!("{}", serde_json::json!({"ok": false, "code": "MOD004", "msg": msg}));
            return ExitCode::from(1);
        }
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "BOOT_EMIT_C", "msg": e}));
            return ExitCode::from(1);
        }
    };
    if let Err((code, msg)) = check_loaded_files_pkg_containment(&c_out, &pkg_checker) {
        println!("{}", serde_json::json!({"ok": false, "code": code, "msg": msg}));
        return ExitCode::from(1);
    }
    if c_out.get("ok").and_then(|v| v.as_bool()) != Some(true) {
        let diags = parse_selfhost_diags(&c_out, &clean_entry, &pkg_checker);
        println!("{}", serde_json::json!({"ok": false, "code": "BOOT_EMIT_C", "diagnostics": diags}));
        return ExitCode::from(1);
    }
    let Some(c_source_raw) = c_out.get("c_source").and_then(|v| v.as_str()) else {
        println!("{}", serde_json::json!({"ok": false, "code": "BOOT_EMIT_C", "msg": "converged selfhost compiler did not emit C99 source"}));
        return ExitCode::from(1);
    };
    let canonical_c = c_source_raw.replace("\r\n", "\n");
    if !base_prefix.is_empty() {
        let norm_base = strip_win_verbatim_prefix(&base_prefix);
        let norm_c = canonical_c.replace("\\\\", "/").replace('\\', "/");
        let leaked = if cfg!(windows) {
            norm_c.to_lowercase().contains(&norm_base.to_lowercase())
        } else {
            norm_c.contains(&norm_base)
        };
        if leaked {
            println!("{}", serde_json::json!({"ok": false, "code": "BOOT_PATH", "msg": "generated bootstrap C source unexpectedly contains host path prefix"}));
            return ExitCode::from(1);
        }
    }
    let c_sha256 = sha256_hex(canonical_c.as_bytes());
    let mut c_gz = GzBuilder::new()
        .mtime(0)
        .write(Vec::new(), Compression::default());
    if let Err(e) = c_gz.write_all(canonical_c.as_bytes()) {
        println!("{}", serde_json::json!({"ok": false, "code": "BOOT_IO", "msg": format!("gzip compression failed for bootstrap C: {}", e)}));
        return ExitCode::from(1);
    }
    let c_gz_bytes = match c_gz.finish() {
        Ok(b) => b,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "BOOT_IO", "msg": format!("gzip finalize failed for bootstrap C: {}", e)}));
            return ExitCode::from(1);
        }
    };
    let c_out_path = derive_bootstrap_c_gz_path(&out_path);

    let ast_sha256 = sha256_hex(final_canon_json.as_bytes());
    let mut gz = GzBuilder::new()
        .mtime(0)
        .write(Vec::new(), Compression::default());
    if let Err(e) = gz.write_all(final_canon_json.as_bytes()) {
        println!("{}", serde_json::json!({"ok": false, "code": "BOOT_IO", "msg": format!("gzip compression failed: {}", e)}));
        return ExitCode::from(1);
    }
    let gz_bytes = match gz.finish() {
        Ok(b) => b,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "BOOT_IO", "msg": format!("gzip finalize failed: {}", e)}));
            return ExitCode::from(1);
        }
    };

    if let Err(e) = atomic_write_file(&out_path, &gz_bytes, "dado_boot", false) {
        println!("{}", serde_json::json!({"ok": false, "code": "BOOT_IO", "msg": e}));
        return ExitCode::from(1);
    }
    if let Err(e) = atomic_write_file(&c_out_path, &c_gz_bytes, "dado_boot_c", false) {
        println!("{}", serde_json::json!({"ok": false, "code": "BOOT_IO", "msg": e}));
        return ExitCode::from(1);
    }

    println!(
        "{}",
        serde_json::json!({
            "ok": true,
            "op": "bootstrap",
            "stages": stages,
            "fixed_point": true,
            "entry": final_ast.entry,
            "modules": final_ast.modules.len(),
            "tokens": tokens,
            "ast_bytes": final_canon_json.len(),
            "ast_sha256": ast_sha256,
            "gz_bytes": gz_bytes.len(),
            "c_gz_bytes": c_gz_bytes.len(),
            "c_sha256": c_sha256,
            "output": out_path.display().to_string(),
            "c_output": c_out_path.display().to_string()
        })
    );
    ExitCode::SUCCESS
}

fn cmd_init(rest: &[String]) -> ExitCode {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let manifest_path = cwd.join("dado.toml");
    if manifest_path.exists() {
        println!("{}", serde_json::json!({"ok": false, "code": "PRJ_EXISTS", "msg": "dado.toml already exists in current directory"}));
        return ExitCode::from(1);
    }
    let name = rest.first().cloned().unwrap_or_else(|| {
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
        extern_cfg: ExternBuildConfig::default(),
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
        println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": "usage: dado add <path> [--name <alias>] [--sidecar] [--timeout-ms <ms>] [--entry <file>] [--arg <val>...]"}));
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
        project: ProjectMeta { name, entry: None },
        packages: BTreeMap::new(),
        capabilities: BTreeMap::new(),
        extern_cfg: ExternBuildConfig::default(),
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
    if rest.len() > 1 {
        println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": format!("unknown flag '{}' for dado check", rest[1])}));
        return ExitCode::from(2);
    }
    let checked = match check_via_selfhost(Path::new(&rest[0])) {
        Ok(x) => x,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "PRJ_ERR", "msg": e}));
            return ExitCode::from(1);
        }
    };
    let ok = checked.diags.is_empty();
    let resp = serde_json::json!({
        "ok": ok,
        "frontend": "selfhost",
        "caps": checked.effective_caps,
        "repairs": compact_repairs(&checked.repairs),
        "diagnostics": checked.diags
    });
    println!("{}", resp);
    if ok { ExitCode::SUCCESS } else { ExitCode::from(1) }
}

fn cmd_fix(rest: &[String]) -> ExitCode {
    if rest.is_empty() {
        println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": "usage: dado fix <file.dado>"}));
        return ExitCode::from(2);
    }
    if rest.len() > 1 {
        println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": format!("unknown flag '{}' for dado fix", rest[1])}));
        return ExitCode::from(2);
    }

    let loaded = match load_ctx_and_prog_with_opts(Path::new(&rest[0]), true) {
        Ok(x) => x,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "PRJ_ERR", "msg": e}));
            return ExitCode::from(1);
        }
    };
    let ctx = loaded.ctx;
    let prog = loaded.prog;
    if !prog.diags.is_empty() {
        println!("{}", serde_json::json!({"ok": false, "diagnostics": prog.diags}));
        return ExitCode::from(1);
    }

    let fmt_map = loaded.formatted_modules.unwrap_or_default();
    let fmt_norm: BTreeMap<String, &String> = fmt_map
        .iter()
        .map(|(p, s)| (norm_path_cmp_key(&p.to_string_lossy()), s))
        .collect();

    let mut written = Vec::new();
    let mut skipped_pkg_files = Vec::new();
    for path in prog.modules.keys() {
        if ctx.is_package_module(path) {
            skipped_pkg_files.push(path.display().to_string());
            continue;
        }
        let formatted = fmt_map
            .get(path)
            .or_else(|| fmt_norm.get(&norm_path_cmp_key(&path.to_string_lossy())).copied());
        let Some(src) = formatted else {
            println!("{}", serde_json::json!({"ok": false, "code": "FIX_FMT", "msg": format!("selfhost formatter did not emit source for '{}'", path.display())}));
            return ExitCode::from(1);
        };
        if let Err(e) = std::fs::write(path, src) {
            println!("{}", serde_json::json!({"ok": false, "code": "FIX_IO", "msg": e.to_string()}));
            return ExitCode::from(1);
        }
        written.push(path.display().to_string());
    }
    let resp = serde_json::json!({
        "ok": true,
        "frontend": "selfhost",
        "fixed_files": written,
        "skipped_package_files": skipped_pkg_files,
        "repairs": compact_repairs(&prog.repairs)
    });
    println!("{}", resp);
    ExitCode::SUCCESS
}

fn cmd_map(rest: &[String]) -> ExitCode {
    let pos = match parse_ide_args(rest) {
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
    match run_selfhost_ide_query(Path::new(&pos[0]), "map", None) {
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
    }
}

fn cmd_def(rest: &[String]) -> ExitCode {
    let pos = match parse_ide_args(rest) {
        Ok(x) => x,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": e}));
            return ExitCode::from(2);
        }
    };
    if pos.len() < 2 {
        println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": "usage: dado def <file.dado> <symbol>"}));
        return ExitCode::from(2);
    }
    match run_selfhost_ide_query(Path::new(&pos[0]), "def", Some(&pos[1])) {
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
    }
}

fn cmd_refs(rest: &[String]) -> ExitCode {
    let pos = match parse_ide_args(rest) {
        Ok(x) => x,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": e}));
            return ExitCode::from(2);
        }
    };
    if pos.len() < 2 {
        println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": "usage: dado refs <file.dado> <symbol>"}));
        return ExitCode::from(2);
    }
    match run_selfhost_ide_query(Path::new(&pos[0]), "refs", Some(&pos[1])) {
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
    }
}

fn cmd_inspect(rest: &[String]) -> ExitCode {
    let pos = match parse_ide_args(rest) {
        Ok(x) => x,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": e}));
            return ExitCode::from(2);
        }
    };
    if pos.len() < 2 {
        println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": "usage: dado inspect <file.dado> <symbol>"}));
        return ExitCode::from(2);
    }
    match run_selfhost_ide_query(Path::new(&pos[0]), "inspect", Some(&pos[1])) {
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
    }
}

fn cmd_trace(rest: &[String]) -> ExitCode {
    if rest.is_empty() {
        println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": "usage: dado trace <file.dado> [--cell <name>] [--line <N>] [--watch a,b] [--max-steps <K>] [-- --arg val...]"}));
        return ExitCode::from(2);
    }
    let file = PathBuf::from(&rest[0]);
    let mut filter = TraceFilter::default();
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
        if a == "--cell" {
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
        } else if a == "--write-fix" || a.starts_with("--write-fix=") {
            println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": "'--write-fix' has been removed; use 'dado fix' to write formatted files to disk"}));
            return ExitCode::from(2);
        } else if a == "--frontend" || a.starts_with("--frontend=") {
            println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": "'--frontend' has been removed in v0.6.0 (Dado uses the unified self-hosted frontend)"}));
            return ExitCode::from(2);
        } else {
            tool_args.push(a.clone());
        }
        i += 1;
    }

    let loaded = match load_ctx_and_prog(&file) {
        Ok(x) => x,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "PRJ_ERR", "msg": e}));
            return ExitCode::from(1);
        }
    };
    let ctx = loaded.ctx;
    let prog = loaded.prog;
    if !prog.diags.is_empty() {
        println!("{}", serde_json::json!({"ok": false, "diagnostics": prog.diags}));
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
            let mut passthrough = false;
            for a in &rest[1..] {
                if passthrough {
                    pos.push(a.clone());
                } else if a == "--" {
                    passthrough = true;
                } else if a == "--apply" {
                    apply = true;
                } else if a == "--dry-run" {
                    apply = false;
                } else if a.starts_with("--") {
                    println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": format!("unknown flag '{}' for dado refactor rename", a)}));
                    return ExitCode::from(2);
                } else {
                    pos.push(a.clone());
                }
            }
            if pos.len() != 3 {
                println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": "usage: dado refactor rename <file.dado> <old> <new> [--apply]"}));
                return ExitCode::from(2);
            }
            let ide_req = serde_json::json!({
                "action": "rename",
                "from": pos[1],
                "to": pos[2],
                "apply": apply
            });
            match run_selfhost_ide_request(Path::new(&pos[0]), &ide_req) {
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
            }
        }
        "swap" => {
            let mut pos = Vec::new();
            let mut apply = false;
            let mut use_path: Option<String> = None;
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
                } else if a.starts_with("--") {
                    println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": format!("unknown flag '{}' for dado refactor swap", a)}));
                    return ExitCode::from(2);
                } else {
                    pos.push(a.clone());
                }
                i += 1;
            }
            if pos.len() != 4 {
                println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": "usage: dado refactor swap <file.dado> <wire> <old_cell> <new_cell> [--use-path <p>] [--apply]"}));
                return ExitCode::from(2);
            }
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
            match run_selfhost_ide_request(Path::new(&pos[0]), &ide_req) {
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
            }
        }
        other => {
            println!("{}", serde_json::json!({"ok": false, "code": "CLI_ARG", "msg": format!("unknown refactor op '{}'; expected 'rename' or 'swap'", other)}));
            ExitCode::from(2)
        }
    }
}

fn resolve_json_arg(raw: &str) -> Result<String, String> {
    if raw == "@-" {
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

    let loaded = match load_ctx_and_prog(file) {
        Ok(x) => x,
        Err(e) => {
            println!("{}", serde_json::json!({"ok": false, "code": "PRJ_ERR", "msg": e}));
            return ExitCode::from(1);
        }
    };
    let ctx = loaded.ctx;
    let prog = loaded.prog;
    if !prog.diags.is_empty() {
        println!("{}", serde_json::json!({"ok": false, "diagnostics": prog.diags}));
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
    let ctx =
        ProjectContext::discover_from_dir(&cwd).unwrap_or_else(|_| ProjectContext::empty(cwd));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_strip_win_verbatim_prefix_preserves_unc() {
        assert_eq!(
            strip_win_verbatim_prefix(r"\\?\UNC\server\share\proj\main.dado"),
            "//server/share/proj/main.dado"
        );
        assert_eq!(
            strip_win_verbatim_prefix("//?/unc/Srv/Share/a.dado"),
            "//Srv/Share/a.dado"
        );
        assert_eq!(
            strip_win_verbatim_prefix(r"\\?\C:\proj\main.dado"),
            "C:/proj/main.dado"
        );
        assert_eq!(
            strip_win_verbatim_prefix(r"C:\foo\bar.dado"),
            "C:/foo/bar.dado"
        );
    }

    #[test]
    fn test_strip_base_prefix_non_ascii_and_unc_and_dotdot() {
        // Non-ASCII character 'İ' (U+0130, 2 UTF-8 bytes) expands to 3 bytes under to_lowercase();
        // char-wise matching must never panic on UTF-8 slice boundaries.
        assert_eq!(
            strip_base_prefix("C:/\u{0130}stanbul/selfhost/main.dado", "C:/\u{0130}stanbul/").unwrap(),
            "selfhost/main.dado"
        );
        assert_eq!(
            strip_base_prefix("C:/\u{4e2d}\u{6587}/selfhost/main.dado", "C:/\u{4e2d}\u{6587}/").unwrap(),
            "selfhost/main.dado"
        );
        // UNC verbatim path relativized against UNC base prefix
        assert_eq!(
            strip_base_prefix(
                r"\\?\UNC\server\share\repo\selfhost\main.dado",
                "//server/share/repo/"
            )
            .unwrap(),
            "selfhost/main.dado"
        );
        // Unstripped UNC path must be rejected (starts with '//')
        assert!(strip_base_prefix(r"\\?\UNC\other\share\main.dado", "//server/share/").is_err());
        // Path traversal '..' segment must be rejected
        assert!(strip_base_prefix("selfhost/../escape.dado", "").is_err());
        assert!(strip_base_prefix("C:/repo/../secret.dado", "C:/repo/").is_err());
    }

    #[test]
    fn test_canonicalize_bootstrap_ast_rejects_bad_uses() {
        let base_mod = |use_path: &str| {
            serde_json::json!({
                "entry": "C:/repo/selfhost/main.dado",
                "modules": {
                    "C:/repo/selfhost/main.dado": {
                        "file": "C:/repo/selfhost/main.dado",
                        "uses": [{
                            "path": use_path,
                            "names": ["x"],
                            "span": { "offset": 0, "len": 1, "line": 1, "col": 1 }
                        }],
                        "types": [],
                        "fns": [],
                        "cells": [],
                        "wires": []
                    }
                }
            })
            .to_string()
        };
        assert!(canonicalize_bootstrap_ast(&base_mod("./cells/io.dado"), "C:/repo/").is_ok());
        assert!(canonicalize_bootstrap_ast(&base_mod("@pkg/lib.dado"), "C:/repo/").is_err());
        assert!(canonicalize_bootstrap_ast(&base_mod("/etc/passwd"), "C:/repo/").is_err());
        assert!(canonicalize_bootstrap_ast(&base_mod("C:/abs/a.dado"), "C:/repo/").is_err());
        assert!(canonicalize_bootstrap_ast(&base_mod("../../escape.dado"), "C:/repo/").is_err());
    }

    #[test]
    fn test_selfhost_sandbox_denies_fs_bytes_with_cap001_and_allows_pure_bytes() {
        let mut sandbox = SelfhostSandboxHost::new_pkg_checker(&BTreeMap::new());

        let r_read = sandbox
            .invoke(
                "fs",
                "read_bytes",
                &BTreeMap::from([("path".into(), Value::path("secret.bin"))]),
            )
            .unwrap_err();
        assert_eq!(r_read.0, "CAP001");

        let r_write = sandbox
            .invoke(
                "fs",
                "write_bytes",
                &BTreeMap::from([
                    ("path".into(), Value::path("out.bin")),
                    ("data".into(), Value::bytes(vec![1, 2, 3])),
                ]),
            )
            .unwrap_err();
        assert_eq!(r_write.0, "CAP001");

        let r_read_slice = sandbox
            .invoke_slice("fs", "read_bytes", &[("path", Value::path("secret.bin"))])
            .unwrap_err();
        assert_eq!(r_read_slice.0, "CAP001");

        let r_write_op = sandbox
            .invoke_op(
                10,
                "fs",
                "write_bytes",
                &[("path", Value::path("out.bin")), ("data", Value::bytes(vec![1]))],
            )
            .unwrap_err();
        assert_eq!(r_write_op.0, "CAP001");

        // Pure bytes.* pack is permitted in sandbox
        let b = sandbox
            .invoke_slice("bytes", "from_str", &[("text", Value::str("hi"))])
            .unwrap();
        let hex = sandbox
            .invoke_slice("bytes", "to_hex", &[("data", b)])
            .unwrap();
        assert_eq!(hex, Value::str("6869"));

        // @extern calls are strictly denied in SelfhostSandboxHost with CAP001
        let r_ext = sandbox
            .invoke_extern("c", "dado_win_open", "ui.window", &[])
            .unwrap_err();
        assert_eq!(r_ext.0, "CAP001");
    }

    #[test]
    fn test_pch_cache_key_and_atomic_publish() {
        let cc_a = CCompilerInfo {
            path: "clang".to_string(),
            is_clang: true,
            is_msvc_target: false,
            version_banner: "clang version 23.1.4\nTarget: x86_64-w64-windows-gnu".to_string(),
        };
        let cc_b = CCompilerInfo {
            version_banner: "clang version 22.0.0\nTarget: x86_64-w64-windows-gnu".to_string(),
            ..cc_a.clone()
        };
        let base_flags: Vec<String> = NATIVE_CC_BASE_FLAGS.iter().map(|s| (*s).to_string()).collect();
        let mut ext_flags = base_flags.clone();
        ext_flags.push("-DDADO_ENABLE_EXTERN=1".to_string());

        let k1 = compute_pch_cache_key(&cc_a, &base_flags);
        let k2 = compute_pch_cache_key(&cc_a, &base_flags);
        let k_ext = compute_pch_cache_key(&cc_a, &ext_flags);
        let k_ver = compute_pch_cache_key(&cc_b, &base_flags);
        assert_eq!(k1, k2);
        assert_eq!(k1.len(), 32);
        assert_ne!(k1, k_ext, "DADO_ENABLE_EXTERN must produce distinct PCH key");
        assert_ne!(k1, k_ver, "compiler version change must produce distinct PCH key");

        let dir = create_exclusive_temp_dir("dado_pch_ut").unwrap();
        let _guard = TempDirGuard(dir.clone());
        let final_p = dir.join("rt.pch");
        let tmp1 = dir.join("rt_1.pch.tmp");
        let tmp2 = dir.join("rt_2.pch.tmp");
        std::fs::write(&tmp1, b"first-payload").unwrap();
        std::fs::write(&tmp2, b"second-payload").unwrap();

        assert!(atomic_publish_no_replace(&tmp1, &final_p));
        assert!(!tmp1.exists());
        assert_eq!(std::fs::read(&final_p).unwrap(), b"first-payload");

        // Second concurrent publisher must NOT overwrite existing target and must clean up tmp2
        assert!(atomic_publish_no_replace(&tmp2, &final_p));
        assert!(!tmp2.exists());
        assert_eq!(std::fs::read(&final_p).unwrap(), b"first-payload");
    }
}
