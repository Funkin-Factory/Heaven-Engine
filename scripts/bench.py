#!/usr/bin/env python3
"""Compares frame pacing between builds of the game over the same stretch of the same songs (Linux).

Usage:
  scripts/bench.py -b old=PATH -b new=PATH [-r REPEATS] [-w FROM_MS..TO_MS] [--passes]
                   [--fps CAP] [--mods DIR] [-o OUT_DIR] SONG[:DIFFICULTY[:START_MS]]... [-- GAME_ARGS...]

Every round runs each song once per build, in reverse order every other round, so drift (heat, other
programs) falls on all of them alike. The game records its own frames (HEAVEN_FRAME_REPORT, see
src/utils/frame_report.rs) and closes itself; this script adds what the system knows about the process:
CPU time, page faults and bytes read over the whole run, peak resident memory, and GPU use and video
memory from nvidia-smi when it is there. Preferences and saves go to a temporary folder.

The window is song time, after START_MS when one is given. Close other programs, do not compile
meanwhile, and leave the game's window visible: a compositor can slow down a covered window.
"""
import argparse
import json
import os
import shutil
import statistics
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TICKS = os.sysconf("SC_CLK_TCK")
PREFERENCES = {
    "framerate": 145,
    "unlockedFramerate": True,
    "vsyncMode": "Off",
    "debugDisplay": "Advanced",
    "enabledDiscordRPC": False,
    "autoPause": False,
}


def proc_sample(pid):
    """CPU seconds, major faults, bytes read from disk, peak resident MiB; None once it exited."""
    try:
        stat = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
        io = dict(line.split(": ") for line in Path(f"/proc/{pid}/io").read_text().splitlines())
        status = Path(f"/proc/{pid}/status").read_text()
        peak = next(int(l.split()[1]) for l in status.splitlines() if l.startswith("VmHWM"))
    except (OSError, StopIteration, IndexError):
        return None
    return {
        "cpuSeconds": (int(stat[11]) + int(stat[12])) / TICKS,
        "majorFaults": int(stat[9]),
        "readBytes": int(io["read_bytes"]),
        "readCalls": int(io["syscr"]),
        "peakRssMiB": peak / 1024,
    }


def gpu_sample(pid):
    """(whole GPU use in %, video memory of the process in MiB)."""
    def query(*args):
        return subprocess.run(["nvidia-smi", *args], capture_output=True, text=True, timeout=5).stdout
    try:
        use = query("--query-gpu=utilization.gpu", "--format=csv,noheader,nounits").splitlines()
        table = query()
    except (OSError, subprocess.TimeoutExpired):
        return None
    memory = None
    for line in table.splitlines():
        fields = line.replace("|", " ").split()
        if str(pid) in fields and fields[-1].endswith("MiB"):
            memory = int(fields[-1][:-3])
    return (float(use[0]) if use else None, memory)


def run_once(binary, song, args, extra, out_file):
    song_id, difficulty, start_ms = (song.split(":") + ["hard", "0"])[:3] if song.count(":") < 2 \
        else song.split(":")
    if song.count(":") == 1:
        start_ms = "0"
    window_from, window_to = (float(v) + float(start_ms) for v in args.window.split(".."))
    userdata = Path(tempfile.mkdtemp(prefix="heaven-bench-"))
    prefs = dict(PREFERENCES)
    if args.fps:
        prefs.update(framerate=args.fps, unlockedFramerate=False)
    prefs.update(json.loads(args.prefs))
    (userdata / "preferences.json").write_text(json.dumps(prefs))
    (userdata / "sound.json").write_text(json.dumps({"volume": 0.0, "muted": True}))
    env = dict(
        os.environ,
        HEAVEN_USERDATA_DIR=str(userdata),
        HEAVEN_FRAME_REPORT=str(out_file),
        HEAVEN_FRAME_REPORT_WINDOW=f"{window_from}..{window_to}",
        HEAVEN_CRASH_DIALOG="0",
        HEAVEN_ASSETS_DIR=str(ROOT / "assets"),
        HEAVEN_MODS_DIR=str(args.mods.resolve()),
    )
    if args.passes:
        env["HEAVEN_FRAME_REPORT_PASSES"] = "1"
    # A capture that is never reached keeps the frame rate free while the window has no focus.
    command = [str(binary), f"--song:{song_id}", f"--difficulty:{difficulty}", "--botplay",
               "--skip-cutscenes", "--capture-ms:999999999", f"--capture-out:{userdata}",
               f"--start-ms:{start_ms}", *extra]
    out_file.unlink(missing_ok=True)
    log = open(out_file.with_suffix(".log"), "w")
    process = subprocess.Popen(command, cwd=ROOT, env=env, stdout=log, stderr=subprocess.STDOUT)
    gpu, first, last = [], None, None

    def watch_gpu():
        while process.poll() is None:
            sample = gpu_sample(process.pid)
            if sample and recording():
                gpu.append(sample)
            time.sleep(0.4)

    def recording():
        return first is not None

    watcher = threading.Thread(target=watch_gpu, daemon=True)
    watcher.start()
    deadline = time.time() + (window_to - float(start_ms)) / 1000 + 90
    while process.poll() is None:
        sample = proc_sample(process.pid)
        if sample:
            sample["at"] = time.time()
            last = sample
            if first is None and "[FrameReport] recording" in out_file.with_suffix(".log").read_text():
                first = sample
        if time.time() > deadline:
            process.terminate()
        time.sleep(0.1)
    log.close()
    watcher.join(timeout=2)
    shutil.rmtree(userdata, ignore_errors=True)
    if not out_file.exists():
        sys.exit(f"{binary} wrote no report for {song} (exit {process.returncode}); see {log.name}")
    report = json.loads(out_file.read_text())
    if first and last and last["at"] > first["at"]:
        report["system"] = {
            "cpuPercent": 100 * (last["cpuSeconds"] - first["cpuSeconds"]) / (last["at"] - first["at"]),
            "songReadBytes": last["readBytes"] - first["readBytes"],
            "songMajorFaults": last["majorFaults"] - first["majorFaults"],
            "loadReadBytes": first["readBytes"],
            "loadReadCalls": first["readCalls"],
            "peakRssMiB": last["peakRssMiB"],
        }
        uses = [g[0] for g in gpu if g[0] is not None]
        memory = [g[1] for g in gpu if g[1] is not None]
        report["system"]["gpuPercent"] = statistics.mean(uses) if uses else None
        report["system"]["vramMiB"] = max(memory) if memory else None
    out_file.write_text(json.dumps(report))
    return report


