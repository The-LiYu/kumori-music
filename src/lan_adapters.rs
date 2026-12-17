//! Deliberately narrow boundary: no path, account secrets, authenticated API
//! parameters, listening history or media URL can be represented by RoomList.
use crate::music::{Origin, Track};
use std::collections::HashMap;

pub const PAGE: usize = 2000;
#[derive(Debug, Clone, Default, Eq, PartialEq)]
pub struct RoomList {
    pub ids: Vec<u64>,
    pub selected: Option<usize>,
}

fn song(track: &Track) -> Option<u64> {
    if let Origin::NetEase(id @ 1..=4_503_599_627_370_495) = track.origin {
        Some(id)
    } else {
        None
    }
}

impl RoomList {
    pub fn project(tracks: &[Track], index: Option<usize>) -> Self {
        Self::project_by(tracks, index, song)
    }
    pub fn project_by(
        tracks: &[Track],
        index: Option<usize>,
        to_id: impl Fn(&Track) -> Option<u64>,
    ) -> Self {
        let mut projected = Self::default();
        for (i, track) in tracks.iter().enumerate() {
            if let Some(id) = to_id(track) {
                if Some(i) == index {
                    projected.selected = Some(projected.ids.len());
                }
                projected.ids.push(id);
            }
        }
        if projected.ids.len() > PAGE {
            // For very large lists, keep a stable window that includes now playing.
            let start = projected
                .selected
                .unwrap_or_default()
                .saturating_sub(PAGE / 2)
                .min(projected.ids.len() - PAGE);
            projected.ids = projected.ids[start..start + PAGE].to_vec();
            projected.selected = projected.selected.map(|i| i - start);
        }
        projected
    }

    pub fn reconcile(ids: &[u64], selected: Option<usize>, playing: Option<u64>) -> Self {
        let mut ids = ids.to_vec();
        let mut selected = selected.filter(|i| *i < ids.len());
        // A queue update can be received one heartbeat before the matching
        // playback snapshot. Never label a still-playing song with a different ID.
        if let Some(current) = playing {
            if selected.and_then(|i| ids.get(i)).copied() != Some(current) {
                selected = ids.iter().position(|v| *v == current);
                if selected.is_none() {
                    if ids.len() == PAGE {
                        ids.pop();
                    }
                    selected = Some(ids.len());
                    ids.push(current);
                }
            }
        } else {
            selected = None;
        }
        Self { ids, selected }
    }

    pub fn tracks<'a>(&self, cached: impl Iterator<Item = &'a Track>) -> Vec<Track> {
        let known: HashMap<_, _> = cached
            .filter(|t| t.milliseconds > 0 && !t.name.is_empty())
            .filter_map(|t| song(t).map(|id| (id, t)))
            .collect();
        self.ids
            .iter()
            .copied()
            .map(|id| {
                known
                    .get(&id)
                    .map(|t| (*t).clone())
                    .unwrap_or_else(|| placeholder(id))
            })
            .collect()
    }
}

pub fn placeholder(id: u64) -> Track {
    Track {
        origin: Origin::NetEase(id),
        name: format!("网易云歌曲 {id}"),
        artist: String::new(),
        album: String::new(),
        milliseconds: 0,
        art: None,
        artists: Vec::new(),
        album_id: None,
    }
}

