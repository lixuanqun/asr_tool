# ASR Tool

Windows 本地**实时中文**语音识别客户端，按教程实现：**Tauri 2** + **sherpa-onnx** 真流式 **Zipformer** + **cpal** 麦克风 + **WASAPI** 扬声器环回。

## 功能

- 流式 **partial**（边说边出）与句末 **final**
- 音源：麦克风 / 系统播放（环回）
- 纯 Rust 推理（`sherpa-onnx` static），无 Python
- 默认模型：**streaming-zipformer-zh-14M INT8**（文章推荐 CPU 中文实时）

## 环境

- Windows 10/11 x64
- [Rust](https://rustup.rs/) stable
- [Node.js](https://nodejs.org/) 18+
- Visual Studio Build Tools（「使用 C++ 的桌面开发」）

## 下载模型

```powershell
.\scripts\download_model.ps1
```

或手动从 [sherpa-onnx releases (asr-models)](https://github.com/k2-fsa/sherpa-onnx/releases/tag/asr-models) 下载  
`sherpa-onnx-streaming-zipformer-zh-14M-2023-02-23.tar.bz2` 解压到：

```text
tools/asr_tool/models/sherpa-onnx-streaming-zipformer-zh-14M-2023-02-23/
  encoder-epoch-99-avg-1.int8.onnx
  decoder-epoch-99-avg-1.onnx
  joiner-epoch-99-avg-1.int8.onnx
  tokens.txt
```

环境变量（可选）：

```powershell
$env:ASR_MODEL_DIR = "D:\path\to\sherpa-onnx-streaming-zipformer-zh-14M-2023-02-23"
```

## 运行

```powershell
cd tools\asr_tool
npm install
npm run dev
```

## 项目结构

```text
tools/asr_tool/
  ui/                   # 前端（index.html, main.js, styles.css）
  src-tauri/
    src/lib.rs          # OnlineRecognizer + Tauri 命令
    src/audio.rs        # cpal 麦克风
    src/windows_loopback.rs  # WASAPI 环回
  models/               # ONNX 模型（需自行下载）
  scripts/download_model.ps1
```

## 与教程对应关系

| 教程要点 | 实现 |
|---------|------|
| OnlineRecognizer + Zipformer INT8 | `lib.rs` `build_recognizer` |
| accept_waveform → decode → endpoint → reset | `run_listening_loop` |
| provider=cpu, num_threads 4~8 | `AsrSettings` 默认 4，设置可调 |
| chunk_size 3200 | 默认 3200 |
| 麦克风 cpal | `audio.rs` |
| Windows 环回 | `windows_loopback.rs` |

## 参考

- [sherpa-onnx streaming_zipformer_microphone](https://github.com/k2-fsa/sherpa-onnx/blob/master/rust-api-examples/examples/streaming_zipformer_microphone.rs)
