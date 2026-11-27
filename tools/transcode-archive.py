#!/usr/bin/env python3
"""
transcode-archive: quality-preserving 8-bit H.264 re-encode for whatsOn media.

Converts always-transcode source media -- 10-bit H.264 (Hi10P), 10-bit
HEVC, AV1 -- into copy-capable 8-bit H.264 so whatsOn streams them by copy
instead of transcoding on every playback (no consumer GPU decodes Hi10P,
and browsers can't play HEVC/AV1/10-bit in fMP4). The original is preserved
by MOVING it to a same-mount holding archive, never deleted.

Quality contract (whatsOn #129):
  - NO denoise / softening / detail-flattening filters. Ever.
  - libx264, high-quality CRF (default 17), slow preset.
  - -tune is grain-preserving by default (none; 'film' optional). NEVER
    'animation' unless explicitly opted in for a confirmed-flat source --
    its deblocking eats the grain most anime deliberately preserves.
  - 10->8 bit via zscale error-diffusion dithering (bare truncation bands).
  - Every non-video stream copied untouched: all audio tracks, soft
    subtitles, chapters, and attachments (ASS fonts).

Safety:
  - Crash-safe ordering: encode a temp -> verify -> finalize the new file
    -> only THEN move the original to the archive. There is always at
    least one valid, complete file where the source was.
  - Idempotent / resumable: a source already archived is skipped; an
    interrupted run is completed or cleanly redone (see _plan()).
  - Originals are MOVED (atomic same-filesystem rename), never removed.
  - Verification gates every finalize: duration must match the source,
    the output must be 8-bit H.264, and a sample must decode clean.

Playlists: whatsOn resolves playlist (.m3u/.mpcpl) entries by basename, so
the re-encode's new (suffixed) name would orphan any entry pointing at it.
The tool rewrites those entries across the configured playlist roots
(video only -- never the music tree), logging each change.

Typical run (low priority, so it coexists with live whatsOn streaming):
  nice -n 19 ionice -c3 ./transcode-archive.py --from-csv results.csv --run

Start with a dry run (the default) and a small --limit to inspect the plan.
"""

import argparse
import csv
import os
import re
import shutil
import subprocess
import sys
import threading
from concurrent.futures import ThreadPoolExecutor, as_completed
from pathlib import Path

TEN_BIT = ("10le", "10be", "p010", "yuv420p10", "yuv422p10", "yuv444p10")
PLAYLIST_EXTS = (".m3u", ".m3u8", ".mpcpl")
_patch_lock = threading.Lock()
_log_lock = threading.Lock()


def log(msg, logfile=None):
    line = msg.rstrip("\n")
    with _log_lock:
        print(line, flush=True)
        if logfile:
            with open(logfile, "a") as f:
                f.write(line + "\n")


# ── probing ──────────────────────────────────────────────────────────────

def ffprobe(path, entries, stream="v:0"):
    """Return the requested stream entries as a list of strings (or [])."""
    try:
        r = subprocess.run(
            ["ffprobe", "-v", "error", "-select_streams", stream,
             "-show_entries", entries,
             "-of", "default=noprint_wrappers=1:nokey=1", str(path)],
            capture_output=True, text=True, timeout=60)
        return [ln.strip() for ln in r.stdout.splitlines() if ln.strip()]
    except Exception:
        return []


def video_pix_fmt(path):
    out = ffprobe(path, "stream=pix_fmt")
    return out[0] if out else ""


def video_codec(path):
    out = ffprobe(path, "stream=codec_name")
    return out[0] if out else ""


def is_hdr(path):
    # HDR (HDR10 PQ / HLG, BT.2020) needs tone-mapping to SDR, not a plain
    # bit-depth dither -- detect it so those files are skipped by default.
    out = ffprobe(path, "stream=color_transfer,color_primaries")
    t = " ".join(out).lower()
    return "smpte2084" in t or "arib-std-b67" in t or "bt2020" in t


