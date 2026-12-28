# Changelog

## 0.2.0 (unreleased)

- Embed files through native archives on selected ELF, Mach-O, and COFF targets.
  The public crate supports `no_std` and still exports `blob!`.
- Keep the array type and compile-time length. Native bytes cannot be read in a
  constant, and the linker can discard unreferenced data.
- Track the source file and environment in Cargo. Verify content before reusing
  or installing a cached archive.
- Remove the one-byte `.lbss` anchor. Keep the Rust initializer for unsupported
  targets and other `include_bytes!` expressions.

## 0.1.0

- Embed a Rust static in an x86-64 ELF large data section.
