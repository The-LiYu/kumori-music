//! Native workflow for using a separately authorized recording in the signed-in library.
use super::*;
use crate::netease::linked_library::{self as linked, LinkStore, LinkTarget, UploadApproval};
use std::sync::atomic::Ordering;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Stamp {
    generation: u64,
    account_epoch: u64,
    account: u64,
    wire_id: u64,
}

struct Pending {
    stamp: Stamp,
    cancelled: Arc<AtomicBool>,
    favorite_id: Option<u64>,
}

#[derive(Default)]
pub(super) struct State {
    generation: u64,
    store: Option<LinkStore>,
    pending: Option<Pending>,
}

#[derive(Clone, Copy)]
enum Action {
    Favorite,
    Playlist(u64),
}

pub(super) struct Event {
    stamp: Stamp,
    stage: Stage,
}

enum Stage {
    Playlists(music::Result<Vec<(String, u64)>>),
    Resolved(Action, music::Result<Option<LinkTarget>>, bool),
    Changed(Action, music::Result<()>, Option<(u64, bool)>, bool),
}

fn active(stamp: Stamp, pending: Option<Stamp>, account_epoch: u64, account: Option<u64>) -> bool {
    pending == Some(stamp) && stamp.account_epoch == account_epoch && account == Some(stamp.account)
}

impl App {
    pub(super) fn load_links(&mut self) {
        self.clear_link_work();
        self.links.store = if self.session.is_some() && self.catalog.is_some() {
            LinkStore::read(&self.state_file).ok()
        } else {
            None
        };
    }

    pub(super) fn linked_id(&self, id: u64) -> Option<u64> {
        let recording = self.catalog.as_ref()?.get(id)?;
        let account = self.session.as_ref()?.id();
        self.links
            .store
            .as_ref()?
            .cached(account, recording)
            .map(|target| target.song_id())
    }

    pub(super) fn linked_hearts(&self, liked: &mut HashSet<Origin>) {
        let Some(ids) = &self.cloud_likes else { return };
        let Some(catalog) = &self.catalog else { return };
        let (Some(store), Some(session)) = (&self.links.store, &self.session) else {
            return;
        };
        for recording in catalog.entries() {
            if store
                .cached(session.id(), recording)
                .is_some_and(|target| ids.contains(&target.song_id()))
            {
                liked.insert(Origin::Authorized(recording.wire_id));
            }
        }
    }

    fn clear_link_work(&mut self) {
        if let Some(pending) = self.links.pending.take() {
            pending.cancelled.store(true, Ordering::Release);
            if let Some(id) = pending.favorite_id {
                self.likes_pending.remove(&id);
            }
        }
    }

    unsafe fn begin_link_work(&mut self, wire_id: u64) -> Option<(Stamp, Session)> {
        let Some(session) = self.session.clone() else {
            self.ui.toggle_lyrics_if_open();
            self.require_login();
            return None;
        };
        if !self
            .catalog
            .as_ref()
            .is_some_and(|catalog| catalog.get(wire_id).is_some())
        {
            self.set_status("未在本机授权目录中找到这首歌。");
            return None;
        }
        if self.links.pending.is_some() {
            self.set_status("正在处理另一项歌曲关联，请稍后。");
            return None;
        }
        self.links.generation = self.links.generation.wrapping_add(1);
        let stamp = Stamp {
            generation: self.links.generation,
            account_epoch: self.avatar_generation,
            account: session.id(),
            wire_id,
        };
        self.links.pending = Some(Pending {
            stamp,
            cancelled: Arc::new(AtomicBool::new(false)),
            favorite_id: None,
        });
        Some((stamp, session))
    }

    pub(super) unsafe fn link_favorite(&mut self, id: u64) {
        if self.session.is_some() && self.cloud_likes.is_none() {
            self.load_cloud_likes();
            self.set_status("正在读取网易云喜欢列表，请稍后再试。");
            return;
        }
        if let Some((stamp, session)) = self.begin_link_work(id) {
            self.resolve_link(stamp, session, Action::Favorite, None);
        }
    }

    pub(super) unsafe fn link_playlist(&mut self, id: u64) {
        let Some((stamp, session)) = self.begin_link_work(id) else {
            return;
        };
        self.set_status("正在读取你的歌单…");
        self.send_work(move |tx, hwnd| {
            let playlists = netease::own_playlists(&session);
            complete(
                tx,
                hwnd,
                Work::Link(Event {
                    stamp,
                    stage: Stage::Playlists(playlists),
                }),
            );
        });
    }

