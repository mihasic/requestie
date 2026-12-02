#!/bin/bash
#
# Builds Requestie.app (single embedded Rust binary + native macOS bundle).
#
#   ./build.sh              build, sign, install to ~/Applications/Requestie.app
#   ./build.sh --launch     build, sign, install to ~/Applications, and open app
#   ./build.sh --no-install build & sign only (leaves build/Requestie.app)
#   ./build.sh --dmg        build & package build/Requestie-<version>.dmg
#
set -euo pipefail

cd "$(dirname "$0")"

APP_NAME="Requestie"
BIN_NAME="requestie"
BUNDLE_ID="dev.requestie.Requestie"
BUILD_DIR="build"
APP="$BUILD_DIR/$APP_NAME.app"
INSTALL_DIR="$HOME/Applications"
VERSION="$(tr -d '[:space:]' < VERSION)"

INSTALL=1
LAUNCH=0
DMG=0
case "${1:-}" in
	--no-install) INSTALL=0 ;;
	--launch) INSTALL=1; LAUNCH=1 ;;
	--dmg) INSTALL=0; DMG=1 ;;
	"") ;;
	*) echo "unknown option: $1" >&2; exit 2 ;;
esac

echo "==> Building $APP_NAME $VERSION (release)"
cargo build --release -p requestie-app

echo "==> Assembling $APP"
rm -rf "$BUILD_DIR"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"

cp "target/release/$BIN_NAME" "$APP/Contents/MacOS/$BIN_NAME"
chmod +x "$APP/Contents/MacOS/$BIN_NAME"
cp Resources/Info.plist "$APP/Contents/Info.plist"
if [[ -f Resources/AppIcon.icns ]]; then
	cp Resources/AppIcon.icns "$APP/Contents/Resources/AppIcon.icns"
fi
printf 'APPL????' > "$APP/Contents/PkgInfo"
/usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString $VERSION" "$APP/Contents/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleVersion $VERSION" "$APP/Contents/Info.plist"

echo "==> Ad-hoc signing $APP"
codesign --force --sign - --identifier "$BUNDLE_ID" "$APP"
codesign --verify --strict "$APP"

if [[ "$DMG" == "1" ]]; then
	DMG_PATH="$BUILD_DIR/$APP_NAME-$VERSION.dmg"
	echo "==> Packaging $DMG_PATH"
	STAGE="$(mktemp -d)"
	trap 'rm -rf "$STAGE"' EXIT
	cp -R "$APP" "$STAGE/$APP_NAME.app"
	ln -s /Applications "$STAGE/Applications"
	hdiutil create -quiet -volname "$APP_NAME $VERSION" \
		-srcfolder "$STAGE" -ov -format UDZO "$DMG_PATH"
	echo "Done: $DMG_PATH"
	exit 0
fi

if [[ "$INSTALL" == "1" ]]; then
	echo "==> Installing to $INSTALL_DIR/$APP_NAME.app"
	mkdir -p "$INSTALL_DIR"
	pkill -x "$BIN_NAME" 2>/dev/null || true
	rm -rf "$INSTALL_DIR/$APP_NAME.app"
	cp -R "$APP" "$INSTALL_DIR/$APP_NAME.app"
	echo "Installed: $INSTALL_DIR/$APP_NAME.app"
	if [[ "$LAUNCH" == "1" ]]; then
		echo "==> Launching $INSTALL_DIR/$APP_NAME.app"
		env -i HOME="$HOME" USER="${USER:-}" PATH="/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin" \
			/usr/bin/open "$INSTALL_DIR/$APP_NAME.app"
	fi
else
	echo "Done: $APP"
fi
