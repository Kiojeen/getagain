use getagain::{archive::{self, Unpacked}, check::{Answer, agent, ask}, copies, files::fine_on_windows, judge::{self, Found, Kind, Progress, Row}, remove::{self, Fate}, source::{self, Homes, Record, one_time, untouched}};
use rusqlite::Connection;
use std::{collections::BTreeSet, fs::{self, File}, io::{BufRead, BufReader, Read, Write}, net::TcpListener, path::{Path, PathBuf}, process::Command, sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}}, thread, time::{Duration, SystemTime, UNIX_EPOCH}};
use tempfile::tempdir;

fn put(p: &Path, data: &[u8]) {
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, data).unwrap();
}
fn micros(t: SystemTime) -> i64 { t.duration_since(UNIX_EPOCH).unwrap().as_micros() as i64 + 11_644_473_600_000_000 }
/// Where each system's browsers keep their records, below the home folder.
const CHROMIUM: &str = if cfg!(windows) { "AppData/Local/Chromium/User Data" } else if cfg!(target_os = "macos") { "Library/Application Support/Chromium" } else { ".config/chromium" };
const FIREFOX: &str = if cfg!(windows) { "AppData/Roaming/Mozilla/Firefox/Profiles" } else if cfg!(target_os = "macos") { "Library/Application Support/Firefox/Profiles" } else { ".mozilla/firefox" };
/// The parts of Chromium's table that are read.
fn chromium(home: &Path, rows: &[(&Path, &str, u64, &str)]) {
    let f = home.join(CHROMIUM).join("Default/History");
    fs::create_dir_all(f.parent().unwrap()).unwrap();
    let db = Connection::open(f).unwrap();
    db.execute_batch("CREATE TABLE downloads(id INTEGER PRIMARY KEY, target_path TEXT, start_time INT, end_time INT, received_bytes INT, total_bytes INT, state INT, http_method TEXT);
        CREATE TABLE downloads_url_chains(id INT, chain_index INT, url TEXT);").unwrap();
    let now = micros(SystemTime::now());
    for (i, (path, url, size, method)) in rows.iter().enumerate() {
        db.execute("INSERT INTO downloads VALUES(?1,?2,?3,?4,?5,?5,1,?6)", (i as i64, path.to_str().unwrap(), now - 5_000_000, now, *size as i64, method)).unwrap();
        db.execute("INSERT INTO downloads_url_chains VALUES(?1,0,?2),(?1,1,'https://cdn.example/redirected?token=1')", (i as i64, url)).unwrap();
    }
}
fn unpacked(p: &Path) -> Option<PathBuf> { archive::unpacked(p, &AtomicBool::new(false)).map(|u: Unpacked| u.folder) }
/// A link to a folder. On Windows a junction, which needs no special right.
fn link_folder(to: &Path, at: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(to, at).unwrap();
    #[cfg(windows)]
    assert!(Command::new("cmd").args(["/c", "mklink", "/J"]).args([at, to]).output().unwrap().status.success());
}
fn zipped(to: &Path, files: &[(&str, &str)]) {
    fs::create_dir_all(to.parent().unwrap()).unwrap();
    let mut z = zip::ZipWriter::new(File::create(to).unwrap());
    for (n, data) in files { z.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap(); z.write_all(data.as_bytes()).unwrap(); }
    z.finish().unwrap();
}
/// Judges a folder without any browser of this computer.
fn scan(home: &Path, online: bool) -> Found { judge::scan(&home.join("Downloads"), online, &Homes::under(home), &Progress::default()).unwrap() }
fn row<'a>(f: &'a Found, name: &str) -> &'a Row { f.rows.iter().find(|r| r.name() == name).unwrap() }
fn safe_names(f: &Found) -> BTreeSet<String> { f.rows.iter().filter(|r| r.safe()).map(Row::name).collect() }
fn names(n: &[&str]) -> BTreeSet<String> { n.iter().map(|n| n.to_string()).collect() }
fn record(url: &str) -> Record { Record { url: url.into(), size: None, started: None, ended: None, plain: true } }

