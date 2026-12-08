use crate::ast::{TypeDecl, TypeExpr};
use crate::diag::truncate_chars;
use serde::ser::{SerializeMap, SerializeSeq};
use serde::{Serialize, Serializer};
use serde_json::{Map, Value as JsonValue};
use std::collections::BTreeMap;
use std::rc::Rc;

#[derive(Debug, Clone)]
pub struct ClosureData {
    pub chunk_id: u32,
    pub params: Vec<String>,
    pub captures: Vec<Value>,
    pub has_try: bool,
}

#[derive(Debug, Clone)]
pub struct ErrData {
    pub code: String,
    pub detail: Option<Value>,
}

#[derive(Debug, Clone)]
pub struct VariantData {
    pub tag: Rc<str>,
    pub payload: Option<Value>,
}

const B64_ENCODE_TABLE: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Zero-dependency RFC 4648 standard Base64 encoder (with `=` padding).
pub fn base64_encode(input: &[u8]) -> String {
    if input.is_empty() {
        return String::new();
    }
    let out_len = ((input.len() + 2) / 3) * 4;
    let mut out = Vec::with_capacity(out_len);
    let mut i = 0usize;
    while i + 3 <= input.len() {
        let b0 = input[i];
        let b1 = input[i + 1];
        let b2 = input[i + 2];
        out.push(B64_ENCODE_TABLE[(b0 >> 2) as usize]);
        out.push(B64_ENCODE_TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize]);
        out.push(B64_ENCODE_TABLE[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize]);
        out.push(B64_ENCODE_TABLE[(b2 & 0x3f) as usize]);
        i += 3;
    }
    match input.len() - i {
        1 => {
            let b0 = input[i];
            out.push(B64_ENCODE_TABLE[(b0 >> 2) as usize]);
            out.push(B64_ENCODE_TABLE[((b0 & 0x03) << 4) as usize]);
            out.push(b'=');
            out.push(b'=');
        }
        2 => {
            let b0 = input[i];
            let b1 = input[i + 1];
            out.push(B64_ENCODE_TABLE[(b0 >> 2) as usize]);
            out.push(B64_ENCODE_TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize]);
            out.push(B64_ENCODE_TABLE[((b1 & 0x0f) << 2) as usize]);
            out.push(b'=');
        }
        _ => {}
    }
    // SAFETY: every byte pushed is ASCII from `B64_ENCODE_TABLE` or `b'='`.
    unsafe { String::from_utf8_unchecked(out) }
}

