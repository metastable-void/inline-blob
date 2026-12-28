use object::{
    Endianness, elf,
    write::elf::{FileHeader, SectionHeader, Sym, Writer},
};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::Path,
};
use tempfile::NamedTempFile;

mod other;

#[derive(Clone, Copy)]
pub enum Format {
    Elf(u16, u32),
    Mach(u32, u32),
    Coff,
}

impl Format {
    pub fn for_target(target: &str) -> Option<Self> {
        use object::macho::*;
        Some(match target {
            "x86_64-unknown-linux-gnu"
            | "x86_64-unknown-linux-musl"
            | "x86_64-unknown-freebsd"
            | "x86_64-unknown-netbsd"
            | "x86_64-unknown-illumos"
            | "x86_64-unknown-none" => Self::Elf(elf::EM_X86_64, 0),
            "aarch64-unknown-linux-gnu" | "aarch64-unknown-linux-musl" | "aarch64-unknown-none" => {
                Self::Elf(elf::EM_AARCH64, 0)
            }
            "powerpc64le-unknown-linux-musl" => Self::Elf(elf::EM_PPC64, 2),
            "riscv64gc-unknown-linux-musl" => Self::Elf(
                elf::EM_RISCV,
                elf::EF_RISCV_RVC | elf::EF_RISCV_FLOAT_ABI_DOUBLE,
            ),
            "x86_64-apple-darwin" => Self::Mach(CPU_TYPE_X86_64, CPU_SUBTYPE_X86_64_ALL),
            "aarch64-apple-darwin" => Self::Mach(CPU_TYPE_ARM64, CPU_SUBTYPE_ARM64_ALL),
            "x86_64-pc-windows-msvc" | "x86_64-unknown-uefi" => Self::Coff,
            _ => return None,
        })
    }
}

const SHF_X86_64_LARGE: u64 = 0x1000_0000;

// Put all ELF tables before the data so the writer only reserves the small prefix.
fn elf_header(id: &str, symbol: &str, len: u64, machine: u16, flags: u32) -> io::Result<Vec<u8>> {
    let section = format!(".lrodata.{id}");
    let mut header = Vec::new();
    let mut w = Writer::new(Endianness::Little, true, &mut header);
    w.reserve_file_header();
    let data = w.reserve_section_index();
    let name = w.add_section_name(section.as_bytes());
    w.reserve_section_index();
    let stack = w.add_section_name(b".note.GNU-stack");
    w.reserve_symtab_section_index();
    w.reserve_strtab_section_index();
    w.reserve_shstrtab_section_index();
    w.reserve_symbol_index(Some(data));
    let symbol = w.add_string(symbol.as_bytes());
    w.reserve_symtab();
    w.reserve_strtab();
    w.reserve_shstrtab();
    w.reserve_section_headers();
    let offset = w.reserved_len() as u64;

    w.write_file_header(&FileHeader {
        os_abi: elf::ELFOSABI_NONE,
        abi_version: 0,
        e_type: elf::ET_REL,
        e_machine: machine,
        e_entry: 0,
        e_flags: flags,
    })
    .map_err(|err| io::Error::other(err.to_string()))?;
    w.write_null_symbol();
    w.write_symbol(&Sym {
        name: Some(symbol),
        section: Some(data),
        st_info: (elf::STB_GLOBAL << 4) | elf::STT_OBJECT,
        st_other: elf::STV_HIDDEN,
        st_shndx: 0,
        st_value: 0,
        st_size: len,
    });
    w.write_strtab();
    w.write_shstrtab();
    w.write_null_section_header();
    let note = SectionHeader {
        name: Some(stack),
        sh_type: elf::SHT_PROGBITS,
        sh_flags: 0,
        sh_addr: 0,
        sh_offset: offset,
        sh_size: 0,
        sh_link: 0,
        sh_info: 0,
        sh_addralign: 1,
        sh_entsize: 0,
    };
    w.write_section_header(&SectionHeader {
        name: Some(name),
        sh_flags: u64::from(elf::SHF_ALLOC)
            | if machine == elf::EM_X86_64 {
                SHF_X86_64_LARGE
            } else {
                0
            },
        sh_size: len,
        ..note
    });
    w.write_section_header(&note);
    w.write_symtab_section_header(1);
    w.write_strtab_section_header();
    w.write_shstrtab_section_header();
    debug_assert_eq!(w.len(), w.reserved_len());
    Ok(header)
}

