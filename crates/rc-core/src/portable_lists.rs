use crate::models::Track;
use anyhow::Result;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportedTrackStub {
    pub artist: String,
    pub title: String,
    pub duration_secs: Option<u64>,
    pub url: Option<String>,
}

/// Локальный плейлист (хранится в SQLite, работает офлайн, не смешивается со списками SoundCloud).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalPlaylist {
    pub id: u64,
    pub title: String,
    pub created_at: String,
    pub updated_at: String,
    pub tracks: Vec<Track>,
}

impl LocalPlaylist {
    pub fn new(id: u64, title: impl Into<String>, tracks: Vec<Track>) -> Self {
        let now = chrono::Utc::now().to_rfc3339();
        Self {
            id,
            title: title.into(),
            created_at: now.clone(),
            updated_at: now,
            tracks,
        }
    }

    pub fn touch(&mut self) {
        self.updated_at = chrono::Utc::now().to_rfc3339();
    }
}

/// Exports tracks to a portable JSON document (likes / playlists backup).
pub fn export_tracks_json(tracks: &[Track]) -> Result<String> {
    Ok(serde_json::to_string_pretty(tracks)?)
}

/// Imports tracks from a JSON backup created by `export_tracks_json`.
pub fn import_tracks_json(raw: &str) -> Result<Vec<Track>> {
    Ok(serde_json::from_str::<Vec<Track>>(raw)?)
}

/// Exports tracks to an Extended M3U8 playlist (`#EXTM3U` + `#EXTINF:secs,Artist - Title` + permalink URL).
pub fn export_tracks_m3u8(tracks: &[Track]) -> String {
    let mut out = String::from("#EXTM3U\n");
    for tr in tracks {
        let secs = tr.duration_ms() / 1000;
        let artist = tr.user.display_name().replace(['\r', '\n'], " ");
        let title = tr.title.replace(['\r', '\n'], " ");
        let link = tr.permalink_url.as_deref().unwrap_or("");
        out.push_str(&format!("#EXTINF:{secs},{artist} - {title}\n"));
        if !link.is_empty() {
            out.push_str(link);
            out.push('\n');
        } else {
            out.push_str(&format!("rustsound://track/{}\n", tr.id));
        }
    }
    out
}

/// Parses an `.m3u` or `.m3u8` file into track stubs (`artist`, `title`, optional `duration_secs` & `url`).
pub fn parse_m3u8_entries(raw: &str) -> Vec<ImportedTrackStub> {
    let mut out = Vec::new();
    let mut pending_meta: Option<(Option<u64>, String, String)> = None;

    for line in raw.lines() {
        let s = line.trim();
        if s.is_empty() || s.eq_ignore_ascii_case("#EXTM3U") {
            continue;
        }
        if let Some(rest) = s.strip_prefix("#EXTINF:") {
            let (dur_part, label) = rest.split_once(',').unwrap_or((rest, ""));
            let dur = dur_part
                .trim()
                .parse::<i64>()
                .ok()
                .filter(|&v| v > 0)
                .map(|v| v as u64);
            let (artist, title) = split_artist_title(label.trim());
            pending_meta = Some((dur, artist, title));
        } else if !s.starts_with('#') {
            if let Some((dur, artist, title)) = pending_meta.take() {
                out.push(ImportedTrackStub {
                    artist,
                    title,
                    duration_secs: dur,
                    url: Some(s.to_string()),
                });
            } else {
                let file_name = s.rsplit(['/', '\\']).next().unwrap_or(s);
                let stem = file_name
                    .rsplit_once('.')
                    .map(|(head, _)| head)
                    .filter(|head| !head.is_empty())
                    .unwrap_or(file_name);
                let (artist, title) = split_artist_title(stem);
                out.push(ImportedTrackStub {
                    artist,
                    title,
                    duration_secs: None,
                    url: Some(s.to_string()),
                });
            }
        }
    }
    out
}

/// Read portable playlists and exported collections containing track titles and artists.
pub fn read_playlist_file(path: &std::path::Path) -> Result<Vec<ImportedTrackStub>> {
    use std::io::Read;
    let mut raw = String::new();
    std::fs::File::open(path)?
        .take(4 * 1024 * 1024 + 1)
        .read_to_string(&mut raw)?;
    if raw.len() > 4 * 1024 * 1024 {
        anyhow::bail!("Файл больше 4 МБ. Раздели его на несколько списков.");
    }
    let raw = raw.trim_start_matches('\u{feff}');
    let ext = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default();
    let tracks = match ext.to_ascii_lowercase().as_str() {
        "m3u" | "m3u8" => parse_m3u8_entries(raw),
        "json" => import_tracks_json(raw)?
            .into_iter()
            .map(|t| {
                let dur = t.duration_ms() / 1000;
                ImportedTrackStub {
                    artist: t.user.display_name().to_string(),
                    title: t.title,
                    duration_secs: Some(dur),
                    url: t.permalink_url,
                }
            })
            .collect(),
        "csv" | "tsv" => {
            let delimiter = if ext.eq_ignore_ascii_case("tsv") {
                '\t'
            } else if raw.lines().next().unwrap_or("").contains(';') {
                ';'
            } else {
                ','
            };
            let mut rows = parse_delimited(raw, delimiter).into_iter();
            let headers = rows.next().unwrap_or_default();
            let find = |names: &[&str]| {
                headers
                    .iter()
                    .position(|name| names.contains(&name.trim().to_ascii_lowercase().as_str()))
            };
            let Some(title_col) = find(&[
                "track",
                "title",
                "track name",
                "name",
                "song",
                "video title",
                "название",
            ]) else {
                anyhow::bail!(
                    "Нужна колонка title или Track Name. Столбец artist добавит точность."
                );
            };
            let artist_col = find(&[
                "artist",
                "artists",
                "artist name",
                "artist name(s)",
                "channel",
                "исполнитель",
            ]);
            rows.filter_map(|row| {
                let title = row.get(title_col)?.trim();
                (!title.is_empty()).then(|| ImportedTrackStub {
                    title: title.to_string(),
                    artist: artist_col
                        .and_then(|idx| row.get(idx))
                        .map(|artist| artist.trim().to_string())
                        .unwrap_or_default(),
                    duration_secs: None,
                    url: None,
                })
            })
            .collect()
        }
        _ => anyhow::bail!("Выбери M3U, M3U8, JSON, CSV или TSV."),
    };
    if tracks.is_empty() {
        anyhow::bail!("В файле нет названий треков.");
    }
    Ok(tracks)
}

