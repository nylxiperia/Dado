use crate::abi::{CapabilityHost, NoopTraceHook, TraceHook};
use crate::ast::{FieldSpec, TypeExpr};
use crate::bytecode::{BuiltinId, CompiledFieldSpec, CompiledProgram, EntryTarget, Op, PathSegDesc};
use crate::diag::FaultSnapshot;
use crate::loader::Program;
use crate::profile::{VmProfileReport, VmProfiler};
use crate::value::{
    ClosureData, RecordMap, Value, base64_encode, bytes_concat, bytes_pop_in_place,
    bytes_push_in_place, bytes_set_in_place, intern_str, resolve_type_cow, substitute_type_expr,
    validate_and_coerce_value, validate_value,
};
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::time::Instant;

const MAX_STEPS: usize = 20_000_000;
const MAX_CALL_DEPTH: usize = 100;

#[derive(Debug, Clone, Copy)]
enum RuntimeScope {
    Wire,
    Cell(u32),
    PureFn,
}

#[derive(Debug, Clone, Copy)]
struct CallFrame {
    chunk_id: u32,
    ip: usize,
    locals_base: usize,
    stack_base: usize,
    scope: RuntimeScope,
    is_closure: bool,
}

#[derive(Debug, Clone, Copy)]
struct ErrHandler {
    frame_depth: usize,
    stack_len: usize,
    catch_ip: usize,
}

enum ExecOutcome {
    Val(Value),
    PropErr(String, Option<Box<Value>>),
    Fault(Box<FaultSnapshot>),
}

struct VmState<'a> {
    prog: &'a Program,
    host: &'a mut dyn CapabilityHost,
    trace: &'a mut dyn TraceHook,
    trace_active: bool,
    any_closure_created: bool,
    steps: usize,
    frames: Vec<CallFrame>,
    locals: Vec<Value>,
    stack: Vec<Value>,
    err_handlers: Vec<ErrHandler>,
    profiler: Option<Box<VmProfiler>>,
}

pub struct Vm<'a> {
    compiled: CompiledProgram,
    state: VmState<'a>,
}

impl<'a> Vm<'a> {
    pub fn new(
        prog: &'a Program,
        host: &'a mut dyn CapabilityHost,
        trace: &'a mut dyn TraceHook,
    ) -> Self {
        Self::new_with_profile(prog, host, trace, false)
    }

    pub fn new_with_profile(
        prog: &'a Program,
        host: &'a mut dyn CapabilityHost,
        trace: &'a mut dyn TraceHook,
        profile_enabled: bool,
    ) -> Self {
        let trace_active = trace.is_active();
        let (compiled, profiler) = if profile_enabled {
            let t0 = Instant::now();
            let compiled = CompiledProgram::compile(prog, host.registry(), trace_active);
            let compile_ns = t0.elapsed().as_nanos() as u64;
            let profiler = Box::new(VmProfiler::new(&compiled, compile_ns));
            (compiled, Some(profiler))
        } else {
            (
                CompiledProgram::compile(prog, host.registry(), trace_active),
                None,
            )
        };
        Self {
            compiled,
            state: VmState {
                prog,
                host,
                trace,
                trace_active,
                any_closure_created: false,
                steps: 0,
                frames: Vec::with_capacity(32),
                locals: Vec::with_capacity(512),
                stack: Vec::with_capacity(256),
                err_handlers: Vec::with_capacity(16),
                profiler,
            },
        }
    }

    pub fn profile_report(&self) -> Option<VmProfileReport> {
        self.state
            .profiler
            .as_deref()
            .map(|p| p.build_report(self.state.steps))
    }

    pub fn run_entry_quiet(
        prog: &'a Program,
        host: &'a mut dyn CapabilityHost,
        inputs: BTreeMap<String, Value>,
    ) -> Result<Value, FaultSnapshot> {
        let mut noop = NoopTraceHook;
        let mut vm = Vm::new(prog, host, &mut noop);
        vm.run_entry(inputs)
    }

    pub fn run_entry_profiled(
        prog: &'a Program,
        host: &'a mut dyn CapabilityHost,
        inputs: BTreeMap<String, Value>,
        profile_enabled: bool,
    ) -> (Result<Value, FaultSnapshot>, Option<VmProfileReport>) {
        let mut noop = NoopTraceHook;
        let mut vm = Vm::new_with_profile(prog, host, &mut noop, profile_enabled);
        let res = vm.run_entry(inputs);
        let report = vm.profile_report();
        (res, report)
    }

    pub fn run_entry(&mut self, inputs: BTreeMap<String, Value>) -> Result<Value, FaultSnapshot> {
        if !self.compiled.entry_module_loaded {
            return Err(FaultSnapshot {
                ok: false,
                code: "RUN001".into(),
                cell: "<entry>".into(),
                line: 0,
                msg: "entry module not loaded".into(),
                detail: None,
                locals: serde_json::json!({}),
                committed_ops: self.state.host.committed_ops(),
                hint: None,
            });
        }
        let t0 = if self.state.profiler.is_some() {
            Some(Instant::now())
        } else {
            None
        };
        let res = match self.compiled.entry_target {
            Some(EntryTarget::Wire(wid)) => run_wire_by_id(&self.compiled, &mut self.state, wid, inputs),
            Some(EntryTarget::Cell(cid)) => run_cell_by_id(&self.compiled, &mut self.state, cid, inputs),
            None => Err(FaultSnapshot {
                ok: false,
                code: "RUN002".into(),
                cell: "<entry>".into(),
                line: 0,
                msg: "no entry cell or wire found in file".into(),
                detail: None,
                locals: serde_json::json!({}),
                committed_ops: self.state.host.committed_ops(),
                hint: Some("define a `cell name { ... }` or `wire name { ... }`".into()),
            }),
        };
        if let (Some(start), Some(p)) = (t0, self.state.profiler.as_deref_mut()) {
            p.exec_ns = p.exec_ns.saturating_add(start.elapsed().as_nanos() as u64);
        }
        res
    }

    pub fn run_cell(
        &mut self,
        name: &str,
        raw_inputs: BTreeMap<String, Value>,
    ) -> Result<Value, FaultSnapshot> {
        let Some(&cid) = self.compiled.cell_by_name.get(name) else {
            return Err(*fault_with_env(
                &self.compiled,
                &self.state,
                "RUN003",
                0,
                format!("cell '{}' not found", name),
                &BTreeMap::new(),
                None,
            ));
        };
        let t0 = if self.state.profiler.is_some() {
            Some(Instant::now())
        } else {
            None
        };
        let res = run_cell_by_id(&self.compiled, &mut self.state, cid, raw_inputs);
        if let (Some(start), Some(p)) = (t0, self.state.profiler.as_deref_mut()) {
            p.exec_ns = p.exec_ns.saturating_add(start.elapsed().as_nanos() as u64);
        }
        res
    }

    pub fn run_fn_quiet(
        prog: &'a Program,
        host: &'a mut dyn CapabilityHost,
        name: &str,
        args: Vec<Value>,
    ) -> Result<Value, FaultSnapshot> {
        let mut noop = NoopTraceHook;
        let mut vm = Vm::new(prog, host, &mut noop);
        vm.run_fn(name, args)
    }

    pub fn run_fn(
        &mut self,
        name: &str,
        args: Vec<Value>,
    ) -> Result<Value, FaultSnapshot> {
        let Some(&fid) = self.compiled.fn_by_name.get(name) else {
            return Err(*fault_with_env(
                &self.compiled,
                &self.state,
                "RUN005",
                0,
                format!("fn '{}' not found", name),
                &BTreeMap::new(),
                None,
            ));
        };
        let t0 = if self.state.profiler.is_some() {
            Some(Instant::now())
        } else {
            None
        };
        let res = run_fn_by_id_pos(&self.compiled, &mut self.state, fid, args);
        if let (Some(start), Some(p)) = (t0, self.state.profiler.as_deref_mut()) {
            p.exec_ns = p.exec_ns.saturating_add(start.elapsed().as_nanos() as u64);
        }
        res
    }

    pub fn run_fn_named(
        &mut self,
        name: &str,
        named_args: BTreeMap<String, Value>,
    ) -> Result<Value, FaultSnapshot> {
        let Some(&fid) = self.compiled.fn_by_name.get(name) else {
            return Err(*fault_with_env(
                &self.compiled,
                &self.state,
                "RUN005",
                0,
                format!("fn '{}' not found", name),
                &BTreeMap::new(),
                None,
            ));
        };
        let t0 = if self.state.profiler.is_some() {
            Some(Instant::now())
        } else {
            None
        };
        let res = run_fn_by_id_named(&self.compiled, &mut self.state, fid, named_args);
        if let (Some(start), Some(p)) = (t0, self.state.profiler.as_deref_mut()) {
            p.exec_ns = p.exec_ns.saturating_add(start.elapsed().as_nanos() as u64);
        }
        res
    }

    pub fn run_wire(
        &mut self,
        name: &str,
        raw_inputs: BTreeMap<String, Value>,
    ) -> Result<Value, FaultSnapshot> {
        let Some(&wid) = self.compiled.wire_by_name.get(name) else {
            return Err(*fault_with_env(
                &self.compiled,
                &self.state,
                "RUN004",
                0,
                format!("wire '{}' not found", name),
                &BTreeMap::new(),
                None,
            ));
        };
        let t0 = if self.state.profiler.is_some() {
            Some(Instant::now())
        } else {
            None
        };
        let res = run_wire_by_id(&self.compiled, &mut self.state, wid, raw_inputs);
        if let (Some(start), Some(p)) = (t0, self.state.profiler.as_deref_mut()) {
            p.exec_ns = p.exec_ns.saturating_add(start.elapsed().as_nanos() as u64);
        }
        res
    }
}

fn run_fn_by_id_pos(
    compiled: &CompiledProgram,
    st: &mut VmState<'_>,
    fn_id: u32,
    args: Vec<Value>,
) -> Result<Value, FaultSnapshot> {
    let meta = &compiled.fns[fn_id as usize];
    if args.len() > meta.param_names.len() {
        return Err(*fault_named(
            st,
            &format!("fn:{}", meta.name),
            "IN003",
            0,
            format!(
                "fn '{}' expects at most {} argument(s), got {}",
                meta.name,
                meta.param_names.len(),
                args.len()
            ),
            &BTreeMap::new(),
            None,
        ));
    }
    let erased_subst: HashMap<String, TypeExpr> = meta
        .type_params
        .iter()
        .map(|tp| (tp.clone(), TypeExpr::Any))
        .collect();
    let mut bound = Vec::with_capacity(meta.param_names.len());
    for (i, pname) in meta.param_names.iter().enumerate() {
        let raw_pty = &meta.param_types[i];
        let erased_owned;
        let pty = if erased_subst.is_empty() {
            raw_pty
        } else {
            erased_owned = substitute_type_expr(raw_pty, &erased_subst);
            &erased_owned
        };
        let resolved_pty = resolve_type_cow(pty, &st.prog.canon_types);
        let val = if let Some(v) = args.get(i).cloned() {
            if matches!(resolved_pty.as_ref(), TypeExpr::Path) {
                if let Value::Str(s) = v { Value::Path(s) } else { v }
            } else {
                v
            }
        } else if matches!(resolved_pty.as_ref(), TypeExpr::Optional(_)) {
            Value::None
        } else {
            return Err(*fault_named(
                st,
                &format!("fn:{}", meta.name),
                "IN002",
                0,
                format!("missing required argument '{}'", pname),
                &BTreeMap::new(),
                None,
            ));
        };
        let val = match validate_and_coerce_value(val, pty, &st.prog.canon_types, pname) {
            Ok(v) => v,
            Err(msg) => {
                return Err(*fault_named(
                    st,
                    &format!("fn:{}", meta.name),
                    "IN003",
                    0,
                    msg,
                    &BTreeMap::new(),
                    None,
                ));
            }
        };
        bound.push(val);
    }
    exec_fn_bound(compiled, st, fn_id, &bound)
}

fn run_fn_by_id_named(
    compiled: &CompiledProgram,
    st: &mut VmState<'_>,
    fn_id: u32,
    mut named_args: BTreeMap<String, Value>,
) -> Result<Value, FaultSnapshot> {
    let meta = &compiled.fns[fn_id as usize];
    let erased_subst: HashMap<String, TypeExpr> = meta
        .type_params
        .iter()
        .map(|tp| (tp.clone(), TypeExpr::Any))
        .collect();
    let mut bound = Vec::with_capacity(meta.param_names.len());
    for (i, pname) in meta.param_names.iter().enumerate() {
        let raw_pty = &meta.param_types[i];
        let erased_owned;
        let pty = if erased_subst.is_empty() {
            raw_pty
        } else {
            erased_owned = substitute_type_expr(raw_pty, &erased_subst);
            &erased_owned
        };
        let resolved_pty = resolve_type_cow(pty, &st.prog.canon_types);
        let val = if let Some(v) = named_args.remove(pname) {
            if matches!(resolved_pty.as_ref(), TypeExpr::Path) {
                if let Value::Str(s) = v { Value::Path(s) } else { v }
            } else {
                v
            }
        } else if matches!(resolved_pty.as_ref(), TypeExpr::Optional(_)) {
            Value::None
        } else {
            return Err(*fault_named(
                st,
                &format!("fn:{}", meta.name),
                "IN002",
                0,
                format!("missing required argument '{}'", pname),
                &BTreeMap::new(),
                None,
            ));
        };
        let val = match validate_and_coerce_value(val, pty, &st.prog.canon_types, pname) {
            Ok(v) => v,
            Err(msg) => {
                return Err(*fault_named(
                    st,
                    &format!("fn:{}", meta.name),
                    "IN003",
                    0,
                    msg,
                    &BTreeMap::new(),
                    None,
                ));
            }
        };
        bound.push(val);
    }
    if let Some((extra, _)) = named_args.into_iter().next() {
        return Err(*fault_named(
            st,
            &format!("fn:{}", meta.name),
            "IN003",
            0,
            format!("unknown argument '{}' for fn '{}'", extra, meta.name),
            &BTreeMap::new(),
            None,
        ));
    }
    exec_fn_bound(compiled, st, fn_id, &bound)
}

fn exec_fn_bound(
    compiled: &CompiledProgram,
    st: &mut VmState<'_>,
    fn_id: u32,
    bound_vals: &[Value],
) -> Result<Value, FaultSnapshot> {
    if st.frames.len() >= MAX_CALL_DEPTH {
        return Err(*fault_with_env(
            compiled,
            st,
            "VM004",
            0,
            format!("maximum call depth ({}) exceeded", MAX_CALL_DEPTH),
            &BTreeMap::new(),
            Some("check for infinite recursion".into()),
        ));
    }
    let meta = &compiled.fns[fn_id as usize];
    let min_depth = st.frames.len();
    push_frame(compiled, st, meta.chunk_id, bound_vals, RuntimeScope::PureFn, false);
    match exec_until(compiled, st, min_depth) {
        ExecOutcome::Val(v) => Ok(v),
        ExecOutcome::PropErr(code, detail) => Err(FaultSnapshot {
            ok: false,
            code,
            cell: format!("fn:{}", meta.name),
            line: 0,
            msg: "propagated error via '?'".into(),
            detail: detail.map(|d| d.compact_summary()),
            locals: serde_json::json!({}),
            committed_ops: st.host.committed_ops(),
            hint: None,
        }),
        ExecOutcome::Fault(f) => Err(*f),
    }
}

fn run_cell_by_id(
    compiled: &CompiledProgram,
    st: &mut VmState<'_>,
    cell_id: u32,
    raw_inputs: BTreeMap<String, Value>,
) -> Result<Value, FaultSnapshot> {
    if st.frames.len() >= MAX_CALL_DEPTH {
        return Err(*fault_with_env(
            compiled,
            st,
            "VM004",
            0,
            format!("maximum call depth ({}) exceeded", MAX_CALL_DEPTH),
            &BTreeMap::new(),
            Some("check for infinite recursion".into()),
        ));
    }
    let meta = &compiled.cells[cell_id as usize];
    let bound_vals = bind_inputs(
        compiled,
        st,
        &meta.name,
        &meta.inputs,
        raw_inputs,
        RuntimeScope::Cell(cell_id),
    )?;

    if st.trace_active {
        let mut env = BTreeMap::new();
        for (spec, val) in meta.inputs.iter().zip(bound_vals.iter()) {
            env.insert(spec.name.clone(), val.clone());
        }
        st.trace.on_cell_enter(&meta.name, &env);
    }

    let min_depth = st.frames.len();
    push_frame(compiled, st, meta.chunk_id, &bound_vals, RuntimeScope::Cell(cell_id), false);
    let outcome = exec_until(compiled, st, min_depth);
    let out = finalize_unit(st, &meta.name, &meta.outputs, outcome);

    if st.trace_active {
        if let Ok(ref v) = out {
            st.trace.on_cell_exit(&meta.name, v);
        }
    }
    out
}

fn run_wire_by_id(
    compiled: &CompiledProgram,
    st: &mut VmState<'_>,
    wire_id: u32,
    raw_inputs: BTreeMap<String, Value>,
) -> Result<Value, FaultSnapshot> {
    if st.frames.len() >= MAX_CALL_DEPTH {
        return Err(*fault_with_env(
            compiled,
            st,
            "VM004",
            0,
            format!("maximum call depth ({}) exceeded", MAX_CALL_DEPTH),
            &BTreeMap::new(),
            Some("check for infinite recursion".into()),
        ));
    }
    let meta = &compiled.wires[wire_id as usize];
    let bound_vals = bind_inputs(
        compiled,
        st,
        &meta.name,
        &meta.inputs,
        raw_inputs,
        RuntimeScope::Wire,
    )?;

    if st.trace_active {
        let mut env = BTreeMap::new();
        for (spec, val) in meta.inputs.iter().zip(bound_vals.iter()) {
            env.insert(spec.name.clone(), val.clone());
        }
        st.trace.on_cell_enter(&meta.name, &env);
    }

    let min_depth = st.frames.len();
    push_frame(compiled, st, meta.chunk_id, &bound_vals, RuntimeScope::Wire, false);
    let outcome = exec_until(compiled, st, min_depth);
    let out = finalize_unit(st, &meta.name, &meta.outputs, outcome);

    if st.trace_active {
        if let Ok(ref v) = out {
            st.trace.on_cell_exit(&meta.name, v);
        }
    }
    out
}

fn bind_inputs(
    compiled: &CompiledProgram,
    st: &mut VmState<'_>,
    unit_name: &str,
    specs: &[CompiledFieldSpec],
    mut raw: BTreeMap<String, Value>,
    scope: RuntimeScope,
) -> Result<Vec<Value>, FaultSnapshot> {
    let mut vals: Vec<Value> = Vec::with_capacity(specs.len());
    let build_partial_env = |specs: &[CompiledFieldSpec], vals: &[Value]| -> BTreeMap<String, Value> {
        let mut m = BTreeMap::new();
        for (s, v) in specs.iter().zip(vals.iter()) {
            m.insert(s.name.clone(), v.clone());
        }
        m
    };
    for spec in specs {
        let resolved_ty = resolve_type_cow(&spec.ty, &st.prog.canon_types);
        let val = if let Some(v) = raw.remove(&spec.name) {
            if matches!(resolved_ty.as_ref(), TypeExpr::Path) {
                if let Value::Str(s) = v { Value::Path(s) } else { v }
            } else {
                v
            }
        } else if let Some(def_chunk) = spec.default_chunk {
            let min_depth = st.frames.len();
            push_frame(compiled, st, def_chunk, &vals, scope, false);
            match exec_until(compiled, st, min_depth) {
                ExecOutcome::Val(v) => {
                    if matches!(resolved_ty.as_ref(), TypeExpr::Path) {
                        if let Value::Str(s) = v { Value::Path(s) } else { v }
                    } else {
                        v
                    }
                }
                ExecOutcome::Fault(f) => return Err(*f),
                ExecOutcome::PropErr(_, _) => {
                    let env = build_partial_env(specs, &vals);
                    return Err(*fault_named(
                        st,
                        unit_name,
                        "IN001",
                        spec.line,
                        "default value failed",
                        &env,
                        None,
                    ));
                }
            }
        } else if matches!(resolved_ty.as_ref(), TypeExpr::Optional(_)) {
            Value::None
        } else {
            let env = build_partial_env(specs, &vals);
            return Err(*fault_named(
                st,
                unit_name,
                "IN002",
                spec.line,
                format!("missing required input '{}'", spec.name),
                &env,
                Some(format!("pass --{} <{}>", spec.name, spec.ty.display_compact())),
            ));
        };

        if val.contains_handle() {
            let env = build_partial_env(specs, &vals);
            return Err(*fault_named(
                st,
                unit_name,
                "ISO005",
                spec.line,
                "opaque handle cannot be serialized or cross isolation boundary",
                &env,
                None,
            ));
        }
        if (st.any_closure_created || st.frames.is_empty()) && val.contains_closure() {
            let env = build_partial_env(specs, &vals);
            return Err(*fault_named(
                st,
                unit_name,
                "ISO004",
                spec.line,
                format!("input '{}' cannot pass closure across cell/wire boundary", spec.name),
                &env,
                None,
            ));
        }
        let val = match validate_and_coerce_value(val, &spec.ty, &st.prog.canon_types, &spec.name) {
            Ok(v) => v,
            Err(msg) => {
                let env = build_partial_env(specs, &vals);
                return Err(*fault_named(st, unit_name, "IN003", spec.line, msg, &env, None));
            }
        };
        vals.push(val);
    }
    Ok(vals)
}

