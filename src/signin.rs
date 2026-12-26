// SPDX-FileCopyrightText: 2026 Azalea224 and azmusic contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The two ways of signing in to Tidal, each as one of Tidal's own
//! applications (`client.rs`).
//!
//! **By an address copied back** (the authorization code flow with a
//! proof key). Tidal's page sends the browser on to an address of Tidal's
//! own application, which on a computer is a page that says nothing was
//! found there. That address carries the code, so the user copies it out
//! of the browser's address bar and pastes it here. No program listens
//! for it, and none could: the address is Tidal's.
//!
//! **By a short code** (the device flow): Tidal names a page and a code
//! to type there, and is asked every few seconds whether that has been
//! done.
//!
//! The pasted address and the codes are as secret as a password until
//! they are spent: nothing here puts one in an error, a log line or a
//! `Debug`.

use std::time::Duration;

use azmusic_provider::{LinkSignIn, ProviderError, Result, SignInMethod};
use serde::{Deserialize, Serialize};
use tokio::time::Instant;

use crate::client::{self, Application};
use crate::tokens;

/// Where Tidal's page sends the browser when the sign-in is done: an
/// address of Tidal's application for Android, which is the one this
/// application is registered with.
const REDIRECT: &str = "https://tidal.com/android/login/auth";
const REDIRECT_HOST: &str = "tidal.com";
/// The page a sign-in by address begins on.
const PAGE: &str = "https://login.tidal.com/authorize";
/// What a sign-in asks leave for, as Tidal's applications write it.
const ASKED: &str = "r_usr w_usr w_sub";
/// The same as it is written when a code from an address is exchanged:
/// with the plus signs spelled out, which is how the clients that are
/// known to work send it.
const ASKED_WITH_A_CODE: &str = "r_usr+w_usr+w_sub";
/// How long a sign-in by address may take: Tidal does not say, so this
/// is the add-on's own patience.
const ADDRESS_TIME: Duration = Duration::from_secs(10 * 60);
/// How many characters a state is: sixteen random bytes, written for an
/// address.
const STATE_LENGTH: usize = 22;
/// The most characters a code may have.
const MOST_CODE: usize = 4096;

const NOT_THE_ADDRESS: &str = "That is not an address of Tidal's. After you have signed in, the \
     browser shows a page at tidal.com, which may say that nothing was found. Copy that page's \
     whole address from the address bar and paste it here.";
const NO_CODE: &str = "That address carries no sign-in code. Copy the whole address the browser \
     ended at, to its very end, and paste it again. If the address in the browser has no \
     \"code=\" in it at all, Tidal's page has changed it: sign in with a code instead.";
const FROM_BEFORE: &str = "That address is from an earlier sign-in. Open the sign-in page again \
     and copy the address that one ends at.";

/// One of the two ways of signing in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Way {
    /// A page to sign in on, and the address it ends at to copy back:
    /// [`SignInMethod::PastedLink`]. Said to be given every quality the
    /// subscription has.
    Address,
    /// A page and a short code to type there: [`SignInMethod::Link`].
    /// Said to be given AAC at most, whatever the subscription.
    Code,
}

impl Way {
    /// The application of Tidal's this way signs in as.
    pub(crate) fn application(self) -> Application {
        match self {
            Self::Address => client::BY_ADDRESS,
            Self::Code => client::BY_CODE,
        }
    }

    /// What the provider interface calls it.
    pub(crate) fn method(self) -> SignInMethod {
        match self {
            Self::Address => SignInMethod::PastedLink,
            Self::Code => SignInMethod::Link,
        }
    }

    /// The form a refresh token is exchanged with.
    pub(crate) fn renewal(self, refresh_token: &str) -> Vec<(&'static str, &str)> {
        let application = self.application();
        let mut form = vec![
            ("client_id", application.id),
            ("refresh_token", refresh_token),
            ("grant_type", "refresh_token"),
            ("scope", ASKED),
        ];
        if !application.secret.is_empty() {
            form.push(("client_secret", application.secret));
        }
        form
    }
}

fn other(words: &str) -> ProviderError {
    ProviderError::Other(words.to_owned())
}

/// `bytes` random bytes.
fn random(bytes: usize) -> Result<Vec<u8>> {
    let mut buffer = vec![0u8; bytes];
    openssl::rand::rand_bytes(&mut buffer)
        .map_err(|_| other("the system gave no random numbers"))?;
    Ok(buffer)
}

