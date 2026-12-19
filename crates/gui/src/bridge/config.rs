//! One structured settings file beside the EXE, including language.
//! Existing callback contracts remain unchanged; legacy text is translated
//! at this boundary only, not written to individual files.
use serde_json::{json, Map, Value};
use orca_core::queue::ParallelJobs;
use super::OutputMode;
use std::{fs, io, path::Path};

const DOCUMENT: &str = "settings.json";
const LANGUAGE: &str = "ui-language.txt";
const LEGACY: [(&str, &str); 7] = [
    (LANGUAGE, "language"),
    ("settings.txt", "encoding"),
    ("directories.txt", "directories"),
    ("main-placement.txt", "main_window"),
    ("details-placement.txt", "details_window"),
    ("advanced-placement.txt", "advanced_window"),
    ("nvenc-placement.txt", "nvenc_window"),
];

fn invalid(name: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, name.to_owned())
}
fn read_file(dir: &Path, name: &str) -> io::Result<Option<String>> {
    match fs::read_to_string(dir.join(name)) {
        Ok(s) => Ok(Some(s)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}
fn write_file(dir: &Path, name: &str, value: &str) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let path = dir.join(name);
    let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
    let result = (|| {
        fs::write(&temporary, value)?;
        fs::rename(&temporary, &path)
    })();
    if result.is_err() { let _ = fs::remove_file(&temporary); }
    result
}
fn section(name: &str) -> io::Result<&'static str> {
    LEGACY.iter().find(|(file, _)| *file == name).map(|(_, key)| *key)
        .ok_or_else(|| invalid(name))
}
fn number(s: &str, name: &str) -> io::Result<i32> {
    s.parse().map_err(|_| invalid(name))
}
fn from_legacy(name: &str, raw: &str) -> io::Result<Value> {
    if name == LANGUAGE {
        return match raw.trim() {
            "en" => Ok(json!("en")),
            "zh-CN" => Ok(json!("zh-CN")),
            _ => Err(invalid(name)),
        };
    }
    if name == "directories.txt" {
        let (output, tools) = raw.split_once('\n').ok_or_else(|| invalid(name))?;
        let output = output.trim_end_matches('\r');
        let tools = tools.trim_end_matches(['\r', '\n']);
        super::parse_paths(output, tools).map_err(|_| invalid(name))?;
        return Ok(json!({"output":output, "ffmpeg":tools}));
    }
    let parts: Vec<_> = raw.split_whitespace().collect();
    if name == "settings.txt" {
        let (mib,percent,mode,codec,resolution,fps)=match parts.as_slice(){
            [mib,percent,mode,codec,resolution]=>(*mib,*percent,*mode,*codec,*resolution,0),
            [mib,percent,mode,codec,resolution,fps]=>(*mib,*percent,*mode,*codec,*resolution,number(fps,name)?),
            _=>return Err(invalid(name)),
        };
        let (mode, codec, resolution) = (number(mode,name)?,number(codec,name)?,number(resolution,name)?);
        if !super::settings_valid(mib,percent,mode,codec,resolution)||orca_core::budget::FrameLimit::from_index(fps).is_none() { return Err(invalid(name)); }
        let mut value=json!({"mib":mib,"percent":percent,"mode":mode,"codec":codec,"resolution":resolution});
        if fps!=0{value["fps"]=json!(fps);}
        return Ok(value);
    }
    let [x,y,width,height,state,has_position] = parts.as_slice() else { return Err(invalid(name)); };
    let p=super::Placement{x:number(x,name)?,y:number(y,name)?,width:number(width,name)?,
        height:number(height,name)?,state:number(state,name)?,has_position:number(has_position,name)?};
    if !p.valid() { return Err(invalid(name)); }
    Ok(json!({"x":p.x,"y":p.y,"width":p.width,"height":p.height,"state":p.state,"has_position":p.has_position}))
}
fn to_legacy(name: &str, v: &Value) -> io::Result<String> {
    if name == LANGUAGE {
        let raw=format!("{}\n",v.as_str().ok_or_else(||invalid(name))?);
        from_legacy(name,&raw)?;
        return Ok(raw);
    }
    let string = |key: &str| v.get(key).and_then(Value::as_str).ok_or_else(|| invalid(name));
    let num = |key: &str| v.get(key).and_then(Value::as_i64).and_then(|n| i32::try_from(n).ok()).ok_or_else(||invalid(name));
    let raw = match name {
        "directories.txt" => format!("{}\n{}\n", string("output")?, string("ffmpeg")?),
        "settings.txt" => {
            let fps=if v.get("fps").is_some(){num("fps")?}else{0};
            let suffix=if fps==0{String::new()}else{format!(" {fps}")};
            format!("{} {} {} {} {}{suffix}\n",string("mib")?,string("percent")?,num("mode")?,num("codec")?,num("resolution")?)
        },
        _ => format!("{} {} {} {} {} {}\n",num("x")?,num("y")?,num("width")?,num("height")?,num("state")?,num("has_position")?),
    };
    // Reject invalid values rather than silently rewriting a damaged config.
    from_legacy(name,&raw)?;
    Ok(raw)
}
fn write_document(dir: &Path, doc: &Map<String,Value>) -> io::Result<()> {
    let mut data=serde_json::to_string_pretty(doc).map_err(io::Error::other)?;
    data.push('\n');
    write_file(dir,DOCUMENT,&data)
}
fn parse_document(raw: &str) -> io::Result<Map<String,Value>> {
    serde_json::from_str(raw).map_err(io::Error::other)
}
fn legacy_directory(root: &Path) -> io::Result<Option<std::path::PathBuf>> {
    let dir=root.join("config");
    match fs::symlink_metadata(&dir) {
        Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink()=>Ok(Some(dir)),
        Ok(_)=>Ok(None),
        Err(e) if e.kind()==io::ErrorKind::NotFound=>Ok(None),
        Err(e)=>Err(e),
    }
}
fn remove_migrated(dir:&Path,doc:&Map<String,Value>) -> io::Result<()> {
    // Only delete records whose values are represented in the published file.
    // Keep unrelated files, conflicting records and unreadable data intact.
    for (file,key) in LEGACY {
        if let (Some(value),Some(raw))=(doc.get(key),read_file(dir,file)?) {
            if from_legacy(file,&raw).is_ok_and(|old| &old==value) {
                fs::remove_file(dir.join(file))?;
            }
        }
    }
    if let Some(raw)=read_file(dir,DOCUMENT)? {
        if parse_document(&raw).is_ok_and(|old|old.iter().all(|(k,v)|doc.get(k)==Some(v))) {
            fs::remove_file(dir.join(DOCUMENT))?;
        }
    }
    if fs::read_dir(dir)?.next().is_none() {
        // Non-recursive: never delete unrelated content, including racing writes.
        fs::remove_dir(dir)?;
    }
    Ok(())
}
fn document(root: &Path) -> io::Result<Map<String,Value>> {
    let legacy=legacy_directory(root)?;
    if let Some(raw)=read_file(root,DOCUMENT)? {
        let doc=parse_document(&raw)?;
        if let Some(dir)=legacy.as_deref() { remove_migrated(dir,&doc)?; }
        return Ok(doc);
    }
    let Some(dir)=legacy.as_deref() else { return Ok(Map::new()); };
    // Accept both v1.1.0's five text files and the intermediate candidate
    // JSON + language file. The intermediate JSON takes precedence.
    let old_json=read_file(dir,DOCUMENT)?;
    let mut doc=match old_json.as_deref() {
        Some(raw)=>parse_document(raw)?,
        None=>Map::new(),
    };
    for (file,key) in LEGACY {
        if !doc.contains_key(key) {
            if let Some(raw)=read_file(dir,file)? {
                doc.insert(key.into(),from_legacy(file,&raw)?);
            }
        }
        if let Some(value)=doc.get(key) { to_legacy(file,value)?; }
    }
    if !doc.is_empty() || old_json.is_some() {
        write_document(root,&doc)?;
        remove_migrated(dir,&doc)?;
    } else if fs::read_dir(dir)?.next().is_none() {
        fs::remove_dir(dir)?;
    }
    Ok(doc)
}
pub(super) fn read(root: &Path, name: &str) -> io::Result<Option<String>> {
    document(root)?.get(section(name)?).map(|v|to_legacy(name,v)).transpose()
}
pub(super) fn save(root: &Path, name: &str, value: &str) -> io::Result<()> {
    let mut doc=document(root)?;
    doc.insert(section(name)?.into(),from_legacy(name,value)?);
    write_document(root,&doc)
}

