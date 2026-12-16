//! Adapter between the WIN32 app's own account/player and the LAN timeline.
use super::lan_badge_state::{self, Review};
use super::*;
use crate::lan_adapters::{RoomList, placeholder};
use crate::lan_room::{LanAction, LanSession, RoomAudio, RoomRole, RoomSource, RoomView};
use crate::lan_sync::{Alignment, alignment};
use std::net::SocketAddrV4;

pub(super) const MESSAGE: u32 = WM_APP + 4;
pub(super) const TIMER_ID: usize = 0x4b4d;
const POLL_MS: u32 = 80;
const METADATA_BATCH: usize = 100;
static BADGE_ROOM: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
static QUEUE_EPOCH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

pub(super) struct Personal {
    pub(super) queue: Queue,
    pub(super) position_ms: u64,
}

#[derive(Default)]
pub(super) struct Controller {
    session: Option<LanSession>,
    badge: lan_badge_state::State,
    badge_room: u64,
    request_titles: HashMap<u64, Option<String>>,
    request_title_lookup: Option<u64>,
    pub(super) personal: Option<Personal>,
    message: String,
    source: Option<u64>,
    pub(super) lx_audio: Option<RoomAudio>,
    pub(super) follow_audio: Option<RoomAudio>,
    last_source: Option<Instant>,
    applied: Option<u64>,
    last_alignment: Option<Instant>,
    failed: bool,
    last_sent: Option<(Option<u64>, bool, Instant)>,
    discontinuity: bool,
    dequeued: Option<u64>,
    active_role: Option<RoomRole>,
    profile_at: Option<Instant>,
    published: Option<RoomList>,
    received: Option<RoomList>,
    bind_hint: String,
    virtual_listen_addr: Option<SocketAddrV4>,
    metadata_epoch: u64,
    metadata_at: Option<Instant>,
    metadata_inflight: bool,
    attempted: HashSet<u64>,
    promote_pending: Option<(u64, Instant, u64, bool)>,
}

impl App {
    pub(super) fn lan_active(&self) -> bool {
        self.lan.session.is_some()
    }
    pub(super) fn lan_catalog(&self) -> bool {
        self.lan
            .session
            .as_ref()
            .is_some_and(LanSession::uses_catalog)
    }
    pub(super) fn lan_lx(&self) -> bool {
        self.lan
            .session
            .as_ref()
            .is_some_and(LanSession::requires_lx)
    }
    pub(super) unsafe fn stop_catalog_playback(&mut self) {
        self.lan_cancel_audio();
        self.queue.index = None;
    }

    // The selected provider is bound to the invitation. Never treat a room
    // recording as an arbitrary service URL or as a numeric NetEase request.
    pub(super) unsafe fn request_track(&mut self, track: &Track) {
        let id = if self.lan_catalog() {
            self.catalog
                .as_deref()
                .and_then(|cat| catalog_tracks::wire_for(cat, track))
        } else {
            match track.origin {
                Origin::NetEase(id) => Some(id),
                _ => None,
            }
        };
        if let Some(id) = id {
            self.lan_request(id);
        } else {
            self.room_error("请选择与当前房间相符的录音，不能混用来源。");
        }
    }

    unsafe fn room_error(&mut self, message: &str) {
        self.lan.message = message.into();
        self.set_status(message);
    }

    pub(super) unsafe fn allow_room_selection(&mut self, index: usize) -> bool {
        if !self.lan_active() {
            return true;
        }
        let Some(item) = self.queue.tracks.get(index) else {
            return false;
        };
        if self.lan_lx() && !matches!(item.origin, Origin::NetEase(_)) {
            self.lan_cancel_audio();
            self.queue.index = None;
            self.lan_publish(true);
            self.room_error("此房间使用 LX，请选择网易云歌曲。");
            self.refresh_player();
            return false;
        }
        if self.lan_catalog() {
            let Some(catalog) = self.catalog.as_deref() else {
                return false;
            };
            let Some(recording) =
                catalog_tracks::wire_for(catalog, item).and_then(|id| catalog.get(id))
            else {
                self.lan_cancel_audio();
                self.lan.failed = true;
                if !self.lan_guest() {
                    self.queue.index = None;
                    self.lan_publish(true);
                }
                self.room_error("本机授权曲库缺少同版录音，未切换其他音源。请选择另一首。");
                self.refresh_player();
                return false;
            };
            self.queue.tracks[index] = catalog_tracks::track(recording);
            self.lan.message.clear();
        } else if matches!(item.origin, Origin::Authorized(_)) {
            self.lan_cancel_audio();
            self.queue.index = None;
            self.lan_publish(true);
            self.room_error("这是普通网易云房间。要使用授权录音，请新建授权曲库房间。");
            self.refresh_player();
            return false;
        }
        true
    }

