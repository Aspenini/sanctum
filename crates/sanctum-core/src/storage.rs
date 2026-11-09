//! Moving Sanctum-owned data between per-user and portable storage.

use crate::model::StoragePaths;
use std::fs;
use std::path::{Path, PathBuf};
use uuid::Uuid;

fn copy_tree(source: &Path, destination: &Path) -> std::io::Result<()> {
    fs::create_dir_all(destination)?;
    for item in fs::read_dir(source)? {
        let item = item?;
        let target = destination.join(item.file_name());
        if item.file_type()?.is_dir() {
            copy_tree(&item.path(), &target)?;
        } else {
            fs::copy(item.path(), target)?;
        }
    }
    Ok(())
}

fn tree_manifest(root: &Path) -> std::io::Result<Vec<(PathBuf, u64)>> {
    fn visit(root: &Path, current: &Path, files: &mut Vec<(PathBuf, u64)>) -> std::io::Result<()> {
        for item in fs::read_dir(current)? {
            let item = item?;
            if item.file_type()?.is_dir() {
                visit(root, &item.path(), files)?;
            } else {
                files.push((
                    item.path()
                        .strip_prefix(root)
                        .unwrap_or(&item.path())
                        .to_path_buf(),
                    item.metadata()?.len(),
                ));
            }
        }
        Ok(())
    }
    let mut files = Vec::new();
    visit(root, root, &mut files)?;
    files.sort();
    Ok(files)
}

pub fn directory_is_writable(directory: &Path) -> bool {
    let probe = directory.join(format!(".sanctum-write-test-{}", Uuid::new_v4()));
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
    {
        Ok(_) => fs::remove_file(probe).is_ok(),
        Err(_) => false,
    }
}

pub fn migrate(paths: &StoragePaths, portable: bool) -> std::io::Result<()> {
    let destination = if portable {
        paths.executable_dir.join("SanctumData")
    } else {
        directories::ProjectDirs::from_path(PathBuf::from("Sanctum"))
            .ok_or_else(|| std::io::Error::other("user data directory unavailable"))?
            .data_local_dir()
            .to_path_buf()
    };
    if destination != paths.root {
        let staging = destination.with_extension(format!("migrating-{}", Uuid::new_v4()));
        let previous = destination.with_extension("previous");
        if staging.exists() {
            fs::remove_dir_all(&staging)?;
        }
        copy_tree(&paths.root, &staging)?;
        if tree_manifest(&paths.root)? != tree_manifest(&staging)? {
            let _ = fs::remove_dir_all(&staging);
            return Err(std::io::Error::other("copied data failed verification"));
        }
        if previous.exists() {
            fs::remove_dir_all(&previous)?;
        }
        if destination.exists() {
            fs::rename(&destination, &previous)?;
        }
        if let Err(error) = fs::rename(&staging, &destination) {
            if previous.exists() && !destination.exists() {
                let _ = fs::rename(&previous, &destination);
            }
            return Err(error);
        }
    }
    let marker = paths.executable_dir.join("portable.mode");
    if portable {
        fs::write(marker, b"portable\n")
    } else if marker.exists() {
        fs::remove_file(marker)
    } else {
        Ok(())
    }
}
