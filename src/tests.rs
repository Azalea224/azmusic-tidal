// SPDX-FileCopyrightText: 2026 Azalea224 and azmusic contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The provider against a stand-in for Tidal on `127.0.0.1`. Nothing here
//! asks Tidal anything, and nothing here has ever been compared with it.
//!
//! Reading what Tidal says about fetching a song, and fetching it, are
//! `media.rs`'s, and the catalogue is `catalogue.rs`'s; each has tests of
//! its own. Where either is still the stub that answers "not built yet",
//! the tests here that end in a stream, a saved song or the rules every
//! provider is held to stop short ([`built`], [`media_is_built`]) after
//! checking what was asked of Tidal. With both written they run to the
//! end, the stand-in answering the catalogue out of the catalogue's own
//! made-up answers (`src/fixtures/catalogue`).

mod stand;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use azmusic_model::{Artwork, LikeStatus, SearchQuery, Thumbnail, Track, TrackId};
use azmusic_provider::{
    Account, AudioQuality, AuthState, Capability, Credentials, LibrarySection, LinkTarget,
    MemorySecrets, Playback, Provider, ProviderError, ResolveOptions, SaveTarget, SecretStore,
    SignInMethod, testkit,
};
use serde_json::{Value, json};

use crate::ask::{Ask, Verb};
use crate::{PROVIDER_ID, TidalProvider, client};
use stand::{CODE, DEVICE_CODE, ITS_WORDS, Playing, Raw, STREAM_TOKEN, Stand, TRACK, USER_CODE};

/// How often a test's provider asks about a sign-in by code.
const PACE: Duration = Duration::from_millis(20);

fn provider_on(stand: &Stand, secrets: &Arc<MemorySecrets>) -> TidalProvider {
    TidalProvider::at(secrets.clone(), stand.places()).with_pace(PACE)
}

fn provider(stand: &Stand) -> (TidalProvider, Arc<MemorySecrets>) {
    let secrets = Arc::new(MemorySecrets::new());
    (provider_on(stand, &secrets), secrets)
}

fn track_id(raw: &str) -> TrackId {
    format!("{PROVIDER_ID}:{raw}").parse().expect("an id")
}

fn parameter(address: &str, name: &str) -> Option<String> {
    url::Url::parse(address)
        .ok()?
        .query_pairs()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.into_owned())
}

/// Begins the sign-in by address as the window would, and tells the
/// stand-in which challenge its page was opened with. The address the
/// browser would end at.
async fn open_page(provider: &TidalProvider, stand: &Stand) -> String {
    let page = provider.sign_in_page().await.expect("a sign-in begins");
    assert!(
        page.starts_with("https://login.tidal.com/authorize?"),
        "{page}"
    );
    stand.world().challenge = parameter(&page, "code_challenge").expect("a challenge");
    let state = parameter(&page, "state").expect("a state");
    format!(
        "https://tidal.com/android/login/auth?code={CODE}&state={state}&lang=en&appMode=android"
    )
}

async fn sign_in(provider: &TidalProvider, stand: &Stand) -> Account {
    let ended_at = open_page(provider, stand).await;
    provider
        .sign_in(Credentials::Address(ended_at))
        .await
        .expect("signed in")
}

async fn sign_in_by_code(provider: &TidalProvider, stand: &Stand) -> Account {
    provider.sign_in_link().await.expect("a sign-in begins");
    stand.world().typed = true;
    provider
        .sign_in(Credentials::Link)
        .await
        .expect("signed in")
}

/// What is kept of the sign-in, as JSON.
async fn kept(secrets: &MemorySecrets) -> Option<Value> {
    let text = secrets.load(PROVIDER_ID).await.expect("a store")?;
    Some(serde_json::from_str(&text).expect("JSON"))
}

/// What `media.rs` made of an answer, or `None` while it is the stub
/// that says "not built yet".
fn built<T>(result: Result<T, ProviderError>) -> Option<Result<T, ProviderError>> {
    match result {
        Err(ProviderError::Other(words)) if words == "not built yet" => None,
        other => Some(other),
    }
}

/// Whether `media.rs` is written.
fn media_is_built() -> bool {
    built(crate::media::read_manifest(
        "application/vnd.tidal.bts",
        b"{}",
    ))
    .is_some()
}

/// A folder of a test's own, gone when the test is.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let count = COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("azmusic-tidal-{}-{count}", std::process::id()));
        std::fs::create_dir_all(&path).expect("a folder");
        Self(path)
    }

    fn target(&self) -> SaveTarget {
        SaveTarget::new(&self.0, "abc123").expect("a plain target")
    }

    fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&self.0)
            .expect("a folder")
            .map(|entry| {
                entry
                    .expect("an entry")
                    .file_name()
                    .into_string()
                    .expect("a name")
            })
            .collect();
        names.sort();
        names
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn track(raw: &str, cover: Option<String>) -> Track {
    Track {
        id: track_id(raw),
        title: "Kelp Garden".into(),
        artists: Vec::new(),
        album: None,
        duration: Some(Duration::from_secs(8)),
        artwork: Artwork(
            cover
                .map(|url| Thumbnail {
                    url,
                    width: Some(640),
                    height: Some(640),
                })
                .into_iter()
                .collect(),
        ),
        explicit: false,
        like: LikeStatus::Indifferent,
    }
}

#[tokio::test]
async fn signed_out_nothing_is_asked() {
    let stand = Stand::start().await;
    let (provider, _) = provider(&stand);
    assert_eq!(provider.auth_state().await, AuthState::SignedOut);
    assert_eq!(
        provider.sign_in_methods(),
        [SignInMethod::PastedLink, SignInMethod::Link]
    );
    let caps = provider.capabilities();
    assert!(caps.has(Capability::Auth) && caps.has(Capability::Saving));
    assert!(!caps.has(Capability::OwnPlayer));
    assert!(provider.requirements().await.is_empty());
    assert_eq!(provider.application(), None);

    let played = provider
        .playback(&track_id(TRACK), &ResolveOptions::default())
        .await;
    assert!(
        matches!(played, Err(ProviderError::AuthRequired)),
        "{played:?}"
    );
    let folder = Scratch::new();
    let saved = provider
        .save(
            &track(TRACK, None),
            &folder.target(),
            &ResolveOptions::default(),
        )
        .await;
    assert!(
        matches!(saved, Err(ProviderError::AuthRequired)),
        "{saved:?}"
    );
    assert!(folder.names().is_empty());
    let read = provider.api.get("/things", &[]).await;
    assert!(matches!(read, Err(ProviderError::AuthRequired)), "{read:?}");
    let sent = provider
        .api
        .send(Verb::Post, "/things", &[], &[("a", "b")], None)
        .await;
    assert!(matches!(sent, Err(ProviderError::AuthRequired)), "{sent:?}");
    assert_eq!(provider.api.user(), None);

    // Finishing a sign-in nobody began, and signing in some other way.
    for credentials in [
        Credentials::Link,
        Credentials::Address(format!("https://tidal.com/android/login/auth?code={CODE}")),
        Credentials::Token("made-up".into()),
        Credentials::CookieHeader("made-up".into()),
    ] {
        assert!(provider.sign_in(credentials).await.is_err());
    }
    assert_eq!(provider.auth_state().await, AuthState::SignedOut);
    assert!(stand.world().asked.is_empty(), "{:?}", stand.world().asked);
}