    // Rebind an already-playing entry on creation. A previously opened
    // NetEase decoder cannot be published as a catalog recording, even if
    // the personal queue happened to contain the corresponding account ID.
    unsafe fn establish_catalog_host(&mut self) {
        let position = self
            .player
            .as_ref()
            .map_or(self.restore_at, |p| p.position().as_millis() as u64);
        let playing = self.player.as_ref().is_some_and(|p| p.playing()) || self.pending.is_some();
        self.lan.personal = Some(Personal {
            queue: self.queue.clone(),
            position_ms: position,
        });
        self.clear_prefetch();
        self.play_on_arrival = false;
        self.intelligence_request = None;
        self.video_generation = self.video_generation.wrapping_add(1);
        video::close();
        let Some(cat) = self.catalog.clone() else {
            return;
        };
        let keep = self
            .current()
            .is_some_and(|t| matches!(t.origin,Origin::Authorized(id) if cat.get(id).is_some()));
        // Preserve the host's full account playlist and original order. Only the
        // selected audio is rebound here. The transmitted queue contains just
        // the verified provider IDs; no URL or account playback ID is sent.
        if !keep {
            let selected = self
                .current()
                .and_then(|t| catalog_tracks::wire_for(&cat, t))
                .and_then(|id| cat.get(id))
                .map(catalog_tracks::track);
            self.lan_cancel_audio();
            if let (Some(index), Some(track)) = (self.queue.index, selected) {
                self.queue.tracks[index] = track;
            } else {
                if self.queue.index.is_some() {
                    self.room_error("当前歌曲在授权曲库没有唯一同版录音，未播放。请换一首。");
                }
                self.queue.index = None;
            }
        }
        self.queue.radio = false;
        self.queue.collection = None;
        self.queue.collection_epoch = None;
        self.queue.source_id = 0;
        if !keep
            && let Some(index) = self.queue.index
            && playing
        {
            self.start_audio_in_queue(index, 0, None);
            self.restore_at = position;
        }
        if self.screen == View::Queue {
            self.rebuild(self.queue.index);
        }
        self.refresh_player();
    }
    pub(super) fn lan_guest(&self) -> bool {
        self.lan.active_role == Some(RoomRole::Guest)
    }

    pub(super) fn lan_current_id(&self) -> Option<u64> {
        match self.current().map(|track| &track.origin) {
            Some(Origin::Authorized(id)) if self.lan_catalog() => Some(*id),
            Some(Origin::NetEase(id))
                if !self.lan_catalog() && *id > 0 && *id < crate::lan_room::CATALOG_BIT =>
            {
                Some(*id)
            }
            _ => None,
        }
    }

    pub(super) unsafe fn lan_window(&mut self) {
        if self.lan.session.is_none() {
            self.lan.bind_hint = crate::lan_room::default_bind_ip()
                .map(|ip| format!("{ip}:48370"))
                .unwrap_or_default();
        }
        let dark = self.ui.room_uses_dark_theme();
        if lan_room::open(self.ui.window, dark, MESSAGE) {
            self.lan_refresh();
        } else {
            self.set_status("无法打开一起听窗口。");
        }
    }

    pub(super) unsafe fn lan_actions(&mut self) {
        for action in lan_room::take_actions(self.ui.window) {
            use lan_room::Action;
            match action {
                Action::Host {
                    bind,
                    nickname,
                    remote,
                    endpoint,
                    split,
                } if self.lan.session.is_none() => {
                    let virtual_host = remote && !split && endpoint.is_empty();
                    let source = RoomSource::Lx;
                    let session = bind
                        .parse::<SocketAddrV4>()
                        .map_err(|_| "请输入本机监听的 IPv4:端口。".to_owned())
                        .and_then(|addr| {
                            if split {
                                LanSession::host_split_for_source(
                                    source,
                                    *addr.ip(),
                                    addr.port(),
                                    &endpoint,
                                    &nickname,
                                )
                            } else if virtual_host {
                                LanSession::host_virtual_for_source(
                                    source,
                                    *addr.ip(),
                                    addr.port(),
                                    &nickname,
                                )
                            } else if remote {
                                LanSession::host_remote_for_source(
                                    source,
                                    *addr.ip(),
                                    addr.port(),
                                    &endpoint,
                                    &nickname,
                                )
                            } else {
                                LanSession::host_for_source(
                                    source,
                                    *addr.ip(),
                                    addr.port(),
                                    &nickname,
                                )
                            }
                        });
                    self.lan_attach(session, virtual_host);
                }
                Action::OpenSplitter => {
                    if port_split_window::launch().is_err() {
                        self.lan.message = "无法打开独立的端口分流窗口。".into();
                    }
                }
                Action::Join {
                    invitation,
                    nickname,
                } if self.lan.session.is_none() => {
                    if let Ok(RoomSource::Catalog(pin)) =
                        crate::lan_room::invitation_source(&invitation)
                        && self.catalog.as_deref().map(catalog_tracks::provider_pin) != Some(pin)
                        && !self.accept_builtin_invite(pin)
                    {
                        self.room_error("需要与房主同一来源的授权曲库。请先到设置导入自己的清单。");
                        continue;
                    }
                    self.lan_attach(LanSession::join_invitation(&invitation, &nickname), false);
                }
                Action::Leave => {
                    let continues = self.lan.session.as_ref().is_some_and(|s| {
                        let view = s.view();
                        view.self_id == 1 && view.role == RoomRole::Guest && view.members.len() > 1
                    });
                    self.lan_leave(if continues {
                        "已退出，仍为其他成员托管连接。关闭 Kumori 会结束该房间。"
                    } else {
                        "已离开一起听房间。"
                    });
                }
                Action::Chat { text } => {
                    if self.lan_send(LanAction::Chat { text }) {
                        self.lan.message.clear();
                    }
                }
                Action::Transfer { member_id } => {
                    if self.lan_send(LanAction::Transfer { member_id }) {
                        self.lan.message = "正在移交房主权限…".into();
                    }
                }
                Action::RenewInvite => {
                    if self.lan_send(LanAction::RenewInvite) {
                        self.lan.message.clear();
                    }
                }
                Action::Submit { track_id } => self.lan_request(track_id),
                Action::SubmitCurrent => {
                    let selected = self
                        .selection()
                        .and_then(|i| self.source().get(i))
                        .or_else(|| self.current())
                        .cloned();
                    if let Some(track) = selected {
                        self.request_track(&track);
                    } else {
                        self.lan.message = "请先在 Kumori 选中一首歌，或填写歌曲 ID。".into();
                    }
                }
                Action::Decide {
                    epoch,
                    request_id,
                    approve,
                } => {
                    self.lan_submit_review(epoch, request_id, approve);
                }
                Action::PlayApproved => {
                    if !self.lan_play_approved() {
                        self.lan.message = "房间暂无已批准的待播歌曲。".into();
                    }
                }
                _ => {}
            }
        }
        self.lan_refresh();
    }

