mod common;
use common::*;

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
    assert_eq!(bld["modules"], 14);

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
    assert_eq!(s1_res["out"]["module_count"], 14);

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
    assert_eq!(s2_res["out"]["module_count"], 14);

    let b1 = std::fs::read(&stage1_ast).unwrap();
    let b2 = std::fs::read(&stage2_ast).unwrap();
    assert!(b1.len() > 500_000, "full 14-module AST should be substantial");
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
    assert_eq!(boot_v["modules"], 14);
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
        assert_eq!(mods.len(), 14);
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
    for cell_file in ["io.dado", "lexer.dado", "parser.dado", "checker_types.dado", "checker_expr.dado", "checker.dado", "formatter.dado", "index.dado", "query.dado", "refactor.dado", "codegen_types.dado", "codegen_expr.dado", "codegen_c.dado"] {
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
    let rt_h = read_amalgamated_dado_rt_h(&ws);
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
