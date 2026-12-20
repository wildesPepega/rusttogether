# rusttogether Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Self-hosted YouTube watch-together server in Rust: Discord-gated room creation, invite links for guests, synchronized ad-free playback streamed through a yt-dlp-backed DASH proxy with shared chunk cache, SponsorBlock auto-skip, download fallback, shipped as a static binary plus Pterodactyl egg.

**Architecture:** One axum binary. `media/*` resolves streams with yt-dlp, probes index ranges, builds DASH manifests and proxies byte ranges through a disk chunk cache. `room/*` runs one tokio actor per active room that owns playback/queue state and talks to clients over WebSocket. `auth/*` handles Discord OAuth and sessions. The frontend is static HTML/JS (shaka-player vendored) embedded via rust-embed.

**Tech Stack:** Rust 2024 edition, tokio, axum (ws), axum-extra (cookie), tower-http, reqwest (rustls, stream), rusqlite (bundled), serde/serde_json/toml, hmac/sha2/base64, rand, rust-embed, tracing, thiserror/anyhow, async-trait, futures, bytes, url, clap; dev: tokio-tungstenite, tempfile. Frontend: vanilla ES modules + shaka-player (vendored). Release: `cargo zigbuild --target x86_64-unknown-linux-musl`.

**Spec:** `docs/superpowers/specs/2026-12-20-rusttogether-design.md`

## Global Constraints

- All user-visible text (frontend, error messages sent to clients, chat system messages) is German.
- Browsers never contact Google or any CDN: no external `<script>`, fonts, images; thumbnails and Discord avatars go through the server.
- yt-dlp receives only canonical URLs rebuilt from validated IDs (`[A-Za-z0-9_-]{11}` video, `[A-Za-z0-9_-]{10,64}` playlist), never raw user input.
- Config via environment variables with prefix `RT_` (optional TOML file via `RT_CONFIG`; env wins). `SERVER_PORT` (Pterodactyl) sets the port when `RT_BIND` is unset.
- Defaults: max height 1080; cache 20 GB; chunk 1 MiB (`1 << 20`); read-ahead 2 chunks; media token lifetime 12 h; session 30 days; Discord role re-check at most every 10 min; ready-wait at video start 5 s; chat ring 100 messages; history 50; playlist import limit 200; probe head 4096 bytes.
- Rate limits per connection: chat 5 messages / 5 s; control commands 10 / s. Joins per IP: 20 / min.
- Sync thresholds (client): |drift| < 0.2 s nothing; 0.2–1.0 s playbackRate 0.95/1.05; > 1.0 s seek.
- SponsorBlock default categories: `sponsor`, `selfpromo`, `interaction`. Optional: `intro`, `outro`, `preview`, `filler`, `music_offtopic`. Hash-prefix API, 4 hex chars, cache 1 h.
- Exact startup log line: `rusttogether listening on {addr}` (Pterodactyl "done" marker). SIGINT/SIGTERM → graceful shutdown.
- Cookies: `rt_session` (HttpOnly, SameSite=Lax, Secure iff public URL is https).
- Release binary must be statically linked (`x86_64-unknown-linux-musl`).
- Do not commit: there is no git repo; the user has not asked for commits. Replace every "Commit" step with "run `cargo test` for the whole crate and `cargo clippy -- -D warnings`".

## Review Focus

- Upstream URL expires or returns 403 mid-playback → the proxy re-resolves once and the client sees no error. Test: Task 9 `range_reresolves_on_403`.
- Malformed or out-of-bounds `Range` header (`bytes=abc`, start ≥ length, multi-range) → 416 or 400, never a panic or upstream fetch. Test: Task 9 `bad_ranges_rejected`.
- Everyone leaves while playing, someone rejoins later → state is paused at the position where the last person left. Test: Task 13 `empty_room_pauses`.
- Two rooms / many viewers request the same chunk at the same moment → exactly one upstream fetch. Test: Task 8 `concurrent_gets_fetch_once`.
- SponsorBlock segment that ends at (or past) the video end → room advances to the next queue entry instead of seeking past the duration. Test: Task 12 `skip_to_end_means_advance`.

---

## File Structure

```
Cargo.toml
src/main.rs                 CLI (serve | create-room), startup, shutdown
src/app.rs                  AppState, build_router()
src/config.rs               Config from env/TOML
src/util.rs                 now_secs(), RateLimiter
src/tokens.rs               random_token(), MediaTokenKey (HMAC)
src/names.rs                random_name(), validate_name(), dedupe_name()
src/db.rs                   SQLite schema + queries
src/youtube/mod.rs          re-exports
src/youtube/ids.rs          VideoId, PlaylistId, YtRef, parse_youtube_url()
src/youtube/ytdlp.rs        Ytdlp runner, parse_info_json(), parse_progress_line(), classify_error()
src/media/mod.rs            re-exports, MediaStatus, VideoMeta, MediaService trait
src/media/probe.rs          probe_mp4(), probe_webm()
src/media/mpd.rs            build_mpd()
src/media/cache.rs          ChunkCache (disk LRU, single-flight, pinning)
src/media/access.rs         AccessList (room→allowed videos, revoked sessions)
src/media/manager.rs        MediaManager (resolve/probe/range/re-resolve), impl MediaService
src/media/download.rs       download fallback (yt-dlp + ffmpeg remux)
src/media/http.rs           /media/*, /thumb/* handlers, Range parsing
src/sponsorblock.rs         SponsorBlock client, Segment
src/room/mod.rs             re-exports
src/room/logic.rs           Playback, Queue, skip planning (pure)
src/room/protocol.rs        ClientMsg / ServerMsg (serde)
src/room/actor.rs           RoomActor, Rooms registry
src/room/ws.rs              /ws/{token} handler
src/auth/mod.rs             re-exports
src/auth/discord.rs         OAuth flow, Discord API client, can_create()
src/auth/session.rs         session extractor, cookie handling
src/web.rs                  pages, /api/*, static assets, /avatar/*
web/index.html web/room.html web/css/app.css
web/js/dashboard.js web/js/room.js web/js/player.js web/js/sync.js web/js/api.js
web/vendor/shaka-player.compiled.js web/vendor/LICENSE-shaka
web/tests/sync.test.mjs
tests/fixtures/*            (already present: stream heads + sanitized yt-dlp JSON)
tests/media_proxy.rs tests/room_ws.rs tests/auth_flow.rs tests/download.rs
tests/support/mod.rs        fake upstream / fake Discord / fake yt-dlp helpers
egg/egg-rusttogether.json
scripts/build-release.sh
README.md
```

Fixture facts (verified, use in tests):

| file | container | init | index |
|---|---|---|---|
| `tests/fixtures/mp4_av1_395_head.bin` | mp4 | 0–699 | 700–767 |
| `tests/fixtures/m4a_aac_140_head.bin` | mp4 | 0–722 | 723–778 |
| `tests/fixtures/webm_vp9_278_head.bin` | webm | 0–216 | 217–265 |
| `tests/fixtures/webm_opus_251_head.bin` | webm | 0–258 | 259–292 |

`tests/fixtures/ytdlp_info.json`: id `jNQXAC9IVRw`, title "Me at the zoo", duration 19, max height 240, formats include 395 (av01, 223779 B), 242/278 (vp9), 133/134/160 (avc1), 249/250/251 (+`-drc`), 139/140 (+`-drc`), HLS 229/230/233/234/269/602–604, combined 18. URLs are `https://upstream.invalid/videoplayback?itag=<id>&expire=1797743330`.

---

### Task 1: Scaffold, config, health, startup

**Files:**
- Create: `Cargo.toml`, `src/main.rs`, `src/app.rs`, `src/config.rs`, `src/util.rs`
- Test: inline `#[cfg(test)]` in `src/config.rs`, `src/util.rs`

**Interfaces:**
- Produces:
  - `pub struct Config { bind: SocketAddr, public_url: url::Url, discord: DiscordConfig, ytdlp: YtdlpConfig, ffmpeg_path: PathBuf, data_dir: PathBuf, cache_dir: PathBuf, cache_max_bytes: u64, max_height: u32, sponsorblock_api: String, default_categories: Vec<String>, secret: Option<String> }`
  - `pub struct DiscordConfig { client_id: String, client_secret: String, api_base: String, authorize_url: String, allowed_user_ids: Vec<u64>, guild_id: Option<u64>, role_id: Option<u64> }`
  - `pub struct YtdlpConfig { path: PathBuf, js_runtime: String, cookies: Option<PathBuf>, extra_args: Vec<String> }`
  - `impl Config { pub fn from_vars(vars: &HashMap<String,String>, toml: Option<&str>) -> Result<Config, ConfigError>; pub fn load() -> anyhow::Result<Config>; pub fn secure_cookies(&self) -> bool; pub fn url(&self, path: &str) -> String }`
  - `pub fn now_secs() -> f64` (UNIX seconds, ms precision)
  - `pub struct RateLimiter { capacity: u32, per: Duration, .. } impl { pub fn new(capacity, per) -> Self; pub fn check(&mut self, now: Instant) -> bool }`
  - `pub struct AppState { pub cfg: Arc<Config>, .. }` (fields added by later tasks), `pub fn build_router(state: AppState) -> axum::Router`

