// SPDX-FileCopyrightText: 2026 Azalea224 and azmusic contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Tidal for azmusic, as one of Tidal's own applications.
//!
//! Tidal is a subscription streaming service. This crate is a music
//! source for azmusic that is installed apart from it (an add-on source,
//! azmusic's decision record 14): it signs in to Tidal, reads the
//! catalogue and what is the user's in it, and hands azmusic's own engine
//! the songs to play and to save.
//!
//! # Whose name it asks in, and what that risks
//!
//! Not its own. It signs in with the ids of two applications that are
//! Tidal's (`client.rs`), as other clients that are not Tidal's carry
//! them, and asks the interface those applications use
//! (`api.tidal.com/v1`), which Tidal has published to nobody. Tidal gave
//! this project neither the ids nor leave to use that interface. **Doing
//! so is against Tidal's terms of use.** Tidal can stop taking the ids on
//! any day, change the interface without a word, and close the account of
//! whoever signs in this way. The user is told so before the source is
//! switched on, and that is why this is no part of azmusic.
//!
//! # What it does not do
//!
//! It gets around no copy protection, and never will. A song Tidal hands
//! out encrypted is refused as it stands ([`ProviderError::Unplayable`],
//! by `media.rs`): nothing here holds a key, asks for one or decrypts
//! anything. It plays and saves only what Tidal gives this sign-in in the
//! clear, in full. A preview is refused as well.
//!
//! # Signing in
//!
//! Two ways, offered in this order:
//!
//! - **By an address copied back** ([`SignInMethod::PastedLink`]): a page
//!   of Tidal's to sign in on, which ends at an address of Tidal's own
//!   application that the user copies out of the browser and pastes
//!   ([`Credentials::Address`]). Said to be given every quality the
//!   subscription has.
//! - **By a short code** ([`SignInMethod::Link`]): a page and a code to
//!   type there, then [`Credentials::Link`], which waits. Said to be
//!   given AAC at most.
//!
//! The first begins with [`Provider::sign_in_page`], the second with
//! [`Provider::sign_in_link`]. Beginning either gives up the other.
//!
//! What is kept of a sign-in is one secret in the [`SecretStore`] the
//! provider is given: the tokens, when they run out, Tidal's number for
//! the user, their country and which of the two ways it was. The access
//! token is renewed shortly before it runs out and once when Tidal
//! answers 401; a renewal Tidal refuses is
//! [`ProviderError::AuthExpired`]. Signed out, nothing at all is asked.
//!
//! # None of it has met Tidal
//!
//! This project has no Tidal account. Every address, parameter and answer
//! here was read out of another client's source (SONE,
//! `github.com/lullabyX/sone`, for the facts alone: none of its code is
//! here), and every answer the tests read comes from a stand-in on
//! `127.0.0.1` written from the same reading, with made-up music and
//! people. Not one request has been made to Tidal. Expect the first real
//! sign-in to find what the reading did not: above all whether Tidal
//! hands a `state` back, what its refusals look like, and whether the two
//! sign-ins are really given what they are said to be given.

mod api;
mod ask;
mod catalogue;
mod client;
mod http;
mod media;
mod signin;
mod tokens;

#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use azmusic_model::{
    Album, AlbumId, Artist, ArtistId, Item, LikeStatus, Lyrics, Page, Playlist, PlaylistId,
    ProviderId, SearchQuery, SearchResults, Track, TrackId,
};
use azmusic_provider::{
    Account, AudioQuality, AuthState, Capabilities, Capability, Credentials, LibrarySection,
    LinkSignIn, LinkTarget, NewPlaylist, Playback, Provider, ProviderError, ResolveOptions, Result,
    SaveTarget, SavedFile, SecretStore, SignInMethod,
};
use tokio::sync::watch;
use tokio::time::Instant;

use api::Api;
pub use api::Places;
use ask::Ask;
use media::{Codec, Limits, Media};
use signin::{ByAddress, ByCode, Way};
use tokens::{Denied, Granted};

/// The provider's id, which prefixes every id it produces and names its
/// sign-in in the secret store.
pub const PROVIDER_ID: &str = "tidal";

