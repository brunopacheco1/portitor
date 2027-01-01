// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! `portitor-issuer bundle build`: builds and signs a schema and
//! vocabulary bundle (ADR 0005, "Bundle format") from a folder, offline.
//! No network access, no database, no server.
//!
//! The input folder holds the files and a description, `bundle.json`:
//!
//! ```json
//! {
//!   "files": [
//!     {"path": "shapes/public.ttl",
//!      "role": {"type": "datasets",
//!               "accessRights": ["http://publications.europa.eu/resource/authority/access-right/PUBLIC"]}},
//!     {"path": "shapes/odrl.ttl", "role": {"type": "messages"}},
//!     {"path": "code-lists/access-right.nt", "role": {"type": "vocabulary"}},
//!     {"path": "contexts/dspace.jsonld",
//!      "role": {"type": "context", "url": "https://w3id.org/dspace/2025/1/context.jsonld"}}
//!   ]
//! }
//! ```
//!
//! `path` is relative to the input folder and keeps its place in the
//! bundle; `role` is written into the manifest as it is; `mediaType` may
//! be given, otherwise it comes from the extension (`.ttl` Turtle, `.nt`
//! N-Triples, `.jsonld` or `.json` JSON-LD). Files of the folder that are
//! not listed are not copied.
//!
//! The tool refuses RDF/XML (an `.rdf`, `.owl` or `.xml` file, or one that
//! starts with `<?xml` or `<rdf:RDF`), paths that leave the folder
//! (including through a symbolic link), files over
//! [`MAX_FILE_BYTES`], and an output
//! version folder that exists already (a published version never
//! changes). It writes the files, `manifest.json` and `manifest.jws`
//! into `<out>/<version>/`.
//!
//! The bundle key is given with `--key` or `--openbao-key`
//! ([`crate::bundle_command`]).
//!
//! It never signs the pointer, `latest.jws`, which has a key of its own:
//! it says when that one names another version
//! ([`crate::bundle_renew`]).

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use portitor_dcp::bundle::{
    self, Expected, FileEntry, MANIFEST_FILE, MAX_BUNDLE_BYTES, MAX_FILE_BYTES, Manifest,
    MediaType, POINTER_FILE, Role, SIGNATURE_FILE,
};
use portitor_dcp::{Jwk, Jws};
use serde::Deserialize;

pub use crate::bundle_command::{BundleSigner, KeyOption, OpenBaoBundleSigner};
use crate::bundle_command::{Given, OPENBAO_KEY_OPTION};
use crate::bundle_folder::{at, replace_file, write_file};

/// The description of the input folder.
pub const INPUT_FILE: &str = "bundle.json";

/// The usage text of `portitor-issuer bundle build`.
pub const USAGE: &str = "usage: portitor-issuer bundle build --in <folder> --out <folder> \
--version <version> --profile <iri> --authority <did> --kid <did-url> \
(--key <pem file> | --openbao-key <transit key name>) \
[--issued <YYYY-MM-DDThh:mm:ssZ>] [--not-latest]";

/// The flag that keeps `latest.json` as it is.
const NOT_LATEST: &str = "--not-latest";

/// The option names `bundle build` knows.
const KNOWN_OPTIONS: [&str; 9] = [
    "--in",
    "--out",
    "--version",
    "--profile",
    "--authority",
    "--kid",
    "--key",
    OPENBAO_KEY_OPTION,
    "--issued",
];

/// One input file's path in the bundle and its bytes.
type FileBytes = (String, Vec<u8>);

/// The error for an RDF/XML input file.
const RDF_XML_REFUSED: &str = "RDF/XML is not accepted (convert it to Turtle or N-Triples)";

/// `bundle.json`: the files of the bundle.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    /// The files, in the order the manifest lists them.
    pub files: Vec<InputFile>,
}

/// One file in `bundle.json`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InputFile {
    /// Path relative to the input folder.
    pub path: String,
    /// What the file is for.
    pub role: Role,
    /// The media type; from the extension when left out.
    #[serde(default)]
    pub media_type: Option<MediaType>,
}