use orca_core::pipeline::{CompressionPolicy,NvencProfile,NvencProfiles};
pub(super) fn policy(root:&Path)->io::Result<CompressionPolicy> {
    let doc=document(root)?;
    let mut p=CompressionPolicy::default();
    let number=|key:&str,default:u32| match doc.get(key) {
        None=>Ok(default),
        Some(v)=>v.as_u64().and_then(|n|u32::try_from(n).ok()).ok_or_else(||invalid(key)),
    };
    p.retry_limit_minutes=number("retry_limit_minutes",p.retry_limit_minutes)?;
    p.video_budget_percent=number("video_budget_percent",p.video_budget_percent)?;
    p.peak_percent=number("peak_percent",p.peak_percent)?;
    p.vbv_percent=number("vbv_percent",p.vbv_percent)?;
    if let Some(v)=doc.get("allow_bpp_downscale") {p.allow_bpp_downscale=v.as_bool().ok_or_else(||invalid("allow_bpp_downscale"))?;}
    if let Some(v)=doc.get("skip_recoverable_errors"){p.skip_recoverable_errors=v.as_bool().ok_or_else(||invalid("skip_recoverable_errors"))?;}
    if let Some(v)=doc.get("web_optimize"){p.web_optimize=v.as_bool().ok_or_else(||invalid("web_optimize"))?;}
    p.nvenc=read_nvenc(&doc)?;
    if !p.valid(){return Err(invalid("compression policy"));}
    Ok(p)
}
const NVENC_KEYS:[&str;3]=["av1","hevc","h264"];
fn read_nvenc(doc:&Map<String,Value>)->io::Result<NvencProfiles>{
    let mut profiles=NvencProfiles::default();
    let Some(group)=doc.get("nvenc") else{return Ok(profiles);};
    if !group.is_object(){return Err(invalid("nvenc"));}
    for (index,key) in NVENC_KEYS.iter().enumerate(){
        let Some(v)=group.get(*key)else{continue;};
        if !v.is_object(){return Err(invalid(key));}
        let p=profiles.0[index];
        let number=|field:&str,default:i32|match v.get(field){
            None=>Ok(default),Some(n)=>n.as_i64().and_then(|n|i32::try_from(n).ok()).ok_or_else(||invalid(field)),
        };
        profiles.0[index]=NvencProfile{multipass:number("multipass",p.multipass)?,b_frames:number("b_frames",p.b_frames)?,
            b_reference:number("b_reference",p.b_reference)?,lookahead:number("lookahead",p.lookahead)?,
            spatial_aq:number("spatial_aq",p.spatial_aq)?,temporal_aq:number("temporal_aq",p.temporal_aq)?,
            limit_enabled:number("limit_enabled",p.limit_enabled)?,limit_mbps:number("limit_mbps",p.limit_mbps)?};
    }
    if !profiles.valid(){return Err(invalid("nvenc"));}
    Ok(profiles)
}
pub(super) fn save_nvenc(root:&Path,profiles:NvencProfiles)->io::Result<()>{
    if !profiles.valid(){return Err(invalid("nvenc"));}
    let mut doc=document(root)?;
    let mut group=doc.get("nvenc").and_then(Value::as_object).cloned().unwrap_or_default();
    for (key,p) in NVENC_KEYS.iter().zip(profiles.0){
        let mut fields=group.get(*key).and_then(Value::as_object).cloned().unwrap_or_default();
        for (field,value) in [("multipass",p.multipass),("b_frames",p.b_frames),("b_reference",p.b_reference),
            ("lookahead",p.lookahead),("spatial_aq",p.spatial_aq),("temporal_aq",p.temporal_aq),
            ("limit_enabled",p.limit_enabled),("limit_mbps",p.limit_mbps)]{
            fields.insert(field.into(),json!(value));
        }
        group.insert((*key).into(),Value::Object(fields));
    }
    doc.insert("nvenc".into(),Value::Object(group));
    write_document(root,&doc)
}
pub(super) fn archive(root:&Path)->io::Result<super::ArchiveOptions>{
    let doc=document(root)?;
    let Some(v)=doc.get("archive")else{return Ok(super::ArchiveOptions::default());};
    let mode=v.get("directory").and_then(Value::as_i64).and_then(|n|i32::try_from(n).ok()).ok_or_else(||invalid("archive directory"))?;
    let path=v.get("custom").and_then(Value::as_str).ok_or_else(||invalid("archive custom"))?;
    let same=v.get("same_name").and_then(Value::as_bool).ok_or_else(||invalid("archive same_name"))?;
    super::ArchiveOptions::parse(mode,path,i32::from(same)).ok_or_else(||invalid("archive"))
}
#[cfg(test)]
pub(super) fn save_advanced(root:&Path,dirs:&str,p:CompressionPolicy)->io::Result<()> {
    let a=archive(root)?;
    save_advanced_with_archive(root,dirs,p,&a)
}
#[cfg(test)]
pub(super) fn save_advanced_with_archive(root:&Path,dirs:&str,p:CompressionPolicy,a:&super::ArchiveOptions)->io::Result<()> {
    save_advanced_options(root,dirs,p,a,retain_review(root)?,parallel_jobs(root)?,output_mode(root)?,normal_same_name(root)?)
}
pub(super) fn save_advanced_options(root:&Path,dirs:&str,p:CompressionPolicy,a:&super::ArchiveOptions,retain:bool,limit:ParallelJobs,mode:OutputMode,normal_same_name:bool)->io::Result<()> {
    if !p.valid(){return Err(invalid("compression policy"));}
    let mut doc=document(root)?;
    let directories=from_legacy("directories.txt",dirs)?;
    if OutputMode::parse(mode as i32,directories["output"].as_str().is_some_and(|s|!s.is_empty())).is_none(){
        return Err(invalid("output_directory_mode"));
    }
    doc.insert("directories".into(),directories);
    doc.insert("output_directory_mode".into(),json!(mode as i32));
    doc.insert("normal_same_name".into(),json!(normal_same_name));
    doc.insert("retry_limit_minutes".into(),json!(p.retry_limit_minutes));
    doc.insert("video_budget_percent".into(),json!(p.video_budget_percent));
    doc.insert("peak_percent".into(),json!(p.peak_percent));
    doc.insert("vbv_percent".into(),json!(p.vbv_percent));
    doc.insert("allow_bpp_downscale".into(),json!(p.allow_bpp_downscale));
    doc.insert("skip_recoverable_errors".into(),json!(p.skip_recoverable_errors));
    doc.insert("web_optimize".into(),json!(p.web_optimize));
    doc.insert("archive".into(),json!({"directory":a.mode(),"custom":a.custom.as_deref().map(|p|p.to_string_lossy()).unwrap_or_default(),"same_name":a.same_name}));
    doc.insert("retain_review_tasks".into(),json!(retain));
    doc.insert("parallel_jobs".into(),json!(limit.count()));
    write_document(root,&doc)
}

