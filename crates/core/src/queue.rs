//! Serial production queue shared by portable front ends.
use crate::{
    budget::Codec,
    text::{self, Msg},
    message,
    decision::Selection,
    hardware::Detector,
    pipeline::{self, EncodeRequest, Event},
};
use std::{
    collections::VecDeque,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Condvar, Mutex, mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub const CAPACITY: usize = 256;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ParallelJobs { One, #[default] Two }
impl ParallelJobs {
    pub fn from_count(n:i32)->Option<Self>{match n{1=>Some(Self::One),2=>Some(Self::Two),_=>None}}
    pub fn count(self)->usize{match self{Self::One=>1,Self::Two=>2}}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Bytes(u64),
    Percent(u8),
    Archive,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ArchiveDirectory { Global, #[default] Source, Custom }

#[derive(Clone, Copy, Debug)]
pub struct Settings {
    target: Target,
    codec: Codec,
    max_long_edge: u32,
    frame_limit: crate::budget::FrameLimit,
    policy: pipeline::CompressionPolicy,
    archive_directory:ArchiveDirectory,
    archive_same_name:bool,
    normal_same_name:bool,
}

impl Settings {
    pub fn new(mib: u64, codec: Codec, max_long_edge: u32) -> Result<Self, &'static str> {
        let limit_bytes = mib
            .checked_mul(1_048_576)
            .filter(|&bytes| bytes != 0)
            .ok_or(text::en(Msg::PositiveMiB))?;
        Self::with_target(Target::Bytes(limit_bytes), codec, max_long_edge)
    }

    pub fn percentage(percent: u64, codec: Codec, max_long_edge: u32) -> Result<Self, &'static str> {
        if !(1..=100).contains(&percent) {
            return Err(text::en(Msg::PercentRange));
        }
        Self::with_target(Target::Percent(percent as u8), codec, max_long_edge)
    }

    pub fn archive(max_long_edge:u32)->Result<Self,&'static str>{Self::with_target(Target::Archive,Codec::Av1,max_long_edge)}

    fn with_target(target: Target, codec: Codec, max_long_edge: u32) -> Result<Self, &'static str> {
        if max_long_edge < 2 {
            return Err(text::en(Msg::InvalidResolution));
        }
        Ok(Self { target, codec, max_long_edge, frame_limit:crate::budget::FrameLimit::Original, policy:pipeline::CompressionPolicy::default(),archive_directory:ArchiveDirectory::Source,archive_same_name:false,normal_same_name:false })
    }

    pub fn with_archive_options(mut self,directory:ArchiveDirectory,same_name:bool)->Self{self.archive_directory=directory;self.archive_same_name=same_name;self}
    pub fn archive_same_name(self)->bool{self.target==Target::Archive&&self.archive_same_name}
    pub fn with_normal_same_name(mut self,enabled:bool)->Self{self.normal_same_name=enabled;self}
    pub fn normal_same_name(self)->bool{self.target!=Target::Archive&&self.normal_same_name}
    pub fn same_name(self)->bool{self.archive_same_name()||self.normal_same_name()}
    pub fn with_frame_limit(mut self,limit:crate::budget::FrameLimit)->Self{self.frame_limit=limit;self}
    pub fn frame_limit(self)->crate::budget::FrameLimit{self.frame_limit}

    pub fn with_policy(mut self, policy:pipeline::CompressionPolicy)->Self {
        self.policy=policy;
        self
    }

    pub fn target(self) -> Target {
        self.target
    }

    pub fn limit_bytes(self, source_bytes: u64) -> u64 {
        match self.target {
            Target::Bytes(bytes) => bytes,
            Target::Percent(percent) => ((u128::from(source_bytes) * u128::from(percent)) / 100) as u64,
            Target::Archive => source_bytes.saturating_sub(1),
        }
    }

    pub fn codec(self) -> Codec {
        self.codec
    }

    pub fn max_long_edge(self) -> u32 {
        self.max_long_edge
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Waiting,
    Ready,
    Inspecting,
    Preflight,
    Encoding,
    Validating,
    Retrying,
    Cancelling,
    Published,
    Skipped,
    Failed,
    Cancelled,
}

impl Phase {
    pub fn finished(self) -> bool {
        matches!(self, Self::Published | Self::Skipped | Self::Failed | Self::Cancelled)
    }
}

/// Frozen at Start for each admitted job. Empty overrides retain portable defaults.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Paths {
    pub output: Option<PathBuf>,
    pub output_source: bool,
    pub tools: Option<PathBuf>,
}
fn tool_pair(dir: &Path) -> Option<(PathBuf,PathBuf)> {
    if !dir.is_absolute() { return None; }
    let tool = |name| dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    let pair = (tool("ffmpeg"), tool("ffprobe"));
    (pair.0.is_file() && pair.1.is_file()).then_some(pair)
}
impl Paths {
    pub fn resolve_tools(&self, root: &Path) -> Option<(PathBuf,PathBuf)> {
        let paths = std::env::var_os("PATH").unwrap_or_default();
        self.resolve_tools_in(root,std::env::split_paths(&paths))
    }
    fn resolve_tools_in(&self, root:&Path, search:impl IntoIterator<Item=PathBuf>) -> Option<(PathBuf,PathBuf)> {
        if let Some(dir) = &self.tools { return tool_pair(dir); }
        tool_pair(&root.join("tools")).or_else(||search.into_iter().find_map(|dir|tool_pair(&dir)))
    }
}

/// Video processing path, not GPU utilization. The strict CUDA path cannot
/// produce video progress using CPU filters, even when the caps query is unknown.
#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VideoAcceleration {
    #[default]
    Unknown = 0,
    FullGpu = 1,
    Mixed = 2,
    Cpu = 3,
}
impl VideoAcceleration {
    fn for_route(route:crate::decision::Route,nvdec_supported:Option<bool>)->Self {
        use crate::decision::Route;
        match route {
            Route::Nvenc if nvdec_supported!=Some(false)=>Self::FullGpu,
            Route::Nvenc|Route::Qsv|Route::Amf=>Self::Mixed,
            Route::Software=>Self::Cpu,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Job {
    pub id: u32,
    pub source: PathBuf,
    pub source_bytes: Option<u64>,
    pub source_size_pending: bool,
    pub source_meta_pending: bool,
    pub source_video: Option<String>,
    pub source_meta_error: Option<String>,
    pub settings: Option<Settings>,
    paths: Paths,
    pub target_bytes: Option<u64>,
    pub phase: Phase,
    pub encoder: Option<&'static str>,
    pub progress_percent: Option<u8>,
    pub repairing: bool,
    pub returning: bool,
    pub transfer: Option<pipeline::TransferProgress>,
    pub transfer_started: Option<Instant>,
    pub video_acceleration: VideoAcceleration,
    pub speed: Option<f64>,
    pub eta_seconds: Option<u64>,
    pub output: Option<PathBuf>,
    pub bytes: Option<u64>,
    pub elapsed: Option<Duration>,
    pub selection: Option<Selection>,
    pub detail: Vec<String>,
    pub encoder_error: Option<String>,
    pub recovery_diagnostic: Option<String>,
    pub retained_outputs: Vec<PathBuf>,
    pub recovered_errors: bool,
    /// Historical review rows are terminal and are not current taskbar work.
    pub restored: bool,
    pub retries: u32,
    pub source_info: Option<String>,
    pub target_info: Option<String>,
    pub output_info: Option<String>,
    pub failure: Option<String>,
    pub destination: Option<PathBuf>,
    pub skip_reason: Option<&'static str>,
    pub archive_skip_detail: Option<String>,
    archive_receipt: Option<crate::archive::Receipt>,
    review_receipt: Option<crate::archive::Receipt>,
    retained_stamps: Vec<(PathBuf,crate::archive::Stamp)>,
    manual_confirmed: bool,
    pub source_deleted:bool,
    pub archive_delete_error:Option<String>,
}

impl Job {
    pub fn manual_confirmed(&self)->bool{self.manual_confirmed}
    pub fn warning_replace_ready(&self)->bool{
        self.phase==Phase::Published&&self.recovered_errors&&!self.source_deleted
            &&self.settings.is_some_and(|s|s.target()==Target::Archive||(s.normal_same_name()&&self.review_receipt.is_some()))
            &&self.output.as_ref().and_then(|p|p.file_stem()).is_some_and(|s|s.to_string_lossy().ends_with("_WARN"))
            &&self.bytes.zip(self.source_bytes).is_some_and(|(b,a)|b>0&&b<a)
    }
    pub fn archive_delete_ready(&self)->bool{self.phase==Phase::Published&&!self.recovered_errors&&!self.source_deleted&&self.archive_receipt.is_some()&&self.output.is_some()&&self.settings.is_some_and(|s|s.target()==Target::Archive)}
    fn waiting(id: u32, source: &Path) -> Self {
        Self {
            id,
            source: source.into(),
            source_bytes: None,
            source_size_pending: true,
            source_meta_pending: true,
            source_video: None,
            source_meta_error: None,
            settings: None,
            paths: Paths::default(),
            target_bytes: None,
            phase: Phase::Waiting,
            encoder: None,
            progress_percent: None,
            repairing:false,
            returning:false,
            transfer:None,
            transfer_started:None,
            video_acceleration: VideoAcceleration::Unknown,
            speed: None,
            eta_seconds:None,
            output: None,
            bytes: None,
            elapsed: None,
            selection: None,
            detail: Vec::new(),
            encoder_error: None,
            recovery_diagnostic:None,
            retained_outputs:Vec::new(),
            recovered_errors:false,
            restored:false,
            retries: 0,
            source_info: None,
            target_info: None,
            output_info: None,
            failure: None,
            destination: None,
            skip_reason: None,
            archive_skip_detail:None,
            archive_receipt:None,
            review_receipt:None,
            retained_stamps:Vec::new(),
            manual_confirmed:false,
            source_deleted:false,
            archive_delete_error:None,
        }
    }
}

struct Entry {
    view: Arc<Job>,
    cancel: Arc<AtomicBool>,
}

#[derive(Default)]
struct State {
    entries: Vec<Entry>,
    next: u32,
    closing: bool,
    clearing: bool,
    active: Vec<(u32, String)>,
    parallelism: usize,
    parallel_limit: ParallelJobs,
    active_exclusive: bool,
    log_sender: Option<mpsc::SyncSender<Arc<Job>>>,
    log_error: Option<String>,
    archive_pending:Option<Vec<Arc<Job>>>,
    warning_pending:VecDeque<(Arc<Job>,PathBuf)>,
    review_batch:Option<(usize,usize,usize)>,
    review_inflight:bool,
    archive_deleting:bool,
    archive_notice:Option<String>,
}

impl State {
    fn slots(&self)->usize{if self.active_exclusive{1}else{self.parallelism.max(1).min(self.parallel_limit.count())}}
    fn can_dispatch(&self)->bool{!self.active_exclusive && self.active.len()<self.slots()}
    fn split_frame(&self)->bool{self.parallelism>=2 && self.parallel_limit==ParallelJobs::One}
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    ready: Condvar,
    size_ready: Condvar,
}

pub struct Queue {
    shared: Arc<Shared>,
    worker: JoinHandle<()>,
    reviewer: Option<JoinHandle<()>>,
    logger: Option<JoinHandle<()>>,
}

impl Queue {
    pub fn portable(root: PathBuf) -> io::Result<Self> {
        Self::spawn_with_preview(Some(root.clone()), move |shared| {
            let parallelism = crate::hardware::queue_parallelism(&crate::hardware::inventory());
            {
                let mut state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
                state.parallelism = parallelism;
            }
            thread::scope(|scope| {
                for _ in 0..parallelism {
                    let root = &root;
                    scope.spawn(move || {
                        let mut detector = Detector::default();
                        work(shared, |job, cancel, update| {
                            encode(root, &mut detector, job, cancel, update)
                        });
                    });
                }
            });
        })
    }

    #[cfg(test)]
    fn spawn(
        run: impl FnOnce(&Shared) + Send + std::panic::UnwindSafe + 'static,
    ) -> io::Result<Self> {
        Self::spawn_with_preview(None, run)
    }

    fn spawn_with_preview(
        preview_root: Option<PathBuf>,
        run: impl FnOnce(&Shared) + Send + std::panic::UnwindSafe + 'static,
    ) -> io::Result<Self> {
        let shared = Arc::new(Shared::default());
        let logger = if let Some(root) = preview_root.clone() {
            let (tx, rx) = mpsc::sync_channel(CAPACITY * 2);
            let log_shared=Arc::clone(&shared);
            let handle=thread::Builder::new().name("dotOrcA session log".into())
                .spawn(move || session_log_worker(&root, rx, &log_shared))?;
            shared.state.lock().unwrap_or_else(|e|e.into_inner()).log_sender=Some(tx);
            Some(handle)
        } else { None };
        let background = Arc::clone(&shared);
        let worker = thread::Builder::new()
            .name("dotOrcA queue".into())
            .spawn(move || {
                if std::panic::catch_unwind(|| run(&background)).is_err() {
                    let mut state = background.state.lock().unwrap_or_else(|e| e.into_inner());
                    state.closing = true;
                    background.size_ready.notify_one();
                    background.ready.notify_all();
                    if state.clearing {
                        state.entries.clear();
                        state.clearing = false;
                    }
                    for entry in &mut state.entries {
                        if !entry.view.phase.finished() {
                            let job = Arc::make_mut(&mut entry.view);
                            job.phase = Phase::Failed;
                            job.detail.push(text::en(Msg::WorkerStopped).into());
                        }
                    }
                }
            });
        let worker = match worker {
            Ok(worker)=>worker,
            Err(error)=>{
                shared.state.lock().unwrap_or_else(|e|e.into_inner()).log_sender.take();
                if let Some(logger)=logger {let _=logger.join();}
                return Err(error);
            }
        };
        let review_shared=Arc::clone(&shared);
        let reviewer=match thread::Builder::new().name("dotOrcA manual review".into())
            .spawn(move || review_work(&review_shared,manual_review::replace_warning)) {
            Ok(handle)=>Some(handle),
            Err(error)=>{
                Self{shared,worker,reviewer:None,logger}.shutdown();
                return Err(error);
            }
        };
        // A separate bounded metadata worker also services queued files while
        // encoding is active. It holds no lock during filesystem access.
        let sizes = Arc::clone(&shared);
        if let Err(error) = thread::Builder::new()
            .name("dotOrcA source metadata".into())
            .spawn(move || read_source_metadata(&sizes, preview_root.as_deref()))
        {
            Self { shared, worker, reviewer, logger }.shutdown();
            return Err(error);
        }
        Ok(Self { shared, worker, reviewer, logger })
    }

    pub fn add(&self, source: &Path) -> Result<u32, &'static str> {
        self.add_with_paths(source, Paths::default())
    }

    pub fn add_with_paths(&self, source: &Path, paths: Paths) -> Result<u32, &'static str> {
        if !source.is_absolute() || source.file_stem().is_none() {
            return Err(text::en(Msg::AbsolutePath));
        }
        let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.closing {
            return Err(text::en(Msg::WorkerUnavailable));
        }
        if state.archive_deleting{return Err(text::en(Msg::ArchiveDeleting));}
        if state.clearing {
            return Err(text::en(Msg::WaitStop));
        }
        if state.entries.len() >= CAPACITY {
            return Err(text::en(Msg::QueueFull));
        }
        state.next = state
            .next
            .checked_add(1)
            .ok_or(text::en(Msg::IdExhausted))?;
        let id = state.next;
        let mut job = Job::waiting(id, source);
        job.paths = paths;
        state.entries.push(Entry {
            view: Arc::new(job),
            cancel: Arc::new(AtomicBool::new(false)),
        });
        self.shared.size_ready.notify_one();
        Ok(id)
    }

    pub fn start(&self, settings: Settings) -> Result<(), &'static str> {
        self.start_with_paths(settings, Paths::default())
    }

