#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
lib=target/driver-src/libASPL
rev=633e0f70203edd87d320fc5a3cae901e1363aac5
if [ ! -d "$lib/.git" ]; then
    git init -q "$lib"
    git -C "$lib" fetch --depth 1 https://github.com/gavv/libASPL.git "$rev"
    git -C "$lib" checkout --detach "$rev"
fi
test "$(git -C "$lib" rev-parse HEAD)" = "$rev"
out=target/release/RustCuster.driver/Contents
mkdir -p "$out/MacOS" "$out/Resources" target/hal
cp "$lib"/LICENSE* "$out/Resources/"
sed -e 's/${MACOSX_BUNDLE_EXECUTABLE_NAME}/RustCusterHAL/g' \
    -e 's/${MACOSX_BUNDLE_GUI_IDENTIFIER}/local.rustcuster.hal/g' \
    -e 's/${MACOSX_BUNDLE_BUNDLE_NAME}/Onda Mic/g' \
    -e 's/${MACOSX_BUNDLE_SHORT_VERSION_STRING}/0.1.1/g' \
    -e 's/${DRIVER_UID}/48AA09BE-A76B-4272-A915-490CF498CC8F/g' \
    -e 's/${DRIVER_ENTRYPOINT}/RustCusterFactory/g' \
    -e 's/${MACOSX_BUNDLE_COPYRIGHT}/Onda/g' \
    "$lib/examples/SinewaveDevice/Info.plist.in" > "$out/Info.plist"
plutil -lint "$out/Info.plist"
make -f drivers/macos/Makefile -j4
codesign --force --sign - target/release/RustCuster.driver
codesign --verify --strict target/release/RustCuster.driver
clang++ -std=c++17 drivers/macos/Test.cpp -framework CoreFoundation -framework CoreAudio -o target/hal/test
target/hal/test "$out/MacOS/RustCusterHAL"
stage=$(mktemp -d target/hal/package.XXXXXX)
trap 'rm -rf "$stage"' EXIT
ditto target/release/RustCuster.driver "$stage/RustCuster.driver"
pkgbuild --analyze --root "$stage" target/hal/components.plist
plutil -replace 0.BundleIsRelocatable -bool NO target/hal/components.plist
pkgbuild --root "$stage" --component-plist target/hal/components.plist --install-location /Library/Audio/Plug-Ins/HAL \
  --identifier local.rustcuster.hal.pkg --version 0.1.1 --ownership recommended \
  target/release/Onda-Microphone.pkg
