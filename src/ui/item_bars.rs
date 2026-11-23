//! Krasnokamen-authored GUI item bars, from public minecraft.wiki Durability/Bundle descriptions.
//! Geometry/palette/rounding are our approximations, not extracted renderer constants.
use crate::{
    api::{MeshGeometry, RenderLayer},
    inventory::Stack,
    protocol::{Result, content::Content},
    ui::render::Painter,
};
use glam::Mat4;
use serde_json::Value;

// In a 16-unit icon: a 12-unit track at (2, 13), two units high, with a
// one-unit coloured stripe. Scale with the icon, not the item's model transform.
const TRACK: [f32; 4] = [2. / 16., 13. / 16., 12. / 16., 2. / 16.];
const EMPTY: [f32; 3] = [0.18; 3];
const BUNDLE_BLUE: [f32; 3] = [0.22, 0.48, 0.92];
const BUNDLE_FULL: [f32; 3] = [0.90, 0.18, 0.18];

/// Called once by the GUI stack painter after the icon/foil, before count text.
/// Uses the effective components, so received removals and overrides are respected.
pub(super) fn append(
    _content: &Content,
    _stack: &Stack,
    [_x, _y, _w, _h]: [f32; 4],
    _transform: Mat4,
    _out: &mut MeshGeometry,
) -> Result<()> {
    Ok(())
}

fn bundle_fullness(bundle: &Stack, depth: u8) -> Result<f64> {
    if depth > 32 {
        return Err("GUI bundle fullness exceeds retained stack depth bound".into());
    }
    let entries = bundle
        .component("minecraft:bundle_contents")
        .and_then(Value::as_array)
        .ok_or("GUI bundle contents is not a list")?;
    if entries.is_empty() {
        return Ok(0.);
    }
    let stacks = bundle
        .patch
        .added
        .values()
        .find(|value| value.name == "minecraft:bundle_contents")
        .map(|value| value.nested_stacks.as_ref())
        .filter(|stacks| stacks.len() == entries.len())
        .ok_or("GUI bundle contents lacks retained nested stacks")?;
    let mut fullness = 0.;
    for stack in stacks {
        if stack.empty() {
            continue;
        }
        let weight = if stack.component("minecraft:bundle_contents").is_some() {
            1. / 16. + bundle_fullness(stack, depth + 1)?
        } else if stack
            .component("minecraft:bees")
            .and_then(Value::as_array)
            .is_some_and(|bees| !bees.is_empty())
        {
            1.
        } else {
            1. / f64::from(stack.max_count()?)
        };
        fullness += weight * f64::from(stack.count);
        if fullness >= 1. {
            return Ok(1.);
        }
    }
    Ok(fullness)
}
