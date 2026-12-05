//! Zone ownership grid for pocket regions. Pure data; no I/O. Realm travel loads the table and
//! reads the switch; the ticket hand-off (`hand_off`, `Redeemed`) is not yet called by it.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ZoneId(pub u16);

/// Square cells of `cell` metres; each cell is owned by one zone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ZoneGrid {
    pub cell: i32,
    pub cols: i32,
    pub rows: i32,
    pub owners: Vec<ZoneId>,
    /// Zone a pocket returns to when left.
    pub parent: Option<ZoneId>,
}

impl ZoneGrid {
    pub fn owner_of(&self, x: i32, z: i32) -> Option<ZoneId> {
        if self.cell <= 0 {
            return None;
        }
        let (cx, cz) = (x.div_euclid(self.cell), z.div_euclid(self.cell));
        if cx < 0 || cz < 0 || cx >= self.cols || cz >= self.rows {
            return None;
        }
        self.owners.get((cz * self.cols + cx) as usize).copied()
    }

    /// `(from, to)` owners when a move crosses a zone border; `None` if both ends share an owner or leave the grid.
    pub fn crossing(&self, from: (i32, i32), to: (i32, i32)) -> Option<(ZoneId, ZoneId)> {
        let (a, b) = (self.owner_of(from.0, from.1)?, self.owner_of(to.0, to.1)?);
        (a != b).then_some((a, b))
    }
}

static ZONES_ENABLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// System switch for zone hand-off; default off.
pub fn zones_enabled() -> bool {
    ZONES_ENABLED.load(std::sync::atomic::Ordering::Relaxed)
}

pub fn set_zones_enabled(on: bool) {
    ZONES_ENABLED.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Reads the `enabled` field and applies the `cell`, `cols`, `rows`, `owners`, `parent` grid
/// from a zones.ron text (flat tuple form). Bounded: grids over 4096 cells are rejected.
pub fn parse_zones(text: &str) -> Option<(bool, ZoneGrid)> {
    fn field<'a>(t: &'a str, k: &str) -> Option<&'a str> {
        let i = t.find(&format!("{k}:"))? + k.len() + 1;
        let rest = t[i..].trim_start();
        let end = rest.find([',', ')']).unwrap_or(rest.len());
        Some(rest[..end].trim())
    }
    let enabled = field(text, "enabled")? == "true";
    let cell: i32 = field(text, "cell")?.parse().ok()?;
    let cols: i32 = field(text, "cols")?.parse().ok()?;
    let rows: i32 = field(text, "rows")?.parse().ok()?;
    if cell <= 0 || cols <= 0 || rows <= 0 || cols.checked_mul(rows)? > 4096 {
        return None;
    }
    let o = text.find("owners:")?;
    let list = &text[o..];
    let list = &list[list.find('[')? + 1..list.find(']')?];
    let owners = list.split(',').filter(|s| !s.trim().is_empty())
        .map(|s| s.trim().parse::<u16>().ok().map(ZoneId)).collect::<Option<Vec<_>>>()?;
    if owners.len() != (cols * rows) as usize {
        return None;
    }
    // `parent: Some(3)` names the zone a pocket returns to; `None` or absent means a top-level grid.
    let parent = field(text, "parent").and_then(|v| v.strip_prefix("Some(")).and_then(|v| v.trim().parse::<u16>().ok()).map(ZoneId);
    Some((enabled, ZoneGrid { cell, cols, rows, owners, parent }))
}

