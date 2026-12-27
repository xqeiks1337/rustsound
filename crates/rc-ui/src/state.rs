use crate::i18n::loc;
use crate::icons::Icon;
use parking_lot::RwLock;
use rc_core::{
    ArtistPage, FeedItem, HomeShelf, OfflineTrackEntry, Paged, Playlist, ResolvedEntity,
    SearchResults, SocialKind, SocialOverview, SoundCloudApi, Track, TrackComment, UserProfile,
};
use rc_net::{DiagnosticReport, LocalBridgeHandle, PersistedStrategyEntry};
pub use rc_ui_core::prefs::*;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;
use tokio::runtime::Handle;

#[derive(Debug, Clone)]
pub struct NavSnapshot {
    pub page: NavPage,
    pub library_tab: LibraryTab,
    pub track_detail: Option<Arc<Track>>,
    pub artist: Option<Arc<ArtistPage>>,
    pub artist_id: Option<u64>,
    pub playlist: Option<Arc<Playlist>>,
    pub playlist_id: Option<u64>,
    pub playlist_urn: Option<String>,
    pub scroll_y: f32,
}

pub fn nav_page_icon(page: NavPage) -> Icon {
    match page {
        NavPage::Home => Icon::Home,
        NavPage::Feed => Icon::Feed,
        NavPage::Reels => Icon::Flame,
        NavPage::Friends => Icon::Users,
        NavPage::Library => Icon::Library,
        NavPage::Search => Icon::Search,
        NavPage::Stats => Icon::BarChart,
        NavPage::TrackDetail => Icon::Disc,
        NavPage::Artist => Icon::User,
        NavPage::PlaylistDetail => Icon::Disc,
        NavPage::Settings => Icon::Settings,
    }
}

#[derive(Debug, Clone)]
pub enum AuthPhase {
    CheckingSaved,
    Required { error: Option<String> },
    SigningIn,
    Authenticated(UserProfile),
}

const CHALLENGE_ERR_SENTINEL: &str = "__security_challenge__";

#[derive(Clone)]
pub enum ChallengeAction {
    Like {
        account_id: u64,
        track: Box<Track>,
        desired: bool,
        is_datadome: bool,
        reason: String,
    },
    Follow {
        account_id: u64,
        user_id: u64,
        username: String,
        desired: bool,
    },
    Repost {
        account_id: u64,
        track: Box<Track>,
        desired: bool,
    },
    Comment {
        account_id: u64,
        track_id: u64,
        body: String,
        timestamp_ms: u64,
    },
    Playlist {
        account_id: u64,
        title: String,
        tracks: Vec<u64>,
        public: bool,
    },
    EditPlaylist {
        account_id: u64,
        playlist_id: u64,
        track_id: u64,
        add: bool,
    },
    DeletePlaylist {
        account_id: u64,
        playlist_id: u64,
    },
}

pub enum AsyncMessage {
    SecurityChallenge(ChallengeAction),
    LikeChecked(u64, Box<Track>, bool, Result<bool, String>),
    BrowserLoginStage(u64, rc_core::LoginStage),
    SessionVerified(u64, Result<UserProfile, rc_core::SessionVerifyError>),
    LoginResult(u64, u64, Result<UserProfile, String>),
    BrowserPickupResult(u64, u64, bool, Result<(UserProfile, String), String>),
    RepostArchive(u64, Result<(Vec<Track>, Vec<Playlist>), String>),
    BrowserLaunchFailed,
    ChallengeWindowClosed(
        u64,
        ChallengeAction,
        Result<rc_core::ChallengeOutcome, String>,
    ),
    HomePlaylistLoaded(String, u64, Option<Playlist>),
    HomeLoaded(Result<Vec<HomeShelf>, String>),
    StreamLoaded(bool, Result<Paged<FeedItem>, String>),
    LikesLoaded(bool, Result<Paged<Track>, String>),
    LikeIdsHydrated(u64, HashSet<u64>, bool),
    PlaylistsLoaded(u64, Result<Vec<Playlist>, String>),
    HistoryLoaded(Result<Vec<Track>, String>),
    SearchLoaded(u64, String, Result<SearchResults, String>),
    LocalSearchLoaded(u64, Vec<Track>),
    OfflineFilesChecked(Result<(usize, usize, usize), String>),
    LiveSearchLoaded(u64, String, Result<SearchResults, String>),
    ResolvedUrlLoaded(Result<ResolvedEntity, String>),
    ArtistLoaded(u64, Result<ArtistPage, String>),
    PlaylistFullLoaded(u64, Result<Playlist, String>),
    SocialUpdated(
        u64,
        SocialKind,
        u64,
        bool,
        Option<(usize, Track)>,
        Result<(), String>,
    ),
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
    DiagnosticsDone(DiagnosticReport),
    SelftestDone(rc_net::QuickSelftestResult),
    PlaylistImported(Result<rc_core::PlaylistImportReport, String>),
    ImportCandidates(usize, Result<Vec<Track>, String>),
    BridgeStarted(Result<(u16, LocalBridgeHandle), String>),
    LyricsLoaded(u64, u64, rc_core::TrackLyrics),
    NetConfigSaved {
        cfg: rc_net::NetConfig,
        result: Result<(), String>,
        success_toast: Option<String>,
        probe_after: bool,
    },
    NetDraftProbeDone(Result<String, String>),
    MediaCacheCleared(rc_core::FileOperationReport),
    Toast(String),
}

enum UpdateLaunchOutcome {
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    SetupLaunched,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    SelfUpdatedRestarting,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    ExternalPackageManager {
        manager: &'static str,
        command: String,
        release_url: String,
    },
}

enum UpdateEvent {
    Checked(Result<Option<rc_core::UpdateManifest>, String>),
    Progress(u64, u64),
    Launched(Result<UpdateLaunchOutcome, String>),
}

pub struct ToastItem {
    pub text: String,
    pub created: Instant,
    pub entered: Instant,
    volume: bool,
}

/// Cloneable MPSC sender that tracks pending queue depth and wakes the UI immediately.
pub struct UiChannelTx<T> {
    tx: std::sync::mpsc::Sender<T>,
    repaint_ctx: Arc<RwLock<Option<egui::Context>>>,
    pending_count: Arc<std::sync::atomic::AtomicUsize>,
}

impl<T> Clone for UiChannelTx<T> {
    fn clone(&self) -> Self {
        Self {
            tx: self.tx.clone(),
            repaint_ctx: self.repaint_ctx.clone(),
            pending_count: self.pending_count.clone(),
        }
    }
}

impl<T> UiChannelTx<T> {
    pub fn send(&self, msg: T) {
        if self.tx.send(msg).is_ok() {
            self.pending_count
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if let Some(ctx) = self.repaint_ctx.read().as_ref() {
                ctx.request_repaint();
            }
        }
    }
}

fn lyrics_version_offset_key(lyrics: &rc_core::TrackLyrics) -> String {
    let dur_tag = lyrics
        .synced
        .last()
        .map(|l| l.time_secs.round() as i64)
        .unwrap_or(0);
    format!(
        "lyrics_offset_v2_{}_{}_{}_{}_{}_{}",
        lyrics.track_id,
        lyrics.source,
        lyrics.matched_artist.as_deref().unwrap_or(""),
        lyrics.matched_title.as_deref().unwrap_or(""),
        lyrics.synced.len(),
        dur_tag,
    )
}

type OfflineFilterCache = (String, bool, Arc<Vec<Track>>, Arc<Vec<u64>>);

/// Центральное состояние данных SoundCloud для обоих режимов UI.
pub struct DataHub {
    pub rt: Handle,
    pub api: Arc<SoundCloudApi>,
    pub inbox: UiChannelTx<AsyncMessage>,
    inbox_rx: std::sync::mpsc::Receiver<AsyncMessage>,
    inbox_pending: Arc<std::sync::atomic::AtomicUsize>,
    /// Dedicated channel for account-independent global settings (proxy/network, local scan, diagnostics)
    /// that survives `logout()` without ever losing in-flight completions.
    pub global_inbox: UiChannelTx<AsyncMessage>,
    global_inbox_rx: std::sync::mpsc::Receiver<AsyncMessage>,
    global_inbox_pending: Arc<std::sync::atomic::AtomicUsize>,
    inbox_epoch: u64,
    repaint_ctx: Arc<RwLock<Option<egui::Context>>>,
    perf: Option<rc_ui_core::perf::PerfTelemetry>,
    pub loading_like_ids: bool,

    pub auth: AuthPhase,
    pub page: NavPage,
    pub library_tab: LibraryTab,
    pub search_query: String,
    pub live_search_results: SearchResults,
    pub live_search_loading: bool,
    pub live_search_sent_query: String,
    pub live_search_last_edit: Option<Instant>,
    live_search_task: Option<tokio::task::JoinHandle<()>>,
    live_search_seq: u64,
    pub show_search_preview: bool,
    pub search_anchor_rect: Option<egui::Rect>,
    pub live_search_tab: usize,
    pub live_search_cursor: usize,
    pub recent_searches: Vec<String>,
    pub diag_report: Option<DiagnosticReport>,
    pub diag_running: bool,
    pub security_challenge: Option<ChallengeAction>,
    pub net_config_saving: bool,
    pub net_config_error: Option<String>,
    pub net_draft: rc_ui_core::net_draft::NetConfigDraft,
    pub lyrics_revision: u64,
    pub last_route_refresh: Instant,
    pub last_cookie_refresh: Instant,
    pub pending_session_reverify_at: Option<Instant>,
    pub session_reverify_attempts: u32,
    pub browser_signin_opened: bool,
    pub browser_login_stage: Option<rc_core::LoginStage>,
    pub available_login_browsers: Vec<rc_core::BrowserChoice>,
    pub selected_login_browser: Option<String>,
    pub playlist_create_pending: bool,
    pub home_error: Option<String>,
    login_task: Option<tokio::task::AbortHandle>,
    challenge_task: Option<tokio::task::AbortHandle>,
    login_attempt_id: u64,
    session_unauthorized_attempts: u8,
    pub token_input: String,
    pub auth_email_input: String,
    pub show_cookie_input: bool,
    pub show_login_net_panel: bool,
    pub show_auth_diagnostics: bool,
    pub last_failed_like: Option<(Track, bool)>,
    pub like_alert_seq: u64,
    pub last_audio_toast_key: Option<(String, Instant)>,

    pub home_shelves: Vec<HomeShelf>,
    home_playlist_requests: HashSet<String>,
    home_playlist_pending: usize,
    home_playlist_epoch: u64,
    pub stream_items: Vec<FeedItem>,
    pub stream_next_href: Option<String>,
    pub likes: Vec<Track>,
    likes_revision: u64,
    likes_filter_cache: Option<(u64, String, TrackSortMode, Arc<Vec<Track>>)>,
    pub likes_next_href: Option<String>,
    pub play_all_pending: Option<(u64, String, TrackSortMode)>,
    likes_pages: HashSet<String>,
    pub only_reposts: bool,
    pub archive_open: bool,
    pub archive_loading: bool,
    pub archive_sets: Arc<Vec<Playlist>>,
    pub archive: Option<Arc<Vec<Track>>>,
    pub liked_ids: HashSet<u64>,
    pub followed_ids: HashSet<u64>,
    pub reposted_ids: HashSet<u64>,
    social_pending: HashSet<(SocialKind, u64)>,
    pub playlists: Vec<Playlist>,
    pub local_playlists: Vec<rc_core::LocalPlaylist>,
    pub local_playlists_corrupt_error: Option<String>,
    pub history: Vec<Track>,
    history_arc: Arc<Vec<Track>>,
    pub offline: Vec<OfflineTrackEntry>,
    offline_queue_arc: Arc<Vec<Track>>,
    offline_sizes: Arc<Vec<u64>>,
    pub offline_total_bytes: u64,
    pub offline_filter: String,
    pub offline_sort_by_size: bool,
    offline_filter_cache: Option<OfflineFilterCache>,
    pub local_tracks: Vec<Track>,
    local_tracks_arc: Arc<Vec<Track>>,
    local_scan: u64,
    pub search_results: SearchResults,
    pub library_search_results: Arc<Vec<Track>>,
    search_task: Option<tokio::task::JoinHandle<()>>,
    search_seq: u64,
    pub current_track_detail: Option<Arc<Track>>,
    pub current_artist: Option<Arc<ArtistPage>>,
    current_artist_id: Option<u64>,
    pub current_playlist: Option<Arc<Playlist>>,
    current_playlist_target: Option<(u64, Option<String>)>,
    playlist_filter_cache: Option<(u64, usize, String, Arc<Vec<Track>>)>,

    // Navigation Back / Forward history (Mouse4 / Mouse5 + header arrows)
    pub nav_back: Vec<NavSnapshot>,
    pub nav_forward: Vec<NavSnapshot>,
    pub pending_scroll_restore: Option<f32>,
    pub current_scroll_y: f32,
    navigation_epoch: u64,

    // Feed & Library Filters / Sort
    pub feed_hide_reposts: bool,
    pub feed_dur_filter: FeedDurationFilter,
    pub likes_filter_query: String,
    pub likes_sort: TrackSortMode,
    pub playlist_filter_query: String,
    pub playlists_filter_query: String,
    pub playlists_mine_only: bool,
    pub playlists_sort_mode: u8,
    pub playlists_error: Option<String>,

    // Playlist CRUD modal & timed comments draft
    pub add_to_playlist_track: Option<Track>,
    pub new_playlist_title: String,
    pub new_playlist_public: bool,
    pub comment_draft: String,

    // Social / Friends & Music Reels Discovery
    pub social: SocialOverview,
    pub loading_social: bool,
    pub selected_friend: Option<UserProfile>,
    pub friend_activity: Vec<Track>,
    pub loading_friend_activity: bool,
    pub reels_tracks: Vec<Track>,
    pub reels_index: usize,
    pub loading_reels: bool,
    pub reels_retry: Option<Instant>,
    pub reels_pending_step: bool,
    pub reels_base: usize,
    reels_updated_at: Option<Instant>,
    reels_round: usize,
    reels_recent: std::collections::VecDeque<u64>,

    // App preferences (close behavior, autostart, cache quota, local folders, auto-download likes)
    pub prefs: AppPrefs,

    pub waveforms: HashMap<u64, Vec<f32>>,
    pub waveforms_pending: HashSet<u64>,
    waveforms_retry_after: HashMap<u64, Instant>,
    pub comments: HashMap<u64, Vec<TrackComment>>,
    pub comments_pending: HashSet<u64>,
    comments_retry_after: HashMap<u64, Instant>,

    // Synced lyrics and manual timing
    pub lyrics_track_id: u64,
    pub current_lyrics: Option<rc_core::TrackLyrics>,
    pub lyrics_loading: bool,
    lyrics_fetch_id: u64,

    pub loading_home: bool,
    pub loading_stream: bool,
    pub loading_likes: bool,
    pub loading_playlists: bool,
    pub loading_history: bool,
    pub loading_search: bool,
    pub loading_artist: bool,
    pub loading_playlist_detail: bool,

    pub bridge_handle: Option<LocalBridgeHandle>,
    pub toasts: Vec<ToastItem>,
    pub import_playlist_url: String,
    pub import_text_list: String,
    pub import_focus_requested: bool,
    pub import_running: bool,
    pub import_error: Option<String>,
    pub import_review: Option<rc_core::PlaylistImportReport>,
    pub import_name: String,
    pub import_lookup: Option<usize>,
    import_retry_queue: Vec<(usize, String)>,
    pub selftest_status: Option<String>,
    pub selftest_running: bool,
    pub update_status: Option<String>,
    pub update_checking: bool,
    pub update_available: Option<rc_core::UpdateManifest>,
    pub update_downloading: bool,
    pub update_progress: (u64, u64),
    pub pending_update_restart: bool,
    update_inbox: UiChannelTx<UpdateEvent>,
    update_inbox_rx: std::sync::mpsc::Receiver<UpdateEvent>,
    last_update_check: Option<Instant>,
    pub show_whats_new: bool,
    pub graphics_backend: String,
}

