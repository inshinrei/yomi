#!/usr/bin/env bash
set -euo pipefail

root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$root"

for tool in cargo rustc python3; do
  if ! command -v "$tool" >/dev/null 2>&1; then
    echo "missing $tool" >&2
    exit 2
  fi
done

# Apple ar runs ranlib, and ranlib drops wasm objects that are not Mach-O.
# The sqlite staticlib then has an empty index and rust-lld misses sqlite3_*.
sysroot=$(rustc --print sysroot)
host_triple=$(rustc -vV | awk '/^host: / { print $2 }')
llvm_bin=$sysroot/lib/rustlib/$host_triple/bin
if [[ ! -x $llvm_bin/llvm-ar ]]; then
  echo "missing llvm-ar (rustup component add llvm-tools)" >&2
  exit 2
fi
export AR=$llvm_bin/llvm-ar
if [[ -x $llvm_bin/llvm-ranlib ]]; then
  export RANLIB=$llvm_bin/llvm-ranlib
fi

if [[ -x $HOME/.local/bin/wasm-bindgen ]]; then
  bindgen=$HOME/.local/bin/wasm-bindgen
elif command -v wasm-bindgen >/dev/null 2>&1; then
  bindgen=$(command -v wasm-bindgen)
else
  echo "missing wasm-bindgen" >&2
  exit 2
fi
bindgen_version=$("$bindgen" --version 2>&1)
bindgen_line=${bindgen_version%%$'\n'*}
case $bindgen_line in
  "wasm-bindgen 0.2.131" | "wasm-bindgen 0.2.131 "*) ;;
  *)
    echo "wasm-bindgen 0.2.131 required, got: $bindgen_line" >&2
    exit 2
    ;;
esac

if [[ -n ${CHROME:-} ]]; then
  chrome=$CHROME
elif [[ -x "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" ]]; then
  chrome="/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
elif command -v google-chrome >/dev/null 2>&1; then
  chrome=$(command -v google-chrome)
elif command -v google-chrome-stable >/dev/null 2>&1; then
  chrome=$(command -v google-chrome-stable)
elif command -v chromium >/dev/null 2>&1; then
  chrome=$(command -v chromium)
elif command -v chromium-browser >/dev/null 2>&1; then
  chrome=$(command -v chromium-browser)
else
  echo "missing chrome" >&2
  exit 2
fi

build=target/wasm-gate/sqlite
src=$build/wasm32-unknown-unknown/wasm-release/web_store_probe.wasm
bg=target/wasm-gate/probe-bindgen
page=crates/yomi-bench/web-store-probe/page

cargo build --locked -p web-store-probe --profile wasm-release --target wasm32-unknown-unknown --target-dir "$build"

if [[ ! -f $src ]]; then
  echo "missing $src" >&2
  exit 1
fi
rm -rf "$bg"
"$bindgen" --target web --out-dir "$bg" --out-name probe "$src"
cp "$page/index.html" "$page/worker.js" "$bg/"

export PROBE_DIR=$bg
export PROBE_CHROME=$chrome
python3 - << 'PY'
import json, os, re, shutil, signal, socket, struct, subprocess, tempfile, threading, time
import urllib.parse
import urllib.request
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer

root = os.environ["PROBE_DIR"]
chrome = os.environ["PROBE_CHROME"]

class Handler(SimpleHTTPRequestHandler):
    def __init__(self, *args, **kwargs):
        super().__init__(*args, directory=root, **kwargs)

    def guess_type(self, path):
        if path.endswith(".wasm"):
            return "application/wasm"
        if path.endswith(".js"):
            return "text/javascript"
        return super().guess_type(path)

    def log_message(self, fmt, *args):
        return

httpd = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
http_port = httpd.server_address[1]
threading.Thread(target=httpd.serve_forever, daemon=True).start()

profile = tempfile.mkdtemp(prefix="yomi-probe-")
log_path = os.path.join(root, "chrome.log")

def stop_chrome(proc):
    if proc.poll() is not None:
        return
    try:
        os.killpg(proc.pid, signal.SIGTERM)
    except ProcessLookupError:
        return
    try:
        proc.wait(timeout=10)
    except subprocess.TimeoutExpired:
        try:
            os.killpg(proc.pid, signal.SIGKILL)
        except ProcessLookupError:
            return
        proc.wait(timeout=5)

