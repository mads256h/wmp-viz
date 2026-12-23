// The web player: audio from a file, the microphone or a shared tab/screen goes
// through an AudioWorklet (capture.js) to WMP9's own analysis in the wasm module,
// which feeds the visualization, as in the desktop app.
//
// URL parameters (kept up to date, so a reload keeps the settings): vis (alchemy,
// bars, spikes, particle, plenoptic, ambience, battery, scope), preset, res (Battery's
// render size), enhanced=1, scale (enhanced mode's render scale: auto, 1, 0.75, 0.5),
// seed, source=mic (start the microphone at once), gpu=0 (no WebGPU: enhanced
// passes on the CPU, frames shown with WebGL2), selftest=0 (WebGPU shows the frames
// only; enhanced passes on the CPU).

// WMP9 rendered visualizations at up to 30 frames a second, and they advance per frame.
const FPS = 30;

import { createPresenter, layout } from "./present.js";
import { check, gpuPresenter, initGpu, selftestCases } from "./gpu.js";

const { instance } = await WebAssembly.instantiateStreaming(fetch("pkg/wmpvis.wasm"));
const wasm = instance.exports;
const h = wasm.wmpvis_new();

const $ = (id) => document.getElementById(id);
const canvas = $("canvas");
const ui = {
  vis: $("vis"), preset: $("preset"), res: $("res"), enhanced: $("enhanced"),
  file: $("file"), mic: $("mic"), share: $("share"), fullscreen: $("fullscreen"),
  scale: $("scale"), player: $("player"), source: $("source"), stats: $("stats"), hint: $("hint"), stage: $("stage"),
};

const decoder = new TextDecoder();
// A module call can grow its memory, which detaches views of the old buffer: call
// first, then view wasm.memory.buffer.
const text = (len) => {
  const ptr = wasm.wmpvis_text_ptr(h);
  return decoder.decode(new Uint8Array(wasm.memory.buffer, ptr, len));
};

const params = new URLSearchParams(location.search);
let needsFrame = true;
function saveParams() {
  history.replaceState(null, "", "?" + params.toString());
}

// --- Visualization and its options --------------------------------------------------

const kinds = [];
for (let k = 0; k < wasm.wmpvis_kind_count(); k++) {
  kinds.push({ id: text(wasm.wmpvis_kind_id(h, k)), title: text(wasm.wmpvis_kind_title(h, k)) });
  ui.vis.add(new Option(kinds[k].title, k));
}
const kindIndex = (id) => kinds.findIndex((k) => k.id === id);

