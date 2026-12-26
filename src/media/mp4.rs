// SPDX-FileCopyrightText: 2026 Azalea224 and azmusic contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! As much of MP4 as it takes to find the audio in a song that comes in
//! parts (ISO 14496-12): what the beginning says the sound is, and where
//! in each part the samples are.
//!
//! What is not laid out as expected is an error. A wrong guess here would
//! be a song that is noise or stops half way.

use std::ops::Range;

use azmusic_provider::{ProviderError, Result};

use super::protected;

/// The most boxes side by side. A part has a handful.
const MOST_BOXES: usize = 1024;

pub(super) fn odd(what: &'static str) -> ProviderError {
    ProviderError::Incompatible(format!("the song could not be put together: {what}"))
}

/// Reads fields one after another.
struct Fields<'a>(&'a [u8]);

impl<'a> Fields<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8]> {
        let (taken, rest) = self
            .0
            .split_at_checked(count)
            .ok_or_else(|| odd("a box ends too early"))?;
        self.0 = rest;
        Ok(taken)
    }

    fn u32(&mut self) -> Result<u32> {
        let bytes = self.take(4)?;
        Ok(bytes.iter().fold(0, |sum, &b| (sum << 8) | u32::from(b)))
    }

    fn u64(&mut self) -> Result<u64> {
        Ok((u64::from(self.u32()?) << 32) | u64::from(self.u32()?))
    }

    /// The flags of a box that begins with a version and flags.
    fn flags(&mut self) -> Result<u32> {
        Ok(self.u32()? & 0x00ff_ffff)
    }
}

struct Boxed<'a> {
    kind: [u8; 4],
    /// Where the box and what it holds begin, in what was read.
    at: usize,
    body_at: usize,
    body: &'a [u8],
}

impl Boxed<'_> {
    fn end(&self) -> usize {
        self.body_at + self.body.len()
    }
}

/// The boxes `data` is made of, end to end.
fn boxes(data: &[u8]) -> Result<Vec<Boxed<'_>>> {
    let mut found = Vec::new();
    let mut at = 0;
    while at < data.len() {
        let rest = &data[at..];
        let mut fields = Fields(rest);
        let short = fields.u32()?;
        let kind = fields.take(4)?;
        let size = match short {
            // It goes on to the end.
            0 => rest.len(),
            1 => usize::try_from(fields.u64()?).map_err(|_| odd("a box is too large"))?,
            size => size as usize,
        };
        let header = rest.len() - fields.0.len();
        if size < header || size > rest.len() {
            return Err(odd("a box is not as long as it says"));
        }
        if found.len() == MOST_BOXES {
            return Err(odd("there are too many boxes"));
        }
        found.push(Boxed {
            kind: [kind[0], kind[1], kind[2], kind[3]],
            at,
            body_at: at + header,
            body: &rest[header..size],
        });
        at += size;
    }
    Ok(found)
}

/// The body of the one box of this kind.
fn only<'a>(data: &'a [u8], kind: &[u8; 4]) -> Result<&'a [u8]> {
    let mut found = boxes(data)?.into_iter().filter(|b| b.kind == *kind);
    match (found.next(), found.next()) {
        (Some(one), None) => Ok(one.body),
        _ => Err(odd("a box is missing, or there twice")),
    }
}

/// What the beginning of a song says.
pub(super) struct Beginning<'a> {
    /// The FLAC metadata (`dfLa`), if the song is FLAC.
    pub(super) flac: Option<&'a [u8]>,
    /// How large a sample is where a part does not say; 0 for not said.
    sample_size: u32,
}

