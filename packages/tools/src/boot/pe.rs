//! The unified kernel image's own PE writer: systemd's EFI stub with sections added after its own, as ukify and objcopy add
//! them, without binutils or Python at run time.
//!
//! The stub is a PE32+ EFI program. Each new section gets a header in the free room after the stub's section table (the
//! headers' size, SizeOfHeaders, is not changed), its raw data at the end of the file at FileAlignment, and its place in memory
//! after the stub's highest section at SectionAlignment (the stub's image base is high: a section at a small address would lie
//! below it, and the firmware would not start the file). The order is the caller's; .linux goes last, as ukify puts it, since
//! the kernel may use the memory past its section. As in ukify: the characteristics are "read" with "initialized data", or
//! "read" with "code" for .linux; NumberOfSections, SizeOfInitializedData (each section's size added) and SizeOfImage follow,
//! and the checksum is 0. A stub that carries a symbol table or a signature, or lacks the room for the new headers, is refused
//! rather than rewritten. `matches` tells whether a file is what `write` would write now, signed since or not; `section` reads
//! one section of a file (mkinitcpio's UKIs too).

use sha2::{Digest, Sha256};
use std::fs;
use std::io::{self, Read, Seek, SeekFrom, Write};

const PE32: u16 = 0x10b;
const PE32_PLUS: u16 = 0x20b;
const SECTION_HEADER: usize = 40;
/// IMAGE_SCN_CNT_CODE, IMAGE_SCN_CNT_INITIALIZED_DATA, IMAGE_SCN_MEM_READ
const CODE: u32 = 0x20;
const DATA: u32 = 0x40;
const READ: u32 = 0x4000_0000;
/// The certificate table is the fifth data directory (IMAGE_DIRECTORY_ENTRY_SECURITY)
const SECURITY_DIRECTORY: usize = 4;

/// What goes into a section: bytes at hand, a file copied as it is, or a file with bytes behind it.
#[derive(Debug)]
pub enum Source {
    Bytes(Vec<u8>),
    File(String),
    Joined(String, Vec<u8>),
}

impl Source {
    pub fn size(&self) -> Result<u64, String> {
        match self {
            Source::Bytes(b) => Ok(b.len() as u64),
            Source::File(p) => fs::metadata(p).map(|m| m.len()).map_err(|e| format!("{p}: {e}")),
            Source::Joined(p, b) => Source::File(p.clone()).size().map(|size| size + b.len() as u64),
        }
    }

    pub fn read(&self) -> io::Result<Vec<u8>> {
        match self {
            Source::Bytes(b) => Ok(b.clone()),
            Source::File(p) => fs::read(p),
            Source::Joined(p, b) => fs::read(p).map(|file| [&file, &b[..]].concat()),
        }
    }
}

/// The stub with its headers changed for the new sections, where each section's raw data starts, and the whole file's size.
#[derive(Debug)]
pub struct Layout {
    pub head: Vec<u8>,
    pub starts: Vec<u64>,
    pub size: u64,
}

fn get<const N: usize>(b: &[u8], at: usize) -> Result<[u8; N], String> {
    b.get(at..at + N).and_then(|s| s.try_into().ok()).ok_or_else(|| "the EFI program is incomplete".to_string())
}

fn u16_at(b: &[u8], at: usize) -> Result<u16, String> {
    get::<2>(b, at).map(u16::from_le_bytes)
}

fn u32_at(b: &[u8], at: usize) -> Result<u32, String> {
    get::<4>(b, at).map(u32::from_le_bytes)
}

fn put_u16(b: &mut [u8], at: usize, v: u16) {
    b[at..at + 2].copy_from_slice(&v.to_le_bytes());
}