Env names: `RT_BIND`, `SERVER_PORT`, `RT_PUBLIC_URL` (required), `RT_DISCORD_CLIENT_ID`, `RT_DISCORD_CLIENT_SECRET`, `RT_DISCORD_API_BASE` (default `https://discord.com/api/v10`), `RT_DISCORD_AUTHORIZE_URL` (default `https://discord.com/oauth2/authorize`), `RT_ALLOWED_USER_IDS` (comma/space separated), `RT_GUILD_ID`, `RT_ROLE_ID`, `RT_YTDLP` (default `bin/yt-dlp`), `RT_JS_RUNTIME` (default `deno:bin/deno`), `RT_YTDLP_COOKIES`, `RT_YTDLP_EXTRA_ARGS` (shell-words split), `RT_FFMPEG` (default `bin/ffmpeg`), `RT_DATA_DIR` (`data`), `RT_CACHE_DIR` (`cache`), `RT_CACHE_MAX_GB` (`20`), `RT_MAX_HEIGHT` (`1080`), `RT_SPONSORBLOCK_API` (`https://sponsor.ajay.app`), `RT_SPONSORBLOCK_CATEGORIES` (`sponsor,selfpromo,interaction`), `RT_SECRET`. Empty string = unset.

- [ ] **Step 1: `cargo init --name rusttogether`; add deps** (`cargo add` with features: tokio `full`; axum `ws,macros`; axum-extra `cookie`; tower-http `trace`; reqwest `rustls-tls,stream,json` with `default-features = false`; rusqlite `bundled`; serde `derive`; serde_json; toml; hmac; sha2; base64; rand; rust-embed; tracing; tracing-subscriber `env-filter`; thiserror; anyhow; async-trait; futures; bytes; url; clap `derive`; shell-words; hex; dev: tokio-tungstenite, tempfile, tower `util`, http-body-util).

- [ ] **Step 2: Write failing tests** in `src/config.rs`:
  - `minimal_config_defaults`: vars `{RT_PUBLIC_URL: "https://w.example"}` → `bind == 0.0.0.0:8080`, `max_height == 1080`, `cache_max_bytes == 20 * 1_000_000_000`, `default_categories == ["sponsor","selfpromo","interaction"]`, `secure_cookies() == true`.
  - `server_port_used_when_bind_unset`: `SERVER_PORT=25565` → `bind.port() == 25565`; with `RT_BIND=127.0.0.1:9` → port 9.
  - `allowlist_parses_mixed_separators`: `RT_ALLOWED_USER_IDS="1, 2 3"` → `[1,2,3]`; `"x"` → `Err`.
  - `missing_public_url_errors`.
  - `env_overrides_toml`: toml `max_height = 720` + env `RT_MAX_HEIGHT=480` → 480; toml alone → 720.
  - In `src/util.rs`: `rate_limiter_refills`: capacity 2 per 1 s → true, true, false; after 1 s → true.

- [ ] **Step 3: Run** `cargo test` → FAIL (not implemented).

- [ ] **Step 4: Implement** `Config::from_vars`, `Config::load` (reads `std::env::vars()` + `RT_CONFIG` file), `RateLimiter` (token bucket), `now_secs`, `build_router` with `GET /healthz` → `200 "ok"`, `main.rs` with clap subcommand `serve` (default). `main` initialises tracing, binds, prints exactly `rusttogether listening on {addr}` via `println!` and `tracing::info!`, serves with graceful shutdown on ctrl-c/SIGTERM.

- [ ] **Step 5: Verify** `cargo test` PASS; `RT_PUBLIC_URL=http://localhost:8080 cargo run` prints the listening line; `curl localhost:8080/healthz` → `ok`.

### Task 2: Tokens and names

**Files:**
- Create: `src/tokens.rs`, `src/names.rs`

**Interfaces:**
- Produces:
  - `pub fn random_token() -> String` — 22 chars `[0-9A-Za-z]` from `OsRng`.
  - `pub struct MediaClaims { pub room: i64, pub sid: String, pub exp: u64 }` (serde)
  - `pub struct MediaTokenKey([u8; 32])`; `impl MediaTokenKey { pub fn sign(&self, c: &MediaClaims) -> String; pub fn verify(&self, token: &str, now: u64) -> Option<MediaClaims> }` — format `base64url(json).base64url(hmac_sha256(json_b64))`, constant-time compare (hmac `verify_slice`).
  - `pub fn load_or_create_key(secret: Option<&str>, data_dir: &Path) -> anyhow::Result<MediaTokenKey>` — secret given → SHA-256 of it; else read/create `data_dir/secret.key` (32 random bytes, mode 0600).
  - `pub fn random_name(rng: &mut impl rand::Rng) -> String` — German "Adjektiv Tier NN" with correct gender ending (`Flinker Otter`, `Flinke Katze`, `Flinkes Reh`), NN in 10..=99; ≥ 30 adjective stems, ≥ 30 animals.
  - `pub fn validate_name(raw: &str) -> Result<String, NameError>` — trim, collapse inner whitespace runs to one space, 1..=32 chars, reject control chars; `NameError::{Empty, TooLong, Invalid}` with German `Display`.
  - `pub fn dedupe_name(name: &str, taken: &[&str]) -> String` — case-insensitive; `Anna`, `Anna (2)`, `Anna (3)`.

- [ ] **Step 1: Write failing tests:**
  - `token_is_22_base62`, `tokens_differ`.
  - `media_token_roundtrip`: sign `{room:7,sid:"s",exp:100}` → verify(now 99) == Some; verify(now 101) == None; flipped last char → None; token signed with other key → None.
  - `key_persists`: tempdir, two calls without secret → same bytes; file exists.
  - `random_name_shape`: 1000 names all pass `validate_name`, match `^[A-ZÄÖÜ][a-zäöüß]+ [A-ZÄÖÜ][a-zäöüß]+ [1-9][0-9]$`.
  - `validate_rules`: `"  Anna  "` → `"Anna"`; `"A  B"` → `"A B"`; `""`/`"   "` → Empty; 33 chars → TooLong; `"a\u{0007}"` → Invalid; 32 multi-byte chars (`"ä".repeat(32)`) → Ok.
  - `dedupe`: taken `["anna","Anna (2)"]`, name `"Anna"` → `"Anna (3)"`; untaken → unchanged.
- [ ] **Step 2: Run** → FAIL. **Step 3: Implement.** **Step 4: Run** → PASS.

### Task 3: Database

**Files:**
- Create: `src/db.rs`

**Interfaces:**
- Produces:
  - `#[derive(Clone)] pub struct Db(Arc<Mutex<rusqlite::Connection>>)`; `impl Db { pub fn open(path: &Path) -> anyhow::Result<Db>; pub fn open_memory() -> anyhow::Result<Db>; pub async fn call<T: Send + 'static>(&self, f: impl FnOnce(&rusqlite::Connection) -> rusqlite::Result<T> + Send + 'static) -> anyhow::Result<T> }` (spawn_blocking; WAL mode; `PRAGMA foreign_keys=ON`)
  - Row types: `SessionRow { id: String, discord_id: u64, name: String, avatar: Option<String>, access_token: String, refresh_token: String, token_expires: i64, can_create: bool, role_checked_at: i64, expires_at: i64 }`, `RoomRow { id: i64, owner_id: u64, name: String, invite_token: String, categories: Vec<String>, current_video: Option<String>, position: f64, banned: Vec<String> }`, `StoredEntry { video: String, title: String, duration: f64, added_by: String }`
  - Functions in `pub mod q` taking `&Connection`: `insert_session`, `get_session(id, now) -> Option<SessionRow>` (expired → None), `update_session_tokens`, `update_session_role(id, can_create, checked_at)`, `delete_session`, `create_room(owner, name, token, cats) -> RoomRow`, `room_by_token`, `room_by_id`, `rooms_by_owner`, `delete_room`, `set_invite_token(id, token)`, `set_categories`, `save_playback(id, video: Option<&str>, pos)`, `set_banned(id, &[String])`, `load_queue(room) -> Vec<StoredEntry>`, `replace_queue(room, &[StoredEntry])` (transaction), `push_history(room, &StoredEntry, played_at)` (trims to 50), `load_history(room) -> Vec<StoredEntry>` (newest first), `sponsor_get(video, min_fetched_at) -> Option<String>`, `sponsor_put(video, json, fetched_at)`.
  - Schema via `user_version` migration 1. `queue` and `history` rows `ON DELETE CASCADE` from `rooms`.

- [ ] **Step 1: Write failing tests** (in-memory): `session_roundtrip_and_expiry`, `room_crud` (create → by_token → set_invite_token → old token None, new token Some → delete → by_id None), `queue_replace_keeps_order`, `history_trims_to_50` (push 55 → len 50, newest first), `delete_room_cascades` (queue/history gone), `sponsor_cache_age` (put at t=100, get with min 50 → Some, min 150 → None).
- [ ] **Step 2: Run** → FAIL. **Step 3: Implement.** **Step 4: Run** → PASS.

### Task 4: YouTube ID parsing

