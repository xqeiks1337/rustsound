//! Manual timing uses integer milliseconds. A missing mark is distinct from 00:00.
use crate::{i18n::loc, state::DataHub};
use egui::{Context, Key};
use rc_core::{LyricLine, LyricWord, TrackLyrics};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
type Rows = Vec<Row>;
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Row {
    text: String,
    at: Option<u64>,
    words: Vec<Option<u64>>,
    section: Option<String>,
    end: Option<u64>,
}
fn ms(t: f64) -> Option<u64> {
    (t.is_finite() && (0.0..864000.0).contains(&t)).then(|| (t * 1000.).round() as u64)
}
fn seconds(t: u64) -> f64 {
    t as f64 / 1000.
}
fn stamp(t: u64) -> String {
    format!("{:02}:{:02}.{:03}", t / 60000, t / 1000 % 60, t % 1000)
}
fn display(t: Option<u64>) -> String {
    t.map(stamp).unwrap_or_else(|| "--:--.---".into())
}
fn from_lines(lines: &[LyricLine], offset: f64) -> Rows {
    lines
        .iter()
        .map(|l| Row {
            text: l.text.clone(),
            at: ms(l.time_secs - offset),
            section: l.section.clone(),
            words: if l.words.len() == l.text.split_whitespace().count() {
                l.words.iter().map(|w| ms(w.start_secs - offset)).collect()
            } else {
                vec![]
            },
            end: l.end_secs.and_then(|t| ms(t - offset)),
        })
        .collect()
}
fn plain(s: &str) -> Rows {
    s.lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| Row {
            text: s.into(),
            ..Row::default()
        })
        .collect()
}
fn import(s: &str) -> Option<Rows> {
    let s = s.trim_start_matches('\u{feff}');
    if s.len() > 1024 * 1024
        || s.contains('\0')
        || s.lines()
            .any(|l| l.matches('[').count() > 32 || l.len() > 8192)
    {
        return None;
    }
    let parsed = rc_core::parse_lrc(s);
    (!parsed.is_empty() && parsed.len() <= 5000).then(|| from_lines(&parsed, 0.0))
}
fn compile(rows: &[Row], duration: u64) -> Result<Vec<LyricLine>, usize> {
    if rows.is_empty() {
        return Err(0);
    }
    let mut result = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        let start = row.at.ok_or(i)?;
        let stop = rows.get(i + 1).and_then(|r| r.at).unwrap_or(duration);
        if start >= stop || start >= duration || row.text.trim().is_empty() {
            return Err(i);
        }
        let mut words = Vec::new();
        let end = row.end.filter(|t| *t > start && *t <= stop);
        if !row.words.is_empty() {
            if row.text.split_whitespace().count() != row.words.len() {
                return Err(i);
            }
            for (j, text) in row.text.split_whitespace().enumerate() {
                let a = row.words[j].ok_or(i)?;
                let b = row.words.get(j + 1).copied().flatten().unwrap_or_else(|| {
                    end.filter(|t| *t > a)
                        .unwrap_or(stop.min(a.saturating_add(600)))
                });
                if a < start || a >= b || b > stop {
                    return Err(i);
                }
                words.push(LyricWord {
                    text: text.into(),
                    start_secs: seconds(a),
                    end_secs: seconds(b),
                });
            }
        }
        result.push(LyricLine {
            time_secs: seconds(start),
            end_secs: words.last().map(|w| w.end_secs).or(end.map(seconds)),
            text: row.text.trim().into(),
            words,
            section: row.section.clone(),
        });
    }
    Ok(result)
}
fn export(lines: &[LyricLine], enhanced: bool) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    for line in lines {
        if let Some(section) = &line.section {
            let _ = writeln!(out, "[{section}]");
        }
        let _ = write!(out, "[{}]", stamp(ms(line.time_secs).unwrap_or_default()));
        if !enhanced || line.words.is_empty() {
            out.push_str(&line.text);
        } else {
            for word in &line.words {
                let _ = write!(
                    out,
                    "<{}>{} ",
                    stamp(ms(word.start_secs).unwrap_or_default()),
                    word.text
                );
            }
            if let Some(t) = line.end_secs.and_then(ms) {
                let _ = write!(out, "<{}>", stamp(t));
            }
        }
        out.push('\n');
    }
    out
}
pub struct Editor {
    id: u64,
    duration: u64,
    rows: Rows,
    index: usize,
    word: Option<usize>,
    undo: Vec<Rows>,
    redo: Vec<Rows>,
    message: String,
    scroll: bool,
    paste: Option<String>,
    dirty: bool,
}
impl Editor {
    pub fn open(hub: &DataHub, id: u64, duration: f64) -> Self {
        let source = hub.current_lyrics.as_ref().filter(|l| l.track_id == id);
        let rows = hub
            .api
            .storage()
            .get_json::<Rows>(&format!("lyrics_draft_{id}"))
            .unwrap_or_else(|| match source {
                Some(t) if !t.synced.is_empty() => from_lines(&t.synced, t.offset_secs),
                Some(t) => plain(t.plain.as_deref().unwrap_or_default()),
                None => vec![],
            });
        Self {
            id,
            duration: ms(duration).unwrap_or_default(),
            rows,
            index: 0,
            word: None,
            undo: vec![],
            redo: vec![],
            message: String::new(),
            scroll: false,
            paste: None,
            dirty: false,
        }
    }
    fn select(&mut self, i: usize) {
        self.index = i.min(self.rows.len().saturating_sub(1));
        self.word = None;
        self.scroll = true;
    }
    fn edit(&mut self, f: impl FnOnce(&mut Rows)) {
        // Bound history for very large imported files as well as ordinary edits.
        let limit = (32_000 / self.rows.len().max(1)).clamp(2, 64);
        while self.undo.len() >= limit {
            self.undo.remove(0);
        }
        self.undo.push(self.rows.clone());
        self.redo.clear();
        f(&mut self.rows);
        self.dirty = true;
        self.message.clear();
    }
    fn history(&mut self, redo: bool) {
        let (from, to) = if redo {
            (&mut self.redo, &mut self.undo)
        } else {
            (&mut self.undo, &mut self.redo)
        };
        if let Some(rows) = from.pop() {
            to.push(std::mem::replace(&mut self.rows, rows));
            self.dirty = true;
            self.select(self.index);
            self.message.clear();
        }
    }
    fn mark(&mut self, t: u64, advance: bool) {
        let i = self.index;
        if t >= self.duration || i >= self.rows.len() {
            return;
        }
        let word = self.word;
        self.edit(|rows| {
            let row = &mut rows[i];
            row.end = None;
            if let Some(j) = word {
                row.words.resize(row.text.split_whitespace().count(), None);
                if let Some(w) = row.words.get_mut(j) {
                    *w = Some(t);
                }
                if j == 0 {
                    row.at = Some(t);
                }
            } else {
                if let Some(old) = row.at {
                    for time in row.words.iter_mut().flatten() {
                        *time = time.saturating_sub(old).saturating_add(t);
                    }
                }
                row.at = Some(t);
            }
        });
        if advance {
            if let Some(j) = word
                && j + 1 < self.rows[i].words.len()
            {
                self.word = Some(j + 1);
            } else if i + 1 < self.rows.len() {
                self.select(i + 1);
                if word.is_some() {
                    self.word = Some(0);
                }
            }
        }
    }
    fn adjust(&mut self, delta: i64) {
        if let Some(row) = self.rows.get(self.index) {
            let t = match self.word {
                Some(j) => row.words.get(j).copied().flatten(),
                None => row.at,
            };
            if let Some(t) = t {
                self.mark(t.saturating_add_signed(delta), false);
            }
        }
    }
    fn validated(&mut self) -> Option<Vec<LyricLine>> {
        match compile(&self.rows, self.duration) {
            Ok(v) => Some(v),
            Err(i) => {
                self.select(i);
                self.message = format!(
                    "{} {} · {}",
                    loc("Line", "Строка"),
                    i + 1,
                    loc(
                        "Check text, missing marks and timing order",
                        "Проверьте текст, пропущенные метки и порядок времени"
                    )
                );
                None
            }
        }
    }
    pub fn show(
        &mut self,
        ctx: &Context,
        hub: &mut DataHub,
        audio: &Arc<rc_audio::AudioEngine>,
    ) -> bool {
        let snap = audio.snapshot();
        if let Some(d) = ms(snap.duration_secs).filter(|d| *d > 0)
            && snap.current_track.as_ref().map(|t| t.id) == Some(self.id)
        {
            self.duration = d;
        }
        let mut close = snap.current_track.as_ref().map(|t| t.id) != Some(self.id);
        let mut save = false;
        let mut restore = false;
        let now = ms(snap.position_secs).unwrap_or(0);
        let size = ctx.content_rect().size();
        if !close {
            egui::Modal::new(egui::Id::unique("timing_modal")).show(ctx, |ui| {
                ui.set_width((size.x - 52.).clamp(240., 720.));
                ui.horizontal(|ui| {
                    ui.heading(loc("Lyrics timing", "Синхронизация текста"));
                    ui.monospace(stamp(now));
                    if ui.button(loc("Close", "Закрыть")).clicked() {
                        close = true;
                    }
                });
                if let Some(buf) = &mut self.paste {
                    ui.label(loc(
                        "One line per row. Replaces current timing (undo available).",
                        "По одной строке. Заменит текущие метки, действие можно отменить.",
                    ));
                    egui::ScrollArea::vertical()
                        .max_height(size.y * 0.4)
                        .show(ui, |ui| {
                            ui.add(
                                egui::TextEdit::multiline(buf)
                                    .desired_width(f32::INFINITY)
                                    .char_limit(100_000),
                            );
                        });
                    if ui.button(loc("Apply text", "Применить текст")).clicked() {
                        let rows = plain(buf);
                        self.edit(|r| *r = rows);
                        self.select(0);
                        self.paste = None;
                    }
                    if ui.button(loc("Cancel", "Отмена")).clicked() {
                        self.paste = None;
                    }
                    return;
                }
                save |= ctx.input(|i| i.modifiers.command && i.key_pressed(Key::S));
                if !ctx.egui_wants_keyboard_input() {
                    ctx.input(|i| {
                        let key = |k| i.key_pressed(k);
                        if key(Key::Escape) {
                            close = true
                        }
                        if i.modifiers.command {
                            if key(Key::Z) {
                                self.history(false)
                            }
                            if key(Key::Y) {
                                self.history(true)
                            }
                        } else {
                            if key(Key::ArrowUp) {
                                self.select(self.index.saturating_sub(1));
                            }
                            if key(Key::ArrowDown) {
                                self.select(self.index + 1);
                            }
                            let step = if i.modifiers.shift { 10 } else { 100 };
                            if key(Key::ArrowLeft) {
                                self.adjust(-step)
                            }
                            if key(Key::ArrowRight) {
                                self.adjust(step)
                            }
                            if i.events.iter().any(|e| {
                                matches!(
                                    e,
                                    egui::Event::Key {
                                        key: Key::Space,
                                        pressed: true,
                                        repeat: false,
                                        ..
                                    }
                                )
                            }) {
                                self.mark(now, true);
                            }
                            if key(Key::Enter) {
                                audio.toggle_play_pause();
                            }
                        }
                    });
                }
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .button(if snap.state.is_active() {
                            loc("Pause", "Пауза")
                        } else {
                            loc("Play", "Играть")
                        })
                        .clicked()
                    {
                        audio.toggle_play_pause();
                    }
                    let mut pos = now;
                    if ui
                        .add(egui::Slider::new(&mut pos, 0..=self.duration).show_value(false))
                        .changed()
                    {
                        audio.seek_seconds(seconds(pos));
                    }
                    if ui.button(loc("Mark · Space", "Метка · Пробел")).clicked() {
                        self.mark(now, true);
                    }
                    for d in [-100, -10, 10, 100] {
                        if ui
                            .small_button(format!("{:+.2}", d as f64 / 1000.))
                            .clicked()
                        {
                            self.adjust(d);
                        }
                    }
                });
                ui.separator();
                let scroll = std::mem::take(&mut self.scroll);
                let mut list = egui::ScrollArea::vertical()
                    .id_salt("timing_rows")
                    .max_height((size.y * 0.38).min(360.))
                    .auto_shrink([false, false]);
                if scroll {
                    list = list.vertical_scroll_offset(
                        (self.index as f32 * (24. + ui.spacing().item_spacing.y) - size.y * 0.14)
                            .max(0.),
                    );
                }
                list.show_rows(ui, 24., self.rows.len(), |ui, range| {
                    for i in range {
                        let row = &self.rows[i];
                        let label = format!("{}    {}", display(row.at), row.text);
                        let response = ui.add_sized(
                            [ui.available_width(), 24.],
                            egui::Button::selectable(self.index == i, label).truncate(),
                        );
                        if response.double_clicked()
                            && let Some(t) = row.at
                        {
                            audio.seek_seconds(seconds(t));
                        }
                        if response.clicked() {
                            self.select(i);
                        }
                    }
                });
                let i = self.index;
                if let Some(row) = self.rows.get(i) {
                    let mut text = row.text.clone();
                    let resp =
                        ui.add(egui::TextEdit::singleline(&mut text).desired_width(f32::INFINITY));
                    if resp.changed() {
                        self.edit(|r| {
                            r[i].text = text;
                            r[i].words.clear();
                        });
                        self.word = None;
                    }
                    if resp.has_focus() && ctx.input(|i| i.key_pressed(Key::Enter)) {
                        resp.surrender_focus();
                    }
                    ui.horizontal(|ui| {
                        if ui
                            .selectable_label(self.word.is_none(), loc("Line", "Строка"))
                            .clicked()
                        {
                            self.word = None;
                        }
                        egui::ScrollArea::horizontal()
                            .id_salt("word_strip")
                            .show(ui, |ui| {
                                for (j, word) in self.rows[i].text.split_whitespace().enumerate() {
                                    let t = self.rows[i].words.get(j).copied().flatten();
                                    if ui
                                        .selectable_label(
                                            self.word == Some(j),
                                            format!("{} {}", word, display(t)),
                                        )
                                        .clicked()
                                    {
                                        self.word = Some(j);
                                    }
                                }
                            });
                    });
                }
                ui.horizontal_wrapped(|ui| {
                    if ui.button(loc("Paste text", "Вставить текст")).clicked() {
                        self.paste = Some(String::new());
                    }
                    if ui.small_button(loc("+ Line", "+ Строка")).clicked() {
                        let j = (i + 1).min(self.rows.len());
                        self.edit(|r| r.insert(j, Row::default()));
                        self.select(j);
                    }
                    if i < self.rows.len() {
                        if ui
                            .small_button(loc("Delete line", "Удалить строку"))
                            .clicked()
                        {
                            self.edit(|r| {
                                r.remove(i);
                            });
                            self.select(i);
                        } else if ui.small_button(loc("Clear words", "Сброс слов")).clicked()
                        {
                            self.edit(|r| r[i].words.clear());
                            self.word = None;
                        }
                    }
                    if ui.button(loc("Undo", "Отменить")).clicked() {
                        self.history(false);
                    }
                    if ui.button(loc("Redo", "Повторить")).clicked() {
                        self.history(true);
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    if ui.button(loc("Import LRC", "Импорт LRC")).clicked()
                        && let Some(path) = dialog().pick_file()
                    {
                        if let Some(rows) = path
                            .metadata()
                            .ok()
                            .filter(|m| m.len() <= 1024 * 1024)
                            .and_then(|_| std::fs::read_to_string(path).ok())
                            .and_then(|s| import(&s))
                        {
                            self.edit(|r| *r = rows);
                            self.select(0);
                        } else {
                            self.message = loc(
                                "Invalid LRC (UTF-8, max 1 MiB)",
                                "Ошибка LRC (UTF-8, до 1 МБ)",
                            )
                            .into();
                        }
                    }
                    for enhanced in [false, true] {
                        if ui
                            .button(if enhanced {
                                loc("Export words", "Экспорт слов")
                            } else {
                                loc("Export LRC", "Экспорт LRC")
                            })
                            .clicked()
                            && let Some(lines) = self.validated()
                            && let Some(path) = dialog().set_file_name("lyrics.lrc").save_file()
                        {
                            self.message =
                                if std::fs::write(path, export(&lines, enhanced)).is_ok() {
                                    loc("Exported", "Экспортировано")
                                } else {
                                    loc("Write failed", "Ошибка записи")
                                }
                                .into();
                        }
                    }
                    restore = ui
                        .button(loc("Restore source", "Вернуть исходный"))
                        .clicked();
                    save |= ui.button(loc("Save", "Сохранить")).clicked();
                });
                ui.small(loc(
                    "Select a word for karaoke · Enter plays · Arrows adjust · Shift for 10 ms",
                    "Выберите слово для караоке · Enter — пауза · Стрелки — сдвиг · Shift — 10 мс",
                ));
                if !self.message.is_empty() {
                    ui.label(&self.message);
                }
            });
        }
        let storage = hub.api.storage();
        if self.dirty {
            if storage
                .set_json(&format!("lyrics_draft_{}", self.id), &self.rows)
                .is_err()
            {
                self.message = loc("Cannot save draft", "Ошибка сохранения черновика").into();
                if close {
                    hub.push_toast(self.message.clone());
                }
                return close;
            }
            self.dirty = false;
        }
        let key = format!("lyrics_manual_{}", self.id);
        if restore && let Some(track) = snap.current_track.as_ref() {
            if storage.set_json(&key, &Option::<TrackLyrics>::None).is_ok() {
                hub.ensure_lyrics_for_track(track, true);
                return true;
            }
            self.message = loc("Restore failed", "Не удалось восстановить").into();
        }
        if save && let Some(lines) = self.validated() {
            let mut t = TrackLyrics::not_found(self.id, None);
            t.source = loc("Manual", "Вручную").into();
            t.found = true;
            t.plain = Some(
                lines
                    .iter()
                    .map(|l| l.text.as_str())
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
            t.synced = lines;
            if hub.save_manual_lyrics(t).is_ok() {
                return true;
            }
            self.message = loc("Save failed", "Ошибка сохранения").into();
        }
        close
    }
}
fn dialog() -> rfd::FileDialog {
    rfd::FileDialog::new().add_filter("LRC", &["lrc"])
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn manual_marking_word_navigation_and_undo() {
        let mut editor = Editor {
            id: 7,
            duration: 32000,
            rows: plain("два слова\nещё"),
            index: 0,
            word: Some(0),
            undo: vec![],
            redo: vec![],
            message: String::new(),
            scroll: false,
            paste: None,
            dirty: false,
        };
        editor.mark(0, true);
        editor.mark(200, true);
        assert_eq!((editor.index, editor.word), (1, Some(0)));
        editor.mark(400, true);
        editor.adjust(-10);
        let marked = compile(&editor.rows, editor.duration).unwrap();
        assert_eq!(marked[1].time_secs, 0.39);
        editor.history(false);
        assert_eq!(editor.rows[1].at, Some(400));
        editor.history(true);
        assert_eq!(editor.rows[1].at, Some(390));
        editor.select(0);
        editor.adjust(10);
        assert_eq!(editor.rows[0].words, vec![Some(10), Some(210)]);
    }

    #[test]
    fn short_lines_and_duplicate_marks() {
        let mut r = import("[00:31.980]A\n[00:31.990]B").unwrap();
        assert!(compile(&r, 32000).is_ok());
        r[0].words = vec![Some(31990)];
        assert!(compile(&r, 32000).is_err());
        r[0].at = r[1].at;
        assert!(compile(&r, 32000).is_err());
        assert!(ms(f64::NAN).is_none());
        assert!(import("[NaN:22]Bad").is_none());
    }
    #[test]
    fn enhanced_round_trip() {
        let rows = import("[00:01.100]<00:01.100>Раз <00:01.150>два<00:01.600>").unwrap();
        let data = compile(&rows, 2000).unwrap();
        assert_eq!(data[0].words[0].end_secs, 1.15);
        assert_eq!(
            compile(&import(&export(&data, true)).unwrap(), 2000).unwrap(),
            data
        );
        assert!(import(&export(&data, false)).unwrap()[0].words.is_empty());
    }
}
