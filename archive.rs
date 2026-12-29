//! Bethesda name tables only. No extraction, decompression, or member-path I/O.
use std::{
    fs::File,
    io::{self, BufReader, Read, Seek, SeekFrom},
    path::Path,
};
const TABLE_LIMIT: usize = 128 * 1024 * 1024;
const COUNT_LIMIT: usize = 2_000_000;
fn bad(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg)
}
fn u32at(b: &[u8], at: usize) -> usize {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap()) as usize
}
fn u64at(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap())
}
fn decode(bytes: &[u8]) -> String {
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_owned();
    }
    // Legacy Western Bethesda archives often contain Windows-1252 names.
    const EXT: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž',
        '\u{8f}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}',
        'ž', 'Ÿ',
    ];
    bytes
        .iter()
        .map(|&b| {
            if (128..160).contains(&b) {
                EXT[(b - 128) as usize]
            } else {
                char::from(b)
            }
        })
        .collect()
}
fn normalize(s: &str) -> io::Result<String> {
    if s.len() > 32767
        || s.chars().any(|c| c.is_control() || c == ':')
        || s.split(['\\', '/']).any(|x| matches!(x, "" | "." | ".."))
    {
        return Err(bad(&format!("invalid member path: {s:?}")));
    }
    Ok(crate::key(s))
}

pub fn read(path: &Path) -> io::Result<Vec<String>> {
    let mut file = File::open(path)?;
    let length = file.metadata()?.len();
    let mut h = [0; 36];
    file.read_exact(&mut h[..24])?;
    let version = u32at(&h, 4);
    match &h[..4] {
        b"BSA\0" if matches!(version, 103..=105) => {
            file.read_exact(&mut h[24..])?;
            bsa(&mut file, length, &h)
        }
        b"BTDX" if matches!(version, 1..=3 | 7 | 8) => ba2(&mut file, length, &h),
        _ => Err(bad("unsupported archive magic/version")),
    }
}

fn bsa(file: &mut File, length: u64, h: &[u8]) -> io::Result<Vec<String>> {
    let stride = if u32at(h, 4) == 105 { 24 } else { 16 };
    let start = u32at(h, 8);
    let flags = u32at(h, 12);
    let folders = u32at(h, 16);
    let count = u32at(h, 20);
    let dir_bytes = u32at(h, 24);
    let names = u32at(h, 28);
    if flags & 3 != 3 || start < 36 || folders > COUNT_LIMIT || count > COUNT_LIMIT {
        return Err(bad("BSA missing names or invalid header"));
    }
    // Some invalidation archives count the empty root's zero-length prefix
    // in the folder string total even though no terminating byte follows it.
    let empty_root = folders == 1 && dir_bytes == 1;
    let end = folders * stride + folders + dir_bytes + count * 16;
    let len = end + names;
    if len > TABLE_LIMIT || (start + len) as u64 > length {
        return Err(bad("invalid BSA table bounds"));
    }
    file.seek(SeekFrom::Start(start as u64))?;
    let mut data = vec![0; len];
    file.read_exact(&mut data)?;
    let mut pos = folders * stride;
    let end = if empty_root && data[pos] == 0 {
        end - 1
    } else {
        end
    };
    let mut tail = &data[end..end + names];
    let mut out = Vec::with_capacity(count);
    let mut budget = 0;
    for rec in data[..pos].chunks_exact(stride) {
        let num = u32at(rec, 8);
        if pos >= end || num > count - out.len() {
            return Err(bad("invalid BSA folder count"));
        }
        let n = data[pos] as usize;
        pos += 1;
        if pos + n + num * 16 > end {
            return Err(bad("truncated BSA folder block"));
        }
        let raw = &data[pos..pos + n];
        let folder = decode(raw.strip_suffix(&[0]).unwrap_or(raw));
        pos += n;
        for entry in data[pos..pos + num * 16].as_chunks::<16>().0 {
            let size = u32at(entry, 8) & 0x3fff_ffff;
            let offset = u32at(entry, 12);
            if (offset + size) as u64 > length {
                return Err(bad("BSA member exceeds file size"));
            }
            let nul = tail
                .iter()
                .position(|&b| b == 0)
                .ok_or_else(|| bad("missing BSA filename"))?;
            let name = decode(&tail[..nul]);
            tail = &tail[nul + 1..];
            let joined = if folder.is_empty() {
                name
            } else {
                format!("{folder}\\{name}")
            };
            budget += joined.len();
            if budget > TABLE_LIMIT {
                return Err(bad("expanded BSA name limit"));
            }
            out.push(normalize(&joined)?);
        }
        pos += num * 16;
    }
    if pos != end || tail.iter().any(|&b| b != 0) || out.len() != count {
        return Err(bad("inconsistent BSA tables"));
    }
    Ok(out)
}

fn ba2(file: &mut File, length: u64, h: &[u8]) -> io::Result<Vec<String>> {
    let header = match u32at(h, 4) {
        2 => 32,
        3 => 36,
        _ => 24,
    };
    let unit = match &h[8..12] {
        b"GNRL" => 36,
        b"DX10" => 48,
        _ => return Err(bad("unsupported BA2 subtype")),
    };
    let n = u32at(h, 12);
    let offset = u64at(h, 16);
    if n > COUNT_LIMIT
        || offset < (header + n * unit) as u64
        || offset > length
        || length - offset < (2 * n) as u64
    {
        return Err(bad("missing or invalid BA2 name table"));
    }
    file.seek(SeekFrom::Start(offset))?;
    let mut reader = BufReader::new(file.take(TABLE_LIMIT as u64));
    let mut out = Vec::with_capacity(n);
    let mut buf = vec![];
    for _ in 0..n {
        let mut raw = [0; 2];
        reader.read_exact(&mut raw)?;
        let len = u16::from_le_bytes(raw) as usize;
        if len == 0 || len > 32767 {
            return Err(bad("invalid BA2 name length"));
        }
        buf.resize(len, 0);
        reader.read_exact(&mut buf)?;
        out.push(normalize(&decode(&buf))?);
    }
    Ok(out)
}
