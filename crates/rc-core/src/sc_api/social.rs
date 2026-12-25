//! Social mutations (likes, playlists, follows, reposts, comments) and real-browser challenge confirmation.

use crate::models::{Playlist, TrackComment};
use crate::sc_api::SoundCloudApi;
use crate::sc_api::error::{ApiError, ApiOp};
use crate::sc_auth::{ChallengeOutcome, SoundCloudWindow};
use crate::storage::SocialKind;
use anyhow::{Context, Result, anyhow};
use http::Method;
use serde_json::Value;
use std::collections::HashSet;
use std::time::Duration;

impl SoundCloudApi {
    /// Reads up to 2,000 liked track IDs from `/me/track_likes/ids`.
    pub async fn get_my_track_like_ids(
        &self,
        user_id: u64,
    ) -> Result<Option<(HashSet<u64>, bool)>> {
        if self.require_account(user_id).is_err() {
            return Ok(None);
        }
        let mut next = Some("/me/track_likes/ids?limit=200&linked_partitioning=1".to_string());
        let mut seen_cursors = HashSet::new();
        let mut ids = HashSet::new();
        for _ in 0..10 {
            let Some(ep) = next.take() else {
                return Ok(Some((ids, true)));
            };
            if !seen_cursors.insert(ep.clone()) {
                return Ok(Some((ids, false)));
            }
            let val = self.get_api_value(&ep).await?;
            self.require_account(user_id)?;
            let Some(items) = val.get("collection").unwrap_or(&val).as_array() else {
                return Ok(None);
            };
            for item in items {
                let Some(id) = item.as_u64().or_else(|| {
                    item.as_str().and_then(|value| {
                        value
                            .strip_prefix("soundcloud:tracks:")
                            .unwrap_or(value)
                            .parse()
                            .ok()
                    })
                }) else {
                    // Unknown entries cannot prove that a specific ID is absent.
                    return Ok(None);
                };
                ids.insert(id);
            }
            next = val
                .get("next_href")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
        }
        Ok(Some((ids, next.is_none())))
    }

    /// Sets or clears a track like on SoundCloud without hidden WebView2 interception.
    ///
    /// - Primary call: `PUT` / `DELETE /users/{user_id}/track_likes/{track_id}` (single attempt).
    /// - Endpoint fallback to `/me/track_likes/{track_id}` ONLY on HTTP `404`/`405` (never on `403`!).
    /// - On ambiguous network drop, verifies server state before reporting uncertain outcome.
    pub async fn set_track_like(&self, user_id: u64, track_id: u64, like: bool) -> Result<()> {
        self.set_track_like_with_url(user_id, track_id, like, None)
            .await
    }

    /// Same as [`Self::set_track_like`], also propagating the track's SoundCloud permalink URL
    /// into [`ApiError::SecurityChallenge`] when DataDome requests interactive verification.
    pub async fn set_track_like_with_url(
        &self,
        user_id: u64,
        track_id: u64,
        like: bool,
        track_url: Option<&str>,
    ) -> Result<()> {
        self.require_account(user_id)?;
        let op = if like {
            ApiOp::LikeTrack
        } else {
            ApiOp::UnlikeTrack
        };
        let method = if like { Method::PUT } else { Method::DELETE };
        let primary_ep = format!("/users/{user_id}/track_likes/{track_id}");

        let primary = self
            .mutate_api_json(op, method.clone(), &primary_ep, None, track_url)
            .await;

        let mutation_result = match primary {
            Ok(_) => Ok(()),
            Err(ApiError::NotFound(_) | ApiError::HttpStatus { status: 405, .. }) => {
                self.require_account(user_id)?;
                self.mutate_api_json(
                    op,
                    method,
                    &format!("/me/track_likes/{track_id}"),
                    None,
                    track_url,
                )
                .await
                .map(|_| ())
            }
            Err(err) => Err(err),
        };

        if let Err(err) = mutation_result {
            if !matches!(err, ApiError::UncertainNetwork { .. })
                || !self
                    .confirm_track_like(user_id, track_id, like)
                    .await
                    .unwrap_or(false)
            {
                return Err(err.into());
            }
            return Ok(());
        }

        self.require_account(user_id)?;
        if let Err(err) = self
            .storage
            .set_social_id(user_id, SocialKind::Like, track_id, like)
        {
            tracing::warn!("Failed to persist local like state in SQLite: {err:#}");
        }
        Ok(())
    }