**Files:**
- Create: `src/youtube/mod.rs`, `src/youtube/ids.rs`

**Interfaces:**
- Produces: `pub struct VideoId(String)` (Clone, Eq, Hash, Serialize as string, `pub fn parse(s) -> Option<Self>`, `as_str()`, `watch_url() -> "https://www.youtube.com/watch?v=<id>"`, `thumb_url() -> "https://i.ytimg.com/vi/<id>/mqdefault.jpg"`); `pub struct PlaylistId(String)` (`url() -> "https://www.youtube.com/playlist?list=<id>"`); `pub enum YtRef { Video(VideoId), Playlist(PlaylistId) }`; `pub fn parse_youtube_url(input: &str) -> Option<YtRef>`.
- Rules: hosts `youtube.com`, `www.`, `m.`, `music.`, `youtu.be`, `youtube-nocookie.com`; paths `/watch?v=`, `/shorts/<id>`, `/embed/<id>`, `/live/<id>`, `/v/<id>`, `youtu.be/<id>`, `/playlist?list=`. `watch?v=X&list=Y` → `Video(X)`. A bare 11-char ID is accepted as a video. Anything else → None.

- [ ] **Step 1: Write failing tests:** `parses_all_forms` (table of ≥ 10 URLs incl. `https://youtu.be/jNQXAC9IVRw?t=5`, `https://www.youtube.com/shorts/jNQXAC9IVRw`, `https://music.youtube.com/watch?v=jNQXAC9IVRw&list=PL1234567890`, `https://www.youtube.com/playlist?list=PLabcdefghij`), `rejects_bad` (`https://evil.com/watch?v=jNQXAC9IVRw`, `--exec=rm`, `https://youtu.be/short`, `https://www.youtube.com/watch?v=jNQXAC9IVRw;rm`, `javascript:alert(1)`, `""`), `canonical_urls`.
- [ ] **Step 2–4:** FAIL → implement (use `url::Url`) → PASS.

### Task 5: yt-dlp wrapper

**Files:**
- Create: `src/youtube/ytdlp.rs`

**Interfaces:**
- Consumes: `VideoId`, `PlaylistId` (Task 4), `YtdlpConfig` (Task 1).
- Produces:
  - `pub enum TrackKind { Video, Audio }`
  - `pub struct StreamFormat { pub itag: String, pub kind: TrackKind, pub mime: &'static str, pub codecs: String, pub family: &'static str, pub width: Option<u32>, pub height: Option<u32>, pub fps: Option<f32>, pub bandwidth: u64, pub filesize: Option<u64>, pub url: String, pub headers: Vec<(String,String)> }` — `family` ∈ `"av01" | "vp09" | "avc1" | "opus" | "mp4a"`; `mime` from container (`mp4_dash`→`video/mp4`, `webm_dash`→`video/webm`, `m4a_dash`→`audio/mp4`, audio webm → `audio/webm`); `bandwidth = round(tbr * 1000)`.
  - `pub struct VideoInfo { pub id: VideoId, pub title: String, pub duration: f64, pub is_live: bool, pub formats: Vec<StreamFormat>, pub expires_at: u64 }` (`expires_at` = min `expire=` query param over kept URLs; fallback now+5 h)
  - `pub struct PlaylistItem { pub id: VideoId, pub title: String, pub duration: Option<f64> }`
  - `pub struct Progress { pub downloaded: u64, pub total: Option<u64>, pub speed: Option<f64>, pub eta: Option<u64>, pub format_id: String }`
  - `#[derive(thiserror::Error)] pub enum YtdlpError { Unavailable(String), LoginRequired, Live, Timeout, Failed(String) }` with German `Display` (`"Video nicht verfügbar"`, `"Anmeldung erforderlich"`, `"Livestreams werden nicht unterstützt"`, `"Zeitüberschreitung bei yt-dlp"`, `"yt-dlp-Fehler: …"`)
  - `pub fn parse_info_json(json: &str, max_height: u32) -> Result<VideoInfo, YtdlpError>` — keep only `protocol == "https"`, container ends `_dash`, `has_drm != true`, height ≤ max_height for video; drop format_ids containing `-drc`; for format_ids of shape `<itag>-<n>` (multi-language audio) keep only the highest `language_preference` per itag and strip the suffix; `is_live || live_status in ["is_live","is_upcoming"]` → `Err(Live)`.
  - `pub fn parse_flat_playlist(json: &str, limit: usize) -> Vec<PlaylistItem>` — skip entries with invalid ids or titles `[Private video]` / `[Deleted video]`.
  - `pub fn parse_progress_line(line: &str) -> Option<Progress>` — lines from template `RTPROG %(progress.downloaded_bytes)s %(progress.total_bytes)s %(progress.total_bytes_estimate)s %(progress.speed)s %(progress.eta)s %(info.format_id)s` (`NA` = None).
  - `pub fn classify_error(stderr: &str) -> YtdlpError` — `"Sign in to confirm"`/`"age"`/`"members-only"` → LoginRequired; `"Video unavailable"`/`"Private video"`/`"removed"` → Unavailable(last ERROR line); `"live event"` → Live; else Failed(last ERROR line, ≤ 200 chars).
  - `pub struct Ytdlp { cfg: YtdlpConfig }`; `impl Ytdlp { pub fn base_args(&self) -> Vec<String>; pub async fn resolve(&self, id: &VideoId, max_height: u32) -> Result<VideoInfo, YtdlpError>; pub async fn playlist(&self, id: &PlaylistId, limit: usize) -> Result<Vec<PlaylistItem>, YtdlpError>; pub async fn update(&self) }`
  - `base_args` = `["--ignore-config","--no-warnings","--js-runtimes",<js_runtime>] + ["--cookies",p] if set + extra_args`. Resolve: `base + ["-J","--no-playlist",watch_url]`, timeout 60 s, `kill_on_drop(true)`. Playlist: `base + ["-J","--flat-playlist","--playlist-end",limit,url]`, timeout 60 s.

- [ ] **Step 1: Write failing tests** (fixture `tests/fixtures/ytdlp_info.json`):
  - `parses_fixture`: title "Me at the zoo", duration 19.0; kept itags = {`395`,`242`,`278`,`133`,`134`,`160`,`249`,`250`,`251`,`139`,`140`} (no `-drc`, no HLS, no `18`); `395` family `av01`, mime `video/mp4`, codecs starts with `av01.`; `251` family `opus`, mime `audio/webm`; `140` family `mp4a`, mime `audio/mp4`; `expires_at == 1797743330`.
  - `max_height_filters`: with max 144 → video itags only `{160, 278}`.
  - `live_rejected`: fixture with `is_live: true` → `Err(Live)`.
  - `multilang_audio_keeps_preferred`: synthetic formats `251-0` (pref −1), `251-1` (pref 10) → one `251` with the pref-10 URL.
  - `progress_lines`: `"RTPROG 1024 2048 NA 512.5 3 395"` → downloaded 1024, total Some(2048), speed Some(512.5), eta Some(3), format "395"; `"RTPROG 10 NA 4000 NA NA 251"` → total Some(4000); `"[download] 5%"` → None.
  - `classifies_errors`: three stderr samples → LoginRequired / Unavailable / Failed.
  - `flat_playlist_skips_private`: synthetic JSON with 3 entries (one `[Private video]`, one bad id) → 1 item; limit respected.
  - `base_args_include_runtime_and_cookies`.
- [ ] **Step 2–4:** FAIL → implement → PASS. Manual check (not a test): with the scratch yt-dlp, `RT_YTDLP=<path> RT_JS_RUNTIME=node` resolve `jNQXAC9IVRw` via a `#[ignore]` test `live_resolve` → formats non-empty.

### Task 6: Index probing

**Files:**
- Create: `src/media/mod.rs` (module decl only so far), `src/media/probe.rs`

**Interfaces:**
- Produces:
  - `#[derive(Clone, Copy, Debug, PartialEq)] pub struct IndexInfo { pub init: (u64, u64), pub index: (u64, u64) }` (inclusive ranges)
  - `pub enum Probe { Done(IndexInfo), NeedBytes { offset: u64, len: u64 }, Invalid(String) }`
  - `pub fn probe_mp4(buf: &[u8], buf_offset: u64) -> Probe` — walk top-level boxes (32-bit and 64-bit `size==1` sizes); init = `0..=end_of_moov`; index = the `sidx` box. Box header or `sidx` not fully in buffer → `NeedBytes` from that box; `moof`/`mdat` before `sidx` → `Invalid`.
  - `pub fn probe_webm(buf: &[u8], buf_offset: u64) -> Probe` — parse EBML header, `Segment` (0x18538067, data start S); walk Segment children: if `Cues` (0x1C53BB6B) is found → init = `0..=cues_start-1`, index = Cues element; if a `Cluster` (0x1F43B675) comes first → read `SeekHead` (0x114D9B74) Seek entries (SeekID 0x53AB, SeekPosition 0x53AC) for Cues → `NeedBytes { offset: S + pos, len: 4096 }`, and when called again with that buffer (`buf_offset = S + pos`) return Done with init = `0..=first_cluster-1`. Unknown-size elements → Invalid.
  - `pub async fn probe_with<F, Fut>(container_is_webm: bool, mut fetch: F) -> anyhow::Result<IndexInfo> where F: FnMut(u64, u64) -> Fut, Fut: Future<Output = anyhow::Result<Bytes>>` — fetch(0, 4096), loop on NeedBytes (max 4 rounds), error on Invalid.

  For the second WebM case, `probe_webm` needs the first-cluster offset from the head buffer; `probe_with` keeps the head buffer and passes both: signature detail is the implementer's, behaviour is fixed by the tests.

