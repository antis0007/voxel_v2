//! Build-script check: the terrain material table declared in WGSL matches
//! the host layout (src/render/terrain_material_table/layout.rs).
#[path = "src/render/terrain_material_table/layout.rs"]
mod layout;

use layout::Field;
use naga::{AddressSpace, ArraySize, Module, ScalarKind, StorageAccess, TypeInner, VectorSize};

pub fn check(module: &Module) -> Result<(), String> {
    let table = layout::TABLE_NAME;
    let (_, variable) = module
        .global_variables
        .iter()
        .find(|(_, variable)| variable.name.as_deref() == Some(table))
        .ok_or_else(|| format!("`{table}` is not declared"))?;
    let binding = variable.binding.as_ref().map(|b| (b.group, b.binding));
    if binding != Some((layout::GROUP, layout::BINDING)) {
        return Err(format!(
            "`{table}` is bound at {binding:?}; the host binds group {} binding {}",
            layout::GROUP,
            layout::BINDING
        ));
    }
    if variable.space != (AddressSpace::Storage { access: StorageAccess::LOAD }) {
        return Err(format!("`{table}` must be a read-only storage buffer"));
    }
    let TypeInner::Array { base, size: ArraySize::Dynamic, stride } = module.types[variable.ty].inner
    else {
        return Err(format!("`{table}` must be a runtime-sized array of rows"));
    };
    let row = &module.types[base];
    let TypeInner::Struct { ref members, span } = row.inner else {
        return Err(format!("`{table}` rows must be a struct"));
    };
    if row.name.as_deref() != Some(layout::ROW_NAME) {
        return Err(format!("`{table}` rows must be `{}`", layout::ROW_NAME));
    }
    if span != layout::ROW_BYTES || stride != layout::ROW_BYTES {
        return Err(format!(
            "`{}` is {span} bytes (stride {stride}); the host row is {}",
            layout::ROW_NAME,
            layout::ROW_BYTES
        ));
    }
    let declared: Vec<_> = members
        .iter()
        .map(|member| {
            let field = match module.types[member.ty].inner {
                TypeInner::Vector { size: VectorSize::Tri, scalar }
                    if scalar.kind == ScalarKind::Float && scalar.width == 4 => Some(Field::Vec3F32),
                TypeInner::Scalar(scalar) if scalar.width == 4 => match scalar.kind {
                    ScalarKind::Float => Some(Field::F32),
                    ScalarKind::Uint => Some(Field::U32),
                    _ => None,
                },
                _ => None,
            };
            (member.name.as_deref().unwrap_or(""), member.offset, field)
        })
        .collect();
    let expected: Vec<_> = layout::ROW_FIELDS
        .iter()
        .map(|&(name, offset, field)| (name, offset, Some(field)))
        .collect();
    if declared != expected {
        return Err(format!(
            "`{}` fields differ from the host row\n  WGSL: {declared:?}\n  host: {expected:?}",
            layout::ROW_NAME
        ));
    }
    Ok(())
}
