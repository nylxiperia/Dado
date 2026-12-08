//! Embedded native C99 self-hosted compiler FFI bridge (`v0.10.0-native-frontend`).
//!
//! When compiled with `cfg(dado_native_selfhost)`, links statically against `libdado_selfhost`
//! (built by `build.rs` from `runtime_c/parts/*.h` amalgamated + `selfhost/bootstrap.c.gz` with `-DDADO_EMBED_SELFHOST=1`).
//! All filesystem operations are routed back through Rust's `SelfhostSandboxHost` callbacks
//! (enforcing `@pkg` symlink containment `SELFHOST_MOD004` and zero host disk writes).

use crate::SelfhostSandboxHost;
use serde_json::Value as JsonValue;

#[cfg(dado_native_selfhost)]
use dado_lang::abi::CapabilityHost;
#[cfg(dado_native_selfhost)]
use dado_lang::value::Value;
#[cfg(dado_native_selfhost)]
use std::collections::BTreeMap;
#[cfg(dado_native_selfhost)]
use std::ffi::{c_char, c_int, c_void};
#[cfg(dado_native_selfhost)]
use std::sync::Mutex;

/// Returns `true` when the embedded native selfhost engine should be used for this invocation.
/// Falls back cleanly to the frozen Rust VM whenever:
/// - `dado_native_selfhost` was not compiled in;
/// - `DADO_BOOTSTRAP_AST` override is set;
/// - `DADO_PROFILE_FRONTEND` is enabled;
/// - `DADO_FRONTEND` is set to `"vm"`.
pub(crate) fn should_use_native_selfhost() -> bool {
    if !cfg!(dado_native_selfhost) {
        return false;
    }
    if std::env::var("DADO_BOOTSTRAP_AST")
        .ok()
        .is_some_and(|s| !s.trim().is_empty())
    {
        return false;
    }
    if matches!(
        std::env::var("DADO_PROFILE_FRONTEND").ok().as_deref(),
        Some("1") | Some("stderr")
    ) {
        return false;
    }
    if let Ok(mode) = std::env::var("DADO_FRONTEND") {
        let m = mode.trim();
        if m.eq_ignore_ascii_case("vm") {
            return false;
        }
    }
    true
}

/// Human-readable active selfhost engine identifier (`"native"` or `"vm"`).
pub(crate) fn engine_name() -> &'static str {
    if should_use_native_selfhost() {
        "native"
    } else {
        "vm"
    }
}

#[cfg(dado_native_selfhost)]
static NATIVE_SELFHOST_LOCK: Mutex<()> = Mutex::new(());

#[cfg(dado_native_selfhost)]
#[repr(C)]
struct DadoHostSandbox {
    ctx: *mut c_void,
    fs_read: unsafe extern "C" fn(
        ctx: *mut c_void,
        path: *const c_char,
        path_len: usize,
        out_data: *mut *mut c_char,
        out_len: *mut usize,
        err_code: *mut *mut c_char,
        err_code_len: *mut usize,
        err_msg: *mut *mut c_char,
        err_msg_len: *mut usize,
    ) -> c_int,
    fs_exists: unsafe extern "C" fn(
        ctx: *mut c_void,
        path: *const c_char,
        path_len: usize,
        out_exists: *mut c_int,
        err_code: *mut *mut c_char,
        err_code_len: *mut usize,
        err_msg: *mut *mut c_char,
        err_msg_len: *mut usize,
    ) -> c_int,
    fs_stat: unsafe extern "C" fn(
        ctx: *mut c_void,
        path: *const c_char,
        path_len: usize,
        out_exists: *mut c_int,
        out_is_dir: *mut c_int,
        out_size: *mut i64,
        err_code: *mut *mut c_char,
        err_code_len: *mut usize,
        err_msg: *mut *mut c_char,
        err_msg_len: *mut usize,
    ) -> c_int,
    fs_write: unsafe extern "C" fn(
        ctx: *mut c_void,
        path: *const c_char,
        path_len: usize,
        data: *const c_char,
        data_len: usize,
        err_code: *mut *mut c_char,
        err_code_len: *mut usize,
        err_msg: *mut *mut c_char,
        err_msg_len: *mut usize,
    ) -> c_int,
    free_host_buf: unsafe extern "C" fn(ptr: *mut c_char, len: usize),
}