/// What azmusic is told of this source that the provider interface only
/// answers as functions: where a track's page is, and which addresses
/// are Tidal's pages. The same as `source.toml` says, which stands until
/// the program has said it itself.
#[must_use]
pub fn about() -> azmusic_provider_remote::About {
    use azmusic_provider_remote::{LinkKind, LinkPattern};
    let kinds = [
        ("track", LinkKind::Track),
        ("album", LinkKind::Album),
        ("artist", LinkKind::Artist),
        ("playlist", LinkKind::Playlist),
    ];
    let places = [
        ("tidal.com", "/browse/"),
        ("tidal.com", "/"),
        ("www.tidal.com", "/browse/"),
        ("listen.tidal.com", "/"),
    ];
    let links = places
        .iter()
        .flat_map(|(host, before)| {
            kinds.iter().map(move |(word, kind)| LinkPattern {
                host: (*host).to_owned(),
                path: format!("{before}{word}/"),
                kind: *kind,
            })
        })
        .collect();
    azmusic_provider_remote::About {
        track_url: Some(catalogue::TRACK_URL.to_owned()),
        links,
    }
}

/// How much longer Tidal is left alone between two questions about a
/// sign-in by code each time it says they come too fast.
const SLOWER: Duration = Duration::from_secs(5);
/// What saving one song may take.
const SAVE_LIMITS: Limits = Limits {
    time: Duration::from_secs(10 * 60),
    size: 1024 * 1024 * 1024,
};
/// The cover that is saved with a song: the smallest that is at least
/// this wide, and the most it may weigh.
const COVER_SIDE: u32 = 640;
const MOST_COVER: usize = 8 * 1024 * 1024;

const NOTHING_BEGUN: &str = "there is no Tidal sign-in to finish: begin one first";
const GIVEN_UP: &str = "this Tidal sign-in was given up before it was finished";
const RAN_OUT: &str = "the Tidal sign-in was not finished in time: begin it again";
const ENDS_AT_AN_ADDRESS: &str = "the Tidal sign-in that was begun ends at an address to copy \
     back, not at a code";
const ENDS_AT_A_CODE: &str = "the Tidal sign-in that was begun is the one by a code: type the \
     code on Tidal's page, or begin the other sign-in";
const ONLY_ON_ITS_PAGE: &str = "Tidal is signed in to on a page of its own: open the sign-in page";
const PREVIEW: &str = "Tidal gives this sign-in only a preview of this song, not the whole of it";
const NOT_A_TRACK: &str = "that is no song of Tidal's";
const LESS_BY_CODE: &str = "It was asked for without loss, and Tidal sent lossy audio. Tidal is \
     said to give the sign-in by a short code nothing better: sign out of Tidal and sign in the \
     other way, by the address copied back, to be given songs without loss.";
const LESS: &str = "It was asked for without loss, and Tidal sent lossy audio: it gives nothing \
     better for this song, or to this sign-in.";

fn other(words: &str) -> ProviderError {
    ProviderError::Other(words.to_owned())
}

/// A sign-in that has begun and is not finished.
#[derive(Debug)]
enum Pending {
    ByAddress(ByAddress),
    ByCode(ByCode),
}

impl Pending {
    fn way(&self) -> Way {
        match self {
            Self::ByAddress(_) => Way::Address,
            Self::ByCode(_) => Way::Code,
        }
    }
}

/// Tidal.
pub struct TidalProvider {
    id: ProviderId,
    api: Api,
    /// The sign-in that has begun. The count of sign-ins begun
    /// (`begun`) is only changed with this lock held.
    pending: Mutex<Option<Pending>>,
    /// Counts the sign-ins begun, so that one being waited on hears of
    /// the next.
    begun: watch::Sender<u64>,
    /// How often Tidal is asked about a sign-in by code, in place of
    /// what Tidal says: a test's pace.
    pace: Option<Duration>,
}

impl std::fmt::Debug for TidalProvider {
    /// Where Tidal is, and nothing of who is signed in.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TidalProvider")
            .field("api", &self.api)
            .finish_non_exhaustive()
    }
}

