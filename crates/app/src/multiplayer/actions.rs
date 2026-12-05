//! Ordered player requests. No request carries authoritative resources or damage.
use super::*;
use crate::{creative::{self,CreativeState,ToolKind},egui_ui::UiAction,world::inventory::{Item,ItemStack,SlotAddr}};
use crate::world_actions::Action as GameplayAction;
#[derive(Clone,Serialize,Deserialize)]
pub enum Command {
    Scanner(IVec3, world::scanner::commands::Action),
    Inventory(inventory::Command), Factory(world::factory::Action), Chip(world::factory::chips::Action),
    Radio(world::orbital::radio::Action), Receiver(world::orbital::receiver::Action),
    Request(glam::IVec2,world::orbital::Channel), Drop(usize), Lamp,
    Give(Item,u32), Tools(Tools),
    SelectCreativeItem(Item,u32,usize),
    SelectCreativeRow(Vec<Item>),
    /// Leave the death screen; the caller moves the body, which `apply` cannot.
    Respawn,
    /// Reverse the sender's newest creative edit step, or reapply the newest undone one.
    EditHistory(world::edit_history::Direction),
    Resident(u32, world::travel::ResidentAction),
    Study(world::progression::study::Lesson),
    StudyMaterials(world::progression::study::Lesson, bool),
    Gameplay(GameplayAction),
    /// Claim a box of cells for the sender when it overlaps no other claim.
    Claim(IVec3, IVec3),
    /// Undo the sender's journalled edits from this factory step on.
    Rollback(u64),
    /// Let another player edit every claim the sender owns.
    ClaimMember(u8),
}
#[derive(Clone,Serialize,Deserialize)]
pub struct Request {pub sequence:u64,pub command:Command}

