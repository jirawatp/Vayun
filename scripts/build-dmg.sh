#!/usr/bin/env bash
# Builds Vayun.app and a drag-to-Applications disk image for macOS. The app includes the agent's
# runtime (scripts/bundle-runtime.sh), so it runs without a checkout.
# Usage: scripts/build-dmg.sh [--universal] [--install]
#   --universal  one build for Apple silicon and Intel, without the bundled agent (needs both Rust
#                targets; the script adds them)
#   --install    also copies the app to /Applications, replacing an older copy
# Signing is optional: set APPLE_SIGNING_IDENTITY to sign with it. Notarizing an app with the bundled
# runtime is not set up yet. Without an identity the app is ad-hoc signed: the first time, open it, then
# choose Open Anyway in System Settings > Privacy & Security.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export PATH="$HOME/.cargo/bin:$HOME/.local/opt/node/bin:$HOME/.local/bin:$PATH"
cd "$ROOT"

need() {
  echo "Building Vayun needs $1. $2" >&2
  exit 1
}
case "$(uname)" in
  Darwin) ;;
  Linux) need "a Mac" "On Linux, build with scripts/build-linux.sh instead." ;;
  MINGW*|MSYS*|CYGWIN*) need "a Mac" "On Windows, build with scripts\\build-exe.ps1 in PowerShell instead." ;;
  *) need "a Mac" "This script builds the macOS installer only." ;;
esac
command -v cargo >/dev/null || need "Rust" "Install it from https://rustup.rs"
command -v npm >/dev/null || need "Node.js" "Install it from https://nodejs.org"
xcrun --find swift >/dev/null 2>&1 || need "the Command Line Tools" "Install them with: xcode-select --install"

universal=0
install=0
for arg in "$@"; do
  case "$arg" in
    --universal) universal=1 ;;
    --install) install=1 ;;
    *) echo "Unknown option: $arg" >&2; exit 2 ;;
  esac
done

[ -d node_modules ] || npm ci

# Writes build/THIRD_PARTY_LICENSES.txt, which tauri.licenses.conf.json bundles. Takes the Rust targets and Python options.
licenses() {
  python3 "$ROOT/scripts/third_party_licenses.py" --out "$ROOT/build/THIRD_PARTY_LICENSES.txt" \
    --standard-texts "$ROOT/scripts/license-texts" --overrides "$ROOT/scripts/license-overrides.json" \
    --adapted "$ROOT/scripts/adapted-code.json" \
    --cargo-manifest "$ROOT/src-tauri/Cargo.toml" --node-root "$ROOT" "$@"
}

out="src-tauri/target/release/bundle"
app="$out/macos/Vayun.app"
if [ -z "${APPLE_SIGNING_IDENTITY:-}" ]; then
  echo "No APPLE_SIGNING_IDENTITY set: building an ad-hoc signed app."
fi

if [ "$universal" = 1 ]; then
  # The agent's runtime is built for one architecture, so a universal app runs it from a checkout.
  echo "A universal build has no bundled agent: run scripts/start.sh in a checkout before opening it."
  rustup target add aarch64-apple-darwin x86_64-apple-darwin >/dev/null
  out="src-tauri/target/universal-apple-darwin/release/bundle"
  app="$out/macos/Vayun.app"
  licenses --rust-target aarch64-apple-darwin --rust-target x86_64-apple-darwin --no-python
  npx tauri build --bundles app,dmg --target universal-apple-darwin --config src-tauri/tauri.licenses.conf.json
  dmg="$(ls -t "$out"/dmg/*.dmg | head -n 1)"
else
  "$ROOT/scripts/bundle-runtime.sh"
  licenses --rust-target "$(rustc -vV | sed -n 's/^host: //p')" \
    --python-site "$ROOT/build/runtime/lib/python3.12/site-packages" \
    --python-site-label bridge/runtime/lib/python3.12/site-packages
  # Notarizing happens after the runtime is added, so Tauri only builds and signs here.
  env -u APPLE_ID -u APPLE_PASSWORD -u APPLE_TEAM_ID npx tauri build --bundles app \
    --config src-tauri/tauri.licenses.conf.json
  ditto "$ROOT/build/runtime" "$app/Contents/Resources/bridge/runtime"
  # The screen stream helper (watch_and_click's fast area mode), signed on its own with a fixed identifier so
  # the user's Screen Recording grant outlives updates. Contents/Helpers is where nested apps belong; the
  # bridge looks for it there (screen_stream.bundled_helper).
  "$ROOT/scripts/build-screen-stream.sh"
  rm -rf "$app/Contents/Helpers/VayunScreenStream.app"
  mkdir -p "$app/Contents/Helpers"
  ditto "$ROOT/build/native/VayunScreenStream.app" "$app/Contents/Helpers/VayunScreenStream.app"
  VAYUN_CHECK_SCREEN_STREAM=1 PYTHONPATH="$app/Contents/Resources/bridge" \
    "$app/Contents/Resources/bridge/runtime/bin/python3" -B -s "$ROOT/scripts/check_runtime.py"
  # Seals the added runtime and helper (the helper keeps its own signature: no --deep). With an identity this drops Tauri's hardened runtime option and leaves the
  # runtime's own binaries ad-hoc signed; notarizing needs both, which this script does not do yet.
  codesign --force --sign "${APPLE_SIGNING_IDENTITY:--}" "$app"

  version="$(node -p "require('./src-tauri/tauri.conf.json').version")"
  arch="$(uname -m | sed 's/arm64/aarch64/; s/x86_64/x64/')"
  dmg="$out/dmg/Vayun_${version}_${arch}.dmg"
  stage="$(mktemp -d)"
  uncompressed="$(mktemp -d)"
  trap 'rm -rf "$stage" "$uncompressed"' EXIT
  ditto "$app" "$stage/Vayun.app"
  ln -s /Applications "$stage/Applications"
  mkdir -p "$out/dmg"
  rm -f "$dmg"
  # Two steps: hdiutil create leaves hundreds of MB of unused space in a compressed image, and convert does not.
  hdiutil create -quiet -volname Vayun -srcfolder "$stage" -format UDRO "$uncompressed/image.dmg"
  hdiutil convert -quiet "$uncompressed/image.dmg" -format ULMO -o "$dmg"
fi
echo
echo "Disk image: $ROOT/$dmg"
echo "App:        $ROOT/$app"

if [ "$install" = 1 ]; then
  osascript -e 'quit app "Vayun"' >/dev/null 2>&1 || true
  rm -rf /Applications/Vayun.app
  ditto "$app" /Applications/Vayun.app
  echo "Installed:  /Applications/Vayun.app"
fi
