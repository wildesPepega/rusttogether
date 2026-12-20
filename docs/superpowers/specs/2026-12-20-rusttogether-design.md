# rusttogether – Design

Stand: 2026-12-20

## 1. Absicht

Ein selbst gehosteter Watch-Together-Dienst für eine Freundesgruppe, geschrieben in Rust. Alle Teilnehmenden eines Raums sehen dasselbe YouTube-Video synchron. Videos werden über yt-dlp bezogen und vom eigenen Server gestreamt, damit kein Zuschauer-Browser direkt mit YouTube spricht: keine YouTube-Werbung und kein YouTube-Tracking, auch für Gäste ohne Adblocker. SponsorBlock-Segmente werden automatisch und synchron für alle übersprungen.

Die Wahl von yt-dlp statt des eingebetteten YouTube-Players fiel, nachdem klar war, dass sich Werbung im Embed von unserer Seite aus nicht blocken lässt. Werbefreiheit für alle ist deshalb ein Kernzweck (abgeleitet aus dem Gesprächsverlauf).

Vorgaben des Auftraggebers:

- Nur YouTube (vorerst).
- Nur ausgewählte Personen dürfen Räume erstellen, geregelt über Discord OAuth.
- Gäste kommen über einen Einladungslink und geben einen Namen ein oder lassen per Button einen zufälligen erzeugen.
- Gestreamt statt vorab heruntergeladen: Start-Latenz so niedrig wie möglich.
- So bandbreitensparend wie möglich, ohne deutlich an Qualität zu verlieren.
- Im Raum dürfen alle alles steuern.
- Praktische Extras nach Ermessen des Builders (ausdrücklich freigegeben).

## 2. Ziele, Nicht-Ziele, Anti-Ziele

### Ziele

- Discord-Login für Raum-Ersteller, Berechtigung per Allowlist (User-IDs) und optional per Rolle auf einem Discord-Server.
- Räume mit nicht erratbarem Einladungslink; Gäste ohne Account.
- Synchrone Wiedergabe für alle; jede Person darf Play/Pause/Spulen/Warteschlange bedienen.
- Streaming über einen Byte-Range-Proxy mit geteiltem Chunk-Cache; YouTube wird pro Videoabschnitt nur einmal abgerufen, egal wie viele zuschauen.
- Pro Zuschauer der sparsamste Codec, den sein Gerät effizient dekodiert (AV1 > VP9 > H.264; Opus > AAC), plus adaptive Bitrate.
- SponsorBlock-Skip, serverseitig gesteuert und für alle synchron.
- Ein einziges Binary, das Frontend eingebettet; einfache Installation per Docker.

### Nicht-Ziele (v1)

- Andere Plattformen als YouTube.
- YouTube-Livestreams und Premieren, solange sie live sind (Bauentscheidung, siehe 9.).
- Neukodierung auf dem Server.
- Peer-to-Peer-Verteilung zwischen Browsern (möglicher späterer Ausbau zur weiteren Senkung der Server-Upload-Bandbreite).
- Untertitel, Wiedergabegeschwindigkeit ungleich 1×, Mitglieder-only-Videos (siehe 9.).
- Mehrere Server-Instanzen / horizontale Skalierung.
- Verwaltung der Allowlist über eine Web-Oberfläche (v1: Konfigurationsdatei).

### Anti-Ziele (wäre ein Fehlschlag, auch wenn es technisch läuft)

- Zuschauer-Browser kontaktieren Google-Server (Video, Thumbnails, Skripte von CDNs).
- Spürbar asynchrone Wiedergabe zwischen Teilnehmenden (Ziel: Abweichung unter ~0,5 s im Normalbetrieb).
- Beliebige Discord-Nutzer können Räume erstellen.
- Gäste müssen sich irgendwo registrieren.
- Der Medien-Proxy ist ein offenes Relay, über das Fremde beliebige YouTube-Videos über unseren Server ziehen können.

## 3. Rahmenbedingungen und verifizierte Fakten