impl DataHub {
    pub fn new(rt: Handle, api: Arc<SoundCloudApi>) -> Self {
        let graphics_backend = api.storage().get_json("graphics_backend_v1").unwrap_or_else(|| "auto".to_owned());
        let liked_ids = api.account_social_ids(SocialKind::Like);
        let followed_ids = api.account_social_ids(SocialKind::Follow);
        let reposted_ids = api.account_social_ids(SocialKind::Repost);
        let offline = api.storage().list_offline_tracks();
        let offline_queue_arc =
            Arc::new(offline.iter().map(|e| e.track.clone()).collect::<Vec<_>>());
        let offline_sizes: Vec<u64> = offline.iter().map(|entry| entry.file_size_bytes).collect();
        let offline_total_bytes = offline_sizes.iter().copied().sum();
        let (local_playlists, local_playlists_corrupt_error) =
            match api.storage().load_local_playlists_checked() {
                Ok(list) => (list, None),
                Err(err) => (Vec::new(), Some(err.to_string())),
            };
        let net_draft = rc_ui_core::net_draft::NetConfigDraft::from_config(&api.net().config());
        let recent_searches = api.storage().get_search_history(8);
        let mut prefs: AppPrefs = api.storage().get_json("app_prefs_v1").unwrap_or_default();
        prefs.autostart_windows = crate::win_dwm::is_windows_autostart_enabled();
        // Enforce LRU disk cache quota on startup cleanly in background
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
        let repaint_ctx: Arc<RwLock<Option<egui::Context>>> = Arc::new(RwLock::new(None));
        let (inbox_tx, inbox_rx) = std::sync::mpsc::channel();
        let inbox_pending = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let inbox = UiChannelTx {
            tx: inbox_tx,
            repaint_ctx: repaint_ctx.clone(),
            pending_count: inbox_pending.clone(),
        };
        let (global_tx, global_inbox_rx) = std::sync::mpsc::channel();
        let global_inbox_pending = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let global_inbox = UiChannelTx {
            tx: global_tx,
            repaint_ctx: repaint_ctx.clone(),
            pending_count: global_inbox_pending.clone(),
        };
        let (upd_tx, update_inbox_rx) = std::sync::mpsc::channel();
        let update_inbox = UiChannelTx {
            tx: upd_tx,
            repaint_ctx: repaint_ctx.clone(),
            pending_count: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        };

        let initial_auth = if api.has_token() {
            if let Some(cached) = api.current_profile() {
                AuthPhase::Authenticated(cached)
            } else {
                AuthPhase::CheckingSaved
            }
        } else {
            AuthPhase::Required { error: None }
        };

        let selected_login_browser = api.preferred_browser_id();
        let mut hub = Self {
            rt,
            api,
            inbox,
            inbox_rx,
            inbox_pending,
            global_inbox,
            global_inbox_rx,
            global_inbox_pending,
            inbox_epoch: 0,
            repaint_ctx,
            perf: None,
            loading_like_ids: false,
            auth: initial_auth,
            page: NavPage::Home,
            library_tab: LibraryTab::Likes,
            search_query: String::new(),
            live_search_results: SearchResults::default(),
            live_search_loading: false,
            live_search_sent_query: String::new(),
            live_search_last_edit: None,
            live_search_task: None,
            live_search_seq: 0,
            show_search_preview: false,
            search_anchor_rect: None,
            live_search_tab: 0,
            live_search_cursor: 0,
            recent_searches,
            diag_report: None,
            diag_running: false,
            security_challenge: None,
            net_config_saving: false,
            net_config_error: None,
            net_draft,
            lyrics_revision: 0,
            last_route_refresh: Instant::now(),
            last_cookie_refresh: Instant::now(),
            pending_session_reverify_at: None,
            session_reverify_attempts: 0,
            browser_signin_opened: false,
            browser_login_stage: None,
            available_login_browsers: rc_core::sc_auth::installed_browser_choices(),
            selected_login_browser,
            playlist_create_pending: false,
            home_error: None,
            login_task: None,
            challenge_task: None,
            login_attempt_id: 0,
            session_unauthorized_attempts: 0,
            token_input: String::new(),
            auth_email_input: String::new(),
            show_cookie_input: false,
            show_login_net_panel: false,
            show_auth_diagnostics: false,
            last_failed_like: None,
            like_alert_seq: 0,
            last_audio_toast_key: None,
            home_shelves: Vec::new(),
            home_playlist_requests: HashSet::new(),
            home_playlist_pending: 0,
            home_playlist_epoch: 0,
            stream_items: Vec::new(),
            stream_next_href: None,
            likes: Vec::new(),
            likes_revision: 1,
            likes_filter_cache: None,
            likes_next_href: None,
            play_all_pending: None,
            likes_pages: HashSet::new(),
            only_reposts: false,
            archive_open: false,
            archive_loading: false,
            archive_sets: Arc::default(),
            archive: None,
            liked_ids,
            followed_ids,
            reposted_ids,
            social_pending: HashSet::new(),
            playlists: Vec::new(),
            local_playlists,
            local_playlists_corrupt_error,
            history: Vec::new(),
            history_arc: Arc::new(Vec::new()),
            offline,
            offline_queue_arc,
            offline_sizes: Arc::new(offline_sizes),
            offline_total_bytes,
            offline_filter: String::new(),
            offline_sort_by_size: false,
            offline_filter_cache: None,
            local_tracks: Vec::new(),
            local_tracks_arc: Arc::new(Vec::new()),
            local_scan: 0,
            search_results: SearchResults::default(),
            library_search_results: Arc::default(),
            search_task: None,
            search_seq: 0,
            current_track_detail: None,
            current_artist: None,
            current_artist_id: None,
            current_playlist: None,
            current_playlist_target: None,
            playlist_filter_cache: None,
            nav_back: Vec::new(),
            nav_forward: Vec::new(),
            pending_scroll_restore: None,
            current_scroll_y: 0.0,
            navigation_epoch: 0,
            feed_hide_reposts: false,
            feed_dur_filter: FeedDurationFilter::All,
            likes_filter_query: String::new(),
            likes_sort: TrackSortMode::Newest,
            playlist_filter_query: String::new(),
            playlists_filter_query: String::new(),
            playlists_mine_only: false,
            playlists_sort_mode: 0,
            playlists_error: None,
            add_to_playlist_track: None,
            new_playlist_title: String::new(),
            new_playlist_public: false,
            comment_draft: String::new(),
            social: SocialOverview::default(),
            loading_social: false,
            selected_friend: None,
            friend_activity: Vec::new(),
            loading_friend_activity: false,
            reels_tracks: Vec::new(),
            reels_index: 0,
            loading_reels: false,
            reels_retry: None,
            reels_pending_step: false,
            reels_base: 0,
            reels_updated_at: None,
            reels_round: 0,
            reels_recent: Default::default(),
            prefs,
            waveforms: HashMap::new(),
            waveforms_pending: HashSet::new(),
            waveforms_retry_after: HashMap::new(),
            comments: HashMap::new(),
            comments_pending: HashSet::new(),
            comments_retry_after: HashMap::new(),
            lyrics_track_id: 0,
            current_lyrics: None,
            lyrics_loading: false,
            lyrics_fetch_id: 0,
            loading_home: false,
            loading_stream: false,
            loading_likes: false,
            loading_playlists: false,
            loading_history: false,
            loading_search: false,
            loading_artist: false,
            loading_playlist_detail: false,
            bridge_handle: None,
            toasts: Vec::new(),
            import_playlist_url: String::new(),
            import_text_list: String::new(),
            import_focus_requested: false,
            import_running: false,
            import_error: None,
            import_review: None,
            import_name: "Импорт музыки".to_string(),
            import_lookup: None,
            import_retry_queue: Vec::new(),
            selftest_status: None,
            selftest_running: false,
            update_status: None,
            update_checking: false,
            update_available: None,
            update_downloading: false,
            update_progress: (0, 0),
            pending_update_restart: false,
            update_inbox,
            update_inbox_rx,
            last_update_check: None,
            show_whats_new: false,
            graphics_backend,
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

    pub fn push_toast(&mut self, msg: impl Into<String>) {
        self.push_toast_item(msg.into(), false);
    }

    pub fn push_volume_toast(&mut self, percent: u32) {
        let title = loc("Volume", "Громкость");
        let text = format!("{title}: {percent}%");
        let now = Instant::now();
        if let Some(toast) = self.toasts.iter_mut().rev().find(|toast| toast.volume) {
            toast.text = text;
            toast.created = now;
        } else {
            self.push_toast_item(text, true);
        }
    }

    fn push_toast_item(&mut self, text: String, volume: bool) {
        let now = Instant::now();
        if self.toasts.len() >= 3 {
            self.toasts.remove(0);
        }
        self.toasts.push(ToastItem {
            text,
            created: now,
            entered: now,
            volume,
        });
    }

    /// Returns approximate number of unprocessed async messages waiting in UI queues.
    pub fn pending_inbox_depth(&self) -> usize {
        self.inbox_pending
            .load(std::sync::atomic::Ordering::Relaxed)
            + self
                .global_inbox_pending
                .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Cached, Arc-shared filtered & sorted likes view (recomputed ONLY when likes, query, or sort changes).
    pub fn filtered_likes_arc(&mut self) -> Arc<Vec<Track>> {
        let q_low = self.likes_filter_query.trim().to_lowercase();
        let rev = self.likes_revision;
        let sort = self.likes_sort;
        if let Some((c_rev, ref c_q, c_sort, ref cached)) = self.likes_filter_cache
            && c_rev == rev
            && *c_q == q_low
            && c_sort == sort
        {
            return Arc::clone(cached);
        }
        let query = crate::search::TrackQuery::new(&q_low);
        let mut list: Vec<Track> = self.likes.iter()
            .filter(|track| query.score(track) > 0)
            .cloned()
            .collect();
        match sort {
            TrackSortMode::Newest => {}
            TrackSortMode::Oldest => list.reverse(),
            TrackSortMode::Title => list.sort_by_key(|a| a.title.to_lowercase()),
            TrackSortMode::Artist => list.sort_by_key(|a| a.user.display_name().to_lowercase()),
            TrackSortMode::Duration => list.sort_by_key(|a| std::cmp::Reverse(a.duration_ms())),
        }
        let arc = Arc::new(list);
        self.likes_filter_cache = Some((rev, q_low, sort, Arc::clone(&arc)));
        arc
    }

    /// Cached, Arc-shared filtered tracks for the currently open playlist.
    pub fn filtered_playlist_arc(&mut self) -> Arc<Vec<Track>> {
        let Some(pl) = self.current_playlist.as_ref() else {
            return Arc::new(Vec::new());
        };
        let pid = pl.id;
        let plen = pl.tracks.len();
        let q_low = self.playlist_filter_query.trim().to_lowercase();
        if let Some((c_pid, c_len, ref c_q, ref cached)) = self.playlist_filter_cache
            && c_pid == pid
            && c_len == plen
            && *c_q == q_low
        {
            return Arc::clone(cached);
        }
        let filtered: Vec<Track> = if q_low.is_empty() {
            pl.tracks.clone()
        } else {
            let query = crate::search::TrackQuery::new(&q_low);
            pl.tracks.iter()
                .filter(|track| query.score(track) > 0)
                .cloned()
                .collect()
        };
        let arc = Arc::new(filtered);
        self.playlist_filter_cache = Some((pid, plen, q_low, Arc::clone(&arc)));
        arc
    }

    pub fn history_arc(&self) -> Arc<Vec<Track>> {
        Arc::clone(&self.history_arc)
    }

    pub fn offline_queue_arc(&self) -> Arc<Vec<Track>> {
        Arc::clone(&self.offline_queue_arc)
    }

    pub fn offline_visible_tracks(&mut self) -> (Arc<Vec<Track>>, Arc<Vec<u64>>) {
        let search = self.offline_filter.trim();
        let by_size = self.offline_sort_by_size;
        if search.is_empty() && !by_size {
            return (Arc::clone(&self.offline_queue_arc), Arc::clone(&self.offline_sizes));
        }
        if let Some((cached, sorted, tracks, sizes)) = &self.offline_filter_cache
            && cached == search && *sorted == by_size
        {
            return (Arc::clone(tracks), Arc::clone(sizes));
        }
        let query = crate::search::TrackQuery::new(search);
        let mut matches: Vec<_> = self.offline.iter().filter(|entry| query.score(&entry.track) > 0).collect();
        if by_size {
            matches.sort_by_key(|entry| std::cmp::Reverse(entry.file_size_bytes));
        }
        let tracks = Arc::new(matches.iter().map(|entry| entry.track.clone()).collect());
        let sizes = Arc::new(matches.iter().map(|entry| entry.file_size_bytes).collect());
        self.offline_filter_cache = Some((search.to_owned(), by_size, Arc::clone(&tracks), Arc::clone(&sizes)));
        (tracks, sizes)
    }

    fn rebuild_offline_cache(&mut self) {
        self.offline_queue_arc = Arc::new(self.offline.iter().map(|entry| entry.track.clone()).collect());
        self.offline_sizes = Arc::new(self.offline.iter().map(|entry| entry.file_size_bytes).collect());
        self.offline_total_bytes = self.offline_sizes.iter().copied().sum();
        self.offline_filter_cache = None;
    }

    pub fn local_tracks_arc(&self) -> Arc<Vec<Track>> {
        Arc::clone(&self.local_tracks_arc)
    }

    /// Drains global and account async queues within a 2 ms / 64 message per-frame budget.
    /// Returns `true` when additional messages remain queued so the frame scheduler wakes immediately.
    pub fn poll(&mut self) -> bool {
        self.poll_updates();
        self.toasts
            .retain(|t| t.created.elapsed().as_secs_f32() < 4.0);

        if let Some(at) = self.pending_session_reverify_at
            && Instant::now() >= at
            && self.api.has_token()
        {
            self.pending_session_reverify_at = None;
            self.verify_saved_session();
        }

        const MAX_MSGS_PER_FRAME: usize = 64;
        const BUDGET_MICROS: u128 = 2_000;
        let started = Instant::now();
        let mut processed = 0usize;
        let mut has_more = false;

        // 1. Always drain account-independent global messages first (proxy/net save, local scan, diagnostics).
        while let Ok(msg) = self.global_inbox_rx.try_recv() {
            self.global_inbox_pending
                .try_update(
                    std::sync::atomic::Ordering::Relaxed,
                    std::sync::atomic::Ordering::Relaxed,
                    |n| Some(n.saturating_sub(1)),
                )
                .ok();
            self.process_async_message(msg);
            processed += 1;
            if processed >= MAX_MSGS_PER_FRAME || started.elapsed().as_micros() >= BUDGET_MICROS {
                has_more = true;
                break;
            }
        }

        if has_more {
            return true;
        }

        // 2. Drain account-scoped inbox messages within the remaining frame budget.
        let epoch = self.inbox_epoch;
        while let Ok(msg) = self.inbox_rx.try_recv() {
            self.inbox_pending
                .try_update(
                    std::sync::atomic::Ordering::Relaxed,
                    std::sync::atomic::Ordering::Relaxed,
                    |n| Some(n.saturating_sub(1)),
                )
                .ok();
            if self.inbox_epoch != epoch {
                break;
            }
            self.process_async_message(msg);
            processed += 1;
            if processed >= MAX_MSGS_PER_FRAME || started.elapsed().as_micros() >= BUDGET_MICROS {
                has_more = true;
                break;
            }
        }
        has_more
    }

    fn process_async_message(&mut self, msg: AsyncMessage) {
        match msg {
            AsyncMessage::SessionVerified(generation, _)
                if generation != self.api.session_generation()
                    || matches!(self.auth, AuthPhase::SigningIn) => {}
            AsyncMessage::SessionVerified(_, Ok(prof)) => {
                self.pending_session_reverify_at = Some(
                    Instant::now()
                        + std::time::Duration::from_secs(600),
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
            AsyncMessage::SessionVerified(_, Err(rc_core::SessionVerifyError::MissingToken)) => {
                self.pending_session_reverify_at = None;
                self.session_reverify_attempts = 0;
                self.auth = AuthPhase::Required { error: None };
            }
            AsyncMessage::SessionVerified(_, Err(rc_core::SessionVerifyError::Unauthorized(e))) => {
                // A single verification round is not enough to discard saved credentials.
                // Require a second confirmed 401, separated by a retry delay.
                self.session_unauthorized_attempts =
                    self.session_unauthorized_attempts.saturating_add(1);
                if self.session_unauthorized_attempts < 2 && self.api.has_token() {
                    self.pending_session_reverify_at =
                        Some(Instant::now() + std::time::Duration::from_secs(15));
                } else {
                    // Preserve the saved credential until explicit logout or successful replacement.
                    self.pending_session_reverify_at = None;
                    self.auth = AuthPhase::Required {
                        error: Some(format!(
                            "SoundCloud отклонил сессию. Подключи её заново ({e})."
                        )),
                    };
                }
            }
            AsyncMessage::SessionVerified(_, Err(rc_core::SessionVerifyError::Transient(e))) => {
                self.session_unauthorized_attempts = 0;
                // Сетевой/TLS/серверный сбой — НЕ сбрасываем токен и НЕ выкидываем из аккаунта.
                tracing::warn!(
                    "Session verification deferred due to transient error (keeping session): {e}"
                );
                if self.api.has_token() {
                    let delay_secs = match self.session_reverify_attempts {
                        0 => 5,
                        1 => 15,
                        2 => 30,
                        _ => 60,
                    };
                    self.session_reverify_attempts =
                        self.session_reverify_attempts.saturating_add(1);
                    self.pending_session_reverify_at =
                        Some(Instant::now() + std::time::Duration::from_secs(delay_secs));
                }
            }
            AsyncMessage::RepostArchive(id, result) => {
                self.archive_loading = false;
                if self.api.current_profile().is_some_and(|p| p.id == id) {
                    match result {
                        Ok((list, sets)) => {
                            self.archive = Some(Arc::new(list));
                            self.archive_sets = Arc::new(sets);
                        }
                        Err(msg) => self.push_toast(msg),
                    }
                }
            }
            AsyncMessage::BrowserLaunchFailed => {
                self.browser_signin_opened = false;
                self.browser_login_stage = None;
                if matches!(self.auth, AuthPhase::Required { .. }) {
                    self.auth = AuthPhase::Required {
                        error: Some(
                            "Не удалось открыть браузер. Скопируй ссылку на вход.".to_string(),
                        ),
                    };
                }
            }
            AsyncMessage::BrowserLoginStage(attempt, stage) => {
                if attempt == self.login_attempt_id && matches!(self.auth, AuthPhase::SigningIn) {
                    self.browser_login_stage = Some(stage);
                }
            }
            AsyncMessage::LoginResult(attempt, generation, _)
                if attempt != self.login_attempt_id
                    || generation != self.api.session_generation()
                    || !matches!(self.auth, AuthPhase::SigningIn) => {}
            AsyncMessage::LoginResult(_, _, Ok(prof)) => {
                self.login_task = None;
                self.browser_login_stage = None;
                self.pending_session_reverify_at = Some(
                    Instant::now()
                        + std::time::Duration::from_secs(600),
                );
                self.session_reverify_attempts = 0;
                self.token_input.clear();
                self.browser_signin_opened = false;
                self.show_login_net_panel = false;
                self.session_unauthorized_attempts = 0;
                self.push_toast(format!("Вход выполнен: {}", prof.display_name()));
                self.auth = AuthPhase::Authenticated(prof);
                self.refresh_account_ids();
                if !self.api.net().config().keep_local_bridge_running {
                    self.bridge_handle = None;
                }
                self.refresh_initial_library();
            }
            AsyncMessage::LoginResult(_, _, Err(e)) => {
                self.login_task = None;
                self.browser_signin_opened = false;
                self.browser_login_stage = None;
                self.auth = AuthPhase::Required { error: Some(e) };
            }
            AsyncMessage::BrowserPickupResult(attempt, generation, _, _)
                if attempt != self.login_attempt_id
                    || generation != self.api.session_generation()
                    || !matches!(self.auth, AuthPhase::SigningIn) => {}
            AsyncMessage::BrowserPickupResult(_, _, _, Ok((prof, browser))) => {
                self.login_task = None;
                self.browser_login_stage = None;
                self.pending_session_reverify_at = Some(
                    Instant::now()
                        + std::time::Duration::from_secs(600),
                );
                self.session_reverify_attempts = 0;
                self.token_input.clear();
                self.auth_email_input.clear();
                self.show_cookie_input = false;
                self.browser_signin_opened = false;
                self.show_login_net_panel = false;
                self.session_unauthorized_attempts = 0;
                self.push_toast(format!(
                    "Аккаунт подхвачен из {browser}: {}",
                    prof.display_name()
                ));
                self.auth = AuthPhase::Authenticated(prof);
                self.refresh_account_ids();
                if !self.api.net().config().keep_local_bridge_running {
                    self.bridge_handle = None;
                }
                self.refresh_initial_library();
            }
            AsyncMessage::BrowserPickupResult(_, _, silent_if_missing, Err(e)) => {
                self.login_task = None;
                self.browser_signin_opened = false;
                self.browser_login_stage = None;
                self.auth = AuthPhase::Required { error: None };
                if silent_if_missing {
                    return;
                }
                if rc_core::sc_auth::has_supported_login_browser() {
                    self.push_toast(format!("{e} Войди один раз в окне браузера."));
                    self.start_browser_auto_login(None);
                } else {
                    self.auth = AuthPhase::Required { error: Some(e) };
                }
            }
            AsyncMessage::HomePlaylistLoaded(key, epoch, result) => {
                self.home_playlist_pending = self.home_playlist_pending.saturating_sub(1);
                if epoch == self.home_playlist_epoch
                    && let Some(details) = result
                {
                    for playlist in self.home_shelves.iter_mut().flat_map(|s| &mut s.playlists) {
                        if Self::home_playlist_key(playlist) == key {
                            if playlist.artwork_url.as_deref().is_none_or(str::is_empty) {
                                playlist.artwork_url = details.best_artwork_url();
                            }
                            if playlist.track_count == 0 {
                                playlist.track_count =
                                    details.track_count.max(details.tracks.len() as u64);
                            }
                        }
                    }
                }
            }
            AsyncMessage::HomeLoaded(res) => {
                self.loading_home = false;
                match res {
                    Ok(shelves) => {
                        self.home_error = None;
                        self.home_shelves = shelves;
                        self.home_playlist_epoch = self.home_playlist_epoch.wrapping_add(1);
                        self.home_playlist_requests.clear();
                    }
                    Err(e) => {
                        self.home_error = Some(e.clone());
                        self.push_toast(format!("Ошибка загрузки Home: {e}"));
                    }
                }
            }
            AsyncMessage::StreamLoaded(append, res) => {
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
            AsyncMessage::LikesLoaded(append, res) => {
                self.loading_likes = false;
                match res {
                    Ok(paged) => {
                        // A partial page cannot disprove a like. Only reconcile a complete result.
                        if !append {
                            self.likes_pages.clear();
                        }
                        self.likes_next_href = paged.next_href;
                        if let Some(ref url) = self.likes_next_href
                            && !self.likes_pages.insert(url.clone())
                        {
                            self.play_all_pending = None;
                            self.likes_next_href = None;
                            self.push_toast(
                                "SoundCloud повторил страницу лайков. Загрузка остановлена.",
                            );
                        }
                        if !append && self.likes_next_href.is_none() && self.likes_pages.is_empty()
                        {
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
                            let mut existing: HashSet<u64> =
                                self.likes.iter().map(|t| t.id).collect();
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
                    Err(err) => {
                        self.play_all_pending = None;
                        self.push_toast(format!("Не удалось загрузить лайки: {err}"));
                    }
                }
            }
            AsyncMessage::ResolvedUrlLoaded(res) => {
                self.loading_search = false;
                match res {
                    Ok(ResolvedEntity::Track(t)) => {
                        self.push_toast(format!("Открыт трек: {}", t.title));
                        self.open_track_hero(t);
                    }
                    Ok(ResolvedEntity::Playlist(pl)) => {
                        self.push_toast(format!("Открыт плейлист: {}", pl.title));
                        self.push_nav_snapshot();
                        self.current_playlist_target = Some((pl.id, pl.urn.clone()));
                        self.current_playlist = Some(Arc::new(pl));
                        self.playlist_filter_cache = None;
                        self.page = NavPage::PlaylistDetail;
                    }
                    Ok(ResolvedEntity::User(u)) => {
                        self.push_toast(format!("Профиль: {}", u.display_name()));
                        self.open_artist(u.id);
                    }
                    Err(e) => self.push_toast(format!("Не удалось открыть ссылку: {e}")),
                }
            }
            AsyncMessage::PlaylistMutated(res, ok_msg) => {
                self.playlist_create_pending = false;
                match res {
                    Ok(pl) => {
                        self.push_toast(ok_msg);
                        self.add_to_playlist_track = None;
                        self.new_playlist_title.clear();
                        if self
                            .current_playlist
                            .as_ref()
                            .is_some_and(|p| p.id == pl.id)
                        {
                            self.open_playlist_ref(&pl);
                        }
                        self.load_playlists();
                    }
                    Err(e) if e == CHALLENGE_ERR_SENTINEL => {}
                    Err(e) => self.push_toast(format!("Ошибка плейлиста: {e}")),
                }
            }
            AsyncMessage::PlaylistDeleted(pid, res) => match res {
                Ok(()) => {
                    self.playlists.retain(|p| p.id != pid);
                    if self.current_playlist.as_ref().is_some_and(|p| p.id == pid) {
                        self.current_playlist = None;
                        self.page = NavPage::Library;
                    }
                    self.push_toast(loc("Playlist deleted", "Плейлист удалён"));
                }
                Err(e) if e == CHALLENGE_ERR_SENTINEL => {}
                Err(e) => self.push_toast(format!("Ошибка удаления: {e}")),
            },
            AsyncMessage::CommentPosted(tid, res) => match res {
                Ok(c) => {
                    let list = self.comments.entry(tid).or_default();
                    list.push(c);
                    list.sort_by_key(|x| x.timestamp_ms);
                    self.push_toast(loc("Comment posted!", "Комментарий опубликован!"));
                }
                Err(e) if e == CHALLENGE_ERR_SENTINEL => {}
                Err(e) => self.push_toast(format!("Ошибка комментария: {e}")),
            },
            AsyncMessage::SocialLoaded(res) => {
                self.loading_social = false;
                if let Ok(soc) = res {
                    for u in &soc.followings {
                        self.followed_ids.insert(u.id);
                    }
                    self.social = soc;
                }
            }
            AsyncMessage::FriendActivityLoaded(uid, res) => {
                if self
                    .selected_friend
                    .as_ref()
                    .is_none_or(|friend| friend.id != uid)
                {
                    return;
                }
                self.loading_friend_activity = false;
                if let Ok(tracks) = res {
                    self.friend_activity = tracks;
                }
            }
            AsyncMessage::ReelsLoaded(append, res) => {
                self.loading_reels = false;
                let fresh = fresh_reels(
                    res.unwrap_or_default(),
                    &self.reels_tracks,
                    &self.reels_recent,
                    &self.liked_ids,
                );
                if fresh.is_empty() {
                    self.reels_retry = Some(Instant::now() + std::time::Duration::from_secs(20));
                    self.reels_pending_step = false;
                    self.push_toast("Нет новых рекомендаций. Повтори позже или обнови ленту.");
                } else {
                    self.reels_retry = None;
                    self.reels_updated_at = Some(Instant::now());
                    remember_reels(&mut self.reels_recent, &fresh);
                    if !append {
                        self.reels_tracks.clear();
                        self.reels_index = 0;
                        self.reels_base = 0;
                        self.reels_pending_step = false;
                    }
                    self.reels_tracks.extend(fresh);
                    let trim = reels_trim(self.reels_tracks.len(), self.reels_index);
                    self.reels_tracks.drain(..trim);
                    self.reels_base += trim;
                    self.reels_index -= trim;
                }
            }
            AsyncMessage::PlaylistsLoaded(generation, res) => {
                if generation != self.api.session_generation() {
                    return;
                }
                self.loading_playlists = false;
                match res {
                    Ok(pls) => {
                        self.playlists = pls;
                        self.playlists_error = None;
                    }
                    Err(err) => {
                        self.playlists_error = Some(err.clone());
                        self.push_toast(format!("Не удалось загрузить плейлисты: {err}"));
                    }
                }
            }
            AsyncMessage::HistoryLoaded(res) => {
                self.loading_history = false;
                if let Ok(h) = res {
                    self.history = h.clone();
                    self.history_arc = Arc::new(h);
                }
            }
            AsyncMessage::LocalSearchLoaded(seq, library) => {
                if seq == self.search_seq {
                    self.library_search_results = Arc::new(library);
                }
            }
            AsyncMessage::OfflineFilesChecked(report) => {
                let message = match report {
                    Ok((available, missing, changed)) => format!(
                        "{} {available} · {} {missing} · {} {changed}",
                        loc("Files available", "Доступно"),
                        loc("Missing", "Отсутствуют"),
                        loc("Changed or unreadable", "Изменены или нечитаемы"),
                    ),
                    Err(_) => loc("Could not check offline files", "Не удалось проверить офлайн-файлы").to_owned(),
                };
                self.push_toast(message);
            }
            AsyncMessage::SearchLoaded(seq, query, res) => {
                if seq != self.search_seq || self.search_query.trim() != query {
                    return;
                }
                self.loading_search = false;
                match res {
                    Ok(sr) => self.search_results = sr,
                    Err(e) => self.push_toast(format!("Ошибка поиска: {e}")),
                }
            }
            AsyncMessage::LiveSearchLoaded(seq, q, res) => {
                if seq == self.live_search_seq && self.search_query.trim() == q {
                    self.live_search_loading = false;
                    if let Ok(sr) = res {
                        self.live_search_results = sr;
                    }
                }
            }
            AsyncMessage::ArtistLoaded(epoch, res) => {
                if self.page != NavPage::Artist || epoch != self.navigation_epoch {
                    return;
                }
                self.loading_artist = false;
                match res {
                    Ok(ap) => {
                        self.current_artist_id = Some(ap.profile.id);
                        self.current_artist = Some(Arc::new(ap));
                    }
                    Err(e) => self.push_toast(format!("Не удалось открыть артиста: {e}")),
                }
            }
            AsyncMessage::PlaylistFullLoaded(epoch, res) => {
                if self.page != NavPage::PlaylistDetail || epoch != self.navigation_epoch {
                    return;
                }
                self.loading_playlist_detail = false;
                match res {
                    Ok(pl) => {
                        self.current_playlist_target = Some((pl.id, pl.urn.clone()));
                        self.current_playlist = Some(Arc::new(pl));
                        self.playlist_filter_cache = None;
                    }
                    Err(e) => self.push_toast(format!("Ошибка загрузки плейлиста: {e}")),
                }
            }
            AsyncMessage::LocalTracksLoaded(id, tracks, notify) => {
                if id == self.local_scan {
                    let count = tracks.len();
                    self.local_tracks = tracks.clone();
                    self.local_tracks_arc = Arc::new(tracks);
                    if notify {
                        self.push_toast(format!(
                            "{}: {}",
                            loc("Local tracks found", "Найдено локальных треков"),
                            count
                        ));
                    }
                }
            }
            AsyncMessage::OfflineListLoaded(entries) => {
                self.offline = entries;
                self.rebuild_offline_cache();
            }
            AsyncMessage::LikeIdsHydrated(account_id, ids, complete) => {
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
            AsyncMessage::SecurityChallenge(action) => {
                let account_id = match &action {
                    ChallengeAction::Like { account_id, .. }
                    | ChallengeAction::Follow { account_id, .. }
                    | ChallengeAction::Repost { account_id, .. }
                    | ChallengeAction::Comment { account_id, .. }
                    | ChallengeAction::Playlist { account_id, .. }
                    | ChallengeAction::EditPlaylist { account_id, .. }
                    | ChallengeAction::DeletePlaylist { account_id, .. } => *account_id,
                };
                if self.api.current_profile().map(|p| p.id) == Some(account_id) {
                    let like_datadome = match &action {
                        ChallengeAction::Like { is_datadome, reason, .. } => {
                            if let Some(ref perf) = self.perf {
                                perf.record_error("like", reason);
                            }
                            Some(*is_datadome)
                        }
                        _ => None,
                    };
                    self.last_failed_like = None;
                    if like_datadome.is_some() {
                        self.like_alert_seq = self.like_alert_seq.wrapping_add(1);
                    }
                    self.security_challenge = Some(action);
                    self.push_toast(match like_datadome {
                        Some(true) => loc(
                            "DataDome requested verification — open the SoundCloud window at the bottom right",
                            "DataDome запросил проверку — открой окно SoundCloud справа внизу",
                        ),
                        Some(false) => loc(
                            "SoundCloud rejected the like (HTTP 403) — open the SoundCloud window at the bottom right",
                            "SoundCloud отклонил лайк (HTTP 403) — открой окно SoundCloud справа внизу",
                        ),
                        None => loc(
                            "SoundCloud requested verification — open the verification window at the bottom right",
                            "SoundCloud запросил проверку — откройте окно проверки справа внизу",
                        ),
                    });
                }
            }
            AsyncMessage::LikeChecked(account_id, track, desired, result) => {
                if self.api.current_profile().map(|profile| profile.id) != Some(account_id) {
                    return;
                }
                self.social_pending.remove(&(SocialKind::Like, track.id));
                match result {
                    Ok(true) => {
                        self.apply_confirmed_like(&track, desired);
                        if matches!(&self.security_challenge, Some(ChallengeAction::Like { track: pending, .. }) if pending.id == track.id) {
                            self.security_challenge = None;
                        }
                        self.push_toast(if desired { "Лайк поставлен" } else { "Лайк снят" });
                    }
                    Ok(false) => self.push_toast("SoundCloud пока не подтвердил изменение лайка."),
                    Err(error) => self.push_toast(error),
                }
            }
            AsyncMessage::ChallengeWindowClosed(epoch, action, result) => {
                if self.inbox_epoch != epoch || self.challenge_task.take().is_none() {
                    return;
                }
                match (&action, result) {
                    (
                        ChallengeAction::Like {
                            account_id,
                            track,
                            desired,
                            ..
                        },
                        Ok(rc_core::ChallengeOutcome::Applied),
                    ) => {
                        if self.api.current_profile().map(|p| p.id) == Some(*account_id) {
                            self.apply_confirmed_like(track, *desired);
                            if matches!(
                                &self.security_challenge,
                                Some(ChallengeAction::Like { track: pending, .. }) if pending.id == track.id
                            ) {
                                self.security_challenge = None;
                            }
                            self.push_toast(if *desired {
                                "Лайк поставлен"
                            } else {
                                "Лайк снят"
                            });
                        }
                    }
                    (ChallengeAction::Like { .. }, Ok(rc_core::ChallengeOutcome::Closed)) => {
                        self.security_challenge.get_or_insert(action);
                        self.push_toast("Окно SoundCloud закрыто до подтверждения лайка.");
                    }
                    (_, Ok(_)) => {
                        self.push_toast("Окно закрыто. Обнови страницу, чтобы увидеть изменения.");
                    }
                    (_, Err(error)) => {
                        if let Some(ref perf) = self.perf {
                            perf.record_error("like", &error);
                        }
                        if matches!(action, ChallengeAction::Like { .. }) {
                            self.like_alert_seq = self.like_alert_seq.wrapping_add(1);
                        }
                        self.security_challenge.get_or_insert(action);
                        self.push_toast(error);
                    }
                }
            }
            AsyncMessage::SocialUpdated(account_id, kind, id, desired, removed, result) => {
                if self.api.current_profile().map(|p| p.id) != Some(account_id) {
                    return;
                }
                self.social_pending.remove(&(kind, id));
                match result {
                    Ok(()) => {
                        if kind == SocialKind::Like
                            && self
                                .last_failed_like
                                .as_ref()
                                .is_some_and(|(t, _)| t.id == id)
                        {
                            self.last_failed_like = None;
                        }
                    }
                    Err(error) => {
                        self.set_social_ui(kind, id, !desired);
                        if kind == SocialKind::Like {
                            let retry_track = if let Some((index, track)) = removed {
                                let t_clone = track.clone();
                                if !self.likes.iter().any(|t| t.id == id) {
                                    self.likes.insert(index.min(self.likes.len()), track);
                                }
                                Some(t_clone)
                            } else {
                                let found = self.likes.iter().find(|t| t.id == id).cloned();
                                if desired {
                                    self.likes.retain(|t| t.id != id);
                                }
                                found
                            };
                            if error != CHALLENGE_ERR_SENTINEL
                                && let Some(tr) = retry_track
                            {
                                self.last_failed_like = Some((tr, desired));
                                self.like_alert_seq = self.like_alert_seq.wrapping_add(1);
                            }
                            self.likes_revision = self.likes_revision.wrapping_add(1);
                        }
                        if error != CHALLENGE_ERR_SENTINEL {
                            if kind == SocialKind::Like
                                && let Some(ref perf) = self.perf
                            {
                                perf.record_error("like", &error);
                            }
                            self.push_toast(error);
                        }
                    }
                }
            }
            AsyncMessage::WaveformLoaded(id, peaks) => {
                self.waveforms_pending.remove(&id);
                if let Some(peaks) = peaks {
                    self.waveforms_retry_after.remove(&id);
                    self.waveforms.insert(id, peaks);
                } else {
                    self.waveforms_retry_after
                        .insert(id, Instant::now() + std::time::Duration::from_secs(15));
                }
            }
            AsyncMessage::CommentsLoaded(id, list) => {
                self.comments_pending.remove(&id);
                if let Some(list) = list {
                    self.comments_retry_after.remove(&id);
                    self.comments.insert(id, list);
                } else {
                    self.comments_retry_after
                        .insert(id, Instant::now() + std::time::Duration::from_secs(15));
                }
            }
            AsyncMessage::DiagnosticsDone(rep) => {
                self.diag_running = false;
                let cache = self.api.net().export_strategy_cache();
                let _ = self.api.storage().set_json("net_strategy_cache_v1", &cache);
                self.diag_report = Some(rep);
            }
            AsyncMessage::SelftestDone(res) => {
                self.selftest_running = false;
                self.selftest_status = Some(res.message.clone());
                let cache = self.api.net().export_strategy_cache();
                let _ = self.api.storage().set_json("net_strategy_cache_v1", &cache);
                self.push_toast(format!("Анти-блок: {}", res.message));
            }
            AsyncMessage::PlaylistImported(Ok(report)) => {
                self.import_running = false;
                self.import_error = None;
                self.import_name = format!("Импорт · {}", report.platform.title());
                self.import_review = Some(report);
            }
            AsyncMessage::ImportCandidates(index, result) => {
                self.import_lookup = None;
                match result {
                    Ok(candidates) => {
                        if let Some(row) = self
                            .import_review
                            .as_mut()
                            .and_then(|rep| rep.rows.get_mut(index))
                        {
                            row.selected = if candidates.len() == 1 {
                                Some(candidates[0].id)
                            } else {
                                None
                            };
                            row.candidates = candidates;
                            row.lookup_failed = false;
                        }
                    }
                    Err(error) => {
                        if let Some(row) = self
                            .import_review
                            .as_mut()
                            .and_then(|rep| rep.rows.get_mut(index))
                        {
                            row.lookup_failed = true;
                        }
                        self.push_toast(error);
                    }
                }
                if let Some((next_idx, next_query)) = self.import_retry_queue.pop() {
                    self.lookup_import_row(next_idx, next_query);
                }
            }
            AsyncMessage::PlaylistImported(Err(e)) => {
                self.import_running = false;
                self.import_error = Some(e);
            }
            AsyncMessage::BridgeStarted(Ok((_port, handle))) => {
                self.bridge_handle = Some(handle);
            }
            AsyncMessage::BridgeStarted(Err(e)) => {
                self.push_toast(format!("Локальный мост: {e}"));
            }
            AsyncMessage::LyricsLoaded(tid, request, mut lyrics) => {
                if tid != self.lyrics_track_id || request != self.lyrics_fetch_id {
                    return;
                }
                self.lyrics_loading = false;
                if self
                    .current_lyrics
                    .as_ref()
                    .is_some_and(|l| l.alignment_revision > 0)
                {
                    return;
                }
                let storage = self.api.storage();
                if lyrics.alignment_revision == 0
                    && let Some(offset) =
                        storage.get_json::<f64>(&lyrics_version_offset_key(&lyrics))
                {
                    lyrics.offset_secs = offset;
                }
                let to_save = lyrics.clone();
                self.rt.spawn_blocking(move || {
                    let _ = storage.set_json(&format!("lyrics_v2_{tid}"), &to_save);
                });
                self.lyrics_revision = self.lyrics_revision.wrapping_add(1);
                self.current_lyrics = Some(lyrics);
            }
            AsyncMessage::NetConfigSaved {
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
                        let msg = format!("Не удалось сохранить настройки сети в SQLite: {err}");
                        self.net_config_error = Some(msg.clone());
                        self.net_draft.on_save_result(Err(&msg));
                        self.push_toast(msg);
                    }
                }
            }
            AsyncMessage::NetDraftProbeDone(res) => {
                self.net_draft.probe_testing = false;
                self.net_draft.probe_result = Some(res);
            }
            AsyncMessage::MediaCacheCleared(report) => {
                let mb = report.freed_bytes as f64 / (1024.0 * 1024.0);
                if report.is_complete() {
                    self.push_toast(format!(
                        "Кэш очищен: удалено {} файлов ({:.1} MB)",
                        report.deleted_files, mb
                    ));
                } else {
                    self.push_toast(format!(
                        "Кэш очищен частично: удалено {} ({:.1} MB), занято/пропущено {} файлов",
                        report.deleted_files, mb, report.skipped_files
                    ));
                }
            }
            AsyncMessage::Toast(t) => self.push_toast(t),
        }
    }

    pub fn attach_egui_ctx(&self, ctx: egui::Context) {
        *self.repaint_ctx.write() = Some(ctx);
    }

    pub fn attach_perf(&mut self, perf: rc_ui_core::perf::PerfTelemetry) {
        self.perf = Some(perf);
    }

    fn poll_updates(&mut self) {
        while let Ok(event) = self.update_inbox_rx.try_recv() {
            match event {
                UpdateEvent::Checked(result) => {
                    self.update_checking = false;
                    match result {
                        Ok(Some(manifest)) => {
                            let message =
                                format!("Доступна v{} — открой настройки", manifest.version());
                            self.update_status = Some(message.clone());
                            self.update_available = Some(manifest);
                            self.push_toast(message);
                        }
                        Ok(None) => {
                            self.update_available = None;
                            self.update_status = Some(format!(
                                "Актуальная версия (v{})",
                                env!("CARGO_PKG_VERSION")
                            ));
                        }
                        Err(error) => {
                            self.update_status = Some(format!("Проверка: {error}"));
                        }
                    }
                }
                UpdateEvent::Progress(done, total) => self.update_progress = (done, total),
                UpdateEvent::Launched(result) => {
                    self.update_downloading = false;
                    match result {
                        Ok(UpdateLaunchOutcome::SetupLaunched) => {
                            self.update_available = None;
                            self.update_status = Some("Setup открыт. Выйди из Rustsound через трей и подтверди обновление.".into());
                            self.push_toast("Обновление проверено. Подтверди установку в Setup.");
                        }
                        Ok(UpdateLaunchOutcome::SelfUpdatedRestarting) => {
                            self.update_available = None;
                            self.update_status = Some("Обновление установлено. Перезапуск Rustsound…".into());
                            self.push_toast("Обновление установлено — перезапуск…");
                            self.pending_update_restart = true;
                        }
                        Ok(UpdateLaunchOutcome::ExternalPackageManager {
                            manager,
                            command,
                            release_url,
                        }) => {
                            self.update_status = Some(format!(
                                "Обновление через {manager}:\n{command}\n{release_url}"
                            ));
                            self.push_toast(format!("Обновите Rustsound через {manager}"));
                        }
                        Err(error) => {
                            self.update_status = Some(format!("Обновление: {error}"));
                            self.push_toast("Не удалось подготовить обновление");
                        }
                    }
                }
            }
        }
        if rc_core::updates_configured()
            && !self.update_checking
            && !self.update_downloading
            && self
                .last_update_check
                .is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(6 * 3600))
        {
            let config: rc_core::UpdateConfig = self
                .api
                .storage()
                .get_json("update_config_v1")
                .unwrap_or_default();
            // Avoid querying SQLite every frame when auto-check is disabled.
            self.last_update_check = Some(Instant::now());
            if config.auto_check {
                self.check_for_app_update();
            }
        }
    }

    pub fn check_for_app_update(&mut self) {
        if self.update_checking || self.update_downloading {
            return;
        }
        if !rc_core::updates_configured() {
            self.update_status = Some("Репозиторий и ключ обновлений не настроены в сборке".into());
            return;
        }
        self.update_checking = true;
        self.last_update_check = Some(Instant::now());
        let net = self.api.net();
        let inbox = self.update_inbox.clone();
        self.rt.spawn(async move {
            let result = rc_core::check_for_update(&net)
                .await
                .map_err(|e| e.to_string());
            inbox.send(UpdateEvent::Checked(result));
        });
    }

    pub fn download_app_update(&mut self) {
        if self.update_downloading || self.update_checking {
            return;
        }
        let Some(manifest) = self.update_available.clone() else {
            return;
        };
        self.update_downloading = true;
        self.update_progress = (0, 0);
        let inbox = self.update_inbox.clone();
        let progress = inbox.clone();
        let net = self.api.net();
        self.rt.spawn(async move {
            let mut last = Instant::now();
            let on_prog = move |done, total| {
                if last.elapsed() >= std::time::Duration::from_millis(250)
                    || (total > 0 && done == total)
                {
                    progress.send(UpdateEvent::Progress(done, total));
                    last = Instant::now();
                }
            };
            #[cfg(target_os = "linux")]
            let result = rc_core::download_and_apply_linux_update(&net, manifest, on_prog)
                .await
                .map(|apply| match apply {
                    rc_core::UpdateApplyResult::SelfUpdated => {
                        UpdateLaunchOutcome::SelfUpdatedRestarting
                    }
                    rc_core::UpdateApplyResult::ExternalPackageManager {
                        manager,
                        command,
                        release_url,
                    } => UpdateLaunchOutcome::ExternalPackageManager {
                        manager,
                        command,
                        release_url,
                    },
                })
                .map_err(|e| e.to_string());
            #[cfg(not(target_os = "linux"))]
            let result = rc_core::download_and_launch_update(&net, manifest, on_prog)
                .await
                .map(|()| UpdateLaunchOutcome::SetupLaunched)
                .map_err(|e| e.to_string());
            inbox.send(UpdateEvent::Launched(result));
        });
    }

    pub fn run_quick_selftest(&mut self) {
        if self.selftest_running {
            return;
        }
        self.selftest_running = true;
        let net = self.api.net();
        let inbox = self.inbox.clone();
        self.rt.spawn(async move {
            let res = rc_net::run_quick_selftest(&net, true).await;
            inbox.send(AsyncMessage::SelftestDone(res));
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
            inbox.send(AsyncMessage::PlaylistImported(res));
        });
    }

    pub fn start_plain_text_import(&mut self) {
        let raw = self.import_text_list.trim().to_string();
        if raw.is_empty() || self.import_running || self.import_review.is_some() {
            return;
        }
        let stubs = rc_core::portable_lists::parse_plain_track_list(&raw);
        if stubs.is_empty() {
            self.import_error = Some(
                "Не найдено строк формата «Исполнитель - Трек». Попробуй по одной песне на строку."
                    .to_string(),
            );
            return;
        }
        self.import_error = None;
        self.import_running = true;
        let api = self.api.clone();
        let inbox = self.inbox.clone();
        self.rt.spawn(async move {
            let report =
                rc_core::import::match_playlist(&api, rc_core::ExternalPlatform::VkMusic, stubs, 1000)
                    .await;
            inbox.send(AsyncMessage::PlaylistImported(Ok(report)));
        });
    }

    pub fn open_import_panel(&mut self) {
        self.import_focus_requested = true;
        self.navigate_to(NavPage::Settings);
    }

    pub fn verify_saved_session(&mut self) {
        let api = self.api.clone();
        let inbox = self.inbox.clone();
        self.rt.spawn(async move {
            let generation = api.session_generation();
            let res = match tokio::time::timeout(
                std::time::Duration::from_secs(45),
                api.verify_saved_session_status(),
            )
            .await
            {
                Ok(result) => result,
                Err(_) => Err(rc_core::SessionVerifyError::Transient(
                    "Таймаут проверки сессии".into(),
                )),
            };
            if api.session_generation() == generation {
                inbox.send(AsyncMessage::SessionVerified(generation, res));
            }
        });
    }

    /// Импорт локального файла плейлиста.
    pub fn start_playlist_file_import(&mut self, path: std::path::PathBuf) {
        if self.import_running || self.import_review.is_some() {
            return;
        }
        self.import_error = None;
        self.import_running = true;
        let api = self.api.clone();
        let inbox = self.inbox.clone();
        self.rt.spawn(async move {
            let parsed = tokio::task::spawn_blocking(move || {
                rc_core::portable_lists::read_playlist_file(&path)
            })
            .await;
            let result = match parsed {
                Ok(Ok(stubs)) => Ok(rc_core::import::match_playlist(
                    &api,
                    rc_core::ExternalPlatform::File,
                    stubs,
                    500,
                )
                .await),
                Ok(Err(error)) => Err(error.to_string()),
                Err(error) => Err(error.to_string()),
            };
            inbox.send(AsyncMessage::PlaylistImported(result));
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
            let result = api
                .search_tracks(&query, 12)
                .await
                .map_err(|error| error.to_string());
            inbox.send(AsyncMessage::ImportCandidates(index, result));
        });
    }

    /// Retries lookup ONLY for rows whose previous search failed due to network/API error,
    /// without touching already-matched tracks.
    pub fn retry_failed_import_rows(&mut self) {
        if self.import_lookup.is_some() {
            return;
        }
        let Some(ref report) = self.import_review else {
            return;
        };
        let mut queue: Vec<(usize, String)> = report
            .rows
            .iter()
            .enumerate()
            .filter(|(_, row)| row.lookup_failed && !row.query.trim().is_empty())
            .map(|(idx, row)| (idx, row.query.clone()))
            .collect();
        if queue.is_empty() {
            return;
        }
        queue.reverse();
        self.import_retry_queue = queue;
        if let Some((idx, q)) = self.import_retry_queue.pop() {
            self.lookup_import_row(idx, q);
        }
    }

    pub fn clear_import_retry_queue(&mut self) {
        self.import_retry_queue.clear();
    }

    pub fn select_login_browser(&mut self, browser_id: Option<String>) {
        self.selected_login_browser = browser_id.clone();
        self.api.set_preferred_browser_id(browser_id);
    }

    /// Явный (только по клику пользователя) импорт активной сессии SoundCloud из Firefox/Gecko.
    pub fn start_firefox_cookie_pickup(&mut self) {
        if matches!(self.auth, AuthPhase::SigningIn | AuthPhase::CheckingSaved) {
            return;
        }
        self.login_attempt_id = self.login_attempt_id.wrapping_add(1);
        let attempt = self.login_attempt_id;
        self.pending_session_reverify_at = None;
        self.browser_signin_opened = false;
        self.browser_login_stage = Some(rc_core::LoginStage::ScanningBrowsers);
        self.auth = AuthPhase::SigningIn;
        let api = self.api.clone();
        let inbox = self.inbox.clone();
        let stage_inbox = self.inbox.clone();
        let generation = api.session_generation();
        let task = self.rt.spawn(async move {
            let result = api
                .login_from_firefox(move |stage| {
                    stage_inbox.send(AsyncMessage::BrowserLoginStage(attempt, stage));
                })
                .await
                .map_err(|e| format!("{e:#}"));
            let expected = if result.is_ok() {
                generation.wrapping_add(1)
            } else {
                generation
            };
            if api.session_generation() == expected {
                inbox.send(AsyncMessage::BrowserPickupResult(
                    attempt, expected, false, result,
                ));
            }
        });
        self.login_task = Some(task.abort_handle());
    }

    /// Обработка поля «Your email address or profile URL» + кнопки Continue:
    /// если вставлена cookie / oauth_token — входит сразу по токену, иначе открывает
    /// выбранный (или системный по умолчанию) браузер с встроенным обходом.
    pub fn submit_email_or_cookie(&mut self) {
        let trimmed = self.auth_email_input.trim().to_string();
        let input_kind = trimmed.to_ascii_lowercase();
        let explicit_token = input_kind.contains("oauth_token=")
            || input_kind.starts_with("authorization:")
            || input_kind.starts_with("oauth ")
            || input_kind.starts_with("bearer ")
            || input_kind.starts_with("2-");
        if explicit_token && rc_core::parse_oauth_token_input(&trimmed).is_some() {
            self.token_input = trimmed;
            self.auth_email_input.clear();
            self.submit_manual_token();
        } else if rc_core::sc_auth::has_supported_login_browser() {
            let prefill = (!trimmed.is_empty()).then_some(trimmed);
            self.start_browser_auto_login(prefill);
        } else {
            self.open_signin_page();
        }
    }

    /// Explicitly clears the persistent sign-in browser profile (Google/Apple/SC cookies & cache).
    pub fn reset_browser_signin_profile(&mut self) {
        self.api.reset_browser_signin_profile();
        self.push_toast(loc(
            "Browser profile will be reset on next sign-in",
            "Профиль браузера будет сброшен при следующем входе",
        ));
    }

    /// Открывает настоящий установленный (или выбранный пользователем) браузер со встроенным
    /// PAC-обходом (без WebView2 и без регистрации OAuth-приложения).
    pub fn start_browser_auto_login(&mut self, prefill_email: Option<String>) {
        if matches!(self.auth, AuthPhase::SigningIn | AuthPhase::CheckingSaved) {
            return;
        }
        self.login_attempt_id = self.login_attempt_id.wrapping_add(1);
        let attempt = self.login_attempt_id;
        self.pending_session_reverify_at = None;
        self.browser_signin_opened = true;
        let preferred = self.selected_login_browser.clone();
        let label = self
            .available_login_browsers
            .iter()
            .find(|b| preferred.as_deref() == Some(b.id.as_str()))
            .or_else(|| self.available_login_browsers.first())
            .map(|b| b.display_name.clone())
            .unwrap_or_else(|| "браузер по умолчанию".to_string());
        self.browser_login_stage = Some(rc_core::LoginStage::LaunchingBrowser(label));
        self.auth = AuthPhase::SigningIn;
        let api = self.api.clone();
        let inbox = self.inbox.clone();
        let stage_inbox = self.inbox.clone();
        let generation = api.session_generation();
        let task = self.rt.spawn(async move {
            let result = api
                .login_via_browser_with_stage(
                    preferred.as_deref(),
                    prefill_email.as_deref(),
                    move |stage| {
                        stage_inbox.send(AsyncMessage::BrowserLoginStage(attempt, stage));
                    },
                )
                .await
                .map_err(|e| format!("{e:#}"));
            let expected = if result.is_ok() {
                generation.wrapping_add(1)
            } else {
                generation
            };
            if api.session_generation() == expected {
                inbox.send(AsyncMessage::LoginResult(attempt, expected, result));
            }
        });
        self.login_task = Some(task.abort_handle());
    }

    /// Re-verifies an existing or just-saved session without spawning a new browser window.
    pub fn retry_session_check_now(&mut self) {
        if !self.api.has_token() {
            self.push_toast("Нет сохранённого ключа сессии для повторной проверки.");
            return;
        }
        self.pending_session_reverify_at = None;
        self.session_unauthorized_attempts = 0;
        self.auth = AuthPhase::CheckingSaved;
        self.verify_saved_session();
    }

    /// Opens SoundCloud sign-in directly in the system default browser.
    pub fn open_signin_page(&mut self) {
        if matches!(self.auth, AuthPhase::SigningIn | AuthPhase::CheckingSaved) {
            return;
        }
        self.browser_signin_opened = true;
        self.auth = AuthPhase::Required { error: None };
        let inbox = self.inbox.clone();
        self.rt.spawn_blocking(move || {
            if !rc_core::sc_auth::open_in_default_browser(rc_core::sc_auth::SOUNDCLOUD_SIGNIN_URL) {
                inbox.send(AsyncMessage::BrowserLaunchFailed);
            }
        });
    }

    pub fn cancel_signin(&mut self) {
        self.login_attempt_id = self.login_attempt_id.wrapping_add(1);
        self.api.cancel_login();
        if let Some(task) = self.login_task.take() {
            task.abort();
        }
        // Any stale LoginResult / BrowserLoginStage / SessionVerified messages from the cancelled attempt
        // are ignored by the attempt & session_generation() guards when drained from the channel.
        self.browser_signin_opened = false;
        self.browser_login_stage = None;
        self.token_input.clear();
        self.auth = AuthPhase::Required { error: None };
    }

    pub fn submit_manual_token(&mut self) {
        if matches!(self.auth, AuthPhase::SigningIn | AuthPhase::CheckingSaved) {
            return;
        }
        let raw = self.token_input.trim().to_string();
        if rc_core::parse_oauth_token_input(&raw).is_none() {
            self.auth = AuthPhase::Required {
                error: Some("Вставь значение oauth_token из своего сеанса SoundCloud".to_string()),
            };
            return;
        }
        self.login_attempt_id = self.login_attempt_id.wrapping_add(1);
        let attempt = self.login_attempt_id;
        self.token_input.clear();
        self.browser_signin_opened = false;
        self.pending_session_reverify_at = None;
        self.auth = AuthPhase::SigningIn;
        let api = self.api.clone();
        let inbox = self.inbox.clone();
        let generation = api.session_generation();
        let task = self.rt.spawn(async move {
            let res = match tokio::time::timeout(
                std::time::Duration::from_secs(120),
                api.login_with_token(&raw),
            ).await {
                Ok(result) => result.map_err(|e| format!("{e:#}")),
                Err(_) => Err("Авторизация не завершилась за 120 секунд. Проверь сетевой режим и повтори вход.".into()),
            };
            let expected = if res.is_ok() { generation.wrapping_add(1) } else { generation };
            if api.session_generation() == expected { inbox.send(AsyncMessage::LoginResult(attempt, expected, res)); }
        });
        self.login_task = Some(task.abort_handle());
    }

    pub fn logout(&mut self) {
        if let Some(task) = self.login_task.take() {
            task.abort();
        }
        self.pending_session_reverify_at = None;
        self.session_reverify_attempts = 0;
        self.session_unauthorized_attempts = 0;
        self.browser_signin_opened = false;
        self.token_input.clear();
        self.auth_email_input.clear();
        self.show_cookie_input = false;
        let error = self
            .api
            .logout()
            .err()
            .map(|_| "Не удалось удалить сохранённую сессию из базы данных".to_string());
        let (tx, rx) = std::sync::mpsc::channel();
        self.inbox_pending = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        self.inbox = UiChannelTx {
            tx,
            repaint_ctx: self.repaint_ctx.clone(),
            pending_count: self.inbox_pending.clone(),
        };
        self.inbox_rx = rx;
        self.inbox_epoch = self.inbox_epoch.wrapping_add(1);
        self.home_shelves.clear();
        self.home_playlist_epoch = self.home_playlist_epoch.wrapping_add(1);
        self.home_playlist_requests.clear();
        self.home_playlist_pending = 0;
        self.stream_items.clear();
        self.archive = None;
        self.archive_sets = Arc::default();
        self.archive_open = false;
        self.archive_loading = false;
        self.likes.clear();
        self.likes_revision = self.likes_revision.wrapping_add(1);
        self.likes_filter_cache = None;
        self.playlists.clear();
        self.playlist_create_pending = false;
        self.playlist_filter_cache = None;
        self.history.clear();
        self.history_arc = Arc::new(Vec::new());
        self.current_track_detail = None;
        self.current_artist = None;
        self.current_artist_id = None;
        self.current_playlist = None;
        self.current_playlist_target = None;
        self.nav_back.clear();
        self.nav_forward.clear();
        self.stream_next_href = None;
        self.likes_next_href = None;
        self.play_all_pending = None;
        self.likes_pages.clear();
        self.liked_ids.clear();
        self.followed_ids.clear();
        self.reposted_ids.clear();
        self.social_pending.clear();
        self.security_challenge = None;
        self.last_failed_like = None;
        self.like_alert_seq = 0;
        self.cancel_challenge_window();
        self.social = SocialOverview::default();
        self.selected_friend = None;
        self.friend_activity.clear();
        self.reels_tracks.clear();
        self.reels_recent.clear();
        self.reels_pending_step = false;
        self.reels_retry = None;
        self.reels_base = 0;
        self.reels_updated_at = None;
        self.reels_round = 0;
        self.reels_index = 0;
        self.comments.clear();
        self.comments_pending.clear();
        self.waveforms_pending.clear();
        self.cancel_search();
        self.search_results = SearchResults::default();
        self.library_search_results = Arc::default();
        self.live_search_results = SearchResults::default();
        self.live_search_sent_query.clear();
        self.live_search_last_edit = None;
        self.live_search_seq = self.live_search_seq.wrapping_add(1);
        self.add_to_playlist_track = None;
        self.comment_draft.clear();
        self.toasts.clear();
        self.loading_home = false;
        self.loading_stream = false;
        self.loading_likes = false;
        self.loading_like_ids = false;
        self.loading_playlists = false;
        self.last_failed_like = None;
        self.loading_history = false;
        self.loading_search = false;
        self.live_search_loading = false;
        self.loading_artist = false;
        self.loading_playlist_detail = false;
        self.loading_social = false;
        self.loading_friend_activity = false;
        self.loading_reels = false;
        self.diag_running = false;
        self.selftest_running = false;
        self.import_running = false;
        self.import_lookup = None;
        self.import_retry_queue.clear();
        self.import_error = None;
        self.import_review = None;
        self.page = NavPage::Home;
        self.auth = AuthPhase::Required { error };
        self.rescan_local_tracks();
    }

    fn refresh_account_ids(&mut self) {
        self.liked_ids = self.api.account_social_ids(SocialKind::Like);
        self.followed_ids = self.api.account_social_ids(SocialKind::Follow);
        self.reposted_ids = self.api.account_social_ids(SocialKind::Repost);
    }

    /// Validates proxy & API relay fields, then persists `NetConfig` off the UI thread.
    /// Applies to `NetClient` and notifies success ONLY after validation & SQLite write succeed.
    pub fn save_net_config(
        &mut self,
        mut cfg: rc_net::NetConfig,
        success_toast: Option<&str>,
        probe_after: bool,
    ) -> bool {
        if self.net_config_saving {
            return false;
        }
        if let Some(ref raw_proxy) = cfg.upstream_proxy {
            if raw_proxy.trim().is_empty() {
                cfg.upstream_proxy = None;
            } else {
                match rc_net::validate_proxy_url(raw_proxy) {
                    Ok(norm) => cfg.upstream_proxy = Some(norm),
                    Err(e) => {
                        let msg = format!("{e:#}");
                        self.net_config_error = Some(msg.clone());
                        self.push_toast(msg);
                        return false;
                    }
                }
            }
        }
        if cfg.mode == rc_net::NetMode::UpstreamProxy && cfg.upstream_proxy.is_none() {
            let msg =
                "Для режима «Через прокси» укажи адрес прокси (socks5://, http:// или https://)."
                    .to_string();
            self.net_config_error = Some(msg.clone());
            self.push_toast(msg);
            return false;
        }
        if let Some(ref raw_relay) = cfg.api_relay_base {
            if raw_relay.trim().is_empty() {
                cfg.api_relay_base = None;
            } else {
                match rc_net::validate_api_relay_url(raw_relay) {
                    Ok(norm) => cfg.api_relay_base = Some(norm),
                    Err(e) => {
                        let msg = format!("{e:#}");
                        self.net_config_error = Some(msg.clone());
                        self.push_toast(msg);
                        return false;
                    }
                }
            }
        }

        self.net_config_error = None;
        self.net_config_saving = true;
        let storage = self.api.storage();
        let net = self.api.net();
        // Send on `global_inbox` so logging out mid-save NEVER orphans `net_config_saving = true`!
        let inbox = self.global_inbox.clone();
        let toast = success_toast.map(str::to_owned);
        self.rt.spawn(async move {
            let cfg_for_db = cfg.clone();
            let res = tokio::task::spawn_blocking(move || {
                storage.set_json("net_config", &cfg_for_db)?;
                let _ = storage.set_json("net_strategy_cache_v1", &serde_json::Value::Null);
                net.update_config(cfg_for_db);
                Ok::<(), anyhow::Error>(())
            })
            .await
            .map_err(|e| format!("Задача сохранения прервана: {e}"))
            .and_then(|r| r.map_err(|e| format!("{e:#}")));
            inbox.send(AsyncMessage::NetConfigSaved {
                cfg,
                result: res,
                success_toast: toast,
                probe_after,
            });
        });
        true
    }

    pub fn apply_net_draft(&mut self, success_toast: Option<&str>, probe_after: bool) -> bool {
        let base = self.api.net().config();
        match self.net_draft.build_validated_config(&base) {
            Ok(cfg) => self.save_net_config(cfg, success_toast, probe_after),
            Err(err) => {
                self.net_config_error = Some(err.clone());
                self.push_toast(err);
                false
            }
        }
    }

    /// Tests connectivity for the current unsaved `net_draft` without mutating saved settings.
    pub fn test_net_draft_connectivity(&mut self) {
        if self.net_draft.probe_testing {
            return;
        }
        let base = self.api.net().config();
        let cfg = match self.net_draft.build_validated_config(&base) {
            Ok(cfg) => cfg,
            Err(err) => {
                self.net_config_error = Some(err);
                return;
            }
        };
        self.net_config_error = None;
        self.net_draft.probe_testing = true;
        self.net_draft.probe_result = None;
        let inbox = self.global_inbox.clone();
        self.rt.spawn(async move {
            let tmp_client = rc_net::NetClient::new(cfg);
            let res = match tokio::time::timeout(
                std::time::Duration::from_secs(12),
                tmp_client.probe_connectivity(),
            )
            .await
            {
                Ok(Ok(ms)) => Ok(format!("Соединение работает ({ms} ms)")),
                Ok(Err(e)) => Err(format!("Проверка не пройдена: {e}")),
                Err(_) => Err("Таймаут проверки соединения (12с)".to_string()),
            };
            inbox.send(AsyncMessage::NetDraftProbeDone(res));
        });
    }

    /// Clears media cache off the UI thread and reports freed MB + any locked/skipped files.
    pub fn clear_media_cache_bg(&mut self) {
        let storage = self.api.storage();
        let inbox = self.global_inbox.clone();
        self.rt.spawn_blocking(move || {
            let report = storage.clear_media_cache_report();
            inbox.send(AsyncMessage::MediaCacheCleared(report));
        });
    }

    pub fn push_dedup_audio_toast(&mut self, msg: impl Into<String>) {
        let msg = msg.into();
        let now = Instant::now();
        if let Some((ref last_msg, last_at)) = self.last_audio_toast_key
            && *last_msg == msg
            && now.duration_since(last_at) < std::time::Duration::from_secs(10)
        {
            return;
        }
        self.last_audio_toast_key = Some((msg.clone(), now));
        self.push_toast(msg);
    }

    /// Explicitly resets corrupted local playlists after user confirmation (backup was already saved).
    pub fn reset_corrupt_local_playlists(&mut self) {
        self.local_playlists.clear();
        match self
            .api
            .storage()
            .save_local_playlists(&self.local_playlists)
        {
            Ok(()) => {
                self.local_playlists_corrupt_error = None;
                self.push_toast(
                    "Локальные плейлисты сброшены (резервная копия сохранена в SQLite).",
                );
            }
            Err(err) => {
                self.push_toast(format!("Не удалось сбросить локальные плейлисты: {err:#}"));
            }
        }
    }

    fn same_local_playlist_track(a: &Track, b: &Track) -> bool {
        if a.id != 0 && b.id != 0 {
            a.id == b.id
        } else if a.local_path.is_some() || b.local_path.is_some() {
            a.local_path == b.local_path
        } else {
            a.title == b.title && a.user.username == b.user.username
        }
    }

    pub fn create_local_playlist(&mut self, title: String, tracks: Vec<Track>) {
        if let Some(ref err) = self.local_playlists_corrupt_error {
            self.push_toast(format!(
                "Хранилище локальных плейлистов повреждено ({err}). Сначала восстанови или сбрось в Библиотеке."
            ));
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
        let lp = rc_core::LocalPlaylist::new(next_id, clean.clone(), tracks);
        self.local_playlists.insert(0, lp);
        if let Err(err) = self
            .api
            .storage()
            .save_local_playlists(&self.local_playlists)
        {
            self.local_playlists.retain(|p| p.id != next_id);
            self.push_toast(format!("Не удалось сохранить локальный плейлист: {err:#}"));
            return;
        }
        self.add_to_playlist_track = None;
        self.new_playlist_title.clear();
        self.push_toast(format!("Создан локальный плейлист: {clean}"));
    }

    pub fn add_track_to_local_playlist(&mut self, playlist_id: u64, track: Track) {
        if let Some(ref err) = self.local_playlists_corrupt_error {
            self.push_toast(format!(
                "Хранилище локальных плейлистов повреждено ({err}). Сначала восстанови или сбрось в Библиотеке."
            ));
            return;
        }
        let prev = self.local_playlists.clone();
        let Some(pl) = self
            .local_playlists
            .iter_mut()
            .find(|p| p.id == playlist_id)
        else {
            return;
        };
        if pl
            .tracks
            .iter()
            .any(|t| Self::same_local_playlist_track(t, &track))
        {
            let title = pl.title.clone();
            self.push_toast(format!("Трек уже есть в локальном плейлисте «{title}»"));
            return;
        }
        pl.tracks.push(track);
        pl.touch();
        let title = pl.title.clone();
        if let Err(err) = self
            .api
            .storage()
            .save_local_playlists(&self.local_playlists)
        {
            self.local_playlists = prev;
            self.push_toast(format!("Не удалось сохранить локальный плейлист: {err:#}"));
            return;
        }
        self.add_to_playlist_track = None;
        self.push_toast(format!("Трек добавлен в локальный плейлист «{title}»"));
    }

    pub fn remove_track_from_local_playlist(&mut self, playlist_id: u64, track_id: u64) {
        if let Some(ref err) = self.local_playlists_corrupt_error {
            self.push_toast(format!("Хранилище локальных плейлистов повреждено: {err}"));
            return;
        }
        let prev = self.local_playlists.clone();
        let Some(pl) = self
            .local_playlists
            .iter_mut()
            .find(|p| p.id == playlist_id)
        else {
            return;
        };
        pl.tracks.retain(|t| t.id != track_id);
        pl.touch();
        if let Err(err) = self
            .api
            .storage()
            .save_local_playlists(&self.local_playlists)
        {
            self.local_playlists = prev;
            self.push_toast(format!("Ошибка сохранения локального плейлиста: {err:#}"));
        }
    }

    pub fn delete_local_playlist(&mut self, playlist_id: u64) {
        if let Some(ref err) = self.local_playlists_corrupt_error {
            self.push_toast(format!("Хранилище локальных плейлистов повреждено: {err}"));
            return;
        }
        let prev = self.local_playlists.clone();
        self.local_playlists.retain(|p| p.id != playlist_id);
        if let Err(err) = self
            .api
            .storage()
            .save_local_playlists(&self.local_playlists)
        {
            self.local_playlists = prev;
            self.push_toast(format!("Ошибка удаления локального плейлиста: {err:#}"));
            return;
        }
        self.push_toast("Локальный плейлист удалён");
    }

    /// Явная синхронизация локального плейлиста в SoundCloud по кнопке пользователя.
    pub fn sync_local_playlist_to_soundcloud(&mut self, playlist_id: u64) {
        let Some(pl) = self
            .local_playlists
            .iter()
            .find(|p| p.id == playlist_id)
            .cloned()
        else {
            return;
        };
        let ids: Vec<u64> = pl
            .tracks
            .iter()
            .filter(|t| t.id != 0 && !t.is_local())
            .map(|t| t.id)
            .collect();
        self.create_playlist_with_tracks(pl.title, ids, false);
    }

    fn set_social_ui(&mut self, kind: SocialKind, id: u64, active: bool) {
        let ids = match kind {
            SocialKind::Like => &mut self.liked_ids,
            SocialKind::Follow => &mut self.followed_ids,
            SocialKind::Repost => &mut self.reposted_ids,
        };
        if active {
            ids.insert(id);
        } else {
            ids.remove(&id);
        }
    }

    pub fn refresh_initial_library(&mut self) {
        self.load_home();
        self.load_stream();
        self.load_likes();
        self.load_like_ids();
        self.load_playlists();
    }

    /// Hydrates up to 2,000 liked track IDs from `/me/track_likes/ids` so hearts are accurate everywhere.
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
                    inbox.send(AsyncMessage::LikeIdsHydrated(uid, ids, complete));
                }
                _ => {
                    inbox.send(AsyncMessage::LikeIdsHydrated(uid, HashSet::new(), false));
                }
            }
        });
    }

    pub fn home_playlist_key(playlist: &Playlist) -> String {
        playlist
            .urn
            .clone()
            .unwrap_or_else(|| format!("playlist:{}", playlist.id))
    }

    pub fn request_home_playlist_details(&mut self, playlist: &Playlist) {
        let local_art = playlist
            .artwork_url
            .as_deref()
            .is_some_and(|url| !url.is_empty())
            || playlist
                .tracks
                .iter()
                .any(|t| t.artwork_url.as_deref().is_some_and(|url| !url.is_empty()));
        if self.loading_home
            || self.home_playlist_pending >= 3
            || (local_art && playlist.track_count > 0)
        {
            return;
        }
        let key = Self::home_playlist_key(playlist);
        if !self.home_playlist_requests.insert(key.clone()) {
            return;
        }
        self.home_playlist_pending += 1;
        let epoch = self.home_playlist_epoch;
        let api = self.api.clone();
        let inbox = self.inbox.clone();
        let id = playlist.id;
        let urn = playlist.urn.clone();
        self.rt.spawn(async move {
            let result = api.get_playlist_full_ref(id, urn.as_deref()).await.ok();
            inbox.send(AsyncMessage::HomePlaylistLoaded(key, epoch, result));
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
            let res = api.get_home_shelves().await.map_err(|e| e.to_string());
            inbox.send(AsyncMessage::HomeLoaded(res));
        });
    }

    pub fn load_archive(&mut self) {
        if self.archive_loading {
            return;
        }
        let Some(profile) = self.api.current_profile() else {
            return;
        };
        let api = self.api.clone();
        let inbox = self.inbox.clone();
        self.archive_loading = true;
        self.rt.spawn(async move {
            let result = api.personal_reposts(profile.id).await.map_err(|_| {
                "SoundCloud не вернул архив репостов. Проверь подключение и вход.".to_owned()
            });
            inbox.send(AsyncMessage::RepostArchive(profile.id, result));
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
                .get_stream_feed_page(35, None)
                .await
                .map_err(|e| e.to_string());
            inbox.send(AsyncMessage::StreamLoaded(false, res));
        });
    }

    pub fn load_more_stream(&mut self) {
        if self.loading_stream {
            return;
        }
        let Some(next) = self.stream_next_href.clone() else {
            return;
        };
        self.loading_stream = true;
        let api = self.api.clone();
        let inbox = self.inbox.clone();
        self.rt.spawn(async move {
            let res = api
                .get_stream_feed_page(35, Some(&next))
                .await
                .map_err(|e| e.to_string());
            inbox.send(AsyncMessage::StreamLoaded(true, res));
        });
    }

    pub fn tick_play_all(&mut self, audio: &Arc<rc_audio::AudioEngine>) {
        let Some((generation, query, sort)) = &self.play_all_pending else {
            return;
        };
        if *generation != audio.radio_generation()
            || *query != self.likes_filter_query
            || *sort != self.likes_sort
            || self.page != NavPage::Library
            || self.library_tab != LibraryTab::Likes
        {
            self.play_all_pending = None;
        } else if !self.loading_likes {
            if self.likes_next_href.is_some() {
                self.load_more_likes();
            } else {
                self.play_all_pending = None;
                let list = self.filtered_likes_arc();
                if list.is_empty() {
                    self.push_toast("По фильтру нет треков");
                } else {
                    audio.play_queue(list.as_ref().clone(), 0);
                }
            }
        }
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
            inbox.send(AsyncMessage::LikesLoaded(false, res));
        });
    }

