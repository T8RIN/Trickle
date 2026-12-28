#!/bin/sh
set -e

cd "$(dirname "$0")"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
output="$PWD/../libs"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

cargo metadata --format-version 1 --filter-platform aarch64-linux-android > "$work/metadata.json"

patch_crate() {
  dependency="$1"
  patch_file="$2"
  git_source="${3:-}"
  source_dir="$(
    python3 -c 'import json, pathlib, sys
packages = json.load(sys.stdin)["packages"]
print(pathlib.Path(next(p["manifest_path"] for p in packages if p["name"] == sys.argv[1])).parent)' "$dependency" < "$work/metadata.json"
  )"

  if [ -n "$git_source" ]; then
    repo="$(git -C "$source_dir" rev-parse --show-toplevel)"
    mkdir "$work/$dependency"
    git -C "$repo" archive HEAD | tar -xf - -C "$work/$dependency"
    patched_source="$work/$dependency/${source_dir#"$repo"/}"
    patch_key="patch.'$git_source'.$dependency.path"
  else
    patched_source="$work/$dependency"
    cp -R "$source_dir" "$patched_source"
    chmod -R u+w "$patched_source"
    patch_key="patch.crates-io.$dependency.path"
  fi

  patch -s -d "$patched_source" -p1 < "patches/$patch_file"
  echo "$patch_key='$patched_source'" >> "$work/Cargo.toml"
}

patch_crate jhm17 jhm17-0.1.1.patch
patch_crate quantette quantette-0.6.0.patch
patch_crate oxipng oxipng-10.1.1.patch
patch_crate garnetash garnetash-0.1.1.patch
patch_crate ntsc-rs ntsc-rs-add90f5.patch https://github.com/ntsc-rs/ntsc-rs

cat Cargo.toml >> "$work/Cargo.toml"
cp -R Cargo.lock src "$work/"
cd "$work"
rustup run nightly cargo update --offline \
  -p jhm17 -p quantette -p oxipng -p garnetash -p ntsc-rs

if [ "$1" = "test" ]; then
  rustup run nightly cargo test --locked --lib --release
  exit 0
fi

export RUSTFLAGS="-C link-arg=-Wl,-z,max-page-size=16384"
rustup run nightly cargo ndk \
  -t arm64-v8a \
  -t armeabi-v7a \
  -t x86_64-linux-android \
  -o "$output" \
  build -Z build-std=std,panic_abort --release --locked
