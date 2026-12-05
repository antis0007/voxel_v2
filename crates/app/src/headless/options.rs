use glam::IVec3;

#[derive(Default)]
pub(super) struct RegionOptions {
    pub origin: Option<IVec3>,
    pub checkpoint_in: Option<String>,
    pub checkpoint_out: Option<String>,
    pub session_in: Option<String>,
    pub session_out: Option<String>,
    pub gpu_backend: bool,
    pub gpu_prelaunch: bool,
    /// `--ledger-check[=id,id]`: item totals must not change except for the listed ids.
    pub ledger_check: bool,
    pub ledger_allow: Vec<String>,
}

/// `--capture-lighting-probe` (default off): adds a read-only `lighting_probe` block to the
/// headless reply. Parsed once.
pub(super) fn capture_lighting_probe() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().any(|a| a == "--capture-lighting-probe"))
}

/// `--capture-lighting-rect=x,y,w,h` (default none): fixed pixel region the lighting probe passes
/// to the capture stats. Parsed once. A malformed value is reported, not silently ignored.
pub(super) fn capture_lighting_rect() -> Result<Option<[u32; 4]>, String> {
    static RECT: std::sync::OnceLock<Result<Option<[u32; 4]>, String>> = std::sync::OnceLock::new();
    RECT.get_or_init(|| {
        let Some(text) = std::env::args().find_map(|a| a.strip_prefix("--capture-lighting-rect=").map(str::to_owned)) else {
            return Ok(None);
        };
        let v: Vec<u32> = text.split(',').map(str::parse::<u32>).collect::<Result<_, _>>()
            .map_err(|_| "invalid --capture-lighting-rect=x,y,w,h".to_string())?;
        match v.as_slice() {
            [x, y, w, h] if *w > 0 && *h > 0 => Ok(Some([*x, *y, *w, *h])),
            _ => Err("expected --capture-lighting-rect=x,y,w,h with w,h > 0".into()),
        }
    }).clone()
}

pub(super) fn parse() -> Result<RegionOptions, String> {
    let args: Vec<_> = std::env::args().collect();
    let value = |flag: &str| -> Result<Option<String>, String> {
        let mut found = None;
        for arg in args.iter().filter(|arg| arg.starts_with(flag)) {
            let text = arg.strip_prefix(&format!("{flag}=")).filter(|s| !s.is_empty())
                .ok_or_else(|| format!("expected {flag}=<value>"))?;
            if found.replace(text.to_owned()).is_some() { return Err(format!("duplicate {flag}")); }
        }
        Ok(found)
    };
    let origin = value("--ca-cpu-region")?.map(|text| -> Result<IVec3, String> {
        let axes: Vec<_> = text.split(',').map(str::parse::<i32>).collect::<Result<_, _>>()
            .map_err(|_| "invalid --ca-cpu-region=x,y,z")?;
        if axes.len() != 3 { return Err("expected --ca-cpu-region=x,y,z".into()); }
        Ok(IVec3::new(axes[0], axes[1], axes[2]))
    }).transpose()?;
    let backend = value("--ca-backend")?;
    let ledger_allow: Vec<String> = args.iter().find_map(|a| a.strip_prefix("--ledger-check="))
        .map(|t| t.split(',').filter(|s| !s.is_empty()).map(str::to_owned).collect()).unwrap_or_default();
    let options = RegionOptions { origin, ledger_allow,
        ledger_check: args.iter().any(|a| a == "--ledger-check" || a.starts_with("--ledger-check=")),
        gpu_prelaunch: args.iter().any(|arg| arg == "--ca-prelaunch"),
        checkpoint_in: value("--ca-checkpoint-in")?, checkpoint_out: value("--ca-checkpoint-out")?,
        session_in: value("--ca-session-in")?, session_out: value("--ca-session-out")?,
        gpu_backend: match backend.as_deref() {
            None | Some("cpu") => false, Some("gpu") => true,
            _ => return Err("expected --ca-backend=cpu|gpu".into()),
        },
    };
    if options.checkpoint_in.is_some() && options.session_in.is_some() {
        return Err("choose a region checkpoint or an exact session input".into());
    }
    if options.checkpoint_out.is_some() && options.session_out.is_some() {
        return Err("choose a region checkpoint or an exact session output".into());
    }
    if options.checkpoint_in.is_some() && options.origin.is_none() {
        return Err("region checkpoint input requires --ca-cpu-region=x,y,z".into());
    }
    if options.origin.is_none() && options.session_in.is_none()
        && (backend.is_some() || options.checkpoint_out.is_some() || options.session_out.is_some()) {
        return Err("cellular options require a region origin or exact session input".into());
    }
    Ok(options)
}
