//! Persistent failed/warning review records. Not a resumable encoder state.
use super::*;
use serde_json::{json,Value};
use crate::budget::FrameLimit;

fn invalid()->io::Error{io::Error::new(io::ErrorKind::InvalidData,"Invalid retained task snapshot")}
fn eligible(j:&Job)->bool{j.phase==Phase::Failed||(j.phase==Phase::Published&&j.recovered_errors)}
fn settings_json(s:Settings)->Value{
    let target=match s.target{Target::Bytes(n)=>json!({"bytes":n}),Target::Percent(n)=>json!({"percent":n}),Target::Archive=>json!({"archive":true})};
    let p=s.policy;
    json!({"target":target,"codec":s.codec.label(),"edge":s.max_long_edge,"fps":s.frame_limit.fps().unwrap_or(0),
        "retry":p.retry_limit_minutes,"budget":p.video_budget_percent,"peak":p.peak_percent,"vbv":p.vbv_percent,
        "bpp":p.allow_bpp_downscale,"recover":p.skip_recoverable_errors,"web_optimize":p.web_optimize,"same_name":s.archive_same_name,"normal_same_name":s.normal_same_name,
        "nvenc":p.nvenc.0.map(|n|[n.multipass,n.b_frames,n.b_reference,n.lookahead,n.spatial_aq,n.temporal_aq,n.limit_enabled,n.limit_mbps])})
}
fn settings(v:&Value)->Option<Settings>{
    let codec=match v["codec"].as_str()?{"H264"=>Codec::H264,"HEVC"=>Codec::Hevc,"AV1"=>Codec::Av1,_=>return None};
    let edge=u32::try_from(v["edge"].as_u64()?).ok()?;
    let target=&v["target"];
    let s=if target["archive"].as_bool()==Some(true){Settings::archive(edge).ok()?}
        else if let Some(n)=target["bytes"].as_u64(){if n==0||n%1_048_576!=0{return None;}Settings::new(n/1_048_576,codec,edge).ok()?}
        else{Settings::percentage(target["percent"].as_u64()?,codec,edge).ok()?};
    let fps=match v["fps"].as_u64()?{0=>FrameLimit::Original,60=>FrameLimit::Fps60,30=>FrameLimit::Fps30,24=>FrameLimit::Fps24,_=>return None};
    let number=|key:&str|u32::try_from(v[key].as_u64()?).ok();
    let mut p=pipeline::CompressionPolicy{retry_limit_minutes:number("retry")?,video_budget_percent:number("budget")?,
        peak_percent:number("peak")?,vbv_percent:number("vbv")?,allow_bpp_downscale:v["bpp"].as_bool()?,skip_recoverable_errors:v["recover"].as_bool()?,..pipeline::CompressionPolicy::default()};
    // Old review records have no profile; they remain readable and cannot
    // resume encoding. New records retain the original task's frozen settings.
    if let Some(value)=v.get("nvenc"){
        let rows=value.as_array().filter(|a|a.len()==3)?;
        for (i,row) in rows.iter().enumerate(){
            let a=row.as_array().filter(|a|a.len()==8)?;
            let n=|j:usize|i32::try_from(a[j].as_i64()?).ok();
            p.nvenc.0[i]=pipeline::NvencProfile{multipass:n(0)?,b_frames:n(1)?,b_reference:n(2)?,lookahead:n(3)?,spatial_aq:n(4)?,temporal_aq:n(5)?,limit_enabled:n(6)?,limit_mbps:n(7)?};
        }
    }
    if let Some(value)=v.get("web_optimize"){p.web_optimize=value.as_bool()?;}
    if !p.valid(){return None;}
    let normal_same_name=match v.get("normal_same_name"){None=>false,Some(v)=>v.as_bool()?};
    Some(s.with_frame_limit(fps).with_policy(p).with_archive_options(ArchiveDirectory::Source,v["same_name"].as_bool()?).with_normal_same_name(normal_same_name))
}
fn stamp_json(s:crate::archive::Stamp)->Value{
    json!([s.volume,s.index,s.length,s.created,s.modified])
}
fn parse_stamp(v:&Value)->Option<crate::archive::Stamp>{
    let a=v.as_array()?;if a.len()!=5{return None;}
    let s=crate::archive::Stamp{volume:u32::try_from(a[0].as_u64()?).ok()?,index:a[1].as_u64()?,length:a[2].as_u64()?,created:a[3].as_u64()?,modified:a[4].as_u64()?};
    (s.volume!=0&&s.index!=0).then_some(s)
}
pub(super) fn encode(jobs:&[Arc<Job>])->io::Result<String>{
    let entries:Vec<_>=jobs.iter().filter(|j|eligible(j)).map(|j|json!({
        "source":j.source,"failed":j.phase==Phase::Failed,"source_bytes":j.source_bytes,
        "source_video":j.source_video,"source_meta_error":j.source_meta_error,"settings":j.settings.map(settings_json),
        "target_bytes":j.target_bytes,"encoder":j.encoder,"acceleration":j.video_acceleration as u32,
        "output":j.output,"bytes":j.bytes,"elapsed_ms":j.elapsed.map(|d|u64::try_from(d.as_millis()).unwrap_or(u64::MAX)),
        "detail":j.detail,"encoder_error":j.encoder_error,"recovery_diagnostic":j.recovery_diagnostic,
        "retained_outputs":j.retained_outputs,"recovered_errors":j.recovered_errors,"retries":j.retries,
        "source_info":j.source_info,"target_info":j.target_info,"output_info":j.output_info,
        "failure":j.failure,"destination":j.destination,"source_deleted":j.source_deleted,
        "archive_delete_error":j.archive_delete_error,
        "review_identity":j.review_receipt.map(|r|json!([stamp_json(r.source),stamp_json(r.output)])),
        "retained_identities":j.retained_stamps.iter().map(|(p,s)|json!([p,stamp_json(*s)])).collect::<Vec<_>>()
    })).collect();
    serde_json::to_string(&json!({"version":1,"tasks":entries})).map_err(io::Error::other)
}
fn path(v:&Value)->io::Result<PathBuf>{
    let p=PathBuf::from(v.as_str().ok_or_else(invalid)?);
    if !p.is_absolute()||p.file_name().is_none()||v.as_str().is_some_and(|s|s.contains('\0')){return Err(invalid());}
    Ok(p)
}
fn optional_path(v:&Value)->io::Result<Option<PathBuf>>{if v.is_null(){Ok(None)}else{path(v).map(Some)}}
fn string(v:&Value)->Option<String>{v.as_str().map(str::to_owned)}
fn strings(v:&Value,max:usize)->io::Result<Vec<String>>{
    let a=v.as_array().filter(|a|a.len()<=max).ok_or_else(invalid)?;
    a.iter().map(|v|v.as_str().map(str::to_owned).ok_or_else(invalid)).collect()
}
fn encoder(name:&str)->Option<&'static str>{
    use crate::decision::Route;
    [Route::Nvenc,Route::Qsv,Route::Amf,Route::Software].into_iter()
        .flat_map(|r|[Codec::H264,Codec::Hevc,Codec::Av1].into_iter().map(move|c|r.encoder(c))).find(|&s|s==name)
}
fn decode_one(v:&Value)->io::Result<Job>{
    let source=path(&v["source"])?;
    let mut j=Job::waiting(0,&source);
    let failed=v["failed"].as_bool().ok_or_else(invalid)?;
    j.recovered_errors=v["recovered_errors"].as_bool().ok_or_else(invalid)?;
    if !failed&&!j.recovered_errors{return Err(invalid());}
    j.phase=if failed{Phase::Failed}else{Phase::Published};
    j.restored=true;
    j.source_size_pending=false;j.source_meta_pending=false;
    j.source_bytes=v["source_bytes"].as_u64();j.source_video=string(&v["source_video"]);j.source_meta_error=string(&v["source_meta_error"]);
    j.settings=if v["settings"].is_null(){None}else{Some(settings(&v["settings"]).ok_or_else(invalid)?)};
    j.target_bytes=v["target_bytes"].as_u64();
    j.encoder=v["encoder"].as_str().and_then(encoder);
    j.video_acceleration=match v["acceleration"].as_u64(){Some(1)=>VideoAcceleration::FullGpu,Some(2)=>VideoAcceleration::Mixed,Some(3)=>VideoAcceleration::Cpu,_=>VideoAcceleration::Unknown};
    j.output=optional_path(&v["output"])?;j.bytes=v["bytes"].as_u64();j.elapsed=v["elapsed_ms"].as_u64().map(Duration::from_millis);
    j.detail=strings(&v["detail"],24)?;j.encoder_error=string(&v["encoder_error"]);j.recovery_diagnostic=string(&v["recovery_diagnostic"]);
    j.retained_outputs=v["retained_outputs"].as_array().filter(|a|a.len()<=8).ok_or_else(invalid)?.iter().map(path).collect::<io::Result<_>>()?;
    j.retries=v["retries"].as_u64().and_then(|n|u32::try_from(n).ok()).unwrap_or(0);
    j.source_info=string(&v["source_info"]);j.target_info=string(&v["target_info"]);j.output_info=string(&v["output_info"]);
    j.failure=string(&v["failure"]);j.destination=optional_path(&v["destination"])?;
    j.source_deleted=v["source_deleted"].as_bool().unwrap_or(false);j.archive_delete_error=string(&v["archive_delete_error"]);
    // A review identity is not an automatic deletion receipt. Older v1
    // snapshots may lack it; explicit approval re-probes and compares sizes.
    if !v["review_identity"].is_null(){
        let a=v["review_identity"].as_array().filter(|a|a.len()==2).ok_or_else(invalid)?;
        j.review_receipt=Some(crate::archive::Receipt{source:parse_stamp(&a[0]).ok_or_else(invalid)?,output:parse_stamp(&a[1]).ok_or_else(invalid)?});
    }
    if let Some(a)=v["retained_identities"].as_array(){
        if a.len()>8{return Err(invalid());}
        for x in a{
            let pair=x.as_array().filter(|a|a.len()==2).ok_or_else(invalid)?;
            let p=path(&pair[0])?;
            if !j.retained_outputs.contains(&p){return Err(invalid());}
            j.retained_stamps.push((p,parse_stamp(&pair[1]).ok_or_else(invalid)?));
        }
    }
    // Never hydrate automatic receipt, selection, active progress, or a cancel token.
    Ok(j)
}
pub(super) fn decode(raw:&[u8])->io::Result<Vec<Job>>{
    let v:Value=serde_json::from_slice(raw).map_err(io::Error::other)?;
    if v["version"].as_u64()!=Some(1){return Err(invalid());}
    let entries=v["tasks"].as_array().filter(|a|a.len()<=CAPACITY).ok_or_else(invalid)?;
    entries.iter().map(decode_one).collect()
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn nvenc_frozen_settings_roundtrip_and_legacy_compatibility(){
        let mut p=pipeline::CompressionPolicy::default();
        p.web_optimize=true;
        p.nvenc.0[0].spatial_aq=12;
        p.nvenc.0[1].lookahead=5;
        let mut raw=settings_json(Settings::archive(1920).unwrap().with_policy(p));
        assert_eq!(settings(&raw).unwrap().policy,p);
        raw.as_object_mut().unwrap().remove("web_optimize");
        assert!(!settings(&raw).unwrap().policy.web_optimize);
        raw.as_object_mut().unwrap().remove("nvenc");
        assert_eq!(settings(&raw).unwrap().policy.nvenc,pipeline::NvencProfiles::default());
        let mut raw=settings_json(Settings::percentage(50,Codec::Hevc,1920).unwrap().with_normal_same_name(true));
        let restored=settings(&raw).unwrap();
        assert!(restored.normal_same_name()&&!restored.archive_same_name());
        raw.as_object_mut().unwrap().remove("normal_same_name");
        assert!(!settings(&raw).unwrap().same_name());
    }
    #[test]
    fn failed_and_warning_review_roundtrip_no_requeue_or_delete(){
        let src=std::env::temp_dir().join("小K & ( ) ^ % ! 🎬.mkv");
        let mut failed=Job::waiting(1,&src);failed.phase=Phase::Failed;
        failed.encoder=Some("av1_nvenc");failed.settings=Some(Settings::archive(1920).unwrap());
        failed.encoder_error=Some("head\n[stderr truncated: 42 bytes omitted]\nfatal tail".into());
        failed.failure=Some("verification failed".into());failed.retained_outputs.push(src.with_extension("partial.mkv"));
        let mut warn=failed.clone();warn.phase=Phase::Published;warn.recovered_errors=true;warn.output=Some(src.with_extension("warn.mkv"));
        let mut ok=warn.clone();ok.recovered_errors=false;
        let waiting=Job::waiting(4,&src);
        let raw=encode(&[failed,warn,ok,waiting].into_iter().map(Arc::new).collect::<Vec<_>>()).unwrap();
        let queue=Queue::spawn(|shared|work(shared,|_,_,_|panic!("review row must not encode"))).unwrap();
        assert_eq!(queue.restore_review(raw.as_bytes()).unwrap(),2);
        let rows=queue.snapshot();assert_eq!(rows[0].phase,Phase::Failed);assert_eq!(rows[1].phase,Phase::Published);
        assert_eq!(rows[0].source,src);assert_eq!(rows[0].encoder,Some("av1_nvenc"));
        assert!(rows[0].encoder_error.as_deref().unwrap().ends_with("fatal tail"));
        assert_eq!(rows[0].retained_outputs.len(),1);
        assert!(rows.iter().all(|j|j.restored&&!j.archive_delete_ready()&&!j.source_meta_pending));
        queue.start(Settings::archive(1920).unwrap()).unwrap();
        assert!(queue.snapshot().iter().all(|j|j.phase.finished()));
        let added=queue.add(&src).unwrap();assert!(added>rows[1].id);
        queue.clear_finished();assert_eq!(queue.snapshot().len(),1);
        assert!(decode(encode(&queue.snapshot()).unwrap().as_bytes()).unwrap().is_empty());
        assert!(queue.restore_review(br#"{"version":2,"tasks":[]}"#).is_err());
        queue.clear_all();assert!(queue.shutdown_snapshot().is_empty());
    }
}
