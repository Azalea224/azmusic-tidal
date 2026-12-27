Tidal for azmusic, as an add-on source
======================================

https://github.com/Azalea224/azmusic-tidal

This is not Tidal's program, and Tidal has not approved it. It signs in as
one of Tidal's own applications, which Tidal's terms of use do not allow:
Tidal could stop it from working on any day, and could suspend or close the
account it is used with. You need a paid Tidal subscription. It was written
without a Tidal account. One listener has signed in, played and saved
lossless songs with it; the rest has not been tried against Tidal itself.

It needs azmusic 0.5.0 or newer, OpenSSL 3 (libssl.so.3 and libcrypto.so.3;
on Arch Linux the package openssl-3) and glibc 2.39 or newer.

To install or update, as the user who runs azmusic and not as root:

    ./install.sh

That copies azmusic-tidal and source.toml into
~/.local/share/azmusic/sources/tidal (or the same under $XDG_DATA_HOME).
Copying the two files there by hand does the same.

Then restart azmusic, open Settings, switch Tidal on under the music
sources, read the notice, and sign in.

To remove it, sign out of Tidal in azmusic, then:

    ./install.sh --uninstall

Licence: GPL-3.0-or-later, see LICENSE. The source is at the address above,
under the tag of this version.
