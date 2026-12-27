//! Read-only SoundCloud catalog, library, search, waveform, stream resolution, and URL resolution.

use crate::models::{
    ArtistPage, FeedItem, HomeShelf, Paged, Playlist, ResolvedEntity, SearchResults,
    SocialOverview, Track, TrackComment, UserProfile, is_ad_or_promoted, resample_waveform,
};
use crate::sc_api::SoundCloudApi;
use crate::sc_api::transport::{build_api_url, with_client_meta};
use crate::storage::SocialKind;
use anyhow::{Context, Result, anyhow};
use bytes::Bytes;
use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashSet;
use url::{Url, form_urlencoded};

impl SoundCloudApi {
    pub async fn get_home_shelves(&self) -> Result<Vec<HomeShelf>> {
        let mut shelves = Vec::new();

        if let Ok(val) = self
            .get_api_value("/mixed-selections?variant_ids=&limit=12")
            .await
            && let Some(collection) = val.get("collection").and_then(|c| c.as_array())
        {
            for shelf_val in collection {
                if is_ad_or_promoted(shelf_val) {
                    continue;
                }
                let title = shelf_val
                    .get("title")
                    .and_then(|t| t.as_str())
                    .unwrap_or("Подборка")
                    .to_string();
                let subtitle = shelf_val
                    .get("description")
                    .and_then(|d| d.as_str())
                    .map(|s| s.to_string());
                let mut playlists = Vec::new();
                let mut tracks = Vec::new();
                if let Some(items) = shelf_val
                    .get("items")
                    .and_then(|i| i.get("collection"))
                    .and_then(|c| c.as_array())
                {
                    for item in items {
                        if is_ad_or_promoted(item) {
                            continue;
                        }
                        let kind = item.get("kind").and_then(|k| k.as_str()).unwrap_or("");
                        if kind == "playlist" || kind == "system-playlist" {
                            let mut item_val = item.clone();
                            if item_val.get("urn").is_none()
                                && let Some(raw_id) = item_val
                                    .get("id")
                                    .and_then(|v| v.as_str())
                                    .map(str::to_owned)
                                && let Some(obj) = item_val.as_object_mut()
                            {
                                obj.insert("urn".to_string(), Value::String(raw_id));
                            }
                            if let Ok(mut pl) = serde_json::from_value::<Playlist>(item_val)
                                && !pl.title.is_empty()
                            {
                                if pl.kind.is_none() {
                                    pl.kind = Some(kind.to_string());
                                }
                                playlists.push(pl);
                            }
                        } else if kind == "track"
                            && let Ok(tr) = serde_json::from_value::<Track>(item.clone())
                            && tr.id != 0
                            && !tr.title.is_empty()
                        {
                            tracks.push(tr);
                        }
                    }
                }
                if !playlists.is_empty() || !tracks.is_empty() {
                    shelves.push(HomeShelf {
                        title,
                        subtitle,
                        playlists,
                        tracks,
                    });
                }
            }
        }

        if let Ok(charts) = self
            .get_public_api_value(
                "/charts?kind=trending&genre=soundcloud%3Agenres%3Aall-music&limit=25",
            )
            .await
        {
            let mut chart_tracks = Vec::new();
            if let Some(coll) = charts.get("collection").and_then(|c| c.as_array()) {
                for entry in coll {
                    if is_ad_or_promoted(entry) {
                        continue;
                    }
                    let tr_val = entry.get("track").unwrap_or(entry);
                    if !is_ad_or_promoted(tr_val)
                        && let Ok(t) = serde_json::from_value::<Track>(tr_val.clone())
                        && t.id != 0
                        && !t.title.is_empty()
                    {
                        chart_tracks.push(t);
                    }
                }
            }
            if !chart_tracks.is_empty() {
                shelves.insert(
                    0,
                    HomeShelf {
                        title: "Тренды SoundCloud".to_string(),
                        subtitle: Some("Актуальные хиты без рекламы".to_string()),
                        playlists: Vec::new(),
                        tracks: chart_tracks,
                    },
                );
            }
        }

        let mut seed_ids: Vec<(u64, String)> = Vec::new();
        let history_rows = self.storage.list_play_history();
        let mut seen_seed = HashSet::new();
        for row in history_rows.iter().take(25) {
            if row.track_id != 0
                && (row.track_id & 0x8000_0000_0000_0000) == 0
                && seen_seed.insert(row.track_id)
            {
                seed_ids.push((row.track_id, format!("{} — {}", row.artist, row.title)));
                if seed_ids.len() >= 3 {
                    break;
                }
            }
        }
        if seed_ids.is_empty() {
            for id in self
                .account_social_ids(SocialKind::Like)
                .into_iter()
                .take(3)
            {
                if id != 0 && (id & 0x8000_0000_0000_0000) == 0 && seen_seed.insert(id) {
                    seed_ids.push((id, String::new()));
                }
            }
        }

        if !seed_ids.is_empty() {
            let mut taste_mix = Vec::new();
            let mut taste_seen = HashSet::new();
            for (idx, (sid, label)) in seed_ids.iter().enumerate() {
                if let Ok(rel) = self.get_related_tracks(*sid, 14).await {
                    if idx == 0 && !rel.is_empty() && !label.is_empty() {
                        shelves.insert(
                            0,
                            HomeShelf {
                                title: format!(
                                    "Похоже на {}",
                                    label.chars().take(34).collect::<String>()
                                ),
                                subtitle: Some("Персональный подбор по твоему вкусу".to_string()),
                                playlists: Vec::new(),
                                tracks: rel.iter().take(12).cloned().collect(),
                            },
                        );
                    }
                    for t in rel {
                        if taste_seen.insert(t.id) {
                            taste_mix.push(t);
                        }
                    }
                }
            }
            if !taste_mix.is_empty() {
                shelves.insert(
                    0,
                    HomeShelf {
                        title: "Для тебя · В твоём стиле".to_string(),
                        subtitle: Some(
                            "Собрано на основе твоих лайков и прослушиваний".to_string(),
                        ),
                        playlists: Vec::new(),
                        tracks: taste_mix.into_iter().take(18).collect(),
                    },
                );
            }
        }

        Ok(shelves)
    }

