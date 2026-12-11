//! Model-pack trust boundary: the app's wrapper around the `modelpack`
//! verification crate. The app enumerates a packs folder, VERIFIES every pack
//! before it is trusted, REFUSES to import unsigned/tampered/untrusted/too-new
//! packs, and resolves verified packs into the model dir the transcribe path
//! uses.
//!
//! A model pack is a DIRECTORY containing `manifest.json` + a single
//! `weights.bin` (matching the `modelpack` crate's one-sha256-per-pack model and
//! the `fixtures/modelpack/cases/*` layout, which double as test packs).

use std::collections::BTreeMap;
use std::io::{Read, Seek, Write};
use std::path::{Component, Path, PathBuf};

use modelpack::{compare_semver, verify_model_pack_reader, PublicKey};
use serde::Serialize;
use serde_json::Value;

/// Committed dev/test SPKI key; never the production signing key (release
/// builds reject it, see `vendor_pubkey_pem`).
const DEV_TEST_PUBKEY_SPKI_PEM: &str =
    include_str!("../../../fixtures/modelpack/keys/test-public.spki.pem");

/// The vendor public key this build trusts. `build.rs` makes a release build
/// fail when the value is missing, empty, or equal to the committed test key;
/// the fallback therefore exists only for debug/test builds.
fn vendor_pubkey_pem() -> &'static str {
    option_env!("VENDOR_PUBKEY_SPKI_PEM").unwrap_or(DEV_TEST_PUBKEY_SPKI_PEM)
}

/// Engine versions this build ships, gating `engine_min_version`. Mirrors
/// `fixtures/modelpack/context.json` (`whisper.cpp`, `sherpa-onnx`). NOTE:
/// derive these from the bundled engine crates later rather than hard-coding.
///
/// No `llama.cpp` yet: this build doesn't link it, so a signed LLM pack is
/// listed as "engine not supported by this build" rather than as verified.
/// Add `"llama.cpp" => "0.6.0"` (the version `llama-cpp-sys-2 =0.1.161`
/// vendors, spike S5) when P2 links it.
fn engine_versions() -> BTreeMap<String, String> {
    let mut m = BTreeMap::new();
    m.insert("whisper.cpp".to_string(), "1.7.0".to_string());
    m.insert("sherpa-onnx".to_string(), "2.0.1".to_string());
    m
}

/// The manifest `task` of a language-model pack (a GGUF for llama.cpp).
const LLM_TASK: &str = "llm";
/// The manifest `task` of a transcription pack (ASR models + Silero VAD).
const ASR_TASK: &str = "asr";
/// The manifest `task` of the speaker-detection pack (segmentation + embedding).
const DIARIZATION_TASK: &str = "diarization";

/// The verified/rejected status of a single model pack, surfaced to the UI.
#[derive(Debug, Clone, Serialize)]
pub struct PackStatus {
    /// Pack directory name (stable identifier for the row, even when rejected).
    pub dir: String,
    pub id: String,
    pub version: String,
    pub engine: String,
    pub task: String,
    pub attribution: String,
    pub verified: bool,
    /// Human-readable rejection reason when `verified == false`, else `None`.
    pub reason: Option<String>,
}

impl PackStatus {
    /// A fully-rejected status that could not even surface manifest fields
    /// (e.g. unreadable/garbage `manifest.json`). Fail closed.
    fn rejected(dir: &str, reason: String) -> Self {
        PackStatus {
            dir: dir.to_string(),
            id: String::new(),
            version: String::new(),
            engine: String::new(),
            task: String::new(),
            attribution: String::new(),
            verified: false,
            reason: Some(reason),
        }
    }
}

/// Verify a single pack directory and map the outcome to a [`PackStatus`]. A
/// missing `weights.bin` reads as empty bytes (→ hash-mismatch reject). The
/// weights are hashed as a stream, never read into memory whole (LLM packs are
/// several GB). Never panics on missing/garbage files; every failure is a
/// human-readable `reason`.
pub fn verify_pack_dir(
    dir: &Path,
    pubkey: &PublicKey<'_>,
    engine_versions: &BTreeMap<String, String>,
) -> PackStatus {
    verify_pack_dir_reporting(dir, pubkey, engine_versions, &mut |_| {})
}

/// A reader that reports how many bytes each read returned.
struct Reporting<'a, R> {
    inner: R,
    on_read: &'a mut dyn FnMut(u64),
}

impl<R: Read> Read for Reporting<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        (self.on_read)(n as u64);
        Ok(n)
    }
}

/// [`verify_pack_dir`], calling `on_read` with the number of bytes of
/// `weights.bin` hashed so far, a chunk at a time.
fn verify_pack_dir_reporting(
    dir: &Path,
    pubkey: &PublicKey<'_>,
    engine_versions: &BTreeMap<String, String>,
    on_read: &mut dyn FnMut(u64),
) -> PackStatus {
    let dir_name = dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| dir.to_string_lossy().into_owned());

    let manifest_bytes = match std::fs::read(dir.join("manifest.json")) {
        Ok(b) => b,
        Err(e) => {
            return PackStatus::rejected(&dir_name, format!("cannot read manifest.json: {e}"))
        }
    };
    let manifest_value: Value = match serde_json::from_slice(&manifest_bytes) {
        Ok(v) => v,
        Err(e) => {
            return PackStatus::rejected(&dir_name, format!("manifest.json is not valid JSON: {e}"))
        }
    };

    let outcome = match std::fs::File::open(dir.join("weights.bin")) {
        Ok(weights) => verify_model_pack_reader(
            &manifest_value,
            Reporting { inner: weights, on_read },
            pubkey,
            engine_versions,
        ),
        Err(_) => verify_model_pack_reader(&manifest_value, std::io::empty(), pubkey, engine_versions),
    };

    match outcome {
        Ok(verified) => PackStatus {
            dir: dir_name,
            id: verified.manifest.id,
            version: verified.manifest.version,
            engine: verified.manifest.engine,
            task: verified.manifest.task,
            attribution: verified.attribution,
            verified: true,
            reason: None,
        },
        Err(reason) => {
            // Surface manifest fields when they are structurally present so the
            // UI can show which pack was rejected — but NEVER mark it verified.
            let m = manifest_value.as_object();
            let field = |k: &str| {
                m.and_then(|o| o.get(k))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string()
            };
            PackStatus {
                dir: dir_name,
                id: field("id"),
                version: field("version"),
                engine: field("engine"),
                task: field("task"),
                attribution: field("attribution"),
                verified: false,
                reason: Some(reason),
            }
        }
    }
}

/// Resolve the packs directory: `KINDTECH_PACKS_DIR` env (dev) else the per-user
/// app-data `packs/` dir. The app-data dir is created on demand.
fn packs_dir(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    if let Ok(dir) = std::env::var("KINDTECH_PACKS_DIR") {
        return Ok(PathBuf::from(dir));
    }
    Ok(app_cache_base(app)?.join("packs"))
}

/// The pack folders in `packs_dir`: every folder but hidden ones, such as the
/// `.importing-…` folder an import unpacks into. Empty when there's no such
/// folder yet.
fn pack_dirs(packs_dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(packs_dir) else {
        return Vec::new();
    };
    entries
        .filter_map(|e| e.ok())
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect()
}

/// List + verify every pack in the packs dir. Returns an empty list (not an
/// error) when the dir is absent so a fresh install shows "no packs" cleanly.
#[tauri::command]
pub fn list_model_packs(app: tauri::AppHandle) -> Result<Vec<PackStatus>, String> {
    let dir = packs_dir(&app)?;
    let pubkey = PublicKey::SpkiPem(vendor_pubkey_pem());
    let versions = engine_versions();

    let mut out: Vec<PackStatus> = pack_dirs(&dir)
        .iter()
        .map(|p| verify_pack_dir(p, &pubkey, &versions))
        .collect();
    out.sort_by(|a, b| a.dir.cmp(&b.dir));
    Ok(out)
}

