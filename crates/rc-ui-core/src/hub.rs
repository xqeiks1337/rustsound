use crate::i18n::loc;
use crate::net_draft::NetConfigDraft;
use crate::prefs::{
    AppPrefs, FeedDurationFilter, LibraryTab, NavPage, TrackSortMode,
};
use crate::{UiWakeSlot, wake_ui};
use rc_audio::AudioEngine;
use rc_core::{
    ArtistPage, FeedItem, FileOperationReport, HomeShelf, LocalPlaylist, OfflineTrackEntry, Paged,
    Playlist, PlaylistImportReport, ResolvedEntity, SearchResults, SocialKind, SocialOverview,
    SoundCloudApi, Track, TrackComment, TrackLyrics, UserProfile,
};
use rc_net::{DiagnosticReport, PersistedStrategyEntry, QuickSelftestResult};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use tokio::runtime::Handle;

const CHALLENGE_ERR_SENTINEL: &str = "__SC_CHALLENGE__";

#[derive(Debug, Clone)]
pub enum AuthPhase {
    CheckingSaved,
    Required { error: Option<String> },
    SigningIn,
    Authenticated(UserProfile),
}

#[derive(Debug, Clone)]
pub struct CoreNavSnapshot {
    pub page: NavPage,
    pub library_tab: LibraryTab,
    pub track_detail: Option<Arc<Track>>,
    pub artist: Option<Arc<ArtistPage>>,
    pub artist_id: Option<u64>,
    pub playlist: Option<Arc<Playlist>>,
    pub playlist_id: Option<u64>,
    pub playlist_urn: Option<String>,
}

#[derive(Debug, Clone)]
pub struct CoreToast {
    pub text: String,
    pub created: Instant,
}

struct CoreTx<T> {
    tx: std::sync::mpsc::Sender<T>,
    wake: UiWakeSlot,
    pending: Arc<AtomicUsize>,
}

impl<T> Clone for CoreTx<T> {
    fn clone(&self) -> Self {
        Self {
            tx: self.tx.clone(),
            wake: self.wake.clone(),
            pending: self.pending.clone(),
        }
    }
}

impl<T> CoreTx<T> {
    fn send(&self, msg: T) {
        if self.tx.send(msg).is_ok() {
            self.pending.fetch_add(1, Ordering::Relaxed);
            wake_ui(&self.wake);
        }
    }
}

enum CoreMsg {
    BrowserLoginStage(u64, rc_core::LoginStage),
    SessionVerified(u64, Result<UserProfile, rc_core::SessionVerifyError>),
    LoginResult(u64, u64, Result<UserProfile, String>),
    BrowserLaunchFailed,
    HomeLoaded(Result<Vec<HomeShelf>, String>),
    StreamLoaded(bool, Result<Paged<FeedItem>, String>),
    LikesLoaded(bool, Result<Paged<Track>, String>),
    LikeIdsHydrated(u64, HashSet<u64>, bool),
    PlaylistsLoaded(Result<Vec<Playlist>, String>),
    HistoryLoaded(Result<Vec<Track>, String>),
    SearchLoaded(String, Result<SearchResults, String>),
    LiveSearchLoaded(u64, String, Result<SearchResults, String>),
    ResolvedUrlLoaded(Result<ResolvedEntity, String>),
    ArtistLoaded(u64, Result<ArtistPage, String>),
    PlaylistFullLoaded(u64, Result<Playlist, String>),
    SocialUpdated(u64, SocialKind, u64, bool, Option<(usize, Track)>, Result<(), String>),
    LocalTracksLoaded(u64, Vec<Track>, bool),
    OfflineListLoaded(Vec<OfflineTrackEntry>),
    PlaylistMutated(Result<Playlist, String>, String),
    PlaylistDeleted(u64, Result<(), String>),
    CommentPosted(u64, Result<TrackComment, String>),
    SocialLoaded(Result<SocialOverview, String>),
    FriendActivityLoaded(u64, Result<Vec<Track>, String>),
    ReelsLoaded(bool, Result<Vec<Track>, String>),
    WaveformLoaded(u64, Option<Vec<f32>>),
    CommentsLoaded(u64, Option<Vec<TrackComment>>),
    LyricsLoaded(u64, u64, TrackLyrics),
    DiagnosticsDone(DiagnosticReport),
    SelftestDone(QuickSelftestResult),
    PlaylistImported(Result<PlaylistImportReport, String>),
    ImportCandidates(usize, Result<Vec<Track>, String>),
    NetConfigSaved {
        cfg: rc_net::NetConfig,
        result: Result<(), String>,
        success_toast: Option<String>,
        probe_after: bool,
    },
    NetDraftProbeDone(Result<String, String>),
    MediaCacheCleared(FileOperationReport),
    Toast(String),
}

/// UI-agnostic shared application controller for Rustsound (used by GPUI and testable headlessly).
/// Separates session-scoped messages (`inbox`) from app-global messages (`global_inbox`) so logging
/// out mid-config-save or mid-cache-clear never freezes UI flags.
pub struct CoreHub {
    pub rt: Handle,
    pub api: Arc<SoundCloudApi>,
    wake_slot: UiWakeSlot,
    inbox: CoreTx<CoreMsg>,
    inbox_rx: std::sync::mpsc::Receiver<CoreMsg>,
    inbox_pending: Arc<AtomicUsize>,
    global_inbox: CoreTx<CoreMsg>,
    global_inbox_rx: std::sync::mpsc::Receiver<CoreMsg>,
    global_inbox_pending: Arc<AtomicUsize>,

    // Auth domain
    pub auth: AuthPhase,
    pub browser_signin_opened: bool,
    pub browser_login_stage: Option<rc_core::LoginStage>,
    pub token_input: String,
    pub show_login_net_panel: bool,
    pub show_auth_diagnostics: bool,
    login_task: Option<tokio::task::AbortHandle>,
    login_attempt_id: u64,
    session_unauthorized_attempts: u8,
    pub pending_session_reverify_at: Option<Instant>,
    pub session_reverify_attempts: u32,

    // Navigation domain
    pub page: NavPage,
    pub library_tab: LibraryTab,
    pub nav_back: Vec<CoreNavSnapshot>,
    pub nav_forward: Vec<CoreNavSnapshot>,
    navigation_epoch: u64,
    pub current_track_detail: Option<Arc<Track>>,
    pub current_artist: Option<Arc<ArtistPage>>,
    current_artist_id: Option<u64>,
    pub current_playlist: Option<Arc<Playlist>>,
    current_playlist_target: Option<(u64, Option<String>)>,

    // Network & Diagnostics domain
    pub net_draft: NetConfigDraft,
    pub net_config_saving: bool,
    pub net_config_error: Option<String>,
    pub diag_report: Option<DiagnosticReport>,
    pub diag_running: bool,
    pub selftest_status: Option<String>,
    pub selftest_running: bool,

    // Library & Playlists domain
    pub home_shelves: Vec<HomeShelf>,
    pub home_error: Option<String>,
    pub stream_items: Vec<FeedItem>,
    pub stream_next_href: Option<String>,
    pub likes: Vec<Track>,
    likes_revision: u64,
    likes_filter_cache: Option<(u64, String, TrackSortMode, Arc<Vec<Track>>)>,
    pub likes_next_href: Option<String>,
    pub liked_ids: HashSet<u64>,
    pub followed_ids: HashSet<u64>,
    pub reposted_ids: HashSet<u64>,
    social_pending: HashSet<(SocialKind, u64)>,
    pub last_failed_like: Option<(Track, bool)>,
    pub playlists: Vec<Playlist>,
    pub playlist_create_pending: bool,
    pub add_to_playlist_track: Option<Track>,
    pub new_playlist_title: String,
    pub new_playlist_public: bool,
    pub local_playlists: Vec<LocalPlaylist>,
    pub local_playlists_corrupt_error: Option<String>,
    pub history: Vec<Track>,
    history_arc: Arc<Vec<Track>>,
    pub offline: Vec<OfflineTrackEntry>,
    offline_queue_arc: Arc<Vec<Track>>,
    pub local_tracks: Vec<Track>,
    local_tracks_arc: Arc<Vec<Track>>,
    local_scan: u64,

    // Filters & Search domain
    pub feed_hide_reposts: bool,
    pub feed_dur_filter: FeedDurationFilter,
    pub likes_filter_query: String,
    pub likes_sort: TrackSortMode,
    pub playlist_filter_query: String,
    pub search_query: String,
    pub search_results: SearchResults,
    pub live_search_results: SearchResults,
    pub live_search_loading: bool,
    live_search_seq: u64,
    pub recent_searches: Vec<String>,

    // Social, Reels, Waveforms, Comments, Lyrics domain
    pub social: SocialOverview,
    pub selected_friend: Option<UserProfile>,
    pub friend_activity: Vec<Track>,
    pub reels_tracks: Vec<Track>,
    pub reels_index: usize,
    pub waveforms: HashMap<u64, Vec<f32>>,
    waveforms_pending: HashSet<u64>,
    pub comments: HashMap<u64, Vec<TrackComment>>,
    comments_pending: HashSet<u64>,
    pub comment_draft: String,
    pub lyrics_track_id: u64,
    pub current_lyrics: Option<TrackLyrics>,
    pub lyrics_loading: bool,
    lyrics_fetch_id: u64,

    // Import domain
    pub import_playlist_url: String,
    pub import_running: bool,
    pub import_error: Option<String>,
    pub import_review: Option<PlaylistImportReport>,
    pub import_name: String,
    pub import_lookup: Option<usize>,
    import_retry_queue: Vec<(usize, String)>,

