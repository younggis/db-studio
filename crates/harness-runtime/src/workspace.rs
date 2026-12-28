//! Controlled workspace binding, path containment, reparse-point / junction rejection,
//! companion-file fingerprinting (SHP / TAB), and revocation verification (T03).

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use harness_core::{Completeness, ErrorCode, HarnessError, ResourceKind, ResourceView};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Grant {
    pub owner: String,
    pub scope_id: String,
    pub grant_version: u64,
    pub allowed_roots: Vec<PathBuf>,
    pub revoked: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceBinding {
    pub resource_id: String,
    pub owner: String,
    pub scope_id: String,
    pub kind: ResourceKind,
    pub label: String,
    pub path: PathBuf,
    pub companion_paths: Vec<PathBuf>,
    pub fingerprint: String,
    pub size_bytes: u64,
    pub grant_version: u64,
}

#[derive(Debug)]
pub struct VerifiedReader {
    pub binding: ResourceBinding,
    pub file: File,
}

pub struct Workspace;

impl Workspace {
    /// Rejects path traversal, device paths, symlinks, Windows junctions, and paths outside allowed roots.
    pub fn validate_path_in_grant(path: &Path, grant: &Grant) -> Result<PathBuf, HarnessError> {
        if grant.revoked {
            return Err(HarnessError::new(
                ErrorCode::ScopeDenied,
                "Workspace grant has been revoked",
            ));
        }
        let raw = path.to_string_lossy();
        if raw.contains('\0')
            || raw.starts_with(r"\\?\")
            || raw.starts_with(r"\\.\")
            || raw.starts_with("//?/")
            || raw.starts_with("//./")
            || raw.starts_with(r"\\")
        {
            return Err(HarnessError::new(
                ErrorCode::ScopeDenied,
                "Device or UNC network paths are not allowed",
            ));
        }
        for comp in path.components() {
            if matches!(comp, Component::ParentDir) {
                return Err(HarnessError::new(
                    ErrorCode::ScopeDenied,
                    "Path traversal ('..') is not allowed",
                ));
            }
        }

        // Check every existing ancestor component for symlink or Windows reparse point (junction).
        check_no_reparse_points(path)?;

        let canonical = strip_windows_verbatim(fs::canonicalize(path).map_err(|_| {
            HarnessError::new(ErrorCode::NotFound, "Target file or directory does not exist")
        })?);

        let mut allowed = false;
        for root in &grant.allowed_roots {
            if let Ok(canon_root) = fs::canonicalize(root).map(strip_windows_verbatim) {
                if canonical.starts_with(&canon_root) {
                    allowed = true;
                    break;
                }
            }
        }
        if !allowed {
            return Err(HarnessError::new(
                ErrorCode::ScopeDenied,
                "Requested resource is outside the authorized workspace roots",
            ));
        }

        Ok(canonical)
    }

    /// Binds a file or directory within `grant`, discovering required companion files for SHP/TAB
    /// and computing a content + member fingerprint.
    pub fn bind(
        grant: &Grant,
        resource_id: impl Into<String>,
        path: &Path,
        kind: ResourceKind,
    ) -> Result<(ResourceView, ResourceBinding), HarnessError> {
        let canonical = Self::validate_path_in_grant(path, grant)?;
        let meta = fs::metadata(&canonical).map_err(|_| {
            HarnessError::new(ErrorCode::NotFound, "Unable to read resource metadata")
        })?;

        if kind == ResourceKind::Directory {
            if !meta.is_dir() {
                return Err(HarnessError::new(
                    ErrorCode::TypeMismatch,
                    "Expected a directory resource",
                ));
            }
            let label = canonical
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "directory".to_string());
            let fp = compute_directory_fingerprint(&canonical)?;
            let resource_id = resource_id.into();
            let view = ResourceView {
                id: resource_id.clone(),
                kind,
                label: label.clone(),
                version: 1,
                completeness: Completeness::Full,
                metadata: json!({ "isDirectory": true }),
            };
            let binding = ResourceBinding {
                resource_id,
                owner: grant.owner.clone(),
                scope_id: grant.scope_id.clone(),
                kind,
                label,
                path: canonical,
                companion_paths: vec![],
                fingerprint: fp,
                size_bytes: 0,
                grant_version: grant.grant_version,
            };
            return Ok((view, binding));
        }

        if !meta.is_file() {
            return Err(HarnessError::new(
                ErrorCode::TypeMismatch,
                "Expected a regular file resource",
            ));
        }

        let companions = collect_companion_files(&canonical, grant)?;
        let (fingerprint, total_size) = compute_file_set_fingerprint(&canonical, &companions)?;
        let label = canonical
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "file".to_string());
        let ext = canonical
            .extension()
            .map(|s| s.to_string_lossy().to_lowercase())
            .unwrap_or_default();

        let resource_id = resource_id.into();
        let view = ResourceView {
            id: resource_id.clone(),
            kind,
            label: label.clone(),
            version: 1,
            completeness: Completeness::Full,
            metadata: json!({
                "extension": ext,
                "sizeBytes": total_size,
                "companionCount": companions.len(),
                "fingerprint": fingerprint,
            }),
        };
        let binding = ResourceBinding {
            resource_id,
            owner: grant.owner.clone(),
            scope_id: grant.scope_id.clone(),
            kind,
            label,
            path: canonical,
            companion_paths: companions,
            fingerprint,
            size_bytes: total_size,
            grant_version: grant.grant_version,
        };
        Ok((view, binding))
    }

    /// Re-verifies ownership, scope, grant revocation, path containment, companion files,
    /// and content fingerprint before opening a bound file.
    pub fn open(binding: &ResourceBinding, grant: &Grant) -> Result<VerifiedReader, HarnessError> {
        if grant.revoked {
            return Err(HarnessError::new(
                ErrorCode::ScopeDenied,
                "Workspace grant has been revoked",
            ));
        }
        if binding.owner != grant.owner || binding.scope_id != grant.scope_id {
            return Err(HarnessError::new(
                ErrorCode::ScopeDenied,
                "Resource belongs to a different owner or scope",
            ));
        }

        let canonical = Self::validate_path_in_grant(&binding.path, grant)?;
        let companions = collect_companion_files(&canonical, grant)?;
        let (current_fp, _) = compute_file_set_fingerprint(&canonical, &companions)?;
        if current_fp != binding.fingerprint {
            return Err(HarnessError::new(
                ErrorCode::InputChanged,
                format!(
                    "Bound resource '{}' changed since binding/approval",
                    binding.label
                ),
            ));
        }

        let file = File::open(&canonical).map_err(|_| {
            HarnessError::new(
                ErrorCode::NotFound,
                format!("Failed to open bound resource '{}'", binding.label),
            )
        })?;
        Ok(VerifiedReader {
            binding: binding.clone(),
            file,
        })
    }
}

fn strip_windows_verbatim(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        let s = path.to_string_lossy();
        if let Some(rest) = s.strip_prefix(r"\\?\") {
            // Only strip standard drive paths like \\?\C:\... (never \\?\UNC\...)
            if rest.as_bytes().get(1) == Some(&b':') {
                return PathBuf::from(rest);
            }
        }
    }
    path
}

