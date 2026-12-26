// SPDX-FileCopyrightText: 2026 Azalea224 and azmusic contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Reading Tidal's answers into azmusic's types.
//!
//! Nearly every field may be missing or null. A row that cannot be read
//! is passed over and does not spoil the list it is in. What a row says
//! is only ever shown, but for ids and picture ids, whose shape is
//! checked before they become part of an address.
//!
//! The model has no word for a track Tidal does not stream here
//! (`allowStreaming`, `streamReady`): it is listed as any other, and says
//! so when it is played.

use std::str::FromStr;
use std::time::Duration;

use azmusic_model::{
    Album, AlbumRef, Artist, ArtistRef, Artwork, Item, LikeStatus, LyricLine, Playlist, Thumbnail,
    Track,
};
use serde_json::Value;

/// The sizes album covers are kept in, in pixels.
const COVERS: &[u32] = &[160, 320, 640, 1280];
/// The sizes every artist's picture is kept in. Larger ones exist for
/// some, and asking for one that does not is refused.
const PORTRAITS: &[u32] = &[160, 320];
/// The sizes a playlist's cover is kept in.
const PLAYLIST_COVERS: &[u32] = &[160, 320, 640];

/// Whether `raw` is what Tidal numbers its tracks, albums, artists and
/// users with.
pub(super) fn is_number(raw: &str) -> bool {
    (1..=20).contains(&raw.len()) && raw.bytes().all(|b| b.is_ascii_digit())
}

