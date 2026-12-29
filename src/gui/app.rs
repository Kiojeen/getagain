//! Joins the window to the search and the deletion. Both run on their own threads, so the window stays awake.
use crate::{Line, MainWindow, Page, Part, results::Results};
use anyhow::{Context, bail};
use getagain::{BIN, count, judge::{self, Found, Progress, Row}, remove::{self, Fate}, size, source::Homes};
use slint::{ComponentHandle, Model, Timer, TimerMode, VecModel};
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, atomic::Ordering, mpsc::{self, Receiver, TryRecvError}},
    thread::{self, JoinHandle},
    time::Duration,
};

type Remover = fn(&Path) -> anyhow::Result<()>;

enum Job {
    Scan(Arc<Progress>, Receiver<anyhow::Result<Found>>),
    Remove(Arc<Progress>, Receiver<(PathBuf, Fate)>, JoinHandle<()>),
}
pub struct App {
    ui: slint::Weak<MainWindow>,
    parts: Rc<VecModel<Part>>,
    lines: Rc<VecModel<Line>>,
    results: RefCell<Option<Results>>,
    job: RefCell<Option<Job>>,
    timer: Timer,
    homes: Rc<dyn Fn() -> Option<Homes>>,
    remover: Remover,
}

/// Changes a list only where it differs, so it stays where it was scrolled to.
fn put<T: Clone + PartialEq + 'static>(model: &VecModel<T>, new: Vec<T>) {
    if new.len() != model.row_count() {
        return model.set_vec(new);
    }
    for (i, one) in new.into_iter().enumerate() {
        if model.row_data(i).as_ref() != Some(&one) { model.set_row_data(i, one) }
    }
}

