#!/usr/bin/env bash
# Sourced from the repository root after the native target has been selected.
# Always ask Cargo for the chosen edition. A previous manual build may have
# left a binary with different features under the same Cargo target name.
version=$(sed -n 's/^version = "\([0-9]*\.[0-9]*\.[0-9]*\)"$/\1/p' Cargo.toml)
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "Invalid package version" >&2; exit 1; }
out="$PWD/dist/$version"
profile=release
id=org.hunlongyu.leafreader
product="PDF Reader"
exe=pdf-reader
flags=(--release)
if [[ "${1:-}" == --pro ]]; then
    shift
    out="$out/pro"
    profile=release-pro
    id=org.hunlongyu.leafreader.pro
    product="PDF Reader Pro"
    exe=pdf-reader-pro
    flags=(--profile "$profile" --features pro)
fi
if (( $# )) && [[ "$target" != *-linux-gnu || $# != 1 || "$1" != --ui ]]; then
    echo "Usage: bash $0 [--pro] [--ui (Linux only)]" >&2
    exit 2
fi
prefix="${product// /-}-$version"
cargo build --locked --bin pdf-reader --target "$target" --target-dir target --no-default-features "${flags[@]}"
binary="target/$target/$profile/pdf-reader"
test -x "$binary"
mkdir -p "$out"
stage=$(mktemp -d "$out/stage.XXXXXXXX")
