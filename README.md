# dotOrcA 🫍

Windows x64 全自动视频压缩器，Rust + CUI v1.5.0。指定每个文件的容量上限，自动计算码率，仅使用硬件编码。

## 使用方法

1. 从 GitHub Releases 下载 Windows x64 ZIP，解压到可写目录。
2. 在 dotorca.exe 同级的 tools/ 目录放入兼容的 FFmpeg 和 FFprobe（ffmpeg.exe、ffprobe.exe；需支持本机硬件编码器）。也可通过标题栏右键高级设置指定 FFmpeg 与输出目录，自动模式先找 tools/ 再找系统 PATH 中同目录的工具组。发行包不包含 FFmpeg。
3. 拖入视频，设置固定 MiB 或原文件百分比、H.264/HEVC/AV1、最大边及最大帧率，点击 Start queued。
4. 也可按 Win+R 输入 `shell:sendto`，在打开的目录创建指向 dotorca.exe 的快捷方式（名称 dotOrcA）；选中一个或多个视频，右键「发送到 → dotOrcA」。直接拖到 EXE 或快捷方式也可。未运行时启动并入队，运行时追加到同一便携目录的现有实例；只入队，不自动压缩。Windows 11 可先选择「显示更多选项」。不自动写入 SendTo 或注册表。
5. 在 Everything 中复制完整路径文件名（每行一个，带或不带双引号均可），右键 dotOrcA 标题栏 →「从剪贴板导入视频列表」。保留路径原样并追加到队列，不自动开始；与拖放一样不按扩展名过滤，状态栏显示导入、无效、未入队数量。队列上限 256 项。
6. 成品保存在 output/，日志位于 logs/（每次程序会话一份，默认保留最近 30 份 dotOrcA 日志）。Reset 后可修改参数再次编码，已有成品不会被覆盖。

源文件已在容量上限以内则跳过；源尺寸未超过最大边则保留原分辨率。PQ/HLG 保留位深与色彩，隔行源逐场反交错。已知双 NVENC 型号最多并行两任务。硬编失败直接报告，不自动切换软编。高级设置：片长超过默认 10 分钟时不再因容量超限重试，保留首次成功成品并标记超量；设为 0 恢复全部片长严格容量约束。输出按参数命名，例如 Movie_50%_HEVC_1920.MP4，同名直接跳过。最大帧率默认原始，可手选 60/30/24 fps；手选时文件名追加 _Nfps，反交错后限制帧率，不做运动插帧。VFR 降帧路线需支持 setpts strip_fps 的 FFmpeg（推荐 9.1）。

NVIDIA 路线使用 NVDEC → CUDA 反交错/缩放/位深转换 → NVENC，视频帧驻留 GPU；需要支持相应 CUDA 滤镜的 FFmpeg（参考 9.1）。通过 NVDEC 驱动查询确定源格式解码能力；明确不支持硬解时预先选择 CPU 解码、CUDA 上传、GPU 滤镜及 NVENC，未知则保持原 NVDEC 路线。不回退软件编码。音频与封装仍由 CPU 处理，QSV/AMF 暂保留 CPU 滤镜。

## 已知边界

v1.1.0 移除性能预测、训练数据与自学习。支持简体中文/英文切换，语言、容量、编码参数、目录及主/详情窗口位置统一保存在 EXE 同级 settings.json（旧 config 目录自动迁移）；点击任务详情打开独立只读窗口。QSV/AMF、真实 UNC 和无开发工具的干净 Windows 环境仍待专项验证。兼容性以实际 FFmpeg 和 GPU 能力为准；已识别的动态 HDR 不支持时明确失败。

## 开发

纯 Rust：cargo test --locked、cargo check --locked。GUI 需要 Windows MSVC、CMake 与固定 Rust 工具链；这些不是运行时依赖。常规 CI 单入口，手动运行执行全套回归。项目自有代码采用 [MIT License](LICENSE)，Copyright (c) 2026 rampageX。第三方代码、资源（包括 Twemoji 虎鲸图标）及外置 FFmpeg 保留各自的许可；正式发行包的完整许可文本附于 README.md 末尾；CI 产物中保留独立许可和构建证据。

[项目章程](docs/CHARTER.md) · [总任务卡](docs/ROADMAP.md) · [架构](docs/ARCHITECTURE.md) · [工程规范](AGENTS.md) · [发行说明](docs/RELEASE-NOTES.md)

高级压缩策略支持首轮视频预算、NVENC/QSV 峰值、VBV 缓冲与重试片长阈值；BPP 自动降低分辨率默认开启，关闭仅禁止长片自动降档，主界面最大长边始终生效。

### 存档模式
容量模式选「存档模式」：比例自动、固定 AV1 NVENC VBR，最大长边与帧率可选，BPP 0.04。源 AV1 或源平均 BPP 不超过阈值跳过；缺少视频流码率时使用文件总平均码率上界。只编码一次，成品必须比源小且通过格式、尺寸、时长、音轨及其他受支持轨道的元数据检查。额外无法保留的轨道跳过。整队列结束后可显式确认「删除原文件」：永久删除本次成功存档且原文件、成品身份未变化的文件（不经过回收站）；跳过、失败、文件变化或身份无法验证的任务保留原文件。删除结果逐项显示和记入会话日志；删除后不能 Reset。