/// Transport retries keep their original sequence and must never debit twice.
pub fn admit_sequence(last: u64, incoming: u64) -> Result<bool> {
    if incoming <= last { return Ok(false); }
    ensure!(last.checked_add(1) == Some(incoming), "command gap");
    Ok(true)
}
#[derive(Clone,Serialize,Deserialize)]
pub struct Tools {
    pub tool:u8,pub brush:u8,pub radius:i32,pub area_radius:i32,pub thickness:i32,pub square:bool,
    pub explosion:i32,pub limit:usize,pub hand:f32,pub metres:bool,
    #[serde(default)]
    pub builder_wand: creative::builder_wand::Settings,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub builder_reach: Option<f32>,
}
impl Default for Tools {fn default()->Self{Self::capture(&CreativeState::default())}}
impl Tools {
    pub fn capture(c:&CreativeState)->Self {Self{tool:c.tool as u8,brush:c.brush_shape as u8,radius:c.brush_radius,
        area_radius:c.area_tool.radius,thickness:c.area_tool.thickness,square:c.area_tool.shape==creative::AreaFootprintShape::Square,
        explosion:c.explosion_radius,limit:c.wand_max_blocks,hand:c.hand_size_m,metres:c.size_in_metres,
        builder_wand: c.builder_wand,
        builder_reach: (c.tool == ToolKind::BuildersWand).then_some(c.placement_distance),
    }}
    pub fn validate(&self)->Result<()> {ensure!(self.tool<6&&self.brush<2&&(0..=16).contains(&self.radius)
        &&(0..=16).contains(&self.area_radius)&&(1..=16).contains(&self.thickness)&&(0..=16).contains(&self.explosion)
        &&self.limit<=4096&&self.hand.is_finite()&&(0.25..=8.0).contains(&self.hand)
        &&(1..=creative::builder_wand::MAX_LAYERS).contains(&self.builder_wand.layers)
        &&self.builder_reach.is_none_or(|reach| (2.0..=24.0).contains(&reach)),"invalid tool settings");Ok(())}
    pub fn creative(&self,slot:usize,block:BlockId,scale:VoxelScalePreset)->CreativeState {
        let mut c=CreativeState::default();c.tool=ToolKind::ALL[self.tool as usize];
        c.brush_shape=if self.brush==0 {creative::BrushShape::Cube}else{creative::BrushShape::Sphere};
        c.brush_radius=self.radius;c.area_tool.radius=self.area_radius;c.area_tool.thickness=self.thickness;
        c.area_tool.shape=if self.square {creative::AreaFootprintShape::Square}else{creative::AreaFootprintShape::Circle};
        c.explosion_radius=self.explosion;c.wand_max_blocks=self.limit;c.hand_size_m=self.hand;
        c.size_in_metres=self.metres;c.active_voxel_m=scale.meters();c.selected_slot=slot;
        c.builder_wand = self.builder_wand;
        c.placement_distance = self.builder_reach.unwrap_or(6.0);
        c.assign_hotbar_slot(slot,block);c
    }
}
pub fn from_ui(action:UiAction)->Result<Command,UiAction> {Ok(match action {
    UiAction::Gameplay(a)=>Command::Gameplay(a),
    UiAction::GiveItem(i,n)=>Command::Give(i,n),
    UiAction::SelectCreativeItem(i,n,s)=>Command::SelectCreativeItem(i,n,s),
    UiAction::SelectCreativeRow(items)=>Command::SelectCreativeRow(items),
    UiAction::Respawn=>Command::Respawn,other=>return Err(other),
})}
/// Size and reach rules of `Command::Claim` (cells, eye in cells, metres per cell).
pub fn claim_shape_check(min:IVec3,max:IVec3,eye:glam::Vec3,scale_m:f32)->Result<(),&'static str> {
    let size=max-min+IVec3::ONE;
    if !(size.min_element()>0&&size.x as i64*size.y as i64*size.z as i64<=1_000_000) {return Err("claim too large");}
    let near=eye.clamp(min.as_vec3(),(max+IVec3::ONE).as_vec3());
    if !(eye.is_finite()&&eye.distance(near)*scale_m<=25.0) {return Err("claim out of reach");}
    Ok(())
}
pub fn apply(command:Command,w:&mut World,p:&Player,day:&DayNightCycle,actor:PlayerId,slot:usize,creative:bool,
    tools:&mut Tools,history:&mut world::edit_history::EditHistory,blocks:&mut HashSet<IVec3>,chunks:&mut HashSet<IVec3>)->Result<()> {
    // Claim checks and the journal see the requesting player for the duration of this command only.
    w.claims.actor=Some(format!("player-{actor}"));
    let r=apply_inner(command,w,p,day,actor,slot,creative,tools,history,blocks,chunks);
    w.claims.actor=None;
    r
}
fn apply_inner(command:Command,w:&mut World,p:&Player,day:&DayNightCycle,actor:PlayerId,slot:usize,creative:bool,
    tools:&mut Tools,history:&mut world::edit_history::EditHistory,blocks:&mut HashSet<IVec3>,chunks:&mut HashSet<IVec3>)->Result<()> {
    ensure!(slot<world::inventory::HOTBAR_SLOTS,"invalid hand slot");
    match command {
        Command::Scanner(anchor, action) => {
            world::scanner::commands::apply(w, anchor, p.eye(w.voxel_scale) * w.voxel_scale.meters(), action)?;
            return Ok(());
        }
        Command::Inventory(c)=>{let bench=world::factory::at_bench(w,p.pos);c.apply_world(w,p,bench)?;w.sync_from_inventory();return Ok(());}
        Command::Gameplay(action) => return apply_gameplay(action, w, p, day, slot, blocks, chunks),
        // Flattened variants from earlier clients use the same executor.
        Command::Factory(a) => return apply_gameplay(GameplayAction::Factory(a), w, p, day, slot, blocks, chunks),
        Command::Chip(a) => return apply_gameplay(GameplayAction::Chip(a), w, p, day, slot, blocks, chunks),
        Command::Radio(a) => return apply_gameplay(GameplayAction::Radio(a), w, p, day, slot, blocks, chunks),
        Command::Receiver(a) => return apply_gameplay(GameplayAction::Receiver(a), w, p, day, slot, blocks, chunks),
        Command::Request(cell, channel) => return apply_gameplay(GameplayAction::RequestOrbital(cell, channel), w, p, day, slot, blocks, chunks),
        Command::Lamp=>w.expedition.toggle_lamp(),
        Command::Drop(i) => return apply_gameplay(GameplayAction::DropInventory(i), w, p, day, slot, blocks, chunks),
        Command::Give(item,count)=>{ensure!(creative,"creative grants are disabled by the host");
            ensure!(!matches!(item, Item::Assembled { .. }), "assembled tools must be made at a workbench");
            ensure!(!matches!(item,Item::Bucket(ul) if !world::water_tools::valid_bucket_payload(ul)),"invalid bucket volume");
            ensure!(count>0&&count<=w.inventory.stack_limit(item),"invalid grant quantity");
            ensure!(!matches!(item,Item::Wand{id,..} if id as usize>=w.adventure.wand_bank.len()),"unknown wand");
            w.inventory.try_insert_pack_first(ItemStack::new(item,count));
            w.item_ledger.record(w.item_ledger.seq, 0, world::item_ledger::item_key(&item), count as i32, world::item_ledger::Reason::CreativeGrant);
            w.sync_from_inventory();return Ok(());}
        Command::SelectCreativeItem(item,count,target)=>{
            ensure!(creative,"creative grants are disabled by the host");
            creative::catalogue::select(w,item,count,target)?;
            return Ok(());
        }
        Command::SelectCreativeRow(items)=>{
            ensure!(creative,"creative grants are disabled by the host");
            creative::catalogue::select_row(w,&items)?;
            return Ok(());
        }
        Command::Tools(config)=>{config.validate()?;*tools=config;}
        Command::Respawn=>anyhow::bail!("respawn moves the body; the session handles it"),
        Command::Study(lesson) => return apply_gameplay(GameplayAction::Study(lesson), w, p, day, slot, blocks, chunks),
        Command::StudyMaterials(lesson, research) =>
            return apply_gameplay(GameplayAction::StudyMaterials(lesson, research), w, p, day, slot, blocks, chunks),
        Command::Resident(villager, action) => {
            world::travel::resident_action(w, villager, p.eye(w.voxel_scale) * w.voxel_scale.meters(), action, Some(actor));
            return Ok(());
        }
        Command::Claim(a,b)=>{
            let (min,max)=(a.min(b),a.max(b));
            if let Err(e)=claim_shape_check(min,max,p.eye(w.voxel_scale),w.voxel_scale.meters()) {anyhow::bail!(e);}
            let owner=format!("player-{actor}");
            ensure!(!w.claims.rules.iter().any(|r|min.cmple(r.max).all()&&max.cmpge(r.min).all()),"claim overlaps another");
            w.claims.add(world::claims::ClaimRule{owner,min,max,members:Vec::new()});
            return Ok(());
        }
        Command::ClaimMember(other)=>{
            let me=format!("player-{actor}");
            let who=format!("player-{other}");
            let mut found=false;
            for r in w.claims.rules.iter_mut().filter(|r|r.owner==me) {
                found=true;
                if !r.members.contains(&who) {r.members.push(who.clone());}
            }
            ensure!(found,"no claim owned");
            return Ok(());
        }
        Command::Rollback(since)=>{
            let key=format!("player-{actor}");
            for e in w.claims.rollback(&key,since) {w.set(e.cell,BlockId::from_u32(e.old as u32));blocks.insert(e.cell);}
            return Ok(());
        }
        Command::EditHistory(direction)=>{
            ensure!(creative,"Undo: Creative Only");
            ensure!(history.request(direction),"Edit History Busy");
            return Ok(());
        }
    }
    w.reconcile_legacy_to_inventory();w.sync_from_inventory();Ok(())
}
fn apply_gameplay(
    action: GameplayAction, world: &mut World, player: &Player, day: &DayNightCycle,
    slot: usize, blocks: &mut HashSet<IVec3>, chunks: &mut HashSet<IVec3>,
) -> Result<()> {
    if let Some(block) = action.apply(world, player, day, slot, blocks, chunks)?.selected {
        select(world, slot, block);
    }
    Ok(())
}
fn select(w:&mut World,slot:usize,b:BlockId) {
    if let Some(i)=w.inventory.hotbar.iter().position(|s|s.is_some_and(|s|s.item.placeable_block()==Some(b))) {
        w.inventory.swap_slot_with_hotbar(SlotAddr::Hotbar(i),slot);
    } else if let Some(i)=w.inventory.pack.iter().position(|s|s.is_some_and(|s|s.item.placeable_block()==Some(b))) {
        w.inventory.swap_slot_with_hotbar(SlotAddr::Pack(i),slot);
    }
}