impl TidalProvider {
    /// Tidal, with its sign-in kept in `secrets`.
    pub fn new(secrets: Arc<dyn SecretStore>) -> Self {
        Self::at(secrets, Places::default())
    }

    /// The same with Tidal somewhere else: for a test's stand-in.
    pub fn at(secrets: Arc<dyn SecretStore>, places: Places) -> Self {
        Self {
            id: ProviderId::new(PROVIDER_ID).expect("a static id is valid"),
            api: Api::new(secrets, places),
            pending: Mutex::new(None),
            begun: watch::Sender::new(0),
            pace: None,
        }
    }

    /// Asks about a sign-in by code this often, whatever Tidal says.
    #[cfg(test)]
    pub(crate) fn with_pace(mut self, pace: Duration) -> Self {
        self.pace = Some(pace);
        self
    }

    fn pending(&self) -> std::sync::MutexGuard<'_, Option<Pending>> {
        self.pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Gives up whatever sign-in was begun, and says which round the
    /// next one is.
    fn give_up(&self) -> u64 {
        let mut pending = self.pending();
        *pending = None;
        self.begun.send_modify(|begun| *begun += 1);
        *self.begun.borrow()
    }

    /// Makes a sign-in the one that is waited for, unless another was
    /// begun while this one was being prepared.
    fn wait_for(&self, begun: Pending, round: u64) -> Result<()> {
        let mut pending = self.pending();
        if *self.begun.borrow() != round {
            return Err(other(GIVEN_UP));
        }
        tracing::debug!(way = ?begun.way(), "a Tidal sign-in has begun");
        *pending = Some(begun);
        Ok(())
    }

    /// Takes the tokens of a sign-in that Tidal has just finished, unless
    /// another was begun meanwhile.
    async fn finish(&self, granted: Granted, way: Way, round: u64) -> Result<Account> {
        let kept = self.api.whose(granted, way).await?;
        {
            let mut pending = self.pending();
            if *self.begun.borrow() != round {
                return Err(other(GIVEN_UP));
            }
            *pending = None;
        }
        let account = self.api.adopt(kept).await;
        tracing::info!(?way, "signed in to Tidal");
        Ok(account)
    }

    /// Finishes the sign-in by address with what the user pasted. A paste
    /// that will not do leaves the sign-in as it was, to be pasted again.
    async fn finish_by_address(&self, pasted: &str) -> Result<Account> {
        let (form, round) = {
            let pending = self.pending();
            let form = match &*pending {
                Some(Pending::ByAddress(begun)) if begun.deadline > Instant::now() => {
                    begun.exchange(&begun.code_in(pasted)?)
                }
                Some(Pending::ByAddress(_)) => return Err(other(RAN_OUT)),
                Some(Pending::ByCode(_)) => return Err(other(ENDS_AT_A_CODE)),
                None => return Err(other(NOTHING_BEGUN)),
            };
            (form, *self.begun.borrow())
        };
        let form: Vec<(&str, &str)> = form
            .iter()
            .map(|(name, value)| (*name, value.as_str()))
            .collect();
        let granted = match tokens::ask(self.api.http()?, &self.api.token_url(), &form).await {
            Ok(granted) => granted,
            Err(Denied::Refused(why)) => {
                return Err(ProviderError::Other(format!(
                    "Tidal did not accept the sign-in ({why}). Open the sign-in page again and \
                     paste the address that one ends at."
                )));
            }
            Err(Denied::Failed(error)) => return Err(error),
        };
        self.finish(granted, Way::Address, round).await
    }

