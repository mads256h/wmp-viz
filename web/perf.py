#!/usr/bin/env python3
"""Times the web page in headless Chromium, with the CPU slowed down as on ordinary
machines (Chrome's CPU throttling, as in DevTools): render (wasm) and draw (canvas)
per frame, from the page's `window.wmpvisPerf`.

    web/build.sh
    python3 web/perf.py [--size 1920x1080] [--throttle 1,4,6] [--seconds 6] [--vis battery,...]
                        [--original] [--unlocked] [--markdown]
    python3 web/perf.py --check [--vis ...] [--gpu 0|2d]
    python3 web/perf.py --gpu-check [--frames 600]
    python3 web/perf.py --threads-check [--frames 90]

--check instead compares the canvas's pixels (the WebGPU presenter, web/gpu.js; with
--gpu 0 the WebGL2 one, with --gpu 2d the 2D canvas, web/present.js) with the module's CPU reference, for
every visualization in both modes at a few odd window sizes, and exits 1 if any
differ. Frames from enhanced passes run on the GPU have no CPU reference there:
--gpu-check compares those, every preset of the visualizations with GPU passes, the
page's GPU against its CPU, frame by frame on the synthetic signal.

WebGPU in headless Chromium is SwiftShader (a Vulkan on the CPU). It needs
--enable-unsafe-webgpu, a secure context (the page is on 127.0.0.1) and, for a WebGPU
canvas, the full Chromium in new headless mode with --enable-gpu: in the headless
shell (Playwright's default) a canvas's device is destroyed as soon as it is set up.
On a machine without a GPU or display (CI) Chromium's GPU process starts ANGLE on the
X display, fails, and the page falls back to software compositing, which destroys a
WebGPU canvas's device the same way ("A valid external Instance reference no longer
exists"). So ANGLE and the compositor are put on SwiftShader too
(--use-angle=swiftshader --enable-features=Vulkan --use-vulkan=swiftshader).
--vulkan gives Chromium the machine's GPU instead, through Vulkan (the loader must be
on the library path: run inside `nix develop`).

Needs Python Playwright with a Chromium (on NixOS: python3.withPackages (p: [p.playwright])
with PLAYWRIGHT_BROWSERS_PATH set to playwright-driver.browsers). The page is served from
web/ on a free local port; the audio is Chromium's fake microphone, and Chromium is muted:
nothing plays. Render scale is pinned to 100% so the sizes compare.
"""

import argparse
import functools
import http.server
import pathlib
import socketserver
import threading

from playwright.sync_api import sync_playwright

WEB = pathlib.Path(__file__).resolve().parent
KINDS = ["alchemy", "bars", "spikes", "particle", "plenoptic", "ambience", "battery"]


class Quiet(http.server.SimpleHTTPRequestHandler):
    def log_message(self, *args):
        pass


def where(perf):
    return "GPU" if perf.get("gpu") else "CPU"


# ANGLE and the compositor on SwiftShader, as WebGPU (see above); --vulkan replaces it.
VULKAN = ["--use-angle=swiftshader", "--enable-features=Vulkan", "--use-vulkan=swiftshader"]


def launch(p, *args):
    """Headless Chromium, muted, with WebGPU (see above)."""
    return p.chromium.launch(channel="chromium", args=["--mute-audio", "--enable-unsafe-webgpu", "--enable-gpu", *VULKAN, *args])


