#![windows_subsystem = "windows"]

// Single-file starter. The real application is embedded in this executable.
// The application needs the Microsoft Visual C++ runtime, and Windows refuses
// to start it at all when the runtime is missing, so that check has to live
// in a separate program that does not need the runtime itself.

use std::path::{Path, PathBuf};
use windows_sys::Win32::Foundation::CloseHandle;
use windows_sys::Win32::Globalization::{GetUserDefaultLangID, GetUserDefaultUILanguage};
use windows_sys::Win32::System::Com::Urlmon::URLDownloadToFileW;
use windows_sys::Win32::System::Threading::{WaitForSingleObject, INFINITE};
use windows_sys::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    MessageBoxW, IDYES, MB_ICONINFORMATION, MB_ICONQUESTION, MB_ICONWARNING, MB_OK, MB_YESNO,
    SW_SHOWNORMAL,
};

// The main application, built before the launcher.
static APP: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../target/release/pentagonspeaker.exe"
));

const TITLE: &str = "PentagonSpeaker";
const VC_REDIST_URL: &str = "https://aka.ms/vs/17/release/vc_redist.x64.exe";
const VC_RUNTIME_FILES: [&str; 4] = [
    "vcruntime140.dll",
    "vcruntime140_1.dll",
    "msvcp140.dll",
    "msvcp140_1.dll",
];

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn russian() -> bool {
    const LANG_RUSSIAN: u16 = 0x19;
    unsafe {
        (GetUserDefaultUILanguage() & 0x3FF) == LANG_RUSSIAN
            || (GetUserDefaultLangID() & 0x3FF) == LANG_RUSSIAN
    }
}

fn tr(ru: &'static str, en: &'static str) -> &'static str {
    if russian() {
        ru
    } else {
        en
    }
}

fn message(text: &str, flags: u32) -> i32 {
    let title = wide(TITLE);
    let text = wide(text);
    unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), flags) }
}

fn system32() -> PathBuf {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    PathBuf::from(root).join("System32")
}

fn vc_runtime_present() -> bool {
    let dir = system32();
    VC_RUNTIME_FILES.iter().all(|name| dir.join(name).is_file())
}

fn download(url: &str, target: &Path) -> bool {
    let url = wide(url);
    let target = wide(&target.display().to_string());
    let result = unsafe {
        URLDownloadToFileW(
            std::ptr::null_mut(),
            url.as_ptr(),
            target.as_ptr(),
            0,
            std::ptr::null_mut(),
        )
    };
    result == 0
}

// Runs the installer and waits for it. Windows asks for administrator rights.
fn run_installer(installer: &Path) -> bool {
    let file = wide(&installer.display().to_string());
    let parameters = wide("/install /passive /norestart");
    unsafe {
        let mut info: SHELLEXECUTEINFOW = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
        info.fMask = SEE_MASK_NOCLOSEPROCESS;
        info.lpFile = file.as_ptr();
        info.lpParameters = parameters.as_ptr();
        info.nShow = SW_SHOWNORMAL;
        if ShellExecuteExW(&mut info) == 0 || info.hProcess.is_null() {
            return false;
        }
        WaitForSingleObject(info.hProcess, INFINITE);
        CloseHandle(info.hProcess);
    }
    true
}

// Offers to download and install the Visual C++ runtime. Returns true when
// the runtime is available afterwards.
fn ensure_vc_runtime() -> bool {
    if vc_runtime_present() {
        return true;
    }
    let answer = message(
        tr(
            "Для работы программы нужен компонент Microsoft Visual C++ Redistributable, на этом компьютере его нет.\n\nСкачать его с сайта Microsoft и установить сейчас? Это около 25 МБ. Windows попросит разрешение администратора.",
            "The app needs the Microsoft Visual C++ Redistributable, which is not installed on this computer.\n\nDownload it from Microsoft and install it now? It is about 25 MB. Windows will ask for administrator permission.",
        ),
        MB_YESNO | MB_ICONQUESTION,
    );
    if answer != IDYES {
        message(
            tr(
                "Без этого компонента программа не может работать. Программа закрывается.",
                "The app cannot work without this component. The app will now close.",
            ),
            MB_OK | MB_ICONINFORMATION,
        );
        return false;
    }

    let installer = std::env::temp_dir().join("pentagonspeaker_vc_redist.x64.exe");
    if !download(VC_REDIST_URL, &installer) {
        message(
            tr(
                "Не удалось скачать компонент. Проверьте интернет и запустите программу ещё раз.",
                "Could not download the component. Check the internet connection and start the app again.",
            ),
            MB_OK | MB_ICONWARNING,
        );
        return false;
    }
    let started = run_installer(&installer);
    let _ = std::fs::remove_file(&installer);
    if !started || !vc_runtime_present() {
        message(
            tr(
                "Компонент не установлен. Без него программа не может работать. Программа закрывается.",
                "The component was not installed. The app cannot work without it and will now close.",
            ),
            MB_OK | MB_ICONWARNING,
        );
        return false;
    }
    true
}

// Unpacks the embedded application next to the user data and returns its path.
fn unpack_app() -> Option<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA")?;
    let dir = PathBuf::from(local).join("PentagonSpeaker").join("bin");
    std::fs::create_dir_all(&dir).ok()?;
    let target = dir.join("PentagonSpeaker.exe");

    let up_to_date = std::fs::read(&target)
        .map(|existing| existing == APP)
        .unwrap_or(false);
    if !up_to_date && std::fs::write(&target, APP).is_err() {
        // The usual reason: an older copy is still running and locks the file.
        message(
            tr(
                "Не удалось обновить программу: она уже запущена. Закройте её через значок в трее (Выход) и запустите снова.",
                "Could not update the app because it is already running. Quit it from the tray icon and start again.",
            ),
            MB_OK | MB_ICONWARNING,
        );
        return None;
    }
    Some(target)
}

fn main() {
    if !system32().join("DirectML.dll").is_file() {
        message(
            tr(
                "Программе нужна Windows 10 версии 1903 или новее. На этом компьютере нет системного компонента DirectML.",
                "The app needs Windows 10 version 1903 or newer. The DirectML system component is missing on this computer.",
            ),
            MB_OK | MB_ICONWARNING,
        );
        return;
    }
    if !ensure_vc_runtime() {
        return;
    }
    let Some(app) = unpack_app() else {
        return;
    };
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if std::process::Command::new(&app).args(arguments).spawn().is_err() {
        message(
            tr("Не удалось запустить программу.", "Could not start the app."),
            MB_OK | MB_ICONWARNING,
        );
    }
}
