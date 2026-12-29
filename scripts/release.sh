#!/usr/bin/env bash
# Run from the repository root after both package artifacts are in dist/.
# Without --draft this only writes the preview and checksums.
set -euo pipefail
tag=${1:?Usage: bash scripts/release.sh vX.Y.Z [--draft]}
[[ "$tag" =~ ^v[0-9]+\.[0-9]+\.[0-9]+([+-][A-Za-z0-9.-]+)?$ ]] || exit 2
version=${tag#v}
repo=${GH_REPO:-PavluntiyJ/lassofind}
base="https://github.com/$repo/releases/download/$tag"
setup="Lassofind_${version}_x64-setup.exe"
portable="lassofind_${version}_x64-portable.exe"
deb="lassofind_${version}_amd64.deb"
rpm="lassofind-${version}-1.x86_64.rpm"
appimage="lassofind_${version}_amd64.AppImage"
assets=("$setup" "$portable" "$deb" "$rpm" "$appimage" THIRD-PARTY-LICENSES.txt)
cd dist
for file in "${assets[@]}"; do
  [[ -s "$file" ]] || { echo "Missing or empty package: $file" >&2; exit 1; }
done
sha256sum -- "${assets[@]}" > SHA256SUMS
cat > release-notes.md <<NOTES
## Download Lassofind $version

**Windows 10 or 11** · [Download the installer]($base/$setup) and run it.
If you prefer to skip installation, [download the portable app]($base/$portable).

| Linux distribution | Download for 64-bit Intel or AMD PCs |
| --- | --- |
| Ubuntu 24.04+ or Debian 13+ | [Debian package (.deb)]($base/$deb) |
| Fedora | [Fedora package (.rpm)]($base/$rpm) |
| Other distributions | [AppImage]($base/$appimage) |

Open the .deb or .rpm in your software installer. For AppImage, allow execution
in the file properties and double-click the file. Install Tesseract separately for OCR.

## First search

Open Lassofind and click **Select an area**, or press **Alt+S**.
Drag around an object and press **Enter** to search. Press **T** instead to copy text.

[Wayland shortcuts](https://github.com/$repo/blob/$tag/docs/linux-support.md) · [Инструкция на русском](https://github.com/$repo/blob/$tag/README.ru.md)

The packages are unsigned. Windows SmartScreen may show a warning.
[SHA256 checksums]($base/SHA256SUMS) are available for verification.
The source archives below are for developers.

NOTES
awk -v ver="[$version]" '
  /^## / { if (found) exit; found = ($2 == ver); if (found) print "## What’s new\n"; next }
  found { print }
  END { if (!found) { print "Missing changelog entry for " ver > "/dev/stderr"; exit 1 } }
' ../CHANGELOG.md >> release-notes.md

if [[ ${2:-} == --draft ]]; then
  gh release create "$tag" --draft --verify-tag --title "Lassofind $tag" \
    --notes-file release-notes.md -- "${assets[@]}" SHA256SUMS
fi