// WebGPU, if the browser has it (gpu.js): it shows the frames (else WebGL2 does), and
// once its self-test gives the CPU's frames, enhanced passes run on it.
const params0 = new URLSearchParams(location.search);
let gpu = null, gpuNote = "no WebGPU", gpuPasses = false;
if (params0.get("gpu") !== "0") {
  try {
    gpu = await initGpu(wasm, h);
  } catch (e) {
    console.warn("WebGPU:", e.message);
    gpuNote = `WebGPU failed (${e.message})`;
  }
} else {
  gpuNote = "WebGPU off (gpu=0)";
}
const presenter = gpu ? gpuPresenter(canvas, gpu, wasm, h, (w, hh) => layout(wasm, h, w, hh)) : createPresenter(canvas, wasm, h);
// The self-test runs beside the frame loop (on the CPU meanwhile). Resolves when done.
const gpuReady = (async () => {
  if (gpu && params0.get("selftest") === "0") gpuNote = "WebGPU shows the frames (selftest=0)";
  else if (gpu) {
    const t = performance.now();
    const err = await check(gpu, wasm, selftestCases(kindIndex));
    if (err) {
      console.warn("WebGPU self-test:", err);
      gpuNote = `WebGPU shows the frames; its passes differ from the CPU's (${err}): not used`;
    } else {
      gpuNote = `WebGPU (self-test ${Math.round(performance.now() - t)} ms)`;
      gpuPasses = true;
      wasm.wmpvis_gpu_start(h, gpu.maxBinding);
      // A visualization records from its start: an enhanced one starts again.
      if (ui.enhanced.checked) {
        const preset = wasm.wmpvis_current_preset(h), res = params.get("res");
        setVis(Number(ui.vis.value), preset);
        if (preset) params.set("preset", preset);
        if (res !== null) setResolution(Number(res));
        saveParams();
      }
    }
  }
  window.wmpvisGpu = { note: gpuNote, presenter: presenter.kind, passes: gpuPasses, errors: gpu?.errors };
})();
// For web/perf.py --gpu-check: cases of {vis, preset, w, h, frames, every}, run on
// this page's GPU and CPU; null if alike, else what differed.
window.wmpvisPresetCount = (vis) => {
  const s = wasm.wmpvis_new();
  wasm.wmpvis_set_vis(s, kindIndex(vis), 7, 0);
  const n = wasm.wmpvis_preset_count(s);
  wasm.wmpvis_free(s);
  return n;
};
window.wmpvisGpuCheck = async (cases) => {
  await gpuReady;
  if (!gpu) return `no GPU: ${gpuNote}`;
  return check(gpu, wasm, cases.map((c) => ({ label: `${c.vis} preset ${c.preset}`, kind: kindIndex(c.vis), ...c })));
};

function fillSelect(select, count, name, current) {
  select.replaceChildren();
  for (let i = 0; i < count; i++) select.add(new Option(name(i), i));
  select.value = current;
  select.hidden = count < 2;
}

function refreshOptions() {
  fillSelect(ui.preset, wasm.wmpvis_preset_count(h), (i) => text(wasm.wmpvis_preset_name(h, i)),
    wasm.wmpvis_current_preset(h));
  fillSelect(ui.res, wasm.wmpvis_resolution_count(h), (i) => text(wasm.wmpvis_resolution_name(h, i)),
    wasm.wmpvis_resolution(h));
  const on = ui.enhanced.checked, has = wasm.wmpvis_enhanced(h);
  ui.enhanced.parentElement.title = on && !has ? "No enhanced mode for this visualization yet: original shown" : "";
  ui.enhanced.parentElement.classList.toggle("unavailable", on && !has);
}

function setVis(k, preset = 0) {
  const seed = Number(params.get("seed") ?? (Date.now() / 1000) >>> 0); // the original seeds with time(NULL)
  wasm.wmpvis_set_vis(h, k, seed, preset);
  renderSize = [0, 0];
  applySize();
  ui.vis.value = k;
  params.set("vis", kinds[k].id);
  params.delete("preset");
  params.delete("res");
  saveParams();
  refreshOptions();
  needsFrame = true;
}

function setPreset(i) {
  if (wasm.wmpvis_select_preset(h, i)) {
    params.set("preset", i);
    saveParams();
  }
  refreshOptions();
}

function setResolution(i) {
  if (wasm.wmpvis_set_resolution(h, i)) {
    params.set("res", i);
    saveParams();
  }
  refreshOptions();
}

function setEnhanced(on) {
  ui.enhanced.checked = on;
  wasm.wmpvis_set_enhanced(h, on);
  ui.scale.hidden = !on;
  applySize();
  if (on) params.set("enhanced", 1); else params.delete("enhanced");
  saveParams();
  refreshOptions();
}

ui.vis.onchange = () => setVis(Number(ui.vis.value));
ui.preset.onchange = () => setPreset(Number(ui.preset.value));
ui.res.onchange = () => setResolution(Number(ui.res.value));
ui.enhanced.onchange = () => setEnhanced(ui.enhanced.checked);

// --- Canvas size ---------------------------------------------------------------------

