//! CUI callbacks run on one thread. Rust copies incoming UTF-8 and keeps
//! one immutable snapshot per frame. No worker calls back into C.
use orca_core::{
    budget::Codec,
    pipeline::{CompressionPolicy,NvencProfile,NvencProfiles},
    localized, message,
    text::{self, Language, Msg},
    queue::{ArchiveDirectory, Job, ParallelJobs, Paths, Phase, Queue, Settings, Target},
};
use std::{cell::RefCell, ffi::c_char, fs, io, path::{Path, PathBuf}, ptr, sync::Arc};

#[derive(Default)]
struct Gui {
    queue: Option<Queue>,
    snapshot: Vec<Arc<Job>>,
    frame_slots:u32,
    frame_notice:String,
    notice: String,
    language: Language,
    paths: Paths,
    output_mode:OutputMode,
    normal_same_name:bool,
    policy: CompressionPolicy,
    archive:ArchiveOptions,
    retain_review:bool,
    parallel_jobs:ParallelJobs,
    review_initialized:bool,
    review_read_failed:bool,
}

#[repr(i32)]
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
enum OutputMode { #[default] Portable=0, Source=1, Custom=2 }
impl OutputMode {
    fn parse(mode:i32,custom_available:bool)->Option<Self>{
        match mode{0=>Some(Self::Portable),1=>Some(Self::Source),2 if custom_available=>Some(Self::Custom),_=>None}
    }
    fn apply(self,mut paths:Paths)->Paths{
        paths.output_source=self==Self::Source;
        if self!=Self::Custom{paths.output=None;}
        paths
    }
}

#[derive(Clone,Debug,Default,PartialEq,Eq)]
struct ArchiveOptions {
    directory:ArchiveDirectory,
    custom:Option<PathBuf>,
    same_name:bool,
}
impl ArchiveOptions {
    fn parse(mode:i32,path:&str,same_name:i32)->Option<Self>{
        let directory=match mode{0=>ArchiveDirectory::Global,1=>ArchiveDirectory::Source,2=>ArchiveDirectory::Custom,_=>return None};
        if !(0..=1).contains(&same_name){return None;}
        let custom=parse_paths(path,"").ok()?.output;
        if directory==ArchiveDirectory::Custom&&custom.is_none(){return None;}
        Some(Self{directory,custom,same_name:same_name==1})
    }
    fn mode(&self)->i32{match self.directory{ArchiveDirectory::Global=>0,ArchiveDirectory::Source=>1,ArchiveDirectory::Custom=>2}}
    fn apply(&self,settings:Settings,mut paths:Paths)->(Settings,Paths){
        if settings.target()==Target::Archive{
            if self.directory==ArchiveDirectory::Custom{paths.output=self.custom.clone();paths.output_source=false;}
            (settings.with_archive_options(self.directory,self.same_name),paths)
        }else{(settings,paths)}
    }
}

impl Gui {
    fn queue(&mut self) -> Result<&Queue, String> {
        if self.queue.is_none() {
            let exe = std::env::current_exe().map_err(|e| message!(LocateExe,e))?;
            let root = exe.parent().ok_or(text::en(Msg::ExeDirectory))?;
            let queue=Queue::portable(root.into()).map_err(|e| message!(StartQueue,e))?;
            queue.set_parallel_limit(self.parallel_jobs);
            self.queue=Some(queue);
        }
        Ok(self.queue.as_ref().expect("initialized queue"))
    }
}

thread_local! {
    static APP: RefCell<Gui> = RefCell::new(Gui::default());
}

#[cfg(any(windows, test))]
pub fn shutdown() {
    let queue = APP.with_borrow_mut(|app| app.queue.take());
    if let Some(queue) = queue { queue.shutdown(); }
}
#[cfg(windows)]
pub fn shutdown_persist()->io::Result<()>{
    let (queue,initialized,enabled,read_failed)=APP.with_borrow_mut(|app|
        (app.queue.take(),app.review_initialized,app.retain_review,app.review_read_failed));
    let jobs=queue.map_or_else(Vec::new,Queue::shutdown_snapshot);
    // A secondary SendTo process never initializes the GUI and must not write.
    if !initialized{return Ok(());}
    if read_failed{
        if enabled&&jobs.iter().any(|j|j.phase==Phase::Failed||(j.phase==Phase::Published&&j.recovered_errors)){
            return Err(io::Error::other("Existing retained-task snapshot could not be read; preserved without overwrite"));
        }
        return Ok(());
    }
    let root=config_dir()?;
    if enabled{config::save_review(&root,&orca_core::queue::review_snapshot(&jobs)?)}else{config::clear_review(&root)}
}

fn boundary(action: impl FnOnce(&mut Gui) -> i32) -> i32 {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| APP.with_borrow_mut(action)))
        .unwrap_or(-1)
}


fn config_dir() -> io::Result<PathBuf> {
    let exe = std::env::current_exe()?;
    let parent = exe.parent().ok_or_else(|| io::Error::other(text::en(Msg::ExeDirectory)))?;
    Ok(parent.to_path_buf())
}

mod config;

