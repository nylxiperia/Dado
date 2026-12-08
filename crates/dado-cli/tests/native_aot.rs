mod common;
use common::*;

#[test]
fn test_leap2_native_fib_fastpath_and_emit_c() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("fib.dado");
    std::fs::write(
        &src,
        r#"
fn fib(n: int) -> int {
  if n <= 1 { n } else { fib(n - 1) + fib(n - 2) }
}

cell main {
  in  { n: int = 35 }
  out { result: int }
  run { { result: fib(n) } }
}
"#,
    )
    .unwrap();

    let bin_path = tmp.path().join(if cfg!(windows) { "fib_native.exe" } else { "fib_native" });
    let c_path = tmp.path().join("fib_native.c");

    let (ok, bres) = run_dado(&[
        "build",
        &src.to_string_lossy(),
        "--native",
        "--emit-c",
        &c_path.to_string_lossy(),
        "-o",
        &bin_path.to_string_lossy(),
    ]);
    assert!(ok, "dado build --native --emit-c failed: {}", bres);
    assert_eq!(bres["ok"], true);
    assert_eq!(bres["mode"], "native");
    assert!(bres["compiler"].as_str().is_some_and(|s| !s.is_empty()), "missing compiler: {}", bres);
    assert!(bres["codegen_ms"].as_u64().is_some(), "missing codegen_ms: {}", bres);
    assert!(bres["cc_ms"].as_u64().is_some(), "missing cc_ms: {}", bres);
    assert!(bres["size_bytes"].as_u64().unwrap_or(0) > 10_000, "unexpected binary size: {}", bres);
    assert!(c_path.is_file(), "expected exported C file at {}", c_path.display());
    assert!(bin_path.is_file(), "expected native binary at {}", bin_path.display());

    // Verify self-contained C99 + unboxed primitive fast-path generation
    let c_text = std::fs::read_to_string(&c_path).unwrap();
    assert!(c_text.contains("DADO_RT_H"), "exported C must embed dado_rt.h");
    assert!(
        c_text.contains("int64_t d_m0_fnu_fib(int64_t"),
        "expected unboxed int64_t fast-path `d_m0_fnu_fib` in emitted C"
    );

    // Run native binary on fib(34) under default 20M SPEC step limit (18.45M calls),
    // verify fib(35) (29.86M calls) respects default 20M limit and succeeds with DADO_MAX_STEPS override,
    // and compare fib(20) against `dado run`.
    let (n34_ok, n34_val, _) = run_native_bin(&bin_path, &["--n", "34"]);
    assert!(n34_ok && n34_val["ok"] == true, "native fib(34) failed: {}", n34_val);
    assert_eq!(n34_val["out"]["result"], 5702887);

    let out_35 = Command::new(&bin_path)
        .env("DADO_MAX_STEPS", "40000000")
        .args(["--n", "35"])
        .output()
        .expect("failed to execute fib(35) with DADO_MAX_STEPS");
    assert!(out_35.status.success(), "native fib(35) with DADO_MAX_STEPS failed");
    let n_val: Value = serde_json::from_slice(&out_35.stdout).unwrap();
    assert_eq!(n_val["out"]["result"], 9227465);

    let (vm_ok, vm_val) = run_dado(&["run", &src.to_string_lossy(), "--n", "20"]);
    let (n20_ok, n20_val, _) = run_native_bin(&bin_path, &["--n", "20"]);
    assert!(vm_ok && n20_ok);
    assert_eq!(n20_val["out"], vm_val["out"]);
}

#[test]
fn test_leap2_native_examples_digest_parity() {
    let tmp = tempfile::tempdir().unwrap();
    let sample_json = tmp.path().join("items.json");
    std::fs::write(
        &sample_json,
        r#"[
  {"id": "a", "title": "Alpha", "score": 10},
  {"id": "b", "title": "Beta", "score": 95},
  {"id": "c", "title": "Gamma", "score": 42}
]"#,
    )
    .unwrap();

    let digest_main = workspace_root().join("examples/digest/main.dado");
    let bin_path = tmp.path().join(if cfg!(windows) { "digest_native.exe" } else { "digest_native" });

    let (ok, bres) = run_dado(&[
        "build",
        &digest_main.to_string_lossy(),
        "--native",
        "-o",
        &bin_path.to_string_lossy(),
    ]);
    assert!(ok, "digest native build failed: {}", bres);
    assert_eq!(bres["mode"], "native");

    // 1. `--schema` parity
    let (vm_sok, vm_schema) = run_dado(&["run", &digest_main.to_string_lossy(), "--schema"]);
    let (n_sok, n_schema, _) = run_native_bin(&bin_path, &["--schema"]);
    assert!(vm_sok && n_sok);
    assert_eq!(n_schema, vm_schema, "native --schema must match dado run --schema");

    // 2. Execution output parity
    let path_s = sample_json.to_string_lossy().to_string();
    let (vm_ok, vm_out) = run_dado(&["run", &digest_main.to_string_lossy(), "--path", &path_s, "--top", "2"]);
    let (n_ok, n_out, _) = run_native_bin(&bin_path, &["--path", &path_s, "--top", "2"]);
    assert!(vm_ok && n_ok, "vm={} native={}", vm_out, n_out);
    assert_eq!(n_out["ok"], true);
    assert_eq!(n_out["out"], vm_out["out"], "native digest output must match dado run");
}

