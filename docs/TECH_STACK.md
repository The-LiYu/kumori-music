# 技术栈与实现说明

Kumori Music 是面向 Windows x64 的原生音乐播放器。项目采用 Rust 2024 Edition，界面与工作流参考 YesPlayMusic v0.4.11。桌面界面由 Win32 窗口和控件构成，布局、绘制、播放控制和服务接入均在原生进程内完成。

## 技术选型

| 层级 | 组件 | 用途 |
| --- | --- | --- |
| 语言与工具链 | Rust stable、Cargo、Cargo.lock | 编译 Windows x64 可执行文件，锁定依赖和网易云 SDK 的 Git 修订 |
| Windows 界面 | windows-sys 0.61、Win32、GDI、DWM | 窗口消息、布局、自绘按钮、双缓冲绘制、Win11 标题栏配色、托盘和每显示器 DPI |
| 媒体集成 | windows 0.54、Windows Media Foundation、System Media Transport Controls | MV 播放窗口、系统媒体按键、曲目信息与播放状态 |
| 音频 | Rodio 0.21、Symphonia、CPAL/WASAPI、可选 ASIO | 容器与音频解码、输出到 Windows 音频设备、暂停和进度定位 |
| 元数据与封面 | Lofty 0.22、image 0.25 | 读取本地音频标签和嵌入封面，解码 JPEG、PNG、WebP，生成不同尺寸的缩略图 |
| 网易云与 HTTP | ncm-api-rs、Tokio、ureq、url | 歌单、搜索、歌手、专辑、账号等接口，以及歌词、图片和音频请求 |
| 歌词 | LRC、WanaKana 5 | 同步时间戳、译文与读音，日语罗马字转平假名 |
| 数据与账号 | Serde、serde_json、tempfile、Windows DPAPI | 保存曲库和设置，写入临时音频与缓存，加密网易云和 Last.fm 登录状态 |
| 局域网房间 | if-addrs、标准库 TCP、snow 0.10 | 私网接口与子网校验、固定开房端公钥与预共享密钥、逐连接 Noise 认证加密；与网易云音源独立 |
| 登录与听歌记录 | qrcode、Last.fm API、md-5 | 生成网易云登录二维码、授权 Last.fm、签名请求和提交听歌记录 |
| 构建与资源 | embed-resource 3、Windows SDK 或 MinGW | 编译资源脚本并嵌入清单、图标、对话框和许可文本 |

## 运行结构

Windows 主线程处理消息循环、导航、播放状态和绘制。网络、封面和文件读取等工作交给后台任务。后台结果经通道和自定义 Win32 消息送回主线程。搜索、播放和详情页使用请求编号识别过期结果，切歌或切换页面后，晚到的结果不会覆盖当前界面。

| 路径 | 职责 |
| --- | --- |
| [src/main.rs](../src/main.rs) | 程序入口 |
| [src/ui.rs](../src/ui.rs) | 消息循环、应用状态、歌单导航、播放队列、后台结果和托盘 |
| [src/ui/native.rs](../src/ui/native.rs) | Win32 控件、DPI、主题、窗口标题栏、双缓冲绘制和浮动定位按钮 |
| [src/ui/cover_motion.rs](../src/ui/cover_motion.rs) 和 [cover_transition.rs](../src/ui/cover_transition.rs) | 卡片裁切、容器缩放、原路返回与中途反转；普通页面淡化和卡片转场互斥 |
| [src/ui/lyrics_transition.rs](../src/ui/lyrics_transition.rs) 和 [settings.rs](../src/ui/settings.rs) | 歌词页上下滑动、显示器计时与独立设置窗口 |
| [src/music/output.rs](../src/music/output.rs) 和 [equalizer.rs](../src/music/equalizer.rs) | WASAPI 与可选 ASIO 设备路由、十段频率调节与旁路 |
| [src/netease/intelligence.rs](../src/netease/intelligence.rs) | 心动模式歌单识别、种子选择和推荐曲目解析 |
| [src/ui/pages.rs](../src/ui/pages.rs) | 歌单、专辑和歌手详情布局，歌曲行、歌词换行、注音布局与点击命中 |
| [src/ui/search.rs](../src/ui/search.rs) 和 [src/ui/search_native.rs](../src/ui/search_native.rs) | 搜索分类与请求、分组结果、封面和自绘交互 |
| [src/ui/seekbar.rs](../src/ui/seekbar.rs) | 播放和歌词页共用的进度条，进度、绘制与点击共用同一套坐标 |
| [src/music.rs](../src/music.rs) 和 [src/music/lyric_reading.rs](../src/music/lyric_reading.rs) | 曲目类型、本地导入、音频解码与输出、文件缓存、歌词合并与日语读音匹配 |
| [src/netease.rs](../src/netease.rs) | 网易云接口、账号状态、各类在线曲目来源、分页和音源查询 |
| [src/covers.rs](../src/covers.rs) | 远端和本地封面读取、缩放与解码 |
| [src/lastfm.rs](../src/lastfm.rs) | Last.fm 授权、请求签名、播放上报 |
| [src/ui/media_keys.rs](../src/ui/media_keys.rs) 和 [src/ui/video.rs](../src/ui/video.rs) | Windows 系统媒体控制与 Media Foundation MV 播放 |

