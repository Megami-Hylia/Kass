<p align="center">
  <img src="Discord/kass_logo_512.png" width="128" alt="Logo di Kass">
</p>

<h1 align="center">Kass</h1>

<p align="center">
  Il tuo lettore musicale personale, scuro e viola.<br>
  Windows e Android, i tuoi MP3 e la musica da YouTube, nessun account e nessun server esterno.
</p>

<p align="center">
  <a href="https://github.com/Megami-Hylia/Kass/releases/latest"><img src="https://img.shields.io/github/v/release/Megami-Hylia/Kass?label=versione" alt="Ultima versione"></a>
  <a href="https://github.com/Megami-Hylia/Kass/releases"><img src="https://img.shields.io/github/downloads/Megami-Hylia/Kass/total?label=download" alt="Download"></a>
</p>

## Download

Clicca sul file per il tuo sistema: il download parte subito, sempre con l'ultima versione.

| Sistema | Scarica | Note |
|---|---|---|
| **Windows** 10/11, 64 bit | [**Kass-Windows-x64.zip**](https://github.com/Megami-Hylia/Kass/releases/latest/download/Kass-Windows-x64.zip) | Estrai e apri Kass.exe, niente da installare |
| **Android** 8.0 o successivo | [**Kass-Android.apk**](https://github.com/Megami-Hylia/Kass/releases/latest/download/Kass-Android.apk) | Telefoni con processore a 64 bit (ARM64) |

Altri file: [impronte SHA-256](https://github.com/Megami-Hylia/Kass/releases/latest/download/SHA256SUMS.txt) · [tutte le versioni](https://github.com/Megami-Hylia/Kass/releases)

## Come si avvia

### Windows

1. Estrai **tutto** lo ZIP in una cartella che userai sempre, per esempio `Documenti\Kass`.
2. Apri **Kass.exe**. Per averlo sempre a portata di mano, fai clic destro sull'icona nella barra delle applicazioni e scegli **Aggiungi alla barra delle applicazioni**.

yt-dlp, FFmpeg e Node.js sono già nella cartella `tools`. Serve solo WebView2, che Windows 11 ha già e che Windows 10 riceve con Microsoft Edge.

L'eseguibile non è firmato, quindi SmartScreen può mostrare un avviso: scegli **Ulteriori informazioni → Esegui comunque**. Prima puoi confrontare l'impronta con `SHA256SUMS.txt`: `Get-FileHash .\Kass-Windows-x64.zip`.

### Android

1. Apri **Kass-Android.apk** sul telefono. Se Android lo chiede, consenti l'installazione di app da questa fonte.
2. Apri Kass e consenti le notifiche: servono ai comandi del player e alla musica in background.

Se il telefono chiude le app in background, consenti a Kass l'attività in background dalle impostazioni dell'app.

## Aggiornare

- **Windows:** chiudi Kass e sostituisci i file con quelli del nuovo ZIP. **Non cancellare la cartella `.local`**: contiene musica, playlist, preferiti e impostazioni.
- **Android:** installa il nuovo APK sopra quello vecchio; la libreria resta.

## Funzioni

- **I tuoi MP3:** li aggiungi dal PC o dal telefono, con titolo, artista e copertina modificabili.
- **Musica da YouTube:** incolli il link di un video o di una playlist e Kass salva l'audio. Le playlist importate si aggiornano con i brani nuovi.
- **Playlist, preferiti, cronologia e coda**, con ricerca e copertine personalizzate.
- **Volume uniforme:** tutti i brani suonano allo stesso volume, più la regolazione per singolo brano.
- **Riprende da dove eri:** schermata, brano, posizione, coda, casuale e ripetizione.
- **Su Android** suona a schermo spento, con i comandi nella notifica, nella schermata di blocco e dalle cuffie.
- **Discord e OBS (Windows):** presenza musicale su Discord facoltativa e widget per le dirette.
- **Leggero:** un solo programma in Rust da 5 MB; l'interfaccia è pronta in meno di un secondo.

## Limiti

- Le librerie di PC e telefono sono separate: non c'è sincronizzazione.
- Funziona con file MP3; l'audio da YouTube dipende da yt-dlp e da cosa YouTube consente.
- Discord e il widget OBS ci sono solo su Windows.
- L'APK funziona solo su telefoni ARM64 (quasi tutti quelli degli ultimi anni).

## Documentazione

- [Guida](docs/GUIDA.md): dati, impostazioni, Discord, widget OBS, aggiornare yt-dlp, risolvere i problemi.
- [Sviluppo](docs/SVILUPPO.md): compilare Kass, l'APK e pubblicare una versione.
- [Novità](CHANGELOG.md): cosa cambia in ogni versione.

## Privacy

La musica e la libreria restano sul tuo computer o sul tuo telefono. Kass non ha account, non invia statistiche e si collega a Internet solo per scaricare da YouTube (e a Discord, se lo attivi).

Kass usa [yt-dlp](https://github.com/yt-dlp/yt-dlp), [FFmpeg](https://ffmpeg.org), [Node.js](https://nodejs.org) e altre librerie, le cui licenze sono nella cartella `licenze` dello ZIP e in `android/LICENSES`.
