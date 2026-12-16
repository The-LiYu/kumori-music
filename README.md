# Kumori Music

> Kumori Music 是独立开发的开源项目，与网易云音乐及其运营方无隶属、合作或背书关系。

**一款用 Rust 和 Win32 写的 Windows 原生音乐播放器。** 支持本地音乐、在线歌单、同步歌词和多人一起听。下载一个 EXE 即可运行。

## v0.1.21 源码更新

- **一起听**新增统一的入房入口，开房时可分别配置局域网、虚拟组网和 TCP 转发。点击窗口外也可保留房间窗口。
- **房间音源**可由房主通过 LX 取音。成员使用房主提供的播放地址，无需导入相同的脚本。LX 不可用时，各端改用自己的在线来源。
- **单人播放**可在「设置 → 授权曲库」开启「单人播放优先使用 LX」。开关默认关闭，开启后优先使用 LX，不可用时回退至常用在线来源。
- **无损起播**更早探测 FLAC。切歌可接续已经发出的预载请求，后台预载超时后正式播放会重试。

详见[更新记录](CHANGELOG.md)。

### Windows x64 下载

**[下载 Windows x64 EXE](https://github.com/TheFlyFly/kumori-music/releases/download/v0.1.16/Kumori-Music-v0.1.16-Windows-x64.exe)** · [发布页与校验值](https://github.com/TheFlyFly/kumori-music/releases/tag/v0.1.16) · [源码 ZIP](https://github.com/TheFlyFly/kumori-music/releases/download/v0.1.16/Kumori-Music-v0.1.16-Source.zip) · [更新记录](CHANGELOG.md)

v0.1.16 新增可选「端口分流」，并合入统一入房、虚拟组网自动端口和一起听通知。[本次更新](CHANGELOG.md#v0116--2026-12-16)

![Kumori Music v0.1.8 深色首页，显示两排演示歌单，以及底部封面、进度和音量控件](docs/media/home.png)

## 来由

这个项目从 [YesPlayMusic v0.4.11](https://github.com/qier222/YesPlayMusic/releases/tag/v0.4.11) 的界面和听歌流程出发，用 Rust 重新实现为一个独立的 Windows 原生程序。保留封面浏览、搜索和歌词等熟悉的入口，再接上本地曲库、Windows 媒体键、托盘和音频设备设置。

## 能做什么

| 功能 | 用法 |
| --- | --- |
| 本地音乐 | 「音乐库 → 本地」导入文件或文件夹，读取曲目信息和封面。同目录下同名的 LRC 可以显示同步歌词。 |
| 在线音乐 | 搜索歌曲、歌手和专辑，浏览歌单。登录后可访问账号曲库、收藏和心动模式。音源和 MV 受账号权限与服务状态影响。 |
| 同步歌词 | 点击播放栏封面或上箭头打开，原文、译文和可用读音一起显示。高亮随播放滚动，点某句可跳转，按 F11 可全屏。 |
| 输出与均衡器 | 下载版默认使用 WASAPI。「设置 → 播放与输出」可选设备；「均衡器」提供 31 Hz 至 16 kHz 十段调节、±12 dB 和五种预设。 |
| 日常控制 | 支持 Windows 媒体键、可配置全局快捷键、托盘和 Last.fm 播放记录同步。设置可以单独打开，播放不用停。 |
| 在线边下边播 | MP3、FLAC、WAV、Ogg 在已有可解码数据时开始；需要完整文件的音源会回退整曲加载。支持预取下一首，未下载完成的内容不当成完整缓存。 |
| 本地响度均衡 | 「设置 → 播放与输出」可选使用本地文件的 ReplayGain 标签，默认关闭，保留原音频文件与 EQ。 |
| 一起听 | 局域网或已有的异地 TCP 转发/虚拟组网。房主控制队列与进度，成员可聊天、点歌，房主可转让。 |

## 多人一起听教程

### 房主创建房间

1. 如需让房间使用 LX，先打开「设置 → 授权曲库 → 导入并启用 LX 音源…」，选择有权使用的本地脚本。公开源码构建的版本需要房主自行导入。
2. 点击播放器右下角的耳机图标，再点「创建房间」。根据大家的网络选择以下一种方式。

   | 场景 | 房主怎么填 |
   | --- | --- |
   | 同一 Wi-Fi 或局域网 | 选「局域网」，使用房主的局域网 IPv4 和端口，例如 `192.168.1.20:48370`。 |
   | 异地且已在同一虚拟组网 | 选「异地联机 → 虚拟组网」，填房主的虚拟 IPv4。省略端口时由系统分配。 |
   | 异地且已有 TCP 转发 | 选「异地联机 → TCP 转发」，分别填隧道映射的本机监听地址和朋友实际访问的对外地址。 |

3. 创建成功后点「复制邀请」，把完整邀请私发给朋友。邀请包含入房密钥。

### 成员入房和点歌

1. 朋友打开耳机图标，将完整邀请粘贴到「加入房间」，再点击「加入房间」。三种网络方式都使用这个入口。
2. 房主选歌后，成员会同步播放进度。房主控制播放和暂停，成员可以调本机音量、聊天和提交点歌。
3. 成员选中曲目后提交点歌。房主可以在房间或播放器的点歌提示里批准或拒绝，批准后曲目进入共享队列。

下面的动图展示了点歌和审批流程。

![一起听演示：点击耳机打开房间，查看在线成员和聊天；成员申请歌曲，房主接受，歌曲进入房间队列](docs/media/together-listen.gif)

*Windows v0.1.16 原生界面，使用离线演示数据，无音轨。* [采集说明](docs/media/SOURCES.md#一起听动图v0116)

同一房间建议使用相同版本的客户端。连接不上时，先核对房主是否仍在线，以及邀请中的地址是否能从成员的电脑访问。虚拟组网和 TCP 转发的具体配置见[异地连接指南](docs/REMOTE.zh-CN.md)。

**[端口分流](docs/PORT-SPLIT.zh-CN.md)** 可选且默认关闭。保留一个已有 Sakura 公网 TCP 入口，把「一起听」和 Minecraft Java 的连接发往同一台电脑上的两个本机端口。分流器由同一 EXE 单独运行，不是通用代理，不会自动改隧道，也不支持基岩版 UDP 或跨电脑后端。

- **房间加密**：参与者与开房电脑上的房间服务之间用 Noise 认证加密。开房电脑负责解密并转发，所以不是房间成员之间的群组端到端加密。即使转让房主，连接服务仍在最初开房的电脑。中间的纯 TCP 转发可观察地址、包长和时序；完整邀请含入房密钥，请私下分享。
- **音频来源**由每个客户端直接访问。使用 LX 时，房主共享播放地址，脚本文件和账号凭据保留在本机。房间里的 `ms` 显示到当前房主的网络往返延迟。
- **没有内置中继**：Kumori 不配置路由器、防火墙或公网端口。双方都没有可达入口时，仍需要已有的组网或由有权限的人管理的转发节点。

## 界面与动效

演示取自 **v0.1.8 在 Windows 上运行时的原生绘制帧**。封面、曲目及歌词都是离线演示素材。GIF 经过缩放与压缩，不作为实际帧率测试。[采集说明](docs/media/SOURCES.md)

### 歌单封面展开与返回

点击歌单，封面会边放大边移到详情左上角，页面四边随之展开。点击左上角返回，或按 Alt + ←，封面沿原路缩回。正文和底部播放栏不会被拉伸。

![打开《夜色磁带》歌单时封面放大并移到左上角，随后从详情页缩回原卡片的动画](docs/media/playlist-motion.gif)

[查看歌单详情静图](docs/media/playlist.png)

### 歌词跟随播放滚动

播放到下一句时，歌词平滑上移，高亮停在屏幕中线往上一行。手动看过其他歌词后，界面可以恢复跟随播放。

![同步歌词逐句换行时，歌词列向上平滑滚动，左侧封面与播放控件保持原位](docs/media/lyrics-scroll.gif)

[查看歌词静图](docs/media/lyrics.png)

在「设置 → 外观与行为 → 界面动画」可选择跟随系统、始终开启或关闭。「始终开启」只作用于 Kumori，不会修改 Windows 设置。

### 独立设置窗口

不用离开播放页面，就能打开设置调十段均衡器。预设可以一键切换，也可以单独拖动每一段。

![Kumori Music 独立设置窗口，显示十段均衡器、预设以及各频段增益数值](docs/media/equalizer.png)

## 安装与升级

1. 到 [Releases](https://github.com/TheFlyFly/kumori-music/releases)，下载 Windows x64 EXE，直接运行，不用解压。普通用户不需要下载源码 ZIP。
2. 升级时先从系统托盘退出旧版，再打开新 EXE。同一 Windows 用户的曲库和设置保存在 `%LOCALAPPDATA%\Qingyin`，无需迁移。账号登录状态由 Windows DPAPI 加密保存。
3. 想看版本号或找到项目和作者入口，打开「头像 → 设置 → 关于」。

### 可选 ASIO 输出

普通下载版只需 Windows 系统音频设备。若要使用专业声卡的 ASIO，需安装声卡厂商的匹配驱动，并准备 LLVM（含 libclang）和 Steinberg ASIO SDK，按 [ASIO 构建指南](docs/ASIO.md) 自行编译。可选构建保留 WASAPI；项目不附带 ASIO SDK 或驱动。

## 从源码构建

用 Windows x64、Git、Rust stable、Visual Studio C++ 生成工具和 Windows SDK。想复现某个发布版，优先下载发布页上同版的 Source ZIP。

```powershell
git clone https://github.com/TheFlyFly/kumori-music.git
cd kumori-music
cargo test --locked
cargo build --release --locked
```

从源码 ZIP 构建时，解压后在 `Cargo.toml` 所在目录执行最后两条。默认输出 `target\release\kumori-music.exe`。首次构建会获取锁定的依赖。更多见[技术栈与实现说明](docs/TECH_STACK.md)。

## 功能核对

- Windows 自动化测试覆盖封面过渡、歌词、设备路由、均衡器、扫码、房间同步与分流。分流测试在隔离回环上使用 Java 状态协议样例和加密一起听客户端，没有使用真实 Sakura 隧道或进行实机游戏联测。界面演示不代表所有显卡、显示器或专业声卡的实际表现。
- 在线音源和歌单功能受服务与账号权限影响。Last.fm 同步需要自己的 API Key 与 Shared Secret。

## 致谢与许可

感谢 [qier222](https://github.com/qier222) 与 [YesPlayMusic 贡献者](https://github.com/qier222/YesPlayMusic/graphs/contributors)。本项目是独立的 Rust 移植，参考 [YesPlayMusic v0.4.11 的源代码](https://github.com/qier222/YesPlayMusic/commit/5d5fa23b7429c82a9932bbc2c9f6036403c5757b)，不是上游官方发行版。

项目使用 [MIT 许可证](LICENSE)，并保留上游 Copyright (c) 2020-2023 qier222 的声明。另见 [Barlow 字体许可](assets/fonts/OFL.txt)、[WanaKana 许可](assets/WanaKana-LICENSE.txt)及[第三方组件与许可清单](assets/THIRD-PARTY-NOTICES.txt)。