#[tokio::test]
async fn signing_in_by_an_address_copied_back_is_kept() {
    let stand = Stand::start().await;
    let (provider, secrets) = provider(&stand);
    let ended_at = open_page(&provider, &stand).await;
    // Making the page asked Tidal nothing.
    assert!(stand.world().asked.is_empty());

    // Copied carelessly: space around it, and no `https://`.
    let pasted = format!("  {}\n", ended_at.trim_start_matches("https://"));
    let account = provider
        .sign_in(Credentials::Address(pasted))
        .await
        .expect("signed in");
    assert_eq!(
        account,
        Account {
            name: "Made Up".into(),
            avatar_url: None,
            premium: Some(true)
        }
    );
    assert_eq!(
        provider.auth_state().await,
        AuthState::SignedIn(account.clone())
    );
    assert_eq!(provider.api.user().as_deref(), Some("4321"));

    {
        let world = stand.world();
        assert_eq!(
            world.lines(0),
            [
                "POST /oauth2/token",
                "GET /v1/sessions",
                "GET /v1/users/4321",
                "GET /v1/users/4321/subscription"
            ]
        );
        let exchange = &world.asked[0];
        assert_eq!(
            exchange.field("grant_type").as_deref(),
            Some("authorization_code")
        );
        assert_eq!(
            exchange.field("client_id").as_deref(),
            Some(client::BY_ADDRESS.id)
        );
        // The proof key stands in for the secret, which is not sent.
        assert_eq!(exchange.field("client_secret"), None);
        assert_eq!(exchange.header("authorization"), None);
        // Who it is was asked with the new token, and before the country
        // was known, without one.
        assert_eq!(world.asked[1].bearer(), Some("made-up-access-1"));
        assert_eq!(world.asked[1].one("countryCode"), None);
        assert_eq!(world.asked[2].one("countryCode"), Some("NO"));
    }

    let kept_now = kept(&secrets).await.expect("kept");
    assert_eq!(kept_now["access_token"], "made-up-access-1");
    assert_eq!(kept_now["refresh_token"], "made-up-refresh-1");
    assert_eq!(kept_now["user"], "4321");
    assert_eq!(kept_now["country"], "NO");
    assert_eq!(kept_now["way"], "address");
    assert!(
        kept_now["expires_at"]
            .as_u64()
            .is_some_and(|at| at > crate::tokens::now())
    );
    // One secret, and no application id in it.
    let text = kept_now.to_string();
    assert!(!text.contains(client::BY_ADDRESS.id) && !text.contains(client::BY_ADDRESS.secret));

    // The next run finds it there and asks Tidal nothing to say so.
    let asked = stand.world().asked.len();
    let next = provider_on(&stand, &secrets);
    assert_eq!(next.auth_state().await, AuthState::SignedIn(account));
    assert_eq!(stand.world().asked.len(), asked);
    next.api.get("/things", &[]).await.expect("it reads");
    assert_eq!(
        stand.world().last("/v1/things").bearer(),
        Some("made-up-access-1")
    );

    // The address was spent: the sign-in it belonged to is over.
    let again = provider.sign_in(Credentials::Address(ended_at)).await;
    assert!(again.is_err());

    provider.sign_out().await.expect("signed out");
    assert_eq!(provider.auth_state().await, AuthState::SignedOut);
    assert_eq!(kept(&secrets).await, None);
    assert_eq!(provider.api.user(), None);
    let read = provider.api.get("/things", &[]).await;
    assert!(matches!(read, Err(ProviderError::AuthRequired)), "{read:?}");
}

#[tokio::test]
async fn signing_in_by_a_code_waits_until_it_is_typed() {
    let stand = Stand::start().await;
    let (provider, secrets) = provider(&stand);
    let link = provider.sign_in_link().await.expect("a sign-in begins");
    assert_eq!(link.url, format!("https://link.tidal.com/{USER_CODE}"));
    assert_eq!(link.code.as_deref(), Some(USER_CODE));
    assert_eq!(link.expires_in, Duration::from_secs(300));
    {
        let world = stand.world();
        assert_eq!(world.lines(0), ["POST /oauth2/device_authorization"]);
        assert_eq!(
            world.asked[0].field("client_id").as_deref(),
            Some(client::BY_CODE.id)
        );
    }

    let provider = Arc::new(provider);
    let waiting = tokio::spawn({
        let provider = provider.clone();
        async move { provider.sign_in(Credentials::Link).await }
    });
    // Asked a few times while the user is at Tidal's page.
    tokio::time::sleep(PACE * 6).await;
    assert!(!waiting.is_finished());
    assert_eq!(provider.auth_state().await, AuthState::SignedOut);
    let polls = stand.world().asked.len() - 1;
    assert!(polls >= 2, "{polls}");
    stand.world().typed = true;
    let account = waiting.await.expect("no panic").expect("signed in");
    assert_eq!(account.name, "Made Up");
    assert_eq!(provider.auth_state().await, AuthState::SignedIn(account));

    let poll = stand.world().last("/oauth2/token");
    assert_eq!(
        poll.field("grant_type").as_deref(),
        Some("urn:ietf:params:oauth:grant-type:device_code")
    );
    assert_eq!(poll.field("device_code").as_deref(), Some(DEVICE_CODE));
    let kept_now = kept(&secrets).await.expect("kept");
    assert_eq!(kept_now["way"], "code");

    // And it is renewed as the application it was given to.
    stand.world().revoke();
    provider.api.get("/things", &[]).await.expect("it reads");
    let renewal = stand.world().last("/oauth2/token");
    assert_eq!(
        renewal.field("grant_type").as_deref(),
        Some("refresh_token")
    );
    assert_eq!(
        renewal.field("client_id").as_deref(),
        Some(client::BY_CODE.id)
    );
}

#[tokio::test]
async fn each_way_of_signing_in_ends_only_its_own_way() {
    let stand = Stand::start().await;
    let (provider, _) = provider(&stand);
    let ended_at = open_page(&provider, &stand).await;
    let error = provider.sign_in(Credentials::Link).await.unwrap_err();
    assert_eq!(error, crate::other(crate::ENDS_AT_AN_ADDRESS));
    // And the sign-in by address is still there to finish.
    provider
        .sign_in(Credentials::Address(ended_at.clone()))
        .await
        .expect("signed in");
    provider.sign_out().await.expect("signed out");

    provider.sign_in_link().await.expect("a sign-in begins");
    let error = provider
        .sign_in(Credentials::Address(ended_at))
        .await
        .unwrap_err();
    assert_eq!(error, crate::other(crate::ENDS_AT_A_CODE));
    stand.world().typed = true;
    provider
        .sign_in(Credentials::Link)
        .await
        .expect("signed in");
    // Nothing is left to finish afterwards.
    let error = provider.sign_in(Credentials::Link).await.unwrap_err();
    assert_eq!(error, crate::other(crate::NOTHING_BEGUN));
}

