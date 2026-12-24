#!/bin/bash
# Installs a built .dmg the way a person does and uses the app in it against a
# server on this computer. For a machine nobody sits at, which is where the
# app for the Mac is built: it leaves pictures of the screen.
#
#   scripts/try-mac.sh <Aperio.dmg> <aperio-server> <folder for the pictures>
set -euo pipefail

dmg=$1
server=$2
out=$3
app=/Applications/Aperio.app
port=18080
token=trial-token-0123456789abcdef
work=$(mktemp -d)
mkdir -p "$out" "$work/data" "$work/server" "$work/site" "$work/mount"

say() { printf '\n== %s\n' "$*"; }

fail() {
  echo "FAILED: $*"
  picture failed
  echo "--- the app's log"
  tail -40 "$work"/data/*.log 2>/dev/null || true
  echo "--- the server's log"
  tail -20 "$work/server.log" 2>/dev/null || true
  exit 1
}

picture() { screencapture -x "$out/$1.png" || echo "no picture of $1"; }

# Waits up to half a minute for a command to succeed.
wait_for() {
  local what=$1
  shift
  for _ in $(seq 60); do
    if "$@"; then
      echo "ok: $what"
      return
    fi
    sleep 0.5
  done
  fail "$what"
}

shared() { [ "$(curl -s -m 2 -H 'Host: mac.lab.test' "http://127.0.0.1:$port/")" = 'from the mac' ]; }
not_shared() { ! shared; }
nothing_runs() { ! pgrep -f "$app/Contents/MacOS/" >/dev/null; }

# How many windows of the app are on the screen, and where the first one is.
# The system tells anybody whose they are, and only their titles take a
# permission. Given a place in that window, the mouse goes there.
cat >"$work/look.swift" <<'SWIFT'
import CoreGraphics
import Foundation
let all = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as! [[String: Any]]
let own = all.filter { $0["kCGWindowOwnerName"] as? String == "Aperio" && $0["kCGWindowLayer"] as? Int == 0 }
let at = own.first.flatMap { CGRect(dictionaryRepresentation: $0["kCGWindowBounds"] as! CFDictionary) } ?? .zero
print(own.count, Int(at.minX), Int(at.minY))
if CommandLine.arguments.count == 3, let x = Double(CommandLine.arguments[1]), let y = Double(CommandLine.arguments[2]) {
  // There in a few steps, for a mouse that is suddenly somewhere entered nothing.
  for step in stride(from: 30.0, through: 0.0, by: -5.0) {
    let to = CGPoint(x: at.minX + x + step, y: at.minY + y + step)
    CGEvent(mouseEventSource: nil, mouseType: .mouseMoved, mouseCursorPosition: to, mouseButton: .left)?.post(tap: .cghidEventTap)
    usleep(40_000)
  }
}
SWIFT
swiftc -o "$work/look" "$work/look.swift"
windows() { [ "$("$work/look" | cut -d' ' -f1)" = "$1" ]; }

install_app() {
  hdiutil attach -quiet -nobrowse -mountpoint "$work/mount" "$dmg"
  rm -rf "$app"
  cp -R "$work/mount/Aperio.app" /Applications/
  hdiutil detach -quiet "$work/mount"
}

say 'Installing it'
install_app
[ "$(ls "$app/Contents/MacOS")" = aperio-desktop ] || fail 'there is more than one program in it'
kinds=$(lipo -archs "$app/Contents/MacOS/aperio-desktop")
echo "it is for: $kinds"
case "$kinds" in
  *x86_64*arm64* | *arm64*x86_64*) ;;
  *) fail 'it does not run on every Mac' ;;
esac
codesign --verify --deep --strict "$app" || fail 'the signature does not hold'
"$app/Contents/MacOS/aperio-desktop" client --version || fail 'it is not the client too'

say 'A server, and something to share'
printf 'from the mac' >"$work/site/index.html"
echo '{"settings": {"access": "public"}}' >"$work/init.json"
PORT=$port APERIO_SERVER_TOKEN=$token APERIO_DATA_DIR=$work/server APERIO_INIT_FILE=$work/init.json \
  "$server" >"$work/server.log" 2>&1 &
server_pid=$!
trap 'kill $server_pid 2>/dev/null || true' EXIT
wait_for 'the server answers' curl -sf -o /dev/null "http://127.0.0.1:$port/aperio/health"
cat >"$work/data/settings.json" <<JSON
{
  "accounts": [{
    "id": "127_0_0_1_$port",
    "server": { "url": "http://127.0.0.1:$port", "token": "$token" },
    "services": [{
      "id": "site", "title": "My folder", "source": { "kind": "folder", "path": "$work/site" },
      "hostname": "mac.lab.test", "visitors": { "who": "everyone" }, "on": true
    }]
  }]
}
JSON

say 'Started with the computer, which is without its window'
open -a "$app" --env "APERIO_DESKTOP_DIR=$work/data" --args --hidden
wait_for 'the folder is shared' shared
windows 0 || fail 'there is a window nobody asked for'
picture 1-hidden

say 'A click on its icon in the Dock'
open -a "$app"
wait_for 'the window is there' windows 1
sleep 3
picture 2-window
"$work/look" 35 70
sleep 1
picture 2-window-with-the-mouse-on-the-logo

say 'A link of the dashboard'
open "aperio://connect?server=http%3A%2F%2F127.0.0.1%3A$port&token=$token"
sleep 3
picture 3-link
shared || fail 'the link stopped what was shared'

say 'Quitting it'
osascript -e 'tell application "Aperio" to quit' || fail 'it does not take being asked to quit'
wait_for 'nothing of it runs any more' nothing_runs
wait_for 'the folder is not shared any more' not_shared

if command -v brew >/dev/null; then
  say 'The same with Homebrew, from a tap of its own'
  export HOMEBREW_NO_AUTO_UPDATE=1 HOMEBREW_NO_ENV_HINTS=1
  brew --version | head -1
  rm -rf "$app"
  version=$(basename "$dmg" | cut -d_ -f2)
  mkdir -p "$work/assets" "$work/rendered"
  # The script renders all of a release. Only the cask is tried here.
  for bin in aperio-client aperio-server; do
    for file in {aarch64,x86_64}-{apple-darwin,unknown-linux-gnu}.tar.gz x86_64-pc-windows-msvc.zip; do
      printf '%064d  -\n' 0 >"$work/assets/$bin-$file.sha256"
    done
  done
  shasum -a 256 "$dmg" >"$work/assets/$(basename "$dmg").sha256"
  "$(dirname "$0")/../../tools/packaging/render-manifests.sh" "$version" "$work/assets" "$work/rendered" >/dev/null
  brew tap-new --no-git aperio/trial >/dev/null
  tap=$(brew --repository aperio/trial)
  mkdir -p "$tap/Casks"
  cp "$work/rendered/aperio.rb" "$tap/Casks/aperio.rb"
  brew style "$tap/Casks/aperio.rb" || fail 'Homebrew does not like how the cask is written'
  # From here rather than from a release that is not out yet.
  file_url="file://$(cd "$(dirname "$dmg")" && pwd)/$(basename "$dmg")"
  sed -i '' "s|^  url \".*|  url \"$file_url\"|" "$tap/Casks/aperio.rb"
  brew install --cask aperio/trial/aperio || fail 'brew does not install it'
  if xattr -lr "$app" | grep -q com.apple.quarantine; then fail 'it still has the mark of a download'; fi
  open "$app" &
  wait_for 'it opens without a question' windows 1
  sleep 3
  picture 4-brew
  brew uninstall --cask aperio/trial/aperio || fail 'brew does not remove it'
  [ ! -e "$app" ] || fail 'the app is still there'
  wait_for 'nothing of it runs any more' nothing_runs
  brew untap aperio/trial >/dev/null
fi

# The last thing here, because it leaves the Mac with a question nobody answers.
say 'What a Mac says to somebody who downloaded it'
# Nothing is notarized yet, so it refuses. The pictures are of the words it has
# for that and of the way out, which the documentation has to prepare people
# for.
install_app
spctl --assess --verbose=4 --type execute "$app" || true
codesign --display --verbose=2 "$app" 2>&1 | grep -E 'Signature|flags|Identifier' || true
xattr -r -w com.apple.quarantine "0083;$(printf %x "$(date +%s)");Safari;$(uuidgen)" "$app"
# Not waited for: it comes back when somebody has answered.
open "$app" &
sleep 8
picture 5-downloaded
osascript -e 'tell application "System Events" to click button "Done" of window 1 of process "CoreServicesUIAgent"' || true
sleep 1
open 'x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension?Security' &
sleep 8
picture 6-settings

say 'It works'
