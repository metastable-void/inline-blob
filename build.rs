use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    let target = env::var("TARGET").unwrap();
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let dir = out.join("inline-blob-native");
    fs::create_dir_all(&dir).unwrap();
    let dir = dir.to_str().expect("Cargo output path must be UTF-8");
    assert!(!dir.contains(['\n', '\r']));
    println!("cargo::rustc-link-search=native={dir}");
    fs::write(
        out.join("blob.rs"),
        format!(
            r#"
        /// Declares an immutable byte array with the length of the input file.
        ///
        /// Use `blob!(pub static NAME, "relative/path.bin");`. Visibility is optional.
        /// Relative paths start in the calling file's directory. See the crate
        /// documentation for environment variables and const evaluation.
        #[macro_export]
        macro_rules! blob {{
            ($($args:tt)*) => {{
                $crate::__blob!({dir:?}, {target:?}, $($args)*);
            }};
        }}
    "#
        ),
    )
    .unwrap();
}