    // Loading flags & Prefs & Toasts
    pub loading_home: bool,
    pub loading_stream: bool,
    pub loading_likes: bool,
    loading_like_ids: bool,
    pub loading_playlists: bool,
    pub loading_history: bool,
    pub loading_search: bool,
    pub loading_artist: bool,
    pub loading_playlist_detail: bool,
    pub loading_social: bool,
    pub loading_friend_activity: bool,
    pub loading_reels: bool,
    pub prefs: AppPrefs,
    pub toasts: Vec<CoreToast>,
    last_audio_toast: Option<(String, Instant)>,
}

impl CoreHub {
    pub fn new(rt: Handle, api: Arc<SoundCloudApi>, wake_slot: UiWakeSlot) -> Self {
        let liked_ids = api.account_social_ids(SocialKind::Like);
        let followed_ids = api.account_social_ids(SocialKind::Follow);
        let reposted_ids = api.account_social_ids(SocialKind::Repost);
        let offline = api.storage().list_offline_tracks();
        let offline_queue_arc = Arc::new(offline.iter().map(|e| e.track.clone()).collect::<Vec<_>>());
        let (local_playlists, local_playlists_corrupt_error) =
            match api.storage().load_local_playlists_checked() {
                Ok(list) => (list, None),
                Err(err) => (Vec::new(), Some(err.to_string())),
            };
        let net_draft = NetConfigDraft::from_config(&api.net().config());
        let recent_searches = api.storage().get_search_history(8);
        let mut prefs: AppPrefs = api.storage().get_json("app_prefs_v1").unwrap_or_default();
        prefs.autostart_windows = crate::win_sys::is_windows_autostart_enabled();

        let quota_bytes = (prefs.cache_quota_mb.max(100) as u64).saturating_mul(1024 * 1024);
        let st_quota = api.storage();
        rt.spawn_blocking(move || {
            let _ = st_quota.enforce_cache_quota(quota_bytes);
        });

        if let Some(saved_routes) = api
            .storage()
            .get_json::<Vec<PersistedStrategyEntry>>("net_strategy_cache_v1")
        {
            api.net().import_strategy_cache(&saved_routes);
        }

        let (tx, inbox_rx) = std::sync::mpsc::channel();
        let inbox_pending = Arc::new(AtomicUsize::new(0));
        let inbox = CoreTx {
            tx,
            wake: wake_slot.clone(),
            pending: inbox_pending.clone(),
        };
        let (gtx, global_inbox_rx) = std::sync::mpsc::channel();
        let global_inbox_pending = Arc::new(AtomicUsize::new(0));
        let global_inbox = CoreTx {
            tx: gtx,
            wake: wake_slot.clone(),
            pending: global_inbox_pending.clone(),
        };

        let initial_auth = if let Some(prof) = api.current_profile() {
            AuthPhase::Authenticated(prof)
        } else if api.has_token() {
            AuthPhase::CheckingSaved
        } else {
            AuthPhase::Required { error: None }
        };

        let mut hub = Self {
            rt,
            api,
            wake_slot,
            inbox,
            inbox_rx,
            inbox_pending,
            global_inbox,
            global_inbox_rx,
            global_inbox_pending,
            auth: initial_auth,
            browser_signin_opened: false,
            browser_login_stage: None,
            token_input: String::new(),
            show_login_net_panel: false,
            show_auth_diagnostics: false,
            login_task: None,
            login_attempt_id: 0,
            session_unauthorized_attempts: 0,
            pending_session_reverify_at: None,
            session_reverify_attempts: 0,
            page: NavPage::Home,
            library_tab: LibraryTab::Likes,
            nav_back: Vec::new(),
            nav_forward: Vec::new(),
            navigation_epoch: 0,
            current_track_detail: None,
            current_artist: None,
            current_artist_id: None,
            current_playlist: None,
            current_playlist_target: None,
            net_draft,
            net_config_saving: false,
            net_config_error: None,
            diag_report: None,
            diag_running: false,
            selftest_status: None,
            selftest_running: false,
            home_shelves: Vec::new(),
            home_error: None,
            stream_items: Vec::new(),
            stream_next_href: None,
            likes: Vec::new(),
            likes_revision: 1,
            likes_filter_cache: None,
            likes_next_href: None,
            liked_ids,
            followed_ids,
            reposted_ids,
            social_pending: HashSet::new(),
            last_failed_like: None,
            playlists: Vec::new(),
            playlist_create_pending: false,
            add_to_playlist_track: None,
            new_playlist_title: String::new(),
            new_playlist_public: false,
            local_playlists,
            local_playlists_corrupt_error,
            history: Vec::new(),
            history_arc: Arc::new(Vec::new()),
            offline,
            offline_queue_arc,
            local_tracks: Vec::new(),
            local_tracks_arc: Arc::new(Vec::new()),
            local_scan: 0,
            feed_hide_reposts: false,
            feed_dur_filter: FeedDurationFilter::All,
            likes_filter_query: String::new(),
            likes_sort: TrackSortMode::Newest,
            playlist_filter_query: String::new(),
            search_query: String::new(),
            search_results: SearchResults::default(),
            live_search_results: SearchResults::default(),
            live_search_loading: false,
            live_search_seq: 0,
            recent_searches,
            social: SocialOverview::default(),
            selected_friend: None,
            friend_activity: Vec::new(),
            reels_tracks: Vec::new(),
            reels_index: 0,
            waveforms: HashMap::new(),
            waveforms_pending: HashSet::new(),
            comments: HashMap::new(),
            comments_pending: HashSet::new(),
            comment_draft: String::new(),
            lyrics_track_id: 0,
            current_lyrics: None,
            lyrics_loading: false,
            lyrics_fetch_id: 0,
            import_playlist_url: String::new(),
            import_running: false,
            import_error: None,
            import_review: None,
            import_name: "Импорт музыки".to_string(),
            import_lookup: None,
            import_retry_queue: Vec::new(),
            loading_home: false,
            loading_stream: false,
            loading_likes: false,
            loading_like_ids: false,
            loading_playlists: false,
            loading_history: false,
            loading_search: false,
            loading_artist: false,
            loading_playlist_detail: false,
            loading_social: false,
            loading_friend_activity: false,
            loading_reels: false,
            prefs,
            toasts: Vec::new(),
            last_audio_toast: None,
        };

        let net = hub.api.net();
        hub.rt.spawn(async move {
            let _ = net.probe_connectivity().await;
        });

        hub.rescan_local_tracks();
        if hub.api.has_token() {
            hub.verify_saved_session();
            hub.refresh_initial_library();
        }
        hub
    }

    pub fn pending_inbox_depth(&self) -> usize {
        self.inbox_pending.load(Ordering::Relaxed)
            + self.global_inbox_pending.load(Ordering::Relaxed)
    }

    pub fn push_toast(&mut self, msg: impl Into<String>) {
        self.toasts.push(CoreToast {
            text: msg.into(),
            created: Instant::now(),
        });
        if self.toasts.len() > 5 {
            self.toasts.remove(0);
        }
        wake_ui(&self.wake_slot);
    }

    pub fn push_dedup_audio_toast(&mut self, msg: impl Into<String>) {
        let msg = msg.into();
        let now = Instant::now();
        if let Some((ref prev, at)) = self.last_audio_toast
            && *prev == msg
            && now.duration_since(at) < Duration::from_secs(10)
        {
            return;
        }
        self.last_audio_toast = Some((msg.clone(), now));
        self.push_toast(msg);
    }

    pub fn save_prefs(&self) {
        let storage = self.api.storage();
        let prefs = self.prefs.clone();
        self.rt.spawn_blocking(move || {
            let _ = storage.set_json("app_prefs_v1", &prefs);
        });
    }

    /// Drains pending messages within a strict 2ms / 64-message UI frame budget.
    /// Returns `true` if more messages remain queued for the next frame.
    pub fn poll(&mut self) -> bool {
        let start = Instant::now();
        let mut processed = 0usize;
        const MAX_MSGS: usize = 64;
        const BUDGET: Duration = Duration::from_millis(2);

        self.toasts.retain(|t| t.created.elapsed() < Duration::from_secs(4));

        if let Some(due) = self.pending_session_reverify_at
            && Instant::now() >= due
            && !matches!(self.auth, AuthPhase::SigningIn)
        {
            self.pending_session_reverify_at = None;
            if self.api.has_token() {
                self.verify_saved_session();
            }
        }

        let mut more = false;
        while processed < MAX_MSGS && start.elapsed() < BUDGET {
            if let Ok(msg) = self.global_inbox_rx.try_recv() {
                let _ = self
                    .global_inbox_pending
                    .try_update(Ordering::Relaxed, Ordering::Relaxed, |v| {
                        Some(v.saturating_sub(1))
                    });
                self.handle_msg(msg);
                processed += 1;
                continue;
            }
            if let Ok(msg) = self.inbox_rx.try_recv() {
                let _ = self
                    .inbox_pending
                    .try_update(Ordering::Relaxed, Ordering::Relaxed, |v| {
                        Some(v.saturating_sub(1))
                    });
                self.handle_msg(msg);
                processed += 1;
                continue;
            }
            break;
        }
        if processed >= MAX_MSGS || start.elapsed() >= BUDGET {
            more = self.pending_inbox_depth() > 0;
        }
        more
    }

