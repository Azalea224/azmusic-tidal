// SPDX-FileCopyrightText: 2026 Azalea224 and azmusic contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! None of this has met Tidal. The manifests are written by hand in the
//! shape Tidal is said to give them, and the songs in `fixtures/media`
//! are two seconds of two sine waves, cut into parts by ffmpeg 9.1:
//!
//! ```text
//! ffmpeg -i sine.flac -c copy -f dash -seg_duration 0.7 \
//!     -init_seg_name init.mp4 -media_seg_name 'part-$Number$.m4s' m.mpd
//! ```
//!
//! and the same with `-c:a aac -b:a 64k`. Copying kept `sine.flac`'s
//! `STREAMINFO`, checksum of the sound included, so `flac -t` on what is
//! put together again compares it with the sound that went in.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

use super::*;

/// What every address carries, and nothing may repeat.
const MARKER: &str = "SECRET-MARKER";

const FLAC: [&[u8]; 4] = [
    include_bytes!("../fixtures/media/flac/init.mp4"),
    include_bytes!("../fixtures/media/flac/part-1.m4s"),
    include_bytes!("../fixtures/media/flac/part-2.m4s"),
    include_bytes!("../fixtures/media/flac/part-3.m4s"),
];
const AAC: [&[u8]; 4] = [
    include_bytes!("../fixtures/media/aac/init.mp4"),
    include_bytes!("../fixtures/media/aac/part-1.m4s"),
    include_bytes!("../fixtures/media/aac/part-2.m4s"),
    include_bytes!("../fixtures/media/aac/part-3.m4s"),
];
/// SHA-256 of `sine.flac` with nothing but its `STREAMINFO` for metadata,
/// worked out by a script that is not this program.
const SINE: &str = "8679ace9c4c9cec377e1efd3691ae82461412160face593ffb8df9823d415ca2";
/// How many samples there are in it.
const COUNT: u64 = 88_200;

const AMPLE: Limits = Limits {
    time: Duration::from_secs(20),
    size: 1024 * 1024,
};

// ---- Manifests ----

fn bts(text: &str) -> Result<Media> {
    read_manifest("application/vnd.tidal.bts", text.as_bytes())
}

fn dash(text: &str) -> Result<Media> {
    read_manifest("application/dash+xml", text.as_bytes())
}

fn mpd(codec: &str, base: &str, start: &str, inside: &str, entries: &str) -> String {
    format!(
        r#"<?xml version='1.0' encoding='UTF-8'?>
<MPD xmlns="urn:mpeg:dash:schema:mpd:2011" xmlns:cenc="urn:mpeg:cenc:2013" profiles="urn:mpeg:dash:profile:isoff-main:2011" type="static" minBufferTime="PT3.993S" mediaPresentationDuration="PT2S"><Period id="0"><AdaptationSet id="0" contentType="audio" mimeType="audio/mp4" segmentAlignment="true">{inside}<Representation id="FLAC,44100,16" codecs="{codec}" bandwidth="1033000" audioSamplingRate="44100"><SegmentTemplate timescale="44100" initialization="{base}/init.mp4?token={MARKER}&amp;x=1" media="{base}/part-$Number$.m4s?token={MARKER}&amp;x=1" startNumber="{start}"><SegmentTimeline>{entries}</SegmentTimeline></SegmentTemplate></Representation></AdaptationSet></Period></MPD>"#
    )
}

/// A manifest all is well with, to spoil.
fn good() -> String {
    mpd(
        "flac",
        "https://audio.example",
        "1",
        "",
        r#"<S d="31744" r="1"/><S d="24712"/>"#,
    )
}

fn incompatible(answer: Result<Media>) -> bool {
    matches!(answer, Err(ProviderError::Incompatible(_)))
}

fn is_protected(answer: Result<Media>) -> bool {
    matches!(answer, Err(error) if error == protected())
}

#[test]
fn a_song_that_is_one_file_is_read() {
    let url = format!("https://audio.example/1.flac?token={MARKER}");
    for (codecs, codec) in [
        ("flac", Codec::Flac),
        ("mp4a.40.2", Codec::Aac),
        ("mp4a.40.5", Codec::Aac),
        ("mp4a.40.34", Codec::Other),
        ("ec-3", Codec::Other),
    ] {
        for key in ["", r#""keyId":null,"#] {
            let media = bts(&format!(
                r#"{{"mimeType":"audio/x","codecs":"{codecs}",{key}"encryptionType":"NONE","urls":["{url}"]}}"#
            ));
            let whole = Media::Whole {
                url: url.clone(),
                codec,
            };
            assert_eq!(media, Ok(whole), "{codecs}");
        }
    }
    let unnamed = bts(
        r#"{"mimeType":"audio/flac","encryptionType":"NONE","urls":["https://audio.example/1"]}"#,
    );
    assert_eq!(unnamed.unwrap().codec(), Codec::Flac);
}

