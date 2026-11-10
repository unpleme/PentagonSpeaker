// Global hotkey built on low-level keyboard and mouse hooks.
// Unlike RegisterHotKey this reports key release (needed for push-to-talk),
// supports mouse buttons and cannot collide with other programs' hotkeys.

use crate::i18n::tr;
use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_CONTROL, VK_ESCAPE, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetMessageW, SetWindowsHookExW, KBDLLHOOKSTRUCT, MSG, MSLLHOOKSTRUCT, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_KEYDOWN, WM_KEYUP, WM_MBUTTONDOWN,
    WM_MBUTTONUP, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_XBUTTONDOWN, WM_XBUTTONUP,
};

pub const MOUSE_MIDDLE: u8 = 1;
pub const MOUSE_X1: u8 = 2;
pub const MOUSE_X2: u8 = 3;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
pub enum Trigger {
    // Windows virtual-key code.
    Key(u32),
    // One of the MOUSE_* constants.
    Mouse(u8),
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
pub struct Binding {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
    pub trigger: Trigger,
}

impl Default for Binding {
    fn default() -> Self {
        // Ctrl + Shift + Space
        Self {
            ctrl: true,
            alt: false,
            shift: true,
            win: false,
            trigger: Trigger::Key(0x20),
        }
    }
}

fn key_label(vk: u32) -> String {
    match vk {
        0x30..=0x39 | 0x41..=0x5A => char::from_u32(vk).unwrap_or('?').to_string(),
        0x60..=0x69 => format!("Num {}", vk - 0x60),
        0x70..=0x87 => format!("F{}", vk - 0x6F),
        0x08 => "Backspace".to_owned(),
        0x09 => "Tab".to_owned(),
        0x0D => "Enter".to_owned(),
        0x13 => "Pause".to_owned(),
        0x14 => "Caps Lock".to_owned(),
        0x20 => "Space".to_owned(),
        0x21 => "Page Up".to_owned(),
        0x22 => "Page Down".to_owned(),
        0x23 => "End".to_owned(),
        0x24 => "Home".to_owned(),
        0x25 => "Left".to_owned(),
        0x26 => "Up".to_owned(),
        0x27 => "Right".to_owned(),
        0x28 => "Down".to_owned(),
        0x2C => "Print Screen".to_owned(),
        0x2D => "Insert".to_owned(),
        0x2E => "Delete".to_owned(),
        0x6A => "Num *".to_owned(),
        0x6B => "Num +".to_owned(),
        0x6D => "Num -".to_owned(),
        0x6E => "Num .".to_owned(),
        0x6F => "Num /".to_owned(),
        0x90 => "Num Lock".to_owned(),
        0x91 => "Scroll Lock".to_owned(),
        0xBA => ";".to_owned(),
        0xBB => "=".to_owned(),
        0xBC => ",".to_owned(),
        0xBD => "-".to_owned(),
        0xBE => ".".to_owned(),
        0xBF => "/".to_owned(),
        0xC0 => "`".to_owned(),
        0xDB => "[".to_owned(),
        0xDC => "\\".to_owned(),
        0xDD => "]".to_owned(),
        0xDE => "'".to_owned(),
        other => format!("Key 0x{other:02X}"),
    }
}

impl Binding {
    pub fn label(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if self.ctrl {
            parts.push("Ctrl".to_owned());
        }
        if self.alt {
            parts.push("Alt".to_owned());
        }
        if self.shift {
            parts.push("Shift".to_owned());
        }
        if self.win {
            parts.push("Win".to_owned());
        }
        parts.push(match self.trigger {
            Trigger::Key(vk) => key_label(vk),
            Trigger::Mouse(MOUSE_MIDDLE) => tr("Средняя кнопка", "Middle button").to_owned(),
            Trigger::Mouse(MOUSE_X1) => tr("Мышь 4", "Mouse 4").to_owned(),
            Trigger::Mouse(_) => tr("Мышь 5", "Mouse 5").to_owned(),
        });
        parts.join(" + ")
    }

    fn has_modifiers(&self) -> bool {
        self.ctrl || self.alt || self.shift || self.win
    }

    // A key used for typing must not become a global hotkey on its own.
    pub fn problem(&self) -> Option<&'static str> {
        let Trigger::Key(vk) = self.trigger else {
            return None;
        };
        let typing_key = matches!(
            vk,
            0x08 | 0x09 | 0x0D | 0x20 | 0x25..=0x28 | 0x2E | 0x30..=0x39 | 0x41..=0x5A
                | 0x60..=0x6F | 0xBA..=0xC0 | 0xDB..=0xDE
        );
        if typing_key && !self.has_modifiers() {
            Some(tr(
                "Эта клавиша нужна для набора текста: добавьте Ctrl, Alt, Shift или Win",
                "This key is needed for typing: add Ctrl, Alt, Shift or Win",
            ))
        } else {
            None
        }
    }
}

pub enum Captured {
    Binding(Binding),
    Cancelled,
}

