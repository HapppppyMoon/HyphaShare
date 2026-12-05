#!/bin/sh
# Built by .github/workflows/build.yml on macOS: one HyphaShare.app for Apple silicon and Intel,
# zipped as target/HyphaShare-macOS.zip.
set -e
cd "$(dirname "$0")/.."
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
APP=target/HyphaShare.app
rm -rf "$APP" target/HyphaShare-macOS.zip
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
lipo -create target/aarch64-apple-darwin/release/hyphashare target/x86_64-apple-darwin/release/hyphashare -output "$APP/Contents/MacOS/hyphashare"

ICONSET=target/icon.iconset
rm -rf "$ICONSET" && mkdir -p "$ICONSET"
for s in 16 32 128 256 512; do
  sips -z $s $s assets/icon_1024.png --out "$ICONSET/icon_${s}x${s}.png" >/dev/null
  sips -z $((s * 2)) $((s * 2)) assets/icon_1024.png --out "$ICONSET/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/icon.icns"

# LSUIElement: a menu-bar app, no Dock icon
cat > "$APP/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>HyphaShare</string>
  <key>CFBundleIdentifier</key><string>com.hyphashare</string>
  <key>CFBundleExecutable</key><string>hyphashare</string>
  <key>CFBundleIconFile</key><string>icon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$VERSION</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>LSUIElement</key><true/>
  <key>NSHighResolutionCapable</key><true/>
</dict></plist>
EOF

# no Apple developer account: an ad-hoc signature, which Apple silicon requires to run at all
codesign --force --deep -s - "$APP"
ditto -c -k --keepParent "$APP" target/HyphaShare-macOS.zip
