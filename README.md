# rusttogether

Gemeinsam YouTube schauen – synchron, werbefrei und mit SponsorBlock.

- Der Server holt die Videos per **yt-dlp** und reicht sie als DASH-Stream an alle im Raum weiter. Jeder Browser wählt Codec und Qualität selbst; Daten, die einmal geladen wurden, liegen im gemeinsamen Cache und werden nicht noch einmal bei YouTube abgerufen.
- **Alle im Raum steuern**: Abspielen, Pause, Spulen, Warteschlange (auch Playlists), Verlauf. **YouTube-Suche** oben in der Leiste – Begriff eingeben oder Link einfügen.
- **Chat mit Profilbildern und 7TV-Emotes** (globale Emotes plus beliebige Emote-Sets, z. B. das deines Twitch-Kanals). Zeiten wie `1:23` oder `1:02:03` werden zu Knöpfen, die das Video für alle dorthin spulen. Optional **GIFs über KLIPY** (siehe Abschnitt 5). Wie in der Gästeliste siehst du das Discord-Profilbild oder ein automatisch erzeugtes Gästebild. Ereignisse wie „X ist beigetreten“ stehen getrennt davon im Tab **Log**.
- **Player** mit Zahnrad-Menü für die Auflösung. Ein Klick ins Bild startet oder pausiert das Video für alle. Ein Doppelklick wechselt ins Vollbild. Beim Verlassen des Raums oder beim Wechsel zur Startseite klingt dein Ton sanft aus. Die Bedienelemente blenden sich beim Abspielen nach kurzer Zeit aus. Die Zeitleiste zeigt **Kapitel** und beim Überfahren ein **Vorschaubild**. Im Zahnrad-Menü lassen sich **Untertitel** einschalten (echte Untertitel und YouTubes automatische Untertitel in der Originalsprache; die Wahl gilt nur für dich). Wo der Browser es kann, löst der Knopf neben dem Vollbild das Video als **Bild-in-Bild** heraus; in Firefox geht das über den Knopf, den Firefox selbst am Video anzeigt.
- **Emote-Reaktionen**: Ein Klick auf den Smiley im Player lässt ein Emote bei allen kurz übers Bild fliegen – auch im Vollbild.
- **Wer lädt noch?** Der Player zeigt „Warte auf Anna…“ bzw. „Anna puffert gerade“, im Tab „Gäste“ steht der Zustand jeder Person.
- **SponsorBlock** überspringt Sponsor-Abschnitte für alle gleichzeitig, mit „Rückgängig“. Kategorien stellt der Raumbesitzer ein.
- **Räume erstellen** dürfen standardmäßig nur freigeschaltete Personen, die **WatchMaster** (Login mit Discord). Unter **Admin** lässt sich das auf alle mit Discord-Login oder auf alle ohne Login erweitern. Ohne Login gehört der Raum dem Browser (Cookie `rt_guest`). Gehen die Browserdaten verloren, kann nur noch der Admin den Raum verwalten.
- **Räume finden**: Jeder Raum hat einen 6-stelligen **Joincode**, mit dem man auf der Startseite ohne Link beitritt. Wahlweise steht ein Raum in der **öffentlichen Raumliste** auf der Startseite und/oder hat ein **Passwort** (Argon2id-gehasht). Raumbesitzer und Admin brauchen das Passwort nicht. Nach 10 falschen Versuchen in 10 Minuten sperrt der Server die IP kurz.
- **Rauswerfen und Bannen** mit optionalem Grund, den die betroffene Person sieht. Ein Bann gilt für den Browser und, falls angemeldet, das Discord-Konto, übersteht Neustarts und lässt sich in den Raumeinstellungen wieder aufheben.
- **Räume teilen**: Ein Raum kann **für alle WatchMaster sichtbar** geschaltet werden; sie sehen ihn dann auf ihrer Startseite, verwalten kann ihn nur der Besitzer. **Gäste** geben einen Namen ein oder würfeln einen. Unter dem Namensfeld können sie sich optional mit Discord anmelden und kehren danach in denselben Raum zurück. Unter **Gäste** erscheinen Discord-Profilbilder oder farbige Gesichter passend zum Namen.
- Lässt sich ein Video nicht streamen, gibt es einen Knopf **„Herunterladen“** mit Fortschrittsbalken; danach läuft es aus der lokalen Datei.
- Unter **Admin** lassen sich WatchMaster und Löschfristen ohne Neustart verwalten. Standardmäßig räumt der Server ungenutzte Videos nach einer Stunde und leere Räume nach 30 Tagen auf.
- **Konsole im Log4J-Stil** (`[12:00:00] [Room/INFO]: …`), zusätzlich in `logs/latest.log`; ältere Logs werden gepackt.