#[test]
fn test_leap2_native_adt_match_and_cli_coercion() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("adt.dado");
    std::fs::write(
        &src,
        r#"
type Shape = enum(
  | Circle(float)
  | Rect({ w: float, h: float })
  | Point
)
type Mode = enum(
  | Fast
  | Safe
)

fn area(s: Shape) -> float {
  match s {
    Shape.Circle(r) => 3.0 * r * r
    Shape.Rect(box) => box.w * box.h
    Shape.Point => 0.0
  }
}

fn mode_tag(m: Mode) -> str {
  match m {
    Mode.Fast => "fast"
    Mode.Safe => "safe"
  }
}

cell eval_shape {
  in  { shape: Shape, mode: Mode = Mode.Safe }
  out { a: float, tag: str, built: Shape }
  run {
    let a = area(shape)
    let built = Shape.Rect({ w: 2.0, h: 5.0 })
    { a:, tag: mode_tag(mode), built: }
  }
}
"#,
    )
    .unwrap();

    let bin_path = tmp.path().join(if cfg!(windows) { "adt_native.exe" } else { "adt_native" });
    let (ok, bres) = run_dado(&[
        "build",
        &src.to_string_lossy(),
        "--native",
        "-o",
        &bin_path.to_string_lossy(),
    ]);
    assert!(ok, "adt native build failed: {}", bres);

    let cases: &[&[&str]] = &[
        &["--shape", r#"{"Circle":2.0}"#, "--mode", "Fast"],
        &["--shape", r#"{"Rect":{"w":3.5,"h":4.0}}"#],
        &["--shape", "Point", "--mode", "Safe"],
    ];
    for args in cases {
        let mut vm_args = vec!["run", src.to_str().unwrap()];
        vm_args.extend_from_slice(args);
        let (vm_ok, vm_v) = run_dado(&vm_args);
        let (n_ok, n_v, _) = run_native_bin(&bin_path, args);
        assert!(vm_ok && n_ok, "args={:?} vm={} native={}", args, vm_v, n_v);
        assert_eq!(n_v["out"], vm_v["out"], "ADT parity mismatch for {:?}", args);
    }

    // Invalid variant tag must fail with IN003 (matching `dado run`)
    let (bad_vm_ok, bad_vm_v) = run_dado(&["run", &src.to_string_lossy(), "--shape", r#"{"Triangle":1}"#]);
    let (bad_ok, bad_v, _) = run_native_bin(&bin_path, &["--shape", r#"{"Triangle":1}"#]);
    assert!(!bad_vm_ok && !bad_ok, "expected failure on unknown variant: vm={} native={}", bad_vm_v, bad_v);
    assert_eq!(bad_v["code"], bad_vm_v["code"], "error code parity mismatch: vm={} native={}", bad_vm_v, bad_v);
    assert_eq!(bad_v["code"], "IN003", "expected IN003 on unknown variant: {}", bad_v);
}

#[test]
fn test_leap2_native_mutable_paths_and_cow_isolation() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("mut_cow.dado");
    std::fs::write(
        &src,
        r#"
cell mut_cow {
  in  {}
  out { orig: any, mutated: any, popped: any, rem: any }
  run {
    let mut state = {
      items: [{ score: 10, tags: ["a"] }, { score: 20, tags: ["b"] }],
      meta: { keep: 1, drop_me: 99 },
      scopes: [{ x: 1 }]
    }
    let orig = state
    state.items[0].score = 42
    state.items[0].tags.push("z")
    let popped = state.items[1].tags.pop()
    state.scopes[0]["x"] = 777
    state.scopes[0]["y"] = 888
    let rem = state.meta.remove("drop_me")
    { orig:, mutated: state, popped:, rem: }
  }
}
"#,
    )
    .unwrap();

    let bin_path = tmp.path().join(if cfg!(windows) { "mut_cow_native.exe" } else { "mut_cow_native" });
    let (ok, bres) = run_dado(&[
        "build",
        &src.to_string_lossy(),
        "--native",
        "-o",
        &bin_path.to_string_lossy(),
    ]);
    assert!(ok, "mut_cow native build failed: {}", bres);

    let (vm_ok, vm_v) = run_dado(&["run", &src.to_string_lossy()]);
    let (n_ok, n_v, _) = run_native_bin(&bin_path, &[]);
    assert!(vm_ok && n_ok, "vm={} native={}", vm_v, n_v);
    assert_eq!(n_v["out"], vm_v["out"], "mut_cow parity mismatch");
    // Explicit COW snapshot isolation check
    assert_eq!(n_v["out"]["orig"]["items"][0]["score"], 10);
    assert_eq!(n_v["out"]["mutated"]["items"][0]["score"], 42);
    assert_eq!(n_v["out"]["orig"]["meta"]["drop_me"], 99);
    assert!(n_v["out"]["mutated"]["meta"].get("drop_me").is_none());
    assert_eq!(n_v["out"]["popped"], "b");
    assert_eq!(n_v["out"]["rem"], 99);
}

#[test]
fn test_leap2_native_closures_pipes_hofs_and_named_defaults() {
    let tmp = tempfile::tempdir().unwrap();
    let helper = tmp.path().join("helper.dado");
    std::fs::write(
        &helper,
        r#"
fn scale_add(x: int, factor: int, bias: int) -> int {
  x * factor + bias
}

cell scale_cell {
  in  { x: int, factor: int = 2, bias: int = 1 }
  out { y: int }
  run { { y: scale_add(x, factor, bias) } }
}
"#,
    )
    .unwrap();

    let src = tmp.path().join("hofs.dado");
    std::fs::write(
        &src,
        r#"
use "./helper.dado" { scale_add, scale_cell }

wire hof_demo {
  in  { mult: int = 3, bias: int = 10 }
  out { piped: list<int>, total: int, sorted: list<any>, grouped: any, label: str, spread: any }

  let xs = [1, 2, 3, 4, 5, 6]
  let adjust = v => scale_add(bias: bias, x: v, factor: mult)
  let piped = xs
    |> filter(x => x % 2 == 0)
    |> map(adjust)
  let total = piped |> sum()
  let doubled = piped |> flat_map(v => [v, v + 1])
  let recs = [{ k: "b", n: 2 }, { k: "a", n: 1 }, { k: "a", n: 3 }]
  let sorted = recs |> sort_by(by: r => r.n)
  let grouped = recs |> group_by(by: r => r.k)
  let base = { a: 1, b: 2 }
  let sc = scale_cell(x: 5)?
  let spread = { ...base, b: 20, c: sc.y, dlen: doubled.len }
  let label = f"sum={total},first={piped[0]}"
  { piped:, total:, sorted:, grouped:, label:, spread: }
}
"#,
    )
    .unwrap();

    let bin_path = tmp.path().join(if cfg!(windows) { "hofs_native.exe" } else { "hofs_native" });
    let (ok, bres) = run_dado(&[
        "build",
        &src.to_string_lossy(),
        "--native",
        "-o",
        &bin_path.to_string_lossy(),
    ]);
    assert!(ok, "hofs native build failed: {}", bres);

    let (vm_ok, vm_v) = run_dado(&["run", &src.to_string_lossy(), "--mult", "4", "--bias", "5"]);
    let (n_ok, n_v, _) = run_native_bin(&bin_path, &["--mult", "4", "--bias", "5"]);
    assert!(vm_ok && n_ok, "vm={} native={}", vm_v, n_v);
    assert_eq!(n_v["out"], vm_v["out"], "closures/pipes/HOFs/multi-module parity mismatch");
}

#[test]
fn test_leap2_native_try_propagation_and_hard_fault_redlines() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("faults.dado");
    std::fs::write(
        &src,
        r#"
fn safe_div(a: int, b: int) -> int! {
  if b == 0 { ret err("ZERO", "zero divisor") }
  a / b
}

fn chain_try(a: int, b: int) -> int! {
  let x = safe_div(a, b)?
  x + 10
}

fn deep_rec(n: int) -> int {
  if n <= 0 { 0 } else { 1 + deep_rec(n - 1) }
}

cell faults_demo {
  in  { mode: str = "soft_ok" }
  out { v: any }
  run {
    if mode == "soft_ok" {
      let r = chain_try(20, 4)?
      ret { v: r }
    }
    if mode == "soft_catch" {
      let r = match chain_try(20, 0) {
        ok(x) => f"ok:{x}"
        err(e) => f"caught:{e.code}"
      }
      ret { v: r }
    }
    if mode == "hard_div0" {
      let r = match (1 / 0) {
        ok(x) => x
        err(_) => -999
      }
      ret { v: r }
    }
    if mode == "hard_depth" {
      let r = match deep_rec(500) {
        ok(x) => x
        err(_) => -999
      }
      ret { v: r }
    }
    { v: "unknown" }
  }
}
"#,
    )
    .unwrap();

    let bin_path = tmp.path().join(if cfg!(windows) { "faults_native.exe" } else { "faults_native" });
    let (ok, bres) = run_dado(&[
        "build",
        &src.to_string_lossy(),
        "--native",
        "-o",
        &bin_path.to_string_lossy(),
    ]);
    assert!(ok, "faults native build failed: {}", bres);

    // 1. Soft `?` success
    let (ok1, v1, _) = run_native_bin(&bin_path, &["--mode", "soft_ok"]);
    assert!(ok1 && v1["out"]["v"] == 15, "soft_ok failed: {}", v1);

    // 2. Soft `?` caught cleanly by `match err`
    let (ok2, v2, _) = run_native_bin(&bin_path, &["--mode", "soft_catch"]);
    assert!(ok2 && v2["out"]["v"] == "caught:ZERO", "soft_catch failed: {}", v2);

    // 3. Hard fault DIV001 MUST NOT be swallowed by `match err`
    let (ok3, v3, _) = run_native_bin(&bin_path, &["--mode", "hard_div0"]);
    assert!(!ok3 && v3["ok"] == false && v3["code"] == "DIV001", "DIV001 must not be swallowed: {}", v3);

    // 4. Hard fault VM004 (call depth limit) MUST NOT be swallowed by `match err`
    let (ok4, v4, _) = run_native_bin(&bin_path, &["--mode", "hard_depth"]);
    assert!(!ok4 && v4["ok"] == false && v4["code"] == "VM004", "VM004 must not be swallowed: {}", v4);
}

#[test]
fn test_leap2_native_cli_protocol_and_at_file() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("cli_proto.dado");
    std::fs::write(
        &src,
        r#"
cell cli_proto {
  in  { name: str, count: int = 1, payload: str = "" }
  out { msg: str, n: int, len: int }
  run {
    { msg: f"hi {name}", n: count, len: payload.len }
  }
}
"#,
    )
    .unwrap();

    let bin_path = tmp.path().join(if cfg!(windows) { "cli_proto_native.exe" } else { "cli_proto_native" });
    let (ok, bres) = run_dado(&[
        "build",
        &src.to_string_lossy(),
        "--native",
        "-o",
        &bin_path.to_string_lossy(),
    ]);
    assert!(ok, "cli_proto native build failed: {}", bres);

    // 1. `--schema` parity
    let (vm_sok, vm_schema) = run_dado(&["run", &src.to_string_lossy(), "--schema"]);
    let (n_sok, n_schema, _) = run_native_bin(&bin_path, &["--schema"]);
    assert!(vm_sok && n_sok);
    assert_eq!(n_schema, vm_schema);

    // 2. `--flag value`, `--flag=value`, and `@file`
    let payload_file = tmp.path().join("payload.txt");
    std::fs::write(&payload_file, "hello from file!").unwrap();
    let at_arg = format!("@{}", payload_file.to_string_lossy());
    let (ok_run, v_run, _) = run_native_bin(&bin_path, &["--name", "dado", "--count=7", "--payload", &at_arg]);
    assert!(ok_run && v_run["ok"] == true, "cli run failed: {}", v_run);
    assert_eq!(v_run["out"]["msg"], "hi dado");
    assert_eq!(v_run["out"]["n"], 7);
    assert_eq!(v_run["out"]["len"], 16);

    // 3. Missing required param -> IN002
    let (ok_miss, v_miss, _) = run_native_bin(&bin_path, &["--count", "2"]);
    assert!(!ok_miss && v_miss["code"] == "IN002", "expected IN002: {}", v_miss);

    // 4. Unknown flag -> IN_ARG
    let (ok_unk, v_unk, _) = run_native_bin(&bin_path, &["--name", "x", "--bogus", "1"]);
    assert!(!ok_unk && v_unk["code"] == "IN_ARG", "expected IN_ARG: {}", v_unk);
}

#[test]
fn test_leap2_native_emit_c_debug_alloc_zero_leaks() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("leak_torture.dado");
    std::fs::write(
        &src,
        r#"
type Node = enum(
  | Leaf(str)
  | Branch({ left: any, right: any })
)

fn make_tree(depth: int) -> Node {
  if depth <= 0 {
    Node.Leaf(f"leaf-{depth}")
  } else {
    Node.Branch({ left: make_tree(depth - 1), right: make_tree(depth - 1) })
  }
}

fn count_leaves(n: Node) -> int {
  match n {
    Node.Leaf(_) => 1
    Node.Branch(b) => count_leaves(b.left) + count_leaves(b.right)
  }
}

fn maybe_fail(flag: bool) -> str! {
  let tmp_list = ["alpha", "beta", "gamma"]
  let joined = txt.join(items: tmp_list, sep: "-")
  if flag { ret err("EARLY", joined) }
  joined
}

cell torture {
  in  { trigger_err: bool = false }
  out { summary: any }
  run {
    // 1. Recursive ADT
    let t = make_tree(4)
    let leaves = count_leaves(t)

    // 2. While/for loops with break/continue + nested mutable paths + COW snapshot
    let mut state = { nums: [], nested: [{ tag: "init", vals: [1, 2] }] }
    let mut i = 0
    while i < 10 {
      i = i + 1
      if i % 2 == 0 { continue }
      if i > 7 { break }
      state.nums.push(i)
    }
    let snap = state
    state.nested[0].tag = f"updated-{leaves}"
    state.nested[0].vals.push(99)
    let popped = state.nested[0].vals.pop()

    // 3. Closures with capture + pipe + HOF + record spread + JSON roundtrip
    let prefix = "item:"
    let mapped = state.nums |> map(x => f"{prefix}{x}")
    let js = data.to_json(value: { mapped:, popped:, orig_tag: snap.nested[0].tag, cur_tag: state.nested[0].tag })?
    let parsed = data.from_json(text: js)?

    // 4. `?` early exit path (must release all active locals without leaking!)
    let msg = maybe_fail(trigger_err)?

    { summary: { leaves:, msg:, parsed: } }
  }
}
"#,
    )
    .unwrap();

    // Emit C ONLY (no `--native` flag)
    let c_path = tmp.path().join("leak_torture.c");
    let (ok, eres) = run_dado(&[
        "build",
        &src.to_string_lossy(),
        "--emit-c",
        &c_path.to_string_lossy(),
    ]);
    assert!(ok, "dado build --emit-c failed: {}", eres);
    assert_eq!(eres["mode"], "emit-c");
    assert!(c_path.is_file());

    // Compile with strict `-Wall -Wextra -Werror -DDADO_RT_DEBUG_ALLOC`
    let cc = find_test_c_compiler();
    let dbg_bin = tmp.path().join(if cfg!(windows) { "leak_torture_dbg.exe" } else { "leak_torture_dbg" });
    let mut cmd = Command::new(&cc);
    cmd.args([
        "-std=c99",
        "-O2",
        "-Wall",
        "-Wextra",
        "-Werror",
        "-Wno-unused-function",
        "-Wno-unused-parameter",
        "-DDADO_RT_DEBUG_ALLOC",
    ]);
    #[cfg(windows)]
    cmd.arg("-Wl,--stack,16777216");
    cmd.arg("-o").arg(&dbg_bin).arg(&c_path);
    #[cfg(not(windows))]
    cmd.arg("-lm");

    let cc_out = cmd.output().expect("failed to invoke C compiler for debug-alloc test");
    assert!(
        cc_out.status.success(),
        "strict -Werror -DDADO_RT_DEBUG_ALLOC compile failed:\n{}",
        String::from_utf8_lossy(&cc_out.stderr)
    );

    // Happy path: exit 0 & 0 leaks (dado_cli_run exits 99 if dado_debug_live_allocs != 0)
    let (h_ok, h_val, h_err) = run_native_bin(&dbg_bin, &["--trigger_err", "false"]);
    assert!(h_ok && h_val["ok"] == true, "happy path failed: {} stderr={}", h_val, h_err);
    assert!(!h_err.contains("DADO_RT_LEAK"), "memory leak detected on happy path: {}", h_err);
    assert_eq!(h_val["out"]["summary"]["leaves"], 16);
    assert_eq!(h_val["out"]["summary"]["parsed"]["orig_tag"], "init");
    assert_eq!(h_val["out"]["summary"]["parsed"]["cur_tag"], "updated-16");

    // Early `?` error exit path: exit 1 (NOT 99!) and 0 leaks!
    let e_out = Command::new(&dbg_bin)
        .args(["--trigger_err", "true"])
        .output()
        .expect("failed to run early-exit debug-alloc binary");
    let e_code = e_out.status.code().unwrap_or(-1);
    let e_stderr = String::from_utf8_lossy(&e_out.stderr);
    let e_stdout = String::from_utf8_lossy(&e_out.stdout);
    assert_ne!(e_code, 99, "DADO_RT_LEAK on `?` early-exit path! stderr={}", e_stderr);
    assert!(!e_stderr.contains("DADO_RT_LEAK"), "memory leak detected on `?` early-exit: {}", e_stderr);
    let e_json: Value = serde_json::from_str(e_stdout.trim()).expect("valid error JSON");
    assert_eq!(e_json["ok"], false);
    assert_eq!(e_json["code"], "EARLY");
}

#[test]
fn test_leap2_native_and_emit_c_reject_sidecar_bld002() {
    use dado_cli::runtime::{SidecarManifest, SidecarOpManifest};
    use dado_lang::abi::EffectTag;

    let tmp = tempfile::tempdir().unwrap();
    let proj = tmp.path().join("sidecar_proj");
    std::fs::create_dir_all(&proj).unwrap();

    let manifest = SidecarManifest {
        pack: "ext".into(),
        ops: vec![SidecarOpManifest {
            op: "ping".into(),
            cap: Some("ext.read".into()),
            effect: EffectTag::Read,
            params: vec!["msg".into()],
            optional_params: vec![],
            pipe_param: Some("msg".into()),
            fallible: true,
            sig_doc: "ext.ping(msg: str) -> str!".into(),
            timeout_ms: Some(5_000),
        }],
    };
    let manifest_file = proj.join("ext_manifest.json");
    std::fs::write(&manifest_file, serde_json::to_string(&manifest).unwrap()).unwrap();

    #[cfg(windows)]
    let sidecar_name = "mock_ext.cmd";
    #[cfg(not(windows))]
    let sidecar_name = "mock_ext.sh";

    let sidecar_path = proj.join(sidecar_name);
    #[cfg(windows)]
    std::fs::write(&sidecar_path, "@echo off\r\ntype ext_manifest.json\r\n").unwrap();
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(&sidecar_path, "#!/bin/sh\ncat ext_manifest.json\n").unwrap();
        let mut perms = std::fs::metadata(&sidecar_path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&sidecar_path, perms).unwrap();
    }

    std::fs::write(
        proj.join("dado.toml"),
        format!(
            "[project]\nname = \"sidecar_proj\"\nentry = \"main.dado\"\n\n[capabilities.ext]\nsidecar = \"./{}\"\n",
            sidecar_name
        ),
    )
    .unwrap();

    let main_dado = proj.join("main.dado");
    std::fs::write(
        &main_dado,
        r#"
cell main {
  cap ext.read
  in  { msg: str = "hi" }
  out { res: str }
  run { { res: ext.ping(msg: msg)? } }
}
"#,
    )
    .unwrap();

    let main_s = main_dado.to_string_lossy().to_string();
    let out_bin = proj.join(if cfg!(windows) { "out.exe" } else { "out" });
    let out_c = proj.join("out.c");

    // 1. `--native` must reject with BLD002
    let (ok_n, v_n) = run_dado_in(&proj, &["build", &main_s, "--native", "-o", &out_bin.to_string_lossy()]);
    assert!(!ok_n && v_n["code"] == "BLD002", "expected BLD002 for --native: {}", v_n);
    assert_eq!(v_n["external_packs"], serde_json::json!(["ext"]));

    // 2. `--emit-c` must reject with BLD002
    let (ok_c, v_c) = run_dado_in(&proj, &["build", &main_s, "--emit-c", &out_c.to_string_lossy()]);
    assert!(!ok_c && v_c["code"] == "BLD002", "expected BLD002 for --emit-c: {}", v_c);
    assert_eq!(v_c["external_packs"], serde_json::json!(["ext"]));

    // 3. Default v2 bytecode build must still reject with BLD002
    let (ok_b, v_b) = run_dado_in(&proj, &["build", &main_s, "-o", &out_bin.to_string_lossy()]);
    assert!(!ok_b && v_b["code"] == "BLD002", "expected BLD002 for default build: {}", v_b);
    assert_eq!(v_b["external_packs"], serde_json::json!(["ext"]));
}

