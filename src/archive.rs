//! Was an archive already unpacked next to itself, with every file still there and unchanged?
use crate::files::{Stamp, Watched, same, usable};
use flate2::read::MultiGzDecoder;
use std::{
    fs::{self, File},
    io::{self, BufReader, Read},
    path::{Component, Path, PathBuf},
    sync::atomic::AtomicBool,
};

/// The folder that holds everything in the archive, and what was seen there.
#[derive(Clone, Debug)]
pub struct Unpacked {
    pub folder: PathBuf,
    pub files: Vec<(PathBuf, Stamp)>,
    /// Links, with where they lead.
    pub links: Vec<(PathBuf, PathBuf)>,
}
impl Unpacked {
    /// Is all of it still there, untouched since it was compared?
    pub fn still_there(&self) -> bool {
        self.files.iter().all(|(p, s)| Stamp::of(p).is_ok_and(|now| now == *s)) && self.links.iter().all(|(p, to)| fs::read_link(p).is_ok_and(|now| now == *to))
    }
}

pub fn unpacked(file: &Path, stop: &AtomicBool) -> Option<Unpacked> {
    let name = file.file_name()?.to_str()?;
    let lower = name.to_ascii_lowercase();
    let end = [".zip", ".tar.gz", ".tgz", ".tar"].into_iter().find(|e| lower.ends_with(e))?;
    let here = file.parent()?;
    let own = here.join(&name[..name.len() - end.len()]);
    [own, here.to_owned()].into_iter().filter(|d| d.is_dir()).find_map(|folder| {
        let mut seen = Unpacked { folder, files: vec![], links: vec![] };
        let all = match end {
            ".zip" => zip(file, &mut seen, stop),
            ".tar" => tar(Watched::open(file, stop), &mut seen, stop),
            _ => tar(Watched::open(file, stop).map(MultiGzDecoder::new), &mut seen, stop),
        };
        // An archive without files proves nothing.
        (all.unwrap_or(false) && !seen.files.is_empty()).then_some(seen)
    })
}

/// A path from an archive, only when it stays inside the folder and no link leads out of it.
fn inside(dir: &Path, name: &Path) -> Option<PathBuf> {
    let mut out = dir.to_owned();
    for part in name.components() {
        match part {
            Component::Normal(p) => {
                // A junction counts as a link too.
                if !usable(&p.to_string_lossy()) || (fs::symlink_metadata(&out).is_ok_and(|m| m.is_symlink()) && out != dir) {
                    return None;
                }
                out.push(p);
            }
            Component::CurDir => {}
            _ => return None,
        }
    }
    Some(out)
}
fn plain_file(p: &Path, size: u64) -> Option<Stamp> { Stamp::of(p).ok().filter(|s| s.bytes == size) }

fn zip(file: &Path, seen: &mut Unpacked, stop: &AtomicBool) -> anyhow::Result<bool> {
    let mut z = zip::ZipArchive::new(BufReader::new(File::open(file)?))?;
    let mut sums = vec![];
    for i in 0..z.len() {
        let e = z.by_index_raw(i)?;
        if e.is_dir() {
            continue;
        }
        let Some(to) = inside(&seen.folder, Path::new(e.name())) else { return Ok(false) };
        // Encrypted files can carry no checksum, so nothing can be proven about them.
        let Some(stamp) = plain_file(&to, e.size()).filter(|_| !e.encrypted()) else { return Ok(false) };
        seen.files.push((to, stamp));
        sums.push(e.crc32());
    }
    for ((to, _), crc) in seen.files.iter().zip(sums) {
        let mut h = crc32fast::Hasher::new();
        let mut f = Watched::open(to, stop)?;
        let mut buf = vec![0; 1 << 16];
        loop {
            let n = f.read(&mut buf)?;
            if n == 0 { break }
            h.update(&buf[..n]);
        }
        if h.finalize() != crc {
            return Ok(false);
        }
    }
    Ok(true)
}

fn tar(from: io::Result<impl Read>, seen: &mut Unpacked, stop: &AtomicBool) -> anyhow::Result<bool> {
    let mut t = tar::Archive::new(BufReader::new(from?));
    for e in t.entries()? {
        let mut e = e?;
        let Some(to) = inside(&seen.folder, &e.path()?) else { return Ok(false) };
        match e.header().entry_type() {
            tar::EntryType::Directory | tar::EntryType::XGlobalHeader => continue,
            tar::EntryType::Regular => {}
            tar::EntryType::Symlink => match (e.link_name()?, fs::read_link(&to)) {
                (Some(l), Ok(r)) if r == *l => {
                    seen.links.push((to, r));
                    continue;
                }
                _ => return Ok(false),
            },
            _ => return Ok(false),
        }
        let Some(stamp) = plain_file(&to, e.size()) else { return Ok(false) };
        if !same(&mut e, Watched::open(&to, stop)?)? {
            return Ok(false);
        }
        seen.files.push((to, stamp));
    }
    // A cut off archive ends early without an error, and is judged by what it has.
    Ok(true)
}