/// A small web server. `/whole` ignores ranges, `/moved` redirects, `/edited` serves other bytes of the same size.
fn server(data: Vec<u8>) -> (String, Arc<Mutex<Vec<String>>>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(vec![]));
    let log = seen.clone();
    thread::spawn(move || for s in l.incoming() {
        let mut s = s.unwrap();
        let mut head = vec![];
        for line in BufReader::new(s.try_clone().unwrap()).lines() { let line = line.unwrap(); if line.is_empty() { break } head.push(line); }
        log.lock().unwrap().push(head.join("\n"));
        let path = head[0].split(' ').nth(1).unwrap().to_owned();
        let mut body = data.clone();
        let mid = body.len() / 2;
        if path == "/edited" { body[mid] ^= 1 }
        if path == "/end" { *body.last_mut().unwrap() ^= 1 }
        if path == "/longer" { body.push(0) }
        let range = head.iter().find_map(|h| h.to_lowercase().strip_prefix("range: bytes=").map(str::to_owned));
        let answer = match (path.as_str(), range) {
            ("/gone", _) => b"HTTP/1.1 404 No\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
            ("/login", _) => b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nlogin".to_vec(),
            ("/moved", _) => b"HTTP/1.1 302 F\r\nLocation: /file\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
            ("/whole", _) | (_, None) => [format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).into_bytes(), body].concat(),
            (_, Some(r)) => {
                let (a, b) = r.split_once('-').unwrap();
                let (a, b): (usize, usize) = (a.parse().unwrap(), b.parse().unwrap());
                [format!("HTTP/1.1 206 P\r\nContent-Range: bytes {a}-{b}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len(), b - a + 1).into_bytes(), body[a..=b].to_vec()].concat()
            }
        };
        let _ = s.write_all(&answer);
    });
    (base, seen)
}

