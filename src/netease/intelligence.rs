//! YesPlayMusic's 心动模式 uses a song from the account's Likes playlist as
//! a seed for NetEase's intelligence endpoint, not a shuffle of the Likes.
use super::{
    PLAYLIST_BATCH, Session, body, client, collection_tracks, execute, id_query, tracks_by_id,
};
use crate::music::{self, Result, Track};
use ncm_api_rs::Query;
use rand::Rng;
use serde_json::Value;
use std::collections::HashSet;

pub struct IntelligenceList {
    pub playlist_id: u64,
    pub tracks: Vec<Track>,
}

fn positive_id(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| value.as_str()?.parse::<u64>().ok())
        .filter(|&id| id != 0)
}

fn liked_playlist_id(payload: &Value, user_id: u64) -> Result<u64> {
    let playlists = payload["playlist"]
        .as_array()
        .ok_or_else(|| "网易云没有返回账号歌单，无法开始心动模式。".to_owned())?;
    playlists
        .iter()
        .find_map(|playlist| {
            // specialType 5 marks the system Likes playlist. Avoid using an
            // ordinary user playlist just because it is listed first.
            let creator = positive_id(&playlist["userId"])
                .or_else(|| positive_id(&playlist["creator"]["userId"]));
            (creator == Some(user_id) && positive_id(&playlist["specialType"]) == Some(5))
                .then(|| positive_id(&playlist["id"]))
                .flatten()
        })
        .ok_or_else(|| "没有找到账号的「我喜欢的音乐」歌单。".to_owned())
}

fn seed_ids(payload: &Value) -> Result<Vec<u64>> {
    let playlist = &payload["playlist"];
    let items = playlist["trackIds"]
        .as_array()
        .or_else(|| playlist["tracks"].as_array())
        .ok_or_else(|| "网易云没有返回喜欢歌单的曲目。".to_owned())?;
    let mut seen = HashSet::new();
    let ids: Vec<_> = items
        .iter()
        .filter_map(|item| positive_id(&item["id"]).or_else(|| positive_id(item)))
        .filter(|id| seen.insert(*id))
        .collect();
    if ids.is_empty() {
        return Err("「我喜欢的音乐」还是空的，先在网易云喜欢一首歌再试。".into());
    }
    Ok(ids)
}

fn recommendation_ids(items: &[Value], seed: u64) -> Result<Vec<u64>> {
    let mut seen = HashSet::new();
    let ids: Vec<_> = items
        .iter()
        .filter_map(|item| {
            positive_id(&item["id"]).or_else(|| positive_id(&item["songInfo"]["id"]))
        })
        .filter(|id| seen.insert(*id))
        .collect();
    if !ids.iter().any(|&id| id != seed) {
        return Err("网易云暂时没有返回心动推荐，可稍后再试。".into());
    }
    Ok(ids)
}

pub fn recommendations(session: &Session) -> Result<IntelligenceList> {
    let net = client(Some(session));
    let playlists = body(execute(
        net.user_playlist(
            &Query::new()
                .param("uid", &session.id().to_string())
                .param("limit", "100"),
        ),
    )?)?;
    let playlist_id = liked_playlist_id(&playlists, session.id())?;
    let playlist = body(execute(
        net.playlist_detail(&id_query(playlist_id).param("s", "0")),
    )?)?;
    let seeds = seed_ids(&playlist)?;
    let seed = seeds[rand::rng().random_range(0..seeds.len())];

    let response = body(execute(net.playmode_intelligence_list(
        &id_query(seed).param("pid", &playlist_id.to_string()),
    ))?)?;
    let data = response["data"]
        .as_array()
        .ok_or_else(|| "网易云返回的心动模式数据不完整。".to_owned())?;
    let ids = recommendation_ids(data, seed)?;

    // A response may contain embedded metadata as well as entry IDs.
    // Fetch metadata only for missing songs and maintain the server order.
    let songs = data
        .iter()
        .filter_map(|item| {
            let song = if item["songInfo"].is_object() {
                &item["songInfo"]
            } else {
                item
            };
            (positive_id(&song["id"]).is_some() && song["name"].is_string()).then(|| song.clone())
        })
        .collect();
    let mut by_id = tracks_by_id(music::track_list(&Value::Array(songs)));
    let missing: Vec<_> = ids
        .iter()
        .copied()
        .filter(|id| !by_id.contains_key(id))
        .collect();
    for group in missing.chunks(PLAYLIST_BATCH) {
        let details = collection_tracks(group, Some(session))?;
        by_id.extend(tracks_by_id(details));
    }
    let tracks: Vec<_> = ids.iter().filter_map(|id| by_id.remove(id)).collect();
    if !tracks
        .iter()
        .any(|track| track.origin != music::Origin::NetEase(seed))
    {
        return Err("没有取得心动推荐的歌曲信息，已保留原播放队列。".into());
    }
    Ok(IntelligenceList {
        playlist_id,
        tracks,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn finds_only_this_accounts_built_in_likes_playlist() {
        let payload = json!({"playlist": [
            {"id": 90, "userId": 42, "specialType": 0},
            {"id": 91, "userId": 8, "specialType": 5},
            {"id": "92", "creator": {"userId": 42}, "specialType": 5}
        ]});
        assert_eq!(liked_playlist_id(&payload, 42).unwrap(), 92);
        assert!(liked_playlist_id(&payload, 100).is_err());
        assert!(liked_playlist_id(&json!({"playlist": []}), 42).is_err());
    }

    #[test]
    fn skips_unusable_seeds_and_does_not_select_from_an_empty_list() {
        let payload =
            json!({"playlist": {"trackIds": [{"id": 7}, {"id":"9"}, {"id":7}, {"id":0}, {}]}});
        assert_eq!(seed_ids(&payload).unwrap(), vec![7, 9]);
        assert!(seed_ids(&json!({"playlist":{"trackIds":[]}})).is_err());
    }

    #[test]
    fn preserves_recommendation_order_without_disguising_the_seed_as_a_recommendation() {
        let payload =
            json!([{"id": 18}, {"id": "7"}, {"songInfo":{"id": 12}}, {"id":18}, {"id":0}]);
        assert_eq!(
            recommendation_ids(payload.as_array().unwrap(), 7).unwrap(),
            vec![18, 7, 12]
        );
        assert!(recommendation_ids(&[json!({"id": 7})], 7).is_err());
        assert!(recommendation_ids(&[], 7).is_err());
    }
}