- Sprache: Rust (stable, getestet mit cargo 1.100.1). yt-dlp als externer Prozess.
- yt-dlp braucht für YouTube eine JavaScript-Runtime zum Lösen der Signatur-Challenges. Standard ist deno; node und bun gehen per `--js-runtimes node` bzw. `bun`. Verifiziert mit yt-dlp 2026.12.12 und node: `yt-dlp --js-runtimes node -J <url>` liefert vollständige Formatlisten ohne Warnungen.
- Die Format-URLs (googlevideo.com) enthalten `ip=` (an die IP des Servers gebunden) und `expire=` (Unix-Zeit, etwa 6 h). Deshalb muss der Server proxyen und URLs vor Ablauf bzw. bei HTTP 403 neu auflösen.
- yt-dlp liefert für DASH-Formate **keine** Init- oder Index-Byte-Ranges. Verifiziert: Die Felder fehlen im `-J`-Output. Der Server muss sie selbst ermitteln, indem er die ersten Bytes jeder Spur per Range-Request lädt. Verifiziert an einem Beispielvideo, die ersten 4096 Bytes genügten:
  - MP4 (z. B. itag 395, AV1): Top-Level-Boxen `ftyp`(0, 28) `moov`(28, 672) `sidx`(700, 68) `moof`. Init = Bytes 0–699, Index = Bytes 700–767.
  - WebM (z. B. itag 278, VP9): EBML-Header, `Segment`, `SeekHead` verweist auf `Cues` (ID `1C53BB6B`), erster `Cluster` (ID `1F43B675`) bei Offset 266. Init und Index ergeben sich aus dem Parsen von SeekHead und Cues-Position.
  - Liegt der Index nicht in den ersten 4 KB, wird nachgeladen.
- Relevante Formate (Protokoll `https`, Container `*_dash`), jeweils mit und ohne `-drc`-Variante:
  - Video: `avc1` (mp4), `vp9` (webm), `av01` (mp4).
  - Audio: Opus 249/250/251 (webm), AAC 139/140 (m4a).
  - Die `-drc`-Varianten (Dynamikkompression) werden ignoriert.
  - Ebenfalls ignoriert werden HLS-Formate (`m3u8_native`) und das kombinierte Format 18.
- Bot-Sperren: Server mit Rechenzentrums-IP bekommen von YouTube häufig „Sign in to confirm you're not a bot“ oder fehlende Formate (PO-Token). Das System muss optionale yt-dlp-Cookies und zusätzliche yt-dlp-Argumente (z. B. für einen PO-Token-Provider) per Konfiguration annehmen. Auf einem Heimserver ist das meist nicht nötig.
- Browser: Wiedergabe über Media Source Extensions (MSE). iOS braucht ManagedMediaSource, also iOS 17.1 oder neuer. Fallback-Kette H.264 + AAC stellt sicher, dass jedes MSE-fähige Gerät etwas abspielen kann.

## 4. Betrachtete Ansätze

### Wie das Video zu den Zuschauern kommt

| Ansatz | Kurz | Ergebnis |
|---|---|---|
| A) YouTube-Embed + IFrame-API, yt-dlp nur für Metadaten | Kein Bandbreitenbedarf, Sofortstart. Werbung im Embed lässt sich wegen Same-Origin-Policy nicht von unserer Seite blocken; Werbung bei einzelnen Gästen stört die Synchronisation. | Verworfen: verfehlt Werbefreiheit. |
| B) Server lädt per yt-dlp herunter, eigener HTML5-Player | Werbefrei, einfach. Wartezeit bis Download fertig. | Zunächst gewählt, dann zugunsten von Streaming verfeinert. |
| C) Server reicht Streams durch, eigener Player | Werbefrei, Sofortstart. | **Gewählt**, als Ansatz 1 unten. |

### Wie gestreamt wird

| Ansatz | Kurz | Ergebnis |
|---|---|---|
| 1) Byte-Range-Proxy + selbst erzeugtes DASH-Manifest + geteilter Chunk-Cache, Player shaka-player | Jeder Client wählt Codec und Bitrate selbst; sofortiges Spulen; YouTube-Daten werden einmal geholt und an alle verteilt. Mehr eigener Code (Manifest, Index-Probing, URL-Erneuerung). | **Gewählt.** Löst Latenz und Bandbreite am besten. |
| 2) ffmpeg remuxt live (ohne Neukodierung) zu HLS, Player hls.js | Weniger Code. Aber pro Raum nur eine Qualität, sonst mehrere ffmpeg-Prozesse und mehrfacher YouTube-Abruf; Vorspulen erfordert ffmpeg-Neustart. | Verworfen. |
| Neukodierung auf dem Server | Spart theoretisch Bandbreite. Kostet viel CPU/GPU und verschlechtert die Qualität, weil YouTube bereits stark komprimiert. | Verworfen. |