    unsafe fn lan_attach(&mut self, session: Result<LanSession, String>, virtual_host: bool) {
        match session {
            Ok(session) => {
                self.lan.message.clear();
                self.lan.virtual_listen_addr = virtual_host.then(|| session.bound_addr()).flatten();
                self.lan.badge.clear();
                self.lan.badge_room = BADGE_ROOM.fetch_add(1, Ordering::Relaxed);
                self.lan.request_titles.clear();
                self.lan.request_title_lookup = None;
                let joining_lx = session.requires_lx() && session.view().role == RoomRole::Guest;
                if joining_lx {
                    self.lan.personal = Some(Personal {
                        queue: self.queue.clone(),
                        position_ms: self.player.as_ref().map_or(self.restore_at, |player| {
                            player.position().as_millis() as u64
                        }),
                    });
                }
                if session.requires_lx() || self.catalog_state.lx_playing {
                    self.stop_catalog_playback();
                    self.refresh_player();
                }
                self.lan.session = Some(session);
                if SetTimer(self.ui.window, TIMER_ID, POLL_MS, None) == 0 {
                    self.lan_leave("无法启动一起听计时器，房间已关闭。");
                } else {
                    self.lan_tick();
                }
            }
            Err(error) => self.lan.message = error,
        }
    }

    fn lan_send(&mut self, action: LanAction) -> bool {
        let result = self.lan.session.as_ref().map_or_else(
            || Err("请先开房或加入房间。".into()),
            |session| session.send(action),
        );
        match result {
            Ok(()) => true,
            Err(error) => {
                self.lan.message = error;
                false
            }
        }
    }

    pub(super) unsafe fn lan_request(&mut self, track_id: u64) {
        let track_id = if self.lan_catalog() {
            let Some(r) = self.catalog.as_deref().and_then(|cat| {
                if track_id >= crate::lan_room::CATALOG_BIT {
                    cat.get(track_id)
                } else {
                    cat.for_netease(track_id)
                }
            }) else {
                self.room_error("这首歌未在本机授权曲库中，请选择曲库里的歌。");
                return;
            };
            r.wire_id
        } else {
            track_id
        };
        if self.lan_send(LanAction::Request { song_id: track_id }) {
            self.lan.message = "已提交点歌申请，等待房主审核。".into();
            self.set_status("已提交一起听点歌申请。");
        }
    }

    unsafe fn lan_cancel_audio(&mut self) {
        self.catalog_state.lx_playing = false;
        self.lan.lx_audio = None;
        self.clear_prefetch();
        self.finish_listen();
        if let Some(pending) = self.pending.take() {
            pending.store(true, Ordering::Relaxed);
        }
        self.player = None;
        self.generation = self.generation.wrapping_add(1);
        self.restore_at = 0;
        self.auto_skip = 0;
        self.scrub = false;
        self.source_lyrics.clear();
        self.lyric_index = None;
        self.ui.lyrics(&[], None);
        self.ui.track_cover(None);
    }

    pub(super) unsafe fn lan_leave(&mut self, reason: &str) {
        // Closing the panel is not a Leave action. Never persist the borrowed
        // room queue to the member's personal saved session (also after handoff).
        self.lan.session.take();
        self.lan.active_role = None;
        self.ui.host_rtt(None);
        KillTimer(self.ui.window, TIMER_ID);
        if let Some(personal) = self.lan.personal.take() {
            self.lan_cancel_audio();
            self.queue = personal.queue;
            self.restore_at = personal.position_ms;
            if self.screen == View::Queue {
                self.rebuild(self.queue.index);
            }
            self.refresh_player();
        }
        self.set_status(reason);
        self.lan = Controller {
            message: reason.into(),
            bind_hint: std::mem::take(&mut self.lan.bind_hint),
            ..Controller::default()
        };
        self.lan_refresh();
    }

