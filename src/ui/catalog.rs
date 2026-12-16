//! Win32 front-end for one explicit provider. A room can ask only for an
//! existing recording ID. A peer can neither replace this catalog nor add URLs.
use super::*;
use crate::authorized::{Catalog, PreparedCatalog};
use std::sync::Mutex;

struct AudioJob {
    catalog: Option<Arc<Catalog>>,
    generation: u64,
    id: u64,
    cancel: Arc<AtomicBool>,
}

fn local_cover(catalog: Option<&Catalog>, track: &Track, size: u32) -> Option<Cover> {
    let cat = catalog?;
    let id = catalog_tracks::wire_for(cat, track)?;
    covers::decode(&cat.artwork(id)?, size)
}

pub(super) fn cover(catalog: Option<&Catalog>, track: &Track, size: u32) -> Option<Cover> {
    // The catalog never injects an external URL into the player's legacy artwork loader.
    if matches!(track.origin, Origin::Authorized(_)) {
        return local_cover(catalog, track, size);
    }
    covers::track_artwork(track, size).or_else(|| local_cover(catalog, track, size))
}

fn approved_lyrics(catalog: Option<&Catalog>, track: &Track) -> Vec<music::LyricLine> {
    let Some(cat) = catalog else { return vec![] };
    let Some(id) = catalog_tracks::wire_for(cat, track) else {
        return vec![];
    };
    cat.lyrics(id)
        .map(|s| music::parse_lyrics(&s, "", ""))
        .unwrap_or_default()
}

pub(super) fn lyrics_or_else(
    catalog: Option<&Catalog>,
    track: &Track,
    lyrics: Vec<music::LyricLine>,
) -> Vec<music::LyricLine> {
    if lyrics.is_empty() {
        approved_lyrics(catalog, track)
    } else {
        lyrics
    }
}

fn audio_job(job: AudioJob, tx: mpsc::Sender<Work>, hwnd: usize) {
    let AudioJob {
        catalog,
        generation,
        id,
        cancel,
    } = job;
    if cancel.load(Ordering::Acquire) {
        return;
    }
    let result = (|| -> music::Result<music::Prepared> {
        let catalog = catalog.ok_or("本机未载入授权曲库。")?;
        let track = catalog.get(id).ok_or("本机没有该录音，未切换来源。")?;
        if let Some(text) = catalog.lyrics(id) {
            complete(
                tx.clone(),
                hwnd,
                Work::Lyrics(generation, music::parse_lyrics(&text, "", "")),
            );
        }
        let media = catalog.resolve(id).map_err(|e| format!("{e}；未换源。"))?;
        if cancel.load(Ordering::Acquire) {
            return Err("已取消。".into());
        }
        let file = catalog_tracks::as_file(&media)?;
        let mut label = catalog_tracks::audio_label(&media);
        if track.key.version == "commons-original" && catalog.provider() == "kumori-wikimedia-cc0" {
            label.push_str(" · CC0 1.0 · Wikimedia Commons");
        }
        if !track.has_pinned_checksum() {
            label.push_str(" · 来源未提供文件摘要");
        }
        complete(
            tx.clone(),
            hwnd,
            Work::Catalog(Event::Media(
                generation,
                id,
                label,
                media.album,
                media.duration_ms,
            )),
        );
        Ok(music::Prepared::File(file, 1.0))
    })();
    if !cancel.load(Ordering::Acquire) {
        complete(
            tx,
            hwnd,
            Work::Audio(generation, result.map_err(music::AudioError::Other)),
        );
    }
}

#[derive(Default)]
pub(super) struct State {
    loading: bool,
    reading: Option<Arc<AtomicBool>>,
    serial: u64,
    exporting: bool,
    jobs: Arc<Mutex<catalog_tracks::Latest<AudioJob>>>,
    pub(super) audio_label: String,
    pub(super) lx_playing: bool,
    pub(super) solo_lx_reason: Option<&'static str>,
}

enum Input {
    Import(PathBuf),
    Restore(PathBuf, String),
}

pub(super) enum Event {
    LxEnabled(u64, music::Result<crate::lx_source::enabled::Selection>),
    Prepared(u64, bool, music::Result<(PathBuf, PreparedCatalog, usize)>),
    Loaded(u64, bool, music::Result<(PathBuf, Arc<Catalog>, usize)>),
    Exported(music::Result<PathBuf>),
    Media(u64, u64, String, String, u64),
}

