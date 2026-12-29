//! Where did a file come from? Asks the browsers' own records and the note some programs leave on the file.
use anyhow::{Context, Result};
use rusqlite::{Connection, OpenFlags};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use url::{Host, Url};
#[cfg(windows)]
use std::io::Read;

#[derive(Clone, Debug, PartialEq)]
pub struct Record {
    pub url: String,
    pub size: Option<u64>,
    pub started: Option<SystemTime>,
    pub ended: Option<SystemTime>,
    /// A form was sent to get it, so asking for the address alone gives something else.
    pub plain: bool,
}
pub type Records = HashMap<PathBuf, Record>;

/// The folders that programs keep their data in. Tests name their own.
pub struct Homes {
    pub home: PathBuf,
    /// Used on Windows only: `AppData\Local` and `AppData\Roaming`.
    pub local: PathBuf,
    pub roaming: PathBuf,
}
impl Homes {
    pub fn here() -> Option<Homes> {
        let mut h = Homes::under(&std::env::home_dir()?);
        // The two folders may have been moved away from the home folder.
        for (name, folder) in [("LOCALAPPDATA", &mut h.local), ("APPDATA", &mut h.roaming)] {
            if let Some(p) = std::env::var_os(name).filter(|p| !p.is_empty()) { *folder = p.into() }
        }
        Some(h)
    }
    pub fn under(home: &Path) -> Homes {
        Homes { home: home.to_owned(), local: home.join("AppData/Local"), roaming: home.join("AppData/Roaming") }
    }
}

/// Where browsers keep their records, and how many folders deep to look there.
#[cfg(windows)]
fn places(h: &Homes) -> Vec<(PathBuf, usize)> {
    // These folders hold far too much to search, so only the shapes that browsers use are followed.
    let (mut locals, mut roamings) = (vec![h.local.clone()], vec![h.roaming.clone()]);
    // Browsers from the Microsoft Store have the same two folders inside their own.
    for app in folders(&h.local.join("Packages")) {
        locals.push(app.join("LocalCache/Local"));
        roamings.push(app.join("LocalCache/Roaming"));
    }
    let mut out = vec![];
    for (roots, name) in [(&locals, "User Data"), (&roamings, "Profiles")] {
        for maker in roots.iter().flat_map(|r| folders(r)) {
            // `Vivaldi\User Data`, or `Google\Chrome\User Data`.
            out.push((maker.join(name), 1));
            out.extend(folders(&maker).into_iter().map(|product| (product.join(name), 1)));
        }
    }
    out.extend(roamings.iter().map(|r| (r.join("Opera Software"), 2)));
    out
}
#[cfg(windows)]
fn folders(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir).into_iter().flatten().flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path()).collect()
}
#[cfg(target_os = "macos")]
fn places(h: &Homes) -> Vec<(PathBuf, usize)> { vec![(h.home.join("Library/Application Support"), 3)] }
#[cfg(not(any(windows, target_os = "macos")))]
fn places(h: &Homes) -> Vec<(PathBuf, usize)> {
    [(".config", 4), (".var/app", 6), (".mozilla/firefox", 2), (".zen", 2), (".librewolf", 2), (".local/share", 3)].map(|(p, depth)| (h.home.join(p), depth)).into()
}

/// Reads every browser found in these homes. Problems are returned as text, so one broken file hides nothing.
pub fn browsers(homes: &Homes) -> (Records, Vec<String>) {
    let (mut all, mut problems) = (Records::new(), vec![]);
    let mut files = vec![];
    for (root, depth) in places(homes) {
        find(&root, depth, &mut files);
    }
    files.sort();
    files.dedup();
    for file in files {
        let read = if file.ends_with("places.sqlite") { firefox(&file) } else { chromium(&file) };
        match read {
            Ok(records) => records.into_iter().for_each(|(path, r)| {
                // The latest download to a path is the one lying there now.
                if all.get(&path).is_none_or(|old| old.ended <= r.ended) {
                    all.insert(path, r);
                }
            }),
            Err(e) => problems.push(format!("{}: {e:#}", file.display())),
        }
    }
    (all, problems)
}
fn find(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        let Ok(kind) = e.file_type() else { continue };
        if kind.is_dir() && depth > 0 {
            find(&e.path(), depth - 1, out);
        } else if kind.is_file() && (e.file_name() == "History" || e.file_name() == "places.sqlite") {
            out.push(e.path());
        }
    }
}