def duration_s(path):
    # format=duration needs no -select_streams.
    try:
        r = subprocess.run(
            ["ffprobe", "-v", "error", "-show_entries", "format=duration",
             "-of", "default=noprint_wrappers=1:nokey=1", str(path)],
            capture_output=True, text=True, timeout=60)
        return float(r.stdout.strip() or 0.0)
    except Exception:
        return 0.0


def is_ten_bit(pix):
    return any(t in pix for t in TEN_BIT)


def is_candidate(codec, pix, include):
    """include: 'tenbit' (default), 'hevc-av1', 'nonh264'."""
    if include == "tenbit":
        return is_ten_bit(pix)
    if include == "hevc-av1":
        return codec in ("hevc", "av1") or is_ten_bit(pix)
    if include == "nonh264":
        return codec != "h264" or is_ten_bit(pix)
    return is_ten_bit(pix)


# ── paths ────────────────────────────────────────────────────────────────

def mount_root(path, mounts):
    p = str(Path(path).resolve())
    for m in mounts:
        m = m.rstrip("/")
        if p == m or p.startswith(m + "/"):
            return m
    return None


def archive_dest(src, mounts, archive_dirname):
    """<mount>/<archive_dirname>/<relative-path-under-mount>/<file>."""
    m = mount_root(src, mounts)
    if not m:
        return None
    rel = os.path.relpath(str(Path(src).resolve()), m)
    return Path(m) / archive_dirname / rel


def build_suffix(crf, tune):
    # Encode crf -- and tune, when set -- into the name so the recipe
    # applied to each file is auditable from the filename alone (e.g. grep
    # '-film' to find every grain-tuned encode). ASCII / no brackets, so
    # playlist resolution and the auto-patch stay clean.
    s = f".h264-8b-crf{crf}"
    if tune:
        s += f"-{tune}"
    return s


def final_path(src, suffix):
    p = Path(src)
    return p.with_name(p.stem + suffix + p.suffix)


def temp_path(src):
    p = Path(src)
    return p.with_name(p.stem + ".reenc-tmp" + p.suffix)


# ── encode / verify ──────────────────────────────────────────────────────

def encode(src, dst, crf, preset, tune, logfile):
    vf = "zscale=dither=error_diffusion,format=yuv420p"
    args = ["ffmpeg", "-nostdin", "-hide_banner", "-loglevel", "error", "-y",
            "-i", str(src),
            "-map", "0", "-c", "copy",
            "-c:v", "libx264", "-preset", preset, "-crf", str(crf),
            "-vf", vf, "-pix_fmt", "yuv420p",
            "-map_metadata", "0", "-map_chapters", "0"]
    if tune:
        args += ["-tune", tune]
    args += [str(dst)]
    r = subprocess.run(args, capture_output=True, text=True)
    if r.returncode != 0:
        log(f"    encode error: {r.stderr.strip()[:300]}", logfile)
        return False
    return True


def verify(src, out, level, dur_tol, logfile):
    """level: 'none' | 'quick' | 'full'. Returns (ok, reason)."""
    if level == "none":
        return True, "verify skipped"
    # Format gate: must be h264 8-bit.
    if video_codec(out) != "h264":
        return False, "output not h264"
    if is_ten_bit(video_pix_fmt(out)):
        return False, "output still 10-bit"
    # Duration gate: catches truncation.
    ds, do = duration_s(src), duration_s(out)
    if ds > 0 and abs(ds - do) > dur_tol:
        return False, f"duration mismatch src={ds:.1f} out={do:.1f}"
    # Decode integrity.
    if level == "full":
        r = subprocess.run(
            ["ffmpeg", "-nostdin", "-v", "error", "-xerror", "-i", str(out),
             "-f", "null", "-"], capture_output=True, text=True)
        if r.returncode != 0 or r.stderr.strip():
            return False, f"decode errors: {r.stderr.strip()[:200]}"
    else:  # quick: decode a 30 s mid-file sample
        mid = max(0.0, do / 2 - 15)
        r = subprocess.run(
            ["ffmpeg", "-nostdin", "-v", "error", "-xerror",
             "-ss", str(mid), "-t", "30", "-i", str(out), "-f", "null", "-"],
            capture_output=True, text=True)
        if r.returncode != 0 or r.stderr.strip():
            return False, f"sample decode errors: {r.stderr.strip()[:200]}"
    return True, "ok"


