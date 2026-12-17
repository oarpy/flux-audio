#!/bin/sh
# Lay out an installed flux-audio under $1 with the prefix /usr, from a release build.
# The release tarball and the Arch Linux package (packaging/arch/PKGBUILD) are made from this tree.
set -eu
dest=${1:?usage: stage.sh DEST}
cd "$(dirname "$0")/.."

install -Dm755 target/release/flux-audio "$dest/usr/bin/flux-audio"
install -Dm644 LICENSE "$dest/usr/share/licenses/flux-audio/LICENSE"
