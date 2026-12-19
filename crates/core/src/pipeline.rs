//! S06 encoding, validation and no-clobber publication.
use crate::{
    budget::{self, Codec, Plan},
    decision::{self, CheckResult, Decision, Route, Selection},
    hardware::{Detector,NvencCaps},
    media::{self, Hdr, MediaInfo},
    process::{self, Request, Stop},
};
use std::{
    fs::{self, File, Metadata},
    io::{self, Read},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    time::{Duration, Instant},
};

mod timeline;
mod nvenc;
pub use nvenc::{NvencProfile,NvencProfiles};
#[cfg(windows)]
#[allow(unsafe_code)]
mod windows;

const MAX_REENCODES: usize = 2;
pub const DEFAULT_RETRY_LIMIT_MINUTES: u32 = 10;

/// Integer percentages avoid floating-point rate rounding and are persisted
/// exactly. The policy is copied into each task at Start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompressionPolicy {
    pub retry_limit_minutes: u32,
    pub video_budget_percent: u32,
    pub peak_percent: u32,
    pub vbv_percent: u32,
    pub allow_bpp_downscale: bool,
    pub skip_recoverable_errors: bool,
    pub web_optimize: bool,
    pub nvenc:NvencProfiles,
}
impl Default for CompressionPolicy {
    fn default()->Self {
        Self { retry_limit_minutes:DEFAULT_RETRY_LIMIT_MINUTES, video_budget_percent:95,
            peak_percent:120, vbv_percent:200, allow_bpp_downscale:true, skip_recoverable_errors:true, web_optimize:false, nvenc:NvencProfiles::default() }
    }
}
impl CompressionPolicy {
    pub fn valid(self)->bool {
        self.nvenc.valid() && (1..=100).contains(&self.video_budget_percent) &&
        (100..=400).contains(&self.peak_percent) &&
        (100..=1000).contains(&self.vbv_percent)
    }
    pub fn strict()->Self { Self {retry_limit_minutes:0,skip_recoverable_errors:false,..Self::default()} }
}
fn percent_rate(rate:u64,percent:u32)->u64 {
    (u128::from(rate)*u128::from(percent)/100).min(u128::from(u64::MAX)).max(1) as u64
}

#[derive(Debug)]
pub struct EncodeRequest<'a> {
    pub source: &'a Path,
    pub destination: &'a Path,
    pub ffmpeg: &'a Path,
    pub ffprobe: &'a Path,
    pub limit_bytes: u64,
    pub codec: Codec,
    pub max_long_edge: u32,
    pub frame_limit: budget::FrameLimit,
    pub policy: CompressionPolicy,
    /// Per subprocess deadline. Preflight additionally caps its own deadline.
    pub timeout: Duration,
}

