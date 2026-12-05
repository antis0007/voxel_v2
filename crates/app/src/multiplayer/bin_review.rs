//! Ephemeral network replay for bin upgrades and replicated stock.
use super::*;
use crate::world::{
    factory::{self, Kind, bin},
    inventory::{Item, ItemStack, SurvivalInventory},
};
use engine_net::lobby::{
    relay::{Joined, RelayClient, RelayHost},
    wire::Digest,
};

pub(super) const BIN: IVec3 = IVec3::new(0, 192, 0);
const BRICK: Item = Item::Block(BlockId::SearedBrick);
const STOCK: u32 = 620;

pub(super) fn host(address: SocketAddr, world: WorldIdentity, setup: &HostSetup) -> Result<Host> {
    let socket = RelayHost::start(address, link::host_info(&world, setup), world)
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    Ok(Host::Relay(socket))
}

pub(super) fn join(address: SocketAddr, code: &str, digest: Digest) -> Result<(Client, Joined)> {
    let socket = RelayClient::connect(address, code, 0, digest, Instant::now())
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    let joined = socket.joined();
    Ok((Client::Relay(socket), joined))
}

pub(super) fn setup(world: &mut World, player: &mut Player) -> Result<()> {
    ensure!(
        world.voxel_scale == VoxelScalePreset::OneMeter,
        "bin review requires 1 m voxels"
    );
    let mut edits = Vec::new();
    for x in -6..=6 {
        for z in -6..=8 {
            edits.push((BIN + IVec3::new(x, -1, z), BlockId::Stone));
            for y in 0..4 {
                edits.push((BIN + IVec3::new(x, y, z), BlockId::Air));
            }
        }
    }
    world.set_many(&edits);
    let node = factory::fixture_place(world, BIN, Kind::Storage).context("place review bin")?;
    node.mode = bin::MODE;
    node.bin_stock = Some(ItemStack::new(BRICK, STOCK));
    for tier in 0..bin::MAX_TIER {
        for &(item, units) in Kind::Storage.upgrade_cost(tier) {
            ensure!(
                units.is_multiple_of(64),
                "bin review needs whole-item upgrades"
            );
            let (_, remaining) = world
                .inventory
                .try_insert(ItemStack::new(Item::Resource(item as u8), units / 64));
            ensure!(remaining == 0, "bin review upgrade materials did not fit");
        }
    }
    world.sync_from_inventory();
    player.pos = BIN.as_vec3() + Vec3::new(0.5, 0.1, 3.5);
    player.precise_pos = player.pos.as_dvec3();
    factory::action(world, player.pos, factory::Action::SetTarget(BIN, 1));
    ensure!(
        world.factory.nodes.get(&BIN).is_some_and(bin::ejecting),
        "enable review bin ejection"
    );
    Ok(())
}

pub(super) fn upgrade(world: &mut World, player: &Player) -> Result<()> {
    let before = world
        .factory
        .nodes
        .get(&BIN)
        .filter(|node| bin::is_bin(node))
        .context("missing host bin")?;
    let tier = before.upgrade;
    let stock = before.bin_stock;
    let eject = bin::ejecting(before);
    ensure!(
        tier < bin::MAX_TIER && stock == Some(ItemStack::new(BRICK, STOCK)) && eject,
        "unexpected bin state before upgrade"
    );
    let funds = world.expedition.resources;
    crate::world_actions::Action::Factory(factory::Action::UpgradeMachine(BIN)).apply(
        world,
        player,
        &DayNightCycle::default(),
        0,
        &mut HashSet::new(),
        &mut HashSet::new(),
    )?;
    let after = world
        .factory
        .nodes
        .get(&BIN)
        .context("upgrade removed bin")?;
    ensure!(
        bin::is_bin(after)
            && after.upgrade == tier + 1
            && after.bin_stock == stock
            && bin::ejecting(after) == eject,
        "upgrade did not preserve bin state or reach the next tier"
    );
    for &(item, units) in Kind::Storage.upgrade_cost(tier) {
        ensure!(
            funds[item].checked_sub(units) == Some(world.expedition.resources[item]),
            "upgrade did not debit the configured cost for resource {item}"
        );
    }
    Ok(())
}

fn inventory_view(inv: &SurvivalInventory) -> serde_json::Value {
    serde_json::json!({
        "packSlots": inv.pack.len(),
        "torches": inv.count_item(Item::Block(BlockId::Torch)),
        "coal": inv.count_item(Item::Resource(3)),
    })
}

pub(super) fn report(world: &World, guest: Option<&SurvivalInventory>) -> Result<()> {
    let Some(node) = world.factory.nodes.get(&BIN) else {
        return Ok(());
    };
    ensure!(bin::is_bin(node), "unexpected bin mode");
    let bricks = |stock: Option<ItemStack>| -> Result<u32> {
        match stock {
            Some(stack) if stack.item == BRICK => Ok(stack.count),
            Some(stack) => anyhow::bail!("unexpected bin review item {:?}", stack.item),
            None => Ok(0),
        }
    };
    let ledger = serde_json::json!({
        "tier": node.upgrade,
        "name": bin::name(node.upgrade),
        "capacity": bin::capacity(node.upgrade),
        "stock": bricks(node.bin_stock)?,
        "autoEject": bin::ejecting(node),
        "cursor": bricks(world.inventory.cursor)?,
        "inventory": inventory_view(&world.inventory),
        "guestInventory": guest.map(inventory_view),
    });
    eprintln!("[bin-network] ledger={ledger}");
    Ok(())
}