Ein einzelnes, statisch gelinktes Linux-Binary (Weboberfläche eingebaut, SQLite eingebaut). Dazu braucht es nur `yt-dlp`, eine JavaScript-Laufzeit für yt-dlp (`deno`) und `ffmpeg` – das Pterodactyl-Egg installiert alle drei.

## 1. Discord-Anwendung anlegen

1. <https://discord.com/developers/applications> → **New Application**.
2. **OAuth2** → **Client ID** und **Client Secret** notieren.
3. **OAuth2 → Redirects**: `<RT_PUBLIC_URL>/auth/callback` eintragen, z. B. `https://kino.example.de/auth/callback`.
4. Nur das Discord-Konto `479277901171392532` hat Zugriff auf **Admin** und darf immer Räume erstellen. Die ID ist in `src/auth/session.rs` als `ADMIN_ID` festgelegt. Für eine andere Betreiberin oder einen anderen Betreiber vor dem Build anpassen.
5. Für zusätzliche WatchMaster kannst du diese Möglichkeiten kombinieren.
   - **Admin** – Discord-ID unter `/admin` eingeben oder ein kürzlich angemeldetes Konto auswählen. Die Änderung gilt sofort für bestehende Sitzungen. Bei bereits geöffneter Startseite einmal neu laden.
   - **Liste**: Discord-IDs in `RT_ALLOWED_USER_IDS` (Discord → Einstellungen → Erweitert → Entwicklermodus, dann Rechtsklick auf die Person → „ID kopieren“).
   - **Rolle**: `RT_GUILD_ID` (Server-ID) und `RT_ROLE_ID` (Rollen-ID). Beim Login wird dann zusätzlich die Berechtigung `guilds.members.read` abgefragt; die Rolle wird alle 10 Minuten neu geprüft.

Ein Bot ist nicht nötig.

## 2. Pterodactyl

1. **Egg importieren**: Admin → Nests → *Import Egg* → `dist/egg-rusttogether.json`.
2. **Server erstellen** mit diesem Egg. Eine Port-Zuweisung (Allocation) genügt; der Server lauscht automatisch auf `SERVER_PORT`.
3. **Variablen** ausfüllen – mindestens:
   - `RT_PUBLIC_URL` – die Adresse **genau so, wie sie im Browser steht** (Schema, Host, ggf. Port und Unterpfad). Sie wird für Einladungslinks, den Discord-Login und als Herkunftsprüfung (CSRF) verwendet; passt sie nicht, schlagen Anmeldung und Raumverwaltung fehl.
   - `RT_DISCORD_CLIENT_ID`, `RT_DISCORD_CLIENT_SECRET`
   - Optional sind `RT_ALLOWED_USER_IDS` und die Kombination aus `RT_GUILD_ID` und `RT_ROLE_ID`.
4. Die Installation lädt `yt-dlp`, `deno` und `ffmpeg` nach `bin/`.
5. **Binary hochladen**: `dist/rusttogether` per Dateimanager oder SFTP ins Hauptverzeichnis des Servers legen (neben `bin/`, `data/`, `cache/`). Ausführbar machen ist nicht nötig, das erledigt der Start.
6. **Starten**. Bei jedem Start aktualisiert sich yt-dlp selbst (`yt-dlp -U`), zusätzlich einmal täglich im laufenden Betrieb.

Ordner im Server:

