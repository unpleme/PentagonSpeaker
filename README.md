# PentagonSpeaker

Local voice dictation for Windows. Hold a hotkey, speak, release: the text lands in the clipboard or straight in the input field you are typing in. Recognition runs on your computer, nothing is sent anywhere.

Локальная голосовая диктовка для Windows. Зажал клавишу, сказал, отпустил: текст попадает в буфер обмена или сразу в поле ввода. Распознавание идёт на твоём компьютере, без интернета. Описание на русском ниже.

## Features

- Global hotkey: any key combination, function keys, or the middle and side mouse buttons.
- Two modes: hold to talk, or press to start and press again to stop.
- Output to the clipboard or pasted into the focused input field. The text always stays in the clipboard as well.
- Floating on-screen indicator with live level bars while recording.
- History with a retention period: off, forever, or auto delete after an hour, a day, a week, a month.
- Settings: microphone, sound cues, start with Windows, close to tray, data folder, interface language (Russian, English).
- Speech model: NVIDIA Parakeet TDT 0.6b v3, 25 European languages with automatic language detection. About 7 seconds of audio are transcribed in roughly 0.4 seconds on a desktop CPU.

## Install

1. Download `PentagonSpeaker.exe` and run it.
2. On first start the app downloads the speech model, about 670 MB. This needs internet once.
3. If the Microsoft Visual C++ Redistributable is missing, the app offers to download and install it.

Requirements: Windows 10 version 1903 or newer, 64 bit.

The executable is not signed, so Windows SmartScreen may warn on first start.

## Where the data lives

By default in `%LOCALAPPDATA%\PentagonSpeaker`:

- `settings.json`: settings
- `history.db`: dictation history
- `models\`: the speech model
- `bin\`: the unpacked application

The folder for settings, history and the model can be changed in the settings.

## Model updates

On every start the app compares its model files with the copies on the server, in the background. If a file has changed there, a dialog asks whether to update. Only the changed files are downloaded, and the current model keeps working until the new files are complete. The same check can be started from the settings.

This detects new revisions of the same model. A different model, published at another address, needs a new version of the app.

## If the model cannot be downloaded

The model is downloaded from the Hugging Face repository listed in Credits. If that address stops working, the app says that the model is unavailable. Two ways around it:

- put the four model files by hand into `models\parakeet-tdt-0.6b-v3-int8` inside the data folder: `vocab.txt`, `nemo128.onnx`, `decoder_joint-model.int8.onnx`, `encoder-model.int8.onnx`;
- or set the environment variable `PENTAGONSPEAKER_MODEL_URL` to another address that serves the same four files.

## Command line

- `--hidden`: start in the tray without showing the window
- `--settings`: open the settings view on start
- `--transcribe <file.wav>`: transcribe a 16 kHz mono WAV file and write the result to `<file.wav>.txt`
- `--check-model <report.txt>`: compare the model files with the server and write the result to the report file; add `--apply` to also download and install the changed files

## Build

Requires Rust (MSVC toolchain) and Visual Studio Build Tools with the C++ workload.

The build has two steps. The launcher embeds the main application, so the application is built first.

```
cargo build --release
cd launcher
cargo build --release
```

The result is `launcher\target\release\PentagonSpeaker.exe`.

Why two programs: the application depends on the Visual C++ runtime through ONNX Runtime, and Windows refuses to start it when the runtime is missing. The launcher links its C runtime statically, checks the system, offers to install what is missing, then unpacks and starts the application.

## How it works

- `src/hotkey.rs`: low level keyboard and mouse hooks on their own thread
- `src/audio.rs`: microphone capture and resampling to 16 kHz
- `src/engine.rs`: model download and transcription through `transcribe-rs` and ONNX Runtime
- `src/worker.rs`: background thread that records, transcribes and delivers the text
- `src/overlay.rs`: the on-screen indicator, a layered window drawn by hand
- `src/app.rs`: the interface, built with `egui`
- `launcher/`: the single file starter

## Credits

- Inspired by [MacParakeet](https://github.com/moona3k/macparakeet), a dictation app for macOS. No code from it is used here.
- Speech model: [NVIDIA Parakeet TDT 0.6b v3](https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3), CC BY 4.0. ONNX export by [istupakov](https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx). The model is downloaded at first start and is not part of this repository.
- Backdrop picture in `assets/`: a Razer promotional photo. It belongs to Razer and is not covered by the license of this repository.

## License

MIT. See `LICENSE`.

---

## По-русски

### Возможности

- Глобальная горячая клавиша: любое сочетание, функциональные клавиши, средняя и боковые кнопки мыши.
- Два режима: удержание или переключение (нажал, сказал, нажал ещё раз).
- Текст в буфер обмена или сразу в активное поле ввода. В буфере он остаётся в любом случае.
- Плавающий индикатор на экране с полосками громкости во время записи.
- История со сроком хранения: не сохранять, хранить всегда, удалять через час, день, неделю, месяц.
- Настройки: микрофон, звуковые сигналы, автозапуск с Windows, сворачивание в трей, папка данных, язык интерфейса.
- Модель NVIDIA Parakeet TDT 0.6b v3: 25 европейских языков, язык определяется автоматически.

### Установка

1. Скачать `PentagonSpeaker.exe` и запустить.
2. При первом запуске программа скачает модель, около 670 МБ. Интернет нужен один раз.
3. Если на компьютере нет Microsoft Visual C++ Redistributable, программа предложит скачать и установить его.

Нужна Windows 10 версии 1903 или новее, 64 бита. Файл не подписан, поэтому SmartScreen при первом запуске может показать предупреждение.

### Данные

По умолчанию всё лежит в `%LOCALAPPDATA%\PentagonSpeaker`. Папку для настроек, истории и модели можно сменить в настройках.

### Сборка

Нужны Rust (MSVC) и Visual Studio Build Tools с компонентом C++. Сначала собирается основная программа, потом загрузчик, который включает её в себя:

```
cargo build --release
cd launcher
cargo build --release
```

Готовый файл: `launcher\target\release\PentagonSpeaker.exe`.