fn parse_delimited(raw: &str, delimiter: char) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut cell = String::new();
    let mut quoted = false;
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                cell.push('"');
            }
            '"' if quoted || cell.is_empty() => quoted = !quoted,
            c if !quoted && c == delimiter => row.push(std::mem::take(&mut cell)),
            '\n' if !quoted => {
                row.push(std::mem::take(&mut cell));
                rows.push(std::mem::take(&mut row));
            }
            '\r' if !quoted => {}
            _ => cell.push(c),
        }
    }
    if !row.is_empty() || !cell.is_empty() {
        row.push(cell);
        rows.push(row);
    }
    rows
}

pub fn split_artist_title(label: &str) -> (String, String) {
    for sep in [" - ", " — ", " – "] {
        if let Some((a, t)) = label.split_once(sep) {
            return (a.trim().to_string(), t.trim().to_string());
        }
    }
    (String::new(), label.trim().to_string())
}

/// Parses a plain-text track list pasted from VK Music / notes / messengers (`Artist - Title`,
/// optionally numbered like `1. Artist — Title` or bulleted with `• `), up to 1000 entries.
pub fn parse_plain_track_list(raw: &str) -> Vec<ImportedTrackStub> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let mut s = line.trim();
        if s.is_empty() || s.starts_with('#') {
            continue;
        }
        // Strip leading bullets or numbering ("1. ", "12) ", "• ", "- ").
        if let Some(rest) = s
            .strip_prefix("• ")
            .or_else(|| s.strip_prefix("· "))
            .or_else(|| s.strip_prefix("- "))
        {
            s = rest.trim();
        } else {
            let digits_end = s.bytes().take_while(|b| b.is_ascii_digit()).count();
            if digits_end > 0
                && let Some(after_num) = s[digits_end..]
                    .strip_prefix(". ")
                    .or_else(|| s[digits_end..].strip_prefix(") "))
                    .or_else(|| s[digits_end..].strip_prefix(" - "))
            {
                s = after_num.trim();
            }
        }
        if s.is_empty() {
            continue;
        }
        let (artist, title) = if let Some((a, t)) = s.split_once('\t') {
            (a.trim().to_string(), t.trim().to_string())
        } else {
            split_artist_title(s)
        };
        if !title.is_empty() {
            out.push(ImportedTrackStub {
                artist,
                title,
                duration_secs: None,
                url: None,
            });
        }
        if out.len() >= 1000 {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::UserProfile;

    #[test]
    fn parses_exported_csv_with_quoted_values() {
        let input = "Track Name,Artist Name(s)\r\n\"One, Two\",\"The \"\"Band\"\"\"\r\n";
        let result = parse_delimited(input, ',');
        assert_eq!(
            result,
            vec![
                vec!["Track Name", "Artist Name(s)"],
                vec!["One, Two", "The \"Band\""],
            ]
        );
    }

    fn sample_track() -> Track {
        Track {
            id: 777,
            title: "Midnight City".to_string(),
            duration: 243_000,
            permalink_url: Some("https://soundcloud.com/m83/midnight-city".to_string()),
            user: UserProfile {
                id: 1,
                username: "M83".to_string(),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn parses_plain_text_track_lists() {
        let raw = "1. HOME - Resonance\n• M83 — Midnight City\nSaluki\tОгней\n# comment\n2) Just A Title\n";
        let stubs = parse_plain_track_list(raw);
        assert_eq!(stubs.len(), 4);
        assert_eq!(stubs[0].artist, "HOME");
        assert_eq!(stubs[0].title, "Resonance");
        assert_eq!(stubs[1].artist, "M83");
        assert_eq!(stubs[1].title, "Midnight City");
        assert_eq!(stubs[2].artist, "Saluki");
        assert_eq!(stubs[2].title, "Огней");
        assert_eq!(stubs[3].title, "Just A Title");
    }

    #[test]
    fn json_and_m3u8_roundtrip() {
        let tracks = vec![sample_track()];
        let js = export_tracks_json(&tracks).unwrap();
        let parsed_js = import_tracks_json(&js).unwrap();
        assert_eq!(parsed_js.len(), 1);
        assert_eq!(parsed_js[0].title, "Midnight City");

        let m3u = export_tracks_m3u8(&tracks);
        let stubs = parse_m3u8_entries(&m3u);
        assert_eq!(stubs.len(), 1);
        assert_eq!(stubs[0].artist, "M83");
        assert_eq!(stubs[0].title, "Midnight City");
        assert_eq!(stubs[0].duration_secs, Some(243));
        assert_eq!(
            stubs[0].url.as_deref(),
            Some("https://soundcloud.com/m83/midnight-city")
        );
    }
}
