// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! Reading and writing an authority's folder of bundles, for the `bundle`
//! commands ([`crate::bundle_command`]).

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::Path;

use portitor_dcp::bundle::{
    self, MANIFEST_FILE, MAX_BUNDLE_BYTES, MAX_FILE_BYTES, MAX_MANIFEST_BYTES, MAX_SIGNATURE_BYTES,
    Manifest, SIGNATURE_FILE,
};

/// A version as it is in the folder: its manifest is valid and every file
/// has its digest. The signature is **not** checked yet.
pub(crate) struct StoredVersion {
    /// `manifest.json`, read.
    pub(crate) manifest: Manifest,
    /// `manifest.json`, byte for byte.
    pub(crate) manifest_bytes: Vec<u8>,
    /// `manifest.jws`.
    pub(crate) jws: String,
}

/// Reads `version` from the folder `bundles`.
///
/// # Errors
/// The version's name is refused; a file is missing, too large or not
/// what the manifest says; the manifest is for another version; or it has
/// a role this version of the issuer does not know, and so would not
/// serve.
pub(crate) fn read_version(bundles: &Path, version: &str) -> Result<StoredVersion, String> {
    bundle::check_version(version).map_err(|e| e.to_string())?;
    let folder = bundles.join(version);
    let in_folder = |e: bundle::BundleError| format!("{}: {e}", folder.display());
    let manifest_bytes = read_at_most(&folder.join(MANIFEST_FILE), MAX_MANIFEST_BYTES)?;
    let manifest = Manifest::parse(&manifest_bytes).map_err(in_folder)?;
    if manifest.version != version {
        return Err(format!(
            "{}: the manifest is for version {}",
            folder.display(),
            manifest.version
        ));
    }
    if let Some(unknown) = manifest.files_of_unknown_role().first() {
        return Err(format!(
            "{}: {}: the role type {} is not known to this version of the issuer",
            folder.display(),
            unknown.path,
            unknown.role_type
        ));
    }
    let signature_path = folder.join(SIGNATURE_FILE);
    let jws = String::from_utf8(read_at_most(&signature_path, MAX_SIGNATURE_BYTES)?)
        .map_err(at(&signature_path))?;
    let mut files = BTreeMap::new();
    let mut total: usize = 0;
    for entry in &manifest.files {
        let bytes = read_at_most(&folder.join(&entry.path), MAX_FILE_BYTES)?;
        total = total.saturating_add(bytes.len());
        if total > MAX_BUNDLE_BYTES {
            return Err(format!(
                "{}: the files together are larger than {MAX_BUNDLE_BYTES} bytes",
                folder.display()
            ));
        }
        files.insert(entry.path.clone(), bytes);
    }
    bundle::check_files(manifest.clone(), files).map_err(in_folder)?;
    Ok(StoredVersion {
        manifest,
        manifest_bytes,
        jws,
    })
}

/// The bytes of the file `path`, which must not be larger than `limit`.
pub(crate) fn read_at_most(path: &Path, limit: usize) -> Result<Vec<u8>, String> {
    let size = std::fs::metadata(path).map_err(at(path))?.len();
    if size > limit as u64 {
        return Err(format!("{}: larger than {limit} bytes", path.display()));
    }
    std::fs::read(path).map_err(at(path))
}

/// Writes `bytes` to `<folder>/<name>`, in place of the file that is
/// there. They are written to a new file beside it, which is then renamed:
/// a reader sees the old file or the new one, never half of one. The name
/// of the new file is random, so two commands at once do not meet in it.
/// It keeps the access rights of the file it replaces: the issuer, often
/// another user, must still be able to read it.
pub(crate) fn replace_file(folder: &Path, name: &str, bytes: &[u8]) -> Result<(), String> {
    let random = portitor_runtime::system::new_uuid();
    let random = random.rsplit(':').next().unwrap_or_default();
    let partial = folder.join(format!(".{name}.{random}.partial"));
    let target = folder.join(name);
    let write = || {
        write_file(&partial, bytes)?;
        if let Ok(there) = std::fs::metadata(&target) {
            std::fs::set_permissions(&partial, there.permissions()).map_err(at(&partial))?;
        }
        std::fs::rename(&partial, &target).map_err(at(&target))
    };
    let written = write();
    if written.is_err() {
        // nothing more can be done when this fails too
        let _ = std::fs::remove_file(&partial);
    }
    written
}

/// Writes `bytes` to `path`, which must not exist yet.
pub(crate) fn write_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(at(path))?;
    file.write_all(bytes).map_err(at(path))?;
    // on the disk before a rename makes it the file that is read
    file.sync_all().map_err(at(path))
}

/// Turns an error about `path` into the text `<path>: <error>`, for
/// `map_err(at(path))`.
pub(crate) fn at<E: std::fmt::Display>(path: &Path) -> impl Fn(E) -> String + '_ {
    move |error| format!("{}: {error}", path.display())
}