    pub fn start_with_paths(&self, settings: Settings, paths: Paths) -> Result<(), &'static str> {
        let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.closing {
            return Err(text::en(Msg::WorkerUnavailable));
        }
        if state.archive_deleting{return Err(text::en(Msg::ArchiveDeleting));}
        if state.clearing {
            return Err(text::en(Msg::WaitClear));
        }
        for entry in &mut state.entries {
            if entry.view.phase == Phase::Waiting {
                let job = Arc::make_mut(&mut entry.view);
                job.settings = Some(settings);
                job.paths = paths.clone();
                job.phase = Phase::Ready;
            }
        }
        self.shared.ready.notify_all();
        Ok(())
    }

    /// A saved limit affects subsequent dispatches, never interrupts an active
    /// encode. A split-frame job retains exclusive use until its worker returns.
    pub fn set_parallel_limit(&self,limit:ParallelJobs){
        let mut state=self.shared.state.lock().unwrap_or_else(|e|e.into_inner());
        state.parallel_limit=limit;
        self.shared.ready.notify_all();
    }

    pub fn snapshot(&self) -> Vec<Arc<Job>> {
        self.snapshot_with_clearing().0
    }

    pub fn snapshot_with_clearing(&self) -> (Vec<Arc<Job>>, bool) {
        let (jobs, clearing, _) = self.snapshot_status();
        (jobs, clearing)
    }

    pub fn snapshot_status(&self) -> (Vec<Arc<Job>>, bool, usize) {
        let state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        (state.entries.iter().map(|entry| Arc::clone(&entry.view)).collect(),
            state.clearing, state.slots())
    }

    pub fn cancel(&self, id: u32) {
        let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        cancel_matching(&mut state,id);
        if id==0&&state.review_batch.is_some(){
            state.warning_pending.clear();
            if !state.review_inflight{
                if let Some((total,done,failed))=state.review_batch.take(){
                    state.archive_notice=Some(message!(ReviewBatchDone,done-failed,failed,total-done));
                }
                state.archive_deleting=false;
            }
            self.shared.ready.notify_all();
        }
    }

    pub fn archive_delete_status(&self)->(usize,bool,Option<String>){
        let state=self.shared.state.lock().unwrap_or_else(|e|e.into_inner());
        let count=if archive_idle(&state){state.entries.iter().filter(|e|e.view.archive_delete_ready()).count()}else{0};
        (count,state.archive_deleting,state.archive_notice.clone())
    }
    pub fn delete_archived_sources(&self)->Result<(),&'static str>{
        let mut state=self.shared.state.lock().unwrap_or_else(|e|e.into_inner());
        if !archive_idle(&state){return Err(text::en(Msg::ArchiveQueueBusy));}
        let batch:Vec<_>=state.entries.iter().filter(|e|e.view.archive_delete_ready()).map(|e|Arc::clone(&e.view)).collect();
        if batch.is_empty(){return Err(text::en(Msg::ArchiveNothingToDelete));}
        state.archive_deleting=true;
        state.archive_notice=Some(text::en(Msg::ArchiveDeleting).into());
        state.archive_pending=Some(batch);
        self.shared.ready.notify_all();
        Ok(())
    }
    pub fn confirm_warning(&self,id:u32,ffprobe:PathBuf)->Result<(),&'static str>{
        let mut state=self.shared.state.lock().unwrap_or_else(|e|e.into_inner());
        if state.closing||state.clearing||state.archive_deleting{return Err(text::en(Msg::ArchiveQueueBusy));}
        // A terminal view can become visible just before its encoder returns.
        // Never review that row while its encoder still owns it.
        if state.active.iter().any(|(active,_)|*active==id){return Err(text::en(Msg::ReviewConflict));}
        let job=state.entries.iter().find(|e|e.view.id==id&&e.view.warning_replace_ready())
            .map(|e|Arc::clone(&e.view)).ok_or(text::en(Msg::ReviewUnavailable))?;
        if state.entries.iter().any(|e|state.active.iter().any(|(id,_)|*id==e.view.id)&&e.view.settings.is_some_and(|s|s.same_name()))||(!state.active.is_empty()&&job.output.as_ref().is_some_and(|p|p.parent()!=job.source.parent())){
            return Err(text::en(Msg::ArchiveQueueBusy));
        }
        state.archive_deleting=true;
        state.archive_notice=Some(text::en(Msg::ReviewReplacing).into());
        state.warning_pending.push_back((job,ffprobe));
        self.shared.ready.notify_all();
        Ok(())
    }
    pub fn warning_batch_count(&self)->usize{
        let state=self.shared.state.lock().unwrap_or_else(|e|e.into_inner());
        if state.closing||state.clearing||state.archive_deleting{return 0;}
        state.entries.iter().filter(|e|e.view.warning_replace_ready()&&!state.active.iter().any(|(id,_)|*id==e.view.id)).count()
    }
    pub fn confirm_warning_batch(&self,expected:usize,ffprobe:PathBuf)->Result<(),&'static str>{
        let mut state=self.shared.state.lock().unwrap_or_else(|e|e.into_inner());
        if state.closing||state.clearing||state.archive_deleting{return Err(text::en(Msg::ArchiveQueueBusy));}
        let pending:VecDeque<_>=state.entries.iter().filter(|e|e.view.warning_replace_ready()&&!state.active.iter().any(|(id,_)|*id==e.view.id))
            .map(|e|(Arc::clone(&e.view),ffprobe.clone())).collect();
        if pending.is_empty()||pending.len()!=expected{return Err(text::en(Msg::ReviewBatchChanged));}
        state.review_batch=Some((pending.len(),0,0));
        state.warning_pending=pending;
        state.archive_deleting=true;
        state.archive_notice=Some(message!(ReviewBatchProgress,0,expected));
        self.shared.ready.notify_all();
        Ok(())
    }
    pub fn log_error(&self) -> Option<String> {
        self.shared.state.lock().unwrap_or_else(|e|e.into_inner()).log_error.clone()
    }

    /// Reset only a terminal row. A fresh ID and cancel token prevent a
    /// delayed update from the previous attempt from contaminating the new one.
    pub fn reset(&self, id: u32) -> Result<(), &'static str> {
        let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.archive_deleting{return Err(text::en(Msg::ArchiveDeleting));}
        if state.closing || state.clearing {
            return Err(text::en(Msg::QueueUnavailable));
        }
        let index = state.entries.iter().position(|e| e.view.id == id && e.view.phase.finished())
            .ok_or(text::en(Msg::ResetFinished))?;
        if state.entries[index].view.source_deleted{return Err(text::en(Msg::ArchiveDeleted));}
        let next = state.next.checked_add(1).ok_or(text::en(Msg::IdExhausted))?;
        let source = state.entries[index].view.source.clone();
        let mut job = Job::waiting(next, &source);
        job.paths = state.entries[index].view.paths.clone();
        state.next = next;
        state.entries[index] = Entry {
            view: Arc::new(job),
            cancel: Arc::new(AtomicBool::new(false)),
        };
        self.shared.size_ready.notify_one();
        Ok(())
    }

    pub fn clear_finished(&self) {
        let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        if !state.clearing&&!state.archive_deleting {
            state.entries.retain(|entry| !entry.view.phase.finished());
        }
    }

    /// Stop all work without blocking the UI. The active worker clears the
    /// queue only after the encoder has exited and its cleanup has returned.
    pub fn clear_all(&self) {
        let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.archive_deleting{return;}
        cancel_matching(&mut state,0);
        if state.active.is_empty() && state.entries.iter().all(|entry| entry.view.phase.finished()) {
            state.entries.clear();
            state.clearing = false;
        } else {
            state.clearing = true;
        }
    }

    pub fn is_clearing(&self) -> bool {
        self.shared.state.lock().unwrap_or_else(|e| e.into_inner()).clearing
    }

    /// Called after the window closes. Running subprocesses are cancelled and
    /// reaped and any publication already committed is allowed to finish.
    pub fn shutdown(self) { let _=self.shutdown_snapshot(); }

    /// Snapshot after workers finish cancellation/publication, not before.
    pub fn shutdown_snapshot(self) -> Vec<Arc<Job>> {
        {
            let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
            state.closing = true;
            cancel_matching(&mut state,0);
            self.shared.ready.notify_all();
            self.shared.size_ready.notify_one();
        }
        // Do not join a metadata call that may be blocked by an offline UNC
        // share. The detached reader owns only Shared and exits on closing.
        let _ = self.worker.join();
        if let Some(reviewer)=self.reviewer {let _=reviewer.join();}
        // The preview worker is detached, so explicitly close the sender.
        // Drain the bounded session log queue after all encoders have exited.
        self.shared.state.lock().unwrap_or_else(|e|e.into_inner()).log_sender.take();
        if let Some(logger)=self.logger { let _=logger.join(); }
        let state=self.shared.state.lock().unwrap_or_else(|e|e.into_inner());
        if state.clearing{Vec::new()}else{state.entries.iter().map(|e|Arc::clone(&e.view)).collect()}
    }

    /// Restored entries are review-only terminal rows, with fresh identities.
    /// No filesystem probe or encoder runs and no deletion receipt is restored.
    pub fn restore_review(&self,raw:&[u8])->io::Result<usize>{
        let jobs=review::decode(raw)?;
        let mut state=self.shared.state.lock().unwrap_or_else(|e|e.into_inner());
        if state.closing||state.clearing||state.archive_deleting||state.entries.len()+jobs.len()>CAPACITY{
            return Err(io::Error::other("Cannot restore review queue"));
        }
        let count=jobs.len();
        state.next.checked_add(count as u32).ok_or_else(||io::Error::other("Review ID exhaustion"))?;
        for mut job in jobs{
            state.next+=1;
            job.id=state.next;
            state.entries.push(Entry{view:Arc::new(job),cancel:Arc::new(AtomicBool::new(false))});
        }
        Ok(count)
    }
}

