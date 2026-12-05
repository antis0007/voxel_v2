//! Prints the structure language audit (assets/structure_language.ron) so the
//! palette and height-band rows can be checked by hand. Read-only; no world output.
use engine_worldgen::structure_language::audit;

fn main() {
    let findings = audit();
    if findings.is_empty() {
        println!("structure language audit: OK");
    }
    for line in findings {
        println!("{line}");
    }
}