# ── playlists ────────────────────────────────────────────────────────────

def find_playlists(roots):
    out = []
    for root in roots:
        for dirpath, _, files in os.walk(root):
            for fn in files:
                if fn.lower().endswith(PLAYLIST_EXTS):
                    out.append(os.path.join(dirpath, fn))
    return out


def patch_playlists(old_base, new_base, playlists, dry, logfile):
    """Rewrite entries naming old_base to new_base. Basename-only match, so
    a Windows/Unix path or a file:// URL entry is patched in place."""
    patched = 0
    for pl in playlists:
        try:
            txt = open(pl, encoding="utf-8", errors="ignore").read()
        except Exception:
            continue
        if old_base not in txt:
            continue
        new_txt = txt.replace(old_base, new_base)
        if new_txt == txt:
            continue
        n = txt.count(old_base)
        log(f"    playlist {'(dry) ' if dry else ''}patch: {os.path.basename(pl)} ({n}x)", logfile)
        if not dry:
            with _patch_lock:
                # Re-read under lock in case another worker touched it.
                cur = open(pl, encoding="utf-8", errors="ignore").read()
                open(pl, "w", encoding="utf-8").write(cur.replace(old_base, new_base))
        patched += n
    return patched


# ── per-file state machine ───────────────────────────────────────────────

def _plan(src, fin, arch):
    """Decide what to do from the (src, final, archive) existence triple.
    Invariant: the original is moved to the archive ONLY after a verified
    final exists, so at least one complete file always sits at the source."""
    s, f, a = src.exists(), fin.exists(), arch.exists()
    if a and f:
        return "done"                 # fully processed
    if a and not f:
        return "reencode-from-archive"  # finalize was interrupted; archive is the source
    if not a and f and s:
        return "archive-only"         # crash between finalize and move; just move original
    if not a and f and not s:
        return "orphan-final"         # final exists, original neither here nor archived
    if not a and not f and s:
        return "fresh"                # normal case
    return "skip-unknown"


