# 法锤语音输入法 · 首轮设计说明

**建议以 A 作为品牌形象、B 作为桌面与托盘入口、C 作为聆听引导。** 三稿共用横置法槌、红色双柱和奶白十字眼。[看三稿对照](logo/preview.png)　[看设置界面](ui/preview.png)　[看悬浮窗](ui/floating.png)　[看五态动效](voice-icon/index.html)

## 颜色与字体

按负责人提供的原图描述拟定色值。尚无原图可直接取样，待确认红色明度与头身比例。

| 色值 | 用法 |
|---|---|
| 正红 `#ED333B`、深酒红 `#521525`、奶白 `#FFF3D9` | 槌头与录音指示、像素外轮廓、机身包边及平台底板 |
| 暗红 `#981932`、侧影 `#C91F32`、亮红 `#FF6960` | 凹面、立柱侧边、受光边。眼芯用亮奶白 `#FFFCF2` |
| 主操作 `#BF2336`、正文 `#2E2728`、说明 `#756D6B` | 按钮与开关、主文、次要信息。白底表单，侧栏 `#F7F5F2` |
| 通过 `#21715B`、警示 `#8E5A10` | 配文字标记活动模型和明文缓存风险，状态同时用符号或文字区分 |

界面按 `-apple-system, BlinkMacSystemFont, "PingFang SC", "Microsoft YaHei UI", "Microsoft YaHei", sans-serif` 回退。页标题 26 px、组标题和正文 14 px、控件 13 px、说明 12 px。计时用 Menlo 或 Consolas。所有独立 SVG 均为纯图形，未放入中文或字体引用。中文说明在 HTML 中排版，随附 PNG 已逐张检查。

## 网格与使用边界

A、C 使用 64 格母版，独立展示至少 64 px。B 使用 32 格母版，16 与 24 px 取单独绘制的小稿。单格最小为 1 个物理像素，整体按整数倍缩放，边线贴格。标志外侧至少留边长的 1/8，平台底板按专用稿处理。禁用拉伸、模糊、倾斜与附加描边。暗底单色使用 [B 反白稿](logo/b-reverse.svg)，保留镂空和十字眼。托盘深色效果见[五态对照](voice-icon/preview.png)。

## 文件与审阅路径

| 交付 | 打开方式 |
|---|---|
| [logo/README.md](logo/README.md) | 逐稿索引及平台尺寸表。浏览器或矢量编辑器打开 A、B、C 及小稿、反白稿 SVG。透明 PNG 有 64、512 两档，`macos/`、`windows/` 各有 7 档专用 PNG 和平台 SVG。 |
| [ui/settings.html](ui/settings.html) | 双击离线打开，左栏切换九页。“通用”切换预览平台。“聆听”可测试按键和打开悬浮窗。“识别与模型”勾选“模拟启用失败”后启用粤语可看回滚，重新扫描显示异常样例。 |
| [ui/preview.png](ui/preview.png) · [ui/floating.png](ui/floating.png) | 查看聆听页和独立悬浮窗。浏览器打开 [settings.html#floating](ui/settings.html#floating) 可直接预览波形与分句样式。灰色句已提交，深色句仍在预览。 |
| 其余设置页 PNG | [通用](ui/previews/general.png) · [模型](ui/previews/models.png) · [词表](ui/previews/lexicon.png) · [上屏](ui/previews/input.png) · [时长](ui/previews/duration.png) · [缓存与历史](ui/previews/cache.png) · [高级](ui/previews/advanced.png) · [关于](ui/previews/about.png)。缓存图特意展开全部清理规则，初始开关关闭。 |
| [voice-icon/index.html](voice-icon/index.html) · [SPEC.md](voice-icon/SPEC.md) | 双击 HTML 看五态循环、调节帧率与周期，按规格表核对 16、24、48 px 和 egui 绘制逻辑。 |

两份 HTML 可单独离线打开，示例状态刷新后复原。按键检测、录音、文件、词库分组、模型、历史及系统操作均为演示，未连接产品代码。预览 PNG 由浏览器排版后以两倍尺寸导出，实际像素检查请直接打开图标文件。
