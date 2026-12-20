# rusttogether

Gemeinsam YouTube schauen – synchron, werbefrei und mit SponsorBlock.

- Der Server holt die Videos per **yt-dlp** und reicht sie als DASH-Stream an alle im Raum weiter. Jeder Browser wählt Codec und Qualität selbst; Daten, die einmal geladen wurden, liegen im gemeinsamen Cache und werden nicht noch einmal bei YouTube abgerufen.
- **Alle im Raum steuern**: Abspielen, Pause, Spulen, Warteschlange (auch Playlists), Verlauf, Chat.
- **SponsorBlock** überspringt Sponsor-Abschnitte für alle gleichzeitig, mit „Rückgängig“. Kategorien stellt der Raumbesitzer ein.
- **Räume erstellen** dürfen nur freigeschaltete Personen (Login mit Discord). **Gäste** kommen über den Einladungslink, geben einen Namen ein oder würfeln einen.
- Lässt sich ein Video nicht streamen, gibt es einen Knopf **„Herunterladen“** mit Fortschrittsbalken; danach läuft es aus der lokalen Datei.

Ein einzelnes, statisch gelinktes Linux-Binary (Weboberfläche eingebaut, SQLite eingebaut). Dazu braucht es nur `yt-dlp`, eine JavaScript-Laufzeit für yt-dlp (`deno`) und `ffmpeg` – das Pterodactyl-Egg installiert alle drei.

## 1. Discord-Anwendung anlegen

1. <https://discord.com/developers/applications> → **New Application**.
2. **OAuth2** → **Client ID** und **Client Secret** notieren.
3. **OAuth2 → Redirects**: `<RT_PUBLIC_URL>/auth/callback` eintragen, z. B. `https://kino.example.de/auth/callback`.
4. Wer Räume erstellen darf, legst du über eine der beiden Arten fest (oder beide):
   - **Liste**: Discord-IDs in `RT_ALLOWED_USER_IDS` (Discord → Einstellungen → Erweitert → Entwicklermodus, dann Rechtsklick auf die Person → „ID kopieren“).
   - **Rolle**: `RT_GUILD_ID` (Server-ID) und `RT_ROLE_ID` (Rollen-ID). Beim Login wird dann zusätzlich die Berechtigung `guilds.members.read` abgefragt; die Rolle wird alle 10 Minuten neu geprüft.

Ein Bot ist nicht nötig.

## 2. Pterodactyl

1. **Egg importieren**: Admin → Nests → *Import Egg* → `dist/egg-rusttogether.json`.
2. **Server erstellen** mit diesem Egg. Eine Port-Zuweisung (Allocation) genügt; der Server lauscht automatisch auf `SERVER_PORT`.
3. **Variablen** ausfüllen – mindestens:
   - `RT_PUBLIC_URL` – die Adresse **genau so, wie sie im Browser steht** (Schema, Host, ggf. Port und Unterpfad). Sie wird für Einladungslinks, den Discord-Login und als Herkunftsprüfung (CSRF) verwendet; passt sie nicht, schlagen Anmeldung und Raumverwaltung fehl.
   - `RT_DISCORD_CLIENT_ID`, `RT_DISCORD_CLIENT_SECRET`
   - `RT_ALLOWED_USER_IDS` und/oder `RT_GUILD_ID` + `RT_ROLE_ID`
4. Die Installation lädt `yt-dlp`, `deno` und `ffmpeg` nach `bin/`.
5. **Binary hochladen**: `dist/rusttogether` per Dateimanager oder SFTP ins Hauptverzeichnis des Servers legen (neben `bin/`, `data/`, `cache/`). Ausführbar machen ist nicht nötig, das erledigt der Start.
6. **Starten**. Bei jedem Start aktualisiert sich yt-dlp selbst (`yt-dlp -U`), zusätzlich einmal täglich im laufenden Betrieb.

Ordner im Server:

| Pfad | Inhalt |
|------|--------|
| `rusttogether` | das hochgeladene Binary |
| `bin/` | yt-dlp, deno, ffmpeg (werden bei „Reinstall“ neu geladen) |
| `data/` | Datenbank (Räume, Warteschlangen, Sitzungen) und `secret.key` – **sichern** |
| `cache/` | Video-Cache und Downloads, begrenzt durch `RT_CACHE_MAX_GB` – darf gelöscht werden |

Ein Update von rusttogether: Server stoppen, neues Binary hochladen, starten. Räume und Links bleiben erhalten.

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

## 5. Alle Einstellungen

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
| `RUST_LOG` | `info` | Log-Level |

## 6. Bedienung

- **Startseite** (`/`): „Mit Discord anmelden“. Wer freigeschaltet ist, sieht die eigenen Räume: erstellen, Link kopieren, Link erneuern (der alte wird ungültig), löschen.
- **Raum** (`/r/<link>`): YouTube-Link oder Playlist einfügen. Tastatur: Leertaste (Pause), ←/→ (±5 s), `f` (Vollbild), `m` (stumm). Lautstärke und Qualität gelten nur für dich.
- **Raumbesitzer** (per Discord angemeldet): ⚙ Einstellungen (SponsorBlock-Kategorien, Einladungslink), Personen rauswerfen – wahlweise mit neuem Link. Wer im Raum bleibt, bekommt den neuen Link automatisch.
- Für Admins ohne Weboberfläche: `./rusttogether create-room --owner <discord-id> --name "Filmabend"` gibt den Einladungslink aus.

## 7. Entwicklung

```sh
cargo test                    # Rust-Tests
node --test web/tests/        # Tests der Sync-Logik im Browser-Code
cargo clippy --all-targets -- -D warnings

# lokal starten (yt-dlp und ffmpeg aus dem System, node als JS-Laufzeit)
RT_PUBLIC_URL=http://localhost:8080 RT_JS_RUNTIME=node RT_YTDLP=$(which yt-dlp) RT_FFMPEG=$(which ffmpeg) \
RT_DISCORD_CLIENT_ID=x RT_DISCORD_CLIENT_SECRET=x cargo run -- serve
cargo run -- create-room --owner 1 --name Test   # gleiche Variablen; gibt den Einladungslink aus

scripts/build-release.sh      # statisches Binary + Egg nach dist/ (braucht cargo-zigbuild und zig)
python3 -I egg/build-egg.py   # Egg aus egg/install.sh neu erzeugen
```

Aufbau: `src/media/` (yt-dlp-Auflösung, Index-Probing, DASH-Manifest, Chunk-Cache, Download-Weg), `src/room/` (Raum-Actor, WebSocket-Protokoll, Sync- und Skip-Logik), `src/auth/` (Discord-OAuth, Sitzungen), `src/web.rs` (REST-API, Seiten), `web/` (Oberfläche, shaka-player in `web/vendor/`, Apache-2.0).
