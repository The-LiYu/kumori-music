// Existing preferences store the raw WASAPI name. Reserve a prefix for ASIO,
// escaping Windows endpoints whose names already begin with either marker.
const ASIO: &str = "ASIO · ";
const WASAPI: &str = "WASAPI · ";

#[derive(Debug, PartialEq)]
pub enum Route<'a> {
    System,
    Wasapi(&'a str),
    Asio(&'a str),
}

impl<'a> Route<'a> {
    pub fn parse(label: Option<&'a str>) -> Self {
        match label {
            None => Self::System,
            Some(s) => match s.strip_prefix(ASIO) {
                Some(name) => Self::Asio(name),
                None => Self::Wasapi(s.strip_prefix(WASAPI).unwrap_or(s)),
            },
        }
    }

    pub fn wasapi_label(name: String) -> String {
        if name.starts_with(ASIO) || name.starts_with(WASAPI) {
            format!("{WASAPI}{name}")
        } else {
            name
        }
    }

    #[cfg(any(test, all(windows, feature = "asio")))]
    pub fn asio_label(name: String) -> String {
        format!("{ASIO}{name}")
    }
}

#[cfg(any(test, all(windows, feature = "asio")))]
pub fn check_driver(name: &str, drivers: &[String]) -> Result<(), String> {
    // Avoid passing arbitrary persisted text to a C string constructor. ASIO
    // driver names may also be truncated by the SDK, making matches ambiguous.
    if name.is_empty() || name.contains('\0') || !drivers.iter().any(|s| s == name) {
        Err(format!(
            "找不到 ASIO 驱动「{name}」。请检查声卡或改用系统默认输出。"
        ))
    } else if drivers.iter().filter(|s| *s == name).count() > 1 {
        Err(format!("多个 ASIO 驱动同名「{name}」，无法安全选择。"))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_and_legacy_preferences_still_route_to_windows() {
        assert_eq!(Route::parse(None), Route::System);
        let old_name = "扬声器 (USB Audio)";
        assert_eq!(Route::parse(Some(old_name)), Route::Wasapi(old_name));
        assert_eq!(Route::wasapi_label(old_name.into()), old_name);
    }

    #[test]
    fn distinct_backends_round_trip_even_for_reserved_names() {
        for name in ["USB DAC", "ASIO · Monitor", "WASAPI · 信号 1"] {
            let label = Route::wasapi_label(name.into());
            assert_eq!(Route::parse(Some(&label)), Route::Wasapi(name));
            let label = Route::asio_label(name.into());
            assert_eq!(Route::parse(Some(&label)), Route::Asio(name));
        }
    }

    #[test]
    fn missing_or_ambiguous_driver_is_not_the_system_default() {
        let drivers = ["USB DAC".into(), "Input".into(), "Input".into()];
        assert!(check_driver("USB DAC", &drivers).is_ok());
        for name in ["", "Input", "USB DAC\0", "Removed device"] {
            assert!(check_driver(name, &drivers).is_err());
        }
    }
}
