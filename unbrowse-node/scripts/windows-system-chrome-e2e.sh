#!/usr/bin/env bash
# UNB-277, bug 2, on a real Windows machine: the node's engine drives Google's own Chrome, installed the way an owner
# installs it (the stable MSI, not Chrome for Testing), with no debugger timeout, headless and with a window; a walk
# that is stopped, the engine's or the browser program's, leaves no Chrome running; and nothing this job started is
# running when it ends. Windows 11, 22 Nov 2026 (staging c772f210): the system Chrome 157.0.8103.79 timed out three
# times on the engine's debugger, and the fallback's Chrome ran on after the job was stopped.
#
#   scripts/windows-system-chrome-e2e.sh        (from unbrowse-node, after the node and the browser program are built)
set -euo pipefail
tmp="${RUNNER_TEMP:-$TEMP}/system-chrome-$$"
mkdir -p "$tmp"

# Chrome as an owner gets it: Google's current stable build, over whatever the image carries (151 on 24 Nov 2026).
curl -fsSL --retry 3 -o "$tmp/chrome.msi" https://dl.google.com/dl/chrome/install/googlechromestandaloneenterprise64.msi
powershell -NoProfile -Command "\$p = Start-Process msiexec -ArgumentList '/i','$(cygpath -w "$tmp/chrome.msi")','/qn','/norestart' -Wait -PassThru; exit \$p.ExitCode"
chrome=""
for c in "/c/Program Files/Google/Chrome/Application/chrome.exe" "/c/Program Files (x86)/Google/Chrome/Application/chrome.exe"; do
  [ -f "$c" ] && chrome="$c" && break
done
[ -n "$chrome" ] || { echo "::error::no chrome.exe after the stable MSI"; exit 1; }
# The version is read from the file: `chrome.exe --version` prints nothing on Windows and starts a Chrome that stays.
version=$(powershell -NoProfile -Command "(Get-Item '$(cygpath -w "$chrome")').VersionInfo.ProductVersion" | tr -d '\r')
echo "Google Chrome stable $version at $chrome"
[ "${version%%.*}" -ge 157 ] || { echo "::error::Chrome $version is older than the 157 the bug was seen on"; exit 1; }
export SYSTEM_CHROME
SYSTEM_CHROME=$(cygpath -w "$chrome")

chromes() {
  timeout 60 powershell -NoProfile -Command "Get-CimInstance Win32_Process -Filter \"Name='chrome.exe'\" | ForEach-Object { \"\$(\$_.ProcessId) \$(\$_.CommandLine)\" }" | tr -d '\r'
}
kill_tree() {
  taskkill //F //T //PID "$1" > /dev/null 2>&1 || true
}

# Chrome 136 and later ignore the debugging switches on the default user-data-dir. The engine always names a folder of
# its own (`--user-data-dir`, chrome.rs `build_chrome_args`); this says what this Chrome does with and without one.
default_dir="$LOCALAPPDATA\\Google\\Chrome\\User Data"
for dir in default own; do
  args="'--remote-debugging-port=0','--enable-logging=stderr','--no-first-run','--no-default-browser-check','about:blank'"
  ports="$(cygpath -u "$default_dir")/DevToolsActivePort"
  if [ "$dir" = own ]; then
    mkdir -p "$tmp/own-profile"
    args="'--user-data-dir=$(cygpath -w "$tmp/own-profile")',$args"
    ports="$tmp/own-profile/DevToolsActivePort"
  fi
  rm -f "$ports"
  # Chrome inherits what its starter holds: through a pipe ($(...)), bash would wait for Chrome to exit. Files only.
  timeout 60 powershell -NoProfile -Command "(Start-Process '$SYSTEM_CHROME' -ArgumentList $args -RedirectStandardError '$(cygpath -w "$tmp/$dir.err")' -PassThru).Id" > "$tmp/$dir.pid" 2>&1 < /dev/null || true
  pid=$(tr -d '\r' < "$tmp/$dir.pid")
  for _ in $(seq 1 40); do [ -s "$ports" ] && break; sleep 0.25; done
  if [ -s "$ports" ]; then named="named its port ($(head -1 "$ports"))"; else named="named no port in 10 s"; fi
  said=$(grep -i -m1 "devtools\|remote debugging" "$tmp/$dir.err" || true)
  echo "CHROME_136_RULE $dir data dir: Chrome $named; it said: ${said:-nothing about debugging}"
  kill_tree "$pid"
  sleep 1
done
[ -s "$tmp/own-profile/DevToolsActivePort" ] || { echo "::error::Chrome gave no debugger even on a folder of its own"; exit 1; }

sleep 2
before=$(chromes | cut -d' ' -f1 | sort)
echo "chrome.exe running before the tests: ${before:-none}"

status=0
(cd crates/browser && timeout 600 cargo test --locked --test system_chrome_debugger -- --ignored --nocapture --test-threads=1) || status=1
(cd crates/browser && timeout 600 cargo test --locked --test mint_stopped -- --ignored --nocapture) || status=1
(cd crates/browser && timeout 600 cargo test --locked --lib -- --ignored --nocapture a_real_chrome_on_a_port) || status=1
(cd crates/learn && timeout 600 cargo test --locked --test fallback_walk_stopped -- --ignored --nocapture) || status=1

sleep 2
left=$(chromes | while read -r pid rest; do printf '%s\n' "$before" | grep -qx "$pid" || echo "$pid $rest"; done)
if [ -n "$left" ]; then
  echo "::error::Chrome the tests started is still running:"
  echo "$left"
  status=1
else
  echo "NO_CHROME_LEFT: every Chrome the tests started has gone"
fi
exit $status
