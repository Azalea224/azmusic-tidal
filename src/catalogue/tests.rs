// SPDX-FileCopyrightText: 2026 Azalea224 and azmusic contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The catalogue against answers made up by hand. Their shapes are the
//! ones another client reads; their music and people do not exist, and
//! nothing here has met Tidal.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use azmusic_model::{Item, LikeStatus, LyricsBody};
use azmusic_provider::ProviderError;
use serde_json::json;

use super::*;

const USER: &str = "4200";
const OWN: &str = "0a1b2c3d-0000-4000-8000-000000000002";

/// One request, as the catalogue made it.
#[derive(Debug, Clone, PartialEq)]
struct Asked {
    /// `None` for a read.
    verb: Option<Verb>,
    path: String,
    query: Vec<(String, String)>,
    form: Vec<(String, String)>,
    tag: Option<String>,
}

impl Asked {
    fn value(&self, name: &str) -> Option<&str> {
        self.query
            .iter()
            .chain(&self.form)
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
}

type Route = Box<dyn Fn(&Asked) -> Result<Value> + Send + Sync>;

/// A Tidal that answers what it was told to and remembers every request.
/// One it was told nothing about is a mistake in the test.
#[derive(Default)]
struct Stand {
    routes: HashMap<String, Route>,
    asked: Mutex<Vec<Asked>>,
    user: Option<String>,
    /// How often a tag was given: each is a new one.
    tags: AtomicU32,
    tagless: bool,
}

impl Stand {
    fn new() -> Self {
        Self {
            user: Some(USER.to_owned()),
            ..Self::default()
        }
    }

    fn signed_out() -> Self {
        Self::default()
    }

    fn with(
        mut self,
        path: &str,
        route: impl Fn(&Asked) -> Result<Value> + Send + Sync + 'static,
    ) -> Self {
        self.routes.insert(path.to_owned(), Box::new(route));
        self
    }

    fn giving(self, path: &str, answer: &str) -> Self {
        let answer: Value = serde_json::from_str(answer).expect("a fixture is JSON");
        self.with(path, move |_| Ok(answer.clone()))
    }

    fn failing(self, path: &str, error: ProviderError) -> Self {
        self.with(path, move |_| Err(error.clone()))
    }

    /// A list that is given `most` rows at a time, whatever is asked for.
    fn paged(self, path: &str, rows: Vec<Value>, most: usize) -> Self {
        self.with(path, move |asked| {
            let number = |name| asked.value(name).unwrap().parse::<usize>().unwrap();
            let (offset, limit) = (number("offset"), number("limit").min(most));
            let some: Vec<_> = rows.iter().skip(offset).take(limit).collect();
            Ok(json!({ "items": some, "totalNumberOfItems": rows.len(), "offset": offset }))
        })
    }

    fn answer(&self, asked: Asked) -> Result<Value> {
        self.asked.lock().unwrap().push(asked.clone());
        let route = self
            .routes
            .get(&asked.path)
            .unwrap_or_else(|| panic!("nobody said what {} answers", asked.path));
        route(&asked)
    }

    fn asked(&self) -> Vec<Asked> {
        self.asked.lock().unwrap().clone()
    }

    fn paths(&self) -> Vec<String> {
        self.asked().into_iter().map(|asked| asked.path).collect()
    }

    /// The requests that change something.
    fn changes(&self) -> Vec<Asked> {
        let mut asked = self.asked();
        asked.retain(|asked| asked.verb.is_some());
        asked
    }
}

fn owned(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
        .collect()
}

#[async_trait]
impl Ask for Stand {
    async fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<Value> {
        self.answer(Asked {
            verb: None,
            path: path.to_owned(),
            query: owned(query),
            form: Vec::new(),
            tag: None,
        })
    }

    async fn get_tagged(
        &self,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<(Value, Option<String>)> {
        let answer = self.get(path, query).await?;
        let tag = self.tags.fetch_add(1, Ordering::Relaxed) + 1;
        Ok((answer, (!self.tagless).then(|| format!("\"tag-{tag}\""))))
    }

    async fn send(
        &self,
        verb: Verb,
        path: &str,
        query: &[(&str, &str)],
        form: &[(&str, &str)],
        tag: Option<&str>,
    ) -> Result<Value> {
        self.answer(Asked {
            verb: Some(verb),
            path: path.to_owned(),
            query: owned(query),
            form: owned(form),
            tag: tag.map(str::to_owned),
        })
    }

    fn user(&self) -> Option<String> {
        self.user.clone()
    }
}

macro_rules! fixture {
    ($name:literal) => {
        include_str!(concat!("../fixtures/catalogue/", $name, ".json"))
    };
}

fn id<T: std::str::FromStr>(raw: &str) -> T
where
    T::Err: std::fmt::Debug,
{
    format!("tidal:{raw}").parse().expect("an id")
}

fn own_path(rest: &str) -> String {
    format!("/playlists/{OWN}{rest}")
}

fn titles<'a>(tracks: impl IntoIterator<Item = &'a Track>) -> Vec<&'a str> {
    tracks
        .into_iter()
        .map(|track| track.title.as_str())
        .collect()
}

fn names(items: &[Item]) -> Vec<&str> {
    items
        .iter()
        .map(|item| match item {
            Item::Track(track) => track.title.as_str(),
            Item::Album(album) => album.title.as_str(),
            Item::Artist(artist) => artist.name.as_str(),
            Item::Playlist(playlist) => playlist.title.as_str(),
            other => panic!("Tidal has no {other:?}"),
        })
        .collect()
}