#[inline]
fn b64_val(c: u8) -> Option<u8> {
    match c {
        b'A'..=b'Z' => Some(c - b'A'),
        b'a'..=b'z' => Some(c - b'a' + 26),
        b'0'..=b'9' => Some(c - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

/// Strict zero-dependency RFC 4648 standard Base64 decoder.
/// Rejects whitespace, non-standard alphabet characters, invalid length, misplaced padding,
/// and non-zero canonical padding bits.
pub fn base64_decode(input: &str) -> Result<Vec<u8>, String> {
    let bytes = input.as_bytes();
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    if bytes.len() % 4 != 0 {
        return Err(format!(
            "invalid base64 length {} (must be a multiple of 4)",
            bytes.len()
        ));
    }
    let chunks = bytes.len() / 4;
    let mut out = Vec::with_capacity(chunks * 3);
    for chunk_idx in 0..chunks {
        let base = chunk_idx * 4;
        let c0 = bytes[base];
        let c1 = bytes[base + 1];
        let c2 = bytes[base + 2];
        let c3 = bytes[base + 3];
        let is_last = chunk_idx + 1 == chunks;

        let Some(v0) = b64_val(c0) else {
            return Err(format!("invalid base64 character at offset {}", base));
        };
        let Some(v1) = b64_val(c1) else {
            return Err(format!("invalid base64 character at offset {}", base + 1));
        };

        if c2 == b'=' {
            if !is_last || c3 != b'=' {
                return Err(format!("invalid base64 padding at offset {}", base + 2));
            }
            if (v1 & 0x0f) != 0 {
                return Err("non-canonical base64 padding bits".into());
            }
            out.push((v0 << 2) | (v1 >> 4));
        } else if c3 == b'=' {
            if !is_last {
                return Err(format!("invalid base64 padding at offset {}", base + 3));
            }
            let Some(v2) = b64_val(c2) else {
                return Err(format!("invalid base64 character at offset {}", base + 2));
            };
            if (v2 & 0x03) != 0 {
                return Err("non-canonical base64 padding bits".into());
            }
            out.push((v0 << 2) | (v1 >> 4));
            out.push((v1 << 4) | (v2 >> 2));
        } else {
            let Some(v2) = b64_val(c2) else {
                return Err(format!("invalid base64 character at offset {}", base + 2));
            };
            let Some(v3) = b64_val(c3) else {
                return Err(format!("invalid base64 character at offset {}", base + 3));
            };
            out.push((v0 << 2) | (v1 >> 4));
            out.push((v1 << 4) | (v2 >> 2));
            out.push((v2 << 6) | v3);
        }
    }
    Ok(out)
}

/// Zero-copy sliceable byte buffer view with Perceus `rc == 1` in-place mutation support.
/// Invariant: `start.checked_add(len) <= Some(buf.len())`.
#[derive(Debug, Clone)]
pub struct BytesView {
    pub buf: Rc<Vec<u8>>,
    pub start: usize,
    pub len: usize,
}

impl BytesView {
    #[inline]
    pub fn empty() -> Self {
        Self {
            buf: Rc::new(Vec::new()),
            start: 0,
            len: 0,
        }
    }

    #[inline]
    pub fn from_vec(v: Vec<u8>) -> Self {
        let len = v.len();
        Self {
            buf: Rc::new(v),
            start: 0,
            len,
        }
    }

    #[inline]
    pub fn from_slice(s: &[u8]) -> Self {
        Self::from_vec(s.to_vec())
    }

    #[inline]
    pub fn from_raw_parts(buf: Rc<Vec<u8>>, start: usize, len: usize) -> Self {
        assert!(
            start.checked_add(len).is_some_and(|end| end <= buf.len()),
            "BytesView out of bounds: start={}, len={}, buf_len={}",
            start,
            len,
            buf.len()
        );
        Self { buf, start, len }
    }

    #[inline]
    pub fn as_slice(&self) -> &[u8] {
        &self.buf[self.start..self.start + self.len]
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.len
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// O(1) zero-copy bounds-clamped view slice sharing the underlying `Rc<Vec<u8>>`.
    #[inline]
    pub fn slice_view(&self, start: usize, end: usize) -> BytesView {
        let s = start.min(self.len);
        let e = end.clamp(s, self.len);
        BytesView {
            buf: Rc::clone(&self.buf),
            start: self.start + s,
            len: e - s,
        }
    }

    /// O(1) zero-copy bounds-clamped slice matching Dado list slicing semantics.
    #[inline]
    pub fn slice_i64(&self, start_opt: Option<i64>, end_opt: Option<i64>) -> BytesView {
        let len_i = self.len as i64;
        let s = start_opt.unwrap_or(0).clamp(0, len_i) as usize;
        let e = end_opt.unwrap_or(len_i).clamp(s as i64, len_i) as usize;
        self.slice_view(s, e)
    }
}

impl PartialEq for BytesView {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}

impl Eq for BytesView {}

impl PartialOrd for BytesView {
    #[inline]
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for BytesView {
    #[inline]
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.as_slice().cmp(other.as_slice())
    }
}

/// Perceus `rc == 1` in-place byte write; COW copies only `[start..start+len]` when shared.
#[inline]
pub fn bytes_set_in_place(rc_view: &mut Rc<BytesView>, idx: usize, byte: u8) {
    debug_assert!(idx < rc_view.len);
    if let Some(view) = Rc::get_mut(rc_view) {
        if let Some(buf) = Rc::get_mut(&mut view.buf) {
            buf[view.start + idx] = byte;
            return;
        }
        let mut owned = view.as_slice().to_vec();
        owned[idx] = byte;
        view.buf = Rc::new(owned);
        view.start = 0;
        return;
    }
    let mut owned = rc_view.as_slice().to_vec();
    owned[idx] = byte;
    *rc_view = Rc::new(BytesView::from_vec(owned));
}

/// Perceus `rc == 1` in-place byte push when view & buffer are uniquely owned at buffer tail;
/// COW copies only `[start..start+len]` otherwise.
#[inline]
pub fn bytes_push_in_place(rc_view: &mut Rc<BytesView>, byte: u8) {
    if let Some(view) = Rc::get_mut(rc_view) {
        let at_tail =
            Rc::strong_count(&view.buf) == 1 && view.start + view.len == view.buf.len();
        if at_tail {
            if let Some(buf) = Rc::get_mut(&mut view.buf) {
                buf.push(byte);
                view.len += 1;
                return;
            }
        }
        let mut owned = Vec::with_capacity(view.len + 1);
        owned.extend_from_slice(view.as_slice());
        owned.push(byte);
        view.len = owned.len();
        view.buf = Rc::new(owned);
        view.start = 0;
        return;
    }
    let mut owned = Vec::with_capacity(rc_view.len + 1);
    owned.extend_from_slice(rc_view.as_slice());
    owned.push(byte);
    *rc_view = Rc::new(BytesView::from_vec(owned));
}

/// Perceus zero-copy byte pop: shrinks `len` in place when `rc == 1` (and pops `buf` when
/// `buf.rc == 1` at tail); creates an O(1) narrowed view when shared.
#[inline]
pub fn bytes_pop_in_place(rc_view: &mut Rc<BytesView>) -> Option<u8> {
    if rc_view.len == 0 {
        return None;
    }
    let byte = rc_view.as_slice()[rc_view.len - 1];
    if let Some(view) = Rc::get_mut(rc_view) {
        let at_tail =
            Rc::strong_count(&view.buf) == 1 && view.start + view.len == view.buf.len();
        view.len -= 1;
        if at_tail {
            if let Some(buf) = Rc::get_mut(&mut view.buf) {
                buf.pop();
            }
        }
        return Some(byte);
    }
    let narrowed = BytesView {
        buf: Rc::clone(&rc_view.buf),
        start: rc_view.start,
        len: rc_view.len - 1,
    };
    *rc_view = Rc::new(narrowed);
    Some(byte)
}

/// Perceus-aware `bytes + bytes`: extends `a` in place when uniquely owned at buffer tail.
#[inline]
pub fn bytes_concat(mut a: Rc<BytesView>, b: Rc<BytesView>) -> Rc<BytesView> {
    if b.is_empty() {
        return a;
    }
    if a.is_empty() {
        return b;
    }
    if let Some(va) = Rc::get_mut(&mut a) {
        if Rc::strong_count(&va.buf) == 1 && va.start + va.len == va.buf.len() {
            if let Some(buf) = Rc::get_mut(&mut va.buf) {
                buf.extend_from_slice(b.as_slice());
                va.len += b.len;
                return a;
            }
        }
    }
    let mut out = Vec::with_capacity(a.len + b.len);
    out.extend_from_slice(a.as_slice());
    out.extend_from_slice(b.as_slice());
    Rc::new(BytesView::from_vec(out))
}

/// Compact sorted record storage:
/// - `Inline4`: single-allocation fast path for 0..=4 field literals (zero inner `Vec` alloc!).
/// - `Shaped`: flat `Vec<Value>` sharing a compile-time sorted key table (`Rc<[Rc<str>]>`).
/// - `Map`: dynamic `BTreeMap<Rc<str>, Value>` used after dynamic key insertion/removal or spread.
#[derive(Debug, Clone)]
pub enum RecordMap {
    Inline4 {
        keys: Rc<[Rc<str>]>,
        vals: [Value; 4],
    },
    Shaped {
        keys: Rc<[Rc<str>]>,
        vals: Vec<Value>,
    },
    Map(BTreeMap<Rc<str>, Value>),
}

impl RecordMap {
    #[inline]
    pub fn new() -> Self {
        RecordMap::Map(BTreeMap::new())
    }

    #[inline]
    pub fn from_inline4(keys: Rc<[Rc<str>]>, vals: [Value; 4]) -> Self {
        debug_assert!(keys.len() <= 4);
        RecordMap::Inline4 { keys, vals }
    }

    #[inline]
    pub fn from_shaped(keys: Rc<[Rc<str>]>, vals: Vec<Value>) -> Self {
        debug_assert_eq!(keys.len(), vals.len());
        RecordMap::Shaped { keys, vals }
    }

    pub fn from_btree_string(m: BTreeMap<String, Value>) -> Self {
        let mut out = BTreeMap::new();
        for (k, v) in m {
            out.insert(intern_str(&k), v);
        }
        RecordMap::Map(out)
    }

    #[inline]
    pub fn len(&self) -> usize {
        match self {
            RecordMap::Inline4 { keys, .. } => keys.len(),
            RecordMap::Shaped { vals, .. } => vals.len(),
            RecordMap::Map(m) => m.len(),
        }
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[inline]
    pub fn get(&self, k: &str) -> Option<&Value> {
        match self {
            RecordMap::Inline4 { keys, vals } => {
                for (i, key) in keys.iter().enumerate() {
                    if key.as_ref() == k {
                        return Some(&vals[i]);
                    }
                }
                None
            }
            RecordMap::Shaped { keys, vals } => {
                if keys.len() <= 8 {
                    for (i, key) in keys.iter().enumerate() {
                        if key.as_ref() == k {
                            return Some(&vals[i]);
                        }
                    }
                    None
                } else {
                    keys.binary_search_by(|key| key.as_ref().cmp(k))
                        .ok()
                        .map(|i| &vals[i])
                }
            }
            RecordMap::Map(m) => m.get(k),
        }
    }

    #[inline]
    pub fn get_rc(&self, k: &Rc<str>) -> Option<&Value> {
        match self {
            RecordMap::Inline4 { keys, vals } => {
                for (i, key) in keys.iter().enumerate() {
                    if Rc::ptr_eq(key, k) || key.as_ref() == k.as_ref() {
                        return Some(&vals[i]);
                    }
                }
                None
            }
            RecordMap::Shaped { keys, vals } => {
                if keys.len() <= 8 {
                    for (i, key) in keys.iter().enumerate() {
                        if Rc::ptr_eq(key, k) || key.as_ref() == k.as_ref() {
                            return Some(&vals[i]);
                        }
                    }
                    None
                } else {
                    keys.binary_search_by(|key| key.as_ref().cmp(k.as_ref()))
                        .ok()
                        .map(|i| &vals[i])
                }
            }
            RecordMap::Map(m) => m.get(k.as_ref()),
        }
    }

    #[inline]
    pub fn get_mut_rc(&mut self, k: &Rc<str>) -> Option<&mut Value> {
        match self {
            RecordMap::Inline4 { keys, vals } => {
                for (i, key) in keys.iter().enumerate() {
                    if Rc::ptr_eq(key, k) || key.as_ref() == k.as_ref() {
                        return Some(&mut vals[i]);
                    }
                }
                None
            }
            RecordMap::Shaped { keys, vals } => {
                if keys.len() <= 8 {
                    for (i, key) in keys.iter().enumerate() {
                        if Rc::ptr_eq(key, k) || key.as_ref() == k.as_ref() {
                            return Some(&mut vals[i]);
                        }
                    }
                    None
                } else {
                    keys.binary_search_by(|key| key.as_ref().cmp(k.as_ref()))
                        .ok()
                        .map(|i| &mut vals[i])
                }
            }
            RecordMap::Map(m) => m.get_mut(k.as_ref()),
        }
    }

    /// Move a field's value out of an exclusively owned `RecordMap` (replacing it with `Value::None`
    /// for shaped/inline records, which are immediately dropped by `Op::MoveLocalField`).
    #[inline]
    pub fn take_rc(&mut self, k: &Rc<str>) -> Option<Value> {
        match self {
            RecordMap::Inline4 { keys, vals } => {
                for (i, key) in keys.iter().enumerate() {
                    if Rc::ptr_eq(key, k) || key.as_ref() == k.as_ref() {
                        return Some(std::mem::replace(&mut vals[i], Value::None));
                    }
                }
                None
            }
            RecordMap::Shaped { keys, vals } => {
                if keys.len() <= 8 {
                    for (i, key) in keys.iter().enumerate() {
                        if Rc::ptr_eq(key, k) || key.as_ref() == k.as_ref() {
                            return Some(std::mem::replace(&mut vals[i], Value::None));
                        }
                    }
                    None
                } else {
                    keys.binary_search_by(|key| key.as_ref().cmp(k.as_ref()))
                        .ok()
                        .map(|i| std::mem::replace(&mut vals[i], Value::None))
                }
            }
            RecordMap::Map(m) => m.remove(k.as_ref()),
        }
    }

    fn promote_to_map(&mut self) -> &mut BTreeMap<Rc<str>, Value> {
        match self {
            RecordMap::Inline4 { keys, vals } => {
                let mut m = BTreeMap::new();
                let n = keys.len();
                for i in 0..n {
                    let v = std::mem::replace(&mut vals[i], Value::None);
                    m.insert(keys[i].clone(), v);
                }
                *self = RecordMap::Map(m);
            }
            RecordMap::Shaped { keys, vals } => {
                let mut m = BTreeMap::new();
                let owned_vals = std::mem::take(vals);
                for (k, v) in keys.iter().zip(owned_vals) {
                    m.insert(k.clone(), v);
                }
                *self = RecordMap::Map(m);
            }
            RecordMap::Map(_) => {}
        }
        match self {
            RecordMap::Map(m) => m,
            _ => unreachable!(),
        }
    }

    #[inline]
    pub fn insert(&mut self, k: Rc<str>, v: Value) {
        match self {
            RecordMap::Inline4 { keys, vals } => {
                for (i, key) in keys.iter().enumerate() {
                    if Rc::ptr_eq(key, &k) || key.as_ref() == k.as_ref() {
                        vals[i] = v;
                        return;
                    }
                }
            }
            RecordMap::Shaped { keys, vals } => {
                if keys.len() <= 8 {
                    for (i, key) in keys.iter().enumerate() {
                        if Rc::ptr_eq(key, &k) || key.as_ref() == k.as_ref() {
                            vals[i] = v;
                            return;
                        }
                    }
                } else if let Ok(i) = keys.binary_search_by(|key| key.as_ref().cmp(k.as_ref())) {
                    vals[i] = v;
                    return;
                }
            }
            RecordMap::Map(m) => {
                m.insert(k, v);
                return;
            }
        }
        self.promote_to_map().insert(k, v);
    }

    #[inline]
    pub fn remove(&mut self, k: &str) -> Option<Value> {
        match self {
            RecordMap::Inline4 { keys, .. } | RecordMap::Shaped { keys, .. } => {
                if keys.binary_search_by(|key| key.as_ref().cmp(k)).is_err() {
                    return None;
                }
            }
            RecordMap::Map(m) => return m.remove(k),
        }
        self.promote_to_map().remove(k)
    }

    pub fn iter(&self) -> RecordIter<'_> {
        match self {
            RecordMap::Inline4 { keys, vals } => {
                RecordIter::Shaped(keys.iter().zip(vals[..keys.len()].iter()))
            }
            RecordMap::Shaped { keys, vals } => RecordIter::Shaped(keys.iter().zip(vals.iter())),
            RecordMap::Map(m) => RecordIter::Map(m.iter()),
        }
    }

    pub fn keys_vec(&self) -> Vec<Value> {
        match self {
            RecordMap::Inline4 { keys, .. } | RecordMap::Shaped { keys, .. } => {
                keys.iter().map(|k| Value::Str(k.clone())).collect()
            }
            RecordMap::Map(m) => m.keys().map(|k| Value::Str(k.clone())).collect(),
        }
    }

    pub fn values_vec(&self) -> Vec<Value> {
        match self {
            RecordMap::Inline4 { keys, vals } => vals[..keys.len()].to_vec(),
            RecordMap::Shaped { vals, .. } => vals.clone(),
            RecordMap::Map(m) => m.values().cloned().collect(),
        }
    }
}

impl Default for RecordMap {
    fn default() -> Self {
        Self::new()
    }
}

pub enum RecordIter<'a> {
    Shaped(std::iter::Zip<std::slice::Iter<'a, Rc<str>>, std::slice::Iter<'a, Value>>),
    Map(std::collections::btree_map::Iter<'a, Rc<str>, Value>),
}

impl<'a> Iterator for RecordIter<'a> {
    type Item = (&'a Rc<str>, &'a Value);
    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        match self {
            RecordIter::Shaped(it) => it.next(),
            RecordIter::Map(it) => it.next(),
        }
    }
}

#[derive(Debug, Clone)]
pub enum Value {
    Int(i64),
    Float(f64),
    Bool(bool),
    Str(Rc<str>),
    Bytes(Rc<BytesView>),
    Path(Rc<str>),
    None,
    List(Rc<Vec<Value>>),
    Record(Rc<RecordMap>),
    Ok(Box<Value>),
    Err(Box<ErrData>),
    Variant(Rc<VariantData>),
    Closure(Rc<ClosureData>),
}

impl PartialEq for Value {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.eq_val(other)
    }
}

const _: () = assert!(std::mem::size_of::<Value>() <= 24);

thread_local! {
    static EMPTY_RC_STR: Rc<str> = Rc::from("");
    static ASCII_RC_TABLE: [Rc<str>; 128] = std::array::from_fn(|i| {
        let b = [i as u8];
        let s = std::str::from_utf8(&b).unwrap();
        Rc::from(s)
    });
}

#[inline]
fn empty_rc_str() -> Rc<str> {
    EMPTY_RC_STR.with(Rc::clone)
}

#[inline]
pub fn intern_str(s: &str) -> Rc<str> {
    if s.is_empty() {
        return empty_rc_str();
    }
    if s.len() == 1 {
        let b = s.as_bytes()[0];
        if b < 128 {
            return ASCII_RC_TABLE.with(|t| Rc::clone(&t[b as usize]));
        }
    }
    Rc::from(s)
}

#[inline]
pub fn ascii_char_str(b: u8) -> Rc<str> {
    debug_assert!(b < 128);
    ASCII_RC_TABLE.with(|t| Rc::clone(&t[b as usize]))
}

impl Value {
    #[inline]
    pub fn str(s: impl AsRef<str>) -> Self {
        Value::Str(intern_str(s.as_ref()))
    }

    #[inline]
    pub fn from_string(s: String) -> Self {
        if s.len() <= 1 {
            return Value::str(s.as_str());
        }
        Value::Str(Rc::from(s))
    }

    #[inline]
    pub fn path(s: impl AsRef<str>) -> Self {
        Value::Path(intern_str(s.as_ref()))
    }

    #[inline]
    pub fn from_path_string(s: String) -> Self {
        if s.len() <= 1 {
            return Value::path(s.as_str());
        }
        Value::Path(Rc::from(s))
    }

    #[inline]
    pub fn ascii_char(b: u8) -> Self {
        Value::Str(ascii_char_str(b))
    }

    #[inline]
    pub fn list(v: Vec<Value>) -> Self {
        Value::List(Rc::new(v))
    }

    #[inline]
    pub fn bytes(v: Vec<u8>) -> Self {
        Value::Bytes(Rc::new(BytesView::from_vec(v)))
    }

    #[inline]
    pub fn bytes_view(v: BytesView) -> Self {
        Value::Bytes(Rc::new(v))
    }

    #[inline]
    pub fn as_bytes(&self) -> Option<&BytesView> {
        match self {
            Value::Bytes(b) => Some(b.as_ref()),
            _ => None,
        }
    }

    pub fn to_display_string(&self) -> String {
        match self {
            Value::Str(s) | Value::Path(s) => s.to_string(),
            Value::Bytes(b) => base64_encode(b.as_slice()),
            Value::None => "none".into(),
            other => other.to_json().to_string(),
        }
    }

    #[inline]
    pub fn record(m: BTreeMap<String, Value>) -> Self {
        Value::Record(Rc::new(RecordMap::from_btree_string(m)))
    }

    #[inline]
    pub fn record_map(m: RecordMap) -> Self {
        Value::Record(Rc::new(m))
    }

    #[inline]
    pub fn closure(data: ClosureData) -> Self {
        Value::Closure(Rc::new(data))
    }

    #[inline]
    pub fn variant(tag: Rc<str>, payload: Option<Value>) -> Self {
        Value::Variant(Rc::new(VariantData { tag, payload }))
    }

    #[inline]
    pub fn err(code: impl Into<String>, detail: Option<Value>) -> Self {
        Value::Err(Box::new(ErrData {
            code: code.into(),
            detail,
        }))
    }

    #[inline]
    pub fn err_msg(code: impl Into<String>, msg: impl Into<String>) -> Self {
        Value::Err(Box::new(ErrData {
            code: code.into(),
            detail: Some(Value::from_string(msg.into())),
        }))
    }

    pub fn type_name(&self) -> &'static str {
        match self {
            Value::Int(_) => "int",
            Value::Float(_) => "float",
            Value::Bool(_) => "bool",
            Value::Str(_) => "str",
            Value::Bytes(_) => "bytes",
            Value::Path(_) => "path",
            Value::None => "none",
            Value::List(_) => "list",
            Value::Record(_) => "record",
            Value::Ok(_) => "ok",
            Value::Err(_) => "err",
            Value::Variant(_) => "variant",
            Value::Closure(_) => "fn",
        }
    }

    #[inline]
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) | Value::Path(s) => Some(s.as_ref()),
            _ => None,
        }
    }

    #[inline]
    pub fn as_int(&self) -> Option<i64> {
        match self {
            Value::Int(v) => Some(*v),
            _ => None,
        }
    }

    #[inline]
    pub fn as_float(&self) -> Option<f64> {
        match self {
            Value::Float(v) => Some(*v),
            Value::Int(v) => Some(*v as f64),
            _ => None,
        }
    }

    #[inline]
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn to_json(&self) -> JsonValue {
        match self {
            Value::Int(v) => JsonValue::from(*v),
            Value::Float(v) => serde_json::Number::from_f64(*v)
                .map(JsonValue::Number)
                .unwrap_or(JsonValue::Null),
            Value::Bool(b) => JsonValue::from(*b),
            Value::Str(s) | Value::Path(s) => JsonValue::from(s.as_ref()),
            Value::Bytes(b) => JsonValue::from(base64_encode(b.as_slice())),
            Value::None => JsonValue::Null,
            Value::List(xs) => JsonValue::Array(xs.iter().map(|x| x.to_json()).collect()),
            Value::Record(m) => {
                let mut obj = Map::new();
                for (k, v) in m.iter() {
                    obj.insert(k.to_string(), v.to_json());
                }
                JsonValue::Object(obj)
            }
            Value::Ok(v) => v.to_json(),
            Value::Err(e) => {
                let mut obj = Map::new();
                obj.insert("err".into(), JsonValue::from(e.code.clone()));
                if let Some(d) = &e.detail {
                    obj.insert("detail".into(), d.to_json());
                }
                JsonValue::Object(obj)
            }
            Value::Variant(v) => match &v.payload {
                Some(p) => {
                    let mut obj = Map::new();
                    obj.insert(v.tag.to_string(), p.to_json());
                    JsonValue::Object(obj)
                }
                None => JsonValue::from(v.tag.as_ref()),
            },
            Value::Closure(_) => JsonValue::from("<fn>"),
        }
    }

    pub fn from_json(j: &JsonValue) -> Value {
        match j {
            JsonValue::Null => Value::None,
            JsonValue::Bool(b) => Value::Bool(*b),
            JsonValue::Number(n) => {
                if let Some(i) = n.as_i64() {
                    Value::Int(i)
                } else {
                    Value::Float(n.as_f64().unwrap_or(0.0))
                }
            }
            JsonValue::String(s) => Value::str(s.as_str()),
            JsonValue::Array(arr) => Value::list(arr.iter().map(Value::from_json).collect()),
            JsonValue::Object(obj) => {
                let mut m = BTreeMap::new();
                for (k, v) in obj {
                    m.insert(intern_str(k), Value::from_json(v));
                }
                Value::record_map(RecordMap::Map(m))
            }
        }
    }

    /// Bounded summary for fault snapshots (never explodes context window).
    pub fn compact_summary(&self) -> JsonValue {
        match self {
            Value::Str(s) | Value::Path(s) => {
                let (k, trunc) = truncate_chars(s, 80);
                if trunc > 0 {
                    JsonValue::from(format!("{}...(+{} chars)", k, trunc))
                } else {
                    JsonValue::from(k)
                }
            }
            Value::Bytes(b) => {
                let sl = b.as_slice();
                if sl.len() <= 60 {
                    JsonValue::from(base64_encode(sl))
                } else {
                    JsonValue::from(format!("{}...({} bytes)", base64_encode(&sl[..48]), sl.len()))
                }
            }
            Value::List(xs) => {
                let sample: Vec<JsonValue> = xs.iter().take(3).map(|x| x.compact_summary()).collect();
                if xs.len() > 3 {
                    serde_json::json!({ "len": xs.len(), "head": sample })
                } else {
                    JsonValue::Array(sample)
                }
            }
            Value::Record(m) => {
                let mut obj = Map::new();
                for (k, v) in m.iter().take(6) {
                    obj.insert(k.to_string(), v.compact_summary());
                }
                if m.len() > 6 {
                    obj.insert("_more_keys".into(), JsonValue::from(m.len() - 6));
                }
                JsonValue::Object(obj)
            }
            Value::Variant(v) => match &v.payload {
                Some(p) => {
                    let mut obj = Map::new();
                    obj.insert(v.tag.to_string(), p.compact_summary());
                    JsonValue::Object(obj)
                }
                None => JsonValue::from(v.tag.as_ref()),
            },
            _ => self.to_json(),
        }
    }

    pub fn contains_closure(&self) -> bool {
        match self {
            Value::Closure(_) => true,
            Value::List(xs) => xs.iter().any(|x| x.contains_closure()),
            Value::Record(m) => m.iter().any(|(_, v)| v.contains_closure()),
            Value::Ok(v) => v.contains_closure(),
            Value::Err(e) => e.detail.as_ref().is_some_and(|d| d.contains_closure()),
            Value::Variant(v) => v.payload.as_ref().is_some_and(|p| p.contains_closure()),
            _ => false,
        }
    }

    #[inline]
    pub fn eq_val(&self, other: &Value) -> bool {
        match (self, other) {
            (Value::Int(a), Value::Int(b)) => a == b,
            (Value::Float(a), Value::Float(b)) => a == b,
            (Value::Int(a), Value::Float(b)) => (*a as f64) == *b,
            (Value::Float(a), Value::Int(b)) => *a == (*b as f64),
            (Value::Bool(a), Value::Bool(b)) => a == b,
            (Value::Str(a) | Value::Path(a), Value::Str(b) | Value::Path(b)) => {
                Rc::ptr_eq(a, b) || a.as_ref() == b.as_ref()
            }
            (Value::Bytes(a), Value::Bytes(b)) => {
                Rc::ptr_eq(a, b) || a.as_slice() == b.as_slice()
            }
            (Value::None, Value::None) => true,
            (Value::List(a), Value::List(b)) => {
                Rc::ptr_eq(a, b)
                    || (a.len() == b.len() && a.iter().zip(b.iter()).all(|(x, y)| x.eq_val(y)))
            }
            (Value::Record(a), Value::Record(b)) => {
                Rc::ptr_eq(a, b)
                    || (a.len() == b.len()
                        && a.iter()
                            .all(|(k, v)| b.get_rc(k).map(|bv| v.eq_val(bv)).unwrap_or(false)))
            }
            (Value::Variant(a), Value::Variant(b)) => {
                Rc::ptr_eq(a, b)
                    || ((Rc::ptr_eq(&a.tag, &b.tag) || a.tag.as_ref() == b.tag.as_ref())
                        && match (&a.payload, &b.payload) {
                            (None, None) => true,
                            (Some(pa), Some(pb)) => pa.eq_val(pb),
                            _ => false,
                        })
            }
            _ => false,
        }
    }
}

