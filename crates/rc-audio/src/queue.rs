use rc_core::Track;
use std::collections::{HashSet, VecDeque};
use std::sync::Arc;

#[derive(Debug, Clone)]
pub struct QueueEntry {
    pub entry_id: u64,
    pub track: Track,
}

/// Manages playback queue order, unique entry IDs, shuffle playback history,
/// explicit "Play Next" priority entries, and unified next-track planning for prebuffer/crossfade.
#[derive(Debug, Clone)]
pub struct QueueState {
    // IDs are parallel to the shared track list and distinguish duplicates.
    entry_ids: Vec<u64>,
    tracks_arc: Arc<Vec<Track>>,
    current_index: usize,
    next_entry_id: u64,
    pub shuffle: bool,
    shuffle_played_entries: HashSet<u64>,
    shuffle_history: Vec<u64>,
    priority_next: VecDeque<u64>,
}

impl Default for QueueState {
    fn default() -> Self {
        Self::new(Vec::new(), 0, false)
    }
}

impl QueueState {
    pub fn new(tracks: Vec<Track>, start_index: usize, shuffle: bool) -> Self {
        let next_id = tracks.len() as u64 + 1;
        let entry_ids = (1..next_id).collect();
        let current_index = start_index.min(tracks.len().saturating_sub(1));
        Self {
            entry_ids,
            tracks_arc: Arc::new(tracks),
            current_index,
            next_entry_id: next_id,
            shuffle,
            shuffle_played_entries: HashSet::new(),
            shuffle_history: Vec::new(),
            priority_next: VecDeque::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.entry_ids.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entry_ids.is_empty()
    }

    pub fn current_index(&self) -> usize {
        self.current_index
    }

    pub fn tracks_arc(&self) -> Arc<Vec<Track>> {
        Arc::clone(&self.tracks_arc)
    }

    pub fn tracks_slice(&self) -> &[Track] {
        self.tracks_arc.as_slice()
    }

    pub fn current_track(&self) -> Option<&Track> {
        self.tracks_arc.get(self.current_index)
    }

    pub fn current_entry_id(&self) -> Option<u64> {
        self.entry_ids.get(self.current_index).copied()
    }

    pub fn get(&self, idx: usize) -> Option<&Track> {
        self.tracks_arc.get(idx)
    }

    pub(crate) fn saved_shuffle_state(&self) -> (Vec<usize>, Vec<usize>, Vec<usize>) {
        if self.shuffle_played_entries.is_empty() && self.shuffle_history.is_empty()
            && self.priority_next.is_empty()
        {
            return (Vec::new(), Vec::new(), Vec::new());
        }
        let indices: std::collections::HashMap<u64, usize> = self.entry_ids.iter()
            .enumerate().map(|(index, &id)| (id, index)).collect();
        let index = |id: &u64| indices.get(id).copied();
        (
            self.shuffle_played_entries.iter().filter_map(index).collect(),
            self.shuffle_history.iter().filter_map(index).collect(),
            self.priority_next.iter().filter_map(index).collect(),
        )
    }

    pub(crate) fn restore_shuffle_state(
        &mut self,
        played: Vec<usize>,
        history: Vec<usize>,
        priority: Vec<usize>,
    ) {
        let id = |index: usize| self.entry_ids.get(index).copied();
        self.shuffle_played_entries = played.into_iter().filter_map(id).collect();
        self.shuffle_history = history.into_iter().filter_map(id).collect();
        self.priority_next = priority.into_iter()
            .filter(|&index| index != self.current_index)
            .filter_map(id).collect();
    }

    pub fn replace_all(&mut self, tracks: Vec<Track>, start_index: usize) {
        let shuffle = self.shuffle;
        *self = Self::new(tracks, start_index, shuffle);
    }

    pub fn clear_shuffle_state(&mut self) {
        self.shuffle_played_entries.clear();
        self.shuffle_history.clear();
    }

    pub fn set_shuffle(&mut self, enabled: bool) {
        self.shuffle = enabled;
        self.shuffle_played_entries.clear();
        self.shuffle_history.clear();
    }

    fn alloc_entry_id(&mut self) -> u64 {
        let id = self.next_entry_id;
        self.next_entry_id = id.wrapping_add(1).max(1);
        id
    }

    /// Inserts a track after the current track and gives it priority in shuffle.
    pub fn enqueue_next(&mut self, track: Track) {
        let id = self.alloc_entry_id();
        if self.entry_ids.is_empty() {
            self.entry_ids.push(id);
            Arc::make_mut(&mut self.tracks_arc).push(track);
            self.current_index = 0;
        } else {
            let at = (self.current_index + 1).min(self.entry_ids.len());
            self.entry_ids.insert(at, id);
            Arc::make_mut(&mut self.tracks_arc).insert(at, track);
            self.priority_next.push_front(id);
        }
    }

    /// Inserts a batch of tracks (e.g., Track Radio recommendations `[B, C, D]`) right after
    /// the current track in exact API order (NOT reversed!).
    pub fn insert_batch_after_current(&mut self, tracks: Vec<Track>) {
        if tracks.is_empty() {
            return;
        }
        if self.entry_ids.is_empty() {
            self.replace_all(tracks, 0);
            return;
        }
        let insert_at = self.priority_next.iter()
            .filter_map(|&id| self.find_index_by_entry_id(id))
            .fold(self.current_index + 1, |next, index| next.max(index + 1))
            .min(self.entry_ids.len());
        let ids: Vec<_> = (0..tracks.len()).map(|_| self.alloc_entry_id()).collect();
        self.entry_ids.splice(insert_at..insert_at, ids);
        Arc::make_mut(&mut self.tracks_arc).splice(insert_at..insert_at, tracks);
    }

    pub fn enqueue_end(&mut self, track: Track) {
        let id = self.alloc_entry_id();
        self.entry_ids.push(id);
        Arc::make_mut(&mut self.tracks_arc).push(track);
    }

    pub fn extend_end(&mut self, tracks: Vec<Track>) {
        if tracks.is_empty() {
            return;
        }
        self.entry_ids.reserve(tracks.len());
        for _ in 0..tracks.len() {
            let id = self.alloc_entry_id();
            self.entry_ids.push(id);
        }
        Arc::make_mut(&mut self.tracks_arc).extend(tracks);
    }

    pub fn trim_front(&mut self, count: usize) {
        if count == 0 || count >= self.entry_ids.len() {
            return;
        }
        let removed: HashSet<_> = self.entry_ids.drain(..count).collect();
        Arc::make_mut(&mut self.tracks_arc).drain(..count);
        self.current_index = self.current_index.saturating_sub(count);
        self.shuffle_played_entries.retain(|id| !removed.contains(id));
        self.shuffle_history.retain(|id| !removed.contains(id));
        self.priority_next.retain(|id| !removed.contains(id));

    }

    pub fn remove_at(&mut self, idx: usize) -> bool {
        if idx >= self.entry_ids.len() || idx == self.current_index {
            return false;
        }
        let removed = self.entry_ids.remove(idx);
        Arc::make_mut(&mut self.tracks_arc).remove(idx);
        if idx < self.current_index {
            self.current_index = self.current_index.saturating_sub(1);
        }
        self.shuffle_played_entries.remove(&removed);
        self.shuffle_history.retain(|&id| id != removed);
        self.priority_next.retain(|&id| id != removed);

        true
    }

    pub fn move_item(&mut self, from: usize, to: usize) -> bool {
        if from >= self.entry_ids.len() || to >= self.entry_ids.len() || from == to {
            return false;
        }
        let id = self.entry_ids.remove(from);
        self.priority_next.retain(|entry_id| *entry_id != id);
        self.entry_ids.insert(to, id);
        let tracks = Arc::make_mut(&mut self.tracks_arc);
        let track = tracks.remove(from);
        tracks.insert(to, track);
        if self.current_index == from {
            self.current_index = to;
        } else if from < self.current_index && to >= self.current_index {
            self.current_index -= 1;
        } else if from > self.current_index && to <= self.current_index {
            self.current_index += 1;
        }

        true
    }

    pub fn clear_upcoming(&mut self) {
        let keep = (self.current_index + 1).min(self.entry_ids.len());
        let removed: HashSet<_> = self.entry_ids.drain(keep..).collect();
        if !removed.is_empty() {
            Arc::make_mut(&mut self.tracks_arc).truncate(keep);
        }
        self.shuffle_played_entries.retain(|id| !removed.contains(id));
        if self.shuffle {
            self.shuffle_played_entries.extend(
                self.entry_ids[..self.current_index.min(keep)].iter().copied(),
            );
        }
        self.shuffle_history.retain(|id| !removed.contains(id));
        self.priority_next.clear();
    }

    pub fn jump_to(&mut self, idx: usize) -> Option<Track> {
        if idx >= self.entry_ids.len() {
            return None;
        }
        if let Some(cur_id) = self.current_entry_id()
            && idx != self.current_index
        {
            self.push_history(cur_id);
            if self.shuffle {
                self.shuffle_played_entries.insert(cur_id);
            }
        }
        self.current_index = idx;
        let eid = self.entry_ids[idx];
        self.priority_next.retain(|&id| id != eid);
        Some(self.tracks_arc[idx].clone())
    }

    pub fn can_advance(&self, wave: bool, repeat_all: bool) -> bool {
        !self.entry_ids.is_empty() && ((!wave && repeat_all)
            || if self.shuffle && !wave {
                self.has_unplayed_shuffle_track()
            } else {
                self.current_index + 1 < self.len() || !self.priority_next.is_empty()
            })
    }

    pub fn has_unplayed_shuffle_track(&self) -> bool {
        if !self.priority_next.is_empty() {
            return true;
        }
        let current = self.current_entry_id();
        self.entry_ids.iter().any(|entry| {
            Some(*entry) != current && !self.shuffle_played_entries.contains(entry)
        })
    }

    fn push_history(&mut self, entry_id: u64) {
        if self.shuffle_history.last().copied() != Some(entry_id) {
            self.shuffle_history.push(entry_id);
            if self.shuffle_history.len() > self.entry_ids.len().max(256) {
                self.shuffle_history.remove(0);
            }
        }
    }

    fn find_index_by_entry_id(&self, entry_id: u64) -> Option<usize> {
        self.entry_ids.iter().position(|&id| id == entry_id)
    }

    /// Deterministically previews the next track index (when predictable) for prebuffering & crossfade.
    pub fn peek_next_index(&self, personal_wave: bool, repeat_all: bool) -> Option<usize> {
        if self.entry_ids.is_empty() {
            return None;
        }
        for &eid in &self.priority_next {
            if let Some(idx) = self.find_index_by_entry_id(eid) {
                return Some(idx);
            }
        }
        if self.shuffle && !personal_wave {
            return None;
        }
        if self.current_index + 1 < self.entry_ids.len() {
            Some(self.current_index + 1)
        } else if repeat_all && !personal_wave && self.entry_ids.len() > 1 {
            Some(0)
        } else {
            None
        }
    }

    pub(crate) fn shuffle_next_index(&self, seed: usize) -> Option<usize> {
        let cur = self.current_entry_id()?;
        let restart = !self.has_unplayed_shuffle_track();
        let candidates = || {
            self.entry_ids.iter().enumerate().filter(|(_, entry)| {
                **entry != cur
                    && (restart || !self.shuffle_played_entries.contains(*entry))
            })
        };
        let count = candidates().count();
        if count == 0 {
            return None;
        }
        candidates().nth(seed % count).map(|(index, _)| index)
    }

    /// Advances to the next track respecting:
    /// 1. Explicit "Play Next" (`priority_next`) entries FIRST (even in shuffle or for already-played tracks!).
    /// 2. Shuffle unplayed pool (pushing current entry onto `shuffle_history` so "Prev" goes back accurately!).
    /// 3. Linear order otherwise.
    pub fn advance_next(&mut self, personal_wave: bool, seed: usize) -> Option<Track> {
        if self.entry_ids.is_empty() {
            return None;
        }
        if let Some(cur_id) = self.current_entry_id() {
            self.push_history(cur_id);
        }

        // 1. Explicit "Play Next" priority ALWAYS wins.
        while let Some(prio_eid) = self.priority_next.pop_front() {
            if let Some(idx) = self.find_index_by_entry_id(prio_eid) {
                if let Some(cur_id) = self.current_entry_id() {
                    self.shuffle_played_entries.insert(cur_id);
                }
                self.current_index = idx;
                return Some(self.tracks_arc[idx].clone());
            }
        }

        // 2. Shuffle mode (unless in linear personal wave).
        if self.shuffle && !personal_wave && self.entry_ids.len() > 1 {
            let cur_id = self.entry_ids[self.current_index];
            let restart = !self.has_unplayed_shuffle_track();
            if let Some(index) = self.shuffle_next_index(seed) {
                if restart {
                    self.shuffle_played_entries.clear();
                }
                self.shuffle_played_entries.insert(cur_id);
                self.current_index = index;
            }
        } else {
            self.current_index = (self.current_index + 1) % self.entry_ids.len();
        }
        Some(self.tracks_arc[self.current_index].clone())
    }

    /// Steps backward: in shuffle mode, pops actual visited history first; otherwise steps to previous index.
    pub fn step_prev(&mut self) -> Option<Track> {
        if self.entry_ids.is_empty() {
            return None;
        }
        if self.shuffle {
            while let Some(prev_eid) = self.shuffle_history.pop() {
                if let Some(idx) = self.find_index_by_entry_id(prev_eid) {
                    if let Some(cur_id) = self.current_entry_id() {
                        self.shuffle_played_entries.remove(&cur_id);
                    }
                    self.current_index = idx;
                    return Some(self.tracks_arc[idx].clone());
                }
            }
        }
        if self.current_index == 0 {
            self.current_index = self.entry_ids.len() - 1;
        } else {
            self.current_index -= 1;
        }
        Some(self.tracks_arc[self.current_index].clone())
    }
}

/// Classifies why playback of the active track failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryFailureKind {
    /// Error specific to a single track (404, geo-block, bad stream, decode failure).
    SingleTrack,
    /// General network outage / DNS / proxy unreachable.
    NetworkDown,
    /// No audio output device / CPAL hardware error.
    AudioDeviceUnavailable,
}

