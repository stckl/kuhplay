#!/usr/bin/env bash
# Signiert dist/KuhPlay.app mit einer Developer-ID (Hardened Runtime), baut
# daraus ein DMG und notarisiert es, wenn ein notarytool-Profil existiert.
# Vorher: scripts/build-mac.sh
# Aufruf: scripts/sign-mac.sh ["Developer ID Application: …"] [notarytool-Profil]
#   Profil einmalig anlegen:
#   xcrun notarytool store-credentials kuhplay --apple-id … --team-id …
set -euo pipefail

cd "$(dirname "$0")/.."

identity=${1:-$(security find-identity -v -p codesigning | sed -n 's/.*"\(Developer ID Application: .*\)"/\1/p' | head -1)}
profile=${2:-kuhplay}
[ -n "$identity" ] || { echo "Keine Developer-ID-Identität im Schlüsselbund." >&2; exit 1; }

app=dist/KuhPlay.app
[ -d "$app" ] || { echo "$app fehlt – zuerst scripts/build-mac.sh." >&2; exit 1; }
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
arch=$(uname -m)

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# Haupt-App: DeckLink-API wird zur Laufzeit aus dem Blackmagic-Treiber geladen
# (fremdes Team) – dafür ist Library Validation aus.
cat > "$work/app.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>com.apple.security.cs.disable-library-validation</key><true/>
</dict></plist>
PLIST
# Chromium (CEF) braucht JIT und ausführbaren Speicher für V8.
cat > "$work/cef.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>com.apple.security.cs.allow-jit</key><true/>
  <key>com.apple.security.cs.allow-unsigned-executable-memory</key><true/>
  <key>com.apple.security.cs.disable-library-validation</key><true/>
</dict></plist>
PLIST

sign() { codesign --force --timestamp --options runtime --sign "$identity" "$@"; }

# Von innen nach außen signieren (kein --deep).
cef="$app/Contents/Helpers/kuhplay-cef.app"
if [ -d "$cef" ]; then
  fw="$cef/Contents/Frameworks/Chromium Embedded Framework.framework"
  find "$fw" -type f -name '*.dylib' -print0 | while IFS= read -r -d '' f; do sign "$f"; done
  sign "$fw"
  for helper in "$cef/Contents/Frameworks/"*Helper*.app; do
    sign --entitlements "$work/cef.plist" "$helper"
  done
  sign --entitlements "$work/cef.plist" "$cef"
fi
for bin in "$app/Contents/MacOS/ffmpeg" "$app/Contents/MacOS/ffprobe"; do
  [ -f "$bin" ] && sign "$bin"
done
sign --entitlements "$work/app.plist" "$app"

codesign --verify --deep --strict --verbose=2 "$app"

# DMG mit Programme-Verknüpfung.
dmg="dist/KuhPlay-${version}-macos-${arch}.dmg"
stage="$work/dmg"
mkdir "$stage"
ditto "$app" "$stage/KuhPlay.app"
ln -s /Applications "$stage/Programme"
rm -f "$dmg"
hdiutil create -volname "KuhPlay ${version}" -srcfolder "$stage" -fs HFS+ -format UDZO "$dmg" >/dev/null
sign "$dmg"

if xcrun notarytool history --keychain-profile "$profile" >/dev/null 2>&1; then
  xcrun notarytool submit "$dmg" --keychain-profile "$profile" --wait
  xcrun stapler staple "$dmg"
  spctl --assess --type open --context context:primary-signature --verbose=2 "$dmg"
else
  echo "Hinweis: kein notarytool-Profil '$profile' – DMG ist signiert, aber nicht notarisiert." >&2
fi

echo "Fertig: $dmg"
