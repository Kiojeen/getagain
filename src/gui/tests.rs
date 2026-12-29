//! Drives the real window with real keys, but without a screen: it is drawn into memory.
use crate::{Line, MainWindow, Page, Palette, app::App, results::shares};
use getagain::source::Homes;
use slint::{
    ComponentHandle, Model, PhysicalSize,
    language::ColorScheme,
    platform::{Key, Platform, PlatformError, WindowAdapter, WindowEvent, software_renderer::{MinimalSoftwareWindow, RepaintBufferType}},
};
use std::{fs::{self, File}, io::Write, path::{Path, PathBuf}, rc::Rc, time::{Duration, Instant}};

struct Memory(Rc<MinimalSoftwareWindow>, Instant);
impl Platform for Memory {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> { Ok(self.0.clone()) }
    fn duration_since_start(&self) -> Duration { self.1.elapsed() }
}

struct Stage { ui: MainWindow, app: Rc<App>, dir: tempfile::TempDir }
impl Stage {
    fn new(files: &[(&str, usize)], remover: fn(&Path) -> anyhow::Result<()>) -> Stage {
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        // One for each thread, and each test has its own thread.
        slint::platform::set_platform(Box::new(Memory(window.clone(), Instant::now()))).unwrap();
        let ui = MainWindow::new().unwrap();
        window.set_size(PhysicalSize::new(860, 660));
        ui.show().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().to_owned();
        for (n, len) in files { put(&home.join("Downloads").join(n), &vec![n.len() as u8; *len]) }
        let app = App::new(&ui, { let home = home.clone(); move || Some(Homes::under(&home)) }, remover);
        app.look_at(&home.join("Downloads"));
        Stage { ui, app, dir }
    }
    fn downloads(&self) -> PathBuf { self.dir.path().join("Downloads") }
    fn wait(&self, done: impl Fn(&MainWindow) -> bool) {
        let start = Instant::now();
        while !done(&self.ui) {
            assert!(start.elapsed() < Duration::from_secs(20), "it never happened");
            std::thread::sleep(Duration::from_millis(5));
            slint::platform::update_timers_and_animations();
        }
    }
    fn scan(&self) {
        self.ui.invoke_scan();
        self.wait(|ui| ui.get_page() != Page::Working);
    }
    fn press(&self, key: impl Into<slint::SharedString>) {
        // Drawing first, as only then are new parts of the window there.
        let text = key.into();
        self.ui.window().take_snapshot().unwrap();
        self.ui.window().dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        self.ui.window().dispatch_event(WindowEvent::KeyReleased { text });
        self.ui.window().take_snapshot().unwrap();
    }
    fn lines(&self) -> Vec<Line> { self.ui.get_lines().iter().collect() }
    fn parts(&self) -> Vec<String> { self.ui.get_parts().iter().map(|p| p.name.into()).collect() }
    fn chosen(&self) -> Vec<String> { self.lines().into_iter().filter(|l| l.chosen).map(|l| l.title.into()).collect() }
}
fn put(p: &Path, data: &[u8]) {
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, data).unwrap();
}
fn never(_: &Path) -> anyhow::Result<()> { panic!("nothing should be deleted") }
fn for_good(p: &Path) -> anyhow::Result<()> { getagain::remove::for_good(p) }