/// Versioned JSON review snapshot; never serializes source-deletion credentials.
pub fn review_snapshot(jobs:&[Arc<Job>])->io::Result<String>{review::encode(jobs)}
mod review;
mod manual_review;

fn read_source_metadata(shared: &Shared, root: Option<&Path>) {
    loop {
        let (view, cancel) = {
            let mut state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if state.closing { return; }
                if let Some(entry) = state.entries.iter().find(|e| e.view.source_size_pending || e.view.source_meta_pending) {
                    break (Arc::clone(&entry.view), Arc::clone(&entry.cancel));
                }
                state = shared.size_ready.wait(state).unwrap_or_else(|e| e.into_inner());
            }
        };
        let update = Updates { shared, id: view.id, split_frame:false };
        let bytes = fs::metadata(&view.source).ok().filter(|m| m.is_file()).map(|m| m.len());
        let pending = update.modify(|job| {
            if job.source_size_pending {
                job.source_bytes = bytes;
                job.source_size_pending = false;
            }
            job.source_meta_pending
        }).unwrap_or(false);
        if !pending { continue; }
        // Presentation only. A single metadata worker never holds the queue
        // lock during FFprobe; Start does not wait for it. Production retains
        // its fresh authoritative source probe and overrides this preview.
        let result = if cancel.load(Ordering::Acquire) || root.is_none() || bytes.is_none() {
            None
        } else {
            let root = root.expect("checked preview root");
            Some(match view.paths.resolve_tools(root) {
                Some((_, probe)) => crate::media::probe(&probe, &view.source, &cancel)
                    .map_err(|e| e.to_string()),
                None => Err(message!(MissingTool,view.paths.tools.as_deref().unwrap_or(&root.join("tools")).display())),
            })
        };
        let (info, video, error) = match result {
            Some(Ok(info)) => (Some(text::media_summary(&info)), text::video_summary(&info), None),
            Some(Err(e)) => (None, None, Some(message!(SourceMetadata,e))),
            None => (None, None, None),
        };
        update.modify(|job| {
            if job.source_meta_pending {
                job.source_meta_pending = false;
                job.source_info = info;
                job.source_video = video;
                job.source_meta_error = error;
            }
        });
    }
}

fn enqueue_log(state: &mut State, job: Arc<Job>) {
    if let Some(sender)=&state.log_sender {
        if let Err(error)=sender.try_send(job) {
            state.log_error=Some(message!(LogFailed,error));
        }
    }
}
fn cancel_matching(state: &mut State, id: u32) {
    // Only the UI-cancelled, never-started jobs finish here; the encoder
    // worker publishes the terminal records for started jobs.
    let mut terminal=Vec::new();
    for entry in &mut state.entries {
        if id==0 || entry.view.id==id {
            let was_pending=matches!(entry.view.phase,Phase::Waiting|Phase::Ready);
            cancel_entry(entry);
            if was_pending && entry.view.phase==Phase::Cancelled {terminal.push(Arc::clone(&entry.view));}
        }
    }
    for job in terminal {enqueue_log(state,job);}
}

fn cancel_entry(entry: &mut Entry) {
    let phase = entry.view.phase;
    if phase.finished() || phase == Phase::Cancelling {
        return;
    }
    entry.cancel.store(true, Ordering::Release);
    let view = Arc::make_mut(&mut entry.view);
    view.source_meta_pending = false;
    if matches!(phase, Phase::Waiting | Phase::Ready) {
        view.phase = Phase::Cancelled;
        view.detail.push(text::en(Msg::CancelBefore).into());
    } else {
        view.phase = Phase::Cancelling;
        view.eta_seconds=None;
    }
}

struct Updates<'a> {
    shared: &'a Shared,
    id: u32,
    split_frame: bool,
}

impl Updates<'_> {
    fn modify<T>(&self, update: impl FnOnce(&mut Job) -> T) -> Option<T> {
        let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        state
            .entries
            .iter_mut()
            .find(|entry| entry.view.id == self.id)
            .map(|entry| update(Arc::make_mut(&mut entry.view)))
    }
}

fn output_key(source: &Path) -> String {
    source.file_stem().unwrap_or_default().to_string_lossy().to_lowercase()
}

fn archive_idle(state:&State)->bool{
    !state.closing&&!state.clearing&&!state.archive_deleting&&state.active.is_empty()&&
        state.entries.iter().all(|e|e.view.phase.finished())
}
fn delete_archive_batch(shared:&Shared,batch:Vec<Arc<Job>>){
    let (mut deleted,mut failed)=(0,0);
    for job in batch{
        if shared.state.lock().unwrap_or_else(|e|e.into_inner()).closing{break;}
        let result=match (job.archive_receipt,job.output.as_deref()){
            (Some(receipt),Some(output))=>crate::archive::remove_checked(&job.source,output,receipt),
            _=>Err(io::Error::other("Missing validated archive receipt")),
        };
        let mut state=shared.state.lock().unwrap_or_else(|e|e.into_inner());
        if let Some(entry)=state.entries.iter_mut().find(|e|e.view.id==job.id){
            let view=Arc::make_mut(&mut entry.view);
            match result{
                Ok(())=>{deleted+=1;view.source_deleted=true;view.archive_delete_error=None;note(view,text::en(Msg::ArchiveDeleted).into());}
                Err(e)=>{failed+=1;let msg=message!(ArchiveDeleteFailed,e);view.archive_delete_error=Some(msg.clone());note(view,msg);}
            }
            let record=Arc::clone(&entry.view);
            enqueue_log(&mut state,record);
        }
    }
    let mut state=shared.state.lock().unwrap_or_else(|e|e.into_inner());
    state.archive_deleting=false;
    state.archive_notice=Some(message!(ArchiveDeleteSummary,deleted,failed));
    shared.ready.notify_all();
}
// Separate from the two encoder workers. No queue mutex is held during
// probing, conflict discovery or the file transaction. While a review is
// outstanding, structural operations and NEW dispatches are held; active
// encoders still report progress, finish and release their slots normally.
fn review_work(shared:&Shared,mut replace:impl FnMut(&Shared,Arc<Job>,&Path)){
    loop{
        let (job,ffprobe)={
            let mut state=shared.state.lock().unwrap_or_else(|e|e.into_inner());
            loop{
                if state.closing{return;}
                if state.review_batch.is_none()||state.active.is_empty(){
                    if let Some(pair)=state.warning_pending.pop_front(){state.review_inflight=true;break pair;}
                }
                state=shared.ready.wait(state).unwrap_or_else(|e|e.into_inner());
            }
        };
        let outcome=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||replace(shared,Arc::clone(&job),&ffprobe)));
        if outcome.is_err(){
            let mut state=shared.state.lock().unwrap_or_else(|e|e.into_inner());
            let warning=message!(ReviewReplaceFailed,text::en(Msg::WorkerStopped));
            if let Some(entry)=state.entries.iter_mut().find(|e|e.view.id==job.id){
                let view=Arc::make_mut(&mut entry.view);
                view.transfer=None;view.transfer_started=None;view.archive_delete_error=Some(warning.clone());note(view,warning.clone());
                let record=Arc::clone(&entry.view);enqueue_log(&mut state,record);
            }
            state.archive_notice=Some(warning);
        }
        let mut state=shared.state.lock().unwrap_or_else(|e|e.into_inner());
        state.review_inflight=false;
        if let Some((total,done,failed))=state.review_batch{
            let success=state.entries.iter().any(|e|e.view.id==job.id&&e.view.manual_confirmed());
            let done=done+1;let failed=failed+usize::from(!success);
            if state.warning_pending.is_empty(){
                state.review_batch=None;
                state.archive_notice=Some(message!(ReviewBatchDone,done-failed,failed,total-done));
            }else{
                state.review_batch=Some((total,done,failed));
                state.archive_notice=Some(message!(ReviewBatchProgress,done,total));
            }
        }
        state.archive_deleting=!state.warning_pending.is_empty();
        shared.ready.notify_all();
    }
}
fn work(shared: &Shared, mut run: impl FnMut(&Job, &AtomicBool, &Updates<'_>)) {
    loop {
        let (job, cancel, split_frame, exclusive) = {
            let mut state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if state.closing {
                    return;
                }
                if let Some(batch)=state.archive_pending.take(){
                    drop(state);delete_archive_batch(shared,batch);
                    state=shared.state.lock().unwrap_or_else(|e|e.into_inner());
                    continue;
                }
                if let Some(index) = state.entries.iter().position(|e| {
                    !state.archive_deleting && state.can_dispatch() && e.view.phase == Phase::Ready && !state.active.iter()
                        .any(|(_, name)| *name == output_key(&e.view.source))
                }) {
                    let replacing=state.entries[index].view.settings.is_some_and(|s|s.same_name());
                    if replacing&&!state.active.is_empty(){
                        state=shared.ready.wait(state).unwrap_or_else(|e|e.into_inner());
                        continue;
                    }
                    let split_frame=state.parallelism>=2&&(replacing||state.split_frame());
                    let exclusive=replacing||split_frame;
                    let entry = &mut state.entries[index];
                    Arc::make_mut(&mut entry.view).phase = Phase::Inspecting;
                    let pair = (Arc::clone(&entry.view), Arc::clone(&entry.cancel));
                    state.active.push((pair.0.id, output_key(&pair.0.source)));
                    state.active_exclusive=exclusive;
                    break (pair.0,pair.1,split_frame,exclusive);
                }
                state = shared.ready.wait(state).unwrap_or_else(|e| e.into_inner());
            }
        };
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            run(&job, &cancel, &Updates { shared, id: job.id, split_frame });
        }));
        let mut state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
        state.active.retain(|(id, _)| *id != job.id);
        if exclusive{state.active_exclusive=false;}
        if result.is_err() {
            state.closing = true;
            for entry in &mut state.entries {
                if entry.view.id == job.id {
                    let view = Arc::make_mut(&mut entry.view);
                    view.phase = Phase::Failed;
                    view.transfer=None;view.transfer_started=None;
                    view.failure = Some(text::en(Msg::WorkerStopped).into());
                } else {
                    cancel_entry(entry);
                }
            }
            shared.size_ready.notify_one();
        }
        if state.clearing && state.active.is_empty() {
            state.entries.clear();
            state.clearing = false;
        }
        shared.ready.notify_all();
        if result.is_err() { return; }
    }
}

fn note(job: &mut Job, detail: String) {
    let detail: String = detail
        .chars()
        .filter(|c| !c.is_control())
        .take(400)
        .collect();
    if job.detail.last() != Some(&detail) {
        if job.detail.len() == 24 {
            job.detail.remove(0);
        }
        job.detail.push(detail);
    }
}

