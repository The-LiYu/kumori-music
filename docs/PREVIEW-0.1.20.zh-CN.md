# Kumori Windows v0.1.20 · LX 运行层试听预览

这是移植自定义音源的**隔离执行与回调流程**，不是沿用 v0.1.19 的 KumoriSource 数据清单。使用 QuickJS 解析并执行独立编写的教程示例，由运行器调用 LX 风格事件和 Promise。只允许包内同一份可审查的小样，不支持 Fish/LX 第三方脚本集，也不会替换网易云版权限制曲目。

## 怎么试

- 在 Windows 新版中打开「设置 → 授权曲库 → 导入 LX 试听示例…」，选另附的 `Kumori-LX-CC0-Sample.js`，或者源码包中 [`examples/kumori-lx-cc0.js`](examples/kumori-lx-cc0.js)。
- 核对弹出的 `commons.wikimedia.org` 公共元数据与 `upload.wikimedia.org` 原始音频域名，允许后才启动试听流程。若隔离没有建立，程序直接报错，不回退到普通进程。
- 初始化成功后出现「LX 试听 · CC0 原始 WAV」，双击 **Emotional Piano**。歌曲由 [triangelx 以 CC0 1.0 发布](https://freesound.org/people/triangelx/sounds/189175/)，[Commons 原录音与授权](https://commons.wikimedia.org/wiki/File:Emotional_piano.wav)。需要能直连 Wikimedia HTTPS/443。
- 试听不会自动改变当前默认曲库、房间或单人备用开关。JSON 和受限 Kumori JS 导入继续保留；文件总大小的前版修改不变。LX 试听入口与之是两套各自的机制。

## 兼容到哪一层

参考 [LX Music 官方自定义源文档](https://lxmusic.toside.cn/desktop/custom-source) 和 [lx-music-desktop 官方仓固定提交](https://github.com/lyswhut/lx-music-desktop/tree/84b463818107c13933505d937519f3554225f537)（上游 [Apache-2.0](https://github.com/lyswhut/lx-music-desktop/blob/84b463818107c13933505d937519f3554225f537/LICENSE)）。没有复制项目源码或私有脚本。
- 样例用 `globalThis.lx`、`on(request, callback)`、`send(inited, options)` 和 `local/musicUrl` Promise。LX 没有目录搜索事件，试听曲目由播放器单独提供。
- 每次取音先让脚本返回需要的唯一匿名 GET，播放器确认是[公开文件元数据端点](https://www.mediawiki.org/wiki/API:REST_API/Reference#Get_file)后请求。然后只把该录音的少量公开字段送入新的隔离脚本运行实例，调用原生风格 `request(url, options, callback)`。JS 不直接联网、不能访问文件、不能读取账户；不支持额外域名、查询参数、请求头、POST、Node 或浏览器 API。
- 只接收与事先核验录音一致的原始地址、16 秒长度、2,822,444 字节元数据，最终播放前再核对 SHA-256。请求或核对失败，不使用其他音源顶替。

## 约束与验证

- QuickJS 仅加载脚本文本，不加载外部模块或字节码；12 MiB 引擎内存、192 KiB 栈、约 300 毫秒中断预算和有限 Promise 步数。Windows 预览另用无网络等 capability 的 LPAC 子进程和 Job；父子只传请求/结果，Windows 隔离失败时关闭入口请求，不回退。
- 发布版入口仅接受与程序内置原创示例完全相同的内容，可识别 BOM 与 CRLF；子进程也再次校验示例和曲目元数据。现阶段任何其他 LX 脚本，包括 `latest.js`，都不开放运行。
- QuickJS 流程以实际 Commons 响应中的原录音字段验证注册、请求、Promise 和地址返回；同时检查超时、内存、越权和错误地址等情况。Windows 编译成功不等同于现场系统一定允许启动隔离，本版未在学校电脑运行，也未实听 Windows 声卡。