| Pfad | Inhalt |
|------|--------|
| `rusttogether` | das hochgeladene Binary |
| `bin/` | yt-dlp, deno, ffmpeg (werden bei „Reinstall“ neu geladen) |
| `data/` | Datenbank (Räume, Warteschlangen, Sitzungen) und `secret.key` – **sichern** |
| `cache/` | Video-Cache, Downloads, Vorschaubilder (`thumbs/`, `storyboards/`) und Emotes, begrenzt durch `RT_CACHE_MAX_GB` und `RT_CACHE_TTL_MINUTES` – darf gelöscht werden |
| `logs/` | `latest.log` und gepackte ältere Logs (`2026-12-20-1.log.gz`) |

Für ein Update den Server stoppen, `data/` sichern, das neue Binary hochladen und starten. Beim Wechsel auf Datenbankschema 3 beginnt die Frist für bestehende Räume mit der Umstellung, da ältere Versionen keine Besuchszeiten erfasst haben.

## 3. Reverse Proxy (HTTPS)

Empfohlen ist ein Reverse Proxy mit HTTPS vor dem Pterodactyl-Port. WebSockets (`/ws/…`) müssen durchgereicht werden. Die Client-IP (`X-Forwarded-For`) wird nur für die Begrenzung von Beitritten genutzt.

**Caddy**

```caddy
kino.example.de {
    reverse_proxy 10.0.0.5:25565
}
```

**nginx**

```nginx
server {
    listen 443 ssl http2;
    server_name kino.example.de;
    # ssl_certificate …

    location / {
        proxy_pass http://10.0.0.5:25565;
        proxy_http_version 1.1;
        proxy_set_header Upgrade $http_upgrade;
        proxy_set_header Connection $connection_upgrade;
        proxy_set_header Host $host;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
        proxy_read_timeout 1h;
        proxy_buffering off;
    }
}

# im http-Block:
map $http_upgrade $connection_upgrade {
    default upgrade;
    ''      close;
}
```

Läuft die Seite unter einem **Unterpfad** (z. B. `https://example.de/kino/`), trägst du diesen in `RT_PUBLIC_URL` ein und lässt den Proxy das Präfix entfernen (nginx: `location /kino/ { proxy_pass http://10.0.0.5:25565/; … }`).

## 4. Wenn YouTube blockt

