//! Opt-in Linux measurements. The procfs sampler follows only this build's descendants.
#![cfg(target_os = "linux")]
mod common;

use common::{files, run};
const PROFILE: &str = include_str!("common/release.toml");
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{Read, Write},
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const MIB: u64 = 1 << 20;

#[derive(Default, Debug)]
struct Peaks {
    rustc: u64,
    linker: u64,
    tree: u64,
    swap: u64,
    linker_name: String,
    link_start: Option<Instant>,
    link_time: Duration,
}

fn sample(pid: u32, peaks: &mut Peaks, rss: &mut u64, swap: &mut u64, consumer: bool) {
    let dir = format!("/proc/{pid}");
    let Ok(status) = fs::read_to_string(format!("{dir}/status")) else {
        return;
    };
    let kb = |key| {
        status
            .lines()
            .find_map(|line| line.strip_prefix(key))
            .and_then(|s| s.split_whitespace().next()?.parse::<u64>().ok())
            .unwrap_or(0)
    };
    *rss += kb("VmRSS:");
    *swap += kb("VmSwap:");
    let name = status.split_whitespace().nth(1).unwrap_or("");
    let mut consumer = consumer;
    if name == "rustc" {
        let cmd = fs::read_to_string(format!("{dir}/cmdline")).unwrap_or_default();
        consumer = cmd.contains("--crate-name\0probe\0");
        if consumer {
            peaks.rustc = peaks.rustc.max(kb("VmHWM:"));
        }
    } else if consumer && matches!(name, "ld" | "ld.bfd" | "ld.lld" | "rust-lld" | "mold") {
        peaks.linker = peaks.linker.max(kb("VmHWM:"));
        peaks.link_time = peaks.link_start.get_or_insert_with(Instant::now).elapsed();
        if let Ok(path) = fs::read_link(format!("{dir}/exe")) {
            peaks.linker_name = path.file_name().unwrap().to_string_lossy().into_owned();
        }
    }
    // rustc can start the linker on a worker thread.
    if let Ok(tasks) = fs::read_dir(format!("{dir}/task")) {
        for task in tasks.flatten() {
            if let Ok(children) = fs::read_to_string(task.path().join("children")) {
                for child in children.split_whitespace() {
                    sample(child.parse().unwrap(), peaks, rss, swap, consumer);
                }
            }
        }
    }
}

fn baseline(dir: &Path) {
    fs::create_dir_all(dir.join("src")).unwrap();
    for path in [
        "Cargo.toml",
        "src/lib.rs",
        "README.md",
        "LICENSE-APACHE",
        "LICENSE-MPL",
    ] {
        let source =
            run(Command::new("git").args(["--no-pager", "show", &format!("b347379:{path}")]));
        fs::write(dir.join(path), source).unwrap();
    }
}

fn fixture(path: &Path, size: u64) -> String {
    let mut file = fs::File::create(path).unwrap();
    let mut hash = Sha256::new();
    let mut block = vec![0u8; MIB as usize];
    let mut seed = 17u64;
    for byte in &mut block {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        *byte = seed as u8;
    }
    for i in 0..size {
        block[..8].copy_from_slice(&i.to_le_bytes());
        block[MIB as usize - 1] = i as u8;
        file.write_all(&block).unwrap();
        hash.update(&block);
    }
    format!("{:x}", hash.finalize())
}

fn verify(bin: &Path, size: u64, expected: &str) {
    let mut cmd = match env::var_os("INLINE_BLOB_RUNNER") {
        Some(exe) => {
            let mut cmd = Command::new(exe);
            cmd.arg(bin);
            cmd
        }
        None => Command::new(bin),
    };
    let mut child = cmd
        .arg(size.to_string())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut out = child.stdout.take().unwrap();
    let mut buf = [0; 65536];
    let mut hash = Sha256::new();
    let mut count = 0;
    loop {
        let n = out.read(&mut buf).unwrap();
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
        count += n as u64;
    }
    assert!(child.wait().unwrap().success());
    assert_eq!(count, size * MIB);
    assert_eq!(format!("{:x}", hash.finalize()), expected);
}

