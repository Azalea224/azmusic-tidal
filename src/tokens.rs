// SPDX-FileCopyrightText: 2026 Azalea224 and azmusic contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Tokens: asking Tidal's sign-in service for them, and what is kept of a
//! sign-in between runs.
//!
//! A token is only ever sent in a request's body or its `Authorization`
//! header, never in an address, and nothing here puts one in an error or
//! a log line.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use azmusic_provider::{Account, ProviderError};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::http;
use crate::signin::Way;

/// The most an answer of the sign-in service may weigh.
const MOST_ANSWER: usize = 64 * 1024;
/// What an access token is taken to last when the answer does not say.
const UNSAID_LIFE: Duration = Duration::from_secs(60 * 60);
/// The words of the sign-in service for why not that are looked for in an
/// answer that does not name one where such a word belongs.
const KNOWN_WHYS: [&str; 5] = [
    "authorization_pending",
    "slow_down",
    "expired_token",
    "access_denied",
    "invalid_grant",
];

/// What the token endpoint gave.
pub(crate) struct Granted {
    pub(crate) access_token: String,
    pub(crate) refresh_token: Option<String>,
    pub(crate) expires_in: Duration,
    /// Tidal's number for the user, where the answer names it.
    pub(crate) user: Option<String>,
}

impl std::fmt::Debug for Granted {
    /// Never prints a token.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Granted(<redacted>)")
    }
}

/// Why the sign-in service gave nothing.
#[derive(Debug)]
pub(crate) enum Denied {
    /// It answered no: the code, the refresh token or the application was
    /// not accepted, or not yet. With its word for why, such as
    /// `invalid_grant`.
    Refused(String),
    /// It could not be asked, or did not answer in a way to read.
    Failed(ProviderError),
}

/// What the sign-in service said to one request: the status, the answer
/// where it is JSON, and the answer as it came.
pub(crate) struct Said {
    pub(crate) status: u16,
    pub(crate) answer: Option<Value>,
    body: Vec<u8>,
}

impl Said {
    /// Tidal's word for a refusal, cut down to what such a word is made
    /// of. Tidal's sentences are never passed on: only this.
    pub(crate) fn why(&self) -> String {
        let named: String = self
            .answer
            .as_ref()
            .and_then(|answer| answer["error"].as_str())
            .unwrap_or_default()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
            .take(40)
            .collect();
        if !named.is_empty() {
            return named;
        }
        let text = String::from_utf8_lossy(&self.body);
        KNOWN_WHYS
            .iter()
            .find(|known| text.contains(**known))
            .map_or_else(
                || format!("status {}", self.status),
                |known| (*known).to_owned(),
            )
    }
}

/// Posts `form` to an address of the sign-in service and reads what it
/// says.
pub(crate) async fn post(
    client: &reqwest::Client,
    address: &str,
    form: &[(&str, &str)],
) -> Result<Said, ProviderError> {
    let body = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(form)
        .finish();
    let response = client
        .post(address)
        .header(
            reqwest::header::CONTENT_TYPE,
            "application/x-www-form-urlencoded",
        )
        .header(reqwest::header::ACCEPT, "application/json")
        .body(body)
        .send()
        .await
        .map_err(|error| http::unreachable(&error))?;
    let status = response.status().as_u16();
    let body = http::read(response, MOST_ANSWER).await?;
    Ok(Said {
        status,
        answer: serde_json::from_slice(&body).ok(),
        body,
    })
}

/// Asks the token endpoint with `form`.
pub(crate) async fn ask(
    client: &reqwest::Client,
    token_url: &str,
    form: &[(&str, &str)],
) -> Result<Granted, Denied> {
    let said = post(client, token_url, form)
        .await
        .map_err(Denied::Failed)?;
    match said.status {
        200..=299 => {
            let answer = said.answer.unwrap_or_default();
            let Some(access_token) = answer["access_token"].as_str().filter(|t| !t.is_empty())
            else {
                return Err(Denied::Failed(ProviderError::Incompatible(
                    "Tidal's answer to the sign-in held no token".to_owned(),
                )));
            };
            Ok(Granted {
                access_token: access_token.to_owned(),
                refresh_token: answer["refresh_token"]
                    .as_str()
                    .filter(|token| !token.is_empty())
                    .map(str::to_owned),
                expires_in: answer["expires_in"]
                    .as_u64()
                    .map_or(UNSAID_LIFE, Duration::from_secs),
                user: number(&answer["user_id"]),
            })
        }
        400 | 401 | 403 => Err(Denied::Refused(said.why())),
        429 => Err(Denied::Failed(ProviderError::RateLimited)),
        status => Err(Denied::Failed(ProviderError::Network(format!(
            "Tidal's sign-in answered with status {status}"
        )))),
    }
}

