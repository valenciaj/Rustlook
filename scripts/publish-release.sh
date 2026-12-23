#!/bin/bash
# Uploads files to the GitHub Release of the current tag, creating it if needed. Several
# workflows call it at the same time for the same tag. Needs GH_TOKEN.
# Usage: scripts/publish-release.sh <file>...
set -euo pipefail
tag=${GITHUB_REF_NAME:?} repo=${GITHUB_REPOSITORY:?}

exists() { gh release view "$tag" --repo "$repo" >/dev/null 2>&1; }
# It may have been created on the GitHub website, or by another workflow in the meantime.
exists || gh release create "$tag" --repo "$repo" --title "Rustlook $tag" --generate-notes || exists
gh release upload "$tag" "$@" --repo "$repo" --clobber
