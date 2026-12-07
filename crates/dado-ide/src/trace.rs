use dado_lang::abi::TraceHook;
use dado_lang::value::Value;
use serde::Serialize;
use serde_json::{Map, Value as JsonValue};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone)]
pub struct TraceFilter {
    pub cell: Option<String>,
    pub breakpoint_line: Option<usize>,
    pub watch: BTreeSet<String>,
    pub max_events: usize,
}

impl Default for TraceFilter {
    fn default() -> Self {
        Self {
            cell: None,
            breakpoint_line: None,
            watch: BTreeSet::new(),
            max_events: 50,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct TraceEvent {
    pub seq: usize,
    pub kind: String,
    pub cell: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub val: JsonValue,
}

/// Zero-`print` Time-Travel Debugger & Pipeline Tracer for Agents.
pub struct TraceRecorder {
    pub filter: TraceFilter,
    pub events: Vec<TraceEvent>,
    pub total_seen: usize,
}

impl TraceRecorder {
    pub fn new(filter: TraceFilter) -> Self {
        Self {
            filter,
            events: Vec::new(),
            total_seen: 0,
        }
    }

    fn matches_cell(&self, cell: &str) -> bool {
        self.filter.cell.as_deref().map(|c| c == cell).unwrap_or(true)
    }

    fn push_event(&mut self, kind: &str, cell: &str, line: Option<usize>, label: Option<String>, val: JsonValue) {
        self.total_seen += 1;
        if self.events.len() < self.filter.max_events {
            self.events.push(TraceEvent {
                seq: self.total_seen,
                kind: kind.into(),
                cell: cell.into(),
                line,
                label,
                val,
            });
        }
    }

    pub fn truncated(&self) -> usize {
        self.total_seen.saturating_sub(self.events.len())
    }
}

impl TraceHook for TraceRecorder {
    fn is_active(&self) -> bool {
        true
    }

    fn on_cell_enter(&mut self, cell: &str, inputs: &BTreeMap<String, Value>) {
        if !self.matches_cell(cell) || self.filter.breakpoint_line.is_some() {
            return;
        }
        let mut obj = Map::new();
        for (k, v) in inputs {
            if self.filter.watch.is_empty() || self.filter.watch.contains(k) {
                obj.insert(k.clone(), v.compact_summary());
            }
        }
        if !self.filter.watch.is_empty() && obj.is_empty() {
            return;
        }
        self.push_event("cell_enter", cell, None, None, JsonValue::Object(obj));
    }

    fn on_cell_exit(&mut self, cell: &str, output: &Value) {
        if !self.matches_cell(cell) || self.filter.breakpoint_line.is_some() {
            return;
        }
        if !self.filter.watch.is_empty() {
            if let Value::Record(m) = output {
                let mut obj = Map::new();
                for (k, v) in m.iter() {
                    if self.filter.watch.contains(k.as_ref()) {
                        obj.insert(k.to_string(), v.compact_summary());
                    }
                }
                if !obj.is_empty() {
                    self.push_event("cell_exit", cell, None, None, JsonValue::Object(obj));
                }
            }
            return;
        }
        self.push_event("cell_exit", cell, None, None, output.compact_summary());
    }

    fn on_let(&mut self, cell: &str, line: usize, var: &str, val: &Value) {
        if !self.matches_cell(cell) || self.filter.breakpoint_line.is_some() {
            return;
        }
        if !self.filter.watch.is_empty() && !self.filter.watch.contains(var) {
            return;
        }
        self.push_event("let", cell, Some(line), Some(var.into()), val.compact_summary());
    }

    fn on_pipe(&mut self, cell: &str, line: usize, stage: &str, val: &Value) {
        if !self.matches_cell(cell) || self.filter.breakpoint_line.is_some() || !self.filter.watch.is_empty() {
            return;
        }
        let short_stage: String = stage.chars().take(48).collect();
        self.push_event("pipe", cell, Some(line), Some(short_stage), val.compact_summary());
    }

    fn on_stmt_line(&mut self, cell: &str, line: usize, env: &BTreeMap<String, Value>) {
        let Some(bp) = self.filter.breakpoint_line else {
            return;
        };
        if !self.matches_cell(cell) || line != bp {
            return;
        }
        let mut locals = Map::new();
        for (k, v) in env {
            if self.filter.watch.is_empty() || self.filter.watch.contains(k) {
                locals.insert(k.clone(), v.compact_summary());
            }
        }
        if !self.filter.watch.is_empty() && locals.is_empty() {
            return;
        }
        self.push_event("breakpoint", cell, Some(line), None, JsonValue::Object(locals));
    }
}