/// The folder to import: `src` itself, or, when `src` has no `manifest.json`
/// and holds exactly one folder that does, that folder. Windows' Extract All
/// unzips a pack one folder deeper than the folder inside the zip.
pub(crate) fn pack_folder_in(src: &Path) -> PathBuf {
    if src.join("manifest.json").is_file() {
        return src.to_path_buf();
    }
    let Ok(entries) = std::fs::read_dir(src) else {
        return src.to_path_buf();
    };
    let mut folders = entries.filter_map(Result::ok).map(|e| e.path()).filter(|p| p.is_dir());
    match (folders.next(), folders.next()) {
        (Some(only), None) if only.join("manifest.json").is_file() => only,
        _ => src.to_path_buf(),
    }
}

/// How far an import has got, as the `pack-import-progress` event reports it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct ImportProgress {
    /// `unpacking`, `checking` (verifying the signature and weights) or
    /// `finishing`.
    pub phase: &'static str,
    /// The whole import's progress, from 0 to 1.
    pub fraction: f64,
}

/// Where unpacking ends and checking begins, as a fraction of the import.
const UNPACK_END: f64 = 0.5;
/// Where checking ends and finishing begins.
const CHECK_END: f64 = 0.95;

/// Verify the chosen pack and, if it's verified, install it into the packs
/// dir, returning its status. `src_dir` is a pack's `.zip`, as the release
/// publishes it (see [`import_pack_zip_in`]), or a pack folder, such as one a
/// browser or Extract All unzipped (see [`pack_folder_in`]). A pack that isn't
/// verified is returned with its reason, and nothing is installed (fail
/// closed). The import reports `pack-import-progress` events.
#[tauri::command]
pub async fn import_model_pack(app: tauri::AppHandle, src_dir: String) -> Result<PackStatus, String> {
    use tauri::Emitter;
    let packs = packs_dir(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        let src = Path::new(&src_dir);
        let pubkey = PublicKey::SpkiPem(vendor_pubkey_pem());
        let versions = engine_versions();
        // One event per percent, not one per chunk read.
        let mut last: Option<(&str, i64)> = None;
        let mut on_progress = |p: ImportProgress| {
            let now = (p.phase, (p.fraction * 100.0) as i64);
            if last != Some(now) {
                last = Some(now);
                let _ = app.emit("pack-import-progress", p);
            }
        };
        if src.is_file() {
            import_pack_zip_in(src, &packs, &pubkey, &versions, &mut on_progress)
        } else {
            import_pack_folder_in(&pack_folder_in(src), &packs, &pubkey, &versions, &mut on_progress)
        }
    })
    .await
    .map_err(|e| format!("the import stopped: {e}"))?
}

/// Verify the pack folder `src`; if verified, copy it into `packs_dir` under
/// its own name, replacing that pack's files if it's already there.
/// `on_progress` hears the check and the copy.
fn import_pack_folder_in(
    src: &Path,
    packs_dir: &Path,
    pubkey: &PublicKey<'_>,
    engine_versions: &BTreeMap<String, String>,
    on_progress: &mut dyn FnMut(ImportProgress),
) -> Result<PackStatus, String> {
    let weights_size = std::fs::metadata(src.join("weights.bin")).map_or(0, |m| m.len()).max(1);
    let mut hashed = 0u64;
    on_progress(ImportProgress { phase: "checking", fraction: 0.0 });
    let status = verify_pack_dir_reporting(src, pubkey, engine_versions, &mut |n| {
        hashed += n;
        let done = (hashed as f64 / weights_size as f64).min(1.0);
        on_progress(ImportProgress { phase: "checking", fraction: CHECK_END * done });
    });
    if !status.verified {
        return Ok(status); // rejected → surface reason, install nothing.
    }

    on_progress(ImportProgress { phase: "finishing", fraction: CHECK_END });
    let name = src
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| "source directory has no name".to_string())?;
    let dest = packs_dir.join(&name);
    std::fs::create_dir_all(&dest)
        .map_err(|e| format!("cannot create packs dir {}: {e}", dest.display()))?;
    for file in ["manifest.json", "weights.bin"] {
        let from = src.join(file);
        if from.exists() {
            std::fs::copy(&from, dest.join(file))
                .map_err(|e| format!("cannot copy {file}: {e}"))?;
        }
    }
    on_progress(ImportProgress { phase: "finishing", fraction: 1.0 });
    Ok(status)
}

/// Where a pack's two files are in its zip.
struct PackEntries {
    /// The top folder holding them, or `None` when they're at the zip's root.
    folder: Option<String>,
    manifest: String,
    weights: String,
}

/// Find the pack in a zip: `manifest.json` with `weights.bin` beside it, at
/// the root or inside one top folder (`build-model-packs.sh` zips a pack's
/// folder). Both entries must stay inside the folder they're unpacked into.
fn pack_entries<R: Read + Seek>(archive: &zip::ZipArchive<R>) -> Result<PackEntries, String> {
    let names: std::collections::HashSet<&str> = archive.file_names().collect();
    let mut found = names.iter().filter_map(|name| {
        let folder = match name.strip_suffix("manifest.json")? {
            "" => None,
            prefix => {
                let folder = prefix.strip_suffix('/')?;
                if folder.is_empty() || folder.contains('/') {
                    return None;
                }
                Some(folder.to_string())
            }
        };
        let prefix = folder.as_ref().map(|f| format!("{f}/")).unwrap_or_default();
        let weights = format!("{prefix}weights.bin");
        names.contains(weights.as_str()).then(|| PackEntries {
            folder,
            manifest: name.to_string(),
            weights,
        })
    });
    let entries = match (found.next(), found.next()) {
        (Some(entries), None) => entries,
        (None, _) => {
            return Err("This file isn't a Folio model pack: it has no manifest.json with weights.bin beside it.".into())
        }
        (Some(_), Some(_)) => return Err("This file holds more than one model pack.".into()),
    };
    if !zip_entry_is_safe(&entries.manifest) || !zip_entry_is_safe(&entries.weights) {
        return Err("This file isn't a safe model pack: its files would unpack outside their folder.".into());
    }
    Ok(entries)
}

/// Stream the zip entry `name` into the new file `to`, calling `on_write` with
/// the bytes written by each chunk. The entry's CRC is checked as it's read.
fn unpack_entry<R: Read + Seek>(
    archive: &mut zip::ZipArchive<R>,
    name: &str,
    to: &Path,
    on_write: &mut dyn FnMut(u64),
) -> Result<(), String> {
    let mut entry = archive
        .by_name(name)
        .map_err(|e| format!("reading {name} in the zip: {e}"))?;
    let mut out =
        std::fs::File::create(to).map_err(|e| format!("writing {}: {e}", to.display()))?;
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = match entry.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(format!("unpacking {name}: {e}")),
        };
        out.write_all(&buf[..n])
            .map_err(|e| format!("writing {}: {e}", to.display()))?;
        on_write(n as u64);
    }
    out.flush().map_err(|e| format!("writing {}: {e}", to.display()))
}

