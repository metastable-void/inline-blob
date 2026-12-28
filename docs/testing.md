# Verification and release guide

Run commands from the repository root. The downstream tests generate temporary
Cargo projects. Consumers only depend on the public crate. The Linux x86-64
suite needs Rust, a C linker driver, and GNU binutils (`ld.bfd`, `ar`, `nm`,
and `readelf`). The cross-link suite also uses rustup and Rust's bundled LLD.
The tests use Cargo offline inside the temporary projects, so build the
workspace first to populate Cargo's dependency cache.

```sh
cargo fmt --all -- --check
cargo check --workspace --all-targets
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo test --workspace --release
cargo +1.89.0 check --workspace
cargo doc --workspace --no-deps
cargo package --workspace --allow-dirty
git --no-pager diff --check
```

## Downstream builds

```sh
cargo test --test downstream consumer
rustup target add x86_64-unknown-linux-musl
INLINE_BLOB_TARGET=x86_64-unknown-linux-musl cargo test --test downstream consumer
rustup target add --toolchain 1.89.0 x86_64-unknown-linux-musl
INLINE_BLOB_TARGET=x86_64-unknown-linux-musl cargo +1.89.0 test --workspace
cargo test --test targets -- --ignored --nocapture
```

The first build uses a renamed dependency. The test checks the consumer's
`cargo build -vv` line for the exact `-L native` directory that contains the
new archives. It removes the input and runs the binary. The library test
checks dep-info and runs the binary after each asset or path change. A second
target directory builds two libraries concurrently. After deleting the
archives and sources, the test links their staged rlibs with `rustc -Clto=fat`.
The generated projects use [the release profile](../tests/common/release.toml)
with one codegen unit, optimization level 3, and incremental compilation off.