/// What `bundle build` needs: the command line's options.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    /// `--in`: the input folder, with `bundle.json`.
    pub input: PathBuf,
    /// `--out`: where the `<version>` folder is written.
    pub output: PathBuf,
    /// `--version`.
    pub version: String,
    /// `--profile`: the profile IRI (`dct:conformsTo`).
    pub profile: String,
    /// `--authority`: the authority's DID.
    pub authority: String,
    /// `--kid`: the bundle key's id. It must be `<authority>#bundle-key`:
    /// only the bundle key may sign a bundle (ADR 0005), and a connector
    /// refuses a bundle signed with any other key.
    pub kid: String,
    /// The bundle key: `--key` or `--openbao-key`.
    pub key: KeyOption,
    /// `--issued` (optional): when the version is issued, in UTC
    /// (`YYYY-MM-DDThh:mm:ssZ`, `dcterms:issued` in W3C DCAT 3); now when
    /// left out.
    pub issued: Option<String>,
    /// `--not-latest`: leave `latest.json` as it is (for example to build
    /// a version that connectors following the newest one should not get
    /// yet). Without it, `latest.json` names the new version, unless it
    /// names one issued later.
    pub not_latest: bool,
}

impl Options {
    /// Reads `--name value` pairs (the arguments after `bundle build`).
    ///
    /// # Errors
    /// An unknown or repeated option, a missing value or option.
    pub fn parse(args: &[OsString]) -> Result<Self, String> {
        let mut given = Given::parse(args, &KNOWN_OPTIONS, &[NOT_LATEST], USAGE)?;
        Ok(Self {
            input: PathBuf::from(given.take("--in")?),
            output: PathBuf::from(given.take("--out")?),
            version: given.take("--version")?,
            profile: given.take("--profile")?,
            authority: given.take("--authority")?,
            kid: given.take("--kid")?,
            key: given.key()?,
            // optional: a missing --issued means now
            issued: given.take_optional("--issued"),
            not_latest: given.has(NOT_LATEST),
        })
    }
}

/// What a build wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Built {
    /// The new version folder.
    pub folder: PathBuf,
    /// The manifest.
    pub manifest: Manifest,
    /// The public key of the bundle key, for the issuer's DID document.
    pub public_key: Jwk,
    /// What happened to `latest.json` in the output folder.
    pub latest: LatestUpdate,
    /// What the signed pointer, `latest.jws`, says after the build.
    pub pointer: PointerAfterBuild,
}

/// What the signed pointer in the output folder says after a build. A
/// build never changes it: it has a key of its own (ADR 0043).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PointerAfterBuild {
    /// There is none.
    None,
    /// It names the same version as `latest.json`.
    Same,
    /// It names this other version, so connectors that read it do not see
    /// what `latest.json` names until `bundle renew` has run.
    Other(String),
    /// It cannot be read.
    Unreadable,
}

/// What a build did with `latest.json` ([`bundle::LATEST_FILE`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LatestUpdate {
    /// It now names the new version.
    Updated,
    /// `--not-latest`: left as it was.
    Skipped,
    /// It names a version issued later than the new one, and stays so.
    KeptNewer(String),
    /// It names the new version, and named one that is issued in the future
    /// by this machine's clock: that one, or the clock, is wrong.
    ReplacedFuture {
        /// The version it named.
        version: String,
        /// When that one is issued.
        issued: String,
    },
}

/// Runs `bundle build` and returns what to print.
///
/// # Errors
/// Bad options, or the build failed.
pub(crate) fn run(args: &[OsString]) -> Result<String, String> {
    let options = Options::parse(args)?;
    let built = build(&options, options.key.signer()?.as_ref())?;
    Ok(report(&options, &built))
}

