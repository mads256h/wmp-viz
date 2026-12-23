#!/usr/bin/env python3
"""Replays harness captures on a real Windows XP (a VirtualBox VM) and compares the frames.

    harness/xp_check.py [--vm NAME] [--user USER] [--password PW] [--max-frames N] CAPTURE...

Each CAPTURE is a directory the Wine harness wrote (harness/run.sh). Its meta.txt gives the
run's options and its levels.raw the exact input, so the run is repeated in the VM with the
real DLLs, C runtime, GDI and DirectDraw. The VM writes a hash per frame (--hash-frames), which
is compared with the same hash of the capture's frames.raw (and of the port, through it:
wmpvis-refdiff compares the port with these captures). Alchemy's zoom.raw is compared too.
Pictures stretched into the window (Battery at another render size) match too: under Wine the
harness does StretchBlt as XP's GDI does.
Results go to captures/xp/NAME/ (meta.txt, trace.txt, frames.hash, zoom.raw from the VM).

Needs: VBoxManage, Guest Additions in the VM, an account it can log on with (a blank password
needs HKLM\\SYSTEM\\CurrentControlSet\\Control\\Lsa\\limitblankpassworduse = 0), and
build/harness/harness.exe (make -C harness). Nothing is played: the harness feeds levels.
"""
import argparse
import os
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
GUEST_DIR = r"C:\wmpviz"
DLLS = {
    "alchemy": r"C:\Program Files\Windows Media Player\mpvis.dll",
    **{v: r"C:\WINDOWS\system32\wmp.dll" for v in ("bars", "spikes", "particle", "ambience", "plenoptic", "battery")},
}


def frame_hashes(path, frame_bytes, n):
    """The first `n` frames' hashes, as harness.exe --hash-frames writes them."""
    tool = os.path.join(ROOT, "build", "fnvframes")
    src = os.path.join(ROOT, "harness", "fnvframes.c")
    if not os.path.exists(tool) or os.path.getmtime(tool) < os.path.getmtime(src):
        subprocess.run(["cc", "-O2", "-o", tool, src], check=True)
    r = subprocess.run([tool, path, str(frame_bytes), str(n)], capture_output=True, text=True, check=True)
    return r.stdout.split()


def read_meta(path):
    meta, sets = {}, []
    for line in open(path, encoding="latin-1"):
        line = line.rstrip("\n")
        if line.startswith("set["):
            # set[0x20]=0x4 -> 0x00000000
            off, val = line[4:].split("]=", 1)
            sets.append(f"{off}={val.split()[0]}")
        elif "=" in line and not line.startswith(("hook ", "preset[")):
            k, v = line.split("=", 1)
            meta.setdefault(k, v)
    return meta, sets


def harness_args(meta, sets, frames):
    a = ["--vis", meta["vis"], "--dll", DLLS[meta["vis"]], "--frames", str(frames),
         "--size", f"{meta['width']}x{meta['height']}", "--fps", meta["fps"], "--seed", meta["seed"],
         "--channels", meta.get("channels", "2"), "--bmp-every", "0", "--hash-frames",
         "--levels", GUEST_DIR + r"\levels.raw", "--out", GUEST_DIR + r"\out"]
    if meta.get("preset", "-1") != "-1":
        a += ["--preset", meta["preset"]]
    if "cpu" in meta:
        a += ["--cpu", meta["cpu"]]
    if "effects_keep_mask" in meta:
        m = int(meta["effects_keep_mask"], 16)
        a += ["--effects", ",".join(str(i) for i in range(32) if m >> i & 1)]
    for key, opt in (("paint", "--paint"), ("repeat_every", "--repeat-every"), ("states", "--states"),
                     ("switch", "--switch"), ("resolution", "--resolution")):
        if key in meta:
            a += [opt, meta[key]]
    if sets:
        a += ["--set", ",".join(sets)]
    return a


