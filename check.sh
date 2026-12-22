#!/bin/sh
# Compiles and tests the plugin against the API of Sunset's exact game build (.horizon/fork-sdk),
# from a scratch copy: the launcher builds the real thing from its own copy.
set -e
root="$(cd "$(dirname "$0")" && pwd)"
work="${TMPDIR:-/tmp}/chesttracker-check"
mkdir -p "$work"
rm -rf "$work/src" "$work/assets"
cp -r "$root/src" "$root/assets" "$root/horizon-mod.toml" "$work/"
sed "s|path = \".horizon/sdk/api/crates/horizon-mod-api\"|path = \"$(readlink -f "$root/.horizon")/fork-sdk/source/crates/horizon-mod-api\"|" \
  "$root/Cargo.toml" > "$work/Cargo.toml"
printf '\n[workspace]\n' >> "$work/Cargo.toml"
cd "$work" && cargo test "$@"