/// Base64 with the alphabet for addresses and no padding.
fn base64url(bytes: &[u8]) -> String {
    openssl::base64::encode_block(bytes)
        .trim_end_matches('=')
        .replace('+', "-")
        .replace('/', "_")
}

/// The challenge that goes with a proof key: its SHA-256.
fn challenge(verifier: &str) -> String {
    base64url(&openssl::sha::sha256(verifier.as_bytes()))
}

/// A sign-in by address that has begun.
pub(crate) struct ByAddress {
    /// The proof key: only whoever holds it can spend the code.
    verifier: String,
    /// What the page is asked to hand back with the code.
    state: String,
    /// A made-up name for this computer's sign-in, as Tidal's own
    /// applications send one.
    unique_key: String,
    /// When it is given up.
    pub(crate) deadline: Instant,
}

impl std::fmt::Debug for ByAddress {
    /// Never prints the proof key.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ByAddress(..)")
    }
}

impl ByAddress {
    /// Makes a proof key and says which page to open. Tidal is asked
    /// nothing, and the page says nothing of how long it waits: this
    /// add-on waits [`ADDRESS_TIME`].
    pub(crate) fn begin() -> Result<(Self, String)> {
        let verifier = base64url(&random(32)?);
        let state = base64url(&random(16)?);
        let unique_key: String = random(8)?
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let code_challenge = challenge(&verifier);
        let mut page =
            url::Url::parse(PAGE).map_err(|_| other("the sign-in page's address is not one"))?;
        page.query_pairs_mut()
            .append_pair("response_type", "code")
            .append_pair("redirect_uri", REDIRECT)
            .append_pair("client_id", Way::Address.application().id)
            .append_pair("lang", "EN")
            .append_pair("appMode", "android")
            .append_pair("client_unique_key", &unique_key)
            .append_pair("code_challenge", &code_challenge)
            .append_pair("code_challenge_method", "S256")
            .append_pair("restrict_signup", "true")
            .append_pair("state", &state);
        let begun = Self {
            verifier,
            state,
            unique_key,
            deadline: Instant::now() + ADDRESS_TIME,
        };
        Ok((begun, page.into()))
    }

    /// The code in the address the user pasted. The address has to be one
    /// of Tidal's; white space anywhere in it, quotation marks around it
    /// and a missing `https://` are forgiven.
    ///
    /// Which page of Tidal's it is does not matter, and the code may be in
    /// the query or after the `#`: the first real sign-in (2026-12-26)
    /// ended at a page whose address this add-on refused for not being
    /// `/android/login/auth`, and Tidal's site is free to send a browser on
    /// from there. Nothing is lost by taking it: a code is worth something
    /// only with this sign-in's proof key, and Tidal says whether it is one.
    ///
    /// The state is held to this much: one that is another sign-in's of
    /// this add-on is refused. One that is missing, or that is nothing
    /// this add-on would have made, is let through, because it is not
    /// known whether Tidal hands the state back at all, and the proof key
    /// already keeps a code from another sign-in from being spent here.
    pub(crate) fn code_in(&self, pasted: &str) -> Result<String> {
        let text: String = pasted.chars().filter(|c| !c.is_whitespace()).collect();
        let text = text.trim_matches(|c| matches!(c, '"' | '\'' | '<' | '>' | '`'));
        let whole = if text.contains("://") {
            text.to_owned()
        } else {
            format!("https://{text}")
        };
        let address = url::Url::parse(&whole).map_err(|_| other(NOT_THE_ADDRESS))?;
        let host = address.host_str().unwrap_or_default();
        let ours = matches!(address.scheme(), "https" | "http")
            && (host == REDIRECT_HOST
                || host
                    .strip_suffix(REDIRECT_HOST)
                    .is_some_and(|before| before.ends_with('.')));
        if !ours {
            return Err(other(NOT_THE_ADDRESS));
        }
        // What follows a `#` is read as a query too, with or without a
        // path of its own before a `?`.
        let fragment = address.fragment().unwrap_or_default();
        let fragment = fragment
            .split_once('?')
            .map_or(fragment, |(_, after)| after);
        let given = |name: &str| {
            address
                .query_pairs()
                .chain(url::form_urlencoded::parse(fragment.as_bytes()))
                .find(|(key, value)| key == name && !value.is_empty())
                .map(|(_, value)| value.into_owned())
        };
        if let Some(why) = given("error") {
            let why: String = why
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
                .take(40)
                .collect();
            return Err(ProviderError::Other(format!(
                "Tidal did not sign you in ({why})"
            )));
        }
        let Some(code) = given("code").filter(|code| code.len() <= MOST_CODE) else {
            return Err(other(NO_CODE));
        };
        if let Some(state) = given("state")
            && state != self.state
            && looks_like_a_state(&state)
        {
            return Err(other(FROM_BEFORE));
        }
        Ok(code)
    }

