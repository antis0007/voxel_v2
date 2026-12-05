//! Isotope separation (parity A08-06): a gas tank in mode 11 runs one `assets/isotopes.ron` row
//! (picked by the node's recipe id). Inputs are spent and outputs added in one step at completion,
//! and every row balances as `inputs == outputs + loss` (loss goes to the waste resource).
use super::{Factory, Kind};
use engine_content::factory_resources::resource_table;
use std::sync::LazyLock;

pub const ISOTOPE_MODE: u32 = 11;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRow {
    name: String,
    inputs: Vec<(String, u32)>,
    outputs: Vec<(String, u32)>,
    ticks: u32,
    power: u32,
    neutrons: u32,
    loss: u32,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTable {
    waste: String,
    neutron: String,
    rows: Vec<RawRow>,
}

pub struct Row {
    pub name: String,
    pub inputs: Vec<(usize, u32)>,
    pub outputs: Vec<(usize, u32)>,
    pub ticks: u32,
    pub power: u32,
    pub loss: u32,
}

pub struct Table {
    pub waste: usize,
    pub rows: Vec<Row>,
}

pub fn build(text: &str) -> Result<Table, String> {
    let raw: RawTable = ron::from_str(text).map_err(|e| e.to_string())?;
    let res = resource_table();
    let id = |k: &str| res.id(k).ok_or_else(|| format!("unknown resource {k}"));
    let waste = id(&raw.waste)?;
    let neutron = id(&raw.neutron)?;
    let mut rows = Vec::new();
    for r in raw.rows {
        let conv = |v: &[(String, u32)]| v.iter().map(|(k, c)| Ok((id(k)?, *c))).collect::<Result<Vec<_>, String>>();
        let inputs = conv(&r.inputs)?;
        let outputs = conv(&r.outputs)?;
        let sum = |v: &[(usize, u32)]| v.iter().map(|x| x.1).sum::<u32>();
        if sum(&inputs) != sum(&outputs) + r.loss {
            return Err(format!("{}: ledger does not balance", r.name));
        }
        let have = inputs.iter().find(|x| x.0 == neutron).map_or(0, |x| x.1);
        if have != r.neutrons || r.ticks == 0 {
            return Err(format!("{}: neutron count or ticks invalid", r.name));
        }
        rows.push(Row { name: r.name, inputs, outputs, ticks: r.ticks, power: r.power, loss: r.loss });
    }
    Ok(Table { waste, rows })
}

pub fn table() -> &'static Table {
    static T: LazyLock<Table> = LazyLock::new(|| {
        build(include_str!("../../../../../assets/isotopes.ron"))
            .unwrap_or_else(|e| panic!("assets/isotopes.ron: {e}"))
    });
    &T
}

pub fn tank(n: &super::Node) -> bool {
    n.kind == Kind::GasTank && n.mode == ISOTOPE_MODE
}

/// One fixed step of every isotope separator. Nothing is spent unless a batch completes.
pub fn run(factory: &mut Factory) {
    let t = table();
    let tank_cells = factory.tank_cells();
    for tank_cell in tank_cells.iter() {
        let Some(n) = factory.nodes.get_mut(tank_cell).filter(|n| tank(n)) else { continue };
        let Some(row) = t.rows.get(n.recipe.unwrap_or(0)) else {
            n.status = "No recipe";
            continue;
        };
        if !n.enabled {
            n.status = "Paused";
            continue;
        }
        let full = row.outputs.iter().any(|&(o, c)| n.output[o] + c > super::CAPACITY)
            || (row.loss > 0 && n.output[t.waste] + row.loss > super::CAPACITY);
        if full {
            n.status = "Output full";
            continue;
        }
        if row.inputs.iter().any(|&(i, c)| n.input[i] < c) {
            n.progress = 0;
            n.status = "Needs input";
            continue;
        }
        if n.energy < row.power {
            n.progress = 0;
            n.status = "Needs power";
            continue;
        }
        n.energy -= row.power;
        n.progress += 1;
        n.status = "Separating";
        n.activity = 1.0;
        if n.progress < row.ticks {
            continue;
        }
        n.progress = 0;
        for &(i, c) in &row.inputs {
            n.input[i] -= c;
        }
        for &(o, c) in &row.outputs {
            n.output[o] += c;
        }
        n.output[t.waste] += row.loss;
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_row_balances() {
        assert!(!super::table().rows.is_empty());
    }
}
