// AudioWorklet: hands the raw samples to the page, interleaved stereo, in blocks of
// 256 sample frames (under 6 ms, so unlocked frame rates get fresh levels). The page
// feeds them to WMP9's own analysis (the Spectrum Analyzer DMO, ported to the wasm
// module); the browser's analysers are not used.
const BLOCK = 256;

class Capture extends AudioWorkletProcessor {
  constructor() {
    super();
    this.buf = new Float32Array(2 * BLOCK);
    this.n = 0;
  }

  process(inputs) {
    // No input (nothing connected, or the source has stopped): nothing to send, so
    // the page sees that no audio is arriving.
    const input = inputs[0];
    if (input && input.length) {
      const l = input[0], r = input[1] ?? input[0];
      for (let i = 0; i < l.length; i++) {
        this.buf[this.n++] = l[i];
        this.buf[this.n++] = r[i];
        if (this.n === this.buf.length) {
          this.port.postMessage(this.buf, [this.buf.buffer]);
          this.buf = new Float32Array(2 * BLOCK);
          this.n = 0;
        }
      }
    }
    return true;
  }
}

registerProcessor("wmpvis-capture", Capture);
