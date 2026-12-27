// WebGPU: enhanced mode's passes on the GPU, and putting frames on the canvas.
//
// The wasm module plans what runs (wmpvis_core::plan, the same code the desktop app
// replays with wgpu) and encodes it as words (wmpvis_gpu_plan, documented at
// Gpu::encode in crates/wmpvis-web); this replays them. The shaders come from the
// module too (wmpvis_shader), so the two sides cannot drift apart. Before a page
// uses its GPU, `check` runs a few presets on both and compares the frames.
// Nothing here may touch WebGPU's globals (GPUBufferUsage, ...) when the module
// loads: browsers without WebGPU (Firefox, LibreWolf) do not define them.

// The device, its compute pipelines and the presenting shader; null without WebGPU
// (or one that cannot run the passes).
export async function initGpu(wasm, h) {
  if (!navigator.gpu) return null;
  let adapter = await navigator.gpu.requestAdapter();
  // Just after the browser starts, its GPU process may not be ready yet.
  if (!adapter) {
    await new Promise((r) => setTimeout(r, 1000));
    adapter = await navigator.gpu.requestAdapter();
  }
  if (!adapter) return null;
  const l = adapter.limits;
  const maxBinding = Math.min(l.maxStorageBufferBindingSize, l.maxBufferSize, 0xffffffff);
  if (l.maxStorageBuffersPerShaderStage < 4) return null;
  const device = await adapter.requestDevice({
    requiredLimits: { maxStorageBufferBindingSize: maxBinding, maxBufferSize: l.maxBufferSize },
  });
  const decoder = new TextDecoder();
  const shader = (i) => {
    const len = wasm.wmpvis_shader(h, i);
    return decoder.decode(new Uint8Array(wasm.memory.buffer, wasm.wmpvis_text_ptr(h), len).slice());
  };
  const n = wasm.wmpvis_pipe_count();
  const modules = [];
  for (let i = 0; i <= n; i++) modules.push(device.createShaderModule({ code: shader(i) }));
  // Every shader's errors, not only the first.
  const failed = [];
  for (const [i, m] of modules.entries()) {
    for (const msg of (await m.getCompilationInfo()).messages) {
      if (msg.type === "error") failed.push(`shader ${i}, ${msg.lineNum}:${msg.linePos}: ${msg.message}`);
    }
  }
  if (failed.length) throw new Error(`WebGPU shaders: ${failed.join("; ")}`);
  device.pushErrorScope("validation");
  const pipes = modules.slice(0, n).map((module) =>
    device.createComputePipeline({ layout: "auto", compute: { module, entryPoint: "main" } }));
  const present = modules[n];
  const error = await device.popErrorScope();
  if (error) throw new Error(`WebGPU pipelines: ${error.message}`);
  // Errors the device reports (validation, lost), for `check`.
  const errors = [];
  device.addEventListener("uncapturederror", (e) => errors.push(e.error.message));
  device.lost.then((i) => errors.push(`device lost: ${i.message}`));
  return { device, pipes, present, maxBinding, errors, info: adapter.info ?? {} };
}

