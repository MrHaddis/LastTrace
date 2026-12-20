#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
[[ "$(uname -s)" == Darwin ]] || { echo "macOS is required for .app packaging." >&2; exit 1; }
exe="${1:-target/release/LastTrace}"
test -x "$exe"
arch="$(/usr/bin/lipo -archs "$exe")"
[[ "$arch" == arm64 ]] || { echo "LastTrace for macOS requires Apple silicon (ARM64)." >&2; exit 1; }
work="$(mktemp -d "$PWD/.package.XXXXXXXX")"
trap 'rm -rf "$work"' EXIT
app="$work/LastTrace.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
install -m 755 "$exe" "$app/Contents/MacOS/LastTrace"
install -m 644 assets/Info.plist "$app/Contents/Info.plist"
/usr/bin/plutil -lint "$app/Contents/Info.plist"
iconset="$work/LastTrace.iconset"
mkdir "$iconset"
for size in 16 32 128 256 512; do
  large=$((size * 2))
  /usr/bin/sips -z "$size" "$size" assets/LastTrace.png --out "$iconset/icon_${size}x${size}.png" >/dev/null
  /usr/bin/sips -z "$large" "$large" assets/LastTrace.png --out "$iconset/icon_${size}x${size}@2x.png" >/dev/null
done
/usr/bin/iconutil -c icns "$iconset" -o "$app/Contents/Resources/LastTrace.icns"
/usr/bin/codesign --sign - --force "$app"
/usr/bin/codesign --verify --strict "$app"
mkdir -p dist
/usr/bin/ditto -c -k --keepParent "$app" "$work/LastTrace-macOS-$arch.zip"
/usr/bin/ditto "$app" dist/LastTrace.app
mv "$work/LastTrace-macOS-$arch.zip" "dist/LastTrace-macOS-$arch.zip"
printf '%s\n' "dist/LastTrace-macOS-$arch.zip"
