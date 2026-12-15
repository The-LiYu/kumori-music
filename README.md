# Kumori Music

面向 Windows 的 Rust 原生音乐播放器。使用 Win32 绘制界面、Rodio 输出音频（默认 WASAPI，可选 ASIO），并通过 Windows Media Foundation 播放 MV。界面和功能参考 YesPlayMusic v0.4.11，无需安装 Electron、WebView2 或 Node.js。

## 下载与使用

前往 [GitHub Releases](https://github.com/TheFlyFly/kumori-music/releases/latest) 下载 Windows x64 压缩包。解压后运行 Kumori Music.exe。应用首次启动时为未登录状态，已有安装会继续读取同一 Windows 用户的本地设置。

- 播放网易云公开歌曲与本地音频，查看歌单和音乐库。
- 登录网易云后，打开「音乐库 → 更多 → 心动模式」。播放器从「我喜欢的音乐」随机选择种子曲目，向网易云请求推荐，将返回的歌曲加入新的播放队列。这不是普通随机播放。收藏为空或推荐不可用时，不会替换原队列。
- 点击播放栏右侧的上箭头或歌曲封面打开歌词页。歌词随进度高亮，点击歌词跳转，按 Esc 收起。
- 最小化时，播放器保留在任务栏并继续播放。点击 × 默认收进系统托盘，可在「设置 → 关闭按钮行为」改为直接退出。点击任务栏按钮或托盘图标可恢复窗口，右键托盘图标可退出程序。
- 曲库、设置和通过 Windows DPAPI 加密的登录状态保存在用户本机的 `%LOCALAPPDATA%\Qingyin` 中。

在 v0.1.0 的 Windows 实机测试中，托盘后台播放网易云 MP3 的工作集中位数约为 **33 MiB**，样本连续采集 7 次。测试期间没有播放器子进程。

## 当前版本

- 左侧栏固定提供搜索、首页、发现及资料库入口，播放控件留在底部。布局参考 [Apple Music Windows 用户指南](https://support.apple.com/guide/music-windows/customize-the-apple-music-window-mus2d264e327/windows) 的资料库边栏；Kumori Music 是独立的网易云与本地音乐播放器，并非 Apple 客户端。
- 从头像菜单打开独立的「设置」窗口，可边播放边调整。输出、音质、均衡器、外观、歌词、快捷键、缓存与服务集中在六个页面。
- 均衡器可实时调节 31 Hz 至 16 kHz 的十个频段（每段 ±12 dB），支持五种预设和旁路；关闭后会保留当前曲线。
- 首页、发现、音乐库等页面原位交叉淡化，导航和播放栏不位移。歌词页按当前显示器刷新率从底部滑入／滑出；专辑和歌单详情共享网格封面，返回时缩回原卡片。歌曲列表随页面整体显示，不做逐行进场动画。
- 登录左栏扫码刷新、右栏账号密码；「设置 → 外观与行为 → 界面动画」可即时关闭动效，也遵循 Windows 减少动画和高对比度设置。
- 封面圆角采用抗锯齿透明边缘，程序图标提供九种原生尺寸。音量滑块整轨重绘，避免拖动过程中进度边界留下竖线，保留键盘、滚轮和拖动操作。
- 默认构建仍走 WASAPI，不需要 ASIO 驱动或 SDK。安装兼容驱动后，可按 [ASIO 说明](docs/ASIO.md) 构建支持 ASIO 的版本，再在「设置 → 播放与输出」选择设备。

- 在列表右下角点击圆形定位按钮可高亮当前歌曲。来源歌单和播放队列均可用于定位。
- 歌词会随窗口宽度换行，点击续行可定位播放进度。日语读音可选假名、罗马字或关闭，能够确认对应关系时会对齐原文词组。
- 搜索、歌单、专辑和歌手页在可见区域按需加载封面。歌单先显示首批歌曲，后续曲目和歌手专辑分批加载。
- Windows 11 的标题栏随主题配色。歌词页支持真正的全屏，按 F11 切换，按 Esc 退出。

## 技术栈

Rust 2024 Edition、Win32/GDI/DWM、Rodio/Symphonia/WASAPI、Windows Media Foundation、ncm-api-rs、Tokio、ureq、Serde、Windows DPAPI 和 WanaKana。

具体模块、播放与渲染流程、本地数据、构建步骤和第三方许可见[技术栈与实现说明](docs/TECH_STACK.md)。

## 原作者与许可

原项目由 [qier222](https://github.com/qier222) 和 [YesPlayMusic 贡献者](https://github.com/qier222/YesPlayMusic/graphs/contributors) 开发。此仓库为独立的 Rust 原生移植，参考 [YesPlayMusic v0.4.11](https://github.com/qier222/YesPlayMusic/releases/tag/v0.4.11) 对应的 [上游提交 `5d5fa23`](https://github.com/qier222/YesPlayMusic/commit/5d5fa23b7429c82a9932bbc2c9f6036403c5757b)。

项目采用 [MIT 许可证](LICENSE)，保留原作者 `Copyright (c) 2020-2023 qier222` 的声明。Barlow 字体使用 [SIL Open Font License 1.1](assets/fonts/OFL.txt)。Windows 发布包附带第三方依赖的版权和许可文件。在线歌曲及封面的访问由内容服务提供方和账号权限决定。

## 功能核对

| 功能 | 状态 |
| --- | --- |
| 本地音频、网易云游客播放、搜索和公开歌单 | 通过本机测试 |
| 首页封面、发现、播放队列、进度、托盘 | 通过本机测试。部分子页面仍使用原生列表布局 |
| 网易云扫码、手机号和邮箱登录 | 扫码二维码生成已实测。授权完成及手机号、邮箱登录需实际账号验证 |
| 网易云每日推荐、私人 FM、在线歌单编辑、云盘读写、播放记录、VIP 音源 | 已接入客户端逻辑，需实际账号验证 |
| MV、系统媒体键、自定义快捷键、音质、主题、缓存设置 | 已接入，完整设备与媒体覆盖仍待验证 |
| Last.fm | 已接入，需要用户自己的 API Key 和 Shared Secret 实测授权 |
| 心动模式 | 已接入网易云心动推荐；解析测试覆盖有效歌单、空收藏和推荐顺序，实际播放需网易云账号验证 |
| UnblockNeteaseMusic 备用音源、Discord Rich Presence、完整的原版分类与设置项 | 待迁移 |

## 拉取源码与构建

在 Windows x64 上安装 Rust stable 与 Windows C++ 生成工具（包括 Windows SDK），然后运行以下命令。使用 GNU 工具链时需安装 MinGW 资源编译器。

```powershell
git clone https://github.com/TheFlyFly/kumori-music.git
cd kumori-music
cargo build --release --locked
cargo test --release --locked
```

可执行文件位于 `target/release/kumori-music.exe`。