#[test]
fn test_leap2_native_cli_flags_bld003_and_multimod_symbol_isolation() {
    let tmp = tempfile::tempdir().unwrap();
    let mod_a = tmp.path().join("mod_a.dado");
    let mod_b = tmp.path().join("mod_b.dado");
    let main_f = tmp.path().join("main.dado");

    std::fs::write(
        &mod_a,
        r#"
fn secret(x: int) -> int { x + 100 }
cell from_a {
  in  { n: int }
  out { v: int }
  run { { v: secret(n) } }
}
"#,
    )
    .unwrap();
    std::fs::write(
        &mod_b,
        r#"
fn secret(x: int) -> int { x * 10 }
cell from_b {
  in  { n: int }
  out { v: int }
  run { { v: secret(n) } }
}
"#,
    )
    .unwrap();
    std::fs::write(
        &main_f,
        r#"
use "./mod_a.dado" { from_a }
use "./mod_b.dado" { from_b }

fn secret(x: int) -> int { x + 1 }

wire combo {
  in  { n: int }
  out { a: int, b: int, local: int }
  let ra = from_a(n:)?
  let rb = from_b(n:)?
  { a: ra.v, b: rb.v, local: secret(n) }
}
"#,
    )
    .unwrap();

    let main_s = main_f.to_string_lossy().to_string();
    let bin_path = tmp.path().join(if cfg!(windows) { "combo.exe" } else { "combo" });

    // 1. `--cc` without `--native` must fail with CLI_ARG (exit 2)
    let out_cc_no_native = Command::new(dado_bin())
        .args(["build", &main_s, "--cc", "clang", "-o", &bin_path.to_string_lossy()])
        .output()
        .unwrap();
    assert_eq!(out_cc_no_native.status.code(), Some(2));
    let v_cc: Value = serde_json::from_slice(&out_cc_no_native.stdout).unwrap();
    assert_eq!(v_cc["code"], "CLI_ARG");

    // 2. `--native --cc nonexistent_compiler_xyz` must fail with BLD003
    let (ok_bad_cc, v_bad_cc) = run_dado(&[
        "build",
        &main_s,
        "--native",
        "--cc",
        "nonexistent_dado_cc_xyz_999",
        "-o",
        &bin_path.to_string_lossy(),
    ]);
    assert!(!ok_bad_cc && v_bad_cc["code"] == "BLD003", "expected BLD003: {}", v_bad_cc);

    // 3. Multi-module same-name private `fn secret` isolation in native AOT build
    let (ok, bres) = run_dado(&["build", &main_s, "--native", "-o", &bin_path.to_string_lossy()]);
    assert!(ok, "multi-module native build failed: {}", bres);
    let (n_ok, n_val, _) = run_native_bin(&bin_path, &["--n", "5"]);
    assert!(n_ok && n_val["ok"] == true, "native combo failed: {}", n_val);
    assert_eq!(n_val["out"], serde_json::json!({"a": 105, "b": 50, "local": 6}));

    // 4. Native binary CLI protocol: `--max-chars -1` -> CLI_ARG (exit 2), `IN003` -> exit 1
    let neg_mc = Command::new(&bin_path).args(["--max-chars", "-1", "--n", "5"]).output().unwrap();
    assert_eq!(neg_mc.status.code(), Some(2));
    let neg_v: Value = serde_json::from_slice(&neg_mc.stdout).unwrap();
    assert_eq!(neg_v["code"], "CLI_ARG");

    let lead_ws = Command::new(&bin_path).args(["--n", " 5"]).output().unwrap();
    assert_eq!(lead_ws.status.code(), Some(2));
    let lws_v: Value = serde_json::from_slice(&lead_ws.stdout).unwrap();
    assert_eq!(lws_v["code"], "IN_ARG");
}

