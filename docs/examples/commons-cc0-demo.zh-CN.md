# Wikimedia Commons CC0 试听曲库

v0.1.17 预览版已内置这份清单，**不必另行导入**。[完整 JSON](commons-cc0-demo.json) 仍作为 HTTPS 直链示例。清单里有 3 首，不需要音乐服务账号。

## 两台电脑怎么用

1. 房主选「设置 → 授权曲库 → 内置试听 · CC0」，确认后会打开歌单，并默认打开新房间的授权曲库模式。再点耳机图标建房。
2. 听众使用同一预览版，粘贴房主给的完整邀请。没有启用内置试听时，确认切换来源。不会自动导入陌生人的清单。
3. 房主双击 *Emotional Piano* 或 *MandolinenDemo*。这两首录音原件已随 EXE 分发，播放不访问 Wikimedia；联机仍需两端能建立房间连接。*Rondeña* 在点击播放或保存时，从 upload.wikimedia.org 直接读取。三者均按 SHA-256 校验，不通过房主转发音频。
4. 手动导入示例 JSON 和点击内置按钮不同：示例的三首来源都使用 HTTPS。若直连受限，选内置按钮即可离线试听前两首。

## 录音署名与许可

| 曲目 | 署名 | 原始文件与许可 |
| --- | --- | --- |
| Emotional Piano | triangelx | [Freesound 创作者发布页](https://freesound.org/people/triangelx/sounds/189175/)与[Wikimedia Commons 文件页](https://commons.wikimedia.org/w/index.php?title=File:Emotional_piano.wav&oldid=1228875634)均标明 CC0 1.0。清单使用 Commons 公共原文件。 |
| MandolinenDemo | StephanDo | [Wikimedia Commons 文件页](https://commons.wikimedia.org/wiki/File:MandolinenDemo.ogg)标明作者自制录音，并由权利人以 CC0 1.0 发布。 |
| Rondeña（《Iberia》第二册） | Isaac Albéniz 作曲；Katelan Terrell（Commons 用户名 La Pianista）演奏 | [Wikimedia Commons 文件页](https://commons.wikimedia.org/w/index.php?title=File:Alb%C3%A9niz_-_Ronde%C3%B1a_from_Iberia.ogg&oldid=1227002289)标明此演奏录音为上传者自有作品，以 CC0 1.0 发布；原文件内嵌标题 Rondeña、演奏者 Katelan Terrell。 |

[CC0 1.0 中文说明](https://creativecommons.org/publicdomain/zero/1.0/deed.zh-hans)。以上署名用于标注出处，不暗示作者或平台认可 Kumori。清单允许原样另存，不开放上传至网易云云盘。

## 校验范围（2026-12-16）

用 HTTPS 下载 Commons 原文件，三条均收到 HTTP 200。原文件 SHA-256 写在 JSON 中；格式和时长核对如下：

| 曲目 | 文件大小 | 实际格式 | 文件时长 |
| --- | ---: | --- | ---: |
| Emotional Piano | 2,822,444 B | PCM 16-bit WAV | 16.000 秒 |
| MandolinenDemo | 881,860 B | Ogg Vorbis | 45.000 秒 |
| Rondeña | 7,074,404 B | Ogg Vorbis | 419.817 秒 |

内置的两首在引擎测试中阻断所有网络请求后，均使用原字节完成解码、时长和摘要验证。另行载入示例 HTTPS 清单。云机可经 HTTPS 代理取得三首录音，但默认直连不能解析该域名，因此对下载的同一份原始字节，在隔离目录仅替换清单来源为本地文件，再用同一个 `Catalog::load` 和 `Catalog::resolve` 检查文件格式、元数据、解码时长和 SHA-256。此测试不是 Windows 真机双机试听。
