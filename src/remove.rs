//! Deletes one judged file, after checking again that it is still what was judged.
use crate::{files::{Stamp, same}, judge::{Proof, Row}};
use anyhow::Result;
use std::{fs::{self, File}, path::Path};

#[derive(Debug, PartialEq, Clone)]
pub enum Fate {
    Gone,
    /// It was not tried, because it is no longer safe.
    Skipped(String),
    /// It was tried, and the file is still there.
    Failed(String),
}

/// Never deletes for good: when the bin cannot take the file, that is an error and the file stays.
pub fn to_bin(p: &Path) -> Result<()> {
    #[allow(unused_mut)]
    let mut bin = trash::TrashContext::new();
    // The other way asks the Finder, which needs a permission and plays a sound for every file.
    #[cfg(target_os = "macos")]
    trash::macos::TrashContextExtMacos::set_delete_method(&mut bin, trash::macos::DeleteMethod::NsFileManager);
    Ok(bin.delete(p)?)
}
pub fn for_good(p: &Path) -> Result<()> { Ok(fs::remove_file(p)?) }

/// `how` is `to_bin` or `for_good`. Files that are not safe are never handed to it.
pub fn remove(row: &Row, how: impl FnOnce(&Path) -> Result<()>) -> Fate {
    if let Err(why) = still_safe(row) {
        return Fate::Skipped(why.into());
    }
    match how(&row.path) {
        Err(e) => Fate::Failed(format!("{e:#}")),
        Ok(()) if fs::symlink_metadata(&row.path).is_ok() => Fate::Failed("it is still there".into()),
        Ok(()) => Fate::Gone,
    }
}

fn still_safe(row: &Row) -> Result<(), &'static str> {
    let (true, Some(proof), Some(stamp)) = (row.safe(), &row.proof, row.stamp) else { return Err("it is not safe to delete") };
    let unchanged = || match Stamp::of(&row.path) {
        Ok(now) if now == stamp => Ok(()),
        Err(_) if fs::symlink_metadata(&row.path).is_err() => Err("it is no longer there"),
        _ => Err("it changed since it was judged"),
    };
    unchanged()?;
    match proof {
        Proof::Online => return Ok(()),
        Proof::Unpacked(u) if u.still_there() => {}
        Proof::Unpacked(_) => return Err("its unpacked files changed or are gone"),
        Proof::Copy(keep, _) => {
            let kept = Stamp::of(keep).map_err(|_| "the copy that should stay is gone")?;
            if kept.id == stamp.id {
                return Err("it is the same file as the copy that should stay");
            }
            if !File::open(&row.path).and_then(|a| same(a, File::open(keep)?)).unwrap_or(false) {
                return Err("the copy that should stay is different now");
            }
        }
    }
    // Reading large files takes a while, so once more.
    unchanged()
}
