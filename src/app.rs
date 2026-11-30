use crate::audio;
use crate::engine;
use crate::history::{Entry, History};
use crate::hotkey::{self, Captured};
use crate::i18n::{self, tr};
use crate::overlay;
use crate::settings::{self, Lang, Mode, Settings};
use crate::winutil;
use crate::worker::{self, Cmd, ModelCheck, Shared, Status};
use eframe::egui;
use egui::{Color32, CornerRadius, Margin, RichText, Stroke};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

// The window has one fixed size; it is not resizable.
pub const WINDOW_SIZE: [f32; 2] = [430.0, 790.0];

const MENU_SHOW: &str = "show";
const MENU_QUIT: &str = "quit";
const HISTORY_LIMIT: u32 = 500;

// Backdrop picture: raw RGBA pixels, drawn very faintly behind the interface.
const BACKGROUND_PIXELS: &[u8] = include_bytes!("../assets/background_645x1050.rgba");
const BACKGROUND_SIZE: [usize; 2] = [645, 1050];
// 2% opacity.
const BACKGROUND_ALPHA: u8 = 5;
// Opened by the signature at the bottom of the window.
const AUTHOR_URL: &str = "https://github.com/unpleme";
// Pseudo id of the "last result" card shown when history is turned off.
const LAST_TEXT_ID: i64 = -1;

// Graphite palette with a parakeet-green accent.
const BG: Color32 = Color32::from_rgb(20, 21, 24);
const SURFACE: Color32 = Color32::from_rgb(30, 31, 36);
const SURFACE_HI: Color32 = Color32::from_rgb(44, 46, 53);
const BORDER: Color32 = Color32::from_rgb(58, 60, 68);
const TEXT: Color32 = Color32::from_rgb(236, 237, 240);
const MUTED: Color32 = Color32::from_rgb(139, 143, 153);
const ACCENT: Color32 = Color32::from_rgb(88, 214, 160);
const DANGER: Color32 = Color32::from_rgb(240, 110, 110);

enum UiEvent {
    Show,
    Quit,
}

#[derive(PartialEq, Clone, Copy)]
enum View {
    Home,
    Settings,
}

// Coarse status used to pick the tray icon colour.
#[derive(PartialEq, Clone, Copy)]
enum Light {
    Busy,
    Ready,
    Recording,
    Transcribing,
    Error,
}

fn light_of(status: &Status) -> Light {
    match status {
        Status::Downloading { .. }
        | Status::Updating { .. }
        | Status::Offline
        | Status::Cancelled
        | Status::Loading => {
            Light::Busy
        }
        Status::Ready => Light::Ready,
        Status::Recording => Light::Recording,
        Status::Transcribing => Light::Transcribing,
        Status::Unavailable | Status::Error(_) => Light::Error,
    }
}

fn light_color(light: Light) -> [u8; 3] {
    match light {
        Light::Busy => [139, 143, 153],
        Light::Ready => [88, 214, 160],
        Light::Recording => [235, 70, 60],
        Light::Transcribing => [235, 180, 80],
        Light::Error => [120, 50, 45],
    }
}

fn status_text(status: &Status) -> String {
    match status {
        Status::Downloading { pct, .. } => format!(
            "{} {:.0}%",
            tr("загрузка модели", "downloading the model"),
            pct * 100.0
        ),
        Status::Updating { pct, .. } => format!(
            "{} {:.0}%",
            tr("обновление модели", "updating the model"),
            pct * 100.0
        ),
        Status::Offline => tr("жду интернет для загрузки модели", "waiting for the network").to_owned(),
        Status::Cancelled => tr("загрузка отменена", "download cancelled").to_owned(),
        Status::Unavailable => tr("модель недоступна", "model unavailable").to_owned(),
        Status::Loading => tr("загрузка модели в память", "loading the model").to_owned(),
        Status::Ready => tr("готово к записи", "ready").to_owned(),
        Status::Recording => tr("идёт запись", "recording").to_owned(),
        Status::Transcribing => tr("распознавание", "transcribing").to_owned(),
        Status::Error(error) => format!("{}: {error}", tr("ошибка", "error")),
    }
}

// Filled circle with a soft edge, used for both the tray and the window icon.
fn circle_rgba(size: u32, color: [u8; 3]) -> Vec<u8> {
    let mut rgba = Vec::with_capacity((size * size * 4) as usize);
    let center = (size as f32 - 1.0) / 2.0;
    let radius = size as f32 / 2.0 - 1.5;
    for y in 0..size {
        for x in 0..size {
            let dx = x as f32 - center;
            let dy = y as f32 - center;
            let distance = (dx * dx + dy * dy).sqrt();
            let alpha = (radius - distance + 0.5).clamp(0.0, 1.0);
            rgba.extend_from_slice(&[color[0], color[1], color[2], (alpha * 255.0) as u8]);
        }
    }
    rgba
}

fn tray_icon_for(light: Light) -> Option<tray_icon::Icon> {
    tray_icon::Icon::from_rgba(circle_rgba(32, light_color(light)), 32, 32).ok()
}

