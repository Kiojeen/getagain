//! Was an archive already unpacked next to itself, with every file still there and unchanged?
use flate2::read::MultiGzDecoder;
use std::{
    fs::{self, File},
    io::{self, BufReader, Read},
    path::{Component, Path, PathBuf},
};

/// The folder that holds everything in the archive.
pub fn unpacked(file: &Path) -> Option<PathBuf> {
    let name = file.file_name()?.to_str()?;
    let lower = name.to_lowercase();
    let end = [".zip", ".tar.gz", ".tgz", ".tar"].into_iter().find(|e| lower.ends_with(e))?;
    let here = file.parent()?;
    let own = here.join(&name[..name.len() - end.len()]);
    [own, here.to_owned()].into_iter().filter(|d| d.is_dir()).find(|d| {
        let all = match end {
            ".zip" => zip(file, d),
            ".tar" => tar(|| File::open(file), d),
            _ => tar(|| Ok(MultiGzDecoder::new(File::open(file)?)), d),
        };
        all.unwrap_or(false)
    })
}

/// A path from an archive, only when it stays inside the folder and no link leads out of it.
fn inside(dir: &Path, name: &Path) -> Option<PathBuf> {
    let mut out = dir.to_owned();
    for part in name.components() {
        match part {
            Component::Normal(p) => {
                if fs::symlink_metadata(&out).is_ok_and(|m| m.is_symlink()) && out != dir {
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
fn plain_file(p: &Path, size: u64) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| m.is_file() && m.len() == size)
}

fn zip(file: &Path, dir: &Path) -> anyhow::Result<bool> {
    let mut z = zip::ZipArchive::new(BufReader::new(File::open(file)?))?;
    let mut files = vec![];
    for i in 0..z.len() {
        let e = z.by_index_raw(i)?;
        if e.is_dir() {
            continue;
        }
        let Some(to) = inside(dir, Path::new(e.name())) else { return Ok(false) };
        // Encrypted files can carry no checksum, so nothing can be proven about them.
        if e.encrypted() || !plain_file(&to, e.size()) {
            return Ok(false);
        }
        files.push((to, e.crc32()));
    }
    for (to, crc) in &files {
        let mut h = crc32fast::Hasher::new();
        let mut f = File::open(to)?;
        let mut buf = vec![0; 1 << 16];
        loop {
            let n = f.read(&mut buf)?;
            if n == 0 { break }
            h.update(&buf[..n]);
        }
        if h.finalize() != *crc {
            return Ok(false);
        }
    }
    Ok(!files.is_empty())
}

fn tar<R: Read>(open: impl Fn() -> io::Result<R>, dir: &Path) -> anyhow::Result<bool> {
    let mut any = false;
    let mut t = tar::Archive::new(BufReader::new(open()?));
    for e in t.entries()? {
        let mut e = e?;
        let Some(to) = inside(dir, &e.path()?) else { return Ok(false) };
        match e.header().entry_type() {
            tar::EntryType::Directory | tar::EntryType::XGlobalHeader => continue,
            tar::EntryType::Regular => {}
            tar::EntryType::Symlink if e.link_name()?.is_some_and(|l| fs::read_link(&to).is_ok_and(|r| r == *l)) => continue,
            _ => return Ok(false),
        }
        if !plain_file(&to, e.size()) || !same(&mut e, File::open(&to)?)? {
            return Ok(false);
        }
        any = true;
    }
    // A cut off archive ends early without an error, and is judged by what it has.
    Ok(any)
}
fn same(a: &mut impl Read, b: File) -> io::Result<bool> {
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
