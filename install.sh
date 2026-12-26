#!/bin/sh
# SPDX-FileCopyrightText: 2026 Azalea224 and azmusic contributors
# SPDX-License-Identifier: GPL-3.0-or-later

# Puts the Tidal add-on where azmusic looks for one, for this user only.
#
#   ./install.sh              from an unpacked release archive, or from a
#                             checkout after `cargo build --release`
#   ./install.sh --uninstall  takes the same two files away again
#
# It downloads nothing and needs no root.

set -eu

program=azmusic-tidal
description=source.toml

fail() {
  printf '%s\n' "$@" >&2
  exit 1
}

usage() {
  echo "usage: ./install.sh [--uninstall]"
}

uninstall=no
case "$#:${1:-}" in
  0:) ;;
  1:--uninstall) uninstall=yes ;;
  1:-h | 1:--help)
    usage
    exit 0
    ;;
  *)
    usage >&2
    exit 2
    ;;
esac

if [ "$(id -u)" -eq 0 ]; then
  fail "Run this as the user who runs azmusic, not as root: it installs into" \
    "that user's own folder and needs no rights beyond theirs."
fi

# As azmusic reads it: a folder that does not begin with / counts as none.
case "${XDG_DATA_HOME:-}" in
  /*) data=$XDG_DATA_HOME ;;
  *) data=${HOME:?is not set, so there is no telling where to install}/.local/share ;;
esac
folder=$data/azmusic/sources/tidal

if [ "$uninstall" = yes ]; then
  found=no
  for file in "$program" "$description"; do
    if [ -e "$folder/$file" ] || [ -L "$folder/$file" ]; then
      rm -f -- "${folder:?}/${file:?}"
      echo "removed $folder/$file"
      found=yes
    fi
  done
  if [ "$found" = no ]; then
    echo "There is nothing to remove in $folder"
    exit 0
  fi
  # Only when nothing else is in it.
  rmdir -- "${folder:?}" 2>/dev/null || true
  echo "Restart azmusic, and Tidal is gone from its music sources."
  exit 0
fi

here=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
if [ -f "$here/$program" ]; then
  built=$here/$program
elif [ -f "$here/target/release/$program" ]; then
  built=$here/target/release/$program
else
  fail "There is no $program beside this script. Run it from the unpacked" \
    "release archive, or build first: cargo build --release"
fi
[ -f "$here/$description" ] || fail "There is no $description beside this script."

mkdir -p -- "$folder"
for file in "$program" "$description"; do
  [ ! -d "$folder/$file" ] || fail "$folder/$file is a folder; nothing was installed."
done

# Each file is written beside its place and then moved into it, so that an
# azmusic that is running the old program goes on with it undisturbed.
tidy() {
  rm -f -- "${folder:?}/.azmusic-tidal.new" "${folder:?}/.source.toml.new"
  rmdir -- "${folder:?}" 2>/dev/null || true
}
trap tidy EXIT
trap 'exit 1' HUP INT TERM
cp -- "$built" "$folder/.azmusic-tidal.new"
chmod 0755 "$folder/.azmusic-tidal.new"
cp -- "$here/$description" "$folder/.source.toml.new"
chmod 0644 "$folder/.source.toml.new"

# Started by hand the program says so and ends with 2, having done
# nothing. Any other end means that it cannot run on this computer.
status=0
said=$(env -u AZMUSIC_SOURCE_PROTOCOL "$folder/.azmusic-tidal.new" 2>&1 </dev/null) || status=$?
if [ "$status" -ne 2 ]; then
  fail "The program does not start on this computer, so nothing was installed." \
    "It said:" \
    "  $said" \
    "" \
    "The program of a release needs the processor its archive is named after," \
    "glibc 2.39 or newer, and OpenSSL 3 (libssl.so.3 and libcrypto.so.3). On" \
    "Arch Linux OpenSSL 3 is the package openssl-3. The README says how to" \
    "build the add-on for another system."
fi

mv -f -- "$folder/.azmusic-tidal.new" "$folder/$program"
mv -f -- "$folder/.source.toml.new" "$folder/$description"

cat <<EOF
Installed:
  $folder/$program
  $folder/$description

Next: restart azmusic, open Settings, and switch Tidal on under the music
sources. Read the notice it shows before you agree, then sign in.

To take it away again: ./install.sh --uninstall
EOF
