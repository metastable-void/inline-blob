#![cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod common;

use common::{files, run};
const PROFILE: &str = include_str!("common/release.toml");
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

const MARKER: &[u8] = b"inline-blob:embedded-unique-sequence";

fn package(root: &Path, name: &str, deps: &str, file: &str, code: &str) {
    let dir = root.join(name);
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("Cargo.toml"),
        format!(
            r#"[package]
name = "{name}"
version = "0.0.0"
edition = "2024"
[dependencies]
{deps}
"#
        ),
    )
    .unwrap();
    fs::write(dir.join("src").join(file), code).unwrap();
}

fn cargo(dir: &Path) -> Command {
    let mut cmd = Command::new("cargo");
    cmd.current_dir(dir)
        .env("CARGO_TARGET_DIR", dir.join("target"))
        .env("CARGO_NET_OFFLINE", "true");
    cmd
}

fn fails(cmd: &mut Command, message: &str) {
    let output = cmd.output().unwrap();
    let err = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success() && err.contains(message) && !err.contains("proc macro panicked"),
        "{err}"
    );
}

fn archives(dir: &Path) -> Vec<PathBuf> {
    files(dir, "libinline_blob_", ".a")
}

#[test]
fn consumer() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::write(
        root.join("Cargo.toml"),
        format!(
            r#"[workspace]
members = ["direct", "model", "peer", "via"]
resolver = "3"
{PROFILE}"#
        ),
    )
    .unwrap();
    let dep = format!(
        "renamed = {{ package = \"inline-blob\", path = {:?} }}",
        env!("CARGO_MANIFEST_DIR")
    );
    package(
        root,
        "direct",
        &dep,
        "main.rs",
        r#"
use renamed::blob;
mod nested;
blob!(pub static WEIGHTS, "../assets/weights.bin",);
blob!(pub(crate) static TOKENIZER, "../assets/tokenizer.json");
blob!(static PRIVATE, r"../assets/private.bin");
blob!(static ONE, "../assets/\u{3bb} space.bin");
blob!(static EMPTY, "empty");
blob!(static UNUSED, "unused");
#[cfg(any())] blob!(static DISABLED, "missing");
macro_rules! legacy_path { () => { "legacy" } }
blob!(static LEGACY, legacy_path!());
const FIRST: u8 = LEGACY[0];
const N: usize = WEIGHTS.len();
fn main() {
    let array: &'static [u8; N] = &WEIGHTS;
    assert_eq!(FIRST, 42);
    assert_eq!(EMPTY.as_slice(), &[]);
    assert_eq!(ONE[0], 255);
    assert_eq!(PRIVATE.as_slice(), &[0, 254, 0]);
    assert_eq!(nested::WEIGHTS[1..], [254, 0]);
    assert_eq!(TOKENIZER.as_slice(), b"{}");
    assert_eq!(N, 36);
    assert_eq!(array, &WEIGHTS);
    std::io::Write::write_all(&mut std::io::stdout(), WEIGHTS.as_slice()).unwrap();
}
"#,
    );
    let src = root.join("direct/src");
    fs::create_dir(src.join("nested")).unwrap();
    fs::write(
        src.join("nested/mod.rs"),
        r#"renamed::blob!(pub(in crate) static WEIGHTS, r"../../assets/private.bin");"#,
    )
    .unwrap();
    fs::write(src.join("empty"), []).unwrap();
    fs::write(src.join("unused"), "not-a-referenced-blob").unwrap();
    fs::write(src.join("legacy"), [42]).unwrap();
    let assets = root.join("direct/assets");
    fs::create_dir(&assets).unwrap();
    fs::write(assets.join("weights.bin"), MARKER).unwrap();
    fs::write(assets.join("tokenizer.json"), b"{}").unwrap();
    fs::write(assets.join("private.bin"), [0, 254, 0]).unwrap();
    fs::write(assets.join("λ space.bin"), [255]).unwrap();

    let bundle = root.join("bundle");
    let other = root.join("other");
    for dir in [&bundle, &other] {
        fs::create_dir(dir).unwrap();
        fs::write(dir.join("model.onnx"), "abc").unwrap();
        fs::write(dir.join("model.onnx_data"), "data").unwrap();
        fs::write(dir.join("tokenizer.json"), "[]").unwrap();
    }
    fs::write(other.join("model.onnx"), "xyz").unwrap();
    let library = r#"#![no_std]
