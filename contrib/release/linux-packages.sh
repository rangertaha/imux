#!/usr/bin/env bash
# Pack the imux built for TARGET (contrib/release/package.sh, which left it
# in target/TARGET/release) as a .deb and an .rpm, never built again.
#
#   contrib/release/linux-packages.sh TARGET
#
# Needs cargo-deb and cargo-generate-rpm. Writes dist/imux_VERSION_ARCH.deb
# and dist/imux-VERSION.ARCH.rpm, each with its .sha256 beside it.
set -euo pipefail

cd "$(dirname "$0")/../.."

target=${1:?the target, x86_64-unknown-linux-gnu or aarch64-unknown-linux-gnu}
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
case "$target" in
x86_64-*) deb_arch=amd64 rpm_arch=x86_64 ;;
aarch64-*) deb_arch=arm64 rpm_arch=aarch64 ;;
*) echo "no packages for $target" >&2; exit 1 ;;
esac
release="target/$target/release"
for program in imux nu_plugin_imux; do
    [ -x "$release/$program" ] || { echo "$release/$program: build it first (package.sh)" >&2; exit 1; }
done

# The unit as installed: imux where the package puts it.
sed 's|^ExecStart=%h/.local/bin/imux |ExecStart=/usr/bin/imux |' \
    contrib/systemd/imux@.service > "$release/imux@.service"
grep -q '^ExecStart=/usr/bin/imux ' "$release/imux@.service"

mkdir -p dist
deb="dist/imux_${version}_${deb_arch}.deb"
rpm="dist/imux-${version}.${rpm_arch}.rpm"
cargo deb -p imux --no-build --no-strip --target "$target" --deb-version "$version" -o "$deb"
cargo generate-rpm -p crates/imux --target "$target" -o "$rpm"

cd dist
for package in "${deb#dist/}" "${rpm#dist/}"; do
    if command -v sha256sum > /dev/null; then
        sha256sum "$package" > "$package.sha256"
    else
        shasum -a 256 "$package" > "$package.sha256"
    fi
    echo "dist/$package"
done
