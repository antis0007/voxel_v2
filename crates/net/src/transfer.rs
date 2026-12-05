//! One ordered, checksummed transfer per peer. Callers own pacing and timeout.
use crate::protocol::ProtocolError;
pub const MAX_TRANSFER: usize = 16 * 1024 * 1024;
const CHUNK: usize = 880;
const HASH_SEED: u64 = 0xcbf29ce484222325;

pub fn checksum(bytes: &[u8]) -> u64 {
    extend_checksum(HASH_SEED, bytes)
}

fn extend_checksum(hash: u64, bytes: &[u8]) -> u64 {
    bytes.iter().fold(hash, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x100000001b3)
    })
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManifestEntry {
    pub path: String,
    pub hash: u64,
    pub len: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AssetManifest {
    pub entries: Vec<ManifestEntry>,
}

const MAX_MANIFEST_ENTRIES: usize = 4096;
const MAX_PATH: usize = 200;

/// Relative `assets/`-style path: no absolute, no `..`, no backslash, no empty parts.
pub fn valid_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= MAX_PATH
        && !path.starts_with('/')
        && !path.contains('\\')
        && !path.contains(':')
        && !path.contains('\0')
        && path.split('/').all(|p| !p.is_empty() && p != "." && p != "..")
}

impl ManifestEntry {
    pub fn verify(&self, blob: &[u8]) -> bool {
        blob.len() == self.len as usize && checksum(blob) == self.hash
    }
}

impl AssetManifest {
    pub fn build(files: &[(String, Vec<u8>)]) -> Self {
        let mut entries: Vec<ManifestEntry> = files
            .iter()
            .filter(|(p, b)| valid_path(p) && b.len() <= MAX_TRANSFER)
            .map(|(p, b)| ManifestEntry { path: p.clone(), hash: checksum(b), len: b.len() as u32 })
            .collect();
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        entries.truncate(MAX_MANIFEST_ENTRIES);
        Self { entries }
    }

    pub fn root(&self) -> u64 {
        self.entries.iter().fold(HASH_SEED, |h, e| {
            let h = extend_checksum(h, e.path.as_bytes());
            let h = extend_checksum(h, b"|");
            let h = extend_checksum(h, &e.hash.to_le_bytes());
            extend_checksum(h, &e.len.to_le_bytes())
        })
    }

    /// Entries whose hash is not in `cached`.
    pub fn missing(&self, cached: &[u64]) -> Vec<&ManifestEntry> {
        self.entries.iter().filter(|e| !cached.contains(&e.hash)).collect()
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&(self.entries.len() as u32).to_le_bytes());
        for e in &self.entries {
            out.extend_from_slice(&(e.path.len() as u16).to_le_bytes());
            out.extend_from_slice(e.path.as_bytes());
            out.extend_from_slice(&e.hash.to_le_bytes());
            out.extend_from_slice(&e.len.to_le_bytes());
        }
        out
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        const BAD: ProtocolError = ProtocolError("bad asset manifest");
        let mut at = 0usize;
        let mut take = |n: usize| -> Result<&[u8], ProtocolError> {
            let end = at.checked_add(n).ok_or(BAD)?;
            let s = bytes.get(at..end).ok_or(BAD)?;
            at = end;
            Ok(s)
        };
        let count = u32::from_le_bytes(take(4)?.try_into().map_err(|_| BAD)?) as usize;
        if count > MAX_MANIFEST_ENTRIES {
            return Err(BAD);
        }
        let mut entries = Vec::with_capacity(count.min(256));
        for _ in 0..count {
            let n = u16::from_le_bytes(take(2)?.try_into().map_err(|_| BAD)?) as usize;
            let path = std::str::from_utf8(take(n)?).map_err(|_| BAD)?.to_string();
            if !valid_path(&path) {
                return Err(BAD);
            }
            let hash = u64::from_le_bytes(take(8)?.try_into().map_err(|_| BAD)?);
            let len = u32::from_le_bytes(take(4)?.try_into().map_err(|_| BAD)?);
            if len as usize > MAX_TRANSFER {
                return Err(BAD);
            }
            entries.push(ManifestEntry { path, hash, len });
        }
        Ok(Self { entries })
    }
}

pub struct Sender {
    bytes: Vec<u8>,
    offset: usize,
    header: bool,
    checksum: u64,
}
impl Sender {
    pub fn new(bytes: Vec<u8>) -> Result<Self, ProtocolError> {
        if bytes.is_empty() || bytes.len() > MAX_TRANSFER {
            return Err(ProtocolError("transfer size limit"));
        }
        Ok(Self {
            checksum: checksum(&bytes),
            bytes,
            offset: 0,
            header: false,
        })
    }
    /// Advance only after the transport accepts this payload.
    pub fn next(&self) -> Option<Vec<u8>> {
        if !self.header {
            let mut out = vec![1];
            out.extend_from_slice(&(self.bytes.len() as u32).to_le_bytes());
            out.extend_from_slice(&self.checksum.to_le_bytes());
            Some(out)
        } else if self.offset < self.bytes.len() {
            let end = (self.offset + CHUNK).min(self.bytes.len());
            let mut out = vec![2];
            out.extend_from_slice(&(self.offset as u32).to_le_bytes());
            out.extend_from_slice(&self.bytes[self.offset..end]);
            Some(out)
        } else {
            None
        }
    }
    pub fn accepted(&mut self) {
        if !self.header {
            self.header = true;
        } else {
            self.offset = (self.offset + CHUNK).min(self.bytes.len());
        }
    }
}
#[derive(Default)]
pub struct Receiver {
    bytes: Vec<u8>,
    size: usize,
    expected: u64,
    checksum: u64,
}
impl Receiver {
    pub fn receive(&mut self, payload: &[u8]) -> Result<Option<Vec<u8>>, ProtocolError> {
        match payload.first() {
            Some(1) if payload.len() == 13 && self.size == 0 => {
                let Ok(raw) = <[u8; 4]>::try_from(&payload[1..5]) else {
                    return Err(ProtocolError("unexpected transfer payload"));
                };
                let size = u32::from_le_bytes(raw) as usize;
                if size == 0 || size > MAX_TRANSFER {
                    return Err(ProtocolError("transfer size limit"));
                }
                let Ok(sum) = <[u8; 8]>::try_from(&payload[5..13]) else {
                    return Err(ProtocolError("unexpected transfer payload"));
                };
                self.expected = u64::from_le_bytes(sum);
                // Grow only as bytes arrive; a header alone cannot allocate 16 MiB.
                self.bytes.clear();
                self.size = size;
                self.checksum = HASH_SEED;
            }
            Some(2) if payload.len() > 5 && payload.len() <= CHUNK + 5 && self.size > 0 => {
                let Ok(raw) = <[u8; 4]>::try_from(&payload[1..5]) else {
                    return Err(ProtocolError("unexpected transfer payload"));
                };
                let offset = u32::from_le_bytes(raw) as usize;
                if offset != self.bytes.len()
                    || payload.len() - 5 > self.size - offset.min(self.size)
                {
                    return Err(ProtocolError("transfer offset mismatch"));
                }
                self.bytes.extend_from_slice(&payload[5..]);
                self.checksum = extend_checksum(self.checksum, &payload[5..]);
                if self.bytes.len() == self.size {
                    self.size = 0;
                    let bytes = std::mem::take(&mut self.bytes);
                    if self.checksum != self.expected {
                        return Err(ProtocolError("transfer checksum mismatch"));
                    }
                    return Ok(Some(bytes));
                }
            }
            _ => return Err(ProtocolError("unexpected transfer payload")),
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests;