/// A running browser keeps its file locked and half its news in a second file, so both are copied first.
fn open_copy(file: &Path) -> Result<(tempfile::TempDir, Connection)> {
    let dir = tempfile::tempdir()?;
    let to = dir.path().join("db");
    fs::copy(file, &to).context("cannot copy")?;
    for end in ["-wal", "-journal"] {
        let side = PathBuf::from(format!("{}{end}", file.display()));
        if side.exists() {
            fs::copy(side, dir.path().join(format!("db{end}")))?;
        }
    }
    let db = Connection::open_with_flags(&to, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    Ok((dir, db))
}

/// Chromium counts microseconds from the year 1601.
fn chromium_time(t: i64) -> Option<SystemTime> {
    let micros = u64::try_from(t - 11_644_473_600_000_000).ok()?;
    Some(UNIX_EPOCH + Duration::from_micros(micros))
}
fn chromium(file: &Path) -> Result<Vec<(PathBuf, Record)>> {
    let (_dir, db) = open_copy(file)?;
    let has = |table: &str| db.table_exists(None, table);
    if !has("downloads")? || !has("downloads_url_chains")? {
        return Ok(vec![]); // another program's file called History
    }
    let mut q = db.prepare(
        "SELECT d.target_path, d.total_bytes, d.start_time, d.end_time, d.http_method, d.received_bytes,
                (SELECT url FROM downloads_url_chains c WHERE c.id = d.id ORDER BY chain_index LIMIT 1)
         FROM downloads d WHERE d.state = 1 AND d.target_path <> '' ORDER BY d.end_time",
    )?;
    let rows = q.query_map([], |r| {
        let (total, got): (i64, i64) = (r.get(1)?, r.get(5)?);
        let method: String = r.get(4)?;
        Ok((
            PathBuf::from(r.get::<_, String>(0)?),
            Record {
                url: r.get::<_, Option<String>>(6)?.unwrap_or_default(),
                size: (total == got || total <= 0).then_some(got).and_then(|n| u64::try_from(n).ok()),
                started: chromium_time(r.get(2)?),
                ended: chromium_time(r.get(3)?),
                plain: method.is_empty() || method == "GET",
            },
        ))
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}
fn firefox(file: &Path) -> Result<Vec<(PathBuf, Record)>> {
    let (_dir, db) = open_copy(file)?;
    let mut q = db.prepare(
        "SELECT p.url, a.content, (SELECT m.content FROM moz_annos m JOIN moz_anno_attributes n ON n.id = m.anno_attribute_id
                                   WHERE m.place_id = a.place_id AND n.name = 'downloads/metaData'), a.dateAdded
         FROM moz_annos a JOIN moz_anno_attributes t ON t.id = a.anno_attribute_id JOIN moz_places p ON p.id = a.place_id
         WHERE t.name = 'downloads/destinationFileURI'",
    )?;
    let rows = q.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?, r.get::<_, i64>(3)?)))?;
    let mut out = vec![];
    for row in rows {
        let (url, target, about, added) = row?;
        let about: serde_json::Value = about.and_then(|a| serde_json::from_str(&a).ok()).unwrap_or_default();
        let Some(path) = Url::parse(&target).ok().and_then(|u| u.to_file_path().ok()) else { continue };
        if about["state"] != 1 {
            continue;
        }
        let ended = about["endTime"].as_u64().map(|ms| UNIX_EPOCH + Duration::from_millis(ms));
        let started = u64::try_from(added).ok().map(|us| UNIX_EPOCH + Duration::from_micros(us)).filter(|s| ended.is_none_or(|e| *s <= e));
        out.push((path, Record { url, size: about["fileSize"].as_u64(), started, ended, plain: true }));
    }
    Ok(out)
}

/// The note that some browsers, `wget --xattr` and `curl --xattr` leave on a file. It has no size or time.
pub fn note(file: &Path) -> Option<Record> { Some(Record { url: noted(file)?, size: None, started: None, ended: None, plain: true }) }

