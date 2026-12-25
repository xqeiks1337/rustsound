//! Pure D-Bus StatusNotifierItem (`ksni` / `zbus 5`) tray for Linux — zero libgtk3 / libappindicator.
//! Gracefully returns `None` when no `org.kde.StatusNotifierWatcher` exists (e.g., vanilla GNOME
//! without AppIndicator or bare tiling WMs), so closing the window never hides Rustsound invisibly.

use ksni::TrayMethods;
use parking_lot::Mutex;
use rc_ui_core::{TrayCommand, TrayMenuSnapshot, UiWakeSlot, wake_ui};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

pub struct LinuxTrayGuard {
    stop_tx: Option<tokio::sync::oneshot::Sender<()>>,
}

impl Drop for LinuxTrayGuard {
    fn drop(&mut self) {
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.send(());
        }
    }
}

struct RustsoundTray {
    snapshot: Arc<Mutex<TrayMenuSnapshot>>,
    icon_argb: Vec<u8>,
    icon_size: i32,
    tx: Mutex<Sender<TrayCommand>>,
    wake_slot: UiWakeSlot,
}

impl RustsoundTray {
    fn emit(&self, cmd: TrayCommand) {
        let _ = self.tx.lock().send(cmd);
        wake_ui(&self.wake_slot);
    }
}

impl ksni::Tray for RustsoundTray {
    fn id(&self) -> String {
        "rustsound".to_string()
    }

    fn title(&self) -> String {
        let snap = self.snapshot.lock();
        match (&snap.track_title, &snap.track_artist) {
            (Some(t), Some(a)) if !t.is_empty() && !a.is_empty() => format!("{t} — {a}"),
            (Some(t), _) if !t.is_empty() => t.clone(),
            _ => "Rustsound".to_string(),
        }
    }

    fn category(&self) -> ksni::Category {
        ksni::Category::ApplicationStatus
    }

    fn icon_name(&self) -> String {
        "rustsound".to_string()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        if self.icon_argb.is_empty() {
            return Vec::new();
        }
        vec![ksni::Icon {
            width: self.icon_size,
            height: self.icon_size,
            data: self.icon_argb.clone(),
        }]
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        self.emit(TrayCommand::ShowWindow);
    }

    fn secondary_activate(&mut self, _x: i32, _y: i32) {
        self.emit(TrayCommand::TogglePlayPause);
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::{MenuItem, StandardItem};
        let snap = self.snapshot.lock().clone();
        let ru = snap.is_russian;
        let header = match (&snap.track_title, &snap.track_artist) {
            (Some(t), Some(a)) if !t.is_empty() && !a.is_empty() => format!("{t} — {a}"),
            (Some(t), _) if !t.is_empty() => t.clone(),
            _ => "Rustsound".to_string(),
        }
        .replace('_', "__");
        let play_label = if snap.is_playing {
            if ru { "Пауза" } else { "Pause" }
        } else if ru {
            "Воспроизвести"
        } else {
            "Play"
        };

        let mut items: Vec<MenuItem<Self>> = vec![
            StandardItem {
                label: header,
                enabled: false,
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: play_label.to_string(),
                activate: Box::new(|this: &mut Self| this.emit(TrayCommand::TogglePlayPause)),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: if ru { "Следующий" } else { "Next" }.to_string(),
                activate: Box::new(|this: &mut Self| this.emit(TrayCommand::NextTrack)),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: if ru { "Предыдущий" } else { "Previous" }.to_string(),
                activate: Box::new(|this: &mut Self| this.emit(TrayCommand::PrevTrack)),
                ..Default::default()
            }
            .into(),
        ];

        if let Some(target_id) = snap.like_target {
            let like_label = if snap.is_liked {
                if ru { "Убрать лайк" } else { "Unlike" }
            } else if ru {
                "Лайк"
            } else {
                "Like"
            };
            items.push(
                StandardItem {
                    label: like_label.to_string(),
                    activate: Box::new(move |this: &mut Self| {
                        this.emit(TrayCommand::LikeCurrentTrack(target_id))
                    }),
                    ..Default::default()
                }
                .into(),
            );
        }

        items.extend([
            MenuItem::Separator,
            StandardItem {
                label: if ru {
                    "Показать / Скрыть"
                } else {
                    "Show / Hide"
                }
                .to_string(),
                activate: Box::new(|this: &mut Self| this.emit(TrayCommand::ShowWindow)),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: if ru { "Мини-плеер" } else { "Mini-Player" }.to_string(),
                activate: Box::new(|this: &mut Self| this.emit(TrayCommand::ToggleMiniPlayer)),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: if ru { "Выход" } else { "Quit" }.to_string(),
                activate: Box::new(|this: &mut Self| this.emit(TrayCommand::Quit)),
                ..Default::default()
            }
            .into(),
        ]);
        items
    }
}