#[tokio::test]
async fn beginning_another_sign_in_gives_up_the_one_before() {
    let stand = Stand::start().await;
    let (provider, secrets) = provider(&stand);
    let provider = Arc::new(provider);

    // One by code that is being waited on, then one by address.
    provider.sign_in_link().await.expect("a sign-in begins");
    let waiting = tokio::spawn({
        let provider = provider.clone();
        async move { provider.sign_in(Credentials::Link).await }
    });
    tokio::time::sleep(PACE * 3).await;
    let first = open_page(&provider, &stand).await;
    let error = waiting.await.expect("no panic").unwrap_err();
    assert_eq!(error, crate::other(crate::GIVEN_UP));
    // Even though the code has been typed by now, nobody asks any more.
    stand.world().typed = true;
    let asked = stand.world().asked.len();
    tokio::time::sleep(PACE * 3).await;
    assert_eq!(stand.world().asked.len(), asked);

    // One by address, then another: the first one's address is refused
    // before Tidal is asked, and says nothing of what it held.
    let second = open_page(&provider, &stand).await;
    let error = provider
        .sign_in(Credentials::Address(first.clone()))
        .await
        .unwrap_err();
    let words = format!("{error} {error:?}");
    assert!(words.contains("earlier sign-in"), "{words}");
    assert!(!words.contains(CODE), "{words}");
    assert_eq!(stand.world().asked.len(), asked);

    // One by address, then one by code: the address has nothing to end.
    provider.sign_in_link().await.expect("a sign-in begins");
    let error = provider
        .sign_in(Credentials::Address(second))
        .await
        .unwrap_err();
    assert_eq!(error, crate::other(crate::ENDS_AT_A_CODE));

    assert_eq!(provider.auth_state().await, AuthState::SignedOut);
    assert_eq!(kept(&secrets).await, None);

    // Signing out gives up one that is waited on as well.
    stand.world().typed = false;
    let waiting = tokio::spawn({
        let provider = provider.clone();
        async move { provider.sign_in(Credentials::Link).await }
    });
    tokio::time::sleep(PACE * 3).await;
    provider.sign_out().await.expect("signed out");
    let error = waiting.await.expect("no panic").unwrap_err();
    assert_eq!(error, crate::other(crate::GIVEN_UP));
    assert_eq!(provider.auth_state().await, AuthState::SignedOut);
}

#[tokio::test]
async fn a_sign_in_by_code_nobody_finishes_runs_out() {
    let stand = Stand::start().await;
    let (provider, secrets) = provider(&stand);

    // Tidal says so.
    stand.world().waiting_word = "expired_token";
    provider.sign_in_link().await.expect("a sign-in begins");
    let error = provider.sign_in(Credentials::Link).await.unwrap_err();
    assert_eq!(error, crate::other(crate::RAN_OUT));

    // Or the time Tidal gave is up.
    stand.world().waiting_word = "authorization_pending";
    stand.world().code_life = 1;
    let link = provider.sign_in_link().await.expect("a sign-in begins");
    assert_eq!(link.expires_in, Duration::from_secs(1));
    let begun = std::time::Instant::now();
    let error = provider.sign_in(Credentials::Link).await.unwrap_err();
    assert_eq!(error, crate::other(crate::RAN_OUT));
    assert!(begun.elapsed() < Duration::from_secs(5));

    // Or the user said no at Tidal's page.
    stand.world().waiting_word = "access_denied";
    stand.world().code_life = 300;
    provider.sign_in_link().await.expect("a sign-in begins");
    let error = provider.sign_in(Credentials::Link).await.unwrap_err();
    assert_eq!(
        error,
        crate::other("Tidal did not sign you in (access_denied)")
    );

    // Told to ask less often, it does: not once more within the pace.
    stand.world().waiting_word = "slow_down";
    provider.sign_in_link().await.expect("a sign-in begins");
    let asked = stand.world().asked.len();
    let waiting = tokio::time::timeout(PACE * 10, provider.sign_in(Credentials::Link)).await;
    assert!(waiting.is_err(), "it is still waiting");
    assert_eq!(stand.world().asked.len(), asked + 1);

    // A Tidal that no longer offers the code at all.
    stand.world().offers_codes = false;
    let error = provider.sign_in_link().await.unwrap_err();
    let words = error.to_string();
    assert!(
        words.contains("invalid_client") && words.contains("address"),
        "{words}"
    );
    assert!(!words.contains(ITS_WORDS), "{words}");

    assert_eq!(provider.auth_state().await, AuthState::SignedOut);
    assert_eq!(kept(&secrets).await, None);
}

#[tokio::test]
async fn a_sign_in_tidal_refuses_keeps_nothing_and_can_be_tried_again() {
    let stand = Stand::start().await;
    let (provider, secrets) = provider(&stand);
    let ended_at = open_page(&provider, &stand).await;

    // A code Tidal does not take: one from somewhere else, pasted into
    // this sign-in's address.
    let wrong = ended_at.replace(CODE, "made-up-other-code");
    let error = provider
        .sign_in(Credentials::Address(wrong))
        .await
        .unwrap_err();
    let words = format!("{error} {error:?}");
    assert!(words.contains("invalid_grant"), "{words}");
    for hidden in ["made-up-other-code", ITS_WORDS, "127.0.0.1"] {
        assert!(!words.contains(hidden), "{words}");
    }
    assert_eq!(provider.auth_state().await, AuthState::SignedOut);
    assert_eq!(kept(&secrets).await, None);

    // Addresses that are not the one, which Tidal is not asked about.
    let asked = stand.world().asked.len();
    for pasted in [
        "https://login.tidal.com/authorize?state=made-up-state-0123",
        "https://tidal.example/android/login/auth?code=made-up-code-0123",
        "https://tidal.com/android/login/auth",
        "made-up-code-0123",
        "",
    ] {
        let error = provider
            .sign_in(Credentials::Address(pasted.to_owned()))
            .await
            .unwrap_err();
        assert!(
            !format!("{error} {error:?}").contains("made-up"),
            "{error:?}"
        );
    }
    assert_eq!(stand.world().asked.len(), asked);

    // Tidal answers the tokens and then will not say whose they are.
    stand.world().names_user = false;
    stand.world().instead.insert(
        "GET /v1/sessions".into(),
        Raw::json(500, &json!({ "userMessage": ITS_WORDS })),
    );
    let error = provider
        .sign_in(Credentials::Address(ended_at.clone()))
        .await
        .unwrap_err();
    assert!(matches!(error, ProviderError::Network(_)), "{error:?}");
    assert_eq!(provider.auth_state().await, AuthState::SignedOut);
    assert_eq!(kept(&secrets).await, None);

    // The same sign-in still takes the right address afterwards.
    stand.world().instead.clear();
    provider
        .sign_in(Credentials::Address(ended_at))
        .await
        .expect("signed in");
}

#[tokio::test]
async fn a_tidal_that_does_not_say_the_country_is_asked_again_at_renewal() {
    let stand = Stand::start().await;
    let (provider, secrets) = provider(&stand);
    let ended_at = open_page(&provider, &stand).await;
    let broken = Raw::json(500, &json!({ "userMessage": ITS_WORDS }));
    for path in ["sessions", "users/4321", "users/4321/subscription"] {
        stand
            .world()
            .instead
            .insert(format!("GET /v1/{path}"), broken.clone());
    }
    // The tokens' own answer named the user, which is enough to go on.
    let account = provider
        .sign_in(Credentials::Address(ended_at))
        .await
        .expect("signed in");
    assert_eq!(
        account,
        Account {
            name: "Tidal account".into(),
            avatar_url: None,
            premium: None
        }
    );
    assert_eq!(kept(&secrets).await.expect("kept")["country"], Value::Null);
    assert_eq!(provider.api.user().as_deref(), Some("4321"));
    provider.api.get("/things", &[]).await.expect("it reads");
    assert_eq!(
        stand.world().last("/v1/things").one("countryCode"),
        Some("US")
    );

    stand.world().instead.clear();
    stand.world().revoke();
    provider.api.get("/things", &[]).await.expect("it reads");
    assert_eq!(
        stand.world().last("/v1/things").one("countryCode"),
        Some("NO")
    );
    assert_eq!(kept(&secrets).await.expect("kept")["country"], "NO");
}

