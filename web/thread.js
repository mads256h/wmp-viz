// A helper thread of the threaded build (wasm.js): the same module on the same
// shared memory, running the thread the main thread spawned (wasi_thread_start).
// It waits for work and never returns. If it traps, it says so in the shared memory
// first (wmpvis_thread_failed), so work waiting for it fails instead of hanging:
// the main thread spins and would never see this worker's error event.
import { wasiImports } from "./wasm.js";

onmessage = async ({ data: { module, memory, tid, arg } }) => {
  const instance = await WebAssembly.instantiate(module, wasiImports(memory, () => -1));
  try {
    instance.exports.wasi_thread_start(tid, arg);
  } catch (e) {
    instance.exports.wmpvis_thread_failed();
    throw e;
  }
};
