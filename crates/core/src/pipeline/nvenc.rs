//! Per-codec NVENC overrides. The profile is copied with the task policy at
//! Start; the actual codec's capabilities remain authoritative.
use crate::{budget::Codec,hardware::NvencCaps};

#[repr(C)]
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct NvencProfile{
    pub multipass:i32,     // 0 quarter, 1 off, 2 full
    pub b_frames:i32,      // 0 auto, 1..5 => 0..4
    pub b_reference:i32,   // 0 auto, 1 off, 2 middle
    pub lookahead:i32,     // 0 auto, 1 off, 2..5 => 8..32
    pub spatial_aq:i32,    // 0 off, 1..15 strength
    pub temporal_aq:i32,   // 0 auto, 1 off, 2 on
    pub limit_enabled:i32,
    pub limit_mbps:i32,
}
impl Default for NvencProfile{
    fn default()->Self{Self{multipass:0,b_frames:0,b_reference:0,lookahead:0,spatial_aq:8,temporal_aq:0,limit_enabled:0,limit_mbps:20}}
}
impl NvencProfile{
    pub fn valid(self)->bool{
        (0..=2).contains(&self.multipass)&&(0..=5).contains(&self.b_frames)&&
        (0..=2).contains(&self.b_reference)&&(0..=5).contains(&self.lookahead)&&
        (0..=15).contains(&self.spatial_aq)&&(0..=2).contains(&self.temporal_aq)&&
        (0..=1).contains(&self.limit_enabled)&&(1..=10000).contains(&self.limit_mbps)
    }
    pub fn limit(self,rate:u64)->u64{
        if self.limit_enabled==1{rate.min(self.limit_mbps.max(1) as u64*1_000_000)}else{rate}
    }
    pub(super) fn args(self,caps:Option<NvencCaps>)->Vec<&'static str>{
        let p=if self.valid(){self}else{Self::default()};
        let caps=caps.unwrap_or_default();
        const N:[&str;16]=["0","1","2","3","4","5","6","7","8","9","10","11","12","13","14","15"];
        let mut args=vec!["-preset","p5","-tune","hq","-rc","vbr","-multipass",["qres","disabled","fullres"][p.multipass as usize],"-spatial-aq",if p.spatial_aq==0{"0"}else{"1"}];
        if p.spatial_aq>0 {args.extend(["-aq-strength",N[p.spatial_aq as usize]]);}
        let b=if p.b_frames==0{3}else{(p.b_frames-1) as u32}.min(caps.max_b_frames);
        args.extend(["-bf",N[b as usize]]);
        if caps.middle_ref&&caps.max_b_frames>=2{
            if p.b_reference==1||b<2{args.extend(["-b_ref_mode","disabled"]);}
            else{args.extend(["-b_ref_mode","middle"]);}
        }
        if caps.lookahead{args.extend(["-rc-lookahead",["16","0","8","16","24","32"][p.lookahead as usize]]);}
        if caps.temporal_aq{args.extend(["-temporal-aq",if p.temporal_aq==1{"0"}else{"1"}]);}
        args
    }
}
/// UI, configuration and task snapshot order: AV1, HEVC, H264.
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub struct NvencProfiles(pub [NvencProfile;3]);
impl NvencProfiles{
    pub fn valid(self)->bool{self.0.iter().all(|p|p.valid())}
    pub fn for_codec(self,codec:Codec)->NvencProfile{self.0[match codec{Codec::Av1=>0,Codec::Hevc=>1,Codec::H264=>2}]}
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn defaults_and_capability_gates(){
        let p=NvencProfile{b_frames:5,b_reference:2,lookahead:5,temporal_aq:2,..NvencProfile::default()};
        let args=p.args(None);
        assert!(args.windows(2).any(|w|w==["-bf","0"]));
        assert!(!args.contains(&"-b_ref_mode")&&!args.contains(&"-rc-lookahead")&&!args.contains(&"-temporal-aq"));
        let caps=NvencCaps{max_b_frames:1,middle_ref:false,lookahead:true,temporal_aq:false,ten_bit:true};
        let args=p.args(Some(caps));
        assert!(args.windows(2).any(|w|w==["-bf","1"]));
        assert!(args.windows(2).any(|w|w==["-rc-lookahead","32"]));
        assert!(!args.contains(&"-b_ref_mode")&&!args.contains(&"-temporal-aq"));
        assert!(!NvencProfile{lookahead:6,..p}.valid());
        assert!(!NvencProfile{limit_mbps:0,..p}.valid());
        assert_eq!(p.limit(100_000_000),100_000_000);
    }
}
