//! Adapter between the WIN32 app's own account/player and the LAN timeline.
use super::*;
use crate::lan_adapters::{RoomList, placeholder};
use crate::lan_room::{LanAction, LanSession, RoomRole, RoomView};
use crate::lan_sync::{Alignment, alignment};
use std::net::{Ipv4Addr, SocketAddrV4};

pub(super) const MESSAGE: u32 = WM_APP + 4;
pub(super) const TIMER_ID: usize = 0x4b4d;
const POLL_MS: u32 = 80;
const METADATA_BATCH: usize = 100;
static ROUTER_EPOCH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
static QUEUE_EPOCH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

pub(super) struct Personal {
    pub(super) queue: Queue,
    pub(super) position_ms: u64,
}

#[derive(Default)]
pub(super) struct Controller {
    session: Option<LanSession>,
    pub(super) personal: Option<Personal>,
    message: String,
    source: Option<u64>,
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
    router_ip: Option<Ipv4Addr>,
    router_lookup: Option<u64>,
    metadata_epoch: u64,
    metadata_at: Option<Instant>,
    metadata_inflight: bool,
    attempted: HashSet<u64>,
    promote_pending: Option<(u64, Instant, u64, bool)>,
}

fn invitation(raw: &str) -> Result<(SocketAddrV4, &str), String> {
    let mut fields = raw.split_whitespace();
    let address = fields
        .next()
        .and_then(|part| part.parse::<SocketAddrV4>().ok());
    let code = fields.next();
    match (address, code, fields.next()) {
        (Some(address), Some(code), None) if address.ip().is_private() && address.port() != 0 => {
            Ok((address, code))
        }
        _ => Err("请粘贴完整的房主邀请：局域网 IPv4:端口 和邀请码。".into()),
    }
}

fn remote_invitation(raw: &str) -> Result<(&str, &str), String> {
    let mut fields = raw.split_whitespace();
    match (fields.next(), fields.next(), fields.next(), fields.next()) {
        (Some("KUMORI-REMOTE/1"), Some(endpoint), Some(code), None) => Ok((endpoint, code)),
        _ => Err("请粘贴完整的异地邀请（以 KUMORI-REMOTE/1 开头）。".into()),
    }
}

impl App {
    pub(super) fn lan_guest(&self) -> bool {
        self.lan.active_role == Some(RoomRole::Guest)
    }

    pub(super) fn lan_current_id(&self) -> Option<u64> {
        match self.current().map(|track| &track.origin) {
            Some(Origin::NetEase(id)) if *id > 0 => Some(*id),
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
            if self.lan.session.is_none() && self.lan.router_lookup.is_none() {
                let epoch = ROUTER_EPOCH.fetch_add(1, Ordering::Relaxed);
                self.lan.router_ip = None;
                self.lan.router_lookup = Some(epoch);
                // Windows enumerates configured adapters locally. Keep the
                // lookup off the UI thread; do not dial Internet or a router.
                self.send_work(move |tx, hwnd| {
                    complete(
                        tx,
                        hwnd,
                        Work::LanRouterIp(epoch, crate::lan_bind::router_ip()),
                    );
                });
            }
            self.lan_refresh();
        } else {
            self.set_status("无法打开一起听窗口。");
        }
    }

