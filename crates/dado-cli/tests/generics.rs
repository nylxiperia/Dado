mod common;
use common::*;

#[test]
fn test_v012_generics_types_fns_adt_multimod_vm_vs_native() {
    let tmp = tempfile::tempdir().unwrap();
    let lib_p = tmp.path().join("lib.dado");
    let main_p = tmp.path().join("main.dado");
    let c_p = tmp.path().join("gen_full.c");

    // Cross-module library: private `Inner` referenced inside exported generic `Wrap<T>`,
    // plus module-level `type T` shadowed by `fn shadow_id<T>`!
    let lib_src = r#"
type Inner = { tag: str }
type T = { wrong: str }
type Box<T> = { value: T }
type Pair<A, B> = { first: A, second: B }
type Wrap<T> = { inner: Inner, val: T }
type Tree<T> = enum(Leaf(T) | Node({ left: Tree<T>, right: Tree<T> }))
type Maybe<T> = enum(Nothing | Just(T))
type Either<L, R> = enum(Left(L) | Right(R))

fn id<T>(x: T) -> T {
  x
}

fn shadow_id<T>(x: T) -> T {
  let tmp: T = x
  tmp
}

fn first<T>(xs: list<T>) -> T? {
  if xs.len > 0 { xs[0] } else { none }
}

fn make_pair<A, B>(first: A, second: B) -> Pair<A, B> {
  { first:, second: }
}

fn swap<A, B>(p: Pair<A, B>) -> Pair<B, A> {
  { first: p.second, second: p.first }
}

fn pick<T>(cond: bool, a: T, b: T) -> T {
  if cond { a } else { b }
}

fn contains_val<T>(xs: list<T>, target: T) -> bool {
  for x in xs {
    if x == target { ret true }
  }
  false
}

fn empty_list<T>() -> list<T> {
  []
}

fn wrap_with_inner<T>(val: T) -> Wrap<T> {
  { inner: { tag: "priv" }, val: }
}
"#;

    let main_src = r#"
use "./lib.dado" {
  Box, Pair, Wrap, Tree, Maybe, Either,
  id, shadow_id, first, make_pair, swap, pick, contains_val, empty_list, wrap_with_inner
}

type Local = { k: int }
type DeepBox = Box<Pair<int, list<bytes>>>

fn sum_tree(t: Tree<int>) -> int {
  match t {
    Tree.Leaf(v) => v,
    Tree.Node(n) => sum_tree(n.left) + sum_tree(n.right)
  }
}

fn join_tree(t: Tree<str>) -> str {
  match t {
    Tree.Leaf(s) => s,
    Tree.Node(n) => f"{join_tree(n.left)}-{join_tree(n.right)}"
  }
}

fn unwrap_maybe_int(m: Maybe<int>, def: int) -> int {
  match m {
    Maybe.Nothing => def,
    Maybe.Just(v) => v
  }
}

fn either_label(e: Either<int, str>) -> str {
  match e {
    Either.Left(n) => f"L:{n}",
    Either.Right(s) => f"R:{s}"
  }
}

cell gen_demo {
  in  { b: Box<int>, tree: Tree<str> }
  out {
    b_val: int,
    tree_str: str,
    tree_sum: int,
    swapped: Pair<str, int>,
    swapped_lit: Pair<str, int>,
    piped_first: int,
    shadow_ok: int,
    picked_s: str,
    has_ok: bool,
    empty_len: int,
    maybe_vals: list<int>,
    either_vals: list<str>,
    cross_mod: Wrap<Local>,
    json_box: Box<int>,
    json_tree: str,
    deep_hex: str
  }
  run {
    let b_val = id(b.value) + 1
    let tree_str = join_tree(tree)
    let int_tree: Tree<int> = Tree.Node({
      left: Tree.Leaf(10),
      right: Tree.Node({ left: Tree.Leaf(20), right: Tree.Leaf(12) })
    })
    let tree_sum = sum_tree(int_tree)

    // Nested generic inference + pipe + explicit multi-type-arg + record literal inference
    let swapped = make_pair(first: 7, second: "seven") |> swap()
    let swapped_lit = swap<int, str>({ first: 99, second: "lit" })
    let piped_first = ([11, 22, 33] |> first()) ?? -1
    let shadow_ok = shadow_id(42)
    let picked_s = pick(cond: false, a: "no", b: "yes")
    let has_ok = contains_val(xs: ["a", "b", "c"], target: "b")
    let em = empty_list<int>()
    let empty_len = em.len

    // Generic ADT unit & partial-constrained variants
    let m1: Maybe<int> = Maybe.Nothing
    let m2: Maybe<int> = Maybe.Just(55)
    let maybe_vals = [unwrap_maybe_int(m: m1, def: 5), unwrap_maybe_int(m: m2, def: 5)]
    let e1: Either<int, str> = Either.Left(3)
    let e2: Either<int, str> = Either.Right("ok")
    let either_vals = [either_label(e1), either_label(e2)]

    // Cross-module generic Wrap<Local> combining lib's private Inner and main's Local
    let cross_mod: Wrap<Local> = wrap_with_inner({ k: 123 })

    // Generic data.from_json<Box<int>>, data.from_json<Tree<str>>, nested Box<Pair<int, list<bytes>>>
    let json_box = data.from_json<Box<int>>("{\"value\":88}")?
    let parsed_tree = data.from_json<Tree<str>>("{\"Node\":{\"left\":{\"Leaf\":\"hi\"},\"right\":{\"Leaf\":\"there\"}}}")?
    let json_tree = join_tree(parsed_tree)
    let deep = data.from_json<DeepBox>("{\"value\":{\"first\":1,\"second\":[\"SGVsbG8=\"]}}")?
    let deep_hex = bytes.to_hex(deep.value.second[0])

    {
      b_val:,
      tree_str:,
      tree_sum:,
      swapped:,
      swapped_lit:,
      piped_first:,
      shadow_ok:,
      picked_s:,
      has_ok:,
      empty_len:,
      maybe_vals:,
      either_vals:,
      cross_mod:,
      json_box:,
      json_tree:,
      deep_hex:
    }
  }
}
"#;

    std::fs::write(&lib_p, lib_src).unwrap();
    std::fs::write(&main_p, main_src).unwrap();
    let main_s = main_p.to_string_lossy().to_string();

    // 1. Static check must pass with 0 diagnostics
    let (chk_ok, chk_v) = run_dado(&["check", &main_s]);
    assert!(chk_ok && chk_v["ok"] == true, "dado check failed on v0.12 generics: {}", chk_v);

    // 2. VM --schema vs Native --schema parity
    let (vm_sc_ok, vm_sc_v) = run_dado(&["run", &main_s, "--schema"]);
    assert!(vm_sc_ok, "VM --schema failed: {}", vm_sc_v);

    let (em_ok, em_v) = run_dado(&["build", &main_s, "--emit-c", &c_p.to_string_lossy()]);
    assert!(em_ok, "emit-c gen_full failed: {}", em_v);
    let cc = find_test_c_compiler();
    let dbg_bin = tmp.path().join(if cfg!(windows) { "gen_full_dbg.exe" } else { "gen_full_dbg" });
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
    cmd.arg("-o").arg(&dbg_bin).arg(&c_p);
    #[cfg(not(windows))]
    cmd.arg("-lm");
    let cc_out = cmd.output().expect("failed to invoke C compiler for gen_full");
    assert!(
        cc_out.status.success(),
        "gen_full -Werror -DDADO_RT_DEBUG_ALLOC compile failed:\n{}",
        String::from_utf8_lossy(&cc_out.stderr)
    );

    let (nat_sc_ok, nat_sc_v, nat_sc_err) = run_native_bin(&dbg_bin, &["--schema"]);
    assert!(nat_sc_ok, "Native --schema failed: {} stderr={}", nat_sc_v, nat_sc_err);
    assert!(!nat_sc_err.contains("DADO_RT_LEAK"), "leak in --schema: {}", nat_sc_err);
    assert_eq!(nat_sc_v, vm_sc_v, "VM vs Native --schema mismatch for generic inputs/outputs!");
    // Confirm cyclic Tree<str> emitted `$ref: "Tree<str>"`
    let sc_str = serde_json::to_string(&vm_sc_v).unwrap();
    assert!(sc_str.contains(r#""$ref":"Tree<str>""#), "expected cyclic $ref Tree<str> in schema: {}", sc_str);

    // 3. VM vs Native AOT execution parity + 0 leaks
    let cli_args = [
        "--b",
        r#"{"value":41}"#,
        "--tree",
        r#"{"Node":{"left":{"Leaf":"alpha"},"right":{"Leaf":"beta"}}}"#,
    ];
    let mut vm_args = vec!["run", &main_s];
    vm_args.extend_from_slice(&cli_args);
    let (vm_ok, vm_val) = run_dado(&vm_args);
    assert!(vm_ok && vm_val["ok"] == true, "VM gen_full failed: {}", vm_val);

    let (nat_ok, nat_val, nat_err) = run_native_bin(&dbg_bin, &cli_args);
    assert!(nat_ok && nat_val["ok"] == true, "Native gen_full failed: {} stderr={}", nat_val, nat_err);
    assert!(!nat_err.contains("DADO_RT_LEAK"), "leak in gen_full: {}", nat_err);
    assert!(!nat_err.contains("DADO_RT_DOUBLE_FREE"), "double-free in gen_full: {}", nat_err);
    assert_eq!(nat_val["out"], vm_val["out"], "VM vs Native gen_full output mismatch!");

    let out = &vm_val["out"];
    assert_eq!(out["b_val"], 42);
    assert_eq!(out["tree_str"], "alpha-beta");
    assert_eq!(out["tree_sum"], 42);
    assert_eq!(out["swapped"], serde_json::json!({"first": "seven", "second": 7}));
    assert_eq!(out["swapped_lit"], serde_json::json!({"first": "lit", "second": 99}));
    assert_eq!(out["piped_first"], 11);
    assert_eq!(out["shadow_ok"], 42);
    assert_eq!(out["picked_s"], "yes");
    assert_eq!(out["has_ok"], true);
    assert_eq!(out["empty_len"], 0);
    assert_eq!(out["maybe_vals"], serde_json::json!([5, 55]));
    assert_eq!(out["either_vals"], serde_json::json!(["L:3", "R:ok"]));
    assert_eq!(out["cross_mod"], serde_json::json!({"inner": {"tag": "priv"}, "val": {"k": 123}}));
    assert_eq!(out["json_box"], serde_json::json!({"value": 88}));
    assert_eq!(out["json_tree"], "hi-there");
    assert_eq!(out["deep_hex"], "48656c6c6f");
}

#[test]
fn test_v012_generics_static_diagnostics_and_guards() {
    let tmp = tempfile::tempdir().unwrap();
    let cases: Vec<(&str, &str, &str)> = vec![
        (
            "param_arith.dado",
            "fn bad<T>(x: T) -> T { x + 1 }\ncell c { out { r: int } run { { r: bad(1) } } }",
            "TYP002",
        ),
        (
            "param_bitwise.dado",
            "fn bad<T>(x: T) -> int { x & 1 }\ncell c { out { r: int } run { { r: bad(1) } } }",
            "TYP002",
        ),
        (
            "param_ord.dado",
            "fn bad<T>(a: T, b: T) -> bool { a < b }\ncell c { out { r: bool } run { { r: bad(a: 1, b: 2) } } }",
            "TYP002",
        ),
        (
            "param_field.dado",
            "fn bad<T>(x: T) -> int { x.len }\ncell c { out { r: int } run { { r: bad(\"a\") } } }",
            "TYP002",
        ),
        (
            "param_index.dado",
            "fn bad<T>(x: T) -> any { x[0] }\ncell c { out { r: any } run { { r: bad([1]) } } }",
            "TYP002",
        ),
        (
            "param_for.dado",
            "fn bad<T>(x: T) -> int { for i in x { ret 1 } 0 }\ncell c { out { r: int } run { { r: bad([1]) } } }",
            "TYP002",
        ),
        (
            "infer_conflict.dado",
            "fn pick<T>(cond: bool, a: T, b: T) -> T { if cond { a } else { b } }\ncell c { out { r: any } run { { r: pick(cond: true, a: 1, b: \"x\") } } }",
            "TYP002",
        ),
        (
            "missing_type_args.dado",
            "type Box<T> = { value: T }\ncell c { in { x: Box } out { r: int } run { { r: 1 } } }",
            "TYP002",
        ),
        (
            "wrong_arity.dado",
            "type Pair<A, B> = { first: A, second: B }\ncell c { in { x: Pair<int> } out { r: int } run { { r: 1 } } }",
            "TYP002",
        ),
        (
            "non_generic_type_app.dado",
            "type Num = int\ncell c { in { x: Num<int> } out { r: int } run { { r: 1 } } }",
            "TYP002",
        ),
        (
            "uninferable_call.dado",
            "fn empty_list<T>() -> list<T> { [] }\ncell c { out { r: list<int> } run { { r: empty_list() } } }",
            "TYP002",
        ),
        (
            "mono_fn_type_arg.dado",
            "fn inc(x: int) -> int { x + 1 }\ncell c { out { r: int } run { { r: inc<int>(1) } } }",
            "TYP002",
        ),
        (
            "generic_cell.dado",
            "cell Foo<T> { out { r: int } run { { r: 1 } } }",
            "SYN005",
        ),
        (
            "generic_wire.dado",
            "wire Bar<T> { out { r: int } { r: 1 } }",
            "SYN005",
        ),
        (
            "empty_tparams.dado",
            "type Bad<> = int\ncell c { out { r: int } run { { r: 1 } } }",
            "SYN005",
        ),
        (
            "dup_tparams.dado",
            "type Dup<T, T> = { a: T }\ncell c { out { r: int } run { { r: 1 } } }",
            "DUP001",
        ),
        (
            "cycle_direct.dado",
            "type Loop<T> = Loop<T>\ncell c { out { r: int } run { { r: 1 } } }",
            "TYP000",
        ),
        (
            "cycle_nested.dado",
            "type Loop<T> = Loop<list<T>>\ncell c { out { r: int } run { { r: 1 } } }",
            "TYP000",
        ),
        (
            "mat002_generic_adt.dado",
            "type Tree<T> = enum(Leaf(T) | Node({ left: Tree<T>, right: Tree<T> }))\nfn f(t: Tree<int>) -> int { match t { Tree.Leaf(v) => v } }\ncell c { out { r: int } run { { r: f(Tree.Leaf(1)) } } }",
            "MAT002",
        ),
    ];

    for (fname, src, want_code) in cases {
        let p = tmp.path().join(fname);
        std::fs::write(&p, src).unwrap();
        let (ok, val) = run_dado(&["check", &p.to_string_lossy()]);
        assert!(!ok && val["ok"] == false, "expected check failure ({}) for {}, got {}", want_code, fname, val);
        let diags = val["diagnostics"].as_array().cloned().unwrap_or_default();
        let has_code = diags.iter().any(|d| d["code"] == want_code);
        assert!(
            has_code,
            "case {} expected diagnostic {}, got {:?}",
            fname, want_code, diags
        );
    }
}

#[test]
fn test_v012_generics_hybrid_codegen_emit_c_and_debug_alloc() {
    let tmp = tempfile::tempdir().unwrap();
    let src_p = tmp.path().join("hybrid_gen.dado");
    let c_p = tmp.path().join("hybrid_gen.c");

    let src = r#"
fn id<T>(x: T) -> T {
  x
}

fn pick<T>(cond: bool, a: T, b: T) -> T {
  if cond { a } else { b }
}

fn hot_scalar_sum(n: int) -> int {
  let mut i = 0
  let mut acc = 0
  while i < n {
    let v = id(i)
    acc = acc + pick(cond: (i % 2) == 0, a: v, b: 1)
    i = i + 1
  }
  acc
}

cell hybrid_test {
  in  { n: int = 10 }
  out {
    i_res: int,
    f_res: float,
    b_res: bool,
    s_res: str,
    by_hex: str,
    ls_res: list<int>,
    rec_res: { a: int },
    hot_sum: int
  }
  run {
    let i_res = pick(cond: true, a: id(42), b: 0)
    let f_res = pick(cond: false, a: 1.5, b: id(3.25))
    let b_res = id(true)
    let s_res = pick(cond: true, a: id("hello"), b: "world")
    let raw = bytes.from_str("abc")
    let by_hex = bytes.to_hex(id(raw))
    let ls_res = id([1, 2, 3])
    let rec_res = id({ a: 9 })
    let hot_sum = hot_scalar_sum(n)
    { i_res:, f_res:, b_res:, s_res:, by_hex:, ls_res:, rec_res:, hot_sum: }
  }
}
"#;
    std::fs::write(&src_p, src).unwrap();
    let src_s = src_p.to_string_lossy().to_string();

    // 1. Emit C and inspect hybrid compilation evidence!
    let (em_ok, em_v) = run_dado(&["build", &src_s, "--emit-c", &c_p.to_string_lossy()]);
    assert!(em_ok, "emit-c hybrid_gen failed: {}", em_v);
    let c_src = std::fs::read_to_string(&c_p).unwrap();

    // Single shared boxed DadoVal definition for `id` and `pick` (0 heap-type code bloat!)
    let boxed_id_defs = c_src.matches("DadoVal d_m0_fn_id(DadoVal p_0_x) {").count();
    let boxed_pick_defs = c_src.matches("DadoVal d_m0_fn_pick(DadoVal p_0_cond, DadoVal p_1_a, DadoVal p_2_b) {").count();
    assert_eq!(boxed_id_defs, 1, "expected exactly 1 shared boxed DadoVal def for id<T>, found {}", boxed_id_defs);
    assert_eq!(boxed_pick_defs, 1, "expected exactly 1 shared boxed DadoVal def for pick<T>, found {}", boxed_pick_defs);

    // Automatic unboxed scalar specializations for int64_t / double / bool in isolated `fng` namespace!
    assert!(
        c_src.contains("static inline int64_t d_m0_fng_id__int(int64_t up_0_x, DadoVal* d_err)"),
        "missing unboxed int64_t specialization for id<int>"
    );
    assert!(
        c_src.contains("static inline double d_m0_fng_id__float(double up_0_x, DadoVal* d_err)"),
        "missing unboxed double specialization for id<float>"
    );
    assert!(
        c_src.contains("static inline bool d_m0_fng_id__bool(bool up_0_x, DadoVal* d_err)"),
        "missing unboxed bool specialization for id<bool>"
    );
    assert!(
        c_src.contains("static inline int64_t d_m0_fng_pick__int(bool up_0_cond, int64_t up_1_a, int64_t up_2_b, DadoVal* d_err)"),
        "missing unboxed int64_t specialization for pick<int>"
    );
    assert!(
        c_src.contains("static inline double d_m0_fng_pick__float(bool up_0_cond, double up_1_a, double up_2_b, DadoVal* d_err)"),
        "missing unboxed double specialization for pick<float>"
    );
    // Hot numeric loop itself stays fully unboxed and calls `d_m0_fng_id__int` / `d_m0_fng_pick__int`!
    assert!(
        c_src.contains("static int64_t d_m0_fnu_hot_scalar_sum(int64_t up_0_n, DadoVal* d_err)"),
        "expected hot_scalar_sum calling generic id/pick to stay unboxed!"
    );
    // Heap types (`str`, `bytes`, `list`, `Record`) must NOT spawn monomorphized copies!
    assert!(!c_src.contains("fng_id__str"), "heap type str should share boxed fn, not monomorphize!");
    assert!(!c_src.contains("fng_id__bytes"), "heap type bytes should share boxed fn, not monomorphize!");
    assert!(!c_src.contains("fng_id__list"), "heap type list should share boxed fn, not monomorphize!");

    // 2. Compile with -std=c99 -O2 -Wall -Wextra -Werror -Wno-unused-function -DDADO_RT_DEBUG_ALLOC
    let cc = find_test_c_compiler();
    let dbg_bin = tmp.path().join(if cfg!(windows) { "hybrid_gen_dbg.exe" } else { "hybrid_gen_dbg" });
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
    #[cfg(windows)]
    cmd.arg("-Wl,--stack,16777216");
    cmd.arg("-o").arg(&dbg_bin).arg(&c_p);
    #[cfg(not(windows))]
    cmd.arg("-lm");
    let cc_out = cmd.output().expect("failed to invoke C compiler for hybrid_gen");
    assert!(
        cc_out.status.success(),
        "hybrid_gen -Werror -DDADO_RT_DEBUG_ALLOC compile failed:\n{}",
        String::from_utf8_lossy(&cc_out.stderr)
    );

    // 3. VM vs Native AOT parity + 0 leaks / 0 double-free
    let (vm_ok, vm_val) = run_dado(&["run", &src_s, "--n", "10"]);
    assert!(vm_ok && vm_val["ok"] == true, "VM hybrid_gen failed: {}", vm_val);
    let (nat_ok, nat_val, nat_err) = run_native_bin(&dbg_bin, &["--n", "10"]);
    assert!(nat_ok && nat_val["ok"] == true, "Native hybrid_gen failed: {} stderr={}", nat_val, nat_err);
    assert!(!nat_err.contains("DADO_RT_LEAK"), "leak in hybrid_gen: {}", nat_err);
    assert!(!nat_err.contains("DADO_RT_DOUBLE_FREE"), "double-free in hybrid_gen: {}", nat_err);
    assert_eq!(nat_val["out"], vm_val["out"], "VM vs Native hybrid_gen mismatch!");
    assert_eq!(vm_val["out"]["i_res"], 42);
    assert_eq!(vm_val["out"]["f_res"], 3.25);
    assert_eq!(vm_val["out"]["b_res"], true);
    assert_eq!(vm_val["out"]["s_res"], "hello");
    assert_eq!(vm_val["out"]["by_hex"], "616263");
    assert_eq!(vm_val["out"]["hot_sum"], 25); // evens 0+2+4+6+8=20 + 5 odds*1 = 25
}

#[test]
fn test_v012_generics_formatter_and_headless_ide_toolchain() {
    let tmp = tempfile::tempdir().unwrap();
    let src_p = tmp.path().join("ide_gen.dado");
    let src = r#"
type T = { outer: int }
type Box<T> = { value: T }
type Pair<A, B> = { first: A, second: B }

fn swap<A, B>(p: Pair<A, B>) -> Pair<B, A> {
  { first: p.second, second: p.first }
}

fn id<T>(x: T) -> T {
  let tmp: T = x
  tmp
}

cell demo {
  in  { b: Box<int>, outer: T }
  out { p: Pair<str, int>, o: T }
  run {
    let p0: Pair<int, str> = { first: id(b.value), second: "hi" }
    let p = swap<int, str>(p0)
    let _parsed = data.from_json<Box<Pair<int, list<str>>>>("{\"value\":{\"first\":1,\"second\":[\"a\"]}}")?
    { p:, o: outer }
  }
}
"#;
    std::fs::write(&src_p, src).unwrap();
    let src_s = src_p.to_string_lossy().to_string();

    // 1. `dado fix` idempotent round-trip on generic declarations, App types, and explicit calls
    let (f1_ok, f1_v) = run_dado(&["fix", &src_s]);
    assert!(f1_ok, "dado fix pass 1 failed: {}", f1_v);
    let after1 = std::fs::read_to_string(&src_p).unwrap();
    let (f2_ok, f2_v) = run_dado(&["fix", &src_s]);
    assert!(f2_ok, "dado fix pass 2 failed: {}", f2_v);
    let after2 = std::fs::read_to_string(&src_p).unwrap();
    assert_eq!(after1, after2, "dado fix not idempotent on generic syntax!");
    assert!(after1.contains("type Box<T> ="), "formatted output lost Box<T>: {}", after1);
    assert!(after1.contains("fn swap<A, B>("), "formatted output lost swap<A, B>: {}", after1);
    assert!(after1.contains("swap<int, str>(p0)"), "formatted output lost explicit call args: {}", after1);

    // 2. `dado map` includes generic signatures
    let (map_ok, map_v) = run_dado(&["map", &src_s]);
    assert!(map_ok, "dado map failed: {}", map_v);
    let map_types = map_v["types"].as_array().unwrap();
    let map_fns = map_v["fns"].as_array().unwrap();
    assert!(map_types.iter().any(|x| x.as_str().unwrap_or("").starts_with("Box<T>=")), "map missing Box<T>: {}", map_v);
    assert!(map_fns.iter().any(|x| x.as_str() == Some("swap<A, B>")), "map missing swap<A, B>: {}", map_v);

    // 3. `dado def` shows generic signatures
    let (def_ok, def_v) = run_dado(&["def", &src_s, "swap"]);
    assert!(def_ok && def_v["ok"] == true, "dado def swap failed: {}", def_v);
    assert!(def_v["defs"][0]["sig"].as_str().unwrap_or("").contains("fn swap<A, B>("), "def swap missing <A, B>: {}", def_v);

    // 4. `dado inspect` exposes type_params
    let (ins_ok, ins_v) = run_dado(&["inspect", &src_s, "Box"]);
    assert!(ins_ok && ins_v["ok"] == true, "dado inspect Box failed: {}", ins_v);
    assert_eq!(ins_v["type_params"], serde_json::json!(["T"]));

    // 5. `dado refs`: Box found in App & Call<Box<...>>; module `type T` NOT falsely matched inside `Box<T>` or `fn id<T>`!
    let (rb_ok, rb_v) = run_dado(&["refs", &src_s, "Box"]);
    assert!(rb_ok && rb_v["ok"] == true, "dado refs Box failed: {}", rb_v);
    assert_eq!(rb_v["count"], 2, "expected 2 refs to Box (in field + from_json), got {}", rb_v);

    let (rt_ok, rt_v) = run_dado(&["refs", &src_s, "T"]);
    assert!(rt_ok && rt_v["ok"] == true, "dado refs T failed: {}", rt_v);
    // Only `outer: T` and `o: T` in cell demo (NOT `value: T` in Box<T> and NOT `x: T`/`tmp: T` in id<T>!)
    assert_eq!(rt_v["count"], 2, "bound type param T falsely matched module type T: {}", rt_v);

    // 6. `dado refactor rename`: rename `Box` -> `Wrapper` and `swap` -> `flip`, then `dado check`!
    let (rn1_ok, rn1_v) = run_dado(&["refactor", "rename", &src_s, "Box", "Wrapper", "--apply"]);
    assert!(rn1_ok && rn1_v["ok"] == true, "rename Box->Wrapper failed: {}", rn1_v);
    let (rn2_ok, rn2_v) = run_dado(&["refactor", "rename", &src_s, "swap", "flip", "--apply"]);
    assert!(rn2_ok && rn2_v["ok"] == true, "rename swap->flip failed: {}", rn2_v);
    let renamed = std::fs::read_to_string(&src_p).unwrap();
    assert!(renamed.contains("type Wrapper<T> ="), "rename missed TypeDecl: {}", renamed);
    assert!(renamed.contains("b: Wrapper<int>"), "rename missed App ref: {}", renamed);
    assert!(renamed.contains("data.from_json<Wrapper<Pair<int, list<str>>>>"), "rename missed Call type_arg App: {}", renamed);
    assert!(renamed.contains("fn flip<A, B>("), "rename missed FnDecl: {}", renamed);
    assert!(renamed.contains("flip<int, str>(p0)"), "rename missed Call site: {}", renamed);

    let (chk_ok, chk_v) = run_dado(&["check", &src_s]);
    assert!(chk_ok && chk_v["ok"] == true, "dado check failed after refactor rename: {}", chk_v);
}

#[test]
fn test_v012_audit_p0_parser_namespace_worklist_and_gradual_fallback() {
    let tmp = tempfile::tempdir().unwrap();
    let cc = find_test_c_compiler();

    // P0-1: Strict generic call disambiguation (comparisons vs negative ranges / nested apps / enum)
    let p01_p = tmp.path().join("p01_disambig.dado");
    let p01_bin = tmp.path().join(if cfg!(windows) { "p01_disambig.exe" } else { "p01_disambig" });
    let p01_src = r#"
type Box<T> = { v: T }
type Pair<A, B> = { first: A, second: B }

fn id<T>(x: T) -> T { x }
fn swap<A, B>(a: A, b: B) -> Pair<B, A> { { first: b, second: a } }
fn pair(x: bool, y: bool) -> { x: bool, y: bool } { { x:, y: } }

fn check_multiline(a: int, b: int, c: int) -> bool {
  if a < b { ret true }
  c > (1)
}

cell demo {
  in  { a: int = 1, b: int = 2, c: int = 3 }
  out {
    p1: { x: bool, y: bool },
    p2: { x: bool, y: bool },
    p3: { x: bool, y: bool },
    ml: bool,
    r1: int,
    r2: int,
    sw_b: int,
    en: str
  }
  run {
    let p1 = pair(x: a < b, y: c > (1))
    let p2 = pair(x: a < 1, y: c > (0))
    let p3 = if a < b { pair(x: c > (1), y: a < b) } else { { x: false, y: false } }
    let ml = check_multiline(a: 5, b: 2, c: 3)
    let r1 = id<int(-10..10)>(5)
    let r2 = data.from_json<int(-5..5)>("3")?
    let sw = swap<Box<int>, Pair<str, bytes>>(a: { v: 7 }, b: { first: "ok", second: bytes.from_str("hi") })
    let en = data.from_json<enum("a"|"b")>("\"a\"")?
    { p1:, p2:, p3:, ml:, r1:, r2:, sw_b: sw.second.v, en: }
  }
}
"#;
    std::fs::write(&p01_p, p01_src).unwrap();
    let p01_s = p01_p.to_string_lossy().to_string();
    let (vm_ok, vm_v) = run_dado(&["run", &p01_s]);
    assert!(vm_ok && vm_v["ok"] == true, "P0-1 VM failed: {}", vm_v);
    let (bld_ok, bld_v) = run_dado(&["build", &p01_s, "--native", "-o", &p01_bin.to_string_lossy()]);
    assert!(bld_ok, "P0-1 native build failed: {}", bld_v);
    let (nat_ok, nat_v, nat_err) = run_native_bin(&p01_bin, &[]);
    assert!(nat_ok && nat_v["ok"] == true, "P0-1 native run failed: {} {}", nat_v, nat_err);
    assert_eq!(nat_v["out"], vm_v["out"], "P0-1 VM vs Native mismatch");
    assert_eq!(vm_v["out"]["r1"], 5);
    assert_eq!(vm_v["out"]["r2"], 3);
    assert_eq!(vm_v["out"]["sw_b"], 7);
    assert_eq!(vm_v["out"]["en"], "a");
    assert_eq!(vm_v["out"]["ml"], true);

    // Also verify positional pair(a < b, c > (1)) parses as two binary comparisons, NOT a generic call!
    let p01_pos_p = tmp.path().join("p01_pos_ast.dado");
    std::fs::write(
        &p01_pos_p,
        "fn pair(x: bool, y: bool) -> bool { x && y }\nfn f(a: int, b: int, c: int) -> bool { pair(a < b, c > (1)) }\ncell c { out { ok: bool } run { { ok: true } } }\n",
    )
    .unwrap();
    let (ast_ok, ast_v) = run_dado(&["ast", &p01_pos_p.to_string_lossy()]);
    assert!(ast_ok, "P0-1 positional pair(a < b, c > (1)) ast failed: {}", ast_v);
    let ast_str = ast_v.to_string();
    assert!(ast_str.contains("\"Lt\"") && ast_str.contains("\"Gt\""), "expected Lt and Gt binary ops, got: {}", ast_str);

    // P0-2: Generic scalar specialization C symbol namespace isolation (`foo<T>` + `foo__u_int`)
    let p02_p = tmp.path().join("p02_ns.dado");
    let p02_bin = tmp.path().join(if cfg!(windows) { "p02_ns.exe" } else { "p02_ns" });
    std::fs::write(
        &p02_p,
        r#"
fn foo<T>(x: T) -> T { x }
fn foo__u_int(x: int) -> int { x + 100 }
cell c {
  in  { n: int = 7 }
  out { a: int, b: int }
  run { { a: foo(n), b: foo__u_int(n) } }
}
"#,
    )
    .unwrap();
    let p02_s = p02_p.to_string_lossy().to_string();
    let (vm2_ok, vm2_v) = run_dado(&["run", &p02_s]);
    assert!(vm2_ok && vm2_v["ok"] == true, "P0-2 VM failed: {}", vm2_v);
    let (b2_ok, b2_v) = run_dado(&["build", &p02_s, "--native", "-o", &p02_bin.to_string_lossy()]);
    assert!(b2_ok, "P0-2 native build failed (BLD004 collision?): {}", b2_v);
    let (n2_ok, n2_v, n2_err) = run_native_bin(&p02_bin, &[]);
    assert!(n2_ok && n2_v["ok"] == true, "P0-2 native run failed: {} {}", n2_v, n2_err);
    assert_eq!(n2_v["out"], vm2_v["out"]);
    assert_eq!(vm2_v["out"]["a"], 7);
    assert_eq!(vm2_v["out"]["b"], 107);

    // P0-3: Generic fn body concrete `data.from_json<Tree<int>>` registers `$T_<id>` with full recursive validation
    let p03_p = tmp.path().join("p03_worklist.dado");
    let p03_bin = tmp.path().join(if cfg!(windows) { "p03_worklist.exe" } else { "p03_worklist" });
    std::fs::write(
        &p03_p,
        r#"
type Tree<T> = enum(Leaf(T) | Node({ left: Tree<T>, right: Tree<T> }))

fn sum_tree(t: Tree<int>) -> int {
  match t {
    Tree.Leaf(v) => v,
    Tree.Node(n) => sum_tree(n.left) + sum_tree(n.right)
  }
}

fn parse_and_sum<T>(tag: T, raw: str) -> { tag: T, total: int }! {
  let t = data.from_json<Tree<int>>(raw)?
  { tag:, total: sum_tree(t) }
}

cell demo {
  in  { raw: str }
  out { total: int }
  run {
    let r = parse_and_sum(tag: "ok", raw:)?
    { total: r.total }
  }
}
"#,
    )
    .unwrap();
    let p03_s = p03_p.to_string_lossy().to_string();
    let (b3_ok, b3_v) = run_dado(&["build", &p03_s, "--native", "-o", &p03_bin.to_string_lossy()]);
    assert!(b3_ok, "P0-3 native build failed: {}", b3_v);

    let good_tree = r#"{"Node":{"left":{"Leaf":10},"right":{"Node":{"left":{"Leaf":20},"right":{"Leaf":12}}}}}"#;
    let (vm3g_ok, vm3g_v) = run_dado(&["run", &p03_s, "--raw", good_tree]);
    assert!(vm3g_ok && vm3g_v["ok"] == true, "P0-3 VM good tree failed: {}", vm3g_v);
    let (n3g_ok, n3g_v, n3g_err) = run_native_bin(&p03_bin, &["--raw", good_tree]);
    assert!(n3g_ok && n3g_v["ok"] == true, "P0-3 Native good tree failed: {} {}", n3g_v, n3g_err);
    assert_eq!(vm3g_v["out"]["total"], 42);
    assert_eq!(n3g_v["out"], vm3g_v["out"]);

    let bad_tree = r#"{"Node":{"left":{"Leaf":"oops"},"right":{"Leaf":1}}}"#;
    let (vm3b_ok, vm3b_v) = run_dado(&["run", &p03_s, "--raw", bad_tree]);
    assert!(!vm3b_ok && vm3b_v["ok"] == false, "P0-3 VM must reject invalid nested Tree<int>: {}", vm3b_v);
    let (n3b_ok, n3b_v, _) = run_native_bin(&p03_bin, &["--raw", bad_tree]);
    assert!(!n3b_ok && n3b_v["ok"] == false, "P0-3 Native must reject invalid nested Tree<int>: {}", n3b_v);

    // P0-4: Boxed -> Unboxed generic dispatch graceful fallback on runtime gradual-type mutation (0 leaks!)
    let p04_p = tmp.path().join("p04_fallback.dado");
    let p04_c = tmp.path().join("p04_fallback.c");
    let p04_bin = tmp.path().join(if cfg!(windows) { "p04_fallback.exe" } else { "p04_fallback" });
    std::fs::write(
        &p04_p,
        r#"
fn id<T>(x: T) -> T { x }

cell demo {
  in  { flip: bool = true }
  out { straight: any, branched: any, fast_i: int }
  run {
    let mut x: any = 1
    x = data.from_json("\"hello\"")?
    let straight = id(x)

    let mut y = 1
    if flip {
      y = data.from_json("\"world\"")?
    }
    let branched = id(y)
    let fast_i = id(42)
    { straight:, branched:, fast_i: }
  }
}
"#,
    )
    .unwrap();
    let p04_s = p04_p.to_string_lossy().to_string();
    let (em4_ok, em4_v) = run_dado(&["build", &p04_s, "--emit-c", &p04_c.to_string_lossy()]);
    assert!(em4_ok, "P0-4 emit-c failed: {}", em4_v);
    let mut cmd = Command::new(&cc);
    cmd.args(["-std=c99", "-O2", "-Wall", "-Wextra", "-Werror", "-Wno-unused-function", "-DDADO_RT_DEBUG_ALLOC"]);
    #[cfg(windows)]
    cmd.arg("-Wl,--stack,16777216");
    cmd.arg("-o").arg(&p04_bin).arg(&p04_c);
    #[cfg(not(windows))]
    cmd.arg("-lm");
    let cc_out = cmd.output().unwrap();
    assert!(cc_out.status.success(), "P0-4 clang -Werror failed:\n{}", String::from_utf8_lossy(&cc_out.stderr));

    for flip_arg in ["true", "false"] {
        let (vm4_ok, vm4_v) = run_dado(&["run", &p04_s, "--flip", flip_arg]);
        assert!(vm4_ok && vm4_v["ok"] == true, "P0-4 VM ({}) failed: {}", flip_arg, vm4_v);
        let (n4_ok, n4_v, n4_err) = run_native_bin(&p04_bin, &["--flip", flip_arg]);
        assert!(n4_ok && n4_v["ok"] == true, "P0-4 Native ({}) failed: {} {}", flip_arg, n4_v, n4_err);
        assert!(!n4_err.contains("DADO_RT_LEAK"), "P0-4 leak: {}", n4_err);
        assert!(!n4_err.contains("DADO_RT_DOUBLE_FREE"), "P0-4 double-free: {}", n4_err);
        assert_eq!(n4_v["out"], vm4_v["out"], "P0-4 VM vs Native mismatch ({})", flip_arg);
    }
}

#[test]
fn test_v012_audit_p1_and_p2_all_regressions() {
    let tmp = tempfile::tempdir().unwrap();

    // Static rejection matrix: P1-1, P1-2, P2-1, P2-3 (negative), P2-4
    let static_cases: Vec<(&str, &str, &str)> = vec![
        // P1-1: data.from_json with uninstantiated TypeVar
        (
            "p11_from_json_tv.dado",
            "fn parse_t<T>(s: str) -> T! { data.from_json<T>(s) }\ncell c { out { r: int } run { { r: 1 } } }",
            "TYP002",
        ),
        (
            "p11_from_json_nested_tv.dado",
            "type Box<T> = { v: T }\nfn parse_b<T>(s: str) -> Box<T>! { data.from_json<Box<T>>(s) }\ncell c { out { r: int } run { { r: 1 } } }",
            "TYP002",
        ),
        // P1-2: Identity generic alias forwarding cycles -> TYP000
        (
            "p12_id_cycle_gen.dado",
            "type Id<T> = T\ntype Bad<T> = Id<Bad<T>>\ncell c { out { r: int } run { { r: 1 } } }",
            "TYP000",
        ),
        (
            "p12_id_cycle_mono.dado",
            "type Id<T> = T\ntype Bad2 = Id<Bad2>\ncell c { out { r: int } run { { r: 1 } } }",
            "TYP000",
        ),
        // P2-1: match variant pattern shadowed by bound type parameter T -> TYP002
        (
            "p21_match_tparam_shadow.dado",
            "type T = enum(A | B)\nfn f<T>(x: any) -> int { match x { T.A => 1, _ => 0 } }\ncell c { out { r: int } run { { r: 1 } } }",
            "TYP002",
        ),
        // P2-3 (negative): generic alias Opt<T> = Maybe<T> infers v: int (rejects v + "bad"!)
        (
            "p23_alias_adt_match_bad.dado",
            "type Maybe<T> = enum(Just(T) | Nothing)\ntype Opt<T> = Maybe<T>\nfn bad(x: Opt<int>) -> int { match x { Opt.Just(v) => v + \"bad\", Opt.Nothing => 0 } }\ncell c { out { r: int } run { { r: 1 } } }",
            "TYP002",
        ),
        // P2-4: built-in type names forbidden as generic type parameters -> SYN005
        (
            "p24_builtin_tp_fn.dado",
            "fn f<int>(x: int) -> int { x }\ncell c { out { r: int } run { { r: 1 } } }",
            "SYN005",
        ),
        (
            "p24_builtin_tp_type.dado",
            "type Box<str> = { v: str }\ncell c { out { r: int } run { { r: 1 } } }",
            "SYN005",
        ),
        (
            "p24_builtin_tp_enum.dado",
            "fn g<enum>(x: int) -> int { x }\ncell c { out { r: int } run { { r: 1 } } }",
            "SYN005",
        ),
    ];

    for (fname, src, want_code) in static_cases {
        let p = tmp.path().join(fname);
        std::fs::write(&p, src).unwrap();
        let (ok, val) = run_dado(&["check", &p.to_string_lossy()]);
        assert!(!ok && val["ok"] == false, "expected check failure ({}) for {}, got {}", want_code, fname, val);
        let diags = val["diagnostics"].as_array().cloned().unwrap_or_default();
        assert!(
            diags.iter().any(|d| d["code"] == want_code),
            "expected {} for {}, got {:?}",
            want_code,
            fname,
            diags
        );
    }

    // Positive controls for P1-2 (nested Id<Id<int>> + guarded BoxTree) & P2-3 (Opt<int> match v + 1) & P1-1 (outer type T shadowing)
    let pos_p = tmp.path().join("p12_p23_pos.dado");
    let pos_bin = tmp.path().join(if cfg!(windows) { "p12_p23_pos.exe" } else { "p12_p23_pos" });
    std::fs::write(
        &pos_p,
        r#"
type T = int
type Id<U> = U
type Good = Id<Id<int>>
type Maybe<U> = enum(Just(U) | Nothing)
type Opt<U> = Maybe<U>

fn unwrap_plus1(x: Opt<int>) -> int {
  match x {
    Opt.Just(v) => v + 1,
    Opt.Nothing => 0
  }
}

fn shadow_id<T>(x: T) -> T {
  let y: T = x
  y
}

cell demo {
  out { a: Good, b: int, s: str }
  run {
    let m: Opt<int> = Maybe.Just(41)
    { a: 10, b: unwrap_plus1(m), s: shadow_id("hi") }
  }
}
"#,
    )
    .unwrap();
    let pos_s = pos_p.to_string_lossy().to_string();
    let (pv_ok, pv_v) = run_dado(&["run", &pos_s]);
    assert!(pv_ok && pv_v["ok"] == true, "positive control VM failed: {}", pv_v);
    let (pb_ok, pb_v) = run_dado(&["build", &pos_s, "--native", "-o", &pos_bin.to_string_lossy()]);
    assert!(pb_ok, "positive control native build failed: {}", pb_v);
    let (pn_ok, pn_v, pn_err) = run_native_bin(&pos_bin, &[]);
    assert!(pn_ok && pn_v["ok"] == true, "positive control native run failed: {} {}", pn_v, pn_err);
    assert_eq!(pn_v["out"], pv_v["out"]);
    assert_eq!(pv_v["out"]["b"], 42);
    assert_eq!(pv_v["out"]["s"], "hi");

    // P1-3: Generic scalar specialization forbids implicit int -> float widening (VM vs Native parity!)
    let p13_p = tmp.path().join("p13_no_widen.dado");
    let p13_bin = tmp.path().join(if cfg!(windows) { "p13_no_widen.exe" } else { "p13_no_widen" });
    std::fs::write(
        &p13_p,
        r#"
fn id<T>(x: T) -> T { x }
fn pick<T>(cond: bool, a: T, b: T) -> T { if cond { a } else { b } }

cell demo {
  out { s1: str, s2: str, j1: str, big: str }
  run {
    let v1 = id<float>(42)
    let v2 = pick(cond: true, a: 1, b: 2.5)
    let v3 = id<float>(9007199254740993)
    {
      s1: str(v1),
      s2: str(v2),
      j1: data.to_json(v1)?,
      big: str(v3)
    }
  }
}
"#,
    )
    .unwrap();
    let p13_s = p13_p.to_string_lossy().to_string();
    let (vm13_ok, vm13_v) = run_dado(&["run", &p13_s]);
    assert!(vm13_ok && vm13_v["ok"] == true, "P1-3 VM failed: {}", vm13_v);
    let (b13_ok, b13_v) = run_dado(&["build", &p13_s, "--native", "-o", &p13_bin.to_string_lossy()]);
    assert!(b13_ok, "P1-3 native build failed: {}", b13_v);
    let (n13_ok, n13_v, n13_err) = run_native_bin(&p13_bin, &[]);
    assert!(n13_ok && n13_v["ok"] == true, "P1-3 native run failed: {} {}", n13_v, n13_err);
    assert_eq!(n13_v["out"], vm13_v["out"], "P1-3 VM vs Native int->float parity mismatch!");
    assert_eq!(vm13_v["out"]["s1"], "42");
    assert_eq!(vm13_v["out"]["s2"], "1");
    assert_eq!(vm13_v["out"]["j1"], "42");
    assert_eq!(vm13_v["out"]["big"], "9007199254740993");

    // P1-4: Cross-module Box<b::Inner> containing Box<a::Inner> --schema byte-exact parity!
    let p14_dir = tmp.path().join("p14_schema");
    std::fs::create_dir_all(&p14_dir).unwrap();
    std::fs::write(p14_dir.join("box.dado"), "type Box<T> = { item: T }\n").unwrap();
    std::fs::write(
        p14_dir.join("mod_a.dado"),
        "use \"./box.dado\" { Box }\ntype Inner = { a_num: int }\ntype WrapA = Box<Inner>\n",
    )
    .unwrap();
    std::fs::write(
        p14_dir.join("mod_b.dado"),
        "use \"./mod_a.dado\" { WrapA }\ntype Inner = { inner_box: WrapA }\n",
    )
    .unwrap();
    let p14_main = p14_dir.join("main.dado");
    let p14_bin = p14_dir.join(if cfg!(windows) { "p14_schema.exe" } else { "p14_schema" });
    std::fs::write(
        &p14_main,
        "use \"./box.dado\" { Box }\nuse \"./mod_b.dado\" { Inner }\ncell c { in { v: Box<Inner> } out { ok: bool } run { { ok: true } } }\n",
    )
    .unwrap();
    let p14_s = p14_main.to_string_lossy().to_string();
    let (vm14_ok, vm14_schema) = run_dado(&["run", &p14_s, "--schema"]);
    assert!(vm14_ok, "P1-4 VM --schema failed: {}", vm14_schema);
    let (b14_ok, b14_v) = run_dado(&["build", &p14_s, "--native", "-o", &p14_bin.to_string_lossy()]);
    assert!(b14_ok, "P1-4 native build failed: {}", b14_v);
    let (n14_ok, n14_schema, n14_err) = run_native_bin(&p14_bin, &["--schema"]);
    assert!(n14_ok, "P1-4 native --schema failed: {} {}", n14_schema, n14_err);
    assert_eq!(n14_schema, vm14_schema, "P1-4 VM vs Native --schema mismatch!");
    // Confirm Box<mod_a::Inner> was fully expanded (not falsely stopped as $ref Box<Inner>)!
    let inner_a_num = &vm14_schema["input"]["properties"]["v"]["properties"]["item"]["properties"]["inner_box"]["properties"]["item"]["properties"]["a_num"]["type"];
    assert_eq!(inner_a_num, "integer", "expected full expansion of Box<mod_a::Inner>, got: {}", vm14_schema);

    // P1-5: Non-regular generic recursion depth & key-length guardrail (no hang / OOM / VM005)
    let p15_p = tmp.path().join("p15_nonreg.dado");
    let p15_bin = tmp.path().join(if cfg!(windows) { "p15_nonreg.exe" } else { "p15_nonreg" });
    std::fs::write(
        &p15_p,
        r#"
type Pair<A, B> = { a: A, b: B }
type Blow<T> = enum(Done(T) | Next(Blow<Pair<T, T>>))
cell c {
  in  { x: Blow<int> }
  out { ok: bool }
  run { { ok: true } }
}
"#,
    )
    .unwrap();
    let p15_s = p15_p.to_string_lossy().to_string();
    let (b15_ok, b15_v) = run_dado(&["build", &p15_s, "--native", "-o", &p15_bin.to_string_lossy()]);
    assert!(b15_ok, "P1-5 non-regular generic build failed: {}", b15_v);
    let (vm15_ok, vm15_v) = run_dado(&["run", &p15_s, "--x", "{\"Done\":42}"]);
    assert!(vm15_ok && vm15_v["ok"] == true, "P1-5 VM run failed: {}", vm15_v);
    let (n15_ok, n15_v, n15_err) = run_native_bin(&p15_bin, &["--x", "{\"Done\":42}"]);
    assert!(n15_ok && n15_v["ok"] == true, "P1-5 native run failed: {} {}", n15_v, n15_err);
    assert_eq!(n15_v["out"], vm15_v["out"]);

    // P2-2: `dado refactor rename` rejects type rename when captured by generic type_params -> REF003
    let p22_p = tmp.path().join("p22_capture.dado");
    std::fs::write(
        &p22_p,
        r#"
type Foo = { x: int }
type Wrap<U> = { a: Foo, b: U }
fn g<V>(a: Foo, b: V) -> V { b }
cell c { in { w: Wrap<int> } out { r: int } run { { r: g(a: w.a, b: w.b) } } }
"#,
    )
    .unwrap();
    let p22_s = p22_p.to_string_lossy().to_string();
    let (rn_u_ok, rn_u_v) = run_dado(&["refactor", "rename", &p22_s, "Foo", "U"]);
    assert!(!rn_u_ok && rn_u_v["code"] == "REF003", "expected REF003 for Foo->U capture, got {}", rn_u_v);
    let (rn_v_ok, rn_v_v) = run_dado(&["refactor", "rename", &p22_s, "Foo", "V"]);
    assert!(!rn_v_ok && rn_v_v["code"] == "REF003", "expected REF003 for Foo->V capture, got {}", rn_v_v);
    let (rn_ok, rn_ok_v) = run_dado(&["refactor", "rename", &p22_s, "Foo", "Bar"]);
    assert!(rn_ok && rn_ok_v["ok"] == true, "expected Foo->Bar rename to succeed, got {}", rn_ok_v);
}

#[test]
fn test_v012_fuzz_parser_no_hang_on_stray_closers() {
    let tmp = tempfile::tempdir().unwrap();
    let root = workspace_root();

    // 1. Regression cases for parser monotonic-progress guards (must never hang on stray closers)
    let malformed_cases = [
        (
            "stray_paren_in_block.dado",
            "cell c { out { x: int } run { let x = (1 foo)\n{ x: x } } }\n",
        ),
        (
            "typed_lambda_in_block.dado",
            "fn f() -> int { let g = (x: int) => x + 1\n1 }\ncell c { out { r: int } run { { r: f() } } }\n",
        ),
        (
            "stray_bracket_list.dado",
            "cell c { out { xs: list<int> } run { let xs = [1 foo]\n{ xs: xs } } }\n",
        ),
        (
            "stray_paren_in_list.dado",
            "cell c { out { xs: list<int> } run { let xs = [1 )]\n{ xs: xs } } }\n",
        ),
        (
            "stray_brace_in_list.dado",
            "cell c { out { xs: list<int> } run { let xs = [1 }\n{ xs: xs } } }\n",
        ),
        (
            "stray_closers_in_call_args.dado",
            "fn g(a: int) -> int { a }\ncell c { out { r: int } run { let a = g(])\nlet b = g(})\n{ r: a + b } } }\n",
        ),
        (
            "stray_closers_in_wire.dado",
            "wire w { out { r: int } let x = (1 foo)\n]\n)\n{ r: 1 } }\n",
        ),
        (
            "bare_stray_closers.dado",
            ") ] ) ]\n",
        ),
    ];

    for (fname, src) in malformed_cases {
        let p = tmp.path().join(fname);
        std::fs::write(&p, src).unwrap();
        let ps = p.to_string_lossy().to_string();

        let t0 = std::time::Instant::now();
        let (chk_ok, chk_v) = run_dado(&["check", &ps]);
        assert!(
            t0.elapsed() < std::time::Duration::from_secs(5),
            "dado check hung on {}",
            fname
        );
        assert!(
            !chk_ok && chk_v["ok"] == false,
            "expected check diagnostics on {}, got {}",
            fname,
            chk_v
        );
        let diags = chk_v["diagnostics"].as_array().cloned().unwrap_or_default();
        assert!(
            !diags.is_empty(),
            "expected non-empty diagnostics on {}, got {}",
            fname,
            chk_v
        );

        let t1 = std::time::Instant::now();
        let (_map_ok, map_v) = run_dado(&["map", &ps]);
        assert!(
            t1.elapsed() < std::time::Duration::from_secs(5),
            "dado map hung on {}",
            fname
        );
        assert!(
            map_v.is_object(),
            "expected valid JSON from dado map on {}, got {}",
            fname,
            map_v
        );
    }

    // 2. Official pure-Dado packages `@fuzz` and `@gate` pass strict `dado check` with 0 diags / 0 repairs
    for rel in ["packages/fuzz/mod.dado", "packages/gate/mod.dado"] {
        let pkg = root.join(rel).to_string_lossy().to_string();
        let (ok_pkg, chk_pkg) = run_dado(&["check", &pkg]);
        assert!(ok_pkg, "{} check failed: {}", rel, chk_pkg);
        assert_eq!(chk_pkg["ok"], true, "{} not ok: {}", rel, chk_pkg);
        assert_eq!(
            chk_pkg["diagnostics"].as_array().unwrap().len(),
            0,
            "{} had diagnostics: {}",
            rel,
            chk_pkg
        );
        assert_eq!(
            chk_pkg["repairs"].as_array().unwrap().len(),
            0,
            "{} had repairs: {}",
            rel,
            chk_pkg
        );
    }

    // 3. Offline pure-fn unit tests for `packages/fuzz/rng.dado` (`ushr`, `rng_init`, `Gen<T>`)
    let rng_mod = root.join("packages/fuzz/rng.dado").to_string_lossy().to_string();
    let ushr_cases = tmp.path().join("ushr_cases.json");
    std::fs::write(
        &ushr_cases,
        serde_json::to_string(&serde_json::json!([
            {"name": "zero_shift", "args": [-1, 0], "expect": -1},
            {"name": "neg_one_shr1", "args": [-1, 1], "expect": 9223372036854775807_i64},
            {"name": "neg_one_shr63", "args": [-1, 63], "expect": 1},
            {"name": "out_of_range", "args": [-1, 64], "expect": 0},
            {"name": "pos_shift", "args": [256, 3], "expect": 32}
        ]))
        .unwrap(),
    )
    .unwrap();
    let (ok_ushr, tu) = run_dado(&[
        "test",
        &rng_mod,
        "--fn",
        "ushr",
        "--cases",
        &ushr_cases.to_string_lossy(),
    ]);
    assert!(ok_ushr, "rng.ushr unit tests failed: {}", tu);
    assert_eq!(tu["passed"], 5);
    assert_eq!(tu["failed"], 0);

    let gen_int_cases = tmp.path().join("gen_int_cases.json");
    std::fs::write(
        &gen_int_cases,
        serde_json::to_string(&serde_json::json!([
            {"name": "degenerate_range", "args": [12345, 7, 7], "expect": {"state": 13289605635609_i64, "val": 7}}
        ]))
        .unwrap(),
    )
    .unwrap();
    let (ok_gi, tgi) = run_dado(&[
        "test",
        &rng_mod,
        "--fn",
        "gen_int",
        "--cases",
        &gen_int_cases.to_string_lossy(),
    ]);
    assert!(ok_gi, "rng.gen_int unit tests failed: {}", tgi);
    assert_eq!(tgi["passed"], 1);
    assert_eq!(tgi["failed"], 0);

    let rng_init_cases = tmp.path().join("rng_init_cases.json");
    std::fs::write(
        &rng_init_cases,
        serde_json::to_string(&serde_json::json!([
            {"name": "zero_seed_safe", "args": [0], "expect": 7212923006947345239_i64},
            {"name": "fixed_seed", "args": [20261208], "expect": -2556291733212064864_i64}
        ]))
        .unwrap(),
    )
    .unwrap();
    let (ok_ri, tri) = run_dado(&[
        "test",
        &rng_mod,
        "--fn",
        "rng_init",
        "--cases",
        &rng_init_cases.to_string_lossy(),
    ]);
    assert!(ok_ri, "rng.rng_init unit tests failed: {}", tri);
    assert_eq!(tri["passed"], 2);
    assert_eq!(tri["failed"], 0);

    // 4. Offline pure-fn unit tests for `packages/gate/mod.dado`
    let gate_mod = root.join("packages/gate/mod.dado").to_string_lossy().to_string();
    let clamp_cases = tmp.path().join("clamp_cases.json");
    std::fs::write(
        &clamp_cases,
        serde_json::to_string(&serde_json::json!([
            {"name": "too_small", "args": [100], "expect": 1000},
            {"name": "in_range", "args": [60000], "expect": 60000},
            {"name": "too_large", "args": [999999], "expect": 300000}
        ]))
        .unwrap(),
    )
    .unwrap();
    let (ok_clamp, tc) = run_dado(&[
        "test",
        &gate_mod,
        "--fn",
        "clamp_exec_timeout",
        "--cases",
        &clamp_cases.to_string_lossy(),
    ]);
    assert!(ok_clamp, "gate.clamp_exec_timeout unit tests failed: {}", tc);
    assert_eq!(tc["passed"], 3);
    assert_eq!(tc["failed"], 0);

    let deps_cases = tmp.path().join("deps_cases.json");
    std::fs::write(
        &deps_cases,
        serde_json::to_string(&serde_json::json!([
            {"name": "clean", "args": [0, "", ""], "expect": {"ok": true, "detail": "Cargo.toml and Cargo.lock have no diff", "data": []}},
            {"name": "dirty", "args": [0, "Cargo.toml\n", ""], "expect": {"ok": false, "detail": "unexpected diff in Cargo.toml", "data": ["Cargo.toml"]}}
        ]))
        .unwrap(),
    )
    .unwrap();
    let (ok_deps, td) = run_dado(&[
        "test",
        &gate_mod,
        "--fn",
        "eval_cargo_deps_clean",
        "--cases",
        &deps_cases.to_string_lossy(),
    ]);
    assert!(ok_deps, "gate.eval_cargo_deps_clean unit tests failed: {}", td);
    assert_eq!(td["passed"], 2);
    assert_eq!(td["failed"], 0);
}