fn check_no_reparse_points(path: &Path) -> Result<(), HarnessError> {
    let mut current = PathBuf::new();
    for comp in path.components() {
        current.push(comp);
        if let Ok(meta) = fs::symlink_metadata(&current) {
            if meta.file_type().is_symlink() {
                return Err(HarnessError::new(
                    ErrorCode::ScopeDenied,
                    "Symbolic links are not allowed in workspace paths",
                ));
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
                // Ignore root drive prefix (e.g. C:\) which is never a user junction.
                if !matches!(comp, Component::Prefix(_) | Component::RootDir)
                    && (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
                {
                    return Err(HarnessError::new(
                        ErrorCode::ScopeDenied,
                        "Windows junction / reparse points are not allowed in workspace paths",
                    ));
                }
            }
        }
    }
    Ok(())
}

fn collect_companion_files(path: &Path, grant: &Grant) -> Result<Vec<PathBuf>, HarnessError> {
    let ext = path
        .extension()
        .map(|s| s.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let stem = match path.file_stem() {
        Some(s) => s.to_string_lossy().to_string(),
        None => return Ok(vec![]),
    };
    let parent = match path.parent() {
        Some(p) => p,
        None => return Ok(vec![]),
    };

    let (required_exts, optional_exts): (&[&str], &[&str]) = match ext.as_str() {
        "shp" => (&["dbf", "shx"], &["prj", "cpg", "qix"]),
        "tab" => (&["dat", "map", "id"], &["ind", "qmd"]),
        _ => return Ok(vec![]),
    };

    let mut companions = Vec::new();
    for req in required_exts {
        let candidate = find_case_insensitive_sibling(parent, &stem, req).ok_or_else(|| {
            HarnessError::new(
                ErrorCode::IncompleteInput,
                format!("Composite dataset '{}' is missing required .{} companion file", stem, req),
            )
        })?;
        let validated = Workspace::validate_path_in_grant(&candidate, grant)?;
        companions.push(validated);
    }
    for opt in optional_exts {
        if let Some(candidate) = find_case_insensitive_sibling(parent, &stem, opt) {
            let validated = Workspace::validate_path_in_grant(&candidate, grant)?;
            companions.push(validated);
        }
    }
    companions.sort();
    Ok(companions)
}

fn find_case_insensitive_sibling(parent: &Path, stem: &str, ext: &str) -> Option<PathBuf> {
    let exact = parent.join(format!("{stem}.{ext}"));
    if exact.exists() {
        return Some(exact);
    }
    let target = format!("{stem}.{ext}").to_lowercase();
    let entries = fs::read_dir(parent).ok()?;
    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy().to_lowercase() == target {
            return Some(entry.path());
        }
    }
    None
}

pub fn sha256_file(path: &Path) -> Result<(String, u64), HarnessError> {
    let mut f = File::open(path).map_err(|_| {
        HarnessError::new(ErrorCode::NotFound, "Failed to open file for fingerprinting")
    })?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = f.read(&mut buf).map_err(|_| {
            HarnessError::new(ErrorCode::InternalError, "I/O error while reading file")
        })?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total += n as u64;
    }
    Ok((format!("{:x}", hasher.finalize()), total))
}

