#[cfg(target_os = "windows")]
mod imp {
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::System::Threading::{
        AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW, GetCurrentThread,
        SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL,
    };

    /// Keeps the audio callback thread scheduled ahead of ordinary application threads until dropped.
    ///
    /// cpal 0.15 passes a thread id where `SetThreadPriority` expects a handle. The call fails
    /// silently, the callback stays at normal priority and any busy app can interrupt the music.
    pub(crate) struct AudioThreadBoost {
        mmcss: HANDLE,
    }

    // Created and dropped on the callback thread: cpal moves the closure there before the first call.
    unsafe impl Send for AudioThreadBoost {}

    impl AudioThreadBoost {
        pub(crate) fn for_current_thread() -> Self {
            let task: Vec<u16> = "Pro Audio\0".encode_utf16().collect();
            let mut task_index = 0u32;
            unsafe {
                // Also covers systems where the multimedia scheduler service is disabled.
                SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
                Self {
                    mmcss: AvSetMmThreadCharacteristicsW(task.as_ptr(), &mut task_index),
                }
            }
        }
    }

    impl Drop for AudioThreadBoost {
        fn drop(&mut self) {
            if !self.mmcss.is_null() {
                unsafe {
                    AvRevertMmThreadCharacteristics(self.mmcss);
                }
            }
        }
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use std::time::Duration;

    /// Best-effort realtime audio thread promotion on Linux:
    /// 1. D-Bus `org.freedesktop.RealtimeKit1.MakeThreadRealtime` (PipeWire/systemd, no root required)
    /// 2. `pthread_setschedparam(SCHED_RR, 20)` (for users in `audio`/`realtime` group)
    /// 3. `setpriority(PRIO_PROCESS, tid, -10)` (graceful no-op on `EPERM`)
    pub(crate) struct AudioThreadBoost;

    unsafe impl Send for AudioThreadBoost {}

    impl AudioThreadBoost {
        pub(crate) fn for_current_thread() -> Self {
            let tid = unsafe { libc::syscall(libc::SYS_gettid) as u64 };
            // Try fast in-process POSIX promotion first (<1 us, never blocks callback).
            unsafe {
                let param = libc::sched_param { sched_priority: 20 };
                if libc::pthread_setschedparam(libc::pthread_self(), libc::SCHED_RR, &param) == 0 {
                    return Self;
                }
                let _ = libc::setpriority(libc::PRIO_PROCESS, tid as libc::id_t, -10);
            }
            // Ask RealtimeKit asynchronously via numeric kernel tid so the first audio
            // callback never blocks waiting for D-Bus.
            let _ = std::thread::Builder::new()
                .name("rc-rtkit".into())
                .spawn(move || {
                    let _ = try_rtkit(tid, 20);
                });
            Self
        }
    }

    fn try_rtkit(tid: u64, priority: u32) -> bool {
        let Ok(rt) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        else {
            return false;
        };
        rt.block_on(async {
            let res = tokio::time::timeout(Duration::from_millis(500), async {
                let conn = zbus::Connection::system().await.ok()?;
                conn.call_method(
                    Some("org.freedesktop.RealtimeKit1"),
                    "/org/freedesktop/RealtimeKit1",
                    Some("org.freedesktop.RealtimeKit1"),
                    "MakeThreadRealtime",
                    &(tid, priority),
                )
                .await
                .ok()?;
                Some(())
            })
            .await;
            matches!(res, Ok(Some(())))
        })
    }
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
mod imp {
    pub(crate) struct AudioThreadBoost;
    impl AudioThreadBoost {
        pub(crate) fn for_current_thread() -> Self {
            Self
        }
    }
}

pub(crate) use imp::AudioThreadBoost;

#[cfg(all(test, target_os = "windows"))]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::time::{Duration, Instant};
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, GetThreadPriority, SetThreadPriority, THREAD_PRIORITY_HIGHEST,
    };

    #[test]
    fn audio_thread_outranks_normal_threads() {
        std::thread::spawn(|| {
            assert_eq!(unsafe { GetThreadPriority(GetCurrentThread()) }, 0);
            let boost = AudioThreadBoost::for_current_thread();
            assert!(unsafe { GetThreadPriority(GetCurrentThread()) } > 2);
            drop(boost);
        })
        .join()
        .unwrap();
    }

    /// Longest pause between output callbacks while other threads saturate every core.
    fn longest_callback_gap(boosted: bool, buffer_ms: u32) -> (Duration, u64) {
        use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

        let device = cpal::default_host().default_output_device().unwrap();
        let supported = device.default_output_config().unwrap();
        assert_eq!(supported.sample_format(), cpal::SampleFormat::F32);
        let mut config: cpal::StreamConfig = supported.into();
        config.buffer_size = cpal::BufferSize::Fixed(config.sample_rate.0 * buffer_ms / 1000);

        let measuring = Arc::new(AtomicBool::new(false));
        let longest = Arc::new(AtomicU64::new(0));
        let calls = Arc::new(AtomicU64::new(0));
        let (cb_measuring, cb_longest, cb_calls) =
            (measuring.clone(), longest.clone(), calls.clone());
        let mut boost = None;
        let mut previous = Instant::now();
        let stream = device
            .build_output_stream(
                &config,
                move |data: &mut [f32], _| {
                    if boosted {
                        boost.get_or_insert_with(AudioThreadBoost::for_current_thread);
                    }
                    data.fill(0.0);
                    let gap = previous.elapsed();
                    previous = Instant::now();
                    if cb_measuring.load(Ordering::Relaxed) {
                        cb_longest.fetch_max(gap.as_micros() as u64, Ordering::Relaxed);
                        cb_calls.fetch_add(1, Ordering::Relaxed);
                    }
                },
                |error| panic!("{error}"),
                None,
            )
            .unwrap();
        stream.play().unwrap();
        std::thread::sleep(Duration::from_millis(300));

        let stop = Arc::new(AtomicBool::new(false));
        let threads = std::thread::available_parallelism().unwrap().get() * 2;
        let load: Vec<_> = (0..threads)
            .map(|_| {
                let stop = stop.clone();
                std::thread::spawn(move || {
                    // Windows raises the app the user has just opened above background apps.
                    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST) };
                    while !stop.load(Ordering::Relaxed) {
                        std::hint::spin_loop();
                    }
                })
            })
            .collect();
        measuring.store(true, Ordering::Relaxed);
        std::thread::sleep(Duration::from_millis(1500));
        measuring.store(false, Ordering::Relaxed);
        stop.store(true, Ordering::Relaxed);
        for thread in load {
            thread.join().unwrap();
        }
        (
            Duration::from_micros(longest.load(Ordering::Relaxed)),
            calls.load(Ordering::Relaxed),
        )
    }

    /// `cargo test -p rc-audio live_callback -- --ignored --nocapture`
    #[test]
    #[ignore = "opens the audio device and loads every CPU core for a few seconds"]
    fn live_callback_survives_a_fully_loaded_cpu() {
        let (before, before_calls) = longest_callback_gap(false, 45);
        let (after, after_calls) = longest_callback_gap(true, crate::engine::OUTPUT_BUFFER_MS);
        println!("without boost: longest gap {before:?}, {before_calls} callbacks");
        println!("with boost:    longest gap {after:?}, {after_calls} callbacks");
        assert!(after < Duration::from_millis(crate::engine::OUTPUT_BUFFER_MS.into()));
    }
}
