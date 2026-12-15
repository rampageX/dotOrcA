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
// Only known AV1-compatible archive containers. QuickTime MOV with AV1
// is deliberately routed to Matroska, rather than assuming player support.
pub(crate) fn extension(path:&Path,format:Option<&str>)->&'static str{
    let mp4=path.extension().and_then(|e|e.to_str()).is_some_and(|e|e.eq_ignore_ascii_case("mp4"));
    if mp4 && format.is_none_or(|f|f.split(',').any(|x|x=="mp4")){"MP4"}else{"MKV"}
}
fn subtitle(s:&Stream)->bool{
    s.index.is_some()&&matches!(s.codec.as_deref(),Some("subrip"|"ass"|"ssa"|"mov_text"|"webvtt"|"text"))
}
// ISO BMFF RTP hint tracks describe packetization of existing media,
// not independent audiovisual content. Only the exact data/fourcc pair
// is exempt; similar names, other data, and attached pictures are not.
pub(crate) fn is_rtp_hint(s:&Stream)->bool{
    s.kind.as_deref()==Some("data")&&s.raw["codec_tag_string"].as_str()==Some("rtp ")
}
pub(crate) fn unsupported_tracks(info:&MediaInfo)->impl Iterator<Item=&Stream>{
    let main=video(info);
    info.streams.iter().filter(move |s|!match s.kind.as_deref(){
        Some("video")=>main.is_some_and(|v|std::ptr::eq(*s,v)),
        Some("audio")=>true,
        Some("subtitle")=>subtitle(s),
        Some("data")=>is_rtp_hint(s),
        _=>false,
    })
}
pub(crate) fn track_description(s:&Stream)->String{
    let clean=|v:&str|v.chars().filter(|c|!c.is_control()).take(48).collect::<String>();
    let index=s.index.map_or_else(||"?".into(),|n|n.to_string());
    let kind=clean(s.kind.as_deref().unwrap_or("unknown"));
    let codec=clean(s.codec.as_deref().unwrap_or("unknown"));
    let tag=clean(s.raw["codec_tag_string"].as_str().unwrap_or("unknown"));
    let attached=if s.attached_picture{"; attached_pic=1"}else{""};
    format!("#{index} {kind}/{codec} [tag={tag:?}{attached}]")
}
pub(crate) fn skip_reason(info:&MediaInfo,max_long_edge:u32,frame_limit:budget::FrameLimit)->Result<Option<&'static str>,budget::Error>{
    let v=video(info).ok_or(budget::Error::UnsupportedStreams)?;
    if v.codec.as_deref()==Some("av1"){return Ok(Some(text::en(Msg::ArchiveAlreadyAv1)));}
    let threshold=budget::archive_target_bitrate(v,max_long_edge,frame_limit)?;
    // Unknown stream rate: file average is an upper bound, not an exact video rate.
    let avg=integer(&v.raw["bit_rate"]).or_else(||{
        let bytes=info.size_bytes?;
        let duration=info.duration_us.filter(|&n|n>0)?;
        u64::try_from((u128::from(bytes)*8_000_000).div_ceil(u128::from(duration))).ok()
    }).ok_or(budget::Error::UnknownDuration)?;
    if avg<=threshold{return Ok(Some(text::en(Msg::ArchiveLowRate)));}
    if unsupported_tracks(info).next().is_some(){return Ok(Some(text::en(Msg::ArchiveExtraStreams)));}
    Ok(None)
}
fn close_duration(a:u64,b:u64)->bool{a.abs_diff(b)<=(a/100).clamp(250_000,1_000_000)}
// Matroska generally exposes per-stream durations as DURATION tags.
fn stream_duration(s:&Stream)->Option<u64>{
    s.duration_us.or_else(||{
        let tag=s.raw["tags"].as_object()?.iter().find(|(k,_)|k.eq_ignore_ascii_case("duration"))?.1.as_str()?;
        let mut parts=tag.split(':');
        let hours=parts.next()?.parse::<u64>().ok()?;
        let minutes=parts.next()?.parse::<u64>().ok()?;
        let seconds=parts.next()?.parse::<f64>().ok()?;
        if parts.next().is_some()||minutes>=60||!seconds.is_finite()||!(0.0..60.0).contains(&seconds){return None;}
        hours.checked_mul(3600)?.checked_add(minutes*60)?.checked_mul(1_000_000)?.checked_add((seconds*1_000_000.0).round() as u64)
    })
}
fn chapters(info:&MediaInfo)->usize{info.raw["chapters"].as_array().map_or(0,Vec::len)}
pub(crate) fn output_issue(input:&MediaInfo,output:&MediaInfo,plan:&Plan<'_>)->Option<String>{
    let Some(v)=video(output) else{return Some("Missing video stream".into());};
    let codec=match plan.codec{budget::Codec::Av1=>"av1",budget::Codec::Hevc=>"hevc",budget::Codec::H264=>"h264"};
    let count=|m:&MediaInfo,k:&str|m.streams.iter().filter(|s|s.kind.as_deref()==Some(k)).count();
    if count(output,"video")!=1||v.codec.as_deref()!=Some(codec)||v.width!=Some(plan.width)||v.height!=Some(plan.height)||v.bit_depth!=plan.output_depth(){
        return Some(format!("Video mismatch: codec={:?}, size={:?}x{:?}, depth={:?}, tracks={}; expected {codec}, {}x{}, {:?}, 1 track",v.codec,v.width,v.height,v.bit_depth,count(output,"video"),plan.width,plan.height,plan.output_depth()));
    }
    let Some(duration)=output.duration_us else{return Some("Missing output container duration".into());};
    if !close_duration(plan.duration_us,duration){return Some(format!("Container duration mismatch: expected {} us, actual {} us",plan.duration_us,duration));}
    if let Some((x,y))=stream_duration(plan.source).zip(stream_duration(v)){if !close_duration(x,y){return Some(format!("Video duration mismatch: expected {x} us, actual {y} us"));}}
    let audio=|m:&MediaInfo|m.streams.iter().filter(|s|s.kind.as_deref()==Some("audio")).map(|s|(s.channels,stream_duration(s))).collect::<Vec<_>>();
    let a=audio(input);let b=audio(output);
    if a.len()!=b.len(){return Some(format!("Audio track count: expected {}, actual {}",a.len(),b.len()));}
    for (i,(a,b)) in a.iter().zip(&b).enumerate(){
        if a.0!=b.0||a.1.zip(b.1).is_some_and(|(x,y)|!close_duration(x,y)){return Some(format!("Audio #{i} mismatch: expected {a:?}, actual {b:?} (channels, duration_us)"));}
    }
    let subs=input.streams.iter().filter(|s|s.kind.as_deref()==Some("subtitle")&&subtitle(s)).count();
    if subs!=count(output,"subtitle"){return Some(format!("Subtitle track count: expected {subs}, actual {}",count(output,"subtitle")));}
    if plan.archive&&chapters(input)!=chapters(output){return Some(format!("Chapter count: expected {}, actual {}",chapters(input),chapters(output)));}
    None
}
pub(crate) fn valid_output(input:&MediaInfo,output:&MediaInfo,plan:&Plan<'_>)->bool{
    output_issue(input,output,plan).is_none()
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) struct Stamp{volume:u32,index:u64,length:u64,created:u64,modified:u64}
#[derive(Clone,Copy,Debug)]
pub(crate) struct Receipt{pub source:Stamp,pub output:Stamp}
#[derive(Debug,Default)]
pub(crate) struct CommitOutcome{pub original_deleted:bool,pub original_replaced:bool,pub warning:Option<String>}