    fn is_link_current(&self, stamp: Stamp) -> bool {
        active(
            stamp,
            self.links.pending.as_ref().map(|pending| pending.stamp),
            self.avatar_generation,
            self.session.as_ref().map(Session::id),
        ) && self
            .catalog
            .as_ref()
            .is_some_and(|catalog| catalog.get(stamp.wire_id).is_some())
    }

    unsafe fn resolve_link(
        &mut self,
        stamp: Stamp,
        session: Session,
        action: Action,
        approval: Option<UploadApproval>,
    ) {
        if !self.is_link_current(stamp) {
            return;
        }
        let catalog = self
            .catalog
            .as_ref()
            .expect("current link has a catalog")
            .clone();
        let path = self.state_file.clone();
        let cancelled = self
            .links
            .pending
            .as_ref()
            .expect("current link has a pending operation")
            .cancelled
            .clone();
        let import = approval.is_some();
        self.set_status(if import {
            "正在上传已授权歌曲到你的网易云盘…"
        } else {
            "正在核对网易云目录中的录音…"
        });
        self.send_work(move |tx, hwnd| {
            if cancelled.load(Ordering::Acquire) {
                return;
            }
            let result = (|| {
                let recording = catalog.get(stamp.wire_id).ok_or("授权目录已改变。")?;
                let mut store = LinkStore::read(&path)?;
                if let Some(approval) = approval {
                    store
                        .import_guarded(&session, &catalog, recording, approval, || {
                            !cancelled.load(Ordering::Acquire)
                        })
                        .map(Some)
                } else {
                    store.resolve(&session, recording)
                }
            })();
            complete(
                tx,
                hwnd,
                Work::Link(Event {
                    stamp,
                    stage: Stage::Resolved(action, result, import),
                }),
            );
        });
    }

    unsafe fn apply_link(
        &mut self,
        stamp: Stamp,
        session: Session,
        target: LinkTarget,
        action: Action,
    ) {
        if !self.is_link_current(stamp) {
            return;
        }
        let favorite = if let Action::Favorite = action {
            let id = target.song_id();
            let Some(likes) = &self.cloud_likes else {
                self.clear_link_work();
                self.load_cloud_likes();
                self.set_status("已关联歌曲。正在读取网易云喜欢列表，请稍后再试。");
                return;
            };
            if !self.likes_pending.insert(id) {
                self.clear_link_work();
                self.set_status("这首歌的喜欢状态正在更新，请稍后再试。");
                return;
            }
            self.links
                .pending
                .as_mut()
                .expect("current link has a pending operation")
                .favorite_id = Some(id);
            Some((id, !likes.contains(&id)))
        } else {
            None
        };
        let cancelled = self
            .links
            .pending
            .as_ref()
            .expect("current link has a pending operation")
            .cancelled
            .clone();
        let is_cloud = target.is_cloud();
        self.set_status("正在同步到网易云…");
        self.send_work(move |tx, hwnd| {
            if cancelled.load(Ordering::Acquire) {
                return;
            }
            let result = match (action, favorite) {
                (Action::Favorite, Some((_, enable))) => linked::like(&session, &target, enable),
                (Action::Playlist(playlist), _) => {
                    linked::add_to_playlist(&session, &target, playlist)
                }
                _ => Err("未获得当前网易云喜欢状态。".into()),
            };
            complete(
                tx,
                hwnd,
                Work::Link(Event {
                    stamp,
                    stage: Stage::Changed(action, result, favorite, is_cloud),
                }),
            );
        });
    }

    unsafe fn refresh_link_appearance(&mut self) {
        self.refresh_detail_likes();
        self.render_search();
        self.refresh_commands();
        self.refresh_player();
    }