fn save_config(name: &str, value: &str) -> io::Result<()> {
    config::save(&config_dir()?, name, value)
}
fn read_config(name: &str) -> io::Result<Option<String>> {
    config::read(&config_dir()?, name)
}
#[no_mangle]
pub extern "C" fn orca_ui_init(system_zh: i32) -> i32 {
    boundary(|app| {
        app.language = if system_zh != 0 { Language::Zh } else { Language::En };
        match read_config("ui-language.txt") {
            Ok(Some(s)) => match s.trim() {
                "zh-CN" => app.language = Language::Zh,
                "en" => app.language = Language::En,
                _ => {}
            },
            Err(e) => app.notice = message!(ConfigRead,e),
            Ok(None) => {}
        }
        match read_config("directories.txt") {
            Ok(Some(s)) => if let Some((output,tools)) = s.split_once('\n') {
                if let Ok(paths) = parse_paths(output.trim_end_matches('\r'),tools.trim_end_matches(['\r','\n'])) { app.paths = paths; }
            },
            Err(e) => app.notice = message!(ConfigRead,e),
            Ok(None) => {}
        }
        match config_dir().and_then(|root|config::output_mode(&root)){
            Ok(mode)=>app.output_mode=mode,
            Err(e)=>{app.output_mode=if app.paths.output.is_some(){OutputMode::Custom}else{OutputMode::Portable};app.notice=message!(ConfigRead,e);}
        }
        match config_dir().and_then(|root|config::normal_same_name(&root)){
            Ok(enabled)=>app.normal_same_name=enabled,
            Err(e)=>{app.normal_same_name=false;app.notice=message!(ConfigRead,e);}
        }
        match config_dir().and_then(|root|config::policy(&root)) {
            Ok(policy)=>app.policy=policy,
            Err(e)=>app.notice=message!(ConfigRead,e),
        }
        match config_dir().and_then(|root|config::archive(&root)){
            Ok(options)=>app.archive=options,
            Err(e)=>{app.archive=ArchiveOptions::default();app.notice=message!(ConfigRead,e);}
        }
        match config_dir().and_then(|root|config::parallel_jobs(&root)){
            Ok(limit)=>app.parallel_jobs=limit,
            Err(e)=>{app.parallel_jobs=ParallelJobs::default();app.notice=message!(ConfigRead,e);}
        }
        if let Some(queue)=&app.queue{queue.set_parallel_limit(app.parallel_jobs);}
        app.review_initialized=true;
        match config_dir().and_then(|root|config::retain_review(&root)){
            Ok(enabled)=>app.retain_review=enabled,
            Err(e)=>{app.review_read_failed=true;app.notice=message!(ConfigRead,e);}
        }
        if app.retain_review&&!app.review_read_failed{
            let result=(||->io::Result<()>{
                let root=config_dir()?;
                if let Some(raw)=config::read_review(&root)?{
                    app.queue().map_err(io::Error::other)?.restore_review(&raw)?;
                }
                Ok(())
            })();
            if let Err(e)=result{app.review_read_failed=true;app.notice=message!(ConfigRead,e);}
        }
        i32::from(app.language == Language::Zh)
    })
}
fn language() -> Language {
    APP.try_with(|app| app.try_borrow().map_or(Language::En, |app| app.language)).unwrap_or(Language::En)
}
#[no_mangle]
pub extern "C" fn orca_label(id: u32) -> *const c_char {
    text::label(language(), id).as_ptr()
}
#[no_mangle]
pub extern "C" fn orca_set_language(zh: i32) -> i32 {
    boundary(|app| {
        app.language = if zh != 0 { Language::Zh } else { Language::En };
        match save_config("ui-language.txt", if zh != 0 { "zh-CN\n" } else { "en\n" }) {
            Ok(()) => { app.notice.clear(); 1 },
            Err(e) => { app.notice = message!(ConfigError,e); 0 },
        }
    })
}
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Placement { x:i32, y:i32, width:i32, height:i32, state:i32, has_position:i32 }
impl Placement {
    fn valid(&self) -> bool {
        (360..=8192).contains(&self.width) && (280..=8192).contains(&self.height)
            && (0..=1).contains(&self.state) && (0..=1).contains(&self.has_position)
    }
}
#[no_mangle]
pub unsafe extern "C" fn orca_load_placement(kind: i32, out: *mut Placement) -> i32 {
    if out.is_null() || !out.is_aligned() { return -1; }
    boundary(|app| {
        match read_config(match kind {0=>"main-placement.txt",1=>"details-placement.txt",2=>"advanced-placement.txt",3=>"nvenc-placement.txt",_=>return 0}) {
            Ok(Some(s)) => {
                let Ok(values) = s.split_whitespace().map(str::parse::<i32>).collect::<Result<Vec<_>,_>>() else { return 0; };
                let [x,y,width,height,state,has_position] = values.as_slice() else { return 0; };
                let p = Placement{x:*x,y:*y,width:*width,height:*height,state:*state,has_position:*has_position};
                if !p.valid() { return 0; }
                unsafe { out.write(p) };
                1
            }
            Err(e) => { app.notice = message!(ConfigRead,e); 0 }
            Ok(None) => 0,
        }
    })
}
#[no_mangle]
pub unsafe extern "C" fn orca_save_placement(kind: i32, value: *const Placement) -> i32 {
    if value.is_null() || !value.is_aligned() { return -1; }
    boundary(|app| {
        let p = unsafe { value.read() };
        if !p.valid() { return 0; }
        match save_config(match kind {0=>"main-placement.txt",1=>"details-placement.txt",2=>"advanced-placement.txt",3=>"nvenc-placement.txt",_=>return 0}, &format!("{} {} {} {} {} {}\n",p.x,p.y,p.width,p.height,p.state,p.has_position)) {
            Ok(()) => 1,
            Err(e) => { app.notice = message!(ConfigError,e); 0 }
        }
    })
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct UiSettings { mib:[c_char;24], percent:[c_char;24], mode:i32, codec:i32, resolution:i32, fps:i32 }
fn settings_valid(mib:&str, percent:&str, mode:i32, codec:i32, resolution:i32) -> bool {
    !mib.is_empty() && !percent.is_empty() && mib.len()<24 && percent.len()<24
        && mib.bytes().all(|b|b.is_ascii_digit()) && percent.bytes().all(|b|b.is_ascii_digit())
        && (0..=2).contains(&mode) && (0..=2).contains(&codec) && (0..=3).contains(&resolution)
}
#[no_mangle]
pub unsafe extern "C" fn orca_load_settings(out:*mut UiSettings) -> i32 {
    if out.is_null() || !out.is_aligned() { return -1; }
    boundary(|app| {
        let s = match read_config("settings.txt") { Ok(Some(s))=>s, Ok(None)=>return 0, Err(e)=>{app.notice=message!(ConfigRead,e);return 0;} };
        let parts:Vec<_>=s.split_whitespace().collect();
        let (mib,pct,mode,codec,res,fps)=match parts.as_slice(){
            [mib,pct,mode,codec,res]=>(*mib,*pct,*mode,*codec,*res,0),
            [mib,pct,mode,codec,res,fps]=>{let Ok(fps)=fps.parse::<i32>() else{return 0;};(*mib,*pct,*mode,*codec,*res,fps)},
            _=>return 0,
        };
        let (Ok(mode),Ok(codec),Ok(resolution))=(mode.parse::<i32>(),codec.parse::<i32>(),res.parse::<i32>()) else {return 0;};
        if !settings_valid(mib,pct,mode,codec,resolution) || orca_core::budget::FrameLimit::from_index(fps).is_none() { return 0; }
        let mut v=UiSettings{mib:[0;24],percent:[0;24],mode,codec,resolution,fps};
        unsafe { write_text(v.mib.as_mut_ptr(),24,mib);write_text(v.percent.as_mut_ptr(),24,pct);out.write(v); }
        1
    })
}
#[no_mangle]
pub unsafe extern "C" fn orca_save_settings(value:*const UiSettings) -> i32 {
    if value.is_null() || !value.is_aligned() {return -1;}
    boundary(|app| {
        let v=unsafe{value.read()};
        let parse=|buf:&[c_char;24]| -> Option<String> {
            let end=buf.iter().position(|&c|c==0)?;
            String::from_utf8(buf[..end].iter().map(|&c|c as u8).collect()).ok()
        };
        let (Some(mib),Some(pct))=(parse(&v.mib),parse(&v.percent)) else{return 0;};
        if !settings_valid(&mib,&pct,v.mode,v.codec,v.resolution) || orca_core::budget::FrameLimit::from_index(v.fps).is_none() {return 0;}
        match save_config("settings.txt",&format!("{} {} {} {} {} {}\n",mib,pct,v.mode,v.codec,v.resolution,v.fps)) {
            Ok(())=>1,Err(e)=>{app.notice=message!(ConfigError,e);0}
        }
    })
}
fn parse_paths(output:&str,tools:&str) -> Result<Paths,()> {
    let parse=|s:&str| -> Result<Option<PathBuf>,()> {
        if s.is_empty(){return Ok(None);}
        if s.chars().any(char::is_control) || !Path::new(s).is_absolute(){return Err(());}
        Ok(Some(PathBuf::from(s)))
    };
    Ok(Paths{output:parse(output)?,tools:parse(tools)?,output_source:false})
}
#[no_mangle]
pub unsafe extern "C" fn orca_get_directory(kind:i32,out:*mut c_char,cap:usize) -> i32 {
    boundary(|app| {
        let path=match kind{0=>&app.paths.output,1=>&app.paths.tools,2=>&app.archive.custom,_=>return 0};
        let s=path.as_deref().map(|p|p.to_string_lossy()).unwrap_or_default();
        i32::from(unsafe{write_text(out,cap,&s)})
    })
}
#[repr(C)]
#[derive(Clone,Copy)]
pub struct UiPolicy {
    retry:[c_char;12],budget:[c_char;12],peak:[c_char;12],vbv:[c_char;12],bpp:i32,recover:i32,web_optimize:i32,
}
impl UiPolicy {
    fn from_policy(p:CompressionPolicy)->Self {
        let mut v=Self{retry:[0;12],budget:[0;12],peak:[0;12],vbv:[0;12],bpp:i32::from(p.allow_bpp_downscale),recover:i32::from(p.skip_recoverable_errors),web_optimize:i32::from(p.web_optimize)};
        for (buf,n) in [(&mut v.retry,p.retry_limit_minutes),(&mut v.budget,p.video_budget_percent),(&mut v.peak,p.peak_percent),(&mut v.vbv,p.vbv_percent)] {
            unsafe{write_text(buf.as_mut_ptr(),buf.len(),&n.to_string());}
        }
        v
    }
    fn parse(self)->Option<CompressionPolicy> {
        let number=|buf:&[c_char;12]| {
            let end=buf.iter().position(|&c|c==0)?;
            let bytes:Vec<_>=buf[..end].iter().map(|&c|c as u8).collect();
            if bytes.is_empty() || !bytes.iter().all(u8::is_ascii_digit){return None;}
            std::str::from_utf8(&bytes).ok()?.parse::<u32>().ok()
        };
        if !(0..=1).contains(&self.bpp)||!(0..=1).contains(&self.recover)||!(0..=1).contains(&self.web_optimize){return None;}
        let p=CompressionPolicy{retry_limit_minutes:number(&self.retry)?,video_budget_percent:number(&self.budget)?,
            peak_percent:number(&self.peak)?,vbv_percent:number(&self.vbv)?,allow_bpp_downscale:self.bpp==1,skip_recoverable_errors:self.recover==1,web_optimize:self.web_optimize==1,..CompressionPolicy::default()};
        p.valid().then_some(p)
    }
}
#[no_mangle]
pub unsafe extern "C" fn orca_get_policy(out:*mut UiPolicy,defaults:i32)->i32 {
    if out.is_null() || !out.is_aligned(){return -1;}
    boundary(|app|{
        unsafe{out.write(UiPolicy::from_policy(if defaults!=0{CompressionPolicy::default()}else{app.policy}));}
        1
    })
}
#[no_mangle]
pub unsafe extern "C" fn orca_get_archive(mode:*mut i32,same_name:*mut i32)->i32{
    if mode.is_null()||same_name.is_null()||!mode.is_aligned()||!same_name.is_aligned(){return -1;}
    boundary(|app|{unsafe{mode.write(app.archive.mode());same_name.write(i32::from(app.archive.same_name));}1})
}
// Exactly three repr(C) profiles, ordered AV1 / HEVC / H264. The C
// window edits a private draft; saved settings and running jobs stay intact.
#[no_mangle]
pub unsafe extern "C" fn orca_get_nvenc(codec:i32,out:*mut NvencProfile,defaults:i32)->i32{
    if out.is_null()||!out.is_aligned()||!(0..=2).contains(&codec){return -1;}
    boundary(|app|{
        unsafe{out.write(if defaults!=0{NvencProfile::default()}else{app.policy.nvenc.0[codec as usize]});}
        1
    })
}
#[no_mangle]
pub unsafe extern "C" fn orca_set_nvenc(profiles:*const NvencProfile,count:usize)->i32{
    if profiles.is_null()||!profiles.is_aligned()||count!=3{return -1;}
    boundary(|app|{
        let values=NvencProfiles(unsafe{[profiles.read(),profiles.add(1).read(),profiles.add(2).read()]});
        if !values.valid(){return 0;}
        match config_dir().and_then(|root|config::save_nvenc(&root,values)){
            Ok(())=>{app.policy.nvenc=values;app.notice.clear();1}
            Err(e)=>{app.notice=message!(ConfigError,e);2}
        }
    })
}
#[no_mangle]
pub extern "C" fn orca_get_retain_review()->i32{boundary(|app|i32::from(app.retain_review))}
#[no_mangle]
pub extern "C" fn orca_get_parallel_jobs()->i32{boundary(|app|app.parallel_jobs.count() as i32)}
#[no_mangle]
pub extern "C" fn orca_get_output_mode()->i32{boundary(|app|app.output_mode as i32)}
#[no_mangle]
pub extern "C" fn orca_get_normal_same_name()->i32{boundary(|app|i32::from(app.normal_same_name))}
#[no_mangle]
pub unsafe extern "C" fn orca_set_advanced(output:*const c_char,on:usize,tools:*const c_char,tn:usize,value:*const UiPolicy,
    archive_mode:i32,archive_path:*const c_char,archive_len:usize,same_name:i32,retain_review:i32,parallel_jobs:i32,output_mode:i32,normal_same_name:i32) -> i32 {
    if value.is_null() || !value.is_aligned(){return -1;}
    boundary(|app| {
        let out=if on==0 {""} else {match unsafe{utf8(output,on,131072)}{Ok(v)=>v,Err(_)=>return 0}};
        let tool=if tn==0 {""} else {match unsafe{utf8(tools,tn,131072)}{Ok(v)=>v,Err(_)=>return 0}};
        let Ok(paths)=parse_paths(out,tool) else{return 0;};
        let Some(mode)=OutputMode::parse(output_mode,paths.output.is_some())else{return 0;};
        if paths.tools.is_some() && paths.resolve_tools(Path::new("")).is_none(){return 0;}
        let Some(mut policy)=(unsafe{value.read()}).parse() else{return 2;};
        policy.nvenc=app.policy.nvenc;
        let custom=if archive_len==0{""}else{match unsafe{utf8(archive_path,archive_len,131072)}{Ok(v)=>v,Err(_)=>return 0}};
        let Some(archive)=ArchiveOptions::parse(archive_mode,custom,same_name)else{return 0;};
        if !(0..=1).contains(&retain_review)||!(0..=1).contains(&normal_same_name){return 2;}
        let enabled=retain_review==1;
        let Some(limit)=ParallelJobs::from_count(parallel_jobs)else{return 2;};
        match config_dir().and_then(|root|config::save_advanced_options(&root,&format!("{out}\n{tool}\n"),policy,&archive,enabled,limit,mode,normal_same_name==1)){
            Ok(())=>{
                app.paths=paths;app.output_mode=mode;app.normal_same_name=normal_same_name==1;app.policy=policy;app.archive=archive;app.retain_review=enabled;app.parallel_jobs=limit;app.notice.clear();
                if let Some(queue)=&app.queue{queue.set_parallel_limit(limit);}
                if !enabled{
                    app.review_read_failed=false;
                    if let Err(e)=config_dir().and_then(|root|config::clear_review(&root)){app.notice=message!(ConfigError,e);}
                }
                1
            },
            Err(e)=>{app.notice=message!(ConfigError,e);3}
        }
    })
}

// SAFETY: the caller supplies a readable buffer of len bytes, held for this
// call. The limit is larger than a UTF-8 Windows extended-length path.
unsafe fn utf8<'a>(value: *const c_char, len: usize, max: usize) -> Result<&'a str, &'static str> {
    if value.is_null() || len == 0 || len > max {
        return Err(text::en(Msg::InvalidLength));
    }
    let bytes = unsafe { std::slice::from_raw_parts(value.cast::<u8>(), len) };
    std::str::from_utf8(bytes)
        .ok()
        .filter(|value| !value.contains('\0'))
        .ok_or(text::en(Msg::InvalidUtf8))
}

