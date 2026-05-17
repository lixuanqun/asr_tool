//! 音频采集：麦克风（cpal）与扬声器环回（Windows WASAPI）。

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::SampleFormat;
use serde::Serialize;
use sherpa_onnx::LinearResampler;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::Duration;

pub const TARGET_SAMPLE_RATE: i32 = 16000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioSourceKind {
    Microphone,
    Loopback,
}

#[derive(Debug, Clone, Serialize)]
pub struct AudioDeviceInfo {
    pub name: String,
    pub is_default: bool,
    pub source: AudioSourceKind,
}

fn is_loopback_name(name: &str) -> bool {
    let n = name.to_lowercase();
    n.contains("loopback")
        || n.contains("stereo mix")
        || n.contains("立体声混音")
        || n.contains("what u hear")
        || n.contains("wave out mix")
}

pub fn list_microphone_devices() -> Result<Vec<AudioDeviceInfo>, String> {
    let host = cpal::default_host();
    let default_name = host
        .default_input_device()
        .and_then(|d| d.name().ok())
        .unwrap_or_default();

    Ok(host
        .input_devices()
        .map_err(|e| format!("无法枚举麦克风: {e}"))?
        .filter_map(|d| {
            let name = d.name().ok()?;
            if is_loopback_name(&name) {
                return None;
            }
            Some(AudioDeviceInfo {
                is_default: name == default_name,
                name,
                source: AudioSourceKind::Microphone,
            })
        })
        .collect())
}

pub fn list_loopback_devices() -> Result<Vec<AudioDeviceInfo>, String> {
    #[cfg(windows)]
    {
        if let Ok(devs) = crate::windows_loopback::list_render_devices() {
            if !devs.is_empty() {
                return Ok(devs);
            }
        }
    }

    let host = cpal::default_host();
    Ok(host
        .input_devices()
        .map_err(|e| format!("无法枚举环回设备: {e}"))?
        .filter_map(|d| {
            let name = d.name().ok()?;
            if !is_loopback_name(&name) {
                return None;
            }
            Some(AudioDeviceInfo {
                is_default: false,
                name,
                source: AudioSourceKind::Loopback,
            })
        })
        .collect())
}

pub fn list_devices(kind: AudioSourceKind) -> Result<Vec<AudioDeviceInfo>, String> {
    match kind {
        AudioSourceKind::Microphone => list_microphone_devices(),
        AudioSourceKind::Loopback => list_loopback_devices(),
    }
}

fn build_cpal_input_stream(
    device: &cpal::Device,
    tx: mpsc::Sender<Vec<f32>>,
) -> Result<(cpal::Stream, i32), String> {
    let supported = device
        .default_input_config()
        .map_err(|e| format!("无输入配置: {e}"))?;
    let config = supported.config();
    let sample_format = supported.sample_format();
    let channels = config.channels as usize;
    if channels == 0 {
        return Err("设备通道数为 0".to_string());
    }
    let sample_rate = supported.sample_rate().0 as i32;

    let err_fn = |err| eprintln!("[cpal] {err:?}");

    let stream = match sample_format {
        SampleFormat::F32 => device
            .build_input_stream(
                &config,
                move |data: &[f32], _| {
                    if data.is_empty() {
                        return;
                    }
                    let mono: Vec<f32> = data
                        .chunks(channels)
                        .map(|f| f.iter().copied().sum::<f32>() / channels as f32)
                        .collect();
                    let _ = tx.send(mono);
                },
                err_fn,
                None,
            )
            .map_err(|e| format!("F32 流: {e}"))?,
        SampleFormat::I16 => device
            .build_input_stream(
                &config,
                move |data: &[i16], _| {
                    if data.is_empty() {
                        return;
                    }
                    let mono: Vec<f32> = data
                        .chunks(channels)
                        .map(|f| {
                            f.iter()
                                .map(|&s| s as f32 / i16::MAX as f32)
                                .sum::<f32>()
                                / channels as f32
                        })
                        .collect();
                    let _ = tx.send(mono);
                },
                err_fn,
                None,
            )
            .map_err(|e| format!("I16 流: {e}"))?,
        SampleFormat::U16 => device
            .build_input_stream(
                &config,
                move |data: &[u16], _| {
                    if data.is_empty() {
                        return;
                    }
                    let mono: Vec<f32> = data
                        .chunks(channels)
                        .map(|f| {
                            f.iter()
                                .map(|&s| (s as f32 - 32768.0) / 32768.0)
                                .sum::<f32>()
                                / channels as f32
                        })
                        .collect();
                    let _ = tx.send(mono);
                },
                err_fn,
                None,
            )
            .map_err(|e| format!("U16 流: {e}"))?,
        other => return Err(format!("不支持的采样格式: {other:?}")),
    };

    Ok((stream, sample_rate))
}

fn find_cpal_input_device(name: Option<&str>) -> Result<cpal::Device, String> {
    let host = cpal::default_host();
    if let Some(name) = name {
        host.input_devices()
            .map_err(|e| format!("枚举失败: {e}"))?
            .find(|d| d.name().ok().as_deref() == Some(name))
            .ok_or_else(|| format!("未找到麦克风: {name}"))
    } else {
        host.default_input_device()
            .ok_or_else(|| "无默认麦克风".to_string())
    }
}

fn run_microphone_loop(
    device_name: Option<String>,
    tx: mpsc::Sender<Vec<f32>>,
    stop: Arc<AtomicBool>,
) -> Result<(), String> {
    let device = find_cpal_input_device(device_name.as_deref())?;
    eprintln!(
        "[mic] device: {:?}",
        device.name().unwrap_or_default()
    );

    let (raw_tx, raw_rx) = mpsc::channel();
    let (stream, mic_rate) = build_cpal_input_stream(&device, raw_tx)?;
    stream.play().map_err(|e| format!("play: {e}"))?;

    let resampler = if mic_rate != TARGET_SAMPLE_RATE {
        LinearResampler::create(mic_rate, TARGET_SAMPLE_RATE)
    } else {
        None
    };

    while !stop.load(Ordering::Relaxed) {
        match raw_rx.recv_timeout(Duration::from_millis(100)) {
            Ok(samples) => {
                let pcm = if let Some(ref r) = resampler {
                    r.resample(&samples, false)
                } else {
                    samples
                };
                if tx.send(pcm).is_err() {
                    break;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    drop(stream);
    Ok(())
}

/// 在后台线程启动采集，输出 16 kHz mono PCM。
pub fn spawn_capture(
    kind: AudioSourceKind,
    device_name: Option<String>,
    tx: mpsc::Sender<Vec<f32>>,
    stop: Arc<AtomicBool>,
) -> Result<(), String> {
    match kind {
        AudioSourceKind::Microphone => {
            std::thread::spawn(move || {
                if let Err(e) = run_microphone_loop(device_name, tx, stop) {
                    eprintln!("[mic] {e}");
                }
            });
            Ok(())
        }
        AudioSourceKind::Loopback => {
            #[cfg(windows)]
            {
                return crate::windows_loopback::spawn_loopback_capture(device_name, tx, stop);
            }
            #[cfg(not(windows))]
            {
                let _ = (device_name, tx, stop);
                Err("扬声器环回采集目前仅支持 Windows（WASAPI）".to_string())
            }
        }
    }
}
