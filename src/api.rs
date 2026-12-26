// SPDX-FileCopyrightText: 2026 Azalea224 and azmusic contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The one that really asks Tidal: who is signed in, their tokens and
//! renewing them, and every request to the interface Tidal's own
//! applications use.
//!
//! Signed out, nothing is sent and everything is
//! [`ProviderError::AuthRequired`]. Signed in, a request carries the
//! access token in its `Authorization` header and the account's country
//! in its address, and nothing else that is about the user. Tidal's own
//! words never leave here: a refusal becomes fixed words of this add-on's,
//! because Tidal's can repeat what it was asked, and the HTTP library's
//! name the address.

use std::sync::{Arc, RwLock};
use std::time::Duration;

use async_trait::async_trait;
use azmusic_provider::{Account, AuthState, ProviderError, Result, SecretStore};
use serde_json::Value;
use tokio::sync::MutexGuard;
use tokio::time::Instant;

use crate::ask::{Ask, Verb};
use crate::signin::Way;
use crate::tokens::{self, Denied, Granted, Kept};
use crate::{PROVIDER_ID, http};

/// The most one answer may weigh. A page of five hundred favourites is a
/// few megabytes.
const MOST_ANSWER: usize = 16 * 1024 * 1024;
/// The country asked as while Tidal has not said which the account is
/// in. A catalogue is some country's, and a request without one is
/// refused.
const UNSAID_COUNTRY: &str = "US";
/// How long nothing is asked after Tidal says there were too many
/// requests and not for how long, and the longest it is believed about
/// that.
const USUAL_REST: Duration = Duration::from_secs(5);
const LONGEST_REST: Duration = Duration::from_secs(120);
/// The reasons Tidal numbers for not giving out a song. They come with
/// status 401 as a spent token does, and are no reason to renew one.
const NOT_GIVEN: std::ops::RangeInclusive<u64> = 4000..=4999;

/// Where Tidal is. The defaults are Tidal's own; a test points them at a
/// stand-in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Places {
    /// The sign-in service, without a slash at the end.
    pub auth: String,
    /// The interface, without a slash at the end.
    pub api: String,
    /// Where pictures are, besides Tidal's own addresses: a cover is
    /// fetched from an address that begins so. `None` outside tests.
    pub pictures: Option<String>,
}

impl Default for Places {
    fn default() -> Self {
        Self {
            auth: "https://auth.tidal.com/v1/oauth2".to_owned(),
            api: "https://api.tidal.com/v1".to_owned(),
            pictures: None,
        }
    }
}

/// Who is signed in, as far as this run knows.
#[derive(Debug)]
enum Signed {
    /// The secret store has not been looked in yet.
    Unread,
    /// Nobody.
    Out,
    /// Someone, with their tokens.
    In(Kept),
    /// Someone was, and Tidal no longer takes their tokens.
    Expired,
}

/// What one request is made with.
struct Token {
    value: String,
    country: String,
}

/// What came back from one request.
struct Answer {
    status: u16,
    body: Vec<u8>,
    /// Its `ETag`.
    tag: Option<String>,
    /// How long Tidal asks to be left alone, where it said.
    rest: Option<Duration>,
}

/// One request, as [`Api::once`] takes it.
struct Request<'a> {
    method: reqwest::Method,
    path: &'a str,
    query: &'a [(&'a str, &'a str)],
    /// Sent as a form, where there is one.
    form: Option<&'a [(&'a str, &'a str)]>,
    /// Sent as `If-None-Match`.
    tag: Option<&'a str>,
}

/// Tidal, asked as whoever is signed in.
pub(crate) struct Api {
    http: Option<reqwest::Client>,
    places: Places,
    secrets: Arc<dyn SecretStore>,
    /// Held while the sign-in is read, renewed or changed, so that two
    /// requests that find the token stale renew it once.
    signed: tokio::sync::Mutex<Signed>,
    /// Tidal's number for whoever is signed in, for [`Ask::user`], which
    /// cannot wait for the lock above. Only written with that lock held.
    user: RwLock<Option<String>>,
    /// Until when nothing is asked, after Tidal said there were too many
    /// requests.
    resting: std::sync::Mutex<Option<Instant>>,
}

