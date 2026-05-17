mod audio;
#[cfg(windows)]
mod windows_loopback;

use audio::{AudioDeviceInfo, AudioSourceKind, TARGET_SAMPLE_RATE};
use serde::{Deserialize, Serialize};
use sherpa_onnx::{OnlineRecognizer, OnlineRecognizerConfig};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// 文章推荐：CPU 中文实时首选 streaming-zipformer-zh-14M INT8
pub const DEFAULT_MODEL_DIR: &str = "models/sherpa-onnx-streaming-zipformer-zh-14M-2023-02-23";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AsrSettings {
    pub model_dir: String,
    pub encoder: String,
    pub decoder: String,
    pub joiner: String,
    pub tokens: String,
    pub provider: String,
    pub num_threads: i32,
    pub chunk_size: usize,
}

impl Default for AsrSettings {
    fn default() -> Self {
        Self {
            model_dir: DEFAULT_MODEL_DIR.to_string(),
            encoder: "encoder-epoch-99-avg-1.int8.onnx".to_string(),
            decoder: "decoder-epoch-99-avg-1.onnx".to_string(),
            joiner: "joiner-epoch-99-avg-1.int8.onnx".to_string(),
            tokens: "tokens.txt".to_string(),
            provider: "cpu".to_string(),
            num_threads: 4,
            chunk_size: 3200,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct FinalSegment {
    pub text: String,
    pub at_secs: f32,
}

#[derive(Debug, Clone, Serialize)]
pub struct ListeningState {
    pub listening: bool,
    pub partial_text: String,
    pub segments: Vec<FinalSegment>,
    pub elapsed_secs: f32,
    pub audio_source: AudioSourceKind,
    pub device_name: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct InitStatus {
    pub status: u8,
    pub error: String,
    pub model_dir: String,
}

struct AppState {
    recognizer: Arc<Mutex<Option<OnlineRecognizer>>>,
    listening: Arc<AtomicBool>,
    stop_signal: Arc<AtomicBool>,
    partial_text: Arc<Mutex<String>>,
    segments: Arc<Mutex<Vec<FinalSegment>>>,
    start_instant: Arc<Mutex<Option<Instant>>>,
    init_status: Arc<AtomicU8>,
    init_error: Arc<Mutex<String>>,
    settings: Arc<Mutex<AsrSettings>>,
    audio_source: Arc<Mutex<AudioSourceKind>>,
    selected_device: Arc<Mutex<Option<String>>>,
}

fn resolve_model_dir(settings: &AsrSettings) -> PathBuf {
    if let Ok(env_dir) = std::env::var("ASR_MODEL_DIR") {
        let p = PathBuf::from(env_dir);
        if p.exists() {
            return p;
        }
    }

    if Path::new(&settings.model_dir).is_absolute() && Path::new(&settings.model_dir).exists() {
        return PathBuf::from(&settings.model_dir);
    }

    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let candidate = dir.join(&settings.model_dir);
            if candidate.exists() {
                return candidate;
            }
            let candidate2 = dir.join("models").join(
                Path::new(&settings.model_dir)
                    .file_name()
                    .unwrap_or_default(),
            );
            if candidate2.exists() {
                return candidate2;
            }
        }
    }

    if let Ok(cwd) = std::env::current_dir() {
        let candidate = cwd.join(&settings.model_dir);
        if candidate.exists() {
            return candidate;
        }
    }

    PathBuf::from(&settings.model_dir)
}

fn build_recognizer(settings: &AsrSettings) -> Result<OnlineRecognizer, String> {
    let model_dir = resolve_model_dir(settings);
    if !model_dir.exists() {
        return Err(format!(
            "模型目录不存在: {}。请运行 scripts/download_model.ps1 或设置 ASR_MODEL_DIR。",
            model_dir.display()
        ));
    }

    let p = |name: &str| -> Result<String, String> {
        let path = model_dir.join(name);
        if !path.exists() {
            return Err(format!("缺少模型文件: {}", path.display()));
        }
        path.to_str()
            .map(|s| s.to_string())
            .ok_or_else(|| format!("无效路径: {}", path.display()))
    };

    let mut config = OnlineRecognizerConfig::default();
    config.model_config.transducer.encoder = Some(p(&settings.encoder)?);
    config.model_config.transducer.decoder = Some(p(&settings.decoder)?);
    config.model_config.transducer.joiner = Some(p(&settings.joiner)?);
    config.model_config.tokens = Some(p(&settings.tokens)?);
    config.model_config.provider = Some(settings.provider.clone());
    config.model_config.num_threads = settings.num_threads;
    config.model_config.debug = false;
    config.enable_endpoint = true;
    config.decoding_method = Some("greedy_search".to_string());

    OnlineRecognizer::create(&config).ok_or_else(|| {
        format!(
            "创建 OnlineRecognizer 失败。model_dir={}",
            model_dir.display()
        )
    })
}

fn run_listening_loop(
    recognizer: OnlineRecognizer,
    settings: AsrSettings,
    audio_source: AudioSourceKind,
    device_name: Option<String>,
    stop: Arc<AtomicBool>,
    partial: Arc<Mutex<String>>,
    segments: Arc<Mutex<Vec<FinalSegment>>>,
    start_instant: Arc<Mutex<Option<Instant>>>,
) -> OnlineRecognizer {
    let (tx, rx) = mpsc::channel::<Vec<f32>>();
    if let Err(e) = audio::spawn_capture(audio_source, device_name, tx, Arc::clone(&stop)) {
        eprintln!("[listen] spawn_capture: {e}");
        return recognizer;
    }

    let stream = recognizer.create_stream();
    let mut buffer = Vec::<f32>::new();
    let chunk_size = settings.chunk_size;

    while !stop.load(Ordering::Relaxed) {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(samples) => buffer.extend_from_slice(&samples),
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }

        while buffer.len() >= chunk_size {
            let chunk: Vec<f32> = buffer.drain(..chunk_size).collect();
            stream.accept_waveform(TARGET_SAMPLE_RATE, &chunk);

            while recognizer.is_ready(&stream) {
                recognizer.decode(&stream);

                if let Some(result) = recognizer.get_result(&stream) {
                    let text = result.text.trim().to_string();
                    if !text.is_empty() {
                        if let Ok(mut p) = partial.lock() {
                            *p = text;
                        }
                    }
                }

                if recognizer.is_endpoint(&stream) {
                    if let Some(result) = recognizer.get_result(&stream) {
                        let text = result.text.trim().to_string();
                        if !text.is_empty() {
                            let at = start_instant
                                .lock()
                                .ok()
                                .and_then(|i| i.map(|t| t.elapsed().as_secs_f32()))
                                .unwrap_or(0.0);
                            if let Ok(mut segs) = segments.lock() {
                                segs.push(FinalSegment { text, at_secs: at });
                            }
                            if let Ok(mut p) = partial.lock() {
                                p.clear();
                            }
                        }
                    }
                    recognizer.reset(&stream);
                }
            }
        }
    }

    eprintln!("[listen] loop ended");
    recognizer
}

#[tauri::command]
fn list_audio_devices(source: String) -> Result<Vec<AudioDeviceInfo>, String> {
    let kind = match source.as_str() {
        "microphone" => AudioSourceKind::Microphone,
        "loopback" => AudioSourceKind::Loopback,
        _ => return Err("source 须为 microphone 或 loopback".to_string()),
    };
    audio::list_devices(kind)
}

#[tauri::command]
fn set_audio_source(source: String, state: tauri::State<'_, AppState>) -> Result<(), String> {
    if state.listening.load(Ordering::SeqCst) {
        return Err("识别进行中，无法切换音源".to_string());
    }
    let kind = match source.as_str() {
        "microphone" => AudioSourceKind::Microphone,
        "loopback" => AudioSourceKind::Loopback,
        _ => return Err("source 须为 microphone 或 loopback".to_string()),
    };
    *state.audio_source.lock().map_err(|e| e.to_string())? = kind;
    Ok(())
}

#[tauri::command]
fn get_audio_source(state: tauri::State<'_, AppState>) -> Result<String, String> {
    let kind = *state.audio_source.lock().map_err(|e| e.to_string())?;
    Ok(match kind {
        AudioSourceKind::Microphone => "microphone".to_string(),
        AudioSourceKind::Loopback => "loopback".to_string(),
    })
}

#[tauri::command]
fn set_input_device(
    device_name: Option<String>,
    state: tauri::State<'_, AppState>,
) -> Result<(), String> {
    if state.listening.load(Ordering::SeqCst) {
        return Err("识别进行中，无法切换设备".to_string());
    }
    *state
        .selected_device
        .lock()
        .map_err(|e| e.to_string())? = device_name;
    Ok(())
}

#[tauri::command]
fn get_selected_device(state: tauri::State<'_, AppState>) -> Result<Option<String>, String> {
    state
        .selected_device
        .lock()
        .map(|d| d.clone())
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn get_settings(state: tauri::State<'_, AppState>) -> Result<AsrSettings, String> {
    state
        .settings
        .lock()
        .map(|s| s.clone())
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn apply_settings(
    new_settings: AsrSettings,
    state: tauri::State<'_, AppState>,
) -> Result<(), String> {
    if state.listening.load(Ordering::SeqCst) {
        return Err("识别进行中，无法修改设置".to_string());
    }
    if new_settings.num_threads < 1 || new_settings.num_threads > 16 {
        return Err("num_threads 须在 1~16".to_string());
    }
    if new_settings.chunk_size < 800 || new_settings.chunk_size > 16000 {
        return Err("chunk_size 建议在 800~16000".to_string());
    }

    state.init_status.store(0, Ordering::Relaxed);
    *state.settings.lock().map_err(|e| e.to_string())? = new_settings.clone();

    let recognizer_arc = Arc::clone(&state.recognizer);
    let init_status = Arc::clone(&state.init_status);
    let init_error = Arc::clone(&state.init_error);

    std::thread::spawn(move || match build_recognizer(&new_settings) {
        Ok(rec) => {
            if let Ok(mut r) = recognizer_arc.lock() {
                *r = Some(rec);
                init_status.store(1, Ordering::Relaxed);
            } else {
                init_status.store(2, Ordering::Relaxed);
            }
        }
        Err(e) => {
            if let Ok(mut err) = init_error.lock() {
                *err = e;
            }
            init_status.store(2, Ordering::Relaxed);
        }
    });

    Ok(())
}

#[tauri::command]
fn get_init_status(state: tauri::State<'_, AppState>) -> InitStatus {
    let status = state.init_status.load(Ordering::Relaxed);
    let error = state
        .init_error
        .lock()
        .map(|e| e.clone())
        .unwrap_or_default();
    let model_dir = state
        .settings
        .lock()
        .map(|s| resolve_model_dir(&s).display().to_string())
        .unwrap_or_default();
    InitStatus {
        status,
        error,
        model_dir,
    }
}

#[tauri::command]
fn start_listening(state: tauri::State<'_, AppState>) -> Result<(), String> {
    if state.listening.swap(true, Ordering::SeqCst) {
        return Err("已在识别中".to_string());
    }
    if state.init_status.load(Ordering::Relaxed) != 1 {
        state.listening.store(false, Ordering::SeqCst);
        return Err("模型未就绪".to_string());
    }

    let recognizer = {
        let mut guard = state.recognizer.lock().map_err(|e| e.to_string())?;
        guard.take().ok_or("识别器不可用")?
    };

    state.stop_signal.store(false, Ordering::Relaxed);
    *state.partial_text.lock().map_err(|e| e.to_string())? = String::new();
    *state.segments.lock().map_err(|e| e.to_string())? = Vec::new();
    *state.start_instant.lock().map_err(|e| e.to_string())? = Some(Instant::now());

    let settings = state.settings.lock().map_err(|e| e.to_string())?.clone();
    let audio_source = *state.audio_source.lock().map_err(|e| e.to_string())?;
    let device_name = state
        .selected_device
        .lock()
        .map_err(|e| e.to_string())?
        .clone();

    let stop = Arc::clone(&state.stop_signal);
    let partial = Arc::clone(&state.partial_text);
    let segments = Arc::clone(&state.segments);
    let start_instant = Arc::clone(&state.start_instant);
    let listening = Arc::clone(&state.listening);
    let recognizer_arc = Arc::clone(&state.recognizer);

    std::thread::spawn(move || {
        let rec = run_listening_loop(
            recognizer,
            settings,
            audio_source,
            device_name,
            stop,
            partial,
            segments,
            start_instant,
        );

        if let Ok(mut slot) = recognizer_arc.lock() {
            *slot = Some(rec);
        }
        listening.store(false, Ordering::SeqCst);
        eprintln!("[listen] stopped");
    });

    Ok(())
}

#[tauri::command]
fn stop_listening(state: tauri::State<'_, AppState>) {
    state.stop_signal.store(true, Ordering::Relaxed);
}

#[tauri::command]
fn clear_results(state: tauri::State<'_, AppState>) -> Result<(), String> {
    if state.listening.load(Ordering::SeqCst) {
        return Err("识别进行中，无法清空".to_string());
    }
    state.segments.lock().map_err(|e| e.to_string())?.clear();
    *state.partial_text.lock().map_err(|e| e.to_string())? = String::new();
    Ok(())
}

#[tauri::command]
fn get_listening_state(state: tauri::State<'_, AppState>) -> Result<ListeningState, String> {
    let listening = state.listening.load(Ordering::Relaxed);
    let partial_text = state
        .partial_text
        .lock()
        .map_err(|e| e.to_string())?
        .clone();
    let segments = state.segments.lock().map_err(|e| e.to_string())?.clone();
    let elapsed_secs = state
        .start_instant
        .lock()
        .map_err(|e| e.to_string())?
        .map(|i| i.elapsed().as_secs_f32())
        .unwrap_or(0.0);
    let audio_source = *state.audio_source.lock().map_err(|e| e.to_string())?;
    let device_name = state
        .selected_device
        .lock()
        .map_err(|e| e.to_string())?
        .clone();

    Ok(ListeningState {
        listening,
        partial_text,
        segments,
        elapsed_secs,
        audio_source,
        device_name,
    })
}

fn build_app_state() -> AppState {
    AppState {
        recognizer: Arc::new(Mutex::new(None)),
        listening: Arc::new(AtomicBool::new(false)),
        stop_signal: Arc::new(AtomicBool::new(false)),
        partial_text: Arc::new(Mutex::new(String::new())),
        segments: Arc::new(Mutex::new(Vec::new())),
        start_instant: Arc::new(Mutex::new(None)),
        init_status: Arc::new(AtomicU8::new(0)),
        init_error: Arc::new(Mutex::new(String::new())),
        settings: Arc::new(Mutex::new(AsrSettings::default())),
        audio_source: Arc::new(Mutex::new(AudioSourceKind::Microphone)),
        selected_device: Arc::new(Mutex::new(None)),
    }
}

fn spawn_init_recognizer(state: &AppState) {
    let init_recognizer = Arc::clone(&state.recognizer);
    let init_status = Arc::clone(&state.init_status);
    let init_error = Arc::clone(&state.init_error);
    let init_settings = Arc::clone(&state.settings);

    std::thread::spawn(move || {
        let settings = init_settings
            .lock()
            .map(|s| s.clone())
            .unwrap_or_default();
        match build_recognizer(&settings) {
            Ok(rec) => {
                if let Ok(mut r) = init_recognizer.lock() {
                    *r = Some(rec);
                    init_status.store(1, Ordering::Relaxed);
                } else {
                    init_status.store(2, Ordering::Relaxed);
                }
            }
            Err(e) => {
                if let Ok(mut err) = init_error.lock() {
                    *err = e;
                }
                init_status.store(2, Ordering::Relaxed);
            }
        }
    });
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let state = build_app_state();
    spawn_init_recognizer(&state);

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_shell::init())
        .manage(state)
        .invoke_handler(tauri::generate_handler![
            list_audio_devices,
            set_audio_source,
            get_audio_source,
            set_input_device,
            get_selected_device,
            get_settings,
            apply_settings,
            get_init_status,
            start_listening,
            stop_listening,
            clear_results,
            get_listening_state,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
