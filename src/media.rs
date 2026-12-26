// SPDX-FileCopyrightText: 2026 Azalea224 and azmusic contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What Tidal answers when asked how to fetch a song, and fetching it.
//!
//! The seam: `lib.rs` calls what is `pub(crate)` here and nothing else.

use std::path::PathBuf;
use std::time::Duration;

use azmusic_provider::{ProviderError, Result, SaveTarget, StreamDescriptor};

/// What the audio is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Codec {
    Flac,
    Aac,
    Other,
}

/// How a song is handed out.
#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Media {
    /// As one file at one address.
    Whole { url: String, codec: Codec },
    /// As a beginning and numbered parts (fragmented MP4).
    Pieces {
        init: String,
        parts: Vec<(String, Duration)>,
        codec: Codec,
    },
}

impl std::fmt::Debug for Media {
    /// The kind and the codec, and no address: they carry tokens.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Whole { codec, .. } => write!(f, "Media::Whole({codec:?})"),
            Self::Pieces { parts, codec, .. } => {
                write!(f, "Media::Pieces({codec:?}, {} parts)", parts.len())
            }
        }
    }
}

/// How much a save may take.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Limits {
    /// For the whole song.
    pub(crate) time: Duration,
    /// In bytes, all pieces together.
    pub(crate) size: u64,
}

impl Media {
    pub(crate) fn codec(&self) -> Codec {
        match self {
            Self::Whole { codec, .. } | Self::Pieces { codec, .. } => *codec,
        }
    }

    /// The stream for azmusic's engine to play. `length` is the track's,
    /// where it is known.
    pub(crate) fn stream(&self, _length: Option<Duration>) -> StreamDescriptor {
        match self {
            Self::Whole { url, .. } => StreamDescriptor::from_url(url.clone()),
            Self::Pieces { init, .. } => StreamDescriptor::from_url(init.clone()),
        }
    }
}

/// Reads the manifest of a playback answer: `mime` is its
/// `manifestMimeType` and `manifest` what its `manifest` holds, the
/// base64 already undone. A song that is copy-protected is refused with
/// [`ProviderError::Unplayable`]: nothing here gets around that.
pub(crate) fn read_manifest(_mime: &str, _manifest: &[u8]) -> Result<Media> {
    Err(ProviderError::Other("not built yet".into()))
}

/// Fetches the song into the target and answers where the audio is:
/// `target.audio(<extension>)`. A song in pieces that is FLAC is written
/// as a FLAC file.
pub(crate) async fn save(
    _http: &reqwest::Client,
    _media: &Media,
    _target: &SaveTarget,
    _limits: Limits,
) -> Result<PathBuf> {
    Err(ProviderError::Other("not built yet".into()))
}
