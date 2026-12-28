#!/usr/bin/env bash
set -euo pipefail
set +m

# Safari Private Browsing blocks OPFS sync access handles. safaridriver cannot
# start a private session. Once a private window exists, Safari stops answering
# Apple events about its windows (error -1712), so this uses System Events for
# the menu, the address bar, and the close. It types into the new window and
# closes only a title whose count increased. The new window is the last
# Window-menu item with that title. The runner names it "Start Page".
# Window titles are the items after the last separator.
# "Lock All Private Windows" stays while a private window exists in back.
# The page opens WebStore. SahpoolOrEphemeral must come back EphemeralFallback
# and still read a row. SahpoolOnly must come back EphemeralFallbackRequired.

if [[ "$(uname -s)" != Darwin ]]; then
  echo "safari private probe requires macOS" >&2
  exit 2
fi
if [[ ! -d /Applications/Safari.app ]]; then
  echo "missing Safari" >&2
  exit 2
fi
sw_vers || true
osascript -e 'tell application "Safari" to return version' || true

root=$(mktemp -d "${TMPDIR:-/tmp}/yomi-safari-private.XXXXXX")
server=""
opened=0
cleanup() {
  if [[ -n $server ]]; then
    kill "$server" 2>/dev/null || true
  fi
  if [[ $opened -eq 1 ]]; then
    close_new_windows || true
  fi
  rm -rf "$root"
}
trap cleanup EXIT

window_titles() {
  osascript << 'APP'
with timeout of 8 seconds
  set AppleScript's text item delimiters to linefeed
  tell application "System Events"
    tell process "Safari"
      return (name of menu items of menu "Window" of menu bar 1) as text
    end tell
  end tell
end timeout
APP
}

document_titles() {
  python3 -c '
import sys
lines = sys.stdin.read().splitlines()
last_sep = -1
for index, line in enumerate(lines):
    if line in ("", "missing value"):
        last_sep = index
kept = lines[last_sep + 1 :] if last_sep >= 0 else lines
skip = {
    "Minimize", "Minimise", "Zoom", "Fill", "Center", "Centre",
    "Full Screen", "Enter Full Screen", "Exit Full Screen",
    "Show Previous Tab", "Show Next Tab", "Show All Tabs",
    "Bring All to Front", "Arrange in Front",
    "Minimize All", "Minimise All", "Zoom All", "Merge All Windows",
    "Move Window to Left Side of Screen", "Move Window to Right Side of Screen",
    "Tile Window to Left of Screen", "Tile Window to Right of Screen",
    "Replace Tiled Window", "Move Tab to New Window",
    "Move Tab to New Private Window", "Lock All Private Windows",
}
for line in kept:
    if line in skip or line == "missing value":
        continue
    print(line)
'
}

increased_titles() {
  python3 - "$root/before" "$root/after" << 'PY'
import sys
from collections import Counter

def load(path):
    try:
        return [line for line in open(path, encoding="utf-8").read().splitlines() if line]
    except FileNotFoundError:
        return []

before = Counter(load(sys.argv[1]))
after = Counter(load(sys.argv[2]))
for title in after:
    if after[title] > before[title]:
        print(title)
PY
}

close_private_title() {
  local title=$1
  [[ -n $title ]] || return 0
  osascript - "$title" << 'APP' || true
on run argv
  set targetLabel to item 1 of argv
  with timeout of 8 seconds
    tell application "System Events"
      tell process "Safari"
        set matches to every menu item of menu "Window" of menu bar 1 whose name is targetLabel
        if (count of matches) is 0 then return
        repeat with i from (count of matches) to 1 by -1
          click item i of matches
          delay 0.2
          set frontName to name of window 1 as text
          set privateFront to frontName contains "Private" or frontName contains "yomi-safari-private-probe"
          if privateFront is false then
            set menuNames to name of menu items of menu "Window" of menu bar 1
            repeat with menuName in menuNames
              if (menuName as text) is "Move Tab to New Private Window" then
                set privateFront to true
                exit repeat
              end if
            end repeat
          end if
          if privateFront then
            keystroke "w" using {command down}
            exit repeat
          end if
        end repeat
      end tell
    end tell
  end timeout
end run
APP
}