class Guest:
    def __init__(self, vm, user, password):
        self.base = ["VBoxManage", "guestcontrol", vm, "--username", user, "--password", password]

    def run(self, exe, args, timeout=3600):
        # (This VBoxManage passes the arguments after "--" as argv[1..].)
        return subprocess.run(self.base + ["run", "--exe", exe, "--", *args],
                              capture_output=True, text=True, timeout=timeout)

    def cmd(self, line):
        return self.run(r"C:\WINDOWS\system32\cmd.exe", ["/c", line], timeout=600)

    def put(self, src, dst):
        subprocess.run(self.base + ["copyto", src, dst], check=True, capture_output=True, timeout=600)

    def get(self, src, dst_dir):
        r = subprocess.run(self.base + ["copyfrom", src, dst_dir], capture_output=True, text=True, timeout=600)
        return r.returncode == 0


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--vm", default="Windows XP")
    ap.add_argument("--user", default="user")
    ap.add_argument("--password", default="")
    ap.add_argument("--max-frames", type=int, default=600)
    ap.add_argument("captures", nargs="+")
    o = ap.parse_args()

    g = Guest(o.vm, o.user, o.password)
    g.cmd(f"mkdir {GUEST_DIR} & mkdir {GUEST_DIR}\\out")
    g.put(os.path.join(ROOT, "build", "harness", "harness.exe"), GUEST_DIR + r"\harness.exe")
    # Battery's Randomization transitions only with 500 MB or more (see its notes); the
    # reference captures come from a host with plenty.
    print("(the VM's memory is in each captures/xp/*/meta.txt: mem_total_phys)")

    failed = 0
    for cap in o.captures:
        name = os.path.basename(os.path.normpath(cap))
        meta, sets = read_meta(os.path.join(cap, "meta.txt"))
        if meta.get("vis") not in DLLS or not os.path.exists(os.path.join(cap, "frames.raw")):
            print(f"{name}: skipped (not a frames capture)")
            continue
        w, h = int(meta["width"]), int(meta["height"])
        total = os.path.getsize(os.path.join(cap, "frames.raw")) // (w * h * 4)
        n = min(total, o.max_frames)
        # The input for those frames only.
        levels = os.path.join(ROOT, "captures", "xp", name, "levels.raw")
        os.makedirs(os.path.dirname(levels), exist_ok=True)
        with open(os.path.join(cap, "levels.raw"), "rb") as src, open(levels, "wb") as dst:
            dst.write(src.read(n * 4096))
        g.put(levels, GUEST_DIR + r"\levels.raw")
        g.cmd(f"del /q {GUEST_DIR}\\out\\*")
        r = g.run(GUEST_DIR + r"\harness.exe", harness_args(meta, sets, n))
        out = os.path.join(ROOT, "captures", "xp", name)
        for f in ("meta.txt", "trace.txt", "frames.hash", "zoom.raw"):
            g.get(GUEST_DIR + "\\out\\" + f, out + os.sep)
        os.remove(levels)
        try:
            xp = open(os.path.join(out, "frames.hash")).read().split()
        except FileNotFoundError:
            print(f"{name}: FAILED to run in the VM (exit {r.returncode})\n{r.stderr.strip()[-800:]}")
            failed += 1
            continue
        wine = frame_hashes(os.path.join(cap, "frames.raw"), w * h * 4, n)
        diff = [i for i, (a, b) in enumerate(zip(xp, wine)) if a != b]
        zoom_ok = True
        if meta["vis"] == "alchemy" and os.path.exists(os.path.join(cap, "zoom.raw")):
            zx = open(os.path.join(out, "zoom.raw"), "rb").read()
            zw = open(os.path.join(cap, "zoom.raw"), "rb").read()[: len(zx)]
            zoom_ok = zx == zw and len(zx) == n * 16
        ok = not diff and len(xp) == n and zoom_ok
        failed += not ok
        status = f"{n - len(diff)}/{n} frames identical" if len(xp) == n else f"only {len(xp)}/{n} frames"
        extra = "" if zoom_ok else ", zoom rect differs"
        first = f" (first difference at frame {diff[0]})" if diff else ""
        print(f"{name}: {status}{first}{extra}", flush=True)
    print(f"{len(o.captures) - failed}/{len(o.captures)} captures match real XP")
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
