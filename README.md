# Kumori Music

一款用 Rust 和 Win32 编写的 Windows 音乐播放器。在同一个窗口里听本地音乐、浏览网易云歌单、看同步歌词和 MV。无需安装 Electron、WebView2 或 Node.js。

**[下载 Windows x64 版](https://github.com/TheFlyFly/kumori-music/releases/latest)** · [查看更新记录](CHANGELOG.md) · [下载本版源码 ZIP](https://github.com/TheFlyFly/kumori-music/releases/download/v0.1.8/Kumori-Music-v0.1.8-Source.zip) · [ASIO 构建指南](docs/ASIO.md)

## 下载与使用

1. 打开 [Releases](https://github.com/TheFlyFly/kumori-music/releases)，下载以 `Windows-x64.exe` 结尾的程序。普通用户不需要下载 Source。
2. 直接运行下载的 EXE，不用解压或安装。图标、字体和第三方许可已经嵌入，源码与开发文档另有 ZIP。
3. 升级前请从托盘菜单退出旧版。同一 Windows 用户的曲库和设置保存在 `%LOCALAPPDATA%\Qingyin`，无需复制到新目录。网易云和 Last.fm 登录状态由 Windows DPAPI 加密保存。

**声音输出**：下载版使用 Windows WASAPI，不需要安装 ASIO 驱动或开发工具。使用专业声卡时，如需 ASIO，请按[可选构建指南](docs/ASIO.md)准备驱动和 SDK 并自行编译。两种输出都可使用均衡器；MV 由 Windows Media Foundation 单独播放。

## v0.1.8 更新

| 想做什么 | 从哪里开始 |
| --- | --- |
| 调音质、换输出设备 | 头像 → 设置 → 播放与输出。独立设置窗口可在播放时保持打开。 |
| 调均衡器 | 设置 → 均衡器。31 Hz 至 16 kHz 共十段，每段 ±12 dB；可切换平直、低音、人声、摇滚和夜间预设。关闭后保留当前曲线。 |
| 进入或退出歌单 | 在首页、发现、音乐库点开歌单、专辑或歌手封面，封面放大并移到详情页左上角，周围四边同时展开，正文保持原尺寸。用左上角返回或 Alt + ← 原路缩回。顶部导航和底部播放栏留在原处，不叠加整页淡入淡出，也不逐行弹出歌曲。 |
| 关于与项目链接 | 头像 → 设置 → 关于。可查看版本号、在抖音搜索作者的抖音号 TheFlyFly，或直达 B 站空间和 GitHub 项目。抖音网页搜索可能需要登录。 |
| 开关动画 | 设置 → 外观与行为 → 界面动画。默认跟随系统。Windows 关闭动画时，可选「始终开启」让 Kumori 单独播放动效，不影响其他应用；高对比度模式下仍停用动画。 |
| 登录网易云 | 头像 → 登录。左侧扫码并可刷新二维码，右侧输入手机号或邮箱；手机号可用短信验证码。 |
| 听心动推荐 | 登录后打开音乐库 → 更多 → 心动模式。从「我喜欢的音乐」选一首种子曲目向网易云请求推荐。空收藏或请求失败不会替换原队列。 |

本版让封面真正随页面一起放大，并移除了点击后的 88 毫秒等待。歌词高亮上移一行，逐句平滑滚动。保留 v0.1.5 的独立设置、均衡器、歌手圆角卡片及音量条修复。完整改动见[更新记录](CHANGELOG.md)。

## 常用操作

- **歌词**：点击播放栏封面或上箭头展开。当前原文对齐到屏幕中线往上一行，随换句平滑滚动。滚轮可浏览其他歌词，停止滚动 4 秒后恢复跟随；点击歌词或拖动进度条直接跳转，不滚过中间所有句子。动画遵循「界面动画」的设置。F11 切换全屏，Esc 退出全屏或收起歌词。
- **定位歌曲**：点击列表右下角的定位按钮，回到当前歌曲在来源歌单或播放队列中的位置。
- **后台播放**：最小化保留任务栏按钮，点击 × 默认收进系统托盘。可在「设置 → 外观与行为」更改关闭行为。右键托盘图标可退出程序。

## 拉取源码与构建

若要复现某个发布版本，请下载**同一版本的 Source ZIP** 后解压，在包含 `Cargo.toml` 的目录打开 PowerShell。也可直接克隆主分支。准备 Git、Rust stable（2024 Edition）、Visual Studio C++ 生成工具和 Windows SDK；GNU 工具链需要 MinGW 资源编译器。

```powershell
git clone https://github.com/TheFlyFly/kumori-music.git
cd kumori-music
cargo test --locked
cargo build --release --locked
```

已下载源码 ZIP 时，跳过前两行即可。首次编译会联网获取锁定的依赖。默认生成 `target\release\kumori-music.exe`。技术栈、目录结构、数据路径和验证方法见[实现说明](docs/TECH_STACK.md)。

## 功能核对

- 本地音频、网易云游客播放、搜索、公开歌单和托盘等基础功能在早期版本做过 Windows 实机测试，不能据此推断新版本在每种设备上的表现。
- v0.1.8 自动化测试覆盖封面像素、四边展开与返回、歌词跟随、设备路由、均衡器和扫码状态。Windows 正式下载由 GitHub Actions 重新构建。不同刷新率设备的实际帧率、真实账号登录与专业声卡输出仍需实机验证。
- 网易云、MV、VIP 音源、云盘、在线歌单编辑等功能受账号权限、网络和服务状态影响。Last.fm 需要自己的 API Key 和 Shared Secret。
- 未迁移 UnblockNeteaseMusic 备用音源、Discord Rich Presence 和原版的全部分类及设置项。

## 原作者与许可

Kumori Music 是独立的 Rust 原生移植，界面和功能参考 [qier222](https://github.com/qier222) 及 [YesPlayMusic 贡献者](https://github.com/qier222/YesPlayMusic/graphs/contributors) 的 [YesPlayMusic v0.4.11](https://github.com/qier222/YesPlayMusic/releases/tag/v0.4.11)（[上游提交](https://github.com/qier222/YesPlayMusic/commit/5d5fa23b7429c82a9932bbc2c9f6036403c5757b)）。

项目采用 [MIT 许可证](LICENSE)，保留原作者 Copyright (c) 2020-2023 qier222 的声明。另见 [Barlow 字体许可](assets/fonts/OFL.txt)、[WanaKana 许可](assets/WanaKana-LICENSE.txt)及[默认 Windows 版第三方组件与许可](assets/THIRD-PARTY-NOTICES.txt)。
