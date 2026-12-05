//! Shared additive-then-multiplicative modifier evaluator.
#[derive(Clone,Debug,serde::Serialize,serde::Deserialize)]
pub struct Effect { pub stat: String, pub add: f32, pub multiply: f32 }
/// Resolve active rules in definition order using the caller's target context.
pub fn resolve_rules<R, C>(
    rules: impl IntoIterator<Item = R>,
    context: C,
    mut ranks: impl FnMut(&R, &C) -> usize,
) -> impl Iterator<Item = (R, usize)> {
    rules.into_iter().filter_map(move |rule| {
        let count = ranks(&rule, &context);
        (count != 0).then_some((rule, count))
    })
}

/// Expand one rank per attached ID in definition order, then apply the shared stat rule.
/// Callers validate eligibility and limits before committing attachments.
pub fn evaluate_attachments<'a>(
    stat: &str,
    base: f32,
    attached: &[String],
    definitions: impl IntoIterator<Item = (&'a str, &'a [Effect])>,
) -> f32 {
    let effects = resolve_rules(definitions, attached, |&(id, _), keys| {
        keys.iter().filter(|key| key.as_str() == id).count()
    })
    .flat_map(|((_, effects), ranks)| (0..ranks).flat_map(move |_| effects.iter()));
    evaluate(stat, base, effects)
}

pub fn evaluate<'a>(stat:&str,base:f32,effects:impl IntoIterator<Item=&'a Effect>)->f32 {
    let (mut add,mut multiply)=(0.0,1.0);
    for e in effects {if e.stat==stat {add+=e.add;multiply*=e.multiply;}}
    ((base+add)*multiply).max(0.0)
}
