// SPDX-FileCopyrightText: 2026 Azalea224 and azmusic contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The program azmusic starts: Tidal as an add-on source.
//!
//! It speaks to azmusic over its standard input and output (azmusic's
//! decision record 14) and is of no use started by hand. What it logs
//! goes to its standard error, which azmusic reads into its own log.

use std::process::ExitCode;
use std::sync::Arc;

use azmusic_provider_remote::Link;
use azmusic_tidal::TidalProvider;

/// What azmusic sets for a program it starts as an add-on source.
const STARTED_BY_AZMUSIC: &str = "AZMUSIC_SOURCE_PROTOCOL";

// One thread: every thread costs the user a heap of its own, and all
// this program does is wait for azmusic and for Tidal.
#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    if std::env::var_os(STARTED_BY_AZMUSIC).is_none() {
        eprintln!(
            "azmusic-tidal {} is started by azmusic, not by hand.\n\
             Put it in a folder of its own with its source.toml under\n\
             ~/.local/share/azmusic/sources, start azmusic and switch Tidal on\n\
             in the settings. See the README for what that risks.",
            env!("CARGO_PKG_VERSION")
        );
        return ExitCode::from(2);
    }
    // Nothing the provider logs holds a secret or an address: its tests
    // read every line for them.
    let filter = tracing_subscriber::EnvFilter::try_from_env("AZMUSIC_TIDAL_LOG")
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .without_time()
        .init();

    let link = Link::stdio();
    let provider = TidalProvider::new(link.secrets());
    match link.serve(Arc::new(provider), azmusic_tidal::about()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("the link to azmusic broke: {}", error.kind());
            ExitCode::FAILURE
        }
    }
}
