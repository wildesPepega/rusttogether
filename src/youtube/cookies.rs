//! Cookies of a YouTube account, entered on the admin page as the text of a `cookies.txt`.

const DOMAINS: [&str; 2] = ["youtube.com", "google.com"];
/// The cookies yt-dlp itself looks for to decide whether YouTube is logged in.
const LOGIN: [&str; 3] = ["SAPISID", "__Secure-1PAPISID", "__Secure-3PAPISID"];
const HTTP_ONLY: &str = "#HttpOnly_";

struct Cookie<'a> {
    http_only: bool,
    fields: [&'a str; 7],
}

impl<'a> Cookie<'a> {
    fn parse(line: &'a str) -> Option<Cookie<'a>> {
        let line = line.trim_end_matches(['\r', '\n']);
        let (http_only, line) = match line.trim_start().strip_prefix(HTTP_ONLY) {
            Some(rest) => (true, rest),
            None => (false, line),
        };
        if line.trim_start().starts_with('#') {
            return None;
        }
        // copying from some editors turns the tabs into spaces
        let parts: Vec<&str> = if line.contains('\t') { line.split('\t').collect() } else { line.split_whitespace().collect() };
        let fields: [&str; 7] = parts.try_into().ok()?;
        let flag = |s: &str| s == "TRUE" || s == "FALSE";
        let ok = flag(fields[1]) && flag(fields[3]) && !fields[5].is_empty() && !fields.iter().any(|f| f.chars().any(char::is_control));
        (ok && fields[2].starts_with('/')).then_some(Cookie { http_only, fields })
    }

    fn domain(&self) -> &str {
        self.fields[0].trim_start_matches('.')
    }

    fn of(&self, site: &str) -> bool {
        self.domain() == site || self.domain().strip_suffix(site).is_some_and(|d| d.ends_with('.'))
    }

    /// 0 for a session cookie.
    fn expires(&self) -> Option<u64> {
        self.fields[4].parse::<f64>().ok().filter(|v| v.is_finite()).map(|v| v.max(0.0) as u64)
    }

    fn line(&self) -> String {
        let mut f = self.fields.map(str::to_string);
        f[4] = self.expires().unwrap_or(0).to_string();
        format!("{}{}\n", if self.http_only { HTTP_ONLY } else { "" }, f.join("\t"))
    }
}

fn parse(text: &str, now: u64) -> impl Iterator<Item = Cookie<'_>> {
    text.trim_start_matches('\u{feff}')
        .lines()
        .filter_map(Cookie::parse)
        .filter(|c| DOMAINS.iter().any(|d| c.of(d)))
        .filter(move |c| c.expires().is_some_and(|e| e == 0 || e > now))
}

/// The cookies of YouTube and Google that are still valid, as a `cookies.txt`. An export often holds
/// every site of the browser; the others are none of our business. `None` without any YouTube cookie.
pub fn clean(text: &str, now: u64) -> Option<String> {
    let mut youtube = false;
    let mut out = String::from("# Netscape HTTP Cookie File\n");
    for c in parse(text, now) {
        youtube |= c.of("youtube.com");
        out.push_str(&c.line());
    }
    youtube.then_some(out)
}

#[derive(Debug, PartialEq, serde::Serialize)]
pub struct Summary {
    pub count: usize,
    /// Holds a YouTube login that has not expired.
    pub login: bool,
    /// Unix time at which that login ends.
    pub expires: Option<u64>,
}

pub fn summary(stored: &str, now: u64) -> Summary {
    let login = |c: &Cookie| c.of("youtube.com") && LOGIN.contains(&c.fields[5]);
    Summary {
        count: parse(stored, now).count(),
        login: parse(stored, now).any(|c| login(&c)),
        expires: parse(stored, now).filter(login).filter_map(|c| c.expires()).filter(|e| *e > 0).max(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXPORT: &str = "\u{feff}# Netscape HTTP Cookie File\r\n\
        .youtube.com\tTRUE\t/\tTRUE\t2000\tSAPISID\tsecret\r\n\
        #HttpOnly_.youtube.com\tTRUE\t/\tTRUE\t3000.5\tLOGIN_INFO\ta=b\r\n\
        .youtube.com\tTRUE\t/\tTRUE\t0\tYSC\tsession\r\n\
        .youtube.com\tTRUE\t/\tTRUE\t500\tOLD\tx\r\n\
        accounts.google.com\tFALSE\t/\tTRUE\t2000\tLSID\ty\r\n\
        .bank.example\tTRUE\t/\tTRUE\t2000\tbank\tz\r\n\
        .notyoutube.com\tTRUE\t/\tTRUE\t2000\tfake\tz\r\n";

    #[test]
    fn keeps_only_valid_cookies_of_youtube_and_google() {
        assert_eq!(
            clean(EXPORT, 1000).unwrap(),
            "# Netscape HTTP Cookie File\n\
             .youtube.com\tTRUE\t/\tTRUE\t2000\tSAPISID\tsecret\n\
             #HttpOnly_.youtube.com\tTRUE\t/\tTRUE\t3000\tLOGIN_INFO\ta=b\n\
             .youtube.com\tTRUE\t/\tTRUE\t0\tYSC\tsession\n\
             accounts.google.com\tFALSE\t/\tTRUE\t2000\tLSID\ty\n"
        );
    }

    #[test]
    fn tabs_turned_into_spaces() {
        let got = clean(".youtube.com  TRUE  /  TRUE  2000  SAPISID  secret", 1000).unwrap();
        assert!(got.ends_with(".youtube.com\tTRUE\t/\tTRUE\t2000\tSAPISID\tsecret\n"));
    }

    #[test]
    fn other_text_is_refused() {
        for bad in ["", "SAPISID=secret; YSC=x", r#"[{"domain": ".youtube.com"}]"#, ".google.com\tTRUE\t/\tTRUE\t2000\tSID\tx"] {
            assert_eq!(clean(bad, 1000), None, "{bad}");
        }
        assert_eq!(clean(EXPORT, 5000).map(|c| summary(&c, 5000).login), Some(false), "only the session cookie is left");
    }

    #[test]
    fn summary_tells_whether_the_login_is_still_good() {
        let stored = clean(EXPORT, 1000).unwrap();
        assert_eq!(summary(&stored, 1000), Summary { count: 4, login: true, expires: Some(2000) });
        assert_eq!(summary(&stored, 2500), Summary { count: 2, login: false, expires: None });
    }
}
