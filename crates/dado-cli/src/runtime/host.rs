#![allow(dead_code)]
use dado_lang::abi::{CapabilityHost, CapabilityRegistry, EffectTag, OpSpec};
use dado_lang::value::{
    BytesView, Value, base64_decode, base64_encode, contains_cont, contains_handle,
    decode_mock_handle_json,
};
use globset::Glob;
use regex::Regex;
use serde_json::Value as JsonValue;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};
use walkdir::WalkDir;

pub fn builtin_packs() -> &'static [String] {
    static PACKS: OnceLock<Vec<String>> = OnceLock::new();
    PACKS.get_or_init(|| {
        ["fs", "txt", "data", "bytes", "exec", "path", "env", "time"]
            .iter()
            .map(|s| (*s).to_string())
            .collect()
    })
}

pub fn builtin_ops() -> &'static [OpSpec] {
    static OPS: OnceLock<Vec<OpSpec>> = OnceLock::new();
    OPS.get_or_init(|| {
        vec![
            // fs (11: 0..=10)
            OpSpec::new("fs", "find", Some("fs.read"), EffectTag::Read, &["dir", "glob"], &["exclude_dirs"], Some("dir"), true, "fs.find(dir: path, glob: str, exclude_dirs?: list<str>) -> list<path>!"),
            OpSpec::new("fs", "read", Some("fs.read"), EffectTag::Read, &["path"], &[], Some("path"), true, "fs.read(path: path) -> str!"),
            OpSpec::new("fs", "exists", Some("fs.read"), EffectTag::Read, &["path"], &[], Some("path"), false, "fs.exists(path: path) -> bool"),
            OpSpec::new("fs", "stat", Some("fs.read"), EffectTag::Read, &["path"], &[], Some("path"), true, "fs.stat(path: path) -> {size: int, is_dir: bool, exists: bool}!"),
            OpSpec::new("fs", "write", Some("fs.write"), EffectTag::Write, &["path", "text"], &[], None, true, "fs.write(path: path, text: str) -> {path: path, bytes: int}!"),
            OpSpec::new("fs", "append", Some("fs.write"), EffectTag::Write, &["path", "text"], &[], None, true, "fs.append(path: path, text: str) -> {path: path, bytes: int}!"),
            OpSpec::new("fs", "mkdir", Some("fs.write"), EffectTag::Write, &["path"], &[], Some("path"), true, "fs.mkdir(path: path) -> bool!"),
            OpSpec::new("fs", "move", Some("fs.write"), EffectTag::Write, &["from", "to"], &[], None, true, "fs.move(from: path, to: path) -> bool!"),
            OpSpec::new("fs", "del", Some("fs.del"), EffectTag::Destructive, &["path"], &[], Some("path"), true, "fs.del(path: path) -> bool!"),
            OpSpec::new("fs", "read_bytes", Some("fs.read"), EffectTag::Read, &["path"], &[], Some("path"), true, "fs.read_bytes(path: path) -> bytes!"),
            OpSpec::new("fs", "write_bytes", Some("fs.write"), EffectTag::Write, &["path", "data"], &[], None, true, "fs.write_bytes(path: path, data: bytes) -> {path: path, bytes: int}!"),

            // txt (19: 11..=29)
            OpSpec::new("txt", "contains", None, EffectTag::Pure, &["text", "sub"], &[], Some("text"), false, "txt.contains(text: str, sub: str) -> bool"),
            OpSpec::new("txt", "count", None, EffectTag::Pure, &["text", "sub"], &[], Some("text"), false, "txt.count(text: str, sub: str) -> int"),
            OpSpec::new("txt", "replace", None, EffectTag::Pure, &["text", "from", "to"], &[], Some("text"), false, "txt.replace(text: str, from: str, to: str) -> str"),
            OpSpec::new("txt", "split", None, EffectTag::Pure, &["text", "sep"], &[], Some("text"), false, "txt.split(text: str, sep: str) -> list<str>"),
            OpSpec::new("txt", "join", None, EffectTag::Pure, &["items", "sep"], &[], Some("items"), false, "txt.join(items: list<str>, sep: str) -> str"),
            OpSpec::new("txt", "trim", None, EffectTag::Pure, &["text"], &[], Some("text"), false, "txt.trim(text: str) -> str"),
            OpSpec::new("txt", "lower", None, EffectTag::Pure, &["text"], &[], Some("text"), false, "txt.lower(text: str) -> str"),
            OpSpec::new("txt", "upper", None, EffectTag::Pure, &["text"], &[], Some("text"), false, "txt.upper(text: str) -> str"),
            OpSpec::new("txt", "lines", None, EffectTag::Pure, &["text"], &[], Some("text"), false, "txt.lines(text: str) -> list<str>"),
            OpSpec::new("txt", "words", None, EffectTag::Pure, &["text"], &[], Some("text"), false, "txt.words(text: str) -> list<str>"),
            OpSpec::new("txt", "starts_with", None, EffectTag::Pure, &["text", "prefix"], &[], Some("text"), false, "txt.starts_with(text: str, prefix: str) -> bool"),
            OpSpec::new("txt", "ends_with", None, EffectTag::Pure, &["text", "suffix"], &[], Some("text"), false, "txt.ends_with(text: str, suffix: str) -> bool"),
            OpSpec::new("txt", "regex_find", None, EffectTag::Pure, &["text", "pattern"], &[], Some("text"), true, "txt.regex_find(text: str, pattern: str) -> list<str>!"),
            OpSpec::new("txt", "regex_replace", None, EffectTag::Pure, &["text", "pattern", "to"], &[], Some("text"), true, "txt.regex_replace(text: str, pattern: str, to: str) -> str!"),
            OpSpec::new("txt", "chars", None, EffectTag::Pure, &["text"], &[], Some("text"), false, "txt.chars(text: str) -> list<str>"),
            OpSpec::new("txt", "slice", None, EffectTag::Pure, &["text", "start"], &["end"], Some("text"), false, "txt.slice(text: str, start: int, end?: int) -> str"),
            OpSpec::new("txt", "index_of", None, EffectTag::Pure, &["text", "sub"], &[], Some("text"), false, "txt.index_of(text: str, sub: str) -> int"),
            OpSpec::new("txt", "char_code", None, EffectTag::Pure, &["ch"], &[], Some("ch"), false, "txt.char_code(ch: str) -> int"),
            OpSpec::new("txt", "from_char_code", None, EffectTag::Pure, &["code"], &[], Some("code"), true, "txt.from_char_code(code: int) -> str!"),

            // data (7: 30..=36)
            OpSpec::new("data", "from_json", None, EffectTag::Pure, &["text"], &[], Some("text"), true, "data.from_json<T>(text: str) -> T!"),
            OpSpec::new("data", "to_json", None, EffectTag::Pure, &["value"], &["pretty"], Some("value"), true, "data.to_json(value: any, pretty?: bool) -> str!"),
            OpSpec::new("data", "from_toml", None, EffectTag::Pure, &["text"], &[], Some("text"), true, "data.from_toml(text: str) -> any!"),
            OpSpec::new("data", "to_toml", None, EffectTag::Pure, &["value"], &[], Some("value"), true, "data.to_toml(value: any) -> str!"),
            OpSpec::new("data", "from_csv", None, EffectTag::Pure, &["text"], &[], Some("text"), true, "data.from_csv(text: str) -> list<record>!"),
            OpSpec::new("data", "to_csv", None, EffectTag::Pure, &["rows"], &[], Some("rows"), true, "data.to_csv(rows: list<record>) -> str!"),
            OpSpec::new("data", "hash", None, EffectTag::Pure, &["text"], &[], Some("text"), false, "data.hash(text: str) -> str"),

            // bytes (16: 37..=52)
            OpSpec::new("bytes", "empty", None, EffectTag::Pure, &[], &[], None, false, "bytes.empty() -> bytes"),
            OpSpec::new("bytes", "alloc", None, EffectTag::Pure, &["len"], &[], Some("len"), true, "bytes.alloc(len: int) -> bytes!"),
            OpSpec::new("bytes", "from_str", None, EffectTag::Pure, &["text"], &[], Some("text"), false, "bytes.from_str(text: str) -> bytes"),
            OpSpec::new("bytes", "to_str", None, EffectTag::Pure, &["data"], &[], Some("data"), true, "bytes.to_str(data: bytes) -> str!"),
            OpSpec::new("bytes", "from_list", None, EffectTag::Pure, &["items"], &[], Some("items"), true, "bytes.from_list(items: list<int>) -> bytes!"),
            OpSpec::new("bytes", "to_list", None, EffectTag::Pure, &["data"], &[], Some("data"), false, "bytes.to_list(data: bytes) -> list<int>"),
            OpSpec::new("bytes", "from_hex", None, EffectTag::Pure, &["text"], &[], Some("text"), true, "bytes.from_hex(text: str) -> bytes!"),
            OpSpec::new("bytes", "to_hex", None, EffectTag::Pure, &["data"], &[], Some("data"), false, "bytes.to_hex(data: bytes) -> str"),
            OpSpec::new("bytes", "from_base64", None, EffectTag::Pure, &["text"], &[], Some("text"), true, "bytes.from_base64(text: str) -> bytes!"),
            OpSpec::new("bytes", "to_base64", None, EffectTag::Pure, &["data"], &[], Some("data"), false, "bytes.to_base64(data: bytes) -> str"),
            OpSpec::new("bytes", "slice", None, EffectTag::Pure, &["data", "start"], &["end"], Some("data"), false, "bytes.slice(data: bytes, start: int, end?: int) -> bytes"),
            OpSpec::new("bytes", "concat", None, EffectTag::Pure, &["items"], &[], Some("items"), false, "bytes.concat(items: list<bytes>) -> bytes"),
            OpSpec::new("bytes", "index_of", None, EffectTag::Pure, &["data", "sub"], &[], Some("data"), false, "bytes.index_of(data: bytes, sub: bytes) -> int"),
            OpSpec::new("bytes", "hash", None, EffectTag::Pure, &["data"], &[], Some("data"), false, "bytes.hash(data: bytes) -> str"),
            OpSpec::new("bytes", "read_int", None, EffectTag::Pure, &["data", "offset", "width"], &["signed", "endian"], Some("data"), true, "bytes.read_int(data: bytes, offset: int, width: int, signed?: bool, endian?: str) -> int!"),
            OpSpec::new("bytes", "from_int", None, EffectTag::Pure, &["value", "width"], &["endian"], Some("value"), true, "bytes.from_int(value: int, width: int, endian?: str) -> bytes!"),

            // exec (1: 53)
            OpSpec::new("exec", "run", Some("exec"), EffectTag::Exec, &["bin", "args"], &["cwd", "timeout_ms", "env"], None, true, "exec.run(bin: str, args: list<str>, cwd?: path, timeout_ms?: int, env?: map<str,str>) -> {code: int, stdout: str, stderr: str}!"),

            // path (5: 54..=58)
            OpSpec::new("path", "join", None, EffectTag::Pure, &["base", "child"], &[], Some("base"), false, "path.join(base: path, child: str) -> path"),
            OpSpec::new("path", "dir", None, EffectTag::Pure, &["path"], &[], Some("path"), false, "path.dir(path: path) -> path"),
            OpSpec::new("path", "name", None, EffectTag::Pure, &["path"], &[], Some("path"), false, "path.name(path: path) -> str"),
            OpSpec::new("path", "stem", None, EffectTag::Pure, &["path"], &[], Some("path"), false, "path.stem(path: path) -> str"),
            OpSpec::new("path", "ext", None, EffectTag::Pure, &["path"], &[], Some("path"), false, "path.ext(path: path) -> str"),

            // env (3: 59..=61)
            OpSpec::new("env", "get", Some("env.read"), EffectTag::Read, &["name"], &[], Some("name"), false, "env.get(name: str) -> str?"),
            OpSpec::new("env", "cwd", Some("env.read"), EffectTag::Read, &[], &[], None, false, "env.cwd() -> path"),
            OpSpec::new("env", "os", Some("env.read"), EffectTag::Read, &[], &[], None, false, "env.os() -> str"),

            // time (2: 62..=63)
            OpSpec::new("time", "now", Some("time"), EffectTag::Read, &[], &[], None, false, "time.now() -> str"),
            OpSpec::new("time", "unix_ms", Some("time"), EffectTag::Read, &[], &[], None, false, "time.unix_ms() -> int"),
        ]
    })
}

#[derive(Debug, Clone, Default)]
pub struct RuntimeRegistry;

impl RuntimeRegistry {
    pub fn new() -> Self {
        Self
    }
}

impl CapabilityRegistry for RuntimeRegistry {
    fn packs(&self) -> &[String] {
        builtin_packs()
    }

    fn ops(&self) -> &[OpSpec] {
        builtin_ops()
    }

