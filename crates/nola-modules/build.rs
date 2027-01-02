// SPDX-License-Identifier: AGPL-3.0-only
//! Puts the packages in `skills/` into the program, as a table of paths and contents.

use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::{env, fs, io};

fn collect(folder: &Path, files: &mut Vec<PathBuf>) -> io::Result<()> {
    for entry in fs::read_dir(folder)? {
        let path = entry?.path();
        let hidden = path.file_name().is_some_and(|name| name.to_string_lossy().starts_with(['.', '_']));
        if path.is_dir() { if !hidden { collect(&path, files)?; } } else if !hidden { files.push(path); }
    }
    Ok(())
}

fn main() -> io::Result<()> {
    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap()).join("skills");
    println!("cargo:rerun-if-changed={}", root.display());
    let mut files = Vec::new();
    collect(&root, &mut files)?;
    files.sort();
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    let mut table = String::from("pub(super) static FILES: &[(&str, &[u8])] = &[\n");
    for path in &files {
        let name = path.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/");
        (&name, fs::read(path)?).hash(&mut hash);
        table.push_str(&format!("    ({name:?}, include_bytes!({:?})),\n", path.display().to_string()));
    }
    table.push_str(&format!("];\n/// Changes with any of the files.\npub(super) const EDITION: &str = \"{:016x}\";\n", hash.finish()));
    fs::write(PathBuf::from(env::var("OUT_DIR").unwrap()).join("shipped_skills.rs"), table)
}