/// Loads zones.ron text: sets the system switch from `enabled` (off when unparsable).
pub fn apply_zones(text: &str) -> Option<ZoneGrid> {
    let parsed = parse_zones(text);
    set_zones_enabled(parsed.as_ref().is_some_and(|(on, _)| *on));
    parsed.map(|(_, grid)| grid)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TicketError {
    TooLarge,
    BadSignature,
    WrongZone,
    Expired,
    Replayed,
}

/// Receiver-side record of redeemed tickets, keyed `(issued_step, player_id)`, so a ticket works once.
/// Entries older than the ticket age limit are dropped on each redeem, which bounds the set.
#[derive(Clone, Debug, Default)]
pub struct Redeemed(std::collections::BTreeSet<(u64, u64)>);

impl Redeemed {
    /// Verifies the ticket for zone `at`, then rejects it if it was already redeemed.
    pub fn redeem(&mut self, key: &[u8; 32], ticket: &TransferTicket, at: ZoneId, now_step: u64) -> Result<(), TicketError> {
        verify(key, ticket, at, now_step)?;
        self.0 = self.0.split_off(&(now_step.saturating_sub(MAX_AGE_STEPS), 0));
        if !self.0.insert((ticket.issued_step, ticket.player_id)) {
            return Err(TicketError::Replayed);
        }
        Ok(())
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

const MAX_INVENTORY: usize = 1 << 20;
const MAX_AGE_STEPS: u64 = 1200;

/// Player hand-off between zone owners; the inventory blob is covered by the signature.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransferTicket {
    pub player_id: u64,
    pub from_zone: ZoneId,
    pub to_zone: ZoneId,
    pub issued_step: u64,
    pub nonce: u64,
    pub inventory_blob: Vec<u8>,
    pub signature: [u8; 64],
}

impl TransferTicket {
    fn message(&self) -> Vec<u8> {
        let mut m = Vec::with_capacity(32 + self.inventory_blob.len());
        m.extend_from_slice(&self.player_id.to_le_bytes());
        m.extend_from_slice(&self.from_zone.0.to_le_bytes());
        m.extend_from_slice(&self.to_zone.0.to_le_bytes());
        m.extend_from_slice(&self.issued_step.to_le_bytes());
        m.extend_from_slice(&self.nonce.to_le_bytes());
        m.extend_from_slice(&self.inventory_blob);
        m
    }
}

pub fn seal(key: &[u8; 32], mut ticket: TransferTicket) -> Result<TransferTicket, TicketError> {
    use ed25519_dalek::Signer;
    if ticket.inventory_blob.len() > MAX_INVENTORY {
        return Err(TicketError::TooLarge);
    }
    ticket.signature = ed25519_dalek::SigningKey::from_bytes(key).sign(&ticket.message()).to_bytes();
    Ok(ticket)
}

/// Seals a ticket carrying the player's inventory when `from`→`to` crosses a border. Off when the switch is off.
pub fn hand_off(key: &[u8; 32], grid: &ZoneGrid, player_id: u64, from: (i32, i32), to: (i32, i32),
    step: u64, inventory_blob: Vec<u8>) -> Option<Result<TransferTicket, TicketError>> {
    if !zones_enabled() {
        return None;
    }
    let (from_zone, to_zone) = grid.crossing(from, to)?;
    Some(seal(key, TransferTicket { player_id, from_zone, to_zone, issued_step: step,
        nonce: step ^ player_id.rotate_left(17), inventory_blob, signature: [0; 64] }))
}

pub fn verify(key: &[u8; 32], ticket: &TransferTicket, at: ZoneId, now_step: u64) -> Result<(), TicketError> {
    use ed25519_dalek::Verifier;
    if ticket.inventory_blob.len() > MAX_INVENTORY {
        return Err(TicketError::TooLarge);
    }
    if ticket.to_zone != at {
        return Err(TicketError::WrongZone);
    }
    if now_step.saturating_sub(ticket.issued_step) > MAX_AGE_STEPS {
        return Err(TicketError::Expired);
    }
    let public = ed25519_dalek::SigningKey::from_bytes(key).verifying_key();
    let sig = ed25519_dalek::Signature::from_bytes(&ticket.signature);
    public.verify(&ticket.message(), &sig).map_err(|_| TicketError::BadSignature)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticket_round_trip() {
        let t = TransferTicket { player_id: 1, from_zone: ZoneId(1), to_zone: ZoneId(2), issued_step: 5,
            nonce: 9, inventory_blob: vec![1, 2, 3], signature: [0; 64] };
        let mut s = seal(&[7; 32], t).unwrap();
        assert_eq!(verify(&[7; 32], &s, ZoneId(2), 6), Ok(()));
        s.inventory_blob[0] = 9;
        assert_eq!(verify(&[7; 32], &s, ZoneId(2), 6), Err(TicketError::BadSignature));
    }

    #[test]
    fn owner_lookup() {
        let g = ZoneGrid { cell: 16, cols: 2, rows: 1, owners: vec![ZoneId(1), ZoneId(2)], parent: None };
        assert_eq!(g.owner_of(17, 3), Some(ZoneId(2)));
        assert_eq!(g.owner_of(-1, 0), None);
    }
}