pub fn classify_playback_error(err: &str) -> RecoveryFailureKind {
    let low = err.to_lowercase();
    if low.contains("аудиоустройств")
        || low.contains("cpal")
        || low.contains("wasapi")
        || low.contains("output device")
        || low.contains("нет аудиовыхода")
    {
        return RecoveryFailureKind::AudioDeviceUnavailable;
    }
    if low.contains("таймаут")
        || low.contains("превышено время")
        || low.contains("timed out")
        || low.contains("timeout")
        || low.contains("dns")
        || low.contains("прокси")
        || low.contains("proxy")
        || low.contains("нет соединения")
        || low.contains("connection refused")
        || low.contains("connection reset")
        || low.contains("network is unreachable")
        || low.contains("network unreachable")
        || low.contains("connection aborted")
        || low.contains("broken pipe")
        || low.contains("os error 10051")
        || low.contains("os error 10054")
        || low.contains("os error 101")
    {
        return RecoveryFailureKind::NetworkDown;
    }
    RecoveryFailureKind::SingleTrack
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecoveryPolicyInput {
    pub failure_kind: RecoveryFailureKind,
    pub already_retried_current: bool,
    pub auto_skip_enabled: bool,
    pub consecutive_failures: u32,
    pub queue_len: usize,
    pub failed_unique_in_streak: usize,
    pub has_next_track: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecoveryAction {
    /// Retry loading the current track once (preserving position if mid-track).
    RetryCurrent,
    /// Skip to the next track in queue.
    SkipNext,
    /// Preserve position without skipping through the queue (network loss or audio device missing).
    PreservePositionAndStop { reason: String },
    /// Halt after 3 consecutive failures or full queue exhaustion, suggesting Diagnostics.
    StopWithDiagnostics { reason: String },
}

/// Pure, deterministic playback recovery & auto-skip decision function (Section 6 policy):
/// - Network / audio device loss: preserve position without cycling the queue.
/// - Single track failure: 1 retry attempt; on 2nd failure skip next (if enabled);
///   after 3 consecutive failures OR when every track in queue has failed -> stop & offer diagnostics.
pub fn decide_playback_recovery(input: RecoveryPolicyInput) -> RecoveryAction {
    match input.failure_kind {
        RecoveryFailureKind::NetworkDown => {
            return RecoveryAction::PreservePositionAndStop {
                reason: "Потеряно сетевое соединение — позиция сохранена. Проверь сеть в Диагностике."
                    .to_string(),
            };
        }
        RecoveryFailureKind::AudioDeviceUnavailable => {
            return RecoveryAction::PreservePositionAndStop {
                reason: "Аудиоустройство недоступно — позиция сохранена. Проверь вывод звука."
                    .to_string(),
            };
        }
        RecoveryFailureKind::SingleTrack => {}
    }

    if !input.already_retried_current {
        return RecoveryAction::RetryCurrent;
    }

    if !input.auto_skip_enabled {
        return RecoveryAction::StopWithDiagnostics {
            reason: "Трек недоступен (автопропуск отключён).".to_string(),
        };
    }

    let next_consecutive = input.consecutive_failures.saturating_add(1);
    if next_consecutive >= 3 {
        return RecoveryAction::StopWithDiagnostics {
            reason: "3 ошибки воспроизведения подряд — остановка. Открой Настройки → Диагностика."
                .to_string(),
        };
    }

    if input.queue_len <= 1
        || !input.has_next_track
        || input.failed_unique_in_streak >= input.queue_len
    {
        return RecoveryAction::StopWithDiagnostics {
            reason: "Все доступные треки в очереди завершились ошибкой.".to_string(),
        };
    }

    RecoveryAction::SkipNext
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_track(id: u64, title: &str) -> Track {
        Track {
            id,
            title: title.to_string(),
            duration: 180_000,
            local_path: Some(format!("{id}.mp3")),
            ..Default::default()
        }
    }

    #[test]
    fn linear_end_is_not_an_unplayed_shuffle_candidate() {
        let q = QueueState::new(vec![mk_track(1,"A"),mk_track(2,"B")],1,false);
        assert!(!q.can_advance(false,false));
        assert!(q.can_advance(false,true));
        assert!(!q.can_advance(true,true));
        assert_eq!(classify_playback_error("Таймаут подключения"), RecoveryFailureKind::NetworkDown);
    }

    #[test]
    fn manual_jump_counts_as_played_in_shuffle() {
        let mut q = QueueState::new(vec![mk_track(1,"A"),mk_track(2,"B"),mk_track(3,"C")],0,true);
        q.jump_to(1);
        assert_eq!(q.advance_next(false,0).unwrap().id,3);
    }

    #[test]
    fn moving_priority_track_respects_new_position() {
        let mut q = QueueState::new(vec![mk_track(1,"A"),mk_track(2,"B")],0,false);
        q.enqueue_next(mk_track(3,"C"));
        q.move_item(1,2);
        assert_eq!(q.peek_next_index(false,false),Some(1));
        assert_eq!(q.advance_next(false,0).unwrap().id,2);
    }

    #[test]
    fn shuffle_prev_returns_actual_previous_track() {
        let mut q = QueueState::new(
            vec![mk_track(1, "A"), mk_track(2, "B"), mk_track(3, "C")],
            0,
            true,
        );
        // From A (idx 0), seed=1 picks index 2 ("C") among unplayed [1, 2]
        let next = q.advance_next(false, 1).unwrap();
        assert_eq!(next.id, 3);
        assert_eq!(q.current_index(), 2);

        // Pressing Prev must return A (id 1), NOT neighbor B (id 2)!
        let prev = q.step_prev().unwrap();
        assert_eq!(prev.id, 1);
        assert_eq!(q.current_index(), 0);
    }

    #[test]
    fn play_next_takes_priority_in_shuffle_even_for_previously_played_track() {
        let mut q = QueueState::new(
            vec![
                mk_track(1, "A"),
                mk_track(2, "B"),
                mk_track(3, "C"),
                mk_track(4, "D"),
            ],
            0,
            true,
        );
        // Move A -> C (so A is already marked played in shuffle)
        let _ = q.advance_next(false, 1);
        assert_ne!(q.current_track().unwrap().id, 1);

        // Explicitly enqueue A as "Play Next" while B and D are still unplayed candidates
        q.enqueue_next(mk_track(1, "A"));
        let next = q.advance_next(false, 99).unwrap();
        assert_eq!(
            next.id, 1,
            "explicit Play Next must play immediately even in shuffle mode"
        );
    }

    #[test]
    fn radio_respects_priority_and_clear_keeps_previous_tracks() {
        let mut q = QueueState::new(vec![mk_track(1, "A")], 0, false);
        q.enqueue_next(mk_track(2, "X"));
        q.insert_batch_after_current(vec![mk_track(3, "B"), mk_track(4, "C")]);
        assert_eq!(q.advance_next(false, 0).unwrap().id, 2);
        assert_eq!(q.peek_next_index(false, false), Some(2));
        q.clear_upcoming();
        assert_eq!(q.len(), 2);
        assert_eq!(q.step_prev().unwrap().id, 1);
    }

    #[test]
    fn saved_shuffle_order_preserves_duplicate_track_entries_and_priority() {
        let mut q = QueueState::new(vec![mk_track(1, "A"), mk_track(2, "B")], 0, true);
        q.jump_to(1);
        q.enqueue_next(mk_track(1, "A"));
        let (played, history, priority) = q.saved_shuffle_state();
        let mut restored = QueueState::new(q.tracks_slice().to_vec(), q.current_index(), true);
        restored.restore_shuffle_state(played, history, priority);
        assert_eq!(restored.advance_next(false, 7).unwrap().id, 1);
        assert_eq!(restored.current_index(), 2);
        assert_eq!(restored.step_prev().unwrap().id, 2);
        assert_eq!(restored.step_prev().unwrap().id, 1);
    }

    #[test]
    fn radio_batch_insert_preserves_exact_api_order() {
        let mut q = QueueState::new(vec![mk_track(1, "A"), mk_track(9, "Z")], 0, false);
        q.insert_batch_after_current(vec![
            mk_track(2, "B"),
            mk_track(3, "C"),
            mk_track(4, "D"),
        ]);
        let ids: Vec<u64> = q.tracks_slice().iter().map(|t| t.id).collect();
        assert_eq!(ids, vec![1, 2, 3, 4, 9]);
    }

    #[test]
    fn queue_remove_and_move_preserve_valid_current_index() {
        let mut q = QueueState::new(
            vec![
                mk_track(1, "A"),
                mk_track(1, "A dup"),
                mk_track(2, "B"),
                mk_track(3, "C"),
            ],
            2,
            false,
        );
        assert_eq!(q.current_track().unwrap().id, 2);
        assert!(q.remove_at(0));
        assert_eq!(q.current_index(), 1);
        assert_eq!(q.current_track().unwrap().id, 2);
        assert!(q.move_item(2, 0));
        assert_eq!(q.current_index(), 2);
        assert_eq!(q.current_track().unwrap().id, 2);
    }

    #[test]
    fn recovery_policy_retries_once_skips_then_stops_after_three_and_handles_repeat_all() {
        // 1st failure of track -> retry once
        assert_eq!(
            decide_playback_recovery(RecoveryPolicyInput {
                failure_kind: RecoveryFailureKind::SingleTrack,
                already_retried_current: false,
                auto_skip_enabled: true,
                consecutive_failures: 0,
                queue_len: 5,
                failed_unique_in_streak: 0,
                has_next_track: true,
            }),
            RecoveryAction::RetryCurrent
        );
        // 2nd failure of same track -> skip next
        assert_eq!(
            decide_playback_recovery(RecoveryPolicyInput {
                failure_kind: RecoveryFailureKind::SingleTrack,
                already_retried_current: true,
                auto_skip_enabled: true,
                consecutive_failures: 0,
                queue_len: 5,
                failed_unique_in_streak: 1,
                has_next_track: true,
            }),
            RecoveryAction::SkipNext
        );
        // 3rd consecutive failure -> stop with diagnostics
        assert!(matches!(
            decide_playback_recovery(RecoveryPolicyInput {
                failure_kind: RecoveryFailureKind::SingleTrack,
                already_retried_current: true,
                auto_skip_enabled: true,
                consecutive_failures: 2,
                queue_len: 5,
                failed_unique_in_streak: 3,
                has_next_track: true,
            }),
            RecoveryAction::StopWithDiagnostics { .. }
        ));
        // Repeat All with 2-track queue where both failed -> halts cleanly (no infinite loop!)
        assert!(matches!(
            decide_playback_recovery(RecoveryPolicyInput {
                failure_kind: RecoveryFailureKind::SingleTrack,
                already_retried_current: true,
                auto_skip_enabled: true,
                consecutive_failures: 1,
                queue_len: 2,
                failed_unique_in_streak: 2,
                has_next_track: true,
            }),
            RecoveryAction::StopWithDiagnostics { .. }
        ));
        // Network loss -> preserve position without skipping queue
        assert!(matches!(
            decide_playback_recovery(RecoveryPolicyInput {
                failure_kind: RecoveryFailureKind::NetworkDown,
                already_retried_current: false,
                auto_skip_enabled: true,
                consecutive_failures: 0,
                queue_len: 5,
                failed_unique_in_streak: 0,
                has_next_track: true,
            }),
            RecoveryAction::PreservePositionAndStop { .. }
        ));
    }
}
