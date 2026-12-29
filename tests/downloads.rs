use getagain::{archive::unpacked, check::{Answer, agent, ask}, copies, source::{self, Record, one_time, untouched}};
use rusqlite::Connection;
use std::{collections::BTreeSet, fs::{self, File}, io::{BufRead, BufReader, Read, Write}, net::TcpListener, path::{Path, PathBuf}, process::Command, sync::{Arc, Mutex}, thread, time::{Duration, SystemTime, UNIX_EPOCH}};
use tempfile::tempdir;

fn put(p: &Path, data: &[u8]) {
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, data).unwrap();
}
fn micros(t: SystemTime) -> i64 { t.duration_since(UNIX_EPOCH).unwrap().as_micros() as i64 + 11_644_473_600_000_000 }
/// The parts of Chromium's table that are read.
fn chromium(home: &Path, rows: &[(&Path, &str, u64, &str)]) {
    let f = home.join(".config/chromium/Default/History");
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
    let found = copies::find(&files);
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
                let mut z = zip::ZipWriter::new(File::create(&arc).unwrap());
                for n in ["in/one.txt", "in/two.txt"] { z.start_file(n, zip::write::SimpleFileOptions::default()).unwrap(); z.write_all(&fs::read(src.join(n)).unwrap()).unwrap(); }
                z.finish().unwrap();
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
        std::os::unix::fs::symlink(d.join(format!("away-{end}")), own.join("in")).unwrap();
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
    let f = t.path().join(".mozilla/firefox/x.default/places.sqlite");
    fs::create_dir_all(f.parent().unwrap()).unwrap();
    let db = Connection::open(&f).unwrap();
    db.execute_batch(r#"CREATE TABLE moz_places(id INTEGER PRIMARY KEY, url TEXT); CREATE TABLE moz_anno_attributes(id INTEGER PRIMARY KEY, name TEXT);
        CREATE TABLE moz_annos(id INTEGER PRIMARY KEY, place_id INT, anno_attribute_id INT, content TEXT, dateAdded INT);
        INSERT INTO moz_places VALUES(1,'https://x.com/a%20b.zip'),(2,'https://x.com/failed');
        INSERT INTO moz_anno_attributes VALUES(1,'downloads/destinationFileURI'),(2,'downloads/metaData');
        INSERT INTO moz_annos VALUES(1,1,1,'file:///d/a%20b.zip',5000000),(2,1,2,'{"state":1,"endTime":9000,"fileSize":7}',0),
            (3,2,1,'file:///d/failed',0),(4,2,2,'{"state":2,"endTime":9000}',0);"#).unwrap();
    let old = Path::new("/d/a b.zip");
    chromium(t.path(), &[(old, "https://newer.example/a", 7, "GET")]);
    let (all, problems) = source::browsers(t.path());
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!((all.len(), all[old].url.as_str()), (1, "https://newer.example/a"));
    fs::remove_dir_all(t.path().join(".config")).unwrap();
    let (all, _) = source::browsers(t.path());
    assert_eq!((all[old].url.as_str(), all[old].size), ("https://x.com/a%20b.zip", Some(7)));
}
#[test]
fn the_program_lists_only_what_is_safe_and_deletes_nothing() {
    let t = tempdir().unwrap();
    let home = t.path().canonicalize().unwrap();
    let d = home.join("Downloads");
    for (n, data) in [("site.bin", "12345"), ("chat.jpg", "chat!"), ("form.csv", "form!"), ("changed.txt", "longer now"), ("mystery", "?"), ("x.pdf", "copy"), ("x (1).pdf", "copy")] { put(&d.join(n), data.as_bytes()); }
    fs::create_dir(d.join("folder")).unwrap();
    chromium(&home, &[(&d.join("site.bin"), "https://example.invalid/site.bin", 5, "GET"), (&d.join("chat.jpg"), "blob:https://web.whatsapp.com/1", 5, "GET"), (&d.join("form.csv"), "https://example.invalid/f", 5, "POST"), (&d.join("changed.txt"), "https://example.invalid/c", 5, "GET")]);
    let history = home.join(".config/chromium/Default/History");
    let before = fs::read(&history).unwrap();
    let run = |args: &[&str]| { let o = Command::new(env!("CARGO_BIN_EXE_getagain")).args(args).env("HOME", &home).output().unwrap(); assert!(o.status.success()); o.stdout };
    let safe = |args: &[&str]| run(args).split(|b| *b == 0).filter(|p| !p.is_empty()).map(|p| Path::new(std::str::from_utf8(p).unwrap()).file_name().unwrap().to_str().unwrap().to_owned()).collect::<BTreeSet<_>>();
    assert_eq!(safe(&["--print0"]), BTreeSet::from(["x (1).pdf".into()]));
    // The address does not exist, so asking must not make it safe.
    assert_eq!(safe(&["--print0", "--check"]), BTreeSet::from(["x (1).pdf".into()]));
    let text = String::from_utf8(run(&["--all"])).unwrap();
    let section = |name: &str| text.split("\n\n").find(|s| s.contains(name)).unwrap().lines().next().unwrap().to_owned();
    assert!(section("site.bin").starts_with("Has a source, not checked"), "{text}");
    assert!(section("chat.jpg").starts_with("Private") && section("form.csv").starts_with("Private"));
    assert!(section("changed.txt").starts_with("Source unknown") && section("mystery").starts_with("Source unknown"));
    assert_eq!(fs::read_dir(&d).unwrap().count(), 8);
    let mut after = vec![];
    File::open(&history).unwrap().read_to_end(&mut after).unwrap();
    assert_eq!(before, after);
}
