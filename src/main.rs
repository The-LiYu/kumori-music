#![windows_subsystem = "windows"]
// Win32 HWNDs and GDI objects are owned by the GUI thread. The window procedure
// confines the FFI calls to that thread, and workers post completion messages.
#![allow(unsafe_op_in_unsafe_fn)]

mod covers;
mod lan_adapters;
mod lan_bind;
mod lan_room;
mod lan_sync;
mod lastfm;
mod music;
mod netease;
mod ui;

fn main() {
    ui::run();
}