const REVIEW:&str="retained-tasks.json";
const REVIEW_LIMIT:u64=128*1024*1024;
pub(super) fn normal_same_name(root:&Path)->io::Result<bool>{
    match document(root)?.get("normal_same_name"){
        None=>Ok(false),Some(v)=>v.as_bool().ok_or_else(||invalid("normal_same_name"))
    }
}
pub(super) fn output_mode(root:&Path)->io::Result<OutputMode>{
    let doc=document(root)?;
    let custom=doc.get("directories").and_then(|d|d.get("output")).and_then(Value::as_str)
        .is_some_and(|p|super::parse_paths(p,"").is_ok_and(|paths|paths.output.is_some()));
    match doc.get("output_directory_mode"){
        None=>Ok(if custom{OutputMode::Custom}else{OutputMode::Portable}),
        Some(v)=>v.as_i64().and_then(|n|i32::try_from(n).ok()).and_then(|n|OutputMode::parse(n,custom))
            .ok_or_else(||invalid("output_directory_mode"))
    }
}
pub(super) fn parallel_jobs(root:&Path)->io::Result<ParallelJobs>{
    match document(root)?.get("parallel_jobs"){
        None=>Ok(ParallelJobs::default()),
        Some(v)=>v.as_i64().and_then(|n|i32::try_from(n).ok()).and_then(ParallelJobs::from_count)
            .ok_or_else(||invalid("parallel_jobs"))
    }
}
pub(super) fn retain_review(root:&Path)->io::Result<bool>{
    match document(root)?.get("retain_review_tasks"){
        None=>Ok(true),Some(v)=>v.as_bool().ok_or_else(||invalid("retain_review_tasks"))
    }
}
pub(super) fn read_review(root:&Path)->io::Result<Option<Vec<u8>>>{
    use std::io::Read;
    let file=match fs::File::open(root.join(REVIEW)){Ok(f)=>f,Err(e) if e.kind()==io::ErrorKind::NotFound=>return Ok(None),Err(e)=>return Err(e)};
    let mut raw=Vec::new();
    file.take(REVIEW_LIMIT+1).read_to_end(&mut raw)?;
    if raw.len() as u64>REVIEW_LIMIT{return Err(invalid(REVIEW));}
    Ok(Some(raw))
}
pub(super) fn save_review(root:&Path,raw:&str)->io::Result<()>{
    if raw.len() as u64>REVIEW_LIMIT{return Err(invalid(REVIEW));}
    if raw=="{\"tasks\":[],\"version\":1}"||raw=="{\"version\":1,\"tasks\":[]}"{return clear_review(root);}
    write_file(root,REVIEW,raw)
}
pub(super) fn clear_review(root:&Path)->io::Result<()>{
    match fs::remove_file(root.join(REVIEW)){Ok(())=>Ok(()),Err(e) if e.kind()==io::ErrorKind::NotFound=>Ok(()),Err(e)=>Err(e)}
}
#[cfg(test)]
mod tests {
    #[test]
    fn review_option_and_snapshot_storage(){
        let root=std::env::temp_dir().join(format!("dotorca-review-config-{}",std::process::id()));
        let _=fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        assert!(retain_review(&root).unwrap());
        assert_eq!(parallel_jobs(&root).unwrap(),ParallelJobs::Two);
        assert!(read_review(&root).unwrap().is_none());
        let raw=r#"{"version":1,"tasks":[{"source":"中文 🎬"}]}"#;
        save_review(&root,raw).unwrap();
        assert_eq!(read_review(&root).unwrap().as_deref(),Some(raw.as_bytes()));
        let next=r#"{"version":1,"tasks":[{"source":"next"}]}"#;
        save_review(&root,next).unwrap();
        assert_eq!(read_review(&root).unwrap().as_deref(),Some(next.as_bytes()));
        save_advanced_options(&root,"\n\n",CompressionPolicy::default(),&super::super::ArchiveOptions::default(),false,ParallelJobs::One,OutputMode::Portable,false).unwrap();
        assert!(!retain_review(&root).unwrap());
        assert_eq!(parallel_jobs(&root).unwrap(),ParallelJobs::One);
        save(&root,LANGUAGE,"zh-CN\n").unwrap();
        assert!(!retain_review(&root).unwrap());
        assert_eq!(parallel_jobs(&root).unwrap(),ParallelJobs::One);
        clear_review(&root).unwrap();
        clear_review(&root).unwrap();
        assert!(read_review(&root).unwrap().is_none());
        fs::remove_dir_all(root).unwrap();
    }
    use super::*;