#[test]
fn files_are_chosen_and_deleted_with_the_keys_alone() {
    let s = Stage::new(&[("a.pdf", 10), ("b.txt", 7)], for_good);
    for n in ["a (1).pdf", "a (2).pdf"] { fs::copy(s.downloads().join("a.pdf"), s.downloads().join(n)).unwrap(); }
    s.scan();
    assert_eq!((s.ui.get_page(), s.parts(), s.ui.get_current(), s.lines().len()), (Page::Results, vec!["Copies".to_string(), "Unknown".into()], 0, 2));
    assert_eq!(s.ui.get_headline(), "20 B can go");
    assert!(s.chosen().is_empty() && !s.ui.get_any_chosen());
    // Nothing is chosen, so there is nothing to ask.
    s.press(Key::Delete);
    assert!(!s.ui.get_asking());

    s.press(Key::Space);
    assert_eq!((s.chosen(), s.ui.get_chosen_text().as_str(), s.ui.get_part_chosen()), (vec!["a (1).pdf".to_string()], "1 file, 10 B", true));
    // Escape and the button that has the focus first both leave everything as it is.
    for no in [Key::Escape, Key::Return] {
        s.press(Key::Delete);
        assert!(s.ui.get_asking());
        s.press(no);
        assert!(!s.ui.get_asking() && s.downloads().join("a (1).pdf").exists());
    }
    s.press(Key::Delete);
    s.press(Key::Tab);
    s.press(Key::Return);
    s.wait(|ui| !ui.get_removing());
    assert!(!s.downloads().join("a (1).pdf").exists() && s.downloads().join("a (2).pdf").exists() && s.downloads().join("a.pdf").exists());
    assert!(s.ui.get_news().starts_with("Moved 1 file, 10 B, to the ") && !s.ui.get_news_bad(), "{}", s.ui.get_news());
    assert_eq!((s.lines().len(), s.ui.get_headline().as_str()), (1, "10 B can go"));
}
#[test]
fn files_that_are_not_safe_can_be_seen_but_not_chosen() {
    let s = Stage::new(&[("a.pdf", 10), ("mystery.bin", 7)], never);
    fs::copy(s.downloads().join("a.pdf"), s.downloads().join("a (1).pdf")).unwrap();
    s.scan();
    // The arrows go from kind to kind, also from inside the list.
    s.press(Key::RightArrow);
    assert_eq!((s.ui.get_current(), s.lines().len()), (1, 2));
    for key in [Key::Space, Key::DownArrow, Key::Space] { s.press(key) }
    s.ui.invoke_choose_all();
    assert!(s.chosen().is_empty() && !s.ui.get_any_chosen(), "{:?}", s.lines());
    s.press(Key::LeftArrow);
    s.ui.invoke_choose_all();
    assert!(s.chosen() == ["a (1).pdf"] && s.ui.get_all_chosen());
    // What is chosen stays chosen while another kind is looked at.
    s.press(Key::RightArrow);
    assert_eq!(s.ui.get_chosen_text(), "1 file, 10 B");
    s.ui.invoke_choose_none();
    assert!(!s.ui.get_any_chosen());
}
#[test]
fn a_file_that_cannot_be_moved_stays_with_the_reason() {
    let s = Stage::new(&[("a.pdf", 10), ("b.bin", 5)], |_| anyhow::bail!("the bin is full"));
    fs::copy(s.downloads().join("a.pdf"), s.downloads().join("a (1).pdf")).unwrap();
    s.scan();
    s.ui.invoke_choose_all();
    s.ui.invoke_show(1);
    s.ui.invoke_remove();
    s.wait(|ui| !ui.get_removing());
    // Its list is shown, whichever was open before.
    let line = &s.lines()[0];
    assert!(line.failed && line.detail.contains("the bin is full"), "{line:?}");
    assert!(s.ui.get_news_bad() && s.ui.get_news().starts_with("Nothing was moved. 1 file stayed"));
}
#[test]
fn empty_missing_and_unsafe_folders_say_so() {
    let s = Stage::new(&[("lonely.bin", 5)], never);
    s.scan();
    assert_eq!((s.ui.get_headline().as_str(), s.parts().len()), ("Nothing can go", 1));
    fs::remove_file(s.downloads().join("lonely.bin")).unwrap();
    s.scan();
    s.press(Key::Space);
    assert_eq!((s.ui.get_headline().as_str(), s.parts().len()), ("No files here", 0));
    for bad in ["", "no such folder"] {
        s.app.look_at(Path::new(bad));
        s.scan();
        assert!(s.ui.get_page() == Page::Failed && !s.ui.get_note().is_empty());
    }
}
#[test]
fn a_search_can_be_stopped_and_started_again() {
    let s = Stage::new(&[("a.pdf", 10)], never);
    s.ui.invoke_scan();
    s.ui.invoke_stop();
    assert_eq!(s.ui.get_page(), Page::Start);
    s.scan();
    assert_eq!(s.ui.get_page(), Page::Results);
    s.app.finish();
}
#[test]
fn another_folder_does_not_use_the_network_until_allowed_again() {
    let s = Stage::new(&[], never);
    s.ui.invoke_toggle_online();
    assert!(s.ui.get_online());
    s.app.look_at(s.dir.path());
    assert!(!s.ui.get_online() && s.ui.get_page() == Page::Start);
}
#[test]
fn the_bar_is_in_proportion_but_every_part_can_be_hit() {
    let near = |a: &[f32], b: &[f32]| a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.001);
    assert!(near(&shares(&[75, 25]), &[0.75, 0.25]));
    assert!(near(&shares(&[1_000_000, 1, 0]), &[0.94, 0.03, 0.03]));
    assert!(near(&shares(&[0, 0]), &[0.5, 0.5]));
    for sizes in [&[970, 30, 1, 1, 1][..], &[0; 7], &[5], &[]] {
        let s = shares(sizes);
        assert!(s.iter().all(|s| *s >= 0.0299) && (sizes.is_empty() || (s.iter().sum::<f32>() - 1.0).abs() < 0.001), "{s:?}");
    }
}

