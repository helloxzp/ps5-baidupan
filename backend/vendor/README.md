# Vendored crates

`unrar-ng` 0.7.7 and `unrar-ng-sys` 0.7.7 from crates.io (MIT OR Apache-2.0; the
bundled UnRAR source in `unrar-ng-sys/vendor/unrar` is under its own license,
`license.txt` there), wired in through `[patch.crates-io]` in `../Cargo.toml`.

baidu-ps5 patch (search for "baidu-ps5 patch"): on PS5 (`target_vendor = "sie"`)
`wchar_t` is 2 bytes, as the SDK compiles C/C++, instead of the `libc` crate's
4-byte FreeBSD one. Without it every path reaches UnRAR cut to its first character.
Other targets are unchanged.

baidu-ps5 changes to the bundled UnRAR (search for "baidu-ps5"):
- `rdwrfn.cpp`: `UnpRead` asks the callback (message 0x5053) whether to stop, so a running
  extraction can be cancelled through the normal read-error path.
- `unpack.cpp` (`FarCopy`): non-solid archives with a dictionary over 1 GB unpack with a 1 GB
  window; matches reaching further back are read from the output file the caller is writing
  (`bdps5_set_far_fd`), with unfiltered copies of filtered blocks kept in a scratch file. The PS5
  keeps only ~1.5 GB of a payload resident, so a 4 GB window was paged out (~30 MB/s past 4 GB).
- `errhnd.*`, `dll.cpp`: fatal errors return through setjmp/longjmp instead of a C++ throw (on the
  PS5 a throw never reaches its catch and the process hangs); allocation failures no longer throw.
