# Kumori Music

一款用 Rust 和 Win32 编写的 Windows 音乐播放器。在同一个窗口里听本地音乐、浏览网易云歌单、看同步歌词和 MV。无需安装 Electron、WebView2 或 Node.js。

**[下载 Windows x64 版](https://github.com/TheFlyFly/kumori-music/releases/latest)** · [查看更新记录](CHANGELOG.md) · [源码 ZIP](https://github.com/TheFlyFly/kumori-music/archive/refs/heads/main.zip) · [ASIO 构建指南](docs/ASIO.md)

## 下载与使用

1. 打开 [Releases](https://github.com/TheFlyFly/kumori-music/releases)，选择以 `Windows-x64.zip` 结尾的压缩包。普通用户不用下载 Source。
2. 解压后运行 **Kumori Music.exe**。从 v0.1.5 开始，软件包只放这一个程序，图标、字体和许可文本已经嵌入。源码和开发文档单独打包。
3. 升级前请从托盘菜单退出旧版。同一 Windows 用户的曲库和设置保存在 `%LOCALAPPDATA%\Qingyin`，无需复制到新目录。网易云和 Last.fm 登录状态由 Windows DPAPI 加密保存。

**声音输出**：下载版使用 Windows WASAPI，不需要安装 ASIO 驱动或开发工具。使用专业声卡时，如需 ASIO，请按[可选构建指南](docs/ASIO.md)准备驱动和 SDK 并自行编译。两种输出都可使用均衡器；MV 由 Windows Media Foundation 单独播放。

## v0.1.5 更新

| 想做什么 | 从哪里开始 |
| --- | --- |
| 调音质、换输出设备 | 头像 → 设置 → 播放与输出。独立设置窗口可在播放时保持打开。 |
| 调均衡器 | 设置 → 均衡器。31 Hz 至 16 kHz 共十段，每段 ±12 dB；可切换平直、低音、人声、摇滚和夜间预设。关闭后保留当前曲线。 |
| 进入或退出歌单 | 在首页、发现、音乐库点开歌单、专辑或歌手封面，正文从卡片展开。用左上角返回或 Alt + ← 缩回原位。顶部导航和底部播放栏留在原处，不叠加整页淡入淡出，也不逐行弹出歌曲。 |
| 开关动画 | 设置 → 外观与行为 → 界面动画。开启时也会遵循 Windows 的动画与高对比度设置。 |
| 登录网易云 | 头像 → 登录。左侧扫码并可刷新二维码，右侧输入手机号或邮箱；手机号可用短信验证码。 |
| 听心动推荐 | 登录后打开音乐库 → 更多 → 心动模式。从「我喜欢的音乐」选一首种子曲目向网易云请求推荐。空收藏或请求失败不会替换原队列。 |

这次还统一了关注与搜索页的歌手卡片，调整了歌词页从底部滑入、滑出的节奏，修正音量条拖动残线及封面圆角锯齿。完整改动见[更新记录](CHANGELOG.md)。

## 常用操作

- **歌词**：点击播放栏封面或上箭头展开。点击歌词或换行后的续行跳转，F11 切换全屏，Esc 退出全屏或收起歌词。日语读音可显示假名、罗马字或关闭。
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
- v0.1.5 对卡片展开与返回、设备路由、均衡器、扫码状态和圆角绘制等逻辑进行了自动化测试。实际动画流畅度、账号登录与心动推荐、专业声卡输出仍需对应显示器、账号及硬件验证。
- 网易云、MV、VIP 音源、云盘、在线歌单编辑等功能受账号权限、网络和服务状态影响。Last.fm 需要自己的 API Key 和 Shared Secret。
- 未迁移 UnblockNeteaseMusic 备用音源、Discord Rich Presence 和原版的全部分类及设置项。

## 原作者与许可

Kumori Music 是独立的 Rust 原生移植，界面和功能参考 [qier222](https://github.com/qier222) 及 [YesPlayMusic 贡献者](https://github.com/qier222/YesPlayMusic/graphs/contributors) 的 [YesPlayMusic v0.4.11](https://github.com/qier222/YesPlayMusic/releases/tag/v0.4.11)（[上游提交](https://github.com/qier222/YesPlayMusic/commit/5d5fa23b7429c82a9932bbc2c9f6036403c5757b)）。

项目采用 [MIT 许可证](LICENSE)，保留原作者 Copyright (c) 2020-2023 qier222 的声明。另见 [Barlow 字体许可](assets/fonts/OFL.txt)、[WanaKana 许可](assets/WanaKana-LICENSE.txt)及[默认 Windows 版第三方组件与许可](assets/THIRD-PARTY-NOTICES.txt)。
