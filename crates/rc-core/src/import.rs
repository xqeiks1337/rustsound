use crate::sc_api::SoundCloudApi;
use crate::models::Track;
use crate::portable_lists::{ImportedTrackStub, split_artist_title};
use anyhow::{Result, anyhow, bail};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExternalPlatform {
    Spotify,
    YandexMusic,
    VkMusic,
    Deezer,
    YouTubeMusic,
    File,
}

impl ExternalPlatform {
    pub fn title(self) -> &'static str {
        match self {
            Self::Spotify => "Spotify",
            Self::YandexMusic => "Яндекс Музыка",
            Self::VkMusic => "VK Музыка",
            Self::Deezer => "Deezer",
            Self::YouTubeMusic => "YouTube Music",
            Self::File => "Файл",
        }
    }
}

#[derive(Debug, Clone)]
pub struct PlaylistImportReport {
    pub platform: ExternalPlatform,
    pub total_found: usize,
    pub rows: Vec<PlaylistImportRow>,
}

#[derive(Debug, Clone)]
pub struct PlaylistImportRow {
    pub query: String,
    pub candidates: Vec<Track>,
    pub selected: Option<u64>,
    pub lookup_failed: bool,
}

pub fn detect_platform(raw: &str) -> Option<ExternalPlatform> {
    let url = url::Url::parse(raw.trim()).ok()?;
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    match (url.host_str()?, url.path()) {
        ("open.spotify.com", path)
            if path.starts_with("/playlist/") || path.starts_with("/embed/playlist/") =>
        {
            Some(ExternalPlatform::Spotify)
        }
        ("music.yandex.ru" | "music.yandex.com" | "music.yandex.kz" | "music.yandex.by", _) => {
            Some(ExternalPlatform::YandexMusic)
        }
        ("vk.com" | "vk.ru" | "m.vk.com" | "m.vk.ru" | "www.vk.com" | "www.vk.ru", path)
            if path.starts_with("/music/playlist/")
                || path.starts_with("/audio_playlist")
                || path.starts_with("/audios")
                || vk_track_ids(path).is_some()
                || url
                    .query_pairs()
                    .any(|(key, value)| key == "z" && value.starts_with("audio_playlist")) =>
        {
            Some(ExternalPlatform::VkMusic)
        }
        ("deezer.com" | "www.deezer.com", path) if path.contains("/playlist/") => {
            Some(ExternalPlatform::Deezer)
        }
        ("music.youtube.com" | "www.youtube.com" | "youtube.com", "/playlist") => {
            Some(ExternalPlatform::YouTubeMusic)
        }
        _ => None,
    }
}

/// A shared VK audio URL identifies one recording, not a playlist.
fn vk_track_ids(path: &str) -> Option<(i64, i64)> {
    let raw = path.strip_prefix("/audio")?.trim_end_matches('/');
    let mut parts = raw.split('_');
    let owner = parts.next()?.parse().ok()?;
    let track = parts.next()?.parse().ok()?;
    Some((owner, track))
}

/// Converts a Spotify playlist link into its public lightweight embed URL which includes structured JSON track data.
pub fn normalize_public_playlist_url(platform: ExternalPlatform, url: &str) -> String {
    let trimmed = url.trim();
    if platform == ExternalPlatform::Spotify && !trimmed.contains("/embed/") {
        return trimmed.replace("open.spotify.com/", "open.spotify.com/embed/");
    }
    if platform == ExternalPlatform::VkMusic
        && let Ok(mut parsed) = url::Url::parse(trimmed)
    {
        let playlist = parsed.query_pairs().find_map(|(key, value)| {
            if key != "z" {
                return None;
            }
            value.strip_prefix("audio_playlist").map(str::to_owned)
        });
        if let Some(id) = playlist {
            let id = id.split('/').next().unwrap_or_default();
            parsed.set_path(&format!("/music/playlist/{id}"));
            parsed.set_query(None);
        } else if let Some(id) = parsed
            .path()
            .strip_prefix("/audio_playlist")
            .map(str::to_owned)
        {
            parsed.set_path(&format!("/music/playlist/{id}"));
        }
        parsed.set_fragment(None);
        return parsed.to_string();
    }
    trimmed.to_string()
}

