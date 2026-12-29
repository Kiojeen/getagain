//! Judges every file in a folder: can it be had again?
use crate::{archive::{self, Unpacked}, check::{self, Answer}, clean, copies, files::{self, FileId, Stamp}, source::{self, Homes, Record, Records}};
use anyhow::{Context, Result, bail};
use rayon::prelude::*;
use std::{
    collections::{HashMap, HashSet},
    ffi::{OsStr, OsString},
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
};

#[derive(PartialEq, Eq, Hash, Clone, Copy, PartialOrd, Ord, Debug)]
pub enum Kind { Again, Unpacked, Copy, Unchecked, Unproven, Private, Unknown }
impl Kind {
    pub const ALL: [Kind; 7] = [Kind::Again, Kind::Unpacked, Kind::Copy, Kind::Unchecked, Kind::Unproven, Kind::Private, Kind::Unknown];
    pub fn safe(self) -> bool { self <= Kind::Copy }
    pub fn title(self) -> &'static str {
        match self {
            Kind::Again => "Still online, the same file",
            Kind::Unpacked => "Already unpacked, all files are there",
            Kind::Copy => "Exact copy of another download",
            Kind::Unchecked => "Has a source, not checked",
            Kind::Unproven => "Has a source, but the same file was not confirmed there",
            Kind::Private => "Private or one-time source, keep it",
            Kind::Unknown => "Source unknown, or changed since the download",
        }
    }
}

/// What makes a file safe to delete. Checked once more right before it goes.
#[derive(Clone, Debug)]
pub(crate) enum Proof { Online, Unpacked(Unpacked), Copy(PathBuf, FileId) }
impl Proof {
    /// The files that have to stay for this to be true.
    fn needs(&self) -> Vec<FileId> {
        match self {
            Proof::Online => vec![],
            Proof::Unpacked(u) => u.files.iter().map(|f| f.1.id).collect(),
            Proof::Copy(_, id) => vec![*id],
        }
    }
}

#[derive(Clone, Debug)]
pub struct Row {
    pub path: PathBuf,
    pub bytes: u64,
    pub kind: Kind,
    pub why: String,
    pub url: String,
    /// Only this module sets these two, so no other code can make a file look safe.
    pub(crate) stamp: Option<Stamp>,
    pub(crate) proof: Option<Proof>,
}
impl Row {
    /// Of a safe kind, and nothing else that is safe relies on it.
    pub fn safe(&self) -> bool { self.kind.safe() && self.proof.is_some() && self.stamp.is_some() }
    pub fn name(&self) -> String { name(&self.path) }
}
fn name(p: &Path) -> String { clean(&p.file_name().unwrap_or_default().to_string_lossy()) }

/// Lets another thread follow a search and stop it.
#[derive(Default)]
pub struct Progress {
    pub stop: AtomicBool,
    pub done: AtomicUsize,
    /// Zero while the records and copies are still being looked up.
    pub total: AtomicUsize,
}

#[derive(Debug)]
pub struct Found {
    pub dir: PathBuf,
    /// Safe kinds first, and the largest first in each kind.
    pub rows: Vec<Row>,
    /// Folders are counted, not judged.
    pub folders: usize,
    /// Browser records that could not be read.
    pub problems: Vec<String>,
}

/// The downloads folder of this user, which may have been moved.
pub fn downloads() -> Option<PathBuf> {
    let home = std::env::home_dir()?;
    // On Linux a downloads folder that is switched off is written as the home folder itself.
    Some(dirs::download_dir().filter(|d| *d != home).unwrap_or_else(|| home.join("Downloads")))
}