#[derive(Debug)]
pub enum Error {
    Budget(budget::Error),
    Cancelled,
    DiskFull,
    DestinationExists,
    InvalidDestination,
    SourceChanged,
    UnsupportedDynamicHdr,
    UnsupportedMedia(&'static str),
    Io(io::Error),
    Process(String),
    NoRoute,
    HardwareRouteUnavailable,
    CapacityExceeded { limit: u64, measured: u64 },
    ArchiveSkipped(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferStage { Preparing, Copying, Verifying, Replacing }

#[derive(Clone, Copy, Debug)]
pub struct TransferProgress {
    pub stage: TransferStage,
    pub completed: u64,
    pub total: u64,
    pub bytes_per_second: Option<f64>,
}
impl TransferProgress {
    pub fn stage(stage:TransferStage)->Self{Self{stage,completed:0,total:0,bytes_per_second:None}}
    pub fn percent(self)->Option<u8>{
        (matches!(self.stage,TransferStage::Copying|TransferStage::Verifying|TransferStage::Replacing)&&self.total>0)
            .then(||((u128::from(self.completed.min(self.total))*100)/u128::from(self.total)) as u8)
    }
}

#[derive(Debug)]
pub enum Event<'a> {
    NvencOptions{caps:Option<NvencCaps>,enabled:bool},
    VideoPipeline { route: Route, cuda: bool, nvdec_supported: Option<bool>, filter: &'a str },
    Source(&'a MediaInfo),
    Plan(&'a budget::Plan<'a>),
    Decision(&'a Decision<'a>),
    Preflight {
        route: Route,
        video_bps: u64,
        result: CheckResult,
        detail: &'a str,
    },
    Encoding {
        route: Route,
        video_bps: u64,
    },
    Validating,
    Repairing,
    Returning,
    Transfer(TransferProgress),
    TransferFinished(Duration),
    RecoverableDiagnostic(&'a str),
    Diagnostic(&'a str),
    Destination(&'a Path),
    Retained(&'a Path),
    RouteFailed {
        route: Route,
        detail: &'a str,
    },
    OversizeAccepted { measured: u64, limit: u64, minutes: u32 },
    Oversize {
        measured: u64,
        next_video_bps: Option<u64>,
    },
}

#[derive(Debug)]
pub struct Published {
    pub path: PathBuf,
    pub bytes: u64,
    pub route: Route,
    pub selection: Selection,
    pub video_bps: u64,
    pub elapsed: Duration,
    pub(crate) archive_receipt: Option<crate::archive::Receipt>,
    pub(crate) archive_original_deleted:bool,
    pub(crate) archive_original_replaced:bool,
    pub(crate) archive_warning:Option<String>,
    pub(crate) recovered_errors:bool,
    pub(crate) review_receipt:Option<crate::archive::Receipt>,
}

fn warning_destination(path:&Path)->Result<PathBuf,Error>{
    let mut name=path.file_stem().ok_or(Error::InvalidDestination)?.to_os_string();
    name.push("_WARN.");
    name.push(path.extension().ok_or(Error::InvalidDestination)?);
    Ok(path.with_file_name(name))
}
fn check_cancel(cancel: &AtomicBool) -> Result<(), Error> {
    if cancel.load(Ordering::Acquire) {
        return Err(Error::Cancelled);
    }
    Ok(())
}

fn io_error(error: io::Error, cancel: &AtomicBool) -> Error {
    if cancel.load(Ordering::Acquire) {
        Error::Cancelled
    } else if matches!(
        error.kind(),
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded
    ) {
        Error::DiskFull
    } else {
        Error::Io(error)
    }
}

fn check_destination(path: &Path) -> Result<(), Error> {
    match fs::symlink_metadata(path) {
        Ok(_) => Err(Error::DestinationExists),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(Error::Io(e)),
    }
}

/// A private staging directory beside the destination keeps FFmpeg's -n and
/// the final publication on the same filesystem, including with competing jobs.
struct Stage(PathBuf, bool);

impl Stage {
    fn create(parent: &Path) -> io::Result<Self> {
        static SEQUENCE: AtomicU64 = AtomicU64::new(0);
        for _ in 0..256 {
            let id = SEQUENCE.fetch_add(1, Ordering::Relaxed);
            let path = parent.join(format!(".dotorca-{}-{id}", std::process::id()));
            let mut builder = fs::DirBuilder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            match builder.create(&path) {
                Ok(()) => return Ok(Self(path,false)),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "staging names exhausted",
        ))
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        if !self.1 {let _ = fs::remove_dir_all(&self.0);}
    }
}

fn publish(staged: &Path, destination: &Path, cancel: &AtomicBool) -> Result<(), Error> {
    // The muxer and probe are closed. Flush the validated file before making
    // its name visible. The platform operation publishes without replacing.
    File::options()
        .write(true)
        .open(staged)
        .and_then(|file| file.sync_all())
        .map_err(|e| io_error(e, cancel))?;
    check_cancel(cancel)?;
    #[cfg(windows)]
    let result = windows::publish(staged, destination);
    #[cfg(not(windows))]
    let result = fs::hard_link(staged, destination);
    result.map_err(|e| {
        if e.kind() == io::ErrorKind::AlreadyExists {
            Error::DestinationExists
        } else {
            io_error(e, cancel)
        }
    })
}

fn unchanged(path: &Path, original: &Metadata, cancel: &AtomicBool) -> Result<(), Error> {
    let now = fs::metadata(path).map_err(|e| io_error(e, cancel))?;
    if !now.is_file()
        || now.len() != original.len()
        || now.modified().ok() != original.modified().ok()
    {
        return Err(Error::SourceChanged);
    }
    Ok(())
}

fn retry_bitrate(plan: &Plan<'_>, current: u64, measured: u64) -> Option<u64> {
    let nonvideo = plan.audio_bytes.checked_add(plan.mux_reserve_bytes)?;
    let available = plan.limit_bytes.checked_sub(nonvideo)?;
    let observed_video = measured.checked_sub(nonvideo)?;
    // Keep all stream constraints. Reserve another 5% for rate-control error.
    let reduced =
        u128::from(current) * (u128::from(available) * 95 / 100) / u128::from(observed_video);
    u64::try_from(reduced)
        .ok()
        .filter(|&r| r >= 1_000 && r < current)
}

const NVDEC_EXTRA_HW_FRAMES:&str="8";
const NVDEC_THREADS:&str="1";
pub(crate) fn nvenc_quality(caps:Option<NvencCaps>,profile:NvencProfile)->Vec<&'static str>{
    profile.args(caps)
}

fn rate_limit(rate:u64,route:Route,codec:Codec,policy:CompressionPolicy)->u64{
    if route==Route::Nvenc {policy.nvenc.for_codec(codec).limit(rate)}else{rate}
}

// Reserve part of the video budget for rate-control variation, particularly
// on short clips. The mux/audio reserves and final hard cap are unchanged.
fn initial_bitrate(plan: &Plan<'_>, route: Route, policy:CompressionPolicy) -> u64 {
    let rate=if plan.archive || route == Route::Software {plan.video_bps}
        else {percent_rate(plan.video_bps,policy.video_budget_percent)};
    rate_limit(rate,route,plan.codec,policy)
}

// select alone leaves the original nominal rate on its filter link; NVENC
// then budgets each frame at the old cadence, undershooting the file target.
// For ordinary CFR decimation use fps, which advertises the new cadence.
// For non-CFR inputs quantize timestamps to the requested clock, retain at
// most one original frame per tick, and clear the stale nominal rate. NVENC
// uses the reciprocal encoder time base when no nominal rate is advertised.
fn variable_frame_limit(plan:&Plan<'_>)->bool{
    plan.drop_rate.is_some() && !matches!((plan.source.avg_rate,plan.source.nominal_rate),
        (Some(a),Some(b)) if u128::from(a.numerator)*u128::from(b.denominator)==u128::from(b.numerator)*u128::from(a.denominator))
}
fn frame_select(plan:&Plan<'_>)->String{
    plan.drop_rate.map_or_else(String::new,|r|{
        if variable_frame_limit(plan){
            format!("settb=expr={}/{},select='isnan(prev_selected_pts)+gt(pts,prev_selected_pts)',setpts=PTS:strip_fps=1,",r.denominator,r.numerator)
        }else{
            format!("fps={}/{},",r.numerator,r.denominator)
        }
    })
}
fn video_filter(plan: &Plan<'_>, interlaced: bool, pix: &str) -> String {
    let range = match plan.source.color_range.as_deref() {
        Some("pc") => ":in_range=pc:out_range=pc",
        Some("tv") => ":in_range=tv:out_range=tv",
        _ => "",
    };
    // Hardware decoding commonly returns NV12/P010. CPU BWDIF accepts
    // planar YUV, not semiplanar frames. With strict +pix_fmt FFmpeg will
    // not insert an auto_scale, so negotiate explicitly before BWDIF.
    // Convert the two fields independently and keep the source bit depth.
    let deinterlace = if interlaced {
        let planar = if plan.source.bit_depth == Some(10) { "yuv420p10le" } else { "yuv420p" };
        format!("scale=iw:ih:interl=1{range},format={planar},bwdif=mode=send_field:parity=auto:deint=all,")
    } else {
        String::new()
    };
    format!("{deinterlace}{}scale={}:{}:flags=lanczos{range},format={pix}",frame_select(plan),plan.width,plan.height)
}

/// NVDEC outputs CUDA frames; CUDA BWDIF accepts NV12 and P010 directly.
/// Keep the native source depth during deinterlacing, then scale and convert
/// to the requested encoder depth on-device. No upload/download or CPU
/// conversion is permitted on this route. A separate CUDA frame pool avoids
/// tying up decoder surfaces during NVENC lookahead.
fn cuda_video_filter(plan: &Plan<'_>, interlaced: bool) -> String {
    let pix = if plan.output_depth() == Some(10) { "p010le" } else { "nv12" };
    let deinterlace = if interlaced {
        "bwdif_cuda=mode=send_field:parity=auto:deint=all,"
    } else { "" };
    format!("{deinterlace}{}scale_cuda={}:{}:interp_algo=lanczos:format={pix}:passthrough=0",
        frame_select(plan),plan.width, plan.height)
}

// Use the same time base as the encoder so one correction tick cannot
// disappear during the next rescale. The guard edits timestamp metadata
// only: normal increasing PTS, VFR gaps and GPU frame storage are preserved.
// Missing timestamps remain missing; strict FFmpeg errors are not suppressed.
fn encoder_time_base(plan:&Plan<'_>,clock:timeline::Clock)->(u64,u64){
    if variable_frame_limit(plan){
        let r=plan.drop_rate.expect("active frame limit");
        (r.denominator,r.numerator)
    }else{(1,clock.den)}
}
fn monotonic_pts_filter(num:u64,den:u64)->String{
    format!("settb=expr={num}/{den},setpts='if(isnan(PTS),PTS,if(isnan(PREV_OUTPTS),PTS,max(PTS,PREV_OUTPTS+1)))'")
}
fn nvenc_video_filter(plan:&Plan<'_>,clock:timeline::Clock,interlaced:bool,nvdec_supported:Option<bool>)->String {
    let (num,den)=encoder_time_base(plan,clock);
    let filters=format!("{},{}",cuda_video_filter(plan,interlaced),monotonic_pts_filter(num,den));
    if nvdec_supported==Some(false) {format!("hwupload_cuda=device=0,{filters}")}else{filters}
}

fn cpu_output_format(plan: &Plan<'_>, route: Route) -> &'static str {
    let planar = route == Route::Software || route == Route::Amf;
    match (plan.output_depth(), planar) {
        (Some(10), true) if route == Route::Software => "yuv420p10le",
        (Some(10), _) => "p010le",
        (_, true) => "yuv420p",
        _ => "nv12",
    }
}

fn encode_command(
    request: &EncodeRequest<'_>,
    source: &MediaInfo,
    plan: &Plan<'_>,
    clock: timeline::Clock,
    interlaced: bool,
    route: Route,
    nvenc_caps: Option<NvencCaps>,
    nvdec_supported: Option<bool>,
    split_frame: bool,
    rate: u64,
    path: &Path,
) -> Request {
    let (pix,filter) = if route == Route::Nvenc {
        ("cuda",nvenc_video_filter(plan,clock,interlaced,nvdec_supported))
    } else {
        let pix=cpu_output_format(plan,route);
        (pix,video_filter(plan,interlaced,pix))
    };
    let timescale = clock.den.to_string();
    let (num,den)=encoder_time_base(plan,clock);
    let enc_time_base=format!("{num}:{den}");
    let rate=rate_limit(rate,route,plan.codec,request.policy);
    let video_rate = rate.to_string();
    // QT chapter packets inherit movie_timescale on affected FFmpeg builds.
    // Long chapters overflow signed 32-bit packet durations at MHz clocks.
    // Keep video/encoder clocks intact; only the movie/chapters use 1 ms.
    let movie_timescale = if (plan.archive||plan.preserve_metadata)&&source.raw["chapters"].as_array().is_some_and(|a|!a.is_empty()){1000}else{clock.movie_timescale()}.to_string();
    let mut cmd = Request::new(request.ffmpeg)
        .args([
            "-hide_banner",
            "-nostdin",
            "-n",
            "-loglevel",
            if request.policy.skip_recoverable_errors {"warning"} else {"error"},
            "-abort_on",
            "empty_output",
            "-copyts",
            "-noautorotate",
        ]);
    if !request.policy.skip_recoverable_errors {cmd=cmd.args(["-xerror"]);}
    if route == Route::Nvenc {
        if nvdec_supported==Some(false) {
            cmd=cmd.args(["-hwaccel","none"]);
        }else{
            cmd=cmd.args(["-hwaccel","cuda","-hwaccel_device","0","-hwaccel_output_format","cuda","-threads:v",NVDEC_THREADS,"-extra_hw_frames",NVDEC_EXTRA_HW_FRAMES]);
        }
    } else if route != Route::Software {
        cmd=cmd.args(["-hwaccel","auto"]);
    }
    cmd=cmd.args(["-i"])
        .args([source.path.as_os_str()])
        .args([
            "-map",
            "0:V:0",
            "-c:v",
            route.encoder(plan.codec),
            "-vf",
            &filter,
            "-pix_fmt",
            &format!("+{pix}"),
            "-fps_mode:v",
            "passthrough",
            "-enc_time_base:v",
            &enc_time_base,
            "-b:v",
            &video_rate,
        ]);
    // SVT selects random-access VBR from the target bitrate alone. A
    // maxrate equal to the target selects unsupported CBR on older wrappers.
    if !(route == Route::Software && plan.codec == Codec::Av1) {
        let ceiling = if matches!(route,Route::Qsv|Route::Nvenc) {
            percent_rate(rate,request.policy.peak_percent)
        } else {
            rate
        };
        let ceiling=rate_limit(ceiling,route,plan.codec,request.policy);
        cmd = cmd.args([
            "-maxrate:v",
            &ceiling.to_string(),
            "-bufsize:v",
            &if route==Route::Software {rate.saturating_mul(2)} else {percent_rate(rate,request.policy.vbv_percent)}.to_string(),
        ]);
    }
    match route {
        Route::Nvenc => cmd = cmd.args(nvenc_quality(nvenc_caps,request.policy.nvenc.for_codec(plan.codec))),
        Route::Amf => cmd = cmd.args(["-rc", "vbr_peak"]),
        Route::Software => {
            cmd = match plan.codec {
                Codec::H264 | Codec::Hevc => cmd.args(["-preset", "fast"]),
                Codec::Av1 => cmd.args(["-preset", "8"]),
            };
        }
        Route::Qsv => {}
    }
    if split_frame && route==Route::Nvenc && matches!(plan.codec,Codec::Av1|Codec::Hevc){
        cmd=cmd.args(["-split_encode_mode:v:0","2"]);
    }
    if plan.codec==Codec::Hevc && plan.output_depth()==Some(10){cmd=cmd.args(["-profile:v","main10"]);}
    for (option, value) in [
        ("-color_range", plan.source.color_range.as_deref()),
        ("-colorspace", plan.source.color_space.as_deref()),
        ("-color_trc", plan.source.color_transfer.as_deref()),
        ("-color_primaries", plan.source.color_primaries.as_deref()),
        (
            "-chroma_sample_location",
            plan.source.raw["chroma_location"]
                .as_str()
                .filter(|v| !matches!(*v, "unspecified" | "unknown")),
        ),
    ] {
        if let Some(value) = value {
            cmd = cmd.args([option, value]);
        }
    }
    if plan.codec == Codec::Av1 {
        // Older encoder wrappers omit this metadata even with the codec
        // option set. AV1 has exact equivalents for left and top-left.
        let chroma_position = match plan.source.raw["chroma_location"].as_str() {
            Some("left") => Some("vertical"),
            Some("topleft") => Some("colocated"),
            _ => None,
        };
        if let Some(position) = chroma_position {
            cmd = cmd.args([
                "-bsf:v",
                &format!("av1_metadata=chroma_sample_position={position}"),
            ]);
        }
    }
    if !plan.audio_bps.is_empty() {
        cmd = cmd.args(["-map", "0:a"]);
        for (index, rate) in plan.audio_bps.iter().enumerate() {
            if plan.audio_copy[index] {
                cmd=cmd.args([format!("-c:a:{index}"),"copy".into()]);
            } else {
                cmd=cmd.args([format!("-c:a:{index}"),"aac".into(),format!("-b:a:{index}"),rate.to_string()]);
            }
        }
    }
    for stream in &source.streams {
        if stream.kind.as_deref() == Some("subtitle")
            && matches!(
                stream.codec.as_deref(),
                Some("subrip" | "ass" | "ssa" | "mov_text" | "webvtt" | "text")
            )
        {
            if let Some(index) = stream.index {
                cmd = cmd.args(["-map", &format!("0:{index}")]);
            }
        }
    }
    let mkv=path.extension().and_then(|e|e.to_str()).is_some_and(|e|e.eq_ignore_ascii_case("mkv"));
    if (plan.archive||plan.preserve_metadata)&&!mkv{
        if let Some(cover)=source.streams.iter().find(|s|crate::archive::cover(s)){
            // All video encoder, filter and bitstream options must target
            // the movie only, never the copied single-packet cover.
            let mut output=false;
            for arg in &mut cmd.args{
                if arg=="-map"{output=true;}
                if !output{continue;}
                if let Some(x)=arg.to_str(){
                    let scoped=match x{
                        "-vf"=>Some("-filter:v:0".to_owned()),"-pix_fmt"=>Some("-pix_fmt:v:0".to_owned()),
                        "-c:v"|"-fps_mode:v"|"-enc_time_base:v"|"-b:v"|"-maxrate:v"|"-bufsize:v"|"-profile:v"|"-bsf:v"=>Some(format!("{x}:0")),
                        "-preset"|"-tune"|"-rc"|"-multipass"|"-spatial-aq"|"-aq-strength"|"-bf"|"-b_ref_mode"|"-rc-lookahead"|"-temporal-aq"|"-color_range"|"-colorspace"|"-color_trc"|"-color_primaries"|"-chroma_sample_location"=>Some(format!("{x}:v:0")),
                        _=>None,
                    };
                    if let Some(x)=scoped{*arg=x.into();}
                }
            }
            cmd=cmd.args(["-map",&format!("0:{}",cover.index.expect("cover index")),"-c:v:1","copy","-disposition:v:1","attached_pic"]);
        }
    }
    if mkv {
        cmd=cmd.args(["-c:s","copy"]);
        let mut index=0;
        for s in &source.streams{
            if s.kind.as_deref()==Some("subtitle")&&s.index.is_some()&&matches!(s.codec.as_deref(),Some("subrip"|"ass"|"ssa"|"mov_text"|"webvtt"|"text")){
                if matches!(s.codec.as_deref(),Some("mov_text"|"text")){cmd=cmd.args([format!("-c:s:{index}"),"srt".into()]);}
                index+=1;
            }
        }
    }else{
        cmd=cmd.args(["-c:s","mov_text"]);
        if request.policy.web_optimize{cmd=cmd.args(["-movflags","+faststart"]);}
        if plan.codec==Codec::Hevc{cmd=cmd.args([if plan.preserve_metadata{"-tag:v:0"}else{"-tag:v"},"hvc1"]);}
    }
    cmd = cmd
        .args([
            "-map_metadata",
            if plan.archive||plan.preserve_metadata {"0"}else{"-1"},
            "-map_chapters",
            if plan.archive||plan.preserve_metadata {"0"}else{"-1"},
            "-avoid_negative_ts","disabled",
        ]);
    if !mkv{cmd=cmd.args(["-video_track_timescale",&timescale,"-movie_timescale",&movie_timescale,"-use_editlist","1"]);}
    cmd=cmd.args(["-f",if mkv{"matroska"}else{"mp4"}]).args([path.as_os_str()]);
    cmd.timeout = request.timeout;
    cmd
}

fn run_encoder(cmd: &Request, encoder: &str, cancel: &AtomicBool) -> Result<Option<String>, Error> {
    finish_encoder(process::run(cmd, cancel), encoder, cancel)
}

fn finish_encoder(
    result: io::Result<process::Outcome>,
    encoder: &str,
    cancel: &AtomicBool,
) -> Result<Option<String>, Error> {
    let out = result.map_err(|e| io_error(e, cancel))?;
    check_cancel(cancel)?;
    if out.stop == Stop::TimedOut {
        return Err(Error::Process(format!(
            "{encoder}: encoding deadline exceeded"
        )));
    }
    let stderr = process::stderr_text(&out.stderr);
    if stderr
        .to_ascii_lowercase()
        .contains("no space left on device")
        || stderr.to_ascii_lowercase().contains("disk quota exceeded")
        || stderr
            .to_ascii_lowercase()
            .contains("not enough space on the disk")
    {
        return Err(Error::DiskFull);
    }
    if out.status.success() {
        // In tolerant mode, capture warning-level corrupt-frame diagnostics too.
        // Any diagnostic (even unknown or truncated)
        // disqualifies the output from automatic source removal.
        if out.stderr.bytes.is_empty() && out.stderr.discarded==0{return Ok(None);}
        return Ok(Some(stderr));
    }
    let detail = format!("{encoder}: {}: {}", out.status, stderr);
    Err(Error::Process(detail))
}

/// FFmpeg progress records are line oriented. Keep a fixed-size line buffer
/// and discard long fields while continuing to drain the pipe.
// Estimate only the current pass, from measured media time and wall time.
// The first three seconds are warm-up; no prediction of queued files,
// future retries, or final mux/validation overhead.
fn pass_eta(total:u64,processed:u64,elapsed:Duration)->Option<u64>{
    if elapsed<Duration::from_secs(3)||processed==0||processed>=total{return None;}
    let remaining=u128::from(total-processed);
    let micros=remaining.saturating_mul(elapsed.as_micros()).div_ceil(u128::from(processed));
    u64::try_from(micros.div_ceil(1_000_000)).ok()
}
fn read_progress(mut input: impl Read, total: u64, report: &dyn Fn(u8,f64,Option<u64>)) -> (u64,u64) {
    let start=Instant::now();
    let mut chunk = [0; 4096];
    let mut line = [0; 64];
    let mut len = 0;
    let mut last_timestamp = 0;
    let mut last_frame=0;
    while let Ok(n @ 1..) = input.read(&mut chunk) {
        for &byte in &chunk[..n] {
            if byte == b'\n' {
                if len <= line.len() {
                    if let Some(frame)=std::str::from_utf8(&line[..len]).ok().and_then(|s|s.strip_prefix("frame=")).and_then(|s|s.trim().parse::<u64>().ok()){last_frame=last_frame.max(frame);}
                    let timestamp = std::str::from_utf8(&line[..len])
                        .ok()
                        .and_then(|s| s.strip_prefix("out_time_us="))
                        .and_then(|s| s.trim().parse::<u64>().ok());
                    if let Some(timestamp) = timestamp {
                        let percent =
                            (100 * u128::from(timestamp) / u128::from(total.max(1))).min(99) as u8;
                        if timestamp > last_timestamp {
                            last_timestamp = timestamp;
                            let elapsed=start.elapsed();
                            let speed=timestamp as f64/1_000_000.0/elapsed.as_secs_f64().max(0.001);
                            report(percent,speed,pass_eta(total,timestamp,elapsed));
                        }
                    }
                }
                len = 0;
            } else if len < line.len() {
                line[len] = byte;
                len += 1;
            } else {
                len = line.len() + 1;
            }
        }
    }
    (last_frame,last_timestamp)
}

// Query only the MP4 muxer's advertised options, not the hardware or media.
// Older FFmpeg builds keep the existing regular MP4 path.
fn hybrid_supported(ffmpeg:&Path,cancel:&AtomicBool)->bool{
    let cmd=Request::new(ffmpeg).args(["-hide_banner","-h","muxer=mp4"]);
    process::run(&cmd,cancel).is_ok_and(|o|o.status.success()&&
        (String::from_utf8_lossy(&o.stdout.bytes).contains("hybrid_fragmented")||String::from_utf8_lossy(&o.stderr.bytes).contains("hybrid_fragmented")))
}
fn split_frame_supported(ffmpeg:&Path,encoder:&str,cancel:&AtomicBool)->bool{
    let cmd=Request::new(ffmpeg).args(["-hide_banner","-h",&format!("encoder={encoder}")]);
    process::run(&cmd,cancel).is_ok_and(|o|o.stop==Stop::Exited&&o.status.success()&&
        [&o.stdout.bytes,&o.stderr.bytes].iter().any(|bytes|
            String::from_utf8_lossy(bytes).lines().any(|l|l.split_whitespace().next()==Some("-split_encode_mode"))))
}
fn validate_output(request:&EncodeRequest<'_>,source:&MediaInfo,plan:&Plan<'_>,path:&Path,cancel:&AtomicBool)->Result<(),String>{
    let info=media::probe(request.ffprobe,path,cancel).map_err(|e|format!("FFprobe: {e}"))?;
    crate::archive::output_issue(source,&info,plan).map_or(Ok(()),Err)
}
fn remux(request:&EncodeRequest<'_>,input:&Path,output:&Path,cancel:&AtomicBool,original_chapters:bool)->Result<(),Error>{
    let mut cmd=Request::new(request.ffmpeg).args(["-hide_banner","-nostdin","-n","-v","error","-xerror","-i"])
        .args([input.as_os_str()]);
    if original_chapters{cmd=cmd.args(["-i"]).args([request.source.as_os_str()]);}
    cmd=cmd.args(["-map","0:v","-map","0:a?","-map","0:s?","-c","copy","-map_metadata","0","-map_chapters",if original_chapters{"1"}else{"0"}]);
    if output.extension().and_then(|s|s.to_str()).is_some_and(|s|s.eq_ignore_ascii_case("mp4")){
        if original_chapters{cmd=cmd.args(["-movie_timescale","1000"]);}
        if request.policy.web_optimize{cmd=cmd.args(["-movflags","+faststart"]);}
    }
    cmd=cmd.args([output.as_os_str()]);
    cmd.timeout=request.timeout;
    finish_encoder(process::run(&cmd,cancel),"lossless remux",cancel).map(|_|())
}

fn remove(path: &Path, cancel: &AtomicBool) -> Result<(), Error> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(io_error(e, cancel)),
    }
}

/// Run a complete single-file job. The observer receives route decisions and
/// attempt evidence on the caller's worker thread.
pub fn encode(
    request: &EncodeRequest<'_>,
    detector: &mut Detector,
    cancel: &AtomicBool,
    observe: impl FnMut(Event<'_>),
) -> Result<Published, Error> {
    encode_inner(request, detector, cancel, observe, None, false,false,false)
}

/// Reports measured progress in the current encoding pass.
pub fn encode_with_progress(
    request: &EncodeRequest<'_>,
    detector: &mut Detector,
    cancel: &AtomicBool,
    observe: impl FnMut(Event<'_>),
    progress: Option<&(dyn Fn(u8,f64,Option<u64>) + Sync)>,
) -> Result<Published, Error> {
    encode_inner(request, detector, cancel, observe, progress, false,false,false)
}

pub(crate) fn encode_queued_with_progress(
    request:&EncodeRequest<'_>,detector:&mut Detector,cancel:&AtomicBool,
    observe:impl FnMut(Event<'_>),progress:Option<&(dyn Fn(u8,f64,Option<u64>)+Sync)>,archive:bool,same_name:bool,split_frame:bool,
)->Result<Published,Error>{
    encode_inner(request,detector,cancel,observe,progress,archive,same_name,split_frame)
}

// Only a successful nonempty first pass may bypass the size ceiling.
fn accept_oversize(duration_us:u64,minutes:u32,pass:usize,bytes:u64,limit:u64)->bool {
    minutes!=0 && duration_us>u64::from(minutes)*60_000_000 && pass==0 && bytes>limit && bytes>0
}

fn encode_inner(
    request: &EncodeRequest<'_>,
    detector: &mut Detector,
    cancel: &AtomicBool,
    mut observe: impl FnMut(Event<'_>),
    progress: Option<&(dyn Fn(u8,f64,Option<u64>) + Sync)>,
    archive: bool,
    same_name:bool,
    split_frame:bool,
) -> Result<Published, Error> {
    let start = Instant::now();
    check_cancel(cancel)?;
    if !request.policy.valid() {return Err(Error::UnsupportedMedia(crate::text::en(crate::text::Msg::InvalidPolicy)));}
    let source_path = fs::canonicalize(request.source).map_err(|e| io_error(e, cancel))?;
    let source_meta = fs::metadata(&source_path).map_err(|e| io_error(e, cancel))?;
    let source_stamp=if archive||same_name {crate::archive::stamp(&source_path).ok()}else{None};
    let source =
        media::probe(request.ffprobe, &source_path, cancel).map_err(|e| io_error(e, cancel))?;
    observe(Event::Source(&source));
    let mut plan=if archive {
        if let Some(reason)=crate::archive::skip_reason(&source,request.max_long_edge,request.frame_limit).map_err(Error::Budget)?{return Err(Error::ArchiveSkipped(reason));}
        budget::archive_plan(&source,request.max_long_edge,request.frame_limit)
    } else {budget::plan_with_fps(&source,request.limit_bytes,request.codec,request.max_long_edge,
        request.policy.allow_bpp_downscale,request.frame_limit)}.map_err(Error::Budget)?;
    if same_name&&!archive{
        if crate::archive::unsupported_tracks(&source).next().is_some(){
            return Err(Error::ArchiveSkipped(crate::text::en(crate::text::Msg::ArchiveExtraStreams)));
        }
        plan.preserve_metadata=true;
    }
    observe(Event::Plan(&plan));
    if plan.source.hdr == Hdr::DolbyVision || timeline::dynamic_hdr(&plan.source.raw.to_string()) {
        return Err(Error::UnsupportedDynamicHdr);
    }
    let name = request
        .destination
        .file_name()
        .filter(|_| {
            request
                .destination
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("mp4")||(archive&&e.eq_ignore_ascii_case("mkv")))
        })
        .ok_or(Error::InvalidDestination)?;
    let directory = request
        .destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let directory = fs::canonicalize(directory).map_err(|e| io_error(e, cancel))?;
    let mut destination = directory.join(name);
    if archive{
        let ext=crate::archive::extension(request.source,source.format.as_deref());
        if !destination.extension().and_then(|e|e.to_str()).is_some_and(|e|e.eq_ignore_ascii_case(ext)){destination.set_extension(ext);}
    }
    observe(Event::Destination(&destination));
    let replacement=if same_name{
        let target=crate::archive::replacement_target(&source_path,&destination).map_err(Error::Io)?;
        if !crate::archive::same_path(&source_path,&target){check_destination(&target)?;}
        Some(target)
    }else{None};
    let in_place=same_name&&crate::archive::same_path(&source_path,&destination);
    if !in_place{check_destination(&destination)?;}
    let return_copy=same_name&&source_path.parent()!=Some(directory.as_path());
    if same_name&&(source_stamp.is_none()||crate::archive::stamp(request.source).ok()!=source_stamp){return Err(Error::UnsupportedMedia(crate::text::en(crate::text::Msg::ArchiveNoReceipt)));}
    unchanged(&source.path, &source_meta, cancel)?;
    let interlaced = matches!(
        plan.source.raw["field_order"].as_str(),
        Some("tt" | "bb" | "tb" | "bt")
    );
    let mut clock = timeline::Clock::from_stream(plan.source)?;
    if interlaced {
        clock.den = clock.den.saturating_mul(2);
    }
    if clock.den > i32::MAX as u64 {
        return Err(Error::UnsupportedMedia(
            crate::text::en(crate::text::Msg::TimeBaseLarge),
        ));
    }
    #[cfg(not(test))]
    let hardware = detector.list_for_transcode(request.ffmpeg, cancel);
    #[cfg(test)]
    let hardware = if decision::fixture_fallback() {
        detector.detect(request.ffmpeg, cancel)
    } else {
        detector.list_for_transcode(request.ffmpeg, cancel)
    };
    let hardware = hardware.map_err(|e| io_error(e, cancel))?;
    let mut decision = decision::decide(Ok(&plan), &hardware, &[]).map_err(Error::Budget)?;
    if archive {
        decision.selection=if decision.candidates.iter().any(|c|c.route==Route::Nvenc&&c.capability!=decision::Capability::Unavailable){
            Selection::DefaultHardware(Route::Nvenc)
        }else{Selection::NoRoute};
    }
    observe(Event::Decision(&decision));
    let route = match decision.selection {
        Selection::DefaultHardware(route) => route,
        #[cfg(test)]
        Selection::SoftwareFallback(_) => Route::Software,
        _ => return Err(Error::HardwareRouteUnavailable),
    };

    let nvenc_caps=if route==Route::Nvenc {detector.nvenc_caps(&hardware,plan.codec)}else{None};
    if route==Route::Nvenc && plan.output_depth()==Some(10) && nvenc_caps.is_some_and(|caps|!caps.ten_bit){
        return Err(Error::UnsupportedMedia(crate::text::en(crate::text::Msg::NvencNo10Bit)));
    }
    observe(Event::NvencOptions{caps:nvenc_caps,enabled:route==Route::Nvenc});
    // SFE is requested only when the scheduler reserves both physical engines.
    // Older FFmpeg builds lacking the option keep single-job encoding.
    let split_frame=split_frame && route==Route::Nvenc && matches!(plan.codec,Codec::Av1|Codec::Hevc)
        && crate::hardware::queue_parallelism(&hardware.inventory)>=2;
    let split_frame=if split_frame {
        let supported=split_frame_supported(request.ffmpeg,route.encoder(plan.codec),cancel);
        check_cancel(cancel)?;
        observe(Event::Diagnostic(if supported{"NVENC SFE requested: -split_encode_mode:v:0 2"}
            else{"NVENC SFE unavailable in this FFmpeg; single task retained"}));
        supported
    }else{false};
    let nvdec_supported=if route==Route::Nvenc {detector.nvdec_support(&hardware,plan.source)}else{None};
    let filter=if route==Route::Nvenc {nvenc_video_filter(&plan,clock,interlaced,nvdec_supported)}
        else {video_filter(&plan,interlaced,cpu_output_format(&plan,route))};
    observe(Event::VideoPipeline{route,cuda:route==Route::Nvenc,nvdec_supported,filter:&filter});
    let mut stage = Stage::create(&directory).map_err(|e| io_error(e, cancel))?;
    let ext=destination.extension().and_then(|e|e.to_str()).ok_or(Error::InvalidDestination)?;
    let staged=stage.0.join(format!("encoded.{}",ext.to_ascii_lowercase()));
    let repaired=stage.0.join(format!("repaired.{}",ext.to_ascii_lowercase()));
    let attached_cover=(plan.archive||plan.preserve_metadata)&&source.streams.iter().any(crate::archive::cover);
    // FFmpeg hybrid fragmentation can emit a phantom video track for
    // attached_pic; ordinary MP4 preserves the cover without that risk.
    let hybrid=ext.eq_ignore_ascii_case("mp4")&&!attached_cover&&!request.policy.web_optimize&&!budget::short_video(plan.duration_us)&&hybrid_supported(request.ffmpeg,cancel);
    if attached_cover{observe(Event::Diagnostic("MP4 muxer: ordinary MP4 for attached cover compatibility"));}
    if hybrid{observe(Event::Diagnostic("MP4 muxer: hybrid_fragmented (recoverable fragments)"));}
    if ext.eq_ignore_ascii_case("mp4")&&request.policy.web_optimize{observe(Event::Diagnostic("MP4 muxer: FastStart (WEB optimization; no hybrid fragmentation)"));}
    let mut reached_end=false;
    let outcome=(||{
    let mut output=staged.clone();
    let mut rate = initial_bitrate(&plan, route, request.policy);
    let mut recovered_errors=false;
    for reencodes in 0..=MAX_REENCODES {
        check_cancel(cancel)?;
        unchanged(&source.path, &source_meta, cancel)?;
        if !in_place{check_destination(&destination)?;}
        observe(Event::Encoding {
            route,
            video_bps: rate,
        });
        let mut command = encode_command(
            request, &source, &plan, clock, interlaced, route, nvenc_caps, nvdec_supported, split_frame, rate, &output,
        );
        let encoder = route.encoder(plan.codec);
        if hybrid{
            let at=command.args.len()-1;
            command.args.splice(at..at,["+hybrid_fragmented+frag_keyframe".into()]);
            command.args.insert(at,"-movflags".into());
        }
        let attempt_start=Instant::now();
        command.args.splice(0..0,["-progress".into(),"pipe:1".into()]);
        let no_report=|_:u8,_:f64,_:Option<u64>|{};
        let report=progress.unwrap_or(&no_report);
        let result=process::run_with_stdout(&command,cancel,|reader|read_progress(reader,plan.duration_us,report));
        let mut near_end=false;
        let result=match result{
            Ok((out,(frames,processed)))=>{
                near_end=out.stop==Stop::Exited&&frames>0&&processed.abs_diff(plan.duration_us)<=1_000_000;
                reached_end=frames>0&&processed.abs_diff(plan.duration_us)<=1_000_000;
                let detail=format!("FFmpeg exit={} stop={:?}; frames={frames}, out_time_us={processed}, expected_us={}, elapsed={:.2}s",out.status,out.stop,plan.duration_us,attempt_start.elapsed().as_secs_f64());
                observe(Event::Diagnostic(&detail));
                finish_encoder(Ok(out),encoder,cancel)
            }
            Err(e)=>Err(io_error(e,cancel)),
        };
        match result{
            Err(Error::Process(detail))=>{
                observe(Event::RouteFailed{route,detail:&detail});
                if !request.policy.skip_recoverable_errors||!near_end{return Err(Error::Process(detail));}
                observe(Event::RecoverableDiagnostic(&detail));
                recovered_errors=true;
            }
            Err(e)=>return Err(e),
            Ok(Some(detail)) if request.policy.skip_recoverable_errors=>{
                observe(Event::RecoverableDiagnostic(&detail));
                recovered_errors=true;
            }
            Ok(Some(detail)) if archive||same_name=>return Err(Error::Process(detail)),
            _=>{}
        }
        observe(Event::Validating);
        let mut bytes=fs::metadata(&output).map_err(|e|io_error(e,cancel))?.len();
        if bytes==0{return Err(Error::Process(crate::text::en(crate::text::Msg::EmptyOutput).into()));}
        if archive||same_name||recovered_errors{
            if let Err(issue)=validate_output(request,&source,&plan,&output,cancel){
                observe(Event::Diagnostic(&format!("Output validation: {issue}")));
                check_cancel(cancel)?;
                // Preserve the encoded original even if stream-copy or its
                // validation fails. Never invoke another encoder for repair.
                let original_chapters=(archive||same_name)&&source.raw["chapters"].as_array().is_some_and(|a|!a.is_empty());
                observe(Event::Repairing);
                match remux(request,&output,&repaired,cancel,original_chapters){
                    Ok(())=>{observe(Event::Validating);match validate_output(request,&source,&plan,&repaired,cancel){
                        Ok(())=>{
                            output=repaired.clone();
                            bytes=fs::metadata(&output).map_err(|e|io_error(e,cancel))?.len();
                            recovered_errors=true;
                            observe(Event::Diagnostic("Lossless remux passed metadata validation; source retained"));
                        }
                        Err(e)=>return Err(Error::Process(format!("Output validation: {issue}; remux validation: {e}"))),
                    }},
                    Err(Error::Cancelled)=>return Err(Error::Cancelled),
                    Err(e)=>return Err(Error::Process(format!("Output validation: {issue}; remux failed: {e:?}"))),
                }
            }
        }
        let final_destination=if recovered_errors{
            let warn=warning_destination(&destination)?;
            check_destination(&warn)?;
            warn
        }else{destination.clone()};
        let overage_allowed=!archive&&accept_oversize(plan.duration_us,request.policy.retry_limit_minutes,reencodes,bytes,plan.limit_bytes);
        if archive||budget::fits(plan.limit_bytes, Some(bytes))||overage_allowed{
            if (archive||same_name)&&bytes>=source_meta.len(){return Err(Error::ArchiveSkipped(crate::text::en(crate::text::Msg::ArchiveNoGain)));}
            unchanged(&source.path,&source_meta,cancel)?;
            if source_stamp.is_some()&&crate::archive::stamp(&source_path).ok()!=source_stamp{return Err(Error::SourceChanged);}
            let archive_receipt=source_stamp.filter(|_|!recovered_errors).filter(|s|crate::archive::stamp(request.source).ok()==Some(*s))
                .and_then(|source|crate::archive::stamp(&output).ok().map(|output|crate::archive::Receipt{source,output}));
            if same_name&&!recovered_errors{
                let receipt=archive_receipt.ok_or(Error::UnsupportedMedia(crate::text::en(crate::text::Msg::ArchiveNoReceipt)))?;
                File::options().write(true).open(&output).and_then(|f|f.sync_all()).map_err(|e|io_error(e,cancel))?;
                check_cancel(cancel)?;
                let target=replacement.as_ref().expect("replacement target");
                if return_copy{observe(Event::Returning);}
                // From here on even a cancellation retains the validated
                // local product. Never make a transfer error burn the encode.
                let transfer_start=Instant::now();
                let result=crate::archive::replace_original(&source_path,&output,target,receipt,return_copy,cancel,&mut |p|observe(Event::Transfer(p)));
                observe(Event::TransferFinished(transfer_start.elapsed()));
                let outcome=match result{
                    Ok(result)=>result,
                    Err(e)=>{
                        stage.1=true;observe(Event::Retained(&output));
                        return Err(Error::Io(e));
                    }
                };
                if outcome.warning.is_some()&&output.exists(){stage.1=true;observe(Event::Retained(&output));}
                if overage_allowed{observe(Event::OversizeAccepted{measured:bytes,limit:plan.limit_bytes,minutes:request.policy.retry_limit_minutes});}
                return Ok(Published{path:target.clone(),bytes,route,selection:decision.selection,
                    video_bps:rate,elapsed:start.elapsed(),
                    archive_receipt:None,
                    archive_original_deleted:outcome.original_deleted,archive_original_replaced:outcome.original_replaced,archive_warning:outcome.warning,recovered_errors:false,review_receipt:None});
            }
            publish(&output,&final_destination,cancel)?;
            if overage_allowed{observe(Event::OversizeAccepted{measured:bytes,limit:plan.limit_bytes,minutes:request.policy.retry_limit_minutes});}
            let review_receipt=if recovered_errors{source_stamp.and_then(|source|crate::archive::stamp(&final_destination).ok().map(|output|crate::archive::Receipt{source,output}))}else{None};
            return Ok(Published{path:final_destination,bytes,route,selection:decision.selection,
                video_bps:rate,elapsed:start.elapsed(),archive_receipt:if archive{archive_receipt}else{None},
                archive_original_deleted:false,archive_original_replaced:false,archive_warning:None,recovered_errors,review_receipt});
        }
        let next = (reencodes < MAX_REENCODES && !recovered_errors)
            .then(|| retry_bitrate(&plan, rate, bytes))
            .flatten();
        observe(Event::Oversize {
            measured: bytes,
            next_video_bps: next,
        });
        rate = next.ok_or(Error::CapacityExceeded {
            limit: plan.limit_bytes,
            measured: bytes,
        })?;
        remove(&output, cancel)?;
    }
    unreachable!("the last capacity retry returns a result")
    })();
    if !stage.1&&outcome.is_err()&&!matches!(&outcome,Err(Error::Cancelled|Error::ArchiveSkipped(_)))&&(!matches!(&outcome,Err(Error::DiskFull))||reached_end){
        // No cleanup of a nonempty candidate on unexpected failure.
        for candidate in [&staged,&repaired]{
            if fs::metadata(candidate).is_ok_and(|m|m.is_file()&&m.len()>0){
                stage.1=true;
                observe(Event::Retained(candidate));
            }
        }
    }
    outcome
}

#[cfg(test)]
mod tests;
