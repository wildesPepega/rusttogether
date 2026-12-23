//! Jellyfin's HLS playlists, rewritten so that every URI points back to rusttogether, carries a
//! signature for exactly that Jellyfin path, and no longer contains the API key.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

/// Rewrites every URI line and every `URI="…"` attribute of an HLS playlist.
/// `base_dir`: the Jellyfin directory of this playlist (e.g. `/Videos/<id>/`).
/// `prefix`: the way from this playlist's URL to the `hls/` route (`hls/` or `../`).
pub fn rewrite_playlist(body: &str, base_dir: &str, prefix: &str, token: &str, sign: impl Fn(&str) -> String) -> String {
    let link = |uri: &str| {
        let path = upstream_path(base_dir, uri);
        format!("{prefix}{}/{}?t={token}", sign(&path), URL_SAFE_NO_PAD.encode(path.as_bytes()))
    };
    let mut out = String::with_capacity(body.len() * 2);
    for line in body.lines() {
        let line = line.trim_end_matches('\r');
        if line.is_empty() {
        } else if line.starts_with('#') {
            let mut rest = line;
            while let Some(i) = rest.find("URI=\"") {
                let after = &rest[i + 5..];
                let Some(end) = after.find('"') else { break };
                out.push_str(&rest[..i + 5]);
                out.push_str(&link(&after[..end]));
                rest = &after[end..];
            }
            out.push_str(rest);
        } else {
            out.push_str(&link(line.trim()));
        }
        out.push('\n');
    }
    out
}

/// The first URI line of a playlist (a master playlist's first variant).
pub fn first_uri(body: &str) -> Option<&str> {
    body.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('#'))
}

/// Whether a media playlist only lists equal segment lengths. Jellyfin does that when it encodes (then
/// they are right) and when it copies video without knowing its key frames (then they are a guess).
pub fn equal_segments(body: &str) -> bool {
    let lengths: Vec<&str> = body.lines().filter_map(|l| l.trim().strip_prefix("#EXTINF:")).map(|l| l.split(',').next().unwrap_or(l)).collect();
    // the last segment is just what is left
    let full = &lengths[..lengths.len().saturating_sub(1)];
    full.windows(2).all(|w| w[0] == w[1])
}

/// Jellyfin path and query of a playlist URI, without API keys.
pub fn upstream_path(base_dir: &str, uri: &str) -> String {
    let uri = match uri.find("://") {
        // absolute URL: only path and query count, the request goes to the configured server
        Some(i) => uri[i + 3..].find('/').map(|p| &uri[i + 3 + p..]).unwrap_or("/"),
        None => uri,
    };
    let (path, query) = uri.split_once('?').unwrap_or((uri, ""));
    let path = if path.starts_with('/') { path.to_string() } else { format!("{base_dir}{path}") };
    let kept: Vec<&str> = query
        .split('&')
        .filter(|p| !p.is_empty())
        .filter(|p| {
            let key = p.split('=').next().unwrap_or_default().to_ascii_lowercase();
            key != "api_key" && key != "apikey"
        })
        .collect();
    if kept.is_empty() { path } else { format!("{path}?{}", kept.join("&")) }
}

/// The URI part of a rewritten line, back to the Jellyfin path.
pub fn decode_path(enc: &str) -> Option<String> {
    String::from_utf8(URL_SAFE_NO_PAD.decode(enc).ok()?).ok()
}

/// Only paths below this item's `/Videos/<id>/`, without tricks.
pub fn allowed(path: &str, item: &str) -> bool {
    let p = path.split('?').next().unwrap_or_default().to_ascii_lowercase();
    let Some(rest) = p.strip_prefix(&format!("/videos/{}/", item.to_ascii_lowercase())) else { return false };
    !rest.is_empty()
        && !rest.contains("..")
        && !rest.starts_with('/')
        && !rest.contains("//")
        && !rest.contains('\\')
        && !rest.contains('%')
        && !path.contains('#')
        && path.bytes().all(|b| b.is_ascii_graphic())
}

#[cfg(test)]
mod tests {
    use super::*;

    const MASTER: &str = "#EXTM3U\n#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"s\",URI=\"subs.m3u8?api_key=SECRETKEY&x=1\"\n#EXT-X-STREAM-INF:BANDWIDTH=1,CODECS=\"avc1.640028\"\nmain.m3u8?a=1&api_key=SECRETKEY&ApiKey=SECRETKEY&b=2\n";