### Wenn ein Video nicht streambar ist

YouTube stellt schrittweise auf ein eigenes Streaming-Protokoll (SABR) und PO-Tokens um. Dann fehlen einzelnen Videos, im Extremfall allen, die normalen `https`-DASH-Formate, aus denen der Proxy schneidet. Zur Wahl standen: (a) Fehlermeldung, (b) automatisch auf Download durch yt-dlp umschalten. **Entscheidung des Auftraggebers: Fehlermeldung mit einem Download-Knopf und Fortschrittsbalken** – der Download startet also nicht automatisch, sondern auf Knopfdruck (siehe 5.8, „Download-Weg“).

### Wer im Raum steuern darf

Zur Wahl standen: alle steuern alles; nur der Ersteller; Gäste schlagen vor und der Ersteller steuert. **Entscheidung des Auftraggebers: alle steuern alles.** Der Ersteller behält nur Verwaltungsrechte (siehe 5.4).

## 5. Das System

### 5.1 Überblick

Ein Rust-Binary (`rusttogether`), das enthält:

- HTTP-Server mit Seiten, REST-Endpunkten, WebSocket und Medien-Proxy.
- Eingebettetes, statisches Frontend: HTML, CSS, Vanilla-JS als ES-Module, shaka-player im Repo mitgeliefert. Kein CDN, kein Build-Schritt.
- SQLite-Datenbank für Sitzungen der Discord-Nutzer, Räume (Name, Besitzer, Einladungs-Token, Einstellungen, Warteschlange, Verlauf) und SponsorBlock-Cache.
- Plattencache für Medien-Chunks und Thumbnails.

Externe Abhängigkeiten zur Laufzeit:

- `yt-dlp`, möglichst aktuell, da YouTube oft bricht.
- Eine JS-Runtime (deno, node oder bun).
- Discord-API und SponsorBlock-API.
- googlevideo.com, nur vom Server aus.

### 5.2 Konfiguration

TOML-Datei, Pfad per CLI-Argument oder Umgebungsvariable, Secrets zusätzlich per Umgebungsvariable überschreibbar. Inhalte:

- Bind-Adresse; öffentliche Basis-URL (für den OAuth-Redirect und Einladungslinks).
- Discord: `client_id`, `client_secret`.
- Ersteller-Berechtigung: Liste erlaubter Discord-User-IDs, optional `guild_id` + `role_id`. Berechtigt ist, wer auf der Liste steht oder die Rolle hat.
- yt-dlp: Pfad, JS-Runtime, optionale Cookie-Datei, zusätzliche Argumente.
- Cache: Verzeichnis, Maximalgröße (Standard 20 GB).
- Medien: maximale Auflösung (Standard 1080).
- SponsorBlock: API-Basis-URL (Standard `https://sponsor.ajay.app`), Standard-Kategorien für neue Räume.

### 5.3 Anmeldung und Berechtigung

- Discord OAuth2 Authorization Code Flow:
  - Scope `identify`; zusätzlich `guilds.members.read`, wenn Rollenprüfung konfiguriert ist.
  - Die Rolle wird über `GET /users/@me/guilds/{guild_id}/member` ermittelt.
  - `state`-Parameter gegen CSRF.
- Berechtigte Nutzer bekommen eine Sitzung: zufällige ID in einem Cookie (`HttpOnly`, `Secure`, `SameSite=Lax`), serverseitig in SQLite. Laufzeit 30 Tage. Die Berechtigung wird beim Login und bei jeder Raum-Erstellung neu geprüft. Die Rolle wird dafür höchstens alle 10 Minuten erneut abgefragt und so lange zwischengespeichert. Dafür werden Access- und Refresh-Token von Discord in der Sitzung gespeichert und bei Bedarf erneuert.
- Nicht berechtigte Discord-Nutzer sehen „Du darfst keine Räume erstellen“. Über Einladungslinks können sie trotzdem beitreten, wie alle Gäste.
- Wer eingeloggt einen Raum betritt, erscheint mit seinem Discord-Anzeigenamen und Avatar. Der Avatar wird über den Server geproxied.

### 5.4 Räume

