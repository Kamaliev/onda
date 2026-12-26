#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
version=$(sh scripts/version.sh)
lib=target/driver-src/libASPL
rev=633e0f70203edd87d320fc5a3cae901e1363aac5
if [ ! -d "$lib/.git" ]; then
    git init -q "$lib"
    git -C "$lib" fetch --depth 1 https://github.com/gavv/libASPL.git "$rev"
    git -C "$lib" checkout --detach "$rev"
fi
test "$(git -C "$lib" rev-parse HEAD)" = "$rev"
out=target/release/Onda.driver/Contents
mkdir -p "$out/MacOS" "$out/Resources" target/hal
cp "$lib"/LICENSE* "$out/Resources/"
sed -e 's/${MACOSX_BUNDLE_EXECUTABLE_NAME}/OndaHAL/g' \
    -e 's/${MACOSX_BUNDLE_GUI_IDENTIFIER}/local.onda.hal/g' \
    -e 's/${MACOSX_BUNDLE_BUNDLE_NAME}/Onda Mic/g' \
    -e 's/${MACOSX_BUNDLE_SHORT_VERSION_STRING}/'"$version"'/g' \
    -e 's/${DRIVER_UID}/48AA09BE-A76B-4272-A915-490CF498CC8F/g' \
    -e 's/${DRIVER_ENTRYPOINT}/OndaFactory/g' \
    -e 's/${MACOSX_BUNDLE_COPYRIGHT}/Onda/g' \
    "$lib/examples/SinewaveDevice/Info.plist.in" > "$out/Info.plist"
plutil -lint "$out/Info.plist"
make -f drivers/macos/Makefile -j4
codesign --force --sign - target/release/Onda.driver
codesign --verify --strict target/release/Onda.driver
clang++ -std=c++17 drivers/macos/Test.cpp -framework CoreFoundation -framework CoreAudio -o target/hal/test
target/hal/test "$out/MacOS/OndaHAL"
stage=$(mktemp -d target/hal/package.XXXXXX)
trap 'rm -rf "$stage"' EXIT
ditto target/release/Onda.driver "$stage/Onda.driver"
pkgbuild --analyze --root "$stage" target/hal/components.plist
plutil -replace 0.BundleIsRelocatable -bool NO target/hal/components.plist
pkgbuild --scripts drivers/macos/installer --root "$stage" --component-plist target/hal/components.plist --install-location /Library/Audio/Plug-Ins/HAL \
  --identifier local.onda.hal.pkg --version "$version" --ownership recommended \
  target/release/Onda-Microphone.pkg
