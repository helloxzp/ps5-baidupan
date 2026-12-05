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

# The payload embeds frontend/dist, so it must be built first.
(cd "$here/../frontend" && npm ci --silent && npm run build --silent)

cd "$here/../backend"
# --wrap=connect: backend/src/ps5.rs sets a 2 MiB receive buffer on every socket.
touch src/ps5.rs # include_dir! does not track frontend/dist; force a re-embed
cargo "+$toolchain" build --release --no-default-features --features ps5 \
  --target "$here/ps5-rust/targets/x86_64-sie-ps5-std.json" \
  -Zbuild-std=std,panic_abort -Zjson-target-spec \
  --config "target.x86_64-sie-ps5-std.linker='$sdk/bin/prospero-clang'" \
  --config 'target.x86_64-sie-ps5-std.rustflags=["-Zunstable-options","--cfg","mio_unsupported_force_waker_pipe","-Clink-arg=-Wl,--wrap=connect"]'

mkdir -p "$here/out"
rm -rf "$here/out/baidu-ps5"
"$sdk/bin/prospero-strip" -o "$here/out/baidu-ps5.elf" target/x86_64-sie-ps5-std/release/baidu-netdisk-rust
ls -l "$here/out/baidu-ps5.elf"
