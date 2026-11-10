use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
    VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT, VK_V,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONINFORMATION, MB_OK};
use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE};
use winreg::RegKey;

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "PentagonSpeaker";
const APP_KEY: &str = r"Software\PentagonSpeaker";
const DATA_DIR_VALUE: &str = "DataDir";

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

// Returns false when another instance already holds the mutex.
pub fn acquire_single_instance() -> bool {
    let name = wide("PentagonSpeaker_SingleInstance");
    unsafe {
        // The handle is intentionally leaked: it must live as long as the process.
        let handle = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        !(handle.is_null() || GetLastError() == ERROR_ALREADY_EXISTS)
    }
}

pub fn message_box(title: &str, text: &str) {
    let title = wide(title);
    let text = wide(text);
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONINFORMATION,
        );
    }
}

fn key_down(vk: u16) -> bool {
    unsafe { (GetAsyncKeyState(vk as i32) as u16 & 0x8000) != 0 }
}

fn key_input(vk: u16, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: if up { KEYEVENTF_KEYUP } else { 0 },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

// Sends Ctrl+V to the foreground window. Waits for the user to release
// modifier keys first, otherwise the hotkey modifiers would mix into the chord.
pub fn paste() {
    let deadline = Instant::now() + Duration::from_millis(1500);
    let modifiers = [VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN];
    while modifiers.iter().any(|vk| key_down(*vk)) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(15));
    }
    // Give the clipboard owner change a moment to settle.
    std::thread::sleep(Duration::from_millis(40));

    let inputs = [
        key_input(VK_CONTROL, false),
        key_input(VK_V, false),
        key_input(VK_V, true),
        key_input(VK_CONTROL, true),
    ];
    unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            std::mem::size_of::<INPUT>() as i32,
        );
    }
}

pub fn autostart_enabled() -> bool {
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey_with_flags(RUN_KEY, KEY_READ)
        .and_then(|key| key.get_value::<String, _>(RUN_VALUE))
        .is_ok()
}

pub fn set_autostart(enabled: bool) -> Result<(), String> {
    let key = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey_with_flags(RUN_KEY, KEY_SET_VALUE)
        .map_err(|e| e.to_string())?;
    if enabled {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let command = format!("\"{}\" --hidden", exe.display());
        key.set_value(RUN_VALUE, &command).map_err(|e| e.to_string())
    } else {
        match key.delete_value(RUN_VALUE) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }
}

// The data folder chosen by the user, if any.
pub fn read_data_dir() -> Option<std::path::PathBuf> {
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey_with_flags(APP_KEY, KEY_READ)
        .and_then(|key| key.get_value::<String, _>(DATA_DIR_VALUE))
        .ok()
        .filter(|path| !path.is_empty())
        .map(std::path::PathBuf::from)
}

pub fn write_data_dir(dir: &std::path::Path) -> Result<(), String> {
    let (key, _) = RegKey::predef(HKEY_CURRENT_USER)
        .create_subkey(APP_KEY)
        .map_err(|e| e.to_string())?;
    key.set_value(DATA_DIR_VALUE, &dir.display().to_string())
        .map_err(|e| e.to_string())
}

// Called by the folder picker; selects the starting folder once it is ready.
unsafe extern "system" fn browse_callback(
    hwnd: windows_sys::Win32::Foundation::HWND,
    message: u32,
    _lparam: windows_sys::Win32::Foundation::LPARAM,
    data: windows_sys::Win32::Foundation::LPARAM,
) -> i32 {
    use windows_sys::Win32::UI::WindowsAndMessaging::SendMessageW;
    const BFFM_INITIALIZED: u32 = 1;
    const BFFM_SETSELECTIONW: u32 = 0x0400 + 103;
    if message == BFFM_INITIALIZED && data != 0 {
        // wParam 1: lParam is a path string.
        SendMessageW(hwnd, BFFM_SETSELECTIONW, 1, data);
    }
    0
}

// Standard Windows folder picker, opened at `start`. Returns None when the
// user cancels.
pub fn pick_folder(title: &str, start: &std::path::Path) -> Option<std::path::PathBuf> {
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;
    use windows_sys::Win32::UI::Shell::{
        SHBrowseForFolderW, SHGetPathFromIDListW, BIF_NEWDIALOGSTYLE, BIF_RETURNONLYFSDIRS,
        BROWSEINFOW,
    };

    let title = wide(title);
    let start = wide(&start.display().to_string());
    let mut display = [0u16; 260];
    unsafe {
        let mut info: BROWSEINFOW = std::mem::zeroed();
        info.hwndOwner = GetActiveWindow();
        info.pszDisplayName = display.as_mut_ptr();
        info.lpszTitle = title.as_ptr();
        info.ulFlags = BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE;
        info.lpfn = Some(browse_callback);
        info.lParam = start.as_ptr() as isize;
        let item = SHBrowseForFolderW(&info);
        if item.is_null() {
            return None;
        }
        let mut path = [0u16; 1024];
        let ok = SHGetPathFromIDListW(item, path.as_mut_ptr());
        CoTaskMemFree(item as *const _);
        if ok == 0 {
            return None;
        }
        let len = path.iter().position(|c| *c == 0).unwrap_or(path.len());
        Some(std::path::PathBuf::from(String::from_utf16_lossy(&path[..len])))
    }
}