impl Serialize for Value {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Value::Int(v) => serializer.serialize_i64(*v),
            Value::Float(v) => {
                if v.is_finite() {
                    serializer.serialize_f64(*v)
                } else {
                    serializer.serialize_unit()
                }
            }
            Value::Bool(b) => serializer.serialize_bool(*b),
            Value::Str(s) | Value::Path(s) => serializer.serialize_str(s.as_ref()),
            Value::Bytes(b) => serializer.serialize_str(&base64_encode(b.as_slice())),
            Value::None => serializer.serialize_unit(),
            Value::List(xs) => {
                let mut seq = serializer.serialize_seq(Some(xs.len()))?;
                for x in xs.iter() {
                    seq.serialize_element(x)?;
                }
                seq.end()
            }
            Value::Record(m) => {
                let mut map = serializer.serialize_map(Some(m.len()))?;
                for (k, v) in m.iter() {
                    map.serialize_entry(k.as_ref(), v)?;
                }
                map.end()
            }
            Value::Ok(v) => v.serialize(serializer),
            Value::Err(e) => {
                let len = if e.detail.is_some() { 2 } else { 1 };
                let mut map = serializer.serialize_map(Some(len))?;
                if let Some(d) = &e.detail {
                    map.serialize_entry("detail", d)?;
                }
                map.serialize_entry("err", &e.code)?;
                map.end()
            }
            Value::Variant(v) => match &v.payload {
                Some(p) => {
                    let mut map = serializer.serialize_map(Some(1))?;
                    map.serialize_entry(v.tag.as_ref(), p)?;
                    map.end()
                }
                None => serializer.serialize_str(v.tag.as_ref()),
            },
            Value::Closure(_) => serializer.serialize_str("<fn>"),
        }
    }
}