    pub fn load_more_likes(&mut self) {
        let Some(prof) = self.api.current_profile() else {
            return;
        };
        if self.loading_likes || prof.id == 0 {
            return;
        }
        let Some(next) = self.likes_next_href.clone() else {
            return;
        };
        self.loading_likes = true;
        let api = self.api.clone();
        let inbox = self.inbox.clone();
        self.rt.spawn(async move {
            let res = api
                .get_user_likes_page(prof.id, 60, Some(&next))
                .await
                .map_err(|e| e.to_string());
            inbox.send(AsyncMessage::LikesLoaded(true, res));
        });
    }

    pub fn load_playlists(&mut self) {
        if self.loading_playlists {
            return;
        }
        self.loading_playlists = true;
        let api = self.api.clone();
        let inbox = self.inbox.clone();
        let generation = api.session_generation();
        self.rt.spawn(async move {
            let mut res = api.get_my_playlists(30).await;
            if res
                .as_ref()
                .is_err_and(|e| e.to_string().to_lowercase().contains("timeout"))
            {
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                if generation == api.session_generation() {
                    res = api.get_my_playlists(30).await;
                }
            }
            let res = res.map_err(|e| e.to_string());
            inbox.send(AsyncMessage::PlaylistsLoaded(generation, res));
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
            let res = api.get_play_history(40).await.map_err(|e| e.to_string());
            inbox.send(AsyncMessage::HistoryLoaded(res));
        });
    }