/// Extracts `(artist, title)` track stubs from public Spotify / Yandex Music / VK playlist HTML/JSON payloads.
pub fn parse_external_playlist_html(
    platform: ExternalPlatform,
    html: &str,
) -> Vec<ImportedTrackStub> {
    let mut out = Vec::new();
    match platform {
        ExternalPlatform::Spotify => {
            // 1. Spotify embed `__NEXT_DATA__` JSON contains `trackList`: [{"title":"...","subtitle":"...","duration":...}]
            if let Some(json_str) = extract_between(
                html,
                r#"id="__NEXT_DATA__" type="application/json">"#,
                "</script>",
            ) && let Ok(val) = serde_json::from_str::<serde_json::Value>(json_str)
            {
                collect_spotify_tracklist(&val, &mut out);
            }
            // 2. Fallback: meta og:description / JSON-LD track names
            if out.is_empty() {
                extract_meta_tracks(html, &mut out);
            }
        }
        ExternalPlatform::YandexMusic => {
            // Yandex public playlist HTML embeds JSON objects with `"title":"..."` and `"artists":[{"name":"..."}]`
            collect_yandex_json_tracks(html, &mut out);
            if out.is_empty() && html.contains("&quot;title&quot;") {
                collect_yandex_json_tracks(&html.replace("&quot;", "\""), &mut out);
            }
            if out.is_empty() {
                for part in html.split("<script").skip(1) {
                    if let Some((_,body)) = part.split_once('>')
                        && let Some((json,_)) = body.split_once("</script>")
                        && let Ok(value) = serde_json::from_str::<serde_json::Value>(json.trim()) {
                        collect_structured_tracks(&value, &mut out);
                        if !out.is_empty() { break; }
                    }
                }
            }
            if out.is_empty() {
                extract_meta_tracks(html, &mut out);
            }
        }
        ExternalPlatform::File | ExternalPlatform::YouTubeMusic | ExternalPlatform::Deezer => {}
        ExternalPlatform::VkMusic => {
            // VK public playlist HTML embeds `data-audio="[id,owner,url,"Title","Artist",dur,...]"` or `<span class="audio_row__performer">`
            collect_vk_tracks(html, &mut out, None);
        }
    }
    out
}

/// Fetches a public Spotify / Yandex Music / VK playlist and matches its tracks on SoundCloud.
pub async fn import_external_playlist(
    api: &SoundCloudApi,
    url: &str,
    max_tracks: usize,
) -> Result<PlaylistImportReport> {
    let platform = detect_platform(url)
        .ok_or_else(|| anyhow!("Поддерживаются ссылки на плейлисты Spotify, Яндекс Музыки, VK, Deezer и YouTube Music. Для остальных источников выбери файл."))?;
    let stubs = match platform {
        ExternalPlatform::YouTubeMusic => youtube_playlist(api, url, max_tracks).await?,
        ExternalPlatform::Deezer => deezer_playlist(api, url, max_tracks).await?,
        _ => {
            let fetch_url = normalize_public_playlist_url(platform, url);
            let resp = api.net().get_bytes(&fetch_url, &[]).await?;
            if !resp.status.is_success() {
                bail!(
                    "{}: HTTP {}. Проверь доступность ссылки, вставь список «Исполнитель - Трек» текстом или импортируй CSV / M3U.",
                    platform.title(),
                    resp.status.as_u16()
                );
            }
            let html = resp.text()?;
            if platform == ExternalPlatform::VkMusic
                && let Some(ids) = url::Url::parse(&fetch_url)
                    .ok()
                    .and_then(|u| vk_track_ids(u.path()))
            {
                let mut tracks = Vec::new();
                collect_vk_tracks(&html, &mut tracks, Some(ids));
                if tracks.is_empty() {
                    bail!(
                        "Это ссылка на отдельный трек VK. VK не вернул данные этого трека в публичном ответе. Для плейлиста скопируй ссылку через «Поделиться», либо импортируй CSV / M3U с названием и исполнителем."
                    );
                }
                tracks
            } else {
                parse_external_playlist_html(platform, &html)
            }
        }
    };
    if stubs.is_empty() {
        bail!(
            "{} не вернул список треков (плейлист закрыт или подгружается через JavaScript). Скопируй треки списком «Исполнитель - Трек» в поле ниже или импортируй CSV / M3U.",
            platform.title()
        );
    }

    Ok(match_playlist(api, platform, stubs, max_tracks).await)
}