fn shelves(page: &[Shelf]) -> Vec<(&str, Vec<&str>)> {
    page.iter()
        .map(|shelf| (shelf.title.as_str(), names(&shelf.items)))
        .collect()
}

/// Every way a request can go wrong that is not about what was asked for.
fn failures() -> [ProviderError; 6] {
    [
        ProviderError::AuthRequired,
        ProviderError::AuthExpired,
        ProviderError::Network("made up".into()),
        ProviderError::RateLimited,
        ProviderError::Incompatible("made up".into()),
        ProviderError::Other("made up".into()),
    ]
}

/// A row for a made-up track with nothing in it but what is needed.
fn plain(number: usize) -> Value {
    json!({ "id": number, "title": format!("Track {number}"), "duration": 60 })
}

#[test]
fn a_picture_is_made_only_of_an_id_that_is_one() {
    assert_eq!(
        picture("0a1b2c3d-0000-4000-8000-000000000071", 640).as_deref(),
        Some("https://resources.tidal.com/images/0a1b2c3d/0000/4000/8000/000000000071/640x640.jpg")
    );
    for odd in [
        "",
        "https://elsewhere.example/a.jpg",
        "../../0a1b2c3d-0000-4000-8000-0000000",
        "0a1b2c3d-0000-4000-8000-00000000007?",
        "0a1b2c3d00000400080000000000000000071",
        "0a1b2c3d-0000-4000-8000-0000000000é",
    ] {
        assert_eq!(picture(odd, 640), None, "{odd:?}");
    }
}

#[tokio::test]
async fn a_track_is_read_whole() {
    let stand = Stand::new().giving("/tracks/9001", fixture!("track"));
    let track = track(&stand, &id("9001")).await.unwrap();
    assert_eq!(track.id.to_string(), "tidal:9001");
    assert_eq!(track.title, "Slow Ferry");
    assert_eq!(track.artist_line(), "Tin Lanterns, Odalys Fenwick");
    assert_eq!(track.artists[1].id, Some(id("5002")));
    let album = track.album.unwrap();
    assert_eq!(
        (album.title.as_str(), album.id),
        ("Harbour Weather", Some(id("7001")))
    );
    assert_eq!(track.duration, Some(Duration::from_secs(201)));
    assert!(track.explicit);
    assert_eq!(track.like, LikeStatus::Indifferent);
    let widths: Vec<_> = track.artwork.0.iter().map(|image| image.width).collect();
    assert_eq!(widths, [Some(160), Some(320), Some(640), Some(1280)]);
    assert!(track.artwork.0.iter().all(|image| {
        image
            .url
            .starts_with("https://resources.tidal.com/images/0a1b2c3d/")
    }));
}

#[test]
fn a_row_is_read_from_as_little_as_it_can_be() {
    let bare = read::track(&json!({ "id": "12", "title": " Pier " })).unwrap();
    assert_eq!((bare.title.as_str(), bare.duration), ("Pier", None));
    assert!(bare.artists.is_empty() && bare.artwork.0.is_empty() && bare.album.is_none());
    // One artist alone, and a cover that is no id of Tidal's.
    let row = json!({ "id": 12, "title": "Pier", "version": "Live", "duration": null,
        "artist": { "name": "Tin Lanterns", "id": 0 },
        "album": { "title": "Harbour", "cover": "https://elsewhere.example/a.jpg" } });
    let track = read::track(&row).unwrap();
    assert_eq!(track.title, "Pier (Live)");
    assert_eq!(track.artists[0].name, "Tin Lanterns");
    assert_eq!(track.artists[0].id, None);
    assert!(track.artwork.0.is_empty());
    let said = json!({ "id": 12, "title": "Pier (live)", "version": "Live" });
    assert_eq!(read::track(&said).unwrap().title, "Pier (live)");
    for odd in [
        json!(null),
        json!([]),
        json!({ "title": "No number" }),
        json!({ "id": 0, "title": "Nothing" }),
        json!({ "id": -1, "title": "Less than nothing" }),
        json!({ "id": "1/../2", "title": "A path" }),
        json!({ "id": 12 }),
        json!({ "id": 12, "title": "  " }),
    ] {
        assert!(read::track(&odd).is_none(), "{odd}");
    }
}

#[tokio::test]
async fn an_answer_about_something_else_is_not_believed() {
    let stand = Stand::new().giving("/tracks/9009", fixture!("track"));
    assert!(matches!(
        track(&stand, &id("9009")).await,
        Err(ProviderError::Incompatible(_))
    ));
}