/// Only keep the NetEase image origin and path; no secrets in the URL,
/// no userinfo, fragments, tracking or signed query parameters.
pub fn public_avatar(raw: &str) -> Option<String> {
    let mut u = url::Url::parse(raw).ok()?;
    let prefix = u
        .host_str()?
        .strip_suffix(".music.126.net")?
        .strip_prefix('p')?;
    let digits = prefix.trim_end_matches(['a', 'b']);
    if !matches!(u.scheme(), "http" | "https")
        || u.port().is_some()
        || !u.username().is_empty()
        || u.password().is_some()
        || digits.is_empty()
        || !digits.bytes().all(|b| b.is_ascii_digit())
        || digits.len() > 4
        || prefix.len() > digits.len() + 1
        || u.path().len() < 2
        || raw.len() > 512
    {
        return None;
    }
    u.set_scheme("https").ok()?;
    u.set_query(None);
    u.set_fragment(None);
    (u.as_str().len() <= 384).then(|| u.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn projected_ids_exclude_all_local_paths_and_keep_duplicate_positions() {
        let mut local = placeholder(888);
        local.origin = Origin::Local("confidential.wav".into());
        let list = vec![
            local,
            placeholder(2),
            placeholder(3),
            placeholder(2),
            placeholder(0),
        ];
        let exported = RoomList::project(&list, Some(3));
        assert_eq!(exported.ids, [2, 3, 2]);
        assert_eq!(exported.selected, Some(2));
        assert_eq!(RoomList::project(&list, Some(0)).selected, None);
        assert_eq!(
            RoomList::reconcile(&exported.ids, exported.selected, Some(2)),
            exported
        );
    }
    #[test]
    fn handoff_and_out_of_order_updates_never_relabel_audio() {
        let old = RoomList::reconcile(&[3, 5], Some(1), Some(77));
        assert_eq!(old.ids[old.selected.unwrap()], 77);
        let synced = RoomList::reconcile(&[3, 5], Some(1), Some(5));
        assert_eq!(synced.selected, Some(1));
        assert_eq!(synced.ids, [3, 5]);
        assert_eq!(RoomList::reconcile(&[3, 5], None, None).selected, None);
    }
    #[test]
    fn large_lists_keep_current_track_visible_and_preserve_order() {
        let songs: Vec<_> = (1..=4096).map(placeholder).collect();
        for index in [0, 100, 2000, 3027, 4095] {
            let list = RoomList::project(&songs, Some(index));
            assert_eq!(list.ids.len(), PAGE);
            assert_eq!(list.ids[list.selected.unwrap()], index as u64 + 1);
            assert!(list.ids.windows(2).all(|w| w[0] + 1 == w[1]));
        }
    }
    #[test]
    fn metadata_resolves_locally_without_reordering() {
        let mut sample = placeholder(43);
        sample.milliseconds = 1000;
        sample.name = "曲名".into();
        let out =
            RoomList::reconcile(&[42, 43, 42, 43], Some(3), Some(43)).tracks([&sample].into_iter());
        assert_eq!(out[1].name, "曲名");
        assert_eq!(out[3].name, "曲名");
        assert_eq!(out[0].milliseconds, 0);
    }
    #[test]
    fn avatar_disallows_other_origins_and_strips_query() {
        assert_eq!(
            public_avatar("http://p1.music.126.net/s/1.jpg?private=1#x").as_deref(),
            Some("https://p1.music.126.net/s/1.jpg")
        );
        for bad in [
            "file:///x.jpg",
            "http://127.0.0.1/x",
            "https://p2.music.126.net.evil.net/x",
            "https://me@p1.music.126.net/c.jpg",
            "https://p3.music.126.net:8080/x",
            "https://abc.music.126.net/a",
        ] {
            assert_eq!(public_avatar(bad), None);
        }
    }

    // A real TCP round-trip, without an API token, a device or any audio.
    #[test]
    fn encrypted_projected_queue_tracks_duplicates_seeks_and_handovers() {
        use crate::lan_room::{LanAction, LanSession, RoomRole};
        use crate::lan_sync::{Alignment, alignment};
        use std::{
            net::Ipv4Addr,
            thread,
            time::{Duration, Instant},
        };
        fn until(mut f: impl FnMut() -> bool) {
            let deadline = Instant::now() + Duration::from_secs(6);
            while !f() {
                assert!(Instant::now() < deadline, "LAN event timeout");
                thread::sleep(Duration::from_millis(8));
            }
        }
        let a = LanSession::host(Ipv4Addr::LOCALHOST, 0, "A").unwrap();
        let (addr, invite) = a.invite().unwrap();
        let b = LanSession::join(addr, &invite, "B").unwrap();
        let c = LanSession::join(addr, &invite, "C").unwrap();
        until(|| {
            [a.view(), b.view(), c.view()]
                .iter()
                .all(|s| s.members.len() == 3)
        });
        let mut local = placeholder(2);
        local.origin = Origin::Local("private.flac".into());
        let tracks = [placeholder(88), local, placeholder(101), placeholder(88)];
        let room = RoomList::project(&tracks, Some(3));
        a.send(LanAction::Playlist {
            song_ids: room.ids.clone(),
            index: room.selected,
        })
        .unwrap();
        a.send(LanAction::Publish {
            song_id: Some(88),
            position_ms: 31_000,
            playing: false,
            discontinuity: true,
            audio: None,
        })
        .unwrap();
        until(|| {
            [b.view(), c.view()]
                .iter()
                .all(|s| s.playlist_index == Some(2) && s.estimated_position_ms == Some(31_000))
        });
        let view = b.view();
        let list = RoomList::reconcile(
            &view.playlist,
            view.playlist_index,
            view.playback.as_ref().unwrap().song_id,
        );
        assert_eq!(list, room);
        assert_eq!(list.ids, [88, 101, 88]);
        let at = view.estimated_position_ms.unwrap();
        assert_eq!(
            alignment(
                at,
                0,
                60_000,
                false,
                false,
                false,
                false,
                true,
                view.uncertainty_ms
            ),
            Alignment::Park(31_000)
        );
        a.send(LanAction::Transfer {
            member_id: view.self_id,
        })
        .unwrap();
        until(|| b.view().role == RoomRole::Host && a.view().role == RoomRole::Guest);
        assert!(
            a.send(LanAction::Playlist {
                song_ids: vec![],
                index: None
            })
            .is_err()
        );
        assert_eq!(b.view().playlist, room.ids);
        let remote = list.tracks(tracks.iter());
        let next = RoomList::project(&remote, Some(1));
        b.send(LanAction::Playlist {
            song_ids: next.ids.clone(),
            index: next.selected,
        })
        .unwrap();
        b.send(LanAction::Publish {
            song_id: Some(101),
            position_ms: 1_200,
            playing: true,
            discontinuity: true,
            audio: None,
        })
        .unwrap();
        until(|| {
            [a.view(), c.view()].iter().all(|s| {
                s.playlist_index == Some(1)
                    && s.playback.as_ref().and_then(|p| p.song_id) == Some(101)
            })
        });
        for state in [a.view(), c.view()] {
            let snapshot = state.playback.unwrap();
            let projected =
                RoomList::reconcile(&state.playlist, state.playlist_index, snapshot.song_id);
            assert_eq!(projected, next);
            let t = state.estimated_position_ms.unwrap();
            assert!(t >= 1200);
            assert_eq!(
                alignment(
                    t,
                    0,
                    60_000,
                    true,
                    false,
                    false,
                    false,
                    true,
                    state.uncertainty_ms
                ),
                Alignment::Resume(t)
            );
        }
    }
}