ROWS = [
    ("FPS mean", ("stats", "fpsMean"), 1), ("FPS median", ("stats", "fpsMedian"), 1),
    ("1% low", ("stats", "fpsLow1"), 1), ("0.1% low", ("stats", "fpsLow01"), 1),
    ("p50 ms", ("stats", "p50Ms"), 3), ("p95 ms", ("stats", "p95Ms"), 3),
    ("p99 ms", ("stats", "p99Ms"), 3), ("p99.9 ms", ("stats", "p999Ms"), 3),
    ("max ms", ("stats", "maxMs"), 2), (">16.67 ms", ("stats", "over1667Ms"), 0),
    ("CPU %", ("system", "cpuPercent"), 0), ("GPU % (all)", ("system", "gpuPercent"), 0),
    ("peak RSS MiB", ("system", "peakRssMiB"), 0), ("VRAM MiB", ("system", "vramMiB"), 0),
    ("entities", ("sceneMean", "entities"), 0), ("notes in window", ("sceneMean", "notesInWindow"), 0),
    ("active cameras", ("sceneMean", "activeCameras"), 1), ("load s", ("loadSeconds",), 2),
    ("load read calls", ("system", "loadReadCalls"), 0), ("score", ("score",), 0),
    ("notes hit", ("notesHit",), 0), ("misses", ("misses",), 0),
]


def value(report, path):
    for key in path:
        report = (report or {}).get(key)
    return report


def print_table(song, results):
    names = list(results)
    print(f"\n### {song}\n\n| | " + " | ".join(names) + " |\n|---|" + "---:|" * len(names))
    for label, path, digits in ROWS:
        cells, medians = [], []
        for name in names:
            values = [v for v in (value(r, path) for r in results[name]) if v is not None]
            if not values:
                cells.append("—")
                continue
            medians.append(statistics.median(values))
            spread = f" ({min(values):.{digits}f}–{max(values):.{digits}f})" if len(values) > 1 else ""
            cells.append(f"{medians[-1]:.{digits}f}{spread}")
        change = ""
        if len(medians) == 2 and medians[0]:
            change = f" {100 * (medians[1] / medians[0] - 1):+.1f} %"
        print(f"| {label} | " + " | ".join(cells) + change + " |")


def main():
    argv = sys.argv[1:]
    extra = argv[argv.index("--") + 1:] if "--" in argv else []
    argv = argv[:argv.index("--")] if "--" in argv else argv
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("-b", "--build", action="append", required=True, metavar="NAME=PATH")
    parser.add_argument("-r", "--repeats", type=int, default=1)
    parser.add_argument("-w", "--window", default="3000..13000")
    parser.add_argument("-o", "--out", type=Path, default=ROOT / "target/bench")
    parser.add_argument("--mods", type=Path, default=ROOT / "mods")
    parser.add_argument("--fps", type=int, help="frame-rate cap (default: none)")
    parser.add_argument("--prefs", default="{}", help="JSON object merged into the preferences")
    parser.add_argument("--passes", action="store_true", help="time every render pass (slower)")
    parser.add_argument("songs", nargs="+")
    args = parser.parse_args(argv)
    builds = dict(b.split("=", 1) for b in args.build)
    builds = {name: Path(path).resolve() for name, path in builds.items()}
    args.out.mkdir(parents=True, exist_ok=True)
    results = {song: {name: [] for name in builds} for song in args.songs}
    for repeat in range(args.repeats):
        order = list(builds) if repeat % 2 == 0 else list(builds)[::-1]
        for song in args.songs:
            for name in order:
                out_file = args.out / f"{song.replace(':', '_')}-{name}-{repeat}.json"
                report = run_once(builds[name], song, args, extra, out_file)
                results[song][name].append(report)
                print(f"{song} {name} #{repeat}: {report['stats']['fpsMean']:.1f} FPS, "
                      f"p99 {report['stats']['p99Ms']:.2f} ms", file=sys.stderr)
    for song in args.songs:
        print_table(song, results[song])


if __name__ == "__main__":
    main()