### 界面和内存

- 控件尺寸根据当前显示器 DPI 计算。GDI 在内存缓冲区绘制，再将需要更新的区域复制到窗口。进度更新可局部重绘，拖动窗口尺寸时统一刷新控件位置。
- 大歌单先加载最多 48 首，再按原顺序分批补齐。后续曲目详情每批最多 100 个 ID。歌手专辑独立分页，专辑区可在热门歌曲加载后继续追加内容。
- 封面按可见范围请求并限制并发数，使用与显示尺寸对应的缩略图。图片下载和解码均有大小限制。窗口最小化到任务栏或收进托盘时会释放部分图片资源，恢复后按需重新获取。
- 进程保留当前播放所需的资源，并在窗口可见或后台时采用不同的进度更新频率。音频下载采用固定大小缓冲区写入文件。

### 播放、定位和歌词

1. 本地歌曲由文件路径标识，在线歌曲和歌单由网易云 ID 标识。播放队列保留曲目顺序、当前位置和已知的来源歌单。
2. 本地音频直接交给 Rodio 解码。在线歌曲根据登录状态和音质查询可用地址，通过 HTTP 写入临时文件。可渐进解码的容器先等待 32 KiB 数据，再由独立工作线程解码出有界 PCM 块；音频回调不读取网络或磁盘。短响应、其他封装和探测失败仍可走完整文件路径。临时欠载填充静音、冻结实际曲目位置，断流不会提交缓存。音源可用性取决于服务端和账号权限。
3. 点击列表右下角的定位按钮时，先查找当前列表，再尝试加载所保存的来源歌单。大歌单会在后续批次到达时继续查找。来源无法找到时在播放队列定位。这个过程只改变浏览位置和歌曲高亮。
4. 歌词的原文、翻译和读音按时间戳合并，并支持同一原文行的多个时间戳与 LRC 偏移。渲染器按实际列宽计算换行、字幕高度与点击区域。日语在可确认对应关系时把假名或罗马字放在词组上方，其他情况按整句显示已有读音。

## 本地数据和发布内容

默认数据目录为 %LOCALAPPDATA%\Qingyin。开发或测试时，可通过 QINGYIN_DATA_DIR 指定独立目录。

| 文件或目录 | 保存内容 |
| --- | --- |
| library.json | 本地歌曲路径、收藏、播放队列、播放位置、音量和偏好设置 |
| session.dat | 由 Windows DPAPI 加密的网易云登录状态 |
| lastfm.dat | 由 Windows DPAPI 加密的 Last.fm 授权状态 |
| audio-cache/ | 本机可清理的音频磁盘缓存，按账号、歌曲和音质区分缓存项 |

曲库与长期缓存通过目标目录中的临时文件写入，再提交为正式文件。Windows x64 软件以独立 EXE 交付，源码 ZIP 单独提供。可执行文件的 Windows RCDATA 资源 102–105 分别内嵌项目与上游 MIT 许可、Barlow 字体许可、WanaKana 许可、[默认版第三方许可清单](../assets/THIRD-PARTY-NOTICES.txt)。修改依赖时应同步复核清单。源码 ZIP 由对应提交直接打包，含 Cargo.lock、代码、资源和文档，不含可执行文件、账号资料、缓存、调试产物或 ASIO SDK。