// Replays a session's plans; keeps its buffers.
export function runner(gpu, wasm, h) {
  const { device, pipes } = gpu;
  const bufs = new Map();
  const view = (addr, bytes) => new Uint8Array(wasm.memory.buffer, addr, bytes);
  // A buffer holding these bytes of the module's memory.
  const made = (addr, bytes, usage) => {
    const b = device.createBuffer({ size: Math.max(16, Math.ceil(bytes / 4) * 4), usage: usage | GPUBufferUsage.COPY_DST });
    if (bytes) device.queue.writeBuffer(b, 0, wasm.memory.buffer, addr, bytes);
    return b;
  };
  return {
    bufs,
    // Runs the last render's plan; what it shows ({res, stride, w, h}), or null if
    // the frame is the CPU's.
    run() {
      const len = wasm.wmpvis_gpu_plan(h);
      if (!len) return null;
      const w = new Uint32Array(wasm.memory.buffer, wasm.wmpvis_gpu_plan_ptr(h), len).slice();
      const enc = device.createCommandEncoder();
      const temp = [];
      let shown = null;
      for (let i = 0; i < w.length;) {
        switch (w[i]) {
          case 1: {
            bufs.get(w[i + 1])?.destroy();
            bufs.set(w[i + 1], device.createBuffer({
              size: Math.max(16, w[i + 2]),
              usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_SRC | GPUBufferUsage.COPY_DST,
            }));
            i += 3;
            break;
          }
          case 2:
            bufs.set(0x10000000 | w[i + 1], made(w[i + 2], w[i + 3], GPUBufferUsage.STORAGE));
            i += 4;
            break;
          case 3:
            bufs.get(0x10000000 | w[i + 1])?.destroy();
            bufs.delete(0x10000000 | w[i + 1]);
            i += 2;
            break;
          case 4:
            enc.clearBuffer(bufs.get(w[i + 1]), 0, w[i + 2]);
            i += 3;
            break;
          case 5: {
            const [pipe, gx, gy, nb] = [w[i + 1], w[i + 2], w[i + 3], w[i + 4]];
            i += 5;
            const entries = [];
            for (let k = 0; k < nb; k++, i += 3) {
              let buffer;
              if (w[i] === 0) buffer = bufs.get(w[i + 1]);
              else {
                buffer = made(w[i + 1], w[i + 2], w[i] === 1 ? GPUBufferUsage.STORAGE : GPUBufferUsage.UNIFORM);
                temp.push(buffer);
              }
              entries.push({ binding: k, resource: { buffer } });
            }
            const p = pipes[pipe];
            const pass = enc.beginComputePass();
            pass.setPipeline(p);
            pass.setBindGroup(0, device.createBindGroup({ layout: p.getBindGroupLayout(0), entries }));
            pass.dispatchWorkgroups(gx, gy);
            pass.end();
            break;
          }
          case 6:
            shown = { res: w[i + 1], stride: w[i + 2], w: w[i + 3], h: w[i + 4] };
            i += 5;
            break;
          case 7:
            for (const b of bufs.values()) b.destroy();
            bufs.clear();
            i += 1;
            break;
          default:
            throw new Error(`gpu plan: command ${w[i]} at ${i}`);
        }
      }
      device.queue.submit([enc.finish()]);
      for (const b of temp) b.destroy();
      return shown;
    },
    // The frame `shown` read back: w×h 0x00RRGGBB words.
    async read(shown) {
      const size = shown.stride * shown.h;
      const staging = device.createBuffer({ size, usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ });
      const enc = device.createCommandEncoder();
      enc.copyBufferToBuffer(bufs.get(shown.res), 0, staging, 0, size);
      device.queue.submit([enc.finish()]);
      await staging.mapAsync(GPUMapMode.READ);
      const rows = new Uint32Array(staging.getMappedRange().slice(0));
      staging.destroy();
      const out = new Uint32Array(shown.w * shown.h), s = shown.stride / 4;
      for (let y = 0; y < shown.h; y++) out.set(rows.subarray(y * s, y * s + shown.w), y * shown.w);
      return out;
    },
    destroy() {
      for (const b of bufs.values()) b.destroy();
      bufs.clear();
    },
  };
}

// Compares the GPU with the CPU: for each case ({kind, preset, w, h, frames,
// every}), a session drawing on the CPU and one recording, fed the synthetic signal;
// frames compared every `every` and at the end. Resolves to null if all are alike,
// else what differed.
export async function check(gpu, wasm, cases) {
  const { device } = gpu;
  const before = gpu.errors.length;
  const errors = async () => {
    await device.queue.onSubmittedWorkDone();
    return gpu.errors.length > before ? `WebGPU: ${gpu.errors.slice(before).join("; ")}` : null;
  };
  try {
    for (const c of cases) {
      const cpu = wasm.wmpvis_new(), gs = wasm.wmpvis_new();
      const r = runner(gpu, wasm, gs);
      try {
        for (const s of [cpu, gs]) {
          wasm.wmpvis_set_enhanced(s, true);
          wasm.wmpvis_resize(s, c.w, c.h);
          wasm.wmpvis_set_vis(s, c.kind, 7, c.preset);
        }
        wasm.wmpvis_gpu_start(gs, gpu.maxBinding);
        for (let f = 0; f < c.frames; f++) {
          wasm.wmpvis_render_synth(cpu, f);
          wasm.wmpvis_render_synth(gs, f);
          const shown = r.run();
          if ((f + 1) % c.every && f + 1 !== c.frames) continue;
          if (!shown) return `${c.label}: frame ${f}: nothing shown`;
          const e = await errors();
          if (e) return `${c.label}: frame ${f}: ${e}`;
          const got = await r.read(shown);
          const fw = wasm.wmpvis_frame_width(cpu), fh = wasm.wmpvis_frame_height(cpu);
          if (fw !== shown.w || fh !== shown.h) return `${c.label}: frame ${f}: CPU ${fw}x${fh}, GPU ${shown.w}x${shown.h}`;
          const want = new Uint32Array(wasm.memory.buffer, wasm.wmpvis_pixels_ptr(cpu), fw * fh);
          let bad = 0, first = -1;
          for (let k = 0; k < got.length; k++) {
            if ((got[k] & 0xffffff) !== (want[k] & 0xffffff)) {
              if (!bad) first = k;
              bad++;
            }
          }
          if (bad) {
            const hex = (v) => (v & 0xffffff).toString(16).padStart(6, "0");
            return `${c.label}: frame ${f}: ${bad} pixels differ, the first at (${first % fw}, ${Math.floor(first / fw)}): CPU ${hex(want[first])}, GPU ${hex(got[first])}`;
          }
        }
      } finally {
        r.destroy();
        wasm.wmpvis_free(cpu);
        wasm.wmpvis_free(gs);
      }
    }
  } catch (e) {
    return `WebGPU: ${e.message}`;
  }
  return errors();
}

// The start-up check: presets that use every pass, small (as the desktop app's
// check::selftest).
export function selftestCases(kindIndex) {
  const c = (id, preset) => ({ label: `${id} preset ${preset}`, kind: kindIndex(id), preset, w: 200, h: 150, frames: 40, every: 8 });
  return [
    ...[0, 1, 7, 14].map((p) => c("battery", p)),
    ...[0, 1, 9].map((p) => c("ambience", p)),
    ...[1, 3, 4].map((p) => c("plenoptic", p)),
    c("alchemy", 0),
  ];
}