fn put_u32(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

fn round_up(v: u64, to: u64) -> u64 {
    v.div_ceil(to) * to
}

fn small(v: u64, what: &str) -> Result<u32, String> {
    u32::try_from(v).map_err(|_| format!("{what} doesn't fit in a PE header"))
}

/// Where the headers of the program HEAD have the entry of the certificate table. None: they have no such entry. (A program for 32-bit
/// firmware, as the memory tester brings one, has shorter headers.)
fn certificate_entry(head: &[u8]) -> Result<Option<usize>, String> {
    let pe = u32_at(head, 0x3c)? as usize;
    let (opt_size, opt) = (u16_at(head, pe + 20)? as usize, pe + 24);
    let count = opt + if u16_at(head, opt)? == PE32 { 92 } else { 108 };
    let entry = count + 4 + 8 * SECURITY_DIRECTORY;
    Ok((u32_at(head, count)? as usize > SECURITY_DIRECTORY && opt_size >= entry + 8 - opt).then_some(entry))
}

/// Where the certificate table begins that a program's headers name, and its size (0 when it is not signed).
fn certificates(b: &[u8]) -> Result<(u32, u32), String> {
    match certificate_entry(b)? {
        Some(at) => Ok((u32_at(b, at)?, u32_at(b, at + 4)?)),
        None => Ok((0, 0)),
    }
}

/// Whether the PE program whose first bytes are HEAD (its headers among them) is signed: its headers name a certificate
/// table, as `sbctl sign` leaves them.
pub fn signed(head: &[u8]) -> bool {
    head.get(..2) == Some(b"MZ")
        && u32_at(head, 0x3c).is_ok_and(|pe| head.get(pe as usize..pe as usize + 4) == Some(b"PE\0\0"))
        && certificates(head).is_ok_and(|(_, size)| size != 0)
}

/// A section's header: (name, virtual size, address, raw size, raw start, characteristics).
pub type Header = (String, u32, u32, u32, u32, u32);

/// The section headers of the PE program whose first bytes are HEAD (its headers among them), in the order of its table.
pub fn headers(head: &[u8]) -> Result<Vec<Header>, String> {
    if head.get(..2) != Some(b"MZ") {
        return Err("not an EFI program (no MZ header)".into());
    }
    let pe = u32_at(head, 0x3c)? as usize;
    if head.get(pe..pe + 4) != Some(b"PE\0\0") {
        return Err("not an EFI program (no PE header)".into());
    }
    let table = pe + 24 + u16_at(head, pe + 20)? as usize;
    (0..u16_at(head, pe + 6)? as usize)
        .map(|i| {
            let h = table + SECTION_HEADER * i;
            let name = String::from_utf8_lossy(&get::<8>(head, h)?).trim_end_matches('\0').to_string();
            Ok((name, u32_at(head, h + 8)?, u32_at(head, h + 12)?, u32_at(head, h + 16)?, u32_at(head, h + 20)?, u32_at(head, h + 36)?))
        })
        .collect()
}

/// The most a PE program's headers take that `section` and `signed_file` read (systemd's stub has 0x400).
const HEADERS_MAX: u64 = 65536;

/// Whether the PE program at PATH is signed (`signed` on its headers); false when it cannot be read.
pub fn signed_file(path: &str) -> bool {
    let mut head = vec![];
    fs::File::open(path).and_then(|f| f.take(HEADERS_MAX).read_to_end(&mut head)).is_ok() && signed(&head)
}

/// Whether the PE program at PATH has all that its headers name, its signature too: one whose writing was cut short ends before. sbctl
/// signs such a one all the same, and then the signature begins where a section should be.
pub fn whole(path: &str) -> bool {
    let read = || -> io::Result<(Vec<u8>, u64)> {
        let f = fs::File::open(path)?;
        let (mut head, len) = (vec![], f.metadata()?.len());
        f.take(HEADERS_MAX).read_to_end(&mut head)?;
        Ok((head, len))
    };
    read().is_ok_and(|(head, len)| all_there(&head, len))
}

/// The same for the program B.
pub fn whole_program(b: &[u8]) -> bool {
    all_there(b, b.len() as u64)
}

/// The same for LEN bytes that begin with HEAD.
fn all_there(head: &[u8], len: u64) -> bool {
    let Ok((at, size)) = certificates(head) else { return false };
    let end = if size == 0 { len } else { at.into() };
    let there = |at: u32, size: u32, end: u64| u64::from(at) + u64::from(size) <= end;
    headers(head).is_ok_and(|all| all.iter().all(|h| there(h.4, h.3, end))) && there(at, size, len)
}

/// Whether the signature of the PE program at PATH holds the certificate CERT (DER).
pub fn signed_with(path: &str, cert: &[u8]) -> bool {
    let read = || -> io::Result<Vec<u8>> {
        let (mut f, mut head) = (fs::File::open(path)?, vec![]);
        (&mut f).take(HEADERS_MAX).read_to_end(&mut head)?;
        let (at, size) = certificates(&head).map_err(io::Error::other)?;
        let mut table = vec![];
        f.seek(SeekFrom::Start(at.into()))?;
        f.take(size.into()).read_to_end(&mut table)?;
        Ok(table)
    };
    signed_file(path) && !cert.is_empty() && read().is_ok_and(|table| table.windows(cert.len()).any(|w| w == cert))
}

/// The SHA-256 of the PE program B whose signature comes from byte END on, as Authenticode has it: without its checksum, the place that
/// names the signature, and the signature. HEAD: its first bytes, the headers among them.
fn digest(head: &[u8], b: &mut (impl Read + Seek), end: u64) -> io::Result<[u8; 32]> {
    let wrong = |e: String| io::Error::other(e);
    let checksum = u64::from(u32_at(head, 0x3c).map_err(wrong)?) + 24 + 64;
    let entry = certificate_entry(head).map_err(wrong)?.ok_or_else(|| wrong("it has no place for a signature".into()))? as u64;
    let mut sum = Sha256::new();
    for (from, to) in [(0, checksum), (checksum + 4, entry), (entry + 8, end)] {
        let len = to.checked_sub(from).ok_or_else(|| wrong("its headers are not in order".into()))?;
        b.seek(SeekFrom::Start(from))?;
        io::copy(&mut b.take(len), &mut sum)?;
    }
    Ok(sum.finalize().into())
}

/// The same of the PE program at PATH, signed or not. None: it is none, or cannot be read.
pub fn sum(path: &str) -> Option<[u8; 32]> {
    let (mut f, mut head) = (fs::File::open(path).ok()?, vec![]);
    let len = f.metadata().ok()?.len();
    (&mut f).take(HEADERS_MAX).read_to_end(&mut head).ok()?;
    let (at, size) = certificates(&head).ok()?;
    digest(&head, &mut f, if size == 0 { len } else { at.into() }).ok()
}

/// Whether the PE program at PATH is, to its last byte, what was signed: its SHA-256 is in its signature. The firmware refuses it otherwise.
pub fn as_signed(path: &str) -> bool {
    let read = || -> io::Result<bool> {
        let (mut f, mut head) = (fs::File::open(path)?, vec![]);
        (&mut f).take(HEADERS_MAX).read_to_end(&mut head)?;
        let (at, size) = certificates(&head).map_err(io::Error::other)?;
        let (mut table, sum) = (vec![], digest(&head, &mut f, at.into())?);
        f.seek(SeekFrom::Start(at.into()))?;
        f.read_to_end(&mut table)?;
        // (something behind the signature would count as well. Its size may be without the zeros that fill it up)
        let all = (size as usize..size as usize + 8).contains(&table.len());
        Ok(all && table.windows(sum.len()).any(|w| w == sum))
    };
    read().unwrap_or(false)
}

/// Section NAME of the PE program at PATH as the firmware loads it: its virtual size, at most its raw size (a virtual size of
/// 0 is the raw size).
pub fn section(path: &str, name: &str) -> Result<Vec<u8>, String> {
    let mut f = fs::File::open(path).map_err(|e| format!("{path}: {e}"))?;
    let mut head = vec![];
    (&mut f).take(HEADERS_MAX).read_to_end(&mut head).map_err(|e| format!("{path}: {e}"))?;
    let (_, size, _, raw_size, raw, _) = headers(&head)
        .map_err(|e| format!("{path}: {e}"))?
        .into_iter()
        .find(|h| h.0 == name)
        .ok_or_else(|| format!("{path} has no {name} section"))?;
    let size = if size == 0 { raw_size } else { size.min(raw_size) };
    if f.metadata().map_err(|e| format!("{path}: {e}"))?.len() < u64::from(raw) + u64::from(size) {
        return Err(format!("{path}: its {name} section is past its end"));
    }
    let mut b = vec![0u8; size as usize];
    f.seek(SeekFrom::Start(raw.into())).and_then(|_| f.read_exact(&mut b)).map_err(|e| format!("{path}: its {name} section: {e}"))?;
    Ok(b)
}

/// The stub with SECTIONS (name, size in bytes) added, in that order.
pub fn layout(stub: &[u8], sections: &[(&str, u64)]) -> Result<Layout, String> {
    if stub.get(..2) != Some(b"MZ") {
        return Err("the stub isn't an EFI program (no MZ header)".into());
    }
    let pe = u32_at(stub, 0x3c)? as usize;
    if stub.get(pe..pe + 4) != Some(b"PE\0\0") {
        return Err("the stub isn't an EFI program (no PE header)".into());
    }
    let count = u16_at(stub, pe + 6)? as usize;
    if u32_at(stub, pe + 12)? != 0 {
        return Err("the stub has a symbol table".into());
    }
    let opt_size = u16_at(stub, pe + 20)? as usize;
    let opt = pe + 24;
    if u16_at(stub, opt)? != PE32_PLUS || opt_size < 112 {
        return Err("the stub isn't a PE32+ program".into());
    }
    let section_align = u32_at(stub, opt + 32)? as u64;
    let file_align = u32_at(stub, opt + 36)? as u64;
    if !section_align.is_power_of_two() || !file_align.is_power_of_two() {
        return Err("the stub's alignments aren't powers of two".into());
    }
    let head_size = u32_at(stub, opt + 60)? as usize;
    if certificates(stub)?.1 != 0 {
        return Err("the stub is already signed (it has a certificate table)".into());
    }
    let table = opt + opt_size;
    let mut end = 0u64;
    let mut first_raw = usize::MAX;
    let mut names = vec![];
    for i in 0..count {
        let h = table + SECTION_HEADER * i;
        names.push(get::<8>(stub, h)?);
        let (virtual_size, address) = (u32_at(stub, h + 8)? as u64, u32_at(stub, h + 12)? as u64);
        let (raw_size, raw) = (u32_at(stub, h + 16)? as u64, u32_at(stub, h + 20)? as u64);
        end = end.max(address + virtual_size.max(raw_size));
        if raw_size > 0 {
            if raw + raw_size > stub.len() as u64 {
                return Err("a section of the stub is past its end".into());
            }
            first_raw = first_raw.min(raw as usize);
        }
    }
    let free = table + SECTION_HEADER * count;
    let needed = free + SECTION_HEADER * sections.len();
    if needed > head_size || needed > first_raw || stub.get(free..needed).is_none_or(|b| b.iter().any(|&c| c != 0)) {
        return Err(format!("the stub has no free room for {} more section headers", sections.len()));
    }
    let mut head = stub.to_vec();
    let mut raw = round_up(stub.len() as u64, file_align);
    let mut address = round_up(end, section_align);
    let mut data = u32_at(stub, opt + 8)? as u64;
    let mut starts = vec![];
    for (k, (name, size)) in sections.iter().enumerate() {
        let mut field = [0u8; 8];
        if name.is_empty() || name.len() > 8 {
            return Err(format!("{name}: a section name must have one to eight bytes"));
        }
        field[..name.len()].copy_from_slice(name.as_bytes());
        if names.contains(&field) {
            return Err(format!("the stub already has a section {name}"));
        }
        names.push(field);
        if *size == 0 {
            return Err(format!("the section {name} would be empty"));
        }
        let h = free + SECTION_HEADER * k;
        head[h..h + 8].copy_from_slice(&field);
        put_u32(&mut head, h + 8, small(*size, name)?);
        put_u32(&mut head, h + 12, small(address, "the image's size")?);
        put_u32(&mut head, h + 16, small(round_up(*size, file_align), name)?);
        put_u32(&mut head, h + 20, small(raw, "the file's size")?);
        put_u32(&mut head, h + 36, READ | if *name == ".linux" { CODE } else { DATA });
        starts.push(raw);
        data += size;
        raw += round_up(*size, file_align);
        address = round_up(address + size, section_align);
    }
    put_u16(&mut head, pe + 6, u16::try_from(count + sections.len()).map_err(|_| "too many sections".to_string())?);
    put_u32(&mut head, opt + 8, small(data, "the initialized data")?);
    put_u32(&mut head, opt + 56, small(address, "the image's size")?);
    put_u32(&mut head, opt + 64, 0);
    small(raw, "the file's size")?;
    Ok(Layout { head, starts, size: raw })
}

/// HEAD (a PE program's first bytes) with what a signature sets made 0: the checksum and the certificate table's entry.
fn unsigned(head: &mut [u8]) {
    let Ok(pe) = u32_at(head, 0x3c) else { return };
    let opt = pe as usize + 24;
    if head.len() >= opt + 68 {
        put_u32(head, opt + 64, 0);
    }
    if let Some(entry) = certificate_entry(head).ok().flatten().filter(|entry| head.len() >= entry + 8) {
        head[entry..entry + 8].fill(0);
    }
}

/// Whether FILE is the program ORIGINAL, or that program signed since: a signature comes after its end.
pub fn same_or_signed(original: &[u8], file: &[u8]) -> bool {
    if file.len() <= original.len() {
        return file == original;
    }
    let (mut a, mut b) = (original.to_vec(), file[..original.len()].to_vec());
    unsigned(&mut a);
    unsigned(&mut b);
    a == b
}

/// The program in FILE without a signature: with what a signature sets made 0, and with zeros up to a multiple of eight, where one
/// begins. None: its signature is cut short.
fn program(file: &[u8]) -> Option<Vec<u8>> {
    let (from, size) = certificates(file).unwrap_or_default();
    let mut program = file.to_vec();
    if from > 0 {
        file.get(from as usize..from as usize + size as usize)?;
        program.truncate(from as usize);
    }
    unsigned(&mut program);
    program.resize(program.len().next_multiple_of(8), 0);
    Some(program)
}

/// Whether A and B are the same program, whichever of them was signed since, or both.
pub fn same(a: &[u8], b: &[u8]) -> bool {
    a == b || program(a).is_some_and(|a| Some(a) == program(b))
}

/// Whether the file at PATH holds what `write` writes for STUB and SECTIONS, signed since or not: the stub with the headers
/// `layout` gives it (the checksum and the certificate table's entry left out, which a signature sets), and the bytes of each
/// section given as bytes. A section copied from a file is known by its size, which the headers hold, and by what is joined to it.
pub fn matches(stub: &[u8], sections: &[(&str, Source)], path: &str) -> bool {
    let Ok(sizes) = sections.iter().map(|(n, s)| s.size().map(|l| (*n, l))).collect::<Result<Vec<_>, _>>() else { return false };
    let Ok(layout) = layout(stub, &sizes) else { return false };
    let Ok(mut f) = fs::File::open(path) else { return false };
    if !f.metadata().is_ok_and(|m| m.is_file() && m.len() >= layout.size) {
        return false;
    }
    let mut head = vec![0u8; layout.head.len()];
    if f.read_exact(&mut head).is_err() {
        return false;
    }
    let mut want = layout.head;
    unsigned(&mut want);
    unsigned(&mut head);
    let mut there = |b: &[u8], at: u64| {
        let mut got = vec![0u8; b.len()];
        f.seek(SeekFrom::Start(at)).is_ok() && f.read_exact(&mut got).is_ok() && got == *b
    };
    head == want
        && sections.iter().zip(&layout.starts).zip(&sizes).all(|(((_, source), &start), (_, size))| match source {
            Source::Bytes(b) => there(b, start),
            Source::File(_) => true,
            Source::Joined(_, b) => there(b, start + size - b.len() as u64),
        })
}

/// Whether the file at PATH has the same SECTIONS, whatever stub is before them. A section copied from a file is known by its size, which
/// SIZE says of what is in it: something can be joined to it.
pub fn holds(sections: &[(&str, Source)], path: &str, size: impl Fn(&[u8]) -> u64) -> bool {
    sections.iter().all(|(name, source)| {
        section(path, name).is_ok_and(|there| match source {
            Source::Bytes(b) => there == *b,
            Source::File(_) | Source::Joined(..) => source.size().is_ok_and(|want| want == size(&there)),
        })
    })
}

fn zeros(out: &mut impl Write, mut n: u64) -> io::Result<()> {
    let block = [0u8; 4096];
    while n > 0 {
        let k = n.min(block.len() as u64) as usize;
        out.write_all(&block[..k])?;
        n -= k as u64;
    }
    Ok(())
}

/// Writes the stub with SECTIONS to OUT; the file's size. A file that is not the size it had when the layout was made
/// (changed while it was read) is an error.
pub fn write(stub: &[u8], sections: &[(&str, Source)], out: &mut impl Write) -> Result<u64, String> {
    let sizes = sections.iter().map(|(n, s)| s.size().map(|l| (*n, l))).collect::<Result<Vec<_>, _>>()?;
    let layout = layout(stub, &sizes)?;
    let io = |e: io::Error| format!("couldn't write the image: {e}");
    out.write_all(&layout.head).map_err(io)?;
    let mut at = layout.head.len() as u64;
    for (((name, source), start), (_, size)) in sections.iter().zip(&layout.starts).zip(&sizes) {
        zeros(out, start - at).map_err(io)?;
        let (file, bytes) = match source {
            Source::Bytes(b) => (None, &b[..]),
            Source::File(p) => (Some(p), &[][..]),
            Source::Joined(p, b) => (Some(p), &b[..]),
        };
        if let Some(p) = file {
            let mut f = fs::File::open(p).map_err(|e| format!("{p}: {e}"))?;
            let size = size - bytes.len() as u64;
            let copied = io::copy(&mut (&mut f).take(size), out).map_err(io)?;
            let mut more = [0u8; 1];
            if copied != size || f.read(&mut more).map_err(|e| format!("{p}: {e}"))? != 0 {
                return Err(format!("{p} changed while the {name} section was being written"));
            }
        }
        out.write_all(bytes).map_err(io)?;
        at = start + size;
    }
    zeros(out, layout.size - at).map_err(io)?;
    out.flush().map_err(io)?;
    Ok(layout.size)
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A small PE32+ program as systemd's stub is laid out: headers of 0x400 bytes, file alignment 0x200, section alignment
    /// 0x1000, an image base far above the sections' addresses, and two sections (.text and .reloc).
    pub fn stub() -> Vec<u8> {
        let mut b = vec![0u8; 0x800];
        b[..2].copy_from_slice(b"MZ");
        put_u32(&mut b, 0x3c, 0x40);
        b[0x40..0x44].copy_from_slice(b"PE\0\0");
        put_u16(&mut b, 0x44, 0x8664);
        put_u16(&mut b, 0x46, 2);
        put_u16(&mut b, 0x54, 240);
        put_u16(&mut b, 0x56, 0x22e);
        let opt = 0x58;
        put_u16(&mut b, opt, PE32_PLUS);
        put_u32(&mut b, opt + 4, 0x200);
        put_u32(&mut b, opt + 8, 0x200);
        b[opt + 24..opt + 32].copy_from_slice(&0x0001_4df9_0000_u64.to_le_bytes());
        put_u32(&mut b, opt + 32, 0x1000);
        put_u32(&mut b, opt + 36, 0x200);
        put_u32(&mut b, opt + 56, 0x3000);
        put_u32(&mut b, opt + 60, 0x400);
        put_u32(&mut b, opt + 64, 0x1_2345);
        put_u16(&mut b, opt + 68, 10);
        put_u32(&mut b, opt + 108, 16);
        let table = opt + 240;
        for (i, (name, address, raw, flags)) in
            [(b".text\0\0\0", 0x1000, 0x400, 0x6000_0020), (b".reloc\0\0", 0x2000, 0x600, 0x4200_0040)].into_iter().enumerate()
        {
            let h = table + SECTION_HEADER * i;
            b[h..h + 8].copy_from_slice(name);
            put_u32(&mut b, h + 8, 0x1f0);
            put_u32(&mut b, h + 12, address);
            put_u32(&mut b, h + 16, 0x200);
            put_u32(&mut b, h + 20, raw);
            put_u32(&mut b, h + 36, flags);
        }
        b
    }

    /// The sections of a PE file: (name, virtual size, address, raw size, raw start, characteristics).
    pub fn sections(b: &[u8]) -> Vec<Header> {
        headers(b).unwrap()
    }

    /// A section's bytes as the firmware loads them (its virtual size).
    pub fn section<'a>(b: &'a [u8], name: &str) -> &'a [u8] {
        let (_, size, _, _, raw, _) = sections(b).into_iter().find(|s| s.0 == name).unwrap();
        &b[raw as usize..(raw + size) as usize]
    }

    /// A PE file signed as sbsign signs one: a certificate table at its end, named by the fifth data directory.
    pub fn sign(b: &mut Vec<u8>) {
        sign_with(b, b"");
    }

    /// The same with the certificate CERT in it.
    pub fn sign_with(b: &mut Vec<u8>, cert: &[u8]) {
        let sum = digest(b, &mut io::Cursor::new(&b[..]), b.len() as u64).unwrap();
        let (at, size) = (b.len() as u32, 8 + (cert.len() + sum.len()) as u32);
        b.extend_from_slice(&size.to_le_bytes());
        b.extend_from_slice(&[0, 2, 2, 0]);
        b.extend_from_slice(cert);
        b.extend_from_slice(&sum);
        let entry = certificate_entry(b).unwrap().unwrap();
        put_u32(b, entry, at);
        put_u32(b, entry + 4, size);
    }

    /// `stub` as a program for 32-bit firmware has its headers: without the four bytes that an image base takes more there, and three sizes.
    pub fn stub_32() -> Vec<u8> {
        let (mut b, opt) = (stub(), 0x58);
        put_u16(&mut b, 0x44, 0x14c);
        put_u16(&mut b, opt, PE32);
        put_u32(&mut b, opt + 108, 0);
        put_u32(&mut b, opt + 92, 16);
        b
    }

    /// The signature of a program for 32-bit firmware is found where sbctl puts it (looked at in the memory tester's, signed by it).
    #[test]
    fn a_program_for_32_bit_firmware_is_read_too() {
        let t = crate::testutil::TempDir::new();
        let (plain, mut b, file) = (stub_32(), stub_32(), t.p("a.efi"));
        sign_with(&mut b, b"this computer's certificate");
        assert_eq!(u32_at(&b, 0x58 + 96 + 8 * SECURITY_DIRECTORY), Ok(plain.len() as u32));
        assert!(signed(&b) && !signed(&plain) && same_or_signed(&plain, &b) && same(&plain, &b));
        fs::write(&file, &b).unwrap();
        assert!(whole(&file) && signed_with(&file, b"this computer's certificate") && !signed_with(&file, b"another"));
        fs::write(&file, &b[..b.len() - 4]).unwrap();
        assert!(!whole(&file));
    }

    #[test]
    fn a_program_is_the_same_whichever_was_signed() {
        let mut program = stub();
        program.extend_from_slice(b"end");
        let signed = |cert: &[u8]| {
            let mut b = program.clone();
            b.extend_from_slice(&[0; 5]);
            sign_with(&mut b, cert);
            b
        };
        let (one, two) = (signed(b"at noon"), signed(b"a second later"));
        for (a, b) in [(&program, &program), (&program, &one), (&one, &program), (&one, &two), (&two, &one)] {
            assert!(same(a, b));
        }
        for cut in [0, 100, program.len() - 9, program.len() - 1] {
            assert!(!same(&one, &program[..cut]) && !same(&program[..cut], &one) && !same(&program, &program[..cut]), "{cut}");
        }
        for cut in [program.len() + 5, one.len() - 1] {
            assert!(!same(&program, &one[..cut]) && !same(&two, &one[..cut]), "a signature that was cut short: {cut}");
        }
        let mut other = one.clone();
        other[70] ^= 1;
        assert!(!same(&program, &other) && !same(&one, &other) && !same(&two, &other));
    }

    #[test]
    fn a_signed_program_is_known_to_its_last_byte() {
        let t = crate::testutil::TempDir::new();
        let file = t.p("a.efi");
        let is = |b: &[u8]| {
            fs::write(&file, b).unwrap();
            as_signed(&file)
        };
        let mut b = stub();
        assert!(!is(&b), "not signed");
        sign_with(&mut b, b"a certificate");
        assert!(is(&b) && is(&[&b[..], &[0; 7]].concat()));
        assert!(!is(&[&b[..], &[0; 8]].concat()) && !is(&b[..b.len() - 1]) && !is(b"MZ") && !as_signed(&t.p("gone")));
        // (its checksum and the place of the signature are not part of what is signed)
        let (checksum, entry) = (u32_at(&b, 0x3c).unwrap() as usize + 24 + 64, certificate_entry(&b).unwrap().unwrap());
        let end = u32_at(&b, entry).unwrap() as usize;
        for at in (0..end).filter(|at| !(entry..entry + 8).contains(at)) {
            let mut other = b.clone();
            other[at] ^= 1;
            assert_eq!(is(&other), (checksum..checksum + 4).contains(&at), "byte {at}");
        }
    }

    #[test]
    fn the_certificate_that_signed_it_is_in_the_signature() {
        let t = crate::testutil::TempDir::new();
        let file = t.p("a.efi");
        let put = |b: &[u8]| fs::write(&file, b).unwrap();
        let mut b = uki(&[(".linux", Source::Bytes(b"a kernel, my certificate".to_vec()))]);
        put(&b);
        assert!(!signed_with(&file, b"my certificate"), "not signed, though the words are in it");
        sign_with(&mut b, b"  my certificate  ");
        put(&b);
        assert!(signed_with(&file, b"my certificate"));
        assert!(!signed_with(&file, b"another certificate") && !signed_with(&file, b"") && !signed_with(&t.p("none"), b"my"));
        put(&b[..b.len() - 32 - 4]);
        assert!(!signed_with(&file, b"my certificate"), "cut short in it");
    }

    fn uki(extra: &[(&str, Source)]) -> Vec<u8> {
        let mut out = vec![];
        let size = write(&stub(), extra, &mut out).unwrap();
        assert_eq!(size, out.len() as u64);
        out
    }

    #[test]
    fn sections_go_after_the_stub_s_highest_at_its_alignments() {
        let osrel = b"ID=labyrinth\n".to_vec();
        let cmdline = b"quiet rw\n\0".to_vec();
        let out = uki(&[
            (".osrel", Source::Bytes(osrel.clone())),
            (".cmdline", Source::Bytes(cmdline.clone())),
            (".initrd", Source::Bytes(vec![7; 0x1234])),
            (".linux", Source::Bytes(vec![9; 0x2001])),
        ]);
        let s = sections(&out);
        assert_eq!(s.len(), 6);
        assert_eq!(&s[..2], &sections(&stub())[..]);
        let names: Vec<&str> = s.iter().map(|x| x.0.as_str()).collect();
        assert_eq!(names, [".text", ".reloc", ".osrel", ".cmdline", ".initrd", ".linux"], ".linux last");
        // the stub's highest section ends at 0x2000 + 0x200: the first new one at the next 0x1000, each after the one before
        assert_eq!(s[2], (".osrel".into(), osrel.len() as u32, 0x3000, 0x200, 0x800, 0x4000_0040));
        assert_eq!(s[3], (".cmdline".into(), cmdline.len() as u32, 0x4000, 0x200, 0xa00, 0x4000_0040));
        assert_eq!(s[4], (".initrd".into(), 0x1234, 0x5000, 0x1400, 0xc00, 0x4000_0040));
        assert_eq!(s[5], (".linux".into(), 0x2001, 0x7000, 0x2200, 0x2000, 0x4000_0020), "read and code, as ukify marks it");
        assert_eq!(out.len(), 0x4200);
        assert_eq!(section(&out, ".osrel"), &osrel[..]);
        assert_eq!(section(&out, ".cmdline"), &cmdline[..]);
        let opt = 0x58;
        assert_eq!(u32_at(&out, opt + 56).unwrap(), 0xa000, "SizeOfImage: .linux's end at the section alignment");
        assert_eq!(u32_at(&out, opt + 8).unwrap() as usize, 0x200 + osrel.len() + cmdline.len() + 0x1234 + 0x2001);
        assert_eq!(u32_at(&out, opt + 4).unwrap(), 0x200, "SizeOfCode as it was");
        assert_eq!(u32_at(&out, opt + 60).unwrap(), 0x400, "the headers keep their size");
        assert_ne!(u32_at(&stub(), opt + 64).unwrap(), 0);
        assert_eq!(u32_at(&out, opt + 64).unwrap(), 0, "the checksum is 0, as ukify leaves it");
        assert_eq!(&out[..0x46], &stub()[..0x46]);
        assert_eq!(&out[0x148..0x198], &stub()[0x148..0x198], "the stub's section headers are untouched");
        assert_eq!(&out[0x400..0x800], &stub()[0x400..0x800], "the stub's sections are untouched");
    }

    /// systemd's own stub, where it is installed (the test does nothing elsewhere): the new headers fit the room the stub
    /// leaves, the sections follow each other at its alignments after its own, and the image ends where .linux ends.
    #[test]
    fn the_installed_systemd_stub_takes_the_sections() {
        let Ok(stub) = fs::read(crate::boot::SYSTEMD_STUB) else { return };
        let bytes = |n: usize, seed: u8| (0..n).map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed)).collect::<Vec<u8>>();
        let added = [
            (".osrel", Source::Bytes(bytes(97, 1))),
            (".cmdline", Source::Bytes(bytes(81, 2))),
            (".uname", Source::Bytes(bytes(16, 3))),
            (".initrd", Source::Bytes(bytes(70_001, 4))),
            (".linux", Source::Bytes(bytes(123_457, 5))),
        ];
        let mut out = vec![];
        assert_eq!(write(&stub, &added, &mut out).unwrap(), out.len() as u64);
        let pe = u32_at(&stub, 0x3c).unwrap() as usize;
        let opt = pe + 24;
        let (section_align, file_align) = (u32_at(&stub, opt + 32).unwrap(), u32_at(&stub, opt + 36).unwrap());
        let head_size = u32_at(&stub, opt + 60).unwrap() as usize;
        let (old, all) = (sections(&stub), sections(&out));
        assert_eq!(&all[..old.len()], &old[..], "the stub's sections as they were");
        assert_eq!(u16_at(&out, pe + 6).unwrap() as usize, old.len() + added.len());
        let table_end = opt + u16_at(&out, pe + 20).unwrap() as usize + SECTION_HEADER * all.len();
        assert!(table_end <= head_size, "the new headers lie within the headers' size");
        assert_eq!(&out[table_end..head_size], &stub[table_end..head_size], "the room after them is as it was");
        assert_eq!(&out[head_size..stub.len()], &stub[head_size..], "the stub's sections are untouched");
        let stub_end = old.iter().map(|s| s.2 + s.1.max(s.3)).max().unwrap();
        let (mut address, mut raw) =
            (stub_end.div_ceil(section_align) * section_align, (stub.len() as u32).div_ceil(file_align) * file_align);
        for ((name, source), s) in added.iter().zip(&all[old.len()..]) {
            let Source::Bytes(b) = source else { unreachable!() };
            assert_eq!(s.0, *name);
            assert_eq!((s.1, s.2, s.4), (b.len() as u32, address, raw), "{name}: right after the one before");
            assert_eq!(s.3, (b.len() as u32).div_ceil(file_align) * file_align);
            assert_eq!(s.5, READ | if *name == ".linux" { CODE } else { DATA });
            assert_eq!(section(&out, name), &b[..]);
            address = (address + s.1).div_ceil(section_align) * section_align;
            raw += s.3;
        }
        assert_eq!(u32_at(&out, opt + 56).unwrap(), address, "SizeOfImage: .linux's end at the section alignment");
        assert_eq!(out.len() as u32, raw);
        assert_eq!(u32_at(&out, opt + 64).unwrap(), 0);
        assert!(!signed(&out));
    }

    #[test]
    fn a_file_is_copied_whole_and_must_not_change_meanwhile() {
        let t = crate::testutil::TempDir::new();
        let p = t.p("vmlinuz");
        fs::write(&p, b"kernel bytes").unwrap();
        let out = uki(&[(".linux", Source::File(p.clone()))]);
        assert_eq!(section(&out, ".linux"), b"kernel bytes");
        struct Grow(String);
        impl Write for Grow {
            fn write(&mut self, b: &[u8]) -> io::Result<usize> {
                // the file grows while the section is written
                let mut f = fs::OpenOptions::new().append(true).open(&self.0)?;
                f.write_all(b"x")?;
                Ok(b.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let e = write(&stub(), &[(".linux", Source::File(p.clone()))], &mut Grow(p.clone())).unwrap_err();
        assert!(e.contains("changed while"), "{e}");
    }

    #[test]
    fn stubs_it_cannot_extend_are_refused() {
        let add = [(".linux", 1u64)];
        assert!(layout(b"not a program", &add).unwrap_err().contains("no MZ"));
        let mut symbols = stub();
        put_u32(&mut symbols, 0x4c, 0x700);
        assert!(layout(&symbols, &add).unwrap_err().contains("symbol table"));
        let mut signed = stub();
        put_u32(&mut signed, 0x58 + 112 + 8 * SECURITY_DIRECTORY + 4, 0x100);
        assert!(layout(&signed, &add).unwrap_err().contains("signed"));
        let mut full = stub();
        full[0x1a0] = 1;
        assert!(layout(&full, &add).unwrap_err().contains("no free room"), "something lies in the room after the table");
        let many: Vec<(&str, u64)> = (0..20).map(|_| (".x", 1)).collect();
        assert!(layout(&stub(), &many).unwrap_err().contains("no free room"));
        assert!(layout(&stub(), &[(".text", 1)]).unwrap_err().contains("already"));
        assert!(layout(&stub(), &[(".toolongname", 1)]).unwrap_err().contains("eight bytes"));
        assert!(layout(&stub(), &[(".cmdline", 0)]).unwrap_err().contains("empty"));
        let mut pe32 = stub();
        put_u16(&mut pe32, 0x58, 0x10b);
        assert!(layout(&pe32, &add).unwrap_err().contains("PE32+"));
    }

    #[test]
    fn a_section_is_read_from_the_file_signed_or_not() {
        let t = crate::testutil::TempDir::new();
        let cmdline = b"quiet rw \n\0".to_vec();
        let mut b = uki(&[(".cmdline", Source::Bytes(cmdline.clone())), (".linux", Source::Bytes(vec![9; 0x10]))]);
        sign(&mut b);
        let p = t.p("x.efi");
        fs::write(&p, &b).unwrap();
        assert_eq!(super::section(&p, ".cmdline").unwrap(), cmdline, "its virtual size, not the raw size padded to 0x200");
        assert_eq!(super::section(&p, ".linux").unwrap(), vec![9; 0x10]);
        assert!(super::section(&p, ".initrd").unwrap_err().contains("has no .initrd section"));
        // a section whose virtual size is 0 is its raw size; one past the end of the file is an error
        let at = sections(&b).iter().position(|s| s.0 == ".cmdline").unwrap();
        let h = 0x58 + 240 + SECTION_HEADER * at;
        let mut zero = b.clone();
        put_u32(&mut zero, h + 8, 0);
        fs::write(&p, &zero).unwrap();
        assert_eq!(super::section(&p, ".cmdline").unwrap().len(), 0x200);
        // (nor is there room made for what a header only claims)
        let mut huge = b.clone();
        put_u32(&mut huge, h + 8, u32::MAX);
        put_u32(&mut huge, h + 16, u32::MAX);
        fs::write(&p, &huge).unwrap();
        assert!(super::section(&p, ".cmdline").unwrap_err().ends_with("its .cmdline section is past its end"));
        fs::write(&p, &zero).unwrap();
        // (one cut short may have the kernel, and not the image behind it, or not all of its signature)
        assert!(whole(&p));
        fs::write(&p, &b[..b.len() - 1]).unwrap();
        assert!(signed_file(&p) && !whole(&p));
        fs::write(&p, &b[..0x800 + 4]).unwrap();
        assert!(super::section(&p, ".cmdline").unwrap_err().contains("its .cmdline section"), "cut short");
        assert!(super::section(&p, ".text").is_ok() && !whole(&p) && !whole(&t.p("missing.efi")));
        let last = uki(&[(".linux", Source::Bytes(vec![9; 0x10]))]);
        fs::write(&p, &last[..last.len() - 1]).unwrap();
        assert!(!whole(&p), "its start is there");
        // sbctl signs one that was cut short, and then the file is as long as it was, or longer
        let mut cut = last[..last.len() - 20].to_vec();
        sign_with(&mut cut, &[7; 60]);
        fs::write(&p, &cut).unwrap();
        assert!(cut.len() > last.len() && signed_file(&p) && !whole(&p));
        fs::write(&p, b"not a program").unwrap();
        assert!(super::section(&p, ".cmdline").unwrap_err().contains("no MZ"));
        assert!(super::section(&t.p("missing.efi"), ".cmdline").is_err());
    }

    #[test]
    fn a_signed_file_is_known_by_its_headers() {
        let mut b = uki(&[(".linux", Source::Bytes(vec![9; 0x10]))]);
        assert!(!signed(&b));
        sign(&mut b);
        assert!(signed(&b));
        assert!(signed(&b[..0x400]), "the headers are enough");
        assert!(!signed(b"MZ"), "cut short");
        assert!(!signed(&[0u8; 0x400]), "not a program");
        let mut other = b.clone();
        other[0x40] = b'X';
        assert!(!signed(&other), "no PE header where the MZ header points");
    }
}
