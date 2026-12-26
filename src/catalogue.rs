// SPDX-FileCopyrightText: 2026 Azalea224 and azmusic contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Tidal's catalogue and what is the user's in it, through the interface
//! Tidal's own applications use.
//!
//! The seam: `lib.rs` calls what is `pub(crate)` here, each function
//! named after the provider method it answers, and nothing else. Every
//! id is Tidal's own, under the provider id `tidal`.
//!
//! Tidal describes this interface nowhere. The paths, the parameters and
//! the shape of the answers were learnt from how two other open clients
//! use it: SONE, and for what SONE does by another way (making and
//! renaming a playlist, an artist's singles) python-tidal. Nothing here
//! has met Tidal itself.
//!
//! An id goes into a path only once it has the shape Tidal's have. What
//! is the user's asks first who is signed in, and asks Tidal nothing when
//! nobody is.

mod read;

#[cfg(test)]
mod tests;

use azmusic_model::{
    Album, AlbumId, AlbumRef, Artist, ArtistId, Item, LikeStatus, Lyrics, LyricsBody, Page,
    Playlist, PlaylistId, SearchFilter, SearchQuery, SearchResults, Shelf, Track, TrackId,
};
use azmusic_provider::{
    Capability, LibrarySection, NewPlaylist, PlaylistPrivacy, ProviderError, Result,
};
use serde_json::Value;

use crate::ask::{Ask, Verb};

/// The most pages of one list that are asked for. A longer list comes
/// back cut short; none that Tidal lets anyone make should be.
const MOST_PAGES: usize = 200;
/// Rows asked for at a time. Tidal may give fewer, which is no harm.
const ALBUMS_AT_A_TIME: usize = 50;
const PLAYLISTS_AT_A_TIME: usize = 50;
const TRACKS_AT_A_TIME: usize = 100;
/// The lists of favourites take far more than the others.
const FAVOURITES_AT_A_TIME: usize = 500;
/// How many of an artist's best known tracks are shown.
const TOP_TRACKS: &str = "20";
/// How many tracks one request adds to a playlist.
const ADDED_AT_A_TIME: usize = 100;
/// How many places one request takes out of a playlist.
const REMOVED_AT_A_TIME: usize = 50;
/// The tag to name when Tidal gave none: any.
const ANY_TAG: &str = "*";

/// The newest first, for a list of favourites.
const NEWEST_FIRST: [(&str, &str); 2] = [("order", "DATE"), ("orderDirection", "DESC")];
/// What the pages Tidal lays out itself are asked for with.
const AS_A_BROWSER: [(&str, &str); 2] = [("deviceType", "BROWSER"), ("locale", "en_US")];

/// What of the provider interface this file answers, for
/// `Provider::capabilities`. A method that is not among these answers
/// [`ProviderError::Unsupported`].
pub(crate) fn capabilities() -> Vec<Capability> {
    vec![
        Capability::Home,
        Capability::Search,
        Capability::Catalog,
        Capability::TrackInfo,
        Capability::Library,
        Capability::Rating,
        Capability::PlaylistEditing,
        Capability::Lyrics,
        Capability::Radio,
    ]
}

/// A track's page at Tidal, with `{id}` where its number goes.
pub(crate) const TRACK_URL: &str = "https://tidal.com/browse/track/{id}";

/// A picture's address from the id Tidal gives for it, `side` pixels
/// square. `None` for anything that is no such id.
///
/// Tidal keeps a picture in a few sizes and refuses any other: 160, 320,
/// 640 and 1280 for an album's cover, 160 and 320 for every artist's
/// picture.
pub(crate) fn picture(id: &str, side: u32) -> Option<String> {
    read::is_uuid(id).then(|| {
        format!(
            "https://resources.tidal.com/images/{}/{side}x{side}.jpg",
            id.replace('-', "/")
        )
    })
}