def process_one(src, cfg):
    src = Path(src)
    logfile = cfg["logfile"]
    arch = archive_dest(src, cfg["mounts"], cfg["archive"])
    if arch is None:
        log(f"SKIP (not under a known mount): {src}", logfile)
        return ("skip", str(src))
    probe_target = src if src.exists() else (arch if arch.exists() else None)
    if probe_target is None:
        return ("missing", str(src))
    # HDR needs tone-mapping (BT.2020 PQ/HLG -> BT.709 SDR); a plain 10->8
    # dither wrecks its colors, and the UHD remuxes that carry it are pristine
    # besides. Skip by default -- kept as-is; whatsOn live-transcodes it.
    if not cfg["allow_hdr"] and is_hdr(probe_target):
        log(f"SKIP HDR (out of the SDR dither scope; kept as-is): {src.name}", logfile)
        return ("skip-hdr", str(src))
    fin = final_path(src, cfg["suffix"])
    tmp = temp_path(src)

    # keep-original: encode a sibling for a side-by-side quality check; leave
    # the original in place and touch no playlists. A later normal run
    # completes the archive move (the 'archive-only' plan state).
    if cfg["keep_original"]:
        if fin.exists():
            return ("done-kept", str(src))
        if cfg["dry"]:
            log(f"DRY keep-original: {src.name} -> {fin.name} (original retained)", logfile)
            return ("dry", str(src))
        if tmp.exists():
            tmp.unlink()
        log(f"ENCODE keep-original: {src.name}", logfile)
        if not encode(src, tmp, cfg["crf"], cfg["preset"], cfg["tune"], logfile):
            if tmp.exists():
                tmp.unlink()
            return ("encode-fail", str(src))
        ok, reason = verify(src, tmp, cfg["verify"], cfg["dur_tol"], logfile)
        if not ok:
            log(f"    VERIFY FAIL ({reason})", logfile)
            if tmp.exists():
                tmp.unlink()
            return ("verify-fail", str(src))
        os.rename(tmp, fin)
        log(f"OK kept side-by-side: {src.name}  +  {fin.name}", logfile)
        return ("ok-kept", str(src))

    plan = _plan(src, fin, arch)

    if plan == "done":
        return ("done", str(src))
    if plan == "orphan-final":
        log(f"WARN orphan final (manual review): {fin}", logfile)
        return ("warn", str(src))
    if plan == "skip-unknown":
        log(f"WARN unexpected state, skipping: {src}", logfile)
        return ("warn", str(src))

    if cfg["dry"]:
        log(f"DRY {plan}: {src}", logfile)
        log(f"    -> encode:  {fin.name}", logfile)
        log(f"    -> archive: {arch}", logfile)
        if cfg["patch"]:
            patch_playlists(src.name, fin.name, cfg["playlists"], True, logfile)
        return ("dry", str(src))

    # archive-only: the new file is already finalized and verified; just
    # complete the interrupted move of the original.
    if plan == "archive-only":
        arch.parent.mkdir(parents=True, exist_ok=True)
        os.rename(src, arch)
        if cfg["patch"]:
            patch_playlists(src.name, fin.name, cfg["playlists"], False, logfile)
        log(f"OK (completed archive): {src.name}", logfile)
        return ("ok", str(src))

    encode_src = arch if plan == "reencode-from-archive" else src
    if tmp.exists():
        tmp.unlink()
    log(f"ENCODE {plan}: {src.name}", logfile)
    if not encode(encode_src, tmp, cfg["crf"], cfg["preset"], cfg["tune"], logfile):
        if tmp.exists():
            tmp.unlink()
        return ("encode-fail", str(src))

    ok, reason = verify(encode_src, tmp, cfg["verify"], cfg["dur_tol"], logfile)
    if not ok:
        log(f"    VERIFY FAIL ({reason}) -> discarding temp, original untouched", logfile)
        if tmp.exists():
            tmp.unlink()
        return ("verify-fail", str(src))

    # Finalize BEFORE archiving the original, so a crash never leaves zero
    # complete files at the source.
    os.rename(tmp, fin)
    if plan != "reencode-from-archive":
        arch.parent.mkdir(parents=True, exist_ok=True)
        os.rename(src, arch)
    if cfg["patch"]:
        patch_playlists(src.name, fin.name, cfg["playlists"], False, logfile)
    log(f"OK: {src.name} -> {fin.name}  (original -> {cfg['archive']}/)", logfile)
    return ("ok", str(src))


# ── candidate gathering ──────────────────────────────────────────────────

def from_csv(path, include):
    cands = []
    with open(path, newline="") as f:
        for row in csv.reader(f):
            if len(row) < 3:
                continue
            p, codec, pix = row[0], row[1], row[2]
            if is_candidate(codec, pix, include):
                cands.append(p)
    return cands


def from_scan(root, include):
    cands = []
    exts = (".mkv", ".mp4", ".m4v", ".mov", ".avi", ".webm", ".ts")
    for dirpath, _, files in os.walk(root):
        for fn in files:
            if not fn.lower().endswith(exts):
                continue
            p = os.path.join(dirpath, fn)
            codec, pix = video_codec(p), video_pix_fmt(p)
            if is_candidate(codec, pix, include):
                cands.append(p)
    return cands


