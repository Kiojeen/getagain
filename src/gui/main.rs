//! The window. What it judges and deletes goes through the same library as the command line.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod app;
mod results;
#[cfg(test)]
mod tests;
slint::include_modules!();

use getagain::{judge, remove, source::Homes};

fn main() -> Result<(), slint::PlatformError> {
    let ui = MainWindow::new()?;
    let app = app::App::new(&ui, Homes::here, remove::to_bin);
    // A folder can be named, as for the command line.
    if let Some(dir) = std::env::args_os().nth(1).map(Into::into).or_else(judge::downloads) { app.look_at(&dir) }
    let ended = ui.run();
    app.finish();
    ended
}
