use crate::audio::TARGET_RATE;
use crate::settings::data_dir;
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use transcribe_rs::onnx::parakeet::{ParakeetModel, ParakeetParams, TimestampGranularity};
use transcribe_rs::onnx::Quantization;

const MODEL_URL: &str = "https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx/resolve/main/";
const MODEL_FILES: [&str; 4] = [
    "vocab.txt",
    "nemo128.onnx",
    "decoder_joint-model.int8.onnx",
    "encoder-model.int8.onnx",
];

// Lets the download address be replaced without a rebuild, in case the
// default one stops working.
const MODEL_URL_VARIABLE: &str = "PENTAGONSPEAKER_MODEL_URL";

fn model_url() -> String {
    let mut url = std::env::var(MODEL_URL_VARIABLE).unwrap_or_else(|_| MODEL_URL.to_owned());
    if !url.ends_with('/') {
        url.push('/');
    }
    url
}

pub enum DownloadError {
    // The server answered that the file is not there (or access is denied):
    // retrying will not help.
    Unavailable,
    // Anything else: no network, interrupted transfer, disk error.
    Failed(String),
}

impl From<String> for DownloadError {
    fn from(message: String) -> Self {
        DownloadError::Failed(message)
    }
}

// Longer recordings are split at quiet points into pieces of this size.
const CHUNK_SECONDS: usize = 60;
const CUT_SEARCH_SECONDS: usize = 10;

// Set when the user cancels the model download.
static CANCELLED: AtomicBool = AtomicBool::new(false);

pub fn reset_cancel() {
    CANCELLED.store(false, Ordering::Relaxed);
}

pub fn cancel_download() {
    CANCELLED.store(true, Ordering::Relaxed);
}

pub fn download_cancelled() -> bool {
    CANCELLED.load(Ordering::Relaxed)
}

// Deletes everything downloaded so far, including partial files.
pub fn remove_model() {
    let _ = std::fs::remove_dir_all(model_dir());
}

pub fn model_dir() -> PathBuf {
    data_dir().join("models").join("parakeet-tdt-0.6b-v3-int8")
}

pub fn model_present() -> bool {
    let dir = model_dir();
    MODEL_FILES.iter().all(|f| dir.join(f).is_file())
}

fn download_file(
    name: &str,
    dir: &Path,
    progress: &dyn Fn(&str, f32),
) -> Result<(), DownloadError> {
    let target = dir.join(name);
    if target.is_file() {
        return Ok(());
    }
    download_to(name, &target, progress)
}

// Downloads one model file to `target`. The data goes to a ".part" file
// first, so `target` only ever holds a complete file.
fn download_to(
    name: &str,
    target: &Path,
    progress: &dyn Fn(&str, f32),
) -> Result<(), DownloadError> {
    let partial = PathBuf::from(format!("{}.part", target.display()));
    let url = format!("{}{name}", model_url());
    let mut response = match ureq::get(&url).call() {
        Ok(response) => response,
        Err(ureq::Error::StatusCode(401 | 403 | 404 | 410 | 451)) => {
            return Err(DownloadError::Unavailable)
        }
        Err(error) => return Err(DownloadError::Failed(format!("{name}: {error}"))),
    };
    let total = response.body().content_length();
    let mut reader = response.body_mut().as_reader();
    let mut file = std::fs::File::create(&partial).map_err(|e| e.to_string())?;

    let mut buf = vec![0u8; 256 * 1024];
    let mut done: u64 = 0;
    let mut last_reported = -1.0f32;
    loop {
        let n = reader.read(&mut buf).map_err(|e| format!("{name}: {e}"))?;
        if n == 0 {
            break;
        }
        if download_cancelled() {
            drop(file);
            let _ = std::fs::remove_file(&partial);
            return Err("cancelled".to_owned().into());
        }
        file.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        done += n as u64;
        if let Some(total) = total {
            let pct = done as f32 / total.max(1) as f32;
            if pct - last_reported >= 0.005 {
                last_reported = pct;
                progress(name, pct);
            }
        }
    }
    file.flush().map_err(|e| e.to_string())?;
    drop(file);

    if let Some(total) = total {
        if done != total {
            let _ = std::fs::remove_file(&partial);
            return Err(format!("{name}: transfer interrupted ({done} of {total} bytes)").into());
        }
    }
    let _ = std::fs::remove_file(target);
    std::fs::rename(&partial, target).map_err(|e| DownloadError::Failed(e.to_string()))
}

