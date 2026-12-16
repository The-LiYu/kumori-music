# Kumori Windows v0.1.19 · 受限 JS 音源预览

从 v0.1.18 移除 JS 音源文件总字节数上限。后台每次读取 64 KiB，保持完整文件摘要和 UTF-8 校验，注释与空白不保留；需要停止时点「取消读取」。继续用独立的「导入 JS 音源…」。这不是 iOS Kumone 的 LX 插件宿主，不能导入原版 `latest.js` 或 Fish/LX 脚本。正常使用原有网易云、自有音乐、授权 JSON 和一起听不需要更改设置。

## 试用

1. 解压源码 ZIP，取得 [`examples/kumori-cc0-sample.js`](examples/kumori-cc0-sample.js)，或下载另附的同一示例。
2. 打开 **设置 → 授权曲库 → 导入 JS 音源…**，选示例。核对提示只列出 `upload.wikimedia.org` 后确认。
3. 在同页点「浏览曲库」，双击 *Emotional Piano*。示例要求运行电脑能直连 Wikimedia；导入和筛选本身不联网。播放时下载并核对原始 WAV、时长和 SHA-256。
4. 需要一起听时，房主和听众分别确认同一来源，房主再手动打开「新建房间只使用授权曲库」。导入不会自动切换房间模式或打开单人备用源；不会自动播放。

示例录音由 triangelx 发布，采用 [CC0 1.0](https://creativecommons.org/publicdomain/zero/1.0/deed.zh-hans)。[创作者放出的原录音](https://freesound.org/people/triangelx/sounds/189175/) · [用于示例的 Commons 原件](https://commons.wikimedia.org/wiki/File:Emotional_piano.wav)。与播放器内置试听是不同入口；内置两首离线录音不在此 JS 样例的下载路径上。

## Kumori JS Source Profile 1

文件是 UTF-8，一个 `KumoriSource.register(注册对象, 筛选函数);` 调用，可用 `//` 单行注释。注册对象用带双引号键名的 JSON 字面量，且没有未知和重复字段。与普通 JSON 不同，第二个参数是必须提供的纯筛选函数，播放器对目录每首录音解释它的比较条件，再构建可播放曲目。

- 注册对象须有 `api: 1`、`provider`、`hosts`、`tracks`。每条录音必填 `track_id`、`title`、`artist`、`version`、`duration_ms`、原文件 `sha256` 和 `url`；可选 `album`、`netease_id`、`allow_download`。可选下载权限默认为关闭，禁止上传到网易云云盘。
- 函数形式是 `track => 条件` 或 `(track) => 条件`，支持字段 `title`、`artist`、`album`、`version`、`track_id` 与双引号字符串的 `===`、`!==`，以及 `duration_ms` 与十进制整数的 `===`、`!==`、`<`、`<=`、`>`、`>=`。用 `&&` 和 `||` 连接；`&&` 优先。不支持条件括号或自动分号。筛选示例：`track => track.duration_ms >= 10000 && track.artist === "triangelx"`。
- 语法使用 [RESS 0.11.7](https://docs.rs/ress/0.11.7/ress/) 分词，然后只转换白名单语法为 Rust 比较操作，不加载 JS 运行时。不允许函数调用、动态属性、循环、任意文件访问、脚本网络接口、账号凭据、外部命令或后面的额外执行语句。不限制文件总大小；有效声明和筛选规则仍最多 4 MiB（不计注释和多余空白），保留 32,768 个语法标记、1,000 首、32 项比较和 8 层对象/数组的上限，单个带引号标记最多 32 KiB。没有递归脚本调用。非法输入整份拒绝，包括隐藏在筛选掉的条目中的不允许 URL。
- 仅从用户确认的精确白名单公网站点 HTTPS/443 下载；拒绝查询参数、凭据、IP 地址和重定向，实际解析受非私网限制。没有远程脚本导入，不路由任意 HTTP 头或代理。全文件摘要改变后须重新确认。仅能确认授权和来源清楚的原始音频。匹配失败不降级为绕过付费或鉴权。
- 对同版试听的结果，只能证明示例曲目和这个限定语法可用，不表示所有 JS 格式都兼容。

构建在旧预览旁单独交付；有关账号、网络、播放和实际验证的范围说明见 [v0.1.17 预览文档](PREVIEW-0.1.17.zh-CN.md)。
