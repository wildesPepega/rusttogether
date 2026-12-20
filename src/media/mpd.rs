use super::probe::IndexInfo;
use crate::youtube::ytdlp::{StreamFormat, TrackKind};

#[derive(Debug, Clone)]
pub struct MpdTrack {
    pub fmt: StreamFormat,
    pub index: IndexInfo,
    pub url: String,
}

pub const VIDEO_FAMILIES: [&str; 3] = ["av01", "vp09", "avc1"];
pub const AUDIO_FAMILIES: [&str; 2] = ["opus", "mp4a"];

fn pick(tracks: &[MpdTrack], pref: &[&str], fallback: &[&'static str]) -> Option<&'static str> {
    let has = |fam: &str| tracks.iter().any(|t| t.fmt.family == fam);
    pref.iter()
        .filter_map(|p| fallback.iter().find(|f| **f == *p).copied())
        .chain(fallback.iter().copied())
        .find(|f| has(f))
}

/// First preferred family that has tracks; falls back to the default efficiency order.
pub fn pick_families(tracks: &[MpdTrack], video_pref: &[&str], audio_pref: &[&str]) -> (Option<&'static str>, Option<&'static str>) {
    (pick(tracks, video_pref, &VIDEO_FAMILIES), pick(tracks, audio_pref, &AUDIO_FAMILIES))
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Static on-demand DASH manifest with one AdaptationSet per chosen family.
pub fn build_mpd(duration: f64, tracks: &[MpdTrack], video_family: Option<&str>, audio_family: Option<&str>) -> String {
    use std::fmt::Write;
    let mut m = String::new();
    let _ = write!(
        m,
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<MPD xmlns=\"urn:mpeg:dash:schema:mpd:2011\" profiles=\"urn:mpeg:dash:profile:isoff-on-demand:2011\" type=\"static\" minBufferTime=\"PT1.500S\" mediaPresentationDuration=\"PT{duration:.3}S\">\n<Period start=\"PT0S\">\n"
    );
    for (family, kind) in [(video_family, TrackKind::Video), (audio_family, TrackKind::Audio)] {
        let Some(family) = family else { continue };
        let mut set: Vec<&MpdTrack> = tracks.iter().filter(|t| t.fmt.family == family && t.fmt.kind == kind).collect();
        if set.is_empty() {
            continue;
        }
        set.sort_by_key(|t| (t.fmt.bandwidth, t.fmt.height.unwrap_or(0)));
        let content = if kind == TrackKind::Video { "video" } else { "audio" };
        let _ = writeln!(
            m,
            "<AdaptationSet contentType=\"{content}\" mimeType=\"{}\" subsegmentAlignment=\"true\" subsegmentStartsWithSAP=\"1\">",
            set[0].fmt.mime
        );
        for t in set {
            let f = &t.fmt;
            let _ = write!(m, "<Representation id=\"{}\" codecs=\"{}\" bandwidth=\"{}\"", esc(&f.itag), esc(&f.codecs), f.bandwidth.max(1));
            if kind == TrackKind::Video {
                if let (Some(w), Some(h)) = (f.width, f.height) {
                    let _ = write!(m, " width=\"{w}\" height=\"{h}\"");
                }
                if let Some(fps) = f.fps.filter(|f| *f > 0.0) {
                    let _ = write!(m, " frameRate=\"{}\"", fps.round() as u32);
                }
            }
            let _ = writeln!(
                m,
                ">\n<BaseURL>{}</BaseURL>\n<SegmentBase indexRange=\"{}-{}\"><Initialization range=\"{}-{}\"/></SegmentBase>\n</Representation>",
                esc(&t.url),
                t.index.index.0,
                t.index.index.1,
                t.index.init.0,
                t.index.init.1
            );
        }
        m.push_str("</AdaptationSet>\n");
    }
    m.push_str("</Period>\n</MPD>\n");
    m
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::youtube::ytdlp::parse_info_json;

    fn tracks() -> Vec<MpdTrack> {
        let json = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/ytdlp_info.json")).unwrap();
        let info = parse_info_json(&json, 1080).unwrap();
        let idx = |i: &str| match i {
            "395" => IndexInfo { init: (0, 699), index: (700, 767) },
            "140" => IndexInfo { init: (0, 722), index: (723, 778) },
            "278" => IndexInfo { init: (0, 216), index: (217, 265) },
            "251" => IndexInfo { init: (0, 258), index: (259, 292) },
            _ => IndexInfo { init: (0, 1), index: (2, 3) },
        };
        info.formats
            .into_iter()
            .filter(|f| ["395", "140", "278", "251", "242"].contains(&f.itag.as_str()))
            .map(|f| MpdTrack { index: idx(&f.itag), url: format!("/media/jNQXAC9IVRw/{}?t=a&b", f.itag), fmt: f })
            .collect()
    }

    fn count(h: &str, n: &str) -> usize {
        h.matches(n).count()
    }

    #[test]
    fn mpd_contains_expected() {
        let m = build_mpd(19.0, &tracks(), Some("vp09"), Some("opus"));
        assert!(m.starts_with("<?xml"));
        assert!(m.contains("mediaPresentationDuration=\"PT19.000S\""));
        assert!(m.contains("type=\"static\""));
        assert_eq!(count(&m, "<AdaptationSet"), 2);
        assert_eq!(count(&m, "mimeType=\"video/webm\""), 1);
        assert_eq!(count(&m, "mimeType=\"audio/webm\""), 1);
        assert!(m.contains("indexRange=\"217-265\""));
        assert!(m.contains("<Initialization range=\"0-216\"/>"));
        assert!(m.contains("indexRange=\"259-292\""));
        assert!(!m.contains("av01"));
        assert!(!m.contains("mp4a"));
        assert!(m.contains("/media/jNQXAC9IVRw/278?t=a&amp;b"));
        assert!(!m.contains("t=a&b"));
        // two vp9 representations sorted by bandwidth ascending: 278 (144p) before 242 (240p)
        assert!(m.find("id=\"278\"").unwrap() < m.find("id=\"242\"").unwrap());
        assert!(m.contains("height=\"240\""));
    }

    #[test]
    fn mpd_tags_balanced() {
        let m = build_mpd(19.0, &tracks(), Some("av01"), Some("mp4a"));
        for tag in ["MPD", "Period", "AdaptationSet", "Representation", "SegmentBase", "BaseURL"] {
            assert_eq!(count(&m, &format!("<{tag}>")) + count(&m, &format!("<{tag} ")), count(&m, &format!("</{tag}>")), "{tag}");
        }
        assert!(m.contains("codecs=\"mp4a.40.2\""));
        assert!(m.contains("indexRange=\"700-767\""));
    }

    #[test]
    fn pick_families_fallback() {
        let t: Vec<MpdTrack> = tracks().into_iter().filter(|t| t.fmt.family != "av01").collect();
        assert_eq!(pick_families(&t, &["av01"], &["opus"]), (Some("vp09"), Some("opus")));
        assert_eq!(pick_families(&t, &["avc1", "vp09"], &["mp4a"]), (Some("vp09"), Some("mp4a")));
        assert_eq!(pick_families(&tracks(), &["av01", "vp09"], &["x"]), (Some("av01"), Some("opus")));
        assert_eq!(pick_families(&[], &["av01"], &["opus"]), (None, None));
        let _ = TrackKind::Video;
    }
}