    fn lookup_synonym(&self, pack: &str, op: &str) -> Option<(String, String)> {
        let hit = match (pack, op) {
            ("fs", "remove") | ("fs", "rm") | ("fs", "unlink") | ("fs", "delete") => Some(("fs", "del")),
            ("fs", "ls") | ("fs", "glob") | ("fs", "list") => Some(("fs", "find")),
            ("fs", "mv") | ("fs", "rename") => Some(("fs", "move")),
            ("fs", "read_text") | ("fs", "read_file") => Some(("fs", "read")),
            ("fs", "write_text") | ("fs", "write_file") => Some(("fs", "write")),
            ("txt", "includes") => Some(("txt", "contains")),
            ("txt", "replace_all") => Some(("txt", "replace")),
            ("txt", "to_lower") | ("txt", "lowercase") => Some(("txt", "lower")),
            ("txt", "to_upper") | ("txt", "uppercase") => Some(("txt", "upper")),
            ("txt", "strip") => Some(("txt", "trim")),
            ("data", "parse_json") | ("data", "json_parse") => Some(("data", "from_json")),
            ("data", "stringify") | ("data", "json_stringify") => Some(("data", "to_json")),
            ("path", "dirname") | ("path", "parent") => Some(("path", "dir")),
            ("path", "basename") | ("path", "filename") => Some(("path", "name")),
            _ => None,
        };
        hit.map(|(p, o)| (p.to_string(), o.to_string()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunMode {
    Run,
    TestMock,
}

#[derive(Debug, Default, Clone)]
pub struct MockStore {
    pub entries: BTreeMap<String, VecDeque<JsonValue>>,
}

impl MockStore {
    pub fn from_json(v: &JsonValue) -> Result<Self, String> {
        let obj = v.as_object().ok_or("mock fixture must be a JSON object")?;
        let mut entries = BTreeMap::new();
        for (k, val) in obj {
            let q = if let Some(seq) = val.get("_seq").and_then(|s| s.as_array()) {
                VecDeque::from(seq.clone())
            } else {
                VecDeque::from(vec![val.clone()])
            };
            entries.insert(k.clone(), q);
        }
        Ok(Self { entries })
    }

    pub fn take(&mut self, exact_key: &str, fallback_key: &str) -> Option<JsonValue> {
        for key in [exact_key, fallback_key] {
            if let Some(q) = self.entries.get_mut(key) {
                if q.len() > 1 {
                    return q.pop_front();
                } else if let Some(front) = q.front() {
                    return Some(front.clone());
                }
            }
        }
        None
    }
}

enum SliceCacheKind {
    Ascii,
    Utf8 { last_char: usize, last_byte: usize },
}

struct SliceCache {
    text: Rc<str>,
    kind: SliceCacheKind,
}

pub struct RuntimeHost {
    pub registry: RuntimeRegistry,
    pub mode: RunMode,
    pub ops_counts: BTreeMap<String, usize>,
    pub captured_ops: Vec<JsonValue>,
    pub committed_ops: usize,
    pub mocks: MockStore,
    slice_cache: Option<SliceCache>,
}

impl RuntimeHost {
    pub fn new(mode: RunMode, mocks: MockStore) -> Self {
        Self {
            registry: RuntimeRegistry::new(),
            mode,
            ops_counts: BTreeMap::new(),
            captured_ops: Vec::new(),
            committed_ops: 0,
            mocks,
            slice_cache: None,
        }
    }

    #[inline]
    fn txt_slice_val(
        &mut self,
        text_val: &Value,
        start: i64,
        end_opt: Option<i64>,
    ) -> Result<Value, (String, String)> {
        let rc = match text_val {
            Value::Str(s) | Value::Path(s) => s,
            _ => return Err(("ARG_ERR".into(), "missing or non-string argument 'text'".into())),
        };
        let s: &str = rc.as_ref();
        if s.len() < 64 {
            return Ok(txt_slice_impl(s, start, end_opt));
        }
        let s_clamped = start.max(0) as usize;
        if s_clamped >= s.len() {
            return Ok(Value::str(""));
        }
        if let Some(e) = end_opt {
            if e <= start.max(0) {
                return Ok(Value::str(""));
            }
        }
        let hit = self
            .slice_cache
            .as_ref()
            .is_some_and(|c| Rc::ptr_eq(&c.text, rc));
        if !hit {
            let kind = if s.is_ascii() {
                SliceCacheKind::Ascii
            } else {
                SliceCacheKind::Utf8 {
                    last_char: 0,
                    last_byte: 0,
                }
            };
            self.slice_cache = Some(SliceCache {
                text: Rc::clone(rc),
                kind,
            });
        }
        let cache = self.slice_cache.as_mut().unwrap();
        match &mut cache.kind {
            SliceCacheKind::Ascii => {
                let e_raw = match end_opt {
                    None => s.len(),
                    Some(e) => (e as usize).min(s.len()),
                };
                Ok(Value::str(&s[s_clamped..e_raw]))
            }
            SliceCacheKind::Utf8 {
                last_char,
                last_byte,
            } => {
                let (base_char, base_byte) = if s_clamped >= *last_char {
                    (*last_char, *last_byte)
                } else {
                    (0, 0)
                };
                let mut cur_char = base_char;
                let mut iter = s[base_byte..].char_indices();
                while cur_char < s_clamped {
                    if iter.next().is_none() {
                        return Ok(Value::str(""));
                    }
                    cur_char += 1;
                }
                let start_byte = match iter.next() {
                    Some((rel_b, _)) => {
                        let sb = base_byte + rel_b;
                        *last_char = s_clamped;
                        *last_byte = sb;
                        sb
                    }
                    None => return Ok(Value::str("")),
                };
                match end_opt {
                    None => Ok(Value::str(&s[start_byte..])),
                    Some(e) => {
                        let e_idx = e.max(s_clamped as i64) as usize;
                        let need = e_idx - s_clamped;
                        if need == 0 {
                            return Ok(Value::str(""));
                        }
                        // We already consumed the char at `s_clamped`; consume `need - 1` more.
                        let mut rem = need - 1;
                        let mut end_byte = s.len();
                        while rem > 0 {
                            if iter.next().is_none() {
                                break;
                            }
                            rem -= 1;
                        }
                        if rem == 0 {
                            if let Some((rel_end, _)) = iter.next() {
                                end_byte = base_byte + rel_end;
                            }
                        }
                        Ok(Value::str(&s[start_byte..end_byte]))
                    }
                }
            }
        }
    }

    pub fn record_mutating_op(&mut self, op_key: &str) {
        *self.ops_counts.entry(op_key.to_string()).or_insert(0) += 1;
        self.committed_ops += 1;
    }

    fn normalize_path(&self, p: &str) -> PathBuf {
        let path = PathBuf::from(p);
        if path.is_absolute() {
            path
        } else {
            std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")).join(path)
        }
    }
}

impl CapabilityHost for RuntimeHost {
    fn registry(&self) -> &dyn CapabilityRegistry {
        &self.registry
    }

    fn committed_ops(&self) -> usize {
        self.committed_ops
    }

    fn invoke(
        &mut self,
        pack: &str,
        op: &str,
        args: &BTreeMap<String, Value>,
    ) -> Result<Value, (String, String)> {
        if self.mode == RunMode::TestMock {
            let key_arg = args
                .get("path")
                .or_else(|| args.get("bin"))
                .or_else(|| args.get("from"))
                .or_else(|| args.get("dir"))
                .or_else(|| args.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let exact = format!("{}.{}:{}", pack, op, key_arg);
            let fallback = format!("{}.{}", pack, op);
            let spec = self.registry.lookup_op(pack, op);
            let is_fallible = spec.map(|s| s.fallible).unwrap_or(false);
            let is_mut = spec.map(|s| s.effect.is_mutating()).unwrap_or(false);
            if is_mut {
                *self.ops_counts.entry(fallback.clone()).or_insert(0) += 1;
                self.captured_ops.push(serde_json::json!({ "op": fallback, "args": Value::record(args.clone()).compact_summary() }));
            }
            if let Some(mock_val) = self.mocks.take(&exact, &fallback) {
                let v = Value::from_json(&mock_val);
                if pack == "fs" && op == "read_bytes" {
                    if let Value::Str(s) = &v {
                        return match base64_decode(s.as_ref()) {
                            Ok(bytes) => {
                                let bv = Value::bytes(bytes);
                                Ok(if is_fallible { Value::Ok(Box::new(bv)) } else { bv })
                            }
                            Err(msg) => Ok(Value::err_msg(
                                "BYTES004",
                                format!("mock fs.read_bytes invalid base64: {}", msg),
                            )),
                        };
                    }
                }
                return Ok(if is_fallible { Value::Ok(Box::new(v)) } else { v });
            }
            if is_mut {
                let v = Value::record(BTreeMap::from([
                    ("mocked".into(), Value::Bool(true)),
                    ("op".into(), Value::from_string(fallback)),
                ]));
                return Ok(if is_fallible { Value::Ok(Box::new(v)) } else { v });
            }
        }

        match (pack, op) {
            // fs
            ("fs", "find") => {
                let dir = req_str_ref(args, "dir")?;
                let glob_pat = req_str_ref(args, "glob")?;
                let mut exclude_set: BTreeSet<String> = BTreeSet::new();
                if let Some(ev) = args.get("exclude_dirs") {
                    if !matches!(ev, Value::None) {
                        let Value::List(items) = ev else {
                            return Err(("ARG_ERR".into(), "fs.find 'exclude_dirs' must be list<str>".into()));
                        };
                        for item in items.iter() {
                            let Some(s) = item.as_str() else {
                                return Err(("ARG_ERR".into(), "fs.find 'exclude_dirs' entries must be strings".into()));
                            };
                            if s.is_empty() || s.contains('/') || s.contains('\\') || s.contains('\0') {
                                return Err(("ARG_ERR".into(), format!("invalid exclude_dirs directory name '{}'", s)));
                            }
                            let key = if cfg!(windows) { s.to_lowercase() } else { s.to_string() };
                            exclude_set.insert(key);
                        }
                    }
                }
                let matcher = Glob::new(glob_pat)
                    .map_err(|e| ("FS_GLOB".into(), e.to_string()))?
                    .compile_matcher();
                let mut found: Vec<String> = Vec::new();
                let base = PathBuf::from(dir);
                if base.exists() {
                    let walker = WalkDir::new(&base).into_iter().filter_entry(|entry| {
                        if exclude_set.is_empty() || entry.depth() == 0 || !entry.file_type().is_dir() {
                            return true;
                        }
                        let name = entry.file_name().to_string_lossy();
                        let key = if cfg!(windows) { name.to_lowercase() } else { name.into_owned() };
                        !exclude_set.contains(&key)
                    });
                    for entry in walker.filter_map(|e| e.ok()) {
                        if entry.file_type().is_file() {
                            let p = entry.path();
                            let rel = p.strip_prefix(&base).unwrap_or(p);
                            let rel_s = rel.to_string_lossy().replace('\\', "/");
                            if matcher.is_match(&rel_s) || matcher.is_match(p.file_name().unwrap_or_default()) {
                                found.push(p.to_string_lossy().replace('\\', "/"));
                            }
                        }
                    }
                }
                found.sort();
                Ok(Value::Ok(Box::new(Value::list(found.into_iter().map(Value::from_path_string).collect()))))
            }
            ("fs", "read") => {
                let p = req_str_ref(args, "path")?;
                let norm = self.normalize_path(p);
                match std::fs::read_to_string(&norm) {
                    Ok(s) => Ok(Value::Ok(Box::new(Value::from_string(s)))),
                    Err(e) => Ok(Value::err_msg("fs_read_err", format!("{}: {}", p, e))),
                }
            }
            ("fs", "exists") => {
                let p = req_str_ref(args, "path")?;
                Ok(Value::Bool(self.normalize_path(p).exists()))
            }
            ("fs", "stat") => {
                let p = req_str_ref(args, "path")?;
                let norm = self.normalize_path(p);
                match std::fs::metadata(&norm) {
                    Ok(m) => Ok(Value::Ok(Box::new(Value::record(BTreeMap::from([
                        ("size".into(), Value::Int(m.len() as i64)),
                        ("is_dir".into(), Value::Bool(m.is_dir())),
                        ("exists".into(), Value::Bool(true)),
                    ]))))),
                    Err(_) => Ok(Value::Ok(Box::new(Value::record(BTreeMap::from([
                        ("size".into(), Value::Int(0)),
                        ("is_dir".into(), Value::Bool(false)),
                        ("exists".into(), Value::Bool(false)),
                    ]))))),
                }
            }
            ("fs", "write") => {
                let p = req_str_ref(args, "path")?;
                let text = req_str_ref(args, "text")?;
                let norm = self.normalize_path(p);
                if let Some(parent) = norm.parent() {
                    if !parent.as_os_str().is_empty() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                }
                if let Err(e) = std::fs::write(&norm, text) {
                    return Ok(Value::err_msg("fs_write_err", format!("{}: {}", p, e)));
                }
                self.record_mutating_op("fs.write");
                Ok(Value::Ok(Box::new(Value::record(BTreeMap::from([
                    ("path".into(), Value::path(p)),
                    ("bytes".into(), Value::Int(text.len() as i64)),
                ])))))
            }
            ("fs", "append") => {
                let p = req_str_ref(args, "path")?;
                let text = req_str_ref(args, "text")?;
                let norm = self.normalize_path(p);
                use std::io::Write;
                let mut f = match std::fs::OpenOptions::new().create(true).append(true).open(&norm) {
                    Ok(f) => f,
                    Err(e) => return Ok(Value::err_msg("fs_append_err", e.to_string())),
                };
                if let Err(e) = f.write_all(text.as_bytes()) {
                    return Ok(Value::err_msg("fs_append_err", e.to_string()));
                }
                self.record_mutating_op("fs.append");
                Ok(Value::Ok(Box::new(Value::record(BTreeMap::from([
                    ("path".into(), Value::path(p)),
                    ("bytes".into(), Value::Int(text.len() as i64)),
                ])))))
            }
            ("fs", "mkdir") => {
                let p = req_str_ref(args, "path")?;
                let norm = self.normalize_path(p);
                if let Err(e) = std::fs::create_dir_all(&norm) {
                    return Ok(Value::err_msg("fs_mkdir_err", e.to_string()));
                }
                self.record_mutating_op("fs.mkdir");
                Ok(Value::Ok(Box::new(Value::Bool(true))))
            }
            ("fs", "move") => {
                let from = req_str_ref(args, "from")?;
                let to = req_str_ref(args, "to")?;
                if let Err(e) = std::fs::rename(self.normalize_path(from), self.normalize_path(to)) {
                    return Ok(Value::err_msg("fs_move_err", e.to_string()));
                }
                self.record_mutating_op("fs.move");
                Ok(Value::Ok(Box::new(Value::Bool(true))))
            }
            ("fs", "del") => {
                let p = req_str_ref(args, "path")?;
                let norm = self.normalize_path(p);
                let res = if norm.is_dir() { std::fs::remove_dir_all(&norm) } else { std::fs::remove_file(&norm) };
                if let Err(e) = res {
                    return Ok(Value::err_msg("fs_del_err", e.to_string()));
                }
                self.record_mutating_op("fs.del");
                Ok(Value::Ok(Box::new(Value::Bool(true))))
            }
            ("fs", "read_bytes") => {
                let p = req_str_ref(args, "path")?;
                let norm = self.normalize_path(p);
                match std::fs::read(&norm) {
                    Ok(buf) => Ok(Value::Ok(Box::new(Value::bytes(buf)))),
                    Err(e) => Ok(Value::err_msg("fs_read_err", format!("{}: {}", p, e))),
                }
            }
            ("fs", "write_bytes") => {
                let p = req_str_ref(args, "path")?;
                let data = req_bytes_ref(args, "data")?;
                let norm = self.normalize_path(p);
                if let Some(parent) = norm.parent() {
                    if !parent.as_os_str().is_empty() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                }
                if let Err(e) = std::fs::write(&norm, data.as_slice()) {
                    return Ok(Value::err_msg("fs_write_err", format!("{}: {}", p, e)));
                }
                self.record_mutating_op("fs.write_bytes");
                Ok(Value::Ok(Box::new(Value::record(BTreeMap::from([
                    ("path".into(), Value::path(p)),
                    ("bytes".into(), Value::Int(data.len() as i64)),
                ])))))
            }

            // txt
            ("txt", "contains") => Ok(Value::Bool(req_str_ref(args, "text")?.contains(req_str_ref(args, "sub")?))),
            ("txt", "count") => {
                let t = req_str_ref(args, "text")?;
                let sub = req_str_ref(args, "sub")?;
                Ok(Value::Int(if sub.is_empty() { 0 } else { t.matches(sub).count() as i64 }))
            }
            ("txt", "replace") => Ok(Value::from_string(req_str_ref(args, "text")?.replace(req_str_ref(args, "from")?, req_str_ref(args, "to")?))),
            ("txt", "split") => Ok(Value::list(req_str_ref(args, "text")?.split(req_str_ref(args, "sep")?).map(Value::str).collect())),
            ("txt", "join") => {
                let items = match args.get("items") {
                    Some(Value::List(xs)) => xs,
                    _ => return Err(("ARG_ERR".into(), "txt.join expects items: list<str>".into())),
                };
                let sep = req_str_ref(args, "sep")?;
                Ok(txt_join_impl(items, sep))
            }
            ("txt", "trim") => Ok(Value::str(req_str_ref(args, "text")?.trim())),
            ("txt", "lower") => Ok(Value::from_string(req_str_ref(args, "text")?.to_lowercase())),
            ("txt", "upper") => Ok(Value::from_string(req_str_ref(args, "text")?.to_uppercase())),
            ("txt", "lines") => Ok(Value::list(req_str_ref(args, "text")?.lines().map(Value::str).collect())),
            ("txt", "words") => Ok(Value::list(req_str_ref(args, "text")?.split_whitespace().map(Value::str).collect())),
            ("txt", "starts_with") => Ok(Value::Bool(req_str_ref(args, "text")?.starts_with(req_str_ref(args, "prefix")?))),
            ("txt", "ends_with") => Ok(Value::Bool(req_str_ref(args, "text")?.ends_with(req_str_ref(args, "suffix")?))),
            ("txt", "regex_find") => {
                let t = req_str_ref(args, "text")?;
                let pat = req_str_ref(args, "pattern")?;
                match Regex::new(pat) {
                    Ok(re) => Ok(Value::Ok(Box::new(Value::list(re.find_iter(t).map(|m| Value::str(m.as_str())).collect())))),
                    Err(e) => Ok(Value::err_msg("regex_err", e.to_string())),
                }
            }
            ("txt", "regex_replace") => {
                let t = req_str_ref(args, "text")?;
                let pat = req_str_ref(args, "pattern")?;
                let to = req_str_ref(args, "to")?;
                match Regex::new(pat) {
                    Ok(re) => Ok(Value::Ok(Box::new(Value::from_string(re.replace_all(t, to).into_owned())))),
                    Err(e) => Ok(Value::err_msg("regex_err", e.to_string())),
                }
            }
            ("txt", "chars") => {
                let s = req_str_ref(args, "text")?;
                Ok(txt_chars_impl(s))
            }
            ("txt", "slice") => {
                let s = req_str_ref(args, "text")?;
                let start = args.get("start").and_then(|v| v.as_int())
                    .ok_or_else(|| ("ARG_ERR".into(), "txt.slice expects start: int".into()))?;
                let end_opt = match args.get("end") {
                    None | Some(Value::None) => None,
                    Some(v) => Some(v.as_int().ok_or_else(|| ("ARG_ERR".into(), "txt.slice expects end: int".into()))?),
                };
                Ok(txt_slice_impl(s, start, end_opt))
            }
            ("txt", "index_of") => {
                let s = req_str_ref(args, "text")?;
                let sub = req_str_ref(args, "sub")?;
                Ok(txt_index_of_impl(s, sub))
            }
            ("txt", "char_code") => {
                let ch = req_str_ref(args, "ch")?;
                Ok(txt_char_code_impl(ch))
            }
            ("txt", "from_char_code") => {
                let code = args.get("code").and_then(|v| v.as_int())
                    .ok_or_else(|| ("ARG_ERR".into(), "txt.from_char_code expects code: int".into()))?;
                Ok(txt_from_char_code_impl(code))
            }

            // data
            ("data", "from_json") => match serde_json::from_str::<JsonValue>(req_str_ref(args, "text")?) {
                Ok(j) => Ok(Value::Ok(Box::new(Value::from_json(&j)))),
                Err(e) => Ok(Value::err_msg("json_parse_err", e.to_string())),
            },
            ("data", "to_json") => {
                let v = args.get("value").ok_or(("ARG_ERR".into(), "missing 'value'".into()))?;
                if contains_cont(v) {
                    return Err((
                        "EFF003".into(),
                        "effect continuation cannot cross isolation boundary or be serialized"
                            .into(),
                    ));
                }
                if contains_handle(v) {
                    return Err((
                        "ISO005".into(),
                        "opaque handle cannot be serialized or cross isolation boundary".into(),
                    ));
                }
                let pretty = args.get("pretty").and_then(|b| b.as_bool()).unwrap_or(false);
                let s = if pretty { serde_json::to_string_pretty(v) } else { serde_json::to_string(v) };
                match s {
                    Ok(text) => Ok(Value::Ok(Box::new(Value::from_string(text)))),
                    Err(e) => Ok(Value::err_msg("json_ser_err", e.to_string())),
                }
            }
            ("data", "from_toml") => match toml::from_str::<JsonValue>(req_str_ref(args, "text")?) {
                Ok(j) => Ok(Value::Ok(Box::new(Value::from_json(&j)))),
                Err(e) => Ok(Value::err_msg("toml_parse_err", e.to_string())),
            },
            ("data", "to_toml") => {
                let v = args.get("value").ok_or(("ARG_ERR".into(), "missing 'value'".into()))?;
                if contains_cont(v) {
                    return Err((
                        "EFF003".into(),
                        "effect continuation cannot cross isolation boundary or be serialized"
                            .into(),
                    ));
                }
                if contains_handle(v) {
                    return Err((
                        "ISO005".into(),
                        "opaque handle cannot be serialized or cross isolation boundary".into(),
                    ));
                }
                match toml::to_string_pretty(v) {
                    Ok(s) => Ok(Value::Ok(Box::new(Value::from_string(s)))),
                    Err(e) => Ok(Value::err_msg("toml_ser_err", e.to_string())),
                }
            }
            ("data", "from_csv") => {
                let parsed_rows = parse_rfc4180_csv(req_str_ref(args, "text")?);
                let Some(headers) = parsed_rows.first() else {
                    return Ok(Value::Ok(Box::new(Value::list(vec![]))));
                };
                let mut rows = Vec::new();
                for cols in parsed_rows.iter().skip(1) {
                    if cols.iter().all(|c| c.is_empty()) { continue; }
                    let mut rec = BTreeMap::new();
                    for (i, h) in headers.iter().enumerate() {
                        rec.insert(h.clone(), Value::from_string(cols.get(i).cloned().unwrap_or_default()));
                    }
                    rows.push(Value::record(rec));
                }
                Ok(Value::Ok(Box::new(Value::list(rows))))
            }
            ("data", "to_csv") => {
                let rows = match args.get("rows") {
                    Some(Value::List(xs)) => xs,
                    _ => return Err(("ARG_ERR".into(), "data.to_csv expects rows: list<record>".into())),
                };
                if rows.iter().any(contains_cont) {
                    return Err((
                        "EFF003".into(),
                        "effect continuation cannot cross isolation boundary or be serialized"
                            .into(),
                    ));
                }
                if rows.iter().any(contains_handle) {
                    return Err((
                        "ISO005".into(),
                        "opaque handle cannot be serialized or cross isolation boundary".into(),
                    ));
                }
                if rows.is_empty() { return Ok(Value::Ok(Box::new(Value::str("")))); }
                let mut header_set = BTreeSet::new();
                for r in rows.iter() {
                    if let Value::Record(m) = r {
                        for (k, _) in m.iter() { header_set.insert(k.to_string()); }
                    }
                }
                let headers: Vec<String> = header_set.into_iter().collect();
                let mut out = headers.iter().map(|h| escape_csv_cell(h)).collect::<Vec<_>>().join(",") + "\n";
                for r in rows.iter() {
                    if let Value::Record(m) = r {
                        let line: Vec<String> = headers.iter().map(|h| {
                            let raw = m.get(h).and_then(|v| v.as_str()).map(|s| s.to_string())
                                .unwrap_or_else(|| m.get(h).map(|v| serde_json::to_string(v).unwrap_or_default()).unwrap_or_default());
                            escape_csv_cell(&raw)
                        }).collect();
                        out.push_str(&line.join(","));
                        out.push('\n');
                    }
                }
                Ok(Value::Ok(Box::new(Value::from_string(out))))
            }
            ("data", "hash") => {
                let text = req_str_ref(args, "text")?;
                Ok(Value::from_string(blake3::hash(text.as_bytes()).to_hex().to_string()))
            }

            // bytes
            ("bytes", _) => invoke_bytes_map(op, args),

            // path
            ("path", "join") => {
                let joined = PathBuf::from(req_str_ref(args, "base")?).join(req_str_ref(args, "child")?);
                Ok(Value::from_path_string(joined.to_string_lossy().replace('\\', "/")))
            }
            ("path", "dir") => {
                let p = req_str_ref(args, "path")?;
                let parent = Path::new(p).parent().map(|par| par.to_string_lossy().replace('\\', "/")).unwrap_or_default();
                Ok(Value::from_path_string(parent))
            }
            ("path", "name") => {
                let p = req_str_ref(args, "path")?;
                Ok(Value::from_string(Path::new(p).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()))
            }
            ("path", "stem") => {
                let p = req_str_ref(args, "path")?;
                Ok(Value::from_string(Path::new(p).file_stem().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()))
            }
            ("path", "ext") => {
                let p = req_str_ref(args, "path")?;
                Ok(Value::from_string(Path::new(p).extension().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()))
            }

            // env
            ("env", "get") => match std::env::var(req_str_ref(args, "name")?) {
                Ok(v) => Ok(Value::from_string(v)),
                Err(_) => Ok(Value::None),
            },
            ("env", "cwd") => {
                let cwd = std::env::current_dir().map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or_else(|_| ".".into());
                Ok(Value::from_path_string(cwd))
            }
            ("env", "os") => Ok(Value::str(std::env::consts::OS)),

            // time
            ("time", "now") => {
                let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
                Ok(Value::from_string(format_rfc3339_utc(secs)))
            }
            ("time", "unix_ms") => {
                let ms = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0);
                Ok(Value::Int(ms))
            }

            // exec
            ("exec", "run") => {
                let bin = req_str_ref(args, "bin")?;
                let cmd_args: Vec<String> = match args.get("args") {
                    Some(Value::List(xs)) => xs.iter().map(|v| v.as_str().map(|s| s.to_string()).unwrap_or_else(|| v.to_json().to_string())).collect(),
                    _ => return Err(("ARG_ERR".into(), "exec.run expects args: list<str>".into())),
                };
                let timeout_ms = args.get("timeout_ms").and_then(|v| v.as_int()).map(|v| v.clamp(100, 300_000) as u64);
                let mut env_pairs: Vec<(String, String)> = Vec::new();
                if let Some(ev) = args.get("env") {
                    if !matches!(ev, Value::None) {
                        let Value::Record(rec) = ev else {
                            return Err(("ARG_ERR".into(), "exec.run 'env' must be map<str,str>".into()));
                        };
                        for (k, v) in rec.iter() {
                            if k.is_empty() || k.contains('=') || k.contains('\0') {
                                return Err(("ARG_ERR".into(), format!("invalid env var name '{}'", k)));
                            }
                            let Some(val_s) = v.as_str() else {
                                return Err(("ARG_ERR".into(), format!("exec.run env['{}'] must be a string", k)));
                            };
                            if val_s.contains('\0') {
                                return Err(("ARG_ERR".into(), format!("exec.run env['{}'] contains NUL byte", k)));
                            }
                            env_pairs.push((k.to_string(), val_s.to_string()));
                        }
                    }
                }
                let mut cmd = Command::new(bin);
                cmd.args(&cmd_args).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
                if let Some(cwd) = args.get("cwd").and_then(|v| v.as_str()) { cmd.current_dir(cwd); }
                for (ek, ev) in &env_pairs {
                    cmd.env(ek, ev);
                }
                let mut child = match cmd.spawn() {
                    Ok(c) => c,
                    Err(e) => return Ok(Value::err_msg("exec_err", format!("{}: {}", bin, e))),
                };
                if let Some(ms) = timeout_ms {
                    use std::io::Read;
                    let mut out_pipe = child.stdout.take();
                    let mut err_pipe = child.stderr.take();
                    let (otx, orx) = std::sync::mpsc::channel();
                    let (etx, erx) = std::sync::mpsc::channel();
                    std::thread::spawn(move || {
                        let mut buf = Vec::new();
                        if let Some(mut s) = out_pipe.take() { let _ = s.read_to_end(&mut buf); }
                        let _ = otx.send(buf);
                    });
                    std::thread::spawn(move || {
                        let mut buf = Vec::new();
                        if let Some(mut s) = err_pipe.take() { let _ = s.read_to_end(&mut buf); }
                        let _ = etx.send(buf);
                    });
                    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(ms);
                    let status = loop {
                        match child.try_wait() {
                            Ok(Some(st)) => break st,
                            Ok(None) => {
                                if std::time::Instant::now() >= deadline {
                                    let _ = child.kill();
                                    let _ = child.wait();
                                    return Ok(Value::err_msg("exec_timeout", format!("'{}' exceeded {}ms timeout", bin, ms)));
                                }
                                std::thread::sleep(std::time::Duration::from_millis(10));
                            }
                            Err(e) => return Ok(Value::err_msg("exec_err", e.to_string())),
                        }
                    };
                    let stdout_bytes = orx.recv_timeout(std::time::Duration::from_millis(500)).unwrap_or_default();
                    let stderr_bytes = erx.recv_timeout(std::time::Duration::from_millis(500)).unwrap_or_default();
                    self.record_mutating_op("exec.run");
                    return Ok(Value::Ok(Box::new(Value::record(BTreeMap::from([
                        ("code".into(), Value::Int(status.code().unwrap_or(-1) as i64)),
                        ("stdout".into(), Value::from_string(String::from_utf8_lossy(&stdout_bytes).into_owned())),
                        ("stderr".into(), Value::from_string(String::from_utf8_lossy(&stderr_bytes).into_owned())),
                    ])))));
                }
                match child.wait_with_output() {
                    Ok(out) => {
                        self.record_mutating_op("exec.run");
                        Ok(Value::Ok(Box::new(Value::record(BTreeMap::from([
                            ("code".into(), Value::Int(out.status.code().unwrap_or(-1) as i64)),
                            ("stdout".into(), Value::from_string(String::from_utf8_lossy(&out.stdout).into_owned())),
                            ("stderr".into(), Value::from_string(String::from_utf8_lossy(&out.stderr).into_owned())),
                        ])))))
                    }
                    Err(e) => Ok(Value::err_msg("exec_err", format!("{}: {}", bin, e))),
                }
            }

            _ => Err(("CAP_UNKNOWN".into(), format!("unknown capability op '{}.{}'", pack, op))),
        }
    }

    fn invoke_op(
        &mut self,
        op_id: usize,
        pack: &str,
        op: &str,
        args: &[(&str, Value)],
    ) -> Result<Value, (String, String)> {
        if self.mode == RunMode::Run {
            match op_id {
                // txt.char_code
                28 => {
                    debug_assert_eq!((pack, op), ("txt", "char_code"));
                    let ch = if args.len() == 1 && args[0].0 == "ch" {
                        args[0].1.as_str().ok_or_else(|| ("ARG_ERR".into(), "missing or non-string argument 'ch'".into()))?
                    } else {
                        slice_req_str(args, "ch")?
                    };
                    return Ok(txt_char_code_impl(ch));
                }
                // txt.slice
                26 => {
                    debug_assert_eq!((pack, op), ("txt", "slice"));
                    if args.len() == 3
                        && args[0].0 == "text"
                        && args[1].0 == "start"
                        && args[2].0 == "end"
                    {
                        let start = args[1]
                            .1
                            .as_int()
                            .ok_or_else(|| ("ARG_ERR".into(), "txt.slice expects start: int".into()))?;
                        let end_opt = match &args[2].1 {
                            Value::None => None,
                            v => Some(
                                v.as_int()
                                    .ok_or_else(|| ("ARG_ERR".into(), "txt.slice expects end: int".into()))?,
                            ),
                        };
                        return self.txt_slice_val(&args[0].1, start, end_opt);
                    }
                    let text_v = slice_get(args, "text")
                        .ok_or_else(|| ("ARG_ERR".into(), "missing or non-string argument 'text'".into()))?;
                    let start = slice_get(args, "start")
                        .and_then(|v| v.as_int())
                        .ok_or_else(|| ("ARG_ERR".into(), "txt.slice expects start: int".into()))?;
                    let end_opt = match slice_get(args, "end") {
                        None | Some(Value::None) => None,
                        Some(v) => Some(
                            v.as_int()
                                .ok_or_else(|| ("ARG_ERR".into(), "txt.slice expects end: int".into()))?,
                        ),
                    };
                    return self.txt_slice_val(text_v, start, end_opt);
                }
                // txt.chars
                25 => {
                    debug_assert_eq!((pack, op), ("txt", "chars"));
                    let s = slice_req_str(args, "text")?;
                    return Ok(txt_chars_impl(s));
                }
                // txt.starts_with
                21 => {
                    debug_assert_eq!((pack, op), ("txt", "starts_with"));
                    return Ok(Value::Bool(slice_req_str(args, "text")?.starts_with(slice_req_str(args, "prefix")?)));
                }
                // txt.ends_with
                22 => {
                    debug_assert_eq!((pack, op), ("txt", "ends_with"));
                    return Ok(Value::Bool(slice_req_str(args, "text")?.ends_with(slice_req_str(args, "suffix")?)));
                }
                // txt.contains
                11 => {
                    debug_assert_eq!((pack, op), ("txt", "contains"));
                    return Ok(Value::Bool(slice_req_str(args, "text")?.contains(slice_req_str(args, "sub")?)));
                }
                // txt.index_of
                27 => {
                    debug_assert_eq!((pack, op), ("txt", "index_of"));
                    return Ok(txt_index_of_impl(slice_req_str(args, "text")?, slice_req_str(args, "sub")?));
                }
                // txt.trim
                16 => {
                    debug_assert_eq!((pack, op), ("txt", "trim"));
                    return Ok(Value::str(slice_req_str(args, "text")?.trim()));
                }
                // txt.lower
                17 => {
                    debug_assert_eq!((pack, op), ("txt", "lower"));
                    return Ok(Value::from_string(slice_req_str(args, "text")?.to_lowercase()));
                }
                // txt.upper
                18 => {
                    debug_assert_eq!((pack, op), ("txt", "upper"));
                    return Ok(Value::from_string(slice_req_str(args, "text")?.to_uppercase()));
                }
                // txt.replace
                13 => {
                    debug_assert_eq!((pack, op), ("txt", "replace"));
                    return Ok(Value::from_string(
                        slice_req_str(args, "text")?.replace(slice_req_str(args, "from")?, slice_req_str(args, "to")?),
                    ));
                }
                // txt.split
                14 => {
                    debug_assert_eq!((pack, op), ("txt", "split"));
                    return Ok(Value::list(
                        slice_req_str(args, "text")?.split(slice_req_str(args, "sep")?).map(Value::str).collect(),
                    ));
                }
                // txt.join
                15 => {
                    debug_assert_eq!((pack, op), ("txt", "join"));
                    let items = match slice_get(args, "items") {
                        Some(Value::List(xs)) => xs,
                        _ => return Err(("ARG_ERR".into(), "txt.join expects items: list<str>".into())),
                    };
                    return Ok(txt_join_impl(items, slice_req_str(args, "sep")?));
                }
                // txt.from_char_code
                29 => {
                    debug_assert_eq!((pack, op), ("txt", "from_char_code"));
                    let code = slice_get(args, "code")
                        .and_then(|v| v.as_int())
                        .ok_or_else(|| ("ARG_ERR".into(), "txt.from_char_code expects code: int".into()))?;
                    return Ok(txt_from_char_code_impl(code));
                }
                // data.to_json
                31 => {
                    debug_assert_eq!((pack, op), ("data", "to_json"));
                    let v = slice_get(args, "value")
                        .ok_or_else(|| ("ARG_ERR".into(), "missing 'value'".into()))?;
                    if contains_cont(v) {
                        return Err((
                            "EFF003".into(),
                            "effect continuation cannot cross isolation boundary or be serialized"
                                .into(),
                        ));
                    }
                    if contains_handle(v) {
                        return Err((
                            "ISO005".into(),
                            "opaque handle cannot be serialized or cross isolation boundary".into(),
                        ));
                    }
                    let pretty = slice_get(args, "pretty").and_then(|b| b.as_bool()).unwrap_or(false);
                    let s = if pretty { serde_json::to_string_pretty(v) } else { serde_json::to_string(v) };
                    return match s {
                        Ok(text) => Ok(Value::Ok(Box::new(Value::from_string(text)))),
                        Err(e) => Ok(Value::err_msg("json_ser_err", e.to_string())),
                    };
                }
                // data.from_json
                30 => {
                    debug_assert_eq!((pack, op), ("data", "from_json"));
                    return match serde_json::from_str::<JsonValue>(slice_req_str(args, "text")?) {
                        Ok(j) => Ok(Value::Ok(Box::new(Value::from_json(&j)))),
                        Err(e) => Ok(Value::err_msg("json_parse_err", e.to_string())),
                    };
                }
                // bytes.* (37..=52)
                37..=52 => {
                    debug_assert_eq!(pack, "bytes");
                    return invoke_bytes_slice(op, args);
                }
                // path.join
                54 => {
                    debug_assert_eq!((pack, op), ("path", "join"));
                    let joined = PathBuf::from(slice_req_str(args, "base")?).join(slice_req_str(args, "child")?);
                    return Ok(Value::from_path_string(joined.to_string_lossy().replace('\\', "/")));
                }
                // path.dir
                55 => {
                    debug_assert_eq!((pack, op), ("path", "dir"));
                    let parent = Path::new(slice_req_str(args, "path")?)
                        .parent()
                        .map(|par| par.to_string_lossy().replace('\\', "/"))
                        .unwrap_or_default();
                    return Ok(Value::from_path_string(parent));
                }
                _ => {}
            }
        }
        self.invoke_slice(pack, op, args)
    }

    fn invoke_slice(
        &mut self,
        pack: &str,
        op: &str,
        args: &[(&str, Value)],
    ) -> Result<Value, (String, String)> {
        if self.mode == RunMode::Run {
            match (pack, op) {
                ("txt", "char_code") => {
                    let ch = slice_req_str(args, "ch")?;
                    return Ok(txt_char_code_impl(ch));
                }
                ("txt", "slice") => {
                    let s = slice_req_str(args, "text")?;
                    let start = slice_get(args, "start")
                        .and_then(|v| v.as_int())
                        .ok_or_else(|| ("ARG_ERR".into(), "txt.slice expects start: int".into()))?;
                    let end_opt = match slice_get(args, "end") {
                        None | Some(Value::None) => None,
                        Some(v) => Some(
                            v.as_int()
                                .ok_or_else(|| ("ARG_ERR".into(), "txt.slice expects end: int".into()))?,
                        ),
                    };
                    return Ok(txt_slice_impl(s, start, end_opt));
                }
                ("txt", "index_of") => {
                    let s = slice_req_str(args, "text")?;
                    let sub = slice_req_str(args, "sub")?;
                    return Ok(txt_index_of_impl(s, sub));
                }
                ("txt", "chars") => {
                    let s = slice_req_str(args, "text")?;
                    return Ok(txt_chars_impl(s));
                }
                ("txt", "starts_with") => {
                    let t = slice_req_str(args, "text")?;
                    let p = slice_req_str(args, "prefix")?;
                    return Ok(Value::Bool(t.starts_with(p)));
                }
                ("txt", "ends_with") => {
                    let t = slice_req_str(args, "text")?;
                    let sfx = slice_req_str(args, "suffix")?;
                    return Ok(Value::Bool(t.ends_with(sfx)));
                }
                ("txt", "contains") => {
                    let t = slice_req_str(args, "text")?;
                    let sub = slice_req_str(args, "sub")?;
                    return Ok(Value::Bool(t.contains(sub)));
                }
                ("txt", "trim") => {
                    let t = slice_req_str(args, "text")?;
                    return Ok(Value::str(t.trim()));
                }
                ("txt", "lower") => {
                    let t = slice_req_str(args, "text")?;
                    return Ok(Value::from_string(t.to_lowercase()));
                }
                ("txt", "upper") => {
                    let t = slice_req_str(args, "text")?;
                    return Ok(Value::from_string(t.to_uppercase()));
                }
                ("txt", "replace") => {
                    let t = slice_req_str(args, "text")?;
                    let f = slice_req_str(args, "from")?;
                    let to = slice_req_str(args, "to")?;
                    return Ok(Value::from_string(t.replace(f, to)));
                }
                ("txt", "split") => {
                    let t = slice_req_str(args, "text")?;
                    let sep = slice_req_str(args, "sep")?;
                    return Ok(Value::list(t.split(sep).map(Value::str).collect()));
                }
                ("txt", "join") => {
                    let items = match slice_get(args, "items") {
                        Some(Value::List(xs)) => xs,
                        _ => return Err(("ARG_ERR".into(), "txt.join expects items: list<str>".into())),
                    };
                    let sep = slice_req_str(args, "sep")?;
                    return Ok(txt_join_impl(items, sep));
                }
                ("txt", "from_char_code") => {
                    let code = slice_get(args, "code")
                        .and_then(|v| v.as_int())
                        .ok_or_else(|| ("ARG_ERR".into(), "txt.from_char_code expects code: int".into()))?;
                    return Ok(txt_from_char_code_impl(code));
                }
                ("data", "to_json") => {
                    let v = slice_get(args, "value")
                        .ok_or_else(|| ("ARG_ERR".into(), "missing 'value'".into()))?;
                    if contains_cont(v) {
                        return Err((
                            "EFF003".into(),
                            "effect continuation cannot cross isolation boundary or be serialized"
                                .into(),
                        ));
                    }
                    if contains_handle(v) {
                        return Err((
                            "ISO005".into(),
                            "opaque handle cannot be serialized or cross isolation boundary".into(),
                        ));
                    }
                    let pretty = slice_get(args, "pretty")
                        .and_then(|b| b.as_bool())
                        .unwrap_or(false);
                    let s = if pretty {
                        serde_json::to_string_pretty(v)
                    } else {
                        serde_json::to_string(v)
                    };
                    return match s {
                        Ok(text) => Ok(Value::Ok(Box::new(Value::from_string(text)))),
                        Err(e) => Ok(Value::err_msg("json_ser_err", e.to_string())),
                    };
                }
                ("data", "from_json") => {
                    let t = slice_req_str(args, "text")?;
                    return match serde_json::from_str::<JsonValue>(t) {
                        Ok(j) => Ok(Value::Ok(Box::new(Value::from_json(&j)))),
                        Err(e) => Ok(Value::err_msg("json_parse_err", e.to_string())),
                    };
                }
                ("path", "join") => {
                    let base = slice_req_str(args, "base")?;
                    let child = slice_req_str(args, "child")?;
                    let joined = PathBuf::from(base).join(child);
                    return Ok(Value::from_path_string(joined.to_string_lossy().replace('\\', "/")));
                }
                ("path", "dir") => {
                    let p = slice_req_str(args, "path")?;
                    let parent = Path::new(p)
                        .parent()
                        .map(|par| par.to_string_lossy().replace('\\', "/"))
                        .unwrap_or_default();
                    return Ok(Value::from_path_string(parent));
                }
                ("bytes", _) => return invoke_bytes_slice(op, args),
                _ => {}
            }
        }
        let mut map = BTreeMap::new();
        for (k, v) in args {
            map.insert((*k).to_string(), v.clone());
        }
        self.invoke(pack, op, &map)
    }

    fn invoke_extern(
        &mut self,
        abi: &str,
        symbol: &str,
        cap: &str,
        args: &[(&str, Value)],
    ) -> Result<Value, (String, String)> {
        if self.mode == RunMode::TestMock {
            let fallback = format!("extern.{}", symbol);
            let first_str_arg = args.iter().find_map(|(_, v)| v.as_str()).unwrap_or("");
            let exact = format!("extern.{}:{}", symbol, first_str_arg);
            *self.ops_counts.entry(fallback.clone()).or_insert(0) += 1;
            let arg_map: BTreeMap<String, Value> = args
                .iter()
                .map(|(k, v)| ((*k).to_string(), v.clone()))
                .collect();
            self.captured_ops.push(serde_json::json!({
                "op": fallback,
                "abi": abi,
                "cap": cap,
                "args": Value::record(arg_map).compact_summary()
            }));
            if let Some(mock_val) = self.mocks.take(&exact, &fallback) {
                let is_hard_code = |c: &str| {
                    c.starts_with("VM")
                        || c.starts_with("DIV")
                        || c.starts_with("OVF")
                        || c.starts_with("ISO")
                        || c.starts_with("CAP")
                        || c.starts_with("EXT")
                        || c.starts_with("SELFHOST_")
                };
                if let Some(obj) = mock_val.as_object() {
                    if let Some(err_v) = obj.get("err") {
                        if let Some(err_obj) = err_v.as_object() {
                            if let Some(code) = err_obj.get("code").and_then(|c| c.as_str()) {
                                let detail = match err_obj.get("detail") {
                                    Some(d) => Some(decode_mock_handle_json(Value::from_json(d)).map_err(|e| {
                                        (
                                            "EXT004".into(),
                                            format!("invalid mock handle in extern '{}': {}", symbol, e),
                                        )
                                    })?),
                                    None => None,
                                };
                                if is_hard_code(code) {
                                    let msg = detail
                                        .as_ref()
                                        .and_then(|v| v.as_str().map(|s| s.to_string()))
                                        .or_else(|| detail.as_ref().map(|v| v.compact_summary().to_string()))
                                        .unwrap_or_else(|| format!("mock extern '{}' hard fault", symbol));
                                    return Err((code.to_string(), msg));
                                }
                                return Ok(Value::err(code, detail));
                            }
                        } else if let Some(code) = err_v.as_str() {
                            let detail = match obj.get("detail") {
                                Some(d) => Some(decode_mock_handle_json(Value::from_json(d)).map_err(|e| {
                                    (
                                        "EXT004".into(),
                                        format!("invalid mock handle in extern '{}': {}", symbol, e),
                                    )
                                })?),
                                None => None,
                            };
                            if is_hard_code(code) {
                                let msg = detail
                                    .as_ref()
                                    .and_then(|v| v.as_str().map(|s| s.to_string()))
                                    .or_else(|| detail.as_ref().map(|v| v.compact_summary().to_string()))
                                    .unwrap_or_else(|| format!("mock extern '{}' hard fault", symbol));
                                return Err((code.to_string(), msg));
                            }
                            return Ok(Value::err(code, detail));
                        }
                    }
                }
                return decode_mock_handle_json(Value::from_json(&mock_val)).map_err(|e| {
                    (
                        "EXT004".into(),
                        format!("invalid mock handle in extern '{}': {}", symbol, e),
                    )
                });
            }
        }
        Err((
            "EXT001".into(),
            format!(
                "extern symbol '{}' (abi: '{}', cap: '{}') requires native compilation ('dado build --native') or 'dado test --mock-cap'",
                symbol, abi, cap
            ),
        ))
    }
}

#[inline]
fn slice_get<'a>(args: &'a [(&str, Value)], k: &str) -> Option<&'a Value> {
    args.iter().rev().find(|(name, _)| *name == k).map(|(_, v)| v)
}

#[inline]
fn slice_req_str<'a>(args: &'a [(&str, Value)], k: &str) -> Result<&'a str, (String, String)> {
    match slice_get(args, k).and_then(|v| v.as_str()) {
        Some(s) => Ok(s),
        None => Err(("ARG_ERR".into(), format!("missing or non-string argument '{}'", k))),
    }
}