mod inner {
    renamed::blob!(pub static BUNDLED_ONNX_BYTES, concat!(env!("EMBED_DEFAULT_BUNDLE_DIR"), "/model.onnx"));
}
pub use inner::BUNDLED_ONNX_BYTES;
renamed::blob!(pub static DATA, concat!(env!("EMBED_DEFAULT_BUNDLE_DIR"), concat!("/model", ".onnx_data")));
renamed::blob!(pub static TOKENIZER, concat!(env!("EMBED_DEFAULT_BUNDLE_DIR"), "/tokenizer.json"));
pub fn weights() -> &'static [u8] { BUNDLED_ONNX_BYTES.as_slice() }
"#;
    package(root, "model", &dep, "lib.rs", library);
    package(
        root,
        "peer",
        &dep,
        "lib.rs",
        &format!(
            r#"{library}
renamed::blob!(pub static EXTRA, {:?});
"#,
            src.join("unused")
        ),
    );
    let main = r#"fn main() {
    assert_eq!(model::DATA.as_slice(), b"data");
    assert_eq!(model::TOKENIZER.as_slice(), b"[]");
    assert_eq!(&model::BUNDLED_ONNX_BYTES, model::weights());
    std::io::Write::write_all(&mut std::io::stdout(), model::weights()).unwrap();
}"#;
    package(
        root,
        "via",
        "model = { path = \"../model\" }",
        "main.rs",
        main,
    );

    let target = root.join("target");
    let debug = target.join("debug");
    let log = run(cargo(root).args(["build", "-vv", "-p", "direct"]));
    let libs = archives(&debug);
    assert_eq!(libs.len(), 6);
    let native = libs[0].parent().unwrap().to_str().unwrap();
    assert!(
        log.lines().any(|line| line.contains("--crate-name direct")
            && line.contains(&format!("native={native}")))
    );
    let direct = debug.join("direct");
    let binary = fs::read(&direct).unwrap();
    assert_eq!(
        binary
            .windows(MARKER.len())
            .filter(|s| *s == MARKER)
            .count(),
        1
    );
    assert!(!binary.windows(21).any(|s| s == b"not-a-referenced-blob"));
    fs::remove_file(assets.join("weights.bin")).unwrap();
    assert_eq!(run(&mut Command::new(&direct)).as_bytes(), MARKER);
    fs::write(assets.join("weights.bin"), MARKER).unwrap();

    let build = |dir: &Path, action: &str| {
        let mut cmd = cargo(root);
        cmd.env("EMBED_DEFAULT_BUNDLE_DIR", dir)
            .args([action, "-p", "via"]);
        cmd
    };
    run(&mut build(&bundle, "check"));
    assert_eq!(archives(&debug).len(), 6);
    let verify = |dir: &Path, expected: &str| {
        let log = run(build(dir, "build").arg("-vv"));
        assert_eq!(run(&mut Command::new(debug.join("via"))), expected);
        log
    };
    verify(&bundle, "abc");
    assert!(verify(&bundle, "abc").contains("Fresh model"));
    let model = bundle.join("model.onnx");
    let update = |s: &str| {
        fs::write(bundle.join("next"), s).unwrap();
        fs::rename(bundle.join("next"), &model).unwrap();
        verify(&bundle, s);
    };
    update("def");
    update("longer");
    verify(&other, "xyz");
    fs::remove_file(other.join("model.onnx")).unwrap();
    fails(&mut build(&other, "build"), "model.onnx");
    fs::write(other.join("model.onnx"), "restored").unwrap();
    verify(&other, "restored");
    let cached = archives(&debug)
        .into_iter()
        .find(|p| fs::read(p).unwrap().ends_with(b"restored"))
        .unwrap();
    let good = fs::read(&cached).unwrap();
    fs::write(&cached, b"truncated").unwrap();
    fs::write(other.join("model.onnx"), "restored").unwrap();
    verify(&other, "restored");
    assert_eq!(fs::read(&cached).unwrap(), good);
    fs::remove_file(&cached).unwrap();
    fs::write(other.join("model.onnx"), "restored").unwrap();
    verify(&other, "restored");
    assert_eq!(fs::read(&cached).unwrap(), good);
    let dep_info = files(&debug, "model-", ".d")
        .into_iter()
        .map(|path| fs::read_to_string(path).unwrap())
        .collect::<String>();
    assert!(
        dep_info.contains("model.onnx") && dep_info.contains("env-dep:EMBED_DEFAULT_BUNDLE_DIR")
    );

    let src = root.join("model/src/lib.rs");
    fs::write(
        &src,
        format!("{library}\nconst FIRST: u8 = BUNDLED_ONNX_BYTES[0];"),
    )
    .unwrap();
    fails(&mut build(&bundle, "check"), "extern static");
    for (expr, message) in [
        (
            "env!(\"INLINE_BLOB_MISSING_VARIABLE\")",
            "INLINE_BLOB_MISSING_VARIABLE",
        ),
        ("\".\"", "regular file"),
        ("", "expected"),
    ] {
        fs::write(&src, format!("renamed::blob!(static BAD, {expr});")).unwrap();
        fails(&mut build(&bundle, "check"), message);
    }
    fs::write(&src, library).unwrap();

    inspect(root, &bundle, &direct);

    let moved = root.join("moved");
    fs::rename(&target, &moved).unwrap();
    fs::write(&model, "moved").unwrap();
    run(build(&bundle, "build").arg("--target-dir").arg(&moved));
    assert_eq!(run(&mut Command::new(moved.join("debug/via"))), "moved");
    assert!(!target.exists());
    fs::write(&model, "longer").unwrap();
    let triple =
        env::var("INLINE_BLOB_TARGET").unwrap_or_else(|_| "x86_64-unknown-linux-gnu".into());
    let release = root.join("separate").join(&triple).join("release");
    run(build(&bundle, "build").args([
        "--release",
        "--target",
        &triple,
        "-p",
        "peer",
        "-j",
        "2",
        "--target-dir",
        "separate",
    ]));
    assert_eq!(run(&mut Command::new(release.join("via"))), "longer");
    assert_eq!(archives(&release).len(), 4);
    for path in archives(&release) {
        fs::remove_file(path).unwrap();
    }
    fs::remove_dir_all(&bundle).unwrap();
    let stage = root.join("stage");
    fs::create_dir(&stage).unwrap();
    for path in files(&release, "lib", ".rlib").into_iter().chain(files(
        &root.join("separate"),
        "libinline_blob_macros-",
        ".so",
    )) {
        fs::copy(&path, stage.join(path.file_name().unwrap())).unwrap();
    }
    let lib = files(&stage, "libmodel-", ".rlib").pop().unwrap();
    let peer = files(&stage, "libpeer-", ".rlib").pop().unwrap();
    let combined = main.replace(
        "fn main() {",
        r#"fn main() {
        assert_eq!(peer::EXTRA.as_slice(), b"not-a-referenced-blob");
        assert_eq!(peer::weights(), model::weights());
    "#,
    );
    fs::write(stage.join("main.rs"), combined).unwrap();
    run(Command::new("rustc")
        .current_dir(&stage)
        .args([
            "--edition=2024",
            "main.rs",
            "--target",
            &triple,
            "-Clto=fat",
            "-Ccodegen-units=1",
            "-O",
            "-Ldependency=.",
            "--extern",
        ])
        .arg(format!("model={}", lib.display()))
        .arg("--extern")
        .arg(format!("peer={}", peer.display())));
    assert_eq!(run(&mut Command::new(stage.join("main"))), "longer");
}

