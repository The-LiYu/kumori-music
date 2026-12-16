#![windows_subsystem = "windows"]
// Win32 HWNDs and GDI objects are owned by the GUI thread. The window procedure
// confines the FFI calls to that thread, and workers post completion messages.
#![allow(unsafe_op_in_unsafe_fn)]

mod covers;
mod lan_adapters;
mod lan_room;
mod lan_sync;
mod lastfm;
mod music;
mod netease;
mod port_split;
mod ui;

fn main() {
    let mut args = std::env::args_os().skip(1);
    if matches!(
        (args.next(), args.next()),
        (Some(mode), None) if mode == "--port-splitter"
    ) {
        ui::run_port_splitter();
    } else {
        ui::run();
    }
}
