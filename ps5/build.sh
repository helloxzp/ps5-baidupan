#!/usr/bin/env bash
# Builds everything the PS5 needs into ps5/out/:
#   baidu-ps5.elf   the payload, web UI included: send it to the ELF loader on port 9021
# Needs the PS5 Payload SDK in $PS5_PAYLOAD_SDK (default /opt/ps5-payload-sdk)
# and the pinned nightly below with rust-src.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
sdk="${PS5_PAYLOAD_SDK:-/opt/ps5-payload-sdk}"
# ps5-rust's target spec only parses on nightlies from around its last update.
toolchain="${PS5_TOOLCHAIN:-nightly-2026-10-18}"
export PS5_PAYLOAD_SDK="$sdk"
export CC_x86_64_sie_ps5_std="$sdk/bin/prospero-clang" AR_x86_64_sie_ps5_std="$sdk/bin/prospero-ar"
# C++ (unrar) goes through cxx.sh; every C/C++ file gets stat11.h (see both files).
export CXX_x86_64_sie_ps5_std="$here/cxx.sh"
export CFLAGS_x86_64_sie_ps5_std="-include $here/stat11.h"
export CXXFLAGS_x86_64_sie_ps5_std="-include $here/stat11.h"

# Payload version: the one source is frontend/package.json (the web UI shows it too).
# The backend gets it plus the git commit through env (option_env! in src/ps5.rs).
version="$(sed -n 's/^  "version": "\(.*\)",$/\1/p' "$here/../frontend/package.json")"
build="$(git -C "$here/.." rev-parse --short HEAD)$(git -C "$here/.." diff --quiet HEAD -- . 2>/dev/null || echo -dirty)"
export BAIDU_PS5_VERSION="$version" BAIDU_PS5_BUILD="$build"

# The payload embeds frontend/dist, so it must be built first.
(cd "$here/../frontend" && npm ci --silent && npm run build --silent)
# Embedded gzipped (served with Content-Encoding: gzip): 2.4 MB -> ~0.7 MB of payload RAM.
rm -rf "$here/../frontend/dist-gz"
cp -R "$here/../frontend/dist" "$here/../frontend/dist-gz"
gzip -9 -n -r "$here/../frontend/dist-gz"

cd "$here/../backend"
# --wrap=connect: backend/src/ps5.rs asks for a 4 MiB receive buffer on every socket.
# -lc++abi: the C++ runtime unrar needs (Rust links only libc++).
touch src/ps5.rs # include_dir! does not track frontend/dist; force a re-embed
# LTO + opt-level=s: the loader keeps the whole ELF in RAM, so a smaller binary is less
# memory (37.9 MB -> ~21 MB). Downloads are network-bound; crypto keeps its asm paths.
cargo "+$toolchain" build --release --no-default-features --features ps5 \
  --target "$here/ps5-rust/targets/x86_64-sie-ps5-std.json" \
  -Zbuild-std=std,panic_abort -Zjson-target-spec \
  --config 'profile.release.lto="fat"' --config 'profile.release.codegen-units=1' \
  --config 'profile.release.opt-level="s"' \
  --config "target.x86_64-sie-ps5-std.linker='$sdk/bin/prospero-clang'" \
  --config 'target.x86_64-sie-ps5-std.rustflags=["-Zunstable-options","--cfg","mio_unsupported_force_waker_pipe","-Clink-arg=-Wl,--wrap=connect","-Clink-arg=-lc++abi"]'

mkdir -p "$here/out"
rm -rf "$here/out/baidu-ps5"
"$sdk/bin/prospero-strip" -o "$here/out/baidu-ps5.elf" target/x86_64-sie-ps5-std/release/baidu-netdisk-rust
# Versioned copy for Payload Manager: it shows a locally imported payload by file name only
rm -f "$here"/out/baidu-ps5-v*.elf
cp "$here/out/baidu-ps5.elf" "$here/out/baidu-ps5-v$version.elf"
ls -l "$here/out/baidu-ps5.elf" "$here/out/baidu-ps5-v$version.elf"