struct State {
    binding: Binding,
    // True between the press and the release of the trigger.
    active: bool,
    capturing: bool,
    on_trigger: Box<dyn Fn(bool) + Send>,
    on_capture: Box<dyn Fn(Captured) + Send>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn down(vk: u16) -> bool {
    unsafe { (GetAsyncKeyState(vk as i32) as u16 & 0x8000) != 0 }
}

fn current_modifiers(trigger: Trigger) -> Binding {
    Binding {
        ctrl: down(VK_CONTROL),
        alt: down(VK_MENU),
        shift: down(VK_SHIFT),
        win: down(VK_LWIN) || down(VK_RWIN),
        trigger,
    }
}

fn is_modifier(vk: u32) -> bool {
    matches!(vk, 0x10..=0x12 | 0x5B | 0x5C | 0xA0..=0xA5)
}

// Returns true when the event belongs to the hotkey and must be swallowed.
fn handle(trigger: Trigger, pressed: bool, is_escape: bool) -> bool {
    let Ok(mut guard) = STATE.lock() else {
        return false;
    };
    let Some(state) = guard.as_mut() else {
        return false;
    };

    if state.capturing {
        if !pressed {
            return false;
        }
        state.capturing = false;
        if is_escape {
            (state.on_capture)(Captured::Cancelled);
        } else {
            (state.on_capture)(Captured::Binding(current_modifiers(trigger)));
        }
        return true;
    }

    if state.binding.trigger != trigger {
        return false;
    }
    if pressed {
        if state.active {
            // Keyboard auto-repeat while the key is held.
            return true;
        }
        if current_modifiers(trigger) != state.binding {
            return false;
        }
        state.active = true;
        (state.on_trigger)(true);
        true
    } else if state.active {
        state.active = false;
        (state.on_trigger)(false);
        true
    } else {
        false
    }
}

unsafe extern "system" fn keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let info = &*(lparam as *const KBDLLHOOKSTRUCT);
        let message = wparam as u32;
        let pressed = message == WM_KEYDOWN || message == WM_SYSKEYDOWN;
        let released = message == WM_KEYUP || message == WM_SYSKEYUP;
        if (pressed || released) && !is_modifier(info.vkCode) {
            let is_escape = info.vkCode == VK_ESCAPE as u32;
            if handle(Trigger::Key(info.vkCode), pressed, is_escape) {
                return 1;
            }
        }
    }
    CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam)
}

unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let info = &*(lparam as *const MSLLHOOKSTRUCT);
        let message = wparam as u32;
        let x_button = if (info.mouseData >> 16) & 0xFFFF == 1 {
            MOUSE_X1
        } else {
            MOUSE_X2
        };
        let event = match message {
            WM_MBUTTONDOWN => Some((MOUSE_MIDDLE, true)),
            WM_MBUTTONUP => Some((MOUSE_MIDDLE, false)),
            WM_XBUTTONDOWN => Some((x_button, true)),
            WM_XBUTTONUP => Some((x_button, false)),
            _ => None,
        };
        if let Some((button, pressed)) = event {
            if handle(Trigger::Mouse(button), pressed, false) {
                return 1;
            }
        }
    }
    CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam)
}

// The hooks live on their own thread with its own message loop. Running them
// on the UI thread would make every mouse move wait for the UI, which shows
// up as stutter when the window is dragged.
pub fn install(
    binding: Binding,
    on_trigger: Box<dyn Fn(bool) + Send>,
    on_capture: Box<dyn Fn(Captured) + Send>,
) -> Result<(), String> {
    if let Ok(mut guard) = STATE.lock() {
        *guard = Some(State {
            binding,
            active: false,
            capturing: false,
            on_trigger,
            on_capture,
        });
    }
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<bool>();
    std::thread::spawn(move || unsafe {
        let module = GetModuleHandleW(std::ptr::null());
        let keyboard = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), module, 0);
        let mouse = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), module, 0);
        let installed = !keyboard.is_null() && !mouse.is_null();
        let _ = ready_tx.send(installed);
        if !installed {
            return;
        }
        // Hook callbacks are delivered while this loop waits for messages.
        let mut message: MSG = std::mem::zeroed();
        while GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) > 0 {}
    });
    match ready_rx.recv() {
        Ok(true) => Ok(()),
        _ => Err("не удалось установить перехват клавиатуры и мыши".to_owned()),
    }
}

// Ends a dictation that is in progress when the hotkey is being changed.
fn release_if_active(state: &mut State) {
    if state.active {
        state.active = false;
        (state.on_trigger)(false);
    }
}

pub fn set_binding(binding: Binding) {
    if let Ok(mut guard) = STATE.lock() {
        if let Some(state) = guard.as_mut() {
            state.binding = binding;
            release_if_active(state);
        }
    }
}

pub fn set_capturing(capturing: bool) {
    if let Ok(mut guard) = STATE.lock() {
        if let Some(state) = guard.as_mut() {
            state.capturing = capturing;
            release_if_active(state);
        }
    }
}