    /// Finishes the sign-in by code: asks Tidal every few seconds whether
    /// the code has been typed, until it has, Tidal gives up on it, or
    /// another sign-in is begun.
    async fn finish_by_code(&self) -> Result<Account> {
        let (begun, mut newer) = {
            let mut pending = self.pending();
            match pending.take() {
                Some(Pending::ByCode(begun)) => (begun, self.begun.subscribe()),
                waits @ Some(Pending::ByAddress(_)) => {
                    *pending = waits;
                    return Err(other(ENDS_AT_AN_ADDRESS));
                }
                None => return Err(other(NOTHING_BEGUN)),
            }
        };
        let round = *newer.borrow_and_update();
        let http = self.api.http()?;
        let token_url = self.api.token_url();
        let mut every = self.pace.unwrap_or(begun.every);
        let granted = loop {
            tokio::select! {
                _ = newer.changed() => return Err(other(GIVEN_UP)),
                () = tokio::time::sleep_until(begun.deadline) => return Err(other(RAN_OUT)),
                () = tokio::time::sleep(every) => {}
            }
            match tokens::ask(http, &token_url, &begun.poll()).await {
                Ok(granted) => break granted,
                Err(Denied::Refused(why)) => match why.as_str() {
                    "authorization_pending" => {}
                    "slow_down" => every += SLOWER,
                    "expired_token" => return Err(other(RAN_OUT)),
                    _ => {
                        return Err(ProviderError::Other(format!(
                            "Tidal did not sign you in ({why})"
                        )));
                    }
                },
                // Tidal out of reach for a moment is no reason to give up
                // on a wait of minutes.
                Err(Denied::Failed(error)) if error.is_transient() => {
                    tracing::debug!(%error, "Tidal could not be asked about the sign-in");
                    if error == ProviderError::RateLimited {
                        every += SLOWER;
                    }
                }
                Err(Denied::Failed(error)) => return Err(error),
            }
        };
        self.finish(granted, Way::Code, round).await
    }

