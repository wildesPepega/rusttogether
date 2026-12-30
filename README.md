# rusttogether

A self-hosted server for watching YouTube together: one shared, synchronized player per room, a chat, a shared queue and SponsorBlock, without YouTube ads.

> **The whole user interface is in German.** Buttons, messages, the setup wizard, the admin page and the server console are German. This README is in English.

It is a single Linux binary with the web interface and SQLite built in. It runs natively on any Linux machine, as a container, on Kubernetes or as a [Pterodactyl](https://pterodactyl.io) server.

## Contents

1. [Features](#features)
2. [How it works](#how-it-works)
3. [Requirements](#requirements)
4. [Quick start (Linux, without Pterodactyl)](#quick-start-linux-without-pterodactyl)
5. [Running on Pterodactyl](#running-on-pterodactyl)
6. [Running with Docker](#running-with-docker)
7. [Running on Kubernetes (Helm)](#running-on-kubernetes-helm)
8. [First start: the setup](#first-start-the-setup)
9. [Configuration](#configuration)
10. [Discord application and room permissions](#discord-application-and-room-permissions)
11. [Reverse proxy (HTTPS)](#reverse-proxy-https)
12. [When YouTube blocks the server](#when-youtube-blocks-the-server)
13. [Emotes, GIFs and subtitles](#emotes-gifs-and-subtitles)
14. [Jellyfin](#jellyfin)
15. [Housekeeping and logs](#housekeeping-and-logs)
16. [Files and folders](#files-and-folders)
17. [Commands](#commands)
18. [Updating](#updating)
19. [Privacy and third-party services](#privacy-and-third-party-services)
20. [Development](#development)

## Features

- **Synchronized playback.** Everyone in a room can play, pause, seek and skip. After a seek the room waits until everyone has loaded, for 5 seconds at most. The player shows who is still loading or buffering.
- **Search and queue.** Search YouTube from the top bar or paste a link (videos and playlists). The room keeps a queue and a history.
- **SponsorBlock.** Sponsor segments are skipped for everyone at once, with an undo button. The room owner picks the categories.
- **Player.** Quality menu, chapters, preview thumbnails on the timeline, subtitles (including YouTube's automatic ones), picture-in-picture, fullscreen and flying emote reactions.
- **Chat.** Profile pictures, [7TV](https://7tv.app) emotes (global emotes plus any emote sets) and optional GIFs via [KLIPY](https://klipy.com). Timestamps like `1:23` become buttons that seek the video for everyone.
- **Rooms.** Every room has an invite link and a 6-character join code. Rooms can be listed publicly, protected with a password (Argon2id) or shared with other room creators.
- **Moderation.** The owner (and the admin) can kick or ban people, with an optional reason. Bans cover the browser and, if logged in, the Discord account.
- **Guests need no account.** They type or roll a name. Creating rooms needs a Discord login by default; the admin can change that.
- **Admin page** (`/admin`). Manage who may create rooms, emote sets, GIFs, YouTube cookies, cleanup times and the site name without a restart.
- **Your own name.** Optionally replace "rusttogether" in the logo, the window title and the footer with a name of your choice.
- **Seasonal events.** Snow at Christmas, lights in Advent, a New Year countdown with fireworks, hidden Easter eggs and more. Admins switch and try them on the admin page, every visitor can turn them off in the footer.
- **Jellyfin (admins).** Connect a Jellyfin server on the admin page. Admins then browse and search its movies and series in the room and add them to the queue; everyone in the room watches.
- **Shorts.** Scroll through YouTube Shorts together: one click below the player, then swipe, scroll or use the arrow keys, and everyone sees the next one. Pick a hashtag (`#cats`) or a channel (`@name`). The normal video waits and goes on afterwards.
- **Fallback download.** If a video cannot be streamed, a download button fetches it to the server first.
- **Console in Log4j style** (`[12:00:00] [Room/INFO]: …`), also written to `logs/latest.log`.

## How it works

- The server resolves videos with **yt-dlp** and serves them to the browsers as a **DASH stream** through its own cache. Each browser picks codec and quality itself. Parts that one person loaded are not fetched from YouTube again.
- Rooms are actors on the server. Browsers talk to them over a WebSocket (`/ws/…`); the server is the clock everyone follows.
- **Discord OAuth2** is the only login. No bot is needed.
- State lives in **SQLite** (`data/rusttogether.db`): rooms, queues, sessions, bans and the admin settings.

Helper programs the server calls:

| Program | Used for | Required |
|---------|----------|----------|
| `yt-dlp` | Finding and loading videos, search, subtitles | yes |
| `deno` or `node` | JavaScript runtime that yt-dlp needs for YouTube | yes |
| `ffmpeg` | The fallback download only | recommended |

## Requirements

- Linux. The release binary (x86_64) is static (musl) and needs no libraries. On other architectures such as aarch64, build from source; `install-tools.sh` supports x86_64 and aarch64.
- `yt-dlp`, `deno` (or `node`) and `ffmpeg`. `install-tools.sh` downloads all three into `bin/` without root, and the Pterodactyl egg does the same. The container image contains them.
- A Discord application (free, takes two minutes, see [below](#discord-application-and-room-permissions)).
- For use beyond your own machine: a domain or public IP, ideally behind a [reverse proxy with HTTPS](#reverse-proxy-https).

## Quick start (Linux, without Pterodactyl)

1. **Get the program.** Download `rusttogether-linux-x86_64.tar.gz` from the [latest release](https://github.com/wildesPepega/rusttogether/releases/latest), or build from source with `cargo build --release` (Rust 1.88 or newer; the binary is then `target/release/rusttogether`).

2. **Unpack and install the helper programs.**

   ```sh
   tar -xzf rusttogether-linux-x86_64.tar.gz      # creates ./rusttogether/
   cd rusttogether
   ./install-tools.sh                             # yt-dlp, deno, ffmpeg into ./bin (run again to update)
   ```

   If `yt-dlp`, `ffmpeg` and `deno` or `node` are already installed system-wide, you can skip `install-tools.sh`. The server uses `bin/` first and then the `PATH`.

3. **Configure.** Copy the example and set at least the public address:

   ```sh
   cp .env.example .env
   # edit .env: RT_PUBLIC_URL=https://watch.example.com
   ```

   Every setting can also be a flag: `./rusttogether --public-url https://watch.example.com --port 8080`. See [Configuration](#configuration).

4. **Start.**

   ```sh
   ./rusttogether
   ```

   The console prints a setup link. Open it and finish the [setup](#first-start-the-setup).

To keep it running, use the example systemd unit `rusttogether.service` from the bundle (or `contrib/rusttogether.service` in the repository). It expects the folder at `/opt/rusttogether` and a system user `rusttogether`; the steps are in the file. Under systemd the setup link is in `journalctl -u rusttogether`.

Trying it locally needs no configuration at all: `./rusttogether` listens on port 8080 and assumes `http://localhost:8080`. It then warns that the public address is not set.

## Running on Pterodactyl

1. **Import the egg.** Admin area → Nests → *Import Egg* → [`egg/egg-rusttogether.json`](egg/egg-rusttogether.json) (also attached to every release).
2. **Create a server** with that egg. One port allocation is enough; the server listens on `SERVER_PORT` automatically. The node must be x86_64.
3. **Fill in the variables.** Only the **public URL** is required: the exact address people will type into the browser. Discord client ID and secret are optional there; you can also enter them during the setup.
4. **Wait for the installation.** It downloads everything by itself: `rusttogether` from the GitHub releases, plus `yt-dlp`, `deno` and `ffmpeg` into `bin/`. Nothing needs to be uploaded.
5. **Start the server.** The console shows the setup link (see the next section).

Egg variables that only exist on Pterodactyl:

| Variable | Default | Meaning |
|----------|---------|---------|
| `RUSTTOGETHER_VERSION` | `latest` | Release to install and run: `latest` or a tag such as `v0.2.0` |
| `AUTO_UPDATE` | `true` | At every start, download that release if the installed program differs. A failed download keeps the installed version. |

yt-dlp updates itself at every start and once a day while running. The release asset `rusttogether-pterodactyl.zip` is only needed for panels without internet access: unpack it into the server's main folder.

`deploy/ANLEITUNG.txt` contains the same steps in German for the people who run the panel.

## Running with Docker

The image `ghcr.io/wildespepega/rusttogether` (x86_64) contains the server, yt-dlp, deno and ffmpeg. Each release has a tag such as `0.4.0`; `latest` is the newest one.

```sh
docker run -d --name rusttogether --restart unless-stopped -p 8080:8080 \
  -e RT_PUBLIC_URL=https://watch.example.com \
  -v rusttogether-data:/app/data -v rusttogether-cache:/app/cache \
  ghcr.io/wildespepega/rusttogether:latest
docker logs rusttogether      # shows the setup link
```

Pass every other [setting](#configuration) with `-e` or put them into a file for `--env-file`. The server runs as user 1000, so a host folder mounted instead of a volume must be writable for that user. yt-dlp updates itself whenever the container starts and once a day after that.

## Running on Kubernetes (Helm)

The chart has the same version as the program:

```sh
helm install rusttogether oci://ghcr.io/wildespepega/charts/rusttogether \
  --namespace rusttogether --create-namespace -f values.yaml
kubectl -n rusttogether logs deploy/rusttogether | grep /setup      # the setup link
```

A `values.yaml` for ingress-nginx with cert-manager:

```yaml
ingress:
  enabled: true
  className: nginx
  host: watch.example.com
  annotations:
    cert-manager.io/cluster-issuer: letsencrypt
    nginx.ingress.kubernetes.io/proxy-read-timeout: "3600"
  tls:
    - secretName: watch-tls
      hosts: [watch.example.com]
env:
  RT_MAX_HEIGHT: "1440"
existingSecret: rusttogether      # optional, with keys such as RT_DISCORD_CLIENT_SECRET
```

- `RT_PUBLIC_URL` follows from the ingress host. Without an ingress, set `publicUrl`.
- `data/` is on a 2 GiB volume that stays after `helm uninstall`. The video cache is on the node's disk unless you set `cache.persistent=true`.
- There is always exactly one pod, because the rooms live in the server's memory and its SQLite database. An update therefore interrupts playback for a moment.

All values are in [`charts/rusttogether/values.yaml`](charts/rusttogether/values.yaml).

## First start: the setup

Until the setup is finished, the server shows every visitor only a "being set up" page. On every start without a finished setup, the console prints a one-time link:

```
[12:00:00] [Setup/WARN]: Der Server ist noch nicht eingerichtet.
[12:00:00] [Setup/WARN]: Öffne diesen Link im Browser: https://watch.example.com/setup?code=ABCD-EFGH-JKLM
[12:00:00] [Setup/WARN]: Einrichtungscode: ABCD-EFGH-JKLM (gilt bis zum nächsten Neustart)
```

The code changes at every start. Wrong codes are rate-limited per IP. Opening `/setup` without the code asks for it.

The setup has three steps:

1. **Discord application.** It shows the redirect URL to enter in the Discord Developer Portal. If client ID and secret are not configured yet, enter them here; they are stored in the database. If they come from the configuration, this step only shows them and they cannot be changed here.
2. **Admin.** Log in with Discord and make that account the admin. The admin gets the admin page (`/admin`), may always create rooms, skips room passwords and can moderate every room.
3. **Basic settings.** An optional site name (replaces "rusttogether" in the logo, window title and footer), who may create rooms, after how many minutes unused videos are deleted, after how many days empty rooms are deleted, and an optional KLIPY key for GIFs. All of it can be changed later on the admin page.

To run the setup again (for example to choose a different admin):

- **Pterodactyl or a terminal:** type `reset-setup` into the console of the running server. The setup link appears right away. `setup` prints the current link again.
- **systemd or a stopped server:** run `./rusttogether reset-setup` in the server folder, then start the server.

Resetting removes the admin and asks for the basic settings again. Rooms, sessions and other settings stay.

## Configuration

Every setting has an environment variable and a command-line flag with the same meaning. Sources, strongest first:

1. **Command-line flags**, e.g. `--public-url https://watch.example.com`
2. **Environment variables**, e.g. `RT_PUBLIC_URL=…` (Pterodactyl variables are environment variables)
3. **`.env` file** in the current folder, or the file given with `--env-file`
4. **TOML file** given with `--config FILE` or `RT_CONFIG=FILE`. Keys are the `RT_` variable names in lower case without the prefix: `public_url = "https://watch.example.com"`.
5. **Defaults**

Empty values count as "not set". `./rusttogether --help` lists all flags with German descriptions. The site name, the cleanup times, the room-creation policy and the KLIPY key are set during the setup and on the admin page; values stored there win over the configuration.

### Network

| Variable | Flag | Default | Meaning |
|----------|------|---------|---------|
| `RT_PUBLIC_URL` | `--public-url` | `http://localhost:<port>` | The address exactly as in the browser (scheme, host, port, sub-path). Used for invite links, the Discord login and the CSRF origin check. If it does not match, logins and room management fail. |
| `RT_BIND` | `--bind` | `0.0.0.0:<port>` | Address and port to listen on |
| `SERVER_PORT` | `--port` | `8080` | Port used when `RT_BIND` is empty. Pterodactyl sets it. |

### Discord

| Variable | Flag | Default | Meaning |
|----------|------|---------|---------|
| `RT_DISCORD_CLIENT_ID` | `--discord-client-id` | empty (setup) | Client ID of the Discord application |
| `RT_DISCORD_CLIENT_SECRET` | `--discord-client-secret` | empty (setup) | Client secret. Prefer `.env` over the command line, where other users can see it. |
| `RT_ALLOWED_USER_IDS` | `--allowed-user-ids` | empty | Discord user IDs that may always create rooms, separated by commas or spaces |
| `RT_GUILD_ID` | `--guild-id` | empty | Discord server whose role allows creating rooms (together with `RT_ROLE_ID`) |
| `RT_ROLE_ID` | `--role-id` | empty | That role's ID |

### Storage and video

| Variable | Flag | Default | Meaning |
|----------|------|---------|---------|
| `RT_DATA_DIR` | `--data-dir` | `data` | Database and secret key. Back this up. |
| `RT_CACHE_DIR` | `--cache-dir` | `cache` | Video cache, downloads, thumbnails, subtitles, emotes. Safe to delete. |
| `RT_CACHE_MAX_GB` | `--cache-max-gb` | `20` | Maximum cache size in GB |
| `RT_CACHE_TTL_MINUTES` | `--cache-ttl-minutes` | `60` | Delete videos nobody watched for this long (`0` = never). Setup and admin page override it. |
| `RT_ROOM_IDLE_DAYS` | `--room-idle-days` | `30` | Delete empty rooms after this many days (`0` = never). Setup and admin page override it. |
| `RT_MAX_HEIGHT` | `--max-height` | `1080` | Highest offered resolution in lines |
| `RT_SPONSORBLOCK_CATEGORIES` | `--sponsorblock-categories` | `sponsor,selfpromo,interaction` | SponsorBlock categories of new rooms |

### Helper programs

| Variable | Flag | Default | Meaning |
|----------|------|---------|---------|
| `RT_YTDLP` | `--ytdlp` | `bin/yt-dlp`, else `yt-dlp` from `PATH` | yt-dlp |
| `RT_JS_RUNTIME` | `--js-runtime` | `deno:bin/deno`, else `deno` or `node` from `PATH` | JavaScript runtime for yt-dlp (`--js-runtimes` syntax, e.g. `node`) |
| `RT_FFMPEG` | `--ffmpeg` | `bin/ffmpeg`, else `ffmpeg` from `PATH` | ffmpeg |
| `RT_YTDLP_COOKIES` | `--ytdlp-cookies` | empty | `cookies.txt` for yt-dlp, see [blocking](#when-youtube-blocks-the-server) |
| `RT_YTDLP_EXTRA_ARGS` | `--ytdlp-extra-args` | empty | Extra yt-dlp arguments |

At start the console says which helper programs it uses and warns about missing ones.

### Chat, security, logs

| Variable | Flag | Default | Meaning |
|----------|------|---------|---------|
| `RT_EMOTES` | `--emotes` | `true` | 7TV emotes in the chat |
| `RT_7TV_EMOTE_SETS` | `--7tv-emote-sets` | empty | Fixed 7TV emote-set IDs, comma-separated. More can be added on the admin page. |
| `RT_SECRET` | `--secret` | generated into `data/secret.key` | Key that signs media tokens |
| `RT_LOG_DIR` | `--log-dir` | `logs` | Folder for `latest.log` and archives |
| `RT_LOG_KEEP_DAYS` | `--log-keep-days` | `14` | Keep packed logs this many days (`0` = forever) |
| `RT_LOG_CHAT` | `--log-chat` | `true` | Write chat messages to the console and the log |
| `RT_AUTO_UPDATE` | `--auto-update` | `true` under Pterodactyl, else `false` | At start, install a newer release from GitHub (checked against its `.sha256`) and restart |
| `RUST_LOG` | `--log-level` | `info` | `error`, `warn`, `info`, `debug` or a filter like `info,rusttogether::room=debug` |

`NO_COLOR=1` turns off console colors.

### Limits

All limits can be changed on the admin page while the server runs. **A limit set here is fixed**: the admin page shows it locked. `0` turns a limit off, except for the last two.

| Variable | Flag | Default | Meaning |
|----------|------|---------|---------|
| `RT_LIMIT_JOIN` | `--limit-join` | `20` | Room joins per minute and IP |
| `RT_LIMIT_PASSWORD` | `--limit-password` | `10` | Wrong room passwords per 10 minutes and IP |
| `RT_LIMIT_CODE` | `--limit-code` | `20` | Join code lookups per minute and IP |
| `RT_LIMIT_GUEST_ROOMS` | `--limit-guest-rooms` | `5` | New rooms without login per hour and IP |
| `RT_LIMIT_SEARCH` | `--limit-search` | `10` | YouTube searches per minute and guest |
| `RT_LIMIT_ADD` | `--limit-add` | `30` | Added videos and links per minute and IP |
| `RT_LIMIT_COMMANDS` | `--limit-commands` | `10` | Room commands (play, seek, queue) per second and guest |
| `RT_LIMIT_CHAT` | `--limit-chat` | `5` | Chat messages per 5 seconds and guest |
| `RT_LIMIT_REACTIONS` | `--limit-reactions` | `5` | Reactions per 3 seconds and guest |
| `RT_LIMIT_LOOKUPS` | `--limit-lookups` | `4` | yt-dlp searches and video lookups at the same time (1 to 64) |
| `RT_LIMIT_DOWNLOADS` | `--limit-downloads` | `2` | Video downloads at the same time (1 to 64) |
| `RT_TRUSTED_PROXIES` | `--trusted-proxies` | `private` | Reverse proxies whose `X-Forwarded-For` counts, see [Reverse proxy](#reverse-proxy-https) |
| `RT_CLOUDFLARED` | `--cloudflared` | `false` | The server is reached only through a [cloudflared tunnel](#reverse-proxy-https). Can be switched on the admin page; a value here is fixed. |

### Advanced (hidden from `--help`)

These exist for tests and unusual setups. Normally leave them alone.

| Variable | Flag | Default |
|----------|------|---------|
| `RT_DISCORD_API_BASE` | `--discord-api-base` | `https://discord.com/api/v10` |
| `RT_DISCORD_AUTHORIZE_URL` | `--discord-authorize-url` | `https://discord.com/oauth2/authorize` |
| `RT_SPONSORBLOCK_API` | `--sponsorblock-api` | `https://sponsor.ajay.app` |
| `RT_7TV_API` | `--7tv-api` | `https://7tv.io/v3` |
| `RT_7TV_CDN` | `--7tv-cdn` | `https://cdn.7tv.app` |

## Discord application and room permissions

1. Open <https://discord.com/developers/applications> and choose **New Application**.
2. Under **OAuth2 → Redirects**, add `<public URL>/auth/callback`, e.g. `https://watch.example.com/auth/callback`. The setup shows this exact URL.
3. Copy the **Client ID** and the **Client Secret** (OAuth2 → *Reset Secret*). Put them into the configuration or enter them during the setup.

**Who may create rooms** is chosen during the setup and on the admin page:

| Setting | Who may create rooms |
|---------|----------------------|
| Only WatchMasters (default) | The admin, plus the accounts allowed below |
| Everyone with Discord login | Every logged-in Discord account |
| Everyone | Also visitors without login. Their rooms belong to the browser (cookie `rt_guest`). |

With "Only WatchMasters", these ways add room creators and can be combined:

- **Admin page:** enter a Discord user ID or pick a recently logged-in account. Applies at once.
- **`RT_ALLOWED_USER_IDS`:** a fixed list. In Discord, turn on Developer Mode (Settings → Advanced), then right-click a person → *Copy User ID*.
- **Discord role:** `RT_GUILD_ID` and `RT_ROLE_ID`. The login then also asks for the `guilds.members.read` permission; the role is checked again every 10 minutes.

Losing the permission keeps existing rooms.

**Who may log in.** By default only people who may create rooms can log in with Discord; other accounts are turned away on the start page. Inside a room everybody can log in for the visit: leaving the room logs them out (at once with the leave button, five minutes after the last connection otherwise). A switch on the admin page opens the login for all Discord accounts. Join codes and invite links never need a login.

## Reverse proxy (HTTPS)

Put a reverse proxy with HTTPS in front of the server. It must pass WebSockets (`/ws/…`). The client IP from `X-Forwarded-For` is used for rate limits only.

`X-Forwarded-For` counts only when it comes from a trusted proxy, otherwise visitors could dodge the limits. Trusted by default: this machine and private networks (`private`), which fits a proxy on the same host, in Docker or in the same LAN. If your proxy reaches the server from a **public IP**, name it, else all visitors share one limit: `RT_TRUSTED_PROXIES=private,203.0.113.7` (addresses or networks such as `203.0.113.0/24`; `none` trusts nobody). Name only proxies that every request really passes through.

**Cloudflare Tunnel (`cloudflared`)**: point the tunnel at `http://127.0.0.1:8080` and switch on "Server läuft hinter einem cloudflared-Tunnel" on the admin page, or set `RT_CLOUDFLARED=true`. The visitor's IP then comes from Cloudflare's `CF-Connecting-IP` header. The header counts only when `cloudflared` connects from a trusted address (see above), so the same machine, Docker and the LAN work as they are. Switch it on only if the server cannot be reached any other way: past the tunnel, for example through a second reverse proxy, visitors could send the header themselves.

**Caddy**

```caddy
watch.example.com {
    reverse_proxy 127.0.0.1:8080
}
```

**nginx**

```nginx
server {
    listen 443 ssl http2;
    server_name watch.example.com;
    # ssl_certificate …

    location / {
        proxy_pass http://127.0.0.1:8080;
        proxy_http_version 1.1;
        proxy_set_header Upgrade $http_upgrade;
        proxy_set_header Connection $connection_upgrade;
        proxy_set_header Host $host;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
        proxy_read_timeout 1h;
        proxy_buffering off;
    }
}

# in the http block:
map $http_upgrade $connection_upgrade {
    default upgrade;
    ''      close;
}
```

**Sub-path** (e.g. `https://example.com/watch/`): put the sub-path into `RT_PUBLIC_URL` and let the proxy strip it (nginx: `location /watch/ { proxy_pass http://127.0.0.1:8080/; … }`).

## When YouTube blocks the server

YouTube sometimes blocks data-center IPs ("Sign in to confirm you're not a bot"). Things that help:

- **Cookies.** Export a `cookies.txt` of a (secondary) Google account with a browser add-on such as "Get cookies.txt LOCALLY", and enter it on the admin page under **YouTube-Cookies**. It applies at once. Log in to YouTube in a private window, export, and close the window without logging out, otherwise YouTube soon replaces the cookies. The server keeps only cookies of YouTube and Google, stores them in its database (`data/`) and never shows them again. Alternatively, put the file into the server folder and set `RT_YTDLP_COOKIES=cookies.txt`; cookies from the admin page win.
- **Other clients.** `RT_YTDLP_EXTRA_ARGS`, e.g. `--extractor-args "youtube:player_client=default,mweb"`.
- **A current yt-dlp.** The bundled one updates itself at start and daily. A yt-dlp from your distribution's packages cannot update itself; update it with the package manager or run `install-tools.sh`.

Videos that YouTube only serves through its own protocol show "Dieses Video kann gerade nicht gestreamt werden" and a **Herunterladen** (download) button.

## Emotes, GIFs and subtitles

- **7TV emotes.** The global 7TV emotes are always there. Add emote sets on the admin page (a 7TV profile link follows that person's active set; up to 20 entries) or fixed ones in `RT_7TV_EMOTE_SETS`. The server reloads the lists every 6 hours and serves the images itself from `cache/emotes/`, so browsers never contact 7TV. In the chat, Tab completes emote names.
- **GIFs (KLIPY).** Enter an app key from the KLIPY partner area during the setup or on the admin page; empty turns GIFs off. KLIPY's terms forbid proxying, so the **browser** calls KLIPY directly (`api.klipy.com`, images from `*.klipy.com`). The key is visible in the page, and the Content-Security-Policy allows these hosts only while a key is set. The chat accepts GIF URLs from `https://…klipy.com` only.
- **Subtitles** come from YouTube through the server and are cached in `cache/subs/`.

## Jellyfin

Admins can add movies and episodes from a [Jellyfin](https://jellyfin.org) server to a room. Everyone in the room watches them, like YouTube videos.

On the admin page, open the **Jellyfin** card and enter the address the *rusttogether server* reaches Jellyfin at (for example `https://jellyfin.example.com`). Then connect in one of two ways:

- **Quick Connect (any Jellyfin account).** Click **Mit Quick Connect anmelden**. The card shows a 6-digit code. In Jellyfin, open your profile, then **Quick Connect**, and enter the code. rusttogether stores only the access token Jellyfin hands out, never a password. Everything in the room then runs through your account, and the Jellyfin admin sees a device called "rusttogether". This needs Quick Connect switched on in that Jellyfin. If your account may not transcode, only videos the browsers can play as they are will work.
- **API key (Jellyfin admins).** In Jellyfin, open **Dashboard → API Keys** and create a key. Under **Oder als Jellyfin-Admin mit API-Schlüssel**, enter it, click **Benutzer laden** and pick the user whose libraries should be shown.

Finally pick the audio mode and the highest bitrate, then save. A new address always needs a new sign-in or key: the stored one is only ever sent to the address it was made for.

In a room, admins see a **YouTube | Jellyfin** switch next to the search once Jellyfin is connected. Jellyfin shows the libraries, series, seasons and episodes. Other people never see the switch and cannot add Jellyfin videos.

- **Search.** Results appear while you type, grouped into series, movies and episodes. Jellyfin matches names only, so a series name finds the series, not its episodes: open the series, or type `Doctor Who S02E05` (also `2x05`, or `S02` for a whole season). Inside an open series or library, the search stays there.
- **Links.** Paste a link from Jellyfin's web app (`…/web/#/details?id=…`) into the search. A movie or episode is added; a season, series, collection or playlist adds its videos in order (at most 300). The host in the link does not matter, so your public address works even when the server reaches Jellyfin on another one.
- **Transcoding.** MKV files whose key frames Jellyfin knows are passed on without re-encoding the video when they fit the bitrate and the browser. Other files (for example MP4) are always re-encoded: Jellyfin only guesses their segment times, and the picture would drift seconds apart between viewers. Hardware encoding in Jellyfin helps a lot here.
- **Changes apply at once.** When you change the Jellyfin settings, open rooms follow without reloading.

- **Audio tracks.** *Eine Tonspur für alle* (default): the admin picks the language when adding a video (German is preselected when there is one). *Jeder wählt selbst*: every viewer picks a track in the player's gear menu, and the room pauses until that viewer's player is back, so nobody misses anything. Each picked track is its own transcoding, so this costs Jellyfin and the server more.
- **Streaming.** Jellyfin transcodes to HLS (H.264 and AAC, up to the bitrate you set; it copies streams the browsers can play anyway). The video goes **through rusttogether**: browsers never talk to Jellyfin, never see its address or the key, and can only load files of videos in their room. Plan the server's bandwidth accordingly.
- Text subtitles from Jellyfin show up in the subtitle menu. Picture subtitles (PGS, VobSub) are not offered, because browsers cannot show them without burning them into the video.
- No SponsorBlock, chapters or timeline previews for Jellyfin videos. When a video is done, the server ends its transcoding in Jellyfin.

## Housekeeping and logs

- **Videos.** Every minute the server deletes cached videos, downloads, thumbnails and subtitles that nobody watched for the cache time (default 60 minutes). The video currently playing in an occupied room stays. With `0`, only the size limit `RT_CACHE_MAX_GB` applies.
- **Rooms.** At start and then hourly the server deletes rooms that were empty longer than the room time (default 30 days). The time starts at creation and again when the last person leaves. **Deleting a room also deletes its invite link, queue and history.**
- **Logs.** The console shows lines like `[20:15:41] [Room/INFO]: [Filmabend] Anna ist beigetreten`, colored by source. The same lines without colors go to `logs/latest.log`. At start, the previous log is packed to `logs/<date>-<n>.log.gz`; archives older than `RT_LOG_KEEP_DAYS` are deleted.

## Files and folders

All paths are relative to the folder the server is started in.

| Path | Content |
|------|---------|
| `rusttogether` | The program |
| `.env` | Your configuration (optional) |
| `bin/` | yt-dlp, deno, ffmpeg from `install-tools.sh` or the egg |
| `data/` | `rusttogether.db` (rooms, sessions, bans, settings, the Discord app from the setup) and `secret.key`. **Back this up**; it contains secrets. |
| `data/tmp/` | Scratch space for running yt-dlp processes (the standalone build unpacks about 85 MB per run). Each run removes its folder; leftovers are cleared on start. No need to back it up. |
| `cache/` | Video cache and other downloaded media. Safe to delete. |
| `logs/` | `latest.log` and packed older logs |

## Commands

| Command | What it does |
|---------|--------------|
| `rusttogether` or `rusttogether serve` | Start the server |
| `rusttogether reset-setup` | Reset the setup for the next start (admin and basic settings) |
| `rusttogether create-room --owner <discord-id> --name "Movie night"` | Create a room and print its invite link |
| `rusttogether --help` | All flags and commands |

All commands accept the configuration flags and read `.env`. While the server runs, its console accepts `setup` (print the setup link) and `reset-setup` (start the setup again).

## Updating

Back up `data/` first. The database is migrated automatically.

- **Pterodactyl:** a restart is enough. From v0.2.3 on, rusttogether updates itself at start (checked against the release's `.sha256`), whatever the server's startup command looks like. Turn it off with `AUTO_UPDATE=false` or `RT_AUTO_UPDATE=false`; a pinned `RUSTTOGETHER_VERSION` is never replaced.
  Servers running an older version need the new binary once: *Reinstall Server* in the panel, or upload `rusttogether-linux-x86_64` from the release as `rusttogether`.
- **Docker:** `docker pull ghcr.io/wildespepega/rusttogether:latest`, remove the container and run it again. The volumes keep the data.
- **Kubernetes:** `helm upgrade` with the same chart address and your `values.yaml`.
- **Native:** set `RT_AUTO_UPDATE=true` to do the same (the program file must be writable), or stop the server, replace the `rusttogether` binary with the one from the new release and start again.

**Updating the egg itself:** import the new `egg-rusttogether.json` over the old one (or use the panel's egg update). Pterodactyl keeps a copy of the startup command per server, so existing servers keep the old one: copy the startup command from the egg into Admin → Servers → *your server* → Startup. Servers that still use the old upload-the-binary egg need this once.

Servers from before the setup wizard existed show the setup once after the update, because the admin account is now stored in the database. Rooms and settings stay.

## Privacy and third-party services

- **YouTube** (videos, search, subtitles) and **SponsorBlock** are contacted by the server only, never by the browsers.
- **Discord** handles the login. Profile pictures are loaded through the server (`/avatar/…`).
- **7TV** is contacted by the server only.
- **Jellyfin**, when an admin connected one, is contacted by the server only. Its address and key stay on the server.
- **KLIPY** is contacted by the browsers directly, and only when a KLIPY key is set. KLIPY then sees IP addresses and search terms. The **Datenschutz** (privacy) button in the footer and in the GIF picker explains this to visitors.
- Cookies: `rt_session` (login), `rt_oauth` (during the login only), `rt_guest` (rooms created without login). No tracking, no analytics.

## Development

```sh
cargo test                                    # Rust tests
node --test web/tests/                        # browser code tests
cargo clippy --all-targets -- -D warnings

# local server: tools from PATH, no configuration needed
cargo run
cargo run -- --port 9000 --log-level debug

scripts/build-release.sh      # static binary, egg, Pterodactyl zip and Linux tarball (needs cargo-zigbuild and zig)
docker build -t rusttogether .          # container image with the binary from build-release.sh
scripts/test-image.sh rusttogether      # start that image and check that it works
python3 -I egg/build-egg.py   # regenerate the egg from egg/install.sh
python3 -I scripts/build-icons.py <@phosphor-icons/core>/assets   # regenerate web/js/icons.js
```

**Releasing:** raise `version` in `Cargo.toml` (and `Cargo.lock`, which `cargo build` updates), commit and push to `main`. When the tests pass, GitHub Actions publishes the container image, the Helm chart and then the GitHub release. A push that leaves the version alone releases nothing. If a run fails halfway, start it again on GitHub with *Re-run failed jobs*. The release tag is always `v` plus that version (`v0.2.0`), because the egg compares the tag with `rusttogether --version` to decide whether to update.

Layout:

| Path | Content |
|------|---------|
| `src/config.rs` | All settings (`OPTIONS`), their sources and defaults |
| `src/setup.rs` | First-start setup: one-time code, gate, `/api/setup` |
| `src/media/` | yt-dlp, DASH manifest, chunk cache, downloads |
| `src/room/` | Room actor, WebSocket protocol, sync and SponsorBlock logic |
| `src/auth/` | Discord OAuth and sessions |
| `src/admin.rs`, `src/settings.rs` | Admin page API and settings that change at runtime |
| `src/web.rs` | REST API and pages |
| `src/emotes.rs` | 7TV |
| `src/logging.rs` | Console and log files |
| `web/` | The (German) web interface, embedded into the binary |
| `egg/` | Pterodactyl egg and its install script |
| `Dockerfile`, `docker/` | Container image |
| `charts/rusttogether/` | Helm chart |
| `.github/workflows/` | Tests for pull requests (`ci.yml`) and releases (`release.yml`) |
| `tests/` | Integration tests, including a check that this README and `.env.example` list every setting |

Third-party code in `web/vendor/`: shaka-player (Apache-2.0), Three.js (MIT), the Fredoka font (OFL-1.1) and Phosphor Icons (MIT, as `web/js/icons.js`).
