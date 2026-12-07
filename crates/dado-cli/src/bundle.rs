use dado_lang::ast::Module;
use dado_lang::loader::{Program, SourceLoader};
use flate2::read::GzDecoder;
use flate2::{Compression, GzBuilder};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const BUNDLE_MAGIC: &[u8; 16] = b"\0DADO_BUNDLE_V2!";
const TRAILER_LEN: u64 = 32 + 8 + 16; // blake3(32) + len(8) + magic(16)
const MAX_BUNDLE_BYTES: u64 = 32 * 1024 * 1024; // 32 MB compressed guard
const MAX_UNCOMPRESSED_BUNDLE_BYTES: u64 = 64 * 1024 * 1024; // 64 MB uncompressed guard

/// Precompiled, host-path-free AST bundle embedded in standalone `dado build` executables.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BundlePayload {
    pub version: u32,
    pub entry: String,
    pub modules: BTreeMap<String, Module>,
}

/// Flatten a checked multi-file `Program` (including `@pkg` imports) into a host-path-free AST `BundlePayload`.
pub fn pack_program(
    prog: &Program,
    loader: &dyn SourceLoader,
) -> Result<BundlePayload, String> {
    let mut path_to_vkey: BTreeMap<PathBuf, String> = BTreeMap::new();
    let mut canon_to_vkey: BTreeMap<PathBuf, String> = BTreeMap::new();
    let entry_canon = loader.canonicalize(&prog.entry_file);
    path_to_vkey.insert(prog.entry_file.clone(), "/m0.dado".to_string());
    canon_to_vkey.insert(entry_canon, "/m0.dado".to_string());
    let mut next_idx = 1usize;
    for path in prog.modules.keys() {
        let canon = loader.canonicalize(path);
        if let Some(existing) = canon_to_vkey.get(&canon).cloned() {
            path_to_vkey.entry(path.clone()).or_insert(existing);
            continue;
        }
        if !path_to_vkey.contains_key(path) {
            let vkey = format!("/m{}.dado", next_idx);
            next_idx += 1;
            path_to_vkey.insert(path.clone(), vkey.clone());
            canon_to_vkey.insert(canon, vkey);
        }
    }

    let mut modules = BTreeMap::new();
    for (orig_path, module) in &prog.modules {
        let mut cloned = module.clone();
        let vkey = path_to_vkey[orig_path].clone();
        cloned.file = vkey.clone();
        for u in &mut cloned.uses {
            let resolved_raw = loader.resolve_use(orig_path, &u.path)?;
            let resolved = loader.canonicalize(&resolved_raw);
            let Some(target_vkey) = canon_to_vkey
                .get(&resolved)
                .or_else(|| path_to_vkey.get(&resolved))
                .or_else(|| path_to_vkey.get(&resolved_raw))
            else {
                return Err(format!(
                    "unmapped module import '{}' from '{}' during build",
                    u.path,
                    orig_path.display()
                ));
            };
            u.path = format!(".{}", target_vkey);
        }
        modules.insert(vkey, cloned);
    }

    Ok(BundlePayload {
        version: 2,
        entry: "/m0.dado".to_string(),
        modules,
    })
}