    /// Reconciles a like with SoundCloud without repeating the write.
    pub async fn confirm_track_like(
        &self,
        user_id: u64,
        track_id: u64,
        desired: bool,
    ) -> Result<bool> {
        self.require_account(user_id)?;
        let generation = self.session_generation();
        let confirmed = tokio::time::timeout(Duration::from_secs(12), async {
            if let Ok(Some((ids, complete))) = self.get_my_track_like_ids(user_id).await {
                let found = ids.contains(&track_id);
                if found || complete {
                    return Ok::<_, anyhow::Error>(found == desired);
                }
            }

            let mut cursor = None;
            let mut seen = HashSet::new();
            for _ in 0..5 {
                let page = self
                    .get_user_likes_page(user_id, 60, cursor.as_deref())
                    .await?;
                if page.items.iter().any(|track| track.id == track_id) {
                    return Ok(desired);
                }
                let Some(next) = page.next_href else {
                    return Ok(!desired);
                };
                if !seen.insert(next.clone()) {
                    break;
                }
                cursor = Some(next);
            }
            Ok(false)
        })
        .await
        .context("Истекло время проверки лайка")??;

        let epoch = self.session_epoch.lock();
        anyhow::ensure!(*epoch == generation, "Аккаунт изменился");
        if confirmed {
            self.storage
                .set_social_id(user_id, SocialKind::Like, track_id, desired)?;
        }
        Ok(confirmed)
    }

    /// Opens the PAC-bridged SoundCloud browser window for a DataDome/403 like challenge,
    /// harvests refreshed `datadome` + `User-Agent`, retries the like once (or confirms if
    /// already applied on the page), and automatically closes the browser window to free RAM.
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    pub async fn run_like_challenge_window(
        &self,
        link: &str,
        track_id: u64,
        desired: bool,
    ) -> Result<ChallengeOutcome> {
        use tokio::time::Instant;

        let user_id = self
            .current_profile()
            .context("Требуется вход в аккаунт")?
            .id;
        let token = self.oauth_token.read().clone();
        let seed_cookies = self.net.export_sc_cookies();
        let preferred_browser = self.preferred_browser_id();
        let initial_dd = self
            .net
            .sc_cookie_value("https://api-v2.soundcloud.com/", "datadome");
        let initial_ua = self.net.browser_user_agent();

        let mut window = SoundCloudWindow::open(
            &self.net,
            &self.storage.paths().root,
            link,
            preferred_browser.as_deref(),
            token.as_deref(),
            &seed_cookies,
            None,
        )
        .await?;

        let deadline = Instant::now() + Duration::from_secs(600);
        let mut next_cookie_check = Instant::now() + Duration::from_secs(2);
        let mut next_confirm_check = Instant::now() + Duration::from_secs(4);
        let mut last_tried_dd = initial_dd.clone();
        let mut last_tried_ua = initial_ua.clone();
        let mut dd_retries: u8 = 0;
        let mut ua_only_retried = false;
        let mut next_retry_allowed = Instant::now();

        loop {
            self.require_account(user_id)?;
            let now = Instant::now();
            let finished = window.closed() || now >= deadline;

            if finished || now >= next_cookie_check {
                self.harvest_window_session(user_id, token.as_deref(), &window)
                    .await;
                next_cookie_check = Instant::now() + Duration::from_secs(2);

                let cur_dd = self
                    .net
                    .sc_cookie_value("https://api-v2.soundcloud.com/", "datadome");
                let cur_ua = self.net.browser_user_agent();
                if let Some(trigger) = classify_challenge_retry_trigger(
                    cur_dd.as_deref(),
                    last_tried_dd.as_deref(),
                    cur_ua.as_deref(),
                    last_tried_ua.as_deref(),
                    dd_retries,
                    ua_only_retried,
                ) && Instant::now() >= next_retry_allowed
                {
                    // Brief settle delay so an in-flight challenge redirect finishes updating cookies.
                    if !finished {
                        tokio::time::sleep(Duration::from_millis(1200)).await;
                        self.harvest_window_session(user_id, token.as_deref(), &window)
                            .await;
                    }
                    last_tried_dd = self
                        .net
                        .sc_cookie_value("https://api-v2.soundcloud.com/", "datadome");
                    last_tried_ua = self.net.browser_user_agent();
                    match trigger {
                        ChallengeRetryTrigger::DatadomeUpdated => {
                            dd_retries = dd_retries.saturating_add(1);
                        }
                        ChallengeRetryTrigger::UserAgentOnly => {
                            ua_only_retried = true;
                        }
                    }
                    next_retry_allowed = Instant::now() + Duration::from_secs(5);

                    if self
                        .confirm_track_like(user_id, track_id, desired)
                        .await
                        .unwrap_or(false)
                    {
                        tokio::spawn(window.close());
                        return Ok(ChallengeOutcome::Applied);
                    }
                    if self
                        .set_track_like_with_url(user_id, track_id, desired, Some(link))
                        .await
                        .is_ok()
                    {
                        tokio::spawn(window.close());
                        return Ok(ChallengeOutcome::Applied);
                    }
                }
            }

            if finished || Instant::now() >= next_confirm_check {
                if self
                    .confirm_track_like(user_id, track_id, desired)
                    .await
                    .unwrap_or(false)
                {
                    tokio::spawn(window.close());
                    return Ok(ChallengeOutcome::Applied);
                }
                next_confirm_check = Instant::now() + Duration::from_secs(4);
            }

            if finished {
                tokio::spawn(window.close());
                return Ok(ChallengeOutcome::Closed);
            }
            tokio::time::sleep(Duration::from_millis(400)).await;
        }
    }

    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    pub async fn run_like_challenge_window(
        &self,
        _link: &str,
        _track_id: u64,
        _desired: bool,
    ) -> Result<ChallengeOutcome> {
        Err(crate::sc_auth::AuthError::WindowsOnly.into())
    }