def serve():
    handler = functools.partial(Quiet, directory=str(WEB))
    httpd = socketserver.TCPServer(("127.0.0.1", 0), handler)
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    return httpd


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--size", default="1920x1080", help="window (viewport) size")
    ap.add_argument("--throttle", default="1,4,6", help="CPU slow-down factors")
    ap.add_argument("--seconds", type=float, default=6, help="per run; the last second is reported")
    ap.add_argument("--vis", default=",".join(KINDS))
    ap.add_argument("--original", action="store_true", help="original mode instead of enhanced")
    ap.add_argument("--markdown", action="store_true")
    ap.add_argument("--check", action="store_true", help="compare the canvas with the CPU reference")
    ap.add_argument("--gpu", default="1", help="0: no WebGPU (WebGL2 shows the frames); 2d: no WebGL either (a 2D canvas)")
    ap.add_argument("--gpu-check", action="store_true", help="compare the GPU's passes with the CPU's")
    ap.add_argument("--frames", type=int, default=300, help="for --gpu-check, per preset")
    ap.add_argument("--unlocked", action="store_true", help="enhanced mode at the display's rate (unlocked=1)")
    ap.add_argument("--vulkan", action="store_true", help="WebGPU on the machine's GPU (not SwiftShader)")
    ap.add_argument("--threads", default="", help="the page's threads=N (1: the single-threaded build; default: the page's)")
    ap.add_argument("--threads-check", action="store_true", help="compare the threaded build's frames with one thread's")
    a = ap.parse_args()
    if a.vulkan:
        VULKAN[:] = ["--enable-features=Vulkan", "--use-angle=vulkan"]
    if a.check:
        raise SystemExit(check(a.vis.split(","), a.gpu))
    if a.gpu_check:
        raise SystemExit(gpu_check(a.frames))
    if a.threads_check:
        raise SystemExit(threads_check(a.frames if a.frames != 300 else 90))
    w, h = (int(v) for v in a.size.split("x"))
    httpd = serve()
    port = httpd.server_address[1]
    rows = []
    with sync_playwright() as p:
        browser = launch(
            p,
            "--use-fake-device-for-media-stream",
            "--use-fake-ui-for-media-stream",
            "--autoplay-policy=no-user-gesture-required",
        )
        for vis in a.vis.split(","):
            for k in (float(t) for t in a.throttle.split(",")):
                page = browser.new_page(viewport={"width": w, "height": h})
                cdp = page.context.new_cdp_session(page)
                enhanced = "" if a.original else "&enhanced=1" + ("&unlocked=1" if a.unlocked else "")
                threads = f"&threads={a.threads}" if a.threads else ""
                page.goto(f"http://127.0.0.1:{port}/?vis={vis}{enhanced}&scale=1&source=mic&seed=7&gpu={a.gpu}{threads}")
                # After the WebGPU self-test (which turns the GPU's passes on).
                page.wait_for_function("window.wmpvisGpu", timeout=300000)
                cdp.send("Emulation.setCPUThrottlingRate", {"rate": k})
                page.wait_for_timeout(a.seconds * 1000)
                perf = page.evaluate("window.wmpvisPerf")
                page.close()
                rows.append((vis, k, perf))
        browser.close()
    httpd.shutdown()
    mode = "original" if a.original else "enhanced"
    if a.markdown:
        print("| visualization | CPU slow-down | frame | passes | threads | fps | render ms | draw ms | worst ms |")
        print("|---|---|---|---|---|---|---|---|---|")
    for vis, k, perf in rows:
        if perf is None:
            print(f"{vis}: no frame times (did the page start?)")
            continue
        f = perf
        if a.markdown:
            print(
                f"| {vis} ({mode}) | {k:g}× | {f['width']}×{f['height']} | {where(f)} | {f.get('threads', 1)} | {f['fps']} | "
                f"{f['renderMs']:.1f} | {f['drawMs']:.1f} | {f['worstMs']:.1f} |"
            )
        else:
            print(
                f"{vis:<10} {mode:<8} {k:g}× slower: {f['width']}x{f['height']} {where(f)} {f.get('threads', 1):2d} thr {f['fps']:3d} fps  "
                f"render {f['renderMs']:6.1f} ms  draw {f['drawMs']:5.1f} ms  worst {f['worstMs']:6.1f} ms"
            )


# Viewports in CSS pixels at device scale 1 (the stage is at least 520 wide, and 32 px
# shorter at these widths, 60 for Battery's extra control): odd sizes, letterboxing on
# either side, and stages 287-289 high for the one-pixel stretches of 384x288 frames.
CHECK_SIZES = [(1397, 1100), (1000, 319), (1000, 320), (1000, 321), (1000, 347), (1000, 348), (1000, 349), (1000, 350),
               (1920, 1080), (300, 600)]


# With --gpu 0, the page as in a browser without WebGPU (Firefox): none of its
# globals, so a script that touches one fails the check.
NO_WEBGPU = """
for (const k of Object.getOwnPropertyNames(globalThis)) if (/^GPU/.test(k)) delete globalThis[k];
Object.defineProperty(Navigator.prototype, "gpu", { get: () => undefined });
"""
# With --gpu 2d, WebGL refused as well (a browser set not to allow it): the page's
# last resort, a 2D canvas.
NO_WEBGL = """
const getContext = HTMLCanvasElement.prototype.getContext;
HTMLCanvasElement.prototype.getContext = function (kind, ...rest) {
  return /^(webgl|experimental-webgl)/.test(kind) ? null : getContext.call(this, kind, ...rest);
};
"""


