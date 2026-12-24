"""Generates egg/egg-rusttogether.json (Pterodactyl PTDL_v2) from egg/install.sh.

Run: python3 -I egg/build-egg.py
"""
import json
import pathlib

HERE = pathlib.Path(__file__).resolve().parent

# Updates rusttogether from GitHub Releases when AUTO_UPDATE is on (or when the program is missing),
# then updates yt-dlp and starts. A failed update keeps the installed version.
STARTUP = (
    'U=https://github.com/wildesPepega/rusttogether/releases; V="${RUSTTOGETHER_VERSION:-latest}"; '
    'if [ "$V" = latest ]; then V=$(curl -fsSIL -o /dev/null -w "%{url_effective}" $U/latest 2>/dev/null | sed "s#.*/##"); fi; '
    'case "$V" in v[0-9]*) ;; *) V="";; esac; '
    'H=""; [ -x ./rusttogether ] && H=v$(./rusttogether --version | cut -d" " -f2); '
    'if [ -n "$V" ] && [ "$V" != "$H" ] && { [ "$AUTO_UPDATE" = true ] || [ -z "$H" ]; }; then '
    'echo "Lade rusttogether $V ..."; '
    'if curl -fsSL --retry 3 -o rusttogether.new $U/download/$V/rusttogether-linux-x86_64 && chmod 755 rusttogether.new; '
    'then mv -f rusttogether.new rusttogether; else rm -f rusttogether.new; echo "Update fehlgeschlagen, starte die vorhandene Version."; fi; fi; '
    'if [ ! -x ./rusttogether ]; then echo "rusttogether fehlt und konnte nicht geladen werden. Server neu installieren (Reinstall)."; exit 1; fi; '
    'chmod +x ./bin/* 2>/dev/null; ./bin/yt-dlp -U || true; '
    'exec ./rusttogether serve'
)


def var(name, env, description, default="", rules="nullable|string", viewable=True, editable=True):
    return {
        "name": name,
        "description": description,
        "env_variable": env,
        "default_value": default,
        "user_viewable": viewable,
        "user_editable": editable,
        "rules": rules,
        "field_type": "text",
    }