    fn handle_msg(&mut self, msg: CoreMsg) {
        match msg {
            CoreMsg::SessionVerified(gen_id, _)
                if gen_id != self.api.session_generation()
                    || matches!(self.auth, AuthPhase::SigningIn) => {}
            CoreMsg::SessionVerified(_, Ok(prof)) => {
                self.pending_session_reverify_at = Some(
                    Instant::now()
                        + Duration::from_secs(600),
                );
                self.session_reverify_attempts = 0;
                self.session_unauthorized_attempts = 0;
                let need_load = self.home_shelves.is_empty();
                self.auth = AuthPhase::Authenticated(prof);
                self.refresh_account_ids();
                self.load_like_ids();
                if need_load {
                    self.refresh_initial_library();
                }
            }
            CoreMsg::SessionVerified(_, Err(rc_core::SessionVerifyError::MissingToken)) => {
                self.pending_session_reverify_at = None;
                self.auth = AuthPhase::Required { error: None };
            }
            CoreMsg::SessionVerified(_, Err(rc_core::SessionVerifyError::Unauthorized(e))) => {
                self.session_unauthorized_attempts =
                    self.session_unauthorized_attempts.saturating_add(1);
                if self.session_unauthorized_attempts < 2 && self.api.has_token() {
                    self.pending_session_reverify_at = Some(Instant::now() + Duration::from_secs(15));
                } else {
                    self.auth = AuthPhase::Required {
                        error: Some(format!("SoundCloud отклонил сессию ({e}).")),
                    };
                }
            }
            CoreMsg::SessionVerified(_, Err(rc_core::SessionVerifyError::Transient(_))) => {
                self.session_unauthorized_attempts = 0;
                if self.api.has_token() {
                    let delay = match self.session_reverify_attempts {
                        0 => 5,
                        1 => 15,
                        2 => 30,
                        _ => 60,
                    };
                    self.session_reverify_attempts = self.session_reverify_attempts.saturating_add(1);
                    self.pending_session_reverify_at = Some(Instant::now() + Duration::from_secs(delay));
                }
            }
            CoreMsg::BrowserLaunchFailed => {
                self.browser_signin_opened = false;
                self.browser_login_stage = None;
                if matches!(self.auth, AuthPhase::Required { .. }) {
                    self.auth = AuthPhase::Required {
                        error: Some("Не удалось открыть браузер.".into()),
                    };
                }
            }
            CoreMsg::BrowserLoginStage(attempt, stage) => {
                if attempt == self.login_attempt_id && matches!(self.auth, AuthPhase::SigningIn) {
                    self.browser_login_stage = Some(stage);
                }
            }
            CoreMsg::LoginResult(attempt, gen_id, _)
                if attempt != self.login_attempt_id
                    || gen_id != self.api.session_generation()
                    || !matches!(self.auth, AuthPhase::SigningIn) => {}
            CoreMsg::LoginResult(_, _, Ok(prof)) => {
                self.login_task = None;
                self.browser_login_stage = None;
                self.browser_signin_opened = false;
                self.token_input.clear();
                self.show_login_net_panel = false;
                self.push_toast(format!("Вход выполнен: {}", prof.display_name()));
                self.auth = AuthPhase::Authenticated(prof);
                self.refresh_account_ids();
                self.refresh_initial_library();
            }
            CoreMsg::LoginResult(_, _, Err(e)) => {
                self.login_task = None;
                self.browser_login_stage = None;
                self.browser_signin_opened = false;
                self.auth = AuthPhase::Required { error: Some(e) };
            }
            CoreMsg::HomeLoaded(res) => {
                self.loading_home = false;
                match res {
                    Ok(shelves) => {
                        self.home_error = None;
                        self.home_shelves = shelves;
                    }
                    Err(e) => {
                        self.home_error = Some(e.clone());
                        self.push_toast(format!("Ошибка загрузки Home: {e}"));
                    }
                }
            }
            CoreMsg::StreamLoaded(append, res) => {
                self.loading_stream = false;
                if let Ok(paged) = res {
                    self.stream_next_href = paged.next_href;
                    if append {
                        let existing: HashSet<u64> =
                            self.stream_items.iter().map(|i| i.track.id).collect();
                        for item in paged.items {
                            if !existing.contains(&item.track.id) {
                                self.stream_items.push(item);
                            }
                        }
                    } else {
                        self.stream_items = paged.items;
                    }
                }
            }
            CoreMsg::LikesLoaded(append, res) => {
                self.loading_likes = false;
                match res {
                    Ok(paged) => {
                        // A partial page cannot disprove a like. Only reconcile a complete result.
                        self.likes_next_href = paged.next_href;
                        if !append && self.likes_next_href.is_none() {
                            let fresh: HashSet<u64> = paged.items.iter().map(|t| t.id).collect();
                            for old in &self.likes {
                                if !fresh.contains(&old.id) {
                                    self.liked_ids.remove(&old.id);
                                }
                            }
                        }
                        for t in &paged.items {
                            self.liked_ids.insert(t.id);
                        }
                        if append {
                            let mut existing: HashSet<u64> = self.likes.iter().map(|t| t.id).collect();
                            for t in paged.items {
                                if existing.insert(t.id) {
                                    self.likes.push(t);
                                }
                            }
                        } else {
                            self.likes = paged.items;
                        }
                        self.likes_revision = self.likes_revision.wrapping_add(1);
                    }
                    Err(err) => self.push_toast(format!("Не удалось загрузить лайки: {err}")),
                }
            }
            CoreMsg::LikeIdsHydrated(account_id, ids, complete) => {
                self.loading_like_ids = false;
                if self.api.current_profile().map(|p| p.id) != Some(account_id) {
                    return;
                }
                if complete {
                    self.liked_ids.retain(|id| {
                        ids.contains(id) || self.social_pending.contains(&(SocialKind::Like, *id))
                    });
                }
                self.liked_ids.extend(ids.iter().copied());
                let storage = self.api.storage();
                let snapshot: Vec<u64> = self.liked_ids.iter().copied().collect();
                self.rt.spawn_blocking(move || {
                    let _ = if complete {
                        storage.replace_social_ids(account_id, SocialKind::Like, &snapshot)
                    } else {
                        storage.merge_social_ids(account_id, SocialKind::Like, &snapshot)
                    };
                });
            }
            CoreMsg::PlaylistsLoaded(res) => {
                self.loading_playlists = false;
                match res {
                    Ok(pls) => self.playlists = pls,
                    Err(err) => self.push_toast(format!("Не удалось загрузить плейлисты: {err}")),
                }
            }
            CoreMsg::HistoryLoaded(res) => {
                self.loading_history = false;
                if let Ok(h) = res {
                    self.history = h.clone();
                    self.history_arc = Arc::new(h);
                }
            }
            CoreMsg::SearchLoaded(q, res) => {
                if self.search_query.trim() == q {
                    self.loading_search = false;
                    match res {
                        Ok(sr) => self.search_results = sr,
                        Err(e) => self.push_toast(format!("Ошибка поиска: {e}")),
                    }
                }
            }
            CoreMsg::LiveSearchLoaded(seq, q, res) => {
                if seq == self.live_search_seq || self.search_query.trim() == q {
                    self.live_search_loading = false;
                    if let Ok(sr) = res {
                        self.live_search_results = sr;
                    }
                }
            }
            CoreMsg::ResolvedUrlLoaded(res) => {
                self.loading_search = false;
                match res {
                    Ok(ResolvedEntity::Track(t)) => self.open_track_hero(t),
                    Ok(ResolvedEntity::Playlist(pl)) => {
                        self.push_nav_snapshot();
                        self.current_playlist_target = Some((pl.id, pl.urn.clone()));
                        self.current_playlist = Some(Arc::new(pl));
                        self.page = NavPage::PlaylistDetail;
                    }
                    Ok(ResolvedEntity::User(u)) => self.open_artist(u.id),
                    Err(e) => self.push_toast(format!("Не удалось открыть ссылку: {e}")),
                }
            }
            CoreMsg::ArtistLoaded(epoch, res) => {
                if self.page == NavPage::Artist && epoch == self.navigation_epoch {
                    self.loading_artist = false;
                    match res {
                        Ok(ap) => {
                            self.current_artist_id = Some(ap.profile.id);
                            self.current_artist = Some(Arc::new(ap));
                        }
                        Err(e) => self.push_toast(format!("Не удалось открыть артиста: {e}")),
                    }
                }
            }
            CoreMsg::PlaylistFullLoaded(epoch, res) => {
                if self.page == NavPage::PlaylistDetail && epoch == self.navigation_epoch {
                    self.loading_playlist_detail = false;
                    match res {
                        Ok(pl) => {
                            self.current_playlist_target = Some((pl.id, pl.urn.clone()));
                            self.current_playlist = Some(Arc::new(pl));
                        }
                        Err(e) => self.push_toast(format!("Ошибка загрузки плейлиста: {e}")),
                    }
                }
            }
            CoreMsg::SocialUpdated(account_id, kind, id, desired, removed, result) => {
                if self.api.current_profile().map(|p| p.id) != Some(account_id) {
                    return;
                }
                self.social_pending.remove(&(kind, id));
                match result {
                    Ok(()) => {
                        if kind == SocialKind::Like
                            && self.last_failed_like.as_ref().is_some_and(|(t, _)| t.id == id)
                        {
                            self.last_failed_like = None;
                        }
                    }
                    Err(error) => {
                        self.set_social_ui(kind, id, !desired);
                        if kind == SocialKind::Like {
                            let retry_t = if let Some((idx, track)) = removed {
                                let c = track.clone();
                                if !self.likes.iter().any(|t| t.id == id) {
                                    self.likes.insert(idx.min(self.likes.len()), track);
                                }
                                Some(c)
                            } else {
                                let found = self.likes.iter().find(|t| t.id == id).cloned();
                                if desired {
                                    self.likes.retain(|t| t.id != id);
                                }
                                found
                            };
                            if let Some(tr) = retry_t {
                                self.last_failed_like = Some((tr, desired));
                            }
                            self.likes_revision = self.likes_revision.wrapping_add(1);
                        }
                        if error != CHALLENGE_ERR_SENTINEL {
                            self.push_toast(error);
                        }
                    }
                }
            }
            CoreMsg::LocalTracksLoaded(id, tracks, notify) => {
                if id == self.local_scan {
                    let count = tracks.len();
                    self.local_tracks = tracks.clone();
                    self.local_tracks_arc = Arc::new(tracks);
                    if notify {
                        self.push_toast(format!("Найдено локальных треков: {count}"));
                    }
                }
            }
            CoreMsg::OfflineListLoaded(entries) => {
                self.offline_queue_arc = Arc::new(entries.iter().map(|e| e.track.clone()).collect());
                self.offline = entries;
            }
            CoreMsg::PlaylistMutated(res, ok_msg) => {
                self.playlist_create_pending = false;
                match res {
                    Ok(pl) => {
                        self.push_toast(ok_msg);
                        self.add_to_playlist_track = None;
                        self.new_playlist_title.clear();
                        if self.current_playlist.as_ref().is_some_and(|p| p.id == pl.id) {
                            self.open_playlist_ref(&pl);
                        }
                        self.load_playlists();
                    }
                    Err(e) if e == CHALLENGE_ERR_SENTINEL => {}
                    Err(e) => self.push_toast(format!("Ошибка плейлиста: {e}")),
                }
            }
            CoreMsg::PlaylistDeleted(pid, res) => match res {
                Ok(()) => {
                    self.playlists.retain(|p| p.id != pid);
                    if self.current_playlist.as_ref().is_some_and(|p| p.id == pid) {
                        self.current_playlist = None;
                        self.page = NavPage::Library;
                    }
                    self.push_toast(loc("Playlist deleted", "Плейлист удалён"));
                }
                Err(e) => self.push_toast(format!("Ошибка удаления: {e}")),
            },
            CoreMsg::CommentPosted(tid, res) => match res {
                Ok(c) => {
                    let list = self.comments.entry(tid).or_default();
                    list.push(c);
                    list.sort_by_key(|x| x.timestamp_ms);
                    self.push_toast(loc("Comment posted!", "Комментарий опубликован!"));
                }
                Err(e) => self.push_toast(format!("Ошибка комментария: {e}")),
            },
            CoreMsg::SocialLoaded(res) => {
                self.loading_social = false;
                if let Ok(soc) = res {
                    for u in &soc.followings {
                        self.followed_ids.insert(u.id);
                    }
                    self.social = soc;
                }
            }
            CoreMsg::FriendActivityLoaded(uid, res) => {
                if self.selected_friend.as_ref().is_some_and(|u| u.id == uid) {
                    self.loading_friend_activity = false;
                    if let Ok(tracks) = res {
                        self.friend_activity = tracks;
                    }
                }
            }
            CoreMsg::ReelsLoaded(append, res) => {
                self.loading_reels = false;
                if let Ok(tracks) = res {
                    if append {
                        let existing: HashSet<u64> = self.reels_tracks.iter().map(|t| t.id).collect();
                        for t in tracks {
                            if !existing.contains(&t.id) {
                                self.reels_tracks.push(t);
                            }
                        }
                    } else {
                        self.reels_tracks = tracks;
                        self.reels_index = 0;
                    }
                }
            }
            CoreMsg::WaveformLoaded(id, peaks) => {
                self.waveforms_pending.remove(&id);
                if let Some(p) = peaks {
                    self.waveforms.insert(id, p);
                }
            }
            CoreMsg::CommentsLoaded(id, list) => {
                self.comments_pending.remove(&id);
                if let Some(c) = list {
                    self.comments.insert(id, c);
                }
            }
            CoreMsg::LyricsLoaded(tid, req, lyrics) => {
                if tid == self.lyrics_track_id && req == self.lyrics_fetch_id {
                    self.lyrics_loading = false;
                    self.current_lyrics = Some(lyrics);
                }
            }
            CoreMsg::DiagnosticsDone(rep) => {
                self.diag_running = false;
                let cache = self.api.net().export_strategy_cache();
                let st = self.api.storage();
                self.rt.spawn_blocking(move || {
                    let _ = st.set_json("net_strategy_cache_v1", &cache);
                });
                self.diag_report = Some(rep);
            }
            CoreMsg::SelftestDone(res) => {
                self.selftest_running = false;
                self.selftest_status = Some(res.message.clone());
                self.push_toast(format!("Анти-блок: {}", res.message));
            }
            CoreMsg::PlaylistImported(res) => {
                self.import_running = false;
                match res {
                    Ok(report) => {
                        self.import_error = None;
                        self.import_name = format!("Импорт · {}", report.platform.title());
                        self.import_review = Some(report);
                    }
                    Err(e) => self.import_error = Some(e),
                }
            }
            CoreMsg::ImportCandidates(idx, res) => {
                self.import_lookup = None;
                match res {
                    Ok(cands) => {
                        if let Some(row) = self
                            .import_review
                            .as_mut()
                            .and_then(|r| r.rows.get_mut(idx))
                        {
                            row.selected = if cands.len() == 1 { Some(cands[0].id) } else { None };
                            row.candidates = cands;
                            row.lookup_failed = false;
                        }
                    }
                    Err(e) => {
                        if let Some(row) = self
                            .import_review
                            .as_mut()
                            .and_then(|r| r.rows.get_mut(idx))
                        {
                            row.lookup_failed = true;
                        }
                        self.push_toast(e);
                    }
                }
                if let Some((next_idx, next_q)) = self.import_retry_queue.pop() {
                    self.lookup_import_row(next_idx, next_q);
                }
            }
            CoreMsg::NetConfigSaved {
                cfg,
                result,
                success_toast,
                probe_after,
            } => {
                self.net_config_saving = false;
                match result {
                    Ok(()) => {
                        self.net_config_error = None;
                        self.net_draft.on_save_result(Ok(&cfg));
                        if let Some(msg) = success_toast {
                            self.push_toast(msg);
                        }
                        if probe_after {
                            let net = self.api.net();
                            self.rt.spawn(async move {
                                let _ = net.probe_connectivity().await;
                            });
                        }
                    }
                    Err(err) => {
                        let msg = format!("Не удалось сохранить настройки сети: {err}");
                        self.net_config_error = Some(msg.clone());
                        self.net_draft.on_save_result(Err(&msg));
                        self.push_toast(msg);
                    }
                }
            }
            CoreMsg::NetDraftProbeDone(res) => {
                self.net_draft.probe_testing = false;
                self.net_draft.probe_result = Some(res);
            }
            CoreMsg::MediaCacheCleared(report) => {
                let mb = report.freed_bytes as f64 / (1024.0 * 1024.0);
                if report.is_complete() {
                    self.push_toast(format!(
                        "Кэш очищен: удалено {} файлов ({mb:.1} MB)",
                        report.deleted_files
                    ));
                } else {
                    self.push_toast(format!(
                        "Кэш очищен частично: удалено {} ({mb:.1} MB), пропущено {}",
                        report.deleted_files, report.skipped_files
                    ));
                }
            }
            CoreMsg::Toast(t) => self.push_toast(t),
        }
    }

