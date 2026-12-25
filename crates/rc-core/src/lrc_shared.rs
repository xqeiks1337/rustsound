//! Pure LRC parsing and shared lyric structures (desktop and Android).
use serde::{Deserialize, Serialize};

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

/// Keeps line and word timings finite and monotonic. A known invalid duration or
/// a line starting beyond the track means the caller should keep plain text.
pub fn normalize_lrc_timeline(lines: &mut [LyricLine], duration_secs: Option<f64>) -> bool {
    if lines.is_empty()
        || duration_secs.is_some_and(|d| !d.is_finite() || d <= 0.0)
        || lines.iter().any(|line| {
            !line.time_secs.is_finite()
                || duration_secs.is_some_and(|d| line.time_secs > d)
        })
    {
        return false;
    }

    lines.sort_by(|first, second| first.time_secs.total_cmp(&second.time_secs));
    for index in 0..lines.len() {
        let next = lines.get(index + 1).map(|line| line.time_secs.max(0.0));
        let line = &mut lines[index];
        let start = line.time_secs.max(0.0);
        line.time_secs = start;
        let upper = match (next, duration_secs) {
            (Some(next), Some(duration)) => next.min(duration),
            (Some(next), None) => next,
            (None, Some(duration)) => duration,
            (None, None) => f64::INFINITY,
        };
        line.end_secs = line.end_secs.filter(|end| end.is_finite())
            .map(|end| end.clamp(start, upper));
        let word_upper = line.end_secs.unwrap_or(upper);
        if line.words.iter().any(|word| !word.start_secs.is_finite() || !word.end_secs.is_finite()) {
            line.words.clear();
            continue;
        }
        let mut previous_end = start;
        for word in &mut line.words {
            word.start_secs = word.start_secs.clamp(previous_end, word_upper);
            word.end_secs = word.end_secs.clamp(word.start_secs, word_upper);
            previous_end = word.end_secs;
        }
    }
    true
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
            && let Ok(ms) = off_inner.trim().parse::<f64>() && ms.is_finite()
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
                words: words.iter().cloned().map(|mut w| {
                    w.start_secs = (w.start_secs + global_offset_secs).max(0.0);
                    w.end_secs = (w.end_secs + global_offset_secs).max(w.start_secs);
                    w
                }).collect(),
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
        let sub_dur = (next_st - st).max(0.0) / sub_words.len().max(1) as f64;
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

fn parse_lrc_timestamp(tag: &str) -> Option<f64> {
    let (m_str, s_str) = tag.split_once(':')?;
    let mins: f64 = m_str.trim().parse().ok()?;
    let secs: f64 = s_str.trim().replace(':', ".").parse().ok()?;
    if !mins.is_finite() || !(0.0..14400.0).contains(&mins) || !(0.0..60.0).contains(&secs) {
        return None;
    }
    Some(mins * 60.0 + secs)
}
