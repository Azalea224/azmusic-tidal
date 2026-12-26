// SPDX-FileCopyrightText: 2026 Azalea224 and azmusic contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Whom this add-on says it is when it speaks to Tidal.
//!
//! These are not this project's. They are the ids of applications of
//! Tidal's own, as other clients that are not Tidal's carry them, and
//! Tidal has not given them to anybody. Signing in with them is what the
//! notice in `source.toml` is about: it is against Tidal's terms of use,
//! and Tidal can stop taking them on any day.
//!
//! There are two, because Tidal gives them different things. Neither has
//! been tried by this project, which has no Tidal account.

/// An application Tidal knows by an id and a secret.
#[derive(Clone, Copy)]
pub(crate) struct Application {
    pub(crate) id: &'static str,
    pub(crate) secret: &'static str,
}

impl std::fmt::Debug for Application {
    /// Which one, and nothing it is known by.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Application(..)")
    }
}

/// For the sign-in that ends at an address the user copies back (the
/// authorization code flow with a proof key). Said to be given every
/// quality the subscription has.
pub(crate) const BY_ADDRESS: Application = Application {
    id: "6BDSRdpK9hqEBTgU",
    secret: "xeuPmY7nbpZ9IIbLAcQ93shka1VNheUAqN6IcszjTG8=",
};

/// For the sign-in by a short code typed at Tidal's page (the device
/// flow). Said to be given AAC at most, whatever the subscription.
pub(crate) const BY_CODE: Application = Application {
    id: "fX2JxdmntZWK0ixT",
    secret: "1Nn9AfDAjxrgJFJbKNWLeAyKGVGmINuXPPLHVXAvxAg=",
};
