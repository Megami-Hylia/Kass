# Guida di Kass

## Dove sono i tuoi dati

**Windows:** tutto è nella cartella `.local` accanto a Kass.exe:

| Percorso | Contenuto |
|---|---|
| `.local\kass.db` | La libreria: brani, playlist, preferiti, cronologia (SQLite) |
| `.local\media` | Gli MP3, le copertine e le copie a volume uniforme |
| `.local\webview` | La sessione dell'interfaccia (schermata, coda, posizione) |
| `.local\logs` | I registri, utili se qualcosa non va |
| `.local\cass.json` | Le impostazioni (vedi sotto) |

Per fare una copia di sicurezza, chiudi Kass e copia la cartella `.local`. Per spostare Kass su un altro PC, copia tutta la cartella di Kass.

**Android:** i dati sono nella memoria privata dell'app e si cancellano se la disinstalli.

## Impostazioni (Windows)

`.local\cass.json` viene creato al primo avvio. Modificalo solo a Kass chiuso.

| Chiave | Effetto |
|---|---|
| `"disable_gpu": true` | Disattiva l'accelerazione grafica, se il driver video dà problemi |
| `"app_port": 8765` | Porta locale di Kass (cambia anche l'indirizzo del widget OBS) |
| `"ffmpeg_binary"`, `"ffprobe_binary"` | Percorso di un FFmpeg diverso da quello incluso |

## Aggiornare yt-dlp

Se le importazioni da YouTube smettono di funzionare, di solito basta un yt-dlp più recente:

1. Scarica `yt-dlp.exe` da [github.com/yt-dlp/yt-dlp/releases/latest](https://github.com/yt-dlp/yt-dlp/releases/latest).
2. Mettilo in `.local\tools\yt-dlp.exe`: ha la precedenza su quello in `tools` e resta anche dopo un aggiornamento di Kass.

Su Android yt-dlp si aggiorna con il nuovo APK di Kass.

## Discord

Kass può mostrare su Discord il brano che stai ascoltando: titolo, artista, copertina e tempo. Non servono token né password.

1. Su [discord.com/developers/applications](https://discord.com/developers/applications) crea un'app chiamata **Kass**.
2. In **General Information** carica `Discord\kass_logo.png` come icona e copia l'**Application ID**.
3. In **Rich Presence → Art Assets** carica la stessa immagine con il nome `kass_logo`.
4. Apri **Configura Discord.cmd** nella cartella di Kass e incolla l'ID.
5. Riapri Kass con Discord desktop aperto. In Discord, attiva la condivisione dell'attività nelle impostazioni della privacy.

Per disattivarlo, apri di nuovo **Configura Discord.cmd** e premi Invio senza scrivere niente. Altri dettagli in `Discord\LEGGIMI.txt`.

## Widget per OBS

Mentre Kass è aperto, aggiungi in OBS una **Sorgente browser** con questo indirizzo:

```
http://127.0.0.1:8765/widget/
```

Mostra il brano in riproduzione con copertina e colori. Per usarlo senza la finestra di Kass, avvia `Kass.exe --headless`.

## Se qualcosa non va

| Problema | Cosa fare |
|---|---|
| Kass non si apre | Controlla `.local\logs\kass.log`. Se il problema è grafico, prova `"disable_gpu": true` |
| "Porta occupata" | Un altro programma usa la porta 8765: chiudilo o cambia `app_port` |
| Un'importazione da YouTube fallisce | Riprova più tardi o aggiorna yt-dlp (sopra). Il dettaglio è in `.local\logs\download.log` |
| Android: la musica si ferma a schermo spento | Consenti a Kass l'attività in background e togli l'ottimizzazione della batteria |

## Tornare a una versione precedente

Le versioni vecchie sono in [Releases](https://github.com/Megami-Hylia/Kass/releases). La 2.0 usa la stessa libreria della 1.2: chiudi Kass, sostituisci i file del programma e lascia `.local` com'è.