    // ---- Auth Domain ----
    pub fn verify_saved_session(&mut self) {
        let api = self.api.clone();
        let inbox = self.inbox.clone();
        self.rt.spawn(async move {
            let gen_id = api.session_generation();
            let res = match tokio::time::timeout(
                Duration::from_secs(45),
                api.verify_saved_session_status(),
            )
            .await
            {
                Ok(r) => r,
                Err(_) => Err(rc_core::SessionVerifyError::Transient(
                    "Таймаут проверки сессии".into(),
                )),
            };
            if api.session_generation() == gen_id {
                inbox.send(CoreMsg::SessionVerified(gen_id, res));
            }
        });
    }

    pub fn retry_session_check_now(&mut self) {
        if !self.api.has_token() {
            self.push_toast("Нет сохранённого ключа сессии.");
            return;
        }
        self.pending_session_reverify_at = None;
        self.session_unauthorized_attempts = 0;
        self.auth = AuthPhase::CheckingSaved;
        self.verify_saved_session();
    }

    pub fn start_browser_auto_login(&mut self) {
        if matches!(self.auth, AuthPhase::SigningIn | AuthPhase::CheckingSaved) {
            return;
        }
        self.login_attempt_id = self.login_attempt_id.wrapping_add(1);
        let attempt = self.login_attempt_id;
        self.browser_signin_opened = true;
        self.browser_login_stage = Some(rc_core::LoginStage::LaunchingBrowser(
            "браузер по умолчанию".to_string(),
        ));
        self.auth = AuthPhase::SigningIn;
        let api = self.api.clone();
        let inbox = self.inbox.clone();
        let st_inbox = self.inbox.clone();
        let gen_id = api.session_generation();
        let task = self.rt.spawn(async move {
            let result = api
                .login_via_browser_with_stage(None, None, move |stage| {
                    st_inbox.send(CoreMsg::BrowserLoginStage(attempt, stage));
                })
                .await
                .map_err(|e| format!("{e:#}"));
            let expected = if result.is_ok() { gen_id.wrapping_add(1) } else { gen_id };
            if api.session_generation() == expected {
                inbox.send(CoreMsg::LoginResult(attempt, expected, result));
            }
        });
        self.login_task = Some(task.abort_handle());
    }