#[tokio::test]
async fn a_token_about_to_run_out_is_renewed_before_it_is_used() {
    let stand = Stand::start().await;
    let (provider, secrets) = provider(&stand);
    // Half a minute: about to run out from the start.
    stand.world().lifetime = 30;
    sign_in(&provider, &stand).await;
    stand.world().lifetime = 86_400;
    let asked = stand.world().asked.len();

    provider.api.get("/things", &[]).await.expect("it reads");
    {
        let world = stand.world();
        assert_eq!(world.lines(asked), ["POST /oauth2/token", "GET /v1/things"]);
        let renewal = &world.asked[asked];
        assert_eq!(
            renewal.field("grant_type").as_deref(),
            Some("refresh_token")
        );
        assert_eq!(
            renewal.field("refresh_token").as_deref(),
            Some("made-up-refresh-1")
        );
        assert_eq!(
            renewal.field("client_id").as_deref(),
            Some(client::BY_ADDRESS.id)
        );
        assert_eq!(renewal.field("scope").as_deref(), Some("r_usr w_usr w_sub"));
        assert_eq!(world.asked[asked + 1].bearer(), Some("made-up-access-2"));
    }
    // The new token is kept, with the refresh token Tidal did not replace.
    let kept_now = kept(&secrets).await.expect("kept");
    assert_eq!(kept_now["access_token"], "made-up-access-2");
    assert_eq!(kept_now["refresh_token"], "made-up-refresh-1");

    // And not renewed again while it lasts.
    provider.api.get("/things", &[]).await.expect("it reads");
    assert_eq!(stand.world().lines(asked).len(), 3);
}

#[tokio::test]
async fn a_token_tidal_stops_taking_is_renewed_once_and_the_request_made_again() {
    let stand = Stand::start().await;
    let (provider, _) = provider(&stand);
    sign_in(&provider, &stand).await;
    stand.world().revoke();
    let asked = stand.world().asked.len();

    let (read, tag) = provider
        .api
        .get_tagged("/things", &[("limit", "3")])
        .await
        .expect("it reads");
    assert_eq!(read, json!({ "items": [1, 2, 3] }));
    assert_eq!(tag.as_deref(), Some("\"made-up-tag\""));
    let world = stand.world();
    assert_eq!(
        world.lines(asked),
        ["GET /v1/things", "POST /oauth2/token", "GET /v1/things"]
    );
    assert_eq!(world.asked[asked].bearer(), Some("made-up-access-1"));
    assert_eq!(world.asked[asked + 2].bearer(), Some("made-up-access-2"));
    assert_eq!(world.asked[asked + 2].one("limit"), Some("3"));
}

#[tokio::test]
async fn a_renewal_tidal_refuses_is_an_expired_sign_in() {
    let stand = Stand::start().await;
    let (provider, secrets) = provider(&stand);
    let account = sign_in(&provider, &stand).await;
    stand.world().revoke();

    // Out of reach is not refused: the sign-in stays.
    stand
        .world()
        .instead
        .insert("POST /oauth2/token".into(), Raw::json(503, &json!({})));
    let error = provider.api.get("/things", &[]).await.unwrap_err();
    assert!(matches!(error, ProviderError::Network(_)), "{error:?}");
    assert_eq!(provider.auth_state().await, AuthState::SignedIn(account));
    stand.world().instead.clear();

    stand.world().refuse_refresh = true;
    let error = provider.api.get("/things", &[]).await.unwrap_err();
    assert_eq!(error, ProviderError::AuthExpired);
    assert_eq!(provider.auth_state().await, AuthState::Expired);
    // From then on Tidal is not asked at all.
    let asked = stand.world().asked.len();
    let played = provider
        .playback(&track_id(TRACK), &ResolveOptions::default())
        .await;
    assert!(
        matches!(played, Err(ProviderError::AuthExpired)),
        "{played:?}"
    );
    assert_eq!(stand.world().asked.len(), asked);
    // What is kept stays, for whoever wants to look; signing in again
    // replaces it.
    assert!(kept(&secrets).await.is_some());
    stand.world().refuse_refresh = false;
    sign_in(&provider, &stand).await;
    provider.api.get("/things", &[]).await.expect("it reads");
}

#[tokio::test]
async fn a_token_tidal_renews_and_still_refuses_is_an_expired_sign_in() {
    let stand = Stand::start().await;
    let (provider, _) = provider(&stand);
    sign_in(&provider, &stand).await;
    let spent = json!({ "status": 401, "subStatus": 11003, "userMessage": ITS_WORDS });
    stand
        .world()
        .instead
        .insert("GET /v1/things".into(), Raw::json(401, &spent));
    // The stand-in takes the token; only this one answer says otherwise,
    // before and after the renewal.
    let asked = stand.world().asked.len();
    let error = provider.api.get("/things", &[]).await.unwrap_err();
    assert_eq!(error, ProviderError::AuthExpired);
    assert_eq!(
        stand.world().lines(asked),
        ["GET /v1/things", "POST /oauth2/token", "GET /v1/things"]
    );
    assert_eq!(provider.auth_state().await, AuthState::Expired);
}

#[tokio::test]
async fn a_kept_sign_in_that_cannot_be_read_counts_as_none() {
    let stand = Stand::start().await;
    for kept in [
        "not JSON",
        // As this add-on kept one while it asked Tidal's developer
        // platform: another application's, and nothing to renew here.
        r#"{"access_token":"made-up","refresh_token":"made-up","expires_at":0,"user_id":"4321","name":"Made Up","country":"NO","client_id":"made-up"}"#,
        // A user that is no number would end up in a path.
        r#"{"access_token":"made-up","refresh_token":"made-up","expires_at":0,"user":"../4321","name":"Made Up","country":"NO","way":"address"}"#,
    ] {
        let secrets = Arc::new(MemorySecrets::new());
        secrets.save(PROVIDER_ID, kept).await.expect("a store");
        let provider = provider_on(&stand, &secrets);
        assert_eq!(provider.auth_state().await, AuthState::SignedOut, "{kept}");
        assert_eq!(provider.api.user(), None);
    }
    assert!(stand.world().asked.is_empty());
}

#[tokio::test]
async fn asking_adds_the_country_and_the_token_and_nothing_else() {
    let stand = Stand::start().await;
    let (provider, _) = provider(&stand);
    sign_in(&provider, &stand).await;
    let api = &provider.api;

    api.get("/things", &[("limit", "50"), ("order", "DATE")])
        .await
        .expect("it reads");
    let read = stand.world().last("/v1/things");
    assert_eq!(
        read.query,
        [
            ("limit".to_owned(), "50".to_owned()),
            ("order".to_owned(), "DATE".to_owned()),
            ("countryCode".to_owned(), "NO".to_owned())
        ]
    );
    assert_eq!(read.bearer(), Some("made-up-access-1"));
    // Only what a request needs: none of the headers that name a client.
    let names: Vec<&str> = read.headers.iter().map(|(name, _)| name.as_str()).collect();
    for name in &names {
        assert!(
            ["accept", "authorization", "user-agent", "host"].contains(name),
            "{names:?}"
        );
    }

    // A country the catalogue named itself is not said twice.
    api.get("/things", &[("countryCode", "SE")])
        .await
        .expect("it reads");
    let read = stand.world().last("/v1/things");
    assert_eq!(read.query, [("countryCode".to_owned(), "SE".to_owned())]);

    // A change goes as a form, with the tag it was read under.
    let taken = api
        .send(
            Verb::Post,
            "/things",
            &[("limit", "1")],
            &[("trackIds", "1,2"), ("title", "a b&c")],
            Some("\"made-up-tag\""),
        )
        .await
        .expect("it is taken");
    assert_eq!(taken, json!({ "taken": true }));
    let sent = stand.world().last("/v1/things");
    assert_eq!(sent.method, "POST");
    assert_eq!(
        sent.header("content-type"),
        Some("application/x-www-form-urlencoded")
    );
    assert_eq!(sent.header("if-none-match"), Some("\"made-up-tag\""));
    assert_eq!(sent.field("trackIds").as_deref(), Some("1,2"));
    assert_eq!(sent.field("title").as_deref(), Some("a b&c"));
    assert_eq!(sent.one("limit"), Some("1"));
    assert_eq!(sent.one("countryCode"), Some("NO"));

    // An answer with nothing in it is nothing, not a fault.
    let gone = api
        .send(Verb::Delete, "/things/7", &[], &[], Some("\"made-up-tag\""))
        .await
        .expect("it is deleted");
    assert_eq!(gone, Value::Null);
    let deleted = stand.world().last("/v1/things/7");
    assert_eq!(deleted.method, "DELETE");
    assert_eq!(deleted.header("content-type"), None);
    assert_eq!(deleted.body, "");

    // A path that could lead somewhere else is asked nowhere.
    let asked = stand.world().asked.len();
    for path in [
        "things",
        "/things/../sessions",
        "/things?countryCode=SE",
        "//elsewhere.invalid/things",
        "/things#part",
    ] {
        assert!(api.get(path, &[]).await.is_err(), "{path}");
    }
    assert_eq!(stand.world().asked.len(), asked);
}

