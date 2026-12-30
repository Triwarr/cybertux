//! CyberTux without "Welcome to the Future" (built with `--no-default-features`). It has the
//! outside of `warehouse/` and does nothing, so the rest of the program doesn't have to know.

use super::*;

pub(super) struct Inside;

pub(super) struct Warehouse {
    pub moved: Vec<crate::moved::Moved>,
}

impl Warehouse {
    pub fn new() -> Warehouse {
        // A full version may have been used before: "Clear History" clears its graphs too.
        Warehouse { moved: crate::moved::load() }
    }

    pub fn over_server(&self) -> Option<String> {
        None
    }

    pub fn over_here(&self) -> Option<PathBuf> {
        None
    }

    pub fn inside_here(&mut self, _: Vec<(PathBuf, Inside)>) {}
    pub fn inside_there(&mut self, _: &SharedRemote, _: String, _: Inside) {}
    pub fn changed_there(&mut self, _: &SharedRemote) {}
    pub fn free_space(&mut self, _: PathBuf, _: Option<u64>) {}
}

pub(super) fn style(_: &mut egui::Style) {}

impl CyberTuxApp {
    pub(super) fn set_hall(&mut self, _: bool) {}
    pub(super) fn set_hall_detail(&mut self, _: u8) {}
    pub(super) fn set_less_motion(&mut self, _: bool) {}
    pub(super) fn hall_left(&mut self, _: &eframe::Frame) {}
    pub(super) fn hall_listed(&mut self) {}
    pub(super) fn note_moved(&mut self, _: &Transfer) {}
    pub(super) fn warehouse_ui(&mut self, _: &mut egui::Ui, _: &eframe::Frame, _: &mut Vec<Action>) {}
}