    pub async fn personal_reposts(&self, user: u64) -> Result<(Vec<Track>, Vec<Playlist>)> {
        self.require_account(user)?;
        let mut next = Some(format!(
            "/stream/users/{user}/reposts?limit=100&linked_partitioning=1"
        ));
        let mut seen = HashSet::new();
        let mut ids = HashSet::new();
        let mut tracks = Vec::new();
        let mut playlists = Vec::new();
        let mut sets = HashSet::new();
        while let Some(url) = next {
            self.require_account(user)?;
            anyhow::ensure!(seen.insert(url.clone()), "Повтор страницы репостов");
            let page = self.get_api_value(&url).await?;
            let rows = page["collection"]
                .as_array()
                .context("Нет списка репостов")?;
            for row in rows {
                if let Some(value) = row.get("playlist")
                    && let Ok(pl) = serde_json::from_value::<Playlist>(value.clone())
                    && pl.id != 0
                    && sets.insert(pl.id)
                {
                    playlists.push(pl);
                }
                if let Some(value) = row.get("track")
                    && let Ok(track) = serde_json::from_value::<Track>(value.clone())
                    && track.id != 0
                    && ids.insert(track.id)
                {
                    tracks.push(track);
                }
            }
            next = page["next_href"]
                .as_str()
                .filter(|v| !v.is_empty())
                .map(str::to_owned);
        }
        Ok((tracks, playlists))
    }

