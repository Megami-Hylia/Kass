# Sviluppo

## Struttura

| Cartella | Contenuto |
|---|---|
| `rust/` | Il motore e il programma Windows: libreria SQLite, API HTTP, importazioni, volume uniforme, finestra WebView2, Discord |
| `frontend/dist/` | L'interfaccia già compilata, la stessa su Windows e Android |
| `android/` | L'app Android: guscio Java che carica il motore Rust (`libkass.so`) |
| `scripts/package.py` | Crea i file della release in `dist/` |
| `Discord/`, `licenze/` | Risorse e licenze incluse nello ZIP |

## Kass.exe

Serve Rust 1.100 o successivo con la toolchain MSVC.

```powershell
cd rust
cargo test --lib
cargo build --release
```

Il risultato è `rust\target\release\Kass.exe`. Copialo accanto a `frontend\` per provarlo.

Opzioni utili:

- `Kass.exe --headless`: solo libreria e API, senza finestra.
- `Kass.exe --smoke-test`: apre Kass, attende l'interfaccia e scrive i tempi in `.local\logs\desktop-smoke.json`.
- Variabile `KASS_PORT`: usa un'altra porta, per provare una copia accanto a quella in uso.

## APK

Servono:

- i target Rust `aarch64-linux-android` (e `x86_64-linux-android` per l'emulatore) e `cargo-ndk`;
- JDK 17;
- l'SDK Android in `%USERPROFILE%\Android\sdk` con build-tools 35, piattaforma 35 e NDK.

I file binari non sono nel repository:

- `android/runtime/<abi>/`: le librerie native di [youtubedl-android](https://github.com/yausername/youtubedl-android) 0.18.1 (Python, FFmpeg, QuickJS), estratte dai suoi AAR (`libpython.so`, `libffmpeg.so`, `libffprobe.so`, `libqjs.so` e gli archivi `*.zip.so`).
- `android/assets/yt-dlp`: lo zipapp `yt-dlp` dell'ultima [release di yt-dlp](https://github.com/yt-dlp/yt-dlp/releases/latest).

```powershell
python android\build-android.py            # android\Kass.apk (ARM64)
python android\build-android.py x86_64     # per l'emulatore
```

La firma usa la chiave in `.local\android-signing`, creata al primo build. **Conservane una copia**: senza la stessa chiave un aggiornamento non si installa sopra la versione precedente.

## Pubblicare una versione

1. Aggiorna la versione in `rust/Cargo.toml`, `rust/kass.rc`, `rust/kass.manifest` e in `android/build-android.py` (`versionCode` +1 e `versionName`).
2. Scrivi le novità in `CHANGELOG.md`.
3. Crea l'APK, poi i file della release:

   ```powershell
   python android\build-android.py
   python scripts\package.py
   ```

   `dist\` conterrà `Kass-Windows-x64.zip` (con yt-dlp, FFmpeg e Node.js in `tools\`), `Kass-Android.apk` e `SHA256SUMS.txt`.
4. Crea il tag `vX.Y.Z` e una release su GitHub con i tre file. I nomi restano sempre gli stessi, così i link del README scaricano sempre l'ultima versione.

`.local`, `dist`, MP3, database e chiavi sono esclusi da `.gitignore`: non vanno mai nel repository.