    pub fn open_signin_page(&mut self) {
        if matches!(self.auth, AuthPhase::SigningIn | AuthPhase::CheckingSaved) {
            return;
        }
        self.browser_signin_opened = true;
        self.auth = AuthPhase::Required { error: None };
        let inbox = self.inbox.clone();
        self.rt.spawn_blocking(move || {
            if !rc_core::sc_auth::open_in_default_browser(rc_core::sc_auth::SOUNDCLOUD_SIGNIN_URL) {
                inbox.send(CoreMsg::BrowserLaunchFailed);
            }
        });
    }

    pub fn submit_manual_token(&mut self) {
        if matches!(self.auth, AuthPhase::SigningIn | AuthPhase::CheckingSaved) {
            return;
        }
        let raw = self.token_input.trim().to_string();
        if rc_core::parse_oauth_token_input(&raw).is_none() {
            self.auth = AuthPhase::Required {
                error: Some("Вставь корректный oauth_token SoundCloud".into()),
            };
            return;
        }
        self.login_attempt_id = self.login_attempt_id.wrapping_add(1);
        let attempt = self.login_attempt_id;
        self.token_input.clear();
        self.auth = AuthPhase::SigningIn;
        let api = self.api.clone();
        let inbox = self.inbox.clone();
        let gen_id = api.session_generation();
        let task = self.rt.spawn(async move {
            let res = match tokio::time::timeout(Duration::from_secs(120), api.login_with_token(&raw)).await {
                Ok(r) => r.map_err(|e| format!("{e:#}")),
                Err(_) => Err("Таймаут авторизации (120с)".into()),
            };
            let expected = if res.is_ok() { gen_id.wrapping_add(1) } else { gen_id };
            if api.session_generation() == expected {
                inbox.send(CoreMsg::LoginResult(attempt, expected, res));
            }
        });
        self.login_task = Some(task.abort_handle());
    }

    pub fn cancel_signin(&mut self) {
        self.login_attempt_id = self.login_attempt_id.wrapping_add(1);
        self.api.cancel_login();
        if let Some(t) = self.login_task.take() {
            t.abort();
        }
        self.browser_signin_opened = false;
        self.browser_login_stage = None;
        self.token_input.clear();
        self.auth = AuthPhase::Required { error: None };
    }

    pub fn logout(&mut self) {
        self.login_attempt_id = self.login_attempt_id.wrapping_add(1);
        if let Some(t) = self.login_task.take() {
            t.abort();
        }
        let error = self
            .api
            .logout()
            .err()
            .map(|_| "Не удалось удалить сессию из базы".to_string());
        let (tx, rx) = std::sync::mpsc::channel();
        self.inbox_pending = Arc::new(AtomicUsize::new(0));
        self.inbox = CoreTx {
            tx,
            wake: self.wake_slot.clone(),
            pending: self.inbox_pending.clone(),
        };
        self.inbox_rx = rx;
        self.home_shelves.clear();
        self.stream_items.clear();
        self.likes.clear();
        self.likes_revision = self.likes_revision.wrapping_add(1);
        self.likes_filter_cache = None;
        self.playlists.clear();
        self.playlist_create_pending = false;
        self.liked_ids.clear();
        self.followed_ids.clear();
        self.reposted_ids.clear();
        self.social_pending.clear();
        self.last_failed_like = None;
        self.loading_like_ids = false;
        self.nav_back.clear();
        self.nav_forward.clear();
        self.current_track_detail = None;
        self.current_artist = None;
        self.current_artist_id = None;
        self.current_playlist = None;
        self.current_playlist_target = None;
        self.live_search_loading = false;
        self.live_search_seq = self.live_search_seq.wrapping_add(1);
        self.page = NavPage::Home;
        self.auth = AuthPhase::Required { error };
    }

    // ---- Network Domain ----
    pub fn apply_net_draft(&mut self, toast: Option<&str>, probe_after: bool) -> bool {
        let base = self.api.net().config();
        match self.net_draft.build_validated_config(&base) {
            Ok(cfg) => self.save_net_config(cfg, toast, probe_after),
            Err(err) => {
                self.net_config_error = Some(err.clone());
                self.push_toast(err);
                false
            }
        }
    }

    pub fn save_net_config(
        &mut self,
        cfg: rc_net::NetConfig,
        toast: Option<&str>,
        probe_after: bool,
    ) -> bool {
        if self.net_config_saving {
            return false;
        }
        self.net_config_error = None;
        self.net_config_saving = true;
        let storage = self.api.storage();
        let net = self.api.net();
        let inbox = self.global_inbox.clone();
        let toast_owned = toast.map(str::to_owned);
        self.rt.spawn(async move {
            let cfg_db = cfg.clone();
            let res = tokio::task::spawn_blocking(move || {
                storage.set_json("net_config", &cfg_db)?;
                net.update_config(cfg_db);
                Ok::<(), anyhow::Error>(())
            })
            .await
            .map_err(|e| format!("Задача прервана: {e}"))
            .and_then(|r| r.map_err(|e| format!("{e:#}")));
            inbox.send(CoreMsg::NetConfigSaved {
                cfg,
                result: res,
                success_toast: toast_owned,
                probe_after,
            });
        });
        true
    }

    pub fn test_net_draft_connectivity(&mut self) {
        if self.net_draft.probe_testing {
            return;
        }
        let base = self.api.net().config();
        let cfg = match self.net_draft.build_validated_config(&base) {
            Ok(c) => c,
            Err(e) => {
                self.net_config_error = Some(e);
                return;
            }
        };
        self.net_draft.probe_testing = true;
        self.net_draft.probe_result = None;
        let inbox = self.global_inbox.clone();
        self.rt.spawn(async move {
            let client = rc_net::NetClient::new(cfg);
            let res = match tokio::time::timeout(Duration::from_secs(12), client.probe_connectivity()).await {
                Ok(Ok(ms)) => Ok(format!("Соединение работает ({ms} ms)")),
                Ok(Err(e)) => Err(format!("Проверка не пройдена: {e}")),
                Err(_) => Err("Таймаут проверки соединения (12с)".into()),
            };
            inbox.send(CoreMsg::NetDraftProbeDone(res));
        });
    }

    pub fn run_diagnostics(&mut self) {
        if self.diag_running {
            return;
        }
        self.diag_running = true;
        let net = self.api.net();
        let inbox = self.global_inbox.clone();
        self.rt.spawn(async move {
            let rep = net.run_connection_diagnostics().await;
            inbox.send(CoreMsg::DiagnosticsDone(rep));
        });
    }

    pub fn run_quick_selftest(&mut self) {
        if self.selftest_running {
            return;
        }
        self.selftest_running = true;
        let net = self.api.net();
        let inbox = self.global_inbox.clone();
        self.rt.spawn(async move {
            let res = rc_net::run_quick_selftest(&net, true).await;
            inbox.send(CoreMsg::SelftestDone(res));
        });
    }

    pub fn clear_media_cache_bg(&mut self) {
        let storage = self.api.storage();
        let inbox = self.global_inbox.clone();
        self.rt.spawn_blocking(move || {
            let rep = storage.clear_media_cache_report();
            inbox.send(CoreMsg::MediaCacheCleared(rep));
        });
    }

    // ---- Navigation Domain ----
    pub fn can_go_back(&self) -> bool {
        !self.nav_back.is_empty()
    }
    pub fn can_go_forward(&self) -> bool {
        !self.nav_forward.is_empty()
    }

    fn capture_nav(&self) -> CoreNavSnapshot {
        CoreNavSnapshot {
            page: self.page,
            library_tab: self.library_tab,
            track_detail: self.current_track_detail.clone(),
            artist: self.current_artist.clone(),
            artist_id: self.current_artist_id,
            playlist: self.current_playlist.clone(),
            playlist_id: self.current_playlist_target.as_ref().map(|(id, _)| *id),
            playlist_urn: self.current_playlist_target.as_ref().and_then(|(_, u)| u.clone()),
        }
    }

    pub fn push_nav_snapshot(&mut self) {
        self.navigation_epoch = self.navigation_epoch.wrapping_add(1);
        let snap = self.capture_nav();
        self.nav_back.push(snap);
        if self.nav_back.len() > 32 {
            self.nav_back.remove(0);
        }
        self.nav_forward.clear();
    }

    fn restore_nav(&mut self, snap: CoreNavSnapshot) {
        self.navigation_epoch = self.navigation_epoch.wrapping_add(1);
        self.page = snap.page;
        self.library_tab = snap.library_tab;
        self.current_track_detail = snap.track_detail;
        self.current_artist = snap.artist;
        self.current_artist_id = snap.artist_id;
        self.current_playlist = snap.playlist;
        self.current_playlist_target = snap.playlist_id.map(|id| (id, snap.playlist_urn));
        if self.page == NavPage::Artist && self.current_artist.is_none()
            && let Some(uid) = self.current_artist_id
        {
            self.fetch_artist_epoch(uid);
        }
        if self.page == NavPage::PlaylistDetail && self.current_playlist.is_none()
            && let Some((pid, ref urn)) = self.current_playlist_target.clone()
        {
            self.fetch_playlist_epoch(pid, urn.clone());
        }
    }

    pub fn go_back(&mut self) {
        if let Some(prev) = self.nav_back.pop() {
            let cur = self.capture_nav();
            self.nav_forward.push(cur);
            self.restore_nav(prev);
        }
    }

    pub fn go_forward(&mut self) {
        if let Some(next) = self.nav_forward.pop() {
            let cur = self.capture_nav();
            self.nav_back.push(cur);
            self.restore_nav(next);
        }
    }

