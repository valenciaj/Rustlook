#!/bin/bash
# Builds the Windows installer from the folder of scripts/windows-bundle.sh. Run it from an MSYS2
# UCRT64 terminal with the package mingw-w64-ucrt-x86_64-nsis.
# Usage: scripts/windows-installer.sh [bundle folder] [output folder]
set -euo pipefail
cd "$(dirname "$0")/.."
source=${1:-target/windows/rustlook}
out=${2:-target/windows}
version=$(cargo pkgid -p rustlook | sed 's/.*[#@]//')
native() { if command -v cygpath >/dev/null; then cygpath -aw "$1"; else realpath "$1"; fi; }

# An installer of another version may be left from an earlier build.
rm -f "$out"/rustlook_*_x64-setup.exe
mkdir -p "$out"
makensis -V2 -WX -INPUTCHARSET UTF8 "-DVERSION=$version" "-DSOURCE=$(native "$source")" \
    "-DOUTPUT=$(native "$out")/rustlook_${version}_x64-setup.exe" data/windows/installer.nsi
ls -l "$out"/*-setup.exe