#[test]
fn test_leap2_native_unboxed_fastpath_edge_cases_and_eval_order() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("fastpath_edges.dado");
    std::fs::write(
        &src,
        r#"
// >= 6-level call chain where leaf uses string op (forces full fixpoint fallback!)
fn c6(x: int) -> int {
  let s = str(x)
  s.len + x
}
fn c5(x: int) -> int { c6(x) + 1 }
fn c4(x: int) -> int { c5(x) + 1 }
fn c3(x: int) -> int { c4(x) + 1 }
fn c2(x: int) -> int { c3(x) + 1 }
fn c1(x: int) -> int { c2(x) + 1 }

// Left-to-right evaluation order in unboxed pure fn
fn add2(a: int, b: int) -> int { a + b }

fn eval_bin(init: int) -> int {
  let mut x = init
  x + { x = 10; 2 }
}

fn eval_call(init: int) -> int {
  let mut x = init
  add2(x, { x = 10; 2 })
}

fn ovf_add(a: int, b: int) -> int { a + b }
fn div_i(a: int, b: int) -> int { a / b }
fn div_f(a: float, b: float) -> float { a / b }

fn spin(n: int) -> int {
  let mut i = 0
  while i < n { i = i + 1 }
  i
}

cell fast_edges {
  in  { mode: str }
  out { res: any }
  run {
    let r = match mode {
      "chain" => c1(42),
      "eval_bin" => eval_bin(1),
      "eval_call" => eval_call(1),
      "ovf" => ovf_add(9223372036854775807, 1),
      "div0_i" => div_i(10, 0),
      "div0_f" => div_f(10.0, 0.0),
      "spin" => spin(50000),
      _ => 0
    }
    { res: r }
  }
}
"#,
    )
    .unwrap();

    let bin_path = tmp.path().join(if cfg!(windows) { "fast_edges.exe" } else { "fast_edges" });
    let (ok, bres) = run_dado(&["build", &src.to_string_lossy(), "--native", "-o", &bin_path.to_string_lossy()]);
    assert!(ok, "fast_edges native build failed: {}", bres);

    // 1. >=6-level fixpoint fallback
    let (ok_c, vc, _) = run_native_bin(&bin_path, &["--mode", "chain"]);
    assert!(ok_c && vc["out"]["res"] == 49, "chain failed: {}", vc);

    // 2. Left-to-right evaluation order (`x + { x = 10; 2 } == 3`, `add2(x, { x = 10; 2 }) == 3`)
    let (ok_b, vb, _) = run_native_bin(&bin_path, &["--mode", "eval_bin"]);
    assert!(ok_b && vb["out"]["res"] == 3, "eval_bin must be 3: {}", vb);
    let (ok_ca, vca, _) = run_native_bin(&bin_path, &["--mode", "eval_call"]);
    assert!(ok_ca && vca["out"]["res"] == 3, "eval_call must be 3: {}", vca);

    // 3. OVF001 / DIV001 (int & float)
    let (ok_o, vo, _) = run_native_bin(&bin_path, &["--mode", "ovf"]);
    assert!(!ok_o && vo["code"] == "OVF001", "expected OVF001: {}", vo);
    let (ok_di, vdi, _) = run_native_bin(&bin_path, &["--mode", "div0_i"]);
    assert!(!ok_di && vdi["code"] == "DIV001", "expected DIV001 (int): {}", vdi);
    let (ok_df, vdf, _) = run_native_bin(&bin_path, &["--mode", "div0_f"]);
    assert!(!ok_df && vdf["code"] == "DIV001", "expected DIV001 (float): {}", vdf);

    // 4. VM005 step limit in unboxed while loop
    let out_step = Command::new(&bin_path)
        .env("DADO_MAX_STEPS", "500")
        .args(["--mode", "spin"])
        .output()
        .unwrap();
    assert!(!out_step.status.success());
    let vs: Value = serde_json::from_slice(&out_step.stdout).unwrap();
    assert_eq!(vs["code"], "VM005", "expected VM005: {}", vs);
}

#[test]
fn test_leap2_native_recursive_adt_and_quoted_enum_delims() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("rec_adt_enum.dado");
    std::fs::write(
        &src,
        r#"
type Expr = enum(
  | Int(int)
  | Add({ left: Expr, right: Expr })
  | Empty
)
type Op = enum("<" | ">" | "==")
type CsvTok = enum("a,b" | "c")

cell check_types {
  in  {
    op: Op,
    tok: CsvTok,
    expr_json: str,
    expect_valid: bool = true
  }
  out {
    ok_eq: bool,
    err_code: str,
    op_out: Op,
    tok_out: CsvTok
  }
  run {
    let parsed = data.from_json<Expr>(text: expr_json)
    if expect_valid {
      let e = parsed?
      let expected = Expr.Add({
        left: Expr.Int(1),
        right: Expr.Add({ left: Expr.Int(2), right: Expr.Empty })
      })
      ret { ok_eq: e == expected, err_code: "", op_out: op, tok_out: tok }
    }
    let ec = match parsed {
      ok(_) => "unexpected_ok",
      err(e) => e.code
    }
    { ok_eq: false, err_code: ec, op_out: op, tok_out: tok }
  }
}
"#,
    )
    .unwrap();

    let bin_path = tmp.path().join(if cfg!(windows) { "rec_adt_enum.exe" } else { "rec_adt_enum" });
    let (ok, bres) = run_dado(&["build", &src.to_string_lossy(), "--native", "-o", &bin_path.to_string_lossy()]);
    assert!(ok, "rec_adt_enum native build failed: {}", bres);

    let good_json = r#"{"Add":{"left":{"Int":1},"right":{"Add":{"left":{"Int":2},"right":"Empty"}}}}"#;
    let bad_json = r#"{"Add":{"left":{"Int":1},"right":{"Add":{"left":{"Int":"oops"},"right":"Empty"}}}}"#;

    let (ok1, v1, _) = run_native_bin(
        &bin_path,
        &["--op", "<", "--tok", "a,b", "--expr_json", good_json, "--expect_valid", "true"],
    );
    assert!(ok1 && v1["ok"] == true, "good recursive ADT failed: {}", v1);
    assert_eq!(v1["out"]["ok_eq"], true);
    assert_eq!(v1["out"]["op_out"], "<");
    assert_eq!(v1["out"]["tok_out"], "a,b");

    // Invalid deeply nested recursive Expr must fail with schema_mismatch
    let (ok2, v2, _) = run_native_bin(
        &bin_path,
        &["--op", "==", "--tok", "c", "--expr_json", bad_json, "--expect_valid", "false"],
    );
    assert!(ok2 && v2["ok"] == true, "bad recursive ADT check failed: {}", v2);
    assert_eq!(v2["out"]["err_code"], "schema_mismatch");

    // Invalid enum CLI value -> IN003 with exit code 1 (aligned with `dado run`)
    let bad_enum = Command::new(&bin_path)
        .args(["--op", "!=", "--tok", "c", "--expr_json", good_json])
        .output()
        .unwrap();
    assert_eq!(bad_enum.status.code(), Some(1), "IN003 must exit with code 1");
    let be_v: Value = serde_json::from_slice(&bad_enum.stdout).unwrap();
    assert_eq!(be_v["code"], "IN003");
}

