# dotOrcA v1.2.0

- NVIDIA 视频处理链全 GPU 驻留：NVDEC → BWDIF CUDA（隔行 2×）→ CUDA Lanczos 缩放及位深转换 → NVENC。
- 保留 HEVC/AV1 10-bit、HDR 色彩标签、目标容量、原有帧率及超限重试策略；不支持硬解的输入明确失败，不自动切换 CPU 视频滤镜或软件编码。
- 详情和会话日志显示视频处理路线。
- 音频编码与封装仍由 CPU 处理；Intel QSV / AMD AMF 保留原硬编及 CPU 滤镜路线，未实现全 GPU 驻留。
- 需要包含相应 CUDA 滤镜及 NVDEC/NVENC 支持的 FFmpeg（开发参考 9.1），并具备对应硬件解码和编码能力。
- 保持单一 settings.json 配置、精简双文件发行包。

候选 6ba227a 的适用 CI 作业通过（48080909160）。用户实机截图显示 CPU 占用 87%→12%、CPU 功耗 93W→9W，用户明确授权正式发行。该截图是瞬时观测而非受控性能基准；隔行、PQ、HLG 分项和 T600 实机回归尚未单独确认，不宣称全部 GPU 路线验收通过。正式发行仍受完整 CI 门禁控制。