    unsafe fn lan_start_guest(&mut self, handoff: bool, view: &RoomView) {
        let position_ms = self.player.as_ref().map_or(self.restore_at, |player| {
            player.position().as_millis() as u64
        });
        // Capture the personal queue *once*, even if the baton goes back and forth.
        // A demoted controller can continue listening to the same local decoder.
        let ongoing = view.playback.as_ref().and_then(|s| s.song_id);
        let keep = handoff
            && ongoing.is_some()
            && self.lan_current_id() == ongoing
            && (self.player.is_some() || self.pending.is_some());
        if keep {
            self.clear_prefetch();
            self.auto_skip = 0;
            self.scrub = false;
        } else {
            self.lan_cancel_audio();
        }
        self.video_generation = self.video_generation.wrapping_add(1);
        self.intelligence_request = None;
        self.play_on_arrival = false;
        video::close();
        if self.lan.personal.is_none() {
            self.lan.personal = Some(Personal {
                queue: self.queue.clone(),
                position_ms,
            });
        }
        self.queue.radio = false;
        self.queue.collection = None;
        self.queue.collection_epoch = None;
        self.queue.source_id = 0;
        self.lan.source = if keep { ongoing } else { None };
        self.lan.follow_audio = if keep {
            view.playback.as_ref().and_then(|p| p.audio.clone())
        } else {
            None
        };
        self.lan.last_source = None;
        self.lan.applied = None;
        self.lan.last_alignment = None;
        self.lan.failed = false;
        self.lan.promote_pending = None;
        self.lan.published = None;
        self.lan.received = None;
        self.lan.dequeued = None;
        self.lan.last_sent = None;
        self.lan.message.clear();
        self.set_status(if handoff && view.self_id == 1 {
            "已移交房主。本机继续托管网络，关闭 Kumori 会结束房间。"
        } else {
            "一起听 · 播放跟随房主。"
        });
    }

    unsafe fn lan_mirror_queue(&mut self, view: &RoomView) {
        let playing = view.playback.as_ref().and_then(|p| p.song_id);
        let incoming = RoomList::reconcile(&view.playlist, view.playlist_index, playing);
        if self.lan.received.as_ref() != Some(&incoming) {
            if self
                .lan
                .received
                .as_ref()
                .is_none_or(|old| old.ids != incoming.ids)
            {
                let tracks = if self.lan_catalog() {
                    incoming.ids.iter().map(|id| self.lan_track(*id)).collect()
                } else {
                    incoming.tracks(
                        self.queue
                            .tracks
                            .iter()
                            .chain(&self.online)
                            .chain(&self.library.favorites),
                    )
                };
                self.queue.tracks = tracks;
                self.lan.attempted.retain(|id| incoming.ids.contains(id));
            }
            self.queue.index = incoming.selected;
            self.lan.received = Some(incoming);
            if self.screen == View::Queue {
                self.rebuild(self.queue.index);
            }
            self.refresh_player();
        }
    }

    // Exactly one batch in flight, and no more than 100 IDs per request.
    // Resolve track names/art from NetEase locally, not from arbitrary room text.
    fn lan_schedule_metadata(&mut self) {
        if self.lan_catalog() {
            return;
        }
        if self.lan.personal.is_none()
            || self.lan.metadata_inflight
            || self
                .lan
                .metadata_at
                .is_some_and(|at| at.elapsed() < Duration::from_millis(1000))
        {
            return;
        }
        let mut ids = Vec::new();
        for track in &self.queue.tracks {
            if track.milliseconds == 0
                && let Origin::NetEase(id) = track.origin
                && Some(id) != self.lan.source
                && self.lan.attempted.insert(id)
            {
                ids.push(id);
                if ids.len() == METADATA_BATCH {
                    break;
                }
            }
        }
        if ids.is_empty() {
            return;
        }
        self.lan.metadata_epoch = QUEUE_EPOCH.fetch_add(1, Ordering::Relaxed);
        self.lan.metadata_at = Some(Instant::now());
        self.lan.metadata_inflight = true;
        let epoch = self.lan.metadata_epoch;
        let session = self.session.clone();
        self.send_work(move |tx, hwnd| {
            let tracks = netease::collection_tracks(&ids, session.as_ref()).unwrap_or_default();
            complete(tx, hwnd, Work::LanQueueBatch(epoch, tracks));
        });
    }

    pub(super) unsafe fn lan_queue_details(&mut self, epoch: u64, tracks: Vec<Track>) {
        if self.lan.metadata_epoch != epoch || self.lan.session.is_none() {
            return;
        }
        self.lan.metadata_inflight = false;
        let resolved: HashMap<_, _> = tracks.into_iter().map(|t| (t.origin.clone(), t)).collect();
        let mut changed = false;
        for track in &mut self.queue.tracks {
            if track.milliseconds == 0
                && let Some(known) = resolved.get(&track.origin)
            {
                *track = known.clone();
                changed = true;
            }
        }
        if changed {
            if self.screen == View::Queue {
                self.rebuild(self.queue.index);
            }
            self.refresh_player();
        }
    }

