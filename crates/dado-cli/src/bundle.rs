use dado_lang::loader::{Program, SourceLoader, load_program_with};
use dado_lang::parser::format_module;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

const BUNDLE_MAGIC: &[u8; 16] = b"\0DADO_BUNDLE_V1!";
const TRAILER_LEN: u64 = 32 + 8 + 16; // blake3(32) + len(8) + magic(16)
const MAX_BUNDLE_BYTES: u64 = 32 * 1024 * 1024; // 32 MB guard

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BundlePayload {
    pub version: u32,
    pub entry: String,
    pub files: BTreeMap<String, String>,
}

/// Pure in-memory `SourceLoader` backed by an embedded bundle (zero host filesystem access!).
pub struct InMemorySourceLoader {
    pub files: BTreeMap<String, String>,
}

impl SourceLoader for InMemorySourceLoader {
    fn canonicalize(&self, path: &Path) -> PathBuf {
        let raw = path.to_string_lossy().replace('\\', "/");
        let mut parts: Vec<&str> = Vec::new();
        for seg in raw.split('/') {
            match seg {
                "" | "." => {}
                ".." => {
                    parts.pop();
                }
                s => parts.push(s),
            }
        }
        PathBuf::from(format!("/{}", parts.join("/")))
    }

    fn read_to_string(&self, path: &Path) -> Result<String, String> {
        let key = self.canonicalize(path).to_string_lossy().replace('\\', "/");
        self.files
            .get(&key)
            .cloned()
            .ok_or_else(|| format!("embedded module '{}' not found", key))
    }
}

/// Flatten a checked multi-file `Program` (including `@pkg` imports) into a host-path-free `BundlePayload`.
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

    let mut files = BTreeMap::new();
    for (orig_path, module) in &prog.modules {
        let mut cloned = module.clone();
        for u in &mut cloned.uses {
            let resolved_raw = loader.resolve_use(orig_path, &u.path)?;
            let resolved = loader.canonicalize(&resolved_raw);
            let Some(vkey) = canon_to_vkey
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
            u.path = format!(".{}", vkey);
        }
        let vkey = path_to_vkey[orig_path].clone();
        files.insert(vkey, format_module(&cloned));
    }

    Ok(BundlePayload {
        version: 1,
        entry: "/m0.dado".to_string(),
        files,
    })
}

/// Build a zero-dependency standalone executable safely (refusing self-overwrite, atomic temp+rename).
pub fn write_standalone_binary(payload: &BundlePayload, out_path: &Path) -> Result<u64, String> {
    let exe_path = std::env::current_exe().map_err(|e| format!("cannot locate dado binary: {}", e))?;
    let canon_exe = std::fs::canonicalize(&exe_path).unwrap_or_else(|_| exe_path.clone());

    if let Some(parent) = out_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create output directory: {}", e))?;
        }
    }
    let canon_out = std::fs::canonicalize(out_path).unwrap_or_else(|_| {
        let parent = out_path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
        let cp = std::fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf());
        match out_path.file_name() {
            Some(name) => cp.join(name),
            None => out_path.to_path_buf(),
        }
    });
    if canon_out == canon_exe {
        return Err("refusing to overwrite the running dado binary itself; choose a different -o path".into());
    }

    let mut stub_bytes =
        std::fs::read(&exe_path).map_err(|e| format!("cannot read dado binary: {}", e))?;

    if stub_bytes.len() as u64 >= TRAILER_LEN
        && &stub_bytes[stub_bytes.len() - 16..] == BUNDLE_MAGIC
    {
        return Err("cannot invoke 'dado build' from an already-bundled standalone binary".into());
    }

    let payload_bytes =
        serde_json::to_vec(payload).map_err(|e| format!("failed to serialize bundle: {}", e))?;
    let checksum = blake3::hash(&payload_bytes);
    let len_le = (payload_bytes.len() as u64).to_le_bytes();

    stub_bytes.extend_from_slice(&payload_bytes);
    stub_bytes.extend_from_slice(checksum.as_bytes());
    stub_bytes.extend_from_slice(&len_le);
    stub_bytes.extend_from_slice(BUNDLE_MAGIC);

    let tmp_path = out_path.with_extension(format!("dado_tmp_{}", std::process::id()));
    let mut f = std::fs::File::create(&tmp_path)
        .map_err(|e| format!("cannot create '{}': {}", tmp_path.display(), e))?;
    f.write_all(&stub_bytes)
        .map_err(|e| format!("failed to write '{}': {}", tmp_path.display(), e))?;
    f.flush()
        .map_err(|e| format!("failed to flush '{}': {}", tmp_path.display(), e))?;
    drop(f);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o755));
    }

    if out_path.exists() {
        let _ = std::fs::remove_file(out_path);
    }
    std::fs::rename(&tmp_path, out_path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp_path);
        format!("failed to finalize '{}': {}", out_path.display(), e)
    })?;

    Ok(stub_bytes.len() as u64)
}

/// Detect and verify an embedded bundle at the tail of `current_exe()`.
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

    let payload: BundlePayload =
        serde_json::from_slice(&payload_bytes).map_err(|e| format!("invalid bundle JSON: {}", e))?;
    Ok(Some(payload))
}

pub fn load_bundled_program(payload: &BundlePayload) -> Program {
    let loader = InMemorySourceLoader {
        files: payload.files.clone(),
    };
    load_program_with(&loader, Path::new(&payload.entry))
}
