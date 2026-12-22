#!/bin/sh
# Packs Chest Tracker for the Horizon installed here: the same source, pinned to the build that
# the launcher has selected. INSTALL=1 also puts it in the instance and has the launcher build it
# (the first time native code must be allowed there: NATIVE_ARGS=--trust-native-code).
set -e
root="$(cd "$(dirname "$0")" && pwd)"
launcher="${HORIZON_LAUNCHER:-$HOME/Downloads/horizon-launcher}"
home="${HORIZON_HOME:-$HOME/.local/share/horizon}"
work="${WORK:-$HOME/.cache/chesttracker-build/horizon}/chesttracker"
rm -rf "$work" && mkdir -p "$work" "$root/dist/horizon"
cp -r "$root/horizon-mod.toml" "$root/Cargo.toml" "$root/Cargo.lock" "$root/README.md" "$root/LICENSE" "$root/src" "$root/assets" "$work/"
out=$(python3 -I - "$work" "$root/dist/horizon" <<'PY'
import json, os, re, sys, zipfile
work, dist = sys.argv[1:]
data = os.path.expanduser("~/.local/share/horizon-launcher")
tag = json.load(open(data + "/settings.json"))["selected"]
sdk = json.load(open(f"{data}/native/sdk/versions/{tag}.proof/sdk.json"))
path = work + "/horizon-mod.toml"
text = open(path).read()
for key, value in (("game", sdk["build"]["game"]), ("horizon", sdk["build"]["commit"]), ("mixins", sdk["mixins"]["rev"])):
    text, n = re.subn(rf'(?m)^{key} = ".*"$', f'{key} = "{value}"', text)
    assert n == 1, key
text = text.replace("# A native mod (Sunset plugin)", "# A native mod (Horizon)")
open(path, "w").write(text)
version = re.search(r'(?m)^version = "(.*)"', text)[1]
out = f"{dist}/chesttracker-{version}-{tag}.hmod"
files = sorted(os.path.relpath(os.path.join(d, f), work) for d, _, fs in os.walk(work) for f in fs)
with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as z:
    for f in files:
        info = zipfile.ZipInfo(f, (1980, 1, 1, 0, 0, 0))
        info.external_attr, info.compress_type = 0o644 << 16, zipfile.ZIP_DEFLATED
        z.writestr(info, open(os.path.join(work, f), "rb").read())
print(out)
PY
)
# The launcher's own check of the manifest and dependencies, on a copy.
rm -rf "$work.check" && cp -r "$work" "$work.check" && rm "$work.check/Cargo.lock" && "$launcher" native-lock "$work.check"
echo "Packed $out"
[ "$INSTALL" = 1 ] || exit 0
cp "$out" "$home/horizon-mods/chesttracker.hmod"
grep -q '^mod\.chesttracker:' "$home/horizon-mods.txt" || printf 'mod.chesttracker:true\n' >> "$home/horizon-mods.txt"
"$launcher" native-build $NATIVE_ARGS