fn compute_file_set_fingerprint(
    primary: &Path,
    companions: &[PathBuf],
) -> Result<(String, u64), HarnessError> {
    let mut combined = Sha256::new();
    let (h0, mut total) = sha256_file(primary)?;
    combined.update(b"primary:");
    combined.update(h0.as_bytes());
    for comp in companions {
        let (hc, sz) = sha256_file(comp)?;
        let name = comp
            .file_name()
            .map(|s| s.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        combined.update(b"|");
        combined.update(name.as_bytes());
        combined.update(b":");
        combined.update(hc.as_bytes());
        total += sz;
    }
    Ok((format!("{:x}", combined.finalize()), total))
}

fn compute_directory_fingerprint(dir: &Path) -> Result<String, HarnessError> {
    let mut names: BTreeMap<String, u64> = BTreeMap::new();
    let entries = fs::read_dir(dir).map_err(|_| {
        HarnessError::new(ErrorCode::InternalError, "Unable to read directory entries")
    })?;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let len = entry.metadata().map(|m| m.len()).unwrap_or(0);
        names.insert(name, len);
    }
    let mut hasher = Sha256::new();
    for (k, v) in names {
        hasher.update(k.as_bytes());
        hasher.update(b":");
        hasher.update(v.to_string().as_bytes());
        hasher.update(b";");
    }
    Ok(format!("{:x}", hasher.finalize()))
}
