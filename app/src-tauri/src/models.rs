//! Model-pack trust boundary: the app's wrapper around the `modelpack`
//! verification crate. The app enumerates a packs folder, VERIFIES every pack
//! before it is trusted, REFUSES to import unsigned/tampered/untrusted/too-new
//! packs, and resolves verified packs into the model dir the transcribe path
//! uses.
//!
//! A model pack is a DIRECTORY containing `manifest.json` + a single
//! `weights.bin` (matching the `modelpack` crate's one-sha256-per-pack model and
//! the `fixtures/modelpack/cases/*` layout, which double as test packs).

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Seek};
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
    /// The pack is verified and holds the same model as one Folio came with
    /// (see [`included_packs_dir`]).
    pub included: bool,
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
            included: false,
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
            included: false,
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
                included: false,
            }
        }
    }
}

/// Resolve the packs directory: `KINDTECH_PACKS_DIR` env (dev) else the per-user
/// app-data `packs/` dir. The app-data dir is created on demand. The first call
/// in a run of Folio installs the packs it came with (see
/// [`install_included_packs_in`]), and later calls try again if one couldn't
/// be copied; calls made meanwhile wait for it, so none finds the packs
/// missing.
fn packs_dir(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    static INCLUDED_INSTALLED: std::sync::Mutex<bool> = std::sync::Mutex::new(false);
    let packs = match std::env::var("KINDTECH_PACKS_DIR") {
        Ok(dir) => PathBuf::from(dir),
        Err(_) => app_cache_base(app)?.join("packs"),
    };
    let mut installed = INCLUDED_INSTALLED.lock().unwrap_or_else(|e| e.into_inner());
    if !*installed {
        *installed = included_packs_dir(app).is_none_or(|included| {
            let pubkey = PublicKey::SpkiPem(vendor_pubkey_pem());
            install_included_packs_in(&included, &packs, &pubkey, &engine_versions())
        });
    }
    Ok(packs)
}

/// Where the packs Folio came with are: `KINDTECH_INCLUDED_PACKS_DIR` env (dev)
/// else `included-models/` in the app's resources. The full installer puts
/// the speech and speaker-labels packs there; the app-only one leaves it out.
fn included_packs_dir(app: &tauri::AppHandle) -> Option<PathBuf> {
    use tauri::Manager;
    if let Ok(dir) = std::env::var("KINDTECH_INCLUDED_PACKS_DIR") {
        return Some(PathBuf::from(dir));
    }
    app.path().resource_dir().ok().map(|dir| dir.join("included-models"))
}

/// Copy each pack in `included` (the packs Folio came with) into `packs_dir`,
/// unless `packs_dir` already holds that pack at the same or a newer version:
/// the very copy Folio came with (see [`same_copy`]), or another that's
/// verified. Folio then has its own copy, which an app-only update (one that
/// replaces the app's folder, and `included` with it) keeps. Each pack is
/// imported as a pack folder is (see [`import_pack_folder_in`]): only a
/// verified copy is moved into place (fail closed). Does nothing when
/// `included` doesn't exist. Returns false when a pack couldn't be copied or
/// moved into place (a full disk, say), so a later call should try again; a
/// pack that isn't verified won't be on a second try, so it doesn't count.
pub fn install_included_packs_in(
    included: &Path,
    packs_dir: &Path,
    pubkey: &PublicKey<'_>,
    engine_versions: &BTreeMap<String, String>,
) -> bool {
    let mut done = true;
    for src in pack_dirs(included) {
        let Some(name) = src.file_name().map(|n| n.to_string_lossy().into_owned()) else {
            continue;
        };
        let dest = packs_dir.join(&name);
        if let (Some(have), Some(came)) = (declared(&dest, "version"), declared(&src, "version")) {
            // A damaged pack (one missing its weights, say) is replaced.
            if compare_semver(&have, &came).is_ge()
                && (same_copy(&dest, &src) || verify_pack_dir(&dest, pubkey, engine_versions).verified)
            {
                continue;
            }
        }
        match import_pack_folder_in(&src, packs_dir, pubkey, engine_versions) {
            Ok(status) if !status.verified => {
                let reason = status.reason.unwrap_or_default();
                eprintln!("folio: the {name} pack Folio came with isn't genuine: {reason}");
            }
            Ok(_) => {}
            Err(e) => {
                eprintln!("folio: the {name} pack Folio came with wasn't installed: {e}");
                done = false;
            }
        }
    }
    done
}

