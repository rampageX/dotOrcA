# 架构 V1.2（v1.1.0）

Cargo Workspace：core（纯 Rust）、gui（Rust UI adapter + C bridge）、s00-probe（仅开发测试）。核心无需 CUI/CMake/C 编译器。生产模块为 media/hardware/process、budget、decision、pipeline、queue；text 集中管理应用文本。S02/S03/S07 的 Benchmark、预测、训练数据及学习代码已移除，历史记录保留。

数据契约：MediaInfo 保留原始媒体属性；JobRequest 使用 u64 字节预算；Decision 选择兼容硬件路线，失败明确报告。队列提供稳定 ID 与不可变快照，生产流水线不依赖 GUI，保留双任务并行、封装容量硬上限与超限重试、分辨率及 HDR 策略。无预测或额外试编码。

便携布局：dotorca.exe、settings.json、tools/、output/、logs/、work/；以 EXE 目录为基准。语言、主窗口及详情窗口位置大小、容量/编码/分辨率及自定义输出与工具目录保存在 settings.json；自定义 FFmpeg 目录优先，否则 tools/ 后查找系统 PATH 中同目录的 FFmpeg/FFprobe；任务启动时冻结目录。旧 data/ 不再读取或写入，不主动删除用户文件。

GUI：CUI v1.5.0 固定上游 commit，MSVC static CRT，软件渲染。主窗口与独立详情窗口均在 UI 线程以各自 CUI 上下文处理，不嵌套模态循环；一个详情窗口可切换任务，通过稳定 ID 获取最新快照，任务移除或主窗口退出时销毁。五个只读分区支持选择、复制、滚动，错误和标题高亮。C ABI 传递 UTF-8；中文使用系统字体 fallback，不分发字体。默认随系统语言，用户可切换并记忆设置。原始 FFmpeg 诊断保留原文。混合 DPI 和无 CJK 字体环境仍需实机验证。

长视频策略：>600s 启用 BPP 自适应；所有 MP4 默认不启用 FastStart，长 MP4 保留 hybrid_fragmented 防护；开启 WEB 优化才启用 FastStart 并关闭 hybrid；AAC 已兼容低码率音轨可 Copy，其余保留声道按预算编码，必要时降低 AAC 码率；NVENC P5/HQ/QuarterRes/Spatial AQ/lookahead16 为候选测试参数；HEVC hvc1、自动硬解、实际倍速与低 BPP 提示。HEVC/AV1 默认 10-bit；H264 保留源位深。NVENC Windows x64 直接动态加载系统驱动，查询 SDK 12.1 Caps，不编码任何帧；多 GPU 对同编码格式取支持能力交集，未知时禁用可选增强。B 帧最多 3、Middle reference/Temporal AQ/Lookahead 仅能力确认后启用。

入队后的单一后台元数据线程读取文件大小及 FFprobe 容器/流信息；只读预览通过稳定 ID 发布，取消/移除/重置不串任务，不等待预览即可开始编码。生产源探测仍为权威数据。主列表显示首个非封面视频摘要，详情显示容器和音视频/字幕流；取消文件名弱化，双击任务卡打开详情。

日志：Queue 的有界通道接收终态任务快照（包括未开始即取消的任务），独立单一写入者在首次记录时创建会话文件。任务 ID 分隔记录；GUI 从同源内存快照提取详情，无磁盘解析。默认保留最近 30 个已识别本项目日志（含旧格式）；无关文件不删除，写入/轮换错误显示于状态栏。正式 ZIP 仅 EXE 与附完整许可的 README，构建证据留 CI。


v1.1.1 配置布局：EXE 同级 settings.json 包含 language、encoding、directories、main_window、details_window。兼容 v1.1.0 五个文本文件及中间候选 JSON，旧配置验证并原子写入后仅清理已迁移文件；旧 config 目录为空才删除。局部保存保留其他字段；无新增运行时依赖。

v1.2.0 NVIDIA GPU 路线：NVENC 路线使用 -hwaccel cuda -hwaccel_output_format cuda；隔行先 bwdif_cuda send_field，再 scale_cuda Lanczos 转为目标 NV12/P010，passthrough=0 隔离解码帧池；严格 +cuda，禁止 CPU 自动转换。保留目标码率、色彩标签、时基及重试策略。QSV/AMF 仍为旧 CPU 滤镜路线，详情如实区分；音频及封装 CPU。用户实机反馈 CPU 负载显著下降并授权发行；隔行、PQ、HLG 分项和 T600 实机回归未单独确认。


v1.3.0：高级压缩策略由 CompressionPolicy 统一提供默认值及参数验证，settings.json 持久化；Start 冻结任务策略。BPP 开关仅控制 >600s 自适应降档，不改变手选长边或输出命名。首轮视频预算 95%，峰值 120%（NVENC/QSV），VBV 200%，重试阈值 10 分钟；关闭 BPP 仍提示低 BPP。恢复默认在高级对话框暂存，保存后生效。

v1.3.1 候选：Windows x64 通过现有驱动动态加载模块查询 SDK 12.1 cuvidGetDecoderCaps，匹配 CUDA device 0 的源编码、色度、位深及尺寸；已知结果按工具/驱动指纹及源格式缓存。确认不支持时首轮直接 CPU 解码 + hwupload_cuda + CUDA 滤镜 + NVENC，未知保持原 NVDEC 路线。无额外试解码、无软件编码回退。未实测。

