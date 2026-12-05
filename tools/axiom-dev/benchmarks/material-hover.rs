use std::{hint::black_box, time::Instant};

mod before;
mod after;

mod presentation {
    pub const PAPER: egui::Color32 = egui::Color32::WHITE;
    pub const DANGER: egui::Color32 = egui::Color32::RED;
}

mod held_art {
    use engine_tools::{MaterialId, ToolAssembly};
    use std::sync::LazyLock;
    static PICKAXE: LazyLock<ToolAssembly> = LazyLock::new(|| {
        ToolAssembly::new("pickaxe", &["iron", "stone", "wood"].map(MaterialId::new)).unwrap()
    });
    pub fn tool(id: u16) -> Option<ToolAssembly> { (id == 0).then(|| PICKAXE.clone()) }
}

mod world {
    pub mod inventory {
        pub enum Item { Assembled { id: u16 }, Unused }
    }
    pub mod tool_workshop {
        use engine_tools::ToolAssembly;
        include!("attack-damage.rs");
    }
}

fn frame(ctx: &egui::Context, shift: bool, mut draw: impl FnMut(&mut egui::Ui, world::inventory::Item)) -> egui::FullOutput {
    ctx.run_ui(egui::RawInput {
        events: vec![egui::Event::ModifiersChanged(egui::Modifiers { shift, ..Default::default() })],
        ..Default::default()
    }, |ui| { draw(ui, world::inventory::Item::Assembled { id: 0 }); })
}

fn labels(output: &egui::FullOutput) -> String {
    fn visit(shape: &egui::Shape, out: &mut String) {
        match shape {
            egui::Shape::Vec(children) => children.iter().for_each(|child| visit(child, out)),
            egui::Shape::Text(text) => { out.push_str(text.galley.text()); out.push('\n'); }
            _ => {}
        }
    }
    let mut out = String::new();
    for shape in &output.shapes { visit(&shape.shape, &mut out); }
    out
}

fn measure(mut draw: impl FnMut() -> egui::FullOutput) -> u128 {
    let start = Instant::now();
    for _ in 0..64 { black_box(draw()); }
    start.elapsed().as_nanos()
}

fn main() {
    for (case, shift) in [("compact", false), ("expanded", true)] {
        let before = egui::Context::default();
        let after = egui::Context::default();
        let run_before = || frame(&before, shift, before::item);
        let run_after = || frame(&after, shift, after::item);
        let a = labels(&run_before());
        let b = labels(&run_after());
        assert!(a.contains("Mining:") && b.contains("Mining:"));
        assert!(b.contains("replacements in Service"));
        assert_eq!(b.contains("Base tier contribution:"), shift);
        for turn in 0..18 {
            let (old, new) = if turn % 2 == 0 { (measure(run_before), measure(run_after)) } else {
                let new = measure(run_after);
                (measure(run_before), new)
            };
            if turn >= 2 { println!("{case} {old} {new}"); }
        }
    }
}