YouTube sperrt Rechenzentrums-IPs gelegentlich („Sign in to confirm you're not a bot“). Dann helfen:

- **Cookies**: Mit einem Browser-Add-on (z. B. „Get cookies.txt LOCALLY“) eine `cookies.txt` eines (Zweit-)Google-Kontos exportieren, ins Hauptverzeichnis hochladen und `RT_YTDLP_COOKIES=cookies.txt` setzen.
- **Andere Clients**: `RT_YTDLP_EXTRA_ARGS`, z. B. `--extractor-args "youtube:player_client=default,mweb"`.
- yt-dlp aktuell halten (passiert beim Start automatisch).

Videos, die YouTube nur noch über sein eigenes Protokoll ausliefert, zeigen „Dieses Video kann gerade nicht gestreamt werden“ und den Knopf **Herunterladen**.

## 5. Emotes, GIFs, Aufräumen, Logs

**7TV-Emotes**: Die globalen 7TV-Emotes sind immer dabei. Weitere Sets fügst du unter **Admin → 7TV-Emotes** ohne Neustart hinzu: Link eines 7TV-Profils (`https://7tv.app/users/<ID>`, folgt immer dem gerade aktiven Set dieser Person) oder eines Emote-Sets einfügen, höchstens 20 Einträge. Fest eingestellte Sets trägst du in `RT_7TV_EMOTE_SETS` ein, durch Komma getrennt. Die ID eines Sets findest du auf <https://7tv.app>: Kanal oder Set öffnen, die Adresse lautet dann `https://7tv.app/emote-sets/<ID>`. Gibt es einen Namen in mehreren Sets, gewinnt das zuerst genannte Set, danach die globalen. Der Server lädt die Listen alle 6 Stunden neu und speichert die Bilder in `cache/emotes/`; die Browser laden Emotes nur über den Server, nicht direkt bei 7TV. Im Chat ergänzt die Tab-Taste Emote-Namen, der Smiley-Knopf öffnet die Auswahl. Twitch-eigene Emotes sind nicht dabei – dafür bräuchte es Twitch-API-Schlüssel.

**GIFs (KLIPY)**: Unter **Admin → GIFs im Chat** den App-Key aus dem KLIPY-Partnerbereich eintragen; leer schaltet GIFs aus. KLIPYs Bedingungen verbieten einen Proxy über den eigenen Server. Deshalb fragt der **Browser** KLIPY direkt (`api.klipy.com`, Bilder von `*.klipy.com`), der Schlüssel steht sichtbar in der Seite, und die Content-Security-Policy öffnet diese Adressen nur, solange ein Schlüssel eingetragen ist. KLIPY sieht dabei IP-Adresse und Suchbegriffe; darüber informiert der **Datenschutz**-Knopf im Footer und in der GIF-Auswahl. Ein Testschlüssel schafft 100 Anfragen pro Stunde. Der Server lässt im Chat nur GIF-Adressen von `https://…klipy.com` zu.

**Untertitel** holt der Server bei YouTube und speichert sie in `cache/subs/`; sie werden wie Vorschaubilder nach `RT_CACHE_TTL_MINUTES` gelöscht.

**Aufräumen**: Jede Minute löscht der Server Videos (gestreamte Abschnitte und Downloads) und Vorschaubilder (auch die der Zeitleiste), die länger als `RT_CACHE_TTL_MINUTES` (Standard 60) niemand angesehen hat. Das Video, das in einem Raum mit Leuten gerade läuft, bleibt. Wird ein gelöschtes Video wieder abgespielt, lädt der Server es neu von YouTube. Bei `0` bleibt nur die Größenbegrenzung durch `RT_CACHE_MAX_GB`.

Beim Start und danach stündlich sucht der Server nach leeren Räumen, die länger als `RT_ROOM_IDLE_DAYS` (Standard 30) ungenutzt sind. Die Frist beginnt bei der Erstellung und erneut, wenn die letzte Person geht. **Die Löschung entfernt auch den Einladungslink, die Warteschlange und den Verlauf.** Mit `0` bleiben Räume dauerhaft erhalten.

Unter **Admin → Automatisch aufräumen** lassen sich die Fristen unabhängig voneinander ändern (Videos bis 10.080 Minuten, Räume bis 365 Tage). Jede dort geänderte Frist wird in SQLite gespeichert und hat auch nach dem Neustart Vorrang vor dem entsprechenden Wert aus der Serverkonfiguration.

**Logs**: Die Konsole zeigt Zeilen wie

```
[20:15:03] [Server/INFO]: rusttogether listening on 0.0.0.0:25565
[20:15:41] [Room/INFO]: [Filmabend] Anna ist beigetreten
[20:16:02] [Chat/INFO]: [Filmabend] <Anna> moin
[20:17:10] [yt-dlp/WARN]: …
```

In Pterodactyl und im Terminal sind die Uhrzeiten grau und die Quellen farblich markiert, etwa **Server** in Cyan, **Room** in Blau und **Chat** in Magenta. **INFO** erscheint grün. Bei Warnungen ist auch der Meldungstext gelb, bei Fehlern rot. Mit `NO_COLOR=1` schaltest du die Farben aus.

Dieselben Zeilen landen ohne Farben in `logs/latest.log`. Beim Start wird die alte `latest.log` zu `logs/<Datum>-<n>.log.gz` gepackt. Archive älter als `RT_LOG_KEEP_DAYS` werden gelöscht. Chatnachrichten schreibt der Server nur mit, solange `RT_LOG_CHAT` an ist.

## 6. Alle Einstellungen

Alle Werte kommen aus Umgebungsvariablen (im Egg: Variablen). Optional zusätzlich eine TOML-Datei über `RT_CONFIG=pfad` oder `--config pfad`; Schlüssel ohne `RT_`-Präfix in Kleinbuchstaben (`public_url = "…"`), Umgebungsvariablen haben Vorrang. Leere Werte zählen als nicht gesetzt.

| Variable | Standard | Bedeutung |
|----------|----------|-----------|
| `RT_PUBLIC_URL` | – (Pflicht) | Öffentliche Adresse, exakt wie im Browser |
| `RT_DISCORD_CLIENT_ID` | – | Client-ID der Discord-Anwendung |
| `RT_DISCORD_CLIENT_SECRET` | – | Client-Secret der Discord-Anwendung |
| `RT_ALLOWED_USER_IDS` | leer | Discord-IDs mit Erstell-Recht, durch Komma/Leerzeichen getrennt |
| `RT_GUILD_ID`, `RT_ROLE_ID` | leer | Alternativ: Rolle auf einem Discord-Server |
| `RT_BIND` | `0.0.0.0:$SERVER_PORT` (sonst `:8080`) | Adresse, auf der der Server lauscht |
| `RT_CACHE_MAX_GB` | `20` | Maximale Cache-Größe in GB |
| `RT_ROOM_IDLE_DAYS` | `30` | Leere Räume nach so vielen Tagen ohne Besuch löschen (`0` = nie) |
| `RT_CACHE_TTL_MINUTES` | `60` | Videos und Vorschaubilder löschen, die so lange niemand angesehen hat (`0` = nie) |
| `RT_MAX_HEIGHT` | `1080` | Höchste angebotene Auflösung |
| `RT_SPONSORBLOCK_CATEGORIES` | `sponsor,selfpromo,interaction` | Standard-Kategorien neuer Räume |
| `RT_YTDLP_COOKIES` | leer | Pfad zu einer `cookies.txt` |
| `RT_YTDLP_EXTRA_ARGS` | leer | Zusätzliche yt-dlp-Argumente |
| `RT_SECRET` | leer (→ `data/secret.key`) | Schlüssel für Medien-Tokens |
| `RT_YTDLP` | `bin/yt-dlp` | Pfad zu yt-dlp |
| `RT_JS_RUNTIME` | `deno:bin/deno` | JS-Laufzeit für yt-dlp (`--js-runtimes`), z. B. `node` |
| `RT_FFMPEG` | `bin/ffmpeg` | Pfad zu ffmpeg (nur für Downloads) |
| `RT_DATA_DIR` | `data` | Datenbank und Schlüssel |
| `RT_CACHE_DIR` | `cache` | Video-Cache und Downloads |
| `RT_SPONSORBLOCK_API` | `https://sponsor.ajay.app` | SponsorBlock-Server |
| `RT_EMOTES` | `true` | 7TV-Emotes im Chat |
| `RT_7TV_EMOTE_SETS` | leer | Weitere 7TV-Emote-Set-IDs, durch Komma getrennt |
| `RT_7TV_API`, `RT_7TV_CDN` | `https://7tv.io/v3`, `https://cdn.7tv.app` | 7TV-Server |
| `RUST_LOG` | `info` | Log-Level, z. B. `info,rusttogether::room=debug` |
| `RT_LOG_DIR` | `logs` | Ordner für `latest.log` und Archive |
| `RT_LOG_KEEP_DAYS` | `14` | Gepackte Logs so viele Tage behalten (`0` = immer) |
| `RT_LOG_CHAT` | `true` | Chatnachrichten ins Log schreiben |

## 7. Bedienung

Beim Wechsel zwischen Startseite, Raum und Verwaltung schließt und öffnet sich ein Theatervorhang. Die Seite bleibt geladen, auch beim erneuten Beitritt. Bei reduzierter Bewegung im Betriebssystem entfällt die Animation. Die Anmeldung über Discord führt weiterhin zu Discord und zurück.

- **Startseite** (`/`): Räume erstellen (je nach Admin-Einstellung mit oder ohne Login), eigene Räume verwalten (Link kopieren oder erneuern, Joincode kopieren oder erneuern, Passwort setzen oder entfernen, öffentlich listen, löschen), mit **Joincode beitreten** und die **öffentlichen Räume**. Unten im Footer steht der **Datenschutz**-Hinweis.
- **Admin** (`/admin`) – wer Räume erstellen darf, WatchMaster hinzufügen, Notizen bearbeiten und Freigaben entfernen, 7TV-Emotes, KLIPY-Schlüssel, Löschfristen. Wer eine Freigabe verliert, behält bestehende Räume. Rechte aus der Serverkonfiguration oder Discord-Rolle gelten unabhängig davon weiter. Im Raum öffnet der Schild-Knopf die Verwaltung als Dialog. Video und Chat bleiben verbunden. Unter **Gäste** markiert ein grünes Admin-Abzeichen das angemeldete Admin-Konto. Die Krone zeigt weiterhin den Raumbesitzer.
- **Raum** (`/r/<link>`): oben suchen oder einen YouTube-Link bzw. eine Playlist einfügen, Treffer mit **Einreihen** in die Liste legen. Rechts die Tabs Liste, Chat, Log, Gäste, Verlauf. Tastatur: Leertaste (Pause), ←/→ (±5 s), `f` (Vollbild), `p` (Bild-in-Bild), `m` (stumm), `/` (Suche). Lautstärke und Auflösung (Zahnrad im Player) gelten nur für dich.
- **Einreihen** ist wieder möglich, sobald der letzte Eintrag für das Video aus der Warteschlange in die Wiedergabe wechselt oder entfernt wird. Die Suchergebnisse bleiben dabei offen.
- **Raumbesitzer**: Einstellungen (Regler-Symbol: Einladungslink, Joincode, öffentliche Liste, Sichtbarkeit für andere WatchMaster, Passwort, Bannliste mit **Entbannen**, SponsorBlock-Kategorien). Unter **Gäste** wirft der Knopf neben einer Person sie raus, mit optionalem Grund und wahlweise als Bann. Der Admin kann das in jedem Raum. Ein neuer Einladungslink geht über **Link erneuern**; wer im Raum bleibt, bekommt ihn automatisch.
- **Bei einem Serverneustart** schließt sich auf bereits geöffneten Seiten der Vorhang. Lass die Seite offen. Sobald der Server wieder erreichbar ist, kehrst du automatisch zur bisherigen Ansicht zurück. Im Raum bleiben Tab und Chatentwurf erhalten. Videos stehen nach einem Neustart an der zuletzt gespeicherten Position auf Pause.
- Auf der Server-Konsole legt `./rusttogether create-room --owner <discord-id> --name "Filmabend"` einen Raum an und gibt den Einladungslink aus.

## 8. Entwicklung

```sh
cargo test                    # Rust-Tests
node --test web/tests/        # Tests des Browser-Codes (Sync, Chat, Oberfläche)
cargo clippy --all-targets -- -D warnings

# lokal starten (yt-dlp und ffmpeg aus dem System, node als JS-Laufzeit)
RT_PUBLIC_URL=http://localhost:8080 RT_JS_RUNTIME=node RT_YTDLP=$(which yt-dlp) RT_FFMPEG=$(which ffmpeg) \
RT_DISCORD_CLIENT_ID=x RT_DISCORD_CLIENT_SECRET=x cargo run -- serve
cargo run -- create-room --owner 1 --name Test   # gleiche Variablen; gibt den Einladungslink aus

scripts/build-release.sh      # statisches Binary + Egg nach dist/ (braucht cargo-zigbuild und zig)
python3 -I egg/build-egg.py   # Egg aus egg/install.sh neu erzeugen
python3 -I scripts/build-icons.py <@phosphor-icons/core>/assets   # web/js/icons.js neu erzeugen
```

Aufbau: `src/media/` (yt-dlp-Auflösung, Index-Probing, DASH-Manifest, Chunk-Cache, Download-Weg), `src/room/` (Raum-Actor, WebSocket-Protokoll, Sync- und Skip-Logik), `src/auth/` (Discord-OAuth, Sitzungen), `src/web.rs` (REST-API, Seiten), `src/emotes.rs` (7TV), `src/logging.rs` (Konsole und Logdateien), `web/` (Oberfläche). Fremdes in `web/vendor/` umfasst shaka-player (Apache-2.0), Three.js (MIT), die Schrift Fredoka (OFL-1.1) und Phosphor Icons (MIT, als `web/js/icons.js`).
