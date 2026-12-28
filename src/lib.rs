//! Embed a file as an immutable `[u8; N]` in an executable or a library.
//!
//! [`blob!`] resolves relative paths from the source file containing the call.
//! It accepts string literals, `env!`, and nested `concat!` expressions.
//!
//! ```
//! use inline_blob::blob;
//!
//! blob!(pub static LICENSE, concat!(env!("CARGO_MANIFEST_DIR"), "/LICENSE-MPL"));
//! const N: usize = LICENSE.len();
//! let bytes: &'static [u8; N] = &LICENSE;
//! assert!(bytes.starts_with(b"Mozilla Public License"));
//! ```
//!
//! On supported targets the linker supplies the bytes from a native object.
//! You can use the length in const expressions, but reading a byte requires
//! runtime code. Borrow large arrays to avoid copying them. Unreferenced
//! objects can be discarded at link time.
//!
//! Other targets and path macros use a Rust initializer with `include_bytes!`.
//! See the [README](https://github.com/metastable-void/inline-blob#targets-and-size-limits)
//! for the target list, file size limits, and build cache behavior.
#![no_std]

#[doc(hidden)]
pub use inline_blob_macros::blob as __blob;

include!(concat!(env!("OUT_DIR"), "/blob.rs"));
