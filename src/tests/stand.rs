// SPDX-FileCopyrightText: 2026 Azalea224 and azmusic contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A stand-in for Tidal on `127.0.0.1`: its sign-in service and as much
//! of the interface its own applications use as the provider itself asks
//! (who is signed in, how to fetch a song), answering in the shapes
//! another client's source reads them in. It has never been compared with
//! Tidal. The music and the people are made up.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, MutexGuard};

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::client;

/// The code its sign-in page sends the browser on with.
pub(crate) const CODE: &str = "made-up-code-0123";
/// The code it is asked about during a sign-in by code, and the one the
/// user types.
pub(crate) const DEVICE_CODE: &str = "made-up-device-code";
pub(crate) const USER_CODE: &str = "ABCDE";
/// Tidal's number for the one user it knows.
pub(crate) const USER: &str = "4321";
/// What it puts into the address of a song.
pub(crate) const STREAM_TOKEN: &str = "made-up-stream-token";
/// Words of its own, which no error of the provider's may repeat.
pub(crate) const ITS_WORDS: &str = "the stand-in's very own words";
/// A track it knows.
pub(crate) const TRACK: &str = "1001";
/// The track the catalogue's made-up answers are about.
pub(crate) const CATALOGUES_TRACK: &str = "9001";

/// What it answers when asked how to fetch a song.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Playing {
    /// One FLAC file at one address.
    Whole,
    /// One AAC file at one address.
    WholeAac,
    /// A beginning and numbered parts, as a DASH manifest lists them.
    Pieces,
    /// One file, encrypted.
    Protected,
    /// Thirty seconds of the song.
    Preview,
    /// A refusal with this number of Tidal's for why.
    Refused(u64),
    /// An answer with no manifest in it.
    Nothing,
    /// A manifest that is not base64.
    Garbled,
}

/// One request as the stand-in heard it.
#[derive(Clone, Debug)]
pub(crate) struct Asked {
    pub(crate) method: String,
    pub(crate) path: String,
    pub(crate) query: Vec<(String, String)>,
    /// Header names in small letters.
    pub(crate) headers: Vec<(String, String)>,
    pub(crate) body: String,
}

impl Asked {
    pub(crate) fn one(&self, name: &str) -> Option<&str> {
        self.query
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    pub(crate) fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    pub(crate) fn bearer(&self) -> Option<&str> {
        self.header("authorization")?.strip_prefix("Bearer ")
    }

    /// A field of a form body.
    pub(crate) fn field(&self, name: &str) -> Option<String> {
        url::form_urlencoded::parse(self.body.as_bytes())
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.into_owned())
    }

    /// `METHOD /path`.
    pub(crate) fn line(&self) -> String {
        format!("{} {}", self.method, self.path)
    }
}

/// An answer, as it goes over the wire.
#[derive(Clone)]
pub(crate) struct Raw {
    pub(crate) status: u16,
    pub(crate) headers: Vec<(&'static str, String)>,
    pub(crate) body: Vec<u8>,
}

impl Raw {
    pub(crate) fn json(status: u16, body: &Value) -> Self {
        Self {
            status,
            headers: vec![("Content-Type", "application/json".to_owned())],
            body: body.to_string().into_bytes(),
        }
    }

    pub(crate) fn bytes(kind: &str, body: &[u8]) -> Self {
        Self {
            status: 200,
            headers: vec![("Content-Type", kind.to_owned())],
            body: body.to_vec(),
        }
    }