fn member(name: &str, size: u64) -> io::Result<String> {
    let header = format!("{name:<16}{:<12}{:<6}{:<6}{:<8}{size:<10}`\n", 0, 0, 0, 644);
    if header.len() != 60 {
        return Err(io::Error::other(
            "file too large for the ar member size field",
        ));
    }
    Ok(header)
}

fn prefix(id: &str, len: u64, format: Format) -> io::Result<Vec<u8>> {
    let symbol = format!("__inline_blob_{id}");
    let object = match format {
        Format::Elf(machine, flags) => elf_header(id, &symbol, len, machine, flags)?,
        Format::Coff => other::coff(&symbol, len)?,
        Format::Mach(cpu, subtype) => other::macho(&format!("_{symbol}"), len, cpu, subtype),
    };
    let size = len
        .checked_add(object.len() as u64)
        .ok_or_else(|| io::Error::other("object too large"))?;
    let mut bytes = b"!<arch>\n".to_vec();
    if matches!(format, Format::Mach(..)) {
        let name = format!("_{symbol}\0");
        let index_len = (16 + name.len()).next_multiple_of(8);
        bytes.extend(member("__.SYMDEF", index_len as u64)?.bytes());
        let offset = u32::try_from(bytes.len() + index_len).unwrap();
        // One BSD ranlib entry, followed by the string table.
        for word in [8u32, 0, offset, name.len() as u32] {
            bytes.extend(word.to_le_bytes());
        }
        bytes.extend(name.bytes());
        bytes.resize(offset as usize, 0);
    } else {
        // The SysV index has one big-endian member offset and a NUL-terminated name.
        let index_len = (8 + symbol.len() + 1).next_multiple_of(2);
        bytes.extend(member("/", index_len as u64)?.bytes());
        let offset = u32::try_from(bytes.len() + index_len).unwrap();
        bytes.extend(1u32.to_be_bytes());
        bytes.extend(offset.to_be_bytes());
        bytes.extend(symbol.bytes());
        bytes.resize(offset as usize, 0);
    }
    bytes.extend(member(&format!("{}.o/", &id[..13]), size)?.bytes());
    bytes.extend(object);
    Ok(bytes)
}

fn stream(
    mut source: impl Read,
    mut dest: impl Write,
    target: &str,
    len: u64,
) -> io::Result<String> {
    let mut hash = Sha256::new();
    hash.update(b"inline-blob/elf64-large-v1\0");
    hash.update(target);
    hash.update(len.to_le_bytes());
    let mut buf = [0; 64 * 1024];
    let mut remaining = len;
    while remaining != 0 {
        let n = remaining.min(buf.len() as u64) as usize;
        source.read_exact(&mut buf[..n])?;
        dest.write_all(&buf[..n])?;
        hash.update(&buf[..n]);
        remaining -= n as u64;
    }
    Ok(format!("{:x}", hash.finalize()))
}

fn valid(path: &Path, prefix: &[u8], id: &str, target: &str, len: u64) -> io::Result<bool> {
    let mut file = match File::open(path) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(false),
        result => result?,
    };
    // The ten-digit ar field bounds len. The prefix is always even.
    if file.metadata()?.len() != prefix.len() as u64 + len + len % 2 {
        return Ok(false);
    }
    let mut actual = vec![0; prefix.len()];
    file.read_exact(&mut actual)?;
    if actual != prefix || stream(&mut file, io::sink(), target, len)? != id {
        return Ok(false);
    }
    let mut pad = [0];
    if len % 2 != 0 {
        file.read_exact(&mut pad)?;
        return Ok(pad == *b"\n");
    }
    Ok(true)
}