pub fn window_icon() -> egui::IconData {
    egui::IconData {
        rgba: circle_rgba(64, light_color(Light::Ready)),
        width: 64,
        height: 64,
    }
}

fn serif() -> egui::FontFamily {
    egui::FontFamily::Name("serif".into())
}

// System fonts: Segoe UI for text (guaranteed Cyrillic), Segoe UI Semibold for headings.
fn install_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\segoeui.ttf") {
        fonts.font_data.insert(
            "segoe".to_owned(),
            Arc::new(egui::FontData::from_owned(bytes)),
        );
        if let Some(family) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
            family.insert(0, "segoe".to_owned());
        }
    }
    let mut heading = fonts
        .families
        .get(&egui::FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\seguisb.ttf") {
        fonts.font_data.insert(
            "segoe-semibold".to_owned(),
            Arc::new(egui::FontData::from_owned(bytes)),
        );
        heading.insert(0, "segoe-semibold".to_owned());
    }
    fonts.families.insert(serif(), heading);
    ctx.set_fonts(fonts);
}

fn install_theme(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG;
    visuals.window_fill = SURFACE;
    visuals.extreme_bg_color = Color32::from_rgb(14, 15, 17);
    visuals.override_text_color = Some(TEXT);
    visuals.selection.bg_fill = Color32::from_rgb(36, 112, 84);
    visuals.selection.stroke = Stroke::new(1.0, TEXT);
    visuals.hyperlink_color = ACCENT;
    let radius = CornerRadius::same(8);
    visuals.widgets.noninteractive.corner_radius = radius;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
    visuals.widgets.inactive.corner_radius = radius;
    visuals.widgets.inactive.weak_bg_fill = SURFACE_HI;
    visuals.widgets.inactive.bg_fill = SURFACE_HI;
    visuals.widgets.inactive.bg_stroke = Stroke::NONE;
    visuals.widgets.hovered.corner_radius = radius;
    visuals.widgets.hovered.weak_bg_fill = BORDER;
    visuals.widgets.hovered.bg_fill = BORDER;
    visuals.widgets.hovered.bg_stroke = Stroke::NONE;
    visuals.widgets.active.corner_radius = radius;
    visuals.widgets.active.weak_bg_fill = Color32::from_rgb(36, 112, 84);
    visuals.widgets.active.bg_fill = Color32::from_rgb(36, 112, 84);
    visuals.widgets.active.bg_stroke = Stroke::NONE;
    visuals.widgets.open.corner_radius = radius;
    visuals.widgets.open.weak_bg_fill = SURFACE_HI;
    ctx.set_visuals(visuals);

    ctx.style_mut_of(egui::Theme::Dark, |style| {
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        style.spacing.button_padding = egui::vec2(10.0, 4.0);
        style.text_styles.insert(
            egui::TextStyle::Body,
            egui::FontId::new(14.0, egui::FontFamily::Proportional),
        );
        style.text_styles.insert(
            egui::TextStyle::Button,
            egui::FontId::new(13.5, egui::FontFamily::Proportional),
        );
        style.text_styles.insert(
            egui::TextStyle::Small,
            egui::FontId::new(12.0, egui::FontFamily::Proportional),
        );
        style
            .text_styles
            .insert(egui::TextStyle::Heading, egui::FontId::new(21.0, serif()));
    });
}

fn card<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new()
        .fill(Color32::from_rgba_unmultiplied(30, 31, 36, 205))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

fn keycap(ui: &mut egui::Ui, text: &str) {
    egui::Frame::new()
        .fill(SURFACE_HI)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(8, 2))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(13.0).strong());
        });
}

fn section(ui: &mut egui::Ui, title: &str) {
    ui.add_space(4.0);
    ui.label(RichText::new(title).small().color(MUTED));
}

fn hint(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).small().color(MUTED));
}

fn small_button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.add(egui::Button::new(RichText::new(text).small()))
}

// Copy button that turns into a check mark right after it was used.
// Both states share one width so the row does not jump.
fn copy_button(ui: &mut egui::Ui, done: bool) -> egui::Response {
    let text = if done {
        RichText::new("\u{2714}").small().color(ACCENT)
    } else {
        RichText::new(tr("Копировать", "Copy")).small()
    };
    let width = if i18n::is_english() { 52.0 } else { 88.0 };
    ui.add(egui::Button::new(text).min_size(egui::vec2(width, 0.0)))
}

// Small on/off switch.
fn toggle(ui: &mut egui::Ui, on: &mut bool) -> egui::Response {
    let size = egui::vec2(38.0, 22.0);
    let (rect, mut response) = ui.allocate_exact_size(size, egui::Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let t = ui.ctx().animate_bool_responsive(response.id, *on);
    let track = Color32::from_rgb(
        egui::lerp(SURFACE_HI.r() as f32..=ACCENT.r() as f32, t) as u8,
        egui::lerp(SURFACE_HI.g() as f32..=ACCENT.g() as f32, t) as u8,
        egui::lerp(SURFACE_HI.b() as f32..=ACCENT.b() as f32, t) as u8,
    );
    ui.painter()
        .rect_filled(rect, CornerRadius::same(11), track);
    let x = egui::lerp(rect.left() + 11.0..=rect.right() - 11.0, t);
    ui.painter()
        .circle_filled(egui::pos2(x, rect.center().y), 7.5, Color32::WHITE);
    response
}

// A settings line: title on the left, control on the right.
fn row(ui: &mut egui::Ui, title: &str, right: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        ui.set_min_height(26.0);
        ui.label(title);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), right);
    });
}

