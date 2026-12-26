#!/bin/bash
# Gathers rustlook.exe and everything GTK needs in one folder that runs on a Windows without
# MSYS2. Run it from an MSYS2 UCRT64 terminal, after `cargo build --release -p rustlook`.
# Usage: scripts/windows-bundle.sh [output folder]
set -euo pipefail
cd "$(dirname "$0")/.."
out=${1:-target/windows/rustlook}
prefix=${MINGW_PREFIX:?run this from an MSYS2 UCRT64 terminal}
target=${CARGO_TARGET_DIR:-target}

rm -rf "$out"
mkdir -p "$out/bin" "$out/lib" "$out/share/glib-2.0/schemas" "$out/share/icons/hicolor/scalable/apps"
cp "$target/release/rustlook.exe" "$out/bin/"
# GLib runs these to open links and for the session bus.
cp "$prefix"/bin/gspawn-win64-helper{,-console}.exe "$prefix/bin/gdbus.exe" "$out/bin/"
# Imports Outlook .pst files (MSYS2 package libpst).
cp "$prefix/bin/readpst.exe" "$out/bin/"
cp -r "$prefix/lib/gdk-pixbuf-2.0" "$out/lib/"
# Finds the system's WebView2, which shows the HTML messages. It comes with a Rust package.
loader=$(find "$target/release/build" -path '*webview2-com-sys*/out/x64/WebView2Loader.dll' -print -quit)
cp "${loader:?WebView2Loader.dll is not in $target/release/build}" "$out/bin/"

# DLLs of the programs and of the image loaders, except Windows' own.
find "$out" -name '*.exe' -o -name '*.dll' | while read -r f; do ldd "$f"; done |
    awk -v p="$prefix/bin/" 'index($3, p) == 1 { print $3 }' | sort -u |
    xargs cp -t "$out/bin/"

cp "$prefix"/share/glib-2.0/schemas/*.xml "$out/share/glib-2.0/schemas/"
glib-compile-schemas "$out/share/glib-2.0/schemas"
cp -r "$prefix/share/icons/Adwaita" "$out/share/icons/"
cp "$prefix/share/icons/hicolor/index.theme" "$out/share/icons/hicolor/"
cp data/icons/*.svg "$out/share/icons/hicolor/scalable/apps/"
# Dictionaries of the spelling checker.
cp -r data/hunspell "$out/share/"
for f in "$prefix"/share/locale/es/LC_MESSAGES/{gtk40,libadwaita,glib20}.mo; do
    [ -f "$f" ] && install -D "$f" "$out/share/locale/es/LC_MESSAGES/$(basename "$f")"
done
cp LICENSE README.md README.ES.md "$out/"
du -sh "$out"
