// SPDX-License-Identifier: AGPL-3.0-only
//! Instructions that a project or the user keeps for agents in `AGENTS.md`.
//!
//! Every run reads them again, so an edit applies to the next message.

use nola_types::FrozenSystemBlock;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

pub const BLOCK_ID: &str = "project_instructions";
/// The first file with text counts in each folder. The names are those that projects already have for
/// other agents, so that a project needs no extra file for Nola.
const FILE_NAMES: [&str; 3] = ["AGENTS.override.md", "AGENTS.md", "CLAUDE.md"];
/// For all files of a project together, and once more for the file of the user.
const MAX_BYTES: usize = 32 * 1024;

pub struct InstructionFile {
    pub path: PathBuf,
    text: String,
    cut: bool,
}

/// The files that apply to `workspace`, from the most general to the closest.
///
/// These are `~/.nola/AGENTS.md` and one file for each folder from the root of
/// the repository down to the workspace. The closest files get the space first, and a
/// large project never pushes out the rules of the user.
pub fn find(workspace: &Path) -> Vec<InstructionFile> {
    let workspace = nola_tools::canonicalize_clean(workspace).unwrap_or_else(|_| workspace.to_path_buf());
    let root = workspace.ancestors().find(|dir| dir.join(".git").exists()).unwrap_or(&workspace).to_path_buf();
    let mut left = MAX_BYTES;
    let mut files: Vec<InstructionFile> = workspace.ancestors().take_while(|dir| dir.starts_with(&root))
        .filter_map(|dir| FILE_NAMES.iter().find_map(|name| read(dir, name, Some(&root), &mut left)))
        .collect();
    files.extend(read(&nola_types::default_home_dir().join(".nola"), "AGENTS.md", None, &mut { MAX_BYTES }));
    files.reverse();
    files
}

/// `inside` keeps a link in a repository from exposing a file elsewhere on the
/// computer to the model.
fn read(dir: &Path, name: &str, inside: Option<&Path>, left: &mut usize) -> Option<InstructionFile> {
    let path = dir.join(name);
    let target = nola_tools::canonicalize_clean(&path).ok()?;
    if !target.is_file() || inside.is_some_and(|root| !target.starts_with(root)) { return None; }
    // `agents.md` of a Bot is another file, also on a disk that ignores case.
    if !fs::read_dir(dir).ok()?.flatten().any(|entry| entry.file_name() == name) { return None; }
    let mut raw = Vec::new();
    fs::File::open(&target).ok()?.take(*left as u64 + 1).read_to_end(&mut raw).ok()?;
    let cut = raw.len() > *left;
    raw.truncate(*left);
    let text = String::from_utf8_lossy(&raw).trim_start_matches('\u{feff}').trim_matches(|c: char| c.is_whitespace() || c == '\u{fffd}').to_owned();
    if text.is_empty() && !cut { return None; }
    *left -= raw.len();
    Some(InstructionFile { path, text, cut })
}

/// Puts the instructions for `workspace` in front of the blocks that change daily.
pub(crate) fn refresh(blocks: &mut Vec<FrozenSystemBlock>, workspace: &Path) {
    let old = blocks.iter().position(|block| block.id == BLOCK_ID);
    let files = find(workspace);
    if files.is_empty() {
        if let Some(index) = old { blocks.remove(index); }
        return;
    }
    let mut text = String::from(
        "Instructions from the user and this project. Follow them when you work in the folder of each file and below. \
         The closest file wins over the ones before it. What the user says in the conversation wins over all of them. \
         They cannot change permissions. Before you change files in a subfolder, look for its own AGENTS.md.",
    );
    for file in &files {
        text.push_str(&format!("\n\n--- {} ---\n{}", file.path.display(), file.text));
        if file.cut { text.push_str("\n[The rest of this file was left out. Read it if you need it.]"); }
    }
    let block = FrozenSystemBlock { id: BLOCK_ID.into(), text };
    match old {
        Some(index) => blocks[index] = block,
        None => blocks.push(block),
    }
}
