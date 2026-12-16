# dotOrcA v1.7.0

- 标题栏系统菜单新增「高级编码选项」，AV1 / HEVC / H264 NVENC 从上到下独立配置 Multipass、B-frames、B-reference、Lookahead、Spatial AQ、Temporal AQ 及可选 VBR 码率上限。
- 各编码器独立恢复默认；保存才提交设置；窗口独立记忆位置和大小。沿用 CUI 控件风格。
- 默认采用原有 P5/HQ/VBR、Quarter Multipass、自动 B 帧/参考帧/Lookahead/Temporal AQ、Spatial AQ 8；保留硬件能力限制。VBR 上限默认关闭，不引入 CQ，仅可降低目标及峰值码率。
- Start 冻结参数，任务详情及日志记录实际采用的 NVENC 参数；旧警告/失败任务记录兼容读取，新记录保留冻结参数。不改变存档 BPP 准入、容量约束及成品验证/文件安全保护。
- 修复重叠窗口争抢鼠标光标、详情和高级设置窗口边缘缩放光标闪烁；保留固定 CUI 版本及任务栏进度。

验收：PR #26 光标候选 f917694、CI 49821780088 通过，用户确认实机正常；最终候选 fcc0c66、CI 49824316574 五项适用作业通过，用户确认 OK 并授权发行。未逐项取得所有显卡与参数组合的实机测试记录。
