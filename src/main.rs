use anyhow::{Context, Result, bail};
use clap::Parser;
use getagain::{BIN, clean, count, judge::{self, Found, Kind, Progress, Row}, remove::{self, Fate}, size, source::Homes};
use std::{io::{self, BufRead, IsTerminal, Write}, path::PathBuf, process::ExitCode};

/// Which downloads can you delete, because you can get them again?
///
/// Looks at the files directly in the folder. Deletes nothing without --delete. Uses the network only with --check.
#[derive(Parser)]
#[command(version)]
struct Args {
    /// Folder to look at [default: your downloads folder]
    dir: Option<PathBuf>,
    /// Ask each original address whether it still has the same file. Sends no cookies
    #[arg(long)]
    check: bool,
    /// Show every file and its address
    #[arg(long)]
    all: bool,
    /// Print only the files that are safe to delete, separated by zero bytes
    #[arg(long, conflicts_with = "delete")]
    print0: bool,
    /// Move the files that are safe to delete to the Recycle Bin or trash, after asking
    #[arg(long)]
    delete: bool,
    /// Do not ask before deleting
    #[arg(long, requires = "delete")]
    yes: bool,
    /// Delete for good, not to the Recycle Bin or trash
    #[arg(long, requires = "delete")]
    permanent: bool,
}

fn main() -> Result<ExitCode> {
    let a = Args::parse();
    if a.delete && !a.yes && !io::stdin().is_terminal() {
        bail!("nobody is there to ask, so nothing was deleted. Use --yes to delete without asking");
    }
    let homes = Homes::here().context("no home folder")?;
    let dir = a.dir.clone().or_else(judge::downloads).context("no downloads folder")?;
    let found = judge::scan(&dir, a.check, &homes, &Progress::default())?;

    let mut out = io::BufWriter::new(io::stdout().lock());
    let done = if a.print0 {
        found.rows.iter().filter(|r| r.safe()).try_for_each(|r| out.write_all(r.path.as_os_str().as_encoded_bytes()).and_then(|_| out.write_all(&[0])))
    } else if a.delete {
        going(&mut out, &found, a.all)
    } else {
        show(&mut out, &found, a.all)
    };
    found.problems.iter().for_each(|p| eprintln!("could not read {p}"));
    match done.and_then(|_| out.flush()) {
        // Without the list on the screen nobody knows what would go.
        Err(e) if a.delete || e.kind() != io::ErrorKind::BrokenPipe => return Err(e.into()),
        _ => {}
    }
    if a.delete { delete(&found, &a, &mut out) } else { Ok(ExitCode::SUCCESS) }
}

fn delete(found: &Found, a: &Args, out: &mut impl Write) -> Result<ExitCode> {
    let rows: Vec<&Row> = found.rows.iter().filter(|r| r.safe()).collect();
    if rows.is_empty() {
        return Ok(ExitCode::SUCCESS);
    }
    let much = format!("{} ({})", count(rows.len()), size(rows.iter().map(|r| r.bytes).sum()));
    let question = if a.permanent { format!("Delete {much} for good? This cannot be undone.") } else { format!("Move {much} to the {BIN}?") };
    if !a.yes && !agreed(&question, &mut io::stdin().lock())? {
        writeln!(out, "Nothing was deleted.")?;
        return Ok(ExitCode::SUCCESS);
    }
    let (mut gone, mut freed) = (0, 0);
    for r in &rows {
        let kept = match remove::remove(r, if a.permanent { remove::for_good } else { remove::to_bin }) {
            Fate::Gone => {
                gone += 1;
                freed += r.bytes;
                continue;
            }
            Fate::Skipped(why) => format!("skipped {}: {why}", r.name()),
            Fate::Failed(why) => format!("could not delete {}: {}", r.name(), clean(&why)),
        };
        eprintln!("{kept}");
    }
    let what = if a.permanent { "Deleted for good".into() } else { format!("Moved to the {BIN}") };
    writeln!(out, "{what}: {}, {}.", count(gone), size(freed))?;
    out.flush()?;
    // A file that was listed and is still there is worth noticing in a script.
    Ok(if gone == rows.len() { ExitCode::SUCCESS } else { ExitCode::FAILURE })
}
/// Anything but a clear yes is a no.
fn agreed(question: &str, input: &mut impl BufRead) -> io::Result<bool> {
    eprint!("{question} [y/N] ");
    let mut line = String::new();
    input.read_line(&mut line)?;
    Ok(["y", "yes"].contains(&line.trim().to_lowercase().as_str()))
}

fn heading(out: &mut impl Write, kind: Kind, of: &[&Row]) -> io::Result<()> {
    let hint = if kind == Kind::Unchecked { " (use --check)" } else { "" };
    writeln!(out, "{}{hint}: {} in {}", kind.title(), size(of.iter().map(|r| r.bytes).sum()), count(of.len()))
}
fn line(out: &mut impl Write, r: &Row, all: bool) -> io::Result<()> {
    let why = if r.why.is_empty() { String::new() } else { format!("  ({})", clean(&r.why)) };
    writeln!(out, "  {:>8}  {}{why}", size(r.bytes), r.name())?;
    if all && !r.url.is_empty() {
        writeln!(out, "            {}", clean(&r.url.chars().take(200).collect::<String>()))?;
    }
    Ok(())
}

/// Every file that --delete would delete, without leaving any out.
fn going(out: &mut impl Write, found: &Found, all: bool) -> io::Result<()> {
    for kind in Kind::ALL {
        let of: Vec<_> = found.rows.iter().filter(|r| r.kind == kind && r.safe()).collect();
        if of.is_empty() {
            continue;
        }
        heading(out, kind, &of)?;
        of.iter().try_for_each(|r| line(out, r, all))?;
        writeln!(out)?;
    }
    if !found.rows.iter().any(Row::safe) {
        writeln!(out, "Nothing here is safe to delete. Nothing was deleted.")?;
    }
    Ok(())
}
fn show(out: &mut impl Write, found: &Found, all: bool) -> io::Result<()> {
    for kind in Kind::ALL {
        let of: Vec<_> = found.rows.iter().filter(|r| r.kind == kind).collect();
        if of.is_empty() {
            continue;
        }
        heading(out, kind, &of)?;
        let limit = if all { usize::MAX } else if kind.safe() { 15 } else { 5 };
        of.iter().take(limit).try_for_each(|r| line(out, r, all))?;
        if of.len() > limit {
            writeln!(out, "  … {} more, see --all", of.len() - limit)?;
        }
        writeln!(out)?;
    }
    let safe: u64 = found.rows.iter().filter(|r| r.safe()).map(|r| r.bytes).sum();
    writeln!(out, "Safe to delete: {}. Nothing was deleted.", size(safe))?;
    if found.folders > 0 {
        writeln!(out, "{} folders in {} were not judged.", found.folders, clean(&found.dir.to_string_lossy()))?;
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn only_a_clear_yes_deletes() {
    for (answer, yes) in [("y\n", true), ("YES\r\n", true), ("n\n", false), ("\n", false), ("", false), ("yep\n", false)] {
        assert_eq!(agreed("?", &mut answer.as_bytes()).unwrap(), yes, "{answer:?}");
    }
}