// Puts frames on the canvas with WebGPU: the module's CPU frame uploaded, or the
// GPU's own frame copied, then laid out by the presenting shader (XP's pick, or
// smooth), as present.js does with WebGL2.
export function gpuPresenter(canvas, gpu, wasm, h, layoutOf) {
  const { device } = gpu;
  const ctx = canvas.getContext("webgpu");
  const format = navigator.gpu.getPreferredCanvasFormat();
  ctx.configure({ device, format, alphaMode: "opaque", usage: GPUTextureUsage.RENDER_ATTACHMENT | GPUTextureUsage.COPY_SRC });
  const pipeline = device.createRenderPipeline({
    layout: "auto",
    vertex: { module: gpu.present, entryPoint: "vs" },
    fragment: { module: gpu.present, entryPoint: "fs", targets: [{ format }] },
    primitive: { topology: "triangle-list" },
  });
  const sampler = device.createSampler({ magFilter: "linear", minFilter: "linear" });
  const params = device.createBuffer({ size: 48, usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST });
  const run = runner(gpu, wasm, h);
  let tex = null, group = null, texSize = [0, 0];
  const texture = (w, hh) => {
    if (texSize[0] === w && texSize[1] === hh) return tex;
    tex?.destroy();
    tex = device.createTexture({
      size: [w, hh], format: "rgba8unorm", usage: GPUTextureUsage.TEXTURE_BINDING | GPUTextureUsage.COPY_DST,
    });
    group = device.createBindGroup({
      layout: pipeline.getBindGroupLayout(0),
      entries: [
        { binding: 0, resource: tex.createView() },
        { binding: 1, resource: { buffer: params } },
        { binding: 2, resource: sampler },
      ],
    });
    texSize = [w, hh];
    return tex;
  };
  return {
    kind: "webgpu",
    // Whether the last frame came from the GPU's passes.
    scripted: false,
    // A new frame has been rendered: its passes run, or the CPU's frame goes up.
    upload() {
      const shown = run.run();
      this.scripted = !!shown;
      if (shown) {
        if (!shown.w || !shown.h) return;
        const enc = device.createCommandEncoder();
        enc.copyBufferToTexture({ buffer: run.bufs.get(shown.res), bytesPerRow: shown.stride }, { texture: texture(shown.w, shown.h) }, [shown.w, shown.h]);
        device.queue.submit([enc.finish()]);
        return;
      }
      const w = wasm.wmpvis_frame_width(h), hh = wasm.wmpvis_frame_height(h);
      if (!w || !hh) return;
      const ptr = wasm.wmpvis_pixels_ptr(h);
      device.queue.writeTexture({ texture: texture(w, hh) }, wasm.memory.buffer, { offset: ptr, bytesPerRow: w * 4 }, [w, hh]);
    },
    draw(w, hh) {
      if (canvas.width !== w || canvas.height !== hh) {
        canvas.width = w;
        canvas.height = hh;
      }
      const l = layoutOf(w, hh);
      device.queue.writeBuffer(params, 0, new Uint32Array([l[4], l[5], l[6], l[7], l[0], l[1], l[2], l[3], l[8], l[9], l[10], 0]));
      const enc = device.createCommandEncoder();
      const pass = enc.beginRenderPass({
        colorAttachments: [{ view: ctx.getCurrentTexture().createView(), loadOp: "clear", storeOp: "store", clearValue: [0, 0, 0, 1] }],
      });
      if (tex && texSize[0] === l[8] && texSize[1] === l[9] && l[6] && l[7]) {
        pass.setPipeline(pipeline);
        pass.setBindGroup(0, group);
        pass.draw(3);
      }
      pass.end();
      device.queue.submit([enc.finish()]);
    },
    // The canvas's pixels (call right after draw), top row first, RGBA.
    async read() {
      const w = canvas.width, hh = canvas.height, stride = Math.ceil(w * 4 / 256) * 256;
      const staging = device.createBuffer({ size: stride * hh, usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ });
      const enc = device.createCommandEncoder();
      enc.copyTextureToBuffer({ texture: ctx.getCurrentTexture() }, { buffer: staging, bytesPerRow: stride }, [w, hh]);
      device.queue.submit([enc.finish()]);
      await staging.mapAsync(GPUMapMode.READ);
      const rows = new Uint8Array(staging.getMappedRange().slice(0));
      staging.destroy();
      const out = new Uint8Array(w * hh * 4), bgra = format === "bgra8unorm";
      for (let y = 0; y < hh; y++) {
        for (let x = 0; x < w; x++) {
          const s = y * stride + x * 4, d = (y * w + x) * 4;
          out[d] = rows[s + (bgra ? 2 : 0)];
          out[d + 1] = rows[s + 1];
          out[d + 2] = rows[s + (bgra ? 0 : 2)];
          out[d + 3] = 255;
        }
      }
      return out;
    },
  };
}