// History retention choices: (hours, label). -1 means history is off, 0 forever.
fn retention_options() -> [(i64, &'static str); 6] {
    [
        (-1, tr("Не сохранять", "Do not save")),
        (0, tr("Хранить всегда", "Keep forever")),
        (1, tr("Удалять через час", "Delete after 1 hour")),
        (24, tr("Удалять через день", "Delete after 1 day")),
        (168, tr("Удалять через неделю", "Delete after 7 days")),
        (720, tr("Удалять через месяц", "Delete after 30 days")),
    ]
}

pub struct App {
    settings: Settings,
    shared: Arc<Mutex<Shared>>,
    tx: Sender<Cmd>,
    ui_rx: Receiver<UiEvent>,
    capture_rx: Receiver<Captured>,
    tray: Option<TrayIcon>,
    tray_light: Option<Light>,
    menu_show: MenuItem,
    menu_quit: MenuItem,
    hotkey_error: String,
    capturing: bool,
    devices: Vec<String>,
    view: View,
    db: Option<History>,
    history: Vec<Entry>,
    history_rev: Option<u64>,
    autostart: bool,
    error: String,
    background: egui::TextureHandle,
    // Changed model files waiting for the user's answer in the update dialog.
    update_prompt: Option<Vec<String>>,
    // The dialog is shown once per start, or again after a manual check.
    update_prompted: bool,
    // When the user pressed Cancel during the model download.
    cancel_requested: Option<Instant>,
    // Entry whose Copy button currently shows a check mark, and since when.
    copied: Option<(i64, Instant)>,
    // Number of initial frames on which the window must be hidden again.
    hide_frames: u8,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, start_hidden: bool, open_settings: bool) -> Self {
        let ctx = cc.egui_ctx.clone();
        install_fonts(&ctx);
        install_theme(&ctx);

        let settings = Settings::load();
        i18n::set_language(settings.language);
        let shared = Arc::new(Mutex::new(Shared::new()));
        let (tx, rx) = channel::<Cmd>();
        let (ui_tx, ui_rx) = channel::<UiEvent>();

        overlay::set_enabled(settings.overlay);
        overlay::spawn();
        worker::spawn(rx, shared.clone(), ctx.clone(), settings.clone());

        // Hotkey events go straight to the worker, independent of the window.
        let hotkey_tx = tx.clone();
        let (capture_tx, capture_rx) = channel::<Captured>();
        let capture_ctx = ctx.clone();
        let installed = hotkey::install(
            settings.binding,
            Box::new(move |pressed| {
                let _ = hotkey_tx.send(if pressed { Cmd::Press } else { Cmd::Release });
            }),
            Box::new(move |captured| {
                let _ = capture_tx.send(captured);
                capture_ctx.request_repaint();
            }),
        );

        let menu_tx = ui_tx.clone();
        let menu_ctx = ctx.clone();
        MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
            let id: &str = event.id.as_ref();
            let ui_event = match id {
                MENU_SHOW => UiEvent::Show,
                MENU_QUIT => UiEvent::Quit,
                _ => return,
            };
            let _ = menu_tx.send(ui_event);
            menu_ctx.request_repaint();
        }));

        let tray_tx = ui_tx;
        let tray_ctx = ctx.clone();
        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let _ = tray_tx.send(UiEvent::Show);
                tray_ctx.request_repaint();
            }
        }));

        let mut app = Self {
            settings,
            shared,
            tx,
            ui_rx,
            capture_rx,
            tray: None,
            tray_light: None,
            menu_show: MenuItem::with_id(MENU_SHOW, tr("Открыть", "Open"), true, None),
            menu_quit: MenuItem::with_id(MENU_QUIT, tr("Выход", "Quit"), true, None),
            hotkey_error: installed.err().unwrap_or_default(),
            capturing: false,
            devices: Vec::new(),
            view: if open_settings {
                View::Settings
            } else {
                View::Home
            },
            db: None,
            history: Vec::new(),
            history_rev: None,
            autostart: winutil::autostart_enabled(),
            error: String::new(),
            background: ctx.load_texture(
                "background",
                egui::ColorImage::from_rgba_unmultiplied(BACKGROUND_SIZE, BACKGROUND_PIXELS),
                egui::TextureOptions::LINEAR,
            ),
            update_prompt: None,
            update_prompted: false,
            cancel_requested: None,
            copied: None,
            hide_frames: if start_hidden { 2 } else { 0 },
        };

        app.build_tray();
        app.refresh_devices();
        match History::open() {
            Ok(db) => app.db = Some(db),
            Err(error) => {
                app.error = format!("{}: {error}", tr("История недоступна", "History unavailable"))
            }
        }
        app
    }

    fn build_tray(&mut self) {
        let menu = Menu::new();
        if menu.append(&self.menu_show).is_err() || menu.append(&self.menu_quit).is_err() {
            self.error = tr("Не удалось создать меню в трее", "Could not create the tray menu")
                .to_owned();
            return;
        }
        let mut builder = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_tooltip("PentagonSpeaker");
        if let Some(icon) = tray_icon_for(Light::Busy) {
            builder = builder.with_icon(icon);
        }
        match builder.build() {
            Ok(tray) => self.tray = Some(tray),
            Err(error) => {
                self.error = format!(
                    "{}: {error}",
                    tr("Не удалось создать значок в трее", "Could not create the tray icon")
                )
            }
        }
    }

    fn refresh_devices(&mut self) {
        // Enumerate on a separate thread: the UI thread has its own COM mode.
        self.devices = std::thread::spawn(audio::input_device_names)
            .join()
            .unwrap_or_default();
    }

    fn settings_changed(&mut self) {
        if let Err(error) = self.settings.save() {
            self.error = format!(
                "{}: {error}",
                tr("Не удалось сохранить настройки", "Could not save settings")
            );
        }
        i18n::set_language(self.settings.language);
        self.menu_show.set_text(tr("Открыть", "Open"));
        self.menu_quit.set_text(tr("Выход", "Quit"));
        // Forces the tray tooltip to be rebuilt in the new language.
        self.tray_light = None;
        overlay::set_enabled(self.settings.overlay);
        let _ = self.tx.send(Cmd::Settings(self.settings.clone()));
    }

    fn reload_history(&mut self) {
        if let Some(db) = &self.db {
            match db.list(HISTORY_LIMIT) {
                Ok(entries) => self.history = entries,
                Err(error) => {
                    self.error =
                        format!("{}: {error}", tr("История недоступна", "History unavailable"))
                }
            }
        }
    }

    fn copy(&mut self, id: i64, text: &str) {
        let copied = arboard::Clipboard::new().and_then(|mut c| c.set_text(text.to_owned()));
        match copied {
            Ok(()) => self.copied = Some((id, Instant::now())),
            Err(error) => {
                self.error = format!(
                    "{}: {error}",
                    tr("Не удалось записать в буфер обмена", "Could not write to the clipboard")
                );
            }
        }
    }

    // Applies the key or mouse button reported by the hook in capture mode.
    fn apply_capture(&mut self, captured: Captured) {
        self.capturing = false;
        let Captured::Binding(binding) = captured else {
            return;
        };
        if let Some(problem) = binding.problem() {
            self.hotkey_error = problem.to_owned();
            return;
        }
        self.hotkey_error.clear();
        self.settings.binding = binding;
        hotkey::set_binding(binding);
        self.settings_changed();
    }

    fn cancel_button(&mut self, ui: &mut egui::Ui) {
        if self.cancel_requested.is_some() {
            hint(ui, tr("Отменяю загрузку", "Cancelling the download"));
        } else if ui.button(tr("Отменить", "Cancel")).clicked() {
            engine::cancel_download();
            self.cancel_requested = Some(Instant::now());
        }
    }

    // After a cancelled download: the files are gone, say why and close.
    fn quit_without_model(&mut self) -> ! {
        winutil::message_box(
            "PentagonSpeaker",
            tr(
                "Без модели программа не может работать. Скачанные файлы удалены. Программа закрывается.",
                "The app cannot work without the model. Downloaded files were removed. The app will now close.",
            ),
        );
        self.tray = None;
        std::process::exit(0);
    }

    // The big card on the home view: what to do, or what is happening now.
    fn hero(&mut self, ui: &mut egui::Ui, status: &Status) {
        card(ui, |ui| match status {
            Status::Ready => {
                let (verb, text) = match self.settings.mode {
                    Mode::Hold => (
                        tr("Удерживайте", "Hold"),
                        tr("Говорите, затем отпустите.", "Speak, then release."),
                    ),
                    Mode::Toggle => (
                        tr("Нажмите", "Press"),
                        tr("Говорите и нажмите ещё раз.", "Speak, then press again."),
                    ),
                };
                // Plain horizontal layout centres the text against the key caps.
                ui.horizontal(|ui| {
                    ui.label(verb);
                    for part in self.settings.binding.label().split(" + ") {
                        keycap(ui, part);
                    }
                });
                hint(ui, text);
            }
            Status::Recording => {
                ui.label(RichText::new(tr("Слушаю", "Listening")).size(18.0).color(ACCENT));
                hint(
                    ui,
                    match self.settings.mode {
                        Mode::Hold => tr(
                            "Отпустите клавишу, когда закончите.",
                            "Release the key when you are done.",
                        ),
                        Mode::Toggle => tr(
                            "Нажмите клавишу ещё раз, когда закончите.",
                            "Press the key again when you are done.",
                        ),
                    },
                );
            }
            Status::Transcribing => {
                ui.label(
                    RichText::new(tr("Распознаю", "Transcribing"))
                        .size(18.0)
                        .color(ACCENT),
                );
            }
            Status::Loading => {
                ui.label(tr("Загружаю модель в память", "Loading the model"));
                hint(ui, tr("Обычно это несколько секунд.", "This takes a few seconds."));
            }
            Status::Downloading { file, pct } => {
                ui.label(tr(
                    "Скачиваю модель распознавания",
                    "Downloading the speech model",
                ));
                ui.add(egui::ProgressBar::new(*pct).fill(ACCENT).desired_height(6.0));
                hint(
                    ui,
                    &format!(
                        "{file}, {:.0}%. {}",
                        pct * 100.0,
                        tr("Нужно один раз.", "Needed only once.")
                    ),
                );
                self.cancel_button(ui);
            }
            Status::Cancelled => {
                ui.label(tr("Загрузка отменена", "Download cancelled"));
            }
            Status::Updating { file, pct } => {
                ui.label(tr(
                    "Обновляю модель распознавания",
                    "Updating the speech model",
                ));
                ui.add(egui::ProgressBar::new(*pct).fill(ACCENT).desired_height(6.0));
                hint(ui, &format!("{file}, {:.0}%", pct * 100.0));
                // Stops only the update; the current model stays in place.
                if ui.button(tr("Отмена", "Cancel")).clicked() {
                    engine::cancel_download();
                }
            }
            Status::Unavailable => {
                ui.label(
                    RichText::new(tr(
                        "Модель распознавания недоступна",
                        "The speech model is unavailable",
                    ))
                    .color(DANGER),
                );
                hint(
                    ui,
                    tr(
                        "Интернет есть, но файла модели по прежнему адресу больше нет. Скорее всего, нужна новая версия программы.",
                        "The internet works, but the model file is no longer at its address. A newer version of the app is most likely needed.",
                    ),
                );
                if ui.button(tr("Повторить", "Retry")).clicked() {
                    let _ = self.tx.send(Cmd::Retry);
                }
            }
            Status::Offline => {
                ui.label(tr(
                    "Скачиваю модель распознавания, подождите",
                    "Downloading the speech model, please wait",
                ));
                hint(
                    ui,
                    tr(
                        "Нет соединения с интернетом или сервер не отвечает. Повторяю попытку автоматически.",
                        "No internet connection, or the server is not responding. Retrying automatically.",
                    ),
                );
                self.cancel_button(ui);
            }
            Status::Error(error) => {
                ui.label(RichText::new(error).color(DANGER));
                if ui.button(tr("Повторить", "Retry")).clicked() {
                    let _ = self.tx.send(Cmd::Retry);
                }
            }
        });
    }

    fn home_view(&mut self, ui: &mut egui::Ui, status: &Status, note: &str) {
        ui.horizontal(|ui| {
            ui.heading("PentagonSpeaker");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button(tr("Настройки", "Settings")).clicked() {
                    self.view = View::Settings;
                }
            });
        });
        ui.add_space(4.0);

        self.hero(ui, status);
        if !self.hotkey_error.is_empty() {
            ui.label(RichText::new(&self.hotkey_error).small().color(DANGER));
        }
        if !self.error.is_empty() {
            ui.label(RichText::new(&self.error).small().color(DANGER));
        }

        if !note.is_empty() {
            hint(ui, note);
        }

        // The Copy button of a just-copied entry shows a check mark for a moment.
        let copied_id = match self.copied {
            Some((id, at)) if at.elapsed() < Duration::from_millis(1500) => {
                ui.ctx().request_repaint_after(Duration::from_millis(200));
                Some(id)
            }
            _ => {
                self.copied = None;
                None
            }
        };

        let mut copy_text: Option<(i64, String)> = None;
        let mut delete_id: Option<i64> = None;
        let mut clear = false;

        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr("Недавнее", "Recent")).small().color(MUTED));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if !self.history.is_empty()
                    && small_button(ui, tr("Очистить всё", "Clear all")).clicked()
                {
                    clear = true;
                }
            });
        });

        egui::ScrollArea::vertical()
            .id_salt("history")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if !self.settings.save_history {
                    let last_text = self
                        .shared
                        .lock()
                        .map(|s| s.last_text.clone())
                        .unwrap_or_default();
                    if !last_text.is_empty() {
                        card(ui, |ui| {
                            ui.add(egui::Label::new(&last_text).wrap());
                            if copy_button(ui, copied_id == Some(LAST_TEXT_ID)).clicked() {
                                copy_text = Some((LAST_TEXT_ID, last_text.clone()));
                            }
                        });
                    }
                    hint(
                        ui,
                        tr(
                            "История выключена в настройках.",
                            "History is turned off in settings.",
                        ),
                    );
                }
                if self.history.is_empty() && self.settings.save_history {
                    ui.add_space(20.0);
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new(tr(
                                "Здесь появится распознанный текст.",
                                "Your dictations will appear here.",
                            ))
                            .color(MUTED),
                        );
                    });
                }
                for entry in &self.history {
                    // Each card gets its own id scope so its buttons keep
                    // stable identities while the list changes.
                    ui.push_id(entry.id, |ui| {
                        card(ui, |ui| {
                            ui.add(egui::Label::new(&entry.text).wrap());
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(&entry.ts).small().color(MUTED));
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if small_button(ui, tr("Удалить", "Delete")).clicked() {
                                            delete_id = Some(entry.id);
                                        }
                                        if copy_button(ui, copied_id == Some(entry.id)).clicked() {
                                            copy_text = Some((entry.id, entry.text.clone()));
                                        }
                                    },
                                );
                            });
                        });
                    });
                }
            });

        if let Some((id, text)) = copy_text {
            self.copy(id, &text);
        }
        if delete_id.is_some() || clear {
            if let Some(db) = &self.db {
                let result = match delete_id {
                    Some(id) => db.delete(id),
                    None => db.clear(),
                };
                if let Err(error) = result {
                    self.error = format!(
                        "{}: {error}",
                        tr("Не удалось изменить историю", "Could not change history")
                    );
                }
            }
            self.reload_history();
        }
    }

    fn settings_view(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading(tr("Настройки", "Settings"));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button(tr("Назад", "Back")).clicked() {
                    if self.capturing {
                        hotkey::set_capturing(false);
                        self.capturing = false;
                    }
                    self.view = View::Home;
                }
            });
        });

        let mut changed = false;
        let mut change_folder = false;
        let mut check_model = false;
        egui::ScrollArea::vertical()
            .id_salt("settings")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                section(ui, tr("Запись", "Recording"));
                card(ui, |ui| {
                    let label = self.settings.binding.label();
                    let mut start_capture = false;
                    let mut cancel_capture = false;
                    let capturing = self.capturing;
                    row(ui, tr("Горячая клавиша", "Hotkey"), |ui| {
                        if capturing {
                            if ui.button(tr("Отмена", "Cancel")).clicked() {
                                cancel_capture = true;
                            }
                            ui.label(
                                RichText::new(tr("жду нажатия", "press a key")).color(ACCENT),
                            );
                        } else {
                            if ui.button(tr("Изменить", "Change")).clicked() {
                                start_capture = true;
                            }
                            // Right-to-left layout: add key caps in reverse order.
                            for part in label.rsplit(" + ") {
                                keycap(ui, part);
                            }
                        }
                    });
                    if start_capture {
                        self.hotkey_error.clear();
                        self.capturing = true;
                        hotkey::set_capturing(true);
                    }
                    if cancel_capture {
                        hotkey::set_capturing(false);
                        self.capturing = false;
                    }
                    if self.capturing {
                        hint(
                            ui,
                            tr(
                                "Клавиши или средняя и боковые кнопки мыши. Esc отменяет.",
                                "Keys, or the middle and side mouse buttons. Esc cancels.",
                            ),
                        );
                    }
                    if !self.hotkey_error.is_empty() {
                        ui.label(RichText::new(&self.hotkey_error).small().color(DANGER));
                    }

                    ui.separator();
                    let mode = &mut self.settings.mode;
                    row(ui, tr("Режим", "Mode"), |ui| {
                        changed |= ui
                            .selectable_value(mode, Mode::Toggle, tr("Переключение", "Toggle"))
                            .changed();
                        changed |= ui
                            .selectable_value(mode, Mode::Hold, tr("Удержание", "Hold"))
                            .changed();
                    });

                    ui.separator();
                    let mut refresh = false;
                    row(ui, tr("Микрофон", "Microphone"), |ui| {
                        if small_button(ui, tr("Обновить", "Refresh")).clicked() {
                            refresh = true;
                        }
                        let selected = self
                            .settings
                            .input_device
                            .clone()
                            .unwrap_or_else(|| tr("По умолчанию", "Default").to_owned());
                        egui::ComboBox::from_id_salt("input_device")
                            .selected_text(selected)
                            .width(190.0)
                            .truncate()
                            .show_ui(ui, |ui| {
                                changed |= ui
                                    .selectable_value(
                                        &mut self.settings.input_device,
                                        None,
                                        tr("По умолчанию", "Default"),
                                    )
                                    .changed();
                                for name in &self.devices {
                                    changed |= ui
                                        .selectable_value(
                                            &mut self.settings.input_device,
                                            Some(name.clone()),
                                            name,
                                        )
                                        .changed();
                                }
                            });
                    });
                    if refresh {
                        self.refresh_devices();
                    }
                });

                section(ui, tr("Результат", "Output"));
                card(ui, |ui| {
                    let settings = &mut self.settings;
                    row(ui, tr("Отправлять текст", "Send text to"), |ui| {
                        changed |= ui
                            .selectable_value(
                                &mut settings.auto_paste,
                                true,
                                tr("В поле ввода", "Input field"),
                            )
                            .changed();
                        changed |= ui
                            .selectable_value(
                                &mut settings.auto_paste,
                                false,
                                tr("В буфер", "Clipboard"),
                            )
                            .changed();
                    });
                    if settings.auto_paste {
                        hint(
                            ui,
                            tr(
                                "Если поля ввода нет, текст останется в буфере обмена.",
                                "With no input field focused the text stays in the clipboard.",
                            ),
                        );
                    }

                    ui.separator();
                    let options = retention_options();
                    let mut current: i64 = if settings.save_history {
                        settings.retention_hours as i64
                    } else {
                        -1
                    };
                    let before = current;
                    row(ui, tr("История", "History"), |ui| {
                        let selected = options
                            .iter()
                            .find(|(value, _)| *value == current)
                            .map(|(_, label)| *label)
                            .unwrap_or(options[1].1);
                        egui::ComboBox::from_id_salt("retention")
                            .selected_text(selected)
                            .width(210.0)
                            .show_ui(ui, |ui| {
                                for (value, label) in options {
                                    ui.selectable_value(&mut current, value, label);
                                }
                            });
                    });
                    if current != before {
                        settings.save_history = current >= 0;
                        settings.retention_hours = current.max(0) as u32;
                        changed = true;
                    }
                });

                section(ui, tr("Программа", "App"));
                card(ui, |ui| {
                    let settings = &mut self.settings;
                    row(ui, tr("Индикатор на экране", "On-screen indicator"), |ui| {
                        changed |= toggle(ui, &mut settings.overlay).changed()
                    });
                    ui.separator();
                    row(ui, tr("Звуковые сигналы", "Sound cues"), |ui| {
                        changed |= toggle(ui, &mut settings.sounds).changed()
                    });
                    ui.separator();
                    let mut autostart_changed = false;
                    let autostart = &mut self.autostart;
                    row(ui, tr("Запускать вместе с Windows", "Start with Windows"), |ui| {
                        autostart_changed = toggle(ui, autostart).changed()
                    });
                    if autostart_changed {
                        if let Err(error) = winutil::set_autostart(self.autostart) {
                            self.error = format!(
                                "{}: {error}",
                                tr("Не удалось изменить автозапуск", "Could not change autostart")
                            );
                            self.autostart = winutil::autostart_enabled();
                        }
                    }
                    ui.separator();
                    row(
                        ui,
                        tr("Сворачивать в трей при закрытии", "Close button hides to tray"),
                        |ui| changed |= toggle(ui, &mut settings.minimize_to_tray).changed(),
                    );
                    ui.separator();
                    let mut pick = false;
                    let folder = settings::data_dir().display().to_string();
                    row(ui, tr("Папка данных", "Data folder"), |ui| {
                        if small_button(ui, tr("Изменить", "Change")).clicked() {
                            pick = true;
                        }
                    });
                    // The path gets its own line: next to the title it does not align.
                    ui.add(
                        egui::Label::new(RichText::new(&folder).small().color(MUTED)).truncate(),
                    )
                    .on_hover_text(&folder);
                    if pick {
                        change_folder = true;
                    }
                    ui.separator();
                    let model_check = self
                        .shared
                        .lock()
                        .map(|s| s.model_check.clone())
                        .unwrap_or(ModelCheck::Idle);
                    let mut check_now = false;
                    row(ui, tr("Модель распознавания", "Speech model"), |ui| {
                        let busy = model_check == ModelCheck::Checking;
                        if ui
                            .add_enabled(
                                !busy,
                                egui::Button::new(
                                    RichText::new(tr("Проверить обновление", "Check for update"))
                                        .small(),
                                ),
                            )
                            .clicked()
                        {
                            check_now = true;
                        }
                    });
                    let state = match model_check {
                        ModelCheck::Idle => "",
                        ModelCheck::Checking => tr("Проверяю", "Checking"),
                        ModelCheck::UpToDate => tr("Модель актуальна", "The model is up to date"),
                        ModelCheck::Available(_) => {
                            tr("Доступна обновлённая модель", "An updated model is available")
                        }
                        ModelCheck::Failed => tr(
                            "Не удалось проверить: нет соединения с сервером",
                            "Could not check: no connection to the server",
                        ),
                        ModelCheck::LayoutChanged => tr(
                            "Состав файлов модели на сервере изменился. Текущая модель работает, для новой нужна новая версия программы.",
                            "The set of model files on the server has changed. The current model keeps working; a new one needs a newer version of the app.",
                        ),
                    };
                    if !state.is_empty() {
                        hint(ui, state);
                    }
                    if check_now {
                        check_model = true;
                    }
                    ui.separator();
                    row(ui, tr("Язык интерфейса", "Interface language"), |ui| {
                        changed |= ui
                            .selectable_value(&mut settings.language, Lang::En, "English")
                            .changed();
                        changed |= ui
                            .selectable_value(&mut settings.language, Lang::Ru, "Русский")
                            .changed();
                    });
                });

                if !self.error.is_empty() {
                    ui.label(RichText::new(&self.error).small().color(DANGER));
                }
            });

        if changed {
            self.settings_changed();
        }
        if change_folder {
            self.change_data_folder();
        }
        if check_model {
            // A manual check may show the update dialog again.
            self.update_prompted = false;
            let _ = self.tx.send(Cmd::CheckModel);
        }
    }

    // Lets the user pick a folder and moves settings, history and the model there.
    fn change_data_folder(&mut self) {
        let Some(dir) = winutil::pick_folder(
            tr(
                "Папка для настроек, истории и модели",
                "Folder for settings, history and the model",
            ),
            &settings::data_dir(),
        ) else {
            return;
        };
        // The history database must be closed while its file is being moved.
        self.db = None;
        if let Err(error) = settings::change_data_dir(&dir) {
            self.error = format!(
                "{}: {error}",
                tr("Не удалось перенести данные", "Could not move the data")
            );
        }
        self.db = History::open().ok();
        self.reload_history();
    }
}

