//! Player trade with walled cities.
//!
//! The city ledger is a stateless replay (`engine_worldgen::civilization::city::economy`).
//! The only saved state is what the player did to it: one merged `Deal` per city per day,
//! plus the credit each city owes the player. Both persist in `FILE` beside the world, so
//! the save format is unchanged and a world without the file simply has untouched cities.
use super::inventory::{Item, ItemStack};
use super::World;
use anyhow::{Context, Result, ensure};
use engine_worldgen::civilization::city::{self, economy::{self, Deal, Ledger}};
use glam::Vec3;
use std::{collections::BTreeMap, path::Path};

pub const FILE: &str = "cities.vxc";
const MAGIC: &[u8; 8] = b"VXCTY001";
const MAX_DEALS: usize = 8192;
/// Meal-days in one food item, and ledger goods in one of anything else.
const FOOD_PER_ITEM: i32 = 20;
const GOODS_PER_ITEM: i32 = 4;
const REACH_M: f32 = 40.0;

#[derive(Clone, Debug, Default)]
pub struct State {
    pub deals: Vec<Deal>,
    /// Credit each city owes the player, by city id.
    pub credit: BTreeMap<u32, u32>,
}

pub enum Op<'a> {
    Report,
    Sell { item: &'a str, count: u32 },
    Buy { count: u32 },
}

fn today(world: &World) -> u32 {
    (world.farming.clock / super::travel::DAY_TICKS) as u32
}

/// Publishes the saved deals to the ledger replay. Call after a load or a new deal.
pub fn publish(state: &State) {
    economy::set_deals(state.deals.clone());
}

/// Credit the city pays per food item: one when the granary is full, six in a famine.
fn food_price(l: Ledger) -> i32 {
    if l.hunger > 0 {
        6
    } else if l.food < l.residents * 5 {
        4
    } else if l.food < l.residents * 15 {
        2
    } else {
        1
    }
}

fn record(state: &mut State, deal: Deal) {
    match state.deals.iter_mut().find(|d| d.city == deal.city && d.day == deal.day) {
        Some(d) => {
            d.food += deal.food;
            d.goods += deal.goods;
            d.coin += deal.coin;
        }
        None => state.deals.push(deal),
    }
    publish(state);
}

fn give(world: &mut World, item: Item, count: u32) -> u32 {
    let limit = world.inventory.stack_limit(item).max(1);
    let mut given = 0;
    while given < count {
        let (inserted, remaining) = world.inventory.try_insert_pack_first(ItemStack::new(item, (count - given).min(limit)));
        given += inserted;
        if remaining > 0 || inserted == 0 {
            break;
        }
    }
    world.sync_from_inventory();
    given
}

/// Runs one trade op for a player standing at `feet` (metres). The text is the chat reply.
pub fn apply(world: &mut World, feet: Vec3, op: Op, resolve: impl Fn(&str) -> Option<Item>) -> Result<String, String> {
    let cfg = world.sample_config();
    let place = city::at(&cfg, glam::Vec2::new(feet.x, feet.z), REACH_M).ok_or("No walled town within reach")?;
    let day = today(world);
    let books = economy::ledger(place, day);
    let census = economy::census_of(place);
    let credit = world.city_trade.credit.get(&place.id).copied().unwrap_or(0);
    let price = food_price(books);
    match op {
        Op::Report => Ok(format!(
            "{} · {} of {} houses · Granary {} · Treasury {} · Mood {} · {:?} day · Credit {credit} · Food sells for {price}, bread costs {}",
            place.tier.name(), books.residents, census.houses, books.food, books.coin, books.mood, books.today, price * 2 + 1,
        )),
        Op::Sell { item, count } => {
            let item = resolve(item).ok_or("Unknown item")?;
            let food = matches!(item, Item::Food(f) if !f.is_potion());
            let unit = if food { price } else { 1 };
            // The treasury pays; a broke city can only take what it can afford.
            let count = count.min(world.inventory.count_item(item)).min((books.coin / unit).max(0) as u32);
            if count == 0 {
                return Err(if books.coin < unit { "The treasury is empty".into() } else { format!("No {} to sell", item.name()) });
            }
            if !world.inventory.remove_item(item, count) {
                return Err(format!("No {} to sell", item.name()));
            }
            world.sync_from_inventory();
            let paid = unit * count as i32;
            let n = count as i32;
            record(&mut world.city_trade, Deal {
                city: place.id, day, coin: -paid,
                food: if food { n * FOOD_PER_ITEM } else { 0 },
                goods: if food { 0 } else { n * GOODS_PER_ITEM },
            });
            *world.city_trade.credit.entry(place.id).or_default() += paid as u32;
            Ok(format!("Sold: {} × {count} · Credit {}", item.name(), credit + paid as u32))
        }
        Op::Buy { count } => {
            let cost = (price * 2 + 1) as u32;
            // The city keeps five days of grain for itself.
            let spare = ((books.food - books.residents * 5) / FOOD_PER_ITEM).max(0) as u32;
            let count = count.min(credit / cost).min(spare);
            if count == 0 {
                return Err(if spare == 0 { "The granary has none to spare".into() } else { format!("Bread costs {cost} credit; you have {credit}") });
            }
            let bread = Item::Food(super::inventory::FoodKind::Bread);
            let given = give(world, bread, count);
            if given == 0 {
                return Err("Pack full".into());
            }
            let paid = cost * given;
            record(&mut world.city_trade, Deal { city: place.id, day, food: -(given as i32) * FOOD_PER_ITEM, goods: 0, coin: paid as i32 });
            world.city_trade.credit.insert(place.id, credit - paid);
            Ok(format!("Bought: Bread × {given} · Credit {}", credit - paid))
        }
    }
}

