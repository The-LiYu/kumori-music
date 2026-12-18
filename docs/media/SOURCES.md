# 演示画面如何生成

首页、歌单、歌词和均衡器的演示对应 Windows 正式版 [v0.1.8](https://github.com/TheFlyFly/kumori-music/releases/tag/v0.1.8)。使用 [隔离的 Windows 采集任务](https://github.com/TheFlyFly/kumori-music/actions/runs/49565019041)，由该版本的 Win32 控件和绘制函数生成窗口客户区的画面。歌单 GIF 直接取自程序自己的分层转场画布，歌词 GIF 使用程序自己的歌词跟随计时器。

演示夹具在一个新进程中运行，不加载账号、个人曲库或桌面截图。封面是程序绘制的原创图案，曲目、歌词和译文是演示创作。演示没有音轨，也不代表网易云曲库内容。

- **截图：** 首页、歌单、歌词为 1064×748；独立均衡器为 760×484。
- **动图：** 歌单展开与缩回为 810×569、2.6 秒；歌词滚动为 680×478、3.1 秒。动图重采样并压缩，加入了短暂停留便于观察，不用于验证机器的显示帧率。
- **复现：** [Windows 抓帧夹具与流程](https://github.com/TheFlyFly/kumori-music/tree/facd632bc8f08ba6be2d6d8418d7dda7ed6bba41/.github/readme-preview)只存在于采集分支，不修改正式播放器或发布文件。

## 一起听动图（v0.1.16）

- **画面：** 900×633、8.3 秒、6 个步骤。由 Windows 中 v0.1.16 真正的 Win32 窗口/控件绘制生成，并经等比例缩小与压缩。关键界面停留数秒便于阅读，不代表实际帧率。
- **内容：** 耳机入口、统一加入、房间成员与聊天、成员点歌、房主批准和共享队列。夹具使用合成昵称、歌单与聊天，不读真实账号、曲库或桌面，不生成或展示真实邀请，没有录音。动图展示交互，不是联网或出声延迟测试。
- **复现：** [固定版本的 Windows 采集夹具](https://github.com/TheFlyFly/kumori-music/tree/9c204e94549068f8cdfede5eeefc1acb2f6b2ac4/.github/readme-together) · [原生采集流水线](https://github.com/TheFlyFly/kumori-music/actions/runs/49747956733)。

## 多人联机分模式演示（v0.1.16）

- **采集版本：** [Windows v0.1.16](https://github.com/TheFlyFly/kumori-music/releases/tag/v0.1.16)。使用该发行版本的 Win32 房间窗口和控件，在隔离 Windows 进程内捕获真实原生绘制帧。裁边、等比压缩和步骤字幕用于提高可读性，不代表实际帧率。
- **素材：** **局域网**：1000×703，6.5 秒，4 帧；**虚拟网卡**：1000×703，8.45 秒，5 帧；**已有 TCP / Sakura**：1000×703，9 秒，5 帧；**可选端口分流**：1000×703，9.8 秒，5 帧；**房间静图**：1064×748。
- **数据：** 仅使用合成成员和占位地址，禁止显示完整有效邀请、真实账号、真实公网地址及桌面。不连接真实局域网、第三方组网、Sakura 或游戏服务器；这里演示按钮和输入，不作为连通性或出声延迟测试。
- **复现：** [隔离的 Windows 采集任务](https://github.com/TheFlyFly/kumori-music/actions/runs/49797753839) · [固定采集夹具](https://github.com/TheFlyFly/kumori-music/tree/7d4a8340f4619832f367ba5f1f97a8febd5143ad/.github/readme-multiplayer)。


## v0.1.22 复绘动图

- `system-theme-presets-v022.gif` 使用该版 Rust 运行计算出的两套明暗和四种主题色表，以及设置页主题选项的坐标，展示指针点击后配色改变；没有读取真实账号或桌面。
- `listen-room-compact-v022.gif` 使用房间代码的表单尺寸与控件布局，展示加入、创建、选择联机方式和浅深主题展示；不发起网络连接，不展示任何实际账号、邀请码或 IP。
- 两张是使用匿名合成画面的操作示意，不作为 Windows 实机录屏、响应时长或帧率测量。
