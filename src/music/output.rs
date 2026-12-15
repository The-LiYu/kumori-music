mod route;

use super::Result;
use rodio::cpal::traits::{DeviceTrait, HostTrait};
use rodio::{OutputStream, OutputStreamBuilder, cpal};
use route::Route;

pub fn output_devices() -> Vec<String> {
    let devices = cpal::default_host()
        .output_devices()
        .ok()
        .into_iter()
        .flatten()
        .filter_map(|device| device.name().ok())
        .map(Route::wasapi_label);

    // Enumerating CPAL's ASIO devices would load each driver, potentially
    // interrupting playback. Query the registered names without opening them.
    #[cfg(all(windows, feature = "asio"))]
    let devices = devices.chain(asio().driver_names().into_iter().map(Route::asio_label));
    devices.collect()
}

pub(super) fn open(label: Option<&str>) -> Result<OutputStream> {
    let name = match Route::parse(label) {
        Route::System => None,
        Route::Wasapi(name) => Some(name),
        Route::Asio(name) => return open_asio(name),
    };
    let selected = name.and_then(|name| {
        cpal::default_host()
            .output_devices()
            .ok()?
            .find(|device| device.name().as_deref() == Ok(name))
    });
    // Preserve the original fallback for a missing Windows endpoint. Never
    // silently move a requested ASIO stream to another device or speakers.
    if let Some(device) = selected {
        OutputStreamBuilder::from_device(device)
            .and_then(|builder| builder.open_stream_or_fallback())
    } else {
        OutputStreamBuilder::open_default_stream()
    }
    .map_err(|error| format!("无法打开音频输出设备（{error}）。"))
}

#[cfg(not(all(windows, feature = "asio")))]
fn open_asio(_name: &str) -> Result<OutputStream> {
    Err("此版本未启用 ASIO。请在设置中改用系统默认输出或安装 ASIO 版。".into())
}

#[cfg(all(windows, feature = "asio"))]
fn asio() -> &'static asio_sys::Asio {
    static HOST: std::sync::OnceLock<asio_sys::Asio> = std::sync::OnceLock::new();
    HOST.get_or_init(asio_sys::Asio::new)
}

#[cfg(all(windows, feature = "asio"))]
fn open_asio(name: &str) -> Result<OutputStream> {
    use std::sync::{Arc, Mutex, atomic::AtomicI32};

    let host = asio();
    route::check_driver(name, &host.driver_names())?;
    let driver = host.load_driver(name).map_err(|error| {
        format!("无法加载 ASIO 驱动「{name}」（{error}）。请检查设备是否被占用。")
    })?;

    // CPAL 0.16 has no ASIO lookup-by-name API. Create the same device as
    // its Devices iterator, but load only the selected driver, not every
    // preceding driver's DLL. -1 means no callback buffer has been filled.
    let device = cpal::platform::AsioDevice {
        driver: Arc::new(driver),
        asio_streams: Arc::new(Mutex::new(asio_sys::AsioStreams {
            input: None,
            output: None,
        })),
        current_buffer_index: Arc::new(AtomicI32::new(-1)),
    };
    let config = device
        .default_output_config()
        .map_err(|error| format!("无法读取 ASIO 输出配置（{error}）。"))?;
    if config.channels() == 0 || config.sample_rate().0 == 0 {
        return Err(format!("ASIO 驱动「{name}」未提供有效的输出通道或采样率。"));
    }
    // Keep the driver's sample rate and preferred buffer size; leave other
    // outputs on multichannel interfaces unused instead of duplicating music.
    OutputStreamBuilder::default()
        .with_device(device.into())
        .with_supported_config(&config)
        .with_channels(config.channels().min(2))
        .open_stream()
        .map_err(|error| {
            format!("无法启动 ASIO 输出「{name}」（{error}）。请检查声卡格式和占用情况。")
        })
}

#[cfg(test)]
#[test]
fn invalid_asio_selection_never_opens_the_system_default() {
    // An empty driver name is invalid regardless of installed hardware.
    assert!(open(Some("ASIO · ")).is_err());
}
