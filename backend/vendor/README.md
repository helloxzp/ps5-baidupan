# Vendored crates

`unrar-ng` 0.7.7 and `unrar-ng-sys` 0.7.7 from crates.io (MIT OR Apache-2.0; the
bundled UnRAR source in `unrar-ng-sys/vendor/unrar` is under its own license,
`license.txt` there), wired in through `[patch.crates-io]` in `../Cargo.toml`.

baidu-ps5 patch (search for "baidu-ps5 patch"): on PS5 (`target_vendor = "sie"`)
`wchar_t` is 2 bytes, as the SDK compiles C/C++, instead of the `libc` crate's
4-byte FreeBSD one. Without it every path reaches UnRAR cut to its first character.
Other targets are unchanged.