/// Windows keeps it in a second stream of the file, next to the mark that the file came from the internet.
#[cfg(windows)]
fn noted(file: &Path) -> Option<String> {
    let mut stream = file.as_os_str().to_owned();
    stream.push(":Zone.Identifier");
    let mut text = vec![];
    fs::File::open(stream).ok()?.take(1 << 16).read_to_end(&mut text).ok()?;
    // Programs that do not want to tell write "about:internet".
    String::from_utf8_lossy(&text).lines().find_map(|l| l.trim().strip_prefix("HostUrl=")).filter(|u| !u.is_empty() && !u.starts_with("about:")).map(str::to_owned)
}
#[cfg(target_os = "macos")]
fn noted(file: &Path) -> Option<String> {
    xattr::get(file, "com.apple.metadata:kMDItemWhereFroms").ok().flatten().and_then(|l| where_from(&l)).or_else(|| xdg(file))
}
#[cfg(all(unix, not(target_os = "macos")))]
fn noted(file: &Path) -> Option<String> { xdg(file) }
#[cfg(unix)]
fn xdg(file: &Path) -> Option<String> { String::from_utf8(xattr::get(file, "user.xdg.origin.url").ok()??).ok() }
/// A list of the file's own address and the page it was on.
#[cfg(any(target_os = "macos", test))]
fn where_from(list: &[u8]) -> Option<String> { plist::from_bytes::<Vec<String>>(list).ok()?.into_iter().next().filter(|u| !u.is_empty()) }

/// False when the file was changed or replaced after the download, so the source has something else.
pub fn untouched(r: &Record, size: u64, changed: SystemTime) -> bool {
    let slack = Duration::from_secs(120);
    r.size.is_none_or(|s| s == size) && r.ended.is_none_or(|e| changed <= e + slack) && r.started.is_none_or(|s| changed + slack >= s)
}

const PRIVATE: &[&str] = &[
    "mail.google.com", "mail-attachment.googleusercontent.com", "drive.google.com", "docs.google.com", "drive.usercontent.google.com", "photos.google.com",
    "outlook.com", "outlook.live.com", "outlook.office.com", "attachments.office.net", "mail.yahoo.com", "mail.proton.me", "onedrive.live.com", "1drv.ms", "sharepoint.com",
    "icloud.com", "dropbox.com", "dropboxusercontent.com", "whatsapp.com", "whatsapp.net", "telegram.org", "t.me", "discord.com", "discordapp.com", "discordapp.net",
    "messenger.com", "facebook.com", "fbcdn.net", "instagram.com", "cdninstagram.com", "slack.com", "wetransfer.com", "we.tl",
    "claude.ai", "claudeusercontent.com", "chatgpt.com", "openai.com", "oaiusercontent.com",
];
const TICKETS: &[&str] = &["sig", "signature", "token", "expires", "expiry", "policy", "hmac", "hash", "auth", "key", "ex", "st", "se", "verify", "session", "sid", "ticket", "jwt", "code"];

/// Why asking this address again would not work, or would need a login.
pub fn one_time(r: &Record) -> Option<&'static str> {
    let Ok(url) = Url::parse(&r.url) else { return Some("no usable address") };
    match url.scheme() {
        "http" | "https" => {}
        "blob" | "data" => return Some("made inside a web page"),
        _ => return Some("not from the web"),
    }
    if !r.plain {
        return Some("came from a form");
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Some("needs a login");
    }
    match url.host() {
        Some(Host::Domain(d)) => {
            let d = d.to_lowercase();
            if d == "localhost" || d.ends_with(".local") || d.ends_with(".lan") || !d.contains('.') {
                return Some("from your own network");
            }
            if PRIVATE.iter().any(|p| d == *p || d.ends_with(&format!(".{p}"))) {
                return Some("from mail, chat or a private drive");
            }
        }
        Some(Host::Ipv4(ip)) if ip.is_private() || ip.is_loopback() || ip.is_link_local() => return Some("from your own network"),
        Some(Host::Ipv6(ip)) if ip.is_loopback() || ip.is_unique_local() => return Some("from your own network"),
        None => return Some("no usable address"),
        _ => {}
    }
    let ticket = url.query_pairs().any(|(k, _)| {
        let k = k.to_lowercase();
        TICKETS.contains(&k.as_str()) || ["token", "signature", "credential", "expires", "x-amz-", "x-goog-"].iter().any(|t| k.contains(t))
    });
    ticket.then_some("a link that stops working after a while")
}

#[cfg(test)]
#[test]
fn the_note_on_a_mac_is_a_list_with_the_address_first() {
    let list = |v: &[&str]| { let mut b = vec![]; plist::to_writer_binary(&mut b, &v).unwrap(); b };
    assert_eq!(where_from(&list(&["https://x.com/a.dmg", "https://x.com/"])).as_deref(), Some("https://x.com/a.dmg"));
    assert_eq!(where_from(&list(&[])), None);
    assert_eq!(where_from(b"not a list"), None);
}