## 构建和验证

准备 Git 和 Rust stable。默认 Windows MSVC 路径需要 Visual Studio C++ 生成工具和 Windows SDK。GNU 路径需要可用的 MinGW 工具链，其中包括资源编译器。本项目此前的 Windows x64 实测发布包使用 GNU 工具链生成。

~~~powershell
git clone https://github.com/TheFlyFly/kumori-music.git
Set-Location kumori-music
cargo fmt --check
cargo test --release --locked
cargo build --release --locked
~~~

输出文件为 target/release/kumori-music.exe。显式启用 GNU 目标时，可使用 cargo build --release --locked --target x86_64-pc-windows-gnu，输出位于 target/x86_64-pc-windows-gnu/release/kumori-music.exe。构建阶段会下载锁定的 Cargo 依赖，包含 ncm-api-rs 的固定 Git 修订。

自动测试覆盖播放队列顺序、进度条几何、不同 DPI 下的定位图标、歌词时间戳和日语读音匹配、网易云喜欢列表的响应以及歌单首批次顺序。登录、设备输出和在线音源还受 Windows 配置、网络及账号权限影响。当前验证范围见 [README 功能核对](../README.md#功能核对)。

### 动画策略验证

Kumori 的「跟随系统」读取 Windows 动画偏好；「始终开启」只作用于播放器自绘动画，不影响 Windows 或其他进程。高对比度模式下停用自绘动画。旧版保存的关闭选择不会被升级打开。

普通测试包含三档状态和旧配置迁移。要在 Windows 桌面额外验证真实分层窗口的歌单展开与收回，可运行：

~~~powershell
cargo test --locked explicit_motion_animates_real_cover_open_and_return -- --ignored --nocapture
~~~

这个测试使用隔离窗口，不更改系统动画开关，不登录网易云，也不读取本机曲库。Windows 动画已关闭时，测试会确认「跟随系统」不创建转场图层、「始终开启」产生连续的缩放画面、「关闭」不创建图层。

### 封面转场

有网格封面时，鼠标点击后使用已经绘制的底图。真实封面尺寸与位置插值到详情的封面矩形，页面四边在同一时间线上扩张；详情文字不被拉伸。快速回退从当前画面反转。动态更新的曲目列表在转场结束时由正常页面呈现。

封面转场的几何与像素合成回归可以脱离 Win32 测试。Windows 测试可运行 cargo test --locked cover_pixels 检查构图，或运行带 --release、--ignored 和 --nocapture 的 time_actual_release_pixel_compositor_at_laptop_viewport_sizes 测量 CPU 合成耗时。它不包括 Windows 的上屏或显示器刷新率。

### 渐进播放回归

在 Windows 可运行下面的本机回环测试。样本由测试程序现场生成，只连接本机 HTTP 服务，不需要网易云账号和音频设备：

~~~powershell
cargo test --locked progressive -- --nocapture
cargo test --locked prefetch
cargo test --locked replay_gain
~~~

测试输出的首批 PCM 是解码器第一次提供非静音样本的时间，不是声卡首声或全局网络延迟。临时欠载的静音不计入曲目位置；未下载区间的定位由工作线程等待数据，不发额外 Range 请求。当没有范围定位或必须等待完整文件时，播放或跳转耗时取决于源站。

## 上游项目与许可证

原项目由 qier222 和 YesPlayMusic 贡献者开发。此移植参照上游 v0.4.11，保留原项目的 MIT 许可声明。[YesPlayMusic v0.4.11](https://github.com/qier222/YesPlayMusic/releases/tag/v0.4.11) · [项目 MIT 许可证](../LICENSE) · [原项目版权文本](../assets/YesPlayMusic-LICENSE.txt)。

Barlow 字体和 WanaKana 的许可随源码一并提供。[字体许可证](../assets/fonts/OFL.txt) · [WanaKana 许可证](../assets/WanaKana-LICENSE.txt)
