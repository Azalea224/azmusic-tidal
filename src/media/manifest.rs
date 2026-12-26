// SPDX-FileCopyrightText: 2026 Azalea224 and azmusic contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The two manifests Tidal answers with: a few fields of JSON for a song
//! that is one file, and a DASH manifest for one in parts.
//!
//! Every error here is in fixed words. What a manifest holds is mostly
//! addresses, and those carry tokens.

use std::time::Duration;

use azmusic_provider::{ProviderError, Result};
use roxmltree::{Document, Node, ParsingOptions};
use serde::Deserialize;
use serde_json::Value;
use url::Url;

use super::{Codec, Media, protected};

/// The largest manifest that is read.
const MOST_BYTES: usize = 1024 * 1024;
/// The most parts a song may be in: at four seconds each, over four hours.
const MOST_PARTS: usize = 4096;
/// The most elements and texts an MPD may have, above what so many parts
/// need when each has a line of its own.
const MOST_NODES: u32 = 32 * 1024;
/// Longer than any part is.
const LONGEST_PART: u64 = 60 * 60;

fn odd(what: &'static str) -> ProviderError {
    ProviderError::Incompatible(format!("Tidal's way to the song could not be read: {what}"))
}

pub(super) fn read(mime: &str, manifest: &[u8]) -> Result<Media> {
    if manifest.len() > MOST_BYTES {
        return Err(odd("it is larger than any it should give"));
    }
    match mime.split(';').next().unwrap_or(mime).trim() {
        "application/vnd.tidal.bts" => whole(manifest),
        "application/dash+xml" => pieces(manifest),
        _ => Err(odd("it is of a kind this program does not know")),
    }
}

/// Tidal's own form.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Bts {
    #[serde(default)]
    mime_type: String,
    #[serde(default)]
    codecs: String,
    encryption_type: Option<String>,
    key_id: Option<Value>,
    #[serde(default)]
    urls: Vec<String>,
}

fn whole(manifest: &[u8]) -> Result<Media> {
    // serde's error could repeat a value, so it goes no further.
    let bts: Bts =
        serde_json::from_slice(manifest).map_err(|_| odd("it is not the JSON it says it is"))?;
    if bts.encryption_type.as_deref() != Some("NONE") || bts.key_id.is_some() {
        return Err(protected());
    }
    let mut urls = bts.urls.into_iter();
    let (Some(url), None) = (urls.next(), urls.next()) else {
        return Err(odd("it does not name one address"));
    };
    let codec = if bts.codecs.is_empty() && bts.mime_type == "audio/flac" {
        Codec::Flac
    } else {
        Codec::named(&bts.codecs)
    };
    Ok(Media::Whole {
        url: address(url)?,
        codec,
    })
}

fn pieces(manifest: &[u8]) -> Result<Media> {
    let broken = || odd("it is not the XML it says it is");
    let text = std::str::from_utf8(manifest).map_err(|_| broken())?;
    let options = ParsingOptions {
        allow_dtd: false,
        nodes_limit: MOST_NODES,
        ..ParsingOptions::default()
    };
    let document = Document::parse_with_options(text, options).map_err(|_| broken())?;
    let root = document.root_element();
    if root
        .descendants()
        .any(|node| node.tag_name().name() == "ContentProtection")
    {
        return Err(protected());
    }
    if root.tag_name().name() != "MPD" {
        return Err(broken());
    }
    let period = only(root, "Period")?;
    let set = only(period, "AdaptationSet")?;
    let representation = only(set, "Representation")?;
    // Both may say it, and what is further in counts.
    let said = |name| {
        representation
            .attribute(name)
            .or_else(|| set.attribute(name))
    };
    if said("mimeType") != Some("audio/mp4") {
        return Err(odd("its parts are not MP4 audio"));
    }
    let codec = Codec::named(said("codecs").ok_or_else(|| odd("it names no codec"))?);
    let template = only(representation, "SegmentTemplate")
        .or_else(|error| only(set, "SegmentTemplate").map_err(|_| error))?;
    let timeline = only(template, "SegmentTimeline")?;

    let scale = number(template, "timescale", 1)?;
    if scale == 0 || scale > u64::from(u32::MAX) {
        return Err(odd("its parts have no length"));
    }
    let init = template
        .attribute("initialization")
        .filter(|init| !init.contains('$'))
        .ok_or_else(|| odd("it has no beginning"))?;
    let media = template
        .attribute("media")
        .ok_or_else(|| odd("it does not say where its parts are"))?;
    // `$` marks what is to be filled in, and the number is all this
    // program knows how to.
    let names: Vec<&str> = media.split("$Number$").collect();
    if names.len() < 2 || names.iter().any(|name| name.contains('$')) {
        return Err(odd("its parts are not numbered"));
    }

    let mut next = number(template, "startNumber", 1)?;
    let mut parts = Vec::new();
    for entry in timeline.children().filter(Node::is_element) {
        if entry.tag_name().name() != "S" {
            return Err(odd("its list of parts holds something else"));
        }
        let ticks = number(entry, "d", 0)?;
        if ticks == 0 || ticks / scale > LONGEST_PART {
            return Err(odd("a part has no length, or an impossible one"));
        }
        // Below 2^32 * 10^9, and so it fits, as does what is below that.
        let nanos = (ticks % scale) * 1_000_000_000 / scale;
        let duration = Duration::from_secs(ticks / scale) + Duration::from_nanos(nanos);
        // How many more like it follow.
        let more = number(entry, "r", 0)?;
        if more >= (MOST_PARTS - parts.len()) as u64 {
            return Err(odd("it is in more parts than any song should be"));
        }
        for _ in 0..=more {
            parts.push((address(names.join(&next.to_string()))?, duration));
            next = next
                .checked_add(1)
                .ok_or_else(|| odd("its parts are not numbered"))?;
        }
    }
    if parts.is_empty() {
        return Err(odd("it has no parts"));
    }
    Ok(Media::Pieces {
        init: address(init.to_owned())?,
        parts,
        codec,
    })
}

/// The one child of this name.
fn only<'a, 'input>(node: Node<'a, 'input>, name: &str) -> Result<Node<'a, 'input>> {
    let mut found = node
        .children()
        .filter(|child| child.tag_name().name() == name);
    match (found.next(), found.next()) {
        (Some(child), None) => Ok(child),
        _ => Err(odd("it is not laid out as one song")),
    }
}

/// A whole number, or `missing` where the attribute is not there.
fn number(node: Node<'_, '_>, name: &str, missing: u64) -> Result<u64> {
    match node.attribute(name) {
        None => Ok(missing),
        Some(text) => text
            .parse()
            .map_err(|_| odd("a number in it is not a number this program can use")),
    }
}

/// An address that may be fetched: over TLS, or on this very computer,
/// which is where the tests answer. Nothing but plain ASCII, so that what
/// it is written into cannot take it for more than an address.
fn address(text: String) -> Result<String> {
    let plain = text.bytes().all(|byte| byte.is_ascii_graphic());
    let fine = plain
        && Url::parse(&text).is_ok_and(|url| match url.scheme() {
            "https" => url.has_host(),
            "http" => url.host_str() == Some("127.0.0.1"),
            _ => false,
        });
    if fine {
        Ok(text)
    } else {
        Err(odd("an address in it is not a secure web address"))
    }
}
