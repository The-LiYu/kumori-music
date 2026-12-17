# Kumori Music

> Kumori Music 是独立开发的开源项目，与网易云音乐及其运营方无隶属、合作或背书关系。

**一款用 Rust 和 Win32 写的 Windows 原生音乐播放器。** 支持本地音乐、在线歌单、同步歌词和多人一起听。下载一个 EXE 即可运行。

### Windows x64 下载

**[下载 Windows x64 EXE](https://github.com/TheFlyFly/kumori-music/releases/download/v0.1.21/Kumori-Music-v0.1.21-Windows-x64.exe)** · [发布页与校验值](https://github.com/TheFlyFly/kumori-music/releases/tag/v0.1.21) · [源码 ZIP](https://github.com/TheFlyFly/kumori-music/releases/download/v0.1.21/Kumori-Music-v0.1.21-Source.zip) · [更新记录](CHANGELOG.md)

v0.1.21 优化一起听分步开房与 LX 音源支持，并改进无损预载起播与登录提示。[本次更新](CHANGELOG.md#v0121--2026-12-16)

- **一起听**新增统一的入房入口，开房时可分别配置局域网、虚拟组网和 TCP 转发。点击窗口外也可保留房间窗口。
- **房间音源**可由房主通过 LX 取音。成员使用房主提供的播放地址，无需导入相同的脚本。LX 不可用时，各端改用自己的在线来源。
- **单人播放**可在「设置 → 授权曲库」开启「单人播放优先使用 LX」。开关默认关闭，开启后优先使用 LX，不可用时回退至常用在线来源。
- **无损起播**更早探测 FLAC。切歌可接续已经发出的预载请求，后台预载超时后正式播放会重试。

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

以下按当前 [Windows 正式下载版 v0.1.16](https://github.com/TheFlyFly/kumori-music/releases/tag/v0.1.16) 的按钮和界面演示。建议房主与成员使用同一版本，不必为了开房额外导入音源。

**房主**点播放器右下角、定位键上方的耳机，按下面的网络选一条。房间创建成功后点「复制邀请」，把**完整邀请私发**给朋友。

**成员**点同一个耳机，直接把完整邀请粘到「加入房间」，不用切换模式、填本机端口或单独粘公网地址。

[局域网](#1-局域网同一-wi-fi-或路由器) · [虚拟网卡](#2-虚拟网卡异地但已组网) · [TCP 转发 / Sakura](#3-tcp-转发已有-sakura-隧道或路由映射) · [端口分流](#4-端口分流仅用于同机共用一个公网入口) · [房间界面](#房间界面与点歌)

### 1. 局域网：同一 Wi-Fi 或路由器

1. 确认两台电脑在同一私有子网，并且网络允许设备间互访。访客 Wi-Fi 有时会隔离设备。
2. 房主选「局域网」。核对本机局域网 IPv4 和端口，例如 `192.168.50.25:48370`。不清楚地址时，可在房主电脑运行 `ipconfig`，看当前连接的 Wi-Fi 或以太网的「IPv4 地址」，不是默认网关。
3. 点「创建房间」，复制邀请给同网的朋友。

![局域网：选择局域网，填写房主的 LAN 地址，然后创建房间](docs/media/together-lan.gif)

### 2. 虚拟网卡：异地但已组网

1. 房主和成员先接入同一个已授权的虚拟网络，确认成员能访问房主的虚拟网卡。
2. 房主选「异地联机 → 虚拟组网」，填**房主的虚拟网卡 IPv4**，不用填公网 IP。只填 IPv4 即可由系统分配监听端口；也可手填 `IPv4:端口`。
3. 点「创建房间」，发送完整邀请。成员保持虚拟网络在线，再粘贴邀请加入。

| 虚拟网络工具 | 房主去哪里找 IPv4 |
| --- | --- |
| [Radmin VPN](https://www.radmin-vpn.com/help/) | 在同一个 Radmin 网络内，查看房主设备的 Radmin IPv4。 |
| [Tailscale](https://tailscale.com/docs/reference/tailscale-cli#ip) | 在房主电脑查看 Tailscale IPv4，例如执行 `tailscale ip -4`。访问规则需允许成员连接房主。 |
| [ZeroTier](https://docs.zerotier.com/networks/) | 两台设备加入同一个私有网络并获得授权；取房主成员条目的 **Managed IPv4**。 |

三种工具在 Kumori 内走同一个入口，不用同时安装。下图演示的是 Kumori 的填写方式，图中的 `192.0.2.24` 是占位地址，请换成自己的虚拟 IPv4。

![虚拟网卡：选择异地联机和虚拟组网，只填房主的虚拟 IPv4](docs/media/together-virtual.gif)

### 3. TCP 转发：已有 Sakura 隧道或路由映射

1. 若只给一起听使用，把**已有且有权管理的 TCP 隧道**指向房主的 Kumori 监听地址。同一电脑运行 Sakura 和 Kumori 时，本地目标示例为 `127.0.0.1:48370`。若使用路由器转发，填实际的内网目标，不填回环地址。
2. 房主选「异地联机 → TCP 转发」：「本机监听地址」填隧道的**本地目标**；「对外入口」填转发工具给的**公网主机名或 IPv4 和端口**，例如 `room.example.org:4437`，不加 `https://`。对外端口与本地端口可以不同。
3. 创建房间并发送完整邀请。朋友不用填 Sakura 本地配置，也不用安装 Sakura 客户端，只要有权限连到该入口。参见 [SakuraFrp 的 TCP 转发手册](https://doc.natfrp.com/frpc/manual#tcp-%E9%9A%A7%E9%81%93)。

![TCP 转发：区分本机监听地址和 Sakura 的公网对外入口](docs/media/together-tcp.gif)

### 4. 端口分流：仅用于同机共用一个公网入口

只有 **Minecraft Java 服务端、Kumori 和 Sakura 都在同一台电脑**，并且两种服务要共用同一个公网 TCP 入口时才需要分流。房主在「异地联机 → 端口分流」打开并启动分流器，把原 Sakura 隧道的本地目标指向分流入口（默认 `127.0.0.1:47389`）。公网地址和端口保留。Kumori 开房时仍填自己的监听目标（默认 `127.0.0.1:48370`）和原公网入口；Minecraft 用游戏实际监听端口，默认示例是 `25565`。玩家继续在 Minecraft 填原公网地址，Kumori 成员粘贴完整分流房间邀请。

![端口分流：先选端口分流，再识别 Sakura 公网入口和 Kumori 本机目标](docs/media/together-split.gif)

[分流完整步骤](docs/PORT-SPLIT.zh-CN.md)。Kumori 不会替你创建或修改隧道；停止分流或重启隧道会中断经过该入口的连接。不适用于基岩版 UDP，也不转发到另一台电脑。

### 房间界面与点歌

左边是在线人数和成员，房主在最上方；右边是聊天、退出和点歌区。成员可以选中一首曲目后点歌，房主批准后进入共享队列。播放、暂停和进度由房主同步，各端在本机播放音源，成员可独立调音量。收起房间面板不会离房；要离开，请点「退出房间」。转让控播后，最初开房的电脑仍需保持运行。

![一起听房主界面：左侧在线成员，右侧聊天、点歌审批和房间操作](docs/media/together-room.png)

![一起听界面：查看成员和聊天、成员点歌、房主批准以及共享队列](docs/media/together-listen.gif)

*教程使用 Windows v0.1.16 原生界面与合成数据。地址仅为示例，未展示真实账号或完整邀请码。* [采集说明](docs/media/SOURCES.md)。

连不上时，先确认房主仍在房间，并用**完整邀请**重试。局域网看设备是否可互访，虚拟组网看两侧是否在线，TCP 转发看隧道是否通到房主在房间里显示的监听地址。Kumori 没有内置公网中继，也不会改防火墙。详见[异地连接指南](docs/REMOTE.zh-CN.md)。

> 参与设备与最初开房的电脑之间使用 Noise 认证加密。最初开房电脑需要解密并转发房间消息，不是成员之间的群组端到端加密。进度条上方的 `ms` 是网络往返延迟，不是实际出声差。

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

### 自定义窗口主题

打开「设置 → 外观与行为 → 自定义主题」。这里的浅色、深色、跟随系统与外观首页使用同一个主题开关。浅色与深色分别保存背景图片、图片可见度和磨砂强度，不再提供自定义调色板。使用「原图更清楚」＋「极轻」可保留更多图片细节。导入的图片也用于歌词播放页；左侧保留歌曲真实封面。未导入或无法读取时回退到原来的背景和封面取色。

可导入本地 PNG、JPEG、静态 WebP（最多 24 MiB、最长边 4096、最多 1200 万像素）。应用只保存最长边 1440 像素的本地副本，不保留原图路径、相机信息或定位信息，不上传文件。移除只清理应用自己的副本；切换浅色、深色不会删除另一套图。Windows 关闭透明效果时仍保留主动导入的图，关闭额外模糊；高对比度下不渲染图片。