#[test]
fn a_protected_song_is_refused() {
    for how in [
        r#""encryptionType":"OLD_AES","#,
        r#""encryptionType":"OLD_AES","keyId":"abc","#,
        r#""encryptionType":"NONE","keyId":"abc","#,
        r#""encryptionType":"none","#,
        "",
    ] {
        assert!(
            is_protected(bts(&format!(
                r#"{{"mimeType":"audio/flac","codecs":"flac",{how}"urls":["https://audio.example/1"]}}"#
            ))),
            "{how}"
        );
    }
    let inside = r#"<ContentProtection schemeIdUri="urn:mpeg:dash:mp4protection:2011" value="cenc" cenc:default_KID="00000000-0000-0000-0000-000000000000"/>"#;
    let entries = r#"<S d="1"/>"#;
    let base = "https://audio.example";
    assert!(is_protected(dash(&mpd("flac", base, "1", inside, entries))));
    // Wherever it is, and whatever else is wrong.
    for (from, to) in [
        ("<SegmentTemplate ", "<ContentProtection/><SegmentTemplate "),
        ("<Period ", "<x:ContentProtection xmlns:x='y'/><Period "),
        ("<S d=\"24712\"/>", "<S><ContentProtection/></S>"),
    ] {
        assert!(good().contains(from));
        assert!(is_protected(dash(&good().replace(from, to))), "{to}");
    }
}