impl std::fmt::Debug for Api {
    /// Where Tidal is, and nothing of who is signed in.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Api")
            .field("places", &self.places)
            .finish_non_exhaustive()
    }
}

fn unreadable() -> ProviderError {
    ProviderError::Incompatible("Tidal's answer could not be read".to_owned())
}

impl Api {
    pub(crate) fn new(secrets: Arc<dyn SecretStore>, places: Places) -> Self {
        let trimmed = |address: String| address.trim_end_matches('/').to_owned();
        Self {
            http: http::client(),
            places: Places {
                auth: trimmed(places.auth),
                api: trimmed(places.api),
                pictures: places.pictures,
            },
            secrets,
            signed: tokio::sync::Mutex::new(Signed::Unread),
            user: RwLock::new(None),
            resting: std::sync::Mutex::new(None),
        }
    }

    pub(crate) fn places(&self) -> &Places {
        &self.places
    }

    /// The client every request goes through.
    pub(crate) fn http(&self) -> Result<&reqwest::Client> {
        self.http.as_ref().ok_or_else(|| {
            ProviderError::Other("this computer's TLS could not be set up".to_owned())
        })
    }

    /// Where a code or a refresh token is exchanged for tokens.
    pub(crate) fn token_url(&self) -> String {
        format!("{}/token", self.places.auth)
    }

