// Feeds Web Audio analysis into the WebAssembly port and draws its frames.
//
// Open questions, to be settled against the original (see PLAN.md):
// - WMP's spectrum scaling (dB range, smoothing, bin spacing) differs from
//   AnalyserNode's; this mapping is a first approximation.
// - The rate at which WMP9 called Render. Effects advance per frame, so the
//   rate changes their speed. 30 fps for now.
const FPS = 30;
const SA = 1024;

const { instance } = await WebAssembly.instantiateStreaming(fetch("pkg/wmpvis.wasm"));
const wasm = instance.exports;

const canvas = document.getElementById("canvas");
const ctx = canvas.getContext("2d");
const status = document.getElementById("status");

let handle = 0;
function createVis(kind) {
  if (handle) wasm.wmpvis_destroy(handle);
  handle = wasm.wmpvis_create(kind, (Date.now() / 1000) >>> 0); // the original seeds with time(NULL)
  canvas.width = wasm.wmpvis_frame_width(handle);
  canvas.height = wasm.wmpvis_frame_height(handle);
}
createVis(0);
document.getElementById("vis").onchange = (e) => createVis(Number(e.target.value));

// Audio graph: source -> splitter -> one analyser per channel (and source -> speakers).
let audioCtx, analysers, source, playing = false;
function ensureAudio() {
  if (audioCtx) return;
  audioCtx = new AudioContext();
  const splitter = audioCtx.createChannelSplitter(2);
  analysers = [0, 1].map((ch) => {
    const a = audioCtx.createAnalyser();
    a.fftSize = 2 * SA;
    a.smoothingTimeConstant = 0;
    splitter.connect(a, ch);
    return a;
  });
  ensureAudio.splitter = splitter;
}
function connect(node, toSpeakers) {
  ensureAudio();
  if (source) source.disconnect();
  source = node;
  source.connect(ensureAudio.splitter);
  if (toSpeakers) source.connect(audioCtx.destination);
  playing = true;
}

document.getElementById("file").onchange = async (e) => {
  const file = e.target.files[0];
  if (!file) return;
  ensureAudio();
  const el = new Audio(URL.createObjectURL(file));
  el.loop = true;
  await el.play();
  connect(audioCtx.createMediaElementSource(el), true);
  el.onpause = () => (playing = false);
  el.onplay = () => (playing = true);
  status.textContent = file.name;
};
document.getElementById("mic").onclick = async () => {
  ensureAudio();
  const stream = await navigator.mediaDevices.getUserMedia({ audio: true });
  connect(audioCtx.createMediaStreamSource(stream), false);
  status.textContent = "microphone";
};
document.getElementById("fullscreen").onclick = () => canvas.requestFullscreen();

const time = new Uint8Array(2 * SA);
function fillLevels() {
  const levels = new Uint8Array(wasm.memory.buffer, wasm.wmpvis_levels_ptr(handle), 4 * SA);
  for (let ch = 0; ch < 2; ch++) {
    if (analysers) {
      analysers[ch].getByteFrequencyData(levels.subarray(ch * SA, (ch + 1) * SA));
      analysers[ch].getByteTimeDomainData(time);
      levels.set(time.subarray(0, SA), (2 + ch) * SA);
    } else {
      levels.fill(0, ch * SA, (ch + 1) * SA);
      levels.fill(128, (2 + ch) * SA, (3 + ch) * SA);
    }
  }
}

function draw() {
  const w = wasm.wmpvis_frame_width(handle), h = wasm.wmpvis_frame_height(handle);
  const rgba = new Uint8ClampedArray(wasm.memory.buffer, wasm.wmpvis_frame_ptr(handle), w * h * 4);
  ctx.putImageData(new ImageData(rgba, w, h), 0, 0);
}

let last = performance.now(), acc = 0;
function tick(now) {
  acc += Math.min(now - last, 250);
  last = now;
  let rendered = false;
  while (acc >= 1000 / FPS) {
    acc -= 1000 / FPS;
    fillLevels();
    wasm.wmpvis_render(handle, playing ? 2 : 0);
    rendered = true;
  }
  if (rendered) draw();
  requestAnimationFrame(tick);
}
requestAnimationFrame(tick);
