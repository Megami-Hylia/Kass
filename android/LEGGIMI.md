# Kass per Android 3.0.0

Stesso motore di Kass per Windows (Rust: libreria SQLite, API, importazioni YouTube, volume uniforme) e stessa interfaccia, nella versione per telefono. Android 8.0 o successivo, processori ARM64.

## Installazione

Apri Kass.apk sul telefono e conferma l'installazione. È una nuova app (identificativo it.kass.app): si installa **accanto** alla vecchia Kass 2.0.3, che resta con la sua libreria. La firma della vecchia app non esiste più, quindi non può essere aggiornata; quando la nuova ti convince, disinstalla la vecchia dalle impostazioni di Android.

Concedi le notifiche: servono ai comandi del player e a tenere Kass attiva in background. Se il produttore limita le app in background, consenti a Kass l'attività in background dalle impostazioni dell'app.

## Funzioni

- MP3 personali (Importa → scegli i file), importazione audio da YouTube direttamente sul telefono (yt-dlp 2026.12.12, Python, QuickJS e FFmpeg inclusi), playlist YouTube aggiornabili.
- Playlist, copertine, ricerca, preferiti, cronologia, coda, volume uniforme e volume per brano, come sul PC.
- Musica anche a schermo spento e con altre app aperte; comandi nella notifica, sulla schermata di blocco e dalle cuffie.
- Il tasto Indietro non chiude Kass; per chiuderla, scorrila via dalle app recenti.

Le librerie del telefono e del PC sono separate: non c'è sincronizzazione.

## Ricompilare

Dalla cartella di Kass: `python android\build-android.py` (aggiungi `x86_64` per l'emulatore). Servono Rust con i target Android, cargo-ndk, JDK 17 e l'SDK Android (build-tools 35, piattaforma 35, NDK) in %USERPROFILE%\Android\sdk.

La chiave di firma è in .local\android-signing (fuori dai sorgenti e dall'APK). **Conservane una copia**: senza la stessa chiave un aggiornamento non si installa sopra la versione precedente.

Componenti inclusi e licenze: LICENSES/. Runtime Python/FFmpeg/QuickJS da youtubedl-android 0.18.1; yt-dlp da github.com/yt-dlp/yt-dlp.
