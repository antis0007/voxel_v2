//! Aggregate city economy with no stored state.
//!
//! A city's ledger on day `D` is a deterministic replay from day 0: a dozen integer
//! operations per day driven by the layout census, the season and keyed weather rolls.
//! The last ledger is memoized per thread, so the usual query (same day, or the next one)
//! is a cache hit or a single step, and a cold query for year 100 is a few microseconds.
//! Nothing is saved and every peer derives the same ledger, so the economy cannot desync
//! or corrupt a save. Citizens read it to decide what today looks like.
use super::*;

pub const YEAR_DAYS: u32 = 96;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Day {
    Ordinary,
    /// A caravan is in: goods sold, grain bought, everyone but the farmers at the stalls.
    Market,
    /// Full granary and good spirits: work stops early and the plaza fills.
    Festival,
    /// The granary is empty: bread lines at the market, farmers work through the day.
    Famine,
}

/// What the layout offers. Counted once per city.
#[derive(Clone, Copy, Debug, Default)]
pub struct Census {
    pub houses: i32,
    pub farms: i32,
    pub markets: i32,
    pub halls: i32,
    /// Houses by trade, indexed like `citizens::Trade`.
    pub trades: [i32; 4],
}

#[derive(Clone, Copy, Debug)]
pub struct Ledger {
    pub day: u32,
    /// Occupied houses; one citizen each.
    pub residents: i32,
    pub food: i32,
    pub goods: i32,
    pub coin: i32,
    /// Consecutive days someone went unfed.
    pub hunger: i32,
    /// -10 (riot weather) to 10 (festival weather).
    pub mood: i32,
    pub today: Day,
}

fn census(city: City) -> Census {
    let n = city.tier.blocks();
    let mut c = Census::default();
    for cj in -n..=n {
        for ci in -n..=n {
            match city.block_use(ci, cj) {
                BlockUse::Farm => c.farms += 1,
                BlockUse::Market => c.markets += 1,
                BlockUse::Guildhall => c.halls += 1,
                BlockUse::Homes => {
                    for k in 0..4 {
                        let h = city.lot_hash(ci * 2 + (k & 1), cj * 2 + (k >> 1));
                        if h % 9 != 0 {
                            c.houses += 1;
                            c.trades[((h >> 12) & 3) as usize] += 1;
                        }
                    }
                }
                _ => {}
            }
        }
    }
    c
}

fn founding(c: Census) -> Ledger {
    let residents = c.houses * 3 / 4;
    Ledger { day: 0, residents, food: residents * 12, goods: 0, coin: c.houses * 4, hunger: 0, mood: 2, today: Day::Ordinary }
}

/// One day. Integer arithmetic only; every roll is keyed on `(city seed, day)`.
fn step(city: City, c: Census, mut l: Ledger) -> Ledger {
    let day = l.day + 1;
    let roll = crate::hash_u32(city.seed ^ 0x0EC0_0000 ^ day.wrapping_mul(0x9e37_79b9));
    // Rounded up, so a nearly empty town still has someone in the fields.
    let share = |trade: usize| (c.trades[trade] * l.residents + c.houses - 1) / c.houses.max(1);

    // Fields: lean in winter, heavy at harvest; drought, blight and bumper days on top.
    let half_year = YEAR_DAYS as i32 / 2;
    let warmth = (half_year - ((day % YEAR_DAYS) as i32 - half_year).abs()) * 2; // 0..96
    let weather = match roll % 100 { 0..=7 => 30, 8..=15 => 60, 91.. => 150, _ => 100 };
    let hands = share(0).min(c.farms * 10) + if l.today == Day::Famine { share(3) / 2 } else { 0 };
    // Whole years run lean or fat, so hardship arrives in spells rather than single days.
    let year = crate::hash_u32(city.seed ^ 0x0EA2_0000 ^ (day / YEAR_DAYS)) % 6;
    let climate = match year { 0 => 45, 1 => 75, 5 => 125, _ => 100 };
    l.food += hands * (30 + warmth * 3 / 2) * weather / 100 * climate * 8 / 10_000;

    // Workshops and counting houses; stalls limit how much reaches a buyer.
    l.goods += (share(1) * 2 + share(2)).min(c.markets * 40 + c.halls * 20);
    let used = (l.residents / 2).min(l.goods);
    l.goods -= used;

    // Caravans call about one day in five, and hurry to a hungry city that can pay.
    let caravan = (roll >> 8) % 5 == 0 || (l.hunger > 0 && l.coin > l.residents && (roll >> 8) % 2 == 0);
    if caravan {
        // A caravan carries only so much, and grain is dear in a lean year.
        let sold = l.goods.min(c.markets * 25 + 20);
        l.coin += sold;
        l.goods -= sold;
        // Grain beyond three weeks' keep is sold on.
        let spare = (l.food - l.residents * 20).max(0) / 2;
        l.food -= spare;
        l.coin += spare;
        let price = if climate < 100 || weather < 100 { 3 } else { 2 };
        let bought = (l.residents * 10 - l.food).max(0).min(l.coin / price);
        l.food += bought;
        l.coin -= bought * price;
    }

    // Walls, wells and watchmen are paid for daily; unsold stock spoils slowly.
    l.coin -= (l.residents / 8).min((l.coin - l.residents).max(0));
    l.goods -= l.goods / 20;
    let eaten = l.food.min(l.residents);
    let short = l.residents - eaten;
    l.food -= eaten;
    l.hunger = if short > 0 { (l.hunger + 1).min(10) } else { (l.hunger - 1).max(0) };
    l.mood = (l.mood + if short > 0 { -2 } else { 1 } - i32::from(used * 4 < l.residents && l.mood > 4)).clamp(-10, 10);

    l.today = if short > 0 && l.hunger >= 2 {
        Day::Famine
    } else if l.mood >= 6 && l.food > l.residents * 8 && (roll >> 16) % 6 == 0 {
        l.food -= l.residents / 2;
        l.mood -= 3;
        Day::Festival
    } else if caravan {
        Day::Market
    } else {
        Day::Ordinary
    };

    // Households leave a hungry city and fill a well-fed one.
    if l.hunger >= 4 {
        l.residents -= (l.residents / 60).max(1);
    } else if l.food > l.residents * 4 && l.mood > -5 && l.residents < c.houses {
        l.residents += (c.houses / 60).max(1);
    }
    l.residents = l.residents.clamp(c.houses / 8, c.houses);
    l.food = l.food.min(l.residents * 45 + c.halls * 200);
    // The treasury holds about two months of grain money; the rest goes into works and feasts.
    l.coin = l.coin.min(l.residents * 60);
    l.day = day;
    l
}

