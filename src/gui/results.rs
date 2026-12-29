//! What the window shows and what is chosen in it. Knows nothing about the window, so it can be tested alone.
use crate::{Line, Part};
use getagain::{BIN, clean, count, judge::{Found, Kind, Row}, remove::Fate, size};
use std::{collections::{HashMap, HashSet}, path::{Path, PathBuf}};

pub struct Results {
    found: Found,
    chosen: HashSet<PathBuf>,
    /// The kind whose files are listed.
    shown: Kind,
    /// Files that were to be deleted and are still there, with the reason.
    stayed: HashMap<PathBuf, String>,
    gone: (usize, u64),
}
fn much(rows: &[&Row]) -> String { size(rows.iter().map(|r| r.bytes).sum()) }

/// A short name for the bar, and a sentence for the list.
fn words(kind: Kind) -> (&'static str, &'static str) {
    match kind {
        Kind::Again => ("Still online", "The original address still gives the same file."),
        Kind::Unpacked => ("Unpacked", "Every file in these archives lies unpacked next to them, unchanged."),
        Kind::Copy => ("Copies", "The same file is here under another name. One of each stays."),
        Kind::Unchecked => ("Not checked", "These have a public address, but nobody asked yet whether it still has the file."),
        Kind::Unproven => ("Not confirmed", "These have a public address, but it did not prove to have the same file."),
        Kind::Private => ("Private", "From mail, chat, a private drive or a link that expires. Keep these."),
        Kind::Unknown => ("Unknown", "Nothing says where these came from, or they changed since the download. Keep these."),
    }
}

impl Results {
    pub fn new(found: Found) -> Self {
        let mut r = Results { found, chosen: HashSet::new(), shown: Kind::Unknown, stayed: HashMap::new(), gone: (0, 0) };
        r.show_best();
        r
    }
    /// Starts with what frees the most.
    fn show_best(&mut self) {
        let best = |safe: bool| self.kinds().into_iter().filter(|k| k.safe() == safe).max_by_key(|k| self.of(*k).iter().map(|r| r.bytes).sum::<u64>());
        self.shown = best(true).or(best(false)).unwrap_or(Kind::Unknown);
    }
    fn of(&self, kind: Kind) -> Vec<&Row> { self.found.rows.iter().filter(|r| r.kind == kind).collect() }
    fn kinds(&self) -> Vec<Kind> { Kind::ALL.into_iter().filter(|k| self.found.rows.iter().any(|r| r.kind == *k)).collect() }

