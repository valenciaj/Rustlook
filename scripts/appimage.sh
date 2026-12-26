#!/bin/bash
# Makes the AppImage: one file with Rustlook, GTK and WebKitGTK that runs without installing it.
# Run it after `cargo build --release -p rustlook`, on Ubuntu 24.04: it works on systems with the
# same glibc or a later one. Needs patchelf, squashfs-tools and librsvg2-common.
# Usage: scripts/appimage.sh [output folder]
set -euo pipefail
trap 'echo "appimage.sh: line $LINENO failed" >&2' ERR
cd "$(dirname "$0")/.."
out=${1:-target/appimage}
target=${CARGO_TARGET_DIR:-target}
version=$(sed -nE 's/^version = "(.*)"/\1/p' Cargo.toml | head -1)
arch=$(uname -m)
sys=/usr/lib/$(gcc -print-multiarch)
app=$out/AppDir
libs=$app$sys
share=$app/usr/share
id=io.github.valenciaj.Rustlook
runtime_url=https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-$arch
runtime_sha256=2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d

rm -rf "$out"
mkdir -p "$app/usr/bin" "$libs/gio/modules" "$libs/gtk-4.0" "$share/glib-2.0/schemas" "$share/icons"
cp "$target/release/rustlook" "$app/usr/bin/"
strip "$app/usr/bin/rustlook"

# What is loaded while running, so it does not show up as a library of the program: the processes
# of WebKit, the SVG icons, HTTPS for WebKit, the system's settings and printing.
cp -r "$sys/webkitgtk-6.0" "$libs/"
rm -f "$libs/webkitgtk-6.0/MiniBrowser"
cp "$sys"/gdk-pixbuf-2.0/2.10.0/loaders/libpixbufloader?svg.so "$libs/"
cp "$sys"/gio/modules/{libgiognutls,libdconfsettings}.so "$libs/gio/modules/"
cp -r "$sys/gtk-4.0/4.0.0" "$libs/gtk-4.0/"

# Libraries that must be the system's: glibc, the graphics drivers and what the drivers use too.
# From https://github.com/AppImageCommunity/pkg2appimage/blob/master/excludelist
system='ld-linux.*|lib(c|m|dl|rt|pthread|resolv|util|anl|BrokenLocale|nss_.*|mvec|thread_db)
lib(stdc\+\+|gcc_s|GL|EGL|GLESv2|GLX|GLdispatch|OpenGL|drm|gbm|glapi|vulkan|va|va-drm)
lib(X11|X11-xcb|xcb|xcb-dri2|xcb-dri3|wayland-client|wayland-server|wayland-egl)
lib(fontconfig|freetype|harfbuzz|fribidi|expat|z|asound|uuid|com_err|gpg-error|p11-kit)'
system="^($(tr '\n' '|' <<< "$system"))\.so"
elfs() { find "$app/usr" -type f \( -name '*.so*' -o -perm -u+x \) -print0; }
elfs | xargs -0 -n1 ldd | awk '$2 == "=>" && $3 ~ "^/" { print $1, $3 }' | sort -u |
    while read -r name path; do
        grep -qE "$system" <<< "$name" || [ -e "$libs/$name" ] || cp -L "$path" "$libs/$name"
    done
# Each file looks for its libraries in the AppImage by itself. With LD_LIBRARY_PATH, the programs
# that Rustlook opens, such as the browser, would use them as well.
elfs | while IFS= read -r -d '' file; do
    chmod u+w "$file"
    patchelf --set-rpath "\$ORIGIN/$(realpath --relative-to "$(dirname "$file")" "$libs")" "$file"
done

# WebKit looks for its processes in a fixed folder. This makes it relative to the current one,
# which AppRun sets, with the same length.
lib=$(find "$libs" -name 'libwebkitgtk-6.0.so.*')
sed -i "s|/usr\(${sys#/usr}/webkitgtk-6.0\)|././\1|g" "$lib"
grep -q "\./\./${sys#/usr}/webkitgtk-6.0" "$lib"
! grep -q "$sys/webkitgtk-6.0" "$lib"

# Without the folder: it is found next to the other libraries.
"$sys/gdk-pixbuf-2.0/gdk-pixbuf-query-loaders" "$sys"/gdk-pixbuf-2.0/2.10.0/loaders/libpixbufloader?svg.so |
    sed -E 's|^"/.*/(libpixbufloader[^"/]*)"|"\1"|' > "$libs/loaders.cache"
grep -q '^"libpixbufloader' "$libs/loaders.cache"
cp /usr/share/glib-2.0/schemas/{org.gtk.gtk4,org.gnome.desktop}.*.xml "$share/glib-2.0/schemas/"
glib-compile-schemas "$share/glib-2.0/schemas"
cp -r /usr/share/icons/Adwaita "$share/icons/"
rm -rf "$share/icons/Adwaita/cursors" "$share/icons/Adwaita/icon-theme.cache"
scripts/install-data.sh "$app/usr"

cat > "$app/AppRun" <<'RUN'
#!/bin/sh
here=$(dirname "$(readlink -f "$0")")
libs=$(echo "$here"/usr/lib/*-linux-gnu)
export XDG_DATA_DIRS="${XDG_DATA_DIRS:-/usr/local/share:/usr/share}:$here/usr/share"
export GSETTINGS_SCHEMA_DIR="$here/usr/share/glib-2.0/schemas"
export GDK_PIXBUF_MODULE_FILE="$libs/loaders.cache"
export GIO_MODULE_DIR="$libs/gio/modules"
export GTK_PATH="$libs/gtk-4.0"
# WebKit's sandbox needs its files in the system's folders. HTML mail is still shown without
# JavaScript and without anything external.
export WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS=1
case "${1:-}" in
# The window: WebKit starts its processes from here. The commands keep the current folder.
"" | -* | mailto:*) cd "$here/usr" || exit 1 ;;
esac
exec "$here/usr/bin/rustlook" "$@"
RUN
chmod +x "$app/AppRun"
cp "data/$id.desktop" "data/icons/$id.svg" "$app/"
ln -s "$id.svg" "$app/.DirIcon"

curl -fsSL --retry 3 -o "$out/runtime" "$runtime_url"
echo "$runtime_sha256  $out/runtime" | sha256sum -c
mksquashfs "$app" "$out/squashfs" -root-owned -noappend -comp zstd -quiet -no-progress
file=$out/Rustlook-$version-$arch.AppImage
cat "$out/runtime" "$out/squashfs" > "$file"
chmod +x "$file"
rm "$out/runtime" "$out/squashfs"
du -h "$file"
