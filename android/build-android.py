"""Builds Kass.apk: the Rust core (cargo-ndk), the PC interface as assets, a small Java shell, signed with the Kass key.

python build-android.py [abi ...]     default abi: arm64-v8a (phones); add x86_64 for the emulator.
Tools: KASS_ANDROID_SDK (default ~/Android/sdk) with build-tools 35.0.0, platform 35 and an NDK; JDK 17 on JAVA_HOME or in Program Files.
The signing key lives in ../.local/android-signing (never inside the APK or the sources): keep a copy, updates need the same key.
"""
import os, secrets, shutil, subprocess, sys, zipfile
from pathlib import Path

app = Path(__file__).resolve().parent
root = app.parent
abis = sys.argv[1:] or ["arm64-v8a"]
sdk = Path(os.environ.get("KASS_ANDROID_SDK") or Path.home() / "Android" / "sdk")
jdk = Path(os.environ["JAVA_HOME"]) if os.environ.get("JAVA_HOME") else next(Path(r"C:\Program Files\Microsoft").glob("jdk-17*"))
bt = sdk / "build-tools" / "35.0.0"
android = sdk / "platforms" / "android-35" / "android.jar"
ndk = max((sdk / "ndk").iterdir())
build = app / "build"
VERSION_CODE, VERSION_NAME = "1", "3.0.0"


def run(*args, **kw):
    p = subprocess.run([str(a) for a in args], capture_output=True, text=True, encoding="utf8", errors="replace", **kw)
    if p.returncode:
        print(p.stdout[-4000:], p.stderr[-4000:])
        sys.exit(p.returncode)
    return p.stdout


shutil.rmtree(build, ignore_errors=True)
for d in ["classes", "gen", "dex", "assets", "jni"]:
    (build / d).mkdir(parents=True)

# 1. The Kass core for each processor.
env = {**os.environ, "ANDROID_NDK_HOME": str(ndk)}
targets = [x for abi in abis for x in ("-t", abi)]
run("cargo", "ndk", *targets, "--platform", "26", "-o", build / "jni", "build", "--release", "--lib", cwd=root / "rust", env=env)

# 2. Assets: the same interface as on the PC, and yt-dlp (zipapp, run by the bundled Python).
shutil.copytree(root / "frontend" / "dist", build / "assets" / "www")
shutil.copy(app / "assets" / "yt-dlp", build / "assets" / "yt-dlp")

# 3. Resources, Java, DEX.
run(bt / "aapt2.exe", "compile", "--dir", app / "res", "-o", build / "resources.zip")
run(bt / "aapt2.exe", "link", "-o", build / "unsigned.apk", "-I", android, "--manifest", app / "AndroidManifest.xml", "--java", build / "gen",
    "-A", build / "assets", build / "resources.zip", "--auto-add-overlay", "--version-code", VERSION_CODE, "--version-name", VERSION_NAME)
run(jdk / "bin" / "javac.exe", "-encoding", "UTF-8", "-source", "8", "-target", "8", "-nowarn", "-classpath", android, "-d", build / "classes",
    *(app / "src").rglob("*.java"), *(build / "gen").rglob("*.java"))
run(jdk / "bin" / "java.exe", "-cp", bt / "lib" / "d8.jar", "com.android.tools.r8.D8", "--lib", android, "--min-api", "26", "--release",
    "--output", build / "dex", *(build / "classes").rglob("*.class"))

# 4. Native libraries: Python/FFmpeg/QuickJS runtime plus libkass.so.
with zipfile.ZipFile(build / "unsigned.apk", "a", zipfile.ZIP_DEFLATED) as z:
    for p in (build / "dex").glob("*.dex"):
        z.write(p, p.name)
    for abi in abis:
        for p in [*(app / "runtime" / abi).glob("*.so"), build / "jni" / abi / "libkass.so"]:
            z.write(p, f"lib/{abi}/{p.name}")

# 5. Sign.
keys = root / ".local" / "android-signing"
keys.mkdir(parents=True, exist_ok=True)
store, password_file = keys / "kass-release.keystore", keys / "password.txt"
if not store.exists():
    password_file.write_text(secrets.token_urlsafe(24), encoding="utf8")
    run(jdk / "bin" / "keytool.exe", "-genkeypair", "-keystore", store, "-storepass:file", password_file, "-keypass:file", password_file,
        "-alias", "kass", "-keyalg", "RSA", "-keysize", "3072", "-validity", "36500", "-dname", "CN=Kass")
run(bt / "zipalign.exe", "-f", "-p", "4", build / "unsigned.apk", build / "aligned.apk")
out = app / ("Kass.apk" if abis == ["arm64-v8a"] else f"Kass-{'-'.join(abis)}.apk")
run(jdk / "bin" / "java.exe", "-jar", bt / "lib" / "apksigner.jar", "sign", "--ks", store, "--ks-key-alias", "kass",
    "--ks-pass", f"file:{password_file}", "--out", out, build / "aligned.apk")
run(jdk / "bin" / "java.exe", "-jar", bt / "lib" / "apksigner.jar", "verify", out)
print("APK:", out, round(out.stat().st_size / 1e6, 1), "MB")
