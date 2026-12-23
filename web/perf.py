#!/usr/bin/env python3
"""Times the web page in headless Chromium, with the CPU slowed down as on ordinary
machines (Chrome's CPU throttling, as in DevTools): render (wasm) and draw (canvas)
per frame, from the page's `window.wmpvisPerf`.

    web/build.sh
    python3 web/perf.py [--size 1920x1080] [--throttle 1,4,6] [--seconds 6] [--vis battery,...]
                        [--original] [--markdown]
    python3 web/perf.py --check [--vis ...]

--check instead compares the canvas's pixels (the WebGL2 presenter, web/present.js)
with the module's CPU reference, for every visualization in both modes at a few odd
window sizes, and exits 1 if any differ.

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
    a = ap.parse_args()
    if a.check:
        raise SystemExit(check(a.vis.split(",")))
    w, h = (int(v) for v in a.size.split("x"))
    httpd = serve()
    port = httpd.server_address[1]
    rows = []
    with sync_playwright() as p:
        browser = p.chromium.launch(
            args=[
                "--mute-audio",
                "--use-fake-device-for-media-stream",
                "--use-fake-ui-for-media-stream",
                "--autoplay-policy=no-user-gesture-required",
            ]
        )
        for vis in a.vis.split(","):
            for k in (float(t) for t in a.throttle.split(",")):
                page = browser.new_page(viewport={"width": w, "height": h})
                cdp = page.context.new_cdp_session(page)
                enhanced = "" if a.original else "&enhanced=1"
                page.goto(f"http://127.0.0.1:{port}/?vis={vis}{enhanced}&scale=1&source=mic&seed=7")
                cdp.send("Emulation.setCPUThrottlingRate", {"rate": k})
                page.wait_for_timeout(a.seconds * 1000)
                perf = page.evaluate("window.wmpvisPerf")
                page.close()
                rows.append((vis, k, perf))
        browser.close()
    httpd.shutdown()
    mode = "original" if a.original else "enhanced"
    if a.markdown:
        print("| visualization | CPU slow-down | frame | fps | render ms | draw ms | worst ms |")
        print("|---|---|---|---|---|---|---|")
    for vis, k, perf in rows:
        if perf is None:
            print(f"{vis}: no frame times (did the page start?)")
            continue
        f = perf
        if a.markdown:
            print(
                f"| {vis} ({mode}) | {k:g}× | {f['width']}×{f['height']} | {f['fps']} | "
                f"{f['renderMs']:.1f} | {f['drawMs']:.1f} | {f['worstMs']:.1f} |"
            )
        else:
            print(
                f"{vis:<10} {mode:<8} {k:g}× slower: {f['width']}x{f['height']}  {f['fps']:3d} fps  "
                f"render {f['renderMs']:6.1f} ms  draw {f['drawMs']:5.1f} ms  worst {f['worstMs']:6.1f} ms"
            )


# Viewports in CSS pixels at device scale 1 (the stage is at least 520 wide, and 32 px
# shorter at these widths, 60 for Battery's extra control): odd sizes, letterboxing on
# either side, and stages 287-289 high for the one-pixel stretches of 384x288 frames.
CHECK_SIZES = [(1397, 1100), (1000, 319), (1000, 320), (1000, 321), (1000, 347), (1000, 348), (1000, 349), (1000, 350),
               (1920, 1080), (300, 600)]


def check(kinds):
    httpd = serve()
    port = httpd.server_address[1]
    failed = 0
    with sync_playwright() as p:
        browser = p.chromium.launch(args=["--mute-audio", "--use-fake-device-for-media-stream",
                                          "--use-fake-ui-for-media-stream"])
        for vis in kinds:
            for enhanced in ("", "&enhanced=1&scale=1", "&enhanced=1&scale=0.5"):
                for w, h in CHECK_SIZES:
                    page = browser.new_page(viewport={"width": w, "height": h})
                    page.goto(f"http://127.0.0.1:{port}/?vis={vis}{enhanced}&source=mic&seed=7")
                    page.wait_for_timeout(1500)
                    r = page.evaluate("window.wmpvisCheck()")
                    page.close()
                    mode = enhanced.replace("&", " ").strip() or "original"
                    if r.get("presenter") != "webgl2":
                        print(f"{vis} {mode} {w}x{h}: no WebGL2 ({r})")
                        failed += 1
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


if __name__ == "__main__":
    main()
