use super::*;
use windows::{
    Foundation::{EventRegistrationToken, TypedEventHandler},
    Media::*,
    Win32::{Foundation::HWND as MediaWindow, System::WinRT::ISystemMediaTransportControlsInterop},
    core::{HSTRING, factory},
};

pub struct MediaKeys {
    transport: SystemMediaTransportControls,
    listener: EventRegistrationToken,
}

impl MediaKeys {
    pub fn new(window: HWND) -> windows::core::Result<Self> {
        let factory =
            factory::<SystemMediaTransportControls, ISystemMediaTransportControlsInterop>()?;
        let transport: SystemMediaTransportControls =
            unsafe { factory.GetForWindow(MediaWindow(window as isize))? };
        let window = window as usize;
        let handler = TypedEventHandler::<
            SystemMediaTransportControls,
            SystemMediaTransportControlsButtonPressedEventArgs,
        >::new(move |_, args| {
            let Some(args) = args else { return Ok(()) };
            let action = match args.Button()? {
                SystemMediaTransportControlsButton::Play => 1,
                SystemMediaTransportControlsButton::Pause
                | SystemMediaTransportControlsButton::Stop => 2,
                SystemMediaTransportControlsButton::Previous => 3,
                SystemMediaTransportControlsButton::Next => 4,
                _ => return Ok(()),
            };
            unsafe {
                PostMessageW(window as HWND, MEDIA, action, 0);
            }
            Ok(())
        });
        transport.SetIsPlayEnabled(true)?;
        transport.SetIsPauseEnabled(true)?;
        transport.SetIsNextEnabled(true)?;
        transport.SetIsPreviousEnabled(true)?;
        let listener = transport.ButtonPressed(&handler)?;
        Ok(Self {
            transport,
            listener,
        })
    }

    pub fn update(&self, track: Option<&Track>, player: Option<&Player>) {
        let Some(track) = track else {
            let _ = self.transport.SetIsEnabled(false);
            return;
        };
        let _ = self.transport.SetIsEnabled(true);
        let _ = self
            .transport
            .SetPlaybackStatus(if player.is_some_and(Player::playing) {
                MediaPlaybackStatus::Playing
            } else if player.is_some() {
                MediaPlaybackStatus::Paused
            } else {
                MediaPlaybackStatus::Stopped
            });
        if let Ok(updater) = self.transport.DisplayUpdater() {
            let _ = updater.SetType(MediaPlaybackType::Music);
            if let Ok(info) = updater.MusicProperties() {
                let _ = info.SetTitle(&HSTRING::from(&track.name));
                let _ = info.SetArtist(&HSTRING::from(&track.artist));
                let _ = info.SetAlbumTitle(&HSTRING::from(&track.album));
                let _ = updater.Update();
            }
        }
    }
}

impl Drop for MediaKeys {
    fn drop(&mut self) {
        let _ = self.transport.RemoveButtonPressed(self.listener);
        let _ = self.transport.SetIsEnabled(false);
    }
}
