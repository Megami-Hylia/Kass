"""Build the release files in dist/: Kass-Windows-x64.zip (ready to run, tools included), Kass-Android.apk, SHA256SUMS.txt.

Usage: python scripts/package.py [--ffmpeg DIR] [--node EXE] [--ytdlp EXE]
Defaults: FFmpeg from PATH, Node and yt-dlp from .local/tools (the ones Kass itself uses).
"""
import argparse, hashlib, shutil, subprocess, sys, zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DIST = ROOT / "dist"

args = argparse.ArgumentParser()
args.add_argument("--ffmpeg", type=Path, default=Path(shutil.which("ffmpeg") or ".").parent)
args.add_argument("--node", type=Path, default=ROOT / ".local/tools/node/node.exe")
args.add_argument("--ytdlp", type=Path, default=ROOT / ".local/tools/yt-dlp.exe")
args.add_argument("--skip-build", action="store_true")
a = args.parse_args()

tools = {"yt-dlp.exe": a.ytdlp, "node.exe": a.node, "ffmpeg.exe": a.ffmpeg / "ffmpeg.exe", "ffprobe.exe": a.ffmpeg / "ffprobe.exe"}
for name, path in tools.items():
    if not path.is_file():
        sys.exit(f"Manca {name}: {path}")

if not a.skip_build:
    subprocess.run(["cargo", "build", "--release"], cwd=ROOT / "rust", check=True)
exe = ROOT / "rust/target/release/Kass.exe"

DIST.mkdir(exist_ok=True)
out = DIST / "Kass-Windows-x64.zip"
files = [(exe, "Kass.exe"), (ROOT / "Kass.ico", "Kass.ico"), (ROOT / "README.md", "README.md"), (ROOT / "CHANGELOG.md", "CHANGELOG.md"),
         (ROOT / "Configura Discord.cmd", "Configura Discord.cmd")]
for folder in ("frontend/dist", "Discord", "licenze"):
    files += [(p, p.relative_to(ROOT).as_posix()) for p in sorted((ROOT / folder).rglob("*")) if p.is_file()]
files += [(path, f"tools/{name}") for name, path in tools.items()]
# Licences of the bundled tools, when they sit next to them.
for src, name in ((a.ffmpeg.parent / "LICENSE", "FFmpeg-LICENSE.txt"), (a.node.parent / "LICENSE", "Node-LICENSE.txt")):
    if src.is_file():
        files.append((src, f"licenze/{name}"))

with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as z:
    for src, name in files:
        assert not name.startswith(".local"), name  # personal data never goes in a release
        z.write(src, f"Kass/{name}")
print(f"{out.name}: {out.stat().st_size / 1e6:.1f} MB, {len(files)} file")

apk = ROOT / "android/Kass.apk"
if apk.is_file():
    shutil.copy2(apk, DIST / "Kass-Android.apk")
else:
    print("android/Kass.apk assente: esegui prima python android/build-android.py")

sums = [f"{hashlib.sha256(p.read_bytes()).hexdigest()}  {p.name}" for p in sorted(DIST.glob("Kass-*")) if p.suffix in (".zip", ".apk")]
(DIST / "SHA256SUMS.txt").write_text("\n".join(sums) + "\n", encoding="utf8")
print("\n".join(sums))