impl eframe::App for App {
    // Runs even while the window is hidden, so tray handling lives here.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        while let Ok(event) = self.ui_rx.try_recv() {
            match event {
                UiEvent::Show => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
                UiEvent::Quit => {
                    // Remove the tray icon before leaving, otherwise it lingers.
                    self.tray = None;
                    std::process::exit(0);
                }
            }
        }

        while let Ok(captured) = self.capture_rx.try_recv() {
            self.apply_capture(captured);
        }

        let (status, rev, model_check) = match self.shared.lock() {
            Ok(shared) => (
                shared.status.clone(),
                shared.history_rev,
                shared.model_check.clone(),
            ),
            Err(_) => return,
        };

        // A changed model: bring the window up and ask once.
        if let ModelCheck::Available(files) = model_check {
            if !self.update_prompted {
                self.update_prompted = true;
                self.update_prompt = Some(files);
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            }
        }
        if let Some(at) = self.cancel_requested {
            // The worker confirms once the files are removed. If the network
            // call is stuck it cannot answer, so give up waiting after a while.
            if status == Status::Cancelled {
                self.quit_without_model();
            }
            if at.elapsed() > Duration::from_secs(4) {
                engine::remove_model();
                self.quit_without_model();
            }
            ctx.request_repaint_after(Duration::from_millis(200));
        }

        let light = light_of(&status);
        if self.tray_light != Some(light) {
            self.tray_light = Some(light);
            if let Some(tray) = &self.tray {
                let _ = tray.set_icon(tray_icon_for(light));
                let _ = tray.set_tooltip(Some(format!("PentagonSpeaker: {}", status_text(&status))));
            }
        }
        if self.history_rev != Some(rev) {
            self.history_rev = Some(rev);
            self.reload_history();
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        // eframe always shows the window after its first painted frame, so a
        // hidden start has to hide it again during the first frames.
        if self.hide_frames > 0 {
            self.hide_frames -= 1;
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            ctx.request_repaint();
        }

        // The close button either hides the window to the tray or quits,
        // depending on the setting.
        if ctx.input(|input| input.viewport().close_requested()) {
            if self.settings.minimize_to_tray {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            } else {
                // Remove the tray icon before leaving, otherwise it lingers.
                self.tray = None;
                std::process::exit(0);
            }
        }

        let (status, note) = match self.shared.lock() {
            Ok(shared) => (shared.status.clone(), shared.note.clone()),
            Err(_) => (Status::Error("internal error".to_owned()), String::new()),
        };

        if self.update_prompt.is_some() {
            let mut answer: Option<bool> = None;
            egui::Modal::new(egui::Id::unique("model_update")).show(&ctx, |ui| {
                ui.set_width(300.0);
                ui.label(
                    RichText::new(tr(
                        "Доступна обновлённая модель",
                        "An updated model is available",
                    ))
                    .size(16.0)
                    .strong(),
                );
                ui.label(tr(
                    "Файлы модели распознавания на сервере изменились. Обновить?",
                    "The speech model files on the server have changed. Update?",
                ));
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if ui.button(tr("Да", "Yes")).clicked() {
                        answer = Some(true);
                    }
                    if ui.button(tr("Нет", "No")).clicked() {
                        answer = Some(false);
                    }
                });
            });
            if let Some(accepted) = answer {
                let files = self.update_prompt.take().unwrap_or_default();
                if accepted {
                    let _ = self.tx.send(Cmd::UpdateModel(files));
                }
            }
        }

        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(BG)
                    .inner_margin(Margin::symmetric(18, 12)),
            )
            .show(ui, |ui| {
                // Faint backdrop picture over the whole window.
                ui.painter().image(
                    self.background.id(),
                    ui.clip_rect(),
                    egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                    Color32::from_white_alpha(BACKGROUND_ALPHA),
                );
                // Author signature pinned to the bottom; the view fills the rest.
                ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
                    // Plain text that opens the profile: only the cursor
                    // changes on hover, there is no underline.
                    let signature = ui
                        .add(
                            egui::Label::new(
                                RichText::new(tr("Сделал @unpleme", "Made by @unpleme"))
                                    .small()
                                    .color(MUTED),
                            )
                            .selectable(false)
                            .sense(egui::Sense::click()),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    if signature.clicked() {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(AUTHOR_URL));
                    }
                    ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                        match self.view {
                            View::Home => self.home_view(ui, &status, &note),
                            View::Settings => self.settings_view(ui),
                        }
                    });
                });
            });
    }
}