def run_page(page, need, seconds):
    debug = socket.socket()
    debug.bind(("127.0.0.1", 0))
    debug_port = debug.getsockname()[1]
    debug.close()
    log = open(log_path, "a")
    proc = subprocess.Popen(
        [
            chrome,
            "--headless=new",
            "--disable-gpu",
            "--no-first-run",
            "--no-default-browser-check",
            "--no-sandbox",
            "--disable-dev-shm-usage",
            f"--user-data-dir={profile}",
            f"--remote-debugging-port={debug_port}",
            "--remote-allow-origins=*",
            "about:blank",
        ],
        stdout=log,
        stderr=log,
        start_new_session=True,
    )
    try:
        def get(path, method="GET"):
            req = urllib.request.Request(f"http://127.0.0.1:{debug_port}{path}", method=method)
            with urllib.request.urlopen(req, timeout=2) as resp:
                return resp.read()

        deadline = time.time() + 20
        version = None
        while time.time() < deadline:
            if proc.poll() is not None:
                raise SystemExit(f"chrome exited {proc.returncode}")
            try:
                version = get("/json/version")
                break
            except Exception:
                time.sleep(0.1)
        if version is None:
            raise SystemExit("chrome devtools did not open")

        target = None
        for method in ("PUT", "GET"):
            try:
                target = json.loads(get("/json/new?" + page, method))
                break
            except Exception:
                target = None
        if not isinstance(target, dict) or "webSocketDebuggerUrl" not in target:
            raise SystemExit(f"devtools target missing: {target!r}")

        ws_url = target["webSocketDebuggerUrl"]
        parsed = urllib.parse.urlparse(ws_url)
        sock = ws_connect(parsed.hostname, parsed.port, parsed.path)
        next_id = 1

        def evaluate(expression):
            nonlocal next_id
            message = {
                "id": next_id,
                "method": "Runtime.evaluate",
                "params": {"expression": expression, "returnByValue": True},
            }
            next_id += 1
            ws_send(sock, json.dumps(message))
            while True:
                payload = json.loads(ws_recv(sock))
                if payload.get("id") == message["id"]:
                    return payload

        text = ""
        deadline = time.time() + seconds
        while time.time() < deadline:
            if proc.poll() is not None:
                raise SystemExit(f"chrome exited {proc.returncode}")
            payload = evaluate("document.getElementById('out') ? document.getElementById('out').textContent : ''")
            value = payload.get("result", {}).get("result", {}).get("value", "")
            text = value if isinstance(value, str) else ""
            if text.startswith("fail") or "\nfail" in text:
                break
            if all(part in text for part in need):
                break
            time.sleep(0.25)
        return text
    finally:
        stop_chrome(proc)

def recv_exact(sock, n):
    buf = b""
    while len(buf) < n:
        chunk = sock.recv(n - len(buf))
        if not chunk:
            raise SystemExit("devtools socket closed")
        buf += chunk
    return buf

def ws_connect(host, port, path):
    sock = socket.create_connection((host, port))
    key = __import__("base64").b64encode(os.urandom(16)).decode()
    req = (
        f"GET {path} HTTP/1.1\r\n"
        f"Host: {host}:{port}\r\n"
        "Upgrade: websocket\r\n"
        "Connection: Upgrade\r\n"
        f"Sec-WebSocket-Key: {key}\r\n"
        "Sec-WebSocket-Version: 13\r\n\r\n"
    )
    sock.sendall(req.encode())
    buf = b""
    while b"\r\n\r\n" not in buf:
        buf += sock.recv(4096)
    return sock

def ws_send(sock, text):
    data = text.encode()
    mask = os.urandom(4)
    n = len(data)
    header = bytearray([0x81])
    if n < 126:
        header.append(0x80 | n)
    else:
        header.append(0x80 | 126)
        header += struct.pack("!H", n)
    header += mask
    payload = bytes(b ^ mask[i % 4] for i, b in enumerate(data))
    sock.sendall(header + payload)

def ws_recv(sock):
    while True:
        head = recv_exact(sock, 2)
        opcode = head[0] & 0x0F
        length = head[1] & 0x7F
        if length == 126:
            length = struct.unpack("!H", recv_exact(sock, 2))[0]
        elif length == 127:
            length = struct.unpack("!Q", recv_exact(sock, 8))[0]
        if head[1] & 0x80:
            mask = recv_exact(sock, 4)
            data = bytes(b ^ mask[i % 4] for i, b in enumerate(recv_exact(sock, length)))
        else:
            data = recv_exact(sock, length)
        if opcode == 9:
            mask = os.urandom(4)
            n = len(data)
            header = bytearray([0x8A, 0x80 | n])
            header += mask
            sock.sendall(header + bytes(b ^ mask[i % 4] for i, b in enumerate(data)))
            continue
        if opcode == 1:
            return data.decode()
        if opcode == 8:
            raise SystemExit("devtools closed the socket")

page = f"http://127.0.0.1:{http_port}/index.html"
need = (
    "ok persistent",
    "p99_ms",
    "holding Persistent",
    "\nbusy\n",
    "busy only",
    "released",
    "row 111 Persistent",
    "ok blob",
    "ok query",
    "p99_batch_avg_query_ms",
    "isolated false",
)
try:
    text = run_page(page, need, 240)
    print(text)
    restart_need = (
        "restart 111 Persistent 222 Persistent",
        "isolated false",
    )
    restart = run_page(page + "?restart=1", restart_need, 120)
    print(restart)
finally:
    shutil.rmtree(profile, ignore_errors=True)
    httpd.shutdown()

def failed(body, required):
    missing = [part for part in required if part not in body]
    return missing or body.startswith("fail") or "\nfail" in body, missing

bad, missing = failed(text, need)
if bad:
    detail = ", ".join(missing)
    fail_line = next((line for line in text.splitlines() if line.startswith("fail")), "")
    if fail_line:
        detail = detail + ", " + fail_line if detail else fail_line
    raise SystemExit("probe failed: " + detail)
found = re.search(r"p99_ms ([0-9]+(?:\.[0-9]+)?)", text)
if found is None or float(found.group(1)) > 12:
    shown = found.group(1) if found else "missing"
    raise SystemExit(f"probe failed: p99_ms {shown} over 12")
query = re.search(r"p99_batch_avg_query_ms ([0-9]+(?:\.[0-9]+)?)", text)
if query is None or float(query.group(1)) > 0.80:
    shown = query.group(1) if query else "missing"
    raise SystemExit(f"probe failed: p99_batch_avg_query_ms {shown} over 0.80")
bad, missing = failed(restart, restart_need)
if bad:
    raise SystemExit("restart failed: " + ", ".join(missing))
PY