// SAFETY: out has capacity writable bytes for the duration of the call.
// Always terminate, truncating on a UTF-8 boundary when space is limited.
unsafe fn write_text(out: *mut c_char, capacity: usize, text: &str) -> bool {
    if out.is_null() || capacity == 0 {
        return false;
    }
    let len = text.floor_char_boundary(text.len().min(capacity - 1));
    unsafe {
        ptr::copy_nonoverlapping(text.as_ptr(), out.cast::<u8>(), len);
        *out.add(len) = 0;
    }
    true
}

#[no_mangle]
pub unsafe extern "C" fn orca_add_path(
    path: *const c_char,
    path_len: usize,
) -> i32 {
    boundary(|app| {
        let added = (|| {
            let path = unsafe { utf8(path, path_len, 131_072) }?;
            let paths = app.paths.clone();
            app.queue()?.add_with_paths(Path::new(path), paths)?;
            Ok::<_, String>(())
        })();
        match added {
            Ok(()) => 1,
            Err(error) => {
                app.notice = error;
                0
            }
        }
    })
}

// Clipboard text is one complete path per line, optionally enclosed in
// double quotes (Everything / Explorer). No shell interpretation, file
// extension whitelist or synchronous filesystem access.
fn clipboard_path(line: &str) -> Option<&Path> {
    let line = line.trim();
    let path = if let Some(rest) = line.strip_prefix('"') {
        rest.strip_suffix('"')?
    } else { line };
    if path.is_empty() || path.contains('"') || path.chars().any(char::is_control)
        || path.len() > 131_072 {
        return None;
    }
    let path = Path::new(path);
    (path.is_absolute() && path.file_stem().is_some()).then_some(path)
}

#[no_mangle]
pub unsafe extern "C" fn orca_import_clipboard(value: *const c_char, len: usize) -> i32 {
    boundary(|app| {
        let input = if !value.is_null() && len == 0 { Ok("") }
            else { unsafe { utf8(value, len, 2 * 1024 * 1024) } };
        let Ok(input) = input else {
            app.notice = text::en(Msg::ClipboardUnreadable).into();
            return 0;
        };
        let (mut added, mut invalid, mut rejected) = (0, 0, 0);
        let mut first_error: Option<String> = None;
        for line in input.lines().filter(|line| !line.trim().is_empty()) {
            let Some(path) = clipboard_path(line) else { invalid += 1; continue; };
            if first_error.is_some() { rejected += 1; continue; }
            let paths = app.paths.clone();
            let result = app.queue().and_then(|q| q.add_with_paths(path, paths).map_err(str::to_owned));
            match result {
                Ok(_) => added += 1,
                Err(e) => { rejected += 1; first_error = Some(e); }
            }
        }
        app.notice = match first_error {
            Some(error) => message!(ClipboardImportError, added, invalid, rejected, error),
            None => message!(ClipboardImport, added, invalid, rejected),
        };
        1
    })
}

#[no_mangle]
pub unsafe extern "C" fn orca_start(
    size: *const c_char,
    size_len: usize,
    mode: i32,
    codec: i32,
    edge: u32,
    fps: i32,
) -> i32 {
    boundary(|app| {
        app.notice.clear();
        let started = (|| {
            let value = if mode==2 {0} else {unsafe { utf8(size,size_len,24) }?
                .trim().parse::<u64>().map_err(|_|text::en(Msg::WholeTarget))?};
            let codec = match codec {
                0 => Codec::H264,
                1 => Codec::Hevc,
                2 => Codec::Av1,
                _ => return Err(text::en(Msg::InvalidCodec).into()),
            };
            let settings = match mode {
                0 => Settings::new(value, codec, edge)?,
                1 => Settings::percentage(value, codec, edge)?,
                2 => Settings::archive(edge)?,
                _ => return Err(text::en(Msg::InvalidMode).into()),
            };
            let paths = app.paths.clone();
            let frame_limit=orca_core::budget::FrameLimit::from_index(fps).ok_or(text::en(Msg::InvalidFrameLimit))?;
            let settings=settings.with_frame_limit(frame_limit).with_policy(app.policy).with_normal_same_name(app.normal_same_name);
            let (settings,paths)=app.archive.apply(settings,app.output_mode.apply(paths));
            app.queue()?.start_with_paths(settings,paths)?;
            Ok::<_, String>(())
        })();
        match started {
            Ok(()) => 1,
            Err(error) => {
                app.notice = error;
                0
            }
        }
    })
}

#[no_mangle]
pub extern "C" fn orca_action(action: u32, id: u32) -> i32 {
    boundary(|app| {
        app.notice.clear();
        let Some(queue) = &app.queue else {
            return 0;
        };
        match action {
            1 => queue.cancel(id),
            2|3 => {
                if queue.archive_delete_status().1{return 0;}
                if action==2{queue.clear_finished();}else{queue.clear_all();}
                // Explicit clear also invalidates the previous session snapshot.
                if app.review_initialized{
                    match config_dir().and_then(|root|config::clear_review(&root)){
                        Ok(())=>app.review_read_failed=false,
                        Err(e)=>app.notice=message!(ConfigError,e),
                    }
                }
            },
            5 => if let Err(error)=queue.delete_archived_sources(){app.notice=error.into();return 0;},
            6|7 => {
                let Some((_,ffprobe))=config_dir().ok().and_then(|root|app.paths.resolve_tools(&root))else{
                    app.notice=text::en(Msg::ReviewUnavailable).into();return 0;
                };
                let result=if action==6{queue.confirm_warning(id,ffprobe)}else{queue.confirm_warning_batch(id as usize,ffprobe)};
                if let Err(error)=result{app.notice=error.into();return 0;}
            },
            4 => if let Err(error) = queue.reset(id) {
                app.notice = error.into();
                return 0;
            },
            _ => return 0,
        }
        1
    })
}

#[no_mangle]
pub extern "C" fn orca_archive_delete_count()->i32{
    boundary(|app|app.queue.as_ref().map_or(0,|q|{
        let (count,deleting,_)=q.archive_delete_status();if deleting{-1}else{count as i32}
    }))
}