/// What `bundle build` prints.
fn report(options: &Options, built: &Built) -> String {
    let version = &built.manifest.version;
    let mut lines = vec![format!(
        "bundle {version} written to {}",
        built.folder.display()
    )];
    lines.push(match &built.latest {
        LatestUpdate::Updated => format!("{} names {version}", bundle::LATEST_FILE),
        LatestUpdate::Skipped => format!("{} not changed ({NOT_LATEST})", bundle::LATEST_FILE),
        LatestUpdate::KeptNewer(newer) => format!(
            "{} not changed: it names {newer}, issued later",
            bundle::LATEST_FILE
        ),
        LatestUpdate::ReplacedFuture {
            version: future,
            issued,
        } => format!(
            "{} names {version}\nWARNING: it named {future}, issued {issued}, in the future for \
             this machine's clock. If {future} is good, the clock is wrong and connectors refuse \
             {version}",
            bundle::LATEST_FILE
        ),
    });
    match &built.pointer {
        PointerAfterBuild::None | PointerAfterBuild::Same => {}
        PointerAfterBuild::Other(other) => lines.push(format!(
            "{POINTER_FILE} still names {other}: run bundle renew"
        )),
        PointerAfterBuild::Unreadable => {
            lines.push(format!("{POINTER_FILE} cannot be read: run bundle renew"));
        }
    }
    if bundle::issued_in_the_future(&built.manifest.issued, portitor_runtime::system::now_secs()) {
        lines.push(format!(
            "issued in the future ({}): connectors from 1.8 do not take it before then",
            built.manifest.issued
        ));
    }
    lines.push(format!("kid: {}", options.kid));
    let public_key_use = match &options.key {
        KeyOption::File(_) => "for PORTITOR_ISSUER_BUNDLE_KEY_FILE".to_owned(),
        KeyOption::OpenBao(name) => {
            format!("the issuer reads it with PORTITOR_ISSUER_BUNDLE_OPENBAO_KEY={name}")
        }
    };
    lines.push(format!(
        "public key ({public_key_use}): {}",
        crate::bundle_command::jwk_text(&built.public_key)
    ));
    lines.join("\n")
}

/// Builds and signs the bundle with `signer`, checks it as a connector
/// will, then writes it.
///
/// # Errors
/// See the module documentation; the text says what is wrong.
pub fn build(options: &Options, signer: &dyn BundleSigner) -> Result<Built, String> {
    bundle::check_version(&options.version).map_err(|e| format!("--version: {e}"))?;
    check_not_a_file_beside(&options.version)?;
    check_kid(options)?;
    let input_folder = std::fs::canonicalize(&options.input)
        .map_err(|e| format!("--in: {}: {e}", options.input.display()))?;
    let (entries, contents) = read_entries(&input_folder)?;
    let manifest = Manifest {
        version: options.version.clone(),
        issued: options.issued.clone().unwrap_or_else(now),
        authority: options.authority.clone(),
        profile: options.profile.clone(),
        files: entries,
    };
    manifest.check().map_err(|e| e.to_string())?;
    // pretty JSON for people; no new line at the end, so the file is
    // exactly the signed payload
    let manifest_bytes = serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?;
    let unsigned =
        bundle::manifest_to_sign(&manifest_bytes, &options.kid).map_err(|e| e.to_string())?;
    let public_key = signer.public_key()?;
    let jws = signer.sign(&options.kid, &unsigned)?;
    self_check(&manifest_bytes, &jws, &public_key, options, &contents)?;
    let folder = write_folder(
        &options.output,
        &options.version,
        &contents,
        &manifest_bytes,
        &jws,
    )?;
    let latest = if options.not_latest {
        LatestUpdate::Skipped
    } else {
        update_latest(&options.output, &manifest)?
    };
    let pointer = pointer_after_build(&options.output);
    Ok(Built {
        folder,
        manifest,
        public_key,
        latest,
        pointer,
    })
}

/// A version is a folder beside `latest.json` and `latest.jws`, so it
/// cannot have the name of one of them (in any case: some file systems
/// do not tell them apart).
fn check_not_a_file_beside(version: &str) -> Result<(), String> {
    for name in [bundle::LATEST_FILE, POINTER_FILE] {
        if version.eq_ignore_ascii_case(name) {
            return Err(format!(
                "--version: {version} is the name of a file beside the versions"
            ));
        }
    }
    Ok(())
}

