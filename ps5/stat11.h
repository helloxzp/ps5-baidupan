/* Force-included into every C/C++ file (CFLAGS/CXXFLAGS in build.sh).
 *
 * The SDK headers declare FreeBSD 11's struct stat (120 bytes, st_size at 0x48),
 * but ps5-std-rt's stat/lstat/fstat/fstatat fill FreeBSD 12's (224 bytes, st_size
 * at 0x70) for Rust's std. C code calling them would get a stack overrun and
 * wrong fields, so point it at the FreeBSD 11 system calls instead (ps5-std-rt
 * has __ps5_stat11/__ps5_lstat11, backend/src/ps5.rs the other two).
 * Object-like macros, so taking the address (SQLite's syscall table) works too;
 * `struct stat` becomes `struct __ps5_stat11` consistently in every file. */
#define stat    __ps5_stat11
#define lstat   __ps5_lstat11
#define fstat   __ps5_fstat11
#define fstatat __ps5_fstatat11
