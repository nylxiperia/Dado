use crate::runtime::host::{RunMode, RuntimeHost, RuntimeRegistry, builtin_packs};
use dado_lang::abi::{CapabilityHost, CapabilityRegistry, CompositeRegistry, EffectTag, OpSpec};
use dado_lang::value::Value;
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const MAX_MANIFEST_BYTES: usize = 1024 * 1024;
const MAX_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
const MANIFEST_TIMEOUT_MS: u64 = 5_000;
pub const DEFAULT_INVOKE_TIMEOUT_MS: u64 = 30_000;
pub const MIN_INVOKE_TIMEOUT_MS: u64 = 1_000;
pub const MAX_INVOKE_TIMEOUT_MS: u64 = 600_000;

const RESERVED_KEYWORDS: &[&str] = &[
    "type", "fn", "in", "use", "let", "mut", "if", "else",
    "match", "for", "while", "break", "continue", "ret", "err", "true", "false", "none",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SidecarOpManifest {
    pub op: String,
    #[serde(default)]
    pub cap: Option<String>,
    pub effect: EffectTag,
    #[serde(default)]
    pub params: Vec<String>,
    #[serde(default)]
    pub optional_params: Vec<String>,
    #[serde(default)]
    pub pipe_param: Option<String>,
    #[serde(default)]
    pub fallible: bool,
    #[serde(default)]
    pub sig_doc: String,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SidecarManifest {
    pub pack: String,
    pub ops: Vec<SidecarOpManifest>,
}

#[derive(Debug, Clone)]
pub struct SidecarConfig {
    pub alias: String,
    pub bin: PathBuf,
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
    pub timeout_ms: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct LoadedSidecar {
    pub config: SidecarConfig,
    pub manifest: SidecarManifest,
    pub op_specs: Vec<OpSpec>,
}

fn is_valid_ident(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_lowercase() || first == '_') {
        return false;
    }
    chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        && !RESERVED_KEYWORDS.contains(&s)
}

/// Validates sidecar manifest for safety: no builtin shadowing, no cross-pack cap hijacking,
/// non-pure ops must declare a capability under their own pack namespace, bounded timeouts.
pub fn validate_sidecar_manifest(
    manifest: &SidecarManifest,
    expected_pack: Option<&str>,
) -> Result<Vec<OpSpec>, String> {
    if !is_valid_ident(&manifest.pack) {
        return Err(format!("invalid sidecar pack identifier '{}'", manifest.pack));
    }
    if let Some(exp) = expected_pack {
        if manifest.pack != exp {
            return Err(format!(
                "sidecar manifest pack '{}' does not match declared alias '{}'",
                manifest.pack, exp
            ));
        }
    }
    if builtin_packs().iter().any(|p| p == &manifest.pack) {
        return Err(format!(
            "sidecar pack '{}' cannot shadow builtin runtime pack",
            manifest.pack
        ));
    }
    if manifest.ops.is_empty() {
        return Err(format!("sidecar pack '{}' declared zero operations", manifest.pack));
    }

    let mut seen_ops = BTreeSet::new();
    let mut specs = Vec::with_capacity(manifest.ops.len());
    for op in &manifest.ops {
        if !is_valid_ident(&op.op) {
            return Err(format!("invalid op identifier '{}.{}'", manifest.pack, op.op));
        }
        if !seen_ops.insert(op.op.clone()) {
            return Err(format!("duplicate op '{}.{}' in sidecar manifest", manifest.pack, op.op));
        }
        let mut seen_params = BTreeSet::new();
        for p in op.params.iter().chain(op.optional_params.iter()) {
            if !is_valid_ident(p) {
                return Err(format!("invalid parameter name '{}' in '{}.{}'", p, manifest.pack, op.op));
            }
            if !seen_params.insert(p.clone()) {
                return Err(format!("duplicate parameter '{}' in '{}.{}'", p, manifest.pack, op.op));
            }
        }
        if let Some(pp) = &op.pipe_param {
            if !op.params.iter().any(|p| p == pp) && !op.optional_params.iter().any(|p| p == pp) {
                return Err(format!(
                    "pipe_param '{}' of '{}.{}' is not in params/optional_params",
                    pp, manifest.pack, op.op
                ));
            }
        }
        if op.effect != EffectTag::Pure && op.cap.is_none() {
            return Err(format!(
                "non-pure sidecar op '{}.{}' (effect {:?}) must declare a capability",
                manifest.pack, op.op, op.effect
            ));
        }
        if let Some(cap) = &op.cap {
            let valid_ns = cap == &manifest.pack
                || cap
                    .strip_prefix(&manifest.pack)
                    .and_then(|rest| rest.strip_prefix('.'))
                    .map(|sub| !sub.is_empty() && sub.split('.').all(is_valid_ident))
                    .unwrap_or(false);
            if !valid_ns {
                return Err(format!(
                    "sidecar op '{}.{}' has invalid or foreign capability '{}' (must be '{}' or '{}.<ident>')",
                    manifest.pack, op.op, cap, manifest.pack, manifest.pack
                ));
            }
        }
        if let Some(ms) = op.timeout_ms {
            if ms < MIN_INVOKE_TIMEOUT_MS || ms > MAX_INVOKE_TIMEOUT_MS {
                return Err(format!(
                    "sidecar op '{}.{}' timeout_ms {} out of range ({}..={})",
                    manifest.pack, op.op, ms, MIN_INVOKE_TIMEOUT_MS, MAX_INVOKE_TIMEOUT_MS
                ));
            }
        }
        let sig_doc = if op.sig_doc.is_empty() {
            format!("{}.{}({})", manifest.pack, op.op, op.params.join(", "))
        } else {
            op.sig_doc.clone()
        };
        specs.push(OpSpec {
            pack: manifest.pack.clone(),
            op: op.op.clone(),
            cap: op.cap.clone(),
            effect: op.effect,
            params: op.params.clone(),
            optional_params: op.optional_params.clone(),
            pipe_param: op.pipe_param.clone(),
            fallible: op.fallible,
            sig_doc,
        });
    }
    Ok(specs)
}

pub fn probe_sidecar_manifest(
    bin: &Path,
    extra_args: &[String],
    cwd: Option<&Path>,
    expected_pack: Option<&str>,
) -> Result<(SidecarManifest, Vec<OpSpec>), String> {
    let mut cmd = Command::new(bin);
    cmd.args(extra_args)
        .arg("--dado-manifest")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to spawn sidecar '{}': {}", bin.display(), e))?;

    let mut stdout_pipe = child.stdout.take().ok_or_else(|| "sidecar stdout unavailable".to_string())?;
    let mut stderr_pipe = child.stderr.take();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let res = stdout_pipe
            .by_ref()
            .take((MAX_MANIFEST_BYTES + 1) as u64)
            .read_to_end(&mut buf)
            .map(|_| buf)
            .map_err(|e| e.to_string());
        let _ = tx.send(res);
    });
    let (etx, erx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut ebuf = Vec::new();
        if let Some(mut se) = stderr_pipe.take() {
            let _ = se.by_ref().take(64 * 1024).read_to_end(&mut ebuf);
            let _ = std::io::copy(&mut se, &mut std::io::sink());
        }
        let _ = etx.send(String::from_utf8_lossy(&ebuf).to_string());
    });

    let deadline = Instant::now() + Duration::from_millis(MANIFEST_TIMEOUT_MS);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    let err_s = erx.recv_timeout(Duration::from_millis(200)).unwrap_or_default();
                    return Err(format!(
                        "sidecar '{}' --dado-manifest exited with {:?}: {}",
                        bin.display(),
                        status.code(),
                        err_s.trim()
                    ));
                }
                break;
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!(
                        "sidecar '{}' timed out probing --dado-manifest ({}ms)",
                        bin.display(),
                        MANIFEST_TIMEOUT_MS
                    ));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => return Err(format!("failed waiting on sidecar: {}", e)),
        }
    }

    let raw = rx
        .recv_timeout(Duration::from_millis(500))
        .map_err(|_| "failed reading sidecar manifest output".to_string())??;
    if raw.len() > MAX_MANIFEST_BYTES {
        return Err(format!("sidecar manifest exceeded {} bytes", MAX_MANIFEST_BYTES));
    }
    let manifest: SidecarManifest =
        serde_json::from_slice(&raw).map_err(|e| format!("invalid sidecar manifest JSON: {}", e))?;
    let specs = validate_sidecar_manifest(&manifest, expected_pack)?;
    Ok((manifest, specs))
}