fn finalize_unit(
    st: &VmState<'_>,
    unit_name: &str,
    outputs: &[FieldSpec],
    outcome: ExecOutcome,
) -> Result<Value, FaultSnapshot> {
    let val = match outcome {
        ExecOutcome::Val(v) => match v {
            Value::Ok(inner) => *inner,
            Value::Err(e) => {
                if e.detail.as_ref().is_some_and(|d| d.contains_handle()) {
                    return Err(FaultSnapshot {
                        ok: false,
                        code: "ISO005".into(),
                        cell: unit_name.to_string(),
                        line: 0,
                        msg: "opaque handle cannot be serialized or cross isolation boundary"
                            .into(),
                        detail: None,
                        locals: serde_json::json!({}),
                        committed_ops: st.host.committed_ops(),
                        hint: Some(
                            "handles are confined to the owning cell and cannot cross cell/wire boundaries"
                                .into(),
                        ),
                    });
                }
                if st.any_closure_created
                    && e.detail.as_ref().is_some_and(|d| d.contains_closure())
                {
                    return Err(FaultSnapshot {
                        ok: false,
                        code: "ISO004".into(),
                        cell: unit_name.to_string(),
                        line: 0,
                        msg: "cannot return closure across cell/wire boundary".into(),
                        detail: None,
                        locals: serde_json::json!({}),
                        committed_ops: st.host.committed_ops(),
                        hint: Some("cells and wires exchange pure data values only".into()),
                    });
                }
                return Err(FaultSnapshot {
                    ok: false,
                    code: e.code,
                    cell: unit_name.to_string(),
                    line: 0,
                    msg: "cell/wire returned err".into(),
                    detail: e.detail.map(|d| d.compact_summary()),
                    locals: serde_json::json!({}),
                    committed_ops: st.host.committed_ops(),
                    hint: None,
                });
            }
            other => other,
        },
        ExecOutcome::PropErr(code, detail) => {
            if detail.as_ref().is_some_and(|d| d.contains_handle()) {
                return Err(FaultSnapshot {
                    ok: false,
                    code: "ISO005".into(),
                    cell: unit_name.to_string(),
                    line: 0,
                    msg: "opaque handle cannot be serialized or cross isolation boundary".into(),
                    detail: None,
                    locals: serde_json::json!({}),
                    committed_ops: st.host.committed_ops(),
                    hint: Some(
                        "handles are confined to the owning cell and cannot cross cell/wire boundaries"
                            .into(),
                    ),
                });
            }
            if st.any_closure_created
                && detail.as_ref().is_some_and(|d| d.contains_closure())
            {
                return Err(FaultSnapshot {
                    ok: false,
                    code: "ISO004".into(),
                    cell: unit_name.to_string(),
                    line: 0,
                    msg: "cannot return closure across cell/wire boundary".into(),
                    detail: None,
                    locals: serde_json::json!({}),
                    committed_ops: st.host.committed_ops(),
                    hint: Some("cells and wires exchange pure data values only".into()),
                });
            }
            return Err(FaultSnapshot {
                ok: false,
                code,
                cell: unit_name.to_string(),
                line: 0,
                msg: "propagated error via '?'".into(),
                detail: detail.map(|d| d.compact_summary()),
                locals: serde_json::json!({}),
                committed_ops: st.host.committed_ops(),
                hint: Some(
                    "handle with `!? fallback` or `match { ok(v) => ..., err(e) => ... }`"
                        .into(),
                ),
            });
        }
        ExecOutcome::Fault(f) => return Err(*f),
    };

    if val.contains_handle() {
        return Err(FaultSnapshot {
            ok: false,
            code: "ISO005".into(),
            cell: unit_name.to_string(),
            line: 0,
            msg: "opaque handle cannot be serialized or cross isolation boundary".into(),
            detail: None,
            locals: serde_json::json!({}),
            committed_ops: st.host.committed_ops(),
            hint: Some("handles are confined to the owning cell and cannot cross cell/wire boundaries".into()),
        });
    }
    if st.any_closure_created && val.contains_closure() {
        return Err(FaultSnapshot {
            ok: false,
            code: "ISO004".into(),
            cell: unit_name.to_string(),
            line: 0,
            msg: "cannot return closure across cell/wire boundary".into(),
            detail: None,
            locals: serde_json::json!({}),
            committed_ops: st.host.committed_ops(),
            hint: Some("cells and wires exchange pure data values only".into()),
        });
    }
    if !outputs.is_empty() {
        let expected = TypeExpr::Record(
            outputs.iter().map(|o| (o.name.clone(), o.ty.clone())).collect(),
        );
        if let Err(msg) = validate_value(&val, &expected, &st.prog.canon_types, "out") {
            return Err(FaultSnapshot {
                ok: false,
                code: "OUT001".into(),
                cell: unit_name.to_string(),
                line: 0,
                msg,
                detail: Some(val.compact_summary()),
                locals: serde_json::json!({}),
                committed_ops: st.host.committed_ops(),
                hint: Some("return record must match declared `out { ... }` schema".into()),
            });
        }
    }
    Ok(val)
}

fn push_frame(
    compiled: &CompiledProgram,
    st: &mut VmState<'_>,
    chunk_id: u32,
    init_params: &[Value],
    scope: RuntimeScope,
    is_closure: bool,
) {
    let num_locals = compiled.chunks[chunk_id as usize].num_locals as usize;
    let locals_base = st.locals.len();
    st.locals.extend(init_params.iter().cloned());
    if num_locals > init_params.len() {
        st.locals.resize(locals_base + num_locals, Value::None);
    }
    st.frames.push(CallFrame {
        chunk_id,
        ip: 0,
        locals_base,
        stack_base: st.stack.len(),
        scope,
        is_closure,
    });
    if let Some(p) = st.profiler.as_deref_mut() {
        p.on_enter(chunk_id);
    }
}

fn current_cell_name(compiled: &CompiledProgram, st: &VmState<'_>) -> String {
    for f in st.frames.iter().rev() {
        if !f.is_closure {
            return compiled.chunks[f.chunk_id as usize].name.clone();
        }
    }
    String::new()
}

fn build_env_at(
    compiled: &CompiledProgram,
    st: &VmState<'_>,
    chunk_id: u32,
    locals_base: usize,
    ip: usize,
) -> BTreeMap<String, Value> {
    let chunk = &compiled.chunks[chunk_id as usize];
    let mut env = BTreeMap::new();
    let ip_u32 = ip as u32;
    for r in &chunk.scope_ranges {
        if r.start_ip <= ip_u32 && ip_u32 < r.end_ip {
            let slot = r.slot as usize;
            if let Some(v) = st.locals.get(locals_base + slot) {
                env.insert(r.name.clone(), v.clone());
            }
        }
    }
    env
}

#[cold]
#[inline(never)]
fn fault_named(
    st: &VmState<'_>,
    cell: &str,
    code: impl Into<String>,
    line: usize,
    msg: impl Into<String>,
    env: &BTreeMap<String, Value>,
    hint: Option<String>,
) -> Box<FaultSnapshot> {
    let mut locals = serde_json::Map::new();
    for (k, v) in env.iter().take(8) {
        locals.insert(k.clone(), v.compact_summary());
    }
    Box::new(FaultSnapshot {
        ok: false,
        code: code.into(),
        cell: cell.to_string(),
        line,
        msg: msg.into(),
        detail: None,
        locals: serde_json::Value::Object(locals),
        committed_ops: st.host.committed_ops(),
        hint,
    })
}

#[cold]
#[inline(never)]
fn fault_with_env(
    compiled: &CompiledProgram,
    st: &VmState<'_>,
    code: impl Into<String>,
    line: usize,
    msg: impl Into<String>,
    env: &BTreeMap<String, Value>,
    hint: Option<String>,
) -> Box<FaultSnapshot> {
    let cell = current_cell_name(compiled, st);
    fault_named(st, &cell, code, line, msg, env, hint)
}

#[cold]
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn fault_at(
    compiled: &CompiledProgram,
    st: &mut VmState<'_>,
    min_depth: usize,
    chunk_id: u32,
    locals_base: usize,
    op_ip: usize,
    code: impl Into<String>,
    msg: impl Into<String>,
    hint: Option<String>,
) -> ExecOutcome {
    let line = compiled.chunks[chunk_id as usize]
        .lines
        .get(op_ip)
        .copied()
        .unwrap_or(0) as usize;
    let env = build_env_at(compiled, st, chunk_id, locals_base, op_ip);
    let snap = fault_with_env(compiled, st, code, line, msg, &env, hint);
    unwind_to(st, min_depth);
    ExecOutcome::Fault(snap)
}

#[inline(never)]
fn unwind_to(st: &mut VmState<'_>, target_depth: usize) {
    let now = if st.frames.len() > target_depth && st.profiler.is_some() {
        Some(Instant::now())
    } else {
        None
    };
    while st.frames.len() > target_depth {
        let f = st.frames.pop().unwrap();
        st.locals.truncate(f.locals_base);
        st.stack.truncate(f.stack_base);
        if let (Some(t), Some(p)) = (now, st.profiler.as_deref_mut()) {
            p.on_exit_at(t);
        }
    }
    while st
        .err_handlers
        .last()
        .is_some_and(|h| h.frame_depth > target_depth)
    {
        st.err_handlers.pop();
    }
}

#[cold]
#[inline(never)]
fn handle_prop_err(
    st: &mut VmState<'_>,
    min_depth: usize,
) -> Option<(u32, usize, usize)> {
    if let Some(h) = st.err_handlers.last().copied() {
        if h.frame_depth > min_depth {
            st.err_handlers.pop();
            let now = if st.frames.len() > h.frame_depth && st.profiler.is_some() {
                Some(Instant::now())
            } else {
                None
            };
            while st.frames.len() > h.frame_depth {
                let f = st.frames.pop().unwrap();
                st.locals.truncate(f.locals_base);
                if let (Some(t), Some(p)) = (now, st.profiler.as_deref_mut()) {
                    p.on_exit_at(t);
                }
            }
            st.stack.truncate(h.stack_len);
            let top = st.frames.last_mut().unwrap();
            top.ip = h.catch_ip;
            return Some((top.chunk_id, top.ip, top.locals_base));
        }
    }
    unwind_to(st, min_depth);
    None
}

fn descend_mut_path<'v>(
    mut cur: &'v mut Value,
    segs: &[PathSegDesc],
    indices: &[Value],
    strings: &[Rc<str>],
    profiler: &mut Option<Box<VmProfiler>>,
) -> Result<&'v mut Value, (&'static str, String)> {
    let mut idx_pos = 0usize;
    for &seg in segs {
        match seg {
            PathSegDesc::Field(sid) => {
                let field_arc = &strings[sid as usize];
                match cur {
                    Value::Record(m) => {
                        if m.get_rc(field_arc).is_none() {
                            return Err(("FLD002", format!("record has no field '{}'", field_arc)));
                        }
                        if let Some(p) = profiler.as_deref_mut() {
                            if Rc::strong_count(m) > 1 {
                                p.cow_record_clones += 1;
                            }
                        }
                        cur = Rc::make_mut(m).get_mut_rc(field_arc).unwrap();
                    }
                    other => {
                        return Err((
                            "FLD003",
                            format!("cannot access '.{}' on {}", field_arc, other.type_name()),
                        ));
                    }
                }
            }
            PathSegDesc::Index => {
                let iv = &indices[idx_pos];
                idx_pos += 1;
                match (cur, iv) {
                    (Value::List(xs), Value::Int(i)) => {
                        let i = *i;
                        if i >= 0 && (i as usize) < xs.len() {
                            if let Some(p) = profiler.as_deref_mut() {
                                if Rc::strong_count(xs) > 1 {
                                    p.cow_list_clones += 1;
                                }
                            }
                            cur = &mut Rc::make_mut(xs)[i as usize];
                        } else {
                            return Err(("IDX001", "index out of bounds in assignment".into()));
                        }
                    }
                    (Value::Record(m), Value::Str(k) | Value::Path(k)) => {
                        if m.get_rc(k).is_none() {
                            return Err(("FLD002", format!("record has no field '{}'", k)));
                        }
                        if let Some(p) = profiler.as_deref_mut() {
                            if Rc::strong_count(m) > 1 {
                                p.cow_record_clones += 1;
                            }
                        }
                        cur = Rc::make_mut(m).get_mut_rc(k).unwrap();
                    }
                    _ => {
                        return Err(("IDX002", "invalid index in path mutation".into()));
                    }
                }
            }
        }
    }
    Ok(cur)
}

fn call_closure_sync(
    compiled: &CompiledProgram,
    st: &mut VmState<'_>,
    closure: &ClosureData,
    args: &[Value],
    line: usize,
) -> ExecOutcome {
    st.steps += 1;
    if st.steps > MAX_STEPS {
        return ExecOutcome::Fault(fault_with_env(
            compiled,
            st,
            "VM005",
            line,
            format!("execution exceeded {} step limit", MAX_STEPS),
            &BTreeMap::new(),
            Some("check for infinite 'while' loop".into()),
        ));
    }
    if st.frames.len() >= MAX_CALL_DEPTH {
        return ExecOutcome::Fault(fault_with_env(
            compiled,
            st,
            "VM004",
            line,
            format!("maximum call depth ({}) exceeded in closure", MAX_CALL_DEPTH),
            &BTreeMap::new(),
            Some("check for infinite recursion".into()),
        ));
    }
    let scope = st.frames.last().map(|f| f.scope).unwrap_or(RuntimeScope::PureFn);
    let min_depth = st.frames.len();
    let chunk_id = closure.chunk_id;
    let chunk = &compiled.chunks[chunk_id as usize];
    let num_locals = chunk.num_locals as usize;
    let num_params = chunk.num_params as usize;
    let locals_base = st.locals.len();
    let pass_n = args.len().min(num_params);
    st.locals.extend(args[..pass_n].iter().cloned());
    if num_locals > pass_n {
        st.locals.resize(locals_base + num_locals, Value::None);
    }
    for (&dst, cap_val) in chunk.capture_dst_slots.iter().zip(closure.captures.iter()) {
        st.locals[locals_base + dst as usize] = cap_val.clone();
    }
    st.frames.push(CallFrame {
        chunk_id,
        ip: 0,
        locals_base,
        stack_base: st.stack.len(),
        scope,
        is_closure: true,
    });
    if let Some(p) = st.profiler.as_deref_mut() {
        p.on_enter(chunk_id);
    }
    exec_until(compiled, st, min_depth)
}