    /// Tidal's number for a track of this provider's: digits, and
    /// nothing else is ever put into a path.
    fn number<'a>(&self, track: &'a TrackId) -> Result<&'a str> {
        if track.provider() == &self.id && tokens::is_number(track.raw()) {
            Ok(track.raw())
        } else {
            Err(ProviderError::NotFound(NOT_A_TRACK.to_owned()))
        }
    }

    /// Fails unless the catalogue answers `capability` and someone is
    /// signed in. Asks Tidal nothing.
    async fn ready(&self, capability: Capability) -> Result<()> {
        if !catalogue::capabilities().contains(&capability) {
            return Err(ProviderError::Unsupported(capability));
        }
        self.api.signed_in().await
    }

    /// Asks Tidal how to fetch a song at a quality, and reads the answer.
    ///
    /// *High* is the best Tidal has for the song: FLAC of up to 24 bits
    /// and 192 kHz where the song and the subscription have it, which
    /// Tidal answers with what it gives when that is less. Until
    /// 2026-12-26 it asked for FLAC as on a CD, and that is what a member
    /// with the better tier then got. Should Tidal refuse the first wish
    /// outright, or answer it with something that cannot be read, the
    /// song is asked for once more as on a CD.
    async fn media_of(&self, number: &str, quality: AudioQuality) -> Result<Media> {
        let wishes: &[&str] = match quality {
            AudioQuality::Low => &["LOW"],
            AudioQuality::Normal => &["HIGH"],
            AudioQuality::High => &["HI_RES_LOSSLESS", "LOSSLESS"],
        };
        let mut wishes = wishes.iter().peekable();
        loop {
            // The slice is never empty.
            let Some(wished) = wishes.next() else {
                return Err(ProviderError::Incompatible(
                    "no quality to ask Tidal for".into(),
                ));
            };
            match self.media_at(number, wished).await {
                // Trouble that is not about this wish is not asked about
                // twice: the sign-in, the network, Tidal asking to wait.
                Err(
                    error @ (ProviderError::AuthExpired
                    | ProviderError::AuthRequired
                    | ProviderError::RateLimited
                    | ProviderError::Network(_)),
                ) => return Err(error),
                Err(_) if wishes.peek().is_some() => {
                    tracing::debug!(wished, "Tidal gave nothing usable for that wish");
                }
                answered => return answered,
            }
        }
    }

    /// Asks Tidal how to fetch a song, in Tidal's own word for a quality.
    async fn media_at(&self, number: &str, wished: &str) -> Result<Media> {
        let answer = self
            .api
            .get(
                &format!("/tracks/{number}/playbackinfopostpaywall"),
                &[
                    ("audioquality", wished),
                    ("playbackmode", "STREAM"),
                    ("assetpresentation", "FULL"),
                ],
            )
            .await?;
        if let Some(presented) = answer["assetPresentation"].as_str()
            && !presented.eq_ignore_ascii_case("FULL")
        {
            return Err(ProviderError::Unplayable(PREVIEW.to_owned()));
        }
        let unreadable = || {
            ProviderError::Incompatible("Tidal's answer did not say how to fetch the song".into())
        };
        let mime = answer["manifestMimeType"].as_str().ok_or_else(unreadable)?;
        let manifest: String = answer["manifest"]
            .as_str()
            .ok_or_else(unreadable)?
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        let manifest = openssl::base64::decode_block(&manifest).map_err(|_| unreadable())?;
        let media = media::read_manifest(mime, &manifest)?;
        // What came, and never where from: the addresses carry tokens.
        let given: String = answer["audioQuality"]
            .as_str()
            .unwrap_or_default()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
            .take(24)
            .collect();
        tracing::debug!(
            wished,
            given,
            bits = answer["bitDepth"].as_u64(),
            rate = answer["sampleRate"].as_u64(),
            codec = ?media.codec(),
            "Tidal said how to fetch a song"
        );
        Ok(media)
    }

    /// Whether a cover may be fetched from `address`: a page of Tidal's
    /// over `https`, or wherever a test keeps its pictures.
    fn is_picture(&self, address: &str) -> bool {
        if let Some(pictures) = &self.api.places().pictures
            && address.starts_with(pictures.as_str())
        {
            return true;
        }
        url::Url::parse(address).is_ok_and(|url| {
            url.scheme() == "https"
                && url
                    .host_str()
                    .is_some_and(|host| host == "tidal.com" || host.ends_with(".tidal.com"))
        })
    }

    /// Fetches a track's cover to go with its saved audio. `None` for
    /// whatever goes wrong: a song without its cover is still saved.
    async fn cover(&self, track: &Track, target: &SaveTarget) -> Option<PathBuf> {
        let address = track.artwork.best_for(COVER_SIDE)?.url.as_str();
        if !self.is_picture(address) {
            return None;
        }
        // With no token: a picture is the same for everyone.
        let response = self.api.http().ok()?.get(address).send().await.ok()?;
        if !response.status().is_success() {
            return None;
        }
        let picture = http::read(response, MOST_COVER).await.ok()?;
        let ending = if picture.starts_with(&[0xFF, 0xD8, 0xFF]) {
            "jpg"
        } else if picture.starts_with(b"\x89PNG\r\n\x1a\n") {
            "png"
        } else {
            return None;
        };
        let place = target.cover(ending)?;
        put(picture, target.scratch(), &place)
            .await
            .then_some(place)
    }
}

/// Writes `bytes` as the file `place`, whole or not at all: beside it
/// first, at `scratch`, where nothing may be yet. Whether it is there.
async fn put(bytes: Vec<u8>, scratch: PathBuf, place: &std::path::Path) -> bool {
    use tokio::io::AsyncWriteExt;
    let opened = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&scratch)
        .await;
    let Ok(mut file) = opened else {
        return false;
    };
    // Ours from here on, and gone again unless it is moved to its place.
    let unfinished = Unfinished(vec![scratch]);
    if file.write_all(&bytes).await.is_err() || file.flush().await.is_err() {
        return false;
    }
    drop(file);
    tokio::fs::rename(&unfinished.0[0], place).await.is_ok()
}

/// Files that are removed again unless the save they belong to is
/// finished: also when it is dropped half-way.
struct Unfinished(Vec<PathBuf>);

impl Unfinished {
    fn finished(mut self) {
        self.0.clear();
    }
}

impl Drop for Unfinished {
    fn drop(&mut self) {
        for file in &self.0 {
            let _ = std::fs::remove_file(file);
        }
    }
}