fn rgba_to_argb_network(rgba: &[u8]) -> Vec<u8> {
    let mut argb = Vec::with_capacity(rgba.len());
    for px in rgba.chunks_exact(4) {
        argb.push(px[3]); // A
        argb.push(px[0]); // R
        argb.push(px[1]); // G
        argb.push(px[2]); // B
    }
    argb
}

async fn watcher_available() -> bool {
    let Ok(conn) = zbus::Connection::session().await else {
        return false;
    };
    let Ok(reply) = conn
        .call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "NameHasOwner",
            &("org.kde.StatusNotifierWatcher",),
        )
        .await
    else {
        return false;
    };
    reply.body().deserialize::<bool>().unwrap_or(false)
}

pub fn setup(
    wake_slot: UiWakeSlot,
    tray_snapshot: Arc<Mutex<TrayMenuSnapshot>>,
    icon_rgba: Option<Vec<u8>>,
    icon_size: u32,
) -> (Option<LinuxTrayGuard>, Option<Receiver<TrayCommand>>) {
    let (ready_tx, ready_rx) = mpsc::channel::<bool>();
    let (cmd_tx, cmd_rx) = mpsc::channel::<TrayCommand>();
    let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();

    let icon_argb = icon_rgba
        .as_deref()
        .map(rgba_to_argb_network)
        .unwrap_or_default();

    let snap_for_loop = tray_snapshot.clone();
    let spawn_res = std::thread::Builder::new()
        .name("rc-linux-tray".into())
        .spawn(move || {
            let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                let _ = ready_tx.send(false);
                return;
            };
            rt.block_on(async move {
                let has_watcher = tokio::time::timeout(
                    Duration::from_millis(1200),
                    watcher_available(),
                )
                .await
                .unwrap_or(false);
                if !has_watcher {
                    tracing::info!(
                        "StatusNotifierWatcher not present; disabling tray hide-on-close"
                    );
                    let _ = ready_tx.send(false);
                    return;
                }

                let tray = RustsoundTray {
                    snapshot: snap_for_loop.clone(),
                    icon_argb,
                    icon_size: icon_size as i32,
                    tx: Mutex::new(cmd_tx),
                    wake_slot,
                };
                let handle = match tray.spawn().await {
                    Ok(h) => h,
                    Err(err) => {
                        tracing::warn!("Failed to spawn SNI tray: {err}");
                        let _ = ready_tx.send(false);
                        return;
                    }
                };
                let _ = ready_tx.send(true);

                let mut last_snap = snap_for_loop.lock().clone();
                let mut interval = tokio::time::interval(Duration::from_millis(1500));
                loop {
                    tokio::select! {
                        _ = &mut stop_rx => {
                            handle.shutdown().await;
                            break;
                        }
                        _ = interval.tick() => {
                            let cur = snap_for_loop.lock().clone();
                            if cur != last_snap {
                                last_snap = cur;
                                let _ = handle.update(|_| {}).await;
                            }
                        }
                    }
                }
            });
        });

    if spawn_res.is_err() {
        return (None, None);
    }
    match ready_rx.recv_timeout(Duration::from_secs(2)) {
        Ok(true) => (Some(LinuxTrayGuard { stop_tx: Some(stop_tx) }), Some(cmd_rx)),
        _ => (None, None),
    }
}