fn read_catalog(
    input: Input,
    cancel: &AtomicBool,
) -> music::Result<(PathBuf, PreparedCatalog, usize)> {
    let (path, expected, skipped) = match input {
        Input::Import(path) => (path, None, 0),
        Input::Restore(path, digest) => (path, Some(digest), 0),
    };
    let catalog = Catalog::prepare_with_cancel(&path, || cancel.load(Ordering::Acquire))
        .map_err(|e| e.to_string())?;
    if expected
        .as_deref()
        .is_some_and(|expected| catalog.digest() != expected)
    {
        return Err("清单已更改，已暂停使用。请到设置重新读取并确认来源。".into());
    }
    Ok((path, catalog, skipped))
}

impl App {
    pub(super) unsafe fn restore_catalog(&mut self) {
        let p = &self.library.preferences;
        if p.catalog_builtin {
            self.use_builtin(true, false);
            return;
        }
        if let (Some(path), Some(digest)) = (&p.catalog_path, &p.catalog_digest) {
            self.read_catalog_work(Input::Restore(path.clone(), digest.clone()));
        }
    }

    // A pasted invitation can only offer this one audited built-in catalog.
    // It cannot introduce a host, a media URL or a file path.
    pub(super) unsafe fn accept_builtin_invite(&mut self, pin: u128) -> bool {
        if self.catalog_state.loading || self.lan_active() {
            return false;
        }
        if Catalog::builtin()
            .ok()
            .as_ref()
            .map(catalog_tracks::provider_pin)
            != Some(pin)
        {
            return false;
        }
        self.use_builtin(false, false)
    }
    unsafe fn use_builtin(&mut self, restore: bool, show_list: bool) -> bool {
        let Ok(cat) = Catalog::builtin() else {
            self.set_status("内置清单异常，未启用。");
            return false;
        };
        if restore && self.library.preferences.catalog_digest.as_deref() != Some(cat.digest()) {
            self.set_status("内置曲库有更新，请重新确认后再使用。");
            return false;
        }
        if !restore && !self.ui.confirm("切换到内置 CC0 试听曲库，并记住选择？\n\nEmotional Piano、MandolinenDemo 可离线播放。《Rondeña》只在播放或保存时从 upload.wikimedia.org 下载。无需网易云账号。\n\n新建房间将使用此曲库，可在设置关闭。不会上传录音。"){
            return false;
        }
        if self.catalog_state.loading || self.lan_active() {
            return false;
        }
        let p = &mut self.library.preferences;
        p.catalog_builtin = true;
        p.catalog_path = None;
        p.catalog_digest = Some(cat.digest().to_owned());
        self.catalog_change(Some(Arc::new(cat)), restore);
        if show_list {
            self.catalog_setting(Setting::CatalogOpen);
        }
        true
    }

    fn read_catalog_work(&mut self, input: Input) {
        self.catalog_state.serial = self.catalog_state.serial.wrapping_add(1);
        self.catalog_state.loading = true;
        let serial = self.catalog_state.serial;
        let is_js = match &input {
            Input::Import(path) | Input::Restore(path, _) => {
                crate::authorized::is_script_path(path)
            }
        };
        let cancel = Arc::new(AtomicBool::new(false));
        self.catalog_state.reading = is_js.then(|| cancel.clone());
        self.send_work(move |tx, hwnd| {
            let restore = matches!(input, Input::Restore(..));
            let result = read_catalog(input, &cancel);
            complete(
                tx,
                hwnd,
                Work::Catalog(Event::Prepared(serial, restore, result)),
            );
        });
    }

    unsafe fn open_catalog(&mut self) {
        let Some(catalog) = self.catalog.clone() else {
            self.set_status("先在「设置 → 授权曲库」生成或导入清单。");
            return;
        };
        let rows = catalog_tracks::search(Some(&catalog), "", catalog.len());
        let provider = if self.library.preferences.catalog_builtin {
            "CC0 试听"
        } else {
            catalog.provider()
        };
        let title = format!("授权曲库 · {} · {} 首", provider, rows.len());
        self.play_on_arrival = false;
        self.playlist = None;
        self.feed = None;
        self.back = None;
        self.clear_collection();
        self.search_generation = self.search_generation.wrapping_add(1);
        self.online = rows;
        self.online_title = title;
        self.ui.cloud_tools(false);
        if self.screen == View::Online {
            self.rebuild(None);
        } else {
            self.view(View::Online);
        }
        self.set_status("双击播放，右键可收藏、加入歌单或保存获准的原音频。");
    }