fn observe(job: &mut Job, event: Event<'_>) {
    if job.phase == Phase::Cancelling {
        return;
    }
    match event {
        Event::NvencOptions{caps,enabled} => if enabled {
            if caps.is_none(){note(job,text::en(Msg::NvencUnknown).into());}
            if let Some(settings)=job.settings {
                let profile=settings.policy.nvenc.for_codec(settings.codec);
                note(job,message!(NvencEffective,pipeline::nvenc_quality(caps,profile).join(" "),
                    if profile.limit_enabled==1 {format!("{} Mbps",profile.limit_mbps)}else{text::en(Msg::Disabled).into()}));
            }
        },
        Event::VideoPipeline{route,cuda,nvdec_supported,filter} => {
            job.video_acceleration=VideoAcceleration::for_route(route,nvdec_supported);
            let label=if !cuda {Msg::CpuFilters}else{match nvdec_supported {
                Some(true)=>Msg::CudaPipeline,Some(false)=>Msg::HybridCudaPipeline,None=>Msg::UnknownCudaPipeline,
            }};
            note(job,message!(VideoPipeline,text::en(label),filter));
        }
        Event::Source(source) => {
            job.source_info = Some(text::media_summary(source));
            job.source_video = text::video_summary(source);
            job.source_meta_pending = false;
            job.source_meta_error = None;
            if let Some(settings)=job.settings.filter(|s|s.target()==Target::Archive||s.normal_same_name()){
                let reason=if settings.normal_same_name(){
                    Ok(crate::archive::unsupported_tracks(source).next().map(|_|text::en(Msg::ArchiveExtraStreams)))
                }else{crate::archive::skip_reason(source,settings.max_long_edge(),settings.frame_limit())};
                match reason{
                    Ok(None)=>{
                        for stream in source.streams.iter().filter(|s|crate::archive::is_rtp_hint(s)){
                            note(job,message!(ArchiveIgnoreHint,crate::archive::track_description(stream)));
                        }
                        for stream in source.streams.iter().filter(|s|crate::archive::is_timecode(source,s)){
                            note(job,message!(ArchiveIgnoreTimecode,crate::archive::track_description(stream)));
                        }
                    }
                    Ok(Some(reason)) if reason==text::en(Msg::ArchiveExtraStreams)=>{
                        let mut blocked=crate::archive::unsupported_tracks(source);
                        if let Some(first)=blocked.next(){
                            let summary=crate::archive::track_description(first);
                            job.archive_skip_detail=Some(summary.clone());
                            note(job,message!(ArchiveBlockedTrack,summary));
                        }
                        for stream in blocked{
                            note(job,message!(ArchiveBlockedTrack,crate::archive::track_description(stream)));
                        }
                    }
                    _=>{}
                }
            }
        }
        Event::Plan(plan) => {
            if let Some(settings)=job.settings {
                let p=settings.policy;
                note(job,message!(RecoveryPolicy,text::en(if p.skip_recoverable_errors{Msg::Enabled}else{Msg::Disabled})));
                if plan.archive{note(job,text::en(Msg::ArchivePlan).into());}
                else{note(job,message!(CompressionPolicy,p.video_budget_percent,p.peak_percent,p.vbv_percent,p.retry_limit_minutes,text::en(if p.allow_bpp_downscale {Msg::Enabled} else {Msg::Disabled})));}
            }
            job.target_info = Some(text::target_summary(plan));
            if plan.low_bpp {note(job,text::en(Msg::LowBpp).into());}
            if plan.adaptive_downscale {note(job,text::en(Msg::AdaptiveScale).into());}
        }
        Event::Decision(decision) => {
            job.phase = Phase::Preflight;
            job.progress_percent = None;
            if job.selection != Some(decision.selection) {
                match decision.selection {
                    Selection::DefaultHardware(route) => {
                        job.encoder = Some(route.encoder(job.settings.expect("started job").codec));
                    }
                    Selection::SoftwareFallback(reason) => {
                        job.encoder =
                            Some(crate::decision::Route::Software.encoder(job.settings.expect("started job").codec));
                        note(job, message!(SoftwareFallback, format!("{reason:?}")));
                    }
                    Selection::NoRoute => {
                        job.encoder = None;
                        for candidate in &decision.candidates {
                            note(
                                job,
                                message!(RouteReason, candidate.encoder, format!("{:?}", candidate.reasons)),
                            );
                        }
                        note(
                            job,
                            message!(NoCompatible, format!("{:?}", decision.constraints)),
                        );
                    }
                }
                job.selection = Some(decision.selection);
            }
        }
        Event::Preflight {
            route,
            result,
            detail,
            ..
        } => {
            job.encoder = Some(route.encoder(job.settings.expect("started job").codec));
            if result != crate::decision::CheckResult::Compatible {
                note(job, message!(Preflight, job.encoder.unwrap(), detail));
            }
        }
        Event::Encoding { route, video_bps } => {
            note(job,message!(AttemptRate,job.retries+1,format!("{:.0}",video_bps as f64/1000.0)));
            job.phase = Phase::Encoding;
            job.encoder = Some(route.encoder(job.settings.expect("started job").codec));
            job.progress_percent = Some(0);
            job.speed=None;
            job.eta_seconds=None;
        }
        Event::Destination(path)=>job.destination=Some(path.to_path_buf()),
        Event::Diagnostic(detail)=>note(job,detail.to_owned()),
        Event::Retained(path)=>{
            job.retained_outputs.push(path.to_path_buf());
            if let Ok(stamp)=crate::archive::stamp(path){job.retained_stamps.push((path.to_path_buf(),stamp));}
        },
        Event::Returning => {
            job.phase=Phase::Validating;
            job.returning=true;job.repairing=false;
            job.progress_percent=None;job.eta_seconds=None;
            note(job,text::en(Msg::ReturningOutput).into());
        }
        Event::Transfer(progress) => {
            job.phase=Phase::Validating;
            job.returning=true;job.repairing=false;
            job.transfer_started.get_or_insert_with(Instant::now);
            job.transfer=Some(progress);
            job.progress_percent=None;job.eta_seconds=None;
        }
        Event::TransferFinished(elapsed)=>{
            job.transfer=None;job.transfer_started=None;
            note(job,message!(TransferElapsed,format!("{:.1}",elapsed.as_secs_f64())));
        }
        Event::Repairing => {
            job.phase=Phase::Validating;
            job.repairing=true;
            job.progress_percent=None;
            job.eta_seconds=None;
            note(job,text::en(Msg::RepairingOutput).into());
        }
        Event::Validating => {
            job.repairing=false;
            job.phase = Phase::Validating;
            job.progress_percent = None;
            job.eta_seconds=None;
        }
        Event::RecoverableDiagnostic(detail)=>{
            // Retain the first diagnostic even across capacity retries.
            if job.recovery_diagnostic.is_none(){job.recovery_diagnostic=Some(detail.to_owned());}
            note(job,text::en(Msg::RecoveryDiagnostic).into());
        }
        Event::RouteFailed { route, detail } => {
            job.encoder_error = Some(detail.to_owned());
            note(job, message!(EncoderFailed, route.encoder(job.settings.expect("started job").codec)));
        }
        Event::OversizeAccepted{measured,limit,minutes} => {
            note(job,message!(OversizeAccepted,minutes,measured,limit,format!("{:.2}",(measured-limit) as f64*100.0/limit as f64)));
        }
        Event::Oversize {
            measured,
            next_video_bps,
        } => {
            job.phase = Phase::Retrying;
            job.progress_percent = None;
            job.eta_seconds=None;
            if next_video_bps.is_some() {
                job.retries += 1;
            }
            note(
                job,
                message!(Oversize, measured, format!("{next_video_bps:?}")),
            );
        }
    }
}

// Naming uses the settings frozen at Start, not the actual encoded size.
fn output_directory(root:&Path,source:&Path,settings:Settings,paths:&Paths)->Result<PathBuf,pipeline::Error>{
    if settings.target()==Target::Archive {
        match settings.archive_directory{
            ArchiveDirectory::Source=>return source.parent().map(Path::to_path_buf).ok_or(pipeline::Error::InvalidDestination),
            ArchiveDirectory::Custom=>return paths.output.clone().ok_or(pipeline::Error::InvalidDestination),
            ArchiveDirectory::Global=>{}
        }
    }
    if paths.output_source{return source.parent().map(Path::to_path_buf).ok_or(pipeline::Error::InvalidDestination);}
    Ok(paths.output.clone().unwrap_or_else(||root.join("output")))
}
fn output_path(dir: &Path, source: &Path, settings: Settings) -> PathBuf {
    let ext=if settings.target()==Target::Archive{crate::archive::extension(source,None)}else{"MP4"};
    if settings.same_name(){
        if source.extension().and_then(|e|e.to_str()).is_some_and(|e|e.eq_ignore_ascii_case(ext)){
            return dir.join(source.file_name().expect("checked on admission"));
        }
        let mut name=source.file_stem().expect("checked on admission").to_os_string();
        name.push(format!(".{ext}"));
        return dir.join(name);
    }
    let mut name = source.file_stem().expect("checked on admission").to_os_string();
    let target = match settings.target() {
        Target::Bytes(bytes) => format!("{}M", bytes / 1_048_576),
        Target::Percent(percent) => format!("{percent}%"),
        Target::Archive => "ARCHIVE".into(),
    };
    let codec = settings.codec().label();
    let fps=settings.frame_limit().fps().map_or_else(String::new,|n|format!("_{n}fps"));
    name.push(format!("_{target}_{codec}_{}{fps}.{ext}", settings.max_long_edge()));
    dir.join(name)
}