- Erstellen nur für berechtigte Discord-Nutzer: Raumname, optional SponsorBlock-Kategorien.
- Einladungslink `/r/{token}` relativ zur öffentlichen Basis-URL (ein Unterpfad in der Basis-URL wird unterstützt), Token mit 128 Bit Zufall, Base62.
- Rauswerfen: trennt die Verbindung sofort und widerruft das Medien-Token dieser Sitzung. Die Client-ID der Person wird für diesen Raum gesperrt, bis der Link neu erzeugt wird. Das ist umgehbar (localStorage löschen). Wer jemanden sicher aussperren will, nutzt „Rauswerfen und Link erneuern“. Alle anderen Teilnehmenden bleiben dabei verbunden; nur neue Beitritte brauchen den neuen Link, den der Besitzer an die anderen weitergibt.
- Verliert ein Ersteller später die Berechtigung, laufen seine bestehenden Räume weiter. Neue Räume kann er nicht erstellen.
- Der Ersteller (Besitzer) darf zusätzlich:
  - den Link neu erzeugen (der alte wird ungültig),
  - Personen rauswerfen,
  - Raumeinstellungen ändern (SponsorBlock-Kategorien),
  - den Raum löschen.
- Steuerung der Wiedergabe und Warteschlange: alle.
- Räume bleiben in SQLite erhalten, Links funktionieren nach einem Neustart weiter. Der Wiedergabezustand liegt im Speicher. Nach einem Neustart steht das aktuelle Video pausiert an der zuletzt bekannten Position. Diese wird alle paar Sekunden gespeichert.
- Dashboard für Ersteller: eigene Räume auflisten, erstellen, löschen, Link kopieren und neu erzeugen.

### 5.5 Gäste beitreten

- Aufruf von `/r/{token}`:
  - Kein gespeicherter Name und nicht eingeloggt: Namensformular mit Würfel-Button.
  - Sonst direkt in den Raum.
- Der Würfel-Button erzeugt deutsche Namen nach dem Muster Adjektiv + Tier + Zahl, z. B. „Flinker Otter 42“.
- Der Name liegt in `localStorage`, dazu eine zufällige Client-ID, die die Person über Wiederverbindungen hinweg erkennt. Zusätzlich eine Tab-ID in `sessionStorage`, die mehrere Tabs derselben Person unterscheidet.
- Namensregeln:
  - 1–32 Zeichen, getrimmt, keine Steuerzeichen.
  - Doppelte Namen im Raum bekommen einen Zusatz, z. B. „(2)“.
  - Namensänderung im Raum ist möglich.
- Beim Beitritt bekommt der Client vom Server ein Medien-Token, das an Raum und Sitzung gebunden ist (siehe 5.8).

### 5.6 Synchronisation

- WebSocket pro Teilnehmer, JSON-Nachrichten.
- Der Server ist die Quelle der Wahrheit. Raumzustand:
  - aktuelles Video,
  - `playing`,
  - `position` zum Zeitpunkt `updated_at` (Server-Uhr).
- Erwartete Position = `position + (jetzt − updated_at)`, falls `playing`.
- Uhrenabgleich per Ping/Pong (NTP-artig, Median mehrerer Messungen). Daraus der Offset zwischen Client- und Server-Uhr.
- Drift-Korrektur im Client:
  - |Abweichung| < 0,2 s: nichts tun.
  - 0,2–1,0 s: `playbackRate` 0,95 bzw. 1,05, bis die Abweichung aufgeholt ist.
  - > 1,0 s: harter Seek.
- Befehle (alle Teilnehmenden):
  - play, pause, seek,
  - next, play-now,
  - zur Warteschlange hinzufügen, entfernen, umsortieren.
- Der Server übernimmt einen Befehl, aktualisiert den Zustand und sendet ihn an alle. Dazu eine Systemmeldung im Chat, etwa „Anna hat auf 12:34 gespult“.
- Videostart: Der Server wartet, bis alle Teilnehmenden „bereit“ melden (erster Puffer gefüllt), höchstens 5 s. Dann startet er für alle.
- Pufferprobleme eines Einzelnen während der Wiedergabe pausieren den Raum nicht. Der Betroffene holt per Drift-Korrektur auf.
- Videoende: automatisch das nächste aus der Warteschlange.
- Verlässt die letzte Person den Raum, pausiert die Wiedergabe an der aktuellen Position.
- Status pro Teilnehmer an alle verteilt: lädt / bereit / spielt, für Mitgliederliste und Zähler „X laden noch“.