#[inline]
fn req_str_ref<'a>(args: &'a BTreeMap<String, Value>, k: &str) -> Result<&'a str, (String, String)> {
    match args.get(k).and_then(|v| v.as_str()) {
        Some(s) => Ok(s),
        None => Err(("ARG_ERR".into(), format!("missing or non-string argument '{}'", k))),
    }
}

#[inline]
fn req_bytes_ref<'a>(
    args: &'a BTreeMap<String, Value>,
    k: &str,
) -> Result<&'a BytesView, (String, String)> {
    match args.get(k).and_then(|v| v.as_bytes()) {
        Some(b) => Ok(b),
        None => Err(("ARG_ERR".into(), format!("missing or non-bytes argument '{}'", k))),
    }
}

#[inline]
fn slice_req_bytes<'a>(
    args: &'a [(&str, Value)],
    k: &str,
) -> Result<&'a BytesView, (String, String)> {
    match slice_get(args, k).and_then(|v| v.as_bytes()) {
        Some(b) => Ok(b),
        None => Err(("ARG_ERR".into(), format!("missing or non-bytes argument '{}'", k))),
    }
}

const MAX_BYTES_ALLOC: i64 = 268_435_456; // 256 MiB

fn bytes_alloc_impl(len: i64) -> Value {
    if len < 0 || len > MAX_BYTES_ALLOC {
        return Value::err_msg(
            "BYTES001",
            format!("bytes.alloc len {} out of range (0..={})", len, MAX_BYTES_ALLOC),
        );
    }
    Value::Ok(Box::new(Value::bytes(vec![0u8; len as usize])))
}

