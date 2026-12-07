use crate::bytecode::CompiledProgram;
use serde::Serialize;
use std::collections::HashMap;
use std::time::Instant;

#[derive(Debug, Clone, Serialize)]
pub struct FnProfileEntry {
    pub name: String,
    pub kind: &'static str,
    pub calls: u64,
    pub self_ms: f64,
    pub total_ms: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct OpProfileEntry {
    pub op: String,
    pub calls: u64,
    pub total_ms: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct VmProfileReport {
    pub compile_ms: f64,
    pub exec_ms: f64,
    pub total_steps: usize,
    pub cow_list_clones: usize,
    pub cow_record_clones: usize,
    pub top_fns: Vec<FnProfileEntry>,
    pub top_ops: Vec<OpProfileEntry>,
}

struct ChunkStats {
    name: String,
    kind: &'static str,
    calls: u64,
    self_ns: u64,
    total_ns: u64,
    active_depth: u32,
}

struct OpStats {
    op: String,
    calls: u64,
    total_ns: u64,
}

struct ProfFrame {
    chunk_id: usize,
    start: Instant,
    child_ns: u64,
}

pub struct VmProfiler {
    pub compile_ns: u64,
    pub exec_ns: u64,
    pub cow_list_clones: usize,
    pub cow_record_clones: usize,
    chunks: Vec<ChunkStats>,
    ops: Vec<OpStats>,
    site_to_op: Vec<usize>,
    frames: Vec<ProfFrame>,
}

impl VmProfiler {
    pub fn new(compiled: &CompiledProgram, compile_ns: u64) -> Self {
        let mut chunks: Vec<ChunkStats> = compiled
            .chunks
            .iter()
            .map(|c| ChunkStats {
                name: c.name.clone(),
                kind: "fn",
                calls: 0,
                self_ns: 0,
                total_ns: 0,
                active_depth: 0,
            })
            .collect();

        for f in &compiled.fns {
            if let Some(st) = chunks.get_mut(f.chunk_id as usize) {
                st.name = f.name.clone();
                st.kind = "fn";
            }
        }
        for c in &compiled.cells {
            if let Some(st) = chunks.get_mut(c.chunk_id as usize) {
                st.name = c.name.clone();
                st.kind = "cell";
            }
        }
        for w in &compiled.wires {
            if let Some(st) = chunks.get_mut(w.chunk_id as usize) {
                st.name = w.name.clone();
                st.kind = "wire";
            }
        }
        for d in &compiled.closure_descs {
            let cid = d.chunk_id as usize;
            if let Some(st) = chunks.get_mut(cid) {
                let line = compiled.chunks[cid].lines.first().copied().unwrap_or(0);
                st.name = if line > 0 {
                    format!("<lambda:L{}>", line)
                } else {
                    "<lambda>".to_string()
                };
                st.kind = "lambda";
            }
        }

        let mut ops: Vec<OpStats> = Vec::new();
        let mut op_idx_map: HashMap<String, usize> = HashMap::new();
        let mut site_to_op: Vec<usize> = Vec::with_capacity(compiled.pack_sites.len());
        for site in &compiled.pack_sites {
            let key = format!("{}.{}", site.pack, site.op);
            let idx = if let Some(&existing) = op_idx_map.get(&key) {
                existing
            } else {
                let next = ops.len();
                op_idx_map.insert(key.clone(), next);
                ops.push(OpStats {
                    op: key,
                    calls: 0,
                    total_ns: 0,
                });
                next
            };
            site_to_op.push(idx);
        }

        Self {
            compile_ns,
            exec_ns: 0,
            cow_list_clones: 0,
            cow_record_clones: 0,
            chunks,
            ops,
            site_to_op,
            frames: Vec::with_capacity(32),
        }
    }

    #[inline]
    pub fn on_enter(&mut self, chunk_id: u32) {
        let cid = chunk_id as usize;
        if let Some(st) = self.chunks.get_mut(cid) {
            st.calls += 1;
            st.active_depth += 1;
        }
        self.frames.push(ProfFrame {
            chunk_id: cid,
            start: Instant::now(),
            child_ns: 0,
        });
    }

    #[inline]
    pub fn on_exit(&mut self) {
        self.on_exit_at(Instant::now());
    }

    #[inline]
    pub fn on_exit_at(&mut self, now: Instant) {
        let Some(pf) = self.frames.pop() else {
            return;
        };
        let elapsed = now.saturating_duration_since(pf.start).as_nanos() as u64;
        let self_delta = elapsed.saturating_sub(pf.child_ns);
        if let Some(st) = self.chunks.get_mut(pf.chunk_id) {
            st.self_ns = st.self_ns.saturating_add(self_delta);
            st.active_depth = st.active_depth.saturating_sub(1);
            if st.active_depth == 0 {
                st.total_ns = st.total_ns.saturating_add(elapsed);
            }
        }
        if let Some(parent) = self.frames.last_mut() {
            parent.child_ns = parent.child_ns.saturating_add(elapsed);
        }
    }

    #[inline]
    pub fn record_pack_op(&mut self, site_id: usize, elapsed_ns: u64) {
        if let Some(&op_idx) = self.site_to_op.get(site_id) {
            if let Some(st) = self.ops.get_mut(op_idx) {
                st.calls += 1;
                st.total_ns = st.total_ns.saturating_add(elapsed_ns);
            }
        }
    }

    pub fn build_report(&self, total_steps: usize) -> VmProfileReport {
        let mut fn_entries: Vec<&ChunkStats> =
            self.chunks.iter().filter(|c| c.calls > 0).collect();
        fn_entries.sort_by(|a, b| {
            b.self_ns
                .cmp(&a.self_ns)
                .then_with(|| b.total_ns.cmp(&a.total_ns))
                .then_with(|| b.calls.cmp(&a.calls))
                .then_with(|| a.name.cmp(&b.name))
        });
        let top_fns: Vec<FnProfileEntry> = fn_entries
            .into_iter()
            .take(20)
            .map(|c| FnProfileEntry {
                name: c.name.clone(),
                kind: c.kind,
                calls: c.calls,
                self_ms: ns_to_ms(c.self_ns),
                total_ms: ns_to_ms(c.total_ns),
            })
            .collect();

        let mut op_entries: Vec<&OpStats> = self.ops.iter().filter(|o| o.calls > 0).collect();
        op_entries.sort_by(|a, b| {
            b.total_ns
                .cmp(&a.total_ns)
                .then_with(|| b.calls.cmp(&a.calls))
                .then_with(|| a.op.cmp(&b.op))
        });
        let top_ops: Vec<OpProfileEntry> = op_entries
            .into_iter()
            .take(20)
            .map(|o| OpProfileEntry {
                op: o.op.clone(),
                calls: o.calls,
                total_ms: ns_to_ms(o.total_ns),
            })
            .collect();

        VmProfileReport {
            compile_ms: ns_to_ms(self.compile_ns),
            exec_ms: ns_to_ms(self.exec_ns),
            total_steps,
            cow_list_clones: self.cow_list_clones,
            cow_record_clones: self.cow_record_clones,
            top_fns,
            top_ops,
        }
    }
}

#[inline]
fn ns_to_ms(ns: u64) -> f64 {
    ((ns as f64) / 1_000.0).round() / 1_000.0
}