    pub(super) unsafe fn lan_tick(&mut self) {
        let Some(view) = self.lan.session.as_ref().map(LanSession::view) else {
            return;
        };
        if !view.connected
            && let Some(error) = view.error.as_deref()
        {
            self.lan_leave(error);
            return;
        }
        self.ui
            .host_rtt(if view.connected && view.role == RoomRole::Guest {
                view.host_rtt_ms
            } else {
                None
            });
        if view.connected {
            let profile = (
                self.session.as_ref().map(Session::id),
                self.session.as_ref().and_then(Session::room_avatar),
            );
            // The avatar can arrive immediately after sign-in. Wait for the
            // coordinator's reflected state, rather than assuming a queued
            // profile passed the room's 500 ms update gate.
            let pending = view
                .members
                .iter()
                .find(|m| m.id == view.self_id)
                .is_some_and(|m| m.netease_id != profile.0 || m.avatar != profile.1);
            if pending
                && self
                    .lan
                    .profile_at
                    .is_none_or(|at| at.elapsed() >= Duration::from_millis(650))
            {
                self.lan.profile_at = Some(Instant::now());
                self.lan_send(LanAction::Profile {
                    netease_id: profile.0,
                    avatar: profile.1,
                });
            }
            if self.lan.active_role != Some(view.role) {
                let before = self.lan.active_role;
                self.lan.active_role = Some(view.role);
                match view.role {
                    RoomRole::Guest => self.lan_start_guest(before == Some(RoomRole::Host), &view),
                    RoomRole::Host if before.is_none() && self.lan_catalog() => {
                        self.establish_catalog_host()
                    }
                    RoomRole::Host if before == Some(RoomRole::Guest) => {
                        self.lan_mirror_queue(&view);
                        if self.lan_lx() && self.lan.lx_audio.is_none() {
                            self.lan.lx_audio =
                                view.playback.as_ref().and_then(|p| p.audio.clone());
                        }
                        self.lan.last_sent = None;
                        self.lan.published = None;
                        self.lan.discontinuity = true;
                        self.lan.message.clear();
                        self.set_status("你已成为房主。播放和点歌审核已交给你。");
                        if self.screen == View::Queue {
                            self.rebuild(self.queue.index);
                        }
                        // Do not broadcast a spurious rewind when taking control
                        // in the middle of a load or right after joining.
                        if let Some(play) = view.playback.as_ref()
                            && let Some(id) = play.song_id
                            && let Some(index) = self.queue.index
                        {
                            let at = view.estimated_position_ms.unwrap_or(play.position_ms);
                            if self.lan.source != Some(id)
                                || (self.player.is_none() && self.pending.is_none())
                            {
                                self.lan.source = Some(id);
                                self.lan.promote_pending =
                                    Some((id, Instant::now(), at, play.playing));
                                self.start_audio_in_queue(index, 0, None);
                                self.lan_metadata(id);
                            }
                            if self.pending.is_some() {
                                self.lan.promote_pending =
                                    Some((id, Instant::now(), at, play.playing));
                            }
                        }
                    }
                    _ => {}
                }
            }
            match view.role {
                RoomRole::Host => self.lan_publish(false),
                RoomRole::Guest => {
                    self.lan_mirror_queue(&view);
                    self.lan_follow(&view);
                }
            }
            self.lan_schedule_metadata();
        }
        self.lan_refresh();
    }

    pub(super) fn lan_publish(&mut self, discontinuity: bool) {
        let Some(session) = &self.lan.session else {
            return;
        };
        if self.lan.active_role != Some(RoomRole::Host) || session.view().role != RoomRole::Host {
            return;
        }
        let list = if self.lan_catalog() {
            let Some(cat) = self.catalog.as_deref() else {
                return;
            };
            RoomList::project_by(&self.queue.tracks, self.queue.index, |item| {
                catalog_tracks::wire_for(cat, item)
            })
        } else {
            RoomList::project(&self.queue.tracks, self.queue.index)
        };
        if self.lan.published.as_ref() != Some(&list)
            && session
                .send(LanAction::Playlist {
                    song_ids: list.ids.clone(),
                    index: list.selected,
                })
                .is_ok()
        {
            self.lan.published = Some(list);
        }
        if let Some((id, _, _, _)) = self.lan.promote_pending {
            if self.lan_current_id() == Some(id) && self.pending.is_some() {
                return;
            }
            self.lan.promote_pending = None;
        }
        self.lan.discontinuity |= discontinuity;
        let song_id = self.lan_current_id();
        let player = self.player.as_ref().filter(|_| song_id.is_some());
        let position_ms = player.map_or(0, |player| player.position().as_millis() as u64);
        let playing = player.is_some_and(|p| p.playing() && !p.buffering() && !p.finished());
        if self.lan.discontinuity
            || self.lan.last_sent.is_none_or(|(last, was_playing, at)| {
                last != song_id
                    || was_playing != playing
                    || at.elapsed() >= Duration::from_millis(500)
            })
        {
            if session
                .send(LanAction::Publish {
                    song_id,
                    position_ms: position_ms.min(86_400_000),
                    playing,
                    discontinuity: self.lan.discontinuity,
                    audio: song_id.and_then(|_| self.lan.lx_audio.clone()),
                })
                .is_ok()
            {
                self.lan.last_sent = Some((song_id, playing, Instant::now()));
                self.lan.discontinuity = false;
            }
        }
    }

    fn lan_existing_title(&self, id: u64) -> Option<&str> {
        if self.lan_catalog() {
            return self
                .catalog
                .as_deref()?
                .get(id)
                .map(|r| r.key.title.as_str());
        }
        self.queue
            .tracks
            .iter()
            .find(|track| track.origin == Origin::NetEase(id))
            .map(|track| track.name.as_str())
    }