async fn deezer_playlist(
    api: &SoundCloudApi,
    raw: &str,
    limit: usize,
) -> Result<Vec<ImportedTrackStub>> {
    let source = url::Url::parse(raw.trim())?;
    let id = source
        .path()
        .split("/playlist/")
        .nth(1)
        .and_then(|path| path.trim_end_matches('/').parse::<u64>().ok())
        .ok_or_else(|| anyhow!("Не найден идентификатор плейлиста Deezer"))?;
    let mut tracks = Vec::new();
    let mut index = 0;
    while index < limit {
        let count = (limit - index).min(100);
        let endpoint = format!("https://api.deezer.com/playlist/{id}/tracks?index={index}&limit={count}");
        let response = api.net().get_bytes(&endpoint, &[]).await?;
        anyhow::ensure!(response.status.is_success(), "Deezer: HTTP {}", response.status);
        let value: serde_json::Value = serde_json::from_str(&response.text()?)?;
        let items = value["data"].as_array().ok_or_else(|| anyhow!("Deezer не вернул треки. Проверь доступность плейлиста."))?;
        if items.is_empty() { break; }
        tracks.extend(items.iter().take(count).filter_map(|item| Some(ImportedTrackStub {
            title: item["title"].as_str()?.to_owned(),
            artist: item.pointer("/artist/name").and_then(|v| v.as_str()).unwrap_or_default().to_owned(),
            duration_secs: item["duration"].as_u64(),
            url: None,
        })));
        index += items.len();
        if value["next"].as_str().is_none_or(str::is_empty) { break; }
    }
    Ok(tracks)
}

async fn youtube_playlist(
    api: &SoundCloudApi,
    raw: &str,
    limit: usize,
) -> Result<Vec<ImportedTrackStub>> {
    let source = url::Url::parse(raw.trim())?;
    let id = source
        .query_pairs()
        .find(|(key, _)| key == "list")
        .map(|(_, value)| value.into_owned())
        .ok_or_else(|| anyhow!("Скопируй ссылку на весь плейлист YouTube Music"))?;
    let key = std::env::var("RUSTSOUND_YOUTUBE_API_KEY")
        .ok().filter(|key| !key.trim().is_empty())
        .ok_or_else(|| anyhow!("Для импорта по ссылке нужен ключ YouTube Data API (RUSTSOUND_YOUTUBE_API_KEY). Можно выбрать CSV с названиями треков."))?;
    let mut tracks = Vec::new();
    let mut page_token = None;
    while tracks.len() < limit {
        let mut endpoint = url::Url::parse("https://www.googleapis.com/youtube/v3/playlistItems")?;
        endpoint
            .query_pairs_mut()
            .append_pair("key", &key)
            .append_pair("playlistId", &id)
            .append_pair("part", "snippet")
            .append_pair("maxResults", "50");
        if let Some(token) = page_token.as_deref() {
            endpoint.query_pairs_mut().append_pair("pageToken", token);
        }
        let response = api
            .net()
            .get_bytes(endpoint.as_str(), &[])
            .await
            .map_err(|_| {
                anyhow!("YouTube не ответил. Проверь сеть, ключ и доступность плейлиста.")
            })?;
        let value: serde_json::Value = serde_json::from_str(
            &response
                .text()
                .map_err(|_| anyhow!("Не удалось прочитать ответ YouTube"))?,
        )?;
        let items = value
            .get("items")
            .and_then(|value| value.as_array())
            .ok_or_else(|| anyhow!("YouTube не вернул плейлист. Проверь ключ, квоту и доступ."))?;
        for entry in items {
            let snippet = &entry["snippet"];
            let Some(title) = snippet["title"].as_str() else {
                continue;
            };
            if matches!(title, "Private video" | "Deleted video") {
                continue;
            }
            let owner = snippet["videoOwnerChannelTitle"]
                .as_str()
                .unwrap_or_default();
            let (mut artist, title) = split_artist_title(title);
            if artist.is_empty() {
                artist = owner.trim_end_matches(" - Topic").to_owned();
            }
            tracks.push(ImportedTrackStub {
                title,
                artist,
                duration_secs: None,
                url: None,
            });
            if tracks.len() == limit {
                break;
            }
        }
        let next = value["nextPageToken"].as_str().map(str::to_owned);
        if next.is_none() || next == page_token {
            break;
        }
        page_token = next;
    }
    Ok(tracks)
}

