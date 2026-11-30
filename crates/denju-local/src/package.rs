use std::{
    collections::BTreeSet,
    fs,
    io::Read,
    path::{Path, PathBuf},
};

use denju_core::{
    OwnedSkillEntry, PACKAGE_MAX_BYTES, check_package_sizes, package_files,
    skill_document_declared_name, validate_package,
};

/// Includes exactly the declared files and the directories needed to place them.
pub fn declared_package_paths(root: &Path) -> Result<(BTreeSet<String>, BTreeSet<String>), String> {
    let md = root.join("SKILL.md");
    let metadata = fs::symlink_metadata(&md).map_err(|e| format!("SKILL.md: {e}"))?;
    if !metadata.is_file() {
        return Err("SKILL.md must be a regular file".into());
    }
    let bytes = read_bounded(&md, PACKAGE_MAX_BYTES)?;
    let name = skill_document_declared_name(&bytes).map_err(|e| e.to_string())?;
    let files = package_files(&name, &bytes)?;
    let mut dirs = BTreeSet::new();
    let mut sizes = Vec::with_capacity(files.len());
    for file in &files {
        for (pos, _) in file.match_indices('/') {
            let parent = &file[..pos];
            if dirs.insert(parent.to_owned()) {
                let meta = fs::symlink_metadata(root.join(parent))
                    .map_err(|e| format!("{parent}: {e}"))?;
                if !meta.is_dir() {
                    return Err(format!("{parent} must be a real directory"));
                }
            }
        }
        let meta = fs::symlink_metadata(root.join(file)).map_err(|e| format!("{file}: {e}"))?;
        if !meta.is_file() {
            return Err(format!("{file} must be a regular file"));
        }
        sizes.push((file.as_str(), meta.len()));
    }
    check_package_sizes(sizes.into_iter())?;
    Ok((files, dirs))
}

fn read_bounded(path: &Path, limit: u64) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|f| f.take(limit + 1).read_to_end(&mut bytes))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if bytes.len() as u64 > limit {
        return Err(format!(
            "{} exceeds the remaining package budget",
            path.display()
        ));
    }
    Ok(bytes)
}

pub fn omitted_package_paths(root: &Path, included: &[String]) -> Result<Vec<String>, String> {
    let mut omitted = Vec::new();
    for item in walkdir::WalkDir::new(root).min_depth(1).follow_links(false) {
        let item = item.map_err(|e| e.to_string())?;
        if !item.file_type().is_dir() {
            let path = item
                .path()
                .strip_prefix(root)
                .map_err(|e| e.to_string())?
                .to_string_lossy()
                .replace(std::path::MAIN_SEPARATOR, "/");
            if included.binary_search(&path).is_err() {
                omitted.push(path);
            }
        }
    }
    omitted.sort();
    Ok(omitted)
}

pub fn read_declared_package(root: &Path) -> Result<Vec<OwnedSkillEntry>, String> {
    if !fs::symlink_metadata(root)
        .map_err(|e| e.to_string())?
        .is_dir()
    {
        return Err("skill source must be a real directory".into());
    }
    let (files, dirs) = declared_package_paths(root)?;
    let mut entries: Vec<_> = dirs
        .into_iter()
        .map(|path| OwnedSkillEntry::Directory { path })
        .collect();
    let mut remaining = PACKAGE_MAX_BYTES;
    let mut skill_name = None;
    for path in files {
        let full: PathBuf = root.join(&path);
        let bytes = read_bounded(&full, remaining)?;
        remaining -= bytes.len() as u64;
        #[cfg(unix)]
        let executable = {
            use std::os::unix::fs::PermissionsExt;
            fs::symlink_metadata(&full)
                .map_err(|e| e.to_string())?
                .permissions()
                .mode()
                & 0o111
                != 0
        };
        #[cfg(not(unix))]
        let executable = false;
        if path == "SKILL.md" {
            skill_name = Some(skill_document_declared_name(&bytes).map_err(|e| e.to_string())?);
        }
        entries.push(OwnedSkillEntry::File {
            path,
            bytes,
            executable,
        });
    }
    validate_package(&skill_name.ok_or("missing SKILL.md")?, &entries)?;
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn declaration_selects_only_named_assets_and_requires_each_one() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir(root.join("audio")).unwrap();
        fs::write(root.join("SKILL.md"), "---\nname: deck\ndescription: Make a deck.\nmetadata:\n  denju-include: |-\n    audio/cue.wav\n    run\n---\n").unwrap();
        fs::write(root.join("audio/cue.wav"), b"RIFF\x04\0\0\0WAVE").unwrap();
        fs::write(root.join("run"), "#!/bin/sh\n").unwrap();
        fs::write(root.join("local.bin"), [0, 1]).unwrap();
        let entries = read_declared_package(root).unwrap();
        assert_eq!(entries.len(), 4);
        assert!(!entries.iter().any(|e| e.path() == "local.bin"));
        fs::remove_file(root.join("audio/cue.wav")).unwrap();
        assert!(
            read_declared_package(root)
                .unwrap_err()
                .contains("audio/cue.wav")
        );
    }
}