/// Whether `raw` could be an id of Tidal's: a number, or the letters,
/// digits and dashes a playlist is named with. Nothing else is taken out
/// of a link.
fn is_id(raw: &str) -> bool {
    (1..=64).contains(&raw.len()) && raw.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

#[async_trait]
impl Provider for TidalProvider {
    fn id(&self) -> &ProviderId {
        &self.id
    }

    fn display_name(&self) -> &str {
        "Tidal"
    }

    fn capabilities(&self) -> Capabilities {
        catalogue::capabilities()
            .into_iter()
            .chain([Capability::Auth, Capability::Saving])
            .collect()
    }

    /// `tidal.com/browse/track/1`, `tidal.com/album/2`,
    /// `listen.tidal.com/playlist/<id>` and the like.
    fn link_target(&self, url: &str) -> Option<LinkTarget> {
        let url = url::Url::parse(url).ok()?;
        if !matches!(url.scheme(), "https" | "http")
            || !matches!(
                url.host_str()?,
                "tidal.com" | "www.tidal.com" | "listen.tidal.com"
            )
        {
            return None;
        }
        let mut parts = url.path_segments()?.filter(|part| !part.is_empty());
        let mut kind = parts.next()?;
        if kind == "browse" {
            kind = parts.next()?;
        }
        let raw = parts.next().filter(|raw| is_id(raw))?;
        let id = self.id.clone();
        let numbered = tokens::is_number(raw);
        match kind {
            "track" if numbered => TrackId::new(id, raw).ok().map(LinkTarget::Track),
            "album" if numbered => AlbumId::new(id, raw).ok().map(LinkTarget::Album),
            "artist" if numbered => ArtistId::new(id, raw).ok().map(LinkTarget::Artist),
            "playlist" => PlaylistId::new(id, raw).ok().map(LinkTarget::Playlist),
            _ => None,
        }
    }

    fn track_url(&self, track: &TrackId) -> Option<String> {
        let number = self.number(track).ok()?;
        Some(catalogue::TRACK_URL.replace("{id}", number))
    }

    async fn playback(&self, track: &TrackId, options: &ResolveOptions) -> Result<Playback> {
        let number = self.number(track)?;
        let media = self.media_of(number, options.quality).await?;
        Ok(Playback::Stream(media.stream(options.length)))
    }

    /// Fetches the song Tidal gives this sign-in at the quality asked
    /// for, and its cover. Only the track's id and its cover's address
    /// are used.
    async fn save(
        &self,
        track: &Track,
        target: &SaveTarget,
        options: &ResolveOptions,
    ) -> Result<SavedFile> {
        let number = self.number(&track.id)?;
        let media = self.media_of(number, options.quality).await?;
        let audio = media::save(self.api.http()?, &media, target, SAVE_LIMITS).await?;
        // From here on the song is there, and goes again if the save is
        // dropped before it is answered.
        let mut unfinished = Unfinished(vec![audio.clone()]);
        let cover = self.cover(track, target).await;
        unfinished.0.extend(cover.clone());
        let lossy = options.quality == AudioQuality::High && media.codec() != Codec::Flac;
        let note = if !lossy {
            None
        } else if self.api.way().await == Some(Way::Code) {
            Some(LESS_BY_CODE.to_owned())
        } else {
            Some(LESS.to_owned())
        };
        tracing::debug!(
            codec = ?media.codec(),
            cover = cover.is_some(),
            as_asked = note.is_none(),
            "a Tidal song was saved"
        );
        unfinished.finished();
        Ok(SavedFile { audio, cover, note })
    }

    async fn auth_state(&self) -> AuthState {
        self.api.state().await
    }

    async fn sign_in(&self, credentials: Credentials) -> Result<Account> {
        match credentials {
            Credentials::Address(pasted) => self.finish_by_address(&pasted).await,
            Credentials::Link => self.finish_by_code().await,
            _ => Err(other(ONLY_ON_ITS_PAGE)),
        }
    }

    async fn sign_out(&self) -> Result<()> {
        self.give_up();
        self.api.forget().await
    }

    fn sign_in_methods(&self) -> Vec<SignInMethod> {
        vec![Way::Address.method(), Way::Code.method()]
    }

    /// Begins the sign-in by a short code: asks Tidal for one and for
    /// the page to type it on. Whatever sign-in was begun before is given
    /// up, whether or not this one begins.
    async fn sign_in_link(&self) -> Result<LinkSignIn> {
        let round = self.give_up();
        let (begun, link) = ByCode::begin(self.api.http()?, &self.api.places().auth).await?;
        self.wait_for(Pending::ByCode(begun), round)?;
        Ok(link)
    }

    /// Begins the sign-in by an address copied back: makes its proof key
    /// and says which page of Tidal's to open. Tidal is asked nothing.
    /// Whatever sign-in was begun before is given up.
    async fn sign_in_page(&self) -> Result<String> {
        let round = self.give_up();
        let (begun, page) = ByAddress::begin()?;
        self.wait_for(Pending::ByAddress(begun), round)?;
        Ok(page)
    }

    async fn home(&self) -> Result<Page> {
        self.ready(Capability::Home).await?;
        catalogue::home(&self.api).await
    }

    async fn search(&self, query: &SearchQuery) -> Result<SearchResults> {
        self.ready(Capability::Search).await?;
        catalogue::search(&self.api, query).await
    }

    async fn track(&self, id: &TrackId) -> Result<Track> {
        self.ready(Capability::TrackInfo).await?;
        catalogue::track(&self.api, id).await
    }

    async fn album(&self, id: &AlbumId) -> Result<(Album, Vec<Track>)> {
        self.ready(Capability::Catalog).await?;
        catalogue::album(&self.api, id).await
    }

    async fn artist(&self, id: &ArtistId) -> Result<(Artist, Page)> {
        self.ready(Capability::Catalog).await?;
        catalogue::artist(&self.api, id).await
    }

    async fn playlist(&self, id: &PlaylistId) -> Result<(Playlist, Vec<Track>)> {
        self.ready(Capability::Catalog).await?;
        catalogue::playlist(&self.api, id).await
    }

    async fn library(&self, section: LibrarySection) -> Result<Vec<Item>> {
        self.ready(Capability::Library).await?;
        catalogue::library(&self.api, section).await
    }

    async fn rate(&self, track: &TrackId, status: LikeStatus) -> Result<()> {
        self.ready(Capability::Rating).await?;
        catalogue::rate(&self.api, track, status).await
    }

    async fn playlist_add(&self, playlist: &PlaylistId, tracks: &[TrackId]) -> Result<()> {
        self.ready(Capability::PlaylistEditing).await?;
        catalogue::playlist_add(&self.api, playlist, tracks).await
    }

    async fn playlist_remove(&self, playlist: &PlaylistId, tracks: &[TrackId]) -> Result<()> {
        self.ready(Capability::PlaylistEditing).await?;
        catalogue::playlist_remove(&self.api, playlist, tracks).await
    }

    async fn playlist_create(&self, new: &NewPlaylist) -> Result<Playlist> {
        self.ready(Capability::PlaylistEditing).await?;
        catalogue::playlist_create(&self.api, new).await
    }

    async fn playlist_edit(
        &self,
        playlist: &PlaylistId,
        title: Option<&str>,
        description: Option<&str>,
    ) -> Result<()> {
        self.ready(Capability::PlaylistEditing).await?;
        catalogue::playlist_edit(&self.api, playlist, title, description).await
    }

    async fn playlist_delete(&self, playlist: &PlaylistId) -> Result<()> {
        self.ready(Capability::PlaylistEditing).await?;
        catalogue::playlist_delete(&self.api, playlist).await
    }

    async fn lyrics(&self, track: &TrackId) -> Result<Option<Lyrics>> {
        self.ready(Capability::Lyrics).await?;
        catalogue::lyrics(&self.api, track).await
    }

    async fn radio(&self, seed: &TrackId) -> Result<Vec<Track>> {
        self.ready(Capability::Radio).await?;
        catalogue::radio(&self.api, seed).await
    }
}
