// SPDX-FileCopyrightText: 2026 Azalea224 and azmusic contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Asking Tidal something as whoever is signed in. The catalogue is
//! written against this and nothing else, so that it can be tried with
//! made-up answers; `api.rs` is the one that really asks.

use async_trait::async_trait;
use azmusic_provider::Result;
use serde_json::Value;

/// What a request that changes something is made with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Verb {
    Post,
    Put,
    Delete,
}

/// Tidal, as far as the catalogue needs it. Every path is one of the
/// interface Tidal's own applications use (`https://api.tidal.com/v1`),
/// beginning with `/`; the country and the sign-in are added by whoever
/// implements this, and an answer that is no success is an error already.
#[async_trait]
pub(crate) trait Ask: Send + Sync {
    /// Reads something.
    async fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<Value>;

    /// Reads something that can be changed afterwards, with the tag
    /// (`ETag`) the change must name.
    async fn get_tagged(
        &self,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<(Value, Option<String>)>;

    /// Changes something. `form` is sent as a form, and `tag` as
    /// `If-None-Match`. An answer with nothing in it is `Value::Null`.
    async fn send(
        &self,
        verb: Verb,
        path: &str,
        query: &[(&str, &str)],
        form: &[(&str, &str)],
        tag: Option<&str>,
    ) -> Result<Value>;

    /// Tidal's number for whoever is signed in, which the paths of what
    /// is theirs carry (`/users/<number>/favorites/…`). `None` signed
    /// out.
    fn user(&self) -> Option<String>;
}
