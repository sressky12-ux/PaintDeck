#!/usr/bin/env bash
# 唯讀比對實際服務的後端和網頁，無須讀取使用者設定、模型或圖庫。
set -euo pipefail
port="${1:-8190}"
[[ "$port" =~ ^[1-9][0-9]{0,4}$ ]] && ((port <= 65535)) || { echo "Usage: bash linux_check.sh [port]" >&2; exit 2; }
echo "Host CPU: $(uname -m)"
echo "Port: $port"
if command -v systemctl >/dev/null; then
  pid=$(systemctl --user show paintdeck-server.service -p MainPID --value 2>/dev/null || true)
  if [[ "$pid" =~ ^[1-9][0-9]*$ ]]; then
    echo "systemd paintdeck-server PID: $pid"
    readlink "/proc/$pid/exe" || true
  fi
fi
get() { curl -qfsS --noproxy '*' --max-time 5 -H 'Cache-Control: no-cache' "http://127.0.0.1:$port$1"; }
if ! status=$(get /api/app/update); then
  echo "Update API unavailable. Check port, setup wizard and server process." >&2
  exit 2
fi
version=$(sed -nE 's/.*"current_version"[[:space:]]*:[[:space:]]*"([0-9.]+)".*/\1/p' <<<"$status")
web=$(get /static/js/updates.js | sed -nE 's/.*(const UI_VERSION = |version !== )"([0-9.]+)".*/\2/p' | head -1)
echo "Backend: ${version:-unknown}"
echo "Web UI: ${web:-unknown}"
if [[ -z "$version" || -z "$web" ]]; then echo "Cannot determine versions." >&2; exit 2; fi
if [[ "$version" != "$web" ]]; then
  echo "Mismatch. Verify the running executable and UI directory. Restart the matching build." >&2
  exit 1
fi
echo "Versions match. No GPU or generation test performed."