The small displacement test passes `-Clink-arg=-fuse-ld=bfd` and
`-Clink-arg=-Wl,--section-start=.lrodata=0x90000000` only for that link.
Rust emits GOT-relative references to the external array. A nearby GOT entry
can hold its full address. A direct PC-relative load would have a signed
32-bit range. The test checks the relocations, symbol address, ordinary
data, and runtime output. See [LLD's large section layout](https://lld.llvm.org/ELF/large_sections.html).

The optional cross-link test builds a small `no_std` rlib for each installed
target listed in [targets.rs](../tests/targets.rs). It gives LLD an exported
entry point and checks the resulting image for a single copy of a unique
marker. It uses ordinary release objects because handing a PowerPC64LE
bitcode archive directly to LLD produced an undefined `.TOC.` symbol. Cargo's
own fat-LTO build of a PowerPC64LE musl binary succeeded.

The small check passed for all 16 listed targets with Rust 1.101.0. Only
`wasm32-unknown-unknown` used the Rust initializer. Separate musl builds
ran under QEMU user mode for AArch64, PowerPC64LE, and RISC-V64GC with
`rust-lld` as the cross linker. RISC-V also needed
`-Ctarget-feature=+crt-static -Clink-self-contained=yes` to use the Rust
sysroot's CRT after the dynamic link failed to find libc and libgcc_s.
The SDK-free links do not test Apple ld, MSVC link.exe, or the BSD and illumos
loaders.

Two separate freestanding smoke tests ran in QEMU with OVMF. Both used
`#![no_std]`, `#![no_main]`, fat LTO, and a 65,536-byte fixture. The UEFI
application read it from `.rdata`. The `x86_64-unknown-none` test used Rust's
default position-independent ELF. A test loader mapped its three LOAD
segments, applied the single `R_X86_64_RELATIVE` entry for the GOT, and
entered `_start`. Both computed the expected checksum over all bytes and
signaled success through QEMU's debug exit device. These were manual boot
tests. The automated cross-target suite checks linking and payload presence.

## What the macro writes

1. The facade builds for the target. Its build script registers a native
   search path and generates a wrapper containing the directory and target.
   The wrapper passes the original tokens to a host proc macro through
   `$crate`, so dependency renaming works.
2. The helper resolves relative files with the source span's local path.
   SHA-256 covers the format revision, target, length, and contents. A
   second pass hashes the bytes written to a unique temporary archive.
   A digest or metadata mismatch aborts the build. A cache hit requires
   matching headers, size, payload digest, and padding. Atomic replacement
   keeps incomplete writes out of the final path. A killed process can leave
   a temporary file, which later builds ignore.
3. A normal indexed archive contains a single relocatable object. ELF uses
   a hidden global object symbol with byte alignment, a read-only
   `.lrodata.<digest>` section, and a non-executable GNU stack note.
   x86-64 adds `SHF_X86_64_LARGE`. An empty file has a zero-sized object.
   The ten-digit ar size field includes the 696-byte ELF prefix.
   Mach-O uses `__DATA_CONST,__const` and a BSD archive index. COFF uses
   `.rdata`. UEFI expects the `lib*.a` filename even though the member is COFF.
4. The macro declares a safe external array with that symbol and length.
   The compiler bundles the archive into an rlib. The final linker extracts
   referenced members. Content-identical blobs share a symbol, including
   across libraries. The library makes no promise about unused data.

The original macro emitted `#[used]` on both the bytes and a separate
one-byte `.lbss` item. Both survived an unused-data test on the reference
build. The anchor had no relocation to the bytes. Mixing that anchor with
native blobs on GNU ld placed `.lrodata` in a writable load segment.
Removing it restored a separate read-only segment. The new native path
allows section garbage collection, while the compatibility initializer
still uses `#[used]`.

### Dependency tracking and caches

`const _: () = assert!(include_bytes!("model").len() == N);` put about
1 MiB into Rust metadata for a 1 MiB model. Instead the macro puts
`let _: &[u8; N] = include_bytes!("model");` in an unused private function.
Rust type-checks the length and records the file and environment dependencies.
The test checks the LLVM IR for an external reference and the absence of
the fixture bytes. The file read still contributes to rustc RSS.
[Explicit proc-macro path tracking](https://doc.rust-lang.org/proc_macro/tracked/fn.path.html)
requires nightly.

To reproduce the relocation issue, build into one target directory, rename
it, replace the input with new bytes, and rebuild using the renamed directory.
Cargo can update `-L` while keeping the old literal inside the wrapper. Using
only that literal produced a missing-library error. The helper now follows
the relocated native directory on rustc's command line.

Metadata-only Cargo checks and recognized rust-analyzer processes skip archive
writes. They may still read and hash inputs. Tool wrappers that hide compiler
arguments may trigger extra writes. If a cache skips expansion entirely, the
macro cannot repair missing side effects until the next expansion. A bundled
rlib can link without those files. For a direct binary, rebuild in an empty
target directory with the compiler cache disabled. Do not modify assets or
the build directory concurrently with a build.

## Stress test

The opt-in Linux harness needs a checkout containing revision `b347379` for
the comparison. It reads that revision with `git show` into a temporary
directory. The native-only command also works without the history.
Allow eight times the fixture size plus 1 GiB of free temporary disk. The
baseline can use more than 40 GiB of RAM. Temporary files are removed on
normal exit and unwinding. A killed test process can leave its directory
behind.

```sh
INLINE_BLOB_MIB=1 cargo test --release --test stress -- --ignored --nocapture
INLINE_BLOB_MIB=256 cargo test --release --test stress -- --ignored --nocapture
INLINE_BLOB_MIB=2112 cargo test --release --test stress -- --ignored --nocapture
INLINE_BLOB_NATIVE_ONLY=1 INLINE_BLOB_MIB=2253 cargo test --release --test stress -- --ignored --nocapture
INLINE_BLOB_NATIVE_ONLY=1 INLINE_BLOB_MIB=2253 INLINE_BLOB_TARGET=x86_64-unknown-linux-gnu cargo test --release --test stress -- --ignored --nocapture
```

The generator tags each MiB of deterministic data with its block index.
The binary checks length, both ends, offsets around 2 GiB, and a second
small blob. It streams the model to the harness for a SHA-256 comparison
against the digest computed during generation. No second model is embedded.
Both sides of a comparison build the same dependency graph, including both
macro versions. Only the selected import changes. Cargo uses clean targets,
`-j1`, and the same fat-LTO profile.

### AArch64 stress commands

Install the two Rust targets and QEMU user-mode Arm emulator. Use the
host's normal C linker for the host-side helper. The musl cross-build
below uses Rust's bundled LLD. The bare-metal build uses its default
linker. The runner must be a trusted executable on PATH or an absolute path.

```sh
rustup target add aarch64-unknown-linux-musl aarch64-unknown-none
INLINE_BLOB_NATIVE_ONLY=1 INLINE_BLOB_MIB=2253 INLINE_BLOB_RUNNER=qemu-aarch64 \
  INLINE_BLOB_TARGET=aarch64-unknown-linux-musl CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld \
  cargo test --release --test stress -- --ignored --nocapture
INLINE_BLOB_NATIVE_ONLY=1 INLINE_BLOB_MIB=2253 INLINE_BLOB_RUNNER=qemu-aarch64 \
  INLINE_BLOB_TARGET=aarch64-unknown-none \
  cargo test --release --test stress -- --ignored --nocapture
```

The [freestanding verifier](../tests/common/aarch64.rs) uses Arm semihosting
to stream each MiB to the host. It checks each block index and last byte,
then the host checks length and SHA-256. QEMU user mode supplies an initial
stack. The target executable uses neither an OS ABI nor a Rust allocator.
The boundary runs used the same commands with `INLINE_BLOB_MIB=4092` or
`INLINE_BLOB_MIB=4097` and `CARGO_PROFILE_RELEASE_BUILD_OVERRIDE_OPT_LEVEL=2`
to speed up host-side hashing. The 4,097 MiB commands reproduce a link error.

## Measurements

Rust 1.101.0, GNU host, x86-64 musl target, GNU ld.bfd 2.46 behind cc.
All six executables passed the byte checks. Numbers are single observations.
The sampler follows Cargo's descendants in Linux procfs and sleeps 2 ms
between scans. Compiler and linker columns use the largest observed VmHWM for
the consumer's rustc processes and the final linker respectively. Tree RSS
sums simultaneous samples including dependencies and may count shared pages
more than once. Swap is the maximum sampled tree VmSwap. Short peaks can
escape sampling. Link time spans the first and last linker samples. Wall
time excludes generation and verification. Other builds ran during some
samples, so small timing differences are inconclusive.

| MiB | Version | rustc KiB | ld KiB | Tree KiB | Swap KiB | Link s | Build s |
| ---: | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 0.1 | 175772 | 15324 | 268332 | 0 | 0.089 | 16.33 |
| 1 | 0.2 | 170212 | 15524 | 263436 | 0 | 0.081 | 16.04 |
| 256 | 0.1 | 3728464 | 276540 | 3769424 | 0 | 1.65 | 39.46 |
| 256 | 0.2 | 588712 | 276652 | 612564 | 0 | 1.72 | 47.44 |
| 2112 | 0.1 | 44008600 | 2177068 | 44049896 | 676256 | 13.71 | 307.04 |
| 2112 | 0.2 | 4387468 | 2177176 | 4409660 | 0 | 15.07 | 274.41 |

Artifact sizes in bytes include both the model and the small blob.

| MiB | Version | Rust metadata | Library rlib | Native cache | Executable |
| ---: | --- | ---: | ---: | ---: | ---: |
| 1 | 0.1 | 2101559 | 3155370 | 0 | 1547816 |
| 1 | 0.2 | 4064 | 1058432 | 1050406 | 1543608 |
| 256 | 0.1 | 536875443 | 805316142 | 0 | 268934696 |
| 256 | 0.2 | 4068 | 268445320 | 268437286 | 268930488 |
| 2112 | 0.1 | 4429189576 | 6643787346 | 0 | 2215091752 |
| 2112 | 0.2 | 4070 | 2214602376 | 2214594342 | 2215087544 |

At 2,112 MiB, rustc peak RSS fell by 90%. Linker memory barely changed
and linking took about 1.4 seconds longer. The 256 MiB build took about
eight seconds longer overall. Hashing and writing the archive cost time and
disk space. Rust metadata stayed near 4 KiB. The bundled archive accounts
for the growth of the new rlib.

The native-only 2,253 MiB GNU build passed with Rust's LLD. Its rustc peak
was 4,677,904 KiB and the linker's was 4,645,852 KiB. The executable was
2,362,822,424 bytes.

After removing the last compatibility anchor, the 2,253 MiB musl rerun
also passed. `readelf -WS` showed no `.lbss`. The entire `.lrodata` section
occupied one read-only, non-executable LOAD segment of size `0x8cd00005`
(the model plus five bytes). GNU_STACK was RW. Peak rustc RSS was
4,677,776 KiB and GNU ld used 2,321,592 KiB. This build took 281.67 s,
including 14.36 s in the linker. Both 2,253 MiB runs returned the same
SHA-256 digest, `457872c917d4f23a0b7c9a34294cbebde8c9b52e48650eaf32368a136272f5b4`.

### AArch64 results

Rust 1.101.0 and rust-lld produced these native-only builds. RSS is in KiB,
artifact sizes in bytes. The near-boundary runs optimized the host build
dependencies as described above. Use these runs to judge capacity. The changes to host optimization affect timings.

| Target | MiB | rustc RSS | LLD RSS | Rust metadata | Executable |
| --- | ---: | ---: | ---: | ---: | ---: |
| Linux musl | 2253 | 4674568 | 4649948 | 4080 | 2362937968 |
| Freestanding | 2253 | 4672212 | 4638508 | 3270 | 2362445120 |
| Linux musl | 4092 | 8440088 | 8416560 | 4102 | 4291269232 |
| Freestanding | 4092 | 8438488 | 8405240 | 3270 | 4290776384 |

Both targets ran at both sizes in QEMU user mode. The 4,092 MiB binaries
returned all 4,290,772,992 bytes with SHA-256
`6695c0485351c0bedc7ca21caf1bd4d90ba43ee1515d98a4363732f0b89e044d`.
Each image mapped `.lrodata` in a read-only segment without execute permission.
The largest passing size is specific to these binaries and their linker layout.

The 2,253 MiB bare-metal image also ran on QEMU's Cortex-A72 `virt` board
with 4 GiB of emulated RAM. This manual test set the image base to
`0x40200000` for the board's memory map and supplied a startup stub to set
the stack and enable floating-point instructions. The verifier streamed
2,362,441,728 bytes through semihosting. Both `cmp` and SHA-256 matched.
The normal cross-build and user-mode checks require no board-specific
layout.

With a 4,097 MiB model, rustc finished both rlibs, but LLD reported
`R_AARCH64_ADR_PREL_PG_HI21` out of range and produced no executable.
On bare metal, `_start` addressed both the blob and ordinary constants
4,296,081,408 bytes behind the code. On musl, the startup object referenced
`_DYNAMIC` at a displacement of -4,298,244,096 bytes, and references to
ordinary read-only data also overflowed.

The range depends on placement. In a separate small displacement test,
LLD placed the code at `0x400000`, the GOT at `0x410000`, and the data at
`0x100400000`. The bare-metal code used a direct page-relative reference
and failed at +4 GiB. The musl code used the nearby GOT and linked.
That indirection alone cannot keep unrelated constants within reach when
the entire model sits between the constants and the code.

## Packaging

```sh
cargo package --workspace --allow-dirty --list
cargo package --workspace --allow-dirty
cargo test --test downstream packaged -- --ignored
```

The packaging test builds a consumer against the unpacked facade and patches
the unpublished helper to its packaged sources. It checks both licenses and
looks for checkout paths and large files. For a release, package and publish
`inline-blob-macros` first. Wait for the index to contain the exact version
before publishing `inline-blob`. Keep both versions in sync.
