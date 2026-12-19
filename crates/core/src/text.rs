//! All application-owned UI text. Logs retain canonical English; the view localizes only known messages.
use crate::{budget::{self, Plan}, media::MediaInfo, pipeline};
use std::ffi::CStr;
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Language { #[default] En, Zh }
#[derive(Clone, Copy)]
pub enum Msg { PositiveMiB, PercentRange, InvalidResolution, WorkerStopped, AbsolutePath, WorkerUnavailable, WaitStop, QueueFull, IdExhausted, WaitClear, QueueUnavailable, ResetFinished, CancelBefore, SoftwareFallback, RouteReason, NoCompatible, Preflight, EncoderFailed, Oversize, SourceEmpty, ZeroLimit, MakeOutput, MissingTool, OutputMetadata, CancelDuring, SourceWithin, SourceRetained, Exists, ExistsRetained, ProcessFailed, HardwareUnavailable, AccessDenied, LogFailed, Unknown, UnknownDepth, UnknownFps, UnknownPixel, Bwdif, OriginalCadence, Depth, Fps, TargetSummary, Container, Video, Color, Audio, Subtitle, LocateExe, ExeDirectory, StartQueue, InvalidLength, InvalidUtf8, WholeTarget, InvalidCodec, InvalidMode, QueueSummary, Clearing, Reading, DiagnosticShort, Queued, WaitingWorker, Inspecting, Checking, Encoding, Validating, Retrying, Cancelling, Saved, Skipped, Failed, Cancelled, SourceStatus, SizeUnknown, TargetStatus, MaxStatus, OriginalRetained, SettingsStart, RetryStatus, OutputStatus, ErrorHeader, Failure, SkipDetail, SourceSize, SourcePath, NoSourceMeta, Planned, Destination, SavedOutput, NoOutputMeta, NotAvailable, ConfigError, ConfigRead, NoTimeBase, TimeBaseLarge, EmptyOutput, MissingStreams, MissingFormat, InvalidStream, NotRegular, ProbeLimit, DetectCancelled, AbsoluteFfmpeg, AbsoluteExe, ExeExtension, CancelledLaunch, StdoutPanic, StderrPanic, DiskFull, InvalidDestination, SourceChanged, DynamicHdr, CapacityExceeded, UnsupportedMedia, UnknownDuration, UnsupportedStreams, UnknownGeometry, UnknownChannels, InsufficientCapacity, RateOverflow, NoRoute, IoError, EncodingToolQuery, ProbeError, HardwareNotListed, AdapterAbsent, SuspendedThreads, InitialThread, ThreadOwner, SuspendCount, LowBpp, AdaptiveScale, SpeedStatus, NvencNo10Bit, NvencOptions, NvencUnknown, VideoBrief, SourceMetadata, Progressive, Interlaced, MetadataReading, AttemptRate, VideoPipeline, CudaPipeline, CpuFilters, OversizeAccepted, OversizeSaved, InvalidPolicy, CompressionPolicy, Enabled, Disabled, HybridCudaPipeline, UnknownCudaPipeline, FrameLimit, InvalidFrameLimit, ClipboardImport, ClipboardUnreadable, ClipboardImportError, ArchiveAlreadyAv1, ArchiveLowRate, ArchiveExtraStreams, ArchiveNoGain, ArchiveInvalidOutput, ArchiveNoReceipt, ArchivePlan, ArchiveDeleting, ArchiveQueueBusy, ArchiveNothingToDelete, ArchiveDeleted, ArchiveDeleteFailed, ArchiveDeleteSummary, ArchiveAuto, ArchiveRecovery, ArchiveSameNameDone, ArchiveIgnoreHint, ArchiveBlockedTrack, MediaDuration, VideoDuration, RecoveryPolicy, RecoveryDiagnostic, RecoverySaved, RecoveryInvalidOutput, EtaStatus, ReviewWaiting, ReviewUnavailable, ReviewReplacing, ReviewReplaced, ReviewReplaceFailed, RepairingOutput, NvencEffective, ReviewConflict, ReviewPathConflict, ArchiveIgnoreTimecode, ReturningOutput, ReviewBatchChanged, ReviewBatchProgress, ReviewBatchDone, TransferPreparing, TransferCopying, TransferVerifying, TransferReplacing, TransferElapsed }
const MESSAGES: &[(&str, &str)] = &[
    ("Enter a positive whole number of MiB within range.", "请输入范围内的正整数 MiB。"),
    ("Enter a whole percentage from 1 to 100.", "请输入 1 至 100 的整数百分比。"),
    ("Invalid maximum resolution.", "最大分辨率无效。"),
    ("Queue worker stopped unexpectedly.", "队列工作线程意外停止。"),
    ("Drop an absolute file path.", "请拖入绝对路径的文件。"),
    ("Queue worker is unavailable.", "队列工作线程不可用。"),
    ("Wait for the active task to stop before adding files.", "请等待正在运行的任务停止后再添加文件。"),
    ("Queue is full. Clear finished jobs to add more.", "队列已满，请清除已结束任务后再添加。"),
    ("Queue ID range exhausted.", "队列任务编号已耗尽。"),
    ("Wait for Clear All to finish.", "请等待清空队列完成。"),
    ("Queue unavailable during shutdown or Clear All.", "退出或清空队列期间无法操作队列。"),
    ("Only finished tasks can be reset.", "只能重置已结束的任务。"),
    ("Cancelled before processing.", "处理前已取消。"),
    ("Software fallback: {}", "测试软编码路线：{}"),
    ("Encoder {}: {}", "编码器 {}：{}"),
    ("No compatible route. {}", "没有兼容的编码路线。{}"),
    ("{} preflight: {}", "{} 路线检测：{}"),
    ("{} failed.", "{} 编码失败。"),
    ("Output exceeded limit ({} bytes). Retry bitrate: {}", "成品超出上限（{} 字节）。重试码率：{}"),
    ("Source must be a nonempty file.", "源文件必须是非空文件。"),
    ("Target rounds down to zero bytes.", "目标容量向下取整后为零字节。"),
    ("Cannot create portable output folder {}: {}", "无法创建便携输出目录 {}：{}"),
    ("FFmpeg/FFprobe pair not found in {} (automatic mode also searches PATH)", "未找到 FFmpeg/FFprobe 工具组：{}（自动模式也搜索 PATH）"),
    ("Output metadata unavailable: {}", "无法读取成品媒体信息：{}"),
    ("Cancelled during processing.", "处理过程中已取消。"),
    ("Source already within target capacity", "源文件已满足目标容量"),
    ("Source already within target capacity. Original retained; no output created.", "源文件已满足容量上限，保留原文件，未生成成品。"),
    ("Target file already exists", "目标文件已存在"),
    ("Target file already exists. Existing output retained; no overwrite.", "目标文件已存在，保留现有成品，不覆盖。"),
    ("FFmpeg/process failed", "FFmpeg 或外部进程执行失败"),
    ("No compatible hardware route. See the preflight or encoding failure details.", "没有兼容的硬件编码路线，请查看详情。"),
    ("Access denied. Check portable output write permission and input access: {}", "访问被拒绝，请检查便携输出目录写权限和源文件访问权限：{}"),
    ("Portable log write failed: {}", "写入便携日志失败：{}"),
    ("unknown", "未知"),
    ("unknown depth", "位深未知"),
    ("unknown fps", "帧率未知"),
    ("unknown pixel format", "像素格式未知"),
    ("BWDIF 2× cadence", "BWDIF 2× 反交错"),
    ("Original cadence", "保留原帧率"),
    ("{}-bit", "{} bit"),
    ("{} fps (average)", "{} fps（平均）"),
    ("{} | {} × {} | {} | {} | {} | Video {} kb/s | Audio tracks {}", "{} | {} × {} | {} | {} | {} | 视频 {} kb/s | 音轨数 {}"),
    ("Container: {} | Overall bitrate: {}", "封装：{} | 总码率：{}"),
    ("Video: {} | {} × {} | {} | {} | {} | {} | {} | {}", "视频：{} | {} × {} | {} | {} | {} | {} | {} | {}"),
    ("Color: {} / {} / {} / {} | Field order: {}", "色彩：{} / {} / {} / {} | 场序：{}"),
    ("Audio: {} | {} channels | {} | {} Hz | {}", "音频：{} | {} 声道 | {} | {} Hz | {}"),
    ("Subtitle: {}", "字幕：{}"),
    ("Cannot locate EXE: {}", "无法定位程序：{}"),
    ("EXE directory is unavailable.", "程序目录不可用。"),
    ("Cannot start queue: {}", "无法启动队列：{}"),
    ("Invalid path or capacity field length.", "路径或容量字段长度无效。"),
    ("Invalid UTF-8 in path or capacity field.", "路径或容量字段不是有效的 UTF-8。"),
    ("Enter a whole number for the target.", "请输入整数目标容量。"),
    ("Invalid output codec.", "输出编码格式无效。"),
    ("Invalid capacity mode.", "容量模式无效。"),
    ("{}/{} finished   |   {} slots   |   {} saved   |   {} warnings   |   {} skipped   |   {} failed   |   {} cancelled", "{}/{} 已结束   |   {} 并行   |   {} 已保存   |   {} 警告   |   {} 已跳过   |   {} 失败   |   {} 已取消"),
    ("Stopping and clearing all tasks…", "正在停止并清空全部任务…"),
    ("reading…", "读取中…"),
    ("[Diagnostic shortened in UI; see task log.]", "[界面日志已截短，请查看任务日志。]"),
    ("Queued", "等待开始"),
    ("Waiting for worker", "等待编码线程"),
    ("Inspecting source / hardware", "读取源文件及硬件信息"),
    ("Checking route", "选择编码路线"),
    ("Encoding", "编码中"),
    ("Validating output", "检查成品容量"),
    ("Retrying (capacity)", "容量超限重试"),
    ("Cancelling", "取消中"),
    ("Saved", "已保存"),
    ("Skipped", "已跳过"),
    ("Failed", "失败"),
    ("Cancelled", "已取消"),
    ("Source {}", "源文件 {}"),
    ("size unknown", "容量未知"),
    ("Target ≤ {}", "目标 ≤ {}"),
    ("{} px max", "最大 {} px"),
    ("Original retained", "保留源文件"),
    ("Settings applied on Start", "设置在开始时生效"),
    ("Retries {}", "重试 {} 次"),
    ("Output {} in {} s", "成品 {}，耗时 {} 秒"),
    ("FFmpeg/process diagnostic:", "FFmpeg / 进程原始日志："),
    ("Failure: {}", "失败：{}"),
    ("Skipped: {}", "跳过：{}"),
    ("Source size: {}", "源文件大小：{}"),
    ("Source: {}", "源文件：{}"),
    ("Source media metadata not available.", "源文件媒体信息暂不可用。"),
    ("Planned output: {}", "计划输出：{}"),
    ("Destination: {}", "目标文件：{}"),
    ("Saved output: {}", "已保存：{}"),
    ("Actual output metadata unavailable.", "成品媒体信息暂不可用。"),
    ("Not available yet.", "暂不可用。"),
    ("Cannot save UI settings: {}", "无法保存界面设置：{}"),
    ("Cannot read UI settings: {}", "无法读取界面设置：{}"),
    ("missing stream time base", "缺少视频流时间基准"),
    ("video time base exceeds MP4 timescale", "视频时间基准超出 MP4 范围"),
    ("FFmpeg produced an empty file", "FFmpeg 生成了空文件"),
    ("missing streams", "媒体缺少流信息"),
    ("missing format", "媒体缺少封装信息"),
    ("invalid stream", "媒体流信息无效"),
    ("not a regular file", "不是普通文件"),
    ("ffprobe JSON exceeded capture limit", "ffprobe JSON 超出捕获上限"),
    ("hardware detection cancelled", "硬件检测已取消"),
    ("absolute ffmpeg path required", "FFmpeg 必须使用绝对路径"),
    ("absolute executable path required", "外部程序必须使用绝对路径"),
    ("Windows executable must have .exe extension; batch files are prohibited", "Windows 外部程序必须为 EXE，不允许批处理文件"),
    ("cancelled before launch", "启动进程前已取消"),
    ("stdout reader panicked", "标准输出读取线程异常"),
    ("stderr reader panicked", "标准错误读取线程异常"),
    ("Not enough disk space.", "磁盘空间不足。"),
    ("Invalid MP4 destination.", "MP4 目标文件路径无效。"),
    ("Source file changed during processing.", "处理期间源文件发生变化。"),
    ("Unsupported dynamic HDR metadata.", "不支持此动态 HDR 元数据。"),
    ("Output capacity exceeded: {} bytes (limit {} bytes).", "成品超出容量限制：{} 字节（上限 {} 字节）。"),
    ("Unsupported media: {}", "不支持的媒体：{}"),
    ("Unknown media duration.", "媒体时长未知。"),
    ("No supported video stream.", "没有可用的视频流。"),
    ("Invalid or unknown video dimensions.", "视频尺寸未知或无效。"),
    ("Unknown audio channel count.", "音频声道数未知。"),
    ("Target capacity is insufficient.", "目标容量过小。"),
    ("Bitrate calculation exceeds supported range.", "码率计算超出有效范围。"),
    ("No compatible encoding route.", "没有兼容的编码路线。"),
    ("I/O error: {}", "文件或系统 I/O 错误：{}"),
    ("Tool query {}: {}: {}", "外部工具查询 {}：{}：{}"),
    ("ffprobe {}: {}: {}", "ffprobe {}：{}：{}"),
    ("encoder not compiled into this ffmpeg", "此 FFmpeg 未编译对应编码器"),
    ("matching PCI display adapter not present", "未找到匹配的 PCI 显示适配器"),
    ("multiple threads in suspended process", "挂起进程中存在多个线程"),
    ("initial thread not found", "未找到初始线程"),
    ("initial thread owner mismatch", "初始线程所属进程不符"),
    ("unexpected suspend count", "进程挂起计数异常"),
    ("Low video bitrate for the output geometry; visible quality loss is possible.", "视频码率相对输出分辨率偏低，画质可能明显下降。"),
    ("Long-video adaptive resolution applied.", "已启用长视频自适应降分辨率。"),
    ("Speed {}x", "编码速度 {}×"),
    ("NVENC does not support the requested 10-bit encoding.", "NVENC 不支持所请求的 10-bit 编码。"),
    ("NVENC: B-frames {} | B-reference {} | Lookahead {} | Temporal AQ {}", "NVENC：B 帧 {} | B 帧参考 {} | Lookahead {} | Temporal AQ {}"),
    ("NVENC capabilities unknown; optional B-frames, Lookahead and Temporal AQ disabled.", "NVENC 能力查询结果未知，已禁用可选 B 帧、Lookahead 和 Temporal AQ。"),
    ("Video source: {} | {} × {} | {} | {} | {} | {} | {}", "源视频：{} | {} × {} | {} | {} | {} | {} | {}"),
    ("Source metadata unavailable: {}", "无法读取源文件媒体信息：{}"),
    ("progressive", "逐行"),
    ("interlaced", "隔行"),
    ("Reading source media metadata…", "正在读取源文件媒体信息…"),
    ("Encoding attempt {}: video {} kb/s", "第 {} 次编码：视频码率 {} kb/s"),
    ("Video pipeline: {} | {}", "视频处理路线：{} | {}"),
    ("NVDEC → CUDA → NVENC", "NVDEC → CUDA → NVENC"),
    ("CPU video filters", "CPU 视频滤镜"),
    ("Source exceeds {} minutes: no retry; saved {} bytes (target {} bytes, +{}%).", "片长超过 {} 分钟：不重试，已保存 {} 字节（目标 {} 字节，超出 {}%）。"),
    ("Over target +{}% (no retry)", "超出目标 {}%（未重试）"),
    ("Invalid compression policy.", "压缩策略参数无效。"),
    ("Compression policy: video budget {}% | peak {}% | VBV {}% | retry cutoff {} min | BPP downscale {}", "压缩策略：视频预算 {}% | 峰值 {}% | VBV {}% | 重试阈值 {} 分钟 | BPP 自动降档 {}"),
    ("Enabled", "启用"),
    ("Disabled", "禁用"),
    ("NVDEC unsupported: CPU decode → CUDA upload and filters → NVENC", "NVDEC 不支持源格式：CPU 解码 → CUDA 上传及滤镜 → NVENC"),
    ("NVDEC capability unknown: attempting NVDEC → CUDA → NVENC", "NVDEC 能力未知：尝试 NVDEC → CUDA → NVENC"),
    ("Drop-only {} fps target", "仅降帧，目标 {} fps"),
    ("Invalid maximum frame rate.", "最大帧率无效。"),
    ("Clipboard: {} added, {} invalid, {} rejected", "剪贴板：导入 {} 个，无效 {} 个，未入队 {} 个"),
    ("Unable to read clipboard text (unavailable, invalid or too large).", "无法读取剪贴板文本（不可用、无效或过大）。"),
    ("Clipboard: {} added, {} invalid, {} rejected | {}", "剪贴板：导入 {} 个，无效 {} 个，未入队 {} 个 | {}"),
    ("Source is already AV1", "源视频已经是 AV1"),
    ("Source video bitrate is at or below target AV1 bitrate (BPP 0.04)", "源视频码率不超过目标 AV1 码率（BPP 0.04）"),
    ("Skipped: additional streams cannot be safely retained", "跳过：无法安全保留额外轨道"),
    ("Output was not smaller; original retained", "成品未缩小，保留原文件"),
    ("Archive output metadata validation failed", "存档成品元数据验证失败"),
    ("Original deletion unavailable: file identity could not be verified", "无法验证文件身份，不允许删除原文件"),
    ("Archive: AV1 NVENC VBR, one encode attempt, BPP 0.04", "存档：AV1 NVENC VBR，BPP 0.04，不重试"),
    ("Deleting verified archive originals", "正在删除已验证的存档原文件"),
    ("Finish the entire queue before deleting originals", "请在整个队列结束后删除原文件"),
    ("No verified archive originals to delete", "没有可删除的已验证存档原文件"),
    ("Original deleted", "原文件已删除"),
    ("Original deletion failed: {}", "原文件删除失败：{}"),
    ("Originals deleted: {}; failed: {}", "已删除原文件：{} 个；失败：{} 个"),
    ("Auto (BPP 0.04)", "自动（BPP 0.04）"),
    ("Original retained in recovery folder: {} | {}", "原文件保存在恢复目录：{} | {}"),
    ("Replacement output published in source directory", "替换成品已发布到源目录"),
    ("Archive: ignoring RTP hint track {}", "存档：忽略 RTP 提示轨 {}"),
    ("Archive: unsupported track {}", "存档：不支持的额外轨道 {}"),
    ("Duration: {}", "时长：{}"),
    ("Video duration: {}", "视频轨时长：{}"),
    ("Skip recoverable errors: {}", "跳过所有可忽略的错误：{}"),
    ("FFmpeg reported recoverable errors; checking output", "FFmpeg 报告错误，继续检查成品"),
    ("Saved with warnings (_WARN); original retained", "完成（有警告，_WARN）；保留原文件"),
    ("Recovered output failed duration or track validation", "容错成品时长或轨道校验失败"),
    ("ETA ~{}", "ETA ~{}"),
    ("Awaiting manual review","等待人工验收"),
    ("No eligible warning replacement or FFprobe unavailable","没有符合替换条件的警告成品，或 FFprobe 不可用"),
    ("Validating and replacing reviewed output...","正在校验并替换人工验收成品…"),
    ("Manual review accepted; original replaced","人工验收通过，已替换源文件"),
    ("Manual replacement failed: {}","人工替换失败：{}"),
    ("Lossless remux in progress","正在无损重封装"),
    ("NVENC effective arguments: {} | VBR bitrate ceiling: {}", "NVENC 实际参数：{} | VBR 码率上限：{}"),
    ("The warning task is still owned by its encoder. Try again shortly.", "警告任务仍由编码线程持有，请稍后重试。"),
    ("Related file is used by another task, or its path is not yet confirmed: {}", "相关文件被其他任务使用，或其路径尚未确认：{}"),
    ("Timecode track {}: mapped video metadata retained where supported; original data track not copied", "时间码轨 {}：兼容封装保留视频时间码元数据，不直接复制原数据轨"),
    ("Returning and verifying output before original replacement", "正在回传并校验成品，准备替换源文件"),
    ("Eligible warnings changed; reopen the confirmation.", "可确认的警告任务已变化，请重新确认。"),
    ("Batch replacement: {} / {} finished", "批量确认替换：{} / {} 已处理"),
    ("Batch replacement: {} replaced, {} failed, {} not started", "批量确认替换：{} 成功，{} 失败，{} 未执行"),
    ("Checking replacement files", "正在检查替换文件"),
    ("Returning output (confirmed writes)", "正在回传（写入确认）"),
    ("Verifying returned output", "正在回读校验"),
    ("Replacing original", "正在替换源文件"),
    ("Replacement elapsed: {} s", "替换耗时 {} 秒"),
];
const LABELS: &[(&CStr, &CStr)] = &[
    (c"Details", c"详情"),
    (c"Reset", c"重置"),
    (c"Cancel", c"取消"),
    (c"Encode pass", c"编码进度"),
    (c"Fixed size", c"固定容量"),
    (c"% of source", c"原文件百分比"),
    (c"Capacity mode", c"容量模式"),
    (c"Capacity per file", c"每个文件容量"),
    (c"Output / source", c"目标保留比例"),
    (c"Output codec", c"输出编码"),
    (c"Max. long edge", c"最大长边"),
    (c"Files already within the MiB limit are skipped. Settings apply on Start.", c"已满足容量上限的文件直接跳过。设置在开始时生效。"),
    (c"50% means half the original file size. Each file gets its own limit. Settings apply on Start.", c"50% 表示保留原文件容量的一半。每个文件单独计算，设置在开始时生效。"),
    (c"Drop video files anywhere in this window (up to 64 per drop).", c"将视频拖入本窗口（每次最多 64 个文件）。"),
    (c"CJK font unavailable. Some filename characters may be missing on screen.", c"系统中文字体不可用，部分文件名可能无法完整显示。"),
    (c"Queue interface error.", c"队列接口错误。"),
    (c"Start queued", c"开始任务"),
    (c"Cancel all", c"全部取消"),
    (c"Clear finished", c"清除已结束"),
    (c"Clear All", c"清空队列"),
    (c"Stop active tasks and clear the entire queue?", c"停止正在运行的任务并清空队列？"),
    (c"Source files and saved outputs will not be deleted.", c"不会删除源文件和已保存的成品。"),
    (c"Keep tasks", c"保留任务"),
    (c"Language", c"语言"),
    (c"Source file", c"源文件"),
    (c"Target parameters", c"目标参数"),
    (c"Actual output", c"实际成品"),
    (c"Encoding process", c"编码过程"),
    (c"Error log", c"错误日志"),
    (c"Copy all", c"复制全部"),
    (c"Close", c"关闭"),
    (c"Not available yet.", c"暂不可用。"),
    (c"Unable to open task details.", c"无法打开任务详情。"),
    (c"English", c"English"),
    (c"简体中文", c"简体中文"),
    (c"Advanced settings", c"高级设置"),
    (c"Global output directory", c"全局输出目录"),
    (c"FFmpeg directory", c"FFmpeg 目录"),
    (c"Blank: portable output directory", c"留空：程序同级 output 目录"),
    (c"Blank: tools directory, then system PATH", c"留空：优先 tools 目录，其次系统 PATH"),
    (c"Save", c"保存"),
    (c"Use absolute directory paths. FFmpeg directory must contain both tools.", c"请输入绝对目录路径，FFmpeg 目录必须包含两个工具。"),
    (c"Browse", c"浏览"),
    (c"No retry for source duration over", c"片长超过以下时间不再重试"),
    (c"min", c"分钟"),
    (c"0: no duration limit (strict target); longer clips may exceed the target.", c"0：不限制重试片长（严格容量）；超过设定片长可能超出目标。"),
    (c"Enter a nonnegative whole number of minutes.", c"请输入非负整数分钟数。"),
    (c"Directories", c"目录设置"),
    (c"Compression policy", c"压缩策略"),
    (c"Initial video budget", c"首轮视频码率预算"),
    (c"Peak bitrate (NVENC / QSV)", c"峰值码率（NVENC / QSV）"),
    (c"VBV buffer", c"VBV 缓冲倍率"),
    (c"Allow automatic BPP downscaling", c"允许 BPP 自动降低分辨率"),
    (c"Only affects automatic downscaling on clips longer than 10 min. The main window's maximum edge always applies.", c"仅影响超过 10 分钟的长片自动降档；主界面最大长边始终有效。"),
    (c"Restore defaults", c"恢复默认"),
    (c"Use whole numbers: budget 1–100%, peak 100–400%, VBV 100–1000%, retry minutes ≥ 0.", c"请输入整数：预算 1–100%，峰值 100–400%，VBV 100–1000%，重试分钟数 ≥ 0。"),
    (c"Unable to save settings. Check the settings file and directory permissions.", c"无法保存设置，请检查配置文件和目录权限。"),
    (c"Max. fps", c"最大帧率"),
    (c"Original", c"原始"),
    (c"Import video list from clipboard", c"从剪贴板导入视频列表"),
    (c"Archive mode", c"存档模式"),
    (c"Auto", c"自动"),
    (c"AV1 NVENC VBR (BPP 0.04). Skip AV1 and low-bitrate sources; no retry.", c"AV1 NVENC VBR（BPP 0.04）。跳过 AV1 和低码率源，不重试。"),
    (c"Delete originals", c"删除原文件"),
    (c"Permanently delete verified originals of successful archive tasks?", c"永久删除已成功存档且验证通过的原文件？"),
    (c"Eligible originals: %d. Skipped/failed tasks are excluded. This does not use the Recycle Bin.", c"可删除原文件：%d 个。跳过及失败任务不参与；不经过回收站。"),
    (c"Archive settings", c"存档模式设置"),
    (c"Archive output directory", c"存档模式输出目录"),
    (c"Use global", c"与全局一致"),
    (c"Source directory", c"源文件目录"),
    (c"Custom", c"自定义"),
    (c"Replace original", c"替换源文件"),
    (c"Encode in the selected directory, then verify and replace the original in its source directory. Runs one job at a time (SFE where supported).", c"在所选目录压缩，验证后回传并替换源目录文件。单任务运行（支持时启用 SFE）。"),
    (c"Skip all recoverable errors", c"跳过所有可忽略的错误"),
    (c"Outputs with errors use _WARN and retain originals; fatal errors still fail.", c"有错误的成品追加 _WARN 并保留原文件；不可恢复错误仍失败。"),
    (c"%u/%u finished", c"%u/%u 已结束"),
    (c"%u slots", c"%u 并行"),
    (c"%u saved", c"%u 已保存"),
    (c"%u warnings", c"%u 警告"),
    (c"%u skipped", c"%u 已跳过"),
    (c"%u failed", c"%u 失败"),
    (c"%u cancelled", c"%u 已取消"),
    (c"No matching tasks. Click the total to show all.", c"没有匹配任务，点击总数恢复全部。"),
    (c"Retain failed and warning tasks on exit",c"退出时保留失败及警告任务"),
    (c"Restore for review only on next launch; clearing tasks removes the saved records.",c"下次启动恢复供检查，不自动编码；主动清空任务会清除记录。"),
    (c"Unable to save retained tasks. Check write access to retained-tasks.json beside the EXE.",c"无法保存保留任务，请检查 EXE 同级 retained-tasks.json 的写入权限。"),
    (c"Confirm replacement",c"确认替换"),
    (c"Replace the original with this manually reviewed output?",c"已人工检查该警告成品，确认替换源文件？"),
    (c"The original will be permanently removed after safe publication. Old records have no historical file identity; the current pair will be checked again. Verify the file and playback first.",c"安全发布后永久移除源文件。旧任务没有历史文件身份，将重新校验当前文件；请先确认文件对应关系及播放正常。"),
    (c"Open file",c"打开文件"),
    (c"Open file location",c"打开文件所在目录"),
    (c"Open target file",c"打开目标文件"),
    (c"Unable to open the file or directory. It may no longer exist, or no associated application is available.",c"无法打开文件或目录，可能已不存在，或没有关联的应用程序。"),
    (c"Open original file",c"打开原文件"),
    (c"Open original file location",c"打开原文件所在目录"),
    (c"Open target file location",c"打开目标文件所在目录"),
    (c"Released %.2f + %.2f GiB",c"已释放 %.2f + %.2f GiB"),
    (c"Advanced encoding options",c"高级编码选项"),
    (c"Multipass",c"Multipass"),
    (c"B-frames",c"B-frames"),
    (c"B-reference",c"B-reference"),
    (c"Lookahead",c"Lookahead"),
    (c"Spatial AQ",c"Spatial AQ"),
    (c"Temporal AQ",c"Temporal AQ"),
    (c"VBR bitrate ceiling",c"VBR 码率上限"),
    (c"Recommended / Auto",c"推荐 / 自动"),
    (c"Off",c"关闭"),
    (c"On",c"开启"),
    (c"Quarter resolution",c"1/4 分辨率"),
    (c"Full resolution",c"全分辨率"),
    (c"Middle",c"Middle"),
    (c"Settings apply to new starts only. Unsupported optional features are limited by GPU capabilities. The optional VBR ceiling can lower the target bitrate; capacity and archive safety rules still apply.",c"仅对新启动的任务生效。不支持的可选功能受显卡能力限制。VBR 码率上限可降低目标码率，容量及存档安全规则不变。"),
    (c"Invalid encoding options or bitrate ceiling (1–10000 Mbps).",c"编码参数或码率上限无效（1–10000 Mbps）。"),
    (c"Parallel jobs",c"并行任务数"),
    (c"1: request dual-engine SFE for supported AV1/HEVC NVENC. 2: original hardware-limited parallelism. Running jobs finish normally.",c"1：支持时 AV1/HEVC NVENC 使用双核 SFE。2：保持原硬件并行限制。正在运行的任务正常完成。"),
    (c"Portable output directory",c"程序同级 output 目录"),
    (c"Normal mode: replace original",c"普通模式：替换源文件"),
    (c"Encode in the selected directory, verify and replace in the source directory. One job at a time (SFE where supported); warnings retain originals.",c"在所选目录压缩，验证后回传并替换源文件。单任务运行（支持时启用 SFE）；警告保留原文件。"),
    (c"Optimize for WEB playback", c"为 WEB 播放优化"),
    (c"MP4 only: FastStart moves metadata to the front after encoding; disables hybrid fragment protection.", c"仅 MP4：压缩后移动元数据到文件头，关闭 hybrid 分片保护。"),
    (c"Confirm all replacements", c"全部确认替换"),
    (c"Confirm that you have reviewed every eligible warning output.", c"请确认已人工验收全部符合条件的警告成品。"),
    (c"%d eligible warning outputs. Originals are permanently replaced only after independent verification. Transfers are serial.", c"%d 个合格警告成品。逐个回传并独立校验，通过后永久替换源文件。"),
    (c"Return progress",c"回传进度"),
    (c"Verification progress",c"回读校验进度"),
];
pub fn transfer_status(lang:Language,p:pipeline::TransferProgress)->String{
    use pipeline::TransferStage::*;
    let mut s=literal(lang,match p.stage{Preparing=>Msg::TransferPreparing,Copying=>Msg::TransferCopying,Verifying=>Msg::TransferVerifying,Replacing=>Msg::TransferReplacing}).to_owned();
    if p.stage==Replacing&&p.total>0{
        s.push_str(if lang==Language::Zh{"（回传及校验完成）"}else{" (return and verification complete)"});
    }else if let Some(pct)=p.percent(){
        s.push_str(&format!(" {pct}% | {:.1} / {:.1} MiB",p.completed as f64/1048576.0,p.total as f64/1048576.0));
        if let Some(rate)=p.bytes_per_second {s.push_str(&format!(" | {:.1} MiB/s",rate/1048576.0));}
    }
    s
}
pub fn label(lang: Language, id: u32) -> &'static CStr { let pair = LABELS.get(id as usize).copied().unwrap_or((c"", c"")); if lang == Language::Zh { pair.1 } else { pair.0 } }
pub fn literal(lang: Language, key: Msg) -> &'static str { let p = MESSAGES[key as usize]; if lang == Language::Zh { p.1 } else { p.0 } }
pub fn en(key: Msg) -> &'static str { literal(Language::En, key) }
fn fill(pattern: &str, args: &[String]) -> String { let mut parts = pattern.split("{}"); let mut out = parts.next().unwrap_or_default().to_owned(); for (index, part) in parts.enumerate() { if let Some(arg) = args.get(index) { out.push_str(arg); } out.push_str(part); } out }
pub fn render(lang: Language, key: Msg, args: &[String]) -> String { fill(literal(lang,key),args) }
#[macro_export]
macro_rules! message { ($key:ident $(, $arg:expr)* $(,)?) => { $crate::text::render($crate::text::Language::En, $crate::text::Msg::$key, &[$(($arg).to_string()),*]) }; }
#[macro_export]
macro_rules! localized { ($lang:expr, $key:ident $(, $arg:expr)* $(,)?) => { $crate::text::render($lang, $crate::text::Msg::$key, &[$(($arg).to_string()),*]) }; }
// Canonical English messages in snapshots survive a live language switch. Match only entire known templates; values are never globally replaced.
fn captures<'a>(pattern: &str, input: &'a str) -> Option<Vec<&'a str>> { let parts: Vec<_> = pattern.split("{}").collect(); if parts.len() < 2 { return None; } let mut tail = input.strip_prefix(parts[0])?; let mut values = Vec::with_capacity(parts.len()-1); for (i, part) in parts.iter().enumerate().skip(1) { if i + 1 == parts.len() { values.push(tail.strip_suffix(*part)?); } else { let (value, next) = tail.split_once(*part)?; values.push(value); tail = next; } } Some(values) }
fn translate(input: &str, depth: u8) -> String { if depth == 0 { return input.to_owned(); } for (en, zh) in MESSAGES { if *en == input { return (*zh).to_owned(); } } for (en, zh) in MESSAGES { if let Some(values) = captures(en, input) { let raw = *en == MESSAGES[Msg::ProbeError as usize].0 || *en == MESSAGES[Msg::EncodingToolQuery as usize].0; let args: Vec<_> = values.into_iter().enumerate().map(|(i,v)| if (raw && i >= 2) || v.len() >= input.len() { v.to_owned() } else { translate(v, depth-1) }).collect(); return fill(zh, &args); } } input.to_owned() }
pub fn localize(lang: Language, input: &str) -> String { if lang == Language::En { input.to_owned() } else { translate(input, 4) } }
pub fn lines(lang: Language, input: &str) -> String { input.split('\n').map(|s| localize(lang,s)).collect::<Vec<_>>().join("\n") }
pub fn target_summary(plan: &Plan<'_>) -> String { let interlaced = matches!(plan.source.raw["field_order"].as_str(), Some("tt" | "bb" | "tb" | "bt")); message!(TargetSummary, plan.codec.label(), plan.width, plan.height, plan.output_depth().map_or_else(|| en(Msg::UnknownDepth).into(), |n| message!(Depth,n)), plan.source.hdr.label(), plan.drop_rate.map_or_else(||en(if interlaced { Msg::Bwdif } else { Msg::OriginalCadence }).into(),|r|message!(FrameLimit,format!("{:.3}",r.numerator as f64/r.denominator as f64))), format!("{:.0}",plan.video_bps as f64/1000.0), plan.audio_bps.len()) }
fn codec_label(value:&str)->&str{
    match value{"h264"=>"H264","hevc"=>"HEVC","av1"=>"AV1","vp8"=>"VP8","vp9"=>"VP9","mpeg2video"=>"MPEG-2",
        "mpeg4"=>"MPEG-4","aac"=>"AAC","ac3"=>"AC-3","eac3"=>"E-AC-3","dts"=>"DTS","truehd"=>"TrueHD","flac"=>"FLAC",
        "mp3"=>"MP3","mp2"=>"MP2","opus"=>"Opus","vorbis"=>"Vorbis","alac"=>"ALAC",other=>other}
}
fn profile_name(s: &crate::media::Stream) -> String {
    let codec = codec_label(s.codec.as_deref().unwrap_or(en(Msg::Unknown)));
    match s.raw["profile"].as_str().filter(|p| !p.is_empty() && *p != "unknown" && *p != "N/A") {
        Some(p) if p.eq_ignore_ascii_case(codec) || p.strip_prefix(codec).is_some_and(|rest| rest.starts_with(' ' ) || rest.starts_with('-')) => p.to_owned(),
        Some(p) => format!("{codec} {p}"),
        None => codec.to_owned(),
    }
}
fn bitrate(v: &serde_json::Value) -> String {
    v.as_u64().or_else(||v.as_str()?.parse::<u64>().ok()).filter(|&n|n>0)
        .map_or_else(||en(Msg::Unknown).into(),|n|format!("{:.0} kb/s",n as f64/1000.0))
}
fn timecode(us: Option<u64>) -> String {
    us.map_or_else(||en(Msg::Unknown).into(), |us| {
        let ms=us/1000;
        format!("{:02}:{:02}:{:02}.{:03}",ms/3_600_000,ms/60_000%60,ms/1000%60,ms%1000)
    })
}
fn video_line(s: &crate::media::Stream, brief: bool) -> String {
    let codec=profile_name(s);
    let w=s.width.map_or_else(||"?".into(),|n|n.to_string());
    let h=s.height.map_or_else(||"?".into(),|n|n.to_string());
    let depth=s.bit_depth.map_or_else(||en(Msg::UnknownDepth).into(),|n|message!(Depth,n));
    let fps=s.avg_rate.map_or_else(||en(Msg::UnknownFps).into(),|r|message!(Fps,format!("{:.3}",r.numerator as f64/r.denominator as f64)));
    let rate=bitrate(&s.raw["bit_rate"]);
    let scan=match s.raw["field_order"].as_str() {
        Some("progressive")=>en(Msg::Progressive),
        Some("tt"|"bb"|"tb"|"bt")=>en(Msg::Interlaced),
        _=>en(Msg::Unknown),
    };
    let hdr=s.hdr.label();
    if brief {message!(VideoBrief,codec,w,h,depth,fps,rate,scan,hdr)}
    else {message!(Video,codec,w,h,depth,fps,rate,scan,hdr,s.pixel_format.as_deref().unwrap_or(en(Msg::UnknownPixel)))}
}
pub fn video_summary(info: &MediaInfo) -> Option<String> {
    info.streams.iter().find(|s|s.kind.as_deref()==Some("video")&&!s.attached_picture).map(|s|video_line(s,true))
}
pub fn media_summary(info: &MediaInfo) -> String {
    let unknown=en(Msg::Unknown);
    // Presentation only: prefer actual container duration, label a video
    // stream fallback separately; never substitute encoding elapsed time.
    let duration=if let Some(us)=info.duration_us.filter(|&n|n>0){
        message!(MediaDuration,timecode(Some(us)))
    }else if let Some(us)=info.streams.iter()
        .find(|s|s.kind.as_deref()==Some("video")&&!s.attached_picture)
        .and_then(|s|s.duration_us).filter(|&n|n>0){
        message!(VideoDuration,timecode(Some(us)))
    }else{message!(MediaDuration,unknown)};
    let mut lines=vec![duration,message!(Container,info.format.as_deref().unwrap_or(unknown),bitrate(&info.raw["format"]["bit_rate"]))];
    for s in &info.streams {
        match s.kind.as_deref() {
            Some("video") if !s.attached_picture => {
                lines.push(video_line(s,false));
                lines.push(message!(Color,s.color_primaries.as_deref().unwrap_or(unknown),s.color_transfer.as_deref().unwrap_or(unknown),s.color_space.as_deref().unwrap_or(unknown),s.color_range.as_deref().unwrap_or(unknown),s.raw["field_order"].as_str().unwrap_or(unknown)));
            }
            Some("audio") => lines.push(message!(Audio,profile_name(s),s.channels.map_or_else(||"?".into(),|n|n.to_string()),s.raw["channel_layout"].as_str().unwrap_or(unknown),s.sample_rate.map_or_else(||"?".into(),|n|n.to_string()),bitrate(&s.raw["bit_rate"]))),
            Some("subtitle") => lines.push(message!(Subtitle,codec_label(s.codec.as_deref().unwrap_or(unknown)))),
            _=>{}
        }
    }
    lines.join("\n")
}
pub fn pipeline_error(error: pipeline::Error) -> String { use pipeline::Error as E; match error { E::Budget(e)=>en(match e { budget::Error::UnknownDuration=>Msg::UnknownDuration,budget::Error::UnsupportedStreams=>Msg::UnsupportedStreams,budget::Error::UnknownGeometry=>Msg::UnknownGeometry,budget::Error::UnknownChannels=>Msg::UnknownChannels,budget::Error::InsufficientCapacity=>Msg::InsufficientCapacity,budget::Error::RateOverflow=>Msg::RateOverflow }).into(), E::Cancelled=>en(Msg::CancelDuring).into(), E::DiskFull=>en(Msg::DiskFull).into(), E::DestinationExists=>en(Msg::Exists).into(), E::InvalidDestination=>en(Msg::InvalidDestination).into(), E::SourceChanged=>en(Msg::SourceChanged).into(), E::UnsupportedDynamicHdr=>en(Msg::DynamicHdr).into(), E::UnsupportedMedia(s)=>message!(UnsupportedMedia,s), E::Io(e)=>message!(IoError,e), E::Process(s)=>s, E::NoRoute=>en(Msg::NoRoute).into(), E::HardwareRouteUnavailable=>en(Msg::HardwareUnavailable).into(), E::CapacityExceeded{limit,measured}=>message!(CapacityExceeded,measured,limit), E::ArchiveSkipped(reason)=>reason.into() } }
#[cfg(test)] mod tests { use super::*;
    #[test]
    fn transfer_shows_real_stage_and_rate(){
        use pipeline::{TransferProgress,TransferStage};
        let p=TransferProgress{stage:TransferStage::Copying,completed:5242880,total:10485760,bytes_per_second:Some(2097152.0)};
        assert_eq!(transfer_status(Language::Zh,p),"正在回传（写入确认） 50% | 5.0 / 10.0 MiB | 2.0 MiB/s");
        assert_eq!(transfer_status(Language::En,TransferProgress::stage(TransferStage::Replacing)),"Replacing original");
    }
    #[test]
    fn media_duration_has_its_own_line_and_explicit_fallback(){
        let mut raw=serde_json::json!({"format":{"format_name":"mov,mp4,m4a,3gp,3g2,mj2","duration":"14391.594667","bit_rate":"6457000"},"streams":[
            {"index":0,"codec_type":"video","codec_name":"h264","duration":"14391.443733","width":1920,"height":1080},
            {"index":1,"codec_type":"audio","duration":"14391.594667"}]});
        let parse=|v:&serde_json::Value|crate::media::parse("test.mp4".into(),v.to_string().as_bytes()).unwrap();
        let info=parse(&raw);
        let summary=media_summary(&info);
        assert_eq!(summary.lines().next(),Some("Duration: 03:59:51.594"));
        assert_eq!(lines(Language::Zh,&summary).lines().next(),Some("时长：03:59:51.594"));
        raw["format"]["duration"]=serde_json::json!("N/A");
        assert_eq!(media_summary(&parse(&raw)).lines().next(),Some("Video duration: 03:59:51.443"));
        raw["streams"][0]["duration"]=serde_json::Value::Null;
        assert_eq!(media_summary(&parse(&raw)).lines().next(),Some("Duration: unknown"));
        assert_eq!(timecode(Some(360_000_000_000)),"100:00:00.000");
    }
    #[test] fn known_templates_keep_values_and_raw_text() { assert_eq!(crate::media::Hdr::Sdr.label(),"SDR"); assert_eq!(crate::media::Hdr::Pq.label(),"PQ"); assert_eq!(crate::media::Hdr::Hlg.label(),"HLG"); assert_eq!(codec_label("aac"),"AAC"); assert_eq!(localize(Language::Zh,&message!(VideoBrief,"HEVC Main 10",1920,1080,message!(Depth,10),message!(Fps,"29.970"),en(Msg::Unknown),en(Msg::Interlaced),"SDR")),"源视频：HEVC Main 10 | 1920 × 1080 | 10 bit | 29.970 fps（平均） | 未知 | 隔行 | SDR"); assert_eq!(localize(Language::Zh,&message!(MissingTool,"C:\\unknown\\ffmpeg.exe")),"未找到 FFmpeg/FFprobe 工具组：C:\\unknown\\ffmpeg.exe（自动模式也搜索 PATH）"); assert_eq!(localize(Language::Zh,&message!(TargetSummary,"HEVC",1920,1080,"10-bit","PQ",en(Msg::OriginalCadence),1000,2)),"HEVC | 1920 × 1080 | 10 bit | PQ | 保留原帧率 | 视频 1000 kb/s | 音轨数 2"); assert_eq!(localize(Language::Zh,"arbitrary FFmpeg diagnostic"),"arbitrary FFmpeg diagnostic"); } }