fn exec_until(compiled: &CompiledProgram, st: &mut VmState<'_>, min_depth: usize) -> ExecOutcome {
    let top = *st.frames.last().expect("exec_until with empty frames");
    let mut chunk_id = top.chunk_id;
    let mut ip = top.ip;
    let mut locals_base = top.locals_base;
    let mut ops: &[Op] = &compiled.chunks[chunk_id as usize].ops;
    let consts: &[Value] = &compiled.consts;
    let strings: &[Rc<str>] = &compiled.strings;

    loop {
        let op_ip = ip;
        let op = ops[op_ip];
        ip += 1;

        match op {
            Op::LoadConst(cid) => {
                st.stack.push(consts[cid as usize].clone());
            }
            Op::LoadNone => st.stack.push(Value::None),
            Op::LoadTrue => st.stack.push(Value::Bool(true)),
            Op::LoadFalse => st.stack.push(Value::Bool(false)),
            Op::LoadInt(n) => st.stack.push(Value::Int(n as i64)),

            Op::LoadLocal(slot) => {
                st.stack.push(st.locals[locals_base + slot as usize].clone());
            }
            Op::MoveLocal(slot) => {
                let v = std::mem::replace(&mut st.locals[locals_base + slot as usize], Value::None);
                st.stack.push(v);
            }
            Op::StoreLocal(slot) => {
                let v = st.stack.pop().unwrap();
                st.locals[locals_base + slot as usize] = v;
            }

            Op::IncLocal(slot) => {
                let loc = &mut st.locals[locals_base + slot as usize];
                match loc {
                    Value::Int(n) => match n.checked_add(1) {
                        Some(v) => *n = v,
                        None => {
                            return fault_at(
                                compiled, st, min_depth, chunk_id, locals_base, op_ip,
                                "OVF001", "integer addition overflow", None,
                            );
                        }
                    },
                    Value::Float(f) => *f += 1.0,
                    other => {
                        let ty = other.type_name();
                        return fault_at(
                            compiled, st, min_depth, chunk_id, locals_base, op_ip,
                            "TYP010", format!("cannot add {} and int", ty), None,
                        );
                    }
                }
            }
            Op::DecLocal(slot) => {
                let loc = &mut st.locals[locals_base + slot as usize];
                match loc {
                    Value::Int(n) => match n.checked_sub(1) {
                        Some(v) => *n = v,
                        None => {
                            return fault_at(
                                compiled, st, min_depth, chunk_id, locals_base, op_ip,
                                "OVF001", "integer subtraction overflow", None,
                            );
                        }
                    },
                    Value::Float(f) => *f -= 1.0,
                    _ => {
                        return fault_at(
                            compiled, st, min_depth, chunk_id, locals_base, op_ip,
                            "TYP010", "invalid '-' operands", None,
                        );
                    }
                }
            }
            Op::LoadLocalField { slot, str_id } => {
                let field_arc = &strings[str_id as usize];
                let field = field_arc.as_ref();
                let res = match &st.locals[locals_base + slot as usize] {
                    Value::Record(m) => {
                        if let Some(v) = m.get_rc(field_arc) {
                            v.clone()
                        } else if field == "len" {
                            Value::Int(m.len() as i64)
                        } else {
                            return fault_at(
                                compiled, st, min_depth, chunk_id, locals_base, op_ip,
                                "FLD002", format!("record has no field '{}'", field), None,
                            );
                        }
                    }
                    Value::List(xs) if field == "len" => Value::Int(xs.len() as i64),
                    Value::Bytes(b) if field == "len" => Value::Int(b.len() as i64),
                    Value::Str(s) | Value::Path(s) if field == "len" => {
                        let len = if s.is_ascii() { s.len() } else { s.chars().count() };
                        Value::Int(len as i64)
                    }
                    Value::Err(e) if field == "code" => Value::str(e.code.as_str()),
                    Value::Err(e) if field == "detail" => e.detail.clone().unwrap_or(Value::None),
                    other => {
                        let ty = other.type_name();
                        return fault_at(
                            compiled, st, min_depth, chunk_id, locals_base, op_ip,
                            "FLD003", format!("cannot access '.{}' on {}", field, ty), None,
                        );
                    }
                };
                st.stack.push(res);
            }
            Op::MoveLocalField { slot, str_id } => {
                let field_rc = &strings[str_id as usize];
                let field = field_rc.as_ref();
                let local_val =
                    std::mem::replace(&mut st.locals[locals_base + slot as usize], Value::None);
                let res = match local_val {
                    Value::Record(mut m) => {
                        if let Some(rm) = Rc::get_mut(&mut m) {
                            if let Some(v) = rm.take_rc(field_rc) {
                                v
                            } else if field == "len" {
                                Value::Int(rm.len() as i64)
                            } else {
                                st.locals[locals_base + slot as usize] = Value::Record(m);
                                return fault_at(
                                    compiled, st, min_depth, chunk_id, locals_base, op_ip,
                                    "FLD002", format!("record has no field '{}'", field), None,
                                );
                            }
                        } else if let Some(v) = m.get_rc(field_rc) {
                            v.clone()
                        } else if field == "len" {
                            Value::Int(m.len() as i64)
                        } else {
                            st.locals[locals_base + slot as usize] = Value::Record(m);
                            return fault_at(
                                compiled, st, min_depth, chunk_id, locals_base, op_ip,
                                "FLD002", format!("record has no field '{}'", field), None,
                            );
                        }
                    }
                    Value::List(xs) if field == "len" => Value::Int(xs.len() as i64),
                    Value::Bytes(b) if field == "len" => Value::Int(b.len() as i64),
                    Value::Str(s) | Value::Path(s) if field == "len" => {
                        let len = if s.is_ascii() { s.len() } else { s.chars().count() };
                        Value::Int(len as i64)
                    }
                    Value::Err(e) if field == "code" => Value::from_string(e.code),
                    Value::Err(e) if field == "detail" => e.detail.unwrap_or(Value::None),
                    other => {
                        let ty = other.type_name();
                        st.locals[locals_base + slot as usize] = other;
                        return fault_at(
                            compiled, st, min_depth, chunk_id, locals_base, op_ip,
                            "FLD003", format!("cannot access '.{}' on {}", field, ty), None,
                        );
                    }
                };
                st.stack.push(res);
            }
            Op::LoadLocalLen(slot) => {
                let res = match &st.locals[locals_base + slot as usize] {
                    Value::List(xs) => Value::Int(xs.len() as i64),
                    Value::Bytes(b) => Value::Int(b.len() as i64),
                    Value::Record(m) => {
                        if let Some(v) = m.get("len") {
                            v.clone()
                        } else {
                            Value::Int(m.len() as i64)
                        }
                    }
                    Value::Str(s) | Value::Path(s) => {
                        let len = if s.is_ascii() { s.len() } else { s.chars().count() };
                        Value::Int(len as i64)
                    }
                    other => {
                        let ty = other.type_name();
                        return fault_at(
                            compiled, st, min_depth, chunk_id, locals_base, op_ip,
                            "FLD003", format!("cannot access '.len' on {}", ty), None,
                        );
                    }
                };
                st.stack.push(res);
            }
            Op::LoadLocalIndexLocal { target, idx } => {
                let tv = &st.locals[locals_base + target as usize];
                let iv = &st.locals[locals_base + idx as usize];
                match (tv, iv) {
                    (Value::List(xs), Value::Int(i)) => {
                        let i = *i;
                        if i >= 0 && (i as usize) < xs.len() {
                            st.stack.push(xs[i as usize].clone());
                        } else {
                            return fault_at(
                                compiled, st, min_depth, chunk_id, locals_base, op_ip,
                                "IDX001", "index out of bounds", None,
                            );
                        }
                    }
                    (Value::Bytes(b), Value::Int(i)) => {
                        let i = *i;
                        if i >= 0 && (i as usize) < b.len() {
                            st.stack.push(Value::Int(b.as_slice()[i as usize] as i64));
                        } else {
                            return fault_at(
                                compiled, st, min_depth, chunk_id, locals_base, op_ip,
                                "VM003", "bytes index out of bounds", None,
                            );
                        }
                    }
                    (Value::Str(s) | Value::Path(s), Value::Int(i)) => {
                        let i = *i;
                        if i >= 0 {
                            let u = i as usize;
                            if u < s.len() {
                                if s.as_bytes()[..=u].is_ascii() {
                                    st.stack.push(Value::ascii_char(s.as_bytes()[u]));
                                    continue;
                                }
                                if let Some(ch) = s.chars().nth(u) {
                                    let mut buf = [0u8; 4];
                                    st.stack.push(Value::str(ch.encode_utf8(&mut buf)));
                                    continue;
                                }
                            }
                        }
                        return fault_at(
                            compiled, st, min_depth, chunk_id, locals_base, op_ip,
                            "IDX001", "string index out of bounds", None,
                        );
                    }
                    (Value::Record(m), Value::Str(k) | Value::Path(k)) => {
                        st.stack.push(m.get_rc(k).cloned().unwrap_or(Value::None));
                    }
                    _ => {
                        return fault_at(
                            compiled, st, min_depth, chunk_id, locals_base, op_ip,
                            "IDX002", "invalid index operation", None,
                        );
                    }
                }
            }
            Op::LoadLocalEqConst { slot, const_idx } => {
                let eq = st.locals[locals_base + slot as usize].eq_val(&consts[const_idx as usize]);
                st.stack.push(Value::Bool(eq));
            }
            Op::LoadLocalNeConst { slot, const_idx } => {
                let eq = st.locals[locals_base + slot as usize].eq_val(&consts[const_idx as usize]);
                st.stack.push(Value::Bool(!eq));
            }
            Op::LoadLocalLtLocal { lhs, rhs } => {
                let lt = cmp_values(
                    &st.locals[locals_base + lhs as usize],
                    &st.locals[locals_base + rhs as usize],
                )
                .is_lt();
                st.stack.push(Value::Bool(lt));
            }
            Op::LoadLocalIntAdd { slot, imm } => {
                let res = match &st.locals[locals_base + slot as usize] {
                    Value::Int(n) => match n.checked_add(imm as i64) {
                        Some(v) => Value::Int(v),
                        None => {
                            return fault_at(
                                compiled, st, min_depth, chunk_id, locals_base, op_ip,
                                "OVF001", "integer addition overflow", None,
                            );
                        }
                    },
                    Value::Float(f) => Value::Float(*f + imm as f64),
                    other => {
                        let ty = other.type_name();
                        return fault_at(
                            compiled, st, min_depth, chunk_id, locals_base, op_ip,
                            "TYP010", format!("cannot add {} and int", ty), None,
                        );
                    }
                };
                st.stack.push(res);
            }
            Op::LoadLocalGeInt { slot, imm } => {
                let res = match &st.locals[locals_base + slot as usize] {
                    Value::Int(n) => *n >= imm as i64,
                    Value::Float(f) => *f >= imm as f64,
                    other => cmp_values(other, &Value::Int(imm as i64)).is_ge(),
                };
                st.stack.push(Value::Bool(res));
            }
            Op::LoadLocalLeInt { slot, imm } => {
                let res = match &st.locals[locals_base + slot as usize] {
                    Value::Int(n) => *n <= imm as i64,
                    Value::Float(f) => *f <= imm as f64,
                    other => cmp_values(other, &Value::Int(imm as i64)).is_le(),
                };
                st.stack.push(Value::Bool(res));
            }
            Op::JumpIfLocalNeConst { slot, const_idx, target } => {
                if !st.locals[locals_base + slot as usize].eq_val(&consts[const_idx as usize]) {
                    ip = target as usize;
                }
            }
            Op::JumpIfLocalEqConst { slot, const_idx, target } => {
                if st.locals[locals_base + slot as usize].eq_val(&consts[const_idx as usize]) {
                    ip = target as usize;
                }
            }
            Op::JumpIfLocalGeLocal { lhs, rhs, target } => {
                if !cmp_values(
                    &st.locals[locals_base + lhs as usize],
                    &st.locals[locals_base + rhs as usize],
                )
                .is_lt()
                {
                    ip = target as usize;
                }
            }

            Op::Pop => {
                st.stack.pop();
            }
            Op::PopN(n) => {
                let new_len = st.stack.len().saturating_sub(n as usize);
                st.stack.truncate(new_len);
            }

            Op::BuildList(n) => {
                let start = st.stack.len() - n as usize;
                let vec: Vec<Value> = st.stack.drain(start..).collect();
                st.stack.push(Value::list(vec));
            }
            Op::BuildRecord(shape_id) => {
                let shape = &compiled.record_shapes[shape_id as usize];
                let klen = shape.keys.len();
                if klen <= 4 {
                    let mut vals = [Value::None, Value::None, Value::None, Value::None];
                    if shape.is_already_sorted {
                        for i in (0..klen).rev() {
                            vals[i] = st.stack.pop().unwrap();
                        }
                    } else {
                        let start = st.stack.len() - shape.eval_count;
                        for (&dst_idx, val) in shape
                            .eval_to_sorted
                            .iter()
                            .zip(st.stack.drain(start..))
                        {
                            vals[dst_idx] = val;
                        }
                    }
                    st.stack.push(Value::record_map(RecordMap::from_inline4(
                        shape.keys.clone(),
                        vals,
                    )));
                } else {
                    let start = st.stack.len() - shape.eval_count;
                    let vals = if shape.is_already_sorted {
                        st.stack.drain(start..).collect()
                    } else {
                        let mut v = vec![Value::None; klen];
                        for (&dst_idx, val) in shape
                            .eval_to_sorted
                            .iter()
                            .zip(st.stack.drain(start..))
                        {
                            v[dst_idx] = val;
                        }
                        v
                    };
                    st.stack.push(Value::record_map(RecordMap::from_shaped(
                        shape.keys.clone(),
                        vals,
                    )));
                }
            }
            Op::NewRecord => {
                st.stack.push(Value::record_map(RecordMap::new()));
            }
            Op::RecordSetField(sid) => {
                let val = st.stack.pop().unwrap();
                let key = strings[sid as usize].clone();
                if let Some(Value::Record(m)) = st.stack.last_mut() {
                    if let Some(p) = st.profiler.as_deref_mut() {
                        if Rc::strong_count(m) > 1 {
                            p.cow_record_clones += 1;
                        }
                    }
                    Rc::make_mut(m).insert(key, val);
                }
            }
            Op::RecordSpread => {
                let spread_val = st.stack.pop().unwrap();
                match spread_val {
                    Value::Record(other) => {
                        if let Some(Value::Record(m)) = st.stack.last_mut() {
                            if let Some(p) = st.profiler.as_deref_mut() {
                                if Rc::strong_count(m) > 1 {
                                    p.cow_record_clones += 1;
                                }
                            }
                            let dst = Rc::make_mut(m);
                            for (k, v) in other.iter() {
                                dst.insert(k.clone(), v.clone());
                            }
                        }
                    }
                    other => {
                        return fault_at(
                            compiled, st, min_depth, chunk_id, locals_base, op_ip,
                            "TYP011",
                            format!("record spread '...expr' expects record, got {}", other.type_name()),
                            None,
                        );
                    }
                }
            }
            Op::ConcatFStr(n) => {
                let start = st.stack.len() - n as usize;
                let mut out = String::new();
                for v in st.stack.drain(start..) {
                    match &v {
                        Value::Str(s) | Value::Path(s) => out.push_str(s),
                        Value::Bytes(b) => out.push_str(&base64_encode(b.as_slice())),
                        Value::None => out.push_str("none"),
                        Value::Handle(_) => out.push_str(&v.to_display_string()),
                        other => out.push_str(&other.to_json().to_string()),
                    }
                }
                st.stack.push(Value::from_string(out));
            }
            Op::MakeVariant { tag, has_payload } => {
                let payload = if has_payload {
                    Some(st.stack.pop().unwrap())
                } else {
                    None
                };
                let tag_arc = strings[tag as usize].clone();
                st.stack.push(Value::variant(tag_arc, payload));
            }

            Op::GetLen => {
                let tv = st.stack.pop().unwrap();
                let res = match tv {
                    Value::List(xs) => Value::Int(xs.len() as i64),
                    Value::Bytes(b) => Value::Int(b.len() as i64),
                    Value::Record(m) => {
                        if let Some(v) = m.get("len") {
                            v.clone()
                        } else {
                            Value::Int(m.len() as i64)
                        }
                    }
                    Value::Str(s) | Value::Path(s) => {
                        let len = if s.is_ascii() { s.len() } else { s.chars().count() };
                        Value::Int(len as i64)
                    }
                    other => {
                        return fault_at(
                            compiled, st, min_depth, chunk_id, locals_base, op_ip,
                            "FLD003", format!("cannot access '.len' on {}", other.type_name()), None,
                        );
                    }
                };
                st.stack.push(res);
            }
            Op::GetField(sid) => {
                let tv = st.stack.pop().unwrap();
                let field_arc = &strings[sid as usize];
                let field = field_arc.as_ref();
                let res = match tv {
                    Value::Record(m) => {
                        if let Some(v) = m.get_rc(field_arc) {
                            v.clone()
                        } else if field == "len" {
                            Value::Int(m.len() as i64)
                        } else {
                            return fault_at(
                                compiled, st, min_depth, chunk_id, locals_base, op_ip,
                                "FLD002", format!("record has no field '{}'", field), None,
                            );
                        }
                    }
                    Value::List(xs) if field == "len" => Value::Int(xs.len() as i64),
                    Value::Bytes(b) if field == "len" => Value::Int(b.len() as i64),
                    Value::Str(s) | Value::Path(s) if field == "len" => {
                        let len = if s.is_ascii() { s.len() } else { s.chars().count() };
                        Value::Int(len as i64)
                    }
                    Value::Err(e) if field == "code" => Value::from_string(e.code),
                    Value::Err(e) if field == "detail" => e.detail.unwrap_or(Value::None),
                    other => {
                        return fault_at(
                            compiled, st, min_depth, chunk_id, locals_base, op_ip,
                            "FLD003", format!("cannot access '.{}' on {}", field, other.type_name()), None,
                        );
                    }
                };
                st.stack.push(res);
            }
            Op::IndexGet => {
                let iv = st.stack.pop().unwrap();
                let tv = st.stack.pop().unwrap();
                match (tv, iv) {
                    (Value::List(xs), Value::Int(idx)) => {
                        if idx >= 0 && (idx as usize) < xs.len() {
                            st.stack.push(xs[idx as usize].clone());
                        } else {
                            return fault_at(
                                compiled, st, min_depth, chunk_id, locals_base, op_ip,
                                "IDX001", "index out of bounds", None,
                            );
                        }
                    }
                    (Value::Bytes(b), Value::Int(idx)) => {
                        if idx >= 0 && (idx as usize) < b.len() {
                            st.stack.push(Value::Int(b.as_slice()[idx as usize] as i64));
                        } else {
                            return fault_at(
                                compiled, st, min_depth, chunk_id, locals_base, op_ip,
                                "VM003", "bytes index out of bounds", None,
                            );
                        }
                    }
                    (Value::Str(s) | Value::Path(s), Value::Int(idx)) => {
                        if idx >= 0 {
                            let u = idx as usize;
                            if u < s.len() {
                                if s.as_bytes()[..=u].is_ascii() {
                                    st.stack.push(Value::ascii_char(s.as_bytes()[u]));
                                    continue;
                                }
                                if let Some(ch) = s.chars().nth(u) {
                                    let mut buf = [0u8; 4];
                                    st.stack.push(Value::str(ch.encode_utf8(&mut buf)));
                                    continue;
                                }
                            }
                        }
                        return fault_at(
                            compiled, st, min_depth, chunk_id, locals_base, op_ip,
                            "IDX001", "string index out of bounds", None,
                        );
                    }
                    (Value::Record(m), Value::Str(k) | Value::Path(k)) => {
                        st.stack.push(m.get_rc(&k).cloned().unwrap_or(Value::None));
                    }
                    _ => {
                        return fault_at(
                            compiled, st, min_depth, chunk_id, locals_base, op_ip,
                            "IDX002", "invalid index operation", None,
                        );
                    }
                }
            }
            Op::IndexSet(slot) => {
                let val = st.stack.pop().unwrap();
                let idx_v = st.stack.pop().unwrap();
                match (&mut st.locals[locals_base + slot as usize], idx_v) {
                    (Value::Record(m), Value::Str(k) | Value::Path(k)) => {
                        if let Some(p) = st.profiler.as_deref_mut() {
                            if Rc::strong_count(m) > 1 {
                                p.cow_record_clones += 1;
                            }
                        }
                        Rc::make_mut(m).insert(k, val);
                    }
                    (Value::List(xs), Value::Int(i)) => {
                        if i >= 0 && (i as usize) < xs.len() {
                            if let Some(p) = st.profiler.as_deref_mut() {
                                if Rc::strong_count(xs) > 1 {
                                    p.cow_list_clones += 1;
                                }
                            }
                            Rc::make_mut(xs)[i as usize] = val;
                        } else {
                            return fault_at(
                                compiled, st, min_depth, chunk_id, locals_base, op_ip,
                                "IDX001", "index out of bounds in assignment", None,
                            );
                        }
                    }
                    (Value::Bytes(b), Value::Int(i)) => {
                        if i < 0 || (i as usize) >= b.len() {
                            return fault_at(
                                compiled, st, min_depth, chunk_id, locals_base, op_ip,
                                "VM003", "bytes index out of bounds in assignment", None,
                            );
                        }
                        let byte = match val {
                            Value::Int(n) if (0..=255).contains(&n) => n as u8,
                            Value::Int(n) => {
                                return fault_at(
                                    compiled, st, min_depth, chunk_id, locals_base, op_ip,
                                    "VM002", format!("byte value {} out of range 0..=255", n), None,
                                );
                            }
                            other => {
                                return fault_at(
                                    compiled, st, min_depth, chunk_id, locals_base, op_ip,
                                    "VM002", format!("bytes assignment expects int in 0..=255, got {}", other.type_name()), None,
                                );
                            }
                        };
                        bytes_set_in_place(b, i as usize, byte);
                    }
                    _ => {
                        return fault_at(
                            compiled, st, min_depth, chunk_id, locals_base, op_ip,
                            "IDX002", "invalid index assignment target or key", None,
                        );
                    }
                }
            }
            Op::LocalPush(slot) => {
                let val = st.stack.pop().unwrap();
                match &mut st.locals[locals_base + slot as usize] {
                    Value::List(xs) => {
                        if let Some(p) = st.profiler.as_deref_mut() {
                            if Rc::strong_count(xs) > 1 {
                                p.cow_list_clones += 1;
                            }
                        }
                        Rc::make_mut(xs).push(val);
                    }
                    Value::Bytes(b) => {
                        let byte = match val {
                            Value::Int(n) if (0..=255).contains(&n) => n as u8,
                            Value::Int(n) => {
                                return fault_at(
                                    compiled, st, min_depth, chunk_id, locals_base, op_ip,
                                    "VM002", format!("byte value {} out of range 0..=255", n), None,
                                );
                            }
                            other => {
                                return fault_at(
                                    compiled, st, min_depth, chunk_id, locals_base, op_ip,
                                    "VM002", format!("bytes.push expects int in 0..=255, got {}", other.type_name()), None,
                                );
                            }
                        };
                        bytes_push_in_place(b, byte);
                    }
                    _ => {
                        let target = compiled.chunks[chunk_id as usize].var_name_at(slot, op_ip).to_string();
                        return fault_at(
                            compiled, st, min_depth, chunk_id, locals_base, op_ip,
                            "TYP005", format!("'{}.push' expects list", target), None,
                        );
                    }
                }
            }
            Op::LocalPop(slot) => match &mut st.locals[locals_base + slot as usize] {
                Value::List(xs) => {
                    if let Some(p) = st.profiler.as_deref_mut() {
                        if Rc::strong_count(xs) > 1 {
                            p.cow_list_clones += 1;
                        }
                    }
                    let v = Rc::make_mut(xs).pop().unwrap_or(Value::None);
                    st.stack.push(v);
                }
                Value::Bytes(b) => {
                    let v = match bytes_pop_in_place(b) {
                        Some(byte) => Value::Int(byte as i64),
                        None => Value::None,
                    };
                    st.stack.push(v);
                }
                _ => {
                    let target = compiled.chunks[chunk_id as usize].var_name_at(slot, op_ip).to_string();
                    return fault_at(
                        compiled, st, min_depth, chunk_id, locals_base, op_ip,
                        "TYP005", format!("'{}.pop' expects list", target), None,
                    );
                }
            },
            Op::LocalRemove(slot) => {
                let kv = st.stack.pop().unwrap();
                match (&mut st.locals[locals_base + slot as usize], kv) {
                    (Value::Record(m), Value::Str(k) | Value::Path(k)) => {
                        if let Some(p) = st.profiler.as_deref_mut() {
                            if Rc::strong_count(m) > 1 {
                                p.cow_record_clones += 1;
                            }
                        }
                        let removed = Rc::make_mut(m).remove(k.as_ref()).unwrap_or(Value::None);
                        st.stack.push(removed);
                    }
                    (Value::Record(_), other) => {
                        let target = compiled.chunks[chunk_id as usize].var_name_at(slot, op_ip).to_string();
                        return fault_at(
                            compiled, st, min_depth, chunk_id, locals_base, op_ip,
                            "IDX002",
                            format!("'{}.remove' expects str key, got {}", target, other.type_name()),
                            None,
                        );
                    }
                    _ => {
                        let target = compiled.chunks[chunk_id as usize].var_name_at(slot, op_ip).to_string();
                        return fault_at(
                            compiled, st, min_depth, chunk_id, locals_base, op_ip,
                            "TYP005", format!("'{}.remove' expects record/map", target), None,
                        );
                    }
                }
            }
            Op::PathAssign { slot, path_id } => {
                let val = st.stack.pop().unwrap();
                let desc = &compiled.mut_paths[path_id as usize];
                let (&last_seg, parent_segs) = desc.segs.split_last().expect("PathAssign with empty path");
                let last_idx = if matches!(last_seg, PathSegDesc::Index) {
                    Some(st.stack.pop().unwrap())
                } else {
                    None
                };
                let parent_idx_n = desc.num_indices as usize - usize::from(last_idx.is_some());
                let parent_indices: Vec<Value> = if parent_idx_n == 0 {
                    Vec::new()
                } else {
                    let start = st.stack.len() - parent_idx_n;
                    st.stack.drain(start..).collect()
                };
                let parent = match descend_mut_path(
                    &mut st.locals[locals_base + slot as usize],
                    parent_segs,
                    &parent_indices,
                    strings,
                    &mut st.profiler,
                ) {
                    Ok(v) => v,
                    Err((code, msg)) => {
                        return fault_at(
                            compiled, st, min_depth, chunk_id, locals_base, op_ip,
                            code, msg, None,
                        );
                    }
                };
                match last_seg {
                    PathSegDesc::Field(sid) => {
                        let field_arc = &strings[sid as usize];
                        match parent {
                            Value::Record(m) => {
                                if let Some(p) = st.profiler.as_deref_mut() {
                                    if Rc::strong_count(m) > 1 {
                                        p.cow_record_clones += 1;
                                    }
                                }
                                Rc::make_mut(m).insert(field_arc.clone(), val);
                            }
                            other => {
                                let ty = other.type_name();
                                return fault_at(
                                    compiled, st, min_depth, chunk_id, locals_base, op_ip,
                                    "FLD003", format!("cannot assign '.{}' on {}", field_arc, ty), None,
                                );
                            }
                        }
                    }
                    PathSegDesc::Index => {
                        let idx_v = last_idx.unwrap();
                        match (parent, idx_v) {
                            (Value::Record(m), Value::Str(k) | Value::Path(k)) => {
                                if let Some(p) = st.profiler.as_deref_mut() {
                                    if Rc::strong_count(m) > 1 {
                                        p.cow_record_clones += 1;
                                    }
                                }
                                Rc::make_mut(m).insert(k, val);
                            }
                            (Value::List(xs), Value::Int(i)) => {
                                if i >= 0 && (i as usize) < xs.len() {
                                    if let Some(p) = st.profiler.as_deref_mut() {
                                        if Rc::strong_count(xs) > 1 {
                                            p.cow_list_clones += 1;
                                        }
                                    }
                                    Rc::make_mut(xs)[i as usize] = val;
                                } else {
                                    return fault_at(
                                        compiled, st, min_depth, chunk_id, locals_base, op_ip,
                                        "IDX001", "index out of bounds in assignment", None,
                                    );
                                }
                            }
                            (Value::Bytes(b), Value::Int(i)) => {
                                if i < 0 || (i as usize) >= b.len() {
                                    return fault_at(
                                        compiled, st, min_depth, chunk_id, locals_base, op_ip,
                                        "VM003", "bytes index out of bounds in assignment", None,
                                    );
                                }
                                let byte = match val {
                                    Value::Int(n) if (0..=255).contains(&n) => n as u8,
                                    Value::Int(n) => {
                                        return fault_at(
                                            compiled, st, min_depth, chunk_id, locals_base, op_ip,
                                            "VM002", format!("byte value {} out of range 0..=255", n), None,
                                        );
                                    }
                                    other => {
                                        return fault_at(
                                            compiled, st, min_depth, chunk_id, locals_base, op_ip,
                                            "VM002", format!("bytes assignment expects int in 0..=255, got {}", other.type_name()), None,
                                        );
                                    }
                                };
                                bytes_set_in_place(b, i as usize, byte);
                            }
                            _ => {
                                return fault_at(
                                    compiled, st, min_depth, chunk_id, locals_base, op_ip,
                                    "IDX002", "invalid index assignment target or key", None,
                                );
                            }
                        }
                    }
                }
            }
            Op::PathPush { slot, path_id } => {
                let val = st.stack.pop().unwrap();
                let desc = &compiled.mut_paths[path_id as usize];
                let idx_n = desc.num_indices as usize;
                let indices: Vec<Value> = if idx_n == 0 {
                    Vec::new()
                } else {
                    let start = st.stack.len() - idx_n;
                    st.stack.drain(start..).collect()
                };
                let leaf = match descend_mut_path(
                    &mut st.locals[locals_base + slot as usize],
                    &desc.segs,
                    &indices,
                    strings,
                    &mut st.profiler,
                ) {
                    Ok(v) => v,
                    Err((code, msg)) => {
                        return fault_at(
                            compiled, st, min_depth, chunk_id, locals_base, op_ip,
                            code, msg, None,
                        );
                    }
                };
                match leaf {
                    Value::List(xs) => {
                        if let Some(p) = st.profiler.as_deref_mut() {
                            if Rc::strong_count(xs) > 1 {
                                p.cow_list_clones += 1;
                            }
                        }
                        Rc::make_mut(xs).push(val);
                    }
                    Value::Bytes(b) => {
                        let byte = match val {
                            Value::Int(n) if (0..=255).contains(&n) => n as u8,
                            Value::Int(n) => {
                                return fault_at(
                                    compiled, st, min_depth, chunk_id, locals_base, op_ip,
                                    "VM002", format!("byte value {} out of range 0..=255", n), None,
                                );
                            }
                            other => {
                                return fault_at(
                                    compiled, st, min_depth, chunk_id, locals_base, op_ip,
                                    "VM002", format!("bytes.push expects int in 0..=255, got {}", other.type_name()), None,
                                );
                            }
                        };
                        bytes_push_in_place(b, byte);
                    }
                    _ => {
                        let target = compiled.chunks[chunk_id as usize].var_name_at(slot, op_ip).to_string();
                        return fault_at(
                            compiled, st, min_depth, chunk_id, locals_base, op_ip,
                            "TYP005", format!("'{}.push' expects list", target), None,
                        );
                    }
                }
            }
            Op::PathPop { slot, path_id } => {
                let desc = &compiled.mut_paths[path_id as usize];
                let idx_n = desc.num_indices as usize;
                let indices: Vec<Value> = if idx_n == 0 {
                    Vec::new()
                } else {
                    let start = st.stack.len() - idx_n;
                    st.stack.drain(start..).collect()
                };
                let leaf = match descend_mut_path(
                    &mut st.locals[locals_base + slot as usize],
                    &desc.segs,
                    &indices,
                    strings,
                    &mut st.profiler,
                ) {
                    Ok(v) => v,
                    Err((code, msg)) => {
                        return fault_at(
                            compiled, st, min_depth, chunk_id, locals_base, op_ip,
                            code, msg, None,
                        );
                    }
                };
                match leaf {
                    Value::List(xs) => {
                        if let Some(p) = st.profiler.as_deref_mut() {
                            if Rc::strong_count(xs) > 1 {
                                p.cow_list_clones += 1;
                            }
                        }
                        let v = Rc::make_mut(xs).pop().unwrap_or(Value::None);
                        st.stack.push(v);
                    }
                    Value::Bytes(b) => {
                        let v = match bytes_pop_in_place(b) {
                            Some(byte) => Value::Int(byte as i64),
                            None => Value::None,
                        };
                        st.stack.push(v);
                    }
                    _ => {
                        let target = compiled.chunks[chunk_id as usize].var_name_at(slot, op_ip).to_string();
                        return fault_at(
                            compiled, st, min_depth, chunk_id, locals_base, op_ip,
                            "TYP005", format!("'{}.pop' expects list or bytes", target), None,
                        );
                    }
                }
            }
            Op::PathRemove { slot, path_id } => {
                let kv = st.stack.pop().unwrap();
                let desc = &compiled.mut_paths[path_id as usize];
                let idx_n = desc.num_indices as usize;
                let indices: Vec<Value> = if idx_n == 0 {
                    Vec::new()
                } else {
                    let start = st.stack.len() - idx_n;
                    st.stack.drain(start..).collect()
                };
                let leaf = match descend_mut_path(
                    &mut st.locals[locals_base + slot as usize],
                    &desc.segs,
                    &indices,
                    strings,
                    &mut st.profiler,
                ) {
                    Ok(v) => v,
                    Err((code, msg)) => {
                        return fault_at(
                            compiled, st, min_depth, chunk_id, locals_base, op_ip,
                            code, msg, None,
                        );
                    }
                };
                match (leaf, kv) {
                    (Value::Record(m), Value::Str(k) | Value::Path(k)) => {
                        if let Some(p) = st.profiler.as_deref_mut() {
                            if Rc::strong_count(m) > 1 {
                                p.cow_record_clones += 1;
                            }
                        }
                        let removed = Rc::make_mut(m).remove(k.as_ref()).unwrap_or(Value::None);
                        st.stack.push(removed);
                    }
                    (Value::Record(_), other) => {
                        let target = compiled.chunks[chunk_id as usize].var_name_at(slot, op_ip).to_string();
                        return fault_at(
                            compiled, st, min_depth, chunk_id, locals_base, op_ip,
                            "IDX002",
                            format!("'{}.remove' expects str key, got {}", target, other.type_name()),
                            None,
                        );
                    }
                    _ => {
                        let target = compiled.chunks[chunk_id as usize].var_name_at(slot, op_ip).to_string();
                        return fault_at(
                            compiled, st, min_depth, chunk_id, locals_base, op_ip,
                            "TYP005", format!("'{}.remove' expects record/map", target), None,
                        );
                    }
                }
            }
            Op::Slice(flags) => {
                let end_val = if (flags & 2) != 0 { Some(st.stack.pop().unwrap()) } else { None };
                let start_val = if (flags & 1) != 0 { Some(st.stack.pop().unwrap()) } else { None };
                let tv = st.stack.pop().unwrap();
                let start_i = match start_val {
                    Some(Value::Int(n)) => Some(n),
                    Some(other) => {
                        return fault_at(
                            compiled, st, min_depth, chunk_id, locals_base, op_ip,
                            "IDX002", format!("slice start expects int, got {}", other.type_name()), None,
                        );
                    }
                    None => None,
                };
                let end_i = match end_val {
                    Some(Value::Int(n)) => Some(n),
                    Some(other) => {
                        return fault_at(
                            compiled, st, min_depth, chunk_id, locals_base, op_ip,
                            "IDX002", format!("slice end expects int, got {}", other.type_name()), None,
                        );
                    }
                    None => None,
                };
                if !matches!(tv, Value::List(_) | Value::Str(_) | Value::Path(_) | Value::Bytes(_)) {
                    return fault_at(
                        compiled, st, min_depth, chunk_id, locals_base, op_ip,
                        "IDX002", format!("cannot slice {}", tv.type_name()), None,
                    );
                }
                st.stack.push(slice_value(tv, start_i, end_i));
            }

            Op::Not => {
                let v = st.stack.pop().unwrap();
                match v {
                    Value::Bool(b) => st.stack.push(Value::Bool(!b)),
                    other => {
                        return fault_at(
                            compiled, st, min_depth, chunk_id, locals_base, op_ip,
                            "TYP002", format!("invalid unary op on {}", other.type_name()), None,
                        );
                    }
                }
            }
            Op::Neg => {
                let v = st.stack.pop().unwrap();
                match v {
                    Value::Int(n) => match n.checked_neg() {
                        Some(nv) => st.stack.push(Value::Int(nv)),
                        None => {
                            return fault_at(
                                compiled, st, min_depth, chunk_id, locals_base, op_ip,
                                "OVF001", "integer negation overflow", None,
                            );
                        }
                    },
                    Value::Float(f) => st.stack.push(Value::Float(-f)),
                    other => {
                        return fault_at(
                            compiled, st, min_depth, chunk_id, locals_base, op_ip,
                            "TYP002", format!("invalid unary op on {}", other.type_name()), None,
                        );
                    }
                }
            }
            Op::BitNot => {
                let v = st.stack.pop().unwrap();
                match v {
                    Value::Int(n) => st.stack.push(Value::Int(!n)),
                    other => {
                        return fault_at(
                            compiled, st, min_depth, chunk_id, locals_base, op_ip,
                            "VM002", format!("bitwise '~' expects int, got {}", other.type_name()), None,
                        );
                    }
                }
            }
            Op::Add => {
                let r = st.stack.pop().unwrap();
                let l = st.stack.pop().unwrap();
                let res = match (l, r) {
                    (Value::Int(a), Value::Int(b)) => match a.checked_add(b) {
                        Some(v) => Value::Int(v),
                        None => {
                            return fault_at(
                                compiled, st, min_depth, chunk_id, locals_base, op_ip,
                                "OVF001", "integer addition overflow", None,
                            );
                        }
                    },
                    (Value::Float(a), Value::Float(b)) => Value::Float(a + b),
                    (Value::Int(a), Value::Float(b)) => Value::Float(a as f64 + b),
                    (Value::Float(a), Value::Int(b)) => Value::Float(a + b as f64),
                    (Value::Str(a) | Value::Path(a), Value::Str(b) | Value::Path(b)) => {
                        if a.is_empty() {
                            Value::Str(b)
                        } else if b.is_empty() {
                            Value::Str(a)
                        } else {
                            let mut out = String::with_capacity(a.len() + b.len());
                            out.push_str(&a);
                            out.push_str(&b);
                            Value::from_string(out)
                        }
                    }
                    (Value::List(mut a), Value::List(b)) => {
                        if b.is_empty() {
                            Value::List(a)
                        } else if a.is_empty() {
                            Value::List(b)
                        } else if let Some(va) = Rc::get_mut(&mut a) {
                            match Rc::try_unwrap(b) {
                                Ok(vb) => va.extend(vb),
                                Err(rb) => va.extend(rb.iter().cloned()),
                            }
                            Value::List(a)
                        } else {
                            let mut out = Vec::with_capacity(a.len() + b.len());
                            out.extend(a.iter().cloned());
                            out.extend(b.iter().cloned());
                            Value::list(out)
                        }
                    }
                    (Value::Bytes(a), Value::Bytes(b)) => Value::Bytes(bytes_concat(a, b)),
                    (a, b) => {
                        return fault_at(
                            compiled, st, min_depth, chunk_id, locals_base, op_ip,
                            "TYP010", format!("cannot add {} and {}", a.type_name(), b.type_name()), None,
                        );
                    }
                };
                st.stack.push(res);
            }
            Op::Sub => {
                let r = st.stack.pop().unwrap();
                let l = st.stack.pop().unwrap();
                let res = match (l, r) {
                    (Value::Int(a), Value::Int(b)) => match a.checked_sub(b) {
                        Some(v) => Value::Int(v),
                        None => {
                            return fault_at(
                                compiled, st, min_depth, chunk_id, locals_base, op_ip,
                                "OVF001", "integer subtraction overflow", None,
                            );
                        }
                    },
                    (a, b) if a.as_float().is_some() && b.as_float().is_some() => {
                        Value::Float(a.as_float().unwrap() - b.as_float().unwrap())
                    }
                    _ => {
                        return fault_at(
                            compiled, st, min_depth, chunk_id, locals_base, op_ip,
                            "TYP010", "invalid '-' operands", None,
                        );
                    }
                };
                st.stack.push(res);
            }
            Op::Mul => {
                let r = st.stack.pop().unwrap();
                let l = st.stack.pop().unwrap();
                let res = match (l, r) {
                    (Value::Int(a), Value::Int(b)) => match a.checked_mul(b) {
                        Some(v) => Value::Int(v),
                        None => {
                            return fault_at(
                                compiled, st, min_depth, chunk_id, locals_base, op_ip,
                                "OVF001", "integer multiplication overflow", None,
                            );
                        }
                    },
                    (a, b) if a.as_float().is_some() && b.as_float().is_some() => {
                        Value::Float(a.as_float().unwrap() * b.as_float().unwrap())
                    }
                    _ => {
                        return fault_at(
                            compiled, st, min_depth, chunk_id, locals_base, op_ip,
                            "TYP010", "invalid '*' operands", None,
                        );
                    }
                };
                st.stack.push(res);
            }
            Op::Div => {
                let r = st.stack.pop().unwrap();
                let l = st.stack.pop().unwrap();
                let res = match (l, r) {
                    (Value::Int(_), Value::Int(0)) => {
                        return fault_at(
                            compiled, st, min_depth, chunk_id, locals_base, op_ip,
                            "DIV001", "division by zero", None,
                        );
                    }
                    (Value::Int(a), Value::Int(b)) => match a.checked_div(b) {
                        Some(v) => Value::Int(v),
                        None => {
                            return fault_at(
                                compiled, st, min_depth, chunk_id, locals_base, op_ip,
                                "OVF001", "integer division overflow", None,
                            );
                        }
                    },
                    (a, b) if a.as_float().is_some() && b.as_float().is_some() => {
                        let bv = b.as_float().unwrap();
                        if bv == 0.0 {
                            return fault_at(
                                compiled, st, min_depth, chunk_id, locals_base, op_ip,
                                "DIV001", "division by zero", None,
                            );
                        }
                        Value::Float(a.as_float().unwrap() / bv)
                    }
                    _ => {
                        return fault_at(
                            compiled, st, min_depth, chunk_id, locals_base, op_ip,
                            "TYP010", "invalid '/' operands", None,
                        );
                    }
                };
                st.stack.push(res);
            }
            Op::Mod => {
                let r = st.stack.pop().unwrap();
                let l = st.stack.pop().unwrap();
                let res = match (l, r) {
                    (Value::Int(_), Value::Int(0)) => {
                        return fault_at(
                            compiled, st, min_depth, chunk_id, locals_base, op_ip,
                            "DIV001", "modulo by zero", None,
                        );
                    }
                    (Value::Int(a), Value::Int(b)) => match a.checked_rem(b) {
                        Some(v) => Value::Int(v),
                        None => {
                            return fault_at(
                                compiled, st, min_depth, chunk_id, locals_base, op_ip,
                                "OVF001", "integer modulo overflow", None,
                            );
                        }
                    },
                    _ => {
                        return fault_at(
                            compiled, st, min_depth, chunk_id, locals_base, op_ip,
                            "TYP010", "invalid '%' operands", None,
                        );
                    }
                };
                st.stack.push(res);
            }
            Op::BitAnd => {
                let r = st.stack.pop().unwrap();
                let l = st.stack.pop().unwrap();
                match (l, r) {
                    (Value::Int(a), Value::Int(b)) => st.stack.push(Value::Int(a & b)),
                    (a, b) => {
                        return fault_at(
                            compiled, st, min_depth, chunk_id, locals_base, op_ip,
                            "VM002", format!("bitwise '&' expects int operands, got {} and {}", a.type_name(), b.type_name()), None,
                        );
                    }
                }
            }
            Op::BitOr => {
                let r = st.stack.pop().unwrap();
                let l = st.stack.pop().unwrap();
                match (l, r) {
                    (Value::Int(a), Value::Int(b)) => st.stack.push(Value::Int(a | b)),
                    (a, b) => {
                        return fault_at(
                            compiled, st, min_depth, chunk_id, locals_base, op_ip,
                            "VM002", format!("bitwise '|' expects int operands, got {} and {}", a.type_name(), b.type_name()), None,
                        );
                    }
                }
            }
            Op::BitXor => {
                let r = st.stack.pop().unwrap();
                let l = st.stack.pop().unwrap();
                match (l, r) {
                    (Value::Int(a), Value::Int(b)) => st.stack.push(Value::Int(a ^ b)),
                    (a, b) => {
                        return fault_at(
                            compiled, st, min_depth, chunk_id, locals_base, op_ip,
                            "VM002", format!("bitwise '^' expects int operands, got {} and {}", a.type_name(), b.type_name()), None,
                        );
                    }
                }
            }
            Op::Shl => {
                let r = st.stack.pop().unwrap();
                let l = st.stack.pop().unwrap();
                match (l, r) {
                    (Value::Int(a), Value::Int(b)) => {
                        if !(0..64).contains(&b) {
                            return fault_at(
                                compiled, st, min_depth, chunk_id, locals_base, op_ip,
                                "OVF001", "shift count out of range (0..63)", None,
                            );
                        }
                        st.stack.push(Value::Int(((a as u64) << (b as u32)) as i64));
                    }
                    (a, b) => {
                        return fault_at(
                            compiled, st, min_depth, chunk_id, locals_base, op_ip,
                            "VM002", format!("bitwise '<<' expects int operands, got {} and {}", a.type_name(), b.type_name()), None,
                        );
                    }
                }
            }
            Op::Shr => {
                let r = st.stack.pop().unwrap();
                let l = st.stack.pop().unwrap();
                match (l, r) {
                    (Value::Int(a), Value::Int(b)) => {
                        if !(0..64).contains(&b) {
                            return fault_at(
                                compiled, st, min_depth, chunk_id, locals_base, op_ip,
                                "OVF001", "shift count out of range (0..63)", None,
                            );
                        }
                        st.stack.push(Value::Int(a >> (b as u32)));
                    }
                    (a, b) => {
                        return fault_at(
                            compiled, st, min_depth, chunk_id, locals_base, op_ip,
                            "VM002", format!("bitwise '>>' expects int operands, got {} and {}", a.type_name(), b.type_name()), None,
                        );
                    }
                }
            }
            Op::Eq => {
                let r = st.stack.pop().unwrap();
                let l = st.stack.pop().unwrap();
                st.stack.push(Value::Bool(l.eq_val(&r)));
            }
            Op::Ne => {
                let r = st.stack.pop().unwrap();
                let l = st.stack.pop().unwrap();
                st.stack.push(Value::Bool(!l.eq_val(&r)));
            }
            Op::Lt => {
                let r = st.stack.pop().unwrap();
                let l = st.stack.pop().unwrap();
                st.stack.push(Value::Bool(cmp_values(&l, &r).is_lt()));
            }
            Op::Le => {
                let r = st.stack.pop().unwrap();
                let l = st.stack.pop().unwrap();
                st.stack.push(Value::Bool(cmp_values(&l, &r).is_le()));
            }
            Op::Gt => {
                let r = st.stack.pop().unwrap();
                let l = st.stack.pop().unwrap();
                st.stack.push(Value::Bool(cmp_values(&l, &r).is_gt()));
            }
            Op::Ge => {
                let r = st.stack.pop().unwrap();
                let l = st.stack.pop().unwrap();
                st.stack.push(Value::Bool(cmp_values(&l, &r).is_ge()));
            }

            Op::Jump(target) => {
                ip = target as usize;
            }
            Op::JumpUnwind { target, stack_depth, err_pops } => {
                let sb = st.frames.last().unwrap().stack_base;
                st.stack.truncate(sb + stack_depth as usize);
                for _ in 0..err_pops {
                    st.err_handlers.pop();
                }
                ip = target as usize;
            }
            Op::JumpIfFalseIf(target) => match st.stack.pop().unwrap() {
                Value::Bool(true) => {}
                Value::Bool(false) => ip = target as usize,
                other => {
                    return fault_at(
                        compiled, st, min_depth, chunk_id, locals_base, op_ip,
                        "TYP004",
                        format!("if condition requires bool, got {}", other.type_name()),
                        Some("Dado forbids implicit truthiness; compare explicitly".into()),
                    );
                }
            },
            Op::JumpIfFalseWhile(target) => match st.stack.pop().unwrap() {
                Value::Bool(true) => {}
                Value::Bool(false) => ip = target as usize,
                other => {
                    return fault_at(
                        compiled, st, min_depth, chunk_id, locals_base, op_ip,
                        "TYP004",
                        format!("while condition requires bool, got {}", other.type_name()),
                        None,
                    );
                }
            },
            Op::JumpIfFalseAnd(target) => match st.stack.last().unwrap() {
                Value::Bool(false) => ip = target as usize,
                Value::Bool(true) => {
                    st.stack.pop();
                }
                other => {
                    let ty = other.type_name();
                    return fault_at(
                        compiled, st, min_depth, chunk_id, locals_base, op_ip,
                        "TYP003", format!("'&&' requires bool, got {}", ty), None,
                    );
                }
            },
            Op::JumpIfTrueOr(target) => match st.stack.last().unwrap() {
                Value::Bool(true) => ip = target as usize,
                Value::Bool(false) => {
                    st.stack.pop();
                }
                other => {
                    let ty = other.type_name();
                    return fault_at(
                        compiled, st, min_depth, chunk_id, locals_base, op_ip,
                        "TYP003", format!("'||' requires bool, got {}", ty), None,
                    );
                }
            },
            Op::AssertBoolAnd => {
                if !matches!(st.stack.last().unwrap(), Value::Bool(_)) {
                    let ty = st.stack.last().unwrap().type_name();
                    return fault_at(
                        compiled, st, min_depth, chunk_id, locals_base, op_ip,
                        "TYP003", format!("'&&' requires bool, got {}", ty), None,
                    );
                }
            }
            Op::AssertBoolOr => {
                if !matches!(st.stack.last().unwrap(), Value::Bool(_)) {
                    let ty = st.stack.last().unwrap().type_name();
                    return fault_at(
                        compiled, st, min_depth, chunk_id, locals_base, op_ip,
                        "TYP003", format!("'||' requires bool, got {}", ty), None,
                    );
                }
            }
            Op::JumpIfNotNone(target) => {
                if matches!(st.stack.last().unwrap(), Value::None) {
                    st.stack.pop();
                } else {
                    ip = target as usize;
                }
            }

            Op::Tick => {
                st.steps += 1;
                if st.steps > MAX_STEPS {
                    return fault_at(
                        compiled, st, min_depth, chunk_id, locals_base, op_ip,
                        "VM005", format!("execution exceeded {} step limit", MAX_STEPS),
                        Some("check for infinite 'while' loop".into()),
                    );
                }
            }
            Op::ForInit(base_slot) => {
                let iter_v = st.stack.pop().unwrap();
                match iter_v {
                    Value::List(_) | Value::Bytes(_) => {
                        st.locals[locals_base + base_slot as usize] = iter_v;
                        st.locals[locals_base + base_slot as usize + 1] = Value::Int(0);
                    }
                    other => {
                        return fault_at(
                            compiled, st, min_depth, chunk_id, locals_base, op_ip,
                            "TYP001", format!("for loop expects list or bytes, got {}", other.type_name()), None,
                        );
                    }
                }
            }
            Op::ForNext { base_slot, end_ip } => {
                st.steps += 1;
                if st.steps > MAX_STEPS {
                    return fault_at(
                        compiled, st, min_depth, chunk_id, locals_base, op_ip,
                        "VM005", format!("execution exceeded {} step limit", MAX_STEPS),
                        Some("check for infinite 'while' loop".into()),
                    );
                }
                let idx_slot = locals_base + base_slot as usize + 1;
                let idx = match st.locals[idx_slot] {
                    Value::Int(n) => n as usize,
                    _ => unreachable!(),
                };
                let next_item = match &st.locals[locals_base + base_slot as usize] {
                    Value::List(xs) => xs.get(idx).cloned(),
                    Value::Bytes(b) => b.as_slice().get(idx).map(|&byte| Value::Int(byte as i64)),
                    _ => None,
                };
                if let Some(item) = next_item {
                    st.locals[idx_slot] = Value::Int((idx + 1) as i64);
                    st.locals[locals_base + base_slot as usize + 2] = item;
                } else {
                    st.locals[locals_base + base_slot as usize] = Value::None;
                    ip = end_ip as usize;
                }
            }

            Op::MatchStrTable { table_id, default_ip } => {
                let hit = match st.stack.last().unwrap() {
                    Value::Str(s) | Value::Path(s) => {
                        compiled.str_tables[table_id as usize].get(s.as_ref()).copied()
                    }
                    _ => None,
                };
                if let Some(arm_ip) = hit {
                    st.stack.pop();
                    ip = arm_ip as usize;
                } else {
                    ip = default_ip as usize;
                }
            }
            Op::MatchNone(miss_ip) => {
                if matches!(st.stack.last().unwrap(), Value::None) {
                    st.stack.pop();
                } else {
                    ip = miss_ip as usize;
                }
            }
            Op::MatchBool { val, miss_ip } => {
                if matches!(st.stack.last().unwrap(), Value::Bool(b) if *b == val) {
                    st.stack.pop();
                } else {
                    ip = miss_ip as usize;
                }
            }
            Op::MatchInt { const_idx, miss_ip } => {
                let target = match consts[const_idx as usize] {
                    Value::Int(n) => n,
                    _ => unreachable!(),
                };
                if matches!(st.stack.last().unwrap(), Value::Int(v) if *v == target) {
                    st.stack.pop();
                } else {
                    ip = miss_ip as usize;
                }
            }
            Op::MatchStr { str_id, miss_ip } => {
                let target = &strings[str_id as usize];
                let matched = match st.stack.last().unwrap() {
                    Value::Str(s) | Value::Path(s) => {
                        Rc::ptr_eq(s, target) || s.as_ref() == target.as_ref()
                    }
                    _ => false,
                };
                if matched {
                    st.stack.pop();
                } else {
                    ip = miss_ip as usize;
                }
            }
            Op::MatchOk { slot, miss_ip } => {
                if matches!(st.stack.last().unwrap(), Value::Ok(_)) {
                    if let Value::Ok(inner) = st.stack.pop().unwrap() {
                        st.locals[locals_base + slot as usize] = *inner;
                    }
                } else {
                    ip = miss_ip as usize;
                }
            }
            Op::MatchErr { slot, miss_ip } => {
                if matches!(st.stack.last().unwrap(), Value::Err(_)) {
                    let ev = st.stack.pop().unwrap();
                    st.locals[locals_base + slot as usize] = ev;
                } else {
                    ip = miss_ip as usize;
                }
            }
            Op::MatchSome { slot, miss_ip } => {
                if !matches!(st.stack.last().unwrap(), Value::None) {
                    let sv = st.stack.pop().unwrap();
                    st.locals[locals_base + slot as usize] = sv;
                } else {
                    ip = miss_ip as usize;
                }
            }
            Op::MatchVariant { tag, has_payload, jump_if_no } => {
                let target = &strings[tag as usize];
                let is_match = match st.stack.last().unwrap() {
                    Value::Variant(vd) => {
                        (Rc::ptr_eq(&vd.tag, target) || vd.tag.as_ref() == target.as_ref())
                            && vd.payload.is_some() == has_payload
                    }
                    Value::Str(s) if !has_payload => {
                        Rc::ptr_eq(s, target) || s.as_ref() == target.as_ref()
                    }
                    Value::Record(m) if has_payload && m.len() == 1 => m.get_rc(target).is_some(),
                    _ => false,
                };
                if is_match {
                    let subj = st.stack.pop().unwrap();
                    if has_payload {
                        let pval = match subj {
                            Value::Variant(vd) => match Rc::try_unwrap(vd) {
                                Ok(inner) => inner.payload.unwrap(),
                                Err(arc) => arc.payload.as_ref().unwrap().clone(),
                            },
                            Value::Record(m) => m.get_rc(target).unwrap().clone(),
                            _ => unreachable!(),
                        };
                        st.stack.push(pval);
                    }
                } else {
                    ip = jump_if_no as usize;
                }
            }
            Op::FaultMatch => {
                return fault_at(
                    compiled, st, min_depth, chunk_id, locals_base, op_ip,
                    "MAT001", "non-exhaustive match", None,
                );
            }

            Op::Try => match st.stack.pop().unwrap() {
                Value::Ok(v) => st.stack.push(*v),
                Value::Err(e) => {
                    let detail_box = e.detail.map(Box::new);
                    if let Some((new_cid, new_ip, new_lb)) = handle_prop_err(st, min_depth) {
                        chunk_id = new_cid;
                        ip = new_ip;
                        locals_base = new_lb;
                        ops = &compiled.chunks[chunk_id as usize].ops;
                    } else {
                        return ExecOutcome::PropErr(e.code, detail_box);
                    }
                }
                other => st.stack.push(other),
            },
            Op::MakeErr(has_detail) => {
                let detail = if has_detail { Some(st.stack.pop().unwrap()) } else { None };
                let code_v = st.stack.pop().unwrap();
                let code = code_v.as_str().unwrap_or("err").to_string();
                st.stack.push(Value::err(code, detail));
            }
            Op::PushErrHandler(catch_ip) => {
                st.err_handlers.push(ErrHandler {
                    frame_depth: st.frames.len(),
                    stack_len: st.stack.len(),
                    catch_ip: catch_ip as usize,
                });
            }
            Op::PopErrHandlerUnwrap(end_ip) => {
                st.err_handlers.pop();
                match st.stack.last().unwrap() {
                    Value::Ok(_) => {
                        if let Value::Ok(inner) = st.stack.pop().unwrap() {
                            st.stack.push(*inner);
                        }
                        ip = end_ip as usize;
                    }
                    Value::Err(_) => {
                        st.stack.pop();
                    }
                    _ => {
                        ip = end_ip as usize;
                    }
                }
            }

            Op::MakeClosure(desc_id) => {
                st.any_closure_created = true;
                let desc = &compiled.closure_descs[desc_id as usize];
                let mut captures = Vec::with_capacity(desc.capture_src_slots.len());
                for &src_slot in &desc.capture_src_slots {
                    captures.push(st.locals[locals_base + src_slot as usize].clone());
                }
                st.stack.push(Value::closure(ClosureData {
                    chunk_id: desc.chunk_id,
                    params: desc.params.clone(),
                    captures,
                    has_try: desc.has_try,
                }));
            }

            Op::CallFnDirect { fn_id, argc } => {
                st.steps += 1;
                if st.steps > MAX_STEPS {
                    return fault_at(
                        compiled, st, min_depth, chunk_id, locals_base, op_ip,
                        "VM005", format!("execution exceeded {} step limit", MAX_STEPS),
                        Some("check for infinite 'while' loop".into()),
                    );
                }
                if st.frames.len() >= MAX_CALL_DEPTH {
                    let fname = compiled.fns[fn_id as usize].name.clone();
                    return fault_at(
                        compiled, st, min_depth, chunk_id, locals_base, op_ip,
                        "VM004",
                        format!("maximum call depth ({}) exceeded in fn '{}'", MAX_CALL_DEPTH, fname),
                        Some("check for infinite recursion".into()),
                    );
                }
                st.frames.last_mut().unwrap().ip = ip;
                let target_chunk = compiled.fns[fn_id as usize].chunk_id;
                let num_locals = compiled.chunks[target_chunk as usize].num_locals as usize;
                let new_lb = st.locals.len();
                match argc {
                    0 => {}
                    1 => {
                        let a0 = st.stack.pop().unwrap();
                        st.locals.push(a0);
                    }
                    2 => {
                        let a1 = st.stack.pop().unwrap();
                        let a0 = st.stack.pop().unwrap();
                        st.locals.push(a0);
                        st.locals.push(a1);
                    }
                    _ => {
                        let arg_start = st.stack.len() - argc as usize;
                        st.locals.extend(st.stack.drain(arg_start..));
                    }
                }
                if num_locals > argc as usize {
                    st.locals.resize(new_lb + num_locals, Value::None);
                }
                st.frames.push(CallFrame {
                    chunk_id: target_chunk,
                    ip: 0,
                    locals_base: new_lb,
                    stack_base: st.stack.len(),
                    scope: RuntimeScope::PureFn,
                    is_closure: false,
                });
                if let Some(p) = st.profiler.as_deref_mut() {
                    p.on_enter(target_chunk);
                }
                chunk_id = target_chunk;
                ip = 0;
                locals_base = new_lb;
                ops = &compiled.chunks[chunk_id as usize].ops;
            }
            Op::CallFnMapped { fn_id, map_id } => {
                st.steps += 1;
                if st.steps > MAX_STEPS {
                    return fault_at(
                        compiled, st, min_depth, chunk_id, locals_base, op_ip,
                        "VM005", format!("execution exceeded {} step limit", MAX_STEPS),
                        Some("check for infinite 'while' loop".into()),
                    );
                }
                if st.frames.len() >= MAX_CALL_DEPTH {
                    let fname = compiled.fns[fn_id as usize].name.clone();
                    return fault_at(
                        compiled, st, min_depth, chunk_id, locals_base, op_ip,
                        "VM004",
                        format!("maximum call depth ({}) exceeded in fn '{}'", MAX_CALL_DEPTH, fname),
                        Some("check for infinite recursion".into()),
                    );
                }
                st.frames.last_mut().unwrap().ip = ip;
                let target_chunk = compiled.fns[fn_id as usize].chunk_id;
                let num_locals = compiled.chunks[target_chunk as usize].num_locals as usize;
                let map = &compiled.fn_arg_maps[map_id as usize];
                let arg_start = st.stack.len() - map.total_pushed as usize;
                let mut pushed: Vec<Value> = st.stack.drain(arg_start..).collect();
                let new_lb = st.locals.len();
                st.locals.resize(new_lb + num_locals, Value::None);
                for (p_idx, src_opt) in map.param_sources.iter().enumerate() {
                    if let Some(src_idx) = src_opt {
                        st.locals[new_lb + p_idx] = if map.move_mask[p_idx] {
                            std::mem::replace(&mut pushed[*src_idx as usize], Value::None)
                        } else {
                            pushed[*src_idx as usize].clone()
                        };
                    }
                }
                st.frames.push(CallFrame {
                    chunk_id: target_chunk,
                    ip: 0,
                    locals_base: new_lb,
                    stack_base: st.stack.len(),
                    scope: RuntimeScope::PureFn,
                    is_closure: false,
                });
                if let Some(p) = st.profiler.as_deref_mut() {
                    p.on_enter(target_chunk);
                }
                chunk_id = target_chunk;
                ip = 0;
                locals_base = new_lb;
                ops = &compiled.chunks[chunk_id as usize].ops;
            }
            Op::CallDynamic(argc) => {
                let callee = st.stack.pop().unwrap();
                let Value::Closure(cd) = callee else {
                    let new_len = st.stack.len() - argc as usize;
                    st.stack.truncate(new_len);
                    return fault_at(
                        compiled, st, min_depth, chunk_id, locals_base, op_ip,
                        "CAL001", "unknown callable target", None,
                    );
                };
                st.steps += 1;
                if st.steps > MAX_STEPS {
                    return fault_at(
                        compiled, st, min_depth, chunk_id, locals_base, op_ip,
                        "VM005", format!("execution exceeded {} step limit", MAX_STEPS),
                        Some("check for infinite 'while' loop".into()),
                    );
                }
                if st.frames.len() >= MAX_CALL_DEPTH {
                    return fault_at(
                        compiled, st, min_depth, chunk_id, locals_base, op_ip,
                        "VM004", format!("maximum call depth ({}) exceeded in closure", MAX_CALL_DEPTH),
                        Some("check for infinite recursion".into()),
                    );
                }
                st.frames.last_mut().unwrap().ip = ip;
                let scope = st.frames.last().unwrap().scope;
                let target_chunk = cd.chunk_id;
                let tchunk = &compiled.chunks[target_chunk as usize];
                let num_locals = tchunk.num_locals as usize;
                let num_params = tchunk.num_params as usize;
                let arg_start = st.stack.len() - argc as usize;
                let new_lb = st.locals.len();
                let pass_n = (argc as usize).min(num_params);
                st.locals.extend(st.stack.drain(arg_start..arg_start + pass_n));
                if (argc as usize) > pass_n {
                    st.stack.truncate(arg_start);
                }
                if num_locals > pass_n {
                    st.locals.resize(new_lb + num_locals, Value::None);
                }
                for (&dst, cap_val) in tchunk.capture_dst_slots.iter().zip(cd.captures.iter()) {
                    st.locals[new_lb + dst as usize] = cap_val.clone();
                }
                st.frames.push(CallFrame {
                    chunk_id: target_chunk,
                    ip: 0,
                    locals_base: new_lb,
                    stack_base: st.stack.len(),
                    scope,
                    is_closure: true,
                });
                if let Some(p) = st.profiler.as_deref_mut() {
                    p.on_enter(target_chunk);
                }
                chunk_id = target_chunk;
                ip = 0;
                locals_base = new_lb;
                ops = &compiled.chunks[chunk_id as usize].ops;
            }
            Op::CallPack(site_id) => {
                st.steps += 1;
                if st.steps > MAX_STEPS {
                    return fault_at(
                        compiled, st, min_depth, chunk_id, locals_base, op_ip,
                        "VM005", format!("execution exceeded {} step limit", MAX_STEPS),
                        Some("check for infinite 'while' loop".into()),
                    );
                }
                let site = &compiled.pack_sites[site_id as usize];
                if let Some(req_cap) = site.cap.as_deref() {
                    let scope = st.frames.last().unwrap().scope;
                    let allowed = match scope {
                        RuntimeScope::Cell(cid) => compiled.cells[cid as usize]
                            .caps
                            .iter()
                            .any(|c| st.host.registry().cap_satisfies(c, req_cap)),
                        RuntimeScope::Wire | RuntimeScope::PureFn => false,
                    };
                    if !allowed {
                        let cell_s = current_cell_name(compiled, st);
                        return fault_at(
                            compiled, st, min_depth, chunk_id, locals_base, op_ip,
                            "CAP_RT",
                            format!("runtime capability '{}' denied in '{}'", req_cap, cell_s),
                            None,
                        );
                    }
                }
                let n = site.arg_bindings.len();
                let op_id = site.op_id;
                let op_t0 = if st.profiler.is_some() {
                    Some(Instant::now())
                } else {
                    None
                };
                let invoke_res = match n {
                    0 => st.host.invoke_op(op_id, &site.pack, &site.op, &[]),
                    1 => {
                        let v0 = st.stack.pop().unwrap();
                        if let Some(name0) = &site.arg_bindings[0] {
                            let pair = [(name0.as_str(), v0)];
                            st.host.invoke_op(op_id, &site.pack, &site.op, &pair)
                        } else {
                            st.host.invoke_op(op_id, &site.pack, &site.op, &[])
                        }
                    }
                    2 => {
                        let v1 = st.stack.pop().unwrap();
                        let v0 = st.stack.pop().unwrap();
                        match (&site.arg_bindings[0], &site.arg_bindings[1]) {
                            (Some(n0), Some(n1)) => {
                                let pairs = [(n0.as_str(), v0), (n1.as_str(), v1)];
                                st.host.invoke_op(op_id, &site.pack, &site.op, &pairs)
                            }
                            (Some(n0), None) => {
                                let pairs = [(n0.as_str(), v0)];
                                st.host.invoke_op(op_id, &site.pack, &site.op, &pairs)
                            }
                            (None, Some(n1)) => {
                                let pairs = [(n1.as_str(), v1)];
                                st.host.invoke_op(op_id, &site.pack, &site.op, &pairs)
                            }
                            (None, None) => st.host.invoke_op(op_id, &site.pack, &site.op, &[]),
                        }
                    }
                    3 => {
                        let v2 = st.stack.pop().unwrap();
                        let v1 = st.stack.pop().unwrap();
                        let v0 = st.stack.pop().unwrap();
                        if let (Some(n0), Some(n1), Some(n2)) = (
                            &site.arg_bindings[0],
                            &site.arg_bindings[1],
                            &site.arg_bindings[2],
                        ) {
                            let pairs = [(n0.as_str(), v0), (n1.as_str(), v1), (n2.as_str(), v2)];
                            st.host.invoke_op(op_id, &site.pack, &site.op, &pairs)
                        } else {
                            let mut pairs = Vec::with_capacity(3);
                            for (b, v) in site.arg_bindings.iter().zip([v0, v1, v2]) {
                                if let Some(name) = b {
                                    pairs.push((name.as_str(), v));
                                }
                            }
                            st.host.invoke_op(op_id, &site.pack, &site.op, &pairs)
                        }
                    }
                    _ => {
                        let arg_start = st.stack.len() - n;
                        let mut pairs = Vec::with_capacity(n);
                        for (binding, val) in site.arg_bindings.iter().zip(st.stack.drain(arg_start..)) {
                            if let Some(name) = binding {
                                pairs.push((name.as_str(), val));
                            }
                        }
                        st.host.invoke_op(op_id, &site.pack, &site.op, &pairs)
                    }
                };
                if let (Some(t0), Some(p)) = (op_t0, st.profiler.as_deref_mut()) {
                    p.record_pack_op(site_id as usize, t0.elapsed().as_nanos() as u64);
                }
                match invoke_res {
                    Ok(val) => {
                        let final_val = match (&site.type_arg, val) {
                            (Some(ta), Value::Ok(inner)) => {
                                match validate_and_coerce_value(
                                    *inner,
                                    ta,
                                    &st.prog.canon_types,
                                    "typed_call",
                                ) {
                                    Ok(coerced) => Value::Ok(Box::new(coerced)),
                                    Err(msg) => Value::err_msg("schema_mismatch", msg),
                                }
                            }
                            (_, val) => val,
                        };
                        st.stack.push(final_val);
                    }
                    Err((c, m)) => {
                        return fault_at(
                            compiled, st, min_depth, chunk_id, locals_base, op_ip, c, m, None,
                        );
                    }
                }
            }
            Op::CallExtern { site: site_id, argc } => {
                st.steps += 1;
                if st.steps > MAX_STEPS {
                    return fault_at(
                        compiled, st, min_depth, chunk_id, locals_base, op_ip,
                        "VM005", format!("execution exceeded {} step limit", MAX_STEPS),
                        Some("check for infinite 'while' loop".into()),
                    );
                }
                let site = &compiled.extern_sites[site_id as usize];
                let scope = st.frames.last().unwrap().scope;
                match scope {
                    RuntimeScope::Cell(cid) => {
                        let allowed = compiled.cells[cid as usize]
                            .caps
                            .iter()
                            .any(|c| st.host.registry().cap_satisfies(c, &site.cap));
                        if !allowed {
                            let cell_s = current_cell_name(compiled, st);
                            return fault_at(
                                compiled,
                                st,
                                min_depth,
                                chunk_id,
                                locals_base,
                                op_ip,
                                "CAP001",
                                format!(
                                    "extern symbol '{}' requires capability '{}' not declared in '{}'",
                                    site.symbol, site.cap, cell_s
                                ),
                                None,
                            );
                        }
                    }
                    RuntimeScope::Wire => {
                        let wire_s = current_cell_name(compiled, st);
                        return fault_at(
                            compiled,
                            st,
                            min_depth,
                            chunk_id,
                            locals_base,
                            op_ip,
                            "ISO002",
                            format!(
                                "wire '{}' cannot invoke @extern symbol '{}' (requires cap '{}')",
                                wire_s, site.symbol, site.cap
                            ),
                            None,
                        );
                    }
                    RuntimeScope::PureFn => {
                        let fn_s = current_cell_name(compiled, st);
                        return fault_at(
                            compiled,
                            st,
                            min_depth,
                            chunk_id,
                            locals_base,
                            op_ip,
                            "ISO003",
                            format!(
                                "pure fn '{}' cannot invoke @extern symbol '{}' (requires cap '{}')",
                                fn_s, site.symbol, site.cap
                            ),
                            None,
                        );
                    }
                }
                let n = argc as usize;
                let arg_start = st.stack.len() - n;
                let arg_vals: Vec<Value> = st.stack.drain(arg_start..).collect();
                for arg_v in &arg_vals {
                    if let Some(tag) = find_closed_handle(arg_v) {
                        let tag_owned = tag.to_string();
                        return fault_at(
                            compiled,
                            st,
                            min_depth,
                            chunk_id,
                            locals_base,
                            op_ip,
                            "EXT002",
                            format!("use-after-close on handle '{}'", tag_owned),
                            None,
                        );
                    }
                }
                let pairs: Vec<(&str, Value)> = arg_vals
                    .into_iter()
                    .enumerate()
                    .map(|(i, v)| {
                        let pname = site.param_names.get(i).map(|s| s.as_str()).unwrap_or("");
                        (pname, v)
                    })
                    .collect();
                match st
                    .host
                    .invoke_extern(&site.abi, &site.symbol, &site.cap, &pairs)
                {
                    Ok(val) => {
                        if let Some(ref ret_ty) = site.ret_ty {
                            let resolved_ret = resolve_type_cow(ret_ty, &st.prog.canon_types);
                            match resolved_ret.as_ref() {
                                TypeExpr::Fallible(inner) => match val {
                                    Value::Err(e) => {
                                        if is_hard_vm_fault(&e.code) {
                                            let detail_msg = e
                                                .detail
                                                .as_ref()
                                                .map(|d| d.compact_summary().to_string())
                                                .unwrap_or_else(|| "extern hard error".into());
                                            return fault_at(
                                                compiled,
                                                st,
                                                min_depth,
                                                chunk_id,
                                                locals_base,
                                                op_ip,
                                                e.code,
                                                detail_msg,
                                                None,
                                            );
                                        }
                                        st.stack.push(Value::Err(e));
                                    }
                                    Value::Ok(inner_v) => {
                                        if let Err(msg) = validate_value(
                                            &inner_v,
                                            inner,
                                            &st.prog.canon_types,
                                            "return",
                                        ) {
                                            return fault_at(
                                                compiled,
                                                st,
                                                min_depth,
                                                chunk_id,
                                                locals_base,
                                                op_ip,
                                                "EXT004",
                                                format!(
                                                    "extern symbol '{}' returned invalid type: {}",
                                                    site.symbol, msg
                                                ),
                                                None,
                                            );
                                        }
                                        st.stack.push(Value::Ok(inner_v));
                                    }
                                    bare => {
                                        if let Err(msg) = validate_value(
                                            &bare,
                                            inner,
                                            &st.prog.canon_types,
                                            "return",
                                        ) {
                                            return fault_at(
                                                compiled,
                                                st,
                                                min_depth,
                                                chunk_id,
                                                locals_base,
                                                op_ip,
                                                "EXT004",
                                                format!(
                                                    "extern symbol '{}' returned invalid type: {}",
                                                    site.symbol, msg
                                                ),
                                                None,
                                            );
                                        }
                                        st.stack.push(Value::Ok(Box::new(bare)));
                                    }
                                },
                                non_fallible => match val {
                                    Value::Err(e) => {
                                        if is_hard_vm_fault(&e.code) {
                                            let detail_msg = e
                                                .detail
                                                .as_ref()
                                                .map(|d| d.compact_summary().to_string())
                                                .unwrap_or_else(|| "extern hard error".into());
                                            return fault_at(
                                                compiled,
                                                st,
                                                min_depth,
                                                chunk_id,
                                                locals_base,
                                                op_ip,
                                                e.code,
                                                detail_msg,
                                                None,
                                            );
                                        }
                                        return fault_at(
                                            compiled,
                                            st,
                                            min_depth,
                                            chunk_id,
                                            locals_base,
                                            op_ip,
                                            "EXT004",
                                            format!(
                                                "extern symbol '{}' returned invalid type: non-fallible extern returned err('{}')",
                                                site.symbol, e.code
                                            ),
                                            None,
                                        );
                                    }
                                    Value::Ok(_) => {
                                        return fault_at(
                                            compiled,
                                            st,
                                            min_depth,
                                            chunk_id,
                                            locals_base,
                                            op_ip,
                                            "EXT004",
                                            format!(
                                                "extern symbol '{}' returned invalid type: non-fallible extern returned ok(...)",
                                                site.symbol
                                            ),
                                            None,
                                        );
                                    }
                                    bare => {
                                        if let Err(msg) = validate_value(
                                            &bare,
                                            non_fallible,
                                            &st.prog.canon_types,
                                            "return",
                                        ) {
                                            return fault_at(
                                                compiled,
                                                st,
                                                min_depth,
                                                chunk_id,
                                                locals_base,
                                                op_ip,
                                                "EXT004",
                                                format!(
                                                    "extern symbol '{}' returned invalid type: {}",
                                                    site.symbol, msg
                                                ),
                                                None,
                                            );
                                        }
                                        st.stack.push(bare);
                                    }
                                },
                            }
                        } else {
                            st.stack.push(val);
                        }
                    }
                    Err((c, m)) => {
                        return fault_at(
                            compiled, st, min_depth, chunk_id, locals_base, op_ip, c, m, None,
                        );
                    }
                }
            }
            Op::CallBuiltin(site_id) => {
                st.frames.last_mut().unwrap().ip = ip;
                match eval_builtin(compiled, st, site_id, chunk_id, locals_base, op_ip) {
                    ExecOutcome::Val(v) => st.stack.push(v),
                    ExecOutcome::PropErr(code, detail) => {
                        if let Some((new_cid, new_ip, new_lb)) = handle_prop_err(st, min_depth) {
                            chunk_id = new_cid;
                            ip = new_ip;
                            locals_base = new_lb;
                            ops = &compiled.chunks[chunk_id as usize].ops;
                        } else {
                            return ExecOutcome::PropErr(code, detail);
                        }
                    }
                    ExecOutcome::Fault(f) => {
                        unwind_to(st, min_depth);
                        return ExecOutcome::Fault(f);
                    }
                }
            }
            Op::CallCell(site_id) => {
                st.frames.last_mut().unwrap().ip = ip;
                if let Some(err_out) = exec_call_unit(compiled, st, site_id, true, min_depth, chunk_id, locals_base, op_ip) {
                    return err_out;
                }
            }
            Op::CallWire(site_id) => {
                st.frames.last_mut().unwrap().ip = ip;
                if let Some(err_out) = exec_call_unit(compiled, st, site_id, false, min_depth, chunk_id, locals_base, op_ip) {
                    return err_out;
                }
            }

            Op::Return => {
                let ret_val = st.stack.pop().unwrap_or(Value::None);
                let popped_depth = st.frames.len();
                let frame = st.frames.pop().unwrap();
                if let Some(p) = st.profiler.as_deref_mut() {
                    p.on_exit();
                }
                st.locals.truncate(frame.locals_base);
                st.stack.truncate(frame.stack_base);
                while st
                    .err_handlers
                    .last()
                    .is_some_and(|h| h.frame_depth >= popped_depth)
                {
                    st.err_handlers.pop();
                }
                if st.frames.len() == min_depth {
                    return ExecOutcome::Val(ret_val);
                }
                st.stack.push(ret_val);
                let caller = *st.frames.last().unwrap();
                chunk_id = caller.chunk_id;
                ip = caller.ip;
                locals_base = caller.locals_base;
                ops = &compiled.chunks[chunk_id as usize].ops;
            }

            Op::FaultRuntime(fid) => {
                let desc = &compiled.fault_descs[fid as usize];
                return fault_at(
                    compiled, st, min_depth, chunk_id, locals_base, op_ip,
                    desc.code, desc.msg.clone(), desc.hint.clone(),
                );
            }

            Op::TraceStmtLine(line) => {
                let cell = current_cell_name(compiled, st);
                let env = build_env_at(compiled, st, chunk_id, locals_base, op_ip);
                st.trace.on_stmt_line(&cell, line as usize, &env);
            }
            Op::TraceLet { slot, line } => {
                let cell = current_cell_name(compiled, st);
                let var_name = &compiled.chunks[chunk_id as usize].slot_names[slot as usize];
                let val = &st.locals[locals_base + slot as usize];
                st.trace.on_let(&cell, line as usize, var_name, val);
            }
            Op::TracePipe { str_id, line } => {
                let cell = current_cell_name(compiled, st);
                let stage = &strings[str_id as usize];
                if let Some(val) = st.stack.last() {
                    st.trace.on_pipe(&cell, line as usize, stage, val);
                }
            }
        }
    }
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn exec_call_unit(
    compiled: &CompiledProgram,
    st: &mut VmState<'_>,
    site_id: u32,
    is_cell: bool,
    min_depth: usize,
    chunk_id: u32,
    locals_base: usize,
    op_ip: usize,
) -> Option<ExecOutcome> {
    let scope = st.frames.last().unwrap().scope;
    let site = &compiled.unit_sites[site_id as usize];
    let total_pushed = site.arg_names.len() + if site.has_pipe { 1 } else { 0 };
    let arg_start = st.stack.len() - total_pushed;
    let mut pushed: Vec<Value> = st.stack.drain(arg_start..).collect();
    if !matches!(scope, RuntimeScope::Wire) {
        let target_name = if is_cell {
            compiled.cells[site.unit_id as usize].name.as_str()
        } else {
            compiled.wires[site.unit_id as usize].name.as_str()
        };
        let kind_s = if is_cell { "cell" } else { "wire" };
        let cur_name = current_cell_name(compiled, st);
        return Some(fault_at(
            compiled,
            st,
            min_depth,
            chunk_id,
            locals_base,
            op_ip,
            "ISO001",
            format!(
                "runtime isolation violation: '{}' cannot invoke {} '{}'",
                cur_name, kind_s, target_name
            ),
            None,
        ));
    }
    let offset = if site.has_pipe { 1 } else { 0 };
    let mut named = BTreeMap::new();
    for (i, n_opt) in site.arg_names.iter().enumerate() {
        if let Some(n) = n_opt {
            named.insert(
                n.clone(),
                std::mem::replace(&mut pushed[offset + i], Value::None),
            );
        }
    }
    let res = if is_cell {
        run_cell_by_id(compiled, st, site.unit_id, named)
    } else {
        run_wire_by_id(compiled, st, site.unit_id, named)
    };
    match res {
        Ok(v) => {
            st.stack.push(Value::Ok(Box::new(v)));
            None
        }
        Err(f) if is_hard_vm_fault(&f.code) => {
            unwind_to(st, min_depth);
            Some(ExecOutcome::Fault(Box::new(f)))
        }
        Err(f) => {
            st.stack.push(Value::err(
                f.code,
                Some(
                    f.detail
                        .as_ref()
                        .map(Value::from_json)
                        .unwrap_or_else(|| Value::from_string(f.msg)),
                ),
            ));
            None
        }
    }
}

#[inline(never)]
fn eval_builtin(
    compiled: &CompiledProgram,
    st: &mut VmState<'_>,
    site_id: u32,
    chunk_id: u32,
    locals_base: usize,
    op_ip: usize,
) -> ExecOutcome {
    let site = &compiled.builtin_sites[site_id as usize];
    let total_pushed = site.arg_names.len() + if site.has_pipe { 1 } else { 0 };
    let arg_start = st.stack.len() - total_pushed;
    let args_vals: Vec<Value> = st.stack.drain(arg_start..).collect();
    let line = compiled.chunks[chunk_id as usize]
        .lines
        .get(op_ip)
        .copied()
        .unwrap_or(0) as usize;

    let offset = if site.has_pipe { 1 } else { 0 };
    let piped: Option<&Value> = if site.has_pipe { Some(&args_vals[0]) } else { None };
    let get_named = |k: &str| -> Option<&Value> {
        site.arg_names
            .iter()
            .enumerate()
            .rev()
            .find(|(_, n)| n.as_deref() == Some(k))
            .map(|(i, _)| &args_vals[offset + i])
    };
    let get_pos = |idx: usize| -> Option<&Value> {
        site.arg_names
            .iter()
            .enumerate()
            .filter(|(_, n)| n.is_none())
            .nth(idx)
            .map(|(i, _)| &args_vals[offset + i])
    };
    let list_explicit =
        site.has_pipe || site.arg_names.iter().any(|n| n.as_deref() == Some("items"));
    let second_arg = if list_explicit { get_pos(0) } else { get_pos(1) };
    let get_list = || -> Option<Rc<Vec<Value>>> {
        let v = piped.or_else(|| get_named("items")).or_else(|| get_pos(0))?;
        if let Value::List(xs) = v { Some(xs.clone()) } else { None }
    };

    let make_fault = |st_ref: &VmState<'_>, code: &str, msg: String| -> ExecOutcome {
        let env = build_env_at(compiled, st_ref, chunk_id, locals_base, op_ip);
        ExecOutcome::Fault(fault_with_env(compiled, st_ref, code, line, msg, &env, None))
    };

    match site.id {
        BuiltinId::Ok => {
            let v = piped.or_else(|| get_pos(0)).cloned().unwrap_or(Value::None);
            ExecOutcome::Val(Value::Ok(Box::new(v)))
        }
        BuiltinId::Str => {
            let v = piped.or_else(|| get_pos(0)).cloned().unwrap_or(Value::None);
            let s = match v {
                Value::Str(s) | Value::Path(s) => Value::Str(s),
                Value::Bytes(b) => Value::from_string(base64_encode(b.as_slice())),
                Value::Handle(_) => Value::from_string(v.to_display_string()),
                other => Value::from_string(other.to_json().to_string()),
            };
            ExecOutcome::Val(s)
        }
        BuiltinId::Int => {
            let v = piped.or_else(|| get_pos(0));
            match v {
                Some(Value::Int(n)) => ExecOutcome::Val(Value::Ok(Box::new(Value::Int(*n)))),
                Some(Value::Float(f)) => {
                    ExecOutcome::Val(Value::Ok(Box::new(Value::Int(*f as i64))))
                }
                Some(Value::Str(s)) => match s.trim().parse::<i64>() {
                    Ok(n) => ExecOutcome::Val(Value::Ok(Box::new(Value::Int(n)))),
                    Err(e) => ExecOutcome::Val(Value::err_msg("parse_int_err", e.to_string())),
                },
                _ => ExecOutcome::Val(Value::err("parse_int_err", None)),
            }
        }
        BuiltinId::Float => {
            let v = piped.or_else(|| get_pos(0));
            match v {
                Some(Value::Float(f)) => ExecOutcome::Val(Value::Ok(Box::new(Value::Float(*f)))),
                Some(Value::Int(n)) => {
                    ExecOutcome::Val(Value::Ok(Box::new(Value::Float(*n as f64))))
                }
                Some(Value::Str(s)) => match s.trim().parse::<f64>() {
                    Ok(f) if f.is_finite() => {
                        ExecOutcome::Val(Value::Ok(Box::new(Value::Float(f))))
                    }
                    _ => ExecOutcome::Val(Value::err_msg(
                        "parse_float_err",
                        format!("invalid float '{}'", s),
                    )),
                },
                _ => ExecOutcome::Val(Value::err("parse_float_err", None)),
            }
        }
        BuiltinId::Map => {
            let Some(xs) = get_list() else {
                return make_fault(st, "TYP005", "map expects list".into());
            };
            let Some(Value::Closure(cd)) = get_named("fn").or(second_arg).cloned() else {
                return make_fault(st, "TYP005", "map expects closure".into());
            };
            let mut fallible = cd.has_try;
            let mut out = Vec::with_capacity(xs.len());
            for x in xs.iter() {
                match call_closure_sync(compiled, st, &cd, std::slice::from_ref(x), line) {
                    ExecOutcome::Val(Value::Ok(v)) => {
                        fallible = true;
                        out.push(*v);
                    }
                    ExecOutcome::Val(Value::Err(e)) => return ExecOutcome::Val(Value::Err(e)),
                    ExecOutcome::PropErr(code, detail) => {
                        return ExecOutcome::Val(Value::err(code, detail.map(|d| *d)));
                    }
                    ExecOutcome::Val(v) => out.push(v),
                    ExecOutcome::Fault(f) => return ExecOutcome::Fault(f),
                }
            }
            ExecOutcome::Val(if fallible {
                Value::Ok(Box::new(Value::list(out)))
            } else {
                Value::list(out)
            })
        }
        BuiltinId::FlatMap => {
            let Some(xs) = get_list() else {
                return make_fault(st, "TYP005", "flat_map expects list".into());
            };
            let Some(Value::Closure(cd)) = get_named("fn").or(second_arg).cloned() else {
                return make_fault(st, "TYP005", "flat_map expects closure".into());
            };
            let mut fallible = cd.has_try;
            let mut out = Vec::new();
            for x in xs.iter() {
                let v = match call_closure_sync(compiled, st, &cd, std::slice::from_ref(x), line) {
                    ExecOutcome::Val(Value::Ok(inner)) => {
                        fallible = true;
                        *inner
                    }
                    ExecOutcome::Val(Value::Err(e)) => return ExecOutcome::Val(Value::Err(e)),
                    ExecOutcome::PropErr(code, detail) => {
                        return ExecOutcome::Val(Value::err(code, detail.map(|d| *d)));
                    }
                    ExecOutcome::Val(v) => v,
                    ExecOutcome::Fault(f) => return ExecOutcome::Fault(f),
                };
                match v {
                    Value::List(sub) => out.extend(sub.iter().cloned()),
                    other => {
                        return make_fault(
                            st,
                            "TYP006",
                            format!("flat_map closure must return list, got {}", other.type_name()),
                        );
                    }
                }
            }
            ExecOutcome::Val(if fallible {
                Value::Ok(Box::new(Value::list(out)))
            } else {
                Value::list(out)
            })
        }
        BuiltinId::FilterMap => {
            let Some(xs) = get_list() else {
                return make_fault(st, "TYP005", "filter_map expects list".into());
            };
            let Some(Value::Closure(cd)) = get_named("fn").or(second_arg).cloned() else {
                return make_fault(st, "TYP005", "filter_map expects closure".into());
            };
            let mut fallible = cd.has_try;
            let mut out = Vec::new();
            for x in xs.iter() {
                let v = match call_closure_sync(compiled, st, &cd, std::slice::from_ref(x), line) {
                    ExecOutcome::Val(Value::Ok(inner)) => {
                        fallible = true;
                        *inner
                    }
                    ExecOutcome::Val(Value::Err(e)) => return ExecOutcome::Val(Value::Err(e)),
                    ExecOutcome::PropErr(code, detail) => {
                        return ExecOutcome::Val(Value::err(code, detail.map(|d| *d)));
                    }
                    ExecOutcome::Val(v) => v,
                    ExecOutcome::Fault(f) => return ExecOutcome::Fault(f),
                };
                if !matches!(v, Value::None) {
                    out.push(v);
                }
            }
            ExecOutcome::Val(if fallible {
                Value::Ok(Box::new(Value::list(out)))
            } else {
                Value::list(out)
            })
        }
        BuiltinId::Filter => {
            let Some(xs) = get_list() else {
                return make_fault(st, "TYP005", "filter expects list".into());
            };
            let Some(Value::Closure(cd)) = get_named("fn").or(second_arg).cloned() else {
                return make_fault(st, "TYP005", "filter expects closure".into());
            };
            let mut fallible = cd.has_try;
            let mut out = Vec::new();
            for x in xs.iter() {
                match call_closure_sync(compiled, st, &cd, std::slice::from_ref(x), line) {
                    ExecOutcome::Val(Value::Bool(true)) => out.push(x.clone()),
                    ExecOutcome::Val(Value::Bool(false)) => {}
                    ExecOutcome::Val(Value::Ok(v)) if matches!(*v, Value::Bool(true)) => {
                        fallible = true;
                        out.push(x.clone());
                    }
                    ExecOutcome::Val(Value::Ok(v)) if matches!(*v, Value::Bool(false)) => {
                        fallible = true;
                    }
                    ExecOutcome::Val(Value::Err(e)) => return ExecOutcome::Val(Value::Err(e)),
                    ExecOutcome::PropErr(code, detail) => {
                        return ExecOutcome::Val(Value::err(code, detail.map(|d| *d)));
                    }
                    ExecOutcome::Fault(f) => return ExecOutcome::Fault(f),
                    _ => return make_fault(st, "TYP006", "filter predicate must return bool".into()),
                }
            }
            ExecOutcome::Val(if fallible {
                Value::Ok(Box::new(Value::list(out)))
            } else {
                Value::list(out)
            })
        }
        BuiltinId::Take => {
            let Some(xs) = get_list() else {
                return make_fault(st, "TYP005", "take expects list".into());
            };
            let n = get_named("n")
                .or(second_arg)
                .and_then(|v| v.as_int())
                .unwrap_or(0)
                .max(0) as usize;
            ExecOutcome::Val(Value::list(xs.iter().take(n).cloned().collect()))
        }
        BuiltinId::Skip => {
            let Some(xs) = get_list() else {
                return make_fault(st, "TYP005", "skip expects list".into());
            };
            let n = get_named("n")
                .or(second_arg)
                .and_then(|v| v.as_int())
                .unwrap_or(0)
                .max(0) as usize;
            ExecOutcome::Val(Value::list(xs.iter().skip(n).cloned().collect()))
        }
        BuiltinId::Slice => {
            let target = piped
                .or_else(|| get_named("items"))
                .or_else(|| get_pos(0))
                .cloned();
            let Some(tv) = target else {
                return make_fault(st, "TYP005", "slice expects list, str, or bytes".into());
            };
            if !matches!(tv, Value::List(_) | Value::Str(_) | Value::Path(_) | Value::Bytes(_)) {
                return make_fault(
                    st,
                    "TYP005",
                    format!("slice expects list, str, or bytes, got {}", tv.type_name()),
                );
            }
            let start_pos_idx = if list_explicit { 0 } else { 1 };
            let has_named_start = get_named("start").is_some();
            let start_val = get_named("start").or_else(|| get_pos(start_pos_idx));
            let start_i = match start_val {
                None | Some(Value::None) => None,
                Some(Value::Int(n)) => Some(*n),
                Some(other) => {
                    return make_fault(
                        st,
                        "TYP005",
                        format!("slice 'start' expects int, got {}", other.type_name()),
                    );
                }
            };
            let end_pos_idx = if has_named_start { start_pos_idx } else { start_pos_idx + 1 };
            let end_val = get_named("end").or_else(|| get_pos(end_pos_idx));
            let end_i = match end_val {
                None | Some(Value::None) => None,
                Some(Value::Int(n)) => Some(*n),
                Some(other) => {
                    return make_fault(
                        st,
                        "TYP005",
                        format!("slice 'end' expects int, got {}", other.type_name()),
                    );
                }
            };
            ExecOutcome::Val(slice_value(tv, start_i, end_i))
        }
        BuiltinId::Reverse => {
            let Some(xs) = get_list() else {
                return make_fault(st, "TYP005", "reverse expects list".into());
            };
            let mut rev = (*xs).clone();
            rev.reverse();
            ExecOutcome::Val(Value::list(rev))
        }
        BuiltinId::Unique => {
            let Some(xs) = get_list() else {
                return make_fault(st, "TYP005", "unique expects list".into());
            };
            let mut out: Vec<Value> = Vec::new();
            for x in xs.iter() {
                if !out.iter().any(|u| u.eq_val(x)) {
                    out.push(x.clone());
                }
            }
            ExecOutcome::Val(Value::list(out))
        }
        BuiltinId::Sum => {
            let Some(xs) = get_list() else {
                return make_fault(st, "TYP005", "sum expects list".into());
            };
            let by = get_named("by").or(second_arg).cloned();
            let mut total_i: i64 = 0;
            let mut total_f: f64 = 0.0;
            let mut is_float = false;
            for x in xs.iter() {
                let v = match &by {
                    Some(Value::Closure(cd)) => {
                        match call_closure_sync(compiled, st, cd, std::slice::from_ref(x), line) {
                            ExecOutcome::Val(v) => v,
                            other => return other,
                        }
                    }
                    _ => x.clone(),
                };
                match v {
                    Value::Int(n) => {
                        total_i = total_i.saturating_add(n);
                        total_f += n as f64;
                    }
                    Value::Float(f) => {
                        is_float = true;
                        total_f += f;
                    }
                    _ => return make_fault(st, "TYP007", "sum expects numeric values".into()),
                }
            }
            ExecOutcome::Val(if is_float { Value::Float(total_f) } else { Value::Int(total_i) })
        }
        BuiltinId::SortBy => {
            let Some(xs) = get_list() else {
                return make_fault(st, "TYP005", "sort_by expects list".into());
            };
            let desc = get_named("desc").and_then(|v| v.as_bool()).unwrap_or(false);
            let Some(Value::Closure(cd)) = get_named("by").or(second_arg).cloned() else {
                return make_fault(st, "TYP008", "sort_by expects 'by:' closure".into());
            };
            let mut keyed: Vec<(Value, Value)> = Vec::with_capacity(xs.len());
            for x in xs.iter() {
                let k = match call_closure_sync(compiled, st, &cd, std::slice::from_ref(x), line) {
                    ExecOutcome::Val(v) => v,
                    other => return other,
                };
                keyed.push((k, x.clone()));
            }
            keyed.sort_by(|(a, _), (b, _)| {
                let ord = cmp_values(a, b);
                if desc { ord.reverse() } else { ord }
            });
            ExecOutcome::Val(Value::list(keyed.into_iter().map(|(_, x)| x).collect()))
        }
        BuiltinId::Fold => {
            let Some(xs) = get_list() else {
                return make_fault(st, "TYP005", "fold expects list".into());
            };
            let init = get_named("init").cloned().unwrap_or(Value::None);
            let Some(Value::Closure(cd)) = get_named("fn").cloned() else {
                return make_fault(st, "TYP009", "fold expects 'fn:' closure".into());
            };
            let mut fallible = cd.has_try;
            let mut acc = init;
            for x in xs.iter() {
                let pair = [acc, x.clone()];
                match call_closure_sync(compiled, st, &cd, &pair, line) {
                    ExecOutcome::Val(Value::Ok(v)) => {
                        fallible = true;
                        acc = *v;
                    }
                    ExecOutcome::Val(Value::Err(e)) => return ExecOutcome::Val(Value::Err(e)),
                    ExecOutcome::PropErr(code, detail) => {
                        return ExecOutcome::Val(Value::err(code, detail.map(|d| *d)));
                    }
                    ExecOutcome::Val(v) => acc = v,
                    ExecOutcome::Fault(f) => return ExecOutcome::Fault(f),
                }
            }
            ExecOutcome::Val(if fallible { Value::Ok(Box::new(acc)) } else { acc })
        }
        BuiltinId::Any => {
            let Some(xs) = get_list() else {
                return make_fault(st, "TYP005", "any expects list".into());
            };
            let Some(Value::Closure(cd)) = get_named("fn").or(second_arg).cloned() else {
                return make_fault(st, "TYP005", "any expects closure".into());
            };
            let mut fallible = cd.has_try;
            for x in xs.iter() {
                match call_closure_sync(compiled, st, &cd, std::slice::from_ref(x), line) {
                    ExecOutcome::Val(Value::Bool(true)) => {
                        return ExecOutcome::Val(if fallible {
                            Value::Ok(Box::new(Value::Bool(true)))
                        } else {
                            Value::Bool(true)
                        });
                    }
                    ExecOutcome::Val(Value::Bool(false)) => {}
                    ExecOutcome::Val(Value::Ok(v)) if matches!(*v, Value::Bool(true)) => {
                        return ExecOutcome::Val(Value::Ok(Box::new(Value::Bool(true))));
                    }
                    ExecOutcome::Val(Value::Ok(v)) if matches!(*v, Value::Bool(false)) => {
                        fallible = true;
                    }
                    ExecOutcome::Val(Value::Err(e)) => return ExecOutcome::Val(Value::Err(e)),
                    ExecOutcome::PropErr(code, detail) => {
                        return ExecOutcome::Val(Value::err(code, detail.map(|d| *d)));
                    }
                    ExecOutcome::Fault(f) => return ExecOutcome::Fault(f),
                    _ => return make_fault(st, "TYP006", "any predicate must return bool".into()),
                }
            }
            ExecOutcome::Val(if fallible {
                Value::Ok(Box::new(Value::Bool(false)))
            } else {
                Value::Bool(false)
            })
        }
        BuiltinId::All => {
            let Some(xs) = get_list() else {
                return make_fault(st, "TYP005", "all expects list".into());
            };
            let Some(Value::Closure(cd)) = get_named("fn").or(second_arg).cloned() else {
                return make_fault(st, "TYP005", "all expects closure".into());
            };
            let mut fallible = cd.has_try;
            for x in xs.iter() {
                match call_closure_sync(compiled, st, &cd, std::slice::from_ref(x), line) {
                    ExecOutcome::Val(Value::Bool(false)) => {
                        return ExecOutcome::Val(if fallible {
                            Value::Ok(Box::new(Value::Bool(false)))
                        } else {
                            Value::Bool(false)
                        });
                    }
                    ExecOutcome::Val(Value::Bool(true)) => {}
                    ExecOutcome::Val(Value::Ok(v)) if matches!(*v, Value::Bool(false)) => {
                        return ExecOutcome::Val(Value::Ok(Box::new(Value::Bool(false))));
                    }
                    ExecOutcome::Val(Value::Ok(v)) if matches!(*v, Value::Bool(true)) => {
                        fallible = true;
                    }
                    ExecOutcome::Val(Value::Err(e)) => return ExecOutcome::Val(Value::Err(e)),
                    ExecOutcome::PropErr(code, detail) => {
                        return ExecOutcome::Val(Value::err(code, detail.map(|d| *d)));
                    }
                    ExecOutcome::Fault(f) => return ExecOutcome::Fault(f),
                    _ => return make_fault(st, "TYP006", "all predicate must return bool".into()),
                }
            }
            ExecOutcome::Val(if fallible {
                Value::Ok(Box::new(Value::Bool(true)))
            } else {
                Value::Bool(true)
            })
        }
        BuiltinId::Find => {
            let Some(xs) = get_list() else {
                return make_fault(st, "TYP005", "find expects list".into());
            };
            let Some(Value::Closure(cd)) = get_named("fn").or(second_arg).cloned() else {
                return make_fault(st, "TYP005", "find expects closure".into());
            };
            let mut fallible = cd.has_try;
            for x in xs.iter() {
                match call_closure_sync(compiled, st, &cd, std::slice::from_ref(x), line) {
                    ExecOutcome::Val(Value::Bool(true)) => {
                        return ExecOutcome::Val(if fallible {
                            Value::Ok(Box::new(x.clone()))
                        } else {
                            x.clone()
                        });
                    }
                    ExecOutcome::Val(Value::Bool(false)) => {}
                    ExecOutcome::Val(Value::Ok(v)) if matches!(*v, Value::Bool(true)) => {
                        return ExecOutcome::Val(Value::Ok(Box::new(x.clone())));
                    }
                    ExecOutcome::Val(Value::Ok(v)) if matches!(*v, Value::Bool(false)) => {
                        fallible = true;
                    }
                    ExecOutcome::Val(Value::Err(e)) => return ExecOutcome::Val(Value::Err(e)),
                    ExecOutcome::PropErr(code, detail) => {
                        return ExecOutcome::Val(Value::err(code, detail.map(|d| *d)));
                    }
                    ExecOutcome::Fault(f) => return ExecOutcome::Fault(f),
                    _ => return make_fault(st, "TYP006", "find predicate must return bool".into()),
                }
            }
            ExecOutcome::Val(if fallible {
                Value::Ok(Box::new(Value::None))
            } else {
                Value::None
            })
        }
        BuiltinId::GroupBy => {
            let Some(xs) = get_list() else {
                return make_fault(st, "TYP005", "group_by expects list".into());
            };
            let Some(Value::Closure(cd)) = get_named("by").or(second_arg).cloned() else {
                return make_fault(st, "TYP008", "group_by expects 'by:' closure".into());
            };
            let mut fallible = cd.has_try;
            let mut groups: BTreeMap<String, Vec<Value>> = BTreeMap::new();
            for x in xs.iter() {
                let kv = match call_closure_sync(compiled, st, &cd, std::slice::from_ref(x), line) {
                    ExecOutcome::Val(Value::Ok(v)) => {
                        fallible = true;
                        *v
                    }
                    ExecOutcome::Val(Value::Err(e)) => return ExecOutcome::Val(Value::Err(e)),
                    ExecOutcome::PropErr(code, detail) => {
                        return ExecOutcome::Val(Value::err(code, detail.map(|d| *d)));
                    }
                    ExecOutcome::Val(v) => v,
                    ExecOutcome::Fault(f) => return ExecOutcome::Fault(f),
                };
                let key_str = val_to_display_str(&kv);
                groups.entry(key_str).or_default().push(x.clone());
            }
            let rec: BTreeMap<Rc<str>, Value> = groups
                .into_iter()
                .map(|(k, vs)| (intern_str(&k), Value::list(vs)))
                .collect();
            let out = Value::record_map(RecordMap::Map(rec));
            ExecOutcome::Val(if fallible { Value::Ok(Box::new(out)) } else { out })
        }
        BuiltinId::Keys => {
            let v = piped.or_else(|| get_named("rec")).or_else(|| get_pos(0));
            let Some(Value::Record(m)) = v else {
                return make_fault(st, "TYP005", "keys expects record".into());
            };
            ExecOutcome::Val(Value::list(m.keys_vec()))
        }
        BuiltinId::Values => {
            let v = piped.or_else(|| get_named("rec")).or_else(|| get_pos(0));
            let Some(Value::Record(m)) = v else {
                return make_fault(st, "TYP005", "values expects record".into());
            };
            ExecOutcome::Val(Value::list(m.values_vec()))
        }
        BuiltinId::Entries => {
            let v = piped.or_else(|| get_named("rec")).or_else(|| get_pos(0));
            let Some(Value::Record(m)) = v else {
                return make_fault(st, "TYP005", "entries expects record".into());
            };
            let rows = m
                .iter()
                .map(|(k, val)| {
                    let mut r = BTreeMap::new();
                    r.insert(intern_str("key"), Value::Str(k.clone()));
                    r.insert(intern_str("value"), val.clone());
                    Value::record_map(RecordMap::Map(r))
                })
                .collect();
            ExecOutcome::Val(Value::list(rows))
        }
    }
}

