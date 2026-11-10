// Floating recording indicator: a small pill at the bottom centre of the
// screen with animated bars. It is a click-through layered window drawn by
// hand, living on its own thread so it works while the main window is hidden.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, GetDC, ReleaseDC, SelectObject, AC_SRC_ALPHA,
    AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::GetDpiForSystem;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, PeekMessageW, RegisterClassW, ShowWindow,
    SystemParametersInfoW, TranslateMessage, UpdateLayeredWindow, MSG, PM_REMOVE,
    SPI_GETWORKAREA, SW_HIDE, SW_SHOWNOACTIVATE, ULW_ALPHA, WNDCLASSW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

pub const HIDDEN: u8 = 0;
pub const RECORDING: u8 = 1;
pub const TRANSCRIBING: u8 = 2;

static STATE: AtomicU8 = AtomicU8::new(HIDDEN);
static ENABLED: AtomicBool = AtomicBool::new(true);
// Latest microphone level (f32 bits, roughly 0..1), written by the audio callback.
static LEVEL: AtomicU32 = AtomicU32::new(0);

pub fn set_state(state: u8) {
    STATE.store(state, Ordering::Relaxed);
}

pub fn set_enabled(enabled: bool) {
    ENABLED.store(enabled, Ordering::Relaxed);
}

pub fn set_level(level: f32) {
    LEVEL.store(level.to_bits(), Ordering::Relaxed);
}

// Logical size in pixels at 100% scaling.
const WIDTH: f32 = 128.0;
const HEIGHT: f32 = 36.0;
const BOTTOM_GAP: f32 = 28.0;
const BARS: usize = 11;

const BACKGROUND: [f32; 3] = [0.070, 0.074, 0.086];
const CREAM: [f32; 3] = [0.925, 0.929, 0.941];
const ACCENT: [f32; 3] = [0.345, 0.839, 0.627];

// Coverage (0..1) of a pixel centre by a rounded rectangle.
fn rounded_rect(px: f32, py: f32, cx: f32, cy: f32, hw: f32, hh: f32, radius: f32) -> f32 {
    let qx = (px - cx).abs() - (hw - radius);
    let qy = (py - cy).abs() - (hh - radius);
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    let distance = outside + qx.max(qy).min(0.0) - radius;
    (0.5 - distance).clamp(0.0, 1.0)
}

struct Canvas {
    width: usize,
    height: usize,
    // Premultiplied RGBA in floating point.
    pixels: Vec<[f32; 4]>,
}

impl Canvas {
    fn clear(&mut self) {
        self.pixels.fill([0.0; 4]);
    }

    fn shape(&mut self, color: [f32; 3], alpha: f32, coverage: impl Fn(f32, f32) -> f32) {
        for y in 0..self.height {
            for x in 0..self.width {
                let a = coverage(x as f32 + 0.5, y as f32 + 0.5) * alpha;
                if a <= 0.0 {
                    continue;
                }
                let pixel = &mut self.pixels[y * self.width + x];
                pixel[0] = color[0] * a + pixel[0] * (1.0 - a);
                pixel[1] = color[1] * a + pixel[1] * (1.0 - a);
                pixel[2] = color[2] * a + pixel[2] * (1.0 - a);
                pixel[3] = a + pixel[3] * (1.0 - a);
            }
        }
    }
}