### 5.7 Warteschlange und Verlauf

- Hinzufügen per YouTube-URL:
  - `watch?v=`, `youtu.be/`, `shorts/`, `embed/`, `live/` (nur abgeschlossene).
  - Playlist-URLs fügen alle Einträge hinzu, höchstens 200.
- Aus der URL wird nur die Video-ID `[A-Za-z0-9_-]{11}` bzw. die Playlist-ID extrahiert. yt-dlp bekommt ausschließlich daraus neu gebaute kanonische URLs, nie Benutzereingaben. Das verhindert Argument-Injection.
- Eintrag: Video-ID, Titel, Dauer, Thumbnail, hinzugefügt von.
- Laufende Livestreams werden mit Hinweis abgelehnt.
- Vorab-Auflösung: Das nächste Video der Warteschlange wird schon während der Wiedergabe aufgelöst und geprobt (5.8). Der Wechsel geht dann ohne yt-dlp-Wartezeit.
- Verlauf der letzten 50 Videos pro Raum, mit Button „nochmal einreihen“.

### 5.8 Medien-Pipeline

**Auflösen**
- `yt-dlp -J --no-playlist --js-runtimes <rt> [Cookies/Extra-Args] https://www.youtube.com/watch?v=<id>`, asynchron als Kindprozess, mit Timeout.
- Formate filtern: `protocol == https`, Container `*_dash`, kein DRM, keine `-drc`-Variante.
- Behalten:
  - Video bis zur maximalen Auflösung, je Codec (av01, vp9, avc1) alle Höhen ab 144p.
  - Audio: Opus 251 und 250, AAC 140.
- Ergebnis im Speicher halten, ablaufend anhand `expire` minus 30 min.
- Pro Video läuft höchstens eine Auflösung gleichzeitig (single-flight).

**Probing**
- Pro behaltenem Format die ersten 4 KB per Range-Request laden, bei Bedarf mehr.
- Daraus Init- und Index-Range parsen:
  - MP4: Top-Level-Boxen bis `sidx`.
  - WebM: EBML-Parser für `SeekHead`, damit Position und Größe der `Cues` bestimmen.
- Parallel ausführen, Ergebnisse cachen. Die Byte-Ranges ändern sich bei neuen URLs nicht, sie dürfen also über eine URL-Erneuerung hinweg gelten.

**Manifest**
- `GET /media/{video_id}/manifest.mpd?t=<token>`.
- Statisches MPD mit `mediaPresentationDuration`.
- Je Codec ein AdaptationSet:
  - video/mp4 av01, video/webm vp9, video/mp4 avc1,
  - audio/webm opus, audio/mp4 mp4a.
- Representations mit `bandwidth`, `width`/`height`, `codecs`, `SegmentBase indexRange` + `Initialization range`.
- `BaseURL` zeigt auf `/media/{video_id}/{itag}?t=<token>`.

**Proxy mit Chunk-Cache**
- `GET /media/{video_id}/{itag}` mit `Range`-Header, Antwort 206.
- Die angefragten Bytes werden auf feste 1-MiB-Chunks abgebildet. Schlüssel: (video_id, itag, chunk_index).
- Treffer: von Platte. Fehlt ein Chunk: per Range-Request von googlevideo holen. Pro Chunk nur ein laufender Abruf (single-flight). Wer gleichzeitig denselben Chunk will, wartet darauf.
- Ausgeliefert wird chunkweise: Ein Chunk wird vollständig geladen und dann gesendet, die Antwort als Ganzes ist aber ein Stream über die Chunks. Bei 1 MiB dauert ein Chunk typischerweise unter 100 ms. (Ursprünglich war Durchreichen innerhalb eines Chunks geplant; vereinfacht, weil der Gewinn gering ist.)
- Read-ahead: Wird Chunk N einer Spur angefragt, werden N+1 und N+2 vorgeladen.
- Bei HTTP 403 oder abgelaufener URL: Video neu auflösen und den Abruf einmal wiederholen.
- Cache-Verdrängung: LRU nach letztem Zugriff, sobald die Maximalgröße überschritten ist. Chunks des gerade laufenden Videos jedes aktiven Raums werden nicht verdrängt.