    /// Who is signed in, looking in the secret store the first time.
    async fn signed(&self) -> MutexGuard<'_, Signed> {
        let mut signed = self.signed.lock().await;
        if matches!(*signed, Signed::Unread) {
            let read = match self.secrets.load(PROVIDER_ID).await {
                Ok(Some(kept)) => match serde_json::from_str::<Kept>(&kept) {
                    Ok(kept) if tokens::is_number(&kept.user) => Signed::In(kept),
                    Ok(_) | Err(_) => {
                        tracing::warn!("the kept Tidal sign-in could not be read");
                        Signed::Out
                    }
                },
                Ok(None) => Signed::Out,
                Err(error) => {
                    tracing::warn!(%error, "could not look for a kept Tidal sign-in");
                    Signed::Out
                }
            };
            self.set(&mut signed, read);
        }
        signed
    }

    /// Changes who is signed in. Only ever called with the lock held,
    /// which `signed` being a guard's shows.
    fn set(&self, signed: &mut Signed, now: Signed) {
        let user = match &now {
            Signed::In(kept) => Some(kept.user.clone()),
            _ => None,
        };
        *self
            .user
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = user;
        *signed = now;
    }

    /// Writes the sign-in to the secret store.
    async fn keep(&self, kept: &Kept) {
        let Ok(text) = serde_json::to_string(kept) else {
            return;
        };
        if let Err(error) = self.secrets.save(PROVIDER_ID, &text).await {
            // Signed in all the same, until azmusic closes.
            tracing::warn!(%error, "the Tidal sign-in could not be kept for next time");
        }
    }

    /// Who is signed in, for showing. Asks Tidal nothing.
    pub(crate) async fn state(&self) -> AuthState {
        match &*self.signed().await {
            Signed::In(kept) => AuthState::SignedIn(kept.account()),
            Signed::Expired => AuthState::Expired,
            Signed::Out | Signed::Unread => AuthState::SignedOut,
        }
    }

    /// Fails unless someone is signed in. Asks Tidal nothing.
    pub(crate) async fn signed_in(&self) -> Result<()> {
        match &*self.signed().await {
            Signed::In(_) => Ok(()),
            Signed::Expired => Err(ProviderError::AuthExpired),
            Signed::Out | Signed::Unread => Err(ProviderError::AuthRequired),
        }
    }

    /// The way whoever is signed in signed in.
    pub(crate) async fn way(&self) -> Option<Way> {
        match &*self.signed().await {
            Signed::In(kept) => Some(kept.way),
            _ => None,
        }
    }

    /// Forgets the sign-in, here and in the secret store.
    pub(crate) async fn forget(&self) -> Result<()> {
        let mut signed = self.signed().await;
        self.set(&mut signed, Signed::Out);
        self.secrets
            .clear(PROVIDER_ID)
            .await
            .map_err(|error| ProviderError::Other(error.to_string()))
    }

    /// Exchanges the refresh token for a new access token. The lock on
    /// who is signed in is held meanwhile.
    async fn refresh(&self, signed: &mut Signed) -> Result<()> {
        let Signed::In(kept) = signed else {
            return Err(ProviderError::AuthRequired);
        };
        let Some(refresh_token) = kept.refresh_token.clone() else {
            self.set(signed, Signed::Expired);
            return Err(ProviderError::AuthExpired);
        };
        let form = kept.way.renewal(&refresh_token);
        match tokens::ask(self.http()?, &self.token_url(), &form).await {
            Ok(granted) => {
                kept.renew(granted);
                if kept.country.is_none()
                    && let Ok((_, Some(country))) = self.session(&kept.access_token).await
                {
                    kept.country = Some(country);
                }
                let kept = kept.clone();
                self.keep(&kept).await;
                tracing::debug!("the Tidal sign-in was renewed");
                Ok(())
            }
            Err(Denied::Refused(why)) => {
                tracing::debug!(why, "Tidal refused to renew the sign-in");
                self.set(signed, Signed::Expired);
                Err(ProviderError::AuthExpired)
            }
            Err(Denied::Failed(error)) => Err(error),
        }
    }

    /// The token to make a request with, renewed first if it is about to
    /// run out.
    async fn token(&self) -> Result<Token> {
        let mut signed = self.signed().await;
        if matches!(&*signed, Signed::In(kept) if kept.is_stale()) {
            self.refresh(&mut signed).await?;
        }
        match &*signed {
            Signed::In(kept) => Ok(Token {
                value: kept.access_token.clone(),
                country: kept
                    .country
                    .clone()
                    .unwrap_or_else(|| UNSAID_COUNTRY.to_owned()),
            }),
            Signed::Expired => Err(ProviderError::AuthExpired),
            Signed::Out | Signed::Unread => Err(ProviderError::AuthRequired),
        }
    }

    /// After Tidal answered 401 to `token`: gets another, unless someone
    /// else already has.
    async fn renew_after_refusal(&self, token: &Token) -> Result<()> {
        let mut signed = self.signed().await;
        if matches!(&*signed, Signed::In(kept) if kept.access_token == token.value) {
            self.refresh(&mut signed).await?;
        }
        Ok(())
    }

    /// How long nothing is to be asked, if Tidal asked for a rest that is
    /// not over.
    fn rests(&self) -> bool {
        let mut resting = self
            .resting
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match *resting {
            Some(until) if until > Instant::now() => true,
            _ => {
                *resting = None;
                false
            }
        }
    }

    fn rest(&self, asked: Option<Duration>) {
        let rest = asked.unwrap_or(USUAL_REST).min(LONGEST_REST);
        *self
            .resting
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(Instant::now() + rest);
    }

    /// One request with `token`, and what came back. `country` is left
    /// out for the one question that is asked before it is known.
    async fn once(
        &self,
        token: &str,
        country: Option<&str>,
        asked: &Request<'_>,
    ) -> Result<Answer> {
        // A path is made of fixed words and checked ids by whoever asks;
        // one that could lead elsewhere is refused all the same.
        let plain = asked.path.starts_with('/')
            && !asked.path.contains("..")
            && !asked.path.contains(['?', '#', '\\', '@'])
            && !asked.path.starts_with("//");
        let address = format!("{}{}", self.places.api, asked.path);
        let mut url = url::Url::parse(&address)
            .ok()
            .filter(|_| plain)
            .ok_or_else(|| ProviderError::Other("that is no address of Tidal's".to_owned()))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.extend_pairs(asked.query);
            if let Some(country) = country
                && !asked.query.iter().any(|(name, _)| *name == "countryCode")
            {
                pairs.append_pair("countryCode", country);
            }
        }
        if url.query() == Some("") {
            url.set_query(None);
        }
        let mut request = self
            .http()?
            .request(asked.method.clone(), url)
            .bearer_auth(token)
            .header(reqwest::header::ACCEPT, "application/json");
        if let Some(form) = asked.form {
            let body = url::form_urlencoded::Serializer::new(String::new())
                .extend_pairs(form)
                .finish();
            request = request
                .header(
                    reqwest::header::CONTENT_TYPE,
                    "application/x-www-form-urlencoded",
                )
                .body(body);
        }
        if let Some(tag) = asked.tag {
            request = request.header(reqwest::header::IF_NONE_MATCH, tag);
        }
        let response = request
            .send()
            .await
            .map_err(|error| http::unreachable(&error))?;
        let status = response.status().as_u16();
        let header = |name: reqwest::header::HeaderName| {
            response
                .headers()
                .get(name)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned)
        };
        let tag = header(reqwest::header::ETAG);
        let rest = header(reqwest::header::RETRY_AFTER)
            .and_then(|seconds| seconds.trim().parse().ok())
            .map(Duration::from_secs);
        let body = http::read(response, MOST_ANSWER).await?;
        Ok(Answer {
            status,
            body,
            tag,
            rest,
        })
    }

    /// Asks as whoever is signed in, renewing the token once if Tidal no
    /// longer takes it, and puts what Tidal says no with into this
    /// add-on's words.
    async fn ask(&self, asked: Request<'_>) -> Result<(Value, Option<String>)> {
        let mut token = self.token().await?;
        if self.rests() {
            return Err(ProviderError::RateLimited);
        }
        let mut answer = self
            .once(&token.value, Some(&token.country), &asked)
            .await?;
        if answer.status == 401 && not_given(&answer.body).is_none() {
            self.renew_after_refusal(&token).await?;
            token = self.token().await?;
            answer = self
                .once(&token.value, Some(&token.country), &asked)
                .await?;
        }
        // What is being asked about, and never whose: the first word of
        // the path.
        let about = asked.path.split('/').nth(1).unwrap_or_default();
        let status = answer.status;
        if !(200..=299).contains(&status) {
            tracing::debug!(about, status, "Tidal said no");
        }
        match status {
            200..=299 => {
                if answer.body.iter().all(u8::is_ascii_whitespace) {
                    return Ok((Value::Null, answer.tag));
                }
                let value = serde_json::from_slice(&answer.body).map_err(|_| unreadable())?;
                Ok((value, answer.tag))
            }
            401 => {
                if let Some(reason) = not_given(&answer.body) {
                    return Err(ProviderError::Unplayable(format!(
                        "Tidal does not give this song to this sign-in (its reason {reason})"
                    )));
                }
                // Still, after the renewal above: a token Tidal gave a
                // moment ago and will not take.
                let mut signed = self.signed().await;
                if matches!(&*signed, Signed::In(kept) if kept.access_token == token.value) {
                    self.set(&mut signed, Signed::Expired);
                }
                Err(ProviderError::AuthExpired)
            }
            403 => Err(ProviderError::Other(
                "Tidal does not allow that to this sign-in".to_owned(),
            )),
            404 => Err(ProviderError::NotFound(
                "Tidal has nothing there".to_owned(),
            )),
            412 => Err(ProviderError::Other(
                "what was to be changed has changed at Tidal meanwhile: try again".to_owned(),
            )),
            429 => {
                self.rest(answer.rest);
                Err(ProviderError::RateLimited)
            }
            500..=599 => Err(ProviderError::Network(format!(
                "Tidal answered with status {status}"
            ))),
            _ => Err(ProviderError::Incompatible(format!(
                "Tidal did not take the request (status {status})"
            ))),
        }
    }

    /// Whom a token belongs to and which country they are in, asked with
    /// the token itself: for one that is not kept yet.
    async fn session(&self, token: &str) -> Result<(String, Option<String>)> {
        let asked = Request {
            method: reqwest::Method::GET,
            path: "/sessions",
            query: &[],
            form: None,
            tag: None,
        };
        let answer = self.once(token, None, &asked).await?;
        match answer.status {
            200..=299 => {}
            401 | 403 => {
                return Err(ProviderError::Other(
                    "Tidal gave a sign-in and then did not take it".to_owned(),
                ));
            }
            429 => return Err(ProviderError::RateLimited),
            status => {
                return Err(ProviderError::Network(format!(
                    "Tidal answered with status {status}"
                )));
            }
        }
        let said: Value = serde_json::from_slice(&answer.body).map_err(|_| unreadable())?;
        let user = tokens::number(&said["userId"]).ok_or_else(|| {
            ProviderError::Incompatible("Tidal's answer about the sign-in names nobody".to_owned())
        })?;
        Ok((user, country_of(&said["countryCode"])))
    }

    /// Something about the account that a sign-in can do without, asked
    /// with a token that is not kept yet. `None` for whatever goes wrong.
    async fn aside(&self, token: &str, country: &str, path: &str) -> Option<Value> {
        let asked = Request {
            method: reqwest::Method::GET,
            path,
            query: &[],
            form: None,
            tag: None,
        };
        let answer = self.once(token, Some(country), &asked).await.ok()?;
        if !(200..=299).contains(&answer.status) {
            tracing::debug!(
                status = answer.status,
                "Tidal said little about the account"
            );
            return None;
        }
        serde_json::from_slice(&answer.body).ok()
    }

    /// Finds out whose the tokens of a sign-in that has just been
    /// finished are: what is to be kept of it. Nothing is kept yet.
    pub(crate) async fn whose(&self, granted: Granted, way: Way) -> Result<Kept> {
        let (user, country) = match self.session(&granted.access_token).await {
            Ok(session) => session,
            // The tokens' own answer named the user: that is enough to go
            // on, and the country is asked for again when they are
            // renewed.
            Err(error) => match &granted.user {
                Some(user) => {
                    tracing::debug!(%error, "Tidal did not say which country the account is in");
                    (user.clone(), None)
                }
                None => return Err(error),
            },
        };
        let asked_as = country.as_deref().unwrap_or(UNSAID_COUNTRY);
        let profile = self
            .aside(&granted.access_token, asked_as, &format!("/users/{user}"))
            .await;
        let subscription = self
            .aside(
                &granted.access_token,
                asked_as,
                &format!("/users/{user}/subscription"),
            )
            .await;
        Ok(Kept {
            expires_at: tokens::expiry(granted.expires_in),
            access_token: granted.access_token,
            refresh_token: granted.refresh_token,
            user,
            name: profile.as_ref().map_or_else(nameless, name_of),
            country,
            premium: subscription.as_ref().and_then(pays),
            way,
        })
    }

    /// Takes a sign-in as the one there is, and keeps it.
    pub(crate) async fn adopt(&self, kept: Kept) -> Account {
        let account = kept.account();
        let mut signed = self.signed().await;
        self.keep(&kept).await;
        self.set(&mut signed, Signed::In(kept));
        account
    }
}