fn is_hard_vm_fault(code: &str) -> bool {
    code.starts_with("VM")
        || code.starts_with("DIV")
        || code.starts_with("OVF")
        || code.starts_with("ISO")
        || code.starts_with("CAP")
        || code.starts_with("EXT")
        || code.starts_with("SELFHOST_")
}

fn find_closed_handle(val: &Value) -> Option<&str> {
    let mut stack: Vec<&Value> = vec![val];
    while let Some(cur) = stack.pop() {
        match cur {
            Value::Handle(h) if h.closed.get() => return Some(h.tag.as_ref()),
            Value::List(xs) => stack.extend(xs.iter()),
            Value::Record(m) => {
                for (_, v) in m.iter() {
                    stack.push(v);
                }
            }
            Value::Ok(v) => stack.push(v),
            Value::Err(e) => {
                if let Some(d) = &e.detail {
                    stack.push(d);
                }
            }
            Value::Variant(v) => {
                if let Some(p) = &v.payload {
                    stack.push(p);
                }
            }
            Value::Closure(cl) => stack.extend(cl.captures.iter()),
            _ => {}
        }
    }
    None
}

fn slice_value(tv: Value, start_opt: Option<i64>, end_opt: Option<i64>) -> Value {
    match tv {
        Value::List(xs) => {
            let len = xs.len();
            let s_idx = start_opt.unwrap_or(0).clamp(0, len as i64) as usize;
            let e_idx = end_opt.unwrap_or(len as i64).clamp(s_idx as i64, len as i64) as usize;
            Value::list(xs[s_idx..e_idx].to_vec())
        }
        Value::Bytes(b) => Value::bytes_view(b.slice_i64(start_opt, end_opt)),
        Value::Str(s) | Value::Path(s) => {
            let s_clamped = start_opt.unwrap_or(0).max(0) as usize;
            if s_clamped >= s.len() {
                return Value::str("");
            }
            let e_raw = match end_opt {
                None => s.len(),
                Some(e) => {
                    if e <= start_opt.unwrap_or(0).max(0) {
                        return Value::str("");
                    }
                    (e as usize).min(s.len())
                }
            };
            if s.as_bytes()[..e_raw].is_ascii() {
                return Value::str(&s[s_clamped..e_raw]);
            }
            match end_opt {
                None => Value::from_string(s.chars().skip(s_clamped).collect()),
                Some(e) => {
                    let e_idx = e.max(s_clamped as i64) as usize;
                    Value::from_string(s.chars().skip(s_clamped).take(e_idx - s_clamped).collect())
                }
            }
        }
        _ => unreachable!(),
    }
}