#[tokio::test]
async fn what_tidal_says_no_with_becomes_the_matching_error() {
    let stand = Stand::start().await;
    let (provider, _) = provider(&stand);
    sign_in(&provider, &stand).await;
    let words = json!({ "status": 0, "subStatus": 2001, "userMessage": ITS_WORDS });
    let mut errors = Vec::new();
    for (status, wanted) in [
        (404, "NotFound"),
        (500, "Network"),
        (503, "Network"),
        (403, "Other"),
        (412, "Other"),
        (400, "Incompatible"),
        (302, "Incompatible"),
    ] {
        let answer = Raw::json(status, &words).with("Location", "https://elsewhere.invalid/");
        stand
            .world()
            .instead
            .insert("GET /v1/things".into(), answer);
        let error = provider.api.get("/things", &[]).await.unwrap_err();
        assert!(
            format!("{error:?}").starts_with(wanted),
            "{status}: {error:?}"
        );
        errors.push(error);
    }
    // Something that is no JSON where JSON belongs.
    stand.world().instead.insert(
        "GET /v1/things".into(),
        Raw::bytes("text/html", ITS_WORDS.as_bytes()),
    );
    let error = provider.api.get("/things", &[]).await.unwrap_err();
    assert!(matches!(error, ProviderError::Incompatible(_)), "{error:?}");
    errors.push(error);

    // Too many requests: Tidal is left alone for as long as it asks.
    let slow = Raw::json(429, &words).with("Retry-After", "1");
    stand.world().instead.insert("GET /v1/things".into(), slow);
    let error = provider.api.get("/things", &[]).await.unwrap_err();
    assert_eq!(error, ProviderError::RateLimited);
    stand.world().instead.clear();
    let asked = stand.world().asked.len();
    let error = provider.api.get("/things", &[]).await.unwrap_err();
    assert_eq!(error, ProviderError::RateLimited);
    assert_eq!(stand.world().asked.len(), asked);
    tokio::time::sleep(Duration::from_millis(1100)).await;
    provider
        .api
        .get("/things", &[])
        .await
        .expect("it reads again");

    // Nobody there at all.
    let gone = {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a port");
        format!(
            "http://127.0.0.1:{}",
            listener.local_addr().expect("an address").port()
        )
    };
    let secrets = Arc::new(MemorySecrets::new());
    let mut places = stand.places();
    let far = TidalProvider::at(secrets.clone(), places.clone());
    sign_in(&far, &stand).await;
    places.api = format!("{gone}/v1");
    let far = TidalProvider::at(secrets, places);
    let error = far.api.get("/things", &[]).await.unwrap_err();
    assert!(matches!(error, ProviderError::Network(_)), "{error:?}");
    errors.push(error);

    // Fixed words every time: nothing of Tidal's, and no address.
    for error in errors {
        let said = format!("{error} {error:?}");
        for hidden in [ITS_WORDS, "127.0.0.1", "elsewhere", "/v1", "made-up"] {
            assert!(!said.contains(hidden), "{hidden} is in: {said}");
        }
    }
}

#[tokio::test]
async fn the_best_quality_refused_is_asked_for_once_more_as_on_a_cd() {
    let stand = Stand::start().await;
    let (provider, _) = provider(&stand);
    sign_in(&provider, &stand).await;
    let path = format!("/v1/tracks/{TRACK}/playbackinfopostpaywall");
    let high = ResolveOptions {
        quality: AudioQuality::High,
        length: Some(Duration::from_secs(8)),
        ..ResolveOptions::default()
    };
    let wishes = |stand: &Stand, from: usize| -> Vec<String> {
        stand.world().asked[from..]
            .iter()
            .filter(|asked| asked.path == path)
            .filter_map(|asked| asked.one("audioquality").map(str::to_owned))
            .collect()
    };

    // Given at once, it is asked for once.
    let from = stand.world().asked.len();
    let played = provider.playback(&track_id(TRACK), &high).await;
    assert_eq!(wishes(&stand, from), ["HI_RES_LOSSLESS"]);
    let answered = played.is_ok();

    // Refused, the song is asked for as on a CD, and that is what plays.
    stand.world().refuses_the_best = true;
    let from = stand.world().asked.len();
    let played = provider.playback(&track_id(TRACK), &high).await;
    assert_eq!(wishes(&stand, from), ["HI_RES_LOSSLESS", "LOSSLESS"]);
    assert_eq!(played.is_ok(), answered);

    // A quality that was not the best is not asked about twice.
    stand.world().playing = Playing::Refused(4005);
    for quality in [AudioQuality::Low, AudioQuality::Normal] {
        let from = stand.world().asked.len();
        let options = ResolveOptions {
            quality,
            ..ResolveOptions::default()
        };
        provider
            .playback(&track_id(TRACK), &options)
            .await
            .unwrap_err();
        assert_eq!(wishes(&stand, from).len(), 1);
    }

    // And a sign-in that has ended is not asked about twice either.
    stand.world().playing = Playing::Whole;
    stand.world().refuses_the_best = false;
    stand
        .world()
        .instead
        .insert(format!("GET {path}"), Raw::json(429, &json!({})));
    let from = stand.world().asked.len();
    let error = provider
        .playback(&track_id(TRACK), &high)
        .await
        .unwrap_err();
    assert_eq!(error, ProviderError::RateLimited);
    assert_eq!(wishes(&stand, from), ["HI_RES_LOSSLESS"]);
}