fn nameless() -> String {
    "Tidal account".to_owned()
}

/// The name to show for an account: the one its profile shows, else the
/// person's own. Never the name it signs in with, which is as a rule an
/// e-mail address.
fn name_of(profile: &Value) -> String {
    let text = |name: &str| profile[name].as_str().unwrap_or_default().trim();
    let shown = text("profileName");
    let name = if shown.is_empty() {
        format!("{} {}", text("firstName"), text("lastName"))
    } else {
        shown.to_owned()
    };
    let name: String = name
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(80)
        .collect();
    if name.is_empty() { nameless() } else { name }
}

/// Whether the account pays, as far as its subscription says.
fn pays(subscription: &Value) -> Option<bool> {
    if let Some(pays) = subscription["premiumAccess"].as_bool() {
        return Some(pays);
    }
    let kind = subscription["subscription"]["type"].as_str()?;
    (!kind.is_empty()).then(|| !kind.eq_ignore_ascii_case("FREE"))
}

/// A country as Tidal names one: two letters.
fn country_of(value: &Value) -> Option<String> {
    value
        .as_str()
        .filter(|code| code.len() == 2 && code.bytes().all(|b| b.is_ascii_alphabetic()))
        .map(str::to_ascii_uppercase)
}

/// Tidal's number for why a song is not given out, if that is what an
/// answer says.
fn not_given(body: &[u8]) -> Option<u64> {
    let said: Value = serde_json::from_slice(body).ok()?;
    let reason = &said["subStatus"];
    let reason = reason.as_u64().or_else(|| {
        // Written as 4005.0 it is the same number.
        reason
            .as_f64()
            .filter(|number| number.fract() == 0.0 && *number >= 0.0 && *number < 1e9)
            .map(|number| number as u64)
    })?;
    NOT_GIVEN.contains(&reason).then_some(reason)
}