fn val_to_display_str(v: &Value) -> String {
    match v {
        Value::Str(s) | Value::Path(s) => s.to_string(),
        Value::Bytes(b) => base64_encode(b.as_slice()),
        Value::None => "none".into(),
        Value::Handle(_) => v.to_display_string(),
        other => other.to_json().to_string(),
    }
}

#[inline]
fn cmp_values(a: &Value, b: &Value) -> std::cmp::Ordering {
    match (a, b) {
        (Value::Int(x), Value::Int(y)) => x.cmp(y),
        (Value::Float(x), Value::Float(y)) => {
            x.partial_cmp(y).unwrap_or(std::cmp::Ordering::Equal)
        }
        (Value::Int(x), Value::Float(y)) => {
            (*x as f64).partial_cmp(y).unwrap_or(std::cmp::Ordering::Equal)
        }
        (Value::Float(x), Value::Int(y)) => {
            x.partial_cmp(&(*y as f64)).unwrap_or(std::cmp::Ordering::Equal)
        }
        (Value::Str(x) | Value::Path(x), Value::Str(y) | Value::Path(y)) => x.as_ref().cmp(y.as_ref()),
        (Value::Bytes(x), Value::Bytes(y)) => x.as_slice().cmp(y.as_slice()),
        (Value::Bool(x), Value::Bool(y)) => x.cmp(y),
        _ => std::cmp::Ordering::Equal,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abi::{CapabilityRegistry, OpSpec};
    use crate::ast::*;
    use crate::diag::Span;
    use std::path::PathBuf;

    struct EmptyRegistry;
    impl CapabilityRegistry for EmptyRegistry {
        fn packs(&self) -> &[String] { &[] }
        fn ops(&self) -> &[OpSpec] { &[] }
    }

    struct EmptyHost(EmptyRegistry);
    impl CapabilityHost for EmptyHost {
        fn registry(&self) -> &dyn CapabilityRegistry { &self.0 }
        fn committed_ops(&self) -> usize { 0 }
        fn invoke(&mut self, p: &str, o: &str, _: &BTreeMap<String, Value>) -> Result<Value, (String, String)> {
            Err(("CAP_UNKNOWN".into(), format!("{}.{}", p, o)))
        }
    }

    fn ex(kind: ExprKind) -> Expr {
        Expr { kind, span: Span::default() }
    }

    fn bin(op: BinOp, l: Expr, r: Expr) -> Expr {
        ex(ExprKind::Binary { op, left: Box::new(l), right: Box::new(r) })
    }

    fn un(op: UnaryOp, e: Expr) -> Expr {
        ex(ExprKind::Unary { op, expr: Box::new(e) })
    }

    fn run_cell_block(
        inputs: Vec<FieldSpec>,
        body: Block,
        raw_inputs: BTreeMap<String, Value>,
    ) -> Result<Value, FaultSnapshot> {
        let cell = CellDecl {
            name: "main".into(),
            caps: vec![],
            inputs,
            outputs: vec![],
            run: body,
            span: Span::default(),
        };
        let m = Module {
            file: "t.dado".into(),
            uses: vec![],
            types: vec![],
            fns: vec![],
            cells: vec![cell],
            wires: vec![],
        };
        let mut mods = BTreeMap::new();
        mods.insert(PathBuf::from("t.dado"), m);
        let prog = Program::from_modules(PathBuf::from("t.dado"), mods);
        let mut host = EmptyHost(EmptyRegistry);
        Vm::run_entry_quiet(&prog, &mut host, raw_inputs)
    }

    #[test]
    fn test_vm_bitwise_ops_and_hard_errors() {
        let eval = |e: Expr| {
            run_cell_block(
                vec![],
                Block { stmts: vec![], tail: Some(Box::new(e)), span: Span::default() },
                BTreeMap::new(),
            )
        };

        assert_eq!(eval(un(UnaryOp::BitNot, ex(ExprKind::Int(0)))).unwrap(), Value::Int(-1));
        assert_eq!(eval(un(UnaryOp::BitNot, ex(ExprKind::Int(-1)))).unwrap(), Value::Int(0));
        assert_eq!(eval(un(UnaryOp::BitNot, ex(ExprKind::Int(0x0f)))).unwrap(), Value::Int(-16));
        assert_eq!(eval(bin(BinOp::BitAnd, ex(ExprKind::Int(0b1100)), ex(ExprKind::Int(0b1010)))).unwrap(), Value::Int(0b1000));
        assert_eq!(eval(bin(BinOp::BitOr, ex(ExprKind::Int(0b1100)), ex(ExprKind::Int(0b1010)))).unwrap(), Value::Int(0b1110));
        assert_eq!(eval(bin(BinOp::BitXor, ex(ExprKind::Int(0b1100)), ex(ExprKind::Int(0b1010)))).unwrap(), Value::Int(0b0110));
        assert_eq!(eval(bin(BinOp::Shl, ex(ExprKind::Int(1)), ex(ExprKind::Int(63)))).unwrap(), Value::Int(i64::MIN));
        assert_eq!(eval(bin(BinOp::Shr, ex(ExprKind::Int(-8)), ex(ExprKind::Int(1)))).unwrap(), Value::Int(-4));
        assert_eq!(eval(bin(BinOp::Shr, ex(ExprKind::Int(i64::MIN)), ex(ExprKind::Int(63)))).unwrap(), Value::Int(-1));

        // Shift out of range triggers hard OVF001, never swallowed by !?
        for bad_shift in [
            bin(BinOp::Shl, ex(ExprKind::Int(1)), ex(ExprKind::Int(-1))),
            bin(BinOp::Shl, ex(ExprKind::Int(1)), ex(ExprKind::Int(64))),
            bin(BinOp::Shr, ex(ExprKind::Int(1)), ex(ExprKind::Int(-1))),
            bin(BinOp::Shr, ex(ExprKind::Int(1)), ex(ExprKind::Int(64))),
            bin(
                BinOp::ErrFallback,
                bin(BinOp::Shl, ex(ExprKind::Int(1)), ex(ExprKind::Int(64))),
                ex(ExprKind::Int(0)),
            ),
        ] {
            let err = eval(bad_shift).unwrap_err();
            assert_eq!(err.code, "OVF001");
            assert!(err.msg.contains("shift count out of range (0..63)"));
        }

        // Non-int operands trigger hard VM002, never swallowed by !?
        for bad_ty in [
            un(UnaryOp::BitNot, ex(ExprKind::Str("x".into()))),
            bin(BinOp::BitAnd, ex(ExprKind::Int(1)), ex(ExprKind::Bool(true))),
            bin(BinOp::Shl, ex(ExprKind::Str("x".into())), ex(ExprKind::Int(1))),
            bin(
                BinOp::ErrFallback,
                bin(BinOp::BitOr, ex(ExprKind::Int(1)), ex(ExprKind::Float(1.0))),
                ex(ExprKind::Int(0)),
            ),
        ] {
            let err = eval(bad_ty).unwrap_err();
            assert_eq!(err.code, "VM002");
        }
    }

    #[test]
    fn test_vm_bytes_zero_copy_slice_mutation_loop_and_coercion() {
        let sp = Span::default();
        let bytes_in = vec![FieldSpec {
            name: "b".into(),
            ty: TypeExpr::Bytes,
            default: None,
            span: sp,
        }];

        // 1. Zero-copy slicing shares Rc<Vec<u8>>
        let orig = Value::bytes(vec![10, 20, 30, 40, 50]);
        let orig_buf = Rc::clone(&orig.as_bytes().unwrap().buf);
        let slice_res = run_cell_block(
            bytes_in.clone(),
            Block {
                stmts: vec![],
                tail: Some(Box::new(ex(ExprKind::Slice {
                    target: Box::new(ex(ExprKind::Ident("b".into()))),
                    start: Some(Box::new(ex(ExprKind::Int(1)))),
                    end: Some(Box::new(ex(ExprKind::Int(4)))),
                }))),
                span: sp,
            },
            BTreeMap::from([("b".into(), orig.clone())]),
        )
        .unwrap();
        let sv = slice_res.as_bytes().unwrap();
        assert_eq!(sv.as_slice(), &[20, 30, 40]);
        assert!(Rc::ptr_eq(&sv.buf, &orig_buf));

        // 2. Local mutation: index assign, push, pop, COW isolation, for-loop sum, concat, str()
        let body = Block {
            stmts: vec![
                Stmt::Let {
                    name: "m".into(),
                    mutable: true,
                    ty: None,
                    value: ex(ExprKind::Ident("b".into())),
                    span: sp,
                },
                Stmt::Let {
                    name: "snap".into(),
                    mutable: false,
                    ty: None,
                    value: ex(ExprKind::Ident("m".into())),
                    span: sp,
                },
                Stmt::IndexAssign {
                    target: "m".into(),
                    index: ex(ExprKind::Int(0)),
                    value: ex(ExprKind::Int(99)),
                    span: sp,
                },
                Stmt::Push {
                    target: "m".into(),
                    path: vec![],
                    value: ex(ExprKind::Int(77)),
                    span: sp,
                },
                Stmt::Let {
                    name: "popped".into(),
                    mutable: false,
                    ty: None,
                    value: ex(ExprKind::Pop { target: "m".into(), path: vec![] }),
                    span: sp,
                },
                Stmt::Let {
                    name: "sum".into(),
                    mutable: true,
                    ty: None,
                    value: ex(ExprKind::Int(0)),
                    span: sp,
                },
                Stmt::For {
                    var: "x".into(),
                    iter: ex(ExprKind::Ident("m".into())),
                    body: Block {
                        stmts: vec![Stmt::Assign {
                            name: "sum".into(),
                            path: vec![],
                            value: bin(
                                BinOp::Add,
                                ex(ExprKind::Ident("sum".into())),
                                ex(ExprKind::Ident("x".into())),
                            ),
                            span: sp,
                        }],
                        tail: None,
                        span: sp,
                    },
                    span: sp,
                },
                // Nested mutable path r.buf[0] = 5; r.buf.push(6); r.buf.pop()
                Stmt::Let {
                    name: "r".into(),
                    mutable: true,
                    ty: None,
                    value: ex(ExprKind::Record(vec![RecordEntry::Field(
                        "buf".into(),
                        ex(ExprKind::Ident("m".into())),
                    )])),
                    span: sp,
                },
                Stmt::Assign {
                    name: "r".into(),
                    path: vec![PathSeg::Field("buf".into()), PathSeg::Index(ex(ExprKind::Int(0)))],
                    value: ex(ExprKind::Int(5)),
                    span: sp,
                },
                Stmt::Push {
                    target: "r".into(),
                    path: vec![PathSeg::Field("buf".into())],
                    value: ex(ExprKind::Int(6)),
                    span: sp,
                },
                Stmt::Let {
                    name: "rpop".into(),
                    mutable: false,
                    ty: None,
                    value: ex(ExprKind::Pop {
                        target: "r".into(),
                        path: vec![PathSeg::Field("buf".into())],
                    }),
                    span: sp,
                },
            ],
            tail: Some(Box::new(ex(ExprKind::Record(vec![
                RecordEntry::Field("m".into(), ex(ExprKind::Ident("m".into()))),
                RecordEntry::Field("snap".into(), ex(ExprKind::Ident("snap".into()))),
                RecordEntry::Field("popped".into(), ex(ExprKind::Ident("popped".into()))),
                RecordEntry::Field("sum".into(), ex(ExprKind::Ident("sum".into()))),
                RecordEntry::Field("rpop".into(), ex(ExprKind::Ident("rpop".into()))),
                RecordEntry::Field(
                    "rbuf".into(),
                    ex(ExprKind::Field {
                        target: Box::new(ex(ExprKind::Ident("r".into()))),
                        field: "buf".into(),
                    }),
                ),
                RecordEntry::Field(
                    "concat".into(),
                    bin(
                        BinOp::Add,
                        ex(ExprKind::Ident("snap".into())),
                        ex(ExprKind::Ident("m".into())),
                    ),
                ),
                RecordEntry::Field(
                    "len".into(),
                    ex(ExprKind::Field {
                        target: Box::new(ex(ExprKind::Ident("m".into()))),
                        field: "len".into(),
                    }),
                ),
                RecordEntry::Field(
                    "b64".into(),
                    ex(ExprKind::Call {
                        callee: Box::new(ex(ExprKind::Ident("str".into()))),
                        type_arg: None,
                        type_args: vec![],
                        args: vec![CallArg {
                            name: None,
                            value: ex(ExprKind::Ident("snap".into())),
                            span: sp,
                        }],
                    }),
                ),
            ])))),
            span: sp,
        };
        // Pass Base64 string input to test JSON/CLI coercion -> Value::Bytes([1, 2, 3])
        let out = run_cell_block(
            bytes_in.clone(),
            body,
            BTreeMap::from([("b".into(), Value::str("AQID"))]),
        )
        .unwrap();
        let Value::Record(rec) = out else { panic!("expected record") };
        assert_eq!(rec.get("snap").unwrap().as_bytes().unwrap().as_slice(), &[1, 2, 3]);
        assert_eq!(rec.get("m").unwrap().as_bytes().unwrap().as_slice(), &[99, 2, 3]);
        assert_eq!(rec.get("popped").unwrap(), &Value::Int(77));
        assert_eq!(rec.get("sum").unwrap(), &Value::Int(104));
        assert_eq!(rec.get("rpop").unwrap(), &Value::Int(6));
        assert_eq!(rec.get("rbuf").unwrap().as_bytes().unwrap().as_slice(), &[5, 2, 3]);
        assert_eq!(
            rec.get("concat").unwrap().as_bytes().unwrap().as_slice(),
            &[1, 2, 3, 99, 2, 3]
        );
        assert_eq!(rec.get("len").unwrap(), &Value::Int(3));
        assert_eq!(rec.get("b64").unwrap(), &Value::str("AQID"));

        // 3. Invalid Base64 input returns IN003
        let bad_in = run_cell_block(
            bytes_in.clone(),
            Block { stmts: vec![], tail: Some(Box::new(ex(ExprKind::Ident("b".into())))), span: sp },
            BTreeMap::from([("b".into(), Value::str("invalid!!b64"))]),
        )
        .unwrap_err();
        assert_eq!(bad_in.code, "IN003");

        // 4. Out-of-bounds read/write -> VM003, out-of-range byte value -> VM002
        let oob_read = run_cell_block(
            bytes_in.clone(),
            Block {
                stmts: vec![],
                tail: Some(Box::new(ex(ExprKind::Index {
                    target: Box::new(ex(ExprKind::Ident("b".into()))),
                    index: Box::new(ex(ExprKind::Int(-1))),
                }))),
                span: sp,
            },
            BTreeMap::from([("b".into(), Value::bytes(vec![1, 2]))]),
        )
        .unwrap_err();
        assert_eq!(oob_read.code, "VM003");

        let bad_push = run_cell_block(
            bytes_in,
            Block {
                stmts: vec![
                    Stmt::Let {
                        name: "m".into(),
                        mutable: true,
                        ty: None,
                        value: ex(ExprKind::Ident("b".into())),
                        span: sp,
                    },
                    Stmt::Push {
                        target: "m".into(),
                        path: vec![],
                        value: ex(ExprKind::Int(256)),
                        span: sp,
                    },
                ],
                tail: None,
                span: sp,
            },
            BTreeMap::from([("b".into(), Value::bytes(vec![1, 2]))]),
        )
        .unwrap_err();
        assert_eq!(bad_push.code, "VM002");
    }

    #[test]
    fn test_vm_generics_from_json_and_generic_fn_execution() {
        use crate::abi::EffectTag;

        struct MiniJsonRegistry {
            packs: Vec<String>,
            ops: Vec<OpSpec>,
        }
        impl CapabilityRegistry for MiniJsonRegistry {
            fn packs(&self) -> &[String] {
                &self.packs
            }
            fn ops(&self) -> &[OpSpec] {
                &self.ops
            }
        }
        struct MiniJsonHost(MiniJsonRegistry);
        impl CapabilityHost for MiniJsonHost {
            fn registry(&self) -> &dyn CapabilityRegistry {
                &self.0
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
                if pack == "data" && op == "from_json" {
                    let s = args.get("text").and_then(|v| v.as_str()).unwrap_or("");
                    match serde_json::from_str::<serde_json::Value>(s) {
                        Ok(j) => Ok(Value::Ok(Box::new(Value::from_json(&j)))),
                        Err(e) => Ok(Value::err_msg("json_err", e.to_string())),
                    }
                } else {
                    Err(("VM001".into(), format!("unknown op {}.{}", pack, op)))
                }
            }
        }

        let sp = Span::default();
        let ex = |kind| Expr { kind, span: sp };

        // Types: Box<T>, Tree<T>
        // Generic fns: id<T>(x: T) -> T, swap<A, B>(p: Pair<A, B>) -> Pair<B, A>
        // Cell: parses data.from_json<Box<int>> and data.from_json<Tree<str>> and invokes id<int>(42)
        let module = Module {
            file: "gen_vm.dado".into(),
            uses: vec![],
            types: vec![
                TypeDecl {
                    name: "Box".into(),
                    type_params: vec!["T".into()],
                    ty: TypeExpr::Record(vec![("value".into(), TypeExpr::Named("T".into()))]),
                    span: sp,
                },
                TypeDecl {
                    name: "Pair".into(),
                    type_params: vec!["A".into(), "B".into()],
                    ty: TypeExpr::Record(vec![
                        ("first".into(), TypeExpr::Named("A".into())),
                        ("second".into(), TypeExpr::Named("B".into())),
                    ]),
                    span: sp,
                },
                TypeDecl {
                    name: "Tree".into(),
                    type_params: vec!["T".into()],
                    ty: TypeExpr::TaggedEnum(vec![
                        EnumVariant {
                            name: "Leaf".into(),
                            payload: Some(TypeExpr::Named("T".into())),
                        },
                        EnumVariant {
                            name: "Node".into(),
                            payload: Some(TypeExpr::Record(vec![
                                (
                                    "left".into(),
                                    TypeExpr::App("Tree".into(), vec![TypeExpr::Named("T".into())]),
                                ),
                                (
                                    "right".into(),
                                    TypeExpr::App("Tree".into(), vec![TypeExpr::Named("T".into())]),
                                ),
                            ])),
                        },
                    ]),
                    span: sp,
                },
            ],
            fns: vec![
                FnDecl {
                    name: "id".into(),
                    type_params: vec!["T".into()],
                    params: vec![("x".into(), TypeExpr::Named("T".into()))],
                    ret_ty: Some(TypeExpr::Named("T".into())),
                    extern_spec: None,
                    body: Block {
                        stmts: vec![],
                        tail: Some(Box::new(ex(ExprKind::Ident("x".into())))),
                        span: sp,
                    },
                    span: sp,
                },
                FnDecl {
                    name: "swap".into(),
                    type_params: vec!["A".into(), "B".into()],
                    params: vec![(
                        "p".into(),
                        TypeExpr::App(
                            "Pair".into(),
                            vec![TypeExpr::Named("A".into()), TypeExpr::Named("B".into())],
                        ),
                    )],
                    ret_ty: Some(TypeExpr::App(
                        "Pair".into(),
                        vec![TypeExpr::Named("B".into()), TypeExpr::Named("A".into())],
                    )),
                    extern_spec: None,
                    body: Block {
                        stmts: vec![],
                        tail: Some(Box::new(ex(ExprKind::Record(vec![
                            RecordEntry::Field(
                                "first".into(),
                                ex(ExprKind::Field {
                                    target: Box::new(ex(ExprKind::Ident("p".into()))),
                                    field: "second".into(),
                                }),
                            ),
                            RecordEntry::Field(
                                "second".into(),
                                ex(ExprKind::Field {
                                    target: Box::new(ex(ExprKind::Ident("p".into()))),
                                    field: "first".into(),
                                }),
                            ),
                        ])))),
                        span: sp,
                    },
                    span: sp,
                },
            ],
            cells: vec![CellDecl {
                name: "main".into(),
                caps: vec![],
                inputs: vec![],
                outputs: vec![
                    FieldSpec {
                        name: "boxed".into(),
                        ty: TypeExpr::App("Box".into(), vec![TypeExpr::Int(None)]),
                        default: None,
                        span: sp,
                    },
                    FieldSpec {
                        name: "tree".into(),
                        ty: TypeExpr::App("Tree".into(), vec![TypeExpr::Str(false)]),
                        default: None,
                        span: sp,
                    },
                    FieldSpec {
                        name: "id_res".into(),
                        ty: TypeExpr::Int(None),
                        default: None,
                        span: sp,
                    },
                ],
                run: Block {
                    stmts: vec![
                        Stmt::Let {
                            name: "b".into(),
                            mutable: false,
                            ty: None,
                            value: ex(ExprKind::Try(Box::new(ex(ExprKind::Call {
                                callee: Box::new(ex(ExprKind::Field {
                                    target: Box::new(ex(ExprKind::Ident("data".into()))),
                                    field: "from_json".into(),
                                })),
                                type_arg: None,
                                type_args: vec![TypeExpr::App(
                                    "Box".into(),
                                    vec![TypeExpr::Int(None)],
                                )],
                                args: vec![CallArg {
                                    name: None,
                                    value: ex(ExprKind::Str(r#"{"value": 42}"#.into())),
                                    span: sp,
                                }],
                            })))),
                            span: sp,
                        },
                        Stmt::Let {
                            name: "t".into(),
                            mutable: false,
                            ty: None,
                            value: ex(ExprKind::Try(Box::new(ex(ExprKind::Call {
                                callee: Box::new(ex(ExprKind::Field {
                                    target: Box::new(ex(ExprKind::Ident("data".into()))),
                                    field: "from_json".into(),
                                })),
                                type_arg: Some(TypeExpr::App(
                                    "Tree".into(),
                                    vec![TypeExpr::Str(false)],
                                )),
                                type_args: vec![],
                                args: vec![CallArg {
                                    name: None,
                                    value: ex(ExprKind::Str(
                                        r#"{"Node":{"left":{"Leaf":"a"},"right":{"Leaf":"b"}}}"#
                                            .into(),
                                    )),
                                    span: sp,
                                }],
                            })))),
                            span: sp,
                        },
                        Stmt::Let {
                            name: "r".into(),
                            mutable: false,
                            ty: None,
                            value: ex(ExprKind::Call {
                                callee: Box::new(ex(ExprKind::Ident("id".into()))),
                                type_arg: None,
                                type_args: vec![TypeExpr::Int(None)],
                                args: vec![CallArg {
                                    name: None,
                                    value: ex(ExprKind::Int(99)),
                                    span: sp,
                                }],
                            }),
                            span: sp,
                        },
                    ],
                    tail: Some(Box::new(ex(ExprKind::Record(vec![
                        RecordEntry::Field("boxed".into(), ex(ExprKind::Ident("b".into()))),
                        RecordEntry::Field("tree".into(), ex(ExprKind::Ident("t".into()))),
                        RecordEntry::Field("id_res".into(), ex(ExprKind::Ident("r".into()))),
                    ])))),
                    span: sp,
                },
                span: sp,
            }],
            wires: vec![],
        };

        let entry = PathBuf::from("gen_vm.dado");
        let mut mods = BTreeMap::new();
        mods.insert(entry.clone(), module);
        let prog = Program::from_modules(entry, mods);
        let mut host = MiniJsonHost(MiniJsonRegistry {
            packs: vec!["data".into()],
            ops: vec![OpSpec::new(
                "data",
                "from_json",
                None,
                EffectTag::Pure,
                &["text"],
                &[],
                Some("text"),
                true,
                "from_json<T>(text: str) -> T!",
            )],
        });
        let mut trace = NoopTraceHook;
        let mut vm = Vm::new(&prog, &mut host, &mut trace);

        let out = vm.run_entry(BTreeMap::new()).unwrap();
        assert_eq!(
            out.to_json(),
            serde_json::json!({
                "boxed": { "value": 42 },
                "tree": { "Node": { "left": { "Leaf": "a" }, "right": { "Leaf": "b" } } },
                "id_res": 99
            })
        );

        // Direct generic fn calls via run_fn / run_fn_named (used by `dado test --fn`)
        assert_eq!(vm.run_fn("id", vec![Value::str("hello")]).unwrap(), Value::str("hello"));
        let swapped = vm
            .run_fn_named(
                "swap",
                BTreeMap::from([(
                    "p".into(),
                    Value::record(BTreeMap::from([
                        ("first".into(), Value::Int(1)),
                        ("second".into(), Value::str("two")),
                    ])),
                )]),
            )
            .unwrap();
        assert_eq!(
            swapped.to_json(),
            serde_json::json!({ "first": "two", "second": 1 })
        );
    }

    #[test]
    fn test_vm_extern_call_cap001_iso_ext001_ext002_and_iso005() {
        let sp = Span::default();

        let make_prog = |cell_caps: Vec<(&str, Span)>,
                         cell_inputs: Vec<FieldSpec>,
                         cell_body: Block,
                         extra_fns: Vec<FnDecl>,
                         extra_wires: Vec<WireDecl>| {
            let mut fns = vec![
                FnDecl {
                    name: "win_open".into(),
                    type_params: vec![],
                    params: vec![
                        ("title".into(), TypeExpr::Str(false)),
                        ("w".into(), TypeExpr::Int(None)),
                    ],
                    ret_ty: Some(TypeExpr::Fallible(Box::new(TypeExpr::Handle("Window".into())))),
                    extern_spec: Some(ExternSpec {
                        abi: "c".into(),
                        symbol: "dado_win_open".into(),
                        cap: "ui.window".into(),
                    }),
                    body: Block { stmts: vec![], tail: None, span: sp },
                    span: sp,
                },
                FnDecl {
                    name: "win_title".into(),
                    type_params: vec![],
                    params: vec![("h".into(), TypeExpr::Handle("Window".into()))],
                    ret_ty: Some(TypeExpr::Str(false)),
                    extern_spec: Some(ExternSpec {
                        abi: "c".into(),
                        symbol: "dado_win_title".into(),
                        cap: "ui.window".into(),
                    }),
                    body: Block { stmts: vec![], tail: None, span: sp },
                    span: sp,
                },
            ];
            fns.extend(extra_fns);
            let cell = CellDecl {
                name: "main".into(),
                caps: cell_caps.into_iter().map(|(c, s)| (c.to_string(), s)).collect(),
                inputs: cell_inputs,
                outputs: vec![],
                run: cell_body,
                span: sp,
            };
            let m = Module {
                file: "ext.dado".into(),
                uses: vec![],
                types: vec![],
                fns,
                cells: vec![cell],
                wires: extra_wires,
            };
            let mut mods = BTreeMap::new();
            mods.insert(PathBuf::from("ext.dado"), m);
            Program::from_modules(PathBuf::from("ext.dado"), mods)
        };

        let call_open = ex(ExprKind::Call {
            callee: Box::new(ex(ExprKind::Ident("win_open".into()))),
            type_arg: None,
            type_args: vec![],
            args: vec![
                // Deliberately pass named args in reverse order to test binding!
                CallArg { name: Some("w".into()), value: ex(ExprKind::Int(800)), span: sp },
                CallArg { name: Some("title".into()), value: ex(ExprKind::Str("Demo".into())), span: sp },
            ],
        });

        // 1. Missing cap in cell -> hard CAP001 (never swallowed by !?)
        let prog_no_cap = make_prog(
            vec![],
            vec![],
            Block {
                stmts: vec![],
                tail: Some(Box::new(bin(
                    BinOp::ErrFallback,
                    call_open.clone(),
                    ex(ExprKind::Str("fallback".into())),
                ))),
                span: sp,
            },
            vec![],
            vec![],
        );
        let mut empty_host = EmptyHost(EmptyRegistry);
        let err = Vm::run_entry_quiet(&prog_no_cap, &mut empty_host, BTreeMap::new()).unwrap_err();
        assert_eq!(err.code, "CAP001");

        // 2. Wire calling @extern -> hard ISO002
        let prog_wire = make_prog(
            vec![("ui.window", sp)],
            vec![],
            Block { stmts: vec![], tail: Some(Box::new(ex(ExprKind::Int(0)))), span: sp },
            vec![],
            vec![WireDecl {
                name: "w_entry".into(),
                inputs: vec![],
                outputs: vec![],
                body: Block { stmts: vec![], tail: Some(Box::new(call_open.clone())), span: sp },
                span: sp,
            }],
        );
        let err = Vm::run_entry_quiet(&prog_wire, &mut empty_host, BTreeMap::new()).unwrap_err();
        assert_eq!(err.code, "ISO002");

        // 3. Pure fn calling @extern (from cell that HAS cap) -> hard ISO003
        let helper_fn = FnDecl {
            name: "sneaky".into(),
            type_params: vec![],
            params: vec![],
            ret_ty: Some(TypeExpr::Any),
            extern_spec: None,
            body: Block { stmts: vec![], tail: Some(Box::new(call_open.clone())), span: sp },
            span: sp,
        };
        let prog_pure_fn = make_prog(
            vec![("ui.window", sp)],
            vec![],
            Block {
                stmts: vec![],
                tail: Some(Box::new(ex(ExprKind::Call {
                    callee: Box::new(ex(ExprKind::Ident("sneaky".into()))),
                    type_arg: None,
                    type_args: vec![],
                    args: vec![],
                }))),
                span: sp,
            },
            vec![helper_fn],
            vec![],
        );
        let err = Vm::run_entry_quiet(&prog_pure_fn, &mut empty_host, BTreeMap::new()).unwrap_err();
        assert_eq!(err.code, "ISO003");
        // Calling @extern directly via run_fn also triggers ISO003
        let err_direct = Vm::run_fn_quiet(
            &prog_pure_fn,
            &mut empty_host,
            "win_open",
            vec![Value::str("Demo"), Value::Int(800)],
        )
        .unwrap_err();
        assert_eq!(err_direct.code, "ISO003");

        // 4. Matching prefix cap (`ui` satisfies `ui.window`) on default host -> hard EXT001 (not swallowed by !?)
        let prog_ext001 = make_prog(
            vec![("ui", sp)],
            vec![],
            Block {
                stmts: vec![],
                tail: Some(Box::new(bin(
                    BinOp::ErrFallback,
                    call_open.clone(),
                    ex(ExprKind::Str("fallback".into())),
                ))),
                span: sp,
            },
            vec![],
            vec![],
        );
        let err = Vm::run_entry_quiet(&prog_ext001, &mut empty_host, BTreeMap::new()).unwrap_err();
        assert_eq!(err.code, "EXT001");

        // 5. Custom extern host: verifies arg order, handle display/eq, EXT002 on closed handle, and ISO005 on cell boundary
        struct MockExternHost {
            reg: EmptyRegistry,
            close_on_title: bool,
        }
        impl CapabilityHost for MockExternHost {
            fn registry(&self) -> &dyn CapabilityRegistry { &self.reg }
            fn committed_ops(&self) -> usize { 0 }
            fn invoke(&mut self, p: &str, o: &str, _: &BTreeMap<String, Value>) -> Result<Value, (String, String)> {
                Err(("CAP_UNKNOWN".into(), format!("{}.{}", p, o)))
            }
            fn invoke_extern(
                &mut self,
                abi: &str,
                symbol: &str,
                _cap: &str,
                args: &[(&str, Value)],
            ) -> Result<Value, (String, String)> {
                assert_eq!(abi, "c");
                match symbol {
                    "dado_win_open" => {
                        assert_eq!(args.len(), 2);
                        assert_eq!(args[0].0, "title");
                        assert_eq!(args[0].1, Value::str("Demo"));
                        assert_eq!(args[1].0, "w");
                        assert_eq!(args[1].1, Value::Int(800));
                        Ok(Value::handle("Window", 42))
                    }
                    "dado_win_title" => {
                        assert_eq!(args[0].0, "h");
                        if let Value::Handle(ref hd) = args[0].1 {
                            if self.close_on_title {
                                hd.closed.set(true);
                            }
                            Ok(Value::str(format!("title:{}", hd.id)))
                        } else {
                            Err(("TYP002".into(), "expected handle".into()))
                        }
                    }
                    _ => Err(("EXT001".into(), symbol.into())),
                }
            }
        }

        // 5a. Happy path: open handle, inspect str(h), call win_title(h), return string summary (no handle escapes!)
        let prog_ok = make_prog(
            vec![("ui.window", sp)],
            vec![],
            Block {
                stmts: vec![
                    Stmt::Let {
                        name: "h".into(),
                        mutable: false,
                        ty: None,
                        value: ex(ExprKind::Try(Box::new(call_open.clone()))),
                        span: sp,
                    },
                    Stmt::Let {
                        name: "t".into(),
                        mutable: false,
                        ty: None,
                        value: ex(ExprKind::Call {
                            callee: Box::new(ex(ExprKind::Ident("win_title".into()))),
                            type_arg: None,
                            type_args: vec![],
                            args: vec![CallArg {
                                name: None,
                                value: ex(ExprKind::Ident("h".into())),
                                span: sp,
                            }],
                        }),
                        span: sp,
                    },
                ],
                tail: Some(Box::new(ex(ExprKind::Record(vec![
                    RecordEntry::Field(
                        "disp".into(),
                        ex(ExprKind::Call {
                            callee: Box::new(ex(ExprKind::Ident("str".into()))),
                            type_arg: None,
                            type_args: vec![],
                            args: vec![CallArg {
                                name: None,
                                value: ex(ExprKind::Ident("h".into())),
                                span: sp,
                            }],
                        }),
                    ),
                    RecordEntry::Field("title".into(), ex(ExprKind::Ident("t".into()))),
                ])))),
                span: sp,
            },
            vec![],
            vec![],
        );
        let mut mhost = MockExternHost { reg: EmptyRegistry, close_on_title: false };
        let ok_val = Vm::run_entry_quiet(&prog_ok, &mut mhost, BTreeMap::new()).unwrap();
        assert_eq!(
            ok_val.to_json(),
            serde_json::json!({ "disp": "<handle:Window#42>", "title": "title:42" })
        );

        // 5b. Use-after-close: second win_title(h) after h is closed -> hard EXT002 (never swallowed by !?)
        let prog_uac = make_prog(
            vec![("ui.window", sp)],
            vec![],
            Block {
                stmts: vec![
                    Stmt::Let {
                        name: "h".into(),
                        mutable: false,
                        ty: None,
                        value: ex(ExprKind::Try(Box::new(call_open.clone()))),
                        span: sp,
                    },
                    Stmt::Expr(ex(ExprKind::Call {
                        callee: Box::new(ex(ExprKind::Ident("win_title".into()))),
                        type_arg: None,
                        type_args: vec![],
                        args: vec![CallArg {
                            name: None,
                            value: ex(ExprKind::Ident("h".into())),
                            span: sp,
                        }],
                    })),
                ],
                tail: Some(Box::new(bin(
                    BinOp::ErrFallback,
                    ex(ExprKind::Call {
                        callee: Box::new(ex(ExprKind::Ident("win_title".into()))),
                        type_arg: None,
                        type_args: vec![],
                        args: vec![CallArg {
                            name: None,
                            value: ex(ExprKind::Ident("h".into())),
                            span: sp,
                        }],
                    }),
                    ex(ExprKind::Str("swallowed".into())),
                ))),
                span: sp,
            },
            vec![],
            vec![],
        );
        let mut mhost_close = MockExternHost { reg: EmptyRegistry, close_on_title: true };
        let err_uac = Vm::run_entry_quiet(&prog_uac, &mut mhost_close, BTreeMap::new()).unwrap_err();
        assert_eq!(err_uac.code, "EXT002");

        // 5c. Returning handle across cell boundary -> hard ISO005
        let prog_escape_out = make_prog(
            vec![("ui.window", sp)],
            vec![],
            Block {
                stmts: vec![],
                tail: Some(Box::new(ex(ExprKind::Try(Box::new(call_open))))),
                span: sp,
            },
            vec![],
            vec![],
        );
        let mut mhost2 = MockExternHost { reg: EmptyRegistry, close_on_title: false };
        let err_out = Vm::run_entry_quiet(&prog_escape_out, &mut mhost2, BTreeMap::new()).unwrap_err();
        assert_eq!(err_out.code, "ISO005");

        // 5d. Passing handle into cell input -> hard ISO005
        let prog_escape_in = make_prog(
            vec![],
            vec![FieldSpec {
                name: "x".into(),
                ty: TypeExpr::Any,
                default: None,
                span: sp,
            }],
            Block {
                stmts: vec![],
                tail: Some(Box::new(ex(ExprKind::Int(1)))),
                span: sp,
            },
            vec![],
            vec![],
        );
        let err_in = Vm::run_entry_quiet(
            &prog_escape_in,
            &mut mhost2,
            BTreeMap::from([("x".into(), Value::handle("Window", 1))]),
        )
        .unwrap_err();
        assert_eq!(err_in.code, "ISO005");
    }
}