- [ ] **Step 1: Write failing tests** using the four fixtures (values from the fixture table): `mp4_av1`, `mp4_aac`, `webm_vp9`, `webm_opus` → `Done` with exact ranges; `mp4_truncated` (first 720 bytes of the AV1 head) → `NeedBytes { offset: 700, .. }`; `garbage` (4096 zero bytes) → `Invalid`; `webm_cues_at_end` (synthetic: EBML + Segment + SeekHead pointing Cues to offset 5000 relative to S, Info, Tracks, Cluster; second buffer contains a Cues element of size 20) → first call NeedBytes at `S+5000`, `probe_with` result init `0..=first_cluster-1`, index `S+5000..=S+5000+hdr+20-1`; `probe_with_fetches_more` (mp4 head served in 720-byte pieces by a closure) → same result as `mp4_av1`.
- [ ] **Step 2–4:** FAIL → implement → PASS.

### Task 7: MPD builder

**Files:**
- Create: `src/media/mpd.rs`

**Interfaces:**
- Consumes: `StreamFormat` (Task 5), `IndexInfo` (Task 6)
- Produces:
  - `pub struct MpdTrack { pub fmt: StreamFormat, pub index: IndexInfo, pub url: String }`
  - `pub fn pick_families(tracks: &[MpdTrack], video_pref: &[&str], audio_pref: &[&str]) -> (Option<&'static str>, Option<&'static str>)` — first preferred family that has tracks; fallback order `av01, vp09, avc1` / `opus, mp4a` if no preferred one exists.
  - `pub fn build_mpd(duration: f64, tracks: &[MpdTrack], video_family: Option<&str>, audio_family: Option<&str>) -> String` — static MPD, `profiles="urn:mpeg:dash:profile:isoff-on-demand:2011"`, `mediaPresentationDuration` as `PT{secs:.3}S`, one Period, one AdaptationSet per included family (`contentType`, `mimeType`, `subsegmentAlignment="true"`), Representations sorted by bandwidth ascending with `id` = itag, `codecs`, `bandwidth`, `width`/`height`/`frameRate` (video), `audioSamplingRate` omitted, `<BaseURL>` (XML-escaped), `<SegmentBase indexRange="a-b"><Initialization range="c-d"/></SegmentBase>`.

- [ ] **Step 1: Write failing tests:** `mpd_contains_expected` (tracks from fixture info + fixture index for 395/278/251/140; families `vp09`+`opus`) → contains `mediaPresentationDuration="PT19.000S"`, exactly one `<AdaptationSet` with `mimeType="video/webm"`, one with `mimeType="audio/webm"`, `indexRange="217-265"`, `<Initialization range="0-216"/>`, no `av01`; URL with `&` is escaped as `&amp;`. `pick_families_fallback`: prefs `["av01"]` with only vp09/avc1 tracks → `vp09`. `mpd_parses_as_xml` (well-formedness check by a tiny tag-balance check or `quick-xml` dev-dependency).
- [ ] **Step 2–4:** FAIL → implement (string building, `format!`) → PASS.

### Task 8: Chunk cache

**Files:**
- Create: `src/media/cache.rs`

**Interfaces:**
- Produces:
  - `pub const CHUNK_SIZE: u64 = 1 << 20;`
  - `#[derive(Clone, Hash, Eq, PartialEq)] pub struct ChunkKey { pub video: VideoId, pub itag: String, pub index: u64 }` — file path `cache_dir/chunks/<video>/<itag>/<index>`.
  - `pub struct ChunkCache`; `impl ChunkCache { pub async fn open(dir: PathBuf, max_bytes: u64) -> anyhow::Result<Arc<Self>>; pub async fn get_or_fetch<F, Fut>(self: &Arc<Self>, key: ChunkKey, fetch: F) -> anyhow::Result<Bytes> where F: FnOnce() -> Fut, Fut: Future<Output = anyhow::Result<Bytes>> + Send + 'static; pub fn contains(&self, key: &ChunkKey) -> bool; pub fn set_pinned(&self, videos: HashSet<VideoId>); pub fn register_external(&self, video: &VideoId, path: PathBuf, size: u64); pub fn used_bytes(&self) -> u64 }`
  - Single-flight: in-flight map `ChunkKey → futures::future::Shared<BoxFuture<Result<Bytes, Arc<anyhow::Error>>>>`; the fetch runs in a spawned task so a dropped requester does not cancel it. Write via temp file + rename. On `open`, rebuild index from disk (mtime = last access). Eviction after each insert: while `used > max`, remove least-recently-used entry whose video is not pinned. `register_external` adds download directories as one evictable entry (Task 10).

- [ ] **Step 1: Write failing tests** (tempdir): `miss_then_hit` (fetch counter 1 after two gets, second served from disk), `concurrent_gets_fetch_once` (20 concurrent gets on the same key, fetch sleeps 50 ms, counter == 1, all results equal), `fetch_error_not_cached` (first fetch errs → error; second get fetches again), `lru_eviction_respects_pins` (max 3 MiB; insert 4 chunks of videos A,B,C,D (1 MiB each) with A pinned → A remains, B evicted), `reopen_rebuilds_index` (insert, drop, reopen → `contains` true, `used_bytes` equal).
- [ ] **Step 2–4:** FAIL → implement → PASS.

### Task 9: Media manager, access control, HTTP endpoints

**Files:**
- Create: `src/media/access.rs`, `src/media/manager.rs`, `src/media/http.rs`; Modify: `src/media/mod.rs`, `src/app.rs`
- Test: `tests/media_proxy.rs`, `tests/support/mod.rs`

**Interfaces:**
- Consumes: Tasks 2, 5, 6, 7, 8.
- Produces:
  - In `media/mod.rs`:
    - `#[derive(Clone, Serialize)] #[serde(tag = "state", rename_all = "snake_case")] pub enum MediaStatus { Unknown, Resolving, Streamable, NotStreamable { reason: String }, Downloading { percent: f32, speed: Option<f64>, eta: Option<u64> }, Downloaded, Failed { reason: String } }`
    - `#[derive(Clone, Serialize)] pub struct VideoMeta { pub id: VideoId, pub title: String, pub duration: f64 }`
    - `#[async_trait] pub trait Resolver: Send + Sync { async fn resolve(&self, id: &VideoId) -> Result<VideoInfo, YtdlpError>; async fn playlist(&self, id: &PlaylistId) -> Result<Vec<PlaylistItem>, YtdlpError>; }` — `impl Resolver for Ytdlp` (uses cfg max_height, limit 200).
    - `#[async_trait] pub trait MediaService: Send + Sync { async fn lookup(&self, r: &YtRef) -> Result<Vec<VideoMeta>, String>; async fn prepare(&self, id: &VideoId) -> MediaStatus; fn status(&self, id: &VideoId) -> MediaStatus; fn subscribe(&self) -> broadcast::Receiver<(VideoId, MediaStatus)>; async fn start_download(&self, id: &VideoId) -> Result<(), String>; fn cancel_download(&self, id: &VideoId); }`
  - `access.rs`: `#[derive(Default)] pub struct AccessList { .. }` with `pub fn set_room(&self, room: i64, videos: HashSet<VideoId>)`, `pub fn remove_room(&self, room: i64)`, `pub fn allows(&self, room: i64, video: &VideoId) -> bool`, `pub fn revoke(&self, sid: &str, until: u64)`, `pub fn is_revoked(&self, sid: &str) -> bool`, `pub fn pinned(&self) -> HashSet<VideoId>` (current videos of all rooms; rooms report current video via `set_current(room, Option<VideoId>)`).
  - `manager.rs`: `pub struct MediaManager`; `impl MediaManager { pub fn new(resolver: Arc<dyn Resolver>, http: reqwest::Client, cache: Arc<ChunkCache>) -> Arc<Self>; pub async fn manifest(&self, id: &VideoId, video_pref: &[&str], audio_pref: &[&str], token: &str) -> anyhow::Result<String>; pub async fn range(self: &Arc<Self>, id: &VideoId, itag: &str, start: u64, end: Option<u64>) -> Result<RangeBody, RangeError> }` and `impl MediaService for MediaManager`.
    - `pub struct RangeBody { pub start: u64, pub end: u64, pub total: u64, pub content_type: &'static str, pub body: axum::body::Body }` (body = stream over chunks; local files for downloaded videos via `tokio::fs` seek+take stream)
    - `pub enum RangeError { NotFound, Unsatisfiable { total: u64 }, Upstream(String) }`
    - Per video entry: resolved `VideoInfo` + `HashMap<itag, IndexInfo>`, single-flight resolve (`tokio::sync::OnceCell`-like via `Shared` future); entry considered stale at `expires_at - 1800`. `prepare` = resolve + probe all kept formats concurrently (max 8 parallel); no usable video or audio track or every probe failing → `NotStreamable { reason: "Dieses Video kann gerade nicht gestreamt werden." }`; `YtdlpError` → `Failed { reason: e.to_string() }`; downloaded → `Downloaded`. Status changes are sent on the broadcast channel (capacity 256).
    - Upstream chunk fetch: `GET url` with format headers + `Range: bytes=a-b`; 403/410 → mark entry stale, re-resolve once, retry; other non-2xx → `Upstream`. After serving chunk N, spawn prefetch of N+1, N+2 (bounded by total).
    - `total` = `filesize` or `Content-Range` total from the first chunk fetch.
    - `lookup(Video)` = resolve (cached) → one `VideoMeta`; `lookup(Playlist)` = `playlist()` metas (duration 0 when unknown).
  - `http.rs`: `pub fn routes() -> Router<AppState>`: `GET /media/{video}/manifest.mpd?t=&v=&a=` (`v`,`a` comma lists of families; content-type `application/dash+xml`; `Cache-Control: no-store`), `GET /media/{video}/{itag}?t=` (requires `Range`; responds 206 with `Content-Range`, `Accept-Ranges: bytes`, `Content-Length`; no Range → 200 whole file streamed), `GET /thumb/{video}?t=` (fetch `thumb_url`, cache on disk `cache_dir/thumbs/<id>.jpg`, `Cache-Control: max-age=86400`).
    - Token check for all three: `MediaTokenKey::verify(t, now)` → claims; `!is_revoked(sid)`; `access.allows(room, video)`; else 403.
    - `pub fn parse_range(h: &str, total: Option<u64>) -> Result<(u64, Option<u64>), ()>` — single range only; `bytes=a-b`, `bytes=a-`; suffix ranges (`bytes=-n`) rejected.
  - `AppState` gains `db: Db, media: Arc<MediaManager>, access: Arc<AccessList>, tokens: Arc<MediaTokenKey>, http: reqwest::Client`.
