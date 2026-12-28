#!/usr/bin/env bash
set -euo pipefail
set +m

# Safari Private Browsing blocks OPFS sync access handles. safaridriver cannot
# start a private session. Once a private window exists, Safari stops answering
# Apple events about its windows (error -1712), so this uses System Events for
# the menu, the address bar, and the close. It types into a new private Start
# Page only, and it closes only a window title that was not open before.
# A private window reports NotAllowedError, SecurityError, or UnknownError.
# UnknownError's stock text says "out of memory"; that is not a quota failure.

if [[ "$(uname -s)" != Darwin ]]; then
  echo "safari private probe requires macOS" >&2
  exit 2
fi
if [[ ! -d /Applications/Safari.app ]]; then
  echo "missing Safari" >&2
  exit 2
fi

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
  local seen=0 title
  while IFS= read -r title; do
    if [[ $seen -eq 0 ]]; then
      [[ $title == "Bring All to Front" ]] && seen=1
      continue
    fi
    case $title in
      "" | "missing value" | "Arrange in Front") continue ;;
    esac
    printf '%s\n' "$title"
  done
}

close_new_windows() {
  [[ -f $root/before ]] || return 0
  local after title
  after=$(window_titles | document_titles || true)
  while IFS= read -r title; do
    [[ -n $title ]] || continue
    if [[ -f $root/before ]] && grep -Fxq -- "$title" "$root/before"; then
      continue
    fi
    case $title in
      "yomi-safari-private-probe" | "Start Page" | "Private Browsing" | "Favorites" | "Favourites" | *127.0.0.1* | *Private*)
        osascript - "$title" << 'APP' || true
on run argv
  set targetLabel to item 1 of argv
  with timeout of 8 seconds
    tell application "System Events"
      tell process "Safari"
        click menu item targetLabel of menu "Window" of menu bar 1
        delay 0.3
        set frontName to name of window 1 as text
        if frontName is targetLabel or frontName starts with targetLabel then
          keystroke "w" using {command down}
        end if
      end tell
    end tell
  end timeout
end run
APP
        ;;
    esac
  done <<< "$after"
}

cat > "$root/worker.js" << 'EOF'
self.onmessage = async () => {
  try {
    const dir = await navigator.storage.getDirectory();
    const file = await dir.getFileHandle("yomi-private-probe", { create: true });
    const access = await file.createSyncAccessHandle();
    access.close();
    self.postMessage("persistent");
  } catch (err) {
    const name = err && err.name ? err.name : "error";
    const message = err && err.message ? err.message : "";
    self.postMessage(message ? name + " " + message : name);
  }
};
EOF

cat > "$root/index.html" << 'EOF'
<!doctype html>
<title>yomi-safari-private-probe</title>
<pre id="out">running</pre>
<script>
const out = document.querySelector("#out");
function report(message) {
  const text = "private " + message;
  out.textContent = text;
  fetch("/result?m=" + encodeURIComponent(text), { cache: "no-store" }).catch(() => {});
}
const worker = new Worker("worker.js");
worker.onerror = () => report("error");
worker.onmessage = (event) => report(event.data);
worker.postMessage("go");
</script>
EOF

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
osascript >/dev/null << 'APP'
with timeout of 15 seconds
  tell application "System Events"
    tell process "Safari"
      set frontmost to true
      click menu item "New Private Window" of menu "File" of menu bar 1
      return "opened"
    end tell
  end tell
end timeout
APP
sleep 0.8
new_title=""
while IFS= read -r title; do
  [[ -n $title ]] || continue
  if grep -Fxq -- "$title" "$root/before"; then
    continue
  fi
  case $title in
    "Start Page" | "Private Browsing" | "Favorites" | "Favourites" | *Private*)
      if [[ -n $new_title ]]; then
        echo "safari private probe opened more than one window" >&2
        exit 1
      fi
      new_title=$title
      ;;
    *)
      echo "safari private probe opened unexpected window: $title" >&2
      exit 1
      ;;
  esac
done <<< "$(window_titles | document_titles)"
if [[ -z $new_title ]]; then
  echo "safari private probe did not open a private window" >&2
  exit 1
fi
osascript >/dev/null - "$url" "$new_title" << 'APP'
on run argv
  set pageUrl to item 1 of argv
  set targetLabel to item 2 of argv
  with timeout of 15 seconds
    tell application "System Events"
      tell process "Safari"
        set frontmost to true
        click menu item targetLabel of menu "Window" of menu bar 1
        delay 0.3
        set frontName to name of window 1 as text
        if frontName is not targetLabel and frontName does not start with targetLabel then
          error "private window is not front: " & frontName
        end if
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

body=""
for _ in $(seq 1 100); do
  if [[ -s $PROBE_RESULT ]]; then
    body=$(cat "$PROBE_RESULT")
    break
  fi
  sleep 0.3
done
printf '%s\n' "$body"
case $body in
  "private NotAllowedError"* | "private SecurityError"* | "private UnknownError"*) ;;
  "")
    echo "safari private probe timed out" >&2
    exit 1
    ;;
  *)
    echo "safari private probe expected NotAllowedError or SecurityError" >&2
    exit 1
    ;;
esac
