//! What the system says about a file: is it an ordinary one, which one is it, and is it still the same.
pub use file_id::FileId;
use std::{
    fs::{self, File, Metadata},
    io::{self, BufReader, Read},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::SystemTime,
};

/// Enough to notice later that a file is not the one that was looked at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stamp {
    pub bytes: u64,
    pub changed: SystemTime,
    pub id: FileId,
}
impl Stamp {
    /// Only for ordinary files that are really on this disk: no folders, links, junctions or cloud placeholders.
    pub fn of(p: &Path) -> io::Result<Stamp> {
        let m = fs::symlink_metadata(p)?;
        if !m.is_file() || in_cloud(&m) {
            return Err(io::Error::other("not an ordinary file"));
        }
        Ok(Stamp { bytes: m.len(), changed: m.modified()?, id: file_id::get_file_id(p)? })
    }
}

/// The name is here, but the content is only in the cloud. Reading the file would download it.
#[cfg(windows)]
pub fn in_cloud(m: &Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const OFFLINE: u32 = 0x1000;
    const RECALL_ON_OPEN: u32 = 0x4_0000;
    const RECALL_ON_DATA_ACCESS: u32 = 0x40_0000;
    m.file_attributes() & (OFFLINE | RECALL_ON_OPEN | RECALL_ON_DATA_ACCESS) != 0
}
#[cfg(target_os = "macos")]
pub fn in_cloud(m: &Metadata) -> bool {
    use std::os::macos::fs::MetadataExt;
    const DATALESS: u32 = 0x4000_0000;
    m.st_flags() & DATALESS != 0
}
#[cfg(not(any(windows, target_os = "macos")))]
pub fn in_cloud(_: &Metadata) -> bool { false }

/// Can this name be opened here, and is it then the file with this name?
pub fn usable(name: &str) -> bool { !cfg!(windows) || fine_on_windows(name) }
/// Windows takes some names for something else: a device, a stream inside a file, or the same name without its last dot.
pub fn fine_on_windows(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default().trim_end().to_uppercase();
    let device = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&stem.as_str())
        || ["COM", "LPT"].iter().any(|d| stem.strip_prefix(d).is_some_and(|n| n.chars().count() == 1 && n.chars().all(|c| c.is_ascii_digit() || "¹²³".contains(c))));
    !device && !name.is_empty() && !name.ends_with(['.', ' ']) && !name.contains(|c: char| c.is_control() || r#"<>:"/\|?*"#.contains(c))
}

/// The real place of a folder or file, without the `\\?\` that Windows puts before it.
pub fn real(p: &Path) -> io::Result<PathBuf> { dunce::canonicalize(p) }

/// A file that stops giving bytes when the user stops the search, so a large one does not hold it up.
pub struct Watched<'a>(File, &'a AtomicBool);
impl<'a> Watched<'a> {
    pub fn open(p: &Path, stop: &'a AtomicBool) -> io::Result<Self> { Ok(Watched(File::open(p)?, stop)) }
}
impl Read for Watched<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.1.load(Ordering::Relaxed) { Err(io::Error::other("stopped")) } else { self.0.read(buf) }
    }
}

/// Do both give the same bytes and end at the same place?
pub fn same(mut a: impl Read, b: impl Read) -> io::Result<bool> {
    let mut b = BufReader::new(b);
    let (mut x, mut y) = (vec![0; 1 << 16], vec![0; 1 << 16]);
    loop {
        let n = a.read(&mut x)?;
        if n == 0 {
            return Ok(b.read(&mut y)? == 0);
        }
        if b.read_exact(&mut y[..n]).is_err() || x[..n] != y[..n] {
            return Ok(false);
        }
    }
}