/// Looks at the files directly in the folder. Uses the network only when `online` is set.
pub fn scan(dir: &Path, online: bool, homes: &Homes, progress: &Progress) -> Result<Found> {
    let stop = &progress.stop;
    let dir = files::real(dir).with_context(|| format!("cannot open {}", dir.display()))?;
    if !dir.is_dir() {
        bail!("{} is not a folder", dir.display());
    }
    let (mut list, mut rows, mut folders) = (vec![], vec![], 0);
    for e in fs::read_dir(&dir).with_context(|| format!("cannot read {}", dir.display()))? {
        let e = e?;
        let kind = e.file_type()?;
        if kind.is_dir() { folders += 1 }
        if !kind.is_file() { continue }
        let m = e.metadata()?;
        let unread = if files::in_cloud(&m) {
            "only in the cloud, reading it would download it"
        } else if !files::usable(&e.file_name().to_string_lossy()) {
            "Windows cannot open this name reliably"
        } else {
            list.push((e.path(), m.len()));
            continue;
        };
        rows.push(Row { path: e.path(), bytes: m.len(), kind: Kind::Unknown, why: unread.into(), url: String::new(), stamp: None, proof: None });
    }
    list.sort();
    // Taken before anything is read, so a change in the meantime is noticed later.
    let stamps: HashMap<&PathBuf, Stamp> = list.iter().filter_map(|(p, _)| Some((p, Stamp::of(p).ok()?))).collect();

    let (records, problems) = source::browsers(homes);
    let records = for_folder(records, &dir, &list);
    let pool = rayon::ThreadPoolBuilder::new().num_threads(6).build()?;
    let spare: HashMap<PathBuf, PathBuf> = pool.install(|| copies::find(&list, stop)).into_iter().collect();
    let agent = check::agent();
    let judge = |(path, bytes): &(PathBuf, u64)| -> Row {
        let stamp = stamps.get(path).copied();
        let row = |kind, why: String, url: String, proof| Row { path: path.clone(), bytes: *bytes, kind, why, url, stamp, proof };
        if let Some((keep, kept)) = spare.get(path).and_then(|k| Some((k, stamps.get(k)?))) {
            return row(Kind::Copy, format!("same as {}", name(keep)), String::new(), Some(Proof::Copy(keep.clone(), kept.id)));
        }
        if let Some(u) = archive::unpacked(path, stop) {
            return row(Kind::Unpacked, if u.folder == dir { "in this folder".into() } else { format!("in {}/", name(&u.folder)) }, String::new(), Some(Proof::Unpacked(u)));
        }
        let noted = records.get(&key(path.file_name().unwrap_or_default()));
        let known = noted.filter(|r| stamp.is_some_and(|s| source::untouched(r, *bytes, s.changed))).cloned();
        let Some(r) = known.or_else(|| if noted.is_some() { None } else { source::note(path) }) else {
            return row(Kind::Unknown, if noted.is_some() { "changed since the download" } else { "" }.into(), String::new(), None);
        };
        if let Some(why) = source::one_time(&r) {
            return row(Kind::Private, why.into(), r.url, None);
        }
        if !online || stop.load(Ordering::Relaxed) {
            return row(Kind::Unchecked, String::new(), r.url, None);
        }
        match check::ask(&agent, &r.url, path) {
            // With no record of when it was saved, a later edit between the compared pieces would go unseen.
            Answer::Same if r.ended.is_none() && *bytes > check::COVERED => row(Kind::Unproven, "it may have been edited since".into(), r.url, None),
            Answer::Same => row(Kind::Again, String::new(), r.url, Some(Proof::Online)),
            Answer::Unproven(why) => row(Kind::Unproven, why.into(), r.url, None),
            Answer::Gone(why) => row(Kind::Unproven, why, r.url, None),
        }
    };
    progress.total.store(list.len(), Ordering::Relaxed);
    let judged: Vec<Row> = pool.install(|| list.par_iter().map(|f| {
        let row = judge(f);
        progress.done.fetch_add(1, Ordering::Relaxed);
        row
    }).collect());
    if stop.load(Ordering::Relaxed) {
        bail!("stopped");
    }
    rows.extend(judged);
    settle(&mut rows);
    rows.sort_by(|x, y| x.kind.cmp(&y.kind).then(y.bytes.cmp(&x.bytes)).then_with(|| x.path.cmp(&y.path)));
    Ok(Found { dir, rows, folders, problems })
}

