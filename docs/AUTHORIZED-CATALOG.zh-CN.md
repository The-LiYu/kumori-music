# 授权曲库清单（Windows Kumori）

默认不启用授权曲库。可启用[内置 CC0 试听](examples/commons-cc0-demo.zh-CN.md)，或手动导入可信 JSON。请只添加本人拥有相应权利的录音，或权利方明确许可的录音。**清单里的声明不是版权证明。** 它不能解除网易云会员、版权、地区或 DRM 限制，也不会运行第三方音源脚本。试听许可并不自动包括保存副本或上传第三方云盘的许可。

## 本地录音

也可以在程序中选择自有音频文件夹，让 Kumori 生成本机清单，无需手写 JSON。它只扫描所选文件夹首层，忽略子文件夹，同一 SHA-256 只收录一次；损坏和重复的音频计入跳过。没有标签时用文件名补标题、歌手记为“未知歌手”，这时两人应保留相同的文件名。生成的清单不会覆盖已有文件，默认允许在本机原样另存，不允许上传云盘，不自动绑定任何网易云录音 ID。

如需手动配置，把清单和音频放在同一个文件夹下，例如：

```text
我的曲库/
  catalog.json
  audio/
    demo.wav
```

在 PowerShell 中用 `(Get-FileHash -Algorithm SHA256 -LiteralPath '.\audio\demo.wav').Hash.ToLowerInvariant()` 查看音频 SHA-256，填进清单。下面示例的 SHA-256 是占位符，必须换成实际文件的 64 位十六进制摘要。时长单位为毫秒，也要替换为实际值。只有明确知道是同一首网易云录音时，才填对应的 `netease_id`；自有作品可留空或直接省略该字段。

```json
{
  "schema": 1,
  "provider": "my-studio",
  "recordings": [
    {
      "track_id": "demo-original",
      "key": {
        "title": "Demo",
        "artist": "My Studio",
        "version": "original",
        "duration_ms": 1200
      },
      "album": "My Demos",
      "sha256": "0000000000000000000000000000000000000000000000000000000000000000",
      "source": { "kind": "local", "path": "audio/demo.wav" }
    }
  ]
}
```

试听、另存和上传分别对待。只有确知作品允许下载/复制或向网易云云盘上传时，才分别为该条录音写入 `"allow_download": true`、`"allow_cloud_upload": true`；两项未写时均为 `false`。这两个字段不替代用户对实际上传的确认。清单本身不包含账号或密钥。

## 授权 HTTPS 直链

对明确授权的 HTTPS 媒体，清单顶层增加 `"allowed_https_hosts": ["cdn.example.com"]`，对应条目的来源改为 `"source": { "kind": "https", "url": "https://cdn.example.com/media/demo.wav" }`。示例域名不提供音频，请替换成权利方提供的真实地址。仅允许白名单中**完全相同的域名**，通过标准 HTTPS 443 获取完整文件，不跟随重定向，不通过系统代理，不访问私网、环回或链路本地网络。如果地址到期、需要登录或跳转到另一家 CDN，此条录音会显示不可用，而不会尝试绕过。

## 匹配、一起听与原样保存

- `provider` 和 `track_id` 是稳定且区分大小写的 ASCII 标识，只允许字母、数字、点、下划线、连字符。标题、歌手、版本及实际时长应对应同一录音；`original`、`live`、`remaster-2024` 等版本有区别。没有确认的版本不要猜。重复曲目 ID 或网易云录音 ID 会让清单加载失败。
- 软件用曲库 ID、曲目 ID、SHA-256、标题、歌手、版本、时长及可选网易云录音 ID 生成一起听标识。每位听众需独立导入自己的授权来源；地址或文件夹可以不同，但对应原始音频字节和录音标识字段应一致。房间不会发送曲库 URL、文件路径或音频。缺少匹配录音时应明确提示，不自动尝试别的音源。
- 本地及带摘要的清单加载音频时验证 SHA-256，并根据内容识别格式和解码时长。容许约 1% 的时长差，最少 50 毫秒、最多 1 秒；音频内有标题或歌手标签时也会核对。专辑名未填时可从音频标签补齐。文件可解码不等于版权授权；版本和录音关系仍须有可信来源。
- 经过验证的下载/保存是原样保存，不重新编码，不把 MP3 改后缀冒充 FLAC。无损标签只用于实际识别为 FLAC、PCM WAV 或支持的无损 MP4 音频编码，不能由扩展名声明。模块支持解码验证常见的 MP3、FLAC、WAV、Vorbis Ogg、AAC 和部分 MP4/M4A 音频，具体以解码结果为准。
- 清单上限 4 MiB、5,000 项和 32 个 HTTPS 域名，单条音频上限 128 MiB、30 分钟。本地路径必须处于清单目录内，不接受网络盘、绝对路径、目录越界或 Windows 设备名。

