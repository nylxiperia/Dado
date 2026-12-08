use crate::abi::CapabilityRegistry;
use crate::ast::*;
use crate::loader::{ModuleScope, Program};
use std::path::Path;
use crate::value::{Value, intern_str};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum BuiltinId {
    Ok,
    Str,
    Int,
    Float,
    Map,
    FlatMap,
    FilterMap,
    Filter,
    Take,
    Skip,
    Slice,
    Reverse,
    Unique,
    Sum,
    SortBy,
    Fold,
    Any,
    All,
    Find,
    GroupBy,
    Keys,
    Values,
    Entries,
}

impl BuiltinId {
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "ok" => BuiltinId::Ok,
            "str" => BuiltinId::Str,
            "int" => BuiltinId::Int,
            "float" => BuiltinId::Float,
            "map" => BuiltinId::Map,
            "flat_map" => BuiltinId::FlatMap,
            "filter_map" => BuiltinId::FilterMap,
            "filter" => BuiltinId::Filter,
            "take" => BuiltinId::Take,
            "skip" => BuiltinId::Skip,
            "slice" => BuiltinId::Slice,
            "reverse" => BuiltinId::Reverse,
            "unique" => BuiltinId::Unique,
            "sum" => BuiltinId::Sum,
            "sort_by" => BuiltinId::SortBy,
            "fold" => BuiltinId::Fold,
            "any" => BuiltinId::Any,
            "all" => BuiltinId::All,
            "find" => BuiltinId::Find,
            "group_by" => BuiltinId::GroupBy,
            "keys" => BuiltinId::Keys,
            "values" => BuiltinId::Values,
            "entries" => BuiltinId::Entries,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy)]
pub enum Op {
    // Constants & literals
    LoadConst(u32),
    LoadNone,
    LoadTrue,
    LoadFalse,
    LoadInt(i32),

    // Locals (flat array slots)
    LoadLocal(u16),
    MoveLocal(u16),
    StoreLocal(u16),

    // Fused zero-clone superinstructions
    IncLocal(u16),
    DecLocal(u16),
    LoadLocalField { slot: u16, str_id: u32 },
    MoveLocalField { slot: u16, str_id: u32 },
    LoadLocalLen(u16),
    LoadLocalIndexLocal { target: u16, idx: u16 },
    LoadLocalEqConst { slot: u16, const_idx: u32 },
    LoadLocalNeConst { slot: u16, const_idx: u32 },
    LoadLocalLtLocal { lhs: u16, rhs: u16 },
    LoadLocalIntAdd { slot: u16, imm: i32 },
    LoadLocalGeInt { slot: u16, imm: i32 },
    LoadLocalLeInt { slot: u16, imm: i32 },
    JumpIfLocalNeConst { slot: u16, const_idx: u16, target: u32 },
    JumpIfLocalEqConst { slot: u16, const_idx: u16, target: u32 },
    JumpIfLocalGeLocal { lhs: u16, rhs: u16, target: u32 },

    // Stack ops
    Pop,
    PopN(u16),

    // Containers & FStr
    BuildList(u32),
    BuildRecord(u32),
    NewRecord,
    RecordSetField(u32),
    RecordSpread,
    ConcatFStr(u32),
    MakeVariant { tag: u32, has_payload: bool },

    // Field / Index / Slice / Mutations
    GetField(u32),
    GetLen,
    IndexGet,
    IndexSet(u16),
    LocalPush(u16),
    LocalPop(u16),
    LocalRemove(u16),
    PathAssign { slot: u16, path_id: u32 },
    PathPush { slot: u16, path_id: u32 },
    PathPop { slot: u16, path_id: u32 },
    PathRemove { slot: u16, path_id: u32 },
    Slice(u8), // bit 0 = has_start, bit 1 = has_end

    // Unary & Binary ops
    Not,
    Neg,
    BitNot,
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,

    // Control flow
    Jump(u32),
    JumpUnwind { target: u32, stack_depth: u16, err_pops: u16 },
    JumpIfFalseIf(u32),
    JumpIfFalseWhile(u32),
    JumpIfFalseAnd(u32),
    JumpIfTrueOr(u32),
    AssertBoolAnd,
    AssertBoolOr,
    JumpIfNotNone(u32),

    // Loops
    Tick,
    ForInit(u16), // base_slot: iter=base, idx=base+1, var=base+2
    ForNext { base_slot: u16, end_ip: u32 },

    // Match
    MatchStrTable { table_id: u32, default_ip: u32 },
    MatchNone(u32),
    MatchBool { val: bool, miss_ip: u32 },
    MatchInt { const_idx: u32, miss_ip: u32 },
    MatchStr { str_id: u32, miss_ip: u32 },
    MatchOk { slot: u16, miss_ip: u32 },
    MatchErr { slot: u16, miss_ip: u32 },
    MatchSome { slot: u16, miss_ip: u32 },
    MatchVariant { tag: u32, has_payload: bool, jump_if_no: u32 },
    FaultMatch,

    // Errors & Results
    Try,
    MakeErr(bool), // has_detail
    PushErrHandler(u32),
    PopErrHandlerUnwrap(u32),

    // Calls & Closures
    MakeClosure(u32),
    CallFnDirect { fn_id: u32, argc: u16 },
    CallFnMapped { fn_id: u32, map_id: u32 },
    CallBuiltin(u32),
    CallPack(u32),
    CallExtern { site: u32, argc: u8 },
    CallCell(u32),
    CallWire(u32),
    CallDynamic(u16),
    Perform { site: u32, argc: u8 },
    EnterHandleBody(u32),
    Return,

    // Runtime fault descriptor
    FaultRuntime(u32),

    // Trace hooks (ONLY emitted when trace.is_active() == true)
    TraceStmtLine(u32),
    TraceLet { slot: u16, line: u32 },
    TracePipe { str_id: u32, line: u32 },
}

#[derive(Debug, Clone)]
pub struct ScopeVarRange {
    pub slot: u16,
    pub name: String,
    pub start_ip: u32,
    pub end_ip: u32,
}

#[derive(Debug, Clone)]
pub struct Chunk {
    pub name: String,
    pub ops: Vec<Op>,
    pub lines: Vec<u32>,
    pub num_locals: u16,
    pub num_params: u16,
    pub owner_split: u16,
    pub slot_names: Vec<String>,
    pub scope_ranges: Vec<ScopeVarRange>,
    pub capture_dst_slots: Vec<u16>,
}

impl Chunk {
    pub fn var_name_at(&self, slot: u16, ip: usize) -> &str {
        let ip_u32 = ip as u32;
        for r in self.scope_ranges.iter().rev() {
            if r.slot == slot && r.start_ip <= ip_u32 && ip_u32 < r.end_ip {
                return &r.name;
            }
        }
        self.slot_names
            .get(slot.saturating_sub(self.owner_split) as usize)
            .map(|s| s.as_str())
            .unwrap_or("")
    }
}

#[derive(Debug, Clone)]
pub struct PackCallSite {
    pub op_id: usize,
    pub pack: String,
    pub op: String,
    pub cap: Option<String>,
    pub arg_bindings: Vec<Option<String>>,
    pub type_arg: Option<TypeExpr>,
}

#[derive(Debug, Clone)]
pub struct ExternCallSite {
    pub abi: String,
    pub symbol: String,
    pub cap: String,
    pub param_names: Vec<String>,
    pub ret_ty: Option<TypeExpr>,
}

#[derive(Debug, Clone)]
pub struct PerformSite {
    pub eff_canon: String,
    pub op_name: String,
    pub ret_ty: TypeExpr,
}

#[derive(Debug, Clone)]
pub struct HandleClauseDesc {
    pub eff_canon: String,
    pub op_name: String,
    pub chunk_id: u32,
    pub param_count: u16,
}

#[derive(Debug, Clone)]
pub struct HandleDesc {
    pub body_chunk_id: u32,
    pub body_capture_src_slots: Vec<u16>,
    pub owner_split: u16,
    pub clauses: Vec<HandleClauseDesc>,
}

#[derive(Debug, Clone)]
pub struct BuiltinCallSite {
    pub id: BuiltinId,
    pub has_pipe: bool,
    pub arg_names: Vec<Option<String>>,
}

#[derive(Debug, Clone)]
pub struct UnitCallSite {
    pub unit_id: u32,
    pub has_pipe: bool,
    pub arg_names: Vec<Option<String>>,
}

#[derive(Debug, Clone)]
pub struct FnArgMap {
    pub total_pushed: u16,
    pub param_sources: Vec<Option<u16>>,
    pub move_mask: Vec<bool>,
}

#[derive(Debug, Clone)]
pub struct ClosureDesc {
    pub chunk_id: u32,
    pub params: Vec<String>,
    pub capture_src_slots: Vec<u16>,
    pub has_try: bool,
}

#[derive(Debug, Clone)]
pub struct FaultDesc {
    pub code: &'static str,
    pub msg: String,
    pub hint: Option<String>,
}

#[derive(Debug, Clone)]
pub struct CompiledFieldSpec {
    pub name: String,
    pub ty: TypeExpr,
    pub default_chunk: Option<u32>,
    pub line: usize,
}

#[derive(Debug, Clone)]
pub struct FnMeta {
    pub name: String,
    pub type_params: Vec<String>,
    pub chunk_id: u32,
    pub param_names: Vec<String>,
    pub param_types: Vec<TypeExpr>,
    pub ret_ty: Option<TypeExpr>,
}

#[derive(Debug, Clone)]
pub struct CellMeta {
    pub name: String,
    pub chunk_id: u32,
    pub caps: Vec<String>,
    pub inputs: Vec<CompiledFieldSpec>,
    pub outputs: Vec<FieldSpec>,
}

#[derive(Debug, Clone)]
pub struct WireMeta {
    pub name: String,
    pub chunk_id: u32,
    pub inputs: Vec<CompiledFieldSpec>,
    pub outputs: Vec<FieldSpec>,
}

#[derive(Debug, Clone, Copy)]
pub enum EntryTarget {
    Wire(u32),
    Cell(u32),
}

#[derive(Debug, Clone, Copy)]
pub enum PathSegDesc {
    Field(u32), // str_id into CompiledProgram::strings
    Index,      // index value popped from operand stack (pushed left-to-right)
}

#[derive(Debug, Clone)]
pub struct MutPathDesc {
    pub segs: Vec<PathSegDesc>,
    pub num_indices: u16,
}

#[derive(Debug, Clone)]
pub struct RecordShape {
    pub keys: Rc<[Rc<str>]>,
    pub eval_count: usize,
    pub eval_to_sorted: Vec<usize>,
    pub is_already_sorted: bool,
}

#[derive(Debug, Clone)]
pub struct CompiledProgram {
    pub chunks: Vec<Chunk>,
    pub consts: Vec<Value>,
    pub strings: Vec<Rc<str>>,
    pub record_shapes: Vec<RecordShape>,
    pub mut_paths: Vec<MutPathDesc>,
    pub str_tables: Vec<HashMap<String, u32>>,
    pub pack_sites: Vec<PackCallSite>,
    pub extern_sites: Vec<ExternCallSite>,
    pub perform_sites: Vec<PerformSite>,
    pub handle_descs: Vec<HandleDesc>,
    pub builtin_sites: Vec<BuiltinCallSite>,
    pub unit_sites: Vec<UnitCallSite>,
    pub fn_arg_maps: Vec<FnArgMap>,
    pub closure_descs: Vec<ClosureDesc>,
    pub fault_descs: Vec<FaultDesc>,
    pub fns: Vec<FnMeta>,
    pub cells: Vec<CellMeta>,
    pub wires: Vec<WireMeta>,
    pub fn_by_name: HashMap<String, u32>,
    pub cell_by_name: HashMap<String, u32>,
    pub wire_by_name: HashMap<String, u32>,
    pub entry_target: Option<EntryTarget>,
    pub entry_module_loaded: bool,
}

#[derive(Debug, Clone, Copy)]
struct LocalBinding {
    slot: u16,
    mutable: bool,
}

struct LoopCtx {
    continue_ip: u32,
    break_patches: Vec<usize>,
    stack_depth: u16,
    err_handler_depth: u16,
}

struct InlineRetCtx {
    ret_patches: Vec<usize>,
    stack_depth: u16,
    err_handler_depth: u16,
}

struct CompileFrame {
    name: String,
    ops: Vec<Op>,
    lines: Vec<u32>,
    cur_slot: u16,
    max_locals: u16,
    owner_split: u16,
    is_clause: bool,
    slot_names: Vec<String>,
    scope_ranges: Vec<ScopeVarRange>,
    scopes: Vec<HashMap<String, LocalBinding>>,
    scope_barrier: usize,
    scope_slot_bases: Vec<u16>,
    scope_range_indices: Vec<Vec<usize>>,
    capture_map: HashMap<String, u16>, // name -> child slot
    capture_dst_slots: Vec<u16>,
    capture_src_slots: Vec<u16>,
    num_params: u16,
    reuse_slots: bool,
    loops: Vec<LoopCtx>,
    inline_rets: Vec<InlineRetCtx>,
    stack_depth: u16,
    err_handler_depth: u16,
}

impl CompileFrame {
    fn new(name: String, num_params: u16, reuse_slots: bool) -> Self {
        Self {
            name,
            ops: Vec::new(),
            lines: Vec::new(),
            cur_slot: 0,
            max_locals: 0,
            owner_split: 0,
            is_clause: false,
            slot_names: Vec::new(),
            scope_ranges: Vec::new(),
            scopes: vec![HashMap::new()],
            scope_barrier: 0,
            scope_slot_bases: vec![0],
            scope_range_indices: vec![Vec::new()],
            capture_map: HashMap::new(),
            capture_dst_slots: Vec::new(),
            capture_src_slots: Vec::new(),
            num_params,
            reuse_slots,
            loops: Vec::new(),
            inline_rets: Vec::new(),
            stack_depth: 0,
            err_handler_depth: 0,
        }
    }

    fn new_clause(name: String, num_params: u16, owner_split: u16, reuse_slots: bool) -> Self {
        Self {
            name,
            ops: Vec::new(),
            lines: Vec::new(),
            cur_slot: owner_split,
            max_locals: owner_split,
            owner_split,
            is_clause: true,
            slot_names: Vec::new(),
            scope_ranges: Vec::new(),
            scopes: vec![HashMap::new()],
            scope_barrier: 0,
            scope_slot_bases: vec![owner_split],
            scope_range_indices: vec![Vec::new()],
            capture_map: HashMap::new(),
            capture_dst_slots: Vec::new(),
            capture_src_slots: Vec::new(),
            num_params,
            reuse_slots,
            loops: Vec::new(),
            inline_rets: Vec::new(),
            stack_depth: 0,
            err_handler_depth: 0,
        }
    }

    fn current_ip(&self) -> u32 {
        self.ops.len() as u32
    }

    fn emit(&mut self, op: Op, line: usize) -> usize {
        let idx = self.ops.len();
        self.ops.push(op);
        self.lines.push(line as u32);
        idx
    }

    fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
        self.scope_slot_bases.push(self.cur_slot);
        self.scope_range_indices.push(Vec::new());
    }

    fn pop_scope(&mut self) {
        self.scopes.pop();
        let base_slot = self.scope_slot_bases.pop().unwrap_or(0);
        if self.reuse_slots {
            self.cur_slot = base_slot;
        }
        let end_ip = self.current_ip();
        if let Some(indices) = self.scope_range_indices.pop() {
            for idx in indices {
                self.scope_ranges[idx].end_ip = end_ip;
            }
        }
    }

    fn alloc_raw_slot(&mut self, name: String) -> u16 {
        let slot = self.cur_slot;
        self.cur_slot += 1;
        if self.cur_slot > self.max_locals {
            self.max_locals = self.cur_slot;
        }
        let idx = (slot - self.owner_split) as usize;
        if idx < self.slot_names.len() {
            self.slot_names[idx] = name;
        } else {
            self.slot_names.push(name);
        }
        slot
    }

    fn declare_var(&mut self, name: String, mutable: bool, start_ip: u32) -> u16 {
        let slot = self.alloc_raw_slot(name.clone());
        let range_idx = self.scope_ranges.len();
        self.scope_ranges.push(ScopeVarRange {
            slot,
            name: name.clone(),
            start_ip,
            end_ip: u32::MAX,
        });
        if let Some(top_indices) = self.scope_range_indices.last_mut() {
            top_indices.push(range_idx);
        }
        if let Some(top_scope) = self.scopes.last_mut() {
            top_scope.insert(name, LocalBinding { slot, mutable });
        }
        slot
    }

    fn lookup_local(&self, name: &str) -> Option<LocalBinding> {
        for scope in self.scopes[self.scope_barrier..].iter().rev() {
            if let Some(b) = scope.get(name) {
                return Some(*b);
            }
        }
        if self.scope_barrier == 0 {
            if let Some(&slot) = self.capture_map.get(name) {
                return Some(LocalBinding { slot, mutable: false });
            }
        }
        None
    }

    fn finish(mut self) -> (Chunk, Vec<u16>) {
        let end_ip = self.current_ip();
        for r in &mut self.scope_ranges {
            if r.end_ip == u32::MAX {
                r.end_ip = end_ip;
            }
        }
        let chunk = Chunk {
            name: self.name,
            ops: self.ops,
            lines: self.lines,
            num_locals: self.max_locals - self.owner_split,
            num_params: self.num_params,
            owner_split: self.owner_split,
            slot_names: self.slot_names,
            scope_ranges: self.scope_ranges,
            capture_dst_slots: self.capture_dst_slots,
        };
        (chunk, self.capture_src_slots)
    }
}