fn bytes_to_str_impl(data: &BytesView) -> Value {
    match std::str::from_utf8(data.as_slice()) {
        Ok(s) => Value::Ok(Box::new(Value::str(s))),
        Err(e) => Value::err_msg("BYTES002", format!("invalid UTF-8: {}", e)),
    }
}

fn bytes_from_list_impl(items: &[Value]) -> Value {
    let mut out = Vec::with_capacity(items.len());
    for (idx, item) in items.iter().enumerate() {
        match item {
            Value::Int(n) if (0..=255).contains(n) => out.push(*n as u8),
            Value::Int(n) => {
                return Value::err_msg(
                    "BYTES001",
                    format!("bytes.from_list element at index {} value {} out of range 0..=255", idx, n),
                );
            }
            other => {
                return Value::err_msg(
                    "BYTES001",
                    format!(
                        "bytes.from_list element at index {} expects int in 0..=255, got {}",
                        idx,
                        other.type_name()
                    ),
                );
            }
        }
    }
    Value::Ok(Box::new(Value::bytes(out)))
}

fn bytes_to_list_impl(data: &BytesView) -> Value {
    Value::list(data.as_slice().iter().map(|&b| Value::Int(b as i64)).collect())
}

fn bytes_from_hex_impl(text: &str) -> Value {
    let raw = text.as_bytes();
    if raw.len() % 2 != 0 {
        return Value::err_msg(
            "BYTES003",
            format!("invalid hex string length {} (must be even)", raw.len()),
        );
    }
    #[inline]
    fn hex_nibble(b: u8) -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        }
    }
    let mut out = Vec::with_capacity(raw.len() / 2);
    let mut i = 0usize;
    while i < raw.len() {
        let Some(hi) = hex_nibble(raw[i]) else {
            return Value::err_msg("BYTES003", format!("invalid hex character at offset {}", i));
        };
        let Some(lo) = hex_nibble(raw[i + 1]) else {
            return Value::err_msg("BYTES003", format!("invalid hex character at offset {}", i + 1));
        };
        out.push((hi << 4) | lo);
        i += 2;
    }
    Value::Ok(Box::new(Value::bytes(out)))
}