#[tokio::test]
async fn a_search_asks_for_all_four_kinds_and_passes_over_odd_rows() {
    let stand = Stand::new().giving("/search", fixture!("search"));
    let found = search(&stand, &SearchQuery::new("  slow ferry "))
        .await
        .unwrap();
    assert_eq!(
        shelves(&found.shelves),
        [
            ("Songs", vec!["Slow Ferry", "Paper Compass (Live)"]),
            ("Albums", vec!["Harbour Weather"]),
            ("Artists", vec!["Tin Lanterns"]),
            ("Playlists", vec!["Ferries at Night", "Mine, from a search"]),
        ]
    );
    assert!(matches!(&found.top, Some(Item::Artist(artist)) if artist.name == "Tin Lanterns"));
    let playlists: Vec<_> = found.shelves[3]
        .items
        .iter()
        .map(|item| match item {
            Item::Playlist(playlist) => (playlist.owner.as_deref(), playlist.editable),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(playlists, [(Some("TIDAL"), false), (None, true)]);

    let asked = &stand.asked()[0];
    assert_eq!(asked.value("query"), Some("slow ferry"));
    assert_eq!(
        asked.value("types"),
        Some("TRACKS,ALBUMS,ARTISTS,PLAYLISTS")
    );
    assert_eq!(asked.value("limit"), Some("20"));
}

#[tokio::test]
async fn a_filtered_search_asks_for_that_kind_alone() {
    let stand = Stand::new().giving("/search", fixture!("search"));
    for (filter, asked_for, title) in [
        (SearchFilter::Tracks, "TRACKS", "Songs"),
        (SearchFilter::Albums, "ALBUMS", "Albums"),
        (SearchFilter::Artists, "ARTISTS", "Artists"),
        (SearchFilter::Playlists, "PLAYLISTS", "Playlists"),
    ] {
        let query = SearchQuery {
            text: "ferry".into(),
            filter: Some(filter),
        };
        let found = search(&stand, &query).await.unwrap();
        assert_eq!(found.top, None);
        assert_eq!(found.shelves.len(), 1);
        assert_eq!(found.shelves[0].title, title);
        let asked = stand.asked().pop().unwrap();
        assert_eq!(asked.value("types"), Some(asked_for));
        assert_eq!(asked.value("limit"), Some("50"));
    }
}

#[tokio::test]
async fn a_search_for_nothing_or_for_podcasts_asks_nothing() {
    let stand = Stand::new();
    let podcasts = SearchQuery {
        text: "ferry".into(),
        filter: Some(SearchFilter::Podcasts),
    };
    for query in [SearchQuery::new("  "), podcasts] {
        assert_eq!(
            search(&stand, &query).await.unwrap(),
            SearchResults::default()
        );
    }
    assert!(stand.asked().is_empty());
}

#[tokio::test]
async fn a_top_hit_is_read_from_a_list_of_them_too() {
    let hits = json!({ "tracks": { "items": [] },
        "topHits": [{ "type": "TRACKS", "value": plain(12) }, { "type": "ALBUMS" }] });
    let stand = Stand::new().giving("/search", &hits.to_string());
    let found = search(&stand, &SearchQuery::new("a")).await.unwrap();
    assert!(matches!(found.top, Some(Item::Track(track)) if track.title == "Track 12"));
    assert!(found.shelves.is_empty());
}

#[tokio::test]
async fn an_album_comes_with_its_tracks_and_lends_them_its_cover() {
    let stand = Stand::new()
        .giving("/albums/7001", fixture!("album"))
        .giving("/albums/7001/tracks", fixture!("album_tracks"));
    let (album, tracks) = album(&stand, &id("7001")).await.unwrap();
    assert_eq!(
        (album.title.as_str(), album.year),
        ("Harbour Weather", Some(2021))
    );
    assert_eq!(album.artists[0].name, "Tin Lanterns");
    // The one Tidal does not stream here is listed as the others are.
    assert_eq!(
        titles(&tracks),
        [
            "Slow Ferry",
            "Paper Compass (Live)",
            "Not Offered Here",
            "Untitled Pier"
        ]
    );
    assert_eq!(tracks[3].album.as_ref().unwrap().title, "Harbour Weather");
    assert_eq!(tracks[3].artwork, album.artwork);
}

#[tokio::test]
async fn a_long_list_is_read_to_its_end_however_little_comes_at_a_time() {
    let rows: Vec<_> = (1..=130).map(plain).collect();
    let stand = Stand::new()
        .giving("/albums/7001", fixture!("album"))
        .paged("/albums/7001/tracks", rows, 40);
    let (_, tracks) = album(&stand, &id("7001")).await.unwrap();
    assert_eq!(tracks.len(), 130);
    assert_eq!(tracks[129].title, "Track 130");
    let offsets: Vec<_> = stand
        .asked()
        .iter()
        .filter_map(|asked| asked.value("offset").map(str::to_owned))
        .collect();
    assert_eq!(offsets, ["0", "40", "80", "120"]);
}

#[tokio::test]
async fn a_list_that_says_more_than_it_gives_comes_to_an_end() {
    // It says there are more and gives none, or never stops giving.
    let stand = Stand::new().with("/short", |asked| {
        let items = if asked.value("offset") == Some("0") {
            vec![plain(1)]
        } else {
            Vec::new()
        };
        Ok(json!({ "items": items, "totalNumberOfItems": 9 }))
    });
    assert_eq!(all(&stand, "/short", &[], 50).await.unwrap().len(), 1);
    assert_eq!(stand.asked().len(), 2);

    let stand = Stand::new().with("/endless", |_| {
        Ok(json!({ "items": [plain(1)], "totalNumberOfItems": 1_000_000 }))
    });
    let rows = all(&stand, "/endless", &[], 50).await.unwrap();
    assert_eq!(rows.len(), MOST_PAGES);

    // With no count, a page that is not full is the last.
    let stand = Stand::new().with("/uncounted", |asked| {
        let left = if asked.value("offset") == Some("0") {
            2
        } else {
            1
        };
        Ok(json!({ "items": vec![plain(1); left] }))
    });
    assert_eq!(all(&stand, "/uncounted", &[], 2).await.unwrap().len(), 3);
}

fn artist_stand() -> Stand {
    Stand::new()
        .giving("/artists/5001", fixture!("artist"))
        .giving("/artists/5001/toptracks", fixture!("artist_top_tracks"))
        .with("/artists/5001/albums", |asked| {
            let answer = match asked.value("filter") {
                None => fixture!("artist_albums"),
                Some("EPSANDSINGLES") => fixture!("artist_singles"),
                Some(other) => panic!("no such filter: {other}"),
            };
            Ok(serde_json::from_str(answer).unwrap())
        })
}

#[tokio::test]
async fn an_artist_has_top_tracks_albums_and_singles() {
    let stand = artist_stand();
    let (artist, page) = artist(&stand, &id("5001")).await.unwrap();
    assert_eq!(artist.name, "Tin Lanterns");
    assert_eq!(page.title, "Tin Lanterns");
    // Only the sizes every artist has.
    let widths: Vec<_> = artist.artwork.0.iter().map(|image| image.width).collect();
    assert_eq!(widths, [Some(160), Some(320)]);
    // A single among the albums is put with the singles, and once.
    assert_eq!(
        shelves(&page.shelves),
        [
            ("Top tracks", vec!["Paper Compass (Live)", "Slow Ferry"]),
            ("Albums", vec!["Harbour Weather"]),
            ("Singles & EPs", vec!["One Bell", "Tide Tables"]),
        ]
    );
}

#[tokio::test]
async fn an_artist_page_does_without_a_list_tidal_will_not_give() {
    let stand = artist_stand()
        .failing("/artists/5001/albums", ProviderError::Other("400".into()))
        .failing(
            "/artists/5001/toptracks",
            ProviderError::NotFound("none".into()),
        );
    let (_, page) = artist(&stand, &id("5001")).await.unwrap();
    assert!(page.shelves.is_empty());

    // But not without an answer to anything.
    for error in failures().into_iter().filter(stops_everything) {
        let stand = artist_stand().failing("/artists/5001/albums", error.clone());
        assert_eq!(artist(&stand, &id("5001")).await.unwrap_err(), error);
    }
}

#[tokio::test]
async fn a_playlist_is_editable_only_for_who_made_it() {
    let stand = |user: Option<&str>| Stand {
        user: user.map(str::to_owned),
        ..Stand::new()
            .giving(&own_path(""), fixture!("playlist"))
            .giving(&own_path("/items"), fixture!("playlist_items"))
    };
    let (mine, tracks) = playlist(&stand(Some(USER)), &id(OWN)).await.unwrap();
    assert!(mine.editable);
    assert_eq!(mine.title, "Evening Crossing");
    assert_eq!(mine.track_count, Some(3));
    // The video and the odd row are passed over, a second place is kept.
    assert_eq!(
        titles(&tracks),
        [
            "Slow Ferry",
            "Paper Compass (Live)",
            "Slow Ferry",
            "Not Offered Here"
        ]
    );
    for user in [None, Some("4300")] {
        let (theirs, _) = playlist(&stand(user), &id(OWN)).await.unwrap();
        assert!(!theirs.editable, "{user:?}");
    }
}

#[tokio::test]
async fn the_library_has_the_four_sections_tidal_has() {
    let favourites = |list: &str| format!("/users/{USER}/favorites/{list}");
    let stand = Stand::new()
        .giving(&favourites("tracks"), fixture!("favourite_tracks"))
        .giving(&favourites("albums"), fixture!("favourite_albums"))
        .giving(&favourites("artists"), fixture!("favourite_artists"))
        .giving(&favourites("playlists"), fixture!("favourite_playlists"))
        .giving(
            &format!("/users/{USER}/playlists"),
            fixture!("own_playlists"),
        );
    for section in [LibrarySection::Tracks, LibrarySection::Liked] {
        let items = library(&stand, section).await.unwrap();
        assert_eq!(names(&items), ["Paper Compass (Live)", "Slow Ferry"]);
        assert!(
            items
                .iter()
                .all(|item| item.track().unwrap().like == LikeStatus::Liked)
        );
        let asked = stand.asked().pop().unwrap();
        assert_eq!(asked.value("order"), Some("DATE"));
        assert_eq!(asked.value("orderDirection"), Some("DESC"));
    }
    let albums = library(&stand, LibrarySection::Albums).await.unwrap();
    assert_eq!(names(&albums), ["Harbour Weather"]);

    let artists = library(&stand, LibrarySection::Artists).await.unwrap();
    assert_eq!(names(&artists), ["Tin Lanterns", "Odalys Fenwick"]);
    // One with no picture has an album's cover.
    assert!(matches!(&artists[1], Item::Artist(artist) if artist.artwork.0.len() == 4));

    let playlists = library(&stand, LibrarySection::Playlists).await.unwrap();
    let listed: Vec<_> = playlists
        .iter()
        .map(|item| match item {
            Item::Playlist(playlist) => (
                playlist.title.as_str(),
                playlist.editable,
                playlist.owner.as_deref(),
            ),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(
        listed,
        [
            ("Evening Crossing", true, None),
            ("Without a maker", true, None),
            ("Ferries at Night", false, Some("TIDAL")),
            ("A Friend's List", false, Some("Made-Up Friend")),
        ]
    );
}

#[tokio::test]
async fn sections_tidal_has_not_are_unsupported() {
    let stand = Stand::new();
    for (section, capability) in [
        (LibrarySection::History, Capability::History),
        (LibrarySection::Podcasts, Capability::Podcasts),
        (LibrarySection::Uploads, Capability::Uploads),
    ] {
        assert_eq!(
            library(&stand, section).await,
            Err(ProviderError::Unsupported(capability))
        );
        assert!(!capabilities().contains(&capability));
    }
    assert!(stand.asked().is_empty());
}

#[tokio::test]
async fn a_like_is_a_favourite_and_a_dislike_takes_it_back() {
    let list = format!("/users/{USER}/favorites/tracks");
    let one = format!("{list}/9001");
    let stand = Stand::new()
        .with(&list, |_| Ok(Value::Null))
        .with(&one, |_| Ok(Value::Null));
    rate(&stand, &id("9001"), LikeStatus::Liked).await.unwrap();
    rate(&stand, &id("9001"), LikeStatus::Indifferent)
        .await
        .unwrap();
    rate(&stand, &id("9001"), LikeStatus::Disliked)
        .await
        .unwrap();
    let asked = stand.asked();
    assert_eq!(asked.len(), 3);
    assert_eq!((asked[2].verb, &asked[2].path), (Some(Verb::Delete), &one));
    assert_eq!(asked[0].verb, Some(Verb::Post));
    assert_eq!(asked[0].form, owned(&[("trackId", "9001")]));
    assert_eq!((asked[1].verb, &asked[1].path), (Some(Verb::Delete), &one));

    // What is no favourite needs no taking out.
    let stand = Stand::new().failing(&one, ProviderError::NotFound("404".into()));
    rate(&stand, &id("9001"), LikeStatus::Indifferent)
        .await
        .unwrap();
}

#[tokio::test]
async fn tracks_are_added_under_the_newest_tag() {
    let stand = Stand::new()
        .giving(&own_path(""), fixture!("playlist"))
        .with(&own_path("/items"), |_| Ok(json!({ "addedItemIds": [] })));
    let tracks: Vec<TrackId> = (1..=150).map(|number| id(&number.to_string())).collect();
    playlist_add(&stand, &id(OWN), &tracks).await.unwrap();
    let changes = stand.changes();
    assert_eq!(changes.len(), 2);
    for (change, tag) in changes.iter().zip(["\"tag-1\"", "\"tag-2\""]) {
        assert_eq!(change.verb, Some(Verb::Post));
        assert_eq!(change.tag.as_deref(), Some(tag));
        assert_eq!(change.value("onDupes"), Some("ADD"));
        assert_eq!(change.value("onArtifactNotFound"), Some("FAIL"));
    }
    let ids = |at: usize| changes[at].value("trackIds").unwrap().split(',').count();
    assert_eq!((ids(0), ids(1)), (100, 50));
    assert!(
        changes[1]
            .value("trackIds")
            .unwrap()
            .starts_with("101,102,")
    );
}

#[tokio::test]
async fn every_place_of_a_track_is_taken_out_and_no_other() {
    let stand = Stand::new()
        .giving(&own_path(""), fixture!("playlist"))
        .giving(&own_path("/items"), fixture!("playlist_items"))
        .with(&own_path("/items/0,4"), |_| Ok(Value::Null));
    playlist_remove(&stand, &id(OWN), &[id("9001"), id("77")])
        .await
        .unwrap();
    // The tag, then the list, then the change. The video and the row
    // that cannot be read count as places.
    assert_eq!(
        stand.paths(),
        [own_path(""), own_path("/items"), own_path("/items/0,4")]
    );
    let change = &stand.changes()[0];
    assert_eq!(change.verb, Some(Verb::Delete));
    assert_eq!(change.tag.as_deref(), Some("\"tag-1\""));

    // A track that is not on it changes nothing, nor does a video of
    // the same number.
    let before = stand.changes().len();
    playlist_remove(&stand, &id(OWN), &[id("77"), id("8801")])
        .await
        .unwrap();
    assert_eq!(stand.changes().len(), before);
}

#[tokio::test]
async fn many_places_are_looked_up_afresh_for_each_request() {
    let left = std::sync::Arc::new(Mutex::new(vec![7_u64; 120]));
    let mut stand = Stand::new().giving(&own_path(""), fixture!("playlist"));
    let rows = left.clone();
    stand = stand.with(&own_path("/items"), move |asked| {
        let rows = rows.lock().unwrap();
        let offset = asked.value("offset").unwrap().parse().unwrap();
        let some: Vec<_> = rows
            .iter()
            .skip(offset)
            .take(100)
            .map(|number| json!({ "type": "track", "item": { "id": number, "title": "Seven" } }))
            .collect();
        Ok(json!({ "items": some, "totalNumberOfItems": rows.len() }))
    });
    for count in [50, 20] {
        let places: Vec<_> = (0..count).map(|place: usize| place.to_string()).collect();
        let rows = left.clone();
        stand = stand.with(
            &own_path(&format!("/items/{}", places.join(","))),
            move |_| {
                rows.lock().unwrap().drain(..count);
                Ok(Value::Null)
            },
        );
    }
    playlist_remove(&stand, &id(OWN), &[id("7")]).await.unwrap();
    assert!(left.lock().unwrap().is_empty());
    let tags: Vec<_> = stand
        .changes()
        .into_iter()
        .filter_map(|change| change.tag)
        .collect();
    assert_eq!(tags, ["\"tag-1\"", "\"tag-2\"", "\"tag-3\""]);
}

#[tokio::test]
async fn a_removal_that_changes_nothing_is_not_made_for_ever() {
    let stand = Stand::new()
        .giving(&own_path(""), fixture!("playlist"))
        .giving(&own_path("/items"), fixture!("playlist_items"))
        .with(&own_path("/items/3"), |_| Ok(Value::Null));
    playlist_remove(&stand, &id(OWN), &[id("9002")])
        .await
        .unwrap();
    assert_eq!(stand.changes().len(), 1);
}

#[tokio::test]
async fn a_new_playlist_is_made_and_filled() {
    let made = format!("/users/{USER}/playlists");
    let stand = Stand::new()
        .giving(&made, fixture!("playlist"))
        .giving(&own_path(""), fixture!("playlist"))
        .with(&own_path("/items"), |_| Ok(Value::Null));
    let new = NewPlaylist {
        title: "  Evening Crossing ".into(),
        description: " For the boat. ".into(),
        tracks: vec![id("9001")],
        ..NewPlaylist::default()
    };
    let playlist = playlist_create(&stand, &new).await.unwrap();
    assert_eq!(playlist.id, id(OWN));
    assert!(playlist.editable);
    assert_eq!(playlist.track_count, Some(1));
    let changes = stand.changes();
    assert_eq!(changes[0].path, made);
    assert_eq!(
        changes[0].form,
        owned(&[
            ("title", "Evening Crossing"),
            ("description", "For the boat.")
        ])
    );
    assert_eq!(changes[0].tag, None);
    assert_eq!(changes[1].value("trackIds"), Some("9001"));

    // Made, but not filled: said so, unless it is the sign-in or the
    // network.
    for error in failures() {
        let stand = Stand::new()
            .giving(&made, fixture!("playlist"))
            .failing(&own_path(""), error.clone());
        let said = playlist_create(&stand, &new).await.unwrap_err();
        if stops_everything(&error) {
            assert_eq!(said, error);
        } else {
            assert!(said.to_string().starts_with("the playlist was made, but"));
        }
    }
}

#[tokio::test]
async fn a_playlist_that_cannot_be_named_is_not_made() {
    let stand = Stand::new();
    let nameless = NewPlaylist {
        title: "  ".into(),
        ..NewPlaylist::default()
    };
    assert!(matches!(
        playlist_create(&stand, &nameless).await,
        Err(ProviderError::Other(_))
    ));
    assert!(matches!(
        playlist_edit(&stand, &id(OWN), Some(" "), None).await,
        Err(ProviderError::Other(_))
    ));
    assert!(stand.asked().is_empty());
}

#[tokio::test]
async fn an_edit_sends_back_what_stays_as_it_was() {
    let stand = Stand::new().giving(&own_path(""), fixture!("playlist"));
    playlist_edit(&stand, &id(OWN), Some(" Late Crossing "), None)
        .await
        .unwrap();
    playlist_edit(&stand, &id(OWN), None, Some(""))
        .await
        .unwrap();
    playlist_edit(&stand, &id(OWN), None, None).await.unwrap();
    let changes = stand.changes();
    assert_eq!(changes.len(), 2);
    assert_eq!(
        changes[0].form,
        owned(&[("title", "Late Crossing"), ("description", "Made up.")])
    );
    assert_eq!(
        changes[1].form,
        owned(&[("title", "Evening Crossing"), ("description", "")])
    );
    assert_eq!(changes[0].tag.as_deref(), Some("\"tag-1\""));
    assert_eq!(changes[1].tag.as_deref(), Some("\"tag-2\""));
}

#[tokio::test]
async fn a_playlist_is_deleted_under_its_tag_or_any() {
    for (tagless, tag) in [(false, "\"tag-1\""), (true, "*")] {
        let stand = Stand {
            tagless,
            ..Stand::new().giving(&own_path(""), fixture!("playlist"))
        };
        playlist_delete(&stand, &id(OWN)).await.unwrap();
        let changes = stand.changes();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].verb, Some(Verb::Delete));
        assert_eq!(changes[0].path, own_path(""));
        assert_eq!(changes[0].tag.as_deref(), Some(tag));
    }
}

#[tokio::test]
async fn lyrics_are_timed_where_they_can_be() {
    let path = "/tracks/9001/lyrics";
    let stand = Stand::new().giving(path, fixture!("lyrics"));
    let found = lyrics(&stand, &id("9001")).await.unwrap().unwrap();
    assert_eq!(found.source, "Tidal (MADE UP WORDS)");
    let LyricsBody::Synced(lines) = found.body else {
        panic!("not timed");
    };
    let lines: Vec<_> = lines
        .iter()
        .map(|line| (line.start.as_millis(), line.text.as_str()))
        .collect();
    assert_eq!(
        lines,
        [
            (12_500, "First made-up line"),
            (20_050, ""),
            (62_345, "Second made-up line")
        ]
    );

    let plain = json!({ "lyrics": "Words", "subtitles": "no times here" });
    let stand = Stand::new().giving(path, &plain.to_string());
    let found = lyrics(&stand, &id("9001")).await.unwrap().unwrap();
    assert_eq!(found.source, "Tidal");
    assert_eq!(found.body, LyricsBody::Plain("Words".into()));
}

#[tokio::test]
async fn no_lyrics_is_no_error() {
    let path = "/tracks/9001/lyrics";
    let stand = Stand::new().failing(path, ProviderError::NotFound("404".into()));
    assert_eq!(lyrics(&stand, &id("9001")).await, Ok(None));
    let stand = Stand::new().giving(path, r#"{ "lyrics": null, "subtitles": " " }"#);
    assert_eq!(lyrics(&stand, &id("9001")).await, Ok(None));
    for error in failures() {
        let stand = Stand::new().failing(path, error.clone());
        assert_eq!(lyrics(&stand, &id("9001")).await, Err(error));
    }
}

#[test]
fn a_line_may_have_several_times_and_odd_ones_are_left_alone() {
    let lines =
        read::timed("[00:30.1][00:10] Twice\n[ar: nobody]\n[99999:00] Never\n[00:é0] No\n[");
    let lines: Vec<_> = lines
        .iter()
        .map(|line| (line.start.as_millis(), line.text.as_str()))
        .collect();
    assert_eq!(lines, [(10_000, "Twice"), (30_100, "Twice")]);
}

#[tokio::test]
async fn radio_is_the_track_s_mix_without_the_track() {
    let stand = Stand::new()
        .giving("/tracks/9001", fixture!("track"))
        .giving("/pages/mix", fixture!("mix_page"));
    let tracks = radio(&stand, &id("9001")).await.unwrap();
    assert_eq!(
        titles(&tracks),
        ["Paper Compass (Live)", "Not Offered Here"]
    );
    assert_eq!(stand.asked()[1].value("mixId"), Some("0011aabbccdd22"));

    // The page is refused, or holds no tracks: the older way.
    for page in [
        Stand::new().failing("/pages/mix", ProviderError::NotFound("404".into())),
        Stand::new().giving("/pages/mix", r#"{ "rows": [] }"#),
    ] {
        let stand = page
            .giving("/tracks/9001", fixture!("track"))
            .giving("/mixes/0011aabbccdd22/items", fixture!("mix_items"));
        let tracks = radio(&stand, &id("9001")).await.unwrap();
        assert_eq!(titles(&tracks), ["Paper Compass (Live)"]);
    }

    for error in failures().into_iter().filter(stops_everything) {
        let stand = Stand::new()
            .giving("/tracks/9001", fixture!("track"))
            .failing("/pages/mix", error.clone());
        assert_eq!(radio(&stand, &id("9001")).await, Err(error));
        assert_eq!(stand.asked().len(), 2);
    }
}

#[tokio::test]
async fn a_track_with_no_mix_has_no_radio() {
    for mixes in [json!(null), json!({}), json!({ "TRACK_MIX": "../users/1" })] {
        let mut row = plain(12);
        row["mixes"] = mixes;
        let stand = Stand::new().giving("/tracks/12", &row.to_string());
        assert_eq!(radio(&stand, &id("12")).await, Ok(Vec::new()));
        assert_eq!(stand.asked().len(), 1);
    }
}

#[tokio::test]
async fn home_keeps_the_lists_azmusic_can_show() {
    let stand = Stand::new().giving("/pages/home", fixture!("home"));
    let page = home(&stand).await.unwrap();
    assert_eq!(page.title, "Home");
    assert_eq!(
        shelves(&page.shelves),
        [
            ("New albums", vec!["Harbour Weather"]),
            (
                "Suggested for you",
                vec!["Ferries at Night", "Tin Lanterns"]
            ),
            ("New tracks", vec!["Slow Ferry", "Paper Compass (Live)"]),
            ("Worth a listen", vec!["Tide Tables"]),
        ]
    );
    let asked = &stand.asked()[0];
    assert_eq!(asked.value("deviceType"), Some("BROWSER"));
    assert_eq!(asked.value("locale"), Some("en_US"));
}

#[tokio::test]
async fn an_id_of_an_odd_shape_is_refused_before_anything_is_asked() {
    let stand = Stand::new();
    let refused = |result: Result<()>| {
        assert!(
            matches!(result, Err(ProviderError::NotFound(_))),
            "{result:?}"
        );
    };
    for odd in [
        "9001/../../users/1",
        "9001?limit=1",
        "9 001",
        "abc",
        "%2e%2e",
        "٣",
        "123456789012345678901",
    ] {
        refused(track(&stand, &id(odd)).await.map(drop));
        refused(album(&stand, &id(odd)).await.map(drop));
        refused(artist(&stand, &id(odd)).await.map(drop));
        refused(lyrics(&stand, &id(odd)).await.map(drop));
        refused(radio(&stand, &id(odd)).await.map(drop));
        refused(rate(&stand, &id(odd), LikeStatus::Liked).await);
        refused(playlist_add(&stand, &id(OWN), &[id("1"), id(odd)]).await);
        refused(playlist_remove(&stand, &id(OWN), &[id(odd)]).await);
        let new = NewPlaylist {
            title: "A list".into(),
            tracks: vec![id(odd)],
            ..NewPlaylist::default()
        };
        refused(playlist_create(&stand, &new).await.map(drop));
    }
    for odd in ["9001", "0a1b2c3d-0000-4000-8000-00000000000/", "../users"] {
        refused(playlist(&stand, &id(odd)).await.map(drop));
        refused(playlist_add(&stand, &id(odd), &[id("1")]).await);
        refused(playlist_remove(&stand, &id(odd), &[id("1")]).await);
        refused(playlist_edit(&stand, &id(odd), Some("A"), None).await);
        refused(playlist_delete(&stand, &id(odd)).await);
    }
    // Another service's.
    refused(
        track(&stand, &"other:9001".parse().unwrap())
            .await
            .map(drop),
    );
    refused(playlist_delete(&stand, &format!("other:{OWN}").parse().unwrap()).await);
    assert!(stand.asked().is_empty());
}

#[tokio::test]
async fn what_is_the_user_s_needs_one_and_asks_nothing_without() {
    let stand = Stand::signed_out();
    let needs = |result: Result<()>| assert_eq!(result, Err(ProviderError::AuthRequired));
    for section in [
        LibrarySection::Playlists,
        LibrarySection::Tracks,
        LibrarySection::Albums,
        LibrarySection::Artists,
        LibrarySection::Liked,
    ] {
        needs(library(&stand, section).await.map(drop));
    }
    needs(rate(&stand, &id("1"), LikeStatus::Liked).await);
    // Signed out comes before a playlist there is not.
    for list in [OWN, "anything"] {
        needs(playlist_add(&stand, &id(list), &[]).await);
        needs(playlist_remove(&stand, &id(list), &[id("1")]).await);
        needs(playlist_edit(&stand, &id(list), Some("A"), None).await);
        needs(playlist_delete(&stand, &id(list)).await);
    }
    needs(
        playlist_create(&stand, &NewPlaylist::default())
            .await
            .map(drop),
    );
    assert!(stand.asked().is_empty());

    // An account's number goes into a path as well.
    let stand = Stand {
        user: Some("4200/../1".into()),
        ..Stand::default()
    };
    assert!(matches!(
        library(&stand, LibrarySection::Liked).await,
        Err(ProviderError::Other(_))
    ));
}

/// Every request of every method, failing in every way.
#[tokio::test]
async fn an_error_is_passed_on_and_what_was_not_found_is_named() {
    let failing = |error: &ProviderError| {
        let mut stand = Stand::new();
        for path in [
            "/tracks/1".to_owned(),
            "/albums/1".to_owned(),
            "/albums/1/tracks".to_owned(),
            "/artists/1".to_owned(),
            "/artists/1/toptracks".to_owned(),
            "/artists/1/albums".to_owned(),
            "/search".to_owned(),
            "/pages/home".to_owned(),
            own_path(""),
            own_path("/items"),
            format!("/users/{USER}/playlists"),
            format!("/users/{USER}/favorites/tracks"),
            format!("/users/{USER}/favorites/tracks/1"),
        ] {
            stand = stand.failing(&path, error.clone());
        }
        stand
    };
    async fn every(stand: &Stand) -> Vec<(&'static str, Result<()>)> {
        let one = [id("1")];
        let new = NewPlaylist {
            title: "A list".into(),
            ..NewPlaylist::default()
        };
        let list = id(OWN);
        vec![
            ("track", track(stand, &one[0]).await.map(drop)),
            ("album", album(stand, &id("1")).await.map(drop)),
            ("artist", artist(stand, &id("1")).await.map(drop)),
            ("playlist", playlist(stand, &list).await.map(drop)),
            ("track", radio(stand, &one[0]).await.map(drop)),
            ("track", rate(stand, &one[0], LikeStatus::Liked).await),
            ("playlist", playlist_add(stand, &list, &one).await),
            ("playlist", playlist_remove(stand, &list, &one).await),
            (
                "playlist",
                playlist_edit(stand, &list, Some("A"), None).await,
            ),
            ("playlist", playlist_delete(stand, &list).await),
            ("", playlist_create(stand, &new).await.map(drop)),
            ("", home(stand).await.map(drop)),
            ("", search(stand, &SearchQuery::new("a")).await.map(drop)),
            ("", library(stand, LibrarySection::Liked).await.map(drop)),
            (
                "",
                library(stand, LibrarySection::Playlists).await.map(drop),
            ),
        ]
    }
    for error in failures() {
        for (at, (_, result)) in every(&failing(&error)).await.into_iter().enumerate() {
            assert_eq!(result, Err(error.clone()), "method {at}");
        }
    }
    let missing = ProviderError::NotFound("404".into());
    for (what, result) in every(&failing(&missing)).await {
        let expected = if what.is_empty() {
            missing.clone()
        } else {
            not_found(what)
        };
        assert_eq!(result, Err(expected));
    }
}

#[tokio::test]
async fn an_answer_of_another_shape_is_said_to_be_one() {
    for odd in ["null", "[]", "{}", r#"{ "items": 3, "rows": 3 }"#] {
        let mut stand = Stand::new();
        for path in [
            "/tracks/1",
            "/albums/1",
            "/albums/1/tracks",
            "/artists/1",
            "/artists/1/toptracks",
            "/artists/1/albums",
            "/search",
            "/pages/home",
            &own_path(""),
            &own_path("/items"),
            &format!("/users/{USER}/favorites/albums"),
            &format!("/users/{USER}/playlists"),
        ] {
            stand = stand.giving(path, odd);
        }
        let new = NewPlaylist {
            title: "A list".into(),
            ..NewPlaylist::default()
        };
        let results = [
            track(&stand, &id("1")).await.map(drop),
            album(&stand, &id("1")).await.map(drop),
            artist(&stand, &id("1")).await.map(drop),
            playlist(&stand, &id(OWN)).await.map(drop),
            playlist_edit(&stand, &id(OWN), None, Some("Words")).await,
            playlist_remove(&stand, &id(OWN), &[id("1")]).await,
            playlist_create(&stand, &new).await.map(drop),
            search(&stand, &SearchQuery::new("a")).await.map(drop),
            home(&stand).await.map(drop),
            library(&stand, LibrarySection::Albums).await.map(drop),
        ];
        for (at, result) in results.into_iter().enumerate() {
            assert!(
                matches!(result, Err(ProviderError::Incompatible(_))),
                "method {at} said {result:?} to {odd}"
            );
        }
    }
}
