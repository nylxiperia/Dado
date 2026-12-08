#![allow(dead_code)]
use dado_lang::abi::{CapabilityHost, CapabilityRegistry, EffectTag, OpSpec};
use dado_lang::value::Value;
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
        ["fs", "txt", "data", "exec", "path", "env", "time"]
            .iter()
            .map(|s| (*s).to_string())
            .collect()
    })
}

pub fn builtin_ops() -> &'static [OpSpec] {
    static OPS: OnceLock<Vec<OpSpec>> = OnceLock::new();
    OPS.get_or_init(|| {
        vec![
            // fs (9)
            OpSpec::new("fs", "find", Some("fs.read"), EffectTag::Read, &["dir", "glob"], &["exclude_dirs"], Some("dir"), true, "fs.find(dir: path, glob: str, exclude_dirs?: list<str>) -> list<path>!"),
            OpSpec::new("fs", "read", Some("fs.read"), EffectTag::Read, &["path"], &[], Some("path"), true, "fs.read(path: path) -> str!"),
            OpSpec::new("fs", "exists", Some("fs.read"), EffectTag::Read, &["path"], &[], Some("path"), false, "fs.exists(path: path) -> bool"),
            OpSpec::new("fs", "stat", Some("fs.read"), EffectTag::Read, &["path"], &[], Some("path"), true, "fs.stat(path: path) -> {size: int, is_dir: bool, exists: bool}!"),
            OpSpec::new("fs", "write", Some("fs.write"), EffectTag::Write, &["path", "text"], &[], None, true, "fs.write(path: path, text: str) -> {path: path, bytes: int}!"),
            OpSpec::new("fs", "append", Some("fs.write"), EffectTag::Write, &["path", "text"], &[], None, true, "fs.append(path: path, text: str) -> {path: path, bytes: int}!"),
            OpSpec::new("fs", "mkdir", Some("fs.write"), EffectTag::Write, &["path"], &[], Some("path"), true, "fs.mkdir(path: path) -> bool!"),
            OpSpec::new("fs", "move", Some("fs.write"), EffectTag::Write, &["from", "to"], &[], None, true, "fs.move(from: path, to: path) -> bool!"),
            OpSpec::new("fs", "del", Some("fs.del"), EffectTag::Destructive, &["path"], &[], Some("path"), true, "fs.del(path: path) -> bool!"),

            // txt (19)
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

            // data (7)
            OpSpec::new("data", "from_json", None, EffectTag::Pure, &["text"], &[], Some("text"), true, "data.from_json<T>(text: str) -> T!"),
            OpSpec::new("data", "to_json", None, EffectTag::Pure, &["value"], &["pretty"], Some("value"), true, "data.to_json(value: any, pretty?: bool) -> str!"),
            OpSpec::new("data", "from_toml", None, EffectTag::Pure, &["text"], &[], Some("text"), true, "data.from_toml(text: str) -> any!"),
            OpSpec::new("data", "to_toml", None, EffectTag::Pure, &["value"], &[], Some("value"), true, "data.to_toml(value: any) -> str!"),
            OpSpec::new("data", "from_csv", None, EffectTag::Pure, &["text"], &[], Some("text"), true, "data.from_csv(text: str) -> list<record>!"),
            OpSpec::new("data", "to_csv", None, EffectTag::Pure, &["rows"], &[], Some("rows"), true, "data.to_csv(rows: list<record>) -> str!"),
            OpSpec::new("data", "hash", None, EffectTag::Pure, &["text"], &[], Some("text"), false, "data.hash(text: str) -> str"),

            // exec (1)
            OpSpec::new("exec", "run", Some("exec"), EffectTag::Exec, &["bin", "args"], &["cwd", "timeout_ms", "env"], None, true, "exec.run(bin: str, args: list<str>, cwd?: path, timeout_ms?: int, env?: map<str,str>) -> {code: int, stdout: str, stderr: str}!"),

            // path (5)
            OpSpec::new("path", "join", None, EffectTag::Pure, &["base", "child"], &[], Some("base"), false, "path.join(base: path, child: str) -> path"),
            OpSpec::new("path", "dir", None, EffectTag::Pure, &["path"], &[], Some("path"), false, "path.dir(path: path) -> path"),
            OpSpec::new("path", "name", None, EffectTag::Pure, &["path"], &[], Some("path"), false, "path.name(path: path) -> str"),
            OpSpec::new("path", "stem", None, EffectTag::Pure, &["path"], &[], Some("path"), false, "path.stem(path: path) -> str"),
            OpSpec::new("path", "ext", None, EffectTag::Pure, &["path"], &[], Some("path"), false, "path.ext(path: path) -> str"),

            // env (3)
            OpSpec::new("env", "get", Some("env.read"), EffectTag::Read, &["name"], &[], Some("name"), false, "env.get(name: str) -> str?"),
            OpSpec::new("env", "cwd", Some("env.read"), EffectTag::Read, &[], &[], None, false, "env.cwd() -> path"),
            OpSpec::new("env", "os", Some("env.read"), EffectTag::Read, &[], &[], None, false, "env.os() -> str"),

            // time (2)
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
                26 => {
                    debug_assert_eq!((pack, op), ("txt", "char_code"));
                    let ch = if args.len() == 1 && args[0].0 == "ch" {
                        args[0].1.as_str().ok_or_else(|| ("ARG_ERR".into(), "missing or non-string argument 'ch'".into()))?
                    } else {
                        slice_req_str(args, "ch")?
                    };
                    return Ok(txt_char_code_impl(ch));
                }
                // txt.slice
                24 => {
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
                23 => {
                    debug_assert_eq!((pack, op), ("txt", "chars"));
                    let s = slice_req_str(args, "text")?;
                    return Ok(txt_chars_impl(s));
                }
                // txt.starts_with
                19 => {
                    debug_assert_eq!((pack, op), ("txt", "starts_with"));
                    return Ok(Value::Bool(slice_req_str(args, "text")?.starts_with(slice_req_str(args, "prefix")?)));
                }
                // txt.ends_with
                20 => {
                    debug_assert_eq!((pack, op), ("txt", "ends_with"));
                    return Ok(Value::Bool(slice_req_str(args, "text")?.ends_with(slice_req_str(args, "suffix")?)));
                }
                // txt.contains
                9 => {
                    debug_assert_eq!((pack, op), ("txt", "contains"));
                    return Ok(Value::Bool(slice_req_str(args, "text")?.contains(slice_req_str(args, "sub")?)));
                }
                // txt.index_of
                25 => {
                    debug_assert_eq!((pack, op), ("txt", "index_of"));
                    return Ok(txt_index_of_impl(slice_req_str(args, "text")?, slice_req_str(args, "sub")?));
                }
                // txt.trim
                14 => {
                    debug_assert_eq!((pack, op), ("txt", "trim"));
                    return Ok(Value::str(slice_req_str(args, "text")?.trim()));
                }
                // txt.lower
                15 => {
                    debug_assert_eq!((pack, op), ("txt", "lower"));
                    return Ok(Value::from_string(slice_req_str(args, "text")?.to_lowercase()));
                }
                // txt.upper
                16 => {
                    debug_assert_eq!((pack, op), ("txt", "upper"));
                    return Ok(Value::from_string(slice_req_str(args, "text")?.to_uppercase()));
                }
                // txt.replace
                11 => {
                    debug_assert_eq!((pack, op), ("txt", "replace"));
                    return Ok(Value::from_string(
                        slice_req_str(args, "text")?.replace(slice_req_str(args, "from")?, slice_req_str(args, "to")?),
                    ));
                }
                // txt.split
                12 => {
                    debug_assert_eq!((pack, op), ("txt", "split"));
                    return Ok(Value::list(
                        slice_req_str(args, "text")?.split(slice_req_str(args, "sep")?).map(Value::str).collect(),
                    ));
                }
                // txt.join
                13 => {
                    debug_assert_eq!((pack, op), ("txt", "join"));
                    let items = match slice_get(args, "items") {
                        Some(Value::List(xs)) => xs,
                        _ => return Err(("ARG_ERR".into(), "txt.join expects items: list<str>".into())),
                    };
                    return Ok(txt_join_impl(items, slice_req_str(args, "sep")?));
                }
                // txt.from_char_code
                27 => {
                    debug_assert_eq!((pack, op), ("txt", "from_char_code"));
                    let code = slice_get(args, "code")
                        .and_then(|v| v.as_int())
                        .ok_or_else(|| ("ARG_ERR".into(), "txt.from_char_code expects code: int".into()))?;
                    return Ok(txt_from_char_code_impl(code));
                }
                // data.to_json
                29 => {
                    debug_assert_eq!((pack, op), ("data", "to_json"));
                    let v = slice_get(args, "value")
                        .ok_or_else(|| ("ARG_ERR".into(), "missing 'value'".into()))?;
                    let pretty = slice_get(args, "pretty").and_then(|b| b.as_bool()).unwrap_or(false);
                    let s = if pretty { serde_json::to_string_pretty(v) } else { serde_json::to_string(v) };
                    return match s {
                        Ok(text) => Ok(Value::Ok(Box::new(Value::from_string(text)))),
                        Err(e) => Ok(Value::err_msg("json_ser_err", e.to_string())),
                    };
                }
                // data.from_json
                28 => {
                    debug_assert_eq!((pack, op), ("data", "from_json"));
                    return match serde_json::from_str::<JsonValue>(slice_req_str(args, "text")?) {
                        Ok(j) => Ok(Value::Ok(Box::new(Value::from_json(&j)))),
                        Err(e) => Ok(Value::err_msg("json_parse_err", e.to_string())),
                    };
                }
                // path.join
                36 => {
                    debug_assert_eq!((pack, op), ("path", "join"));
                    let joined = PathBuf::from(slice_req_str(args, "base")?).join(slice_req_str(args, "child")?);
                    return Ok(Value::from_path_string(joined.to_string_lossy().replace('\\', "/")));
                }
                // path.dir
                37 => {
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
                _ => {}
            }
        }
        let mut map = BTreeMap::new();
        for (k, v) in args {
            map.insert((*k).to_string(), v.clone());
        }
        self.invoke(pack, op, &map)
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
