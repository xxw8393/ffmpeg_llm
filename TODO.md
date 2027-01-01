# TODO

## 视频生成能力
- [ ] **程序化视频生成（零新增依赖，纯 FFmpeg）**
  - 图文轮播 / 幻灯片成片（多图 + Ken Burns `zoompan` 缓动 + `xfade` 转场 + 配音/BGM）
  - 纯文字片头卡 / 动态标题视频（色底或渐变底 + 大标题/副标题淡入淡出）
- [ ] **AI 文生视频 / 图生视频（可扩展接口）**
  - 在 `CLOUD_CAPABILITIES` 注册 `generate_video`（`backend=auto/cloud`），走可插拔 `CloudProvider` / 本地子进程适配器
  - 生成产物 `.mp4` 直接衔接本机 FFmpeg Pipeline 做剪辑、字幕、压制

## 参考拆解与 `VIDEO.md`（借鉴 `JuneYaooo/rea-video`）
- [ ] 支持输出分层 `VIDEO.md` 摘要包（按需给本地小模型读取：媒体探测、静音/黑屏区间、字幕 SRT/ASS、章节信息，节省上下文 token）
- [ ] 打通「拆解 → 复刻」协作流：支持把参考视频拆解结果（镜头时间轴、字幕 SRT/ASS、节奏）直接映射到 `--pipeline` 执行裁剪、烧录字幕、混音与压制
- [ ] 保持核心零依赖：不内嵌 `rea-video`，作为并列 Agent 工具 / 技能与本仓库 MCP Server 协作