    pub async fn get_stream_feed_page(
        &self,
        limit: usize,
        next_href: Option<&str>,
    ) -> Result<Paged<FeedItem>> {
        let ep = match next_href {
            Some(u) if !u.trim().is_empty() => u.to_string(),
            _ => format!("/stream?limit={limit}&linked_partitioning=1"),
        };
        let val = self.get_api_value(&ep).await?;
        let next = val
            .get("next_href")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string());
        let mut items = Vec::new();
        if let Some(coll) = val.get("collection").and_then(|c| c.as_array()) {
            for entry in coll {
                if is_ad_or_promoted(entry) {
                    continue;
                }
                let ty = entry.get("type").and_then(|v| v.as_str()).unwrap_or("");
                let is_repost = ty.contains("repost");
                let created_at = entry
                    .get("created_at")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let actor_name = entry
                    .get("user")
                    .and_then(|u| u.get("username"))
                    .and_then(|s| s.as_str())
                    .unwrap_or("")
                    .to_string();

                if let Some(track_val) = entry.get("track") {
                    if is_ad_or_promoted(track_val) {
                        continue;
                    }
                    if let Ok(track) = serde_json::from_value::<Track>(track_val.clone())
                        && track.id != 0
                        && !track.title.is_empty()
                    {
                        let actor = if actor_name.is_empty() {
                            track.user.display_name().to_string()
                        } else {
                            actor_name
                        };
                        items.push(FeedItem {
                            track,
                            is_repost,
                            actor_name: actor,
                            created_at,
                        });
                    }
                }
            }
        }
        Ok(Paged {
            items,
            next_href: next,
        })
    }

    pub async fn get_stream_feed(&self, limit: usize) -> Result<Vec<FeedItem>> {
        Ok(self.get_stream_feed_page(limit, None).await?.items)
    }

    pub async fn get_user_likes_page(
        &self,
        user_id: u64,
        limit: usize,
        next_href: Option<&str>,
    ) -> Result<Paged<Track>> {
        let ep = match next_href {
            Some(u) if !u.trim().is_empty() => u.to_string(),
            _ => format!("/users/{user_id}/track_likes?limit={limit}&linked_partitioning=1"),
        };
        let val = self.get_api_value(&ep).await?;
        let next = val
            .get("next_href")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string());
        let mut tracks = Vec::new();
        let collection = val.get("collection").unwrap_or(&val).as_array()
            .context("SoundCloud не вернул список лайков")?;
        for entry in collection {
            if is_ad_or_promoted(entry) {
                continue;
            }
            let tr_val = entry.get("track").unwrap_or(entry);
            if let Ok(t) = serde_json::from_value::<Track>(tr_val.clone())
                && t.id != 0
                && !t.title.is_empty()
            {
                tracks.push(t);
            }
        }
        let ids: Vec<u64> = tracks.iter().map(|t| t.id).collect();
        if self.require_account(user_id).is_ok() {
            let _ = self
                .storage
                .merge_social_ids(user_id, SocialKind::Like, &ids);
        }
        Ok(Paged {
            items: tracks,
            next_href: next,
        })
    }

    pub async fn get_user_likes(&self, user_id: u64, limit: usize) -> Result<Vec<Track>> {
        Ok(self.get_user_likes_page(user_id, limit, None).await?.items)
    }

    pub async fn get_play_history(&self, limit: usize) -> Result<Vec<Track>> {
        let val = self
            .get_api_value(&format!("/me/play-history/tracks?limit={limit}"))
            .await?;
        let mut tracks = Vec::new();
        let mut seen = HashSet::new();
        if let Some(coll) = val.get("collection").and_then(|c| c.as_array()) {
            for entry in coll {
                let tr_val = entry.get("track").unwrap_or(entry);
                if let Ok(t) = serde_json::from_value::<Track>(tr_val.clone())
                    && t.id != 0
                    && !t.title.is_empty()
                    && seen.insert(t.id)
                {
                    tracks.push(t);
                }
            }
        }
        Ok(tracks)
    }

    pub async fn get_my_playlists(&self, limit: usize) -> Result<Vec<Playlist>> {
        let cap = limit.clamp(100, 500);
        let mut playlists = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut lib_err: Option<anyhow::Error> = None;

        // 1. Paginate `/me/library/all` so saved/liked playlists past the first 30 items load reliably.
        let mut next_ep = Some("/me/library/all?limit=100&linked_partitioning=1".to_string());
        for _ in 0..10 {
            let Some(ep) = next_ep.take() else { break };
            match self.get_api_value(&ep).await {
                Ok(val) => {
                    if let Some(coll) = val.get("collection").and_then(|c| c.as_array()) {
                        for entry in coll {
                            if is_ad_or_promoted(entry) {
                                continue;
                            }
                            if let Some(pl_val) = entry.get("playlist")
                                && let Ok(pl) = serde_json::from_value::<Playlist>(pl_val.clone())
                                && pl.id != 0
                                && !pl.title.is_empty()
                                && seen.insert(pl.id)
                            {
                                playlists.push(pl);
                                if playlists.len() >= cap {
                                    return Ok(playlists);
                                }
                            }
                        }
                    }
                    next_ep = val
                        .get("next_href")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty() && s.starts_with("https://api-v2.soundcloud.com/"))
                        .map(str::to_owned);
                }
                Err(err) => {
                    lib_err = Some(err);
                    break;
                }
            }
        }

        // 2. Merge `/me/playlists` as fallback/supplement (some accounts miss owned playlists in `/me/library/all`).
        let mut own_err: Option<anyhow::Error> = None;
        let mut next_own = Some("/me/playlists?limit=100&linked_partitioning=1".to_string());
        for _ in 0..5 {
            let Some(ep) = next_own.take() else { break };
            match self.get_api_value(&ep).await {
                Ok(val) => {
                    let coll = val
                        .get("collection")
                        .and_then(|c| c.as_array())
                        .or_else(|| val.as_array());
                    if let Some(items) = coll {
                        for pl_val in items {
                            if is_ad_or_promoted(pl_val) {
                                continue;
                            }
                            if let Ok(pl) = serde_json::from_value::<Playlist>(pl_val.clone())
                                && pl.id != 0
                                && !pl.title.is_empty()
                                && seen.insert(pl.id)
                            {
                                playlists.push(pl);
                                if playlists.len() >= cap {
                                    return Ok(playlists);
                                }
                            }
                        }
                    }
                    next_own = val
                        .get("next_href")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty() && s.starts_with("https://api-v2.soundcloud.com/"))
                        .map(str::to_owned);
                }
                Err(err) => {
                    own_err = Some(err);
                    break;
                }
            }
        }

        if playlists.is_empty()
            && let Some(err) = lib_err.or(own_err)
        {
            return Err(err);
        }
        Ok(playlists)
    }

    pub async fn get_playlist_full(&self, playlist_id: u64) -> Result<Playlist> {
        self.get_playlist_full_ref(playlist_id, None).await
    }

    pub async fn get_playlist_full_ref(
        &self,
        playlist_id: u64,
        urn: Option<&str>,
    ) -> Result<Playlist> {
        let is_system_urn = urn.is_some_and(|u| u.contains("system-playlists"));
        let val = if let Some(u) = urn.filter(|u| !u.is_empty() && u.contains("system-playlists")) {
            let encoded: String = form_urlencoded::byte_serialize(u.as_bytes()).collect();
            self.get_api_value(&format!("/playlists/{encoded}?representation=full"))
                .await
                .ok()
        } else {
            None
        };
        let val = match val {
            Some(v) => v,
            None if is_system_urn => {
                let u = urn.unwrap_or_default();
                let encoded: String = form_urlencoded::byte_serialize(u.as_bytes()).collect();
                match self
                    .get_api_value(&format!("/system-playlists/{encoded}?representation=full"))
                    .await
                {
                    Ok(v) => v,
                    Err(_) => {
                        self.get_api_value(&format!("/playlists/{playlist_id}?representation=full"))
                            .await?
                    }
                }
            }
            None => {
                self.get_api_value(&format!("/playlists/{playlist_id}?representation=full"))
                    .await?
            }
        };
        let mut pl: Playlist = serde_json::from_value(val)?;
        if pl.urn.is_none() {
            pl.urn = urn.map(str::to_owned);
        }

        let stub_ids: Vec<u64> = pl
            .tracks
            .iter()
            .filter(|t| t.title.is_empty() && t.id != 0)
            .map(|t| t.id)
            .collect();
        if !stub_ids.is_empty() {
            let mut hydrated = std::collections::HashMap::<u64, Track>::new();
            for chunk in stub_ids.chunks(40) {
                let ids_param = chunk
                    .iter()
                    .map(|id| id.to_string())
                    .collect::<Vec<_>>()
                    .join(",");
                if let Ok(arr_val) = self
                    .get_api_value(&format!("/tracks?ids={ids_param}"))
                    .await
                    && let Ok(list) = serde_json::from_value::<Vec<Track>>(arr_val)
                {
                    for tr in list {
                        hydrated.insert(tr.id, tr);
                    }
                }
            }
            for tr in &mut pl.tracks {
                if tr.title.is_empty()
                    && let Some(full) = hydrated.remove(&tr.id)
                {
                    *tr = full;
                }
            }
            pl.tracks.retain(|t| !t.title.is_empty());
        }
        Ok(pl)
    }

    pub async fn search_tracks(&self, query: &str, limit: usize) -> Result<Vec<Track>> {
        let encoded: String = form_urlencoded::byte_serialize(query.trim().as_bytes()).collect();
        let value = self
            .get_public_api_value(&format!("/search/tracks?q={encoded}&limit={limit}"))
            .await?;
        Ok(value
            .get("collection")
            .and_then(|v| v.as_array())
            .into_iter()
            .flatten()
            .filter(|item| !is_ad_or_promoted(item))
            .filter_map(|item| serde_json::from_value::<Track>(item.clone()).ok())
            .filter(|track| track.id != 0 && !track.title.is_empty())
            .collect())
    }

    pub async fn search_playlists(&self, query: &str, limit: usize) -> Result<Vec<Playlist>> {
        let encoded: String = form_urlencoded::byte_serialize(query.trim().as_bytes()).collect();
        let value = self
            .get_public_api_value(&format!("/search/playlists?q={encoded}&limit={limit}"))
            .await?;
        Ok(value
            .get("collection")
            .and_then(|v| v.as_array())
            .into_iter()
            .flatten()
            .filter(|item| !is_ad_or_promoted(item))
            .filter_map(|item| serde_json::from_value::<Playlist>(item.clone()).ok())
            .filter(|pl| pl.id != 0 && !pl.title.is_empty())
            .collect())
    }

    pub async fn search(&self, query: &str, limit: usize) -> Result<SearchResults> {
        let q_trim = query.trim();
        if q_trim.is_empty() {
            return Ok(SearchResults::default());
        }
        let encoded: String = form_urlencoded::byte_serialize(q_trim.as_bytes()).collect();
        let q_tracks = format!("/search/tracks?q={encoded}&limit={limit}");
        let q_playlists = format!("/search/playlists?q={encoded}&limit=12");
        let q_users = format!("/search/users?q={encoded}&limit=12");
        let (tr_res, pl_res, us_res) = tokio::join!(
            self.get_public_api_value(&q_tracks),
            self.get_public_api_value(&q_playlists),
            self.get_public_api_value(&q_users),
        );
        if let (Err(tracks), Err(_), Err(_)) = (&tr_res, &pl_res, &us_res) {
            anyhow::bail!("SoundCloud недоступен: {tracks}");
        }
        let mut results = SearchResults {
            query: q_trim.to_string(),
            ..Default::default()
        };
        if let Ok(v) = tr_res
            && let Some(coll) = v.get("collection").and_then(|c| c.as_array())
        {
            for item in coll {
                if !is_ad_or_promoted(item)
                    && let Ok(t) = serde_json::from_value::<Track>(item.clone())
                    && t.id != 0
                    && !t.title.is_empty()
                {
                    results.tracks.push(t);
                }
            }
        }
        if let Ok(v) = pl_res
            && let Some(coll) = v.get("collection").and_then(|c| c.as_array())
        {
            for item in coll {
                if !is_ad_or_promoted(item)
                    && let Ok(p) = serde_json::from_value::<Playlist>(item.clone())
                    && p.id != 0
                    && !p.title.is_empty()
                {
                    results.playlists.push(p);
                }
            }
        }
        if let Ok(v) = us_res
            && let Some(coll) = v.get("collection").and_then(|c| c.as_array())
        {
            for item in coll {
                if !is_ad_or_promoted(item)
                    && let Ok(u) = serde_json::from_value::<UserProfile>(item.clone())
                    && u.id != 0
                    && !u.username.is_empty()
                {
                    results.artists.push(u);
                }
            }
        }
        Ok(results)
    }

    pub async fn get_artist_page(&self, user_id: u64) -> Result<ArtistPage> {
        let u_prof = format!("/users/{user_id}");
        let u_top = format!("/users/{user_id}/toptracks?limit=15");
        let u_tracks = format!("/users/{user_id}/tracks?limit=25");
        let u_pl = format!("/users/{user_id}/playlists?limit=12");
        let (prof_v, top_v, tracks_v, pl_v) = tokio::join!(
            self.get_api_value(&u_prof),
            self.get_api_value(&u_top),
            self.get_api_value(&u_tracks),
            self.get_api_value(&u_pl),
        );
        let profile: UserProfile = serde_json::from_value(prof_v?)?;
        let parse_tracks = |val: Result<Value>| -> Vec<Track> {
            val.ok()
                .and_then(|v| v.get("collection").and_then(|c| c.as_array()).cloned())
                .map(|arr| {
                    arr.into_iter()
                        .filter(|x| !is_ad_or_promoted(x))
                        .filter_map(|x| serde_json::from_value::<Track>(x).ok())
                        .filter(|t| t.id != 0 && !t.title.is_empty())
                        .collect()
                })
                .unwrap_or_default()
        };
        let playlists = pl_v
            .ok()
            .and_then(|v| v.get("collection").and_then(|c| c.as_array()).cloned())
            .map(|arr| {
                arr.into_iter()
                    .filter_map(|x| serde_json::from_value::<Playlist>(x).ok())
                    .filter(|p| p.id != 0 && !p.title.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        Ok(ArtistPage {
            profile,
            top_tracks: parse_tracks(top_v),
            recent_tracks: parse_tracks(tracks_v),
            playlists,
        })
    }

    pub async fn resolve_stream_candidates(
        &self,
        track: &Track,
        use_data_saver: bool,
    ) -> Result<Vec<(String, bool, String)>> {
        match self
            .resolve_stream_candidates_inner(track, use_data_saver, false)
            .await
        {
            Ok(c) => Ok(c),
            Err(error)
                if track.id != 0
                    && !track.is_geo_blocked()
                    && !track
                        .ordered_transcodings_for_mode(use_data_saver)
                        .is_empty() =>
            {
                self.resolve_stream_candidates_inner(track, use_data_saver, true)
                    .await
                    .map_err(|fresh| fresh.context(format!("Первоначальная попытка: {error:#}")))
            }
            Err(error) => Err(error),
        }
    }

    pub async fn resolve_fresh_stream_candidates(
        &self,
        track: &Track,
        use_data_saver: bool,
    ) -> Result<Vec<(String, bool, String)>> {
        self.resolve_stream_candidates_inner(track, use_data_saver, true)
            .await
    }

    async fn resolve_stream_candidates_inner(
        &self,
        track: &Track,
        use_data_saver: bool,
        force_refresh: bool,
    ) -> Result<Vec<(String, bool, String)>> {
        let (generation, auth) = {
            let g = self.session_epoch.lock();
            (*g, self.auth_header_value())
        };
        let hydrated_track = if (force_refresh
            || track
                .ordered_transcodings_for_mode(use_data_saver)
                .is_empty())
            && track.id != 0
            && !track.is_geo_blocked()
        {
            let metadata = self
                .get_api_value(&format!("/tracks/{}", track.id))
                .await
                .context("Не удалось загрузить данные аудиопотока")?;
            Some(
                serde_json::from_value::<Track>(metadata)
                    .context("Некорректные данные трека SoundCloud")?,
            )
        } else {
            None
        };
        let active_track = hydrated_track.as_ref().unwrap_or(track);
        let candidates = active_track.ordered_transcodings_for_mode(use_data_saver);
        if candidates.is_empty() {
            return Err(if active_track.is_geo_blocked() {
                anyhow!("Трек недоступен для воспроизведения в твоём регионе")
            } else {
                anyhow!("Для этого трека не найден доступный аудиопоток")
            });
        }

        let meta = self.client_meta_snapshot();
        anyhow::ensure!(self.session_generation() == generation, "Аккаунт изменился");

        #[derive(Deserialize)]
        struct StreamUrlResp {
            url: String,
        }

        let prepared: Vec<_> = candidates
            .into_iter()
            .enumerate()
            .map(|(idx, tc)| {
                let is_hls = tc.format.protocol == "hls";
                let ext_hint = if tc.format.mime_type.contains("mp4")
                    || tc.format.mime_type.contains("aac")
                    || tc.preset.starts_with("aac")
                {
                    "m4a".to_string()
                } else if tc.format.mime_type.contains("ogg") || tc.preset.starts_with("opus") {
                    "ogg".to_string()
                } else {
                    "mp3".to_string()
                };
                let req_url = build_api_url(
                    &self.api_base,
                    &tc.url,
                    #[cfg(test)]
                    self.allow_loopback,
                )
                .map(|url| {
                    let mut req_url = with_client_meta(url, &meta);
                    if let Some(ref ta) = active_track.track_authorization
                        && !ta.is_empty()
                    {
                        req_url
                            .query_pairs_mut()
                            .append_pair("track_authorization", ta);
                    }
                    req_url
                });
                (idx, is_hls, ext_hint, req_url)
            })
            .collect();

        type TranscodingResult = (usize, Result<(String, bool, String)>);
        let mut results: Vec<TranscodingResult> =
            futures_util::stream::iter(prepared)
                .map(|(idx, is_hls, ext_hint, req_url)| {
                    let request_auth = auth.clone();
                    async move {
                        let req_url = match req_url {
                            Ok(u) => u,
                            Err(_) => {
                                return (
                                    idx,
                                    Err(anyhow!("Недоверенный адрес транскодирования SoundCloud")),
                                );
                            }
                        };
                        let fetched = tokio::time::timeout(std::time::Duration::from_secs(35), async {
                            let val = self
                                .fetch_api_value(req_url, request_auth, generation)
                                .await?;
                            serde_json::from_value::<StreamUrlResp>(val)
                                .context("Некорректный ответ URL аудиопотока")
                        })
                        .await;
                        let res = match fetched {
                            Ok(Ok(resolved)) => {
                                if Url::parse(&resolved.url).is_ok_and(|u| {
                                    u.scheme() == "https"
                                        && u.host_str().is_some()
                                        && u.username().is_empty()
                                        && u.password().is_none()
                                }) {
                                    Ok((resolved.url, is_hls, ext_hint))
                                } else {
                                    Err(anyhow!("Недоверенный или пустой URL потока"))
                                }
                            }
                            Ok(Err(e)) => Err(e),
                            Err(_) => Err(anyhow!("Таймаут получения URL аудиопотока")),
                        };
                        (idx, res)
                    }
                })
                .buffer_unordered(4)
                .collect()
                .await;
        anyhow::ensure!(self.session_generation() == generation, "Аккаунт изменился");
        results.sort_by_key(|(idx, _)| *idx);

        let mut resolved = Vec::new();
        let mut last_err = None;
        for (_, item) in results {
            match item {
                Ok(entry) => resolved.push(entry),
                Err(e) => last_err = Some(e),
            }
        }
        if resolved.is_empty() {
            return Err(last_err
                .unwrap_or_else(|| anyhow!("Не удалось получить ссылку на аудиопоток CDN"))
                .context("Не удалось получить ссылку на аудиопоток CDN"));
        }
        Ok(resolved)
    }

    pub async fn resolve_stream_url(&self, track: &Track) -> Result<(String, bool, String)> {
        let data_saver = self.net.config().data_saver_mode;
        self.resolve_stream_candidates(track, data_saver)
            .await?
            .into_iter()
            .next()
            .ok_or_else(|| anyhow!("Не удалось получить ссылку на аудиопоток CDN"))
    }

    pub async fn fetch_waveform(
        &self,
        track_id: u64,
        waveform_url: &str,
        bars: usize,
    ) -> Result<Vec<f32>> {
        let cache_file = self
            .storage
            .paths()
            .waveform_cache
            .join(format!("{track_id}_{bars}.json"));
        let read_path = cache_file.clone();
        let cached = tokio::task::spawn_blocking(move || -> Option<Vec<f32>> {
            let bytes = std::fs::read(&read_path).ok()?;
            let peaks = serde_json::from_slice::<Vec<f32>>(&bytes).ok()?;
            if peaks.len() != bars {
                return None;
            }
            if let Ok(file) = std::fs::OpenOptions::new().write(true).open(&read_path) {
                let _ = file.set_modified(std::time::SystemTime::now());
            }
            Some(peaks)
        })
        .await
        .ok()
        .flatten();
        if let Some(peaks) = cached {
            return Ok(peaks);
        }

        #[derive(Deserialize)]
        struct RawWave {
            samples: Vec<f32>,
        }
        let raw: RawWave = self.net.get_json(waveform_url, &[]).await?;
        let peaks = resample_waveform(&raw.samples, bars);
        if let Ok(bytes) = serde_json::to_vec(&peaks) {
            let _ = tokio::fs::write(&cache_file, bytes).await;
        }
        Ok(peaks)
    }

    pub async fn fetch_track_comments(
        &self,
        track_id: u64,
        limit: usize,
    ) -> Result<Vec<TrackComment>> {
        let val = self
            .get_api_value(&format!(
                "/tracks/{track_id}/comments?threaded=0&filter_replies=1&limit={limit}"
            ))
            .await?;
        let mut comments = Vec::new();
        if let Some(coll) = val.get("collection").and_then(|c| c.as_array()) {
            for item in coll {
                let id = item.get("id").and_then(|v| v.as_u64()).unwrap_or(0);
                let body = item
                    .get("body")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let timestamp_ms = item.get("timestamp").and_then(|v| v.as_u64()).unwrap_or(0);
                let user_name = item
                    .get("user")
                    .and_then(|u| u.get("username"))
                    .and_then(|s| s.as_str())
                    .unwrap_or("Listener")
                    .to_string();
                let user_avatar = item
                    .get("user")
                    .and_then(|u| u.get("avatar_url"))
                    .and_then(|s| s.as_str())
                    .map(|s| s.to_string());
                let created_at = item
                    .get("created_at")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                if !body.is_empty() {
                    comments.push(TrackComment {
                        id,
                        body,
                        timestamp_ms,
                        user_name,
                        user_avatar,
                        created_at,
                    });
                }
            }
        }
        comments.sort_by_key(|c| c.timestamp_ms);
        Ok(comments)
    }

    pub async fn fetch_image_bytes(&self, url: &str) -> Result<Bytes> {
        let hash = fnv1a_64(url.as_bytes());
        let cache_file = self
            .storage
            .paths()
            .artwork_cache
            .join(format!("{hash:016x}.img"));
        let read_path = cache_file.clone();
        let cached = tokio::task::spawn_blocking(move || -> Option<Vec<u8>> {
            let bytes = std::fs::read(&read_path).ok()?;
            if bytes.is_empty() {
                return None;
            }
            if let Ok(file) = std::fs::OpenOptions::new().write(true).open(&read_path) {
                let _ = file.set_modified(std::time::SystemTime::now());
            }
            Some(bytes)
        })
        .await
        .ok()
        .flatten();
        if let Some(bytes) = cached {
            return Ok(Bytes::from(bytes));
        }
        let resp = self.net.get_bytes(url, &[]).await?;
        if !resp.status.is_success() {
            return Err(anyhow!("Ошибка загрузки картинки HTTP {}", resp.status));
        }
        let _ = tokio::fs::write(&cache_file, &resp.body).await;
        Ok(resp.body)
    }

    pub async fn get_related_tracks(&self, track_id: u64, limit: usize) -> Result<Vec<Track>> {
        let val = self
            .get_api_value(&format!(
                "/tracks/{track_id}/related?limit={}&linked_partitioning=1",
                limit.clamp(5, 30)
            ))
            .await?;
        let mut tracks = Vec::new();
        if let Some(arr) = val.get("collection").and_then(|v| v.as_array()) {
            for item in arr {
                if !is_ad_or_promoted(item)
                    && let Ok(tr) = serde_json::from_value::<Track>(item.clone())
                    && tr.id != track_id
                {
                    tracks.push(tr);
                }
            }
        }
        Ok(tracks)
    }

    pub async fn resolve_url(&self, raw_url: &str) -> Result<ResolvedEntity> {
        let mut target = raw_url.trim().to_string();
        if !target.starts_with("http://") && !target.starts_with("https://") {
            target = format!("https://{target}");
        }
        if target.contains("on.soundcloud.com")
            && let Ok(resp) = self.net.get_bytes(&target, &[]).await
        {
            if let Some(loc) = resp.headers.get("location").and_then(|v| v.to_str().ok()) {
                target = loc.to_string();
            } else if let Ok(txt) = resp.text()
                && let Some(pos) = txt.find("https://soundcloud.com/")
            {
                let tail = &txt[pos..];
                let end = tail
                    .find(|c: char| c.is_whitespace() || c == '"' || c == '\'' || c == '<')
                    .unwrap_or(tail.len());
                target = tail[..end].to_string();
            }
        }
        let encoded: String = form_urlencoded::byte_serialize(target.as_bytes()).collect();
        let val = self
            .get_api_value(&format!("/resolve?url={encoded}"))
            .await?;
        match val.get("kind").and_then(|k| k.as_str()).unwrap_or("") {
            "track" => Ok(ResolvedEntity::Track(serde_json::from_value(val)?)),
            "playlist" | "system-playlist" => {
                let pl: Playlist = serde_json::from_value(val)?;
                if pl.id != 0 {
                    Ok(ResolvedEntity::Playlist(
                        self.get_playlist_full(pl.id).await.unwrap_or(pl),
                    ))
                } else {
                    Ok(ResolvedEntity::Playlist(pl))
                }
            }
            "user" => Ok(ResolvedEntity::User(serde_json::from_value(val)?)),
            _ => Err(anyhow!("Не удалось распознать объект по ссылке SoundCloud")),
        }
    }

    pub async fn get_social_overview(&self, user_id: u64) -> Result<SocialOverview> {
        let u_ing = format!("/users/{user_id}/followings?limit=100");
        let u_ers = format!("/users/{user_id}/followers?limit=100");
        let (f_ing, f_ers) = tokio::join!(self.get_api_value(&u_ing), self.get_api_value(&u_ers));
        let parse_users = |res: Result<Value>| -> Vec<UserProfile> {
            res.ok()
                .and_then(|v| v.get("collection").and_then(|c| c.as_array()).cloned())
                .map(|arr| {
                    arr.into_iter()
                        .filter_map(|x| serde_json::from_value::<UserProfile>(x).ok())
                        .filter(|u| u.id != 0 && !u.username.is_empty())
                        .collect()
                })
                .unwrap_or_default()
        };
        let followings = parse_users(f_ing);
        let followers = parse_users(f_ers);
        let following_ids: Vec<u64> = followings.iter().map(|u| u.id).collect();
        if self.require_account(user_id).is_ok() {
            let _ = self
                .storage
                .merge_social_ids(user_id, SocialKind::Follow, &following_ids);
        }
        let follower_set: HashSet<u64> = followers.iter().map(|u| u.id).collect();
        let mutual_friends: Vec<UserProfile> = followings
            .iter()
            .filter(|u| follower_set.contains(&u.id))
            .cloned()
            .collect();
        Ok(SocialOverview {
            mutual_friends,
            followings,
            followers,
        })
    }

    pub async fn get_friend_activity(&self, friend_id: u64) -> Result<Vec<Track>> {
        let u_likes = format!("/users/{friend_id}/track_likes?limit=15");
        let u_tracks = format!("/users/{friend_id}/tracks?limit=10");
        let (likes_v, tracks_v) =
            tokio::join!(self.get_api_value(&u_likes), self.get_api_value(&u_tracks));
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for res in [likes_v, tracks_v] {
            if let Ok(v) = res
                && let Some(arr) = v.get("collection").and_then(|c| c.as_array())
            {
                for entry in arr {
                    let tr_val = entry.get("track").unwrap_or(entry);
                    if let Ok(t) = serde_json::from_value::<Track>(tr_val.clone())
                        && t.id != 0
                        && !t.title.is_empty()
                        && seen.insert(t.id)
                    {
                        out.push(t);
                    }
                }
            }
        }
        Ok(out)
    }

    pub async fn get_personal_wave(
        &self,
        seed: Option<u64>,
        seen: &HashSet<u64>,
    ) -> Result<Vec<Track>> {
        let mut excluded = seen.clone();
        let hidden: HashSet<u64> = self
            .storage
            .get_json("wave_hidden_tracks")
            .unwrap_or_default();
        excluded.extend(hidden);
        let mut seeds = Vec::new();
        if let Some(id) = seed {
            seeds.push(id);
        }
        let history = self.storage.list_play_history();
        let likes = self.account_social_ids(SocialKind::Like);
        for row in history
            .iter()
            .take(40)
            .filter(|row| likes.contains(&row.track_id))
        {
            if !excluded.contains(&row.track_id) && !seeds.contains(&row.track_id) {
                seeds.push(row.track_id);
            }
            if seeds.len() == 3 {
                break;
            }
        }
        for row in history.iter().take(25) {
            if seeds.len() >= 4 {
                break;
            }
            if row.listened_ms >= 30_000
                && !excluded.contains(&row.track_id)
                && !seeds.contains(&row.track_id)
            {
                seeds.push(row.track_id);
            }
        }
        for id in likes {
            if seeds.len() >= 4 {
                break;
            }
            if !excluded.contains(&id) && !seeds.contains(&id) {
                seeds.push(id);
            }
        }
        excluded.extend(seeds.iter().copied());
        self.get_discovery_reels(&seeds, &excluded, 24).await
    }

    pub async fn get_discovery_reels(
        &self,
        seed_track_ids: &[u64],
        exclude_ids: &HashSet<u64>,
        limit: usize,
    ) -> Result<Vec<Track>> {
        let mut out = Vec::new();
        let mut seen: HashSet<u64> = exclude_ids.clone();
        for &sid in seed_track_ids.iter().take(6) {
            if sid == 0 || (sid & 0x8000_0000_0000_0000) != 0 {
                continue;
            }
            if let Ok(rel) = self.get_related_tracks(sid, 12).await {
                for t in rel {
                    if !t.is_geo_blocked() && !t.is_snip() && seen.insert(t.id) {
                        out.push(t);
                        if out.len() >= limit {
                            return Ok(out);
                        }
                    }
                }
            }
        }
        if out.len() < limit
            && let Ok(charts) = self
                .get_public_api_value(
                    "/charts?kind=trending&genre=soundcloud%3Agenres%3Aall-music&limit=100",
                )
                .await
            && let Some(arr) = charts.get("collection").and_then(|c| c.as_array())
        {
            for entry in arr {
                let tr_val = entry.get("track").unwrap_or(entry);
                if !is_ad_or_promoted(tr_val)
                    && let Ok(t) = serde_json::from_value::<Track>(tr_val.clone())
                    && t.id != 0
                    && !t.is_geo_blocked()
                    && seen.insert(t.id)
                {
                    out.push(t);
                    if out.len() >= limit {
                        break;
                    }
                }
            }
        }
        Ok(out)
    }
}

fn fnv1a_64(data: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in data {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}