def main():
    ap = argparse.ArgumentParser(
        description="Quality-preserving 8-bit H.264 re-encode + archive for whatsOn media.")
    src = ap.add_mutually_exclusive_group(required=True)
    src.add_argument("--from-csv", help="audit CSV (path,codec,pix_fmt) to pick candidates from")
    src.add_argument("--scan", help="directory to scan+probe for candidates (slower)")
    ap.add_argument("--include", choices=["tenbit", "hevc-av1", "nonh264"],
                    default="tenbit", help="what to convert (default: 10-bit only)")
    ap.add_argument("--crf", type=int, default=17)
    ap.add_argument("--preset", default="slow")
    ap.add_argument("--tune", default="",
                    help="x264 -tune; '' (default, grain-preserving) or 'film'. "
                         "'animation' flattens grain -- opt in only for confirmed-flat sources.")
    ap.add_argument("--suffix", default="", help="override the auto suffix")
    ap.add_argument("--mounts", default=os.environ.get("WHATSON_MOUNTS", "/media"),
                    help="comma-separated mount roots (archive lives under each); "
                         "default $WHATSON_MOUNTS, else /media")
    ap.add_argument("--archive-dirname", default="transcodes")
    ap.add_argument("--playlist-roots", default="",
                    help="comma-separated roots to patch playlists in "
                         "(default: <mount>/shows and <mount>/movies)")
    ap.add_argument("--no-playlist-patch", action="store_true")
    ap.add_argument("--keep-original", action="store_true",
                    help="encode a sibling for side-by-side comparison; do NOT "
                         "move the original or patch playlists (quality checks)")
    ap.add_argument("--allow-hdr", action="store_true",
                    help="do not skip HDR sources (the plain dither wrecks HDR "
                         "colors without tone-mapping -- for testing only)")
    ap.add_argument("--verify", choices=["none", "quick", "full"], default="quick")
    ap.add_argument("--dur-tol", type=float, default=2.0, help="duration tolerance (s)")
    ap.add_argument("--jobs", type=int, default=1, help="concurrent encodes (mind the live server)")
    ap.add_argument("--limit", type=int, default=0, help="process at most N (0 = all)")
    ap.add_argument("--run", action="store_true", help="actually do it (default is a dry run)")
    ap.add_argument("--log", default="", help="append a log to this file")
    args = ap.parse_args()

    mounts = [m.strip() for m in args.mounts.split(",") if m.strip()]
    tune = args.tune.strip()
    if tune == "animation":
        log("WARNING: -tune animation flattens grain; most anime preserves it. "
            "Proceeding because you asked explicitly.", args.log or None)
    suffix = args.suffix or build_suffix(args.crf, tune)
    if args.playlist_roots:
        proots = [r.strip() for r in args.playlist_roots.split(",") if r.strip()]
    else:
        proots = [os.path.join(m, sub) for m in mounts for sub in ("shows", "movies")
                  if os.path.isdir(os.path.join(m, sub))]

    logfile = args.log or None
    log(f"transcode-archive: include={args.include} crf={args.crf} preset={args.preset} "
        f"tune={tune or '(none)'} suffix={suffix} verify={args.verify} "
        f"jobs={args.jobs} run={args.run}", logfile)

    log("gathering candidates...", logfile)
    cands = from_csv(args.from_csv, args.include) if args.from_csv \
        else from_scan(args.scan, args.include)
    cands = [c for c in cands if Path(c).exists()]  # skip already-moved/missing
    if args.limit:
        cands = cands[:args.limit]
    log(f"{len(cands)} candidate(s)", logfile)

    playlists = [] if args.no_playlist_patch else find_playlists(proots)
    if not args.no_playlist_patch:
        log(f"{len(playlists)} playlist file(s) in scope for patching", logfile)

    cfg = dict(mounts=mounts, archive=args.archive_dirname, suffix=suffix,
               crf=args.crf, preset=args.preset, tune=tune, verify=args.verify,
               dur_tol=args.dur_tol, patch=not args.no_playlist_patch,
               playlists=playlists, dry=not args.run, logfile=logfile,
               keep_original=args.keep_original, allow_hdr=args.allow_hdr)

    from collections import Counter
    tally = Counter()
    if args.jobs > 1 and args.run:
        with ThreadPoolExecutor(max_workers=args.jobs) as ex:
            futs = {ex.submit(process_one, c, cfg): c for c in cands}
            for fut in as_completed(futs):
                status, _ = fut.result()
                tally[status] += 1
    else:
        for c in cands:
            status, _ = process_one(c, cfg)
            tally[status] += 1

    log("── summary ──", logfile)
    for k, v in sorted(tally.items()):
        log(f"  {k}: {v}", logfile)
    if not args.run:
        log("(dry run -- pass --run to act)", logfile)


if __name__ == "__main__":
    main()
