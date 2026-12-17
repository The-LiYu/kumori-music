#![windows_subsystem = "windows"]
// Win32 HWNDs and GDI objects are owned by the GUI thread. The window procedure
// confines the FFI calls to that thread, and workers post completion messages.
#![allow(unsafe_op_in_unsafe_fn)]

mod appearance;
mod authorized;
mod catalog_tracks;
mod covers;
mod lan_adapters;
mod lan_room;
mod lan_sync;
mod lastfm;
#[cfg(windows)]
mod lx_source;
mod music;
mod netease;
mod port_split;
mod ui;

fn main() {
    let mut args = std::env::args_os().skip(1);
    match (args.next(), args.next()) {
        (Some(mode), remaining) if mode == "--kumori-lx-worker" => {
            #[cfg(windows)]
            std::process::exit(if remaining.is_none() && lx_source::worker_main() {
                0
            } else {
                1
            });
            #[cfg(not(windows))]
            std::process::exit(1);
        }
        (Some(mode), None) if mode == "--port-splitter" => ui::run_port_splitter(),
        _ => ui::run(),
    }
}
