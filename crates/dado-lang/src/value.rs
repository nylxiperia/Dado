use crate::ast::{EnumVariant, TypeDecl, TypeExpr};
use crate::diag::truncate_chars;
use serde::ser::{SerializeMap, SerializeSeq};
use serde::{Serialize, Serializer};
use serde_json::{Map, Value as JsonValue};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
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

#[derive(Debug, Clone)]
pub struct HandleData {
    pub tag: Rc<str>,
    pub id: u64,
    pub closed: std::cell::Cell<bool>,
}

/// One-shot linear delimited continuation payload for algebraic effect handlers.
/// Holds the type-erased suspended VM stack slice (`SuspendedCont`) inside `state`.
pub struct ContData {
    pub handler_id: u64,
    pub handler_desc_id: u32,
    pub ret_ty: Option<TypeExpr>,
    pub used: std::cell::Cell<bool>,
    pub state: std::cell::RefCell<Option<Box<dyn std::any::Any>>>,
}

impl std::fmt::Debug for ContData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ContData")
            .field("handler_id", &self.handler_id)
            .field("handler_desc_id", &self.handler_desc_id)
            .field("used", &self.used.get())
            .finish()
    }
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
    Handle(Rc<HandleData>),
    Cont(Rc<ContData>),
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
            Value::Handle(h) => {
                if h.closed.get() {
                    format!("<handle:{}#{}:closed>", h.tag, h.id)
                } else {
                    format!("<handle:{}#{}>", h.tag, h.id)
                }
            }
            Value::Cont(_) => "<continuation>".into(),
            other => other.to_json().to_string(),
        }
    }

    #[inline]
    pub fn handle(tag: impl AsRef<str>, id: u64) -> Self {
        Value::Handle(Rc::new(HandleData {
            tag: intern_str(tag.as_ref()),
            id,
            closed: std::cell::Cell::new(false),
        }))
    }

    #[inline]
    pub fn handle_with_closed(tag: impl AsRef<str>, id: u64, closed: bool) -> Self {
        Value::Handle(Rc::new(HandleData {
            tag: intern_str(tag.as_ref()),
            id,
            closed: std::cell::Cell::new(closed),
        }))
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
            Value::Handle(_) => "handle",
            Value::Cont(_) => "continuation",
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
            Value::Handle(_) => JsonValue::from(self.to_display_string()),
            Value::Cont(_) => JsonValue::from("<continuation>"),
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
        let mut stack: Vec<&Value> = vec![self];
        while let Some(cur) = stack.pop() {
            match cur {
                Value::Closure(_) => return true,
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
                _ => {}
            }
        }
        false
    }

    #[inline]
    pub fn contains_handle(&self) -> bool {
        contains_handle(self)
    }

    #[inline]
    pub fn contains_cont(&self) -> bool {
        contains_cont(self)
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
            (Value::Handle(a), Value::Handle(b)) => {
                Rc::ptr_eq(a, b)
                    || (a.id == b.id
                        && (Rc::ptr_eq(&a.tag, &b.tag) || a.tag.as_ref() == b.tag.as_ref()))
            }
            (Value::Cont(a), Value::Cont(b)) => Rc::ptr_eq(a, b),
            _ => false,
        }
    }
}

