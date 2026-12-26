// SPDX-FileCopyrightText: 2026 Azalea224 and azmusic contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What Tidal answers when asked how to fetch a song, and fetching it.
//!
//! The seam: `lib.rs` calls what is `pub(crate)` here and nothing else.

mod flac;
mod manifest;
mod mp4;
mod save;
#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::time::Duration;

use azmusic_provider::{
    ProviderError, Result, SaveTarget, StreamDescriptor, StreamPiece, StreamPieces,
};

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

impl Codec {
    /// By the name a manifest gives it (RFC 6381, more or less).
    fn named(name: &str) -> Self {
        let name = name.trim().to_ascii_lowercase();
        // MP3 inside MP4 goes by an `mp4a` name as well.
        let mp3 = matches!(name.as_str(), "mp4a.40.34" | "mp4a.69" | "mp4a.6b");
        if name == "flac" {
            Self::Flac
        } else if name == "aac" || (name.starts_with("mp4a") && !mp3) {
            Self::Aac
        } else {
            Self::Other
        }
    }

    /// The name azmusic knows it by.
    fn name(self) -> Option<String> {
        match self {
            Self::Flac => Some("flac".to_owned()),
            Self::Aac => Some("aac".to_owned()),
            Self::Other => None,
        }
    }
}

impl Media {
    pub(crate) fn codec(&self) -> Codec {
        match self {
            Self::Whole { codec, .. } | Self::Pieces { codec, .. } => *codec,
        }
    }

    /// The stream for azmusic's engine to play. `length` is the track's,
    /// where it is known.
    pub(crate) fn stream(&self, length: Option<Duration>) -> StreamDescriptor {
        let mut stream = match self {
            Self::Whole { url, .. } => {
                let mut stream = StreamDescriptor::from_url(url.clone());
                stream.duration = length;
                stream
            }
            Self::Pieces { init, parts, .. } => {
                let mut stream = StreamDescriptor::from_url(init.clone());
                stream.duration = parts
                    .iter()
                    .try_fold(Duration::ZERO, |sum, (_, part)| sum.checked_add(*part))
                    .filter(|sum| !sum.is_zero())
                    .or(length);
                stream.pieces = Some(StreamPieces {
                    init: init.clone(),
                    parts: parts
                        .iter()
                        .map(|(url, duration)| StreamPiece {
                            url: url.clone(),
                            duration: *duration,
                        })
                        .collect(),
                });
                stream
            }
        };
        stream.codec = self.codec().name();
        stream
    }
}

/// Reads the manifest of a playback answer: `mime` is its
/// `manifestMimeType` and `manifest` what its `manifest` holds, the
/// base64 already undone. A song that is copy-protected is refused with
/// [`ProviderError::Unplayable`]: nothing here gets around that.
pub(crate) fn read_manifest(mime: &str, manifest: &[u8]) -> Result<Media> {
    manifest::read(mime, manifest)
}

/// Fetches the song into the target and answers where the audio is:
/// `target.audio(<extension>)`. A song in pieces that is FLAC is written
/// as a FLAC file.
pub(crate) async fn save(
    http: &reqwest::Client,
    media: &Media,
    target: &SaveTarget,
    limits: Limits,
) -> Result<PathBuf> {
    save::save(http, media, target, limits).await
}

/// What a copy-protected song is answered with, wherever that shows.
fn protected() -> ProviderError {
    ProviderError::Unplayable(
        "Tidal hands this song out copy-protected, and this program does not get around that"
            .to_owned(),
    )
}