#[no_mangle]
pub extern "C" fn orca_warning_batch_count()->i32{
    boundary(|app|app.queue.as_ref().map_or(0,|q|q.warning_batch_count() as i32))
}

// Category IDs are shared with the native status strip. Zero is the
// unfiltered view (and the category of nonterminal tasks).
fn result_category(phase:Phase,warn:bool)->u32{
    match phase{
        Phase::Published=>if warn{2}else{1},
        Phase::Skipped=>3,
        Phase::Failed=>4,
        Phase::Cancelled=>5,
        _=>0,
    }
}
fn result_counts(rows:impl IntoIterator<Item=(Phase,bool)>)->[u32;6]{
    let mut counts=[0;6];
    for (phase,warn) in rows{counts[result_category(phase,warn) as usize]+=1;}
    counts
}
// Only published, smaller archive outputs with frozen same-name settings
// contribute. A replaced path is not proof that its recovery backup was
// deleted: archive_delete_error must also be clear.
fn same_name_space(job:&Job,archive:bool)->(u64,u64){
    if job.phase!=Phase::Published || job.output.is_none() ||
        !job.settings.is_some_and(|s|if archive{s.archive_same_name()}else{s.normal_same_name()}){
        return (0,0);
    }
    let Some((source,output))=job.source_bytes.zip(job.bytes) else{return (0,0);};
    if output==0||output>=source{return (0,0);}
    let delta=source-output;
    if job.source_deleted{
        if !job.recovered_errors&&job.archive_delete_error.is_none(){(delta,0)}else{(0,0)}
    }else if job.recovered_errors{
        (0,delta)
    }else{(0,0)}
}
#[repr(C)]
pub struct QueueSummary{
    total:u32,finished:u32,slots:u32,saved:u32,warnings:u32,skipped:u32,failed:u32,cancelled:u32,
    released_bytes:u64,pending_bytes:u64,normal_released_bytes:u64,normal_pending_bytes:u64,archive_same_name:u32,normal_same_name:u32,
}
fn queue_summary(app:&Gui)->QueueSummary{
    let c=result_counts(app.snapshot.iter().map(|j|(j.phase,j.recovered_errors)));
    let (released_bytes,pending_bytes)=if app.archive.same_name{
        app.snapshot.iter().map(|j|same_name_space(j,true)).fold((0u64,0u64),|(a,b),(x,y)|
            (a.saturating_add(x),b.saturating_add(y)))
    }else{(0,0)};
    let (normal_released_bytes,normal_pending_bytes)=if app.normal_same_name{
        app.snapshot.iter().map(|j|same_name_space(j,false)).fold((0u64,0u64),|(a,b),(x,y)|
            (a.saturating_add(x),b.saturating_add(y)))
    }else{(0,0)};
    QueueSummary{total:c.iter().sum(),finished:c[1..].iter().sum(),slots:app.frame_slots,saved:c[1],warnings:c[2],skipped:c[3],failed:c[4],cancelled:c[5],
        released_bytes,pending_bytes,normal_released_bytes,normal_pending_bytes,archive_same_name:u32::from(app.archive.same_name),normal_same_name:u32::from(app.normal_same_name)}
}
#[no_mangle]
pub unsafe extern "C" fn orca_summary(out:*mut QueueSummary,capacity:usize,notice:*mut c_char,notice_capacity:usize)->i32{
    if out.is_null()||!out.is_aligned()||capacity!=std::mem::size_of::<QueueSummary>()||notice.is_null()||notice_capacity==0{return -1;}
    boundary(|app|{
        unsafe{out.write(queue_summary(app));write_text(notice,notice_capacity,&app.frame_notice);}
        1
    })
}
#[no_mangle]
pub extern "C" fn orca_row_matches(index:u32,filter:u32)->i32{
    if filter>5{return -1;}
    boundary(|app|app.snapshot.get(index as usize).map_or(-1,|j|i32::from(filter==0||result_category(j.phase,j.recovered_errors)==filter)))
}

#[no_mangle]
pub unsafe extern "C" fn orca_frame(out: *mut c_char, capacity: usize, count: *mut u32) -> i32 {
    if count.is_null() || !count.is_aligned() || out.is_null() || capacity == 0 {
        return -1;
    }
    boundary(|app| {
        let (snapshot, clearing, slots) = app.queue.as_ref().map_or_else(
            || (Vec::new(), false, 1), Queue::snapshot_status);
        app.snapshot = snapshot;
        app.frame_slots=slots as u32;
        let summary=queue_summary(app);
         let (_,deleting,archive_notice)=app.queue.as_ref().map_or((0,false,None),Queue::archive_delete_status);
        let active = clearing || deleting || app
            .snapshot
            .iter()
            .any(|j| j.source_size_pending || j.source_meta_pending || (!j.phase.finished() && j.phase != Phase::Waiting));
        let lang = app.language;
        let mut notice = String::new();
        let mut append=|s:&str|{if !notice.is_empty(){notice.push_str("   |   ");}notice.push_str(s);};
        if clearing {
            append(text::literal(lang, Msg::Clearing));
        }
        if !app.notice.is_empty() {
            append(&text::localize(lang, &app.notice));
        }
        if let Some(n)=archive_notice{append(&text::localize(lang,&n));}
        if let Some(error)=app.queue.as_ref().and_then(Queue::log_error) {
            append(&text::localize(lang,&error));
        }
        if let Some(job)=app.snapshot.iter().find(|j|j.phase==Phase::Published&&j.transfer.is_some()){
            if let Some(s)=transfer_text(job,lang){append(&s);}
        }
        app.frame_notice=notice;
        let mut status=localized!(lang,QueueSummary,summary.finished,summary.total,summary.slots,summary.saved,summary.warnings,summary.skipped,summary.failed,summary.cancelled);
        if !app.frame_notice.is_empty(){status.push_str("   |   ");status.push_str(&app.frame_notice);}
        unsafe {
            *count = summary.total;
            write_text(out, capacity, &status);
        }
        i32::from(active)
    })
}

// Each started task has equal weight; terminal tasks have completed their
// share of queue work, not necessarily encoded successfully. Unstarted
// files and background metadata probes never activate the taskbar.
fn taskbar_progress(rows:impl IntoIterator<Item=(Phase,bool,Option<u8>)>)->i32 {
    let (mut sum,mut count,mut active)=(0u32,0u32,false);
    for (phase,started,percent) in rows{
        if !started||phase==Phase::Waiting{continue;}
        count+=1;
        if phase.finished(){sum+=100;}
        else{active=true;sum+=u32::from(percent.unwrap_or(0).min(100));}
    }
    if !active||count==0{-1}else{(sum*100/count).min(9999) as i32}
}
#[no_mangle]
pub extern "C" fn orca_taskbar_progress()->i32{
    // Native timer must not depend on the CUI render snapshot or visibility.
    // Copy the same Arc<Job> views under the existing short queue lock.
    boundary(|app|{
        let jobs=app.queue.as_ref().map_or_else(Vec::new,Queue::snapshot);
        taskbar_progress(jobs.iter().map(|j|(j.phase,j.settings.is_some()&&!j.restored,j.progress_percent)))
    })
}

fn eta_text(seconds:u64)->String{
    format!("{:02}:{:02}:{:02}",seconds/3600,(seconds/60)%60,seconds%60)
}
fn readable_size(bytes: u64) -> String {
    const KIB: u64 = 1024;
    const MIB: u64 = KIB * 1024;
    const GIB: u64 = MIB * 1024;
    const TIB: u64 = GIB * 1024;
    for (unit, label) in [(TIB, "TiB"), (GIB, "GiB"), (MIB, "MiB"), (KIB, "KiB")] {
        if bytes >= unit {
            return format!("{:.2} {label}", bytes as f64 / unit as f64);
        }
    }
    format!("{bytes} B")
}

fn source_size(job: &Job, lang: Language) -> String {
    if job.source_size_pending {
        text::literal(lang,Msg::Reading).into()
    } else {
        job.source_bytes.map_or_else(|| text::literal(lang,Msg::Unknown).into(), readable_size)
    }
}

fn diagnostic_preview(error: &str, lang: Language) -> String {
    // Keep the beginning and end of the captured diagnostic, rather than
    // discarding the actual error after a long FFmpeg prefix.
    if error.len() <= 16 * 1024 {
        return error.to_owned();
    }
    let first = error.floor_char_boundary(4096);
    let last = error.ceil_char_boundary(error.len() - 12 * 1024);
    let omission=error.lines().find(|l|l.starts_with("[stderr truncated: ")).unwrap_or("");
    format!("{}\n{}\n{}\n{}", &error[..first], text::literal(lang,Msg::DiagnosticShort),omission, &error[last..])
}

