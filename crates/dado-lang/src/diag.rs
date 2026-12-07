#![allow(dead_code)]
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Span {
    pub line: usize,
    pub col: usize,
    pub offset: usize,
    pub len: usize,
}

impl Span {
    pub fn new(line: usize, col: usize, offset: usize, len: usize) -> Self {
        Self { line, col, offset, len }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Patch {
    pub line: usize,
    pub col: usize,
    pub replacement: String,
    pub desc: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Diagnostic {
    pub code: String,
    pub severity: String, // "error" | "warn"
    pub file: String,
    pub line: usize,
    pub col: usize,
    pub msg: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub got: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub want: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub patches: Vec<Patch>,
}

impl Diagnostic {
    pub fn error(code: impl Into<String>, file: impl Into<String>, span: Span, msg: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            severity: "error".into(),
            file: file.into(),
            line: span.line,
            col: span.col,
            msg: msg.into(),
            got: None,
            want: None,
            patches: Vec::new(),
        }
    }

    pub fn with_types(mut self, got: impl Into<String>, want: impl Into<String>) -> Self {
        self.got = Some(got.into());
        self.want = Some(want.into());
        self
    }

    pub fn with_patch(mut self, span: Span, replacement: impl Into<String>, desc: impl Into<String>) -> Self {
        self.patches.push(Patch {
            line: span.line,
            col: span.col,
            replacement: replacement.into(),
            desc: desc.into(),
        });
        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepairReceipt {
    pub line: usize,
    pub from: String,
    pub to: String,
    pub rule: String,
}

impl RepairReceipt {
    pub fn compact(&self) -> String {
        format!("L{}:{}->{}", self.line, self.from, self.to)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FaultSnapshot {
    pub ok: bool,
    pub code: String,
    pub cell: String,
    pub line: usize,
    pub msg: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<serde_json::Value>,
    pub locals: serde_json::Value,
    pub committed_ops: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

/// Truncate a string cleanly to at most `max_chars` characters with a compact marker.
pub fn truncate_chars(s: &str, max_chars: usize) -> (String, usize) {
    let count = s.chars().count();
    if count <= max_chars {
        return (s.to_string(), 0);
    }
    let kept: String = s.chars().take(max_chars).collect();
    (kept, count - max_chars)
}

/// Simple Levenshtein edit distance for Tier 1 std/keyword typo recovery.
pub fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut curr = vec![0; b.len() + 1];
    for (i, &ca) in a.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &cb) in b.iter().enumerate() {
            let cost = if ca == cb { 0 } else { 1 };
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b.len()]
}