    /// Opens the service page so the user can complete a non-like action.
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    pub async fn run_challenge_window(&self, link: &str) -> Result<ChallengeOutcome> {
        use tokio::time::Instant;

        let user_id = self
            .current_profile()
            .context("Требуется вход в аккаунт")?
            .id;
        let token = self.oauth_token.read().clone();
        let seed_cookies = self.net.export_sc_cookies();
        let preferred_browser = self.preferred_browser_id();
        let mut window = SoundCloudWindow::open(
            &self.net,
            &self.storage.paths().root,
            link,
            preferred_browser.as_deref(),
            token.as_deref(),
            &seed_cookies,
            None,
        )
        .await?;

        let deadline = Instant::now() + Duration::from_secs(600);
        let mut next_cookie_check = Instant::now() + Duration::from_secs(2);
        loop {
            self.require_account(user_id)?;
            let finished = window.closed() || Instant::now() >= deadline;
            if finished || Instant::now() >= next_cookie_check {
                self.harvest_window_session(user_id, token.as_deref(), &window)
                    .await;
                next_cookie_check = Instant::now() + Duration::from_secs(2);
            }
            if finished {
                tokio::spawn(window.close());
                return Ok(ChallengeOutcome::Closed);
            }
            tokio::time::sleep(Duration::from_millis(400)).await;
        }
    }

    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    pub async fn run_challenge_window(&self, _link: &str) -> Result<ChallengeOutcome> {
        Err(crate::sc_auth::AuthError::WindowsOnly.into())
    }

    #[cfg(any(target_os = "windows", target_os = "linux"))]
    async fn harvest_window_session(
        &self,
        user_id: u64,
        expected_token: Option<&str>,
        window: &SoundCloudWindow,
    ) {
        let Ok(session) = window.session().await else {
            return;
        };
        if let (Some(expected), Some(actual)) = (expected_token, session.oauth_token.as_deref())
            && expected != actual
        {
            return;
        }
        let mut changed = false;
        if !session.cookies.is_empty() {
            let before = self.net.sc_cookies_revision();
            self.net.update_sc_cookies(session.cookies);
            changed |= self.net.sc_cookies_revision() != before;
        }
        if let Some(ua) = session.user_agent
            && self.net.browser_user_agent().as_deref() != Some(ua.as_str())
        {
            self.net.set_browser_user_agent(Some(ua));
            changed = true;
        }
        if changed && self.require_account(user_id).is_ok() {
            self.persist_sc_cookies(user_id);
        }
    }

    pub async fn create_playlist(
        &self,
        title: &str,
        track_ids: &[u64],
        public: bool,
    ) -> Result<Playlist> {
        let body = serde_json::json!({
            "playlist": {
                "title": title.trim(),
                "sharing": if public { "public" } else { "private" },
                "tracks": track_ids,
            }
        });
        let val = self
            .mutate_api_json(
                ApiOp::CreatePlaylist,
                Method::POST,
                "/playlists",
                Some(body),
                None,
            )
            .await?;
        serde_json::from_value(val).context("SoundCloud вернул некорректный объект плейлиста")
    }