fn phase_text(phase: Phase, lang: Language) -> &'static str { text::literal(lang, match phase {
    Phase::Waiting => Msg::Queued, Phase::Ready => Msg::WaitingWorker, Phase::Inspecting => Msg::Inspecting,
    Phase::Preflight => Msg::Checking, Phase::Encoding => Msg::Encoding, Phase::Validating => Msg::Validating,
    Phase::Retrying => Msg::Retrying, Phase::Cancelling => Msg::Cancelling, Phase::Published => Msg::Saved,
    Phase::Skipped => Msg::Skipped, Phase::Failed => Msg::Failed, Phase::Cancelled => Msg::Cancelled,
}) }
fn target_text(job: &Job, lang: Language) -> Option<String> {
    let settings = job.settings?;
    Some(match settings.target() {
        Target::Bytes(bytes) => format!("{} MiB", bytes / 1_048_576),
        Target::Archive=>text::literal(lang,Msg::ArchiveAuto).into(),
        Target::Percent(percent) => {
            let bytes = job.target_bytes.or_else(|| job.source_bytes.map(|n| settings.limit_bytes(n)));
            format!("{percent}% ({})", bytes.map_or_else(|| text::literal(lang,Msg::SizeUnknown).into(),readable_size))
        }
    })
}

#[repr(C)]
pub struct Row {
    id: u32,
    // Bit 0: can cancel; bit 1: terminal; bit 2: cancelled; bit 3: source deleted; bit 4: failed.
    flags: u32,
    percent: i32,
    video_acceleration: u32,
    name: [c_char; 1024],
    status: [c_char; 512],
    video: [c_char; 512],
}

// Resolve the actual path from the stable task ID, not the displayed
// (possibly truncated) name or an inferred destination.
fn task_open_path(job: &Job, kind: u32) -> Option<&Path> {
    let output = if job.phase == Phase::Published { job.output.as_deref() } else { None };
    // A replaced/deleted source is never exposed as the original, even
    // if a new file appears at its old path. Equal paths are one file.
    let source = if job.source_deleted || output == Some(job.source.as_path()) {
        None
    } else {
        Some(job.source.as_path())
    };
    match kind {
        1 => source,
        2 => source.and_then(Path::parent),
        3 => output,
        4 => output.and_then(Path::parent),
        _ => None,
    }
}

#[no_mangle]
pub unsafe extern "C" fn orca_open_path(id: u32, kind: u32, out: *mut u16, capacity: usize) -> i32 {
    if out.is_null() || !out.is_aligned() || capacity == 0 || capacity > 32768 { return -1; }
    boundary(|app| {
        let Some(job) = app.snapshot.iter().find(|job| job.id == id) else { return 0; };
        let Some(path) = task_open_path(job, kind).filter(|p| p.is_absolute()) else { return 0; };
        let Some(value) = path.to_str() else { return 0; };
        let wide: Vec<u16> = value.encode_utf16().collect();
        if wide.contains(&0) || wide.len() >= capacity { return 0; }
        // SAFETY: C provides a writable, aligned caller-owned UTF-16 buffer.
        unsafe {
            ptr::copy_nonoverlapping(wide.as_ptr(), out, wide.len());
            out.add(wide.len()).write(0);
        }
        1
    })
}

#[no_mangle]
pub unsafe extern "C" fn orca_row(index: u32, out: *mut Row, capacity: usize) -> i32 {
    if out.is_null() || capacity != std::mem::size_of::<Row>() || !out.is_aligned() {
        return -1;
    }
    boundary(|app| {
        let Some(job) = app.snapshot.get(index as usize) else {
            return 0;
        };
        let mut row = Row {
            id: job.id,
            flags: u32::from(!job.phase.finished() && job.phase != Phase::Cancelling) | (u32::from(job.phase.finished()) << 1) | (u32::from(job.phase == Phase::Cancelled) << 2) | (u32::from(job.source_deleted)<<3) | (u32::from(job.phase==Phase::Failed)<<4) | (u32::from(job.phase==Phase::Published&&job.recovered_errors)<<5) | (u32::from(job.warning_replace_ready())<<6)
                | (u32::from(job.transfer.is_some_and(|p|matches!(p.stage,orca_core::pipeline::TransferStage::Copying|orca_core::pipeline::TransferStage::Replacing)&&p.total>0))<<7)
                | (u32::from(job.transfer.is_some_and(|p|p.stage==orca_core::pipeline::TransferStage::Verifying))<<8),
            percent: job.transfer.map_or(job.progress_percent,|p|p.percent()).map_or(-1,i32::from),
            video_acceleration: job.video_acceleration as u32,
            name: [0; 1024],
            status: [0; 512],
            video: [0; 512],
        };
        let name = job
            .source
            .file_name()
            .unwrap_or(job.source.as_os_str())
            .to_string_lossy();
        let lang = app.language;
        let phase = if job.phase==Phase::Validating&&job.returning{text::literal(lang,Msg::ReturningOutput)}else if job.phase==Phase::Validating&&job.repairing{text::literal(lang,Msg::RepairingOutput)}else{phase_text(job.phase,lang)};
        let phase = if let Some(reason) = job.failure.as_deref().or(job.skip_reason) {
            let mut result=format!("{phase}: {}",text::localize(lang,reason));
            if job.phase==Phase::Skipped&&reason==text::en(Msg::ArchiveExtraStreams){
                if let Some(track)=&job.archive_skip_detail{result.push_str(" | ");result.push_str(track);}
            }
            result
        } else if job.phase==Phase::Published&&job.recovered_errors{text::literal(lang,Msg::RecoverySaved).into()}else { phase.to_owned() };
        let phase=transfer_text(job,lang).unwrap_or(phase);
        let mut status = format!("{phase}  |  {}",localized!(lang,SourceStatus,source_size(job,lang)));
        if let Some(settings) = job.settings {
            let target = target_text(job,lang).unwrap_or_default();
            status.push_str(&format!("  |  {}",localized!(lang,TargetStatus,target)));
            if job.phase != Phase::Skipped {
                status.push_str(&format!("  |  {}  |  {}",settings.codec().label(),localized!(lang,MaxStatus,settings.max_long_edge())));
            } else {
                status.push_str(&format!("  |  {}",text::literal(lang,Msg::OriginalRetained)));
            }
        } else if job.phase == Phase::Waiting {
            status.push_str(&format!("  |  {}",text::literal(lang,Msg::SettingsStart)));
        }
        if job.source_deleted{status.push_str(&format!("  |  {}",text::literal(lang,if job.manual_confirmed()||job.settings.is_some_and(|s|s.same_name()){Msg::ArchiveSameNameDone}else{Msg::ArchiveDeleted})));}
        if job.transfer.is_some(){}else if let Some(error)=&job.archive_delete_error{status.push_str(&format!("  |  {}",text::localize(lang,error)));}
        else if job.warning_replace_ready(){status.push_str(&format!("  |  {}",text::literal(lang,Msg::ReviewWaiting)));}
        else if !job.recovered_errors&&!job.source_deleted&&job.phase==Phase::Published&&job.settings.is_some_and(|s|s.target()==Target::Archive)&&!job.archive_delete_ready(){status.push_str(&format!("  |  {}",text::literal(lang,Msg::ArchiveNoReceipt)));}
        if job.retries > 0 { status.push_str(&format!("  |  {}",localized!(lang,RetryStatus,job.retries))); }
        if let Some(encoder) = job.encoder { status.push_str(&format!("  |  {encoder}")); }
        if job.phase==Phase::Encoding {if let Some(speed)=job.speed {status.push_str(&format!("  |  {}",localized!(lang,SpeedStatus,format!("{speed:.2}"))));}if let Some(eta)=job.eta_seconds{status.push_str(&format!("  |  {}",localized!(lang,EtaStatus,eta_text(eta))));}}
        if let (Some(bytes),Some(elapsed)) = (job.bytes,job.elapsed) {
            status.push_str(&format!("  |  {}",localized!(lang,OutputStatus,readable_size(bytes),format!("{:.1}",elapsed.as_secs_f64()))));
            if let Some(limit)=job.target_bytes.filter(|&n|n>0 && bytes>n) {
                status.push_str(&format!("  |  {}",localized!(lang,OversizeSaved,format!("{:.2}",(bytes-limit) as f64*100.0/limit as f64))));
            }
        }
        unsafe {
            write_text(row.name.as_mut_ptr(), row.name.len(), &name);
            write_text(row.status.as_mut_ptr(), row.status.len(), &status);
            let video = if let Some(s) = &job.source_video { text::localize(lang,s) }
                else if job.source_meta_pending { text::literal(lang,Msg::MetadataReading).into() }
                else { String::new() };
            write_text(row.video.as_mut_ptr(), row.video.len(), &video);
            out.write(row);
        }
        1
    })
}