#[test]
fn test_leap2_native_iso004_out001_and_internal_in003() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("contracts.dado");
    std::fs::write(
        &src,
        r#"
cell takes_any {
  in  { x: any }
  out { v: any }
  run { { v: x } }
}

cell returns_closure {
  in  { wrap: bool = false }
  out { v: any }
  run {
    let f = x => x + 1
    if wrap { ret { v: [f] } }
    { v: f }
  }
}

cell bad_out_range {
  in  { n: int }
  out { score: int(1..10) }
  run { { score: n } }
}

cell bad_out_missing {
  in  { ok_flag: bool }
  out { a: int, b: str }
  run {
    if ok_flag { ret { a: 1, b: "ok" } }
    let partial: any = { a: 1 }
    partial
  }
}

cell strict_in {
  in  { count: int, ratio: float }
  out { sum: float }
  run { { sum: count + ratio } }
}

wire main_contracts {
  in  { mode: str }
  out { res: any }
  let r: any = match mode {
    "iso_in" => {
      let f = x => x + 1
      let bad: any = { fn_ref: f }
      takes_any(x: bad) !? { v: "swallowed" }
    },
    "iso_out" => returns_closure(wrap: true) !? { v: "swallowed" },
    "out_range_err" => bad_out_range(n: 99)?,
    "out_missing_err" => bad_out_missing(ok_flag: false)?,
    "in_bad_type" => {
      let bad_n: any = "not_an_int"
      strict_in(count: bad_n, ratio: 2)
    },
    "in_int_to_float" => strict_in(count: 3, ratio: 4)?,
    _ => { ok: true }
  }
  { res: r }
}
"#,
    )
    .unwrap();

    let bin_path = tmp.path().join(if cfg!(windows) { "contracts.exe" } else { "contracts" });
    let (ok, bres) = run_dado(&["build", &src.to_string_lossy(), "--native", "-o", &bin_path.to_string_lossy()]);
    assert!(ok, "contracts native build failed: {}", bres);

    // 1. ISO004 entering cell cannot be swallowed by `!?`
    let (ok1, v1, _) = run_native_bin(&bin_path, &["--mode", "iso_in"]);
    assert!(!ok1 && v1["code"] == "ISO004", "expected hard ISO004 on input: {}", v1);

    // 2. ISO004 returning closure from cell cannot be swallowed by `!?`
    let (ok2, v2, _) = run_native_bin(&bin_path, &["--mode", "iso_out"]);
    assert!(!ok2 && v2["code"] == "ISO004", "expected hard ISO004 on output: {}", v2);

    // 3. OUT001 range constraint violation
    let (ok3, v3, _) = run_native_bin(&bin_path, &["--mode", "out_range_err"]);
    assert!(!ok3 && v3["code"] == "OUT001", "expected OUT001 on range: {}", v3);

    // 4. OUT001 missing required output field
    let (ok4, v4, _) = run_native_bin(&bin_path, &["--mode", "out_missing_err"]);
    assert!(!ok4 && v4["code"] == "OUT001", "expected OUT001 on missing field: {}", v4);

    // 5. Internal wire -> cell IN003 on wrong scalar type (soft catchable across cell boundary)
    let (ok5, v5, _) = run_native_bin(&bin_path, &["--mode", "in_bad_type"]);
    assert!(ok5 && v5["out"]["res"]["err"] == "IN003", "expected IN003 error value: {}", v5);

    // 6. Internal wire -> cell int -> float coercion
    let (ok6, v6, _) = run_native_bin(&bin_path, &["--mode", "in_int_to_float"]);
    assert!(ok6 && v6["out"]["res"]["sum"] == 7.0, "expected int->float coercion 7.0: {}", v6);
}

