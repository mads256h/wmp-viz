// Puts the wasm module's frame on the canvas with WebGL2: the frame's own pixels go up
// as a texture once per rendered frame, and the shader lays them out at the canvas's
// size: XP's StretchBlt (COLORONCOLOR) pick for original frames, in integer arithmetic,
// so the pixels are exactly the module's CPU reference (wmpvis_shown_rgba; perf.py
// --check compares them); smooth scaling for enhanced frames rendered smaller. Without
// WebGL2, the 2D canvas gets the CPU's pixels.

const VERTEX = `#version 300 es
void main() {
  // One triangle over the whole canvas.
  vec2 p = vec2(float((gl_VertexID << 1) & 2), float(gl_VertexID & 2));
  gl_Position = vec4(p * 2.0 - 1.0, 0.0, 1.0);
}`;

// The same rule as wmpvis_core::present::source (and the native wgpu shader).
const FRAGMENT = `#version 300 es
precision highp float;
precision highp int;
uniform highp sampler2D frame;
uniform uvec4 crop;   // left, top, width, height in the frame
uniform uvec4 rect;   // x, y, width, height in the canvas
uniform uint canvasHeight;
uniform bool scaleSmoothly;
out vec4 color;

uint source(uint i, uint s, uint d) {
  uint diff = s > d ? s - d : d - s;
  if (diff == 1u) return min(i, s - 1u);
  return (2u * i + 1u) * s / (2u * d);
}

void main() {
  uint x = uint(gl_FragCoord.x);
  uint y = canvasHeight - 1u - uint(gl_FragCoord.y);
  if (x < rect.x || y < rect.y || x >= rect.x + rect.z || y >= rect.y + rect.w) {
    color = vec4(0.0, 0.0, 0.0, 1.0);
    return;
  }
  uint i = x - rect.x, j = y - rect.y;
  vec4 t;
  if (scaleSmoothly) {
    vec2 uv = (vec2(crop.xy) + (vec2(float(i), float(j)) + 0.5) * vec2(crop.zw) / vec2(rect.zw))
      / vec2(textureSize(frame, 0));
    t = textureLod(frame, uv, 0.0);
  } else {
    t = texelFetch(frame, ivec2(crop.x + source(i, crop.z, rect.z), crop.y + source(j, crop.w, rect.w)), 0);
  }
  // The texture holds the frame's bytes as they are: B G R X.
  color = vec4(t.b, t.g, t.r, 1.0);
}`;

// Where the frame goes in a w×hh canvas (wmpvis_layout): crop, rect, frame size, smooth.
export function layout(wasm, h, w, hh) {
  const ptr = wasm.wmpvis_layout(h, w, hh);
  return new Uint32Array(wasm.memory.buffer, ptr, 12);
}

export function createPresenter(canvas, wasm, h) {
  const gl = canvas.getContext("webgl2", { antialias: false, alpha: false, depth: false, premultipliedAlpha: false });
  return gl ? glPresenter(canvas, gl, wasm, h) : cpuPresenter(canvas, wasm, h);
}

function glPresenter(canvas, gl, wasm, h) {
  const shader = (type, src) => {
    const s = gl.createShader(type);
    gl.shaderSource(s, src);
    gl.compileShader(s);
    if (!gl.getShaderParameter(s, gl.COMPILE_STATUS)) throw new Error(gl.getShaderInfoLog(s));
    return s;
  };
  const prog = gl.createProgram();
  gl.attachShader(prog, shader(gl.VERTEX_SHADER, VERTEX));
  gl.attachShader(prog, shader(gl.FRAGMENT_SHADER, FRAGMENT));
  gl.linkProgram(prog);
  if (!gl.getProgramParameter(prog, gl.LINK_STATUS)) throw new Error(gl.getProgramInfoLog(prog));
  gl.useProgram(prog);
  const u = (n) => gl.getUniformLocation(prog, n);
  const uCrop = u("crop"), uRect = u("rect"), uHeight = u("canvasHeight"), uSmooth = u("scaleSmoothly");
  gl.uniform1i(u("frame"), 0);
  gl.bindVertexArray(gl.createVertexArray());
  const tex = gl.createTexture();
  gl.bindTexture(gl.TEXTURE_2D, tex);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
  gl.pixelStorei(gl.UNPACK_ALIGNMENT, 4);
  let texSize = [0, 0];

  return {
    kind: "webgl2",
    // A new frame has been rendered: upload it.
    upload() {
      const w = wasm.wmpvis_frame_width(h), hh = wasm.wmpvis_frame_height(h);
      const ptr = wasm.wmpvis_pixels_ptr(h);
      const bytes = new Uint8Array(wasm.memory.buffer, ptr, w * hh * 4);
      if (texSize[0] !== w || texSize[1] !== hh) {
        gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, w, hh, 0, gl.RGBA, gl.UNSIGNED_BYTE, bytes);
        texSize = [w, hh];
      } else {
        gl.texSubImage2D(gl.TEXTURE_2D, 0, 0, 0, w, hh, gl.RGBA, gl.UNSIGNED_BYTE, bytes);
      }
    },
    // Draws the uploaded frame on a `w`×`hh` canvas.
    draw(w, hh) {
      if (canvas.width !== w || canvas.height !== hh) {
        canvas.width = w;
        canvas.height = hh;
      }
      const l = layout(wasm, h, w, hh);
      gl.viewport(0, 0, w, hh);
      gl.uniform4ui(uCrop, l[0], l[1], l[2], l[3]);
      gl.uniform4ui(uRect, l[4], l[5], l[6], l[7]);
      gl.uniform1ui(uHeight, hh);
      gl.uniform1i(uSmooth, l[10]);
      gl.drawArrays(gl.TRIANGLES, 0, 3);
    },
    // The canvas's pixels (call right after draw), top row first, RGBA.
    read() {
      const w = canvas.width, hh = canvas.height;
      const px = new Uint8Array(w * hh * 4);
      gl.readPixels(0, 0, w, hh, gl.RGBA, gl.UNSIGNED_BYTE, px);
      const out = new Uint8Array(px.length), row = w * 4;
      for (let y = 0; y < hh; y++) out.set(px.subarray((hh - 1 - y) * row, (hh - y) * row), y * row);
      return out;
    },
  };
}

function cpuPresenter(canvas, wasm, h) {
  const ctx = canvas.getContext("2d");
  return {
    kind: "2d",
    upload() {},
    draw(w, hh) {
      // Enhanced frames as they are (the browser scales them smoothly); original ones
      // laid out at the canvas's size.
      const smooth = layout(wasm, h, w, hh)[10];
      let ptr;
      if (smooth) {
        [w, hh] = [wasm.wmpvis_frame_width(h), wasm.wmpvis_frame_height(h)];
        ptr = wasm.wmpvis_frame_rgba(h);
      } else {
        ptr = wasm.wmpvis_shown_rgba(h, w, hh);
      }
      if (canvas.width !== w || canvas.height !== hh) {
        canvas.width = w;
        canvas.height = hh;
      }
      canvas.classList.toggle("smooth", !!smooth);
      const px = new Uint8ClampedArray(wasm.memory.buffer, ptr, w * hh * 4);
      // ImageData refuses the threaded build's shared memory: a copy there.
      ctx.putImageData(new ImageData(px.buffer instanceof ArrayBuffer ? px : px.slice(), w, hh), 0, 0);
    },
    // The canvas's pixels (call right after draw), top row first, RGBA.
    read() {
      return new Uint8Array(ctx.getImageData(0, 0, canvas.width, canvas.height).data.buffer);
    },
  };
}