close_new_windows() {
  [[ -f $root/before ]] || return 0
  window_titles | document_titles > "$root/after" || true
  close_private_title "yomi-safari-private-probe"
  local title
  while IFS= read -r title; do
    [[ $title == "yomi-safari-private-probe" ]] && continue
    close_private_title "$title"
  done <<< "$(increased_titles || true)"
}

repo=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
sysroot=$(rustc --print sysroot)
host_triple=$(rustc -vV | awk '/^host: / { print $2 }')
llvm_bin=$sysroot/lib/rustlib/$host_triple/bin
# Apple ar drops wasm objects. rustup llvm-ar is used when the llvm-tools
# component is installed. The macOS tier1 job has no llvm-tools; wasm-cc.sh
# already pointed AR at Homebrew llvm-ar.
if [[ -x $llvm_bin/llvm-ar ]]; then
  ar=$llvm_bin/llvm-ar
  ranlib=$llvm_bin/llvm-ranlib
elif [[ -n ${AR_wasm32_unknown_unknown:-} && -x ${AR_wasm32_unknown_unknown} ]]; then
  ar=$AR_wasm32_unknown_unknown
  ranlib=${RANLIB_wasm32_unknown_unknown:-}
else
  echo "missing llvm-ar" >&2
  exit 2
fi
export AR=$ar
export AR_wasm32_unknown_unknown=$ar
if [[ -x $ranlib ]]; then
  export RANLIB=$ranlib
  export RANLIB_wasm32_unknown_unknown=$ranlib
fi
if [[ -x $HOME/.local/bin/wasm-bindgen ]]; then
  bindgen=$HOME/.local/bin/wasm-bindgen
elif command -v wasm-bindgen >/dev/null 2>&1; then
  bindgen=$(command -v wasm-bindgen)
else
  echo "missing wasm-bindgen" >&2
  exit 2
fi
bindgen_line=$("$bindgen" --version 2>&1)
bindgen_line=${bindgen_line%%$'\n'*}
case $bindgen_line in
  "wasm-bindgen 0.2.131" | "wasm-bindgen 0.2.131 "*) ;;
  *)
    echo "wasm-bindgen 0.2.131 required, got: $bindgen_line" >&2
    exit 2
    ;;
esac
build=$repo/target/wasm-gate/sqlite
src=$build/wasm32-unknown-unknown/wasm-release/web_store_probe.wasm
(
  cd "$repo"
  cargo build --locked -p web-store-probe --profile wasm-release --target wasm32-unknown-unknown --target-dir "$build"
)
"$bindgen" --target web --out-dir "$root" --out-name probe "$src"
cp "$repo/crates/yomi-bench/web-store-probe/page/worker.js" "$root/worker.js"
cp "$repo/crates/yomi-bench/web-store-probe/page/private.html" "$root/index.html"

export PROBE_ROOT=$root
export PROBE_PORT=$root/port
export PROBE_RESULT=$root/result
set -m
python3 - << 'PY' &
import os
import urllib.parse
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer

class Handler(SimpleHTTPRequestHandler):
    def __init__(self, *args, **kwargs):
        super().__init__(*args, directory=os.environ["PROBE_ROOT"], **kwargs)

    def guess_type(self, path):
        if path.endswith(".wasm"):
            return "application/wasm"
        if path.endswith(".js"):
            return "text/javascript"
        return super().guess_type(path)

    def do_GET(self):
        parsed = urllib.parse.urlparse(self.path)
        if parsed.path != "/result":
            return super().do_GET()
        message = urllib.parse.parse_qs(parsed.query).get("m", [""])[0]
        dest = os.environ["PROBE_RESULT"]
        temporary = dest + ".tmp"
        with open(temporary, "w", encoding="utf-8") as handle:
            handle.write(message)
        os.replace(temporary, dest)
        self.send_response(204)
        self.end_headers()

    def log_message(self, fmt, *args):
        return

httpd = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
with open(os.environ["PROBE_PORT"], "w", encoding="utf-8") as handle:
    handle.write(str(httpd.server_address[1]))
