// Two interface languages. Every user-visible string is written at the call
// site as a Russian and English pair and resolved through `tr`.

use crate::settings::Lang;
use std::sync::atomic::{AtomicBool, Ordering};
use windows_sys::Win32::Globalization::{GetUserDefaultLangID, GetUserDefaultUILanguage};

static ENGLISH: AtomicBool = AtomicBool::new(false);

pub fn set_language(lang: Lang) {
    ENGLISH.store(lang == Lang::En, Ordering::Relaxed);
}

pub fn is_english() -> bool {
    ENGLISH.load(Ordering::Relaxed)
}

pub fn tr(ru: &'static str, en: &'static str) -> &'static str {
    if ENGLISH.load(Ordering::Relaxed) {
        en
    } else {
        ru
    }
}

// Russian when either the Windows display language or the regional format
// is Russian, English otherwise.
pub fn system_default() -> Lang {
    const LANG_RUSSIAN: u16 = 0x19;
    let display = unsafe { GetUserDefaultUILanguage() } & 0x3FF;
    let region = unsafe { GetUserDefaultLangID() } & 0x3FF;
    if display == LANG_RUSSIAN || region == LANG_RUSSIAN {
        Lang::Ru
    } else {
        Lang::En
    }
}