**Zugriffsschutz**
- Manifest und Medien-Endpunkte verlangen ein Medien-Token. Es ist HMAC-signiert und enthält Raum-ID, Sitzungs-ID und Ablaufzeit (12 h; der Client holt sich vor Ablauf über den WebSocket ein neues).
- Zusätzlich prüft der Server bei jeder Anfrage die Sitzungs-ID gegen eine Liste widerrufener Sitzungen im Speicher. Rauswerfen und Raum löschen widerrufen sofort. Ein neu erzeugter Link widerruft keine bestehenden Sitzungen.
- Es gilt nur für Videos, die in diesem Raum aktuell laufen, in der Warteschlange stehen oder im Verlauf sind.
- So ist der Proxy kein offenes Relay.

**Download-Weg (wenn nicht streambar)**
- Liefert die Auflösung keine brauchbaren `https`-DASH-Formate, oder scheitert das Probing, bekommt der Eintrag den Status „nicht streambar“.
- Wo der Eintrag erscheint, sehen alle eine Fehlermeldung und den Knopf „Herunterladen“: als aktuelles Video im Player, sonst in der Warteschlange. Jede Person darf ihn drücken, weil alle steuern. So lässt sich ein Video in der Warteschlange schon vorab herunterladen.
- Der Server startet yt-dlp so, dass Bild und Ton als getrennte Dateien im Cache-Verzeichnis landen, ohne Zusammenführen.
- Fortschritt: `--newline` mit `--progress-template` liefert Prozent, Geschwindigkeit und Restzeit. Der Server verteilt das per WebSocket an den Raum. Alle sehen denselben Fortschrittsbalken.
- Abbrechen-Knopf. Pro Video läuft höchstens ein Download, egal wie viele Räume es anfordern.
- Nach dem Download prüft der Server die Dateien wie beim Streaming auf Init- und Index-Range. Fehlt der Index, z. B. bei Quellen aus HLS oder SABR, remuxt ffmpeg die Datei ohne Neukodierung in ein fragmentiertes MP4 mit `sidx`.
- Danach werden die Dateien über dasselbe Manifest und denselben Proxy-Endpunkt ausgeliefert. Quelle ist die lokale Datei statt googlevideo. Der Chunk-Proxy bekommt dafür eine Quellen-Abstraktion: Upstream-Range oder lokale Datei.
- Ist das Video das aktuelle, startet es danach wie üblich, sobald alle bereit sind, höchstens nach 5 s.
- Heruntergeladene Dateien zählen zum selben Cache-Limit und werden genauso verdrängt.
- Schlägt auch der Download fehl, zeigt der Eintrag die Fehlermeldung von yt-dlp in Kurzform, z. B. „Video nicht verfügbar“ oder „Anmeldung erforderlich“.

**Thumbnails**
- `/thumb/{video_id}`, vom Server geholt und gecacht. Gäste kontaktieren `i.ytimg.com` nie.

### 5.9 Player im Browser

- shaka-player mit dem MPD von oben.
- Codec-Vorlieben:
  - Video `av01`, dann `vp09`, dann `avc1`. AV1 nur, wenn MediaCapabilities `powerEfficient` meldet, also Hardware-Dekodierung. Sonst VP9 bzw. H.264, damit Laptops und Handys nicht heiß laufen und keine Frames verlieren.
  - Audio `opus`, dann `mp4a`.
- ABR aktiv. Auflösung begrenzt auf Elementgröße × Pixeldichte (`restrictToElementSize`) und auf die konfigurierte Maximalauflösung. Manuelle Qualitätswahl im Menü möglich, nur lokal.
- Eigene Steuerleiste:
  - Play/Pause, Zeitleiste mit farbig markierten SponsorBlock-Segmenten.
  - Lautstärke und Stummschalten (lokal, nicht synchronisiert), Vollbild.
  - Button „Neu synchronisieren“.
- Tastenkürzel: Leertaste, Pfeil links/rechts ±5 s, `f` für Vollbild, `m` für stumm.
- Autoplay-Sperre der Browser: Beim ersten Betreten verlangt ein Klick „Beitreten“ die nötige Nutzerinteraktion.

### 5.10 SponsorBlock

