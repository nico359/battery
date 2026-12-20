#!/bin/sh
set -eu

cargo_bin="$1"
source_root="$2"
build_root="$3"
buildtype="$4"
outdir="$5"

cargo_opt="--manifest-path $source_root/Cargo.toml --target-dir $build_root/src --bin battery"
if [ "$buildtype" = "release" ]; then
    cargo_opt="$cargo_opt --release"
    profile="release"
else
    profile="debug"
fi

CARGO_HOME="$build_root/cargo-home" "$cargo_bin" build $cargo_opt

cp "$build_root/src/$profile/battery" "$outdir/battery"

# The daemon only uses std and is run directly by the host systemd service, so
# link it statically to avoid depending on the Flatpak runtime's glibc version.
rustc_bin="$(dirname "$cargo_bin")/rustc"
if [ ! -x "$rustc_bin" ]; then
    rustc_bin="rustc"
fi
"$rustc_bin" --edition 2021 -O -C target-feature=+crt-static -C strip=symbols \
    "$source_root/src/bin/battery-controld.rs" -o "$outdir/battery-controld"
