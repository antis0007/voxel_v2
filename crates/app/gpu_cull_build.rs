//! Build-script check: shaders/gpu_cull.wgsl matches the host layout
//! (src/render/streaming/gpu_cull/layout.rs).
#[path = "src/render/streaming/gpu_cull/layout.rs"]
mod layout;

use naga::{ArraySize, Module, TypeInner};

pub fn check(module: &Module) -> Result<(), String> {
    let expect = [
        ("params", layout::BINDING_PARAMS),
        ("spheres", layout::BINDING_SPHERES),
        ("args", layout::BINDING_ARGS),
        ("visible", layout::BINDING_VISIBLE),
    ];
    for (name, binding) in expect {
        let (_, variable) = module
            .global_variables
            .iter()
            .find(|(_, v)| v.name.as_deref() == Some(name))
            .ok_or_else(|| format!("`{name}` is not declared"))?;
        let found = variable.binding.as_ref().map(|b| (b.group, b.binding));
        if found != Some((layout::GROUP, binding)) {
            return Err(format!("`{name}` is bound at {found:?}; the host binds group {} binding {binding}", layout::GROUP));
        }
        match (name, &module.types[variable.ty].inner) {
            ("params", TypeInner::Struct { span, .. }) => {
                if module.types[variable.ty].name.as_deref() != Some(layout::PARAMS_NAME) || *span != layout::PARAMS_BYTES {
                    return Err(format!("`params` must be `{}` of {} bytes", layout::PARAMS_NAME, layout::PARAMS_BYTES));
                }
            }
            ("spheres", TypeInner::Array { size: ArraySize::Dynamic, stride, .. }) if *stride == layout::SPHERE_BYTES => {}
            ("args", TypeInner::Array { size: ArraySize::Dynamic, stride: 4, .. }) => {}
            ("visible", TypeInner::Atomic(_)) => {}
            _ => return Err(format!("`{name}` does not match the host layout")),
        }
    }
    let compact = [
        ("run_base", layout::BINDING_RUN_BASE),
        ("compacted", layout::BINDING_COMPACTED),
        ("run_counts", layout::BINDING_RUN_COUNTS),
    ];
    for (name, binding) in compact {
        let found = module.global_variables.iter().find(|(_, v)| v.name.as_deref() == Some(name))
            .and_then(|(_, v)| v.binding.as_ref().map(|b| (b.group, b.binding)));
        if found != Some((layout::COMPACT_GROUP, binding)) {
            return Err(format!("`{name}` is bound at {found:?}; the host binds group {} binding {binding}", layout::COMPACT_GROUP));
        }
    }
    Ok(())
}