fn not_found(what: &str) -> ProviderError {
    ProviderError::NotFound(format!("Tidal has no such {what}"))
}

fn unreadable(what: &str) -> ProviderError {
    ProviderError::Incompatible(format!("Tidal's answer did not hold the {what}"))
}

/// Says in words what was not found; any other error stays as it is.
fn naming(what: &'static str) -> impl Fn(ProviderError) -> ProviderError {
    move |error| match error {
        ProviderError::NotFound(_) => not_found(what),
        other => other,
    }
}

/// Whether an error would meet the next request as well, so that asking
/// another way is no use.
fn stops_everything(error: &ProviderError) -> bool {
    matches!(
        error,
        ProviderError::AuthRequired
            | ProviderError::AuthExpired
            | ProviderError::Network(_)
            | ProviderError::RateLimited
    )
}

/// One of the numbers Tidal knows its tracks, albums and artists by, out
/// of an id azmusic hands back.
macro_rules! number {
    ($id:expr, $what:literal) => {
        if $id.provider().as_str() == crate::PROVIDER_ID && read::is_number($id.raw()) {
            Ok($id.raw())
        } else {
            Err(not_found($what))
        }
    };
}

fn numbers(tracks: &[TrackId]) -> Result<Vec<&str>> {
    tracks.iter().map(|track| number!(track, "track")).collect()
}

fn playlist_path(id: &PlaylistId) -> Result<String> {
    if id.provider().as_str() == crate::PROVIDER_ID && read::is_uuid(id.raw()) {
        Ok(format!("/playlists/{}", id.raw()))
    } else {
        Err(not_found("playlist"))
    }
}

/// Tidal's number for whoever is signed in, for what is theirs.
fn signed_in(ask: &dyn Ask) -> Result<String> {
    let user = ask.user().ok_or(ProviderError::AuthRequired)?;
    if read::is_number(&user) {
        Ok(user)
    } else {
        Err(ProviderError::Other(
            "the Tidal account's number is none".to_owned(),
        ))
    }
}

/// A playlist's title as it is sent.
fn titled(title: &str) -> Result<&str> {
    let title = title.trim();
    if title.is_empty() {
        return Err(ProviderError::Other("a playlist needs a title".to_owned()));
    }
    Ok(title)
}

/// The rows of one answer.
fn rows_of(answer: &mut Value) -> Result<Vec<Value>> {
    match answer.get_mut("items").map(Value::take) {
        Some(Value::Array(rows)) => Ok(rows),
        _ => Err(unreadable("list")),
    }
}

/// Every row of a list, however many requests that takes. The rows are
/// as Tidal gave them, unreadable ones included, so that a row's place
/// here is its place in the list.
async fn all(
    ask: &dyn Ask,
    path: &str,
    query: &[(&str, &str)],
    at_a_time: usize,
) -> Result<Vec<Value>> {
    let limit = at_a_time.to_string();
    let mut rows: Vec<Value> = Vec::new();
    for _ in 0..MOST_PAGES {
        let offset = rows.len().to_string();
        let mut query = query.to_vec();
        query.extend([("limit", limit.as_str()), ("offset", offset.as_str())]);
        let mut answer = ask.get(path, &query).await?;
        let some = rows_of(&mut answer)?;
        let got = some.len();
        rows.extend(some);
        let done = match answer["totalNumberOfItems"].as_u64() {
            Some(total) => u64::try_from(rows.len()).is_ok_and(|have| have >= total),
            None => got < at_a_time,
        };
        if got == 0 || done {
            return Ok(rows);
        }
    }
    // Not where: the path may carry the account's number.
    tracing::debug!(
        rows = rows.len(),
        "a list of Tidal's is longer than is read, and is cut short"
    );
    Ok(rows)
}

/// The tracks of a list whose rows are `{ item, type }`.
fn placed_tracks(rows: &[Value]) -> Vec<Track> {
    rows.iter()
        .filter_map(read::placed_track)
        .filter_map(read::track)
        .collect()
}