fn draw(canvas: &mut Canvas, scale: f32, state: u8, level: f32, time: f32, opacity: f32) {
    canvas.clear();
    let w = canvas.width as f32;
    let h = canvas.height as f32;
    let (cx, cy) = (w / 2.0, h / 2.0);
    let radius = h / 2.0 - 1.0;

    canvas.shape(BACKGROUND, 0.95, |x, y| {
        rounded_rect(x, y, cx, cy, w / 2.0 - 1.0, h / 2.0 - 1.0, radius)
    });
    // Hairline border.
    canvas.shape([1.0, 1.0, 1.0], 0.10, |x, y| {
        let outer = rounded_rect(x, y, cx, cy, w / 2.0 - 1.0, h / 2.0 - 1.0, radius);
        let inner = rounded_rect(x, y, cx, cy, w / 2.0 - 2.0, h / 2.0 - 2.0, radius - 1.0);
        (outer - inner).max(0.0)
    });

    if state == TRANSCRIBING {
        // Three dots pulsing one after another.
        for i in 0..3 {
            let phase = time * 5.0 - i as f32 * 0.9;
            let pulse = 0.5 + 0.5 * phase.sin();
            let r = (2.6 + 1.0 * pulse) * scale;
            let x0 = cx + (i as f32 - 1.0) * 11.0 * scale;
            canvas.shape(ACCENT, 0.55 + 0.45 * pulse, |x, y| {
                rounded_rect(x, y, x0, cy, r, r, r)
            });
        }
    } else {
        let bar_w = 3.0 * scale;
        let step = 6.5 * scale;
        let max_h = h - 16.0 * scale;
        for i in 0..BARS {
            let offset = i as f32 - (BARS as f32 - 1.0) / 2.0;
            // Taller in the middle, with a per-bar wobble so it looks alive.
            let envelope = 1.0 - (offset.abs() / (BARS as f32 / 2.0)).powf(1.6) * 0.75;
            let wobble = 0.65 + 0.35 * (time * (7.0 + i as f32 * 1.3) + i as f32 * 1.7).sin();
            let bar_h = (3.0 * scale + max_h * level * envelope * wobble).min(max_h);
            let x0 = cx + offset * step;
            let color = if level > 0.04 { CREAM } else { ACCENT };
            canvas.shape(color, 0.95, |x, y| {
                rounded_rect(x, y, x0, cy, bar_w / 2.0, bar_h / 2.0, bar_w / 2.0)
            });
        }
    }

    for pixel in canvas.pixels.iter_mut() {
        for channel in pixel.iter_mut() {
            *channel *= opacity;
        }
    }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    DefWindowProcW(hwnd, message, wparam, lparam)
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe fn run() {
    let scale = GetDpiForSystem() as f32 / 96.0;
    let width = (WIDTH * scale).round() as i32;
    let height = (HEIGHT * scale).round() as i32;

    let class_name = wide("PentagonSpeakerOverlay");
    let instance = GetModuleHandleW(std::ptr::null());
    let mut class: WNDCLASSW = std::mem::zeroed();
    class.lpfnWndProc = Some(window_proc);
    class.hInstance = instance;
    class.lpszClassName = class_name.as_ptr();
    RegisterClassW(&class);

    let hwnd = CreateWindowExW(
        WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
        class_name.as_ptr(),
        class_name.as_ptr(),
        WS_POPUP,
        0,
        0,
        width,
        height,
        std::ptr::null_mut(),
        std::ptr::null_mut(),
        instance,
        std::ptr::null(),
    );
    if hwnd.is_null() {
        return;
    }

    let screen_dc = GetDC(std::ptr::null_mut());
    let memory_dc = CreateCompatibleDC(screen_dc);
    let mut info: BITMAPINFO = std::mem::zeroed();
    info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    info.bmiHeader.biWidth = width;
    // Negative height: rows go top to bottom.
    info.bmiHeader.biHeight = -height;
    info.bmiHeader.biPlanes = 1;
    info.bmiHeader.biBitCount = 32;
    info.bmiHeader.biCompression = BI_RGB;
    let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
    let bitmap = CreateDIBSection(
        memory_dc,
        &info,
        DIB_RGB_COLORS,
        &mut bits,
        std::ptr::null_mut(),
        0,
    );
    if bitmap.is_null() || bits.is_null() {
        ReleaseDC(std::ptr::null_mut(), screen_dc);
        return;
    }
    SelectObject(memory_dc, bitmap);
    let target = std::slice::from_raw_parts_mut(bits as *mut u32, (width * height) as usize);

    let mut canvas = Canvas {
        width: width as usize,
        height: height as usize,
        pixels: vec![[0.0; 4]; (width * height) as usize],
    };
    let started = Instant::now();
    let mut shown = false;
    let mut opacity = 0.0f32;
    let mut level = 0.0f32;
    let mut last_state = RECORDING;

    loop {
        let mut message: MSG = std::mem::zeroed();
        while PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }

        let state = if ENABLED.load(Ordering::Relaxed) {
            STATE.load(Ordering::Relaxed)
        } else {
            HIDDEN
        };
        let wanted = state != HIDDEN;
        if wanted {
            last_state = state;
        }
        // Fade in and out over roughly 150 ms.
        opacity = if wanted {
            (opacity + 0.22).min(1.0)
        } else {
            (opacity - 0.22).max(0.0)
        };

        if opacity <= 0.0 {
            if shown {
                ShowWindow(hwnd, SW_HIDE);
                shown = false;
            }
            level = 0.0;
            std::thread::sleep(Duration::from_millis(40));
            continue;
        }

        let raw = f32::from_bits(LEVEL.load(Ordering::Relaxed));
        let boosted = (raw * 9.0).min(1.0).sqrt();
        level = if boosted > level {
            level + (boosted - level) * 0.6
        } else {
            level * 0.86
        };

        draw(
            &mut canvas,
            scale,
            last_state,
            level,
            started.elapsed().as_secs_f32(),
            opacity,
        );
        for (out, pixel) in target.iter_mut().zip(canvas.pixels.iter()) {
            let channel = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
            *out = (channel(pixel[3]) << 24)
                | (channel(pixel[0]) << 16)
                | (channel(pixel[1]) << 8)
                | channel(pixel[2]);
        }

        let mut area: RECT = std::mem::zeroed();
        SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut area as *mut RECT as *mut _, 0);
        let position = POINT {
            x: area.left + (area.right - area.left - width) / 2,
            y: area.bottom - height - (BOTTOM_GAP * scale) as i32,
        };
        let size = SIZE {
            cx: width,
            cy: height,
        };
        let source = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        UpdateLayeredWindow(
            hwnd, screen_dc, &position, &size, memory_dc, &source, 0, &blend, ULW_ALPHA,
        );
        if !shown {
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            shown = true;
        }
        std::thread::sleep(Duration::from_millis(16));
    }
}

pub fn spawn() {
    std::thread::spawn(|| unsafe { run() });
}
