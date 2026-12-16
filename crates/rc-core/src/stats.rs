use crate::storage::Storage;
use chrono::{Datelike, Local, NaiveDate, TimeZone, Timelike};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatsPeriod {
    LastSevenDays { since: NaiveDate },
    Month { year: i32, month: u32 },
    Year(i32),
    AllTime,
}

impl StatsPeriod {
    pub fn last_seven_days() -> Self {
        Self::LastSevenDays {
            since: Local::now().date_naive() - chrono::Days::new(6),
        }
    }

    pub fn current_month() -> Self {
        let now = Local::now();
        Self::Month {
            year: now.year(),
            month: now.month(),
        }
    }

    pub fn previous_month() -> Self {
        let now = Local::now();
        if now.month() == 1 {
            Self::Month {
                year: now.year() - 1,
                month: 12,
            }
        } else {
            Self::Month {
                year: now.year(),
                month: now.month() - 1,
            }
        }
    }

    pub fn current_year() -> Self {
        Self::Year(Local::now().year())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlayHistoryRow {
    pub track_id: u64,
    pub title: String,
    pub artist: String,
    pub artwork_url: Option<String>,
    pub started_at: i64,
    pub listened_ms: u64,
}

#[derive(Debug, Clone)]
pub struct RankedTrack {
    pub track_id: u64,
    pub title: String,
    pub artist: String,
    pub artwork_url: Option<String>,
    pub plays: u64,
    pub total_minutes: u64,
}

#[derive(Debug, Clone)]
pub struct RankedArtist {
    pub artist: String,
    pub plays: u64,
    pub total_minutes: u64,
}

#[derive(Debug, Clone, Default)]
pub struct StatsSummary {
    pub total_plays: u64,
    pub total_minutes: u64,
    pub unique_tracks: usize,
    pub unique_artists: usize,
    pub top_tracks: Vec<RankedTrack>,
    pub top_artists: Vec<RankedArtist>,
    /// 0 = Monday .. 6 = Sunday
    pub most_active_weekday: u32,
    /// 0..=23
    pub most_active_hour: u32,
    pub longest_streak_days: u32,
    pub current_streak_days: u32,
}

pub fn compute_stats(rows: &[PlayHistoryRow], period: StatsPeriod) -> StatsSummary {
    let mut total_plays = 0u64;
    let mut total_ms = 0u64;
    let mut track_map: HashMap<u64, RankedTrack> = HashMap::new();
    let mut artist_map: HashMap<String, (u64, u64)> = HashMap::new();
    let mut weekday_ms = [0u64; 7];
    let mut hour_ms = [0u64; 24];
    let mut active_dates: HashSet<NaiveDate> = HashSet::new();

    for row in rows {
        let Some(dt) = Local.timestamp_opt(row.started_at, 0).single() else {
            continue;
        };
        let matches_period = match period {
            StatsPeriod::LastSevenDays { since } => dt.date_naive() >= since,
            StatsPeriod::Month { year, month } => dt.year() == year && dt.month() == month,
            StatsPeriod::Year(y) => dt.year() == y,
            StatsPeriod::AllTime => true,
        };
        if !matches_period {
            continue;
        }

        total_plays += 1;
        total_ms += row.listened_ms;
        weekday_ms[dt.weekday().num_days_from_monday() as usize] += row.listened_ms;
        hour_ms[dt.hour() as usize] += row.listened_ms;
        active_dates.insert(dt.date_naive());

        let entry = track_map
            .entry(row.track_id)
            .or_insert_with(|| RankedTrack {
                track_id: row.track_id,
                title: row.title.clone(),
                artist: row.artist.clone(),
                artwork_url: row.artwork_url.clone(),
                plays: 0,
                total_minutes: 0,
            });
        entry.plays += 1;
        entry.total_minutes += row.listened_ms; // temporarily stores ms

        let a_entry = artist_map.entry(row.artist.clone()).or_insert((0, 0));
        a_entry.0 += 1;
        a_entry.1 += row.listened_ms;
    }

    let unique_tracks = track_map.len();
    let unique_artists = artist_map.len();

    let mut top_tracks: Vec<RankedTrack> = track_map
        .into_values()
        .map(|mut t| {
            t.total_minutes = (t.total_minutes / 60_000).max(1);
            t
        })
        .collect();
    top_tracks.sort_by(|a, b| {
        b.plays
            .cmp(&a.plays)
            .then(b.total_minutes.cmp(&a.total_minutes))
    });
    top_tracks.truncate(5);

    let mut top_artists: Vec<RankedArtist> = artist_map
        .into_iter()
        .map(|(artist, (plays, ms))| RankedArtist {
            artist,
            plays,
            total_minutes: (ms / 60_000).max(1),
        })
        .collect();
    top_artists.sort_by(|a, b| {
        b.plays
            .cmp(&a.plays)
            .then(b.total_minutes.cmp(&a.total_minutes))
    });
    top_artists.truncate(5);

    let most_active_weekday = weekday_ms
        .iter()
        .enumerate()
        .max_by_key(|(_, v)| **v)
        .map(|(i, _)| i as u32)
        .unwrap_or(0);
    let most_active_hour = hour_ms
        .iter()
        .enumerate()
        .max_by_key(|(_, v)| **v)
        .map(|(i, _)| i as u32)
        .unwrap_or(18);

    let (longest_streak_days, current_streak_days) = compute_streaks(&active_dates);

    StatsSummary {
        total_plays,
        total_minutes: total_ms / 60_000,
        unique_tracks,
        unique_artists,
        top_tracks,
        top_artists,
        most_active_weekday,
        most_active_hour,
        longest_streak_days,
        current_streak_days,
    }
}

fn compute_streaks(dates: &HashSet<NaiveDate>) -> (u32, u32) {
    if dates.is_empty() {
        return (0, 0);
    }
    let mut sorted: Vec<NaiveDate> = dates.iter().copied().collect();
    sorted.sort_unstable();

    let mut longest = 1u32;
    let mut cur = 1u32;
    for w in sorted.windows(2) {
        if (w[1] - w[0]).num_days() == 1 {
            cur += 1;
            longest = longest.max(cur);
        } else {
            cur = 1;
        }
    }

    let today = Local::now().date_naive();
    let mut active_streak = 0u32;
    let mut cursor = if dates.contains(&today) {
        today
    } else if let Some(yest) = today.pred_opt() {
        if dates.contains(&yest) {
            yest
        } else {
            return (longest, 0);
        }
    } else {
        return (longest, 0);
    };

    while dates.contains(&cursor) {
        active_streak += 1;
        match cursor.pred_opt() {
            Some(prev) => cursor = prev,
            None => break,
        }
    }

    (longest, active_streak)
}

/// Checks if it's day 1..=3 of a new month and the previous month's Wrapped banner hasn't been seen yet.
pub fn pending_monthly_recap_key(storage: &Storage) -> Option<(i32, u32)> {
    let now = Local::now();
    if now.day() > 3 {
        return None;
    }
    let (prev_y, prev_m) = if now.month() == 1 {
        (now.year() - 1, 12)
    } else {
        (now.year(), now.month() - 1)
    };
    let key = format!("recap_seen_{prev_y}_{prev_m:02}");
    if storage.get_kv_bytes(&key).is_some() {
        return None;
    }
    let rows = storage.list_play_history();
    let s = compute_stats(
        &rows,
        StatsPeriod::Month {
            year: prev_y,
            month: prev_m,
        },
    );
    if s.total_plays > 0 {
        Some((prev_y, prev_m))
    } else {
        None
    }
}

pub fn mark_monthly_recap_seen(storage: &Storage, year: i32, month: u32) {
    let key = format!("recap_seen_{year}_{month:02}");
    let _ = storage.set_kv_bytes(&key, b"1");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_monthly_and_yearly_stats_and_streaks() {
        let d1 = Local
            .with_ymd_and_hms(2026, 11, 10, 21, 0, 0)
            .unwrap()
            .timestamp();
        let d2 = Local
            .with_ymd_and_hms(2026, 11, 11, 21, 30, 0)
            .unwrap()
            .timestamp();
        let d3 = Local
            .with_ymd_and_hms(2026, 11, 12, 21, 15, 0)
            .unwrap()
            .timestamp();
        let rows = vec![
            PlayHistoryRow {
                track_id: 1,
                title: "Track A".into(),
                artist: "Artist X".into(),
                artwork_url: None,
                started_at: d1,
                listened_ms: 180_000,
            },
            PlayHistoryRow {
                track_id: 1,
                title: "Track A".into(),
                artist: "Artist X".into(),
                artwork_url: None,
                started_at: d2,
                listened_ms: 180_000,
            },
            PlayHistoryRow {
                track_id: 2,
                title: "Track B".into(),
                artist: "Artist Y".into(),
                artwork_url: None,
                started_at: d3,
                listened_ms: 120_000,
            },
        ];

        let summary = compute_stats(
            &rows,
            StatsPeriod::Month {
                year: 2026,
                month: 11,
            },
        );
        assert_eq!(summary.total_plays, 3);
        assert_eq!(summary.total_minutes, 8);
        assert_eq!(summary.unique_tracks, 2);
        assert_eq!(summary.unique_artists, 2);
        assert_eq!(summary.top_tracks[0].title, "Track A");
        assert_eq!(summary.top_artists[0].artist, "Artist X");
        assert_eq!(summary.most_active_hour, 21);
        assert_eq!(summary.longest_streak_days, 3);

        let yearly = compute_stats(&rows, StatsPeriod::Year(2026));
        assert_eq!(yearly.total_plays, 3);
    }
}
