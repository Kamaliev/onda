#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
version=$(sh scripts/version.sh)
cargo build --locked --release
app=target/release/Onda.app
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources/models"
mkdir -p target/Onda.iconset
xcrun swift scripts/icon.swift
iconutil -c icns target/Onda.iconset -o "$app/Contents/Resources/Onda.icns"
cp target/release/onda "$app/Contents/MacOS/Onda"
cp models/*.onnx models/LICENSE "$app/Contents/Resources/models/"
mkdir -p "$app/Contents/Resources/models/voice"
cp models/voice/* "$app/Contents/Resources/models/voice/"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>Onda</string>
<key>CFBundleIdentifier</key><string>local.onda.audio</string>
<key>CFBundleIconFile</key><string>Onda.icns</string>
<key>CFBundleName</key><string>Onda</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>$version</string>
<key>CFBundleVersion</key><string>$version</string>
<key>NSHighResolutionCapable</key><true/>
<key>NSMicrophoneUsageDescription</key><string>Локальная обработка вашего голоса для игр и звонков.</string>
</dict></plist>
PLIST
sh scripts/hal.sh
mkdir -p "$app/Contents/Resources"
cp target/release/Onda-Microphone.pkg "$app/Contents/Resources/"
codesign --force --sign - "$app"
codesign --verify --strict "$app"
ditto -c -k --keepParent "$app" target/release/Onda-macOS.zip