#[async_trait]
impl Ask for Api {
    async fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<Value> {
        self.get_tagged(path, query).await.map(|(value, _)| value)
    }

    async fn get_tagged(
        &self,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<(Value, Option<String>)> {
        self.ask(Request {
            method: reqwest::Method::GET,
            path,
            query,
            form: None,
            tag: None,
        })
        .await
    }

    async fn send(
        &self,
        verb: Verb,
        path: &str,
        query: &[(&str, &str)],
        form: &[(&str, &str)],
        tag: Option<&str>,
    ) -> Result<Value> {
        let method = match verb {
            Verb::Post => reqwest::Method::POST,
            Verb::Put => reqwest::Method::PUT,
            Verb::Delete => reqwest::Method::DELETE,
        };
        // Something to delete is named by the path alone.
        let form = (verb != Verb::Delete || !form.is_empty()).then_some(form);
        self.ask(Request {
            method,
            path,
            query,
            form,
            tag,
        })
        .await
        .map(|(value, _)| value)
    }

    fn user(&self) -> Option<String> {
        self.user
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_name_is_the_profiles_or_the_persons_and_never_the_login() {
        let all = json!({ "profileName": "  Made Up ", "firstName": "Ma", "lastName": "De",
            "username": "made.up@example.invalid" });
        assert_eq!(name_of(&all), "Made Up");
        let person =
            json!({ "firstName": "Ma", "lastName": "De", "username": "x@example.invalid" });
        assert_eq!(name_of(&person), "Ma De");
        let first = json!({ "firstName": "Ma", "lastName": null });
        assert_eq!(name_of(&first), "Ma");
        let login = json!({ "username": "made.up@example.invalid" });
        assert_eq!(name_of(&login), "Tidal account");
        assert_eq!(name_of(&json!("odd")), "Tidal account");
    }

    #[test]
    fn whether_an_account_pays_is_read_or_left_unsaid() {
        assert_eq!(pays(&json!({ "premiumAccess": true })), Some(true));
        assert_eq!(pays(&json!({ "premiumAccess": false })), Some(false));
        assert_eq!(
            pays(&json!({ "subscription": { "type": "HIFI" } })),
            Some(true)
        );
        assert_eq!(
            pays(&json!({ "subscription": { "type": "FREE" } })),
            Some(false)
        );
        assert_eq!(pays(&json!({ "status": "ACTIVE" })), None);
        assert_eq!(pays(&json!(null)), None);
    }

    #[test]
    fn a_country_is_two_letters() {
        assert_eq!(country_of(&json!("no")), Some("NO".to_owned()));
        for other in [json!("NOR"), json!("N1"), json!(""), json!(47), json!(null)] {
            assert_eq!(country_of(&other), None, "{other}");
        }
    }

    #[test]
    fn a_song_that_is_not_given_is_told_from_a_spent_token() {
        assert_eq!(not_given(br#"{"status":401,"subStatus":4005}"#), Some(4005));
        assert_eq!(
            not_given(br#"{"status":401,"subStatus":4005.0}"#),
            Some(4005)
        );
        for spent in [
            &br#"{"status":401,"subStatus":11003,"userMessage":"made up"}"#[..],
            br#"{"status":401,"subStatus":6001}"#,
            br#"{"status":401}"#,
            b"<html>no</html>",
            b"",
        ] {
            assert_eq!(not_given(spent), None);
        }
    }
}