#[cfg(dado_native_selfhost)]
unsafe extern "C" {
    fn dado_selfhost_invoke_json(
        sandbox: *const DadoHostSandbox,
        req_json: *const c_char,
        req_len: usize,
        out_len: *mut usize,
        out_is_err: *mut c_int,
    ) -> *mut c_char;
    fn dado_selfhost_free_str(p: *mut c_char);
}

#[cfg(dado_native_selfhost)]
struct CStrGuard(*mut c_char);

#[cfg(dado_native_selfhost)]
impl Drop for CStrGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                dado_selfhost_free_str(self.0);
            }
        }
    }
}

#[cfg(dado_native_selfhost)]
fn alloc_host_buf(bytes: &[u8]) -> (*mut c_char, usize) {
    if bytes.is_empty() {
        return (std::ptr::null_mut(), 0);
    }
    let boxed: Box<[u8]> = bytes.to_vec().into_boxed_slice();
    let len = boxed.len();
    let ptr = Box::into_raw(boxed) as *mut u8 as *mut c_char;
    (ptr, len)
}

#[cfg(dado_native_selfhost)]
unsafe extern "C" fn host_free_buf(ptr: *mut c_char, len: usize) {
    if ptr.is_null() || len == 0 {
        return;
    }
    let _ = std::panic::catch_unwind(|| unsafe {
        let slice = std::ptr::slice_from_raw_parts_mut(ptr as *mut u8, len);
        drop(Box::from_raw(slice));
    });
}

#[cfg(dado_native_selfhost)]
unsafe fn write_err(
    code: &str,
    msg: &str,
    err_code: *mut *mut c_char,
    err_code_len: *mut usize,
    err_msg: *mut *mut c_char,
    err_msg_len: *mut usize,
) {
    unsafe {
        if !err_code.is_null() && !err_code_len.is_null() {
            let (cp, cl) = alloc_host_buf(code.as_bytes());
            *err_code = cp;
            *err_code_len = cl;
        } else {
            if !err_code.is_null() {
                *err_code = std::ptr::null_mut();
            }
            if !err_code_len.is_null() {
                *err_code_len = 0;
            }
        }
        if !err_msg.is_null() && !err_msg_len.is_null() {
            let (mp, ml) = alloc_host_buf(msg.as_bytes());
            *err_msg = mp;
            *err_msg_len = ml;
        } else {
            if !err_msg.is_null() {
                *err_msg = std::ptr::null_mut();
            }
            if !err_msg_len.is_null() {
                *err_msg_len = 0;
            }
        }
    }
}

#[cfg(dado_native_selfhost)]
unsafe fn c_bytes_to_str<'a>(ptr: *const c_char, len: usize) -> Result<&'a str, &'static str> {
    if len == 0 {
        return Ok("");
    }
    if ptr.is_null() {
        return Err("null string pointer with non-zero length");
    }
    let slice = unsafe { std::slice::from_raw_parts(ptr as *const u8, len) };
    std::str::from_utf8(slice).map_err(|_| "invalid UTF-8 string from native selfhost")
}

#[cfg(dado_native_selfhost)]
fn err_detail_to_string(detail: &Option<Value>) -> String {
    match detail {
        Some(v) => v
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| v.to_json().to_string()),
        None => String::new(),
    }
}

