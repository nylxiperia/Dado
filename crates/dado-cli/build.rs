use dado_lang::ast::{Module, encode_bootstrap_bin};
use flate2::read::GzDecoder;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Deserialize)]
struct BootstrapAst {
    entry: String,
    modules: BTreeMap<String, Module>,
}

fn hash_bytes_hex(target: &str, cc_id: &str, data: &[u8]) -> String {
    // Dual 64-bit FNV-1a + length fingerprint (zero external build deps)
    let mut h1: u64 = 0xcbf29ce484222325;
    let mut h2: u64 = 0x84222325cbf29ce4;
    for b in target
        .as_bytes()
        .iter()
        .chain(b"\0")
        .chain(cc_id.as_bytes())
        .chain(b"\0")
        .chain(data)
    {
        h1 ^= *b as u64;
        h1 = h1.wrapping_mul(0x100000001b3);
        h2 = h2.rotate_left(7) ^ (*b as u64);
        h2 = h2.wrapping_mul(0x9e3779b97f4a7c15);
    }
    format!("{:016x}{:016x}-{:x}", h1, h2, data.len())
}

fn cmd_output_text(bin: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(bin).args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let mut s = String::from_utf8_lossy(&out.stdout).into_owned();
    s.push_str(&String::from_utf8_lossy(&out.stderr));
    Some(s)
}

const FIXED_CC_FLAGS: &[&str] = &[
    "-std=c99",
    "-O2",
    "-Wall",
    "-Wextra",
    "-Wno-unused-function",
    "-Wno-unused-parameter",
];

fn arch_matches(machine: &str, target_arch: &str) -> bool {
    let m = machine.to_lowercase();
    match target_arch {
        "x86_64" => m.contains("x86_64") || m.contains("amd64") || m.contains("x64"),
        "aarch64" => m.contains("aarch64") || m.contains("arm64"),
        "x86" => {
            m.contains("i686")
                || m.contains("i586")
                || m.contains("i486")
                || m.contains("i386")
                || (m.contains("x86") && !m.contains("x86_64"))
        }
        _ => true,
    }
}

struct SelectedToolchain {
    cc: String,
    cc_id: String,
    machine: String,
    extra_cc_args: Vec<String>,
    archiver: String,
    is_msvc_lib: bool,
}

fn is_msvc_lib_name(bin: &str) -> bool {
    let lower = bin.to_lowercase();
    let stem = Path::new(&lower)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(&lower);
    stem == "lib" || stem == "llvm-lib" || stem.ends_with("-lib")
}