- Abruf über die datensparsame Hash-Präfix-API: `GET /api/skipSegments/{sha256(video_id)[0..4]}?categories=[...]&actionTypes=["skip","mute","full"]`. Der Server filtert das passende Video lokal heraus.
- Cache pro Video: 1 h in SQLite.
- Kategorien pro Raum einstellbar. Standard: `sponsor`, `selfpromo`, `interaction`. Optional: `intro`, `outro`, `preview`, `filler`, `music_offtopic`.
- Skip gesteuert vom Server:
  - Der Server kennt Raumzustand und Segmente. Erreicht die erwartete Position einen Segmentanfang, setzt er einen Seek auf das Segmentende für alle ab.
  - Bei jeder Zustandsänderung (Pause, Seek, Videowechsel) werden die Timer neu berechnet.
- Spult jemand manuell in ein Segment hinein, wird dieses Segment nicht übersprungen. Die Absicht der Person zählt.
- `mute`-Segmente werden stummgeschaltet statt übersprungen.
- `full` (ganzes Video ist z. B. Werbung) erscheint nur als Hinweis-Badge.
- Hinweis im Chat und als Einblendung: „Sponsor übersprungen (23 s) – Rückgängig“. Rückgängig springt zurück und überspringt dieses Segment im laufenden Video nicht erneut.

### 5.11 Chat und Mitglieder

- Text-Chat im Raum, mit Systemmeldungen: Beitritt, Verlassen, Steueraktionen, Skips.
- Nur die letzten 100 Nachrichten im Speicher, nicht persistiert.
- Ausgabe immer als Text (`textContent`), nie als HTML.
- Mitgliederliste mit Name, Avatar (Discord) oder Initialen, Status (lädt/bereit) und Besitzer-Markierung.
- Rate-Limits: Chat 5 Nachrichten/5 s, Steuerbefehle 10/s pro Verbindung, Beitritte pro IP begrenzt.

### 5.12 Seiten

- `/`: Startseite mit „Mit Discord anmelden“. Eingeloggt: Dashboard.
- `/r/{token}`: Namensformular oder Raum.
- Raum-Layout: Player oben bzw. links. Darunter oder rechts Tabs für Warteschlange, Chat, Mitglieder und Verlauf. Auf dem Handy untereinander.
- Visuelles Design liegt beim Builder: dunkles Theme, schlicht.

## 6. Betrieb

Zielplattform ist **Pterodactyl** (Vorgabe des Auftraggebers). Ablauf: Egg importieren, Server erstellen, Binary hochladen, starten.

- Das Binary wird statisch gelinkt (`x86_64-unknown-linux-musl`, gebaut mit `cargo zigbuild`). Damit läuft es in jedem Yolk-Image, unabhängig von der glibc-Version. TLS über rustls, SQLite gebündelt.
- Pterodactyl-Egg (`egg-rusttogether.json`, Format `PTDL_v2`):
  - **Laufzeit-Image:** ein schlankes Debian-Yolk, z. B. `ghcr.io/parkervcp/yolks:debian`.
  - **Installationsskript:** läuft im Installer-Container als root und lädt nach `/mnt/server/bin`:
    - das Standalone-Binary `yt-dlp_linux`, das kein Python braucht,
    - deno als statisches Binary (JS-Runtime für yt-dlp),
    - ein statisches ffmpeg.
    - Außerdem legt es die Verzeichnisse `data/` (SQLite) und `cache/` an. Das Binary `rusttogether` lädt der Nutzer selbst über den Dateimanager oder per SFTP in das Server-Hauptverzeichnis.
  - **Startbefehl:**
    - zuerst `./bin/yt-dlp -U`, bei Fehler trotzdem weiter,
    - dann den Rust-Server starten.
    - Fehlt das Binary oder ist es nicht ausführbar, gibt das Startskript eine verständliche Meldung aus.
  - **Port:** Die App lauscht auf `0.0.0.0:{{SERVER_PORT}}`, der Allocation des Servers.
  - **Konfiguration:** Alle Einstellungen aus 5.2 sind Egg-Variablen und gehen per Umgebungsvariable an die App. Die TOML-Datei bleibt optional. Secrets wie `DISCORD_CLIENT_SECRET` sind in der Variable als nicht anzeigbar für Unternutzer markiert. Zusätzlich gibt es eine Variable für das HMAC-Secret. Ist sie leer, erzeugt die App beim ersten Start ein Secret und speichert es in `data/`.
  - **Start-Erkennung:** Die App gibt beim Start eine feste Zeile aus, z. B. `rusttogether listening on ...`. Pterodactyl erkennt daran, dass der Server läuft. Stopp per `^C` (SIGINT), die App beendet sich dann sauber.