/// Whether the pack folder `dest` looks like a copy of the pack folder `src`:
/// its manifest declares the same weights hash, and its weights are the same
/// size. Reads no weights, so a launch doesn't hash the packs it installed
/// once to check them and again to list them; a copy that only looks right is
/// still refused wherever it's used.
fn same_copy(dest: &Path, src: &Path) -> bool {
    let size = |dir: &Path| std::fs::metadata(dir.join("weights.bin")).map(|m| m.len()).ok();
    let sha = declared(dest, "sha256");
    sha.is_some() && sha == declared(src, "sha256") && size(dest).is_some() && size(dest) == size(src)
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

/// List + verify every pack in the packs dir, off the main thread: hashing the
/// weights takes seconds. Returns an empty list (not an error) when the dir is
/// absent so a fresh install shows "no packs" cleanly.
#[tauri::command]
pub async fn list_model_packs(app: tauri::AppHandle) -> Result<Vec<PackStatus>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let dir = packs_dir(&app)?;
        let included = included_packs_dir(&app);
        let pubkey = PublicKey::SpkiPem(vendor_pubkey_pem());
        Ok(list_model_packs_in(&dir, included.as_deref(), &pubkey, &engine_versions()))
    })
    .await
    .map_err(|e| format!("listing the model packs stopped: {e}"))?
}

/// Verify every pack in `packs_dir`, sorted by folder name. A verified pack
/// whose weights are those of a pack in `included` is marked `included`.
pub fn list_model_packs_in(
    packs_dir: &Path,
    included: Option<&Path>,
    pubkey: &PublicKey<'_>,
    engine_versions: &BTreeMap<String, String>,
) -> Vec<PackStatus> {
    let came_with_folio: Vec<String> = included
        .map(pack_dirs)
        .unwrap_or_default()
        .iter()
        .filter_map(|p| declared(p, "sha256"))
        .collect();
    let mut out: Vec<PackStatus> = pack_dirs(packs_dir)
        .iter()
        .map(|p| {
            let status = match verify_pack_dir(p, pubkey, engine_versions) {
                status if status.verified => status,
                status => repair_included_in(p, included, packs_dir, pubkey, engine_versions)
                    .unwrap_or(status),
            };
            let included = status.verified
                && declared(p, "sha256").is_some_and(|sha| came_with_folio.contains(&sha));
            PackStatus { included, ..status }
        })
        .collect();
    out.sort_by(|a, b| a.dir.cmp(&b.dir));
    out
}

