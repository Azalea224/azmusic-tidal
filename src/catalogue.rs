// SPDX-FileCopyrightText: 2026 Azalea224 and azmusic contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Tidal's catalogue and what is the user's in it, through the interface
//! Tidal's own applications use.
//!
//! The seam: `lib.rs` calls what is `pub(crate)` here, each function
//! named after the provider method it answers, and nothing else. Every
//! id is Tidal's own, under the provider id `tidal`.

use azmusic_model::{
    Album, AlbumId, Artist, ArtistId, Item, LikeStatus, Lyrics, Page, Playlist, PlaylistId,
    SearchQuery, SearchResults, Track, TrackId,
};
use azmusic_provider::{Capability, LibrarySection, NewPlaylist, ProviderError, Result};

use crate::ask::Ask;

/// What of the provider interface this file answers, for
/// `Provider::capabilities`. A method that is not among these answers
/// [`ProviderError::Unsupported`].
pub(crate) fn capabilities() -> Vec<Capability> {
    Vec::new()
}

/// A track's page at Tidal, with `{id}` where its number goes.
pub(crate) const TRACK_URL: &str = "https://tidal.com/browse/track/{id}";

/// A picture's address from the id Tidal gives for it, `side` pixels
/// square. `None` for anything that is no such id.
pub(crate) fn picture(_id: &str, _side: u32) -> Option<String> {
    None
}

fn not_built() -> ProviderError {
    ProviderError::Other("not built yet".into())
}

pub(crate) async fn home(_ask: &dyn Ask) -> Result<Page> {
    Err(not_built())
}

pub(crate) async fn search(_ask: &dyn Ask, _query: &SearchQuery) -> Result<SearchResults> {
    Err(not_built())
}

pub(crate) async fn track(_ask: &dyn Ask, _id: &TrackId) -> Result<Track> {
    Err(not_built())
}

pub(crate) async fn album(_ask: &dyn Ask, _id: &AlbumId) -> Result<(Album, Vec<Track>)> {
    Err(not_built())
}

pub(crate) async fn artist(_ask: &dyn Ask, _id: &ArtistId) -> Result<(Artist, Page)> {
    Err(not_built())
}

pub(crate) async fn playlist(_ask: &dyn Ask, _id: &PlaylistId) -> Result<(Playlist, Vec<Track>)> {
    Err(not_built())
}

pub(crate) async fn library(_ask: &dyn Ask, _section: LibrarySection) -> Result<Vec<Item>> {
    Err(not_built())
}

pub(crate) async fn rate(_ask: &dyn Ask, _track: &TrackId, _status: LikeStatus) -> Result<()> {
    Err(not_built())
}

pub(crate) async fn playlist_add(
    _ask: &dyn Ask,
    _playlist: &PlaylistId,
    _tracks: &[TrackId],
) -> Result<()> {
    Err(not_built())
}

pub(crate) async fn playlist_remove(
    _ask: &dyn Ask,
    _playlist: &PlaylistId,
    _tracks: &[TrackId],
) -> Result<()> {
    Err(not_built())
}

pub(crate) async fn playlist_create(_ask: &dyn Ask, _new: &NewPlaylist) -> Result<Playlist> {
    Err(not_built())
}

pub(crate) async fn playlist_edit(
    _ask: &dyn Ask,
    _playlist: &PlaylistId,
    _title: Option<&str>,
    _description: Option<&str>,
) -> Result<()> {
    Err(not_built())
}

pub(crate) async fn playlist_delete(_ask: &dyn Ask, _playlist: &PlaylistId) -> Result<()> {
    Err(not_built())
}

pub(crate) async fn lyrics(_ask: &dyn Ask, _track: &TrackId) -> Result<Option<Lyrics>> {
    Err(not_built())
}

pub(crate) async fn radio(_ask: &dyn Ask, _seed: &TrackId) -> Result<Vec<Track>> {
    Err(not_built())
}
