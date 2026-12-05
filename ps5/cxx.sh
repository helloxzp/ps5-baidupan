#!/usr/bin/env bash
# The SDK's C++ compiler for crates that build C++ (unrar). The cc crate adds
# --target=x86_64-sie-freebsd from the target spec, and with it libc++'s headers
# cannot find the C library's (ldiv_t, mbstate_t); the SDK wrapper sets its own.
args=()
for a in "$@"; do [[ $a == --target=* ]] || args+=("$a"); done
exec "${PS5_PAYLOAD_SDK:-/opt/ps5-payload-sdk}/bin/prospero-clang++" "${args[@]}"
