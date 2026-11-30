use std::collections::{BTreeMap, BTreeSet};

use crate::{OwnedSkillEntry, PortablePath, SkillManifestEntry, parse_skill_document};

pub const PACKAGE_MAX_BYTES: u64 = 5 * 1024 * 1024;
pub const PACKAGE_MAX_FILES: usize = 256;

pub fn package_files(name: &str, document: &[u8]) -> Result<BTreeSet<String>, String> {
    let parsed = parse_skill_document(name, document).map_err(|error| error.to_string())?;
    let mut files = BTreeSet::from(["SKILL.md".to_owned()]);
    if let Some(include) = parsed.frontmatter().metadata().get("denju-include") {
        for path in include.lines().filter(|path| !path.is_empty()) {
            PortablePath::parse(path)
                .map_err(|e| format!("invalid denju-include path {path}: {e}"))?;
            if path.contains(['[', ']']) || !files.insert(path.to_owned()) {
                return Err(format!(
                    "expected a unique literal path in denju-include: {path}"
                ));
            }
        }
    }
    if files.len() > PACKAGE_MAX_FILES {
        return Err(format!("skill exceeds the {PACKAGE_MAX_FILES}-file limit"));
    }
    Ok(files)
}

pub fn check_package_sizes<'a>(files: impl Iterator<Item = (&'a str, u64)>) -> Result<(), String> {
    let mut files: Vec<_> = files.collect();
    let total = files
        .iter()
        .fold(0_u64, |n, (_, size)| n.saturating_add(*size));
    if files.len() > PACKAGE_MAX_FILES || total > PACKAGE_MAX_BYTES {
        files.sort_by_key(|(path, size)| (std::cmp::Reverse(*size), *path));
        let largest = files
            .iter()
            .take(3)
            .map(|(path, size)| format!("{path} ({size} bytes)"))
            .collect::<Vec<_>>()
            .join(", ");
        return Err(format!(
            "skill contains {} files and {total} bytes (limits {PACKAGE_MAX_FILES} files, {PACKAGE_MAX_BYTES} bytes). Largest files: {largest}",
            files.len()
        ));
    }
    Ok(())
}

pub fn check_manifest_budget(entries: &[SkillManifestEntry]) -> Result<(), String> {
    check_package_sizes(entries.iter().filter_map(|entry| match entry {
        SkillManifestEntry::File { path, size, .. } => Some((path.as_str(), *size)),
        _ => None,
    }))
}

pub fn validate_package(name: &str, entries: &[OwnedSkillEntry]) -> Result<(), String> {
    let mut files = BTreeMap::new();
    for entry in entries {
        match entry {
            OwnedSkillEntry::File { path, bytes, .. } => {
                if files.insert(path.as_str(), bytes.as_slice()).is_some() {
                    return Err(format!("duplicate package entry {path}"));
                }
            }
            OwnedSkillEntry::Symlink { path, .. } => {
                return Err(format!("unsupported package symlink {path}"));
            }
            OwnedSkillEntry::Directory { .. } => {}
        }
    }
    check_package_sizes(
        files
            .iter()
            .map(|(path, bytes)| (*path, bytes.len() as u64)),
    )?;
    let document = files.get("SKILL.md").ok_or("package is missing SKILL.md")?;
    let declared = package_files(name, document)?;
    let mut remaining = crate::package_office::EXPANDED_LIMIT;
    for path in &declared {
        let bytes = files
            .get(path.as_str())
            .ok_or_else(|| format!("declared file is missing: {path}"))?;
        remaining -= validate_file(path, bytes, remaining)?;
    }
    for path in files.keys() {
        if !declared.contains(*path) {
            return Err(format!(
                "undeclared package file {path}; list it under metadata.denju-include"
            ));
        }
    }
    let parents = declared
        .iter()
        .flat_map(|path| path.match_indices('/').map(move |(pos, _)| &path[..pos]))
        .collect::<BTreeSet<_>>();
    for entry in entries {
        if let OwnedSkillEntry::Directory { path } = entry
            && !parents.contains(path.as_str())
        {
            return Err(format!("directory contains no declared files: {path}"));
        }
    }
    Ok(())
}

pub fn validate_package_file(path: &str, b: &[u8]) -> Result<(), String> {
    validate_file(path, b, crate::package_office::EXPANDED_LIMIT).map(|_| ())
}

fn validate_file(path: &str, b: &[u8], expansion_limit: u64) -> Result<u64, String> {
    let ext = path
        .rsplit_once('.')
        .map(|(_, s)| s.to_ascii_lowercase())
        .unwrap_or_default();
    let valid = match ext.as_str() {
        "png" => b.starts_with(b"\x89PNG\r\n\x1a\n") && b.get(12..16) == Some(b"IHDR"),
        "jpg" | "jpeg" => b.starts_with(&[255, 216, 255]),
        "webp" => b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WEBP"),
        "pdf" => b.starts_with(b"%PDF-"),
        "wav" => b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WAVE"),
        "flac" => b.starts_with(b"fLaC"),
        "mp3" => b.starts_with(b"ID3") || b.len() > 3 && b[0] == 255 && b[1] & 0xe6 == 0xe2,
        "aac" => b.starts_with(b"ADIF") || b.len() > 6 && b[0] == 255 && b[1] & 0xf6 == 0xf0,
        "ogg" | "opus" => ogg_audio(b, ext == "opus"),
        "m4a" => mp4_audio(b),
        "docx" | "dotx" | "xlsx" | "xltx" | "pptx" | "potx" => {
            return crate::package_office::validate(&ext, b, expansion_limit)
                .map_err(|e| format!("{path}: {e}"));
        }
        _ => std::str::from_utf8(b).is_ok() && !b.contains(&0),
    };
    if valid {
        Ok(0)
    } else {
        Err(format!("unsupported or mismatched file format: {path}"))
    }
}

fn ogg_audio(bytes: &[u8], opus_only: bool) -> bool {
    if !bytes.starts_with(b"OggS\0") {
        return false;
    }
    let Some(segments) = bytes.get(26) else {
        return false;
    };
    let Some(packet) = bytes.get(27 + usize::from(*segments)..) else {
        return false;
    };
    packet.starts_with(b"OpusHead")
        || !opus_only
            && (packet.starts_with(b"\x01vorbis")
                || packet.starts_with(b"\x7fFLAC")
                || packet.starts_with(b"Speex   "))
}

fn mp4_audio(bytes: &[u8]) -> bool {
    fn boxes<'a>(mut bytes: &'a [u8], kind: &'a [u8; 4]) -> impl Iterator<Item = &'a [u8]> {
        std::iter::from_fn(move || {
            loop {
                let header = bytes.get(..8)?;
                let size = u32::from_be_bytes(header[..4].try_into().ok()?) as usize;
                let (size, header_size) = match size {
                    0 => (bytes.len(), 8),
                    1 => (
                        usize::try_from(u64::from_be_bytes(bytes.get(8..16)?.try_into().ok()?))
                            .ok()?,
                        16,
                    ),
                    n => (n, 8),
                };
                let payload = bytes.get(header_size..size)?;
                bytes = bytes.get(size..)?;
                if &header[4..] == kind {
                    return Some(payload);
                }
            }
        })
    }
    boxes(bytes, b"ftyp").next().is_some()
        && boxes(bytes, b"moov")
            .flat_map(|b| boxes(b, b"trak"))
            .flat_map(|b| boxes(b, b"mdia"))
            .flat_map(|b| boxes(b, b"hdlr"))
            .any(|b| b.get(8..12) == Some(b"soun"))
}
