# Windows 音频输出

默认构建使用 WASAPI，不需要 ASIO SDK。可选的 ASIO 构建**同时保留 WASAPI**；启动后仍以用户选择为准，不会抢占第一台声卡。两种输出共用 Rodio 解码、音量和均衡器。MV 由 Windows Media Foundation 播放，不经过此通道。

## 听歌时怎么切换

1. 从声卡厂商处安装匹配 Windows x64 的 ASIO 驱动，再运行按下文构建的播放器。
2. 打开设置中的音频输出选项。选「系统默认输出」使用 Windows 默认设备；选「ASIO · 驱动名」使用该驱动。这里列出的是注册的驱动，设备断开或被占用时未必能打开。
3. 第一次测试请先调低音量。使用声卡控制面板设置采样率和缓冲区。播放器沿用驱动的当前采样率和首选缓冲区，使用第一对输出通道（单通道设备用第一路）。源文件采样率不匹配时会重采样，不保证 bit-perfect。

播放中切换时会短暂停止并从原位置恢复；如果新输出打不开，会尝试恢复原输出。暂停时切换不会启动播放，恢复播放时才打开驱动。已选的 ASIO 驱动缺失、重名、格式不兼容，或换回普通构建时，播放器会提示错误，**不会悄悄改从系统扬声器发声**。这时可在设置中改用系统默认输出。普通 Windows 设备消失时仍按原行为回退到系统默认。

## 构建可选 ASIO 版

在 Windows x64 安装 Rust stable MSVC、Visual Studio C++ 生成工具和 Windows SDK。另准备 [LLVM](https://github.com/llvm/llvm-project/releases) 的 x64 版（包含 libclang.dll）和 [Steinberg ASIO SDK](https://www.steinberg.net/developers/)。以下示例对应 SDK 2.3.5。SDK 根目录下应直接包含 common、host、host/pc。建议解压到无空格目录。

在 **x64 Developer PowerShell** 中进入仓库根目录，按实际路径设置以下会话变量。SDK 2.3.5 使用从 SDK 根目录开始的头文件路径，需要分别传给 C++ 编译器和 bindgen。

~~~powershell
$env:CPAL_ASIO_DIR = "C:\SDK\ASIOSDK"
$env:LIBCLANG_PATH = "C:\Program Files\LLVM\bin"
$env:CXXFLAGS_x86_64_pc_windows_msvc = "/I$env:CPAL_ASIO_DIR /std:c++17"
$env:BINDGEN_EXTRA_CLANG_ARGS = "-I$env:CPAL_ASIO_DIR -include asiosys.h -std=c++17"
cargo test --locked --features asio
cargo build --locked --release --features asio
~~~

输出文件：target\release\kumori-music.exe。切换 SDK 或 LLVM 版本后，如旧绑定仍被使用，请用新的 Cargo 目标目录重新构建。普通版使用 README 中不带特性的构建命令。

仓库不包含 SDK、驱动或绑定后的二进制文件。分发带 ASIO 的构建前，请核对所用 SDK 的许可及随附声明要求；项目自身的 MIT 许可不覆盖这些第三方组件。另见 [CPAL Windows ASIO 构建说明](https://docs.rs/crate/cpal/0.16.0/source/README.md)。

## 实机验收建议

- 用左右声道分明的本地音频检查声卡第 1 / 2 输出，并验证调音量、调均衡器、暂停、恢复和拖动进度。
- 播放中反复打开设备菜单，不应打断声音；从 ASIO 切回 WASAPI 再切回 ASIO，检查位置、音量和当前曲目。
- 停止播放器后断开声卡，重启并尝试播放。应收到明确提示，能切回系统默认。未安装 ASIO 驱动时菜单不应出现伪造的 ASIO 设备。

自动化的设备名路由测试和编译检查不能替代真实驱动及硬件听测。