pub fn resolve_type_alias<'a>(
    mut ty: &'a TypeExpr,
    types: &'a BTreeMap<String, TypeDecl>,
) -> &'a TypeExpr {
    for _ in 0..32 {
        if let TypeExpr::Named(n) = ty {
            if let Some(decl) = types.get(n) {
                ty = &decl.ty;
                continue;
            }
        }
        break;
    }
    ty
}

#[derive(Copy, Clone)]
enum PathSegRef<'a> {
    Root(&'a str),
    Field(&'a PathSegRef<'a>, &'a str),
    Index(&'a PathSegRef<'a>, usize),
}

impl<'a> PathSegRef<'a> {
    #[cold]
    fn format_path(&self) -> String {
        fn write_seg(seg: &PathSegRef<'_>, out: &mut String) {
            match seg {
                PathSegRef::Root(r) => out.push_str(r),
                PathSegRef::Field(parent, f) => {
                    write_seg(parent, out);
                    out.push('.');
                    out.push_str(f);
                }
                PathSegRef::Index(parent, i) => {
                    use std::fmt::Write;
                    write_seg(parent, out);
                    out.push('[');
                    let _ = write!(out, "{}", i);
                    out.push(']');
                }
            }
        }
        let mut s = String::new();
        write_seg(self, &mut s);
        s
    }
}

#[derive(Copy, Clone)]
struct TypeVisit<'a> {
    name: &'a str,
    prev: Option<&'a TypeVisit<'a>>,
}