fn shelf(title: &str, items: Vec<Item>) -> Option<Shelf> {
    (!items.is_empty()).then(|| Shelf {
        title: title.to_owned(),
        items,
    })
}

/// The page Tidal opens with. Its mixes and videos are left out: azmusic
/// has nothing to show them as.
pub(crate) async fn home(ask: &dyn Ask) -> Result<Page> {
    let page = ask.get("/pages/home", &AS_A_BROWSER).await?;
    if !page["rows"].is_array() {
        return Err(unreadable("home page"));
    }
    let user = ask.user();
    Ok(Page {
        title: "Home".to_owned(),
        shelves: read::modules(&page["rows"])
            .into_iter()
            .filter_map(|module| read::module(module, user.as_deref()))
            .map(|(title, items)| Shelf { title, items })
            .collect(),
    })
}

pub(crate) async fn search(ask: &dyn Ask, query: &SearchQuery) -> Result<SearchResults> {
    /// What to ask for, where it is in the answer, and its heading.
    const KINDS: [(SearchFilter, &str, &str, &str); 4] = [
        (SearchFilter::Tracks, "TRACKS", "tracks", "Songs"),
        (SearchFilter::Albums, "ALBUMS", "albums", "Albums"),
        (SearchFilter::Artists, "ARTISTS", "artists", "Artists"),
        (
            SearchFilter::Playlists,
            "PLAYLISTS",
            "playlists",
            "Playlists",
        ),
    ];
    let text = query.text.trim();
    let kinds: Vec<_> = KINDS
        .iter()
        .filter(|(filter, ..)| query.filter.is_none_or(|wanted| wanted == *filter))
        .collect();
    // Nothing typed, or podcasts, which Tidal has none of.
    if text.is_empty() || kinds.is_empty() {
        return Ok(SearchResults::default());
    }
    let types: Vec<&str> = kinds.iter().map(|(_, asked, ..)| *asked).collect();
    let answer = ask
        .get(
            "/search",
            &[
                ("query", text),
                ("types", &types.join(",")),
                ("limit", if query.filter.is_none() { "20" } else { "50" }),
                ("offset", "0"),
                ("includeContributors", "true"),
                ("includeUserPlaylists", "true"),
                ("supportsUserData", "true"),
            ],
        )
        .await?;
    if !kinds
        .iter()
        .any(|(.., field, _)| answer[*field].is_object())
    {
        return Err(unreadable("search results"));
    }
    let user = ask.user();
    let shelves = kinds
        .iter()
        .filter_map(|(_, kind, field, title)| {
            let rows = answer[*field]["items"].as_array()?;
            let items = rows
                .iter()
                .filter_map(|row| read::item(kind, row, user.as_deref()))
                .collect();
            shelf(title, items)
        })
        .collect();
    // The newer interface gives a list of these, the older one of them.
    let best = match &answer["topHits"] {
        Value::Array(hits) => hits.first().unwrap_or(&Value::Null),
        _ => &answer["topHit"],
    };
    let top = match (query.filter, best["type"].as_str()) {
        (None, Some(kind)) => read::item(kind, &best["value"], user.as_deref()),
        _ => None,
    };
    Ok(SearchResults { top, shelves })
}

pub(crate) async fn track(ask: &dyn Ask, id: &TrackId) -> Result<Track> {
    let raw = number!(id, "track")?;
    let row = ask
        .get(&format!("/tracks/{raw}"), &[])
        .await
        .map_err(naming("track"))?;
    read::track(&row)
        .filter(|track| &track.id == id)
        .ok_or_else(|| unreadable("track"))
}