/// Whether `raw` is written as a UUID is, which is how Tidal names its
/// playlists and its pictures.
pub(super) fn is_uuid(raw: &str) -> bool {
    raw.len() == 36
        && raw.bytes().enumerate().all(|(at, b)| match at {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

/// Whether `raw` could be a mix's id: letters and digits.
pub(super) fn is_mix(raw: &str) -> bool {
    (1..=64).contains(&raw.len()) && raw.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// An id of azmusic's from one of Tidal's that has been checked.
fn own<T: FromStr>(raw: &str) -> Option<T> {
    format!("{}:{raw}", crate::PROVIDER_ID).parse().ok()
}

/// A number, as text. Zero stands for nobody and nothing.
pub(super) fn number(value: &Value) -> Option<String> {
    match value {
        Value::Number(number) => number.as_u64().map(|number| number.to_string()),
        Value::String(text) => is_number(text).then(|| text.clone()),
        _ => None,
    }
    .filter(|number| number.bytes().any(|b| b != b'0'))
}

/// Words, unless there are none.
fn words(value: &Value) -> Option<&str> {
    value
        .as_str()
        .map(str::trim)
        .filter(|words| !words.is_empty())
}

/// A title, with the version Tidal keeps apart from it ("Live") behind
/// it unless the title says it already.
fn title(row: &Value) -> Option<String> {
    let title = words(&row["title"])?;
    Some(match words(&row["version"]) {
        Some(version) if !title.to_lowercase().contains(&version.to_lowercase()) => {
            format!("{title} ({version})")
        }
        _ => title.to_owned(),
    })
}

/// A picture in the sizes it is kept in.
fn artwork(id: &Value, sizes: &[u32]) -> Option<Artwork> {
    let id = id.as_str()?;
    sizes
        .iter()
        .map(|side| {
            Some(Thumbnail {
                url: super::picture(id, *side)?,
                width: Some(*side),
                height: Some(*side),
            })
        })
        .collect::<Option<Vec<_>>>()
        .map(Artwork)
}

/// Whom a track or an album credits: all of them where the row lists
/// them, else the one it names.
fn credits(row: &Value) -> Vec<ArtistRef> {
    let credit = |artist: &Value| {
        Some(ArtistRef {
            id: number(&artist["id"]).as_deref().and_then(own),
            name: words(&artist["name"])?.to_owned(),
        })
    };
    let all: Vec<ArtistRef> = row["artists"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(credit)
        .collect();
    if all.is_empty() {
        credit(&row["artist"]).into_iter().collect()
    } else {
        all
    }
}

pub(super) fn track(row: &Value) -> Option<Track> {
    let album = &row["album"];
    Some(Track {
        id: own(&number(&row["id"])?)?,
        title: title(row)?,
        artists: credits(row),
        album: words(&album["title"]).map(|title| AlbumRef {
            id: number(&album["id"]).as_deref().and_then(own),
            title: title.to_owned(),
        }),
        duration: row["duration"]
            .as_u64()
            .filter(|seconds| *seconds > 0)
            .map(Duration::from_secs),
        artwork: artwork(&album["cover"], COVERS).unwrap_or_default(),
        explicit: row["explicit"].as_bool().unwrap_or(false),
        // Tidal says this of no track: only the list of the liked ones
        // tells.
        like: LikeStatus::Indifferent,
    })
}

pub(super) fn album(row: &Value) -> Option<Album> {
    Some(Album {
        id: own(&number(&row["id"])?)?,
        title: title(row)?,
        artists: credits(row),
        // `2021-03-05`.
        year: row["releaseDate"]
            .as_str()
            .and_then(|date| date.get(..4))
            .and_then(|year| year.parse().ok())
            .filter(|year| *year > 0),
        artwork: artwork(&row["cover"], COVERS).unwrap_or_default(),
    })
}

/// Whether an album is a single or an EP by its own account.
pub(super) fn is_short(row: &Value) -> bool {
    matches!(row["type"].as_str(), Some("EP" | "SINGLE"))
}

pub(super) fn artist(row: &Value) -> Option<Artist> {
    Some(Artist {
        id: own(&number(&row["id"])?)?,
        name: words(&row["name"])?.to_owned(),
        artwork: artwork(&row["picture"], PORTRAITS)
            .or_else(|| artwork(&row["artworkId"], PORTRAITS))
            // An album's cover, for an artist with no picture.
            .or_else(|| artwork(&row["selectedAlbumCoverFallback"], COVERS))
            .unwrap_or_default(),
    })
}

/// A playlist. It is the user's to change when they made it, which is
/// what `user`, Tidal's number for them, is for.
pub(super) fn playlist(row: &Value, user: Option<&str>) -> Option<Playlist> {
    let raw = row["uuid"].as_str().filter(|raw| is_uuid(raw))?;
    let creator = &row["creator"];
    let made_by_tidal =
        creator["id"].as_u64() == Some(0) || row["type"].as_str() == Some("EDITORIAL");
    let made_by_user = user.is_some() && number(&creator["id"]).as_deref() == user;
    Some(Playlist {
        id: own(raw)?,
        title: words(&row["title"])?.to_owned(),
        owner: words(&creator["name"])
            .or(made_by_tidal.then_some("TIDAL"))
            .map(str::to_owned),
        track_count: row["numberOfTracks"]
            .as_u64()
            .and_then(|count| u32::try_from(count).ok()),
        artwork: artwork(&row["squareImage"], PLAYLIST_COVERS)
            .or_else(|| artwork(&row["image"], PLAYLIST_COVERS))
            .unwrap_or_default(),
        editable: made_by_user && matches!(row["type"].as_str(), None | Some("USER")),
    })
}

/// A row of a kind Tidal names: `TRACK`, `TRACKS`, `track`. A video, a
/// mix and whatever else there is have no place in azmusic.
pub(super) fn item(kind: &str, row: &Value, user: Option<&str>) -> Option<Item> {
    match kind.to_ascii_uppercase().trim_end_matches('S') {
        "TRACK" => track(row).map(Item::Track),
        "ALBUM" => album(row).map(Item::Album),
        "ARTIST" => artist(row).map(Item::Artist),
        "PLAYLIST" => playlist(row, user).map(Item::Playlist),
        _ => None,
    }
}

/// What a playlist's or a mix's list holds in one place: the track, or
/// nothing for a video.
pub(super) fn placed_track(entry: &Value) -> Option<&Value> {
    let is_track = entry["type"]
        .as_str()
        .is_none_or(|kind| kind.eq_ignore_ascii_case("track"));
    (is_track && entry["item"].is_object()).then(|| &entry["item"])
}

/// The heading and rows of one of the lists a page of Tidal's is made
/// of. `None` for one that has no heading or holds nothing azmusic
/// shows.
pub(super) fn module(module: &Value, user: Option<&str>) -> Option<(String, Vec<Item>)> {
    let title = words(&module["title"])?.to_owned();
    // `ALBUM_LIST` says what its rows are; in a mixed list each does.
    let all = module["type"]
        .as_str()
        .and_then(|kind| kind.strip_suffix("_LIST"));
    let rows = module["pagedList"]["items"]
        .as_array()
        .or_else(|| module["highlights"].as_array())?;
    let items: Vec<Item> = rows
        .iter()
        .filter_map(|row| {
            // A highlight has its row one level further in.
            let row = match &row["item"] {
                inner if inner["item"].is_object() => inner,
                _ => row,
            };
            match (row["type"].as_str(), &row["item"]) {
                (Some(kind), inner @ Value::Object(_)) => item(kind, inner, user),
                _ => item(all?, row, user),
            }
        })
        .collect();
    (!items.is_empty()).then_some((title, items))
}

/// The lists in a page, top to bottom: every object with rows in it,
/// wherever it sits.
pub(super) fn modules(page: &Value) -> Vec<&Value> {
    /// Deeper than any page is.
    const DEEPEST: usize = 12;
    fn walk<'a>(value: &'a Value, depth: usize, found: &mut Vec<&'a Value>) {
        if depth > DEEPEST {
            return;
        }
        match value {
            Value::Array(many) => many.iter().for_each(|one| walk(one, depth + 1, found)),
            Value::Object(_)
                if value["pagedList"]["items"].is_array() || value["highlights"].is_array() =>
            {
                found.push(value);
            }
            Value::Object(fields) => fields.values().for_each(|one| walk(one, depth + 1, found)),
            _ => {}
        }
    }
    let mut found = Vec::new();
    walk(page, 0, &mut found);
    found
}

/// Timed lyrics: lines that begin with one or more `[01:02.34]`. A line
/// without a time is passed over, one with a time and no words is a gap.
pub(super) fn timed(text: &str) -> Vec<LyricLine> {
    let mut lines = Vec::new();
    for line in text.lines() {
        let mut rest = line.trim();
        let mut starts = Vec::new();
        while let Some((stamp, after)) = rest
            .strip_prefix('[')
            .and_then(|inside| inside.split_once(']'))
        {
            let Some(start) = moment(stamp) else { break };
            starts.push(start);
            rest = after.trim_start();
        }
        lines.extend(starts.into_iter().map(|start| LyricLine {
            start,
            text: rest.to_owned(),
        }));
    }
    lines.sort_by_key(|line| line.start);
    lines
}

/// `01:02.34`: minutes, seconds and a fraction of any length up to
/// milliseconds.
fn moment(stamp: &str) -> Option<Duration> {
    let digits = |text: &str, most: usize| {
        ((1..=most).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit()))
            .then(|| text.parse::<u64>().ok())
            .flatten()
    };
    let (minutes, rest) = stamp.split_once(':')?;
    let (seconds, fraction) = rest.split_once(['.', ':']).unwrap_or((rest, "0"));
    let scale = match fraction.len() {
        1 => 100,
        2 => 10,
        _ => 1,
    };
    let millis = digits(fraction, 3)? * scale;
    Some(Duration::from_millis(
        (digits(minutes, 4)? * 60 + digits(seconds, 2)?) * 1000 + millis,
    ))
}
