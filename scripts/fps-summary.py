"""Sums up the frame rate of a play log: what a tester can paste into an issue.

    python -I scripts/fps-summary.py <play log> [--from SECONDS] [--to SECONDS] [--all]

The play log (`victory-nvidia-play-<date>-<time>-<number>.log`, under
`%USERPROFILE%\\AppData\\LocalLow\\victory-nv\\logs\\` from Play-3060.cmd) has a
frame-rate line from `victory_gpu::host` every few seconds: frames a second
over the time since the line before, the milliseconds a frame spends being
prepared by the CPU and on the GPU, draws a frame, pipelines still being made.

Lines are weighed by the time they cover (their timestamps), so the average is
frames over seconds. Loading and the first pipeline builds are left out unless
`--all`: a line counts once the frame has 100 draws or more and fewer than 10
pipelines are still being made. `--from` / `--to` cut by seconds since the
first line. Only the standard library is used.
"""

import argparse
import datetime
import re
import sys

LINE = re.compile(
    r"^(?P<at>\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d+)?)Z\s+INFO victory_gpu::host: "
    r"(?P<fps>[\d.]+) fps, (?P<ms>[\d.]+) ms/frame(?: ab=(?P<ab>[AB])(?P<flip>\*)?)? "
    r"\((?P<cpu>[\d.]+) preparing.*?; (?P<gpu>[\d.]+) on the GPU; (?P<back>[\d.]+) copying back"
    r".*?\), (?P<draws>\d+) draws/frame"
    r"(?:.*?\((?P<making>\d+) being made\))?"
)
EMULATED = re.compile(r"^(?P<at>\S+)Z\s+INFO victory_loader::console_insn: .*emulated=(?P<n>\d+)")
LACKS = re.compile(r"console CPU instruction this CPU lacks: emulated \(logged once\) instruction=(?P<what>\w+)")
SWITCHES = re.compile(r"^# console=(?P<console>\S+) build=(?P<build>\S+) switches: (?P<rest>.*)$")


def stamp(text):
    # Python before 3.11 takes at most six digits of a second.
    head, _, frac = text.partition(".")
    return datetime.datetime.fromisoformat(head + ("." + frac[:6] if frac else ""))


def read(path):
    lines, emulated, lacks, header = [], [], [], None
    with open(path, encoding="utf-8", errors="replace") as f:
        for text in f:
            if header is None and text.startswith("# console="):
                header = SWITCHES.match(text.strip())
            m = LINE.match(text)
            if m:
                lines.append(
                    {
                        "at": stamp(m["at"]),
                        "fps": float(m["fps"]),
                        "cpu": float(m["cpu"]),
                        "gpu": float(m["gpu"]),
                        "back": float(m["back"]),
                        "ab": m["ab"],
                        "flip": bool(m["flip"]),
                        "draws": int(m["draws"]),
                        "making": int(m["making"] or 0),
                    }
                )
                continue
            m = EMULATED.match(text)
            if m:
                emulated.append((stamp(m["at"]), int(m["n"])))
                continue
            m = LACKS.search(text)
            if m and m["what"] not in lacks:
                lacks.append(m["what"])
    return lines, emulated, lacks, header


def quantile(sorted_values, q):
    """The value below which a share `q` of the weight lies; `sorted_values` (value, weight)."""
    total = sum(w for _, w in sorted_values)
    seen = 0.0
    for v, w in sorted_values:
        seen += w
        if seen >= q * total:
            return v
    return sorted_values[-1][0] if sorted_values else 0.0


