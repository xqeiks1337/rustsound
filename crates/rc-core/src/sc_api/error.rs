//! Typed errors and operation metadata for the rewritten SoundCloud API client.

use std::fmt;

pub(crate) const API_V2_BASE: &str = "https://api-v2.soundcloud.com";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApiOp {
    LikeTrack,
    UnlikeTrack,
    CreatePlaylist,
    EditPlaylist,
    DeletePlaylist,
    FollowUser,
    UnfollowUser,
    RepostTrack,
    UnrepostTrack,
    PostComment,
    VerifySession,
}

impl ApiOp {
    pub fn label_ru(self) -> &'static str {
        match self {
            Self::LikeTrack => "лайк трека",
            Self::UnlikeTrack => "снятие лайка",
            Self::CreatePlaylist => "создание плейлиста",
            Self::EditPlaylist => "изменение плейлиста",
            Self::DeletePlaylist => "удаление плейлиста",
            Self::FollowUser => "подписка на артиста",
            Self::UnfollowUser => "отписка от артиста",
            Self::RepostTrack => "репост трека",
            Self::UnrepostTrack => "снятие репоста",
            Self::PostComment => "публикация комментария",
            Self::VerifySession => "проверка сессии",
        }
    }

    pub fn expects_json(self) -> bool {
        matches!(
            self,
            Self::CreatePlaylist | Self::EditPlaylist | Self::PostComment
        )
    }
}

/// Structured SoundCloud API error replacing ad-hoc string matching in UI code.
#[derive(Debug, Clone)]
pub enum ApiError {
    NotAuthenticated,
    SessionExpired(ApiOp),
    Forbidden {
        op: ApiOp,
        detail: String,
    },
    SecurityChallenge {
        op: ApiOp,
        track_url: Option<String>,
    },
    RateLimited {
        op: ApiOp,
        retry_after_secs: u64,
    },
    NotFound(ApiOp),
    HttpStatus {
        op: ApiOp,
        status: u16,
    },
    BadResponse {
        op: ApiOp,
        detail: String,
    },
    UncertainNetwork {
        op: ApiOp,
        category: String,
        detail: String,
    },
    AccountChanged,
}

impl ApiError {
    pub fn is_session_fatal(&self) -> bool {
        matches!(self, Self::SessionExpired(_))
    }

    pub fn is_security_challenge(&self) -> bool {
        matches!(self, Self::SecurityChallenge { .. })
    }

    pub fn status_code(&self) -> Option<u16> {
        match self {
            Self::SessionExpired(_) => Some(401),
            Self::Forbidden { .. } | Self::SecurityChallenge { .. } => Some(403),
            Self::NotFound(_) => Some(404),
            Self::RateLimited { .. } => Some(429),
            Self::HttpStatus { status, .. } => Some(*status),
            _ => None,
        }
    }
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAuthenticated => write!(f, "Требуется вход в аккаунт SoundCloud"),
            Self::SessionExpired(op) => write!(
                f,
                "Сессия истекла (HTTP 401) при операции «{}». Войди заново.",
                op.label_ru()
            ),
            Self::Forbidden { op, detail } => {
                if detail.is_empty() {
                    write!(
                        f,
                        "SoundCloud отклонил операцию «{}» (HTTP 403 Forbidden).",
                        op.label_ru()
                    )
                } else {
                    write!(
                        f,
                        "SoundCloud отклонил операцию «{}» (HTTP 403): {detail}",
                        op.label_ru()
                    )
                }
            }
            Self::SecurityChallenge { op, .. } => write!(
                f,
                "SoundCloud запросил проверку безопасности (CAPTCHA) при операции «{}»",
                op.label_ru()
            ),
            Self::RateLimited {
                op,
                retry_after_secs,
            } => write!(
                f,
                "Слишком много запросов (HTTP 429) при операции «{}». Повтори через {retry_after_secs} с.",
                op.label_ru()
            ),
            Self::NotFound(op) => {
                write!(f, "Объект не найден (HTTP 404) при операции «{}».", op.label_ru())
            }
            Self::HttpStatus { op, status } => {
                write!(
                    f,
                    "SoundCloud вернул HTTP {status} при операции «{}».",
                    op.label_ru()
                )
            }
            Self::BadResponse { op, detail } => {
                write!(
                    f,
                    "Некорректный ответ SoundCloud при операции «{}»: {detail}",
                    op.label_ru()
                )
            }
            Self::UncertainNetwork {
                op,
                category,
                detail,
            } => write!(
                f,
                "Сетевой сбой ({category}) при операции «{}» — результат не подтверждён: {detail}",
                op.label_ru()
            ),
            Self::AccountChanged => write!(f, "Аккаунт изменился во время выполнения запроса"),
        }
    }
}

impl std::error::Error for ApiError {}

/// Distinguishes a genuinely rejected token from transient network/TLS/5xx failures.
#[derive(Debug, Clone)]
pub enum SessionVerifyError {
    MissingToken,
    Unauthorized(String),
    Transient(String),
}

impl fmt::Display for SessionVerifyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingToken => write!(f, "Сессия отсутствует"),
            Self::Unauthorized(msg) | Self::Transient(msg) => write!(f, "{msg}"),
        }
    }
}

impl std::error::Error for SessionVerifyError {}

/// Explicit outcome type for mutations whose delivery might be uncertain after a drop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MutationOutcome<T> {
    Confirmed(T),
    Rejected(String),
    Uncertain(String),
}
