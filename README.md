# inline-blob

`blob!` embeds a file in a Rust program as an immutable `[u8; N]`. Borrow the
array to read the bytes directly from the executable. There is no runtime file,
allocation, decompression, or initialization step.

On supported targets, the macro writes the bytes to a native object. LLVM sees
an external symbol and can run fat LTO without optimizing a model-sized Rust
initializer. In a [2,112 MiB Linux musl build](docs/testing.md#measurements),
peak rustc RSS fell from 41.97 GiB to 4.18 GiB. GNU ld still used 2.08 GiB.

## Usage

Version 0.2.0 is unreleased. To try this checkout, use a path dependency.
Once published, use the version dependency below.

```toml
[dependencies]
inline-blob = "0.2"
```

With `assets/` beside `src/`, put these calls in `src/lib.rs`.

```rust
use inline_blob::blob;

blob!(pub static WEIGHTS, "../assets/weights.bin");
blob!(pub(crate) static TOKENIZER, "../assets/tokenizer.json");
blob!(static PRIVATE, r"../assets/private.bin");

pub fn weights() -> &'static [u8] {
    WEIGHTS.as_slice()
}
```

Paths start in the directory of the calling source file, including nested
modules. Absolute paths, raw and escaped string literals, and trailing commas
work. You can also compose a path from strings with nested `concat!` and
`env!`. For example, set `EMBED_DEFAULT_BUNDLE_DIR` to an absolute directory
in the shell or an existing build script.

```rust
inline_blob::blob!(
    static BUNDLED_ONNX_BYTES,
    concat!(env!("EMBED_DEFAULT_BUNDLE_DIR"), "/model.onnx")
);
```

The macro works in libraries and binaries, including `#![no_std]` libraries.
Use stable Rust 1.89 or later, Cargo, and the usual linker for your target.
The host helper uses Rust libraries to write the object and archive. You do
not need an assembler, an archiver, a build script, extra flags, or a direct
dependency on the helper.

## Targets and size limits

The table lists successful builds and known limits. Leave room for code,
other assets, alignment, and relocations when choosing a payload size.

| Target | Backend and evidence | Size considerations |
| --- | --- | --- |
| `x86_64-unknown-linux-gnu` | ELF, ran 2,253 MiB with LLD | Large sections and GOT references support data beyond 2 GiB. |
| `x86_64-unknown-linux-musl` | ELF, ran 2,253 MiB with GNU ld | Same layout, including GNU hosts targeting musl. |
| x86-64 FreeBSD, NetBSD, and illumos | ELF, small LLD cross-links | Same section flags. System linker layouts and large images remain untested. |
| `aarch64-unknown-linux-musl` and `aarch64-unknown-none` | ELF, ran 4,092 MiB on both under QEMU | At 4,097 MiB LLD reported out-of-range page-relative references on both targets. |
| AArch64 Linux GNU, PowerPC64LE and RISC-V64GC Linux musl | ELF, small cross-links. Musl binaries ran under QEMU. | No x86 large-section flag. Addressing and placement depend on the target. Large files remain untested. |
| macOS x86-64 and Arm64 | Mach-O, small LLD cross-links | The writer rejects files of 4 GiB or more. Leave room for 32-bit file offsets and other sections. Relocations can fail earlier. |
| `x86_64-unknown-none` | ELF, ran a 64 KiB test under QEMU | The loader must map the large section and handle any relocations. |
| x86-64 Windows MSVC and UEFI | COFF, LLD cross-links. A 64 KiB UEFI test ran under OVMF. | Keep the entire image under 2 GiB. The writer rejects individual files at or above that size. See [Microsoft's PE32+ limit](https://learn.microsoft.com/en-us/windows/win32/debug/pe-format). |
| Other targets, including wasm32 | Rust initializer | Subject to compiler, array, and linker limits. A wasm32 array must be smaller than 2 GiB. |

The current ELF writer fits up to 9,999,999,303 payload bytes in a single
archive member. This is a format limit. The multi-gigabyte runtime tests cover
Linux x86-64, AArch64 Linux musl, and freestanding AArch64. See [verification](docs/testing.md) for the
exact triples and test conditions.

### Freestanding programs

The procedural macro runs on the build host. The target can use `#![no_std]`
and `#![no_main]` without a heap. The firmware or bootloader must make the
asset accessible for the program's lifetime. If your project already uses a
linker script, map `.lrodata.*` into readable storage. A position-independent
ELF can require a relative relocation for the GOT entry pointing to the array.
Copying the whole image into RAM also copies the blob. Check the image size,
memory map, and bootloader limits for your board.

## Differences from 0.1

- The public item is still a static array. Indexing, slicing, re-exporting it,
  and borrowing it as `&'static [u8; N]` work. Use `const N: usize = WEIGHTS.len();`
  for the length. Reading a byte such as `WEIGHTS[0]` in a constant fails for
  native data. Rust 1.89 also rejects storing `&WEIGHTS` in a named constant.
  A function returning the reference works on 1.89.
- A native archive is bundled into the declaring library's `.rlib`. The final
  linker can discard unused data. Reference the bytes at runtime if you need
  them in the executable. A length alone need not retain them.
- Other expressions accepted by `include_bytes!`, such as a custom path macro,
  use the Rust initializer. This preserves const reads and can cost much more
  memory. Native I/O errors fail the build.

## Rebuilds and disk use

Cargo tracks both the asset and any `env!` calls. Replace the file with a newer
timestamp and rebuild normally. Keep inputs stable during compilation. Cargo
can miss a change if a tool preserves the old timestamp.

The helper caches a complete archive per distinct content and target in
`OUT_DIR/inline-blob-native/` under Cargo's build directory. Identical inputs
can share an archive and address. Old versions stay on disk. Budget space for
the source, cache, any bundled libraries, and the final binary. Use
`cargo clean -p inline-blob` to clear the facade's output when no builds are
running. If a restored compiler cache skipped expansion and lost an archive,
disable that cache and rebuild the declaring package in a fresh target directory.

Rust still reads the asset to track dependencies, so compiler memory grows
with file size. The [testing guide](docs/testing.md) covers the implementation,
benchmarks, packaging order, and opt-in stress commands.

## License

[Apache-2.0](LICENSE-APACHE) OR [MPL-2.0](LICENSE-MPL).
