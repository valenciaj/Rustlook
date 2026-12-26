#!/bin/bash
# Copies the desktop file, icon, manual, dictionaries and documents of Rustlook, for the packages
# that do not list them one by one.
# Usage: scripts/install-data.sh <prefix, such as /app or $pkgdir/usr>
set -euo pipefail
cd "$(dirname "$0")/.."
share=${1:?prefix}/share
id=io.github.valenciaj.Rustlook
install -Dm644 -t "$share/applications" "data/$id.desktop"
install -Dm644 -t "$share/metainfo" "data/$id.metainfo.xml"
install -Dm644 -t "$share/icons/hicolor/scalable/apps" "data/icons/$id.svg"
install -Dm644 -t "$share/man/man1" data/rustlook.1
install -Dm644 data/rustlook.es.1 "$share/man/es/man1/rustlook.1"
install -Dm644 -t "$share/doc/rustlook" README.md README.ES.md LICENSING.md LICENSING.ES.md
install -Dm644 -t "$share/licenses/rustlook" LICENSE
if [ "${DICTIONARIES:-1}" = 1 ]; then
    install -Dm644 -t "$share/hunspell" data/hunspell/*.aff data/hunspell/*.dic
    install -Dm644 data/hunspell/README.md "$share/doc/rustlook/dictionaries.md"
fi