#[cfg(dado_native_selfhost)]
unsafe extern "C" fn host_fs_read(
    ctx: *mut c_void,
    path: *const c_char,
    path_len: usize,
    out_data: *mut *mut c_char,
    out_len: *mut usize,
    err_code: *mut *mut c_char,
    err_code_len: *mut usize,
    err_msg: *mut *mut c_char,
    err_msg_len: *mut usize,
) -> c_int {
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        if !out_data.is_null() {
            *out_data = std::ptr::null_mut();
        }
        if !out_len.is_null() {
            *out_len = 0;
        }
        if ctx.is_null() {
            write_err(
                "SELFHOST_SANDBOX",
                "null sandbox ctx in fs.read",
                err_code,
                err_code_len,
                err_msg,
                err_msg_len,
            );
            return -1;
        }
        let path_str = match c_bytes_to_str(path, path_len) {
            Ok(s) => s,
            Err(m) => {
                write_err("ARG_ERR", m, err_code, err_code_len, err_msg, err_msg_len);
                return -1;
            }
        };
        let host = &mut *(ctx as *mut SelfhostSandboxHost);
        let mut args = BTreeMap::new();
        args.insert("path".to_string(), Value::path(path_str));
        match host.invoke("fs", "read", &args) {
            Ok(Value::Ok(inner)) => {
                if let Some(s) = inner.as_str() {
                    if !out_data.is_null() && !out_len.is_null() {
                        let (p, l) = alloc_host_buf(s.as_bytes());
                        *out_data = p;
                        *out_len = l;
                    }
                    0
                } else {
                    write_err(
                        "SELFHOST_SANDBOX",
                        "unexpected non-string fs.read payload",
                        err_code,
                        err_code_len,
                        err_msg,
                        err_msg_len,
                    );
                    -1
                }
            }
            Ok(Value::Err(ed)) => {
                let msg = err_detail_to_string(&ed.detail);
                write_err(&ed.code, &msg, err_code, err_code_len, err_msg, err_msg_len);
                1
            }
            Ok(_) => {
                write_err(
                    "SELFHOST_SANDBOX",
                    "unexpected fs.read result",
                    err_code,
                    err_code_len,
                    err_msg,
                    err_msg_len,
                );
                -1
            }
            Err((code, msg)) => {
                write_err(&code, &msg, err_code, err_code_len, err_msg, err_msg_len);
                -1
            }
        }
    }));
    match res {
        Ok(rc) => rc,
        Err(_) => {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
                write_err(
                    "SELFHOST_PANIC",
                    "panic inside host fs.read callback",
                    err_code,
                    err_code_len,
                    err_msg,
                    err_msg_len,
                );
            }));
            -1
        }
    }
}

#[cfg(dado_native_selfhost)]
unsafe extern "C" fn host_fs_exists(
    ctx: *mut c_void,
    path: *const c_char,
    path_len: usize,
    out_exists: *mut c_int,
    err_code: *mut *mut c_char,
    err_code_len: *mut usize,
    err_msg: *mut *mut c_char,
    err_msg_len: *mut usize,
) -> c_int {
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        if !out_exists.is_null() {
            *out_exists = 0;
        }
        if ctx.is_null() {
            write_err(
                "SELFHOST_SANDBOX",
                "null sandbox ctx in fs.exists",
                err_code,
                err_code_len,
                err_msg,
                err_msg_len,
            );
            return -1;
        }
        let path_str = match c_bytes_to_str(path, path_len) {
            Ok(s) => s,
            Err(m) => {
                write_err("ARG_ERR", m, err_code, err_code_len, err_msg, err_msg_len);
                return -1;
            }
        };
        let host = &mut *(ctx as *mut SelfhostSandboxHost);
        let mut args = BTreeMap::new();
        args.insert("path".to_string(), Value::path(path_str));
        match host.invoke("fs", "exists", &args) {
            Ok(Value::Bool(b)) => {
                if !out_exists.is_null() {
                    *out_exists = if b { 1 } else { 0 };
                }
                0
            }
            Ok(Value::Err(ed)) => {
                let msg = err_detail_to_string(&ed.detail);
                write_err(&ed.code, &msg, err_code, err_code_len, err_msg, err_msg_len);
                1
            }
            Ok(_) => {
                write_err(
                    "SELFHOST_SANDBOX",
                    "unexpected fs.exists result",
                    err_code,
                    err_code_len,
                    err_msg,
                    err_msg_len,
                );
                -1
            }
            Err((code, msg)) => {
                write_err(&code, &msg, err_code, err_code_len, err_msg, err_msg_len);
                -1
            }
        }
    }));
    match res {
        Ok(rc) => rc,
        Err(_) => {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
                write_err(
                    "SELFHOST_PANIC",
                    "panic inside host fs.exists callback",
                    err_code,
                    err_code_len,
                    err_msg,
                    err_msg_len,
                );
            }));
            -1
        }
    }
}

