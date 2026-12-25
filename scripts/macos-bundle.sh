#!/bin/bash
# Makes Rustlook.app, with GTK and everything it needs inside, and a .dmg to install it.
# Run it after `cargo build --release -p rustlook`, with GTK from conda-forge ($CONDA_PREFIX).
# Usage: scripts/macos-bundle.sh [output folder]
set -euo pipefail
trap 'echo "macos-bundle.sh: line $LINENO failed" >&2' ERR
cd "$(dirname "$0")/.."
out=${1:-target/macos}
prefix=${CONDA_PREFIX:?activate the conda environment with GTK}
target=${CARGO_TARGET_DIR:-target}
version=$(sed -nE 's/^version = "(.*)"/\1/p' Cargo.toml | head -1)
app=$out/Rustlook.app/Contents
libs=$app/Frameworks
res=$app/Resources

rm -rf "$out"
mkdir -p "$app/MacOS" "$libs" "$res/loaders" "$res/share/glib-2.0/schemas" \
    "$res/share/icons/hicolor/scalable/apps"
cp "$target/release/rustlook" "$app/MacOS/"

# Image loader for SVG icons; the common formats are built into gdk-pixbuf.
cp "$prefix"/lib/gdk-pixbuf-2.0/2.10.0/loaders/libpixbufloader_svg.* "$res/loaders/"
# conda's gdk-pixbuf reads relative paths from the folder above the program's: Contents.
"$prefix/bin/gdk-pixbuf-query-loaders" "$prefix"/lib/gdk-pixbuf-2.0/2.10.0/loaders/libpixbufloader_svg.* |
    sed -E 's|^"[^"]*/(libpixbufloader[^"/]*)"|"Resources/loaders/\1"|' > "$res/loaders.cache"
grep -q '^"Resources/loaders/' "$res/loaders.cache" || { cat "$res/loaders.cache"; exit 1; }

# Libraries that a file needs, except macOS's own, as paths in conda's folder.
needs() {
    otool -L "$1" | awk 'NR > 1 { print $1 }' | { grep -E "^(@rpath|@loader_path|$prefix)" || true; } |
        sed -E 's|.*/||'
}
# Copies the libraries of the given files, and the libraries of those libraries.
collect() {
    local file name
    for file in "$@"; do
        for name in $(needs "$file"); do
            [ -e "$libs/$name" ] || [ "$name" = "$(basename "$file")" ] && continue
            cp -L "$prefix/lib/$name" "$libs/$name"
            chmod u+w "$libs/$name"
            collect "$libs/$name"
        done
    done
}
collect "$app/MacOS/rustlook" "$res"/loaders/*

# Everything finds its libraries in Frameworks, and nothing in conda's folder.
for file in "$app/MacOS/rustlook" "$libs"/* "$res"/loaders/*; do
    chmod u+w "$file"
    otool -L "$file" | awk 'NR > 1 { print $1 }' | { grep "^$prefix" || true; } | while read -r l; do
        install_name_tool -change "$l" "@rpath/$(basename "$l")" "$file"
    done
    otool -l "$file" | awk '/LC_RPATH/ { r = 1 } r && $1 == "path" { print $2; r = 0 }' | sort -u |
        while read -r r; do install_name_tool -delete_rpath "$r" "$file"; done
    install_name_tool -add_rpath @executable_path/../Frameworks "$file"
done

cp "$prefix"/share/glib-2.0/schemas/*.xml "$res/share/glib-2.0/schemas/"
"$prefix/bin/glib-compile-schemas" "$res/share/glib-2.0/schemas"
cp -r "$prefix/share/icons/Adwaita" "$res/share/icons/"
cp "$prefix/share/icons/hicolor/index.theme" "$res/share/icons/hicolor/"
cp data/icons/*.svg "$res/share/icons/hicolor/scalable/apps/"
cp LICENSE "$res/"
# Dictionaries of the spelling checker.
cp -r data/hunspell "$res/share/"

iconset=$out/Rustlook.iconset
mkdir "$iconset"
for size in 16 32 128 256 512; do
    for scale in 1 2; do
        px=$((size * scale))
        suffix=$([ $scale = 2 ] && echo @2x || true)
        "$prefix/bin/rsvg-convert" -w $px -h $px data/icons/io.github.valenciaj.Rustlook.svg \
            -o "$iconset/icon_${size}x$size$suffix.png"
    done
done
iconutil -c icns "$iconset" -o "$res/Rustlook.icns"
rm -r "$iconset"

# The oldest macOS that every library supports.
minimum=$(for file in "$app/MacOS/rustlook" "$libs"/* "$res"/loaders/*; do
    otool -l "$file" | awk '$1 == "minos" || /LC_VERSION_MIN_MACOSX/ { m = 1 } m && ($1 == "minos" || $1 == "version") { print $2; m = 0 }'
done | sort -t. -k1,1n -k2,2n | tail -1)
sed -e "s/@VERSION@/$version/" -e "s/@MACOS@/$minimum/" data/Info.plist > "$app/Info.plist"
plutil -lint "$app/Info.plist"

# Local signature: it does not identify the author, but macOS requires one after changing files.
codesign --force -s - "$libs"/* "$res"/loaders/*.*
codesign --force -s - "$out/Rustlook.app"
codesign --verify --deep --strict "$out/Rustlook.app"

arch=$(lipo -archs "$app/MacOS/rustlook")
dmg=$out/Rustlook-$version-macos-$arch.dmg
mkdir "$out/dmg"
cp -R "$out/Rustlook.app" "$out/dmg/"
ln -s /Applications "$out/dmg/Applications"
# macOS may still be examining the new files in the image, and then hdiutil says "Resource busy".
for try in 1 2 3 4 5; do
    hdiutil create -volname Rustlook -srcfolder "$out/dmg" -format UDZO -ov "$dmg" && break
    [ $try -lt 5 ]
    sleep $((try * 5))
done
rm -r "$out/dmg"
echo "macOS $minimum or later"
du -sh "$out/Rustlook.app" "$dmg"