/// Put back the pack Folio came with in place of `pack`, a copy that looked
/// like it (see [`same_copy`]) when it was installed but isn't genuine: a
/// damaged copy the same size. The repaired pack's status, or `None` when
/// `pack` isn't such a copy or the one Folio came with can't be put back.
fn repair_included_in(
    pack: &Path,
    included: Option<&Path>,
    packs_dir: &Path,
    pubkey: &PublicKey<'_>,
    engine_versions: &BTreeMap<String, String>,
) -> Option<PackStatus> {
    let src = included?.join(pack.file_name()?);
    if !src.is_dir() || !same_copy(pack, &src) {
        return None;
    }
    import_pack_folder_in(&src, packs_dir, pubkey, engine_versions)
        .ok()
        .filter(|status| status.verified)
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
/// publishes it (see [`import_pack_zip_in`]), or a pack folder (see
/// [`pack_folder_in`]). A pack that isn't verified is returned with its
/// reason, and nothing is installed (fail closed). A zip's import reports
/// `pack-import-progress` events.
#[tauri::command]
pub async fn import_model_pack(app: tauri::AppHandle, src_dir: String) -> Result<PackStatus, String> {
    use tauri::Emitter;
    tauri::async_runtime::spawn_blocking(move || {
        let packs = packs_dir(&app)?;
        let src = Path::new(&src_dir);
        let pubkey = PublicKey::SpkiPem(vendor_pubkey_pem());
        let versions = engine_versions();
        if !src.is_file() {
            return import_pack_folder_in(&pack_folder_in(src), &packs, &pubkey, &versions);
        }
        // One event per percent, not one per chunk read.
        let mut last: Option<(&str, i64)> = None;
        import_pack_zip_in(src, &packs, &pubkey, &versions, &mut |p| {
            let now = (p.phase, (p.fraction * 100.0) as i64);
            if last != Some(now) {
                last = Some(now);
                let _ = app.emit("pack-import-progress", p);
            }
        })
    })
    .await
    .map_err(|e| format!("the import stopped: {e}"))?
}

/// Import the pack folder `src` as a zip is imported (see
/// [`import_pack_zip_in`]): its two files are copied into the staging folder
/// `packs_dir/.importing-<name>` and verified there. Verified: the staging
/// folder is renamed to `packs_dir/<name>`, replacing that pack whole when
/// it's already installed (see [`install`]), and the verified status is
/// returned. Rejected: the staging folder is deleted and the rejected status
/// returned (fail closed). `Err` when it couldn't be copied or moved into
/// place. `<name>` is `src`'s folder name.
fn import_pack_folder_in(
    src: &Path,
    packs_dir: &Path,
    pubkey: &PublicKey<'_>,
    engine_versions: &BTreeMap<String, String>,
) -> Result<PackStatus, String> {
    let name = src
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| "source directory has no name".to_string())?;
    let staging = packs_dir.join(format!(".importing-{name}"));
    let Some(_claim) = StagingClaim::take(&staging) else {
        return Err(format!("Folio is already adding {name}. Wait for it to finish, then try again."));
    };
    let _ = std::fs::remove_dir_all(&staging); // left by an import that stopped
    std::fs::create_dir_all(&staging)
        .map_err(|e| format!("cannot create {}: {e}", staging.display()))?;
    for file in ["manifest.json", "weights.bin"] {
        let from = src.join(file);
        if from.exists() {
            std::fs::copy(&from, staging.join(file))
                .map_err(|e| format!("cannot copy {file}: {e}"))?;
        }
    }
    let status = PackStatus { dir: name.clone(), ..verify_pack_dir(&staging, pubkey, engine_versions) };
    if !status.verified {
        return Ok(status);
    }
    let dest = packs_dir.join(&name);
    install(&staging, &dest, &packs_dir.join(format!(".replacing-{name}")))
        .map_err(|e| format!("cannot install the pack into {}: {e}", dest.display()))?;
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
        let prefix = name.strip_suffix("manifest.json")?;
        let folder = match prefix {
            "" => None,
            _ => {
                let folder = prefix.strip_suffix('/')?;
                if folder.is_empty() || folder.contains('/') {
                    return None;
                }
                Some(folder.to_string())
            }
        };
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
    // weights.bin sits beside the manifest, so it's safe when the manifest is.
    if !zip_entry_is_safe(&entries.manifest) {
        return Err("This file isn't a safe model pack: its files would unpack outside their folder.".into());
    }
    Ok(entries)
}

/// The most bytes a pack's `manifest.json` may unpack to. A real one is under a
/// kilobyte; checking a manifest reads it into memory whole, so a zip mustn't
/// unpack a huge one before its signature is checked.
const MANIFEST_MAX_BYTES: u64 = 1 << 20;

/// Stream the zip entry `name` into the new file `to`, calling `on_read` with
/// the bytes of each chunk, and refusing an entry that unpacks to more than
/// `limit` bytes. The entry's CRC is checked as it's read.
fn unpack_entry<R: Read + Seek>(
    archive: &mut zip::ZipArchive<R>,
    name: &str,
    to: &Path,
    limit: u64,
    on_read: &mut dyn FnMut(u64),
) -> Result<(), String> {
    let entry = archive
        .by_name(name)
        .map_err(|e| format!("reading {name} in the zip: {e}"))?;
    let mut out =
        std::fs::File::create(to).map_err(|e| format!("writing {}: {e}", to.display()))?;
    let mut reader = Reporting { inner: entry.take(limit.saturating_add(1)), on_read };
    let unpacked = std::io::copy(&mut reader, &mut out)
        .map_err(|e| format!("unpacking {name} to {}: {e}", to.display()))?;
    if unpacked > limit {
        return Err(format!("This file isn't a Folio model pack: its {name} is too big."));
    }
    Ok(())
}

