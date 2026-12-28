use object::{macho::*, pe, write::coff};
use std::io;

pub(super) fn coff(symbol: &str, len: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut w = coff::Writer::new(&mut bytes);
    w.reserve_file_header();
    w.reserve_section_headers(1);
    w.reserve_symbol_index();
    let name = w.add_name(symbol.as_bytes());
    w.reserve_symtab_strtab();
    let offset = w.reserve(0, 4);
    let len = u32::try_from(len)
        .ok()
        .filter(|n| n.checked_add(offset).is_some())
        .ok_or_else(|| io::Error::other("file too large for COFF"))?;
    w.write_file_header(coff::FileHeader {
        machine: pe::IMAGE_FILE_MACHINE_AMD64,
        ..Default::default()
    })
    .map_err(|e| io::Error::other(e.to_string()))?;
    w.write_section_header(coff::SectionHeader {
        name: b".rdata\0\0".into(),
        pointer_to_raw_data: offset,
        size_of_raw_data: len,
        characteristics: pe::IMAGE_SCN_CNT_INITIALIZED_DATA
            | pe::IMAGE_SCN_MEM_READ
            | pe::IMAGE_SCN_ALIGN_1BYTES,
        ..Default::default()
    });
    w.write_symbol(coff::Symbol {
        name,
        section_number: 1,
        storage_class: pe::IMAGE_SYM_CLASS_EXTERNAL,
        ..Default::default()
    });
    w.write_strtab();
    w.write_align(4);
    Ok(bytes)
}

pub(super) fn macho(symbol: &str, len: u64, cpu: u32, subtype: u32) -> Vec<u8> {
    // One segment with one section, then LC_SYMTAB. Tables precede the bytes.
    const SEGMENT: u32 = 72 + 80;
    const COMMANDS: u32 = SEGMENT + 24;
    const SYMTAB: u32 = 32 + COMMANDS;
    const STRINGS: u32 = SYMTAB + 16;
    let strsize = (symbol.len() as u32 + 2).next_multiple_of(8);
    let offset = STRINGS + strsize;
    let mut bytes = Vec::new();
    let lo = len as u32;
    let hi = (len >> 32) as u32;
    bytes.extend(
        [
            MH_MAGIC_64,
            cpu,
            subtype,
            MH_OBJECT,
            2,
            COMMANDS,
            MH_SUBSECTIONS_VIA_SYMBOLS,
            0,
        ]
        .into_iter()
        .flat_map(u32::to_le_bytes),
    );
    bytes.extend(
        [
            LC_SEGMENT_64,
            SEGMENT,
            0,
            0,
            0,
            0,
            0,
            0,
            lo,
            hi,
            offset,
            0,
            lo,
            hi,
            VM_PROT_READ,
            VM_PROT_READ,
            1,
            0,
        ]
        .into_iter()
        .flat_map(u32::to_le_bytes),
    );
    bytes.extend(b"__const\0\0\0\0\0\0\0\0\0");
    bytes.extend(b"__DATA_CONST\0\0\0\0");
    bytes.extend(
        [0, 0, lo, hi, offset, 0, 0, 0, S_REGULAR, 0, 0, 0]
            .into_iter()
            .flat_map(u32::to_le_bytes),
    );
    bytes.extend(
        [LC_SYMTAB, 24, SYMTAB, 1, STRINGS, strsize]
            .into_iter()
            .flat_map(u32::to_le_bytes),
    );
    debug_assert_eq!(bytes.len(), SYMTAB as usize);
    bytes.extend(1u32.to_le_bytes());
    bytes.extend([N_EXT | N_SECT | N_PEXT, 1, 0, 0]);
    bytes.extend(0u64.to_le_bytes());
    bytes.push(0);
    bytes.extend(symbol.bytes());
    bytes.resize(offset as usize, 0);
    bytes
}