pub(crate) async fn album(ask: &dyn Ask, id: &AlbumId) -> Result<(Album, Vec<Track>)> {
    let path = format!("/albums/{}", number!(id, "album")?);
    let tracks_path = format!("{path}/tracks");
    let (row, rows) = tokio::join!(
        ask.get(&path, &[]),
        all(ask, &tracks_path, &[], ALBUMS_AT_A_TIME)
    );
    let album = read::album(&row.map_err(naming("album"))?)
        .filter(|album| &album.id == id)
        .ok_or_else(|| unreadable("album"))?;
    let mut tracks: Vec<Track> = rows
        .map_err(naming("album"))?
        .iter()
        .filter_map(read::track)
        .collect();
    for track in &mut tracks {
        if track.album.is_none() {
            track.album = Some(AlbumRef {
                id: Some(album.id.clone()),
                title: album.title.clone(),
            });
        }
        if track.artwork.0.is_empty() {
            track.artwork = album.artwork.clone();
        }
    }
    Ok((album, tracks))
}

/// An artist, with their best known tracks, their albums, and their
/// singles and EPs. A list Tidal does not give is left out of the page.
pub(crate) async fn artist(ask: &dyn Ask, id: &ArtistId) -> Result<(Artist, Page)> {
    let path = format!("/artists/{}", number!(id, "artist")?);
    let top_path = format!("{path}/toptracks");
    let albums_path = format!("{path}/albums");
    let (row, top, albums, short) = tokio::join!(
        ask.get(&path, &[]),
        ask.get(&top_path, &[("limit", TOP_TRACKS), ("offset", "0")]),
        all(ask, &albums_path, &[], ALBUMS_AT_A_TIME),
        all(
            ask,
            &albums_path,
            &[("filter", "EPSANDSINGLES")],
            ALBUMS_AT_A_TIME
        ),
    );
    let artist = read::artist(&row.map_err(naming("artist"))?)
        .filter(|artist| &artist.id == id)
        .ok_or_else(|| unreadable("artist"))?;
    let or_none = |rows: Result<Vec<Value>>| match rows {
        Err(error) if stops_everything(&error) => Err(error),
        Err(error) => {
            tracing::debug!(%error, "Tidal gave one of an artist's lists not at all");
            Ok(Vec::new())
        }
        rows => rows,
    };
    let top = or_none(top.and_then(|mut answer| rows_of(&mut answer)))?;
    // An album's own word for what it is comes before the list it is on.
    let (mut long, mut brief): (Vec<Album>, Vec<Album>) = Default::default();
    for (rows, asked_short) in [(or_none(albums)?, false), (or_none(short)?, true)] {
        for row in &rows {
            let Some(album) = read::album(row) else {
                continue;
            };
            if long.iter().chain(&brief).any(|had| had.id == album.id) {
                continue;
            }
            if asked_short || read::is_short(row) {
                brief.push(album);
            } else {
                long.push(album);
            }
        }
    }
    let page = Page {
        title: artist.name.clone(),
        shelves: [
            shelf(
                "Top tracks",
                top.iter()
                    .filter_map(read::track)
                    .map(Item::Track)
                    .collect(),
            ),
            shelf("Albums", long.into_iter().map(Item::Album).collect()),
            shelf(
                "Singles & EPs",
                brief.into_iter().map(Item::Album).collect(),
            ),
        ]
        .into_iter()
        .flatten()
        .collect(),
    };
    Ok((artist, page))
}

pub(crate) async fn playlist(ask: &dyn Ask, id: &PlaylistId) -> Result<(Playlist, Vec<Track>)> {
    let path = playlist_path(id)?;
    let items_path = format!("{path}/items");
    let (row, rows) = tokio::join!(
        ask.get(&path, &[]),
        all(ask, &items_path, &[], TRACKS_AT_A_TIME)
    );
    let row = row.map_err(naming("playlist"))?;
    let playlist = read::playlist(&row, ask.user().as_deref())
        .filter(|playlist| playlist.id.raw().eq_ignore_ascii_case(id.raw()))
        .ok_or_else(|| unreadable("playlist"))?;
    Ok((playlist, placed_tracks(&rows.map_err(naming("playlist"))?)))
}

