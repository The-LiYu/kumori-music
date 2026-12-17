use super::*;
use windows::{
    Win32::{
        Foundation::{BOOL, HWND as MediaWindow},
        Media::MediaFoundation::*,
    },
    core::PCWSTR,
};

thread_local! {
    static VIDEO: RefCell<Option<(HWND, IMFPMediaPlayer)>> = const { RefCell::new(None) };
}

pub unsafe fn open(owner: HWND, url: &str, title: &str) -> music::Result<()> {
    close();
    let instance = GetModuleHandleW(null());
    let class = windows_sys::w!("Qingyin.Video");
    let definition = WNDCLASSW {
        style: CS_DBLCLKS,
        lpfnWndProc: Some(video_proc),
        hInstance: instance,
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        hbrBackground: GetStockObject(BLACK_BRUSH) as HBRUSH,
        lpszClassName: class,
        ..zeroed()
    };
    RegisterClassW(&definition);
    let caption = format!("{title} · MV（点击画面暂停 / 播放）")
        .encode_utf16()
        .chain([0])
        .collect::<Vec<_>>();
    let window = CreateWindowExW(
        0,
        class,
        caption.as_ptr(),
        WS_OVERLAPPEDWINDOW,
        CW_USEDEFAULT,
        CW_USEDEFAULT,
        900,
        550,
        owner,
        null_mut(),
        instance,
        null(),
    );
    if window.is_null() {
        return Err("无法打开 MV 窗口。".into());
    }
    titlebar::theme(window, 0, 0x00dcdcdc, 0);
    let mut player = None;
    let uri = url.encode_utf16().chain([0]).collect::<Vec<_>>();
    if MFPCreateMediaPlayer(
        PCWSTR(uri.as_ptr()),
        BOOL(1),
        MFP_CREATION_OPTIONS(0),
        None::<&IMFPMediaPlayerCallback>,
        MediaWindow(window as isize),
        Some(&mut player),
    )
    .is_err()
        || player.is_none()
    {
        DestroyWindow(window);
        return Err("Windows 媒体组件无法播放此 MV。".into());
    }
    VIDEO.with_borrow_mut(|slot| *slot = player.map(|player| (window, player)));
    ShowWindow(window, SW_SHOW);
    Ok(())
}

pub unsafe fn close() {
    let video = VIDEO.with_borrow_mut(Option::take);
    if let Some((window, player)) = video {
        let _ = player.Shutdown();
        DestroyWindow(window);
    }
}

unsafe extern "system" fn video_proc(hwnd: HWND, message: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match message {
        WM_CLOSE => {
            close();
            0
        }
        WM_PAINT | WM_SIZE => {
            let result = DefWindowProcW(hwnd, message, wp, lp);
            VIDEO.with_borrow(|slot| {
                if let Some((_, player)) = slot {
                    let _ = player.UpdateVideo();
                }
            });
            result
        }
        WM_LBUTTONUP => {
            VIDEO.with_borrow(|slot| {
                if let Some((_, player)) = slot {
                    if player.GetState().ok() == Some(MFP_MEDIAPLAYER_STATE_PLAYING) {
                        let _ = player.Pause();
                    } else {
                        let _ = player.Play();
                    }
                }
            });
            0
        }
        _ => DefWindowProcW(hwnd, message, wp, lp),
    }
}