impl<'a> TypeVisit<'a> {
    #[inline]
    fn contains(&self, name: &str) -> bool {
        let mut cur = Some(self);
        while let Some(node) = cur {
            if node.name == name {
                return true;
            }
            cur = node.prev;
        }
        false
    }
}

pub fn validate_value(
    val: &Value,
    ty: &TypeExpr,
    types: &BTreeMap<String, TypeDecl>,
    field_path: &str,
) -> Result<(), String> {
    let root = PathSegRef::Root(field_path);
    validate_impl::<false>(val, ty, types, &root, None).map(|_| ())
}

pub fn validate_and_coerce_value(
    val: Value,
    ty: &TypeExpr,
    types: &BTreeMap<String, TypeDecl>,
    field_path: &str,
) -> Result<Value, String> {
    let root = PathSegRef::Root(field_path);
    match validate_impl::<true>(&val, ty, types, &root, None)? {
        Some(coerced) => Ok(coerced),
        None => Ok(val),
    }
}

fn validate_impl<'a, const COERCE: bool>(
    val: &Value,
    ty: &'a TypeExpr,
    types: &'a BTreeMap<String, TypeDecl>,
    path: &PathSegRef<'_>,
    visiting: Option<&TypeVisit<'a>>,
) -> Result<Option<Value>, String> {
    match ty {
        TypeExpr::Any => Ok(None),
        TypeExpr::Named(n) => {
            if visiting.is_some_and(|v| v.contains(n.as_str())) {
                return Err(format!("{}: cyclic type definition '{}'", path.format_path(), n));
            }
            if let Some(decl) = types.get(n) {
                let next_vis = TypeVisit {
                    name: n.as_str(),
                    prev: visiting,
                };
                validate_impl::<COERCE>(val, &decl.ty, types, path, Some(&next_vis))
            } else {
                Err(format!("{}: unknown type '{}'", path.format_path(), n))
            }
        }
        TypeExpr::Optional(inner) => {
            if matches!(val, Value::None) {
                Ok(None)
            } else {
                validate_impl::<COERCE>(val, inner, types, path, visiting)
            }
        }
        TypeExpr::Fallible(inner) => match val {
            Value::Ok(v) => match validate_impl::<COERCE>(v, inner, types, path, None)? {
                Some(new_v) if COERCE => Ok(Some(Value::Ok(Box::new(new_v)))),
                _ => Ok(None),
            },
            Value::Err(_) => Ok(None),
            other => validate_impl::<COERCE>(other, inner, types, path, visiting),
        },
        TypeExpr::Int(range) => match val {
            Value::Int(v) => {
                if let Some((lo, hi)) = range {
                    if v < lo || v > hi {
                        return Err(format!(
                            "{}: value {} out of range {}..{}",
                            path.format_path(),
                            v,
                            lo,
                            hi
                        ));
                    }
                }
                Ok(None)
            }
            _ => Err(format!(
                "{}: expected int, got {}",
                path.format_path(),
                val.type_name()
            )),
        },
        TypeExpr::Float => match val {
            Value::Float(_) | Value::Int(_) => Ok(None),
            _ => Err(format!(
                "{}: expected float, got {}",
                path.format_path(),
                val.type_name()
            )),
        },
        TypeExpr::Bool => match val {
            Value::Bool(_) => Ok(None),
            _ => Err(format!(
                "{}: expected bool, got {}",
                path.format_path(),
                val.type_name()
            )),
        },
        TypeExpr::Str(non_empty) => match val {
            Value::Str(s) | Value::Path(s) => {
                if *non_empty && s.is_empty() {
                    Err(format!("{}: expected non_empty str", path.format_path()))
                } else {
                    Ok(None)
                }
            }
            _ => Err(format!(
                "{}: expected str, got {}",
                path.format_path(),
                val.type_name()
            )),
        },
        TypeExpr::Bytes => match val {
            Value::Bytes(_) => Ok(None),
            Value::Str(s) if COERCE => match base64_decode(s.as_ref()) {
                Ok(decoded) => Ok(Some(Value::bytes(decoded))),
                Err(e) => Err(format!("{}: invalid base64 for bytes: {}", path.format_path(), e)),
            },
            _ => Err(format!(
                "{}: expected bytes, got {}",
                path.format_path(),
                val.type_name()
            )),
        },
        TypeExpr::Path => match val {
            Value::Path(_) | Value::Str(_) => Ok(None),
            _ => Err(format!(
                "{}: expected path, got {}",
                path.format_path(),
                val.type_name()
            )),
        },
        TypeExpr::Enum(allowed) => match val.as_str() {
            Some(s) if allowed.iter().any(|a| a == s) => Ok(None),
            Some(s) => Err(format!(
                "{}: '{}' not in enum({})",
                path.format_path(),
                s,
                allowed.join("|")
            )),
            None => Err(format!(
                "{}: expected enum string, got {}",
                path.format_path(),
                val.type_name()
            )),
        },
        TypeExpr::TaggedEnum(variants) => match val {
            Value::Variant(vd) => {
                if let Some(vspec) = variants.iter().find(|v| v.name == vd.tag.as_ref()) {
                    match (&vspec.payload, &vd.payload) {
                        (Some(pty), Some(pval)) => {
                            let seg = PathSegRef::Field(path, vspec.name.as_str());
                            match validate_impl::<COERCE>(pval, pty, types, &seg, None)? {
                                Some(new_p) if COERCE => {
                                    Ok(Some(Value::variant(vd.tag.clone(), Some(new_p))))
                                }
                                _ => Ok(None),
                            }
                        }
                        (None, None) => Ok(None),
                        (Some(_), None) => Err(format!(
                            "{}: variant '{}' requires a payload",
                            path.format_path(),
                            vspec.name
                        )),
                        (None, Some(_)) => Err(format!(
                            "{}: unit variant '{}' does not take a payload",
                            path.format_path(),
                            vspec.name
                        )),
                    }
                } else {
                    let avail: Vec<&str> = variants.iter().map(|v| v.name.as_str()).collect();
                    Err(format!(
                        "{}: unknown variant '{}' (expected one of {})",
                        path.format_path(),
                        vd.tag,
                        avail.join("|")
                    ))
                }
            }
            Value::Str(s) => {
                if let Some(vspec) = variants.iter().find(|v| v.name == s.as_ref()) {
                    if vspec.payload.is_none() {
                        if COERCE {
                            Ok(Some(Value::variant(s.clone(), None)))
                        } else {
                            Ok(None)
                        }
                    } else {
                        Err(format!(
                            "{}: variant '{}' requires a payload",
                            path.format_path(),
                            vspec.name
                        ))
                    }
                } else {
                    let avail: Vec<&str> = variants.iter().map(|v| v.name.as_str()).collect();
                    Err(format!(
                        "{}: unknown variant '{}' (expected one of {})",
                        path.format_path(),
                        s,
                        avail.join("|")
                    ))
                }
            }
            Value::Record(m) if m.len() == 1 => {
                let (k, pval) = m.iter().next().unwrap();
                if let Some(vspec) = variants.iter().find(|v| v.name == k.as_ref()) {
                    if let Some(pty) = &vspec.payload {
                        let seg = PathSegRef::Field(path, vspec.name.as_str());
                        let coerced = validate_impl::<COERCE>(pval, pty, types, &seg, None)?;
                        if COERCE {
                            let new_p = coerced.unwrap_or_else(|| pval.clone());
                            Ok(Some(Value::variant(k.clone(), Some(new_p))))
                        } else {
                            Ok(None)
                        }
                    } else {
                        Err(format!(
                            "{}: unit variant '{}' does not take a payload",
                            path.format_path(),
                            vspec.name
                        ))
                    }
                } else {
                    let avail: Vec<&str> = variants.iter().map(|v| v.name.as_str()).collect();
                    Err(format!(
                        "{}: unknown variant '{}' (expected one of {})",
                        path.format_path(),
                        k,
                        avail.join("|")
                    ))
                }
            }
            _ => Err(format!(
                "{}: expected tagged enum variant, got {}",
                path.format_path(),
                val.type_name()
            )),
        },
        TypeExpr::List(inner) => match val {
            Value::List(xs) => {
                if xs.is_empty() || matches!(inner.as_ref(), TypeExpr::Any) {
                    return Ok(None);
                }
                // Hoist type-alias resolution once per list instead of re-looking up BTreeMap per element.
                let mut cur_ty = inner.as_ref();
                let mut seen_names: Vec<&str> = Vec::new();
                while let TypeExpr::Named(n) = cur_ty {
                    if seen_names.contains(&n.as_str()) {
                        let seg0 = PathSegRef::Index(path, 0);
                        return Err(format!("{}: cyclic type definition '{}'", seg0.format_path(), n));
                    }
                    seen_names.push(n.as_str());
                    if let Some(decl) = types.get(n) {
                        cur_ty = &decl.ty;
                    } else {
                        let seg0 = PathSegRef::Index(path, 0);
                        return Err(format!("{}: unknown type '{}'", seg0.format_path(), n));
                    }
                }
                if matches!(cur_ty, TypeExpr::Any) {
                    return Ok(None);
                }

                // Fast path for homogeneous lists of shaped/inline records (e.g., 78k lexer Tokens):
                // cache field-name -> slot index mapping keyed by shared `Rc<[Rc<str>]>` shape identity.
                if let TypeExpr::Record(fields) = cur_ty {
                    let mut cached_keys: Option<Rc<[Rc<str>]>> = None;
                    let mut cached_plan: Vec<Option<usize>> = Vec::new();
                    let mut out: Option<Vec<Value>> = None;

                    for (i, x) in xs.iter().enumerate() {
                        let seg = PathSegRef::Index(path, i);
                        let coerced = match x {
                            Value::Record(m) => match &**m {
                                RecordMap::Shaped { keys, vals } => {
                                    let hit = cached_keys
                                        .as_ref()
                                        .is_some_and(|ck| Rc::ptr_eq(ck, keys));
                                    if !hit {
                                        cached_plan.clear();
                                        cached_plan.reserve(fields.len());
                                        for (fname, _) in fields {
                                            let pos = keys
                                                .iter()
                                                .position(|k| k.as_ref() == fname.as_str());
                                            cached_plan.push(pos);
                                        }
                                        cached_keys = Some(Rc::clone(keys));
                                    }
                                    validate_record_vals::<COERCE>(
                                        m,
                                        vals.as_slice(),
                                        fields,
                                        &cached_plan,
                                        types,
                                        &seg,
                                    )?
                                }
                                RecordMap::Inline4 { keys, vals } => {
                                    let hit = cached_keys
                                        .as_ref()
                                        .is_some_and(|ck| Rc::ptr_eq(ck, keys));
                                    if !hit {
                                        cached_plan.clear();
                                        cached_plan.reserve(fields.len());
                                        for (fname, _) in fields {
                                            let pos = keys
                                                .iter()
                                                .position(|k| k.as_ref() == fname.as_str());
                                            cached_plan.push(pos);
                                        }
                                        cached_keys = Some(Rc::clone(keys));
                                    }
                                    validate_record_vals::<COERCE>(
                                        m,
                                        &vals[..keys.len()],
                                        fields,
                                        &cached_plan,
                                        types,
                                        &seg,
                                    )?
                                }
                                RecordMap::Map(_) => {
                                    validate_impl::<COERCE>(x, cur_ty, types, &seg, None)?
                                }
                            },
                            _ => {
                                return Err(format!(
                                    "{}: expected record, got {}",
                                    seg.format_path(),
                                    x.type_name()
                                ));
                            }
                        };
                        if COERCE {
                            if let Some(new_x) = coerced {
                                let vec = out.get_or_insert_with(|| xs[..i].to_vec());
                                vec.push(new_x);
                            } else if let Some(vec) = out.as_mut() {
                                vec.push(x.clone());
                            }
                        }
                    }
                    return if COERCE {
                        Ok(out.map(Value::list))
                    } else {
                        Ok(None)
                    };
                }

                let mut out: Option<Vec<Value>> = None;
                for (i, x) in xs.iter().enumerate() {
                    let seg = PathSegRef::Index(path, i);
                    let coerced = validate_impl::<COERCE>(x, cur_ty, types, &seg, None)?;
                    if COERCE {
                        if let Some(new_x) = coerced {
                            let vec = out.get_or_insert_with(|| xs[..i].to_vec());
                            vec.push(new_x);
                        } else if let Some(vec) = out.as_mut() {
                            vec.push(x.clone());
                        }
                    }
                }
                if COERCE {
                    Ok(out.map(Value::list))
                } else {
                    Ok(None)
                }
            }
            _ => Err(format!(
                "{}: expected list, got {}",
                path.format_path(),
                val.type_name()
            )),
        },
        TypeExpr::Map(_k, v_ty) => match val {
            Value::Record(m) => {
                if matches!(v_ty.as_ref(), TypeExpr::Any) {
                    return Ok(None);
                }
                let mut out: Option<BTreeMap<Rc<str>, Value>> = None;
                for (idx, (k, v)) in m.iter().enumerate() {
                    let seg = PathSegRef::Field(path, k.as_ref());
                    let coerced = validate_impl::<COERCE>(v, v_ty, types, &seg, None)?;
                    if COERCE {
                        if let Some(new_v) = coerced {
                            let map = out.get_or_insert_with(|| {
                                m.iter()
                                    .take(idx)
                                    .map(|(pk, pv)| (pk.clone(), pv.clone()))
                                    .collect()
                            });
                            map.insert(k.clone(), new_v);
                        } else if let Some(map) = out.as_mut() {
                            map.insert(k.clone(), v.clone());
                        }
                    }
                }
                if COERCE {
                    Ok(out.map(|map| Value::record_map(RecordMap::Map(map))))
                } else {
                    Ok(None)
                }
            }
            _ => Err(format!(
                "{}: expected map/record, got {}",
                path.format_path(),
                val.type_name()
            )),
        },
        TypeExpr::Record(fields) => match val {
            Value::Record(m) => {
                let mut updates: Vec<(&str, Value)> = Vec::new();
                for (fname, fty) in fields {
                    match m.get(fname) {
                        Some(v) => {
                            let seg = PathSegRef::Field(path, fname.as_str());
                            let coerced = validate_impl::<COERCE>(v, fty, types, &seg, None)?;
                            if COERCE {
                                if let Some(new_v) = coerced {
                                    updates.push((fname.as_str(), new_v));
                                }
                            }
                        }
                        None => {
                            if !matches!(resolve_type_alias(fty, types), TypeExpr::Optional(_)) {
                                return Err(format!(
                                    "{}: missing required field '{}'",
                                    path.format_path(),
                                    fname
                                ));
                            }
                        }
                    }
                }
                if COERCE && !updates.is_empty() {
                    let mut cloned = (**m).clone();
                    for (fname, new_v) in updates {
                        cloned.insert(intern_str(fname), new_v);
                    }
                    Ok(Some(Value::record_map(cloned)))
                } else {
                    Ok(None)
                }
            }
            _ => Err(format!(
                "{}: expected record, got {}",
                path.format_path(),
                val.type_name()
            )),
        },
    }
}

