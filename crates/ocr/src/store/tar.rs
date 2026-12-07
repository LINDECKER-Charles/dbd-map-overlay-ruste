//! Minimal ustar reader for the official model archives: regular files only,
//! no `prefix` field, no GNU/PAX long names (none occur in those archives).

use indexmap::IndexMap;

const BLOCK: usize = 512;

/// Regular file entries of a tar archive, by path (leading `./` or `/` removed),
/// in archive order. PAX headers, `__MACOSX` entries and `._*` resource forks
/// are skipped; reading stops at the first all-zero block or a truncated entry.
pub(crate) fn extract_tar_entries(archive: &[u8]) -> IndexMap<String, &[u8]> {
    let mut entries = IndexMap::new();
    let mut offset = 0;
    while offset + BLOCK <= archive.len() {
        let header = &archive[offset..offset + BLOCK];
        if header.iter().all(|&b| b == 0) {
            break;
        }
        let name = entry_name(&header[..100]);
        let size = parse_octal(&header[124..136]);
        let type_flag = header[156];
        let data_start = offset + BLOCK;
        let Some(data_end) = data_start.checked_add(size).filter(|&end| end <= archive.len()) else {
            break;
        };
        let is_file = type_flag == 0 || type_flag == b'0';
        let base = name.rsplit('/').next().unwrap_or_default();
        let skipped = name.contains("PaxHeader") || name.contains("__MACOSX") || base.starts_with("._");
        if is_file && !skipped {
            entries.insert(name, &archive[data_start..data_end]);
        }
        offset = data_start + size.div_ceil(BLOCK) * BLOCK;
    }
    entries
}

fn entry_name(field: &[u8]) -> String {
    let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
    let name = String::from_utf8_lossy(&field[..end]);
    let name = name
        .strip_prefix("./")
        .or_else(|| name.strip_prefix('/'))
        .unwrap_or(&name);
    name.to_owned()
}

/// Octal size field; garbage reads as 0, like `parseInt(…, 8) || 0`.
fn parse_octal(field: &[u8]) -> usize {
    let digits: String = field
        .iter()
        .skip_while(|b| b.is_ascii_whitespace())
        .take_while(|b| (b'0'..=b'7').contains(b))
        .map(|&b| char::from(b))
        .collect();
    usize::from_str_radix(&digits, 8).unwrap_or(0)
}

/// The first entry whose file name is `basename`.
pub(crate) fn pick_entry<'a>(entries: &IndexMap<String, &'a [u8]>, basename: &str) -> Result<&'a [u8], String> {
    entries
        .iter()
        .find(|(name, _)| name.rsplit('/').next() == Some(basename))
        .map(|(_, data)| *data)
        .ok_or_else(|| format!("Entry \"{basename}\" not found in the model archive"))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// One ustar entry: header, data, padding to the block size.
    pub(crate) fn tar_entry(name: &str, content: &[u8], type_flag: u8) -> Vec<u8> {
        let mut header = vec![0u8; BLOCK];
        header[..name.len()].copy_from_slice(name.as_bytes());
        let size = format!("{:011o}\0", content.len());
        header[124..136].copy_from_slice(size.as_bytes());
        header[156] = type_flag;
        let mut entry = header;
        entry.extend_from_slice(content);
        entry.resize(entry.len().next_multiple_of(BLOCK), 0);
        entry
    }

    #[test]
    fn regular_files_are_extracted_and_metadata_entries_skipped() {
        let mut archive = tar_entry("./m/inference.onnx", b"onnx bytes", b'0');
        archive.extend(tar_entry("m/PaxHeader/ignored", b"x", b'x'));
        archive.extend(tar_entry("m/._inference.yml", b"fork", b'0'));
        archive.extend(tar_entry("m/inference.yml", b"yml", 0));
        archive.extend(vec![0; 2 * BLOCK]);
        let entries = extract_tar_entries(&archive);
        assert_eq!(
            entries.keys().collect::<Vec<_>>(),
            ["m/inference.onnx", "m/inference.yml"]
        );
        assert_eq!(pick_entry(&entries, "inference.onnx").unwrap(), b"onnx bytes");
        assert!(pick_entry(&entries, "dict.txt").unwrap_err().contains("not found"));
    }

    #[test]
    fn a_truncated_archive_keeps_the_complete_entries() {
        let mut archive = tar_entry("a.txt", b"complete", b'0');
        let mut cut = tar_entry("b.txt", &[7; 1000], b'0');
        cut.truncate(BLOCK + 10);
        archive.extend(cut);
        assert_eq!(extract_tar_entries(&archive).keys().collect::<Vec<_>>(), ["a.txt"]);
    }
}