/// Draws the window with made-up files. Writes the pictures when GETAGAIN_SHOTS names a folder.
#[test]
fn every_page_can_be_drawn_in_light_and_dark() {
    let mb = 1_000_000;
    let s = Stage::new(&[
        ("تقرير المبيعات 2024.pdf", 3 * mb), ("لا إله إلا الله - خط عربي.png", 2 * mb), ("كتاب النحو الواضح.pdf", 5 * mb), ("holiday-photos.zip.part", mb / 2),
        ("Invoice March.pdf", 240_000), ("setup-tool-4.2.1.exe", 6 * mb), ("notes from the meeting.txt", 4_200), ("محاضرة الفيزياء.mp4", 7 * mb), ("voice message.ogg", 90_000),
        ("a very long name that a website made up for a file which nobody will ever read to the end because it does not fit in the window at all.html", 18_000),
    ], |p| if p.to_string_lossy().contains("Invoice") { anyhow::bail!("the file is in use by another program") } else { for_good(p) });
    let d = s.downloads();
    for (from, to) in [("تقرير المبيعات 2024.pdf", "تقرير المبيعات 2024 (1).pdf"), ("Invoice March.pdf", "Invoice March (1).pdf"), ("كتاب النحو الواضح.pdf", "كتاب النحو الواضح (2).pdf"), ("لا إله إلا الله - خط عربي.png", "لا إله (1).png")] { fs::copy(d.join(from), d.join(to)).unwrap(); }
    let mut z = zip::ZipWriter::new(File::create(d.join("fonts-arabic.zip")).unwrap());
    let font: Vec<u8> = (0..300_000u32).flat_map(|n| n.wrapping_mul(2_654_435_761).to_le_bytes()).collect();
    z.start_file("Naskh.ttf", zip::write::SimpleFileOptions::default()).unwrap();
    z.write_all(&font).unwrap();
    z.finish().unwrap();
    put(&d.join("fonts-arabic/Naskh.ttf"), &font);
    #[cfg(windows)]
    for (name, url) in [("setup-tool-4.2.1.exe", "https://example.com/releases/4.2.1/setup-tool-4.2.1.exe"), ("محاضرة الفيزياء.mp4", "https://example.org/lectures/physics-01.mp4"), ("voice message.ogg", "blob:https://chat.example/1")] {
        fs::write(format!("{}:Zone.Identifier", d.join(name).display()), format!("[ZoneTransfer]\r\nZoneId=3\r\nHostUrl={url}\r\n")).unwrap();
    }
    let shots = std::env::var_os("GETAGAIN_SHOTS").map(PathBuf::from);
    let draw = |name: &str| {
        for (scheme, end) in [(ColorScheme::Light, "light"), (ColorScheme::Dark, "dark")] {
            s.ui.global::<Palette>().set_color_scheme(scheme);
            let picture = s.ui.window().take_snapshot().unwrap();
            assert!(picture.as_bytes().chunks(4).any(|p| p != &picture.as_bytes()[..4]), "{name}: empty");
            let Some(to) = &shots else { continue };
            fs::create_dir_all(to).unwrap();
            let mut png = png::Encoder::new(File::create(to.join(format!("{name}-{end}.png"))).unwrap(), picture.width(), picture.height());
            png.set_color(png::ColorType::Rgba);
            png.write_header().unwrap().write_image_data(picture.as_bytes()).unwrap();
        }
    };
    // The folder of the test has no name worth showing.
    const PLAIN: &str = if cfg!(windows) { r"C:\Users\me\Downloads" } else { "/home/me/Downloads" };
    let dir = s.ui.get_folder();
    s.ui.set_folder(PLAIN.into());
    draw("1-start");
    s.ui.set_folder(dir);
    s.scan();
    draw("2-results");
    s.press(Key::Space);
    s.press(Key::DownArrow);
    s.press(Key::Space);
    draw("3-selected");
    s.ui.invoke_choose_all();
    s.ui.invoke_ask();
    let question = s.ui.get_question_note().replace(getagain::files::real(&d).unwrap().to_str().unwrap(), PLAIN);
    s.ui.set_question_note(question.into());
    draw("4-question");
    s.press(Key::Escape);
    s.ui.invoke_show(2);
    s.ui.invoke_choose_none();
    draw("5-not-checked");
    s.ui.invoke_show(4);
    s.press(Key::End);
    draw("6-unknown");
    s.ui.invoke_show(1);
    s.ui.invoke_choose_all();
    s.ui.invoke_remove();
    s.wait(|ui| !ui.get_removing());
    draw("7-moved");
    s.ui.set_about(true);
    draw("8-about");
    s.ui.set_about(false);
    fs::remove_dir_all(&d).unwrap();
    fs::create_dir(&d).unwrap();
    s.scan();
    draw("9-empty");
    s.app.look_at(Path::new(r"D:\Downloads"));
    s.scan();
    s.ui.set_note(r"cannot open D:\Downloads: The system cannot find the path specified. (os error 3)".into());
    draw("10-failed");
    s.ui.set_page(Page::Working);
    s.ui.set_headline("Judging files…".into());
    s.ui.set_note("214 of 380 files".into());
    s.ui.set_done(214.0 / 380.0);
    draw("11-working");
}