impl App {
    pub fn new(ui: &MainWindow, homes: impl Fn() -> Option<Homes> + 'static, remover: Remover) -> Rc<App> {
        let app = Rc::new(App {
            ui: ui.as_weak(),
            parts: Default::default(),
            lines: Default::default(),
            results: Default::default(),
            job: Default::default(),
            timer: Timer::default(),
            homes: Rc::new(homes),
            remover,
        });
        ui.set_parts(app.parts.clone().into());
        ui.set_lines(app.lines.clone().into());
        ui.set_bin(BIN.into());
        ui.set_version(env!("CARGO_PKG_VERSION").into());
        app.show();
        ui.on_scan(app.on(App::scan));
        ui.on_stop(app.on(App::stop));
        ui.on_browse(app.on(App::browse));
        ui.on_ask(app.on(App::ask));
        ui.on_remove(app.on(App::remove));
        ui.on_toggle_online(app.on(|a| { let ui = a.ui(); ui.set_online(!ui.get_online()) }));
        ui.on_choose_all(app.on(|a| a.change(Results::choose_all)));
        ui.on_choose_none(app.on(|a| a.change(Results::choose_none)));
        let a = app.clone();
        ui.on_choose(move |line| a.change(|r| r.choose(line as usize)));
        let a = app.clone();
        ui.on_show(move |part| a.change(|r| r.show(part as usize)));
        app
    }
    fn on(self: &Rc<Self>, what: fn(&Rc<Self>)) -> impl FnMut() + 'static {
        let app = self.clone();
        move || what(&app)
    }
    fn ui(&self) -> MainWindow { self.ui.upgrade().expect("the window is there as long as it calls") }

    /// Another folder starts anew. What was allowed for the last one, the network included, does not count for it.
    pub fn look_at(&self, dir: &Path) {
        let ui = self.ui();
        ui.set_folder(dir.display().to_string().into());
        ui.set_online(false);
        *self.results.borrow_mut() = None;
        self.show();
    }
    fn browse(self: &Rc<Self>) {
        let ui = self.ui();
        let mut dialog = rfd::FileDialog::new().set_title("Folder to look at").set_parent(&ui.window().window_handle());
        let now = PathBuf::from(ui.get_folder().as_str());
        if now.is_dir() { dialog = dialog.set_directory(now) }
        if let Some(dir) = dialog.pick_folder() { self.look_at(&dir) }
    }

    fn scan(self: &Rc<Self>) {
        if self.job.borrow().is_some() {
            return;
        }
        let ui = self.ui();
        let (dir, online, homes) = (PathBuf::from(ui.get_folder().as_str()), ui.get_online(), (self.homes)());
        let progress = Arc::new(Progress::default());
        let (send, receive) = mpsc::channel();
        let seen = progress.clone();
        thread::spawn(move || {
            let search = || {
                if dir.as_os_str().is_empty() { bail!("choose a folder first") }
                judge::scan(&dir, online, &homes.context("no home folder")?, &seen)
            };
            // Nobody listens any more after a stop.
            let _ = send.send(search());
        });
        *self.job.borrow_mut() = Some(Job::Scan(progress, receive));
        ui.set_asked(online);
        self.named();
        ui.set_page(Page::Working);
        self.follow();
    }

    fn ask(self: &Rc<Self>) {
        let (ui, results) = (self.ui(), self.results.borrow());
        let rows = results.as_ref().map(Results::chosen).unwrap_or_default();
        if rows.is_empty() {
            return;
        }
        ui.set_question(format!("Move {} to the {BIN}?", count(rows.len())).into());
        ui.set_question_note(format!("{} in {}. Each file is checked once more right before it is moved, and stays if anything about it changed.", size(rows.iter().map(|r| r.bytes).sum()), results.as_ref().map(Results::folder).unwrap_or_default()).into());
        ui.set_asking(true);
    }
    fn remove(self: &Rc<Self>) {
        if self.job.borrow().is_some() {
            return;
        }
        let rows: Vec<Row> = {
            let mut results = self.results.borrow_mut();
            let Some(r) = results.as_mut() else { return };
            r.begin();
            r.chosen().into_iter().cloned().collect()
        };
        let progress = Arc::new(Progress::default());
        progress.total.store(rows.len(), Ordering::Relaxed);
        let (send, receive) = mpsc::channel();
        let (seen, remover) = (progress.clone(), self.remover);
        let worker = thread::spawn(move || {
            for r in rows {
                if seen.stop.load(Ordering::Relaxed) {
                    break;
                }
                let fate = remove::remove(&r, remover);
                seen.done.fetch_add(1, Ordering::Relaxed);
                let _ = send.send((r.path, fate));
            }
        });
        *self.job.borrow_mut() = Some(Job::Remove(progress, receive, worker));
        self.ui().set_removing(true);
        self.follow();
    }

    /// A stopped search ends by itself in the background. A deletion ends after the file it is at.
    fn stop(self: &Rc<Self>) {
        match self.job.borrow().as_ref() {
            Some(Job::Scan(p, _)) => p.stop.store(true, Ordering::Relaxed),
            Some(Job::Remove(p, ..)) => return p.stop.store(true, Ordering::Relaxed),
            None => return,
        }
        self.over();
        self.show();
    }
    /// For when the window is closed, so no file is left half moved.
    pub fn finish(self: &Rc<Self>) {
        self.stop();
        if let Some(Job::Remove(.., worker)) = self.job.borrow_mut().take() { let _ = worker.join(); }
    }
    fn over(&self) {
        *self.job.borrow_mut() = None;
        self.timer.stop();
    }

    fn follow(self: &Rc<Self>) {
        let app = self.clone();
        self.timer.start(TimerMode::Repeated, Duration::from_millis(80), move || app.look());
        self.look();
    }
    /// What did the other thread do since the last look?
    fn look(&self) {
        let ui = self.ui();
        let job = self.job.borrow();
        match job.as_ref() {
            Some(Job::Scan(p, receive)) => {
                let (done, total) = (p.done.load(Ordering::Relaxed), p.total.load(Ordering::Relaxed));
                ui.set_headline(if total == 0 { "Looking for copies…" } else { "Judging files…" }.into());
                ui.set_note(if total == 0 { String::new() } else { format!("{done} of {}", count(total)) }.into());
                ui.set_done(if total == 0 { -1.0 } else { done as f32 / total as f32 });
                let found = match receive.try_recv() {
                    Err(TryRecvError::Empty) => return,
                    Err(TryRecvError::Disconnected) => Err(anyhow::anyhow!("the search ended unexpectedly")),
                    Ok(found) => found,
                };
                drop(job);
                self.over();
                match found {
                    Ok(found) => {
                        *self.results.borrow_mut() = Some(Results::new(found));
                        self.show();
                        ui.invoke_focus_list();
                    }
                    Err(e) => {
                        *self.results.borrow_mut() = None;
                        ui.set_headline("This folder could not be judged".into());
                        ui.set_note(format!("{e:#}").into());
                        ui.set_page(Page::Failed);
                    }
                }
            }
            Some(Job::Remove(p, receive, _)) => loop {
                match receive.try_recv() {
                    Ok((path, fate)) => if let Some(r) = self.results.borrow_mut().as_mut() { r.settle(&path, fate) },
                    Err(TryRecvError::Empty) => {
                        let total = p.total.load(Ordering::Relaxed);
                        ui.set_chosen_text(format!("Moving {} of {}…", (p.done.load(Ordering::Relaxed) + 1).min(total), count(total)).into());
                        return;
                    }
                    Err(TryRecvError::Disconnected) => {
                        drop(job);
                        self.over();
                        ui.set_removing(false);
                        self.show();
                        return ui.invoke_focus_list();
                    }
                }
            },
            None => {}
        }
    }

    fn change(&self, how: impl FnOnce(&mut Results)) {
        if let Some(r) = self.results.borrow_mut().as_mut() { how(r) }
        self.show();
    }
    /// The last part of the folder's path is enough most of the time.
    fn named(&self) {
        let ui = self.ui();
        let dir = PathBuf::from(ui.get_folder().as_str());
        ui.set_folder_name(dir.file_name().map_or(ui.get_folder(), |n| n.to_string_lossy().as_ref().into()));
    }
    /// Puts the results in the window, or the first page when there are none.
    fn show(&self) {
        self.named();
        let (ui, results) = (self.ui(), self.results.borrow());
        let Some(r) = results.as_ref() else {
            ui.set_headline("What can go?".into());
            return ui.set_page(Page::Start);
        };
        let (parts, current) = r.parts();
        // Never points past the end, whichever of the two gets shorter.
        ui.set_current(0);
        put(&self.parts, parts);
        ui.set_current(current as i32);
        put(&self.lines, r.lines());
        let (all, part) = r.listed_chosen();
        ui.set_all_chosen(all);
        ui.set_part_chosen(part);
        ui.set_any_chosen(!r.chosen().is_empty());
        ui.set_chosen_text(r.chosen_text().into());
        ui.set_about_network(r.about_network());
        ui.set_headline(r.headline().into());
        ui.set_note(r.note().into());
        let (news, bad) = r.news();
        ui.set_news(news.into());
        ui.set_news_bad(bad);
        ui.set_page(Page::Results);
    }
}