#[cfg(dado_native_selfhost)]
unsafe extern "C" fn host_fs_stat(
    ctx: *mut c_void,
    path: *const c_char,
    path_len: usize,
    out_exists: *mut c_int,
    out_is_dir: *mut c_int,
    out_size: *mut i64,
    err_code: *mut *mut c_char,
    err_code_len: *mut usize,
    err_msg: *mut *mut c_char,
    err_msg_len: *mut usize,
) -> c_int {
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        if !out_exists.is_null() {
            *out_exists = 0;
        }
        if !out_is_dir.is_null() {
            *out_is_dir = 0;
        }
        if !out_size.is_null() {
            *out_size = 0;
        }
        if ctx.is_null() {
            write_err(
                "SELFHOST_SANDBOX",
                "null sandbox ctx in fs.stat",
                err_code,
                err_code_len,
                err_msg,
                err_msg_len,
            );
            return -1;
        }
        let path_str = match c_bytes_to_str(path, path_len) {
            Ok(s) => s,
            Err(m) => {
                write_err("ARG_ERR", m, err_code, err_code_len, err_msg, err_msg_len);
                return -1;
            }
        };
        let host = &mut *(ctx as *mut SelfhostSandboxHost);
        let mut args = BTreeMap::new();
        args.insert("path".to_string(), Value::path(path_str));
        match host.invoke("fs", "stat", &args) {
            Ok(Value::Ok(inner)) => {
                if let Value::Record(rec) = *inner {
                    let exists = matches!(rec.get("exists"), Some(Value::Bool(true)));
                    let is_dir = matches!(rec.get("is_dir"), Some(Value::Bool(true)));
                    let size = match rec.get("size") {
                        Some(Value::Int(n)) => *n,
                        _ => 0,
                    };
                    if !out_exists.is_null() {
                        *out_exists = if exists { 1 } else { 0 };
                    }
                    if !out_is_dir.is_null() {
                        *out_is_dir = if is_dir { 1 } else { 0 };
                    }
                    if !out_size.is_null() {
                        *out_size = size;
                    }
                    0
                } else {
                    write_err(
                        "SELFHOST_SANDBOX",
                        "unexpected fs.stat record",
                        err_code,
                        err_code_len,
                        err_msg,
                        err_msg_len,
                    );
                    -1
                }
            }
            Ok(Value::Err(ed)) => {
                let msg = err_detail_to_string(&ed.detail);
                write_err(&ed.code, &msg, err_code, err_code_len, err_msg, err_msg_len);
                1
            }
            Ok(_) => {
                write_err(
                    "SELFHOST_SANDBOX",
                    "unexpected fs.stat result",
                    err_code,
                    err_code_len,
                    err_msg,
                    err_msg_len,
                );
                -1
            }
            Err((code, msg)) => {
                write_err(&code, &msg, err_code, err_code_len, err_msg, err_msg_len);
                -1
            }
        }
    }));
    match res {
        Ok(rc) => rc,
        Err(_) => {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
                write_err(
                    "SELFHOST_PANIC",
                    "panic inside host fs.stat callback",
                    err_code,
                    err_code_len,
                    err_msg,
                    err_msg_len,
                );
            }));
            -1
        }
    }
}