/// Import a pack from its release `.zip`, with nothing to unzip first. Finds
/// the pack in the zip (see [`pack_entries`]), unpacks its two files into the
/// staging folder `packs_dir/.importing-<name>`, and verifies them there.
/// Verified: the staging folder is renamed to `packs_dir/<name>`, or its files
/// replace that pack's when it's already installed, and the verified status is
/// returned. Rejected: the staging folder is deleted and the rejected status
/// returned (fail closed). `<name>` is the zip's top folder, else the zip's
/// file name without `.zip`. `on_progress` hears each step.
pub fn import_pack_zip_in(
    zip: &Path,
    packs_dir: &Path,
    pubkey: &PublicKey<'_>,
    engine_versions: &BTreeMap<String, String>,
    on_progress: &mut dyn FnMut(ImportProgress),
) -> Result<PackStatus, String> {
    let file = std::fs::File::open(zip).map_err(|e| format!("Folio couldn't open the file: {e}"))?;
    let mut archive = zip::ZipArchive::new(std::io::BufReader::new(file))
        .map_err(|e| format!("This file isn't a .zip Folio can read: {e}"))?;
    let entries = pack_entries(&archive)?;
    let stem = zip.file_stem().map(|s| s.to_string_lossy().into_owned());
    let name = entries
        .folder
        .clone()
        .or(stem)
        .filter(|n| matches!(Path::new(n).components().collect::<Vec<_>>()[..], [Component::Normal(_)]))
        .ok_or_else(|| "This file's name can't be a pack's name.".to_string())?;

    let staging = packs_dir.join(format!(".importing-{name}"));
    let _ = std::fs::remove_dir_all(&staging); // left by an import that stopped
    std::fs::create_dir_all(&staging)
        .map_err(|e| format!("cannot create {}: {e}", staging.display()))?;
    let unpacked = unpack_and_verify(&mut archive, &entries, &staging, pubkey, engine_versions, on_progress);
    let status = match unpacked {
        Ok(status) if status.verified => status,
        other => {
            let _ = std::fs::remove_dir_all(&staging);
            return other.map(|status| PackStatus { dir: name, ..status });
        }
    };

    on_progress(ImportProgress { phase: "finishing", fraction: CHECK_END });
    let dest = packs_dir.join(&name);
    let installed = if dest.is_dir() {
        ["manifest.json", "weights.bin"]
            .iter()
            .try_for_each(|file| rename_retrying(&staging.join(file), &dest.join(file)))
            .and_then(|()| std::fs::remove_dir_all(&staging))
    } else {
        rename_retrying(&staging, &dest)
    };
    if let Err(e) = installed {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(format!("cannot install the pack into {}: {e}", dest.display()));
    }
    on_progress(ImportProgress { phase: "finishing", fraction: 1.0 });
    Ok(PackStatus { dir: name, ..status })
}

/// `std::fs::rename`, tried a few times over about two seconds: on Windows an
/// antivirus scan of a file just written can hold it open, and the rename
/// fails until it lets go.
fn rename_retrying(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut tries = 0;
    loop {
        match std::fs::rename(from, to) {
            Err(e) if tries < 8 && e.kind() == std::io::ErrorKind::PermissionDenied => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
            done => return done,
        }
    }
}

/// Unpack the pack's two files from `archive` into `staging` and verify them.
fn unpack_and_verify<R: Read + Seek>(
    archive: &mut zip::ZipArchive<R>,
    entries: &PackEntries,
    staging: &Path,
    pubkey: &PublicKey<'_>,
    engine_versions: &BTreeMap<String, String>,
    on_progress: &mut dyn FnMut(ImportProgress),
) -> Result<PackStatus, String> {
    let size = |archive: &mut zip::ZipArchive<R>, name: &str| {
        archive.by_name(name).map(|e| e.size()).unwrap_or(0)
    };
    let weights_size = size(archive, &entries.weights).max(1);
    let total = (size(archive, &entries.manifest) + weights_size).max(1);
    let mut written = 0u64;
    on_progress(ImportProgress { phase: "unpacking", fraction: 0.0 });
    for (name, file) in [(&entries.manifest, "manifest.json"), (&entries.weights, "weights.bin")] {
        unpack_entry(archive, name, &staging.join(file), &mut |n| {
            written += n;
            let done = (written as f64 / total as f64).min(1.0);
            on_progress(ImportProgress { phase: "unpacking", fraction: UNPACK_END * done });
        })?;
    }

    let mut hashed = 0u64;
    on_progress(ImportProgress { phase: "checking", fraction: UNPACK_END });
    Ok(verify_pack_dir_reporting(staging, pubkey, engine_versions, &mut |n| {
        hashed += n;
        let done = (hashed as f64 / weights_size as f64).min(1.0);
        on_progress(ImportProgress {
            phase: "checking",
            fraction: UNPACK_END + (CHECK_END - UNPACK_END) * done,
        });
    }))
}

/// A model pack found in the Downloads folder: its `.zip`, or a folder it was
/// unzipped into.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadedPack {
    /// The zip's or folder's name, such as `asr-parakeet-tdt-0.6b-v2.zip`.
    pub name: String,
    /// What to import: the zip, or the folder in Downloads.
    pub path: String,
    /// Whether it's an unzipped folder rather than a `.zip`.
    pub folder: bool,
    /// In bytes: the zip's size, or the size of the folder's pack files.
    pub size: u64,
    /// When it last changed, in milliseconds since the Unix epoch. For an
    /// unzipped folder that's often the archive's date, not the download's.
    pub modified_ms: u64,
    /// The pack's manifest `id` and `task`, read without verifying the pack.
    pub id: String,
    pub task: String,
    /// Whether a pack with this exact manifest is already installed.
    pub installed: bool,
}

/// The largest `manifest.json` read while looking for packs.
const MAX_MANIFEST_BYTES: u64 = 64 * 1024;

/// The manifest of the pack in the zip at `path`, read from the zip's file
/// list and its small `manifest.json` only. `None` when it isn't a pack.
fn zip_manifest(path: &Path) -> Option<Value> {
    let file = std::fs::File::open(path).ok()?;
    let mut archive = zip::ZipArchive::new(std::io::BufReader::new(file)).ok()?;
    let entries = pack_entries(&archive).ok()?;
    let entry = archive.by_name(&entries.manifest).ok()?;
    if entry.size() > MAX_MANIFEST_BYTES {
        return None;
    }
    let mut bytes = Vec::new();
    entry.take(MAX_MANIFEST_BYTES).read_to_end(&mut bytes).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// The manifest of the pack in the folder `dir`, or in the one folder it holds
/// (see [`pack_folder_in`]), and the size of the pack's two files. `None` when
/// it holds no `manifest.json` with `weights.bin` beside it.
fn folder_manifest(dir: &Path) -> Option<(Value, u64)> {
    let pack = pack_folder_in(dir);
    let manifest = std::fs::metadata(pack.join("manifest.json")).ok()?;
    let weights = std::fs::metadata(pack.join("weights.bin")).ok()?;
    if !manifest.is_file() || !weights.is_file() || manifest.len() > MAX_MANIFEST_BYTES {
        return None;
    }
    let value = serde_json::from_slice(&std::fs::read(pack.join("manifest.json")).ok()?).ok()?;
    Some((value, manifest.len() + weights.len()))
}

/// Every model pack at the top level of `downloads`, newest first: each pack
/// `.zip`, and each folder a pack was unzipped into (by a browser such as
/// Safari, or Windows' Extract All), saying whether each is already installed
/// in `packs_dir`. Other zips, such as a `folio-diagnostics…zip`, other
/// folders and other files are left out. Only file lists and manifests are
/// read, not verified: an import verifies.
pub fn find_downloaded_packs_in(downloads: &Path, packs_dir: &Path) -> Vec<DownloadedPack> {
    let installed: Vec<Value> = pack_dirs(packs_dir)
        .iter()
        .filter_map(|dir| std::fs::read(dir.join("manifest.json")).ok())
        .filter_map(|bytes| serde_json::from_slice(&bytes).ok())
        .collect();
    let Ok(entries) = std::fs::read_dir(downloads) else {
        return Vec::new();
    };
    let mut found: Vec<DownloadedPack> = entries
        .filter_map(|e| e.ok())
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .map(|e| e.path())
        .filter_map(|path| {
            let meta = std::fs::metadata(&path).ok()?;
            let is_zip = meta.is_file()
                && path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("zip"));
            let (manifest, size) = if is_zip {
                (zip_manifest(&path)?, meta.len())
            } else if meta.is_dir() {
                folder_manifest(&path)?
            } else {
                return None;
            };
            let field = |k: &str| manifest.get(k).and_then(Value::as_str).unwrap_or("").to_string();
            let (id, task) = (field("id"), field("task"));
            if id.is_empty() {
                return None;
            }
            let modified_ms = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_millis() as u64);
            Some(DownloadedPack {
                name: path.file_name()?.to_string_lossy().into_owned(),
                path: path.to_string_lossy().into_owned(),
                folder: !is_zip,
                size,
                modified_ms,
                id,
                task,
                installed: installed.contains(&manifest),
            })
        })
        .collect();
    found.sort_by(|a, b| b.modified_ms.cmp(&a.modified_ms).then(a.name.cmp(&b.name)));
    found
}

