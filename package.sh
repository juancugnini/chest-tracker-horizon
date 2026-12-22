#!/bin/sh
# Packs Chest Tracker as a Sunset plugin: dist/chesttracker-<version>.hmod (source + manifest; the launcher
# compiles it into Sunset). Validates it first with the launcher's own native-lock.
set -e
root="$(cd "$(dirname "$0")" && pwd)"
launcher="${HORIZON_LAUNCHER:-$HOME/.local/share/sunset-launcher/cli/$(cat "$HOME/.local/share/sunset-launcher/cli/current")/horizon-launcher}"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/horizon-mod.toml" | head -1)
# Checks the manifest and package (keeps an existing Cargo.lock).
[ -f "$root/Cargo.lock" ] || "$launcher" native-lock "$root"
rm -rf /tmp/chesttracker-validate && mkdir -p /tmp/chesttracker-validate && cp -r "$root/horizon-mod.toml" "$root/Cargo.toml" "$root/src" "$root/assets" /tmp/chesttracker-validate/ && "$launcher" native-lock /tmp/chesttracker-validate >/dev/null
mkdir -p "$root/dist"
python3 -I - "$root" "$root/dist/chesttracker-$version.hmod" <<'PY'
import os, sys, zipfile
root, out = sys.argv[1], sys.argv[2]
files = ["horizon-mod.toml", "Cargo.toml", "Cargo.lock", "README.md", "LICENSE"]
for d in ("src", "assets"):
    for dp, _, fs in os.walk(os.path.join(root, d)):
        files += [os.path.relpath(os.path.join(dp, f), root) for f in fs]
with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as z:
    for f in sorted(files):
        info = zipfile.ZipInfo(f, (1980, 1, 1, 0, 0, 0))
        info.external_attr = 0o644 << 16
        info.compress_type = zipfile.ZIP_DEFLATED
        z.writestr(info, open(os.path.join(root, f), "rb").read())
print("Packed", out)
PY

# Installs it into Sunset right away (the launcher's `plugins add` rebuilds Sunset with it).
# SUNSET_LAUNCHER points at the launcher; NO_INSTALL=1 only packs.
sunset="${SUNSET_LAUNCHER:-$HOME/Downloads/sunset-launcher/sunset-launcher}"
if [ -z "$NO_INSTALL" ] && [ -x "$sunset" ]; then
    "$sunset" plugins add "$root/dist/chesttracker-$version.hmod" | grep -v '^Compiling: '
    "$sunset" plugins
elif [ -z "$NO_INSTALL" ]; then
    echo "Sunset launcher not found at $sunset: set SUNSET_LAUNCHER to install automatically."
fi
