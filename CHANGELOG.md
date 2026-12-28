# Aggiornamenti

## Android 3.1.0 — 28 dicembre 2026

- Interfaccia rivista per il telefono: testi leggibili, tasti più grandi, titoli su due righe, niente contenuti tagliati.
- Player a tutto schermo che sta in una schermata, con il volume del singolo brano; tasto "successivo" nel mini player.
- Menu dei brani in basso, sopra il player; Importazioni raggiungibile dalla libreria.
- Il tasto Indietro chiude menu, finestre e pagine prima di uscire dall'app.
- Notifica con copertina e icona di Kass; il comando "pausa" di sistema non fa più ripartire la musica ferma.
- Schermo in verticale sui telefoni. Nessuna modifica all'interfaccia per PC.

## 2.0.0 — 22 dicembre 2026

- Kass riscritto in Rust: un solo Kass.exe con finestra, libreria e API; nessun Python, nessuna DLL WebView2 separata.
- Stesse API e stesso database della 1.2 (verificate risposta per risposta contro il server Python).
- Avvio dell'interfaccia in circa 0,7 s, memoria del motore circa 15 MB invece di 36 MB.
- yt-dlp.exe ufficiale aggiornato a 2026.12.12 in .local/tools.
- Kass per Android 3.0.0 usa lo stesso motore Rust e la stessa interfaccia del PC (nuova app it.kass.app, si installa accanto alla 2.0.3).
- ZIP per Windows pronto all'uso: yt-dlp, FFmpeg e Node.js inclusi in tools, nessun installatore e nessun Python.
- Configura Discord.cmd non richiede più Python.
- README riscritto, guida e note di sviluppo in docs/.

## 1.2.0 — 4 dicembre 2026

- Server unico su SQLite al posto di PostgreSQL, API e worker separati: avvio in circa un secondo, chiusura immediata, nessun processo orfano.
- Migrazione automatica della libreria 1.1 al primo avvio; i dati PostgreSQL restano intatti.
- Nuovo Kass.exe: avvio di server e WebView2 in parallelo, accelerazione GPU attiva, opzione `disable_gpu` in cass.json.
- Volume uniforme preparato in background dopo ogni importazione; importazioni interrotte riprese al riavvio.
- Pulizia di file temporanei e blocchi lasciati da chiusure improvvise; eliminazione delle copie a volume uniforme dei brani rimossi.
- Interfaccia più leggera: rimossi pacchetti non usati e ridotta l'immagine della home.

## 1.1.1 — 24 ottobre 2026

- Correzione della chiusura allo spegnimento di Windows, con attesa limitata e senza dialoghi durante l’uscita.
- Logo e nome Kass nella sessione del mixer audio Windows.
- Presenza musicale Discord facoltativa e configurabile localmente.
- Distribuzione del programma senza musica, database, cache o configurazioni personali.
