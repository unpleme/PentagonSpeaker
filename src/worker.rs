use crate::audio::{Recorder, TARGET_RATE};
use crate::engine::{self, Engine};
use crate::history::History;
use crate::i18n::tr;
use crate::overlay;
use crate::sound;
use crate::settings::{Mode, Settings};
use crate::winutil;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub enum Cmd {
    Press,
    Release,
    Settings(Settings),
    Retry,
}

#[derive(Clone, PartialEq)]
pub enum Status {
    Downloading { file: String, pct: f32 },
    // The model download failed; it is retried automatically.
    Offline,
    // The model is no longer at its download address.
    Unavailable,
    // The user cancelled the download; downloaded files are already removed.
    Cancelled,
    Loading,
    Ready,
    Recording,
    Transcribing,
    Error(String),
}

pub struct Shared {
    pub status: Status,
    // Short message about the outcome of the last dictation.
    pub note: String,
    pub last_text: String,
    // Bumped whenever the history database changes.
    pub history_rev: u64,
}

impl Shared {
    pub fn new() -> Self {
        Self {
            status: Status::Loading,
            note: String::new(),
            last_text: String::new(),
            history_rev: 0,
        }
    }
}

struct Worker {
    rx: Receiver<Cmd>,
    shared: Arc<Mutex<Shared>>,
    ctx: eframe::egui::Context,
    settings: Settings,
}

impl Worker {
    fn update(&self, change: impl FnOnce(&mut Shared)) {
        if let Ok(mut shared) = self.shared.lock() {
            change(&mut shared);
        }
        self.ctx.request_repaint();
    }

    fn set_status(&self, status: Status) {
        self.update(|s| s.status = status);
    }

    // Downloads the model if needed and loads it. A failed download is
    // retried on its own every few seconds, so the app recovers as soon as
    // the network is back. A failed load waits for Retry.
    fn prepare(&mut self) -> Option<Engine> {
        loop {
            if !engine::model_present() {
                let downloaded = engine::download_model(&|file, pct| {
                    self.set_status(Status::Downloading {
                        file: file.to_owned(),
                        pct,
                    });
                });
                if engine::download_cancelled() {
                    engine::remove_model();
                    self.set_status(Status::Cancelled);
                    return None;
                }
                if matches!(downloaded, Err(engine::DownloadError::Unavailable)) {
                    // The address is dead; retrying on a timer is pointless.
                    self.set_status(Status::Unavailable);
                    loop {
                        match self.rx.recv() {
                            Ok(Cmd::Retry) => break,
                            Ok(Cmd::Settings(s)) => self.settings = s,
                            Ok(_) => {}
                            Err(_) => return None,
                        }
                    }
                    continue;
                }
                if downloaded.is_err() {
                    self.set_status(Status::Offline);
                    // Wait before the next attempt, in short steps so that a
                    // cancel request is noticed quickly.
                    for _ in 0..10 {
                        match self.rx.recv_timeout(Duration::from_millis(500)) {
                            Ok(Cmd::Settings(s)) => self.settings = s,
                            Ok(_) | Err(RecvTimeoutError::Timeout) => {}
                            Err(RecvTimeoutError::Disconnected) => return None,
                        }
                        if engine::download_cancelled() {
                            engine::remove_model();
                            self.set_status(Status::Cancelled);
                            return None;
                        }
                    }
                    continue;
                }
            }
            self.set_status(Status::Loading);
            let result = Engine::load();

            match result {
                Ok(engine) => return Some(engine),
                Err(error) => {
                    self.set_status(Status::Error(error));
                    loop {
                        match self.rx.recv() {
                            Ok(Cmd::Retry) => break,
                            Ok(Cmd::Settings(s)) => self.settings = s,
                            Ok(_) => {}
                            Err(_) => return None,
                        }
                    }
                }
            }
        }
    }

    fn start_recording(&self) -> Option<Recorder> {
        match Recorder::start(self.settings.input_device.as_deref()) {
            Ok(recorder) => {
                if self.settings.sounds {
                    sound::start();
                }
                overlay::set_state(overlay::RECORDING);
                self.update(|s| {
                    s.status = Status::Recording;
                    s.note.clear();
                });
                Some(recorder)
            }
            Err(error) => {
                self.update(|s| s.note = format!("{}: {error}", tr("Ошибка записи", "Recording error")));
                None
            }
        }
    }

