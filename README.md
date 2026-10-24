# Kass

Lettore musicale personale per Windows con interfaccia italiana scura e viola. Musica e impostazioni restano sul PC; non serve un account.

## Installazione e aggiornamento

Scarica Kass-Windows-1.1.1.zip dalla sezione Releases ed estrai l’intera cartella. Mantieni Kass.exe, Kass.Shutdown.dll, le altre DLL e le cartelle insieme. Avvia Kass.exe oppure Avvia Kass.cmd.

Per aggiornare una copia esistente, chiudi Kass e sostituisci i file del programma con quelli dello ZIP. **Conserva la tua cartella .local**: contiene musica, playlist, preferiti, database e impostazioni. Lo ZIP non include questa cartella e non contiene brani dimostrativi o personali.

Al primo avvio di una nuova installazione vengono creati archivio e runtime locali. Sono necessari Windows 10/11, .NET Framework 4.8, Microsoft Edge WebView2 Runtime, Python 3.12 o successivo, Node.js con npm e FFmpeg/FFprobe disponibili nel PATH. La preparazione iniziale richiede Internet. L’interfaccia è già compilata e non richiede npm per una build del frontend.

## Funzioni

- MP3 personali, importazione audio da YouTube quando disponibile e playlist importate aggiornabili.
- Playlist modificabili e copertine personalizzate, ricerca, preferiti, cronologia e coda.
- Normalizzazione automatica e regolazione del volume per brano.
- Salvataggio di schermata, brano, posizione, coda, casuale e ripetizione; riapertura in pausa.
- Widget OBS a colori con audio, disponibile mentre Kass è aperto su http://127.0.0.1:8765/widget/ .
- Integrazione Discord facoltativa tramite Configura Discord.cmd; usa una propria Application ID pubblica, senza token o password.

## Novità della 1.1.1

Corretta la chiusura durante lo spegnimento di Windows: arresto breve dei servizi, senza bloccare il sistema o mostrare errori durante l’uscita. Il mixer audio Windows usa nome e logo Kass anche per la sessione WebView.

## Dati locali e repository

.local è esclusa dal repository e dalle release. Non caricare MP3, database, log, profili WebView, credenziali, configurazioni personali o backup. La libreria non viene sincronizzata con GitHub. Le immagini incluse sono risorse dell’interfaccia, non copertine della libreria personale.

Le dipendenze WebView2 hanno le proprie licenze in licenze/. I nomi tecnici cass.json e database cass sono mantenuti per compatibilità.
