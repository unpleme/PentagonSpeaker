use crate::hotkey::Binding;
use crate::winutil;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::RwLock;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    // Record while the hotkey is held down.
    Hold,
    // First press starts recording, second press stops it.
    Toggle,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
pub enum Lang {
    Ru,
    En,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct Settings {
    pub binding: Binding,
    pub mode: Mode,
    // Input device name; None means the system default device.
    pub input_device: Option<String>,
    // True: paste into the focused input. The text stays in the clipboard
    // either way, so nothing is lost when no input is focused.
    pub auto_paste: bool,
    pub save_history: bool,
    // History entries older than this are deleted; 0 keeps them forever.
    pub retention_hours: u32,
    pub sounds: bool,
    // Floating indicator shown while recording.
    pub overlay: bool,
    pub language: Lang,
    // True: the close button hides the window to the tray. False: it quits.
    pub minimize_to_tray: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            binding: Binding::default(),
            mode: Mode::Hold,
            input_device: None,
            auto_paste: false,
            save_history: true,
            retention_hours: 0,
            sounds: true,
            overlay: true,
            language: crate::i18n::system_default(),
            minimize_to_tray: true,
        }
    }
}

// Everything the app stores: settings, history and the speech model.
const DATA_ITEMS: [&str; 3] = ["settings.json", "history.db", "models"];

static DATA_DIR: RwLock<Option<PathBuf>> = RwLock::new(None);

fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
}

fn default_data_dir() -> PathBuf {
    match std::env::var_os("LOCALAPPDATA") {
        Some(local) => PathBuf::from(local).join("PentagonSpeaker"),
        None => exe_dir(),
    }
}

// Folder with the app data. The user can change it in the settings; the
// chosen path is remembered in the registry because it cannot live inside
// the folder it points to.
pub fn data_dir() -> PathBuf {
    if let Ok(guard) = DATA_DIR.read() {
        if let Some(dir) = guard.as_ref() {
            return dir.clone();
        }
    }
    let dir = winutil::read_data_dir().unwrap_or_else(default_data_dir);
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut guard) = DATA_DIR.write() {
        *guard = Some(dir.clone());
    }
    dir
}

fn copy_recursively(from: &Path, to: &Path) -> std::io::Result<()> {
    if from.is_dir() {
        std::fs::create_dir_all(to)?;
        for entry in std::fs::read_dir(from)? {
            let entry = entry?;
            copy_recursively(&entry.path(), &to.join(entry.file_name()))?;
        }
        Ok(())
    } else {
        std::fs::copy(from, to).map(|_| ())
    }
}

// Moves one file or folder. Data already present at the target is kept.
fn move_item(from: &Path, to: &Path) -> Result<(), String> {
    if !from.exists() || to.exists() {
        return Ok(());
    }
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    // Rename fails across drives: copy, then remove the original.
    copy_recursively(from, to).map_err(|e| format!("{}: {e}", from.display()))?;
    let _ = if from.is_dir() {
        std::fs::remove_dir_all(from)
    } else {
        std::fs::remove_file(from)
    };
    Ok(())
}

fn move_all(from: &Path, to: &Path) -> Result<(), String> {
    for item in DATA_ITEMS {
        move_item(&from.join(item), &to.join(item))?;
    }
    Ok(())
}

// Moves the data to a new folder and remembers the choice.
pub fn change_data_dir(new_dir: &Path) -> Result<(), String> {
    let old_dir = data_dir();
    if old_dir == new_dir {
        return Ok(());
    }
    std::fs::create_dir_all(new_dir).map_err(|e| e.to_string())?;
    move_all(&old_dir, new_dir)?;
    winutil::write_data_dir(new_dir)?;
    if let Ok(mut guard) = DATA_DIR.write() {
        *guard = Some(new_dir.to_path_buf());
    }
    Ok(())
}

// Earlier builds kept the data next to the executable; bring it along.
pub fn migrate_legacy() {
    let old_dir = exe_dir();
    let new_dir = data_dir();
    if old_dir != new_dir {
        let _ = move_all(&old_dir, &new_dir);
    }
}

fn settings_path() -> PathBuf {
    data_dir().join("settings.json")
}

impl Settings {
    pub fn load() -> Self {
        std::fs::read_to_string(settings_path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> Result<(), String> {
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(settings_path(), json).map_err(|e| e.to_string())
    }
}