最大帧率候选：主界面第五列（原始/60/30/24 fps），Start 冻结、settings.json 兼容旧配置。反交错后按 PTS 分桶 select，仅保留帧、不改变 PTS、不补帧，NVENC 不下载像素；长片 BPP 使用限制后的预计帧率。原始路线及命名不变，显式限制追加 _Nfps。CUDA 实机及 UI 待验收。

帧率限制修正：CFR 降档用 fps 滤镜发布目标名义帧率；VFR 使用目标 tick 时钟的单帧选取及 strip_fps=1 清除旧帧率（该分支要求支持 strip_fps 的 FFmpeg），不补帧。仅主动降帧时改变时间戳精度，原始模式保持既有 PTS；NVENC 目标码率不乘旧/新帧率补偿。用户报告 60→24、100 MiB 目标实际 44.01 MiB；疑因旧 select 未更新编码器名义帧率，待同素材复测。

v1.4.1 Shell 导入：Windows Unicode argv 在发送者侧转绝对路径；同一 EXE 目录/登录会话以命名 mutex 排除并行主实例，窗口属性定位接收者。WM_COPYDATA 传输有界 UTF-16 双 NUL 批次，复制后普通 UI frame 转 UTF-8 并复用 orca_add_path；不在窗口回调直接操作队列，不自动编码。失败可见，不静默启动第二队列；实例锁持有至 Rust 队列完成退出。无新依赖或注册表项；SendTo 快捷方式由用户按 README 建立。不同便携目录可独立运行（目录别名不做物理同一性识别）。

存档模式独立输出目录及同名自动替换策略保存在 settings.json 的 archive 字段，在任务 Start 冻结。其他容量模式继续使用全局目录。原路径替换的恢复文件位于源目录下独立 .dotorca-recovery-* 目录，不能纳入普通 staging 清理；同名输出验证、身份核对、无覆盖发布、备份删除按顺序提交。

高级设置为独立的 CUI 软件渲染原生窗口，主线程依次结束主、详情、设置帧；不依赖主窗口尺寸，滚动内容与固定操作行分离。位置及大小独立记录于 settings.json advanced_window；只在保存时提交设置，已启动任务继续使用冻结值。

任务栏进度（v1.5.1）：主 HWND 原生 ITaskbarList3 使用 SDK 标准 CLSID/IID，UI 线程 200ms 定时器读取已启动队列快照并等权聚合，终态计完成份额；全部结束清除并停止定时器。任务栏重建重新创建 COM 接口，不改变编码流水线。

NVENC 时间戳兼容：CUDA 滤镜末端使用与编码器相同的时基，setpts 仅对重复/倒退 PTS 取前一输出 PTS+1 tick；正常时间戳及 VFR 间隔保留，不下载像素，不强制 CFR，保留 B 帧与严格错误策略。CUDA 硬解输入使用 threads:v=1、extra_hw_frames=8，CPU 解码上传不限制线程。实机证据见 ROADMAP；全片及其他设备待验收。

高级编码选项：settings.json nvenc 保存 AV1/HEVC/H264 参数，nvenc_window 保存独立 HWND 位置/大小；高级设置保存不覆盖编码配置，反之亦然。CompressionPolicy 在 Start 按值冻结，NVENC 实际命令按 codec 读取配置并按 Caps 限制可选增强；VBR 上限启用后仅向下限制目标和峰值，非 CQ；不影响其他硬件路线。

实时缩放：保留固定 CUI 上游版本和软件渲染；构建时最小回移 loop-style live frame 注册，四个 HWND 使用各自常规内容构建函数，原生 WM_SIZE/WM_PAINT 直接触发新 viewport 渲染；UI 线程绘制期间禁止嵌套 live frame。正常多窗口消息循环及后台工作线程保持不变。

单条人工替换：独立 review worker 与编码 worker 并行，复用 archive_deleting 事务门禁保护队列结构，期间暂停新调度而非暂停已运行编码。锁外验证与路径/身份冲突检查，原文件事务不变。批量删除继续整队列终态门禁。

并行上限：硬件槽数与已保存 parallel_jobs 取较小值；新调度即时读取上限，已运行任务继续。双引擎 SFE 请求按派发冻结，在单任务占用期间不调度第二项，直到编码线程返回。编码器帮助确认 FFmpeg 可识别该选项；实际 SFE 由驱动控制。

普通模式输出：settings.json output_directory_mode 与 directories.output 保存全局选择和自定义路径；缺失模式按旧路径推导。Start 时将全局选择冻结到 Paths（output_source 或 output），存档自定义/源目录优先于全局，存档 Global 继承全局。

普通同名输出：normal_same_name 与存档开关独立，Settings 冻结；Plan.preserve_metadata 与 archive 码率决策分离。两种模式复用同名发布事务；普通模式仍以原容量规则（含明确允许的长片超量）决定是否可发布，额外硬门槛为非空且更小、验证和身份凭据。普通警告的人工确认仅持有原始身份时允许，重建普通容量 plan。

替换源文件（原同名开关）：输出目录仅用作工作目录，最终位于源目录。跨目录返回使用独立临时文件、句柄身份锁、刷新及 SHA-256 读回校验，然后无覆盖事务发布并清理本地成品。替换单并行独占至返回；双 NVENC 支持时 SFE。批量人工确认由单一 review worker 在活动任务结束后串行处理冻结行，逐条独立校验。