/// Look up each source track and preserve playlist order and review choices.
pub async fn match_playlist(
    api: &SoundCloudApi,
    platform: ExternalPlatform,
    stubs: Vec<ImportedTrackStub>,
    max_tracks: usize,
) -> PlaylistImportReport {
    let total_found = stubs.len();
    use futures_util::{StreamExt, stream};
    let rows = stream::iter(stubs.into_iter().take(max_tracks))
        .map(|stub| async move {
            let query = if stub.artist.is_empty() {
                stub.title.clone()
            } else {
                format!("{} {}", stub.artist, stub.title)
            };
            let (candidates, lookup_failed) = match tokio::time::timeout(
                std::time::Duration::from_secs(12),
                api.search_tracks(&query, 8),
            )
            .await
            {
                Ok(Ok(candidates)) => (candidates, false),
                _ => (Vec::new(), true),
            };
            let selected = pick_best_soundcloud_match(&stub, &candidates)
                .filter(|track| {
                    normalize_cmp(&track.title) == normalize_cmp(&stub.title)
                        && (stub.artist.is_empty()
                            || normalize_cmp(track.user.display_name())
                                == normalize_cmp(&stub.artist))
                })
                .map(|track| track.id);
            PlaylistImportRow {
                query,
                candidates,
                selected,
                lookup_failed,
            }
        })
        .buffered(4)
        .collect()
        .await;
    PlaylistImportReport {
        platform,
        total_found,
        rows,
    }
}

/// Scores SoundCloud search candidates against an imported stub (title + artist + duration tolerance).
pub fn pick_best_soundcloud_match(stub: &ImportedTrackStub, candidates: &[Track]) -> Option<Track> {
    let want_title = normalize_cmp(&stub.title);
    let want_artist = normalize_cmp(&stub.artist);
    let mut best_score = 0.0f32;
    let mut best_track: Option<Track> = None;

    for tr in candidates.iter().take(8) {
        let t_norm = normalize_cmp(&tr.title);
        let a_norm = normalize_cmp(tr.user.display_name());
        let mut score = 0.0f32;

        if !want_title.is_empty() && (t_norm.contains(&want_title) || want_title.contains(&t_norm))
        {
            score += 0.60;
        } else {
            score += token_overlap(&want_title, &t_norm) * 0.55;
        }
        if !want_artist.is_empty() {
            if a_norm.contains(&want_artist) || t_norm.contains(&want_artist) {
                score += 0.30;
            } else {
                score += token_overlap(&want_artist, &format!("{a_norm} {t_norm}")) * 0.25;
            }
        }
        if let Some(want_dur) = stub.duration_secs {
            let got_dur = tr.duration_ms() / 1000;
            if got_dur.abs_diff(want_dur) <= 12 {
                score += 0.15;
            }
        }
        if score > best_score {
            best_score = score;
            best_track = Some(tr.clone());
        }
    }

    if best_score >= 0.45 { best_track } else { None }
}

fn normalize_cmp(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c.is_whitespace() {
                c
            } else {
                ' '
            }
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn token_overlap(a: &str, b: &str) -> f32 {
    let ta: Vec<&str> = a.split_whitespace().collect();
    if ta.is_empty() {
        return 0.0;
    }
    let hits = ta.iter().filter(|w| b.contains(**w)).count();
    hits as f32 / ta.len() as f32
}

fn extract_between<'a>(src: &'a str, start: &str, end: &str) -> Option<&'a str> {
    let i = src.find(start)? + start.len();
    let j = src[i..].find(end)?;
    Some(&src[i..i + j])
}

fn collect_spotify_tracklist(val: &serde_json::Value, out: &mut Vec<ImportedTrackStub>) {
    match val {
        serde_json::Value::Object(map) => {
            if let Some(arr) = map.get("trackList").and_then(|v| v.as_array()) {
                for item in arr {
                    let title = item
                        .get("title")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim();
                    let artist = item
                        .get("subtitle")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim();
                    let dur = item
                        .get("duration")
                        .and_then(|v| v.as_u64())
                        .map(|ms| ms / 1000);
                    if !title.is_empty() {
                        out.push(ImportedTrackStub {
                            artist: artist.to_string(),
                            title: title.to_string(),
                            duration_secs: dur,
                            url: None,
                        });
                    }
                }
                return;
            }
            for v in map.values() {
                collect_spotify_tracklist(v, out);
            }
        }
        serde_json::Value::Array(arr) => {
            for v in arr {
                collect_spotify_tracklist(v, out);
            }
        }
        _ => {}
    }
}