    fn reload_offline_on_finish(&self) -> impl FnOnce(usize, usize, bool) + Send + 'static {
        let inbox = self.global_inbox.clone();
        let storage = self.api.storage();
        let runtime = self.rt.clone();
        move |_, _, _| {
            runtime.spawn_blocking(move || {
                inbox.send(AsyncMessage::OfflineListLoaded(storage.list_offline_tracks()));
            });
        }
    }

    pub fn count_missing_offline(&self, tracks: &[Track]) -> usize {
        let saved: std::collections::HashSet<u64> =
            self.offline.iter().map(|e| e.track.id).collect();
        let mut seen = std::collections::HashSet::new();
        tracks
            .iter()
            .filter(|t| t.id != 0 && seen.insert(t.id) && !saved.contains(&t.id))
            .count()
    }

    pub fn download_playlist_offline(
        &mut self,
        audio: &Arc<rc_audio::AudioEngine>,
        tracks: Vec<Track>,
        label: &str,
    ) {
        let missing = self.count_missing_offline(&tracks);
        if missing == 0 {
            self.push_toast(loc(
                "All tracks in this list are already saved offline",
                "Все треки уже скачаны для оффлайна",
            ));
            return;
        }
        if audio.download_batch_offline(tracks, self.reload_offline_on_finish()) {
            self.push_toast(format!(
                "{} {label} ({missing})",
                loc("Queued offline:", "В очереди на скачивание:")
            ));
        } else {
            self.push_toast(loc(
                "Another offline download batch is already running",
                "Уже выполняется другая пакетная загрузка",
            ));
        }
    }

    pub fn save_local_tracks_offline(&mut self, audio: &Arc<rc_audio::AudioEngine>, tracks: Vec<Track>) {
        let tracks = tracks.into_iter().filter(Track::is_local).collect();
        if !audio.download_batch_offline(tracks, self.reload_offline_on_finish()) {
            self.push_toast(loc("Already saved or another batch is active", "Уже сохранено или есть активная очередь"));
        }
    }

    pub fn retry_offline_downloads(&mut self, audio: &Arc<rc_audio::AudioEngine>) {
        if !audio.retry_batch_download(self.reload_offline_on_finish()) {
            self.push_toast(loc("No downloads to retry", "Нет загрузок для повтора"));
        }
    }

    pub fn verify_offline_files(&self) {
        let storage = self.api.storage();
        let inbox = self.global_inbox.clone();
        self.rt.spawn_blocking(move || {
            inbox.send(AsyncMessage::OfflineFilesChecked(
                storage.verify_offline_files().map_err(|error| error.to_string()),
            ));
            inbox.send(AsyncMessage::OfflineListLoaded(storage.list_offline_tracks()));
        });
    }

    pub fn reload_offline_list(&mut self) {
        let storage = self.api.storage();
        let inbox = self.global_inbox.clone();
        self.rt.spawn_blocking(move || {
            let entries = storage.list_offline_tracks();
            inbox.send(AsyncMessage::OfflineListLoaded(entries));
        });
    }

    /// Removes an offline track checking actual filesystem deletion results and reporting freed bytes or error.
    pub fn remove_offline_track(&mut self, track_id: u64) {
        let size_bytes = self
            .offline
            .iter()
            .find(|e| e.track.id == track_id)
            .and_then(|e| std::fs::metadata(&e.file_path).ok().map(|m| m.len()))
            .unwrap_or(0);
        match self.api.storage().remove_offline_track(track_id) {
            Ok(()) => {
                self.offline.retain(|e| e.track.id != track_id);
                self.rebuild_offline_cache();
                if size_bytes > 0 {
                    let mb = size_bytes as f64 / (1024.0 * 1024.0);
                    self.push_toast(format!(
                        "{} ({:.1} MB)",
                        loc(
                            "Removed offline track, freed",
                            "Трек удалён из оффлайна, освобождено"
                        ),
                        mb
                    ));
                } else {
                    self.push_toast(loc("Removed from offline", "Трек удалён из оффлайна"));
                }
            }
            Err(err) => {
                self.push_toast(format!(
                    "{}: {err}",
                    loc(
                        "Failed to delete offline file (kept in list)",
                        "Не удалось удалить файл (оставлен в списке)"
                    )
                ));
            }
        }
    }

    fn cancel_search(&mut self) {
        self.search_seq = self.search_seq.wrapping_add(1);
        if let Some(task) = self.search_task.take() {
            task.abort();
        }
    }

    pub fn notify_search_edited(&mut self) {
        self.cancel_search();
        self.loading_search = false;
        let q = self.search_query.trim();
        if q.chars().count() < 2 {
            self.show_search_preview = false;
            self.live_search_loading = false;
            self.live_search_last_edit = None;
            self.live_search_sent_query.clear();
            return;
        }
        self.show_search_preview = true;
        if q == self.live_search_sent_query && self.live_search_results.query == q {
            self.live_search_loading = false;
            self.live_search_last_edit = None;
            return;
        }
        self.live_search_last_edit = Some(Instant::now());
    }

    /// Запускает живой поиск с debounce 240 мс при вводе текста.
    pub fn tick_live_search(&mut self) {
        let Some(t) = self.live_search_last_edit else {
            return;
        };
        if t.elapsed().as_millis() < 240 {
            return;
        }
        self.live_search_last_edit = None;
        let q = self.search_query.trim().to_string();
        if q.chars().count() < 2 {
            self.live_search_loading = false;
            return;
        }
        if q == self.live_search_sent_query && self.live_search_results.query == q {
            self.live_search_loading = false;
            return;
        }
        self.live_search_seq = self.live_search_seq.wrapping_add(1);
        let seq = self.live_search_seq;
        self.live_search_sent_query = q.clone();
        self.live_search_loading = true;
        let api = self.api.clone();
        let inbox = self.inbox.clone();
        if let Some(task) = self.live_search_task.take() {
            task.abort();
        }
        self.live_search_task = Some(self.rt.spawn(async move {
            let res = crate::search::search_cloud(&api, &q, true)
                .await
                .map_err(|e| e.to_string());
            inbox.send(AsyncMessage::LiveSearchLoaded(seq, q, res));
        }));
    }

    pub fn run_search(&mut self) {
        let q = self.search_query.trim().to_string();
        if q.is_empty() {
            return;
        }
        // Smart URL detection: pasting any SoundCloud link opens it directly via `/resolve`!
        let low = q.to_ascii_lowercase();
        if low.contains("soundcloud.com/") || low.contains("on.soundcloud.com/") {
            self.resolve_and_open_url(&q);
            return;
        }
        self.recent_searches.retain(|s| s != &q);
        self.recent_searches.insert(0, q.clone());
        self.recent_searches.truncate(8);
        {
            let st = self.api.storage();
            let q_hist = q.clone();
            self.rt.spawn_blocking(move || {
                let _ = st.push_search_history(&q_hist);
            });
        }
        self.cancel_search();
        self.show_search_preview = false;
        self.live_search_last_edit = None;
        self.live_search_loading = false;
        if let Some(task) = self.live_search_task.take() {
            task.abort();
        }
        self.navigate_to(NavPage::Search);
        self.loading_search = true;
        self.search_results = SearchResults::default();
        self.library_search_results = Arc::default();
        let seq = self.search_seq;
        let api = self.api.clone();
        let inbox = self.inbox.clone();
        let sources = [self.offline_queue_arc(), self.local_tracks_arc()];
        let query = q.clone();
        let local_inbox = self.inbox.clone();
        self.rt.spawn_blocking(move || {
            let library = crate::search::library_matches(&query, sources, 30);
            local_inbox.send(AsyncMessage::LocalSearchLoaded(seq, library));
        });
        self.search_task = Some(self.rt.spawn(async move {
            let result = crate::search::search_cloud(&api, &q, false).await.map_err(|e| e.to_string());
            inbox.send(AsyncMessage::SearchLoaded(seq, q, result));
        }));
    }

    pub fn resolve_and_open_url(&mut self, url: &str) {
        let u = url.trim().to_string();
        if u.is_empty() {
            return;
        }
        self.show_search_preview = false;
        self.loading_search = true;
        self.push_toast(loc(
            "Opening SoundCloud link...",
            "Открываем ссылку SoundCloud...",
        ));
        let api = self.api.clone();
        let inbox = self.inbox.clone();
        self.rt.spawn(async move {
            let res = api.resolve_url(&u).await.map_err(|e| e.to_string());
            inbox.send(AsyncMessage::ResolvedUrlLoaded(res));
        });
    }

    pub fn push_nav_snapshot(&mut self) {
        self.navigation_epoch = self.navigation_epoch.wrapping_add(1);
        let snap = NavSnapshot {
            page: self.page,
            library_tab: self.library_tab,
            track_detail: self.current_track_detail.clone(),
            artist: self.current_artist.clone(),
            artist_id: self
                .current_artist_id
                .or_else(|| self.current_artist.as_ref().map(|a| a.profile.id)),
            playlist: self.current_playlist.clone(),
            playlist_id: self
                .current_playlist_target
                .as_ref()
                .map(|(id, _)| *id)
                .or_else(|| self.current_playlist.as_ref().map(|p| p.id)),
            playlist_urn: self
                .current_playlist_target
                .as_ref()
                .and_then(|(_, urn)| urn.clone())
                .or_else(|| self.current_playlist.as_ref().and_then(|p| p.urn.clone())),
            scroll_y: self.current_scroll_y,
        };
        self.nav_back.push(snap);
        if self.nav_back.len() > 40 {
            self.nav_back.remove(0);
        }
        self.nav_forward.clear();
        self.current_scroll_y = 0.0;
        self.pending_scroll_restore = Some(0.0);
    }

    pub fn navigate_to(&mut self, target: NavPage) {
        if self.page == target {
            return;
        }
        self.push_nav_snapshot();
        self.page = target;
        if target == NavPage::Friends && self.social.followings.is_empty() && !self.loading_social {
            self.load_social();
        }
        if target == NavPage::Reels
            && !self.loading_reels
            && (self.reels_tracks.is_empty()
                || self
                    .reels_updated_at
                    .is_some_and(|t| t.elapsed().as_secs() >= 900))
        {
            self.load_reels(false);
        }
    }

    pub fn can_go_back(&self) -> bool {
        !self.nav_back.is_empty()
    }

    pub fn can_go_forward(&self) -> bool {
        !self.nav_forward.is_empty()
    }

    fn apply_restored_snapshot(&mut self, restored: NavSnapshot) {
        self.page = restored.page;
        self.library_tab = restored.library_tab;
        self.current_track_detail = restored.track_detail;
        self.current_artist = restored.artist;
        self.current_artist_id = restored.artist_id;
        self.current_playlist = restored.playlist;
        self.current_playlist_target = restored.playlist_id.map(|id| (id, restored.playlist_urn));
        self.playlist_filter_cache = None;
        self.pending_scroll_restore = Some(restored.scroll_y);
        self.current_scroll_y = restored.scroll_y;

        // Reload incomplete pages automatically if the user navigated away before loading finished.
        if self.page == NavPage::Artist
            && self.current_artist.is_none()
            && let Some(uid) = self.current_artist_id
        {
            self.fetch_artist_for_current_epoch(uid);
        }
        if self.page == NavPage::PlaylistDetail
            && self.current_playlist.is_none()
            && let Some((pid, urn)) = self.current_playlist_target.clone()
        {
            self.fetch_playlist_for_current_epoch(pid, urn);
        }
    }

    fn make_current_nav_snapshot(&self) -> NavSnapshot {
        NavSnapshot {
            page: self.page,
            library_tab: self.library_tab,
            track_detail: self.current_track_detail.clone(),
            artist: self.current_artist.clone(),
            artist_id: self
                .current_artist_id
                .or_else(|| self.current_artist.as_ref().map(|a| a.profile.id)),
            playlist: self.current_playlist.clone(),
            playlist_id: self
                .current_playlist_target
                .as_ref()
                .map(|(id, _)| *id)
                .or_else(|| self.current_playlist.as_ref().map(|p| p.id)),
            playlist_urn: self
                .current_playlist_target
                .as_ref()
                .and_then(|(_, urn)| urn.clone())
                .or_else(|| self.current_playlist.as_ref().and_then(|p| p.urn.clone())),
            scroll_y: self.current_scroll_y,
        }
    }

    pub fn go_back(&mut self) {
        let Some(prev) = self.nav_back.pop() else {
            return;
        };
        self.navigation_epoch = self.navigation_epoch.wrapping_add(1);
        self.loading_artist = false;
        self.loading_playlist_detail = false;
        let cur = self.make_current_nav_snapshot();
        self.nav_forward.push(cur);
        self.apply_restored_snapshot(prev);
    }

    pub fn go_forward(&mut self) {
        let Some(next) = self.nav_forward.pop() else {
            return;
        };
        self.navigation_epoch = self.navigation_epoch.wrapping_add(1);
        self.loading_artist = false;
        self.loading_playlist_detail = false;
        let cur = self.make_current_nav_snapshot();
        self.nav_back.push(cur);
        self.apply_restored_snapshot(next);
    }

    pub fn save_prefs(&self) {
        let st = self.api.storage();
        let prefs = self.prefs.clone();
        self.rt.spawn_blocking(move || {
            let _ = st.set_json("app_prefs_v1", &prefs);
        });
    }

    pub fn rescan_local_tracks(&mut self) {
        self.rescan_local_tracks_inner(false);
    }

    pub fn rescan_local_tracks_notify(&mut self) {
        self.rescan_local_tracks_inner(true);
    }

    fn rescan_local_tracks_inner(&mut self, notify: bool) {
        self.local_scan = self.local_scan.wrapping_add(1);
        let scan = self.local_scan;
        let folders = self.prefs.local_music_folders.clone();
        let storage = self.api.storage();
        let inbox = self.global_inbox.clone();
        self.rt.spawn_blocking(move || {
            let tracks = storage.scan_local_music_folders(&folders);
            inbox.send(AsyncMessage::LocalTracksLoaded(scan, tracks, notify));
        });
    }

    pub fn load_social(&mut self) {
        let Some(prof) = self.api.current_profile() else {
            return;
        };
        if self.loading_social || prof.id == 0 {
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
            inbox.send(AsyncMessage::SocialLoaded(res));
        });
    }

    pub fn open_friend_activity(&mut self, friend: UserProfile) {
        let uid = friend.id;
        self.selected_friend = Some(friend);
        self.loading_friend_activity = true;
        let api = self.api.clone();
        let inbox = self.inbox.clone();
        self.rt.spawn(async move {
            let res = api
                .get_friend_activity(uid)
                .await
                .map_err(|e| e.to_string());
            inbox.send(AsyncMessage::FriendActivityLoaded(uid, res));
        });
    }

    pub fn load_reels(&mut self, append: bool) {
        if self.loading_reels {
            return;
        }
        if self.reels_retry.is_some_and(|at| Instant::now() < at) {
            return;
        }
        self.loading_reels = true;
        let round = self.reels_round;
        self.reels_round = round.wrapping_add(1);
        let mut seeds: Vec<u64> = self
            .reels_tracks
            .iter()
            .rev()
            .take(24)
            .map(|t| t.id)
            .collect();
        seeds.extend(self.likes.iter().take(80).map(|t| t.id));
        let mut exclude: HashSet<u64> = self.reels_tracks.iter().map(|t| t.id).collect();
        exclude.extend(self.reels_recent.iter().copied());
        exclude.extend(self.liked_ids.iter().copied());
        let api = self.api.clone();
        let inbox = self.inbox.clone();
        self.rt.spawn(async move {
            seeds.extend(
                api.storage()
                    .list_play_history()
                    .into_iter()
                    .take(40)
                    .map(|r| r.track_id),
            );
            let mut ids = HashSet::new();
            seeds.retain(|id| *id != 0 && *id < (1u64 << 63) && ids.insert(*id));
            let nonce = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos() as u64
                ^ round as u64;
            use std::hash::{BuildHasher, RandomState};
            let random = RandomState::new();
            seeds.sort_by_cached_key(|id| random.hash_one((nonce, *id)));
            let res = api
                .get_discovery_reels(&seeds, &exclude, 20)
                .await
                .map(|mut tracks| {
                    tracks.sort_by_cached_key(|t| random.hash_one((t.id, nonce)));
                    tracks
                })
                .map_err(|e| e.to_string());
            inbox.send(AsyncMessage::ReelsLoaded(append, res));
        });
    }

    pub fn toggle_follow(&mut self, user_id: u64, username: &str) {
        let Some(account) = self.api.current_profile() else {
            return;
        };
        if user_id == 0 {
            return;
        }
        let kind = SocialKind::Follow;
        if !self.social_pending.insert((kind, user_id)) {
            return;
        }
        let now_follow = !self.followed_ids.contains(&user_id);
        self.set_social_ui(kind, user_id, now_follow);
        let msg = if now_follow {
            format!("{}: {}", loc("Subscribed to", "Подписка на"), username)
        } else {
            format!("{}: {}", loc("Unsubscribed from", "Отписка от"), username)
        };
        let api = self.api.clone();
        let inbox = self.inbox.clone();
        let username = username.to_owned();
        self.rt.spawn(async move {
            let result = api
                .set_follow_user(account.id, user_id, now_follow)
                .await
                .map_err(|e| {
                    if e.downcast_ref::<rc_core::ApiError>()
                        .is_some_and(rc_core::ApiError::is_security_challenge)
                    {
                        inbox.send(AsyncMessage::SecurityChallenge(ChallengeAction::Follow {
                            account_id: account.id,
                            user_id,
                            username,
                            desired: now_follow,
                        }));
                        return CHALLENGE_ERR_SENTINEL.to_string();
                    }
                    format!("Ошибка подписки: {e}")
                });
            if result.is_ok() {
                inbox.send(AsyncMessage::Toast(msg));
            }
            inbox.send(AsyncMessage::SocialUpdated(
                account.id, kind, user_id, now_follow, None, result,
            ));
        });
    }

    pub fn toggle_repost(&mut self, track: &Track) {
        let Some(account) = self.api.current_profile() else {
            return;
        };
        if track.id == 0 || track.is_local() {
            return;
        }
        let kind = SocialKind::Repost;
        if !self.social_pending.insert((kind, track.id)) {
            return;
        }
        let now_rep = !self.reposted_ids.contains(&track.id);
        self.set_social_ui(kind, track.id, now_rep);
        let message = if now_rep {
            loc("Reposted to your profile", "Репост опубликован")
        } else {
            loc("Repost removed", "Репост снят")
        };
        let api = self.api.clone();
        let tid = track.id;
        let track_clone = track.clone();
        let inbox = self.inbox.clone();
        self.rt.spawn(async move {
            let result = api
                .set_track_repost(account.id, tid, now_rep)
                .await
                .map_err(|e| {
                    if e.downcast_ref::<rc_core::ApiError>()
                        .is_some_and(rc_core::ApiError::is_security_challenge)
                    {
                        inbox.send(AsyncMessage::SecurityChallenge(ChallengeAction::Repost {
                            account_id: account.id,
                            track: Box::new(track_clone),
                            desired: now_rep,
                        }));
                        return CHALLENGE_ERR_SENTINEL.to_string();
                    }
                    format!("Ошибка репоста: {e}")
                });
            if result.is_ok() {
                inbox.send(AsyncMessage::Toast(message.to_owned()));
            }
            inbox.send(AsyncMessage::SocialUpdated(
                account.id, kind, tid, now_rep, None, result,
            ));
        });
    }

    pub fn post_comment(&mut self, track_id: u64, body: String, timestamp_ms: u64) {
        let clean = body.trim().to_string();
        if clean.is_empty() || track_id == 0 {
            return;
        }
        let api = self.api.clone();
        let inbox = self.inbox.clone();
        let account_id = api.current_profile().map(|p| p.id);
        self.rt.spawn(async move {
            let res = api
                .post_track_comment(track_id, &clean, timestamp_ms)
                .await
                .map_err(|e| {
                    if e.downcast_ref::<rc_core::ApiError>()
                        .is_some_and(rc_core::ApiError::is_security_challenge)
                        && let Some(account_id) = account_id
                    {
                        inbox.send(AsyncMessage::SecurityChallenge(ChallengeAction::Comment {
                            account_id,
                            track_id,
                            body: clean.clone(),
                            timestamp_ms,
                        }));
                        return CHALLENGE_ERR_SENTINEL.to_string();
                    }
                    e.to_string()
                });
            inbox.send(AsyncMessage::CommentPosted(track_id, res));
        });
    }

    pub fn create_playlist_with_tracks(
        &mut self,
        title: String,
        track_ids: Vec<u64>,
        public: bool,
    ) {
        let clean = title.trim().to_string();
        if clean.is_empty() || self.playlist_create_pending {
            return;
        }
        self.playlist_create_pending = true;
        let api = self.api.clone();
        let inbox = self.inbox.clone();
        let account_id = api.current_profile().map(|p| p.id);
        let msg = format!("{}: {}", loc("Playlist created", "Плейлист создан"), clean);
        self.rt.spawn(async move {
            let res = api
                .create_playlist(&clean, &track_ids, public)
                .await
                .map_err(|e| {
                    if e.downcast_ref::<rc_core::ApiError>()
                        .is_some_and(rc_core::ApiError::is_security_challenge)
                        && let Some(account_id) = account_id
                    {
                        inbox.send(AsyncMessage::SecurityChallenge(ChallengeAction::Playlist {
                            account_id,
                            title: clean.clone(),
                            tracks: track_ids.clone(),
                            public,
                        }));
                        return CHALLENGE_ERR_SENTINEL.to_string();
                    }
                    e.to_string()
                });
            inbox.send(AsyncMessage::PlaylistMutated(res, msg));
        });
    }

    pub fn add_track_to_playlist(&mut self, playlist_id: u64, track_id: u64) {
        if playlist_id == 0 || track_id == 0 {
            return;
        }
        let api = self.api.clone();
        let inbox = self.inbox.clone();
        let account_id = api.current_profile().map(|p| p.id);
        self.rt.spawn(async move {
            let res = api
                .edit_playlist_track(playlist_id, track_id, true)
                .await
                .map_err(|e| {
                    if e.downcast_ref::<rc_core::ApiError>()
                        .is_some_and(rc_core::ApiError::is_security_challenge)
                        && let Some(account_id) = account_id
                    {
                        inbox.send(AsyncMessage::SecurityChallenge(
                            ChallengeAction::EditPlaylist {
                                account_id,
                                playlist_id,
                                track_id,
                                add: true,
                            },
                        ));
                        return CHALLENGE_ERR_SENTINEL.to_string();
                    }
                    e.to_string()
                });
            inbox.send(AsyncMessage::PlaylistMutated(
                res,
                loc("Track added to playlist", "Трек добавлен в плейлист").to_string(),
            ));
        });
    }

    pub fn remove_track_from_playlist(&mut self, playlist_id: u64, track_id: u64) {
        if playlist_id == 0 || track_id == 0 {
            return;
        }
        let api = self.api.clone();
        let inbox = self.inbox.clone();
        let account_id = api.current_profile().map(|p| p.id);
        self.rt.spawn(async move {
            let res = api
                .edit_playlist_track(playlist_id, track_id, false)
                .await
                .map_err(|e| {
                    if e.downcast_ref::<rc_core::ApiError>()
                        .is_some_and(rc_core::ApiError::is_security_challenge)
                        && let Some(account_id) = account_id
                    {
                        inbox.send(AsyncMessage::SecurityChallenge(
                            ChallengeAction::EditPlaylist {
                                account_id,
                                playlist_id,
                                track_id,
                                add: false,
                            },
                        ));
                        return CHALLENGE_ERR_SENTINEL.to_string();
                    }
                    e.to_string()
                });
            inbox.send(AsyncMessage::PlaylistMutated(
                res,
                loc("Track removed from playlist", "Трек удалён из плейлиста").to_string(),
            ));
        });
    }

    pub fn delete_playlist_by_id(&mut self, playlist_id: u64) {
        if playlist_id == 0 {
            return;
        }
        let api = self.api.clone();
        let inbox = self.inbox.clone();
        let account_id = api.current_profile().map(|p| p.id);
        self.rt.spawn(async move {
            let res = api.delete_playlist(playlist_id).await.map_err(|e| {
                if e.downcast_ref::<rc_core::ApiError>()
                    .is_some_and(rc_core::ApiError::is_security_challenge)
                    && let Some(account_id) = account_id
                {
                    inbox.send(AsyncMessage::SecurityChallenge(
                        ChallengeAction::DeletePlaylist {
                            account_id,
                            playlist_id,
                        },
                    ));
                    return CHALLENGE_ERR_SENTINEL.to_string();
                }
                e.to_string()
            });
            inbox.send(AsyncMessage::PlaylistDeleted(playlist_id, res));
        });
    }

    pub fn copy_share_card_to_clipboard(
        &mut self,
        track: &Track,
        position_secs: f64,
        duration_secs: f64,
    ) {
        let trk = track.clone();
        let api = self.api.clone();
        let wf = self.waveforms.get(&track.id).cloned().unwrap_or_default();
        let prog = if duration_secs > 0.1 {
            (position_secs / duration_secs).clamp(0.0, 1.0) as f32
        } else {
            0.35
        };
        let ts_str = crate::widgets::format_time_secs(position_secs);
        let inbox = self.inbox.clone();
        self.rt.spawn(async move {
            let art_bytes = if let Some(u) = trk.best_artwork_url() {
                api.fetch_image_bytes(&u).await.ok().map(|b| b.to_vec())
            } else {
                None
            };
            let card = crate::views::stats_view::render_share_track_card(
                &trk.title,
                trk.user.display_name(),
                &ts_str,
                &wf,
                prog,
                art_bytes.as_deref(),
            );
            let msg = match crate::win_dwm::copy_rgba_image_to_clipboard(&card) {
                Ok(()) => loc(
                    "Track card copied to clipboard (Ctrl+V in Discord/Telegram)!",
                    "Карточка трека скопирована в буфер (жми Ctrl+V в TG / Discord)!",
                )
                .to_string(),
                Err(e) => format!("Clipboard error: {e}"),
            };
            inbox.send(AsyncMessage::Toast(msg));
        });
    }

    pub fn delete_recent_search(&mut self, query: &str) {
        let _ = self.api.storage().delete_search_history_item(query);
        self.recent_searches = self.api.storage().get_search_history(8);
    }

    /// Runs step-by-step connection diagnostics (DoH -> TCP -> TLS API -> TLS Audio CDN -> HTTP).
    pub fn run_diagnostics(&mut self) {
        if self.diag_running {
            return;
        }
        self.diag_running = true;
        let net = self.api.net();
        let inbox = self.inbox.clone();
        self.rt.spawn(async move {
            let report = net.run_connection_diagnostics().await;
            inbox.send(AsyncMessage::DiagnosticsDone(report));
        });
    }

    /// Background 10-minute route & CDN auto-refresh (skipped during Game Mode).
    pub fn tick_route_auto_refresh(&mut self, game_mode: bool) {
        if game_mode || !self.api.net().config().auto_refresh_routes {
            return;
        }
        if self.last_route_refresh.elapsed() >= std::time::Duration::from_secs(600) {
            self.last_route_refresh = Instant::now();
            self.refresh_routes_bg();
        }
    }

    pub fn refresh_routes_bg(&mut self) {
        let net = self.api.net();
        let storage = self.api.storage();
        let inbox = self.inbox.clone();
        self.rt.spawn(async move {
            match net.refresh_routes().await {
                Ok(ms) => {
                    let cache = net.export_strategy_cache();
                    let _ = storage.set_json("net_strategy_cache_v1", &cache);
                    inbox.send(AsyncMessage::Toast(format!(
                        "{} ({ms} ms)",
                        loc("Routes refreshed", "Маршруты обновлены")
                    )));
                }
                Err(e) => {
                    inbox.send(AsyncMessage::Toast(format!(
                        "{}: {e}",
                        loc("Route refresh failed", "Ошибка обновления маршрутов")
                    )));
                }
            }
        });
    }

    /// Starts an instant radio station seeded from `track` via SoundCloud related tracks.
    /// Inserts recommendations in exact API order (`[B, C, D]`) guarded by `radio_generation`.
    pub fn start_track_radio(&mut self, track: Track, audio: Arc<rc_audio::AudioEngine>) {
        audio.play_single(track.clone());
        let radio_gen = audio.radio_generation();
        self.push_toast(format!(
            "{}: {}",
            loc("Starting Radio", "Запускаем радио"),
            track.title
        ));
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
                Ok(_) => {
                    inbox.send(AsyncMessage::Toast(
                        loc(
                            "No related tracks found for radio",
                            "Похожие треки для радио не найдены",
                        )
                        .to_string(),
                    ));
                }
                Err(e) => {
                    inbox.send(AsyncMessage::Toast(format!(
                        "{}: {e}",
                        loc("Radio error", "Ошибка загрузки радио")
                    )));
                }
            }
        });
    }

    pub fn open_track_hero(&mut self, track: Track) {
        let tid = track.id;
        let _ = self.request_waveform(&track);
        let _ = self.request_comments(tid);
        self.push_nav_snapshot();
        self.current_track_detail = Some(Arc::new(track));
        self.page = NavPage::TrackDetail;
    }

    fn fetch_artist_for_current_epoch(&mut self, user_id: u64) {
        self.loading_artist = true;
        let epoch = self.navigation_epoch;
        let api = self.api.clone();
        let inbox = self.inbox.clone();
        self.rt.spawn(async move {
            let res = api
                .get_artist_page(user_id)
                .await
                .map_err(|e| e.to_string());
            inbox.send(AsyncMessage::ArtistLoaded(epoch, res));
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
        self.fetch_artist_for_current_epoch(user_id);
    }

    pub fn open_playlist(&mut self, playlist_id: u64) {
        self.open_playlist_internal(playlist_id, None);
    }

    pub fn open_playlist_ref(&mut self, pl: &Playlist) {
        self.open_playlist_internal(pl.id, pl.urn.clone());
    }

    fn fetch_playlist_for_current_epoch(&mut self, playlist_id: u64, urn: Option<String>) {
        self.loading_playlist_detail = true;
        let epoch = self.navigation_epoch;
        let api = self.api.clone();
        let inbox = self.inbox.clone();
        self.rt.spawn(async move {
            let res = api
                .get_playlist_full_ref(playlist_id, urn.as_deref())
                .await
                .map_err(|e| e.to_string());
            inbox.send(AsyncMessage::PlaylistFullLoaded(epoch, res));
        });
    }

    fn open_playlist_internal(&mut self, playlist_id: u64, urn: Option<String>) {
        if playlist_id == 0 && urn.as_deref().is_none_or(str::is_empty) {
            return;
        }
        self.push_nav_snapshot();
        self.page = NavPage::PlaylistDetail;
        self.current_playlist = None;
        self.current_playlist_target = Some((playlist_id, urn.clone()));
        self.playlist_filter_cache = None;
        self.fetch_playlist_for_current_epoch(playlist_id, urn);
    }

    pub fn challenge_window_open(&self) -> bool {
        self.challenge_task.is_some()
    }

    /// Opens the app's own PAC-bridged SoundCloud window where DataDome verification or
    /// the refused action is completed without bypassing the anti-block bridge.
    pub fn open_challenge_window(&mut self) {
        if self.challenge_window_open() {
            return;
        }
        let Some(action) = self.security_challenge.take() else {
            return;
        };
        let link = match &action {
            ChallengeAction::Like { track, .. } | ChallengeAction::Repost { track, .. } => {
                track.permalink_url.clone()
            }
            _ => None,
        }
        .filter(|url| {
            url.starts_with("https://soundcloud.com/") && rc_core::ipc::is_soundcloud_url(url)
        })
        .unwrap_or_else(|| "https://soundcloud.com/".into());
        let like_target = match &action {
            ChallengeAction::Like { track, desired, .. } => Some((track.id, *desired)),
            _ => None,
        };
        let api = self.api.clone();
        let epoch = self.inbox_epoch;
        let inbox = self.inbox.clone();
        let task = self.rt.spawn(async move {
            let result = match like_target {
                Some((track_id, desired)) => api
                    .run_like_challenge_window(&link, track_id, desired)
                    .await
                    .map_err(|e| format!("{e:#}")),
                None => api
                    .run_challenge_window(&link)
                    .await
                    .map_err(|e| format!("{e:#}")),
            };
            inbox.send(AsyncMessage::ChallengeWindowClosed(epoch, action, result));
        });
        self.challenge_task = Some(task.abort_handle());
    }

    pub fn check_challenged_like(&mut self) {
        let Some(ChallengeAction::Like {
            account_id,
            track,
            desired,
            ..
        }) = self.security_challenge.clone()
        else {
            return;
        };
        if !self.social_pending.insert((SocialKind::Like, track.id)) {
            return;
        }
        let api = self.api.clone();
        let inbox = self.inbox.clone();
        self.rt.spawn(async move {
            let result = api.confirm_track_like(account_id, track.id, desired).await
                .map_err(|error| error.to_string());
            inbox.send(AsyncMessage::LikeChecked(account_id, track, desired, result));
        });
    }

    pub fn cancel_challenge_window(&mut self) {
        if let Some(task) = self.challenge_task.take() {
            task.abort();
        }
    }

    fn apply_confirmed_like(&mut self, track: &Track, desired: bool) {
        self.last_failed_like = None;
        self.set_social_ui(SocialKind::Like, track.id, desired);
        if !desired {
            self.likes.retain(|t| t.id != track.id);
        } else if !self.likes.iter().any(|t| t.id == track.id) {
            self.likes.insert(0, track.clone());
        }
        self.likes_revision = self.likes_revision.wrapping_add(1);
    }

    pub fn is_like_pending(&self, track_id: u64) -> bool {
        self.social_pending.contains(&(SocialKind::Like, track_id))
    }

    pub fn retry_last_failed_like(&mut self) {
        if let Some((track, desired)) = self.last_failed_like.take() {
            if self.social_pending.contains(&(SocialKind::Like, track.id)) {
                self.last_failed_like = Some((track, desired));
            } else if self.liked_ids.contains(&track.id) != desired {
                self.toggle_like(&track);
            }
        }
    }

    pub fn toggle_like(&mut self, track: &Track) {
        if track.is_local() || track.id == 0 {
            self.push_toast(loc(
                "Only SoundCloud tracks can be liked",
                "Лайк доступен только для треков SoundCloud",
            ));
            return;
        }
        let Some(prof) = self.api.current_profile() else {
            self.push_toast(loc(
                "Sign in to SoundCloud to like tracks",
                "Войдите в аккаунт SoundCloud, чтобы ставить лайки",
            ));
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
                .map(|pos| (pos, self.likes.remove(pos)));
            self.likes_revision = self.likes_revision.wrapping_add(1);
            r
        };

        let api = self.api.clone();
        let tid = track.id;
        let track = track.clone();
        let inbox = self.inbox.clone();
        self.rt.spawn(async move {
            let result = api
                .set_track_like_with_url(
                    prof.id,
                    tid,
                    now_liked,
                    track.permalink_url.as_deref(),
                )
                .await
                .map_err(|e| {
                    if let Some(api_err) = e.downcast_ref::<rc_core::ApiError>() {
                        match api_err {
                            rc_core::ApiError::SecurityChallenge { .. } => {
                                let reason =
                                    "DataDome запросил проверку безопасности (HTTP 403)".to_string();
                                tracing::warn!(
                                    track_id = tid,
                                    desired = now_liked,
                                    "Like rejected by DataDome security challenge (HTTP 403)"
                                );
                                inbox.send(AsyncMessage::SecurityChallenge(ChallengeAction::Like {
                                    account_id: prof.id,
                                    track: Box::new(track),
                                    desired: now_liked,
                                    is_datadome: true,
                                    reason,
                                }));
                                return CHALLENGE_ERR_SENTINEL.to_string();
                            }
                            rc_core::ApiError::Forbidden { detail, .. } => {
                                let reason = if detail.is_empty() {
                                    "HTTP 403 Forbidden".to_string()
                                } else {
                                    format!(
                                        "HTTP 403 Forbidden: {}",
                                        rc_ui_core::perf::sanitize_diagnostic_text(detail)
                                    )
                                };
                                tracing::warn!(
                                    track_id = tid,
                                    desired = now_liked,
                                    reason = %reason,
                                    "Like rejected with HTTP 403 Forbidden"
                                );
                                inbox.send(AsyncMessage::SecurityChallenge(ChallengeAction::Like {
                                    account_id: prof.id,
                                    track: Box::new(track),
                                    desired: now_liked,
                                    is_datadome: false,
                                    reason,
                                }));
                                return CHALLENGE_ERR_SENTINEL.to_string();
                            }
                            _ => {}
                        }
                    }
                    let safe_err = rc_ui_core::perf::sanitize_diagnostic_text(&format!("{e}"));
                    tracing::warn!(
                        track_id = tid,
                        desired = now_liked,
                        error = %safe_err,
                        "Like mutation failed"
                    );
                    format!("Ошибка синхронизации лайка: {e}")
                });
            inbox.send(AsyncMessage::SocialUpdated(
                prof.id, kind, tid, now_liked, removed, result,
            ));
        });
    }

    pub fn request_waveform<'a>(&'a mut self, track: &Track) -> Option<&'a [f32]> {
        if self.waveforms.contains_key(&track.id) {
            return self.waveforms.get(&track.id).map(|v| v.as_slice());
        }
        if self
            .waveforms_retry_after
            .get(&track.id)
            .is_some_and(|until| Instant::now() < *until)
        {
            return None;
        }
        if let Some(ref wf_url) = track.waveform_url
            && !wf_url.is_empty()
            && self.waveforms_pending.insert(track.id)
        {
            let api = self.api.clone();
            let inbox = self.inbox.clone();
            let tid = track.id;
            let url = wf_url.clone();
            self.rt.spawn(async move {
                let res = api.fetch_waveform(tid, &url, 150).await.ok();
                inbox.send(AsyncMessage::WaveformLoaded(tid, res));
            });
        }
        None
    }

    pub fn request_comments(&mut self, track_id: u64) -> Option<&[TrackComment]> {
        if self.comments.contains_key(&track_id) {
            return self.comments.get(&track_id).map(|v| v.as_slice());
        }
        if self
            .comments_retry_after
            .get(&track_id)
            .is_some_and(|until| Instant::now() < *until)
        {
            return None;
        }
        if track_id != 0 && self.comments_pending.insert(track_id) {
            let api = self.api.clone();
            let inbox = self.inbox.clone();
            self.rt.spawn(async move {
                let res = api.fetch_track_comments(track_id, 60).await.ok();
                inbox.send(AsyncMessage::CommentsLoaded(track_id, res));
            });
        }
        None
    }

    pub fn ensure_lyrics_for_track(&mut self, track: &Track, force_refresh: bool) {
        if !force_refresh
            && self.lyrics_track_id == track.id
            && (self.lyrics_loading || self.current_lyrics.is_some())
        {
            return;
        }
        let switched = self.lyrics_track_id != track.id;
        self.lyrics_track_id = track.id;
        self.lyrics_fetch_id = self.lyrics_fetch_id.wrapping_add(1);
        let request = self.lyrics_fetch_id;
        self.lyrics_loading = true;
        if force_refresh || switched {
            self.current_lyrics = None;
        }
        let storage = self.api.storage();
        if let Some(Some(mut lyrics)) = storage.get_json::<Option<rc_core::TrackLyrics>>(
            &format!("lyrics_manual_{}", track.id),
        ) {
            if let Some(offset) = storage.get_json::<f64>(&lyrics_version_offset_key(&lyrics)) {
                lyrics.offset_secs = offset.clamp(-30.0, 30.0);
            }
            self.use_manual_lyrics(lyrics);
            return;
        }
        if !force_refresh
            && let Some(lyrics) = storage
                .get_json::<rc_core::TrackLyrics>(&format!("lyrics_alignment_v1_{}", track.id))
            && lyrics.alignment_revision > 0
        {
            self.lyrics_loading = false;
            self.current_lyrics = Some(lyrics);
            self.lyrics_revision = self.lyrics_revision.wrapping_add(1);
            return;
        }
        let net = self.api.net();
        let inbox = self.inbox.clone();
        let trk = track.clone();
        self.rt.spawn(async move {
            let tl = rc_core::fetch_track_lyrics_with_override(
                &net,
                &storage,
                &trk,
                None,
                force_refresh,
            )
            .await;
            inbox.send(AsyncMessage::LyricsLoaded(trk.id, request, tl));
        });
    }

    pub fn tick_automatic_lyrics(&mut self, track: Option<&Track>) {
        if let Some(track) = track {
            self.ensure_lyrics_for_track(track, false);
        }
    }

    pub fn save_manual_lyrics(&mut self, lyrics: rc_core::TrackLyrics) -> anyhow::Result<()> {
        self.api.storage().set_json(&format!("lyrics_manual_{}", lyrics.track_id), &lyrics)?;
        self.use_manual_lyrics(lyrics);
        Ok(())
    }

    fn use_manual_lyrics(&mut self, lyrics: rc_core::TrackLyrics) {
        self.lyrics_fetch_id = self.lyrics_fetch_id.wrapping_add(1);
        self.lyrics_loading = false;
        self.lyrics_track_id = lyrics.track_id;
        self.current_lyrics = Some(lyrics);
        self.lyrics_revision = self.lyrics_revision.wrapping_add(1);
    }

    pub fn set_lyrics_offset(&mut self, seconds: f64) {
        if let Some(tl) = self.current_lyrics.as_mut() {
            let storage = self.api.storage();
            tl.offset_secs = seconds.clamp(-30.0, 30.0);
            let result = storage.set_json(&lyrics_version_offset_key(tl), &tl.offset_secs);
            rc_core::save_lyrics_offset(&storage, tl);
            self.lyrics_revision = self.lyrics_revision.wrapping_add(1);
            if result.is_err() {
                self.push_toast("Не удалось сохранить сдвиг текста");
            }
        }
    }

    pub fn select_lyrics_alternative(&mut self, idx: usize) {
        if let Some(ref mut tl) = self.current_lyrics {
            let storage = self.api.storage();
            let _ = storage.set_json(&lyrics_version_offset_key(tl), &tl.offset_secs);
            if tl.apply_alternative(idx) {
                tl.offset_secs = storage
                    .get_json::<f64>(&lyrics_version_offset_key(tl))
                    .unwrap_or(0.0);
                rc_core::save_lyrics_offset(&storage, tl);
                let _ = storage.set_json(&format!("lyrics_v2_{}", tl.track_id), tl);
                self.lyrics_revision = self.lyrics_revision.wrapping_add(1);
            }
        }
    }


}

