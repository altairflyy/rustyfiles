# RustyFiles QA: diagnostica locale

Il profilo QA è una scelta esplicita del build di `rf-app`: `--features qa-flight-recorder`.
Non dipende dal numero di versione del pacchetto. I build senza la feature
restano opt-in (`flight-recorder.enabled` o `RUSTYFILES_FLIGHT_RECORDER=1`).

Nel build QA il default registra **solo gli eventi numerici delle impostazioni**.
Non attiva il campionamento in foreground, tastiera, GPU, rete, ETW o PowerShell.
Non raccoglie valori o percorsi delle impostazioni, screenshot, titoli di
finestre, testo o nomi di file. Non carica nulla automaticamente.

Aprire **Impostazioni → Informazioni → Diagnostica locale QA**. Il pulsante
**Disattiva** scrive `flight-recorder.disabled` nella cartella del profilo e
ferma subito la registrazione nel processo corrente. I processi Dock e
DirectLook già aperti leggono il blocco alla prossima scrittura; un report già
in corso potrebbe arrivare e i report precedenti restano sul disco. Riavviare le
istanze per applicare uniformemente la decisione. Il pulsante **Attiva al
prossimo avvio** rimuove il flag, non avvia la registrazione nella sessione
corrente. Il valore d'ambiente `RUSTYFILES_FLIGHT_RECORDER=0` prevale sul
pulsante e sul flag storico. Nel build QA, anche il file `flight-recorder.disabled`
prevale sulla precedente richiesta di registrazione estesa.

Il livello esteso è sempre esplicito: in assenza di blocco, il flag storico
`flight-recorder.enabled` o `RUSTYFILES_FLIGHT_RECORDER=1` chiedono Full
al prossimo avvio. Il blocco nuovo ha effetto solo nel build con feature QA.

**Apri cartella diagnostica** apre `%APPDATA%\rustyfiles\diagnostics`.
Nel profilo Settings non viene scritto un file a vuoto: gli eventi vengono
accorpati in finestre di circa 2 secondi e a riposo non ci sono dump periodici.
Solo un controllo di conservazione ogni ora. Il ring Settings è fissato a
4096 slot per processo, non un limite alla memoria totale dell'app.
Il writer accetta al massimo 512 KiB per un report Settings, 16 MiB per un
report Full, e 32 file del recorder / 64 MiB nel profilo condiviso,
temporaneo di pubblicazione compreso. Multi-processo: un lock locale non
bloccante protegge quota, pulizia e rinomina. In contesa o se manca spazio
reclamabile la scrittura viene saltata; non viene sovrascritto l'ultimo report
completo in caso di errore di serializzazione. Le soglie si applicano ai writer
di questo build; log manuali, file di altri strumenti o di build precedenti
non sono una misura di questa quota. I report riconosciuti più vecchi di
sette giorni vengono rimossi quando il recorder è attivo e il file è
rimovibile. Per cancellare i report senza aspettare, disattivare e chiudere
le istanze prima di rimuovere i soli file diagnostici interessati.

Il record locale distingue lettura, esito di salvataggio e richieste
effettuate dal programma. Non prova che il Dock abbia applicato la richiesta
né che Windows abbia reso visibile il risultato.


### Nuovi marker numerici

- `settings/a=4`: lettura di un processo follower; b=1 file letto, b=2
  file assente/default, b=3 lettura/parsing falliti; c=1 se richiesto il baseline.
- `settings/a=5`: le richieste di applicazione in memoria sono ritornate;
  b=1 se un override renderer è presente (il valore non viene letto nel report).
- Nel profilo Settings il vecchio marker a=3 conserva soltanto il passaggio
  nel percorso di modifica, non i bit prima/dopo. Il marker a=2 conserva
  l'esito numerico del salvataggio esistente.

Lo script del repository non è necessario per la QA. Se lo si usa,
`Disable -Qa` e `Enable -Qa` agiscono sul flag QA, senza modificare
il flag storico. I comandi privi di `-Qa` cambiano solo l'opt-in storico.
Il profilo leggero non osserva `Mark`: per un'eventuale diagnosi
manuale scegliere un singolo rolling report; la raccolta facoltativa
dello script necessita `Collect -IncludeRolling`. La registrazione
estesa può interpretare i marker quando è stata già avviata come Full.