    pub(crate) fn with(mut self, name: &'static str, value: &str) -> Self {
        self.headers.push((name, value.to_owned()));
        self
    }
}

/// What the stand-in knows and has been told.
pub(crate) struct World {
    /// Where it listens: `http://127.0.0.1:<port>`.
    here: String,
    /// Every request, in order.
    pub(crate) asked: Vec<Asked>,
    /// The challenge the sign-in by address was begun with: a code is
    /// only exchanged for the proof key that goes with it.
    pub(crate) challenge: String,
    /// Whether the user has typed the code of a sign-in by code, and what
    /// it says while they have not.
    pub(crate) typed: bool,
    pub(crate) waiting_word: &'static str,
    /// How long it gives a sign-in by code, in seconds.
    pub(crate) code_life: u64,
    /// Whether it offers the sign-in by code at all.
    pub(crate) offers_codes: bool,
    /// How long the tokens it gives say they last, in seconds.
    pub(crate) lifetime: u64,
    /// Whether a refresh token is still taken.
    pub(crate) refuse_refresh: bool,
    /// Whether it names the user in the answer that carries the tokens.
    pub(crate) names_user: bool,
    /// Which application each refresh token was given to, by its id.
    refreshes: HashMap<String, &'static str>,
    /// The access tokens that are taken, and how many were given.
    valid: BTreeSet<String>,
    given: u32,
    pub(crate) playing: Playing,
    /// Whether the best quality is refused outright, with a reason of
    /// Tidal's own, while every other is answered as usual.
    pub(crate) refuses_the_best: bool,
    /// Answers given in place of the usual ones, by `METHOD /path`.
    pub(crate) instead: HashMap<String, Raw>,
}

/// The challenge a proof key answers, worked out apart from the
/// provider's own way of doing it.
fn challenge_of(verifier: &str) -> String {
    openssl::base64::encode_block(&openssl::sha::sha256(verifier.as_bytes()))
        .trim_end_matches('=')
        .replace('+', "-")
        .replace('/', "_")
}

fn refusal(status: u16, word: &str) -> Raw {
    // With words of its own, and the request repeated, as a server's
    // refusal may.
    Raw::json(
        status,
        &json!({ "status": status, "error": word, "sub_status": 1002,
            "error_description": format!("{ITS_WORDS}: {CODE} {DEVICE_CODE}") }),
    )
}

fn no(status: u16, reason: u64) -> Raw {
    Raw::json(
        status,
        &json!({ "status": status, "subStatus": reason, "userMessage": ITS_WORDS }),
    )
}

impl World {
    fn new(here: String) -> Self {
        Self {
            here,
            asked: Vec::new(),
            challenge: String::new(),
            typed: false,
            waiting_word: "authorization_pending",
            code_life: 300,
            offers_codes: true,
            lifetime: 86_400,
            refuse_refresh: false,
            names_user: true,
            refreshes: HashMap::new(),
            valid: BTreeSet::new(),
            given: 0,
            playing: Playing::Whole,
            refuses_the_best: false,
            instead: HashMap::new(),
        }
    }

    /// Stops taking every access token it gave.
    pub(crate) fn revoke(&mut self) {
        self.valid.clear();
    }

    /// The requests made since `from`, as `METHOD /path`.
    pub(crate) fn lines(&self, from: usize) -> Vec<String> {
        self.asked[from..].iter().map(Asked::line).collect()
    }

    /// The last request to `path`.
    pub(crate) fn last(&self, path: &str) -> Asked {
        self.asked
            .iter()
            .rev()
            .find(|asked| asked.path == path)
            .cloned()
            .unwrap_or_else(|| panic!("nothing asked {path}"))
    }

    /// Where a song's audio is, with the token such an address carries.
    pub(crate) fn song(&self, name: &str) -> String {
        format!("{}/audio/{name}?token={STREAM_TOKEN}", self.here)
    }

    fn tokens(&mut self, application: &'static str) -> Raw {
        self.given += 1;
        let access = format!("made-up-access-{}", self.given);
        let refresh = format!("made-up-refresh-{}", self.given);
        self.valid.insert(access.clone());
        self.refreshes.insert(refresh.clone(), application);
        let mut answer = json!({ "access_token": access, "refresh_token": refresh,
            "expires_in": self.lifetime, "token_type": "Bearer" });
        if self.names_user {
            answer["user_id"] = json!(4321);
        }
        Raw::json(200, &answer)
    }

    fn token(&mut self, asked: &Asked) -> Raw {
        let field = |name: &str| asked.field(name).unwrap_or_default();
        match field("grant_type").as_str() {
            "authorization_code" => {
                let proven = challenge_of(&field("code_verifier"));
                let right = field("client_id") == client::BY_ADDRESS.id
                    && field("code") == CODE
                    && field("redirect_uri") == "https://tidal.com/android/login/auth"
                    && field("scope") == "r_usr+w_usr+w_sub"
                    && field("client_unique_key").len() == 16
                    && !self.challenge.is_empty()
                    && proven == self.challenge;
                if right {
                    self.tokens(client::BY_ADDRESS.id)
                } else {
                    refusal(400, "invalid_grant")
                }
            }
            "urn:ietf:params:oauth:grant-type:device_code" => {
                let right = field("client_id") == client::BY_CODE.id
                    && field("client_secret") == client::BY_CODE.secret
                    && field("device_code") == DEVICE_CODE
                    && field("scope") == "r_usr w_usr w_sub";
                if !right {
                    refusal(400, "invalid_grant")
                } else if self.typed {
                    self.tokens(client::BY_CODE.id)
                } else {
                    refusal(400, self.waiting_word)
                }
            }
            "refresh_token" => {
                let given_to = self.refreshes.get(&field("refresh_token")).copied();
                let secret = if given_to == Some(client::BY_CODE.id) {
                    client::BY_CODE.secret
                } else {
                    client::BY_ADDRESS.secret
                };
                let right = given_to == Some(field("client_id").as_str())
                    && field("client_secret") == secret
                    && field("scope") == "r_usr w_usr w_sub";
                match given_to {
                    Some(application) if right && !self.refuse_refresh => {
                        // As Tidal is read to: a new access token, and
                        // the refresh token stays the one it was.
                        self.given += 1;
                        let access = format!("made-up-access-{}", self.given);
                        self.valid.insert(access.clone());
                        let _ = application;
                        Raw::json(
                            200,
                            &json!({ "access_token": access, "expires_in": self.lifetime,
                                "token_type": "Bearer", "user_id": 4321 }),
                        )
                    }
                    _ => refusal(400, "invalid_grant"),
                }
            }
            _ => refusal(400, "unsupported_grant_type"),
        }
    }