struct Compiler<'a> {
    prog: &'a Program,
    cur_mod: &'a Path,
    cur_type_params: &'a [String],
    registry: &'a dyn CapabilityRegistry,
    trace_active: bool,
    chunks: Vec<Chunk>,
    consts: Vec<Value>,
    strings: Vec<Rc<str>>,
    string_intern: HashMap<String, u32>,
    record_shapes: Vec<RecordShape>,
    mut_paths: Vec<MutPathDesc>,
    str_tables: Vec<HashMap<String, u32>>,
    pack_sites: Vec<PackCallSite>,
    extern_sites: Vec<ExternCallSite>,
    perform_sites: Vec<PerformSite>,
    handle_descs: Vec<HandleDesc>,
    effect_ops: HashMap<(String, String), (Vec<String>, TypeExpr)>,
    builtin_sites: Vec<BuiltinCallSite>,
    unit_sites: Vec<UnitCallSite>,
    fn_arg_maps: Vec<FnArgMap>,
    closure_descs: Vec<ClosureDesc>,
    fault_descs: Vec<FaultDesc>,
    fn_by_canon: HashMap<String, u32>,
    fn_params: Vec<Vec<String>>,
    fn_decls: Vec<&'a FnDecl>,
    fn_mod_paths: Vec<&'a Path>,
    fn_inlineable: Vec<bool>,
    inlining_stack: Vec<u32>,
    cell_by_canon: HashMap<String, u32>,
    wire_by_canon: HashMap<String, u32>,
    tagged_enums: HashSet<String>,
    frames: Vec<CompileFrame>,
}

fn collect_tagged_enum_names(types: &std::collections::BTreeMap<String, TypeDecl>) -> HashSet<String> {
    let mut out = HashSet::new();
    for name in types.keys() {
        let mut cur = name.as_str();
        let mut visiting = HashSet::new();
        while visiting.insert(cur) {
            let Some(decl) = types.get(cur) else { break };
            match &decl.ty {
                TypeExpr::TaggedEnum(_) => {
                    out.insert(name.clone());
                    break;
                }
                TypeExpr::Named(next) | TypeExpr::App(next, _) => cur = next.as_str(),
                _ => break,
            }
        }
    }
    out
}

impl<'a> Compiler<'a> {
    fn new(prog: &'a Program, registry: &'a dyn CapabilityRegistry, trace_active: bool) -> Self {
        let tagged_enums = collect_tagged_enum_names(&prog.canon_types);
        let extern_fns: HashSet<String> = prog
            .canon_fns
            .iter()
            .filter(|(_, (_, fdecl))| fdecl.extern_spec.is_some())
            .map(|(ckey, _)| ckey.clone())
            .collect();
        let empty_scope = ModuleScope::default();
        let mut fn_by_canon = HashMap::new();
        let mut fn_params = Vec::new();
        let mut fn_decls = Vec::new();
        let mut fn_mod_paths = Vec::new();
        let mut fn_inlineable = Vec::new();
        for (i, (ckey, (mpath, fdecl))) in prog.canon_fns.iter().enumerate() {
            fn_by_canon.insert(ckey.clone(), i as u32);
            fn_params.push(fdecl.params.iter().map(|(p, _)| p.clone()).collect());
            fn_decls.push(fdecl);
            fn_mod_paths.push(mpath.as_path());
            let sc = prog.scopes.get(mpath).unwrap_or(&empty_scope);
            fn_inlineable.push(is_inlineable_fn(
                fdecl,
                registry,
                sc,
                &tagged_enums,
                &extern_fns,
            ));
        }
        let mut cell_by_canon = HashMap::new();
        for (i, ckey) in prog.canon_cells.keys().enumerate() {
            cell_by_canon.insert(ckey.clone(), i as u32);
        }
        let mut wire_by_canon = HashMap::new();
        for (i, wkey) in prog.canon_wires.keys().enumerate() {
            wire_by_canon.insert(wkey.clone(), i as u32);
        }
        let mut effect_ops: HashMap<(String, String), (Vec<String>, TypeExpr)> = HashMap::new();
        for (ekey, (_mpath, edecl)) in &prog.canon_effects {
            for op in &edecl.ops {
                let pnames = op.params.iter().map(|(p, _)| p.clone()).collect();
                effect_ops.insert((ekey.clone(), op.name.clone()), (pnames, op.ret_ty.clone()));
            }
        }

        Self {
            prog,
            cur_mod: prog.entry_file.as_path(),
            cur_type_params: &[],
            registry,
            trace_active,
            chunks: Vec::new(),
            consts: Vec::new(),
            strings: Vec::new(),
            string_intern: HashMap::new(),
            record_shapes: Vec::new(),
            mut_paths: Vec::new(),
            str_tables: Vec::new(),
            pack_sites: Vec::new(),
            extern_sites: Vec::new(),
            perform_sites: Vec::new(),
            handle_descs: Vec::new(),
            effect_ops,
            builtin_sites: Vec::new(),
            unit_sites: Vec::new(),
            fn_arg_maps: Vec::new(),
            closure_descs: Vec::new(),
            fault_descs: Vec::new(),
            fn_by_canon,
            fn_params,
            fn_decls,
            fn_mod_paths,
            fn_inlineable,
            inlining_stack: Vec::new(),
            cell_by_canon,
            wire_by_canon,
            tagged_enums,
            frames: Vec::new(),
        }
    }