    pub fn navigate_to(&mut self, page: NavPage) {
        if self.page != page {
            self.push_nav_snapshot();
            self.page = page;
        }
        match page {
            NavPage::Home if self.home_shelves.is_empty() => self.load_home(),
            NavPage::Feed if self.stream_items.is_empty() => self.load_stream(),
            NavPage::Library => {
                if self.likes.is_empty() {
                    self.load_likes();
                }
                if self.playlists.is_empty() {
                    self.load_playlists();
                }
                if self.history.is_empty() {
                    self.load_history();
                }
            }
            NavPage::Friends if self.social.followings.is_empty() => self.load_social(),
            NavPage::Reels if self.reels_tracks.is_empty() => self.load_reels(false),
            _ => {}
        }
    }

    pub fn open_track_hero(&mut self, track: Track) {
        let tid = track.id;
        self.request_waveform(&track);
        self.request_comments(tid);
        self.push_nav_snapshot();
        self.current_track_detail = Some(Arc::new(track));
        self.page = NavPage::TrackDetail;
    }

    fn fetch_artist_epoch(&mut self, user_id: u64) {
        self.loading_artist = true;
        let epoch = self.navigation_epoch;
        let api = self.api.clone();
        let inbox = self.inbox.clone();
        self.rt.spawn(async move {
            let res = api.get_artist_page(user_id).await.map_err(|e| e.to_string());
            inbox.send(CoreMsg::ArtistLoaded(epoch, res));
        });
    }

    pub fn open_artist(&mut self, user_id: u64) {
        if user_id == 0 {
            return;
        }
        self.push_nav_snapshot();
        self.page = NavPage::Artist;
        self.current_artist = None;
        self.current_artist_id = Some(user_id);
        self.fetch_artist_epoch(user_id);
    }

    fn fetch_playlist_epoch(&mut self, playlist_id: u64, urn: Option<String>) {
        self.loading_playlist_detail = true;
        let epoch = self.navigation_epoch;
        let api = self.api.clone();
        let inbox = self.inbox.clone();
        self.rt.spawn(async move {
            let res = api
                .get_playlist_full_ref(playlist_id, urn.as_deref())
                .await
                .map_err(|e| e.to_string());
            inbox.send(CoreMsg::PlaylistFullLoaded(epoch, res));
        });
    }

    pub fn open_playlist_ref(&mut self, pl: &Playlist) {
        if pl.id == 0 && pl.urn.as_deref().is_none_or(str::is_empty) {
            return;
        }
        self.push_nav_snapshot();
        self.page = NavPage::PlaylistDetail;
        self.current_playlist = None;
        self.current_playlist_target = Some((pl.id, pl.urn.clone()));
        self.fetch_playlist_epoch(pl.id, pl.urn.clone());
    }

    // ---- Library, Social, Search, Reels, Lyrics, Local & Offline ----
    fn refresh_account_ids(&mut self) {
        self.liked_ids = self.api.account_social_ids(SocialKind::Like);
        self.followed_ids = self.api.account_social_ids(SocialKind::Follow);
        self.reposted_ids = self.api.account_social_ids(SocialKind::Repost);
    }

    pub fn refresh_initial_library(&mut self) {
        self.load_home();
        self.load_stream();
        self.load_likes();
        self.load_like_ids();
        self.load_playlists();
    }

    pub fn load_like_ids(&mut self) {
        let Some(prof) = self.api.current_profile() else {
            return;
        };
        if self.loading_like_ids || prof.id == 0 {
            return;
        }
        self.loading_like_ids = true;
        let api = self.api.clone();
        let inbox = self.inbox.clone();
        let uid = prof.id;
        self.rt.spawn(async move {
            match api.get_my_track_like_ids(uid).await {
                Ok(Some((ids, complete))) => {
                    inbox.send(CoreMsg::LikeIdsHydrated(uid, ids, complete));
                }
                _ => {
                    inbox.send(CoreMsg::LikeIdsHydrated(uid, HashSet::new(), false));
                }
            }
        });
    }

    pub fn load_home(&mut self) {
        if self.loading_home {
            return;
        }
        self.loading_home = true;
        let api = self.api.clone();
        let inbox = self.inbox.clone();
        self.rt.spawn(async move {
            let res = api.get_home_shelves().await.map_err(|e| format!("{e:#}"));
            inbox.send(CoreMsg::HomeLoaded(res));
        });
    }

    pub fn load_stream(&mut self) {
        if self.loading_stream {
            return;
        }
        self.loading_stream = true;
        let api = self.api.clone();
        let inbox = self.inbox.clone();
        self.rt.spawn(async move {
            let res = api
                .get_stream_feed_page(40, None)
                .await
                .map_err(|e| e.to_string());
            inbox.send(CoreMsg::StreamLoaded(false, res));
        });
    }

    pub fn load_likes(&mut self) {
        let Some(prof) = self.api.current_profile() else {
            return;
        };
        if self.loading_likes || prof.id == 0 {
            return;
        }
        self.loading_likes = true;
        let api = self.api.clone();
        let inbox = self.inbox.clone();
        self.rt.spawn(async move {
            let res = api
                .get_user_likes_page(prof.id, 60, None)
                .await
                .map_err(|e| e.to_string());
            inbox.send(CoreMsg::LikesLoaded(false, res));
        });
    }

    pub fn load_playlists(&mut self) {
        if self.loading_playlists {
            return;
        }
        self.loading_playlists = true;
        let api = self.api.clone();
        let inbox = self.inbox.clone();
        self.rt.spawn(async move {
            let res = api.get_my_playlists(50).await.map_err(|e| e.to_string());
            inbox.send(CoreMsg::PlaylistsLoaded(res));
        });
    }

    pub fn load_history(&mut self) {
        if self.loading_history {
            return;
        }
        self.loading_history = true;
        let api = self.api.clone();
        let inbox = self.inbox.clone();
        self.rt.spawn(async move {
            let res = api.get_play_history(50).await.map_err(|e| e.to_string());
            inbox.send(CoreMsg::HistoryLoaded(res));
        });
    }

    pub fn load_social(&mut self) {
        let Some(prof) = self.api.current_profile() else {
            return;
        };
        if self.loading_social {
            return;
        }
        self.loading_social = true;
        let api = self.api.clone();
        let inbox = self.inbox.clone();
        self.rt.spawn(async move {
            let res = api
                .get_social_overview(prof.id)
                .await
                .map_err(|e| e.to_string());
            inbox.send(CoreMsg::SocialLoaded(res));
        });
    }

    pub fn load_friend_activity(&mut self, friend: UserProfile) {
        let uid = friend.id;
        self.selected_friend = Some(friend);
        self.loading_friend_activity = true;
        let api = self.api.clone();
        let inbox = self.inbox.clone();
        self.rt.spawn(async move {
            let res = api.get_friend_activity(uid).await.map_err(|e| e.to_string());
            inbox.send(CoreMsg::FriendActivityLoaded(uid, res));
        });
    }

    pub fn load_reels(&mut self, append: bool) {
        if self.loading_reels {
            return;
        }
        self.loading_reels = true;
        let mut seeds: Vec<u64> = self.likes.iter().take(5).map(|t| t.id).collect();
        let mut exclude: HashSet<u64> = self.reels_tracks.iter().map(|t| t.id).collect();
        for &id in &self.liked_ids {
            exclude.insert(id);
        }
        let api = self.api.clone();
        let inbox = self.inbox.clone();
        self.rt.spawn(async move {
            if seeds.is_empty() {
                seeds = api
                    .storage()
                    .list_play_history()
                    .into_iter()
                    .take(5)
                    .map(|r| r.track_id)
                    .collect();
            }
            let res = api
                .get_discovery_reels(&seeds, &exclude, 20)
                .await
                .map_err(|e| e.to_string());
            inbox.send(CoreMsg::ReelsLoaded(append, res));
        });
    }

    pub fn filtered_likes_arc(&mut self) -> Arc<Vec<Track>> {
        let q_norm = self.likes_filter_query.trim().to_lowercase();
        if let Some((rev, ref cached_q, cached_sort, ref arc)) = self.likes_filter_cache
            && rev == self.likes_revision
            && *cached_q == q_norm
            && cached_sort == self.likes_sort
        {
            return Arc::clone(arc);
        }
        let mut out: Vec<Track> = if q_norm.is_empty() {
            self.likes.clone()
        } else {
            self.likes
                .iter()
                .filter(|t| {
                    t.title.to_lowercase().contains(&q_norm)
                        || t.user.display_name().to_lowercase().contains(&q_norm)
                })
                .cloned()
                .collect()
        };
        match self.likes_sort {
            TrackSortMode::Newest => {}
            TrackSortMode::Oldest => out.reverse(),
            TrackSortMode::Title => out.sort_by_key(|t| t.title.to_lowercase()),
            TrackSortMode::Artist => {
                out.sort_by_key(|t| t.user.display_name().to_lowercase())
            }
            TrackSortMode::Duration => out.sort_by_key(|t| std::cmp::Reverse(t.duration_ms())),
        }
        let arc = Arc::new(out);
        self.likes_filter_cache = Some((self.likes_revision, q_norm, self.likes_sort, Arc::clone(&arc)));
        arc
    }

    pub fn history_arc(&self) -> Arc<Vec<Track>> {
        Arc::clone(&self.history_arc)
    }

    pub fn offline_queue_arc(&self) -> Arc<Vec<Track>> {
        Arc::clone(&self.offline_queue_arc)
    }

    pub fn local_tracks_arc(&self) -> Arc<Vec<Track>> {
        Arc::clone(&self.local_tracks_arc)
    }

