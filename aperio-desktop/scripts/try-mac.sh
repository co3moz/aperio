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
no_client() { ! pgrep -f "$app/Contents/MacOS/aperio-client" >/dev/null; }

# How many windows of the app are on the screen. The system tells anybody
# whose they are, and only their titles take a permission.
cat >"$work/windows.swift" <<'SWIFT'
import CoreGraphics
let all = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as! [[String: Any]]
print(all.filter { $0["kCGWindowOwnerName"] as? String == "Aperio" && $0["kCGWindowLayer"] as? Int == 0 }.count)
SWIFT
swiftc -o "$work/windows" "$work/windows.swift"
windows() { [ "$("$work/windows")" = "$1" ]; }

say 'Installing it'
hdiutil attach -quiet -nobrowse -mountpoint "$work/mount" "$dmg"
rm -rf "$app"
cp -R "$work/mount/Aperio.app" /Applications/
hdiutil detach -quiet "$work/mount"
for program in aperio-desktop aperio-client; do
  kinds=$(lipo -archs "$app/Contents/MacOS/$program")
  echo "$program: $kinds"
  case "$kinds" in
    *x86_64*arm64* | *arm64*x86_64*) ;;
    *) fail "$program does not run on every Mac" ;;
  esac
done
codesign --verify --deep --strict "$app" || fail 'the signature does not hold'
"$app/Contents/MacOS/aperio-client" --version
# What a Mac says to somebody who downloaded it. Nothing is notarized yet, so
# this refuses, and people have to allow the app once.
spctl --assess --verbose "$app" || true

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

say 'A link of the dashboard'
open "aperio://connect?server=http%3A%2F%2F127.0.0.1%3A$port&token=$token"
sleep 3
picture 3-link
shared || fail 'the link stopped what was shared'

say 'Quitting it'
osascript -e 'tell application "Aperio" to quit' || fail 'it does not take being asked to quit'
wait_for 'its clients are gone' no_client
wait_for 'the folder is not shared any more' not_shared

say 'It works'