#[tokio::test]
async fn a_song_is_asked_for_at_the_quality_wished_and_only_by_its_number() {
    let stand = Stand::start().await;
    let (provider, _) = provider(&stand);
    sign_in(&provider, &stand).await;
    let path = format!("/v1/tracks/{TRACK}/playbackinfopostpaywall");

    for (quality, wished) in [
        (AudioQuality::Low, "LOW"),
        (AudioQuality::Normal, "HIGH"),
        (AudioQuality::High, "HI_RES_LOSSLESS"),
    ] {
        let options = ResolveOptions {
            quality,
            length: Some(Duration::from_secs(8)),
            ..ResolveOptions::default()
        };
        let played = provider.playback(&track_id(TRACK), &options).await;
        let asked = stand.world().last(&path);
        assert_eq!(asked.one("audioquality"), Some(wished));
        assert_eq!(asked.one("playbackmode"), Some("STREAM"));
        assert_eq!(asked.one("assetpresentation"), Some("FULL"));
        assert_eq!(asked.one("countryCode"), Some("NO"));
        // Only with media.rs written.
        if let Some(played) = built(played) {
            let Ok(Playback::Stream(stream)) = played else {
                panic!("a song in one file plays as a stream: {played:?}");
            };
            assert_eq!(stream.url, stand.world().song("1001.flac"));
        }
    }

    // In pieces, as a DASH manifest lists them.
    stand.world().playing = Playing::Pieces;
    let played = provider
        .playback(&track_id(TRACK), &ResolveOptions::default())
        .await;
    if let Some(played) = built(played) {
        let Ok(Playback::Stream(stream)) = played else {
            panic!("a song in pieces plays as a stream: {played:?}");
        };
        let pieces = stream.pieces.expect("pieces");
        assert_eq!(pieces.init, stand.world().song("0.mp4"));
        assert_eq!(pieces.parts.len(), 2);
    }

    // Copy-protected: refused, by media.rs, and nothing gets around it.
    stand.world().playing = Playing::Protected;
    let played = provider
        .playback(&track_id(TRACK), &ResolveOptions::default())
        .await;
    if let Some(played) = built(played) {
        assert!(
            matches!(played, Err(ProviderError::Unplayable(_))),
            "{played:?}"
        );
    }

    // What is not a number of this provider's never reaches Tidal.
    let asked = stand.world().asked.len();
    for id in [
        "someone-else:1001".to_owned(),
        format!("{PROVIDER_ID}:abc"),
        format!("{PROVIDER_ID}:1001-2"),
        format!("{PROVIDER_ID}:123456789012345678901"),
    ] {
        let id: TrackId = id.parse().expect("an id");
        let played = provider.playback(&id, &ResolveOptions::default()).await;
        assert!(
            matches!(played, Err(ProviderError::NotFound(_))),
            "{id}: {played:?}"
        );
        assert_eq!(provider.track_url(&id), None);
    }
    assert_eq!(stand.world().asked.len(), asked);

    // A number Tidal does not know.
    let played = provider
        .playback(&track_id("77"), &ResolveOptions::default())
        .await;
    assert!(
        matches!(played, Err(ProviderError::NotFound(_))),
        "{played:?}"
    );
}

#[tokio::test]
async fn a_preview_and_a_refusal_are_not_played() {
    let stand = Stand::start().await;
    let (provider, _) = provider(&stand);
    sign_in(&provider, &stand).await;
    let play = || async {
        provider
            .playback(&track_id(TRACK), &ResolveOptions::default())
            .await
    };

    stand.world().playing = Playing::Preview;
    let error = play().await.unwrap_err();
    assert_eq!(error, ProviderError::Unplayable(crate::PREVIEW.to_owned()));

    // Refused with status 401 and a reason of its own: the token is
    // fine, so it is not renewed and the sign-in stays.
    for reason in [4005, 4006, 4033] {
        stand.world().playing = Playing::Refused(reason);
        let asked = stand.world().asked.len();
        let error = play().await.unwrap_err();
        let ProviderError::Unplayable(words) = &error else {
            panic!("{error:?}");
        };
        assert!(words.contains(&reason.to_string()), "{words}");
        assert!(!words.contains(ITS_WORDS), "{words}");
        assert_eq!(stand.world().asked.len(), asked + 1);
        assert!(matches!(
            provider.auth_state().await,
            AuthState::SignedIn(_)
        ));
    }

    for unreadable in [Playing::Nothing, Playing::Garbled] {
        stand.world().playing = unreadable;
        let error = play().await.unwrap_err();
        assert!(matches!(error, ProviderError::Incompatible(_)), "{error:?}");
    }
}

#[tokio::test]
async fn a_song_is_saved_with_its_cover_and_a_word_when_it_came_lossy() {
    let stand = Stand::start().await;
    let (provider, _) = provider(&stand);
    sign_in(&provider, &stand).await;
    let cover = format!("{}/pictures/cover.jpg", stand.here());
    let high = ResolveOptions {
        quality: AudioQuality::High,
        ..ResolveOptions::default()
    };

    let folder = Scratch::new();
    let saved = provider
        .save(&track(TRACK, Some(cover.clone())), &folder.target(), &high)
        .await;
    let asked = stand
        .world()
        .last(&format!("/v1/tracks/{TRACK}/playbackinfopostpaywall"));
    assert_eq!(asked.one("audioquality"), Some("HI_RES_LOSSLESS"));
    let Some(saved) = built(saved) else {
        // media.rs is the stub: nothing was fetched and nothing is left.
        assert!(folder.names().is_empty(), "{:?}", folder.names());
        return;
    };
    // Only with media.rs written.
    let saved = saved.expect("saved");
    assert_eq!(Some(&saved.audio), folder.target().audio("flac").as_ref());
    assert_eq!(saved.cover, folder.target().cover("jpg"));
    assert_eq!(saved.note, None);
    assert_eq!(folder.names(), ["abc123.cover.jpg", "abc123.flac"]);

    // Lossy where lossless was asked for is said, and why where known.
    stand.world().playing = Playing::WholeAac;
    let folder = Scratch::new();
    let saved = provider
        .save(&track(TRACK, None), &folder.target(), &high)
        .await
        .expect("saved");
    assert_eq!(saved.note.as_deref(), Some(crate::LESS));
    assert_eq!(saved.cover, None);
    // Not when lossy was what was asked for.
    let folder = Scratch::new();
    let saved = provider
        .save(
            &track(TRACK, None),
            &folder.target(),
            &ResolveOptions::default(),
        )
        .await
        .expect("saved");
    assert_eq!(saved.note, None);

    provider.sign_out().await.expect("signed out");
    sign_in_by_code(&provider, &stand).await;
    let folder = Scratch::new();
    let saved = provider
        .save(&track(TRACK, None), &folder.target(), &high)
        .await
        .expect("saved");
    assert_eq!(saved.note.as_deref(), Some(crate::LESS_BY_CODE));

    // A preview and a protected song leave nothing.
    for refused in [Playing::Preview, Playing::Protected] {
        stand.world().playing = refused;
        let folder = Scratch::new();
        let saved = provider
            .save(&track(TRACK, Some(cover.clone())), &folder.target(), &high)
            .await;
        assert!(
            matches!(saved, Err(ProviderError::Unplayable(_))),
            "{saved:?}"
        );
        assert!(folder.names().is_empty(), "{:?}", folder.names());
    }
}

