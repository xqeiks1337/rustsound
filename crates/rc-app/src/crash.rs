use std::backtrace::Backtrace;
use std::path::PathBuf;

/// Installs a local panic hook that writes a clean, privacy-safe crash log
/// (`crash_YYYYMMDD_HHMMSS.log`, zero tokens/cookies) into `<data_root>/crashes/`.
pub fn install_crash_hook() {
    let crash_dir = detect_crash_dir();
    let _ = std::fs::create_dir_all(&crash_dir);

    std::panic::set_hook(Box::new(move |info| {
        let ts = chrono_timestamp();
        let path = crash_dir.join(format!("crash_{ts}.log"));
        let loc = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "unknown".to_string());
        // A panic payload can contain a signed URL, OAuth token or server response.
        let msg = "Panic payload omitted for privacy";
        let bt = Backtrace::force_capture();
        let report = format!(
            "Rustsound Crash Report\nVersion: {}\nOS: {}\nLocation: {}\nMessage: {}\n\nBacktrace:\n{}\n",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            loc,
            msg,
            bt
        );
        let _ = std::fs::write(&path, report);
        eprintln!("Rustsound panic at {loc}; see local crash report.");
    }));
}

fn detect_crash_dir() -> PathBuf {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."));
    if exe_dir.join("portable.flag").exists() {
        exe_dir.join("data").join("crashes")
    } else {
        dirs::config_dir()
            .unwrap_or(exe_dir)
            .join("Rustsound")
            .join("crashes")
    }
}

fn chrono_timestamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("{secs}")
}