pub(crate) async fn library(ask: &dyn Ask, section: LibrarySection) -> Result<Vec<Item>> {
    let (list, kind) = match section {
        // Tidal keeps one list of tracks: the ones the user liked.
        LibrarySection::Tracks | LibrarySection::Liked => ("tracks", "TRACK"),
        LibrarySection::Albums => ("albums", "ALBUM"),
        LibrarySection::Artists => ("artists", "ARTIST"),
        LibrarySection::Playlists => ("playlists", "PLAYLIST"),
        LibrarySection::History => return Err(ProviderError::Unsupported(Capability::History)),
        LibrarySection::Podcasts => return Err(ProviderError::Unsupported(Capability::Podcasts)),
        LibrarySection::Uploads => return Err(ProviderError::Unsupported(Capability::Uploads)),
    };
    let user = signed_in(ask)?;
    let mut items = Vec::new();
    if section == LibrarySection::Playlists {
        // The ones the user made come first, and are not among the
        // favourites.
        let made = all(
            ask,
            &format!("/users/{user}/playlists"),
            &[],
            PLAYLISTS_AT_A_TIME,
        )
        .await?;
        items.extend(made.iter().filter_map(|row| {
            let mut playlist = read::playlist(row, Some(&user))?;
            playlist.editable |= row["creator"]["id"].is_null();
            Some(Item::Playlist(playlist))
        }));
    }
    // Playlists are asked for as SONE asks, in no order.
    let order: &[(&str, &str)] = match section {
        LibrarySection::Playlists => &[],
        _ => &NEWEST_FIRST,
    };
    let rows = all(
        ask,
        &format!("/users/{user}/favorites/{list}"),
        order,
        FAVOURITES_AT_A_TIME,
    )
    .await?;
    for row in &rows {
        let Some(mut item) = read::item(kind, &row["item"], Some(&user)) else {
            continue;
        };
        if let Item::Track(track) = &mut item {
            track.like = LikeStatus::Liked;
        }
        let listed = |had: &Item| match (had, &item) {
            (Item::Playlist(had), Item::Playlist(new)) => had.id == new.id,
            _ => false,
        };
        if !items.iter().any(listed) {
            items.push(item);
        }
    }
    Ok(items)
}

/// A like makes the track a favourite, and taking the like back takes it
/// out again. Tidal has no dislike.
pub(crate) async fn rate(ask: &dyn Ask, track: &TrackId, status: LikeStatus) -> Result<()> {
    if status == LikeStatus::Disliked {
        return Err(ProviderError::Unsupported(Capability::Rating));
    }
    let path = format!("/users/{}/favorites/tracks", signed_in(ask)?);
    let raw = number!(track, "track")?;
    if status == LikeStatus::Liked {
        return ask
            .send(Verb::Post, &path, &[], &[("trackId", raw)], None)
            .await
            .map(drop)
            .map_err(naming("track"));
    }
    match ask
        .send(Verb::Delete, &format!("{path}/{raw}"), &[], &[], None)
        .await
    {
        // Not there to take out: as asked.
        Ok(_) | Err(ProviderError::NotFound(_)) => Ok(()),
        Err(error) => Err(error),
    }
}

/// A playlist as it is now and the tag a change to it must name. Tidal
/// refuses a change that names an older one, so this is read before
/// every change.
async fn as_it_is(ask: &dyn Ask, path: &str) -> Result<(Value, String)> {
    let (row, tag) = ask
        .get_tagged(path, &[])
        .await
        .map_err(naming("playlist"))?;
    Ok((row, tag.unwrap_or_else(|| ANY_TAG.to_owned())))
}