def menu_args(header):
    if not header:
        return None
    m = re.search(r"VICTORY_MENU_ARGS=(.*?) VICTORY_MENU_", header["rest"])
    return m[1] if m else None


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("log")
    p.add_argument("--from", dest="start", type=float, default=None, help="seconds since the first line")
    p.add_argument("--to", dest="end", type=float, default=None, help="seconds since the first line")
    p.add_argument("--all", action="store_true", help="loading and pipeline builds too")
    a = p.parse_args()

    lines, emulated, lacks, header = read(a.log)
    if len(lines) < 2:
        sys.exit("no frame-rate lines (victory_gpu::host ... fps) in " + a.log)
    t0 = lines[0]["at"]
    # Each line covers the time since the one before.
    spans = []
    for before, line in zip(lines, lines[1:]):
        dt = (line["at"] - before["at"]).total_seconds()
        since = (line["at"] - t0).total_seconds()
        if dt <= 0 or dt > 60:
            continue
        if a.start is not None and since < a.start:
            continue
        if a.end is not None and since > a.end:
            continue
        if not a.all and (line["draws"] < 100 or line["making"] >= 10):
            continue
        spans.append((since, dt, line))
    if not spans:
        sys.exit("no lines in game (100 draws a frame or more, pipelines made): try --all")

    seconds = sum(dt for _, dt, _ in spans)
    frames = sum(dt * l["fps"] for _, dt, l in spans)
    by_fps = sorted((l["fps"], dt) for _, dt, l in spans)
    below = lambda limit: sum(dt for _, dt, l in spans if l["fps"] < limit) / seconds * 100
    cpu = sum(dt * l["cpu"] for _, dt, l in spans) / seconds
    gpu = sum(dt * l["gpu"] for _, dt, l in spans) / seconds
    back = sum(dt * l["back"] for _, dt, l in spans) / seconds
    ms = 1000 / (frames / seconds)

    print(f"log: {a.log}")
    if header:
        print(f"console: {header['console']}, build: {header['build']}")
        args = menu_args(header)
        if args:
            print(f"launched with: {args}")
    print(f"in game: {seconds:.0f} s of {(lines[-1]['at'] - t0).total_seconds():.0f} s"
          f" (from {spans[0][0]:.0f} s to {spans[-1][0]:.0f} s), {len(spans)} lines")
    print(f"average: {frames / seconds:.1f} fps ({ms:.1f} ms a frame)")
    print(f"median: {quantile(by_fps, 0.5):.1f} fps; low 5 %: {quantile(by_fps, 0.05):.1f}; "
          f"low 1 %: {quantile(by_fps, 0.01):.1f}; lowest line: {by_fps[0][0]:.1f}; highest: {by_fps[-1][0]:.1f}")
    print(f"time below 30 fps: {below(30):.0f} %, below 25: {below(25):.0f} %, below 20: {below(20):.0f} %")
    print(f"a frame: {cpu:.1f} ms preparing on the CPU, {gpu:.1f} ms on the GPU, "
          f"{back:.1f} ms copying back to the CPU (averages)")
    if gpu >= 0.85 * ms:
        print("  -> the GPU is the limit: settings that lighten the picture help, CPU ones do not")
    elif cpu >= 0.85 * ms:
        print("  -> preparing on the CPU is the limit")
    # VICTORY_AB_LINES=<n>: both sides of the experiment, the first line after a flip left out.
    sides = {}
    for _, dt, l in spans:
        if l["ab"] and not l["flip"]:
            t, f = sides.get(l["ab"], (0.0, 0.0))
            sides[l["ab"]] = (t + dt, f + dt * l["fps"])
    if len(sides) == 2:
        (ta, fa), (tb, fb) = sides["A"], sides["B"]
        a_fps, b_fps = fa / ta, fb / tb
        print(f"A/B (VICTORY_AB_LINES): A {a_fps:.2f} fps over {ta:.0f} s, B {b_fps:.2f} fps over {tb:.0f} s, "
              f"B is {(b_fps / a_fps - 1) * 100:+.1f} %")
    if lacks:
        print("console CPU instructions this CPU lacks (emulated): " + ", ".join(lacks))
    if len(emulated) >= 2:
        (ta, na), (tb, nb) = emulated[0], emulated[-1]
        dt = (tb - ta).total_seconds()
        if dt > 0:
            print(f"  about {(nb - na) / dt:.0f} emulated a second (each an exception)")


if __name__ == "__main__":
    main()
