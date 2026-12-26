# azmusic-tidal

Tidal for [azmusic](https://github.com/Azalea224/azmusic), as an *add-on
source*: a separate program that azmusic starts and speaks to. With it
installed and switched on, Tidal's catalogue, your library and your
playlists show in azmusic, songs play in azmusic's own player, and a song
can be saved as a file to play with no network.

It is not part of azmusic and is not installed with it.

## Read this first

**This is not Tidal's program, and Tidal has not approved it.**

- It signs in to Tidal **as one of Tidal's own applications**, whose ids
  it carries (`src/client.rs`), and asks the interface those applications
  use. Other clients that are not Tidal's do the same. Tidal's terms of
  use do not allow it.
- Tidal could stop it from working on any day, and could suspend or close
  an account it is used with. Nobody here can promise otherwise.
- It can save songs as files. Tidal's terms do not allow keeping copies of
  its catalogue.
- **Nothing here gets around copy protection.** A song that Tidal hands
  out encrypted is refused, for playing and for saving, and there is no
  code in this repository to decrypt one.
- You need a paid Tidal subscription.

azmusic shows these points and asks you to agree before it switches the
source on. Whether to use it is yours to decide, for your own account.

**None of it has met Tidal.** It was written without a Tidal account, from
reading how another client asks Tidal, and tried only against stand-ins on
this computer. Expect the first real sign-in to find things that are
wrong, and please say what you find.

## Installing

azmusic 0.2 or newer finds an add-on in a folder of its own under
`~/.local/share/azmusic/sources` (or `lib/azmusic/sources` beside
azmusic's own files, which is where a package puts it).

On Arch Linux, from this repository:

```bash
cd packaging/arch/azmusic-tidal-git
makepkg -si
```

By hand, with Rust installed:

```bash
cargo build --release
install -Dm755 target/release/azmusic-tidal ~/.local/share/azmusic/sources/tidal/azmusic-tidal
install -Dm644 source.toml ~/.local/share/azmusic/sources/tidal/source.toml
```

Then start azmusic, open *Settings*, switch **Tidal** on under the music
sources, read the notice, and sign in.

## Signing in

Two ways are offered:

1. **A page, and the address it ends at.** azmusic opens Tidal's sign-in
   page in your browser. After you have signed in, the browser ends at a
   page of Tidal's that shows nothing useful; copy the address from the
   browser's address bar and paste it into azmusic. This is the sign-in
   that is given every quality your subscription has.
2. **A short code.** azmusic shows a code to type at Tidal's page. Tidal
   is said to hold this kind of sign-in to AAC at 320 kbit/s, whatever
   the subscription.

The sign-in is kept where azmusic keeps its others (the desktop's
keyring, or a file only you can read) and goes to Tidal and nowhere else.

## Quality

azmusic's *Audio quality* and *Quality of saved songs* are passed on:
*Low* asks Tidal for its smallest AAC, *Normal* for AAC at 320 kbit/s and
*High* for FLAC as on a CD. Tidal gives what the subscription and the
sign-in allow, which may be less.

## What is missing

- A playlist made from azmusic gets the visibility Tidal gives by
  default; the choice in azmusic's dialog is not passed on.
- Tidal's mixes and videos are not shown, so its home page is shorter
  here than in Tidal's own programs.
- Tidal has no dislike: disliking a song in azmusic takes its like back.
- History, podcasts and uploads have no page.

## Building and testing

```bash
cargo test
cargo clippy --all-targets -- -D warnings
```

The tests need no network and never reach Tidal. `AZMUSIC_TIDAL_LOG`
(a tracing filter such as `debug`) says how much the program logs; it
logs to azmusic's own log, at azmusic's `debug` level. The crates of azmusic's
that this builds on (`azmusic-provider`, `azmusic-provider-remote`) come
from azmusic's repository.

## Licence

GPL-3.0-or-later, as azmusic is. See `LICENSE`.

This project is not affiliated with TIDAL or with the makers of any other
client.