    /// The form the code is exchanged with.
    pub(crate) fn exchange(&self, code: &str) -> Vec<(&'static str, String)> {
        [
            ("code", code),
            ("client_id", Way::Address.application().id),
            ("grant_type", "authorization_code"),
            ("redirect_uri", REDIRECT),
            ("scope", ASKED_WITH_A_CODE),
            ("code_verifier", &self.verifier),
            ("client_unique_key", &self.unique_key),
        ]
        .into_iter()
        .map(|(name, value)| (name, value.to_owned()))
        .collect()
    }
}

/// Whether `text` could be a state this add-on made.
fn looks_like_a_state(text: &str) -> bool {
    text.len() == STATE_LENGTH
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// A sign-in by code that has begun.
pub(crate) struct ByCode {
    /// What Tidal is asked about. Whoever holds it gets the tokens.
    device_code: String,
    /// How long to wait between two questions.
    pub(crate) every: Duration,
    /// When Tidal gives up on it.
    pub(crate) deadline: Instant,
}

impl std::fmt::Debug for ByCode {
    /// Never prints the code Tidal is asked about.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ByCode(..)")
    }
}

impl ByCode {
    /// Asks Tidal for a code and the page to type it on. `auth` is where
    /// Tidal's sign-in service is, without a slash at the end.
    pub(crate) async fn begin(http: &reqwest::Client, auth: &str) -> Result<(Self, LinkSignIn)> {
        let application = Way::Code.application();
        let mut form = vec![("client_id", application.id), ("scope", ASKED)];
        if !application.secret.is_empty() {
            form.push(("client_secret", application.secret));
        }
        let said = tokens::post(http, &format!("{auth}/device_authorization"), &form).await?;
        match said.status {
            200..=299 => {}
            400 | 401 | 403 => {
                return Err(ProviderError::Other(format!(
                    "Tidal no longer offers this add-on the sign-in by a code ({}). Use the \
                     sign-in that ends at an address to copy back.",
                    said.why()
                )));
            }
            429 => return Err(ProviderError::RateLimited),
            status => {
                return Err(ProviderError::Network(format!(
                    "Tidal's sign-in answered with status {status}"
                )));
            }
        }
        let unreadable =
            || ProviderError::Incompatible("Tidal's answer named no code to sign in by".to_owned());
        let answer = said.answer.ok_or_else(unreadable)?;
        let text = |name: &str| answer[name].as_str().filter(|text| !text.is_empty());
        let device_code = text("deviceCode")
            .filter(|code| code.len() <= MOST_CODE)
            .ok_or_else(unreadable)?;
        // Shown to the user and typed by them: letters, digits and a
        // dash are all such a code is made of.
        let user_code = text("userCode")
            .filter(|code| {
                code.len() <= 32 && code.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
            .ok_or_else(unreadable)?;
        let page = text("verificationUriComplete")
            .or_else(|| text("verificationUri"))
            .and_then(page_of_tidals)
            .ok_or_else(|| {
                ProviderError::Incompatible(
                    "Tidal named a page to sign in on that is not one of its own".to_owned(),
                )
            })?;
        let life = Duration::from_secs(answer["expiresIn"].as_u64().unwrap_or(300).clamp(1, 1800));
        let every = Duration::from_secs(answer["interval"].as_u64().unwrap_or(2).clamp(1, 30));
        let link = LinkSignIn {
            url: page,
            code: Some(user_code.to_owned()),
            expires_in: life,
        };
        let begun = Self {
            device_code: device_code.to_owned(),
            every,
            deadline: Instant::now() + life,
        };
        Ok((begun, link))
    }

    /// The form Tidal is asked with whether the code has been typed.
    pub(crate) fn poll(&self) -> Vec<(&'static str, &str)> {
        let application = Way::Code.application();
        let mut form = vec![
            ("client_id", application.id),
            ("device_code", self.device_code.as_str()),
            ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
            ("scope", ASKED),
        ];
        if !application.secret.is_empty() {
            form.push(("client_secret", application.secret));
        }
        form
    }
}

/// The page Tidal named, as an address a browser opens: Tidal writes it
/// without `https://`. `None` for anything that is not a page of Tidal's
/// over `https`, since it is handed to the desktop to open.
fn page_of_tidals(named: &str) -> Option<String> {
    let whole = if named.contains("://") {
        named.to_owned()
    } else {
        format!("https://{named}")
    };
    let page = url::Url::parse(&whole).ok()?;
    let host = page.host_str()?;
    let tidals = host == "tidal.com" || host.ends_with(".tidal.com");
    (page.scheme() == "https" && tidals && page.username().is_empty() && page.port().is_none())
        .then(|| page.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parameter(address: &str, name: &str) -> Option<String> {
        url::Url::parse(address)
            .ok()?
            .query_pairs()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.into_owned())
    }

    #[test]
    fn the_challenge_is_the_one_the_specification_gives() {
        // RFC 7636, appendix B.
        assert_eq!(
            challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn the_page_is_tidals_and_asks_as_its_application_does() {
        let (begun, page) = ByAddress::begin().unwrap();
        assert!(page.starts_with("https://login.tidal.com/authorize?"));
        let said = |name: &str| parameter(&page, name).unwrap_or_default();
        assert_eq!(said("response_type"), "code");
        assert_eq!(said("redirect_uri"), REDIRECT);
        assert_eq!(said("client_id"), client::BY_ADDRESS.id);
        assert_eq!(said("appMode"), "android");
        assert_eq!(said("code_challenge_method"), "S256");
        assert_eq!(said("code_challenge"), challenge(&begun.verifier));
        assert_eq!(said("state"), begun.state);
        assert!(looks_like_a_state(&begun.state));
        assert_eq!(said("client_unique_key").len(), 16);
        // The proof key itself goes nowhere near the page.
        assert!(!page.contains(&begun.verifier));
        assert!(!page.contains(client::BY_ADDRESS.secret));

        let (again, other) = ByAddress::begin().unwrap();
        assert_ne!(again.verifier, begun.verifier);
        assert_ne!(other, page);
    }

    #[test]
    fn the_code_is_read_out_of_the_address_however_it_was_copied() {
        let (begun, _) = ByAddress::begin().unwrap();
        let state = &begun.state;
        for pasted in [
            format!("https://tidal.com/android/login/auth?code=made-up-code&state={state}"),
            format!("  https://tidal.com/android/login/auth?code=made-up-code&state={state}\n"),
            format!("tidal.com/android/login/auth?state={state}&code=made-up-code&lang=en"),
            "\"https://www.tidal.com/android/login/auth/?code=made-up-code\"".to_owned(),
            // Broken over two lines by whatever it was copied through.
            format!("https://tidal.com/android/login/auth?code=made-\n  up-code&state={state}"),
            // A state that is nobody's: Tidal's own word for none.
            "https://tidal.com/android/login/auth?code=made-up-code&state=na".to_owned(),
            "<http://tidal.com/android/login/auth?code=made-up-code>".to_owned(),
            // Tidal's site sent the browser on to another of its pages.
            format!("https://tidal.com/us/android/login/auth?code=made-up-code&state={state}"),
            format!("https://tidal.com/android/login?code=made-up-code&state={state}"),
            "https://listen.tidal.com/login/auth?lang=en&code=made-up-code".to_owned(),
            // The code after the `#`, alone or behind a path of its own.
            format!("https://tidal.com/android/login/auth#code=made-up-code&state={state}"),
            "https://tidal.com/#/login/auth?code=made-up-code".to_owned(),
        ] {
            assert_eq!(
                begun.code_in(&pasted).ok().as_deref(),
                Some("made-up-code"),
                "{pasted}"
            );
        }
    }

    #[test]
    fn another_address_is_refused_without_being_repeated() {
        let (begun, page) = ByAddress::begin().unwrap();
        let (before, _) = ByAddress::begin().unwrap();
        let state = &begun.state;
        for (pasted, wanted) in [
            (String::new(), NOT_THE_ADDRESS),
            ("made-up-code".to_owned(), NOT_THE_ADDRESS),
            // The page the sign-in began on, not the one it ends at.
            (page.clone(), NO_CODE),
            // Where Tidal's site may leave a browser, the code gone.
            ("https://tidal.com/404".to_owned(), NO_CODE),
            (
                "https://nottidal.com/android/login/auth?code=made-up-code".to_owned(),
                NOT_THE_ADDRESS,
            ),
            (
                format!("https://tidal.example/android/login/auth?code=made-up-code&state={state}"),
                NOT_THE_ADDRESS,
            ),
            (
                "https://tidal.com.example/android/login/auth?code=made-up-code".to_owned(),
                NOT_THE_ADDRESS,
            ),
            (
                "file:///tidal.com/android/login/auth?code=made-up-code".to_owned(),
                NOT_THE_ADDRESS,
            ),
            (
                format!("https://tidal.com/android/login/auth?state={state}"),
                NO_CODE,
            ),
            (
                format!("https://tidal.com/android/login/auth?code=&state={state}"),
                NO_CODE,
            ),
            (
                format!(
                    "https://tidal.com/android/login/auth?code=made-up-code&state={}",
                    before.state
                ),
                FROM_BEFORE,
            ),
        ] {
            let error = begun.code_in(&pasted).expect_err(&pasted);
            assert_eq!(error, other(wanted), "{pasted}");
            let words = format!("{error} {error:?}");
            assert!(!words.contains("made-up-code"), "{words}");
            assert!(!words.contains(state.as_str()), "{words}");
        }

        let refused = "https://tidal.com/android/login/auth?error=access_denied&error_description=made-up-words";
        let error = begun.code_in(refused).unwrap_err();
        assert_eq!(error, other("Tidal did not sign you in (access_denied)"));
    }

    #[test]
    fn the_exchange_sends_the_proof_key_and_no_secret() {
        let (begun, _) = ByAddress::begin().unwrap();
        let form = begun.exchange("made-up-code");
        let field = |name: &str| {
            form.iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.as_str())
        };
        assert_eq!(field("grant_type"), Some("authorization_code"));
        assert_eq!(field("code"), Some("made-up-code"));
        assert_eq!(field("code_verifier"), Some(begun.verifier.as_str()));
        assert_eq!(field("redirect_uri"), Some(REDIRECT));
        assert_eq!(field("client_secret"), None);
    }

    #[test]
    fn only_a_page_of_tidals_is_opened() {
        assert_eq!(
            page_of_tidals("link.tidal.com/ABCDE").as_deref(),
            Some("https://link.tidal.com/ABCDE")
        );
        assert_eq!(
            page_of_tidals("https://tidal.com/link").as_deref(),
            Some("https://tidal.com/link")
        );
        for other in [
            "http://link.tidal.com/ABCDE",
            "link.tidal.com.example/ABCDE",
            "nottidal.com/ABCDE",
            "file:///etc/passwd",
            "https://someone@link.tidal.com/ABCDE",
            "https://link.tidal.com:8443/ABCDE",
            "javascript:alert(1)",
            "",
        ] {
            assert_eq!(page_of_tidals(other), None, "{other}");
        }
    }

    #[test]
    fn debug_prints_no_key_and_no_code() {
        let (begun, _) = ByAddress::begin().unwrap();
        let by_code = ByCode {
            device_code: "made-up-device-code".to_owned(),
            every: Duration::from_secs(2),
            deadline: Instant::now(),
        };
        let shown = format!("{begun:?} {by_code:?}");
        assert!(!shown.contains(&begun.verifier) && !shown.contains(&begun.state));
        assert!(!shown.contains("made-up"), "{shown}");
        let form = format!("{:?}", Way::Code);
        assert_eq!(form, "Code");
    }

    #[test]
    fn a_way_is_kept_as_a_word_and_never_as_an_id() {
        assert_eq!(serde_json::to_string(&Way::Address).unwrap(), "\"address\"");
        assert_eq!(serde_json::to_string(&Way::Code).unwrap(), "\"code\"");
        assert_eq!(Way::Address.method(), SignInMethod::PastedLink);
        assert_eq!(Way::Code.method(), SignInMethod::Link);
        let renewal = Way::Code.renewal("made-up-refresh");
        assert!(renewal.contains(&("grant_type", "refresh_token")));
        assert!(renewal.contains(&("refresh_token", "made-up-refresh")));
        assert!(renewal.contains(&("client_id", client::BY_CODE.id)));
    }
}