def check(kinds, gpu):
    httpd = serve()
    port = httpd.server_address[1]
    failed = 0
    want = {"0": "webgl2", "2d": "2d"}.get(gpu, "webgpu")
    with sync_playwright() as p:
        browser = launch(p, "--use-fake-device-for-media-stream", "--use-fake-ui-for-media-stream")
        ctx = browser.new_context()
        if gpu in ("0", "2d"):
            ctx.add_init_script(NO_WEBGPU)
        if gpu == "2d":
            ctx.add_init_script(NO_WEBGL)
        for vis in kinds:
            for enhanced in ("", "&enhanced=1&scale=1", "&enhanced=1&scale=0.5"):
                for w, h in CHECK_SIZES:
                    page = ctx.new_page()
                    page.set_viewport_size({"width": w, "height": h})
                    errors = []
                    page.on("pageerror", lambda e: errors.append(str(e)))
                    page.goto(f"http://127.0.0.1:{port}/?vis={vis}{enhanced}&source=mic&seed=7&gpu={'0' if gpu == '2d' else gpu}&selftest=0")
                    page.wait_for_function("window.wmpvisPerf && window.wmpvisGpu", timeout=120000)
                    page.wait_for_timeout(500)
                    r = page.evaluate("window.wmpvisCheck()")
                    page.close()
                    mode = enhanced.replace("&", " ").strip() or "original"
                    if errors:
                        print(f"{vis} {mode} {w}x{h}: page errors: {errors}")
                        failed += 1
                        continue
                    if r.get("presenter") != want:
                        print(f"{vis} {mode} {w}x{h}: no {want} ({r})")
                        failed += 1
                        continue
                    if r.get("scripted"):
                        print(f"{vis:<10} {mode:<22} {w}x{h}: the GPU's passes (see --gpu-check)")
                        continue
                    # A smoothly scaled frame has no exact reference.
                    ok = r["smooth"] or r["bad"] == 0
                    failed += not ok
                    print(f"{vis:<10} {mode:<22} canvas {r['canvas'][0]}x{r['canvas'][1]} frame "
                          f"{r['frame'][0]}x{r['frame'][1]}: "
                          + ("smooth (not compared)" if r["smooth"] else "identical" if ok
                             else f"{r['bad']} pixels differ, first {r['first']}"))
        browser.close()
    httpd.shutdown()
    return 1 if failed else 0


def threads_check(frames):
    """Every preset of every visualization, enhanced, on the CPU: the single-threaded
    build's frames (threads=1) against the threaded build's with 3 threads and with
    the page's default, which must be identical."""
    httpd = serve()
    port = httpd.server_address[1]
    failed = 0
    with sync_playwright() as p:
        browser = launch(p)
        pages = {}
        for t in ["1", "3", ""]:
            page = browser.new_page(viewport={"width": 800, "height": 600})
            page.on("console", lambda m: m.type == "error" and "status of 404" not in m.text and print("page:", m.text))
            page.on("pageerror", lambda e: print("page error:", e))
            page.goto(f"http://127.0.0.1:{port}/?seed=7&gpu=0" + (f"&threads={t}" if t else ""))
            page.wait_for_function("window.wmpvisGpu", timeout=120000)
            pages[t] = page
        threads = {t: pg.evaluate("window.wmpvisGpu.threads") for t, pg in pages.items()}
        print("threads:", threads)
        if threads[""] < 2:
            print("the threaded build did not load")
            failed += 1
        # Odd sizes, and smooth motion (a step of a frame) once.
        for vis in KINDS:
            for preset in range(max(1, pages["1"].evaluate("v => window.wmpvisPresetCount(v)", vis))):
                for (w, h, step) in [(641, 361, 0), (203, 117, 0.25)]:
                    case = {"vis": vis, "preset": preset, "w": w, "h": h, "frames": frames, "every": 15, "step": step}
                    got = {t: pg.evaluate("c => window.wmpvisFrameHashes([c])[0]", case) for t, pg in pages.items()}
                    same = len(set(got.values())) == 1
                    failed += not same
                    if not same:
                        print(f"{vis:<10} preset {preset:2d} {w}x{h} step {step}: differ: {got}")
            print(f"{vis:<10} checked")
        browser.close()
    httpd.shutdown()
    print("identical" if not failed else f"{failed} cases differ")
    return 1 if failed else 0


# The visualizations whose enhanced passes run on the GPU.
GPU_KINDS = ["battery", "ambience", "plenoptic", "alchemy"]


def gpu_check(frames):
    httpd = serve()
    port = httpd.server_address[1]
    failed = 0
    with sync_playwright() as p:
        browser = launch(p)
        page = browser.new_page(viewport={"width": 800, "height": 600})
        page.on("console", lambda m: m.type in ("warning", "error") and print("page:", m.text))
        page.goto(f"http://127.0.0.1:{port}/?seed=7")
        page.wait_for_function("window.wmpvisGpu", timeout=120000)
        print("page:", page.evaluate("window.wmpvisGpu"))
        # Odd sizes; one wider than 256 (the blur's rows in workgroups).
        for (w, h) in [(321, 241), (97, 61)]:
            for vis in GPU_KINDS:
                for preset in range(max(1, page.evaluate("v => window.wmpvisPresetCount(v)", vis))):
                    case = {"vis": vis, "preset": preset, "w": w, "h": h, "frames": frames, "every": 25}
                    r = page.evaluate("c => window.wmpvisGpuCheck([c])", case)
                    failed += r is not None
                    print(f"{vis:<10} preset {preset:2d} {w}x{h}: {r or 'identical'}")
        browser.close()
    httpd.shutdown()
    return 1 if failed else 0


if __name__ == "__main__":
    main()