#[cfg(test)]
mod net_config_and_local_playlist_tests {
    use super::*;

    fn make_test_hub() -> (tokio::runtime::Runtime, DataHub, std::path::PathBuf) {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        static STATE_TEST_SEQ: std::sync::atomic::AtomicU64 =
            std::sync::atomic::AtomicU64::new(1);
        let seq = STATE_TEST_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tick = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "rustsound-state-test-{}-{tick}-{seq}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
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
        let hub = DataHub::new(rt.handle().clone(), api);
        (rt, hub, root)
    }

    #[test]
    fn partial_likes_keep_old_hearts_and_pages_deduplicate() {
        let (_rt, mut hub, _root) = make_test_hub();
        let track = |id, title: &str| Track {
            id,
            title: title.into(),
            ..Default::default()
        };
        hub.likes.push(track(2, "Артист"));
        hub.liked_ids.insert(2);
        hub.inbox.send(AsyncMessage::LikesLoaded(
            false,
            Ok(Paged {
                items: vec![track(1, "First")],
                next_href: Some("page2".into()),
            }),
        ));
        hub.poll();
        assert!(hub.liked_ids.contains(&2));
        hub.inbox.send(AsyncMessage::LikesLoaded(
            true,
            Ok(Paged {
                items: vec![track(1, "First"), track(2, "Артист"), track(2, "Артист")],
                next_href: None,
            }),
        ));
        hub.poll();
        assert_eq!(hub.likes.len(), 2);
        hub.likes_sort = TrackSortMode::Oldest;
        assert_eq!(hub.filtered_likes_arc()[0].id, 2);
        hub.likes_filter_query = "АРТИСТ".into();
        assert_eq!(hub.filtered_likes_arc().len(), 1);
    }