fn encode(
    root: &Path,
    detector: &mut Detector,
    job: &Job,
    cancel: &AtomicBool,
    update: &Updates<'_>,
) {
    let result = (|| {
        if cancel.load(Ordering::Acquire) {
            return Err(pipeline::Error::Cancelled);
        }
        // Re-read only filesystem metadata, not media contents. A queued file
        // may have changed since its background size was displayed.
        let meta = fs::metadata(&job.source).map_err(pipeline::Error::Io)?;
        if !meta.is_file() || meta.len() == 0 {
            return Err(pipeline::Error::UnsupportedMedia(text::en(Msg::SourceEmpty)));
        }
        if cancel.load(Ordering::Acquire) {
            return Err(pipeline::Error::Cancelled);
        }
        let source_bytes = meta.len();
        let settings = job.settings.expect("started job");
        let archive=settings.target()==Target::Archive;
        let limit = settings.limit_bytes(source_bytes);
        update.modify(|job| {
            job.source_bytes = Some(source_bytes);
            job.source_size_pending = false;
            job.target_bytes = if archive{None}else{Some(limit)};
        });
        if !archive && source_bytes <= limit {
            // Size is the primary goal, regardless of requested codec/edge.
            // Do not create a duplicate or invoke FFmpeg.
            return Ok(None);
        }
        if limit == 0 {
            return Err(pipeline::Error::UnsupportedMedia(text::en(Msg::ZeroLimit)));
        }
        let dir = output_directory(root,&job.source,settings,&job.paths)?;
        fs::create_dir_all(&dir).map_err(|e| {
            pipeline::Error::Io(io::Error::new(
                e.kind(),
                message!(MakeOutput, dir.display(), e),
            ))
        })?;
        let destination = output_path(&dir, &job.source, settings);
        update.modify(|job| job.destination = Some(destination.clone()));
        // Skip existing targets before launching any media or encoder process.
        // The pipeline also protects against a destination created concurrently.
        if !archive && !(settings.same_name()&&crate::archive::same_path(&job.source,&destination)){match fs::symlink_metadata(&destination) {
            Ok(_) => return Err(pipeline::Error::DestinationExists),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(pipeline::Error::Io(e)),
        }}
        let (ffmpeg,ffprobe) = job.paths.resolve_tools(root).ok_or_else(|| {
            let dir = job.paths.tools.clone().unwrap_or_else(||root.join("tools"));
            pipeline::Error::Io(io::Error::new(io::ErrorKind::NotFound,
                message!(MissingTool, dir.display())))
        })?;
        let request = EncodeRequest {
                source: &job.source,
                destination: &destination,
                ffmpeg: &ffmpeg,
                ffprobe: &ffprobe,
                limit_bytes: limit,
                codec: job.settings.expect("started job").codec,
                max_long_edge: settings.max_long_edge,
                frame_limit: settings.frame_limit,
                policy: settings.policy,
                timeout: Duration::from_secs(86_400),
        };
        let observer = |event: Event<'_>| { update.modify(|job| observe(job, event)); };
        let report = |percent,speed,eta| { update.modify(|job| {
            if job.phase == Phase::Encoding { job.progress_percent = Some(percent);job.speed=Some(speed);job.eta_seconds=eta; }
        }); };
        let publication=pipeline::encode_queued_with_progress(&request,detector,cancel,observer,Some(&report),archive,settings.same_name(),update.split_frame)?;
        // One metadata-only read of the saved container, never a frame scan.
        // This is presentation only and cannot turn a saved output into failure.
        match crate::media::probe(&ffprobe, &publication.path, cancel) {
            Ok(info) => { update.modify(|job| job.output_info = Some(text::media_summary(&info))); }
            Err(error) => { update.modify(|job| note(job, message!(OutputMetadata,error))); }
        }
        Ok(Some(publication))
    })();
    if let Some(mut completed) = update.modify(|current| current.clone()) {
        let job = &mut completed;
        job.progress_percent = None;
        job.repairing=false;job.returning=false;job.transfer=None;job.transfer_started=None;
        job.speed=None;
        job.eta_seconds=None;
        match result {
            Ok(None) => {
                if cancel.load(Ordering::Acquire) {
                    job.phase = Phase::Cancelled;
                    note(job, text::en(Msg::CancelDuring).into());
                } else {
                    job.phase = Phase::Skipped;
                    job.skip_reason = Some(text::en(Msg::SourceWithin));
                    note(job, text::en(Msg::SourceRetained).into());
                }
            }
            Ok(Some(out)) => {
                job.phase = Phase::Published;
                job.recovered_errors=out.recovered_errors;
                if job.recovered_errors{note(job,text::en(Msg::RecoverySaved).into());}
                job.archive_receipt=out.archive_receipt;
                job.review_receipt=out.review_receipt;
                job.source_deleted=out.archive_original_deleted||out.archive_original_replaced;
                job.archive_delete_error=out.archive_warning;
                if job.source_deleted{note(job,text::en(Msg::ArchiveSameNameDone).into());}
                if let Some(warning)=job.archive_delete_error.clone(){note(job,warning);}
                if job.settings.is_some_and(|s|s.target()==Target::Archive)&&job.archive_receipt.is_none()&&!job.recovered_errors&&!job.source_deleted&&job.archive_delete_error.is_none(){note(job,text::en(Msg::ArchiveNoReceipt).into());}
                job.output = Some(out.path);
                job.bytes = Some(out.bytes);
                job.elapsed = Some(out.elapsed);
                job.selection = Some(out.selection);
                job.encoder = Some(out.route.encoder(job.settings.expect("started job").codec));
            }
            Err(pipeline::Error::ArchiveSkipped(reason))=>{
                job.phase=if cancel.load(Ordering::Acquire){Phase::Cancelled}else{Phase::Skipped};
                if job.phase==Phase::Skipped{job.skip_reason=Some(reason);note(job,text::en(Msg::SourceRetained).into());}
            }
            Err(pipeline::Error::DestinationExists) => {
                if !job.retained_outputs.is_empty(){
                    job.phase=Phase::Failed;
                    job.failure=Some(text::en(Msg::Exists).into());
                    note(job,text::en(Msg::ExistsRetained).into());
                }else if cancel.load(Ordering::Acquire) {
                    job.phase = Phase::Cancelled;
                    note(job, text::en(Msg::CancelDuring).into());
                } else {
                    job.phase = Phase::Skipped;
                    job.skip_reason = Some(text::en(Msg::Exists));
                    note(job, text::en(Msg::ExistsRetained).into());
                }
            }
            Err(pipeline::Error::Cancelled) => {
                job.phase = Phase::Cancelled;
                note(job, text::en(Msg::CancelDuring).into());
            }
            Err(error) => {
                job.phase = Phase::Failed;
                let detail = match error {
                    pipeline::Error::Process(detail) => {
                        if let Some(previous)=job.encoder_error.as_mut(){
                            if *previous!=detail{previous.push_str("\n");previous.push_str(&detail);}
                        }else{job.encoder_error=Some(detail);}
                        text::en(Msg::ProcessFailed).into()
                    }
                    pipeline::Error::HardwareRouteUnavailable => text::en(Msg::HardwareUnavailable).into(),
                    pipeline::Error::Io(error)
                        if error.kind() == io::ErrorKind::PermissionDenied =>
                    {
                        message!(AccessDenied,error)
                    }
                    other => text::pipeline_error(other),
                };
                job.failure = Some(detail.clone());
                note(job, detail);
            }
        }
        let mut state=update.shared.state.lock().unwrap_or_else(|e|e.into_inner());
        if let Some(entry)=state.entries.iter_mut().find(|e|e.view.id==update.id) {
            let job=Arc::make_mut(&mut entry.view);
            // Preserve preview information that arrived during finalization.
            completed.source_bytes = job.source_bytes;
            completed.source_size_pending = job.source_size_pending;
            completed.source_meta_pending = job.source_meta_pending;
            completed.source_info = job.source_info.clone();
            completed.source_video = job.source_video.clone();
            completed.source_meta_error = job.source_meta_error.clone();
            *job = completed;
            let record=Arc::clone(&entry.view);
            enqueue_log(&mut state,record);
        }
    }
}

const LOG_RETENTION:usize=30;

