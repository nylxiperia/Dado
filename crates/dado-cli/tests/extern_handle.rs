mod common;
use common::*;

#[test]
fn test_v013_extern_native_pkg_e2e_handle_raii_ext002_and_debug_alloc() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let pkg_dir = root.join("packages").join("counter");
    let native_dir = pkg_dir.join("native");
    std::fs::create_dir_all(&native_dir).unwrap();

    std::fs::write(
        root.join("dado.toml"),
        r#"[project]
name = "counter-app"
entry = "main.dado"

[packages]
counter = { path = "./packages/counter" }
"#,
    )
    .unwrap();

    std::fs::write(
        pkg_dir.join("dado.toml"),
        r#"[project]
name = "counter"
entry = "mod.dado"

[extern]
c_sources = ["./native/counter.c"]
"#,
    )
    .unwrap();

    std::fs::write(
        pkg_dir.join("mod.dado"),
        r#"@extern(abi: "c", symbol: "ext_counter_new", cap: "host.counter")
fn counter_new(init: int, label: str) -> handle<Counter>!

@extern(abi: "c", symbol: "ext_counter_add", cap: "host.counter")
fn counter_add(h: handle<Counter>, delta: int) -> int!

@extern(abi: "c", symbol: "ext_counter_get", cap: "host.counter")
fn counter_get(h: handle<Counter>) -> int!

@extern(abi: "c", symbol: "ext_counter_close", cap: "host.counter")
fn counter_close(h: handle<Counter>) -> bool

@extern(abi: "c", symbol: "ext_counter_drop_count", cap: "host.counter")
fn counter_drop_count() -> int

@extern(abi: "c", symbol: "ext_counter_echo_bundle", cap: "host.counter")
fn counter_echo_bundle(raw: bytes, note: str, xs: list<int>, meta: { k: str }) -> { raw: bytes, note: str, sum: int, tag: str }!
"#,
    )
    .unwrap();

    let counter_c_path = native_dir.join("counter.c");
    std::fs::write(
        &counter_c_path,
        r#"#include "dado_extern.h"
#include <stdlib.h>
#include <string.h>

typedef struct CounterState {
    int64_t val;
    char* label;
} CounterState;

static int64_t g_counter_drops = 0;

static void counter_dtor(void* ptr) {
    CounterState* st = (CounterState*)ptr;
    if (st) {
        free(st->label);
        free(st);
        g_counter_drops++;
    }
}

DadoVal ext_counter_new(DadoVal init_v, DadoVal label_v) {
    if (!dado_ext_is_int(init_v) || !dado_ext_is_str(label_v)) {
        return dado_ext_err("BAD_ARG", "expected (int, str)");
    }
    int64_t init = dado_ext_as_int(init_v);
    size_t llen = 0;
    const char* ls = dado_ext_as_str(label_v, &llen);
    CounterState* st = (CounterState*)malloc(sizeof(CounterState));
    if (!st) return dado_ext_hard_err("VM_OOM", "oom");
    st->val = init;
    st->label = (char*)malloc(llen + 1u);
    if (!st->label) {
        free(st);
        return dado_ext_hard_err("VM_OOM", "oom");
    }
    if (llen > 0u) memcpy(st->label, ls, llen);
    st->label[llen] = '\0';
    return dado_ext_ok(dado_ext_handle_new("Counter", st, counter_dtor));
}

DadoVal ext_counter_add(DadoVal h, DadoVal delta_v) {
    if (!dado_ext_is_handle(h, "Counter") || dado_ext_handle_is_closed(h)) {
        return dado_ext_hard_err("EXT002", "use-after-close on handle 'Counter'");
    }
    CounterState* st = (CounterState*)dado_ext_handle_get(h, "Counter");
    if (!st) return dado_ext_hard_err("EXT002", "null counter handle");
    st->val += dado_ext_as_int(delta_v);
    return dado_ext_ok(dado_ext_int(st->val));
}

DadoVal ext_counter_get(DadoVal h) {
    if (!dado_ext_is_handle(h, "Counter") || dado_ext_handle_is_closed(h)) {
        return dado_ext_hard_err("EXT002", "use-after-close on handle 'Counter'");
    }
    CounterState* st = (CounterState*)dado_ext_handle_get(h, "Counter");
    if (!st) return dado_ext_hard_err("EXT002", "null counter handle");
    return dado_ext_ok(dado_ext_int(st->val));
}

DadoVal ext_counter_close(DadoVal h) {
    bool first = dado_ext_handle_close(h, "Counter");
    bool second = dado_ext_handle_close(h, "Counter");
    return dado_ext_bool(first && !second);
}

DadoVal ext_counter_drop_count(void) {
    return dado_ext_int(g_counter_drops);
}

DadoVal ext_counter_echo_bundle(DadoVal raw_v, DadoVal note_v, DadoVal xs_v, DadoVal meta_v) {
    if (!dado_ext_is_bytes(raw_v) || !dado_ext_is_str(note_v) || !dado_ext_is_list(xs_v) || !dado_ext_is_rec(meta_v)) {
        return dado_ext_err("BAD_ARG", "invalid bundle args");
    }
    size_t blen = 0;
    const uint8_t* bp = dado_ext_as_bytes(raw_v, &blen);
    uint8_t* out_b = (uint8_t*)malloc(blen + 1u);
    if (!out_b) return dado_ext_hard_err("VM_OOM", "oom");
    for (size_t i = 0; i < blen; i++) out_b[i] = (uint8_t)(bp[i] ^ 0x01u);
    DadoVal out_bytes = dado_ext_bytes(out_b, blen);
    free(out_b);

    size_t nlen = 0;
    const char* ns = dado_ext_as_str(note_v, &nlen);
    DadoVal out_note = dado_ext_str(ns, nlen);

    int64_t sum = 0;
    size_t xlen = dado_ext_list_len(xs_v);
    for (size_t i = 0; i < xlen; i++) {
        sum += dado_ext_as_int(dado_ext_list_get(xs_v, i));
    }

    DadoVal tag_v = dado_ext_rec_has(meta_v, "k")
        ? dado_ext_retain(dado_ext_rec_get(meta_v, "k"))
        : dado_ext_cstr("missing");

    DadoVal rec = dado_ext_rec_new();
    dado_ext_rec_set(&rec, "raw", out_bytes);
    dado_ext_rec_set(&rec, "note", out_note);
    dado_ext_rec_set(&rec, "sum", dado_ext_int(sum));
    dado_ext_rec_set(&rec, "tag", tag_v);
    return dado_ext_ok(rec);
}
"#,
    )
    .unwrap();

    let main_p = root.join("main.dado");
    std::fs::write(
        &main_p,
        r#"use "@counter" { counter_new, counter_add, counter_get, counter_close, counter_drop_count, counter_echo_bundle }

cell counter_demo {
  cap host.counter
  in  { mode: str = "ok" }
  out {
    h1_str: str,
    h1_closed_str: str,
    eq_same: bool,
    neq_str: bool,
    val_after_add: int,
    drops_after_scope: int,
    closed1: bool,
    closed2: bool,
    drops_after_close: int,
    bundle_hex: str,
    bundle_note: str,
    bundle_sum: int,
    bundle_tag: str
  }
  run {
    if mode == "uac" {
      let h = counter_new(init: 7, label: "uac")?
      let alias = h
      let _c = counter_close(h)
      let bad_val = counter_get(alias) !? -999
      ret {
        h1_str: "",
        h1_closed_str: "",
        eq_same: false,
        neq_str: false,
        val_after_add: bad_val,
        drops_after_scope: 0,
        closed1: true,
        closed2: false,
        drops_after_close: 0,
        bundle_hex: "",
        bundle_note: "",
        bundle_sum: 0,
        bundle_tag: ""
      }
    }
    if mode == "json_iso005" {
      let h = counter_new(init: 1, label: "j")?
      let dyn_h: any = h
      let _s = data.to_json(dyn_h) !? "swallowed"
      ret {
        h1_str: _s,
        h1_closed_str: "",
        eq_same: false,
        neq_str: false,
        val_after_add: 0,
        drops_after_scope: 0,
        closed1: false,
        closed2: false,
        drops_after_close: 0,
        bundle_hex: "",
        bundle_note: "",
        bundle_sum: 0,
        bundle_tag: ""
      }
    }

    let h1 = counter_new(init: 10, label: "main")?
    let h1_alias = h1
    let h1_str = str(h1)
    let eq_same = h1 == h1_alias
    let neq_str = h1 != "<handle:Counter#1>"
    let _added = counter_add(h: h1, delta: 5)?
    let val_after_add = counter_get(h1)?

    // Perceus RC deterministic automatic dtor on two temporary handles leaving scope
    let _scoped = {
      let t1 = counter_new(init: 1, label: "t1")?
      let t2 = counter_new(init: 2, label: "t2")?
      let _both = [t1, t2]
      f"{t1}|{t2}"
    }
    let drops_after_scope = counter_drop_count()

    let closed1 = counter_close(h1)
    let h1_closed_str = str(h1)
    let drops_after_close = counter_drop_count()

    let b = counter_echo_bundle(
      raw: bytes.from_str("AB"),
      note: "ffi-ok",
      xs: [10, 20, 30],
      meta: { k: "v13" }
    )?

    {
      h1_str:,
      h1_closed_str:,
      eq_same:,
      neq_str:,
      val_after_add:,
      drops_after_scope:,
      closed1:,
      closed2: false,
      drops_after_close:,
      bundle_hex: bytes.to_hex(b.raw),
      bundle_note: b.note,
      bundle_sum: b.sum,
      bundle_tag: b.tag
    }
  }
}
"#,
    )
    .unwrap();

    let main_s = main_p.to_string_lossy().to_string();

    // 1. `dado build --native` compiles & links @counter/native/counter.c into a single executable
    let native_bin = root.join(if cfg!(windows) { "counter_demo.exe" } else { "counter_demo" });
    let (bld_ok, bld_v) = run_dado_in(
        root,
        &[
            "build",
            &main_s,
            "--native",
            "-o",
            &native_bin.to_string_lossy(),
        ],
    );
    assert!(bld_ok && bld_v["ok"] == true, "dado build --native failed: {}", bld_v);

    // 2. Run built native binary: happy path (handle display, eq, Perceus RAII auto-dtor, idempotent close, FFI containers)
    let (ok_run, val_run, err_run) = run_native_bin(&native_bin, &[]);
    assert!(ok_run && val_run["ok"] == true, "native run failed: {} stderr={}", val_run, err_run);
    let out = &val_run["out"];
    assert_eq!(out["h1_str"], "<handle:Counter#1>");
    assert_eq!(out["h1_closed_str"], "<handle:Counter#1:closed>");
    assert_eq!(out["eq_same"], true);
    assert_eq!(out["neq_str"], true);
    assert_eq!(out["val_after_add"], 15);
    assert_eq!(out["drops_after_scope"], 2, "Perceus must deterministically drop 2 scoped handles");
    assert_eq!(out["closed1"], true);
    assert_eq!(out["closed2"], false);
    assert_eq!(out["drops_after_close"], 3, "explicit close must run dtor once (total 3)");
    assert_eq!(out["bundle_hex"], "4043"); // 'A' (0x41)^1 = 0x40, 'B' (0x42)^1 = 0x43
    assert_eq!(out["bundle_note"], "ffi-ok");
    assert_eq!(out["bundle_sum"], 60);
    assert_eq!(out["bundle_tag"], "v13");

    // 3. Use-after-close -> hard EXT002 (NOT swallowed by !?)
    let (uac_ok, uac_val, _) = run_native_bin(&native_bin, &["--mode", "uac"]);
    assert!(!uac_ok && uac_val["ok"] == false, "expected uac failure, got: {}", uac_val);
    assert_eq!(uac_val["code"], "EXT002", "expected EXT002 on use-after-close: {}", uac_val);

    // 4. Runtime data.to_json on erased handle -> hard ISO005 (NOT swallowed by !?)
    let (j_ok, j_val, _) = run_native_bin(&native_bin, &["--mode", "json_iso005"]);
    assert!(!j_ok && j_val["ok"] == false, "expected json_iso005 failure, got: {}", j_val);
    assert_eq!(j_val["code"], "ISO005", "expected ISO005 on to_json(handle): {}", j_val);

    // 5. Strict multi-TU C99 `-Wall -Wextra -Werror -DDADO_RT_DEBUG_ALLOC` compile & 0-leak verification
    let emitted_c = root.join("emitted_counter.c");
    let (em_ok, em_v) = run_dado_in(
        root,
        &["build", &main_s, "--emit-c", &emitted_c.to_string_lossy()],
    );
    assert!(em_ok && em_v["ok"] == true, "emit-c failed: {}", em_v);

    let rt_include = workspace_root().join("crates/dado-cli/src/runtime_c");
    let cc = find_test_c_compiler();
    let dbg_bin = root.join(if cfg!(windows) { "counter_dbg.exe" } else { "counter_dbg" });
    let mut cmd = Command::new(&cc);
    cmd.args([
        "-std=c99",
        "-O2",
        "-Wall",
        "-Wextra",
        "-Werror",
        "-Wno-unused-function",
        "-DDADO_RT_DEBUG_ALLOC",
    ]);
    cmd.arg("-I").arg(&rt_include);
    #[cfg(windows)]
    cmd.arg("-Wl,--stack,16777216");
    cmd.arg("-o").arg(&dbg_bin).arg(&emitted_c).arg(&counter_c_path);
    #[cfg(not(windows))]
    cmd.arg("-lm");
    let cc_out = cmd.output().expect("failed to invoke C compiler for counter_dbg");
    assert!(
        cc_out.status.success(),
        "counter_dbg -Werror -DDADO_RT_DEBUG_ALLOC compile failed:\n{}",
        String::from_utf8_lossy(&cc_out.stderr)
    );

    for mode in ["ok", "uac", "json_iso005"] {
        let (ok_d, val_d, err_d) = run_native_bin(&dbg_bin, &["--mode", mode]);
        assert!(!err_d.contains("DADO_RT_LEAK"), "memory leak in mode {}: {}", mode, err_d);
        assert!(!err_d.contains("DADO_RT_DOUBLE_FREE"), "double free in mode {}: {}", mode, err_d);
        if mode == "ok" {
            assert!(ok_d && val_d["ok"] == true, "dbg ok failed: {}", val_d);
            assert_eq!(val_d["out"]["drops_after_scope"], 2);
            assert_eq!(val_d["out"]["drops_after_close"], 3);
        } else if mode == "uac" {
            assert!(!ok_d && val_d["code"] == "EXT002", "dbg uac failed: {}", val_d);
        } else {
            assert!(!ok_d && val_d["code"] == "ISO005", "dbg json_iso005 failed: {}", val_d);
        }
    }

    // 6. Runtime cell boundary output leak (out { val: any } returning a handle) -> hard ISO005 & 0 leaks
    let leak_p = root.join("leak_out.dado");
    std::fs::write(
        &leak_p,
        r#"use "@counter" { counter_new }

cell leak_cell {
  cap host.counter
  out { leaked: any }
  run {
    let h = counter_new(init: 1, label: "x")?
    { leaked: h }
  }
}
"#,
    )
    .unwrap();
    let leak_c = root.join("leak_out.c");
    let (lem_ok, lem_v) = run_dado_in(
        root,
        &["build", &leak_p.to_string_lossy(), "--emit-c", &leak_c.to_string_lossy()],
    );
    assert!(lem_ok && lem_v["ok"] == true, "emit-c leak_out failed: {}", lem_v);
    let leak_bin = root.join(if cfg!(windows) { "leak_out.exe" } else { "leak_out" });
    let mut lcmd = Command::new(&cc);
    lcmd.args([
        "-std=c99",
        "-O2",
        "-Wall",
        "-Wextra",
        "-Werror",
        "-Wno-unused-function",
        "-DDADO_RT_DEBUG_ALLOC",
    ]);
    lcmd.arg("-I").arg(&rt_include);
    #[cfg(windows)]
    lcmd.arg("-Wl,--stack,16777216");
    lcmd.arg("-o").arg(&leak_bin).arg(&leak_c).arg(&counter_c_path);
    #[cfg(not(windows))]
    lcmd.arg("-lm");
    let lcc = lcmd.output().expect("compile leak_out");
    assert!(lcc.status.success(), "leak_out compile failed:\n{}", String::from_utf8_lossy(&lcc.stderr));
    let (lok, lval, lerr) = run_native_bin(&leak_bin, &[]);
    assert!(!lok && lval["code"] == "ISO005", "expected ISO005 on returning handle via out any: {}", lval);
    assert!(!lerr.contains("DADO_RT_LEAK"), "leak on ISO005 output reject: {}", lerr);
}

