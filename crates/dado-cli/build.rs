use dado_lang::ast::{Module, encode_bootstrap_bin};
use flate2::read::GzDecoder;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::io::Read;
use std::path::PathBuf;

#[derive(Deserialize)]
struct BootstrapAst {
    entry: String,
    modules: BTreeMap<String, Module>,
}

fn main() {
    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let gz_path = manifest_dir.join("../../selfhost/bootstrap.ast.json.gz");
    println!("cargo:rerun-if-changed={}", gz_path.display());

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
}