#[test]
fn only_the_same_bytes_count_as_still_online() {
    let t = tempdir().unwrap();
    let data: Vec<u8> = (0..500_000u32).flat_map(|n| n.to_le_bytes()).collect();
    let f = t.path().join("f");
    put(&f, &data);
    let (base, seen) = server(data);
    let a = agent();
    let go = |p: &str| ask(&a, &format!("{base}{p}"), &f);
    assert_eq!(go("/file"), Answer::Same);
    assert_eq!(go("/moved"), Answer::Same);
    for p in ["/edited", "/end", "/longer", "/whole", "/login"] { assert!(matches!(go(p), Answer::Unproven(_)), "{p}"); }
    assert!(matches!(go("/gone"), Answer::Gone(_)));
    assert!(matches!(ask(&a, "http://127.0.0.1:1/x", &f), Answer::Gone(_)));
    let sent = seen.lock().unwrap().join("\n").to_lowercase();
    assert!(!sent.contains("cookie") && !sent.contains("referer") && !sent.contains("authorization"));
    // A small file is compared whole even when the site sends no pieces.
    let small = t.path().join("s");
    put(&small, b"hello");
    let (base, _) = server(b"hello".to_vec());
    assert_eq!(ask(&a, &format!("{base}/whole"), &small), Answer::Same);
}
#[test]
fn private_and_one_time_links() {
    for u in ["blob:https://web.whatsapp.com/1", "data:text/plain,x", "https://mail.google.com/x", "https://x.fbcdn.net/a.jpg", "https://a.s3.amazonaws.com/x?X-Amz-Signature=1", "https://h.com/f?token=1",
        "https://cdn.discordapp.com/a?ex=1&hm=2", "http://192.168.1.2/x", "http://localhost:80/", "https://me:pw@h.com/x", "file:///x", ""] { assert!(one_time(&record(u)).is_some(), "{u}"); }
    for u in ["https://github.com/a/b/releases/download/v1/x.zip", "https://example.com/f?id=3", "https://notdropbox.com/x"] { assert_eq!(one_time(&record(u)), None, "{u}"); }
    assert!(one_time(&Record { plain: false, ..record("https://example.com/f") }).is_some());
}
#[test]
fn a_changed_file_is_not_the_download() {
    let t = UNIX_EPOCH + Duration::from_secs(1_000_000);
    let r = Record { size: Some(5), started: Some(t), ended: Some(t + Duration::from_secs(60)), ..record("https://x.com") };
    assert!(untouched(&r, 5, t + Duration::from_secs(61)));
    assert!(!untouched(&r, 6, t + Duration::from_secs(61)));
    assert!(!untouched(&r, 5, t + Duration::from_secs(600)));
    assert!(!untouched(&r, 5, t - Duration::from_secs(9999)));
}
#[test]
fn one_copy_always_stays() {
    let t = tempdir().unwrap();
    let files: Vec<(PathBuf, u64)> = [("a (1).pdf", "same"), ("a.pdf", "same"), ("a (2).pdf", "same"), ("b.pdf", "diff"), ("empty", ""), ("empty2", "")].iter().map(|(n, d)| {
        let p = t.path().join(n);
        put(&p, d.as_bytes());
        (p, d.len() as u64)
    }).collect();
    let mut files = files;
    fs::hard_link(t.path().join("b.pdf"), t.path().join("c.pdf")).unwrap();
    files.push((t.path().join("c.pdf"), 4));
    let found = copies::find(&files, &AtomicBool::new(false));
    assert_eq!(found.len(), 2);
    assert!(found.iter().all(|(p, keep)| keep.ends_with("a.pdf") && !p.ends_with("a.pdf")));
}
#[test]
fn unpacked_means_every_file_is_there_and_unchanged() {
    let t = tempdir().unwrap();
    let d = t.path();
    for end in ["zip", "tar", "tar.gz"] {
        let src = d.join(format!("src-{end}"));
        put(&src.join("in/one.txt"), b"one");
        put(&src.join("in/two.txt"), b"two");
        let arc = d.join(format!("p-{end}.{end}"));
        let own = d.join(format!("p-{end}"));
        match end {
            "zip" => {
                zipped(&arc, &[("in/one.txt", "one"), ("in/two.txt", "two")]);
            }
            "tar" => { let mut b = tar::Builder::new(File::create(&arc).unwrap()); b.append_dir_all("in", src.join("in")).unwrap(); b.finish().unwrap(); }
            _ => { let mut b = tar::Builder::new(flate2::write::GzEncoder::new(File::create(&arc).unwrap(), Default::default())); b.append_dir_all("in", src.join("in")).unwrap(); b.into_inner().unwrap().finish().unwrap(); }
        }
        assert_eq!(unpacked(&arc), None, "{end}");
        put(&own.join("in/one.txt"), b"one");
        assert_eq!(unpacked(&arc), None, "{end}: half");
        put(&own.join("in/two.txt"), b"TWO");
        assert_eq!(unpacked(&arc), None, "{end}: edited");
        put(&own.join("in/two.txt"), b"two");
        assert_eq!(unpacked(&arc), Some(own.clone()), "{end}");
        // The folder is only a link to elsewhere.
        fs::rename(own.join("in"), d.join(format!("away-{end}"))).unwrap();
        link_folder(&d.join(format!("away-{end}")), &own.join("in"));
        assert_eq!(unpacked(&arc), None, "{end}: link");
        // Cut off in the middle.
        let half = fs::read(&arc).unwrap();
        fs::write(&arc, &half[..half.len() / 3]).unwrap();
        assert_eq!(unpacked(&arc), None, "{end}: broken");
    }
}
#[test]
fn reads_firefox_and_the_newest_record() {
    let t = tempdir().unwrap();
    let f = t.path().join(FIREFOX).join("x.default/places.sqlite");
    fs::create_dir_all(f.parent().unwrap()).unwrap();
    let db = Connection::open(&f).unwrap();
    db.execute_batch(&r#"CREATE TABLE moz_places(id INTEGER PRIMARY KEY, url TEXT); CREATE TABLE moz_anno_attributes(id INTEGER PRIMARY KEY, name TEXT);
        CREATE TABLE moz_annos(id INTEGER PRIMARY KEY, place_id INT, anno_attribute_id INT, content TEXT, dateAdded INT);
        INSERT INTO moz_places VALUES(1,'https://x.com/a%20b.zip'),(2,'https://x.com/failed');
        INSERT INTO moz_anno_attributes VALUES(1,'downloads/destinationFileURI'),(2,'downloads/metaData');
        INSERT INTO moz_annos VALUES(1,1,1,'file:///ROOTd/a%20b.zip',5000000),(2,1,2,'{"state":1,"endTime":9000,"fileSize":7}',0),
            (3,2,1,'file:///ROOTd/failed',0),(4,2,2,'{"state":2,"endTime":9000}',0);"#.replace("ROOT", if cfg!(windows) { "C:/" } else { "" })).unwrap();
    let old = Path::new(if cfg!(windows) { r"C:\d\a b.zip" } else { "/d/a b.zip" });
    chromium(t.path(), &[(old, "https://newer.example/a", 7, "GET")]);
    let (all, problems) = source::browsers(&Homes::under(t.path()));
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!((all.len(), all[old].url.as_str()), (1, "https://newer.example/a"));
    fs::remove_dir_all(t.path().join(CHROMIUM)).unwrap();
    let (all, _) = source::browsers(&Homes::under(t.path()));
    assert_eq!((all[old].url.as_str(), all[old].size), ("https://x.com/a%20b.zip", Some(7)));
}
/// The program itself, kept away from the browsers and the downloads folder of this computer.
fn program(home: &Path, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_getagain"));
    c.arg(home.join("Downloads")).args(args).stdin(std::process::Stdio::null());
    c.env("HOME", home).env("USERPROFILE", home).env("LOCALAPPDATA", home.join("AppData/Local")).env("APPDATA", home.join("AppData/Roaming")).env_remove("XDG_CONFIG_HOME");
    c
}
#[test]
fn the_program_lists_only_what_is_safe_and_deletes_nothing() {
    let t = tempdir().unwrap();
    let home = t.path().canonicalize().unwrap();
    let d = home.join("Downloads");
    for (n, data) in [("site.bin", "12345"), ("chat.jpg", "chat!"), ("form.csv", "form!"), ("changed.txt", "longer now"), ("mystery", "?"), ("x.pdf", "copy"), ("x (1).pdf", "copy")] { put(&d.join(n), data.as_bytes()); }
    fs::create_dir(d.join("folder")).unwrap();
    chromium(&home, &[(&d.join("site.bin"), "https://example.invalid/site.bin", 5, "GET"), (&d.join("chat.jpg"), "blob:https://web.whatsapp.com/1", 5, "GET"), (&d.join("form.csv"), "https://example.invalid/f", 5, "POST"), (&d.join("changed.txt"), "https://example.invalid/c", 5, "GET")]);
    let history = home.join(CHROMIUM).join("Default/History");
    let before = fs::read(&history).unwrap();
    let run = |args: &[&str]| { let o = program(&home, args).output().unwrap(); assert!(o.status.success()); o.stdout };
    let safe = |args: &[&str]| run(args).split(|b| *b == 0).filter(|p| !p.is_empty()).map(|p| Path::new(std::str::from_utf8(p).unwrap()).file_name().unwrap().to_str().unwrap().to_owned()).collect::<BTreeSet<_>>();
    assert_eq!(safe(&["--print0"]), names(&["x (1).pdf"]));
    // The address does not exist, so asking must not make it safe.
    assert_eq!(safe(&["--print0", "--check"]), names(&["x (1).pdf"]));
    let text = String::from_utf8(run(&["--all"])).unwrap();
    let section = |name: &str| text.split("\n\n").find(|s| s.contains(name)).unwrap().lines().next().unwrap().to_owned();
    assert!(section("site.bin").starts_with("Has a source, not checked (use --check)"), "{text}");
    assert!(section("chat.jpg").starts_with("Private") && section("form.csv").starts_with("Private"));
    assert!(section("changed.txt").starts_with("Source unknown") && section("mystery").starts_with("Source unknown"));
    assert_eq!(fs::read_dir(&d).unwrap().count(), 8);
    let mut after = vec![];
    File::open(&history).unwrap().read_to_end(&mut after).unwrap();
    assert_eq!(before, after);
}
#[test]
fn the_program_deletes_only_when_told_and_only_what_is_safe() {
    let t = tempdir().unwrap();
    let d = t.path().join("Downloads");
    for (n, data) in [("mystery", "?"), ("x.pdf", "copy"), ("x (1).pdf", "copy"), ("تقرير.pdf", "arabic"), ("تقرير (1).pdf", "arabic")] { put(&d.join(n), data.as_bytes()); }
    let left = || fs::read_dir(&d).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect::<BTreeSet<_>>();
    let all = left();
    // Nobody can answer the question, or the flags make no sense together.
    for args in [&["--delete"][..], &["--delete", "--permanent"], &["--yes"], &["--permanent"], &["--delete", "--yes", "--print0"]] {
        let o = program(t.path(), args).output().unwrap();
        assert!(!o.status.success() && left() == all, "{args:?}");
    }
    let o = program(t.path(), &["--delete", "--yes", "--permanent"]).output().unwrap();
    assert!(o.status.success(), "{o:?}");
    assert_eq!(left(), names(&["mystery", "x.pdf", "تقرير.pdf"]));
    assert!(String::from_utf8(o.stdout).unwrap().contains("Deleted for good: 2 files"));
}
#[cfg(windows)]
#[test]
fn a_file_that_cannot_be_deleted_is_reported_and_fails_the_program() {
    use std::os::windows::fs::OpenOptionsExt;
    let t = tempdir().unwrap();
    for n in ["a.pdf", "a (1).pdf", "a (2).pdf"] { put(&t.path().join("Downloads").join(n), b"copy"); }
    let busy = t.path().join("Downloads/a (1).pdf");
    // Others may read it, not delete it.
    let _open = fs::OpenOptions::new().read(true).share_mode(1).open(&busy).unwrap();
    let o = program(t.path(), &["--delete", "--yes", "--permanent"]).output().unwrap();
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8(o.stderr).unwrap().contains("could not delete a (1).pdf"));
    assert!(busy.exists() && !t.path().join("Downloads/a (2).pdf").exists());
}