#[cfg(dado_native_selfhost)]
unsafe extern "C" fn host_fs_write(
    ctx: *mut c_void,
    path: *const c_char,
    path_len: usize,
    data: *const c_char,
    data_len: usize,
    err_code: *mut *mut c_char,
    err_code_len: *mut usize,
    err_msg: *mut *mut c_char,
    err_msg_len: *mut usize,
) -> c_int {
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        if ctx.is_null() {
            write_err(
                "SELFHOST_SANDBOX",
                "null sandbox ctx in fs.write",
                err_code,
                err_code_len,
                err_msg,
                err_msg_len,
            );
            return -1;
        }
        let path_str = match c_bytes_to_str(path, path_len) {
            Ok(s) => s,
            Err(m) => {
                write_err("ARG_ERR", m, err_code, err_code_len, err_msg, err_msg_len);
                return -1;
            }
        };
        let text_str = match c_bytes_to_str(data, data_len) {
            Ok(s) => s,
            Err(m) => {
                write_err("ARG_ERR", m, err_code, err_code_len, err_msg, err_msg_len);
                return -1;
            }
        };
        let host = &mut *(ctx as *mut SelfhostSandboxHost);
        let mut args = BTreeMap::new();
        args.insert("path".to_string(), Value::path(path_str));
        args.insert("text".to_string(), Value::from_string(text_str.to_string()));
        match host.invoke("fs", "write", &args) {
            Ok(Value::Ok(_)) => 0,
            Ok(Value::Err(ed)) => {
                let msg = err_detail_to_string(&ed.detail);
                write_err(&ed.code, &msg, err_code, err_code_len, err_msg, err_msg_len);
                1
            }
            Ok(_) => {
                write_err(
                    "SELFHOST_SANDBOX",
                    "unexpected fs.write result",
                    err_code,
                    err_code_len,
                    err_msg,
                    err_msg_len,
                );
                -1
            }
            Err((code, msg)) => {
                write_err(&code, &msg, err_code, err_code_len, err_msg, err_msg_len);
                -1
            }
        }
    }));
    match res {
        Ok(rc) => rc,
        Err(_) => {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
                write_err(
                    "SELFHOST_PANIC",
                    "panic inside host fs.write callback",
                    err_code,
                    err_code_len,
                    err_msg,
                    err_msg_len,
                );
            }));
            -1
        }
    }
}

/// Invoke the embedded native C99 selfhost compiler with a JSON request object and sandbox host.
/// Returns `Ok(output_json)` or `Err((code, msg))` on runtime/sandbox fault.
#[cfg(dado_native_selfhost)]
pub(crate) fn invoke_native(
    host: &mut SelfhostSandboxHost,
    req_json: &JsonValue,
) -> Result<JsonValue, (String, String)> {
    let req_str = serde_json::to_string(req_json)
        .map_err(|e| ("SELFHOST_JSON".to_string(), format!("failed to serialize request: {}", e)))?;
    let _guard = NATIVE_SELFHOST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let sandbox = DadoHostSandbox {
        ctx: (host as *mut SelfhostSandboxHost).cast::<c_void>(),
        fs_read: host_fs_read,
        fs_exists: host_fs_exists,
        fs_stat: host_fs_stat,
        fs_write: host_fs_write,
        free_host_buf: host_free_buf,
    };
    let mut out_len: usize = 0;
    let mut out_is_err: c_int = 0;
    let raw_ptr = unsafe {
        dado_selfhost_invoke_json(
            &sandbox,
            req_str.as_ptr().cast::<c_char>(),
            req_str.len(),
            &mut out_len,
            &mut out_is_err,
        )
    };
    let _c_str_guard = CStrGuard(raw_ptr);
    if raw_ptr.is_null() {
        return Err((
            "SELFHOST_NATIVE".to_string(),
            "native selfhost returned null response".to_string(),
        ));
    }
    let slice = unsafe { std::slice::from_raw_parts(raw_ptr as *const u8, out_len) };
    let parsed: JsonValue = serde_json::from_slice(slice).map_err(|e| {
        (
            "SELFHOST_JSON".to_string(),
            format!("invalid JSON from native selfhost: {}", e),
        )
    })?;
    if out_is_err != 0 {
        let code = parsed
            .get("code")
            .and_then(|v| v.as_str())
            .unwrap_or("VM001")
            .to_string();
        let msg = parsed
            .get("msg")
            .and_then(|v| v.as_str())
            .unwrap_or("native selfhost fault")
            .to_string();
        return Err((code, msg));
    }
    Ok(parsed)
}

#[cfg(not(dado_native_selfhost))]
pub(crate) fn invoke_native(
    _host: &mut SelfhostSandboxHost,
    _req_json: &JsonValue,
) -> Result<JsonValue, (String, String)> {
    Err((
        "SELFHOST_NATIVE".to_string(),
        "native selfhost library is not compiled into this binary".to_string(),
    ))
}