    fn how_to_fetch(&self, number: &str) -> Raw {
        if number != TRACK && number != CATALOGUES_TRACK {
            return no(404, 2001);
        }
        let whole = |kind: &str, codecs: &str, name: &str, encryption: &str| {
            let manifest = json!({ "mimeType": kind, "codecs": codecs,
                "encryptionType": encryption, "urls": [self.song(name)] });
            ("application/vnd.tidal.bts", manifest.to_string())
        };
        let (mime, manifest, presented) = match self.playing {
            Playing::Whole => {
                let (mime, manifest) = whole("audio/flac", "flac", "1001.flac", "NONE");
                (mime, manifest, "FULL")
            }
            Playing::WholeAac => {
                let (mime, manifest) = whole("audio/mp4", "mp4a.40.2", "1001.m4a", "NONE");
                (mime, manifest, "FULL")
            }
            Playing::Protected => {
                let (mime, manifest) = whole("audio/flac", "flac", "1001.flac", "OLD_AES");
                (mime, manifest, "FULL")
            }
            Playing::Preview => {
                let (mime, manifest) = whole("audio/mp4", "mp4a.40.2", "1001.m4a", "NONE");
                (mime, manifest, "PREVIEW")
            }
            Playing::Pieces => {
                let manifest = format!(
                    r#"<?xml version="1.0" encoding="UTF-8"?>
<MPD xmlns="urn:mpeg:dash:schema:mpd:2011" profiles="urn:mpeg:dash:profile:isoff-main:2011" type="static" minBufferTime="PT3.993S" mediaPresentationDuration="PT8S">
 <Period id="0">
  <AdaptationSet id="0" contentType="audio" mimeType="audio/mp4" segmentAlignment="true">
   <Representation id="0" codecs="flac" bandwidth="1000000" audioSamplingRate="44100">
    <SegmentTemplate timescale="44100" initialization="{init}" media="{part}" startNumber="1">
     <SegmentTimeline>
      <S d="176400" r="1"/>
     </SegmentTimeline>
    </SegmentTemplate>
   </Representation>
  </AdaptationSet>
 </Period>
</MPD>"#,
                    init = self.song("0.mp4").replace('&', "&amp;"),
                    part = self.song("$Number$.mp4").replace('&', "&amp;"),
                );
                ("application/dash+xml", manifest, "FULL")
            }
            Playing::Refused(reason) => return no(401, reason),
            Playing::Nothing => {
                return Raw::json(
                    200,
                    &json!({ "trackId": 1001, "assetPresentation": "FULL" }),
                );
            }
            Playing::Garbled => {
                return Raw::json(
                    200,
                    &json!({ "trackId": 1001, "assetPresentation": "FULL",
                        "manifestMimeType": "application/vnd.tidal.bts",
                        "manifest": "not base64 at all!" }),
                );
            }
        };
        let mut answer = json!({ "trackId": 1001, "assetPresentation": presented,
            "audioMode": "STEREO", "audioQuality": "LOSSLESS",
            "manifestMimeType": mime,
            "manifest": openssl::base64::encode_block(manifest.as_bytes()),
            "bitDepth": 16, "sampleRate": 44100 });
        if presented != "FULL" {
            answer["previewReason"] = json!("FULL_REQUIRES_SUBSCRIPTION");
        }
        Raw::json(200, &answer)
    }

