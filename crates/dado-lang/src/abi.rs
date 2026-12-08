use crate::value::Value;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Universal side-effect classification declared by every capability pack operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EffectTag {
    Pure,
    Read,
    Write,
    Destructive,
    Net,
    Exec,
}

impl EffectTag {
    pub fn is_mutating(&self) -> bool {
        matches!(
            self,
            EffectTag::Write | EffectTag::Destructive | EffectTag::Net | EffectTag::Exec
        )
    }
}

/// Metadata for a single operation registered by a Capability Pack (built-in runtime or dynamic sidecar).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpSpec {
    pub pack: String,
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
}

impl OpSpec {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        pack: &str,
        op: &str,
        cap: Option<&str>,
        effect: EffectTag,
        params: &[&str],
        optional_params: &[&str],
        pipe_param: Option<&str>,
        fallible: bool,
        sig_doc: &str,
    ) -> Self {
        Self {
            pack: pack.to_string(),
            op: op.to_string(),
            cap: cap.map(|s| s.to_string()),
            effect,
            params: params.iter().map(|s| (*s).to_string()).collect(),
            optional_params: optional_params.iter().map(|s| (*s).to_string()).collect(),
            pipe_param: pipe_param.map(|s| s.to_string()),
            fallible,
            sig_doc: sig_doc.to_string(),
        }
    }
}

/// Static/dynamic registry metadata passed into `dado-lang`'s checker/VM so the pure language core
/// has zero hardcoded knowledge of `fs`, `txt`, `data`, `exec`, or dynamic sidecar packs.
pub trait CapabilityRegistry {
    fn packs(&self) -> &[String];
    fn ops(&self) -> &[OpSpec];

    fn lookup_op(&self, pack: &str, op: &str) -> Option<&OpSpec> {
        self.ops().iter().find(|s| s.pack == pack && s.op == op)
    }

    fn lookup_op_id(&self, pack: &str, op: &str) -> Option<(usize, &OpSpec)> {
        self.ops()
            .iter()
            .enumerate()
            .find(|(_, s)| s.pack == pack && s.op == op)
    }

    fn lookup_synonym(&self, _pack: &str, _op: &str) -> Option<(String, String)> {
        None
    }

    fn cap_satisfies(&self, declared: &str, required: &str) -> bool {
        declared == required
            || required
                .strip_prefix(declared)
                .map(|rest| rest.starts_with('.'))
                .unwrap_or(false)
    }

    fn cap_is_mutating(&self, cap: &str) -> bool {
        self.ops()
            .iter()
            .filter(|op| {
                op.cap
                    .as_deref()
                    .map(|c| self.cap_satisfies(cap, c) || c == cap)
                    .unwrap_or(false)
            })
            .any(|op| op.effect.is_mutating())
    }
}

/// Composes a base registry (e.g., `StdRegistry`) with dynamically loaded external capability packs.
pub struct CompositeRegistry {
    base: Box<dyn CapabilityRegistry>,
    packs: Vec<String>,
    ops: Vec<OpSpec>,
}

impl CompositeRegistry {
    pub fn new(base: Box<dyn CapabilityRegistry>) -> Self {
        let packs = base.packs().to_vec();
        let ops = base.ops().to_vec();
        Self { base, packs, ops }
    }

    pub fn add_pack(&mut self, pack: String, ops: Vec<OpSpec>) -> Result<(), String> {
        if self.packs.iter().any(|p| p == &pack) {
            return Err(format!("capability pack '{}' is already registered", pack));
        }
        self.packs.push(pack);
        self.ops.extend(ops);
        Ok(())
    }
}

impl CapabilityRegistry for CompositeRegistry {
    fn packs(&self) -> &[String] {
        &self.packs
    }

    fn ops(&self) -> &[OpSpec] {
        &self.ops
    }

    fn lookup_synonym(&self, pack: &str, op: &str) -> Option<(String, String)> {
        self.base.lookup_synonym(pack, op)
    }

    fn cap_is_mutating(&self, cap: &str) -> bool {
        let in_base = self
            .base
            .packs()
            .iter()
            .any(|p| self.cap_satisfies(p, cap) || cap == p);
        if in_base {
            return self.base.cap_is_mutating(cap);
        }
        self.ops()
            .iter()
            .filter(|op| {
                op.cap
                    .as_deref()
                    .map(|c| self.cap_satisfies(cap, c) || c == cap)
                    .unwrap_or(false)
            })
            .any(|op| op.effect.is_mutating())
    }
}

/// Runtime capability execution ABI implemented by runtime hosts (built-in primitives, mocks, sidecars).
pub trait CapabilityHost {
    fn registry(&self) -> &dyn CapabilityRegistry;
    fn committed_ops(&self) -> usize;
    fn invoke(
        &mut self,
        pack: &str,
        op: &str,
        args: &BTreeMap<String, Value>,
    ) -> Result<Value, (String, String)>;

    /// Zero-BTreeMap fast dispatch path for hot pure/runtime operations.
    fn invoke_slice(
        &mut self,
        pack: &str,
        op: &str,
        args: &[(&str, Value)],
    ) -> Result<Value, (String, String)> {
        let mut map = BTreeMap::new();
        for (k, v) in args {
            map.insert((*k).to_string(), v.clone());
        }
        self.invoke(pack, op, &map)
    }

    /// Integer op-id fast dispatch path (avoids string matching on hot capability ops).
    fn invoke_op(
        &mut self,
        _op_id: usize,
        pack: &str,
        op: &str,
        args: &[(&str, Value)],
    ) -> Result<Value, (String, String)> {
        self.invoke_slice(pack, op, args)
    }

    /// Controlled `@extern` host bridge dispatch (default VM returns hard error `EXT001`).
    fn invoke_extern(
        &mut self,
        abi: &str,
        symbol: &str,
        cap: &str,
        _args: &[(&str, Value)],
    ) -> Result<Value, (String, String)> {
        Err((
            "EXT001".into(),
            format!(
                "extern symbol '{}' (abi: '{}', cap: '{}') requires native compilation ('dado build --native') or 'dado test --mock-cap'",
                symbol, abi, cap
            ),
        ))
    }
}

/// Zero-overhead optional runtime tracing hook consumed by `dado trace` (time-travel debugger).
pub trait TraceHook {
    fn is_active(&self) -> bool {
        false
    }
    fn on_cell_enter(&mut self, _cell: &str, _inputs: &BTreeMap<String, Value>) {}
    fn on_cell_exit(&mut self, _cell: &str, _output: &Value) {}
    fn on_let(&mut self, _cell: &str, _line: usize, _var: &str, _val: &Value) {}
    fn on_pipe(&mut self, _cell: &str, _line: usize, _stage: &str, _val: &Value) {}
    fn on_stmt_line(&mut self, _cell: &str, _line: usize, _env: &BTreeMap<String, Value>) {}
}

pub struct NoopTraceHook;
impl TraceHook for NoopTraceHook {}