    fn lan_find(&self, id: u64) -> Option<Track> {
        let matches = |track: &&Track| {
            track.origin == Origin::NetEase(id) && track.milliseconds != 0 && !track.name.is_empty()
        };
        self.queue
            .tracks
            .iter()
            .chain(&self.online)
            .chain(&self.library.favorites)
            .find(matches)
            .cloned()
    }

    fn lan_track(&self, id: u64) -> Track {
        if self.lan_catalog() {
            return self
                .catalog
                .as_ref()
                .and_then(|cat| cat.get(id))
                .map(catalog_tracks::track)
                .unwrap_or_else(|| catalog_tracks::placeholder(id));
        }
        self.lan_find(id).unwrap_or_else(|| placeholder(id))
    }

    fn lan_metadata(&self, id: u64) {
        if self.lan_catalog() {
            return;
        }
        let generation = self.generation;
        let session = self.session.clone();
        self.send_work(move |tx, hwnd| {
            if let Ok(tracks) = netease::collection_tracks(&[id], session.as_ref())
                && let Some(track) = tracks
                    .into_iter()
                    .find(|track| track.origin == Origin::NetEase(id))
            {
                complete(tx, hwnd, Work::LanMetadata(generation, track));
            }
        });
    }

    pub(super) unsafe fn lan_play_approved(&mut self) -> bool {
        let Some(view) = self.lan.session.as_ref().map(LanSession::view) else {
            return false;
        };
        if view.role != RoomRole::Host || !view.connected {
            return false;
        }
        let Some(front) = view.queue.first() else {
            return false;
        };
        if self.lan.dequeued == Some(front.id) {
            // The last pop hasn't reached the view yet; don't play it twice.
            return true;
        }
        if !self.lan_send(LanAction::PopQueue) {
            return false;
        }
        self.lan.dequeued = Some(front.id);
        let track = self.lan_track(front.song_id);
        let needs_metadata = track.milliseconds == 0;
        let index = self
            .queue
            .index
            .map_or(0, |index| index + 1)
            .min(self.queue.tracks.len());
        self.queue.tracks.insert(index, track);
        self.queue.radio = false;
        self.start(index);
        if needs_metadata {
            self.lan_metadata(front.song_id);
        }
        true
    }

    unsafe fn lan_follow(&mut self, view: &RoomView) {
        let Some(remote) = view.playback.as_ref() else {
            return;
        };
        let Some(id) = remote.song_id else {
            self.lan.follow_audio = None;
            if self.lan.source.take().is_some() {
                self.lan_cancel_audio();
                self.queue.index = None;
                if self.screen == View::Queue {
                    self.rebuild(None);
                }
                self.refresh_player();
            }
            return;
        };
        if self.lan_lx() && remote.audio.is_none() {
            if self.lan.source.take().is_some() {
                self.lan_cancel_audio();
                self.refresh_player();
            }
            self.lan.follow_audio = None;
            self.lan.message = "正在等房主获取音源…".into();
            return;
        }
        let target = view.estimated_position_ms.unwrap_or(remote.position_ms);
        if self.lan.source != Some(id)
            || self.lan.follow_audio != remote.audio
            || (!self.lan.failed && self.pending.is_none() && self.player.is_none())
        {
            // A stale completion can be discarded if the host switches A→B→A
            // while A is being opened. Re-open A if no decoder survived.
            // Do not let an untrusted room exhaust the member's HTTP worker pool.
            if self
                .lan
                .last_source
                .is_some_and(|at| at.elapsed() < Duration::from_millis(800))
            {
                if let Some(player) = &mut self.player {
                    player.pause();
                }
                return;
            }
            let Some(index) = self.queue.index else {
                return;
            };
            let needs_metadata = self.current().is_some_and(|t| t.milliseconds == 0);
            self.lan.source = Some(id);
            self.lan.follow_audio.clone_from(&remote.audio);
            self.lan.message.clear();
            self.lan.last_source = Some(Instant::now());
            self.lan.applied = None;
            self.lan.last_alignment = None;
            self.lan.failed = false;
            self.start_audio_in_queue(index, 0, None);
            if needs_metadata {
                self.lan_metadata(id);
            }
            return;
        }
        if self.lan.failed {
            return;
        }
        let Some(player) = &mut self.player else {
            return;
        };
        let discontinuity = self.lan.applied != Some(remote.revision);
        let correction = alignment(
            target,
            player.position().as_millis() as u64,
            player.duration.as_millis() as u64,
            remote.playing,
            player.playing(),
            player.finished(),
            player.buffering(),
            discontinuity,
            view.uncertainty_ms,
        );
        if !discontinuity
            && matches!(correction, Alignment::Resume(_) | Alignment::Seek(_))
            && self
                .lan
                .last_alignment
                .is_some_and(|at| at.elapsed() < Duration::from_millis(750))
        {
            return;
        }
        let mut changed = correction != Alignment::Hold;
        let result = match correction {
            Alignment::Hold => Ok(()),
            Alignment::Pause => {
                player.pause();
                self.pause_listen();
                Ok(())
            }
            Alignment::Park(ms) | Alignment::Seek(ms) => player.seek(Duration::from_millis(ms)),
            Alignment::Resume(ms) => {
                if player.playing() {
                    player.pause();
                }
                player
                    .seek(Duration::from_millis(ms))
                    .and_then(|_| player.resume_synchronized())
                    .map(|_| {
                        if self.listen_track.is_some() || self.lastfm_track.is_some() {
                            self.listening_since = Some(Instant::now());
                        }
                    })
            }
        };
        if matches!(correction, Alignment::Resume(_) | Alignment::Seek(_)) {
            self.lan.last_alignment = Some(Instant::now());
        }
        self.lan.applied = Some(remote.revision);
        if let Err(error) = result {
            self.lan.failed = true;
            self.lan.message = format!("本机跟播失败：{error}");
            self.lan_cancel_audio();
            changed = true;
        }
        if changed {
            self.refresh_player();
            self.update_lyrics(true);
        }
    }

