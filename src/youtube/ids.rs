use serde::{Deserialize, Deserializer, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(transparent)]
pub struct VideoId(String);

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub struct PlaylistId(String);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum YtRef {
    Video(VideoId),
    Playlist(PlaylistId),
}

fn id_chars(s: &str) -> bool {
    s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

impl VideoId {
    /// Exactly 11 characters of `[A-Za-z0-9_-]`.
    pub fn parse(s: &str) -> Option<Self> {
        (s.len() == 11 && id_chars(s)).then(|| VideoId(s.to_string()))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
    pub fn watch_url(&self) -> String {
        format!("https://www.youtube.com/watch?v={}", self.0)
    }
    pub fn thumb_url(&self) -> String {
        format!("https://i.ytimg.com/vi/{}/mqdefault.jpg", self.0)
    }
}

impl<'de> Deserialize<'de> for VideoId {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        VideoId::parse(&s).ok_or_else(|| serde::de::Error::custom("invalid video id"))
    }
}

impl std::fmt::Display for VideoId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl PlaylistId {
    /// 10 to 64 characters of `[A-Za-z0-9_-]`.
    pub fn parse(s: &str) -> Option<Self> {
        ((10..=64).contains(&s.len()) && id_chars(s)).then(|| PlaylistId(s.to_string()))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
    pub fn url(&self) -> String {
        format!("https://www.youtube.com/playlist?list={}", self.0)
    }
}

const HOSTS: &[&str] = &[
    "youtube.com",
    "www.youtube.com",
    "m.youtube.com",
    "music.youtube.com",
    "youtube-nocookie.com",
    "www.youtube-nocookie.com",
];

/// Extracts a video or playlist reference from a YouTube URL (or a bare 11-character video id).
pub fn parse_youtube_url(input: &str) -> Option<YtRef> {
    let input = input.trim();
    if let Some(id) = VideoId::parse(input) {
        return Some(YtRef::Video(id));
    }
    let with_scheme = if input.contains("://") { input.to_string() } else { format!("https://{input}") };
    let url = url::Url::parse(&with_scheme).ok()?;
    if url.scheme() != "http" && url.scheme() != "https" {
        return None;
    }
    let host = url.host_str()?.to_ascii_lowercase();
    let segs: Vec<&str> = url.path_segments().map(|s| s.filter(|x| !x.is_empty()).collect()).unwrap_or_default();
    let query = |k: &str| url.query_pairs().find(|(key, _)| key == k).map(|(_, v)| v.into_owned());

    if host == "youtu.be" || host == "www.youtu.be" {
        return match segs.as_slice() {
            [id] => VideoId::parse(id).map(YtRef::Video),
            _ => None,
        };
    }
    if !HOSTS.contains(&host.as_str()) {
        return None;
    }
    match segs.as_slice() {
        ["watch"] => match query("v") {
            Some(v) => VideoId::parse(&v).map(YtRef::Video),
            None => query("list").and_then(|l| PlaylistId::parse(&l)).map(YtRef::Playlist),
        },
        ["playlist"] => query("list").and_then(|l| PlaylistId::parse(&l)).map(YtRef::Playlist),
        ["shorts" | "embed" | "live" | "v", id] => VideoId::parse(id).map(YtRef::Video),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(id: &str) -> Option<YtRef> {
        Some(YtRef::Video(VideoId::parse(id).unwrap()))
    }

    #[test]
    fn parses_all_forms() {
        let id = "jNQXAC9IVRw";
        let cases = [
            "https://www.youtube.com/watch?v=jNQXAC9IVRw",
            "http://youtube.com/watch?v=jNQXAC9IVRw&t=10s",
            "https://m.youtube.com/watch?feature=share&v=jNQXAC9IVRw",
            "https://youtu.be/jNQXAC9IVRw?t=5",
            "https://www.youtube.com/shorts/jNQXAC9IVRw",
            "https://www.youtube.com/embed/jNQXAC9IVRw",
            "https://www.youtube-nocookie.com/embed/jNQXAC9IVRw",
            "https://www.youtube.com/live/jNQXAC9IVRw?si=abc",
            "https://www.youtube.com/v/jNQXAC9IVRw",
            "https://music.youtube.com/watch?v=jNQXAC9IVRw&list=PL1234567890",
            "  www.youtube.com/watch?v=jNQXAC9IVRw  ",
            "jNQXAC9IVRw",
        ];
        for c in cases {
            assert_eq!(parse_youtube_url(c), v(id), "{c}");
        }
        assert_eq!(
            parse_youtube_url("https://www.youtube.com/playlist?list=PLabcdefghij"),
            Some(YtRef::Playlist(PlaylistId::parse("PLabcdefghij").unwrap()))
        );
    }

    #[test]
    fn rejects_bad() {
        for c in [
            "https://evil.com/watch?v=jNQXAC9IVRw",
            "https://youtube.com.evil.com/watch?v=jNQXAC9IVRw",
            "--exec=rm",
            "https://youtu.be/short",
            "https://www.youtube.com/watch?v=jNQXAC9IVRw;rm",
            "https://www.youtube.com/watch?v=-jNQXAC9IV",
            "javascript:alert(1)",
            "",
            "https://www.youtube.com/playlist?list=a;b",
            "https://www.youtube.com/",
        ] {
            assert_eq!(parse_youtube_url(c), None, "{c}");
        }
    }

    #[test]
    fn canonical_urls() {
        let id = VideoId::parse("jNQXAC9IVRw").unwrap();
        assert_eq!(id.watch_url(), "https://www.youtube.com/watch?v=jNQXAC9IVRw");
        assert_eq!(id.thumb_url(), "https://i.ytimg.com/vi/jNQXAC9IVRw/mqdefault.jpg");
        let p = PlaylistId::parse("PLabcdefghij").unwrap();
        assert_eq!(p.url(), "https://www.youtube.com/playlist?list=PLabcdefghij");
        assert!(VideoId::parse("jNQXAC9IVR").is_none());
        assert!(PlaylistId::parse("short").is_none());
    }
}
