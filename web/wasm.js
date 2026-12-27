// Loads the wasm module: the threaded build (pkg/wmpvis-mt.wasm, wasm32-wasip1-threads)
// where the page may share memory with workers (it is cross-origin isolated, see
// sw.js), so the CPU's work is spread over threads as in the desktop app
// (wmpvis_core::par); otherwise the single-threaded build (pkg/wmpvis.wasm).
//
// The threaded build is a WASI module: it imports a few WASI functions (below: no
// files, no environment; the clock, randomness, and stdout/stderr to the console)
// and `wasi.thread-spawn`, which starts a helper thread in a web worker (thread.js)
// on the same shared memory. Its helpers are started once and then wait for work.
// The page's main thread never waits for them (a wait there traps): it takes part
// in each job and spins until the helpers are done.
//
// URL parameter threads=N: spread work over N threads (default: the browser's
// hardwareConcurrency, up to 12); threads=1 loads the single-threaded build.

// The threaded build's memory: its initial size is fixed at link time (see
// .cargo/config.toml), the most it may grow to is 1 GiB.
const MT_PAGES = { initial: 512, maximum: 16384 };

export async function loadWasm(params) {
  const want = Number(params.get("threads") ?? 0) || Math.min(navigator.hardwareConcurrency || 1, 12);
  let why;
  if (want <= 1) why = "threads=1";
  else if (!globalThis.crossOriginIsolated) why = "the page is not cross-origin isolated";
  else {
    try {
      return await loadThreaded(want);
    } catch (e) {
      why = `the threaded build failed: ${e.message}`;
      console.warn("wmpvis: threaded build:", e);
    }
  }
  const { instance } = await WebAssembly.instantiateStreaming(fetch("pkg/wmpvis.wasm"));
  return { wasm: instance.exports, threads: 1, note: `one thread (${why})` };
}

async function loadThreaded(want) {
  const module = await WebAssembly.compileStreaming(fetch("pkg/wmpvis-mt.wasm"));
  const memory = new WebAssembly.Memory({ ...MT_PAGES, shared: true });
  let exports = null, nextTid = 1;
  const workers = [];
  // wasi.thread-spawn: a helper thread in a worker. Returns its id (> 0).
  const spawn = (arg) => {
    const tid = nextTid++;
    const worker = new Worker(new URL("thread.js", import.meta.url), { type: "module", name: `wmpvis helper ${tid}` });
    worker.onerror = (e) => console.error(`wmpvis helper ${tid}:`, e.message);
    worker.postMessage({ module, memory, tid, arg });
    workers.push(worker);
    return tid;
  };
  const instance = await WebAssembly.instantiate(module, wasiImports(memory, spawn));
  exports = instance.exports;
  exports._initialize();
  const helpers = exports.wmpvis_threads_start(want);
  return { wasm: exports, threads: helpers + 1, workers, note: `${helpers + 1} threads` };
}

// The WASI functions the threaded build imports, over `memory` (shared). Browser
// APIs that refuse shared memory get a copy.
export function wasiImports(memory, spawn) {
  const view = () => new DataView(memory.buffer);
  const bytes = (ptr, len) => new Uint8Array(memory.buffer, ptr, len);
  const decoder = new TextDecoder();
  const lines = { 1: "", 2: "" };
  const wasi = {
    random_get(ptr, len) {
      const r = new Uint8Array(len);
      for (let i = 0; i < len; i += 65536) crypto.getRandomValues(r.subarray(i, Math.min(len, i + 65536)));
      bytes(ptr, len).set(r);
      return 0;
    },
    environ_sizes_get(count, size) {
      view().setUint32(count, 0, true);
      view().setUint32(size, 0, true);
      return 0;
    },
    environ_get: () => 0,
    clock_time_get(id, _precision, out) {
      // 0: wall clock; otherwise monotonic. Nanoseconds.
      const ms = id === 0 ? Date.now() : performance.timeOrigin + performance.now();
      view().setBigUint64(out, BigInt(Math.round(ms * 1e6)), true);
      return 0;
    },
    fd_write(fd, iovs, count, written) {
      const v = view();
      let n = 0;
      for (let i = 0; i < count; i++) {
        const ptr = v.getUint32(iovs + i * 8, true), len = v.getUint32(iovs + i * 8 + 4, true);
        if (fd === 1 || fd === 2) lines[fd] += decoder.decode(bytes(ptr, len).slice());
        n += len;
      }
      for (const f of [1, 2]) {
        const parts = lines[f].split("\n");
        lines[f] = parts.pop();
        for (const line of parts) (f === 1 ? console.log : console.error)("wmpvis:", line);
      }
      v.setUint32(written, n, true);
      return 0;
    },
    proc_exit(code) {
      throw new Error(`wmpvis: exit(${code})`);
    },
    sched_yield: () => 0,
  };
  return { env: { memory }, wasi_snapshot_preview1: wasi, wasi: { "thread-spawn": spawn } };
}