httpd.serve_forever()
PY
server=$!
disown || true

port=""
for _ in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20; do
  if [[ -s $PROBE_PORT ]]; then
    port=$(cat "$PROBE_PORT")
    break
  fi
  if ! kill -0 "$server" 2>/dev/null; then
    echo "private probe server exited" >&2
    exit 1
  fi
  sleep 0.1
done
if [[ -z $port ]]; then
  echo "private probe server has no port" >&2
  exit 1
fi

osascript << 'APP'
with timeout of 15 seconds
  tell application "Safari" to activate
end timeout
APP
sleep 0.4
window_titles | document_titles > "$root/before"
url="http://127.0.0.1:${port}/index.html"
opened=1
new_title=""
if ! osascript >/dev/null 2>"$root/open-err" << 'APP'
with timeout of 15 seconds
  tell application "System Events"
    tell process "Safari"
      set frontmost to true
      key code 53
      delay 0.2
      click menu item "New Private Window" of menu "File" of menu bar 1
    end tell
  end tell
end timeout
APP
then
  echo "safari private probe could not click New Private Window" >&2
  cat "$root/open-err" >&2 || true
  exit 1
fi
for _ in $(seq 1 8); do
  sleep 0.4
  window_titles | document_titles > "$root/after" || true
  increased=$(increased_titles || true)
  count=0
  picked=""
  while IFS= read -r title; do
    [[ -n $title ]] || continue
    count=$((count + 1))
    picked=$title
  done <<< "$increased"
  if [[ $count -gt 1 ]]; then
    echo "safari private probe opened more than one window" >&2
    printf '%s\n' "$increased" >&2
    exit 1
  fi
  if [[ $count -eq 1 ]]; then
    new_title=$picked
    break
  fi
done
if [[ -z $new_title ]]; then
  echo "safari private probe did not open a private window" >&2
  echo "window menu:" >&2
  window_titles >&2 || true
  exit 1
fi
echo "private window title: $new_title"
focused=0
for _ in 1 2 3 4 5; do
  if osascript >/dev/null - "$url" "$new_title" 2>"$root/open-err" << 'APP'
on run argv
  set pageUrl to item 1 of argv
  set targetLabel to item 2 of argv
  with timeout of 15 seconds
    tell application "System Events"
      tell process "Safari"
        set frontmost to true
        set matches to every menu item of menu "Window" of menu bar 1 whose name is targetLabel
        set matchCount to count of matches
        if matchCount is 0 then error "no window menu item " & targetLabel
        click item matchCount of matches
        delay 0.4
        set frontName to name of window 1 as text
        set privateFront to frontName contains "Private" or frontName contains targetLabel or targetLabel contains frontName
        if privateFront is false then
          set menuNames to name of menu items of menu "Window" of menu bar 1
          repeat with menuName in menuNames
            if (menuName as text) is "Move Tab to New Private Window" or (menuName as text) is "Lock All Private Windows" then
              set privateFront to true
              exit repeat
            end if
          end repeat
        end if
        if privateFront is false then error "private window is not front: " & frontName & " matches " & matchCount
        keystroke "l" using {command down}
        delay 0.3
        keystroke pageUrl
        delay 0.1
        keystroke return
      end tell
    end tell
  end timeout
end run
APP
  then
    focused=1
    break
  fi
  sleep 0.5
done
if [[ $focused -ne 1 ]]; then
  echo "safari private probe could not focus the private window" >&2
  cat "$root/open-err" >&2 || true
  echo "window menu:" >&2
  window_titles >&2 || true
  exit 1
fi

body=""
for _ in $(seq 1 300); do
  if [[ -s $PROBE_RESULT ]]; then
    body=$(cat "$PROBE_RESULT")
    break
  fi
  sleep 0.3
done
printf '%s\n' "$body"
case $body in
  "private ephemeral EphemeralFallback") ;;
  "")
    echo "safari private probe timed out" >&2
    exit 1
    ;;
  *)
    echo "safari private probe expected ephemeral EphemeralFallback" >&2
    exit 1
    ;;
esac