    pub(super) fn lan_guest_open(&self) -> Option<(u64, bool)> {
        if !self.lan_guest() {
            return self.lan.promote_pending.and_then(|(id, at, pos, playing)| {
                (self.lan_current_id() == Some(id)).then(|| {
                    (
                        pos.saturating_add(if playing {
                            at.elapsed().as_millis() as u64
                        } else {
                            0
                        }),
                        playing,
                    )
                })
            });
        }
        let view = self.lan.session.as_ref()?.view();
        let playback = view.playback.as_ref()?;
        (view.connected
            && playback.song_id == self.lan.source
            && self.lan_current_id() == self.lan.source
            && self.lan.source.is_some())
        .then_some((
            view.estimated_position_ms.unwrap_or(playback.position_ms),
            playback.playing,
        ))
    }

    pub(super) fn lan_audio_failed(&mut self, note: &str) {
        if self.lan_guest() {
            self.lan.failed = true;
            self.lan.message = if self.lan_catalog() {
                format!("{note}。可以重新加入房间后重试。")
            } else {
                note.into()
            };
        }
    }

    pub(super) fn lan_retry_after_login(&mut self) {
        if self.lan_guest() && self.lan.failed {
            self.lan.source = None;
            self.lan.last_source = None;
            self.lan.message.clear();
        }
    }

    fn lan_submit_review(&mut self, epoch: u64, id: u64, approve: bool) -> bool {
        if approve
            && self.lan_catalog()
            && let Some(session) = &self.lan.session
            && let Some(req) = session.view().requests.iter().find(|r| r.id == id)
            && !self
                .catalog
                .as_deref()
                .is_some_and(|cat| cat.get(req.song_id).is_some())
        {
            self.lan.message = "本机缺少该授权录音，不能批准。".into();
            return false;
        }
        let result = self.lan.session.as_ref().map_or_else(
            || Err("房间已退出，未处理这条点歌申请。".into()),
            |session| session.send_review(epoch, id, approve),
        );
        match result {
            Ok(()) => {
                self.lan.message.clear();
                true
            }
            Err(error) => {
                self.lan.message = error;
                false
            }
        }
    }

    pub(super) unsafe fn lan_badge_decide(&mut self, review: Review, decision: Option<bool>) {
        if review.room != self.lan.badge_room || !self.lan.badge.authorizes(review) {
            self.lan_refresh();
            return;
        }
        let Some(approve) = decision else {
            self.lan.badge.dismiss(review);
            self.lan_refresh();
            return;
        };
        if self.lan_submit_review(review.epoch, review.request_id, approve) {
            self.lan.badge.submitted(review, Instant::now());
        } else {
            let error = self.lan.message.clone();
            self.set_status(&error);
        }
        self.lan_refresh();
    }

    fn lan_notice_title(&mut self, song_id: u64) -> String {
        if self.lan_catalog() {
            return self.lan_track(song_id).name;
        }
        let known = self
            .queue
            .tracks
            .iter()
            .chain(&self.online)
            .chain(&self.library.favorites)
            .find(|track| track.origin == Origin::NetEase(song_id) && track.milliseconds != 0)
            .map(|track| track.name.clone());
        if let Some(known) = known.filter(|s| !s.trim().is_empty()) {
            return known;
        }
        if let Some(Some(name)) = self.lan.request_titles.get(&song_id) {
            return name.clone();
        }
        if self.lan.request_title_lookup.is_none()
            && !self.lan.request_titles.contains_key(&song_id)
        {
            self.lan.request_title_lookup = Some(song_id);
            let room = self.lan.badge_room;
            let session = self.session.clone();
            self.send_work(move |tx, hwnd| {
                let title = netease::collection_tracks(&[song_id], session.as_ref())
                    .ok()
                    .and_then(|songs| {
                        songs
                            .into_iter()
                            .find(|s| s.origin == Origin::NetEase(song_id))
                    })
                    .map(|s| {
                        s.name
                            .chars()
                            .filter(|c| !c.is_control())
                            .take(120)
                            .collect::<String>()
                    })
                    .filter(|s| !s.trim().is_empty());
                complete(tx, hwnd, Work::LanRequestTitle(room, song_id, title));
            });
        }
        format!("网易云歌曲 #{song_id}")
    }