pub fn publish(
    source: &Path,
    dir: &Path,
    target: &str,
    format: Format,
    link: bool,
) -> io::Result<(String, u64)> {
    let meta = fs::metadata(source)?;
    if !meta.is_file() {
        return Err(io::Error::other("expected a regular file"));
    }
    let len = meta.len();
    match format {
        Format::Coff if len >= 1 << 31 => {
            return Err(io::Error::other("PE image must fit within 2 GiB"));
        }
        Format::Mach(..) if len >= 1 << 32 => {
            return Err(io::Error::other("Mach-O file offsets must fit in 32 bits"));
        }
        _ => {}
    }
    let id = stream(File::open(source)?, io::sink(), target, len)?;
    if !link {
        return Ok((id, len));
    }
    let prefix = prefix(&id, len, format)?;
    let path = dir.join(match format {
        Format::Coff if target.ends_with("-msvc") => format!("inline_blob_{id}.lib"),
        _ => format!("libinline_blob_{id}.a"),
    });
    let unchanged = || -> io::Result<()> {
        let current = fs::metadata(source)?;
        if current.len() != len || current.modified()? != meta.modified()? {
            return Err(io::Error::other(
                "input changed during embedding, rebuild with a stable file",
            ));
        }
        Ok(())
    };
    if valid(&path, &prefix, &id, target, len)? {
        unchanged()?;
    } else {
        fs::create_dir_all(dir)?;
        let mut temp = NamedTempFile::new_in(dir)?;
        temp.write_all(&prefix)?;
        let written = stream(File::open(source)?, &mut temp, target, len)?;
        if written != id {
            return Err(io::Error::other(
                "input changed during embedding, rebuild with a stable file",
            ));
        }
        if len % 2 != 0 {
            temp.write_all(b"\n")?;
        }
        unchanged()?;
        temp.persist(path)?;
    }
    Ok((id, len))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    const TARGET: &str = "x86_64-unknown-linux-gnu";

    #[test]
    fn concurrent_publication_and_repair() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let source = dir.join("asset");
        fs::write(&source, b"odd").unwrap();
        let format = Format::for_target(TARGET).unwrap();
        let save = || publish(&source, dir, TARGET, format, true).unwrap().0;
        let interrupted = NamedTempFile::new_in(dir).unwrap();
        fs::write(interrupted.path(), b"!<arch>").unwrap();
        let id = thread::scope(|scope| {
            let writers: Vec<_> = (0..8).map(|_| scope.spawn(save)).collect();
            let id = save();
            for writer in writers {
                assert_eq!(writer.join().unwrap(), id);
            }
            id
        });
        let path = dir.join(format!("libinline_blob_{id}.a"));
        let good = fs::read(&path).unwrap();
        assert!(good.ends_with(b"odd\n"));
        for at in [0, good.len() - 2, good.len() - 1] {
            let mut bad = good.clone();
            bad[at] ^= 1;
            fs::write(&path, bad).unwrap();
            assert_eq!(save(), id);
            assert_eq!(fs::read(&path).unwrap(), good);
        }
        fs::write(&source, b"new").unwrap();
        assert_ne!(save(), id);
        assert_eq!(fs::read(path).unwrap(), good);
        assert_eq!(fs::read(interrupted.path()).unwrap(), b"!<arch>");
    }

    #[test]
    fn large_member_limits() {
        let format = Format::for_target(TARGET).unwrap();
        let id = "0".repeat(64);
        assert!(prefix(&id, 9_999_999_303, format).is_ok());
        assert!(prefix(&id, 9_999_999_304, format).is_err());
        assert!(prefix(&id, u64::MAX, format).is_err());
    }
}