#[test]
fn test_leap2_native_packs_regex_toml_csv_hash_exec_and_c99_escape_stress() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("packs_stress.dado");
    // Build a >900-char string literal to exercise C99 chunking
    let long_lit = "abcdefghij".repeat(95);
    let dado_code = format!(
        r#"
cell stress_all {{
  cap exec
  in  {{ bin: str, args: list<str> }}
  out {{ res: any }}
  run {{
    // 1. Regex zero-width matches (`$` anchor)
    let rf = txt.regex_find(text: "abc", pattern: "$")?
    let rr = txt.regex_replace(text: "abc", pattern: "$", to: "!")?

    // 2. TOML valid (hex/oct/bin + table) & invalid leading zero
    let t_ok = data.from_toml(text: "a = 0x10\nb = 0o10\nc = 0b101\nname = \"dado\"\n")?
    let t_bad = match data.from_toml(text: "x = 010\n") {{
      ok(_) => "unexpected_ok",
      err(e) => e.code
    }}
    let t_ser = data.to_toml(value: {{ k: "v", n: 42 }})?
    let t_rt = data.from_toml(text: t_ser)?

    // 3. CSV roundtrip + BLAKE3 hash
    let csv_rows = data.from_csv(text: "a,b\n1,hello\n2,world\n")?
    let csv_out = data.to_csv(rows: csv_rows)?
    let h = data.hash(text: "dado")

    // 4. float("0x1p4") rejected as parse_float_err
    let hex_f = match float("0x1p4") {{
      ok(_) => "unexpected_ok",
      err(e) => e.code
    }}

    // 5. C99 string escaping torture: trigraph `??/`, quotes `\"`, UTF-8, >800 chars, embedded NUL
    let tri = "??/ ??( ??) \"quoted\" 你好🚀"
    let long_s = "{long_lit}"
    let nul = txt.from_char_code(0)?
    let with_nul = "ab" + nul + "cd"
    let has_cd = txt.contains(text: with_nul, sub: "cd")
    let has_nul = txt.contains(text: with_nul, sub: nul)

    // 6. exec.run with custom env override
    let ex = exec.run(bin:, args:, env: {{ DADO_TEST_ENV: "ok_val", ALPHA_ENV: "first" }})?

    // 7. `?` inside ErrFallback with live temps + break inside block expr (leak-free!)
    let fb_val = ("prefix-" + (data.from_json(text: "{{bad")?)) !? "recovered"
    let mut sum_k = 0
    let mut k = 0
    while k < 10 {{
      k = k + 1
      let v = 100 + {{ if k == 4 {{ break }}; k }}
      sum_k = sum_k + v
    }}

    {{
      res: {{
        rf:,
        rr:,
        t_ok:,
        t_bad:,
        t_rt:,
        csv_len: csv_rows.len,
        csv_has_hello: txt.contains(text: csv_out, sub: "hello"),
        h_len: h.len,
        hex_f:,
        tri:,
        long_len: long_s.len,
        nul_len: with_nul.len,
        has_cd:,
        has_nul:,
        ex_code: ex.code,
        ex_has_out: txt.contains(text: ex.stdout, sub: "ok_val"),
        fb_val:,
        sum_k:
      }}
    }}
  }}
}}
"#,
        long_lit = long_lit
    );
    std::fs::write(&src, &dado_code).unwrap();

    // Emit C and compile with `-Werror -DDADO_RT_DEBUG_ALLOC` to verify 0 warnings & 0 leaks!
    let c_path = tmp.path().join("packs_stress.c");
    let (ok_c, ec_res) = run_dado(&["build", &src.to_string_lossy(), "--emit-c", &c_path.to_string_lossy()]);
    assert!(ok_c, "emit-c failed: {}", ec_res);

    let cc = find_test_c_compiler();
    let bin_path = tmp.path().join(if cfg!(windows) { "packs_stress.exe" } else { "packs_stress" });
    let mut cmd = Command::new(&cc);
    cmd.args([
        "-std=c99", "-O2", "-Wall", "-Wextra", "-Werror",
        "-Wno-unused-function", "-Wno-unused-parameter",
        "-DDADO_RT_DEBUG_ALLOC",
    ]);
    #[cfg(windows)]
    cmd.arg("-Wl,--stack,16777216");
    cmd.arg("-o").arg(&bin_path).arg(&c_path);
    #[cfg(not(windows))]
    cmd.arg("-lm");
    let cc_out = cmd.output().unwrap();
    assert!(
        cc_out.status.success(),
        "strict compile failed:\n{}",
        String::from_utf8_lossy(&cc_out.stderr)
    );

    #[cfg(windows)]
    let (ex_bin, ex_args) = ("cmd", r#"["/C", "echo %DADO_TEST_ENV%"]"#);
    #[cfg(not(windows))]
    let (ex_bin, ex_args) = ("/bin/sh", r#"["-c", "printf '%s' \"$DADO_TEST_ENV\""]"#);

    let (n_ok, n_val, n_err) = run_native_bin(&bin_path, &["--bin", ex_bin, "--args", ex_args]);
    assert!(n_ok && n_val["ok"] == true, "packs_stress failed: {} stderr={}", n_val, n_err);
    assert!(!n_err.contains("DADO_RT_LEAK"), "memory leak detected: {}", n_err);

    let r = &n_val["out"]["res"];
    assert_eq!(r["rf"], serde_json::json!([""]));
    assert_eq!(r["rr"], "abc!");
    assert_eq!(r["t_ok"]["a"], 16);
    assert_eq!(r["t_ok"]["b"], 8);
    assert_eq!(r["t_ok"]["c"], 5);
    assert_eq!(r["t_bad"], "toml_parse_err");
    assert_eq!(r["t_rt"]["k"], "v");
    assert_eq!(r["t_rt"]["n"], 42);
    assert_eq!(r["csv_len"], 2);
    assert_eq!(r["csv_has_hello"], true);
    assert_eq!(r["h_len"], 64);
    assert_eq!(r["hex_f"], "parse_float_err");
    assert_eq!(r["tri"], "??/ ??( ??) \"quoted\" 你好🚀");
    assert_eq!(r["long_len"], 950);
    assert_eq!(r["nul_len"], 5);
    assert_eq!(r["has_cd"], true);
    assert_eq!(r["has_nul"], true);
    assert_eq!(r["ex_code"], 0);
    assert_eq!(r["ex_has_out"], true);
    assert_eq!(r["fb_val"], "recovered");
    assert_eq!(r["sum_k"], 306);
}

#[test]
fn test_v082_nanbox_bigint_boundaries_ovf_and_zero_leaks() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("nanbox_bigint.dado");
    std::fs::write(
        &src,
        r#"
fn add_two_unboxed(x: int) -> int {
  x + 2
}

fn match_big(x: int) -> str {
  if x < 0 {
    let ax = -(x + 1)
    ret match ax {
      140737488355327 => "min_sint"
      140737488355328 => "first_neg_big"
      9223372036854775807 => "i64_min"
      _ => "other_neg"
    }
  }
  match x {
    140737488355327 => "max_sint"
    140737488355328 => "first_pos_big"
    9223372036854775807 => "i64_max"
    _ => "other"
  }
}

cell nanbox_stress {
  in  { fault: str = "none" }
  out { summary: any }
  run {
    let max_sint = 140737488355327
    let min_sint = -140737488355328
    let i64_max = 9223372036854775807
    let i64_min = -9223372036854775807 - 1

    if fault == "add_ovf" { let _ = i64_max + 1 }
    if fault == "sub_ovf" { let _ = i64_min - 1 }
    if fault == "neg_ovf" { let _ = -i64_min }
    if fault == "mul_ovf" { let _ = i64_max * 2 }
    if fault == "div_ovf" { let _ = i64_min / -1 }
    if fault == "div_zero" { let _ = (max_sint + 1) / 0 }
    if fault == "mod_zero" { let _ = (min_sint - 1) % 0 }

    // Cross 48-bit boundary upward and downward using mut x = x + 1 / x = x - 1
    let mut up = max_sint
    up = up + 1
    let pos_big = up
    up = up - 1
    let back_to_max_sint = up

    let mut dn = min_sint
    dn = dn - 1
    let neg_big = dn
    dn = dn + 1
    let back_to_min_sint = dn

    // Arithmetic & unary negation across BigInt and SmallInt
    let neg_of_pos_big = -pos_big
    let neg_of_min_sint = -min_sint
    let prod = 1000000000 * 1000000000
    let quot = prod / 1000000000
    let rem = i64_max % 1000000007
    let unboxed_res = add_two_unboxed(pos_big)

    // Comparisons (BigInt vs BigInt, BigInt vs SmallInt, BigInt vs Float)
    let cmp_eq = (pos_big == 140737488355328) && (neg_big == -140737488355329)
    let cmp_ord = (neg_big < min_sint) && (min_sint < max_sint) && (max_sint < pos_big) && (pos_big < i64_max) && (i64_min < neg_big)
    let cmp_flt = (pos_big == 140737488355328.0) && (neg_of_min_sint == 140737488355328.0)

    // Record, List, Match, and JSON round-trip
    let rec = {
      a: max_sint,
      b: pos_big,
      c: min_sint,
      d: neg_big,
      e: i64_max,
      f: i64_min,
      g: prod,
      h: unboxed_res
    }
    let lst = [max_sint, pos_big, min_sint, neg_big, i64_max, i64_min]
    let j = data.to_json(rec)?
    let parsed = data.from_json(j)?
    let rt_ok = parsed.a == max_sint && parsed.b == pos_big && parsed.c == min_sint && parsed.d == neg_big && parsed.e == i64_max && parsed.f == i64_min

    // Match arms on 48-bit & 64-bit boundaries
    let tags = [
      match_big(max_sint),
      match_big(pos_big),
      match_big(min_sint),
      match_big(neg_big),
      match_big(i64_max),
      match_big(i64_min)
    ]

    // Coalescing & single-byte ASCII equality + string in-place append
    let mut s = ""
    let chs = txt.chars("hello-world-🚀-ok")
    for ch in chs {
      s = s + ch
    }

    {
      summary: {
        pos_big:,
        back_to_max_sint:,
        neg_big:,
        back_to_min_sint:,
        neg_of_pos_big:,
        neg_of_min_sint:,
        prod:,
        quot:,
        rem:,
        unboxed_res:,
        cmp_eq:,
        cmp_ord:,
        cmp_flt:,
        rt_ok:,
        lst_len: lst.len,
        lst_last: lst[5],
        tags:,
        s_ok: s == "hello-world-🚀-ok",
        slice_utf8: txt.slice(text: s, start: 12, end: 13)
      }
    }
  }
}
"#,
    )
    .unwrap();

    // 1. Run in Rust VM first as ground truth
    let (vm_ok, vm_val) = run_dado(&["run", &src.to_string_lossy()]);
    assert!(vm_ok && vm_val["ok"] == true, "VM nanbox_stress failed: {}", vm_val);
    assert_eq!(vm_val["out"]["summary"]["cmp_eq"], true);
    assert_eq!(vm_val["out"]["summary"]["cmp_ord"], true);
    assert_eq!(vm_val["out"]["summary"]["cmp_flt"], true);
    assert_eq!(vm_val["out"]["summary"]["rt_ok"], true);
    assert_eq!(vm_val["out"]["summary"]["s_ok"], true);
    assert_eq!(vm_val["out"]["summary"]["slice_utf8"], "🚀");

    // 2. Emit C and compile with strict -Wall -Wextra -Werror -DDADO_RT_DEBUG_ALLOC
    let c_path = tmp.path().join("nanbox_bigint.c");
    let (emit_ok, eres) = run_dado(&[
        "build",
        &src.to_string_lossy(),
        "--emit-c",
        &c_path.to_string_lossy(),
    ]);
    assert!(emit_ok, "dado build --emit-c failed: {}", eres);

    let cc = find_test_c_compiler();
    let dbg_bin = tmp
        .path()
        .join(if cfg!(windows) { "nanbox_bigint_dbg.exe" } else { "nanbox_bigint_dbg" });
    let mut cmd = Command::new(&cc);
    cmd.args([
        "-std=c99",
        "-O2",
        "-Wall",
        "-Wextra",
        "-Werror",
        "-Wno-unused-function",
        "-Wno-unused-parameter",
        "-DDADO_RT_DEBUG_ALLOC",
    ]);
    #[cfg(windows)]
    cmd.arg("-Wl,--stack,16777216");
    cmd.arg("-o").arg(&dbg_bin).arg(&c_path);
    #[cfg(not(windows))]
    cmd.arg("-lm");

    let cc_out = cmd.output().expect("failed to invoke C compiler for nanbox_bigint");
    assert!(
        cc_out.status.success(),
        "strict -Werror -DDADO_RT_DEBUG_ALLOC compile failed:\n{}",
        String::from_utf8_lossy(&cc_out.stderr)
    );

    // 3. Happy path parity + 0 leaks
    let (nat_ok, nat_val, nat_err) = run_native_bin(&dbg_bin, &[]);
    assert!(nat_ok && nat_val["ok"] == true, "native nanbox_stress failed: {} stderr={}", nat_val, nat_err);
    assert!(!nat_err.contains("DADO_RT_LEAK"), "memory leak on happy path: {}", nat_err);
    assert_eq!(nat_val["out"], vm_val["out"], "native output diverged from VM!");

    // 4. Every OVF001 & DIV001 hard fault path: exact error code parity + 0 leaks!
    for (fault, expected_code) in [
        ("add_ovf", "OVF001"),
        ("sub_ovf", "OVF001"),
        ("neg_ovf", "OVF001"),
        ("mul_ovf", "OVF001"),
        ("div_ovf", "OVF001"),
        ("div_zero", "DIV001"),
        ("mod_zero", "DIV001"),
    ] {
        let (vm_fok, vm_fval) = run_dado(&["run", &src.to_string_lossy(), "--fault", fault]);
        assert!(!vm_fok, "VM should fault on {}", fault);
        assert_eq!(vm_fval["code"], expected_code, "VM wrong fault code for {}: {}", fault, vm_fval);

        let f_out = Command::new(&dbg_bin)
            .args(["--fault", fault])
            .output()
            .expect("failed to run fault binary");
        let f_code = f_out.status.code().unwrap_or(-1);
        let f_stderr = String::from_utf8_lossy(&f_out.stderr);
        let f_stdout = String::from_utf8_lossy(&f_out.stdout);
        assert_ne!(f_code, 99, "DADO_RT_LEAK on fault '{}'! stderr={}", fault, f_stderr);
        assert!(!f_stderr.contains("DADO_RT_LEAK"), "memory leak on fault '{}': {}", fault, f_stderr);
        let f_json: Value = serde_json::from_str(f_stdout.trim()).expect("valid fault JSON");
        assert_eq!(f_json["ok"], false);
        assert_eq!(f_json["code"], expected_code, "native wrong fault code for {}: {}", fault, f_json);
    }
}