fn inspect(root: &Path, bundle: &Path, direct: &Path) {
    let debug = root.join("target/debug");
    let lib = archives(&debug)
        .into_iter()
        .find(|path| fs::read(path).unwrap().ends_with(MARKER))
        .unwrap();
    let index = run(Command::new("nm").arg("-s").arg(&lib));
    assert!(
        index.contains("Archive index:")
            && index.contains("__inline_blob_")
            && index.contains(" in ")
    );
    let member = run(Command::new("ar").arg("t").arg(&lib));
    let obj = Command::new("ar")
        .arg("p")
        .arg(&lib)
        .arg(member.trim())
        .output()
        .unwrap();
    assert!(obj.status.success() && obj.stdout.ends_with(MARKER));
    let elf = run(Command::new("readelf").arg("-WSs").arg(&lib));
    assert!(
        elf.lines()
            .any(|l| l.contains(".lrodata.") && l.contains(" Al "))
    );
    assert!(elf.contains(".note.GNU-stack") && elf.contains("36 OBJECT  GLOBAL HIDDEN"));
    let program = run(Command::new("readelf").arg("-Wl").arg(direct));
    assert!(
        program
            .lines()
            .any(|l| l.contains("GNU_STACK") && l.contains(" RW "))
    );
    let section = run(Command::new("readelf").arg("-WS").arg(direct));
    let fields = section
        .lines()
        .find(|l| l.contains(".lrodata "))
        .unwrap()
        .split_whitespace()
        .collect::<Vec<_>>();
    let pos = fields.iter().position(|&s| s == ".lrodata").unwrap();
    let addr = u64::from_str_radix(fields[pos + 2], 16).unwrap();
    let hex = |s: &str| u64::from_str_radix(s.trim_start_matches("0x"), 16).unwrap();
    assert!(
        program
            .lines()
            .filter(|l| l.trim_start().starts_with("LOAD"))
            .any(|l| {
                let cols: Vec<_> = l.split_whitespace().collect();
                let start = hex(cols[2]);
                start <= addr && addr < start + hex(cols[5]) && cols[6] == "R" && cols.len() == 8
            }),
        "{program}\n{fields:?}"
    );
    assert!(!run(Command::new("nm").arg("-D").arg(direct)).contains("__inline_blob_"));

    fs::write(bundle.join("model.onnx"), MARKER.repeat(4096)).unwrap();
    run(cargo(root).env("EMBED_DEFAULT_BUNDLE_DIR", bundle).args([
        "rustc",
        "-p",
        "model",
        "--lib",
        "--",
        "--emit=llvm-ir,obj,link",
    ]));
    let ir = fs::read_to_string(files(&debug, "model", ".ll").pop().unwrap()).unwrap();
    assert!(
        ir.lines()
            .any(|l| l.contains("__inline_blob_") && l.contains("external"))
    );
    assert!(!ir.contains("embedded-unique-sequence"));
    assert!(
        files(&debug, "libmodel-", ".rmeta")
            .iter()
            .all(|f| f.metadata().unwrap().len() < 32768)
    );
    let obj = files(&debug, "model", ".o")
        .into_iter()
        .find(|p| !p.to_string_lossy().contains("/incremental/"))
        .unwrap();
    let relocs = run(Command::new("readelf").arg("-Wr").arg(obj));
    assert!(
        relocs
            .lines()
            .any(|l| l.contains("__inline_blob_") && l.contains("GOTPCREL"))
    );
    fs::write(bundle.join("model.onnx"), "longer").unwrap();
    run(cargo(root).args([
        "rustc",
        "-p",
        "direct",
        "--",
        "-Clink-arg=-fuse-ld=bfd",
        "-Clink-arg=-Wl,--section-start=.lrodata=0x90000000",
    ]));
    let symbols = run(Command::new("nm").arg(direct));
    assert!(
        symbols
            .lines()
            .any(|l| l.contains("__inline_blob_") && l.starts_with("0000000090"))
    );
    assert_eq!(run(&mut Command::new(direct)).as_bytes(), MARKER);
}

