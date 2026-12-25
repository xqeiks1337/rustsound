use crate::models::Track;
use crate::storage::Storage;
use rc_net::NetClient;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;

const LYRICS_SCHEMA_VERSION: u32 = 7;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum TrackVariant {
    #[default]
    Original,
    SpeedUp,
    Slowed,
    Nightcore,
    Reverb,
    Remix,
    BassBoosted,
}

impl TrackVariant {
    pub fn label_ru(self) -> &'static str {
        match self {
            Self::Original => "Оригинал",
            Self::SpeedUp => "Speed Up (ускоренная)",
            Self::Slowed => "Slowed (замедленная)",
            Self::Nightcore => "Nightcore",
            Self::Reverb => "Reverb / Эхо",
            Self::Remix => "Ремикс / Edit",
            Self::BassBoosted => "Bass Boosted",
        }
    }

    pub fn label_en(self) -> &'static str {
        match self {
            Self::Original => "Original",
            Self::SpeedUp => "Speed Up",
            Self::Slowed => "Slowed",
            Self::Nightcore => "Nightcore",
            Self::Reverb => "Reverb",
            Self::Remix => "Remix / Edit",
            Self::BassBoosted => "Bass Boosted",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TrackIdentification {
    pub original_artist: String,
    pub original_title: String,
    pub album: Option<String>,
    pub release_year: Option<String>,
    pub original_duration_secs: Option<f64>,
    pub variant: TrackVariant,
    /// Estimated playback speed ratio vs original (`> 1.0` for Speed Up, `< 1.0` for Slowed).
    pub speed_ratio: f64,
    pub source: String,
    pub artwork_url: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LyricSectionKind {
    Intro,
    Verse,
    PreChorus,
    Chorus,
    Bridge,
    Outro,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LyricSectionHeader {
    pub label: String,
    pub kind: LyricSectionKind,
}

/// Распознаёт заголовок секции песни (`[Интро]`, `[Куплет 1]`, `[Припев]`, `[Verse]`, `[Chorus]`, `[Бридж]`, `[Аутро]`, и т.д.).
pub fn parse_section_header(raw: &str) -> Option<LyricSectionHeader> {
    let trimmed = raw.trim().trim_end_matches(':').trim();
    let inner = if let Some(s) = trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        s.trim()
    } else if trimmed.starts_with('(') && trimmed.ends_with(')') {
        let candidate = trimmed[1..trimmed.len() - 1].trim();
        let low = candidate.to_lowercase();
        let is_known = [
            "интро", "куплет", "припев", "предприпев", "пре-припев", "постприпев", "бридж",
            "аутро", "скит", "intro", "verse", "chorus", "pre-chorus", "post-chorus", "bridge",
            "outro", "hook", "refrain", "drop", "skit",
        ]
        .iter()
        .any(|kw| low == *kw || low.starts_with(&format!("{kw} ")) || low.starts_with(&format!("{kw}:")));
        if !is_known {
            return None;
        }
        candidate
    } else {
        return None;
    };
    if inner.is_empty() || inner.chars().count() > 64 {
        return None;
    }
    let low = inner.to_lowercase();
    // Skip pure LRC metadata tags like [ar:Artist], [ti:Title], [offset:500], [length:03:20]
    if let Some((prefix, _)) = low.split_once(':')
        && matches!(
            prefix.trim(),
            "ar" | "ti" | "al" | "au" | "by" | "re" | "ve" | "length" | "offset"
        )
    {
        return None;
    }
    let kind = if low.starts_with("припев")
        || low.starts_with("chorus")
        || low.starts_with("hook")
        || low.starts_with("refrain")
        || low.starts_with("хук")
    {
        LyricSectionKind::Chorus
    } else if low.starts_with("предприпев")
        || low.starts_with("пре-припев")
        || low.starts_with("преприпев")
        || low.starts_with("pre-chorus")
        || low.starts_with("pre chorus")
        || low.starts_with("постприпев")
        || low.starts_with("пост-припев")
        || low.starts_with("post-chorus")
    {
        LyricSectionKind::PreChorus
    } else if low.starts_with("куплет") || low.starts_with("verse") || low.starts_with("part") {
        LyricSectionKind::Verse
    } else if low.starts_with("интро")
        || low.starts_with("вступление")
        || low.starts_with("intro")
    {
        LyricSectionKind::Intro
    } else if low.starts_with("бридж")
        || low.starts_with("мост")
        || low.starts_with("bridge")
        || low.starts_with("drop")
        || low.starts_with("дроп")
        || low.starts_with("интерлюдия")
        || low.starts_with("interlude")
    {
        LyricSectionKind::Bridge
    } else if low.starts_with("аутро")
        || low.starts_with("концовка")
        || low.starts_with("финал")
        || low.starts_with("кода")
        || low.starts_with("outro")
    {
        LyricSectionKind::Outro
    } else {
        LyricSectionKind::Other
    };
    Some(LyricSectionHeader {
        label: inner.to_string(),
        kind,
    })
}

/// Нормализует plain-текст: склеивает разорванные многострочные скобки `[Заголовок\nпродолжение]` в одну строку.
pub fn normalize_plain_lyrics_lines(plain: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut open_bracket: Option<String> = None;
    for raw in plain.lines() {
        let trimmed = raw.trim();
        if let Some(ref mut acc) = open_bracket {
            if !trimmed.is_empty() {
                if !acc.ends_with('[') {
                    acc.push(' ');
                }
                acc.push_str(trimmed);
            }
            if (trimmed.contains(']') || acc.chars().count() > 140)
                && let Some(done) = open_bracket.take()
            {
                out.push(done);
            }
            continue;
        }
        if trimmed.starts_with('[') && !trimmed.contains(']') && trimmed.chars().count() < 90 {
            open_bracket = Some(trimmed.to_string());
        } else {
            out.push(trimmed.to_string());
        }
    }
    if let Some(leftover) = open_bracket {
        out.push(leftover);
    }
    out
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LyricWord {
    pub start_secs: f64,
    pub end_secs: f64,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LyricLine {
    pub time_secs: f64,
    #[serde(default)]
    pub end_secs: Option<f64>,
    pub text: String,
    #[serde(default)]
    pub words: Vec<LyricWord>,
    #[serde(default)]
    pub section: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum LyricCursor {
    /// Before the first vocal line enters (instrumental intro).
    BeforeFirstLine {
        next_idx: usize,
        secs_until_next: f64,
        intro_progress: f32,
    },
    /// Actively singing line `idx` with continuous per-word fill (`0.0..=1.0`).
    ActiveLine {
        idx: usize,
        line_progress: f32,
        word_fills: Vec<f32>,
    },
    /// Instrumental solo / drop / outro between vocal lines (`♪ · · ·`).
    InstrumentalBreak {
        prev_idx: usize,
        next_idx: Option<usize>,
        gap_progress: f32,
        secs_until_next: Option<f64>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LyricCandidate {
    pub title: String,
    pub artist: String,
    pub source: String,
    pub duration_secs: Option<f64>,
    pub match_badge: String,
    pub synced: Vec<LyricLine>,
    pub plain: Option<String>,
    #[serde(default = "default_one_f64")]
    pub time_scale: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrackLyrics {
    #[serde(default)]
    pub schema_version: u32,
    pub track_id: u64,
    pub synced: Vec<LyricLine>,
    pub plain: Option<String>,
    pub source: String,
    pub matched_title: Option<String>,
    pub matched_artist: Option<String>,
    pub instrumental: bool,
    pub found: bool,
    #[serde(default)]
    pub identified: Option<TrackIdentification>,
    /// Factor applied to LRC timestamps when matching speed-up / slowed uploads (`1.0` = original).
    #[serde(default = "default_one_f64")]
    pub time_scale: f64,
    /// User-adjustable sync offset in seconds (`+` = shift lyrics earlier, `-` = shift lyrics later).
    #[serde(default)]
    pub offset_secs: f64,
    /// Alternative lyric versions (5–8 candidates) user can switch between in 1 click.
    #[serde(default)]
    pub alternatives: Vec<LyricCandidate>,
    /// True once Whisper-base has aligned or transcribed this track directly from audio.
    #[serde(default)]
    pub whisper_aligned: bool,
    #[serde(default)]
    pub alignment_revision: u8,
}

fn default_one_f64() -> f64 {
    1.0
}

impl TrackLyrics {
    pub fn not_found(track_id: u64, identified: Option<TrackIdentification>) -> Self {
        Self {
            schema_version: LYRICS_SCHEMA_VERSION,
            track_id,
            synced: Vec::new(),
            plain: None,
            source: "Multi-Source".to_string(),
            matched_title: identified.as_ref().map(|i| i.original_title.clone()),
            matched_artist: identified.as_ref().map(|i| i.original_artist.clone()),
            instrumental: false,
            found: false,
            identified,
            time_scale: 1.0,
            offset_secs: 0.0,
            alternatives: Vec::new(),
            whisper_aligned: false,
            alignment_revision: 0,
        }
    }

    /// Switches active lyrics to alternative candidate `alt_idx` (saving the old active version back into alternatives).
    pub fn apply_alternative(&mut self, alt_idx: usize) -> bool {
        if alt_idx >= self.alternatives.len() {
            return false;
        }
        let chosen = self.alternatives.remove(alt_idx);
        if self.found {
            let prev = LyricCandidate {
                title: self.matched_title.clone().unwrap_or_default(),
                artist: self.matched_artist.clone().unwrap_or_default(),
                source: self.source.clone(),
                duration_secs: None,
                match_badge: if !self.synced.is_empty() {
                    "синхр".to_string()
                } else {
                    "без таймкодов".to_string()
                },
                synced: std::mem::take(&mut self.synced),
                plain: self.plain.take(),
                time_scale: self.time_scale,
            };
            self.alternatives.insert(0, prev);
        }
        self.synced = chosen.synced;
        self.plain = chosen.plain;
        self.source = chosen.source;
        self.matched_title = Some(chosen.title);
        self.matched_artist = Some(chosen.artist);
        self.time_scale = chosen.time_scale;
        self.offset_secs = 0.0;
        self.found = !self.synced.is_empty() || self.plain.is_some();
        self.alignment_revision = 0;
        self.whisper_aligned = self.source == "Синхронный текст" || self.source.contains("Whisper");
        true
    }

    #[inline]
    pub fn effective_pos(&self, position_secs: f64) -> f64 {
        (position_secs + self.offset_secs).max(0.0)
    }

    /// Computes natural end timestamp of vocal line `idx` so lyrics NEVER keep marching during
    /// long instrumental drops, guitar solos, or beat outros.
    pub fn line_effective_end(&self, idx: usize, track_duration_secs: f64) -> f64 {
        let line = &self.synced[idx];
        let start = line.time_secs;
        let next_start = self
            .synced
            .get(idx + 1)
            .map(|l| l.time_secs)
            .unwrap_or_else(|| track_duration_secs.max(start + 4.0));

        if let Some(last_w) = line.words.last()
            && last_w.end_secs > start + 0.2
        {
            return last_w.end_secs.min(next_start);
        }
        if let Some(explicit_end) = line.end_secs
            && explicit_end > start + 0.25
        {
            return explicit_end.min(next_start);
        }

        let char_count = line.text.chars().filter(|c| !c.is_whitespace()).count() as f64;
        let scale = self.time_scale.clamp(0.65, 1.45);
        // Natural max singing span for this line (short lines finish in ~2.2s, long lines up to ~6.8s)
        let natural_max = ((char_count * 0.095 + 1.25) * scale).clamp(1.75, 6.80);
        let raw_gap = (next_start - start).max(0.35);

        // If gap until next line exceeds natural singing duration by >= 2.4s, there is an instrumental break!
        if raw_gap > natural_max + 2.40 {
            start + natural_max
        } else {
            (next_start - 0.08).max(start + 0.35)
        }
    }

    pub fn playback_cursor(
        &self,
        position_secs: f64,
        track_duration_secs: f64,
    ) -> Option<LyricCursor> {
        if self.synced.is_empty() {
            return None;
        }
        let pos = self.effective_pos(position_secs) + 0.04;
        let first_start = self.synced[0].time_secs;
        if pos < first_start {
            let intro_prog = if first_start > 0.4 {
                (pos / first_start).clamp(0.0, 1.0) as f32
            } else {
                0.0
            };
            return Some(LyricCursor::BeforeFirstLine {
                next_idx: 0,
                secs_until_next: (first_start - pos).max(0.0),
                intro_progress: intro_prog,
            });
        }

        let part = self.synced.partition_point(|l| l.time_secs <= pos);
        let idx = part.saturating_sub(1);
        let line = &self.synced[idx];
        let start = line.time_secs;
        let eff_end = self.line_effective_end(idx, track_duration_secs);
        let next_idx = if idx + 1 < self.synced.len() {
            Some(idx + 1)
        } else {
            None
        };
        let next_start = next_idx.map(|ni| self.synced[ni].time_secs);

        // Check if vocal line has finished and we are now inside an instrumental break / outro!
        if pos > eff_end + 0.25 {
            match next_start {
                Some(ns) if ns - eff_end >= 2.20 => {
                    let gap_prog = ((pos - eff_end) / (ns - eff_end)).clamp(0.0, 1.0) as f32;
                    return Some(LyricCursor::InstrumentalBreak {
                        prev_idx: idx,
                        next_idx: Some(idx + 1),
                        gap_progress: gap_prog,
                        secs_until_next: Some((ns - pos).max(0.0)),
                    });
                }
                None if track_duration_secs - eff_end >= 3.0 => {
                    let rem = (track_duration_secs - eff_end).max(1.0);
                    let gap_prog = ((pos - eff_end) / rem).clamp(0.0, 1.0) as f32;
                    return Some(LyricCursor::InstrumentalBreak {
                        prev_idx: idx,
                        next_idx: None,
                        gap_progress: gap_prog,
                        secs_until_next: None,
                    });
                }
                _ => {}
            }
        }

        let span = (eff_end - start).max(0.35);
        let line_prog = ((pos - start) / span).clamp(0.0, 1.0) as f32;
        let word_fills = compute_smooth_word_fills(line, pos, start, eff_end);

        Some(LyricCursor::ActiveLine {
            idx,
            line_progress: line_prog,
            word_fills,
        })
    }

    pub fn active_line_index(&self, position_secs: f64) -> Option<usize> {
        if self.synced.is_empty() {
            return None;
        }
        let pos = self.effective_pos(position_secs) + 0.04;
        let idx = self.synced.partition_point(|l| l.time_secs <= pos);
        if idx == 0 { None } else { Some(idx - 1) }
    }

    /// Backwards-compatible `(line_index, line_progress)` helper (returns `None` during intro/instrumental breaks).
    pub fn active_line_progress(
        &self,
        position_secs: f64,
        track_duration_secs: f64,
    ) -> Option<(usize, f32)> {
        match self.playback_cursor(position_secs, track_duration_secs)? {
            LyricCursor::ActiveLine {
                idx, line_progress, ..
            } => Some((idx, line_progress)),
            _ => None,
        }
    }
}

/// Computes silky continuous `0.0..=1.0` fill per whitespace-separated word token,
/// using exact `<mm:ss>` word timestamps when available or syllable+punctuation phonetic weights.
fn compute_smooth_word_fills(
    line: &LyricLine,
    pos: f64,
    line_start: f64,
    line_end: f64,
) -> Vec<f32> {
    let tokens: Vec<&str> = line.text.split_whitespace().collect();
    if tokens.is_empty() {
        return Vec::new();
    }

    // 1. Exact enhanced LRC / KLyric word-by-word timestamps if count matches!
    if line.words.len() == tokens.len() {
        return line
            .words
            .iter()
            .map(|w| {
                let dur = (w.end_secs - w.start_secs).max(0.09);
                let raw = ((pos - w.start_secs) / dur).clamp(0.0, 1.0) as f32;
                smoothstep(raw)
            })
            .collect();
    }

    // 2. Phonetic syllable + punctuation pause weighting across `[line_start .. line_end]`
    let weights: Vec<f64> = tokens.iter().map(|w| word_phonetic_weight(w)).collect();
    let total_w: f64 = weights.iter().sum::<f64>().max(0.5);
    let total_dur = (line_end - line_start).max(0.30);

    let mut cursor_t = line_start;
    let mut out = Vec::with_capacity(tokens.len());
    for (i, &w) in weights.iter().enumerate() {
        let w_dur = total_dur * (w / total_w);
        // Reserve trailing pause portion after comma/dash so the word itself highlights smoothly before pause
        let trailing_pause = word_pause_fraction(tokens[i]) * w_dur;
        let sing_dur = (w_dur - trailing_pause).max(0.08);
        let raw = ((pos - cursor_t) / sing_dur).clamp(0.0, 1.0) as f32;
        out.push(smoothstep(raw));
        cursor_t += w_dur;
    }
    out
}

#[inline]
fn smoothstep(x: f32) -> f32 {
    let t = x.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn word_phonetic_weight(word: &str) -> f64 {
    let mut alpha_chars = 0usize;
    let mut vowels = 0usize;
    for ch in word.chars() {
        if ch.is_alphanumeric() {
            alpha_chars += 1;
            if is_vowel(ch) {
                vowels += 1;
            }
        }
    }
    let base = (alpha_chars as f64 * 0.55 + vowels.max(1) as f64 * 0.85).max(1.0);
    let pause_bonus =
        if word.ends_with(',') || word.ends_with(';') || word.ends_with('—') || word.ends_with('–')
        {
            1.9
        } else if word.ends_with('.')
            || word.ends_with('!')
            || word.ends_with('?')
            || word.ends_with('…')
        {
            2.6
        } else {
            0.0
        };
    base + pause_bonus
}

fn word_pause_fraction(word: &str) -> f64 {
    if word.ends_with('.') || word.ends_with('!') || word.ends_with('?') || word.ends_with('…') {
        0.36
    } else if word.ends_with(',')
        || word.ends_with(';')
        || word.ends_with('—')
        || word.ends_with('–')
    {
        0.26
    } else {
        0.0
    }
}

fn is_vowel(c: char) -> bool {
    matches!(
        c.to_lowercase().next().unwrap_or(c),
        'a' | 'e'
            | 'i'
            | 'o'
            | 'u'
            | 'y'
            | 'а'
            | 'е'
            | 'ё'
            | 'и'
            | 'о'
            | 'у'
            | 'ы'
            | 'э'
            | 'ю'
            | 'я'
    )
}

#[derive(Debug, Clone)]
pub struct ParsedTrackQuery {
    pub artist: String,
    pub title: String,
    pub artist_from_title: bool,
    pub variant: TrackVariant,
    pub explicit_speed: Option<f64>,
    pub fallback_queries: Vec<(String, String)>,
}

/// Aggressively cleans noisy SoundCloud titles (`monster by skillet speed up`,
/// `3goth2002 - когда я вырасту ///hexxd ///accelerated $`, `(Official Audio)`, `[prod. ...]`)
/// into canonical `(artist, title)` plus detected variant & explicit speed factor.
pub fn parse_and_clean_track(raw_title: &str, uploader: &str) -> ParsedTrackQuery {
    let lower_raw = raw_title.to_lowercase();
    let explicit_speed = extract_explicit_speed_multiplier(&lower_raw);
    let mut variant = detect_variant(&lower_raw);
    if variant == TrackVariant::Original
        && let Some(sp) = explicit_speed
    {
        if sp >= 1.08 {
            variant = TrackVariant::SpeedUp;
        } else if sp <= 0.92 {
            variant = TrackVariant::Slowed;
        }
    }

    let mut cleaned = raw_title.trim().to_string();

    // 1. Cut slash-tag tails like `///hexxd ///accelerated $` or `// sped up`
    for marker in ["///", " // ", " | ", "|", " #", "#"] {
        if let Some(pos) = cleaned.find(marker)
            && pos >= 3
        {
            cleaned.truncate(pos);
        }
    }

    // 2. Strip noisy bracketed segments `(...)`, `[...]`, `【...】`, `{...}`
    for (open, close) in [('(', ')'), ('[', ']'), ('【', '】'), ('{', '}')] {
        let mut search_from = 0usize;
        while search_from < cleaned.len() {
            let Some(rel_start) = cleaned[search_from..].find(open) else {
                break;
            };
            let start = search_from + rel_start;
            let Some(rel_end) = cleaned[start..].find(close) else {
                break;
            };
            let end = start + rel_end + close.len_utf8();
            let inner = cleaned[start + open.len_utf8()..start + rel_end].to_lowercase();
            if is_noise_segment(&inner) {
                cleaned.replace_range(start..end, " ");
                search_from = start;
            } else {
                search_from = end;
            }
        }
    }

    // 3. Strip decorative symbols & trailing noise phrases (outside brackets!)
    let cleaned_chars: String = cleaned
        .chars()
        .map(|c| {
            if matches!(
                c,
                '$' | '★'
                    | '☆'
                    | '✦'
                    | '✧'
                    | '♡'
                    | '♥'
                    | '†'
                    | '‡'
                    | '⚡'
                    | '🔥'
                    | '💀'
                    | '🎵'
                    | '🎶'
                    | '🥀'
                    | '🖤'
                    | '🎧'
                    | '✨'
                    | '™'
                    | '®'
                    | '«'
                    | '»'
                    | '"'
            ) {
                ' '
            } else {
                c
            }
        })
        .collect();
    let mut work = strip_bare_noise_phrases(&cleaned_chars);
    work = work
        .trim()
        .trim_matches(|c: char| matches!(c, '-' | '—' | '–' | '/' | '|' | ':' | '*' | '~' | '.'))
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");

    let clean_uploader = uploader
        .trim()
        .trim_end_matches(" - Topic")
        .trim_end_matches("VEVO")
        .trim_matches(|c: char| c == '@' || c.is_whitespace())
        .to_string();

    // 4. Parse explicit `"Artist - Title"` or `"Title by Artist"` patterns
    let mut artist = String::new();
    let mut title = work.clone();
    let mut split_found = false;

    for sep in [" - ", " — ", " – ", " : "] {
        if let Some((left, right)) = work.split_once(sep) {
            let l = left.trim();
            let r = right.trim();
            if l.chars().count() >= 2 && r.chars().count() >= 2 {
                artist = l.to_string();
                title = r.to_string();
                split_found = true;
                break;
            }
        }
    }

    // Handle SoundCloud style `"monster by skillet"` -> artist="skillet", title="monster"
    if !split_found {
        let lower_w = work.to_lowercase();
        if let Some(by_pos) = lower_w.rfind(" by ")
            && work.is_char_boundary(by_pos)
            && work.is_char_boundary(by_pos + 4)
        {
            let t_part = work[..by_pos].trim();
            let a_part = work[by_pos + 4..].trim();
            if t_part.chars().count() >= 2
                && a_part.chars().count() >= 2
                && !a_part.to_lowercase().starts_with("prod")
            {
                artist = a_part.to_string();
                title = t_part.to_string();
                split_found = true;
            }
        }
    }

    title = strip_feat_and_prod(&title);
    artist = strip_feat_and_prod(&artist);

    if !split_found || artist.is_empty() {
        artist = clean_uploader.clone();
    }

    let mut fallback_queries = Vec::new();
    if !artist.is_empty() && !title.is_empty() {
        fallback_queries.push((artist.clone(), title.clone()));
    }
    if split_found && !artist.is_empty() && !title.is_empty() {
        fallback_queries.push((title.clone(), artist.clone()));
    }
    if !clean_uploader.is_empty() && clean_uploader != artist && !title.is_empty() {
        fallback_queries.push((clean_uploader, title.clone()));
    }
    if !title.is_empty() {
        fallback_queries.push((String::new(), title.clone()));
    }

    ParsedTrackQuery {
        artist,
        title,
        artist_from_title: split_found,
        variant,
        explicit_speed,
        fallback_queries,
    }
}

/// Backwards-compatible wrapper returning `(artist, title)`.
pub fn clean_track_query(raw_title: &str, uploader: &str) -> (String, String) {
    let p = parse_and_clean_track(raw_title, uploader);
    (p.artist, p.title)
}

fn extract_explicit_speed_multiplier(lower: &str) -> Option<f64> {
    // Matches e.g. `1.2x`, `1.25x`, `0.85x`, `x1.2`
    for tok in lower.split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | '[' | ']' | '/'))
    {
        let t = tok.trim_matches(|c: char| c == ',' || c == ';');
        if let Some(num) = t.strip_suffix('x').or_else(|| t.strip_prefix('x'))
            && let Ok(v) = num.parse::<f64>()
            && (0.60..=1.65).contains(&v)
            && (v - 1.0).abs() >= 0.05
        {
            return Some(v);
        }
    }
    None
}

fn detect_variant(lower: &str) -> TrackVariant {
    if lower.contains("nightcore") {
        TrackVariant::Nightcore
    } else if lower.contains("speed up")
        || lower.contains("sped up")
        || lower.contains("speedup")
        || lower.contains("spedup")
        || lower.contains("accelerated")
        || lower.contains("fast version")
        || lower.contains("ускор")
        || lower.contains("спидап")
    {
        TrackVariant::SpeedUp
    } else if lower.contains("slowed")
        || lower.contains("slow +")
        || lower.contains("slow ver")
        || lower.contains("замедл")
    {
        TrackVariant::Slowed
    } else if lower.contains("reverb") {
        TrackVariant::Reverb
    } else if lower.contains("bass boost") || lower.contains("earrape") {
        TrackVariant::BassBoosted
    } else if lower.contains("remix")
        || lower.contains("flip")
        || lower.contains("bootleg")
        || lower.contains("mashup")
        || lower.contains(" edit")
    {
        TrackVariant::Remix
    } else {
        TrackVariant::Original
    }
}

fn is_noise_segment(inner: &str) -> bool {
    const NOISE: &[&str] = &[
        "official",
        "video",
        "audio",
        "lyric",
        "prod",
        "p. ",
        "w/",
        "feat",
        "ft.",
        "slowed",
        "reverb",
        "sped up",
        "speed up",
        "speedup",
        "spedup",
        "accelerated",
        "nightcore",
        "free",
        "hq",
        "hd",
        "remix",
        "bass boost",
        "snippet",
        "leak",
        "tiktok",
        "tik tok",
        "reupload",
        "version",
        "full",
        "edit",
        "mashup",
        "clean",
        "explicit",
        "visualizer",
        "ускор",
        "замедл",
        "hexxd",
        "hardstyle",
        "phonk",
        "pitched",
        "pitch",
        "1.15x",
        "1.2x",
        "1.25x",
        "1.3x",
        "0.8x",
        "0.85x",
        "bonus",
        "unreleased",
    ];
    NOISE.iter().any(|k| inner.contains(k))
}

fn strip_bare_noise_phrases(input: &str) -> String {
    const PHRASES: &[&str] = &[
        "speed up + reverb",
        "sped up + reverb",
        "slowed + reverb",
        "slowed and reverb",
        "slowed & reverb",
        "sped up version",
        "speed up version",
        "tiktok version",
        "tik tok version",
        "bass boosted",
        "official audio",
        "official video",
        "official music video",
        "lyric video",
        "speed up",
        "sped up",
        "speedup",
        "spedup",
        "accelerated",
        "nightcore",
        "slowed",
        "reverb",
        "reupload",
        "unreleased",
        "hexxd",
        "ускоренная",
        "ускоренный",
        "замедленная",
        "замедленный",
        "спидап",
        "full version",
        "clean version",
        "hardstyle remix",
        "free dl",
        "edit",
    ];
    let mut cur = input.to_string();
    for phrase in PHRASES {
        loop {
            let low = cur.to_lowercase();
            let Some(idx) = low.find(phrase) else {
                break;
            };
            if cur.is_char_boundary(idx) && cur.is_char_boundary(idx + phrase.len()) {
                let left_ok = idx == 0
                    || !cur[..idx]
                        .chars()
                        .next_back()
                        .is_some_and(|c| c.is_alphanumeric());
                let right_ok = idx + phrase.len() >= cur.len()
                    || !cur[idx + phrase.len()..]
                        .chars()
                        .next()
                        .is_some_and(|c| c.is_alphanumeric());
                if left_ok && right_ok {
                    cur.replace_range(idx..idx + phrase.len(), " ");
                    continue;
                }
            }
            break;
        }
    }
    cur
}

fn strip_feat_and_prod(s: &str) -> String {
    let mut out = s.trim().to_string();
    let low = out.to_lowercase();
    for marker in [
        " feat.", " feat ", " ft.", " ft ", " prod.", " prod ", " w/ ", " p. ",
    ] {
        if let Some(pos) = low.find(marker)
            && pos >= 2
            && out.is_char_boundary(pos)
        {
            out.truncate(pos);
            break;
        }
    }
    out.trim().to_string()
}

/// Parses `.lrc` (including `[offset:+/-ms]`, section headers like `[Куплет]` / `[Припев]`,
/// empty `[mm:ss.xx]` instrumental break markers, and `<mm:ss.xx>word` enhanced karaoke word tags!).
pub fn parse_lrc(lrc: &str) -> Vec<LyricLine> {
    let mut global_offset_secs = 0.0_f64;
    // First pass: extract `[offset:...]` so it applies consistently to every line regardless of tag order.
    for raw_line in lrc.lines() {
        let trimmed_line = raw_line.trim();
        if let Some(off_inner) = trimmed_line
            .strip_prefix("[offset:")
            .and_then(|s| s.strip_suffix(']'))
            && let Ok(ms) = off_inner.trim().parse::<f64>()
            && ms.is_finite()
        {
            global_offset_secs = -(ms / 1000.0);
        }
    }

    #[derive(Clone)]
    struct RawEvent {
        ts: f64,
        text: String,
        words: Vec<LyricWord>,
        is_break: bool,
        section: Option<String>,
    }
    let mut events: Vec<RawEvent> = Vec::new();
    let mut pending_section: Option<String> = None;

    for raw_line in lrc.lines() {
        let trimmed_line = raw_line.trim();
        if trimmed_line.is_empty()
            || (trimmed_line.starts_with("[offset:") && trimmed_line.ends_with(']'))
        {
            continue;
        }

        let mut rest = trimmed_line;
        let mut timestamps = Vec::new();
        while rest.starts_with('[') {
            let Some(close) = rest.find(']') else {
                break;
            };
            let tag = &rest[1..close];
            if let Some(secs) = parse_lrc_timestamp(tag) {
                timestamps.push(secs);
                rest = rest[close + 1..].trim_start();
            } else {
                break;
            }
        }
        if timestamps.is_empty() {
            if let Some(sec) = parse_section_header(trimmed_line) {
                pending_section = Some(sec.label);
            }
            continue;
        }

        let trimmed_rest = rest.trim();
        if let Some(sec) = parse_section_header(trimmed_rest) {
            pending_section = Some(sec.label);
            continue;
        }

        let (clean_text, words) = parse_enhanced_word_tags(trimmed_rest);
        let is_music_symbol_only = {
            let t = clean_text.trim();
            t.is_empty()
                || t == "♪"
                || t == "♫"
                || t == "..."
                || t == "…"
                || t.eq_ignore_ascii_case("[instrumental]")
        };

        let mut sec_for_first = if is_music_symbol_only {
            None
        } else {
            pending_section.take()
        };
        for ts in timestamps {
            events.push(RawEvent {
                ts: (ts + global_offset_secs).max(0.0),
                text: clean_text.clone(),
                words: words.clone(),
                is_break: is_music_symbol_only,
                section: sec_for_first.take(),
            });
        }
    }

    events.sort_by(|a, b| a.ts.partial_cmp(&b.ts).unwrap_or(std::cmp::Ordering::Equal));

    let mut lines: Vec<LyricLine> = Vec::new();
    for ev in events {
        if ev.is_break {
            // Empty `[mm:ss.xx]` or `♪` marks exact end of the previous vocal line (instrumental break)!
            if let Some(prev) = lines.last_mut()
                && prev.end_secs.is_none()
                && ev.ts > prev.time_secs + 0.20
            {
                prev.end_secs = Some(ev.ts);
            }
        } else {
            lines.push(LyricLine {
                time_secs: ev.ts,
                end_secs: ev.words.last().map(|w| w.end_secs),
                text: ev.text,
                words: ev.words,
                section: ev.section,
            });
        }
    }
    lines
}

/// Parses Enhanced LRC `<mm:ss.xx>word1 <mm:ss.xx>word2` tags if present; always strips `<...>` cleanly.
fn parse_enhanced_word_tags(raw: &str) -> (String, Vec<LyricWord>) {
    if !raw.contains('<') || !raw.contains('>') {
        return (raw.to_string(), Vec::new());
    }
    let mut tagged_segments: Vec<(f64, String)> = Vec::new();
    let mut plain_out = String::new();
    let mut rest = raw;

    while let Some(lt) = rest.find('<') {
        let before = &rest[..lt];
        if !before.is_empty() {
            plain_out.push_str(before);
            if let Some(last) = tagged_segments.last_mut() {
                last.1.push_str(before);
            }
        }
        let after_lt = &rest[lt + 1..];
        let Some(gt) = after_lt.find('>') else {
            plain_out.push_str(&rest[lt..]);
            break;
        };
        let tag_body = &after_lt[..gt];
        if let Some(ts) = parse_lrc_timestamp(tag_body) {
            tagged_segments.push((ts, String::new()));
        }
        rest = &after_lt[gt + 1..];
    }
    if !rest.is_empty() {
        plain_out.push_str(rest);
        if let Some(last) = tagged_segments.last_mut() {
            last.1.push_str(rest);
        }
    }

    let clean = plain_out.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut words = Vec::new();
    for i in 0..tagged_segments.len() {
        let (st, ref txt) = tagged_segments[i];
        let w_trim = txt.trim();
        if w_trim.is_empty() {
            continue;
        }
        let next_st = tagged_segments
            .get(i + 1)
            .map(|(ns, _)| *ns)
            .unwrap_or(st + (w_trim.chars().count() as f64 * 0.085).clamp(0.18, 0.90));
        // Split if multiple whitespace words shared one tag
        let sub_words: Vec<&str> = w_trim.split_whitespace().collect();
        let sub_dur = ((next_st - st).max(0.10)) / sub_words.len().max(1) as f64;
        for (si, sw) in sub_words.into_iter().enumerate() {
            let ws = st + si as f64 * sub_dur;
            words.push(LyricWord {
                start_secs: ws,
                end_secs: ws + sub_dur,
                text: sw.to_string(),
            });
        }
    }
    (clean, words)
}

/// Parses NetEase `klyric` format: `[12340,3210](12340,410,0)word1 (12750,380,0)word2`
fn parse_netease_klyric(klyric: &str) -> Vec<LyricLine> {
    let mut out = Vec::new();
    for raw_line in klyric.lines() {
        let line = raw_line.trim();
        if !line.starts_with('[') {
            continue;
        }
        let Some(close_br) = line.find(']') else {
            continue;
        };
        let header = &line[1..close_br];
        let Some((st_ms_s, dur_ms_s)) = header.split_once(',') else {
            continue;
        };
        let Ok(st_ms) = st_ms_s.trim().parse::<f64>() else {
            continue;
        };
        let Ok(dur_ms) = dur_ms_s.trim().parse::<f64>() else {
            continue;
        };
        let line_start = st_ms / 1000.0;
        let line_end = (st_ms + dur_ms) / 1000.0;

        let mut rest = &line[close_br + 1..];
        let mut words: Vec<LyricWord> = Vec::new();
        let mut text_buf = String::new();

        while let Some(open_p) = rest.find('(') {
            let Some(rel_close_p) = rest[open_p..].find(')') else {
                break;
            };
            let close_p = open_p + rel_close_p;
            let meta = &rest[open_p + 1..close_p];
            let after_meta = &rest[close_p + 1..];
            let next_open = after_meta.find('(').unwrap_or(after_meta.len());
            let token_raw = &after_meta[..next_open];
            text_buf.push_str(token_raw);

            let mut parts = meta.split(',');
            if let (Some(ws_s), Some(wd_s)) = (parts.next(), parts.next())
                && let (Ok(ws_ms), Ok(wd_ms)) = (ws_s.parse::<f64>(), wd_s.parse::<f64>())
            {
                let trimmed = token_raw.trim();
                if !trimmed.is_empty() {
                    words.push(LyricWord {
                        start_secs: ws_ms / 1000.0,
                        end_secs: (ws_ms + wd_ms.max(80.0)) / 1000.0,
                        text: trimmed.to_string(),
                    });
                }
            }
            rest = &after_meta[next_open..];
        }

        let clean_text = text_buf.split_whitespace().collect::<Vec<_>>().join(" ");
        if !clean_text.is_empty() {
            out.push(LyricLine {
                time_secs: line_start,
                end_secs: Some(line_end),
                text: clean_text,
                words,
                section: None,
            });
        }
    }
    out
}

fn parse_lrc_timestamp(tag: &str) -> Option<f64> {
    let (m_str, s_str) = tag.split_once(':')?;
    let mins: f64 = m_str.trim().parse().ok()?;
    let secs: f64 = s_str.trim().replace(':', ".").parse().ok()?;
    if !mins.is_finite() || mins < 0.0 || !(0.0..60.0).contains(&secs) {
        return None;
    }
    let timestamp = mins * 60.0 + secs;
    timestamp.is_finite().then_some(timestamp)
}

fn url_encode(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

/// Normalizes text into clean alphanumeric tokens (`ё` -> `е`), preventing false 2-char substring collisions!
fn normalize_tokens(s: &str) -> Vec<String> {
    s.to_lowercase()
        .replace('ё', "е")
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .filter(|w| {
            !matches!(
                *w,
                "the"
                    | "and"
                    | "feat"
                    | "ft"
                    | "prod"
                    | "by"
                    | "official"
                    | "audio"
                    | "video"
                    | "sped"
                    | "speed"
                    | "up"
                    | "slowed"
                    | "reverb"
                    | "remix"
                    | "version"
                    | "nightcore"
            )
        })
        .map(|w| {
            // Normalize leet-speak digits inside mixed alphanumeric handles (e.g. `3g0th2002` <-> `3goth2002`)
            if w.chars().any(|c| c.is_alphabetic()) && w.chars().any(|c| c.is_ascii_digit()) {
                w.replace('0', "o")
            } else {
                w.to_string()
            }
        })
        .collect()
}

/// Strict token similarity in `0.0 ..= 1.0`. Never matches short tokens inside unrelated longer words!
fn strict_token_similarity(want: &[String], cand: &[String]) -> f64 {
    if want.is_empty() || cand.is_empty() {
        return 0.0;
    }
    let mut matched = 0.0_f64;
    for w in want {
        let w_chars = w.chars().count();
        let best_for_w = cand
            .iter()
            .map(|cw| {
                if cw == w {
                    1.0
                } else {
                    let c_chars = cw.chars().count();
                    let min_l = w_chars.min(c_chars);
                    let max_l = w_chars.max(c_chars);
                    // Only allow prefix/stem match when tokens are >= 4 chars and >= 75% same length
                    if min_l >= 4
                        && (min_l as f64 / max_l as f64) >= 0.75
                        && (cw.starts_with(w) || w.starts_with(cw))
                    {
                        0.85
                    } else {
                        0.0
                    }
                }
            })
            .fold(0.0_f64, f64::max);
        matched += best_for_w;
    }

    // Coverage of wanted tokens, gently penalized if candidate adds tons of unrelated words
    let recall = matched / want.len() as f64;
    let precision = matched / cand.len() as f64;
    (recall * 0.78 + precision * 0.22).clamp(0.0, 1.0)
}

/// Strict guard preventing wrong songs from EVER being accepted!
fn is_verified_song_match(
    want_artist: &str,
    want_title: &str,
    cand_artist: &str,
    cand_title: &str,
    artist_is_strict: bool,
) -> Option<f64> {
    let wt = normalize_tokens(want_title);
    let ct = normalize_tokens(cand_title);
    let title_sim = strict_token_similarity(&wt, &ct);
    if title_sim < 0.62 {
        return None;
    }

    let wa = normalize_tokens(want_artist);
    let ca = normalize_tokens(cand_artist);
    let artist_sim = if wa.is_empty() || ca.is_empty() {
        0.0
    } else {
        strict_token_similarity(&wa, &ca)
    };

    if artist_is_strict && !wa.is_empty() {
        // When artist was explicitly parsed from "Artist - Title" or "Title by Artist", require artist match
        // (unless title is a multi-word >=3 token near-exact match >= 0.92)
        if artist_sim < 0.45 && !(wt.len() >= 3 && title_sim >= 0.92) {
            return None;
        }
    } else if !wa.is_empty() && artist_sim < 0.35 && title_sim < 0.80 {
        // When artist came only from SoundCloud uploader (could be reuploader), require high title confidence
        return None;
    }

    Some(title_sim * 0.70 + artist_sim * 0.30)
}

#[derive(Debug, Deserialize)]
struct LrcLibResponse {
    #[serde(rename = "trackName")]
    track_name: Option<String>,
    #[serde(rename = "artistName")]
    artist_name: Option<String>,
    duration: Option<f64>,
    #[allow(dead_code)]
    instrumental: Option<bool>,
    #[serde(rename = "plainLyrics")]
    plain_lyrics: Option<String>,
    #[serde(rename = "syncedLyrics")]
    synced_lyrics: Option<String>,
}

/// Identifies the canonical original song via iTunes + Deezer **in parallel** (`2.4s` cap) for instant speed!
pub async fn identify_track(
    net: &Arc<NetClient>,
    track: &Track,
    override_query: Option<&str>,
) -> Option<TrackIdentification> {
    let parsed = match override_query {
        Some(ov) if !ov.trim().is_empty() => parse_and_clean_track(ov, ""),
        _ => parse_and_clean_track(&track.title, track.user.display_name()),
    };
    let track_dur_secs = (track.duration_ms() as f64 / 1000.0).max(1.0);
    let primary_q = if parsed.artist.is_empty() {
        parsed.title.clone()
    } else {
        format!("{} {}", parsed.artist, parsed.title)
    };
    if primary_q.trim().is_empty() {
        return None;
    }

    let itunes_url = format!(
        "https://itunes.apple.com/search?media=music&entity=song&limit=6&term={}",
        url_encode(&primary_q)
    );
    let deezer_url = format!(
        "https://api.deezer.com/search?limit=6&q={}",
        url_encode(&primary_q)
    );

    let (it_res, dz_res) = tokio::join!(
        tokio::time::timeout(
            std::time::Duration::from_millis(2400),
            net.get_bytes(&itunes_url, &[("Accept", "application/json")])
        ),
        tokio::time::timeout(
            std::time::Duration::from_millis(2400),
            net.get_bytes(&deezer_url, &[("Accept", "application/json")])
        ),
    );

    if let Ok(Ok(resp)) = it_res
        && resp.status.is_success()
        && let Ok(val) = resp.json::<Value>()
        && let Some(results) = val.get("results").and_then(|r| r.as_array())
        && let Some(best) = pick_best_itunes_match(results, &parsed, track_dur_secs)
    {
        let orig_dur = best
            .get("trackTimeMillis")
            .and_then(|v| v.as_f64())
            .map(|ms| ms / 1000.0);
        let speed_ratio = compute_speed_ratio(
            orig_dur,
            track_dur_secs,
            parsed.variant,
            parsed.explicit_speed,
        );
        let variant = infer_variant_from_ratio(parsed.variant, speed_ratio);
        let year = best
            .get("releaseDate")
            .and_then(|v| v.as_str())
            .and_then(|s| s.get(0..4))
            .map(|s| s.to_string());
        return Some(TrackIdentification {
            original_artist: best
                .get("artistName")
                .and_then(|v| v.as_str())
                .unwrap_or(&parsed.artist)
                .to_string(),
            original_title: best
                .get("trackName")
                .and_then(|v| v.as_str())
                .unwrap_or(&parsed.title)
                .to_string(),
            album: best
                .get("collectionName")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string()),
            release_year: year,
            original_duration_secs: orig_dur,
            variant,
            speed_ratio,
            source: "iTunes Match".to_string(),
            artwork_url: best
                .get("artworkUrl100")
                .and_then(|v| v.as_str())
                .map(|s| s.replace("100x100bb", "500x500bb")),
        });
    }

    if let Ok(Ok(resp)) = dz_res
        && resp.status.is_success()
        && let Ok(val) = resp.json::<Value>()
        && let Some(items) = val.get("data").and_then(|d| d.as_array())
        && let Some(best) = pick_best_deezer_match(items, &parsed, track_dur_secs)
    {
        let orig_artist = best
            .get("artist")
            .and_then(|a| a.get("name"))
            .and_then(|v| v.as_str())
            .unwrap_or(&parsed.artist)
            .to_string();
        let orig_title = best
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or(&parsed.title)
            .to_string();
        let orig_dur = best.get("duration").and_then(|v| v.as_f64());
        let speed_ratio = compute_speed_ratio(
            orig_dur,
            track_dur_secs,
            parsed.variant,
            parsed.explicit_speed,
        );
        let variant = infer_variant_from_ratio(parsed.variant, speed_ratio);
        return Some(TrackIdentification {
            original_artist: orig_artist,
            original_title: orig_title,
            album: best
                .get("album")
                .and_then(|a| a.get("title"))
                .and_then(|v| v.as_str())
                .map(|s| s.to_string()),
            release_year: None,
            original_duration_secs: orig_dur,
            variant,
            speed_ratio,
            source: "Deezer Match".to_string(),
            artwork_url: best
                .get("album")
                .and_then(|a| a.get("cover_medium"))
                .and_then(|v| v.as_str())
                .map(|s| s.to_string()),
        });
    }

    if !parsed.title.is_empty() {
        Some(TrackIdentification {
            original_artist: parsed.artist,
            original_title: parsed.title,
            album: None,
            release_year: None,
            original_duration_secs: None,
            variant: parsed.variant,
            speed_ratio: parsed.explicit_speed.unwrap_or(match parsed.variant {
                TrackVariant::SpeedUp | TrackVariant::Nightcore => 1.20,
                TrackVariant::Slowed => 0.85,
                _ => 1.0,
            }),
            source: "Smart Parser".to_string(),
            artwork_url: None,
        })
    } else {
        None
    }
}

fn pick_best_itunes_match<'a>(
    results: &'a [Value],
    parsed: &ParsedTrackQuery,
    track_dur_secs: f64,
) -> Option<&'a Value> {
    results
        .iter()
        .filter_map(|item| {
            let t = item.get("trackName").and_then(|v| v.as_str()).unwrap_or("");
            let a = item
                .get("artistName")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let sim = is_verified_song_match(
                &parsed.artist,
                &parsed.title,
                a,
                t,
                parsed.artist_from_title,
            )?;
            let dur = item
                .get("trackTimeMillis")
                .and_then(|v| v.as_f64())
                .map(|ms| ms / 1000.0)
                .unwrap_or(track_dur_secs);
            let dur_bonus = if (dur - track_dur_secs).abs() <= 6.0 {
                0.18
            } else {
                0.0
            };
            let clean_bonus =
                if !t.to_lowercase().contains("sped up") && !t.to_lowercase().contains("slowed") {
                    0.06
                } else {
                    0.0
                };
            Some((item, ((sim + dur_bonus + clean_bonus) * 1000.0) as i32))
        })
        .max_by_key(|(_, sc)| *sc)
        .map(|(item, _)| item)
}

fn pick_best_deezer_match<'a>(
    items: &'a [Value],
    parsed: &ParsedTrackQuery,
    track_dur_secs: f64,
) -> Option<&'a Value> {
    items
        .iter()
        .filter_map(|item| {
            let t = item.get("title").and_then(|v| v.as_str()).unwrap_or("");
            let a = item
                .get("artist")
                .and_then(|ar| ar.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let sim = is_verified_song_match(
                &parsed.artist,
                &parsed.title,
                a,
                t,
                parsed.artist_from_title,
            )?;
            let dur = item
                .get("duration")
                .and_then(|v| v.as_f64())
                .unwrap_or(track_dur_secs);
            let dur_bonus = if (dur - track_dur_secs).abs() <= 6.0 {
                0.18
            } else {
                0.0
            };
            Some((item, ((sim + dur_bonus) * 1000.0) as i32))
        })
        .max_by_key(|(_, sc)| *sc)
        .map(|(item, _)| item)
}

fn compute_speed_ratio(
    orig_dur: Option<f64>,
    track_dur: f64,
    variant: TrackVariant,
    explicit_speed: Option<f64>,
) -> f64 {
    if let Some(exp) = explicit_speed {
        return exp;
    }
    if let Some(orig) = orig_dur
        && orig > 25.0
        && track_dur > 15.0
    {
        let r = orig / track_dur;
        if variant != TrackVariant::Original && (0.62..=1.60).contains(&r) {
            return r;
        }
        // Only auto-infer unlabeled SpeedUp/Slowed if ratio hits classic unmistakable bands
        if (1.17..=1.36).contains(&r) || (0.75..=0.86).contains(&r) {
            return r;
        }
    }
    match variant {
        TrackVariant::SpeedUp | TrackVariant::Nightcore => 1.20,
        TrackVariant::Slowed => 0.85,
        _ => 1.0,
    }
}

fn infer_variant_from_ratio(parsed: TrackVariant, ratio: f64) -> TrackVariant {
    if parsed != TrackVariant::Original {
        return parsed;
    }
    if ratio >= 1.15 {
        TrackVariant::SpeedUp
    } else if ratio <= 0.87 {
        TrackVariant::Slowed
    } else {
        TrackVariant::Original
    }
}

/// Persists updated per-track user offset (`offset_secs`) to SQLite cache.
pub fn save_lyrics_offset(storage: &Arc<Storage>, lyrics: &TrackLyrics) {
    cache_lyrics(storage, lyrics.track_id, lyrics);
}

/// Fetches synced/plain lyrics with strict title+artist verification:
/// `LRCLIB (exact/search) -> NetEase KLyric/LRC -> Lyrics.ovh -> Genius -> SoundCloud Description`.
pub async fn fetch_track_lyrics(
    net: &Arc<NetClient>,
    storage: &Arc<Storage>,
    track: &Track,
) -> TrackLyrics {
    fetch_track_lyrics_with_override(net, storage, track, None, false).await
}

pub async fn fetch_track_lyrics_with_override(
    net: &Arc<NetClient>,
    storage: &Arc<Storage>,
    track: &Track,
    custom_query: Option<&str>,
    force_refresh: bool,
) -> TrackLyrics {
    let mut prev_offset = 0.0_f64;
    if let Some(raw) = storage.get_lyrics_cache(track.id)
        && let Ok(cached) = serde_json::from_str::<TrackLyrics>(&raw)
    {
        prev_offset = cached.offset_secs;
        if !force_refresh
            && custom_query.is_none()
            && cached.schema_version >= LYRICS_SCHEMA_VERSION
            && cached.found
        {
            return cached;
        }
    }

    let parsed = parse_and_clean_track(&track.title, track.user.display_name());
    let track_dur_secs = (track.duration_ms() as f64 / 1000.0).max(1.0);
    let has_manual_override = custom_query.is_some_and(|q| !q.trim().is_empty());

    // Run identification (iTunes + Deezer) AND initial LRCLIB + NetEase IN PARALLEL for instant speed!
    let base_artist = if let Some(ov) = custom_query {
        parse_and_clean_track(ov, "").artist
    } else {
        parsed.artist.clone()
    };
    let base_title = if let Some(ov) = custom_query {
        parse_and_clean_track(ov, "").title
    } else {
        parsed.title.clone()
    };
    let primary_q = if base_artist.is_empty() {
        base_title.clone()
    } else {
        format!("{base_artist} {base_title}")
    };

    let is_tempo_modified_init =
        parsed.variant != TrackVariant::Original || parsed.explicit_speed.is_some();

    let lrc_url_primary = format!("https://lrclib.net/api/search?q={}", url_encode(&primary_q));
    let lrc_url_title = format!(
        "https://lrclib.net/api/search?q={}",
        url_encode(&base_title)
    );

    let (identified, lrc_p_res, lrc_t_res, netease_res) = tokio::join!(
        identify_track(net, track, custom_query),
        tokio::time::timeout(
            std::time::Duration::from_millis(2200),
            net.get_bytes(
                &lrc_url_primary,
                &[("User-Agent", "Rustsound/0.6 (https://soundcloud.com)")]
            )
        ),
        async {
            if !base_title.is_empty() && base_title != primary_q {
                tokio::time::timeout(
                    std::time::Duration::from_millis(2200),
                    net.get_bytes(
                        &lrc_url_title,
                        &[("User-Agent", "Rustsound/0.6 (https://soundcloud.com)")],
                    ),
                )
                .await
                .ok()
                .and_then(|r| r.ok())
            } else {
                None
            }
        },
        tokio::time::timeout(
            std::time::Duration::from_millis(2200),
            fetch_netease_synced_lyrics(
                net,
                track.id,
                &base_artist,
                &base_title,
                parsed.artist_from_title && !has_manual_override,
                track_dur_secs,
                None,
                is_tempo_modified_init,
            )
        ),
    );

    let is_tempo_modified = is_tempo_modified_init
        || identified
            .as_ref()
            .is_some_and(|i| i.variant != TrackVariant::Original);

    let check_artist = identified
        .as_ref()
        .filter(|i| i.source != "Smart Parser" && !i.original_artist.is_empty())
        .map(|i| i.original_artist.as_str())
        .unwrap_or(&base_artist);
    let check_title = identified
        .as_ref()
        .filter(|i| i.source != "Smart Parser" && !i.original_title.is_empty())
        .map(|i| i.original_title.as_str())
        .unwrap_or(&base_title);

    // Collect ALL verified candidates across LRCLIB + NetEase + Genius (with score + badge!)
    let mut scored_cands: Vec<(i32, LyricCandidate)> = Vec::new();
    let mut seen_keys: std::collections::HashSet<String> = std::collections::HashSet::new();

    let mut lrc_batches: Vec<Vec<LrcLibResponse>> = Vec::new();
    if let Ok(Ok(resp)) = lrc_p_res
        && resp.status.is_success()
        && let Ok(items) = resp.json::<Vec<LrcLibResponse>>()
    {
        lrc_batches.push(items);
    }
    if let Some(resp) = lrc_t_res
        && resp.status.is_success()
        && let Ok(items) = resp.json::<Vec<LrcLibResponse>>()
    {
        lrc_batches.push(items);
    }

    let push_lrclib_batch =
        |items: Vec<LrcLibResponse>,
         scored: &mut Vec<(i32, LyricCandidate)>,
         seen: &mut std::collections::HashSet<String>| {
            for item in items {
                let has_sync = item
                    .synced_lyrics
                    .as_deref()
                    .is_some_and(|s| !s.trim().is_empty());
                let has_plain = item
                    .plain_lyrics
                    .as_deref()
                    .is_some_and(|s| !s.trim().is_empty());
                if !has_sync && !has_plain {
                    continue;
                }
                let ca = item.artist_name.as_deref().unwrap_or("");
                let ct = item.track_name.as_deref().unwrap_or("");
                let sim = if has_manual_override {
                    strict_token_similarity(&normalize_tokens(check_title), &normalize_tokens(ct))
                        .max(0.65)
                } else {
                    match is_verified_song_match(
                        check_artist,
                        check_title,
                        ca,
                        ct,
                        parsed.artist_from_title,
                    )
                    .or_else(|| {
                        is_verified_song_match(
                            &base_artist,
                            &base_title,
                            ca,
                            ct,
                            parsed.artist_from_title,
                        )
                    }) {
                        Some(s) => s,
                        None => continue,
                    }
                };

                let dur_diff = item
                    .duration
                    .map(|d| (d - track_dur_secs).abs())
                    .unwrap_or(45.0);
                if !is_tempo_modified && dur_diff > 32.0 {
                    continue;
                }
                let dur_score = if dur_diff <= 3.5 {
                    200
                } else if dur_diff <= 8.0 {
                    100
                } else if is_tempo_modified {
                    20
                } else {
                    -(dur_diff as i32 * 3)
                };
                let sync_bonus = if has_sync { 220 } else { 0 };
                let total_score = (sim * 400.0) as i32 + sync_bonus + dur_score;

                let mut synced = item
                    .synced_lyrics
                    .as_deref()
                    .map(parse_lrc)
                    .unwrap_or_default();
                let mut time_scale = 1.0_f64;
                if let Some(orig_dur) = item.duration {
                    time_scale = apply_tempo_scaling_if_needed(
                        &mut synced,
                        orig_dur,
                        track_dur_secs,
                        is_tempo_modified,
                    );
                }
                let plain = item
                    .plain_lyrics
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());

                let badge = if dur_diff <= 4.0 && !synced.is_empty() {
                    "✓ длина совпадает".to_string()
                } else if (time_scale - 1.0).abs() > 0.04 {
                    format!("темп x{:.2}", 1.0 / time_scale)
                } else if !synced.is_empty() {
                    "синхр".to_string()
                } else {
                    "без таймкодов".to_string()
                };

                let dedup_key = format!(
                    "lrc|{}|{}|{}|{}",
                    ca.to_lowercase(),
                    ct.to_lowercase(),
                    item.duration.map(|d| d.round() as u64).unwrap_or(0),
                    !synced.is_empty()
                );
                if !seen.insert(dedup_key) {
                    continue;
                }

                let src = if (time_scale - 1.0).abs() > 0.04 {
                    format!("LRCLIB (x{:.2})", 1.0 / time_scale)
                } else {
                    "LRCLIB".to_string()
                };
                scored.push((
                    total_score,
                    LyricCandidate {
                        title: ct.to_string(),
                        artist: ca.to_string(),
                        source: src,
                        duration_secs: item.duration,
                        match_badge: badge,
                        synced,
                        plain,
                        time_scale,
                    },
                ));
            }
        };

    for batch in lrc_batches {
        push_lrclib_batch(batch, &mut scored_cands, &mut seen_keys);
    }

    // If iTunes/Deezer discovered a cleaner canonical artist (e.g. `3g0th2002` instead of `3goth2002`)
    // and we got 0 LRCLIB synced hits so far, do ONE fast canonical LRCLIB lookup!
    let has_any_synced = scored_cands.iter().any(|(_, c)| !c.synced.is_empty());
    if !has_any_synced
        && let Some(ref idf) = identified
        && idf.source != "Smart Parser"
        && !idf.original_title.is_empty()
        && (idf.original_artist != base_artist || idf.original_title != base_title)
    {
        let canon_q = format!("{} {}", idf.original_artist, idf.original_title);
        let u = format!("https://lrclib.net/api/search?q={}", url_encode(&canon_q));
        if let Ok(Ok(resp)) = tokio::time::timeout(
            std::time::Duration::from_millis(2600),
            net.get_bytes(
                &u,
                &[("User-Agent", "Rustsound/0.6 (https://soundcloud.com)")],
            ),
        )
        .await
            && resp.status.is_success()
            && let Ok(items) = resp.json::<Vec<LrcLibResponse>>()
        {
            push_lrclib_batch(items, &mut scored_cands, &mut seen_keys);
        }
    }

    if let Ok(Some(ne)) = netease_res {
        let sc = if ne.source.contains("Karaoke") {
            640
        } else {
            560
        };
        scored_cands.push((
            sc,
            LyricCandidate {
                title: ne.matched_title.unwrap_or_else(|| check_title.to_string()),
                artist: ne
                    .matched_artist
                    .unwrap_or_else(|| check_artist.to_string()),
                source: ne.source,
                duration_secs: None,
                match_badge: if (ne.time_scale - 1.0).abs() > 0.04 {
                    format!("темп x{:.2}", 1.0 / ne.time_scale)
                } else {
                    "синхр".to_string()
                },
                synced: ne.synced,
                plain: ne.plain,
                time_scale: ne.time_scale,
            },
        ));
    }

    // Check SoundCloud track description itself as an extra candidate if it looks like lyrics
    if let Some(ref desc) = track.description
        && looks_like_lyrics_in_description(desc)
    {
        scored_cands.push((
            220,
            LyricCandidate {
                title: track.title.clone(),
                artist: track.user.display_name().to_string(),
                source: "SoundCloud Description".to_string(),
                duration_secs: Some(track_dur_secs),
                match_badge: "описание трека".to_string(),
                synced: Vec::new(),
                plain: Some(desc.trim().to_string()),
                time_scale: 1.0,
            },
        ));
    }

    scored_cands.sort_by_key(|a| std::cmp::Reverse(a.0));

    if !scored_cands.is_empty() {
        let mut iter = scored_cands.into_iter().map(|(_, c)| c);
        let winner = iter.next().unwrap();
        let alternatives: Vec<LyricCandidate> = iter.take(7).collect();
        let res = TrackLyrics {
            schema_version: LYRICS_SCHEMA_VERSION,
            track_id: track.id,
            synced: winner.synced,
            plain: winner.plain,
            source: winner.source,
            matched_title: Some(winner.title),
            matched_artist: Some(winner.artist),
            instrumental: false,
            found: true,
            identified,
            time_scale: winner.time_scale,
            offset_secs: prev_offset,
            alternatives,
            whisper_aligned: false,
            alignment_revision: 0,
        };
        cache_lyrics(storage, track.id, &res);
        return res;
    }

    let miss = TrackLyrics::not_found(track.id, identified);
    cache_lyrics(storage, track.id, &miss);
    miss
}

#[allow(clippy::too_many_arguments)]
async fn fetch_netease_synced_lyrics(
    net: &Arc<NetClient>,
    track_id: u64,
    want_artist: &str,
    want_title: &str,
    strict_artist: bool,
    track_dur_secs: f64,
    identified: Option<TrackIdentification>,
    is_tempo_modified: bool,
) -> Option<TrackLyrics> {
    let q = if want_artist.is_empty() {
        want_title.to_string()
    } else {
        format!("{want_artist} {want_title}")
    };
    let search_url = format!(
        "https://music.163.com/api/search/get/web?type=1&limit=6&s={}",
        url_encode(&q)
    );
    let resp = net
        .get_bytes(
            &search_url,
            &[
                ("Accept", "application/json"),
                ("Referer", "https://music.163.com/"),
            ],
        )
        .await
        .ok()?;
    if !resp.status.is_success() {
        return None;
    }
    let val: Value = resp.json().ok()?;
    let songs = val.get("result")?.get("songs")?.as_array()?;

    let (song_id, matched_a, matched_t, orig_dur) = songs
        .iter()
        .filter_map(|s| {
            let id = s.get("id")?.as_u64()?;
            let ct = s.get("name")?.as_str()?;
            let ca = s
                .get("artists")
                .and_then(|arr| arr.as_array())
                .and_then(|arr| arr.first())
                .and_then(|a| a.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let sim = is_verified_song_match(want_artist, want_title, ca, ct, strict_artist)?;
            let dur = s
                .get("duration")
                .and_then(|v| v.as_f64())
                .map(|ms| ms / 1000.0)
                .unwrap_or(track_dur_secs);
            let dur_diff = (dur - track_dur_secs).abs();
            if !is_tempo_modified && dur_diff > 26.0 {
                return None;
            }
            let dur_bonus = if dur_diff <= 4.0 { 160 } else { 0 };
            Some((
                (id, ca.to_string(), ct.to_string(), dur),
                (sim * 400.0) as i32 + dur_bonus,
            ))
        })
        .max_by_key(|(_, sc)| *sc)
        .map(|(info, _)| info)?;

    let lyr_url = format!("https://music.163.com/api/song/lyric?id={song_id}&lv=1&kv=1");
    let lyr_resp = net
        .get_bytes(
            &lyr_url,
            &[
                ("Accept", "application/json"),
                ("Referer", "https://music.163.com/"),
            ],
        )
        .await
        .ok()?;
    if !lyr_resp.status.is_success() {
        return None;
    }
    let lyr_json: Value = lyr_resp.json().ok()?;

    // Prefer word-by-word `klyric` if available, else standard `lrc`
    let mut synced = lyr_json
        .get("klyric")
        .and_then(|k| k.get("lyric"))
        .and_then(|v| v.as_str())
        .map(parse_netease_klyric)
        .filter(|v| v.len() >= 3)
        .unwrap_or_default();

    let is_klyric = !synced.is_empty();
    if synced.is_empty() {
        synced = lyr_json
            .get("lrc")
            .and_then(|l| l.get("lyric"))
            .and_then(|v| v.as_str())
            .map(parse_lrc)
            .unwrap_or_default();
    }
    if synced.len() < 2 {
        return None;
    }

    let time_scale =
        apply_tempo_scaling_if_needed(&mut synced, orig_dur, track_dur_secs, is_tempo_modified);
    let source = if is_klyric {
        "NetEase Karaoke".to_string()
    } else if (time_scale - 1.0).abs() > 0.04 {
        format!("NetEase LRC (sync x{:.2})", 1.0 / time_scale)
    } else {
        "NetEase LRC".to_string()
    };

    Some(TrackLyrics {
        schema_version: LYRICS_SCHEMA_VERSION,
        track_id,
        synced,
        plain: None,
        source,
        matched_title: Some(matched_t),
        matched_artist: Some(matched_a),
        instrumental: false,
        found: true,
        identified,
        time_scale,
        offset_secs: 0.0,
        alternatives: Vec::new(),
        whisper_aligned: false,
            alignment_revision: 0,
    })
}

#[allow(dead_code)]
async fn fetch_genius_lyrics_verified(
    net: &Arc<NetClient>,
    want_artist: &str,
    want_title: &str,
    strict_artist: bool,
    manual_override: bool,
) -> Option<(String, String, String)> {
    let q = if want_artist.is_empty() {
        want_title.to_string()
    } else {
        format!("{want_artist} {want_title}")
    };
    let search_url = format!(
        "https://genius.com/api/search/multi?per_page=5&q={}",
        url_encode(&q)
    );
    let resp = net
        .get_bytes(
            &search_url,
            &[
                ("Accept", "application/json"),
                ("Referer", "https://genius.com/"),
            ],
        )
        .await
        .ok()?;
    if !resp.status.is_success() {
        return None;
    }
    let val: Value = resp.json().ok()?;
    let sections = val.get("response")?.get("sections")?.as_array()?;

    let mut best_hit: Option<(String, String, String, i32)> = None;
    for sec in sections {
        let ty = sec.get("type").and_then(|v| v.as_str()).unwrap_or("");
        if ty != "top_hit" && ty != "song" {
            continue;
        }
        let Some(hits) = sec.get("hits").and_then(|h| h.as_array()) else {
            continue;
        };
        for hit in hits {
            let Some(res) = hit.get("result") else {
                continue;
            };
            if hit.get("type").and_then(|v| v.as_str()) != Some("song")
                && res.get("_type").and_then(|v| v.as_str()) != Some("song")
            {
                continue;
            }
            let Some(u) = res.get("url").and_then(|v| v.as_str()) else {
                continue;
            };
            let hit_title = res.get("title").and_then(|v| v.as_str()).unwrap_or("");
            let hit_artist = res
                .get("primary_artist")
                .and_then(|a| a.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or("");

            // Reject Genius translations, romanizations, tracklists, interviews!
            let low_a = hit_artist.to_lowercase();
            let low_t = hit_title.to_lowercase();
            if low_a.contains("genius")
                || low_a.contains("translation")
                || low_a.contains("romanization")
                || low_t.contains("tracklist")
                || low_t.contains("annotated")
            {
                continue;
            }

            let sim = if manual_override {
                let s = strict_token_similarity(
                    &normalize_tokens(want_title),
                    &normalize_tokens(hit_title),
                );
                if s < 0.50 {
                    continue;
                }
                s
            } else {
                let Some(s) = is_verified_song_match(
                    want_artist,
                    want_title,
                    hit_artist,
                    hit_title,
                    strict_artist,
                ) else {
                    continue;
                };
                s
            };

            let sc = (sim * 1000.0) as i32;
            if best_hit.as_ref().is_none_or(|(_, _, _, b)| sc > *b) {
                best_hit = Some((
                    u.to_string(),
                    hit_artist.to_string(),
                    hit_title.to_string(),
                    sc,
                ));
            }
        }
    }

    let (page_url, hit_artist, hit_title, _) = best_hit?;
    let page_resp = net
        .get_bytes(&page_url, &[("Accept", "text/html")])
        .await
        .ok()?;
    if !page_resp.status.is_success() {
        return None;
    }
    let html = page_resp.text().ok()?;
    let extracted = extract_genius_html_lyrics(&html)?;
    Some((hit_artist, hit_title, extracted))
}

fn extract_genius_html_lyrics(html: &str) -> Option<String> {
    let mut out = String::new();
    let marker = "data-lyrics-container=\"true\"";
    let mut rest = html;
    while let Some(pos) = rest.find(marker) {
        rest = &rest[pos + marker.len()..];
        let Some(gt) = rest.find('>') else {
            break;
        };
        rest = &rest[gt + 1..];
        let mut depth = 1i32;
        let mut i = 0usize;
        let bytes = rest.as_bytes();
        let mut block_end = rest.len();
        while i < bytes.len() {
            if bytes[i] == b'<' {
                if rest[i..].starts_with("<div") {
                    depth += 1;
                } else if rest[i..].starts_with("</div") {
                    depth -= 1;
                    if depth == 0 {
                        block_end = i;
                        break;
                    }
                }
            }
            i += 1;
        }
        let chunk = &rest[..block_end];
        let text = strip_html_tags_preserving_breaks(chunk);
        if !text.trim().is_empty() {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(text.trim());
        }
        rest = &rest[block_end..];
    }
    let final_s = out.trim().to_string();
    if final_s.len() > 24 {
        Some(final_s)
    } else {
        None
    }
}

fn strip_html_tags_preserving_breaks(html: &str) -> String {
    let normalized = html
        .replace("<br/>", "\n")
        .replace("<br />", "\n")
        .replace("<br>", "\n")
        .replace("</p>", "\n");
    let mut out = String::with_capacity(normalized.len());
    let mut in_tag = false;
    for ch in normalized.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#x27;", "'")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&nbsp;", " ")
}

fn looks_like_lyrics_in_description(desc: &str) -> bool {
    let lines: Vec<&str> = desc
        .lines()
        .map(|l| l.trim())
        .filter(|l| {
            !l.is_empty()
                && !l.starts_with("http")
                && !l.starts_with('#')
                && !l.contains("instagram.com")
                && !l.contains("t.me/")
        })
        .collect();
    if lines.len() < 8 {
        return false;
    }
    let avg_len = lines.iter().map(|l| l.chars().count()).sum::<usize>() / lines.len();
    (12..=85).contains(&avg_len)
}

fn cache_lyrics(storage: &Arc<Storage>, track_id: u64, res: &TrackLyrics) {
    if let Ok(json) = serde_json::to_string(res) {
        let _ = storage.set_lyrics_cache(track_id, &json);
    }
}

/// Scales LRC timestamps ONLY when playing a genuine Speed-Up / Slowed / Nightcore upload
/// whose matched LRC was authored for the 1.0x original duration (`|orig_dur - track_dur| > 7s`).
/// Never warps normal 1.0x tracks just because of trimmed intros/outros!
fn apply_tempo_scaling_if_needed(
    synced: &mut [LyricLine],
    orig_dur: f64,
    track_dur_secs: f64,
    is_tempo_modified: bool,
) -> f64 {
    if !is_tempo_modified || orig_dur <= 25.0 || track_dur_secs <= 15.0 {
        return 1.0;
    }
    if (orig_dur - track_dur_secs).abs() <= 6.5 {
        // LRC is ALREADY synced to this exact speed-up / slowed version!
        return 1.0;
    }
    let ratio = track_dur_secs / orig_dur;
    if !(0.56..=1.68).contains(&ratio) || (ratio - 1.0).abs() < 0.07 {
        return 1.0;
    }
    for line in synced.iter_mut() {
        line.time_secs *= ratio;
        if let Some(ref mut e) = line.end_secs {
            *e *= ratio;
        }
        for w in &mut line.words {
            w.start_secs *= ratio;
            w.end_secs *= ratio;
        }
    }
    ratio
}

#[allow(dead_code)]
fn build_lyrics_from_lrclib(
    track_id: u64,
    item: LrcLibResponse,
    track_dur_secs: f64,
    mut identified: Option<TrackIdentification>,
    is_tempo_modified: bool,
) -> TrackLyrics {
    let mut synced = item
        .synced_lyrics
        .as_deref()
        .map(parse_lrc)
        .unwrap_or_default();

    let mut time_scale = 1.0_f64;
    if let Some(orig_dur) = item.duration {
        time_scale =
            apply_tempo_scaling_if_needed(&mut synced, orig_dur, track_dur_secs, is_tempo_modified);
        if (time_scale - 1.0).abs() > 0.04
            && let Some(ref mut idf) = identified
        {
            idf.original_duration_secs = Some(orig_dur);
            idf.speed_ratio = orig_dur / track_dur_secs;
            idf.variant = infer_variant_from_ratio(idf.variant, idf.speed_ratio);
        }
    }

    let plain = item
        .plain_lyrics
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let instrumental = item.instrumental.unwrap_or(false);
    let found = !synced.is_empty() || plain.is_some() || instrumental;
    let source = if (time_scale - 1.0).abs() > 0.04 {
        format!("LRCLIB (sync x{:.2})", 1.0 / time_scale)
    } else {
        "LRCLIB".to_string()
    };

    TrackLyrics {
        schema_version: LYRICS_SCHEMA_VERSION,
        track_id,
        synced,
        plain,
        source,
        matched_title: item.track_name,
        matched_artist: item.artist_name,
        instrumental,
        found,
        identified,
        time_scale,
        offset_secs: 0.0,
        alternatives: Vec::new(),
        whisper_aligned: false,
            alignment_revision: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_speed_up_and_slash_tags_and_by_artist() {
        let p1 = parse_and_clean_track("monster by skillet speed up", "xxxvirg0");
        assert_eq!(p1.artist.to_lowercase(), "skillet");
        assert_eq!(p1.title.to_lowercase(), "monster");
        assert_eq!(p1.variant, TrackVariant::SpeedUp);

        let p2 = parse_and_clean_track(
            "3goth2002 - когда я вырасту ///hexxd ///accelerated $",
            "consequences",
        );
        assert_eq!(p2.artist, "3goth2002");
        assert_eq!(p2.title, "когда я вырасту");
        assert_eq!(p2.variant, TrackVariant::SpeedUp);
    }

    #[test]
    fn rejects_wrong_songs_and_detects_instrumental_breaks() {
        // Unrelated song must NEVER pass strict verification
        assert!(
            is_verified_song_match("3goth2002", "когда я вырасту", "Drake", "Gods Plan", true)
                .is_none()
        );
        assert!(
            is_verified_song_match("skillet", "monster", "Lady Gaga", "Monster", true).is_none()
        );
        assert!(is_verified_song_match("skillet", "monster", "Skillet", "Monster", true).is_some());

        // Empty [00:14.00] marks instrumental break before next verse at [00:30.00]
        let lrc = "[00:10.00]Short vocal line\n[00:13.00]\n[00:30.00]Verse after solo\n";
        let lines = parse_lrc(lrc);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].end_secs, Some(13.0));

        let tl = TrackLyrics {
            schema_version: LYRICS_SCHEMA_VERSION,
            track_id: 1,
            synced: lines,
            plain: None,
            source: "LRCLIB".into(),
            matched_title: None,
            matched_artist: None,
            instrumental: false,
            found: true,
            identified: None,
            time_scale: 1.0,
            offset_secs: 0.0,
            alternatives: Vec::new(),
            whisper_aligned: false,
            alignment_revision: 0,
        };
        // Intro at 2.0s -> BeforeFirstLine (not marching!)
        assert!(matches!(
            tl.playback_cursor(2.0, 60.0),
            Some(LyricCursor::BeforeFirstLine { .. })
        ));
        // Singing at 11.5s -> ActiveLine
        assert!(matches!(
            tl.playback_cursor(11.5, 60.0),
            Some(LyricCursor::ActiveLine { idx: 0, .. })
        ));
        // Instrumental solo at 20.0s -> InstrumentalBreak (stopped marching!)
        assert!(matches!(
            tl.playback_cursor(20.0, 60.0),
            Some(LyricCursor::InstrumentalBreak {
                prev_idx: 0,
                next_idx: Some(1),
                ..
            })
        ));
    }

    #[test]
    fn parse_lrc_handles_multi_timestamps_sorting_and_millisecond_formats() {
        let lrc = "\
[ar:Demo Artist]
[ti:Demo Track]
[00:15.500]Second chorus
[00:05.25][00:25.75]Repeated hook
[00:01.5]Opening line
";
        let lines = parse_lrc(lrc);
        assert_eq!(lines.len(), 4);
        assert!((lines[0].time_secs - 1.5).abs() < 0.01);
        assert_eq!(lines[0].text, "Opening line");
        assert!((lines[1].time_secs - 5.25).abs() < 0.01);
        assert_eq!(lines[1].text, "Repeated hook");
        assert!((lines[2].time_secs - 15.5).abs() < 0.01);
        assert_eq!(lines[2].text, "Second chorus");
        assert!((lines[3].time_secs - 25.75).abs() < 0.01);
        assert_eq!(lines[3].text, "Repeated hook");
    }

    #[test]
    fn parse_lrc_preserves_sections_and_applies_global_offset() {
        let lrc = "\
[00:05.00] [Интро]
[00:06.00] First intro line
[Припев]
[00:12.00] Chorus line
[offset:1000]
";
        let lines = parse_lrc(lrc);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].section.as_deref(), Some("Интро"));
        assert!((lines[0].time_secs - 5.0).abs() < 0.01);
        assert_eq!(lines[1].section.as_deref(), Some("Припев"));
        assert!((lines[1].time_secs - 11.0).abs() < 0.01);
    }

    #[test]
    fn normalize_plain_merges_multiline_bracket_headers() {
        let plain = "[Scally Milano - Недоволен\nковбойкликера]\n[Куплет]\nСтрока 1";
        let out = normalize_plain_lyrics_lines(plain);
        assert_eq!(out[0], "[Scally Milano - Недоволен ковбойкликера]");
        assert_eq!(out[1], "[Куплет]");
        assert_eq!(out[2], "Строка 1");
        assert_eq!(parse_section_header(&out[1]).unwrap().kind, LyricSectionKind::Verse);
        assert_eq!(parse_section_header("[Припев]").unwrap().kind, LyricSectionKind::Chorus);
    }
}