#[test]
fn a_copy_and_its_original_never_go_together() {
    let t = tempdir().unwrap();
    let d = t.path().join("Downloads");
    for n in ["a.bin", "a (1).bin", "a (2).bin", "alone.bin"] { put(&d.join(n), b"same bytes"); }
    put(&d.join("alone.bin"), b"other");
    // The original is also in an archive that is unpacked, and that archive has a copy too.
    zipped(&d.join("p.zip"), &[("a.bin", "same bytes")]);
    fs::copy(d.join("p.zip"), d.join("p (1).zip")).unwrap();
    let f = scan(t.path(), false);
    assert_eq!(safe_names(&f), names(&["a (1).bin", "a (2).bin", "p (1).zip"]));
    // The archive is unpacked, but its copy counts on it.
    assert!(row(&f, "p.zip").kind == Kind::Unpacked && row(&f, "p.zip").why.contains("stays"), "{f:?}");
}
#[test]
fn an_archive_and_its_loose_files_never_go_together() {
    let t = tempdir().unwrap();
    let d = t.path().join("Downloads");
    zipped(&d.join("p.zip"), &[("one.txt", "one"), ("two (1).txt", "two")]);
    // Here the loose file is itself a spare copy, so either the archive or the copy can go, not both.
    for (n, data) in [("one.txt", "one"), ("two (1).txt", "two"), ("two.txt", "two")] { put(&d.join(n), data.as_bytes()); }
    let f = scan(t.path(), false);
    assert_eq!(safe_names(&f), names(&["p.zip"]));
    assert!(row(&f, "two (1).txt").kind == Kind::Copy && row(&f, "two (1).txt").why.contains("p.zip relies on it"));
}
#[test]
fn only_safe_files_reach_the_remover() {
    let t = tempdir().unwrap();
    let d = t.path().join("Downloads");
    for (n, data) in [("mystery", "?"), ("x.pdf", "copy"), ("x (1).pdf", "copy")] { put(&d.join(n), data.as_bytes()); }
    let f = scan(t.path(), false);
    let mut forged = row(&f, "mystery").clone();
    forged.kind = Kind::Copy;
    for r in [row(&f, "mystery"), row(&f, "x.pdf"), &forged] { assert!(matches!(remove::remove(r, |_| panic!("tried")), Fate::Skipped(_))); }
    // A remover that fails, or only says that it worked, leaves the file reported and there.
    let x = row(&f, "x (1).pdf");
    assert_eq!(remove::remove(x, |_| anyhow::bail!("bin is full")), Fate::Failed("bin is full".into()));
    assert!(matches!(remove::remove(x, |_| Ok(())), Fate::Failed(_)) && x.path.exists());
    assert_eq!(remove::remove(x, remove::for_good), Fate::Gone);
    assert!(!x.path.exists() && d.join("x.pdf").exists());
}
#[test]
fn a_file_that_changed_after_the_judgement_stays() {
    let t = tempdir().unwrap();
    let d = t.path().join("Downloads");
    let (file, keep, folder) = (d.join("x (1).pdf"), d.join("x.pdf"), d.join("p/one.txt"));
    let later = SystemTime::now() + Duration::from_secs(5);
    let touch = |p: &Path| File::options().write(true).open(p).unwrap().set_modified(later).unwrap();
    let away = t.path().join("away");
    type Change<'a> = &'a dyn Fn();
    let changes: [(&str, &str, Change); 11] = [
        ("x (1).pdf", "gone", &|| fs::remove_file(&file).unwrap()),
        ("x (1).pdf", "other size", &|| fs::write(&file, "longer now").unwrap()),
        ("x (1).pdf", "other time", &|| touch(&file)),
        ("x (1).pdf", "a folder now", &|| { fs::remove_file(&file).unwrap(); fs::create_dir(&file).unwrap() }),
        ("x (1).pdf", "another file", &|| { let time = fs::metadata(&file).unwrap().modified().unwrap(); fs::rename(&file, &away).unwrap(); fs::write(&file, "copy").unwrap(); File::options().write(true).open(&file).unwrap().set_modified(time).unwrap() }),
        ("x (1).pdf", "no original", &|| fs::remove_file(&keep).unwrap()),
        ("x (1).pdf", "original edited", &|| fs::write(&keep, "COPY").unwrap()),
        ("x (1).pdf", "original is the same file", &|| { fs::remove_file(&keep).unwrap(); fs::hard_link(&file, &keep).unwrap() }),
        ("p.zip", "unpacked file gone", &|| fs::remove_file(&folder).unwrap()),
        ("p.zip", "unpacked file edited", &|| touch(&folder)),
        ("p.zip", "unpacked folder is a link", &|| { let there = t.path().join("there"); fs::create_dir_all(&there).unwrap(); fs::write(there.join("one.txt"), "one").unwrap(); fs::remove_dir_all(d.join("p")).unwrap(); link_folder(&there, &d.join("p")) }),
    ];
    for (name, what, change) in changes {
        let _ = fs::remove_dir_all(&d);
        for p in [&file, &keep] { put(p, b"copy"); }
        put(&folder, b"one");
        zipped(&d.join("p.zip"), &[("one.txt", "one")]);
        let f = scan(t.path(), false);
        assert_eq!(safe_names(&f), names(&["p.zip", "x (1).pdf"]));
        change();
        assert!(matches!(remove::remove(row(&f, name), |_| panic!("tried")), Fate::Skipped(_)), "{what}");
    }
}
#[test]
fn an_address_on_this_computer_is_never_asked() {
    let t = tempdir().unwrap();
    let d = t.path().join("Downloads");
    let (base, seen) = server(b"hello".to_vec());
    put(&d.join("a.bin"), b"hello");
    chromium(t.path(), &[(&d.join("a.bin"), &format!("{base}/file"), 5, "GET")]);
    let f = scan(t.path(), true);
    assert_eq!(row(&f, "a.bin").kind, Kind::Private);
    assert!(safe_names(&f).is_empty() && seen.lock().unwrap().is_empty());
}
#[test]
fn a_stopped_search_gives_nothing() {
    let t = tempdir().unwrap();
    for n in ["x.pdf", "x (1).pdf"] { put(&t.path().join("Downloads").join(n), b"copy"); }
    let p = Progress::default();
    p.stop.store(true, Ordering::Relaxed);
    assert!(judge::scan(&t.path().join("Downloads"), true, &Homes::under(t.path()), &p).is_err());
}
#[test]
fn names_in_an_archive_must_be_plain_on_windows() {
    for n in ["nul", "NUL.txt", "com1", "COM¹.log", "lpt9.tar", "aux .c", "a.", "a ", "a:b", "a.txt:stream", r"a\b", "C:", "a?", "a\n", "", "conin$"] { assert!(!fine_on_windows(n), "{n:?}"); }
    for n in ["a.txt", "null", "com10", "console", "تقرير المبيعات.pdf", ".hidden", "a b", "common.log"] { assert!(fine_on_windows(n), "{n:?}"); }
    let t = tempdir().unwrap();
    let d = t.path().join("in");
    put(&d.join("one.txt"), b"one");
    put(&t.path().join("out.txt"), b"one");
    // Each of these would reach a file with the right bytes, but not a plain one inside the folder.
    let absolute = t.path().join("out.txt").to_str().unwrap().to_owned();
    let mut bad = vec!["../out.txt", absolute.as_str()];
    if cfg!(windows) { bad.extend([r"..\out.txt", "one.txt.", "one.txt::$DATA", "one.txt "]); }
    for n in bad {
        let arc = d.join("p.zip");
        zipped(&arc, &[(n, "one")]);
        assert_eq!(unpacked(&arc), None, "{n:?}");
    }
}
#[cfg(windows)]
#[test]
fn records_match_in_other_letters_and_through_a_link() {
    let t = tempdir().unwrap();
    let d = t.path().join("Downloads");
    for n in ["Big File.ZIP", "linked.bin"] { put(&d.join(n), &n.as_bytes()[..5]); }
    link_folder(&d, &t.path().join("moved"));
    let loud = PathBuf::from(d.join("big file.zip").to_str().unwrap().to_uppercase());
    chromium(t.path(), &[(&loud, "https://example.com/a", 5, "GET"), (&t.path().join("moved/linked.bin"), "https://example.com/b", 5, "GET")]);
    let f = scan(t.path(), false);
    assert_eq!((row(&f, "Big File.ZIP").kind, row(&f, "linked.bin").kind), (Kind::Unchecked, Kind::Unchecked), "{f:?}");
    assert!(f.rows.iter().all(|r| !r.path.to_str().unwrap().starts_with(r"\\?\")));
}
#[cfg(windows)]
#[test]
fn finds_every_kind_of_browser_folder() {
    let t = tempdir().unwrap();
    chromium(t.path(), &[(Path::new(r"C:\d\a"), "https://example.com/a", 5, "GET")]);
    let history = t.path().join(CHROMIUM).join("Default/History");
    let homes = Homes::under(t.path());
    for place in ["Local/Google/Chrome/User Data/Profile 1", "Local/Vivaldi/User Data/Default", "Local/imput/Helium/User Data/Default", "Roaming/Opera Software/Opera Stable", "Roaming/Opera Software/Opera GX Stable/Default", "Local/Packages/Some.Browser_x/LocalCache/Local/Some/Browser/User Data/Default"] {
        let to = t.path().join("AppData").join(place).join("History");
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        fs::rename(&history, &to).unwrap();
        assert_eq!(source::browsers(&homes).0.len(), 1, "{place}");
        fs::rename(&to, &history).unwrap();
    }
    // Not a browser, and not looked into.
    let other = t.path().join("AppData/Local/a/b/c/d/History");
    put(&other, b"not a database");
    assert_eq!(source::browsers(&homes).1, Vec::<String>::new());
}
#[cfg(windows)]
#[test]
fn an_open_browser_does_not_hide_its_records() {
    let t = tempdir().unwrap();
    chromium(t.path(), &[(Path::new(r"C:\d\a"), "https://example.com/a", 5, "GET")]);
    // Chromium keeps the file locked for itself the whole time.
    let db = Connection::open(t.path().join(CHROMIUM).join("Default/History")).unwrap();
    db.execute_batch("PRAGMA locking_mode=EXCLUSIVE; BEGIN EXCLUSIVE; UPDATE downloads SET http_method='GET'; COMMIT;").unwrap();
    let (all, problems) = source::browsers(&Homes::under(t.path()));
    assert_eq!((all.len(), problems.len()), (1, 0), "{problems:?}");
}
#[cfg(windows)]
#[test]
fn the_note_on_windows_is_the_host_address() {
    let t = tempdir().unwrap();
    let f = t.path().join("تقرير.pdf");
    put(&f, b"x");
    assert_eq!(source::note(&f), None);
    let mark = |s: &str| { fs::write(format!("{}:Zone.Identifier", f.display()), s).unwrap(); source::note(&f).map(|r| r.url) };
    assert_eq!(mark("[ZoneTransfer]\r\nZoneId=3\r\nReferrerUrl=https://x.com/\r\nHostUrl=https://x.com/a.pdf\r\n").as_deref(), Some("https://x.com/a.pdf"));
    for none in ["[ZoneTransfer]\r\nZoneId=3\r\nHostUrl=about:internet\r\n", "[ZoneTransfer]\r\nZoneId=3\r\n", "HostUrl=\r\n"] { assert_eq!(mark(none), None); }
}
#[cfg(windows)]
#[test]
fn a_file_that_is_only_in_the_cloud_is_not_read() {
    let t = tempdir().unwrap();
    let d = t.path().join("Downloads");
    for n in ["x.pdf", "x (1).pdf"] { put(&d.join(n), b"copy"); }
    // The mark that such files carry, on a file that is really here.
    assert!(Command::new("attrib").arg("+O").arg(d.join("x (1).pdf")).status().unwrap().success());
    let f = scan(t.path(), false);
    assert!(safe_names(&f).is_empty() && row(&f, "x (1).pdf").why.contains("cloud"), "{f:?}");
}
/// The one test that uses the real bin. It takes its own tiny file out again and touches nothing else there.
#[cfg(windows)]
#[test]
fn a_file_goes_to_the_recycle_bin() {
    let t = tempdir().unwrap();
    let d = t.path().join("Downloads");
    for n in ["getagain test, can be deleted.txt", "getagain test, can be deleted (1).txt"] { put(&d.join(n), b"tiny"); }
    let f = scan(t.path(), false);
    let r = row(&f, "getagain test, can be deleted (1).txt");
    assert_eq!(remove::remove(r, remove::to_bin), Fate::Gone);
    let mine: Vec<_> = trash::os_limited::list().unwrap().into_iter().filter(|i| i.original_path() == r.path).collect();
    assert_eq!(mine.len(), 1);
    trash::os_limited::purge_all(mine).unwrap();
}