#[inline]
fn validate_record_vals<const COERCE: bool>(
    m: &RecordMap,
    vals: &[Value],
    fields: &[(String, TypeExpr)],
    plan: &[Option<usize>],
    types: &BTreeMap<String, TypeDecl>,
    path: &PathSegRef<'_>,
) -> Result<Option<Value>, String> {
    let mut updates: Option<Vec<(&str, Value)>> = None;
    for (&slot_opt, (fname, fty)) in plan.iter().zip(fields.iter()) {
        match slot_opt {
            Some(idx) => {
                let v = &vals[idx];
                // Ultra-fast inline checks for the most common uncoerced primitive fields.
                let fast_ok = match fty {
                    TypeExpr::Any => true,
                    TypeExpr::Int(None) => matches!(v, Value::Int(_)),
                    TypeExpr::Str(false) => matches!(v, Value::Str(_) | Value::Path(_)),
                    TypeExpr::Bytes => matches!(v, Value::Bytes(_)),
                    TypeExpr::Bool => matches!(v, Value::Bool(_)),
                    TypeExpr::Path => matches!(v, Value::Path(_) | Value::Str(_)),
                    TypeExpr::Float => matches!(v, Value::Float(_) | Value::Int(_)),
                    TypeExpr::Optional(inner) => match v {
                        Value::None => true,
                        Value::Int(_) if matches!(inner.as_ref(), TypeExpr::Int(None)) => true,
                        Value::Str(_) | Value::Path(_)
                            if matches!(inner.as_ref(), TypeExpr::Str(false)) =>
                        {
                            true
                        }
                        Value::Bytes(_) if matches!(inner.as_ref(), TypeExpr::Bytes) => true,
                        Value::Bool(_) if matches!(inner.as_ref(), TypeExpr::Bool) => true,
                        _ => false,
                    },
                    _ => false,
                };
                if fast_ok {
                    continue;
                }
                let seg = PathSegRef::Field(path, fname.as_str());
                let coerced = validate_impl::<COERCE>(v, fty, types, &seg, None)?;
                if COERCE {
                    if let Some(new_v) = coerced {
                        updates.get_or_insert_with(Vec::new).push((fname.as_str(), new_v));
                    }
                }
            }
            None => {
                if !matches!(resolve_type_alias(fty, types), TypeExpr::Optional(_)) {
                    return Err(format!(
                        "{}: missing required field '{}'",
                        path.format_path(),
                        fname
                    ));
                }
            }
        }
    }
    if COERCE {
        if let Some(upd) = updates {
            let mut cloned = m.clone();
            for (fname, new_v) in upd {
                cloned.insert(intern_str(fname), new_v);
            }
            return Ok(Some(Value::record_map(cloned)));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::{
        BinOp, Block, Expr, ExprKind, FnDecl, Module, TypeExpr, UnaryOp, decode_bootstrap_bin,
        encode_bootstrap_bin,
    };
    use crate::diag::Span;

    #[test]
    fn test_base64_rfc4648_vectors_and_strict_rejects() {
        let vectors: &[(&[u8], &str)] = &[
            (b"", ""),
            (b"f", "Zg=="),
            (b"fo", "Zm8="),
            (b"foo", "Zm9v"),
            (b"foob", "Zm9vYg=="),
            (b"fooba", "Zm9vYmE="),
            (b"foobar", "Zm9vYmFy"),
            (&[0x00, 0x01, 0x02, 0xfd, 0xfe, 0xff], "AAEC/f7/"),
        ];
        for (raw, expected) in vectors {
            assert_eq!(base64_encode(raw), *expected);
            assert_eq!(base64_decode(expected).unwrap(), *raw);
        }

        // Strict rejections
        for bad in [
            "A",
            "AB",
            "ABC",
            "====",
            "A===",
            "AB=C",
            "AA==AAAA",
            "AB==",     // non-zero 4-bit padding
            "AAB=",     // non-zero 2-bit padding
            "SGVs bG8=", // whitespace
            "SGVs-G8=", // URL-safe char
            "SGVs_G8=", // URL-safe char
            "SGVs!G8=", // illegal char
            "Zm9v\n",
        ] {
            assert!(
                base64_decode(bad).is_err(),
                "expected base64_decode({:?}) to fail",
                bad
            );
        }
    }

    #[test]
    fn test_bytes_view_zero_copy_and_perceus_in_place_vs_cow() {
        let orig = Rc::new(BytesView::from_vec(vec![10, 20, 30, 40, 50, 60]));
        let s1 = Rc::new(orig.slice_view(1, 5));
        let s2 = Rc::new(s1.slice_view(1, 3));
        assert!(Rc::ptr_eq(&orig.buf, &s1.buf));
        assert!(Rc::ptr_eq(&orig.buf, &s2.buf));
        assert_eq!(s1.as_slice(), &[20, 30, 40, 50]);
        assert_eq!(s2.as_slice(), &[30, 40]);

        // Perceus rc == 1 in-place set
        let mut unique = Rc::new(BytesView::from_vec(vec![1, 2, 3]));
        let buf_ptr_before = unique.buf.as_ptr();
        let rc_buf_before = Rc::clone(&unique.buf);
        drop(rc_buf_before);
        bytes_set_in_place(&mut unique, 1, 99);
        assert_eq!(unique.as_slice(), &[1, 99, 3]);
        assert_eq!(unique.buf.as_ptr(), buf_ptr_before);

        // Shared backing buffer COW on set (only copies visible slice)
        let mut s1_mut = s1;
        bytes_set_in_place(&mut s1_mut, 0, 77);
        assert_eq!(s1_mut.as_slice(), &[77, 30, 40, 50]);
        assert_eq!(s1_mut.start, 0);
        assert_eq!(s1_mut.buf.len(), 4);
        assert_eq!(orig.as_slice(), &[10, 20, 30, 40, 50, 60]);
        assert!(!Rc::ptr_eq(&orig.buf, &s1_mut.buf));

        // Perceus rc == 1 in-place push at tail
        let mut grow = Rc::new(BytesView::from_vec(Vec::with_capacity(8)));
        let grow_buf_ptr = grow.buf.as_ptr();
        bytes_push_in_place(&mut grow, 5);
        bytes_push_in_place(&mut grow, 6);
        assert_eq!(grow.as_slice(), &[5, 6]);
        assert_eq!(grow.buf.as_ptr(), grow_buf_ptr);

        // Shared push triggers COW without mutating snapshot
        let snap = Rc::clone(&grow);
        bytes_push_in_place(&mut grow, 7);
        assert_eq!(grow.as_slice(), &[5, 6, 7]);
        assert_eq!(snap.as_slice(), &[5, 6]);

        // Perceus rc == 1 pop shrinks in-place
        let mut popper = Rc::new(BytesView::from_vec(vec![11, 22, 33]));
        let pop_ptr = popper.buf.as_ptr();
        assert_eq!(bytes_pop_in_place(&mut popper), Some(33));
        assert_eq!(popper.as_slice(), &[11, 22]);
        assert_eq!(popper.buf.as_ptr(), pop_ptr);
        assert_eq!(popper.buf.len(), 2);

        // Shared pop is O(1) zero-copy on backing buffer
        let pop_snap = Rc::clone(&popper);
        assert_eq!(bytes_pop_in_place(&mut popper), Some(22));
        assert_eq!(popper.as_slice(), &[11]);
        assert_eq!(pop_snap.as_slice(), &[11, 22]);
        assert!(Rc::ptr_eq(&popper.buf, &pop_snap.buf));

        // Concat in-place when unique at tail
        let mut lhs = Rc::new(BytesView::from_vec(Vec::with_capacity(8)));
        bytes_push_in_place(&mut lhs, 1);
        let lhs_ptr = lhs.buf.as_ptr();
        let rhs = Rc::new(BytesView::from_vec(vec![2, 3]));
        let combined = bytes_concat(lhs, rhs);
        assert_eq!(combined.as_slice(), &[1, 2, 3]);
        assert_eq!(combined.buf.as_ptr(), lhs_ptr);
    }

    #[test]
    fn test_bytes_value_serde_eq_ord_and_coercion() {
        let a = Value::bytes(b"Hello".to_vec());
        let b = Value::bytes_view(BytesView::from_vec(b"xxHelloyy".to_vec()).slice_view(2, 7));
        assert_eq!(a, b);
        assert_ne!(a, Value::str("SGVsbG8="));
        assert_eq!(a.to_display_string(), "SGVsbG8=");
        assert_eq!(serde_json::to_string(&a).unwrap(), "\"SGVsbG8=\"");
        assert_eq!(a.to_json(), JsonValue::String("SGVsbG8=".into()));

        // Unsigned lexicographical ordering
        let lo = BytesView::from_vec(vec![0x00, 0x7f]);
        let hi = BytesView::from_vec(vec![0x00, 0x80]);
        assert!(lo < hi);

        let types = BTreeMap::new();
        assert!(validate_value(&a, &TypeExpr::Bytes, &types, "x").is_ok());
        assert!(validate_value(&Value::str("SGVsbG8="), &TypeExpr::Bytes, &types, "x").is_err());

        let coerced =
            validate_and_coerce_value(Value::str("SGVsbG8="), &TypeExpr::Bytes, &types, "x")
                .unwrap();
        assert_eq!(coerced, a);
        assert!(
            validate_and_coerce_value(Value::str("not!!b64"), &TypeExpr::Bytes, &types, "x")
                .is_err()
        );
    }

    #[test]
    fn test_ast_serde_and_bin_codec_v011() {
        assert_eq!(TypeExpr::Bytes.display_compact(), "bytes");
        assert_eq!(serde_json::to_string(&TypeExpr::Bytes).unwrap(), "\"Bytes\"");
        assert_eq!(serde_json::to_string(&UnaryOp::BitNot).unwrap(), "\"BitNot\"");
        for (op, expected) in [
            (BinOp::BitAnd, "\"BitAnd\""),
            (BinOp::BitOr, "\"BitOr\""),
            (BinOp::BitXor, "\"BitXor\""),
            (BinOp::Shl, "\"Shl\""),
            (BinOp::Shr, "\"Shr\""),
        ] {
            assert_eq!(serde_json::to_string(&op).unwrap(), expected);
        }

        let sp = Span::default();
        let expr = Expr {
            kind: ExprKind::Binary {
                op: BinOp::BitOr,
                left: Box::new(Expr {
                    kind: ExprKind::Binary {
                        op: BinOp::Shl,
                        left: Box::new(Expr {
                            kind: ExprKind::Unary {
                                op: UnaryOp::BitNot,
                                expr: Box::new(Expr { kind: ExprKind::Int(1), span: sp }),
                            },
                            span: sp,
                        }),
                        right: Box::new(Expr { kind: ExprKind::Int(2), span: sp }),
                    },
                    span: sp,
                }),
                right: Box::new(Expr {
                    kind: ExprKind::Binary {
                        op: BinOp::BitXor,
                        left: Box::new(Expr {
                            kind: ExprKind::Binary {
                                op: BinOp::BitAnd,
                                left: Box::new(Expr { kind: ExprKind::Int(7), span: sp }),
                                right: Box::new(Expr { kind: ExprKind::Int(3), span: sp }),
                            },
                            span: sp,
                        }),
                        right: Box::new(Expr {
                            kind: ExprKind::Binary {
                                op: BinOp::Shr,
                                left: Box::new(Expr { kind: ExprKind::Int(8), span: sp }),
                                right: Box::new(Expr { kind: ExprKind::Int(1), span: sp }),
                            },
                            span: sp,
                        }),
                    },
                    span: sp,
                }),
            },
            span: sp,
        };
        let m = Module {
            file: "test.dado".into(),
            uses: vec![],
            types: vec![],
            fns: vec![FnDecl {
                name: "f".into(),
                params: vec![("b".into(), TypeExpr::Bytes)],
                ret_ty: Some(TypeExpr::Int(None)),
                body: Block { stmts: vec![], tail: Some(Box::new(expr)), span: sp },
                span: sp,
            }],
            cells: vec![],
            wires: vec![],
        };
        let mut mods = BTreeMap::new();
        mods.insert("test.dado".into(), m);
        let blob = encode_bootstrap_bin("test.dado", &mods);
        let (entry, decoded) = decode_bootstrap_bin(&blob).unwrap();
        assert_eq!(entry, "test.dado");
        assert_eq!(decoded["test.dado"].fns[0].params[0].1, TypeExpr::Bytes);
    }
}