VARIABLES = [
    var("Version", "RUSTTOGETHER_VERSION",
        "Welche Version von rusttogether installiert wird: latest (neueste) oder ein Release wie v0.2.0.",
        "latest", "required|string|max:32"),
    var("Automatisch aktualisieren", "AUTO_UPDATE",
        "Bei jedem Start die gewählte Version von GitHub laden, falls eine neuere vorliegt (true/false).",
        "true", "required|in:true,false"),
    var("Öffentliche URL", "RT_PUBLIC_URL",
        "Adresse, unter der die Seite im Browser erreichbar ist, z. B. https://kino.example.de. "
        "Muss exakt der Browser-Adresse entsprechen (für Discord-Login, Einladungslinks und Cookies).",
        "", "required|url"),
    var("Discord Client ID", "RT_DISCORD_CLIENT_ID",
        "Optional: Client ID der Discord-Anwendung (Developer Portal → OAuth2). Leer lassen, um sie bei der "
        "Einrichtung im Browser einzugeben.", "", "nullable|string|max:64"),
    var("Discord Client Secret", "RT_DISCORD_CLIENT_SECRET",
        "Optional: Client Secret der Discord-Anwendung. Leer lassen, um es bei der Einrichtung im Browser einzugeben. "
        "Für Unternutzer nicht sichtbar.", "", "nullable|string|max:128",
        viewable=False, editable=False),
    var("Erlaubte Discord-IDs", "RT_ALLOWED_USER_IDS",
        "Discord-User-IDs, die Räume erstellen dürfen, durch Komma getrennt.", "", "nullable|string|max:2000"),
    var("Discord-Server-ID", "RT_GUILD_ID",
        "Optional: Server (Guild), dessen Rolle zum Erstellen berechtigt.", "", "nullable|numeric"),
    var("Discord-Rollen-ID", "RT_ROLE_ID",
        "Optional: Rolle auf diesem Server, die zum Erstellen berechtigt.", "", "nullable|numeric"),
    var("Cache-Größe (GB)", "RT_CACHE_MAX_GB",
        "Maximale Größe des Video-Caches in GB.", "20", "required|integer|min:1"),
    var("Maximale Auflösung", "RT_MAX_HEIGHT",
        "Höchste Videoauflösung (Zeilen).", "1080", "required|in:480,720,1080,1440,2160"),
    var("Leere Räume löschen nach (Tagen)", "RT_ROOM_IDLE_DAYS",
        "Standard vor der ersten Änderung unter /admin. Löscht ungenutzte Räume samt Link, Warteschlange "
        "und Verlauf nach dem letzten Besuch. 0 deaktiviert die Frist.",
        "30", "required|integer|min:0|max:365"),
    var("Videos löschen nach (Minuten)", "RT_CACHE_TTL_MINUTES",
        "Standard vor der ersten Änderung unter /admin. "
        "Zwischengespeicherte und heruntergeladene Videos samt Vorschaubildern, die so lange niemand angesehen hat, "
        "werden gelöscht. Was gerade in einem Raum läuft, bleibt. 0 = nie (dann begrenzt nur die Cache-Größe).",
        "60", "required|integer|min:0|max:525600"),
    var("SponsorBlock-Kategorien", "RT_SPONSORBLOCK_CATEGORIES",
        "Standard-Kategorien für neue Räume, durch Komma getrennt. Möglich: sponsor, selfpromo, interaction, "
        "intro, outro, preview, filler, music_offtopic.",
        "sponsor,selfpromo,interaction", "nullable|string|max:200"),
    var("yt-dlp-Cookie-Datei", "RT_YTDLP_COOKIES",
        "Optional: Pfad zu einer cookies.txt (relativ zum Hauptverzeichnis), falls YouTube den Server als Bot blockiert.",
        "", "nullable|string|max:255"),
    var("Zusätzliche yt-dlp-Argumente", "RT_YTDLP_EXTRA_ARGS",
        "Optional: weitere Argumente für yt-dlp, z. B. --extractor-args \"youtube:player_client=default\".",
        "", "nullable|string|max:500"),
    var("7TV-Emotes", "RT_EMOTES",
        "7TV-Emotes im Chat anzeigen (true/false). Die globalen 7TV-Emotes sind immer dabei.",
        "true", "required|in:true,false"),
    var("7TV-Emote-Sets", "RT_7TV_EMOTE_SETS",
        "Optional: IDs weiterer 7TV-Emote-Sets, z. B. das Set eines Twitch-Kanals, durch Komma getrennt. "
        "Die ID steht in der Adresse des Sets auf 7tv.app: https://7tv.app/emote-sets/<ID>.",
        "", "nullable|string|max:500"),
    var("HMAC-Secret", "RT_SECRET",
        "Optional: Schlüssel für Medien-Tokens. Leer lassen: wird beim ersten Start erzeugt und in data/ gespeichert.",
        "", "nullable|string|max:256", viewable=False, editable=False),
    var("Log-Level", "RUST_LOG",
        "Ausführlichkeit der Logs: error, warn, info, debug.", "info", "required|string|max:200"),
    var("Chat ins Log schreiben", "RT_LOG_CHAT",
        "Chatnachrichten in der Konsole und in logs/latest.log mitschreiben (true/false).",
        "true", "required|in:true,false"),
    var("Log-Archive behalten (Tage)", "RT_LOG_KEEP_DAYS",
        "Alte Logs werden beim Start als logs/JJJJ-MM-TT-N.log.gz gepackt und nach so vielen Tagen gelöscht. 0 = nie löschen.",
        "14", "required|integer|min:0|max:3650"),
]

