#![allow(dead_code)]

pub use serde_json::Value;
pub use std::path::{Path, PathBuf};
pub use std::process::Command;

pub fn dado_bin() -> String {
    env!("CARGO_BIN_EXE_dado").to_string()
}

pub fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

pub fn run_dado(args: &[&str]) -> (bool, Value) {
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

pub fn run_dado_in(dir: &std::path::Path, args: &[&str]) -> (bool, Value) {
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

pub fn load_program_via_ast(path: &std::path::Path) -> dado_lang::loader::Program {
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

pub fn run_native_bin(bin: &std::path::Path, args: &[&str]) -> (bool, Value, String) {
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

pub fn find_test_c_compiler() -> String {
    for cc in ["clang", "gcc", "cc"] {
        if let Ok(out) = Command::new(cc).arg("--version").output() {
            if out.status.success() {
                return cc.to_string();
            }
        }
    }
    panic!("no C99 compiler (clang/gcc/cc) found on PATH for Leap 2 native AOT tests");
}

pub fn run_dado_env(args: &[&str], envs: &[(&str, &str)]) -> (bool, Value) {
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

pub fn read_amalgamated_dado_rt_h(ws: &Path) -> String {
    let parts_dir = ws.join("crates/dado-cli/src/runtime_c/parts");
    let mut part_entries: Vec<(String, PathBuf)> = std::fs::read_dir(&parts_dir)
        .unwrap_or_else(|e| panic!("failed to read {}: {}", parts_dir.display(), e))
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let path = entry.path();
            if !path.is_file() {
                return None;
            }
            let name = entry.file_name().into_string().ok()?;
            if !name.ends_with(".h") {
                return None;
            }
            Some((name, path))
        })
        .collect();
    part_entries.sort_by(|a, b| a.0.cmp(&b.0));
    assert!(
        !part_entries.is_empty(),
        "no *.h parts found in {}",
        parts_dir.display()
    );
    let mut amalgamated = String::with_capacity(512 * 1024);
    for (_, path) in &part_entries {
        let text = std::fs::read_to_string(path)
            .unwrap_or_else(|e| panic!("failed to read {}: {}", path.display(), e));
        amalgamated.push_str(&text);
    }
    amalgamated
}