/// Each file was judged alone. Together, a file must not go when another one that goes relies on it:
/// a copy and the original it was compared with, or an archive and its files unpacked in the same folder.
fn settle(rows: &mut [Row]) {
    let mut order: Vec<usize> = (0..rows.len()).filter(|i| rows[*i].safe()).collect();
    // The largest first, as that frees the most. A spare copy goes before its original, which has the better name.
    order.sort_by(|a, b| { let (a, b) = (&rows[*a], &rows[*b]); b.bytes.cmp(&a.bytes).then(b.kind.cmp(&a.kind)).then_with(|| a.path.cmp(&b.path)) });
    let (mut going, mut held) = (HashSet::new(), HashMap::new());
    for i in order {
        let (Some(me), Some(proof)) = (rows[i].stamp.map(|s| s.id), &rows[i].proof) else { continue };
        let needs = proof.needs();
        let stays = if let Some(other) = held.get(&me) {
            format!("stays, because {other} relies on it")
        } else if needs.iter().any(|n| *n == me || going.contains(n)) {
            "stays, because what it relies on can go".into()
        } else {
            going.insert(me);
            let name = rows[i].name();
            needs.into_iter().for_each(|n| { held.entry(n).or_insert_with(|| name.clone()); });
            continue;
        };
        let row = &mut rows[i];
        row.proof = None;
        row.why = if row.why.is_empty() { stays } else { format!("{}; {stays}", row.why) };
    }
}

/// Windows does not tell large letters from small ones.
fn key(name: &OsStr) -> OsString { if cfg!(windows) { name.to_string_lossy().to_lowercase().into() } else { name.to_owned() } }

/// The records of the files in this folder. The browser may have written the folder's name through a link or in other letters.
fn for_folder(records: Records, dir: &Path, list: &[(PathBuf, u64)]) -> HashMap<OsString, Record> {
    let names: HashSet<OsString> = list.iter().filter_map(|(p, _)| Some(key(p.file_name()?))).collect();
    let mut same: HashMap<PathBuf, bool> = HashMap::new();
    let mut out: HashMap<OsString, Record> = HashMap::new();
    for (p, r) in records {
        let (Some(parent), Some(name)) = (p.parent(), p.file_name().map(key)) else { continue };
        // The name first: asking for a folder on a drive that is gone can take long.
        if !names.contains(&name) || !*same.entry(parent.to_owned()).or_insert_with(|| files::real(parent).is_ok_and(|d| d == dir)) {
            continue;
        }
        if out.get(&name).is_none_or(|old| old.ended <= r.ended) {
            out.insert(name, r);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row(name: &str, bytes: u64, id: u64, kind: Kind, proof: Proof) -> Row {
        let stamp = Stamp { bytes, changed: std::time::UNIX_EPOCH, id: FileId::new_inode(1, id) };
        Row { path: name.into(), bytes, kind, why: String::new(), url: String::new(), stamp: Some(stamp), proof: Some(proof) }
    }
    fn copy_of(id: u64) -> Proof { Proof::Copy("kept".into(), FileId::new_inode(1, id)) }
    fn going(rows: &mut [Row]) -> Vec<String> {
        settle(rows);
        rows.iter().filter(|r| r.safe()).map(Row::name).collect()
    }
    #[test]
    fn a_file_that_is_still_online_stays_when_its_copy_goes() {
        let mut rows = [row("a", 5, 1, Kind::Again, Proof::Online), row("a (1)", 5, 2, Kind::Copy, copy_of(1)), row("b", 5, 3, Kind::Again, Proof::Online)];
        assert_eq!(going(&mut rows), ["a (1)", "b"]);
        assert_eq!(rows[0].why, "stays, because a (1) relies on it");
    }
    #[test]
    fn an_archive_stays_when_a_larger_file_in_it_goes() {
        let holds = |ids: &[u64]| {
            let files = ids.iter().map(|id| ("x".into(), Stamp { bytes: 0, changed: std::time::UNIX_EPOCH, id: FileId::new_inode(1, *id) })).collect();
            Proof::Unpacked(Unpacked { folder: ".".into(), files, links: vec![] })
        };
        let mut rows = [row("p.zip", 5, 1, Kind::Unpacked, holds(&[2, 3])), row("loose", 50, 2, Kind::Again, Proof::Online), row("small", 1, 3, Kind::Again, Proof::Online)];
        assert_eq!(going(&mut rows), ["loose", "small"]);
        // The other way round when the archive frees more, and never an archive that counts on itself.
        let mut rows = [row("p.zip", 500, 1, Kind::Unpacked, holds(&[2, 3])), row("loose", 50, 2, Kind::Again, Proof::Online), row("odd.zip", 9, 4, Kind::Unpacked, holds(&[4]))];
        assert_eq!(going(&mut rows), ["p.zip"]);
    }
}
