use anyhow::{Result, ensure};
use engine_worldgen::anchor_studio::{Design, MAX_PLAN_BYTES, catalog, city_blueprint};
use std::io::{self, Read, Write};

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let operation = args.next().unwrap_or_default();
    ensure!(
        matches!(operation.as_str(), "validate" | "bake" | "city" | "inspect" | "catalog"),
        "Use validate, bake [voxel metres], inspect [voxel metres], city, or catalog"
    );
    if operation == "catalog" {
        ensure!(args.next().is_none(), "Unexpected argument");
        io::stdout().lock().write_all(catalog()?.as_bytes())?;
        return Ok(());
    }
    let scale: f32 = args.next().as_deref().unwrap_or("1").parse()?;
    ensure!(matches!(scale, 1.0 | 0.5 | 0.25), "Choose 1, 0.5, or 0.25 metres per block");
    ensure!(args.next().is_none(), "Unexpected argument");
    let mut source = String::new();
    io::stdin()
        .take(MAX_PLAN_BYTES as u64 + 1)
        .read_to_string(&mut source)?;
    let design = match Design::parse(&source) {
        Ok(design) => design,
        // The editor shows a broken plan as one issue instead of a failed request.
        Err(error) if operation == "inspect" => {
            let message = format!("{error:#}").replace('\\', "/").replace('"', "'");
            let json = format!("{{\"rooms\":[],\"issues\":[{{\"severity\":\"error\",\"floor\":0,\"room\":null,\"message\":\"{message}\"}}]}}");
            io::stdout().lock().write_all(json.as_bytes())?;
            return Ok(());
        }
        Err(error) => return Err(error),
    };
    let output = match operation.as_str() {
        "bake" => design.blueprint(scale)?,
        "inspect" => design.inspect(scale)?.into_bytes(),
        "city" => city_blueprint(design)?,
        _ => return Ok(()),
    };
    io::stdout().lock().write_all(&output)?;
    Ok(())
}