fn transfer_text(job:&Job,lang:Language)->Option<String>{
    job.transfer.map(|p|{
        let mut s=text::transfer_status(lang,p);
        if let Some(start)=job.transfer_started{
            s.push_str(" | ");
            s.push_str(&localized!(lang,TransferElapsed,format!("{:.1}",start.elapsed().as_secs_f64())));
        }
        s
    })
}
fn detail_section(job: &Job, lang: Language, section: u32) -> String {
    let mut lines = Vec::new();
    match section {
        0 => {
            lines.push(localized!(lang,SourceSize,source_size(job,lang)));
            lines.push(job.source_info.as_deref().map_or_else(|| {
                if job.source_meta_pending {text::literal(lang,Msg::MetadataReading).into()}
                else if let Some(error)=&job.source_meta_error {text::localize(lang,error)}
                else {text::literal(lang,Msg::NoSourceMeta).into()}
            },|s|text::lines(lang,s)));
            lines.push(localized!(lang,SourcePath,job.source.display()));
        }
        1 => {
            if let Some(target) = target_text(job,lang) { lines.push(localized!(lang,TargetStatus,target)); }
            if let Some(settings) = job.settings { lines.push(format!("{} | {}",settings.codec().label(),localized!(lang,MaxStatus,settings.max_long_edge()))); }
            if let Some(info) = &job.target_info { lines.push(localized!(lang,Planned,text::localize(lang,info))); }
            if let Some(path) = &job.destination { lines.push(localized!(lang,Destination,path.display())); }
        }
        2 => {
            if let (Some(bytes),Some(elapsed)) = (job.bytes,job.elapsed) {
                lines.push(localized!(lang,OutputStatus,readable_size(bytes),format!("{:.1}",elapsed.as_secs_f64())));
                if let Some(limit)=job.target_bytes.filter(|&n|n>0 && bytes>n) {
                    lines.push(localized!(lang,OversizeSaved,format!("{:.2}",(bytes-limit) as f64*100.0/limit as f64)));
                }
            }
            if job.output.is_some() { lines.push(job.output_info.as_deref().map_or_else(||text::literal(lang,Msg::NoOutputMeta).into(),|s|text::lines(lang,s))); }
            if let Some(path) = &job.output { lines.push(localized!(lang,SavedOutput,path.display())); }
        }
        3 => {
            lines.push(phase_text(job.phase,lang).into());
            if let Some(reason) = job.skip_reason { lines.push(localized!(lang,SkipDetail,text::localize(lang,reason))); }
            if let Some(encoder) = job.encoder { lines.push(encoder.into()); }
            if let Some(s)=transfer_text(job,lang) {lines.push(s);}
            else if let Some(p) = job.progress_percent { lines.push(format!("{p}%")); }
            if job.phase==Phase::Encoding {if let Some(speed)=job.speed {lines.push(localized!(lang,SpeedStatus,format!("{speed:.2}")));}if let Some(eta)=job.eta_seconds{lines.push(localized!(lang,EtaStatus,eta_text(eta)));}}
            if job.retries > 0 { lines.push(localized!(lang,RetryStatus,job.retries)); }
            lines.extend(job.detail.iter().filter(|s|!job.recovered_errors||s.as_str()!=text::en(Msg::ArchiveNoReceipt)).map(|s|text::localize(lang,s)));
            if job.warning_replace_ready(){lines.push(text::literal(lang,Msg::ReviewWaiting).into());}
        }
        4 => {
            if let Some(reason) = &job.failure { lines.push(localized!(lang,Failure,text::localize(lang,reason))); }
            for path in &job.retained_outputs{lines.push(format!("{}: {}",if lang==Language::Zh{"保留的待检查成品"}else{"Retained output for review"},path.display()));}
            if let Some(error)=&job.recovery_diagnostic{
                lines.push(text::literal(lang,Msg::RecoveryDiagnostic).into());
                lines.push(diagnostic_preview(error,lang));
            }
            if let Some(error) = &job.encoder_error {
                lines.push(text::literal(lang,Msg::ErrorHeader).into());
                // The raw captured FFmpeg diagnostic is not translated.
                lines.push(diagnostic_preview(error,lang));
            }
        }
        _ => {}
    }
    if lines.is_empty() { lines.push(text::literal(lang,Msg::NotAvailable).into()); }
    lines.join("\n")
}