// The visualization gets the stage's size in device pixels: wmp.dll's GDI ones draw at
// the window's size, and enhanced mode renders at native resolution. The others render
// at their fixed size, which the module stretches to fit as XP's StretchBlt did.
let stageSize = [384, 288];
// Enhanced mode renders at native resolution on one thread here, which a big or
// high-density screen can make too slow: it can render smaller, and the browser
// scales the picture up smoothly. Auto steps down when frames take too long and back
// up when there is room, rarely, since a new size restarts some pictures.
const SCALES = [1, 0.85, 0.7, 0.6, 0.5, 0.4];
let autoStep = 0, slowFor = 0, fastFor = 0;
const renderScale = () => {
  if (!ui.enhanced.checked) return 1;
  return ui.scale.value === "auto" ? SCALES[autoStep] : Number(ui.scale.value);
};
let renderSize = [0, 0];
function applySize() {
  const k = renderScale();
  const size = stageSize.map((v) => Math.max(1, Math.round(v * k)));
  if (size[0] === renderSize[0] && size[1] === renderSize[1]) return;
  renderSize = size;
  wasm.wmpvis_resize(h, size[0], size[1]);
  needsFrame = true;
}
// Called once a second with the average render time.
function adaptScale(ms) {
  if (!ui.enhanced.checked || ui.scale.value !== "auto") return;
  slowFor = ms > 26 ? slowFor + 1 : 0;
  fastFor = ms < 11 ? fastFor + 1 : 0;
  if (slowFor >= 2 && autoStep < SCALES.length - 1) {
    // As many steps down as the time suggests (it goes with the pixel count).
    const want = SCALES[autoStep] * Math.sqrt(22 / ms);
    while (autoStep < SCALES.length - 1 && SCALES[autoStep] > want) autoStep++;
    slowFor = 0;
    applySize();
  } else if (fastFor >= 5 && autoStep > 0) {
    autoStep--;
    fastFor = 0;
    applySize();
  }
}
ui.scale.value = params.get("scale") ?? "auto";
ui.scale.onchange = () => {
  autoStep = 0;
  if (ui.scale.value === "auto") params.delete("scale"); else params.set("scale", ui.scale.value);
  saveParams();
  applySize();
};

new ResizeObserver(([e]) => {
  const box = e.devicePixelContentBoxSize?.[0];
  const w = box ? box.inlineSize : Math.round(e.contentRect.width * devicePixelRatio);
  const hh = box ? box.blockSize : Math.round(e.contentRect.height * devicePixelRatio);
  stageSize = [Math.max(1, w), Math.max(1, hh)];
  applySize();
}).observe(ui.stage);

function toggleFullscreen() {
  if (document.fullscreenElement) document.exitFullscreen();
  else ui.stage.requestFullscreen();
}
ui.fullscreen.onclick = toggleFullscreen;
ui.stage.ondblclick = toggleFullscreen;

// --- Audio ---------------------------------------------------------------------------

let audioCtx, capture, source, stream, element;
const queue = [];
let lastAudio = -Infinity;

async function ensureAudio() {
  if (audioCtx) {
    await audioCtx.resume();
    return;
  }
  audioCtx = new AudioContext();
  await audioCtx.audioWorklet.addModule("capture.js");
  capture = new AudioWorkletNode(audioCtx, "wmpvis-capture", {
    numberOfInputs: 1, numberOfOutputs: 1, channelCount: 2, channelCountMode: "explicit",
  });
  capture.port.onmessage = (e) => {
    queue.push(e.data);
    lastAudio = performance.now();
  };
  // Silent, but connected to the output so that the browser keeps running it.
  const mute = audioCtx.createGain();
  mute.gain.value = 0;
  capture.connect(mute).connect(audioCtx.destination);
  wasm.wmpvis_set_audio_format(h, audioCtx.sampleRate, 2);
}

function stopSource() {
  source?.disconnect();
  stream?.getTracks().forEach((t) => t.stop());
  element?.pause();
  source = stream = element = undefined;
  ui.player.replaceChildren();
}