/// What `<output>/latest.jws` says, compared with `latest.json`. Its
/// signature is not checked: the build does not know the pointer key.
fn pointer_after_build(output: &Path) -> PointerAfterBuild {
    let jws = match std::fs::read_to_string(output.join(POINTER_FILE)) {
        Ok(jws) => jws,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return PointerAfterBuild::None,
        Err(_) => return PointerAfterBuild::Unreadable,
    };
    let Some(pointer) = Jws::parse(&jws)
        .ok()
        .and_then(|jws| bundle::Pointer::parse(jws.payload()).ok())
    else {
        return PointerAfterBuild::Unreadable;
    };
    match read_latest(output) {
        Some(latest) if latest.version == pointer.version => PointerAfterBuild::Same,
        _ => PointerAfterBuild::Other(pointer.version),
    }
}

/// Reads `bundle.json` and every file it lists: the manifest entries
/// (with each file's SHA-256 and media type) and the files' bytes, by
/// path. The files together must not pass [`MAX_BUNDLE_BYTES`].
fn read_entries(input_folder: &Path) -> Result<(Vec<FileEntry>, Vec<FileBytes>), String> {
    let input = read_input(input_folder)?;
    let mut entries = Vec::new();
    let mut contents = Vec::new();
    let mut total: usize = 0;
    for file in input.files {
        // A connector skips a file whose role it does not know (ADR 0005,
        // amended in 0.13). The build tool is strict: it never publishes
        // a role it does not know, for example a misspelt one.
        if let Role::Unknown { type_name } = &file.role {
            return Err(format!(
                "{}: {}: the role type {type_name:?} is not known \
                 (known: datasets, messages, vocabulary, context)",
                INPUT_FILE, file.path
            ));
        }
        let bytes = read_input_file(input_folder, &file.path)?;
        total = total.saturating_add(bytes.len());
        if total > MAX_BUNDLE_BYTES {
            return Err(format!(
                "the files together are larger than {MAX_BUNDLE_BYTES} bytes"
            ));
        }
        let media_type = match file.media_type {
            Some(given) => given,
            None => media_type_from_extension(&file.path)?,
        };
        entries.push(FileEntry {
            sha256: bundle::sha256_hex(&bytes),
            path: file.path.clone(),
            media_type,
            role: file.role,
        });
        contents.push((file.path, bytes));
    }
    Ok((entries, contents))
}

/// Checks what will be written as a connector will: the signature with
/// the public key, the manifest, and every file's digest.
fn self_check(
    manifest_bytes: &[u8],
    jws: &str,
    public_key: &Jwk,
    options: &Options,
    contents: &[(String, Vec<u8>)],
) -> Result<(), String> {
    let expected = Expected {
        authority: &options.authority,
        version: &options.version,
    };
    let verified = bundle::verify(manifest_bytes, jws, public_key, expected)
        .map_err(|e| format!("self-check failed: {e}"))?;
    let by_path: BTreeMap<String, Vec<u8>> = contents.iter().cloned().collect();
    bundle::check_files(verified, by_path).map_err(|e| format!("self-check failed: {e}"))?;
    Ok(())
}

/// `--kid` is the authority's bundle key, `<authority>#bundle-key`. The
/// credential key (`#key-1`) or any other key is refused here, as a
/// connector would refuse the bundle.
fn check_kid(options: &Options) -> Result<(), String> {
    let bundle_kid = bundle::bundle_kid(&options.authority);
    if options.kid == bundle_kid {
        Ok(())
    } else {
        Err(format!(
            "--kid must be the bundle key {bundle_kid}, not {}: only the bundle key may sign a bundle",
            options.kid
        ))
    }
}

/// Now, as an `xsd:dateTime` in UTC (`YYYY-MM-DDThh:mm:ssZ`).
fn now() -> String {
    portitor_runtime::system::xsd_date_time(portitor_runtime::system::now_secs())
}

/// Reads and parses `bundle.json`.
fn read_input(folder: &Path) -> Result<Input, String> {
    let path = folder.join(INPUT_FILE);
    let text = std::fs::read(&path).map_err(at(&path))?;
    serde_json::from_slice(&text).map_err(at(&path))
}

