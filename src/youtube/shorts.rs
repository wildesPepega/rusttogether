/// Where a room's Shorts come from: a hashtag or a channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShortsTopic {
    Hashtag(String),
    Channel(String),
}

impl ShortsTopic {
    /// `#cats`, `cats`, `funny cats` (one hashtag), `@handle` or a link to a hashtag or channel. Empty: `#shorts`.
    pub fn parse(input: &str) -> Option<Self> {
        let input = input.trim();
        if input.contains("youtube.com/") {
            return Self::from_link(input);
        }
        if let Some(handle) = input.strip_prefix('@') {
            return Self::channel(handle);
        }
        Self::hashtag(input.trim_start_matches('#'))
    }

    fn from_link(link: &str) -> Option<Self> {
        let with_scheme = if link.contains("://") { link.to_string() } else { format!("https://{link}") };
        let url = url::Url::parse(&with_scheme).ok()?;
        if !matches!(url.host_str()?, "youtube.com" | "www.youtube.com" | "m.youtube.com") {
            return None;
        }
        let segs: Vec<String> = url
            .path_segments()?
            .map(|s| url::form_urlencoded::parse(s.as_bytes()).next().map(|(k, _)| k.into_owned()).unwrap_or_default())
            .collect();
        match segs.first()?.as_str() {
            "hashtag" => Self::hashtag(segs.get(1)?),
            s => Self::channel(s.strip_prefix('@')?),
        }
    }

    fn hashtag(s: &str) -> Option<Self> {
        let tag: String = s.split_whitespace().collect::<String>().to_lowercase();
        if tag.is_empty() {
            return s.is_empty().then(|| ShortsTopic::Hashtag("shorts".into()));
        }
        (tag.chars().count() <= 50 && tag.chars().all(|c| c.is_alphanumeric() || c == '_')).then_some(ShortsTopic::Hashtag(tag))
    }

    fn channel(s: &str) -> Option<Self> {
        let ok = (3..=30).contains(&s.chars().count()) && s.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'));
        (ok && !s.starts_with('.')).then(|| ShortsTopic::Channel(s.to_string()))
    }

    pub fn url(&self) -> String {
        let mut url = url::Url::parse("https://www.youtube.com/").expect("constant");
        {
            let mut path = url.path_segments_mut().expect("https has a path");
            match self {
                ShortsTopic::Hashtag(t) => path.extend(["hashtag", t, "shorts"]),
                ShortsTopic::Channel(h) => path.extend([&format!("@{h}"), "shorts"]),
            };
        }
        url.into()
    }
}

impl std::fmt::Display for ShortsTopic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ShortsTopic::Hashtag(t) => write!(f, "#{t}"),
            ShortsTopic::Channel(h) => write!(f, "@{h}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_topics() {
        for (input, want, url) in [
            ("", "#shorts", "https://www.youtube.com/hashtag/shorts/shorts"),
            (" #Cats ", "#cats", "https://www.youtube.com/hashtag/cats/shorts"),
            ("funny cats", "#funnycats", "https://www.youtube.com/hashtag/funnycats/shorts"),
            ("süß", "#süß", "https://www.youtube.com/hashtag/s%C3%BC%C3%9F/shorts"),
            ("@MrBeast", "@MrBeast", "https://www.youtube.com/@MrBeast/shorts"),
            ("https://www.youtube.com/@MrBeast/shorts", "@MrBeast", "https://www.youtube.com/@MrBeast/shorts"),
            ("youtube.com/hashtag/s%C3%BC%C3%9F", "#süß", "https://www.youtube.com/hashtag/s%C3%BC%C3%9F/shorts"),
        ] {
            let t = ShortsTopic::parse(input).unwrap_or_else(|| panic!("{input}"));
            assert_eq!(t.to_string(), want);
            assert_eq!(t.url(), url);
        }
    }

    #[test]
    fn refuses_everything_else() {
        for bad in ["a/b", "@a", "@../x", "#a?b=c", "--exec", "https://evil.example/youtube.com/@abc", "youtube.com/watch?v=jNQXAC9IVRw", &"x".repeat(51)] {
            assert_eq!(ShortsTopic::parse(bad), None, "{bad}");
        }
    }
}