    pub fn submit_search(&mut self) {
        let q = self.search_query.trim().to_string();
        if q.is_empty() {
            return;
        }
        if q.starts_with("http://") || q.starts_with("https://") || q.starts_with("soundcloud.com/") {
            self.loading_search = true;
            let api = self.api.clone();
            let inbox = self.inbox.clone();
            self.rt.spawn(async move {
                let res = api.resolve_url(&q).await.map_err(|e| e.to_string());
                inbox.send(CoreMsg::ResolvedUrlLoaded(res));
            });
            return;
        }
        self.loading_search = true;
        self.page = NavPage::Search;
        let st = self.api.storage();
        let q_hist = q.clone();
        self.rt.spawn_blocking(move || {
            let _ = st.push_search_history(&q_hist);
        });
        if !self.recent_searches.contains(&q) {
            self.recent_searches.insert(0, q.clone());
            self.recent_searches.truncate(8);
        }
        let api = self.api.clone();
        let inbox = self.inbox.clone();
        self.rt.spawn(async move {
            let res = api.search(&q, 30).await.map_err(|e| e.to_string());
            inbox.send(CoreMsg::SearchLoaded(q, res));
        });
    }

    pub fn trigger_live_search(&mut self) {
        let q = self.search_query.trim().to_string();
        if q.chars().count() < 2 {
            self.live_search_loading = false;
            return;
        }
        self.live_search_seq = self.live_search_seq.wrapping_add(1);
        let seq = self.live_search_seq;
        self.live_search_loading = true;
        let api = self.api.clone();
        let inbox = self.inbox.clone();
        self.rt.spawn(async move {
            let res = api.search(&q, 10).await.map_err(|e| e.to_string());
            inbox.send(CoreMsg::LiveSearchLoaded(seq, q, res));
        });
    }

    fn set_social_ui(&mut self, kind: SocialKind, id: u64, active: bool) {
        let set = match kind {
            SocialKind::Like => &mut self.liked_ids,
            SocialKind::Follow => &mut self.followed_ids,
            SocialKind::Repost => &mut self.reposted_ids,
        };
        if active {
            set.insert(id);
        } else {
            set.remove(&id);
        }
    }

    pub fn is_like_pending(&self, track_id: u64) -> bool {
        self.social_pending.contains(&(SocialKind::Like, track_id))
    }

    pub fn retry_last_failed_like(&mut self) {
        if let Some((tr, _)) = self.last_failed_like.take() {
            self.toggle_like(&tr);
        }
    }

    pub fn toggle_like(&mut self, track: &Track) {
        if track.is_local() {
            return;
        }
        let Some(prof) = self.api.current_profile() else {
            return;
        };
        let kind = SocialKind::Like;
        if !self.social_pending.insert((kind, track.id)) {
            return;
        }
        let now_liked = !self.liked_ids.contains(&track.id);
        self.set_social_ui(kind, track.id, now_liked);
        let removed = if now_liked {
            if !self.likes.iter().any(|t| t.id == track.id) {
                self.likes.insert(0, track.clone());
            }
            self.likes_revision = self.likes_revision.wrapping_add(1);
            None
        } else {
            let r = self
                .likes
                .iter()
                .position(|t| t.id == track.id)
                .map(|p| (p, self.likes.remove(p)));
            self.likes_revision = self.likes_revision.wrapping_add(1);
            r
        };
        let api = self.api.clone();
        let tid = track.id;
        let inbox = self.inbox.clone();
        self.rt.spawn(async move {
            let result = api
                .set_track_like(prof.id, tid, now_liked)
                .await
                .map_err(|e| format!("Ошибка синхронизации лайка: {e}"));
            inbox.send(CoreMsg::SocialUpdated(
                prof.id, kind, tid, now_liked, removed, result,
            ));
        });
    }

    pub fn create_playlist_with_tracks(&mut self, title: String, track_ids: Vec<u64>, public: bool) {
        let clean = title.trim().to_string();
        if clean.is_empty() || self.playlist_create_pending {
            return;
        }
        self.playlist_create_pending = true;
        let api = self.api.clone();
        let inbox = self.inbox.clone();
        let msg = format!("Плейлист создан: {clean}");
        self.rt.spawn(async move {
            let res = api
                .create_playlist(&clean, &track_ids, public)
                .await
                .map_err(|e| e.to_string());
            inbox.send(CoreMsg::PlaylistMutated(res, msg));
        });
    }

    pub fn add_track_to_playlist(&mut self, playlist_id: u64, track_id: u64) {
        if playlist_id == 0 || track_id == 0 {
            return;
        }
        let api = self.api.clone();
        let inbox = self.inbox.clone();
        self.rt.spawn(async move {
            let res = api
                .edit_playlist_track(playlist_id, track_id, true)
                .await
                .map_err(|e| e.to_string());
            inbox.send(CoreMsg::PlaylistMutated(res, "Трек добавлен в плейлист".into()));
        });
    }

    pub fn delete_playlist_by_id(&mut self, playlist_id: u64) {
        if playlist_id == 0 {
            return;
        }
        let api = self.api.clone();
        let inbox = self.inbox.clone();
        self.rt.spawn(async move {
            let res = api.delete_playlist(playlist_id).await.map_err(|e| e.to_string());
            inbox.send(CoreMsg::PlaylistDeleted(playlist_id, res));
        });
    }

    pub fn reset_corrupt_local_playlists(&mut self) {
        self.local_playlists.clear();
        match self.api.storage().save_local_playlists(&self.local_playlists) {
            Ok(()) => {
                self.local_playlists_corrupt_error = None;
                self.push_toast("Локальные плейлисты сброшены.");
            }
            Err(e) => self.push_toast(format!("Ошибка сброса: {e:#}")),
        }
    }

    pub fn create_local_playlist(&mut self, title: String, tracks: Vec<Track>) {
        if let Some(ref err) = self.local_playlists_corrupt_error {
            self.push_toast(format!("Локальные плейлисты повреждены ({err})."));
            return;
        }
        let clean = title.trim().to_string();
        if clean.is_empty() {
            return;
        }
        let next_id = self
            .local_playlists
            .iter()
            .map(|p| p.id)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        let lp = LocalPlaylist::new(next_id, clean.clone(), tracks);
        self.local_playlists.insert(0, lp);
        if let Err(err) = self.api.storage().save_local_playlists(&self.local_playlists) {
            self.local_playlists.retain(|p| p.id != next_id);
            self.push_toast(format!("Ошибка сохранения локального плейлиста: {err:#}"));
            return;
        }
        self.add_to_playlist_track = None;
        self.new_playlist_title.clear();
        self.push_toast(format!("Создан локальный плейлист: {clean}"));
    }

    pub fn delete_local_playlist(&mut self, playlist_id: u64) {
        if self.local_playlists_corrupt_error.is_some() {
            return;
        }
        let prev = self.local_playlists.clone();
        self.local_playlists.retain(|p| p.id != playlist_id);
        if let Err(err) = self.api.storage().save_local_playlists(&self.local_playlists) {
            self.local_playlists = prev;
            self.push_toast(format!("Ошибка удаления: {err:#}"));
        }
    }

    pub fn reload_offline_list(&self) {
        let storage = self.api.storage();
        let inbox = self.global_inbox.clone();
        self.rt.spawn_blocking(move || {
            let entries = storage.list_offline_tracks();
            inbox.send(CoreMsg::OfflineListLoaded(entries));
        });
    }

    pub fn remove_offline_track(&mut self, track_id: u64) {
        let Some(entry) = self.offline.iter().find(|e| e.track.id == track_id).cloned() else {
            return;
        };
        let path = PathBuf::from(&entry.file_path);
        let freed_bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(entry.file_size_bytes);
        if path.exists()
            && let Err(err) = std::fs::remove_file(&path)
        {
            self.push_toast(format!("Не удалось удалить файл: {err}"));
            return;
        }
        if let Err(err) = self.api.storage().remove_offline_track(track_id) {
            self.push_toast(format!("Ошибка SQLite: {err}"));
            return;
        }
        self.offline.retain(|e| e.track.id != track_id);
        self.offline_queue_arc = Arc::new(self.offline.iter().map(|e| e.track.clone()).collect());
        self.push_toast(format!(
            "Удалено из оффлайна (освобождено {:.1} MB)",
            freed_bytes as f64 / (1024.0 * 1024.0)
        ));
    }

    pub fn rescan_local_tracks(&mut self) {
        self.local_scan = self.local_scan.wrapping_add(1);
        let id = self.local_scan;
        let folders = self.prefs.local_music_folders.clone();
        let storage = self.api.storage();
        let inbox = self.global_inbox.clone();
        self.rt.spawn_blocking(move || {
            let tracks = storage.scan_local_music_folders(&folders);
            inbox.send(CoreMsg::LocalTracksLoaded(id, tracks, false));
        });
    }

    pub fn start_track_radio(&mut self, track: Track, audio: Arc<AudioEngine>) {
        audio.play_single(track.clone());
        let radio_gen = audio.radio_generation();
        self.push_toast(format!("Запускаем радио: {}", track.title));
        let api = self.api.clone();
        let inbox = self.inbox.clone();
        let tid = track.id;
        let session = api.session_generation();
        self.rt.spawn(async move {
            match api.get_related_tracks(tid, 15).await {
                Ok(rel) if !rel.is_empty() => {
                    if api.session_generation() == session
                        && audio.current_track().is_some_and(|t| t.id == tid)
                    {
                        let _ = audio.enqueue_radio_batch(radio_gen, rel);
                    }
                }
                Ok(_) => inbox.send(CoreMsg::Toast("Похожие треки для радио не найдены".into())),
                Err(e) => inbox.send(CoreMsg::Toast(format!("Ошибка радио: {e}"))),
            }
        });
    }

