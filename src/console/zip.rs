//! Reading one file out of a zip archive, for ChromeDriver's downloads.

use std::io::Read as _;

fn u16_at(data: &[u8], at: usize) -> Option<usize> {
    data.get(at..at + 2)
        .map(|b| usize::from(u16::from_le_bytes([b[0], b[1]])))
}

fn u32_at(data: &[u8], at: usize) -> Option<usize> {
    data.get(at..at + 4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
}

/// An entry of a zip archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The entry's path in the archive.
    pub name: String,
    method: usize,
    compressed: usize,
    offset: usize,
}

/// The archive's entries, from its central directory.
///
/// # Errors
///
/// Fails when `data` isn't a zip archive.
pub fn entries(data: &[u8]) -> Result<Vec<Entry>, String> {
    let not_zip = || "The download isn't a zip archive.".to_owned();
    let end = (0..data.len().saturating_sub(21))
        .rev()
        .find(|&at| data[at..].starts_with(b"PK\x05\x06"))
        .ok_or_else(not_zip)?;
    let count = u16_at(data, end + 10).ok_or_else(not_zip)?;
    let mut at = u32_at(data, end + 16).ok_or_else(not_zip)?;
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        if !data.get(at..).is_some_and(|rest| rest.starts_with(b"PK\x01\x02")) {
            return Err(not_zip());
        }
        let method = u16_at(data, at + 10).ok_or_else(not_zip)?;
        let compressed = u32_at(data, at + 20).ok_or_else(not_zip)?;
        let name_len = u16_at(data, at + 28).ok_or_else(not_zip)?;
        let extra_len = u16_at(data, at + 30).ok_or_else(not_zip)?;
        let comment_len = u16_at(data, at + 32).ok_or_else(not_zip)?;
        let offset = u32_at(data, at + 42).ok_or_else(not_zip)?;
        let name = data.get(at + 46..at + 46 + name_len).ok_or_else(not_zip)?;
        entries.push(Entry {
            name: String::from_utf8_lossy(name).into_owned(),
            method,
            compressed,
            offset,
        });
        at += 46 + name_len + extra_len + comment_len;
    }
    Ok(entries)
}

/// The contents of `entry`.
///
/// # Errors
///
/// Fails when the entry is damaged or compressed with a method other than stored or deflate.
pub fn read(data: &[u8], entry: &Entry) -> Result<Vec<u8>, String> {
    let damaged = || format!("The archive's entry [{}] is damaged.", entry.name);
    if !data
        .get(entry.offset..)
        .is_some_and(|rest| rest.starts_with(b"PK\x03\x04"))
    {
        return Err(damaged());
    }
    let name_len = u16_at(data, entry.offset + 26).ok_or_else(damaged)?;
    let extra_len = u16_at(data, entry.offset + 28).ok_or_else(damaged)?;
    let start = entry.offset + 30 + name_len + extra_len;
    let compressed = data.get(start..start + entry.compressed).ok_or_else(damaged)?;
    match entry.method {
        0 => Ok(compressed.to_vec()),
        8 => {
            let mut out = Vec::new();
            flate2::read::DeflateDecoder::new(compressed)
                .read_to_end(&mut out)
                .map_err(|_| damaged())?;
            Ok(out)
        }
        method => Err(format!(
            "The archive's entry [{}] uses compression method {method}.",
            entry.name
        )),
    }
}

/// A zip archive holding `files`, deflated, for tests.
#[cfg(test)]
pub(crate) fn build(files: &[(&str, &[u8])]) -> Vec<u8> {
    use std::io::Write as _;
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, contents) in files {
        let mut encoder = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(contents).unwrap();
        let compressed = encoder.finish().unwrap();
        let offset = out.len() as u32;
        let header = |signature: &[u8], central: bool| {
            let mut h = signature.to_vec();
            if central {
                h.extend(20u16.to_le_bytes());
            }
            h.extend(20u16.to_le_bytes());
            h.extend(0u16.to_le_bytes());
            h.extend(8u16.to_le_bytes());
            h.extend([0; 4]);
            h.extend([0; 4]);
            h.extend((compressed.len() as u32).to_le_bytes());
            h.extend((contents.len() as u32).to_le_bytes());
            h.extend((name.len() as u16).to_le_bytes());
            h.extend(0u16.to_le_bytes());
            if central {
                h.extend([0; 2 + 2 + 2 + 4]);
                h.extend(offset.to_le_bytes());
            }
            h.extend(name.as_bytes());
            h
        };
        out.extend(header(b"PK\x03\x04", false));
        out.extend(&compressed);
        central.extend(header(b"PK\x01\x02", true));
    }
    let start = out.len() as u32;
    out.extend(&central);
    out.extend(b"PK\x05\x06");
    out.extend([0; 4]);
    out.extend((files.len() as u16).to_le_bytes());
    out.extend((files.len() as u16).to_le_bytes());
    out.extend((central.len() as u32).to_le_bytes());
    out.extend(start.to_le_bytes());
    out.extend([0; 2]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_deflated_entries() {
        let archive = build(&[
            ("chromedriver-linux64/LICENSE.chromedriver", b"license"),
            ("chromedriver-linux64/chromedriver", b"binary"),
        ]);
        let entries = entries(&archive).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[1].name, "chromedriver-linux64/chromedriver");
        assert_eq!(read(&archive, &entries[1]).unwrap(), b"binary");
    }

    #[test]
    fn rejects_other_files() {
        assert!(entries(b"not a zip").is_err());
    }
}
