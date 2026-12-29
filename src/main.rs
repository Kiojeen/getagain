use anyhow::{Context, Result, bail};
use clap::Parser;
use getagain::{archive, check::{self, Answer}, copies, size, source};
use rayon::prelude::*;
use std::{collections::HashMap, fs, io::{self, Write}, os::unix::ffi::OsStrExt, path::{Path, PathBuf}};

/// Which downloads can you delete, because you can get them again?
///
/// Looks at the files directly in the folder. Never deletes anything. Uses the network only with --check.
#[derive(Parser)]
#[command(version)]
struct Args {
    /// Folder to look at [default: ~/Downloads]
    dir: Option<PathBuf>,
    /// Ask each original address whether it still has the same file. Sends no cookies
    #[arg(long)]
    check: bool,
    /// Show every file and its address
    #[arg(long)]
    all: bool,
    /// Print only the files that are safe to delete, separated by zero bytes
    #[arg(long)]
    print0: bool,
}

#[derive(PartialEq, Eq, Hash, Clone, Copy, PartialOrd, Ord)]
enum Kind { Again, Unpacked, Copy, Unchecked, Unproven, Private, Unknown }
impl Kind {
    const ALL: [Kind; 7] = [Kind::Again, Kind::Unpacked, Kind::Copy, Kind::Unchecked, Kind::Unproven, Kind::Private, Kind::Unknown];
    fn safe(self) -> bool { self <= Kind::Copy }
    fn title(self) -> &'static str {
        match self {
            Kind::Again => "Still online, the same file",
            Kind::Unpacked => "Already unpacked, all files are there",
            Kind::Copy => "Exact copy of another download",
            Kind::Unchecked => "Has a source, not checked (use --check)",
            Kind::Unproven => "Has a source, but the same file was not confirmed there",
            Kind::Private => "Private or one-time source, keep it",
            Kind::Unknown => "Source unknown, or changed since the download",
        }
    }
}
struct Row { path: PathBuf, bytes: u64, kind: Kind, why: String, url: String }

fn main() -> Result<()> {
    let a = Args::parse();
    let home = std::env::home_dir().context("no home folder")?;
    let dir = a.dir.clone().unwrap_or_else(|| home.join("Downloads"));
    let dir = dir.canonicalize().with_context(|| format!("cannot open {}", dir.display()))?;
    if !dir.is_dir() {
        bail!("{} is not a folder", dir.display());
    }
    let (mut files, mut folders) = (vec![], 0);
    for e in fs::read_dir(&dir)? {
        let e = e?;
        let kind = e.file_type()?;
        if kind.is_dir() { folders += 1 } else if kind.is_file() { files.push((e.path(), e.metadata()?.len())) }
    }
    files.sort();

    let (records, problems) = source::browsers(&home);
    // The browser may have written the folder's name through a link.
    let records: HashMap<PathBuf, source::Record> = records.into_iter().filter_map(|(p, r)| Some((p.parent()?.canonicalize().ok()?.join(p.file_name()?), r))).collect();
    let spare: HashMap<PathBuf, PathBuf> = copies::find(&files).into_iter().collect();
    let agent = check::agent();
    let judge = |(path, bytes): &(PathBuf, u64)| -> Row {
        let row = |kind, why: String, url: String| Row { path: path.clone(), bytes: *bytes, kind, why, url };
        if let Some(keep) = spare.get(path) {
            return row(Kind::Copy, format!("same as {}", clean(&keep.file_name().unwrap_or_default().to_string_lossy())), String::new());
        }
        if let Some(to) = archive::unpacked(path) {
            return row(Kind::Unpacked, if to == dir { "in this folder".into() } else { format!("in {}/", clean(&to.file_name().unwrap_or_default().to_string_lossy())) }, String::new());
        }
        let changed = fs::metadata(path).and_then(|m| m.modified());
        let noted = records.get(path).cloned();
        let was_noted = noted.is_some();
        let known = noted.filter(|r| changed.as_ref().is_ok_and(|c| source::untouched(r, *bytes, *c)));
        let Some(r) = known.or_else(|| if was_noted { None } else { source::note(path) }) else {
            return row(Kind::Unknown, if was_noted { "changed since the download" } else { "" }.into(), String::new());
        };
        if let Some(why) = source::one_time(&r) {
            return row(Kind::Private, why.into(), r.url);
        }
        if !a.check {
            return row(Kind::Unchecked, String::new(), r.url);
        }
        match check::ask(&agent, &r.url, path) {
            // With no record of when it was saved, a later edit between the compared pieces would go unseen.
            Answer::Same if r.ended.is_none() && *bytes > check::COVERED => row(Kind::Unproven, "it may have been edited since".into(), r.url),
            Answer::Same => row(Kind::Again, String::new(), r.url),
            Answer::Unproven(why) => row(Kind::Unproven, why.into(), r.url),
            Answer::Gone(why) => row(Kind::Unproven, why, r.url),
        }
    };
    let pool = rayon::ThreadPoolBuilder::new().num_threads(6).build()?;
    let mut rows: Vec<Row> = pool.install(|| files.par_iter().map(judge).collect());
    rows.sort_by(|x, y| x.kind.cmp(&y.kind).then(y.bytes.cmp(&x.bytes)));

    let mut out = io::BufWriter::new(io::stdout().lock());
    let done = if a.print0 {
        rows.iter().filter(|r| r.kind.safe()).try_for_each(|r| out.write_all(r.path.as_os_str().as_bytes()).and_then(|_| out.write_all(&[0])))
    } else {
        show(&mut out, &rows, folders, a.all, &dir)
    };
    problems.iter().for_each(|p| eprintln!("could not read {p}"));
    match done.and_then(|_| out.flush()) {
        Err(e) if e.kind() != io::ErrorKind::BrokenPipe => Err(e.into()),
        _ => Ok(()),
    }
}

/// A file name can hold codes that change what the terminal shows.
fn clean(s: &str) -> String {
    s.chars().map(|c| if c.is_control() { '?' } else { c }).collect()
}

fn show(out: &mut impl Write, rows: &[Row], folders: usize, all: bool, dir: &Path) -> io::Result<()> {
    for kind in Kind::ALL {
        let of: Vec<_> = rows.iter().filter(|r| r.kind == kind).collect();
        if of.is_empty() {
            continue;
        }
        writeln!(out, "{}: {} in {} file{}", kind.title(), size(of.iter().map(|r| r.bytes).sum()), of.len(), if of.len() == 1 { "" } else { "s" })?;
        let limit = if all { usize::MAX } else if kind.safe() { 15 } else { 5 };
        for r in of.iter().take(limit) {
            let why = if r.why.is_empty() { String::new() } else { format!("  ({})", clean(&r.why)) };
            writeln!(out, "  {:>8}  {}{why}", size(r.bytes), clean(&r.path.file_name().unwrap_or_default().to_string_lossy()))?;
            if all && !r.url.is_empty() {
                writeln!(out, "            {}", clean(&r.url.chars().take(200).collect::<String>()))?;
            }
        }
        if of.len() > limit {
            writeln!(out, "  … {} more, see --all", of.len() - limit)?;
        }
        writeln!(out)?;
    }
    let safe: u64 = rows.iter().filter(|r| r.kind.safe()).map(|r| r.bytes).sum();
    writeln!(out, "Safe to delete: {}. Nothing was deleted.", size(safe))?;
    if folders > 0 {
        writeln!(out, "{folders} folders in {} were not judged.", clean(&dir.to_string_lossy()))?;
    }
    Ok(())
}