/// Iteratively checks whether `val` contains any opaque `Value::Handle` (including closure captures).
pub fn contains_handle(val: &Value) -> bool {
    let mut stack: Vec<&Value> = vec![val];
    while let Some(cur) = stack.pop() {
        match cur {
            Value::Handle(_) => return true,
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
    false
}

/// Iteratively checks whether `val` contains any one-shot effect continuation `Value::Cont`
/// (including nested containers, error details, and closure captures).
pub fn contains_cont(val: &Value) -> bool {
    let mut stack: Vec<&Value> = vec![val];
    while let Some(cur) = stack.pop() {
        match cur {
            Value::Cont(_) => return true,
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
    false
}

const MAX_MOCK_HANDLE_DECODE_DEPTH: usize = 128;

fn decode_mock_handle_json_depth(v: Value, depth: usize) -> Result<Value, String> {
    if depth > MAX_MOCK_HANDLE_DECODE_DEPTH {
        return Err(format!(
            "mock handle JSON exceeds maximum nesting depth ({})",
            MAX_MOCK_HANDLE_DECODE_DEPTH
        ));
    }
    match v {
        Value::Record(m) => {
            if let Some(hv) = m.get("$handle") {
                if m.len() != 1 {
                    return Err("mock '$handle' object must not contain sibling keys".into());
                }
                let Value::Record(inner) = hv else {
                    return Err(
                        "mock '$handle' value must be an object {\"tag\": \"...\", \"id\": N}"
                            .into(),
                    );
                };
                let Some(tag) = inner.get("tag").and_then(|x| x.as_str()) else {
                    return Err("mock '$handle.tag' must be a non-empty string".into());
                };
                if tag.is_empty() {
                    return Err("mock '$handle.tag' must be a non-empty string".into());
                }
                let Some(id) = inner.get("id").and_then(|x| x.as_int()) else {
                    return Err("mock '$handle.id' must be a non-negative integer".into());
                };
                if id < 0 {
                    return Err(format!(
                        "mock '$handle.id' must be a non-negative integer, got {}",
                        id
                    ));
                }
                let closed = match inner.get("closed") {
                    None => false,
                    Some(Value::Bool(b)) => *b,
                    Some(other) => {
                        return Err(format!(
                            "mock '$handle.closed' must be a boolean, got {}",
                            other.type_name()
                        ));
                    }
                };
                return Ok(Value::handle_with_closed(tag, id as u64, closed));
            }
            let mut out = BTreeMap::new();
            for (k, fv) in m.iter() {
                out.insert(k.clone(), decode_mock_handle_json_depth(fv.clone(), depth + 1)?);
            }
            Ok(Value::record_map(RecordMap::Map(out)))
        }
        Value::List(xs) => {
            let mut items = Vec::with_capacity(xs.len());
            for x in xs.iter() {
                items.push(decode_mock_handle_json_depth(x.clone(), depth + 1)?);
            }
            Ok(Value::list(items))
        }
        Value::Ok(inner) => Ok(Value::Ok(Box::new(decode_mock_handle_json_depth(
            *inner,
            depth + 1,
        )?))),
        Value::Err(e) => {
            let detail = match e.detail {
                Some(d) => Some(decode_mock_handle_json_depth(d, depth + 1)?),
                None => None,
            };
            Ok(Value::Err(Box::new(ErrData { code: e.code, detail })))
        }
        Value::Variant(vd) => {
            let payload = match &vd.payload {
                Some(p) => Some(decode_mock_handle_json_depth(p.clone(), depth + 1)?),
                None => None,
            };
            Ok(Value::variant(vd.tag.clone(), payload))
        }
        other => Ok(other),
    }
}

/// Recursively decodes mock-fixture JSON objects of the form
/// `{"$handle": {"tag": "Tag", "id": N, "closed"?: bool}}` into `Value::Handle`.
/// Rejects malformed `$handle` specs with a descriptive error rather than silently degrading.
/// Intended exclusively for `dado test --mock-cap` (`RunMode::TestMock`).
pub fn decode_mock_handle_json(v: Value) -> Result<Value, String> {
    decode_mock_handle_json_depth(v, 0)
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
            Value::Handle(_) => Err(serde::ser::Error::custom(
                "ISO005: opaque handle cannot be serialized or cross isolation boundary",
            )),
            Value::Cont(_) => Err(serde::ser::Error::custom(
                "EFF003: effect continuation cannot cross isolation boundary or be serialized",
            )),
        }
    }
}

pub const MAX_TYPE_EXPAND_DEPTH: usize = 32;

/// Substitute type variables (`TypeExpr::Named(n)`) with concrete type arguments according to `subst`.
pub fn substitute_type_expr(ty: &TypeExpr, subst: &HashMap<String, TypeExpr>) -> TypeExpr {
    if subst.is_empty() {
        return ty.clone();
    }
    match ty {
        TypeExpr::Named(n) => subst
            .get(n)
            .cloned()
            .unwrap_or_else(|| TypeExpr::Named(n.clone())),
        TypeExpr::App(name, args) => {
            let new_args = args.iter().map(|a| substitute_type_expr(a, subst)).collect();
            let new_name = match subst.get(name) {
                Some(TypeExpr::Named(target)) => target.clone(),
                _ => name.clone(),
            };
            TypeExpr::App(new_name, new_args)
        }
        TypeExpr::List(inner) => TypeExpr::List(Box::new(substitute_type_expr(inner, subst))),
        TypeExpr::Map(k, v) => TypeExpr::Map(
            Box::new(substitute_type_expr(k, subst)),
            Box::new(substitute_type_expr(v, subst)),
        ),
        TypeExpr::Record(fs) => TypeExpr::Record(
            fs.iter()
                .map(|(k, v)| (k.clone(), substitute_type_expr(v, subst)))
                .collect(),
        ),
        TypeExpr::Optional(inner) => {
            TypeExpr::Optional(Box::new(substitute_type_expr(inner, subst)))
        }
        TypeExpr::Fallible(inner) => {
            TypeExpr::Fallible(Box::new(substitute_type_expr(inner, subst)))
        }
        TypeExpr::TaggedEnum(vs) => TypeExpr::TaggedEnum(
            vs.iter()
                .map(|v| EnumVariant {
                    name: v.name.clone(),
                    payload: v.payload.as_ref().map(|p| substitute_type_expr(p, subst)),
                })
                .collect(),
        ),
        other => other.clone(),
    }
}

/// Instantiate a generic type application `Name<arg1, arg2, ...>` using `types`.
pub fn instantiate_type_app(
    name: &str,
    args: &[TypeExpr],
    types: &BTreeMap<String, TypeDecl>,
) -> Result<TypeExpr, String> {
    let Some(td) = types.get(name) else {
        return Err(format!(
            "unknown type '{}'",
            crate::loader::Program::short_sym_name(name)
        ));
    };
    if td.type_params.len() != args.len() {
        return Err(format!(
            "type '{}' expects {} type argument(s), got {}",
            crate::loader::Program::short_sym_name(name),
            td.type_params.len(),
            args.len()
        ));
    }
    let mut subst = HashMap::with_capacity(td.type_params.len());
    for (p, a) in td.type_params.iter().zip(args.iter()) {
        subst.insert(p.clone(), a.clone());
    }
    Ok(substitute_type_expr(&td.ty, &subst))
}

pub fn resolve_type_alias<'a>(
    mut ty: &'a TypeExpr,
    types: &'a BTreeMap<String, TypeDecl>,
) -> &'a TypeExpr {
    for _ in 0..MAX_TYPE_EXPAND_DEPTH {
        if let TypeExpr::Named(n) = ty {
            if let Some(decl) = types.get(n) {
                if decl.type_params.is_empty() {
                    ty = &decl.ty;
                    continue;
                }
            }
        }
        break;
    }
    ty
}

/// Resolve both plain aliases (`Named`) and generic instantiations (`App`) up to `MAX_TYPE_EXPAND_DEPTH`.
/// Zero-allocation (`Cow::Borrowed`) when no generic `App` is expanded.
pub fn resolve_type_cow<'a>(
    ty: &'a TypeExpr,
    types: &'a BTreeMap<String, TypeDecl>,
) -> Cow<'a, TypeExpr> {
    let mut cur: Cow<'a, TypeExpr> = Cow::Borrowed(ty);
    for _ in 0..MAX_TYPE_EXPAND_DEPTH {
        match cur.as_ref() {
            TypeExpr::Named(n) => {
                if let Some(decl) = types.get(n) {
                    if decl.type_params.is_empty() {
                        cur = Cow::Borrowed(&decl.ty);
                        continue;
                    }
                }
                break;
            }
            TypeExpr::App(name, args) => {
                if let Ok(inst) = instantiate_type_app(name, args, types) {
                    cur = Cow::Owned(inst);
                    continue;
                }
                break;
            }
            _ => break,
        }
    }
    cur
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
    validate_impl::<false>(val, ty, types, &root, None, 0).map(|_| ())
}

pub fn validate_and_coerce_value(
    val: Value,
    ty: &TypeExpr,
    types: &BTreeMap<String, TypeDecl>,
    field_path: &str,
) -> Result<Value, String> {
    let root = PathSegRef::Root(field_path);
    match validate_impl::<true>(&val, ty, types, &root, None, 0)? {
        Some(coerced) => Ok(coerced),
        None => Ok(val),
    }
}