/// A player's net trade with one city on one day, applied to that day's closing books.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Deal {
    pub city: u32,
    pub day: u32,
    pub food: i32,
    pub goods: i32,
    pub coin: i32,
}

/// The only input the replay takes from outside worldgen. The app owns and saves the
/// list; a new generation makes every warm ledger replay with the deals folded in.
static DEALS: std::sync::RwLock<(u64, Vec<Deal>)> = std::sync::RwLock::new((0, Vec::new()));

pub fn set_deals(mut deals: Vec<Deal>) {
    deals.sort_by_key(|d| d.day);
    let mut slot = DEALS.write().unwrap_or_else(|e| e.into_inner());
    if slot.1 != deals {
        *slot = (slot.0 + 1, deals);
    }
}

fn settle(city: City, mut l: Ledger, deals: &[Deal]) -> Ledger {
    for d in deals.iter().filter(|d| d.day == l.day && d.city == city.id) {
        l.food = (l.food + d.food).max(0);
        l.goods = (l.goods + d.goods).max(0);
        l.coin = (l.coin + d.coin).max(0);
    }
    l
}

type Entry = (u32, u32, Census, Ledger, u64);
thread_local! {
    static WARM: RefCell<Vec<Entry>> = const { RefCell::new(Vec::new()) };
}

pub fn census_of(city: City) -> Census {
    ledger_with(city, None).0
}

/// The city's books at the end of `day`.
pub fn ledger(city: City, day: u32) -> Ledger {
    ledger_with(city, Some(day)).1
}

fn ledger_with(city: City, day: Option<u32>) -> (Census, Ledger) {
    WARM.with(|warm| {
        let mut warm = warm.borrow_mut();
        let slot = match warm.iter().position(|e| e.0 == city.id && e.1 == city.seed) {
            Some(i) => i,
            None => {
                if warm.len() >= 16 {
                    warm.remove(0);
                }
                let c = census(city);
                warm.push((city.id, city.seed, c, founding(c), u64::MAX));
                warm.len() - 1
            }
        };
        let (_, _, c, l, seen) = &mut warm[slot];
        if let Some(day) = day {
            let deals = DEALS.read().unwrap_or_else(|e| e.into_inner());
            let mine = deals.1.iter().any(|d| d.city == city.id);
            if l.day > day || (*seen != deals.0 && (mine || *seen == u64::MAX)) {
                *l = settle(city, founding(*c), &deals.1);
            }
            *seen = deals.0;
            while l.day < day {
                *l = step(city, *c, *l);
                if mine {
                    *l = settle(city, *l, &deals.1);
                }
            }
        }
        (*c, *l)
    })
}

/// Whether the house with this lot hash is lived in today. Houses empty and refill in a
/// fixed order, so the same families are the first to leave and the last to return.
pub(super) fn occupied(c: Census, l: Ledger, lot_hash: u32) -> bool {
    ((lot_hash >> 16) & 1023) as i32 * c.houses.max(1) < l.residents * 1024
}