#[test]
fn test_v090_aot_turbo_soft_err_inputs_and_ieee754_nanbox() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("v090_soft_err_nanbox.dado");
    std::fs::write(
        &src,
        r#"
fn make_soft_err() -> any {
  err("BOOM", "soft_detail")
}

fn make_bad_ok() -> any {
  ok("nope")
}

fn unboxed_make_inf(x: float) -> float {
  let a = x * x
  let b = a * a
  let c = b * b
  let d = c * c
  let e = d * d
  e * e
}

fn unboxed_make_nan(x: float) -> float {
  let inf_v = unboxed_make_inf(x)
  inf_v - inf_v
}

cell check_is_float {
  in  { v: float }
  out { is_flt: bool }
  run { { is_flt: true } }
}

cell recv_int {
  in  { x: int }
  out { v: int }
  run { { v: x + 1 } }
}

cell recv_range {
  in  { x: int(1..10) }
  out { v: int }
  run { { v: x } }
}

cell recv_list {
  in  { x: list<int> }
  out { n: int }
  run { { n: x.len } }
}

cell recv_rec {
  in  { x: { a: int } }
  out { v: int }
  run { { v: x.a } }
}

cell recv_fallible {
  in  { x: int! }
  out { tag: str }
  run {
    let tag = match x {
      ok(v) => f"ok:{v}"
      err(e) => f"err:{e.code}"
      _ => f"bare:{x}"
    }
    { tag: }
  }
}

cell recv_nested_fallible {
  in  { xs: list<int!>, box: { item: int! } }
  out { tags: list<str>, box_tag: str }
  run {
    let mut tags: list<str> = []
    for it in xs {
      let t = match it {
        ok(v) => f"ok:{v}"
        err(e) => f"err:{e.code}"
        _ => f"bare:{it}"
      }
      tags.push(t)
    }
    let box_tag = match box.item {
      ok(v) => f"ok:{v}"
      err(e) => f"err:{e.code}"
      _ => f"bare:{box.item}"
    }
    { tags:, box_tag: }
  }
}

wire main {
  out { soft_err: any, ieee: any }

  // Group 1: Soft error inputs across scalar, range, list, rec, and T!
  let se = make_soft_err()
  let c_int = match recv_int(x: se) {
    err(e) => e.code
    _ => "UNEXPECTED_OK"
  }
  let c_rng = match recv_range(x: se) {
    err(e) => e.code
    _ => "UNEXPECTED_OK"
  }
  let c_lst = match recv_list(x: se) {
    err(e) => e.code
    _ => "UNEXPECTED_OK"
  }
  let c_rec = match recv_rec(x: se) {
    err(e) => e.code
    _ => "UNEXPECTED_OK"
  }
  let r_fall_err = recv_fallible(x: se)?
  let r_fall_ok = recv_fallible(x: ok(42))?
  let r_fall_bare = recv_fallible(x: 7)?
  let c_fall_bad_ok = match recv_fallible(x: make_bad_ok()) {
    err(e) => e.code
    _ => "UNEXPECTED_OK"
  }
  let r_nested = recv_nested_fallible(
    xs: [ok(1), err("E2", "d2"), 3],
    box: { item: err("E3", "d3") }
  )?

  // Group 2: IEEE-754 special floats & NaN-Boxing canonicalization
  let inf_v = unboxed_make_inf(1000000000.0)
  let nan_v = inf_v - inf_v
  let neg_nan = -nan_v
  let neg_zero = 0.0 * -1.0
  let unan = unboxed_make_nan(1000000000.0)

  let nan_flt = check_is_float(v: nan_v)?
  let neg_nan_flt = check_is_float(v: neg_nan)?
  let inf_flt = check_is_float(v: inf_v)?
  let neg_zero_flt = check_is_float(v: neg_zero)?
  let unan_flt = check_is_float(v: unan)?
  let nan_match = match nan_v {
    none => "none"
    _ => "float_val"
  }
  let neg_nan_match = match neg_nan {
    none => "none"
    _ => "float_val"
  }
  let unan_match = match unan {
    none => "none"
    _ => "float_val"
  }

  {
    soft_err: {
      c_int:,
      c_rng:,
      c_lst:,
      c_rec:,
      fall_err: r_fall_err.tag,
      fall_ok: r_fall_ok.tag,
      fall_bare: r_fall_bare.tag,
      c_fall_bad_ok:,
      nested_tags: r_nested.tags,
      nested_box: r_nested.box_tag
    },
    ieee: {
      nan_ne_none: nan_v != none,
      neg_nan_ne_none: neg_nan != none,
      nan_ne_nan: nan_v != nan_v,
      neg_nan_ne_self: neg_nan != neg_nan,
      nan_coalesce_ne_fallback: (nan_v ?? 1.0) != 1.0,
      neg_nan_coalesce_ne_fallback: (neg_nan ?? 1.0) != 1.0,
      nan_match:,
      neg_nan_match:,
      unan_match:,
      nan_is_flt: nan_flt.is_flt,
      neg_nan_is_flt: neg_nan_flt.is_flt,
      inf_is_flt: inf_flt.is_flt,
      neg_zero_is_flt: neg_zero_flt.is_flt,
      neg_zero_eq_zero: neg_zero == 0.0,
      unan_ne_none: unan != none,
      unan_ne_self: unan != unan,
      unan_is_flt: unan_flt.is_flt
    }
  }
}
"#,
    )
    .unwrap();

    // 1. Rust VM ground truth
    let (vm_ok, vm_val) = run_dado(&["run", &src.to_string_lossy()]);
    assert!(vm_ok && vm_val["ok"] == true, "VM v090_soft_err_nanbox failed: {}", vm_val);
    assert_eq!(vm_val["out"]["soft_err"]["c_int"], "IN003");
    assert_eq!(vm_val["out"]["soft_err"]["c_rng"], "IN003");
    assert_eq!(vm_val["out"]["soft_err"]["c_lst"], "IN003");
    assert_eq!(vm_val["out"]["soft_err"]["c_rec"], "IN003");
    assert_eq!(vm_val["out"]["soft_err"]["fall_err"], "err:BOOM");
    assert_eq!(vm_val["out"]["soft_err"]["fall_ok"], "ok:42");
    assert_eq!(vm_val["out"]["soft_err"]["fall_bare"], "bare:7");
    assert_eq!(vm_val["out"]["soft_err"]["c_fall_bad_ok"], "IN003");
    assert_eq!(
        vm_val["out"]["soft_err"]["nested_tags"],
        serde_json::json!(["ok:1", "err:E2", "bare:3"])
    );
    assert_eq!(vm_val["out"]["soft_err"]["nested_box"], "err:E3");
    assert_eq!(vm_val["out"]["ieee"]["nan_ne_none"], true);
    assert_eq!(vm_val["out"]["ieee"]["neg_nan_ne_none"], true);
    assert_eq!(vm_val["out"]["ieee"]["nan_ne_nan"], true);
    assert_eq!(vm_val["out"]["ieee"]["nan_is_flt"], true);
    assert_eq!(vm_val["out"]["ieee"]["neg_nan_is_flt"], true);
    assert_eq!(vm_val["out"]["ieee"]["unan_ne_none"], true);
    assert_eq!(vm_val["out"]["ieee"]["unan_is_flt"], true);
    assert_eq!(vm_val["out"]["ieee"]["nan_match"], "float_val");
    assert_eq!(vm_val["out"]["ieee"]["neg_nan_match"], "float_val");
    assert_eq!(vm_val["out"]["ieee"]["unan_match"], "float_val");

    // 2. Emit C and compile with strict -Wall -Wextra -Werror -DDADO_RT_DEBUG_ALLOC
    let c_path = tmp.path().join("v090_soft_err_nanbox.c");
    let (emit_ok, eres) = run_dado(&[
        "build",
        &src.to_string_lossy(),
        "--emit-c",
        &c_path.to_string_lossy(),
    ]);
    assert!(emit_ok, "dado build --emit-c failed: {}", eres);

    let cc = find_test_c_compiler();
    let dbg_bin = tmp.path().join(if cfg!(windows) {
        "v090_soft_err_nanbox_dbg.exe"
    } else {
        "v090_soft_err_nanbox_dbg"
    });
    let mut cmd = Command::new(&cc);
    cmd.args([
        "-std=c99",
        "-O2",
        "-Wall",
        "-Wextra",
        "-Werror",
        "-Wno-unused-function",
        "-Wno-unused-parameter",
        "-DDADO_RT_DEBUG_ALLOC",
    ]);
    #[cfg(windows)]
    cmd.arg("-Wl,--stack,16777216");
    cmd.arg("-o").arg(&dbg_bin).arg(&c_path);
    #[cfg(not(windows))]
    cmd.arg("-lm");

    let cc_out = cmd.output().expect("failed to invoke C compiler");
    assert!(
        cc_out.status.success(),
        "strict -Werror -DDADO_RT_DEBUG_ALLOC compile failed:\n{}",
        String::from_utf8_lossy(&cc_out.stderr)
    );

    let (nat_ok, nat_val, nat_err) = run_native_bin(&dbg_bin, &[]);
    assert!(nat_ok && nat_val["ok"] == true, "native failed: {} stderr={}", nat_val, nat_err);
    assert!(!nat_err.contains("DADO_RT_LEAK"), "memory leak detected: {}", nat_err);
    assert!(!nat_err.contains("DADO_RT_DOUBLE_FREE"), "double-free detected: {}", nat_err);
    assert_eq!(nat_val["out"], vm_val["out"], "native output diverged from VM!");
}

