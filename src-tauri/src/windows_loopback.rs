//! Windows WASAPI 扬声器环回采集（采集系统正在播放的声音）。

use crate::audio::{AudioDeviceInfo, AudioSourceKind, TARGET_SAMPLE_RATE};
use sherpa_onnx::LinearResampler;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use wasapi::{
    get_default_device, Device, DeviceCollection, Direction, SampleType, StreamMode, WaveFormat,
};

pub fn list_render_devices() -> Result<Vec<AudioDeviceInfo>, String> {
    let _ = wasapi::initialize_mta();
    let default = get_default_device(&Direction::Render)
        .ok()
        .and_then(|d| d.get_friendlyname().ok());

    let collection = DeviceCollection::new(&Direction::Render).map_err(|e| format!("WASAPI: {e}"))?;

    let mut out = Vec::new();
    let n = collection.get_nbr_devices().map_err(|e| format!("WASAPI: {e}"))?;
    for i in 0..n {
        let device = collection
            .get_device_at_index(i)
            .map_err(|e| format!("WASAPI: {e}"))?;
        let name = device.get_friendlyname().map_err(|e| format!("WASAPI: {e}"))?;
        out.push(AudioDeviceInfo {
            is_default: default.as_ref() == Some(&name),
            name,
            source: AudioSourceKind::Loopback,
        });
    }
    Ok(out)
}

fn find_render_device(name: Option<&str>) -> Result<Device, String> {
    let _ = wasapi::initialize_mta();
    if let Some(name) = name {
        let collection =
            DeviceCollection::new(&Direction::Render).map_err(|e| format!("WASAPI: {e}"))?;
        collection
            .get_device_with_name(name)
            .map_err(|_| format!("未找到播放设备: {name}"))
    } else {
        get_default_device(&Direction::Render).map_err(|e| format!("无默认播放设备: {e}"))
    }
}

fn pcm_bytes_to_mono_f32(bytes: &[u8], fmt: &WaveFormat) -> Vec<f32> {
    let channels = fmt.get_nchannels().max(1) as usize;
    let bps = fmt.get_bitspersample();
    let sample_type = fmt.get_subformat().unwrap_or(SampleType::Int);

    let samples: Vec<f32> = match (sample_type, bps) {
        (SampleType::Float, 32) => bytes
            .chunks_exact(4)
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect(),
        (SampleType::Int, 16) => bytes
            .chunks_exact(2)
            .map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / i16::MAX as f32)
            .collect(),
        (SampleType::Int, 32) => bytes
            .chunks_exact(4)
            .map(|c| i32::from_le_bytes([c[0], c[1], c[2], c[3]]) as f32 / i32::MAX as f32)
            .collect(),
        _ => {
            eprintln!(
                "[loopback] unsupported format bits={bps} type={sample_type:?}, skip"
            );
            return Vec::new();
        }
    };

    if channels == 1 {
        return samples;
    }
    samples
        .chunks(channels)
        .map(|frame| frame.iter().sum::<f32>() / channels as f32)
        .collect()
}

fn run_loopback_loop(
    device_name: Option<String>,
    tx: mpsc::Sender<Vec<f32>>,
    stop: Arc<AtomicBool>,
) -> Result<(), String> {
    let _ = wasapi::initialize_mta();
    let device = find_render_device(device_name.as_deref())?;
    eprintln!(
        "[loopback] render device: {:?}",
        device.get_friendlyname().unwrap_or_default()
    );

    let mut audio_client = device.get_iaudioclient().map_err(|e| format!("{e}"))?;
    let wave_fmt = audio_client.get_mixformat().map_err(|e| format!("{e}"))?;
    let sample_rate = wave_fmt.get_samplespersec() as i32;
    let block_align = wave_fmt.get_blockalign() as usize;

    let (_, min_time) = audio_client
        .get_device_period()
        .map_err(|e| format!("{e}"))?;
    let mode = StreamMode::EventsShared {
        autoconvert: true,
        buffer_duration_hns: min_time,
    };
    audio_client
        .initialize_client(&wave_fmt, &Direction::Capture, &mode)
        .map_err(|e| format!("initialize loopback: {e}"))?;

    let event = audio_client.set_get_eventhandle().map_err(|e| format!("{e}"))?;
    let capture = audio_client.get_audiocaptureclient().map_err(|e| format!("{e}"))?;
    audio_client.start_stream().map_err(|e| format!("{e}"))?;

    let resampler = if sample_rate != TARGET_SAMPLE_RATE {
        LinearResampler::create(sample_rate, TARGET_SAMPLE_RATE)
    } else {
        None
    };

    let mut raw_queue: VecDeque<u8> = VecDeque::new();
    let mut pending_mono: Vec<f32> = Vec::new();
    const CHUNK_SAMPLES: usize = 1600;

    while !stop.load(Ordering::Relaxed) {
        if event.wait_for_event(500).is_err() {
            continue;
        }
        if capture.read_from_device_to_deque(&mut raw_queue).is_err() {
            continue;
        }

        while raw_queue.len() >= block_align {
            let mut frame_bytes = vec![0u8; block_align];
            for b in frame_bytes.iter_mut() {
                *b = raw_queue.pop_front().unwrap_or(0);
            }
            pending_mono.extend(pcm_bytes_to_mono_f32(&frame_bytes, &wave_fmt));
        }

        while pending_mono.len() >= CHUNK_SAMPLES {
            let chunk: Vec<f32> = pending_mono.drain(..CHUNK_SAMPLES).collect();
            let pcm = if let Some(ref r) = resampler {
                r.resample(&chunk, false)
            } else {
                chunk
            };
            if tx.send(pcm).is_err() {
                let _ = audio_client.stop_stream();
                return Ok(());
            }
        }
    }

    let _ = audio_client.stop_stream();
    Ok(())
}

pub fn spawn_loopback_capture(
    device_name: Option<String>,
    tx: mpsc::Sender<Vec<f32>>,
    stop: Arc<AtomicBool>,
) -> Result<(), String> {
    std::thread::spawn(move || {
        if let Err(e) = run_loopback_loop(device_name, tx, stop) {
            eprintln!("[loopback] {e}");
        }
    });
    Ok(())
}