#[tokio::test]
async fn a_cover_is_fetched_only_from_where_pictures_are_and_whole() {
    let stand = Stand::start().await;
    let (provider, _) = provider(&stand);
    let here = stand.here();

    // With no sign-in sent: a picture is the same for everyone.
    let folder = Scratch::new();
    let jpeg = track(TRACK, Some(format!("{here}/pictures/cover.jpg")));
    let place = provider.cover(&jpeg, &folder.target()).await;
    assert_eq!(place, folder.target().cover("jpg"));
    assert_eq!(folder.names(), ["abc123.cover.jpg"]);
    assert_eq!(
        stand
            .world()
            .last("/pictures/cover.jpg")
            .header("authorization"),
        None
    );

    // What it is goes by what it begins with.
    let folder = Scratch::new();
    let png = track(TRACK, Some(format!("{here}/pictures/cover.png")));
    assert_eq!(
        provider.cover(&png, &folder.target()).await,
        folder.target().cover("png")
    );

    // Not a picture, not there, and no cover at all: no cover, and
    // nothing left behind.
    let folder = Scratch::new();
    for address in [
        Some(format!("{here}/pictures/words.jpg")),
        Some(format!("{here}/pictures/none.jpg")),
        None,
    ] {
        assert_eq!(
            provider
                .cover(&track(TRACK, address), &folder.target())
                .await,
            None
        );
    }
    assert!(folder.names().is_empty(), "{:?}", folder.names());

    // An address that is not where pictures are is not asked at all.
    let asked = stand.world().asked.len();
    for address in [
        format!("{here}/v1/sessions"),
        format!("{here}/audio/1001.flac?token={STREAM_TOKEN}"),
        "http://resources.tidal.com/images/a/640x640.jpg".to_owned(),
        "https://tidal.com.elsewhere.invalid/images/a/640x640.jpg".to_owned(),
        "file:///etc/hostname".to_owned(),
    ] {
        let elsewhere = track(TRACK, Some(address.clone()));
        assert_eq!(
            provider.cover(&elsewhere, &folder.target()).await,
            None,
            "{address}"
        );
    }
    assert_eq!(stand.world().asked.len(), asked);
    assert!(provider.is_picture("https://resources.tidal.com/images/a/b/640x640.jpg"));

    // Something already at the place it writes through is left alone.
    let folder = Scratch::new();
    std::fs::write(folder.target().scratch(), b"somebody's").expect("a file");
    assert_eq!(provider.cover(&jpeg, &folder.target()).await, None);
    assert_eq!(folder.names(), ["abc123.part"]);
    assert_eq!(
        std::fs::read(folder.target().scratch()).expect("a file"),
        b"somebody's"
    );
}

#[test]
fn a_save_that_is_dropped_takes_its_files_along() {
    let folder = Scratch::new();
    let file = |name: &str| -> PathBuf {
        let path = folder.0.join(name);
        std::fs::write(&path, b"made up").expect("a file");
        path
    };
    drop(crate::Unfinished(vec![
        file("abc123.flac"),
        file("abc123.cover.jpg"),
    ]));
    assert!(folder.names().is_empty());
    crate::Unfinished(vec![file("abc123.flac")]).finished();
    assert_eq!(folder.names(), ["abc123.flac"]);
    // One that is gone already is no trouble.
    drop(crate::Unfinished(vec![
        Path::new("/nowhere/at/all").to_owned(),
    ]));
}

#[tokio::test]
async fn links_to_tidal_are_read_and_written() {
    let stand = Stand::start().await;
    let (provider, _) = provider(&stand);
    assert_eq!(
        provider.track_url(&track_id("1001")).as_deref(),
        Some("https://tidal.com/browse/track/1001")
    );
    let read = |url: &str| provider.link_target(url);
    assert_eq!(
        read("https://tidal.com/browse/track/1001"),
        Some(LinkTarget::Track(track_id("1001")))
    );
    assert!(matches!(
        read("https://listen.tidal.com/album/2002?u"),
        Some(LinkTarget::Album(_))
    ));
    assert!(matches!(
        read("http://www.tidal.com/artist/3003"),
        Some(LinkTarget::Artist(_))
    ));
    assert!(matches!(
        read("https://tidal.com/browse/playlist/0a1b2c3d-0000-4000-8000-00000000abcd"),
        Some(LinkTarget::Playlist(_))
    ));
    for other in [
        "https://tidal.com/browse/track/abc",
        "https://tidal.com/browse/track/",
        "https://tidal.com/browse/video/1001",
        "https://tidal.com.elsewhere.invalid/track/1001",
        "ftp://tidal.com/track/1001",
        "https://tidal.com/playlist/a%2Fb",
        "not an address",
    ] {
        assert_eq!(read(other), None, "{other}");
    }
    assert!(stand.world().asked.is_empty());
}

#[tokio::test]
async fn what_the_catalogue_does_not_answer_is_unsupported_and_the_rest_needs_a_sign_in() {
    let stand = Stand::start().await;
    let (provider, _) = provider(&stand);
    let caps = provider.capabilities();
    let results = [
        (Capability::Home, provider.home().await.map(|_| ())),
        (
            Capability::Search,
            provider.search(&SearchQuery::new("a")).await.map(|_| ()),
        ),
        (
            Capability::TrackInfo,
            provider.track(&track_id(TRACK)).await.map(|_| ()),
        ),
        (
            Capability::Library,
            provider.library(LibrarySection::Tracks).await.map(|_| ()),
        ),
        (
            Capability::Rating,
            provider.rate(&track_id(TRACK), LikeStatus::Liked).await,
        ),
        (
            Capability::Lyrics,
            provider.lyrics(&track_id(TRACK)).await.map(|_| ()),
        ),
        (
            Capability::Radio,
            provider.radio(&track_id(TRACK)).await.map(|_| ()),
        ),
    ];
    for (capability, result) in results {
        let wanted = if caps.has(capability) {
            ProviderError::AuthRequired
        } else {
            ProviderError::Unsupported(capability)
        };
        assert_eq!(result, Err(wanted), "{capability:?}");
    }
    assert!(stand.world().asked.is_empty());
}

/// The rules every provider is held to that answers nobody signed out.
/// They end in playing a known track, so they wait for `media.rs`. What
/// the catalogue asks meanwhile the stand-in answers out of the
/// catalogue's own made-up answers, which are about one track.
#[tokio::test]
async fn conforms_to_the_rules_for_a_members_only_provider() {
    if !media_is_built() {
        eprintln!("media.rs is a stub: the conformance rules are not run");
        return;
    }
    let stand = Stand::start().await;
    let (provider, secrets) = provider(&stand);
    let ended_at = open_page(&provider, &stand).await;
    testkit::check_members_only(
        &provider,
        Credentials::Address(ended_at),
        &track_id(stand::CATALOGUES_TRACK),
    )
    .await;
    assert_eq!(kept(&secrets).await, None);
}