function useStream(s, label) {
  stopSource();
  stream = s;
  source = audioCtx.createMediaStreamSource(s);
  source.connect(capture); // not to the speakers
  s.getAudioTracks()[0].onended = () => {
    if (stream === s) setSource("no audio");
  };
  setSource(label);
}

function setSource(label) {
  ui.source.textContent = label;
  ui.hint.hidden = Boolean(source);
}

const rawAudio = { echoCancellation: false, noiseSuppression: false, autoGainControl: false };

ui.file.onchange = async () => {
  const file = ui.file.files[0];
  if (!file) return;
  await ensureAudio();
  stopSource();
  // A media element can feed only one source node, so each file gets a new one.
  element = new Audio(URL.createObjectURL(file));
  element.controls = true;
  element.loop = true;
  ui.player.append(element);
  source = audioCtx.createMediaElementSource(element);
  source.connect(capture);
  source.connect(audioCtx.destination);
  setSource(file.name);
  element.play();
};

async function startMic() {
  try {
    await ensureAudio();
    useStream(await navigator.mediaDevices.getUserMedia({ audio: rawAudio }), "microphone");
  } catch (e) {
    setSource(`microphone: ${e.message}`);
  }
}
ui.mic.onclick = startMic;

ui.share.onclick = async () => {
  try {
    await ensureAudio();
    // Browsers share audio only along with a picture: a tab (with "share tab audio")
    // or, in some, the whole screen with the system's audio.
    const s = await navigator.mediaDevices.getDisplayMedia({
      video: true, audio: rawAudio, systemAudio: "include", selfBrowserSurface: "exclude",
    });
    s.getVideoTracks().forEach((t) => t.stop());
    if (!s.getAudioTracks().length) {
      s.getTracks().forEach((t) => t.stop());
      setSource("the shared tab/screen has no audio: tick \"share audio\"");
      return;
    }
    useStream(s, `shared: ${s.getAudioTracks()[0].label || "tab audio"}`);
  } catch (e) {
    setSource(`sharing: ${e.message}`);
  }
};

// Like WMP, render only while audio plays: a paused file, or a stream that has stopped
// delivering, holds the picture.
function playState() {
  if (element) return element.paused ? 1 : 2;
  return source && performance.now() - lastAudio < 500 ? 2 : 1;
}

function feedAudio() {
  for (const block of queue) {
    wasm.wmpvis_audio_ptr(h, block.length);
    // (The pointer is read again after the call: it may have grown the memory.)
    const ptr = wasm.wmpvis_audio_ptr(h, block.length);
    new Float32Array(wasm.memory.buffer, ptr, block.length).set(block);
    wasm.wmpvis_push_audio(h, block.length);
  }
  queue.length = 0;
}

// --- Keys (as in the desktop app) ----------------------------------------------------

const cycle = (select) => {
  const n = select.options.length;
  return n ? (Number(select.value) + 1) % n : 0;
};
addEventListener("keydown", (e) => {
  if (e.ctrlKey || e.metaKey || e.altKey || e.target instanceof HTMLInputElement && e.target.type !== "checkbox") return;
  switch (e.key.toLowerCase()) {
    case "v": setVis((Number(ui.vis.value) + 1) % kinds.length); break;
    case "p": if (ui.preset.options.length > 1) setPreset(cycle(ui.preset)); break;
    case "r": if (ui.res.options.length > 1) setResolution(cycle(ui.res)); break;
    case "e": setEnhanced(!ui.enhanced.checked); break;
    case "f": toggleFullscreen(); break;
    default: return;
  }
  e.preventDefault();
});

// --- Frame loop ----------------------------------------------------------------------

// The canvas is the stage's size in device pixels; the presenter lays the frame out
// in it (present.js).
let drawnSize = [0, 0];
function draw() {
  presenter.draw(stageSize[0], stageSize[1]);
  drawnSize = stageSize;
}