### 可选封面与歌词

在单条录音中可以加 `"artwork": "audio/demo.png"` 和 `"lyrics": "audio/demo.lrc"`。两个路径都必须相对于清单目录，且只能读取本地文件，不接受网络 URL、指向目录外的路径、符号链接或 Windows 重解析点。配图须为实际可解码的 PNG/JPG/JPEG，不超过 4 MiB、4096 × 4096 像素；歌词须为至少带一个有效时间戳（如 `[00:03.50]`）的 UTF-8 LRC，不超过 512 KiB。文件缺失或校验不通过时，不显示该配图或歌词。自动创建曲库时，可识别音频旁同名的配图或歌词。两项附件不会改变一起听录音标识，也不会通过房间分享。

## 导入网络曲库接口配置

传统清单把每首歌直接写在文件里；网络曲库配置则只写一个授权曲库接口。导入 JSON 后，应用先离线检查配置并列出目录接口域名和可访问的播放域名，用户确认后才 GET 曲目。下面的保留示例域名不提供真实音乐。请换成你管理或权利人明确许可的公共 HTTPS 服务；不要把此格式当成对某个音源服务、会员接口或脚本的兼容声明。

```json
{
  "schema": "kumori-https-catalog-v1",
  "provider": "my-studio",
  "endpoint": "https://catalog.example.com/recordings.json",
  "allowed_hosts": ["audio.example.com"],
  "allow_download": false
}
```

接口须以 HTTP 200、`Content-Type: application/json` 返回不超过 4 MiB 的内容。请求只使用 HTTPS 443，不传登录凭证，也不跟随重定向；不能连接 IP 直链、局域网、回环或链路本地地址。此模式不接受 URL 中的用户名、密码、查询参数或片段，也不执行脚本。连接目标先受域名和 TLS 检查，再验证 DNS 得到的是公开地址。一个目录最多 5,000 条录音和 32 个播放域名。确认新的配置文件内容后才应使用其网络地址。

推荐接口返回带强制 SHA-256 的授权录音对象：

```json
{
  "schema": "kumori-https-catalog-response-v1",
  "provider": "my-studio",
  "recordings": [
    {
      "track_id": "song-101",
      "key": {
        "title": "My Recording",
        "artist": "My Studio",
        "version": "original",
        "duration_ms": 1200
      },
      "album": "My Demos",
      "sha256": "0000000000000000000000000000000000000000000000000000000000000000",
      "url": "https://audio.example.com/my-recording.wav",
      "allow_download": false
    }
  ]
}
```

上面的全零摘要只是占位符，请换成实际音频的 SHA-256。也支持以下静态数据契约（不是脚本）。`id` 是接口自己的稳定正整数，不当作网易云 ID；`sha256` 可选，但优先提供。远程封面和上传字段即使存在也不会被采用。

```json
{
  "tracks": [
    {
      "id": 101,
      "title": "My Recording",
      "artist": "My Studio",
      "album": "My Demos",
      "durationMS": 1200,
      "media": "https://audio.example.com/my-recording.wav",
      "allowDownload": false
    }
  ]
}
```

两种接口都必须提供播放域名白名单内的原始 HTTPS 音频直链。播放时检查 HTTP 音频类型、实际文件格式和解码时长；音频内若有标题、歌手标签，也会逐项核对。若无 SHA-256，按照已批准的接口地址、曲库标识和稳定录音信息匹配房间，不代表两端拿到的文件逐字节一致。若音频无内嵌标签，标题和歌手只能采用接口声明，不能独立核实。更换直链 CDN 但仍在白名单时，不影响原有录音标识。

只有本机配置和该首曲目都明确允许时才能另存；网络音源即使声明允许上传也不能用于网易云云盘。网络接口不能设置本地文件路径。房间只比对来源标识与录音标识，不会分享接口 URL、曲目直链或文件。