fn probe_clang_ms_runtime_dll(cc: &str, target_arg: Option<&str>) -> bool {
    let mut cmd = Command::new(cc);
    if let Some(t) = target_arg {
        cmd.arg(t);
    }
    cmd.args(["-fms-runtime-lib=dll", "-dM", "-E", "-x", "c", "-"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn detect_msvc_toolchain(target: &str, target_arch: &str) -> Option<SelectedToolchain> {
    let mut clang_cands: Vec<String> = Vec::new();
    if let Ok(env_cc) = std::env::var("CC") {
        let trimmed = env_cc.trim();
        if !trimmed.is_empty() {
            clang_cands.push(trimmed.to_string());
        }
    }
    if !clang_cands.iter().any(|x| x == "clang") {
        clang_cands.push("clang".into());
    }
    if let Ok(pf) = std::env::var("ProgramFiles") {
        let p = PathBuf::from(pf).join("LLVM").join("bin").join("clang.exe");
        if p.is_file() {
            let ps = p.to_string_lossy().into_owned();
            if !clang_cands.iter().any(|x| x == &ps) {
                clang_cands.push(ps);
            }
        }
    }
    for cand in clang_cands {
        let Some(ver) = cmd_output_text(&cand, &["--version"]) else {
            continue;
        };
        let machine = cmd_output_text(&cand, &["-dumpmachine"]).unwrap_or_default();
        let combined = format!("{}\n{}", ver, machine).to_lowercase();
        if !combined.contains("clang") {
            continue;
        }
        // Reject GNU/MinGW-only clang when targeting MSVC unless it targets MSVC
        if (combined.contains("windows-gnu") || combined.contains("mingw"))
            && !combined.contains("msvc")
        {
            continue;
        }
        if !machine.trim().is_empty() && !arch_matches(&machine, target_arch) {
            continue;
        }

        // Find compatible static archiver (respect AR env first, then sibling/PATH llvm-lib, lib.exe, llvm-ar)
        let sibling_dir = Path::new(&cand).parent().map(Path::to_path_buf);
        let mut lib_cands: Vec<(String, bool)> = Vec::new();
        if let Ok(env_ar) = std::env::var("AR") {
            let trimmed = env_ar.trim();
            if !trimmed.is_empty() {
                lib_cands.push((trimmed.to_string(), is_msvc_lib_name(trimmed)));
            }
        }
        let mut push_lib = |bin: String, is_lib: bool| {
            if !lib_cands.iter().any(|(b, _)| b == &bin) {
                lib_cands.push((bin, is_lib));
            }
        };
        if let Some(ref dir) = sibling_dir {
            let p_lib = dir.join("llvm-lib.exe");
            if p_lib.is_file() {
                push_lib(p_lib.to_string_lossy().into_owned(), true);
            }
            let p_ar = dir.join("llvm-ar.exe");
            if p_ar.is_file() {
                push_lib(p_ar.to_string_lossy().into_owned(), false);
            }
        }
        push_lib("llvm-lib".into(), true);
        push_lib("lib.exe".into(), true);
        push_lib("llvm-ar".into(), false);

        for (archiver, is_msvc_lib) in lib_cands {
            let ok = Command::new(&archiver)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok();
            if ok {
                let mut extra = Vec::new();
                let target_arg = if !target.is_empty() {
                    let arg = format!("--target={}", target);
                    extra.push(arg.clone());
                    Some(arg)
                } else {
                    None
                };
                if probe_clang_ms_runtime_dll(&cand, target_arg.as_deref()) {
                    extra.push("-fms-runtime-lib=dll".into());
                } else {
                    extra.push("-D_MT".into());
                    extra.push("-D_DLL".into());
                }
                let cc_id = ver.lines().next().unwrap_or("clang-msvc").trim().to_string();
                return Some(SelectedToolchain {
                    cc: cand,
                    cc_id,
                    machine: machine.trim().to_string(),
                    extra_cc_args: extra,
                    archiver,
                    is_msvc_lib,
                });
            }
        }
    }
    None
}

fn detect_gnu_or_unix_toolchain(
    target_os: &str,
    target_env: &str,
    target_arch: &str,
) -> Option<SelectedToolchain> {
    let mut cands: Vec<String> = Vec::new();
    if let Ok(env_cc) = std::env::var("CC") {
        let trimmed = env_cc.trim();
        if !trimmed.is_empty() {
            cands.push(trimmed.to_string());
        }
    }
    for c in ["clang", "gcc", "cc"] {
        if !cands.iter().any(|x| x == c) {
            cands.push(c.to_string());
        }
    }

    let mut chosen_cc: Option<(String, String, String)> = None;
    for cand in cands {
        let Some(ver) = cmd_output_text(&cand, &["--version"]) else {
            continue;
        };
        let machine = cmd_output_text(&cand, &["-dumpmachine"]).unwrap_or_default();
        let combined = format!("{}\n{}", ver, machine).to_lowercase();
        if target_os == "windows" && (target_env == "gnu" || target_env == "gnullvm") {
            // Never mix MSVC-targeted clang with Windows GNU/gnullvm Rust ABI!
            if combined.contains("msvc") && !combined.contains("gnu") && !combined.contains("mingw")
            {
                continue;
            }
        }
        if !machine.trim().is_empty() && !arch_matches(&machine, target_arch) {
            continue;
        }
        let cc_id = ver.lines().next().unwrap_or(&cand).trim().to_string();
        chosen_cc = Some((cand, cc_id, machine.trim().to_string()));
        break;
    }
    let (cc, cc_id, machine) = chosen_cc?;

    let mut ar_cands: Vec<String> = Vec::new();
    if let Ok(env_ar) = std::env::var("AR") {
        let trimmed = env_ar.trim();
        if !trimmed.is_empty() {
            ar_cands.push(trimmed.to_string());
        }
    }
    for a in ["llvm-ar", "ar"] {
        if !ar_cands.iter().any(|x| x == a) {
            ar_cands.push(a.to_string());
        }
    }
    let archiver = ar_cands.into_iter().find(|ar| {
        Command::new(ar)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok()
    })?;

    let mut extra = Vec::new();
    if target_os != "windows" {
        extra.push("-fPIC".into());
    }
    Some(SelectedToolchain {
        cc,
        cc_id,
        machine,
        extra_cc_args: extra,
        archiver,
        is_msvc_lib: false,
    })
}

fn amalgamate_dado_rt_h(manifest_dir: &Path, out_dir: &Path) -> Vec<u8> {
    let parts_dir = manifest_dir.join("src/runtime_c/parts");
    println!("cargo:rerun-if-changed={}", parts_dir.display());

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

    let mut amalgamated = Vec::with_capacity(512 * 1024);
    for (_, path) in &part_entries {
        println!("cargo:rerun-if-changed={}", path.display());
        let bytes = std::fs::read(path)
            .unwrap_or_else(|e| panic!("failed to read {}: {}", path.display(), e));
        amalgamated.extend_from_slice(&bytes);
    }

    std::str::from_utf8(&amalgamated)
        .unwrap_or_else(|e| panic!("amalgamated dado_rt header is not valid UTF-8: {}", e));

    let amalgamated_path = out_dir.join("dado_rt_amalgamated.h");
    let unchanged = std::fs::read(&amalgamated_path)
        .map(|existing| existing == amalgamated)
        .unwrap_or(false);
    if !unchanged {
        std::fs::write(&amalgamated_path, &amalgamated).unwrap_or_else(|e| {
            panic!("failed to write {}: {}", amalgamated_path.display(), e)
        });
    }

    amalgamated
}

fn try_build_native_selfhost(
    manifest_dir: &Path,
    out_dir: &Path,
    rt_h: &[u8],
) -> Result<(), String> {
    if std::env::var("DADO_DISABLE_NATIVE_SELFHOST").ok().as_deref() == Some("1") {
        return Ok(());
    }

    let c_gz_path = manifest_dir.join("../../selfhost/bootstrap.c.gz");
    if !c_gz_path.is_file() {
        // Bootstrap C snapshot not yet generated; silently use Rust VM.
        return Ok(());
    }

    let host = std::env::var("HOST").unwrap_or_default();
    let target = std::env::var("TARGET").unwrap_or_default();
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let target_arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let target_features = std::env::var("CARGO_CFG_TARGET_FEATURE").unwrap_or_default();

    if !host.is_empty() && !target.is_empty() && host != target {
        return Err(format!("cross-compilation host={} target={}", host, target));
    }

    let is_msvc = target_os == "windows" && target_env == "msvc";
    if is_msvc && target_features.split(',').any(|f| f == "crt-static") {
        return Err("MSVC +crt-static build skips embedded C99 static library".into());
    }

    let tc = if is_msvc {
        detect_msvc_toolchain(&target, &target_arch)
            .ok_or_else(|| "no compatible MSVC clang + llvm-lib/lib.exe/llvm-ar found".to_string())?
    } else {
        detect_gnu_or_unix_toolchain(&target_os, &target_env, &target_arch)
            .ok_or_else(|| "no compatible C99 compiler + ar/llvm-ar found".to_string())?
    };

    let raw_c_gz = std::fs::read(&c_gz_path)
        .map_err(|e| format!("failed to read {}: {}", c_gz_path.display(), e))?;
    let mut dec = GzDecoder::new(raw_c_gz.as_slice());
    let mut c_src = Vec::new();
    dec.read_to_end(&mut c_src)
        .map_err(|e| format!("failed to gunzip {}: {}", c_gz_path.display(), e))?;

    let mut embed_c = Vec::with_capacity(rt_h.len() + c_src.len() + 64);
    embed_c.extend_from_slice(b"#define DADO_EMBED_SELFHOST 1\n");
    embed_c.extend_from_slice(rt_h);
    embed_c.push(b'\n');
    embed_c.extend_from_slice(&c_src);

    let lib_path = if is_msvc {
        out_dir.join("dado_selfhost.lib")
    } else {
        out_dir.join("libdado_selfhost.a")
    };
    let obj_path = if is_msvc {
        out_dir.join("selfhost_embed.obj")
    } else {
        out_dir.join("selfhost_embed.o")
    };
    let c_out_path = out_dir.join("selfhost_embed.c");
    let hash_path = out_dir.join("selfhost_embed.hash");

    let cache_key = format!(
        "cc={}\0id={}\0machine={}\0extra={}\0fixed={}\0ar={}\0msvc_lib={}",
        tc.cc,
        tc.cc_id,
        tc.machine,
        tc.extra_cc_args.join(" "),
        FIXED_CC_FLAGS.join(" "),
        tc.archiver,
        tc.is_msvc_lib,
    );
    let cur_hash = hash_bytes_hex(&target, &cache_key, &embed_c);
    let cache_hit = lib_path.is_file()
        && std::fs::read_to_string(&hash_path)
            .map(|prev| prev.trim() == cur_hash)
            .unwrap_or(false);

    if !cache_hit {
        let _ = std::fs::remove_file(&lib_path);
        let _ = std::fs::remove_file(&obj_path);
        let _ = std::fs::remove_file(&hash_path);

        std::fs::write(&c_out_path, &embed_c)
            .map_err(|e| format!("failed to write {}: {}", c_out_path.display(), e))?;

        let mut cc_cmd = Command::new(&tc.cc);
        for arg in &tc.extra_cc_args {
            cc_cmd.arg(arg);
        }
        cc_cmd
            .args(FIXED_CC_FLAGS)
            .arg("-c")
            .arg("-o")
            .arg(&obj_path)
            .arg(&c_out_path);

        let cc_out = cc_cmd
            .output()
            .map_err(|e| format!("failed to invoke '{}': {}", tc.cc, e))?;
        if !cc_out.status.success() {
            let stderr = String::from_utf8_lossy(&cc_out.stderr);
            let snippet: String = stderr.chars().take(400).collect();
            return Err(format!(
                "'{}' failed (status {:?}): {}",
                tc.cc,
                cc_out.status.code(),
                snippet.trim()
            ));
        }

        let mut ar_cmd = Command::new(&tc.archiver);
        if tc.is_msvc_lib {
            ar_cmd.arg("/NOLOGO");
            ar_cmd.arg(format!("/OUT:{}", lib_path.display()));
            ar_cmd.arg(&obj_path);
        } else {
            ar_cmd.arg("rcs").arg(&lib_path).arg(&obj_path);
        }
        let ar_out = ar_cmd
            .output()
            .map_err(|e| format!("failed to invoke '{}': {}", tc.archiver, e))?;
        if !ar_out.status.success() {
            let _ = std::fs::remove_file(&lib_path);
            let stderr = String::from_utf8_lossy(&ar_out.stderr);
            let snippet: String = stderr.chars().take(400).collect();
            return Err(format!(
                "'{}' failed (status {:?}): {}",
                tc.archiver,
                ar_out.status.code(),
                snippet.trim()
            ));
        }

        let _ = std::fs::write(&hash_path, cur_hash.as_bytes());
    }

    println!("cargo:rustc-cfg=dado_native_selfhost");
    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-lib=static=dado_selfhost");
    if target_os != "windows" {
        println!("cargo:rustc-link-lib=m");
    }
    Ok(())
}

fn main() {
    println!("cargo:rustc-check-cfg=cfg(dado_native_selfhost)");

    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let gz_path = manifest_dir.join("../../selfhost/bootstrap.ast.json.gz");
    let c_gz_path = manifest_dir.join("../../selfhost/bootstrap.c.gz");

    println!("cargo:rerun-if-changed={}", gz_path.display());
    println!("cargo:rerun-if-changed={}", c_gz_path.display());
    println!("cargo:rerun-if-env-changed=DADO_DISABLE_NATIVE_SELFHOST");
    println!("cargo:rerun-if-env-changed=CC");
    println!("cargo:rerun-if-env-changed=AR");

    let raw_gz = std::fs::read(&gz_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {}", gz_path.display(), e));
    let mut dec = GzDecoder::new(raw_gz.as_slice());
    let mut json_bytes = Vec::new();
    dec.read_to_end(&mut json_bytes)
        .unwrap_or_else(|e| panic!("failed to gunzip {}: {}", gz_path.display(), e));
    let ast: BootstrapAst = serde_json::from_slice(&json_bytes)
        .unwrap_or_else(|e| panic!("failed to parse {}: {}", gz_path.display(), e));

    let bin = encode_bootstrap_bin(&ast.entry, &ast.modules);
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let out_path = out_dir.join("bootstrap.ast.bin");
    std::fs::write(&out_path, &bin)
        .unwrap_or_else(|e| panic!("failed to write {}: {}", out_path.display(), e));

    let rt_h = amalgamate_dado_rt_h(&manifest_dir, &out_dir);

    if let Err(reason) = try_build_native_selfhost(&manifest_dir, &out_dir, &rt_h) {
        println!(
            "cargo:warning=dado-cli: native selfhost build skipped ({}); falling back to Rust VM",
            reason
        );
    }
}