fn hash(b: &[u8]) -> u64 {
    b.iter().fold(0xcbf2_9ce4_8422_2325, |h, &v| (h ^ v as u64).wrapping_mul(0x0100_0000_01b3))
}

pub fn encode(state: &State) -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    let deals = &state.deals[state.deals.len().saturating_sub(MAX_DEALS)..];
    out.extend_from_slice(&(deals.len() as u32).to_le_bytes());
    for d in deals {
        for v in [d.city, d.day, d.food as u32, d.goods as u32, d.coin as u32] {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }
    out.extend_from_slice(&(state.credit.len().min(MAX_DEALS) as u32).to_le_bytes());
    for (city, credit) in state.credit.iter().take(MAX_DEALS) {
        out.extend_from_slice(&city.to_le_bytes());
        out.extend_from_slice(&credit.to_le_bytes());
    }
    let sum = hash(&out);
    out.extend_from_slice(&sum.to_le_bytes());
    out
}

pub fn decode(bytes: &[u8]) -> Result<State> {
    ensure!(bytes.len() >= 24 && bytes.get(..8) == Some(MAGIC.as_slice()), "Unsupported city file");
    let end = bytes.len() - 8;
    ensure!(hash(&bytes[..end]) == u64::from_le_bytes(bytes[end..].try_into()?), "City file checksum mismatch");
    let mut at = 8;
    let mut u32_ = || -> Result<u32> {
        let v = bytes.get(at..at + 4).filter(|_| at + 4 <= end).context("Truncated city file")?;
        at += 4;
        Ok(u32::from_le_bytes(v.try_into()?))
    };
    let mut state = State::default();
    let deals = u32_()? as usize;
    ensure!(deals <= MAX_DEALS, "Too many city deals");
    for _ in 0..deals {
        state.deals.push(Deal { city: u32_()?, day: u32_()?, food: u32_()? as i32, goods: u32_()? as i32, coin: u32_()? as i32 });
    }
    let credits = u32_()? as usize;
    ensure!(credits <= MAX_DEALS, "Too many city credits");
    for _ in 0..credits {
        let city = u32_()?;
        state.credit.insert(city, u32_()?);
    }
    ensure!(at == end, "Trailing bytes in city file");
    Ok(state)
}

/// Missing reads as untouched cities; a damaged file is reported and ignored.
pub fn load(world: &mut World, dir: &Path) {
    let path = dir.join(FILE);
    world.city_trade = match std::fs::read(&path).ok().map(|bytes| decode(&bytes)) {
        Some(Ok(state)) => state,
        Some(Err(e)) => {
            eprintln!("[cities] Ignoring {}: {e:#}", path.display());
            State::default()
        }
        None => State::default(),
    };
    publish(&world.city_trade);
}

/// Replaces the file through a synced temporary so a crash keeps the old one.
pub fn save(dir: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let path = dir.join(FILE);
    let tmp = dir.join(format!("{FILE}.tmp"));
    let mut file = std::fs::File::create(&tmp).with_context(|| format!("Cannot create {}", tmp.display()))?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&tmp, &path).with_context(|| format!("Cannot publish {}", path.display()))?;
    #[cfg(unix)]
    std::fs::File::open(dir)?.sync_all()?;
    Ok(())
}
