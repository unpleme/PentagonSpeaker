#![windows_subsystem = "windows"]

mod app;
mod audio;
mod engine;
mod history;
mod i18n;
mod hotkey;
mod overlay;
mod settings;
mod sound;
mod winutil;
mod worker;

use eframe::egui;

// Developer check: transcribe a 16 kHz mono WAV file and write the text
// next to it, without starting the interface.
fn transcribe_file(path: &str) -> Result<String, String> {
    if !engine::model_present() {
        engine::download_model(&|_, _| {}).map_err(|error| match error {
            engine::DownloadError::Unavailable => "model is not available".to_owned(),
            engine::DownloadError::Failed(message) => message,
        })?;
    }
    let samples = transcribe_rs::audio::read_wav_samples(std::path::Path::new(path))
        .map_err(|e| e.to_string())?;
    let mut engine = engine::Engine::load()?;
    let started = std::time::Instant::now();
    let text = engine.transcribe(&samples)?;
    Ok(format!(
        "audio_seconds={:.2}\ninference_seconds={:.3}\ntext={}\n",
        samples.len() as f32 / audio::TARGET_RATE as f32,
        started.elapsed().as_secs_f32(),
        text
    ))
}

fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().collect();

    if let Some(index) = args.iter().position(|a| a == "--transcribe") {
        let path = args.get(index + 1).cloned().unwrap_or_default();
        let report = match transcribe_file(&path) {
            Ok(report) => report,
            Err(error) => format!("error={error}\n"),
        };
        let _ = std::fs::write(format!("{path}.txt"), report);
        return Ok(());
    }

    // Diagnostic: compare the model files with the server and write the
    // names of the changed ones to the given file, without the interface.
    if let Some(index) = args.iter().position(|a| a == "--check-model") {
        let path = args.get(index + 1).cloned().unwrap_or_default();
        // With --apply the changed files are also downloaded and installed.
        let apply = args.iter().any(|a| a == "--apply");
        let report = match engine::check_updates() {
            Ok(changed) if changed.is_empty() => "up to date\n".to_owned(),
            Ok(changed) if apply => {
                let installed = engine::download_updates(&changed, &|_, _| {})
                    .map_err(|_| "download failed".to_owned())
                    .and_then(|pending| pending.apply());
                match installed {
                    Ok(()) => format!("updated: {}\n", changed.join(", ")),
                    Err(error) => format!("changed: {}\nerror={error}\n", changed.join(", ")),
                }
            }
            Ok(changed) => format!("changed: {}\n", changed.join(", ")),
            Err(engine::CheckError::LayoutChanged) => "layout changed\n".to_owned(),
            Err(engine::CheckError::Network(error)) => format!("error={error}\n"),
        };
        let _ = std::fs::write(path, report);
        return Ok(());
    }

    if !winutil::acquire_single_instance() {
        i18n::set_language(settings::Settings::load().language);
        winutil::message_box(
            "PentagonSpeaker",
            i18n::tr(
                "Программа уже запущена, значок находится в трее.",
                "The app is already running, look for its icon in the tray.",
            ),
        );
        return Ok(());
    }

    settings::migrate_legacy();

    let hidden = args.iter().any(|a| a == "--hidden");
    // Opens the settings view right away.
    let open_settings = args.iter().any(|a| a == "--settings");
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("PentagonSpeaker")
            .with_inner_size(app::WINDOW_SIZE)
            .with_resizable(false)
            .with_maximize_button(false)
            .with_icon(app::window_icon())
            .with_visible(!hidden),
        ..Default::default()
    };
    eframe::run_native(
        "PentagonSpeaker",
        options,
        Box::new(move |cc| Ok(Box::new(app::App::new(cc, hidden, open_settings)))),
    )
}