// For web/perf.py --check: the presenter's pixels against the module's CPU reference
// (not for frames from the GPU's passes: the CPU has not drawn those; --gpu-check
// compares them).
window.wmpvisCheck = async () => {
  if (!presenter.read || presenter.scripted) return { presenter: presenter.kind, scripted: !!presenter.scripted };
  const [w, hh] = stageSize;
  // The reference first: the frame loop may render again while the canvas is read.
  // (The pointer before the memory: the call may grow it.)
  const ptr = wasm.wmpvis_shown_rgba(h, w, hh);
  const want = new Uint8Array(wasm.memory.buffer, ptr, w * hh * 4).slice();
  const frame = [wasm.wmpvis_frame_width(h), wasm.wmpvis_frame_height(h)];
  const smooth = layout(wasm, h, w, hh)[10];
  draw();
  const got = await presenter.read();
  let bad = 0, first = null;
  for (let k = 0; k < got.length; k += 4) {
    if (got[k] !== want[k] || got[k + 1] !== want[k + 1] || got[k + 2] !== want[k + 2]) {
      if (!bad) first = { x: (k / 4) % w, y: Math.floor(k / 4 / w), got: [...got.subarray(k, k + 3)], want: [...want.subarray(k, k + 3)] };
      bad++;
    }
  }
  return { presenter: presenter.kind, canvas: [w, hh], frame, smooth, bad, first };
};

let next = performance.now(), frames = 0, renderMs = 0, drawMs = 0, worstMs = 0, statsAt = performance.now();
// The last second's frame times, for web/perf.py and anyone curious (devtools).
window.wmpvisPerf = null;
function tick(now) {
  if (now >= next || needsFrame) {
    feedAudio();
    const t0 = performance.now();
    wasm.wmpvis_render(h, playState());
    const t1 = performance.now();
    presenter.upload();
    draw();
    const t2 = performance.now();
    renderMs += t1 - t0;
    drawMs += t2 - t1;
    worstMs = Math.max(worstMs, t2 - t0);
    needsFrame = false;
    frames++;
    // One frame per period; after a stall, skip ahead rather than render a burst.
    next += 1000 / FPS;
    if (next < now) next = now + 1000 / FPS;
  } else if (drawnSize !== stageSize) {
    draw();
  }
  if (now - statsAt >= 1000) {
    const [w, hh] = [wasm.wmpvis_frame_width(h), wasm.wmpvis_frame_height(h)];
    const ms = renderMs / Math.max(frames, 1);
    const dms = drawMs / Math.max(frames, 1);
    const k = renderScale();
    const scale = k < 1 ? ` (${Math.round(k * 100)}%)` : "";
    const on = presenter.scripted ? " · GPU" : "";
    ui.stats.textContent = `${w}×${hh}${scale} · ${frames} fps · ${ms.toFixed(1)} + ${dms.toFixed(1)} ms${on}`;
    ui.stats.title = gpuNote;
    window.wmpvisPerf = { width: w, height: hh, scale: k, fps: frames, renderMs: ms, drawMs: dms, worstMs, gpu: !!presenter.scripted };
    if (frames) adaptScale(ms + dms);
    frames = 0;
    renderMs = 0;
    drawMs = 0;
    worstMs = 0;
    statsAt = now;
  }
  requestAnimationFrame(tick);
}

// --- Start ---------------------------------------------------------------------------

const startKind = Math.max(0, kinds.findIndex((k) => k.id === params.get("vis")));
const startPreset = Number(params.get("preset") ?? 0);
const startRes = params.get("res");
setEnhanced(params.get("enhanced") === "1");
setVis(startKind, startPreset);
if (startPreset) params.set("preset", startPreset);
if (startRes !== null) setResolution(Number(startRes));
saveParams();
if (params.get("source") === "mic") startMic();
requestAnimationFrame(tick);