#[test]
fn a_song_in_parts_is_read() {
    let base = "https://audio.example";
    let entries = r#"<S t="0" d="31744" r="2"/><S d="24712"/><S d="44100" r="0"/>"#;
    let media = dash(&mpd("flac", base, "7", "", entries)).unwrap();
    let Media::Pieces { init, parts, codec } = &media else {
        panic!("{media:?}");
    };
    assert_eq!(*codec, Codec::Flac);
    assert_eq!(*init, format!("{base}/init.mp4?token={MARKER}&x=1"));
    let long = Duration::from_nanos(31_744 * 1_000_000_000 / 44_100);
    let short = Duration::from_nanos(24_712 * 1_000_000_000 / 44_100);
    let expected: Vec<_> = [long, long, long, short, Duration::from_secs(1)]
        .into_iter()
        .zip(7..)
        .map(|(duration, number)| {
            let url = format!("{base}/part-{number}.m4s?token={MARKER}&x=1");
            (url, duration)
        })
        .collect();
    assert_eq!(*parts, expected);

    let aac = dash(&mpd("mp4a.40.2", base, "1", "", r#"<S d="1024"/>"#)).unwrap();
    assert_eq!(aac.codec(), Codec::Aac);
    // The template may be said for the whole set as well.
    let moved = good()
        .replace("<Representation ", "<X ")
        .replace("</Representation>", "</X>");
    assert!(incompatible(dash(&moved)));
    let start = moved.find("<SegmentTemplate").unwrap();
    let end = moved.find("</X>").unwrap();
    let template = &moved[start..end];
    let set = moved.replace(
        &moved[moved.find("<X ").unwrap()..end + 4],
        &format!(r#"{template}<Representation id="0" codecs="flac"/>"#),
    );
    assert_eq!(dash(&set), dash(&good()));
}

#[test]
fn a_manifest_that_cannot_be_read_is_refused() {
    assert!(dash(&good()).is_ok());
    for (from, to) in [
        ("https://audio.example/init", "http://audio.example/init"),
        ("https://audio.example/part", "http://audio.example/part"),
        ("https://audio.example/part", "file:///part"),
        ("https://audio.example/part", "part"),
        ("https://audio.example/part", "https://audio.example/ part"),
        ("https://audio.example/part", "https://audio.example/&#10;"),
        ("https://audio.example/part", "http://127.0.0.1.example/"),
        ("https://audio.example/part", "http://127.0.0.1@a.example/"),
        ("$Number$", "$Time$"),
        ("$Number$", "$Number$-$RepresentationID$"),
        ("$Number$", "1"),
        ("init.mp4", "$RepresentationID$.mp4"),
        ("initialization=", "beginning="),
        ("audio/mp4", "audio/webm"),
        ("codecs=\"flac\"", ""),
        ("timescale=\"44100\"", "timescale=\"0\""),
        ("timescale=\"44100\"", "timescale=\"99999999999\""),
        ("startNumber=\"1\"", "startNumber=\"-1\""),
        ("startNumber=\"1\"", "startNumber=\"18446744073709551615\""),
        ("r=\"1\"", "r=\"-1\""),
        ("r=\"1\"", "r=\"4095\""),
        ("r=\"1\"", "r=\"18446744073709551615\""),
        ("d=\"24712\"", "d=\"0\""),
        ("d=\"24712\"", ""),
        ("d=\"24712\"", "d=\"18446744073709551615\""),
        ("<S d=\"24712\"/>", "<T d=\"24712\"/>"),
        ("</Period>", "</Period><Period/>"),
        ("</AdaptationSet>", "</AdaptationSet><AdaptationSet/>"),
        ("</Representation>", "</Representation><Representation/>"),
        ("</MPD>", ""),
        ("<MPD ", "<!DOCTYPE MPD [<!ENTITY a \"b\">]><MPD "),
    ] {
        assert!(good().contains(from), "{from}");
        assert!(incompatible(dash(&good().replace(from, to))), "{to}");
    }
    let base = "https://audio.example";
    assert!(incompatible(dash(&mpd("flac", base, "1", "", ""))));
    let many = r#"<S d="1" r="4095"/>"#;
    assert!(dash(&mpd("flac", base, "1", "", many)).is_ok());

    for text in [
        "",
        "[]",
        "<html/>",
        r#"{"codecs":"flac","encryptionType":"NONE","urls":[]}"#,
        r#"{"codecs":"flac","encryptionType":"NONE","urls":["https://a.example/1","https://a.example/2"]}"#,
        r#"{"codecs":"flac","encryptionType":"NONE","urls":["http://a.example/1"]}"#,
        r#"{"codecs":"flac","encryptionType":"NONE","urls":["https://a.example/1\nhttps://b.example"]}"#,
    ] {
        assert!(incompatible(bts(text)), "{text}");
        assert!(incompatible(dash(text)), "{text}");
    }
    assert!(incompatible(read_manifest("application/x", b"{}")));
    let large = good() + &" ".repeat(1024 * 1024);
    assert!(incompatible(dash(&large)));
}

#[test]
fn the_engine_is_told_where_the_song_is() {
    let length = Some(Duration::from_secs(5));
    let whole = Media::Whole {
        url: "https://audio.example/1".to_owned(),
        codec: Codec::Aac,
    };
    let stream = whole.stream(length);
    assert_eq!(stream.url, "https://audio.example/1");
    assert_eq!(stream.codec.as_deref(), Some("aac"));
    assert_eq!((stream.duration, stream.pieces), (length, None));

    let media = dash(&good()).unwrap();
    let stream = media.stream(length);
    let pieces = stream.pieces.clone().unwrap();
    assert_eq!(stream.codec.as_deref(), Some("flac"));
    assert_eq!(stream.url, pieces.init);
    assert_eq!(pieces.parts.len(), 3);
    // The parts are known to the nanosecond, each rounded down.
    let sum = stream.duration.unwrap();
    assert!(Duration::from_secs(2) - sum < Duration::from_nanos(4));
    let Media::Pieces { parts, .. } = media else {
        panic!("it is in parts");
    };
    let told: Vec<_> = pieces
        .parts
        .into_iter()
        .map(|part| (part.url, part.duration))
        .collect();
    assert_eq!(told, parts);
}

// ---- Putting a song together ----

fn boxed(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let size = u32::try_from(body.len() + 8).unwrap();
    [&size.to_be_bytes()[..], kind, body].concat()
}

/// A part with one sample for each size, laid out as `flags` say. The
/// offset is that of the `mdat`'s body.
fn part(track: u32, track_fields: &[u32], run: u32, sizes: &[u32], data: &[u8]) -> Vec<u8> {
    let words = |words: &[u32]| -> Vec<u8> { words.iter().flat_map(|w| w.to_be_bytes()).collect() };
    let build = |offset: u32| {
        let head = boxed(b"tfhd", &words(&[&[track, 1], track_fields].concat()));
        let mut fields = vec![run, u32::try_from(sizes.len()).unwrap()];
        if run & 1 != 0 {
            fields.push(offset);
        }
        if run & 0x200 != 0 {
            fields.extend(sizes);
        }
        let run = boxed(b"trun", &words(&fields));
        boxed(b"moof", &boxed(b"traf", &[head, run].concat()))
    };
    let offset = u32::try_from(build(0).len() + 8).unwrap();
    [build(offset), boxed(b"mdat", data)].concat()
}

#[test]
fn the_samples_of_a_part_are_found() {
    let beginning = mp4::beginning(FLAC[0]).unwrap();
    assert!(beginning.flac.is_some());
    assert!(mp4::beginning(AAC[0]).unwrap().flac.is_none());
    let all = mp4::samples(FLAC[1], &beginning).unwrap();
    // 31744 samples of sound in frames of 1024.
    assert_eq!(all.len(), 31);
    assert_eq!(all.last().unwrap().end, FLAC[1].len());

    let lengths = |part: &[u8]| {
        mp4::samples(part, &beginning).map(|found| {
            found
                .into_iter()
                .map(|range| range.len())
                .collect::<Vec<_>>()
        })
    };
    let data = [7; 12];
    // Sizes one by one, with an offset and without.
    assert_eq!(
        lengths(&part(0, &[], 0x201, &[3, 4, 5], &data)),
        Ok(vec![3, 4, 5])
    );
    assert_eq!(
        lengths(&part(0, &[], 0x200, &[3, 4, 5], &data)),
        Ok(vec![3, 4, 5])
    );
    // One size for all, after the fields that come before it.
    assert_eq!(
        lengths(&part(0x1a, &[1, 1024, 6], 1, &[0, 0], &data)),
        Ok(vec![6, 6])
    );
    // Two in one, after a box of no interest, the last with no length.
    let mut two = boxed(b"styp", b"msdh");
    two.extend(part(0, &[], 0x201, &[12], &data));
    two.extend(part(0, &[], 0x201, &[2, 10], &data));
    let last = two.len() - 20;
    two[last..last + 4].fill(0);
    assert_eq!(lengths(&two), Ok(vec![12, 2, 10]));
    // A length in 64 bits.
    let mut long = part(0, &[], 0x200, &[12], &data);
    let at = long.len() - 20;
    long.splice(
        at..at + 8,
        [0, 0, 0, 1, b'm', b'd', b'a', b't', 0, 0, 0, 0, 0, 0, 0, 28],
    );
    assert_eq!(lengths(&long), Ok(vec![12]));

    let mut elsewhere = part(0, &[], 0x201, &[12], &data);
    let offset = elsewhere.len() - 20 - 8;
    elsewhere[offset + 3] += 1;
    let whole = part(0, &[], 0x201, &[12], &data);
    for (what, part) in [
        ("too few", part(0, &[], 0x201, &[3, 4], &data)),
        ("too many", part(0, &[], 0x201, &[3, 4, 6], &data)),
        ("an empty one", part(0, &[], 0x201, &[0, 12], &data)),
        ("no size", part(0, &[], 1, &[0], &data)),
        ("none", part(0, &[], 0x201, &[], &[])),
        ("another file", part(1, &[0, 0], 0x201, &[12], &data)),
        ("an offset that is off", elsewhere),
        ("cut short", whole[..whole.len() - 1].to_vec()),
        ("cut in a header", whole[..whole.len() - 15].to_vec()),
        ("no mdat", whole[..whole.len() - 20].to_vec()),
        ("only mdat", boxed(b"mdat", &data)),
        ("nothing", Vec::new()),
        ("a page", b"<!DOCTYPE html><html></html>".to_vec()),
    ] {
        let found = lengths(&part);
        assert!(
            matches!(found, Err(ProviderError::Incompatible(_))),
            "{what}: {found:?}"
        );
    }
}

/// `init` with every `from` made `to`.
fn altered(init: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    let at = init
        .windows(from.len())
        .position(|window| window == from)
        .expect("it is there");
    [&init[..at], to, &init[at + from.len()..]].concat()
}

#[test]
fn a_beginning_that_is_not_as_expected_is_refused() {
    let refusal = |init: &[u8]| mp4::beginning(init).err();
    assert_eq!(
        refusal(&altered(FLAC[0], b"fLaC", b"enca")),
        Some(protected())
    );
    assert_eq!(
        refusal(&altered(AAC[0], b"mp4a", b"enca")),
        Some(protected())
    );
    for (from, to) in [(b"dfLa", b"free"), (b"stsd", b"free"), (b"trak", b"free")] {
        assert!(matches!(
            refusal(&altered(FLAC[0], from, to)),
            Some(ProviderError::Incompatible(_))
        ));
    }
}

#[test]
fn flac_metadata_is_written_as_a_file_has_it() {
    let info = [1; 34];
    let block = |kind: u8, body: &[u8]| {
        let size = u8::try_from(body.len()).unwrap();
        [&[kind, 0, 0, size][..], body].concat()
    };
    let head = |blocks: &[Vec<u8>]| {
        flac::Head::new(&[vec![0; 4], blocks.concat()].concat()).map(|head| head.bytes)
    };
    let expected = |blocks: &[Vec<u8>]| [b"fLaC".to_vec(), blocks.concat()].concat();
    // The mark for the last block ends up on the last block.
    assert_eq!(
        head(&[block(0, &info)]),
        Ok(expected(&[block(0x80, &info)]))
    );
    assert_eq!(
        head(&[block(0x80, &info), block(4, b"abc")]),
        Ok(expected(&[block(0, &info), block(0x84, b"abc")]))
    );
    for blocks in [
        vec![],
        vec![block(4, b"abc"), block(0, &info)],
        vec![block(0, &info), block(0, &info)],
        vec![block(0, b"abc")],
        vec![block(0, &info), block(0x7f, b"")],
        vec![block(0, &info), vec![4, 0, 0, 9, 1]],
        vec![block(0, &info), vec![4, 0]],
    ] {
        assert!(head(&blocks).is_err(), "{blocks:?}");
    }
}

#[test]
fn a_frame_says_how_much_it_holds() {
    for (frame, samples) in [
        (&[0xff, 0xf8, 0x19, 0x18, 0x00, 0][..], 192),
        (&[0xff, 0xf8, 0x59, 0x18, 0x00, 0], 4608),
        (&[0xff, 0xf8, 0xc9, 0x18, 0x00, 0], 4096),
        (&[0xff, 0xf9, 0xf9, 0x18, 0xc2, 0x80, 0], 32768),
        (&[0xff, 0xf8, 0x69, 0x18, 0x00, 9, 0], 10),
        (&[0xff, 0xf8, 0x79, 0x18, 0xe1, 0x80, 0x80, 1, 0, 0], 257),
    ] {
        assert_eq!(flac::samples_in(frame), Ok(samples), "{frame:?}");
    }
    for frame in [
        &[][..],
        &[0xff, 0xf8, 0xc9, 0x18],
        &[0xff, 0xf8, 0x09, 0x18, 0, 0],
        &[0xff, 0xf8, 0xc9, 0x18, 0x80, 0],
        &[0xff, 0xf8, 0xc9, 0x18, 0xff, 0],
        &[0xff, 0xf8, 0x79, 0x18, 0, 1],
        &[0xff, 0xf1, 0xc9, 0x18, 0, 0],
        b"noise!",
    ] {
        assert!(flac::samples_in(frame).is_err(), "{frame:?}");
    }
}

// ---- Saving ----

/// A folder songs are saved into, gone afterwards.
struct Folder(PathBuf);

impl Folder {
    fn new(test: &str) -> Self {
        let name = format!("azmusic-tidal-media-{test}-{}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        Self(folder)
    }

    fn target(&self) -> SaveTarget {
        SaveTarget::new(&self.0, "abc").unwrap()
    }

    fn holds(&self) -> Vec<String> {
        std::fs::read_dir(&self.0)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Clone)]
enum Answer {
    Song(Vec<u8>),
    /// The same, without saying how long it is.
    Unannounced(Vec<u8>),
    Status(u16),
    /// Half of it, and then nothing.
    Stalls(Vec<u8>),
    /// Half of it, and then the line is cut.
    Cut(Vec<u8>),
}

/// A server on this computer, for one test.
struct Stand {
    base: String,
    asked: Arc<Mutex<Vec<String>>>,
    connections: Arc<Mutex<usize>>,
}

impl Stand {
    async fn new(answers: impl IntoIterator<Item = (&'static str, Answer)>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let stand = Self {
            base: format!("http://{}", listener.local_addr().unwrap()),
            asked: Arc::default(),
            connections: Arc::default(),
        };
        let answers: Arc<HashMap<_, _>> = Arc::new(answers.into_iter().collect());
        let (asked, connections) = (stand.asked.clone(), stand.connections.clone());
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                *connections.lock().unwrap() += 1;
                tokio::spawn(serve(stream, answers.clone(), asked.clone()));
            }
        });
        stand
    }

    /// The fixture, with some of its answers replaced.
    async fn song(
        song: [&[u8]; 4],
        instead: impl IntoIterator<Item = (&'static str, Answer)>,
    ) -> Self {
        let names = ["/init.mp4", "/part-1.m4s", "/part-2.m4s", "/part-3.m4s"];
        let mut answers: HashMap<_, _> = names
            .into_iter()
            .zip(song.map(|bytes| Answer::Song(bytes.to_vec())))
            .collect();
        answers.extend(instead);
        Self::new(answers).await
    }

    fn pieces(&self, codec: &str) -> Media {
        let entries = r#"<S d="31744" r="1"/><S d="24712"/>"#;
        dash(&mpd(codec, &self.base, "1", "", entries)).unwrap()
    }

    fn whole(&self, codec: Codec) -> Media {
        let url = format!("{}/whole?token={MARKER}", self.base);
        Media::Whole { url, codec }
    }

    fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }
}

async fn serve(
    stream: TcpStream,
    answers: Arc<HashMap<&'static str, Answer>>,
    asked: Arc<Mutex<Vec<String>>>,
) -> std::io::Result<()> {
    let mut stream = BufReader::new(stream);
    loop {
        let mut request = String::new();
        while !request.ends_with("\r\n\r\n") {
            if stream.read_line(&mut request).await? == 0 {
                return Ok(());
            }
        }
        let path = request.split([' ', '?']).nth(1).unwrap().to_owned();
        assert!(request.contains(MARKER), "the whole address is asked for");
        asked.lock().unwrap().push(path.clone());
        let answer = answers.get(path.as_str()).cloned();
        let announced = |bytes: &[u8]| {
            format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", bytes.len()).into_bytes()
        };
        let (bytes, then) = match answer.unwrap_or(Answer::Status(404)) {
            Answer::Song(song) => ([announced(&song), song].concat(), "on"),
            Answer::Unannounced(song) => {
                let head = b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n".to_vec();
                ([head, song].concat(), "end")
            }
            Answer::Status(status) => {
                // An address of ours in it: a redirect is not followed.
                let head = format!(
                    "HTTP/1.1 {status} {MARKER}\r\nLocation: /init.mp4?{MARKER}\r\n\
                     Content-Length: {}\r\n\r\n{MARKER}",
                    MARKER.len()
                );
                (head.into_bytes(), "on")
            }
            Answer::Stalls(song) => {
                let half = song[..song.len() / 2].to_vec();
                ([announced(&song), half].concat(), "wait")
            }
            Answer::Cut(song) => {
                let half = song[..song.len() / 2].to_vec();
                ([announced(&song), half].concat(), "end")
            }
        };
        stream.write_all(&bytes).await?;
        stream.flush().await?;
        match then {
            "on" => {}
            "wait" => std::future::pending().await,
            _ => return Ok(()),
        }
    }
}

fn http() -> reqwest::Client {
    crate::http::client().unwrap()
}

fn sha256(bytes: &[u8]) -> String {
    let digest = openssl::sha::sha256(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Runs a program that may not be installed, and answers what it wrote.
/// It must neither fail nor complain.
fn run(program: &str, args: &[&str], file: &Path) -> Option<Vec<u8>> {
    let mut command = Command::new(program);
    for arg in args {
        if *arg == "FILE" {
            command.arg(file);
        } else {
            command.arg(arg);
        }
    }
    let Ok(output) = command.stdin(Stdio::null()).output() else {
        println!("not checked with {program}: it is not installed");
        return None;
    };
    let words = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success() && words.is_empty(),
        "{program}: {words}"
    );
    Some(output.stdout)
}

/// The sound in a file as ffmpeg hears it.
fn sound(file: &Path) -> Option<Vec<u8>> {
    let args = ["-v", "error", "-i", "FILE", "-f", "s16le", "-"];
    run("ffmpeg", &args, file)
}

/// How long ffprobe says a file is, in seconds.
fn length(file: &Path) -> Option<f64> {
    let args = [
        "-v",
        "error",
        "-show_entries",
        "format=duration",
        "-of",
        "csv=p=0",
        "FILE",
    ];
    let said = String::from_utf8(run("ffprobe", &args, file)?).unwrap();
    Some(said.trim().parse().expect("a length"))
}

#[tokio::test]
async fn flac_in_parts_becomes_a_flac_file() {
    let folder = Folder::new("flac");
    // What a save that was cut short left is no hindrance.
    std::fs::create_dir(folder.target().scratch()).unwrap();
    std::fs::write(folder.target().scratch().join("audio"), "old").unwrap();
    let stand = Stand::song(FLAC, []).await;
    let audio = save(&http(), &stand.pieces("flac"), &folder.target(), AMPLE)
        .await
        .unwrap();
    assert_eq!(audio, folder.0.join("abc.flac"));
    assert!(folder.target().holds(&audio));
    assert_eq!(folder.holds(), ["abc.flac"]);
    assert_eq!(sha256(&std::fs::read(&audio).unwrap()), SINE);
    // In order, each once, and over one connection.
    let names = ["/init.mp4", "/part-1.m4s", "/part-2.m4s", "/part-3.m4s"];
    assert_eq!(stand.asked(), names);
    assert_eq!(*stand.connections.lock().unwrap(), 1);

    // `flac` compares the sound with the checksum of what went in.
    run("flac", &["-t", "-s", "-w", "FILE"], &audio);
    if let Some(sound) = sound(&audio) {
        assert_eq!(sound.len() as u64, COUNT * 4);
        let parts = folder.0.join("parts.mp4");
        std::fs::write(&parts, FLAC.concat()).unwrap();
        assert!(
            Some(sound) == self::sound(&parts),
            "the same as from the parts"
        );
    }
    assert!(length(&audio).is_none_or(|length| (length - 2.0).abs() < 0.001));
}

/// The beginning as an encoder writes it that does not know yet how much
/// will follow: no count and no checksum.
fn open_ended() -> Vec<u8> {
    let at = FLAC[0].windows(4).position(|w| w == b"dfLa").unwrap() + 4 + 4 + 4;
    let mut init = FLAC[0].to_vec();
    init[at + 13] &= 0xf0;
    init[at + 14..at + 34].fill(0);
    init
}

#[tokio::test]
async fn a_flac_file_says_how_long_it_is_even_where_the_parts_did_not() {
    let folder = Folder::new("open-ended");
    let stand = Stand::song(FLAC, [("/init.mp4", Answer::Song(open_ended()))]).await;
    let audio = save(&http(), &stand.pieces("flac"), &folder.target(), AMPLE)
        .await
        .unwrap();
    let mut bytes = std::fs::read(&audio).unwrap();
    // Nothing but the checksum is missing.
    assert_eq!(bytes[26..42], [0; 16]);
    bytes[26..42].copy_from_slice(&{
        let at = FLAC[0].windows(4).position(|w| w == b"dfLa").unwrap() + 12;
        <[u8; 16]>::try_from(&FLAC[0][at + 18..at + 34]).unwrap()
    });
    assert_eq!(sha256(&bytes), SINE);
    assert!(length(&audio).is_none_or(|length| (length - 2.0).abs() < 0.001));
}

#[tokio::test]
async fn aac_in_parts_becomes_one_file() {
    let folder = Folder::new("aac");
    let stand = Stand::song(AAC, []).await;
    let audio = save(&http(), &stand.pieces("mp4a.40.2"), &folder.target(), AMPLE)
        .await
        .unwrap();
    assert_eq!(audio, folder.0.join("abc.m4a"));
    assert_eq!(folder.holds(), ["abc.m4a"]);
    assert_eq!(std::fs::read(&audio).unwrap(), AAC.concat());
    if let Some(sound) = sound(&audio) {
        // AAC comes in blocks of 1024, so the last one may go on longer.
        let count = sound.len() as u64 / 4;
        assert!((COUNT..COUNT + 2048).contains(&count), "{count}");
        assert!(sound.iter().any(|byte| *byte != 0), "it is not silence");
    }
}

#[tokio::test]
async fn a_song_that_is_one_file_is_kept_as_it_is() {
    let song = [b"fLaC".to_vec(), vec![3; 700_000]].concat();
    let aac = AAC.concat();
    for (test, answer, codec, name, bytes) in [
        (
            "whole",
            Answer::Song(song.clone()),
            Codec::Flac,
            "abc.flac",
            &song,
        ),
        (
            "whole-long",
            Answer::Unannounced(song.clone()),
            Codec::Flac,
            "abc.flac",
            &song,
        ),
        (
            "whole-aac",
            Answer::Song(aac.clone()),
            Codec::Aac,
            "abc.m4a",
            &aac,
        ),
        // It is named after what it is.
        (
            "whole-odd",
            Answer::Song(song.clone()),
            Codec::Other,
            "abc.flac",
            &song,
        ),
    ] {
        let folder = Folder::new(test);
        let stand = Stand::new([("/whole", answer)]).await;
        let audio = save(&http(), &stand.whole(codec), &folder.target(), AMPLE)
            .await
            .unwrap();
        assert_eq!(audio, folder.0.join(name));
        assert_eq!(folder.holds(), [name]);
        assert!(std::fs::read(&audio).unwrap() == *bytes, "{test}");
    }
}

/// What is answered in place of a part of the song.
type Instead = Vec<(&'static str, Answer)>;
/// One way a save goes wrong: its name, the answers, the limits, and what
/// is to come of it.
type Failure = (&'static str, Instead, Limits, ProviderError);

fn failures() -> Vec<Failure> {
    let part = || FLAC[2].to_vec();
    let network = |words: &str| ProviderError::Network(words.to_owned());
    let refused = || {
        ProviderError::Unplayable(
            "Tidal does not hand the song out at the address it gave".to_owned(),
        )
    };
    let too_much = || ProviderError::Other("The song is too large to save.".to_owned());
    let small = Limits {
        size: 30_000,
        ..AMPLE
    };
    let short = Limits {
        time: Duration::from_millis(400),
        ..AMPLE
    };
    let last = |answer| vec![("/part-2.m4s", answer)];
    let mut spoiled = part();
    // The first frame, which is what follows the last box's header.
    let at = spoiled.windows(4).position(|w| w == b"mdat").unwrap() + 4;
    spoiled[at] = 0;
    vec![
        ("missing", last(Answer::Status(404)), AMPLE, refused()),
        ("forbidden", last(Answer::Status(403)), AMPLE, refused()),
        (
            "busy",
            last(Answer::Status(429)),
            AMPLE,
            ProviderError::RateLimited,
        ),
        (
            "broken",
            last(Answer::Status(503)),
            AMPLE,
            network("Tidal had trouble handing out the song"),
        ),
        (
            "redirect",
            last(Answer::Status(302)),
            AMPLE,
            mp4::odd("Tidal's answer was not a song"),
        ),
        (
            "cut",
            last(Answer::Cut(part())),
            AMPLE,
            network("the request to Tidal failed"),
        ),
        (
            "stalls",
            last(Answer::Stalls(part())),
            short,
            network("fetching the song took too long"),
        ),
        ("large", Vec::new(), small, too_much()),
        (
            "unannounced",
            last(Answer::Unannounced(part())),
            small,
            too_much(),
        ),
        (
            "noise",
            last(Answer::Song(spoiled)),
            AMPLE,
            mp4::odd("a part holds something that is not FLAC"),
        ),
        (
            "twice",
            last(Answer::Song(FLAC[3].to_vec())),
            AMPLE,
            mp4::odd("it is not as long as it says it is"),
        ),
        (
            "not-flac",
            vec![("/init.mp4", Answer::Song(AAC[0].to_vec()))],
            AMPLE,
            mp4::odd("it is not the FLAC it was said to be"),
        ),
        (
            "protected",
            vec![(
                "/init.mp4",
                Answer::Song(altered(FLAC[0], b"fLaC", b"enca")),
            )],
            AMPLE,
            protected(),
        ),
    ]
}

#[tokio::test]
async fn a_save_that_fails_says_why_and_leaves_nothing() {
    for (test, instead, limits, expected) in failures() {
        let folder = Folder::new(&format!("fails-{test}"));
        let stand = Stand::song(FLAC, instead).await;
        let answer = save(&http(), &stand.pieces("flac"), &folder.target(), limits).await;
        assert_eq!(answer, Err(expected), "{test}");
        assert!(folder.holds().is_empty(), "{test}");
        // Nothing is asked for a second time.
        assert!(stand.asked().len() <= 4, "{test}");
    }
    let folder = Folder::new("fails-page");
    let page = b"<!DOCTYPE html><html></html>".to_vec();
    let stand = Stand::new([("/whole", Answer::Song(page))]).await;
    let answer = save(&http(), &stand.whole(Codec::Flac), &folder.target(), AMPLE).await;
    assert_eq!(answer, Err(mp4::odd("what came is not a song")));
    assert!(folder.holds().is_empty());
}

#[tokio::test]
async fn a_save_that_is_given_up_leaves_nothing() {
    let folder = Folder::new("dropped");
    let stand = Stand::song(FLAC, [("/part-2.m4s", Answer::Stalls(FLAC[2].to_vec()))]).await;
    let (http, media, target) = (http(), stand.pieces("flac"), folder.target());
    let half_way = async {
        while stand.asked().len() < 3 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(folder.holds(), ["abc.part"]);
    };
    tokio::select! {
        answer = save(&http, &media, &target, AMPLE) => panic!("{answer:?}"),
        () = half_way => {}
    }
    assert!(folder.holds().is_empty());
}

/// Everything that is logged on this thread.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn no_address_is_shown_or_logged() {
    let log = Log::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    // Only this thread: the test's runtime has no other that logs.
    let _listening = tracing::subscriber::set_default(subscriber);
    tracing::trace!("listening");

    let mut shown = Vec::new();
    for spoil in [
        "",
        "https://audio.example",
        "SegmentTimeline",
        "</MPD>",
        "$Number$",
        "audio/mp4",
        "44100",
    ] {
        let text = if spoil.is_empty() {
            good()
        } else {
            good().replace(spoil, "x")
        };
        let media = dash(&text);
        shown.push(format!("{media:?} {media:#?}"));
    }
    for (encryption, scheme) in [("NONE", "https"), ("NONE", "http"), ("OLD_AES", "https")] {
        let text = format!(
            r#"{{"codecs":"flac","encryptionType":"{encryption}","urls":["{scheme}://part.example/?token={MARKER}"]}}"#
        );
        let end = text.len();
        for end in [end, end - 1, end - 3] {
            shown.push(format!("{:?}", bts(&text[..end])));
        }
    }

    let http = http();
    let mut streams = Vec::new();
    let mut all = failures();
    all.push(("works", Vec::new(), AMPLE, ProviderError::RateLimited));
    for (test, instead, limits, _) in all {
        let folder = Folder::new(&format!("leak-{test}"));
        let stand = Stand::song(FLAC, instead).await;
        let media = stand.pieces("flac");
        streams.push(format!("{:?}", media.stream(None)));
        let answer = save(&http, &media, &folder.target(), limits).await;
        assert_eq!(answer.is_ok(), test == "works", "{test}");
        match answer {
            Ok(_) => {}
            Err(error) => shown.push(format!("{media:?} {error:?} {error}")),
        }
    }
    // Nobody there, and an address the client itself refuses.
    for url in ["http://127.0.0.1:1/part-1?", "http://part-1:x/?"] {
        let folder = Folder::new("leak-nobody");
        let media = Media::Whole {
            url: format!("{url}token={MARKER}"),
            codec: Codec::Flac,
        };
        streams.push(format!("{:?}", media.stream(None)));
        let error = save(&http, &media, &folder.target(), AMPLE)
            .await
            .unwrap_err();
        assert!(matches!(error, ProviderError::Network(_)), "{error:?}");
        shown.push(format!("{media:?} {error:?} {error}"));
    }

    let logged = String::from_utf8_lossy(&log.0.lock().unwrap()).into_owned();
    assert!(logged.contains("listening"), "it does log");
    println!("{} lines logged", logged.lines().count());
    for text in shown.iter().chain([&logged]) {
        for part in [
            MARKER,
            "token=",
            "part-1",
            "part.example",
            "audio.example",
            "init.mp4",
        ] {
            assert!(!text.contains(part), "{part} in {text}");
        }
    }
    // The provider interface shows a stream's address up to the query.
    for text in &streams {
        assert!(!text.contains(MARKER), "{text}");
    }
}