    pub(super) unsafe fn lan_router_ip_ready(&mut self, epoch: u64, ip: Option<Ipv4Addr>) {
        if self.lan.router_lookup != Some(epoch) {
            return;
        }
        self.lan.router_lookup = None;
        if self.lan.session.is_none() {
            self.lan.router_ip = ip;
            self.lan_refresh();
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
                } if self.lan.session.is_none() => {
                    let session = bind
                        .parse::<SocketAddrV4>()
                        .map_err(|_| "请输入本机监听的 IPv4:端口。".to_owned())
                        .and_then(|addr| {
                            if remote {
                                LanSession::host_remote(
                                    *addr.ip(),
                                    addr.port(),
                                    &endpoint,
                                    &nickname,
                                )
                            } else {
                                LanSession::host(*addr.ip(), addr.port(), &nickname)
                            }
                        });
                    self.lan_attach(session);
                }
                Action::Join {
                    invitation: raw,
                    nickname,
                    remote,
                } if self.lan.session.is_none() => {
                    let session = if remote {
                        remote_invitation(&raw).and_then(|(endpoint, key)| {
                            LanSession::join_remote(endpoint, key, &nickname)
                        })
                    } else {
                        invitation(&raw)
                            .and_then(|(addr, key)| LanSession::join(addr, key, &nickname))
                    };
                    self.lan_attach(session);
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
                        .and_then(|track| match track.origin {
                            Origin::NetEase(id) => Some(id),
                            _ => None,
                        });
                    if let Some(id) = selected.or_else(|| self.lan_current_id()) {
                        self.lan_request(id);
                    } else {
                        self.lan.message = "请先在 Kumori 选中网易云歌曲，或填写歌曲 ID。".into();
                    }
                }
                Action::Decide {
                    request_id,
                    approve,
                } => {
                    self.lan_send(if approve {
                        LanAction::Approve { request_id }
                    } else {
                        LanAction::Reject { request_id }
                    });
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

    unsafe fn lan_attach(&mut self, session: Result<LanSession, String>) {
        match session {
            Ok(session) => {
                self.lan.message.clear();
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
        if self.lan_send(LanAction::Request { song_id: track_id }) {
            self.lan.message = "已提交点歌申请，等待房主审核。".into();
            self.set_status("已提交一起听点歌申请。");
        }
    }

    unsafe fn lan_cancel_audio(&mut self) {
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
                let tracks = incoming.tracks(
                    self.queue
                        .tracks
                        .iter()
                        .chain(&self.online)
                        .chain(&self.library.favorites),
                );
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
                    RoomRole::Host if before == Some(RoomRole::Guest) => {
                        self.lan_mirror_queue(&view);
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
        let list = RoomList::project(&self.queue.tracks, self.queue.index);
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
                })
                .is_ok()
            {
                self.lan.last_sent = Some((song_id, playing, Instant::now()));
                self.lan.discontinuity = false;
            }
        }
    }

    fn lan_existing_title(&self, id: u64) -> Option<&str> {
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
        self.lan_find(id).unwrap_or_else(|| placeholder(id))
    }

    fn lan_metadata(&self, id: u64) {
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
        let target = view.estimated_position_ms.unwrap_or(remote.position_ms);
        if self.lan.source != Some(id)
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
            self.lan.message = note.into();
        }
    }

    pub(super) fn lan_retry_after_login(&mut self) {
        if self.lan_guest() && self.lan.failed {
            self.lan.source = None;
            self.lan.last_source = None;
            self.lan.message.clear();
        }
    }

    unsafe fn lan_refresh(&self) {
        let mut model = lan_room::Model::default();
        model.status.clone_from(&self.lan.message);
        model.bind_hint.clone_from(&self.lan.bind_hint);
        model.router_ip = self.lan.router_ip;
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
            model.members = view.members.clone();
            model.self_id = view.self_id;
            model.messages = view.messages.clone();
            model.can_invite = view.connected && view.role == RoomRole::Host;
            model.is_creator = view.self_id == 1;
            model.queue = view
                .queue
                .iter()
                .map(|request| {
                    let title = self
                        .lan_existing_title(request.song_id)
                        .map_or_else(|| format!("网易云 {}", request.song_id), str::to_owned);
                    format!("{title} · {}", request.by)
                })
                .collect();
            model.requests = view
                .requests
                .iter()
                .map(|request| lan_room::Request {
                    id: request.id,
                    title: format!("{} · 网易云 {}", request.by, request.song_id),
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
                    let title = self.current().map_or("网易云", |track| track.name.as_str());
                    if p.playing {
                        format!("正在一起听：{title}")
                    } else {
                        format!("等待播放：{title}")
                    }
                } else if view.role == RoomRole::Host && self.current().is_some() {
                    "当前是本地歌曲，不在房间共享。请选择网易云歌曲。".into()
                } else {
                    "房间已就绪，正在等房主播放网易云歌曲。".into()
                };
            }
        }
        lan_room::update(self.ui.window, &model);
    }
}

#[cfg(test)]
mod tests {
    use super::{invitation, remote_invitation};

    #[test]
    fn invitations_allow_only_one_private_endpoint_and_one_code() {
        assert!(invitation("192.168.3.18:39397 ABCDEFG").is_ok());
        assert!(invitation("192.168.3.18:39397 wrong extra").is_err());
        assert!(invitation("192.168.3.18:0 code").is_err());
        assert!(invitation("https://example.org 123456").is_err());
        assert!(invitation("8.8.8.8:443 000000").is_err());
    }

    #[test]
    fn remote_invite_does_not_silently_join_through_lan() {
        let invite = "KUMORI-REMOTE/1 friend.example:21200 code";
        assert_eq!(
            remote_invitation(invite).unwrap(),
            ("friend.example:21200", "code")
        );
        assert!(invitation(invite).is_err());
        assert!(remote_invitation("192.168.0.10:48370 code").is_err());
        assert!(remote_invitation(&format!("{invite} padding")).is_err());
    }
}