    unsafe fn catalog_change(&mut self, catalog: Option<Arc<Catalog>>, restore: bool) {
        self.clear_prefetch();
        // Never keep playing old source material once the owner removes it.
        let valid =
            |id: u64| restore && catalog.as_deref().is_some_and(|cat| cat.get(id).is_some());
        if matches!(self.current().map(|t| &t.origin),Some(Origin::Authorized(id)) if !valid(*id)) {
            self.stop_catalog_playback();
        }
        // Remove stale catalog rows from personal queues without moving an unrelated
        // local or account track away from its current index.
        let mut selected = self.queue.index;
        let mut pos = 0;
        let mut removed = 0;
        self.queue.tracks.retain(|t| {
            let keep = !matches!(t.origin, Origin::Authorized(id) if !valid(id));
            if !keep && selected.is_some_and(|i| i > pos) {
                removed += 1;
            }
            pos += 1;
            keep
        });
        if let Some(i) = selected.as_mut() {
            *i = i.saturating_sub(removed);
        }
        self.queue.index = selected;
        let viewing_catalog = self.online_title.starts_with("授权曲库 · ");
        self.catalog = catalog;
        self.load_links();
        self.search.generation = self.search.generation.wrapping_add(1);
        self.search.results[search::slot(SearchType::Song)] = Batch::Idle;
        for batch in &mut self.search.results {
            if matches!(batch, Batch::Loading) {
                *batch = Batch::Idle;
            }
        }
        self.search_art_pending = false;
        self.online
            .retain(|t| !matches!(t.origin, Origin::Authorized(_)));
        self.back = None;
        if viewing_catalog {
            if let Some(cat) = self.catalog.as_deref() {
                self.online = catalog_tracks::search(Some(cat), "", cat.len());
                self.online_title =
                    format!("授权曲库 · {} · {} 首", cat.provider(), self.online.len());
            } else {
                self.online_title = "授权曲库 · 未选择".into();
            }
        }
        if self.screen == View::Search {
            self.load_search_tab();
        }
        if self.screen == View::Online || self.screen == View::Queue {
            self.rebuild(None);
        }
        self.refresh_player();
        self.save();
    }

    pub(super) unsafe fn catalog_setting(&mut self, setting: Setting) {
        if matches!(setting, Setting::CatalogOpen) {
            if self.catalog.is_some() {
                settings::close(self);
                self.ui.toggle_lyrics_if_open();
                self.open_catalog();
                SetForegroundWindow(self.ui.window);
            } else if self.catalog_state.loading {
                self.set_status("正在读取曲库，请稍候。");
            } else {
                self.set_status("请先在「设置 → 授权曲库」选择清单或自有文件夹。");
            }
            return;
        }
        if self.lan_active() {
            self.set_status("请退出房间后再修改音源。");
            return;
        }
        if self.catalog_state.loading {
            self.set_status("已有曲库正在校验，请稍候。");
            return;
        }
        match setting {
            Setting::CatalogBuiltin => {
                self.use_builtin(false, true);
            }
            Setting::CatalogLxImport => {
                #[cfg(windows)]
                {
                    let Some(path) = self.ui.pick_lx_script() else {
                        return;
                    };
                    if !crate::authorized::is_script_path(&path) {
                        self.set_status("请选择 .js 后缀的 LX 源码。");
                        return;
                    }
                    if !self.ui.confirm("此脚本用于 LX 房间和单人备用播放，取音时可以向公网服务发送歌曲信息。请确认启用。") {
                        return;
                    }
                    self.catalog_state.serial = self.catalog_state.serial.wrapping_add(1);
                    let serial = self.catalog_state.serial;
                    self.catalog_state.loading = true;
                    let cancel = Arc::new(AtomicBool::new(false));
                    self.catalog_state.reading = Some(cancel.clone());
                    self.set_status("正在检查 LX 音源…");
                    settings::catalog_changed(&self.library.preferences, &self.status);
                    self.send_work(move |tx, hwnd| {
                        let result = crate::lx_source::enabled::enable(path, &cancel);
                        complete(tx, hwnd, Work::Catalog(Event::LxEnabled(serial, result)));
                    });
                }
            }
            Setting::CatalogLxToggle => {
                let disabled = !self.library.preferences.lx_disabled;
                self.library.preferences.lx_disabled = disabled;
                self.clear_prefetch();
                if disabled && (self.catalog_state.lx_playing || self.pending.is_some()) {
                    self.stop_catalog_playback();
                    self.refresh_player();
                }
                self.save();
                self.set_status(if disabled {
                    "LX 音源已停用。"
                } else {
                    "LX 音源已启用。"
                });
                settings::catalog_changed(&self.library.preferences, &self.status);
            }
            _ => {}
        }
    }