struct RunningSidecar {
    child: Child,
    stdin: ChildStdin,
    rx: mpsc::Receiver<Result<String, String>>,
    next_id: u64,
}

impl Drop for RunningSidecar {
    fn drop(&mut self) {
        #[cfg(windows)]
        {
            let pid = self.child.id().to_string();
            let _ = Command::new("taskkill")
                .args(["/F", "/T", "/PID", &pid])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct SidecarClient {
    config: SidecarConfig,
    op_timeouts: BTreeMap<String, u64>,
    proc: Option<RunningSidecar>,
}

impl SidecarClient {
    fn new(config: SidecarConfig, op_timeouts: BTreeMap<String, u64>) -> Self {
        Self { config, op_timeouts, proc: None }
    }

    fn effective_timeout_ms(&self, op: &str) -> u64 {
        self.config
            .timeout_ms
            .or_else(|| self.op_timeouts.get(op).copied())
            .unwrap_or(DEFAULT_INVOKE_TIMEOUT_MS)
            .clamp(MIN_INVOKE_TIMEOUT_MS, MAX_INVOKE_TIMEOUT_MS)
    }

    fn ensure_started(&mut self) -> Result<&mut RunningSidecar, String> {
        if self.proc.is_none() {
            let mut cmd = Command::new(&self.config.bin);
            cmd.args(&self.config.args)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null());
            if let Some(dir) = &self.config.cwd {
                cmd.current_dir(dir);
            }
            let mut child = cmd
                .spawn()
                .map_err(|e| format!("failed to start sidecar '{}': {}", self.config.alias, e))?;
            let stdin = child.stdin.take().ok_or_else(|| "sidecar stdin pipe unavailable".to_string())?;
            let stdout = child.stdout.take().ok_or_else(|| "sidecar stdout pipe unavailable".to_string())?;
            let (tx, rx) = mpsc::channel();
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stdout);
                loop {
                    let mut line = Vec::new();
                    let mut limited = (&mut reader).take((MAX_RESPONSE_BYTES + 1) as u64);
                    match limited.read_until(b'\n', &mut line) {
                        Ok(0) => break,
                        Ok(_) => {
                            if line.len() > MAX_RESPONSE_BYTES {
                                let _ = tx.send(Err(format!("sidecar response exceeded {} bytes", MAX_RESPONSE_BYTES)));
                                break;
                            }
                            match String::from_utf8(line) {
                                Ok(s) => if tx.send(Ok(s)).is_err() { break; },
                                Err(_) => { let _ = tx.send(Err("sidecar sent non-UTF8 response".into())); break; }
                            }
                        }
                        Err(e) => { let _ = tx.send(Err(e.to_string())); break; }
                    }
                }
            });
            self.proc = Some(RunningSidecar { child, stdin, rx, next_id: 1 });
        }
        Ok(self.proc.as_mut().unwrap())
    }

    fn invoke(&mut self, op: &str, args: &BTreeMap<String, Value>) -> Result<JsonValue, (String, String)> {
        let timeout_ms = self.effective_timeout_ms(op);
        let running = self.ensure_started().map_err(|e| ("sidecar_spawn_err".to_string(), e))?;
        let req_id = running.next_id;
        running.next_id += 1;
        let args_json: BTreeMap<String, JsonValue> = args.iter().map(|(k, v)| (k.clone(), v.to_json())).collect();
        let payload = serde_json::json!({ "id": req_id, "method": "invoke", "op": op, "args": args_json });
        let mut line = serde_json::to_string(&payload).map_err(|e| ("sidecar_ser_err".to_string(), e.to_string()))?;
        line.push('\n');
        if let Err(e) = running.stdin.write_all(line.as_bytes()).and_then(|_| running.stdin.flush()) {
            self.proc = None;
            return Err(("sidecar_io_err".to_string(), format!("write failed: {}", e)));
        }
        match running.rx.recv_timeout(Duration::from_millis(timeout_ms)) {
            Ok(Ok(resp_line)) => {
                let resp: JsonValue = serde_json::from_str(resp_line.trim()).map_err(|e| {
                    self.proc = None;
                    ("sidecar_proto_err".to_string(), format!("invalid JSON response: {}", e))
                })?;
                if resp.get("id").and_then(|v| v.as_u64()) != Some(req_id) {
                    self.proc = None;
                    return Err(("sidecar_proto_err".to_string(), "sidecar response id mismatch".to_string()));
                }
                Ok(resp)
            }
            Ok(Err(e)) => { self.proc = None; Err(("sidecar_io_err".to_string(), e)) }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                self.proc = None;
                Err(("sidecar_timeout".to_string(), format!("sidecar '{}' op '{}' exceeded {}ms", self.config.alias, op, timeout_ms)))
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                self.proc = None;
                Err(("sidecar_crash".to_string(), format!("sidecar '{}' exited unexpectedly", self.config.alias)))
            }
        }
    }
}