/// The folder to look in for packs: `KINDTECH_DOWNLOADS_DIR` env (dev/test)
/// else the user's Downloads folder.
fn downloads_dir(app: &tauri::AppHandle) -> Option<PathBuf> {
    use tauri::Manager;
    if let Ok(dir) = std::env::var("KINDTECH_DOWNLOADS_DIR") {
        return Some(PathBuf::from(dir));
    }
    app.path().download_dir().ok()
}

/// The model packs in the Downloads folder (see [`find_downloaded_packs_in`]).
/// Empty when there's no Downloads folder.
#[tauri::command]
pub async fn find_downloaded_packs(app: tauri::AppHandle) -> Result<Vec<DownloadedPack>, String> {
    let Some(downloads) = downloads_dir(&app) else {
        return Ok(Vec::new());
    };
    let packs = packs_dir(&app)?;
    tauri::async_runtime::spawn_blocking(move || find_downloaded_packs_in(&downloads, &packs))
        .await
        .map_err(|e| format!("looking in Downloads stopped: {e}"))
}

// --- verified-pack resolver -----------------------------------------------

/// True iff `name` (a zip entry path) stays within the extraction root: no
/// absolute paths, no `..` components, no root/prefix components. Defends
/// against zip path-traversal ("zip slip") regardless of `ZipArchive::extract`'s
/// own sanitization.
fn zip_entry_is_safe(name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    let p = Path::new(name);
    p.components().all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
}

/// Extract every file entry of the zip at `weights` into `dest`, creating
/// parent dirs and skipping entries whose path would escape `dest`. Entries are
/// streamed to disk, so a multi-GB GGUF never sits in memory.
fn extract_zip_into(weights: &Path, dest: &Path) -> Result<(), String> {
    let file = std::fs::File::open(weights)
        .map_err(|e| format!("opening {}: {e}", weights.display()))?;
    let mut archive = zip::ZipArchive::new(std::io::BufReader::new(file))
        .map_err(|e| format!("weights.bin is not a valid zip: {e}"))?;
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("reading zip entry {i}: {e}"))?;
        // enclosed_name() is None for unsafe paths — skip those.
        let rel = match entry.enclosed_name() {
            Some(p) => p.to_path_buf(),
            None => {
                continue;
            }
        };
        let rel_str = rel.to_string_lossy();
        if !zip_entry_is_safe(&rel_str) {
            continue; // belt-and-braces traversal guard
        }
        let out_path = dest.join(&rel);
        if entry.is_dir() {
            std::fs::create_dir_all(&out_path)
                .map_err(|e| format!("creating dir {}: {e}", out_path.display()))?;
            continue;
        }
        if let Some(parent) = out_path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("creating dir {}: {e}", parent.display()))?;
        }
        let mut out = std::fs::File::create(&out_path)
            .map_err(|e| format!("writing {}: {e}", out_path.display()))?;
        std::io::copy(&mut entry, &mut out)
            .map_err(|e| format!("extracting zip entry {rel_str}: {e}"))?;
    }
    Ok(())
}

/// The `sha256` string of the (already verified) manifest in `dir`.
fn manifest_sha256(dir: &Path) -> Result<String, String> {
    let bytes = std::fs::read(dir.join("manifest.json"))
        .map_err(|e| format!("reading {}: {e}", dir.join("manifest.json").display()))?;
    let value: Value = serde_json::from_slice(&bytes)
        .map_err(|e| format!("parsing {}: {e}", dir.join("manifest.json").display()))?;
    value
        .get("sha256")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| format!("manifest in {} has no sha256", dir.display()))
}

/// The `task` a pack's manifest declares, read WITHOUT verifying it. Used only to
/// skip packs a resolver could never use before hashing their weights (a
/// multi-GB LLM pack takes seconds); every pack a resolver keeps is still fully
/// verified, so a forged `task` can only make a pack be skipped.
fn declared_task(dir: &Path) -> Option<String> {
    let bytes = std::fs::read(dir.join("manifest.json")).ok()?;
    let value: Value = serde_json::from_slice(&bytes).ok()?;
    value.get("task").and_then(Value::as_str).map(str::to_string)
}

/// Verify every pack directory in `packs_dir` that declares `task`, returning
/// the verified ones, newest first: highest version, ties going to the last
/// directory name. Packs with an unreadable manifest are still verified (and so
/// rejected).
fn verified_packs(
    packs_dir: &Path,
    pubkey: &PublicKey<'_>,
    engine_versions: &BTreeMap<String, String>,
    task: &str,
) -> Vec<(PathBuf, PackStatus)> {
    let mut out: Vec<(PathBuf, PackStatus)> = pack_dirs(packs_dir)
        .into_iter()
        .filter(|p| declared_task(p).is_none_or(|t| t == task))
        .map(|p| {
            let status = verify_pack_dir(&p, pubkey, engine_versions);
            (p, status)
        })
        .filter(|(_, status)| status.verified && status.task == task)
        .collect();
    out.sort_by(|a, b| compare_semver(&b.1.version, &a.1.version).then(b.0.cmp(&a.0)));
    out
}

/// True iff the zip at `weights` lists every one of `files`. Reads only the
/// zip's directory, so choosing a pack never unpacks the others.
fn zip_lists(weights: &Path, files: &[String]) -> bool {
    let Ok(file) = std::fs::File::open(weights) else {
        return false;
    };
    let Ok(archive) = zip::ZipArchive::new(std::io::BufReader::new(file)) else {
        return false;
    };
    let names: std::collections::HashSet<&str> = archive.file_names().collect();
    files.iter().all(|f| names.contains(f.as_str()))
}

/// `pack` unpacked into its own content-addressed cache folder,
/// `cache_base/verified-models/<prefix>-<manifest sha256>/`. A `.complete`
/// marker skips the unpack on later runs; a partial folder from an interrupted
/// run is cleared first.
fn unpacked(pack: &Path, cache_base: &Path, prefix: &str) -> Result<PathBuf, String> {
    let dest = cache_base
        .join("verified-models")
        .join(format!("{prefix}-{}", manifest_sha256(pack)?));
    let complete_marker = dest.join(".complete");
    if complete_marker.exists() {
        return Ok(dest);
    }
    if dest.exists() {
        std::fs::remove_dir_all(&dest)
            .map_err(|e| format!("clearing partial cache {}: {e}", dest.display()))?;
    }
    std::fs::create_dir_all(&dest)
        .map_err(|e| format!("creating cache dir {}: {e}", dest.display()))?;
    extract_zip_into(&pack.join("weights.bin"), &dest)?;
    std::fs::write(&complete_marker, b"")
        .map_err(|e| format!("writing completion marker {}: {e}", complete_marker.display()))?;
    Ok(dest)
}

/// The verified speech pack `pack`, unpacked (see [`unpacked`]) into
/// `verified-models/pack-<manifest sha256>/` and checked to hold every one of
/// `files`.
fn unpacked_speech_pack(pack: &Path, cache_base: &Path, files: &[String]) -> Result<PathBuf, String> {
    let dest = unpacked(pack, cache_base, "pack")?;
    let missing: Vec<&String> = files.iter().filter(|rel| !dest.join(rel).exists()).collect();
    if !missing.is_empty() {
        return Err(format!("verified pack {} is missing {missing:?}", pack.display()));
    }
    Ok(dest)
}

