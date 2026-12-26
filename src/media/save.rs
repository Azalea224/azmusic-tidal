// SPDX-FileCopyrightText: 2026 Azalea224 and azmusic contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Fetching a song and writing it down.
//!
//! What arrives is put together in a folder at the target's scratch place
//! and moved to where it belongs once all of it is there. [`Workplace`]
//! removes that folder however the save ends, its future being dropped
//! included. So that nothing appears after that, names are only ever
//! made, moved and removed on the task itself; what is left to another
//! thread is writing to a file that is open already.

use std::fs::{self, File};
use std::io::{self, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use azmusic_provider::{ProviderError, Result, SaveTarget};
use reqwest::{Client, Response, StatusCode};
use tokio::task::spawn_blocking;
use tokio::time::timeout;

use super::flac::{self, Head};
use super::mp4::{self, odd};
use super::{Codec, Limits, Media};
use crate::http::unreachable;

/// How much of a song in one file is gathered before it is written.
const WRITE_AT: usize = 256 * 1024;
/// The most one part may take up, since a part is held whole. One of
/// four seconds is some four megabytes at the very most.
const MOST_PART: u64 = 64 * 1024 * 1024;
/// How long nothing at all may arrive.
const STALL: Duration = Duration::from_secs(30);

pub(super) async fn save(
    http: &Client,
    media: &Media,
    target: &SaveTarget,
    limits: Limits,
) -> Result<PathBuf> {
    let fetch = Fetch {
        http,
        // Longer than the whole save may take, so that it is that limit
        // which ends it.
        time: limits.time.saturating_mul(2),
        left: limits.size,
    };
    timeout(limits.time, put_together(fetch, media, target))
        .await
        .unwrap_or_else(|_| {
            Err(ProviderError::Network(
                "fetching the song took too long".to_owned(),
            ))
        })
}

async fn put_together(mut fetch: Fetch<'_>, media: &Media, target: &SaveTarget) -> Result<PathBuf> {
    let place = Workplace::new(target)?;
    let file = place.file()?;
    let extension = match media {
        Media::Whole { url, .. } => whole(&mut fetch, url, file).await?,
        Media::Pieces { init, parts, codec } => {
            let parts = parts.iter().map(|(url, _)| url.as_str());
            pieces(&mut fetch, init, parts, *codec, file).await?
        }
    };
    let audio = target
        .audio(extension)
        .ok_or_else(|| ProviderError::Other("There is nowhere to save the song.".to_owned()))?;
    place.finish(&audio)?;
    Ok(audio)
}

/// Fetches a song that is one file, and answers the ending it is to have:
/// that of what it turns out to be.
async fn whole(fetch: &mut Fetch<'_>, url: &str, mut file: File) -> Result<&'static str> {
    let mut response = fetch.open(url).await?;
    let mut waiting = Vec::new();
    let mut more = true;
    while more && waiting.len() < 8 {
        more = fetch.read_into(&mut response, &mut waiting).await?;
    }
    let extension = if waiting.starts_with(b"fLaC") {
        "flac"
    } else if waiting.get(4..8) == Some(b"ftyp") {
        "m4a"
    } else {
        return Err(odd("what came is not a song"));
    };
    while more {
        more = fetch.read_into(&mut response, &mut waiting).await?;
        if waiting.len() >= WRITE_AT {
            let bytes = std::mem::take(&mut waiting);
            file = on_disk(file, move |file| file.write_all(&bytes)).await?;
        }
    }
    on_disk(file, move |file| {
        file.write_all(&waiting)?;
        file.sync_all()
    })
    .await?;
    Ok(extension)
}

/// Fetches a song that is in parts, one after another, and answers the
/// ending its file is to have. FLAC is taken out of the MP4 it comes in;
/// anything else stays in it, which is a file that plays as it is.
async fn pieces(
    fetch: &mut Fetch<'_>,
    init: &str,
    parts: impl Iterator<Item = &str>,
    codec: Codec,
    mut file: File,
) -> Result<&'static str> {
    let init = fetch.all(init).await?;
    let beginning = mp4::beginning(&init)?;
    let head = match (codec, beginning.flac) {
        (Codec::Flac, Some(metadata)) => Some(Head::new(metadata)?),
        (Codec::Flac, None) => return Err(odd("it is not the FLAC it was said to be")),
        _ => None,
    };
    let first = head.as_ref().map_or(&init, |head| &head.bytes).clone();
    file = on_disk(file, move |file| file.write_all(&first)).await?;

    let mut count = 0;
    for part in parts {
        let part = fetch.all(part).await?;
        let samples = mp4::samples(&part, &beginning)?;
        if head.is_some() {
            for sample in &samples {
                count += flac::samples_in(&part[sample.clone()])?;
            }
        }
        let frames_only = head.is_some();
        file = on_disk(file, move |file| {
            if !frames_only {
                return file.write_all(&part);
            }
            samples
                .into_iter()
                .try_for_each(|sample| file.write_all(&part[sample]))
        })
        .await?;
    }

    let mend = match &head {
        Some(head) => head.settle(count)?,
        None => None,
    };
    on_disk(file, move |file| {
        if let Some((at, bytes)) = mend {
            file.seek(SeekFrom::Start(at))?;
            file.write_all(&bytes)?;
        }
        file.sync_all()
    })
    .await?;
    Ok(if head.is_some() { "flac" } else { "m4a" })
}

/// Asks for one thing after another, and keeps count.
struct Fetch<'a> {
    http: &'a Client,
    /// For any one request, in place of the client's own limit, which is
    /// meant for short answers.
    time: Duration,
    /// How many bytes may still come.
    left: u64,
}

