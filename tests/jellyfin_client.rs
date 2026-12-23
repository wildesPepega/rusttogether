mod support;

use rusttogether::jellyfin::{JfKind, Jellyfin};
use support::jellyfin::*;

fn client() -> Jellyfin {
    Jellyfin::new(reqwest::Client::new())
}

#[tokio::test]
async fn lists_users_and_libraries_with_the_key_in_a_header() {
    let (base, fake) = fake_jellyfin().await;
    let jf = client();
    let mut c = conn(&base, false);
    c.user = String::new();
    let users = jf.users(&c).await.unwrap();
    assert_eq!(users.len(), 1);
    assert_eq!((users[0].id.as_str(), users[0].name.as_str()), (USER, "Paula"));

    let views = jf.views(&conn(&base, false)).await.unwrap();
    let names: Vec<&str> = views.iter().map(|v| v.title.as_str()).collect();
    assert_eq!(names, ["Filme", "Serien"], "music libraries are left out");
    assert!(views.iter().all(|v| v.kind == JfKind::Folder && !v.playable));
    for s in fake.seen() {
        assert!(s.authorized, "{}", s.uri);
        assert!(!s.uri.to_lowercase().contains("api_key") && !s.uri.contains(KEY), "{}", s.uri);
    }
}

#[tokio::test]
async fn browses_series_seasons_and_episodes() {
    let (base, _fake) = fake_jellyfin().await;
    let (jf, c) = (client(), conn(&base, false));
    let (shows, _) = jf.browse(&c, Some(SHOWS), None).await.unwrap();
    assert_eq!((shows[0].kind, shows[0].title.as_str(), shows[0].year), (JfKind::Series, "Testserie", Some(2021)));
    let (seasons, _) = jf.browse(&c, Some(SERIES), None).await.unwrap();
    assert_eq!((seasons[0].kind, seasons[0].title.as_str()), (JfKind::Season, "Staffel 1"));
    let (eps, more) = jf.browse(&c, Some(SEASON), None).await.unwrap();
    assert!(!more);
    assert_eq!(eps[0].kind, JfKind::Episode);
    assert_eq!(eps[0].title, "Testserie – S01E02 – Pilot");
    assert_eq!(eps[0].duration, Some(1500.0));
    assert!(eps[0].playable);
    let (movies, _) = jf.browse(&c, Some(MOVIES), None).await.unwrap();
    assert_eq!((movies[0].id.as_str(), movies[0].duration), (MOVIE, Some(7200.0)));
}

#[tokio::test]
async fn search_finds_videos_only() {
    let (base, _fake) = fake_jellyfin().await;
    let (found, _) = client().browse(&conn(&base, false), None, Some("test")).await.unwrap();
    let titles: Vec<&str> = found.iter().map(|e| e.title.as_str()).collect();
    assert!(titles.contains(&"Testfilm") && titles.contains(&"Testserie"), "{titles:?}");
    assert!(!titles.contains(&"Testlied"), "{titles:?}");
}

#[tokio::test]
async fn item_lists_audio_and_text_subtitles() {
    let (base, _fake) = fake_jellyfin().await;
    let it = client().item(&conn(&base, false), MOVIE).await.unwrap();
    assert_eq!((it.title.as_str(), it.duration, it.media_source.as_str()), ("Testfilm", 7200.0, SOURCE));
    let audio: Vec<(u32, &str, bool)> = it.audio.iter().map(|t| (t.index, t.lang.as_str(), t.default)).collect();
    assert_eq!(audio, [(1, "ger", false), (2, "eng", true)]);
    assert_eq!(it.audio[0].name, "Deutsch - AC3 - 5.1");
    let subs: Vec<u32> = it.subtitles.iter().map(|t| t.index).collect();
    assert_eq!(subs, [3], "picture subtitles cannot become WebVTT");
    assert_eq!(rusttogether::jellyfin::default_audio(&it.audio), Some(1), "German first");
}

#[tokio::test]
async fn errors_are_german_and_never_show_key_or_address() {
    let (base, fake) = fake_jellyfin().await;
    let mut c = conn(&base, false);
    c.key = "falsch".into();
    let e = client().views(&c).await.unwrap_err().to_string();
    assert_eq!(e, "Jellyfin lehnt den Schlüssel ab");
    *fake.fail.lock().unwrap() = Some(500);
    let e = client().views(&conn(&base, false)).await.unwrap_err().to_string();
    assert!(!e.contains(KEY) && !e.contains(&base) && !e.contains("127.0.0.1"), "{e}");
    let e = client().views(&conn("http://127.0.0.1:9", false)).await.unwrap_err().to_string();
    assert_eq!(e, "Jellyfin nicht erreichbar");
    *fake.fail.lock().unwrap() = None;
    let e = client().item(&conn(&base, false), "ffffffffffffffffffffffffffffffff").await.unwrap_err().to_string();
    assert_eq!(e, "Nicht gefunden");
}