    pub(super) unsafe fn lan_request_title(&mut self, room: u64, song: u64, title: Option<String>) {
        if self.lan.badge_room != room || self.lan.request_title_lookup != Some(song) {
            return;
        }
        self.lan.request_title_lookup = None;
        self.lan.request_titles.insert(song, title);
        self.lan_refresh();
    }

    unsafe fn lan_refresh_badge(&mut self, view: Option<&RoomView>) {
        let Some(view) = view.filter(|v| v.connected && v.self_id != 0) else {
            self.lan.badge.clear();
            self.ui.set_listen_notice(false, None);
            return;
        };
        let (room_foreground, chat_readable) = lan_room::chat_presence(self.ui.window);
        let foreground = GetForegroundWindow();
        let may_popup = !room_foreground
            && foreground == self.ui.window
            && IsWindowVisible(self.ui.window) != 0
            && IsIconic(self.ui.window) == 0;
        self.lan.badge.update(
            lan_badge_state::Input {
                room: self.lan.badge_room,
                self_id: view.self_id,
                host_epoch: view.host_epoch(),
                chat_readable,
                may_popup,
                now: Instant::now(),
            },
            view.messages.iter().map(|m| (m.id, m.member_id)),
            view.requests.iter().map(|r| r.id),
        );
        self.lan
            .request_titles
            .retain(|id, _| view.requests.iter().any(|r| r.song_id == *id));
        let notice = self.lan.badge.popup().and_then(|review| {
            let request = view.requests.iter().find(|r| r.id == review.request_id)?;
            Some(ListenRequestNotice {
                review,
                title: self.lan_notice_title(request.song_id),
                requester: Some(request.by.clone()),
            })
        });
        self.ui
            .set_listen_notice(self.lan.badge.unread(), notice.as_ref());
    }

    unsafe fn lan_refresh(&mut self) {
        let mut live_view = None;
        let mut model = lan_room::Model::default();
        model.status.clone_from(&self.lan.message);
        if self.lan.session.is_none() && model.status.is_empty() {
            model.status = "新建房间 · 成员使用房主的 LX 音源，失败时回退网易云。".into();
        }
        model.bind_hint.clone_from(&self.lan.bind_hint);
        model.listen_addr = self.lan.virtual_listen_addr;
        model.default_nick = self
            .session
            .as_ref()
            .map(|s| {
                s.nickname
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(20)
                    .collect()
            })
            .unwrap_or_default();
        if let Some(session) = &self.lan.session {
            let view = session.view();
            model.role = match view.role {
                RoomRole::Host => lan_room::Role::Host,
                RoomRole::Guest => lan_room::Role::Guest,
            };
            model.remote = session.is_remote();
            if view.role == RoomRole::Host
                && let Some(invite) = session.invitation_text()
            {
                model.invitation = invite;
            }
            model.host_epoch = view.host_epoch();
            model.members = view.members.clone();
            model.self_id = view.self_id;
            model.messages = view.messages.clone();
            model.can_invite = view.connected && view.role == RoomRole::Host;
            model.is_creator = view.self_id == 1;
            model.queue = view
                .queue
                .iter()
                .map(|request| {
                    let title = self.lan_existing_title(request.song_id).map_or_else(
                        || {
                            if self.lan_catalog() {
                                "本机缺少该授权录音".into()
                            } else {
                                format!("网易云 {}", request.song_id)
                            }
                        },
                        str::to_owned,
                    );
                    format!("{title} · {}", request.by)
                })
                .collect();
            model.requests = view
                .requests
                .iter()
                .map(|request| lan_room::Request {
                    id: request.id,
                    title: if self.lan_catalog() {
                        format!("{} · {}", request.by, self.lan_track(request.song_id).name)
                    } else {
                        format!("{} · 网易云 {}", request.by, request.song_id)
                    },
                })
                .collect();
            if view.role == RoomRole::Host && session.invite_remaining_ms() == Some(0) {
                model.invitation.clear();
                model.status =
                    "邀请码已过期。点「换邀请码」后可继续邀请，已加入的成员不受影响。".into();
            }
            if model.status.is_empty() {
                model.status = if !view.connected {
                    "正在连接房间…".into()
                } else if let Some(p) = view.playback.as_ref().filter(|p| p.song_id.is_some()) {
                    let title = self.current().map_or("音乐", |track| track.name.as_str());
                    let label = if self.lan_catalog() {
                        "授权曲库 · "
                    } else if session.requires_lx() && self.catalog_state.lx_playing {
                        "LX 音源 · "
                    } else if session.requires_lx() {
                        "网易云备用 · "
                    } else {
                        ""
                    };
                    if p.playing {
                        format!("{label}正在一起听：{title}")
                    } else {
                        format!("{label}等待播放：{title}")
                    }
                } else if self.lan_catalog() {
                    "授权曲库房间 · 请房主打开「音乐库 → 更多 → 授权曲库」播放。".into()
                } else if session.requires_lx() {
                    "LX 音源房间 · 等待房主选择歌曲。".into()
                } else if view.role == RoomRole::Host && self.current().is_some() {
                    "当前是本地歌曲，不在房间共享。请选择网易云歌曲。".into()
                } else {
                    "房间已就绪，正在等房主播放网易云歌曲。".into()
                };
            }
            live_view = Some(view);
        }
        lan_room::update(self.ui.window, &model);
        self.lan_refresh_badge(live_view.as_ref());
    }
}