fn collect_structured_tracks(value: &serde_json::Value, out: &mut Vec<ImportedTrackStub>) {
    if out.len() >= 1000 { return; }
    match value {
        serde_json::Value::Object(obj) => {
            if let Some(title) = value["title"].as_str().or_else(|| value["name"].as_str())
                && let Some(artist) = value.pointer("/artists/0/name")
                    .or_else(|| value.pointer("/byArtist/name"))
                    .or_else(|| value.pointer("/byArtist/0/name")).and_then(|a| a.as_str())
                && !title.trim().is_empty() && !artist.trim().is_empty() {
                out.push(ImportedTrackStub { title: title.into(), artist: artist.into(), duration_secs: value["durationMs"].as_u64().map(|n| n/1000), url: None });
            } else {
                for child in obj.values() { collect_structured_tracks(child, out); }
            }
        }
        serde_json::Value::Array(items) => for v in items { collect_structured_tracks(v, out); },
        _ => {}
    }
}

fn collect_yandex_json_tracks(html: &str, out: &mut Vec<ImportedTrackStub>) {
    const TITLE: &str = "\"title\":";
    let mut cursor = html;
    while let Some(pos) = cursor.find(TITLE) {
        cursor = &cursor[pos + TITLE.len()..];
        let mut titles = serde_json::Deserializer::from_str(cursor).into_iter::<String>();
        let Some(Ok(title)) = titles.next() else {
            continue;
        };
        cursor = &cursor[titles.byte_offset()..];
        let window = &cursor[..cursor.floor_char_boundary(4096)];
        let window = window.split(TITLE).next().unwrap_or(window);
        let Some((_, rest)) = window.split_once("\"artists\":") else {
            continue;
        };
        let mut arrays = serde_json::Deserializer::from_str(rest).into_iter::<Vec<serde_json::Value>>();
        let Some(Ok(artists)) = arrays.next() else {
            continue;
        };
        let Some(artist) = artists.iter().find_map(|artist| artist.get("name")?.as_str()) else {
            continue;
        };
        if !title.is_empty() && !artist.is_empty() {
            out.push(ImportedTrackStub {
                artist: unescape_basic(artist),
                title: unescape_basic(&title),
                duration_secs: None,
                url: None,
            });
        }
        if out.len() >= 1000 {
            break;
        }
    }
}

fn collect_vk_tracks(html: &str, out: &mut Vec<ImportedTrackStub>, wanted: Option<(i64, i64)>) {
    let decoded;
    let mut cursor = if !html.contains("data-audio=") && html.contains("data-audio") {
        decoded = html.replace("data-audio = ", "data-audio=").replace("data-audio= ", "data-audio=");
        decoded.as_str()
    } else { html };
    let mut seen = std::collections::HashSet::new();
    while let Some(pos) = cursor.find("data-audio=") {
        let rest = cursor[pos + "data-audio=".len()..].trim_start();
        let Some(quote) = rest.chars().next() else {
            break;
        };
        if quote != '"' && quote != '\'' {
            cursor = rest;
            continue;
        }
        let rest = &rest[1..];
        let Some(end) = rest.find(quote) else { break };
        let decoded = rest[..end]
            .replace("&quot;", "\"")
            .replace("&#34;", "\"")
            .replace("&#39;", "'")
            .replace("&apos;", "'")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&amp;", "&");
        if let Ok(arr) = serde_json::from_str::<Vec<serde_json::Value>>(&decoded)
            && arr.len() >= 6
        {
            let ids = arr[1].as_i64().zip(arr[0].as_i64());
            let title = arr[3].as_str().unwrap_or("").trim();
            let artist = arr[4].as_str().unwrap_or("").trim();
            if !title.is_empty()
                && wanted.is_none_or(|id| ids == Some(id))
                && ids.is_none_or(|id| seen.insert(id))
            {
                out.push(ImportedTrackStub {
                    artist: artist.to_owned(),
                    title: title.to_owned(),
                    duration_secs: arr[5].as_u64(),
                    url: None,
                });
            }
        }
        cursor = &rest[end + 1..];
        if out.len() >= 1000 || (wanted.is_some() && !out.is_empty()) {
            break;
        }
    }
    // Modern VK SSR responses sometimes embed track objects inside `<script>` JSON instead of `data-audio`.
    if out.is_empty() && wanted.is_none() {
        collect_vk_json_tracks(html, out, &mut seen);
    }
}