    pub async fn edit_playlist_track(
        &self,
        playlist_id: u64,
        track_id: u64,
        add: bool,
    ) -> Result<Playlist> {
        anyhow::ensure!(playlist_id != 0 && track_id != 0, "Некорректный ID");
        let _edit = self.playlist_edits[playlist_id as usize % self.playlist_edits.len()]
            .lock()
            .await;
        let epoch = self.session_generation();
        let endpoint = format!("/playlists/{playlist_id}");
        let current = self
            .get_api_value(&format!("{endpoint}?representation=full"))
            .await?;
        anyhow::ensure!(self.session_generation() == epoch, "Аккаунт изменился");

        let mut track_ids = complete_playlist_track_ids(&current, playlist_id)?;
        if add {
            if track_ids.contains(&track_id) {
                return Ok(serde_json::from_value(current)?);
            }
            track_ids.push(track_id);
        } else {
            if !track_ids.contains(&track_id) {
                return Ok(serde_json::from_value(current)?);
            }
            track_ids.retain(|&id| id != track_id);
        }

        let body = serde_json::json!({
            "playlist": {
                "tracks": track_ids,
            }
        });
        let val = self
            .mutate_api_json(
                ApiOp::EditPlaylist,
                Method::PUT,
                &endpoint,
                Some(body),
                None,
            )
            .await?;
        serde_json::from_value(val)
            .context("SoundCloud вернул некорректный плейлист после изменения")
    }

    pub async fn delete_playlist(&self, playlist_id: u64) -> Result<()> {
        anyhow::ensure!(playlist_id != 0, "Некорректный ID плейлиста");
        let _ = self
            .mutate_api_json(
                ApiOp::DeletePlaylist,
                Method::DELETE,
                &format!("/playlists/{playlist_id}"),
                None,
                None,
            )
            .await?;
        Ok(())
    }

    pub async fn set_follow_user(
        &self,
        account: u64,
        target_user_id: u64,
        follow: bool,
    ) -> Result<()> {
        self.require_account(account)?;
        let op = if follow {
            ApiOp::FollowUser
        } else {
            ApiOp::UnfollowUser
        };
        let method = if follow { Method::PUT } else { Method::DELETE };
        let _ = self
            .mutate_api_json(
                op,
                method,
                &format!("/me/followings/{target_user_id}"),
                None,
                None,
            )
            .await?;
        self.require_account(account)?;
        if let Err(err) =
            self.storage
                .set_social_id(account, SocialKind::Follow, target_user_id, follow)
        {
            tracing::warn!("Failed to persist follow state in SQLite: {err:#}");
        }
        Ok(())
    }

    pub async fn set_track_repost(&self, account: u64, track_id: u64, repost: bool) -> Result<()> {
        self.require_account(account)?;
        let op = if repost {
            ApiOp::RepostTrack
        } else {
            ApiOp::UnrepostTrack
        };
        let method = if repost { Method::PUT } else { Method::DELETE };
        let _ = self
            .mutate_api_json(
                op,
                method,
                &format!("/me/track_reposts/{track_id}"),
                None,
                None,
            )
            .await?;
        self.require_account(account)?;
        if let Err(err) = self
            .storage
            .set_social_id(account, SocialKind::Repost, track_id, repost)
        {
            tracing::warn!("Failed to persist repost state in SQLite: {err:#}");
        }
        Ok(())
    }

    pub async fn post_track_comment(
        &self,
        track_id: u64,
        body_text: &str,
        timestamp_ms: u64,
    ) -> Result<TrackComment> {
        let payload = serde_json::json!({
            "comment": {
                "body": body_text.trim(),
                "timestamp": timestamp_ms,
            }
        });
        let val = self
            .mutate_api_json(
                ApiOp::PostComment,
                Method::POST,
                &format!("/tracks/{track_id}/comments"),
                Some(payload),
                None,
            )
            .await?;
        let id = val.get("id").and_then(|v| v.as_u64()).unwrap_or(0);
        let me = self.current_profile();
        Ok(TrackComment {
            id,
            body: body_text.trim().to_string(),
            timestamp_ms,
            user_name: me
                .as_ref()
                .map(|p| p.display_name().to_string())
                .unwrap_or_else(|| "You".to_string()),
            user_avatar: me.and_then(|p| p.avatar_url),
            created_at: chrono::Utc::now().to_rfc3339(),
        })
    }
}

