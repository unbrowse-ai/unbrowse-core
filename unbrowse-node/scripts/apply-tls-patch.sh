#!/bin/sh
# Vendor btls-sys with the Chrome-extensions patch and enable it.
#
# The patch adds the two extensions Chrome sends that BoringSSL does not
# (0x12e0, 0xca34), whose bytes were captured from a live browser ClientHello
# (crates/learn/assets/chrome-clienthello/). A door that judges the handshake
# expects them; with them, Skyscraper-grade WAFs stop challenging the client.
#
# Idempotent: safe to re-run.
set -e
here=$(cd "$(dirname "$0")/.." && pwd)
src=$(ls -d ~/.cargo/registry/src/*/btls-sys-0.5.6 2>/dev/null | head -1)
[ -n "$src" ] || { echo "btls-sys source not in the cargo registry; build once first"; exit 1; }

rm -rf "$here/vendor/btls-sys"
mkdir -p "$here/vendor"
cp -R "$src" "$here/vendor/btls-sys"
chmod -R u+w "$here/vendor/btls-sys"
cp "$here/crates/learn/assets/chrome-clienthello/chrome-ext.patch" "$here/vendor/btls-sys/patches/"

# Register the patch right after the fork's own boringssl.patch.
python3 - "$here/vendor/btls-sys/build/main.rs" <<'PY'
import sys
p=sys.argv[1]
s=open(p).read()
old='    apply_patch(config, "boringssl.patch")?;'
new=('    apply_patch(config, "boringssl.patch")?;\n'
     '    println!("cargo:warning=applying chrome extensions patch to boringssl");\n'
     '    apply_patch(config, "chrome-ext.patch")?;')
if 'chrome-ext.patch' not in s:
    assert old in s
    open(p,'w').write(s.replace(old,new,1))
PY

# Point the workspace at the vendored fork.
python3 - "$here/Cargo.toml" <<'PY'
import sys
p=sys.argv[1]
s=open(p).read()
if '[patch.crates-io]' not in s:
    s += '\n[patch.crates-io]\nbtls-sys = { path = "vendor/btls-sys" }\n'
    open(p,'w').write(s)
PY
echo "vendored btls-sys with the chrome-extensions patch; rebuild to take effect"