- `tests/support/mod.rs`: `pub async fn fake_upstream(files: HashMap<String, Vec<u8>>) -> (SocketAddr, Arc<FakeStats>)` (axum server: `GET /videoplayback?itag=X` honours Range, counts hits per itag, can be told to answer 403 for the next N requests via `FakeStats::fail_next(n)`); `pub struct FakeResolver` (returns fixture `VideoInfo` with URLs rewritten to the fake upstream, counts resolves); `pub fn fixture_file(itag) -> Vec<u8>` (fixture head padded with deterministic bytes to the fixture `filesize`; for itags without fixture head use the AV1/VP9/Opus/AAC head of the same container).

- [ ] **Step 1: Write failing tests** in `tests/media_proxy.rs` (build the app router with fake resolver + fake upstream; obtain a token via `MediaTokenKey::sign` for room 1 and `access.set_room(1, {jNQXAC9IVRw})`):
  - `manifest_ok`: GET manifest `v=vp09&a=opus` → 200, body contains `indexRange="217-265"`.
  - `range_served_and_cached`: GET itag 395 `Range: bytes=0-99` → 206, `Content-Range: bytes 0-99/223779`, body == fixture[0..100]; repeat → upstream hits for 395 unchanged (only prefetch hits allowed: total hits ≤ 1 + probe hit + 2 prefetch).
  - `range_crosses_chunks`: synthetic large file (3 MiB) itag 278 → `bytes=1048000-1049999` equals source slice.
  - `range_reresolves_on_403`: `fail_next(1)` before an uncached range → 206 OK, resolver count == 2.
  - `bad_ranges_rejected`: `bytes=abc` → 400; `bytes=999999999-` → 416 with `Content-Range: bytes */223779`; `bytes=0-1,5-6` → 400; `bytes=-500` → 400; upstream hit count unchanged.
  - `token_required`: no token → 403; token of room 2 → 403; revoked sid → 403; video not in access list → 403.
  - `not_streamable_status`: resolver returning only HLS formats → `prepare` == `NotStreamable`.
- [ ] **Step 2–4:** FAIL → implement → PASS.

### Task 10: Download fallback

**Files:**
- Create: `src/media/download.rs`; Modify: `src/media/manager.rs`
- Test: `tests/download.rs` (fake yt-dlp shell script in tempdir)

**Interfaces:**
- Consumes: `Ytdlp::base_args`, `parse_progress_line`, `probe_with`, `ChunkCache::register_external`.
- Produces:
  - `pub struct LocalTrack { pub fmt: StreamFormat /* url = "" */, pub path: PathBuf, pub index: IndexInfo }`
  - `pub struct Downloads { .. }`; `impl Downloads { pub fn new(ytdlp: Ytdlp, ffmpeg: PathBuf, dir: PathBuf, max_height: u32) -> Arc<Self>; pub fn start(self: &Arc<Self>, id: &VideoId, on: mpsc::UnboundedSender<DownloadEvent>) -> Result<(), String>; pub fn cancel(&self, id: &VideoId); pub fn local(&self, id: &VideoId) -> Option<Vec<LocalTrack>>; pub async fn scan_existing(&self) }`
  - `pub enum DownloadEvent { Progress { percent: f32, speed: Option<f64>, eta: Option<u64> }, Done(Vec<LocalTrack>), Failed(String) }`
  - Command: `base_args + ["--newline","--no-simulate","--progress-template","download:RTPROG …","--print","after_move:RTFILE %(format_id)s|%(ext)s|%(vcodec)s|%(acodec)s|%(width)s|%(height)s|%(tbr)s|%(filepath)s","-f",FMT,"-o","<dir>/<id>/%(format_id)s.%(ext)s",watch_url]` with `FMT = "bv*[vcodec^=avc1][height<=H],bv*[vcodec~='^(vp0?9|av01)'][height<=H]/bv*[height<=H],ba[acodec=opus]/ba,ba[acodec^=mp4a]/ba"`. Duplicate format ids → keep one. Percent = sum(downloaded)/sum(total or estimate) over format ids seen so far, monotonic non-decreasing.
  - After download, per file: `probe_with` over the local file; failure → `ffmpeg -y -i in -map 0 -c copy -f mp4 -movflags frag_keyframe+empty_moov+default_base_moof+global_sidx out.mp4` (no re-encode), then probe again; remuxed VP9 gets codecs `vp09.00.50.08`, opus in mp4 stays `opus`, mime switches to `video/mp4` / `audio/mp4`. Write `<dir>/<id>/tracks.json` (LocalTrack list) so `scan_existing` restores them after restart; register directory size with `ChunkCache::register_external`.
  - One download per video (second `start` → Ok, no new process). Cancel kills the child and deletes the directory.
  - Manager integration: `MediaManager::new` gains a fourth parameter `downloads: Arc<Downloads>` (update Task 9 call sites and test support); `start_download` → status `Downloading{..}` updates → `Downloaded` (broadcast); `manifest`/`range` prefer local tracks when present.

- [ ] **Step 1: Write failing tests** with a fake `yt-dlp` script (bash, `#!/bin/sh`, prints two `RTPROG` lines, copies fixture heads padded to 64 KiB into `-o` target paths for `395.mp4` and `251.webm`, prints two `RTFILE` lines):
  - `download_reports_progress_and_tracks`: events contain ≥ 1 Progress with percent in (0,100], then `Done` with 2 tracks whose `index` equal the fixture values.
  - `download_restored_after_restart`: new `Downloads` on same dir + `scan_existing` → `local(id)` Some with 2 tracks.
  - `cancel_removes_dir`: fake script sleeps 10 s; cancel → dir gone within 1 s, event `Failed("Abgebrochen")`.
  - `remux_when_index_missing` (`#[ignore]` unless `ffmpeg` on PATH; run it here, ffmpeg is installed): generate a 2-s test video with `ffmpeg -f lavfi -i testsrc=d=2 -c:v libx264 -f mpegts in.ts`, run the remux function → result probes `Done`.
- [ ] **Step 2–4:** FAIL → implement → PASS (`cargo test -- --include-ignored remux`).

### Task 11: SponsorBlock

**Files:**
- Create: `src/sponsorblock.rs`

**Interfaces:**
- Produces:
  - `#[derive(Clone, Serialize, Deserialize, PartialEq)] pub struct Segment { pub uuid: String, pub category: String, pub action: SegAction, pub start: f64, pub end: f64 }`; `#[serde(rename_all = "lowercase")] pub enum SegAction { Skip, Mute, Full, Poi, Chapter }` (unknown action types are dropped while parsing)
  - `pub const ALL_CATEGORIES: [&str; 8] = ["sponsor","selfpromo","interaction","intro","outro","preview","filler","music_offtopic"];`
  - `pub fn hash_prefix(id: &VideoId) -> String` (first 4 hex chars of SHA-256 of the id string)
  - `pub fn parse_hash_response(json: &str, id: &VideoId) -> Vec<Segment>` (select the matching `videoID`, sort by start)
  - `#[async_trait] pub trait SegmentSource: Send + Sync { async fn segments(&self, id: &VideoId) -> Vec<Segment>; }`
  - `pub struct SponsorBlock { http, base: String, db: Db }` implementing `SegmentSource`: DB cache (1 h) → `GET {base}/api/skipSegments/{prefix}?categories=<json ALL_CATEGORIES>&actionTypes=["skip","mute","full"]`; 404 → empty (cached); network error → empty (not cached), logged.
  - `pub fn filter_for_room(segs: &[Segment], cats: &[String]) -> Vec<Segment>`

