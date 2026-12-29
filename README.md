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

**It has met Tidal through one listener.** It was written without a
Tidal account, from reading how another client asks Tidal, and tried
against stand-ins on this computer. The first real sign-in, on
26 December 2026, got as far as Tidal's own page and back: the address
copied from the browser was refused by this add-on, which was then
changed to take any address of Tidal's that carries a code. A day later
the same listener reported that signing in by pasting the address
works, and that songs play and are saved as FLAC of up to 24 bits at
192 kHz, with the AppImage and with an installed package. That is one
account's word, passed on by the maintainer. The rest (playlists,
likes, lyrics, radio, the library's pages) nobody has reported on:
expect to find something wrong there, and please say what you find.

## Installing

It needs azmusic 0.5.0 or newer, the first version that takes add-on
sources and speaks the version of the link this one speaks (`protocol = 1`
in `source.toml`). azmusic finds an add-on in a folder of its own under
`~/.local/share/azmusic/sources` (or `lib/azmusic/sources` beside
azmusic's own files, which is where a package puts it).

### With the azmusic AppImage, or without a package

This is the way for the AppImage, and for any distribution that has no
package of this. It needs no Rust and no root.

1. From the [releases page](https://github.com/Azalea224/azmusic-tidal/releases),
   download `SHA256SUMS` and the archive for your processor:
   `azmusic-tidal-<version>-x86_64.tar.gz`, or `-aarch64` for ARM.
2. Check it, in the folder it was downloaded to:

   ```bash
   sha256sum --check --ignore-missing SHA256SUMS
   ```

   With GitHub's `gh` installed, this also says that the archive was built
   from this repository, by its release workflow:

   ```bash
   gh attestation verify azmusic-tidal-0.1.1-x86_64.tar.gz --repo Azalea224/azmusic-tidal
   ```

3. Unpack it (with the name of the one you have) and install:

   ```bash
   tar -xf azmusic-tidal-0.1.1-x86_64.tar.gz
   ./tidal/install.sh
   ```

   That copies two files, `azmusic-tidal` and `source.toml`, into
   `~/.local/share/azmusic/sources/tidal/` (under `$XDG_DATA_HOME` where
   that is set), and downloads nothing. Copying the two there by hand does
   the same; `azmusic-tidal` has to stay executable.
4. Restart azmusic, open *Settings*, switch **Tidal** on under the music
   sources, read the notice, and sign in.

**To update**, do the same again with the newer archive and restart
azmusic; the sign-in is kept. azmusic's own updater does not update
add-ons. **To remove it**, sign out of Tidal in azmusic, then run
`./tidal/install.sh --uninstall`, or delete the `tidal` folder.

The program uses this computer's libraries, not those inside the AppImage.
It needs **OpenSSL 3** (`libssl.so.3` and `libcrypto.so.3`) and glibc 2.39
or newer, the glibc the AppImage needs as well. Ubuntu 24.04, Debian 13 and
Fedora 44 have both. Arch Linux has moved on to OpenSSL 4 and keeps the
older one in a package: `sudo pacman -S openssl-3`. `install.sh` starts the
program once to see that it runs, and installs nothing if it does not.

### On Arch Linux, with azmusic's package

From this repository:

```bash
cd packaging/arch/azmusic-tidal-git
makepkg -si
```

The package depends on azmusic's, so with the AppImage use the archive or
build it by hand.

### By hand, with Rust installed

Needs OpenSSL's headers and `pkg-config` as well:

```bash
cargo build --release --locked
./install.sh
```

### What was tried

On 2026-12-26 the add-on was run with azmusic 0.5.0's AppImage for x86_64,
both mounted and unpacked, on an Arch-based system **with no network at
all**: azmusic found it, showed the notice, started the program, was told
that nobody is signed in, handed Tidal's sign-in page to a stand-in for
the browser, and ended the program when the source was switched off and
when azmusic quit. The program was one built on Ubuntu 24.04 when mounted
and one built on that system when unpacked. `install.sh` was run in
containers of Ubuntu 24.04, Debian 13 and Fedora 44, where the program
started, and of Arch Linux without `openssl-3`, where it refused and said
why. Signing in, playing and saving were not tried in those runs; the
listener's report above is what there is of them. Nothing at all has
been tried on ARM.

On 2026-12-29 the add-on, built against azmusic 0.7.1, was run with that
version's AppImage for x86_64 on an Arch-based system, again with no
network at all: azmusic found it, showed the notice, started the program,
was told that nobody is signed in, and ended the program when azmusic
quit. Signing in, playing and saving have not been tried with 0.7.1.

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
*High* for the best Tidal has for the song: FLAC of up to 24 bits and
192 kHz, and FLAC as on a CD where the song has nothing better. Tidal
gives what the subscription and the sign-in allow, which may be less:
the sign-in by a short code is said to be given nothing better than a
CD's quality, so sign in by the address copied back for more.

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
from azmusic's repository, at the commit `Cargo.lock` names.

A tag `v<version>` that matches `Cargo.toml` and `source.toml` builds the
archives and drafts a release (`.github/workflows/release.yml`);
`packaging/pack.sh` packs one for this computer's processor.

## Licence

GPL-3.0-or-later, as azmusic is. See `LICENSE`.

This project is not affiliated with TIDAL or with the makers of any other
client.