fn complete_playlist_track_ids(playlist: &Value, id: u64) -> Result<Vec<u64>> {
    let incomplete = || anyhow!("SoundCloud вернул неполный плейлист. Изменения не сохранены.");
    let tracks = playlist
        .get("tracks")
        .and_then(Value::as_array)
        .ok_or_else(incomplete)?;
    if playlist.get("id").and_then(Value::as_u64) != Some(id)
        || playlist.get("track_count").and_then(Value::as_u64) != Some(tracks.len() as u64)
        || playlist
            .get("next_href")
            .is_some_and(|next| !next.is_null())
    {
        return Err(incomplete());
    }
    tracks
        .iter()
        .map(|track| {
            track
                .get("id")
                .and_then(Value::as_u64)
                .filter(|&tid| tid != 0)
                .ok_or_else(incomplete)
        })
        .collect()
}

/// Checks whether a first-page likes snapshot can validly confirm a like/unlike after a drop.
pub fn can_confirm_like_from_first_page(
    first_page_ids: &[u64],
    page_limit: usize,
    track_id: u64,
    desired_like: bool,
) -> Option<bool> {
    let found = first_page_ids.contains(&track_id);
    if desired_like {
        found.then_some(true)
    } else if found {
        Some(false)
    } else if first_page_ids.len() < page_limit {
        Some(true)
    } else {
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChallengeRetryTrigger {
    DatadomeUpdated,
    UserAgentOnly,
}

const MAX_CHALLENGE_DATADOME_RETRIES: u8 = 5;

/// Separates one-shot UA alignment retries from genuine `datadome` cookie rotations so
/// premature pre-CAPTCHA polls never exhaust the retry budget before the user solves the challenge.
pub(crate) fn classify_challenge_retry_trigger(
    cur_dd: Option<&str>,
    last_tried_dd: Option<&str>,
    cur_ua: Option<&str>,
    last_tried_ua: Option<&str>,
    dd_retries: u8,
    ua_only_retried: bool,
) -> Option<ChallengeRetryTrigger> {
    let dd_changed = cur_dd.is_some() && cur_dd != last_tried_dd;
    if dd_changed && dd_retries < MAX_CHALLENGE_DATADOME_RETRIES {
        return Some(ChallengeRetryTrigger::DatadomeUpdated);
    }
    let ua_changed = cur_ua.is_some() && cur_ua != last_tried_ua;
    if ua_changed && cur_dd.is_some() && !ua_only_retried {
        return Some(ChallengeRetryTrigger::UserAgentOnly);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn challenge_retry_survives_premature_ua_and_pre_captcha_cookie_updates() {
        // 1. UA changes at t=2s while datadome cookie is absent -> do NOT fire yet.
        assert_eq!(
            classify_challenge_retry_trigger(None, None, Some("Chrome/142"), Some("Chrome/138"), 0, false),
            None
        );
        // 2. UA changes while existing datadome cookie is present -> fires UA-only retry without burning dd_retries!
        assert_eq!(
            classify_challenge_retry_trigger(
                Some("dd_old"),
                Some("dd_old"),
                Some("Chrome/142"),
                Some("Chrome/138"),
                0,
                false
            ),
            Some(ChallengeRetryTrigger::UserAgentOnly)
        );
        // 3. Initial pre-CAPTCHA interstitial sets dd_interstitial -> dd_retries becomes 1.
        assert_eq!(
            classify_challenge_retry_trigger(
                Some("dd_interstitial"),
                Some("dd_old"),
                Some("Chrome/142"),
                Some("Chrome/142"),
                0,
                true
            ),
            Some(ChallengeRetryTrigger::DatadomeUpdated)
        );
        // 4. User solves CAPTCHA -> dd_solved arrives -> STILL triggers retry!
        assert_eq!(
            classify_challenge_retry_trigger(
                Some("dd_solved"),
                Some("dd_interstitial"),
                Some("Chrome/142"),
                Some("Chrome/142"),
                2,
                true
            ),
            Some(ChallengeRetryTrigger::DatadomeUpdated)
        );
        // 5. Same cookie never re-triggers.
        assert_eq!(
            classify_challenge_retry_trigger(
                Some("dd_solved"),
                Some("dd_solved"),
                Some("Chrome/142"),
                Some("Chrome/142"),
                3,
                true
            ),
            None
        );
        // 6. Hard cap prevents infinite retry spam.
        assert_eq!(
            classify_challenge_retry_trigger(
                Some("dd_6"),
                Some("dd_5"),
                Some("Chrome/142"),
                Some("Chrome/142"),
                MAX_CHALLENGE_DATADOME_RETRIES,
                true
            ),
            None
        );
    }
}
