use std::{hint::black_box, time::Instant};

mod before;
mod after;

mod egui_ui {
    pub enum UiAction {
        OpenWorld(String), StartWorld { seed: u32 }, SaveWorld, Resume, Respawn,
        Factory(u32), DropInventory(u32), SetRules(u32), SetDifficulty(u32), None,
    }
}

mod world {
    pub mod storage {
        pub fn save_directory() -> std::path::PathBuf {
            panic!("the action-history benchmark does not export reports");
        }
    }
}

fn sample(actions: &[egui_ui::UiAction], mut note: impl FnMut(&egui_ui::UiAction)) -> u128 {
    let start = Instant::now();
    for _ in 0..8192 {
        for action in actions { note(black_box(action)); }
    }
    start.elapsed().as_nanos()
}

fn main() {
    use egui_ui::UiAction::*;
    let actions = [None, None, SaveWorld, None, Factory(2), None, DropInventory(4), None, Resume];
    let a = || sample(&actions, |_| {});
    let b = || sample(&actions, after::note_action);
    for turn in 0..18 {
        let (old, new) = if turn % 2 == 0 { (a(), b()) } else {
            let new = b();
            (a(), new)
        };
        if turn >= 2 { println!("action_history {old} {new}"); }
    }
}