- yt-dlp-Update bei jedem Neustart, weil YouTube-Änderungen yt-dlp regelmäßig brechen. Zusätzlich aktualisiert die App yt-dlp selbst einmal täglich (`bin/yt-dlp -U`).
- HTTPS: Pterodactyl liefert kein TLS. Das README beschreibt einen Reverse-Proxy vor dem Allocation-Port, z. B. Caddy oder nginx, inklusive WebSocket-Weiterleitung. Das `Secure`-Flag der Cookies hängt vom Schema der öffentlichen URL ab (`https` → `Secure`).
- Release-Artefakte: `rusttogether` (statisches Binary) und `egg-rusttogether.json`. Ein Skript `scripts/build-release.sh` baut beides nach `dist/`.
- Die öffentliche URL muss als Redirect-URI in der Discord-Developer-Konsole eingetragen sein. Das README beschreibt die Schritte.
- Healthcheck-Endpunkt `/healthz`.
- Logging über `tracing`.

## 7. Tests

- Unit-Tests:
  - MP4- und WebM-Index-Parser, gegen echte Header-Fixtures (die ersten KB realer Streams im Repo).
  - MPD-Erzeugung (Snapshot).
  - Byte-Range-auf-Chunk-Abbildung.
  - Sync-Mathematik und SponsorBlock-Timer-Berechnung.
  - URL-/ID-Extraktion inklusive bösartiger Eingaben.
  - Namensgenerator und Namensregeln.
- Integrationstests:
  - WebSocket-Protokoll: zwei Clients, Befehle, Zustandsverteilung.
  - Proxy gegen einen lokalen Fake-Upstream, der Range-Requests beantwortet und 403 simulieren kann.
  - Proxy mit lokaler Datei als Quelle; Parser für den yt-dlp-Fortschritt.
- Manuelle Ende-zu-Ende-Prüfung mit echtem YouTube-Video in zwei Browsern, darunter einem Safari/iOS-Gerät, falls verfügbar.

## 8. Dem Builder überlassen

- Konkrete Crates, z. B. axum, tokio, sqlx/rusqlite, reqwest, rust-embed.
- Exaktes JSON-Nachrichtenformat und Modulstruktur.
- Visuelles Design, Wortlisten für Zufallsnamen.
- Konkrete Rate-Limit- und Timeout-Werte, soweit oben nicht festgelegt.

## 9. Bauentscheidungen (nicht vom Auftraggeber entschieden, korrigierbar)

- Livestreams in v1 ausgeschlossen: Sie bräuchten ein Live-Manifest statt eines statischen.
- Mitglieder-only- und altersbeschränkte Videos nur, wenn eine Cookie-Datei konfiguriert ist; sonst klare Fehlermeldung.
- Nicht berechtigte Discord-Nutzer dürfen als Gäste beitreten.
- Ersteller behält Verwaltungsrechte (rauswerfen, Link erneuern, löschen) trotz „alle steuern“.
- Kein globales Pausieren bei Pufferproblemen Einzelner, außer beim Videostart (max. 5 s).
- Manuelles Spulen in ein Segment verhindert den Skip dieses Segments.
- Standardwerte: max. 1080p, Cache 20 GB, Chunks 1 MiB, Read-ahead 2 Chunks.
- Thumbnails und Discord-Avatare werden geproxied (Anti-Ziel: kein Kontakt zu Google).
- Rauswerfen sperrt die Client-ID bis zur Link-Erneuerung; „Rauswerfen und Link erneuern“ als sicherer Weg.
- Medien-Token sofort widerrufbar (Widerrufsliste im Speicher).
- Leerer Raum pausiert.
- Ersteller, die die Berechtigung verlieren, behalten bestehende Räume.
- Download-Weg lädt je Codec-Familie eine Videospur, und zwar die bei maximaler Auflösung: VP9 oder AV1 als sparsame Spur, H.264 als kompatible. Dazu Opus und AAC. Keine volle Bitraten-Leiter, das spart Platte und Downloadzeit. Adaptive Bitrate entfällt für heruntergeladene Videos.
