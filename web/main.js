// The web player: audio from a file, the microphone or a shared tab/screen goes
// through an AudioWorklet (capture.js) to WMP9's own analysis in the wasm module,
// which feeds the visualization, as in the desktop app.
//
// URL parameters (kept up to date, so a reload keeps the settings): vis (alchemy,
// bars, spikes, particle, plenoptic, ambience, battery, scope), preset, res (Battery's
// render size), enhanced=1, unlocked=1 (enhanced mode at the display's refresh rate),
// scale (enhanced mode's render scale: auto, 1, 0.75, 0.5),
// seed, source=mic (start the microphone at once), gpu=0 (no WebGPU: enhanced
// passes on the CPU, frames shown with WebGL2), selftest=0 (WebGPU shows the frames
// only; enhanced passes on the CPU), threads=N (the CPU's work over N threads;
// threads=1: the single-threaded build, see wasm.js).

// WMP9 rendered visualizations at up to 30 frames a second, and they advance per frame.
// Unlocked (enhanced mode), the page renders at the display's rate instead, each render
// a step of 30/rate of a frame (wmpvis_core::pace), so nothing moves faster.
const FPS = 30;

// wmpvis_core::pace::Pacer: from when frames are shown, the renders each takes and
// their step (30 / the measured rate: the median interval over the last second).
class Pacer {
  constructor(hz) {
    this.step = Pacer.stepFor(hz);
    this.owed = 0;
    this.last = null;
    this.intervals = [];
  }
  static stepFor(hz) {
    return hz > 0 && Number.isFinite(hz) ? Math.min(1, Math.max(30 / 360, 30 / hz)) : 1;
  }
  get rate() {
    return 30 / this.step;
  }
  // A frame shown at `now` (seconds): [renders, the new step or null].
  frame(now) {
    const last = this.last;
    this.last = now;
    if (last === null) return [1, null];
    const dt = now - last;
    if (!(dt >= 0 && dt < 0.25)) {
      this.owed = 0;
      return [1, null];
    }
    this.owed += dt * 30;
    let changed = null;
    this.intervals.push(dt);
    if (this.intervals.reduce((a, b) => a + b, 0) >= 1) {
      const v = this.intervals.sort((a, b) => a - b);
      const step = Pacer.stepFor(1 / v[v.length >> 1]);
      if (Math.abs(step - this.step) > 0.05 * this.step) {
        this.step = step;
        changed = step;
      }
      this.intervals = [];
    }
    const n = Math.min(3, Math.max(0, Math.floor(this.owed / this.step + 0.5)));
    this.owed = Math.min(2 * this.step, Math.max(-this.step, this.owed - n * this.step));
    return [n, changed];
  }
}

import { createPresenter, layout } from "./present.js";
import { check, gpuPresenter, initGpu, selftestCases } from "./gpu.js";
import { applyCustom, createPanel, loadCustoms } from "./panel.js";
import { loadWasm } from "./wasm.js";

// Threads need the page cross-origin isolated, which the service worker (sw.js)
// does: the first time, register it and reload once through it.
async function isolate() {
  if (globalThis.crossOriginIsolated || !navigator.serviceWorker) return;
  if (new URLSearchParams(location.search).get("threads") === "1") return;
  try {
    await navigator.serviceWorker.register("sw.js");
    await navigator.serviceWorker.ready;
  } catch (e) {
    console.warn("wmpvis: no service worker, so one thread:", e.message);
    return;
  }
  if (sessionStorage.getItem("wmpvis-isolate")) return; // reloaded once already: stay as it is
  sessionStorage.setItem("wmpvis-isolate", "1");
  location.reload();
  await new Promise(() => {});
}
await isolate();
const loaded = await loadWasm(new URLSearchParams(location.search));
const wasm = loaded.wasm;
const h = wasm.wmpvis_new();

const $ = (id) => document.getElementById(id);
const canvas = $("canvas");
const ui = {
  vis: $("vis"), preset: $("preset"), res: $("res"), enhanced: $("enhanced"), unlocked: $("unlocked"),
  file: $("file"), mic: $("mic"), share: $("share"), fullscreen: $("fullscreen"),
  scale: $("scale"), player: $("player"), source: $("source"), stats: $("stats"), hint: $("hint"), stage: $("stage"),
  params: $("params"), panel: $("panel"),
};