// Only recognize names generated by dotOrcA, including its legacy per-job logs.
fn log_timestamp(name:&str)->Option<u128>{
    let stem=name.strip_suffix(".log")?;
    let parts:Vec<_>=stem.split('-').collect();
    match parts.as_slice(){
        ["session",stamp,pid] if pid.parse::<u32>().is_ok()=>stamp.parse().ok(),
        [stamp,pid,id] if pid.parse::<u32>().is_ok() && id.parse::<u32>().is_ok()=>stamp.parse().ok(),
        _=>None,
    }
}
fn prune_logs(dir:&Path,current:&Path)->io::Result<()> {
    let mut old=Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry=entry?;
        if !entry.file_type()?.is_file() || entry.path()==current {continue;}
        if let Some(stamp)=entry.file_name().to_str().and_then(log_timestamp) {old.push((stamp,entry.path()));}
    }
    old.sort_unstable();
    let excess=old.len().saturating_sub(LOG_RETENTION-1);
    for (_,path) in old.into_iter().take(excess) {
        if let Err(e)=fs::remove_file(path) {
            if e.kind()!=io::ErrorKind::NotFound {return Err(e);}
        }
    }
    Ok(())
}
fn open_session_log(root:&Path)->io::Result<(fs::File,Option<io::Error>)> {
    let directory=root.join("logs");
    fs::create_dir_all(&directory)?;
    let timestamp=SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
    let path=directory.join(format!("session-{timestamp:039}-{}.log",std::process::id()));
    let mut options=fs::File::options();
    options.write(true).create_new(true);
    #[cfg(windows)] {
        use std::os::windows::fs::OpenOptionsExt;
        // Permit readers, but not deletion of another live session's log.
        options.share_mode(1);
    }
    let file=options.open(&path)?;
    let prune_error=prune_logs(&directory,&path).err();
    Ok((file,prune_error))
}
fn report_log_error(shared:&Shared, error:impl std::fmt::Display) {
    shared.state.lock().unwrap_or_else(|e|e.into_inner()).log_error=Some(message!(LogFailed,error));
}
fn session_log_worker(root:&Path,rx:mpsc::Receiver<Arc<Job>>,shared:&Shared) {
    let mut file=None;
    while let Ok(job)=rx.recv() {
        if file.is_none() {
            match open_session_log(root) {
                Ok((opened,prune_error))=>{
                    if let Some(e)=prune_error {report_log_error(shared,e);}
                    file=Some(opened);
                }
                Err(e)=>{report_log_error(shared,e);continue;}
            }
        }
        if let Some(file)=file.as_mut() {
            // One writer, complete task blocks. IDs remain stable even for
            // identical filenames or a reset; the GUI uses those same records
            // in memory rather than parsing disk on each redraw.
            let result=writeln!(file,"===== TASK {} =====\n{:#?}\n===== END TASK {} =====\n",job.id,job,job.id)
                .and_then(|_|file.flush());
            if let Err(e)=result {report_log_error(shared,e);}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::{mpsc, Mutex},
        time::Instant,
    };

    #[test]
    fn archive_track_diagnostics_follow_admission_policy(){
        let raw=serde_json::json!({"format":{"duration":"60","size":"60000000"},"streams":[
            {"index":0,"codec_type":"video","codec_name":"h264","width":1920,"height":1080,"avg_frame_rate":"30/1","bit_rate":"5991303","pix_fmt":"yuv420p"},
            {"index":1,"codec_type":"audio","codec_name":"aac","channels":2},
            {"index":2,"codec_type":"data","codec_tag_string":"rtp "},
            {"index":3,"codec_type":"data","codec_tag_string":"rtp "}
        ]});
        let source=crate::media::parse("test.mp4".into(),raw.to_string().as_bytes()).unwrap();
        let mut job=Job::waiting(1,Path::new("test.mp4"));
        job.settings=Some(Settings::archive(1920).unwrap());
        observe(&mut job,Event::Source(&source));
        assert_eq!(job.detail.iter().filter(|s|s.starts_with("Archive: ignoring RTP hint track")).count(),2);
        assert!(job.archive_skip_detail.is_none());
        let mut raw=raw;raw["streams"][3]["codec_tag_string"]=serde_json::json!("tmcd");
        let source=crate::media::parse("test.mp4".into(),raw.to_string().as_bytes()).unwrap();
        let mut job=Job::waiting(2,Path::new("test.mp4"));
        job.settings=Some(Settings::archive(1920).unwrap());
        observe(&mut job,Event::Source(&source));
        assert_eq!(job.archive_skip_detail.as_deref(),Some("#3 data/unknown [tag=\"tmcd\"]"));
        assert_eq!(job.detail.len(),1);
        assert!(job.detail[0].starts_with("Archive: unsupported track"));
    }

    #[test]
    fn video_acceleration_follows_per_job_route_and_reset() {
        use crate::decision::Route;
        let mut a=Job::waiting(1,Path::new("one.mp4"));
        let mut b=Job::waiting(2,Path::new("two.mp4"));
        assert_eq!(a.video_acceleration,VideoAcceleration::Unknown);
        observe(&mut a,Event::VideoPipeline{route:Route::Nvenc,cuda:true,nvdec_supported:Some(true),filter:"scale_cuda"});
        observe(&mut b,Event::VideoPipeline{route:Route::Nvenc,cuda:true,nvdec_supported:Some(false),filter:"hwupload_cuda,scale_cuda"});
        assert_eq!(a.video_acceleration,VideoAcceleration::FullGpu);
        assert_eq!(b.video_acceleration,VideoAcceleration::Mixed);
        for (route,caps,expected) in [
            (Route::Nvenc,None,VideoAcceleration::FullGpu),
            (Route::Qsv,None,VideoAcceleration::Mixed),
            (Route::Amf,None,VideoAcceleration::Mixed),
            (Route::Software,None,VideoAcceleration::Cpu),
        ] {
            observe(&mut a,Event::VideoPipeline{route,cuda:route==Route::Nvenc,nvdec_supported:caps,filter:"fixture"});
            assert_eq!(a.video_acceleration,expected);
            assert_eq!(b.video_acceleration,VideoAcceleration::Mixed);
        }
        assert_eq!(Job::waiting(3,&a.source).video_acceleration,VideoAcceleration::Unknown);
    }

    #[test]
    fn session_log_retains_thirty_and_separates_task_ids() {
        let root=std::env::temp_dir().join(format!("orca-session-log-{}",std::process::id()));
        let _=fs::remove_dir_all(&root);
        let dir=root.join("logs");
        fs::create_dir_all(&dir).unwrap();
        for n in 1..=35 {fs::write(dir.join(format!("session-{n:039}-1.log")),b"old").unwrap();}
        fs::write(dir.join("unrelated.log"),b"keep").unwrap();
        let queue=Queue::portable(root.clone()).unwrap();
        let path=root.join("小K 的鹅腿坟场 & (黑洞) ^ % !.avi");
        let id=queue.add(&path).unwrap();
        queue.cancel(id);
        queue.reset(id).unwrap();
        let next=queue.snapshot()[0].id;
        queue.cancel(next);
        queue.clear_finished();
        queue.shutdown();
        let own:Vec<_>=fs::read_dir(&dir).unwrap().map(|e|e.unwrap().path()).filter(|p|p.file_name().unwrap().to_str().and_then(log_timestamp).is_some()).collect();
        assert_eq!(own.len(),30);
        let latest=own.iter().max_by_key(|p|log_timestamp(p.file_name().unwrap().to_str().unwrap())).unwrap();
        let content=fs::read_to_string(latest).unwrap();
        assert_eq!(content.matches(&format!("===== TASK {id} =====")).count(),1);
        assert_eq!(content.matches(&format!("===== TASK {next} =====")).count(),1);
        assert!(content.contains("Cancelled") && dir.join("unrelated.log").is_file());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn tool_pair_requires_both_and_an_absolute_directory() {
        let root = std::env::temp_dir().join(format!("orca-tool-pair-{}",std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let paths = Paths { tools: Some(root.clone()), ..Paths::default() };
        fs::write(root.join(format!("ffmpeg{}",std::env::consts::EXE_SUFFIX)),b"test").unwrap();
        assert!(paths.resolve_tools(&root).is_none());
        fs::write(root.join(format!("ffprobe{}",std::env::consts::EXE_SUFFIX)),b"test").unwrap();
        assert!(paths.resolve_tools(&root).is_some());
        assert!(tool_pair(Path::new("tools")).is_none());
        let auto=Paths::default();
        let portable=root.join("portable");
        assert_eq!(auto.resolve_tools_in(&portable,[root.clone()]),tool_pair(&root));
        let bundled=portable.join("tools");
        fs::create_dir_all(&bundled).unwrap();
        for name in ["ffmpeg","ffprobe"] {
            fs::write(bundled.join(format!("{name}{}",std::env::consts::EXE_SUFFIX)),b"test").unwrap();
        }
        assert_eq!(auto.resolve_tools_in(&portable,[root.clone()]),tool_pair(&bundled));
        assert_eq!(paths.resolve_tools_in(&portable,[bundled]),tool_pair(&root));
        fs::remove_dir_all(root).unwrap();
    }

    fn settings() -> Settings {
        Settings::new(1, Codec::H264, 256).unwrap()
    }

    fn await_finished(queue: &Queue) -> Vec<Arc<Job>> {
        let deadline = Instant::now() + Duration::from_secs(90);
        loop {
            let jobs = queue.snapshot();
            if jobs.iter().all(|job| job.phase.finished()) {
                return jobs;
            }
            assert!(Instant::now() < deadline, "{jobs:?}");
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn confirm_warning_admission_allows_active_queue_but_not_owned_row(){
        let (started,rx)=mpsc::channel();
        let (release,wait)=mpsc::channel();
        let queue=Queue::spawn(move|shared|work(shared,|job,_,update|{
            started.send(job.id).unwrap();
            wait.recv_timeout(Duration::from_secs(10)).unwrap();
            update.modify(|j|j.phase=Phase::Cancelled);
        })).unwrap();
        let root=std::env::temp_dir();
        let path=root.join(format!("orca-missing-review-{}.mp4",std::process::id()));
        let id=queue.add(&path).unwrap();
        {
            let mut state=queue.shared.state.lock().unwrap();
            let j=Arc::make_mut(&mut state.entries[0].view);
            j.phase=Phase::Published;j.settings=Some(Settings::archive(1920).unwrap());
            j.recovered_errors=true;j.source_bytes=Some(100);j.bytes=Some(50);
            j.source_size_pending=false;j.source_meta_pending=false;
            j.output=Some(path.with_file_name(format!("orca-missing-review-{}_WARN.mp4",std::process::id())));
            state.active.push((id,"review".into()));
        }
        assert_eq!(queue.confirm_warning(id,root.join("ffprobe")),Err(text::en(Msg::ReviewConflict)));
        {
            let mut state=queue.shared.state.lock().unwrap();
            state.active.clear();
        }
        let active=queue.add(&root.join("other-review-test.mp4")).unwrap();
        queue.start(settings()).unwrap();
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(),active);
        assert_eq!(queue.confirm_warning(id,root.join("ffprobe")),Ok(()));
        let deadline=Instant::now()+Duration::from_secs(5);
        while queue.archive_delete_status().1{
            assert!(Instant::now()<deadline);
            thread::sleep(Duration::from_millis(5));
        }
        let rows=queue.snapshot();
        assert!(rows[0].warning_replace_ready()&&rows[0].archive_delete_error.is_some());
        assert_eq!(rows[1].phase,Phase::Inspecting);
        assert!(!rows[0].source_deleted);
        assert_eq!(queue.delete_archived_sources(),Err(text::en(Msg::ArchiveQueueBusy)));
        release.send(()).unwrap();
        queue.shutdown();
    }

    #[test]
    fn review_runs_while_both_encoders_active_and_holds_new_dispatch(){
        let shared=Arc::new(Shared::default());
        let root=std::env::temp_dir();
        let mut warning=Job::waiting(1,&root.join("warning.mp4"));
        warning.phase=Phase::Published;warning.recovered_errors=true;
        warning.settings=Some(Settings::archive(1920).unwrap());
        warning.source_bytes=Some(100);warning.bytes=Some(50);
        warning.output=Some(root.join("warning_WARN.mp4"));
        {
            let mut state=shared.state.lock().unwrap();
            state.parallelism=2;
            for job in [warning,Job::waiting(2,&root.join("a.mp4")),Job::waiting(3,&root.join("b.mp4")),Job::waiting(4,&root.join("c.mp4"))]{
                state.entries.push(Entry{view:Arc::new(job),cancel:Arc::new(AtomicBool::new(false))});
            }
            for e in &mut state.entries[1..]{let j=Arc::make_mut(&mut e.view);j.phase=Phase::Ready;j.settings=Some(settings());}
        }
        thread::scope(|scope|{
            let (start_tx,start_rx)=mpsc::channel();
            let (release_tx,release_rx)=mpsc::channel::<()>();
            let release_rx=Arc::new(Mutex::new(release_rx));
            // On a failing assertion, wake all scoped workers so the test
            // reports a failure rather than hanging at scope exit.
            struct StopReviewTest<'a>(&'a Shared);
            impl Drop for StopReviewTest<'_>{
                fn drop(&mut self){
                    let mut state=self.0.state.lock().unwrap_or_else(|e|e.into_inner());
                    state.closing=true;self.0.ready.notify_all();
                }
            }
            let _stop=StopReviewTest(&shared);
            for _ in 0..2{
                let tx=start_tx.clone();let rx=Arc::clone(&release_rx);let shared=&shared;
                scope.spawn(move||work(shared,|job,_,update|{
                    tx.send(job.id).unwrap();
                    if job.id!=4{rx.lock().unwrap().recv_timeout(Duration::from_secs(5)).unwrap();}
                    update.modify(|j|j.phase=Phase::Published);
                }));
            }
            let mut ids=[start_rx.recv_timeout(Duration::from_secs(5)).unwrap(),start_rx.recv_timeout(Duration::from_secs(5)).unwrap()];
            ids.sort();assert_eq!(ids,[2,3]);
            let (review_tx,review_rx)=mpsc::channel();
            let (done_tx,done_rx)=mpsc::channel();
            let shared_ref=&shared;
            scope.spawn(move||review_work(shared_ref,|shared,job,_|{
                review_tx.send(job.id).unwrap();
                done_rx.recv_timeout(Duration::from_secs(5)).unwrap();
                let _=shared;
            }));
            {
                let mut state=shared.state.lock().unwrap();
                state.archive_deleting=true;
                let pending=Arc::clone(&state.entries[0].view);state.warning_pending.push_back((pending,root.join("ffprobe")));
                shared.ready.notify_all();
            }
            assert_eq!(review_rx.recv_timeout(Duration::from_secs(5)).unwrap(),1);
            release_tx.send(()).unwrap();release_tx.send(()).unwrap();
            let deadline=Instant::now()+Duration::from_secs(5);
            loop{
                let state=shared.state.lock().unwrap();
                if state.active.is_empty(){assert_eq!(state.entries[3].view.phase,Phase::Ready);break;}
                drop(state);assert!(Instant::now()<deadline);thread::sleep(Duration::from_millis(5));
            }
            done_tx.send(()).unwrap();
            assert_eq!(start_rx.recv_timeout(Duration::from_secs(5)).unwrap(),4);
            let mut state=shared.state.lock().unwrap();state.closing=true;shared.ready.notify_all();
        });
    }

    #[test]
    fn parallel_limit_drains_active_jobs_and_reserves_split_frame_exclusively(){
        let (tx,rx)=mpsc::channel();
        let (release,wait):(Vec<_>,Vec<_>)=(0..5).map(|_|mpsc::channel::<()>()).unzip();
        let waits:Vec<_>=wait.into_iter().map(Mutex::new).collect();
        let queue=Queue::spawn(move|shared|{
            shared.state.lock().unwrap().parallelism=2;
            thread::scope(|scope|{
                for _ in 0..2{
                    let tx=tx.clone();let waits=&waits;
                    scope.spawn(move||work(shared,|job,_,update|{
                        tx.send((job.id,update.split_frame)).unwrap();
                        waits[(job.id-1) as usize].lock().unwrap().recv_timeout(Duration::from_secs(10)).unwrap();
                        update.modify(|j|j.phase=Phase::Published);
                    }));
                }
            });
        }).unwrap();
        let root=std::env::temp_dir();
        for i in 0..5{queue.add(&root.join(format!("orca-parallel-{i}.mp4"))).unwrap();}
        queue.start(settings()).unwrap();
        let timeout=Duration::from_secs(5);
        let mut first=[rx.recv_timeout(timeout).unwrap(),rx.recv_timeout(timeout).unwrap()];
        first.sort();assert_eq!(first,[(1,false),(2,false)]);
        queue.set_parallel_limit(ParallelJobs::One);
        assert_eq!(queue.snapshot_status().2,1);
        release[0].send(()).unwrap();
        assert!(rx.recv_timeout(Duration::from_millis(150)).is_err());
        release[1].send(()).unwrap();
        assert_eq!(rx.recv_timeout(timeout).unwrap(),(3,true));
        queue.set_parallel_limit(ParallelJobs::Two);
        assert!(rx.recv_timeout(Duration::from_millis(150)).is_err());
        release[2].send(()).unwrap();
        let mut last=[rx.recv_timeout(timeout).unwrap(),rx.recv_timeout(timeout).unwrap()];
        last.sort();assert_eq!(last,[(4,false),(5,false)]);
        release[3].send(()).unwrap();release[4].send(()).unwrap();
        queue.shutdown();
    }

    #[test]
    fn batch_review_drains_active_then_processes_each_warning_in_order(){
        let shared=Arc::new(Shared::default());
        let root=std::env::temp_dir();
        {
            let mut state=shared.state.lock().unwrap();
            for id in 1..=3{
                let mut j=Job::waiting(id,&root.join(format!("batch-{id}.mp4")));
                j.phase=Phase::Published;j.settings=Some(Settings::archive(1920).unwrap());
                j.recovered_errors=true;j.source_bytes=Some(100);j.bytes=Some(50);
                j.output=Some(root.join(format!("batch-{id}_WARN.mp4")));
                state.entries.push(Entry{view:Arc::new(j),cancel:Arc::new(AtomicBool::new(false))});
            }
            state.active.push((4,"active".into()));
            state.warning_pending=state.entries.iter().map(|e|(Arc::clone(&e.view),root.join("ffprobe"))).collect();
            state.review_batch=Some((3,0,0));state.archive_deleting=true;
        }
        let (tx,rx)=mpsc::channel();
        let (release,wait)=mpsc::channel();
        let worker=Arc::clone(&shared);
        let handle=thread::spawn(move||review_work(&worker,|shared,job,_|{
            tx.send(job.id).unwrap();wait.recv_timeout(Duration::from_secs(5)).unwrap();
            let mut state=shared.state.lock().unwrap();
            if job.id!=2{Arc::make_mut(&mut state.entries[(job.id-1) as usize].view).manual_confirmed=true;}
        }));
        assert!(rx.recv_timeout(Duration::from_millis(150)).is_err());
        {let mut state=shared.state.lock().unwrap();state.active.clear();shared.ready.notify_all();}
        for id in 1..=3{
            assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(),id);
            assert!(shared.state.lock().unwrap().archive_deleting);
            assert!(rx.recv_timeout(Duration::from_millis(80)).is_err());
            release.send(()).unwrap();
        }
        let deadline=Instant::now()+Duration::from_secs(5);
        loop{
            let mut state=shared.state.lock().unwrap();
            if !state.archive_deleting{
                assert_eq!(state.archive_notice.as_deref(),Some(message!(ReviewBatchDone,2,1,0).as_str()));
                state.closing=true;shared.ready.notify_all();break;
            }
            drop(state);assert!(Instant::now()<deadline);thread::sleep(Duration::from_millis(5));
        }
        handle.join().unwrap();
    }

    #[test]
    fn replacement_ignores_parallel_limit_and_holds_slot_until_worker_returns(){
        let (tx,rx)=mpsc::channel();
        let (release,wait):(Vec<_>,Vec<_>)=(0..4).map(|_|mpsc::channel::<()>()).unzip();
        let waits:Vec<_>=wait.into_iter().map(Mutex::new).collect();
        let queue=Queue::spawn(move|shared|{
            shared.state.lock().unwrap().parallelism=2;
            thread::scope(|scope|{
                for _ in 0..2{
                    let tx=tx.clone();let waits=&waits;
                    scope.spawn(move||work(shared,|job,_,update|{
                        tx.send((job.id,update.split_frame)).unwrap();
                        waits[(job.id-1) as usize].lock().unwrap().recv_timeout(Duration::from_secs(10)).unwrap();
                        update.modify(|j|j.phase=Phase::Published);
                    }));
                }
            });
        }).unwrap();
        let root=std::env::temp_dir();
        for n in 0..2{queue.add(&root.join(format!("replacement-ordinary-{n}.mp4"))).unwrap();}
        queue.start(settings()).unwrap();
        let timeout=Duration::from_secs(5);
        let mut first=[rx.recv_timeout(timeout).unwrap(),rx.recv_timeout(timeout).unwrap()];
        first.sort();assert_eq!(first,[(1,false),(2,false)]);
        for n in 0..2{queue.add(&root.join(format!("replacement-exclusive-{n}.mp4"))).unwrap();}
        queue.start(settings().with_normal_same_name(true)).unwrap();
        release[0].send(()).unwrap();
        assert!(rx.recv_timeout(Duration::from_millis(150)).is_err());
        release[1].send(()).unwrap();
        assert_eq!(rx.recv_timeout(timeout).unwrap(),(3,true));
        assert_eq!(queue.snapshot_status().2,1);
        assert!(rx.recv_timeout(Duration::from_millis(150)).is_err());
        release[2].send(()).unwrap();
        assert_eq!(rx.recv_timeout(timeout).unwrap(),(4,true));
        release[3].send(()).unwrap();queue.shutdown();
    }

    #[test]
    fn parallel_limit_never_exceeds_physical_slots(){
        let mut state=State{parallelism:1,..State::default()};
        assert_eq!(state.slots(),1);assert!(!state.split_frame());
        state.parallel_limit=ParallelJobs::One;
        assert_eq!(state.slots(),1);assert!(!state.split_frame());
        assert!(ParallelJobs::from_count(0).is_none());
        assert!(ParallelJobs::from_count(3).is_none());
    }

    #[test]
    fn two_workers_cancel_and_clear_only_after_both_return() {
        let (tx, rx) = mpsc::channel();
        let (release_a, wait_a) = mpsc::channel();
        let (release_b, wait_b) = mpsc::channel();
        let waits = [Mutex::new(wait_a), Mutex::new(wait_b)];
        let queue = Queue::spawn(move |shared| {
            shared.state.lock().unwrap().parallelism=2;
            thread::scope(|scope| {
                for (i, wait) in waits.iter().enumerate() {
                    let tx = tx.clone();
                    scope.spawn(move || work(shared, |job, cancel, update| {
                        tx.send((i, job.id)).unwrap();
                        wait.lock().unwrap().recv_timeout(Duration::from_secs(10)).unwrap();
                        assert!(cancel.load(Ordering::Acquire));
                        update.modify(|job| job.phase = Phase::Cancelled);
                    }));
                }
            });
        }).unwrap();
        let root = std::env::temp_dir();
        let a = queue.add(&root.join("a.mp4")).unwrap();
        let b = queue.add(&root.join("b.mp4")).unwrap();
        let duplicate = queue.add(&root.join("a.mkv")).unwrap();
        queue.start(settings()).unwrap();
        let mut ids = [rx.recv_timeout(Duration::from_secs(5)).unwrap().1,
                       rx.recv_timeout(Duration::from_secs(5)).unwrap().1];
        ids.sort();
        assert_eq!(ids, [a, b]);
        assert_eq!(queue.snapshot().iter().find(|j| j.id == duplicate).unwrap().phase, Phase::Ready);
        queue.clear_all();
        release_a.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !queue.snapshot().iter().any(|j| j.id != duplicate && j.phase == Phase::Cancelled) {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }
        assert!(queue.is_clearing());
        assert_eq!(queue.snapshot().len(), 3);
        release_b.send(()).unwrap();
        while queue.is_clearing() {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }
        assert!(queue.snapshot().is_empty());
        queue.shutdown();
    }

    #[test]
    fn reset_requeues_terminal_jobs_with_fresh_identity_and_settings() {
        let queue = Queue::spawn(|shared| work(shared, |_, _, _| unreachable!())).unwrap();
        let source = std::env::temp_dir().join("小K 的鹅腿坟场 & (黑洞) ^ % !.avi");
        for phase in [Phase::Published, Phase::Failed, Phase::Cancelled, Phase::Skipped] {
            let id = queue.add(&source).unwrap();
            assert!(queue.reset(id).is_err());
            let update = Updates { shared: &queue.shared, id, split_frame:false };
            update.modify(|job| {
                job.phase = phase;
                job.settings = Some(settings());
                job.target_bytes = Some(100);
                job.progress_percent = Some(100);
                job.output = Some(source.clone());
                job.bytes = Some(50);
                job.retries = 2;
                job.failure = Some("old failure".into());
                job.skip_reason = Some("old skip");
                job.archive_skip_detail=Some("old track".into());
                job.encoder_error = Some("old stderr".into());
                job.detail.push("old detail".into());
            });
            queue.reset(id).unwrap();
            let jobs = queue.snapshot();
            let job = &jobs[0];
            assert_ne!(job.id,id);
            assert_eq!(job.source,source);
            assert_eq!(job.phase,Phase::Waiting);
            assert!(job.skip_reason.is_none() && job.archive_skip_detail.is_none() && job.settings.is_none() && job.target_bytes.is_none());
            assert!(job.progress_percent.is_none() && job.output.is_none() && job.bytes.is_none());
            assert!(job.failure.is_none() && job.encoder_error.is_none() && job.detail.is_empty());
            assert_eq!(job.retries,0);
            assert!(update.modify(|_| panic!("stale attempt updated a new row")).is_none());
            queue.cancel(job.id);
            queue.clear_finished();
        }
        queue.shutdown();
    }

    #[test]
    fn archive_output_directory_and_same_name(){
        let root=std::env::temp_dir();
        let source=root.join("library").join("a.b.mp4");
        let global=root.join("global");
        let paths=Paths{output:Some(global.clone()),..Paths::default()};
        let settings=Settings::archive(1920).unwrap();
        assert_eq!(output_directory(&root,&source,settings,&paths).unwrap(),source.parent().unwrap());
        let inherited=settings.with_archive_options(ArchiveDirectory::Global,false);
        assert_eq!(output_directory(&root,&source,inherited,&paths).unwrap(),global);
        assert_eq!(output_directory(&root,&source,inherited,&Paths::default()).unwrap(),root.join("output"));
        let custom=settings.with_archive_options(ArchiveDirectory::Custom,true);
        assert_eq!(output_directory(&root,&source,custom,&paths).unwrap(),global);
        assert!(output_directory(&root,&source,custom,&Paths::default()).is_err());
        assert_eq!(output_path(&global,&source,custom),global.join("a.b.mp4"));
        assert_eq!(output_path(&global,&source.with_extension("mkv"),custom),global.join("a.b.mkv"));
        assert!(output_path(&global,&source,settings).ends_with("a.b_ARCHIVE_AV1_1920.MP4"));
        assert!(output_path(&global,&source.with_extension("avi"),settings).ends_with("a.b_ARCHIVE_AV1_1920.MKV"));
        assert!(output_path(&global,&source.with_extension("mov"),custom).ends_with("a.b.MKV"));
        let ordinary=Settings::new(100,Codec::Av1,1920).unwrap().with_archive_options(ArchiveDirectory::Source,true);
        assert_eq!(output_directory(&root,&source,ordinary,&paths).unwrap(),global);
        assert!(output_path(&global,&source,ordinary).ends_with("a.b_100M_AV1_1920.MP4"));
        let source_paths=Paths{output_source:true,..paths.clone()};
        for target in [ordinary,Settings::percentage(50,Codec::Av1,1920).unwrap(),inherited,settings]{
            assert_eq!(output_directory(&root,&source,target,&source_paths).unwrap(),source.parent().unwrap());
        }
        assert_eq!(output_directory(&root,&source,custom,&source_paths).unwrap(),global);
        assert_eq!(output_directory(&root,&source,ordinary,&Paths::default()).unwrap(),root.join("output"));
        let normal=ordinary.with_normal_same_name(true);
        assert!(normal.same_name()&&normal.normal_same_name()&&!normal.archive_same_name());
        assert_eq!(output_path(&global,&source,normal),global.join("a.b.mp4"));
        assert_eq!(output_path(&global,&source.with_extension("mkv"),normal),global.join("a.b.MP4"));
        assert!(!settings.with_normal_same_name(true).same_name());
        assert!(custom.with_normal_same_name(false).same_name());
    }

    #[test]
    fn parameter_output_names_and_duplicate_skip_without_tools() {
        let root = std::env::temp_dir().join(format!("dotorca-names-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let source = root.join("小K 的鹅腿坟场 & (黑洞) ^ % !.avi");
        fs::File::create(&source).unwrap().set_len(2_000_000).unwrap();
        let pct = Settings::percentage(50, Codec::Hevc, 1920).unwrap();
        let fixed = Settings::new(100, Codec::Av1, 3840).unwrap();
        let dir = root.join("output");
        fs::create_dir(&dir).unwrap();
        let target = output_path(&dir,&source,pct);
        assert_eq!(target.file_name().unwrap().to_str().unwrap(),"小K 的鹅腿坟场 & (黑洞) ^ % !_50%_HEVC_1920.MP4");
        assert!(output_path(&dir,&source,fixed).ends_with("小K 的鹅腿坟场 & (黑洞) ^ % !_100M_AV1_3840.MP4"));
        assert!(output_path(&dir,&source,pct.with_frame_limit(crate::budget::FrameLimit::Fps30)).ends_with("小K 的鹅腿坟场 & (黑洞) ^ % !_50%_HEVC_1920_30fps.MP4"));
        fs::write(&target,b"previous output").unwrap();
        let queue = Queue::portable(root.clone()).unwrap();
        queue.add(&source).unwrap();
        queue.start(pct).unwrap();
        let jobs = await_finished(&queue);
        assert_eq!(jobs[0].phase,Phase::Skipped);
        assert_eq!(jobs[0].skip_reason,Some("Target file already exists"));
        assert_eq!(jobs[0].destination.as_ref(),Some(&target));
        assert!(jobs[0].encoder.is_none() && jobs[0].output.is_none());
        queue.reset(jobs[0].id).unwrap();
        queue.start(pct).unwrap();
        assert_eq!(await_finished(&queue)[0].skip_reason,Some("Target file already exists"));
        assert_eq!(fs::read(&target).unwrap(),b"previous output");
        assert_eq!(fs::read_dir(&dir).unwrap().count(),1);
        queue.shutdown();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn percentage_targets_are_exact_and_bounded() {
        let settings = Settings::percentage(60, Codec::Hevc, 1920).unwrap();
        assert_eq!(settings.limit_bytes(101), 60);
        assert_eq!(settings.limit_bytes(u64::MAX), (u128::from(u64::MAX) * 60 / 100) as u64);
        assert!(Settings::percentage(0, Codec::Hevc, 1920).is_err());
        assert!(Settings::percentage(101, Codec::Hevc, 1920).is_err());
        assert_eq!(Settings::percentage(100, Codec::Hevc, 1920).unwrap().limit_bytes(u64::MAX), u64::MAX);
    }

    #[test]
    fn already_small_files_skip_without_tools_or_outputs() {
        let root = std::env::temp_dir().join(format!("dotorca-skip-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let path = root.join("小K 的鹅腿坟场 & (黑洞) ^ % !.avi");
        let equal = root.join("equal.mp4");
        let big = root.join("big.mp4");
        fs::write(&path, [0u8; 100]).unwrap();
        fs::File::create(&equal).unwrap().set_len(1_048_576).unwrap();
        fs::File::create(&big).unwrap().set_len(1_048_577).unwrap();
        let queue = Queue::portable(root.clone()).unwrap();
        for p in [&path, &equal, &big] { queue.add(p).unwrap(); }
        queue.start(settings()).unwrap();
        let jobs = await_finished(&queue);
        assert_eq!(jobs[0].phase, Phase::Skipped);
        assert_eq!(jobs[1].phase, Phase::Skipped);
        assert_eq!(jobs[2].phase, Phase::Failed); // no encoding tools
        assert!(jobs[0].output.is_none() && jobs[0].encoder.is_none());
        assert_eq!(jobs[1].target_bytes, Some(1_048_576));
        queue.clear_finished();
        queue.add(&path).unwrap();
        queue.start(Settings::percentage(100, Codec::Hevc, 1920).unwrap()).unwrap();
        assert_eq!(await_finished(&queue)[0].phase, Phase::Skipped);
        queue.clear_finished();
        queue.add(&path).unwrap();
        queue.start(Settings::percentage(50, Codec::Hevc, 1920).unwrap()).unwrap();
        let jobs = await_finished(&queue);
        assert_eq!(jobs[0].target_bytes, Some(50));
        assert_eq!(jobs[0].phase, Phase::Failed);
        assert!(fs::read_dir(root.join("output")).unwrap().next().is_none());
        assert!(!root.join("data").exists());
        queue.shutdown();
        assert_eq!(fs::metadata(&path).unwrap().len(), 100);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn source_sizes_arrive_without_start_and_handle_missing_paths() {
        let root = std::env::temp_dir().join(format!("dotorca-size-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let path = root.join("小K 的鹅腿坟场 & (黑洞) ^ % !.avi");
        fs::write(&path, [0u8; 1234]).unwrap();
        let queue = Queue::spawn(|shared| work(shared, |_, _, _| unreachable!())).unwrap();
        queue.add(&path).unwrap();
        queue.add(&root.join("-missing 🎬.mp4")).unwrap();
        queue.add(&root).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let jobs = queue.snapshot();
            assert!(jobs.iter().all(|j| j.phase == Phase::Waiting));
            if jobs.iter().all(|j| !j.source_size_pending) {
                assert_eq!(jobs[0].source_bytes, Some(1234));
                assert_eq!(jobs[1].source_bytes, None);
                assert_eq!(jobs[2].source_bytes, None);
                break;
            }
            assert!(Instant::now() < deadline, "{jobs:?}");
            thread::sleep(Duration::from_millis(10));
        }
        queue.shutdown();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn retry_and_encoder_error_keep_diagnostic() {
        let queue = Queue::spawn(|shared| work(shared, |_, _, _| unreachable!())).unwrap();
        let id = queue.add(&std::env::temp_dir().join("test.mp4")).unwrap();
        let update = Updates { shared: &queue.shared, id, split_frame:false };
        let error = format!("{}\nactual encoder error", "x".repeat(500));
        update.modify(|job| {
            job.settings = Some(settings());
            job.progress_percent = Some(100);
            observe(job, Event::Oversize { measured: 2000000, next_video_bps: Some(100000) });
            assert_eq!(job.phase, Phase::Retrying);
            assert_eq!(job.progress_percent, None);
            assert_eq!(job.retries, 1);
            observe(job, Event::RouteFailed { route: crate::decision::Route::Software, detail: &error });
            assert_eq!(job.encoder_error.as_deref(), Some(error.as_str()));
        });
        queue.shutdown();
    }

    #[test]
    fn start_snapshots_settings_and_clear_all_waits_for_worker_cleanup() {
        let (started, running) = mpsc::sync_channel(1);
        let (release, resume) = mpsc::sync_channel(1);
        let resume = Mutex::new(resume);
        let queue = Queue::spawn(move |shared| {
            work(shared, |job, cancel, update| {
                started.send(job.settings.unwrap()).unwrap();
                resume.lock().unwrap().recv_timeout(Duration::from_secs(10)).unwrap();
                assert!(cancel.load(Ordering::Acquire));
                update.modify(|job| job.phase = Phase::Cancelled);
            });
        }).unwrap();
        let path = std::env::temp_dir().join("小K 的鹅腿坟场 & (黑洞) ^ % !.avi");
        let first = queue.add(&path).unwrap();
        queue.add(&path).unwrap();
        assert!(queue.snapshot().iter().all(|j| j.settings.is_none()));
        let chosen = Settings::new(30, Codec::Hevc, 1920).unwrap();
        queue.start(chosen).unwrap();
        let actual = running.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(actual.limit_bytes(0) / 1_048_576, 30);
        assert_eq!(actual.codec(), Codec::Hevc);
        assert_eq!(actual.max_long_edge(), 1920);
        let later = queue.add(&path).unwrap();
        assert!(queue.snapshot().iter().find(|j| j.id == later).unwrap().settings.is_none());
        queue.start(settings()).unwrap();
        let jobs = queue.snapshot();
        assert_eq!(jobs[0].settings.unwrap().limit_bytes(0) / 1_048_576, 30);
        assert_eq!(jobs[1].settings.unwrap().limit_bytes(0) / 1_048_576, 30);
        assert_eq!(jobs[2].settings.unwrap().limit_bytes(0) / 1_048_576, 1);
        queue.clear_all();
        assert!(queue.is_clearing());
        let jobs = queue.snapshot();
        assert_eq!(jobs[0].id, first);
        assert_eq!(jobs[0].phase, Phase::Cancelling);
        assert!(jobs[1..].iter().all(|j| j.phase == Phase::Cancelled));
        assert!(queue.add(&path).is_err());
        assert!(queue.start(settings()).is_err());
        release.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while queue.is_clearing() {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }
        assert!(queue.snapshot().is_empty());
        assert!(queue.add(&path).unwrap() > later);
        queue.clear_all();
        assert!(queue.snapshot().is_empty());
        queue.shutdown();
    }

    #[test]
    fn active_worker_does_not_block_snapshot_add_or_cancel() {
        let (started, running) = mpsc::sync_channel(1);
        let (release, resume) = mpsc::sync_channel(1);
        let resume = Mutex::new(resume);
        let queue = Queue::spawn(move |shared| {
            work(shared, |_, cancel, update| {
                started.send(()).unwrap();
                resume
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(10))
                    .unwrap();
                assert!(cancel.load(Ordering::Acquire));
                update.modify(|job| job.phase = Phase::Cancelled);
            });
        })
        .unwrap();
        let source = std::env::temp_dir().join("小K 的鹅腿坟场 & (黑洞) ^ % !.avi");
        let active = queue.add(&source).unwrap();
        queue.start(settings()).unwrap();
        running.recv_timeout(Duration::from_secs(5)).unwrap();
        let snapshot = queue.snapshot();
        let waiting = queue.add(&source).unwrap();
        queue.cancel(waiting);
        queue.cancel(active);
        assert_eq!(snapshot[0].phase, Phase::Inspecting);
        assert_eq!(queue.snapshot()[0].phase, Phase::Cancelling);
        assert_eq!(queue.snapshot()[1].phase, Phase::Cancelled);
        release.send(()).unwrap();
        assert!(await_finished(&queue)
            .iter()
            .all(|j| j.phase == Phase::Cancelled));
        queue.clear_finished();
        assert!(queue.snapshot().is_empty());
        queue.shutdown();
    }

    #[test]
    #[ignore = "S06 CI supplies external FFmpeg and FFprobe"]
    fn production_special_path_batch_queue() {
        let root = std::env::temp_dir().join(format!("dotorca-queue-test-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());
        let tools = root.join("tools");
        fs::create_dir(&tools).unwrap();
        let ffmpeg = tools.join(format!("ffmpeg{}", std::env::consts::EXE_SUFFIX));
        for (key, name) in [
            ("DOTORCA_TEST_FFMPEG", "ffmpeg"),
            ("DOTORCA_TEST_FFPROBE", "ffprobe"),
        ] {
            let original = fs::canonicalize(std::env::var_os(key).unwrap()).unwrap();
            let local = tools.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
            // Linux can return ETXTBSY when a freshly copied executable is
            // still held open by a transient reader. Link the CI fixture
            // instead; Windows still tests the actual portable copied tools.
            #[cfg(unix)]
            std::os::unix::fs::symlink(original, local).unwrap();
            #[cfg(not(unix))]
            fs::copy(original, local).unwrap();
        }
        let source = root.join("小K 的鹅腿坟场 & (黑洞) ^ % !.avi");
        let output = crate::process::run(
            &crate::process::Request::new(&ffmpeg)
                .args([
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "testsrc2=size=320x180:rate=25:duration=2",
                    "-c:v",
                    "rawvideo",
                    "-pix_fmt",
                    "yuv420p",
                    "-f",
                    "avi",
                ])
                .args([source.as_os_str()]),
            &AtomicBool::new(false),
        )
        .unwrap();
        assert!(output.status.success(), "{:?}", output.stderr);
        let queue_root = root.clone();
        let queue = Queue::spawn(move |shared| {
            crate::decision::allow_fixture_fallback();
            let mut detector = Detector::default();
            work(shared, |job, cancel, update| {
                encode(&queue_root, &mut detector, job, cancel, update)
            });
        })
        .unwrap();
        assert!(fs::metadata(&source).unwrap().len() > 1_048_576);
        queue.add(&source).unwrap();
        queue.add(&source).unwrap();
        queue
            .add(&root.join("-missing 🎬.mp4"))
            .unwrap();
        let cancelled = queue.add(&root.join("cancelled.mp4")).unwrap();
        queue.cancel(cancelled);
        queue.start(settings()).unwrap();

        let jobs = await_finished(&queue);
        assert_eq!(jobs[0].phase, Phase::Published, "{:?}", jobs[0]);
        let bytes = jobs[0].bytes.unwrap();
        assert!(bytes > 0 && bytes <= 1_048_576);
        assert_eq!(
            fs::metadata(jobs[0].output.as_ref().unwrap())
                .unwrap()
                .len(),
            bytes
        );
        assert_eq!(jobs[1].phase, Phase::Skipped);
        assert_eq!(jobs[1].skip_reason, Some("Target file already exists"));
        assert!(jobs[1].destination.is_some());
        assert!(jobs[0].source_info.as_deref().unwrap().contains("320 × 180"));
        assert!(jobs[0].target_info.as_deref().unwrap().contains("256 × 144"));
        assert!(jobs[0].output_info.as_deref().unwrap().contains("256 × 144"));
        assert_eq!(jobs[2].phase, Phase::Failed);
        assert_eq!(jobs[3].phase, Phase::Cancelled);
        assert!(source.exists());
        assert!(
            !root.join("data").exists(),
            "{:?}",
            jobs[0]
        );
        queue.clear_all();
        assert!(queue.snapshot().is_empty());
        assert!(source.exists());
        assert!(jobs[0].output.as_ref().unwrap().is_file());
        // Same settings skip; reset and change settings to encode separately.
        let repeat_id = queue.add(&source).unwrap();
        queue.start(settings()).unwrap();
        assert_eq!(await_finished(&queue)[0].phase, Phase::Skipped);
        queue.reset(repeat_id).unwrap();
        let changed = Settings::new(1, Codec::H264, 192).unwrap();
        queue.start(changed).unwrap();
        let repeat = await_finished(&queue);
        assert_eq!(repeat[0].phase, Phase::Published, "{:?}",repeat[0]);
        assert_ne!(repeat[0].output,jobs[0].output);
        assert!(repeat[0].output.as_ref().unwrap().ends_with("小K 的鹅腿坟场 & (黑洞) ^ % !_1M_H264_192.MP4"));
        assert!(repeat[0].target_info.as_deref().unwrap().contains("192 × 108"));
        assert!(jobs[0].output.as_ref().unwrap().is_file());
        queue.clear_finished();
        let percent_source = root.join("percent 🎬.avi");
        fs::copy(&source, &percent_source).unwrap();
        let source_bytes = fs::metadata(&percent_source).unwrap().len();
        queue.add(&percent_source).unwrap();
        queue.start(Settings::percentage(25, Codec::H264, 256).unwrap()).unwrap();
        let percent = await_finished(&queue);
        assert_eq!(percent[0].phase, Phase::Published, "{:?}", percent[0]);
        assert_eq!(percent[0].target_bytes, Some(source_bytes / 4));
        assert!(percent[0].bytes.unwrap() <= source_bytes / 4);
        queue.shutdown();
    }
}
