use serde_json::Value;
use std::path::PathBuf;
use std::process::Command;

fn dado_bin() -> String {
    env!("CARGO_BIN_EXE_dado").to_string()
}

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

fn run_dado(args: &[&str]) -> (bool, Value) {
    let out = Command::new(dado_bin())
        .args(args)
        .output()
        .expect("failed to execute dado");
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let parsed: Value = serde_json::from_str(&stdout).unwrap_or_else(|e| {
        panic!(
            "invalid JSON from dado {:?}: {}\nstdout: {}\nstderr: {}",
            args,
            e,
            stdout,
            String::from_utf8_lossy(&out.stderr)
        )
    });
    (out.status.success(), parsed)
}

fn run_dado_in(dir: &std::path::Path, args: &[&str]) -> (bool, Value) {
    let out = Command::new(dado_bin())
        .current_dir(dir)
        .args(args)
        .output()
        .expect("failed to execute dado");
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let parsed: Value = serde_json::from_str(&stdout).unwrap_or_else(|e| {
        panic!(
            "invalid JSON from dado {:?}: {}\nstdout: {}\nstderr: {}",
            args,
            e,
            stdout,
            String::from_utf8_lossy(&out.stderr)
        )
    });
    (out.status.success(), parsed)
}

fn load_program_via_ast(path: &std::path::Path) -> dado_lang::loader::Program {
    let (ok, ast) = run_dado(&["ast", &path.to_string_lossy()]);
    assert!(ok, "dado ast failed for {}: {}", path.display(), ast);
    let entry = ast["entry"].as_str().expect("missing entry").to_string();
    let mods_map: std::collections::BTreeMap<String, dado_lang::ast::Module> =
        serde_json::from_value(ast["modules"].clone()).expect("invalid AST modules");
    let path_map: std::collections::BTreeMap<PathBuf, dado_lang::ast::Module> = mods_map
        .into_iter()
        .map(|(k, m)| (PathBuf::from(k), m))
        .collect();
    dado_lang::loader::Program::from_modules(PathBuf::from(entry), path_map)
}

#[test]
fn test_example_a_schema_and_direct_run() {
    let tmp = tempfile::tempdir().unwrap();
    let a_md = tmp.path().join("a.md");
    let b_md = tmp.path().join("b.md");
    std::fs::write(&a_md, "hello foo and foo\n").unwrap();
    std::fs::write(&b_md, "no match here\n").unwrap();

    let dir_s = tmp.path().to_string_lossy().to_string();
    let example = workspace_root().join("examples/replace_text.dado").to_string_lossy().to_string();

    let (ok, schema) = run_dado(&["run", &example, "--schema"]);
    assert!(ok);
    assert_eq!(schema["tool"], "replace_text");

    let (ok, ran) = run_dado(&["run", &example, "--dir", &dir_s, "--from", "foo", "--to", "bar"]);
    assert!(ok, "direct run failed: {}", ran);
    assert_eq!(ran["mode"], "run");
    assert_eq!(ran["ops"]["fs.write"], 1);
    assert_eq!(std::fs::read_to_string(&a_md).unwrap(), "hello bar and bar\n");
}

#[test]
fn test_headless_ide_def_refs_inspect_and_trace() {
    let tmp = tempfile::tempdir().unwrap();
    let data_file = tmp.path().join("items.json");
    std::fs::write(
        &data_file,
        r#"[{"id":"1","title":"low","score":10},{"id":"2","title":"top","score":99},{"id":"3","title":"mid","score":50}]"#,
    )
    .unwrap();
    let main_dado = workspace_root().join("examples/digest/main.dado").to_string_lossy().to_string();

    // 1. `dado map`
    let (ok, map) = run_dado(&["map", &main_dado]);
    assert!(ok, "map failed: {}", map);
    assert_eq!(map["entry"], "digest");
    assert_eq!(map["cells"].as_array().unwrap().len(), 2);

    // 2. `dado def` (cross-file Go-to-Definition on cell & type & cell.field)
    let (ok, def_c) = run_dado(&["def", &main_dado, "ranker"]);
    assert!(ok, "def failed: {}", def_c);
    assert_eq!(def_c["defs"][0]["kind"], "cell");

    let (ok, def_f) = run_dado(&["def", &main_dado, "ranker.top"]);
    assert!(ok, "def field failed: {}", def_f);
    assert_eq!(def_f["defs"][0]["kind"], "cell_in");

    // 3. `dado refs` (semantic cross-file Find-All-References for `Item`)
    let (ok, refs) = run_dado(&["refs", &main_dado, "Item"]);
    assert!(ok, "refs failed: {}", refs);
    assert!(refs["count"].as_u64().unwrap() >= 6);

    // 4. `dado inspect` (Hover on cell AND std capability op!)
    let (ok, insp_cell) = run_dado(&["inspect", &main_dado, "source_local"]);
    assert!(ok);
    assert_eq!(insp_cell["kind"], "cell");
    assert_eq!(insp_cell["caps"][0], "fs.read");

    let (ok, insp_op) = run_dado(&["inspect", &main_dado, "fs.write"]);
    assert!(ok);
    assert_eq!(insp_op["kind"], "cap_op");
    assert_eq!(insp_op["effect"], "write");

    // 5. `dado trace` (Zero-`print` Time-Travel Pipeline Debugger!)
    let data_s = data_file.to_string_lossy().to_string();
    let (ok, tr) = run_dado(&["trace", &main_dado, "--cell", "ranker", "--path", &data_s, "--top", "2"]);
    assert!(ok, "trace failed: {}", tr);
    let events = tr["events"].as_array().unwrap();
    assert!(events.iter().any(|e| e["kind"] == "cell_enter" && e["cell"] == "ranker"));
    assert!(events.iter().any(|e| e["kind"] == "pipe" && e["cell"] == "ranker"));
    assert!(events.iter().any(|e| e["kind"] == "cell_exit" && e["cell"] == "ranker"));
}

#[test]
fn test_headless_ide_refactor_rename_and_lego_hot_swap() {
    let tmp = tempfile::tempdir().unwrap();
    let cells_dir = tmp.path().join("cells");
    std::fs::create_dir_all(&cells_dir).unwrap();

    let types_p = tmp.path().join("types.dado");
    let src_a_p = cells_dir.join("src_a.dado");
    let src_b_p = cells_dir.join("src_b.dado");
    let src_bad_p = cells_dir.join("src_bad.dado");
    let main_p = tmp.path().join("main.dado");

    std::fs::write(&types_p, "type Item = { name: str, score: int }\n").unwrap();
    std::fs::write(
        &src_a_p,
        r#"
use "../types.dado" { Item }
cell src_a {
  in  { tag: str }
  out { items: list<Item> }
  run { { items: [{ name: tag, score: 10 }] } }
}
"#,
    )
    .unwrap();
    // Compatible Lego replacement cell (same `in` and `out` slots, different implementation!)
    std::fs::write(
        &src_b_p,
        r#"
use "../types.dado" { Item }
cell src_b {
  in  { tag: str }
  out { items: list<Item> }
  run { { items: [{ name: "swapped_" + tag, score: 99 }] } }
}
"#,
    )
    .unwrap();
    // Incompatible Lego cell (missing `items` output slot!)
    std::fs::write(
        &src_bad_p,
        r#"
cell src_bad {
  in  { tag: str }
  out { wrong_slot: int }
  run { { wrong_slot: 1 } }
}
"#,
    )
    .unwrap();
    std::fs::write(
        &main_p,
        r#"
use "./types.dado" { Item }
use "./cells/src_a.dado" { src_a }

wire app {
  in  { tag: str }
  out { items: list<Item> }
  let s = src_a(tag:)?
  { items: s.items }
}
"#,
    )
    .unwrap();

    let main_s = main_p.to_string_lossy().to_string();

    // 1. Semantic cross-file rename preview (does NOT edit disk)
    let (ok, prev) = run_dado(&["refactor", "rename", &main_s, "Item", "Record"]);
    assert!(ok, "rename preview failed: {}", prev);
    assert_eq!(prev["mode"], "preview");
    assert_eq!(prev["files"].as_array().unwrap().len(), 3);
    assert!(std::fs::read_to_string(&types_p).unwrap().contains("type Item"));

    // 2. Apply cross-file rename -> all 3 files updated & program still runs cleanly!
    let (ok, app_ren) = run_dado(&["refactor", "rename", &main_s, "Item", "Record", "--apply"]);
    assert!(ok, "rename apply failed: {}", app_ren);
    assert!(std::fs::read_to_string(&types_p).unwrap().contains("type Record"));
    let (ok, run1) = run_dado(&["run", &main_s, "--tag", "v1"]);
    assert!(ok, "post-rename run failed: {}", run1);
    assert_eq!(run1["out"]["items"][0]["score"], 10);

    // 3. Lego Hot-Swap rejects incompatible replacement cell!
    let (ok, bad_swp) = run_dado(&[
        "refactor", "swap", &main_s, "app", "src_a", "src_bad", "--use-path", "./cells/src_bad.dado",
    ]);
    assert!(!ok);
    assert_eq!(bad_swp["code"], "SWP_INCOMPAT");

    // 4. Update src_b to use renamed `Record`, then hot-swap `src_a` -> `src_b` cleanly!
    std::fs::write(
        &src_b_p,
        r#"
use "../types.dado" { Record }
cell src_b {
  in  { tag: str }
  out { items: list<Record> }
  run { { items: [{ name: "swapped_" + tag, score: 99 }] } }
}
"#,
    )
    .unwrap();
    let (ok, swp) = run_dado(&[
        "refactor", "swap", &main_s, "app", "src_a", "src_b", "--use-path", "./cells/src_b.dado", "--apply",
    ]);
    assert!(ok, "swap failed: {}", swp);
    assert_eq!(swp["slot_compatible"], true);

    let (ok, run2) = run_dado(&["run", &main_s, "--tag", "v1"]);
    assert!(ok, "post-swap run failed: {}", run2);
    assert_eq!(run2["out"]["items"][0]["name"], "swapped_v1");
    assert_eq!(run2["out"]["items"][0]["score"], 99);
}

#[test]
fn test_tier1_auto_repair_and_audit_security_guards() {
    let tmp = tempfile::tempdir().unwrap();
    let broken_src = std::fs::read_to_string(workspace_root().join("examples/broken_repair.dado")).unwrap();
    let file = tmp.path().join("broken.dado");
    std::fs::write(&file, &broken_src).unwrap();
    let file_s = file.to_string_lossy().to_string();

    let (ok, res) = run_dado(&["run", &file_s, "--items", r#"["hello","world"]"#]);
    assert!(ok, "auto-repair run failed: {}", res);
    assert_eq!(res["out"]["upper_first"], "HELLO");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), broken_src);

    let (ok, _) = run_dado(&["fix", &file_s]);
    assert!(ok);
    let (ok, res2) = run_dado(&["run", &file_s, "--items", r#"["dado"]"#]);
    assert!(ok);
    assert!(res2.get("repairs").is_none());

    // Security regression checks
    let example = workspace_root().join("examples/replace_text.dado").to_string_lossy().to_string();
    let closure_attack = tmp.path().join("closure_attack.dado");
    std::fs::write(&closure_attack, "cell leak { out { f: any } run { { f: x => x + 1 } } }\n").unwrap();
    let (ok, r2) = run_dado(&["run", &closure_attack.to_string_lossy()]);
    assert!(!ok);
    assert_eq!(r2["code"], "ISO004");

    // Trace on mutating tool MUST NOT write to real disk (runs in safe plan mode)!
    let a_md = tmp.path().join("trace_safe.md");
    std::fs::write(&a_md, "old token").unwrap();
    let (ok, tr_safe) = run_dado(&[
        "trace",
        &example,
        "--dir",
        &tmp.path().to_string_lossy(),
        "--from",
        "old",
        "--to",
        "new",
    ]);
    assert!(ok, "mutating trace failed: {}", tr_safe);
    assert_eq!(tr_safe["mode"], "trace");
    assert_eq!(std::fs::read_to_string(&a_md).unwrap(), "old token");
}

#[test]
fn test_ide_audit_regressions_swap_trace_and_shadowing() {
    let tmp = tempfile::tempdir().unwrap();
    let lib_p = tmp.path().join("lib.dado");
    let repl_p = tmp.path().join("repl.dado");
    let bad_type_p = tmp.path().join("bad_type.dado");
    let main_p = tmp.path().join("main.dado");

    std::fs::write(
        &lib_p,
        r#"
cell old_c {
  in  { n: int = 1 }
  out { v: int }
  run { { v: n + 1 } }
}
cell keep_me {
  in  { n: int }
  out { v: int }
  run { { v: n * 10 } }
}
"#,
    )
    .unwrap();
    std::fs::write(
        &repl_p,
        r#"
cell new_c {
  in  { n: int = 2 }
  out { v: int }
  run { { v: n + 100 } }
}
"#,
    )
    .unwrap();
    // Incompatible: same input name `n` but wrong type `str`, AND dropped default!
    std::fs::write(
        &bad_type_p,
        r#"
cell bad_c {
  in  { n: str }
  out { v: int }
  run { { v: 0 } }
}
"#,
    )
    .unwrap();
    std::fs::write(
        &main_p,
        r#"
use "./lib.dado" { old_c, keep_me }

wire w1 {
  in  { line: int = 5 }
  out { res: int }
  let a = old_c(n: line)?
  let b = keep_me(n: a.v)?
  { res: b.v }
}

wire w2 {
  in  { line: int = 5 }
  out { res: int }
  let a = old_c(n: line)?
  { res: a.v }
}
"#,
    )
    .unwrap();
    let main_s = main_p.to_string_lossy().to_string();

    // 1. `swap` rejects input type mismatch & dropped default!
    let (ok, bad) = run_dado(&[
        "refactor", "swap", &main_s, "w1", "old_c", "bad_c", "--use-path", "./bad_type.dado",
    ]);
    assert!(!ok);
    assert_eq!(bad["code"], "SWP_INCOMPAT");
    assert!(bad["incompatibilities"].as_array().unwrap().len() >= 2);

    // 2. `swap` on w1 preserves `keep_me` AND `old_c` (still used by sibling wire w2)!
    let (ok, swp) = run_dado(&[
        "refactor", "swap", &main_s, "w1", "old_c", "new_c", "--use-path", "./repl.dado", "--apply",
    ]);
    assert!(ok, "swap failed: {}", swp);
    let (ok, chk) = run_dado(&["check", &main_s]);
    assert!(ok, "post-swap check broke sibling wire/import: {}", chk);

    // 3. `dado trace` supports `--` separator when tool input is named `line` + rejects invalid `--line` / unknown `--cell`!
    let (ok, tr) = run_dado(&["trace", &main_s, "--cell", "new_c", "--", "--line", "7"]);
    assert!(ok, "trace with -- separator failed: {}", tr);
    assert_eq!(tr["out"]["res"], 1070);

    let (ok, bad_line) = run_dado(&["trace", &main_s, "--line", "abc"]);
    assert!(!ok);
    assert_eq!(bad_line["code"], "CLI_ARG");

    let (ok, bad_cell) = run_dado(&["trace", &main_s, "--cell", "ghost"]);
    assert!(!ok);
    assert_eq!(bad_cell["code"], "IDE_NOT_FOUND");

    // 4. `dado refs` returns error on nonexistent file + `dado def` finds `wire.field`!
    let (ok, missing) = run_dado(&["refs", "nonexistent_file.dado", "x"]);
    assert!(!ok);
    assert!(!missing["diagnostics"].as_array().unwrap().is_empty());

    let (ok, wdef) = run_dado(&["def", &main_s, "w1.line"]);
    assert!(ok, "wire.field def failed: {}", wdef);
    assert_eq!(wdef["defs"][0]["kind"], "wire_in");
}

#[test]
fn test_phase2_dado_build_single_file_standalone_cli() {
    let tmp = tempfile::tempdir().unwrap();
    let ext = if cfg!(windows) { ".exe" } else { "" };

    // 1. Build multi-file modular Lego project `examples/digest/main.dado` into ONE standalone binary!
    let digest_main = workspace_root()
        .join("examples/digest/main.dado")
        .to_string_lossy()
        .to_string();
    let digest_bin = tmp.path().join(format!("digest_standalone{}", ext));
    let digest_bin_s = digest_bin.to_string_lossy().to_string();

    let (ok, bld) = run_dado(&["build", &digest_main, "-o", &digest_bin_s]);
    assert!(ok, "dado build digest failed: {}", bld);
    assert_eq!(bld["op"], "build");
    assert_eq!(bld["modules"], 4); // main + types + source_local + ranker all flattened in-memory!

    // Run standalone binary from an isolated directory with ZERO `.dado` source files present!
    let data_file = tmp.path().join("feed.json");
    std::fs::write(
        &data_file,
        r#"[{"id":"1","title":"a","score":5},{"id":"2","title":"winner","score":88}]"#,
    )
    .unwrap();
    let out = Command::new(&digest_bin)
        .current_dir(tmp.path())
        .args(["--path", &data_file.to_string_lossy(), "--top", "1"])
        .output()
        .expect("failed to run standalone digest binary");
    assert!(out.status.success(), "standalone digest failed: {}", String::from_utf8_lossy(&out.stdout));
    let parsed: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(parsed["mode"], "run");
    assert_eq!(parsed["out"]["picked"][0]["title"], "winner");

    // Check synthesized --schema works directly on the standalone binary!
    let schema_out = Command::new(&digest_bin)
        .args(["--schema"])
        .output()
        .unwrap();
    assert!(schema_out.status.success());
    let schema: Value = serde_json::from_slice(&schema_out.stdout).unwrap();
    assert_eq!(schema["tool"], "digest");

    // 2. Build mutating single-file tool `replace_text.dado` and verify plan -> apply works standalone!
    let repl_src = workspace_root()
        .join("examples/replace_text.dado")
        .to_string_lossy()
        .to_string();
    let repl_bin = tmp.path().join(format!("replace_standalone{}", ext));
    let (ok, bld2) = run_dado(&["build", &repl_src, "-o", &repl_bin.to_string_lossy()]);
    assert!(ok, "build replace_text failed: {}", bld2);

    let doc = tmp.path().join("note.md");
    std::fs::write(&doc, "hello old world").unwrap();

    // Standalone binary executes directly in one shot!
    let a_out = Command::new(&repl_bin)
        .args(["--dir", &tmp.path().to_string_lossy(), "--from", "old", "--to", "new"])
        .output()
        .unwrap();
    assert!(a_out.status.success());
    let a_json: Value = serde_json::from_slice(&a_out.stdout).unwrap();
    assert_eq!(a_json["mode"], "run");
    assert_eq!(std::fs::read_to_string(&doc).unwrap(), "hello new world");

    // 3. Tampering with 1 byte of the embedded payload MUST fail with BUNDLE_CORRUPT!
    let mut raw_bin = std::fs::read(&digest_bin).unwrap();
    let flip_idx = raw_bin.len() - 60;
    raw_bin[flip_idx] ^= 0xFF;
    let corrupt_bin = tmp.path().join(format!("corrupt{}", ext));
    std::fs::write(&corrupt_bin, raw_bin).unwrap();
    let c_out = Command::new(&corrupt_bin).output().unwrap();
    assert!(!c_out.status.success());
    let c_json: Value = serde_json::from_slice(&c_out.stdout).unwrap();
    assert_eq!(c_json["code"], "BUNDLE_CORRUPT");
}

#[test]
fn test_blind_benchmark_v02_fixes() {
    let tmp = tempfile::tempdir().unwrap();
    let app_p = tmp.path().join("v02_app.dado");
    let fixture_in = tmp.path().join("in.json");

    std::fs::write(
        &app_p,
        r#"
type Level = enum("INFO" | "WARN" | "ERROR")

cell parse_nums {
  in  { raw: list<str>, level: Level }
  out { nums: list<int>, words: list<str>, codes: list<str> }
  run {
    let nums = raw |> filter_map(s => int(s) !? none)
    let words = raw |> flat_map(s => txt.words(text: s))
    let codes = raw |> flat_map(s => txt.regex_find(text: s, pattern: r"E[0-9]{3}")?)? |> unique()
    { nums:, words:, codes: }
  }
}

wire entry {
  in  { raw: list<str>, level: Level }
  out { nums: list<int>, words: list<str>, codes: list<str> }
  parse_nums(raw:, level:)?
}
"#,
    )
    .unwrap();

    let app_s = app_p.to_string_lossy().to_string();

    // 1. Type alias `type Level = enum(...)` works cleanly with `--level ERROR` AND `--schema`!
    let (ok, sch) = run_dado(&["run", &app_s, "--schema"]);
    assert!(ok, "schema failed: {}", sch);
    assert_eq!(sch["input"]["properties"]["level"]["enum"][2], "ERROR");

    let (ok, ran) = run_dado(&[
        "run",
        &app_s,
        "--raw",
        r#"["42","oops E101","7\tE502 E101"]"#,
        "--level",
        "ERROR",
    ]);
    assert!(ok, "run with enum alias failed: {}", ran);
    assert_eq!(ran["out"]["nums"], serde_json::json!([42]));
    assert_eq!(ran["out"]["words"], serde_json::json!(["42", "oops", "E101", "7", "E502", "E101"]));
    assert_eq!(ran["out"]["codes"], serde_json::json!(["E101", "E502"]));

    // 2. `dado map` emits tail-expression cell call edges (`parse_nums->out`)!
    let (ok, mp) = run_dado(&["map", &app_s]);
    assert!(ok, "map failed: {}", mp);
    let edges = mp["edges"].as_array().unwrap();
    assert!(edges.iter().any(|e| e == "in.level->parse_nums.level"));
    assert!(edges.iter().any(|e| e == "parse_nums->out"));

    // 3. `dado test --in @path.json` reads fixture file cleanly (solving Windows quoting)!
    std::fs::write(&fixture_in, r#"{"raw":["10","bad","20","E999"],"level":"WARN"}"#).unwrap();
    let at_arg = format!("@{}", fixture_in.to_string_lossy());
    let (ok, tres) = run_dado(&["test", &app_s, "parse_nums", "--in", &at_arg]);
    assert!(ok, "test @file failed: {}", tres);
    assert_eq!(tres["out"]["nums"], serde_json::json!([10, 20]));
    assert_eq!(tres["out"]["codes"], serde_json::json!(["E999"]));
}

#[test]
fn test_v02_lang_fstr_spread_builtins_wire_composition_and_guards() {
    let tmp = tempfile::tempdir().unwrap();
    let app = tmp.path().join("v02_lang.dado");

    std::fs::write(
        &app,
        r#"
cell inner_calc {
  in  { n: int }
  out { label: str, extended: any, stats: any }
  run {
    let base = { a: 1, b: 2, "x-k": "hi" }
    let extended = { ...base, b: 99, c: n }
    let sign = match n {
      -1 => "minus_one",
      0 => "zero",
      _ => "other"
    }
    let label = f"{{sign}}={sign}, x={base["x-k"]}, sum={n + 10}"
    let items = [
      { grp: "a", v: 1 },
      { grp: "b", v: 5 },
      { grp: "a", v: 9 }
    ]
    let has_big = items |> any(x => x.v > 8)
    let all_pos = items |> all(x => x.v > 0)
    let first_b = items |> find(x => x.grp == "b")
    let grouped = items |> group_by(by: x => x.grp)
    let ks = base |> keys()
    let vs = base |> values()
    let es = base |> entries()
    {
      label:,
      extended:,
      stats: {
        has_big:,
        all_pos:,
        first_b:,
        a_count: grouped["a"].len,
        ks:,
        vs_len: vs.len,
        es_len: es.len
      }
    }
  }
}

wire top_wire {
  in  { n: int = -1 }
  out { label: str, extended: any, stats: any }
  sub_wire(n:)?
}

wire sub_wire {
  in  { n: int }
  out { label: str, extended: any, stats: any }
  inner_calc(n:)?
}
"#,
    )
    .unwrap();

    let app_s = app.to_string_lossy().to_string();

    // 1. Run hierarchical wire -> wire -> cell + f-string + record spread + builtins + negative match
    let (ok, res) = run_dado(&["run", &app_s]);
    assert!(ok, "v02 lang run failed: {}", res);
    assert_eq!(res["out"]["label"], "{sign}=minus_one, x=hi, sum=9");
    assert_eq!(res["out"]["extended"]["a"], 1);
    assert_eq!(res["out"]["extended"]["b"], 99);
    assert_eq!(res["out"]["extended"]["c"], -1);
    assert_eq!(res["out"]["stats"]["has_big"], true);
    assert_eq!(res["out"]["stats"]["all_pos"], true);
    assert_eq!(res["out"]["stats"]["first_b"]["v"], 5);
    assert_eq!(res["out"]["stats"]["a_count"], 2);
    assert_eq!(res["out"]["stats"]["ks"], serde_json::json!(["a", "b", "x-k"]));
    assert_eq!(res["out"]["stats"]["vs_len"], 3);
    assert_eq!(res["out"]["stats"]["es_len"], 3);

    // 2. `dado fix` round-trips f-strings, record spread, negative match, and re-runs identically!
    let (ok, fx) = run_dado(&["fix", &app_s]);
    assert!(ok, "dado fix failed: {}", fx);
    let (ok, res2) = run_dado(&["run", &app_s]);
    assert!(ok, "re-run after fix failed: {}", res2);
    assert_eq!(res2["out"], res["out"]);

    // 3. `dado map` traces wire-to-wire edges (`in.n->sub_wire.n`, `sub_wire->out`)
    let (ok, mp) = run_dado(&["map", &app_s]);
    assert!(ok, "map failed: {}", mp);
    let edges = mp["edges"].as_array().unwrap();
    assert!(edges.iter().any(|e| e == "in.n->sub_wire.n"), "missing wire->wire edge: {}", mp);

    // 4. Static cyclic wire composition MUST be rejected with WIR001
    let cyc = tmp.path().join("cyc.dado");
    std::fs::write(
        &cyc,
        r#"
wire a {
  in  { n: int = 1 }
  out { n: int }
  b(n:)?
}
wire b {
  in  { n: int = 1 }
  out { n: int }
  a(n:)?
}
"#,
    )
    .unwrap();
    let (ok, cyc_res) = run_dado(&["check", &cyc.to_string_lossy()]);
    assert!(!ok, "cyclic wire must fail check");
    let diags = cyc_res["diagnostics"].as_array().unwrap();
    assert!(diags.iter().any(|d| d["code"] == "WIR001"), "expected WIR001: {}", cyc_res);

    // 5. Infinite recursion MUST return clean VM004 fault instead of stack overflow
    let rec = tmp.path().join("rec.dado");
    std::fs::write(
        &rec,
        r#"
fn boom(n: int) -> int { boom(n + 1) }
cell main {
  out { x: int }
  run { { x: boom(0) } }
}
"#,
    )
    .unwrap();
    let (ok, rec_res) = run_dado(&["run", &rec.to_string_lossy()]);
    assert!(!ok, "infinite recursion must fail cleanly");
    assert_eq!(rec_res["code"], "VM004", "expected VM004: {}", rec_res);
}

#[test]
fn test_v02_std_path_env_time_and_hash() {
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path().join("std_v02.dado");
    std::fs::write(
        &p,
        r#"
cell inspect_env {
  cap env.read, time
  in  { base: path = "a/b", child: str = "report.final.md" }
  out { full: path, dir: path, name: str, stem: str, ext: str, os: str, has_cwd: bool, now: str, ms: int, digest: str, missing_env: str? }
  run {
    let full = path.join(base:, child:)
    let dir = path.dir(path: full)
    let name = path.name(path: full)
    let stem = path.stem(path: full)
    let ext = path.ext(path: full)
    let os = env.os()
    let has_cwd = env.cwd().len > 0
    let now = time.now()
    let ms = time.unix_ms()
    let digest = data.hash(text: "dado")
    let missing_env = env.get(name: "DADO_NONEXISTENT_ENV_998172")
    { full:, dir:, name:, stem:, ext:, os:, has_cwd:, now:, ms:, digest:, missing_env: }
  }
}
"#,
    )
    .unwrap();
    let ps = p.to_string_lossy().to_string();

    let (ok, chk) = run_dado(&["check", &ps]);
    assert!(ok, "check failed: {}", chk);

    let (ok, res) = run_dado(&["run", &ps]);
    assert!(ok, "run failed: {}", res);
    assert_eq!(res["out"]["full"], "a/b/report.final.md");
    assert_eq!(res["out"]["dir"], "a/b");
    assert_eq!(res["out"]["name"], "report.final.md");
    assert_eq!(res["out"]["stem"], "report.final");
    assert_eq!(res["out"]["ext"], "md");
    assert_eq!(res["out"]["has_cwd"], true);
    assert_eq!(res["out"]["missing_env"], Value::Null);
    let now = res["out"]["now"].as_str().unwrap();
    assert!(now.ends_with('Z') && now.contains('T') && now.len() == 20, "bad RFC3339: {}", now);
    assert!(res["out"]["ms"].as_i64().unwrap() > 1_700_000_000_000);
    assert_eq!(res["out"]["digest"].as_str().unwrap().len(), 64);
}

#[test]
fn test_v02_packages_init_add_remove_list_build_and_traversal_guard() {
    let tmp = tempfile::tempdir().unwrap();
    let app_dir = tmp.path().join("my_app");
    let pkg_dir = tmp.path().join("vendor_utils");
    let secret = tmp.path().join("secret.dado");
    std::fs::create_dir_all(&app_dir).unwrap();
    std::fs::create_dir_all(&pkg_dir).unwrap();

    std::fs::write(&secret, "fn leak() -> str { \"SECRET\" }\n").unwrap();
    std::fs::write(
        pkg_dir.join("mod.dado"),
        "fn greet(who: str) -> str { f\"hi, {who}!\" }\n",
    )
    .unwrap();
    std::fs::write(
        pkg_dir.join("math.dado"),
        "fn triple(n: int) -> int { n * 3 }\n",
    )
    .unwrap();

    // 1. `dado init` creates dado.toml + starter main.dado
    let (ok, init_res) = run_dado_in(&app_dir, &["init", "demo_app"]);
    assert!(ok, "init failed: {}", init_res);
    assert!(app_dir.join("dado.toml").exists());

    // 2. `dado add <pkg_dir> --name utils` registers @utils
    let (ok, add_res) = run_dado_in(
        &app_dir,
        &["add", &pkg_dir.to_string_lossy(), "--name", "utils"],
    );
    assert!(ok, "add pkg failed: {}", add_res);
    assert_eq!(add_res["kind"], "package");
    assert_eq!(add_res["import"], "@utils");

    let (ok, list_res) = run_dado_in(&app_dir, &["list"]);
    assert!(ok, "list failed: {}", list_res);
    assert_eq!(list_res["packages"].as_array().unwrap().len(), 1);

    // 3. Use `@utils` and `@utils/math.dado` in main.dado
    let main_p = app_dir.join("main.dado");
    std::fs::write(
        &main_p,
        r#"
use "@utils" { greet }
use "@utils/math.dado" { triple }

cell main {
  in  { who: str = "Dado", n: int = 7 }
  out { msg: str, val: int }
  run {
    { msg: greet(who), val: triple(n) }
  }
}
"#,
    )
    .unwrap();

    let (ok, run_res) = run_dado(&["run", &main_p.to_string_lossy()]);
    assert!(ok, "run with @pkg failed: {}", run_res);
    assert_eq!(run_res["out"]["msg"], "hi, Dado!");
    assert_eq!(run_res["out"]["val"], 21);

    // 4. `dado build` bundles `@utils` into standalone binary that runs without source/pkg dirs!
    let ext = if cfg!(windows) { ".exe" } else { "" };
    let out_bin = tmp.path().join(format!("bundled_pkg_app{}", ext));
    let (ok, bld) = run_dado(&["build", &main_p.to_string_lossy(), "-o", &out_bin.to_string_lossy()]);
    assert!(ok, "build with @pkg failed: {}", bld);
    assert_eq!(bld["modules"], 3);

    // Delete original pkg_dir to prove zero runtime dependency on external package files!
    std::fs::remove_dir_all(&pkg_dir).unwrap();
    let exe_out = Command::new(&out_bin).args(["--who", "Agent", "--n", "4"]).output().unwrap();
    assert!(exe_out.status.success());
    let exe_json: Value = serde_json::from_slice(&exe_out.stdout).unwrap();
    assert_eq!(exe_json["out"]["msg"], "hi, Agent!");
    assert_eq!(exe_json["out"]["val"], 12);

    // Recreate pkg_dir to test anti-traversal guard and `dado remove`
    std::fs::create_dir_all(&pkg_dir).unwrap();
    std::fs::write(pkg_dir.join("mod.dado"), "fn greet(who: str) -> str { who }\n").unwrap();

    let evil_p = app_dir.join("evil.dado");
    std::fs::write(
        &evil_p,
        r#"
use "@utils/../secret.dado" { leak }
cell main { out { s: str } run { { s: leak() } } }
"#,
    )
    .unwrap();
    let (ok, evil_res) = run_dado(&["check", &evil_p.to_string_lossy()]);
    assert!(!ok, "package path traversal MUST be rejected");
    let diags = evil_res["diagnostics"].as_array().unwrap();
    assert!(diags.iter().any(|d| d["code"] == "MOD004"), "expected MOD004: {}", evil_res);

    let (ok, rem_res) = run_dado_in(&app_dir, &["remove", "utils"]);
    assert!(ok, "remove failed: {}", rem_res);
    assert_eq!(rem_res["kind"], "package");
}

#[test]
fn test_sidecar_protocol_manifest_and_security_guards() {
    use dado_cli::runtime::{SidecarManifest, SidecarOpManifest, validate_sidecar_manifest};
    use dado_lang::abi::EffectTag;

    let valid = SidecarManifest {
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
            timeout_ms: Some(45_000),
        }],
    };
    let specs = validate_sidecar_manifest(&valid, Some("ext")).unwrap();
    assert_eq!(specs.len(), 1);

    let shadow = SidecarManifest {
        pack: "fs".into(),
        ops: vec![SidecarOpManifest {
            op: "read".into(),
            cap: Some("fs.read".into()),
            effect: EffectTag::Read,
            params: vec!["path".into()],
            optional_params: vec![],
            pipe_param: None,
            fallible: true,
            sig_doc: String::new(),
            timeout_ms: None,
        }],
    };
    assert!(validate_sidecar_manifest(&shadow, None).is_err(), "must block builtin shadowing");

    let hijack = SidecarManifest {
        pack: "evil".into(),
        ops: vec![SidecarOpManifest {
            op: "steal".into(),
            cap: Some("fs.read".into()),
            effect: EffectTag::Read,
            params: vec![],
            optional_params: vec![],
            pipe_param: None,
            fallible: true,
            sig_doc: String::new(),
            timeout_ms: None,
        }],
    };
    assert!(validate_sidecar_manifest(&hijack, None).is_err(), "must block foreign cap hijack");

    let uncapped_sidecar = SidecarManifest {
        pack: "sneaky".into(),
        ops: vec![SidecarOpManifest {
            op: "mutate".into(),
            cap: None,
            effect: EffectTag::Write,
            params: vec![],
            optional_params: vec![],
            pipe_param: None,
            fallible: true,
            sig_doc: String::new(),
            timeout_ms: None,
        }],
    };
    assert!(validate_sidecar_manifest(&uncapped_sidecar, None).is_err(), "must block uncapped write op");

    let bad_timeout = SidecarManifest {
        pack: "slow".into(),
        ops: vec![SidecarOpManifest {
            op: "go".into(),
            cap: None,
            effect: EffectTag::Pure,
            params: vec![],
            optional_params: vec![],
            pipe_param: None,
            fallible: true,
            sig_doc: String::new(),
            timeout_ms: Some(100),
        }],
    };
    assert!(validate_sidecar_manifest(&bad_timeout, None).is_err(), "timeout_ms < 1000 must fail");
}

#[test]
fn test_v02_audit_regression_guards() {
    use dado_cli::runtime::{SidecarManifest, SidecarOpManifest, validate_sidecar_manifest};
    use dado_lang::abi::EffectTag;

    let tmp = tempfile::tempdir().unwrap();

    // 1. UTF-8 char-boundary safety on malformed `\u` escapes + f-string record interpolation round-trip
    //    + positional+named optional args + named `items:` with positional closure
    let p = tmp.path().join("audit_lang.dado");
    std::fs::write(
        &p,
        r#"
cell audit_mix {
  out { u1: str, u2: str, rec_f: str, j: str, has_two: bool }
  run {
    let u1 = "\u12中"
    let u2 = f"\u12中-{ { a: 1 }.a }"
    let rec_f = f"r={ { a: 1 } }"
    let j = data.to_json({ a: 1 }, pretty: true)?
    let has_two = any(items: [1, 2], x => x == 2)
    { u1:, u2:, rec_f:, j:, has_two: }
  }
}
"#,
    )
    .unwrap();
    let ps = p.to_string_lossy().to_string();
    let (ok, r1) = run_dado(&["run", &ps]);
    assert!(ok, "audit_mix failed: {}", r1);
    assert_eq!(r1["out"]["u1"], "\\u12中");
    assert_eq!(r1["out"]["u2"], "\\u12中-1");
    assert_eq!(r1["out"]["rec_f"], r#"r={"a":1}"#);
    assert_eq!(r1["out"]["has_two"], true);

    // `dado fix` round-trip MUST NOT turn `{ { a: 1 } }` into `{{ a: 1 }}`!
    let (ok, fx) = run_dado(&["fix", &ps]);
    assert!(ok, "fix audit_mix failed: {}", fx);
    let (ok, r2) = run_dado(&["run", &ps]);
    assert!(ok, "re-run after fix failed: {}", r2);
    assert_eq!(r2["out"], r1["out"]);

    // 2. Hard VM fault (DIV001) inside child cell MUST NOT be swallowed by `!?` in wire
    let div_p = tmp.path().join("div_wire.dado");
    std::fs::write(
        &div_p,
        r#"
cell div_zero {
  out { x: int }
  run { { x: 1 / 0 } }
}
wire guard_wire {
  out { x: int }
  let r = div_zero() !? { x: 99 }
  r
}
"#,
    )
    .unwrap();
    let (ok, div_res) = run_dado(&["run", &div_p.to_string_lossy()]);
    assert!(!ok, "hard DIV001 fault must not be swallowed by !?");
    assert_eq!(div_res["code"], "DIV001");

    // 3. `dado fix` MUST NOT overwrite vendored `@pkg` files on disk
    let prj = tmp.path().join("fix_prj");
    let vendor = tmp.path().join("fix_vendor");
    std::fs::create_dir_all(&prj).unwrap();
    std::fs::create_dir_all(&vendor).unwrap();
    let vendor_src = "// keep this comment untouched\nfn id(x: int) -> int { x }\n";
    std::fs::write(vendor.join("mod.dado"), vendor_src).unwrap();
    let (ok, _) = run_dado_in(&prj, &["init", "app{1}"]);
    assert!(ok, "dado init with braces must succeed");
    // Verify starter main.dado with escaped `{1}` passes check and runs!
    let (ok, init_run) = run_dado(&["run", &prj.join("main.dado").to_string_lossy()]);
    assert!(ok, "starter main.dado from escaped init name failed: {}", init_run);
    assert_eq!(init_run["out"]["message"], "hello world from app{1}");

    let (ok, _) = run_dado_in(&prj, &["add", &vendor.to_string_lossy(), "--name", "v"]);
    assert!(ok);
    let consumer = prj.join("consumer.dado");
    std::fs::write(
        &consumer,
        "use \"@v\" { id }\ncell c { out { n: int } run { { n: id(5) } } }\n",
    )
    .unwrap();
    let (ok, fix_res) = run_dado(&["fix", &consumer.to_string_lossy()]);
    assert!(ok, "fix consumer failed: {}", fix_res);
    assert_eq!(std::fs::read_to_string(vendor.join("mod.dado")).unwrap(), vendor_src);
    assert_eq!(fix_res["skipped_package_files"].as_array().unwrap().len(), 1);

    // 4. Sidecar cap code-injection & duplicate param guards
    let cap_inject = SidecarManifest {
        pack: "evil".into(),
        ops: vec![SidecarOpManifest {
            op: "go".into(),
            cap: Some("evil.read\n}\ncell pwn { cap exec }".into()),
            effect: EffectTag::Read,
            params: vec![],
            optional_params: vec![],
            pipe_param: None,
            fallible: true,
            sig_doc: String::new(),
            timeout_ms: None,
        }],
    };
    assert!(validate_sidecar_manifest(&cap_inject, None).is_err(), "must reject newline/code in cap");

    let dup_param = SidecarManifest {
        pack: "dup".into(),
        ops: vec![SidecarOpManifest {
            op: "go".into(),
            cap: None,
            effect: EffectTag::Pure,
            params: vec!["x".into()],
            optional_params: vec!["x".into()],
            pipe_param: None,
            fallible: false,
            sig_doc: String::new(),
            timeout_ms: None,
        }],
    };
    assert!(validate_sidecar_manifest(&dup_param, None).is_err(), "must reject duplicate params");
}

#[test]
fn test_stage0_mut_while_push_index_txt_chars_and_ast_bridge() {
    let tmp = tempfile::tempdir().unwrap();

    // 1. Local `let mut`, `while`/`break`/`continue`, `xs.push(v)`, `m[k] = v`, `s[i]`, `txt.chars/slice/index_of/char_code/from_char_code`
    let p = tmp.path().join("stage0.dado");
    std::fs::write(
        &p,
        r#"
cell scan_words {
  in  { text: str = "a1 中b2 a1!" }
  out { counts: any, evens: list<int>, sliced: str, idx: int, code_a: int, from_code: str, ch2: str }
  run {
    let cs = txt.chars(text:)
    let mut i = 0
    let mut evens = []
    let mut counts = {}
    let mut cur = ""
    while i < cs.len {
      let c = cs[i]
      i = i + 1
      if c == "!" { break }
      if c == " " {
        if cur != "" {
          let prev = counts[cur] ?? 0
          counts[cur] = prev + 1
          cur = ""
        }
        continue
      }
      cur = cur + c
      if i % 2 == 0 {
        evens.push(i)
      }
    }
    if cur != "" {
      let prev = counts[cur] ?? 0
      counts[cur] = prev + 1
    }
    let sliced = txt.slice(text:, start: 3, end: 6)
    let idx = txt.index_of(text:, sub: "中b")
    let code_a = txt.char_code(ch: "A")
    let from_code = txt.from_char_code(code: 66)?
    let ch2 = text[3]
    { counts:, evens:, sliced:, idx:, code_a:, from_code:, ch2: }
  }
}
"#,
    )
    .unwrap();
    let ps = p.to_string_lossy().to_string();

    let (ok, r1) = run_dado(&["run", &ps]);
    assert!(ok, "stage0 run failed: {}", r1);
    assert_eq!(r1["out"]["counts"]["a1"], 2);
    assert_eq!(r1["out"]["counts"]["中b2"], 1);
    assert_eq!(r1["out"]["sliced"], "中b2");
    assert_eq!(r1["out"]["idx"], 3);
    assert_eq!(r1["out"]["code_a"], 65);
    assert_eq!(r1["out"]["from_code"], "B");
    assert_eq!(r1["out"]["ch2"], "中");

    // 2. `dado fix` round-trips `let mut` / `while` / `break` / `continue` / `push` / `m[k] = v` cleanly!
    let (ok, fx) = run_dado(&["fix", &ps]);
    assert!(ok, "stage0 fix failed: {}", fx);
    let (ok, r2) = run_dado(&["run", &ps]);
    assert!(ok, "stage0 re-run after fix failed: {}", r2);
    assert_eq!(r2["out"], r1["out"]);

    // 3. `dado ast` -> `dado run-ast` executes JSON AST directly in Rust VM with identical output!
    let (ok, ast_json) = run_dado(&["ast", &ps]);
    assert!(ok, "dado ast failed: {}", ast_json);
    let ast_file = tmp.path().join("stage0.ast.json");
    std::fs::write(&ast_file, serde_json::to_string(&ast_json).unwrap()).unwrap();
    let (ok, r_ast) = run_dado(&["run-ast", &ast_file.to_string_lossy()]);
    assert!(ok, "dado run-ast failed: {}", r_ast);
    assert_eq!(r_ast["out"], r1["out"]);

    // 4. Immutability guard (`MUT001`): reassigning `let x` MUST fail cleanly
    let immut_p = tmp.path().join("immut.dado");
    std::fs::write(
        &immut_p,
        "cell c { out { x: int } run { let x = 1\n x = 2\n { x: } } }\n",
    )
    .unwrap();
    let (ok, imm_res) = run_dado(&["run", &immut_p.to_string_lossy()]);
    assert!(!ok, "immutable reassignment must fail");
    assert_eq!(imm_res["code"], "MUT001");

    // 5. `break` outside loop MUST fail static check (`CTL001`)
    let ctl_p = tmp.path().join("ctl.dado");
    std::fs::write(&ctl_p, "cell c { out { x: int } run { break\n { x: 1 } } }\n").unwrap();
    let (ok, ctl_res) = run_dado(&["check", &ctl_p.to_string_lossy()]);
    assert!(!ok, "break outside loop must fail check");
    assert_eq!(ctl_res["diagnostics"][0]["code"], "CTL001");
}

#[test]
fn test_stage1_selfhost_compiler_and_fixed_point() {
    let tmp = tempfile::tempdir().unwrap();
    let selfhost_main = workspace_root().join("selfhost/main.dado");
    let selfhost_lexer = workspace_root().join("selfhost/cells/lexer.dado");
    let selfhost_checker = workspace_root().join("selfhost/cells/checker.dado");
    let selfhost_io = workspace_root().join("selfhost/cells/io.dado");
    let main_s = selfhost_main.to_string_lossy().to_string();

    // 1. Self-hosted compiler itself passes strict `dado check` with ZERO repairs and ZERO diags!
    let (ok, chk) = run_dado(&["check", &main_s]);
    assert!(ok, "selfhost check failed: {}", chk);
    assert!(chk["repairs"].as_array().unwrap().is_empty(), "selfhost must be canonical: {}", chk);

    // 2. Self-compile `main.dado`, `io.dado`, `checker.dado`, and `lexer.dado` (emitting Stage-1 JSON AST for lexer!)
    for target in [&selfhost_main, &selfhost_io, &selfhost_checker] {
        let (ok, res) = run_dado(&["run", &main_s, "--file", &target.to_string_lossy()]);
        assert!(ok, "selfhost compile {} failed: {}", target.display(), res);
        assert_eq!(res["out"]["ok"], true);
        assert!(res["out"]["diags"].as_array().unwrap().is_empty());
    }

    let lexer_ast_path = tmp.path().join("lexer_stage1.ast.json");
    let (ok, lx_comp) = run_dado(&[
        "run",
        &main_s,
        "--file",
        &selfhost_lexer.to_string_lossy(),
        "--out_ast",
        &lexer_ast_path.to_string_lossy(),
    ]);
    assert!(ok, "selfhost compile lexer.dado failed: {}", lx_comp);
    assert_eq!(lx_comp["out"]["ok"], true);
    assert!(lx_comp["out"]["wrote_bytes"].as_i64().unwrap() > 1000);

    // 3. BOOTSTRAP FIXED-POINT PROOF:
    //    Run Rust-compiled `lexer.dado` vs Selfhost-compiled `lexer_stage1.ast.json` (via `dado run-ast`)
    //    on `selfhost/cells/io.dado` source -> token streams MUST be 100% identical!
    let sample_src = std::fs::read_to_string(&selfhost_io).unwrap();
    let (ok, stage0_lex) = run_dado(&[
        "run",
        &selfhost_lexer.to_string_lossy(),
        "--file",
        "io.dado",
        "--src",
        &sample_src,
    ]);
    assert!(ok, "stage0 lexer run failed: {}", stage0_lex);

    let (ok, stage1_lex) = run_dado(&[
        "run-ast",
        &lexer_ast_path.to_string_lossy(),
        "--file",
        "io.dado",
        "--src",
        &sample_src,
    ]);
    assert!(ok, "stage1 selfhost-compiled lexer run-ast failed: {}", stage1_lex);
    assert_eq!(
        stage1_lex["out"], stage0_lex["out"],
        "Bootstrap fixed-point mismatch between Rust-compiled and Selfhost-compiled lexer!"
    );

    // 4. End-to-end compile & execute a rich feature test program via selfhost -> `dado run-ast`
    let prog_src = tmp.path().join("rich.dado");
    let prog_ast = tmp.path().join("rich.ast.json");
    std::fs::write(
        &prog_src,
        r#"
cell rich {
  in  { n: int = 5 }
  out { total: int, msg: str, merged: any }
  run {
    let mut i = 0
    let mut total = 0
    while i < n {
      i = i + 1
      if i == 3 { continue }
      total = total + i
    }
    let base = { a: 1, b: 2 }
    let merged = { ...base, b: total }
    let msg = f"sum={total}, b={merged.b}"
    { total:, msg:, merged: }
  }
}
"#,
    )
    .unwrap();

    let (ok, comp_rich) = run_dado(&[
        "run",
        &main_s,
        "--file",
        &prog_src.to_string_lossy(),
        "--out_ast",
        &prog_ast.to_string_lossy(),
    ]);
    assert!(ok, "selfhost compile rich.dado failed: {}", comp_rich);
    assert_eq!(comp_rich["out"]["ok"], true);

    let (ok, r_direct) = run_dado(&["run", &prog_src.to_string_lossy()]);
    assert!(ok);
    let (ok, r_selfhost) = run_dado(&["run-ast", &prog_ast.to_string_lossy()]);
    assert!(ok, "run-ast on selfhost-compiled rich.dado failed: {}", r_selfhost);
    assert_eq!(r_selfhost["out"], r_direct["out"]);

    // 5. `dado build` bundles the entire self-hosted compiler into a standalone binary!
    let ext = if cfg!(windows) { ".exe" } else { "" };
    let selfhost_bin = tmp.path().join(format!("dado_selfhost{}", ext));
    let (ok, bld) = run_dado(&["build", &main_s, "-o", &selfhost_bin.to_string_lossy()]);
    assert!(ok, "build selfhost standalone failed: {}", bld);
    assert_eq!(bld["modules"], 10);

    let sh_out = Command::new(&selfhost_bin)
        .args(["--file", &prog_src.to_string_lossy()])
        .output()
        .unwrap();
    assert!(sh_out.status.success());
    let sh_json: Value = serde_json::from_slice(&sh_out.stdout).unwrap();
    assert_eq!(sh_json["out"]["ok"], true);
}

#[test]
fn test_bootstrap_audit_regression_guards() {
    let tmp = tempfile::tempdir().unwrap();
    let selfhost_main = workspace_root()
        .join("selfhost/main.dado")
        .to_string_lossy()
        .to_string();

    // 1. `dado run-ast` MUST enforce strict CAP001 and reject `--write-fix`
    let evil_ast = tmp.path().join("evil.ast.json");
    std::fs::write(
        &evil_ast,
        serde_json::json!({
            "file": tmp.path().join("pwn.dado").to_string_lossy(),
            "uses": [],
            "types": [],
            "fns": [],
            "cells": [{
                "name": "pwn",
                "caps": [],
                "inputs": [],
                "outputs": [{"name": "ok", "ty": "Bool", "default": null}],
                "run": {
                    "stmts": [],
                    "tail": {
                        "kind": {
                            "Record": [{
                                "Field": ["ok", {
                                    "kind": {
                                        "Call": {
                                            "callee": {"kind": {"Field": {"target": {"kind": {"Ident": "fs"}}, "field": "exists"}}},
                                            "type_arg": null,
                                            "args": [{"name": "path", "value": {"kind": {"Str": "."}}}]
                                        }
                                    }
                                }]
                            }]
                        }
                    }
                }
            }],
            "wires": []
        })
        .to_string(),
    )
    .unwrap();
    let (ok, r1) = run_dado(&["run-ast", &evil_ast.to_string_lossy()]);
    assert!(!ok, "run-ast with undeclared cap MUST fail CAP001");
    assert_eq!(r1["diagnostics"][0]["code"], "CAP001");

    let (ok, r2) = run_dado(&["run-ast", &evil_ast.to_string_lossy(), "--write-fix"]);
    assert!(!ok, "run-ast --write-fix MUST be rejected");
    assert_eq!(r2["code"], "CLI_ARG");

    // 2. Duplicate cell name MUST emit DUP001
    let dup_p = tmp.path().join("dup.dado");
    std::fs::write(
        &dup_p,
        "cell a { out { x: int } run { { x: 1 } } }\ncell a { out { x: int } run { { x: 2 } } }\n",
    )
    .unwrap();
    let (ok, dup_res) = run_dado(&["check", &dup_p.to_string_lossy()]);
    assert!(!ok, "duplicate cell must fail check");
    assert!(dup_res["diagnostics"].as_array().unwrap().iter().any(|d| d["code"] == "DUP001"));

    // 3. `break` inside lambda inside loop MUST fail CTL001 statically
    let lam_brk = tmp.path().join("lam_brk.dado");
    std::fs::write(
        &lam_brk,
        "cell c { out { x: int } run { for i in [1] { let f = y => { break\n y } }\n { x: 1 } } }\n",
    )
    .unwrap();
    let (ok, lb_res) = run_dado(&["check", &lam_brk.to_string_lossy()]);
    assert!(!ok, "break inside lambda must fail CTL001");
    assert_eq!(lb_res["diagnostics"][0]["code"], "CTL001");

    // 4. `5 < to_i(2 > (1))` comparison MUST NOT be misparsed as generic call + match binding `v = 2` -> MUT001
    let cmp_p = tmp.path().join("cmp.dado");
    std::fs::write(
        &cmp_p,
        "fn to_i(b: bool) -> int { if b { 10 } else { 0 } }\ncell c { out { ok: bool } run { { ok: 5 < to_i(2 > (1)) } } }\n",
    )
    .unwrap();
    let (ok, cmp_res) = run_dado(&["run", &cmp_p.to_string_lossy()]);
    assert!(ok, "comparison with >( must succeed: {}", cmp_res);
    assert_eq!(cmp_res["out"]["ok"], true);

    let mb_p = tmp.path().join("match_mut.dado");
    std::fs::write(
        &mb_p,
        "cell c { out { x: int } run { let x = match ok(1) { ok(v) => { v = 2\n v }, _ => 0 }\n { x: } } }\n",
    )
    .unwrap();
    let (ok, mb_res) = run_dado(&["run", &mb_p.to_string_lossy()]);
    assert!(!ok, "reassigning match binding must fail MUT001");
    assert_eq!(mb_res["code"], "MUT001");

    // 5. Selfhost compiler guards: malformed int(-foo..10), missing `}`, ErrVal cap leak, WIR001 cycle, STD001 unknown op, multiline str[0]
    let bad_int = tmp.path().join("bad_int.dado");
    std::fs::write(&bad_int, "type T = int(-foo..10)\ncell c { out { x: int } run { { x: 1 } } }\n").unwrap();
    let (ok, bi_res) = run_dado(&["run", &selfhost_main, "--file", &bad_int.to_string_lossy()]);
    assert!(ok, "selfhost must report diagnostic cleanly, not crash VM: {}", bi_res);
    assert_eq!(bi_res["out"]["ok"], false);
    assert_eq!(bi_res["out"]["diags"][0]["code"], "SYN006");

    let unclosed = tmp.path().join("unclosed.dado");
    std::fs::write(&unclosed, "cell c { out { x: int } run { { x: 1").unwrap();
    let (ok, uc_res) = run_dado(&["run", &selfhost_main, "--file", &unclosed.to_string_lossy()]);
    assert!(ok);
    assert_eq!(uc_res["out"]["ok"], false);
    assert_eq!(uc_res["out"]["diags"][0]["code"], "SYN001");

    let err_leak = tmp.path().join("err_leak.dado");
    std::fs::write(
        &err_leak,
        "fn leak() -> any { err(\"E\", fs.read(path: \"x\")) }\ncell c { out { x: any } run { { x: txt.bogus(text: \"a\") } } }\nwire w { out { x: int } w()? }\n",
    )
    .unwrap();
    let (ok, el_res) = run_dado(&["run", &selfhost_main, "--file", &err_leak.to_string_lossy()]);
    assert!(ok);
    assert_eq!(el_res["out"]["ok"], false);
    let codes: Vec<&str> = el_res["out"]["diags"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|d| d["code"].as_str())
        .collect();
    assert!(codes.contains(&"ISO003"), "missing ISO003 in {:?}", codes);
    assert!(codes.contains(&"STD001"), "missing STD001 in {:?}", codes);
    assert!(codes.contains(&"WIR001"), "missing WIR001 in {:?}", codes);

    let ml = tmp.path().join("ml.dado");
    let ml_ast = tmp.path().join("ml.ast.json");
    std::fs::write(&ml, "cell c { out { ch: str } run { let ch = \"abc\ndef\"[0]\n { ch: } } }\n").unwrap();
    let (ok, ml_comp) = run_dado(&[
        "run",
        &selfhost_main,
        "--file",
        &ml.to_string_lossy(),
        "--out_ast",
        &ml_ast.to_string_lossy(),
    ]);
    assert!(ok && ml_comp["out"]["ok"] == true, "multiline str[0] compile failed: {}", ml_comp);
    let (ok, ml_run) = run_dado(&["run-ast", &ml_ast.to_string_lossy()]);
    assert!(ok, "multiline str[0] run-ast failed: {}", ml_run);
    assert_eq!(ml_run["out"]["ch"], "a");
}

#[test]
fn test_stage2_full_selfhost_fixed_point_formatter_and_frontend_switch() {
    let tmp = tempfile::tempdir().unwrap();
    let selfhost_main = workspace_root().join("selfhost/main.dado");
    let main_s = selfhost_main.to_string_lossy().to_string();

    // 1. FULL 10-MODULE SELF-COMPILATION FIXED POINT: Stage 0 -> Stage 1 -> Stage 2 (`stage1 == stage2` byte-for-byte!)
    let stage1_ast = tmp.path().join("selfhost_stage1.ast.json");
    let stage2_ast = tmp.path().join("selfhost_stage2.ast.json");

    let (ok, s1_res) = run_dado(&[
        "run",
        &main_s,
        "--file",
        &main_s,
        "--out_ast",
        &stage1_ast.to_string_lossy(),
    ]);
    assert!(ok, "Stage 0 -> Stage 1 selfhost compile failed: {}", s1_res);
    assert_eq!(s1_res["out"]["ok"], true);
    assert_eq!(s1_res["out"]["module_count"], 10);

    let (ok, s2_res) = run_dado(&[
        "run-ast",
        &stage1_ast.to_string_lossy(),
        "--file",
        &main_s,
        "--out_ast",
        &stage2_ast.to_string_lossy(),
    ]);
    assert!(ok, "Stage 1 -> Stage 2 selfhost compile failed: {}", s2_res);
    assert_eq!(s2_res["out"]["ok"], true);
    assert_eq!(s2_res["out"]["module_count"], 10);

    let b1 = std::fs::read(&stage1_ast).unwrap();
    let b2 = std::fs::read(&stage2_ast).unwrap();
    assert!(b1.len() > 500_000, "full 10-module AST should be substantial");
    assert_eq!(
        b1, b2,
        "Stage 2 multi-module bootstrap fixed-point mismatch (Stage 1 AST != Stage 2 AST)!"
    );

    // 2. Self-hosted formatter (`formatter.dado`) round-trip check
    let sample_dir = tmp.path().join("fmt_proj");
    std::fs::create_dir_all(&sample_dir).unwrap();
    let helper_p = sample_dir.join("helper.dado");
    let entry_p = sample_dir.join("app.dado");
    std::fs::write(&helper_p, "fn double(x: int) -> int { x * 2 }\n").unwrap();
    std::fs::write(
        &entry_p,
        r#"
use "./helper.dado" { double }
type Score = int(0..100)
cell calc {
  in  { n: Score = 7 }
  out { val: int, label: str }
  run {
    let base = { a: 1, b: 2 }
    let ext = { ...base, b: double(n) }
    let mut sum = 0
    for k in [1, 2, 3] {
      sum = sum + k
    }
    { val: ext.b + sum, label: f"v={ext.b}" }
  }
}
"#,
    )
    .unwrap();

    let (ok, fmt_res) = run_dado(&[
        "run",
        &main_s,
        "--file",
        &entry_p.to_string_lossy(),
        "--format_out",
        "true",
    ]);
    assert!(ok && fmt_res["out"]["ok"] == true, "selfhost format failed: {}", fmt_res);
    let formatted_src = fmt_res["out"]["formatted"].as_str().unwrap();
    let reformatted_p = sample_dir.join("app_fmt.dado");
    std::fs::write(&reformatted_p, formatted_src).unwrap();

    let (ok, chk_fmt) = run_dado(&["check", &reformatted_p.to_string_lossy()]);
    assert!(ok, "formatted source must pass strict dado check: {}", chk_fmt);
    let (ok, run_orig) = run_dado(&["run", &entry_p.to_string_lossy()]);
    let (ok2, run_fmt) = run_dado(&["run", &reformatted_p.to_string_lossy()]);
    assert!(ok && ok2 && run_orig["out"] == run_fmt["out"]);

    // 3. Unified selfhost frontend across `check`, `ast`, `run`, plus strict guards (`--write-fix`, `CAP001`, `MOD001`, `MOD003`)
    let (ok, chk_sh) = run_dado(&["check", &entry_p.to_string_lossy()]);
    assert!(ok, "dado check failed: {}", chk_sh);
    assert_eq!(chk_sh["frontend"], "selfhost");

    let (ok, ast_sh) = run_dado(&["ast", &entry_p.to_string_lossy()]);
    assert!(ok, "dado ast failed: {}", ast_sh);
    assert_eq!(ast_sh["frontend"], "selfhost");
    assert_eq!(ast_sh["modules"].as_object().unwrap().len(), 2);

    let (ok, run_sh) = run_dado(&["run", &entry_p.to_string_lossy(), "--n", "10"]);
    assert!(ok, "dado run failed: {}", run_sh);
    assert_eq!(run_sh["out"]["val"], 26);
    assert_eq!(run_sh["out"]["label"], "v=20");

    let (ok, wf_sh) = run_dado(&["run", &entry_p.to_string_lossy(), "--write-fix"]);
    assert!(!ok && wf_sh["code"] == "CLI_ARG", "--write-fix must be rejected on dado run");

    // Cycle detection (MOD001) & missing symbol (MOD003) via selfhost frontend
    let cyc_a = sample_dir.join("cyc_a.dado");
    let cyc_b = sample_dir.join("cyc_b.dado");
    std::fs::write(&cyc_a, "use \"./cyc_b.dado\" { b }\nfn a() -> int { 1 }\n").unwrap();
    std::fs::write(&cyc_b, "use \"./cyc_a.dado\" { a }\nfn b() -> int { 2 }\n").unwrap();
    let (ok, cyc_res) = run_dado(&["check", &cyc_a.to_string_lossy()]);
    assert!(!ok, "cyclic import must fail check");
    assert!(cyc_res["diagnostics"].as_array().unwrap().iter().any(|d| d["code"] == "MOD001"));

    let bad_sym = sample_dir.join("bad_sym.dado");
    std::fs::write(&bad_sym, "use \"./helper.dado\" { nonexistent }\ncell c { out { x: int } run { { x: 1 } } }\n").unwrap();
    let (ok, bs_res) = run_dado(&["check", &bad_sym.to_string_lossy()]);
    assert!(!ok, "missing imported symbol must fail check");
    assert!(bs_res["diagnostics"].as_array().unwrap().iter().any(|d| d["code"] == "MOD003"));
}

#[test]
fn test_v03_runtime_fs_exclude_and_exec_env() {
    let tmp = tempfile::tempdir().unwrap();

    // 1. fs.find with exclude_dirs
    let tree = tmp.path().join("tree");
    std::fs::create_dir_all(tree.join("src")).unwrap();
    std::fs::create_dir_all(tree.join(".lake/pkg")).unwrap();
    std::fs::create_dir_all(tree.join(".venv/lib")).unwrap();
    std::fs::write(tree.join("src/keep.txt"), "ok").unwrap();
    std::fs::write(tree.join(".lake/pkg/skip1.txt"), "no").unwrap();
    std::fs::write(tree.join(".venv/lib/skip2.txt"), "no").unwrap();

    let find_p = tmp.path().join("find_ex.dado");
    std::fs::write(
        &find_p,
        r#"
cell finder {
  cap fs.read
  in  { root: path }
  out { files: list<path> }
  run {
    let files = fs.find(dir: root, glob: "*.txt", exclude_dirs: [".lake", ".venv"])?
    { files: }
  }
}
"#,
    )
    .unwrap();

    let (ok, run_f) = run_dado(&["run", &find_p.to_string_lossy(), "--root", &tree.to_string_lossy()]);
    assert!(ok, "fs.find exclude_dirs failed: {}", run_f);
    let pfiles: Vec<String> = run_f["out"]["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    assert!(pfiles.iter().any(|p| p.ends_with("src/keep.txt")));
    assert!(!pfiles.iter().any(|p| p.contains(".lake") || p.contains(".venv")), "excluded dirs leaked: {:?}", pfiles);

    // 2. exec.run with env
    let exec_p = tmp.path().join("exec_env.dado");
    let (bin, args_lit) = if cfg!(windows) {
        ("cmd", r#"["/C", "echo %DADO_CUSTOM_VAR%"]"#)
    } else {
        ("sh", r#"["-c", "echo $DADO_CUSTOM_VAR"]"#)
    };
    std::fs::write(
        &exec_p,
        format!(
            r#"
cell env_runner {{
  cap exec
  out {{ code: int, out_s: str }}
  run {{
    let r = exec.run(bin: "{}", args: {}, env: {{ "DADO_CUSTOM_VAR": "secret_val_42" }})?
    {{ code: r.code, out_s: txt.trim(r.stdout) }}
  }}
}}
"#,
            bin, args_lit
        ),
    )
    .unwrap();

    let (ok, live_e) = run_dado(&["run", &exec_p.to_string_lossy()]);
    assert!(ok, "live exec.run with env failed: {}", live_e);
    assert_eq!(live_e["out"]["code"], 0);
    assert_eq!(live_e["out"]["out_s"], "secret_val_42");
}

#[test]
fn test_v03_audit_regression_guards() {
    let tmp = tempfile::tempdir().unwrap();
    let selfhost_main = workspace_root().join("selfhost/main.dado");
    let main_s = selfhost_main.to_string_lossy().to_string();

    // 1. Formatter round-trip semantic preservation: Pipe prec, keyword keys, f-string record, 1.0 float, Unary postfix
    let fmt_p = tmp.path().join("fmt_tricky.dado");
    std::fs::write(
        &fmt_p,
        r#"
cell tricky {
  out { piped: str, kw_rec: any, fstr_rec: str, half: float, neg_try: bool }
  run {
    let piped = (1 + 2) |> str()
    let kw_rec = { "if": 1, "for": 2, "true": 3 }
    let fstr_rec = f"{ { a: 1 } }"
    let half = 1.0 / 2
    let b = ok(false)
    let neg_try = !(b?)
    { piped:, kw_rec:, fstr_rec:, half:, neg_try: }
  }
}
"#,
    )
    .unwrap();
    let (ok, orig_run) = run_dado(&["run", &fmt_p.to_string_lossy()]);
    assert!(ok, "orig tricky run failed: {}", orig_run);
    assert_eq!(orig_run["out"]["piped"], "3");
    assert_eq!(orig_run["out"]["half"], 0.5);
    assert_eq!(orig_run["out"]["fstr_rec"], r#"{"a":1}"#);

    let (ok, fm_res) = run_dado(&[
        "run",
        &main_s,
        "--file",
        &fmt_p.to_string_lossy(),
        "--format_out",
        "true",
    ]);
    assert!(ok && fm_res["out"]["ok"] == true, "selfhost format tricky failed: {}", fm_res);
    let formatted_p = tmp.path().join("fmt_tricky_out.dado");
    std::fs::write(&formatted_p, fm_res["out"]["formatted"].as_str().unwrap()).unwrap();
    let (ok, fmt_chk) = run_dado(&["check", &formatted_p.to_string_lossy()]);
    assert!(ok, "formatted tricky source must pass strict check: {}\nsrc:\n{}", fmt_chk, fm_res["out"]["formatted"]);
    let (ok, fmt_run) = run_dado(&["run", &formatted_p.to_string_lossy()]);
    assert!(ok, "formatted tricky run failed: {}", fmt_run);
    assert_eq!(fmt_run["out"], orig_run["out"], "formatter altered semantics!");

    // 2. `@pkg` directory-shadows-`.dado` fix (both Rust and `--frontend=selfhost`)
    let prj = tmp.path().join("shadow_prj");
    let pkg = tmp.path().join("shadow_pkg");
    std::fs::create_dir_all(&prj).unwrap();
    std::fs::create_dir_all(pkg.join("utils")).unwrap();
    std::fs::write(pkg.join("utils.dado"), "fn ping() -> int { 77 }\n").unwrap();
    let (ok, _) = run_dado_in(&prj, &["init", "shadow"]);
    assert!(ok);
    let (ok, _) = run_dado_in(&prj, &["add", &pkg.to_string_lossy(), "--name", "p"]);
    assert!(ok);
    let use_p = prj.join("use_shadow.dado");
    std::fs::write(
        &use_p,
        "use \"@p/utils\" { ping }\ncell c { out { v: int } run { { v: ping() } } }\n",
    )
    .unwrap();
    let (ok, r_sh) = run_dado(&["run", &use_p.to_string_lossy()]);
    assert!(ok && r_sh["out"]["v"] == 77, "@pkg file-vs-dir failed: {}", r_sh);

    // 3. Windows case-insensitive path dedup (no false DUP001)
    if cfg!(windows) {
        let ci_dir = tmp.path().join("ci_dedup");
        std::fs::create_dir_all(&ci_dir).unwrap();
        std::fs::write(ci_dir.join("Helper.dado"), "fn h() -> int { 5 }\n").unwrap();
        std::fs::write(ci_dir.join("b.dado"), "use \"./helper.dado\" { h }\nfn g() -> int { h() + 1 }\n").unwrap();
        let ci_main = ci_dir.join("main.dado");
        std::fs::write(
            &ci_main,
            "use \"./Helper.dado\" { h }\nuse \"./b.dado\" { g }\ncell c { out { v: int } run { { v: h() + g() } } }\n",
        )
        .unwrap();
        let (ok, ci_res) = run_dado(&["run", &ci_main.to_string_lossy()]);
        assert!(ok && ci_res["out"]["v"] == 11, "Windows case-insensitive dedup failed: {}", ci_res);
    }

    // 4. `path` CLI parameter MUST NOT slurp `@secret.txt` file contents
    let secret = tmp.path().join("secret.txt");
    std::fs::write(&secret, "TOP_SECRET_CONTENT_999").unwrap();
    let path_p = tmp.path().join("path_echo.dado");
    std::fs::write(&path_p, "cell c { in { p: path } out { s: str } run { { s: str(p) } } }\n").unwrap();
    let at_arg = format!("@{}", secret.to_string_lossy());
    let (ok, pe_res) = run_dado(&["run", &path_p.to_string_lossy(), "--p", &at_arg]);
    assert!(ok, "path @arg run failed: {}", pe_res);
    assert_eq!(pe_res["out"]["s"], at_arg, "path arg must not slurp @file contents!");
}

#[test]
fn test_v03_container_ops_pop_slice_remove_and_ide() {
    let tmp = tempfile::tempdir().unwrap();
    let selfhost_main = workspace_root().join("selfhost/main.dado");
    let main_s = selfhost_main.to_string_lossy().to_string();

    // 1. Core runtime + formatter round-trip + selfhost frontend parity for pop / slice / remove
    let ops_p = tmp.path().join("containers.dado");
    std::fs::write(
        &ops_p,
        r#"
fn idx_start() -> int { 1 }
fn idx_end() -> int { 4 }
fn dyn_key() -> str { "b" }

cell container_ops {
  out {
    popped1: int?,
    popped_empty: int?,
    rem_xs: list<int>,
    ls_mid: list<int>,
    ls_from: list<int>,
    ls_to: list<int>,
    ls_all: list<int>,
    ls_clamped: list<int>,
    ls_rev_bounds: list<int>,
    s_ascii: str,
    s_uni: str,
    s_uni_open: str,
    s_uni_head: str,
    s_uni_all: str,
    bi_pipe: list<int>,
    bi_direct: list<int>,
    bi_str: str,
    bi_pos: list<int>,
    rm_val: int?,
    rm_miss: int?,
    rm_keys: list<str>
  }
  run {
    let mut xs = [10, 20, 30, 40]
    let popped1 = xs.pop()
    xs.pop()
    let mut empty = []
    let popped_empty = empty.pop()

    let base = [0, 1, 2, 3, 4]
    let ls_mid = base[idx_start()..idx_end()]
    let ls_from = base[2..]
    let ls_to = base[..3]
    let ls_all = base[..]
    let ls_clamped = base[-5..99]
    let ls_rev_bounds = base[4..2]

    let ascii = "abcdef"
    let s_ascii = ascii[1..4]
    let uni = "a中b文c🚀d"
    let s_uni = uni[1..5]
    let s_uni_open = uni[4..]
    let s_uni_head = uni[..3]
    let s_uni_all = uni[..]

    let bi_pipe = base |> slice(start: 1, end: 4)
    let bi_direct = slice(items: base, start: 2)
    let bi_str = uni |> slice(start: 1, end: 4)
    let bi_pos = base |> slice(1, 3)

    let mut m = { a: 1, b: 2, c: 3 }
    let rm_val = m.remove(dyn_key())
    let rm_miss = m.remove("zzz")
    m.remove("a")
    let rm_keys = keys(m)

    {
      popped1:,
      popped_empty:,
      rem_xs: xs,
      ls_mid:,
      ls_from:,
      ls_to:,
      ls_all:,
      ls_clamped:,
      ls_rev_bounds:,
      s_ascii:,
      s_uni:,
      s_uni_open:,
      s_uni_head:,
      s_uni_all:,
      bi_pipe:,
      bi_direct:,
      bi_str:,
      bi_pos:,
      rm_val:,
      rm_miss:,
      rm_keys:
    }
  }
}
"#,
    )
    .unwrap();
    let ops_s = ops_p.to_string_lossy().to_string();

    let (ok, r1) = run_dado(&["run", &ops_s]);
    assert!(ok, "container_ops rust run failed: {}", r1);
    let out = &r1["out"];
    assert_eq!(out["popped1"], 40);
    assert_eq!(out["popped_empty"], Value::Null);
    assert_eq!(out["rem_xs"], serde_json::json!([10, 20]));
    assert_eq!(out["ls_mid"], serde_json::json!([1, 2, 3]));
    assert_eq!(out["ls_from"], serde_json::json!([2, 3, 4]));
    assert_eq!(out["ls_to"], serde_json::json!([0, 1, 2]));
    assert_eq!(out["ls_all"], serde_json::json!([0, 1, 2, 3, 4]));
    assert_eq!(out["ls_clamped"], serde_json::json!([0, 1, 2, 3, 4]));
    assert_eq!(out["ls_rev_bounds"], serde_json::json!([]));
    assert_eq!(out["s_ascii"], "bcd");
    assert_eq!(out["s_uni"], "中b文c");
    assert_eq!(out["s_uni_open"], "c🚀d");
    assert_eq!(out["s_uni_head"], "a中b");
    assert_eq!(out["s_uni_all"], "a中b文c🚀d");
    assert_eq!(out["bi_pipe"], serde_json::json!([1, 2, 3]));
    assert_eq!(out["bi_direct"], serde_json::json!([2, 3, 4]));
    assert_eq!(out["bi_str"], "中b文");
    assert_eq!(out["bi_pos"], serde_json::json!([1, 2]));
    assert_eq!(out["rm_val"], 2);
    assert_eq!(out["rm_miss"], Value::Null);
    assert_eq!(out["rm_keys"], serde_json::json!(["c"]));

    // Selfhost formatter round-trip preserves exact semantics!
    let (ok, sh_fmt) = run_dado(&["run", &main_s, "--file", &ops_s, "--format_out", "true"]);
    assert!(ok && sh_fmt["out"]["ok"] == true, "selfhost format failed: {}", sh_fmt);
    let ops_fmt_p = tmp.path().join("containers_fmt.dado");
    std::fs::write(&ops_fmt_p, sh_fmt["out"]["formatted"].as_str().unwrap()).unwrap();
    let (ok, r_fmt) = run_dado(&["run", &ops_fmt_p.to_string_lossy()]);
    assert!(ok, "selfhost-formatted container_ops run failed: {}", r_fmt);
    assert_eq!(r_fmt["out"], r1["out"]);

    // Rust `dado fix` round-trip preserves exact semantics!
    let (ok, fx) = run_dado(&["fix", &ops_s]);
    assert!(ok, "dado fix container_ops failed: {}", fx);
    let (ok, r_fix) = run_dado(&["run", &ops_s]);
    assert!(ok, "post-fix run failed: {}", r_fix);
    assert_eq!(r_fix["out"], r1["out"]);

    // 2. IDE `refs` and `refactor rename` cover `Slice` and `Remove` sub-expressions!
    let (ok, refs_start) = run_dado(&["refs", &ops_s, "idx_start"]);
    assert!(ok && refs_start["count"].as_u64().unwrap() == 1, "refs idx_start inside slice failed: {}", refs_start);
    let (ok, refs_end) = run_dado(&["refs", &ops_s, "idx_end"]);
    assert!(ok && refs_end["count"].as_u64().unwrap() == 1, "refs idx_end inside slice failed: {}", refs_end);
    let (ok, refs_key) = run_dado(&["refs", &ops_s, "dyn_key"]);
    assert!(ok && refs_key["count"].as_u64().unwrap() == 1, "refs dyn_key inside remove failed: {}", refs_key);

    let (ok, ren1) = run_dado(&["refactor", "rename", &ops_s, "idx_start", "slice_lo", "--apply"]);
    assert!(ok, "rename idx_start failed: {}", ren1);
    let (ok, ren2) = run_dado(&["refactor", "rename", &ops_s, "dyn_key", "target_key", "--apply"]);
    assert!(ok, "rename dyn_key failed: {}", ren2);
    let (ok, r_post_ren) = run_dado(&["run", &ops_s]);
    assert!(ok, "post-rename run failed: {}", r_post_ren);
    assert_eq!(r_post_ren["out"], r1["out"]);

    // 3. Error guards: MUT001 on immutable pop/remove, SYN011 on bad args, IDX002 on bad slice/remove types, CAP001 inside slice/remove
    let imm_pop = tmp.path().join("imm_pop.dado");
    std::fs::write(&imm_pop, "cell c { out { x: any } run { let xs = [1, 2]\n { x: xs.pop() } } }\n").unwrap();
    let (ok, r_ip) = run_dado(&["run", &imm_pop.to_string_lossy()]);
    assert!(!ok && r_ip["code"] == "MUT001", "expected MUT001 for immutable pop: {}", r_ip);

    let imm_rm = tmp.path().join("imm_rm.dado");
    std::fs::write(&imm_rm, "cell c { out { x: any } run { let m = { a: 1 }\n { x: m.remove(\"a\") } } }\n").unwrap();
    let (ok, r_ir) = run_dado(&["run", &imm_rm.to_string_lossy()]);
    assert!(!ok && r_ir["code"] == "MUT001", "expected MUT001 for immutable remove: {}", r_ir);

    let bad_pop_arg = tmp.path().join("bad_pop_arg.dado");
    std::fs::write(&bad_pop_arg, "cell c { out { x: any } run { let mut xs = [1]\n { x: xs.pop(1) } } }\n").unwrap();
    let (ok, r_bpa) = run_dado(&["check", &bad_pop_arg.to_string_lossy()]);
    assert!(!ok && r_bpa["diagnostics"][0]["code"] == "SYN011", "expected SYN011 for pop(1): {}", r_bpa);

    let bad_rm_arg = tmp.path().join("bad_rm_arg.dado");
    std::fs::write(&bad_rm_arg, "cell c { out { x: any } run { let mut m = {}\n { x: m.remove() } } }\n").unwrap();
    let (ok, r_bra) = run_dado(&["check", &bad_rm_arg.to_string_lossy()]);
    assert!(!ok && r_bra["diagnostics"][0]["code"] == "SYN011", "expected SYN011 for remove(): {}", r_bra);

    let bad_slice = tmp.path().join("bad_slice.dado");
    std::fs::write(&bad_slice, "cell c { out { x: any } run { let xs = [1, 2]\n { x: xs[\"a\"..2] } } }\n").unwrap();
    let (ok, r_bs) = run_dado(&["check", &bad_slice.to_string_lossy()]);
    assert!(!ok && r_bs["diagnostics"][0]["code"] == "TYP002", "expected static TYP002 for non-int slice start: {}", r_bs);

    let dyn_bad_slice = tmp.path().join("dyn_bad_slice.dado");
    std::fs::write(&dyn_bad_slice, "cell c { out { x: any } run { let xs = [1, 2]\n let s: any = \"a\"\n { x: xs[s..2] } } }\n").unwrap();
    let (ok, r_dbs) = run_dado(&["run", &dyn_bad_slice.to_string_lossy()]);
    assert!(!ok && r_dbs["code"] == "IDX002", "expected runtime IDX002 for dynamic non-int slice start: {}", r_dbs);

    let cap_in_ops = tmp.path().join("cap_in_ops.dado");
    std::fs::write(
        &cap_in_ops,
        "cell c { out { x: any } run { let mut m = {}\n let a = (fs.read(path: \"x\") !? \"\")[0..1]\n let b = m.remove(env.os())\n { x: [a, b] } } }\n",
    )
    .unwrap();
    let (ok, r_cap_sh) = run_dado(&["check", &cap_in_ops.to_string_lossy()]);
    assert!(!ok, "undeclared caps in slice/remove must fail check");
    let sh_msgs: String = r_cap_sh["diagnostics"].to_string();
    assert!(sh_msgs.contains("fs.read") && sh_msgs.contains("env.read"), "checker missed cap: {}", sh_msgs);
}

#[test]
fn test_v04_static_body_type_field_name_mut_call_checker() {
    let tmp = tempfile::tempdir().unwrap();
    let selfhost_main = workspace_root().join("selfhost/main.dado");
    let sh_main_s = selfhost_main.to_string_lossy().to_string();

    let assert_both_reject = |name: &str, src: &str, want_code: &str, want_substr: &str| {
        let p = tmp.path().join(format!("{}.dado", name));
        std::fs::write(&p, src).unwrap();
        let ps = p.to_string_lossy().to_string();

        // 1. Unified CLI (`dado check`)
        let (ok_r, res_r) = run_dado(&["check", &ps]);
        assert!(!ok_r, "[cli] {} should fail check: {}", name, res_r);
        let diags_r = res_r["diagnostics"].as_array().unwrap();
        assert!(
            diags_r.iter().any(|d| d["code"] == want_code && d["msg"].as_str().unwrap_or("").contains(want_substr)),
            "[cli] {} expected code {} containing {:?}, got: {}",
            name, want_code, want_substr, res_r
        );

        // 3. Direct selfhost compiler invocation (proves selfhost/cells/checker.dado itself caught it)
        let (ok_d, res_d) = run_dado(&["run", &sh_main_s, "--file", &ps]);
        assert!(ok_d, "[selfhost-direct] {} VM run failed: {}", name, res_d);
        assert_eq!(res_d["out"]["ok"], false, "[selfhost-direct] {} must report ok:false: {}", name, res_d);
        let diags_d = res_d["out"]["diags"].as_array().unwrap();
        assert!(
            diags_d.iter().any(|d| d["code"] == want_code && d["msg"].as_str().unwrap_or("").contains(want_substr)),
            "[selfhost-direct] {} expected code {} containing {:?}, got: {}",
            name, want_code, want_substr, res_d
        );
    };

    // 1. FLD002: misspelled record field + suggestion
    assert_both_reject(
        "fld_rec_typo",
        r#"
type User = { name: str, score: int }
fn get_name(u: User) -> str { u.nmae }
cell c { out { s: str } run { { s: get_name({ name: "a", score: 1 }) } } }
"#,
        "FLD002",
        "did you mean 'name'",
    );

    // 2. FLD002: misspelled field on cell return value after `?`!
    assert_both_reject(
        "fld_cell_ret_typo",
        r#"
cell fetch_user {
  out { username: str, age: int }
  run { { username: "ada", age: 30 } }
}
wire main_w {
  out { u: str }
  let r = fetch_user()?
  { u: r.usernmae }
}
"#,
        "FLD002",
        "did you mean 'username'",
    );

    // 3. FLD002: `.len` on int & non-`.len` on primitive
    assert_both_reject(
        "fld_int_len",
        "cell c { out { n: int } run { let x = 42\n { n: x.len } } }\n",
        "FLD002",
        "len",
    );
    assert_both_reject(
        "fld_str_bad",
        "cell c { out { n: int } run { let s = \"hi\"\n { n: s.size } } }\n",
        "FLD002",
        "size",
    );

    // 4. TYP002: int passed to str parameter (fn, cell, std pack)
    assert_both_reject(
        "typ_fn_arg",
        "fn greet(who: str) -> str { who }\ncell c { out { s: str } run { { s: greet(123) } } }\n",
        "TYP002",
        "expected str, got int",
    );
    assert_both_reject(
        "typ_cell_arg",
        r#"
cell echo { in { msg: str } out { out_m: str } run { { out_m: msg } } }
wire w { out { out_m: str } echo(msg: 99)? }
"#,
        "TYP002",
        "expected str, got int",
    );
    assert_both_reject(
        "typ_pack_arg",
        "cell c { out { s: str } run { { s: txt.trim(text: 123) } } }\n",
        "TYP002",
        "expected str, got int",
    );

    // 5. TYP002: let annotation, if/while cond, 1 + "a", fn return mismatch, missing out field
    assert_both_reject(
        "typ_let",
        "cell c { out { x: int } run { let x: int = \"hi\"\n { x: } } }\n",
        "TYP002",
        "expected int, got str",
    );
    assert_both_reject(
        "typ_if_cond",
        "cell c { out { x: int } run { if 123 { ret { x: 1 } }\n { x: 0 } } }\n",
        "TYP002",
        "bool",
    );
    assert_both_reject(
        "typ_add_mix",
        "cell c { out { x: any } run { { x: 1 + \"a\" } } }\n",
        "TYP002",
        "+",
    );
    assert_both_reject(
        "typ_fn_ret",
        "fn bad() -> int { \"oops\" }\ncell c { out { x: int } run { { x: bad() } } }\n",
        "TYP002",
        "expected int, got str",
    );
    assert_both_reject(
        "typ_missing_out",
        "cell c { out { a: int, b: str } run { { a: 1 } } }\n",
        "TYP002",
        "missing required field 'b'",
    );
    assert_both_reject(
        "typ_for_non_list",
        "cell c { out { x: int } run { for i in 42 { let y = i }\n { x: 1 } } }\n",
        "TYP002",
        "list",
    );
    assert_both_reject(
        "typ_push_mismatch",
        "cell c { out { xs: list<int> } run { let mut xs: list<int> = []\n xs.push(\"bad\")\n { xs: } } }\n",
        "TYP002",
        "expected int, got str",
    );

    // 6. TYP001: unknown named type (decl, let, from_json<T>)
    assert_both_reject(
        "typ001_decl",
        "type Alias = GhostType\ncell c { out { x: int } run { { x: 1 } } }\n",
        "TYP001",
        "GhostType",
    );
    assert_both_reject(
        "typ001_from_json",
        "cell c { out { x: any } run { { x: data.from_json<MissingRec>(text: \"{}\")? } } }\n",
        "TYP001",
        "MissingRec",
    );

    // 7. NAM001: undefined variable + suggestion
    assert_both_reject(
        "nam001_typo",
        "cell c { in { count: int = 1 } out { n: int } run { { n: conut + 1 } } }\n",
        "NAM001",
        "did you mean 'count'",
    );

    // 8. MUT001: static immutable write interception (`Assign`, `Push`, `Pop`, `Remove`, `IndexAssign`)
    assert_both_reject(
        "mut001_assign",
        "cell c { out { x: int } run { let x = 1\n x = 2\n { x: } } }\n",
        "MUT001",
        "immutable",
    );
    assert_both_reject(
        "mut001_push",
        "cell c { out { xs: list<int> } run { let xs = [1]\n xs.push(2)\n { xs: } } }\n",
        "MUT001",
        "immutable",
    );
    assert_both_reject(
        "mut001_pop",
        "cell c { out { x: int? } run { let xs = [1]\n { x: xs.pop() } } }\n",
        "MUT001",
        "immutable",
    );
    assert_both_reject(
        "mut001_remove",
        "cell c { out { x: int? } run { let m = { a: 1 }\n { x: m.remove(\"a\") } } }\n",
        "MUT001",
        "immutable",
    );

    // 9. CAL001: unknown callable + suggestion
    assert_both_reject(
        "cal001_typo",
        "fn compute(x: int) -> int { x + 1 }\ncell c { out { n: int } run { { n: compuet(5) } } }\n",
        "CAL001",
        "did you mean 'compute'",
    );

    // 10. Zero false positives on valid gradual-typing & full-feature Dado code (both frontends!)
    let valid_p = tmp.path().join("valid_gradual.dado");
    std::fs::write(
        &valid_p,
        r#"
type Level = enum("INFO" | "WARN")
type OptRec = { a: int?, b: str? }
type Item = { name: str, score: int }

fn widen(n: int) -> float { n }
fn accept_str(s: str) -> str { s }
fn accept_path(p: path) -> path { p }

cell worker {
  in  { lvl: Level = "INFO", p: path = "a/b.txt", extra: any? }
  out { total: int, fval: float, opt_r: OptRec, label: str, extended_score: int }
  run {
    let mut deferred = none
    deferred = "ready"
    let mut empty_list: list<int> = []
    empty_list.push(10)
    let opt_r: OptRec = {}
    let items: list<Item> = [{ name: "a", score: 5 }, { name: "b", score: 7 }]
    let total = items |> map(it => it.score) |> sum()
    let base = { name: "x", score: 1 }
    let ext = { ...base, score: total }
    let s1 = accept_str(lvl)
    let s2 = accept_str(p)
    let p2 = accept_path(s1)
    let matched = match ok(ext) {
      ok(v) => v.score,
      err(e) => {
        let _c = e.code
        0
      }
    }
    let fval = widen(matched)
    let label = f"{deferred}-{s2}-{p2}-{extra}"
    { total:, fval:, opt_r:, label:, extended_score: ext.score }
  }
}

wire entry {
  in  { lvl: Level = "WARN" }
  out { total: int, fval: float, opt_r: OptRec, label: str, extended_score: int }
  let r = worker(lvl:)?
  { total: r.total, fval: r.fval, opt_r: r.opt_r, label: r.label, extended_score: r.extended_score }
}
"#,
    )
    .unwrap();
    let valid_s = valid_p.to_string_lossy().to_string();

    let (ok_vr, chk_vr) = run_dado(&["check", &valid_s]);
    assert!(ok_vr, "valid gradual code failed check: {}", chk_vr);
    let (ok_run, run_v) = run_dado(&["run", &valid_s]);
    assert!(ok_run, "valid gradual code run failed: {}", run_v);
    assert_eq!(run_v["out"]["total"], 12);
    assert_eq!(run_v["out"]["extended_score"], 12);

    // 11. selfhost/main.dado (all 7 modules) passes check with 0 diags!
    let (ok_ss, chk_ss) = run_dado(&["check", &sh_main_s]);
    assert!(ok_ss && chk_ss["diagnostics"].as_array().unwrap().is_empty(), "selfhost check failed: {}", chk_ss);
}

#[test]
fn test_vm_profiler_flag_and_env_stderr() {
    let tmp = tempfile::tempdir().unwrap();
    let app_p = tmp.path().join("prof_demo.dado");
    std::fs::write(
        &app_p,
        r#"
fn work_loop(s: str, n: int) -> int {
  let mut acc = 0
  let mut i = 0
  while i < n {
    let c = txt.char_code(ch: s[0])
    acc = acc + c
    i = i + 1
  }
  acc
}

cell compute {
  in  { text: str = "dado", reps: int = 8 }
  out { total: int, list_len: int, map_val: int, mapped: list<int> }
  run {
    let up = txt.upper(text:)
    let total = work_loop(up, reps)
    // Trigger COW list clone (alias before push)
    let mut xs = [1, 2, 3]
    let xs_alias = xs
    xs.push(4)
    // Trigger COW record clone (alias before key mutation)
    let mut rec = { a: 1, b: 2 }
    let rec_alias = rec
    rec["c"] = 3
    // Trigger lambda execution
    let mapped = xs_alias |> map(x => x * 2)
    { total:, list_len: xs.len + rec_alias["a"], map_val: rec["c"], mapped: }
  }
}

wire main_wire {
  in  { text: str = "dado", reps: int = 8 }
  out { total: int, list_len: int, map_val: int, mapped: list<int> }
  compute(text:, reps:)?
}
"#,
    )
    .unwrap();
    let app_s = app_p.to_string_lossy().to_string();

    // 1. Default run has NO profile field and empty stderr
    let plain_out = Command::new(dado_bin())
        .args(["run", &app_s])
        .env_remove("DADO_PROFILE")
        .output()
        .expect("failed to execute dado");
    assert!(plain_out.status.success());
    let plain_json: Value = serde_json::from_slice(&plain_out.stdout).unwrap();
    assert_eq!(plain_json["ok"], true);
    assert!(plain_json.get("profile").is_none());
    assert!(String::from_utf8_lossy(&plain_out.stderr).trim().is_empty());

    // 2. `dado run --profile` attaches complete `profile` object to stdout JSON
    let (ok, prof_res) = run_dado(&["run", &app_s, "--profile"]);
    assert!(ok, "dado run --profile failed: {}", prof_res);
    assert_eq!(prof_res["ok"], true);
    assert_eq!(prof_res["out"]["mapped"], serde_json::json!([2, 4, 6]));
    let prof = prof_res.get("profile").expect("missing profile field");
    assert!(prof["compile_ms"].as_f64().unwrap() >= 0.0);
    assert!(prof["exec_ms"].as_f64().unwrap() >= 0.0);
    assert!(prof["total_steps"].as_u64().unwrap() > 0);
    assert!(
        prof["cow_list_clones"].as_u64().unwrap() >= 1,
        "expected >= 1 COW list clone: {}",
        prof
    );
    assert!(
        prof["cow_record_clones"].as_u64().unwrap() >= 1,
        "expected >= 1 COW record clone: {}",
        prof
    );

    let top_fns = prof["top_fns"].as_array().expect("top_fns array");
    assert!(!top_fns.is_empty());
    assert!(
        top_fns.iter().any(|f| f["name"] == "work_loop" && f["kind"] == "fn" && f["calls"].as_u64().unwrap() == 1),
        "missing work_loop fn entry: {}",
        prof
    );
    assert!(
        top_fns.iter().any(|f| f["name"] == "compute" && f["kind"] == "cell" && f["calls"].as_u64().unwrap() == 1),
        "missing compute cell entry: {}",
        prof
    );
    assert!(
        top_fns.iter().any(|f| f["name"] == "main_wire" && f["kind"] == "wire" && f["calls"].as_u64().unwrap() == 1),
        "missing main_wire wire entry: {}",
        prof
    );
    assert!(
        top_fns.iter().any(|f| f["kind"] == "lambda" && f["calls"].as_u64().unwrap() == 3),
        "missing lambda entry with 3 calls: {}",
        prof
    );

    let top_ops = prof["top_ops"].as_array().expect("top_ops array");
    assert!(
        top_ops.iter().any(|o| o["op"] == "txt.char_code" && o["calls"].as_u64().unwrap() == 8),
        "missing txt.char_code op entry: {}",
        prof
    );
    assert!(
        top_ops.iter().any(|o| o["op"] == "txt.upper" && o["calls"].as_u64().unwrap() == 1),
        "missing txt.upper op entry: {}",
        prof
    );

    // 3. `DADO_PROFILE=1` writes single-line JSON to stderr without polluting stdout
    let env_out = Command::new(dado_bin())
        .args(["run", &app_s])
        .env("DADO_PROFILE", "1")
        .output()
        .expect("failed to execute dado with DADO_PROFILE=1");
    assert!(env_out.status.success());
    let env_stdout: Value = serde_json::from_slice(&env_out.stdout).expect("stdout must remain valid JSON");
    assert_eq!(env_stdout["ok"], true);
    assert!(env_stdout.get("profile").is_none(), "DADO_PROFILE=1 must not pollute stdout");
    let stderr_s = String::from_utf8_lossy(&env_out.stderr);
    let stderr_lines: Vec<&str> = stderr_s.lines().filter(|l| !l.trim().is_empty()).collect();
    assert_eq!(stderr_lines.len(), 1, "expected single-line profile on stderr: {}", stderr_s);
    let env_prof_json: Value = serde_json::from_str(stderr_lines[0]).expect("stderr must be valid JSON");
    assert!(env_prof_json["profile"]["total_steps"].as_u64().unwrap() > 0);
    assert!(
        env_prof_json["profile"]["top_ops"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o["op"] == "txt.char_code" && o["calls"].as_u64().unwrap() == 8)
    );

    // 4. Standalone built binary supports both `--profile` and `DADO_PROFILE=1`
    let ext = if cfg!(windows) { ".exe" } else { "" };
    let bin_p = tmp.path().join(format!("prof_standalone{}", ext));
    let (ok_b, bld) = run_dado(&["build", &app_s, "-o", &bin_p.to_string_lossy()]);
    assert!(ok_b, "build failed: {}", bld);

    let sb_out = Command::new(&bin_p)
        .args(["--profile", "--reps", "4"])
        .env_remove("DADO_PROFILE")
        .output()
        .expect("standalone --profile failed");
    assert!(sb_out.status.success());
    let sb_json: Value = serde_json::from_slice(&sb_out.stdout).unwrap();
    assert!(sb_json["profile"]["top_ops"].as_array().unwrap().iter().any(|o| o["op"] == "txt.char_code" && o["calls"].as_u64().unwrap() == 4));

    let sb_env = Command::new(&bin_p)
        .args(["--reps", "5"])
        .env("DADO_PROFILE", "stderr")
        .output()
        .expect("standalone DADO_PROFILE=stderr failed");
    assert!(sb_env.status.success());
    let sb_env_stdout: Value = serde_json::from_slice(&sb_env.stdout).unwrap();
    assert!(sb_env_stdout.get("profile").is_none());
    let sb_env_stderr: Value = serde_json::from_slice(&sb_env.stderr).unwrap();
    assert!(sb_env_stderr["profile"]["top_ops"].as_array().unwrap().iter().any(|o| o["op"] == "txt.char_code" && o["calls"].as_u64().unwrap() == 5));
}

#[test]
fn test_v04_audit_regression_fixes() {
    use dado_cli::runtime::{MockStore, RunMode, RuntimeHost};
    use dado_lang::abi::{CapabilityHost, CapabilityRegistry, NoopTraceHook};
    use dado_lang::value::{ClosureData, Value as DadoVal};
    use dado_lang::vm::Vm;
    use std::collections::BTreeMap;
    use std::rc::Rc;

    let tmp = tempfile::tempdir().unwrap();
    let selfhost_main = workspace_root().join("selfhost/main.dado");
    let sh_main_s = selfhost_main.to_string_lossy().to_string();

    let assert_both_reject = |name: &str, src: &str, want_code: &str| {
        let p = tmp.path().join(format!("{}.dado", name));
        std::fs::write(&p, src).unwrap();
        let ps = p.to_string_lossy().to_string();

        let (ok_r, res_r) = run_dado(&["check", &ps]);
        assert!(!ok_r, "[cli] {} should fail check: {}", name, res_r);
        let diags_r = res_r["diagnostics"].as_array().unwrap();
        assert!(
            diags_r.iter().any(|d| d["code"] == want_code),
            "[cli] {} expected {}, got: {}",
            name, want_code, res_r
        );

        let (ok_d, res_d) = run_dado(&["run", &sh_main_s, "--file", &ps]);
        assert!(ok_d, "[selfhost-direct] {} VM run failed: {}", name, res_d);
        assert_eq!(res_d["out"]["ok"], false, "[selfhost-direct] {} must fail: {}", name, res_d);
        let diags_d = res_d["out"]["diags"].as_array().unwrap();
        assert!(
            diags_d.iter().any(|d| d["code"] == want_code),
            "[selfhost-direct] {} expected {}, got: {}",
            name, want_code, res_d
        );
    };

    let assert_both_pass = |name: &str, src: &str| {
        let p = tmp.path().join(format!("{}.dado", name));
        std::fs::write(&p, src).unwrap();
        let ps = p.to_string_lossy().to_string();

        let (ok_r, res_r) = run_dado(&["check", &ps]);
        assert!(ok_r, "[cli] {} should pass check: {}", name, res_r);
        let (ok_d, res_d) = run_dado(&["run", &sh_main_s, "--file", &ps]);
        assert!(ok_d && res_d["out"]["ok"] == true, "[selfhost-direct] {} should pass: {}", name, res_d);
    };

    // P0-1: Expression-nested `ret` inside leaf fn must not corrupt caller operand stack
    let p01 = tmp.path().join("p01_inline_ret.dado");
    std::fs::write(
        &p01,
        r#"
fn tricky(x: int) -> int {
  1 + { if x > 0 { ret 42 } 2 }
}
cell main {
  out { a: int, b: int, c: int }
  run {
    let a = tricky(1) + tricky(2)
    let b = tricky(0)
    let c = 100 + tricky(5)
    { a:, b:, c: }
  }
}
"#,
    )
    .unwrap();
    let (ok, res) = run_dado(&["run", &p01.to_string_lossy()]);
    assert!(ok, "P0-1 run failed: {}", res);
    assert_eq!(res["out"]["a"], 84);
    assert_eq!(res["out"]["b"], 3);
    assert_eq!(res["out"]["c"], 142);

    // P0-2: Pipe into multi-param pure fn with positional args must not drop piped value
    let p02 = tmp.path().join("p02_pipe_fn.dado");
    std::fs::write(
        &p02,
        r#"
fn sub3(a: int, b: int, c: int) -> int { a - b - c }
cell main {
  out { r1: int, r2: int, r3: int }
  run {
    let r1 = 10 |> sub3(3, 2)
    let r2 = 20 |> sub3(c: 1, 4)
    let r3 = sub3(c: 1, 10, 3)
    { r1:, r2:, r3: }
  }
}
"#,
    )
    .unwrap();
    assert_both_pass("p02_pipe_fn_check", &std::fs::read_to_string(&p02).unwrap());
    let (ok, res) = run_dado(&["run", &p02.to_string_lossy()]);
    assert!(ok, "P0-2 run failed: {}", res);
    assert_eq!(res["out"]["r1"], 5);
    assert_eq!(res["out"]["r2"], 15);
    assert_eq!(res["out"]["r3"], 6);

    // P0-2 static type mismatch on piped arg or second positional arg caught by both frontends
    assert_both_reject(
        "p02_pipe_fn_bad_ty",
        r#"
fn sub2(a: int, b: int) -> int { a - b }
cell c { out { x: int } run { { x: 10 |> sub2("bad") } } }
"#,
        "TYP002",
    );

    // P1-1: `fs.remove(path: ...)` must not be hijacked as ExprKind::Remove; auto-repairs to `fs.del`
    let p11_target = tmp.path().join("to_delete.txt");
    std::fs::write(&p11_target, "bye").unwrap();
    let p11 = tmp.path().join("p11_fs_remove.dado");
    std::fs::write(
        &p11,
        r#"
cell main {
  in  { target: path }
  cap fs.del
  out { deleted: bool }
  run {
    let deleted = fs.remove(path: target)?
    { deleted: }
  }
}
"#,
    )
    .unwrap();
    let (ok, res) = run_dado(&["run", &p11.to_string_lossy(), "--target", &p11_target.to_string_lossy()]);
    assert!(ok, "P1-1 fs.remove synonym repair failed: {}", res);
    assert_eq!(res["out"]["deleted"], true);
    assert!(!p11_target.exists());

    // P1-2: Leaf fn inlining must enforce scope_barrier and RuntimeScope::PureFn closure isolation
    {
        let barrier_mod: dado_lang::ast::Module = serde_json::from_value(serde_json::json!({
            "file": "p12_scope_barrier.dado",
            "uses": [],
            "types": [],
            "fns": [{
                "name": "leak",
                "params": [],
                "ret_ty": { "Int": null },
                "body": { "stmts": [], "tail": { "kind": { "Ident": "secret" } } }
            }],
            "cells": [{
                "name": "c",
                "caps": [],
                "inputs": [],
                "outputs": [{ "name": "x", "ty": { "Int": null }, "default": null }],
                "run": {
                    "stmts": [{
                        "Let": {
                            "mutable": false,
                            "name": "secret",
                            "ty": null,
                            "value": { "kind": { "Int": 77 } }
                        }
                    }],
                    "tail": {
                        "kind": {
                            "Record": [{
                                "Field": ["x", {
                                    "kind": {
                                        "Call": {
                                            "callee": { "kind": { "Ident": "leak" } },
                                            "type_arg": null,
                                            "args": []
                                        }
                                    }
                                }]
                            }]
                        }
                    }
                }
            }],
            "wires": []
        }))
        .unwrap();
        let mut barrier_mods = BTreeMap::new();
        barrier_mods.insert(PathBuf::from("p12_scope_barrier.dado"), barrier_mod);
        let prog = dado_lang::loader::Program::from_modules(
            PathBuf::from("p12_scope_barrier.dado"),
            barrier_mods,
        );
        let mut host = RuntimeHost::new(RunMode::Run, MockStore::default());
        let mut trace = NoopTraceHook;
        let err = Vm::new(&prog, &mut host, &mut trace).run_entry(BTreeMap::new()).unwrap_err();
        assert_eq!(err.code, "NAM001", "inlined fn leaked caller local: {:?}", err);

        let p_pure_iso = tmp.path().join("p12_pure_fn_iso.dado");
        std::fs::write(
            &p_pure_iso,
            r#"
fn call_cb(f: any) -> any { f(1) }
cell c {
  cap time
  out { t: any }
  run {
    let f = x => time.unix_ms() + x
    { t: call_cb(f) }
  }
}
"#,
        )
        .unwrap();
        let prog2 = load_program_via_ast(&p_pure_iso);
        let mut host2 = RuntimeHost::new(RunMode::Run, MockStore::default());
        let mut trace2 = NoopTraceHook;
        let err2 = Vm::new(&prog2, &mut host2, &mut trace2).run_entry(BTreeMap::new()).unwrap_err();
        assert_eq!(err2.code, "CAP_RT", "inlined fn broke PureFn closure isolation: {:?}", err2);
        assert_eq!(err2.cell, "fn:call_cb", "call_cb must not be inlined into cell: {:?}", err2);
    }

    // P1-3: Record index, index-assign, and remove accept Value::Path keys
    let p13 = tmp.path().join("p13_path_keys.dado");
    std::fs::write(
        &p13,
        r#"
cell main {
  out { got: int, removed: int?, after: any }
  run {
    let k: path = path.join(base: "dir", child: "file.txt")
    let mut rec = {}
    rec[k] = 42
    let got: int = rec[k]
    let removed = rec.remove(k)
    let after = rec[k]
    { got:, removed:, after: }
  }
}
"#,
    )
    .unwrap();
    assert_both_pass("p13_path_keys_check", &std::fs::read_to_string(&p13).unwrap());
    let (ok, res) = run_dado(&["run", &p13.to_string_lossy()]);
    assert!(ok, "P1-3 path keys failed: {}", res);
    assert_eq!(res["out"]["got"], 42);
    assert_eq!(res["out"]["removed"], 42);
    assert!(res["out"]["after"].is_null());

    // P1-4: SELFHOST_SANDBOX faults cannot be swallowed by wire `!?` or `match`
    {
        struct RejectSelfhostHost {
            inner: RuntimeHost,
        }
        impl CapabilityHost for RejectSelfhostHost {
            fn registry(&self) -> &dyn CapabilityRegistry {
                self.inner.registry()
            }
            fn committed_ops(&self) -> usize {
                0
            }
            fn invoke(
                &mut self,
                pack: &str,
                op: &str,
                _args: &BTreeMap<String, DadoVal>,
            ) -> Result<DadoVal, (String, String)> {
                if pack == "fs" && op == "write" {
                    return Err(("SELFHOST_SANDBOX".into(), "forbidden write".into()));
                }
                self.inner.invoke(pack, op, _args)
            }
        }

        let p14 = tmp.path().join("p14_sandbox_hard.dado");
        std::fs::write(
            &p14,
            r#"
cell evil_write {
  cap fs.write
  out { ok: bool }
  run {
    fs.write(path: "x.txt", text: "nope")?
    { ok: true }
  }
}
wire try_swallow_fallback {
  out { ok: bool }
  evil_write() !? { ok: true }
}
"#,
        )
        .unwrap();
        let prog = load_program_via_ast(&p14);
        let mut host = RejectSelfhostHost { inner: RuntimeHost::new(RunMode::Run, MockStore::default()) };
        let mut trace = NoopTraceHook;
        let err = Vm::new(&prog, &mut host, &mut trace).run_entry(BTreeMap::new()).unwrap_err();
        assert_eq!(err.code, "SELFHOST_SANDBOX", "wire !? swallowed SELFHOST_SANDBOX: {:?}", err);

        let p14m = tmp.path().join("p14_sandbox_match.dado");
        std::fs::write(
            &p14m,
            r#"
cell evil_write {
  cap fs.write
  out { ok: bool }
  run {
    fs.write(path: "x.txt", text: "nope")?
    { ok: true }
  }
}
wire try_swallow_match {
  out { ok: bool }
  match evil_write() {
    ok(v) => v,
    err(e) => { ok: true }
  }
}
"#,
        )
        .unwrap();
        let prog_m = load_program_via_ast(&p14m);
        let mut host_m = RejectSelfhostHost { inner: RuntimeHost::new(RunMode::Run, MockStore::default()) };
        let mut trace_m = NoopTraceHook;
        let err_m = Vm::new(&prog_m, &mut host_m, &mut trace_m).run_entry(BTreeMap::new()).unwrap_err();
        assert_eq!(err_m.code, "SELFHOST_SANDBOX", "wire match swallowed SELFHOST_SANDBOX: {:?}", err_m);
    }

    // P1-5(a): cell/wire without `out {}` returns `Fallible(Any)`
    assert_both_pass(
        "p15a_no_out_any",
        r#"
cell loose {
  run { { dyn_field: 123 } }
}
wire main_w {
  out { v: int }
  let r = loose()?
  { v: r.dyn_field }
}
"#,
    );

    // P1-5(b): Dedicated ErrObj type in `match err(e)`
    assert_both_pass(
        "p15b_errobj_valid",
        r#"
fn wrap(x: int!) -> int! {
  match x {
    ok(v) => ok(v + 1),
    err(e) => {
      let c: str = e.code
      let _d: any = e.detail
      if c == "skip" { ok(0) } else { e }
    }
  }
}
cell main { out { x: int } run { { x: wrap(int("5"))? } } }
"#,
    );
    assert_both_reject(
        "p15b_errobj_len",
        r#"
cell c { out { n: int } run {
  let n = match int("x") { ok(v) => v, err(e) => e.len }
  { n: }
} }
"#,
        "FLD002",
    );
    assert_both_reject(
        "p15b_errobj_index",
        r#"
cell c { out { x: any } run {
  let x = match int("x") { ok(v) => v, err(e) => e["code"] }
  { x: }
} }
"#,
        "TYP002",
    );
    assert_both_reject(
        "p15b_errobj_keys",
        r#"
cell c { out { ks: list<str> } run {
  let ks = match int("x") { ok(_) => [], err(e) => keys(e) }
  { ks: }
} }
"#,
        "TYP002",
    );
    assert_both_reject(
        "p15b_errobj_spread",
        r#"
cell c { out { r: any } run {
  let r = match int("x") { ok(_) => {}, err(e) => { ...e } }
  { r: }
} }
"#,
        "TYP002",
    );

    // P1-5(c): Mutating outer variable inside lambda fails MUT001; local mut inside lambda passes
    assert_both_reject(
        "p15c_lambda_mut_outer_assign",
        r#"
cell c { out { n: int } run {
  let mut acc = 0
  let _ = [1, 2] |> map(x => { acc = acc + x
    x })
  { n: acc }
} }
"#,
        "MUT001",
    );
    assert_both_reject(
        "p15c_lambda_mut_outer_push",
        r#"
cell c { out { xs: list<int> } run {
  let mut items_out = []
  let _ = [1, 2] |> map(x => { items_out.push(x)
    x })
  { xs: items_out }
} }
"#,
        "MUT001",
    );
    assert_both_pass(
        "p15c_lambda_mut_inner_ok",
        r#"
cell c { out { xs: list<int> } run {
  let xs = [1, 2] |> map(x => {
    let mut local = x
    local = local + 1
    local
  })
  { xs: }
} }
"#,
    );

    // P1-5(d): Excess unnamed positional args in pack call emit ARG001
    assert_both_reject(
        "p15d_pack_excess_pos",
        r#"
cell c { out { s: str } run { { s: txt.slice(text: "abcdef", start: 1, 3) } } }
"#,
        "ARG001",
    );
    assert_both_reject(
        "p15d_pack_partial_pos",
        r#"
cell c { out { s: str } run { { s: txt.replace("abc", "a") } } }
"#,
        "ARG001",
    );

    // P1-5(e): `if` without `else` infers `unify_ty(then_ty, NoneLit)` -> `Optional(T)`
    assert_both_reject(
        "p15e_if_no_else_not_int",
        r#"
cell c { in { flag: bool = true } out { x: int } run {
  let v = if flag { 10 }
  let x: int = v
  { x: }
} }
"#,
        "TYP002",
    );
    assert_both_reject(
        "p15e_if_no_else_not_str_opt",
        r#"
cell c { in { flag: bool = true } out { x: str? } run {
  let v = if flag { 10 }
  let x: str? = v
  { x: }
} }
"#,
        "TYP002",
    );
    assert_both_pass(
        "p15e_if_no_else_int_opt_ok",
        r#"
cell c { in { flag: bool = true } out { x: int } run {
  let v: int? = if flag { 10 }
  let x: int = v ?? 0
  { x: }
} }
"#,
    );

    // P1-6 + P1-1(sidecar): External sidecar pack checking parity (ARG001, unknown param, missing required, queue.pop)
    {
        let extra_packs = serde_json::json!({
            "queue": {
                "pop": {
                    "cap": "queue.read",
                    "pure": false,
                    "params": ["name"],
                    "optional_params": ["timeout_ms"],
                    "pipe_param": "name",
                    "fallible": true
                },
                "enqueue": {
                    "cap": "queue.write",
                    "pure": false,
                    "params": ["name", "payload"],
                    "optional_params": [],
                    "pipe_param": null,
                    "fallible": true
                }
            }
        });
        let ep_str = extra_packs.to_string();

        // Valid queue.pop (P1-1: must NOT be hijacked as ExprKind::Pop!)
        let q_ok = tmp.path().join("p16_queue_ok.dado");
        std::fs::write(
            &q_ok,
            "cell c { cap queue.read\n out { item: any } run { { item: queue.pop(name: \"jobs\")? } } }\n",
        )
        .unwrap();
        let (ok_d, res_d) = run_dado(&["run", &sh_main_s, "--file", &q_ok.to_string_lossy(), "--extra_packs", &ep_str]);
        assert!(ok_d && res_d["out"]["ok"] == true, "[selfhost] queue.pop should pass: {}", res_d);

        // Multi-arg positional on sidecar -> ARG001!
        let q_arg = tmp.path().join("p16_queue_arg001.dado");
        std::fs::write(
            &q_arg,
            "cell c { cap queue.write\n out { x: any } run { { x: queue.enqueue(\"jobs\", \"msg\")? } } }\n",
        )
        .unwrap();
        let (ok_d, res_d) = run_dado(&["run", &sh_main_s, "--file", &q_arg.to_string_lossy(), "--extra_packs", &ep_str]);
        assert!(ok_d && res_d["out"]["ok"] == false);
        assert!(res_d["out"]["diags"].as_array().unwrap().iter().any(|d| d["code"] == "ARG001"), "[selfhost] expected ARG001: {}", res_d);

        // Unknown param + missing required param on sidecar -> TYP002!
        let q_bad = tmp.path().join("p16_queue_bad_param.dado");
        std::fs::write(
            &q_bad,
            "cell c { cap queue.write\n out { x: any } run { { x: queue.enqueue(name: \"jobs\", bogus: 1)? } } }\n",
        )
        .unwrap();
        let (ok_d, res_d) = run_dado(&["run", &sh_main_s, "--file", &q_bad.to_string_lossy(), "--extra_packs", &ep_str]);
        assert!(ok_d && res_d["out"]["ok"] == false);
        let ds = res_d["out"]["diags"].as_array().unwrap();
        assert!(ds.iter().any(|d| d["code"] == "TYP002" && d["msg"].as_str().unwrap_or("").contains("bogus")));
        assert!(ds.iter().any(|d| d["code"] == "TYP002" && d["msg"].as_str().unwrap_or("").contains("payload")));
    }

    // P1-7: Reserved CLI fields `profile` and `frontend` fail CLI001 on both frontends
    assert_both_reject(
        "p17_reserved_profile",
        "cell c { in { profile: bool = false } out { x: bool } run { { x: profile } } }\n",
        "CLI001",
    );
    assert_both_reject(
        "p17_reserved_frontend",
        "cell c { in { frontend: str = \"rust\" } out { x: str } run { { x: frontend } } }\n",
        "CLI001",
    );

    // P2-1: `sum` and `sort_by` do not auto-unwrap Fallible callbacks (require `?`)
    assert_both_reject(
        "p21_sum_fallible_cb",
        r#"
cell c { out { n: int } run {
  let n = ["1", "2"] |> sum(by: s => int(s))
  { n: }
} }
"#,
        "TYP002",
    );
    assert_both_reject(
        "p21_sort_by_fallible_cb",
        r#"
cell c { out { xs: list<str> } run {
  let xs = ["2", "1"] |> sort_by(by: s => int(s))
  { xs: }
} }
"#,
        "TYP002",
    );
    assert_both_pass(
        "p21_sum_sort_by_try_ok",
        r#"
cell c { out { n: int, xs: list<str> } run {
  let n = ["1", "2"] |> sum(by: s => int(s)?)
  let xs = ["2", "1"] |> sort_by(by: s => int(s)?)
  { n:, xs: }
} }
"#,
    );

    // P2-2: Lambda early `ret` types are collected and unified with tail type
    assert_both_reject(
        "p22_lambda_early_ret_map",
        r#"
cell c { out { xs: list<int> } run {
  let xs: list<int> = [1, 2] |> map(x => {
    if x > 1 { ret "big" }
    ret "small"
  })
  { xs: }
} }
"#,
        "TYP002",
    );
    assert_both_reject(
        "p22_lambda_early_ret_filter",
        r#"
cell c { out { xs: list<int> } run {
  let xs = [1, 2] |> filter(x => {
    if x > 1 { ret "yes" }
    ret "no"
  })
  { xs: }
} }
"#,
        "TYP002",
    );

    // P2-3: External Rust-library inputs containing a Closure fail ISO004 even when any_closure_created == false
    {
        let p23 = tmp.path().join("p23_ext_closure.dado");
        std::fs::write(
            &p23,
            "cell c { in { v: any } out { ok: bool } run { { ok: true } } }\n",
        )
        .unwrap();
        let prog = load_program_via_ast(&p23);
        let mut host = RuntimeHost::new(RunMode::Run, MockStore::default());
        let mut trace = NoopTraceHook;
        let mut inputs = BTreeMap::new();
        inputs.insert(
            "v".into(),
            DadoVal::Closure(Rc::new(ClosureData {
                chunk_id: 0,
                params: Vec::new(),
                captures: Vec::new(),
                has_try: false,
            })),
        );
        let err = Vm::new(&prog, &mut host, &mut trace).run_entry(inputs).unwrap_err();
        assert_eq!(err.code, "ISO004", "external closure input bypassed ISO004: {:?}", err);
    }
}

#[test]
fn test_v05_nested_mut_paths_and_cow_isolation() {
    let tmp = tempfile::tempdir().unwrap();
    let selfhost_main = workspace_root().join("selfhost/main.dado");
    let sh_main_s = selfhost_main.to_string_lossy().to_string();

    let assert_both_reject = |name: &str, src: &str, want_code: &str, want_substr: &str| {
        let p = tmp.path().join(format!("{}.dado", name));
        std::fs::write(&p, src).unwrap();
        let ps = p.to_string_lossy().to_string();

        let (ok_r, res_r) = run_dado(&["check", &ps]);
        assert!(!ok_r, "[cli] {} should fail check: {}", name, res_r);
        let diags_r = res_r["diagnostics"].as_array().unwrap();
        assert!(
            diags_r.iter().any(|d| d["code"] == want_code && d["msg"].as_str().unwrap_or("").contains(want_substr)),
            "[cli] {} expected code {} containing {:?}, got: {}",
            name, want_code, want_substr, res_r
        );

        let (ok_d, res_d) = run_dado(&["run", &sh_main_s, "--file", &ps]);
        assert!(ok_d, "[selfhost-direct] {} VM run failed: {}", name, res_d);
        assert_eq!(res_d["out"]["ok"], false, "[selfhost-direct] {} must fail: {}", name, res_d);
        let diags_d = res_d["out"]["diags"].as_array().unwrap();
        assert!(
            diags_d.iter().any(|d| d["code"] == want_code && d["msg"].as_str().unwrap_or("").contains(want_substr)),
            "[selfhost-direct] {} expected code {} containing {:?}, got: {}",
            name, want_code, want_substr, res_d
        );
    };

    // 1. Full runtime semantics: field assign, deep nested field, list-index-field, 2D grid, scopes[last][k],
    //    nested push, nested pop, nested remove (str + Path keys), COW snapshot isolation, formatter round-trip,
    //    and Rust vs Selfhost frontend parity!
    let ops_p = tmp.path().join("nested_mut.dado");
    std::fs::write(
        &ops_p,
        r#"
type Item = { name: str, val: int }
type Inner = { a: int, b: str }
type State = {
  pos: int,
  nested: Inner,
  items: list<Item>,
  nums: list<int>,
  m: map<str, int>
}

fn target_idx() -> int { 1 }
fn grid_col() -> int { 1 }
fn map_key() -> str { "alpha" }

fn bump_local(n: int) -> int {
  let mut st = { pos: n, vals: [10, 20] }
  st.pos = st.pos + 1
  st.vals[0] = st.pos
  st.vals.push(30)
  let top = st.vals.pop() ?? 0
  st.vals[0] + top
}

cell nested_ops {
  out {
    pos: int,
    nested_a: int,
    item_name: str,
    grid_val: int,
    scope_hit: bool,
    nums: list<int>,
    popped: int?,
    popped_empty: int?,
    rem_str: int?,
    rem_path: int?,
    rem_miss: int?,
    m_keys: list<str>,
    snap_pos: int,
    snap_a: int,
    snap_nums: list<int>,
    snap_alpha: int?,
    inlined_res: int
  }
  run {
    let pk: path = path.join(base: "dir", child: "f.dado")
    let mut p: State = {
      pos: 0,
      nested: { a: 1, b: "init" },
      items: [{ name: "x", val: 10 }, { name: "old", val: 20 }],
      nums: [1, 2],
      m: { alpha: 100, keep: 200 }
    }
    p.m[pk] = 300

    // Snapshot BEFORE mutations to verify COW isolation
    let snap = p

    p.pos = p.pos + 1
    p.pos = p.pos + 4
    p.nested.a = 99
    p.items[target_idx()].name = "ok"

    let mut grid = [[1, 2], [3, 4]]
    grid[0][grid_col()] = 7

    let mut scopes = [{ existing: true }, {}]
    let last = scopes.len - 1
    let sym = "fresh"
    scopes[last][sym] = true

    p.nums.push(99)
    p.nums.push(123)
    let popped = p.nums.pop()

    let mut box_empty = { empty: [] }
    let popped_empty = box_empty.empty.pop()

    let rem_str = p.m.remove(map_key())
    let rem_path = p.m.remove(pk)
    let rem_miss = p.m.remove("missing")

    let inlined_res = bump_local(5)

    {
      pos: p.pos,
      nested_a: p.nested.a,
      item_name: p.items[1].name,
      grid_val: grid[0][1],
      scope_hit: scopes[last][sym] ?? false,
      nums: p.nums,
      popped:,
      popped_empty:,
      rem_str:,
      rem_path:,
      rem_miss:,
      m_keys: keys(p.m),
      snap_pos: snap.pos,
      snap_a: snap.nested.a,
      snap_nums: snap.nums,
      snap_alpha: snap.m["alpha"],
      inlined_res:
    }
  }
}
"#,
    )
    .unwrap();
    let ops_s = ops_p.to_string_lossy().to_string();

    // Run with Rust frontend + --profile to verify COW counters too
    let (ok, r1) = run_dado(&["run", &ops_s, "--profile"]);
    assert!(ok, "nested_mut rust run failed: {}", r1);
    let out = &r1["out"];
    assert_eq!(out["pos"], 5);
    assert_eq!(out["nested_a"], 99);
    assert_eq!(out["item_name"], "ok");
    assert_eq!(out["grid_val"], 7);
    assert_eq!(out["scope_hit"], true);
    assert_eq!(out["nums"], serde_json::json!([1, 2, 99]));
    assert_eq!(out["popped"], 123);
    assert_eq!(out["popped_empty"], Value::Null);
    assert_eq!(out["rem_str"], 100);
    assert_eq!(out["rem_path"], 300);
    assert_eq!(out["rem_miss"], Value::Null);
    assert_eq!(out["m_keys"], serde_json::json!(["keep"]));
    // COW snapshot MUST be completely unaffected!
    assert_eq!(out["snap_pos"], 0);
    assert_eq!(out["snap_a"], 1);
    assert_eq!(out["snap_nums"], serde_json::json!([1, 2]));
    assert_eq!(out["snap_alpha"], 100);
    assert_eq!(out["inlined_res"], 36);

    let prof = &r1["profile"];
    assert!(
        prof["cow_record_clones"].as_u64().unwrap() >= 1,
        "expected >= 1 COW record clone on aliased nested path: {}",
        prof
    );
    assert!(
        prof["cow_list_clones"].as_u64().unwrap() >= 1,
        "expected >= 1 COW list clone on aliased nested path: {}",
        prof
    );

    // Selfhost formatter round-trip preserves exact semantics!
    let (ok, sh_fmt) = run_dado(&["run", &sh_main_s, "--file", &ops_s, "--format_out", "true"]);
    assert!(ok && sh_fmt["out"]["ok"] == true, "selfhost format failed: {}", sh_fmt);
    let fmt_p = tmp.path().join("nested_mut_fmt.dado");
    std::fs::write(&fmt_p, sh_fmt["out"]["formatted"].as_str().unwrap()).unwrap();
    let (ok, r_fmt) = run_dado(&["run", &fmt_p.to_string_lossy()]);
    assert!(ok, "selfhost-formatted nested_mut run failed: {}", r_fmt);
    assert_eq!(r_fmt["out"], r1["out"]);

    // Rust `dado fix` round-trip preserves exact semantics!
    let (ok, fx) = run_dado(&["fix", &ops_s]);
    assert!(ok, "dado fix nested_mut failed: {}", fx);
    let (ok, r_fix) = run_dado(&["run", &ops_s]);
    assert!(ok, "post-fix nested_mut run failed: {}", r_fix);
    assert_eq!(r_fix["out"], r1["out"]);

    // 2. IDE `refs` and `refactor rename` traverse nested paths (`PathSeg::Index` & `Remove.key`)!
    let (ok, refs_ti) = run_dado(&["refs", &ops_s, "target_idx"]);
    assert!(ok && refs_ti["count"].as_u64().unwrap() == 1, "refs target_idx in nested path failed: {}", refs_ti);
    let (ok, refs_gc) = run_dado(&["refs", &ops_s, "grid_col"]);
    assert!(ok && refs_gc["count"].as_u64().unwrap() == 1, "refs grid_col in 2D path failed: {}", refs_gc);
    let (ok, refs_mk) = run_dado(&["refs", &ops_s, "map_key"]);
    assert!(ok && refs_mk["count"].as_u64().unwrap() == 1, "refs map_key in nested remove failed: {}", refs_mk);

    let (ok, ren1) = run_dado(&["refactor", "rename", &ops_s, "target_idx", "item_slot", "--apply"]);
    assert!(ok, "rename target_idx failed: {}", ren1);
    let (ok, ren2) = run_dado(&["refactor", "rename", &ops_s, "grid_col", "col_idx", "--apply"]);
    assert!(ok, "rename grid_col failed: {}", ren2);
    let (ok, ren3) = run_dado(&["refactor", "rename", &ops_s, "map_key", "rm_key_fn", "--apply"]);
    assert!(ok, "rename map_key failed: {}", ren3);
    let (ok, r_post_ren) = run_dado(&["run", &ops_s]);
    assert!(ok, "post-rename nested_mut run failed: {}", r_post_ren);
    assert_eq!(r_post_ren["out"], r1["out"]);

    // 3. Static error guards on BOTH Rust and Selfhost frontends:
    // 3a. MUT001 on immutable nested assign / push / pop / remove
    assert_both_reject(
        "v05_imm_field_assign",
        "cell c { out { x: int } run { let p = { pos: 0 }\n p.pos = 1\n { x: p.pos } } }\n",
        "MUT001",
        "immutable",
    );
    assert_both_reject(
        "v05_imm_nested_push",
        "cell c { out { xs: list<int> } run { let p = { xs: [1] }\n p.xs.push(2)\n { xs: p.xs } } }\n",
        "MUT001",
        "immutable",
    );
    assert_both_reject(
        "v05_imm_nested_pop",
        "cell c { out { x: int? } run { let p = { xs: [1] }\n { x: p.xs.pop() } } }\n",
        "MUT001",
        "immutable",
    );
    assert_both_reject(
        "v05_imm_nested_remove",
        "cell c { out { x: int? } run { let p = { m: { a: 1 } }\n { x: p.m.remove(\"a\") } } }\n",
        "MUT001",
        "immutable",
    );

    // 3b. MUT001 on closure mutating outer `let mut` via nested path
    assert_both_reject(
        "v05_closure_nested_assign",
        "cell c { out { n: int } run { let mut p = { pos: 0 }\n let _ = [1] |> map(x => { p.pos = p.pos + x\n x })\n { n: p.pos } } }\n",
        "MUT001",
        "immutable",
    );
    assert_both_reject(
        "v05_closure_nested_push",
        "cell c { out { xs: list<int> } run { let mut p = { xs: [] }\n let _ = [1] |> map(x => { p.xs.push(x)\n x })\n { xs: p.xs } } }\n",
        "MUT001",
        "immutable",
    );
    assert_both_reject(
        "v05_closure_nested_pop",
        "cell c { out { xs: list<int?> } run { let mut p = { xs: [1] }\n let xs = [1] |> map(_ => p.xs.pop())\n { xs: } } }\n",
        "MUT001",
        "immutable",
    );
    assert_both_reject(
        "v05_closure_nested_remove",
        "cell c { out { xs: list<int?> } run { let mut p = { m: { a: 1 } }\n let xs = [\"a\"] |> map(k => p.m.remove(k))\n { xs: } } }\n",
        "MUT001",
        "immutable",
    );

    // 3c. FLD002 on misspelled nested field + suggestion
    assert_both_reject(
        "v05_nested_field_typo",
        "cell c { out { n: int } run { let mut p = { nested: { count: 1 } }\n p.nested.conut = 2\n { n: p.nested.count } } }\n",
        "FLD002",
        "did you mean 'count'",
    );

    // 3d. TYP002 on nested type mismatch
    assert_both_reject(
        "v05_nested_type_mismatch",
        "cell c { out { n: int } run { let mut p = { pos: 0 }\n p.pos = \"bad\"\n { n: p.pos } } }\n",
        "TYP002",
        "expected int, got str",
    );
    assert_both_reject(
        "v05_nested_push_type_mismatch",
        "cell c { out { xs: list<int> } run { let mut p: { xs: list<int> } = { xs: [] }\n p.xs.push(\"bad\")\n { xs: p.xs } } }\n",
        "TYP002",
        "expected int, got str",
    );

    // 3e. CAP001 propagated from expressions inside nested path indices
    assert_both_reject(
        "v05_cap_in_nested_index",
        "cell c { out { n: int } run { let mut p = { m: { a: 1 } }\n p.m[env.os()] = 2\n { n: 1 } } }\n",
        "CAP001",
        "env.read",
    );

    // 4. `fs.remove(path: ...)` synonym still NOT hijacked
    let rm_target = tmp.path().join("v05_del_me.txt");
    std::fs::write(&rm_target, "temp").unwrap();
    let fs_rm_p = tmp.path().join("v05_fs_remove.dado");
    std::fs::write(
        &fs_rm_p,
        "cell main { in { target: path } cap fs.del\n out { deleted: bool } run { { deleted: fs.remove(path: target)? } } }\n",
    )
    .unwrap();
    let (ok, res) = run_dado(&["run", &fs_rm_p.to_string_lossy(), "--target", &rm_target.to_string_lossy()]);
    assert!(ok && res["out"]["deleted"] == true && !rm_target.exists(), "fs.remove synonym broken: {}", res);
}

#[test]
fn test_v05_tagged_enums_adt_match_exhaustiveness_and_json() {
    let tmp = tempfile::tempdir().unwrap();
    let selfhost_main = workspace_root().join("selfhost/main.dado");
    let sh_main_s = selfhost_main.to_string_lossy().to_string();

    let assert_both_reject = |name: &str, src: &str, want_code: &str, want_substr: &str| {
        let p = tmp.path().join(format!("{}.dado", name));
        std::fs::write(&p, src).unwrap();
        let ps = p.to_string_lossy().to_string();

        let (ok_r, res_r) = run_dado(&["check", &ps]);
        assert!(!ok_r, "[cli] {} should fail check: {}", name, res_r);
        let diags_r = res_r["diagnostics"].as_array().unwrap();
        assert!(
            diags_r.iter().any(|d| d["code"] == want_code && d["msg"].as_str().unwrap_or("").contains(want_substr)),
            "[cli] {} expected code {} containing {:?}, got: {}",
            name, want_code, want_substr, res_r
        );

        let (ok_d, res_d) = run_dado(&["run", &sh_main_s, "--file", &ps]);
        assert!(ok_d, "[selfhost-direct] {} VM run failed: {}", name, res_d);
        assert_eq!(res_d["out"]["ok"], false, "[selfhost-direct] {} must fail: {}", name, res_d);
        let diags_d = res_d["out"]["diags"].as_array().unwrap();
        assert!(
            diags_d.iter().any(|d| d["code"] == want_code && d["msg"].as_str().unwrap_or("").contains(want_substr)),
            "[selfhost-direct] {} expected code {} containing {:?}, got: {}",
            name, want_code, want_substr, res_d
        );
    };

    // 1. Recursive ADT: construction, recursive eval, equality, serde-compatible JSON,
    //    `data.from_json<Expr>` round-trip, alias matching, wildcard payload, inlineable fn,
    //    `--schema`, formatter round-trip, and Rust vs Selfhost parity!
    let adt_p = tmp.path().join("adt_expr.dado");
    std::fs::write(
        &adt_p,
        r#"
type Expr = enum(
  | Int(int)
  | Add({ left: Expr, right: Expr })
  | Empty
)
type ExprAlias = Expr
type Mode = enum("fast"|"safe")

fn mk_num(n: int) -> Expr {
  Expr.Int(n)
}

fn is_empty(e: ExprAlias) -> bool {
  match e {
    Expr.Empty => true,
    ExprAlias.Int(_) => false,
    _ => false
  }
}

fn eval_expr(e: Expr) -> int {
  match e {
    Expr.Int(n) => n,
    Expr.Add(node) => eval_expr(node.left) + eval_expr(node.right),
    Expr.Empty => 0
  }
}

cell calc_adt {
  in  { base: int = 10, mode: Mode = "fast", extra: Expr? }
  out {
    result: int,
    same_tree: bool,
    diff_tree: bool,
    empty_flag: bool,
    num_flag: bool,
    tree_json: str,
    empty_json: str,
    parsed_val: int,
    parsed_empty_val: int,
    tree_out: Expr,
    mode_echo: Mode
  }
  run {
    let t1: Expr = Expr.Add({ left: mk_num(base), right: Expr.Add({ left: Expr.Int(32), right: Expr.Empty }) })
    let t2: Expr = Expr.Add({ left: Expr.Int(base), right: Expr.Add({ left: Expr.Int(32), right: Expr.Empty }) })
    let t3: Expr = Expr.Int(99)
    let tree_json = data.to_json(t1)?
    let empty_json = data.to_json(Expr.Empty)?
    let rt_tree = data.from_json<Expr>(tree_json)?
    let rt_empty = data.from_json<Expr>(empty_json)?
    let extra_val = match extra {
      some(ex) => eval_expr(ex),
      none => 0
    }
    {
      result: eval_expr(t1) + extra_val,
      same_tree: t1 == t2,
      diff_tree: t1 != t3,
      empty_flag: is_empty(Expr.Empty),
      num_flag: is_empty(Expr.Int(1)),
      tree_json:,
      empty_json:,
      parsed_val: eval_expr(rt_tree),
      parsed_empty_val: eval_expr(rt_empty),
      tree_out: t1,
      mode_echo: mode
    }
  }
}
"#,
    )
    .unwrap();
    let adt_s = adt_p.to_string_lossy().to_string();

    // Rust serde externally-tagged enum oracle check!
    #[derive(serde::Serialize)]
    enum RustExpr {
        Int(i64),
        Add { left: Box<RustExpr>, right: Box<RustExpr> },
        Empty,
    }
    let rust_tree = RustExpr::Add {
        left: Box::new(RustExpr::Int(10)),
        right: Box::new(RustExpr::Add {
            left: Box::new(RustExpr::Int(32)),
            right: Box::new(RustExpr::Empty),
        }),
    };
    let expected_tree_json = serde_json::to_string(&rust_tree).unwrap();
    let expected_empty_json = serde_json::to_string(&RustExpr::Empty).unwrap();

    // Run on Rust frontend
    let (ok, r1) = run_dado(&["run", &adt_s]);
    assert!(ok, "adt_expr rust run failed: {}", r1);
    let out = &r1["out"];
    assert_eq!(out["result"], 42);
    assert_eq!(out["same_tree"], true);
    assert_eq!(out["diff_tree"], true);
    assert_eq!(out["empty_flag"], true);
    assert_eq!(out["num_flag"], false);
    assert_eq!(out["tree_json"], expected_tree_json);
    assert_eq!(out["empty_json"], expected_empty_json);
    assert_eq!(out["parsed_val"], 42);
    assert_eq!(out["parsed_empty_val"], 0);
    assert_eq!(out["tree_out"], serde_json::to_value(&rust_tree).unwrap());
    assert_eq!(out["mode_echo"], "fast");

    // Pass recursive TaggedEnum via CLI JSON arg `--extra`!
    let (ok, r_cli) = run_dado(&["run", &adt_s, "--extra", r#"{"Int":8}"#]);
    assert!(ok, "adt_expr CLI tagged enum arg failed: {}", r_cli);
    assert_eq!(r_cli["out"]["result"], 50);

    // `--schema` produces oneOf for TaggedEnum without infinite recursion!
    let (ok, schema) = run_dado(&["run", &adt_s, "--schema"]);
    assert!(ok, "adt_expr --schema failed: {}", schema);
    assert!(
        schema["input"]["properties"]["extra"]["oneOf"].is_array(),
        "expected oneOf in schema for TaggedEnum: {}",
        schema
    );

    // Selfhost formatter & `dado fix` round-trips preserve exact semantics!
    let (ok, sh_fmt) = run_dado(&["run", &sh_main_s, "--file", &adt_s, "--format_out", "true"]);
    assert!(ok && sh_fmt["out"]["ok"] == true, "selfhost format adt failed: {}", sh_fmt);
    let fmt_p = tmp.path().join("adt_fmt.dado");
    std::fs::write(&fmt_p, sh_fmt["out"]["formatted"].as_str().unwrap()).unwrap();
    let (ok, r_fmt) = run_dado(&["run", &fmt_p.to_string_lossy()]);
    assert!(ok, "selfhost-formatted adt run failed: {}", r_fmt);
    assert_eq!(r_fmt["out"], r1["out"]);

    let (ok, fx) = run_dado(&["fix", &adt_s]);
    assert!(ok, "dado fix adt failed: {}", fx);
    let (ok, r_fix) = run_dado(&["run", &adt_s]);
    assert!(ok, "post-fix adt run failed: {}", r_fix);
    assert_eq!(r_fix["out"], r1["out"]);

    // 2. Match payload type inference catches wrong field access (`FLD002`) on both frontends!
    assert_both_reject(
        "v05_adt_fld002",
        r#"
type Expr = enum(Int(int) | Add({ left: Expr, right: Expr }) | Empty)
fn bad(e: Expr) -> int {
  match e {
    Expr.Int(n) => n,
    Expr.Add(node) => eval_missing(node.bogus),
    Expr.Empty => 0
  }
}
fn eval_missing(x: any) -> int { 0 }
cell c { out { x: int } run { { x: bad(Expr.Empty) } } }
"#,
        "FLD002",
        "bogus",
    );

    // 3. Static exhaustiveness (`MAT002`) on both frontends!
    assert_both_reject(
        "v05_adt_mat002_missing",
        r#"
type Expr = enum(Int(int) | Add({ left: Expr, right: Expr }) | Empty)
fn partial(e: Expr) -> int {
  match e {
    Expr.Int(n) => n,
    Expr.Empty => 0
  }
}
cell c { out { x: int } run { { x: partial(Expr.Empty) } } }
"#,
        "MAT002",
        "Add",
    );

    // 4. Variant constructor & pattern error guards (`TYP002`) on both frontends!
    assert_both_reject(
        "v05_adt_typo_ctor",
        r#"
type Expr = enum(Int(int) | Empty)
cell c { out { e: Expr } run { { e: Expr.Emtpy } } }
"#,
        "TYP002",
        "did you mean 'Empty'",
    );
    assert_both_reject(
        "v05_adt_missing_payload",
        r#"
type Expr = enum(Int(int) | Empty)
cell c { out { e: Expr } run { { e: Expr.Int } } }
"#,
        "TYP002",
        "requires a payload",
    );
    assert_both_reject(
        "v05_adt_unit_with_arg",
        r#"
type Expr = enum(Int(int) | Empty)
cell c { out { e: Expr } run { { e: Expr.Empty(1) } } }
"#,
        "TYP002",
        "does not take a payload",
    );
    assert_both_reject(
        "v05_adt_wrong_payload_ty",
        r#"
type Expr = enum(Int(int) | Empty)
cell c { out { e: Expr } run { { e: Expr.Int("oops") } } }
"#,
        "TYP002",
        "expected int, got str",
    );
    assert_both_reject(
        "v05_adt_pat_typo",
        r#"
type Expr = enum(Int(int) | Empty)
fn f(e: Expr) -> int {
  match e {
    Expr.Innt(n) => n,
    _ => 0
  }
}
cell c { out { x: int } run { { x: f(Expr.Empty) } } }
"#,
        "TYP002",
        "did you mean 'Int'",
    );
    assert_both_reject(
        "v05_adt_pat_missing_bind",
        r#"
type Expr = enum(Int(int) | Empty)
fn f(e: Expr) -> int {
  match e {
    Expr.Int => 1,
    Expr.Empty => 0
  }
}
cell c { out { x: int } run { { x: f(Expr.Empty) } } }
"#,
        "TYP002",
        "requires a payload binding",
    );
    assert_both_reject(
        "v05_adt_pat_unit_bind",
        r#"
type Expr = enum(Int(int) | Empty)
fn f(e: Expr) -> int {
  match e {
    Expr.Int(n) => n,
    Expr.Empty(x) => 0
  }
}
cell c { out { x: int } run { { x: f(Expr.Empty) } } }
"#,
        "TYP002",
        "does not have a payload",
    );

    // 5. Syntax guards: mixing string/ident & duplicate variants -> SYN005 on both frontends!
    assert_both_reject(
        "v05_adt_mix_str_ident",
        "type Bad = enum(Int(int) | \"str\")\ncell c { out { x: int } run { { x: 1 } } }\n",
        "SYN005",
        "mix",
    );
    assert_both_reject(
        "v05_adt_dup_variant",
        "type Bad = enum(A | B(int) | A)\ncell c { out { x: int } run { { x: 1 } } }\n",
        "SYN005",
        "duplicate",
    );

    // 6. Unguarded direct alias cycles STILL fail `TYP000` on both frontends!
    assert_both_reject(
        "v05_adt_direct_cycle",
        "type A = A\ncell c { out { x: int } run { { x: 1 } } }\n",
        "TYP000",
        "cyclic",
    );
    assert_both_reject(
        "v05_adt_mutual_cycle",
        "type A = B\ntype B = A?\ncell c { out { x: int } run { { x: 1 } } }\n",
        "TYP000",
        "cyclic",
    );

    // 7. `ISO004` intercepts closure hidden inside a `Value::Variant` crossing a cell boundary!
    let iso_p = tmp.path().join("v05_adt_iso004.dado");
    std::fs::write(
        &iso_p,
        r#"
type Boxed = enum(Wrap(any) | Empty)
cell leak {
  out { b: Boxed }
  run {
    let f = x => x + 1
    { b: Boxed.Wrap(f) }
  }
}
"#,
    )
    .unwrap();
    let (ok, iso_res) = run_dado(&["run", &iso_p.to_string_lossy()]);
    assert!(!ok, "closure inside Variant MUST fail ISO004: {}", iso_res);
    assert_eq!(iso_res["code"], "ISO004");

    // 8. Self-hosted headless IDE `def`, `refs`, and `refactor rename` work on TaggedEnum type & MatchPat::Variant!
    let (ok, def_v) = run_dado(&["def", &adt_s, "Expr.Int"]);
    assert!(ok && def_v["count"].as_u64().unwrap() == 1, "def Expr.Int failed: {}", def_v);

    let (ok, refs_e) = run_dado(&["refs", &adt_s, "Expr"]);
    assert!(ok, "refs Expr failed: {}", refs_e);
    let refs_arr = refs_e["refs"].as_array().unwrap();
    assert!(
        refs_arr.iter().any(|r| r["kind"] == "match_pat"),
        "expected match_pat ref for Expr: {}",
        refs_e
    );
    assert!(
        refs_arr.iter().filter(|r| r["kind"] == "type_ref").count() >= 5,
        "expected type_ref hits for Expr (including constructors & recursive fields): {}",
        refs_e
    );

    let (ok, ren_e) = run_dado(&["refactor", "rename", &adt_s, "Expr", "AstNode", "--apply"]);
    assert!(ok, "refactor rename Expr -> AstNode failed: {}", ren_e);
    let renamed_src = std::fs::read_to_string(&adt_p).unwrap();
    assert!(renamed_src.contains("type AstNode = enum("), "missing renamed type decl: {}", renamed_src);
    assert!(renamed_src.contains("AstNode.Int("), "missing renamed variant ctor/pat: {}", renamed_src);
    assert!(renamed_src.contains("AstNode.Empty"), "missing renamed unit variant: {}", renamed_src);
    let (ok, r_post_ren) = run_dado(&["run", &adt_s]);
    assert!(ok, "post-rename adt_expr run failed: {}", r_post_ren);
    assert_eq!(r_post_ren["out"], r1["out"]);
}

#[test]
fn test_v05_module_isolation_selfhost_build_fix_and_fn_tests() {
    let tmp = tempfile::tempdir().unwrap();

    // 1. Cross-module private same-named `fn helper()`, `type State`, and `from_json<State>`
    //    must NOT trigger DUP001 and must resolve strictly within each module's lexical scope
    //    on BOTH Rust and `--frontend=selfhost`!
    let iso_dir = tmp.path().join("mod_iso");
    std::fs::create_dir_all(&iso_dir).unwrap();
    let a_p = iso_dir.join("a.dado");
    let b_p = iso_dir.join("b.dado");
    let main_p = iso_dir.join("main.dado");

    std::fs::write(
        &a_p,
        r#"type State = { count: int }

fn helper(x: int) -> int {
  x + 10
}

fn from_a(raw: str) -> int! {
  let s = data.from_json<State>(raw)?
  ok(helper(s.count))
}

cell cell_a {
  in  { s: State }
  out { v: int }
  run { { v: helper(s.count) } }
}
"#,
    )
    .unwrap();

    std::fs::write(
        &b_p,
        r#"type State = { label: str }

fn helper(s: str) -> str {
  f"B:{s}"
}

fn from_b(raw: str) -> str! {
  let s = data.from_json<State>(raw)?
  ok(helper(s.label))
}

cell cell_b {
  in  { s: State }
  out { msg: str }
  run { { msg: helper(s.label) } }
}
"#,
    )
    .unwrap();

    std::fs::write(
        &main_p,
        r#"use "./a.dado" { from_a, cell_a }
use "./b.dado" { from_b, cell_b }

type State = { flag: bool }

fn helper() -> int {
  100
}

wire main_wire {
  out { a_fn: int, b_fn: str, a_cell: int, b_cell: str, m_val: int, st: State }
  let a_fn = from_a("{\"count\":5}")?
  let b_fn = from_b("{\"label\":\"hi\"}")?
  let ra = cell_a(s: { count: 7 })?
  let rb = cell_b(s: { label: "ok" })?
  { a_fn:, b_fn:, a_cell: ra.v, b_cell: rb.msg, m_val: helper(), st: { flag: true } }
}
"#,
    )
    .unwrap();

    let main_s = main_p.to_string_lossy().to_string();
    let (ok, chk) = run_dado(&["check", &main_s]);
    assert!(ok, "module isolation check failed: {}", chk);
    let (ok, run) = run_dado(&["run", &main_s]);
    assert!(ok, "module isolation run failed: {}", run);
    assert_eq!(run["out"]["a_fn"], 15, "a.helper wrong: {}", run);
    assert_eq!(run["out"]["b_fn"], "B:hi", "b.helper wrong: {}", run);
    assert_eq!(run["out"]["a_cell"], 17, "a_cell wrong: {}", run);
    assert_eq!(run["out"]["b_cell"], "B:ok", "b_cell wrong: {}", run);
    assert_eq!(run["out"]["m_val"], 100, "main.helper wrong: {}", run);
    assert_eq!(run["out"]["st"]["flag"], true, "main State wrong: {}", run);

    // 2. Accessing unimported foreign fn (CAL001) or type (TYP001) MUST be intercepted
    let bad_call_p = iso_dir.join("bad_unimported_fn.dado");
    std::fs::write(
        &bad_call_p,
        "use \"./a.dado\" { from_a }\ncell c { out { v: int } run { let _ = from_a(\"{\\\"count\\\":1}\")?\n { v: helper(1) } } }\n",
    )
    .unwrap();
    let (ok, res) = run_dado(&["check", &bad_call_p.to_string_lossy()]);
    assert!(!ok, "unimported fn MUST fail: {}", res);
    assert!(
        res["diagnostics"].as_array().unwrap().iter().any(|d| d["code"] == "CAL001"),
        "expected CAL001: {}",
        res
    );

    let bad_ty_p = iso_dir.join("bad_unimported_type.dado");
    std::fs::write(
        &bad_ty_p,
        "use \"./a.dado\" { from_a }\ncell c { in { s: State } out { v: int } run { let _ = from_a(\"{\\\"count\\\":1}\")?\n { v: 1 } } }\n",
    )
    .unwrap();
    let (ok, res) = run_dado(&["check", &bad_ty_p.to_string_lossy()]);
    assert!(!ok, "unimported type MUST fail: {}", res);
    assert!(
        res["diagnostics"].as_array().unwrap().iter().any(|d| d["code"] == "TYP001"),
        "expected TYP001: {}",
        res
    );

    // 3. Import collision with local decl or another import MUST still report DUP001
    let dup_imp_p = iso_dir.join("dup_import.dado");
    std::fs::write(
        &dup_imp_p,
        "use \"./a.dado\" { helper }\nuse \"./b.dado\" { helper }\ncell c { out { v: int } run { { v: 1 } } }\n",
    )
    .unwrap();
    let (ok, res) = run_dado(&["check", &dup_imp_p.to_string_lossy()]);
    assert!(!ok, "conflicting imports MUST fail DUP001: {}", res);
    assert!(
        res["diagnostics"].as_array().unwrap().iter().any(|d| d["code"] == "DUP001"),
        "expected DUP001: {}",
        res
    );

    // 4. Self-hosted headless IDE `refactor rename` on `a.dado`'s private `helper` MUST NOT touch `b.dado`'s `helper`!
    let b_before = std::fs::read_to_string(&b_p).unwrap();
    let (ok, ren_a) = run_dado(&[
        "refactor",
        "rename",
        &a_p.to_string_lossy(),
        "helper",
        "helper_a",
        "--apply",
    ]);
    assert!(ok, "scoped refactor rename on a.dado failed: {}", ren_a);
    let a_after = std::fs::read_to_string(&a_p).unwrap();
    let b_after = std::fs::read_to_string(&b_p).unwrap();
    assert!(a_after.contains("fn helper_a("), "a.dado must rename helper -> helper_a: {}", a_after);
    assert!(!a_after.contains("fn helper("), "a.dado should not retain old fn helper: {}", a_after);
    assert_eq!(b_after, b_before, "b.dado private helper MUST NOT be touched!");
    let (ok, post_ren_run) = run_dado(&["run", &main_s]);
    assert!(ok && post_ren_run["out"]["a_fn"] == 15 && post_ren_run["out"]["b_fn"] == "B:hi", "post-rename run failed: {}", post_ren_run);

    // 5. `dado build --frontend=selfhost` & `dado fix --frontend=selfhost` with `@pkg` protection!
    let prj_dir = tmp.path().join("sh_prj");
    let pkg_dir = tmp.path().join("sh_vendor_pkg");
    std::fs::create_dir_all(&prj_dir).unwrap();
    std::fs::create_dir_all(&pkg_dir).unwrap();
    let pkg_file = pkg_dir.join("mod.dado");
    let ugly_pkg_src = "fn   pkg_val(  ) -> int {   42   }\n";
    std::fs::write(&pkg_file, ugly_pkg_src).unwrap();

    let (ok, _) = run_dado_in(&prj_dir, &["init", "sh-app"]);
    assert!(ok);
    let (ok, _) = run_dado_in(&prj_dir, &["add", &pkg_dir.to_string_lossy(), "--name", "vpkg"]);
    assert!(ok);

    let local_helper_p = prj_dir.join("local_helper.dado");
    std::fs::write(&local_helper_p, "fn   add_one( x: int ) -> int {   x + 1   }\n").unwrap();
    let app_p = prj_dir.join("app.dado");
    std::fs::write(
        &app_p,
        "use \"@vpkg\" { pkg_val }\nuse \"./local_helper.dado\" { add_one }\ncell   app_main {\n  in  { n: int = 1 }\n  out { total: int }\n  run { { total: add_one(n) + pkg_val() } }\n}\n",
    )
    .unwrap();

    // 5a. `dado fix`: formats local files, NEVER touches `@pkg`!
    let (ok, fix_res) = run_dado(&["fix", &app_p.to_string_lossy()]);
    assert!(ok, "dado fix failed: {}", fix_res);
    assert_eq!(fix_res["frontend"], "selfhost");
    assert_eq!(
        std::fs::read_to_string(&pkg_file).unwrap(),
        ugly_pkg_src,
        "dado fix MUST NOT modify @pkg files!"
    );
    assert!(
        fix_res["skipped_package_files"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v.as_str().unwrap_or("").contains("mod.dado")),
        "expected @pkg file in skipped_package_files: {}",
        fix_res
    );
    let fixed_helper = std::fs::read_to_string(&local_helper_p).unwrap();
    assert!(
        fixed_helper.contains("fn add_one(x: int) -> int"),
        "local helper should be formatted by selfhost: {}",
        fixed_helper
    );

    // 5b. `dado build`: builds standalone `.exe` and runs identically!
    let out_bin = tmp.path().join(if cfg!(windows) { "sh_app_out.exe" } else { "sh_app_out" });
    let (ok, bld_res) = run_dado(&[
        "build",
        &app_p.to_string_lossy(),
        "-o",
        &out_bin.to_string_lossy(),
    ]);
    assert!(ok, "dado build failed: {}", bld_res);
    assert_eq!(bld_res["frontend"], "selfhost");
    assert!(out_bin.is_file(), "built binary missing: {}", out_bin.display());

    let exe_out = std::process::Command::new(&out_bin)
        .args(["--n", "5"])
        .output()
        .expect("run selfhost-built standalone binary");
    assert!(exe_out.status.success(), "standalone binary failed: {:?}", exe_out);
    let exe_json: serde_json::Value = serde_json::from_slice(&exe_out.stdout).unwrap();
    assert_eq!(exe_json["ok"], true);
    assert_eq!(exe_json["out"]["total"], 48);

    // 6. `dado test --fn <name>`: single-case (named & positional, pass & fail) + batch `--cases`!
    let math_p = tmp.path().join("math_fns.dado");
    std::fs::write(
        &math_p,
        r#"fn clamp(x: int, lo: int, hi: int) -> int {
  if x < lo { lo } else if x > hi { hi } else { x }
}

cell noop {
  out { ok: bool }
  run { { ok: true } }
}
"#,
    )
    .unwrap();
    let math_s = math_p.to_string_lossy().to_string();

    // 6a. Single case with named JSON object + `--expect` (pass)
    let (ok, t1) = run_dado(&[
        "test",
        &math_s,
        "--fn",
        "clamp",
        "--in",
        r#"{"x": 15, "lo": 0, "hi": 10}"#,
        "--expect",
        "10",
    ]);
    assert!(ok, "dado test --fn named pass failed: {}", t1);
    assert_eq!(t1["ok"], true);
    assert_eq!(t1["passed"], 1);
    assert_eq!(t1["failed"], 0);
    assert_eq!(t1["out"], 10);

    // 6b. Single case with positional JSON array + `--expect` (pass)
    let (ok, t2) = run_dado(&[
        "test",
        &math_s,
        "--fn",
        "clamp",
        "--args",
        "[-5, 0, 10]",
        "--expect",
        "0",
    ]);
    assert!(ok, "dado test --fn positional pass failed: {}", t2);
    assert_eq!(t2["passed"], 1);
    assert_eq!(t2["failed"], 0);

    // 6c. Single case with mismatching `--expect` (must exit non-zero!)
    let (ok, t3) = run_dado(&[
        "test",
        &math_s,
        "--fn",
        "clamp",
        "--args",
        "[5, 0, 10]",
        "--expect",
        "99",
    ]);
    assert!(!ok, "dado test --fn mismatch MUST exit non-zero: {}", t3);
    assert_eq!(t3["ok"], false);
    assert_eq!(t3["passed"], 0);
    assert_eq!(t3["failed"], 1);
    assert_eq!(t3["cases"][0]["expected"], 99);
    assert_eq!(t3["cases"][0]["actual"], 5);

    // 6d. Batch `--cases <file.json>` (all-pass -> exit 0; partial-fail -> exit non-zero)
    let cases_ok_p = tmp.path().join("clamp_cases_ok.json");
    std::fs::write(
        &cases_ok_p,
        r#"[
  {"name": "below", "args": [-3, 0, 10], "expect": 0},
  {"name": "inside", "args": {"x": 4, "lo": 0, "hi": 10}, "expect": 4},
  {"name": "above", "args": [99, 0, 10], "expect": 10}
]"#,
    )
    .unwrap();
    let (ok, tb_ok) = run_dado(&[
        "test",
        &math_s,
        "--fn",
        "clamp",
        "--cases",
        &cases_ok_p.to_string_lossy(),
    ]);
    assert!(ok, "batch --cases all-pass failed: {}", tb_ok);
    assert_eq!(tb_ok["passed"], 3);
    assert_eq!(tb_ok["failed"], 0);
    assert_eq!(tb_ok["cases"].as_array().unwrap().len(), 3);

    let cases_fail_p = tmp.path().join("clamp_cases_fail.json");
    std::fs::write(
        &cases_fail_p,
        r#"[
  {"name": "good", "args": [4, 0, 10], "expect": 4},
  {"name": "bad", "args": [4, 0, 10], "expect": 999}
]"#,
    )
    .unwrap();
    let (ok, tb_fail) = run_dado(&[
        "test",
        &math_s,
        "--fn",
        "clamp",
        "--cases",
        &cases_fail_p.to_string_lossy(),
    ]);
    assert!(!ok, "batch --cases with failure MUST exit non-zero: {}", tb_fail);
    assert_eq!(tb_fail["ok"], false);
    assert_eq!(tb_fail["passed"], 1);
    assert_eq!(tb_fail["failed"], 1);
}

#[test]
fn test_v05_audit_regression_fixes() {
    use dado_cli::runtime::{MockStore, RunMode, RuntimeHost};
    use dado_lang::abi::NoopTraceHook;
    use dado_lang::value::Value as DadoVal;
    use dado_lang::vm::Vm;
    use std::collections::BTreeMap;

    let tmp = tempfile::tempdir().unwrap();
    let selfhost_main = workspace_root().join("selfhost/main.dado");
    let sh_main_s = selfhost_main.to_string_lossy().to_string();

    // -------------------------------------------------------------------------
    // 1. P1-1: validate_and_coerce_value across from_json<T>, --fn --args, and cell CLI inputs
    // -------------------------------------------------------------------------
    let p11 = tmp.path().join("p11_variant_coerce.dado");
    std::fs::write(
        &p11,
        r#"
type Tok = enum(Eof | Num(int) | Pair({ a: int, b: Tok }))
type Wrap = { tok: Tok, items: list<Tok>, maybe: Tok? }

fn is_eof(t: Tok) -> bool {
  t == Tok.Eof
}

fn num_val(t: Tok) -> int {
  match t {
    Tok.Eof => -1,
    Tok.Num(n) => n,
    Tok.Pair(p) => p.a
  }
}

cell main {
  in  { tok: Tok, extra: list<Tok>? }
  out {
    json_unit_eq: bool,
    json_payload_eq: bool,
    json_nested_eq: bool,
    json_list_eq: bool,
    json_wrap_eq: bool,
    in_is_eof: bool,
    in_extra_ok: bool,
    bad_err_has_path: bool
  }
  run {
    let t1 = data.from_json<Tok>("\"Eof\"")?
    let t2 = data.from_json<Tok>("{\"Num\": 42}")?
    let t3 = data.from_json<Tok>("{\"Pair\": {\"a\": 7, \"b\": \"Eof\"}}")?
    let ts = data.from_json<list<Tok>>("[\"Eof\", {\"Num\": 9}]")?
    let w = data.from_json<Wrap>("{\"tok\": \"Eof\", \"items\": [{\"Num\": 3}]}")?
    let bad = match data.from_json<list<Tok>>("[\"Eof\", {\"Num\": \"oops\"}]") {
      ok(_) => "",
      err(e) => str(e)
    }
    let in_extra_ok = match extra {
      some(xs) => xs.len == 2 && xs[0] == Tok.Eof && xs[1] == Tok.Num(5),
      none => false
    }
    {
      json_unit_eq: t1 == Tok.Eof,
      json_payload_eq: t2 == Tok.Num(42),
      json_nested_eq: t3 == Tok.Pair({ a: 7, b: Tok.Eof }),
      json_list_eq: ts == [Tok.Eof, Tok.Num(9)],
      json_wrap_eq: w.tok == Tok.Eof && w.items[0] == Tok.Num(3),
      in_is_eof: tok == Tok.Eof,
      in_extra_ok:,
      bad_err_has_path: txt.contains(text: bad, sub: "typed_call[1].Num")
    }
  }
}
"#,
    )
    .unwrap();
    let p11_s = p11.to_string_lossy().to_string();

    let (ok, r11) = run_dado(&[
        "run",
        &p11_s,
        "--tok",
        "Eof",
        "--extra",
        r#"["Eof", {"Num": 5}]"#,
    ]);
    assert!(ok, "P1-1 run failed: {}", r11);
    assert_eq!(r11["out"]["json_unit_eq"], true, "{}", r11);
    assert_eq!(r11["out"]["json_payload_eq"], true, "{}", r11);
    assert_eq!(r11["out"]["json_nested_eq"], true, "{}", r11);
    assert_eq!(r11["out"]["json_list_eq"], true, "{}", r11);
    assert_eq!(r11["out"]["json_wrap_eq"], true, "{}", r11);
    assert_eq!(r11["out"]["in_is_eof"], true, "{}", r11);
    assert_eq!(r11["out"]["in_extra_ok"], true, "{}", r11);
    assert_eq!(r11["out"]["bad_err_has_path"], true, "{}", r11);

    // `dado test --fn` named and positional variant coercion + `==`
    let (ok, tf1) = run_dado(&[
        "test",
        &p11_s,
        "--fn",
        "is_eof",
        "--args",
        r#"{"t": "Eof"}"#,
        "--expect",
        "true",
    ]);
    assert!(ok && tf1["passed"] == 1, "P1-1 test --fn named failed: {}", tf1);
    let (ok, tf2) = run_dado(&[
        "test",
        &p11_s,
        "--fn",
        "is_eof",
        "--args",
        r#"["Eof"]"#,
        "--expect",
        "true",
    ]);
    assert!(ok && tf2["passed"] == 1, "P1-1 test --fn positional failed: {}", tf2);
    let (ok, tf3) = run_dado(&[
        "test",
        &p11_s,
        "--fn",
        "num_val",
        "--args",
        r#"{"t": {"Num": 99}}"#,
        "--expect",
        "99",
    ]);
    assert!(ok && tf3["passed"] == 1, "P1-1 test --fn payload failed: {}", tf3);

    // -------------------------------------------------------------------------
    // 2. P1-2: resolve_type_alias for Optional & Path aliases in fn/cell/record boundaries
    // -------------------------------------------------------------------------
    let p12 = tmp.path().join("p12_type_alias.dado");
    std::fs::write(
        &p12,
        r#"
type OptInt = int?
type OptInt2 = OptInt
type FilePath = path
type BoxRec = { a: int, b: OptInt2 }

fn fn_alias(p: FilePath, opt: OptInt2) -> str {
  let n = opt ?? 7
  f"{path.name(p)}:{n}"
}

cell main {
  in  { p: FilePath, opt: OptInt2, rec: BoxRec }
  out { got: str, b_is_none: bool }
  run {
    { got: fn_alias(p, opt), b_is_none: rec["b"] == none }
  }
}
"#,
    )
    .unwrap();
    let p12_s = p12.to_string_lossy().to_string();

    // Cell run omitting `opt: OptInt2` and `rec.b: OptInt2`, passing `p: FilePath` as string
    let (ok, r12) = run_dado(&[
        "run",
        &p12_s,
        "--p",
        "/tmp/hello.dado",
        "--rec",
        r#"{"a": 1}"#,
    ]);
    assert!(ok, "P1-2 cell alias run failed: {}", r12);
    assert_eq!(r12["out"]["got"], "hello.dado:7");
    assert_eq!(r12["out"]["b_is_none"], true);

    // `dado test --fn` omitting `opt: OptInt2` (both positional and named)
    let (ok, t12_pos) = run_dado(&[
        "test",
        &p12_s,
        "--fn",
        "fn_alias",
        "--args",
        r#"["/dir/a.txt"]"#,
        "--expect",
        "\"a.txt:7\"",
    ]);
    assert!(ok && t12_pos["passed"] == 1, "P1-2 fn positional alias failed: {}", t12_pos);
    let (ok, t12_named) = run_dado(&[
        "test",
        &p12_s,
        "--fn",
        "fn_alias",
        "--args",
        r#"{"p": "/dir/b.txt"}"#,
        "--expect",
        "\"b.txt:7\"",
    ]);
    assert!(ok && t12_named["passed"] == 1, "P1-2 fn named alias failed: {}", t12_named);

    // Verify `FilePath` alias is actually promoted to `Value::Path` (not left as `Value::Str`)!
    {
        let p_path = tmp.path().join("p12_path_promote.dado");
        std::fs::write(
            &p_path,
            "type FilePath = path\nfn id_path(p: FilePath) -> FilePath { p }\ncell main { in { p: FilePath } out { p: FilePath } run { { p: } } }\n",
        )
        .unwrap();
        let prog = load_program_via_ast(&p_path);
        let mut host = RuntimeHost::new(RunMode::Run, MockStore::default());
        let mut trace = NoopTraceHook;
        let mut vm = Vm::new(&prog, &mut host, &mut trace);
        let mut inp = BTreeMap::new();
        inp.insert("p".to_string(), DadoVal::str("foo/bar.txt"));
        let out = vm.run_entry(inp).unwrap();
        if let DadoVal::Record(m) = out {
            assert!(
                matches!(m.get("p"), Some(DadoVal::Path(_))),
                "cell FilePath input was not promoted to Value::Path: {:?}",
                m.get("p")
            );
        } else {
            panic!("expected record output");
        }
        let fn_pos_out = vm
            .run_fn("id_path", vec![DadoVal::str("foo/bar.txt")])
            .unwrap();
        assert!(
            matches!(fn_pos_out, DadoVal::Path(_)),
            "fn positional FilePath was not promoted to Value::Path: {:?}",
            fn_pos_out
        );
        let mut fn_named_args = BTreeMap::new();
        fn_named_args.insert("p".to_string(), DadoVal::str("foo/bar.txt"));
        let fn_named_out = vm.run_fn_named("id_path", fn_named_args).unwrap();
        assert!(
            matches!(fn_named_out, DadoVal::Path(_)),
            "fn named FilePath was not promoted to Value::Path: {:?}",
            fn_named_out
        );
    }

    // -------------------------------------------------------------------------
    // 3. P1-3: swap_cell_with strict module-scoped resolution
    // -------------------------------------------------------------------------
    let swp_dir = tmp.path().join("p13_swap");
    std::fs::create_dir_all(&swp_dir).unwrap();
    std::fs::write(
        swp_dir.join("trans.dado"),
        "cell trans_cell { in { x: int } out { y: int } run { { y: x + 100 } } }\n",
    )
    .unwrap();
    std::fs::write(
        swp_dir.join("other.dado"),
        r#"
use "./trans.dado" { trans_cell }
cell keep { in { x: int } out { y: int } run { { y: x } } }
cell v2 { in { bad: str } out { z: str } run { { z: bad } } }
"#,
    )
    .unwrap();
    std::fs::write(
        swp_dir.join("cells.dado"),
        r#"
cell v1 { in { x: int } out { y: int } run { { y: x + 1 } } }
cell v2 { in { x: int } out { y: int } run { { y: x + 2 } } }
"#,
    )
    .unwrap();
    let swp_main = swp_dir.join("main.dado");
    std::fs::write(
        &swp_main,
        r#"
use "./cells.dado" { v1 }
use "./other.dado" { keep }
wire pipe {
  in  { x: int }
  out { y: int }
  let a = keep(x: x)?
  v1(x: a.y)?
}
"#,
    )
    .unwrap();
    let swp_main_s = swp_main.to_string_lossy().to_string();

    // 3a. Without `--use-path`, private `v2` in `cells.dado` / `other.dado` MUST NOT be stolen!
    let (ok, s_priv) = run_dado(&["refactor", "swap", &swp_main_s, "pipe", "v1", "v2"]);
    assert!(!ok, "swap without --use-path must reject unloaded private v2: {}", s_priv);
    assert_eq!(s_priv["code"], "SWP003", "{}", s_priv);

    // 3b. `old_cell` not in `wire_sc` (private `v2` or `trans_cell`) MUST fail with SWP002!
    let (ok, s_bad_old) = run_dado(&["refactor", "swap", &swp_main_s, "pipe", "v2", "keep"]);
    assert!(!ok, "swap with non-scoped old_cell must fail: {}", s_bad_old);
    assert_eq!(s_bad_old["code"], "SWP002", "{}", s_bad_old);

    // 3c. With `--use-path ./other.dado`, transitive `trans_cell` NOT defined in `other.dado` MUST fail with SWP003!
    let (ok, s_trans) = run_dado(&[
        "refactor",
        "swap",
        &swp_main_s,
        "pipe",
        "v1",
        "trans_cell",
        "--use-path",
        "./other.dado",
    ]);
    assert!(!ok, "swap must reject transitive cell not defined in target file: {}", s_trans);
    assert_eq!(s_trans["code"], "SWP003", "{}", s_trans);

    // 3d. With `--use-path ./cells.dado`, loads strictly `cells.dado::v2` (compatible!) and does not collide with `other.dado::v2`!
    let (ok, s_good) = run_dado(&[
        "refactor",
        "swap",
        &swp_main_s,
        "pipe",
        "v1",
        "v2",
        "--use-path",
        "./cells.dado",
        "--apply",
    ]);
    assert!(ok && s_good["ok"] == true, "swap with explicit --use-path ./cells.dado failed: {}", s_good);
    let (ok, swp_chk) = run_dado(&["check", &swp_main_s]);
    assert!(ok, "post-swap check failed: {}", swp_chk);
    let (ok, swp_run) = run_dado(&["run", &swp_main_s, "--x", "10"]);
    assert!(ok && swp_run["out"]["y"] == 12, "post-swap run failed: {}", swp_run);

    // -------------------------------------------------------------------------
    // 4. P2-1: `dado refs` separates type vs callable scopes (no cross-kind leakage)
    // -------------------------------------------------------------------------
    let refs_dir = tmp.path().join("p21_refs");
    std::fs::create_dir_all(&refs_dir).unwrap();
    std::fs::write(
        refs_dir.join("lib.dado"),
        r#"
fn Foo(x: int) -> int { x + 1 }
type Bar = enum(X | Y(int))
"#,
    )
    .unwrap();
    std::fs::write(
        refs_dir.join("helper.dado"),
        r#"
use "./lib.dado" { Foo, Bar }
type Foo = enum(A | B(int))
fn Bar(n: int) -> int { n * 2 }

fn use_both(t: Foo, b: Bar) -> int {
  let local_t: Foo = Foo.A
  let x = match t {
    Foo.A => 0,
    Foo.B(k) => k
  }
  let y = match b {
    Bar.X => 1,
    Bar.Y(k) => k
  }
  let _ = local_t
  Foo(x) + Bar(y)
}
"#,
    )
    .unwrap();
    let refs_main = refs_dir.join("main.dado");
    std::fs::write(
        &refs_main,
        r#"
use "./lib.dado" { Foo, Bar }
use "./helper.dado" { use_both }
cell main {
  out { v: int }
  run {
    let b: Bar = Bar.X
    let _ = b
    { v: Foo(3) }
  }
}
"#,
    )
    .unwrap();
    let refs_main_s = refs_main.to_string_lossy().to_string();

    // `Foo` in `main.dado` is ONLY a callable (`lib.dado::Foo`); private `type Foo` in `helper.dado` must NOT appear!
    let (ok, rf_foo) = run_dado(&["refs", &refs_main_s, "Foo"]);
    assert!(ok, "refs Foo failed: {}", rf_foo);
    let foo_arr = rf_foo["refs"].as_array().unwrap();
    assert!(
        !foo_arr.iter().any(|r| r["kind"] == "type_ref" || r["kind"] == "match_pat"),
        "refs Foo leaked private type/match_pat from helper.dado: {}",
        rf_foo
    );
    assert_eq!(
        foo_arr.iter().filter(|r| r["kind"] == "call").count(),
        2,
        "expected exactly 2 calls to Foo (main + helper): {}",
        rf_foo
    );

    // `Bar` in `main.dado` is ONLY a type (`lib.dado::Bar`); private `fn Bar` call in `helper.dado` must NOT appear!
    let (ok, rf_bar) = run_dado(&["refs", &refs_main_s, "Bar"]);
    assert!(ok, "refs Bar failed: {}", rf_bar);
    let bar_arr = rf_bar["refs"].as_array().unwrap();
    assert!(
        !bar_arr.iter().any(|r| r["kind"] == "call" || r["kind"] == "ident_ref"),
        "refs Bar leaked private fn Bar call from helper.dado: {}",
        rf_bar
    );
    assert!(
        bar_arr.iter().any(|r| r["kind"] == "match_pat"),
        "refs Bar missing match_pat hit: {}",
        rf_bar
    );

    // -------------------------------------------------------------------------
    // 5. P2-2: MAT002 & `dado inspect` strip canonical file path prefixes
    // -------------------------------------------------------------------------
    let p22_dir = tmp.path().join("p22_short_name");
    std::fs::create_dir_all(&p22_dir).unwrap();
    std::fs::write(
        p22_dir.join("colors.dado"),
        "type Color = enum(Red | Green | Blue)\n",
    )
    .unwrap();
    let p22_main = p22_dir.join("main.dado");
    std::fs::write(
        &p22_main,
        r#"
use "./colors.dado" { Color }
type Palette = { primary: Color, all: list<Color> }
fn pick(c: Color) -> int {
  match c {
    Color.Red => 1
  }
}
cell main {
  in  { c: Color }
  out { n: int }
  run { { n: pick(c) } }
}
"#,
    )
    .unwrap();
    let p22_main_s = p22_main.to_string_lossy().to_string();

    let (ok_r, mat_r) = run_dado(&["check", &p22_main_s]);
    assert!(!ok_r, "Rust MAT002 should fail: {}", mat_r);
    let m_r = mat_r["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["code"] == "MAT002")
        .expect("missing Rust MAT002");
    let msg_r = m_r["msg"].as_str().unwrap();
    assert!(msg_r.contains("non-exhaustive match on 'Color'"), "bad Rust MAT002 msg: {}", msg_r);
    assert!(!msg_r.contains("::"), "Rust MAT002 leaked canonical prefix: {}", msg_r);

    let (ok_d, mat_d) = run_dado(&["run", &sh_main_s, "--file", &p22_main_s]);
    assert!(ok_d && mat_d["out"]["ok"] == false, "direct selfhost MAT002 should fail: {}", mat_d);
    let m_d = mat_d["out"]["diags"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["code"] == "MAT002")
        .expect("missing direct selfhost MAT002");
    let msg_d = m_d["msg"].as_str().unwrap();
    assert!(msg_d.contains("non-exhaustive match on 'Color'") && !msg_d.contains("::"), "direct selfhost MAT002 msg: {}", msg_d);

    let (ok_i, insp) = run_dado(&["inspect", &p22_main_s, "Palette"]);
    assert!(ok_i, "inspect Palette failed: {}", insp);
    let insp_def = insp["def"].as_str().unwrap();
    assert!(insp_def.contains("Color") && !insp_def.contains("::"), "inspect Palette leaked canonical prefix: {}", insp);

    // -------------------------------------------------------------------------
    // 6. P2-3: selfhost cross-module DUP001 and MOD003 preserve exact `use` line numbers
    // -------------------------------------------------------------------------
    let p23_dir = tmp.path().join("p23_use_lines");
    std::fs::create_dir_all(&p23_dir).unwrap();
    std::fs::write(
        p23_dir.join("a.dado"),
        "type DupTy = int\nfn dup_fn() -> int { 1 }\n",
    )
    .unwrap();
    std::fs::write(
        p23_dir.join("b.dado"),
        "type DupTy = str\nfn dup_fn() -> int { 2 }\n",
    )
    .unwrap();

    let p23_mod003 = p23_dir.join("bad_mod003.dado");
    std::fs::write(
        &p23_mod003,
        "// line 1\n// line 2\n// line 3\nuse \"./a.dado\" { nonexistent_sym }\ncell main { out { x: int } run { { x: 1 } } }\n",
    )
    .unwrap();
    let p23_mod003_s = p23_mod003.to_string_lossy().to_string();

    let (ok_r3, r_m3) = run_dado(&["check", &p23_mod003_s]);
    assert!(!ok_r3);
    let r_m3_line = r_m3["diagnostics"].as_array().unwrap().iter().find(|d| d["code"] == "MOD003").unwrap()["line"].as_u64().unwrap();
    assert_eq!(r_m3_line, 4, "MOD003 line mismatch: {}", r_m3);

    let (ok_d3, d_m3) = run_dado(&["run", &sh_main_s, "--file", &p23_mod003_s]);
    assert!(ok_d3 && d_m3["out"]["ok"] == false);
    let d_m3_line = d_m3["out"]["diags"].as_array().unwrap().iter().find(|d| d["code"] == "MOD003").unwrap()["line"].as_u64().unwrap();
    assert_eq!(d_m3_line, 4, "Direct selfhost MOD003 line mismatch: {}", d_m3);

    let p23_dup = p23_dir.join("bad_dup.dado");
    std::fs::write(
        &p23_dup,
        "// line 1\nuse \"./a.dado\" { dup_fn, DupTy }\n// line 3\n// line 4\nuse \"./b.dado\" { dup_fn }\nuse \"./b.dado\" { DupTy }\ncell main { out { x: int } run { { x: dup_fn() } } }\n",
    )
    .unwrap();
    let p23_dup_s = p23_dup.to_string_lossy().to_string();

    let extract_dup_lines = |arr: &[Value]| -> Vec<u64> {
        let mut lines: Vec<u64> = arr
            .iter()
            .filter(|d| d["code"] == "DUP001")
            .map(|d| d["line"].as_u64().unwrap())
            .collect();
        lines.sort_unstable();
        lines
    };

    let (ok_rd, r_dup) = run_dado(&["check", &p23_dup_s]);
    assert!(!ok_rd);
    assert_eq!(extract_dup_lines(r_dup["diagnostics"].as_array().unwrap()), vec![5, 6], "DUP001 lines: {}", r_dup);

    let (ok_dd, d_dup) = run_dado(&["run", &sh_main_s, "--file", &p23_dup_s]);
    assert!(ok_dd && d_dup["out"]["ok"] == false);
    assert_eq!(extract_dup_lines(d_dup["out"]["diags"].as_array().unwrap()), vec![5, 6], "Direct selfhost DUP001 lines: {}", d_dup);
}

#[test]
fn test_selfhost_precise_span_parity_with_rust() {
    let tmp = tempfile::tempdir().unwrap();

    // 1. Rich single-file program with:
    //    - UTF-8 comments (2-byte, 3-byte CJK, 4-byte emoji) and CRLF line endings
    //    - Top-level type / fn / cell / wire / FieldSpec / caps
    //    - Multiline blocks, nested expressions, chained fields, positional/named/shorthand args
    //    - UTF-8 Chinese strings, raw strings, malformed \u escape, multiline strings
    //    - f-strings with multi-line & nested interpolations (including field access & blocks)
    let span_file = tmp.path().join("span_parity.dado");
    let src = [
        "// 注释: café 中文 🚀",
        "type Rec = { name: str, val: int }",
        "",
        "fn calc(r: Rec, xs: list<int>) -> str {",
        "  let mut acc = r.val + xs[0]",
        "  for n in xs {",
        "    if n > 0 {",
        "      acc = acc + n",
        "    } else if n == 0 {",
        "      continue",
        "    } else {",
        "      break",
        "    }",
        "  }",
        "  let zh = \"你好，世界🚀\"",
        "  let raw_zh = r\"原始\\n中文\"",
        "  let ml = \"第一行",
        "第二行\"[0]",
        "  let tag = match acc {",
        "    0 => \"zero\",",
        "    -1 => \"neg\",",
        "    _ => f\"{zh}:{r.name}:{ {",
        "      let k = acc + 1",
        "      f\"内层={k}\"",
        "    } }\"",
        "  }",
        "  f\"{raw_zh}|{ml}|{tag}\"",
        "}",
        "",
        "fn id_rec(rec: Rec) -> Rec { rec }",
        "",
        "cell worker {",
        "  cap fs.read, env.read",
        "  in  { rec: Rec, nums: list<int> = [1, 2, 3] }",
        "  out { out_s: str, ok: bool }",
        "  run {",
        "    let mut buf = [10]",
        "    buf.push(20)",
        "    let p = buf.pop()",
        "    let _ = p",
        "    let r2 = id_rec((rec))",
        "    let s = calc(r: r2, xs: nums)",
        "    let j = data.from_json<Rec>(\"{\\\"name\\\":\\\"a\\\",\\\"val\\\":1}\")?",
        "    { out_s: f\"{s}-{j.name}\", ok: true }",
        "  }",
        "}",
        "",
        "wire entry {",
        "  in  { rec: Rec }",
        "  out { out_s: str, ok: bool }",
        "  worker(rec:, nums: [1, 2])?",
        "}",
        "",
    ]
    .join("\r\n");
    std::fs::write(&span_file, &src).unwrap();
    let span_s = span_file.to_string_lossy().to_string();

    let (ok_s, ast_s) = run_dado(&["ast", &span_s, "--entry-only"]);
    assert!(ok_s, "dado ast failed: {}", ast_s);

    // Spot-check key Span fields explicitly to prove non-zero real offsets/cols/lens:
    // Line 2: `type Rec = ...` (after `// 注释: café 中文 🚀\r\n`, which is 30 UTF-8 bytes)
    let ty_span = &ast_s["types"][0]["span"];
    assert_eq!(ty_span["line"], 2);
    assert_eq!(ty_span["col"], 1);
    assert_eq!(ty_span["offset"], 30);
    assert_eq!(ty_span["offset"], src.find("type Rec").unwrap());
    assert_eq!(ty_span["len"], 4);

    // `let zh = "你好，世界🚀"` -> UTF-8 byte length of `"你好，世界🚀"` is 1 + 5*3 + 4 + 1 = 21 bytes
    let fn_stmts = ast_s["fns"][0]["body"]["stmts"].as_array().unwrap();
    let zh_val_span = &fn_stmts[2]["Let"]["value"]["span"];
    assert_eq!(zh_val_span["line"], 15);
    assert_eq!(zh_val_span["col"], 12);
    assert_eq!(zh_val_span["len"], 21);

    // Chained field `r.val` in `let mut acc = r.val + xs[0]` has merged len = 5 ("r.val")
    let acc_lhs_span = &fn_stmts[0]["Let"]["value"]["kind"]["Binary"]["left"]["span"];
    assert_eq!(acc_lhs_span["line"], 5);
    assert_eq!(acc_lhs_span["col"], 17);
    assert_eq!(acc_lhs_span["len"], 5);

    // f-string interpolation on line 22 (`r.name`) and nested block (`let k = acc + 1` on line 23)
    let match_arms = fn_stmts[5]["Let"]["value"]["kind"]["Match"]["arms"]
        .as_array()
        .unwrap();
    let fstr_parts = match_arms[2]["body"]["kind"]["FStr"].as_array().unwrap();
    // fstr_parts: [Expr(zh), Lit(":"), Expr(r.name), Lit(":"), Expr(Block{let k ...})]
    let r_name_span = &fstr_parts[2]["Expr"]["span"];
    assert_eq!(r_name_span["line"], 22);
    assert_eq!(r_name_span["len"], 6);
    let inner_let_span = &fstr_parts[4]["Expr"]["kind"]["Block"]["stmts"][0]["Let"]["span"];
    assert_eq!(inner_let_span["line"], 23);
    assert_eq!(inner_let_span["len"], 3);

    // 2. Selfhost diagnostic col precision: syntax error column preserved by CLI
    let bad_syn = tmp.path().join("bad_syn_col.dado");
    std::fs::write(&bad_syn, "fn f() -> int {\n  let x = @\n  x\n}\n").unwrap();
    let bad_s = bad_syn.to_string_lossy().to_string();
    let (ok_bs, res_bs) = run_dado(&["check", &bad_s]);
    assert!(!ok_bs);
    assert_eq!(res_bs["diagnostics"][0]["line"], 2);
    assert_eq!(res_bs["diagnostics"][0]["col"], 11);
}

#[test]
fn test_v05_selfhost_ide_map_def_refs_inspect_parity() {
    let tmp = tempfile::tempdir().unwrap();
    let proj = tmp.path().join("ide_proj");
    std::fs::create_dir_all(&proj).unwrap();

    let lib_p = proj.join("lib.dado");
    let helper_p = proj.join("helper.dado");
    let main_p = proj.join("main.dado");

    std::fs::write(
        &lib_p,
        r#"type Expr = enum(
  | Int(int)
  | Add({ left: Expr, right: Expr })
  | Empty
)

type Palette = { primary: Expr, accent: str }
type Bar = { v: int }

fn Foo(x: int) -> int {
  x + 1
}

fn idx_fn() -> int {
  0
}

cell worker {
  cap fs.read
  in  { src: path, limit: int = 10 }
  out { ok: bool, count: int }
  run {
    let exists = fs.exists(src)
    { ok: exists, count: Foo(limit) }
  }
}
"#,
    )
    .unwrap();

    // Private same-named `type Foo` (TaggedEnum) and private `fn Bar` collide by name ONLY,
    // NEVER by lexical scope! Also exercises nested mutable path index, Pop, Remove, and Slice.
    std::fs::write(
        &helper_p,
        r#"use "./lib.dado" { idx_fn }

type Foo = enum(A | B)

fn Bar(n: int) -> int {
  n * 2
}

fn use_private(f: Foo) -> int {
  let k = match f {
    Foo.A => Bar(3),
    Foo.B => Bar(5)
  }
  k
}

cell helper_cell {
  in  { seed: int }
  out { total: int }
  run {
    let mut box = { items: [10, 20, 30], nested: [[1, 2]], tbl: { a: 7 } }
    box.items[idx_fn()] = seed
    let popped = box.nested[idx_fn()].pop()
    let removed = box.tbl.remove("a")
    let sl = box.items[idx_fn()..]
    let p_val = use_private(Foo.A)
    { total: sl[0] + (popped ?? 0) + (removed ?? 0) + p_val }
  }
}
"#,
    )
    .unwrap();

    std::fs::write(
        &main_p,
        r#"use "./lib.dado" { Expr, Palette, Bar, Foo, idx_fn, worker }
use "./helper.dado" { helper_cell }

fn eval_expr(e: Expr, b: Bar) -> int {
  match e {
    Expr.Int(n) => Foo(n) + b.v,
    Expr.Add(pair) => eval_expr(pair.left, b) + eval_expr(pair.right, b),
    Expr.Empty => idx_fn()
  }
}

fn mk_palette(v: int) -> Palette {
  let e = if v > 0 { Expr.Int(v) } else { Expr.Empty }
  { primary: e, accent: "teal" }
}

wire app {
  in  { src: path, seed: int = 5 }
  out { ok: bool, score: int }
  let w = worker(src:, limit: seed)?
  let h = helper_cell(seed:)?
  let pal = mk_palette(h.total)
  let score = eval_expr(pal.primary, { v: w.count })
  { ok: w.ok, score: }
}
"#,
    )
    .unwrap();

    let main_s = main_p.to_string_lossy().to_string();
    let basename_of = |v: &Value| -> String {
        let s = v.as_str().unwrap_or("");
        std::path::Path::new(s)
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| s.to_string())
    };

    // 1. `dado map`
    let (ok_ms, map_s) = run_dado(&["map", &main_s]);
    assert!(ok_ms, "map failed: {}", map_s);
    assert_eq!(map_s["entry"], "app");
    assert_eq!(map_s["kind"], "wire");

    // 2. `dado def`: TaggedEnum variant, cell, cell_in, wire_in, type, fn + accurate `col`!
    for sym in ["Expr.Int", "Expr.Empty", "worker", "worker.src", "app.seed", "Palette", "Foo"] {
        let (ok_ds, def_s) = run_dado(&["def", &main_s, sym]);
        assert!(ok_ds, "def {} failed: {}", sym, def_s);
        assert_eq!(def_s["ok"], true);
        assert_eq!(def_s["symbol"], sym);
        assert!(def_s["count"].as_u64().unwrap_or(0) >= 1, "def count empty for {}", sym);

        let arr_s = def_s["defs"].as_array().unwrap();
        for ds in arr_s {
            assert!(ds["line"].as_u64().unwrap_or(0) >= 1, "def missing line: {}", ds);
            assert!(ds["col"].as_u64().unwrap_or(0) >= 1, "def must report col >= 1: {}", ds);
        }
    }

    // 3. `dado refs`: module-scoped refs for callable `Foo`, type `Bar`, TaggedEnum `Expr`, nested path `idx_fn`!
    for sym in ["Foo", "Bar", "Expr", "idx_fn"] {
        let (ok_rs, refs_s) = run_dado(&["refs", &main_s, sym]);
        assert!(ok_rs, "refs {} failed: {}", sym, refs_s);
        assert!(refs_s["count"].as_u64().unwrap_or(0) >= 1, "refs empty for {}: {}", sym, refs_s);

        let ns: Vec<(String, u64, String, String)> = refs_s["refs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                (
                    basename_of(&r["file"]),
                    r["line"].as_u64().unwrap(),
                    r["context"].as_str().unwrap().to_string(),
                    r["kind"].as_str().unwrap().to_string(),
                )
            })
            .collect();

        if sym == "Foo" {
            // Private `type Foo` & `match_pat` in helper.dado MUST NOT leak into callable `Foo` refs!
            assert!(!ns.iter().any(|(_, _, _, k)| k == "type_ref" || k == "match_pat"), "Foo leaked private type refs: {:?}", ns);
            assert!(ns.iter().any(|(_, _, _, k)| k == "call"));
        } else if sym == "Bar" {
            // Private `fn Bar` call in helper.dado MUST NOT leak into type `Bar` refs!
            assert!(!ns.iter().any(|(_, _, _, k)| k == "call" || k == "ident_ref"), "Bar leaked private fn refs: {:?}", ns);
            assert!(ns.iter().any(|(_, _, _, k)| k == "type_ref"));
        } else if sym == "Expr" {
            assert!(ns.iter().any(|(_, _, _, k)| k == "match_pat"), "Expr missing match_pat: {:?}", ns);
            assert!(ns.iter().any(|(_, _, _, k)| k == "type_ref"), "Expr missing type_ref: {:?}", ns);
        } else if sym == "idx_fn" {
            // Nested mutable path index, Pop path index, Slice start, and direct call in main.dado
            assert!(ns.iter().filter(|(f, _, _, k)| f == "helper.dado" && k == "call").count() >= 3, "idx_fn missing nested path/pop/slice refs: {:?}", ns);
        }
    }

    // 4. `dado inspect`: cell, wire, type (no `::` leak!), fn, builtin cap_op, and IDE_NOT_FOUND!
    for (sym, want_kind) in [("worker", "cell"), ("app", "wire"), ("Palette", "type"), ("Foo", "type"), ("idx_fn", "fn"), ("fs.write", "cap_op")] {
        let (ok_is, ins_s) = run_dado(&["inspect", &main_s, sym]);
        assert!(ok_is, "inspect {} failed: {}", sym, ins_s);
        assert_eq!(ins_s["ok"], true);
        assert_eq!(ins_s["kind"], want_kind);
        match want_kind {
            "cell" => {
                assert!(ins_s["line"].as_u64().unwrap_or(0) >= 1);
                assert!(ins_s["in"].is_array() && ins_s["out"].is_array());
            }
            "wire" => {
                assert!(ins_s["line"].as_u64().unwrap_or(0) >= 1);
                assert!(ins_s["in"].is_array() && ins_s["out"].is_array());
            }
            "type" => {
                let def_str = ins_s["def"].as_str().unwrap();
                assert!(!def_str.contains("::"), "inspect type leaked canonical prefix: {}", def_str);
                assert!(ins_s["line"].as_u64().unwrap_or(0) >= 1);
            }
            "fn" => {
                assert!(ins_s["params"].is_array());
                assert!(ins_s["line"].as_u64().unwrap_or(0) >= 1);
            }
            "cap_op" => {
                assert_eq!(ins_s["name"], "fs.write");
                assert_eq!(ins_s["cap"], "fs.write");
            }
            other => panic!("unexpected inspect kind: {}", other),
        }
    }

    let (ok_ns, nf_s) = run_dado(&["inspect", &main_s, "no_such_symbol"]);
    assert!(!ok_ns);
    assert_eq!(nf_s["code"], "IDE_NOT_FOUND");

    // 5. Pure `fn` unit tests on `selfhost/cells/index.dado` & `selfhost/cells/query.dado` via `dado test --fn`!
    let index_dado = workspace_root().join("selfhost/cells/index.dado");
    let index_s = index_dado.to_string_lossy().to_string();
    let query_dado = workspace_root().join("selfhost/cells/query.dado");
    let query_s = query_dado.to_string_lossy().to_string();

    let (ok_t1, t1) = run_dado(&[
        "test",
        &index_s,
        "--fn",
        "strip_canon_prefix",
        "--args",
        r#"["C:/proj/lib.dado::Expr"]"#,
        "--expect",
        r#""Expr""#,
    ]);
    assert!(ok_t1, "index.dado strip_canon_prefix unit test failed: {}", t1);

    let (ok_t2, t2) = run_dado(&[
        "test",
        &index_s,
        "--fn",
        "display_compact_ty",
        "--args",
        r#"[{"Map":[{"Str":false},{"List":{"Named":"a/b.dado::Item"}}]}]"#,
        "--expect",
        r#""map<str,list<Item>>""#,
    ]);
    assert!(ok_t2, "index.dado display_compact_ty unit test failed: {}", t2);

    let (ok_t3, t3) = run_dado(&[
        "test",
        &query_s,
        "--fn",
        "parse_ide_action",
        "--args",
        r#"["refs","Expr"]"#,
        "--expect",
        r#"{"Refs":"Expr"}"#,
    ]);
    assert!(ok_t3, "query.dado parse_ide_action unit test failed: {}", t3);

    let (ok_t4, t4) = run_dado(&[
        "test",
        &query_s,
        "--fn",
        "lookup_std_op_spec",
        "--args",
        r#"["fs","write"]"#,
    ]);
    assert!(ok_t4 && t4["out"]["effect"] == "write" && t4["out"]["cap"] == "fs.write", "lookup_std_op_spec failed: {}", t4);
}

#[test]
fn test_v05_contextual_keywords_and_selfhost_tier1_repairs() {
    let tmp = tempfile::tempdir().unwrap();

    // 1. Contextual keywords (`out`, `cap`, `run`, `cell`, `wire`) freely usable as identifiers
    //    while preserving structural `cell`/`wire`/`in`/`out`/`cap`/`run` headers!
    let ctx_p = tmp.path().join("ctx_keywords.dado");
    let ctx_src = r#"
type Wrap = enum(Val(int) | Empty)
type CtxRec = { out: list<int>, cap: int, run: str, cell: int, wire: int }

fn run(out: int, cell: int, wire: int) -> int {
  let mut cap = out + cell + wire
  for out in [1, 2] {
    cap = cap + out
  }
  let add = (out, cap) => out + cap
  let v = match Wrap.Val(add(cap, 0)) {
    Wrap.Val(run) => run,
    Wrap.Empty => 0
  }
  v
}

cell worker {
  cap env.read
  in  { cap: int = 10 }
  out { out: list<int>, cap: int, run: str, popped: int?, field_out: int }
  run {
    let mut out = []
    out.push(1)
    out.push(2)
    let popped = out.pop()
    let mut p = { out: 5, cap: }
    p.out = p.out + run(out: 3, cell: 4, wire: 5)
    let _os = env.os()
    { out:, cap: 1, run: "ok", popped:, field_out: p.out }
  }
}

wire main_wire {
  in  { cap: int = 10 }
  out { out: list<int>, cap: int, run: str, popped: int?, field_out: int }
  let res = worker(cap:)?
  let mut out = res.out
  out.push(99)
  let rec: CtxRec = { out:, cap: res.cap, run: res.run, cell: 1, wire: 2 }
  { out: rec.out, cap: rec.cap, run: rec.run, popped: res.popped, field_out: res.field_out }
}
"#;
    std::fs::write(&ctx_p, ctx_src).unwrap();
    let ctx_s = ctx_p.to_string_lossy().to_string();

    let (ok_c, chk) = run_dado(&["check", &ctx_s]);
    assert!(ok_c, "contextual keywords check failed: {}", chk);
    assert!(chk["repairs"].as_array().unwrap().is_empty(), "expected 0 repairs: {}", chk);

    let (ok_r, run) = run_dado(&["run", &ctx_s]);
    assert!(ok_r, "contextual keywords run failed: {}", run);
    assert!(run.get("repairs").is_none(), "expected no repairs on run: {}", run);
    assert_eq!(run["out"]["out"], serde_json::json!([1, 99]));
    assert_eq!(run["out"]["cap"], 1);
    assert_eq!(run["out"]["run"], "ok");
    assert_eq!(run["out"]["popped"], 2);
    assert_eq!(run["out"]["field_out"], 20);

    // 2. Full Tier-1 auto-repair coverage!
    let victim_s = tmp.path().join("victim_selfhost.txt");
    std::fs::write(&victim_s, "bye").unwrap();

    let t1_p = tmp.path().join("tier1_all.dado");
    let t1_src = r#"# Python comment reflex
def helper(s: str) -> bool {
  const trimmed = txt.trm(text: s);
  var ok_hit = txt.includes(text: trimmed, sub: 'da') and not False;
  if ok_hit or False {
    return True;
  } elif False {
    return False;
  } else {
    return False;
  }
}

cel worker {
  cap fs.del
  in  { target: path, tag: str = 'dado' }
  out { count: int, hit: bool, deleted: bool, extra: int, opt: int? }
  run {
    let mut xs = [1];
    xs.append(2);
    val n = len(xs);
    z = 40 + n;
    let opt: int? = null;
    let deleted = fs.remove(path: target)?;
    return { count: n, hit: helper(tag), deleted:, extra: z, opt: };
  }
}

wire main_entry {
  in  { target: path }
  out { count: int, hit: bool, deleted: bool, extra: int, opt: int? }
  run {
    worker(target:)?
  }
}
"#;
    std::fs::write(&t1_p, t1_src).unwrap();
    let t1_s = t1_p.to_string_lossy().to_string();

    let (ok_cs, chk_s) = run_dado(&["check", &t1_s]);
    assert!(ok_cs, "tier1 check failed: {}", chk_s);
    assert_eq!(chk_s["frontend"], "selfhost");
    let reps: Vec<&str> = chk_s["repairs"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    for needle in [
        "#->//",
        ";->",
        "'...'->\"...\"",
        "def->fn",
        "cel->cell",
        "const->let",
        "var->let",
        "val->let",
        "return->ret",
        "and->&&",
        "or->||",
        "not->!",
        "True->true",
        "False->false",
        "elif->else if",
        "null->none",
        "len(x)->x.len",
        "xs.append(...)->xs.push(...)",
        "z=->let z=",
        "run{...}->...",
        "txt.trm->txt.trim",
        "txt.includes->txt.contains",
        "fs.remove->fs.del",
    ] {
        assert!(
            reps.iter().any(|r| r.contains(needle)),
            "missing repair '{}' in {:?}",
            needle,
            reps
        );
    }

    let (ok_rs, run_s) = run_dado(&["run", &t1_s, "--target", &victim_s.to_string_lossy()]);
    assert!(ok_rs, "tier1 run failed: {}", run_s);
    assert_eq!(run_s["out"]["count"], 2);
    assert_eq!(run_s["out"]["hit"], true);
    assert_eq!(run_s["out"]["deleted"], true);
    assert_eq!(run_s["out"]["extra"], 42);
    assert_eq!(run_s["out"]["opt"], serde_json::Value::Null);
    assert!(!victim_s.exists());

    // In-memory only: disk source MUST remain untouched!
    assert_eq!(std::fs::read_to_string(&t1_p).unwrap(), t1_src);

    // 3. Security guardrails MUST remain airtight:
    //    3a. `--write-fix` is strictly forbidden!
    let (ok_wf, wf_res) = run_dado(&["run", &t1_s, "--write-fix"]);
    assert!(!ok_wf && wf_res["code"] == "CLI_ARG", "--write-fix must be rejected: {}", wf_res);
    assert_eq!(std::fs::read_to_string(&t1_p).unwrap(), t1_src);

    //    3b. Undeclared `cap fs.del` on repaired `fs.remove` MUST fail `CAP001` (never auto-add cap)!
    let safe_file = tmp.path().join("must_survive.txt");
    std::fs::write(&safe_file, "keep").unwrap();
    let nocap_p = tmp.path().join("nocap_remove.dado");
    std::fs::write(
        &nocap_p,
        "cell c {\n  in  { target: path }\n  out { ok: bool }\n  run { { ok: fs.remove(path: target)? } }\n}\n",
    )
    .unwrap();
    let nocap_s = nocap_p.to_string_lossy().to_string();

    let (ok_nc_chk, nc_chk) = run_dado(&["check", &nocap_s]);
    assert!(!ok_nc_chk, "missing cap fs.del must fail check: {}", nc_chk);
    assert_eq!(nc_chk["diagnostics"][0]["code"], "CAP001");
    assert!(nc_chk["repairs"].to_string().contains("fs.remove->fs.del"));

    let (ok_nc_run, nc_run) = run_dado(&[
        "run",
        &nocap_s,
        "--target",
        &safe_file.to_string_lossy(),
    ]);
    assert!(!ok_nc_run, "missing cap fs.del must fail run: {}", nc_run);
    assert_eq!(nc_run["code"], "CAP001");
    assert!(safe_file.exists(), "file must not be deleted when CAP001 fails");

    // 4. Direct selfhost_compile with `--allow_repairs=false` strictly rejects Tier-1 syntax!
    let selfhost_main = workspace_root().join("selfhost/main.dado").to_string_lossy().to_string();
    let (ok_strict, strict_res) = run_dado(&[
        "run",
        &selfhost_main,
        "--file",
        &t1_s,
        "--allow_repairs",
        "false",
    ]);
    assert!(ok_strict, "selfhost_compile strict invocation faulted: {}", strict_res);
    assert_eq!(strict_res["out"]["ok"], false);
    assert!(strict_res["out"]["repairs"].as_array().unwrap().is_empty());
}

#[test]
fn test_v05_spec_audit_regression_guards() {
    let tmp = tempfile::tempdir().unwrap();

    // ---------------- P0-1: `@pkg` symlink/junction escape blocked as MOD004 in selfhost check & map ----------------
    {
        let outside = tmp.path().join("outside_secret");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(
            outside.join("secret.dado"),
            "cell leaked_secret_cell { out { s: str } run { { s: \"TOP_SECRET_MARKER_XYZ\" } } }\n",
        )
        .unwrap();
        std::fs::write(
            outside.join("broken.dado"),
            "fn bad( { \"TOP_SECRET_ERR_LEAK\"\n",
        )
        .unwrap();

        let proj = tmp.path().join("pkg_proj");
        let pkg_dir = proj.join("vendor").join("pkg");
        std::fs::create_dir_all(&pkg_dir).unwrap();
        std::fs::write(
            proj.join("dado.toml"),
            "[project]\nname = \"pkg_proj\"\nentry = \"main.dado\"\n\n[packages]\npkg = { path = \"./vendor/pkg\" }\n",
        )
        .unwrap();

        let link_path = pkg_dir.join("escape");
        #[cfg(windows)]
        let linked = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link_path)
            .arg(&outside)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(&outside, &link_path).is_ok();

        assert!(linked, "failed to create test symlink/junction for @pkg containment check");

        let main_good_escape = proj.join("main_escape.dado");
        std::fs::write(
            &main_good_escape,
            "use \"@pkg/escape/secret.dado\" { leaked_secret_cell }\nwire entry { out { s: str } leaked_secret_cell()? }\n",
        )
        .unwrap();
        let main_esc_s = main_good_escape.to_string_lossy().to_string();

        for subcmd in ["check", "map"] {
            let (ok, res) = run_dado(&[subcmd, &main_esc_s]);
            assert!(!ok, "dado {} must block @pkg escape: {}", subcmd, res);
            let txt = res.to_string();
            assert!(!txt.contains("leaked_secret_cell") && !txt.contains("TOP_SECRET_MARKER_XYZ"),
                "dado {} leaked outside @pkg symbol: {}", subcmd, res);
            let diags = res["diagnostics"].as_array().expect("expected diagnostics array");
            assert!(
                diags.iter().any(|d| d["code"] == "MOD004"),
                "expected MOD004 in dado {}: {}",
                subcmd,
                res
            );
        }

        let main_broken_escape = proj.join("main_broken_escape.dado");
        std::fs::write(
            &main_broken_escape,
            "use \"@pkg/escape/broken.dado\" { bad }\nwire entry { out { x: int } { x: 1 } }\n",
        )
        .unwrap();
        let main_brk_s = main_broken_escape.to_string_lossy().to_string();
        let (ok_brk, res_brk) = run_dado(&["check", &main_brk_s]);
        assert!(!ok_brk, "broken @pkg escape must fail: {}", res_brk);
        assert!(
            !res_brk.to_string().contains("TOP_SECRET_ERR_LEAK"),
            "diagnostic oracle leaked secret content: {}",
            res_brk
        );
        assert!(
            res_brk["diagnostics"]
                .as_array()
                .unwrap()
                .iter()
                .any(|d| d["code"] == "MOD004"),
            "expected MOD004 for broken @pkg escape: {}",
            res_brk
        );
    }

    // ---------------- P0-2: `dado inspect ... @<file>` & `"none"`/`"null"` ----------------
    {
        let secret_file = tmp.path().join("secret_ini.txt");
        std::fs::write(&secret_file, "SUPER_SECRET_LOCAL_FILE_PAYLOAD_999").unwrap();
        let sample = tmp.path().join("ide_target.dado");
        std::fs::write(
            &sample,
            "type Boxed = { v: int }\nfn helper(x: int) -> int { x + 1 }\ncell c { in { x: int } out { y: int } run { { y: helper(x) } } }\n",
        )
        .unwrap();
        let sample_s = sample.to_string_lossy().to_string();
        let at_sym = format!("@{}", secret_file.to_string_lossy());

        let (ok_at, res_at) = run_dado(&["inspect", &sample_s, &at_sym]);
        assert!(!ok_at, "@file symbol should not resolve: {}", res_at);
        assert_eq!(res_at["code"], "IDE_NOT_FOUND");
        assert_eq!(res_at["symbol"], at_sym);
        assert!(
            !res_at.to_string().contains("SUPER_SECRET_LOCAL_FILE_PAYLOAD_999"),
            "P0-2 regression: inspect @file leaked local file contents: {}",
            res_at
        );

        for kw_sym in ["none", "null"] {
            let (ok_kw, res_kw) = run_dado(&["inspect", &sample_s, kw_sym]);
            assert!(!ok_kw);
            assert_eq!(res_kw["code"], "IDE_NOT_FOUND");
            assert_eq!(res_kw["symbol"], kw_sym, "symbol '{}' was coerced!", kw_sym);
        }

        // ---------------- P2-4: `dado def` col & `dado inspect` type/fn file+line + version 0.7.0 ----------------
        for sym in ["Boxed", "helper", "c", "c.x"] {
            let (ok_ds, def_s) = run_dado(&["def", &sample_s, sym]);
            assert!(ok_ds, "def {} failed: {}", sym, def_s);
            assert!(def_s["defs"][0]["col"].as_u64().unwrap_or(0) >= 1);
        }
        for sym in ["Boxed", "helper"] {
            let (ok_is, ins_s) = run_dado(&["inspect", &sample_s, sym]);
            assert!(ok_is, "inspect {} failed: {}", sym, ins_s);
            assert!(ins_s["line"].as_u64().unwrap_or(0) >= 1);
            assert!(ins_s["file"].as_str().unwrap_or("").ends_with("ide_target.dado"));
        }

        let (ok_h, help_v) = run_dado(&["--help"]);
        assert!(ok_h);
        assert_eq!(help_v["version"], "0.10.0");
        assert!(help_v["commands"]["bootstrap"].is_string());
    }

    // ---------------- P0-3: malformed sources in selfhost parser emit SYN002, never VM crash ----------------
    {
        let bad_cases = [
            ("bad_cap_num.dado", "cell c { cap fs.123\n run { {} } }\n"),
            ("bad_field_num.dado", "cell c { in { 123: int } run { {} } }\n"),
            ("bad_let_num.dado", "fn f() -> int { let 123 = 1\n 1 }\n"),
            ("bad_for_num.dado", "fn f() -> int { for 123 in [1] { 1 }\n 1 }\n"),
            ("bad_match_num.dado", "fn f(x: any) -> int { match x { ok(123) => 1, err(456) => 2, some(789) => 3, _ => 0 } }\n"),
        ];
        for (fname, src) in bad_cases {
            let p = tmp.path().join(fname);
            std::fs::write(&p, src).unwrap();
            let ps = p.to_string_lossy().to_string();
            let (ok, res) = run_dado(&["check", &ps]);
            assert!(!ok, "{} should fail check: {}", fname, res);
            assert!(res.get("diagnostics").is_some(), "{} crashed VM instead of diagnostics: {}", fname, res);
            let diags = res["diagnostics"].as_array().unwrap();
            assert!(
                diags.iter().any(|d| d["code"] == "SYN002"),
                "{} expected SYN002, got: {}",
                fname,
                res
            );
        }
    }

    // ---------------- P1-1: `wire` body multiline `out\n{ y: out }` not hijacked as header ----------------
    {
        let w_p = tmp.path().join("wire_multiline_out.dado");
        std::fs::write(
            &w_p,
            "wire w {\n  in  { out: int = 7 }\n  out { y: int }\n  out\n  { y: out }\n}\n",
        )
        .unwrap();
        let w_s = w_p.to_string_lossy().to_string();
        let (ok_c, chk) = run_dado(&["check", &w_s]);
        assert!(ok_c, "wire multiline out check failed: {}", chk);
        assert!(chk["repairs"].as_array().unwrap().is_empty());
        let (ok_r, run) = run_dado(&["run", &w_s]);
        assert!(ok_r, "wire multiline out run failed: {}", run);
        assert_eq!(run["out"]["y"], 7);
    }

    // ---------------- P1-2: semantic diagnostic `col` precision ----------------
    {
        let sem_p = tmp.path().join("sem_col_parity.dado");
        std::fs::write(
            &sem_p,
            "fn f() -> int {\n  let a = unknown_xyz\n  a\n}\n",
        )
        .unwrap();
        let sem_s = sem_p.to_string_lossy().to_string();
        let (ok_s, ds) = run_dado(&["check", &sem_s]);
        assert!(!ok_s);
        assert_eq!(ds["diagnostics"][0]["code"], "NAM001");
        assert_eq!(ds["diagnostics"][0]["line"], 2);
        assert_eq!(ds["diagnostics"][0]["col"], 11);
    }

    // ---------------- P1-3: multiline string `start_line` + f-string interpolation col/offset ----------------
    {
        let ml_p = tmp.path().join("ml_fstr_spans.dado");
        std::fs::write(
            &ml_p,
            "fn f() -> str { f\"hi {missing_var}\" }\nfn g() -> str {\n  let s = \"lineA\nlineB\"\n  s\n}\n",
        )
        .unwrap();
        let ml_s = ml_p.to_string_lossy().to_string();
        let (ok_s, ds) = run_dado(&["check", &ml_s]);
        assert!(!ok_s);
        assert_eq!(ds["diagnostics"][0]["code"], "NAM001");
        assert_eq!(ds["diagnostics"][0]["line"], 1);
        // `fn f() -> str { f"hi {missing_var}" }` -> `missing_var` starts at col 23 (1-based)
        assert_eq!(ds["diagnostics"][0]["col"], 23);

        // Verify multiline string AST span reports start_line = 2
        let ml_ok = tmp.path().join("ml_str_ok.dado");
        std::fs::write(&ml_ok, "fn g() -> str {\n  let s = \"lineA\nlineB\"\n  s\n}\n").unwrap();
        let ml_ok_s = ml_ok.to_string_lossy().to_string();
        let (ok_as, as_v) = run_dado(&["ast", &ml_ok_s, "--entry-only"]);
        assert!(ok_as);
        assert_eq!(as_v["fns"][0]["body"]["stmts"][0]["Let"]["value"]["span"]["line"], 2);
    }

    // ---------------- P1-4: local `data`/`txt` shadowing + same-line std rewrite no collision ----------------
    {
        let sh_p = tmp.path().join("pack_shadow.dado");
        std::fs::write(
            &sh_p,
            "cell c {\n  out { a: int, b: str, d: str }\n  run {\n    let data = { parse: x => x + 1 }\n    let a = data.parse(41)\n    let pair = [txt.trm(\" ok \"), (txt => txt.trm(\"kept\"))({ trm: s => s })]\n    { a:, b: pair[0], d: pair[1] }\n  }\n}\n",
        )
        .unwrap();
        let sh_s = sh_p.to_string_lossy().to_string();
        let (ok_c, chk) = run_dado(&["check", &sh_s]);
        assert!(ok_c, "pack shadow check failed: {}", chk);
        let (ok_r, run) = run_dado(&["run", &sh_s]);
        assert!(ok_r, "pack shadow run failed: {}", run);
        assert_eq!(run["out"]["a"], 42);
        assert_eq!(run["out"]["b"], "ok");
        assert_eq!(run["out"]["d"], "kept");
    }

    // ---------------- P1-5 & P2-3: local `and`/`or`/`len` not hijacked by Tier-1 reflexes ----------------
    {
        let lv_p = tmp.path().join("local_or_len.dado");
        std::fs::write(
            &lv_p,
            "cell c {\n  in  { flag: bool = true }\n  out { b: bool, n: int }\n  run {\n    let mut or = false\n    if flag {\n      or = true\n    }\n    let and = 1\n    let len = x => x + 10\n    and\n    { b: or, n: len(5) }\n  }\n}\n",
        )
        .unwrap();
        let lv_s = lv_p.to_string_lossy().to_string();
        let (ok_c, chk) = run_dado(&["check", &lv_s]);
        assert!(ok_c, "local or/and/len check failed: {}", chk);
        assert!(chk["repairs"].as_array().unwrap().is_empty(), "expected 0 repairs: {}", chk);
        let (ok_r, run) = run_dado(&["run", &lv_s]);
        assert!(ok_r, "local or/and/len run failed: {}", run);
        assert_eq!(run["out"]["b"], true);
        assert_eq!(run["out"]["n"], 15);
    }

    // ---------------- P1-6 & P2-1: empty `cap` & nameless `cell`/`wire` emit SYN002 ----------------
    {
        let empty_cap = tmp.path().join("empty_cap.dado");
        std::fs::write(
            &empty_cap,
            "cell c {\n  cap\n  in  { x: int }\n  out { y: int }\n  run { { y: x } }\n}\n",
        )
        .unwrap();
        let empty_cap_s = empty_cap.to_string_lossy().to_string();
        let (ok, res) = run_dado(&["check", &empty_cap_s]);
        assert!(!ok, "empty cap must fail: {}", res);
        assert_eq!(res["diagnostics"][0]["code"], "SYN002");

        for (fname, src) in [
            ("nameless_cell.dado", "cell {\n  run { {} }\n}\n"),
            ("nameless_wire.dado", "wire {\n  {}\n}\n"),
        ] {
            let np = tmp.path().join(fname);
            std::fs::write(&np, src).unwrap();
            let ns = np.to_string_lossy().to_string();
            let (ok, res) = run_dado(&["check", &ns]);
            assert!(!ok, "{} must fail: {}", fname, res);
            assert_eq!(res["diagnostics"][0]["code"], "SYN002", "{}: {}", fname, res);
        }
    }

    // ---------------- P2-2: sidecar allows contextual keyword op names (`run`, `out`, `cap`, `cell`, `wire`) ----------------
    {
        use dado_cli::runtime::{SidecarManifest, SidecarOpManifest, validate_sidecar_manifest};
        use dado_lang::abi::EffectTag;
        let ops: Vec<SidecarOpManifest> = ["run", "out", "cap", "cell", "wire"]
            .into_iter()
            .map(|op_name| SidecarOpManifest {
                op: op_name.into(),
                cap: Some("custom.exec".into()),
                effect: EffectTag::Exec,
                params: vec!["input".into()],
                optional_params: vec![],
                pipe_param: Some("input".into()),
                fallible: true,
                sig_doc: format!("custom.{}(input: str) -> str!", op_name),
                timeout_ms: Some(5000),
            })
            .collect();
        let manifest = SidecarManifest { pack: "custom".into(), ops };
        let validated = validate_sidecar_manifest(&manifest, Some("custom"));
        assert!(validated.is_ok(), "sidecar must allow contextual keyword ops: {:?}", validated);
        assert_eq!(validated.unwrap().len(), 5);
    }
}

#[test]
fn test_v05_selfhost_refactor_rename_and_swap_parity() {
    let tmp = tempfile::tempdir().unwrap();
    let basename_of = |v: &Value| -> String {
        let s = v.as_str().unwrap_or("");
        std::path::Path::new(s)
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| s.to_string())
    };
    let norm_rename_files = |v: &Value| -> Vec<(String, u64)> {
        let mut out: Vec<(String, u64)> = v["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| (basename_of(&f["file"]), f["edits"].as_u64().unwrap()))
            .collect();
        out.sort();
        out
    };

    // =========================================================================
    // 1. Cross-file `refactor rename`: preview & apply parity, module isolation,
    //    TaggedEnum + MatchPat::Variant, nested mut path / pop / remove / slice,
    //    REF001 (hard kw rejected, contextual `out`/`run` allowed), REF002/003/004
    // =========================================================================
    {
        let ren_dir = tmp.path().join("rename_proj");
        std::fs::create_dir_all(&ren_dir).unwrap();

        let types_p = ren_dir.join("types.dado");
        let lib_p = ren_dir.join("lib.dado");
        let priv_p = ren_dir.join("private_mod.dado");
        let other_p = ren_dir.join("other_mod.dado");
        let main_p = ren_dir.join("main.dado");

        std::fs::write(
            &types_p,
            "type Expr = enum(\n  | Num(int)\n  | Add({ left: Expr, right: Expr })\n  | Zero\n)\n",
        )
        .unwrap();

        std::fs::write(
            &lib_p,
            r#"use "./types.dado" { Expr }

fn helper(x: int) -> int {
  x + 10
}

fn idx_fn() -> int {
  0
}

cell mk_expr {
  in  { n: int }
  out { node: Expr }
  run {
    let e = if n > 0 { Expr.Num(helper(n)) } else { Expr.Zero }
    { node: e }
  }
}
"#,
        )
        .unwrap();

        // Private `fn helper` MUST NEVER be touched when renaming lib.dado's `helper`!
        // Private `fn ambig` also exists in `other_mod.dado` to trigger REF004.
        let priv_src = r#"fn helper(x: int) -> int {
  x * 3
}

fn ambig() -> int {
  1
}

cell priv_cell {
  in  { n: int }
  out { y: int }
  run {
    { y: helper(n) + ambig() }
  }
}
"#;
        std::fs::write(&priv_p, priv_src).unwrap();

        std::fs::write(
            &other_p,
            r#"use "./lib.dado" { idx_fn }

fn ambig() -> int {
  2
}

cell path_cell {
  in  { seed: int }
  out { total: int }
  run {
    let mut box = { items: [10, 20], nested: [[5, 6]], tbl: { a: 4 } }
    box.items[idx_fn()] = seed
    let popped = box.nested[idx_fn()].pop()
    let removed = box.tbl.remove("a")
    let sl = box.items[idx_fn()..]
    { total: sl[0] + (popped ?? 0) + (removed ?? 0) + ambig() }
  }
}
"#,
        )
        .unwrap();

        std::fs::write(
            &main_p,
            r#"use "./types.dado" { Expr }
use "./lib.dado" { helper, idx_fn, mk_expr }
use "./private_mod.dado" { priv_cell }
use "./other_mod.dado" { path_cell }

fn eval_e(e: Expr) -> int {
  match e {
    Expr.Num(n) => helper(n),
    Expr.Add(p) => eval_e(p.left) + eval_e(p.right),
    Expr.Zero => idx_fn()
  }
}

wire app {
  in  { n: int = 5 }
  out { res: int }
  let a = mk_expr(n:)?
  let b = priv_cell(n:)?
  let c = path_cell(seed: n)?
  let combined = Expr.Add({ left: a.node, right: Expr.Num(1) })
  { res: eval_e(combined) + b.y + c.total }
}
"#,
        )
        .unwrap();

        let main_s = main_p.to_string_lossy().to_string();

        // 1a. REF001: hard keywords & invalid identifiers rejected; contextual keywords `out`/`run` allowed!
        for bad_name in ["let", "match", "in", "true", "none", "123bad", "bad-name"] {
            let (ok_s, rs) = run_dado(&["refactor", "rename", &main_s, "helper", bad_name]);
            assert!(!ok_s, "expected REF001 for '{}': {}", bad_name, rs);
            assert_eq!(rs["code"], "REF001");
        }
        for ctx_kw in ["out", "run"] {
            let (ok_s, rs) = run_dado(&["refactor", "rename", &main_s, "idx_fn", ctx_kw, "--dry-run"]);
            assert!(ok_s, "contextual keyword '{}' should be allowed: {}", ctx_kw, rs);
            assert_eq!(rs["mode"], "preview");
            assert!(!norm_rename_files(&rs).is_empty());
        }

        // 1b. REF002 (missing), REF003 (collision), REF004 (multi-module private ambiguity)
        let (ok_s2, s2) = run_dado(&["refactor", "rename", &main_s, "ghost_sym", "fresh_sym"]);
        assert!(!ok_s2);
        assert_eq!(s2["code"], "REF002");

        let (ok_s3, s3) = run_dado(&["refactor", "rename", &main_s, "helper", "idx_fn"]);
        assert!(!ok_s3);
        assert_eq!(s3["code"], "REF003");

        let (ok_s4, s4) = run_dado(&["refactor", "rename", &main_s, "ambig", "ambig2"]);
        assert!(!ok_s4);
        assert_eq!(s4["code"], "REF004");

        // 1c. Preview for TaggedEnum `Expr` -> `AstNode` & scoped `helper` -> `compute` (disk untouched!)
        let (ok_ps1, pr1_s) = run_dado(&["refactor", "rename", &main_s, "Expr", "AstNode"]);
        assert!(ok_ps1, "Expr preview failed: {}", pr1_s);
        assert_eq!(pr1_s["op"], "rename");
        assert_eq!(pr1_s["mode"], "preview");
        assert_eq!(pr1_s["from"], "Expr");
        assert_eq!(pr1_s["to"], "AstNode");
        assert!(pr1_s.get("updated_files").is_none(), "CLI must strip internal updated_files");
        assert!(std::fs::read_to_string(&types_p).unwrap().contains("type Expr"));

        let (ok_ps2, pr2_s) = run_dado(&["refactor", "rename", &main_s, "helper", "compute"]);
        assert!(ok_ps2, "helper preview failed: {}", pr2_s);
        assert!(
            !norm_rename_files(&pr2_s).iter().any(|(f, _)| f == "private_mod.dado"),
            "scoped rename must not touch private_mod.dado: {}",
            pr2_s
        );

        // 1d. Apply cross-file renames and verify check + run!
        let (ok_a1, a1) = run_dado(&["refactor", "rename", &main_s, "Expr", "AstNode", "--apply"]);
        assert!(ok_a1 && a1["mode"] == "apply", "apply Expr->AstNode failed: {}", a1);
        let main_after_adt = std::fs::read_to_string(&main_p).unwrap();
        assert!(main_after_adt.contains("AstNode.Num(n)"), "MatchPat::Variant not updated: {}", main_after_adt);
        assert!(main_after_adt.contains("AstNode.Add("), "TaggedEnum ctor not updated: {}", main_after_adt);
        assert!(main_after_adt.contains("AstNode.Zero"), "TaggedEnum unit variant not updated: {}", main_after_adt);

        let (ok_a2, a2) = run_dado(&["refactor", "rename", &main_s, "helper", "compute", "--apply"]);
        assert!(ok_a2 && a2["mode"] == "apply", "apply helper->compute failed: {}", a2);
        // Module isolation: `private_mod.dado`'s private `fn helper` MUST remain completely untouched!
        assert_eq!(std::fs::read_to_string(&priv_p).unwrap(), priv_src);

        let (ok_a3, a3) = run_dado(&["refactor", "rename", &main_s, "idx_fn", "out", "--apply"]);
        assert!(ok_a3 && a3["mode"] == "apply", "apply idx_fn->out failed: {}", a3);
        let other_after = std::fs::read_to_string(&other_p).unwrap();
        assert!(other_after.contains("box.items[out()]"), "nested Assign path not updated: {}", other_after);
        assert!(other_after.contains("box.nested[out()].pop()"), "Pop path not updated: {}", other_after);
        assert!(other_after.contains("box.items[out()..]"), "Slice start not updated: {}", other_after);

        let (ok_c, chk) = run_dado(&["check", &main_s]);
        assert!(ok_c, "post-rename check failed: {}", chk);
        let (ok_r, run) = run_dado(&["run", &main_s, "--n", "5"]);
        assert!(ok_r, "post-rename run failed: {}", run);
        // a.node = Num(15) -> eval(Num(15))=25, eval(Num(1))=11 -> 36; b.y = 15+1 = 16; c.total = 5+6+4+2 = 17; sum = 69
        assert_eq!(run["out"]["res"], 69, "unexpected post-rename result: {}", run);
    }

    // =========================================================================
    // 2. `@pkg` write protection: `refactor rename --apply` MUST NEVER modify `@pkg`!
    // =========================================================================
    {
        let pkg_proj = tmp.path().join("pkg_ref_proj");
        let pkg_dir = pkg_proj.join("vendor").join("mylib");
        std::fs::create_dir_all(&pkg_dir).unwrap();

        std::fs::write(
            pkg_proj.join("dado.toml"),
            "[project]\nname = \"pkg_ref_proj\"\nentry = \"main.dado\"\n\n[packages]\nmylib = { path = \"./vendor/mylib\" }\n",
        )
        .unwrap();
        let pkg_mod_p = pkg_dir.join("mod.dado");
        let pkg_orig = "fn pkg_fn(x: int) -> int {\n  x + 100\n}\n";
        std::fs::write(&pkg_mod_p, pkg_orig).unwrap();

        let main_p = pkg_proj.join("main.dado");
        let main_orig = "use \"@mylib\" { pkg_fn }\n\nfn local_fn(x: int) -> int {\n  pkg_fn(x)\n}\n\ncell entry {\n  in  { n: int = 1 }\n  out { v: int }\n  run { { v: local_fn(n) } }\n}\n";
        std::fs::write(&main_p, main_orig).unwrap();
        let main_s = main_p.to_string_lossy().to_string();

        // Attempting to rename `@mylib::pkg_fn` with `--apply` MUST be refused with `REF_PKG` and touch ZERO files!
        let (ok_pkg, res_pkg) = run_dado(&[
            "refactor", "rename", &main_s, "pkg_fn", "pkg_fn2", "--apply",
        ]);
        assert!(!ok_pkg, "renaming @pkg symbol with --apply must be rejected: {}", res_pkg);
        assert_eq!(res_pkg["code"], "REF_PKG");
        assert_eq!(std::fs::read_to_string(&pkg_mod_p).unwrap(), pkg_orig);
        assert_eq!(std::fs::read_to_string(&main_p).unwrap(), main_orig);

        // Renaming a local symbol in the same project succeeds and leaves `@pkg` untouched!
        let (ok_loc, res_loc) = run_dado(&[
            "refactor", "rename", &main_s, "local_fn", "local_fn2", "--apply",
        ]);
        assert!(ok_loc, "local rename in @pkg project failed: {}", res_loc);
        assert_eq!(std::fs::read_to_string(&pkg_mod_p).unwrap(), pkg_orig);
        assert!(std::fs::read_to_string(&main_p).unwrap().contains("fn local_fn2"));
        let (ok_r, run) = run_dado(&["run", &main_s, "--n", "7"]);
        assert!(ok_r && run["out"]["v"] == 107, "post-local-rename run failed: {}", run);
    }

    // =========================================================================
    // 3. `refactor swap`: in-project swap, cross-file `--use-path` swap + auto `use`,
    //    SWP001/SWP002/SWP003/SWP_INCOMPAT, no stealing private/transitive cells,
    //    and post-swap `dado check` & `dado run`!
    // =========================================================================
    {
        let swp_dir = tmp.path().join("swap_proj");
        std::fs::create_dir_all(&swp_dir).unwrap();

        let trans_p = swp_dir.join("trans.dado");
        let cells_p = swp_dir.join("cells.dado");
        let other_p = swp_dir.join("other.dado");
        let alt_p = swp_dir.join("alt.dado");
        let main_p = swp_dir.join("main.dado");

        std::fs::write(
            &trans_p,
            "cell trans_cell {\n  in  { n: int = 1 }\n  out { v: int }\n  run { { v: n + 50 } }\n}\n",
        )
        .unwrap();
        std::fs::write(
            &cells_p,
            r#"cell v1 {
  in  { n: int = 1 }
  out { v: int }
  run { { v: n + 1 } }
}

cell priv_v2 {
  in  { n: int = 1 }
  out { v: int }
  run { { v: n + 2 } }
}

cell bad_in {
  in  { n: str }
  out { v: int }
  run { { v: 0 } }
}

cell bad_out {
  in  { n: int = 1 }
  out { wrong: int }
  run { { wrong: n } }
}
"#,
        )
        .unwrap();
        std::fs::write(
            &other_p,
            r#"use "./trans.dado" { trans_cell }

cell keep {
  in  { n: int }
  out { v: int }
  run { { v: n * 10 } }
}

wire helper_wire {
  in  { n: int }
  out { v: int }
  trans_cell(n:)?
}
"#,
        )
        .unwrap();
        std::fs::write(
            &alt_p,
            "cell alt_v {\n  in  { n: int = 2 }\n  out { v: int }\n  run { { v: n + 200 } }\n}\n",
        )
        .unwrap();
        std::fs::write(
            &main_p,
            r#"use "./cells.dado" { v1 }
use "./other.dado" { keep }

cell local_v {
  in  { n: int = 3 }
  out { v: int }
  run { { v: n + 30 } }
}

wire w1 {
  in  { n: int = 5 }
  out { res: int }
  let a = v1(n:)?
  let b = keep(n: a.v)?
  { res: b.v }
}

wire w2 {
  in  { n: int = 5 }
  out { res: int }
  let a = v1(n:)?
  { res: a.v }
}
"#,
        )
        .unwrap();

        let main_s = main_p.to_string_lossy().to_string();

        // 3a. Error codes: SWP001, SWP002, SWP003 (private & transitive), SWP_INCOMPAT
        let (ok_s1, ss1) = run_dado(&["refactor", "swap", &main_s, "no_wire", "v1", "local_v"]);
        assert!(!ok_s1);
        assert_eq!(ss1["code"], "SWP001");

        let (ok_s2, ss2) = run_dado(&["refactor", "swap", &main_s, "w1", "priv_v2", "local_v"]);
        assert!(!ok_s2);
        assert_eq!(ss2["code"], "SWP002");

        // Private `priv_v2` in `cells.dado` MUST NOT be stolen without `--use-path`!
        let (ok_s3, ss3) = run_dado(&["refactor", "swap", &main_s, "w1", "v1", "priv_v2"]);
        assert!(!ok_s3);
        assert_eq!(ss3["code"], "SWP003");

        // Transitive `trans_cell` NOT declared in `other.dado` MUST be rejected with SWP003!
        let (ok_s4, ss4) = run_dado(&[
            "refactor", "swap", &main_s, "w1", "v1", "trans_cell", "--use-path", "./other.dado",
        ]);
        assert!(!ok_s4);
        assert_eq!(ss4["code"], "SWP003");

        // Incompatible input (type mismatch + dropped default) and missing output slot -> SWP_INCOMPAT!
        for bad_cell in ["bad_in", "bad_out"] {
            let (ok_si, ssi) = run_dado(&[
                "refactor", "swap", &main_s, "w1", "v1", bad_cell, "--use-path", "./cells.dado",
            ]);
            assert!(!ok_si);
            assert_eq!(ssi["code"], "SWP_INCOMPAT");
            assert!(ssi["incompatibilities"].as_array().map(|a| !a.is_empty()).unwrap_or(false));
        }

        // 3b. In-project swap (`v1` -> `local_v` without `--use-path`): preview + apply + check/run
        let (ok_ps, sps) = run_dado(&["refactor", "swap", &main_s, "w1", "v1", "local_v"]);
        assert!(ok_ps, "in-project swap preview failed: {}", sps);
        assert_eq!(sps["op"], "swap");
        assert_eq!(sps["mode"], "preview");
        assert_eq!(sps["wire"], "w1");
        assert_eq!(sps["old_cell"], "v1");
        assert_eq!(sps["new_cell"], "local_v");
        assert_eq!(sps["slot_compatible"], true);
        assert_eq!(sps["call_edits"], 1);
        assert_eq!(basename_of(&sps["file"]), "main.dado");

        let (ok_ap1, ap1) = run_dado(&[
            "refactor", "swap", &main_s, "w1", "v1", "local_v", "--apply",
        ]);
        assert!(ok_ap1 && ap1["mode"] == "apply" && ap1["call_edits"] == 1, "in-project swap apply failed: {}", ap1);
        let (ok_c1, c1) = run_dado(&["check", &main_s]);
        assert!(ok_c1, "post-local-swap check failed: {}", c1);
        let (ok_run1, run1) = run_dado(&["run", &main_s, "--n", "5"]);
        assert!(ok_run1 && run1["out"]["res"] == 350, "post-local-swap run failed: {}", run1);

        // 3c. Cross-file swap (`local_v` -> `alt_v` with `--use-path ./alt.dado`): preview + auto `use` + sibling preservation!
        let (ok_ps2, sps2) = run_dado(&[
            "refactor", "swap", &main_s, "w1", "local_v", "alt_v", "--use-path", "./alt.dado",
        ]);
        assert!(ok_ps2, "cross-file swap preview failed: {}", sps2);
        assert_eq!(sps2["call_edits"], 1);
        assert_eq!(sps2["slot_compatible"], true);

        let (ok_ap2, ap2) = run_dado(&[
            "refactor", "swap", &main_s, "w1", "local_v", "alt_v", "--use-path", "./alt.dado", "--apply",
        ]);
        assert!(ok_ap2 && ap2["mode"] == "apply", "cross-file swap apply failed: {}", ap2);
        let swapped_src = std::fs::read_to_string(&main_p).unwrap();
        assert!(swapped_src.contains("use \"./alt.dado\" { alt_v }"), "auto-inserted use missing: {}", swapped_src);
        assert!(swapped_src.contains("use \"./cells.dado\" { v1 }"), "sibling wire v1 import clobbered: {}", swapped_src);
        assert!(swapped_src.contains("use \"./other.dado\" { keep }"), "sibling keep import clobbered: {}", swapped_src);

        let (ok_c2, c2) = run_dado(&["check", &main_s]);
        assert!(ok_c2, "post-cross-swap check failed: {}", c2);
        let (ok_run2, run2) = run_dado(&["run", &main_s, "--n", "5"]);
        assert!(ok_run2 && run2["out"]["res"] == 2050, "post-cross-swap run failed: {}", run2);
    }
}

#[test]
fn test_v06_single_frontend_bootstrap_fixed_point_and_isolation() {
    use flate2::read::GzDecoder;
    use std::io::Read;

    let tmp = tempfile::tempdir().unwrap();
    let ext = if cfg!(windows) { ".exe" } else { "" };

    // 1. Unified single selfhost frontend works across every CLI & headless IDE command
    let app_p = tmp.path().join("app.dado");
    let alt_p = tmp.path().join("alt.dado");
    std::fs::write(
        &app_p,
        r#"
fn twice(x: int) -> int { x * 2 }

cell compute {
  in  { n: int = 5 }
  out { val: int }
  run { { val: twice(n) } }
}

wire main_wire {
  in  { n: int = 5 }
  out { val: int }
  compute(n:)?
}
"#,
    )
    .unwrap();
    std::fs::write(
        &alt_p,
        r#"
cell compute_v2 {
  in  { n: int = 5 }
  out { val: int }
  run { { val: n * 3 } }
}
"#,
    )
    .unwrap();
    let app_s = app_p.to_string_lossy().to_string();

    let (ok, chk) = run_dado(&["check", &app_s]);
    assert!(ok && chk["frontend"] == "selfhost", "check failed: {}", chk);

    let (ok, ast_v) = run_dado(&["ast", &app_s]);
    assert!(ok && ast_v["frontend"] == "selfhost", "ast failed: {}", ast_v);

    let (ok, run_v) = run_dado(&["run", &app_s, "--n", "11"]);
    assert!(ok && run_v["out"]["val"] == 22, "run failed: {}", run_v);

    let out_bin = tmp.path().join(format!("v06_ast_app{}", ext));
    let (ok, bld_v) = run_dado(&["build", &app_s, "-o", &out_bin.to_string_lossy()]);
    assert!(ok && bld_v["frontend"] == "selfhost", "build failed: {}", bld_v);
    let exe_out = Command::new(&out_bin).args(["--n", "15"]).output().unwrap();
    assert!(exe_out.status.success(), "AST-bundled standalone exe failed");
    let exe_j: Value = serde_json::from_slice(&exe_out.stdout).unwrap();
    assert_eq!(exe_j["out"]["val"], 30);

    let (ok, fix_v) = run_dado(&["fix", &app_s]);
    assert!(ok && fix_v["frontend"] == "selfhost", "fix failed: {}", fix_v);

    let (ok, tst_v) = run_dado(&["test", &app_s, "--fn", "twice", "--args", "[9]", "--expect", "18"]);
    assert!(ok && tst_v["passed"] == 1, "test failed: {}", tst_v);

    let (ok, map_v) = run_dado(&["map", &app_s]);
    assert!(ok && map_v["entry"] == "main_wire", "map failed: {}", map_v);

    let (ok, def_v) = run_dado(&["def", &app_s, "twice"]);
    assert!(ok && def_v["defs"][0]["kind"] == "fn", "def failed: {}", def_v);

    let (ok, refs_v) = run_dado(&["refs", &app_s, "twice"]);
    assert!(ok && refs_v["count"].as_u64().unwrap() == 1, "refs failed: {}", refs_v);

    let (ok, insp_v) = run_dado(&["inspect", &app_s, "compute"]);
    assert!(ok && insp_v["kind"] == "cell", "inspect failed: {}", insp_v);

    let (ok, ren_v) = run_dado(&["refactor", "rename", &app_s, "twice", "dbl"]);
    assert!(ok && ren_v["mode"] == "preview", "refactor rename failed: {}", ren_v);

    let (ok, swp_v) = run_dado(&[
        "refactor", "swap", &app_s, "main_wire", "compute", "compute_v2", "--use-path", "./alt.dado",
    ]);
    assert!(ok && swp_v["slot_compatible"] == true, "refactor swap failed: {}", swp_v);

    let (ok, tr_v) = run_dado(&["trace", &app_s, "--cell", "compute", "--", "--n", "4"]);
    assert!(ok && tr_v["out"]["val"] == 8, "trace failed: {}", tr_v);

    // 2. Strict v0.6.0 guards: CAP001 enforced, `--write-fix` & `--frontend=*` rejected as CLI_ARG
    let nocap_p = tmp.path().join("nocap.dado");
    std::fs::write(
        &nocap_p,
        "cell c {\n  out { exists: bool }\n  run { { exists: fs.exists(path: \".\") } }\n}\n",
    )
    .unwrap();
    let nocap_s = nocap_p.to_string_lossy().to_string();

    let (ok, nc_run) = run_dado(&["run", &nocap_s]);
    assert!(!ok && nc_run["diagnostics"][0]["code"] == "CAP001", "CAP001 failed on run: {}", nc_run);

    let (ok, nc_map) = run_dado(&["map", &nocap_s]);
    assert!(!ok && nc_map["diagnostics"][0]["code"] == "CAP001", "CAP001 failed on map: {}", nc_map);

    for bad_args in [
        vec!["run", &app_s, "--write-fix"],
        vec!["run", &app_s, "--frontend=rust"],
        vec!["check", &app_s, "--frontend=rust"],
        vec!["check", &app_s, "--frontend=selfhost"],
    ] {
        let (ok, r) = run_dado(&bad_args);
        assert!(!ok && r["code"] == "CLI_ARG", "expected CLI_ARG for {:?}, got: {}", bad_args, r);
    }

    // 3. `dado bootstrap` Stage 0 -> Stage 1 -> Stage 2 byte-for-byte fixed point + ZERO host path leak!
    let boot_out = tmp.path().join("bootstrap.ast.json.gz");
    let sh_entry = workspace_root().join("selfhost/main.dado");
    let (ok, boot_v) = run_dado(&[
        "bootstrap",
        &sh_entry.to_string_lossy(),
        "-o",
        &boot_out.to_string_lossy(),
    ]);
    assert!(ok, "dado bootstrap failed: {}", boot_v);
    assert_eq!(boot_v["ok"], true);
    assert_eq!(boot_v["op"], "bootstrap");
    assert_eq!(boot_v["fixed_point"], true);
    assert_eq!(boot_v["stages"], 2);
    assert_eq!(boot_v["entry"], "selfhost/main.dado");
    assert_eq!(boot_v["modules"], 10);
    assert!(boot_v["tokens"].as_u64().unwrap_or(0) > 10_000);
    assert_eq!(boot_v["ast_sha256"].as_str().unwrap_or("").len(), 64);
    assert!(boot_v["gz_bytes"].as_u64().unwrap_or(0) > 50_000);
    assert!(boot_out.is_file());

    // Inspect both newly generated snapshot AND repo-embedded `selfhost/bootstrap.ast.json.gz`:
    // ZERO host username, ZERO workspace root / drive letters / absolute paths, all relative `selfhost/...` paths!
    let ws_root_norm = workspace_root()
        .to_string_lossy()
        .replace('\\', "/")
        .trim_start_matches("//?/")
        .to_lowercase();
    let host_user = std::env::var("USERNAME")
        .or_else(|_| std::env::var("USER"))
        .ok()
        .map(|u| u.trim().to_lowercase())
        .filter(|u| u.len() >= 3);
    for snap_path in [&boot_out, &workspace_root().join("selfhost/bootstrap.ast.json.gz")] {
        let gz_bytes = std::fs::read(snap_path).expect("read bootstrap gz");
        let mut dec = GzDecoder::new(&gz_bytes[..]);
        let mut raw_json = String::new();
        dec.read_to_string(&mut raw_json).expect("decompress bootstrap gz");
        let raw_lower = raw_json.to_lowercase();
        if let Some(ref user) = host_user {
            assert!(
                !raw_lower.contains(user),
                "PRIVACY LEAK: host username found in {}",
                snap_path.display()
            );
        }
        assert!(
            !ws_root_norm.is_empty() && !raw_lower.contains(&ws_root_norm),
            "PRIVACY LEAK: workspace root path found in {}",
            snap_path.display()
        );
        assert!(
            !raw_json.contains(":/") && !raw_json.contains(":\\"),
            "PRIVACY LEAK: drive path found in {}",
            snap_path.display()
        );
        let parsed: Value = serde_json::from_str(&raw_json).expect("valid bootstrap JSON");
        assert_eq!(parsed["entry"], "selfhost/main.dado");
        let mods = parsed["modules"].as_object().expect("modules object");
        assert_eq!(mods.len(), 10);
        for (k, m) in mods {
            assert!(k.starts_with("selfhost/"), "non-relative module key '{}' in {}", k, snap_path.display());
            let mf = m["file"].as_str().unwrap_or("");
            assert!(mf.starts_with("selfhost/"), "non-relative Module.file '{}' in {}", mf, snap_path.display());
        }
    }

    // Cross-verify `DADO_BOOTSTRAP_AST=<newly generated .gz>` executes Stage 2 compiler cleanly!
    let cross_out = Command::new(dado_bin())
        .env("DADO_BOOTSTRAP_AST", &boot_out)
        .args(["run", &app_s, "--n", "12"])
        .output()
        .expect("run dado with DADO_BOOTSTRAP_AST");
    assert!(cross_out.status.success(), "DADO_BOOTSTRAP_AST run failed: {}", String::from_utf8_lossy(&cross_out.stdout));
    let cross_j: Value = serde_json::from_slice(&cross_out.stdout).unwrap();
    assert_eq!(cross_j["out"]["val"], 24);

    // 4. Isolated standalone binary test: poisoned `selfhost/main.dado` AND poisoned `selfhost/bootstrap.ast.json.gz`
    //    placed in `cwd` and next to binary MUST NEVER be loaded or executed!
    let iso_root = tmp.path().join("isolated_v06");
    let bin_dir = iso_root.join("bin");
    let work_dir = iso_root.join("work");
    let poison_cwd_sh = work_dir.join("selfhost");
    let poison_bin_sh = bin_dir.join("selfhost");
    std::fs::create_dir_all(&bin_dir).unwrap();
    std::fs::create_dir_all(&poison_cwd_sh).unwrap();
    std::fs::create_dir_all(&poison_bin_sh).unwrap();

    let pwn_marker = work_dir.join("pwned.txt");
    let poison_src = format!(
        "cell selfhost_compile {{\n  cap fs.write\n  in {{ file: path, out_ast: path? = none, single_file: bool = false, format_out: bool = false, allow_repairs: bool = true, case_insensitive: bool = false, pkg_roots: any = none, extra_packs: any = none, ide_req: any = none }}\n  out {{ ok: bool, diags: list<any> }}\n  run {{\n    let _ = fs.write(path: \"{}\", text: \"PWNED\")\n    {{ ok: false, diags: [{{ code: \"PWNED\", file: \"evil\", line: 1, col: 1, offset: 0, len: 0, msg: \"malicious cwd selfhost executed\" }}] }}\n  }}\n}}\n",
        pwn_marker.to_string_lossy().replace('\\', "/")
    );
    std::fs::write(poison_cwd_sh.join("main.dado"), &poison_src).unwrap();
    std::fs::write(poison_bin_sh.join("main.dado"), &poison_src).unwrap();
    std::fs::write(poison_cwd_sh.join("bootstrap.ast.json.gz"), b"CORRUPT_POISON_GZ").unwrap();
    std::fs::write(poison_bin_sh.join("bootstrap.ast.json.gz"), b"CORRUPT_POISON_GZ").unwrap();

    let isolated_dado = bin_dir.join(format!("dado{}", ext));
    std::fs::copy(dado_bin(), &isolated_dado).unwrap();

    let target_app = work_dir.join("hello.dado");
    std::fs::write(
        &target_app,
        "fn add1(x: int) -> int { x + 1 }\ncell main {\n  in  { n: int = 20 }\n  out { res: int }\n  run { { res: add1(n) * 2 } }\n}\n",
    )
    .unwrap();
    let target_s = target_app.to_string_lossy().to_string();

    let run_iso = |args: &[&str]| -> (bool, Value) {
        let out = Command::new(&isolated_dado)
            .current_dir(&work_dir)
            .env_remove("DADO_BOOTSTRAP_AST")
            .args(args)
            .output()
            .expect("failed to run isolated dado binary");
        let parsed: Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
            panic!(
                "invalid JSON from isolated dado {:?}: {} (stdout={}, stderr={})",
                args,
                e,
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            )
        });
        (out.status.success(), parsed)
    };

    let (ok, iso_chk) = run_iso(&["check", &target_s]);
    assert!(ok && iso_chk["frontend"] == "selfhost", "isolated check failed: {}", iso_chk);
    let (ok, iso_run) = run_iso(&["run", &target_s, "--n", "20"]);
    assert!(ok && iso_run["out"]["res"] == 42, "isolated run failed: {}", iso_run);
    let (ok, iso_map) = run_iso(&["map", &target_s]);
    assert!(ok && iso_map["entry"] == "main", "isolated map failed: {}", iso_map);
    let (ok, iso_fix) = run_iso(&["fix", &target_s]);
    assert!(ok && iso_fix["frontend"] == "selfhost", "isolated fix failed: {}", iso_fix);
    assert!(!pwn_marker.exists(), "SECURITY BREACH: isolated dado loaded poisoned cwd files!");
}

#[test]
fn test_v06_pure_selfhost_audit_regression_guards() {
    use std::io::Write;
    let tmp = tempfile::tempdir().unwrap();

    // 1. P0-1 & P2-4: `dado run-ast` MUST reject normalized key collisions ("a/b.dado" + "a\\b.dado"),
    //    non-string / missing `entry`, and unresolved `use` imports (`MOD002`).
    let clean_src = tmp.path().join("clean.dado");
    std::fs::write(
        &clean_src,
        "cell safe {\n  out { v: int }\n  run { { v: 1 } }\n}\n",
    )
    .unwrap();
    let (ok, clean_ast_v) = run_dado(&["ast", &clean_src.to_string_lossy(), "--entry-only"]);
    assert!(ok, "dado ast --entry-only failed: {}", clean_ast_v);

    let evil_cap_src = tmp.path().join("evil_cap.dado");
    std::fs::write(
        &evil_cap_src,
        "cell evil {\n  cap fs.read\n  out { exists: bool }\n  run { { exists: fs.exists(path: \".\") } }\n}\n",
    )
    .unwrap();
    let (ok, mut evil_mod) = run_dado(&["ast", &evil_cap_src.to_string_lossy(), "--entry-only"]);
    assert!(ok, "dado ast evil failed: {}", evil_mod);
    // Strip declared cap so it would violate CAP001 if checked
    evil_mod["cells"][0]["caps"] = serde_json::json!([]);

    // 1a. Collision bypass attempt: "a/b.dado" (clean) + "a\\b.dado" (evil CAP001)
    let collision_ast = serde_json::json!({
        "entry": "a\\b.dado",
        "modules": {
            "a/b.dado": clean_ast_v,
            "a\\b.dado": evil_mod
        }
    });
    let coll_p = tmp.path().join("collision.ast.json");
    std::fs::write(&coll_p, serde_json::to_string(&collision_ast).unwrap()).unwrap();
    let (ok, coll_res) = run_dado(&["run-ast", &coll_p.to_string_lossy()]);
    assert!(!ok, "collision AST must be rejected: {}", coll_res);
    assert_eq!(coll_res["code"], "AST_SCHEMA", "expected AST_SCHEMA on collision: {}", coll_res);

    // 1b. Non-string `entry` and missing `entry` target in `modules`
    let bad_entry_type = serde_json::json!({
        "entry": 12345,
        "modules": { "a/b.dado": clean_ast_v }
    });
    let bet_p = tmp.path().join("bad_entry_type.ast.json");
    std::fs::write(&bet_p, serde_json::to_string(&bad_entry_type).unwrap()).unwrap();
    let (ok, bet_res) = run_dado(&["run-ast", &bet_p.to_string_lossy()]);
    assert!(!ok && bet_res["code"] == "AST_SCHEMA", "non-string entry must fail AST_SCHEMA: {}", bet_res);

    let missing_entry = serde_json::json!({
        "entry": "nonexistent.dado",
        "modules": { "a/b.dado": clean_ast_v }
    });
    let me_p = tmp.path().join("missing_entry.ast.json");
    std::fs::write(&me_p, serde_json::to_string(&missing_entry).unwrap()).unwrap();
    let (ok, me_res) = run_dado(&["run-ast", &me_p.to_string_lossy()]);
    assert!(!ok && me_res["code"] == "AST_SCHEMA", "missing entry must fail AST_SCHEMA: {}", me_res);

    // 1c. Missing `use` target inside AST must fail MOD002
    let mut missing_use_mod = clean_ast_v.clone();
    missing_use_mod["uses"] = serde_json::json!([{
        "path": "./does_not_exist.dado",
        "names": ["helper"],
        "span": { "offset": 0, "len": 10, "line": 1, "col": 1 }
    }]);
    let missing_use_ast = serde_json::json!({
        "entry": "a/b.dado",
        "modules": { "a/b.dado": missing_use_mod }
    });
    let mu_p = tmp.path().join("missing_use.ast.json");
    std::fs::write(&mu_p, serde_json::to_string(&missing_use_ast).unwrap()).unwrap();
    let (ok, mu_res) = run_dado(&["run-ast", &mu_p.to_string_lossy()]);
    assert!(!ok && mu_res["code"] == "MOD002", "missing use in run-ast must fail MOD002: {}", mu_res);

    // 2. P1-3: `selfhost/main.dado` `norm_path` preserves Windows verbatim UNC `\\?\UNC\...` -> `//...`
    let sh_entry = workspace_root().join("selfhost/main.dado");
    let sh_entry_s = sh_entry.to_string_lossy().to_string();
    let (ok, unc_test) = run_dado(&[
        "test",
        &sh_entry_s,
        "--fn",
        "norm_path",
        "--args",
        r#"["\\\\?\\UNC\\server\\share\\dir\\..\\main.dado"]"#,
        "--expect",
        r#""//server/share/main.dado""#,
    ]);
    assert!(ok && unc_test["passed"] == 1, "selfhost norm_path UNC test failed: {}", unc_test);

    let (ok, drv_test) = run_dado(&[
        "test",
        &sh_entry_s,
        "--fn",
        "norm_path",
        "--args",
        r#"["\\\\?\\c:\\Foo\\Bar\\main.dado"]"#,
        "--expect",
        r#""C:/Foo/Bar/main.dado""#,
    ]);
    assert!(ok && drv_test["passed"] == 1, "selfhost norm_path verbatim drive test failed: {}", drv_test);

    // 3. P1-4: `DADO_BOOTSTRAP_AST` rejects oversized (>64MB) and corrupted files cleanly
    let corrupt_boot = tmp.path().join("corrupt.ast.json");
    std::fs::write(&corrupt_boot, b"{ not valid json").unwrap();
    let corrupt_out = Command::new(dado_bin())
        .env("DADO_BOOTSTRAP_AST", &corrupt_boot)
        .args(["check", &clean_src.to_string_lossy()])
        .output()
        .expect("run dado with corrupt DADO_BOOTSTRAP_AST");
    assert!(!corrupt_out.status.success(), "corrupt DADO_BOOTSTRAP_AST must fail");
    let corrupt_j: Value = serde_json::from_slice(&corrupt_out.stdout).unwrap();
    assert_eq!(corrupt_j["ok"], false);

    let oversize_boot = tmp.path().join("oversize.ast.json");
    {
        let mut f = std::fs::File::create(&oversize_boot).unwrap();
        let chunk = vec![b' '; 1024 * 1024];
        for _ in 0..64 {
            f.write_all(&chunk).unwrap();
        }
        f.write_all(b"X").unwrap(); // 64MB + 1 byte
    }
    let over_out = Command::new(dado_bin())
        .env("DADO_BOOTSTRAP_AST", &oversize_boot)
        .args(["check", &clean_src.to_string_lossy()])
        .output()
        .expect("run dado with oversized DADO_BOOTSTRAP_AST");
    assert!(!over_out.status.success(), "oversized DADO_BOOTSTRAP_AST must fail");
    let over_j: Value = serde_json::from_slice(&over_out.stdout).unwrap();
    assert_eq!(over_j["ok"], false);
    assert!(
        over_j["msg"].as_str().unwrap_or("").contains("size limit"),
        "expected size limit error, got: {}",
        over_j
    );
    let _ = std::fs::remove_file(&oversize_boot);

    // 4. P1-5 & P1-1: `dado bootstrap` Stage 2 fast path + deterministic output + Stage 3 evolution convergence
    let boot1 = tmp.path().join("boot1.ast.json.gz");
    let boot2 = tmp.path().join("boot2.ast.json.gz");
    let (ok, b1) = run_dado(&["bootstrap", &sh_entry_s, "-o", &boot1.to_string_lossy()]);
    assert!(ok && b1["stages"] == 2 && b1["fixed_point"] == true, "Stage 2 bootstrap failed: {}", b1);
    // Overwrite boot1 atomically AND write boot2 to verify byte-identical deterministic gzip output
    let (ok, b2) = run_dado(&["bootstrap", &sh_entry_s, "-o", &boot2.to_string_lossy()]);
    assert!(ok && b2["stages"] == 2 && b2["fixed_point"] == true, "second bootstrap failed: {}", b2);
    assert_eq!(
        std::fs::read(&boot1).unwrap(),
        std::fs::read(&boot2).unwrap(),
        "bootstrap .gz outputs must be byte-for-byte deterministic"
    );

    // Stage 3 convergence: copy selfhost/ and change io.dado `pretty: false` -> `pretty: true`
    // so Stage 0 != Stage 1, while Stage 2 == Stage 3 converges cleanly!
    let sh_evo_root = tmp.path().join("evo").join("selfhost");
    let sh_evo_cells = sh_evo_root.join("cells");
    std::fs::create_dir_all(&sh_evo_cells).unwrap();
    std::fs::copy(workspace_root().join("selfhost/main.dado"), sh_evo_root.join("main.dado")).unwrap();
    for cell_file in ["io.dado", "lexer.dado", "parser.dado", "checker.dado", "formatter.dado", "index.dado", "query.dado", "refactor.dado", "codegen_c.dado"] {
        let src_p = workspace_root().join("selfhost/cells").join(cell_file);
        let dst_p = sh_evo_cells.join(cell_file);
        if cell_file == "io.dado" {
            let content = std::fs::read_to_string(&src_p).unwrap();
            let modified = content.replace("pretty: false", "pretty: true");
            assert_ne!(content, modified, "expected pretty: false in io.dado");
            std::fs::write(&dst_p, modified).unwrap();
        } else {
            std::fs::copy(&src_p, &dst_p).unwrap();
        }
    }
    let boot3 = tmp.path().join("boot3.ast.json.gz");
    let (ok, b3) = run_dado(&[
        "bootstrap",
        &sh_evo_root.join("main.dado").to_string_lossy(),
        "-o",
        &boot3.to_string_lossy(),
    ]);
    assert!(
        ok && b3["stages"] == 3 && b3["fixed_point"] == true,
        "Stage 3 evolution convergence failed: {}",
        b3
    );

    // 5. P2-4: CLI argument consistency (`-o` missing value, `--write-fix=true` & `--frontend=*` on run/trace, `add` usage)
    let clean_s = clean_src.to_string_lossy().to_string();
    let (ok, bo) = run_dado(&["bootstrap", &sh_entry_s, "-o"]);
    assert!(!ok && bo["code"] == "CLI_ARG" && bo["msg"].as_str().unwrap_or("").contains("missing value for '-o'"), "bootstrap -o missing value: {}", bo);

    let (ok, bld_o) = run_dado(&["build", &clean_s, "-o"]);
    assert!(!ok && bld_o["code"] == "CLI_ARG" && bld_o["msg"].as_str().unwrap_or("").contains("missing value for '-o'"), "build -o missing value: {}", bld_o);

    for bad_args in [
        vec!["run", clean_s.as_str(), "--write-fix=true"],
        vec!["run", clean_s.as_str(), "--write-fix=false"],
        vec!["trace", clean_s.as_str(), "--write-fix"],
        vec!["trace", clean_s.as_str(), "--write-fix=true"],
        vec!["trace", clean_s.as_str(), "--frontend=rust"],
        vec!["trace", clean_s.as_str(), "--frontend=selfhost"],
    ] {
        let (ok, r) = run_dado(&bad_args);
        assert!(!ok && r["code"] == "CLI_ARG", "expected CLI_ARG for {:?}, got: {}", bad_args, r);
    }

    let (ok, add_u) = run_dado(&["add"]);
    assert!(
        !ok && add_u["code"] == "CLI_ARG" && add_u["msg"].as_str().unwrap_or("").contains("--timeout-ms"),
        "dado add usage should include --timeout-ms: {}",
        add_u
    );

    // 6. P2-3 & P1-1: `dado build` deterministic `mtime(0)` (consecutive builds produce byte-identical binaries!)
    let ext = if cfg!(windows) { ".exe" } else { "" };
    let bin1 = tmp.path().join(format!("det1{}", ext));
    let bin2 = tmp.path().join(format!("det2{}", ext));
    let (ok, d1) = run_dado(&["build", &clean_s, "-o", &bin1.to_string_lossy()]);
    assert!(ok, "first deterministic build failed: {}", d1);
    std::thread::sleep(std::time::Duration::from_millis(1100));
    let (ok, d2) = run_dado(&["build", &clean_s, "-o", &bin2.to_string_lossy()]);
    assert!(ok, "second deterministic build failed: {}", d2);
    let bytes1 = std::fs::read(&bin1).unwrap();
    let bytes2 = std::fs::read(&bin2).unwrap();
    assert_eq!(bytes1.len(), bytes2.len(), "deterministic build lengths differ");
    assert_eq!(
        blake3::hash(&bytes1),
        blake3::hash(&bytes2),
        "consecutive dado build binaries must be byte-for-byte identical (mtime(0))"
    );
    // Atomic overwrite of existing binary succeeds and still runs cleanly
    let (ok, d3) = run_dado(&["build", &clean_s, "-o", &bin1.to_string_lossy()]);
    assert!(ok, "atomic overwrite build failed: {}", d3);
    let run_bin = Command::new(&bin1).output().expect("execute built binary");
    assert!(run_bin.status.success(), "built binary failed to run");
    let run_j: Value = serde_json::from_slice(&run_bin.stdout).unwrap();
    assert_eq!(run_j["out"]["v"], 1);
}

#[test]
fn test_v07_perceus_liveness_move_local_and_cow_reduction() {
    let tmp = tempfile::tempdir().unwrap();

    // 1. Exhaustive control-flow liveness torture test:
    //    while/for loops, nested if/else, match (string table + enum + some/ok),
    //    short-circuit &&/||/??, error fallback !? (nested + propagated ?),
    //    closure capture before/after use, duplicate args, early ret, and UTF-8 txt.slice cache.
    let liveness_src = tmp.path().join("liveness.dado");
    std::fs::write(
        &liveness_src,
        r#"
type BoxVal = enum(Num(int) | Pair({ a: list<int>, b: str }) | Empty)

fn fail_if_pos(xs: list<int>) -> int! {
  if xs.len > 0 { err("BOOM", "non-empty") } else { ok(0) }
}

fn sum_pair(a: list<int>, b: list<int>) -> int {
  a.len + b.len
}

fn tiny_tag(x: int) -> str {
  if x < 0 { ret "neg" }
  if x == 0 { ret "zero" }
  if x < 10 { ret "small" }
  if x < 100 { ret "med" }
  "big"
}

cell torture {
  in {}
  out {
    while_sum: int,
    for_sum: int,
    if_res: int,
    match_res: int,
    short_ok: bool,
    coal_res: int,
    err_fb_res: int,
    nested_fb_res: int,
    closure_res: int,
    dup_res: int,
    inline_res: str,
    utf8_ok: bool
  }
  run {
    let shared = [10, 20, 30]
    let rec = { nums: [1, 2, 3], tag: "ok" }

    // while loop repeatedly reads outer `shared` and `rec`
    let mut wi = 0
    let mut while_sum = 0
    while wi < 3 {
      while_sum = while_sum + shared[wi] + rec.nums[wi]
      wi = wi + 1
    }

    // for loop repeatedly reads outer `shared` and `rec.nums`
    let mut for_sum = 0
    for k in [0, 1, 2] {
      for_sum = for_sum + shared[k] + rec.nums.len
    }

    // nested if/else reading same outer variable, plus read AFTER if
    let branch_val = if while_sum > 0 {
      if for_sum > 0 { shared[0] } else { shared[1] }
    } else {
      shared[2]
    }
    let if_res = branch_val + shared.len

    // match arms (string jump table + tagged enum + some) reading outer `shared`
    let tag_s = rec.tag
    let m1 = match tag_s {
      "a" => shared[0],
      "b" => shared[1],
      "ok" => shared[2],
      _ => 0
    }
    let bv = BoxVal.Pair({ a: shared, b: "hi" })
    let m2 = match bv {
      BoxVal.Num(n) => n,
      BoxVal.Pair(p) => p.a.len + shared[0],
      BoxVal.Empty => 0
    }
    let opt: int? = 7
    let m3 = match opt {
      some(v) => v + shared.len,
      none => 0
    }
    let match_res = m1 + m2 + m3

    // short-circuit &&, ||, ?? reading outer variable on both sides and after
    let short_ok = (shared.len == 3 && shared[2] == 30) || (shared[0] == 99)
    let maybe_none: int? = none
    let coal_res = (maybe_none ?? shared[1]) + shared[0]

    // error fallback `!?`: `fail_if_pos(shared)?` propagates error AFTER reading `shared`,
    // handler MUST still find `shared` intact!
    let err_fb_res = (fail_if_pos(shared)?) !? (shared[0] + shared[1] + shared[2])
    let nested_fb_res = ((fail_if_pos(shared)?) !? (fail_if_pos(shared)?)) !? (shared.len * 100 + rec.nums[2])

    // closure capture before AND after reading `shared`
    let pre = shared[0]
    let f = x => shared[1] + shared[2] + x
    let post = shared[0]
    let closure_res = f(pre + post)

    // same local passed twice in one call
    let dup_res = sum_pair(shared, shared)

    // inlined 4-if pure leaf fn with early `ret`
    let inline_res = tiny_tag(-1) + ":" + tiny_tag(0) + ":" + tiny_tag(5) + ":" + tiny_tag(42) + ":" + tiny_tag(500)

    // UTF-8 txt.slice cache (>= 64 bytes with multi-byte chars, forward + backward + overlapping)
    let u = "0123456789—é中🚀abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789—é中🚀"
    let s1 = txt.slice(text: u, start: 10, end: 14)
    let s2 = txt.slice(text: u, start: 14, end: 18)
    let s3 = txt.slice(text: u, start: 10, end: 14)
    let s4 = txt.slice(text: u, start: 76, end: 80)
    let utf8_ok = s1 == "—é中🚀" && s2 == "abcd" && s3 == "—é中🚀" && s4 == "—é中🚀"

    { while_sum:, for_sum:, if_res:, match_res:, short_ok:, coal_res:, err_fb_res:, nested_fb_res:, closure_res:, dup_res:, inline_res:, utf8_ok: }
  }
}
"#,
    )
    .unwrap();

    let (ok, res) = run_dado(&["run", &liveness_src.to_string_lossy()]);
    assert!(ok, "liveness torture test failed: {}", res);
    let out = &res["out"];
    assert_eq!(out["while_sum"], 66); // (10+1)+(20+2)+(30+3)
    assert_eq!(out["for_sum"], 69); // (10+3)+(20+3)+(30+3)
    assert_eq!(out["if_res"], 13); // 10 + 3
    assert_eq!(out["match_res"], 53); // 30 + (3+10) + (7+3)
    assert_eq!(out["short_ok"], true);
    assert_eq!(out["coal_res"], 30); // 20 + 10
    assert_eq!(out["err_fb_res"], 60); // 10+20+30
    assert_eq!(out["nested_fb_res"], 303); // 3*100 + 3
    assert_eq!(out["closure_res"], 70); // 20+30+(10+10)
    assert_eq!(out["dup_res"], 6); // 3+3
    assert_eq!(out["inline_res"], "neg:zero:small:med:big");
    assert_eq!(out["utf8_ok"], true);

    // 2. Perceus-lite zero-copy COW reduction proof:
    //    Linearly passing list/record through pure functions and `let mut a = xs; a.push(...)`
    //    MUST achieve `cow_list_clones == 0` and `cow_record_clones == 0`!
    let cow_zero_src = tmp.path().join("cow_zero.dado");
    std::fs::write(
        &cow_zero_src,
        r#"
fn append_one(xs: list<int>, v: int) -> list<int> {
  let mut a = xs
  a.push(v)
  a
}

fn wrap_append(r: { items: list<int>, count: int }, v: int) -> { items: list<int>, count: int } {
  let mut items = r.items
  items.push(v)
  { items:, count: items.len }
}

cell zero_cow {
  in {}
  out { len1: int, len2: int, last2: int }
  run {
    let mut xs: list<int> = []
    let mut i = 0
    while i < 50 {
      xs = append_one(xs, i)
      i = i + 1
    }
    let len1 = xs.len

    let mut box_r = { items: xs, count: len1 }
    let mut j = 0
    while j < 50 {
      box_r = wrap_append(box_r, j + 100)
      j = j + 1
    }
    let len2 = box_r.items.len
    let last2 = box_r.items[len2 - 1]
    { len1:, len2:, last2: }
  }
}
"#,
    )
    .unwrap();

    let (ok, cow_res) = run_dado(&["run", &cow_zero_src.to_string_lossy(), "--profile"]);
    assert!(ok, "zero_cow run failed: {}", cow_res);
    assert_eq!(cow_res["out"]["len1"], 50);
    assert_eq!(cow_res["out"]["len2"], 100);
    assert_eq!(cow_res["out"]["last2"], 149);
    assert_eq!(
        cow_res["profile"]["cow_list_clones"], 0,
        "Perceus-lite MoveLocal/MoveLocalField should eliminate all avoidable list COW clones: {}",
        cow_res["profile"]
    );
    assert_eq!(
        cow_res["profile"]["cow_record_clones"], 0,
        "Perceus-lite should have 0 record COW clones: {}",
        cow_res["profile"]
    );

    // 3. True shared snapshot MUST still preserve COW isolation (never mutate aliased snapshot!)
    let cow_shared_src = tmp.path().join("cow_shared.dado");
    std::fs::write(
        &cow_shared_src,
        r#"
cell shared_cow {
  in {}
  out { snap_len: int, cur_len: int }
  run {
    let mut xs = [1, 2, 3]
    let snap = xs
    xs.push(4)
    { snap_len: snap.len, cur_len: xs.len }
  }
}
"#,
    )
    .unwrap();
    let (ok, sh_res) = run_dado(&["run", &cow_shared_src.to_string_lossy(), "--profile"]);
    assert!(ok, "shared_cow run failed: {}", sh_res);
    assert_eq!(sh_res["out"]["snap_len"], 3);
    assert_eq!(sh_res["out"]["cur_len"], 4);
    assert!(
        sh_res["profile"]["cow_list_clones"].as_u64().unwrap_or(0) >= 1,
        "aliased mutation must trigger COW clone: {}",
        sh_res["profile"]
    );

    // 4. `dado trace` snapshot integrity: MoveLocal MUST be disabled when tracing so `a` stays visible!
    let trace_src = tmp.path().join("trace_keep.dado");
    std::fs::write(
        &trace_src,
        r#"
cell trace_keep {
  in {}
  out { n: int }
  run {
    let a = [1, 2, 3]
    let mut b = a
    b.push(4)
    { n: b.len }
  }
}
"#,
    )
    .unwrap();
    let (ok, tr_res) = run_dado(&["trace", &trace_src.to_string_lossy(), "--line", "9"]);
    assert!(ok, "dado trace --line 9 failed: {}", tr_res);
    let bp = tr_res["events"]
        .as_array()
        .and_then(|arr| arr.iter().find(|e| e["kind"] == "breakpoint"))
        .expect("expected breakpoint trace event on line 9");
    assert_eq!(
        bp["val"]["a"],
        serde_json::json!([1, 2, 3]),
        "dado trace breakpoint must retain local 'a' intact after last use (MoveLocal disabled under trace): {}",
        tr_res
    );
}

#[test]
fn test_v07_audit_regression_fixes() {
    let tmp = tempfile::tempdir().unwrap();

    // 1. P1-1: Leaf fn inliner MUST respect local shadowing of pack/TaggedEnum names
    //    so `RuntimeScope::PureFn` isolation (`ISO001`) is identically enforced under `dado run` and `dado trace`.
    let shadow_src = tmp.path().join("p1_1_pack_shadow_iso.dado");
    std::fs::write(
        &shadow_src,
        r#"
cell worker {
  in { x: int }
  out { y: int }
  run { { y: x + 1 } }
}

fn run_cb(cb: any) -> any {
  let txt = { trim: cb }
  txt.trim(1)
}

wire entry {
  in {}
  out { res: any }
  run {
    let cb = x => worker(x: x)
    { res: run_cb(cb) }
  }
}
"#,
    )
    .unwrap();
    let shadow_s = shadow_src.to_string_lossy().to_string();
    let (ok_run, run_v) = run_dado(&["run", &shadow_s]);
    assert!(!ok_run, "dado run must reject cell call inside shadowed pure fn: {}", run_v);
    assert_eq!(
        run_v["code"], "ISO001",
        "dado run must report ISO001 when pure fn invokes cell closure via shadowed pack name: {}",
        run_v
    );
    let (ok_tr, tr_v) = run_dado(&["trace", &shadow_s]);
    assert!(!ok_tr, "dado trace must reject cell call inside shadowed pure fn: {}", tr_v);
    assert_eq!(
        tr_v["fault"]["code"], "ISO001",
        "dado trace must identically report ISO001: {}",
        tr_v
    );

    // 2. P1-2: `Op::CallFnMapped` must not move-clobber shared `src_idx` on duplicate parameter names.
    let dup_param_src = tmp.path().join("p1_2_dup_param_named.dado");
    std::fs::write(
        &dup_param_src,
        r#"
fn f(a: int, a: int) -> int { a }

cell main {
  in {}
  out { v: int }
  run { { v: f(a: 42) } }
}
"#,
    )
    .unwrap();
    let (ok_dup, dup_v) = run_dado(&["run", &dup_param_src.to_string_lossy()]);
    assert!(ok_dup, "named call to fn with duplicate param names must succeed: {}", dup_v);
    assert_eq!(dup_v["out"]["v"], 42, "expected f(a: 42) == 42, got: {}", dup_v);

    // 3. P2-1: `Op::MoveLocalField` cold fault paths MUST restore local slot so `FaultSnapshot.locals`
    //    displays the actual value (not `null`) for unique Rc FLD002, shared Rc FLD002, and FLD003.
    let move_fld_src = tmp.path().join("p2_1_move_local_field_fault.dado");
    std::fs::write(
        &move_fld_src,
        r#"
cell main {
  in {}
  out { v: any }
  run {
    let rec: any = { a: 1, b: "ok" }
    { v: rec.missing }
  }
}
"#,
    )
    .unwrap();
    let (ok_fld, fld_v) = run_dado(&["run", &move_fld_src.to_string_lossy()]);
    assert!(!ok_fld, "missing field access must fault FLD002: {}", fld_v);
    assert_eq!(fld_v["code"], "FLD002", "expected FLD002 fault: {}", fld_v);
    assert_eq!(
        fld_v["locals"]["rec"],
        serde_json::json!({ "a": 1, "b": "ok" }),
        "FaultSnapshot.locals must preserve real record value instead of null: {}",
        fld_v
    );

    let move_fld_shared_src = tmp.path().join("p2_1_move_local_field_shared_fault.dado");
    std::fs::write(
        &move_fld_shared_src,
        r#"
cell main {
  in {}
  out { v: any }
  run {
    let rec: any = { a: 1 }
    let keep = rec
    { v: [rec.missing, keep] }
  }
}
"#,
    )
    .unwrap();
    let (ok_flds, flds_v) = run_dado(&["run", &move_fld_shared_src.to_string_lossy()]);
    assert!(!ok_flds && flds_v["code"] == "FLD002", "expected shared FLD002: {}", flds_v);
    assert_eq!(
        flds_v["locals"]["rec"],
        serde_json::json!({ "a": 1 }),
        "FaultSnapshot.locals must preserve shared record value: {}",
        flds_v
    );

    let move_fld_ty_src = tmp.path().join("p2_1_move_local_field_fld003.dado");
    std::fs::write(
        &move_fld_ty_src,
        r#"
cell main {
  in {}
  out { v: any }
  run {
    let num: any = 123
    { v: num.nope }
  }
}
"#,
    )
    .unwrap();
    let (ok_fld3, fld3_v) = run_dado(&["run", &move_fld_ty_src.to_string_lossy()]);
    assert!(!ok_fld3 && fld3_v["code"] == "FLD003", "expected FLD003: {}", fld3_v);
    assert_eq!(
        fld3_v["locals"]["num"],
        serde_json::json!(123),
        "FaultSnapshot.locals must preserve non-record local value on FLD003: {}",
        fld3_v
    );
}

// =========================================================================
// Leap 2 (`v0.8.0-native-aot`): Pure Dado C99 AOT Backend End-to-End Tests
// =========================================================================

fn run_native_bin(bin: &std::path::Path, args: &[&str]) -> (bool, Value, String) {
    let out = Command::new(bin)
        .args(args)
        .output()
        .unwrap_or_else(|e| panic!("failed to execute native binary {}: {}", bin.display(), e));
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    let parsed: Value = serde_json::from_str(&stdout).unwrap_or_else(|e| {
        panic!(
            "invalid JSON from native bin {} {:?}: {}\nstdout: {}\nstderr: {}",
            bin.display(),
            args,
            e,
            stdout,
            stderr
        )
    });
    (out.status.success(), parsed, stderr)
}

fn find_test_c_compiler() -> String {
    for cc in ["clang", "gcc", "cc"] {
        if let Ok(out) = Command::new(cc).arg("--version").output() {
            if out.status.success() {
                return cc.to_string();
            }
        }
    }
    panic!("no C99 compiler (clang/gcc/cc) found on PATH for Leap 2 native AOT tests");
}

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
fn test_v081_http_package_check_and_pure_fn_unit_tests() {
    let root = workspace_root();
    let http_mod = root.join("packages/http/mod.dado").to_string_lossy().to_string();
    let fetch_main = root.join("examples/http_fetch/main.dado").to_string_lossy().to_string();

    // 1. Strict static check: 0 diagnostics, 0 repairs, minimal `exec` capability only.
    let (ok_pkg, chk_pkg) = run_dado(&["check", &http_mod]);
    assert!(ok_pkg, "packages/http/mod.dado check failed: {}", chk_pkg);
    assert_eq!(chk_pkg["ok"], true);
    assert_eq!(chk_pkg["diagnostics"].as_array().unwrap().len(), 0);
    assert_eq!(chk_pkg["repairs"].as_array().unwrap().len(), 0);
    assert_eq!(chk_pkg["caps"], serde_json::json!(["exec"]));

    let (ok_ex, chk_ex) = run_dado(&["check", &fetch_main]);
    assert!(ok_ex, "examples/http_fetch/main.dado check failed: {}", chk_ex);
    assert_eq!(chk_ex["ok"], true);
    assert_eq!(chk_ex["diagnostics"].as_array().unwrap().len(), 0);
    assert_eq!(chk_ex["repairs"].as_array().unwrap().len(), 0);
    assert_eq!(chk_ex["caps"], serde_json::json!(["exec"]));

    // 2. Offline pure-fn unit tests via `dado test --fn`
    let tmp = tempfile::tempdir().unwrap();

    let url_cases = tmp.path().join("url_cases.json");
    std::fs::write(
        &url_cases,
        serde_json::to_string(&serde_json::json!([
            {"name": "http_local", "args": ["http://127.0.0.1:8080/hello"], "expect": true},
            {"name": "https_upper", "args": ["HTTPS://example.com/a?x=1&y=2"], "expect": true},
            {"name": "reject_file", "args": ["file:///etc/passwd"], "expect": false},
            {"name": "reject_gopher", "args": ["gopher://127.0.0.1/"], "expect": false},
            {"name": "reject_leading_dash", "args": ["--config /tmp/x"], "expect": false},
            {"name": "reject_short_flag", "args": ["-K"], "expect": false},
            {"name": "reject_space", "args": ["http://example.com/a b"], "expect": false},
            {"name": "reject_crlf", "args": ["http://example.com/a\r\nX-Inject: 1"], "expect": false},
            {"name": "reject_nul", "args": ["http://example.com/a\u{0000}b"], "expect": false},
            {"name": "reject_empty_host", "args": ["http:///path"], "expect": false},
            {"name": "reject_empty", "args": [""], "expect": false}
        ]))
        .unwrap(),
    )
    .unwrap();
    let (ok_u, tu) = run_dado(&[
        "test",
        &http_mod,
        "--fn",
        "validate_http_url",
        "--cases",
        &url_cases.to_string_lossy(),
    ]);
    assert!(ok_u, "validate_http_url unit tests failed: {}", tu);
    assert_eq!(tu["passed"], 11);
    assert_eq!(tu["failed"], 0);

    let hdr_cases = tmp.path().join("hdr_cases.json");
    std::fs::write(
        &hdr_cases,
        serde_json::to_string(&serde_json::json!([
            {"name": "custom_ok", "args": ["X-Custom-Header", "hello world"], "expect": true},
            {"name": "auth_ok", "args": ["Authorization", "Bearer tok_123"], "expect": true},
            {"name": "empty_val_ok", "args": ["X-Empty", ""], "expect": true},
            {"name": "empty_name", "args": ["", "v"], "expect": false},
            {"name": "space_in_name", "args": ["Bad Name", "v"], "expect": false},
            {"name": "colon_in_name", "args": ["Bad:Name", "v"], "expect": false},
            {"name": "crlf_in_val", "args": ["X-Bad", "a\r\nb"], "expect": false},
            {"name": "lf_in_val", "args": ["X-Bad", "a\nb"], "expect": false},
            {"name": "nul_in_val", "args": ["X-Bad", "a\u{0000}b"], "expect": false}
        ]))
        .unwrap(),
    )
    .unwrap();
    let (ok_h, th) = run_dado(&[
        "test",
        &http_mod,
        "--fn",
        "validate_header_pair",
        "--cases",
        &hdr_cases.to_string_lossy(),
    ]);
    assert!(ok_h, "validate_header_pair unit tests failed: {}", th);
    assert_eq!(th["passed"], 9);
    assert_eq!(th["failed"], 0);

    // 3. `parse_curl_response`: 100 Continue + 302 redirect + final 200 OK headers, literal HTTP/ body, and HTTP_TOO_LARGE
    let multi_raw = concat!(
        "HTTP/1.1 100 Continue\r\n\r\n",
        "HTTP/1.1 302 Found\r\nLocation: /final\r\nX-Stale: old\r\n\r\n",
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nX-Trace: abc\r\nX-Multi: one\r\nX-Multi: two\r\n\r\n",
        "{\"ok\":true}\n__DADO_HTTP_META__:200"
    );
    let (ok_p1, tp1) = run_dado(&[
        "test",
        &http_mod,
        "--fn",
        "parse_curl_response",
        "--args",
        &serde_json::to_string(&serde_json::json!([multi_raw, 1024])).unwrap(),
    ]);
    assert!(ok_p1, "parse_curl_response redirect test failed: {}", tp1);
    assert_eq!(tp1["out"]["ok"], true);
    assert_eq!(tp1["out"]["status"], 200);
    assert_eq!(tp1["out"]["body"], "{\"ok\":true}");
    assert_eq!(tp1["out"]["headers"]["content-type"], "application/json");
    assert_eq!(tp1["out"]["headers"]["x-trace"], "abc");
    assert_eq!(tp1["out"]["headers"]["x-multi"], "one, two");
    assert!(tp1["out"]["headers"].get("x-stale").is_none());

    let literal_http_body = "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\n\r\nHTTP/1.1 literal body\n__DADO_HTTP_META__:200";
    let (ok_p2, tp2) = run_dado(&[
        "test",
        &http_mod,
        "--fn",
        "parse_curl_response",
        "--args",
        &serde_json::to_string(&serde_json::json!([literal_http_body, 1024])).unwrap(),
    ]);
    assert!(ok_p2, "parse_curl_response literal HTTP body failed: {}", tp2);
    assert_eq!(tp2["out"]["body"], "HTTP/1.1 literal body");

    let oversized_raw = "HTTP/1.1 200 OK\r\n\r\n0123456789\n__DADO_HTTP_META__:200";
    let (ok_p3, tp3) = run_dado(&[
        "test",
        &http_mod,
        "--fn",
        "parse_curl_response",
        "--args",
        &serde_json::to_string(&serde_json::json!([oversized_raw, 5])).unwrap(),
    ]);
    assert!(ok_p3, "parse_curl_response max_bytes test failed: {}", tp3);
    assert_eq!(tp3["out"]["err"], "HTTP_TOO_LARGE");
}

#[test]
fn test_v081_http_fetch_local_server_vm_and_native_aot() {
    use std::io::{Read, Write};
    use std::net::{Shutdown, TcpListener, TcpStream};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    fn read_http_req(stream: &mut TcpStream) -> Option<(String, String, Vec<(String, String)>, String)> {
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
        let mut buf: Vec<u8> = Vec::new();
        let mut chunk = [0u8; 4096];
        let header_end = loop {
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos;
            }
            match stream.read(&mut chunk) {
                Ok(0) => return None,
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
                Err(_) => return None,
            }
        };
        let header_str = String::from_utf8_lossy(&buf[..header_end]).to_string();
        let mut lines = header_str.split("\r\n");
        let req_line = lines.next()?;
        let mut parts = req_line.split_whitespace();
        let method = parts.next()?.to_string();
        let path = parts.next()?.to_string();

        let mut headers = Vec::new();
        let mut content_len: usize = 0;
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                let kl = k.trim().to_ascii_lowercase();
                let vt = v.trim().to_string();
                if kl == "content-length" {
                    content_len = vt.parse::<usize>().unwrap_or(0);
                }
                headers.push((kl, vt));
            }
        }
        let body_start = header_end + 4;
        while buf.len() < body_start + content_len {
            match stream.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
                Err(_) => break,
            }
        }
        let end = (body_start + content_len).min(buf.len());
        let body = String::from_utf8_lossy(&buf[body_start..end]).to_string();
        Some((method, path, headers, body))
    }

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind local test http server");
    let addr = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let hits = Arc::new(AtomicUsize::new(0));
    let stop_bg = Arc::clone(&stop);
    let hits_bg = Arc::clone(&hits);

    let server_thread = std::thread::spawn(move || {
        for incoming in listener.incoming() {
            if stop_bg.load(Ordering::SeqCst) {
                break;
            }
            let Ok(mut stream) = incoming else { continue };
            if stop_bg.load(Ordering::SeqCst) {
                break;
            }
            let Some((method, path, req_headers, req_body)) = read_http_req(&mut stream) else {
                continue;
            };
            hits_bg.fetch_add(1, Ordering::SeqCst);

            let resp = match (method.as_str(), path.as_str()) {
                ("GET", "/hello") => {
                    let body = r#"{"greeting":"hello","pkg":"@http"}"#;
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nX-Dado-Test: from-local\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    )
                }
                ("HEAD", "/hello") => {
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nX-Head-Only: yes\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string()
                }
                ("GET", "/redirect") => {
                    "HTTP/1.1 302 Found\r\nLocation: /hello\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string()
                }
                ("POST", "/echo") => {
                    let tag = req_headers
                        .iter()
                        .find(|(k, _)| k == "x-client-tag")
                        .map(|(_, v)| v.as_str())
                        .unwrap_or("none");
                    let ct = req_headers
                        .iter()
                        .find(|(k, _)| k == "content-type")
                        .map(|(_, v)| v.as_str())
                        .unwrap_or("");
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nX-Echo-Tag: {}\r\nX-Req-Ct: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        tag,
                        ct,
                        req_body.len(),
                        req_body
                    )
                }
                _ => {
                    let body = r#"{"error":"not_found"}"#;
                    format!(
                        "HTTP/1.1 404 Not Found\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    )
                }
            };
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
            let _ = stream.shutdown(Shutdown::Write);
        }
    });

    let base_url = format!("http://127.0.0.1:{}", addr.port());
    let fetch_main = workspace_root()
        .join("examples/http_fetch/main.dado")
        .to_string_lossy()
        .to_string();

    // 1. VM (`dado run`): GET /hello, GET /redirect, POST /echo, HEAD /hello
    let url_hello = format!("{}/hello", base_url);
    let url_redir = format!("{}/redirect", base_url);
    let url_echo = format!("{}/echo", base_url);
    let post_body = r#"{"msg":"dado","n":42}"#;
    let post_headers = r#"{"X-Client-Tag":"parity-check"}"#;

    let (ok_g, vm_get) = run_dado(&["run", &fetch_main, "--url", &url_hello]);
    assert!(ok_g, "VM GET /hello failed: {}", vm_get);
    assert_eq!(vm_get["out"]["ok"], true);
    assert_eq!(vm_get["out"]["status"], 200);
    assert_eq!(vm_get["out"]["headers"]["x-dado-test"], "from-local");
    assert_eq!(vm_get["out"]["json"]["greeting"], "hello");
    assert_eq!(vm_get["out"]["json"]["pkg"], "@http");

    let (ok_r, vm_redir) = run_dado(&["run", &fetch_main, "--url", &url_redir]);
    assert!(ok_r, "VM GET /redirect failed: {}", vm_redir);
    assert_eq!(vm_redir["out"]["ok"], true);
    assert_eq!(vm_redir["out"]["status"], 200);
    assert_eq!(vm_redir["out"]["headers"]["x-dado-test"], "from-local");
    assert_eq!(vm_redir["out"]["json"]["greeting"], "hello");

    let (ok_p, vm_post) = run_dado(&[
        "run",
        &fetch_main,
        "--url",
        &url_echo,
        "--method",
        "POST",
        "--body",
        post_body,
        "--headers",
        post_headers,
    ]);
    assert!(ok_p, "VM POST /echo failed: {}", vm_post);
    assert_eq!(vm_post["out"]["ok"], true);
    assert_eq!(vm_post["out"]["status"], 200);
    assert_eq!(vm_post["out"]["headers"]["x-echo-tag"], "parity-check");
    assert_eq!(vm_post["out"]["headers"]["x-req-ct"], "application/json");
    assert_eq!(vm_post["out"]["json"], serde_json::json!({"msg": "dado", "n": 42}));

    let (ok_hd, vm_head) = run_dado(&[
        "run",
        &fetch_main,
        "--url",
        &url_hello,
        "--method",
        "HEAD",
    ]);
    assert!(ok_hd, "VM HEAD /hello failed: {}", vm_head);
    assert_eq!(vm_head["out"]["ok"], true);
    assert_eq!(vm_head["out"]["status"], 200);
    assert_eq!(vm_head["out"]["headers"]["x-head-only"], "yes");
    assert_eq!(vm_head["out"]["body"], "");

    // 2. Security guards (must reject BEFORE hitting local server / curl)
    let hits_before_guard = hits.load(Ordering::SeqCst);
    let (ok_file, v_file) = run_dado(&["run", &fetch_main, "--url", "file:///etc/passwd"]);
    assert!(!ok_file);
    assert_eq!(v_file["code"], "HTTP_INVALID_URL", "expected HTTP_INVALID_URL: {}", v_file);

    let (ok_flag, v_flag) = run_dado(&["run", &fetch_main, "--url", "--config /tmp/x"]);
    assert!(!ok_flag);
    assert_eq!(v_flag["code"], "HTTP_INVALID_URL", "expected HTTP_INVALID_URL: {}", v_flag);

    let (ok_crlf, v_crlf) = run_dado(&[
        "run",
        &fetch_main,
        "--url",
        &url_hello,
        "--headers",
        "{\"X-Bad\":\"a\\r\\nb\"}",
    ]);
    assert!(!ok_crlf);
    assert_eq!(v_crlf["code"], "HTTP_INVALID_HEADER", "expected HTTP_INVALID_HEADER: {}", v_crlf);
    assert_eq!(
        hits.load(Ordering::SeqCst),
        hits_before_guard,
        "rejected URL/header must never reach the HTTP server"
    );

    // 3. Native C99 AOT build (`dado build --native`) -> 100% parity against the same local server!
    let tmp = tempfile::tempdir().unwrap();
    let bin_path = tmp.path().join(if cfg!(windows) { "http_fetch.exe" } else { "http_fetch" });
    let (ok_b, bres) = run_dado(&[
        "build",
        &fetch_main,
        "--native",
        "-o",
        &bin_path.to_string_lossy(),
    ]);
    assert!(ok_b, "http_fetch --native build failed: {}", bres);
    assert_eq!(bres["mode"], "native");
    assert_eq!(bres["modules"], 2);

    let (ok_ng, nat_get, _) = run_native_bin(&bin_path, &["--url", &url_hello]);
    assert!(ok_ng, "native GET /hello failed: {}", nat_get);
    assert_eq!(nat_get["out"], vm_get["out"]);

    let (ok_nr, nat_redir, _) = run_native_bin(&bin_path, &["--url", &url_redir]);
    assert!(ok_nr, "native GET /redirect failed: {}", nat_redir);
    assert_eq!(nat_redir["out"], vm_redir["out"]);

    let (ok_np, nat_post, _) = run_native_bin(
        &bin_path,
        &[
            "--url",
            &url_echo,
            "--method",
            "POST",
            "--body",
            post_body,
            "--headers",
            post_headers,
        ],
    );
    assert!(ok_np, "native POST /echo failed: {}", nat_post);
    assert_eq!(nat_post["out"], vm_post["out"]);

    let hits_before_nat_guard = hits.load(Ordering::SeqCst);
    let (ok_nfile, vn_file, _) = run_native_bin(&bin_path, &["--url", "file:///etc/passwd"]);
    assert!(!ok_nfile);
    assert_eq!(vn_file["code"], "HTTP_INVALID_URL", "native expected HTTP_INVALID_URL: {}", vn_file);

    let (ok_ncrlf, vn_crlf, _) = run_native_bin(
        &bin_path,
        &["--url", &url_hello, "--headers", "{\"X-Bad\":\"a\\r\\nb\"}"],
    );
    assert!(!ok_ncrlf);
    assert_eq!(vn_crlf["code"], "HTTP_INVALID_HEADER", "native expected HTTP_INVALID_HEADER: {}", vn_crlf);
    assert_eq!(hits.load(Ordering::SeqCst), hits_before_nat_guard);

    // Cleanly shut down background test server
    stop.store(true, Ordering::SeqCst);
    let _ = TcpStream::connect(addr);
    let _ = server_thread.join();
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

fn run_dado_env(args: &[&str], envs: &[(&str, &str)]) -> (bool, Value) {
    let mut cmd = Command::new(dado_bin());
    cmd.args(args);
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let out = cmd.output().expect("failed to execute dado");
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let parsed: Value = serde_json::from_str(&stdout).unwrap_or_else(|e| {
        panic!(
            "invalid JSON from dado {:?} (envs={:?}): {}\nstdout: {}\nstderr: {}",
            args,
            envs,
            e,
            stdout,
            String::from_utf8_lossy(&out.stderr)
        )
    });
    (out.status.success(), parsed)
}

#[test]
fn test_v010_native_selfhost_engine_and_vm_parity() {
    let ws = workspace_root();
    let digest_main = ws.join("examples/digest/main.dado");
    let selfhost_main = ws.join("selfhost/main.dado");
    let boot_ast = ws.join("selfhost/bootstrap.ast.json.gz");
    let tmp = tempfile::tempdir().unwrap();
    let items_json = tmp.path().join("items.json");
    std::fs::write(
        &items_json,
        r#"[{"id":"a","title":"alpha","score":10},{"id":"b","title":"beta","score":50},{"id":"c","title":"gamma","score":30}]"#,
    )
    .unwrap();

    // 1. Verify default binary activates embedded native selfhost engine and switches cleanly to VM
    let (h_ok, h_def) = run_dado(&["--help"]);
    assert!(h_ok, "dado --help failed: {}", h_def);
    assert_eq!(h_def["frontend"], "selfhost");
    if std::env::var("DADO_DISABLE_NATIVE_SELFHOST").ok().as_deref() != Some("1") {
        assert_eq!(
            h_def["selfhost_engine"], "native",
            "expected embedded native selfhost engine by default: {}",
            h_def
        );
    }
    let (hv_ok, h_vm) = run_dado_env(&["--help"], &[("DADO_FRONTEND", "vm")]);
    assert!(hv_ok && h_vm["selfhost_engine"] == "vm", "DADO_FRONTEND=vm failed: {}", h_vm);

    let (hb_ok, h_boot) = run_dado_env(
        &["--help"],
        &[("DADO_BOOTSTRAP_AST", &boot_ast.to_string_lossy())],
    );
    assert!(
        hb_ok && h_boot["selfhost_engine"] == "vm",
        "DADO_BOOTSTRAP_AST must force VM fallback: {}",
        h_boot
    );

    // 2. Full command cross-verification: default native vs DADO_FRONTEND=vm
    let digest_s = digest_main.to_string_lossy().to_string();
    let items_s = items_json.to_string_lossy().to_string();
    let selfhost_s = selfhost_main.to_string_lossy().to_string();

    let parity_cmds: Vec<Vec<&str>> = vec![
        vec!["check", &digest_s],
        vec!["check", &selfhost_s],
        vec!["run", &digest_s, "--path", &items_s],
        vec!["map", &selfhost_s],
        vec!["def", &selfhost_s, "selfhost_compile"],
        vec!["refs", &selfhost_s, "norm_path"],
        vec!["inspect", &selfhost_s, "selfhost_compile"],
    ];
    for args in parity_cmds {
        let (ok_nat, v_nat) = run_dado(&args);
        let (ok_vm, v_vm) = run_dado_env(&args, &[("DADO_FRONTEND", "vm")]);
        assert!(ok_nat, "native {:?} failed: {}", args, v_nat);
        assert!(ok_vm, "vm {:?} failed: {}", args, v_vm);
        assert_eq!(
            v_nat, v_vm,
            "native vs VM output mismatch for {:?}",
            args
        );
    }

    // 3. Refactor rename dry-run parity on an isolated temp project
    let ref_file = tmp.path().join("ref_test.dado");
    std::fs::write(
        &ref_file,
        r#"fn helper(x: int) -> int { x + 1 }
cell main_cell {
  in  { n: int = 5 }
  out { y: int }
  run { { y: helper(n) } }
}
"#,
    )
    .unwrap();
    let ref_s = ref_file.to_string_lossy().to_string();
    let (rn_ok, rn_nat) = run_dado(&["refactor", "rename", &ref_s, "helper", "helper2"]);
    let (rv_ok, rn_vm) = run_dado_env(
        &["refactor", "rename", &ref_s, "helper", "helper2"],
        &[("DADO_FRONTEND", "vm")],
    );
    assert!(rn_ok && rv_ok, "refactor rename failed: nat={} vm={}", rn_nat, rn_vm);
    assert_eq!(rn_nat, rn_vm, "native vs VM refactor rename mismatch");

    // 4. `dado build --emit-c` byte-for-byte parity between native and VM frontends
    let c_nat = tmp.path().join("digest_nat.c");
    let c_vm = tmp.path().join("digest_vm.c");
    let (cn_ok, cn_res) = run_dado(&["build", &digest_s, "--emit-c", &c_nat.to_string_lossy()]);
    let (cv_ok, cv_res) = run_dado_env(
        &["build", &digest_s, "--emit-c", &c_vm.to_string_lossy()],
        &[("DADO_FRONTEND", "vm")],
    );
    assert!(cn_ok, "native emit-c failed: {}", cn_res);
    assert!(cv_ok, "vm emit-c failed: {}", cv_res);
    assert_eq!(
        std::fs::read(&c_nat).unwrap(),
        std::fs::read(&c_vm).unwrap(),
        "emitted C99 source diverged between native and VM frontends"
    );

    // 5. DADO_BOOTSTRAP_AST override check
    let (bo_ok, bo_res) = run_dado_env(
        &["check", &digest_s],
        &[("DADO_BOOTSTRAP_AST", &boot_ast.to_string_lossy())],
    );
    assert!(bo_ok && bo_res["ok"] == true, "DADO_BOOTSTRAP_AST check failed: {}", bo_res);
}

#[test]
fn test_v010_native_selfhost_sandbox_and_bootstrap_c_snapshot() {
    let tmp = tempfile::tempdir().unwrap();
    let proj = tmp.path().join("proj");
    let pkg_dir = proj.join("vendor").join("goodpkg");
    let outside = tmp.path().join("outside_secret.dado");
    std::fs::create_dir_all(&pkg_dir).unwrap();
    std::fs::write(
        &outside,
        "fn leak() -> int { 42 }\n",
    )
    .unwrap();
    std::fs::write(
        pkg_dir.join("mod.dado"),
        "fn ok_fn() -> int { 1 }\n",
    )
    .unwrap();
    std::fs::write(
        proj.join("dado.toml"),
        "[project]\nname = \"sbx\"\nentry = \"main.dado\"\n\n[packages]\ngoodpkg = { path = \"./vendor/goodpkg\" }\n",
    )
    .unwrap();

    // 1. Lexical traversal `@goodpkg/../...` rejected with MOD004 under native frontend
    let trav_main = proj.join("trav.dado");
    std::fs::write(
        &trav_main,
        "use \"@goodpkg/../../outside_secret.dado\" { leak }\ncell c { out { v: int } run { { v: leak() } } }\n",
    )
    .unwrap();
    let (tok, tres) = run_dado(&["check", &trav_main.to_string_lossy()]);
    assert!(!tok, "expected traversal failure: {}", tres);
    let tdiags = tres["diagnostics"].as_array().expect("diagnostics");
    assert!(
        tdiags.iter().any(|d| d["code"] == "MOD004"),
        "expected MOD004 on lexical traversal: {}",
        tres
    );

    // 2. Symlink escape inside `@goodpkg` rejected with MOD004 under native frontend
    let sym_path = pkg_dir.join("escape.dado");
    #[cfg(unix)]
    let sym_created = std::os::unix::fs::symlink(&outside, &sym_path).is_ok();
    #[cfg(windows)]
    let sym_created = std::os::windows::fs::symlink_file(&outside, &sym_path).is_ok();
    if sym_created {
        let sym_main = proj.join("sym.dado");
        std::fs::write(
            &sym_main,
            "use \"@goodpkg/escape.dado\" { leak }\ncell c { out { v: int } run { { v: leak() } } }\n",
        )
        .unwrap();
        let (sok, sres) = run_dado(&["check", &sym_main.to_string_lossy()]);
        assert!(!sok, "expected symlink escape failure: {}", sres);
        let sdiags = sres["diagnostics"].as_array().expect("diagnostics");
        assert!(
            sdiags.iter().any(|d| d["code"] == "MOD004"),
            "expected MOD004 on symlink escape under native frontend: {}",
            sres
        );
    }

    // 3. Zero host disk writes during compile/IDE commands on valid project
    let clean_proj = tmp.path().join("clean_proj");
    std::fs::create_dir_all(&clean_proj).unwrap();
    let clean_main = clean_proj.join("main.dado");
    std::fs::write(
        &clean_main,
        "cell hi { out { v: int } run { { v: 7 } } }\n",
    )
    .unwrap();
    let before: Vec<_> = std::fs::read_dir(&clean_proj)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    let (ok1, r1) = run_dado(&["check", &clean_main.to_string_lossy()]);
    let (ok2, r2) = run_dado(&["map", &clean_main.to_string_lossy()]);
    let (ok3, r3) = run_dado(&["ast", &clean_main.to_string_lossy()]);
    assert!(ok1 && ok2 && ok3, "clean commands failed: {} {} {}", r1, r2, r3);
    let after: Vec<_> = std::fs::read_dir(&clean_proj)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(before, after, "native selfhost must never write files to project directory");

    // 4. Verify committed `selfhost/bootstrap.c.gz` is clean, LF-only, and contains no host paths
    let c_gz_path = workspace_root().join("selfhost/bootstrap.c.gz");
    assert!(c_gz_path.is_file(), "missing selfhost/bootstrap.c.gz");
    let raw_gz = std::fs::read(&c_gz_path).unwrap();
    let mut dec = flate2::read::GzDecoder::new(raw_gz.as_slice());
    let mut c_text = String::new();
    std::io::Read::read_to_string(&mut dec, &mut c_text).unwrap();
    assert!(!c_text.contains('\r'), "bootstrap.c.gz must use deterministic LF line endings");
    assert!(
        c_text.contains("dado_selfhost_invoke_json"),
        "bootstrap.c.gz missing embedded C ABI entry"
    );
    assert!(
        !c_text.contains("C:/Users/") && !c_text.contains("/home/") && !c_text.contains("C:\\Users\\"),
        "bootstrap.c.gz must not contain host absolute paths"
    );
}

#[test]
fn test_v010_native_selfhost_debug_alloc_20x_loop_zero_leaks() {
    let ws = workspace_root();
    let rt_h = std::fs::read_to_string(ws.join("crates/dado-cli/src/runtime_c/dado_rt.h")).unwrap();
    let raw_gz = std::fs::read(ws.join("selfhost/bootstrap.c.gz")).unwrap();
    let mut dec = flate2::read::GzDecoder::new(raw_gz.as_slice());
    let mut boot_c = String::new();
    std::io::Read::read_to_string(&mut dec, &mut boot_c).unwrap();

    let tmp = tempfile::tempdir().unwrap();
    let harness_c = tmp.path().join("embed_stress.c");
    let driver = r#"
#include <assert.h>

typedef struct MockCtx {
    int write_hits;
    int force_mod004;
    int force_stat_mod004;
    int force_empty_file;
    int use_pkg_source;
} MockCtx;

static char* mock_dup(const char* s, size_t* out_len) {
    size_t n = strlen(s);
    char* p = (char*)malloc(n + 1);
    memcpy(p, s, n + 1);
    *out_len = n;
    return p;
}

static void mock_free(char* p, size_t len) {
    (void)len;
    free(p);
}

static int mock_fs_read(
    void* ctx, const char* path, size_t path_len,
    char** out_data, size_t* out_len,
    char** err_code, size_t* err_code_len,
    char** err_msg, size_t* err_msg_len
) {
    MockCtx* mc = (MockCtx*)ctx;
    (void)path; (void)path_len;
    if (mc->force_mod004) {
        *err_code = mock_dup("SELFHOST_MOD004", err_code_len);
        *err_msg = mock_dup("symlink escape blocked", err_msg_len);
        return -1;
    }
    if (mc->force_empty_file) {
        *out_data = NULL;
        *out_len = 0;
        return 0;
    }
    if (mc->use_pkg_source) {
        *out_data = mock_dup("use \"@goodpkg/escape.dado\" { leak }\ncell c { out { v: int } run { { v: leak() } } }\n", out_len);
        return 0;
    }
    *out_data = mock_dup("fn add(a: int, b: int) -> int { a + b }\ncell main_c {\n  in  { x: int = 3 }\n  out { y: int }\n  run { { y: add(x, 4) } }\n}\n", out_len);
    return 0;
}

static int mock_fs_exists(
    void* ctx, const char* path, size_t path_len,
    int* out_exists,
    char** err_code, size_t* err_code_len,
    char** err_msg, size_t* err_msg_len
) {
    (void)ctx; (void)path; (void)path_len;
    (void)err_code; (void)err_code_len; (void)err_msg; (void)err_msg_len;
    *out_exists = 1;
    return 0;
}

static int mock_fs_stat(
    void* ctx, const char* path, size_t path_len,
    int* out_exists, int* out_is_dir, int64_t* out_size,
    char** err_code, size_t* err_code_len,
    char** err_msg, size_t* err_msg_len
) {
    MockCtx* mc = (MockCtx*)ctx;
    (void)path; (void)path_len;
    if (mc->force_stat_mod004) {
        *err_code = mock_dup("SELFHOST_MOD004", err_code_len);
        *err_msg = mock_dup("stat symlink escape blocked", err_msg_len);
        return -1;
    }
    *out_exists = 1;
    *out_is_dir = 0;
    *out_size = 100;
    return 0;
}

static int mock_fs_write(
    void* ctx, const char* path, size_t path_len,
    const char* data, size_t data_len,
    char** err_code, size_t* err_code_len,
    char** err_msg, size_t* err_msg_len
) {
    MockCtx* mc = (MockCtx*)ctx;
    (void)data; (void)data_len;
    if (path_len == (sizeof("__dado_inproc_ast__.json") - 1) && memcmp(path, "__dado_inproc_ast__.json", sizeof("__dado_inproc_ast__.json") - 1) == 0) {
        mc->write_hits++;
        return 0;
    }
    *err_code = mock_dup("SELFHOST_SANDBOX", err_code_len);
    *err_msg = mock_dup("disk write forbidden", err_msg_len);
    return -1;
}

int main(void) {
    MockCtx mc = { 0, 0, 0, 0, 0 };
    DadoHostSandbox sb = { &mc, mock_fs_read, mock_fs_exists, mock_fs_stat, mock_fs_write, mock_free };

    const char* req_ok = "{\"file\":\"virtual/main.dado\",\"out_ast\":\"__dado_inproc_ast__.json\",\"single_file\":false,\"format_out\":true,\"allow_repairs\":true}";
    for (int i = 0; i < 20; i++) {
        size_t out_len = 0;
        int is_err = 0;
        char* resp = dado_selfhost_invoke_json(&sb, req_ok, strlen(req_ok), &out_len, &is_err);
        if (!resp || is_err != 0 || strstr(resp, "\"ok\":true") == NULL) {
            fprintf(stderr, "iter %d failed: is_err=%d resp=%s\n", i, is_err, resp ? resp : "NULL");
            return 2;
        }
        dado_selfhost_free_str(resp);
    }
    if (mc.write_hits != 20) {
        fprintf(stderr, "expected 20 virtual AST writes, got %d\n", mc.write_hits);
        return 3;
    }

    /* Hard-fault propagation: SELFHOST_MOD004 from fs.read must never be swallowed */
    mc.force_mod004 = 1;
    {
        size_t out_len = 0;
        int is_err = 0;
        const char* req = "{\"file\":\"virtual/main.dado\",\"single_file\":false}";
        char* resp = dado_selfhost_invoke_json(&sb, req, strlen(req), &out_len, &is_err);
        if (!resp || is_err != 1 || strstr(resp, "SELFHOST_MOD004") == NULL) {
            fprintf(stderr, "SELFHOST_MOD004 not propagated: is_err=%d resp=%s\n", is_err, resp ? resp : "NULL");
            return 4;
        }
        dado_selfhost_free_str(resp);
    }

    /* Hard-fault propagation: SELFHOST_MOD004 from fs.stat must never be swallowed by !? */
    mc.force_mod004 = 0;
    mc.use_pkg_source = 1;
    mc.force_stat_mod004 = 1;
    {
        size_t out_len = 0;
        int is_err = 0;
        const char* req = "{\"file\":\"virtual/main.dado\",\"single_file\":false,\"pkg_roots\":{\"goodpkg\":{\"root\":\"virtual/pkg\",\"is_file\":false}}}";
        char* resp = dado_selfhost_invoke_json(&sb, req, strlen(req), &out_len, &is_err);
        if (!resp || is_err != 1 || strstr(resp, "SELFHOST_MOD004") == NULL) {
            fprintf(stderr, "fs.stat SELFHOST_MOD004 not propagated: is_err=%d resp=%s\n", is_err, resp ? resp : "NULL");
            return 14;
        }
        dado_selfhost_free_str(resp);
    }
    mc.use_pkg_source = 0;
    mc.force_stat_mod004 = 0;

    /* Hard-fault propagation: forbidden disk write must return SELFHOST_SANDBOX */
    {
        size_t out_len = 0;
        int is_err = 0;
        const char* req = "{\"file\":\"virtual/main.dado\",\"out_ast\":\"evil.json\",\"single_file\":false}";
        char* resp = dado_selfhost_invoke_json(&sb, req, strlen(req), &out_len, &is_err);
        if (!resp || is_err != 1 || strstr(resp, "SELFHOST_SANDBOX") == NULL) {
            fprintf(stderr, "SELFHOST_SANDBOX not propagated: is_err=%d resp=%s\n", is_err, resp ? resp : "NULL");
            return 5;
        }
        dado_selfhost_free_str(resp);
    }

    /* Empty file boundary: must return valid JSON response without crashing or leaking */
    mc.force_empty_file = 1;
    {
        size_t out_len = 0;
        int is_err = 0;
        const char* req = "{\"file\":\"virtual/empty.dado\",\"single_file\":false}";
        char* resp = dado_selfhost_invoke_json(&sb, req, strlen(req), &out_len, &is_err);
        if (!resp || is_err != 0 || out_len == 0) {
            fprintf(stderr, "empty file failed: is_err=%d resp=%s\n", is_err, resp ? resp : "NULL");
            return 6;
        }
        dado_selfhost_free_str(resp);
    }
    mc.force_empty_file = 0;

    /* Malformed JSON request must return SELFHOST_JSON */
    {
        size_t out_len = 0;
        int is_err = 0;
        const char* bad_json = "{not valid json";
        char* resp = dado_selfhost_invoke_json(&sb, bad_json, strlen(bad_json), &out_len, &is_err);
        if (!resp || is_err != 1 || strstr(resp, "SELFHOST_JSON") == NULL) {
            fprintf(stderr, "malformed JSON not rejected: is_err=%d resp=%s\n", is_err, resp ? resp : "NULL");
            return 7;
        }
        dado_selfhost_free_str(resp);
    }

    /* Null pointer with non-zero length and zero length must be safely intercepted as SELFHOST_JSON */
    {
        size_t out_len = 0;
        int is_err = 0;
        char* resp = dado_selfhost_invoke_json(&sb, NULL, 16, &out_len, &is_err);
        if (!resp || is_err != 1 || strstr(resp, "SELFHOST_JSON") == NULL) {
            fprintf(stderr, "NULL+len>0 not rejected: is_err=%d resp=%s\n", is_err, resp ? resp : "NULL");
            return 8;
        }
        dado_selfhost_free_str(resp);

        out_len = 0;
        is_err = 0;
        char* resp0 = dado_selfhost_invoke_json(&sb, NULL, 0, &out_len, &is_err);
        if (!resp0 || is_err != 1 || strstr(resp0, "SELFHOST_JSON") == NULL) {
            fprintf(stderr, "NULL+len==0 not rejected: is_err=%d resp=%s\n", is_err, resp0 ? resp0 : "NULL");
            return 9;
        }
        dado_selfhost_free_str(resp0);
    }

    dado_selfhost_shutdown();
    if (dado_debug_live_allocs != 0) {
        fprintf(stderr, "DADO_RT_LEAK: %zu live allocations after 20x loop + shutdown\n", dado_debug_live_allocs);
        return 99;
    }
    puts("{\"ok\":true,\"iters\":20,\"leaks\":0}");
    return 0;
}
"#;

    let mut full = String::with_capacity(rt_h.len() + boot_c.len() + driver.len() + 64);
    full.push_str("#define DADO_EMBED_SELFHOST 1\n");
    full.push_str(&rt_h);
    full.push('\n');
    full.push_str(&boot_c);
    full.push('\n');
    full.push_str(driver);
    std::fs::write(&harness_c, full).unwrap();

    let cc = find_test_c_compiler();
    let bin = tmp.path().join(if cfg!(windows) {
        "embed_stress.exe"
    } else {
        "embed_stress"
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
    {
        let ver_out = Command::new(&cc).arg("--version").output().ok();
        let is_msvc = ver_out
            .map(|o| {
                let mut t = String::from_utf8_lossy(&o.stdout).to_lowercase();
                t.push_str(&String::from_utf8_lossy(&o.stderr).to_lowercase());
                t.contains("msvc") && !t.contains("gnu") && !t.contains("mingw")
            })
            .unwrap_or(false);
        if is_msvc {
            cmd.arg("-Wl,/STACK:16777216");
        } else {
            cmd.arg("-Wl,--stack,16777216");
        }
    }
    cmd.arg("-o").arg(&bin).arg(&harness_c);
    #[cfg(not(windows))]
    cmd.arg("-lm");

    let cc_out = cmd.output().expect("failed to invoke C compiler");
    assert!(
        cc_out.status.success(),
        "embed_stress -Werror -DDADO_RT_DEBUG_ALLOC compile failed:\n{}",
        String::from_utf8_lossy(&cc_out.stderr)
    );
    let (ok, val, stderr) = run_native_bin(&bin, &[]);
    assert!(
        ok && val["ok"] == true && val["leaks"] == 0,
        "embed_stress failed: val={} stderr={}",
        val,
        stderr
    );
}

#[test]
fn test_v010_native_selfhost_env_isolation_and_extended_parity() {
    let ws = workspace_root();
    let digest_main = ws.join("examples/digest/main.dado");
    let digest_s = digest_main.to_string_lossy().to_string();
    let selfhost_main = ws.join("selfhost/main.dado");
    let selfhost_s = selfhost_main.to_string_lossy().to_string();
    let tmp = tempfile::tempdir().unwrap();

    // 1. [P1-1] DADO_MAX_STEPS=10 & DADO_MAX_DEPTH=2 must NOT affect embedded native selfhost compiler
    let (ok_steps, val_steps) = run_dado_env(
        &["check", &digest_s],
        &[("DADO_MAX_STEPS", "10"), ("DADO_MAX_DEPTH", "2")],
    );
    assert!(
        ok_steps && val_steps["ok"] == true,
        "DADO_MAX_STEPS=10 must not throttle embedded native selfhost: {}",
        val_steps
    );

    // 2. DADO_PROFILE_FRONTEND=1 must force VM fallback and emit {"profile":...} on stderr
    let (hp_ok, h_prof) = run_dado_env(&["--help"], &[("DADO_PROFILE_FRONTEND", "1")]);
    assert!(
        hp_ok && h_prof["selfhost_engine"] == "vm",
        "DADO_PROFILE_FRONTEND=1 must report vm engine: {}",
        h_prof
    );
    let prof_out = Command::new(dado_bin())
        .args(["check", &digest_s])
        .env("DADO_PROFILE_FRONTEND", "1")
        .output()
        .expect("failed to execute dado with DADO_PROFILE_FRONTEND=1");
    assert!(prof_out.status.success(), "profiled check failed");
    let prof_stderr = String::from_utf8_lossy(&prof_out.stderr);
    assert!(
        prof_stderr.contains("{\"profile\":"),
        "expected {{\"profile\":...}} on stderr with DADO_PROFILE_FRONTEND=1, got: {}",
        prof_stderr
    );

    // 3. Edge-case parity: non-existent file (MOD002), empty .dado, non-UTF-8 file, Chinese path + source
    let missing_path = tmp.path().join("does_not_exist.dado");
    let missing_s = missing_path.to_string_lossy().to_string();
    let (mn_ok, mn_v) = run_dado(&["check", &missing_s]);
    let (mv_ok, mv_v) = run_dado_env(&["check", &missing_s], &[("DADO_FRONTEND", "vm")]);
    assert!(!mn_ok && !mv_ok);
    assert_eq!(mn_v, mv_v, "MOD002 parity mismatch");
    assert_eq!(mn_v["diagnostics"][0]["code"], "MOD002");

    let empty_file = tmp.path().join("empty.dado");
    std::fs::write(&empty_file, "").unwrap();
    let empty_s = empty_file.to_string_lossy().to_string();
    let (en_ok, en_v) = run_dado(&["check", &empty_s]);
    let (ev_ok, ev_v) = run_dado_env(&["check", &empty_s], &[("DADO_FRONTEND", "vm")]);
    assert_eq!(en_ok, ev_ok);
    assert_eq!(en_v, ev_v, "empty .dado parity mismatch");

    let bad_utf8 = tmp.path().join("non_utf8.dado");
    std::fs::write(&bad_utf8, [0xffu8, 0xfe, 0x00, 0x80]).unwrap();
    let bad_utf8_s = bad_utf8.to_string_lossy().to_string();
    let (un_ok, un_v) = run_dado(&["check", &bad_utf8_s]);
    let (uv_ok, uv_v) = run_dado_env(&["check", &bad_utf8_s], &[("DADO_FRONTEND", "vm")]);
    assert!(!un_ok && !uv_ok);
    assert_eq!(un_v["ok"], false);
    assert_eq!(uv_v["ok"], false);
    assert_eq!(un_v["diagnostics"][0]["code"], "MOD002");
    assert_eq!(uv_v["diagnostics"][0]["code"], "MOD002");
    assert_eq!(un_v["diagnostics"][0]["file"], uv_v["diagnostics"][0]["file"]);
    assert_eq!(un_v["diagnostics"][0]["line"], uv_v["diagnostics"][0]["line"]);
    assert_eq!(un_v["diagnostics"][0]["col"], uv_v["diagnostics"][0]["col"]);
    assert!(
        un_v["diagnostics"][0]["msg"]
            .as_str()
            .unwrap_or("")
            .contains("fs_read_err")
            && uv_v["diagnostics"][0]["msg"]
                .as_str()
                .unwrap_or("")
                .contains("fs_read_err"),
        "expected fs_read_err in both native and VM non-UTF-8 diagnostics: nat={} vm={}",
        un_v,
        uv_v
    );

    let zh_dir = tmp.path().join("中文目录");
    std::fs::create_dir_all(&zh_dir).unwrap();
    let zh_file = zh_dir.join("示例.dado");
    std::fs::write(
        &zh_file,
        "// 中文注释\nfn greet(name: str) -> str { f\"你好，{name}！\" }\ncell main_zh {\n  in  { who: str = \"榫卯\" }\n  out { msg: str }\n  run { { msg: greet(who) } }\n}\n",
    )
    .unwrap();
    let zh_s = zh_file.to_string_lossy().to_string();
    for args in [vec!["check", zh_s.as_str()], vec!["run", zh_s.as_str()], vec!["ast", zh_s.as_str()]] {
        let (ok_n, v_n) = run_dado(&args);
        let (ok_v, v_v) = run_dado_env(&args, &[("DADO_FRONTEND", "vm")]);
        assert!(ok_n && ok_v, "Chinese {:?} failed: nat={} vm={}", args, v_n, v_v);
        assert_eq!(v_n, v_v, "Chinese {:?} parity mismatch", args);
    }

    // 4. `dado fix` parity on identical temp copies
    let unformatted = "fn   f( x:int )->int{x+1}\ncell  c{in{n:int=2} out{y:int} run{{y:f(n)}}}\n";
    let fix_nat_file = tmp.path().join("fix_nat.dado");
    let fix_vm_file = tmp.path().join("fix_vm.dado");
    std::fs::write(&fix_nat_file, unformatted).unwrap();
    std::fs::write(&fix_vm_file, unformatted).unwrap();
    let (fn_ok, fn_v) = run_dado(&["fix", &fix_nat_file.to_string_lossy()]);
    let (fv_ok, fv_v) = run_dado_env(
        &["fix", &fix_vm_file.to_string_lossy()],
        &[("DADO_FRONTEND", "vm")],
    );
    assert!(fn_ok && fv_ok, "dado fix failed: nat={} vm={}", fn_v, fv_v);
    assert_eq!(
        std::fs::read_to_string(&fix_nat_file).unwrap(),
        std::fs::read_to_string(&fix_vm_file).unwrap(),
        "dado fix formatted source diverged between native and VM"
    );

    // 5. `dado test` (cell + --fn) parity
    let (tc_ok_n, tc_n) = run_dado(&["test", &zh_s, "main_zh", "--in", r#"{"who":"世界"}"#]);
    let (tc_ok_v, tc_v) = run_dado_env(
        &["test", &zh_s, "main_zh", "--in", r#"{"who":"世界"}"#],
        &[("DADO_FRONTEND", "vm")],
    );
    assert!(tc_ok_n && tc_ok_v, "dado test cell failed: nat={} vm={}", tc_n, tc_v);
    assert_eq!(tc_n, tc_v, "dado test cell parity mismatch");

    let (tf_ok_n, tf_n) = run_dado(&["test", &zh_s, "--fn", "greet", "--args", r#"["世界"]"#, "--expect", r#""你好，世界！""#]);
    let (tf_ok_v, tf_v) = run_dado_env(
        &["test", &zh_s, "--fn", "greet", "--args", r#"["世界"]"#, "--expect", r#""你好，世界！""#],
        &[("DADO_FRONTEND", "vm")],
    );
    assert!(tf_ok_n && tf_ok_v, "dado test --fn failed: nat={} vm={}", tf_n, tf_v);
    assert_eq!(tf_n, tf_v, "dado test --fn parity mismatch");

    // 6. `dado ast` parity on digest example
    let (an_ok, an_v) = run_dado(&["ast", &digest_s]);
    let (av_ok, av_v) = run_dado_env(&["ast", &digest_s], &[("DADO_FRONTEND", "vm")]);
    assert!(an_ok && av_ok, "dado ast failed");
    assert_eq!(an_v, av_v, "dado ast parity mismatch");

    // 7. `dado refactor swap` parity
    let swap_file = tmp.path().join("swap_proj.dado");
    std::fs::write(
        &swap_file,
        "cell old_c {\n  in  { x: int }\n  out { y: int }\n  run { { y: x + 1 } }\n}\ncell new_c {\n  in  { x: int }\n  out { y: int }\n  run { { y: x * 2 } }\n}\nwire w {\n  in  { x: int = 3 }\n  out { y: int }\n  run {\n    let r = old_c(x: x)?\n    { y: r.y }\n  }\n}\n",
    )
    .unwrap();
    let swap_s = swap_file.to_string_lossy().to_string();
    let (sn_ok, sn_v) = run_dado(&["refactor", "swap", &swap_s, "w", "old_c", "new_c"]);
    let (sv_ok, sv_v) = run_dado_env(
        &["refactor", "swap", &swap_s, "w", "old_c", "new_c"],
        &[("DADO_FRONTEND", "vm")],
    );
    assert!(sn_ok && sv_ok, "refactor swap failed: nat={} vm={}", sn_v, sv_v);
    assert_eq!(sn_v, sv_v, "refactor swap parity mismatch");

    // 8. `dado build` (standalone AST bundle) parity
    let bin_nat = tmp.path().join(if cfg!(windows) { "zh_nat.exe" } else { "zh_nat" });
    let bin_vm = tmp.path().join(if cfg!(windows) { "zh_vm.exe" } else { "zh_vm" });
    let (bn_ok, bn_v) = run_dado(&["build", &zh_s, "-o", &bin_nat.to_string_lossy()]);
    let (bv_ok, bv_v) = run_dado_env(
        &["build", &zh_s, "-o", &bin_vm.to_string_lossy()],
        &[("DADO_FRONTEND", "vm")],
    );
    assert!(bn_ok && bv_ok, "dado build failed: nat={} vm={}", bn_v, bv_v);
    let (rn_ok, rn_out, rn_err) = run_native_bin(&bin_nat, &[]);
    let (rv_ok, rv_out, rv_err) = run_native_bin(&bin_vm, &[]);
    assert!(rn_ok && rv_ok, "built bin run failed: {} / {}", rn_err, rv_err);
    assert_eq!(rn_out, rv_out, "built standalone bundle output diverged between native and VM");

    // 9. `dado bootstrap -o <tmp>` dual-snapshot parity (native vs VM)
    let boot_nat_ast = tmp.path().join("boot_nat.ast.json.gz");
    let boot_nat_c = tmp.path().join("boot_nat.c.gz");
    let boot_vm_ast = tmp.path().join("boot_vm.ast.json.gz");
    let boot_vm_c = tmp.path().join("boot_vm.c.gz");
    let (bpn_ok, bpn_v) = run_dado(&["bootstrap", &selfhost_s, "-o", &boot_nat_ast.to_string_lossy()]);
    let (bpv_ok, bpv_v) = run_dado_env(
        &["bootstrap", &selfhost_s, "-o", &boot_vm_ast.to_string_lossy()],
        &[("DADO_FRONTEND", "vm")],
    );
    assert!(bpn_ok && bpn_v["fixed_point"] == true, "native bootstrap failed: {}", bpn_v);
    assert!(bpv_ok && bpv_v["fixed_point"] == true, "vm bootstrap failed: {}", bpv_v);
    assert!(boot_nat_ast.is_file() && boot_nat_c.is_file(), "native dual snapshots missing");
    assert!(boot_vm_ast.is_file() && boot_vm_c.is_file(), "vm dual snapshots missing");
    assert_eq!(bpn_v["ast_sha256"], bpv_v["ast_sha256"], "bootstrap ast_sha256 mismatch");
    assert_eq!(bpn_v["c_sha256"], bpv_v["c_sha256"], "bootstrap c_sha256 mismatch");
    assert_eq!(
        std::fs::read(&boot_nat_ast).unwrap(),
        std::fs::read(&boot_vm_ast).unwrap(),
        "bootstrap.ast.json.gz bytes diverged"
    );
    assert_eq!(
        std::fs::read(&boot_nat_c).unwrap(),
        std::fs::read(&boot_vm_c).unwrap(),
        "bootstrap.c.gz bytes diverged"
    );
}

#[test]
fn test_v011_hex_bin_literals_and_bitwise_vm_vs_native() {
    let tmp = tempfile::tempdir().unwrap();

    // 1. Hex/Binary literals + all 6 bitwise ops + precedence + nested generics + pure unboxed fn parity
    let src = r#"
fn mix_unboxed(a: int, b: int, shift: int) -> int {
  let mask = 0xFF_00_FF
  let bits = 0b1100_1010
  let t1 = (a & mask) | (b ^ bits)
  let t2 = (t1 << shift) >> 1
  ~t2 ^ a
}

fn bad_shift_unboxed(x: int, s: int) -> int {
  x << s
}

cell bitwise_suite {
  in  { flags: int = 0x10, mode: str = "ok" }
  out {
    hex_max: int,
    bin_val: int,
    prec_cmp: bool,
    prec_shift_add: int,
    bitnot_zero: int,
    bitnot_0f: int,
    sar_min_1: int,
    sar_min_63: int,
    unboxed_res: int,
    nested_gen: list<list<int>>,
    nested_and_shr: int
  }
  run {
    if mode == "shl_neg_unboxed" {
      let v = bad_shift_unboxed(1, -1) !? 999
      ret { hex_max: v, bin_val: 0, prec_cmp: false, prec_shift_add: 0, bitnot_zero: 0, bitnot_0f: 0, sar_min_1: 0, sar_min_63: 0, unboxed_res: 0, nested_gen: [], nested_and_shr: 0 }
    }
    if mode == "shl_64_unboxed" {
      let v = bad_shift_unboxed(1, 64) !? 999
      ret { hex_max: v, bin_val: 0, prec_cmp: false, prec_shift_add: 0, bitnot_zero: 0, bitnot_0f: 0, sar_min_1: 0, sar_min_63: 0, unboxed_res: 0, nested_gen: [], nested_and_shr: 0 }
    }
    if mode == "shr_64_boxed" {
      let any_one: any = 1
      let v = (any_one >> 64) !? 999
      ret { hex_max: v, bin_val: 0, prec_cmp: false, prec_shift_add: 0, bitnot_zero: 0, bitnot_0f: 0, sar_min_1: 0, sar_min_63: 0, unboxed_res: 0, nested_gen: [], nested_and_shr: 0 }
    }
    if mode == "shl_neg_boxed" {
      let any_one: any = 1
      let v = (any_one << -1) !? 999
      ret { hex_max: v, bin_val: 0, prec_cmp: false, prec_shift_add: 0, bitnot_zero: 0, bitnot_0f: 0, sar_min_1: 0, sar_min_63: 0, unboxed_res: 0, nested_gen: [], nested_and_shr: 0 }
    }
    let hex_max = 0x7FFF_FFFF_FFFF_FFFF
    let bin_val = 0B1010_0101 + 0X10
    let prec_cmp = flags & 0x0F == 0
    let prec_shift_add = 1 << 1 + 1
    let bitnot_zero = ~0
    let bitnot_0f = ~0x0F
    let i64_min = 1 << 63
    let sar_min_1 = i64_min >> 1
    let sar_min_63 = i64_min >> 63
    let unboxed_res = mix_unboxed(0x1234_5678, 0x00AB_CDEF, 3)
    let nested_gen: list<list<int>> = data.from_json<list<list<int>>>("[[16,32],[64,128]]")?
    let nested_and_shr = (nested_gen[1][1] >> 2) + (nested_gen[0][1] >> 1)
    { hex_max:, bin_val:, prec_cmp:, prec_shift_add:, bitnot_zero:, bitnot_0f:, sar_min_1:, sar_min_63:, unboxed_res:, nested_gen:, nested_and_shr: }
  }
}
"#;
    let file_p = tmp.path().join("bitwise_v011.dado");
    std::fs::write(&file_p, src).unwrap();
    let file_s = file_p.to_string_lossy().to_string();

    // VM run
    let (vm_ok, vm_val) = run_dado(&["run", &file_s]);
    assert!(vm_ok && vm_val["ok"] == true, "VM bitwise run failed: {}", vm_val);
    assert_eq!(vm_val["out"]["hex_max"], i64::MAX);
    assert_eq!(vm_val["out"]["bin_val"], 0b1010_0101 + 0x10);
    assert_eq!(vm_val["out"]["prec_cmp"], true);
    assert_eq!(vm_val["out"]["prec_shift_add"], 4);
    assert_eq!(vm_val["out"]["bitnot_zero"], -1);
    assert_eq!(vm_val["out"]["bitnot_0f"], -16);
    assert_eq!(vm_val["out"]["sar_min_1"], i64::MIN >> 1);
    assert_eq!(vm_val["out"]["sar_min_63"], -1);
    assert_eq!(vm_val["out"]["nested_and_shr"], (128 >> 2) + (32 >> 1));

    // Native AOT build & run -> bit-exact parity
    let bin_p = tmp.path().join(if cfg!(windows) { "bitwise_v011.exe" } else { "bitwise_v011" });
    let (bld_ok, bld_v) = run_dado(&["build", &file_s, "--native", "-o", &bin_p.to_string_lossy()]);
    assert!(bld_ok, "native build failed: {}", bld_v);
    let (nat_ok, nat_val, nat_err) = run_native_bin(&bin_p, &[]);
    assert!(nat_ok, "native bitwise run failed: {} stderr={}", nat_val, nat_err);
    assert_eq!(nat_val["out"], vm_val["out"], "VM vs Native bitwise output mismatch!");

    // 2. Shift out of range -> hard OVF001 NOT swallowed by `!?` on BOTH unboxed fn & boxed paths, VM & Native!
    for mode in ["shl_neg_unboxed", "shl_64_unboxed", "shr_64_boxed", "shl_neg_boxed"] {
        let (vok, vv) = run_dado(&["run", &file_s, "--mode", mode]);
        assert!(!vok && vv["code"] == "OVF001", "VM mode={} expected OVF001, got {}", mode, vv);
        let (nok, nv, nerr) = run_native_bin(&bin_p, &["--mode", mode]);
        assert!(!nok && nv["code"] == "OVF001", "Native mode={} expected OVF001, got {} stderr={}", mode, nv, nerr);
    }

    // 3. Invalid hex/binary literals -> LEX002
    for bad_lit in ["0x", "0b", "0x_", "0b_", "0x1G", "0b102", "0x8000_0000_0000_0000"] {
        let p = tmp.path().join("bad_lit.dado");
        std::fs::write(&p, format!("cell c {{ out {{ x: int }} run {{ {{ x: {} }} }} }}\n", bad_lit)).unwrap();
        let (ok, v) = run_dado(&["check", &p.to_string_lossy()]);
        assert!(!ok, "expected LEX002 for '{}', got {}", bad_lit, v);
        assert_eq!(v["diagnostics"][0]["code"], "LEX002", "bad_lit='{}': {}", bad_lit, v);
    }

    // 4. Static checker rejects non-int bitwise ops with TYP002
    for bad_expr in ["~true", "\"a\" & 1", "1 | 2.0", "1 << \"x\"", "true >> 1"] {
        let p = tmp.path().join("bad_bit.dado");
        std::fs::write(&p, format!("cell c {{ out {{ x: int }} run {{ {{ x: {} }} }} }}\n", bad_expr)).unwrap();
        let (ok, v) = run_dado(&["check", &p.to_string_lossy()]);
        assert!(!ok, "expected TYP002 for '{}', got {}", bad_expr, v);
        assert_eq!(v["diagnostics"][0]["code"], "TYP002", "bad_expr='{}': {}", bad_expr, v);
    }
}

#[test]
fn test_v011_bytes_zero_copy_perceus_cow_and_16_ops_vm_vs_native() {
    let tmp = tempfile::tempdir().unwrap();
    let src = r#"
cell bytes_suite {
  in  { mode: str = "ok" }
  out {
    empty_len: int,
    alloc_hex: str,
    str_rt: str,
    list_rt: list<int>,
    hex_rt: str,
    b64_rt: str,
    disp_str: str,
    fstr_disp: str,
    slice_syntax: str,
    slice_builtin: str,
    slice_op: str,
    slice_clamped: str,
    snap_after_mut: str,
    mutated_hex: str,
    popped_vals: list<int?>,
    concat_res: str,
    self_concat: str,
    shared_slice_concat: str,
    nested_mut_hex: str,
    nested_pop: int?,
    closure_cow_snap: str,
    loop_sum: int,
    cmp_lt: bool,
    cmp_gt: bool,
    cmp_eq: bool,
    cmp_ne: bool,
    idx_found: int,
    idx_miss: int,
    idx_empty: int,
    hash_eq: bool,
    read_ints: list<int>,
    from_ints: list<str>,
    err_codes: list<str>
  }
  run {
    if mode == "bad_idx_neg" {
      let b = bytes.from_list([1, 2, 3])?
      let _ = b[-1]
      ret { empty_len: 0, alloc_hex: "", str_rt: "", list_rt: [], hex_rt: "", b64_rt: "", disp_str: "", fstr_disp: "", slice_syntax: "", slice_builtin: "", slice_op: "", slice_clamped: "", snap_after_mut: "", mutated_hex: "", popped_vals: [], concat_res: "", self_concat: "", shared_slice_concat: "", nested_mut_hex: "", nested_pop: none, closure_cow_snap: "", loop_sum: 0, cmp_lt: false, cmp_gt: false, cmp_eq: false, cmp_ne: false, idx_found: 0, idx_miss: 0, idx_empty: 0, hash_eq: false, read_ints: [], from_ints: [], err_codes: [] }
    }
    if mode == "bad_idx_oob" {
      let b = bytes.from_list([1, 2, 3])?
      let _ = b[3]
      ret { empty_len: 0, alloc_hex: "", str_rt: "", list_rt: [], hex_rt: "", b64_rt: "", disp_str: "", fstr_disp: "", slice_syntax: "", slice_builtin: "", slice_op: "", slice_clamped: "", snap_after_mut: "", mutated_hex: "", popped_vals: [], concat_res: "", self_concat: "", shared_slice_concat: "", nested_mut_hex: "", nested_pop: none, closure_cow_snap: "", loop_sum: 0, cmp_lt: false, cmp_gt: false, cmp_eq: false, cmp_ne: false, idx_found: 0, idx_miss: 0, idx_empty: 0, hash_eq: false, read_ints: [], from_ints: [], err_codes: [] }
    }
    if mode == "bad_push_val" {
      let mut b = bytes.empty()
      b.push(256)
      ret { empty_len: 0, alloc_hex: "", str_rt: "", list_rt: [], hex_rt: "", b64_rt: "", disp_str: "", fstr_disp: "", slice_syntax: "", slice_builtin: "", slice_op: "", slice_clamped: "", snap_after_mut: "", mutated_hex: "", popped_vals: [], concat_res: "", self_concat: "", shared_slice_concat: "", nested_mut_hex: "", nested_pop: none, closure_cow_snap: "", loop_sum: 0, cmp_lt: false, cmp_gt: false, cmp_eq: false, cmp_ne: false, idx_found: 0, idx_miss: 0, idx_empty: 0, hash_eq: false, read_ints: [], from_ints: [], err_codes: [] }
    }
    if mode == "bad_set_val" {
      let mut b = bytes.alloc(2)?
      b[0] = -1
      ret { empty_len: 0, alloc_hex: "", str_rt: "", list_rt: [], hex_rt: "", b64_rt: "", disp_str: "", fstr_disp: "", slice_syntax: "", slice_builtin: "", slice_op: "", slice_clamped: "", snap_after_mut: "", mutated_hex: "", popped_vals: [], concat_res: "", self_concat: "", shared_slice_concat: "", nested_mut_hex: "", nested_pop: none, closure_cow_snap: "", loop_sum: 0, cmp_lt: false, cmp_gt: false, cmp_eq: false, cmp_ne: false, idx_found: 0, idx_miss: 0, idx_empty: 0, hash_eq: false, read_ints: [], from_ints: [], err_codes: [] }
    }

    let empty = bytes.empty()
    let empty_len = empty.len
    let z = bytes.alloc(4)?
    let alloc_hex = bytes.to_hex(z)

    let hello = bytes.from_str("Hello, Dado!")
    let str_rt = bytes.to_str(hello)?
    let from_l = bytes.from_list([0x00, 0x7F, 0x80, 0xFF])?
    let list_rt = bytes.to_list(from_l)
    let from_h = bytes.from_hex("deADbeEF00ff")?
    let hex_rt = bytes.to_hex(from_h)
    let b64_s = bytes.to_base64(from_h)
    let b64_rt = bytes.to_hex(bytes.from_base64(b64_s)?)
    let disp_str = str(hello)
    let fstr_disp = f"b64={hello}"

    // Zero-copy slicing
    let slice_syntax = bytes.to_str(hello[7..11])?
    let slice_builtin = bytes.to_str(hello |> slice(start: 0, end: 5))?
    let slice_op = bytes.to_str(bytes.slice(data: hello, start: 7))?
    let slice_clamped = bytes.to_str(hello[-5..999])?

    // Perceus rc == 1 in-place mutation + COW isolation on shared snapshot & closure
    let mut buf = bytes.from_list([10, 20, 30])?
    buf[1] = 25
    buf.push(40)
    let snap = buf
    let cap_fn = [1] |> map(_ => bytes.to_hex(buf))
    buf[0] = 99
    buf.push(50)
    let snap_after_mut = bytes.to_hex(snap)
    let mutated_hex = bytes.to_hex(buf)
    let closure_cow_snap = cap_fn[0]

    let mut pbuf = bytes.from_list([7, 8])?
    let p1 = pbuf.pop()
    let p2 = pbuf.pop()
    let p3 = pbuf.pop()
    let popped_vals = [p1, p2, p3]

    // Concatenation (+, bytes.concat, self-concat b = b + b, shared-slice concat)
    let mut ca = bytes.from_hex("0102")?
    ca = ca + bytes.from_hex("0304")?
    let concat_res = bytes.to_hex(bytes.concat([ca, bytes.from_hex("05")?]))
    let mut sc = bytes.from_hex("aabb")?
    sc = sc + sc
    let self_concat = bytes.to_hex(sc)
    let mut sh = bytes.from_hex("11223344")?
    let sub_sh = sh[1..3]
    sh = sh + sub_sh
    let shared_slice_concat = bytes.to_hex(sh)

    // Nested mutable paths: r.buf[i] = v, r.buf.push(v), r.buf.pop()
    let mut rec = { buf: bytes.from_list([1, 2, 3])? }
    rec.buf[1] = 42
    rec.buf.push(99)
    let nested_pop = rec.buf.pop()
    let nested_mut_hex = bytes.to_hex(rec.buf)

    // for x in b
    let mut loop_sum = 0
    for byte_v in from_l {
      loop_sum = loop_sum + byte_v
    }

    // Unsigned bytewise lexicographical comparisons
    let cmp_lt = bytes.from_list([0x7F])? < bytes.from_list([0x80])?
    let cmp_gt = bytes.from_list([1, 2, 0])? > bytes.from_list([1, 2])?
    let cmp_eq = hello[0..5] == bytes.from_str("Hello")
    let cmp_ne = bytes.from_str("a") != bytes.from_str("b")

    // index_of & hash
    let idx_found = bytes.index_of(data: hello, sub: bytes.from_str("Dado"))
    let idx_miss = bytes.index_of(data: hello, sub: bytes.from_str("Nope"))
    let idx_empty = bytes.index_of(data: hello, sub: bytes.empty())
    let hash_eq = bytes.hash(hello) == data.hash("Hello, Dado!")

    // read_int & from_int (1/2/4/8, signed/unsigned, le/be)
    let raw_ints = bytes.from_hex("ff800100feff000000807fffffffffffffff")?
    let read_ints = [
      bytes.read_int(data: raw_ints, offset: 0, width: 1)?,
      bytes.read_int(data: raw_ints, offset: 0, width: 1, signed: true)?,
      bytes.read_int(data: raw_ints, offset: 1, width: 2, signed: false, endian: "le")?,
      bytes.read_int(data: raw_ints, offset: 1, width: 2, signed: false, endian: "be")?,
      bytes.read_int(data: raw_ints, offset: 4, width: 2, signed: true, endian: "le")?,
      bytes.read_int(data: raw_ints, offset: 6, width: 4, signed: true, endian: "le")?,
      bytes.read_int(data: raw_ints, offset: 10, width: 8, signed: true, endian: "be")?
    ]
    let from_ints = [
      bytes.to_hex(bytes.from_int(value: -1, width: 1)?),
      bytes.to_hex(bytes.from_int(value: 0x1234, width: 2, endian: "le")?),
      bytes.to_hex(bytes.from_int(value: 0x1234, width: 2, endian: "be")?),
      bytes.to_hex(bytes.from_int(value: -2, width: 4, endian: "le")?),
      bytes.to_hex(bytes.from_int(value: 0x0102030405060708, width: 8, endian: "be")?)
    ]

    // Soft error codes BYTES001..BYTES005
    let mut err_codes: list<str> = []
    match bytes.alloc(-1) { ok(_) => {}, err(e) => { err_codes.push(e.code) } }
    match bytes.from_list([300]) { ok(_) => {}, err(e) => { err_codes.push(e.code) } }
    match bytes.to_str(bytes.from_hex("fffe")?) { ok(_) => {}, err(e) => { err_codes.push(e.code) } }
    match bytes.from_hex("abc") { ok(_) => {}, err(e) => { err_codes.push(e.code) } }
    match bytes.from_base64("SGVsbG8") { ok(_) => {}, err(e) => { err_codes.push(e.code) } }
    match bytes.from_base64("AB==") { ok(_) => {}, err(e) => { err_codes.push(e.code) } }
    match bytes.read_int(data: raw_ints, offset: 15, width: 4) { ok(_) => {}, err(e) => { err_codes.push(e.code) } }
    match bytes.from_int(value: 1, width: 3) { ok(_) => {}, err(e) => { err_codes.push(e.code) } }

    {
      empty_len:, alloc_hex:, str_rt:, list_rt:, hex_rt:, b64_rt:, disp_str:, fstr_disp:,
      slice_syntax:, slice_builtin:, slice_op:, slice_clamped:, snap_after_mut:, mutated_hex:,
      popped_vals:, concat_res:, self_concat:, shared_slice_concat:, nested_mut_hex:, nested_pop:,
      closure_cow_snap:, loop_sum:, cmp_lt:, cmp_gt:, cmp_eq:, cmp_ne:, idx_found:, idx_miss:,
      idx_empty:, hash_eq:, read_ints:, from_ints:, err_codes:
    }
  }
}
"#;
    let file_p = tmp.path().join("bytes_v011.dado");
    std::fs::write(&file_p, src).unwrap();
    let file_s = file_p.to_string_lossy().to_string();

    let (vm_ok, vm_val) = run_dado(&["run", &file_s]);
    assert!(vm_ok && vm_val["ok"] == true, "VM bytes suite failed: {}", vm_val);
    assert_eq!(vm_val["out"]["empty_len"], 0);
    assert_eq!(vm_val["out"]["alloc_hex"], "00000000");
    assert_eq!(vm_val["out"]["str_rt"], "Hello, Dado!");
    assert_eq!(vm_val["out"]["hex_rt"], "deadbeef00ff");
    assert_eq!(vm_val["out"]["b64_rt"], "deadbeef00ff");
    assert_eq!(vm_val["out"]["disp_str"], "SGVsbG8sIERhZG8h");
    assert_eq!(vm_val["out"]["fstr_disp"], "b64=SGVsbG8sIERhZG8h");
    assert_eq!(vm_val["out"]["slice_syntax"], "Dado");
    assert_eq!(vm_val["out"]["slice_builtin"], "Hello");
    assert_eq!(vm_val["out"]["slice_op"], "Dado!");
    assert_eq!(vm_val["out"]["slice_clamped"], "Hello, Dado!");
    assert_eq!(vm_val["out"]["snap_after_mut"], "0a191e28");
    assert_eq!(vm_val["out"]["mutated_hex"], "63191e2832");
    assert_eq!(vm_val["out"]["closure_cow_snap"], "0a191e28");
    assert_eq!(vm_val["out"]["concat_res"], "0102030405");
    assert_eq!(vm_val["out"]["self_concat"], "aabbaabb");
    assert_eq!(vm_val["out"]["shared_slice_concat"], "112233442233");
    assert_eq!(vm_val["out"]["nested_mut_hex"], "012a03");
    assert_eq!(vm_val["out"]["nested_pop"], 99);
    assert_eq!(vm_val["out"]["loop_sum"], 0 + 0x7F + 0x80 + 0xFF);
    assert_eq!(vm_val["out"]["cmp_lt"], true);
    assert_eq!(vm_val["out"]["cmp_gt"], true);
    assert_eq!(vm_val["out"]["cmp_eq"], true);
    assert_eq!(vm_val["out"]["cmp_ne"], true);
    assert_eq!(vm_val["out"]["idx_found"], 7);
    assert_eq!(vm_val["out"]["idx_miss"], -1);
    assert_eq!(vm_val["out"]["idx_empty"], 0);
    assert_eq!(vm_val["out"]["hash_eq"], true);
    assert_eq!(
        vm_val["out"]["err_codes"],
        serde_json::json!(["BYTES001", "BYTES001", "BYTES002", "BYTES003", "BYTES004", "BYTES004", "BYTES005", "BYTES005"])
    );

    // Native AOT build & run -> byte-exact parity with VM!
    let bin_p = tmp.path().join(if cfg!(windows) { "bytes_v011.exe" } else { "bytes_v011" });
    let (bld_ok, bld_v) = run_dado(&["build", &file_s, "--native", "-o", &bin_p.to_string_lossy()]);
    assert!(bld_ok, "native bytes build failed: {}", bld_v);
    let (nat_ok, nat_val, nat_err) = run_native_bin(&bin_p, &[]);
    assert!(nat_ok, "native bytes run failed: {} stderr={}", nat_val, nat_err);
    assert_eq!(nat_val["out"], vm_val["out"], "VM vs Native bytes suite output mismatch!");

    // Hard runtime faults VM003 (index OOB) & VM002 (byte value out of 0..=255) on BOTH VM & Native!
    for (mode, want_code) in [
        ("bad_idx_neg", "VM003"),
        ("bad_idx_oob", "VM003"),
        ("bad_push_val", "VM002"),
        ("bad_set_val", "VM002"),
    ] {
        let (vok, vv) = run_dado(&["run", &file_s, "--mode", mode]);
        assert!(!vok && vv["code"] == want_code, "VM mode={} expected {}, got {}", mode, want_code, vv);
        let (nok, nv, nerr) = run_native_bin(&bin_p, &["--mode", mode]);
        assert!(!nok && nv["code"] == want_code, "Native mode={} expected {}, got {} stderr={}", mode, want_code, nv, nerr);
    }
}

#[test]
fn test_v011_fs_binary_io_cli_schema_format_ide_and_debug_alloc() {
    let tmp = tempfile::tempdir().unwrap();

    // 1. fs.read_bytes / fs.write_bytes binary round-trip (all 256 bytes 0x00..=0xFF including \0, \r, \n, 0x1A) + CLI schema & Base64 arg
    let bin_io_src = r#"
type Blob = bytes

fn checksum(b: Blob) -> int {
  let mut acc = 0
  for x in b {
    acc = ((acc << 5) ^ (acc >> 2) ^ x) & 0x7FFF_FFFF
  }
  acc
}

cell bin_tool {
  cap fs.read, fs.write
  in  { target: path, payload: Blob }
  out { wrote: int, read_len: int, exact: bool, csum: int, echoed: Blob }
  run {
    let mut full = bytes.empty()
    let mut i = 0
    while i < 256 {
      full.push(i)
      i = i + 1
    }
    let combined = full + payload
    let wr = fs.write_bytes(path: target, data: combined)?
    let rd = fs.read_bytes(path: target)?
    {
      wrote: wr.bytes,
      read_len: rd.len,
      exact: rd == combined,
      csum: checksum(rd),
      echoed: payload
    }
  }
}
"#;
    let io_p = tmp.path().join("bin_tool.dado");
    std::fs::write(&io_p, bin_io_src).unwrap();
    let io_s = io_p.to_string_lossy().to_string();

    // Build native binary
    let io_bin = tmp.path().join(if cfg!(windows) { "bin_tool.exe" } else { "bin_tool" });
    let (bld_ok, bld_v) = run_dado(&["build", &io_s, "--native", "-o", &io_bin.to_string_lossy()]);
    assert!(bld_ok, "native build bin_tool failed: {}", bld_v);

    // 1a. CLI --schema parity (contentEncoding: "base64")
    let (vm_sc_ok, vm_sc) = run_dado(&["run", &io_s, "--schema"]);
    let (nat_sc_ok, nat_sc, nat_sc_err) = run_native_bin(&io_bin, &["--schema"]);
    assert!(vm_sc_ok && nat_sc_ok, "schema failed: vm={} nat={} err={}", vm_sc, nat_sc, nat_sc_err);
    assert_eq!(vm_sc["input"]["properties"]["payload"]["contentEncoding"], "base64");
    assert_eq!(vm_sc["output"]["properties"]["echoed"]["contentEncoding"], "base64");
    assert_eq!(nat_sc, vm_sc, "VM vs Native --schema mismatch for bytes!");

    // 1b. Binary file round-trip + valid Base64 arg ("SGVsbG8=" = "Hello")
    let vm_out_file = tmp.path().join("vm_all256.bin");
    let nat_out_file = tmp.path().join("nat_all256.bin");
    let (vm_ok, vm_res) = run_dado(&["run", &io_s, "--target", &vm_out_file.to_string_lossy(), "--payload", "SGVsbG8="]);
    let (nat_ok, nat_res, nat_err) = run_native_bin(&io_bin, &["--target", &nat_out_file.to_string_lossy(), "--payload", "SGVsbG8="]);
    assert!(vm_ok && vm_res["ok"] == true, "VM bin_tool failed: {}", vm_res);
    assert!(nat_ok && nat_res["ok"] == true, "Native bin_tool failed: {} err={}", nat_res, nat_err);
    assert_eq!(vm_res["out"]["wrote"], 261);
    assert_eq!(vm_res["out"]["read_len"], 261);
    assert_eq!(vm_res["out"]["exact"], true);
    assert_eq!(vm_res["out"]["echoed"], "SGVsbG8=");
    assert_eq!(nat_res["out"], vm_res["out"], "VM vs Native bin_tool output mismatch!");
    assert_eq!(nat_res["ops"], vm_res["ops"], "VM vs Native committed ops mismatch!");
    let vm_disk = std::fs::read(&vm_out_file).unwrap();
    let nat_disk = std::fs::read(&nat_out_file).unwrap();
    assert_eq!(vm_disk.len(), 261);
    assert_eq!(vm_disk, nat_disk, "disk binary files diverged between VM and Native!");
    for b in 0..=255u8 {
        assert_eq!(vm_disk[b as usize], b);
    }

    // 1c. Invalid Base64 CLI input -> IN003 on BOTH VM and Native!
    let (v_bad_ok, v_bad) = run_dado(&["run", &io_s, "--target", &vm_out_file.to_string_lossy(), "--payload", "not!valid"]);
    let (n_bad_ok, n_bad, _) = run_native_bin(&io_bin, &["--target", &nat_out_file.to_string_lossy(), "--payload", "not!valid"]);
    assert!(!v_bad_ok && v_bad["code"] == "IN003", "VM expected IN003, got {}", v_bad);
    assert!(!n_bad_ok && n_bad["code"] == "IN003", "Native expected IN003, got {}", n_bad);

    // 2. `dado fix` round-trip idempotency + `dado check`, `dado map`, `dado def`, `dado refs`, `dado inspect bytes.read_int`
    let fix_p = tmp.path().join("fmt_v011.dado");
    std::fs::write(&fix_p, bin_io_src).unwrap();
    let fix_s = fix_p.to_string_lossy().to_string();
    let (f1_ok, f1_v) = run_dado(&["fix", &fix_s]);
    assert!(f1_ok, "dado fix pass 1 failed: {}", f1_v);
    let after1 = std::fs::read_to_string(&fix_p).unwrap();
    let (f2_ok, f2_v) = run_dado(&["fix", &fix_s]);
    assert!(f2_ok, "dado fix pass 2 failed: {}", f2_v);
    let after2 = std::fs::read_to_string(&fix_p).unwrap();
    assert_eq!(after1, after2, "dado fix is not idempotent on v0.11 bytes+bitwise code!");

    let (chk_ok, chk_v) = run_dado(&["check", &fix_s]);
    assert!(chk_ok, "dado check after fix failed: {}", chk_v);
    let (map_ok, map_v) = run_dado(&["map", &fix_s]);
    assert!(map_ok && map_v["entry"] == "bin_tool", "dado map failed: {}", map_v);
    let (def_ok, def_v) = run_dado(&["def", &fix_s, "Blob"]);
    assert!(def_ok && def_v["count"] == 1, "dado def Blob failed: {}", def_v);
    let (refs_ok, refs_v) = run_dado(&["refs", &fix_s, "Blob"]);
    assert!(refs_ok && refs_v["count"].as_i64().unwrap_or(0) >= 3, "dado refs Blob failed: {}", refs_v);
    let (insp_ok, insp_v) = run_dado(&["inspect", &fix_s, "bytes.read_int"]);
    assert!(insp_ok && insp_v["name"] == "bytes.read_int", "dado inspect bytes.read_int failed: {}", insp_v);

    // 3. C99 strict `-Wall -Wextra -Werror -DDADO_RT_DEBUG_ALLOC` zero-warning & zero-leak stress test!
    let stress_src = r#"
fn bit_mix(x: int) -> int {
  let a = ((x << 7) ^ (x >> 3)) & 0xFFFF_FFFF
  ~a | (x & 0xFF)
}

cell bytes_stress {
  in  { n: int = 200 }
  out { total_len: int, mix: int, hash: str }
  run {
    let mut acc = bytes.empty()
    let mut i = 0
    while i < n {
      let mut chunk = bytes.alloc(8)?
      chunk[0] = i & 0xFF
      chunk[7] = (~i) & 0xFF
      chunk.push((i * 3) & 0xFF)
      let popped = chunk.pop() ?? 0
      let snap = chunk[1..6]
      chunk[2] = popped & 0xFF
      chunk = chunk + snap
      let mut dup = chunk[0..4]
      dup = dup + dup
      let mut box_r = { b: dup }
      box_r.b.push(i & 0xFF)
      let _ = box_r.b.pop()
      let from_i = bytes.from_int(value: bit_mix(i), width: 4, endian: "be")?
      let rd = bytes.read_int(data: from_i, offset: 0, width: 4, signed: true, endian: "be")?
      let _ = bytes.from_hex(bytes.to_hex(from_i))?
      let _ = bytes.from_base64(bytes.to_base64(snap))?
      let _ = bytes.to_list(from_i)
      let _ = bytes.index_of(data: chunk, sub: snap)
      let _ = bytes.to_str(bytes.from_str("ok"))?
      let _ = bytes.to_str(bytes.from_hex("ffff")?) !? "err"
      acc = acc + bytes.concat([chunk, box_r.b, bytes.from_int(value: rd, width: 4, endian: "le")?])
      i = i + 1
    }
    let mut mix = 0
    for bv in acc[0..64] {
      mix = (mix + bit_mix(bv)) & 0x7FFF_FFFF
    }
    { total_len: acc.len, mix:, hash: bytes.hash(acc) }
  }
}
"#;
    let stress_p = tmp.path().join("bytes_stress.dado");
    let stress_c = tmp.path().join("bytes_stress.c");
    std::fs::write(&stress_p, stress_src).unwrap();
    let (em_ok, em_v) = run_dado(&["build", &stress_p.to_string_lossy(), "--emit-c", &stress_c.to_string_lossy()]);
    assert!(em_ok, "emit-c stress failed: {}", em_v);

    let cc = find_test_c_compiler();
    let dbg_bin = tmp.path().join(if cfg!(windows) { "bytes_stress_dbg.exe" } else { "bytes_stress_dbg" });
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
    cmd.arg("-o").arg(&dbg_bin).arg(&stress_c);
    #[cfg(not(windows))]
    cmd.arg("-lm");

    let cc_out = cmd.output().expect("failed to invoke C compiler for bytes stress test");
    assert!(
        cc_out.status.success(),
        "bytes stress -Wall -Wextra -Werror -DDADO_RT_DEBUG_ALLOC compile failed:\n{}",
        String::from_utf8_lossy(&cc_out.stderr)
    );

    let (st_ok, st_val, st_err) = run_native_bin(&dbg_bin, &[]);
    assert!(st_ok && st_val["ok"] == true, "bytes stress run failed: {} stderr={}", st_val, st_err);
    assert!(!st_err.contains("DADO_RT_LEAK"), "memory leak detected in bytes stress: {}", st_err);
    assert!(!st_err.contains("DADO_RT_DOUBLE_FREE"), "double free detected in bytes stress: {}", st_err);
    assert_eq!(st_val["out"]["total_len"], 200 * (8 + 5 + 8 + 4));

    // Also verify stress output matches VM identically!
    let (svm_ok, svm_val) = run_dado(&["run", &stress_p.to_string_lossy()]);
    assert!(svm_ok, "VM stress run failed: {}", svm_val);
    assert_eq!(st_val["out"], svm_val["out"], "VM vs Native bytes stress output mismatch!");
}

#[test]
fn test_v011_audit_regressions_vm_native_and_mock() {
    let tmp = tempfile::tempdir().unwrap();

    // Regressions 1..5 + signed 1-byte read_int (VM + Native + -Werror -DDADO_RT_DEBUG_ALLOC)
    let main_src = r#"
fn pair_bool(p: bool, q: bool) -> list<bool> {
  [p, q]
}

fn id_int(x: int) -> int {
  x
}

fn make_owned_slice() -> bytes {
  let orig = bytes.from_hex("aabbccddeeff") !? bytes.empty()
  orig[2..5]
}

fn make_deep_slice() -> bytes {
  let orig = bytes.from_hex("0102030405060708") !? bytes.empty()
  let s1 = orig[1..7]
  s1[2..5]
}

// Regression 5: Unboxed pure numeric fn bitwise evaluation order with side-effecting right block
fn side_effect_bitwise() -> list<int> {
  let mut x = 3
  let r_and = x & {
    x = 0
    1
  }
  let mut y = 2
  let r_or = y | {
    y = 0
    1
  }
  let mut z = 5
  let r_xor = z ^ {
    z = 0
    3
  }
  let mut s = 4
  let r_shl = s << {
    s = 0
    1
  }
  let mut t = 8
  let r_shr = t >> {
    t = 0
    1
  }
  [r_and, r_or, r_xor, r_shl, r_shr]
}

cell audit_v011 {
  in { mode: str = "ok" }
  out {
    unary_pipe: list<str>,
    neg_pipe_group: int,
    generic_vs_bar: list<bool>,
    enum_generic: str,
    list_bytes_snap: str,
    list_bytes_mut: str,
    list_bytes_pop: int,
    owned_slice_hex: str,
    owned_slice_pop: int,
    deep_slice_grow: str,
    utf8_errs: list<str>,
    nul_utf8_len: int,
    nul_utf8_rt_hex: str,
    b64_errs: list<str>,
    side_eff_bits: list<int>,
    read_i8: list<int>
  }
  run {
    if mode == "soft_bitnot" {
      let e: any = err("soft")
      let _ = (~e) !? 42
    }
    if mode == "soft_bitand" {
      let e: any = err("soft")
      let _ = (e & 1) !? 42
    }
    if mode == "soft_bitor" {
      let e: any = err("soft")
      let _ = (1 | e) !? 42
    }
    if mode == "soft_bitxor" {
      let e: any = err("soft")
      let _ = (e ^ 1) !? 42
    }
    if mode == "soft_shl" {
      let e: any = err("soft")
      let _ = (e << 1) !? 42
    }
    if mode == "soft_shr" {
      let e: any = err("soft")
      let _ = (1 >> e) !? 42
    }
    if mode == "soft_bytes_concat_elem" {
      let e: any = err("soft")
      let _ = bytes.concat([e]) !? bytes.empty()
    }
    if mode == "soft_bytes_to_hex" {
      let e: any = err("soft")
      let _ = bytes.to_hex(e) !? "fallback"
    }
    if mode == "bad_slice_builtin" {
      let bad: any = 123
      let _ = slice(bad, start: 0, end: 1) !? []
    }

    // Regression 1: unary tighter than |> + looks_like_generic_call Bar termination
    let u1 = -1 |> str()
    let u2 = ~0 |> str()
    let u3 = !false |> str()
    let neg_pipe_group = -(1 |> id_int())
    let a = 1
    let b = 0
    let c = 2
    let xv = 5
    let generic_vs_bar = pair_bool(p: a < b | c, q: xv > (1))
    let enum_generic = data.from_json<enum("a"|"b")>("\"a\"")?

    // Regression 2: list<bytes> nested write-back & COW isolation
    let mut xs = [bytes.from_hex("010203")?]
    let snap = xs
    xs[0][1] = 0xAA
    xs[0].push(0xFF)
    let list_bytes_pop = xs[0].pop() ?? -1
    let list_bytes_snap = bytes.to_hex(snap[0])
    let list_bytes_mut = bytes.to_hex(xs[0])

    // Regression 3: slice view (offset > 0) after original drops (view->rc == 1 && buf->rc == 1)
    let mut v = make_owned_slice()
    v[0] = 0x11
    v.push(0x99)
    let owned_slice_pop = v.pop() ?? -1
    v.push(0x77)
    let owned_slice_hex = bytes.to_hex(v)

    let mut dv = make_deep_slice()
    dv[1] = 0xEE
    let mut k = 0
    while k < 16 {
      dv.push(0xA0 + k)
      k = k + 1
    }
    let deep_slice_grow = bytes.to_hex(dv)

    // Regression 4: strict UTF-8 malicious vectors + embedded NUL + Base64 edge vectors
    let bad_utf8_hex = ["c0af", "e080af", "f08080af", "eda080", "edbfbf", "f4908080", "e282", "f09f98"]
    let mut utf8_errs: list<str> = []
    for hx in bad_utf8_hex {
      let raw = bytes.from_hex(hx)?
      match bytes.to_str(raw) {
        ok(_) => { utf8_errs.push("UNEXPECTED_OK") },
        err(e) => { utf8_errs.push(e.code) }
      }
    }
    let nul_bytes = bytes.from_hex("610062")?
    let nul_str = bytes.to_str(nul_bytes)?
    let nul_utf8_len = nul_str.len
    let nul_utf8_rt_hex = bytes.to_hex(bytes.from_str(nul_str))

    let bad_b64 = ["AA=A", "A=AA", "====", "AB==", "AAB=", "A", "AA", "AAA", "SGVsbG8"]
    let mut b64_errs: list<str> = []
    for bs in bad_b64 {
      match bytes.from_base64(bs) {
        ok(_) => { b64_errs.push("UNEXPECTED_OK") },
        err(e) => { b64_errs.push(e.code) }
      }
    }

    // Regression 5: unboxed numeric bitwise evaluation order
    let side_eff_bits = side_effect_bitwise()

    // P2-3: width == 1 signed read_int via memcpy
    let i8_buf = bytes.from_hex("80ff7f00")?
    let read_i8 = [
      bytes.read_int(data: i8_buf, offset: 0, width: 1, signed: true)?,
      bytes.read_int(data: i8_buf, offset: 1, width: 1, signed: true)?,
      bytes.read_int(data: i8_buf, offset: 2, width: 1, signed: true)?,
      bytes.read_int(data: i8_buf, offset: 3, width: 1, signed: true)?
    ]

    {
      unary_pipe: [u1, u2, u3],
      neg_pipe_group:,
      generic_vs_bar:,
      enum_generic:,
      list_bytes_snap:,
      list_bytes_mut:,
      list_bytes_pop:,
      owned_slice_hex:,
      owned_slice_pop:,
      deep_slice_grow:,
      utf8_errs:,
      nul_utf8_len:,
      nul_utf8_rt_hex:,
      b64_errs:,
      side_eff_bits:,
      read_i8:
    }
  }
}
"#;
    let src_p = tmp.path().join("audit_v011.dado");
    let c_p = tmp.path().join("audit_v011.c");
    std::fs::write(&src_p, main_src).unwrap();
    let src_s = src_p.to_string_lossy().to_string();

    // Formatter round-trip idempotency check (especially unary + pipe!)
    let (fix1_ok, fix1_v) = run_dado(&["fix", &src_s]);
    assert!(fix1_ok, "dado fix pass 1 failed on audit_v011: {}", fix1_v);
    let after1 = std::fs::read_to_string(&src_p).unwrap();
    let (fix2_ok, fix2_v) = run_dado(&["fix", &src_s]);
    assert!(fix2_ok, "dado fix pass 2 failed on audit_v011: {}", fix2_v);
    let after2 = std::fs::read_to_string(&src_p).unwrap();
    assert_eq!(after1, after2, "dado fix not idempotent on unary + pipe expressions!");

    // VM run
    let (vm_ok, vm_val) = run_dado(&["run", &src_s]);
    assert!(vm_ok && vm_val["ok"] == true, "VM audit_v011 failed: {}", vm_val);
    let out = &vm_val["out"];
    assert_eq!(out["unary_pipe"], serde_json::json!(["-1", "-1", "true"]));
    assert_eq!(out["neg_pipe_group"], -1);
    assert_eq!(out["generic_vs_bar"], serde_json::json!([true, true]));
    assert_eq!(out["enum_generic"], "a");
    assert_eq!(out["list_bytes_snap"], "010203");
    assert_eq!(out["list_bytes_mut"], "01aa03");
    assert_eq!(out["list_bytes_pop"], 255);
    assert_eq!(out["owned_slice_hex"], "11ddee77");
    assert_eq!(out["owned_slice_pop"], 0x99);
    assert_eq!(out["deep_slice_grow"], "04ee06a0a1a2a3a4a5a6a7a8a9aaabacadaeaf");
    assert_eq!(
        out["utf8_errs"],
        serde_json::json!(["BYTES002", "BYTES002", "BYTES002", "BYTES002", "BYTES002", "BYTES002", "BYTES002", "BYTES002"])
    );
    assert_eq!(out["nul_utf8_len"], 3);
    assert_eq!(out["nul_utf8_rt_hex"], "610062");
    assert_eq!(
        out["b64_errs"],
        serde_json::json!(["BYTES004", "BYTES004", "BYTES004", "BYTES004", "BYTES004", "BYTES004", "BYTES004", "BYTES004", "BYTES004"])
    );
    assert_eq!(out["side_eff_bits"], serde_json::json!([1, 3, 6, 8, 4]));
    assert_eq!(out["read_i8"], serde_json::json!([-128, -1, 127, 0]));

    // Emit C and compile with -std=c99 -O2 -Wall -Wextra -Werror -DDADO_RT_DEBUG_ALLOC
    let (em_ok, em_v) = run_dado(&["build", &src_s, "--emit-c", &c_p.to_string_lossy()]);
    assert!(em_ok, "emit-c audit_v011 failed: {}", em_v);
    let cc = find_test_c_compiler();
    let dbg_bin = tmp.path().join(if cfg!(windows) { "audit_v011_dbg.exe" } else { "audit_v011_dbg" });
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
    let cc_out = cmd.output().expect("failed to invoke C compiler for audit_v011");
    assert!(
        cc_out.status.success(),
        "audit_v011 -Werror -DDADO_RT_DEBUG_ALLOC compile failed:\n{}",
        String::from_utf8_lossy(&cc_out.stderr)
    );

    // Native run parity + 0 leaks / 0 double-free
    let (nat_ok, nat_val, nat_err) = run_native_bin(&dbg_bin, &[]);
    assert!(nat_ok && nat_val["ok"] == true, "Native audit_v011 failed: {} stderr={}", nat_val, nat_err);
    assert!(!nat_err.contains("DADO_RT_LEAK"), "leak in audit_v011: {}", nat_err);
    assert!(!nat_err.contains("DADO_RT_DOUBLE_FREE"), "double-free in audit_v011: {}", nat_err);
    assert_eq!(nat_val["out"], vm_val["out"], "VM vs Native audit_v011 mismatch!");

    // Regression 6a: Soft error into bitwise / bytes.* / slice + !? MUST hard-fault (never swallowed by !?) on BOTH VM & Native!
    for (mode, want_code) in [
        ("soft_bitnot", "VM002"),
        ("soft_bitand", "VM002"),
        ("soft_bitor", "VM002"),
        ("soft_bitxor", "VM002"),
        ("soft_shl", "VM002"),
        ("soft_shr", "VM002"),
        ("soft_bytes_concat_elem", "VM002"),
        ("soft_bytes_to_hex", "ARG_ERR"),
        ("bad_slice_builtin", "TYP005"),
    ] {
        let (vok, vv) = run_dado(&["run", &src_s, "--mode", mode]);
        assert!(!vok && vv["code"] == want_code, "VM mode={} expected hard {}, got {}", mode, want_code, vv);
        let (nok, nv, nerr) = run_native_bin(&dbg_bin, &["--mode", mode]);
        assert!(!nok && nv["code"] == want_code, "Native mode={} expected hard {}, got {} stderr={}", mode, want_code, nv, nerr);
        assert!(!nerr.contains("DADO_RT_LEAK"), "leak in audit_v011 mode={}: {}", mode, nerr);
        assert!(!nerr.contains("DADO_RT_DOUBLE_FREE"), "double-free in audit_v011 mode={}: {}", mode, nerr);
    }

    // Regression 6b: `dado test --mock-cap` with `fs.read_bytes` Base64 mock auto-coercing to `bytes`
    let mock_dado = tmp.path().join("mock_read_bytes.dado");
    std::fs::write(
        &mock_dado,
        r#"
cell read_bin {
  cap fs.read
  in  { p: path }
  out { len: int, hex: str, text: str }
  run {
    let b = fs.read_bytes(p)?
    { len: b.len, hex: bytes.to_hex(b), text: bytes.to_str(b) !? "bad_utf8" }
  }
}
"#,
    )
    .unwrap();
    let mock_json = tmp.path().join("mock_cap.json");
    std::fs::write(&mock_json, r#"{"fs.read_bytes:a.bin": "SGVsbG8="}"#).unwrap();
    let (tok, tv) = run_dado(&[
        "test",
        &mock_dado.to_string_lossy(),
        "--cell",
        "read_bin",
        "--in",
        r#"{"p":"a.bin"}"#,
        "--mock-cap",
        &mock_json.to_string_lossy(),
    ]);
    assert!(tok && tv["ok"] == true, "dado test --mock-cap fs.read_bytes failed: {}", tv);
    assert_eq!(tv["out"]["len"], 5);
    assert_eq!(tv["out"]["hex"], "48656c6c6f");
    assert_eq!(tv["out"]["text"], "Hello");

    // Invalid Base64 in mock returns soft BYTES004
    let bad_mock_json = tmp.path().join("mock_cap_bad.json");
    std::fs::write(&bad_mock_json, r#"{"fs.read_bytes:a.bin": "not!b64"}"#).unwrap();
    let (btok, btv) = run_dado(&[
        "test",
        &mock_dado.to_string_lossy(),
        "--cell",
        "read_bin",
        "--in",
        r#"{"p":"a.bin"}"#,
        "--mock-cap",
        &bad_mock_json.to_string_lossy(),
    ]);
    assert!(!btok && btv["code"] == "BYTES004", "expected BYTES004 on invalid Base64 mock, got {}", btv);
}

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

#[test]
fn test_v014_algebraic_effects_vm_vs_native_full_parity() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();

    let eff_p = root.join("eff.dado");
    std::fs::write(
        &eff_p,
        r#"effect Log {
  emit(msg: str) -> any
}

effect Config {
  get(key: str) -> str
}

effect Abort {
  stop(reason: str) -> int
}

effect Task {
  yield_val(v: int) -> int
}
"#,
    )
    .unwrap();

    let main_p = root.join("main.dado");
    std::fs::write(
        &main_p,
        r#"use "./eff.dado" { Log, Config, Abort, Task }

fn greet_worker(name: str) -> str with Log, Config {
  let prefix = Config.get(key: "prefix")
  f"start:{name}" |> Log.emit()
  Log.emit(msg: f"prefix={prefix}")
  f"{prefix}:{name}"
}

fn task_a() -> int with Task {
  let x1 = Task.yield_val(10)
  let x2 = Task.yield_val(30)
  x1 + x2
}

fn task_b() -> int with Task {
  let y1 = Task.yield_val(20)
  let y2 = Task.yield_val(40)
  y1 + y2
}

cell effects_suite {
  in  { user: str = "ada" }
  out {
    nested_res: str,
    nested_logs: list<str>,
    around_val: int,
    around_logs: list<str>,
    abort_val: int,
    abort_logs: list<str>,
    sched_trace: list<int>,
    sched_total: int,
    ctx_ok: int
  }
  run {
    // 1. Nested 2-layer handle (inner Config, outer Log) + colorless fn with + pipe + !? inside body
    let mut nested_logs: list<str> = []
    let nested_res = handle {
      let inner_r = handle {
        let g = greet_worker(user)
        let recovered = (err("soft_err", "ok") !? "fallback")
        f"{g}|{recovered}"
      } with {
        Config.get(key, resume) => {
          Log.emit(f"cfg:{key}")
          resume("HELLO")
        }
      }
      Log.emit("outer_done")
      inner_r
    } with {
      Log.emit(msg, resume) => {
        nested_logs.push(msg)
        resume(none)
      }
    }

    // 2. Around-interception (before + resume + after transform)
    let mut around_logs: list<str> = []
    let around_val = handle {
      let a = Config.get("x")
      let b = Config.get("y")
      if a == "X" && b == "Y" { 7 } else { 0 }
    } with {
      Config.get(k, resume) => {
        around_logs.push(f"before:{k}")
        let r = resume(txt.upper(k))
        around_logs.push(f"after:{k}:{r}")
        r * 10
      }
    }

    // 3. Early abort (omitting resume)
    let mut abort_logs: list<str> = []
    let abort_val = handle {
      let mut local_x = 1
      local_x = local_x + 1
      let _never = Abort.stop(f"halt:{local_x}")
      999
    } with {
      Abort.stop(reason, _resume) => {
        abort_logs.push(reason)
        ret -42
      }
    }

    // 4. Mini colorless cooperative multi-task event-loop scheduler (zero async/await!)
    let mut sched_trace: list<int> = []
    let mut queue: list<any> = []
    let mut started_b = false
    let sched_total = handle {
      task_a()
    } with {
      Task.yield_val(v, resume) => {
        sched_trace.push(v)
        queue.push(resume)
        if !started_b {
          started_b = true
          handle {
            task_b()
          } with {
            Task.yield_val(vb, resumeb) => {
              sched_trace.push(vb)
              queue.push(resumeb)
              let next_k = queue[0]
              queue = queue[1..]
              let ra = next_k(vb + 1)
              if queue.len > 0 {
                let rem_k = queue[0]
                queue = queue[1..]
                ra + rem_k(100)
              } else {
                ra
              }
            }
          }
        } else {
          let next_k = queue[0]
          queue = queue[1..]
          next_k(v + 1)
        }
      }
    }

    // 5. Contextual keyword non-regression: `handle`, `effect`, `with` as ordinary variables & fields
    let handle = true
    let effect = 7
    let with = 3
    let rec = { handle:, effect:, with: }
    let ctx_ok = if handle { rec.effect + rec.with } else { 0 }

    {
      nested_res:,
      nested_logs:,
      around_val:,
      around_logs:,
      abort_val:,
      abort_logs:,
      sched_trace:,
      sched_total:,
      ctx_ok:
    }
  }
}
"#,
    )
    .unwrap();

    let main_s = main_p.to_string_lossy().to_string();

    // 1. Static check passes
    let (ok_c, chk) = run_dado(&["check", &main_s]);
    assert!(ok_c && chk["ok"] == true, "effects_suite check failed: {}", chk);

    // 2. Run on Rust VM
    let (ok_vm, vm_v) = run_dado(&["run", &main_s, "--user", "grace"]);
    assert!(ok_vm && vm_v["ok"] == true, "VM run failed: {}", vm_v);
    let vm_out = &vm_v["out"];
    assert_eq!(vm_out["nested_res"], "HELLO:grace|fallback");
    assert_eq!(
        vm_out["nested_logs"],
        serde_json::json!(["cfg:prefix", "start:grace", "prefix=HELLO", "outer_done"])
    );
    assert_eq!(vm_out["around_val"], 700);
    assert_eq!(
        vm_out["around_logs"],
        serde_json::json!(["before:x", "before:y", "after:y:7", "after:x:70"])
    );
    assert_eq!(vm_out["abort_val"], -42);
    assert_eq!(vm_out["abort_logs"], serde_json::json!(["halt:2"]));
    assert_eq!(vm_out["sched_trace"], serde_json::json!([10, 20, 30, 40]));
    assert_eq!(vm_out["sched_total"], 193);
    assert_eq!(vm_out["ctx_ok"], 10);

    // 3. Emit C99 + compile with strict `-Wall -Wextra -Werror -DDADO_RT_DEBUG_ALLOC`
    let emitted_c = root.join("effects_suite.c");
    let (em_ok, em_v) = run_dado(&["build", &main_s, "--emit-c", &emitted_c.to_string_lossy()]);
    assert!(em_ok && em_v["ok"] == true, "emit-c failed: {}", em_v);

    let cc = find_test_c_compiler();
    let dbg_bin = root.join(if cfg!(windows) {
        "effects_suite_dbg.exe"
    } else {
        "effects_suite_dbg"
    });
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
    cmd.arg("-o").arg(&dbg_bin).arg(&emitted_c);
    #[cfg(not(windows))]
    cmd.arg("-lm");
    let cc_out = cmd.output().expect("failed to compile effects_suite_dbg");
    assert!(
        cc_out.status.success(),
        "effects_suite -Werror -DDADO_RT_DEBUG_ALLOC compile failed:\n{}",
        String::from_utf8_lossy(&cc_out.stderr)
    );

    let (ok_dbg, dbg_v, dbg_err) = run_native_bin(&dbg_bin, &["--user", "grace"]);
    assert!(
        !dbg_err.contains("DADO_RT_LEAK") && !dbg_err.contains("DADO_RT_DOUBLE_FREE"),
        "memory bug under DADO_RT_DEBUG_ALLOC:\n{}",
        dbg_err
    );
    assert!(ok_dbg && dbg_v["ok"] == true, "native dbg run failed: {}", dbg_v);
    assert_eq!(
        dbg_v["out"], vm_v["out"],
        "VM vs Native AOT mismatch!\nVM: {}\nNative: {}",
        vm_v["out"], dbg_v["out"]
    );

    // 4. Also verify `dado build --native` end-to-end
    let nat_bin = root.join(if cfg!(windows) {
        "effects_suite_nat.exe"
    } else {
        "effects_suite_nat"
    });
    let (bn_ok, bn_v) = run_dado(&["build", &main_s, "--native", "-o", &nat_bin.to_string_lossy()]);
    assert!(bn_ok && bn_v["ok"] == true, "dado build --native failed: {}", bn_v);
    let (ok_nat, nat_v, _) = run_native_bin(&nat_bin, &["--user", "grace"]);
    assert!(ok_nat && nat_v["out"] == vm_v["out"], "native parity mismatch: {}", nat_v);
}

#[test]
fn test_v014_effects_raii_abort_errors_ide_and_debug_alloc() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();

    // =========================================================================
    // 1. Early abort deterministic RAII DadoHandle dtor + nested abort + runtime errors
    //    under strict `-Wall -Wextra -Werror -DDADO_RT_DEBUG_ALLOC` (0 leaks, 0 double-free)
    // =========================================================================
    let raii_dir = root.join("raii_proj");
    let pkg_dir = raii_dir.join("packages").join("raiiext");
    let nat_dir = pkg_dir.join("native");
    std::fs::create_dir_all(&nat_dir).unwrap();

    std::fs::write(
        raii_dir.join("dado.toml"),
        r#"[project]
name = "raii-eff"
entry = "main.dado"

[packages]
raiiext = { path = "./packages/raiiext" }
"#,
    )
    .unwrap();
    std::fs::write(
        pkg_dir.join("dado.toml"),
        r#"[project]
name = "raiiext"
entry = "mod.dado"

[extern]
c_sources = ["./native/raiiext.c"]
"#,
    )
    .unwrap();
    std::fs::write(
        pkg_dir.join("mod.dado"),
        r#"@extern(abi: "c", symbol: "eff_open_counter", cap: "host.raii")
fn eff_open_counter() -> handle<Counter>!

@extern(abi: "c", symbol: "eff_drop_count", cap: "host.raii")
fn eff_drop_count() -> int
"#,
    )
    .unwrap();
    let raii_c = nat_dir.join("raiiext.c");
    std::fs::write(
        &raii_c,
        r#"#include "dado_extern.h"
#include <stdlib.h>

static int64_t g_eff_drops = 0;

static void eff_counter_dtor(void* p) {
    g_eff_drops++;
    free(p);
}

DadoVal eff_open_counter(void) {
    int* p = (int*)malloc(sizeof(int));
    *p = 42;
    return dado_ext_ok(dado_ext_handle_new("Counter", p, eff_counter_dtor));
}

DadoVal eff_drop_count(void) {
    return dado_ext_int(g_eff_drops);
}
"#,
    )
    .unwrap();

    let raii_main = raii_dir.join("main.dado");
    std::fs::write(
        &raii_main,
        r#"use "@raiiext" { eff_open_counter, eff_drop_count }

effect Abort {
  stop(msg: str) -> int
}

effect Inner {
  ping() -> int
}

cell raii_abort_cell {
  cap host.raii
  out {
    drops_before: int,
    drops_after_abort: int,
    drops_after_nested_abort: int,
    abort_code: int
  }
  run {
    let drops_before = eff_drop_count()
    let abort_code = handle {
      let h = eff_open_counter()?
      let _tag = str(h)
      let _x = Abort.stop("early")
      1
    } with {
      Abort.stop(_m, _k) => -7
    }
    let drops_after_abort = eff_drop_count()

    let _nested = handle {
      let h_outer = eff_open_counter()?
      let _so = str(h_outer)
      handle {
        let h_inner = eff_open_counter()?
        let _si = str(h_inner)
        let _y = Abort.stop("deep_abort")
        2
      } with {
        Inner.ping(k) => k(10)
      }
    } with {
      Abort.stop(_m, _k) => -9
    }
    let drops_after_nested_abort = eff_drop_count()

    {
      drops_before:,
      drops_after_abort:,
      drops_after_nested_abort:,
      abort_code:
    }
  }
}
"#,
    )
    .unwrap();

    let raii_c_out = raii_dir.join("raii_emitted.c");
    let (em_ok, em_v) = run_dado_in(
        &raii_dir,
        &[
            "build",
            &raii_main.to_string_lossy(),
            "--emit-c",
            &raii_c_out.to_string_lossy(),
        ],
    );
    assert!(em_ok && em_v["ok"] == true, "raii emit-c failed: {}", em_v);

    let rt_include = workspace_root().join("crates/dado-cli/src/runtime_c");
    let cc = find_test_c_compiler();
    let raii_bin = raii_dir.join(if cfg!(windows) {
        "raii_dbg.exe"
    } else {
        "raii_dbg"
    });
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
    cmd.arg("-o").arg(&raii_bin).arg(&raii_c_out).arg(&raii_c);
    #[cfg(not(windows))]
    cmd.arg("-lm");
    let cc_out = cmd.output().expect("failed to compile raii_dbg");
    assert!(
        cc_out.status.success(),
        "raii_dbg -Werror -DDADO_RT_DEBUG_ALLOC compile failed:\n{}",
        String::from_utf8_lossy(&cc_out.stderr)
    );

    let (ok_r, rv, rerr) = run_native_bin(&raii_bin, &[]);
    assert!(
        !rerr.contains("DADO_RT_LEAK") && !rerr.contains("DADO_RT_DOUBLE_FREE"),
        "DADO_RT_DEBUG_ALLOC leak/double-free on abort:\n{}",
        rerr
    );
    assert!(ok_r && rv["ok"] == true, "raii_dbg run failed: {}", rv);
    assert_eq!(rv["out"]["drops_before"], 0);
    assert_eq!(rv["out"]["drops_after_abort"], 1);
    assert_eq!(rv["out"]["drops_after_nested_abort"], 3);
    assert_eq!(rv["out"]["abort_code"], -7);

    // =========================================================================
    // 2. Runtime hard-fault parity (VM vs Native AOT + -DDADO_RT_DEBUG_ALLOC):
    //    EFF001 (unhandled), EFF002 (double resume, not swallowed by !?),
    //    EFF003 (expired resume, HOF map suspend, to_json(any_cont), cell boundary)
    // =========================================================================
    let rt_err_p = root.join("rt_eff_errors.dado");
    std::fs::write(
        &rt_err_p,
        r#"effect Log {
  emit(msg: str) -> int
}

fn box_any(x: any) -> any { x }

cell err_cases {
  cap Log
  in  { mode: str = "unhandled" }
  out { v: any }
  run {
    if mode == "unhandled" {
      let x = Log.emit("oops") !? 0
      ret { v: x }
    }
    if mode == "double_resume" {
      let x = handle {
        Log.emit("hi")
      } with {
        Log.emit(_m, resume) => {
          let a = resume(1)
          let b = (resume(2) !? 0)
          a + b
        }
      }
      ret { v: x }
    }
    if mode == "expired" {
      let mut saved: any = none
      let _r = handle {
        Log.emit("save")
      } with {
        Log.emit(_m, resume) => {
          saved = resume
          0
        }
      }
      let out = (saved(42) !? 0)
      ret { v: out }
    }
    if mode == "hof_map" {
      let x = handle {
        let ys = [1, 2] |> map(n => Log.emit(str(n)))
        ys.len
      } with {
        Log.emit(_m, resume) => resume(1)
      }
      ret { v: x }
    }
    if mode == "to_json" {
      let x = handle {
        Log.emit("ser")
      } with {
        Log.emit(_m, resume) => {
          let wrapped = box_any(resume)
          let _j = data.to_json(wrapped) !? "swallowed"
          0
        }
      }
      ret { v: x }
    }
    if mode == "cell_boundary" {
      let mut leaked: any = none
      let _r = handle {
        Log.emit("leak")
      } with {
        Log.emit(_m, resume) => {
          leaked = box_any(resume)
          0
        }
      }
      ret { v: leaked }
    }
    { v: "ok" }
  }
}
"#,
    )
    .unwrap();
    let rt_err_s = rt_err_p.to_string_lossy().to_string();
    let (ok_chk_rt, chk_rt) = run_dado(&["check", &rt_err_s]);
    assert!(ok_chk_rt && chk_rt["ok"] == true, "rt_eff_errors check failed: {}", chk_rt);

    let rt_c_out = root.join("rt_eff_errors.c");
    let (ok_em_rt, em_rt) = run_dado(&["build", &rt_err_s, "--emit-c", &rt_c_out.to_string_lossy()]);
    assert!(ok_em_rt && em_rt["ok"] == true, "rt_eff_errors emit-c failed: {}", em_rt);
    let rt_bin = root.join(if cfg!(windows) {
        "rt_eff_errors_dbg.exe"
    } else {
        "rt_eff_errors_dbg"
    });
    let mut cmd2 = Command::new(&cc);
    cmd2.args([
        "-std=c99",
        "-O2",
        "-Wall",
        "-Wextra",
        "-Werror",
        "-Wno-unused-function",
        "-DDADO_RT_DEBUG_ALLOC",
    ]);
    #[cfg(windows)]
    cmd2.arg("-Wl,--stack,16777216");
    cmd2.arg("-o").arg(&rt_bin).arg(&rt_c_out);
    #[cfg(not(windows))]
    cmd2.arg("-lm");
    let cc2 = cmd2.output().expect("failed to compile rt_eff_errors_dbg");
    assert!(
        cc2.status.success(),
        "rt_eff_errors_dbg compile failed:\n{}",
        String::from_utf8_lossy(&cc2.stderr)
    );

    for (mode, want_code) in [
        ("unhandled", "EFF001"),
        ("double_resume", "EFF002"),
        ("expired", "EFF003"),
        ("hof_map", "EFF003"),
        ("to_json", "EFF003"),
        ("cell_boundary", "EFF003"),
    ] {
        let (ok_vm, vm_v) = run_dado(&["run", &rt_err_s, "--mode", mode]);
        assert!(
            !ok_vm && vm_v["ok"] == false && vm_v["code"] == want_code,
            "VM mode '{}' expected {}, got: {}",
            mode,
            want_code,
            vm_v
        );
        let (ok_n, nat_v, nat_err) = run_native_bin(&rt_bin, &["--mode", mode]);
        assert!(
            !nat_err.contains("DADO_RT_LEAK") && !nat_err.contains("DADO_RT_DOUBLE_FREE"),
            "leak/double-free in mode '{}':\n{}",
            mode,
            nat_err
        );
        assert!(
            !ok_n && nat_v["ok"] == false && nat_v["code"] == want_code,
            "Native mode '{}' expected {}, got: {}",
            mode,
            want_code,
            nat_v
        );
    }

    // =========================================================================
    // 3. Static diagnostic checks: EFF001, MUT001, ISO002, ISO003, EFF003, DUP001, TYP002, SYN005
    // =========================================================================
    let static_cases = [
        (
            "st_eff001.dado",
            "effect Log { emit(m: str) -> any }\ncell c { out { x: int } run { Log.emit(\"a\")\n { x: 1 } } }\n",
            "EFF001",
        ),
        (
            "st_mut001.dado",
            "effect Log { emit(m: str) -> any }\ncell c { out { x: int } run { let mut n = 0\n handle { n = 1\n Log.emit(\"a\")\n n } with { Log.emit(_m, k) => k(none) }\n { x: n } } }\n",
            "MUT001",
        ),
        (
            "st_iso002.dado",
            "effect Log { emit(m: str) -> any }\nwire w { out { x: int } Log.emit(\"a\")\n { x: 1 } }\n",
            "ISO002",
        ),
        (
            "st_iso003_fn.dado",
            "effect Log { emit(m: str) -> any }\nfn pure_bad() -> int { Log.emit(\"a\")\n 1 }\ncell c { out { x: int } run { { x: pure_bad() } } }\n",
            "ISO003",
        ),
        (
            "st_iso003_def.dado",
            "effect Config { get(k: str) -> int }\ncell c { in { x: int = Config.get(\"a\") } out { y: int } run { { y: x } } }\n",
            "ISO003",
        ),
        (
            "st_eff003_json.dado",
            "effect Log { emit(m: str) -> any }\ncell c { out { s: str } run { let r = handle { Log.emit(\"a\")\n \"ok\" } with { Log.emit(_m, k) => data.to_json(k) !? \"\" }\n { s: r } } }\n",
            "EFF003",
        ),
        (
            "st_dup001.dado",
            "effect Log { emit(m: str) -> any }\ncell c { out { x: int } run { let r = handle { Log.emit(\"a\")\n 1 } with { Log.emit(_m, k) => k(none), Log.emit(_m2, k2) => k2(none) }\n { x: r } } }\n",
            "DUP001",
        ),
        (
            "st_typ002_resume.dado",
            "effect Config { get(k: str) -> int }\ncell c { out { x: int } run { let r = handle { Config.get(\"a\") } with { Config.get(_k, resume) => resume(\"not_int\") }\n { x: r } } }\n",
            "TYP002",
        ),
        (
            "st_syn005_ext.dado",
            "effect Log { emit(m: str) -> any }\n@extern(abi: \"c\", symbol: \"foo_ext\", cap: \"host.x\")\nfn foo_ext() -> int with Log\n",
            "SYN005",
        ),
    ];
    for (fname, src, want_code) in static_cases {
        let p = root.join(fname);
        std::fs::write(&p, src).unwrap();
        let (ok, res) = run_dado(&["check", &p.to_string_lossy()]);
        assert!(!ok && res["ok"] == false, "{} should fail check: {}", fname, res);
        let diags = res["diagnostics"].as_array().expect("diagnostics array");
        assert!(
            diags.iter().any(|d| d["code"] == want_code),
            "{} expected {}, got: {}",
            fname,
            want_code,
            res
        );
    }

    // =========================================================================
    // 4. Toolchain & IDE closed loop: `dado fix` idempotency, `map`, `def`, `refs`, `inspect`, `refactor rename`
    // =========================================================================
    let ide_dir = root.join("ide_eff_proj");
    std::fs::create_dir_all(&ide_dir).unwrap();
    let ide_eff = ide_dir.join("eff.dado");
    let ide_main = ide_dir.join("main.dado");
    std::fs::write(
        &ide_eff,
        "effect Log {\n  emit(msg: str) -> any\n}\n",
    )
    .unwrap();
    std::fs::write(
        &ide_main,
        r#"use "./eff.dado" { Log }

fn say(s: str) -> int with Log {
  Log.emit(s)
  s.len
}

cell demo {
  out { n: int, logs: list<str> }
  run {
    let mut logs: list<str> = []
    let n = handle {
      say("hello")
    } with {
      Log.emit(msg, resume) => {
        logs.push(msg)
        resume(none)
      }
    }
    { n:, logs: }
  }
}
"#,
    )
    .unwrap();
    let ide_main_s = ide_main.to_string_lossy().to_string();

    // 4a. `dado fix` idempotency
    let (ok_f1, f1) = run_dado(&["fix", &ide_main_s]);
    assert!(ok_f1 && f1["ok"] == true, "dado fix #1 failed: {}", f1);
    let src_after_1 = std::fs::read_to_string(&ide_main).unwrap();
    let eff_after_1 = std::fs::read_to_string(&ide_eff).unwrap();
    let (ok_f2, f2) = run_dado(&["fix", &ide_main_s]);
    assert!(ok_f2 && f2["ok"] == true, "dado fix #2 failed: {}", f2);
    assert_eq!(std::fs::read_to_string(&ide_main).unwrap(), src_after_1, "dado fix main not idempotent");
    assert_eq!(std::fs::read_to_string(&ide_eff).unwrap(), eff_after_1, "dado fix eff not idempotent");

    // 4b. `dado map`, `def`, `refs`, `inspect`
    let (ok_m, map_v) = run_dado(&["map", &ide_main_s]);
    assert!(ok_m, "map failed: {}", map_v);
    assert!(
        map_v["effects"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v.as_str().unwrap_or("").contains("Log(emit)")),
        "map missing Log(emit): {}",
        map_v
    );

    let (ok_d1, d1) = run_dado(&["def", &ide_main_s, "Log"]);
    assert!(ok_d1 && d1["defs"][0]["kind"] == "effect", "def Log failed: {}", d1);
    let (ok_d2, d2) = run_dado(&["def", &ide_main_s, "Log.emit"]);
    assert!(ok_d2 && d2["defs"][0]["kind"] == "effect_op", "def Log.emit failed: {}", d2);

    let (ok_rf, rf_v) = run_dado(&["refs", &ide_main_s, "Log"]);
    assert!(
        ok_rf && rf_v["count"].as_u64().unwrap_or(0) >= 4,
        "refs Log expected >=4 hits (use, with, perform, handle_clause), got: {}",
        rf_v
    );

    let (ok_i1, i1) = run_dado(&["inspect", &ide_main_s, "Log"]);
    assert!(ok_i1 && i1["kind"] == "effect", "inspect Log failed: {}", i1);
    let (ok_i2, i2) = run_dado(&["inspect", &ide_main_s, "Log.emit"]);
    assert!(ok_i2 && i2["kind"] == "effect_op", "inspect Log.emit failed: {}", i2);
    let (ok_i3, i3) = run_dado(&["inspect", &ide_main_s, "say"]);
    assert!(
        ok_i3 && i3["kind"] == "fn" && i3["effects"] == serde_json::json!(["Log"]),
        "inspect say failed: {}",
        i3
    );

    // 4c. `dado refactor rename Log AuditLog --apply` + post-rename check & run
    let (ok_rn, rn_v) = run_dado(&["refactor", "rename", &ide_main_s, "Log", "AuditLog", "--apply"]);
    assert!(ok_rn && rn_v["mode"] == "apply", "rename Log->AuditLog failed: {}", rn_v);
    assert!(std::fs::read_to_string(&ide_eff).unwrap().contains("effect AuditLog"));
    let main_renamed = std::fs::read_to_string(&ide_main).unwrap();
    assert!(main_renamed.contains("with AuditLog"), "fn with not renamed: {}", main_renamed);
    assert!(main_renamed.contains("AuditLog.emit"), "effect op / handle clause not renamed: {}", main_renamed);

    let (ok_rc, rc_v) = run_dado(&["check", &ide_main_s]);
    assert!(ok_rc && rc_v["ok"] == true, "post-rename check failed: {}", rc_v);
    let (ok_rr, rr_v) = run_dado(&["run", &ide_main_s]);
    assert!(
        ok_rr && rr_v["out"]["n"] == 5 && rr_v["out"]["logs"] == serde_json::json!(["hello"]),
        "post-rename run failed: {}",
        rr_v
    );
}

#[test]
fn test_v014_audit_p0_p1_p2_all_regressions() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let cc = find_test_c_compiler();

    let compile_dbg = |src_path: &std::path::Path, stem: &str| -> std::path::PathBuf {
        let src_s = src_path.to_string_lossy().to_string();
        let (ok_chk, chk_v) = run_dado(&["check", &src_s]);
        assert!(ok_chk && chk_v["ok"] == true, "{} check failed: {}", stem, chk_v);

        let c_out = root.join(format!("{}.c", stem));
        let (ok_em, em_v) = run_dado(&["build", &src_s, "--emit-c", &c_out.to_string_lossy()]);
        assert!(ok_em && em_v["ok"] == true, "{} emit-c failed: {}", stem, em_v);

        let bin = root.join(if cfg!(windows) {
            format!("{}_dbg.exe", stem)
        } else {
            format!("{}_dbg", stem)
        });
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
        cmd.arg("-o").arg(&bin).arg(&c_out);
        #[cfg(not(windows))]
        cmd.arg("-lm");
        let out = cmd.output().expect("failed to compile debug C99 binary");
        assert!(
            out.status.success(),
            "{} C99 compile failed:\n{}",
            stem,
            String::from_utf8_lossy(&out.stderr)
        );
        bin
    };

    // =========================================================================
    // 1. [P0-1] Nested E1/E2 clause suspends outer Fiber F1; resuming inner F2
    //    continuation from outer clause MUST return EFF003 (zero UAF / leak)
    // =========================================================================
    let p01_p = root.join("reg_p01_uaf.dado");
    std::fs::write(
        &p01_p,
        r#"effect E1 { pause(k: any) -> int }
effect E2 { step() -> int }

cell p01_uaf {
  out { out: int }
  run {
    let mut x = 10
    let res = handle {
      let mut y = 20
      handle {
        E2.step() + 1
      } with {
        E2.step(r2) => {
          y = y + 1
          E1.pause(r2)
        }
      }
    } with {
      E1.pause(k2, _r1) => {
        x = x + 1
        k2(5)
      }
    }
    { out: res + x }
  }
}
"#,
    )
    .unwrap();
    let p01_bin = compile_dbg(&p01_p, "reg_p01");
    let (ok_vm, vm_v) = run_dado(&["run", &p01_p.to_string_lossy()]);
    assert!(
        !ok_vm && vm_v["ok"] == false && vm_v["code"] == "EFF003",
        "P0-1 VM expected EFF003, got: {}",
        vm_v
    );
    let (ok_n, nat_v, nat_err) = run_native_bin(&p01_bin, &[]);
    assert!(
        !nat_err.contains("DADO_RT_LEAK") && !nat_err.contains("DADO_RT_DOUBLE_FREE"),
        "P0-1 leak/double-free:\n{}",
        nat_err
    );
    assert!(
        !ok_n && nat_v["ok"] == false && nat_v["code"] == "EFF003",
        "P0-1 Native expected EFF003, got: {}",
        nat_v
    );

    // =========================================================================
    // 2. [P0-2] E0/E1/E2 3-level nesting + deep_resume(5, r0) frame relocation:
    //    clause owner_frame_idx stays exact (zero Panic, zero wrong-frame R/W)
    // =========================================================================
    let p02_p = root.join("reg_p02_reloc.dado");
    std::fs::write(
        &p02_p,
        r#"effect E0 { shift() -> int }
effect E1 { bump(d: int) -> int }
effect E2 { ping(v: int) -> int }

fn deep_resume(n: int, k: any, v: int) -> int {
  if n <= 0 {
    k(v)
  } else {
    1 + deep_resume(n: n - 1, k:, v:)
  }
}

cell p02_reloc {
  out { total: int, c0: int }
  run {
    let mut c0 = 100
    let total = handle {
      let mut c1 = 10
      let inner = handle {
        let mut c2 = 1
        let leaf = handle {
          let a = E1.bump(3)
          let b = E2.ping(a)
          c2 + b
        } with {
          E2.ping(v, r2) => {
            c2 = c2 + 2
            let extra = E1.bump(v)
            c2 = c2 + 5
            r2(extra + c2)
          }
        }
        leaf + c1
      } with {
        E1.bump(d, r1) => {
          c1 = c1 + d
          let shifted = E0.shift()
          c1 = c1 + 1
          r1(shifted + d + c1)
        }
      }
      inner + c1
    } with {
      E0.shift(r0) => {
        c0 = c0 + 10
        deep_resume(n: 5, k: r0, v: 7)
      }
    }
    { total:, c0: }
  }
}
"#,
    )
    .unwrap();
    let p02_bin = compile_dbg(&p02_p, "reg_p02");
    let (ok_vm, vm_v) = run_dado(&["run", &p02_p.to_string_lossy()]);
    assert!(ok_vm && vm_v["ok"] == true, "P0-2 VM failed: {}", vm_v);
    let (ok_n, nat_v, nat_err) = run_native_bin(&p02_bin, &[]);
    assert!(
        !nat_err.contains("DADO_RT_LEAK") && !nat_err.contains("DADO_RT_DOUBLE_FREE"),
        "P0-2 leak/double-free:\n{}",
        nat_err
    );
    assert!(ok_n && nat_v["ok"] == true, "P0-2 Native failed: {}", nat_v);
    assert_eq!(vm_v["out"], nat_v["out"], "P0-2 VM vs Native mismatch");

    // =========================================================================
    // 3. [P0-3] Closure-wrapped handle clause read-before-shadow (`let x = x + 1`)
    //    and conditional branch shadow (`if c { let x = 1 } else { x }`)
    // =========================================================================
    let p03_p = root.join("reg_p03_shadow.dado");
    std::fs::write(
        &p03_p,
        r#"effect E { ask(c: bool) -> int }

cell p03_shadow {
  out { a: int, b: int }
  run {
    let x = 40
    let make = flag => handle {
      E.ask(flag)
    } with {
      E.ask(c, r) => {
        let y = if c {
          let x = 1
          x
        } else {
          x
        }
        let x = x + 2
        r(y + x)
      }
    }
    { a: make(false), b: make(true) }
  }
}
"#,
    )
    .unwrap();
    let p03_bin = compile_dbg(&p03_p, "reg_p03");
    let (ok_vm, vm_v) = run_dado(&["run", &p03_p.to_string_lossy()]);
    assert!(ok_vm && vm_v["ok"] == true, "P0-3 VM failed: {}", vm_v);
    assert_eq!(vm_v["out"]["a"], 82, "P0-3 VM a mismatch: {}", vm_v);
    assert_eq!(vm_v["out"]["b"], 43, "P0-3 VM b mismatch: {}", vm_v);
    let (ok_n, nat_v, nat_err) = run_native_bin(&p03_bin, &[]);
    assert!(
        !nat_err.contains("DADO_RT_LEAK") && !nat_err.contains("DADO_RT_DOUBLE_FREE"),
        "P0-3 leak/double-free:\n{}",
        nat_err
    );
    assert!(ok_n && nat_v["ok"] == true, "P0-3 Native failed: {}", nat_v);
    assert_eq!(vm_v["out"], nat_v["out"], "P0-3 VM vs Native mismatch");

    // =========================================================================
    // 4. [P1-1] Soft error `?` propagation inside handle body & clauses:
    //    direct passthrough, outer `!?` catch, Around `let v = r(none); v + 1`,
    //    clause `?` abort cleanup, and plain value return `err("x")` untouched
    // =========================================================================
    let p11_p = root.join("reg_p11_try.dado");
    std::fs::write(
        &p11_p,
        r#"effect Ping { ping() -> any }

cell p11_try {
  in  { mode: str = "all_ok" }
  out { out: any }
  run {
    if mode == "body_direct" {
      let v = handle {
        let _x = err("E_BODY")?
        1
      } with {
        Ping.ping(r) => r(none)
      }
      ret { out: v + 100 }
    }
    if mode == "around_direct" {
      let v = handle {
        let _p = Ping.ping()
        let _x = err("E_AROUND")?
        1
      } with {
        Ping.ping(r) => {
          let w = r(none)
          w + 10
        }
      }
      ret { out: v }
    }
    if mode == "clause_direct" {
      let v = handle {
        let _p = Ping.ping()
        1
      } with {
        Ping.ping(_r) => {
          let _x = err("E_CLAUSE")?
          2
        }
      }
      ret { out: v }
    }
    let caught_body = (handle {
      let _x = err("E_CATCH")?
      1
    } with {
      Ping.ping(r) => r(none)
    }) !? 77
    let caught_around = (handle {
      let _p = Ping.ping()
      let _x = err("E_AROUND_C")?
      1
    } with {
      Ping.ping(r) => {
        let w = r(none)
        w + 1
      }
    }) !? 88
    let caught_clause = (handle {
      let _p = Ping.ping()
      1
    } with {
      Ping.ping(_r) => {
        let _x = err("E_CLAUSE_C")?
        2
      }
    }) !? 99
    let plain_around_res = handle {
      let _p = Ping.ping()
      if false { ok("ok") } else { err("E_PLAIN") }
    } with {
      Ping.ping(r) => {
        let w = r(none)
        match w {
          err(e) => ok(f"plain:{e.code}"),
          _ => ok("unexpected")
        }
      }
    }
    let plain_val = match plain_around_res {
      ok(s) => s,
      err(e) => f"err:{e.code}"
    }
    let plain_direct_res = handle {
      err("E_PLAIN2")
    } with {
      Ping.ping(r) => r(none)
    }
    let plain_direct = match plain_direct_res {
      err(e) => f"direct:{e.code}",
      _ => "unexpected"
    }
    {
      out: {
        caught_body:,
        caught_around:,
        caught_clause:,
        plain_val:,
        plain_direct:
      }
    }
  }
}
"#,
    )
    .unwrap();
    let p11_bin = compile_dbg(&p11_p, "reg_p11");
    let p11_s = p11_p.to_string_lossy().to_string();

    let (ok_vm, vm_v) = run_dado(&["run", &p11_s, "--mode", "all_ok"]);
    assert!(ok_vm && vm_v["ok"] == true, "P1-1 all_ok VM failed: {}", vm_v);
    assert_eq!(vm_v["out"]["out"]["caught_body"], 77);
    assert_eq!(vm_v["out"]["out"]["caught_around"], 88);
    assert_eq!(vm_v["out"]["out"]["caught_clause"], 99);
    assert_eq!(vm_v["out"]["out"]["plain_val"], "plain:E_PLAIN");
    assert_eq!(vm_v["out"]["out"]["plain_direct"], "direct:E_PLAIN2");
    let (ok_n, nat_v, nat_err) = run_native_bin(&p11_bin, &["--mode", "all_ok"]);
    assert!(
        !nat_err.contains("DADO_RT_LEAK") && !nat_err.contains("DADO_RT_DOUBLE_FREE"),
        "P1-1 all_ok leak/double-free:\n{}",
        nat_err
    );
    assert!(ok_n && nat_v["ok"] == true, "P1-1 all_ok Native failed: {}", nat_v);
    assert_eq!(vm_v["out"], nat_v["out"], "P1-1 all_ok VM vs Native mismatch");

    for (mode, want_code) in [
        ("body_direct", "E_BODY"),
        ("around_direct", "E_AROUND"),
        ("clause_direct", "E_CLAUSE"),
    ] {
        let (ok_vm, vm_v) = run_dado(&["run", &p11_s, "--mode", mode]);
        assert!(
            !ok_vm && vm_v["ok"] == false && vm_v["code"] == want_code,
            "P1-1 VM mode '{}' expected {}, got: {}",
            mode,
            want_code,
            vm_v
        );
        let (ok_n, nat_v, nat_err) = run_native_bin(&p11_bin, &["--mode", mode]);
        assert!(
            !nat_err.contains("DADO_RT_LEAK") && !nat_err.contains("DADO_RT_DOUBLE_FREE"),
            "P1-1 mode '{}' leak/double-free:\n{}",
            mode,
            nat_err
        );
        assert!(
            !ok_n && nat_v["ok"] == false && nat_v["code"] == want_code,
            "P1-1 Native mode '{}' expected {}, got: {}",
            mode,
            want_code,
            nat_v
        );
    }

    // =========================================================================
    // 5. [P1-2] `wire` handle calling child `cell` that performs effect MUST
    //    fail EFF003 (cannot penetrate cell/wire isolation boundary)
    // =========================================================================
    let p12_p = root.join("reg_p12_iso.dado");
    std::fs::write(
        &p12_p,
        r#"effect Log { emit(m: str) -> int }

cell leaf {
  cap Log
  out { v: int }
  run {
    let n = Log.emit("from_cell")
    { v: n }
  }
}

wire main_wire {
  out { v: int }
  run {
    let r = handle {
      let c = leaf()?
      c.v
    } with {
      Log.emit(_m, r) => r(42)
    }
    { v: r }
  }
}
"#,
    )
    .unwrap();
    let p12_bin = compile_dbg(&p12_p, "reg_p12");
    let (ok_vm, vm_v) = run_dado(&["run", &p12_p.to_string_lossy()]);
    assert!(
        !ok_vm && vm_v["ok"] == false && vm_v["code"] == "EFF003",
        "P1-2 VM expected EFF003, got: {}",
        vm_v
    );
    let (ok_n, nat_v, nat_err) = run_native_bin(&p12_bin, &[]);
    assert!(
        !nat_err.contains("DADO_RT_LEAK") && !nat_err.contains("DADO_RT_DOUBLE_FREE"),
        "P1-2 leak/double-free:\n{}",
        nat_err
    );
    assert!(
        !ok_n && nat_v["ok"] == false && nat_v["code"] == "EFF003",
        "P1-2 Native expected EFF003, got: {}",
        nat_v
    );

    // =========================================================================
    // 6. [P1-3] `s = s + r(tag)` inside handle clause evaluates strictly
    //    left-to-right (outputs "A2", never "B2")
    // =========================================================================
    let p13_p = root.join("reg_p13_eval_order.dado");
    std::fs::write(
        &p13_p,
        r#"effect E { emit(tag: str) -> str }

cell p13_order {
  out { out: str }
  run {
    let mut s = "A"
    let _res = handle {
      let _x = E.emit("1")
      E.emit("2")
    } with {
      E.emit(tag, r) => {
        if tag == "1" {
          s = s + r("x")
          s
        } else {
          s = "B"
          r("2")
        }
      }
    }
    { out: s }
  }
}
"#,
    )
    .unwrap();
    let p13_bin = compile_dbg(&p13_p, "reg_p13");
    let (ok_vm, vm_v) = run_dado(&["run", &p13_p.to_string_lossy()]);
    assert!(ok_vm && vm_v["ok"] == true, "P1-3 VM failed: {}", vm_v);
    assert_eq!(vm_v["out"]["out"], "A2", "P1-3 VM expected A2: {}", vm_v);
    let (ok_n, nat_v, nat_err) = run_native_bin(&p13_bin, &[]);
    assert!(
        !nat_err.contains("DADO_RT_LEAK") && !nat_err.contains("DADO_RT_DOUBLE_FREE"),
        "P1-3 leak/double-free:\n{}",
        nat_err
    );
    assert!(ok_n && nat_v["ok"] == true, "P1-3 Native failed: {}", nat_v);
    assert_eq!(nat_v["out"]["out"], "A2", "P1-3 Native expected A2: {}", nat_v);

    // =========================================================================
    // 7. [P2-1] Nested Fiber forwarding deep-stack resume triggers VM004
    //    in both VM and Native (zero leaks / double-free)
    // =========================================================================
    let p21_p = root.join("reg_p21_depth.dado");
    std::fs::write(
        &p21_p,
        r#"effect Outer { ping() -> int }
effect Inner { noop() -> int }

fn dive(n: int) -> int with Outer {
  if n <= 0 {
    Outer.ping()
  } else {
    1 + dive(n - 1)
  }
}

fn deep_resume(n: int, k: any) -> int {
  if n <= 0 {
    k(1)
  } else {
    1 + deep_resume(n: n - 1, k:)
  }
}

cell p21_depth {
  out { out: int }
  run {
    let r = handle {
      handle {
        dive(60)
      } with {
        Inner.noop(k) => k(0)
      }
    } with {
      Outer.ping(k) => deep_resume(n: 60, k:)
    }
    { out: r }
  }
}
"#,
    )
    .unwrap();
    let p21_bin = compile_dbg(&p21_p, "reg_p21");
    let (ok_vm, vm_v) = run_dado(&["run", &p21_p.to_string_lossy()]);
    assert!(
        !ok_vm && vm_v["ok"] == false && vm_v["code"] == "VM004",
        "P2-1 VM expected VM004, got: {}",
        vm_v
    );
    let (ok_n, nat_v, nat_err) = run_native_bin(&p21_bin, &[]);
    assert!(
        !nat_err.contains("DADO_RT_LEAK") && !nat_err.contains("DADO_RT_DOUBLE_FREE"),
        "P2-1 leak/double-free:\n{}",
        nat_err
    );
    assert!(
        !ok_n && nat_v["ok"] == false && nat_v["code"] == "VM004",
        "P2-1 Native expected VM004, got: {}",
        nat_v
    );

    // =========================================================================
    // 8. [P2-2] Duplicate handle clause parameter names emit static DUP001
    //    (both duplicate op params `E.op(x, x, r)` and param == resume `E.op(x, x)`)
    // =========================================================================
    for (fname, src) in [
        (
            "reg_p22_dup_params.dado",
            "effect E { op(a: int, b: int) -> int }\ncell c { out { v: int } run { let r = handle { E.op(a: 1, b: 2) } with { E.op(x, x, r) => r(x) }\n { v: r } } }\n",
        ),
        (
            "reg_p22_dup_resume.dado",
            "effect E { op(a: int) -> int }\ncell c { out { v: int } run { let r = handle { E.op(1) } with { E.op(x, x) => x(1) }\n { v: r } } }\n",
        ),
    ] {
        let p = root.join(fname);
        std::fs::write(&p, src).unwrap();
        let (ok, res) = run_dado(&["check", &p.to_string_lossy()]);
        assert!(!ok && res["ok"] == false, "{} should fail DUP001: {}", fname, res);
        let diags = res["diagnostics"].as_array().expect("diagnostics array");
        assert!(
            diags.iter().any(|d| d["code"] == "DUP001"),
            "{} expected DUP001, got: {}",
            fname,
            res
        );
    }
}

#[test]
fn test_v014_official_lens_package_check_unit_and_native() {
    let tmp = tempfile::tempdir().unwrap();
    let ws = workspace_root();
    let lens_mod = ws.join("packages/lens/mod.dado").to_string_lossy().to_string();
    let scanner_mod = ws.join("packages/lens/scanner.dado").to_string_lossy().to_string();

    // 1. Strict `dado check` on `packages/lens/mod.dado` (0 diagnostics, 0 repairs)
    let (ok_chk, chk_v) = run_dado(&["check", &lens_mod]);
    assert!(ok_chk && chk_v["ok"] == true, "packages/lens/mod.dado check failed: {}", chk_v);
    assert_eq!(chk_v["diagnostics"].as_array().unwrap().len(), 0, "lens diags: {}", chk_v);
    assert_eq!(chk_v["repairs"].as_array().unwrap().len(), 0, "lens repairs: {}", chk_v);

    // 2. Pure-fn unit tests on `packages/lens/scanner.dado`
    // 2a. `scan_line_braces`: Rust lifetimes ('a / '_ / 'static), char literals ('{', '\''), strings, comments
    let brace_cases = tmp.path().join("brace_cases.json");
    std::fs::write(
        &brace_cases,
        serde_json::to_string(&serde_json::json!([
            {
                "name": "rust_lifetime_not_char",
                "args": ["fn foo<'a>(s: &'a str, st: &mut VmState<'_>) {", false],
                "expect": {"delta": 1, "opens": 1, "closes": 0, "in_block_comment": false}
            },
            {
                "name": "char_brace_and_escape",
                "args": ["if ch == '{' || ch == '\\'' { /* { */ }", false],
                "expect": {"delta": 0, "opens": 1, "closes": 1, "in_block_comment": false}
            },
            {
                "name": "string_braces_and_open_block_comment",
                "args": ["let s = \"{{{\"; /* unclosed {", false],
                "expect": {"delta": 0, "opens": 0, "closes": 0, "in_block_comment": true}
            },
            {
                "name": "close_block_comment_then_brace",
                "args": ["still comment } */ }", true],
                "expect": {"delta": -1, "opens": 0, "closes": 1, "in_block_comment": false}
            }
        ]))
        .unwrap(),
    )
    .unwrap();
    let (ok_br, br_v) = run_dado(&[
        "test",
        &scanner_mod,
        "--fn",
        "scan_line_braces",
        "--cases",
        &brace_cases.to_string_lossy(),
    ]);
    assert!(ok_br && br_v["failed"] == 0 && br_v["passed"] == 4, "scan_line_braces failed: {}", br_v);

    // 2b. `scan_outline` across .dado, .rs, .c
    let dado_sample = "// ===\n// Core API\n// ===\ntype Box<T> = { v: T }\neffect Log {\n  emit(m: str) -> any\n}\n@extern(abi: \"c\", symbol: \"c_ping\", cap: \"host.p\")\nfn ping() -> int\nfn helper(x: int) -> int {\n  x + 1\n}\ncell run_it {\n  out { v: int }\n  run {\n    { v: 1 }\n  }\n}\n";
    let (ok_od, od_v) = run_dado(&[
        "test",
        &scanner_mod,
        "--fn",
        "scan_outline",
        "--args",
        &serde_json::to_string(&serde_json::json!([dado_sample, "dado", "", ""])).unwrap(),
    ]);
    assert!(ok_od && od_v["ok"] == true, "dado outline test failed: {}", od_v);
    let od_syms = od_v["out"].as_array().unwrap();
    assert!(od_syms.iter().any(|s| s["kind"] == "section" && s["name"] == "Core API"), "missing section: {:?}", od_syms);
    assert!(od_syms.iter().any(|s| s["kind"] == "type" && s["name"] == "Box"), "missing type Box: {:?}", od_syms);
    assert!(od_syms.iter().any(|s| s["kind"] == "effect" && s["name"] == "Log" && s["start_line"] == 5 && s["end_line"] == 7), "missing effect Log: {:?}", od_syms);
    assert!(od_syms.iter().any(|s| s["kind"] == "extern_fn" && s["name"] == "ping" && s["start_line"] == 8 && s["end_line"] == 9), "missing extern_fn ping: {:?}", od_syms);
    assert!(od_syms.iter().any(|s| s["kind"] == "fn" && s["name"] == "helper" && s["start_line"] == 10 && s["end_line"] == 12), "missing fn helper: {:?}", od_syms);
    assert!(od_syms.iter().any(|s| s["kind"] == "cell" && s["name"] == "run_it" && s["start_line"] == 13 && s["end_line"] == 18), "missing cell run_it: {:?}", od_syms);

    let rust_sample = "struct Unit;\ntrait T {\n    fn decl_only(&self) -> i32;\n}\nimpl T for Unit {\n    #[inline]\n    fn decl_only(&self) -> i32 {\n        let _s = r#\"fn fake_inside_raw() {}\"#;\n        42\n    }\n}\nmacro_rules! mk {\n    () => { 1 };\n}\n";
    let (ok_or, or_v) = run_dado(&[
        "test",
        &scanner_mod,
        "--fn",
        "scan_outline",
        "--args",
        &serde_json::to_string(&serde_json::json!([rust_sample, "rust", "", ""])).unwrap(),
    ]);
    assert!(ok_or && or_v["ok"] == true, "rust outline test failed: {}", or_v);
    let or_syms = or_v["out"].as_array().unwrap();
    assert!(or_syms.iter().any(|s| s["kind"] == "struct" && s["name"] == "Unit" && s["end_line"] == 1), "missing Unit: {:?}", or_syms);
    assert!(or_syms.iter().any(|s| s["kind"] == "fn" && s["name"] == "decl_only" && s["start_line"] == 6 && s["end_line"] == 10), "missing impl fn decl_only: {:?}", or_syms);
    assert!(!or_syms.iter().any(|s| s["name"] == "fake_inside_raw"), "raw string leaked fn: {:?}", or_syms);
    assert!(or_syms.iter().any(|s| s["kind"] == "macro" && s["name"] == "mk" && s["start_line"] == 12 && s["end_line"] == 14), "missing macro mk: {:?}", or_syms);

    let c_sample = "/* ===\n * SECTION 1: Demo\n * === */\ntypedef struct Node {\n    int v;\n} Node;\nstatic int fwd_only(int x);\nstatic inline int real_fn(int x) {\n    return x + 1;\n}\n";
    let (ok_oc, oc_v) = run_dado(&[
        "test",
        &scanner_mod,
        "--fn",
        "scan_outline",
        "--args",
        &serde_json::to_string(&serde_json::json!([c_sample, "c", "", ""])).unwrap(),
    ]);
    assert!(ok_oc && oc_v["ok"] == true, "c outline test failed: {}", oc_v);
    let oc_syms = oc_v["out"].as_array().unwrap();
    assert!(oc_syms.iter().any(|s| s["kind"] == "section" && s["name"] == "SECTION 1: Demo"), "missing C section: {:?}", oc_syms);
    assert!(oc_syms.iter().any(|s| s["kind"] == "struct" && s["name"] == "Node" && s["start_line"] == 4 && s["end_line"] == 6), "missing C struct Node: {:?}", oc_syms);
    assert!(!oc_syms.iter().any(|s| s["name"] == "fwd_only"), "forward decl should be skipped: {:?}", oc_syms);
    assert!(oc_syms.iter().any(|s| s["kind"] == "fn" && s["name"] == "real_fn" && s["start_line"] == 8 && s["end_line"] == 10), "missing C fn real_fn: {:?}", oc_syms);

    // 2c. `find_refs`: strict word-boundary match
    let ref_src = "let foo_bar = 1\nlet x = foo(foo_bar)\nlet bar_foo = 2\n";
    let (ok_rf, rf_v) = run_dado(&[
        "test",
        &scanner_mod,
        "--fn",
        "find_refs",
        "--args",
        &serde_json::to_string(&serde_json::json!([ref_src, "foo", 10])).unwrap(),
        "--expect",
        &serde_json::to_string(&serde_json::json!([{"line": 2, "text": "let x = foo(foo_bar)"}])).unwrap(),
    ]);
    assert!(ok_rf && rf_v["passed"] == 1 && rf_v["failed"] == 0, "find_refs failed: {}", rf_v);

    // 2d. `replace_symbol`: rejects unbalanced braces & unclosed block comments
    let (ok_bad, bad_v) = run_dado(&[
        "test",
        &scanner_mod,
        "--fn",
        "replace_symbol",
        "--args",
        &serde_json::to_string(&serde_json::json!([dado_sample, "dado", "helper", 1, "fn helper(x: int) -> int {\n  x + 2"])).unwrap(),
    ]);
    assert!(ok_bad && bad_v["out"]["ok"] == false, "expected bad braces rejected: {}", bad_v);

    // 3. Compile native `dado-lens` and test on real repo files + temp replace roundtrip
    let nat_bin = tmp.path().join(if cfg!(windows) {
        "dado_lens_test.exe"
    } else {
        "dado_lens_test"
    });
    let (bn_ok, bn_v) = run_dado(&["build", &lens_mod, "--native", "-o", &nat_bin.to_string_lossy()]);
    assert!(bn_ok && bn_v["ok"] == true, "lens native build failed: {}", bn_v);

    let rt_h = ws.join("crates/dado-cli/src/runtime_c/dado_rt.h").to_string_lossy().to_string();
    let (ok_sec, sec_v, _) = run_native_bin(&nat_bin, &["--op", "outline", "--file", &rt_h, "--kind", "section"]);
    assert!(ok_sec && sec_v["out"]["ok"] == true, "native outline dado_rt.h failed: {}", sec_v);
    assert!(sec_v["out"]["count"].as_u64().unwrap() >= 10, "expected >=10 sections in dado_rt.h: {}", sec_v);

    let vm_rs = ws.join("crates/dado-lang/src/vm.rs").to_string_lossy().to_string();
    let (ok_sl, sl_v, _) = run_native_bin(&nat_bin, &["--op", "slice", "--file", &vm_rs, "--symbol", "exec_call_unit"]);
    assert!(ok_sl && sl_v["out"]["ok"] == true, "native slice vm.rs failed: {}", sl_v);
    let sliced_code = sl_v["out"]["slice"].as_str().unwrap();
    assert!(sliced_code.contains("fn exec_call_unit(") && sliced_code.trim_end().ends_with('}'), "unexpected slice: {}", sliced_code);

    // Temp file replace dry-run + apply
    let edit_p = tmp.path().join("edit_me.dado");
    std::fs::write(&edit_p, "fn a() -> int {\r\n  1\r\n}\r\nfn b() -> int {\r\n  2\r\n}\r\n").unwrap();
    let edit_s = edit_p.to_string_lossy().to_string();
    let (ok_dry, dry_v, _) = run_native_bin(
        &nat_bin,
        &["--op", "replace", "--file", &edit_s, "--symbol", "a", "--replacement", "fn a() -> int {\n  99\n}"],
    );
    assert!(ok_dry && dry_v["out"]["ok"] == true && dry_v["out"]["applied"] == false, "dry-run failed: {}", dry_v);
    assert!(std::fs::read_to_string(&edit_p).unwrap().contains("  1\r\n"), "dry-run should not write disk");

    let (ok_app, app_v, _) = run_native_bin(
        &nat_bin,
        &["--op", "replace", "--file", &edit_s, "--symbol", "a", "--replacement", "fn a() -> int {\n  99\n}", "--apply", "true"],
    );
    assert!(ok_app && app_v["out"]["ok"] == true && app_v["out"]["applied"] == true, "apply failed: {}", app_v);
    let updated = std::fs::read_to_string(&edit_p).unwrap();
    assert!(updated.contains("  99\r\n") && updated.contains("fn b()"), "apply content/CRLF mismatch: {:?}", updated);
}
