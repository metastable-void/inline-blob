//! Cross-link without SDKs. A successful link does not exercise the target loader.
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod common;

use common::{files, run};
use std::{fs, path::Path, process::Command};

#[test]
#[ignore = "requires rustup cross targets and the bundled rust-lld"]
fn installed_targets() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::create_dir(dir.join("src")).unwrap();
    fs::write(
        dir.join("Cargo.toml"),
        format!(
            r#"[workspace]
[package]
name = "portable"
version = "0.0.0"
edition = "2024"
[dependencies]
inline-blob = {{ path = {:?} }}
"#,
            env!("CARGO_MANIFEST_DIR")
        ),
    )
    .unwrap();
    fs::write(
        dir.join("src/lib.rs"),
        r#"#![no_std]
inline_blob::blob!(pub static DATA, "item");
#[unsafe(no_mangle)]
pub extern "C" fn probe() -> *const u8 { DATA.as_ptr() }
"#,
    )
    .unwrap();
    let marker = b"inline-blob-cross-check";
    fs::write(dir.join("src/item"), marker).unwrap();
    let sysroot = run(Command::new("rustc").args(["--print", "sysroot"]));
    let host = run(Command::new("rustc").arg("-vV"));
    let host = host.lines().find_map(|l| l.strip_prefix("host: ")).unwrap();
    let lld = Path::new(sysroot.trim())
        .join("lib/rustlib")
        .join(host)
        .join("bin/rust-lld");
    let installed = run(Command::new("rustup").args(["target", "list", "--installed"]));
    for triple in installed.lines() {
        let mut link = Command::new(&lld);
        match triple {
            "x86_64-apple-darwin" | "aarch64-apple-darwin" => {
                let arch = if triple.starts_with("aarch64") {
                    "arm64"
                } else {
                    "x86_64"
                };
                link.args([
                    "-flavor",
                    "darwin",
                    "-arch",
                    arch,
                    "-platform_version",
                    "macos",
                    "11.0",
                    "11.0",
                    "-e",
                    "_probe",
                    "-o",
                    "probe",
                ]);
            }
            "x86_64-pc-windows-msvc" | "x86_64-unknown-uefi" => {
                let subsystem = if triple.ends_with("uefi") {
                    "/subsystem:efi_application"
                } else {
                    "/subsystem:console"
                };
                link.args([
                    "-flavor",
                    "link",
                    "/machine:x64",
                    "/nodefaultlib",
                    "/entry:probe",
                    subsystem,
                    "/out:probe",
                ]);
            }
            "wasm32-unknown-unknown" => {
                link.args([
                    "-flavor",
                    "wasm",
                    "--no-entry",
                    "--export=probe",
                    "-o",
                    "probe",
                ]);
            }
            "x86_64-unknown-linux-gnu"
            | "x86_64-unknown-linux-musl"
            | "x86_64-unknown-illumos"
            | "x86_64-unknown-none"
            | "x86_64-unknown-freebsd"
            | "x86_64-unknown-netbsd"
            | "aarch64-unknown-none"
            | "aarch64-unknown-linux-musl"
            | "aarch64-unknown-linux-gnu"
            | "powerpc64le-unknown-linux-musl"
            | "riscv64gc-unknown-linux-musl" => {
                link.args(["-flavor", "gnu", "-e", "probe", "-o", "probe"]);
            }
            _ => continue,
        }
        eprintln!("{triple}");
        run(Command::new("cargo").current_dir(dir).args([
            "build",
            "--release",
            "--lib",
            "--offline",
            "--target-dir",
            "target",
            "--target",
            triple,
        ]));
        let release = dir.join("target").join(triple).join("release");
        let count = files(&release, "libinline_blob_", ".a").len()
            + files(&release, "inline_blob_", ".lib").len();
        assert_eq!(count, usize::from(!triple.starts_with("wasm")));
        run(link.current_dir(&release).arg("libportable.rlib"));
        let bin = fs::read(release.join("probe")).unwrap();
        assert_eq!(
            bin.windows(marker.len()).filter(|s| *s == marker).count(),
            1
        );
        if matches!(
            triple,
            "x86_64-unknown-none" | "x86_64-unknown-uefi" | "aarch64-unknown-none"
        ) {
            fs::write(
                dir.join("src/main.rs"),
                r#"#![no_std]
#![no_main]
#[panic_handler] fn panic(_: &core::panic::PanicInfo) -> ! { loop { core::hint::spin_loop() } }
#[cfg(target_os = "none")]
#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! { check() }
#[cfg(target_os = "uefi")]
#[unsafe(no_mangle)]
pub extern "efiapi" fn efi_main(_: usize, _: usize) -> ! { check() }
fn check() -> ! {
    core::hint::black_box(portable::DATA.as_slice());
    loop { core::hint::spin_loop() }
}
"#,
            )
            .unwrap();
            run(Command::new("cargo").current_dir(dir).args([
                "build",
                "--release",
                "--offline",
                "--target-dir",
                "target",
                "--target",
                triple,
                "--config",
                "profile.release.lto=true",
                "--config",
                "profile.release.codegen-units=1",
            ]));
            let name = if triple.ends_with("uefi") {
                "portable.efi"
            } else {
                "portable"
            };
            let binary = fs::read(release.join(name)).unwrap();
            assert!(binary.windows(marker.len()).any(|s| s == marker));
        }
    }
}