    pub fn request_waveform(&mut self, track: &Track) {
        if self.waveforms.contains_key(&track.id) {
            return;
        }
        if let Some(ref url) = track.waveform_url
            && !url.is_empty()
            && self.waveforms_pending.insert(track.id)
        {
            let api = self.api.clone();
            let tid = track.id;
            let url = url.clone();
            let inbox = self.inbox.clone();
            self.rt.spawn(async move {
                let peaks = api.fetch_waveform(tid, &url, 150).await.ok();
                inbox.send(CoreMsg::WaveformLoaded(tid, peaks));
            });
        }
    }

    pub fn request_comments(&mut self, track_id: u64) {
        if track_id == 0 || self.comments.contains_key(&track_id) || !self.comments_pending.insert(track_id) {
            return;
        }
        let api = self.api.clone();
        let inbox = self.inbox.clone();
        self.rt.spawn(async move {
            let list = api.fetch_track_comments(track_id, 50).await.ok();
            inbox.send(CoreMsg::CommentsLoaded(track_id, list));
        });
    }

    pub fn post_comment(&mut self, track_id: u64, body: String, timestamp_ms: u64) {
        let clean = body.trim().to_string();
        if clean.is_empty() || track_id == 0 {
            return;
        }
        let api = self.api.clone();
        let inbox = self.inbox.clone();
        self.rt.spawn(async move {
            let res = api
                .post_track_comment(track_id, &clean, timestamp_ms)
                .await
                .map_err(|e| e.to_string());
            inbox.send(CoreMsg::CommentPosted(track_id, res));
        });
    }

    pub fn ensure_lyrics_for_track(&mut self, track: &Track) {
        if self.lyrics_track_id == track.id && (self.current_lyrics.is_some() || self.lyrics_loading) {
            return;
        }
        self.lyrics_track_id = track.id;
        self.current_lyrics = None;
        self.lyrics_loading = true;
        self.lyrics_fetch_id = self.lyrics_fetch_id.wrapping_add(1);
        let req = self.lyrics_fetch_id;
        let tid = track.id;
        let trk = track.clone();
        let api = self.api.clone();
        let inbox = self.inbox.clone();
        self.rt.spawn(async move {
            let lyr = rc_core::fetch_track_lyrics(&api.net(), &api.storage(), &trk).await;
            inbox.send(CoreMsg::LyricsLoaded(tid, req, lyr));
        });
    }

    pub fn start_external_playlist_import(&mut self) {
        let url = self.import_playlist_url.trim().to_string();
        if url.is_empty() || self.import_running || self.import_review.is_some() {
            return;
        }
        self.import_error = None;
        self.import_running = true;
        let api = self.api.clone();
        let inbox = self.inbox.clone();
        self.rt.spawn(async move {
            let res = rc_core::import_external_playlist(&api, &url, 1000)
                .await
                .map_err(|e| format!("{e:#}"));
            inbox.send(CoreMsg::PlaylistImported(res));
        });
    }

    pub fn lookup_import_row(&mut self, index: usize, query: String) {
        if self.import_lookup.is_some() || query.trim().is_empty() {
            return;
        }
        self.import_lookup = Some(index);
        let api = self.api.clone();
        let inbox = self.inbox.clone();
        self.rt.spawn(async move {
            let res = api.search_tracks(&query, 12).await.map_err(|e| e.to_string());
            inbox.send(CoreMsg::ImportCandidates(index, res));
        });
    }

    pub fn retry_failed_import_rows(&mut self) {
        if self.import_lookup.is_some() {
            return;
        }
        let Some(ref rep) = self.import_review else {
            return;
        };
        let mut q: Vec<(usize, String)> = rep
            .rows
            .iter()
            .enumerate()
            .filter(|(_, r)| r.lookup_failed && !r.query.trim().is_empty())
            .map(|(i, r)| (i, r.query.clone()))
            .collect();
        if q.is_empty() {
            return;
        }
        q.reverse();
        self.import_retry_queue = q;
        if let Some((i, query)) = self.import_retry_queue.pop() {
            self.lookup_import_row(i, query);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_hub() -> (tokio::runtime::Runtime, CoreHub, PathBuf) {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        // Tests start in parallel, so the time alone does not make the folder name unique.
        static NEXT_ID: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let id = NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tick = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "rustsound-corehub-test-{}-{tick}-{id}",
            std::process::id()
        ));
        std::fs::create_dir(&root).unwrap();
        let paths = rc_core::AppPaths {
            db_path: root.join("rustsound.db"),
            is_portable: true,
            artwork_cache: root.join("art"),
            waveform_cache: root.join("wave"),
            audio_cache: root.join("audio"),
            downloads_dir: root.join("downloads"),
            themes_dir: root.join("themes"),
            root: root.clone(),
        };
        let storage = rc_core::Storage::open_at(paths).unwrap();
        let net = rc_net::NetClient::new(rc_net::NetConfig {
            mode: rc_net::NetMode::Direct,
            use_doh: false,
            use_cf_edge_pool: false,
            ..Default::default()
        });
        let api = SoundCloudApi::new(net, storage);
        let hub = CoreHub::new(rt.handle().clone(), api, crate::new_wake_slot());
        (rt, hub, root)
    }

    #[test]
    fn corehub_logout_mid_save_does_not_freeze_and_poll_respects_budget() {
        let (_rt, mut hub, root) = mk_hub();

        // 1. Logout mid-net_config save MUST NOT leave net_config_saving stuck true
        let mut cfg = hub.api.net().config();
        cfg.data_saver_mode = true;
        assert!(hub.save_net_config(cfg, None, false));
        assert!(hub.net_config_saving);
        hub.logout();
        let deadline = Instant::now() + Duration::from_secs(3);
        while hub.net_config_saving && Instant::now() < deadline {
            hub.poll();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!hub.net_config_saving);

        // 2. Bounded poll processes at most 64 messages per call and signals has_more=true
        for i in 0..100 {
            hub.inbox.send(CoreMsg::Toast(format!("msg {i}")));
        }
        let has_more = hub.poll();
        assert!(has_more, "poll() must bound per-frame work and report remaining messages");
        assert!(hub.pending_inbox_depth() > 0);
        while hub.poll() {}
        assert_eq!(hub.pending_inbox_depth(), 0);

        // 3. Back / Forward navigation preserves page history
        hub.navigate_to(NavPage::Library);
        hub.navigate_to(NavPage::Settings);
        assert!(hub.can_go_back());
        hub.go_back();
        assert_eq!(hub.page, NavPage::Library);
        hub.go_forward();
        assert_eq!(hub.page, NavPage::Settings);

        drop(hub);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn corehub_corrupt_local_playlists_blocks_silent_overwrite() {
        let (_rt, mut hub, root) = mk_hub();
        hub.local_playlists_corrupt_error = Some("corrupt json".into());
        hub.create_local_playlist("New List".into(), vec![]);
        assert!(
            hub.local_playlists.is_empty(),
            "must refuse silent overwrite while corrupt storage error is active"
        );
        hub.reset_corrupt_local_playlists();
        assert!(hub.local_playlists_corrupt_error.is_none());
        hub.create_local_playlist("Recovered List".into(), vec![]);
        assert_eq!(hub.local_playlists.len(), 1);

        drop(hub);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn stress_10000_tracks_cached_filter_and_nonblocking_writes() {
        let (_rt, mut hub, root) = mk_hub();

        // Populate 10,000 tracks
        let mut big = Vec::with_capacity(10_000);
        for i in 1..=10_000u64 {
            big.push(Track {
                id: i,
                title: format!("Synthwave Track #{i:05}"),
                duration: 180_000 + (i % 90) * 1000,
                ..Default::default()
            });
        }
        hub.likes = big;
        hub.likes_revision = hub.likes_revision.wrapping_add(1);
        hub.likes_filter_query = "99".into();

        // Cold filter over 10,000 tracks
        let t0 = Instant::now();
        let cold = hub.filtered_likes_arc();
        let cold_us = t0.elapsed().as_micros();
        assert!(!cold.is_empty());

        // Warm cached hit (must be O(1) pointer clone)
        let t1 = Instant::now();
        let warm = hub.filtered_likes_arc();
        let warm_us = t1.elapsed().as_micros();
        assert!(Arc::ptr_eq(&cold, &warm), "warm hit must reuse Arc without O(N) clone");
        assert!(warm_us < 2_000, "cached 10k filter hit took {warm_us}us");

        // Non-blocking prefs & net saves + bounded 500-msg inbox poll
        let t_save = Instant::now();
        hub.save_prefs();
        let save_ms = t_save.elapsed().as_secs_f64() * 1000.0;
        assert!(save_ms < 20.0, "save_prefs must not block UI thread (took {save_ms:.2}ms)");

        for i in 0..500 {
            hub.inbox.send(CoreMsg::Toast(format!("burst {i}")));
        }
        let mut chunks = 0usize;
        let mut max_poll_ms = 0.0f64;
        loop {
            let tp = Instant::now();
            let more = hub.poll();
            let p_ms = tp.elapsed().as_secs_f64() * 1000.0;
            max_poll_ms = max_poll_ms.max(p_ms);
            chunks += 1;
            if !more {
                break;
            }
        }
        assert!(chunks >= 8, "500 messages must be chunked across >=8 frames (got {chunks})");
        assert_eq!(hub.pending_inbox_depth(), 0);
        println!(
            "[BENCH_10K] cold_filter_10k={cold_us}us warm_arc_hit={warm_us}us matched={} save_prefs={save_ms:.3}ms poll_500_chunks={chunks} max_poll={max_poll_ms:.3}ms",
            cold.len()
        );

        drop(hub);
        let _ = std::fs::remove_dir_all(&root);
    }
}