/// Remove the folders of the old layout, where every verified speech pack was
/// unpacked into one shared folder named by a 64-hex hash of the whole set.
/// Best effort: nothing uses them any more.
fn remove_old_shared_caches(cache_base: &Path) {
    let Ok(entries) = std::fs::read_dir(cache_base.join("verified-models")) else {
        return;
    };
    for entry in entries.filter_map(|e| e.ok()) {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.len() == 64 && name.bytes().all(|b| b.is_ascii_hexdigit()) && entry.path().is_dir() {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// Verified transcription-pack resolver. Enumerates `packs_dir`, VERIFIES every
/// `task: "asr"` pack, picks one holding every model file the engine requires
/// for `asr_model` (each ASR pack carries Silero VAD too), newest first, and
/// unpacks only that pack into its own cache folder (see [`unpacked_speech_pack`]). Fails closed: no
/// verified pack, or none providing the required files, is an `Err`. Other
/// packs, the speaker-detection pack included, are never unpacked here, so one
/// that fails to unpack can't stop transcription (#38).
///
/// Also removes the old shared cache folders (see [`remove_old_shared_caches`]).
pub fn resolve_verified_models_dir_in(
    packs_dir: &Path,
    cache_base: &Path,
    pubkey: &PublicKey<'_>,
    engine_versions: &BTreeMap<String, String>,
    asr_model: engine::AsrModel,
) -> Result<PathBuf, String> {
    remove_old_shared_caches(cache_base);
    let files = engine::transcription_model_files(asr_model);
    let packs = verified_packs(packs_dir, pubkey, engine_versions, ASR_TASK);
    if packs.is_empty() {
        return Err(format!("no verified model pack found in {}", packs_dir.display()));
    }
    // The zip's directory names its files, so this unpacks nothing.
    let (pack, _) = packs
        .into_iter()
        .find(|(dir, _)| zip_lists(&dir.join("weights.bin"), &files))
        .ok_or_else(|| format!("no verified pack provides the required model file(s): {files:?}"))?;
    unpacked_speech_pack(&pack, cache_base, &files)
}

/// AppHandle wrapper around [`resolve_verified_models_dir_in`].
pub fn resolve_verified_models_dir(
    app: &tauri::AppHandle,
    asr_model: engine::AsrModel,
) -> Result<PathBuf, String> {
    with_installed(app, |packs, cache, key, versions| {
        resolve_verified_models_dir_in(packs, cache, key, versions, asr_model)
    })
}

/// Verified speaker-detection-pack resolver: the newest verified
/// `task: "diarization"` pack, unpacked on its own (see
/// [`unpacked_speech_pack`]) and checked to hold [`engine::speaker_model_files`].
/// `Ok(None)` when no verified speaker pack is installed; `Err` when it can't be
/// unpacked or lacks those files.
pub fn resolve_verified_speaker_dir_in(
    packs_dir: &Path,
    cache_base: &Path,
    pubkey: &PublicKey<'_>,
    engine_versions: &BTreeMap<String, String>,
) -> Result<Option<PathBuf>, String> {
    let newest = verified_packs(packs_dir, pubkey, engine_versions, DIARIZATION_TASK).into_iter().next();
    newest
        .map(|(pack, _)| unpacked_speech_pack(&pack, cache_base, &engine::speaker_model_files()))
        .transpose()
}

/// AppHandle wrapper around [`resolve_verified_speaker_dir_in`].
pub fn resolve_verified_speaker_dir(app: &tauri::AppHandle) -> Result<Option<PathBuf>, String> {
    with_installed(app, resolve_verified_speaker_dir_in)
}

/// The per-user data dir: where packs are installed and unpacked.
fn app_cache_base(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    crate::library::data_dir(app)
}

/// Run a `_in` resolver against this app's packs folder, cache folder, trusted
/// vendor key and engine versions.
fn with_installed<T>(
    app: &tauri::AppHandle,
    resolve: impl FnOnce(&Path, &Path, &PublicKey<'_>, &BTreeMap<String, String>) -> Result<T, String>,
) -> Result<T, String> {
    let packs = packs_dir(app)?;
    let cache_base = app_cache_base(app)?;
    resolve(&packs, &cache_base, &PublicKey::SpkiPem(vendor_pubkey_pem()), &engine_versions())
}

/// Verified LLM-pack resolver. Enumerates `packs_dir`, VERIFIES every pack, and
/// takes the verified `task: "llm"` pack with the highest version (ties: last
/// directory name). Its `weights.bin` zip is streamed into
/// `cache_base/verified-models/llm-<sha256>/` (skipped when the `.complete`
/// marker is there) and the path of the single `.gguf` file inside is returned.
/// Fails closed: no verified LLM pack, a pack that is not a zip, or a pack
/// without exactly one top-level `.gguf` is an `Err`. Speech packs are never
/// returned, whatever files they hold.
#[allow(dead_code)] // Spike S5: not called by the app yet; P2 (local notes) will use it.
pub fn resolve_verified_llm_in(
    packs_dir: &Path,
    cache_base: &Path,
    pubkey: &PublicKey<'_>,
    engine_versions: &BTreeMap<String, String>,
) -> Result<PathBuf, String> {
    let newest = verified_packs(packs_dir, pubkey, engine_versions, LLM_TASK).into_iter().next();
    let Some((dir, status)) = newest else {
        return Err(format!(
            "no verified LLM model pack found in {}",
            packs_dir.display()
        ));
    };

    let dest = unpacked(&dir, cache_base, "llm")?;

    let ggufs: Vec<PathBuf> = std::fs::read_dir(&dest)
        .map_err(|e| format!("reading cache dir {}: {e}", dest.display()))?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("gguf"))
        })
        .collect();
    match ggufs.as_slice() {
        [gguf] => Ok(gguf.clone()),
        [] => Err(format!("verified LLM pack {} holds no .gguf file", status.id)),
        _ => Err(format!(
            "verified LLM pack {} holds more than one .gguf file",
            status.id
        )),
    }
}

/// AppHandle wrapper around [`resolve_verified_llm_in`].
#[allow(dead_code)] // Spike S5: not called by the app yet; P2 (local notes) will use it.
pub fn resolve_verified_llm(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    with_installed(app, resolve_verified_llm_in)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::fs;

    fn repo_root() -> PathBuf {
        // CARGO_MANIFEST_DIR = <repo>/app/src-tauri
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .expect("app/src-tauri has a repo-root grandparent")
            .to_path_buf()
    }

    pub(crate) fn fixtures_context() -> (String, BTreeMap<String, String>) {
        let fixtures = repo_root().join("fixtures/modelpack");
        let v: Value =
            serde_json::from_str(&fs::read_to_string(fixtures.join("context.json")).unwrap())
                .unwrap();
        let pem = v["pubkeySpkiPem"].as_str().unwrap().to_string();
        let mut versions = BTreeMap::new();
        for (k, val) in v["engineVersions"].as_object().unwrap() {
            versions.insert(k.clone(), val.as_str().unwrap().to_string());
        }
        (pem, versions)
    }

    /// `verify_pack_dir` over the fixture cases agrees with each case's
    /// `expected.json` — the app's folder-reading wrapper reaches the SAME
    /// verified/rejected outcomes as the cross-language conformance suite.
    #[test]
    fn verify_pack_dir_agrees_with_fixtures() {
        let (pem, versions) = fixtures_context();
        let pubkey = PublicKey::SpkiPem(&pem);
        let cases = repo_root().join("fixtures/modelpack/cases");

        let mut names: Vec<String> = fs::read_dir(&cases)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.path().is_dir())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert!(!names.is_empty(), "expected fixture cases");

        for name in &names {
            let dir = cases.join(name);
            let expected: Value =
                serde_json::from_str(&fs::read_to_string(dir.join("expected.json")).unwrap())
                    .unwrap();
            let outcome = expected["outcome"].as_str().unwrap();

            let status = verify_pack_dir(&dir, &pubkey, &versions);

            match outcome {
                "ok" => {
                    assert!(
                        status.verified,
                        "case {name}: expected verified, got reason {:?}",
                        status.reason
                    );
                    assert!(status.reason.is_none());
                    // Verified packs surface their manifest fields.
                    assert!(!status.id.is_empty(), "case {name}: missing id");
                    assert!(!status.attribution.is_empty(), "case {name}: missing attribution");
                }
                "reject" => {
                    assert!(!status.verified, "case {name}: expected reject, got verified");
                    let reason = status.reason.expect("reject must carry a reason");
                    if let Some(needle) = expected["reasonContains"].as_str() {
                        assert!(
                            reason.contains(needle),
                            "case {name}: reason {reason:?} does not contain {needle:?}"
                        );
                    }
                }
                other => panic!("case {name}: unknown expected outcome {other:?}"),
            }
        }
    }

    /// Missing manifest.json fails closed with a reason and never panics.
    #[test]
    fn missing_manifest_fails_closed() {
        let (pem, versions) = fixtures_context();
        let pubkey = PublicKey::SpkiPem(&pem);
        let tmp = std::env::temp_dir().join("podcast-packs-test-empty");
        let _ = fs::create_dir_all(&tmp);
        let status = verify_pack_dir(&tmp, &pubkey, &versions);
        assert!(!status.verified);
        assert!(status.reason.unwrap().contains("manifest.json"));
    }

    /// A valid manifest with a MISSING weights.bin rejects on the hash mismatch
    /// (empty bytes), never crashes — fail closed.
    #[test]
    fn missing_weights_rejects_on_hash() {
        let (pem, versions) = fixtures_context();
        let pubkey = PublicKey::SpkiPem(&pem);
        let tmp = std::env::temp_dir().join("podcast-packs-test-noweights");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let valid_manifest =
            repo_root().join("fixtures/modelpack/cases/valid/manifest.json");
        fs::copy(&valid_manifest, tmp.join("manifest.json")).unwrap();
        let status = verify_pack_dir(&tmp, &pubkey, &versions);
        assert!(!status.verified);
        assert!(status.reason.unwrap().contains("weights hash mismatch"));
    }

    /// Windows' Extract All puts the pack one folder deeper: choosing the
    /// folder it made must still find the pack.
    #[test]
    fn a_folder_holding_only_the_pack_folder_gives_the_pack_folder() {
        let outer = unique_tmp("extract-all").join("asr-parakeet-tdt-0.6b-v2");
        let inner = outer.join("asr-parakeet-tdt-0.6b-v2");
        fs::create_dir_all(&inner).unwrap();
        fs::write(inner.join("manifest.json"), "{}").unwrap();
        fs::write(inner.join("weights.bin"), "").unwrap();
        assert_eq!(pack_folder_in(&outer), inner);
    }

    #[test]
    fn a_folder_holding_the_pack_gives_itself() {
        let dir = unique_tmp("pack-itself").join("asr-parakeet-tdt-0.6b-v2");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("manifest.json"), "{}").unwrap();
        fs::write(dir.join("weights.bin"), "").unwrap();
        assert_eq!(pack_folder_in(&dir), dir);
    }

    pub(crate) fn unique_tmp(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "podcast-resolver-{tag}-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    /// POSITIVE: the committed `asr-small-en` fixture pack verifies, extracts,
    /// and provides every file `engine::required_model_files(SmallEn, false)`
    /// needs. A second call reuses the `.complete` marker (idempotent).
    #[test]
    fn resolve_verified_models_dir_in_extracts_committed_fixture_pack() {
        let (pem, versions) = fixtures_context();
        let pubkey = PublicKey::SpkiPem(&pem);
        let packs = repo_root().join("fixtures/modelpack/packs");
        let cache_base = unique_tmp("ok");
        let _ = fs::remove_dir_all(&cache_base);

        let dir = resolve_verified_models_dir_in(
            &packs,
            &cache_base,
            &pubkey,
            &versions,
            engine::AsrModel::SmallEn,
        )
        .expect("committed verified pack must resolve");

        for rel in engine::required_model_files(engine::AsrModel::SmallEn, false) {
            assert!(
                dir.join(&rel).exists(),
                "required file {rel} missing under {}",
                dir.display()
            );
        }
        assert!(dir.join(".complete").exists(), ".complete marker must exist");

        // Second call is idempotent: same dir, reuses the marker.
        let dir2 = resolve_verified_models_dir_in(
            &packs,
            &cache_base,
            &pubkey,
            &versions,
            engine::AsrModel::SmallEn,
        )
        .expect("second resolve must succeed");
        assert_eq!(dir, dir2, "resolver must be deterministic / idempotent");

        let _ = fs::remove_dir_all(&cache_base);
    }

    /// FAIL-CLOSED: a packs dir holding only the `unsigned` fixture case (which
    /// the verifier rejects) yields no verified pack → `Err`.
    #[test]
    fn resolve_verified_models_dir_in_fails_closed_when_no_verified_pack() {
        let (pem, versions) = fixtures_context();
        let pubkey = PublicKey::SpkiPem(&pem);

        let packs = unique_tmp("unsigned-packs");
        let _ = fs::remove_dir_all(&packs);
        let dest = packs.join("unsigned");
        fs::create_dir_all(&dest).unwrap();
        let src = repo_root().join("fixtures/modelpack/cases/unsigned");
        for file in ["manifest.json", "weights.bin"] {
            let from = src.join(file);
            if from.exists() {
                fs::copy(&from, dest.join(file)).unwrap();
            }
        }
        let cache_base = unique_tmp("unsigned-cache");

        let err = resolve_verified_models_dir_in(
            &packs,
            &cache_base,
            &pubkey,
            &versions,
            engine::AsrModel::SmallEn,
        )
        .expect_err("an unsigned pack must not be trusted");
        assert!(
            err.contains("no verified model pack found"),
            "expected no-verified-pack error, got: {err}"
        );

        let _ = fs::remove_dir_all(&packs);
        let _ = fs::remove_dir_all(&cache_base);
    }

    /// A zip holding `files` (path, bytes), stored uncompressed.
    fn zip_of(files: &[(&str, &[u8])]) -> Vec<u8> {
        use std::io::Write;
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let stored = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for (name, bytes) in files {
            zip.start_file(*name, stored).unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    /// Write `packs/<name>/` as a pack of `weights`, signed with the committed
    /// test key, declaring `task`.
    fn signed_pack(packs: &Path, name: &str, task: &str, weights: &[u8]) -> PathBuf {
        use base64::Engine as _;
        use ed25519_dalek::pkcs8::DecodePrivateKey;
        use ed25519_dalek::Signer as _;
        let pem =
            fs::read_to_string(repo_root().join("fixtures/modelpack/keys/test-private.pkcs8.pem"))
                .unwrap();
        let key = ed25519_dalek::SigningKey::from_pkcs8_pem(&pem).unwrap();
        let manifest = modelpack::Manifest {
            attribution: "Test pack".into(),
            engine: "sherpa-onnx".into(),
            engine_min_version: "1.13.2".into(),
            id: format!("test/{name}"),
            license: "MIT".into(),
            sha256: modelpack::sha256_hex_reader(weights).unwrap(),
            task: task.into(),
            version: "1.0.0".into(),
            signature: String::new(),
        };
        let signature = key.sign(&modelpack::canonicalize(&manifest));
        // `signature` is left out of the serialized manifest; add it back.
        let mut json = serde_json::to_value(&manifest).unwrap();
        json["signature"] =
            base64::engine::general_purpose::STANDARD.encode(signature.to_bytes()).into();
        let dir = packs.join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("weights.bin"), weights).unwrap();
        fs::write(dir.join("manifest.json"), json.to_string()).unwrap();
        dir
    }

    /// A release-style zip at `zip`: the top folder `name/` holding the signed
    /// pack's `manifest.json`, and `weights` as its `weights.bin`.
    fn release_zip(zip: &Path, name: &str, pack: &Path, weights: &[u8]) {
        let manifest = fs::read(pack.join("manifest.json")).unwrap();
        fs::create_dir_all(zip.parent().unwrap()).unwrap();
        let manifest_entry = format!("{name}/manifest.json");
        let weights_entry = format!("{name}/weights.bin");
        fs::write(zip, zip_of(&[(&manifest_entry, &manifest), (&weights_entry, weights)])).unwrap();
    }

    /// The names in `dir`, sorted; empty when `dir` doesn't exist.
    fn names_in(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .map(|entries| {
                entries
                    .filter_map(|e| e.ok())
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }

    #[test]
    fn a_release_zip_of_a_signed_pack_installs_verified() {
        let (pem, versions) = fixtures_context();
        let pubkey = PublicKey::SpkiPem(&pem);
        let tmp = unique_tmp("zip-import");
        let pack = signed_pack(&tmp.join("built"), "asr-test", "asr", b"model weights");
        let zip = tmp.join("Downloads/asr-test.zip");
        release_zip(&zip, "asr-test", &pack, b"model weights");
        let packs = tmp.join("packs");

        let status = import_pack_zip_in(&zip, &packs, &pubkey, &versions, &mut |_| {})
            .expect("the zip must import");

        assert!(status.verified, "got reason {:?}", status.reason);
        assert_eq!(status.dir, "asr-test");
        assert_eq!(names_in(&packs), ["asr-test"]);
        assert_eq!(names_in(&packs.join("asr-test")), ["manifest.json", "weights.bin"]);
        assert!(verify_pack_dir(&packs.join("asr-test"), &pubkey, &versions).verified);
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn a_zip_with_tampered_weights_is_rejected_and_leaves_nothing_in_packs() {
        let (pem, versions) = fixtures_context();
        let pubkey = PublicKey::SpkiPem(&pem);
        let tmp = unique_tmp("zip-import-tampered");
        let pack = signed_pack(&tmp.join("built"), "asr-test", "asr", b"model weights");
        let zip = tmp.join("Downloads/asr-test.zip");
        release_zip(&zip, "asr-test", &pack, b"model weightz");
        let packs = tmp.join("packs");

        let status = import_pack_zip_in(&zip, &packs, &pubkey, &versions, &mut |_| {})
            .expect("a tampered pack is rejected, not an error");

        assert!(!status.verified);
        let reason = status.reason.expect("a rejected pack says why");
        assert!(reason.contains("weights hash mismatch"), "got: {reason}");
        assert!(names_in(&packs).is_empty(), "left behind: {:?}", names_in(&packs));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn a_zip_whose_pack_escapes_its_folder_is_refused() {
        let (pem, versions) = fixtures_context();
        let pubkey = PublicKey::SpkiPem(&pem);
        let tmp = unique_tmp("zip-import-escape");
        let pack = signed_pack(&tmp.join("built"), "asr-test", "asr", b"model weights");
        let zip = tmp.join("Downloads/asr-test.zip");
        release_zip(&zip, "..", &pack, b"model weights");
        let packs = tmp.join("packs");

        let err = import_pack_zip_in(&zip, &packs, &pubkey, &versions, &mut |_| {})
            .expect_err("an entry outside its folder must be refused");

        assert_eq!(
            err,
            "This file isn't a safe model pack: its files would unpack outside their folder."
        );
        assert!(names_in(&packs).is_empty());
        assert_eq!(names_in(&tmp), ["Downloads", "built"]);
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn find_downloaded_packs_in_finds_the_pack_zip_and_ignores_other_files() {
        let tmp = unique_tmp("find-pack-zips");
        let pack = signed_pack(&tmp.join("built"), "asr-test", "asr", b"model weights");
        let downloads = tmp.join("Downloads");
        release_zip(&downloads.join("asr-test.zip"), "asr-test", &pack, b"model weights");
        let diagnostics: &[(&str, &[u8])] = &[
            ("folio-diagnostics/report.txt", b"Folio 0.3.0"),
            ("folio-diagnostics/system.json", b"{}"),
        ];
        fs::write(downloads.join("folio-diagnostics.zip"), zip_of(diagnostics)).unwrap();
        fs::write(downloads.join("notes.txt"), b"not a zip").unwrap();
        fs::create_dir_all(downloads.join("asr-test")).unwrap();

        let packs = find_downloaded_packs_in(&downloads, &tmp.join("packs"));

        let found: Vec<(&str, &str, &str, bool)> = packs
            .iter()
            .map(|p| (p.name.as_str(), p.id.as_str(), p.task.as_str(), p.installed))
            .collect();
        assert_eq!(found, [("asr-test.zip", "test/asr-test", "asr", false)]);
        let _ = fs::remove_dir_all(&tmp);
    }

    /// Safari unzips a download, and Windows' Extract All puts the pack a
    /// folder deeper: either way the folder in Downloads is found.
    #[test]
    fn find_downloaded_packs_in_finds_a_pack_folder_that_was_unzipped() {
        let tmp = unique_tmp("find-pack-folder");
        let downloads = tmp.join("Downloads");
        signed_pack(&downloads.join("asr-test"), "asr-test", "asr", b"model weights");

        let packs = find_downloaded_packs_in(&downloads, &tmp.join("packs"));

        let found: Vec<(&str, &str, bool, &str, &str, bool)> = packs
            .iter()
            .map(|p| (p.name.as_str(), p.path.as_str(), p.folder, p.id.as_str(), p.task.as_str(), p.installed))
            .collect();
        let path = downloads.join("asr-test");
        assert_eq!(
            found,
            [("asr-test", path.to_str().unwrap(), true, "test/asr-test", "asr", false)]
        );
        let _ = fs::remove_dir_all(&tmp);
    }

    /// A speaker-detection pack that verifies but can't be unpacked: its
    /// segmentation model's bytes were changed after zipping, so the entry
    /// fails its CRC check.
    pub(crate) fn broken_speaker_pack(packs: &Path) -> PathBuf {
        let mut weights = zip_of(&[
            (engine::SEG_MODEL, b"segmentation model bytes"),
            (engine::EMB_MODEL, b"embedding model bytes"),
        ]);
        let at = weights
            .windows(b"segmentation model bytes".len())
            .position(|w| w == b"segmentation model bytes")
            .unwrap();
        weights[at] ^= 0x01;
        signed_pack(packs, "speakers-broken", "diarization", &weights)
    }

    /// #38: a speaker pack that fails to unpack doesn't stop transcription.
    #[test]
    fn a_speaker_pack_that_fails_to_unpack_does_not_stop_transcription_models_resolving() {
        let (pem, versions) = fixtures_context();
        let pubkey = PublicKey::SpkiPem(&pem);
        let packs = unique_tmp("broken-speakers-packs");
        copy_fixture_pack("asr-small-en", &packs);
        broken_speaker_pack(&packs);
        let cache_base = unique_tmp("broken-speakers-cache");

        let dir = resolve_verified_models_dir_in(
            &packs,
            &cache_base,
            &pubkey,
            &versions,
            engine::AsrModel::SmallEn,
        )
        .expect("transcription models must resolve");

        for rel in engine::required_model_files(engine::AsrModel::SmallEn, false) {
            assert!(dir.join(&rel).is_file(), "{rel} missing under {}", dir.display());
        }
        let err = resolve_verified_speaker_dir_in(&packs, &cache_base, &pubkey, &versions)
            .expect_err("the broken speaker pack can't be unpacked");
        assert!(err.contains("extracting zip entry"), "got: {err}");
        let _ = fs::remove_dir_all(&packs);
        let _ = fs::remove_dir_all(&cache_base);
    }

    /// The speaker models resolve from the speaker-detection pack on its own;
    /// a packs folder without one has none.
    #[test]
    fn speaker_models_resolve_from_the_speaker_pack_alone() {
        let (pem, versions) = fixtures_context();
        let pubkey = PublicKey::SpkiPem(&pem);
        let packs = unique_tmp("speakers-packs");
        let weights = zip_of(&[(engine::SEG_MODEL, b""), (engine::EMB_MODEL, b"")]);
        signed_pack(&packs, "speakers", "diarization", &weights);
        let cache_base = unique_tmp("speakers-cache");

        let dir = resolve_verified_speaker_dir_in(&packs, &cache_base, &pubkey, &versions)
            .expect("the speaker pack must unpack")
            .expect("the speaker pack provides the speaker models");
        assert!(dir.join(engine::SEG_MODEL).is_file());
        assert!(dir.join(engine::EMB_MODEL).is_file());

        let asr_only = unique_tmp("speakers-asr-only-packs");
        copy_fixture_pack("asr-small-en", &asr_only);
        assert_eq!(
            resolve_verified_speaker_dir_in(&asr_only, &cache_base, &pubkey, &versions),
            Ok(None)
        );
        for dir in [&packs, &asr_only, &cache_base] {
            let _ = fs::remove_dir_all(dir);
        }
    }

    /// Resolving removes the old layout's shared cache folders (named by a
    /// 64-hex hash) and keeps the per-pack and LLM ones.
    #[test]
    fn resolving_removes_the_old_shared_cache_folders() {
        let (pem, versions) = fixtures_context();
        let pubkey = PublicKey::SpkiPem(&pem);
        let packs = unique_tmp("old-cache-packs");
        copy_fixture_pack("asr-small-en", &packs);
        let cache_base = unique_tmp("old-cache");
        let cached = cache_base.join("verified-models");
        let hash = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let old = cached.join(hash);
        let other_pack = cached.join(format!("pack-{hash}"));
        let llm = cached.join(format!("llm-{hash}"));
        for dir in [&old, &other_pack, &llm] {
            fs::create_dir_all(dir).unwrap();
            fs::write(dir.join("silero_vad.onnx"), b"").unwrap();
        }

        resolve_verified_models_dir_in(
            &packs,
            &cache_base,
            &pubkey,
            &versions,
            engine::AsrModel::SmallEn,
        )
        .expect("transcription models must resolve");

        assert!(!old.exists(), "the old shared folder must be removed");
        assert!(other_pack.exists(), "a per-pack folder must stay");
        assert!(llm.exists(), "an LLM folder must stay");
        let _ = fs::remove_dir_all(&packs);
        let _ = fs::remove_dir_all(&cache_base);
    }

    /// Copy the committed fixture pack `name` into `packs/<name>/`.
    pub(crate) fn copy_fixture_pack(name: &str, packs: &Path) -> PathBuf {
        let src = repo_root().join("fixtures/modelpack/packs").join(name);
        let dest = packs.join(name);
        fs::create_dir_all(&dest).unwrap();
        for file in ["manifest.json", "weights.bin"] {
            fs::copy(src.join(file), dest.join(file)).unwrap();
        }
        dest
    }

    /// A signed `task: "llm"` pack resolves to the GGUF inside it, even with a
    /// speech pack alongside.
    #[test]
    fn resolve_verified_llm_in_returns_the_gguf_of_a_signed_llm_pack() {
        let (pem, versions) = fixtures_context();
        let pubkey = PublicKey::SpkiPem(&pem);
        let packs = repo_root().join("fixtures/modelpack/packs");
        let cache_base = unique_tmp("llm-ok");

        let gguf = resolve_verified_llm_in(&packs, &cache_base, &pubkey, &versions)
            .expect("the committed llm fixture pack must resolve");

        assert_eq!(gguf.file_name().unwrap(), "tiny.gguf");
        assert_eq!(fs::read(&gguf).unwrap(), b"GGUF fixture: not a real model\n");

        let _ = fs::remove_dir_all(&cache_base);
    }

    /// A pack whose weights.bin was changed after signing is never resolved.
    #[test]
    fn resolve_verified_llm_in_rejects_tampered_weights() {
        let (pem, versions) = fixtures_context();
        let pubkey = PublicKey::SpkiPem(&pem);
        let packs = unique_tmp("llm-tampered-packs");
        let pack = copy_fixture_pack("llm-tiny", &packs);
        let mut weights = fs::read(pack.join("weights.bin")).unwrap();
        let last = weights.len() - 1;
        weights[last] ^= 0x01;
        fs::write(pack.join("weights.bin"), &weights).unwrap();
        let cache_base = unique_tmp("llm-tampered-cache");

        let err = resolve_verified_llm_in(&packs, &cache_base, &pubkey, &versions)
            .expect_err("a tampered llm pack must not be trusted");

        assert!(err.contains("no verified LLM model pack found"), "got: {err}");
        let _ = fs::remove_dir_all(&packs);
        let _ = fs::remove_dir_all(&cache_base);
    }

    /// A verified speech pack is never handed out as a language model.
    #[test]
    fn resolve_verified_llm_in_never_returns_an_asr_pack() {
        let (pem, versions) = fixtures_context();
        let pubkey = PublicKey::SpkiPem(&pem);
        let packs = unique_tmp("llm-asr-only-packs");
        copy_fixture_pack("asr-small-en", &packs);
        let cache_base = unique_tmp("llm-asr-only-cache");

        let err = resolve_verified_llm_in(&packs, &cache_base, &pubkey, &versions)
            .expect_err("an asr pack is not an llm pack");

        assert!(err.contains("no verified LLM model pack found"), "got: {err}");
        let _ = fs::remove_dir_all(&packs);
        let _ = fs::remove_dir_all(&cache_base);
    }

    /// Resolving speech models never reads an LLM pack's weights (a multi-GB
    /// hash would hold up every recording start). The LLM pack's `weights.bin`
    /// here is a FIFO with no writer, so opening it blocks: the resolve only
    /// returns if it never touches that file.
    #[cfg(unix)]
    #[test]
    fn resolving_speech_models_never_reads_an_llm_packs_weights() {
        let (pem, versions) = fixtures_context();
        let packs = unique_tmp("speech-skips-llm-packs");
        copy_fixture_pack("asr-small-en", &packs);
        let llm = packs.join("llm-tiny");
        fs::create_dir_all(&llm).unwrap();
        fs::copy(
            repo_root().join("fixtures/modelpack/packs/llm-tiny/manifest.json"),
            llm.join("manifest.json"),
        )
        .unwrap();
        let mkfifo = std::process::Command::new("mkfifo")
            .arg(llm.join("weights.bin"))
            .status()
            .unwrap();
        assert!(mkfifo.success());
        let cache_base = unique_tmp("speech-skips-llm-cache");

        let (tx, rx) = std::sync::mpsc::channel();
        let (p, c) = (packs.clone(), cache_base.clone());
        std::thread::spawn(move || {
            let pubkey = PublicKey::SpkiPem(&pem);
            let r = resolve_verified_models_dir_in(
                &p,
                &c,
                &pubkey,
                &versions,
                engine::AsrModel::SmallEn,
            );
            let _ = tx.send(r);
        });
        let resolved = rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("speech resolve blocked opening the LLM pack's weights");

        assert!(resolved.is_ok(), "got: {resolved:?}");
        let _ = fs::remove_dir_all(&packs);
        let _ = fs::remove_dir_all(&cache_base);
    }

    /// This build links no llama.cpp, so a correctly signed LLM pack is
    /// reported as not usable rather than as verified.
    #[test]
    fn this_build_does_not_verify_llm_packs() {
        let (pem, _) = fixtures_context();
        let pubkey = PublicKey::SpkiPem(&pem);
        let pack = repo_root().join("fixtures/modelpack/packs/llm-tiny");

        let status = verify_pack_dir(&pack, &pubkey, &engine_versions());

        assert!(!status.verified);
        assert_eq!(
            status.reason.as_deref(),
            Some("engine not supported by this build (no \"llama.cpp\" engine available)")
        );
    }
}