/// Reads one listed file: the path must be allowed in a bundle, stay
/// inside the folder once symbolic links are followed, not be RDF/XML,
/// and not be larger than the limit.
fn read_input_file(folder: &Path, path: &str) -> Result<Vec<u8>, String> {
    bundle::check_path(path).map_err(|e| e.to_string())?;
    if has_rdf_xml_extension(path) {
        return Err(format!("{path}: {RDF_XML_REFUSED}"));
    }
    let full = std::fs::canonicalize(folder.join(path)).map_err(|e| format!("{path}: {e}"))?;
    if !full.starts_with(folder) {
        return Err(format!("{path}: leaves the input folder"));
    }
    let size = std::fs::metadata(&full)
        .map_err(|e| format!("{path}: {e}"))?
        .len();
    if size > MAX_FILE_BYTES as u64 {
        return Err(format!("{path}: larger than {MAX_FILE_BYTES} bytes"));
    }
    let bytes = std::fs::read(&full).map_err(|e| format!("{path}: {e}"))?;
    if starts_like_rdf_xml(&bytes) {
        return Err(format!("{path}: {RDF_XML_REFUSED}"));
    }
    Ok(bytes)
}

/// The file name's extension in lower case (`TTL` gives `ttl`); empty
/// when there is none.
fn extension_of(path: &str) -> String {
    Path::new(path)
        .extension()
        .map(|extension| extension.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

/// Whether the file name ends in `.rdf`, `.owl` or `.xml` (any case).
fn has_rdf_xml_extension(path: &str) -> bool {
    matches!(extension_of(path).as_str(), "rdf" | "owl" | "xml")
}

/// Whether the content starts, after a byte order mark and white space,
/// with `<?xml` or `<rdf:RDF`.
fn starts_like_rdf_xml(bytes: &[u8]) -> bool {
    // `b"..."` is a byte string; EF BB BF is the UTF-8 byte order mark
    let without_bom = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let start = without_bom
        .iter()
        .position(|byte| !byte.is_ascii_whitespace())
        .unwrap_or(without_bom.len());
    let content = &without_bom[start..];
    content.starts_with(b"<?xml") || content.starts_with(b"<rdf:RDF")
}

/// The media type for a file name's extension.
fn media_type_from_extension(path: &str) -> Result<MediaType, String> {
    match extension_of(path).as_str() {
        "ttl" => Ok(MediaType::Turtle),
        "nt" => Ok(MediaType::NTriples),
        "jsonld" | "json" => Ok(MediaType::JsonLd),
        _ => Err(format!(
            "{path}: unknown extension; give mediaType in {INPUT_FILE}"
        )),
    }
}

/// Writes the bundle to `<output>/<version>/`, which must not exist yet.
/// (The participant's bundle cache, `portitor-bundle` `store.rs`, writes its copy the
/// same way, but replaces an older copy instead of refusing.)
/// Everything is written to `<output>/.<version>.partial/` first and the
/// folder renamed at the end, so a failed build never leaves a version
/// folder that looks complete.
fn write_folder(
    output: &Path,
    version: &str,
    contents: &[(String, Vec<u8>)],
    manifest_bytes: &[u8],
    jws: &str,
) -> Result<PathBuf, String> {
    let folder = output.join(version);
    if folder.exists() {
        return Err(format!(
            "{} exists already: a published version never changes; choose a new --version",
            folder.display()
        ));
    }
    let partial = output.join(format!(".{version}.partial"));
    if partial.exists() {
        return Err(format!(
            "{} is left from a failed build; remove it first",
            partial.display()
        ));
    }
    std::fs::create_dir_all(&partial).map_err(at(&partial))?;
    for (path, bytes) in contents {
        let target = partial.join(path);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(at(parent))?;
        }
        write_file(&target, bytes)?;
    }
    write_file(&partial.join(MANIFEST_FILE), manifest_bytes)?;
    write_file(&partial.join(SIGNATURE_FILE), jws.as_bytes())?;
    std::fs::rename(&partial, &folder).map_err(at(&folder))?;
    Ok(folder)
}

/// Makes `<output>/latest.json` name `manifest`'s version, unless it
/// names a version whose manifest was issued later (a build of an older
/// line never moves connectors back). A reader never sees half of it
/// ([`replace_file`]).
fn update_latest(output: &Path, manifest: &Manifest) -> Result<LatestUpdate, String> {
    let now = portitor_runtime::system::now_secs();
    let mut update = LatestUpdate::Updated;
    if let Some(current) = read_latest(output)
        && current.version != manifest.version
        && current.issued > manifest.issued
    {
        if !bundle::issued_in_the_future(&current.issued, now) {
            return Ok(LatestUpdate::KeptNewer(current.version));
        }
        // connectors refuse a version from the future, so it must not stay
        // the newest (ADR 0043, decision 11)
        update = LatestUpdate::ReplacedFuture {
            version: current.version,
            issued: current.issued,
        };
    }
    let latest = bundle::Latest {
        version: manifest.version.clone(),
    };
    let bytes = serde_json::to_vec(&latest).map_err(|e| e.to_string())?;
    replace_file(output, bundle::LATEST_FILE, &bytes)?;
    Ok(update)
}

/// The manifest of the version that `<output>/latest.json` names; `None`
/// when there is no such file, or it or that manifest cannot be read (the
/// new build then replaces it: the version folder is already written, and
/// a broken pointer must not stop a fix).
fn read_latest(output: &Path) -> Option<Manifest> {
    let bytes = std::fs::read(output.join(bundle::LATEST_FILE)).ok()?;
    let latest = bundle::Latest::parse(&bytes).ok()?;
    let manifest_bytes = std::fs::read(output.join(&latest.version).join(MANIFEST_FILE)).ok()?;
    serde_json::from_slice(&manifest_bytes).ok()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn rdf_xml_is_recognised() {
        assert!(has_rdf_xml_extension("a/b.RDF"));
        assert!(has_rdf_xml_extension("dcat.owl"));
        assert!(has_rdf_xml_extension("x.xml"));
        assert!(!has_rdf_xml_extension("x.ttl"));
        assert!(starts_like_rdf_xml(
            b"\xEF\xBB\xBF  \n<?xml version=\"1.0\"?>"
        ));
        assert!(starts_like_rdf_xml(b"<rdf:RDF xmlns:rdf=\"...\">"));
        assert!(!starts_like_rdf_xml(
            b"@prefix sh: <http://www.w3.org/ns/shacl#> ."
        ));
        assert!(!starts_like_rdf_xml(b"<http://a> <http://b> <http://c> ."));
    }

    #[test]
    fn options_are_read() {
        let args: Vec<OsString> = [
            "--in",
            "i",
            "--out",
            "o",
            "--version",
            "1",
            "--profile",
            "https://p",
            "--authority",
            "did:web:a",
            "--kid",
            "did:web:a#bundle-key",
            "--key",
            "k.pem",
        ]
        .iter()
        .map(OsString::from)
        .collect();
        let options = Options::parse(&args).unwrap();
        assert_eq!(options.version, "1");
        assert_eq!(options.issued, None);
        assert_eq!(options.key, KeyOption::File(PathBuf::from("k.pem")));
        // --openbao-key in place of --key; not both, not neither
        let mut in_openbao = args[..args.len() - 2].to_vec();
        in_openbao.extend([OsString::from("--openbao-key"), OsString::from("bundle")]);
        let options = Options::parse(&in_openbao).unwrap();
        assert_eq!(options.key, KeyOption::OpenBao("bundle".to_owned()));
        let mut both = args.clone();
        both.extend([OsString::from("--openbao-key"), OsString::from("bundle")]);
        assert!(Options::parse(&both).unwrap_err().contains("not both"));
        let neither = Options::parse(&args[..args.len() - 2]).unwrap_err();
        assert!(
            neither.starts_with("--key or --openbao-key is required"),
            "{neither}"
        );
        assert!(Options::parse(&args[..args.len() - 1]).is_err());
        let mut repeated = args.clone();
        repeated.extend([OsString::from("--in"), OsString::from("x")]);
        assert!(Options::parse(&repeated).is_err());
        let mut unknown = args;
        unknown.extend([OsString::from("--force"), OsString::from("x")]);
        assert!(Options::parse(&unknown).is_err());
    }
}