    pub(super) unsafe fn on_link(&mut self, ev: Event) {
        let stamp = ev.stamp;
        if !self.is_link_current(stamp) {
            if self
                .links
                .pending
                .as_ref()
                .is_some_and(|pending| pending.stamp == stamp)
            {
                self.clear_link_work();
            }
            return;
        }
        let session = self.session.clone().expect("current link has an account");
        match ev.stage {
            Stage::Playlists(Ok(playlists)) if !playlists.is_empty() => {
                let picked = self.ui.pick_playlist(&playlists);
                if !self.is_link_current(stamp) {
                    return;
                }
                if let Some(playlist) = picked {
                    self.resolve_link(stamp, session, Action::Playlist(playlist), None);
                } else {
                    self.clear_link_work();
                    self.set_status("");
                }
            }
            Stage::Playlists(Ok(_)) => {
                self.clear_link_work();
                self.set_status("暂无可编辑的自建歌单。");
            }
            Stage::Playlists(Err(error)) | Stage::Resolved(_, Err(error), _) => {
                self.clear_link_work();
                self.set_status(error);
            }
            Stage::Resolved(action, Ok(None), _) => {
                let account_name = &session.nickname;
                let Some(recording) = self
                    .catalog
                    .as_ref()
                    .and_then(|catalog| catalog.get(stamp.wire_id))
                else {
                    self.clear_link_work();
                    return;
                };
                if !recording.allow_cloud_upload {
                    self.clear_link_work();
                    self.set_status("未找到完全匹配的网易云歌曲，且此来源未授权上传云盘。");
                    return;
                }
                let question = format!(
                    "网易云目录未找到完全匹配的录音。\n\n是否将授权音频「{}」上传到「{}」的网易云盘，再继续{}？\n即使后续操作失败，音频也可能保留在云盘。此确认仅限本次。",
                    recording.key.title,
                    account_name,
                    match action {
                        Action::Favorite => "添加到喜欢",
                        Action::Playlist(_) => "添加到所选歌单",
                    },
                );
                let allowed = self.ui.confirm(&question);
                if !self.is_link_current(stamp) {
                    return;
                }
                if allowed {
                    self.resolve_link(
                        stamp,
                        session,
                        action,
                        Some(UploadApproval::explicit(stamp.account, stamp.wire_id)),
                    );
                } else {
                    self.clear_link_work();
                    self.set_status("未上传音频。");
                }
            }
            Stage::Resolved(action, Ok(Some(target)), may_have_uploaded) => {
                self.links.store = LinkStore::read(&self.state_file).ok();
                self.refresh_link_appearance();
                if may_have_uploaded
                    && self.screen == View::Online
                    && self.feed == Some(Feed::Cloud)
                {
                    self.online_command(OnlineCommand::Feed(Feed::Cloud));
                }
                self.apply_link(stamp, session, target, action);
            }
            Stage::Changed(action, result, favorite, is_cloud) => {
                self.clear_link_work();
                match result {
                    Ok(()) => {
                        if let Some((id, enable)) = favorite {
                            if let Some(ids) = &mut self.cloud_likes {
                                if enable {
                                    ids.insert(id);
                                } else {
                                    ids.remove(&id);
                                }
                            }
                            self.load_cloud_likes();
                        }
                        if let Action::Playlist(playlist) = action {
                            self.my_playlists = None;
                            self.library_generation = self.library_generation.wrapping_add(1);
                            self.library_loading = false;
                            if self.screen == View::Library {
                                self.open_library();
                            } else if self.screen == View::Online && self.playlist == Some(playlist)
                            {
                                self.open_collection(Origin::Playlist(playlist), "歌单".into());
                            }
                        }
                        self.refresh_link_appearance();
                        self.set_status(match (action, favorite) {
                            (Action::Favorite, Some((_, true))) => "已添加到网易云喜欢。",
                            (Action::Favorite, _) => "已从网易云喜欢移除。",
                            (Action::Playlist(_), _) => "已添加到所选网易云歌单。",
                        });
                    }
                    Err(error) if is_cloud => self.set_status(format!(
                        "歌曲已在你的云盘，但没有完成{}。{error}",
                        match action {
                            Action::Favorite => "喜欢操作",
                            Action::Playlist(_) => "歌单操作",
                        },
                    )),
                    Err(error) => self.set_status(error),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_login_catalog_and_older_workers_cannot_update_current_link_ui() {
        let request = Stamp {
            generation: 10,
            account_epoch: 4,
            account: 19,
            wire_id: 27,
        };
        assert!(active(request, Some(request), 4, Some(19)));
        assert!(!active(request, Some(request), 5, Some(19)));
        assert!(!active(request, Some(request), 4, Some(20)));
        assert!(!active(request, None, 4, Some(19)));
        assert!(!active(
            request,
            Some(Stamp {
                generation: 11,
                ..request
            }),
            4,
            Some(19)
        ));
        assert!(!active(
            request,
            Some(Stamp {
                wire_id: 28,
                ..request
            }),
            4,
            Some(19)
        ));
    }
}