const decoder = new TextDecoder();
// A module call can grow its memory, which detaches views of the old buffer: call
// first, then view wasm.memory.buffer.
const text = (len) => {
  const ptr = wasm.wmpvis_text_ptr(h);
  // A copy: TextDecoder refuses the threaded build's shared memory.
  return decoder.decode(new Uint8Array(wasm.memory.buffer, ptr, len).slice());
};
const encoder = new TextEncoder();
// Text going in: written to the module's buffer; returns its length in bytes.
const writeText = (s) => {
  const bytes = encoder.encode(s);
  const ptr = wasm.wmpvis_text_in(h, bytes.length);
  new Uint8Array(wasm.memory.buffer, ptr, bytes.length).set(bytes);
  return bytes.length;
};

const params = new URLSearchParams(location.search);
// The parameter panel (panel.js), made once the controls below exist.
let panel = null;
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
  if (!gpuPasses) {
    console.warn(`CPU fallback: enhanced mode's passes run on the CPU (${loaded.note}; slower, the frames are the same), ` +
      `frames shown with ${presenter.kind}. Why: ${gpuNote}.`);
  }
  window.wmpvisGpu = { note: gpuNote, presenter: presenter.kind, passes: gpuPasses, errors: gpu?.errors, threads: loaded.threads };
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
// For web/perf.py --threads-check: each case ({vis, preset, w, h, frames, every,
// step}) rendered enhanced from the synthetic signal on the CPU; a hash of every
// `every`th frame (FNV-1a of its pixels), to compare the threaded build with the
// single-threaded one.
window.wmpvisFrameHashes = (cases) => cases.map((c) => {
  const s = wasm.wmpvis_new(), out = [];
  try {
    wasm.wmpvis_set_enhanced(s, true);
    wasm.wmpvis_resize(s, c.w, c.h);
    wasm.wmpvis_set_vis(s, kindIndex(c.vis), 7, c.preset);
    if (c.step) wasm.wmpvis_set_step(s, c.step);
    for (let f = 0; f < c.frames; f++) {
      wasm.wmpvis_render_synth(s, f);
      if ((f + 1) % c.every) continue;
      const n = wasm.wmpvis_frame_width(s) * wasm.wmpvis_frame_height(s);
      const px = new Uint32Array(wasm.memory.buffer, wasm.wmpvis_pixels_ptr(s), n);
      let x = 0x811c9dc5;
      for (let k = 0; k < n; k++) x = Math.imul(x ^ (px[k] & 0xffffff), 0x01000193);
      out.push((x >>> 0).toString(16));
    }
  } finally {
    wasm.wmpvis_free(s);
  }
  return out.join(" ");
});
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

// The custom presets of the current visualization (panel.js), and the one applied
// last (its name), until another preset is chosen.
let activeCustom = null;
const customs = () => loadCustoms().filter((c) => c.vis === kinds[Number(ui.vis.value)].id);

function refreshOptions() {
  fillSelect(ui.preset, wasm.wmpvis_preset_count(h), (i) => text(wasm.wmpvis_preset_name(h, i)),
    wasm.wmpvis_current_preset(h));
  const mine = customs();
  if (mine.length) {
    const group = document.createElement("optgroup");
    group.label = "My presets";
    mine.forEach((c, i) => group.append(new Option(c.name, "c" + i)));
    ui.preset.append(group);
    ui.preset.hidden = false;
    const k = mine.findIndex((c) => c.name === activeCustom);
    if (k >= 0) ui.preset.value = "c" + k;
  }
  panel?.changed();
  fillSelect(ui.res, wasm.wmpvis_resolution_count(h), (i) => text(wasm.wmpvis_resolution_name(h, i)),
    wasm.wmpvis_resolution(h));
  const on = ui.enhanced.checked, has = wasm.wmpvis_enhanced(h);
  ui.enhanced.parentElement.title = on && !has ? "No enhanced mode for this visualization yet: original shown" : "";
  ui.enhanced.parentElement.classList.toggle("unavailable", on && !has);
  applyPace();
}

// Unlocked frame rate: applies only in enhanced mode, where the visualization has it.
let pacer = null;
function applyPace() {
  ui.unlocked.parentElement.hidden = !ui.enhanced.checked;
  const on = ui.unlocked.checked && ui.enhanced.checked && wasm.wmpvis_enhanced(h);
  if (on && !pacer) pacer = new Pacer(60);
  if (!on) pacer = null;
  wasm.wmpvis_set_step(h, pacer ? pacer.step : 1);
  needsFrame = true;
}