/// Import a pack from its release `.zip`, with nothing to unzip first. Finds
/// the pack in the zip (see [`pack_entries`]), unpacks its two files into the
/// staging folder `packs_dir/.importing-<name>`, and verifies them there.
/// Verified: the staging folder is renamed to `packs_dir/<name>`, replacing
/// that pack whole when it's already installed (see [`install`]), and the
/// verified status is returned. An import of a pack that's already being
/// imported is refused. Rejected: the staging folder is deleted and the
/// rejected status returned (fail closed). `<name>` is the zip's top folder,
/// else the zip's file name without `.zip`; a name starting with `.` is
/// refused, as the packs list skips such folders. `on_progress` hears each step.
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
        .filter(|n| !n.starts_with('.'))
        .filter(|n| matches!(Path::new(n).components().collect::<Vec<_>>()[..], [Component::Normal(_)]))
        .ok_or_else(|| "This file's name can't be a pack's name.".to_string())?;

    let staging = packs_dir.join(format!(".importing-{name}"));
    let Some(_claim) = StagingClaim::take(&staging) else {
        return Err(format!("Folio is already adding {name}. Wait for it to finish, then try again."));
    };
    let _ = std::fs::remove_dir_all(&staging); // left by an import that stopped
    std::fs::create_dir_all(&staging)
        .map_err(|e| format!("cannot create {}: {e}", staging.display()))?;
    let status = unpack_and_verify(&mut archive, &entries, &staging, pubkey, engine_versions, on_progress)?;
    if !status.verified {
        return Ok(PackStatus { dir: name, ..status });
    }

    on_progress(ImportProgress { phase: "finishing", fraction: CHECK_END });
    let dest = packs_dir.join(&name);
    install(&staging, &dest, &packs_dir.join(format!(".replacing-{name}")))
        .map_err(|e| format!("cannot install the pack into {}: {e}", dest.display()))?;
    on_progress(ImportProgress { phase: "finishing", fraction: 1.0 });
    Ok(PackStatus { dir: name, ..status })
}

/// The staging folders of the imports under way. Two imports of one pack would
/// share its staging folder, and one could install files only the other had
/// verified, so the second is refused while the first runs.
static IMPORTING: std::sync::Mutex<BTreeSet<PathBuf>> = std::sync::Mutex::new(BTreeSet::new());

/// An import's hold on its staging folder. Dropping it deletes what's left
/// there (nothing, once the pack is installed) and lets go.
struct StagingClaim(PathBuf);

impl StagingClaim {
    /// The hold on `staging`, or `None` while another import has it.
    fn take(staging: &Path) -> Option<Self> {
        let mut importing = IMPORTING.lock().unwrap_or_else(|e| e.into_inner());
        importing
            .insert(staging.to_path_buf())
            .then(|| StagingClaim(staging.to_path_buf()))
    }
}

impl Drop for StagingClaim {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
        IMPORTING.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.0);
    }
}