/// Atomically write `bytes` to `out_path` via a unique `create_new` temporary file in the same
/// directory followed by `std::fs::rename` (never pre-deleting `out_path` so failure preserves the
/// existing file intact, and always removing the temp file on any write/flush/rename failure).
pub fn atomic_write_file(
    out_path: &Path,
    bytes: &[u8],
    tag: &str,
    executable: bool,
) -> Result<(), String> {
    static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

    if let Some(parent) = out_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create output directory: {}", e))?;
        }
    }

    let pid = std::process::id();
    let base_name = out_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "dado_out".to_string());
    let parent = out_path.parent().unwrap_or_else(|| Path::new(""));

    let mut created: Option<(PathBuf, std::fs::File)> = None;
    for _ in 0..64 {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let tmp_name = format!(".{}.{}_{}_{}_{}.tmp", base_name, tag, pid, nanos, seq);
        let tmp_path = if parent.as_os_str().is_empty() {
            PathBuf::from(tmp_name)
        } else {
            parent.join(tmp_name)
        };
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)
        {
            Ok(f) => {
                created = Some((tmp_path, f));
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("cannot create '{}': {}", tmp_path.display(), e)),
        }
    }
    let Some((tmp_path, mut f)) = created else {
        return Err(format!(
            "failed to allocate unique temporary file next to '{}'",
            out_path.display()
        ));
    };

    let write_res = (|| -> Result<(), String> {
        f.write_all(bytes)
            .map_err(|e| format!("failed to write '{}': {}", tmp_path.display(), e))?;
        f.flush()
            .map_err(|e| format!("failed to flush '{}': {}", tmp_path.display(), e))?;
        Ok(())
    })();
    drop(f);
    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(e);
    }

    #[cfg(unix)]
    if executable {
        use std::os::unix::fs::PermissionsExt;
        if let Err(e) =
            std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o755))
        {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(format!("failed to chmod '{}': {}", tmp_path.display(), e));
        }
    }
    #[cfg(not(unix))]
    let _ = executable;

    std::fs::rename(&tmp_path, out_path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp_path);
        format!("failed to finalize '{}': {}", out_path.display(), e)
    })
}

/// Build a zero-dependency standalone executable safely (refusing self-overwrite, atomic temp+rename).
/// Payload is deterministic (`mtime(0)`) gzip-compressed precompiled AST JSON verified by
/// `[gz_payload][blake3_32][len_u64][MAGIC_16]`.
pub fn write_standalone_binary(payload: &BundlePayload, out_path: &Path) -> Result<u64, String> {
    if payload.version != 2 {
        return Err(format!("unsupported bundle payload version {}", payload.version));
    }
    if !payload.modules.contains_key(&payload.entry) {
        return Err(format!(
            "bundle payload missing entry module '{}'",
            payload.entry
        ));
    }

    let exe_path = std::env::current_exe().map_err(|e| format!("cannot locate dado binary: {}", e))?;
    let canon_exe = std::fs::canonicalize(&exe_path).unwrap_or_else(|_| exe_path.clone());

    if let Some(parent) = out_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create output directory: {}", e))?;
        }
    }
    let canon_out = std::fs::canonicalize(out_path).unwrap_or_else(|_| {
        let parent = out_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let cp = std::fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf());
        match out_path.file_name() {
            Some(name) => cp.join(name),
            None => out_path.to_path_buf(),
        }
    });
    if canon_out == canon_exe {
        return Err(
            "refusing to overwrite the running dado binary itself; choose a different -o path"
                .into(),
        );
    }

    let mut stub_bytes =
        std::fs::read(&exe_path).map_err(|e| format!("cannot read dado binary: {}", e))?;

    if stub_bytes.len() as u64 >= TRAILER_LEN
        && &stub_bytes[stub_bytes.len() - 16..] == BUNDLE_MAGIC
    {
        return Err("cannot invoke 'dado build' from an already-bundled standalone binary".into());
    }

    let json_bytes =
        serde_json::to_vec(payload).map_err(|e| format!("failed to serialize bundle: {}", e))?;
    if json_bytes.len() as u64 > MAX_UNCOMPRESSED_BUNDLE_BYTES {
        return Err(format!(
            "bundle AST JSON exceeds uncompressed size limit ({} > {} bytes)",
            json_bytes.len(),
            MAX_UNCOMPRESSED_BUNDLE_BYTES
        ));
    }
    let mut enc = GzBuilder::new()
        .mtime(0)
        .write(Vec::new(), Compression::default());
    enc.write_all(&json_bytes)
        .map_err(|e| format!("failed to compress bundle: {}", e))?;
    let payload_bytes = enc
        .finish()
        .map_err(|e| format!("failed to finalize compressed bundle: {}", e))?;
    if payload_bytes.len() as u64 > MAX_BUNDLE_BYTES {
        return Err(format!(
            "compressed bundle exceeds size limit ({} > {} bytes)",
            payload_bytes.len(),
            MAX_BUNDLE_BYTES
        ));
    }

    let checksum = blake3::hash(&payload_bytes);
    let len_le = (payload_bytes.len() as u64).to_le_bytes();

    stub_bytes.extend_from_slice(&payload_bytes);
    stub_bytes.extend_from_slice(checksum.as_bytes());
    stub_bytes.extend_from_slice(&len_le);
    stub_bytes.extend_from_slice(BUNDLE_MAGIC);

    atomic_write_file(out_path, &stub_bytes, "dado_bld", true)?;
    Ok(stub_bytes.len() as u64)
}