#[test]
#[ignore = "generates large assets and samples Linux procfs"]
fn measure() {
    let size = env::var("INLINE_BLOB_MIB")
        .unwrap_or_else(|_| "2112".into())
        .parse::<u64>()
        .unwrap();
    let target =
        env::var("INLINE_BLOB_TARGET").unwrap_or_else(|_| "x86_64-unknown-linux-musl".into());
    assert!((1..=9000).contains(&size));
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let df = run(Command::new("df").arg("-Pk").arg(root));
    let free = df
        .lines()
        .last()
        .unwrap()
        .split_whitespace()
        .nth(3)
        .unwrap()
        .parse::<u64>()
        .unwrap();
    assert!(
        free > (size * 8 + 1024) * 1024,
        "insufficient free KiB: {free}"
    );
    let native_only = env::var_os("INLINE_BLOB_NATIVE_ONLY").is_some();
    if !native_only {
        baseline(&root.join("baseline"));
    }
    let old_dep = if native_only {
        ""
    } else {
        r#"old = { package = "inline-blob", path = "baseline" }"#
    };
    fs::create_dir(root.join("src")).unwrap();
    fs::write(
        root.join("Cargo.toml"),
        format!(
            r#"
[workspace]
[package]
name = "probe"
edition = "2024"
version = "0.0.0"

[dependencies]
{old_dep}
new = {{ package = "inline-blob", path = {:?} }}
{PROFILE}"#,
            env!("CARGO_MANIFEST_DIR")
        ),
    )
    .unwrap();
    fs::write(
        root.join("src/main.rs"),
        if target == "aarch64-unknown-none" {
            include_str!("common/aarch64.rs")
        } else {
            r#"
use std::io::Write;
fn main() {
    let mib = std::env::args().nth(1).unwrap().parse::<usize>().unwrap();
    let bytes = std::hint::black_box(probe::MODEL.as_slice());
    assert_eq!(bytes.len(), mib << 20);
    for i in [0, 2047, 2048, mib - 1] {
        if i < mib {
            assert_eq!(&bytes[i << 20..][..8], &i.to_le_bytes());
            assert_eq!(bytes[((i + 1) << 20) - 1], i as u8);
        }
    }
    assert_eq!(std::hint::black_box(probe::OTHER.as_slice()), b"small");
    let mut stdout = std::io::stdout().lock();
    for chunk in bytes.chunks(1 << 20) { stdout.write_all(chunk).unwrap(); }
}
"#
        },
    )
    .unwrap();
    fs::write(root.join("other"), b"small").unwrap();
    let expected = fixture(&root.join("model"), size);
    eprintln!(
        "{}target={target} MiB={size} sha256={expected}",
        run(Command::new("rustc").arg("-V"))
    );
    for version in ["old", "new"] {
        if native_only && version == "old" {
            continue;
        }
        fs::write(
            root.join("src/lib.rs"),
            format!(
                r#"
#![cfg_attr(target_os = "none", no_std)]
use {version}::blob;
blob!(pub static MODEL, "../model");
blob!(pub static OTHER, "../other");
"#
            ),
        )
        .unwrap();
        let build = tempfile::tempdir_in(root).unwrap();
        let mut cargo = Command::new("cargo")
            .current_dir(root)
            .args([
                "build",
                "--offline",
                "--release",
                "-j1",
                "--target",
                &target,
                "--target-dir",
            ])
            .arg(build.path())
            .spawn()
            .unwrap();
        let start = Instant::now();
        let mut peaks = Peaks::default();
        let status = loop {
            let (mut rss, mut swap) = (0, 0);
            sample(cargo.id(), &mut peaks, &mut rss, &mut swap, false);
            peaks.tree = peaks.tree.max(rss);
            peaks.swap = peaks.swap.max(swap);
            if let Some(status) = cargo.try_wait().unwrap() {
                break status;
            }
            thread::sleep(Duration::from_millis(2));
        };
        let dir = build.path().join(&target).join("release");
        let bytes = |prefix, suffix| {
            files(&dir, prefix, suffix)
                .iter()
                .map(|p| p.metadata().unwrap().len())
                .sum::<u64>()
        };
        let bin = dir.join("probe");
        peaks.link_start = None;
        eprintln!(
            "{version} {status} wall={:.2}s KiB={peaks:?} bytes: rmeta={} rlib={} native={} executable={}",
            start.elapsed().as_secs_f64(),
            bytes("libprobe-", ".rmeta"),
            bytes("libprobe-", ".rlib"),
            bytes("libinline_blob_", ".a"),
            bin.metadata().map_or(0, |m| m.len())
        );
        if version == "old" && !status.success() {
            continue;
        }
        assert!(status.success());
        if version == "new" {
            let sections = run(Command::new("readelf").arg("-WS").arg(&bin));
            assert!(!sections.contains(".lbss"));
            eprintln!(
                "{}",
                sections.lines().find(|l| l.contains(".lrodata ")).unwrap()
            );
            let segments = run(Command::new("readelf").arg("-Wl").arg(&bin));
            eprintln!("{segments}");
        }
        verify(&bin, size, &expected);
        eprintln!("{version} verified");
    }
}
