const invoke = window.__TAURI__.core.invoke;

const $ = (id) => document.getElementById(id);

const initStatusEl = $("init-status");
const modelPathEl = $("model-path");
const sourceSelect = $("source-select");
const deviceSelect = $("device-select");
const startBtn = $("start-btn");
const stopBtn = $("stop-btn");
const clearBtn = $("clear-btn");
const settingsBtn = $("settings-btn");
const listenStatusEl = $("listen-status");
const partialTextEl = $("partial-text");
const finalListEl = $("final-list");
const settingsDialog = $("settings-dialog");
const setModelDir = $("set-model-dir");
const setNumThreads = $("set-num-threads");
const setChunkSize = $("set-chunk-size");

let pollTimer = null;
let ready = false;
let listening = false;

function formatTime(secs) {
  const s = Math.floor(secs);
  const m = Math.floor(s / 60);
  const r = s % 60;
  return `${String(m).padStart(2, "0")}:${String(r).padStart(2, "0")}`;
}

async function loadDevices() {
  const source = sourceSelect.value;
  deviceSelect.disabled = true;
  deviceSelect.innerHTML = '<option value="">加载中…</option>';
  try {
    const devices = await invoke("list_audio_devices", { source });
    deviceSelect.innerHTML = "";
    const defaultDev = devices.find((d) => d.is_default);
    const opt0 = document.createElement("option");
    opt0.value = "";
    opt0.textContent = defaultDev ? `默认：${defaultDev.name}` : "系统默认";
    deviceSelect.appendChild(opt0);
    for (const d of devices) {
      const opt = document.createElement("option");
      opt.value = d.name;
      opt.textContent = d.is_default ? `${d.name}（默认）` : d.name;
      deviceSelect.appendChild(opt);
    }
    deviceSelect.disabled = !ready || listening;
  } catch (e) {
    deviceSelect.innerHTML = `<option value="">错误: ${e}</option>`;
  }
}

async function pollInit() {
  try {
    const st = await invoke("get_init_status");
    modelPathEl.textContent = st.model_dir ? `模型路径：${st.model_dir}` : "";
    if (st.status === 0) {
      initStatusEl.textContent = "正在加载模型…";
      initStatusEl.className = "status-text";
      return;
    }
    if (st.status === 1) {
      initStatusEl.textContent = "模型已就绪";
      initStatusEl.className = "status-text ok";
      ready = true;
      startBtn.disabled = listening;
      clearBtn.disabled = listening;
      settingsBtn.disabled = listening;
      deviceSelect.disabled = listening;
      sourceSelect.disabled = listening;
      if (pollTimer) {
        clearInterval(pollTimer);
        pollTimer = null;
      }
      return;
    }
    initStatusEl.textContent = `模型加载失败：${st.error}`;
    initStatusEl.className = "status-text err";
    ready = false;
  } catch (e) {
    initStatusEl.textContent = `状态查询失败：${e}`;
    initStatusEl.className = "status-text err";
  }
}

async function pollListening() {
  if (!listening) return;
  try {
    const st = await invoke("get_listening_state");
    partialTextEl.textContent = st.partial_text || "—";
    listenStatusEl.textContent = `识别中 · ${formatTime(st.elapsed_secs)} · ${
      st.audio_source === "loopback" ? "扬声器环回" : "麦克风"
    }`;

    finalListEl.innerHTML = "";
    for (const seg of st.segments) {
      const li = document.createElement("li");
      li.innerHTML = `<span class="time">${formatTime(seg.at_secs)}</span> ${escapeHtml(seg.text)}`;
      finalListEl.appendChild(li);
    }
    finalListEl.scrollTop = finalListEl.scrollHeight;

    if (!st.listening && listening) {
      onStopped();
    }
  } catch (e) {
    console.error(e);
  }
}

function escapeHtml(s) {
  return s
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;");
}

function onStopped() {
  listening = false;
  startBtn.style.display = "";
  stopBtn.style.display = "none";
  startBtn.disabled = !ready;
  stopBtn.disabled = true;
  clearBtn.disabled = !ready;
  settingsBtn.disabled = !ready;
  sourceSelect.disabled = false;
  deviceSelect.disabled = !ready;
  listenStatusEl.textContent = "";
  if (window._listenPoll) {
    clearInterval(window._listenPoll);
    window._listenPoll = null;
  }
}

async function startListening() {
  const deviceName = deviceSelect.value || null;
  if (deviceName) {
    await invoke("set_input_device", { deviceName });
  }
  await invoke("start_listening");
  listening = true;
  startBtn.style.display = "none";
  stopBtn.style.display = "";
  startBtn.disabled = true;
  stopBtn.disabled = false;
  clearBtn.disabled = true;
  settingsBtn.disabled = true;
  sourceSelect.disabled = true;
  deviceSelect.disabled = true;
  window._listenPoll = setInterval(pollListening, 120);
  pollListening();
}

async function stopListening() {
  await invoke("stop_listening");
  listenStatusEl.textContent = "正在停止…";
}

async function openSettings() {
  const s = await invoke("get_settings");
  setModelDir.value = s.model_dir;
  setNumThreads.value = s.num_threads;
  setChunkSize.value = s.chunk_size;
  settingsDialog.showModal();
}

async function applySettings() {
  const s = await invoke("get_settings");
  s.model_dir = setModelDir.value.trim();
  s.num_threads = parseInt(setNumThreads.value, 10);
  s.chunk_size = parseInt(setChunkSize.value, 10);
  ready = false;
  startBtn.disabled = true;
  settingsBtn.disabled = true;
  initStatusEl.textContent = "正在重新加载模型…";
  initStatusEl.className = "status-text";
  await invoke("apply_settings", { newSettings: s });
  pollTimer = setInterval(pollInit, 500);
}

sourceSelect.addEventListener("change", async () => {
  await invoke("set_audio_source", { source: sourceSelect.value });
  await loadDevices();
});

startBtn.addEventListener("click", () => startListening().catch(alert));
stopBtn.addEventListener("click", () => stopListening().catch(alert));
clearBtn.addEventListener("click", async () => {
  await invoke("clear_results");
  partialTextEl.textContent = "—";
  finalListEl.innerHTML = "";
});

settingsBtn.addEventListener("click", () => openSettings().catch(alert));
$("settings-cancel").addEventListener("click", () => settingsDialog.close());
settingsDialog.querySelector("form").addEventListener("submit", (e) => {
  e.preventDefault();
  settingsDialog.close();
  applySettings().catch(alert);
});

(async () => {
  pollTimer = setInterval(pollInit, 500);
  await pollInit();
  await loadDevices();
})();