    fn cur_scope(&self) -> Option<&'a ModuleScope> {
        self.prog.scopes.get(self.cur_mod)
    }

    fn is_tagged_enum_in_scope(&self, name: &str) -> bool {
        self.cur_scope()
            .and_then(|sc| sc.types.get(name))
            .is_some_and(|ck| self.tagged_enums.contains(ck))
    }

    fn resolve_cell_id(&self, name: &str) -> Option<u32> {
        self.cur_scope()
            .and_then(|sc| sc.cells.get(name))
            .and_then(|ck| self.cell_by_canon.get(ck).copied())
    }

    fn resolve_wire_id(&self, name: &str) -> Option<u32> {
        self.cur_scope()
            .and_then(|sc| sc.wires.get(name))
            .and_then(|ck| self.wire_by_canon.get(ck).copied())
    }

    fn resolve_fn_id(&self, name: &str) -> Option<u32> {
        self.cur_scope()
            .and_then(|sc| sc.fns.get(name))
            .and_then(|ck| self.fn_by_canon.get(ck).copied())
    }

    fn qualify_type(&self, ty: &TypeExpr) -> TypeExpr {
        if let Some(sc) = self.cur_scope() {
            Program::qualify_type_expr_bound(ty, sc, self.cur_type_params)
        } else {
            ty.clone()
        }
    }

    fn frame(&mut self) -> &mut CompileFrame {
        self.frames.last_mut().expect("no active compile frame")
    }

    fn intern_string(&mut self, s: &str) -> u32 {
        if let Some(&id) = self.string_intern.get(s) {
            return id;
        }
        let id = self.strings.len() as u32;
        self.strings.push(intern_str(s));
        self.string_intern.insert(s.to_string(), id);
        id
    }

    fn intern_rc(&mut self, s: &str) -> Rc<str> {
        let id = self.intern_string(s);
        self.strings[id as usize].clone()
    }

    fn add_const(&mut self, v: Value) -> u32 {
        let id = self.consts.len() as u32;
        self.consts.push(v);
        id
    }

    fn add_fault(&mut self, code: &'static str, msg: String, hint: Option<String>) -> u32 {
        let id = self.fault_descs.len() as u32;
        self.fault_descs.push(FaultDesc { code, msg, hint });
        id
    }

    fn compile_mut_path(&mut self, path: &[PathSeg]) -> (u32, u16) {
        let mut segs = Vec::with_capacity(path.len());
        let mut num_indices = 0u16;
        for seg in path {
            match seg {
                PathSeg::Field(f) => {
                    let sid = self.intern_string(f);
                    segs.push(PathSegDesc::Field(sid));
                }
                PathSeg::Index(idx_expr) => {
                    self.compile_expr(idx_expr);
                    num_indices += 1;
                    segs.push(PathSegDesc::Index);
                }
            }
        }
        let path_id = self.mut_paths.len() as u32;
        self.mut_paths.push(MutPathDesc { segs, num_indices });
        (path_id, num_indices)
    }

    fn emit(&mut self, op: Op, line: usize) -> usize {
        self.frame().emit(op, line)
    }

    fn current_ip(&self) -> u32 {
        self.frames.last().expect("no active compile frame").current_ip()
    }

    fn resolve_var_in(&mut self, frame_idx: usize, name: &str) -> Option<LocalBinding> {
        if let Some(b) = self.frames[frame_idx].lookup_local(name) {
            return Some(b);
        }
        if frame_idx == 0 || self.frames[frame_idx].scope_barrier > 0 {
            return None;
        }
        if self.frames[frame_idx].is_clause {
            // Handler clauses directly access enclosing owner frame slots (preserving `let mut`).
            return self.resolve_var_in(frame_idx - 1, name);
        }
        let parent_binding = self.resolve_var_in(frame_idx - 1, name)?;
        let f = &mut self.frames[frame_idx];
        let child_slot = f.alloc_raw_slot(name.to_string());
        f.scope_ranges.push(ScopeVarRange {
            slot: child_slot,
            name: name.to_string(),
            start_ip: 0,
            end_ip: u32::MAX,
        });
        f.capture_map.insert(name.to_string(), child_slot);
        f.capture_dst_slots.push(child_slot);
        f.capture_src_slots.push(parent_binding.slot);
        Some(LocalBinding {
            slot: child_slot,
            mutable: false,
        })
    }

    fn resolve_var(&mut self, name: &str) -> Option<LocalBinding> {
        let top = self.frames.len() - 1;
        self.resolve_var_in(top, name)
    }

    fn patch_jump(&mut self, idx: usize, target: u32) {
        match &mut self.frame().ops[idx] {
            Op::Jump(t)
            | Op::JumpIfFalseIf(t)
            | Op::JumpIfFalseWhile(t)
            | Op::JumpIfFalseAnd(t)
            | Op::JumpIfTrueOr(t)
            | Op::JumpIfNotNone(t)
            | Op::PushErrHandler(t)
            | Op::PopErrHandlerUnwrap(t)
            | Op::MatchNone(t) => *t = target,
            Op::JumpUnwind { target: t, .. }
            | Op::JumpIfLocalNeConst { target: t, .. }
            | Op::JumpIfLocalEqConst { target: t, .. }
            | Op::JumpIfLocalGeLocal { target: t, .. } => *t = target,
            Op::ForNext { end_ip, .. } => *end_ip = target,
            Op::MatchStrTable { default_ip, .. } => *default_ip = target,
            Op::MatchBool { miss_ip, .. }
            | Op::MatchInt { miss_ip, .. }
            | Op::MatchStr { miss_ip, .. }
            | Op::MatchOk { miss_ip, .. }
            | Op::MatchErr { miss_ip, .. }
            | Op::MatchSome { miss_ip, .. } => *miss_ip = target,
            Op::MatchVariant { jump_if_no, .. } => *jump_if_no = target,
            other => panic!("cannot patch non-jump op {:?}", other),
        }
    }

    fn compile_block(&mut self, block: &Block) {
        self.frame().push_scope();
        for stmt in &block.stmts {
            self.compile_stmt(stmt);
        }
        if let Some(tail) = &block.tail {
            if self.trace_active {
                self.emit(Op::TraceStmtLine(tail.span.line as u32), tail.span.line);
            }
            self.compile_expr(tail);
        } else {
            self.emit(Op::LoadNone, block.span.line);
            self.frame().stack_depth += 1;
        }
        self.frame().pop_scope();
    }

    fn compile_stmt(&mut self, stmt: &Stmt) {
        match stmt {
            Stmt::Let { name, mutable, value, span, .. } => {
                if self.trace_active {
                    self.emit(Op::TraceStmtLine(span.line as u32), span.line);
                }
                self.compile_expr(value);
                let after_store_ip = self.current_ip() + 1;
                let slot = self.frame().declare_var(name.clone(), *mutable, after_store_ip);
                self.emit(Op::StoreLocal(slot), span.line);
                self.frame().stack_depth -= 1;
                if self.trace_active {
                    self.emit(
                        Op::TraceLet {
                            slot,
                            line: span.line as u32,
                        },
                        span.line,
                    );
                }
            }
            Stmt::Assign { name, path, value, span } => {
                if self.trace_active {
                    self.emit(Op::TraceStmtLine(span.line as u32), span.line);
                }
                match self.resolve_var(name) {
                    None => {
                        let fid = self.add_fault(
                            "NAM001",
                            format!("undefined variable '{}'", name),
                            None,
                        );
                        self.emit(Op::FaultRuntime(fid), span.line);
                    }
                    Some(b) if !b.mutable => {
                        let fid = self.add_fault(
                            "MUT001",
                            format!("cannot reassign immutable variable '{}'", name),
                            Some(format!("declare with 'let mut {} = ...'", name)),
                        );
                        self.emit(Op::FaultRuntime(fid), span.line);
                    }
                    Some(b) if path.is_empty() => {
                        // Fused `x = x + 1` / `x = x - 1`
                        let fused = match &value.kind {
                            ExprKind::Binary { op: BinOp::Add, left, right } => {
                                match (&left.kind, &right.kind) {
                                    (ExprKind::Ident(lhs_name), ExprKind::Int(1)) if lhs_name == name => {
                                        Some(Op::IncLocal(b.slot))
                                    }
                                    _ => None,
                                }
                            }
                            ExprKind::Binary { op: BinOp::Sub, left, right } => {
                                match (&left.kind, &right.kind) {
                                    (ExprKind::Ident(lhs_name), ExprKind::Int(1)) if lhs_name == name => {
                                        Some(Op::DecLocal(b.slot))
                                    }
                                    _ => None,
                                }
                            }
                            _ => None,
                        };
                        if let Some(fop) = fused {
                            self.emit(fop, span.line);
                        } else {
                            self.compile_expr(value);
                            self.emit(Op::StoreLocal(b.slot), span.line);
                            self.frame().stack_depth -= 1;
                        }
                        if self.trace_active {
                            self.emit(
                                Op::TraceLet {
                                    slot: b.slot,
                                    line: span.line as u32,
                                },
                                span.line,
                            );
                        }
                    }
                    Some(b) => {
                        let (path_id, num_indices) = self.compile_mut_path(path);
                        self.compile_expr(value);
                        self.emit(Op::PathAssign { slot: b.slot, path_id }, span.line);
                        self.frame().stack_depth -= num_indices + 1;
                        if self.trace_active {
                            self.emit(
                                Op::TraceLet {
                                    slot: b.slot,
                                    line: span.line as u32,
                                },
                                span.line,
                            );
                        }
                    }
                }
            }
            Stmt::IndexAssign { target, index, value, span } => {
                if self.trace_active {
                    self.emit(Op::TraceStmtLine(span.line as u32), span.line);
                }
                match self.resolve_var(target) {
                    None => {
                        let fid = self.add_fault(
                            "NAM001",
                            format!("undefined variable '{}'", target),
                            None,
                        );
                        self.emit(Op::FaultRuntime(fid), span.line);
                    }
                    Some(b) if !b.mutable => {
                        let fid = self.add_fault(
                            "MUT001",
                            format!("cannot mutate immutable variable '{}'", target),
                            Some(format!("declare with 'let mut {} = ...'", target)),
                        );
                        self.emit(Op::FaultRuntime(fid), span.line);
                    }
                    Some(b) => {
                        self.compile_expr(index);
                        self.compile_expr(value);
                        self.emit(Op::IndexSet(b.slot), span.line);
                        self.frame().stack_depth -= 2;
                    }
                }
            }
            Stmt::Push { target, path, value, span } => {
                if self.trace_active {
                    self.emit(Op::TraceStmtLine(span.line as u32), span.line);
                }
                match self.resolve_var(target) {
                    None => {
                        let fid = self.add_fault(
                            "NAM001",
                            format!("undefined variable '{}'", target),
                            None,
                        );
                        self.emit(Op::FaultRuntime(fid), span.line);
                    }
                    Some(b) if !b.mutable => {
                        let fid = self.add_fault(
                            "MUT001",
                            format!("cannot push to immutable list '{}'", target),
                            Some(format!("declare with 'let mut {} = []'", target)),
                        );
                        self.emit(Op::FaultRuntime(fid), span.line);
                    }
                    Some(b) if path.is_empty() => {
                        self.compile_expr(value);
                        self.emit(Op::LocalPush(b.slot), span.line);
                        self.frame().stack_depth -= 1;
                    }
                    Some(b) => {
                        let (path_id, num_indices) = self.compile_mut_path(path);
                        self.compile_expr(value);
                        self.emit(Op::PathPush { slot: b.slot, path_id }, span.line);
                        self.frame().stack_depth -= num_indices + 1;
                    }
                }
            }
            Stmt::Ret { value, span } => {
                if self.trace_active {
                    self.emit(Op::TraceStmtLine(span.line as u32), span.line);
                }
                self.compile_expr(value);
                if let Some(ictx) = self.frame().inline_rets.last().map(|r| (r.stack_depth, r.err_handler_depth)) {
                    let cur_sd = self.frame().stack_depth;
                    let cur_ed = self.frame().err_handler_depth;
                    let patch_idx = if cur_sd == ictx.0 + 1 && cur_ed == ictx.1 {
                        self.frame().stack_depth -= 1;
                        self.emit(Op::Jump(0), span.line)
                    } else {
                        // Defense-in-depth: save return value, unwind extra temps/handlers, reload, then jump.
                        let tmp = self.frame().alloc_raw_slot("$inline_ret".into());
                        self.emit(Op::StoreLocal(tmp), span.line);
                        self.frame().stack_depth -= 1;
                        let next_ip = self.current_ip() + 1;
                        self.emit(
                            Op::JumpUnwind {
                                target: next_ip,
                                stack_depth: ictx.0,
                                err_pops: cur_ed.saturating_sub(ictx.1),
                            },
                            span.line,
                        );
                        self.emit(Op::LoadLocal(tmp), span.line);
                        self.emit(Op::Jump(0), span.line)
                    };
                    self.frame().inline_rets.last_mut().unwrap().ret_patches.push(patch_idx);
                } else {
                    self.emit(Op::Return, span.line);
                    self.frame().stack_depth -= 1;
                }
            }
            Stmt::Break { span } => {
                let info = self.frame().loops.last().map(|l| (l.stack_depth, l.err_handler_depth));
                if let Some((target_sd, target_ed)) = info {
                    let cur_sd = self.frame().stack_depth;
                    let cur_ed = self.frame().err_handler_depth;
                    let patch_idx = if cur_sd == target_sd && cur_ed == target_ed {
                        self.emit(Op::Jump(0), span.line)
                    } else {
                        self.emit(
                            Op::JumpUnwind {
                                target: 0,
                                stack_depth: target_sd,
                                err_pops: cur_ed - target_ed,
                            },
                            span.line,
                        )
                    };
                    self.frame().loops.last_mut().unwrap().break_patches.push(patch_idx);
                } else {
                    let fid = self.add_fault("CTL001", "break/continue outside loop".into(), None);
                    self.emit(Op::FaultRuntime(fid), span.line);
                }
            }
            Stmt::Continue { span } => {
                let info = self
                    .frame()
                    .loops
                    .last()
                    .map(|l| (l.continue_ip, l.stack_depth, l.err_handler_depth));
                if let Some((cont_ip, target_sd, target_ed)) = info {
                    let cur_sd = self.frame().stack_depth;
                    let cur_ed = self.frame().err_handler_depth;
                    if cur_sd == target_sd && cur_ed == target_ed {
                        self.emit(Op::Jump(cont_ip), span.line);
                    } else {
                        self.emit(
                            Op::JumpUnwind {
                                target: cont_ip,
                                stack_depth: target_sd,
                                err_pops: cur_ed - target_ed,
                            },
                            span.line,
                        );
                    }
                } else {
                    let fid = self.add_fault("CTL001", "break/continue outside loop".into(), None);
                    self.emit(Op::FaultRuntime(fid), span.line);
                }
            }
            Stmt::For { var, iter, body, span } => {
                if self.trace_active {
                    self.emit(Op::TraceStmtLine(span.line as u32), span.line);
                }
                self.compile_expr(iter);
                self.frame().push_scope();
                let base_slot = self.frame().alloc_raw_slot(String::new());
                let _idx_slot = self.frame().alloc_raw_slot(String::new());
                self.emit(Op::ForInit(base_slot), span.line);
                self.frame().stack_depth -= 1;

                let loop_start = self.current_ip();
                let var_slot = self.frame().declare_var(var.clone(), false, loop_start + 1);
                debug_assert_eq!(var_slot, base_slot + 2);
                let next_idx = self.emit(
                    Op::ForNext {
                        base_slot,
                        end_ip: 0,
                    },
                    span.line,
                );

                let sd = self.frame().stack_depth;
                let ed = self.frame().err_handler_depth;
                self.frame().loops.push(LoopCtx {
                    continue_ip: loop_start,
                    break_patches: Vec::new(),
                    stack_depth: sd,
                    err_handler_depth: ed,
                });

                self.compile_block(body);
                self.emit(Op::Pop, span.line);
                self.frame().stack_depth -= 1;
                self.emit(Op::Jump(loop_start), span.line);

                let end_ip = self.current_ip();
                self.patch_jump(next_idx, end_ip);
                let loop_ctx = self.frame().loops.pop().unwrap();
                for p in loop_ctx.break_patches {
                    self.patch_jump(p, end_ip);
                }
                self.frame().pop_scope();
            }
            Stmt::While { cond, body, span } => {
                if self.trace_active {
                    self.emit(Op::TraceStmtLine(span.line as u32), span.line);
                }
                let loop_start = self.current_ip();
                self.emit(Op::Tick, span.line);
                let exit_patch = if let Some(fop) = self.try_fused_branch_if_false(cond, span.line) {
                    fop
                } else {
                    self.compile_expr(cond);
                    let p = self.emit(Op::JumpIfFalseWhile(0), span.line);
                    self.frame().stack_depth -= 1;
                    p
                };

                let sd = self.frame().stack_depth;
                let ed = self.frame().err_handler_depth;
                self.frame().loops.push(LoopCtx {
                    continue_ip: loop_start,
                    break_patches: Vec::new(),
                    stack_depth: sd,
                    err_handler_depth: ed,
                });

                self.compile_block(body);
                self.emit(Op::Pop, span.line);
                self.frame().stack_depth -= 1;
                self.emit(Op::Jump(loop_start), span.line);

                let end_ip = self.current_ip();
                self.patch_jump(exit_patch, end_ip);
                let loop_ctx = self.frame().loops.pop().unwrap();
                for p in loop_ctx.break_patches {
                    self.patch_jump(p, end_ip);
                }
            }
            Stmt::Expr(e) => {
                if self.trace_active {
                    self.emit(Op::TraceStmtLine(e.span.line as u32), e.span.line);
                }
                self.compile_expr(e);
                self.emit(Op::Pop, e.span.line);
                self.frame().stack_depth -= 1;
            }
        }
    }

    fn compile_expr(&mut self, expr: &Expr) {
        let line = expr.span.line;
        match &expr.kind {
            ExprKind::Int(v) => {
                if let Ok(small) = i32::try_from(*v) {
                    self.emit(Op::LoadInt(small), line);
                } else {
                    let cid = self.add_const(Value::Int(*v));
                    self.emit(Op::LoadConst(cid), line);
                }
                self.frame().stack_depth += 1;
            }
            ExprKind::Float(v) => {
                let cid = self.add_const(Value::Float(*v));
                self.emit(Op::LoadConst(cid), line);
                self.frame().stack_depth += 1;
            }
            ExprKind::Bool(b) => {
                self.emit(if *b { Op::LoadTrue } else { Op::LoadFalse }, line);
                self.frame().stack_depth += 1;
            }
            ExprKind::Str(s) => {
                let cid = self.add_const(Value::str(s.as_str()));
                self.emit(Op::LoadConst(cid), line);
                self.frame().stack_depth += 1;
            }
            ExprKind::None => {
                self.emit(Op::LoadNone, line);
                self.frame().stack_depth += 1;
            }
            ExprKind::FStr(parts) => {
                if parts.is_empty() {
                    let cid = self.add_const(Value::str(""));
                    self.emit(Op::LoadConst(cid), line);
                    self.frame().stack_depth += 1;
                    return;
                }
                for part in parts {
                    match part {
                        FStrPart::Lit(s) => {
                            let cid = self.add_const(Value::str(s.as_str()));
                            self.emit(Op::LoadConst(cid), line);
                            self.frame().stack_depth += 1;
                        }
                        FStrPart::Expr(sub) => {
                            self.compile_expr(sub);
                        }
                    }
                }
                let n = parts.len() as u32;
                self.emit(Op::ConcatFStr(n), line);
                self.frame().stack_depth = self.frame().stack_depth + 1 - n as u16;
            }
            ExprKind::Ident(name) => {
                if let Some(b) = self.resolve_var(name) {
                    self.emit(Op::LoadLocal(b.slot), line);
                } else {
                    let fid = self.add_fault(
                        "NAM001",
                        format!("undefined variable '{}'", name),
                        None,
                    );
                    self.emit(Op::FaultRuntime(fid), line);
                }
                self.frame().stack_depth += 1;
            }
            ExprKind::List(xs) => {
                for x in xs {
                    self.compile_expr(x);
                }
                let n = xs.len() as u32;
                self.emit(Op::BuildList(n), line);
                self.frame().stack_depth = self.frame().stack_depth + 1 - n as u16;
            }
            ExprKind::Record(entries) => {
                let has_spread = entries.iter().any(|e| matches!(e, RecordEntry::Spread(_)));
                if !has_spread {
                    let mut raw_keys: Vec<Rc<str>> = Vec::with_capacity(entries.len());
                    for entry in entries {
                        if let RecordEntry::Field(k, v) = entry {
                            self.compile_expr(v);
                            raw_keys.push(self.intern_rc(k));
                        }
                    }
                    let eval_count = raw_keys.len();
                    let mut sorted_keys = raw_keys.clone();
                    sorted_keys.sort_by(|a, b| a.as_ref().cmp(b.as_ref()));
                    sorted_keys.dedup_by(|a, b| a.as_ref() == b.as_ref());
                    let eval_to_sorted: Vec<usize> = raw_keys
                        .iter()
                        .map(|k| {
                            sorted_keys
                                .binary_search_by(|sk| sk.as_ref().cmp(k.as_ref()))
                                .unwrap()
                        })
                        .collect();
                    let is_already_sorted = eval_count == sorted_keys.len()
                        && eval_to_sorted.iter().enumerate().all(|(i, &s)| i == s);
                    let shape_id = self.record_shapes.len() as u32;
                    self.record_shapes.push(RecordShape {
                        keys: sorted_keys.into_boxed_slice().into(),
                        eval_count,
                        eval_to_sorted,
                        is_already_sorted,
                    });
                    self.emit(Op::BuildRecord(shape_id), line);
                    self.frame().stack_depth = self.frame().stack_depth + 1 - eval_count as u16;
                } else {
                    self.emit(Op::NewRecord, line);
                    self.frame().stack_depth += 1;
                    for entry in entries {
                        match entry {
                            RecordEntry::Spread(se) => {
                                self.compile_expr(se);
                                self.emit(Op::RecordSpread, se.span.line);
                                self.frame().stack_depth -= 1;
                            }
                            RecordEntry::Field(k, v) => {
                                self.compile_expr(v);
                                let sid = self.intern_string(k);
                                self.emit(Op::RecordSetField(sid), v.span.line);
                                self.frame().stack_depth -= 1;
                            }
                        }
                    }
                }
            }
            ExprKind::Lambda { params, body } => {
                let has_try = expr_contains_try(body);
                let mut child = CompileFrame::new("<closure>".to_string(), params.len() as u16, false);
                for p in params {
                    child.declare_var(p.clone(), false, 0);
                }
                self.frames.push(child);
                self.compile_expr(body);
                self.emit(Op::Return, body.span.line);
                let finished = self.frames.pop().unwrap();
                let (chunk, capture_src_slots) = finished.finish();
                let chunk_id = self.chunks.len() as u32;
                self.chunks.push(chunk);
                let desc_id = self.closure_descs.len() as u32;
                self.closure_descs.push(ClosureDesc {
                    chunk_id,
                    params: params.clone(),
                    capture_src_slots,
                    has_try,
                });
                self.emit(Op::MakeClosure(desc_id), line);
                self.frame().stack_depth += 1;
            }
            ExprKind::Unary { op, expr: inner } => {
                self.compile_expr(inner);
                match op {
                    UnaryOp::Not => self.emit(Op::Not, line),
                    UnaryOp::Neg => self.emit(Op::Neg, line),
                    UnaryOp::BitNot => self.emit(Op::BitNot, line),
                };
            }
            ExprKind::Binary { op, left, right } => match op {
                BinOp::Pipe => self.compile_pipe(left, right),
                BinOp::And => {
                    self.compile_expr(left);
                    let skip = self.emit(Op::JumpIfFalseAnd(0), line);
                    self.frame().stack_depth -= 1;
                    self.compile_expr(right);
                    if !expr_guaranteed_bool(right) {
                        self.emit(Op::AssertBoolAnd, line);
                    }
                    let end_ip = self.current_ip();
                    self.patch_jump(skip, end_ip);
                }
                BinOp::Or => {
                    self.compile_expr(left);
                    let skip = self.emit(Op::JumpIfTrueOr(0), line);
                    self.frame().stack_depth -= 1;
                    self.compile_expr(right);
                    if !expr_guaranteed_bool(right) {
                        self.emit(Op::AssertBoolOr, line);
                    }
                    let end_ip = self.current_ip();
                    self.patch_jump(skip, end_ip);
                }
                BinOp::Coalesce => {
                    self.compile_expr(left);
                    let skip = self.emit(Op::JumpIfNotNone(0), line);
                    self.frame().stack_depth -= 1;
                    self.compile_expr(right);
                    let end_ip = self.current_ip();
                    self.patch_jump(skip, end_ip);
                }
                BinOp::ErrFallback => {
                    let push_h = self.emit(Op::PushErrHandler(0), line);
                    self.frame().err_handler_depth += 1;
                    self.compile_expr(left);
                    self.frame().err_handler_depth -= 1;
                    let pop_h = self.emit(Op::PopErrHandlerUnwrap(0), line);
                    self.frame().stack_depth -= 1;
                    let catch_ip = self.current_ip();
                    self.patch_jump(push_h, catch_ip);
                    self.compile_expr(right);
                    let end_ip = self.current_ip();
                    self.patch_jump(pop_h, end_ip);
                }
                _ => {
                    // Fused zero-clone binary superinstructions
                    if let ExprKind::Ident(lname) = &left.kind {
                        if let Some(lb) = self.resolve_var(lname) {
                            match op {
                                BinOp::Eq | BinOp::Ne => {
                                    let const_val = match &right.kind {
                                        ExprKind::Str(s) => Some(Value::str(s.as_str())),
                                        ExprKind::Int(n) => Some(Value::Int(*n)),
                                        ExprKind::Bool(bv) => Some(Value::Bool(*bv)),
                                        ExprKind::None => Some(Value::None),
                                        _ => None,
                                    };
                                    if let Some(cv) = const_val {
                                        let cid = self.add_const(cv);
                                        let fop = if *op == BinOp::Eq {
                                            Op::LoadLocalEqConst { slot: lb.slot, const_idx: cid }
                                        } else {
                                            Op::LoadLocalNeConst { slot: lb.slot, const_idx: cid }
                                        };
                                        self.emit(fop, line);
                                        self.frame().stack_depth += 1;
                                        return;
                                    }
                                }
                                BinOp::Lt => {
                                    if let ExprKind::Ident(rname) = &right.kind {
                                        if let Some(rb) = self.resolve_var(rname) {
                                            self.emit(
                                                Op::LoadLocalLtLocal { lhs: lb.slot, rhs: rb.slot },
                                                line,
                                            );
                                            self.frame().stack_depth += 1;
                                            return;
                                        }
                                    }
                                }
                                BinOp::Add => {
                                    if let ExprKind::Int(n) = &right.kind {
                                        if let Ok(imm) = i32::try_from(*n) {
                                            self.emit(
                                                Op::LoadLocalIntAdd { slot: lb.slot, imm },
                                                line,
                                            );
                                            self.frame().stack_depth += 1;
                                            return;
                                        }
                                    }
                                }
                                BinOp::Sub => {
                                    if let ExprKind::Int(n) = &right.kind {
                                        if let Some(neg) = n.checked_neg() {
                                            if let Ok(imm) = i32::try_from(neg) {
                                                self.emit(
                                                    Op::LoadLocalIntAdd { slot: lb.slot, imm },
                                                    line,
                                                );
                                                self.frame().stack_depth += 1;
                                                return;
                                            }
                                        }
                                    }
                                }
                                BinOp::Ge => {
                                    if let ExprKind::Int(n) = &right.kind {
                                        if let Ok(imm) = i32::try_from(*n) {
                                            self.emit(
                                                Op::LoadLocalGeInt { slot: lb.slot, imm },
                                                line,
                                            );
                                            self.frame().stack_depth += 1;
                                            return;
                                        }
                                    }
                                }
                                BinOp::Le => {
                                    if let ExprKind::Int(n) = &right.kind {
                                        if let Ok(imm) = i32::try_from(*n) {
                                            self.emit(
                                                Op::LoadLocalLeInt { slot: lb.slot, imm },
                                                line,
                                            );
                                            self.frame().stack_depth += 1;
                                            return;
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    self.compile_expr(left);
                    self.compile_expr(right);
                    let bop = match op {
                        BinOp::Eq => Op::Eq,
                        BinOp::Ne => Op::Ne,
                        BinOp::Lt => Op::Lt,
                        BinOp::Le => Op::Le,
                        BinOp::Gt => Op::Gt,
                        BinOp::Ge => Op::Ge,
                        BinOp::Add => Op::Add,
                        BinOp::Sub => Op::Sub,
                        BinOp::Mul => Op::Mul,
                        BinOp::Div => Op::Div,
                        BinOp::Mod => Op::Mod,
                        BinOp::BitAnd => Op::BitAnd,
                        BinOp::BitOr => Op::BitOr,
                        BinOp::BitXor => Op::BitXor,
                        BinOp::Shl => Op::Shl,
                        BinOp::Shr => Op::Shr,
                        _ => unreachable!(),
                    };
                    self.emit(bop, line);
                    self.frame().stack_depth -= 1;
                }
            },
            ExprKind::Field { target, field } => {
                if let ExprKind::Ident(tname) = &target.kind {
                    if let Some(tb) = self.resolve_var(tname) {
                        if field == "len" {
                            self.emit(Op::LoadLocalLen(tb.slot), line);
                        } else {
                            let sid = self.intern_string(field);
                            self.emit(Op::LoadLocalField { slot: tb.slot, str_id: sid }, line);
                        }
                        self.frame().stack_depth += 1;
                        return;
                    }
                    if !self.registry.packs().iter().any(|p| p == tname)
                        && self.is_tagged_enum_in_scope(tname)
                    {
                        let tag = self.intern_string(field);
                        self.emit(Op::MakeVariant { tag, has_payload: false }, line);
                        self.frame().stack_depth += 1;
                        return;
                    }
                }
                self.compile_expr(target);
                if field == "len" {
                    self.emit(Op::GetLen, line);
                } else {
                    let sid = self.intern_string(field);
                    self.emit(Op::GetField(sid), line);
                }
            }
            ExprKind::Index { target, index } => {
                if let (ExprKind::Ident(tname), ExprKind::Ident(iname)) =
                    (&target.kind, &index.kind)
                {
                    if let (Some(tb), Some(ib)) =
                        (self.resolve_var(tname), self.resolve_var(iname))
                    {
                        self.emit(
                            Op::LoadLocalIndexLocal {
                                target: tb.slot,
                                idx: ib.slot,
                            },
                            line,
                        );
                        self.frame().stack_depth += 1;
                        return;
                    }
                }
                self.compile_expr(target);
                self.compile_expr(index);
                self.emit(Op::IndexGet, line);
                self.frame().stack_depth -= 1;
            }
            ExprKind::Slice { target, start, end } => {
                self.compile_expr(target);
                let mut flags = 0u8;
                let mut extra = 0u16;
                if let Some(se) = start {
                    flags |= 1;
                    extra += 1;
                    self.compile_expr(se);
                }
                if let Some(ee) = end {
                    flags |= 2;
                    extra += 1;
                    self.compile_expr(ee);
                }
                self.emit(Op::Slice(flags), line);
                self.frame().stack_depth -= extra;
            }
            ExprKind::Pop { target, path } => {
                match self.resolve_var(target) {
                    None => {
                        let fid = self.add_fault(
                            "NAM001",
                            format!("undefined variable '{}'", target),
                            None,
                        );
                        self.emit(Op::FaultRuntime(fid), line);
                        self.frame().stack_depth += 1;
                    }
                    Some(b) if !b.mutable => {
                        let fid = self.add_fault(
                            "MUT001",
                            format!("cannot pop from immutable list '{}'", target),
                            Some(format!("declare with 'let mut {} = ...'", target)),
                        );
                        self.emit(Op::FaultRuntime(fid), line);
                        self.frame().stack_depth += 1;
                    }
                    Some(b) if path.is_empty() => {
                        self.emit(Op::LocalPop(b.slot), line);
                        self.frame().stack_depth += 1;
                    }
                    Some(b) => {
                        let (path_id, num_indices) = self.compile_mut_path(path);
                        self.emit(Op::PathPop { slot: b.slot, path_id }, line);
                        self.frame().stack_depth = self.frame().stack_depth + 1 - num_indices;
                    }
                }
            }
            ExprKind::Remove { target, path, key } => {
                match self.resolve_var(target) {
                    None => {
                        let fid = self.add_fault(
                            "NAM001",
                            format!("undefined variable '{}'", target),
                            None,
                        );
                        self.emit(Op::FaultRuntime(fid), line);
                        self.frame().stack_depth += 1;
                    }
                    Some(b) if !b.mutable => {
                        let fid = self.add_fault(
                            "MUT001",
                            format!("cannot remove key from immutable record '{}'", target),
                            Some(format!("declare with 'let mut {} = {{}}'", target)),
                        );
                        self.emit(Op::FaultRuntime(fid), line);
                        self.frame().stack_depth += 1;
                    }
                    Some(b) if path.is_empty() => {
                        self.compile_expr(key);
                        self.emit(Op::LocalRemove(b.slot), line);
                    }
                    Some(b) => {
                        let (path_id, num_indices) = self.compile_mut_path(path);
                        self.compile_expr(key);
                        self.emit(Op::PathRemove { slot: b.slot, path_id }, line);
                        self.frame().stack_depth -= num_indices;
                    }
                }
            }
            ExprKind::Try(inner) => {
                self.compile_expr(inner);
                self.emit(Op::Try, line);
            }
            ExprKind::ErrVal { code, detail } => {
                self.compile_expr(code);
                if let Some(de) = detail {
                    self.compile_expr(de);
                    self.emit(Op::MakeErr(true), line);
                    self.frame().stack_depth -= 1;
                } else {
                    self.emit(Op::MakeErr(false), line);
                }
            }
            ExprKind::If { cond, then_block, else_block } => {
                let else_patch = if let Some(fop) = self.try_fused_branch_if_false(cond, line) {
                    fop
                } else {
                    self.compile_expr(cond);
                    let p = self.emit(Op::JumpIfFalseIf(0), line);
                    self.frame().stack_depth -= 1;
                    p
                };
                self.compile_block(then_block);
                let end_patch = self.emit(Op::Jump(0), line);
                self.frame().stack_depth -= 1;
                let else_ip = self.current_ip();
                self.patch_jump(else_patch, else_ip);
                if let Some(eb) = else_block {
                    self.compile_block(eb);
                } else {
                    self.emit(Op::LoadNone, line);
                    self.frame().stack_depth += 1;
                }
                let end_ip = self.current_ip();
                self.patch_jump(end_patch, end_ip);
            }
            ExprKind::Match { subject, arms } => {
                self.compile_match(subject, arms, line);
            }
            ExprKind::Handle { body, clauses } => {
                // 1. Compile body as an isolated sub-chunk (captures outer vars read-only; free local `let mut`).
                let body_frame =
                    CompileFrame::new("<handle>".to_string(), 0, !self.trace_active);
                self.frames.push(body_frame);
                self.compile_block(body);
                self.emit(Op::Return, body.span.line);
                let finished_body = self.frames.pop().unwrap();
                let (body_chunk, body_capture_src_slots) = finished_body.finish();
                let body_chunk_id = self.chunks.len() as u32;
                self.chunks.push(body_chunk);

                // 2. If inside a nested frame (closure / handle body / clause), pre-resolve outer captures
                //    referenced by handler clauses BEFORE freezing `owner_split`.
                self.pre_resolve_clause_captures(clauses);
                let owner_split = self.frame().cur_slot;

                // 3. Compile each clause as its own clause chunk sharing owner_frame slots `< owner_split`.
                let mut compiled_clauses = Vec::with_capacity(clauses.len());
                for cl in clauses {
                    let eff_canon = if self.prog.canon_effects.contains_key(&cl.effect) {
                        cl.effect.clone()
                    } else {
                        self.cur_scope()
                            .and_then(|sc| sc.effects.get(&cl.effect))
                            .cloned()
                            .unwrap_or_else(|| cl.effect.clone())
                    };
                    let param_count = cl.params.len() as u16;
                    let mut cframe = CompileFrame::new_clause(
                        format!("<clause:{}.{}>", Program::short_sym_name(&eff_canon), cl.op),
                        param_count + 1,
                        owner_split,
                        !self.trace_active,
                    );
                    for p in &cl.params {
                        cframe.declare_var(p.clone(), false, 0);
                    }
                    cframe.declare_var(cl.resume.clone(), false, 0);
                    self.frames.push(cframe);
                    self.compile_expr(&cl.body);
                    self.emit(Op::Return, cl.body.span.line);
                    let finished_cl = self.frames.pop().unwrap();
                    let (cl_chunk, _) = finished_cl.finish();
                    let cl_chunk_id = self.chunks.len() as u32;
                    self.chunks.push(cl_chunk);
                    compiled_clauses.push(HandleClauseDesc {
                        eff_canon,
                        op_name: cl.op.clone(),
                        chunk_id: cl_chunk_id,
                        param_count,
                    });
                }
                debug_assert_eq!(self.frame().cur_slot, owner_split);

                let desc_id = self.handle_descs.len() as u32;
                self.handle_descs.push(HandleDesc {
                    body_chunk_id,
                    body_capture_src_slots,
                    owner_split,
                    clauses: compiled_clauses,
                });
                self.emit(Op::EnterHandleBody(desc_id), line);
                self.frame().stack_depth += 1;
            }
            ExprKind::Block(b) => {
                self.compile_block(b);
            }
            ExprKind::Call { callee, type_arg, type_args, args } => {
                self.compile_call(callee, first_type_arg(type_arg, type_args), args, false, line);
            }
        }
    }

    fn try_fused_branch_if_false(&mut self, cond: &Expr, line: usize) -> Option<usize> {
        let ExprKind::Binary { op, left, right } = &cond.kind else {
            return None;
        };
        let ExprKind::Ident(lname) = &left.kind else {
            return None;
        };
        let lb = self.resolve_var(lname)?;
        match op {
            BinOp::Eq | BinOp::Ne => {
                let const_val = match &right.kind {
                    ExprKind::Str(s) => Value::str(s.as_str()),
                    ExprKind::Int(n) => Value::Int(*n),
                    ExprKind::Bool(bv) => Value::Bool(*bv),
                    ExprKind::None => Value::None,
                    _ => return None,
                };
                if self.consts.len() >= u16::MAX as usize {
                    return None;
                }
                let cid = self.add_const(const_val) as u16;
                let fop = if *op == BinOp::Eq {
                    Op::JumpIfLocalNeConst {
                        slot: lb.slot,
                        const_idx: cid,
                        target: 0,
                    }
                } else {
                    Op::JumpIfLocalEqConst {
                        slot: lb.slot,
                        const_idx: cid,
                        target: 0,
                    }
                };
                Some(self.emit(fop, line))
            }
            BinOp::Lt => {
                let ExprKind::Ident(rname) = &right.kind else {
                    return None;
                };
                let rb = self.resolve_var(rname)?;
                Some(self.emit(
                    Op::JumpIfLocalGeLocal {
                        lhs: lb.slot,
                        rhs: rb.slot,
                        target: 0,
                    },
                    line,
                ))
            }
            _ => None,
        }
    }

    fn compile_match(&mut self, subject: &Expr, arms: &[MatchArm], line: usize) {
        self.compile_expr(subject);
        let mut end_patches = Vec::with_capacity(arms.len());

        // Fast O(1) hash jump table for leading string literal match arms (>= 3 arms).
        let str_prefix_len = arms
            .iter()
            .take_while(|a| matches!(a.pat, MatchPat::Str(_)))
            .count();

        let mut start_idx = 0usize;
        if str_prefix_len >= 3 {
            let table_id = self.str_tables.len() as u32;
            self.str_tables.push(HashMap::new());
            let tbl_op_idx = self.emit(
                Op::MatchStrTable {
                    table_id,
                    default_ip: 0,
                },
                line,
            );
            let mut table = HashMap::with_capacity(str_prefix_len);
            for arm in &arms[..str_prefix_len] {
                let MatchPat::Str(ref s) = arm.pat else {
                    unreachable!()
                };
                let arm_ip = self.current_ip();
                table.entry(s.clone()).or_insert(arm_ip);
                // Subject was already popped by MatchStrTable on hit.
                self.frame().stack_depth -= 1;
                self.compile_expr(&arm.body);
                end_patches.push(self.emit(Op::Jump(0), arm.span.line));
            }
            self.str_tables[table_id as usize] = table;
            let default_ip = self.current_ip();
            self.patch_jump(tbl_op_idx, default_ip);
            start_idx = str_prefix_len;
        }

        let mut has_wild = false;
        for arm in &arms[start_idx..] {
            match &arm.pat {
                MatchPat::Wild => {
                    has_wild = true;
                    self.emit(Op::Pop, arm.span.line);
                    self.frame().stack_depth -= 1;
                    self.compile_expr(&arm.body);
                    end_patches.push(self.emit(Op::Jump(0), arm.span.line));
                    break;
                }
                MatchPat::None => {
                    let miss = self.emit(Op::MatchNone(0), arm.span.line);
                    self.frame().stack_depth -= 1;
                    self.compile_expr(&arm.body);
                    end_patches.push(self.emit(Op::Jump(0), arm.span.line));
                    let next_ip = self.current_ip();
                    self.patch_jump(miss, next_ip);
                }
                MatchPat::Bool(b) => {
                    let miss = self.emit(Op::MatchBool { val: *b, miss_ip: 0 }, arm.span.line);
                    self.frame().stack_depth -= 1;
                    self.compile_expr(&arm.body);
                    end_patches.push(self.emit(Op::Jump(0), arm.span.line));
                    let next_ip = self.current_ip();
                    self.patch_jump(miss, next_ip);
                }
                MatchPat::Int(n) => {
                    let cid = self.add_const(Value::Int(*n));
                    let miss = self.emit(
                        Op::MatchInt {
                            const_idx: cid,
                            miss_ip: 0,
                        },
                        arm.span.line,
                    );
                    self.frame().stack_depth -= 1;
                    self.compile_expr(&arm.body);
                    end_patches.push(self.emit(Op::Jump(0), arm.span.line));
                    let next_ip = self.current_ip();
                    self.patch_jump(miss, next_ip);
                }
                MatchPat::Str(s) => {
                    let sid = self.intern_string(s);
                    let miss = self.emit(
                        Op::MatchStr {
                            str_id: sid,
                            miss_ip: 0,
                        },
                        arm.span.line,
                    );
                    self.frame().stack_depth -= 1;
                    self.compile_expr(&arm.body);
                    end_patches.push(self.emit(Op::Jump(0), arm.span.line));
                    let next_ip = self.current_ip();
                    self.patch_jump(miss, next_ip);
                }
                MatchPat::Ok(bname) => {
                    self.frame().push_scope();
                    let start_ip = self.current_ip() + 1;
                    let slot = self.frame().declare_var(bname.clone(), false, start_ip);
                    let miss = self.emit(Op::MatchOk { slot, miss_ip: 0 }, arm.span.line);
                    self.frame().stack_depth -= 1;
                    self.compile_expr(&arm.body);
                    self.frame().pop_scope();
                    end_patches.push(self.emit(Op::Jump(0), arm.span.line));
                    let next_ip = self.current_ip();
                    self.patch_jump(miss, next_ip);
                }
                MatchPat::Err(bname) => {
                    self.frame().push_scope();
                    let start_ip = self.current_ip() + 1;
                    let slot = self.frame().declare_var(bname.clone(), false, start_ip);
                    let miss = self.emit(Op::MatchErr { slot, miss_ip: 0 }, arm.span.line);
                    self.frame().stack_depth -= 1;
                    self.compile_expr(&arm.body);
                    self.frame().pop_scope();
                    end_patches.push(self.emit(Op::Jump(0), arm.span.line));
                    let next_ip = self.current_ip();
                    self.patch_jump(miss, next_ip);
                }
                MatchPat::Some(bname) => {
                    self.frame().push_scope();
                    let start_ip = self.current_ip() + 1;
                    let slot = self.frame().declare_var(bname.clone(), false, start_ip);
                    let miss = self.emit(Op::MatchSome { slot, miss_ip: 0 }, arm.span.line);
                    self.frame().stack_depth -= 1;
                    self.compile_expr(&arm.body);
                    self.frame().pop_scope();
                    end_patches.push(self.emit(Op::Jump(0), arm.span.line));
                    let next_ip = self.current_ip();
                    self.patch_jump(miss, next_ip);
                }
                MatchPat::Variant { variant, bind, .. } => {
                    let has_payload = bind.is_some();
                    let tag = self.intern_string(variant);
                    self.frame().push_scope();
                    let miss = self.emit(
                        Op::MatchVariant {
                            tag,
                            has_payload,
                            jump_if_no: 0,
                        },
                        arm.span.line,
                    );
                    if let Some(bname) = bind {
                        if bname == "_" {
                            self.emit(Op::Pop, arm.span.line);
                        } else {
                            let start_ip = self.current_ip() + 1;
                            let slot = self.frame().declare_var(bname.clone(), false, start_ip);
                            self.emit(Op::StoreLocal(slot), arm.span.line);
                        }
                    }
                    self.frame().stack_depth -= 1;
                    self.compile_expr(&arm.body);
                    self.frame().pop_scope();
                    end_patches.push(self.emit(Op::Jump(0), arm.span.line));
                    let next_ip = self.current_ip();
                    self.patch_jump(miss, next_ip);
                }
            }
        }

        if !has_wild {
            self.emit(Op::Pop, line);
            self.frame().stack_depth -= 1;
            self.emit(Op::FaultMatch, line);
            self.frame().stack_depth += 1;
        }

        let end_ip = self.current_ip();
        for p in end_patches {
            self.patch_jump(p, end_ip);
        }
    }

    fn compile_pipe(&mut self, left: &Expr, right: &Expr) {
        self.compile_expr(left);
        match &right.kind {
            ExprKind::Call { callee, type_arg, type_args, args } => {
                self.compile_call(
                    callee,
                    first_type_arg(type_arg, type_args),
                    args,
                    true,
                    right.span.line,
                );
            }
            ExprKind::Try(inner) => match &inner.kind {
                ExprKind::Call { callee, type_arg, type_args, args } => {
                    self.compile_call(
                        callee,
                        first_type_arg(type_arg, type_args),
                        args,
                        true,
                        right.span.line,
                    );
                    self.emit(Op::Try, right.span.line);
                }
                _ => {
                    self.emit(Op::Pop, right.span.line);
                    let fid = self.add_fault(
                        "PIP001",
                        "right side of '|>' must be a call".into(),
                        None,
                    );
                    self.emit(Op::FaultRuntime(fid), right.span.line);
                }
            },
            _ => {
                self.emit(Op::Pop, right.span.line);
                let fid = self.add_fault(
                    "PIP001",
                    "right side of '|>' must be a call".into(),
                    None,
                );
                self.emit(Op::FaultRuntime(fid), right.span.line);
            }
        }
        if self.trace_active {
            let label = short_expr_label(right);
            let sid = self.intern_string(&label);
            self.emit(
                Op::TracePipe {
                    str_id: sid,
                    line: right.span.line as u32,
                },
                right.span.line,
            );
        }
    }

    fn compile_call(
        &mut self,
        callee: &Expr,
        type_arg: Option<&TypeExpr>,
        args: &[CallArg],
        has_pipe: bool,
        line: usize,
    ) {
        // Evaluate all call arguments in source order (piped value is already on stack if has_pipe).
        for a in args {
            self.compile_expr(&a.value);
        }
        let total_pushed = args.len() + if has_pipe { 1 } else { 0 };

        // 1. Capability pack op: `pack.op(...)` (only when `pack` is not shadowed by a local variable)
        if let ExprKind::Field { target, field } = &callee.kind {
            if let ExprKind::Ident(pack) = &target.kind {
                if self.resolve_var(pack).is_none() {
                if let Some((op_id, spec)) = self.registry.lookup_op_id(pack, field) {
                    let mut bindings: Vec<Option<String>> = vec![None; total_pushed];
                    let mut named_set: HashSet<String> = HashSet::new();
                    let offset = if has_pipe { 1 } else { 0 };
                    let mut pos_indices = Vec::new();
                    for (i, a) in args.iter().enumerate() {
                        if let Some(n) = &a.name {
                            bindings[offset + i] = Some(n.clone());
                            named_set.insert(n.clone());
                        } else {
                            pos_indices.push(offset + i);
                        }
                    }
                    if has_pipe {
                        if let Some(pp) = spec.pipe_param.as_deref() {
                            if !named_set.contains(pp) {
                                bindings[0] = Some(pp.to_string());
                                named_set.insert(pp.to_string());
                            }
                        }
                    }
                    let missing_required: Vec<&String> = spec
                        .params
                        .iter()
                        .filter(|p| !named_set.contains(p.as_str()))
                        .collect();
                    if !pos_indices.is_empty() && pos_indices.len() == missing_required.len() {
                        for (p, idx) in missing_required.into_iter().zip(pos_indices) {
                            bindings[idx] = Some(p.clone());
                        }
                    }
                    let site_id = self.pack_sites.len() as u32;
                    let qualified_type_arg = type_arg.map(|t| self.qualify_type(t));
                    self.pack_sites.push(PackCallSite {
                        op_id,
                        pack: pack.clone(),
                        op: field.clone(),
                        cap: spec.cap.clone(),
                        arg_bindings: bindings,
                        type_arg: qualified_type_arg,
                    });
                    self.emit(Op::CallPack(site_id), line);
                    self.frame().stack_depth =
                        self.frame().stack_depth + 1 - total_pushed as u16;
                    return;
                }
                if let Some(eff_canon) = self.cur_scope().and_then(|sc| sc.effects.get(pack)).cloned() {
                    if let Some((params, ret_ty)) =
                        self.effect_ops.get(&(eff_canon.clone(), field.clone())).cloned()
                    {
                        let offset = if has_pipe { 1 } else { 0 };
                        let mut named_idx: HashMap<&str, usize> = HashMap::new();
                        let mut pos_indices: Vec<usize> = Vec::new();
                        for (i, a) in args.iter().enumerate() {
                            if let Some(n) = &a.name {
                                named_idx.insert(n.as_str(), offset + i);
                            } else {
                                pos_indices.push(offset + i);
                            }
                        }
                        let mut param_sources: Vec<Option<u16>> = Vec::with_capacity(params.len());
                        let mut pos_cursor = 0usize;
                        for (p_idx, pname) in params.iter().enumerate() {
                            let src = if let Some(&idx) = named_idx.get(pname.as_str()) {
                                Some(idx as u16)
                            } else if p_idx == 0 && has_pipe {
                                Some(0u16)
                            } else if pos_cursor < pos_indices.len() {
                                let idx = pos_indices[pos_cursor];
                                pos_cursor += 1;
                                Some(idx as u16)
                            } else {
                                None
                            };
                            param_sources.push(src);
                        }
                        let is_direct = total_pushed == params.len()
                            && param_sources
                                .iter()
                                .enumerate()
                                .all(|(i, s)| *s == Some(i as u16));
                        if !is_direct {
                            let mut tmp_slots = Vec::with_capacity(total_pushed);
                            for _ in 0..total_pushed {
                                tmp_slots.push(self.frame().alloc_raw_slot(String::new()));
                            }
                            for &slot in tmp_slots.iter().rev() {
                                self.emit(Op::StoreLocal(slot), line);
                            }
                            for src_opt in &param_sources {
                                if let Some(src_idx) = *src_opt {
                                    self.emit(Op::LoadLocal(tmp_slots[src_idx as usize]), line);
                                } else {
                                    self.emit(Op::LoadNone, line);
                                }
                            }
                        }
                        let argc = u8::try_from(params.len()).unwrap_or(u8::MAX);
                        let site_id = self.perform_sites.len() as u32;
                        self.perform_sites.push(PerformSite {
                            eff_canon,
                            op_name: field.clone(),
                            ret_ty,
                        });
                        self.emit(Op::Perform { site: site_id, argc }, line);
                        self.frame().stack_depth =
                            self.frame().stack_depth + 1 - total_pushed as u16;
                        return;
                    }
                    if total_pushed > 0 {
                        self.emit(Op::PopN(total_pushed as u16), line);
                    }
                    let fid = self.add_fault(
                        "EFF001",
                        format!("unknown effect op '{}.{}'", pack, field),
                        None,
                    );
                    self.emit(Op::FaultRuntime(fid), line);
                    self.frame().stack_depth = self.frame().stack_depth + 1 - total_pushed as u16;
                    return;
                }
                }
                if self.resolve_var(pack).is_none()
                    && !self.registry.packs().iter().any(|p| p == pack)
                    && self.is_tagged_enum_in_scope(pack)
                {
                    if total_pushed == 1 {
                        let tag = self.intern_string(field);
                        self.emit(Op::MakeVariant { tag, has_payload: true }, line);
                    } else {
                        if total_pushed > 0 {
                            self.emit(Op::PopN(total_pushed as u16), line);
                        }
                        let fid = self.add_fault(
                            "TYP002",
                            format!("variant '{}.{}' expects 1 payload argument", pack, field),
                            None,
                        );
                        self.emit(Op::FaultRuntime(fid), line);
                        self.frame().stack_depth =
                            self.frame().stack_depth + 1 - total_pushed as u16;
                    }
                    return;
                }
            }
        }

        // 2. Builtin / Cell / Wire / Pure fn / Closure variable
        if let ExprKind::Ident(name) = &callee.kind {
            if let Some(bid) = BuiltinId::from_name(name) {
                let site_id = self.builtin_sites.len() as u32;
                self.builtin_sites.push(BuiltinCallSite {
                    id: bid,
                    has_pipe,
                    arg_names: args.iter().map(|a| a.name.clone()).collect(),
                });
                self.emit(Op::CallBuiltin(site_id), line);
                self.frame().stack_depth = self.frame().stack_depth + 1 - total_pushed as u16;
                return;
            }
            if let Some(cid) = self.resolve_cell_id(name) {
                let site_id = self.unit_sites.len() as u32;
                self.unit_sites.push(UnitCallSite {
                    unit_id: cid,
                    has_pipe,
                    arg_names: args.iter().map(|a| a.name.clone()).collect(),
                });
                self.emit(Op::CallCell(site_id), line);
                self.frame().stack_depth = self.frame().stack_depth + 1 - total_pushed as u16;
                return;
            }
            if let Some(wid) = self.resolve_wire_id(name) {
                let site_id = self.unit_sites.len() as u32;
                self.unit_sites.push(UnitCallSite {
                    unit_id: wid,
                    has_pipe,
                    arg_names: args.iter().map(|a| a.name.clone()).collect(),
                });
                self.emit(Op::CallWire(site_id), line);
                self.frame().stack_depth = self.frame().stack_depth + 1 - total_pushed as u16;
                return;
            }
            if let Some(fid) = self.resolve_fn_id(name) {
                let params = self.fn_params[fid as usize].clone();
                let offset = if has_pipe { 1 } else { 0 };
                let mut named_idx: HashMap<&str, usize> = HashMap::new();
                let mut pos_indices: Vec<usize> = Vec::new();
                for (i, a) in args.iter().enumerate() {
                    if let Some(n) = &a.name {
                        named_idx.insert(n.as_str(), offset + i);
                    } else {
                        pos_indices.push(offset + i);
                    }
                }
                let mut param_sources: Vec<Option<u16>> = Vec::with_capacity(params.len());
                let mut pos_cursor = 0usize;
                for (p_idx, pname) in params.iter().enumerate() {
                    let src = if let Some(&idx) = named_idx.get(pname.as_str()) {
                        Some(idx as u16)
                    } else if p_idx == 0 && has_pipe {
                        Some(0u16)
                    } else if pos_cursor < pos_indices.len() {
                        let idx = pos_indices[pos_cursor];
                        pos_cursor += 1;
                        Some(idx as u16)
                    } else {
                        None
                    };
                    param_sources.push(src);
                }
                let is_direct = total_pushed == params.len()
                    && param_sources
                        .iter()
                        .enumerate()
                        .all(|(i, s)| *s == Some(i as u16));
                if let Some(es) = self.fn_decls[fid as usize].extern_spec.clone() {
                    let fdecl_ret = self.fn_decls[fid as usize].ret_ty.clone();
                    let fn_mod = self.fn_mod_paths[fid as usize];
                    let qualified_ret = fdecl_ret.map(|t| {
                        if let Some(sc) = self.prog.scopes.get(fn_mod) {
                            Program::qualify_type_expr_bound(
                                &t,
                                sc,
                                &self.fn_decls[fid as usize].type_params,
                            )
                        } else {
                            t
                        }
                    });
                    if !is_direct {
                        let mut tmp_slots = Vec::with_capacity(total_pushed);
                        for _ in 0..total_pushed {
                            tmp_slots.push(self.frame().alloc_raw_slot(String::new()));
                        }
                        for &slot in tmp_slots.iter().rev() {
                            self.emit(Op::StoreLocal(slot), line);
                        }
                        for src_opt in &param_sources {
                            if let Some(src_idx) = *src_opt {
                                self.emit(Op::LoadLocal(tmp_slots[src_idx as usize]), line);
                            } else {
                                self.emit(Op::LoadNone, line);
                            }
                        }
                    }
                    let argc = u8::try_from(params.len()).unwrap_or(u8::MAX);
                    let site_id = self.extern_sites.len() as u32;
                    self.extern_sites.push(ExternCallSite {
                        abi: es.abi,
                        symbol: es.symbol,
                        cap: es.cap,
                        param_names: params,
                        ret_ty: qualified_ret,
                    });
                    self.emit(Op::CallExtern { site: site_id, argc }, line);
                    self.frame().stack_depth = self.frame().stack_depth + 1 - total_pushed as u16;
                    return;
                }
                if is_direct {
                    // Inline small non-recursive pure leaf fn directly into callers!
                    // Safety: `fn_inlineable` verifies zero capability-gated ops and zero cell/wire calls.
                    let can_inline = !self.trace_active
                        && self.fn_inlineable[fid as usize]
                        && self.inlining_stack.len() < 3
                        && !self.inlining_stack.contains(&fid);
                    if can_inline {
                        let fdecl = self.fn_decls[fid as usize];
                        let prev_mod = self.cur_mod;
                        self.cur_mod = self.fn_mod_paths[fid as usize];
                        self.inlining_stack.push(fid);
                        let prev_barrier = self.frame().scope_barrier;
                        self.frame().scope_barrier = self.frame().scopes.len();
                        self.frame().push_scope();
                        let mut p_slots = Vec::with_capacity(params.len());
                        let start_ip = self.current_ip() + params.len() as u32;
                        for pname in &params {
                            let s = self.frame().declare_var(pname.clone(), false, start_ip);
                            p_slots.push(s);
                        }
                        for &s in p_slots.iter().rev() {
                            self.emit(Op::StoreLocal(s), line);
                            self.frame().stack_depth -= 1;
                        }
                        let base_sd = self.frame().stack_depth;
                        let base_ed = self.frame().err_handler_depth;
                        self.frame().inline_rets.push(InlineRetCtx {
                            ret_patches: Vec::new(),
                            stack_depth: base_sd,
                            err_handler_depth: base_ed,
                        });
                        self.compile_block(&fdecl.body);
                        let end_ip = self.current_ip();
                        let ictx = self.frame().inline_rets.pop().unwrap();
                        for p in ictx.ret_patches {
                            self.patch_jump(p, end_ip);
                        }
                        self.frame().pop_scope();
                        self.frame().scope_barrier = prev_barrier;
                        self.inlining_stack.pop();
                        self.cur_mod = prev_mod;
                        return;
                    }
                    self.emit(
                        Op::CallFnDirect {
                            fn_id: fid,
                            argc: params.len() as u16,
                        },
                        line,
                    );
                } else {
                    let mut move_mask = vec![false; param_sources.len()];
                    let mut seen = vec![false; total_pushed];
                    for (p_idx, src_opt) in param_sources.iter().enumerate().rev() {
                        if let Some(src_idx) = *src_opt {
                            let s = src_idx as usize;
                            if !seen[s] {
                                seen[s] = true;
                                move_mask[p_idx] = true;
                            }
                        }
                    }
                    let map_id = self.fn_arg_maps.len() as u32;
                    self.fn_arg_maps.push(FnArgMap {
                        total_pushed: total_pushed as u16,
                        param_sources,
                        move_mask,
                    });
                    self.emit(Op::CallFnMapped { fn_id: fid, map_id }, line);
                }
                self.frame().stack_depth = self.frame().stack_depth + 1 - total_pushed as u16;
                return;
            }
            if let Some(b) = self.resolve_var(name) {
                // Local closure variable: original VM passes only positional args (`pos`).
                let all_pos = !has_pipe && args.iter().all(|a| a.name.is_none());
                if all_pos {
                    self.emit(Op::LoadLocal(b.slot), line);
                    self.emit(Op::CallDynamic(args.len() as u16), line);
                    self.frame().stack_depth = self.frame().stack_depth + 1 - total_pushed as u16;
                    return;
                } else {
                    // Rare case: closure called with pipe or named args -> discard non-positional.
                    // Pop everything and re-push? Actually we can just filter with a small helper:
                    // Since closures in Dado only accept positional args, handle via CallDynamic
                    // by keeping positional args cleanly: re-compile? No, we already compiled args!
                    // Simply use a dynamic closure call that ignores named/pipe? Even simpler:
                    // Pop non-positional args is awkward if interleaved; instead compile a tiny
                    // Builtin/or handle only positional cleanly by checking before compiling!
                    // Wait: let's just pop all and fault? No, store positional in temp slots!
                    let mut pos_slots = Vec::new();
                    for a in args.iter().rev() {
                        if a.name.is_none() {
                            let s = self.frame().alloc_raw_slot(String::new());
                            self.emit(Op::StoreLocal(s), line);
                            pos_slots.push(s);
                        } else {
                            self.emit(Op::Pop, line);
                        }
                    }
                    if has_pipe {
                        self.emit(Op::Pop, line);
                    }
                    for &s in pos_slots.iter().rev() {
                        self.emit(Op::LoadLocal(s), line);
                    }
                    self.emit(Op::LoadLocal(b.slot), line);
                    self.emit(Op::CallDynamic(pos_slots.len() as u16), line);
                    self.frame().stack_depth = self.frame().stack_depth + 1 - total_pushed as u16;
                    return;
                }
            }
        }

        if !matches!(callee.kind, ExprKind::Ident(_)) {
            let all_pos = !has_pipe && args.iter().all(|a| a.name.is_none());
            if all_pos {
                self.compile_expr(callee);
                self.emit(Op::CallDynamic(args.len() as u16), line);
                self.frame().stack_depth -= total_pushed as u16;
                return;
            }
        }

        if total_pushed > 0 {
            self.emit(Op::PopN(total_pushed as u16), line);
        }
        let fid = self.add_fault("CAL001", "unknown callable target".into(), None);
        self.emit(Op::FaultRuntime(fid), line);
        self.frame().stack_depth = self.frame().stack_depth + 1 - total_pushed as u16;
    }

    fn pre_resolve_clause_captures(&mut self, clauses: &[HandleClause]) {
        if self.frames.len() <= 1 {
            return;
        }
        for cl in clauses {
            let mut bound: HashSet<&str> = HashSet::new();
            for p in &cl.params {
                if p != "_" {
                    bound.insert(p.as_str());
                }
            }
            if cl.resume != "_" {
                bound.insert(cl.resume.as_str());
            }
            let mut refs: Vec<&str> = Vec::new();
            collect_free_var_refs_expr(&cl.body, &bound, &mut refs);
            for name in refs {
                let _ = self.resolve_var(name);
            }
        }
    }

    fn compile_default_expr(
        &mut self,
        unit_name: &str,
        prior_inputs: &[FieldSpec],
        def_expr: &Expr,
    ) -> u32 {
        let mut frame = CompileFrame::new(
            format!("{}:default", unit_name),
            prior_inputs.len() as u16,
            !self.trace_active,
        );
        for spec in prior_inputs {
            frame.declare_var(spec.name.clone(), false, 0);
        }
        self.frames.push(frame);
        self.compile_expr(def_expr);
        self.emit(Op::Return, def_expr.span.line);
        let finished = self.frames.pop().unwrap();
        let (chunk, _) = finished.finish();
        let cid = self.chunks.len() as u32;
        self.chunks.push(chunk);
        cid
    }

    fn compile_inputs(
        &mut self,
        unit_name: &str,
        specs: &[FieldSpec],
    ) -> Vec<CompiledFieldSpec> {
        let mut out = Vec::with_capacity(specs.len());
        for (i, spec) in specs.iter().enumerate() {
            let default_chunk = spec
                .default
                .as_ref()
                .map(|e| self.compile_default_expr(unit_name, &specs[..i], e));
            out.push(CompiledFieldSpec {
                name: spec.name.clone(),
                ty: self.qualify_type(&spec.ty),
                default_chunk,
                line: spec.span.line,
            });
        }
        out
    }
}

impl CompiledProgram {
    pub fn compile(
        prog: &Program,
        registry: &dyn CapabilityRegistry,
        trace_active: bool,
    ) -> Self {
        let mut c = Compiler::new(prog, registry, trace_active);

        let reuse = !trace_active;
        // Compile all pure fns in their declaring module scope
        let mut fns = Vec::with_capacity(prog.canon_fns.len());
        for (fid, (_ckey, (mpath, fdecl))) in prog.canon_fns.iter().enumerate() {
            c.cur_mod = mpath.as_path();
            c.cur_type_params = &fdecl.type_params;
            let mut frame = CompileFrame::new(
                format!("fn:{}", fdecl.name),
                fdecl.params.len() as u16,
                reuse,
            );
            for (pname, _) in &fdecl.params {
                frame.declare_var(pname.clone(), false, 0);
            }
            c.inlining_stack.push(fid as u32);
            c.frames.push(frame);
            if let Some(es) = &fdecl.extern_spec {
                let param_names: Vec<String> = fdecl.params.iter().map(|(p, _)| p.clone()).collect();
                for i in 0..param_names.len() {
                    c.emit(Op::LoadLocal(i as u16), fdecl.span.line);
                }
                let argc = u8::try_from(param_names.len()).unwrap_or(u8::MAX);
                let site_id = c.extern_sites.len() as u32;
                c.extern_sites.push(ExternCallSite {
                    abi: es.abi.clone(),
                    symbol: es.symbol.clone(),
                    cap: es.cap.clone(),
                    param_names,
                    ret_ty: fdecl.ret_ty.as_ref().map(|t| c.qualify_type(t)),
                });
                c.emit(Op::CallExtern { site: site_id, argc }, fdecl.span.line);
            } else {
                c.compile_block(&fdecl.body);
            }
            c.emit(Op::Return, fdecl.span.line);
            let finished = c.frames.pop().unwrap();
            c.inlining_stack.pop();
            let (chunk, _) = finished.finish();
            let chunk_id = c.chunks.len() as u32;
            c.chunks.push(chunk);
            fns.push(FnMeta {
                name: fdecl.name.clone(),
                type_params: fdecl.type_params.clone(),
                chunk_id,
                param_names: fdecl.params.iter().map(|(p, _)| p.clone()).collect(),
                param_types: fdecl
                    .params
                    .iter()
                    .map(|(_, t)| c.qualify_type(t))
                    .collect(),
                ret_ty: fdecl.ret_ty.as_ref().map(|t| c.qualify_type(t)),
            });
        }
        c.cur_type_params = &[];

        // Compile all cells in their declaring module scope
        let mut cells = Vec::with_capacity(prog.canon_cells.len());
        for (_ckey, (mpath, cell)) in &prog.canon_cells {
            c.cur_mod = mpath.as_path();
            let compiled_inputs = c.compile_inputs(&cell.name, &cell.inputs);
            let mut frame = CompileFrame::new(cell.name.clone(), cell.inputs.len() as u16, reuse);
            for spec in &cell.inputs {
                frame.declare_var(spec.name.clone(), false, 0);
            }
            c.frames.push(frame);
            c.compile_block(&cell.run);
            c.emit(Op::Return, cell.span.line);
            let finished = c.frames.pop().unwrap();
            let (chunk, _) = finished.finish();
            let chunk_id = c.chunks.len() as u32;
            c.chunks.push(chunk);
            let qualified_outputs: Vec<FieldSpec> = cell
                .outputs
                .iter()
                .map(|o| {
                    let mut qo = o.clone();
                    qo.ty = c.qualify_type(&o.ty);
                    qo
                })
                .collect();
            cells.push(CellMeta {
                name: cell.name.clone(),
                chunk_id,
                caps: cell.caps.iter().map(|(cap, _)| cap.clone()).collect(),
                inputs: compiled_inputs,
                outputs: qualified_outputs,
            });
        }

        // Compile all wires in their declaring module scope
        let mut wires = Vec::with_capacity(prog.canon_wires.len());
        for (_wkey, (mpath, wire)) in &prog.canon_wires {
            c.cur_mod = mpath.as_path();
            let compiled_inputs = c.compile_inputs(&wire.name, &wire.inputs);
            let mut frame = CompileFrame::new(wire.name.clone(), wire.inputs.len() as u16, reuse);
            for spec in &wire.inputs {
                frame.declare_var(spec.name.clone(), false, 0);
            }
            c.frames.push(frame);
            c.compile_block(&wire.body);
            c.emit(Op::Return, wire.span.line);
            let finished = c.frames.pop().unwrap();
            let (chunk, _) = finished.finish();
            let chunk_id = c.chunks.len() as u32;
            c.chunks.push(chunk);
            let qualified_outputs: Vec<FieldSpec> = wire
                .outputs
                .iter()
                .map(|o| {
                    let mut qo = o.clone();
                    qo.ty = c.qualify_type(&o.ty);
                    qo
                })
                .collect();
            wires.push(WireMeta {
                name: wire.name.clone(),
                chunk_id,
                inputs: compiled_inputs,
                outputs: qualified_outputs,
            });
        }

        let (entry_module_loaded, entry_target) =
            if let Some(entry_mod) = prog.modules.get(&prog.entry_file) {
                let target = if let Some(w) = entry_mod.wires.first() {
                    let wk = Program::canon_key(&prog.entry_file, &w.name);
                    c.wire_by_canon.get(&wk).copied().map(EntryTarget::Wire)
                } else if let Some(cell) = entry_mod.cells.first() {
                    let ck = Program::canon_key(&prog.entry_file, &cell.name);
                    c.cell_by_canon.get(&ck).copied().map(EntryTarget::Cell)
                } else {
                    None
                };
                (true, target)
            } else {
                (false, None)
            };

        // Build lookup tables accepting both canonical keys and entry-prioritized short names.
        let mut fn_by_name = c.fn_by_canon.clone();
        let mut cell_by_name = c.cell_by_canon.clone();
        let mut wire_by_name = c.wire_by_canon.clone();
        if let Some(entry_sc) = prog.entry_scope() {
            for (name, ck) in &entry_sc.fns {
                if let Some(&id) = c.fn_by_canon.get(ck) {
                    fn_by_name.insert(name.clone(), id);
                }
            }
            for (name, ck) in &entry_sc.cells {
                if let Some(&id) = c.cell_by_canon.get(ck) {
                    cell_by_name.insert(name.clone(), id);
                }
            }
            for (name, ck) in &entry_sc.wires {
                if let Some(&id) = c.wire_by_canon.get(ck) {
                    wire_by_name.insert(name.clone(), id);
                }
            }
        }
        for (id, f) in fns.iter().enumerate() {
            fn_by_name.entry(f.name.clone()).or_insert(id as u32);
        }
        for (id, cell) in cells.iter().enumerate() {
            cell_by_name.entry(cell.name.clone()).or_insert(id as u32);
        }
        for (id, wire) in wires.iter().enumerate() {
            wire_by_name.entry(wire.name.clone()).or_insert(id as u32);
        }

        if !trace_active {
            for chunk in &mut c.chunks {
                optimize_chunk_liveness(chunk, &c.str_tables, &c.closure_descs, &c.handle_descs);
            }
        }

        CompiledProgram {
            chunks: c.chunks,
            consts: c.consts,
            strings: c.strings,
            record_shapes: c.record_shapes,
            mut_paths: c.mut_paths,
            str_tables: c.str_tables,
            pack_sites: c.pack_sites,
            extern_sites: c.extern_sites,
            perform_sites: c.perform_sites,
            handle_descs: c.handle_descs,
            builtin_sites: c.builtin_sites,
            unit_sites: c.unit_sites,
            fn_arg_maps: c.fn_arg_maps,
            closure_descs: c.closure_descs,
            fault_descs: c.fault_descs,
            fns,
            cells,
            wires,
            fn_by_name,
            cell_by_name,
            wire_by_name,
            entry_target,
            entry_module_loaded,
        }
    }
}

/// Perceus-lite conservative backward liveness analysis:
/// computes per-instruction `live_in` / `live_out` slot bitsets over the full CFG (including
/// all conditional/loop/match branches and `PushErrHandler` exception edges), then lowers
/// last-use `LoadLocal` -> `MoveLocal` and `LoadLocalField` -> `MoveLocalField`.
/// Only invoked when `!trace_active` so time-travel trace snapshots always retain all locals.
fn optimize_chunk_liveness(
    chunk: &mut Chunk,
    str_tables: &[HashMap<String, u32>],
    closure_descs: &[ClosureDesc],
    handle_descs: &[HandleDesc],
) {
    let n = chunk.ops.len();
    let num_locals = chunk.num_locals as usize;
    let owner_split = chunk.owner_split;
    if n == 0 || num_locals == 0 {
        return;
    }
    let words = (num_locals + 63) / 64;

    #[inline]
    fn set_bit(bits: &mut [u64], slot: u16, owner_split: u16, num_locals: usize) {
        if slot < owner_split {
            return;
        }
        let s = (slot - owner_split) as usize;
        if s < num_locals {
            bits[s >> 6] |= 1u64 << (s & 63);
        }
    }

    #[inline]
    fn clear_bit(bits: &mut [u64], slot: u16, owner_split: u16, num_locals: usize) {
        if slot < owner_split {
            return;
        }
        let s = (slot - owner_split) as usize;
        if s < num_locals {
            bits[s >> 6] &= !(1u64 << (s & 63));
        }
    }

    #[inline]
    fn get_bit(bits: &[u64], slot: u16, owner_split: u16, num_locals: usize) -> bool {
        if slot < owner_split {
            return true; // outer owner-frame slots must never be moved out of a clause chunk
        }
        let s = (slot - owner_split) as usize;
        if s < num_locals {
            (bits[s >> 6] & (1u64 << (s & 63))) != 0
        } else {
            true // conservative fallback
        }
    }

    #[inline]
    fn or_in(dst: &mut [u64], target: usize, live_in: &[u64], n: usize, words: usize) {
        if target < n {
            let src = &live_in[target * words..(target + 1) * words];
            for (d, &s) in dst.iter_mut().zip(src.iter()) {
                *d |= s;
            }
        }
    }

    // Collect lexical exception-handler intervals `(push_ip, catch_ip)`.
    let mut err_spans: Vec<(usize, usize)> = Vec::new();
    for (ip, op) in chunk.ops.iter().enumerate() {
        if let Op::PushErrHandler(catch_ip) = *op {
            err_spans.push((ip, catch_ip as usize));
        }
    }

    let mut live_in = vec![0u64; n * words];
    let mut live_out = vec![0u64; n * words];
    let mut tmp_out = vec![0u64; words];
    let mut tmp_in = vec![0u64; words];

    loop {
        let mut changed = false;
        for ip in (0..n).rev() {
            tmp_out.fill(0);
            let op = chunk.ops[ip];

            // 1. Control-flow successors (exhaustive over every Op variant)
            match op {
                Op::Jump(target) | Op::JumpUnwind { target, .. } => {
                    or_in(&mut tmp_out, target as usize, &live_in, n, words);
                }
                Op::Return | Op::FaultMatch | Op::FaultRuntime(_) => {}
                Op::MatchStrTable { table_id, default_ip } => {
                    or_in(&mut tmp_out, default_ip as usize, &live_in, n, words);
                    for &arm_ip in str_tables[table_id as usize].values() {
                        or_in(&mut tmp_out, arm_ip as usize, &live_in, n, words);
                    }
                }
                Op::JumpIfFalseIf(target)
                | Op::JumpIfFalseWhile(target)
                | Op::JumpIfFalseAnd(target)
                | Op::JumpIfTrueOr(target)
                | Op::JumpIfNotNone(target)
                | Op::JumpIfLocalNeConst { target, .. }
                | Op::JumpIfLocalEqConst { target, .. }
                | Op::JumpIfLocalGeLocal { target, .. }
                | Op::ForNext { end_ip: target, .. }
                | Op::MatchNone(target)
                | Op::MatchBool { miss_ip: target, .. }
                | Op::MatchInt { miss_ip: target, .. }
                | Op::MatchStr { miss_ip: target, .. }
                | Op::MatchOk { miss_ip: target, .. }
                | Op::MatchErr { miss_ip: target, .. }
                | Op::MatchSome { miss_ip: target, .. }
                | Op::MatchVariant { jump_if_no: target, .. }
                | Op::PushErrHandler(target)
                | Op::PopErrHandlerUnwrap(target) => {
                    or_in(&mut tmp_out, ip + 1, &live_in, n, words);
                    or_in(&mut tmp_out, target as usize, &live_in, n, words);
                }
                Op::LoadConst(_)
                | Op::LoadNone
                | Op::LoadTrue
                | Op::LoadFalse
                | Op::LoadInt(_)
                | Op::LoadLocal(_)
                | Op::MoveLocal(_)
                | Op::StoreLocal(_)
                | Op::IncLocal(_)
                | Op::DecLocal(_)
                | Op::LoadLocalField { .. }
                | Op::MoveLocalField { .. }
                | Op::LoadLocalLen(_)
                | Op::LoadLocalIndexLocal { .. }
                | Op::LoadLocalEqConst { .. }
                | Op::LoadLocalNeConst { .. }
                | Op::LoadLocalLtLocal { .. }
                | Op::LoadLocalIntAdd { .. }
                | Op::LoadLocalGeInt { .. }
                | Op::LoadLocalLeInt { .. }
                | Op::Pop
                | Op::PopN(_)
                | Op::BuildList(_)
                | Op::BuildRecord(_)
                | Op::NewRecord
                | Op::RecordSetField(_)
                | Op::RecordSpread
                | Op::ConcatFStr(_)
                | Op::MakeVariant { .. }
                | Op::GetField(_)
                | Op::GetLen
                | Op::IndexGet
                | Op::IndexSet(_)
                | Op::LocalPush(_)
                | Op::LocalPop(_)
                | Op::LocalRemove(_)
                | Op::PathAssign { .. }
                | Op::PathPush { .. }
                | Op::PathPop { .. }
                | Op::PathRemove { .. }
                | Op::Slice(_)
                | Op::Not
                | Op::Neg
                | Op::BitNot
                | Op::Add
                | Op::Sub
                | Op::Mul
                | Op::Div
                | Op::Mod
                | Op::BitAnd
                | Op::BitOr
                | Op::BitXor
                | Op::Shl
                | Op::Shr
                | Op::Eq
                | Op::Ne
                | Op::Lt
                | Op::Le
                | Op::Gt
                | Op::Ge
                | Op::AssertBoolAnd
                | Op::AssertBoolOr
                | Op::Tick
                | Op::ForInit(_)
                | Op::Try
                | Op::MakeErr(_)
                | Op::MakeClosure(_)
                | Op::CallFnDirect { .. }
                | Op::CallFnMapped { .. }
                | Op::CallBuiltin(_)
                | Op::CallPack(_)
                | Op::CallExtern { .. }
                | Op::CallCell(_)
                | Op::CallWire(_)
                | Op::CallDynamic(_)
                | Op::Perform { .. }
                | Op::EnterHandleBody(_)
                | Op::TraceStmtLine(_)
                | Op::TraceLet { .. }
                | Op::TracePipe { .. } => {
                    or_in(&mut tmp_out, ip + 1, &live_in, n, words);
                }
            }

            // 2. Exception handler edges: any instruction inside `(push_ip .. catch_ip)` may jump
            // to `catch_ip` on propagated error (`?`), so all variables live at `catch_ip` stay live.
            for &(push_ip, catch_ip) in &err_spans {
                if (catch_ip > push_ip && ip > push_ip && ip < catch_ip) || catch_ip <= push_ip {
                    or_in(&mut tmp_out, catch_ip, &live_in, n, words);
                }
            }

            live_out[ip * words..(ip + 1) * words].copy_from_slice(&tmp_out);
            tmp_in.copy_from_slice(&tmp_out);

            // 3. Apply DEF (kill) and USE (gen) exhaustively.
            match op {
                Op::StoreLocal(s) => {
                    clear_bit(&mut tmp_in, s, owner_split, num_locals);
                }
                Op::ForInit(base) => {
                    clear_bit(&mut tmp_in, base, owner_split, num_locals);
                    clear_bit(&mut tmp_in, base + 1, owner_split, num_locals);
                }
                Op::ForNext { base_slot, .. } => {
                    set_bit(&mut tmp_in, base_slot, owner_split, num_locals);
                    set_bit(&mut tmp_in, base_slot + 1, owner_split, num_locals);
                }
                Op::LoadLocal(s)
                | Op::MoveLocal(s)
                | Op::IncLocal(s)
                | Op::DecLocal(s)
                | Op::LoadLocalField { slot: s, .. }
                | Op::MoveLocalField { slot: s, .. }
                | Op::LoadLocalLen(s)
                | Op::LoadLocalEqConst { slot: s, .. }
                | Op::LoadLocalNeConst { slot: s, .. }
                | Op::LoadLocalIntAdd { slot: s, .. }
                | Op::LoadLocalGeInt { slot: s, .. }
                | Op::LoadLocalLeInt { slot: s, .. }
                | Op::JumpIfLocalNeConst { slot: s, .. }
                | Op::JumpIfLocalEqConst { slot: s, .. }
                | Op::IndexSet(s)
                | Op::LocalPush(s)
                | Op::LocalPop(s)
                | Op::LocalRemove(s)
                | Op::PathAssign { slot: s, .. }
                | Op::PathPush { slot: s, .. }
                | Op::PathPop { slot: s, .. }
                | Op::PathRemove { slot: s, .. }
                | Op::TraceLet { slot: s, .. } => {
                    set_bit(&mut tmp_in, s, owner_split, num_locals);
                }
                Op::LoadLocalIndexLocal { target: a, idx: b }
                | Op::LoadLocalLtLocal { lhs: a, rhs: b }
                | Op::JumpIfLocalGeLocal { lhs: a, rhs: b, .. } => {
                    set_bit(&mut tmp_in, a, owner_split, num_locals);
                    set_bit(&mut tmp_in, b, owner_split, num_locals);
                }
                Op::MakeClosure(desc_id) => {
                    for &src_slot in &closure_descs[desc_id as usize].capture_src_slots {
                        set_bit(&mut tmp_in, src_slot, owner_split, num_locals);
                    }
                }
                Op::EnterHandleBody(desc_id) => {
                    let desc = &handle_descs[desc_id as usize];
                    for s in owner_split..desc.owner_split {
                        set_bit(&mut tmp_in, s, owner_split, num_locals);
                    }
                    for &src_slot in &desc.body_capture_src_slots {
                        set_bit(&mut tmp_in, src_slot, owner_split, num_locals);
                    }
                }
                // MatchOk/MatchErr/MatchSome write `slot` only on match, not on miss -> keep DEF empty (conservative).
                Op::MatchOk { .. }
                | Op::MatchErr { .. }
                | Op::MatchSome { .. }
                | Op::LoadConst(_)
                | Op::LoadNone
                | Op::LoadTrue
                | Op::LoadFalse
                | Op::LoadInt(_)
                | Op::Pop
                | Op::PopN(_)
                | Op::BuildList(_)
                | Op::BuildRecord(_)
                | Op::NewRecord
                | Op::RecordSetField(_)
                | Op::RecordSpread
                | Op::ConcatFStr(_)
                | Op::MakeVariant { .. }
                | Op::GetField(_)
                | Op::GetLen
                | Op::IndexGet
                | Op::Slice(_)
                | Op::Not
                | Op::Neg
                | Op::BitNot
                | Op::Add
                | Op::Sub
                | Op::Mul
                | Op::Div
                | Op::Mod
                | Op::BitAnd
                | Op::BitOr
                | Op::BitXor
                | Op::Shl
                | Op::Shr
                | Op::Eq
                | Op::Ne
                | Op::Lt
                | Op::Le
                | Op::Gt
                | Op::Ge
                | Op::Jump(_)
                | Op::JumpUnwind { .. }
                | Op::JumpIfFalseIf(_)
                | Op::JumpIfFalseWhile(_)
                | Op::JumpIfFalseAnd(_)
                | Op::JumpIfTrueOr(_)
                | Op::AssertBoolAnd
                | Op::AssertBoolOr
                | Op::JumpIfNotNone(_)
                | Op::Tick
                | Op::MatchStrTable { .. }
                | Op::MatchNone(_)
                | Op::MatchBool { .. }
                | Op::MatchInt { .. }
                | Op::MatchStr { .. }
                | Op::MatchVariant { .. }
                | Op::FaultMatch
                | Op::Try
                | Op::MakeErr(_)
                | Op::PushErrHandler(_)
                | Op::PopErrHandlerUnwrap(_)
                | Op::CallFnDirect { .. }
                | Op::CallFnMapped { .. }
                | Op::CallBuiltin(_)
                | Op::CallPack(_)
                | Op::CallExtern { .. }
                | Op::CallCell(_)
                | Op::CallWire(_)
                | Op::CallDynamic(_)
                | Op::Perform { .. }
                | Op::Return
                | Op::FaultRuntime(_)
                | Op::TraceStmtLine(_)
                | Op::TracePipe { .. } => {}
            }

            let in_slice = &mut live_in[ip * words..(ip + 1) * words];
            if in_slice != tmp_in.as_slice() {
                in_slice.copy_from_slice(&tmp_in);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    // Rewrite dead-after-use local loads to zero-copy moves.
    for ip in 0..n {
        let out_slice = &live_out[ip * words..(ip + 1) * words];
        match chunk.ops[ip] {
            Op::LoadLocal(slot) if !get_bit(out_slice, slot, owner_split, num_locals) => {
                chunk.ops[ip] = Op::MoveLocal(slot);
            }
            Op::LoadLocalField { slot, str_id }
                if !get_bit(out_slice, slot, owner_split, num_locals) =>
            {
                chunk.ops[ip] = Op::MoveLocalField { slot, str_id };
            }
            _ => {}
        }
    }
}

fn expr_guaranteed_bool(e: &Expr) -> bool {
    matches!(
        &e.kind,
        ExprKind::Bool(_)
            | ExprKind::Unary { op: UnaryOp::Not, .. }
            | ExprKind::Binary {
                op: BinOp::Eq
                    | BinOp::Ne
                    | BinOp::Lt
                    | BinOp::Le
                    | BinOp::Gt
                    | BinOp::Ge
                    | BinOp::And
                    | BinOp::Or,
                ..
            }
    )
}

fn is_non_hof_builtin(b: BuiltinId) -> bool {
    matches!(
        b,
        BuiltinId::Ok
            | BuiltinId::Str
            | BuiltinId::Int
            | BuiltinId::Float
            | BuiltinId::Take
            | BuiltinId::Skip
            | BuiltinId::Slice
            | BuiltinId::Reverse
            | BuiltinId::Unique
            | BuiltinId::Keys
            | BuiltinId::Values
            | BuiltinId::Entries
    )
}

fn collect_bound_names_path<'a>(path: &'a [PathSeg], bound: &mut HashSet<&'a str>) {
    for seg in path {
        if let PathSeg::Index(idx) = seg {
            collect_bound_names_expr(idx, bound);
        }
    }
}

fn collect_bound_names_block<'a>(b: &'a Block, bound: &mut HashSet<&'a str>) {
    for s in &b.stmts {
        match s {
            Stmt::Let { name, value, .. } => {
                bound.insert(name.as_str());
                collect_bound_names_expr(value, bound);
            }
            Stmt::Assign { path, value, .. } | Stmt::Push { path, value, .. } => {
                collect_bound_names_path(path, bound);
                collect_bound_names_expr(value, bound);
            }
            Stmt::IndexAssign { index, value, .. } => {
                collect_bound_names_expr(index, bound);
                collect_bound_names_expr(value, bound);
            }
            Stmt::Ret { value, .. } | Stmt::Expr(value) => {
                collect_bound_names_expr(value, bound);
            }
            Stmt::For { var, iter, body, .. } => {
                bound.insert(var.as_str());
                collect_bound_names_expr(iter, bound);
                collect_bound_names_block(body, bound);
            }
            Stmt::While { cond, body, .. } => {
                collect_bound_names_expr(cond, bound);
                collect_bound_names_block(body, bound);
            }
            Stmt::Break { .. } | Stmt::Continue { .. } => {}
        }
    }
    if let Some(t) = &b.tail {
        collect_bound_names_expr(t, bound);
    }
}

fn collect_bound_names_expr<'a>(e: &'a Expr, bound: &mut HashSet<&'a str>) {
    match &e.kind {
        ExprKind::FStr(parts) => {
            for p in parts {
                if let FStrPart::Expr(sub) = p {
                    collect_bound_names_expr(sub, bound);
                }
            }
        }
        ExprKind::List(xs) => {
            for x in xs {
                collect_bound_names_expr(x, bound);
            }
        }
        ExprKind::Record(entries) => {
            for en in entries {
                match en {
                    RecordEntry::Field(_, v) | RecordEntry::Spread(v) => {
                        collect_bound_names_expr(v, bound);
                    }
                }
            }
        }
        ExprKind::Unary { expr, .. }
        | ExprKind::Field { target: expr, .. }
        | ExprKind::Try(expr) => {
            collect_bound_names_expr(expr, bound);
        }
        ExprKind::Binary { left, right, .. } => {
            collect_bound_names_expr(left, bound);
            collect_bound_names_expr(right, bound);
        }
        ExprKind::Index { target, index } => {
            collect_bound_names_expr(target, bound);
            collect_bound_names_expr(index, bound);
        }
        ExprKind::Slice { target, start, end } => {
            collect_bound_names_expr(target, bound);
            if let Some(s) = start {
                collect_bound_names_expr(s, bound);
            }
            if let Some(s) = end {
                collect_bound_names_expr(s, bound);
            }
        }
        ExprKind::Pop { path, .. } => {
            collect_bound_names_path(path, bound);
        }
        ExprKind::Remove { path, key, .. } => {
            collect_bound_names_path(path, bound);
            collect_bound_names_expr(key, bound);
        }
        ExprKind::Call { callee, args, .. } => {
            collect_bound_names_expr(callee, bound);
            for a in args {
                collect_bound_names_expr(&a.value, bound);
            }
        }
        ExprKind::ErrVal { code, detail } => {
            collect_bound_names_expr(code, bound);
            if let Some(d) = detail {
                collect_bound_names_expr(d, bound);
            }
        }
        ExprKind::Lambda { params, body } => {
            for p in params {
                bound.insert(p.as_str());
            }
            collect_bound_names_expr(body, bound);
        }
        ExprKind::If { cond, then_block, else_block } => {
            collect_bound_names_expr(cond, bound);
            collect_bound_names_block(then_block, bound);
            if let Some(eb) = else_block {
                collect_bound_names_block(eb, bound);
            }
        }
        ExprKind::Match { subject, arms } => {
            collect_bound_names_expr(subject, bound);
            for a in arms {
                match &a.pat {
                    MatchPat::Ok(b) | MatchPat::Err(b) | MatchPat::Some(b) => {
                        bound.insert(b.as_str());
                    }
                    MatchPat::Variant { bind: Some(b), .. } => {
                        bound.insert(b.as_str());
                    }
                    _ => {}
                }
                collect_bound_names_expr(&a.body, bound);
            }
        }
        ExprKind::Handle { body, clauses } => {
            collect_bound_names_block(body, bound);
            for cl in clauses {
                for p in &cl.params {
                    bound.insert(p.as_str());
                }
                bound.insert(cl.resume.as_str());
                collect_bound_names_expr(&cl.body, bound);
            }
        }
        ExprKind::Block(b) => {
            collect_bound_names_block(b, bound);
        }
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Bool(_)
        | ExprKind::Str(_)
        | ExprKind::None
        | ExprKind::Ident(_) => {}
    }
}

fn collect_free_var_refs_path<'a>(
    path: &'a [PathSeg],
    bound: &HashSet<&'a str>,
    out: &mut Vec<&'a str>,
) {
    for seg in path {
        if let PathSeg::Index(idx) = seg {
            collect_free_var_refs_expr(idx, bound, out);
        }
    }
}

fn collect_free_var_refs_block<'a>(
    b: &'a Block,
    outer_bound: &HashSet<&'a str>,
    out: &mut Vec<&'a str>,
) {
    let mut bound = outer_bound.clone();
    for s in &b.stmts {
        match s {
            Stmt::Let { name, value, .. } => {
                collect_free_var_refs_expr(value, &bound, out);
                if name != "_" {
                    bound.insert(name.as_str());
                }
            }
            Stmt::Ret { value, .. } | Stmt::Expr(value) => {
                collect_free_var_refs_expr(value, &bound, out);
            }
            Stmt::Assign { name, path, value, .. } => {
                if !bound.contains(name.as_str()) {
                    out.push(name.as_str());
                }
                collect_free_var_refs_path(path, &bound, out);
                collect_free_var_refs_expr(value, &bound, out);
            }
            Stmt::Push { target, path, value, .. } => {
                if !bound.contains(target.as_str()) {
                    out.push(target.as_str());
                }
                collect_free_var_refs_path(path, &bound, out);
                collect_free_var_refs_expr(value, &bound, out);
            }
            Stmt::IndexAssign { target, index, value, .. } => {
                if !bound.contains(target.as_str()) {
                    out.push(target.as_str());
                }
                collect_free_var_refs_expr(index, &bound, out);
                collect_free_var_refs_expr(value, &bound, out);
            }
            Stmt::For { var, iter, body, .. } => {
                collect_free_var_refs_expr(iter, &bound, out);
                let mut loop_bound = bound.clone();
                if var != "_" {
                    loop_bound.insert(var.as_str());
                }
                collect_free_var_refs_block(body, &loop_bound, out);
            }
            Stmt::While { cond, body, .. } => {
                collect_free_var_refs_expr(cond, &bound, out);
                collect_free_var_refs_block(body, &bound, out);
            }
            Stmt::Break { .. } | Stmt::Continue { .. } => {}
        }
    }
    if let Some(t) = &b.tail {
        collect_free_var_refs_expr(t, &bound, out);
    }
}

fn collect_free_var_refs_expr<'a>(
    e: &'a Expr,
    bound: &HashSet<&'a str>,
    out: &mut Vec<&'a str>,
) {
    match &e.kind {
        ExprKind::Ident(name) => {
            if !bound.contains(name.as_str()) {
                out.push(name.as_str());
            }
        }
        ExprKind::FStr(parts) => {
            for p in parts {
                if let FStrPart::Expr(sub) = p {
                    collect_free_var_refs_expr(sub, bound, out);
                }
            }
        }
        ExprKind::List(xs) => {
            for x in xs {
                collect_free_var_refs_expr(x, bound, out);
            }
        }
        ExprKind::Record(entries) => {
            for en in entries {
                match en {
                    RecordEntry::Field(_, v) | RecordEntry::Spread(v) => {
                        collect_free_var_refs_expr(v, bound, out);
                    }
                }
            }
        }
        ExprKind::Unary { expr, .. }
        | ExprKind::Field { target: expr, .. }
        | ExprKind::Try(expr) => {
            collect_free_var_refs_expr(expr, bound, out);
        }
        ExprKind::Binary { left, right, .. } => {
            collect_free_var_refs_expr(left, bound, out);
            collect_free_var_refs_expr(right, bound, out);
        }
        ExprKind::Index { target, index } => {
            collect_free_var_refs_expr(target, bound, out);
            collect_free_var_refs_expr(index, bound, out);
        }
        ExprKind::Slice { target, start, end } => {
            collect_free_var_refs_expr(target, bound, out);
            if let Some(s) = start {
                collect_free_var_refs_expr(s, bound, out);
            }
            if let Some(s) = end {
                collect_free_var_refs_expr(s, bound, out);
            }
        }
        ExprKind::Pop { target, path } => {
            if !bound.contains(target.as_str()) {
                out.push(target.as_str());
            }
            collect_free_var_refs_path(path, bound, out);
        }
        ExprKind::Remove { target, path, key } => {
            if !bound.contains(target.as_str()) {
                out.push(target.as_str());
            }
            collect_free_var_refs_path(path, bound, out);
            collect_free_var_refs_expr(key, bound, out);
        }
        ExprKind::Call { callee, args, .. } => {
            collect_free_var_refs_expr(callee, bound, out);
            for a in args {
                collect_free_var_refs_expr(&a.value, bound, out);
            }
        }
        ExprKind::ErrVal { code, detail } => {
            collect_free_var_refs_expr(code, bound, out);
            if let Some(d) = detail {
                collect_free_var_refs_expr(d, bound, out);
            }
        }
        ExprKind::Lambda { params, body } => {
            let mut lbound = bound.clone();
            for p in params {
                if p != "_" {
                    lbound.insert(p.as_str());
                }
            }
            collect_free_var_refs_expr(body, &lbound, out);
        }
        ExprKind::If { cond, then_block, else_block } => {
            collect_free_var_refs_expr(cond, bound, out);
            collect_free_var_refs_block(then_block, bound, out);
            if let Some(eb) = else_block {
                collect_free_var_refs_block(eb, bound, out);
            }
        }
        ExprKind::Match { subject, arms } => {
            collect_free_var_refs_expr(subject, bound, out);
            for a in arms {
                let mut abound = bound.clone();
                match &a.pat {
                    MatchPat::Ok(b) | MatchPat::Err(b) | MatchPat::Some(b) => {
                        if b != "_" {
                            abound.insert(b.as_str());
                        }
                    }
                    MatchPat::Variant { bind: Some(b), .. } => {
                        if b != "_" {
                            abound.insert(b.as_str());
                        }
                    }
                    _ => {}
                }
                collect_free_var_refs_expr(&a.body, &abound, out);
            }
        }
        ExprKind::Handle { body, clauses } => {
            collect_free_var_refs_block(body, bound, out);
            for cl in clauses {
                let mut cbound = bound.clone();
                for p in &cl.params {
                    if p != "_" {
                        cbound.insert(p.as_str());
                    }
                }
                if cl.resume != "_" {
                    cbound.insert(cl.resume.as_str());
                }
                collect_free_var_refs_expr(&cl.body, &cbound, out);
            }
        }
        ExprKind::Block(b) => {
            collect_free_var_refs_block(b, bound, out);
        }
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Bool(_)
        | ExprKind::Str(_)
        | ExprKind::None => {}
    }
}

fn is_inlineable_fn(
    fdecl: &FnDecl,
    registry: &dyn CapabilityRegistry,
    mod_scope: &ModuleScope,
    tagged_enums: &HashSet<String>,
    extern_fns: &HashSet<String>,
) -> bool {
    if fdecl.extern_spec.is_some() || !fdecl.effects.is_empty() || fdecl.body.stmts.len() > 6 {
        return false;
    }
    let mut bound: HashSet<&str> = HashSet::new();
    for (pname, _) in &fdecl.params {
        bound.insert(pname.as_str());
    }
    collect_bound_names_block(&fdecl.body, &mut bound);
    let mut node_budget = 80usize;
    block_inline_ok(
        &fdecl.body,
        registry,
        mod_scope,
        tagged_enums,
        extern_fns,
        &bound,
        &mut node_budget,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
fn path_inline_ok(
    path: &[PathSeg],
    registry: &dyn CapabilityRegistry,
    mod_scope: &ModuleScope,
    tagged_enums: &HashSet<String>,
    extern_fns: &HashSet<String>,
    bound: &HashSet<&str>,
    budget: &mut usize,
) -> bool {
    for seg in path {
        if *budget == 0 {
            return false;
        }
        *budget -= 1;
        if let PathSeg::Index(idx) = seg {
            if !expr_inline_ok(idx, registry, mod_scope, tagged_enums, extern_fns, bound, budget, true) {
                return false;
            }
        }
    }
    true
}

#[allow(clippy::too_many_arguments)]
fn block_inline_ok(
    b: &Block,
    registry: &dyn CapabilityRegistry,
    mod_scope: &ModuleScope,
    tagged_enums: &HashSet<String>,
    extern_fns: &HashSet<String>,
    bound: &HashSet<&str>,
    budget: &mut usize,
    in_expr: bool,
) -> bool {
    if *budget == 0 {
        return false;
    }
    for s in &b.stmts {
        if *budget == 0 {
            return false;
        }
        *budget -= 1;
        match s {
            Stmt::For { .. } | Stmt::While { .. } | Stmt::Break { .. } | Stmt::Continue { .. } => {
                return false;
            }
            Stmt::Ret { value, .. } => {
                if in_expr
                    || !expr_inline_ok(value, registry, mod_scope, tagged_enums, extern_fns, bound, budget, true)
                {
                    return false;
                }
            }
            Stmt::Let { value, .. } => {
                if !expr_inline_ok(value, registry, mod_scope, tagged_enums, extern_fns, bound, budget, true) {
                    return false;
                }
            }
            Stmt::Assign { path, value, .. } | Stmt::Push { path, value, .. } => {
                if !path_inline_ok(path, registry, mod_scope, tagged_enums, extern_fns, bound, budget)
                    || !expr_inline_ok(value, registry, mod_scope, tagged_enums, extern_fns, bound, budget, true)
                {
                    return false;
                }
            }
            Stmt::Expr(value) => {
                if !expr_inline_ok(value, registry, mod_scope, tagged_enums, extern_fns, bound, budget, in_expr) {
                    return false;
                }
            }
            Stmt::IndexAssign { index, value, .. } => {
                if !expr_inline_ok(index, registry, mod_scope, tagged_enums, extern_fns, bound, budget, true)
                    || !expr_inline_ok(value, registry, mod_scope, tagged_enums, extern_fns, bound, budget, true)
                {
                    return false;
                }
            }
        }
    }
    match &b.tail {
        Some(t) => expr_inline_ok(t, registry, mod_scope, tagged_enums, extern_fns, bound, budget, in_expr),
        None => true,
    }
}

#[allow(clippy::too_many_arguments)]
fn expr_inline_ok(
    e: &Expr,
    registry: &dyn CapabilityRegistry,
    mod_scope: &ModuleScope,
    tagged_enums: &HashSet<String>,
    extern_fns: &HashSet<String>,
    bound: &HashSet<&str>,
    budget: &mut usize,
    in_expr: bool,
) -> bool {
    if *budget == 0 {
        return false;
    }
    *budget -= 1;
    match &e.kind {
        ExprKind::Lambda { .. } | ExprKind::Try(_) | ExprKind::Handle { .. } => false,
        ExprKind::Binary { op: BinOp::ErrFallback, .. } => false,
        ExprKind::Binary { left, right, .. } => {
            expr_inline_ok(left, registry, mod_scope, tagged_enums, extern_fns, bound, budget, true)
                && expr_inline_ok(right, registry, mod_scope, tagged_enums, extern_fns, bound, budget, true)
        }
        ExprKind::Unary { expr, .. } | ExprKind::Field { target: expr, .. } => {
            expr_inline_ok(expr, registry, mod_scope, tagged_enums, extern_fns, bound, budget, true)
        }
        ExprKind::Index { target, index } => {
            expr_inline_ok(target, registry, mod_scope, tagged_enums, extern_fns, bound, budget, true)
                && expr_inline_ok(index, registry, mod_scope, tagged_enums, extern_fns, bound, budget, true)
        }
        ExprKind::Slice { target, start, end } => {
            expr_inline_ok(target, registry, mod_scope, tagged_enums, extern_fns, bound, budget, true)
                && start.as_deref().map_or(true, |s| {
                    expr_inline_ok(s, registry, mod_scope, tagged_enums, extern_fns, bound, budget, true)
                })
                && end.as_deref().map_or(true, |s| {
                    expr_inline_ok(s, registry, mod_scope, tagged_enums, extern_fns, bound, budget, true)
                })
        }
        ExprKind::Pop { path, .. } => {
            path_inline_ok(path, registry, mod_scope, tagged_enums, extern_fns, bound, budget)
        }
        ExprKind::Remove { path, key, .. } => {
            path_inline_ok(path, registry, mod_scope, tagged_enums, extern_fns, bound, budget)
                && expr_inline_ok(key, registry, mod_scope, tagged_enums, extern_fns, bound, budget, true)
        }
        ExprKind::Call { callee, args, .. } => {
            // Only allow calls to known non-HOF pure builtins, cap-free pack ops, tagged enum constructors, or known non-extern top-level fns.
            // Rejects dynamic/local closures (including shadowed pack/enum names), HOF builtins, cap-gated ops, @extern fns, and cell/wire calls.
            let callee_ok = match &callee.kind {
                ExprKind::Field { target, field } => {
                    if let ExprKind::Ident(pack) = &target.kind {
                        !bound.contains(pack.as_str())
                            && !mod_scope.effects.contains_key(pack)
                            && (registry
                                .lookup_op(pack, field)
                                .is_some_and(|spec| spec.cap.is_none())
                                || mod_scope
                                    .types
                                    .get(pack)
                                    .is_some_and(|ck| tagged_enums.contains(ck)))
                    } else {
                        false
                    }
                }
                ExprKind::Ident(name) => {
                    if mod_scope.cells.contains_key(name) || mod_scope.wires.contains_key(name) {
                        false
                    } else if let Some(bid) = BuiltinId::from_name(name) {
                        is_non_hof_builtin(bid)
                    } else {
                        mod_scope
                            .fns
                            .get(name)
                            .is_some_and(|ck| !extern_fns.contains(ck))
                    }
                }
                _ => false,
            };
            if !callee_ok {
                return false;
            }
            args.iter().all(|a| {
                expr_inline_ok(&a.value, registry, mod_scope, tagged_enums, extern_fns, bound, budget, true)
            })
        }
        ExprKind::If { cond, then_block, else_block } => {
            expr_inline_ok(cond, registry, mod_scope, tagged_enums, extern_fns, bound, budget, true)
                && block_inline_ok(then_block, registry, mod_scope, tagged_enums, extern_fns, bound, budget, in_expr)
                && else_block.as_ref().map_or(true, |eb| {
                    block_inline_ok(eb, registry, mod_scope, tagged_enums, extern_fns, bound, budget, in_expr)
                })
        }
        ExprKind::Block(b) => {
            block_inline_ok(b, registry, mod_scope, tagged_enums, extern_fns, bound, budget, in_expr)
        }
        ExprKind::List(xs) => xs
            .iter()
            .all(|x| expr_inline_ok(x, registry, mod_scope, tagged_enums, extern_fns, bound, budget, true)),
        ExprKind::Record(entries) => entries.iter().all(|en| match en {
            RecordEntry::Field(_, v) | RecordEntry::Spread(v) => {
                expr_inline_ok(v, registry, mod_scope, tagged_enums, extern_fns, bound, budget, true)
            }
        }),
        ExprKind::FStr(parts) => parts.iter().all(|p| match p {
            FStrPart::Expr(sub) => {
                expr_inline_ok(sub, registry, mod_scope, tagged_enums, extern_fns, bound, budget, true)
            }
            FStrPart::Lit(_) => true,
        }),
        ExprKind::Match { subject, arms } => {
            expr_inline_ok(subject, registry, mod_scope, tagged_enums, extern_fns, bound, budget, true)
                && arms.iter().all(|a| {
                    expr_inline_ok(&a.body, registry, mod_scope, tagged_enums, extern_fns, bound, budget, true)
                })
        }
        ExprKind::ErrVal { code, detail } => {
            expr_inline_ok(code, registry, mod_scope, tagged_enums, extern_fns, bound, budget, true)
                && detail.as_deref().map_or(true, |d| {
                    expr_inline_ok(d, registry, mod_scope, tagged_enums, extern_fns, bound, budget, true)
                })
        }
        _ => true,
    }
}

fn path_contains_try(path: &[PathSeg]) -> bool {
    path.iter().any(|seg| match seg {
        PathSeg::Field(_) => false,
        PathSeg::Index(e) => expr_contains_try(e),
    })
}

fn block_contains_try(b: &Block) -> bool {
    b.stmts.iter().any(|s| match s {
        Stmt::Let { value, .. } | Stmt::Ret { value, .. } | Stmt::Expr(value) => {
            expr_contains_try(value)
        }
        Stmt::Assign { path, value, .. } | Stmt::Push { path, value, .. } => {
            path_contains_try(path) || expr_contains_try(value)
        }
        Stmt::IndexAssign { index, value, .. } => {
            expr_contains_try(index) || expr_contains_try(value)
        }
        Stmt::For { iter, body, .. } => expr_contains_try(iter) || block_contains_try(body),
        Stmt::While { cond, body, .. } => expr_contains_try(cond) || block_contains_try(body),
        Stmt::Break { .. } | Stmt::Continue { .. } => false,
    }) || b.tail.as_ref().map(|t| expr_contains_try(t)).unwrap_or(false)
}

fn expr_contains_try(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Try(_) | ExprKind::ErrVal { .. } => true,
        ExprKind::Block(b) => block_contains_try(b),
        ExprKind::Unary { expr, .. } => expr_contains_try(expr),
        ExprKind::Field { target, .. } => expr_contains_try(target),
        ExprKind::Index { target, index } => expr_contains_try(target) || expr_contains_try(index),
        ExprKind::Slice { target, start, end } => {
            expr_contains_try(target)
                || start.as_deref().map(expr_contains_try).unwrap_or(false)
                || end.as_deref().map(expr_contains_try).unwrap_or(false)
        }
        ExprKind::Remove { path, key, .. } => path_contains_try(path) || expr_contains_try(key),
        ExprKind::Pop { path, .. } => path_contains_try(path),
        ExprKind::Binary { op: BinOp::ErrFallback, right, .. } => expr_contains_try(right),
        ExprKind::Binary { left, right, .. } => {
            expr_contains_try(left) || expr_contains_try(right)
        }
        ExprKind::Call { callee, args, .. } => {
            expr_contains_try(callee) || args.iter().any(|a| expr_contains_try(&a.value))
        }
        ExprKind::FStr(parts) => parts.iter().any(|p| match p {
            FStrPart::Expr(sub) => expr_contains_try(sub),
            FStrPart::Lit(_) => false,
        }),
        ExprKind::Record(fs) => fs.iter().any(|entry| match entry {
            RecordEntry::Field(_, v) | RecordEntry::Spread(v) => expr_contains_try(v),
        }),
        ExprKind::List(xs) => xs.iter().any(expr_contains_try),
        ExprKind::If { cond, then_block, else_block } => {
            expr_contains_try(cond)
                || block_contains_try(then_block)
                || else_block.as_ref().map(block_contains_try).unwrap_or(false)
        }
        ExprKind::Match { subject, arms } => {
            expr_contains_try(subject) || arms.iter().any(|a| expr_contains_try(&a.body))
        }
        ExprKind::Handle { body, clauses } => {
            block_contains_try(body) || clauses.iter().any(|c| expr_contains_try(&c.body))
        }
        _ => false,
    }
}

/// Compact expression label used only by `Op::TracePipe` events (max ~48 chars downstream).
fn short_expr_label(e: &Expr) -> String {
    match &e.kind {
        ExprKind::Int(n) => n.to_string(),
        ExprKind::Float(f) => f.to_string(),
        ExprKind::Bool(b) => b.to_string(),
        ExprKind::None => "none".into(),
        ExprKind::Str(s) => format!("\"{}\"", s),
        ExprKind::FStr(_) => "f\"...\"".into(),
        ExprKind::Ident(s) => s.clone(),
        ExprKind::Field { target, field } => format!("{}.{}", short_expr_label(target), field),
        ExprKind::Index { target, index } => {
            format!("{}[{}]", short_expr_label(target), short_expr_label(index))
        }
        ExprKind::Call { callee, args, .. } => {
            let a = args
                .iter()
                .map(|arg| match &arg.name {
                    Some(n) => format!("{}: {}", n, short_expr_label(&arg.value)),
                    None => short_expr_label(&arg.value),
                })
                .collect::<Vec<_>>()
                .join(", ");
            format!("{}({})", short_expr_label(callee), a)
        }
        ExprKind::Try(inner) => format!("{}?", short_expr_label(inner)),
        ExprKind::Lambda { params, .. } => format!("({}) => ...", params.join(", ")),
        ExprKind::List(_) => "[...]".into(),
        ExprKind::Record(_) => "{...}".into(),
        ExprKind::Unary { op, expr } => {
            let sym = match op {
                UnaryOp::Neg => "-",
                UnaryOp::Not => "!",
                UnaryOp::BitNot => "~",
            };
            format!("{}{}", sym, short_expr_label(expr))
        }
        ExprKind::Binary { op, left, right } => {
            format!("{} {} {}", short_expr_label(left), op.as_str(), short_expr_label(right))
        }
        _ => "<expr>".into(),
    }
}