    #[test]
    fn nvenc_profiles_round_trip_independently_of_general_settings(){
        let dir=std::env::temp_dir().join(format!("orca-nvenc-config-{}",std::process::id()));
        let _=fs::remove_dir_all(&dir);
        assert_eq!(policy(&dir).unwrap().nvenc,NvencProfiles::default());
        let mut profiles=NvencProfiles::default();
        profiles.0[0].multipass=2;
        profiles.0[1].lookahead=4;
        profiles.0[2].limit_enabled=1;
        profiles.0[2].limit_mbps=33;
        save_nvenc(&dir,profiles).unwrap();
        save_advanced(&dir,"\n\n",CompressionPolicy::strict()).unwrap();
        save(&dir,"nvenc-placement.txt","-90 130 720 820 0 1\n").unwrap();
        assert_eq!(policy(&dir).unwrap().nvenc,profiles);
        assert_eq!(policy(&dir).unwrap().retry_limit_minutes,0);
        assert_eq!(read(&dir,"nvenc-placement.txt").unwrap().as_deref(),Some("-90 130 720 820 0 1\n"));
        let old=fs::read_to_string(dir.join(DOCUMENT)).unwrap();
        profiles.0[2].limit_mbps=0;
        assert!(save_nvenc(&dir,profiles).is_err());
        assert_eq!(fs::read_to_string(dir.join(DOCUMENT)).unwrap(),old);
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn archive_options_round_trip_and_safe_default(){
        let dir=std::env::temp_dir().join(format!("orca-archive-config-{}",std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(archive(&dir).unwrap(),super::super::ArchiveOptions::default());
        let custom=dir.join("自定义");
        let a=super::super::ArchiveOptions::parse(2,custom.to_str().unwrap(),1).unwrap();
        save_advanced_with_archive(&dir,"\n\n",CompressionPolicy::default(),&a).unwrap();
        assert_eq!(archive(&dir).unwrap(),a);
        save_advanced(&dir,"\n\n",CompressionPolicy::strict()).unwrap();
        assert_eq!(archive(&dir).unwrap(),a);
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn independent_output_modes_persist_and_migrate(){
        let dir=std::env::temp_dir().join(format!("orca-output-mode-{}",std::process::id()));
        let _=fs::remove_dir_all(&dir);
        let custom=dir.join("普通");
        let archive_custom=dir.join("存档");
        let dirs=format!("{}\n\n",custom.display());
        assert_eq!(output_mode(&dir).unwrap(),OutputMode::Portable);
        assert!(!normal_same_name(&dir).unwrap());
        save(&dir,"directories.txt",&dirs).unwrap();
        assert_eq!(output_mode(&dir).unwrap(),OutputMode::Custom);
        let a=super::super::ArchiveOptions::parse(2,archive_custom.to_str().unwrap(),1).unwrap();
        for mode in [OutputMode::Source,OutputMode::Portable,OutputMode::Custom]{
            save_advanced_options(&dir,&dirs,CompressionPolicy::default(),&a,true,ParallelJobs::One,mode,mode==OutputMode::Source).unwrap();
            assert_eq!(output_mode(&dir).unwrap(),mode);
            assert_eq!(normal_same_name(&dir).unwrap(),mode==OutputMode::Source);
            assert_eq!(archive(&dir).unwrap(),a);
            assert_eq!(read(&dir,"directories.txt").unwrap().as_deref(),Some(dirs.as_str()));
            save(&dir,LANGUAGE,"zh-CN\n").unwrap();
            assert_eq!(output_mode(&dir).unwrap(),mode);
            assert_eq!(normal_same_name(&dir).unwrap(),mode==OutputMode::Source);
        }
        let old=fs::read_to_string(dir.join(DOCUMENT)).unwrap();
        assert!(save_advanced_options(&dir,"\n\n",CompressionPolicy::default(),&a,true,ParallelJobs::One,OutputMode::Custom,true).is_err());
        assert_eq!(fs::read_to_string(dir.join(DOCUMENT)).unwrap(),old);
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn frame_limit_round_trip_and_legacy_default(){
        let old=from_legacy("settings.txt","100 50 0 1 3\n").unwrap();
        assert_eq!(to_legacy("settings.txt",&old).unwrap(),"100 50 0 1 3\n");
        for fps in 1..=3{
            let raw=format!("100 50 0 1 3 {fps}\n");
            let value=from_legacy("settings.txt",&raw).unwrap();
            assert_eq!(value["fps"],fps);
            assert_eq!(to_legacy("settings.txt",&value).unwrap(),raw);
        }
        assert!(from_legacy("settings.txt","100 50 0 1 3 4\n").is_err());
    }
    #[test]
    fn migration_and_independent_updates_preserve_fields() {
        let dir=std::env::temp_dir().join(format!("dotorca-config-{}",std::process::id()));
        let _=fs::remove_dir_all(&dir);
        let legacy=dir.join("config");
        fs::create_dir_all(&legacy).unwrap();
        let output=dir.join("小K & (黑洞) ^ % ! 🎬");
        let dirs=format!("{}\n\n",output.display());
        let old=[
            ("settings.txt","100 68 1 1 3\n"),
            ("directories.txt",dirs.as_str()),
            ("main-placement.txt","-200 80 970 980 0 1\n"),
            ("details-placement.txt","100 200 740 830 0 1\n"),
        ];
        for (name,value) in old {fs::write(legacy.join(name),value).unwrap();}
        fs::write(legacy.join(LANGUAGE),"zh-CN\n").unwrap();
        for (name,value) in old {assert_eq!(read(&dir,name).unwrap().as_deref(),Some(value));}
        assert_eq!(fs::read_dir(&dir).unwrap().count(),1);
        assert!(!legacy.exists());
        let doc:Value=serde_json::from_str(&fs::read_to_string(dir.join(DOCUMENT)).unwrap()).unwrap();
        assert_eq!(doc["language"],"zh-CN");
        assert_eq!(policy(&dir).unwrap().retry_limit_minutes,10);
        save_advanced(&dir,&dirs,CompressionPolicy::strict()).unwrap();
        assert_eq!(policy(&dir).unwrap().retry_limit_minutes,0);
        assert_eq!(doc["encoding"]["percent"],"68");
        assert_eq!(doc["main_window"]["x"],-200);
        assert_eq!(doc["directories"]["output"].as_str(),output.to_str());
        save(&dir,"main-placement.txt","0 0 880 640 1 1\n").unwrap();
        assert!(read(&dir,"advanced-placement.txt").unwrap().is_none());
        save(&dir,"advanced-placement.txt","-90 130 720 820 0 1\n").unwrap();
        assert_eq!(read(&dir,"advanced-placement.txt").unwrap().as_deref(),Some("-90 130 720 820 0 1\n"));
        for (name,value) in old {if name!="main-placement.txt" {assert_eq!(read(&dir,name).unwrap().as_deref(),Some(value));}}
        assert_eq!(read(&dir,LANGUAGE).unwrap().as_deref(),Some("zh-CN\n"));
        assert_eq!(read(&dir,"main-placement.txt").unwrap().as_deref(),Some("0 0 880 640 1 1\n"));
        // Interrupted migration cleanup: only remove identical old records.
        fs::create_dir(&legacy).unwrap();
        fs::write(legacy.join("settings.txt"),old[0].1).unwrap();
        fs::write(legacy.join("unrelated.txt"),"keep").unwrap();
        assert!(read(&dir,"settings.txt").unwrap().is_some());
        assert!(!legacy.join("settings.txt").exists());
        assert!(legacy.join("unrelated.txt").exists());
        save(&dir,LANGUAGE,"en\n").unwrap();
        assert_eq!(read(&dir,LANGUAGE).unwrap().as_deref(),Some("en\n"));
        assert_eq!(policy(&dir).unwrap().retry_limit_minutes,0);
        save_advanced(&dir,&dirs,CompressionPolicy{retry_limit_minutes:120,..CompressionPolicy::default()}).unwrap();
        assert_eq!(policy(&dir).unwrap().retry_limit_minutes,120);
        let custom=CompressionPolicy{retry_limit_minutes:0,video_budget_percent:90,peak_percent:110,vbv_percent:150,allow_bpp_downscale:false,skip_recoverable_errors:false,web_optimize:true,..CompressionPolicy::default()};
        save_advanced(&dir,&dirs,custom).unwrap();
        assert_eq!(policy(&dir).unwrap(),custom);
        save_advanced(&dir,&dirs,CompressionPolicy::default()).unwrap();
        assert_eq!(policy(&dir).unwrap(),CompressionPolicy::default());
        // A corrupt new file is not overwritten by a later save.
        fs::write(dir.join(DOCUMENT),"{bad").unwrap();
        assert!(save(&dir,"settings.txt","100 50 0 1 0\n").is_err());
        assert_eq!(fs::read_to_string(dir.join(DOCUMENT)).unwrap(),"{bad");
        fs::remove_dir_all(&dir).unwrap();
    }
    #[test]
    fn migrate_intermediate_json_and_language() {
        let root=std::env::temp_dir().join(format!("dotorca-config-intermediate-{}",std::process::id()));
        let _=fs::remove_dir_all(&root);
        let legacy=root.join("config");
        fs::create_dir_all(&legacy).unwrap();
        let old=json!({"encoding":{"mib":"100","percent":"50","mode":1,"codec":1,"resolution":3},"extra":123});
        fs::write(legacy.join(DOCUMENT),old.to_string()).unwrap();
        fs::write(legacy.join(LANGUAGE),"en\n").unwrap();
        assert_eq!(read(&root,LANGUAGE).unwrap().as_deref(),Some("en\n"));
        assert!(!legacy.exists());
        let doc:Value=serde_json::from_str(&fs::read_to_string(root.join(DOCUMENT)).unwrap()).unwrap();
        assert_eq!(doc["extra"],123);
        assert_eq!(doc["encoding"],old["encoding"]);
        assert_eq!(doc["language"],"en");
        fs::remove_dir_all(&root).unwrap();
    }

}