#[test]
#[ignore = "packages both crates and builds an offline consumer"]
fn packaged() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let target = root.join("target");
    run(Command::new("cargo")
        .args([
            "package",
            "--workspace",
            "--allow-dirty",
            "--offline",
            "--target-dir",
        ])
        .arg(&target));
    let packaged = target.join("package");
    for name in ["inline-blob", "inline-blob-macros"] {
        let dir = packaged.join(format!("{name}-{}", env!("CARGO_PKG_VERSION")));
        for license in ["LICENSE-APACHE", "LICENSE-MPL"] {
            assert_eq!(
                fs::read(dir.join(license)).unwrap(),
                fs::read(license).unwrap()
            );
        }
        for file in files(&dir, "", "") {
            let text = fs::read_to_string(&file).unwrap();
            assert!(!text.contains(env!("CARGO_MANIFEST_DIR")), "{file:?}");
            assert!(text.len() < 1 << 20);
        }
    }
    let version = env!("CARGO_PKG_VERSION");
    let deps = format!(
        r#"inline-blob = {{ path = "../target/package/inline-blob-{version}" }}
[patch.crates-io]
inline-blob-macros = {{ path = "../target/package/inline-blob-macros-{version}" }}
[workspace]"#
    );
    package(
        root,
        "app",
        &deps,
        "main.rs",
        r#"inline_blob::blob!(pub static DATA, "asset");
fn main() { assert_eq!(DATA.as_slice(), b"packaged"); }"#,
    );
    fs::write(root.join("app/src/asset"), b"packaged").unwrap();
    run(cargo(&root.join("app")).arg("run"));
}