#[no_mangle]
pub unsafe extern "C" fn orca_detail(id: u32, section: u32, out: *mut c_char, capacity: usize) -> i32 {
    boundary(|app| {
        let Some(job) = app.snapshot.iter().find(|job| job.id == id) else { return 0; };
        let lang = app.language;
        let text = if section < 5 { detail_section(job,lang,section) } else if section == 5 {
            (0..5).map(|i|format!("{}\n{}",text::label(lang,24+i).to_string_lossy(),detail_section(job,lang,i))).collect::<Vec<_>>().join("\n\n")
        } else { return -1; };
        i32::from(unsafe { write_text(out,capacity,&text) })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn context_paths_use_stable_id_and_actual_published_output() {
        let source=std::env::temp_dir().join("小K 的鹅腿坟场 & (黑洞) ^ % ! 🎬.avi");
        let target=std::env::temp_dir().join("actual_WARN.mkv");
        let name=source.to_str().unwrap();
        let mut status=[0;768];let mut count=0;
        unsafe {
            assert_eq!(orca_add_path(name.as_ptr().cast(),name.len()),1);
            assert!(orca_frame(status.as_mut_ptr(),status.len(),&mut count)>=0);
        }
        let id=APP.with_borrow(|app|app.snapshot[0].id);
        let mut wide=[0u16;32768];
        let mut read=|kind,expected:&Path| {
            assert_eq!(unsafe{orca_open_path(id,kind,wide.as_mut_ptr(),wide.len())},1);
            let end=wide.iter().position(|&v|v==0).unwrap();
            assert_eq!(String::from_utf16(&wide[..end]).unwrap(),expected.to_str().unwrap());
        };
        read(1,&source);
        read(2,source.parent().unwrap());
        APP.with_borrow_mut(|app|{
            let job=Arc::make_mut(&mut app.snapshot[0]);
            job.phase=Phase::Published;
            job.recovered_errors=true;
            job.output=Some(target.clone());
        });
        read(1,&source);
        read(2,source.parent().unwrap());
        read(3,&target);
        read(4,target.parent().unwrap());
        APP.with_borrow_mut(|app|{
            Arc::make_mut(&mut app.snapshot[0]).recovered_errors=false;
        });
        read(1,&source);
        read(3,&target);
        APP.with_borrow_mut(|app|{
            Arc::make_mut(&mut app.snapshot[0]).source_deleted=true;
        });
        read(3,&target);
        read(4,target.parent().unwrap());
        APP.with_borrow_mut(|app|{
            let job=Arc::make_mut(&mut app.snapshot[0]);
            job.source_deleted=false;
            job.output=Some(source.clone());
        });
        read(3,&source);
        assert_eq!(unsafe{orca_open_path(id,1,wide.as_mut_ptr(),wide.len())},0);
        assert_eq!(unsafe{orca_open_path(id,2,wide.as_mut_ptr(),wide.len())},0);
        assert_eq!(unsafe{orca_open_path(id,3,wide.as_mut_ptr(),1)},0);
        assert_eq!(unsafe{orca_open_path(0,1,wide.as_mut_ptr(),wide.len())},0);
        shutdown();
    }

    #[test]
    fn eta_format_preserves_long_hours(){
        assert_eq!(eta_text(1),"00:00:01");
        assert_eq!(eta_text(3661),"01:01:01");
        assert_eq!(eta_text(360001),"100:00:01");
    }
    #[test]
    fn archive_space_counts_only_confirmed_deletions_and_pending_warnings(){
        let source=std::env::temp_dir().join("archive-space-summary.mp4");
        let path=source.to_str().unwrap();
        let mut status=[0;768];let mut count=0;
        unsafe{
            assert_eq!(orca_add_path(path.as_ptr().cast(),path.len()),1);
            assert!(orca_frame(status.as_mut_ptr(),status.len(),&mut count)>=0);
        }
        APP.with_borrow_mut(|app|{
            let archive=Settings::archive(1920).unwrap().with_archive_options(ArchiveDirectory::Source,true);
            let mut job=(*app.snapshot[0]).clone();
            job.phase=Phase::Published;
            job.settings=Some(archive);
            job.source_bytes=Some(10u64<<30);
            job.bytes=Some(4u64<<30);
            job.output=Some(source.with_extension("mkv"));
            assert_eq!(same_name_space(&job,true),(0,0));
            job.recovered_errors=true;
            job.restored=true;
            assert_eq!(same_name_space(&job,true),(0,6u64<<30));
            let warning=job.clone();
            job.recovered_errors=false;
            job.source_deleted=true;
            assert_eq!(same_name_space(&job,true),(6u64<<30,0));
            let saved=job.clone();
            job.archive_delete_error=Some("Recovery backup retained".into());
            assert_eq!(same_name_space(&job,true),(0,0));
            job.archive_delete_error=None;
            job.recovered_errors=true;
            assert_eq!(same_name_space(&job,true),(0,0));
            job.recovered_errors=false;
            job.settings=Some(Settings::archive(1920).unwrap());
            assert_eq!(same_name_space(&job,true),(0,0));
            job.settings=Some(Settings::new(100,Codec::Hevc,1920).unwrap());
            assert_eq!(same_name_space(&job,true),(0,0));
            job.settings=Some(archive);
            job.phase=Phase::Failed;
            assert_eq!(same_name_space(&job,true),(0,0));
            job.phase=Phase::Skipped;
            assert_eq!(same_name_space(&job,true),(0,0));
            job.phase=Phase::Cancelled;
            assert_eq!(same_name_space(&job,true),(0,0));
            job.phase=Phase::Published;
            job.bytes=Some(0);
            assert_eq!(same_name_space(&job,true),(0,0));
            job.bytes=Some(11u64<<30);
            assert_eq!(same_name_space(&job,true),(0,0));
            job.bytes=None;
            assert_eq!(same_name_space(&job,true),(0,0));
            app.archive.same_name=true;
            app.snapshot=vec![Arc::new(saved.clone()),Arc::new(warning.clone())];
            let q=queue_summary(app);
            assert_eq!((q.released_bytes,q.pending_bytes,q.archive_same_name),(6u64<<30,6u64<<30,1));
            // Same warning row transitions to confirmed: no double count.
            app.snapshot[1]=Arc::new(saved.clone());
            let q=queue_summary(app);
            assert_eq!((q.released_bytes,q.pending_bytes),(12u64<<30,0));
            let mut ordinary=saved.clone();
            ordinary.settings=Some(Settings::new(100,Codec::Hevc,1920).unwrap().with_normal_same_name(true));
            app.normal_same_name=true;
            app.snapshot.push(Arc::new(ordinary));
            let q=queue_summary(app);
            assert_eq!((q.released_bytes,q.normal_released_bytes,q.normal_pending_bytes,q.normal_same_name),(12u64<<30,6u64<<30,0,1));
            app.archive.same_name=false;
            let q=queue_summary(app);
            assert_eq!((q.released_bytes,q.pending_bytes,q.archive_same_name),(0,0,0));
            app.archive.same_name=true;
            app.snapshot.clear();
            let q=queue_summary(app);
            assert_eq!((q.released_bytes,q.pending_bytes),(0,0));
        });
        shutdown();
    }

    #[test]
    fn summary_categories_are_exclusive_and_filter_does_not_mutate_snapshot(){
        use Phase::*;
        let cases=[(Waiting,false),(Encoding,false),(Published,false),(Published,true),(Skipped,false),(Failed,false),(Cancelled,false)];
        assert_eq!(result_counts(cases),[2,1,1,1,1,1]);
        assert_eq!(result_category(Failed,true),4);
        assert_eq!(result_category(Encoding,true),0);
        let mut count=0;let mut status=[0;768];
        for i in 0..cases.len(){
            let path=std::env::temp_dir().join(format!("summary-filter-{i}.mp4"));
            let name=path.to_str().unwrap();
            unsafe{assert_eq!(orca_add_path(name.as_ptr().cast(),name.len()),1);}
        }
        unsafe{assert!(orca_frame(status.as_mut_ptr(),status.len(),&mut count)>=0);}
        assert_eq!(count,cases.len() as u32);
        APP.with_borrow_mut(|app|{
            for (j,(phase,warn)) in app.snapshot.iter_mut().zip(cases){
                let j=Arc::make_mut(j);j.phase=phase;j.recovered_errors=warn;
            }
        });
        let mut summary=std::mem::MaybeUninit::<QueueSummary>::uninit();
        unsafe{
            assert_eq!(orca_summary(summary.as_mut_ptr(),std::mem::size_of::<QueueSummary>(),status.as_mut_ptr(),status.len()),1);
            let q=summary.assume_init();
            assert_eq!([q.total,q.finished,q.saved,q.warnings,q.skipped,q.failed,q.cancelled],[7,5,1,1,1,1,1]);
        }
        for f in 0..=5{
            for (i,(phase,warn)) in cases.iter().copied().enumerate(){
                assert_eq!(orca_row_matches(i as u32,f),i32::from(f==0||result_category(phase,warn)==f));
            }
        }
        assert_eq!(orca_row_matches(0,6),-1);
        assert_eq!(orca_row_matches(99,0),-1);
        APP.with_borrow(|app|assert_eq!(app.snapshot.len(),7));
        shutdown();
    }
    #[test]
    fn taskbar_aggregates_started_jobs_and_clears_on_completion(){
        use Phase::*;
        assert_eq!(taskbar_progress([]),-1);
        assert_eq!(taskbar_progress([(Waiting,false,None),(Cancelled,false,None)]),-1);
        assert_eq!(taskbar_progress([(Ready,true,None),(Waiting,false,None)]),0);
        // First item skips immediately; the next must still drive the bar.
        assert_eq!(taskbar_progress([(Skipped,true,None),(Ready,true,None)]),5000);
        assert_eq!(taskbar_progress([(Skipped,true,None),(Encoding,true,Some(40))]),7000);
        assert_eq!(taskbar_progress([(Encoding,true,Some(40)),(Skipped,true,None)]),7000);
        assert_eq!(taskbar_progress([(Skipped,true,None),(Validating,true,None)]),5000);
        assert_eq!(taskbar_progress([(Skipped,true,None),(Published,true,None)]),-1);
        assert_eq!(taskbar_progress([(Skipped,true,None),(Skipped,true,None)]),-1);
        assert_eq!(taskbar_progress([(Encoding,true,Some(50)),(Encoding,true,Some(20)),(Ready,true,None),(Published,true,Some(100))]),4250);
        assert_eq!(taskbar_progress([(Published,true,None),(Failed,true,None),(Skipped,true,None),(Cancelled,true,None)]),-1);
        assert_eq!(taskbar_progress([(Retrying,true,None),(Validating,true,Some(100))]),5000);
        assert_eq!(taskbar_progress([(Validating,true,Some(100))]),9999);
        assert_eq!(taskbar_progress([(Encoding,true,Some(40)),(Cancelled,false,None),(Waiting,false,None)]),4000);
    }

    #[test]
    fn clipboard_import_preserves_complete_paths_and_reports_invalid_lines() {
        let root = std::env::temp_dir();
        let a = root.join("小K 的鹅腿坟场 & (黑洞) ^ % !.avi");
        let b = root.join("-clip 🎬.mp4");
        let c = root.join("extensionless");
        let input = format!("\"{}\"\r\n{}\n\n\"{}\"\r\nrelative.mp4\n\"broken", a.display(), b.display(), c.display());
        assert_eq!(clipboard_path(&format!("\"{}\"", a.display())), Some(a.as_path()));
        assert!(clipboard_path("relative.mp4").is_none());
        assert!(clipboard_path("\"broken").is_none());
        assert_eq!(text::localize(Language::Zh, &message!(ClipboardImportError, 1, 2, 3, text::en(Msg::QueueFull))),
            "剪贴板：导入 1 个，无效 2 个，未入队 3 个 | 队列已满，请清除已结束任务后再添加。");
        let mut status = [0; 768];
        let mut count = 0;
        unsafe {
            assert_eq!(orca_import_clipboard(input.as_ptr().cast(), input.len()), 1);
            assert!(orca_frame(status.as_mut_ptr(), status.len(), &mut count) >= 0);
            assert_eq!(count, 3);
            assert!(std::ffi::CStr::from_ptr(status.as_ptr()).to_str().unwrap()
                .contains("Clipboard: 3 added, 2 invalid, 0 rejected"));
            assert_eq!(orca_import_clipboard(ptr::null(), 0), 0);
            assert_eq!(orca_import_clipboard(b"".as_ptr().cast(), 0), 1);
            assert!(orca_frame(status.as_mut_ptr(), status.len(), &mut count) >= 0);
            assert_eq!(count, 3);
        }
        APP.with_borrow_mut(|app| {
            assert!(app.snapshot.iter().zip([a, b, c]).all(|(j,p)| j.source == p && j.phase == Phase::Waiting));
        });
        shutdown();
    }

    #[test]
    fn config_values_and_paths_are_validated() {
        let default=CompressionPolicy::default();
        assert_eq!(UiPolicy::from_policy(default).parse(),Some(default));
        let custom=CompressionPolicy{retry_limit_minutes:0,video_budget_percent:88,peak_percent:105,vbv_percent:150,allow_bpp_downscale:false,skip_recoverable_errors:false,web_optimize:true,..CompressionPolicy::default()};
        assert_eq!(UiPolicy::from_policy(custom).parse(),Some(custom));
        assert!(UiPolicy::from_policy(CompressionPolicy{peak_percent:99,..default}).parse().is_none());
        assert!(settings_valid("100","50",1,2,3));
        assert!(!settings_valid("100","50",1,2,4));
        assert!(!settings_valid("100","bad",0,1,0));
        assert!(parse_paths("","").is_ok());
        assert!(parse_paths("relative","").is_err());
        let abs=std::env::temp_dir();
        assert_eq!(parse_paths(abs.to_str().unwrap(),"").unwrap().output,Some(abs));
    }

    #[test]
    fn archive_options_only_override_archive_jobs(){
        let dir=std::env::temp_dir();
        let global=dir.join("global");
        let custom=dir.join("custom");
        let options=ArchiveOptions::parse(2,custom.to_str().unwrap(),1).unwrap();
        assert!(ArchiveOptions::parse(2,"",1).is_none());
        assert!(ArchiveOptions::parse(1,"",2).is_none());
        let paths=Paths{output:Some(global.clone()),..Paths::default()};
        let (a,p)=options.apply(Settings::archive(1920).unwrap(),paths.clone());
        assert!(a.archive_same_name());assert_eq!(p.output,Some(custom));
        let (a,p)=options.apply(Settings::new(100,Codec::Hevc,1920).unwrap(),paths);
        assert!(!a.archive_same_name());assert_eq!(p.output,Some(global.clone()));
        let global_paths=Paths{output:Some(global.clone()),..Paths::default()};
        let inherited=ArchiveOptions::parse(0,"",0).unwrap();
        let archive_source=ArchiveOptions::parse(1,"",0).unwrap();
        for mode in [OutputMode::Portable,OutputMode::Source,OutputMode::Custom]{
            let normal=mode.apply(global_paths.clone());
            let (_,fixed)=options.apply(Settings::new(100,Codec::Hevc,1920).unwrap(),normal.clone());
            let (_,percent)=options.apply(Settings::percentage(50,Codec::Hevc,1920).unwrap(),normal.clone());
            let (_,linked)=inherited.apply(Settings::archive(1920).unwrap(),normal.clone());
            assert_eq!(fixed,normal);assert_eq!(percent,normal);assert_eq!(linked,normal);
            assert_eq!(normal.output_source,mode==OutputMode::Source);
            assert_eq!(normal.output.as_ref(),(mode==OutputMode::Custom).then_some(&global));
            let (_,independent)=options.apply(Settings::archive(1920).unwrap(),normal.clone());
            assert_eq!(independent.output,options.custom);assert!(!independent.output_source);
            let (s,_)=archive_source.apply(Settings::archive(1920).unwrap(),normal);
            assert_eq!(s.target(),Target::Archive);
        }
        assert!(OutputMode::parse(2,false).is_none());
    }
    #[test]
    fn archive_mode_is_valid_and_ignores_manual_target() {
        assert!(settings_valid("100","50",2,2,3));
        assert!(!settings_valid("100","50",3,2,3));
        let path=std::env::temp_dir().join("archive-mode-ffi-missing-source.mp4");
        let input=path.to_str().unwrap();
        unsafe {
            assert_eq!(orca_add_path(input.as_ptr().cast(),input.len()),1);
            assert_eq!(orca_archive_delete_count(),0);
            assert_eq!(orca_action(5,0),0);
            assert_eq!(orca_start(ptr::null(),0,2,1,1280,2),1);
        }
        APP.with_borrow_mut(|app|{
            let jobs=app.queue.as_ref().unwrap().snapshot();
            let settings=jobs[0].settings.unwrap();
            assert_eq!(settings.target(),Target::Archive);
            assert_eq!(settings.codec(),Codec::Av1);
            assert_eq!(settings.max_long_edge(),1280);
            assert_eq!(settings.frame_limit(),orca_core::budget::FrameLimit::Fps30);
        });
        shutdown();
    }

    #[test]
    fn failed_row_has_explicit_color_flag(){
        let path=std::env::temp_dir().join("failed-color-test.mp4");
        let path_str=path.to_str().unwrap();
        let mut buf=[0;512];let mut count=0;
        unsafe{
            assert_eq!(orca_add_path(path_str.as_ptr().cast(),path_str.len()),1);
            assert!(orca_frame(buf.as_mut_ptr(),buf.len(),&mut count)>=0);
            let mut row=std::mem::MaybeUninit::<Row>::uninit();
            for phase in [Phase::Failed,Phase::Skipped,Phase::Cancelled,Phase::Published]{
                APP.with_borrow_mut(|app|{
                    let job=std::sync::Arc::make_mut(&mut app.snapshot[0]);
                    job.phase=phase;
                    job.failure=(phase==Phase::Failed).then(||"test failure".into());
                    job.recovered_errors=phase==Phase::Published;
                });
                assert_eq!(orca_row(0,row.as_mut_ptr(),std::mem::size_of::<Row>()),1);
                let flags=row.assume_init_read().flags;
                assert_eq!((flags&16)!=0,phase==Phase::Failed);
                assert_eq!((flags&32)!=0,phase==Phase::Published);
            }
        }
        shutdown();
    }
    #[test]
    fn detail_sections_show_media_duration_separately_from_encode_time(){
        let path=std::env::temp_dir().join("duration-test.mp4");
        let path_str=path.to_str().unwrap();
        let mut buf=[0;4096];let mut count=0;
        unsafe{
            assert_eq!(orca_add_path(path_str.as_ptr().cast(),path_str.len()),1);
            assert!(orca_frame(buf.as_mut_ptr(),buf.len(),&mut count)>=0);
        }
        let id=APP.with_borrow_mut(|app|{
            let job=std::sync::Arc::make_mut(&mut app.snapshot[0]);
            let raw=serde_json::json!({"format":{"duration":"14391.594667"},"streams":[]});
            let info=orca_core::media::parse(path.clone(),raw.to_string().as_bytes()).unwrap();
            job.source_info=Some(text::media_summary(&info));
            job.output_info=job.source_info.clone();
            job.output=Some(path.clone());
            job.bytes=Some(1024);
            job.elapsed=Some(std::time::Duration::from_secs(17));
            app.language=Language::Zh;
            job.id
        });
        unsafe{
            for section in [0,2]{
                assert_eq!(orca_detail(id,section,buf.as_mut_ptr(),buf.len()),1);
                let content=std::ffi::CStr::from_ptr(buf.as_ptr()).to_str().unwrap();
                assert!(content.lines().any(|s|s=="时长：03:59:51.594"));
                assert!(content.find("时长：").unwrap()<content.find("duration-test.mp4").unwrap());
            }
        }
        shutdown();
    }

    #[test]
    fn human_size_and_diagnostic_preserve_units_and_error_tail() {
        assert_eq!(readable_size(0), "0 B");
        assert_eq!(readable_size(1024), "1.00 KiB");
        assert_eq!(readable_size(1048576), "1.00 MiB");
        assert_eq!(readable_size(1 << 40), "1.00 TiB");
        let long = format!("start {}\nencoder failed", "中文🎬".repeat(4000));
        let preview = diagnostic_preview(&long,Language::En);
        assert!(preview.starts_with("start"));
        assert!(preview.ends_with("encoder failed"));
        assert!(preview.len() < 17000);
    }

    #[test]
    fn boundary_copies_paths_validates_sizes_and_keeps_frame_consistent() {
        let base = std::env::temp_dir();
        let name = "小K 的鹅腿坟场 & (黑洞) ^ % ! 🎬.avi";
        let path = base.join(name);
        let mut input = path.to_str().unwrap().as_bytes().to_vec();
        let size = b"30";
        let mut count = 0;
        let mut message = [0; 512];
        unsafe {
            assert_eq!(
                orca_add_path(input.as_ptr().cast(), input.len()),
                1
            );
            input.fill(0);
            assert_eq!(
                orca_add_path(input.as_ptr().cast(), input.len()),
                0
            );
            assert!(orca_frame(message.as_mut_ptr(), message.len(), &mut count) >= 0);
            assert_eq!(count, 1);
            assert_eq!(orca_start(size.as_ptr().cast(), 0, 0, 1, 1920, 0), 0);
            assert_eq!(orca_start(size.as_ptr().cast(), size.len(), 0, -1, 1920, 0), 0);
            assert_eq!(orca_start(b"101".as_ptr().cast(), 3, 1, 1, 1920, 0), 0);
            assert_eq!(orca_start(size.as_ptr().cast(), size.len(), 3, 1, 1920, 0), 0);
            assert_eq!(orca_start(size.as_ptr().cast(), size.len(), 0, 1, 1920, 4), 0);
            let mut row = std::mem::MaybeUninit::<Row>::uninit();
            assert_eq!(orca_row(0, row.as_mut_ptr(), 1), -1);
            assert_eq!(orca_row(0, row.as_mut_ptr(), std::mem::size_of::<Row>()), 1);
            let row = row.assume_init();
            assert_eq!(
                std::ffi::CStr::from_ptr(row.name.as_ptr())
                    .to_str()
                    .unwrap(),
                name
            );
            assert!(std::ffi::CStr::from_ptr(row.status.as_ptr()).to_str().unwrap()
                .contains("Settings applied on Start"));
            APP.with_borrow_mut(|app| app.language = Language::Zh);
            assert_eq!(orca_detail(row.id, 0, message.as_mut_ptr(), message.len()), 1);
            assert!(std::ffi::CStr::from_ptr(message.as_ptr()).to_str().unwrap().contains("源文件"));
            APP.with_borrow_mut(|app| app.language = Language::En);
            assert_eq!(orca_action(1, row.id), 1);
            assert_eq!(orca_detail(row.id, 3, message.as_mut_ptr(), message.len()), 1);
            assert!(!std::ffi::CStr::from_ptr(message.as_ptr())
                .to_str()
                .unwrap()
                .contains("Cancelled"));
            assert!(orca_frame(message.as_mut_ptr(), message.len(), &mut count) >= 0);
            assert_eq!(orca_detail(row.id, 3, message.as_mut_ptr(), message.len()), 1);
            assert!(std::ffi::CStr::from_ptr(message.as_ptr())
                .to_str()
                .unwrap()
                .contains("Cancelled"));
            let mut reset_row = std::mem::MaybeUninit::<Row>::uninit();
            assert_eq!(orca_row(0, reset_row.as_mut_ptr(), std::mem::size_of::<Row>()), 1);
            let reset_row = reset_row.assume_init();
            assert_eq!(reset_row.flags, 6);
            assert_eq!(orca_action(4, reset_row.id), 1);
            assert!(orca_frame(message.as_mut_ptr(), message.len(), &mut count) >= 0);
            assert_eq!(count, 1);
            let mut fresh_row = std::mem::MaybeUninit::<Row>::uninit();
            assert_eq!(orca_row(0, fresh_row.as_mut_ptr(), std::mem::size_of::<Row>()), 1);
            let fresh_row = fresh_row.assume_init();
            assert_eq!(fresh_row.flags, 1);
            assert_ne!(fresh_row.id, reset_row.id);
            assert_eq!(orca_detail(reset_row.id, 0, message.as_mut_ptr(), message.len()), 0);
            assert_eq!(orca_detail(fresh_row.id, 0, message.as_mut_ptr(), message.len()), 1);
            assert_eq!(orca_action(4, fresh_row.id), 0);
            assert_eq!(orca_action(3, 0), 1);
            assert!(orca_frame(message.as_mut_ptr(), message.len(), &mut count) >= 0);
            assert_eq!(count, 0);
            let mut small = [123; 3];
            assert!(write_text(small.as_mut_ptr(), small.len(), "🎬"));
            assert_eq!(small, [0, 123, 123]);
            assert_eq!(orca_frame(ptr::null_mut(), 0, &mut count), -1);
        }
        shutdown();
    }
}