fn validate_impl<const COERCE: bool>(
    val: &Value,
    ty: &TypeExpr,
    types: &BTreeMap<String, TypeDecl>,
    path: &PathSegRef<'_>,
    visiting: Option<&TypeVisit<'_>>,
    expand_depth: usize,
) -> Result<Option<Value>, String> {
    match ty {
        TypeExpr::Any => Ok(None),
        TypeExpr::Named(n) => {
            if expand_depth >= MAX_TYPE_EXPAND_DEPTH {
                return Err(format!(
                    "{}: type expansion depth exceeded for '{}' (possible infinite type expansion)",
                    path.format_path(),
                    crate::loader::Program::short_sym_name(n)
                ));
            }
            if visiting.is_some_and(|v| v.contains(n.as_str())) {
                return Err(format!("{}: cyclic type definition '{}'", path.format_path(), n));
            }
            if let Some(decl) = types.get(n) {
                if !decl.type_params.is_empty() {
                    return Err(format!(
                        "{}: generic type '{}' requires {} type argument(s)",
                        path.format_path(),
                        crate::loader::Program::short_sym_name(n),
                        decl.type_params.len()
                    ));
                }
                let next_vis = TypeVisit {
                    name: n.as_str(),
                    prev: visiting,
                };
                validate_impl::<COERCE>(val, &decl.ty, types, path, Some(&next_vis), expand_depth + 1)
            } else {
                Err(format!("{}: unknown type '{}'", path.format_path(), n))
            }
        }
        TypeExpr::App(name, args) => {
            if expand_depth >= MAX_TYPE_EXPAND_DEPTH {
                return Err(format!(
                    "{}: type expansion depth exceeded for '{}' (possible infinite type expansion)",
                    path.format_path(),
                    crate::loader::Program::short_sym_name(name)
                ));
            }
            let instantiated = instantiate_type_app(name, args, types)
                .map_err(|e| format!("{}: {}", path.format_path(), e))?;
            validate_impl::<COERCE>(val, &instantiated, types, path, None, expand_depth + 1)
        }
        TypeExpr::Optional(inner) => {
            if matches!(val, Value::None) {
                Ok(None)
            } else {
                validate_impl::<COERCE>(val, inner, types, path, visiting, expand_depth)
            }
        }
        TypeExpr::Fallible(inner) => match val {
            Value::Ok(v) => match validate_impl::<COERCE>(v, inner, types, path, None, 0)? {
                Some(new_v) if COERCE => Ok(Some(Value::Ok(Box::new(new_v)))),
                _ => Ok(None),
            },
            Value::Err(_) => Ok(None),
            other => validate_impl::<COERCE>(other, inner, types, path, visiting, expand_depth),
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
                            match validate_impl::<COERCE>(pval, pty, types, &seg, None, 0)? {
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
                        let coerced = validate_impl::<COERCE>(pval, pty, types, &seg, None, 0)?;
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
                // Hoist type-alias / generic instantiation once per list instead of per element.
                let mut cur_ty: Cow<'_, TypeExpr> = Cow::Borrowed(inner.as_ref());
                let mut seen_names: Vec<String> = Vec::new();
                let mut list_expand_depth = 0usize;
                loop {
                    match cur_ty.as_ref() {
                        TypeExpr::Named(n) => {
                            if list_expand_depth >= MAX_TYPE_EXPAND_DEPTH {
                                let seg0 = PathSegRef::Index(path, 0);
                                return Err(format!(
                                    "{}: type expansion depth exceeded for '{}' (possible infinite type expansion)",
                                    seg0.format_path(),
                                    crate::loader::Program::short_sym_name(n)
                                ));
                            }
                            if seen_names.iter().any(|s| s == n) {
                                let seg0 = PathSegRef::Index(path, 0);
                                return Err(format!(
                                    "{}: cyclic type definition '{}'",
                                    seg0.format_path(),
                                    n
                                ));
                            }
                            seen_names.push(n.clone());
                            if let Some(decl) = types.get(n) {
                                if !decl.type_params.is_empty() {
                                    let seg0 = PathSegRef::Index(path, 0);
                                    return Err(format!(
                                        "{}: generic type '{}' requires {} type argument(s)",
                                        seg0.format_path(),
                                        crate::loader::Program::short_sym_name(n),
                                        decl.type_params.len()
                                    ));
                                }
                                cur_ty = Cow::Borrowed(&decl.ty);
                                list_expand_depth += 1;
                            } else {
                                let seg0 = PathSegRef::Index(path, 0);
                                return Err(format!("{}: unknown type '{}'", seg0.format_path(), n));
                            }
                        }
                        TypeExpr::App(name, args) => {
                            if list_expand_depth >= MAX_TYPE_EXPAND_DEPTH {
                                let seg0 = PathSegRef::Index(path, 0);
                                return Err(format!(
                                    "{}: type expansion depth exceeded for '{}' (possible infinite type expansion)",
                                    seg0.format_path(),
                                    crate::loader::Program::short_sym_name(name)
                                ));
                            }
                            let inst = instantiate_type_app(name, args, types).map_err(|e| {
                                let seg0 = PathSegRef::Index(path, 0);
                                format!("{}: {}", seg0.format_path(), e)
                            })?;
                            cur_ty = Cow::Owned(inst);
                            list_expand_depth += 1;
                        }
                        _ => break,
                    }
                }
                if matches!(cur_ty.as_ref(), TypeExpr::Any) {
                    return Ok(None);
                }

                // Fast path for homogeneous lists of shaped/inline records (e.g., 78k lexer Tokens):
                // cache field-name -> slot index mapping keyed by shared `Rc<[Rc<str>]>` shape identity.
                if let TypeExpr::Record(fields) = cur_ty.as_ref() {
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
                                    validate_impl::<COERCE>(x, cur_ty.as_ref(), types, &seg, None, 0)?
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
                    let coerced = validate_impl::<COERCE>(x, cur_ty.as_ref(), types, &seg, None, 0)?;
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
                    let coerced = validate_impl::<COERCE>(v, v_ty, types, &seg, None, 0)?;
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
        TypeExpr::Handle(expected_tag) => match val {
            Value::Handle(h) => {
                if h.tag.as_ref() != expected_tag.as_str() {
                    return Err(format!(
                        "{}: expected handle<{}>, got handle<{}>",
                        path.format_path(),
                        expected_tag,
                        h.tag
                    ));
                }
                if h.closed.get() {
                    return Err(format!(
                        "{}: EXT002: use-after-close on handle '{}'",
                        path.format_path(),
                        expected_tag
                    ));
                }
                Ok(None)
            }
            _ => Err(format!(
                "{}: expected handle<{}>, got {}",
                path.format_path(),
                expected_tag,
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
                            let coerced = validate_impl::<COERCE>(v, fty, types, &seg, None, 0)?;
                            if COERCE {
                                if let Some(new_v) = coerced {
                                    updates.push((fname.as_str(), new_v));
                                }
                            }
                        }
                        None => {
                            if !matches!(resolve_type_cow(fty, types).as_ref(), TypeExpr::Optional(_)) {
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
                let coerced = validate_impl::<COERCE>(v, fty, types, &seg, None, 0)?;
                if COERCE {
                    if let Some(new_v) = coerced {
                        updates.get_or_insert_with(Vec::new).push((fname.as_str(), new_v));
                    }
                }
            }
            None => {
                if !matches!(resolve_type_cow(fty, types).as_ref(), TypeExpr::Optional(_)) {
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
            effects: vec![],
            fns: vec![FnDecl {
                name: "f".into(),
                type_params: vec![],
                params: vec![("b".into(), TypeExpr::Bytes)],
                ret_ty: Some(TypeExpr::Int(None)),
                effects: vec![],
                extern_spec: None,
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

    #[test]
    fn test_ast_generics_serde_and_dadoast3_roundtrip() {
        use crate::ast::{
            CallArg, TypeDecl, effective_type_args, first_type_arg,
        };
        let sp = Span::default();

        // TypeExpr::App JSON format and display_compact()
        let app_ty = TypeExpr::App(
            "M1::Pair".into(),
            vec![
                TypeExpr::Str(false),
                TypeExpr::App("M2::Box".into(), vec![TypeExpr::Int(None)]),
            ],
        );
        assert_eq!(app_ty.display_compact(), "Pair<str,Box<int>>");
        let app_json = serde_json::to_string(&app_ty).unwrap();
        assert_eq!(
            app_json,
            r#"{"App":["M1::Pair",[{"Str":false},{"App":["M2::Box",[{"Int":null}]]}]]}"#
        );
        let parsed_app: TypeExpr = serde_json::from_str(&app_json).unwrap();
        assert_eq!(parsed_app, app_ty);

        // Legacy JSON without `type_params` or `type_args` still deserializes cleanly
        let legacy_td: TypeDecl = serde_json::from_str(r#"{"name":"Num","ty":{"Int":null}}"#).unwrap();
        assert!(legacy_td.type_params.is_empty());
        let legacy_call: ExprKind = serde_json::from_str(
            r#"{"Call":{"callee":{"kind":{"Ident":"f"}},"type_arg":{"Int":null},"args":[]}}"#,
        )
        .unwrap();
        match &legacy_call {
            ExprKind::Call { type_arg, type_args, .. } => {
                assert!(type_args.is_empty());
                assert_eq!(effective_type_args(type_arg, type_args), vec![&TypeExpr::Int(None)]);
                assert_eq!(first_type_arg(type_arg, type_args), Some(&TypeExpr::Int(None)));
            }
            _ => panic!("expected Call"),
        }

        // `type_args` takes precedence over legacy `type_arg`
        let multi_args = vec![TypeExpr::Str(false), TypeExpr::Bytes];
        assert_eq!(
            effective_type_args(&Some(TypeExpr::Int(None)), &multi_args),
            vec![&TypeExpr::Str(false), &TypeExpr::Bytes]
        );
        assert_eq!(
            first_type_arg(&Some(TypeExpr::Int(None)), &multi_args),
            Some(&TypeExpr::Str(false))
        );

        // Full DADOAST3 binary codec round-trip
        let call_expr = Expr {
            kind: ExprKind::Call {
                callee: Box::new(Expr { kind: ExprKind::Ident("swap".into()), span: sp }),
                type_arg: Some(TypeExpr::App("Box".into(), vec![TypeExpr::Int(None)])),
                type_args: vec![TypeExpr::Int(None), TypeExpr::Str(false)],
                args: vec![CallArg {
                    name: Some("p".into()),
                    value: Expr { kind: ExprKind::Ident("p".into()), span: sp },
                    span: sp,
                }],
            },
            span: sp,
        };
        let m = Module {
            file: "gen.dado".into(),
            uses: vec![],
            types: vec![TypeDecl {
                name: "Pair".into(),
                type_params: vec!["A".into(), "B".into()],
                ty: TypeExpr::Record(vec![
                    ("first".into(), TypeExpr::Named("A".into())),
                    ("second".into(), TypeExpr::Named("B".into())),
                ]),
                span: sp,
            }],
            effects: vec![],
            fns: vec![FnDecl {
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
                effects: vec![],
                extern_spec: None,
                body: Block { stmts: vec![], tail: Some(Box::new(call_expr)), span: sp },
                span: sp,
            }],
            cells: vec![],
            wires: vec![],
        };
        let mut mods = BTreeMap::new();
        mods.insert("gen.dado".into(), m);
        let blob = encode_bootstrap_bin("gen.dado", &mods);
        assert_eq!(&blob[..8], b"DADOAST5");
        let (entry, decoded) = decode_bootstrap_bin(&blob).unwrap();
        assert_eq!(entry, "gen.dado");
        let dm = &decoded["gen.dado"];
        assert_eq!(dm.types[0].type_params, vec!["A", "B"]);
        assert_eq!(dm.fns[0].type_params, vec!["A", "B"]);
        assert_eq!(
            dm.fns[0].params[0].1,
            TypeExpr::App(
                "Pair".into(),
                vec![TypeExpr::Named("A".into()), TypeExpr::Named("B".into())],
            )
        );
        match &dm.fns[0].body.tail.as_ref().unwrap().kind {
            ExprKind::Call { type_arg, type_args, .. } => {
                assert_eq!(
                    type_arg,
                    &Some(TypeExpr::App("Box".into(), vec![TypeExpr::Int(None)]))
                );
                assert_eq!(type_args, &vec![TypeExpr::Int(None), TypeExpr::Str(false)]);
            }
            other => panic!("expected Call, got {:?}", other),
        }
    }

    #[test]
    fn test_loader_generics_qualification_and_shadowing() {
        use crate::ast::{CellDecl, FieldSpec, Stmt, TypeDecl, UseDecl};
        use crate::loader::Program;
        use std::path::PathBuf;

        let sp = Span::default();
        let lib_path = PathBuf::from("lib.dado");
        let main_path = PathBuf::from("main.dado");

        // `lib.dado` defines `type T = int` (same name as type param `T`!),
        // `type Item = { id: str }`, `type Box<T> = { value: T, item: Item }`,
        // and `fn wrap<T>(x: T, b: Box<T>, it: Item) -> Box<T>` with body containing
        // `let tmp: Box<T> = ...` and a call with `type_arg` + `type_args`.
        let lib_mod = Module {
            file: "lib.dado".into(),
            uses: vec![],
            types: vec![
                TypeDecl {
                    name: "T".into(),
                    type_params: vec![],
                    ty: TypeExpr::Int(None),
                    span: sp,
                },
                TypeDecl {
                    name: "Item".into(),
                    type_params: vec![],
                    ty: TypeExpr::Record(vec![("id".into(), TypeExpr::Str(false))]),
                    span: sp,
                },
                TypeDecl {
                    name: "Box".into(),
                    type_params: vec!["T".into()],
                    ty: TypeExpr::Record(vec![
                        ("value".into(), TypeExpr::Named("T".into())),
                        ("item".into(), TypeExpr::Named("Item".into())),
                    ]),
                    span: sp,
                },
            ],
            effects: vec![],
            fns: vec![FnDecl {
                name: "wrap".into(),
                type_params: vec!["T".into()],
                params: vec![
                    ("x".into(), TypeExpr::Named("T".into())),
                    ("b".into(), TypeExpr::App("Box".into(), vec![TypeExpr::Named("T".into())])),
                    ("it".into(), TypeExpr::Named("Item".into())),
                ],
                ret_ty: Some(TypeExpr::App("Box".into(), vec![TypeExpr::Named("T".into())])),
                effects: vec![],
                extern_spec: None,
                body: Block {
                    stmts: vec![Stmt::Let {
                        name: "tmp".into(),
                        mutable: false,
                        ty: Some(TypeExpr::App("Box".into(), vec![TypeExpr::Named("T".into())])),
                        value: Expr {
                            kind: ExprKind::Call {
                                callee: Box::new(Expr {
                                    kind: ExprKind::Ident("helper".into()),
                                    span: sp,
                                }),
                                type_arg: Some(TypeExpr::App(
                                    "Box".into(),
                                    vec![TypeExpr::Named("T".into())],
                                )),
                                type_args: vec![
                                    TypeExpr::Named("T".into()),
                                    TypeExpr::Named("Item".into()),
                                ],
                                args: vec![],
                            },
                            span: sp,
                        },
                        span: sp,
                    }],
                    tail: Some(Box::new(Expr { kind: ExprKind::Ident("tmp".into()), span: sp })),
                    span: sp,
                },
                span: sp,
            }],
            cells: vec![],
            wires: vec![],
        };

        let main_mod = Module {
            file: "main.dado".into(),
            uses: vec![UseDecl {
                path: "./lib.dado".into(),
                names: vec!["Box".into(), "Item".into(), "wrap".into()],
                span: sp,
            }],
            types: vec![TypeDecl {
                name: "ItemBox".into(),
                type_params: vec![],
                ty: TypeExpr::App("Box".into(), vec![TypeExpr::Named("Item".into())]),
                span: sp,
            }],
            effects: vec![],
            fns: vec![],
            cells: vec![CellDecl {
                name: "entry".into(),
                caps: vec![],
                inputs: vec![FieldSpec {
                    name: "b".into(),
                    ty: TypeExpr::App("Box".into(), vec![TypeExpr::Named("Item".into())]),
                    default: None,
                    span: sp,
                }],
                outputs: vec![],
                run: Block { stmts: vec![], tail: None, span: sp },
                span: sp,
            }],
            wires: vec![],
        };

        let mut mods = BTreeMap::new();
        mods.insert(lib_path.clone(), lib_mod);
        mods.insert(main_path.clone(), main_mod);

        let prog = Program::from_modules(main_path.clone(), mods);
        assert!(prog.diags.is_empty(), "unexpected diags: {:?}", prog.diags);

        let lib_box_ck = Program::canon_key(&lib_path, "Box");
        let lib_item_ck = Program::canon_key(&lib_path, "Item");
        let lib_wrap_ck = Program::canon_key(&lib_path, "wrap");
        let main_itembox_ck = Program::canon_key(&main_path, "ItemBox");
        let main_entry_ck = Program::canon_key(&main_path, "entry");

        // `Box<T>`: `T` MUST stay `Named("T")` (not `lib.dado::T`), while `Item` qualifies.
        assert_eq!(
            prog.canon_types[&lib_box_ck].ty,
            TypeExpr::Record(vec![
                ("value".into(), TypeExpr::Named("T".into())),
                ("item".into(), TypeExpr::Named(lib_item_ck.clone())),
            ])
        );

        // `wrap<T>`: params, ret_ty, Let.ty, Call.type_arg & Call.type_args preserve `T` and qualify `Box`/`Item`.
        let wrap_fn = &prog.canon_fns[&lib_wrap_ck].1;
        assert_eq!(wrap_fn.params[0].1, TypeExpr::Named("T".into()));
        assert_eq!(
            wrap_fn.params[1].1,
            TypeExpr::App(lib_box_ck.clone(), vec![TypeExpr::Named("T".into())])
        );
        assert_eq!(wrap_fn.params[2].1, TypeExpr::Named(lib_item_ck.clone()));
        assert_eq!(
            wrap_fn.ret_ty,
            Some(TypeExpr::App(lib_box_ck.clone(), vec![TypeExpr::Named("T".into())]))
        );
        match &wrap_fn.body.stmts[0] {
            Stmt::Let { ty, value, .. } => {
                assert_eq!(
                    ty,
                    &Some(TypeExpr::App(lib_box_ck.clone(), vec![TypeExpr::Named("T".into())]))
                );
                match &value.kind {
                    ExprKind::Call { type_arg, type_args, .. } => {
                        assert_eq!(
                            type_arg,
                            &Some(TypeExpr::App(
                                lib_box_ck.clone(),
                                vec![TypeExpr::Named("T".into())]
                            ))
                        );
                        assert_eq!(
                            type_args,
                            &vec![
                                TypeExpr::Named("T".into()),
                                TypeExpr::Named(lib_item_ck.clone()),
                            ]
                        );
                    }
                    other => panic!("expected Call, got {:?}", other),
                }
            }
            other => panic!("expected Let, got {:?}", other),
        }

        // `main.dado`: `ItemBox` and `entry` input qualify both `Box` and `Item` to `lib.dado`.
        let expected_app = TypeExpr::App(lib_box_ck, vec![TypeExpr::Named(lib_item_ck)]);
        assert_eq!(prog.canon_types[&main_itembox_ck].ty, expected_app);
        assert_eq!(prog.canon_cells[&main_entry_ck].1.inputs[0].ty, expected_app);
    }

    #[test]
    fn test_generic_type_instantiation_validation_coercion_and_depth_guard() {
        use crate::ast::{EnumVariant, TypeDecl};
        let sp = Span::default();

        let mut types = BTreeMap::new();
        // type Box<T> = { value: T }
        types.insert(
            "Box".into(),
            TypeDecl {
                name: "Box".into(),
                type_params: vec!["T".into()],
                ty: TypeExpr::Record(vec![("value".into(), TypeExpr::Named("T".into()))]),
                span: sp,
            },
        );
        // type Pair<A, B> = { first: A, second: B }
        types.insert(
            "Pair".into(),
            TypeDecl {
                name: "Pair".into(),
                type_params: vec!["A".into(), "B".into()],
                ty: TypeExpr::Record(vec![
                    ("first".into(), TypeExpr::Named("A".into())),
                    ("second".into(), TypeExpr::Named("B".into())),
                ]),
                span: sp,
            },
        );
        // type Tree<T> = enum(Leaf(T) | Node({ left: Tree<T>, right: Tree<T> }) | Empty)
        types.insert(
            "Tree".into(),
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
                                TypeExpr::App("Tree".into(), vec![TypeExpr::Named("T".into())]),
                            ),
                            (
                                "right".into(),
                                TypeExpr::App("Tree".into(), vec![TypeExpr::Named("T".into())]),
                            ),
                        ])),
                    },
                    EnumVariant { name: "Empty".into(), payload: None },
                ]),
                span: sp,
            },
        );
        // type Loop<T> = Loop<list<T>> (infinite non-consuming expansion)
        types.insert(
            "Loop".into(),
            TypeDecl {
                name: "Loop".into(),
                type_params: vec!["T".into()],
                ty: TypeExpr::App(
                    "Loop".into(),
                    vec![TypeExpr::List(Box::new(TypeExpr::Named("T".into())))],
                ),
                span: sp,
            },
        );

        // 1. Box<int>
        let box_int = TypeExpr::App("Box".into(), vec![TypeExpr::Int(None)]);
        let ok_box = Value::record(BTreeMap::from([("value".into(), Value::Int(42))]));
        assert!(validate_value(&ok_box, &box_int, &types, "b").is_ok());
        let bad_box = Value::record(BTreeMap::from([("value".into(), Value::str("nope"))]));
        assert!(validate_value(&bad_box, &box_int, &types, "b").is_err());

        // 2. Pair<str, bytes> with Base64 coercion
        let pair_sb = TypeExpr::App("Pair".into(), vec![TypeExpr::Str(false), TypeExpr::Bytes]);
        let raw_pair = Value::record(BTreeMap::from([
            ("first".into(), Value::str("hi")),
            ("second".into(), Value::str("SGVsbG8=")),
        ]));
        assert!(validate_value(&raw_pair, &pair_sb, &types, "p").is_err());
        let coerced_pair = validate_and_coerce_value(raw_pair, &pair_sb, &types, "p").unwrap();
        let Value::Record(pm) = coerced_pair else { panic!("expected record") };
        assert_eq!(pm.get("first").unwrap(), &Value::str("hi"));
        assert_eq!(pm.get("second").unwrap().as_bytes().unwrap().as_slice(), b"Hello");

        // 3. Nested Box<Pair<int, list<str>>>
        let nested_ty = TypeExpr::App(
            "Box".into(),
            vec![TypeExpr::App(
                "Pair".into(),
                vec![TypeExpr::Int(None), TypeExpr::List(Box::new(TypeExpr::Str(false)))],
            )],
        );
        let nested_val = Value::record(BTreeMap::from([(
            "value".into(),
            Value::record(BTreeMap::from([
                ("first".into(), Value::Int(7)),
                ("second".into(), Value::list(vec![Value::str("a"), Value::str("b")])),
            ])),
        )]));
        assert!(validate_value(&nested_val, &nested_ty, &types, "n").is_ok());

        // 4. Recursive Tree<int> JSON -> TaggedEnum Variant coercion
        let tree_int = TypeExpr::App("Tree".into(), vec![TypeExpr::Int(None)]);
        let raw_tree_json: JsonValue = serde_json::json!({
            "Node": {
                "left": { "Leaf": 1 },
                "right": { "Node": { "left": { "Leaf": 2 }, "right": "Empty" } }
            }
        });
        let raw_tree = Value::from_json(&raw_tree_json);
        let coerced_tree =
            validate_and_coerce_value(raw_tree, &tree_int, &types, "tree").unwrap();
        assert_eq!(coerced_tree.to_json(), raw_tree_json);
        assert!(validate_value(&coerced_tree, &tree_int, &types, "tree").is_ok());
        // Wrong payload type inside recursive Tree<int> fails cleanly
        let bad_tree_json: JsonValue = serde_json::json!({
            "Node": { "left": { "Leaf": "not_int" }, "right": "Empty" }
        });
        assert!(
            validate_and_coerce_value(Value::from_json(&bad_tree_json), &tree_int, &types, "tree")
                .is_err()
        );

        // 5. Arity mismatch and unapplied generic type fail cleanly
        let bad_arity = TypeExpr::App("Pair".into(), vec![TypeExpr::Int(None)]);
        assert!(validate_value(&ok_box, &bad_arity, &types, "x").is_err());
        assert!(validate_value(&ok_box, &TypeExpr::Named("Box".into()), &types, "x").is_err());

        // 6. Infinite non-consuming generic expansion `type Loop<T> = Loop<list<T>>` hits depth guard
        let loop_ty = TypeExpr::App("Loop".into(), vec![TypeExpr::Int(None)]);
        let err = validate_value(&Value::Int(1), &loop_ty, &types, "loop").unwrap_err();
        assert!(err.contains("depth exceeded"), "unexpected error: {}", err);
        let list_loop_ty = TypeExpr::List(Box::new(loop_ty));
        let list_err = validate_value(
            &Value::list(vec![Value::Int(1)]),
            &list_loop_ty,
            &types,
            "loops",
        )
        .unwrap_err();
        assert!(list_err.contains("depth exceeded"), "unexpected error: {}", list_err);
    }

    #[test]
    fn test_ast_extern_handle_serde_and_dadoast4_roundtrip() {
        use crate::ast::ExternSpec;
        use crate::loader::Program;
        use std::path::PathBuf;

        let sp = Span::default();
        let hty = TypeExpr::Handle("Window".into());
        assert_eq!(hty.display_compact(), "handle<Window>");
        assert_eq!(hty.display_canon(), "handle<Window>");
        assert_eq!(hty.depth(), 1);
        let hty_json = serde_json::to_string(&hty).unwrap();
        assert_eq!(hty_json, r#"{"Handle":"Window"}"#);
        let parsed_hty: TypeExpr = serde_json::from_str(&hty_json).unwrap();
        assert_eq!(parsed_hty, hty);

        let ext_fn = FnDecl {
            name: "win_open".into(),
            type_params: vec![],
            params: vec![
                ("title".into(), TypeExpr::Str(false)),
                ("cfg".into(), TypeExpr::Named("Cfg".into())),
            ],
            ret_ty: Some(TypeExpr::Fallible(Box::new(TypeExpr::Handle("Window".into())))),
            effects: vec![],
            extern_spec: Some(ExternSpec {
                abi: "c".into(),
                symbol: "dado_win_open".into(),
                cap: "ui.window".into(),
            }),
            body: Block { stmts: vec![], tail: None, span: sp },
            span: sp,
        };
        let plain_fn = FnDecl {
            name: "pure_id".into(),
            type_params: vec![],
            params: vec![("x".into(), TypeExpr::Int(None))],
            ret_ty: Some(TypeExpr::Int(None)),
            effects: vec![],
            extern_spec: None,
            body: Block { stmts: vec![], tail: None, span: sp },
            span: sp,
        };
        // `extern_spec: None` is omitted from JSON; `Some(...)` round-trips cleanly
        let plain_json = serde_json::to_string(&plain_fn).unwrap();
        assert!(!plain_json.contains("extern_spec"));
        let ext_json = serde_json::to_string(&ext_fn).unwrap();
        assert!(ext_json.contains(r#""abi":"c""#));
        assert!(ext_json.contains(r#""symbol":"dado_win_open""#));
        assert!(ext_json.contains(r#""cap":"ui.window""#));
        let parsed_ext: FnDecl = serde_json::from_str(&ext_json).unwrap();
        assert_eq!(parsed_ext.extern_spec, ext_fn.extern_spec);

        let m = Module {
            file: "ui.dado".into(),
            uses: vec![],
            types: vec![crate::ast::TypeDecl {
                name: "Cfg".into(),
                type_params: vec![],
                ty: TypeExpr::Record(vec![("w".into(), TypeExpr::Int(None))]),
                span: sp,
            }],
            effects: vec![],
            fns: vec![ext_fn.clone(), plain_fn],
            cells: vec![],
            wires: vec![],
        };
        let mut mods = BTreeMap::new();
        mods.insert("ui.dado".into(), m.clone());
        let blob = encode_bootstrap_bin("ui.dado", &mods);
        assert_eq!(&blob[..8], b"DADOAST5");
        let (entry, decoded) = decode_bootstrap_bin(&blob).unwrap();
        assert_eq!(entry, "ui.dado");
        let dfn = &decoded["ui.dado"].fns[0];
        assert_eq!(dfn.extern_spec, ext_fn.extern_spec);
        assert_eq!(
            dfn.ret_ty,
            Some(TypeExpr::Fallible(Box::new(TypeExpr::Handle("Window".into()))))
        );
        assert_eq!(decoded["ui.dado"].fns[1].extern_spec, None);

        // Loader preserves extern_spec and Handle while qualifying Named params
        let mut path_mods = BTreeMap::new();
        path_mods.insert(PathBuf::from("ui.dado"), m);
        let prog = Program::from_modules(PathBuf::from("ui.dado"), path_mods);
        let ck = Program::canon_key(&PathBuf::from("ui.dado"), "win_open");
        let qfn = &prog.canon_fns[&ck].1;
        assert_eq!(qfn.extern_spec, ext_fn.extern_spec);
        assert_eq!(
            qfn.params[1].1,
            TypeExpr::Named(Program::canon_key(&PathBuf::from("ui.dado"), "Cfg"))
        );
        assert_eq!(
            qfn.ret_ty,
            Some(TypeExpr::Fallible(Box::new(TypeExpr::Handle("Window".into()))))
        );
    }

    #[test]
    fn test_handle_value_eq_display_contains_validate_and_iso005_serde() {
        assert!(std::mem::size_of::<Value>() <= 24);

        let h1 = Value::handle("Window", 1);
        let h1_same = Value::handle("Window", 1);
        let h2 = Value::handle("Window", 2);
        let h_other_tag = Value::handle("Db", 1);

        assert_eq!(h1, h1_same);
        assert_ne!(h1, h2);
        assert_ne!(h1, h_other_tag);
        assert_ne!(h1, Value::Int(1));
        assert_ne!(h1, Value::str("<handle:Window#1>"));

        assert_eq!(h1.type_name(), "handle");
        assert_eq!(h1.to_display_string(), "<handle:Window#1>");

        if let Value::Handle(ref hd) = h1 {
            hd.closed.set(true);
        }
        assert_eq!(h1.to_display_string(), "<handle:Window#1:closed>");

        // contains_handle recursive checks
        assert!(contains_handle(&h2));
        assert!(contains_handle(&Value::list(vec![Value::Int(1), h2.clone()])));
        assert!(contains_handle(&Value::record(BTreeMap::from([("h".into(), h2.clone())]))));
        assert!(contains_handle(&Value::Ok(Box::new(h2.clone()))));
        assert!(contains_handle(&Value::err("e", Some(h2.clone()))));
        assert!(contains_handle(&Value::variant(intern_str("Wrap"), Some(h2.clone()))));
        assert!(!contains_handle(&Value::record(BTreeMap::from([("x".into(), Value::Int(1))]))));

        // serde serialization rejects opaque handle with ISO005
        let ser_err = serde_json::to_string(&h2).unwrap_err().to_string();
        assert!(ser_err.contains("ISO005"), "expected ISO005, got: {}", ser_err);

        // validate_value & validate_and_coerce_value for TypeExpr::Handle
        let types = BTreeMap::new();
        let win_ty = TypeExpr::Handle("Window".into());
        assert!(validate_value(&h2, &win_ty, &types, "w").is_ok());
        assert!(validate_value(&h_other_tag, &win_ty, &types, "w").is_err());
        assert!(validate_value(&h1, &win_ty, &types, "w").unwrap_err().contains("EXT002"));
        // Plain JSON object {"$handle": ...} MUST NOT coerce via validate_and_coerce_value!
        let fake_json = Value::from_json(&serde_json::json!({"$handle": {"tag": "Window", "id": 7}}));
        assert!(validate_and_coerce_value(fake_json.clone(), &win_ty, &types, "w").is_err());

        // decode_mock_handle_json decodes {"$handle": ...} recursively for TestMock
        let decoded = decode_mock_handle_json(fake_json).unwrap();
        assert_eq!(decoded, Value::handle("Window", 7));
        let nested = decode_mock_handle_json(Value::from_json(&serde_json::json!({
            "handles": [{"$handle": {"tag": "Db", "id": 9, "closed": true}}]
        })))
        .unwrap();
        if let Value::Record(m) = nested {
            if let Some(Value::List(xs)) = m.get("handles") {
                assert_eq!(xs[0].to_display_string(), "<handle:Db#9:closed>");
            } else {
                panic!("expected handles list");
            }
        } else {
            panic!("expected record");
        }
        // Malformed $handle rejects instead of silently degrading
        assert!(decode_mock_handle_json(Value::from_json(&serde_json::json!({
            "$handle": {"tag": "", "id": -1}
        })))
        .is_err());
        assert!(decode_mock_handle_json(Value::from_json(&serde_json::json!({
            "$handle": {"tag": "Db", "id": 1, "closed": "yes"}
        })))
        .is_err());
    }

    #[test]
    fn test_ast_effects_serde_dadoast5_loader_and_value_cont() {
        use crate::ast::{
            Block, CellDecl, EffectDecl, EffectOpDecl, Expr, ExprKind, FnDecl, HandleClause,
            Module, TypeDecl, TypeExpr, UseDecl, decode_bootstrap_bin, encode_bootstrap_bin,
        };
        use crate::loader::Program;
        use std::path::PathBuf;

        let sp = Span::default();

        // 1. JSON serde + legacy compatibility + DADOAST5 binary round-trip
        let eff_decl = EffectDecl {
            name: "Log".into(),
            ops: vec![EffectOpDecl {
                name: "emit".into(),
                params: vec![("entry".into(), TypeExpr::Named("Entry".into()))],
                ret_ty: TypeExpr::Bool,
                span: sp,
            }],
            span: sp,
        };
        let eff_mod = Module {
            file: "eff.dado".into(),
            uses: vec![],
            types: vec![TypeDecl {
                name: "Entry".into(),
                type_params: vec![],
                ty: TypeExpr::Record(vec![("msg".into(), TypeExpr::Str(false))]),
                span: sp,
            }],
            effects: vec![eff_decl.clone()],
            fns: vec![],
            cells: vec![],
            wires: vec![],
        };
        let handle_expr = Expr {
            kind: ExprKind::Handle {
                body: Block {
                    stmts: vec![],
                    tail: Some(Box::new(Expr { kind: ExprKind::Int(7), span: sp })),
                    span: sp,
                },
                clauses: vec![HandleClause {
                    effect: "Log".into(),
                    op: "emit".into(),
                    params: vec!["e".into()],
                    resume: "k".into(),
                    body: Expr { kind: ExprKind::Bool(true), span: sp },
                    span: sp,
                }],
            },
            span: sp,
        };
        let main_mod = Module {
            file: "main.dado".into(),
            uses: vec![UseDecl {
                path: "./eff.dado".into(),
                names: vec!["Log".into(), "Entry".into()],
                span: sp,
            }],
            types: vec![],
            effects: vec![],
            fns: vec![FnDecl {
                name: "worker".into(),
                type_params: vec![],
                params: vec![("e".into(), TypeExpr::Named("Entry".into()))],
                ret_ty: Some(TypeExpr::Bool),
                effects: vec!["Log".into()],
                extern_spec: None,
                body: Block { stmts: vec![], tail: Some(Box::new(handle_expr)), span: sp },
                span: sp,
            }],
            cells: vec![CellDecl {
                name: "entry".into(),
                caps: vec![("Log".into(), sp)],
                inputs: vec![],
                outputs: vec![],
                run: Block { stmts: vec![], tail: Some(Box::new(Expr { kind: ExprKind::Int(1), span: sp })), span: sp },
                span: sp,
            }],
            wires: vec![],
        };

        // Legacy Module / FnDecl JSON without `effects` field still deserializes cleanly
        let legacy_mod: Module = serde_json::from_str(r#"{"file":"old.dado"}"#).unwrap();
        assert!(legacy_mod.effects.is_empty());

        // DADOAST5 round-trip
        let mut str_mods = BTreeMap::new();
        str_mods.insert("eff.dado".into(), eff_mod.clone());
        str_mods.insert("main.dado".into(), main_mod.clone());
        let blob = encode_bootstrap_bin("main.dado", &str_mods);
        assert_eq!(&blob[..8], b"DADOAST5");
        let (entry, decoded) = decode_bootstrap_bin(&blob).unwrap();
        assert_eq!(entry, "main.dado");
        assert_eq!(decoded["eff.dado"].effects.len(), 1);
        assert_eq!(decoded["eff.dado"].effects[0].name, "Log");
        assert_eq!(decoded["eff.dado"].effects[0].ops[0].name, "emit");
        assert_eq!(decoded["main.dado"].fns[0].effects, vec!["Log"]);
        match &decoded["main.dado"].fns[0].body.tail.as_ref().unwrap().kind {
            ExprKind::Handle { clauses, .. } => {
                assert_eq!(clauses.len(), 1);
                assert_eq!(clauses[0].effect, "Log");
                assert_eq!(clauses[0].op, "emit");
                assert_eq!(clauses[0].params, vec!["e"]);
                assert_eq!(clauses[0].resume, "k");
            }
            other => panic!("expected Handle, got {:?}", other),
        }

        // 2. Cross-module loader effect resolution & canonical rewriting
        let mut path_mods = BTreeMap::new();
        path_mods.insert(PathBuf::from("eff.dado"), eff_mod.clone());
        path_mods.insert(PathBuf::from("main.dado"), main_mod.clone());
        let prog = Program::from_modules(PathBuf::from("main.dado"), path_mods);
        assert!(prog.diags.is_empty(), "unexpected diags: {:?}", prog.diags);
        let eff_ck = Program::canon_key(&PathBuf::from("eff.dado"), "Log");
        let entry_ck = Program::canon_key(&PathBuf::from("eff.dado"), "Entry");
        assert!(prog.canon_effects.contains_key(&eff_ck));
        assert_eq!(prog.canon_effects[&eff_ck].1.ops[0].params[0].1, TypeExpr::Named(entry_ck));
        let fn_ck = Program::canon_key(&PathBuf::from("main.dado"), "worker");
        let qfn = &prog.canon_fns[&fn_ck].1;
        assert_eq!(qfn.effects, vec![eff_ck.clone()]);
        match &qfn.body.tail.as_ref().unwrap().kind {
            ExprKind::Handle { clauses, .. } => assert_eq!(clauses[0].effect, eff_ck),
            other => panic!("expected Handle, got {:?}", other),
        }
        let cell_ck = Program::canon_key(&PathBuf::from("main.dado"), "entry");
        assert_eq!(prog.canon_cells[&cell_ck].1.caps[0].0, eff_ck);

        // 3. DUP001 collision when effect clashes with same-module type
        let dup_mod = Module {
            file: "dup.dado".into(),
            uses: vec![],
            types: vec![TypeDecl {
                name: "Clash".into(),
                type_params: vec![],
                ty: TypeExpr::Int(None),
                span: sp,
            }],
            effects: vec![EffectDecl { name: "Clash".into(), ops: vec![], span: sp }],
            fns: vec![],
            cells: vec![],
            wires: vec![],
        };
        let mut dup_mods = BTreeMap::new();
        dup_mods.insert(PathBuf::from("dup.dado"), dup_mod);
        let dup_prog = Program::from_modules(PathBuf::from("dup.dado"), dup_mods);
        assert!(dup_prog.diags.iter().any(|d| d.code == "DUP001"));

        // 4. Value::Cont properties, identity equality, contains_cont, and Serialize EFF003
        assert!(std::mem::size_of::<Value>() <= 24);
        let c1 = Value::Cont(Rc::new(ContData {
            handler_id: 1,
            handler_desc_id: 0,
            ret_ty: Some(TypeExpr::Int(None)),
            used: std::cell::Cell::new(false),
            state: std::cell::RefCell::new(None),
        }));
        let c2 = c1.clone();
        let c3 = Value::Cont(Rc::new(ContData {
            handler_id: 1,
            handler_desc_id: 0,
            ret_ty: Some(TypeExpr::Int(None)),
            used: std::cell::Cell::new(false),
            state: std::cell::RefCell::new(None),
        }));
        assert_eq!(c1.type_name(), "continuation");
        assert_eq!(c1.to_display_string(), "<continuation>");
        assert_eq!(c1, c2);
        assert_ne!(c1, c3);
        assert_ne!(c1, Value::Int(1));
        assert!(contains_cont(&c1));
        assert!(contains_cont(&Value::list(vec![c1.clone()])));
        assert!(contains_cont(&Value::closure(ClosureData {
            chunk_id: 0,
            params: vec![],
            captures: vec![c1.clone()],
            has_try: false,
        })));
        assert!(!contains_cont(&Value::Int(42)));
        let ser_err = serde_json::to_string(&c1).unwrap_err().to_string();
        assert!(ser_err.contains("EFF003"), "expected EFF003, got: {}", ser_err);
    }
}