/// A number of Tidal's as it is written in an answer, as a figure or as
/// text: its digits. `None` for anything else.
pub(crate) fn number(value: &Value) -> Option<String> {
    let text = match value {
        Value::Number(number) => number.as_u64()?.to_string(),
        Value::String(text) => text.clone(),
        _ => return None,
    };
    is_number(&text).then_some(text)
}

/// Whether `text` is a number fit for a path: digits, and not too many.
pub(crate) fn is_number(text: &str) -> bool {
    (1..=20).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit())
}

/// A sign-in as it is kept in the secret store, as JSON: one secret.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Kept {
    pub(crate) access_token: String,
    pub(crate) refresh_token: Option<String>,
    /// When the access token stops working, in seconds since 1970.
    pub(crate) expires_at: u64,
    /// Tidal's number for the user, which the paths of what is theirs
    /// carry.
    pub(crate) user: String,
    /// The name to show.
    pub(crate) name: String,
    /// The country the account is in, which every request names.
    pub(crate) country: Option<String>,
    /// Whether the account pays, where Tidal said.
    #[serde(default)]
    pub(crate) premium: Option<bool>,
    /// The way that was signed in, and with it the application the
    /// tokens were given to. No other can renew them.
    pub(crate) way: Way,
}

impl std::fmt::Debug for Kept {
    /// Never prints a token, nor who it is.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Kept(<redacted>)")
    }
}

impl Kept {
    /// Whether the access token is about to stop working, or has.
    pub(crate) fn is_stale(&self) -> bool {
        self.expires_at <= now().saturating_add(60)
    }

    /// Takes a fresh access token, and a fresh refresh token if one came.
    pub(crate) fn renew(&mut self, granted: Granted) {
        self.access_token = granted.access_token;
        if granted.refresh_token.is_some() {
            self.refresh_token = granted.refresh_token;
        }
        self.expires_at = expiry(granted.expires_in);
    }

    /// Whose sign-in it is, for showing.
    pub(crate) fn account(&self) -> Account {
        Account {
            name: self.name.clone(),
            avatar_url: None,
            premium: self.premium,
        }
    }
}

/// Seconds since 1970.
pub(crate) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// When a token given now for `life` stops working.
pub(crate) fn expiry(life: Duration) -> u64 {
    now().saturating_add(life.as_secs())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn said(status: u16, body: &str) -> Said {
        Said {
            status,
            answer: serde_json::from_str(body).ok(),
            body: body.as_bytes().to_vec(),
        }
    }

    #[test]
    fn a_refusal_is_one_word_of_tidals_and_never_its_sentence() {
        let named = said(
            400,
            r#"{"error":"invalid_grant","error_description":"Token is gone"}"#,
        );
        assert_eq!(named.why(), "invalid_grant");
        let odd = said(
            400,
            r#"{"error":"no <b>such</b> thing, said at length and then at some more length"}"#,
        );
        let word = odd.why();
        assert!(word.len() <= 40, "{word}");
        assert!(word.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));
        // Named somewhere else in the answer than where it belongs.
        let elsewhere = said(400, r#"{"userMessage":"authorization_pending"}"#);
        assert_eq!(elsewhere.why(), "authorization_pending");
        assert_eq!(said(403, "<html>no</html>").why(), "status 403");
    }

    #[test]
    fn a_number_is_digits_however_it_is_written() {
        assert_eq!(number(&json!(1234)), Some("1234".to_owned()));
        assert_eq!(number(&json!("1234")), Some("1234".to_owned()));
        for other in [
            json!(-1),
            json!(1.5),
            json!("12/34"),
            json!(""),
            json!(null),
        ] {
            assert_eq!(number(&other), None, "{other}");
        }
        assert!(!is_number("123456789012345678901"));
    }

    #[test]
    fn nothing_kept_or_granted_is_printed() {
        let kept = Kept {
            access_token: "made-up-access".to_owned(),
            refresh_token: Some("made-up-refresh".to_owned()),
            expires_at: 0,
            user: "4321".to_owned(),
            name: "Made Up".to_owned(),
            country: Some("NO".to_owned()),
            premium: Some(true),
            way: Way::Address,
        };
        let granted = Granted {
            access_token: "made-up-access".to_owned(),
            refresh_token: None,
            expires_in: Duration::from_secs(1),
            user: Some("4321".to_owned()),
        };
        let shown = format!("{kept:?} {granted:?}");
        for hidden in ["made-up", "4321", "Made Up"] {
            assert!(!shown.contains(hidden), "{shown}");
        }
        assert!(kept.is_stale());
    }
}