fn bytes_to_hex_impl(data: &BytesView) -> Value {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let sl = data.as_slice();
    let mut out = Vec::with_capacity(sl.len() * 2);
    for &b in sl {
        out.push(HEX[(b >> 4) as usize]);
        out.push(HEX[(b & 0x0f) as usize]);
    }
    // SAFETY: all bytes are ASCII hex digits.
    Value::from_string(unsafe { String::from_utf8_unchecked(out) })
}

fn bytes_from_base64_impl(text: &str) -> Value {
    match base64_decode(text) {
        Ok(v) => Value::Ok(Box::new(Value::bytes(v))),
        Err(msg) => Value::err_msg("BYTES004", msg),
    }
}

fn bytes_concat_impl(items: &[Value]) -> Result<Value, (String, String)> {
    let mut total: usize = 0;
    for (idx, item) in items.iter().enumerate() {
        match item {
            Value::Bytes(b) => {
                total = total
                    .checked_add(b.len())
                    .ok_or_else(|| ("VM002".into(), "bytes.concat total length overflow".into()))?;
            }
            other => {
                return Err((
                    "VM002".into(),
                    format!(
                        "bytes.concat expects list<bytes>, got {} at index {}",
                        other.type_name(),
                        idx
                    ),
                ));
            }
        }
    }
    let mut out = Vec::with_capacity(total);
    for item in items {
        if let Value::Bytes(b) = item {
            out.extend_from_slice(b.as_slice());
        }
    }
    Ok(Value::bytes(out))
}

fn bytes_index_of_impl(data: &BytesView, sub: &BytesView) -> Value {
    let haystack = data.as_slice();
    let needle = sub.as_slice();
    if needle.is_empty() {
        return Value::Int(0);
    }
    if needle.len() > haystack.len() {
        return Value::Int(-1);
    }
    match haystack.windows(needle.len()).position(|w| w == needle) {
        Some(idx) => Value::Int(idx as i64),
        None => Value::Int(-1),
    }
}

fn bytes_read_int_impl(
    data: &BytesView,
    offset: i64,
    width: i64,
    signed: bool,
    endian: &str,
) -> Value {
    let is_le = match endian {
        "le" => true,
        "be" => false,
        _ => {
            return Value::err_msg(
                "BYTES005",
                format!("bytes.read_int invalid endian '{}' (expected 'le' or 'be')", endian),
            );
        }
    };
    if !matches!(width, 1 | 2 | 4 | 8) {
        return Value::err_msg(
            "BYTES005",
            format!("bytes.read_int invalid width {} (expected 1, 2, 4, or 8)", width),
        );
    }
    let off128 = offset as i128;
    let w128 = width as i128;
    let len128 = data.len() as i128;
    if off128 < 0 || off128 + w128 > len128 {
        return Value::err_msg(
            "BYTES005",
            format!(
                "bytes.read_int out of bounds: offset={}, width={}, len={}",
                offset,
                width,
                data.len()
            ),
        );
    }
    let off = offset as usize;
    let sl = &data.as_slice()[off..off + (width as usize)];
    let val: i64 = match width {
        1 => {
            if signed {
                (sl[0] as i8) as i64
            } else {
                sl[0] as i64
            }
        }
        2 => {
            let arr = [sl[0], sl[1]];
            if is_le {
                if signed { i16::from_le_bytes(arr) as i64 } else { u16::from_le_bytes(arr) as i64 }
            } else if signed {
                i16::from_be_bytes(arr) as i64
            } else {
                u16::from_be_bytes(arr) as i64
            }
        }
        4 => {
            let arr = [sl[0], sl[1], sl[2], sl[3]];
            if is_le {
                if signed { i32::from_le_bytes(arr) as i64 } else { u32::from_le_bytes(arr) as i64 }
            } else if signed {
                i32::from_be_bytes(arr) as i64
            } else {
                u32::from_be_bytes(arr) as i64
            }
        }
        8 => {
            let arr = [sl[0], sl[1], sl[2], sl[3], sl[4], sl[5], sl[6], sl[7]];
            if is_le {
                i64::from_le_bytes(arr)
            } else {
                i64::from_be_bytes(arr)
            }
        }
        _ => unreachable!(),
    };
    Value::Ok(Box::new(Value::Int(val)))
}

fn bytes_from_int_impl(value: i64, width: i64, endian: &str) -> Value {
    let is_le = match endian {
        "le" => true,
        "be" => false,
        _ => {
            return Value::err_msg(
                "BYTES005",
                format!("bytes.from_int invalid endian '{}' (expected 'le' or 'be')", endian),
            );
        }
    };
    let out = match width {
        1 => vec![value as u8],
        2 => {
            if is_le {
                (value as u16).to_le_bytes().to_vec()
            } else {
                (value as u16).to_be_bytes().to_vec()
            }
        }
        4 => {
            if is_le {
                (value as u32).to_le_bytes().to_vec()
            } else {
                (value as u32).to_be_bytes().to_vec()
            }
        }
        8 => {
            if is_le {
                (value as u64).to_le_bytes().to_vec()
            } else {
                (value as u64).to_be_bytes().to_vec()
            }
        }
        _ => {
            return Value::err_msg(
                "BYTES005",
                format!("bytes.from_int invalid width {} (expected 1, 2, 4, or 8)", width),
            );
        }
    };
    Value::Ok(Box::new(Value::bytes(out)))
}