/// Adds tracks to the end of a playlist, one that is on it already a
/// second time.
pub(crate) async fn playlist_add(
    ask: &dyn Ask,
    playlist: &PlaylistId,
    tracks: &[TrackId],
) -> Result<()> {
    signed_in(ask)?;
    let path = playlist_path(playlist)?;
    let tracks = numbers(tracks)?;
    for some in tracks.chunks(ADDED_AT_A_TIME) {
        let (_, tag) = as_it_is(ask, &path).await?;
        ask.send(
            Verb::Post,
            &format!("{path}/items"),
            &[],
            &[
                ("trackIds", &some.join(",")),
                ("onDupes", "ADD"),
                ("onArtifactNotFound", "FAIL"),
            ],
            Some(&tag),
        )
        .await
        .map_err(naming("track"))?;
    }
    Ok(())
}

/// Takes every place the tracks have on the playlist out of it.
///
/// Tidal is told the places, counted from nought, and not the tracks. So
/// the tag is read before the list is: had the list changed since, Tidal
/// refuses the request, where it would otherwise take out whatever moved
/// into those places.
pub(crate) async fn playlist_remove(
    ask: &dyn Ask,
    playlist: &PlaylistId,
    tracks: &[TrackId],
) -> Result<()> {
    signed_in(ask)?;
    let path = playlist_path(playlist)?;
    let tracks = numbers(tracks)?;
    if tracks.is_empty() {
        return Ok(());
    }
    let items_path = format!("{path}/items");
    let mut rounds = None;
    loop {
        let (_, tag) = as_it_is(ask, &path).await?;
        let rows = all(ask, &items_path, &[], TRACKS_AT_A_TIME)
            .await
            .map_err(naming("playlist"))?;
        let places: Vec<String> = rows
            .iter()
            .enumerate()
            .filter(|(_, entry)| {
                read::placed_track(entry)
                    .and_then(|row| read::number(&row["id"]))
                    .is_some_and(|id| tracks.contains(&id.as_str()))
            })
            .map(|(place, _)| place.to_string())
            .collect();
        if places.is_empty() {
            return Ok(());
        }
        // As many rounds as the first look says, so that a request that
        // changes nothing is not made for ever.
        let left = rounds.get_or_insert(places.len().div_ceil(REMOVED_AT_A_TIME));
        let some = &places[..places.len().min(REMOVED_AT_A_TIME)];
        ask.send(
            Verb::Delete,
            &format!("{items_path}/{}", some.join(",")),
            &[],
            &[],
            Some(&tag),
        )
        .await
        .map_err(naming("playlist"))?;
        *left -= 1;
        if *left == 0 {
            return Ok(());
        }
    }
}

/// Makes a playlist. Who may see it cannot be said in this request, so
/// Tidal's own choice stands.
pub(crate) async fn playlist_create(ask: &dyn Ask, new: &NewPlaylist) -> Result<Playlist> {
    let user = signed_in(ask)?;
    let title = titled(&new.title)?;
    numbers(&new.tracks)?;
    if new.privacy != PlaylistPrivacy::Private {
        tracing::debug!("a playlist is made as Tidal makes them, whoever was to see it");
    }
    let row = ask
        .send(
            Verb::Post,
            &format!("/users/{user}/playlists"),
            &[],
            &[("title", title), ("description", new.description.trim())],
            None,
        )
        .await?;
    let mut playlist =
        read::playlist(&row, Some(&user)).ok_or_else(|| unreadable("new playlist"))?;
    playlist.editable = true;
    if !new.tracks.is_empty() {
        playlist_add(ask, &playlist.id, &new.tracks)
            .await
            .map_err(|error| {
                if stops_everything(&error) {
                    return error;
                }
                ProviderError::Other(format!(
                    "the playlist was made, but its tracks were not added: {error}"
                ))
            })?;
        playlist.track_count = u32::try_from(new.tracks.len()).ok();
    }
    Ok(playlist)
}