    fn uris(out: &str, prefix: &str) -> Vec<String> {
        let mut found = Vec::new();
        for line in out.lines() {
            let mut rest = line;
            let mut parts = Vec::new();
            if line.starts_with('#') {
                while let Some(i) = rest.find("URI=\"") {
                    let after = &rest[i + 5..];
                    let end = after.find('"').unwrap();
                    parts.push(after[..end].to_string());
                    rest = &after[end..];
                }
            } else if !line.is_empty() {
                parts.push(line.to_string());
            }
            for p in parts {
                let p = p.strip_prefix(prefix).unwrap_or_else(|| panic!("{p}"));
                let (sig_enc, q) = p.split_once('?').unwrap();
                assert_eq!(q, "t=TOKEN");
                let (sig, enc) = sig_enc.split_once('/').unwrap();
                let path = decode_path(enc).unwrap();
                assert_eq!(sig, format!("S{}", path.len()));
                found.push(path);
            }
        }
        found
    }

    #[test]
    fn rewrites_lines_and_attributes_and_drops_keys() {
        let out = rewrite_playlist(MASTER, "/Videos/abc/", "hls/", "TOKEN", |p| format!("S{}", p.len()));
        assert!(!out.contains("SECRETKEY") && !out.to_lowercase().contains("api_key"), "{out}");
        assert_eq!(uris(&out, "hls/"), ["/Videos/abc/subs.m3u8?x=1", "/Videos/abc/main.m3u8?a=1&b=2"]);
        assert!(out.starts_with("#EXTM3U\n#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"s\",URI=\"hls/"), "{out}");
        assert!(out.contains("\n#EXT-X-STREAM-INF:BANDWIDTH=1,CODECS=\"avc1.640028\"\n"), "{out}");
    }

    #[test]
    fn nested_and_absolute_uris() {
        let media = "#EXTM3U\n#EXT-X-MAP:URI=\"hls1/main/-1.mp4?api_key=SECRETKEY\"\n#EXTINF:6.0,\nhls1/main/0.mp4?runtimeTicks=0\n#EXTINF:6.0,\n/Videos/abc/hls1/main/1.mp4\n#EXTINF:6.0,\nhttp://jellyfin.local:8096/Videos/abc/hls1/main/2.mp4?x=1\n#EXT-X-ENDLIST\n";
        let out = rewrite_playlist(media, "/Videos/abc/", "../", "TOKEN", |p| format!("S{}", p.len()));
        assert_eq!(
            uris(&out, "../"),
            ["/Videos/abc/hls1/main/-1.mp4", "/Videos/abc/hls1/main/0.mp4?runtimeTicks=0", "/Videos/abc/hls1/main/1.mp4", "/Videos/abc/hls1/main/2.mp4?x=1"]
        );
        assert!(out.ends_with("#EXT-X-ENDLIST\n"));
        assert!(!out.contains("jellyfin.local"));
    }

    #[test]
    fn only_this_items_videos() {
        let id = "0123456789abcdef0123456789abcdef";
        assert!(allowed(&format!("/Videos/{id}/main.m3u8?x=1"), id));
        assert!(allowed(&format!("/videos/{}/hls1/main/0.mp4", id.to_uppercase()), id));
        for bad in [
            "/Videos/ffffffffffffffffffffffffffffffff/main.m3u8".to_string(),
            "/Users/x/Items".to_string(),
            format!("/Videos/{id}/../../System/Info"),
            format!("/Videos/{id}/hls1/%2e%2e/x"),
            format!("/Videos/{id}/hls1/%2E%2E/x"),
            format!("/Videos/{id}/a%2fb"),
            format!("/Videos/{id}//x"),
            format!("/Videos/{id}/a\\b"),
            format!("/Videos/{id}"),
            format!("//evil/Videos/{id}/x"),
        ] {
            assert!(!allowed(&bad, id), "{bad}");
        }
    }

    #[test]
    fn upstream_paths() {
        assert_eq!(upstream_path("/Videos/a/", "main.m3u8?API_KEY=x&a=b"), "/Videos/a/main.m3u8?a=b");
        assert_eq!(upstream_path("/Videos/a/", "main.m3u8?api_key=x"), "/Videos/a/main.m3u8");
        assert_eq!(upstream_path("/Videos/a/hls1/", "/Videos/a/x.mp4"), "/Videos/a/x.mp4");
        assert!(decode_path("!!").is_none());
    }
}