    fn answer(&mut self, asked: &Asked) -> Raw {
        let path = asked.path.as_str();
        // What needs no sign-in: the sign-in itself, pictures and audio.
        match (asked.method.as_str(), path) {
            ("POST", "/oauth2/device_authorization") => {
                let right = asked.field("client_id").as_deref() == Some(client::BY_CODE.id)
                    && asked.field("client_secret").as_deref() == Some(client::BY_CODE.secret)
                    && asked.field("scope").as_deref() == Some("r_usr w_usr w_sub");
                if !right || !self.offers_codes {
                    return refusal(400, "invalid_client");
                }
                return Raw::json(
                    200,
                    &json!({ "deviceCode": DEVICE_CODE, "userCode": USER_CODE,
                        "verificationUri": "link.tidal.com",
                        "verificationUriComplete": format!("link.tidal.com/{USER_CODE}"),
                        "expiresIn": self.code_life, "interval": 2 }),
                );
            }
            ("POST", "/oauth2/token") => {
                if let Some(instead) = self.instead.get("POST /oauth2/token") {
                    return instead.clone();
                }
                return self.token(asked);
            }
            ("GET", "/pictures/cover.jpg") => {
                return Raw::bytes("image/jpeg", &[0xFF, 0xD8, 0xFF, 0xE0, 1, 2, 3, 4]);
            }
            ("GET", "/pictures/cover.png") => {
                return Raw::bytes("image/png", b"\x89PNG\r\n\x1a\nmade up");
            }
            ("GET", "/pictures/words.jpg") => {
                return Raw::bytes("image/jpeg", ITS_WORDS.as_bytes());
            }
            ("GET", audio) if audio.starts_with("/audio/") => {
                if asked.one("token") != Some(STREAM_TOKEN) {
                    return no(403, 0);
                }
                // Not music: only what such a file begins with.
                let body: &[u8] = if audio.ends_with(".flac") {
                    b"fLaC\0\0\0\x22made-up audio"
                } else {
                    b"\0\0\0\x18ftypmp42made-up audio"
                };
                return Raw::bytes("application/octet-stream", body);
            }
            _ => {}
        }
        let Some(rest) = path.strip_prefix("/v1") else {
            return no(404, 2001);
        };
        if !asked
            .bearer()
            .is_some_and(|token| self.valid.contains(token))
        {
            return no(401, 11003);
        }
        if let Some(instead) = self.instead.get(&asked.line()) {
            return instead.clone();
        }
        let parts: Vec<&str> = rest.split('/').filter(|part| !part.is_empty()).collect();
        match (asked.method.as_str(), parts.as_slice()) {
            ("GET", ["sessions"]) => Raw::json(
                200,
                &json!({ "sessionId": "made-up-session", "userId": 4321, "countryCode": "NO",
                    "channelId": 1, "partnerId": 1 }),
            ),
            ("GET", ["users", USER]) => Raw::json(
                200,
                &json!({ "id": 4321, "username": "made.up@example.invalid",
                    "profileName": "Made Up", "firstName": "Ma", "lastName": "De",
                    "countryCode": "NO" }),
            ),
            ("GET", ["users", USER, "subscription"]) => Raw::json(
                200,
                &json!({ "status": "ACTIVE", "subscription": { "type": "HIFI" },
                    "highestSoundQuality": "LOSSLESS", "premiumAccess": true }),
            ),
            ("GET", ["tracks", _, "playbackinfopostpaywall"])
                if self.refuses_the_best
                    && asked.one("audioquality") == Some("HI_RES_LOSSLESS") =>
            {
                no(401, 4005)
            }
            ("GET", ["tracks", number, "playbackinfopostpaywall"]) => self.how_to_fetch(number),
            // Something to read, to change and to delete, for the tests
            // of asking itself.
            ("GET", ["things"]) => {
                Raw::json(200, &json!({ "items": [1, 2, 3] })).with("ETag", "\"made-up-tag\"")
            }
            ("POST" | "PUT", ["things"]) => Raw::json(200, &json!({ "taken": true })),
            ("DELETE", ["things", _]) => Raw {
                status: 204,
                headers: Vec::new(),
                body: Vec::new(),
            },
            ("GET", parts) => catalogue(parts, asked).unwrap_or_else(|| no(404, 2001)),
            _ => no(404, 2001),
        }
    }
}

/// What the catalogue asks for, answered out of the catalogue's own
/// made-up answers (`src/fixtures/catalogue`), whichever id was asked
/// about: enough for the rules every provider is held to, which open
/// what a search found. `None` where there is no such answer, as on a
/// tree whose catalogue is not written yet and asks nothing.
fn catalogue(parts: &[&str], asked: &Asked) -> Option<Raw> {
    let name = match parts {
        ["search"] => "search",
        ["pages", "home"] => "home",
        ["pages", "mix"] => "mix_page",
        ["mixes", _, "items"] => "mix_items",
        ["tracks", _] => "track",
        ["tracks", _, "lyrics"] => "lyrics",
        ["albums", _] => "album",
        ["albums", _, "tracks"] => "album_tracks",
        ["artists", _] => "artist",
        ["artists", _, "toptracks"] => "artist_top_tracks",
        ["artists", _, "albums"] if asked.one("filter") == Some("EPSANDSINGLES") => {
            "artist_singles"
        }
        ["artists", _, "albums"] => "artist_albums",
        ["playlists", _] => "playlist",
        ["playlists", _, "items"] => "playlist_items",
        _ => return None,
    };
    let file = format!(
        "{}/src/fixtures/catalogue/{name}.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let mut answer: Value = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
    // The one thing asked about by its id says that it is that one.
    if let [_, id] = parts {
        if answer.get("uuid").is_some() {
            answer["uuid"] = json!(id);
        } else if let Ok(number) = id.parse::<u64>() {
            answer["id"] = json!(number);
        }
    }
    Some(Raw::json(200, &answer).with("ETag", "\"made-up-tag\""))
}

/// The stand-in, listening.
pub(crate) struct Stand {
    port: u16,
    world: Arc<Mutex<World>>,
}

impl Stand {
    pub(crate) async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
        let port = listener.local_addr().expect("an address").port();
        let world = Arc::new(Mutex::new(World::new(format!("http://127.0.0.1:{port}"))));
        tokio::spawn({
            let world = world.clone();
            async move {
                while let Ok((stream, _)) = listener.accept().await {
                    tokio::spawn(serve(stream, world.clone()));
                }
            }
        });
        Self { port, world }
    }

    pub(crate) fn world(&self) -> MutexGuard<'_, World> {
        self.world.lock().expect("lock")
    }