fn invoke_bytes_map(op: &str, args: &BTreeMap<String, Value>) -> Result<Value, (String, String)> {
    match op {
        "empty" => Ok(Value::bytes(Vec::new())),
        "alloc" => {
            let len = args
                .get("len")
                .and_then(|v| v.as_int())
                .ok_or_else(|| ("ARG_ERR".into(), "bytes.alloc expects len: int".into()))?;
            Ok(bytes_alloc_impl(len))
        }
        "from_str" => Ok(Value::bytes(req_str_ref(args, "text")?.as_bytes().to_vec())),
        "to_str" => Ok(bytes_to_str_impl(req_bytes_ref(args, "data")?)),
        "from_list" => {
            let items = match args.get("items") {
                Some(Value::List(xs)) => xs,
                _ => return Err(("ARG_ERR".into(), "bytes.from_list expects items: list<int>".into())),
            };
            Ok(bytes_from_list_impl(items))
        }
        "to_list" => Ok(bytes_to_list_impl(req_bytes_ref(args, "data")?)),
        "from_hex" => Ok(bytes_from_hex_impl(req_str_ref(args, "text")?)),
        "to_hex" => Ok(bytes_to_hex_impl(req_bytes_ref(args, "data")?)),
        "from_base64" => Ok(bytes_from_base64_impl(req_str_ref(args, "text")?)),
        "to_base64" => Ok(Value::from_string(base64_encode(
            req_bytes_ref(args, "data")?.as_slice(),
        ))),
        "slice" => {
            let data = req_bytes_ref(args, "data")?;
            let start = args
                .get("start")
                .and_then(|v| v.as_int())
                .ok_or_else(|| ("ARG_ERR".into(), "bytes.slice expects start: int".into()))?;
            let end_opt = match args.get("end") {
                None | Some(Value::None) => None,
                Some(v) => Some(
                    v.as_int()
                        .ok_or_else(|| ("ARG_ERR".into(), "bytes.slice expects end: int".into()))?,
                ),
            };
            Ok(Value::bytes_view(data.slice_i64(Some(start), end_opt)))
        }
        "concat" => {
            let items = match args.get("items") {
                Some(Value::List(xs)) => xs,
                _ => return Err(("VM002".into(), "bytes.concat expects items: list<bytes>".into())),
            };
            bytes_concat_impl(items)
        }
        "index_of" => {
            let data = req_bytes_ref(args, "data")?;
            let sub = req_bytes_ref(args, "sub")?;
            Ok(bytes_index_of_impl(data, sub))
        }
        "hash" => {
            let data = req_bytes_ref(args, "data")?;
            Ok(Value::from_string(
                blake3::hash(data.as_slice()).to_hex().to_string(),
            ))
        }
        "read_int" => {
            let data = req_bytes_ref(args, "data")?;
            let offset = args
                .get("offset")
                .and_then(|v| v.as_int())
                .ok_or_else(|| ("ARG_ERR".into(), "bytes.read_int expects offset: int".into()))?;
            let width = args
                .get("width")
                .and_then(|v| v.as_int())
                .ok_or_else(|| ("ARG_ERR".into(), "bytes.read_int expects width: int".into()))?;
            let signed = match args.get("signed") {
                None | Some(Value::None) => false,
                Some(v) => v
                    .as_bool()
                    .ok_or_else(|| ("ARG_ERR".into(), "bytes.read_int expects signed: bool".into()))?,
            };
            let endian = match args.get("endian") {
                None | Some(Value::None) => "le",
                Some(v) => v
                    .as_str()
                    .ok_or_else(|| ("ARG_ERR".into(), "bytes.read_int expects endian: str".into()))?,
            };
            Ok(bytes_read_int_impl(data, offset, width, signed, endian))
        }
        "from_int" => {
            let value = args
                .get("value")
                .and_then(|v| v.as_int())
                .ok_or_else(|| ("ARG_ERR".into(), "bytes.from_int expects value: int".into()))?;
            let width = args
                .get("width")
                .and_then(|v| v.as_int())
                .ok_or_else(|| ("ARG_ERR".into(), "bytes.from_int expects width: int".into()))?;
            let endian = match args.get("endian") {
                None | Some(Value::None) => "le",
                Some(v) => v
                    .as_str()
                    .ok_or_else(|| ("ARG_ERR".into(), "bytes.from_int expects endian: str".into()))?,
            };
            Ok(bytes_from_int_impl(value, width, endian))
        }
        _ => Err(("CAP_UNKNOWN".into(), format!("unknown capability op 'bytes.{}'", op))),
    }
}

fn invoke_bytes_slice(op: &str, args: &[(&str, Value)]) -> Result<Value, (String, String)> {
    match op {
        "empty" => Ok(Value::bytes(Vec::new())),
        "alloc" => {
            let len = slice_get(args, "len")
                .and_then(|v| v.as_int())
                .ok_or_else(|| ("ARG_ERR".into(), "bytes.alloc expects len: int".into()))?;
            Ok(bytes_alloc_impl(len))
        }
        "from_str" => Ok(Value::bytes(slice_req_str(args, "text")?.as_bytes().to_vec())),
        "to_str" => Ok(bytes_to_str_impl(slice_req_bytes(args, "data")?)),
        "from_list" => {
            let items = match slice_get(args, "items") {
                Some(Value::List(xs)) => xs,
                _ => return Err(("ARG_ERR".into(), "bytes.from_list expects items: list<int>".into())),
            };
            Ok(bytes_from_list_impl(items))
        }
        "to_list" => Ok(bytes_to_list_impl(slice_req_bytes(args, "data")?)),
        "from_hex" => Ok(bytes_from_hex_impl(slice_req_str(args, "text")?)),
        "to_hex" => Ok(bytes_to_hex_impl(slice_req_bytes(args, "data")?)),
        "from_base64" => Ok(bytes_from_base64_impl(slice_req_str(args, "text")?)),
        "to_base64" => Ok(Value::from_string(base64_encode(
            slice_req_bytes(args, "data")?.as_slice(),
        ))),
        "slice" => {
            let data = slice_req_bytes(args, "data")?;
            let start = slice_get(args, "start")
                .and_then(|v| v.as_int())
                .ok_or_else(|| ("ARG_ERR".into(), "bytes.slice expects start: int".into()))?;
            let end_opt = match slice_get(args, "end") {
                None | Some(Value::None) => None,
                Some(v) => Some(
                    v.as_int()
                        .ok_or_else(|| ("ARG_ERR".into(), "bytes.slice expects end: int".into()))?,
                ),
            };
            Ok(Value::bytes_view(data.slice_i64(Some(start), end_opt)))
        }
        "concat" => {
            let items = match slice_get(args, "items") {
                Some(Value::List(xs)) => xs,
                _ => return Err(("VM002".into(), "bytes.concat expects items: list<bytes>".into())),
            };
            bytes_concat_impl(items)
        }
        "index_of" => {
            let data = slice_req_bytes(args, "data")?;
            let sub = slice_req_bytes(args, "sub")?;
            Ok(bytes_index_of_impl(data, sub))
        }
        "hash" => {
            let data = slice_req_bytes(args, "data")?;
            Ok(Value::from_string(
                blake3::hash(data.as_slice()).to_hex().to_string(),
            ))
        }
        "read_int" => {
            let data = slice_req_bytes(args, "data")?;
            let offset = slice_get(args, "offset")
                .and_then(|v| v.as_int())
                .ok_or_else(|| ("ARG_ERR".into(), "bytes.read_int expects offset: int".into()))?;
            let width = slice_get(args, "width")
                .and_then(|v| v.as_int())
                .ok_or_else(|| ("ARG_ERR".into(), "bytes.read_int expects width: int".into()))?;
            let signed = match slice_get(args, "signed") {
                None | Some(Value::None) => false,
                Some(v) => v
                    .as_bool()
                    .ok_or_else(|| ("ARG_ERR".into(), "bytes.read_int expects signed: bool".into()))?,
            };
            let endian = match slice_get(args, "endian") {
                None | Some(Value::None) => "le",
                Some(v) => v
                    .as_str()
                    .ok_or_else(|| ("ARG_ERR".into(), "bytes.read_int expects endian: str".into()))?,
            };
            Ok(bytes_read_int_impl(data, offset, width, signed, endian))
        }
        "from_int" => {
            let value = slice_get(args, "value")
                .and_then(|v| v.as_int())
                .ok_or_else(|| ("ARG_ERR".into(), "bytes.from_int expects value: int".into()))?;
            let width = slice_get(args, "width")
                .and_then(|v| v.as_int())
                .ok_or_else(|| ("ARG_ERR".into(), "bytes.from_int expects width: int".into()))?;
            let endian = match slice_get(args, "endian") {
                None | Some(Value::None) => "le",
                Some(v) => v
                    .as_str()
                    .ok_or_else(|| ("ARG_ERR".into(), "bytes.from_int expects endian: str".into()))?,
            };
            Ok(bytes_from_int_impl(value, width, endian))
        }
        _ => Err(("CAP_UNKNOWN".into(), format!("unknown capability op 'bytes.{}'", op))),
    }
}

#[inline]
fn txt_char_code_impl(ch: &str) -> Value {
    let bytes = ch.as_bytes();
    if bytes.is_empty() {
        return Value::Int(-1);
    }
    if bytes[0] < 128 {
        return Value::Int(bytes[0] as i64);
    }
    Value::Int(ch.chars().next().map(|c| c as u32 as i64).unwrap_or(-1))
}

#[inline]
fn txt_from_char_code_impl(code: i64) -> Value {
    if code < 0 || code > u32::MAX as i64 {
        return Value::err_msg("char_code_err", format!("invalid unicode codepoint {}", code));
    }
    if code < 128 {
        return Value::Ok(Box::new(Value::ascii_char(code as u8)));
    }
    match char::from_u32(code as u32) {
        Some(c) => {
            let mut buf = [0u8; 4];
            Value::Ok(Box::new(Value::str(c.encode_utf8(&mut buf))))
        }
        None => Value::err_msg("char_code_err", format!("invalid unicode scalar {}", code)),
    }
}

#[inline]
fn txt_chars_impl(s: &str) -> Value {
    if s.is_ascii() {
        let mut out = Vec::with_capacity(s.len());
        for &b in s.as_bytes() {
            out.push(Value::ascii_char(b));
        }
        Value::list(out)
    } else {
        let mut out = Vec::with_capacity(s.len());
        let mut buf = [0u8; 4];
        for c in s.chars() {
            if c.is_ascii() {
                out.push(Value::ascii_char(c as u8));
            } else {
                out.push(Value::str(c.encode_utf8(&mut buf)));
            }
        }
        Value::list(out)
    }
}

