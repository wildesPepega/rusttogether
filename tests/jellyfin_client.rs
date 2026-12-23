mod support;

use rusttogether::jellyfin::{JfError, JfKind, Jellyfin};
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

#[tokio::test]
async fn search_lists_series_first_like_jellyfin_names_them() {
    let (base, _fake) = fake_jellyfin().await;
    let (found, _) = client().browse(&conn(&base, false), None, Some("test")).await.unwrap();
    let kinds: Vec<JfKind> = found.iter().map(|e| e.kind).collect();
    assert_eq!(kinds, vec![JfKind::Series, JfKind::Movie], "{found:?}");
}

#[tokio::test]
async fn search_finds_an_episode_by_series_and_number() {
    let (base, _fake) = fake_jellyfin().await;
    let c = conn(&base, false);
    for q in ["Testserie S01E02", "testserie s1e2", "Testserie 1x02", "testserie  S01 E02"] {
        let (found, _) = client().browse(&c, None, Some(q)).await.unwrap();
        let ids: Vec<&str> = found.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, vec![EPISODE], "{q}");
    }
    // a whole season
    let (found, _) = client().browse(&c, None, Some("Testserie S1")).await.unwrap();
    assert_eq!(found.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), vec![EPISODE]);
    // no such episode
    let (found, _) = client().browse(&c, None, Some("Testserie S01E09")).await.unwrap();
    assert!(found.is_empty(), "{found:?}");
}

#[tokio::test]
async fn search_inside_a_series_stays_there() {
    let (base, _fake) = fake_jellyfin().await;
    let (found, _) = client().browse(&conn(&base, false), Some(SERIES), Some("pilot")).await.unwrap();
    assert_eq!(found.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), vec![EPISODE]);
    let (found, _) = client().browse(&conn(&base, false), Some(MOVIES), Some("pilot")).await.unwrap();
    assert!(found.is_empty());
}

#[test]
fn jellyfin_links() {
    use rusttogether::jellyfin::link_item;
    let id = SERIES;
    for url in [
        format!("https://jf.example.de/web/#/details?id={id}&serverId=abc"),
        format!("https://jf.example.de/web/index.html#!/details?id={id}"),
        format!("http://192.168.1.10:8096/web/index.html#!/itemdetails.html?id={id}&context=tvshows"),
        format!("https://jf.example.de/web/#/details?serverId=abc&id={}", id.to_uppercase()),
        format!("  https://jf.example.de/web/#/video?id={id}  "),
    ] {
        assert_eq!(link_item(&url).as_deref(), Some(id), "{url}");
    }
    for url in [
        "https://www.youtube.com/watch?v=dQw4w9WgXcQ".to_string(),
        format!("https://jf.example.de/web/#/details?id={id}x"),
        format!("ftp://jf.example.de/web/#/details?id={id}"),
        format!("jf-{id}"),
        "https://jf.example.de/web/#/home".to_string(),
    ] {
        assert_eq!(link_item(&url), None, "{url}");
    }
}

#[tokio::test]
async fn links_expand_to_their_videos() {
    let (base, _fake) = fake_jellyfin().await;
    let c = conn(&base, false);
    let ids = |v: Vec<rusttogether::jellyfin::JfItem>| v.into_iter().map(|i| i.id).collect::<Vec<_>>();
    assert_eq!(ids(client().videos(&c, MOVIE).await.unwrap()), vec![MOVIE]);
    assert_eq!(ids(client().videos(&c, EPISODE).await.unwrap()), vec![EPISODE]);
    assert_eq!(ids(client().videos(&c, SEASON).await.unwrap()), vec![EPISODE]);
    assert_eq!(ids(client().videos(&c, SERIES).await.unwrap()), vec![EPISODE]);
    assert_eq!(ids(client().videos(&c, COLLECTION).await.unwrap()), vec![MOVIE, EPISODE]);
    assert!(matches!(client().videos(&c, "f00000000000000000000000000000ff").await, Err(JfError::NotFound)));
}