    pub(super) unsafe fn on_catalog(&mut self, event: Event) {
        match event {
            Event::LxEnabled(serial, result) if serial == self.catalog_state.serial => {
                self.catalog_state.loading = false;
                let stopped = self
                    .catalog_state
                    .reading
                    .take()
                    .is_some_and(|flag| flag.load(Ordering::Acquire));
                if stopped {
                    self.set_status("已取消启用 LX 音源。");
                } else {
                    match result {
                        Err(err) => self.set_status(err),
                        Ok(selection) if !self.lan_active() => {
                            let summary = format!("已启用 LX 音源：{}", selection.details.name);
                            crate::lx_source::recognize::upsert(
                                &mut self.library.preferences.lx_metadata,
                                selection.details.clone(),
                            );
                            self.library.preferences.lx_source = Some(selection);
                            self.library.preferences.lx_disabled = false;
                            self.clear_prefetch();
                            if std::mem::take(&mut self.catalog_state.lx_playing) {
                                self.stop_catalog_playback();
                                self.refresh_player();
                            }
                            self.save();
                            self.set_status(summary);
                        }
                        Ok(_) => self.set_status("房间内不能切换音源，请退出后再启用。"),
                    }
                }
                settings::catalog_changed(&self.library.preferences, &self.status);
            }
            Event::Prepared(serial, restore, result) if serial == self.catalog_state.serial => {
                self.catalog_state.loading = false;
                let was_cancelled = self
                    .catalog_state
                    .reading
                    .take()
                    .is_some_and(|flag| flag.load(Ordering::Acquire));
                if was_cancelled {
                    self.set_status("已取消 JS 音源读取，未切换来源。");
                    settings::catalog_changed(&self.library.preferences, &self.status);
                    return;
                }
                match result {
                    Err(message) => self.set_status(message),
                    Ok(_) if self.lan_active() => {
                        self.set_status("已在房间内，未更改来源。请退房后再导入。")
                    }
                    Ok((path, prepared, skipped)) => {
                        let hosts = prepared.allowed_hosts();
                        let prompt = match prepared.endpoint_host() {
                            None if crate::authorized::is_script_path(&path) => format!(
                                "启用受限 JS 音源「{}」？\n\n播放域名：{}\n\n只解析声明和准许的筛选表达式，不运行任意脚本。仅在音源有权提供这些录音且你信任这些域名时继续。播放或保存时才连接这些域名，不发送账号或本机文件。",
                                prepared.provider(),
                                hosts.join("、")
                            ),
                            Some(host) => format!(
                                "运行「{}」？\n\n目录：{host}\n播放域名：{}\n\n仅在已获授权且信任这些站点时继续。确认后会通过 HTTPS 读取列表，并在下次启动时重新获取。不会执行脚本、上传文件或发送网易云账号。",
                                prepared.provider(),
                                hosts.join("、")
                            ),
                            None => format!(
                                "使用「{}」？\n\n播放域名：{}\n\n请仅使用已获授权的来源。确认后允许在播放或保存时访问以上域名。",
                                prepared.provider(),
                                hosts.join("、")
                            ),
                        };
                        if !restore && !hosts.is_empty() && !self.ui.confirm(&prompt) {
                            self.set_status("已取消。本次没有请求新音源。");
                        } else if self.lan_active() || self.catalog_state.serial != serial {
                            self.set_status("状态已变化，未切换音源。");
                        } else {
                            self.catalog_state.loading = true;
                            if prepared.endpoint_host().is_some() {
                                self.set_status("正在请求已确认的 HTTPS 曲库…");
                            }
                            self.send_work(move |tx, hwnd| {
                                let result = prepared
                                    .load()
                                    .map(|c| (path, Arc::new(c), skipped))
                                    .map_err(|e| e.to_string());
                                complete(
                                    tx,
                                    hwnd,
                                    Work::Catalog(Event::Loaded(serial, restore, result)),
                                )
                            });
                        }
                    }
                }
                settings::catalog_changed(&self.library.preferences, &self.status);
            }
            Event::Loaded(serial, restore, result) if serial == self.catalog_state.serial => {
                self.catalog_state.loading = false;
                match result {
                    Err(message) => self.set_status(message),
                    Ok(_) if self.lan_active() => {
                        self.set_status("已在房间内，未切换音源。离开后可重新读取。")
                    }
                    Ok((_, ref cat, _)) if cat.is_empty() => {
                        self.set_status("来源未返回可播放曲目，未切换曲库。")
                    }
                    Ok((path, cat, skipped)) => {
                        let p = &mut self.library.preferences;
                        p.catalog_builtin = false;
                        p.catalog_path = Some(path);
                        p.catalog_digest = Some(cat.digest().to_owned());
                        let name = cat.provider().to_owned();
                        let count = cat.len();
                        self.catalog_change(Some(cat), restore);
                        if !restore {
                            let skipped = if skipped > 0 {
                                format!("，跳过 {skipped} 个文件")
                            } else {
                                String::new()
                            };
                            self.set_status(format!(
                                "已载入 {name} · {count} 首{skipped}。可从音乐库的「授权曲库」打开。"
                            ));
                        }
                    }
                }
                settings::catalog_changed(&self.library.preferences, &self.status);
            }
            Event::Exported(result) => {
                self.catalog_state.exporting = false;
                match result {
                    Ok(file) => self.set_status(format!(
                        "原样保存成功：{}",
                        file.file_name().unwrap_or_default().to_string_lossy()
                    )),
                    Err(e) => self.set_status(e),
                }
            }
            Event::Media(epoch, id, label, album, ms) if epoch == self.generation => {
                if let Some(index) = self.queue.index
                    && let Some(t) = self.queue.tracks.get_mut(index)
                    && t.origin == Origin::Authorized(id)
                {
                    t.milliseconds = ms;
                    if t.album.trim().is_empty() {
                        t.album = album;
                    }
                    self.catalog_state.audio_label = label;
                    if self.screen == View::Queue {
                        self.rebuild(Some(index));
                    }
                    self.refresh_player();
                }
            }
            _ => {}
        }
    }