- [ ] **Step 1: Write failing tests:** `hash_prefix_known` (`jNQXAC9IVRw` → compute expected in test via sha2 and also assert length 4), `parses_and_filters` (synthetic response with two videos, segment with `actionType:"skip"` and `"mute"` and `"poi"` (poi dropped from skip list but kept as Poi) → only matching video, sorted), `filter_by_room_categories`, `fetch_uses_cache` (fake HTTP server counting hits: two calls → 1 hit), `not_found_is_empty`.
- [ ] **Step 2–4:** FAIL → implement → PASS.

### Task 12: Room logic (pure)

**Files:**
- Create: `src/room/mod.rs`, `src/room/logic.rs`

**Interfaces:**
- Consumes: `VideoId`, `Segment`, `SegAction`.
- Produces:
  - `#[derive(Clone, Serialize)] pub struct Playback { pub video: Option<VideoId>, pub playing: bool, pub position: f64, pub updated_at: f64, pub duration: f64 }` with `pub fn position_at(&self, now: f64) -> f64` (clamped to `[0, duration]` when duration > 0), `play(now)`, `pause(now)`, `seek(pos, now)` (clamp), `load(video, duration, now)` (paused at 0).
  - `#[derive(Clone, Serialize)] pub struct QueueEntry { pub id: u64, pub video: VideoId, pub title: String, pub duration: f64, pub added_by: String }`
  - `#[derive(Default)] pub struct Queue { pub entries: Vec<QueueEntry>, next_id: u64 }` with `push(video, title, duration, added_by) -> u64`, `remove(id) -> Option<QueueEntry>`, `move_to(id, index)` (clamped), `take(id) -> Option<QueueEntry>`, `pop_front() -> Option<QueueEntry>`, `from_stored(Vec<StoredEntry>) -> Queue`, `to_stored() -> Vec<StoredEntry>`.
  - `pub struct SkipState { suppressed: HashSet<String> }` with `pub fn reset(&mut self)`, `pub fn suppress(&mut self, uuid)`, and:
    - `pub fn on_manual_seek(&mut self, segs: &[Segment], pos: f64)` — suppress every Skip segment containing `pos` (start ≤ pos < end).
    - `pub fn next_skip<'a>(&self, segs: &'a [Segment], pos: f64) -> Option<&'a Segment>` — first `SegAction::Skip` segment, not suppressed, with `end > pos + 0.05` and `start >= pos - 0.05` … or containing pos when playback reached it naturally (`start <= pos < end` counts: the timer fires slightly late).
  - `pub enum SkipOutcome { SeekTo(f64), Advance }` and `pub fn skip_outcome(seg: &Segment, duration: f64) -> SkipOutcome` — `seg.end >= duration - 0.5` → Advance.

- [ ] **Step 1: Write failing tests:** `position_advances_only_when_playing`, `seek_clamps`, `queue_ops` (push 3, move last to 0, remove middle, pop_front order), `manual_seek_suppresses_segment` (segs [10,20) skip; on_manual_seek(15) → next_skip(15) is None; next segment [30,40) still returned), `next_skip_ignores_mute_and_past` (mute segment ignored; segment ending before pos ignored), `skip_to_end_means_advance` (duration 100, seg [90, 100] → Advance; seg [50, 60] → SeekTo(60.0)), `queue_roundtrip_stored`.
- [ ] **Step 2–4:** FAIL → implement → PASS.

### Task 13: Room actor and WebSocket protocol

**Files:**
- Create: `src/room/protocol.rs`, `src/room/actor.rs`, `src/room/ws.rs`; Modify: `src/app.rs`
- Test: `tests/room_ws.rs`

