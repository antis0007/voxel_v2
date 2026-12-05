//! Stable, craftable torch identities. Orientation never erases the technology tier.
use crate::BlockId;
const SHAPES:[[BlockId;5];3]=[
    [BlockId::Torch,BlockId::TorchWallNorth,BlockId::TorchWallSouth,BlockId::TorchWallWest,BlockId::TorchWallEast],
    [BlockId::BoundTorch,BlockId::BoundTorchWallNorth,BlockId::BoundTorchWallSouth,BlockId::BoundTorchWallWest,BlockId::BoundTorchWallEast],
    [BlockId::IronTorch,BlockId::IronTorchWallNorth,BlockId::IronTorchWallSouth,BlockId::IronTorchWallWest,BlockId::IronTorchWallEast],
];
impl BlockId {
    pub fn torch_tier(self)->Option<u8> { SHAPES.iter().position(|row|row.contains(&self)).map(|i|i as u8) }
    pub fn torch_shape(self)->Self {
        for row in SHAPES {if let Some(i)=row.iter().position(|b|*b==self) {return SHAPES[0][i];}}
        self
    }
    pub fn with_torch_tier(self,tier:u8)->Self {
        let shape=self.torch_shape();
        SHAPES[0].iter().position(|b|*b==shape).map_or(self,|i|SHAPES[usize::from(tier.min(2))][i])
    }
    pub fn canonical_torch(self)->Self { self.torch_tier().map_or(self,|tier|SHAPES[usize::from(tier)][0]) }
    pub fn torch_light_scale(self)->f32 {match self.torch_tier(){Some(1)=>1.18,Some(2)=>1.40,_=>1.0}}
}
