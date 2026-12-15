#!/usr/bin/env bash
# Build imux's programs for one target and pack them for a release.
#
#   contrib/release/package.sh [TARGET] [PROGRAM...]
#
# TARGET defaults to the host's triple; PROGRAM defaults to every program
# imux ships: imux, and nu_plugin_imux (Nushell's plugin, the package
# imux-nu). Writes dist/imux-VERSION-TARGET.tar.gz (.zip on Windows) and
# its .sha256 next to it. NO_BUILD=1 packs what target/TARGET/release
# already holds. Run from anywhere: it works from the repository's root.
set -euo pipefail

cd "$(dirname "$0")/../.."

host=$(rustc -vV | sed -n 's/^host: //p')
target=${1:-$host}
shift || true
programs=("$@")
# The Nushell plugin: its package (imux-nu) is not named as its program.
plugin=""
if [ ${#programs[@]} -eq 0 ]; then
    programs=(imux)
    plugin=nu_plugin_imux
fi

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
name="imux-$version-$target"

if [ -z "${NO_BUILD:-}" ]; then
    packages=()
    for program in "${programs[@]}"; do packages+=(-p "$program"); done
    [ -n "$plugin" ] && packages+=(-p imux-nu)
    # FEATURES: --no-default-features for a build without the mesh and
    # the store (the BSDs').
    # shellcheck disable=SC2086
    ${CARGO:-cargo} build --release --locked --target "$target" ${FEATURES:-} "${packages[@]}"
fi

exe=""
case "$target" in *windows*) exe=".exe" ;; esac

stage="dist/$name"
rm -rf "$stage"
mkdir -p "$stage"
for program in "${programs[@]}"; do
    cp "target/$target/release/$program$exe" "$stage/"
done
if [ -n "$plugin" ]; then
    cp "target/$target/release/$plugin$exe" "$stage/"
fi
cp README.md LICENSE "$stage/"
mkdir -p "$stage/contrib"
cp -R contrib/systemd contrib/nvim "$stage/contrib/"

cd dist
case "$target" in
*windows*)
    archive="$name.zip"
    rm -f "$archive"
    if command -v 7z > /dev/null; then
        7z a -tzip -bso0 "$archive" "$name"
    else
        zip -qr "$archive" "$name"
    fi
    ;;
*)
    archive="$name.tar.gz"
    tar -czf "$archive" "$name"
    ;;
esac
rm -rf "$name"

if command -v sha256sum > /dev/null; then
    sha256sum "$archive" > "$archive.sha256"
else
    shasum -a 256 "$archive" > "$archive.sha256"
fi
echo "dist/$archive"