/// Somewhere for log lines to go.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("no panic").extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn nothing_shown_or_logged_holds_a_secret() {
    let log = Log::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    // For every thread, and so for every test running beside this one:
    // tracing settles per place in the code whether anyone listens, and a
    // listener for one thread alone can miss what another settled first.
    tracing::subscriber::set_global_default(subscriber).expect("the only one");

    let stand = Stand::start().await;
    let (provider, secrets) = provider(&stand);
    let mut shown: Vec<String> = Vec::new();
    let mut pasted_all = Vec::new();

    // Both sign-ins, each begun, gone wrong and finished.
    let link = provider.sign_in_link().await;
    shown.push(format!("{link:?}"));
    stand.world().waiting_word = "access_denied";
    shown.push(format!("{:?}", provider.sign_in(Credentials::Link).await));
    stand.world().waiting_word = "authorization_pending";
    provider.sign_in_link().await.expect("a sign-in begins");
    stand.world().typed = true;
    shown.push(format!("{:?}", provider.sign_in(Credentials::Link).await));
    shown.push(format!("{:?}", provider.sign_out().await));

    let ended_at = open_page(&provider, &stand).await;
    let state = parameter(&ended_at, "state").expect("a state");
    for pasted in [
        ended_at.replace(CODE, "made-up-other-code"),
        ended_at.replace("tidal.com", "tidal.example"),
        ended_at.replace(&state, &state.chars().rev().collect::<String>()),
        ended_at.clone(),
    ] {
        let given = Credentials::Address(pasted.clone());
        shown.push(format!("{given:?}"));
        let done = provider.sign_in(given).await;
        if let Err(error) = &done {
            shown.push(error.to_string());
        }
        shown.push(format!("{done:?}"));
        pasted_all.push(pasted);
    }
    assert!(matches!(
        provider.auth_state().await,
        AuthState::SignedIn(_)
    ));
    shown.push(format!(
        "{:?} {provider:?} {secrets:?}",
        provider.auth_state().await
    ));

    // The one place that has to hold them, so this is not a test of
    // nothing.
    let kept_now = kept(&secrets).await.expect("kept");
    let first_access = kept_now["access_token"].as_str().expect("text").to_owned();
    let refresh = kept_now["refresh_token"].as_str().expect("text").to_owned();
    assert!(first_access.starts_with("made-up-access-") && refresh.starts_with("made-up-refresh-"));

    // Asking, renewing, and every way of being told no.
    let fail = |error: ProviderError| {
        let source = std::error::Error::source(&error).map(ToString::to_string);
        format!("{error} {error:?} {source:?}")
    };
    shown.push(format!(
        "{:?}",
        provider.api.get_tagged("/things", &[]).await
    ));
    stand.world().revoke();
    shown.push(format!("{:?}", provider.api.get("/things", &[]).await));
    let repeats =
        json!({ "status": 0, "userMessage": format!("{ITS_WORDS} {first_access} {refresh}") });
    for status in [400, 403, 404, 412, 500] {
        stand
            .world()
            .instead
            .insert("GET /v1/things".into(), Raw::json(status, &repeats));
        shown.push(fail(
            provider.api.get("/things", &[]).await.expect_err("refused"),
        ));
    }
    stand.world().instead.clear();

    // Songs: what Tidal answers holds addresses with tokens in them.
    let folder = Scratch::new();
    let cover = format!("{}/pictures/cover.jpg", stand.here());
    for playing in [
        Playing::Whole,
        Playing::WholeAac,
        Playing::Pieces,
        Playing::Protected,
        Playing::Preview,
        Playing::Refused(4005),
        Playing::Nothing,
        Playing::Garbled,
    ] {
        stand.world().playing = playing;
        let played = provider
            .playback(&track_id(TRACK), &ResolveOptions::default())
            .await;
        // A stream's own address has to carry its token: that is what
        // the engine opens. What is printed of it must not.
        if let Ok(Playback::Stream(stream)) = &played {
            let somewhere = stream.url.contains(STREAM_TOKEN)
                || stream
                    .pieces
                    .as_ref()
                    .is_some_and(|p| p.init.contains(STREAM_TOKEN));
            assert!(somewhere, "the stand-in's address is the one handed on");
        }
        shown.push(format!("{played:?}"));
        if let Err(error) = played {
            shown.push(fail(error));
        }
        let saved = provider
            .save(
                &track(TRACK, Some(cover.clone())),
                &folder.target(),
                &ResolveOptions::default(),
            )
            .await;
        shown.push(format!("{saved:?}"));
        if let Err(error) = saved {
            shown.push(fail(error));
        }
        for file in folder.names() {
            let _ = std::fs::remove_file(folder.0.join(file));
        }
    }

    // A renewal Tidal refuses, in words that repeat what it was sent.
    stand.world().revoke();
    stand.world().refuse_refresh = true;
    shown.push(fail(
        provider.api.get("/things", &[]).await.expect_err("expired"),
    ));
    shown.push(format!("{:?} {provider:?}", provider.auth_state().await));
    let last_access = kept(&secrets).await.expect("kept")["access_token"]
        .as_str()
        .expect("text")
        .to_owned();

    // And nobody there at all.
    let gone = {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a port");
        format!(
            "http://127.0.0.1:{}",
            listener.local_addr().expect("an address").port()
        )
    };
    let mut places = stand.places();
    places.auth = format!("{gone}/oauth2");
    let far = TidalProvider::at(Arc::new(MemorySecrets::new()), places);
    shown.push(fail(far.sign_in_link().await.expect_err("nobody there")));
    let ended_far = {
        let page = far.sign_in_page().await.expect("a page");
        shown.push(page.clone());
        let state = parameter(&page, "state").expect("a state");
        format!("https://tidal.com/android/login/auth?code={CODE}&state={state}")
    };
    pasted_all.push(ended_far.clone());
    shown.push(fail(
        far.sign_in(Credentials::Address(ended_far))
            .await
            .expect_err("nobody there"),
    ));

    let logged = String::from_utf8(log.0.lock().expect("no panic").clone()).expect("text");
    // Other tests log beside this one, into the same place; this one's
    // own lines are in it too.
    assert!(logged.contains("signed in to Tidal"), "{logged}");
    let mut secret: Vec<String> = vec![
        first_access,
        last_access,
        refresh,
        "made-up-access".to_owned(),
        "made-up-refresh".to_owned(),
        CODE.to_owned(),
        "made-up-other-code".to_owned(),
        DEVICE_CODE.to_owned(),
        STREAM_TOKEN.to_owned(),
        state,
        client::BY_ADDRESS.secret.to_owned(),
        client::BY_CODE.secret.to_owned(),
        ITS_WORDS.to_owned(),
    ];
    secret.extend(pasted_all);
    for (place, text) in [("shown", shown.join("\n")), ("logged", logged)] {
        for secret in &secret {
            assert!(
                !text.contains(secret.as_str()),
                "{secret} is {place}: {text}"
            );
        }
        // An application's id is no secret to Tidal, which prints it in
        // its own page's address; it is still nothing to log.
        if place == "logged" {
            for id in [client::BY_ADDRESS.id, client::BY_CODE.id] {
                assert!(!text.contains(id), "an application id is logged: {text}");
            }
        }
    }
}

/// `source.toml` is what azmusic goes by before the program has started,
/// so it has to say what the program then says of itself.
#[tokio::test]
async fn source_toml_says_what_the_program_says() {
    use std::os::unix::fs::PermissionsExt;

    let folder = Scratch::new();
    let program = folder.0.join("azmusic-tidal");
    std::fs::write(&program, b"#!/bin/sh\n").expect("a program");
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).expect("a mode");
    let manifest =
        azmusic_provider_remote::Manifest::parse(include_str!("../source.toml"), &folder.0)
            .expect("source.toml is read");

    let stand = Stand::start().await;
    let (provider, _secrets) = provider(&stand);
    let about = crate::about();
    assert_eq!(manifest.id.as_str(), crate::PROVIDER_ID);
    assert_eq!(manifest.name, provider.display_name());
    assert_eq!(manifest.version, env!("CARGO_PKG_VERSION"));
    assert_eq!(manifest.description.capabilities, provider.capabilities());
    assert_eq!(
        manifest.description.sign_in_methods,
        provider.sign_in_methods()
    );
    assert_eq!(manifest.description.save_notice, provider.save_notice());
    assert_eq!(manifest.description.track_url, about.track_url);
    assert_eq!(manifest.description.links, about.links);

    // The notice names the risk in words a reader cannot miss.
    let notice = manifest.notice.expect("a notice");
    for words in ["terms of use", "close", "copy protection"] {
        assert!(notice.contains(words), "the notice leaves out {words:?}");
    }
    // Every address the provider itself takes as a link, azmusic takes
    // too once it goes by these patterns.
    for link in &about.links {
        let address = format!("https://{}{}", link.host, link.path);
        let id = match link.kind {
            azmusic_provider_remote::LinkKind::Playlist => "0a1b2c3d-0000-4000-8000-00000000abcd",
            _ => "9001",
        };
        assert!(
            provider.link_target(&format!("{address}{id}")).is_some(),
            "{address}"
        );
    }
}