    fn finish_recording(&mut self, recorder: Recorder, engine: &mut Engine) {
        let samples = recorder.finish();
        if self.settings.sounds {
            sound::stop();
        }
        let seconds = samples.len() as f32 / TARGET_RATE as f32;
        if seconds < 0.3 {
            overlay::set_state(overlay::HIDDEN);
            self.update(|s| {
                s.status = Status::Ready;
                s.note = tr("Запись слишком короткая", "Recording is too short").to_owned();
            });
            return;
        }

        overlay::set_state(overlay::TRANSCRIBING);
        self.set_status(Status::Transcribing);
        let started = Instant::now();
        let result = engine.transcribe(&samples);
        let elapsed = started.elapsed().as_secs_f32();

        let note = match result {
            Ok(text) if text.is_empty() => tr("Речь не распознана", "No speech recognized").to_owned(),
            Ok(text) => self.deliver(&text, seconds, elapsed),
            Err(error) => format!("{}: {error}", tr("Ошибка распознавания", "Recognition error")),
        };
        overlay::set_state(overlay::HIDDEN);
        self.update(|s| {
            s.status = Status::Ready;
            s.note = note;
        });

        // Drop hotkey events that piled up while the model was busy.
        while let Ok(cmd) = self.rx.try_recv() {
            if let Cmd::Settings(s) = cmd {
                self.settings = s;
            }
        }
    }

    // Copies the text to the clipboard, optionally pastes it and stores history.
    fn deliver(&self, text: &str, seconds: f32, elapsed: f32) -> String {
        let copied = arboard::Clipboard::new().and_then(|mut c| c.set_text(text.to_owned()));
        if let Err(error) = copied {
            self.update(|s| s.last_text = text.to_owned());
            return format!("{}: {error}", tr("Не удалось записать в буфер обмена", "Could not write to the clipboard"));
        }
        if self.settings.auto_paste {
            winutil::paste();
        }
        let mut history_changed = false;
        if self.settings.save_history {
            if let Ok(history) = History::open() {
                history_changed = history.add(text).is_ok();
            }
        }
        self.update(|s| {
            s.last_text = text.to_owned();
            if history_changed {
                s.history_rev += 1;
            }
        });
        let done = if self.settings.auto_paste {
            tr("Вставлено", "Pasted")
        } else {
            tr("Скопировано", "Copied")
        };
        format!(
            "{done}. {} {seconds:.1} {s}, {} {elapsed:.2} {s}",
            tr("Запись", "Recording"),
            tr("распознавание", "recognition"),
            s = tr("с", "s"),
        )
    }

    // Removes history entries that outlived the retention period.
    fn purge_history(&self) {
        if self.settings.retention_hours == 0 {
            return;
        }
        let removed = History::open()
            .and_then(|history| history.purge_older_than(self.settings.retention_hours))
            .unwrap_or(0);
        if removed > 0 {
            self.update(|s| s.history_rev += 1);
        }
    }

    fn run(mut self) {
        let mut engine = match self.prepare() {
            Some(engine) => engine,
            None => return,
        };
        self.set_status(Status::Ready);

        let mut recorder: Option<Recorder> = None;
        self.purge_history();
        loop {
            // Wake up once a minute to apply the history retention period.
            let cmd = match self.rx.recv_timeout(Duration::from_secs(60)) {
                Ok(cmd) => cmd,
                Err(RecvTimeoutError::Timeout) => {
                    self.purge_history();
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => break,
            };
            match cmd {
                Cmd::Settings(s) => {
                    self.settings = s;
                    self.purge_history();
                }
                Cmd::Retry => {}
                Cmd::Press => match recorder.take() {
                    None => recorder = self.start_recording(),
                    Some(active) => {
                        if self.settings.mode == Mode::Toggle {
                            self.finish_recording(active, &mut engine);
                        } else {
                            recorder = Some(active);
                        }
                    }
                },
                Cmd::Release => {
                    if self.settings.mode == Mode::Hold {
                        if let Some(active) = recorder.take() {
                            self.finish_recording(active, &mut engine);
                        }
                    }
                }
            }
        }
    }
}

pub fn spawn(
    rx: Receiver<Cmd>,
    shared: Arc<Mutex<Shared>>,
    ctx: eframe::egui::Context,
    settings: Settings,
) {
    std::thread::spawn(move || {
        Worker {
            rx,
            shared,
            ctx,
            settings,
        }
        .run();
    });
}