    pub(super) unsafe fn start_catalog_audio(
        &mut self,
        generation: u64,
        id: u64,
        cancel: Arc<AtomicBool>,
    ) {
        self.catalog_state.audio_label.clear();
        let job = AudioJob {
            catalog: self.catalog.clone(),
            generation,
            id,
            cancel,
        };
        let jobs = self.catalog_state.jobs.clone();
        let first = jobs.lock().unwrap_or_else(|e| e.into_inner()).enqueue(job);
        if let Some(mut job) = first {
            self.send_work(move |tx, hwnd| {
                loop {
                    audio_job(job, tx.clone(), hwnd);
                    let pending = jobs.lock().unwrap_or_else(|e| e.into_inner()).finish();
                    let Some(next) = pending else { break };
                    job = next;
                }
            });
        }
    }

    pub(super) unsafe fn save_catalog_audio(&mut self, id: u64) {
        if self.catalog_state.exporting {
            self.set_status("正在保存另一首歌，请稍候。");
            return;
        }
        let Some(catalog) = self.catalog.clone() else {
            self.set_status("本机没有授权曲库。");
            return;
        };
        if !catalog.get(id).is_some_and(|r| r.allow_download) {
            self.set_status("此来源未授权保存原始音频。");
            return;
        }
        let Some(dir) = self
            .ui
            .pick_directory(windows_sys::w!("保存原始音频到（不覆盖同名文件）"))
        else {
            return;
        };
        self.catalog_state.exporting = true;
        self.set_status("正在核对文件内容与实际音频格式…");
        self.send_work(move |tx, hwnd| {
            let result = catalog_tracks::save_original(&catalog, id, &dir);
            complete(tx, hwnd, Work::Catalog(Event::Exported(result)));
        });
    }
}