fn collect_vk_json_tracks(
    html: &str,
    out: &mut Vec<ImportedTrackStub>,
    seen: &mut std::collections::HashSet<(i64, i64)>,
) {
    let mut cursor = html;
    while out.len() < 1000 {
        let Some(pos) = cursor
            .find("\"performer\":")
            .or_else(|| cursor.find("\"artist\":"))
        else {
            break;
        };
        let window_start = cursor.floor_char_boundary(pos.saturating_sub(180));
        let window_end = cursor.floor_char_boundary((pos + 420).min(cursor.len()));
        let chunk = &cursor[window_start..window_end];
        let after_key = &cursor[pos..];
        let next_step = after_key.find(':').map_or(1, |i| i + 1);
        cursor = &cursor[pos + next_step..];

        let extract_str = |src: &str, key: &str| -> Option<String> {
            let p = src.find(key)? + key.len();
            let mut it = serde_json::Deserializer::from_str(&src[p..]).into_iter::<String>();
            it.next().and_then(Result::ok)
        };
        let extract_u64 = |src: &str, key: &str| -> Option<u64> {
            let p = src.find(key)? + key.len();
            let rest = src[p..].trim_start();
            let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
            digits.parse().ok()
        };
        let Some(artist) =
            extract_str(chunk, "\"performer\":").or_else(|| extract_str(chunk, "\"artist\":"))
        else {
            continue;
        };
        let Some(title) = extract_str(chunk, "\"title\":") else {
            continue;
        };
        let artist = unescape_basic(artist.trim());
        let title = unescape_basic(title.trim());
        if artist.is_empty() || title.is_empty() {
            continue;
        }
        let duration_secs = extract_u64(chunk, "\"duration\":");
        let id = extract_u64(chunk, "\"id\":").unwrap_or(out.len() as u64 + 1) as i64;
        let owner = extract_u64(chunk, "\"owner_id\":").unwrap_or(0) as i64;
        if seen.insert((owner, id)) {
            out.push(ImportedTrackStub {
                artist,
                title,
                duration_secs,
                url: None,
            });
        }
    }
}

fn extract_meta_tracks(html: &str, out: &mut Vec<ImportedTrackStub>) {
    for tag in [
        r#"property="og:title" content=""#,
        r#"name="twitter:title" content=""#,
    ] {
        if let Some(val) = extract_between(html, tag, "\"") {
            let (artist, title) = split_artist_title(val);
            if !title.is_empty() {
                out.push(ImportedTrackStub {
                    artist,
                    title,
                    duration_secs: None,
                    url: None,
                });
                break;
            }
        }
    }
}

