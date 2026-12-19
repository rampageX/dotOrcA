//! Archive policy and explicit original removal. Only validated, smaller
//! outputs with matching source/output identities can authorize deletion.
use crate::{budget::{self,Plan},media::{MediaInfo,Stream},text::{self,Msg}};
use crate::pipeline::TransferProgress;
#[cfg(any(windows,test))]
use crate::pipeline::TransferStage;
use std::{io,path::{Path,PathBuf},sync::atomic::AtomicBool};
pub(crate) fn video(info:&MediaInfo)->Option<&Stream>{
    info.streams.iter().find(|s|s.kind.as_deref()==Some("video")&&!s.attached_picture)
}
/// A replacement always resides beside the original. Only its container
/// extension may change; preserve the original basename and case otherwise.
pub(crate) fn replacement_target(source:&Path,encoded:&Path)->io::Result<PathBuf>{
    let ext=encoded.extension().and_then(|e|e.to_str()).ok_or_else(||io::Error::other("No output extension"))?;
    if !["mp4","mkv"].iter().any(|e|ext.eq_ignore_ascii_case(e)){return Err(io::Error::other("Invalid output container"));}
    Ok(if source.extension().and_then(|e|e.to_str()).is_some_and(|e|e.eq_ignore_ascii_case(ext)){
        source.to_path_buf()
    }else{source.with_extension(ext)})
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
// QuickTime timecode is auxiliary editorial metadata, not another video
// or audio stream. FFmpeg can regenerate it from the mapped video tags.
pub(crate) fn is_timecode(info:&MediaInfo,s:&Stream)->bool{
    s.kind.as_deref()==Some("data")&&s.raw["codec_tag_string"].as_str()==Some("tmcd")
        &&info.format.as_deref().is_some_and(|f|f.split(',').any(|x|matches!(x,"mov"|"mp4")))
}
pub(crate) fn cover(s:&Stream)->bool{
    s.kind.as_deref()==Some("video")&&s.attached_picture&&s.index.is_some()&&matches!(s.codec.as_deref(),Some("png"|"mjpeg"))
}
fn mp4_cover(info:&MediaInfo,s:&Stream)->bool{
    cover(s)&&extension(&info.path,info.format.as_deref())=="MP4"&&info.streams.iter().filter(|s|s.attached_picture).count()==1
}
pub(crate) fn chapter_track(info:&MediaInfo)->Option<u64>{
    if !info.format.as_deref().is_some_and(|s|s.split(',').any(|x|x=="mp4"))||chapters(info)==0{return None;}
    let mut candidates=info.streams.iter().filter(|s|s.kind.as_deref()==Some("data")&&s.codec.as_deref()==Some("bin_data")&&s.raw["codec_tag_string"].as_str()==Some("text"));
    let s=candidates.next()?;if candidates.next().is_some(){return None;}
    if integer(&s.raw["nb_frames"])?!=chapters(info) as u64{return None;}
    let raw=s.raw["id"].as_str()?;
    let id=if let Some(hex)=raw.strip_prefix("0x"){u32::from_str_radix(hex,16).ok()?}else{raw.parse::<u32>().ok()?};
    if id==0||!chapter_refs::exact(&info.path,id){return None;}
    s.index
}
mod chapter_refs{
    use std::{fs::File,io::{self,Read,Seek,SeekFrom},path::Path};
    fn invalid()->io::Error{io::Error::other("Invalid MP4 box")}
    fn scan(f:&mut File,mut at:u64,end:u64,depth:usize,budget:&mut usize,ids:&mut Vec<u32>)->io::Result<()>{
        while at<end{
            if *budget==0||end-at<8{return Err(invalid());}*budget-=1;
            f.seek(SeekFrom::Start(at))?;let mut header=[0u8;8];f.read_exact(&mut header)?;
            let size=u64::from(u32::from_be_bytes(header[..4].try_into().unwrap()));
            let kind=&header[4..];let mut offset=8;
            let size=match size{0=>end-at,1=>{if end-at<16{return Err(invalid());}let mut b=[0;8];f.read_exact(&mut b)?;offset=16;u64::from_be_bytes(b)},n=>n};
            if size<offset||size>end-at{return Err(invalid());}
            let next=at+size;
            if (depth==0&&kind==b"moov")||(depth==1&&kind==b"trak")||(depth==2&&kind==b"tref"){
                scan(f,at+offset,next,depth+1,budget,ids)?;
            }else if depth==3&&kind==b"chap"{
                let payload=size-offset;
                if payload==0||payload%4!=0||payload>256{return Err(invalid());}
                for _ in 0..payload/4{let mut b=[0;4];f.read_exact(&mut b)?;ids.push(u32::from_be_bytes(b));if ids.len()>256{return Err(invalid());}}
            }
            at=next;
        }
        Ok(())
    }
    pub(super) fn exact(path:&Path,id:u32)->bool{
        let Ok(mut f)=File::open(path)else{return false;};let Ok(m)=f.metadata()else{return false;};
        let mut ids=Vec::new();let mut budget=4096;
        scan(&mut f,0,m.len(),0,&mut budget,&mut ids).is_ok()&&!ids.is_empty()&&ids.iter().all(|&n|n==id)
    }
    #[cfg(test)]
    #[test] fn only_tref_chap_is_evidence(){
        fn atom(kind:&[u8;4],payload:&[u8])->Vec<u8>{let mut b=((payload.len()+8) as u32).to_be_bytes().to_vec();b.extend(kind);b.extend(payload);b}
        let p=std::env::temp_dir().join(format!("orca-chap-{}.mp4",std::process::id()));
        let b=atom(b"moov",&atom(b"trak",&atom(b"tref",&atom(b"chap",&3u32.to_be_bytes()))));
        std::fs::write(&p,b).unwrap();assert!(exact(&p,3));assert!(!exact(&p,4));
        std::fs::write(&p,atom(b"mdat",&atom(b"chap",&3u32.to_be_bytes()))).unwrap();assert!(!exact(&p,3));
        std::fs::remove_file(p).unwrap();
    }
}
pub(crate) fn unsupported_tracks(info:&MediaInfo)->impl Iterator<Item=&Stream>{
    let main=video(info);let chapter=chapter_track(info);
    info.streams.iter().filter(move |s|!match s.kind.as_deref(){
        Some("video")=>main.is_some_and(|v|std::ptr::eq(*s,v))||mp4_cover(info,s),
        Some("audio")=>true,
        Some("subtitle")=>subtitle(s),
        Some("data")=>is_rtp_hint(s)||is_timecode(info,s)||chapter.is_some()&&s.index==chapter,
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
    let videos=output.streams.iter().filter(|s|s.kind.as_deref()==Some("video")&&!s.attached_picture).count();
    if videos!=1||v.codec.as_deref()!=Some(codec)||v.width!=Some(plan.width)||v.height!=Some(plan.height)||v.bit_depth!=plan.output_depth(){
        return Some(format!("Video mismatch: codec={:?}, size={:?}x{:?}, depth={:?}, tracks={}; expected {codec}, {}x{}, {:?}, 1 track",v.codec,v.width,v.height,v.bit_depth,videos,plan.width,plan.height,plan.output_depth()));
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
    if plan.archive||plan.preserve_metadata{
        let covers=|m:&MediaInfo|m.streams.iter().filter(|s|s.attached_picture).map(|s|(s.codec.clone(),s.width,s.height)).collect::<Vec<_>>();
        if covers(input)!=covers(output){return Some("Attached cover mismatch (count, codec or dimensions)".into());}
        if chapters(input)!=chapters(output){return Some(format!("Chapter count: expected {}, actual {}",chapters(input),chapters(output)));}
        if let Some(a)=input.raw["chapters"].as_array(){
            if let Some(b)=output.raw["chapters"].as_array(){
                for (i,(x,y)) in a.iter().zip(b).enumerate(){
                    let same_time=|key:&str|x[key].as_str().and_then(|s|s.parse::<f64>().ok()).zip(y[key].as_str().and_then(|s|s.parse::<f64>().ok())).is_some_and(|(a,b)|(a-b).abs()<=0.1);
                    if x["tags"]["title"]!=y["tags"]["title"]||!same_time("start_time")||!same_time("end_time"){return Some(format!("Chapter #{} mismatch: expected {}..{} title={}, actual {}..{} title={}",i+1,x["start_time"],x["end_time"],x["tags"]["title"],y["start_time"],y["end_time"],y["tags"]["title"]));}
                }
            }
        }
    }
    None
}
pub(crate) fn valid_output(input:&MediaInfo,output:&MediaInfo,plan:&Plan<'_>)->bool{
    output_issue(input,output,plan).is_none()
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) struct Stamp{pub(crate) volume:u32,pub(crate) index:u64,pub(crate) length:u64,pub(crate) created:u64,pub(crate) modified:u64}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) struct Receipt{pub source:Stamp,pub output:Stamp}
#[derive(Debug,Default)]
pub(crate) struct CommitOutcome{pub original_deleted:bool,pub original_replaced:bool,pub warning:Option<String>}

/// Only allow an existing target if it is the very same source path, not
/// another hard link or another file sharing a basename.
pub(crate) fn same_path(source:&Path,destination:&Path)->bool{
    std::fs::canonicalize(source).ok().zip(std::fs::canonicalize(destination).ok())
        .is_some_and(|(a,b)|a==b)
}
// Robocopy emits percentages on CR and/or LF-delimited stdout records.
// Parse only standalone numbers; localized status text and file names are
// diagnostics, not progress. The percentage is presentation-only.
#[cfg(any(windows,test))]
fn robocopy_percent(line:&[u8])->Option<u64>{
    let raw=std::str::from_utf8(line).ok()?.trim().strip_suffix('%')?.trim();
    let mut fields=raw.split(['.',',']);
    let whole=fields.next()?;
    if whole.is_empty()||whole.len()>3||!whole.bytes().all(|b|b.is_ascii_digit()){return None;}
    let whole=whole.parse::<u64>().ok()?;
    let fraction=fields.next().unwrap_or("");
    if fields.next().is_some()||fraction.len()>2||!fraction.bytes().all(|b|b.is_ascii_digit()){return None;}
    let frac=match fraction.len(){0=>0,1=>fraction.parse::<u64>().ok()?*10,_=>fraction.parse::<u64>().ok()?};
    let value=whole*100+frac;
    (value<=10_000).then_some(value)
}

#[cfg(any(windows,test))]
fn robocopy_stdout(mut input:impl io::Read,progress:&std::sync::atomic::AtomicU64)->io::Result<String>{
    use std::sync::atomic::Ordering;
    let mut buf=[0u8;8192];let mut line=Vec::new();let mut tail=Vec::new();let mut overflow=false;
    let mut finish=|line:&[u8],overflow:bool|{
        if !overflow{
            if let Some(p)=robocopy_percent(line){progress.fetch_max(p,Ordering::Relaxed);return;}
        }
        if line.is_empty(){return;}
        tail.extend_from_slice(line);tail.push(b'\n');
        if tail.len()>8192{let n=tail.len()-8192;tail.drain(..n);}
    };
    loop{
        let n=match input.read(&mut buf){Ok(0)=>break,Ok(n)=>n,Err(e) if e.kind()==io::ErrorKind::Interrupted=>continue,Err(e)=>return Err(e)};
        for &b in &buf[..n]{
            if b==b'\r'||b==b'\n'{finish(&line,overflow);line.clear();overflow=false;}
            else if line.len()<8192{line.push(b);}else{overflow=true;}
        }
    }
    finish(&line,overflow);
    Ok(String::from_utf8_lossy(&tail).into_owned())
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
        fn GetSystemDirectoryW(buffer:*mut u16,size:u32)->u32;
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
        commit_locked(src,out,source,destination,in_place)
    }
    fn commit_locked(src:File,out:File,source:&Path,destination:&Path,in_place:bool)->io::Result<CommitOutcome>{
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

    fn robocopy_path()->io::Result<PathBuf>{
        use std::os::windows::ffi::OsStringExt;
        let mut buf=vec![0u16;32768];
        // SAFETY: writable UTF-16 buffer of the stated size.
        let n=unsafe{GetSystemDirectoryW(buf.as_mut_ptr(),buf.len() as u32)} as usize;
        if n==0||n>=buf.len(){return Err(io::Error::last_os_error());}
        Ok(PathBuf::from(std::ffi::OsString::from_wide(&buf[..n])).join("robocopy.exe"))
    }
    // Robocopy treats the Win32 verbatim prefix as a network server name.
    // Convert only drive/UNC paths, preserving UTF-16 exactly. Confirm that
    // stripping the prefix did not normalize a different path.
    pub(super) fn robocopy_plain_path(path:&Path)->io::Result<PathBuf>{
        use std::{ffi::OsString,os::windows::ffi::OsStringExt};
        let w:Vec<u16>=path.as_os_str().encode_wide().collect();
        let verbatim:Vec<u16>=r"\\?\".encode_utf16().collect();
        let unc:Vec<u16>=r"\\?\UNC\".encode_utf16().collect();
        let plain=if w.starts_with(&unc){
            let mut out=vec![92u16,92];out.extend_from_slice(&w[unc.len()..]);out
        }else if w.starts_with(&verbatim){
            if w.len()<7||!matches!(w[4],65..=90|97..=122)||w[5]!=58||w[6]!=92{
                return Err(io::Error::other("Unsupported Robocopy verbatim path"));
            }
            w[4..].to_vec()
        }else{w};
        let converted=PathBuf::from(OsString::from_wide(&plain));
        if !converted.is_absolute(){return Err(io::Error::other("Robocopy path must be absolute"));}
        Ok(converted)
    }
    fn robocopy_dir_arg(path:&Path)->io::Result<PathBuf>{
        let plain=robocopy_plain_path(path)?;
        if std::fs::canonicalize(&plain)?!=std::fs::canonicalize(path)?{
            return Err(io::Error::other("Robocopy directory identity changed"));
        }
        Ok(plain)
    }
    pub(super) fn robocopy_copy(staged:&Path,dir:&Path,total:u64,cancel:&AtomicBool,report:&mut dyn FnMut(TransferProgress))->io::Result<u64>{
        use std::{ffi::OsString,sync::atomic::{AtomicU64,Ordering},time::{Duration,Instant}};
        use crate::process::{self,Request,Stop};
        let parent=staged.parent().ok_or_else(||io::Error::other("No staged directory"))?;
        let name=staged.file_name().ok_or_else(||io::Error::other("No staged filename"))?;
        let mut req=Request::new(&robocopy_path()?);
        req.timeout=Duration::from_secs(24*3600);
        req.args=vec![robocopy_dir_arg(parent)?.into_os_string(),robocopy_dir_arg(dir)?.into_os_string(),name.to_owned()];
        // Only copy the named file into our fresh directory. No moving,
        // recursion, mirroring, overwriting existing files, or auto retries.
        req.args.extend(["/J","/COPY:D","/DCOPY:D","/R:0","/W:0","/NJH","/NJS","/NDL","/XJ","/XC","/XN","/XO"].into_iter().map(OsString::from));
        let progress=AtomicU64::new(0);
        let mut last=Instant::now();let mut last_bytes=0u64;
        report(TransferProgress{stage:TransferStage::Copying,completed:0,total,bytes_per_second:None});
        let (outcome,stdout)=process::run_with_stdout_poll(&req,cancel,|reader|robocopy_stdout(reader,&progress),||{
            // The external tool reports percentages, not exact bytes. Never
            // expose 100% until the process exits and the destination flushes.
            let pct=progress.load(Ordering::Relaxed).min(9999);
            let bytes=(u128::from(total)*u128::from(pct)/10000) as u64;
            let elapsed=last.elapsed();
            if bytes>last_bytes&&elapsed>=Duration::from_millis(250){
                let speed=(bytes-last_bytes) as f64/elapsed.as_secs_f64();
                report(TransferProgress{stage:TransferStage::Copying,completed:bytes,total,bytes_per_second:Some(speed)});
                last=Instant::now();last_bytes=bytes;
            }
        })?;
        let stdout=stdout?;
        if outcome.stop!=Stop::Exited||outcome.status.code()!=Some(1){
            return Err(io::Error::new(if outcome.stop==Stop::Cancelled{io::ErrorKind::Interrupted}else{io::ErrorKind::Other},
                format!("Robocopy /J {:?}, exit {:?}: {} | {}",outcome.stop,outcome.status.code(),stdout,process::stderr_text(&outcome.stderr))));
        }
        Ok(progress.load(Ordering::Relaxed))
    }

    /// Keep protected source and staged bytes locked while Robocopy copies
    /// exactly one file into an empty, task-private directory. The tool never
    /// sees the original destination name and cannot authorize publication.
    pub(super) fn replace_remote(source:&Path,staged:&Path,destination:&Path,receipt:Receipt,cancel:&AtomicBool,report:&mut dyn FnMut(TransferProgress))->io::Result<CommitOutcome>{
        use std::io::Read;
        use std::sync::atomic::Ordering;
        use std::time::{Duration,Instant};
        use sha2::{Digest,Sha256};
        let cancelled=||if cancel.load(Ordering::Acquire){Err(io::Error::new(io::ErrorKind::Interrupted,"Replacement cancelled"))}else{Ok(())};
        cancelled()?;
        let src=open(source,0x10080,1)?;
        // Deny writes/deletion, but share reads with the external copy tool.
        let mut local=open(staged,0x80000080,1)?;
        check_receipt(&src,&local,receipt)?;
        let dir=recovery_dir(source)?;
        let remote=dir.join(staged.file_name().ok_or_else(||io::Error::other("No staged filename"))?);
        let fail=|e:io::Error|io::Error::new(e.kind(),format!("{e}; local output retained; transfer directory: {}",dir.display()));
        let total=receipt.output.length;
        let copy_start=Instant::now();
        // Do not delete unknown partial output on failure; keep it in the
        // private directory and expose its path for inspection.
        robocopy_copy(staged,&dir,total,cancel,report).map_err(fail)?;
        let mut output=open(&remote,0xC0010080,1).map_err(fail)?;
        let transferred=info(&output).map_err(fail)?;
        if transferred.length!=total||[receipt.source,receipt.output].iter().any(|s|(s.volume,s.index)==(transferred.volume,transferred.index)){
            return Err(fail(io::Error::other("Transferred file identity/length mismatch")));
        }
        let transfer=(||->io::Result<()>{
            cancelled()?;
            output.sync_all()?;
            report(TransferProgress{stage:TransferStage::Copying,completed:total,total,bytes_per_second:Some(total as f64/copy_start.elapsed().as_secs_f64().max(0.001))});
            // Compare both locked byte streams. Only the remote read-back
            // contributes to verification progress; never infer from length.
            report(TransferProgress{stage:TransferStage::Verifying,completed:0,total,bytes_per_second:None});
            let mut last=Instant::now();let mut last_bytes=0u64;
            let mut actual=Sha256::new();let mut original=Sha256::new();let mut read=0u64;
            let mut buf=vec![0u8;1024*1024];let mut local_buf=vec![0u8;1024*1024];
            while read<total{
                cancelled()?;
                let n=(total-read).min(buf.len() as u64) as usize;
                local.read_exact(&mut local_buf[..n])?;
                output.read_exact(&mut buf[..n])?;
                original.update(&local_buf[..n]);actual.update(&buf[..n]);read+=n as u64;
                let elapsed=last.elapsed();
                if read==total||elapsed>=Duration::from_millis(250){
                    let speed=(elapsed.as_secs_f64()>0.0).then(||(read-last_bytes) as f64/elapsed.as_secs_f64());
                    report(TransferProgress{stage:TransferStage::Verifying,completed:read,total,bytes_per_second:speed});
                    last=Instant::now();last_bytes=read;
                }
            }
            if actual.finalize()!=original.finalize(){return Err(io::Error::other("Transferred output SHA-256 mismatch"));}
            check_receipt(&src,&local,receipt)?;
            if info(&output)?.length!=total{return Err(io::Error::other("Transferred length changed"));}
            cancelled()
        })();
        if let Err(e)=transfer{
            let cleanup=dispose(&output);drop(output);let _=std::fs::remove_dir(&dir);
            return Err(io::Error::new(e.kind(),format!("{e}; local output retained; transfer cleanup: {} ({:?})",remote.display(),cleanup.err())));
        }
        let remote_stamp=info(&output).map_err(|e|io::Error::other(format!("Cannot verify transfer identity: {} | {e}",remote.display())))?;
        let in_place=same_path(source,destination);
        report(TransferProgress{stage:TransferStage::Replacing,completed:receipt.output.length,total:receipt.output.length,bytes_per_second:None});
        let outcome=commit_locked(src,output,source,destination,in_place);
        if outcome.is_err(){
            // Never delete by pathname without checking the exact transfer identity.
            if let Ok(file)=open(&remote,0x10080,1){if info(&file).ok()==Some(remote_stamp){let _=dispose(&file);}}
        }
        let _=std::fs::remove_dir(&dir);
        let mut outcome=outcome.map_err(|e|io::Error::new(e.kind(),format!("{e}; local candidate retained; transfer directory: {}",dir.display())))?;
        if outcome.original_deleted{
            // A new handle is necessary because Robocopy needed the first
            // handle to be share-readable. Never dispose a changed pathname.
            drop(local);
            if let Err(e)=remove_temp(staged,receipt.output){
                outcome.warning=Some(format!("Verified replacement saved; local output retained: {} | {e}",staged.display()));
            }
        }
        Ok(outcome)
    }

    pub(super) fn remove_temp(path:&Path,stamp:Stamp)->io::Result<()>{
        let file=open(path,0x10080,1)?;
        if info(&file)?!=stamp{return Err(io::Error::other("Temporary file identity changed"));}
        dispose(&file)?;drop(file);Ok(())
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
pub(crate) fn remove_temp_checked(path:&Path,stamp:Stamp)->io::Result<()>{
    let name=path.file_stem().and_then(|s|s.to_str()).unwrap_or("");
    let dir=path.parent().and_then(|p|p.file_name()).and_then(|s|s.to_str()).unwrap_or("");
    let valid_dir=dir.strip_prefix(".dotorca-").and_then(|s|s.split_once('-')).is_some_and(|(a,b)|a.parse::<u32>().is_ok()&&b.parse::<u64>().is_ok());
    if !valid_dir||!matches!(name,"encoded"|"repaired"){return Err(io::Error::other("Not a task staging file"));}
    #[cfg(windows)]{native::remove_temp(path,stamp)}
    #[cfg(not(windows))]{let _=stamp;Err(io::Error::other("Windows handle deletion required"))}
}
pub(crate) fn remove_checked(source:&Path,output:&Path,receipt:Receipt)->io::Result<()>{
    #[cfg(windows)]{native::remove(source,output,receipt)}
    #[cfg(not(windows))]{let _=(source,output,receipt);Err(io::Error::new(io::ErrorKind::Unsupported,"Windows handle deletion required"))}
}
#[cfg(all(test,windows))]
pub(crate) fn commit_same_name(source:&Path,staged:&Path,destination:&Path,receipt:Receipt,in_place:bool)->io::Result<CommitOutcome>{
    #[cfg(windows)]{native::commit(source,staged,destination,receipt,in_place)}
    #[cfg(not(windows))]{let _=(source,staged,destination,receipt,in_place);Err(io::Error::new(io::ErrorKind::Unsupported,"Windows handle replacement required"))}
}
pub(crate) fn replace_original(source:&Path,staged:&Path,destination:&Path,receipt:Receipt,copy_required:bool,cancel:&AtomicBool,report:&mut dyn FnMut(TransferProgress))->io::Result<CommitOutcome>{
    if replacement_target(source,destination)?!=destination||
        !staged.extension().and_then(|e|e.to_str()).zip(destination.extension().and_then(|e|e.to_str())).is_some_and(|(a,b)|a.eq_ignore_ascii_case(b)){
        return Err(io::Error::other("Replacement target must be in source directory and use the encoded container"));
    }
    // The staged file may have a private filename; the destination's extension
    // is the container identity, not the staged basename.
    #[cfg(windows)]{
        if copy_required{report(TransferProgress::stage(TransferStage::Preparing));native::replace_remote(source,staged,destination,receipt,cancel,report)}
        else{report(TransferProgress::stage(TransferStage::Replacing));native::commit(source,staged,destination,receipt,same_path(source,destination))}
    }
    #[cfg(not(windows))]{let _=(receipt,copy_required,cancel,report);Err(io::Error::other("Windows handle replacement required"))}
}
#[cfg(test)]
mod tests{
    use super::*;
    use serde_json::json;
    #[test]
    fn robocopy_progress_parses_cr_and_lf_without_accepting_filenames(){
        use std::sync::atomic::{AtomicU64,Ordering};
        for (raw,want) in [(" 12.3%",Some(1230)),(" 12,34%",Some(1234)),("100%",Some(10000)),
            ("101%",None),("file 99%",None),("50% error",None),("1.2.3%",None),("  ",None)]{
            assert_eq!(robocopy_percent(raw.as_bytes()),want);
        }
        let progress=AtomicU64::new(0);
        let stdout=robocopy_stdout(&b"file 99%\r 0.0%\r 25.5%\n 20.0%\rERROR test\n 80,1%\r"[..],&progress).unwrap();
        assert_eq!(progress.load(Ordering::Relaxed),8010);
        assert!(stdout.contains("ERROR test"));
        assert!(stdout.contains("file 99%"));
        assert!(!stdout.contains("25.5%"));
    }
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
    fn rtp_hint_and_verified_chapter_track_exceptions(){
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
    fn quicktime_timecode_only_exempts_exact_data_fourcc(){
        let mut m=media("h264",8_000_000);
        m.format=Some("mov,mp4,m4a,3gp,3g2,mj2".into());
        let mut tc=m.streams[1].clone();tc.kind=Some("data".into());tc.codec=None;tc.index=Some(2);
        tc.raw=json!({"codec_type":"data","codec_tag_string":"tmcd"});
        m.streams.push(tc);
        assert!(is_timecode(&m,&m.streams[2]));
        assert!(unsupported_tracks(&m).next().is_none());
        assert_eq!(skip_reason(&m,1920,budget::FrameLimit::Original).unwrap(),None);
        for tag in ["TMCD","tmc ","bin_data","text"]{
            m.streams[2].raw["codec_tag_string"]=json!(tag);
            assert_eq!(unsupported_tracks(&m).count(),1);
        }
        m.streams[2].raw["codec_tag_string"]=json!("tmcd");
        m.format=Some("matroska,webm".into());
        assert_eq!(unsupported_tracks(&m).count(),1);
        m.format=Some("mov,mp4".into());m.streams[2].kind=Some("unknown".into());
        assert_eq!(unsupported_tracks(&m).count(),1);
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
    fn robocopy_paths_convert_verbatim_drive_and_unc_without_losing_unicode(){
        assert_eq!(native::robocopy_plain_path(Path::new(r"\\?\C:\目录 🐳")).unwrap(),Path::new(r"C:\目录 🐳"));
        assert_eq!(native::robocopy_plain_path(Path::new(r"\\?\UNC\NAS\share\目录")).unwrap(),Path::new(r"\\NAS\share\目录"));
        assert!(native::robocopy_plain_path(Path::new(r"\\?\Volume{guid}\dir")).is_err());
    }
    #[cfg(windows)]
    #[test]
    fn actual_robocopy_reports_progress_and_never_overwrites(){
        let root=std::env::temp_dir().join(format!("orca-robo-{}",std::process::id()));
        let _=std::fs::remove_dir_all(&root);std::fs::create_dir_all(root.join("work")).unwrap();std::fs::create_dir_all(root.join("copy")).unwrap();
        let root=std::fs::canonicalize(root).unwrap();
        let staged=root.join("work").join("小K & (黑洞) ^ % ! 🐳.mp4");
        let target=root.join("copy").join(staged.file_name().unwrap());
        let bytes=vec![3u8;8*1024*1024+7];
        std::fs::write(&staged,&bytes).unwrap();
        let cancel=AtomicBool::new(false);
        let reported=native::robocopy_copy(&staged,&root.join("copy"),bytes.len() as u64,&cancel,&mut |_|{}).unwrap();
        assert!(reported>0,"Robocopy emitted no parseable progress record");
        assert_eq!(std::fs::read(&target).unwrap(),bytes);
        std::fs::write(&target,b"do not overwrite").unwrap();
        assert!(native::robocopy_copy(&staged,&root.join("copy"),bytes.len() as u64,&cancel,&mut |_|{}).is_err());
        assert_eq!(std::fs::read(&target).unwrap(),b"do not overwrite");
        std::fs::remove_dir_all(root).unwrap();
    }
    #[cfg(windows)]
    #[test]
    fn replacement_returns_to_source_directory_and_never_overwrites_third_file(){
        use std::sync::atomic::Ordering;
        let root=std::env::temp_dir().join(format!("orca-return-{}",std::process::id()));
        let _=std::fs::remove_dir_all(&root);std::fs::create_dir_all(root.join("work")).unwrap();
        let root=std::fs::canonicalize(root).unwrap();
        let src=root.join("原文件 & !.MP4");let staged=root.join("work").join("小K & (黑洞) ^ % ! 🐳.mp4");
        let original=vec![1u8;3*1024*1024];let encoded=vec![2u8;1024*1024+7];
        std::fs::write(&src,&original).unwrap();std::fs::write(&staged,&encoded).unwrap();
        let receipt=Receipt{source:stamp(&src).unwrap(),output:stamp(&staged).unwrap()};
        let cancel=AtomicBool::new(true);
        assert!(replace_original(&src,&staged,&src,receipt,true,&cancel,&mut |_|{}).is_err());
        assert_eq!(std::fs::read(&src).unwrap(),original);assert_eq!(std::fs::read(&staged).unwrap(),encoded);
        cancel.store(false,Ordering::Release);
        let mut wrong=receipt;wrong.source.length+=1;
        assert!(replace_original(&src,&staged,&src,wrong,true,&cancel,&mut |_|{}).is_err());
        assert_eq!(std::fs::read(&src).unwrap(),original);
        assert!(replace_original(&src,&staged,&root.join("other.mp4"),receipt,true,&cancel,&mut |_|{}).is_err());
        let mut progress=Vec::new();
        let result=replace_original(&src,&staged,&src,receipt,true,&cancel,&mut |p|progress.push(p)).unwrap();
        let mut stages=progress.iter().map(|p|p.stage).collect::<Vec<_>>();stages.dedup();
        assert_eq!(stages,vec![TransferStage::Preparing,TransferStage::Copying,TransferStage::Verifying,TransferStage::Replacing]);
        for stage in [TransferStage::Copying,TransferStage::Verifying]{
            let samples=progress.iter().filter(|p|p.stage==stage).collect::<Vec<_>>();
            assert_eq!(samples.first().unwrap().percent(),Some(0));
            assert_eq!(samples.last().unwrap().percent(),Some(100));
            assert_eq!(samples.last().unwrap().completed,encoded.len() as u64);
            assert!(samples.windows(2).all(|w|w[0].completed<=w[1].completed));
        }
        assert!(result.original_deleted&&result.original_replaced&&result.warning.is_none());
        assert_eq!(std::fs::read(&src).unwrap(),encoded);assert!(!staged.exists());
        // A different container must not overwrite an existing sibling.
        let src2=root.join("other.mkv");let target=root.join("other.mp4");
        std::fs::write(&src2,&original).unwrap();std::fs::write(&target,b"third file").unwrap();
        std::fs::write(&staged,&encoded).unwrap();
        let receipt=Receipt{source:stamp(&src2).unwrap(),output:stamp(&staged).unwrap()};
        assert!(replace_original(&src2,&staged,&target,receipt,true,&cancel,&mut |_|{}).is_err());
        assert_eq!(std::fs::read(&src2).unwrap(),original);
        assert_eq!(std::fs::read(&target).unwrap(),b"third file");
        assert_eq!(std::fs::read(&staged).unwrap(),encoded);
        std::fs::remove_file(&target).unwrap();
        let result=replace_original(&src2,&staged,&target,receipt,true,&cancel,&mut |_|{}).unwrap();
        assert!(result.original_deleted&&!src2.exists()&&!staged.exists());
        assert_eq!(std::fs::read(&target).unwrap(),encoded);
        std::fs::remove_dir_all(root).unwrap();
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