#[test]
fn test_v013_extern_mock_cap_offline_test_and_diagnostics() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let pkg_dir = root.join("packages").join("counter");
    std::fs::create_dir_all(&pkg_dir).unwrap();

    std::fs::write(
        root.join("dado.toml"),
        r#"[project]
name = "counter-diag"
entry = "main.dado"

[packages]
counter = { path = "./packages/counter" }
"#,
    )
    .unwrap();

    let pkg_mod = pkg_dir.join("mod.dado");
    std::fs::write(
        &pkg_mod,
        r#"@extern(abi: "c", symbol: "ext_counter_new", cap: "host.counter")
fn counter_new(init: int) -> handle<Counter>!

@extern(abi: "c", symbol: "ext_counter_get", cap: "host.counter")
fn counter_get(h: handle<Counter>) -> int!
"#,
    )
    .unwrap();

    let main_p = root.join("main.dado");
    std::fs::write(
        &main_p,
        r#"use "@counter" { counter_new, counter_get }

cell use_counter {
  cap host
  in  { init: int = 5, mode: str = "ok" }
  out { label: str, val: int }
  run {
    let h = counter_new(init)?
    if mode == "to_json" {
      let dyn_h: any = h
      let _j = data.to_json(dyn_h) !? "swallowed"
      ret { label: _j, val: 0 }
    }
    let val = counter_get(h)?
    { label: str(h), val: }
  }
}
"#,
    )
    .unwrap();
    let main_s = main_p.to_string_lossy().to_string();

    // 1. Offline `dado test --mock-cap` without compiling any C code (also verifies broad `cap host` satisfies `host.counter`)
    let mock_p = root.join("mock.json");
    std::fs::write(
        &mock_p,
        r#"{
  "extern.ext_counter_new": { "$handle": { "tag": "Counter", "id": 7 } },
  "extern.ext_counter_get": 42
}"#,
    )
    .unwrap();
    let (tok, tv) = run_dado_in(
        root,
        &[
            "test",
            &main_s,
            "use_counter",
            "--in",
            r#"{"init":5,"mode":"ok"}"#,
            "--mock-cap",
            &mock_p.to_string_lossy(),
        ],
    );
    assert!(tok && tv["ok"] == true, "offline mock-cap test failed: {}", tv);
    assert_eq!(tv["out"]["label"], "<handle:Counter#7>");
    assert_eq!(tv["out"]["val"], 42);

    // 1b. VM runtime data.to_json on erased handle -> hard ISO005 (not swallowed by !?)
    let (tok_j, tv_j) = run_dado_in(
        root,
        &[
            "test",
            &main_s,
            "use_counter",
            "--in",
            r#"{"init":5,"mode":"to_json"}"#,
            "--mock-cap",
            &mock_p.to_string_lossy(),
        ],
    );
    assert!(!tok_j && tv_j["code"] == "ISO005", "expected VM runtime ISO005 on to_json(handle): {}", tv_j);

    // 2. Unmocked `dado run` -> hard EXT001
    let (rok, rv) = run_dado_in(root, &["run", &main_s]);
    assert!(!rok && rv["code"] == "EXT001", "expected EXT001 on unmocked dado run: {}", rv);

    // 3. Default bytecode `dado build` rejects @extern with BLD002
    let bc_out = root.join(if cfg!(windows) { "bc.exe" } else { "bc" });
    let (bc_ok, bc_v) = run_dado_in(root, &["build", &main_s, "-o", &bc_out.to_string_lossy()]);
    assert!(!bc_ok && bc_v["code"] == "BLD002", "expected BLD002 for bytecode build with @extern: {}", bc_v);

    // 4. Non-"c" ABI -> BLD005 under both --emit-c and --native
    let js_p = root.join("js_abi.dado");
    std::fs::write(
        &js_p,
        r#"@extern(abi: "js", symbol: "js_ping", cap: "host.js")
fn js_ping() -> int

cell ping {
  cap host.js
  out { v: int }
  run { { v: js_ping() } }
}
"#,
    )
    .unwrap();
    let (js_ok, js_v) = run_dado_in(
        root,
        &["build", &js_p.to_string_lossy(), "--emit-c", &root.join("js.c").to_string_lossy()],
    );
    assert!(!js_ok, "expected BLD005 on abi:js: {}", js_v);
    let js_str = serde_json::to_string(&js_v).unwrap();
    assert!(js_str.contains("BLD005"), "expected BLD005 in output: {}", js_str);

    // 5. Static isolation & type diagnostics matrix
    let diag_cases: &[(&str, &str, &str)] = &[
        (
            "iso002_wire.dado",
            r#"@extern(abi: "c", symbol: "c_op", cap: "host.x")
fn c_op() -> int

wire bad_w {
  out { x: int }
  { x: c_op() }
}
"#,
            "ISO002",
        ),
        (
            "iso003_fn.dado",
            r#"@extern(abi: "c", symbol: "c_op", cap: "host.x")
fn c_op() -> int

fn bad_f() -> int {
  c_op()
}

cell ok_c {
  out { x: int }
  run { { x: bad_f() } }
}
"#,
            "ISO003",
        ),
        (
            "cap001_missing.dado",
            r#"@extern(abi: "c", symbol: "c_op", cap: "host.x")
fn c_op() -> int

cell bad_c {
  out { x: int }
  run { { x: c_op() } }
}
"#,
            "CAP001",
        ),
        (
            "iso005_in.dado",
            r#"type HWrap = { h: handle<Db> }
cell bad_in {
  in  { w: HWrap }
  out { ok: bool }
  run { { ok: true } }
}
"#,
            "ISO005",
        ),
        (
            "iso005_out.dado",
            r#"@extern(abi: "c", symbol: "db_open", cap: "host.db")
fn db_open() -> handle<Db>

cell bad_out {
  cap host.db
  out { h: list<handle<Db>> }
  run { { h: [db_open()] } }
}
"#,
            "ISO005",
        ),
        (
            "iso005_static_json.dado",
            r#"@extern(abi: "c", symbol: "db_open", cap: "host.db")
fn db_open() -> handle<Db>

cell bad_json {
  cap host.db
  out { s: str }
  run {
    let h = db_open()
    { s: data.to_json(h)? }
  }
}
"#,
            "ISO005",
        ),
        (
            "typ002_handle_ops.dado",
            r#"@extern(abi: "c", symbol: "a_open", cap: "host.a")
fn a_open() -> handle<A>

@extern(abi: "c", symbol: "b_use", cap: "host.a")
fn b_use(h: handle<B>) -> int

cell bad_ops {
  cap host.a
  out { x: int }
  run {
    let a = a_open()
    let _1 = b_use(a)
    let _2 = a.len
    { x: a + 1 }
  }
}
"#,
            "TYP002",
        ),
        (
            "ext003_bad_sym.dado",
            r#"@extern(abi: "c", symbol: "bad;inject()", cap: "host.x")
fn bad_sym() -> int

cell c { out { x: int } run { { x: 1 } } }
"#,
            "EXT003",
        ),
        (
            "ext003_bad_abi.dado",
            r#"@extern(abi: "rust", symbol: "ok_sym", cap: "host.x")
fn bad_abi() -> int

cell c { out { x: int } run { { x: 1 } } }
"#,
            "EXT003",
        ),
        (
            "ext003_bad_cap.dado",
            r#"@extern(abi: "c", symbol: "ok_sym", cap: "1bad..cap")
fn bad_cap() -> int

cell c { out { x: int } run { { x: 1 } } }
"#,
            "EXT003",
        ),
        (
            "syn005_handle_no_tag.dado",
            r#"cell c {
  in  { x: handle }
  out { y: int }
  run { { y: 1 } }
}
"#,
            "SYN005",
        ),
        (
            "syn005_handle_builtin_tag.dado",
            r#"@extern(abi: "c", symbol: "mk", cap: "host.x")
fn mk() -> handle<int>

cell c { out { y: int } run { { y: 1 } } }
"#,
            "SYN005",
        ),
        (
            "syn005_extern_body.dado",
            r#"@extern(abi: "c", symbol: "mk", cap: "host.x")
fn mk() -> int { 1 }

cell c { out { y: int } run { { y: 1 } } }
"#,
            "SYN005",
        ),
    ];

    for (fname, src, want_code) in diag_cases {
        let p = root.join(fname);
        std::fs::write(&p, src).unwrap();
        let (ok, v) = run_dado_in(root, &["check", &p.to_string_lossy()]);
        assert!(!ok && v["ok"] == false, "expected {} to fail with {}, got: {}", fname, want_code, v);
        let diags = v["diagnostics"].as_array().expect("diagnostics array");
        assert!(
            diags.iter().any(|d| d["code"] == *want_code),
            "expected {} for {}, got diagnostics: {}",
            want_code,
            fname,
            v
        );
    }

    // 6. BLD003: path escape and invalid link_libs in [extern]
    let bad_proj_dir = tmp.path().join("bad_extern_cfg");
    std::fs::create_dir_all(&bad_proj_dir).unwrap();
    std::fs::write(
        bad_proj_dir.join("dado.toml"),
        r#"[project]
name = "bad-ext"
entry = "main.dado"

[extern]
c_sources = ["../escape.c"]
"#,
    )
    .unwrap();
    std::fs::write(
        bad_proj_dir.join("main.dado"),
        "cell c { out { x: int } run { { x: 1 } } }\n",
    )
    .unwrap();
    let (b3_ok, b3_v) = run_dado_in(
        &bad_proj_dir,
        &[
            "build",
            &bad_proj_dir.join("main.dado").to_string_lossy(),
            "--native",
            "-o",
            &bad_proj_dir.join("out.exe").to_string_lossy(),
        ],
    );
    assert!(!b3_ok && b3_v["code"] == "BLD003", "expected BLD003 on c_sources escape: {}", b3_v);

    std::fs::write(
        bad_proj_dir.join("dado.toml"),
        r#"[project]
name = "bad-ext"
entry = "main.dado"

[extern]
link_libs = ["-lmalicious"]
"#,
    )
    .unwrap();
    let (b3b_ok, b3b_v) = run_dado_in(
        &bad_proj_dir,
        &[
            "build",
            &bad_proj_dir.join("main.dado").to_string_lossy(),
            "--native",
            "-o",
            &bad_proj_dir.join("out.exe").to_string_lossy(),
        ],
    );
    assert!(!b3b_ok && b3b_v["code"] == "BLD003", "expected BLD003 on flag-like link_libs: {}", b3b_v);

    // 7. Formatter idempotency (`dado fix`) + Headless IDE (`map`, `def`, `refs`, `inspect`, `refactor rename`)
    let ide_dir = tmp.path().join("ide_extern");
    std::fs::create_dir_all(&ide_dir).unwrap();
    let ide_file = ide_dir.join("app.dado");
    std::fs::write(
        &ide_file,
        r#"@extern(abi: "c", symbol: "c_native_open", cap: "host.io")
fn open_res(path: str) -> handle<Res>!

cell run_res {
  cap host.io
  in  { p: str }
  out { label: str }
  run {
    let h = open_res(p)?
    { label: str(h) }
  }
}
"#,
    )
    .unwrap();
    let ide_s = ide_file.to_string_lossy().to_string();

    // 7a. `dado fix` round-trip idempotency
    let (fx1_ok, fx1_v) = run_dado_in(&ide_dir, &["fix", &ide_s]);
    assert!(fx1_ok && fx1_v["ok"] == true, "dado fix #1 failed: {}", fx1_v);
    let after_fix1 = std::fs::read_to_string(&ide_file).unwrap();
    assert!(
        after_fix1.contains(r#"@extern(abi: "c", symbol: "c_native_open", cap: "host.io")"#),
        "formatted file missing @extern header:\n{}",
        after_fix1
    );
    assert!(
        after_fix1.contains("fn open_res(path: str) -> handle<Res>!"),
        "formatted file missing extern fn signature:\n{}",
        after_fix1
    );
    assert!(
        !after_fix1.contains("handle<Res>! {"),
        "formatter must NOT add empty body to @extern fn:\n{}",
        after_fix1
    );
    let (fx2_ok, fx2_v) = run_dado_in(&ide_dir, &["fix", &ide_s]);
    assert!(fx2_ok && fx2_v["ok"] == true, "dado fix #2 failed: {}", fx2_v);
    let after_fix2 = std::fs::read_to_string(&ide_file).unwrap();
    assert_eq!(after_fix1, after_fix2, "dado fix on @extern + handle<Tag> must be 100% idempotent");

    // 7b. `dado map`, `def`, `refs`, `inspect`
    let (map_ok, map_v) = run_dado_in(&ide_dir, &["map", &ide_s]);
    assert!(map_ok, "dado map failed: {}", map_v);
    let fns_arr = map_v["fns"].as_array().unwrap();
    assert!(
        fns_arr.iter().any(|x| x.as_str().unwrap_or("").contains("c_native_open")),
        "dado map should show extern metadata: {}",
        map_v
    );

    let (def_ok, def_v) = run_dado_in(&ide_dir, &["def", &ide_s, "open_res"]);
    assert!(def_ok && def_v["ok"] == true, "dado def failed: {}", def_v);
    assert_eq!(def_v["defs"][0]["kind"], "extern_fn");
    assert!(def_v["defs"][0]["sig"].as_str().unwrap().contains("handle<Res>!"));

    let (refs_ok, refs_v) = run_dado_in(&ide_dir, &["refs", &ide_s, "open_res"]);
    assert!(refs_ok && refs_v["ok"] == true, "dado refs failed: {}", refs_v);
    assert_eq!(refs_v["count"], 1);

    let (ins_ok, ins_v) = run_dado_in(&ide_dir, &["inspect", &ide_s, "open_res"]);
    assert!(ins_ok && ins_v["ok"] == true, "dado inspect failed: {}", ins_v);
    assert_eq!(ins_v["kind"], "extern_fn");
    assert_eq!(ins_v["extern"]["symbol"], "c_native_open");
    assert_eq!(ins_v["extern"]["cap"], "host.io");
    assert_eq!(ins_v["ret"], "handle<Res>!");

    // 7c. `dado refactor rename` renames Dado fn name WITHOUT modifying C symbol string!
    let (ren_ok, ren_v) = run_dado_in(
        &ide_dir,
        &["refactor", "rename", &ide_s, "open_res", "acquire_res", "--apply"],
    );
    assert!(ren_ok && ren_v["ok"] == true, "dado refactor rename failed: {}", ren_v);
    let renamed_src = std::fs::read_to_string(&ide_file).unwrap();
    assert!(
        renamed_src.contains(r#"@extern(abi: "c", symbol: "c_native_open", cap: "host.io")"#),
        "refactor rename must preserve @extern symbol string:\n{}",
        renamed_src
    );
    assert!(
        renamed_src.contains("fn acquire_res(path: str) -> handle<Res>!"),
        "refactor rename must rename Dado fn declaration:\n{}",
        renamed_src
    );
    assert!(
        renamed_src.contains("acquire_res(p)?"),
        "refactor rename must rename call site:\n{}",
        renamed_src
    );
    let (chk_ren_ok, chk_ren_v) = run_dado_in(&ide_dir, &["check", &ide_s]);
    assert!(chk_ren_ok && chk_ren_v["ok"] == true, "renamed file failed check: {}", chk_ren_v);
}

#[test]
fn test_v013_audit_p0_p1_p2_all_regressions() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();

    // 1. [P0-1] Reserved C symbols (`dado_*`, `dado_ext_*`, `main`, C99 keywords) rejected with EXT003
    for (idx, bad_sym) in ["dado_ext_ok", "dado_foo", "main", "return", "_Bool"].iter().enumerate() {
        let p = root.join(format!("p0_1_bad_{}.dado", idx));
        std::fs::write(
            &p,
            format!(
                "@extern(abi: \"c\", symbol: \"{}\", cap: \"host.x\")\nfn bad() -> int\n\ncell c {{\n  cap host.x\n  out {{ n: int }}\n  run {{ {{ n: bad() }} }}\n}}\n",
                bad_sym
            ),
        )
        .unwrap();
        let (ok, v) = run_dado(&["check", &p.to_string_lossy()]);
        assert!(!ok && v["ok"] == false, "expected EXT003 for reserved symbol '{}': {}", bad_sym, v);
        assert!(
            v["diagnostics"]
                .as_array()
                .unwrap()
                .iter()
                .any(|d| d["code"] == "EXT003"),
            "expected EXT003 diagnostic for '{}', got: {}",
            bad_sym,
            v
        );
    }

    // 2. [P0-2] 3-branch & 4-branch recursive ADT passes `dado check` in milliseconds (no O(k^17) VM005 blowup)
    let rec_adt_p = root.join("p0_2_rec_adt.dado");
    std::fs::write(
        &rec_adt_p,
        r#"type Expr = enum(
  Num(int)
  | If({ cond: Expr, then_e: Expr, else_e: Expr })
  | Quad({ a: Expr, b: Expr, c: Expr, d: Expr })
)

cell eval_expr {
  in  { e: Expr }
  out { j: str, out_e: Expr }
  run {
    let j = data.to_json(e)?
    { j:, out_e: e }
  }
}
"#,
    )
    .unwrap();
    let t0 = std::time::Instant::now();
    let (rec_ok, rec_v) = run_dado(&["check", &rec_adt_p.to_string_lossy()]);
    let elapsed_ms = t0.elapsed().as_millis();
    assert!(rec_ok && rec_v["ok"] == true, "recursive ADT check failed: {}", rec_v);
    assert!(
        elapsed_ms < 5000,
        "recursive ADT check took too long ({} ms), cycle detection may be missing",
        elapsed_ms
    );

    // 3. [P1-1, P1-2, P1-3] Build a shared native + VM test package for:
    //    - 66-deep nested list hiding handle (ISO005 on out & to_json, EXT002 on closed handle)
    //    - Closure capturing closed handle passed into extern (EXT002)
    //    - Extern returning wrong handle tag or soft err on non-fallible (hard EXT004, not swallowed by !?)
    //    - Cell returning `err("soft", h)` across boundary -> hard ISO005 (VM & Native identical)
    let pkg_dir = root.join("packages").join("auditext");
    let native_dir = pkg_dir.join("native");
    std::fs::create_dir_all(&native_dir).unwrap();
    std::fs::write(
        root.join("dado.toml"),
        r#"[project]
name = "audit-app"
entry = "main.dado"

[packages]
auditext = { path = "./packages/auditext" }
"#,
    )
    .unwrap();
    std::fs::write(
        pkg_dir.join("dado.toml"),
        r#"[project]
name = "auditext"
entry = "mod.dado"

[extern]
c_sources = ["./native/auditext.c"]
"#,
    )
    .unwrap();
    std::fs::write(
        pkg_dir.join("mod.dado"),
        r#"@extern(abi: "c", symbol: "aud_open", cap: "host.aud")
fn aud_open() -> handle<Counter>!

@extern(abi: "c", symbol: "aud_close", cap: "host.aud")
fn aud_close(h: handle<Counter>) -> bool

@extern(abi: "c", symbol: "aud_inspect_any", cap: "host.aud")
fn aud_inspect_any(v: any) -> int

@extern(abi: "c", symbol: "aud_bad_tag", cap: "host.aud")
fn aud_bad_tag() -> handle<Counter>!

@extern(abi: "c", symbol: "aud_nonfallible_err", cap: "host.aud")
fn aud_nonfallible_err() -> int
"#,
    )
    .unwrap();
    let audit_c = native_dir.join("auditext.c");
    std::fs::write(
        &audit_c,
        r#"#include "dado_extern.h"
#include <stdlib.h>

static void aud_dtor(void* p) {
    free(p);
}

DadoVal aud_open(void) {
    int* box = (int*)malloc(sizeof(int));
    *box = 1;
    return dado_ext_ok(dado_ext_handle_new("Counter", box, aud_dtor));
}

DadoVal aud_close(DadoVal h) {
    return dado_ext_bool(dado_ext_handle_close(h, "Counter"));
}

DadoVal aud_inspect_any(DadoVal v) {
    (void)v;
    return dado_ext_int(99);
}

DadoVal aud_bad_tag(void) {
    int* box = (int*)malloc(sizeof(int));
    *box = 2;
    return dado_ext_ok(dado_ext_handle_new("Other", box, aud_dtor));
}

DadoVal aud_nonfallible_err(void) {
    return dado_ext_err("soft_boom", "should become EXT004");
}
"#,
    )
    .unwrap();

    let main_p = root.join("main.dado");
    std::fs::write(
        &main_p,
        r#"use "@auditext" { aud_open, aud_close, aud_inspect_any, aud_bad_tag, aud_nonfallible_err }

cell audit_cell {
  cap host.aud
  in  { mode: str = "ok" }
  out { v: any }
  run {
    if mode == "deep_out" {
      let h = aud_open()?
      let mut x: any = h
      let mut i = 0
      while i < 66 {
        x = [x]
        i = i + 1
      }
      ret { v: x }
    }
    if mode == "deep_json" {
      let h = aud_open()?
      let mut x: any = h
      let mut i = 0
      while i < 66 {
        x = [x]
        i = i + 1
      }
      let s = data.to_json(x) !? "swallowed"
      ret { v: s }
    }
    if mode == "deep_uac" {
      let h = aud_open()?
      let _c = aud_close(h)
      let mut x: any = h
      let mut i = 0
      while i < 66 {
        x = [x]
        i = i + 1
      }
      let n = aud_inspect_any(x)
      ret { v: n }
    }
    if mode == "closure_uac" {
      let h = aud_open()?
      let _c = aud_close(h)
      let cl: any = k => {
        let _s = str(h)
        k + 1
      }
      let n = aud_inspect_any(cl)
      ret { v: n }
    }
    if mode == "bad_tag" {
      let _r = aud_bad_tag() !? "swallowed"
      ret { v: "unreachable" }
    }
    if mode == "nonfallible_err" {
      let n = aud_nonfallible_err()
      ret { v: n }
    }
    if mode == "err_payload_handle" {
      let h = aud_open()?
      ret err("soft", h)
    }
    { v: "ok" }
  }
}

wire audit_wire {
  in  { mode: str = "ok" }
  out { res: any }
  run {
    let r = audit_cell(mode:) !? { v: "caught_soft" }
    { res: r }
  }
}
"#,
    )
    .unwrap();
    let main_s = main_p.to_string_lossy().to_string();

    // 3a. Native compile with strict `-Wall -Wextra -Werror -DDADO_RT_DEBUG_ALLOC` + run ALL modes
    let emitted_c = root.join("audit_emitted.c");
    let (em_ok, em_v) = run_dado_in(
        root,
        &["build", &main_s, "--emit-c", &emitted_c.to_string_lossy()],
    );
    assert!(em_ok && em_v["ok"] == true, "emit-c audit failed: {}", em_v);

    let rt_include = workspace_root().join("crates/dado-cli/src/runtime_c");
    let cc = find_test_c_compiler();
    let dbg_bin = root.join(if cfg!(windows) { "audit_dbg.exe" } else { "audit_dbg" });
    let mut cmd = Command::new(&cc);
    cmd.args([
        "-std=c99",
        "-O2",
        "-Wall",
        "-Wextra",
        "-Werror",
        "-Wno-unused-function",
        "-DDADO_RT_DEBUG_ALLOC",
    ]);
    cmd.arg("-I").arg(&rt_include);
    #[cfg(windows)]
    cmd.arg("-Wl,--stack,16777216");
    cmd.arg("-o").arg(&dbg_bin).arg(&emitted_c).arg(&audit_c);
    #[cfg(not(windows))]
    cmd.arg("-lm");
    let cc_out = cmd.output().expect("failed to compile audit_dbg");
    assert!(
        cc_out.status.success(),
        "audit_dbg -Werror -DDADO_RT_DEBUG_ALLOC compile failed:\n{}",
        String::from_utf8_lossy(&cc_out.stderr)
    );

    let native_expectations = [
        ("deep_out", "ISO005"),
        ("deep_json", "ISO005"),
        ("deep_uac", "EXT002"),
        ("closure_uac", "EXT002"),
        ("bad_tag", "EXT004"),
        ("nonfallible_err", "EXT004"),
        ("err_payload_handle", "ISO005"),
    ];
    for (mode, want_code) in native_expectations {
        let (ok_n, val_n, err_n) = run_native_bin(&dbg_bin, &["--mode", mode]);
        assert!(
            !err_n.contains("DADO_RT_LEAK"),
            "DADO_RT_LEAK in native mode '{}': {}",
            mode,
            err_n
        );
        assert!(
            !err_n.contains("DADO_RT_DOUBLE_FREE"),
            "DADO_RT_DOUBLE_FREE in native mode '{}': {}",
            mode,
            err_n
        );
        assert!(
            !ok_n && val_n["ok"] == false && val_n["code"] == want_code,
            "native mode '{}' expected hard fault {}, got: {}",
            mode,
            want_code,
            val_n
        );
    }

    // Also verify `dado build --native` works cleanly (exercises P2-2 Windows verbatim path stripping)
    let native_out = root.join(if cfg!(windows) { "audit_native.exe" } else { "audit_native" });
    let (bn_ok, bn_v) = run_dado_in(
        root,
        &["build", &main_s, "--native", "-o", &native_out.to_string_lossy()],
    );
    assert!(bn_ok && bn_v["ok"] == true, "dado build --native failed: {}", bn_v);

    // 3b. Rust VM `--mock-cap` parity for ALL modes (ISO005 deep_out/deep_json/err_payload_handle, EXT002 closed, EXT004 bad_tag/nonfallible_err)
    let vm_mock_open = root.join("vm_mock_open.json");
    std::fs::write(
        &vm_mock_open,
        r#"{
  "extern.aud_open": { "$handle": { "tag": "Counter", "id": 1 } },
  "extern.aud_bad_tag": { "$handle": { "tag": "Other", "id": 2 } },
  "extern.aud_nonfallible_err": { "err": { "code": "soft_boom", "detail": "nope" } }
}"#,
    )
    .unwrap();
    for (mode, want_code) in [
        ("deep_out", "ISO005"),
        ("deep_json", "ISO005"),
        ("bad_tag", "EXT004"),
        ("nonfallible_err", "EXT004"),
        ("err_payload_handle", "ISO005"),
    ] {
        let (ok_vm, val_vm) = run_dado_in(
            root,
            &[
                "test",
                &main_s,
                "audit_wire",
                "--in",
                &format!("{{\"mode\":\"{}\"}}", mode),
                "--mock-cap",
                &vm_mock_open.to_string_lossy(),
            ],
        );
        assert!(
            !ok_vm && val_vm["ok"] == false && val_vm["code"] == want_code,
            "VM mode '{}' expected hard fault {}, got: {}",
            mode,
            want_code,
            val_vm
        );
    }

    // 3c. VM closed-handle in 66-deep list AND closure capture -> EXT002
    let vm_mock_closed = root.join("vm_mock_closed.json");
    std::fs::write(
        &vm_mock_closed,
        r#"{
  "extern.aud_open": { "$handle": { "tag": "Counter", "id": 5, "closed": true } },
  "extern.aud_close": true,
  "extern.aud_inspect_any": 99
}"#,
    )
    .unwrap();
    // Note: aud_open returns handle<Counter>! so returning an already-closed handle from aud_open fails EXT004;
    // to test closed-handle argument detection in VM directly, use a separate tiny file with `-> any` factory.
    let vm_uac_p = root.join("vm_uac.dado");
    std::fs::write(
        &vm_uac_p,
        r#"@extern(abi: "c", symbol: "mk_closed_any", cap: "host.aud")
fn mk_closed_any() -> any

@extern(abi: "c", symbol: "take_any", cap: "host.aud")
fn take_any(v: any) -> int

cell test_uac {
  cap host.aud
  in  { mode: str }
  out { n: int }
  run {
    let h = mk_closed_any()
    if mode == "deep" {
      let mut x: any = h
      let mut i = 0
      while i < 66 {
        x = [x]
        i = i + 1
      }
      ret { n: take_any(x) }
    }
    let cl: any = k => {
      let _s = str(h)
      k + 1
    }
    { n: take_any(cl) }
  }
}
"#,
    )
    .unwrap();
    let vm_uac_mock = root.join("vm_uac_mock.json");
    std::fs::write(
        &vm_uac_mock,
        r#"{
  "extern.mk_closed_any": { "$handle": { "tag": "Counter", "id": 5, "closed": true } },
  "extern.take_any": 1
}"#,
    )
    .unwrap();
    for mode in ["deep", "closure"] {
        let (ok_u, val_u) = run_dado_in(
            root,
            &[
                "test",
                &vm_uac_p.to_string_lossy(),
                "test_uac",
                "--in",
                &format!("{{\"mode\":\"{}\"}}", mode),
                "--mock-cap",
                &vm_uac_mock.to_string_lossy(),
            ],
        );
        assert!(
            !ok_u && val_u["code"] == "EXT002",
            "VM closed handle mode '{}' expected EXT002, got: {}",
            mode,
            val_u
        );
    }

    // 4. [P1-4] Same (abi, symbol) declared with conflicting arity -> EXT003
    let arity_p = root.join("p1_4_arity.dado");
    std::fs::write(
        &arity_p,
        r#"@extern(abi: "c", symbol: "shared_sym", cap: "host.x")
fn f1(a: int) -> int

@extern(abi: "c", symbol: "shared_sym", cap: "host.x")
fn f2(a: int, b: int) -> int

cell c {
  cap host.x
  out { n: int }
  run { { n: f1(1) + f2(1, 2) } }
}
"#,
    )
    .unwrap();
    let (ar_ok, ar_v) = run_dado(&["check", &arity_p.to_string_lossy()]);
    assert!(!ar_ok && ar_v["ok"] == false, "expected EXT003 for arity conflict: {}", ar_v);
    assert!(
        ar_v["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "EXT003"),
        "expected EXT003 on conflicting @extern arity, got: {}",
        ar_v
    );

    // 5. [P2-1] Malformed `--mock-cap` handle `{"$handle":{"tag":"","id":-1}}` errors cleanly (no silent degrade)
    let bad_mock_p = root.join("p2_1_bad_mock.json");
    std::fs::write(
        &bad_mock_p,
        r#"{ "extern.mk_closed_any": { "$handle": { "tag": "", "id": -1 } } }"#,
    )
    .unwrap();
    let (bm_ok, bm_v) = run_dado_in(
        root,
        &[
            "test",
            &vm_uac_p.to_string_lossy(),
            "test_uac",
            "--in",
            r#"{"mode":"deep"}"#,
            "--mock-cap",
            &bad_mock_p.to_string_lossy(),
        ],
    );
    assert!(
        !bm_ok && bm_v["ok"] == false && bm_v["code"] == "EXT004",
        "expected EXT004 for malformed mock $handle, got: {}",
        bm_v
    );

    // 6. [P2-3a] `@extern(...)` missing `)` does NOT swallow following `fn`
    let missing_rp_p = root.join("p2_3_missing_rparen.dado");
    std::fs::write(
        &missing_rp_p,
        r#"@extern(abi: "c", symbol: "x", cap: "a.b"
fn my_ext(n: int) -> int

cell ok_cell {
  cap a.b
  out { n: int }
  run { { n: my_ext(1) } }
}
"#,
    )
    .unwrap();
    let (mr_ok, mr_v) = run_dado(&["check", &missing_rp_p.to_string_lossy()]);
    assert!(!mr_ok && mr_v["ok"] == false, "expected SYN001 for missing ')': {}", mr_v);
    let diags = mr_v["diagnostics"].as_array().unwrap();
    assert!(
        diags.iter().any(|d| d["code"] == "SYN001"),
        "expected SYN001 for missing ')': {}",
        mr_v
    );
    assert!(
        !diags.iter().any(|d| d["msg"].as_str().unwrap_or("").contains("unknown function 'my_ext'")),
        "missing ')' must NOT swallow following fn declaration: {}",
        mr_v
    );

    // 7. [P2-3b] `dado refactor rename` rejects renaming a type to built-in type names (`handle`, `int`, etc.) with REF003
    let ref_p = root.join("p2_3_refactor.dado");
    std::fs::write(
        &ref_p,
        r#"type Foo = { x: int }

cell c {
  in  { f: Foo }
  out { n: int }
  run { { n: f.x } }
}
"#,
    )
    .unwrap();
    for builtin_ty in ["handle", "int", "enum", "list", "map"] {
        let (rk_ok, rk_v) = run_dado_in(
            root,
            &[
                "refactor",
                "rename",
                &ref_p.to_string_lossy(),
                "Foo",
                builtin_ty,
            ],
        );
        assert!(
            !rk_ok && rk_v["ok"] == false && rk_v["code"] == "REF003",
            "expected REF003 renaming Foo -> '{}', got: {}",
            builtin_ty,
            rk_v
        );
    }
}