/// Move the verified pack folder `staging` to `dest`. A pack already at `dest`
/// is moved aside to `old` first, and back if the move fails, so `dest` holds
/// one whole pack, the old one or the new, never half of each.
fn install(staging: &Path, dest: &Path, old: &Path) -> std::io::Result<()> {
    let _ = std::fs::remove_dir_all(old); // left by an import that stopped
    let replacing = dest.exists();
    if replacing {
        rename_retrying(dest, old)?;
    }
    if let Err(e) = rename_retrying(staging, dest) {
        if replacing {
            let _ = rename_retrying(old, dest);
        }
        return Err(e);
    }
    if replacing {
        let _ = std::fs::remove_dir_all(old);
    }
    Ok(())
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
    // The manifest is too small to move the bar, so the weights' size alone sets it.
    let weights_size = archive.by_name(&entries.weights).map(|e| e.size()).unwrap_or(0).max(1);
    let mut written = 0u64;
    on_progress(ImportProgress { phase: "unpacking", fraction: 0.0 });
    for (name, file, limit) in [
        (&entries.manifest, "manifest.json", MANIFEST_MAX_BYTES),
        (&entries.weights, "weights.bin", u64::MAX),
    ] {
        unpack_entry(archive, name, &staging.join(file), limit, &mut |n| {
            written += n;
            let done = (written as f64 / weights_size as f64).min(1.0);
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

/// The string `field` of a pack's manifest, read WITHOUT verifying it. Used
/// only to skip work before hashing the weights (a multi-GB LLM pack takes
/// seconds): a resolver skips packs whose `task` it can't use, and installing
/// the included packs replaces an older `version` without verifying it and
/// keeps a [`same_copy`] of one. Every pack that's used is still fully
/// verified, so a forged field can only make a pack be skipped, replaced or
/// kept and then refused.
fn declared(dir: &Path, field: &str) -> Option<String> {
    let bytes = std::fs::read(dir.join("manifest.json")).ok()?;
    let value: Value = serde_json::from_slice(&bytes).ok()?;
    value.get(field).and_then(Value::as_str).map(str::to_string)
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
        .filter(|p| declared(p, "task").is_none_or(|t| t == task))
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
    /// test key, declaring `task`, at version 1.0.0.
    fn signed_pack(packs: &Path, name: &str, task: &str, weights: &[u8]) -> PathBuf {
        signed_pack_at(packs, name, task, weights, "1.0.0")
    }

    /// [`signed_pack`] declaring `version`.
    fn signed_pack_at(packs: &Path, name: &str, task: &str, weights: &[u8], version: &str) -> PathBuf {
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
            version: version.into(),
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

    /// A release-style zip at `tmp/Downloads/asr-test.zip`: the top folder
    /// `folder/` holding the manifest of a signed `asr` pack of `model weights`,
    /// and `weights` as its `weights.bin` (any others tamper with it).
    fn release_zip(tmp: &Path, folder: &str, weights: &[u8]) -> PathBuf {
        let pack = signed_pack(&tmp.join("built"), "asr-test", "asr", b"model weights");
        let manifest = fs::read(pack.join("manifest.json")).unwrap();
        let zip = tmp.join("Downloads/asr-test.zip");
        fs::create_dir_all(zip.parent().unwrap()).unwrap();
        let manifest_entry = format!("{folder}/manifest.json");
        let weights_entry = format!("{folder}/weights.bin");
        fs::write(&zip, zip_of(&[(&manifest_entry, &manifest), (&weights_entry, weights)])).unwrap();
        zip
    }

    /// Asserts `packs` holds the pack `asr-test` alone, whole and verified.
    fn assert_installed(packs: &Path, pubkey: &PublicKey<'_>, versions: &BTreeMap<String, String>) {
        assert_eq!(names_in(packs), ["asr-test"]);
        assert_eq!(names_in(&packs.join("asr-test")), ["manifest.json", "weights.bin"]);
        assert!(verify_pack_dir(&packs.join("asr-test"), pubkey, versions).verified);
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
        let zip = release_zip(&tmp, "asr-test", b"model weights");
        let packs = tmp.join("packs");

        let status = import_pack_zip_in(&zip, &packs, &pubkey, &versions, &mut |_| {})
            .expect("the zip must import");

        assert!(status.verified, "got reason {:?}", status.reason);
        assert_eq!(status.dir, "asr-test");
        assert_installed(&packs, &pubkey, &versions);
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn a_zip_with_tampered_weights_is_rejected_and_leaves_nothing_in_packs() {
        let (pem, versions) = fixtures_context();
        let pubkey = PublicKey::SpkiPem(&pem);
        let tmp = unique_tmp("zip-import-tampered");
        let zip = release_zip(&tmp, "asr-test", b"model weightz");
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
        let zip = release_zip(&tmp, "..", b"model weights");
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
    fn a_zip_whose_pack_folder_starts_with_a_dot_is_refused() {
        let (pem, versions) = fixtures_context();
        let pubkey = PublicKey::SpkiPem(&pem);
        let tmp = unique_tmp("zip-import-dot");
        let zip = release_zip(&tmp, ".asr-test", b"model weights");
        let packs = tmp.join("packs");

        let err = import_pack_zip_in(&zip, &packs, &pubkey, &versions, &mut |_| {})
            .expect_err("a pack the packs list would hide must be refused");

        assert_eq!(err, "This file's name can't be a pack's name.");
        assert!(names_in(&packs).is_empty());
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn a_second_import_of_a_pack_while_the_first_runs_is_refused() {
        let (pem, versions) = fixtures_context();
        let pubkey = PublicKey::SpkiPem(&pem);
        let tmp = unique_tmp("zip-import-twice");
        let zip = release_zip(&tmp, "asr-test", b"model weights");
        let packs = tmp.join("packs");

        // The second import starts as the first reports its first step.
        let mut second = None;
        let status = import_pack_zip_in(&zip, &packs, &pubkey, &versions, &mut |_| {
            if second.is_none() {
                second = Some(import_pack_zip_in(&zip, &packs, &pubkey, &versions, &mut |_| {}));
            }
        })
        .expect("the first import must finish");

        assert!(status.verified, "got reason {:?}", status.reason);
        assert_eq!(
            second.expect("the second import ran").expect_err("the second import must be refused"),
            "Folio is already adding asr-test. Wait for it to finish, then try again."
        );
        assert_installed(&packs, &pubkey, &versions);
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn a_zip_replaces_a_broken_install_of_its_pack_whole() {
        let (pem, versions) = fixtures_context();
        let pubkey = PublicKey::SpkiPem(&pem);
        let tmp = unique_tmp("zip-import-replace");
        let zip = release_zip(&tmp, "asr-test", b"model weights");
        let packs = tmp.join("packs");
        // Its weights.bin is a folder, so no file can be renamed over it.
        fs::create_dir_all(packs.join("asr-test/weights.bin/stray")).unwrap();
        fs::write(packs.join("asr-test/manifest.json"), b"{}").unwrap();

        let status = import_pack_zip_in(&zip, &packs, &pubkey, &versions, &mut |_| {})
            .expect("the zip must import");

        assert!(status.verified, "got reason {:?}", status.reason);
        assert_installed(&packs, &pubkey, &versions);
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn a_zip_whose_manifest_is_over_a_megabyte_is_refused_before_it_is_checked() {
        let (pem, versions) = fixtures_context();
        let pubkey = PublicKey::SpkiPem(&pem);
        let tmp = unique_tmp("zip-import-big-manifest");
        let zip = tmp.join("Downloads/asr-test.zip");
        fs::create_dir_all(zip.parent().unwrap()).unwrap();
        let manifest = vec![b' '; (1 << 20) + 1];
        fs::write(
            &zip,
            zip_of(&[("asr-test/manifest.json", &manifest), ("asr-test/weights.bin", b"model weights")]),
        )
        .unwrap();
        let packs = tmp.join("packs");

        let err = import_pack_zip_in(&zip, &packs, &pubkey, &versions, &mut |_| {})
            .expect_err("a manifest that big must be refused");

        assert_eq!(err, "This file isn't a Folio model pack: its asr-test/manifest.json is too big.");
        assert!(names_in(&packs).is_empty(), "left behind: {:?}", names_in(&packs));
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

    #[test]
    fn an_included_pack_is_installed_and_listed_as_came_with_folio() {
        let (pem, versions) = fixtures_context();
        let pubkey = PublicKey::SpkiPem(&pem);
        let tmp = unique_tmp("included-install");
        let included = tmp.join("included-models");
        signed_pack_at(&included, "asr-test", "asr", b"model weights", "0.3.0");
        let packs = tmp.join("packs");

        install_included_packs_in(&included, &packs, &pubkey, &versions);
        let listed = list_model_packs_in(&packs, Some(&included), &pubkey, &versions);

        assert_eq!(names_in(&packs), ["asr-test"]);
        assert_eq!(listed.len(), 1);
        assert!(listed[0].verified, "got reason {:?}", listed[0].reason);
        assert!(listed[0].included);
        assert_eq!(listed[0].version, "0.3.0");
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn a_newer_pack_already_installed_is_kept_over_the_included_one() {
        let (pem, versions) = fixtures_context();
        let pubkey = PublicKey::SpkiPem(&pem);
        let tmp = unique_tmp("included-newer-kept");
        let included = tmp.join("included-models");
        signed_pack_at(&included, "asr-test", "asr", b"model weights", "0.3.0");
        let packs = tmp.join("packs");
        signed_pack_at(&packs, "asr-test", "asr", b"newer model weights", "0.4.0");

        install_included_packs_in(&included, &packs, &pubkey, &versions);
        let listed = list_model_packs_in(&packs, Some(&included), &pubkey, &versions);

        assert_eq!(listed.len(), 1);
        assert!(listed[0].verified, "got reason {:?}", listed[0].reason);
        assert_eq!(listed[0].version, "0.4.0");
        assert!(!listed[0].included);
        assert_eq!(fs::read(packs.join("asr-test/weights.bin")).unwrap(), b"newer model weights");
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn an_older_pack_already_installed_is_replaced_by_the_included_one() {
        let (pem, versions) = fixtures_context();
        let pubkey = PublicKey::SpkiPem(&pem);
        let tmp = unique_tmp("included-older-replaced");
        let included = tmp.join("included-models");
        signed_pack_at(&included, "asr-test", "asr", b"model weights", "0.3.0");
        let packs = tmp.join("packs");
        signed_pack_at(&packs, "asr-test", "asr", b"older model weights", "0.2.1");

        install_included_packs_in(&included, &packs, &pubkey, &versions);
        let listed = list_model_packs_in(&packs, Some(&included), &pubkey, &versions);

        assert_eq!(names_in(&packs), ["asr-test"]);
        assert_eq!(listed.len(), 1);
        assert!(listed[0].verified, "got reason {:?}", listed[0].reason);
        assert_eq!(listed[0].version, "0.3.0");
        assert!(listed[0].included);
        assert_eq!(fs::read(packs.join("asr-test/weights.bin")).unwrap(), b"model weights");
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn a_tampered_included_pack_is_not_installed() {
        let (pem, versions) = fixtures_context();
        let pubkey = PublicKey::SpkiPem(&pem);
        let tmp = unique_tmp("included-tampered");
        let included = tmp.join("included-models");
        let pack = signed_pack_at(&included, "asr-test", "asr", b"model weights", "0.3.0");
        fs::write(pack.join("weights.bin"), b"model weightz").unwrap();
        let packs = tmp.join("packs");

        let done = install_included_packs_in(&included, &packs, &pubkey, &versions);

        assert!(names_in(&packs).is_empty(), "left behind: {:?}", names_in(&packs));
        assert!(done, "a pack that isn't genuine shouldn't be tried again");
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn a_damaged_pack_already_installed_is_replaced_by_the_included_one() {
        let (pem, versions) = fixtures_context();
        let pubkey = PublicKey::SpkiPem(&pem);
        let tmp = unique_tmp("included-damaged-replaced");
        let included = tmp.join("included-models");
        signed_pack_at(&included, "asr-test", "asr", b"model weights", "0.3.0");
        let packs = tmp.join("packs");
        let damaged = signed_pack_at(&packs, "asr-test", "asr", b"model weights", "0.3.0");
        fs::write(damaged.join("weights.bin"), b"model wei").unwrap();

        install_included_packs_in(&included, &packs, &pubkey, &versions);
        let listed = list_model_packs_in(&packs, Some(&included), &pubkey, &versions);

        assert_eq!(listed.len(), 1);
        assert!(listed[0].verified, "got reason {:?}", listed[0].reason);
        assert!(listed[0].included);
        assert_eq!(fs::read(packs.join("asr-test/weights.bin")).unwrap(), b"model weights");
        let _ = fs::remove_dir_all(&tmp);
    }

    /// Damaged weights the same size as the included ones look like the copy
    /// Folio came with until they are checked: listing them puts that copy back.
    #[test]
    fn a_damaged_pack_the_same_size_as_the_included_one_is_replaced() {
        let (pem, versions) = fixtures_context();
        let pubkey = PublicKey::SpkiPem(&pem);
        let tmp = unique_tmp("included-damaged-same-size");
        let included = tmp.join("included-models");
        signed_pack_at(&included, "asr-test", "asr", b"model weights", "0.3.0");
        let packs = tmp.join("packs");
        let damaged = signed_pack_at(&packs, "asr-test", "asr", b"model weights", "0.3.0");
        fs::write(damaged.join("weights.bin"), b"model weightz").unwrap();

        install_included_packs_in(&included, &packs, &pubkey, &versions);
        let listed = list_model_packs_in(&packs, Some(&included), &pubkey, &versions);

        assert_eq!(listed.len(), 1);
        assert!(listed[0].verified, "got reason {:?}", listed[0].reason);
        assert!(listed[0].included);
        assert_eq!(fs::read(packs.join("asr-test/weights.bin")).unwrap(), b"model weights");
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn an_included_pack_that_could_not_be_copied_is_tried_again() {
        let (pem, versions) = fixtures_context();
        let pubkey = PublicKey::SpkiPem(&pem);
        let tmp = unique_tmp("included-tried-again");
        let included = tmp.join("included-models");
        signed_pack_at(&included, "asr-test", "asr", b"model weights", "0.3.0");
        // A file where the packs folder goes: nothing can be copied there, as
        // on a full disk.
        let packs = tmp.join("packs");
        fs::write(&packs, b"not a folder").unwrap();

        let first = install_included_packs_in(&included, &packs, &pubkey, &versions);
        fs::remove_file(&packs).unwrap();
        let second = install_included_packs_in(&included, &packs, &pubkey, &versions);

        assert!(!first, "a pack that couldn't be copied should be tried again");
        assert!(second);
        assert_eq!(names_in(&packs), ["asr-test"]);
        let _ = fs::remove_dir_all(&tmp);
    }
}
