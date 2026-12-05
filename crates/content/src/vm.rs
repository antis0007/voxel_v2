//! Typed stack values (numbers, vectors, entities, lists) shared by the spell
//! stack machine. Pure and deterministic; bounded sizes; no world access.

pub const MAX_LIST: usize = 16;
pub const MAX_DEPTH: usize = 4;

#[derive(Clone, Debug, PartialEq)]
pub enum Iota {
    Null,
    Num(i32),
    Vec3([i32; 3]),
    Entity(u32),
    List(Vec<Iota>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mishap {
    WrongType,
    TooLong,
    TooDeep,
    Underflow,
}

impl Iota {
    pub fn depth(&self) -> usize {
        match self {
            Iota::List(v) => 1 + v.iter().map(Iota::depth).max().unwrap_or(0),
            _ => 0,
        }
    }

    pub fn check(&self) -> Result<(), Mishap> {
        if let Iota::List(v) = self {
            if v.len() > MAX_LIST {
                return Err(Mishap::TooLong);
            }
        }
        if self.depth() > MAX_DEPTH {
            return Err(Mishap::TooDeep);
        }
        Ok(())
    }

    /// Addition: numbers add, vectors add per axis, lists concatenate.
    pub fn add(&self, other: &Iota) -> Result<Iota, Mishap> {
        let out = match (self, other) {
            (Iota::Num(a), Iota::Num(b)) => Iota::Num(a.wrapping_add(*b)),
            (Iota::Vec3(a), Iota::Vec3(b)) => Iota::Vec3([
                a[0].wrapping_add(b[0]),
                a[1].wrapping_add(b[1]),
                a[2].wrapping_add(b[2]),
            ]),
            (Iota::List(a), Iota::List(b)) => {
                Iota::List(a.iter().chain(b.iter()).cloned().collect())
            }
            _ => return Err(Mishap::WrongType),
        };
        out.check()?;
        Ok(out)
    }
}

/// Versioned byte codec for persisting an iota in a block (Slate, record).
pub const IOTA_CODEC_VERSION: u8 = 1;

impl Iota {
    pub fn encode(&self, out: &mut Vec<u8>) {
        match self {
            Iota::Null => out.push(0),
            Iota::Num(n) => {
                out.push(1);
                out.extend_from_slice(&n.to_le_bytes());
            }
            Iota::Vec3(v) => {
                out.push(2);
                for c in v {
                    out.extend_from_slice(&c.to_le_bytes());
                }
            }
            Iota::Entity(e) => {
                out.push(3);
                out.extend_from_slice(&e.to_le_bytes());
            }
            Iota::List(l) => {
                out.push(4);
                out.push(l.len().min(MAX_LIST) as u8);
                for i in l.iter().take(MAX_LIST) {
                    i.encode(out);
                }
            }
        }
    }

    fn decode_at(b: &[u8], pos: &mut usize, depth: usize) -> Option<Iota> {
        let tag = *b.get(*pos)?;
        *pos += 1;
        let mut i32_at = |pos: &mut usize| -> Option<i32> {
            let s = b.get(*pos..*pos + 4)?;
            *pos += 4;
            Some(i32::from_le_bytes([s[0], s[1], s[2], s[3]]))
        };
        Some(match tag {
            0 => Iota::Null,
            1 => Iota::Num(i32_at(pos)?),
            2 => Iota::Vec3([i32_at(pos)?, i32_at(pos)?, i32_at(pos)?]),
            3 => Iota::Entity(i32_at(pos)? as u32),
            4 => {
                if depth >= MAX_DEPTH {
                    return None;
                }
                let n = *b.get(*pos)? as usize;
                *pos += 1;
                if n > MAX_LIST {
                    return None;
                }
                let mut v = Vec::with_capacity(n);
                for _ in 0..n {
                    v.push(Self::decode_at(b, pos, depth + 1)?);
                }
                Iota::List(v)
            }
            _ => return None,
        })
    }

    /// Decodes `[version, payload..]`; None on any malformed or oversize data.
    pub fn decode(b: &[u8]) -> Option<Iota> {
        if *b.first()? != IOTA_CODEC_VERSION {
            return None;
        }
        let mut pos = 1;
        let i = Self::decode_at(b, &mut pos, 0)?;
        (pos == b.len() && i.check().is_ok()).then_some(i)
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut v = vec![IOTA_CODEC_VERSION];
        self.encode(&mut v);
        v
    }
}

/// One-iota storage cell for a block. Writing costs mana; reading is free.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct IotaCell(pub Option<Vec<u8>>);

impl IotaCell {
    pub const WRITE_COST: u32 = 100;

    pub fn write(&mut self, i: &Iota, mana: &mut u32) -> Result<(), Mishap> {
        i.check()?;
        if *mana < Self::WRITE_COST {
            return Err(Mishap::Underflow);
        }
        *mana -= Self::WRITE_COST;
        self.0 = Some(i.to_bytes());
        Ok(())
    }

    pub fn read(&self) -> Iota {
        self.0.as_deref().and_then(Iota::decode).unwrap_or(Iota::Null)
    }
}

/// Typed program step; programs run on an `IotaStack` with a step cap.
#[derive(Clone, Debug, PartialEq)]
pub enum IotaOp {
    Push(Iota),
    Add,
    Dup,
    Drop,
    Swap,
    /// Pops n numbers' worth of iotas into one list (order preserved).
    Pack(u8),
    /// Pops a list and pushes its length as a number.
    Len,
    /// Pops index then list; pushes the element.
    Index,
    /// Pops two numbers b then a; pushes a - b (saturating).
    Sub,
    /// Pops two numbers; pushes the product (saturating).
    Mul,
    /// Pops two iotas; pushes Num 1 if equal, else 0.
    Eq,
}

pub const MAX_STEPS: usize = 256;

/// Runs a program; Err on the first mishap or when over the step cap.
pub fn run_iota(code: &[IotaOp]) -> Result<IotaStack, Mishap> {
    if code.len() > MAX_STEPS {
        return Err(Mishap::TooLong);
    }
    let mut s = IotaStack::default();
    for op in code {
        match op {
            IotaOp::Push(i) => s.push(i.clone())?,
            IotaOp::Add => s.add()?,
            IotaOp::Dup => {
                let t = s.pop()?;
                s.push(t.clone())?;
                s.push(t)?;
            }
            IotaOp::Drop => {
                s.pop()?;
            }
            IotaOp::Swap => {
                let b = s.pop()?;
                let a = s.pop()?;
                s.push(b)?;
                s.push(a)?;
            }
            IotaOp::Pack(n) => {
                let n = *n as usize;
                if n > MAX_LIST {
                    return Err(Mishap::TooLong);
                }
                if s.0.len() < n {
                    return Err(Mishap::Underflow);
                }
                let at = s.0.len() - n;
                let items = s.0.split_off(at);
                s.push(Iota::List(items))?;
            }
            IotaOp::Index => {
                let i = s.pop()?;
                let l = s.pop()?;
                match (l, i) {
                    (Iota::List(l), Iota::Num(n)) => {
                        let v = usize::try_from(n).ok().and_then(|n| l.get(n)).cloned();
                        s.push(v.ok_or(Mishap::WrongType)?)?;
                    }
                    _ => return Err(Mishap::WrongType),
                }
            }
            IotaOp::Sub => match (s.pop()?, s.pop()?) {
                (Iota::Num(b), Iota::Num(a)) => s.push(Iota::Num(a.saturating_sub(b)))?,
                _ => return Err(Mishap::WrongType),
            },
            IotaOp::Mul => match (s.pop()?, s.pop()?) {
                (Iota::Num(b), Iota::Num(a)) => s.push(Iota::Num(a.saturating_mul(b)))?,
                _ => return Err(Mishap::WrongType),
            },
            IotaOp::Eq => {
                let b = s.pop()?;
                let a = s.pop()?;
                s.push(Iota::Num(i32::from(a == b)))?;
            }
            IotaOp::Len => match s.pop()? {
                Iota::List(l) => s.push(Iota::Num(l.len() as i32))?,
                _ => return Err(Mishap::WrongType),
            },
        }
    }
    Ok(s)
}

/// Bounded typed stack.
#[derive(Default, Debug)]
pub struct IotaStack(pub Vec<Iota>);

impl IotaStack {
    pub fn push(&mut self, i: Iota) -> Result<(), Mishap> {
        i.check()?;
        self.0.push(i);
        Ok(())
    }
    pub fn pop(&mut self) -> Result<Iota, Mishap> {
        self.0.pop().ok_or(Mishap::Underflow)
    }
    pub fn add(&mut self) -> Result<(), Mishap> {
        let b = self.pop()?;
        let a = self.pop()?;
        self.push(a.add(&b)?)
    }
}
