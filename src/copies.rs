//! Exact copies among the downloads, such as `book (1).pdf`.
use crate::files::Watched;
use file_id::get_file_id;
use rayon::prelude::*;
use sha2::{Digest, Sha256};
use std::{collections::HashMap, io, path::{Path, PathBuf}, sync::atomic::AtomicBool};

fn digest(file: &Path, stop: &AtomicBool) -> io::Result<[u8; 32]> {
    let mut h = Sha256::new();
    io::copy(&mut Watched::open(file, stop)?, &mut h)?;
    Ok(h.finalize().into())
}

/// Each spare copy, with the file that stays. One of every set always stays.
pub fn find(files: &[(PathBuf, u64)], stop: &AtomicBool) -> Vec<(PathBuf, PathBuf)> {
    let mut by_size: HashMap<u64, Vec<&PathBuf>> = HashMap::new();
    files.iter().filter(|f| f.1 > 0).for_each(|(p, s)| by_size.entry(*s).or_default().push(p));
    let alike: Vec<_> = by_size.into_values().filter(|v| v.len() > 1).flatten().collect();
    let hashed: Vec<_> = alike.into_par_iter().filter_map(|p| Some((digest(p, stop).ok()?, p))).collect();
    let mut sets: HashMap<_, Vec<&PathBuf>> = HashMap::new();
    hashed.into_iter().for_each(|(h, p)| sets.entry(h).or_default().push(p));
    let mut out = vec![];
    for mut set in sets.into_values() {
        // The original has the plainest name: "a.pdf" before "a (1).pdf".
        set.sort_by_key(|p| (numbered(p), p.as_os_str().len(), *p));
        let keep = set.remove(0);
        // Two names for one file on disk: removing one frees nothing. When it cannot be told, nothing is listed.
        let Ok(kept) = get_file_id(keep) else { continue };
        out.extend(set.into_iter().filter(|p| get_file_id(p).is_ok_and(|id| id != kept)).map(|p| (p.clone(), keep.clone())));
    }
    out.sort();
    out
}
fn numbered(p: &Path) -> bool {
    let stem = p.file_name().unwrap_or_default().to_string_lossy();
    stem.rsplit_once('(').and_then(|(_, r)| r.split_once(')')).is_some_and(|(n, _)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}