pub(crate) async fn playlist_edit(
    ask: &dyn Ask,
    playlist: &PlaylistId,
    title: Option<&str>,
    description: Option<&str>,
) -> Result<()> {
    signed_in(ask)?;
    let path = playlist_path(playlist)?;
    let title = title.map(titled).transpose()?;
    if title.is_none() && description.is_none() {
        return Ok(());
    }
    let (row, tag) = as_it_is(ask, &path).await?;
    // Both are sent, the one that stays as it was: what Tidal makes of
    // one left out is not known.
    let title = match title {
        Some(title) => title,
        None => row["title"]
            .as_str()
            .ok_or_else(|| unreadable("playlist"))?,
    };
    let description = description
        .map(str::trim)
        .or_else(|| row["description"].as_str())
        .unwrap_or_default();
    ask.send(
        Verb::Post,
        &path,
        &[],
        &[("title", title), ("description", description)],
        Some(&tag),
    )
    .await
    .map(drop)
    .map_err(naming("playlist"))
}

pub(crate) async fn playlist_delete(ask: &dyn Ask, playlist: &PlaylistId) -> Result<()> {
    signed_in(ask)?;
    let path = playlist_path(playlist)?;
    let (_, tag) = as_it_is(ask, &path).await?;
    ask.send(Verb::Delete, &path, &[], &[], Some(&tag))
        .await
        .map(drop)
        .map_err(naming("playlist"))
}

pub(crate) async fn lyrics(ask: &dyn Ask, track: &TrackId) -> Result<Option<Lyrics>> {
    let raw = number!(track, "track")?;
    let answer = match ask.get(&format!("/tracks/{raw}/lyrics"), &[]).await {
        Ok(answer) => answer,
        // How Tidal says that it has none.
        Err(ProviderError::NotFound(_)) => return Ok(None),
        Err(error) => return Err(error),
    };
    let text = |field: &str| {
        answer[field]
            .as_str()
            .filter(|text| !text.trim().is_empty())
    };
    let body = match text("subtitles").map(read::timed) {
        Some(lines) if !lines.is_empty() => LyricsBody::Synced(lines),
        _ => match text("lyrics") {
            Some(plain) => LyricsBody::Plain(plain.to_owned()),
            None => return Ok(None),
        },
    };
    Ok(Some(Lyrics {
        body,
        // Whom Tidal has them from, when it says.
        source: match text("lyricsProvider") {
            Some(name) if name.len() <= 40 => format!("Tidal ({})", name.trim()),
            _ => "Tidal".to_owned(),
        },
    }))
}

/// The mix Tidal makes from a track, which is what its applications play
/// on with. Not every track has one.
pub(crate) async fn radio(ask: &dyn Ask, seed: &TrackId) -> Result<Vec<Track>> {
    let raw = number!(seed, "track")?;
    let row = ask
        .get(&format!("/tracks/{raw}"), &[])
        .await
        .map_err(naming("track"))?;
    let Some(mix) = row["mixes"]["TRACK_MIX"]
        .as_str()
        .filter(|mix| read::is_mix(mix))
    else {
        return Ok(Vec::new());
    };
    let mut query = vec![("mixId", mix)];
    query.extend(AS_A_BROWSER);
    let mut tracks: Vec<Track> = match ask.get("/pages/mix", &query).await {
        Ok(page) => read::modules(&page)
            .into_iter()
            .filter(|module| module["type"] == "TRACK_LIST")
            .flat_map(|module| {
                module["pagedList"]["items"]
                    .as_array()
                    .into_iter()
                    .flatten()
            })
            .filter_map(read::track)
            .collect(),
        Err(error) if stops_everything(&error) => return Err(error),
        Err(_) => Vec::new(),
    };
    if tracks.is_empty() {
        // The older way to the same list.
        let answer = ask
            .get(&format!("/mixes/{mix}/items"), &[])
            .await
            .map_err(naming("radio for this track"))?;
        let rows = answer["items"]
            .as_array()
            .ok_or_else(|| unreadable("list"))?;
        tracks = placed_tracks(rows);
    }
    tracks.retain(|track| &track.id != seed);
    Ok(tracks)
}