#[inline]
fn txt_slice_impl(s: &str, start: i64, end_opt: Option<i64>) -> Value {
    let s_clamped = start.max(0) as usize;
    if s_clamped >= s.len() {
        return Value::str("");
    }
    let e_raw = match end_opt {
        None => s.len(),
        Some(e) => {
            if e <= start.max(0) {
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

#[inline]
fn txt_index_of_impl(s: &str, sub: &str) -> Value {
    match s.find(sub) {
        Some(byte_idx) => {
            let char_idx = if s.as_bytes()[..byte_idx].is_ascii() {
                byte_idx
            } else {
                s[..byte_idx].chars().count()
            };
            Value::Int(char_idx as i64)
        }
        None => Value::Int(-1),
    }
}

fn txt_join_impl(items: &[Value], sep: &str) -> Value {
    let mut out = String::new();
    for (i, v) in items.iter().enumerate() {
        if i > 0 {
            out.push_str(sep);
        }
        if let Some(s) = v.as_str() {
            out.push_str(s);
        } else {
            out.push_str(&v.to_json().to_string());
        }
    }
    Value::from_string(out)
}

fn parse_rfc4180_csv(input: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut cell = String::new();
    let mut chars = input.chars().peekable();
    let mut in_quotes = false;
    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    cell.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                cell.push(c);
            }
        } else {
            match c {
                '"' if cell.is_empty() => in_quotes = true,
                ',' => { row.push(cell.trim().to_string()); cell.clear(); }
                '\r' => {
                    if chars.peek() == Some(&'\n') { chars.next(); }
                    row.push(cell.trim().to_string()); cell.clear();
                    if !row.iter().all(|s| s.is_empty()) { rows.push(std::mem::take(&mut row)); } else { row.clear(); }
                }
                '\n' => {
                    row.push(cell.trim().to_string()); cell.clear();
                    if !row.iter().all(|s| s.is_empty()) { rows.push(std::mem::take(&mut row)); } else { row.clear(); }
                }
                other => cell.push(other),
            }
        }
    }
    if !cell.is_empty() || !row.is_empty() {
        row.push(cell.trim().to_string());
        rows.push(row);
    }
    rows
}

fn escape_csv_cell(s: &str) -> String {
    if s.contains(',') || s.contains('"') || s.contains('\n') || s.contains('\r') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

fn format_rfc3339_utc(unix_secs: i64) -> String {
    let days = unix_secs.div_euclid(86_400);
    let rem = unix_secs.rem_euclid(86_400);
    let hour = rem / 3600;
    let min = (rem % 3600) / 60;
    let sec = rem % 60;

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z", year, m, d, hour, min, sec)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::cli_synth::{EntrySignature, parse_tool_args, synthesize_schema};
    use dado_lang::ast::{FieldSpec, TypeExpr};
    use dado_lang::diag::Span;

    fn unwrap_ok(v: Value) -> Value {
        match v {
            Value::Ok(inner) => *inner,
            other => panic!("expected Value::Ok, got {:?}", other),
        }
    }

    fn err_code(v: Value) -> String {
        match v {
            Value::Err(e) => e.code,
            other => panic!("expected Value::Err, got {:?}", other),
        }
    }

    #[test]
    fn test_builtin_packs_ops_and_op_id_alignment() {
        let reg = RuntimeRegistry::new();
        assert_eq!(reg.packs().len(), 8);
        assert!(reg.packs().iter().any(|p| p == "bytes"));
        assert_eq!(reg.ops().len(), 64);

        let mut host = RuntimeHost::new(RunMode::Run, MockStore::default());
        // Verify fast-path op_ids dispatch accurately (hits every debug_assert_eq! in invoke_op)
        let checks: &[(&str, &str, Vec<(&str, Value)>)] = &[
            ("txt", "contains", vec![("text", Value::str("abc")), ("sub", Value::str("b"))]),
            ("txt", "replace", vec![("text", Value::str("abc")), ("from", Value::str("b")), ("to", Value::str("x"))]),
            ("txt", "split", vec![("text", Value::str("a,b")), ("sep", Value::str(","))]),
            ("txt", "join", vec![("items", Value::list(vec![Value::str("a")])), ("sep", Value::str(","))]),
            ("txt", "trim", vec![("text", Value::str(" a "))]),
            ("txt", "lower", vec![("text", Value::str("A"))]),
            ("txt", "upper", vec![("text", Value::str("a"))]),
            ("txt", "starts_with", vec![("text", Value::str("ab")), ("prefix", Value::str("a"))]),
            ("txt", "ends_with", vec![("text", Value::str("ab")), ("suffix", Value::str("b"))]),
            ("txt", "chars", vec![("text", Value::str("ab"))]),
            ("txt", "slice", vec![("text", Value::str("abc")), ("start", Value::Int(1)), ("end", Value::Int(2))]),
            ("txt", "index_of", vec![("text", Value::str("abc")), ("sub", Value::str("b"))]),
            ("txt", "char_code", vec![("ch", Value::str("A"))]),
            ("txt", "from_char_code", vec![("code", Value::Int(65))]),
            ("data", "from_json", vec![("text", Value::str("1"))]),
            ("data", "to_json", vec![("value", Value::Int(1))]),
            ("bytes", "empty", vec![]),
            ("path", "join", vec![("base", Value::path("a")), ("child", Value::str("b"))]),
            ("path", "dir", vec![("path", Value::path("a/b"))]),
        ];
        for (pack, op, args) in checks {
            let (id, _) = reg.lookup_op_id(pack, op).expect("missing builtin op");
            host.invoke_op(id, pack, op, args).expect("invoke_op failed");
        }
    }

    #[test]
    fn test_bytes_pack_all_16_ops() {
        let mut host = RuntimeHost::new(RunMode::Run, MockStore::default());

        // 1. empty
        let emp = host.invoke_slice("bytes", "empty", &[]).unwrap();
        assert_eq!(emp.as_bytes().unwrap().as_slice(), &[] as &[u8]);

        // 2. alloc + BYTES001 bounds
        let z4 = unwrap_ok(host.invoke_slice("bytes", "alloc", &[("len", Value::Int(4))]).unwrap());
        assert_eq!(z4.as_bytes().unwrap().as_slice(), &[0, 0, 0, 0]);
        assert_eq!(err_code(host.invoke_slice("bytes", "alloc", &[("len", Value::Int(-1))]).unwrap()), "BYTES001");
        assert_eq!(err_code(host.invoke_slice("bytes", "alloc", &[("len", Value::Int(268_435_457))]).unwrap()), "BYTES001");

        // 3 & 4. from_str / to_str + BYTES002
        let hello = host.invoke_slice("bytes", "from_str", &[("text", Value::str("hello 世界"))]).unwrap();
        let s = unwrap_ok(host.invoke_slice("bytes", "to_str", &[("data", hello.clone())]).unwrap());
        assert_eq!(s, Value::str("hello 世界"));
        assert_eq!(
            err_code(host.invoke_slice("bytes", "to_str", &[("data", Value::bytes(vec![0xff, 0xfe]))]).unwrap()),
            "BYTES002"
        );

        // 5 & 6. from_list / to_list + BYTES001
        let fl = unwrap_ok(
            host.invoke_slice(
                "bytes",
                "from_list",
                &[("items", Value::list(vec![Value::Int(0), Value::Int(127), Value::Int(255)]))],
            )
            .unwrap(),
        );
        assert_eq!(fl.as_bytes().unwrap().as_slice(), &[0, 127, 255]);
        let tl = host.invoke_slice("bytes", "to_list", &[("data", fl.clone())]).unwrap();
        assert_eq!(tl, Value::list(vec![Value::Int(0), Value::Int(127), Value::Int(255)]));
        assert_eq!(
            err_code(host.invoke_slice("bytes", "from_list", &[("items", Value::list(vec![Value::Int(256)]))]).unwrap()),
            "BYTES001"
        );
        assert_eq!(
            err_code(host.invoke_slice("bytes", "from_list", &[("items", Value::list(vec![Value::Int(-1)]))]).unwrap()),
            "BYTES001"
        );

        // 7 & 8. from_hex / to_hex + BYTES003
        let hx = unwrap_ok(host.invoke_slice("bytes", "from_hex", &[("text", Value::str("DeAdBeEf"))]).unwrap());
        assert_eq!(hx.as_bytes().unwrap().as_slice(), &[0xde, 0xad, 0xbe, 0xef]);
        assert_eq!(host.invoke_slice("bytes", "to_hex", &[("data", hx.clone())]).unwrap(), Value::str("deadbeef"));
        assert_eq!(err_code(host.invoke_slice("bytes", "from_hex", &[("text", Value::str("abc"))]).unwrap()), "BYTES003");
        assert_eq!(err_code(host.invoke_slice("bytes", "from_hex", &[("text", Value::str("zz"))]).unwrap()), "BYTES003");

        // 9 & 10. from_base64 / to_base64 + BYTES004
        let b64 = host.invoke_slice("bytes", "to_base64", &[("data", hx.clone())]).unwrap();
        assert_eq!(b64, Value::str("3q2+7w=="));
        let dec = unwrap_ok(host.invoke_slice("bytes", "from_base64", &[("text", b64)]).unwrap());
        assert_eq!(dec, hx);
        assert_eq!(err_code(host.invoke_slice("bytes", "from_base64", &[("text", Value::str("AB=="))]).unwrap()), "BYTES004");

        // 11. slice (zero-copy Rc::ptr_eq!)
        let sl = host
            .invoke_slice(
                "bytes",
                "slice",
                &[("data", hx.clone()), ("start", Value::Int(1)), ("end", Value::Int(3))],
            )
            .unwrap();
        assert_eq!(sl.as_bytes().unwrap().as_slice(), &[0xad, 0xbe]);
        assert!(Rc::ptr_eq(&sl.as_bytes().unwrap().buf, &hx.as_bytes().unwrap().buf));

        // 12. concat + VM002 on non-bytes
        let cat = host
            .invoke_slice(
                "bytes",
                "concat",
                &[("items", Value::list(vec![Value::bytes(vec![1, 2]), Value::bytes(vec![3, 4])]))],
            )
            .unwrap();
        assert_eq!(cat.as_bytes().unwrap().as_slice(), &[1, 2, 3, 4]);
        let bad_cat = host
            .invoke_slice("bytes", "concat", &[("items", Value::list(vec![Value::Int(1)]))])
            .unwrap_err();
        assert_eq!(bad_cat.0, "VM002");

        // 13. index_of
        assert_eq!(
            host.invoke_slice("bytes", "index_of", &[("data", hx.clone()), ("sub", Value::bytes(vec![0xad, 0xbe]))]).unwrap(),
            Value::Int(1)
        );
        assert_eq!(
            host.invoke_slice("bytes", "index_of", &[("data", hx.clone()), ("sub", Value::bytes(vec![]))]).unwrap(),
            Value::Int(0)
        );
        assert_eq!(
            host.invoke_slice("bytes", "index_of", &[("data", hx.clone()), ("sub", Value::bytes(vec![0x99]))]).unwrap(),
            Value::Int(-1)
        );

        // 14. hash
        let h = host.invoke_slice("bytes", "hash", &[("data", hx.clone())]).unwrap();
        assert_eq!(h, Value::from_string(blake3::hash(&[0xde, 0xad, 0xbe, 0xef]).to_hex().to_string()));

        // 15 & 16. from_int / read_int + BYTES005 + overflow guard
        let b2_le = unwrap_ok(host.invoke_slice("bytes", "from_int", &[("value", Value::Int(-2)), ("width", Value::Int(2))]).unwrap());
        assert_eq!(b2_le.as_bytes().unwrap().as_slice(), &[0xfe, 0xff]);
        let u16_v = unwrap_ok(host.invoke_slice("bytes", "read_int", &[("data", b2_le.clone()), ("offset", Value::Int(0)), ("width", Value::Int(2))]).unwrap());
        assert_eq!(u16_v, Value::Int(65534));
        let i16_v = unwrap_ok(host.invoke_slice("bytes", "read_int", &[("data", b2_le), ("offset", Value::Int(0)), ("width", Value::Int(2)), ("signed", Value::Bool(true))]).unwrap());
        assert_eq!(i16_v, Value::Int(-2));

        let b4_be = unwrap_ok(host.invoke_slice("bytes", "from_int", &[("value", Value::Int(0x01020304)), ("width", Value::Int(4)), ("endian", Value::str("be"))]).unwrap());
        assert_eq!(b4_be.as_bytes().unwrap().as_slice(), &[1, 2, 3, 4]);
        let r4_be = unwrap_ok(host.invoke_slice("bytes", "read_int", &[("data", b4_be.clone()), ("offset", Value::Int(0)), ("width", Value::Int(4)), ("endian", Value::str("be"))]).unwrap());
        assert_eq!(r4_be, Value::Int(0x01020304));

        let b8_be = unwrap_ok(host.invoke_slice("bytes", "from_int", &[("value", Value::Int(i64::MIN)), ("width", Value::Int(8)), ("endian", Value::str("be"))]).unwrap());
        let r8_be = unwrap_ok(host.invoke_slice("bytes", "read_int", &[("data", b8_be), ("offset", Value::Int(0)), ("width", Value::Int(8)), ("endian", Value::str("be"))]).unwrap());
        assert_eq!(r8_be, Value::Int(i64::MIN));

        // Overflow-safe bounds check (`i64::MAX + 4` must not wrap!)
        assert_eq!(
            err_code(host.invoke_slice("bytes", "read_int", &[("data", b4_be.clone()), ("offset", Value::Int(i64::MAX)), ("width", Value::Int(4))]).unwrap()),
            "BYTES005"
        );
        assert_eq!(
            err_code(host.invoke_slice("bytes", "read_int", &[("data", b4_be.clone()), ("offset", Value::Int(-1)), ("width", Value::Int(1))]).unwrap()),
            "BYTES005"
        );
        assert_eq!(
            err_code(host.invoke_slice("bytes", "read_int", &[("data", b4_be.clone()), ("offset", Value::Int(0)), ("width", Value::Int(3))]).unwrap()),
            "BYTES005"
        );
        assert_eq!(
            err_code(host.invoke_slice("bytes", "read_int", &[("data", b4_be), ("offset", Value::Int(0)), ("width", Value::Int(2)), ("endian", Value::str("me"))]).unwrap()),
            "BYTES005"
        );
        assert_eq!(
            err_code(host.invoke_slice("bytes", "from_int", &[("value", Value::Int(1)), ("width", Value::Int(3))]).unwrap()),
            "BYTES005"
        );
    }

    #[test]
    fn test_fs_read_bytes_write_bytes_and_cli_schema() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("sub").join("bin.dat");
        let file_s = file.to_string_lossy().to_string();
        let raw = vec![0x00, 0x80, 0xfe, 0xff, 0x41, 0x0a];

        let mut host = RuntimeHost::new(RunMode::Run, MockStore::default());
        let wr = unwrap_ok(
            host.invoke(
                "fs",
                "write_bytes",
                &BTreeMap::from([
                    ("path".into(), Value::path(&file_s)),
                    ("data".into(), Value::bytes(raw.clone())),
                ]),
            )
            .unwrap(),
        );
        let Value::Record(rec) = wr else { panic!("expected record") };
        assert_eq!(rec.get("bytes").unwrap(), &Value::Int(raw.len() as i64));
        assert_eq!(rec.get("path").unwrap(), &Value::path(&file_s));
        assert_eq!(host.committed_ops(), 1);

        let rd = unwrap_ok(
            host.invoke("fs", "read_bytes", &BTreeMap::from([("path".into(), Value::path(&file_s))]))
                .unwrap(),
        );
        assert_eq!(rd.as_bytes().unwrap().as_slice(), raw.as_slice());

        let missing = host
            .invoke(
                "fs",
                "read_bytes",
                &BTreeMap::from([("path".into(), Value::path(tmp.path().join("nope.bin").to_string_lossy()))]),
            )
            .unwrap();
        assert_eq!(err_code(missing), "fs_read_err");

        // CLI schema + coercion for TypeExpr::Bytes
        let sig = EntrySignature {
            name: "bin_tool".into(),
            kind: "cell".into(),
            inputs: vec![FieldSpec {
                name: "payload".into(),
                ty: TypeExpr::Bytes,
                default: None,
                span: Span::default(),
            }],
            outputs: vec![FieldSpec {
                name: "out".into(),
                ty: TypeExpr::Bytes,
                default: None,
                span: Span::default(),
            }],
        };
        let schema = synthesize_schema(&sig, &BTreeMap::new());
        assert_eq!(
            schema["input"]["properties"]["payload"],
            serde_json::json!({"type": "string", "contentEncoding": "base64"})
        );
        let parsed = parse_tool_args(
            &["--payload".into(), "SGVsbG8=".into()],
            &sig.inputs,
            &BTreeMap::new(),
        )
        .unwrap();
        assert_eq!(parsed["payload"].as_bytes().unwrap().as_slice(), b"Hello");
    }

    #[test]
    fn test_cli_synth_generics_schema_and_coercion() {
        use dado_lang::ast::{EnumVariant, TypeDecl};
        let sp = Span::default();
        let mut types = BTreeMap::new();
        types.insert(
            "m.dado::Id".into(),
            TypeDecl {
                name: "Id".into(),
                type_params: vec!["T".into()],
                ty: TypeExpr::Named("T".into()),
                span: sp,
            },
        );
        types.insert(
            "m.dado::Box".into(),
            TypeDecl {
                name: "Box".into(),
                type_params: vec!["T".into()],
                ty: TypeExpr::Record(vec![("value".into(), TypeExpr::Named("T".into()))]),
                span: sp,
            },
        );
        types.insert(
            "m.dado::Tree".into(),
            TypeDecl {
                name: "Tree".into(),
                type_params: vec!["T".into()],
                ty: TypeExpr::TaggedEnum(vec![
                    EnumVariant { name: "Leaf".into(), payload: Some(TypeExpr::Named("T".into())) },
                    EnumVariant {
                        name: "Node".into(),
                        payload: Some(TypeExpr::Record(vec![
                            (
                                "left".into(),
                                TypeExpr::App(
                                    "m.dado::Tree".into(),
                                    vec![TypeExpr::Named("T".into())],
                                ),
                            ),
                            (
                                "right".into(),
                                TypeExpr::App(
                                    "m.dado::Tree".into(),
                                    vec![TypeExpr::Named("T".into())],
                                ),
                            ),
                        ])),
                    },
                    EnumVariant { name: "Empty".into(), payload: None },
                ]),
                span: sp,
            },
        );
        types.insert(
            "m.dado::Loop".into(),
            TypeDecl {
                name: "Loop".into(),
                type_params: vec!["T".into()],
                ty: TypeExpr::App(
                    "m.dado::Loop".into(),
                    vec![TypeExpr::List(Box::new(TypeExpr::Named("T".into())))],
                ),
                span: sp,
            },
        );

        let sig = EntrySignature {
            name: "gen_tool".into(),
            kind: "cell".into(),
            inputs: vec![
                FieldSpec {
                    name: "n".into(),
                    ty: TypeExpr::App("m.dado::Id".into(), vec![TypeExpr::Int(None)]),
                    default: None,
                    span: sp,
                },
                FieldSpec {
                    name: "b".into(),
                    ty: TypeExpr::App("m.dado::Box".into(), vec![TypeExpr::Bytes]),
                    default: None,
                    span: sp,
                },
                FieldSpec {
                    name: "tree".into(),
                    ty: TypeExpr::App("m.dado::Tree".into(), vec![TypeExpr::Int(None)]),
                    default: None,
                    span: sp,
                },
            ],
            outputs: vec![FieldSpec {
                name: "bad".into(),
                ty: TypeExpr::App("m.dado::Loop".into(), vec![TypeExpr::Int(None)]),
                default: None,
                span: sp,
            }],
        };

        let schema = synthesize_schema(&sig, &types);
        assert_eq!(schema["input"]["properties"]["n"], serde_json::json!({"type": "integer"}));
        assert_eq!(
            schema["input"]["properties"]["b"],
            serde_json::json!({
                "type": "object",
                "properties": {
                    "value": { "type": "string", "contentEncoding": "base64" }
                }
            })
        );
        // Recursive generic ADT `Tree<int>` expands one level and emits `$ref: "Tree<int>"` for cycles
        assert_eq!(
            schema["input"]["properties"]["tree"],
            serde_json::json!({
                "oneOf": [
                    {
                        "type": "object",
                        "properties": { "Leaf": { "type": "integer" } },
                        "required": ["Leaf"],
                        "additionalProperties": false
                    },
                    {
                        "type": "object",
                        "properties": {
                            "Node": {
                                "type": "object",
                                "properties": {
                                    "left": { "$ref": "Tree<int>" },
                                    "right": { "$ref": "Tree<int>" }
                                }
                            }
                        },
                        "required": ["Node"],
                        "additionalProperties": false
                    },
                    { "type": "string", "const": "Empty" }
                ]
            })
        );
        // Non-regular infinite `Loop<list<T>>` terminates safely via depth guard with `$ref`
        assert!(schema["output"]["properties"]["bad"]["$ref"].as_str().is_some());

        // CLI argument coercion for generic aliases (`Id<int>`, `Box<bytes>`, `Tree<int>`)
        let parsed = parse_tool_args(
            &[
                "--n".into(),
                "42".into(),
                "--b".into(),
                r#"{"value":"SGVsbG8="}"#.into(),
                "--tree".into(),
                "Empty".into(),
            ],
            &sig.inputs,
            &types,
        )
        .unwrap();
        assert_eq!(parsed["n"], Value::Int(42));
        assert_eq!(parsed["b"].to_json(), serde_json::json!({"value": "SGVsbG8="}));
        assert_eq!(parsed["tree"], Value::str("Empty"));
    }

    #[test]
    fn test_extern_mock_cap_handles_soft_errors_iso005_and_cli_synth() {
        use crate::runtime::cli_synth::{EntrySignature, parse_tool_args, synthesize_schema};
        use crate::runtime::sidecar::CompositeHost;
        use dado_lang::ast::{
            BinOp, Block, CallArg, CellDecl, Expr, ExprKind, ExternSpec, FieldSpec, FnDecl,
            Module, RecordEntry, Stmt, TypeExpr,
        };
        use dado_lang::diag::Span;
        use dado_lang::loader::Program;
        use dado_lang::vm::Vm;

        // 1. data.to_json / data.to_toml / data.to_csv reject Value::Handle with hard ISO005
        let mut rt_run = RuntimeHost::new(RunMode::Run, MockStore::default());
        let h = Value::handle("Db", 7);
        let rec_with_h = Value::record(BTreeMap::from([("db".into(), h.clone())]));
        assert_eq!(
            rt_run.invoke_op(31, "data", "to_json", &[("value", rec_with_h.clone())]).unwrap_err().0,
            "ISO005"
        );
        assert_eq!(
            rt_run.invoke_slice("data", "to_json", &[("value", h.clone())]).unwrap_err().0,
            "ISO005"
        );
        assert_eq!(
            rt_run
                .invoke("data", "to_json", &BTreeMap::from([("value".into(), h.clone())]))
                .unwrap_err()
                .0,
            "ISO005"
        );
        assert_eq!(
            rt_run
                .invoke("data", "to_toml", &BTreeMap::from([("value".into(), rec_with_h.clone())]))
                .unwrap_err()
                .0,
            "ISO005"
        );
        assert_eq!(
            rt_run
                .invoke(
                    "data",
                    "to_csv",
                    &BTreeMap::from([("rows".into(), Value::list(vec![rec_with_h]))]),
                )
                .unwrap_err()
                .0,
            "ISO005"
        );

        // 2. RunMode::TestMock + CompositeHost delegates invoke_extern & decodes "$handle" + soft err
        let mock_json = serde_json::json!({
            "extern.db_open": { "$handle": { "tag": "Db", "id": 9 } },
            "extern.db_query": "ok_rows",
            "extern.db_fail": { "err": { "code": "db_locked", "detail": "busy" } }
        });
        let mocks = MockStore::from_json(&mock_json).unwrap();
        let mut comp_host = CompositeHost::new(RuntimeHost::new(RunMode::TestMock, mocks), vec![]).unwrap();

        let sp = Span::default();
        let ex = |kind: ExprKind| Expr { kind, span: sp };
        let m = Module {
            file: "db_test.dado".into(),
            uses: vec![],
            types: vec![],
            effects: vec![],
            fns: vec![
                FnDecl {
                    name: "db_open".into(),
                    type_params: vec![],
                    params: vec![("url".into(), TypeExpr::Str(false))],
                    ret_ty: Some(TypeExpr::Fallible(Box::new(TypeExpr::Handle("Db".into())))),
                    effects: vec![],
                    extern_spec: Some(ExternSpec {
                        abi: "c".into(),
                        symbol: "db_open".into(),
                        cap: "db.sqlite".into(),
                    }),
                    body: Block { stmts: vec![], tail: None, span: sp },
                    span: sp,
                },
                FnDecl {
                    name: "db_query".into(),
                    type_params: vec![],
                    params: vec![("conn".into(), TypeExpr::Handle("Db".into()))],
                    ret_ty: Some(TypeExpr::Str(false)),
                    effects: vec![],
                    extern_spec: Some(ExternSpec {
                        abi: "c".into(),
                        symbol: "db_query".into(),
                        cap: "db.sqlite".into(),
                    }),
                    body: Block { stmts: vec![], tail: None, span: sp },
                    span: sp,
                },
                FnDecl {
                    name: "db_fail".into(),
                    type_params: vec![],
                    params: vec![],
                    ret_ty: Some(TypeExpr::Fallible(Box::new(TypeExpr::Str(false)))),
                    effects: vec![],
                    extern_spec: Some(ExternSpec {
                        abi: "c".into(),
                        symbol: "db_fail".into(),
                        cap: "db.sqlite".into(),
                    }),
                    body: Block { stmts: vec![], tail: None, span: sp },
                    span: sp,
                },
            ],
            cells: vec![CellDecl {
                name: "main".into(),
                caps: vec![("db.sqlite".into(), sp)],
                inputs: vec![],
                outputs: vec![],
                run: Block {
                    stmts: vec![
                        Stmt::Let {
                            name: "conn".into(),
                            mutable: false,
                            ty: None,
                            value: ex(ExprKind::Try(Box::new(ex(ExprKind::Call {
                                callee: Box::new(ex(ExprKind::Ident("db_open".into()))),
                                type_arg: None,
                                type_args: vec![],
                                args: vec![CallArg {
                                    name: None,
                                    value: ex(ExprKind::Str(":memory:".into())),
                                    span: sp,
                                }],
                            })))),
                            span: sp,
                        },
                        Stmt::Let {
                            name: "rows".into(),
                            mutable: false,
                            ty: None,
                            value: ex(ExprKind::Call {
                                callee: Box::new(ex(ExprKind::Ident("db_query".into()))),
                                type_arg: None,
                                type_args: vec![],
                                args: vec![CallArg {
                                    name: None,
                                    value: ex(ExprKind::Ident("conn".into())),
                                    span: sp,
                                }],
                            }),
                            span: sp,
                        },
                        Stmt::Let {
                            name: "fb".into(),
                            mutable: false,
                            ty: None,
                            value: ex(ExprKind::Binary {
                                op: BinOp::ErrFallback,
                                left: Box::new(ex(ExprKind::Call {
                                    callee: Box::new(ex(ExprKind::Ident("db_fail".into()))),
                                    type_arg: None,
                                    type_args: vec![],
                                    args: vec![],
                                })),
                                right: Box::new(ex(ExprKind::Str("recovered".into()))),
                            }),
                            span: sp,
                        },
                    ],
                    tail: Some(Box::new(ex(ExprKind::Record(vec![
                        RecordEntry::Field(
                            "h".into(),
                            ex(ExprKind::Call {
                                callee: Box::new(ex(ExprKind::Ident("str".into()))),
                                type_arg: None,
                                type_args: vec![],
                                args: vec![CallArg {
                                    name: None,
                                    value: ex(ExprKind::Ident("conn".into())),
                                    span: sp,
                                }],
                            }),
                        ),
                        RecordEntry::Field("rows".into(), ex(ExprKind::Ident("rows".into()))),
                        RecordEntry::Field("fb".into(), ex(ExprKind::Ident("fb".into()))),
                    ])))),
                    span: sp,
                },
                span: sp,
            }],
            wires: vec![],
        };
        let mut mods = BTreeMap::new();
        mods.insert(PathBuf::from("db_test.dado"), m);
        let prog = Program::from_modules(PathBuf::from("db_test.dado"), mods);
        let out = Vm::run_entry_quiet(&prog, &mut comp_host, BTreeMap::new()).unwrap();
        assert_eq!(
            out.to_json(),
            serde_json::json!({ "h": "<handle:Db#9>", "rows": "ok_rows", "fb": "recovered" })
        );
        assert_eq!(comp_host.rt_host.captured_ops.len(), 3);

        // Unmocked extern returns EXT001
        let unmocked = comp_host
            .invoke_extern("c", "db_missing", "db.sqlite", &[])
            .unwrap_err();
        assert_eq!(unmocked.0, "EXT001");

        // 3. cli_synth schema & rejection for TypeExpr::Handle
        let sig = EntrySignature {
            name: "demo".into(),
            kind: "cell".into(),
            inputs: vec![FieldSpec {
                name: "w".into(),
                ty: TypeExpr::Handle("Window".into()),
                default: None,
                span: sp,
            }],
            outputs: vec![],
        };
        let types = BTreeMap::new();
        let schema = synthesize_schema(&sig, &types);
        assert_eq!(
            schema["input"]["properties"]["w"],
            serde_json::json!({ "type": "string", "x-dado-handle": "Window" })
        );
        let arg_err = parse_tool_args(&["--w".into(), "foo".into()], &sig.inputs, &types).unwrap_err();
        assert!(arg_err.contains("ISO005"), "expected ISO005, got: {}", arg_err);
    }

    #[test]
    fn test_host_rejects_value_cont_serialization_with_eff003() {
        use dado_lang::value::ContData;
        let cont = Value::Cont(Rc::new(ContData {
            handler_id: 1,
            handler_desc_id: 0,
            ret_ty: None,
            used: std::cell::Cell::new(false),
            state: std::cell::RefCell::new(None),
        }));
        let mut rt = RuntimeHost::new(RunMode::Run, MockStore::default());

        // invoke() paths: to_json, to_toml, to_csv
        let e1 = rt
            .invoke("data", "to_json", &BTreeMap::from([("value".into(), cont.clone())]))
            .unwrap_err();
        assert_eq!(e1.0, "EFF003");
        let e2 = rt
            .invoke(
                "data",
                "to_toml",
                &BTreeMap::from([(
                    "value".into(),
                    Value::record(BTreeMap::from([("k".into(), cont.clone())])),
                )]),
            )
            .unwrap_err();
        assert_eq!(e2.0, "EFF003");
        let e3 = rt
            .invoke(
                "data",
                "to_csv",
                &BTreeMap::from([(
                    "rows".into(),
                    Value::list(vec![Value::record(BTreeMap::from([("k".into(), cont.clone())]))]),
                )]),
            )
            .unwrap_err();
        assert_eq!(e3.0, "EFF003");

        // invoke_op() fast-path (op_id 31 = data.to_json) & invoke_slice()
        let e4 = rt.invoke_op(31, "data", "to_json", &[("value", cont.clone())]).unwrap_err();
        assert_eq!(e4.0, "EFF003");
        let e5 = rt.invoke_slice("data", "to_json", &[("value", cont)]).unwrap_err();
        assert_eq!(e5.0, "EFF003");
    }
}