/// Only allow an existing target if it is the very same source path, not
/// another hard link or another file sharing a basename.
pub(crate) fn same_path(source:&Path,destination:&Path)->bool{
    std::fs::canonicalize(source).ok().zip(std::fs::canonicalize(destination).ok())
        .is_some_and(|(a,b)|a==b)
}
#[cfg(windows)]
#[allow(unsafe_code)]
mod native{
    use super::*;
    use std::{fs::{File,OpenOptions},os::windows::{fs::OpenOptionsExt,io::AsRawHandle,ffi::OsStrExt},ffi::c_void};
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
    // FILE_RENAME_INFO uses an anonymous BOOL/DWORD union, a HANDLE, a
    // byte count, then an inline UTF-16 filename. The allocated u64 buffer
    // provides the required alignment on Windows x64 and x86.
    #[repr(C)]
    struct RenameInfo{flags:u32,root:*mut c_void,length:u32,name:[u16;1]}
    fn rename(file:&File,destination:&Path)->io::Result<()>{
        let name:Vec<u16>=destination.as_os_str().encode_wide().collect();
        if !destination.is_absolute()||name.is_empty()||name.contains(&0){
            return Err(io::Error::new(io::ErrorKind::InvalidInput,"Invalid rename destination"));
        }
        let offset=std::mem::offset_of!(RenameInfo,name);
        let length=u32::try_from(name.len().checked_mul(2).ok_or_else(||io::Error::other("Path too long"))?)
            .map_err(|_|io::Error::other("Path too long"))?;
        // FileName is NUL-terminated, but FileNameLength excludes that NUL.
        // Include the terminator in the actual size passed to Win32, not
        // merely in alignment padding of the backing allocation.
        let size=(offset+length as usize+2).max(std::mem::size_of::<RenameInfo>());
        let mut buffer=vec![0u64;size.div_ceil(8)];
        // SAFETY: aligned allocation sized for the header and UTF-16 payload.
        // Zero flags prohibit replacement; root is NULL, name is absolute.
        unsafe{
            let p=buffer.as_mut_ptr().cast::<RenameInfo>();
            std::ptr::addr_of_mut!((*p).length).write(length);
            std::ptr::copy_nonoverlapping(name.as_ptr(),buffer.as_mut_ptr().cast::<u8>().add(offset).cast::<u16>(),name.len());
            if SetFileInformationByHandle(file.as_raw_handle(),3,buffer.as_ptr().cast(),size as u32)==0{
                let error=io::Error::last_os_error();
                return Err(io::Error::new(error.kind(),format!("Rename to {}: {}",destination.display(),error)));
            }
        }
        Ok(())
    }
    fn dispose(file:&File)->io::Result<()>{
        let delete:i32=1;
        // SAFETY: file is an open handle with DELETE access; BOOL is live.
        if unsafe{SetFileInformationByHandle(file.as_raw_handle(),4,(&delete as *const i32).cast(),4)}==0{
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
    fn check_receipt(src:&File,out:&File,receipt:Receipt)->io::Result<()>{
        let a=info(src)?;let b=info(out)?;
        if a!=receipt.source||b!=receipt.output||b.length==0||b.length>=a.length||
            (a.volume,a.index)==(b.volume,b.index){
            return Err(io::Error::other("Source/output changed or not a smaller distinct file"));
        }
        Ok(())
    }
    fn recovery_dir(source:&Path)->io::Result<std::path::PathBuf>{
        use std::sync::atomic::{AtomicU64,Ordering};
        static NEXT:AtomicU64=AtomicU64::new(0);
        let parent=source.parent().ok_or_else(||io::Error::other("No source directory"))?;
        for _ in 0..256{
            let dir=parent.join(format!(".dotorca-recovery-{}-{}",std::process::id(),NEXT.fetch_add(1,Ordering::Relaxed)));
            match std::fs::create_dir(&dir){
                Ok(())=>return Ok(dir),
                Err(e) if e.kind()==io::ErrorKind::AlreadyExists=>continue,
                Err(e)=>return Err(e),
            }
        }
        Err(io::Error::new(io::ErrorKind::AlreadyExists,"Recovery names exhausted"))
    }

    /// Commit only after output validation and flush. The source and output
    /// handles deny external writes/deletes. Never overwrite any third file.
    /// Same-path replacement keeps the original in a separate recovery
    /// directory until the new name is published; Stage::drop cannot touch it.
    pub(super) fn commit(source:&Path,staged:&Path,destination:&Path,receipt:Receipt,in_place:bool)->io::Result<CommitOutcome>{
        let src=open(source,0x10080,1)?;
        let out=open(staged,0x10080,1)?;
        check_receipt(&src,&out,receipt)?;
        if in_place{
            if !same_path(source,destination){return Err(io::Error::other("Original target changed"));}
            let dir=recovery_dir(source)?;
            let backup=dir.join(source.file_name().ok_or_else(||io::Error::other("No source name"))?);
            if let Err(e)=rename(&src,&backup){
                let _=std::fs::remove_dir(&dir);return Err(e);
            }
            if let Err(e)=rename(&out,destination){
                match rename(&src,source){
                    Ok(())=>{let _=std::fs::remove_dir(&dir);return Err(e);}
                    Err(rollback)=>return Err(io::Error::other(crate::message!(ArchiveRecovery,backup.display(),format!("{e}; {rollback}")))),
                }
            }
            let result=dispose(&src);
            drop(src);drop(out);
            return match result{
                Ok(())=>{let _=std::fs::remove_dir(&dir);Ok(CommitOutcome{original_deleted:true,original_replaced:true,warning:None})}
                Err(e)=>Ok(CommitOutcome{original_deleted:false,original_replaced:true,
                    warning:Some(crate::message!(ArchiveRecovery,backup.display(),e))}),
            };
        }
        // Staging is in destination's directory. A no-replace handle rename
        // publishes the output, even if the source is on a different volume.
        rename(&out,destination)?;
        let result=dispose(&src);
        drop(src);drop(out);
        match result{
            Ok(())=>Ok(CommitOutcome{original_deleted:true,original_replaced:false,warning:None}),
            Err(e)=>Ok(CommitOutcome{original_deleted:false,original_replaced:false,warning:Some(crate::message!(ArchiveDeleteFailed,e))}),
        }
    }

    pub(super) fn remove(source:&Path,output:&Path,receipt:Receipt)->io::Result<()>{
        // Hold both files against write, rename or deletion.
        let out=open(output,0x80,1)?;
        let src=open(source,0x10080,1)?;
        check_receipt(&src,&out,receipt)?;
        dispose(&src)?;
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
pub(crate) fn commit_same_name(source:&Path,staged:&Path,destination:&Path,receipt:Receipt,in_place:bool)->io::Result<CommitOutcome>{
    #[cfg(windows)]{native::commit(source,staged,destination,receipt,in_place)}
    #[cfg(not(windows))]{let _=(source,staged,destination,receipt,in_place);Err(io::Error::new(io::ErrorKind::Unsupported,"Windows handle replacement required"))}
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
        assert_eq!(skip_reason(&media("av1",9_000_000),1920,budget::FrameLimit::Original).unwrap(),Some(text::en(Msg::ArchiveAlreadyAv1)));
        assert_eq!(skip_reason(&media("h264",2_488_320),1920,budget::FrameLimit::Original).unwrap(),Some(text::en(Msg::ArchiveLowRate)));
        assert_eq!(skip_reason(&media("h264",2_488_321),1920,budget::FrameLimit::Original).unwrap(),None);
        let mut m=media("h264",3_000_000);m.streams[0].raw["bit_rate"]=serde_json::Value::Null;
        assert_eq!(skip_reason(&m,1920,budget::FrameLimit::Original).unwrap(),None);
        m.size_bytes=Some(10_000_000);assert_eq!(skip_reason(&m,1920,budget::FrameLimit::Original).unwrap(),Some(text::en(Msg::ArchiveLowRate)));
        let mut m=media("h264",8_000_000);let mut other=m.streams[0].clone();other.index=Some(2);m.streams.push(other);
        assert_eq!(skip_reason(&m,1920,budget::FrameLimit::Original).unwrap(),Some(text::en(Msg::ArchiveExtraStreams)));
    }
    #[test]
    fn archive_admission_uses_actual_output_geometry_and_cadence(){
        use budget::FrameLimit;
        use crate::media::Rational;
        let mut m=media("hevc",15_412_000);
        m.size_bytes=Some(120_000_000);
        m.streams[0].width=Some(3840);m.streams[0].height=Some(2160);
        let rate=Rational{numerator:60000,denominator:1001};
        m.streams[0].avg_rate=Some(rate);m.streams[0].nominal_rate=Some(rate);
        assert_eq!(skip_reason(&m,3840,FrameLimit::Original).unwrap(),Some(text::en(Msg::ArchiveLowRate)));
        assert_eq!(skip_reason(&m,1920,FrameLimit::Original).unwrap(),None);
        let plan=budget::archive_plan(&m,1920,FrameLimit::Original).unwrap();
        assert_eq!((plan.width,plan.height,plan.video_bps),(1920,1080,4_971_669));
        assert_eq!(skip_reason(&m,3840,FrameLimit::Fps30).unwrap(),None);
        let plan=budget::archive_plan(&m,1920,FrameLimit::Fps30).unwrap();
        assert_eq!(plan.video_bps,2_485_835);
        m.streams[0].raw["bit_rate"]=json!(3_000_000);
        assert_eq!(skip_reason(&m,1920,FrameLimit::Original).unwrap(),Some(text::en(Msg::ArchiveLowRate)));
        assert_eq!(skip_reason(&m,1920,FrameLimit::Fps30).unwrap(),None);
        m.streams[0].raw["bit_rate"]=json!(2_485_835);
        assert_eq!(skip_reason(&m,1920,FrameLimit::Fps30).unwrap(),Some(text::en(Msg::ArchiveLowRate)));
        m.streams[0].width=Some(1920);m.streams[0].height=Some(1080);
        m.streams[0].avg_rate=Some(Rational{numerator:30000,denominator:1001});
        m.streams[0].nominal_rate=m.streams[0].avg_rate;
        m.streams[0].raw["field_order"]=json!("tt");
        m.streams[0].raw["bit_rate"]=json!(3_000_000);
        assert_eq!(skip_reason(&m,1920,FrameLimit::Original).unwrap(),Some(text::en(Msg::ArchiveLowRate)));
        assert_eq!(skip_reason(&m,1920,FrameLimit::Fps30).unwrap(),None);
        assert_eq!(budget::archive_plan(&m,1920,FrameLimit::Fps30).unwrap().video_bps,2_485_835);
        m.streams[0].codec=Some("av1".into());
        assert_eq!(skip_reason(&m,1280,FrameLimit::Fps24).unwrap(),Some(text::en(Msg::ArchiveAlreadyAv1)));
    }
    #[test]
    fn rtp_hint_tracks_are_the_only_data_exception(){
        let mut m=media("h264",5_991_303);
        let mut hint=m.streams[1].clone();
        hint.kind=Some("data".into());hint.codec=None;hint.index=Some(2);
        hint.raw=json!({"codec_type":"data","codec_tag_string":"rtp ","tags":{"handler_name":"GPAC ISO Hint Handler"}});
        m.streams.push(hint.clone());
        hint.index=Some(3);m.streams.push(hint.clone());
        assert_eq!(skip_reason(&m,1920,budget::FrameLimit::Original).unwrap(),None);
        assert_eq!(m.streams.iter().filter(|s|is_rtp_hint(s)).count(),2);
        assert_eq!(track_description(&hint),"#3 data/unknown [tag=\"rtp \"]");
        let plan=budget::archive_plan(&m,1920,budget::FrameLimit::Original).unwrap();
        assert_eq!(plan.audio_bps.len(),1);
        let mut out=media("av1",2_488_320);out.streams[0].bit_depth=Some(10);
        assert!(valid_output(&m,&out,&plan));
        out.streams.pop();assert!(!valid_output(&m,&out,&plan));
        for tag in ["tmcd","bin ","rtp","RTP ",""]{
            let mut unknown=hint.clone();unknown.raw["codec_tag_string"]=json!(tag);
            m.streams.push(unknown);
            assert_eq!(skip_reason(&m,1920,budget::FrameLimit::Original).unwrap(),Some(text::en(Msg::ArchiveExtraStreams)));
            assert_eq!(unsupported_tracks(&m).count(),1);
            m.streams.pop();
        }
        let mut cover=m.streams[0].clone();cover.index=Some(4);cover.codec=Some("mjpeg".into());cover.attached_picture=true;
        m.streams.push(cover);
        assert_eq!(skip_reason(&m,1920,budget::FrameLimit::Original).unwrap(),Some(text::en(Msg::ArchiveExtraStreams)));
        assert!(track_description(unsupported_tracks(&m).next().unwrap()).contains("attached_pic=1"));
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
    fn same_name_commit_keeps_original_until_publication_and_refuses_collisions(){
        let dir=std::env::temp_dir().join(format!("orca-archive-replace-{}",std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let dir=std::fs::canonicalize(&dir).unwrap();
        let src=dir.join("原文件 & !.MP4");let stage=dir.join("encoded.tmp");
        let dest=dir.join("other.mp4");
        std::fs::write(&src,[1u8;128]).unwrap();
        std::fs::write(&stage,[2u8;64]).unwrap();
        std::fs::write(&dest,[3u8;16]).unwrap();
        let r=Receipt{source:stamp(&src).unwrap(),output:stamp(&stage).unwrap()};
        assert!(commit_same_name(&src,&stage,&dest,r,false).is_err());
        assert_eq!(std::fs::read(&stage).unwrap(),vec![2;64]);
        assert_eq!(std::fs::read(&src).unwrap(),vec![1;128]);
        assert_eq!(std::fs::read(&dest).unwrap(),vec![3;16]);
        let outcome=commit_same_name(&src,&stage,&src,r,true).unwrap();
        assert!(outcome.original_deleted&&outcome.original_replaced&&outcome.warning.is_none());
        assert_eq!(std::fs::read(&src).unwrap(),vec![2;64]);
        assert!(!stage.exists());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(),2);
        std::fs::write(&stage,[4u8;32]).unwrap();
        let r=Receipt{source:stamp(&src).unwrap(),output:stamp(&stage).unwrap()};
        let new=dir.join("new.mp4");
        let outcome=commit_same_name(&src,&stage,&new,r,false).unwrap();
        assert!(outcome.original_deleted&&!outcome.original_replaced&&outcome.warning.is_none());
        assert!(!src.exists());
        assert_eq!(std::fs::read(new).unwrap(),vec![4;32]);
        std::fs::remove_dir_all(dir).unwrap();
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