LIMITS = [
    ("JOIN", "Raumbeitritte", "pro Minute und IP", 20),
    ("PASSWORD", "Falsche Raumpasswörter", "pro 10 Minuten und IP", 10),
    ("CODE", "Joincode-Eingaben", "pro Minute und IP", 20),
    ("GUEST_ROOMS", "Neue Räume ohne Login", "pro Stunde und IP", 5),
    ("SEARCH", "YouTube-Suchen", "pro Minute und Gast", 10),
    ("ADD", "Videos und Links einreihen", "pro Minute und IP", 30),
    ("COMMANDS", "Befehle im Raum", "pro Sekunde und Gast", 10),
    ("CHAT", "Chatnachrichten", "pro 5 Sekunden und Gast", 5),
    ("REACTIONS", "Reaktionen", "pro 3 Sekunden und Gast", 5),
    ("LOOKUPS", "yt-dlp-Abfragen", "gleichzeitig", 4),
    ("DOWNLOADS", "Video-Downloads", "gleichzeitig", 2),
]
for key, title, unit, default in LIMITS:
    low, high = (1, 64) if unit == "gleichzeitig" else (0, 10000)
    VARIABLES.append(var(f"Limit: {title}", f"RT_LIMIT_{key}",
        f"Optional: {title} {unit}, {low} bis {high}{'' if low else ' (0 = aus)'}. Leer lassen: einstellbar unter /admin "
        f"(Standard {default}). Eine Zahl hier gilt fest und ist dort gesperrt.",
        "", f"nullable|integer|min:{low}|max:{high}"))
VARIABLES.append(var("Vertrauenswürdige Proxys", "RT_TRUSTED_PROXIES",
    "Reverse-Proxys, deren X-Forwarded-For für die Limits zählt: private (dieser Rechner und private Netze), none, "
    "IPs oder Netze, durch Komma getrennt. Kommt dein Proxy von einer öffentlichen IP, trag sie hier ein: private,203.0.113.7",
    "private", "nullable|string|max:1000"))
VARIABLES.append(var("cloudflared-Tunnel", "RT_CLOUDFLARED",
    "Optional: true, wenn der Server nur über einen cloudflared-Tunnel erreichbar ist. Die Besucher-IP für die Limits "
    "kommt dann von Cloudflare. Leer lassen: einstellbar unter /admin. Ein Wert hier gilt fest und ist dort gesperrt.",
    "", "nullable|in:true,false"))

egg = {
    "_comment": "DO NOT EDIT: FILE GENERATED AUTOMATICALLY BY PTERODACTYL PANEL - PTERODACTYL.IO",
    "meta": {
        "version": "PTDL_v2",
        "update_url": "https://raw.githubusercontent.com/wildesPepega/rusttogether/main/egg/egg-rusttogether.json",
    },
    "exported_at": "2026-12-20T00:00:00+00:00",
    "name": "rusttogether",
    "author": "rusttogether@example.com",
    "description": "Gemeinsam YouTube schauen: werbefrei per yt-dlp, synchron, mit SponsorBlock und Discord-Login. "
                   "Die Installation lädt alles selbst (rusttogether, yt-dlp, deno, ffmpeg). "
                   "Quellcode: https://github.com/wildesPepega/rusttogether",
    "features": None,
    "docker_images": {"Debian": "ghcr.io/parkervcp/yolks:debian"},
    "file_denylist": [],
    "startup": STARTUP,
    "config": {
        "files": "{}",
        "startup": json.dumps({"done": "rusttogether listening on"}),
        "logs": "{}",
        "stop": "^C",
    },
    "scripts": {
        "installation": {
            "script": (HERE / "install.sh").read_text(),
            "container": "ghcr.io/parkervcp/installers:debian",
            "entrypoint": "bash",
        }
    },
    "variables": VARIABLES,
}

(HERE / "egg-rusttogether.json").write_text(json.dumps(egg, indent=4, ensure_ascii=False) + "\n")
print("egg/egg-rusttogether.json geschrieben")