fn unescape_basic(s: &str) -> String {
    s.replace("\\\"", "\"").replace("\\\\", "\\")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::UserProfile;

    #[test]
    fn yandex_import_handles_escaped_titles_and_utf8_near_the_scan_limit() {
        let html = format!(
            r#"{{"title":"Track \"one\"","artists": [{{"name":"Мой артист"}}],"other":"{}"}}"#,
            "界".repeat(200),
        );
        let tracks = parse_external_playlist_html(ExternalPlatform::YandexMusic, &html);
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].title, "Track \"one\"");
        assert_eq!(tracks[0].artist, "Мой артист");
    }

    #[test]
    fn accepts_public_import_sources_and_rejects_host_lookalikes() {
        assert_eq!(
            detect_platform("https://music.youtube.com/playlist?list=PLabc"),
            Some(ExternalPlatform::YouTubeMusic)
        );
        assert_eq!(
            detect_platform("https://www.deezer.com/en/playlist/12345"),
            Some(ExternalPlatform::Deezer)
        );
        assert_eq!(
            detect_platform("https://example.test/open.spotify.com/playlist/123"),
            None
        );
    }

    #[test]
    fn detects_platforms_and_parses_spotify_embed() {
        assert_eq!(
            detect_platform("https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M"),
            Some(ExternalPlatform::Spotify)
        );
        assert_eq!(
            detect_platform("https://music.yandex.ru/users/test/playlists/1000"),
            Some(ExternalPlatform::YandexMusic)
        );
        assert_eq!(
            detect_platform("https://vk.com/music/playlist/123_456"),
            Some(ExternalPlatform::VkMusic)
        );

        let html = r#"<script id="__NEXT_DATA__" type="application/json">{"props":{"pageProps":{"state":{"data":{"entity":{"trackList":[{"title":"Resonance","subtitle":"HOME","duration":212000}]}}}}}}</script>"#;
        let stubs = parse_external_playlist_html(ExternalPlatform::Spotify, html);
        assert_eq!(stubs.len(), 1);
        assert_eq!(stubs[0].artist, "HOME");
        assert_eq!(stubs[0].title, "Resonance");
        assert_eq!(stubs[0].duration_secs, Some(212));
    }

    #[test]
    fn vk_shared_links_and_exact_track_matching() {
        let track = "https://vk.ru/audio-2001234567_123456789_hash";
        assert_eq!(detect_platform(track), Some(ExternalPlatform::VkMusic));
        assert_eq!(
            vk_track_ids("/audio-2001234567_123456789_hash"),
            Some((-2001234567, 123456789))
        );
        let legacy = "https://vk.com/music?section=playlists&z=audio_playlist-123_456_key";
        assert_eq!(detect_platform(legacy), Some(ExternalPlatform::VkMusic));
        assert_eq!(
            normalize_public_playlist_url(ExternalPlatform::VkMusic, legacy),
            "https://vk.com/music/playlist/-123_456_key"
        );
        assert_eq!(detect_platform("https://vk.ru.evil.test/audio-1_2"), None);
        assert_eq!(detect_platform("https://vk.ru/audio"), None);
        let html = r#"<div data-audio="[12,-1,&quot;&quot;,&quot;Other&quot;,&quot;Artist&quot;,120]"></div><div data-audio='[123456789,-2001234567,"","Track","Artist",180]'></div>"#;
        let all = parse_external_playlist_html(ExternalPlatform::VkMusic, html);
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].title, "Other");
        let mut one = Vec::new();
        collect_vk_tracks(html, &mut one, Some((-2001234567, 123456789)));
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].title, "Track");
        assert_eq!(one[0].duration_secs, Some(180));
        assert!(
            parse_external_playlist_html(
                ExternalPlatform::VkMusic,
                r#"<meta property="og:title" content="VK Login">"#
            )
            .is_empty()
        );
    }

    #[test]
    fn matches_soundcloud_track_accurately() {
        let stub = ImportedTrackStub {
            artist: "HOME".to_string(),
            title: "Resonance".to_string(),
            duration_secs: Some(212),
            url: None,
        };
        let cand = vec![
            Track {
                id: 1,
                title: "Random Podcast Episode".to_string(),
                duration: 3_600_000,
                user: UserProfile {
                    username: "Other".to_string(),
                    ..Default::default()
                },
                ..Default::default()
            },
            Track {
                id: 2,
                title: "HOME - Resonance".to_string(),
                duration: 213_000,
                user: UserProfile {
                    username: "HOME".to_string(),
                    ..Default::default()
                },
                ..Default::default()
            },
        ];
        let matched = pick_best_soundcloud_match(&stub, &cand).unwrap();
        assert_eq!(matched.id, 2);
    }
}


#[test]
fn vk_modern_ssr_json_fallback_extracts_tracks() {
    let html = r#"<script>window.__STATE__={"items":[{"owner_id":123,"id":456,"performer":"PHARAOH","title":"Black Siemens","duration":195},{"owner_id":123,"id":789,"artist":"Saluki","title":"Огней","duration":210}]};</script>"#;
    let parsed = parse_external_playlist_html(ExternalPlatform::VkMusic, html);
    assert_eq!(parsed.len(), 2);
    assert_eq!(parsed[0].artist, "PHARAOH");
    assert_eq!(parsed[0].title, "Black Siemens");
    assert_eq!(parsed[0].duration_secs, Some(195));
    assert_eq!(parsed[1].artist, "Saluki");
}

#[test]
fn yandex_accepts_structured_data_with_artist_first() {
    let tracks = parse_external_playlist_html(ExternalPlatform::YandexMusic, r#"<script type="application/json">{"tracks":[{"artists":[{"name":"Artist"}],"title": "Title"}]}</script>"#);
    assert_eq!(tracks.len(), 1);
    assert_eq!(tracks[0].artist, "Artist");
}