    pub(crate) fn here(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    pub(crate) fn places(&self) -> crate::Places {
        let here = self.here();
        crate::Places {
            auth: format!("{here}/oauth2"),
            api: format!("{here}/v1"),
            pictures: Some(format!("{here}/pictures/")),
        }
    }
}

async fn serve(mut stream: TcpStream, world: Arc<Mutex<World>>) {
    let mut request = Vec::new();
    let mut buffer = [0u8; 4096];
    let head_end = loop {
        if let Some(at) = request.windows(4).position(|window| window == b"\r\n\r\n") {
            break at + 4;
        }
        match stream.read(&mut buffer).await {
            Ok(0) | Err(_) => return,
            Ok(read) => request.extend_from_slice(&buffer[..read]),
        }
    };
    let head = String::from_utf8_lossy(&request[..head_end]).into_owned();
    let headers: Vec<(String, String)> = head
        .lines()
        .skip(1)
        .filter_map(|line| {
            let (key, value) = line.split_once(':')?;
            Some((key.trim().to_ascii_lowercase(), value.trim().to_owned()))
        })
        .collect();
    let length: usize = headers
        .iter()
        .find(|(key, _)| key == "content-length")
        .and_then(|(_, length)| length.parse().ok())
        .unwrap_or(0);
    while request.len() < head_end + length {
        match stream.read(&mut buffer).await {
            Ok(0) | Err(_) => return,
            Ok(read) => request.extend_from_slice(&buffer[..read]),
        }
    }
    let mut line = head.lines().next().unwrap_or_default().split(' ');
    let method = line.next().unwrap_or_default().to_owned();
    let target = line.next().unwrap_or("/");
    let url = url::Url::parse(&format!("http://stand{target}")).expect("a target");
    let asked = Asked {
        method,
        path: url.path().to_owned(),
        query: url.query_pairs().into_owned().collect(),
        headers,
        body: String::from_utf8_lossy(&request[head_end..]).into_owned(),
    };
    let answer = {
        let mut world = world.lock().expect("lock");
        world.asked.push(asked.clone());
        world.answer(&asked)
    };
    let mut head = format!(
        "HTTP/1.1 {} X\r\nContent-Length: {}\r\nConnection: close\r\n",
        answer.status,
        answer.body.len()
    );
    for (name, value) in &answer.headers {
        head += &format!("{name}: {value}\r\n");
    }
    head += "\r\n";
    let _ = stream.write_all(head.as_bytes()).await;
    let _ = stream.write_all(&answer.body).await;
    let _ = stream.shutdown().await;
}