**Interfaces:**
- Consumes: Tasks 2, 3, 9 (`MediaService`, `AccessList`, `MediaTokenKey`), 11 (`SegmentSource`, `filter_for_room`), 12.
- Produces:
  - `protocol.rs` — JSON, `#[serde(tag = "t", rename_all = "snake_case")]`:
    - `ClientMsg`: `Hello { name: Option<String>, client_id: String, tab_id: String }`, `Ping { c: f64 }`, `Play`, `Pause`, `Seek { pos: f64 }`, `Next`, `PlayNow { entry: u64 }`, `Add { url: String }`, `Remove { entry: u64 }`, `Move { entry: u64, to: usize }`, `Requeue { video: String }`, `Status { state: MemberState }`, `Ended { video: String }`, `Chat { text: String }`, `Rename { name: String }`, `UndoSkip { uuid: String }`, `Download { video: String }`, `CancelDownload { video: String }`, `Kick { member: u64, relink: bool }`, `SetCategories { categories: Vec<String> }`, `RefreshToken`.
    - `MemberState`: `Loading | Ready | Playing | Buffering`.
    - `ServerMsg`: `Welcome { you: u64, owner: bool, room: RoomInfo, members: Vec<MemberInfo>, playback: Playback, queue: Vec<QueueEntry>, history: Vec<HistoryItem>, chat: Vec<ChatLine>, media_token: String, server_time: f64, media: Vec<(String, MediaStatus)>, segments: Vec<Segment> }`, `Pong { c: f64, s: f64 }`, `Playback { playback: Playback }`, `Queue { queue: Vec<QueueEntry> }`, `History { history: Vec<HistoryItem> }`, `Members { members: Vec<MemberInfo> }`, `Chat { line: ChatLine }`, `Segments { video: String, segments: Vec<Segment> }`, `Media { video: String, status: MediaStatus }`, `Skipped { uuid: String, category: String, from: f64, to: f64 }`, `Token { media_token: String }`, `Invite { url: String }` (owner only), `Room { room: RoomInfo }`, `Kicked`, `Deleted`, `Error { message: String }`.
    - `RoomInfo { name, categories: Vec<String> }`, `MemberInfo { id, name, avatar: Option<String>, owner: bool, discord: bool, state: MemberState }`, `ChatLine { ts: f64, from: Option<String> /* None = system */, text: String }`, `HistoryItem { video, title, duration }`.
  - `actor.rs`:
    - `pub struct RoomDeps { pub db: Db, pub media: Arc<dyn MediaService>, pub segments: Arc<dyn SegmentSource>, pub access: Arc<AccessList>, pub tokens: Arc<MediaTokenKey>, pub cfg: Arc<Config>, pub ready_timeout: Duration }`
    - `pub struct Rooms { .. }`; `impl Rooms { pub fn new(deps: RoomDeps) -> Arc<Self>; pub async fn handle(self: &Arc<Self>, room_id: i64) -> anyhow::Result<RoomHandle>; pub async fn delete(&self, room_id: i64); pub async fn invite_changed(&self, room_id: i64, url: String); pub fn online_count(&self, room_id: i64) -> usize }` (actor spawned lazily, loads `RoomRow`, queue, history from DB; stops 60 s after the last member left, persisting state).
    - `pub struct JoinInfo { pub name: String, pub client_id: String, pub tab_id: String, pub discord: Option<(u64, Option<String> /* avatar url */)>, pub ip: IpAddr }`
    - `impl RoomHandle { pub async fn join(&self, info: JoinInfo, out: mpsc::Sender<ServerMsg>) -> Result<u64, String>; pub async fn send(&self, member: u64, msg: ClientMsg); pub async fn leave(&self, member: u64) }`
    - Behaviour (each is tested below or by Review Focus):
      - Join: banned client id → `Err("Du wurdest aus diesem Raum entfernt.")`; name deduped via `dedupe_name`; sid = `random_token()`; member gets `Welcome` with media token `{room, sid, exp: now+12h}`; owner = discord id == room owner; everyone else gets `Members` + system chat `"<name> ist beigetreten"`.
      - Control commands from anyone (rate-limited 10/s → `Error("Zu viele Befehle")`); each change broadcasts `Playback`/`Queue` and a system chat line (`"<name> hat pausiert"`, `"<name> hat auf 12:34 gespult"`, `"<name> hat „<title>“ hinzugefügt"`, …). Manual `Seek` calls `SkipState::on_manual_seek`.
      - `Add`: `parse_youtube_url` → None → `Error("Ungültiger YouTube-Link")`; `media.lookup` in a spawned task (don't block the actor) → results pushed via an internal command; nothing playing → load first added entry.
      - Loading a video: `Playback::load`, `media.prepare` (spawned), fetch segments (spawned) → `Segments` broadcast (filtered by room categories); set all members' state to Loading; start when every member reported `Ready` for this video or after `ready_timeout` (then `play(now)`), but only if the media status is `Streamable`/`Downloaded`; otherwise stay paused and the client shows the download button.
      - Prefetch: whenever the queue head changes, call `media.prepare` for it (spawned, result ignored).
      - Skip timer: while playing, compute `next_skip` and sleep until `start` (server time); on fire → `skip_outcome` → seek for all + `Skipped` + system chat `"Sponsor übersprungen (23 s)"` (category name in German: Sponsor, Eigenwerbung, Interaktion, Intro, Outro, Vorschau, Füllmaterial, Musik: kein Musikteil) or advance. `UndoSkip` → suppress uuid, seek to segment start.
      - End: `Ended { video }` from any member when video matches and `position_at(now) >= duration - 1.0` or a server timer at `duration` → push history, load next or pause at end.
      - Empty room → `pause(now)` and persist position (`save_playback`) immediately; also persist every 5 s while playing.
      - Owner-only: `Kick { relink }` → target gets `Kicked`, connection closed, `access.revoke(sid, exp)`, client id appended to `banned`; relink → new invite token in DB, banned list cleared (fresh link, fresh bans) **except** the kicked id stays, owner gets `Invite { url }`. `SetCategories` → validate against `ALL_CATEGORIES`, persist, broadcast `Room` + recomputed `Segments`. Non-owner → `Error("Nur der Raumbesitzer darf das")`.
      - `Download`/`CancelDownload` → `media.start_download` / `cancel_download`; media status broadcast events for videos in this room (current/queue) are forwarded as `Media`.
      - `RefreshToken` → `Token`.
      - Chat: `validate`-like trim, 1..=500 chars, rate limit 5/5 s; ring of 100.
      - Access list: after every change, `access.set_room(room, current ∪ queue ∪ history)` and `set_current`.
      - Delete → every member gets `Deleted`, connections closed, `access.remove_room`, all sids revoked.
  - `ws.rs`: `GET /ws/{token}` — looks up room by invite token (unknown → 404 before upgrade), per-IP join limiter (20/min), upgrades; first frame must be `Hello` within 10 s; logged-in session (cookie) → Discord name/avatar override the guest name; otherwise `validate_name(name)` (error → `Error` + close). Writer task forwards `ServerMsg`; reader parses `ClientMsg` (invalid JSON → `Error("Ungültige Nachricht")`, ignored). `Ping` answered directly with `Pong { c, s: now_secs() }` without the actor.
  - `AppState` gains `rooms: Arc<Rooms>`.

- [ ] **Step 1: Write failing tests** in `tests/room_ws.rs` (real server on 127.0.0.1:0, `FakeMedia` implementing `MediaService` (lookup → title "Video <id>", duration 100; prepare → Streamable; counts calls), `FakeSegments` returning `[sponsor skip 10–12, intro 50–55]`, `ready_timeout = 200 ms`; room created directly via `q::create_room`):
  - `join_and_welcome`: client A Hello{name "Anna"} → Welcome with `members.len()==1`, media token verifies for this room; client B Hello{name "anna"} → B's Welcome lists names `Anna`, `anna (2)`; A receives `Members` and a system chat line containing `ist beigetreten`.
  - `unknown_room_404`: `/ws/doesnotexist` → HTTP 404.
  - `add_and_autostart`: A sends `Add{url:"https://youtu.be/jNQXAC9IVRw"}` → Queue/Playback with video loaded paused; after both send `Status{Ready}` → Playback playing within 100 ms.
  - `ready_timeout_starts_anyway`: only A ready → playing after ~200 ms.
  - `anyone_controls`: B (guest) sends Pause → both receive Playback with `playing == false`; Seek{30} → `position ≈ 30`.
  - `sponsor_skip_fires`: seek to 9.5, play → within 1 s both get `Skipped{from:10,to:12}` and Playback position ≈ 12; intro (not in default categories) never skipped.
  - `manual_seek_into_segment_not_skipped`: seek to 10.5, play → no `Skipped` within 2 s.
  - `undo_skip`: after a skip, `UndoSkip{uuid}` → Playback position ≈ 10, no second skip for that uuid.
  - `empty_room_pauses`: A alone, playing at ~5 s → A disconnects → new client C joins → Welcome playback `playing == false`, position within 0.5 s of where A left.
  - `kick_revokes`: owner joins via Discord identity (test-only `JoinInfo` path through `RoomHandle::join`), kicks B with relink → B gets `Kicked` and socket closes; B's sid `is_revoked`; B rejoin with same client id via new token → rejected with the German ban message; owner gets `Invite`.
  - `non_owner_cannot_kick`: B kicks A → `Error("Nur der Raumbesitzer darf das")`.
  - `chat_rate_limited`: 6 messages quickly → 5 broadcast, 1 `Error`.
  - `invalid_url_error`: `Add{url:"https://evil.com"}` → `Error("Ungültiger YouTube-Link")`.
  - `end_advances_queue`: two entries; `Ended` at position ≥ 99 → second entry loaded, history has first.
- [ ] **Step 2–4:** FAIL → implement → PASS.

### Task 14: Discord auth, sessions, dashboard API, CLI

**Files:**
- Create: `src/auth/mod.rs`, `src/auth/discord.rs`, `src/auth/session.rs`, `src/web.rs` (API part); Modify: `src/main.rs`, `src/app.rs`
- Test: `tests/auth_flow.rs` (fake Discord server via `RT_DISCORD_API_BASE`)

**Interfaces:**
- Consumes: Tasks 1–3, 13 (`Rooms::delete`, `invite_changed`, `online_count`).
- Produces:
  - `pub fn can_create(cfg: &DiscordConfig, user_id: u64, roles: Option<&[u64]>) -> bool` — user in allowlist OR (role_id set AND roles contain it).
  - Routes: `GET /auth/login` (random `state` stored in memory 10 min + `rt_oauth` cookie; redirect to `authorize_url?client_id&redirect_uri=<public>/auth/callback&response_type=code&scope=identify[+guilds.members.read]&state&prompt=none`), `GET /auth/callback?code&state` (state must match cookie and memory entry; `POST {api}/oauth2/token` form `grant_type=authorization_code`; `GET {api}/users/@me`; if guild configured `GET {api}/users/@me/guilds/{gid}/member` (404 → no roles); create session (30 days), set `rt_session`, redirect `/`), `POST /auth/logout`.
  - `pub struct CurrentUser { pub session: SessionRow }` axum extractor (optional variant `MaybeUser`); re-checks role when `role_checked_at` older than 600 s (refreshing the Discord token via `grant_type=refresh_token` if expired; failure → keep last value).
  - API: `GET /api/me` → `{logged_in, name, avatar, can_create}`; `GET /api/rooms` (owner's rooms: `{id, name, invite_url, online}`); `POST /api/rooms {name}` (1..=60 chars; 403 `{"error":"Du darfst keine Räume erstellen"}` if `!can_create`); `DELETE /api/rooms/{id}` (owner only → `Rooms::delete` + `q::delete_room`); `POST /api/rooms/{id}/invite` (owner only → new token, `Rooms::invite_changed`); `GET /api/random-name` → `{name}`; `GET /api/join/{token}` → `{room_name}` or 404. State-changing API calls require `Origin`/`Referer` host == public URL host (CSRF), else 403.
  - `GET /avatar/{user_id}/{hash}` — validate `hash` `^(a_)?[0-9a-f]{32}$`, fetch `https://cdn.discordapp.com/avatars/{id}/{hash}.png?size=64`, disk cache `cache_dir/avatars/`.
  - CLI: `rusttogether create-room --owner <discord_id> --name <name>` → prints invite URL (useful for admins and local testing).
  - `main.rs serve` spawns a task calling `Ytdlp::update()` every 24 h (first run 24 h after start; the egg startup already updates on boot).

- [ ] **Step 1: Write failing tests** (`tests/auth_flow.rs`, fake Discord with token/me/member endpoints):
  - `can_create_rules` (unit, in `discord.rs`): allowlist hit; role hit; neither; role configured but roles None → false.
  - `login_redirects_with_state`: `/auth/login` → 303, Location starts with authorize URL, contains `state=`, `Set-Cookie: rt_oauth=`.
  - `callback_creates_session_for_allowed_user`: fake user id in allowlist → 303 to `/`, `rt_session` cookie; `/api/me` with cookie → `can_create: true`.
  - `callback_rejects_bad_state`: mismatched state → 400.
  - `disallowed_user_cannot_create`: `/api/me` → `can_create:false`; `POST /api/rooms` → 403 with the German message.
  - `role_grants_permission`: user not in allowlist, member endpoint returns roles `[role_id]` → can_create true.
  - `room_crud_api`: create → list contains it with `invite_url` ending `/r/<22 chars>`; regenerate → different URL; delete → list empty; another user's room delete → 404.
  - `csrf_blocked`: POST with `Origin: https://evil.example` → 403.
- [ ] **Step 2–4:** FAIL → implement → PASS.

### Task 15: Frontend

**Files:**
- Create: `web/index.html`, `web/room.html`, `web/css/app.css`, `web/js/api.js`, `web/js/dashboard.js`, `web/js/room.js`, `web/js/player.js`, `web/js/sync.js`, `web/vendor/shaka-player.compiled.js`, `web/vendor/LICENSE-shaka`, `web/tests/sync.test.mjs`; Modify: `src/web.rs` (static + pages)

**Interfaces:**
- Consumes: HTTP API (Task 14), WS protocol (Task 13), media endpoints (Task 9).
- Produces:
  - `src/web.rs`: `#[derive(RustEmbed)] #[folder = "web/"] struct Assets;` `GET /` → `index.html`, `GET /r/{token}` → `room.html`, `GET /static/*path` → asset with mime by extension, `Cache-Control: no-cache`. Excludes `web/tests/`.
  - `web/js/sync.js` (pure ES module): `export function estimateOffset(samples /* [{c0, s, c1}] */) -> number` (median of `s - (c0+c1)/2` over the samples with the lowest RTT half), `export function expectedPosition(pb, serverNow) -> number`, `export function driftAction(drift) -> {kind:'none'} | {kind:'rate', rate:0.95|1.05} | {kind:'seek'}`, `export function formatTime(sec) -> "m:ss" | "h:mm:ss"`.
  - `player.js`: `export async function pickCodecs() -> {v: string[], a: string[]}` (`av01` first only if `navigator.mediaCapabilities.decodingInfo({type:'media-source', video:{contentType:'video/mp4; codecs="av01.0.08M.08"', width:1920, height:1080, bitrate:2500000, framerate:30}})` reports `supported && powerEfficient`; `vp09` if `MediaSource.isTypeSupported('video/webm; codecs="vp9"')`; `avc1` always last; audio `opus` if `isTypeSupported('audio/webm; codecs="opus"')` then `mp4a`), `export class Player { constructor(videoEl, controlsEl); async load(videoId, token, codecs); play(); pause(); seek(t); get currentTime; setSegments(segs); on(event, cb) }` — shaka config `abr.enabled: true`, `abr.restrictToElementSize: true`, `restrictions.maxHeight` = from server (`Welcome` carries no value → use 1080), `streaming.bufferingGoal: 30`; custom controls (play/pause, seek bar with segment overlays colored per category, time, volume/mute local, quality menu (Auto + heights), fullscreen, "Neu synchronisieren"); mute segments handled locally.
  - `room.js`: name gate (if `localStorage.rt_name` missing and `/api/me` not logged in: form "Wie heißt du?" + 🎲 button calling `/api/random-name` + "Beitreten"; the click also unlocks autoplay), WS connect with backoff reconnect (1, 2, 5, 10 s), ping 5× at start then every 10 s, drift loop every 500 ms using `driftAction`, local user actions send commands (do not apply locally until server echo, except immediate visual feedback on the seek bar), tabs Warteschlange/Chat/Mitglieder/Verlauf, queue drag & drop (HTML5 DnD) → `Move`, "Jetzt abspielen", remove, add-URL input, media status per entry (spinner "Wird vorbereitet…", error + "Herunterladen" button, progress bar with % / speed / ETA and "Abbrechen"), toast for `Skipped` with "Rückgängig", owner menu (SponsorBlock categories checkboxes, invite link copy + "Link erneuern", kick buttons with "Rauswerfen" / "Rauswerfen und Link erneuern"), keyboard shortcuts (Space, ←/→ ±5 s, f, m) ignored while typing, token refresh 1 h before expiry, `Kicked`/`Deleted` → full-page message.
  - `dashboard.js`: logged out → "Mit Discord anmelden"; logged in without permission → "Du darfst keine Räume erstellen" + logout; with permission → room list (name, online count, copy link, Link erneuern, Löschen with confirm) + create form.
  - All text via `textContent`; no `innerHTML` with user data.
  - Vendor shaka: download the latest `shaka-player` npm tarball from `https://registry.npmjs.org/shaka-player/-/shaka-player-<ver>.tgz` into a fresh scratch dir, copy `package/dist/shaka-player.compiled.js` and `package/LICENSE`.

- [ ] **Step 1: Write failing tests** `web/tests/sync.test.mjs` (`node --test web/tests/`): `estimateOffset` with samples `{c0:0,s:105,c1:10}` ×3 and one outlier `{c0:0,s:500,c1:400}` → 100; `expectedPosition({playing:true,position:10,updated_at:100,duration:60}, 105)` → 15, clamped at 60, paused → 10; `driftAction(0.1)` none, `(0.5)` rate 0.95 (ahead → slow down; drift = local − expected), `(-0.5)` rate 1.05, `(1.5)` seek; `formatTime(754)` → `"12:34"`, `(3661)` → `"1:01:01"`.
- [ ] **Step 2: Run** `node --test web/tests/` → FAIL. **Step 3: Implement** all frontend files + static routes. **Step 4: Run** → PASS; `cargo test` still PASS.
- [ ] **Step 5: Manual browser check** (see Task 16 Step 3; done once the release binary exists).

### Task 16: Release build, Pterodactyl egg, README, end-to-end check

**Files:**
- Create: `scripts/build-release.sh`, `egg/egg-rusttogether.json`, `README.md`, `.gitignore`

**Interfaces:**
- Consumes: everything.
- Produces:
  - `scripts/build-release.sh`: `cargo zigbuild --release --target x86_64-unknown-linux-musl`, copies binary to `dist/rusttogether` and egg to `dist/`, prints `file dist/rusttogether`.
  - Egg (`PTDL_v2`): `name "rusttogether"`, `docker_images {"Debian": "ghcr.io/parkervcp/yolks:debian"}`, `startup`:
    `if [ ! -f ./rusttogether ]; then echo "rusttogether fehlt: Binary per Dateimanager/SFTP ins Hauptverzeichnis hochladen."; exit 1; fi; chmod +x ./rusttogether ./bin/* 2>/dev/null; ./bin/yt-dlp -U || true; exec ./rusttogether serve`
    `config.startup` = `{"done": "rusttogether listening on"}`, `config.stop` = `^C`, `config.files` = `{}`, `config.logs` = `{}`.
    Install script (container `ghcr.io/parkervcp/installers:debian`, entrypoint `bash`): `apt-get install -y curl unzip xz-utils ca-certificates`; `mkdir -p /mnt/server/bin /mnt/server/data /mnt/server/cache`; download `https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp_linux` → `bin/yt-dlp`; `https://github.com/denoland/deno/releases/latest/download/deno-x86_64-unknown-linux-gnu.zip` → `bin/deno`; `https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-linux64-gpl.tar.xz` → `bin/ffmpeg` (+`ffprobe`); `chmod +x`; idempotent (reinstall overwrites tools, never touches `data/`, `cache/`, `rusttogether`).
    Variables (`env_variable`, default, rules): `RT_PUBLIC_URL` (required, `required|url`), `RT_DISCORD_CLIENT_ID` (required), `RT_DISCORD_CLIENT_SECRET` (required, `user_viewable: false`), `RT_ALLOWED_USER_IDS` (`nullable|string`), `RT_GUILD_ID`, `RT_ROLE_ID` (`nullable|numeric`), `RT_CACHE_MAX_GB` (`20`, `required|integer|min:1`), `RT_MAX_HEIGHT` (`1080`, `required|in:480,720,1080,1440,2160`), `RT_SPONSORBLOCK_CATEGORIES` (`sponsor,selfpromo,interaction`), `RT_YTDLP_COOKIES` (`nullable|string`, path relative to server root), `RT_YTDLP_EXTRA_ARGS` (`nullable|string`), `RT_SECRET` (`nullable|string`, `user_viewable: false`), `RUST_LOG` (`info`). Descriptions in German.
  - `README.md` (German): what it is; Discord app setup (redirect URI `<RT_PUBLIC_URL>/auth/callback`, scopes); Pterodactyl steps (import egg → create server → set variables → upload `rusttogether` → start); reverse proxy examples (Caddy + nginx with WebSocket headers); bot-block hints (cookies file, extra args); local development (`RT_JS_RUNTIME=node`, `RT_YTDLP=$(which yt-dlp)`, `create-room` CLI); variable table.

- [ ] **Step 1: Build:** `scripts/build-release.sh` → `file dist/rusttogether` reports `statically linked` (or `static-pie linked`).
- [ ] **Step 2: Validate egg:** `python3 -I -c 'import json,sys; e=json.load(open(sys.argv[1])); assert e["meta"]["version"]=="PTDL_v2"; print([v["env_variable"] for v in e["variables"]])' dist/egg-rusttogether.json`; if Docker is usable: run the install script in `ghcr.io/parkervcp/installers:debian` with a temp dir mounted at `/mnt/server`, then run the startup command in `ghcr.io/parkervcp/yolks:debian` with the binary copied in, `SERVER_PORT=8080`, env vars set → log shows `rusttogether listening on 0.0.0.0:8080`, `curl /healthz` → `ok`.
- [ ] **Step 3: End-to-end:** run the release binary locally (`RT_PUBLIC_URL=http://localhost:8080 RT_JS_RUNTIME=node RT_YTDLP=<scratch yt-dlp>`, dummy Discord values), `create-room --owner 1 --name Test`, open the invite URL in two browser tabs (claude-in-chrome if available, else ask the user), add `https://www.youtube.com/watch?v=jNQXAC9IVRw` and a ≥ 5 min video with SponsorBlock segments, check: plays in both tabs, pause/seek sync, skip toast, queue advance, chat. Record what was and wasn't verified.
- [ ] **Step 4: Final** `cargo test`, `cargo clippy -- -D warnings`, `node --test web/tests/` all PASS.
