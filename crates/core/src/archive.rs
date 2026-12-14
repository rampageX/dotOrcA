//! Archive policy and explicit original removal. Only validated, smaller
//! outputs with matching source/output identities can authorize deletion.
use crate::{budget::{self,Plan},media::{MediaInfo,Stream},text::{self,Msg}};
use std::{io,path::Path};
pub(crate) fn video(info:&MediaInfo)->Option<&Stream>{
    info.streams.iter().find(|s|s.kind.as_deref()==Some("video")&&!s.attached_picture)
}
fn integer(v:&serde_json::Value)->Option<u64>{
    v.as_u64().or_else(||v.as_str()?.parse().ok()).filter(|&n|n>0)
}
fn subtitle(s:&Stream)->bool{
    s.index.is_some()&&matches!(s.codec.as_deref(),Some("subrip"|"ass"|"ssa"|"mov_text"|"webvtt"|"text"))
}
pub(crate) fn skip_reason(info:&MediaInfo)->Result<Option<&'static str>,budget::Error>{
    let v=video(info).ok_or(budget::Error::UnsupportedStreams)?;
    if v.codec.as_deref()==Some("av1"){return Ok(Some(text::en(Msg::ArchiveAlreadyAv1)));}
    let rate=v.avg_rate.ok_or(budget::Error::UnknownGeometry)?;
    let threshold=budget::archive_bitrate(v.width.ok_or(budget::Error::UnknownGeometry)?,
        v.height.ok_or(budget::Error::UnknownGeometry)?,rate)?;
    // Unknown stream rate: file average is an upper bound, not an exact video rate.
    let avg=integer(&v.raw["bit_rate"]).or_else(||{
        let bytes=info.size_bytes?;
        let duration=info.duration_us.filter(|&n|n>0)?;
        u64::try_from((u128::from(bytes)*8_000_000).div_ceil(u128::from(duration))).ok()
    }).ok_or(budget::Error::UnknownDuration)?;
    if avg<=threshold{return Ok(Some(text::en(Msg::ArchiveLowRate)));}
    let supported=info.streams.iter().all(|s|match s.kind.as_deref(){
        Some("video")=>std::ptr::eq(s,v),
        Some("audio")=>true,
        Some("subtitle")=>subtitle(s),
        _=>false,
    });
    if !supported{return Ok(Some(text::en(Msg::ArchiveExtraStreams)));}
    Ok(None)
}
fn close_duration(a:u64,b:u64)->bool{a.abs_diff(b)<=(a/100).clamp(250_000,1_000_000)}
fn chapters(info:&MediaInfo)->usize{info.raw["chapters"].as_array().map_or(0,Vec::len)}
pub(crate) fn valid_output(input:&MediaInfo,output:&MediaInfo,plan:&Plan<'_>)->bool{
    let Some(v)=video(output) else{return false;};
    if v.codec.as_deref()!=Some("av1")||v.width!=Some(plan.width)||v.height!=Some(plan.height)
        ||v.bit_depth!=plan.output_depth()||output.streams.iter().filter(|s|s.kind.as_deref()==Some("video")&&!s.attached_picture).count()!=1{return false;}
    let Some(duration)=output.duration_us else{return false;};
    if !close_duration(plan.duration_us,duration){return false;}
    if let Some((a,b))=plan.source.duration_us.zip(v.duration_us){if !close_duration(a,b){return false;}}
    let a:Vec<_>=input.streams.iter().filter(|s|s.kind.as_deref()==Some("audio")).collect();
    let b:Vec<_>=output.streams.iter().filter(|s|s.kind.as_deref()==Some("audio")).collect();
    a.len()==b.len()&&a.iter().zip(b).all(|(a,b)|a.channels==b.channels&&
        a.duration_us.zip(b.duration_us).is_none_or(|(x,y)|close_duration(x,y)))&&
        input.streams.iter().filter(|s|s.kind.as_deref()==Some("subtitle")).count()==
        output.streams.iter().filter(|s|s.kind.as_deref()==Some("subtitle")).count()&&chapters(input)==chapters(output)
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) struct Stamp{volume:u32,index:u64,length:u64,created:u64,modified:u64}
#[derive(Clone,Copy,Debug)]
pub(crate) struct Receipt{pub source:Stamp,pub output:Stamp}
#[cfg(windows)]
#[allow(unsafe_code)]
mod native{
    use super::*;
    use std::{fs::{File,OpenOptions},os::windows::{fs::OpenOptionsExt,io::AsRawHandle},ffi::c_void};
    #[repr(C)]
    #[derive(Default)]
    struct Info{
        attributes:u32,creation_low:u32,creation_high:u32,access_low:u32,access_high:u32,
        write_low:u32,write_high:u32,volume:u32,size_high:u32,size_low:u32,
        links:u32,index_high:u32,index_low:u32,
    }
    #[link(name="kernel32")]
    unsafe extern "system"{
        fn GetFileInformationByHandle(file:*mut c_void,info:*mut Info)->i32;
        fn SetFileInformationByHandle(file:*mut c_void,class:i32,data:*const c_void,size:u32)->i32;
    }
    fn open(path:&Path,access:u32,sharing:u32)->io::Result<File>{
        OpenOptions::new().access_mode(access).share_mode(sharing).custom_flags(0x00200000).open(path)
    }
    fn info(file:&File)->io::Result<Stamp>{
        let mut v=Info::default();
        // SAFETY: live handle and writable BY_HANDLE_FILE_INFORMATION.
        if unsafe{GetFileInformationByHandle(file.as_raw_handle(),&mut v)}==0{return Err(io::Error::last_os_error());}
        let join=|hi:u32,lo:u32| (u64::from(hi)<<32)|u64::from(lo);
        let index=join(v.index_high,v.index_low);
        if v.attributes&0x410!=0||index==0||v.volume==0{return Err(io::Error::other("No stable regular-file identity"));}
        Ok(Stamp{volume:v.volume,index,length:join(v.size_high,v.size_low),
            created:join(v.creation_high,v.creation_low),modified:join(v.write_high,v.write_low)})
    }
    pub(super) fn stamp(path:&Path)->io::Result<Stamp>{info(&open(path,0x80,7)?)}
    pub(super) fn remove(source:&Path,output:&Path,receipt:Receipt)->io::Result<()>{
        // Hold both files against write, rename or deletion.
        let out=open(output,0x80,1)?;
        let src=open(source,0x10080,1)?;
        let a=info(&src)?;let b=info(&out)?;
        if a!=receipt.source||b!=receipt.output||b.length==0||b.length>=a.length||
            (a.volume,a.index)==(b.volume,b.index){return Err(io::Error::other("Source/output changed or not a smaller distinct file"));}
        // Delete the exact open file. FILE_DISPOSITION_INFO is one BOOL.
        let delete:i32=1;
        if unsafe{SetFileInformationByHandle(src.as_raw_handle(),4,(&delete as *const i32).cast(),4)}==0{
            return Err(io::Error::last_os_error());
        }
        drop(src);drop(out);Ok(())
    }
}
pub(crate) fn stamp(path:&Path)->io::Result<Stamp>{
    #[cfg(windows)]{native::stamp(path)}
    #[cfg(not(windows))]{let _=path;Err(io::Error::new(io::ErrorKind::Unsupported,"Windows file identity required"))}
}
pub(crate) fn remove_checked(source:&Path,output:&Path,receipt:Receipt)->io::Result<()>{
    #[cfg(windows)]{native::remove(source,output,receipt)}
    #[cfg(not(windows))]{let _=(source,output,receipt);Err(io::Error::new(io::ErrorKind::Unsupported,"Windows handle deletion required"))}
}
#[cfg(test)]
mod tests{
    use super::*;
    use serde_json::json;
    fn media(codec:&str,rate:u64)->MediaInfo{
        let j=json!({"format":{"duration":"60","size":"60000000"},"streams":[
            {"index":0,"codec_type":"video","codec_name":codec,"width":1920,"height":1080,
             "avg_frame_rate":"30/1","bit_rate":rate,"pix_fmt":"yuv420p"},
            {"index":1,"codec_type":"audio","channels":2,"codec_name":"aac","bit_rate":128000}]});
        crate::media::parse("clip".into(),j.to_string().as_bytes()).unwrap()
    }
    #[test]
    fn skip_already_av1_and_low_bpp(){
        assert_eq!(skip_reason(&media("av1",9_000_000)).unwrap(),Some(text::en(Msg::ArchiveAlreadyAv1)));
        assert_eq!(skip_reason(&media("h264",2_488_320)).unwrap(),Some(text::en(Msg::ArchiveLowRate)));
        assert_eq!(skip_reason(&media("h264",2_488_321)).unwrap(),None);
        let mut m=media("h264",3_000_000);m.streams[0].raw["bit_rate"]=serde_json::Value::Null;
        assert_eq!(skip_reason(&m).unwrap(),None);
        m.size_bytes=Some(10_000_000);assert_eq!(skip_reason(&m).unwrap(),Some(text::en(Msg::ArchiveLowRate)));
        let mut m=media("h264",8_000_000);let mut other=m.streams[0].clone();other.index=Some(2);m.streams.push(other);
        assert_eq!(skip_reason(&m).unwrap(),Some(text::en(Msg::ArchiveExtraStreams)));
    }
    #[test]
    fn rejects_incomplete_output(){
        let input=media("h264",8_000_000);
        let plan=budget::archive_plan(&input,1920,budget::FrameLimit::Original).unwrap();
        let mut out=media("av1",2_488_320);out.streams[0].bit_depth=Some(10);
        assert!(valid_output(&input,&out,&plan));
        out.duration_us=Some(30_000_000);assert!(!valid_output(&input,&out,&plan));
        out.duration_us=Some(60_000_000);out.streams.pop();assert!(!valid_output(&input,&out,&plan));
    }
    #[cfg(windows)]
    #[test]
    fn only_exact_validated_files_can_be_deleted(){
        let dir=std::env::temp_dir().join(format!("orca-archive-delete-{}",std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let src=dir.join("原文件 & !.mp4");let dst=dir.join("AV1.mp4");
        std::fs::write(&src,[1u8;128]).unwrap();std::fs::write(&dst,[2u8;64]).unwrap();
        let r=Receipt{source:stamp(&src).unwrap(),output:stamp(&dst).unwrap()};
        std::fs::write(&dst,[3u8;32]).unwrap();
        assert!(remove_checked(&src,&dst,r).is_err());assert!(src.exists());
        let r=Receipt{source:stamp(&src).unwrap(),output:stamp(&dst).unwrap()};
        std::fs::write(&src,[1u8;129]).unwrap();
        assert!(remove_checked(&src,&dst,r).is_err());assert!(src.exists());
        let r=Receipt{source:stamp(&src).unwrap(),output:stamp(&dst).unwrap()};
        remove_checked(&src,&dst,r).unwrap();assert!(!src.exists());assert!(dst.exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
