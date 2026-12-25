//! Clean SoundCloud browser authentication layer (zero WebView2, zero developer app registration).
//!
//! Primary flow: launches the user's real default (or chosen) Chromium/Gecko browser with an
//! isolated persistent profile and Rustsound's local PAC bypass bridge (`rc-net`), captures
//! `oauth_token`, scoped SoundCloud cookies (including `datadome`), and the browser's real
//! `User-Agent`, then verifies `GET /me` and persists everything encrypted via Windows DPAPI.

pub mod browsers;
pub mod pickup;
pub mod token;
pub mod window;

pub use browsers::{
    BrowserChoice, Engine, detect_installed_browser_ua, has_supported_login_browser,
    installed_browser_choices,
};
pub use pickup::{
    BrowserCookieCandidate, BrowserPickupScan, read_soundcloud_cookies_from_gecko_db,
    scan_gecko_soundcloud_cookies,
};
pub use token::{
    SOUNDCLOUD_SIGNIN_URL, is_strict_soundcloud_cookie_domain, open_in_default_browser,
    parse_cookie_header_extras, parse_oauth_token_input,
};
pub use window::{
    BrowserSession, ChallengeOutcome, SoundCloudWindow, mark_sc_logout_for_signin_profile,
    reset_signin_profile, sign_in_via_browser,
};

/// Visible progress stages for the browser sign-in UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginStage {
    ScanningBrowsers,
    ImportingFromBrowser(String),
    LaunchingBrowser(String),
    WaitingForSignIn(String),
    VerifyingSession,
    SavingSession,
    VerificationRetrying { reason: String, retry_in_secs: u64 },
}

/// Typed authentication errors so the UI never relies on brittle string matching.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthError {
    NoBrowserFound,
    BrowserLaunchFailed { browser: String, detail: String },
    DevToolsBlocked(String),
    WindowClosedBeforeSignIn,
    Cancelled,
    TimedOut,
    InvalidTokenFormat,
    InvalidSession(String),
    Network(String),
    ProfileLocked,
    WindowsOnly,
}

impl std::fmt::Display for AuthError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoBrowserFound => write!(
                f,
                "Не найден подходящий браузер (Chrome, Edge, Яндекс, Opera, Brave, Vivaldi или Firefox). Войди по куки."
            ),
            Self::BrowserLaunchFailed { browser, detail } => {
                write!(f, "Не удалось открыть окно входа в {browser}: {detail}")
            }
            Self::DevToolsBlocked(browser) => write!(
                f,
                "{browser} запрещает автоматический подхват входа. Выбери другой браузер или войди по куки."
            ),
            Self::WindowClosedBeforeSignIn => {
                write!(f, "Окно браузера закрыто до подтверждения входа.")
            }
            Self::Cancelled => write!(f, "Вход отменён."),
            Self::TimedOut => write!(f, "Время ожидания входа в браузере истекло (10 минут)."),
            Self::InvalidTokenFormat => write!(
                f,
                "Введённая строка не похожа на oauth_token или Cookie от SoundCloud."
            ),
            Self::InvalidSession(msg) => write!(f, "{msg}"),
            Self::Network(msg) => write!(f, "{msg}"),
            Self::ProfileLocked => write!(
                f,
                "Профиль прошлого входа ещё занят. Закрой окно входа SoundCloud и повтори."
            ),
            Self::WindowsOnly => {
                write!(f, "Вход через окно браузера не поддерживается на этой ОС.")
            }
        }
    }
}

impl std::error::Error for AuthError {}
