#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Azalea224 and azmusic contributors
# SPDX-License-Identifier: GPL-3.0-or-later

# Packs the release archive for the machine's processor.
#
#   packaging/pack.sh [output-directory]
#
# Expects `cargo build --release --locked` to have been run. With $TAG set
# (the release workflow sets it) the tag has to name the version that
# Cargo.toml and source.toml give. The same program packed twice from the
# same commit gives the same archive, byte for byte.

set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
out=${1:-$root/dist}
program=$root/target/release/azmusic-tidal

version_in() { # file: its first `version = "..."`
  sed -n 's/^version = "\(.*\)"$/\1/p' "$1" | head -n 1
}
version=$(version_in "$root/Cargo.toml")
described=$(version_in "$root/source.toml")
if [[ ! $version =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$ ]]; then
  echo "Cargo.toml gives no version that can be released: '$version'" >&2
  exit 1
fi
if [[ $described != "$version" ]]; then
  echo "Cargo.toml says $version and source.toml says '$described'" >&2
  exit 1
fi
if [[ -n ${TAG:-} && $TAG != "v$version" ]]; then
  echo "the tag is $TAG, and Cargo.toml and source.toml say $version" >&2
  exit 1
fi

if [[ ! -x $program ]]; then
  echo "no release build found; run: cargo build --release --locked" >&2
  exit 1
fi
# Started by hand it names its version and ends with 2.
said=$(env -u AZMUSIC_SOURCE_PROTOCOL "$program" 2>&1 </dev/null) && status=0 || status=$?
if [[ $status -ne 2 || $said != "azmusic-tidal $version "* ]]; then
  echo "the program built is not azmusic-tidal $version: $said" >&2
  exit 1
fi

work=$(mktemp -d)
trap 'rm -rf -- "${work:?}"' EXIT
install -d -m 755 "$work/tidal"
install -m 755 "$program" "$root/install.sh" "$work/tidal/"
install -m 644 "$root/source.toml" "$root/LICENSE" "$work/tidal/"
install -m 644 "$root/packaging/archive-readme.md" "$work/tidal/README"

mkdir -p "$out"
archive=$out/azmusic-tidal-$version-$(uname -m).tar.gz
time=${SOURCE_DATE_EPOCH:-$(git -C "$root" log -1 --format=%ct)}
LC_ALL=C tar --create --format=ustar --sort=name --mtime="@$time" \
  --owner=0 --group=0 --numeric-owner --directory="$work" tidal |
  gzip --no-name -9 >"$archive"
echo "packed $archive"