    #[test]
    fn net_config_rejects_invalid_and_handles_sqlite_write_error_without_false_success() {
        let (_rt, mut hub, root) = make_test_hub();

        // 1. Invalid proxy URL must be rejected immediately without overwriting working config
        let mut bad_cfg = hub.api.net().config();
        bad_cfg.upstream_proxy = Some("ftp://bad:0".to_string());
        assert!(!hub.save_net_config(bad_cfg, Some("Saved!"), false));
        assert!(hub.net_config_error.is_some());
        assert!(hub.api.net().config().upstream_proxy.is_none());

        // 2. Invalid HTTP (non-HTTPS) API relay must be rejected
        let mut bad_relay = hub.api.net().config();
        bad_relay.api_relay_base = Some("http://insecure.example.com".to_string());
        assert!(!hub.save_net_config(bad_relay, Some("Saved!"), false));
        assert!(hub.net_config_error.is_some());

        // 3. Simulated SQLite write failure via NetConfigSaved(Err) must NOT apply config or show success toast
        hub.toasts.clear();
        let mut new_cfg = hub.api.net().config();
        new_cfg.api_relay_base = Some("https://relay.example.com".to_string());
        hub.inbox.send(AsyncMessage::NetConfigSaved {
            cfg: new_cfg,
            result: Err("SQLITE_READONLY".to_string()),
            success_toast: Some("Applied!".to_string()),
            probe_after: false,
        });
        hub.poll();
        assert!(
            hub.net_config_error
                .as_deref()
                .is_some_and(|e| e.contains("SQLITE_READONLY")),
            "SQLite error must be visible to UI"
        );
        assert!(
            hub.api.net().config().api_relay_base.is_none(),
            "failed write must not overwrite working NetClient config"
        );
        assert!(
            !hub.toasts.iter().any(|t| t.text.contains("Applied!")),
            "must never show false success toast on SQLite failure"
        );

        // 4. Valid config async save persists to SQLite and updates NetClient after completion
        let mut good_cfg = hub.api.net().config();
        good_cfg.upstream_proxy = Some("socks5://127.0.0.1:1080".to_string());
        good_cfg.api_relay_base = Some("https://relay.example.com/".to_string());
        assert!(hub.save_net_config(good_cfg, Some("OK Saved"), false));
        let dl = Instant::now() + std::time::Duration::from_secs(3);
        while hub.net_config_saving && Instant::now() < dl {
            hub.poll();
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        assert!(!hub.net_config_saving);
        assert!(hub.net_config_error.is_none());
        assert_eq!(
            hub.api.net().config().api_relay_base.as_deref(),
            Some("https://relay.example.com")
        );
        let reloaded: rc_net::NetConfig = hub.api.storage().get_json("net_config").unwrap();
        assert_eq!(
            reloaded.upstream_proxy.as_deref(),
            Some("socks5://127.0.0.1:1080")
        );

        // 5. Local offline playlist persists in SQLite across restarts & deduplicates honestly
        let t = Track {
            id: 901,
            title: "Offline Song".to_string(),
            ..Default::default()
        };
        hub.create_local_playlist("Road Trip".to_string(), vec![t.clone()]);
        let persisted = hub.api.storage().load_local_playlists();
        assert_eq!(persisted.len(), 1);
        assert_eq!(persisted[0].title, "Road Trip");
        assert_eq!(persisted[0].tracks.len(), 1);
        hub.toasts.clear();
        hub.add_track_to_local_playlist(persisted[0].id, t);
        assert_eq!(hub.local_playlists[0].tracks.len(), 1);
        assert!(
            hub.toasts.iter().any(|m| m.text.contains("уже есть")),
            "duplicate local playlist add must show honest toast"
        );

        // 6. Logout mid-net_config save MUST still deliver NetConfigSaved on global_inbox (no permanent freeze)
        let mut mid_cfg = hub.api.net().config();
        mid_cfg.data_saver_mode = !mid_cfg.data_saver_mode;
        assert!(hub.save_net_config(mid_cfg, None, false));
        assert!(hub.net_config_saving);
        hub.logout();
        let dl2 = Instant::now() + std::time::Duration::from_secs(3);
        while hub.net_config_saving && Instant::now() < dl2 {
            hub.poll();
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        assert!(
            !hub.net_config_saving,
            "logout mid-save must never freeze net_config_saving"
        );

        // 7. toggle_like on local track or while signed out shows clear toast instead of silent no-op
        hub.toasts.clear();
        let local_track = Track {
            id: 0,
            title: "Local Track".to_string(),
            local_path: Some("C:\\music\\song.mp3".to_string()),
            ..Default::default()
        };
        hub.toggle_like(&local_track);
        assert!(
            !hub.toasts.is_empty(),
            "liking a local track must show a toast instead of silently doing nothing"
        );

        hub.toasts.clear();
        let sc_track = Track {
            id: 12345,
            title: "Cloud Song".to_string(),
            ..Default::default()
        };
        hub.toggle_like(&sc_track);
        assert!(
            !hub.toasts.is_empty(),
            "liking while signed out must show a sign-in toast instead of silently doing nothing"
        );

        drop(hub);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn like_ids_hydration_merges_and_reconciles() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let root = std::env::temp_dir().join(format!(
            "rustsound-like-hydrate-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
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
        let prof = UserProfile {
            id: 77,
            username: "hydrator".into(),
            ..Default::default()
        };
        storage
            .save_browser_session("2-77-valid-token-value-12345", &prof, &[], None)
            .unwrap();
        let net = rc_net::NetClient::new(rc_net::NetConfig::default());
        let api = rc_core::SoundCloudApi::new(net, storage);
        let mut hub = DataHub::new(rt.handle().clone(), api);

        hub.liked_ids = HashSet::from([10, 20, 30]);
        hub.social_pending.insert((SocialKind::Like, 30));

        // Partial hydration merges without removing old IDs.
        hub.process_async_message(AsyncMessage::LikeIdsHydrated(
            77,
            HashSet::from([40, 50]),
            false,
        ));
        assert!(hub.liked_ids.contains(&10));
        assert!(hub.liked_ids.contains(&40));
        assert!(hub.liked_ids.contains(&50));

        // Complete hydration removes stale unliked IDs (10, 20) while keeping fresh (40, 60)
        // AND preserving in-flight optimistic pending ID (30).
        hub.process_async_message(AsyncMessage::LikeIdsHydrated(
            77,
            HashSet::from([40, 60]),
            true,
        ));
        assert!(!hub.liked_ids.contains(&10));
        assert!(!hub.liked_ids.contains(&20));
        assert!(hub.liked_ids.contains(&30), "pending like must not be clobbered");
        assert!(hub.liked_ids.contains(&40));
        assert!(hub.liked_ids.contains(&60));

        drop(hub);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn like_challenge_applied_updates_ui_and_clears_notice() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let root = std::env::temp_dir().join(format!(
            "rustsound-like-challenge-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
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
        let prof = UserProfile {
            id: 88,
            username: "challenger".into(),
            ..Default::default()
        };
        storage
            .save_browser_session("2-88-valid-token-value-12345", &prof, &[], None)
            .unwrap();
        let net = rc_net::NetClient::new(rc_net::NetConfig::default());
        let api = rc_core::SoundCloudApi::new(net, storage);
        let mut hub = DataHub::new(rt.handle().clone(), api);

        let track = Track {
            id: 999,
            title: "Test Track".into(),
            permalink_url: Some("https://soundcloud.com/artist/test-track".into()),
            ..Default::default()
        };
        let action = ChallengeAction::Like {
            account_id: 88,
            track: Box::new(track.clone()),
            desired: true,
            is_datadome: true,
            reason: "DataDome запросил проверку безопасности (HTTP 403)".into(),
        };
        hub.security_challenge = Some(action.clone());
        let dummy_task = rt.spawn(async {});
        hub.challenge_task = Some(dummy_task.abort_handle());
        let epoch = hub.inbox_epoch;

        hub.process_async_message(AsyncMessage::ChallengeWindowClosed(
            epoch,
            action,
            Ok(rc_core::ChallengeOutcome::Applied),
        ));

        assert!(hub.liked_ids.contains(&999), "track must be marked liked");
        assert!(hub.likes.iter().any(|t| t.id == 999), "track must appear in likes list");
        assert!(hub.security_challenge.is_none(), "security challenge notice must clear");
        assert!(
            hub.toasts.iter().any(|t| t.text.contains("Лайк поставлен")),
            "must show confirmation toast"
        );

        drop(hub);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn like_alert_seq_increments_on_repeated_like_failures_and_resets_on_logout() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let root = std::env::temp_dir().join(format!(
            "rustsound-like-alert-seq-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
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
        let prof = UserProfile {
            id: 89,
            username: "alerter".into(),
            ..Default::default()
        };
        storage
            .save_browser_session("2-89-valid-token-value-12345", &prof, &[], None)
            .unwrap();
        let net = rc_net::NetClient::new(rc_net::NetConfig::default());
        let api = rc_core::SoundCloudApi::new(net, storage);
        let mut hub = DataHub::new(rt.handle().clone(), api);

        assert_eq!(hub.like_alert_seq, 0);
        let track1 = Track {
            id: 1001,
            title: "Track One".into(),
            ..Default::default()
        };
        let track2 = Track {
            id: 1002,
            title: "Track Two".into(),
            ..Default::default()
        };

        hub.process_async_message(AsyncMessage::SecurityChallenge(ChallengeAction::Like {
            account_id: 89,
            track: Box::new(track1.clone()),
            desired: true,
            is_datadome: true,
            reason: "DataDome 403".into(),
        }));
        assert_eq!(hub.like_alert_seq, 1);

        // A second challenge while the first banner is still present must still advance like_alert_seq!
        hub.process_async_message(AsyncMessage::SecurityChallenge(ChallengeAction::Like {
            account_id: 89,
            track: Box::new(track2.clone()),
            desired: true,
            is_datadome: false,
            reason: "HTTP 403".into(),
        }));
        assert_eq!(hub.like_alert_seq, 2);

        // A non-challenge like error must also advance like_alert_seq.
        hub.likes.push(track2.clone());
        hub.process_async_message(AsyncMessage::SocialUpdated(
            89,
            SocialKind::Like,
            track2.id,
            true,
            None,
            Err("Сетевой сбой".into()),
        ));
        assert_eq!(hub.like_alert_seq, 3);
        assert!(hub.last_failed_like.is_some());

        hub.logout();
        assert_eq!(hub.like_alert_seq, 0);
        assert!(hub.last_failed_like.is_none());

        drop(hub);
        let _ = std::fs::remove_dir_all(&root);
    }
}

fn fresh_reels(
    candidates: Vec<Track>,
    active: &[Track],
    recent: &std::collections::VecDeque<u64>,
    liked: &HashSet<u64>,
) -> Vec<Track> {
    let mut seen: HashSet<_> = active.iter().map(|t| t.id).collect();
    seen.extend(recent.iter().copied());
    candidates
        .into_iter()
        .filter(|t| {
            t.id != 0
                && !t.is_snip()
                && !t.is_geo_blocked()
                && !liked.contains(&t.id)
                && seen.insert(t.id)
        })
        .collect()
}

fn remember_reels(recent: &mut std::collections::VecDeque<u64>, fresh: &[Track]) {
    recent.extend(fresh.iter().map(|t| t.id));
    while recent.len() > 600 {
        recent.pop_front();
    }
}

fn reels_trim(len: usize, index: usize) -> usize {
    len.saturating_sub(100).min(index.saturating_sub(20))
}

#[cfg(test)]
mod discovery_regressions {
    use super::*;

    fn track(id: u64) -> Track {
        Track {
            id,
            duration: 180_000,
            ..Default::default()
        }
    }

    #[test]
    fn refresh_excludes_likes_recent_and_duplicates() {
        let fresh = fresh_reels(
            (1..=5).chain([5]).map(track).collect(),
            &[track(1)],
            &[2, 3].into(),
            &HashSet::from([4]),
        );
        assert_eq!(fresh.iter().map(|t| t.id).collect::<Vec<_>>(), vec![5]);
    }

    #[test]
    fn long_scroll_preserves_current_card_and_bounds_memory() {
        let mut active = Vec::new();
        let mut recent = Default::default();
        for page in 0..100 {
            let start = page * 20 + 1;
            let batch: Vec<_> = (start..start + 20).map(track).collect();
            remember_reels(&mut recent, &batch);
            let index = active.len().saturating_sub(8);
            active.extend(batch);
            let current = active[index].id;
            let trim = reels_trim(active.len(), index);
            active.drain(..trim);
            assert_eq!(active[index - trim].id, current);
            assert!(active.len() <= 100 && recent.len() <= 600);
        }
        assert_eq!(recent.front(), Some(&1401));
    }
}