impl Fetch<'_> {
    async fn open(&self, url: &str) -> Result<Response> {
        let asked = self.http.get(url).timeout(self.time).send();
        let response = in_time(asked).await?;
        match response.status() {
            StatusCode::OK => {}
            StatusCode::TOO_MANY_REQUESTS => return Err(ProviderError::RateLimited),
            StatusCode::FORBIDDEN | StatusCode::NOT_FOUND => {
                return Err(ProviderError::Unplayable(
                    "Tidal does not hand the song out at the address it gave".to_owned(),
                ));
            }
            status if status.is_server_error() => {
                return Err(ProviderError::Network(
                    "Tidal had trouble handing out the song".to_owned(),
                ));
            }
            _ => return Err(odd("Tidal's answer was not a song")),
        }
        if response.content_length().is_some_and(|n| n > self.left) {
            return Err(too_much());
        }
        Ok(response)
    }

    /// Adds what comes next to `bytes`. `false` once all of it is there.
    async fn read_into(&mut self, response: &mut Response, bytes: &mut Vec<u8>) -> Result<bool> {
        let Some(chunk) = in_time(response.chunk()).await? else {
            return Ok(false);
        };
        self.left = self
            .left
            .checked_sub(chunk.len() as u64)
            .ok_or_else(too_much)?;
        bytes.extend_from_slice(&chunk);
        Ok(true)
    }

    /// The whole of a part.
    async fn all(&mut self, url: &str) -> Result<Vec<u8>> {
        let mut response = self.open(url).await?;
        let mut bytes = Vec::new();
        while self.read_into(&mut response, &mut bytes).await? {
            if bytes.len() as u64 > MOST_PART {
                return Err(too_much());
            }
        }
        Ok(bytes)
    }
}

fn too_much() -> ProviderError {
    ProviderError::Other("The song is too large to save.".to_owned())
}

/// Waits for the service for as long as it may say nothing. The library's
/// own error names the address and goes no further.
async fn in_time<T>(asked: impl Future<Output = reqwest::Result<T>>) -> Result<T> {
    match timeout(STALL, asked).await {
        Ok(answer) => answer.map_err(|error| unreachable(&error)),
        Err(_) => Err(ProviderError::Network(
            "Tidal stopped sending the song".to_owned(),
        )),
    }
}

/// Where a song is put together, gone when this is dropped.
struct Workplace(PathBuf);

impl Drop for Workplace {
    fn drop(&mut self) {
        // There is nobody left to tell, and the next save tries again.
        let _ = clear(&self.0);
    }
}

impl Workplace {
    /// Makes it, in place of whatever a run that was cut short left there.
    fn new(target: &SaveTarget) -> Result<Self> {
        let folder = target.scratch();
        clear(&folder)
            .and_then(|()| fs::create_dir(&folder))
            .map_err(|error| not_written(&error))?;
        Ok(Self(folder))
    }

    fn audio(&self) -> PathBuf {
        self.0.join("audio")
    }

    fn file(&self) -> Result<File> {
        File::options()
            .write(true)
            .create_new(true)
            .open(self.audio())
            .map_err(|error| not_written(&error))
    }

    fn finish(self, audio: &Path) -> Result<()> {
        fs::rename(self.audio(), audio).map_err(|error| not_written(&error))
    }
}

/// Removes whatever is at `path`, which may be nothing.
fn clear(path: &Path) -> io::Result<()> {
    let removed = match fs::symlink_metadata(path) {
        Ok(about) if about.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(error) => Err(error),
    };
    match removed {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

/// Does something to a file on a thread that may wait for the disk, and
/// gives the file back.
async fn on_disk(
    mut file: File,
    what: impl FnOnce(&mut File) -> io::Result<()> + Send + 'static,
) -> Result<File> {
    spawn_blocking(move || what(&mut file).map(|()| file))
        .await
        .unwrap_or_else(|_| Err(io::Error::other("the writing was cut short")))
        .map_err(|error| not_written(&error))
}

/// The system's words, which hold no path.
fn not_written(error: &io::Error) -> ProviderError {
    ProviderError::Other(format!("The song could not be written: {error}."))
}