pub(super) fn beginning(init: &[u8]) -> Result<Beginning<'_>> {
    let movie = only(init, b"moov")?;
    let mut inside = only(movie, b"trak")?;
    for kind in [b"mdia", b"minf", b"stbl", b"stsd"] {
        inside = only(inside, kind)?;
    }
    let mut table = Fields(inside);
    table.flags()?;
    let count = table.u32()?;
    let entries = boxes(table.0)?;
    let (1, [entry]) = (count, entries.as_slice()) else {
        return Err(odd("it does not hold one kind of sound"));
    };
    let flac = match &entry.kind {
        b"enca" => return Err(protected()),
        b"fLaC" => {
            // What every kind of sound says comes first: 28 bytes.
            let mut sound = Fields(entry.body);
            sound.take(28)?;
            Some(only(sound.0, b"dfLa")?)
        }
        _ => None,
    };

    let mut sample_size = 0;
    if boxes(movie)?.iter().any(|b| b.kind == *b"mvex") {
        let mut defaults = Fields(only(only(movie, b"mvex")?, b"trex")?);
        // Version and flags, the track, the description, the length.
        defaults.take(16)?;
        sample_size = defaults.u32()?;
    }
    Ok(Beginning { flac, sample_size })
}

/// Where the samples of a part are in it, in the order they play. They
/// fill the part's `mdat` boxes exactly, or this is an error.
pub(super) fn samples(part: &[u8], beginning: &Beginning<'_>) -> Result<Vec<Range<usize>>> {
    let mut found = Vec::new();
    let mut fragment = None;
    for each in boxes(part)? {
        match &each.kind {
            b"moof" => {
                if fragment.replace(each).is_some() {
                    return Err(odd("a part lists samples it does not have"));
                }
            }
            b"mdat" => {
                let moof = fragment
                    .take()
                    .ok_or_else(|| odd("a part has samples it does not list"))?;
                samples_of(&moof, &each, beginning, &mut found)?;
            }
            _ => {}
        }
    }
    if fragment.is_some() {
        return Err(odd("a part lists samples it does not have"));
    }
    if found.is_empty() {
        return Err(odd("a part has no sound in it"));
    }
    Ok(found)
}

/// The samples of one `moof`, which are to be all there is in `data`.
fn samples_of(
    moof: &Boxed<'_>,
    data: &Boxed<'_>,
    beginning: &Beginning<'_>,
    found: &mut Vec<Range<usize>>,
) -> Result<()> {
    let track = boxes(only(moof.body, b"traf")?)?;
    if track.iter().any(|b| b.kind == *b"senc") {
        return Err(protected());
    }
    let mut headers = track.iter().filter(|b| b.kind == *b"tfhd");
    let (Some(header), None) = (headers.next(), headers.next()) else {
        return Err(odd("a part does not say which track it is of"));
    };
    let mut header = Fields(header.body);
    let flags = header.flags()?;
    header.take(4)?;
    if flags & 0x01 != 0 {
        // Counted from the start of a file this part was never in.
        return Err(odd("a part says where its samples are in another file"));
    }
    // The description's number and how long a sample is, where given.
    for flag in [0x02, 0x08] {
        if flags & flag != 0 {
            header.take(4)?;
        }
    }
    let usual = if flags & 0x10 != 0 {
        header.u32()?
    } else {
        beginning.sample_size
    };

    // Runs are placed from the start of the `moof`.
    let mut at = data.body_at;
    for run in track.iter().filter(|b| b.kind == *b"trun") {
        let mut run = Fields(run.body);
        let flags = run.flags()?;
        let count = run.u32()?;
        if flags & 0x01 != 0 {
            let offset = run.u32()?.cast_signed();
            let start = i64::try_from(moof.at).ok().map(|m| m + i64::from(offset));
            if start != i64::try_from(at).ok() {
                return Err(odd("the samples of a part are not where they should be"));
            }
        }
        if flags & 0x04 != 0 {
            run.take(4)?;
        }
        for _ in 0..count {
            let mut size = usual;
            for flag in [0x100, 0x200, 0x400, 0x800] {
                if flags & flag != 0 {
                    let value = run.u32()?;
                    if flag == 0x200 {
                        size = value;
                    }
                }
            }
            let end = at + size as usize;
            if size == 0 || end > data.end() {
                return Err(odd("the samples of a part do not add up"));
            }
            found.push(at..end);
            at = end;
        }
    }
    if at != data.end() {
        return Err(odd("the samples of a part do not add up"));
    }
    Ok(())
}