function setUnlocked(on) {
  ui.unlocked.checked = on;
  if (on) params.set("unlocked", 1); else params.delete("unlocked");
  saveParams();
  applyPace();
}

function setVis(k, preset = 0) {
  activeCustom = null;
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
  activeCustom = null;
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

panel = createPanel(ui.panel, {
  wasm, h, text,
  visId: () => kinds[Number(ui.vis.value)].id,
  activeCustom: () => activeCustom,
  onPresetsChanged(name) {
    activeCustom = name;
    refreshOptions();
  },
  // The preset as it comes (a custom one: its values again).
  onReset() {
    const c = customs().find((c) => c.name === activeCustom);
    if (c) applyCustom(wasm, h, writeText, c);
    else wasm.wmpvis_select_preset(h, wasm.wmpvis_current_preset(h));
  },
});
ui.params.onclick = () => panel.toggle();

ui.vis.onchange = () => setVis(Number(ui.vis.value));
// A custom preset: its base preset, then its values.
function setCustom(c) {
  if (applyCustom(wasm, h, writeText, c)) {
    activeCustom = c.name;
    params.set("preset", c.base);
    saveParams();
  }
  refreshOptions();
}

ui.preset.onchange = () => {
  const v = ui.preset.value;
  if (v.startsWith("c")) setCustom(customs()[Number(v.slice(1))]);
  else setPreset(Number(v));
};
ui.res.onchange = () => setResolution(Number(ui.res.value));
ui.enhanced.onchange = () => setEnhanced(ui.enhanced.checked);
ui.unlocked.onchange = () => setUnlocked(ui.unlocked.checked);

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
// Not from the parameter panel (its controls take double clicks).
ui.stage.ondblclick = (e) => !ui.panel.contains(e.target) && toggleFullscreen();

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

// The next of a select's options (the stock presets only: after a custom one, the first).
const cycle = (select) => {
  const n = [...select.options].filter((o) => !o.value.startsWith("c")).length;
  return n && !select.value.startsWith("c") ? (Number(select.value) + 1) % n : 0;
};
addEventListener("keydown", (e) => {
  if (e.ctrlKey || e.metaKey || e.altKey || e.target instanceof HTMLInputElement && e.target.type !== "checkbox") return;
  switch (e.key.toLowerCase()) {
    case "v": setVis((Number(ui.vis.value) + 1) % kinds.length); break;
    case "p": if (ui.preset.options.length > 1) setPreset(cycle(ui.preset)); break;
    case "r": if (ui.res.options.length > 1) setResolution(cycle(ui.res)); break;
    case "e": setEnhanced(!ui.enhanced.checked); break;
    case "u": if (ui.enhanced.checked) setUnlocked(!ui.unlocked.checked); break;
    case "f": toggleFullscreen(); break;
    case "o": panel.toggle(); break;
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
// Renders `n` steps and shows the last.
function renderFrame(n) {
  feedAudio();
  let r = 0;
  const t0 = performance.now();
  for (let i = 0; i < n; i++) {
    const t = performance.now();
    wasm.wmpvis_render(h, playState());
    r += performance.now() - t;
    presenter.upload();
  }
  draw();
  const t2 = performance.now();
  renderMs += r;
  drawMs += t2 - t0 - r;
  worstMs = Math.max(worstMs, t2 - t0);
  needsFrame = false;
  frames++;
}

function tick(now) {
  if (pacer) {
    // Unlocked: every display refresh, as many steps as the time asks (usually one).
    const [n, changed] = pacer.frame(now / 1000);
    if (changed) wasm.wmpvis_set_step(h, changed);
    if (n || needsFrame) renderFrame(Math.max(n, 1));
    else if (drawnSize !== stageSize) draw();
  } else if (now >= next || needsFrame) {
    renderFrame(1);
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
    ui.stats.title = `${gpuNote}; CPU: ${loaded.note}`;
    window.wmpvisPerf = { width: w, height: hh, scale: k, fps: frames, renderMs: ms, drawMs: dms, worstMs, gpu: !!presenter.scripted, threads: loaded.threads };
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
ui.unlocked.checked = params.get("unlocked") === "1";
setEnhanced(params.get("enhanced") === "1");
setVis(startKind, startPreset);
if (startPreset) params.set("preset", startPreset);
if (startRes !== null) setResolution(Number(startRes));
saveParams();
if (params.get("source") === "mic") startMic();
requestAnimationFrame(tick);