    /// The bar, and which part of it is listed.
    pub fn parts(&self) -> (Vec<Part>, usize) {
        let kinds = self.kinds();
        let shares = shares(&kinds.iter().map(|k| self.of(*k).iter().map(|r| r.bytes).sum()).collect::<Vec<_>>());
        let mut from = 0.0;
        let parts = kinds.iter().zip(shares).map(|(kind, share)| {
            let of = self.of(*kind);
            let (name, about) = words(*kind);
            from += share;
            Part { name: name.into(), size: format!("{} · {}", much(&of), of.len()).into(), about: about.into(), safe: kind.safe(), tone: *kind as i32, from: from - share, share }
        }).collect();
        (parts, kinds.iter().position(|k| *k == self.shown).unwrap_or(0))
    }
    pub fn lines(&self) -> Vec<Line> {
        self.of(self.shown).into_iter().map(|r| {
            let stayed = self.stayed.get(&r.path);
            let detail = stayed.cloned().unwrap_or_else(|| [r.why.as_str(), r.url.as_str()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("  ·  "));
            Line {
                title: r.name().into(),
                // An address can be as long as a whole page.
                detail: clean(&detail.chars().take(300).collect::<String>()).into(),
                size: size(r.bytes).into(),
                safe: r.safe(),
                chosen: self.chosen.contains(&r.path),
                failed: stayed.is_some(),
            }
        }).collect()
    }
    pub fn show(&mut self, part: usize) {
        if let Some(k) = self.kinds().get(part) { self.shown = *k }
    }
    /// Would asking the addresses change anything here?
    pub fn about_network(&self) -> bool { [Kind::Again, Kind::Unchecked, Kind::Unproven].contains(&self.shown) }

    pub fn chosen(&self) -> Vec<&Row> { self.found.rows.iter().filter(|r| self.chosen.contains(&r.path)).collect() }
    /// Chooses or leaves one of the listed files. Files that are not safe cannot be chosen.
    pub fn choose(&mut self, line: usize) {
        let Some(p) = self.of(self.shown).get(line).filter(|r| r.safe()).map(|r| r.path.clone()) else { return };
        if !self.chosen.remove(&p) { self.chosen.insert(p); }
    }
    fn listed_safe(&self) -> Vec<PathBuf> { self.of(self.shown).into_iter().filter(|r| r.safe()).map(|r| r.path.clone()).collect() }
    /// Chooses everything safe that is listed, or leaves it when it was all chosen.
    pub fn choose_all(&mut self) {
        let of = self.listed_safe();
        if self.listed_chosen().0 { self.chosen.retain(|p| !of.contains(p)) } else { self.chosen.extend(of) }
    }
    pub fn choose_none(&mut self) { self.chosen.clear() }
    /// Is all of the listed chosen, or only some?
    pub fn listed_chosen(&self) -> (bool, bool) {
        let of = self.listed_safe();
        let n = of.iter().filter(|p| self.chosen.contains(*p)).count();
        (n > 0 && n == of.len(), n > 0 && n < of.len())
    }

    /// A new round of deleting: what happened in the last one is no longer news.
    pub fn begin(&mut self) {
        self.stayed.clear();
        self.gone = (0, 0);
    }
    /// Called for each chosen file, once its fate is known.
    pub fn settle(&mut self, path: &Path, fate: Fate) {
        self.chosen.remove(path);
        let Some(i) = self.found.rows.iter().position(|r| r.path == path) else { return };
        let why = match fate {
            Fate::Gone => {
                self.gone = (self.gone.0 + 1, self.gone.1 + self.found.rows.remove(i).bytes);
                if !self.kinds().contains(&self.shown) { self.show_best() }
                return;
            }
            Fate::Skipped(why) => format!("Skipped: {why}"),
            Fate::Failed(why) => format!("Not moved: {why}"),
        };
        self.stayed.insert(path.to_owned(), why);
        // The first reason must not be hidden in another list.
        if self.stayed.len() == 1 { self.shown = self.found.rows[i].kind }
    }

    pub fn headline(&self) -> String {
        let safe: Vec<_> = self.found.rows.iter().filter(|r| r.safe()).collect();
        if self.found.rows.is_empty() { "No files here".into() } else if safe.is_empty() { "Nothing can go".into() } else { format!("{} can go", much(&safe)) }
    }
    /// What the last deletion did, and whether something went wrong.
    pub fn news(&self) -> (String, bool) {
        let stayed = match self.stayed.len() {
            0 => "",
            1 => " 1 file stayed, for the reason below it.",
            n => &format!(" {n} files stayed, for the reasons below them."),
        };
        let news = match self.gone.0 {
            0 if stayed.is_empty() => String::new(),
            0 => format!("Nothing was moved.{stayed}"),
            n => format!("Moved {}, {}, to the {BIN}.{stayed}", count(n), size(self.gone.1)),
        };
        (news, !stayed.is_empty())
    }
    pub fn note(&self) -> String {
        let mut out = count(self.found.rows.len());
        match self.found.folders {
            0 => {}
            1 => out += ", 1 folder not judged",
            n => out += &format!(", {n} folders not judged"),
        }
        match self.found.problems.len() {
            0 => {}
            1 => out += ", 1 browser could not be read",
            n => out += &format!(", {n} browsers could not be read"),
        }
        out
    }
    pub fn chosen_text(&self) -> String {
        let of = self.chosen();
        format!("{}, {}", count(of.len()), much(&of))
    }
    pub fn folder(&self) -> String { clean(&self.found.dir.to_string_lossy()) }
}

/// Divides the bar by size, but keeps every part wide enough to hit.
pub fn shares(sizes: &[u64]) -> Vec<f32> {
    const LEAST: f64 = 0.03;
    let mut small = vec![false; sizes.len()];
    loop {
        let room = 1.0 - LEAST * small.iter().filter(|s| **s).count() as f64;
        let total: f64 = sizes.iter().zip(&small).filter(|(_, small)| !**small).map(|(n, _)| *n as f64).sum();
        let share = |i: usize| if small[i] { LEAST } else if total > 0.0 { room * sizes[i] as f64 / total } else { room / sizes.len() as f64 };
        // Giving one part more room can push another below the least.
        match (0..sizes.len()).find(|i| !small[*i] && share(*i) < LEAST) {
            Some(i) => small[i] = true,
            None => return (0..sizes.len()).map(|i| share(i) as f32).collect(),
        }
    }
}
