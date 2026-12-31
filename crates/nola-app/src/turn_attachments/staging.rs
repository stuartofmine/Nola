// SPDX-License-Identifier: AGPL-3.0-only
//! Private per-turn files for tools and external agents. Never follow a
//! workspace-provided redirect or truncate a previous upload.
use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

const PARENT: &str = ".nola-staged-attachments";

pub(super) struct Directory {
    path: PathBuf,
    #[cfg(unix)]
    handle: rustix::fd::OwnedFd,
}

impl Directory {
    pub(super) fn create(root: &Path) -> io::Result<Self> {
        let root = root.canonicalize()?;
        let id = nola_types::new_id();
        let path = root.join(PARENT).join(&id);
        #[cfg(unix)]
        {
            use rustix::fs::{mkdirat, openat, Mode, OFlags};
            let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            let root = File::open(root)?;
            match mkdirat(&root, PARENT, Mode::RWXU) {
                Ok(()) | Err(rustix::io::Errno::EXIST) => {}
                Err(error) => return Err(error.into()),
            }
            let parent = openat(&root, PARENT, flags, Mode::empty())?;
            mkdirat(&parent, id.as_str(), Mode::RWXU)?;
            let handle = openat(parent, id.as_str(), flags, Mode::empty())?;
            Ok(Self { path, handle })
        }
        #[cfg(not(unix))]
        {
            let parent = root.join(PARENT);
            match std::fs::create_dir(&parent) {
                Err(err) if err.kind() != io::ErrorKind::AlreadyExists => return Err(err),
                _ => {}
            }
            let meta = parent.symlink_metadata()?;
            if !meta.is_dir() || parent.canonicalize()? != parent {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            std::fs::create_dir(&path)?;
            Ok(Self { path })
        }
    }

    fn create_new(&self, name: &str) -> io::Result<File> {
        #[cfg(unix)]
        {
            use rustix::fs::{openat, Mode, OFlags};
            let flags =
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            Ok(openat(&self.handle, name, flags, Mode::RUSR | Mode::WUSR)?.into())
        }
        #[cfg(not(unix))]
        {
            if self.path.canonicalize()? != self.path {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            File::create_new(self.path.join(name))
        }
    }

    pub(super) fn write(&self, raw: &str, index: usize, bytes: &[u8]) -> io::Result<PathBuf> {
        let mut name = filename(raw, index);
        let mut file = match self.create_new(&name) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                name = format!("{}_{name}", nola_types::new_id());
                self.create_new(&name)?
            }
            result => result?,
        };
        file.write_all(bytes)?;
        Ok(self.path.join(name))
    }
}

fn filename(raw: &str, index: usize) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or_default().trim();
    let cleaned: String = base
        .chars()
        .map(|ch| {
            if ch.is_alphanumeric() || matches!(ch, '.' | '_' | '-') {
                ch
            } else {
                '_'
            }
        })
        .collect();
    let name = cleaned.trim_matches(['.', '_']);
    if name.is_empty() {
        return format!("attachment_{index}.bin");
    }
    // Reserve space for the extension and a collision prefix on byte-limited filesystems.
    let (stem, extension) = name
        .rfind('.')
        .filter(|dot| name.len() - dot <= 24)
        .map_or((name, ""), |dot| name.split_at(dot));
    let end = stem.floor_char_boundary(120);
    format!("{}{extension}", &stem[..end])
}
