# TODO

## 视频生成能力
- [ ] **程序化视频生成（零新增依赖，纯 FFmpeg）**
  - 图文轮播 / 幻灯片成片（多图 + Ken Burns `zoompan` 缓动 + `xfade` 转场 + 配音/BGM）
  - 纯文字片头卡 / 动态标题视频（色底或渐变底 + 大标题/副标题淡入淡出）
- [ ] **AI 文生视频 / 图生视频（可扩展接口）**
  - 在 `CLOUD_CAPABILITIES` 注册 `generate_video`（`backend=auto/cloud`），走可插拔 `CloudProvider` / 本地子进程适配器
  - 生成产物 `.mp4` 直接衔接本机 FFmpeg Pipeline 做剪辑、字幕、压制