#[test]
fn test_v090_aot_turbo_alias_eval_order_utf8_aba_and_inline8_cow() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("v090_edge_stress.dado");
    std::fs::write(
        &src,
        r#"
fn maybe_err_str(fail: bool) -> str! {
  if fail { ret err("FAIL_S", "boom") }
  "_ok"
}

fn try_concat_fail(init: str) -> str! {
  let mut x = init
  x = x + maybe_err_str(true)?
  x
}

fn boxed_eval_order() -> any {
  let mut x = 1
  let r1 = x + {
    x = 10
    2
  }
  let mut xs = [7, 8]
  let r2 = xs[{
    xs = [99]
    0
  }]
  let mut s = "abc"
  let r3 = s + {
    s = "xyz"
    "!"
  }
  { r1:, x_after: x, r2:, xs_after: xs, r3:, s_after: s }
}

cell check_is_int {
  in  { v: int }
  out { is_i: bool }
  run { { is_i: true } }
}

cell coerce_shared_list {
  in  { xs: list<{ a: float, b: int?, c: str?, d: bool? }> }
  out { first_plus_half: float, opt_vals: list<any> }
  run {
    {
      first_plus_half: xs[0].a + 0.5,
      opt_vals: [xs[0].b, xs[0].c, xs[0].d, xs[1].b, xs[1].c, xs[1].d]
    }
  }
}

wire main {
  out {
    alias_res: any,
    eval_res: any,
    utf8_res: any,
    inline8_res: any,
    cow_res: any,
    json_ctrl_ok: bool
  }

  // Group 3: Self-append s = s + s (inline -> heap), xs = xs + xs, and `!?` fallback preserving x
  let mut s = "ab"
  let mut si = 0
  while si < 8 {
    s = s + s
    si = si + 1
  }
  let mut heap_s = txt.join(items: ["0123456789", "abcdefghij", "0123456789", "abcdefghij", "0123456789", "abcdefghij", "0123456789", "abcdefghij", "0123456789", "abcdefghij", "0123456789", "abcdefghij", "0123456789"], sep: "-")
  heap_s = heap_s + heap_s
  let mut xs = [1, 2]
  let mut xi = 0
  while xi < 4 {
    xs = xs + xs
    xi = xi + 1
  }
  let mut keep = "preserved"
  let fb1 = try_concat_fail(keep) !? keep
  let mut keep2 = "base"
  let fb2 = {
    keep2 = keep2 + maybe_err_str(true)?
    keep2
  } !? (keep2 + "_safe")

  // Group 4: Borrow-side-effect evaluation order
  let eval_res = boxed_eval_order()

  // Group 5: UTF-8 slice cache invalidation & ABA across slab pool reuse
  let mut u = "甲乙丙丁戊己庚辛🚀🔥中文测试"
  let u1 = txt.slice(text: u, start: 2, end: 5)
  let u2 = txt.slice(text: u, start: 5, end: 10)
  let u3 = txt.slice(text: u, start: 8, end: 12)
  u = u + "中"
  let u4 = txt.slice(text: u, start: 10, end: 15)
  let u5 = txt.slice(text: u, start: 0, end: 4)
  let mut aba_ok = true
  let mut k = 0
  while k < 32 {
    let tmp_s = "汉" + "字" + (if k % 2 == 0 { "甲乙丙丁" } else { "戊己庚辛" })
    let sl1 = txt.slice(text: tmp_s, start: 2, end: 4)
    let sl2 = txt.slice(text: tmp_s, start: 4, end: 6)
    if k % 2 == 0 {
      if sl1 != "甲乙" || sl2 != "丙丁" { aba_ok = false }
    } else {
      if sl1 != "戊己" || sl2 != "庚辛" { aba_ok = false }
    }
    k = k + 1
  }

  // Group 6a: Inline8 DadoRec expand (10 fields) -> shrink (<= 8) -> re-expand (9), dup keys & spread
  let mut rec = { k0: 0, k1: 1, k2: 2, k3: 3, k4: 4, k5: 5, k6: 6, k7: 7, k8: 8, k9: 9 }
  let r_len_10 = rec.len
  let r_k9 = rec.k9
  let rm1 = rec.remove("k1")
  let rm3 = rec.remove("k3")
  let rm5 = rec.remove("k5")
  let rm7 = rec.remove("k7")
  let r_len_6 = rec.len
  let rm_miss = rec.remove("k7")
  rec["k10"] = 10
  rec["k11"] = 11
  rec["k12"] = 12
  let r_len_9 = rec.len
  let dup = { a: 1, a: 2, b: 9 }
  let base = { a: 10, b: 20 }
  let sp = { ...base, a: 3, c: 30 }

  // Group 6b: Shared list<{ a: int }> passed to list<{ a: float, int?, str?, bool? }> must NOT mutate caller
  let shared = [
    { a: 5, b: 10, c: "hi", d: true },
    { a: 6, b: none, c: none, d: none }
  ]
  let coerced = coerce_shared_list(xs: shared)?
  let caller_still_int = check_is_int(v: shared[0].a)?
  let caller_json = data.to_json(value: shared[0].a)?

  // Group 6c: Embedded NUL & control chars in data.to_json / data.from_json round-trip
  let nul = txt.from_char_code(0)?
  let bel = txt.from_char_code(7)?
  let us = txt.from_char_code(31)?
  let ctrl_s = "A" + nul + "B" + bel + "C" + us + "\n\t\"\\"
  let ctrl_js = data.to_json(value: { s: ctrl_s })?
  let ctrl_back = data.from_json(text: ctrl_js)?
  let json_ctrl_ok = (ctrl_back.s == ctrl_s) && (ctrl_back.s.len == ctrl_s.len)

  {
    alias_res: {
      s_len: s.len,
      s_head: txt.slice(text: s, start: 0, end: 8),
      heap_s_len: heap_s.len,
      xs_len: xs.len,
      xs_tail: xs[31],
      fb1:,
      keep:,
      keep2:,
      fb2:
    },
    eval_res:,
    utf8_res: { u1:, u2:, u3:, u4:, u5:, aba_ok: },
    inline8_res: {
      r_len_10:,
      r_k9:,
      rm1:,
      rm3:,
      rm5:,
      rm7:,
      r_len_6:,
      rm_miss:,
      r_len_9:,
      k12: rec["k12"],
      dup_a: dup.a,
      dup_keys_len: keys(dup).len,
      base_a: base.a,
      sp_a: sp.a,
      sp_keys_len: keys(sp).len
    },
    cow_res: {
      caller_still_int: caller_still_int.is_i,
      caller_json:,
      caller_val_after: shared[0].a,
      callee_plus_half: coerced.first_plus_half,
      opt_vals: coerced.opt_vals
    },
    json_ctrl_ok:
  }
}
"#,
    )
    .unwrap();

    // 1. Rust VM ground truth
    let (vm_ok, vm_val) = run_dado(&["run", &src.to_string_lossy()]);
    assert!(vm_ok && vm_val["ok"] == true, "VM v090_edge_stress failed: {}", vm_val);
    assert_eq!(vm_val["out"]["alias_res"]["s_len"], 512);
    assert_eq!(vm_val["out"]["alias_res"]["xs_len"], 32);
    assert_eq!(vm_val["out"]["alias_res"]["fb1"], "preserved");
    assert_eq!(vm_val["out"]["alias_res"]["keep2"], "base");
    assert_eq!(vm_val["out"]["alias_res"]["fb2"], "base_safe");
    assert_eq!(vm_val["out"]["eval_res"]["r1"], 3);
    assert_eq!(vm_val["out"]["eval_res"]["r2"], 7);
    assert_eq!(vm_val["out"]["eval_res"]["r3"], "abc!");
    assert_eq!(vm_val["out"]["utf8_res"]["aba_ok"], true);
    assert_eq!(vm_val["out"]["utf8_res"]["u4"], "中文测试中");
    assert_eq!(vm_val["out"]["inline8_res"]["r_len_10"], 10);
    assert_eq!(vm_val["out"]["inline8_res"]["r_len_6"], 6);
    assert_eq!(vm_val["out"]["inline8_res"]["r_len_9"], 9);
    assert_eq!(vm_val["out"]["inline8_res"]["dup_a"], 2);
    assert_eq!(vm_val["out"]["inline8_res"]["dup_keys_len"], 2);
    assert_eq!(vm_val["out"]["inline8_res"]["base_a"], 10);
    assert_eq!(vm_val["out"]["inline8_res"]["sp_a"], 3);
    assert_eq!(vm_val["out"]["cow_res"]["caller_still_int"], true);
    assert_eq!(vm_val["out"]["cow_res"]["caller_json"], "5");
    assert_eq!(vm_val["out"]["cow_res"]["callee_plus_half"], 5.5);
    assert_eq!(vm_val["out"]["json_ctrl_ok"], true);

    // 2. Emit C and compile with strict -Wall -Wextra -Werror -DDADO_RT_DEBUG_ALLOC
    let c_path = tmp.path().join("v090_edge_stress.c");
    let (emit_ok, eres) = run_dado(&[
        "build",
        &src.to_string_lossy(),
        "--emit-c",
        &c_path.to_string_lossy(),
    ]);
    assert!(emit_ok, "dado build --emit-c failed: {}", eres);

    let cc = find_test_c_compiler();
    let dbg_bin = tmp.path().join(if cfg!(windows) {
        "v090_edge_stress_dbg.exe"
    } else {
        "v090_edge_stress_dbg"
    });
    let mut cmd = Command::new(&cc);
    cmd.args([
        "-std=c99",
        "-O2",
        "-Wall",
        "-Wextra",
        "-Werror",
        "-Wno-unused-function",
        "-Wno-unused-parameter",
        "-DDADO_RT_DEBUG_ALLOC",
    ]);
    #[cfg(windows)]
    cmd.arg("-Wl,--stack,16777216");
    cmd.arg("-o").arg(&dbg_bin).arg(&c_path);
    #[cfg(not(windows))]
    cmd.arg("-lm");

    let cc_out = cmd.output().expect("failed to invoke C compiler");
    assert!(
        cc_out.status.success(),
        "strict -Werror -DDADO_RT_DEBUG_ALLOC compile failed:\n{}",
        String::from_utf8_lossy(&cc_out.stderr)
    );

    let (nat_ok, nat_val, nat_err) = run_native_bin(&dbg_bin, &[]);
    assert!(nat_ok && nat_val["ok"] == true, "native failed: {} stderr={}", nat_val, nat_err);
    assert!(!nat_err.contains("DADO_RT_LEAK"), "memory leak detected: {}", nat_err);
    assert!(!nat_err.contains("DADO_RT_DOUBLE_FREE"), "double-free detected: {}", nat_err);
    assert_eq!(nat_val["out"], vm_val["out"], "native output diverged from VM!");
}
