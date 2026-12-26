// SPDX-FileCopyrightText: 2026 Azalea224 and azmusic contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! As much of FLAC as it takes to write a file of it from frames that
//! came inside MP4 (RFC 9639, and "Encapsulation of FLAC in ISO Base
//! Media File Format").

use azmusic_provider::Result;

use super::mp4::odd;

/// Where in [`Head::bytes`] the eight bytes begin whose last 36 bits are
/// how many samples the song has: after the marker, the block's header
/// and ten bytes of `STREAMINFO`.
const COUNT_AT: usize = 4 + 4 + 10;
const COUNT_BITS: u64 = (1 << 36) - 1;

/// What a FLAC file begins with: the marker and the metadata.
pub(super) struct Head {
    pub(super) bytes: Vec<u8>,
}

impl Head {
    /// From what a `dfLa` box holds: a version, flags and the metadata
    /// blocks as they are in a file.
    pub(super) fn new(dfla: &[u8]) -> Result<Self> {
        let cut = || odd("the FLAC metadata is cut short");
        let mut rest = dfla.get(4..).ok_or_else(cut)?;
        let mut bytes = b"fLaC".to_vec();
        let mut last = None;
        while !rest.is_empty() {
            let (&[kind, a, b, c], after) = rest.split_first_chunk().ok_or_else(cut)?;
            let (kind, size) = (kind & 0x7f, u32::from_be_bytes([0, a, b, c]) as usize);
            let (body, after) = after.split_at_checked(size).ok_or_else(cut)?;
            // STREAMINFO is the first one, and there is one.
            if last.is_none() != (kind == 0) || (kind == 0 && size != 34) || kind == 0x7f {
                return Err(odd("the FLAC metadata is not laid out as it should be"));
            }
            last = Some(bytes.len());
            bytes.extend_from_slice(&[kind, a, b, c]);
            bytes.extend_from_slice(body);
            rest = after;
        }
        let last = last.ok_or_else(cut)?;
        bytes[last] |= 0x80;
        Ok(Self { bytes })
    }

    fn count_field(&self) -> u64 {
        self.bytes[COUNT_AT..COUNT_AT + 8]
            .iter()
            .fold(0, |sum, &b| (sum << 8) | u64::from(b))
    }

    /// Settles how many samples the song has, now that all of it is
    /// there. Where the metadata left that open it is filled in, for a
    /// player to know the length, and the bytes to be written again are
    /// answered with where they go. Where it says something else, a part
    /// of the song is missing or is of another song.
    pub(super) fn settle(&self, count: u64) -> Result<Option<(u64, [u8; 8])>> {
        let field = self.count_field();
        match field & COUNT_BITS {
            0 if count <= COUNT_BITS => Ok(Some((COUNT_AT as u64, (field | count).to_be_bytes()))),
            said if said == count => Ok(None),
            _ => Err(odd("it is not as long as it says it is")),
        }
    }
}

/// How many samples a frame holds. What does not begin like a frame is
/// an error.
pub(super) fn samples_in(frame: &[u8]) -> Result<u64> {
    let odd = || odd("a part holds something that is not FLAC");
    // The sync code, a bit that is always 0, and whether frames differ in
    // length, which does not matter here.
    let (&[0xff, 0xf8 | 0xf9, sizes, _], rest) = frame.split_first_chunk().ok_or_else(odd)? else {
        return Err(odd());
    };
    // The frame's number, as long as its first byte has ones in front.
    let number = match rest.first().ok_or_else(odd)?.leading_ones() {
        0 => 1,
        ones @ 2..=7 => ones as usize,
        _ => return Err(odd()),
    };
    let after = rest.get(number..).ok_or_else(odd)?;
    Ok(match (sizes >> 4, after) {
        (1, _) => 192,
        (code @ 2..=5, _) => 576 << (code - 2),
        (6, [a, ..]) => u64::from(*a) + 1,
        (7, [a, b, ..]) => u64::from(u16::from_be_bytes([*a, *b])) + 1,
        (code @ 8..=15, _) => 256 << (code - 8),
        _ => return Err(odd()),
    })
}