pub fn download_model(progress: &dyn Fn(&str, f32)) -> Result<(), DownloadError> {
    let dir = model_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    for name in MODEL_FILES {
        progress(name, 0.0);
        download_file(name, &dir, progress)?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Model updates: the files at the download address can be replaced by their
// author. The app remembers which revision of each file it has and compares
// it with what the server reports.

const MODEL_FILE_LIST_URL: &str =
    "https://huggingface.co/api/models/istupakov/parakeet-tdt-0.6b-v3-onnx/tree/main";
const MANIFEST_FILE: &str = "manifest.json";

// File name -> content identifier of the copy on disk.
type Manifest = BTreeMap<String, String>;

pub enum CheckError {
    // The server could not be reached or answered with garbage.
    Network(String),
    // The server answered, but some of the files the app uses are gone:
    // the model was rearranged and this version cannot follow it.
    LayoutChanged,
}

struct RemoteFile {
    id: String,
    size: u64,
}

fn remote_files() -> Result<BTreeMap<String, RemoteFile>, CheckError> {
    let network = |e: String| CheckError::Network(e);
    let mut response = match ureq::get(MODEL_FILE_LIST_URL).call() {
        Ok(response) => response,
        // The whole repository is gone or closed.
        Err(ureq::Error::StatusCode(401 | 403 | 404 | 410 | 451)) => {
            return Err(CheckError::LayoutChanged)
        }
        Err(error) => return Err(network(error.to_string())),
    };
    let text = response
        .body_mut()
        .read_to_string()
        .map_err(|e| network(e.to_string()))?;
    let json: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| network(e.to_string()))?;
    let mut files = BTreeMap::new();
    for item in json.as_array().map(|a| a.as_slice()).unwrap_or(&[]) {
        let Some(path) = item["path"].as_str() else {
            continue;
        };
        if !MODEL_FILES.contains(&path) {
            continue;
        }
        // Large files are identified by the hash of their content, small
        // ones by their object id; either changes when the file changes.
        let id = item["lfs"]["oid"].as_str().or_else(|| item["oid"].as_str());
        if let (Some(id), Some(size)) = (id, item["size"].as_u64()) {
            files.insert(
                path.to_owned(),
                RemoteFile {
                    id: id.to_owned(),
                    size,
                },
            );
        }
    }
    if files.len() != MODEL_FILES.len() {
        return Err(CheckError::LayoutChanged);
    }
    Ok(files)
}

fn read_manifest() -> Manifest {
    std::fs::read_to_string(model_dir().join(MANIFEST_FILE))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn write_manifest(manifest: &Manifest) {
    if let Ok(text) = serde_json::to_string_pretty(manifest) {
        let _ = std::fs::write(model_dir().join(MANIFEST_FILE), text);
    }
}

// Returns the names of the model files that differ from the server copies.
pub fn check_updates() -> Result<Vec<String>, CheckError> {
    if std::env::var_os(MODEL_URL_VARIABLE).is_some() {
        // A custom address has no file list to compare against.
        return Ok(Vec::new());
    }
    let remote = remote_files()?;
    let dir = model_dir();
    let mut manifest = read_manifest();
    let mut adopted = false;
    let mut changed = Vec::new();
    for name in MODEL_FILES {
        let Some(file) = remote.get(name) else {
            continue;
        };
        match manifest.get(name) {
            Some(id) if *id == file.id => {}
            Some(_) => changed.push(name.to_owned()),
            None => {
                // No record yet (the file was downloaded before records were
                // kept): a matching size is taken as the current revision.
                let local_size = std::fs::metadata(dir.join(name)).map(|m| m.len()).ok();
                if local_size == Some(file.size) {
                    manifest.insert(name.to_owned(), file.id.clone());
                    adopted = true;
                } else {
                    changed.push(name.to_owned());
                }
            }
        }
    }
    if adopted {
        write_manifest(&manifest);
    }
    Ok(changed)
}

// New copies of changed files, downloaded next to the current ones.
pub struct PendingUpdate {
    ids: BTreeMap<String, String>,
}

fn update_path(name: &str) -> PathBuf {
    model_dir().join(format!("{name}.new"))
}

// Downloads the changed files completely before anything is replaced, so a
// failed or cancelled download leaves the working model untouched.
pub fn download_updates(
    files: &[String],
    progress: &dyn Fn(&str, f32),
) -> Result<PendingUpdate, DownloadError> {
    let remote = remote_files().map_err(|error| match error {
        CheckError::LayoutChanged => DownloadError::Unavailable,
        CheckError::Network(message) => DownloadError::Failed(message),
    })?;
    let mut ids = BTreeMap::new();
    for name in files {
        let Some(file) = remote.get(name) else {
            continue;
        };
        progress(name, 0.0);
        download_to(name, &update_path(name), progress)?;
        ids.insert(name.clone(), file.id.clone());
    }
    Ok(PendingUpdate { ids })
}

pub fn discard_updates(files: &[String]) {
    for name in files {
        let path = update_path(name);
        let _ = std::fs::remove_file(format!("{}.part", path.display()));
        let _ = std::fs::remove_file(path);
    }
}

impl PendingUpdate {
    // Replaces the old files with the downloaded ones. The model must not be
    // loaded while this runs.
    pub fn apply(self) -> Result<(), String> {
        let dir = model_dir();
        let mut manifest = read_manifest();
        for (name, id) in self.ids {
            let target = dir.join(&name);
            let _ = std::fs::remove_file(&target);
            std::fs::rename(update_path(&name), &target).map_err(|e| format!("{name}: {e}"))?;
            manifest.insert(name, id);
            write_manifest(&manifest);
        }
        Ok(())
    }
}

pub struct Engine {
    model: ParakeetModel,
}

impl Engine {
    pub fn load() -> Result<Self, String> {
        let model =
            ParakeetModel::load(&model_dir(), &Quantization::Int8).map_err(|e| e.to_string())?;
        Ok(Self { model })
    }

    fn transcribe_piece(&mut self, samples: &[f32]) -> Result<String, String> {
        let params = ParakeetParams {
            timestamp_granularity: Some(TimestampGranularity::Segment),
            ..Default::default()
        };
        self.model
            .transcribe_with(samples, &params)
            .map(|r| r.text.trim().to_owned())
            .map_err(|e| e.to_string())
    }

    // Input: 16 kHz mono samples.
    pub fn transcribe(&mut self, samples: &[f32]) -> Result<String, String> {
        let mut parts = Vec::new();
        for piece in split_at_quiet_points(samples) {
            let text = self.transcribe_piece(piece)?;
            if !text.is_empty() {
                parts.push(text);
            }
        }
        Ok(parts.join(" "))
    }
}

// Splits long audio into pieces no longer than CHUNK_SECONDS, cutting at
// the quietest 200 ms window near the end of each piece.
fn split_at_quiet_points(samples: &[f32]) -> Vec<&[f32]> {
    let rate = TARGET_RATE as usize;
    let max_len = CHUNK_SECONDS * rate;
    let search = CUT_SEARCH_SECONDS * rate;
    let window = rate / 5;
    let mut pieces = Vec::new();
    let mut rest = samples;

    while rest.len() > max_len {
        let from = max_len - search;
        let mut best_pos = max_len;
        let mut best_energy = f32::MAX;
        let mut pos = from;
        while pos + window <= max_len {
            let energy: f32 = rest[pos..pos + window].iter().map(|s| s * s).sum();
            if energy < best_energy {
                best_energy = energy;
                best_pos = pos + window / 2;
            }
            pos += window / 2;
        }
        let (head, tail) = rest.split_at(best_pos);
        pieces.push(head);
        rest = tail;
    }
    if !rest.is_empty() {
        pieces.push(rest);
    }
    pieces
}