pub struct CompositeHost {
    pub rt_host: RuntimeHost,
    pub registry: CompositeRegistry,
    sidecars: BTreeMap<String, SidecarClient>,
}

impl CompositeHost {
    pub fn new(rt_host: RuntimeHost, loaded_sidecars: Vec<LoadedSidecar>) -> Result<Self, String> {
        let mut registry = CompositeRegistry::new(Box::new(RuntimeRegistry::new()));
        let mut sidecars = BTreeMap::new();
        for ls in loaded_sidecars {
            let mut op_timeouts = BTreeMap::new();
            for om in &ls.manifest.ops {
                if let Some(ms) = om.timeout_ms {
                    op_timeouts.insert(om.op.clone(), ms);
                }
            }
            registry.add_pack(ls.manifest.pack.clone(), ls.op_specs)?;
            sidecars.insert(ls.manifest.pack, SidecarClient::new(ls.config, op_timeouts));
        }
        Ok(Self { rt_host, registry, sidecars })
    }
}

impl CapabilityHost for CompositeHost {
    fn registry(&self) -> &dyn CapabilityRegistry {
        &self.registry
    }

    fn committed_ops(&self) -> usize {
        self.rt_host.committed_ops()
    }

    fn invoke(
        &mut self,
        pack: &str,
        op: &str,
        args: &BTreeMap<String, Value>,
    ) -> Result<Value, (String, String)> {
        if builtin_packs().iter().any(|p| p == pack) {
            return self.rt_host.invoke(pack, op, args);
        }

        let Some(spec) = self.registry.lookup_op(pack, op).cloned() else {
            return Err(("CAP_UNKNOWN".into(), format!("unknown capability op '{}.{}'", pack, op)));
        };

        let first_str_arg = args.values().find_map(|v| v.as_str()).unwrap_or("");
        let exact = format!("{}.{}:{}", pack, op, first_str_arg);
        let fallback = format!("{}.{}", pack, op);

        if self.rt_host.mode == RunMode::TestMock {
            if spec.effect.is_mutating() {
                *self.rt_host.ops_counts.entry(fallback.clone()).or_insert(0) += 1;
                self.rt_host.captured_ops.push(serde_json::json!({ "op": fallback, "args": Value::record(args.clone()).compact_summary() }));
            }
            if let Some(mock_val) = self.rt_host.mocks.take(&exact, &fallback) {
                let v = Value::from_json(&mock_val);
                return Ok(if spec.fallible { Value::Ok(Box::new(v)) } else { v });
            }
            if spec.effect.is_mutating() {
                let v = Value::record(BTreeMap::from([
                    ("mocked".into(), Value::Bool(true)),
                    ("op".into(), Value::from_string(fallback)),
                ]));
                return Ok(if spec.fallible { Value::Ok(Box::new(v)) } else { v });
            }
            let msg = format!("unmocked sidecar op '{}' in test mode; provide a fixture in --mock-cap", fallback);
            return if spec.fallible {
                Ok(Value::err_msg("test_unmocked", msg))
            } else {
                Err(("TEST_UNMOCKED".into(), msg))
            };
        }

        let client = self
            .sidecars
            .get_mut(pack)
            .ok_or_else(|| ("CAP_UNKNOWN".into(), format!("sidecar '{}' not loaded", pack)))?;

        match client.invoke(op, args) {
            Ok(resp) => {
                if resp.get("ok").and_then(|v| v.as_bool()) == Some(true) {
                    if spec.effect.is_mutating() {
                        self.rt_host.record_mutating_op(&fallback);
                    }
                    let val = Value::from_json(resp.get("value").unwrap_or(&JsonValue::Null));
                    Ok(if spec.fallible { Value::Ok(Box::new(val)) } else { val })
                } else {
                    let code = resp.get("code").and_then(|v| v.as_str()).unwrap_or("sidecar_err").to_string();
                    let detail = resp.get("detail").map(Value::from_json);
                    if spec.fallible {
                        Ok(Value::err(code, detail))
                    } else {
                        Err((code, detail.map(|d| d.to_json().to_string()).unwrap_or_else(|| "sidecar call failed".into())))
                    }
                }
            }
            Err((code, msg)) => {
                if spec.fallible {
                    Ok(Value::err_msg(code, msg))
                } else {
                    Err((code, msg))
                }
            }
        }
    }

    fn invoke_slice(
        &mut self,
        pack: &str,
        op: &str,
        args: &[(&str, Value)],
    ) -> Result<Value, (String, String)> {
        if self.sidecars.is_empty() || builtin_packs().iter().any(|p| p == pack) {
            return self.rt_host.invoke_slice(pack, op, args);
        }
        let mut map = BTreeMap::new();
        for (k, v) in args {
            map.insert((*k).to_string(), v.clone());
        }
        self.invoke(pack, op, &map)
    }

    fn invoke_op(
        &mut self,
        op_id: usize,
        pack: &str,
        op: &str,
        args: &[(&str, Value)],
    ) -> Result<Value, (String, String)> {
        if self.sidecars.is_empty() || op_id < crate::runtime::host::builtin_ops().len() {
            return self.rt_host.invoke_op(op_id, pack, op, args);
        }
        self.invoke_slice(pack, op, args)
    }

    fn invoke_extern(
        &mut self,
        abi: &str,
        symbol: &str,
        cap: &str,
        args: &[(&str, Value)],
    ) -> Result<Value, (String, String)> {
        self.rt_host.invoke_extern(abi, symbol, cap, args)
    }
}