/// Detect and verify an embedded precompiled AST bundle at the tail of `current_exe()`.
/// Returns `Ok(None)` for the normal `dado` SDK binary, `Ok(Some(payload))` for a standalone tool,
/// or `Err(msg)` if a bundle footer is present but corrupted/tampered.
pub fn detect_embedded_bundle() -> Result<Option<BundlePayload>, String> {
    let exe_path = match std::env::current_exe() {
        Ok(p) => p,
        Err(_) => return Ok(None),
    };
    let mut f = match std::fs::File::open(&exe_path) {
        Ok(f) => f,
        Err(_) => return Ok(None),
    };
    let file_len = f.metadata().map(|m| m.len()).unwrap_or(0);
    if file_len < TRAILER_LEN {
        return Ok(None);
    }

    f.seek(SeekFrom::End(-(TRAILER_LEN as i64)))
        .map_err(|e| e.to_string())?;
    let mut trailer = [0u8; 56];
    f.read_exact(&mut trailer).map_err(|e| e.to_string())?;

    if &trailer[40..56] != BUNDLE_MAGIC {
        return Ok(None);
    }

    let expected_hash = &trailer[0..32];
    let payload_len = u64::from_le_bytes(trailer[32..40].try_into().unwrap());
    if payload_len == 0 || payload_len > MAX_BUNDLE_BYTES || payload_len + TRAILER_LEN > file_len {
        return Err("corrupted embedded bundle length".into());
    }

    let payload_start = file_len - TRAILER_LEN - payload_len;
    f.seek(SeekFrom::Start(payload_start))
        .map_err(|e| e.to_string())?;
    let mut payload_bytes = vec![0u8; payload_len as usize];
    f.read_exact(&mut payload_bytes).map_err(|e| e.to_string())?;

    let actual_hash = blake3::hash(&payload_bytes);
    if actual_hash.as_bytes() != expected_hash {
        return Err("embedded bundle checksum mismatch (binary corrupted or tampered)".into());
    }

    let mut dec = GzDecoder::new(&payload_bytes[..]).take(MAX_UNCOMPRESSED_BUNDLE_BYTES + 1);
    let mut json_bytes = Vec::new();
    dec.read_to_end(&mut json_bytes)
        .map_err(|e| format!("invalid compressed bundle: {}", e))?;
    if json_bytes.len() as u64 > MAX_UNCOMPRESSED_BUNDLE_BYTES {
        return Err("embedded bundle exceeds uncompressed size limit".into());
    }

    let payload: BundlePayload =
        serde_json::from_slice(&json_bytes).map_err(|e| format!("invalid bundle JSON: {}", e))?;
    if payload.version != 2 {
        return Err(format!(
            "unsupported embedded bundle version {}",
            payload.version
        ));
    }
    if !payload.modules.contains_key(&payload.entry) {
        return Err(format!(
            "embedded bundle missing entry module '{}'",
            payload.entry
        ));
    }
    Ok(Some(payload))
}

/// Reconstruct a ready-to-compile `Program` directly from a precompiled AST bundle (zero lex/parse).
pub fn load_bundled_program(payload: &BundlePayload) -> Program {
    let path_map: BTreeMap<PathBuf, Module> = payload
        .modules
        .iter()
        .map(|(k, m)| (PathBuf::from(k), m.clone()))
        .collect();
    Program::from_modules(PathBuf::from(&payload.entry), path_map)
}
