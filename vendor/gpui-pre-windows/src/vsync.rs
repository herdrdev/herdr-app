use std::{
    sync::LazyLock,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use gpui::FrameRequestSource;
use gpui_util::ResultExt;
use parking_lot::{Condvar, Mutex};
use windows::Win32::{
    Foundation::HWND,
    Graphics::Dwm::{DWM_TIMING_INFO, DwmFlush, DwmGetCompositionTimingInfo},
    System::Performance::QueryPerformanceFrequency,
};

static QPC_TICKS_PER_SECOND: LazyLock<u64> = LazyLock::new(|| {
    let mut frequency = 0;
    // On systems that run Windows XP or later, the function will always succeed and
    // will thus never return zero.
    unsafe { QueryPerformanceFrequency(&mut frequency).unwrap() };
    frequency as u64
});

const VSYNC_INTERVAL_THRESHOLD: Duration = Duration::from_millis(1);
const DEFAULT_VSYNC_INTERVAL: Duration = Duration::from_micros(16_666); // ~60Hz

pub(crate) struct VSyncProvider {
    interval: Duration,
    f: Box<dyn Fn() -> bool>,
}

impl VSyncProvider {
    pub(crate) fn new() -> Self {
        let interval = get_dwm_interval()
            .context("Failed to get DWM interval")
            .log_err()
            .unwrap_or(DEFAULT_VSYNC_INTERVAL);
        let f = Box::new(|| unsafe { DwmFlush().is_ok() });
        Self { interval, f }
    }

    // HERDR: expose refresh interval so demand-driven wakes skip DwmFlush after idle periods.
    pub(crate) fn interval(&self) -> Duration {
        self.interval
    }

    pub(crate) fn wait_for_vsync(&self) -> FrameRequestSource {
        let vsync_start = Instant::now();
        let wait_succeeded = (self.f)();
        let elapsed = vsync_start.elapsed();
        // DwmFlush and DCompositionWaitForCompositorClock returns very early
        // instead of waiting until vblank when the monitor goes to sleep or is
        // unplugged (nothing to present due to desktop occlusion). We use 1ms as
        // a threshold for the duration of the wait functions and fallback to
        // Sleep() if it returns before that. This could happen during normal
        // operation for the first call after the vsync thread becomes non-idle,
        // but it shouldn't happen often.
        if !wait_succeeded || elapsed < VSYNC_INTERVAL_THRESHOLD {
            log::trace!("VSyncProvider::wait_for_vsync() took less time than expected");
            std::thread::sleep(self.interval);
            FrameRequestSource::LocalSchedule
        } else {
            FrameRequestSource::NativeCallback
        }
    }
}

fn get_dwm_interval() -> Result<Duration> {
    let mut timing_info = DWM_TIMING_INFO {
        cbSize: std::mem::size_of::<DWM_TIMING_INFO>() as u32,
        ..Default::default()
    };
    unsafe { DwmGetCompositionTimingInfo(HWND::default(), &mut timing_info) }?;
    let interval = retrieve_duration(timing_info.qpcRefreshPeriod, *QPC_TICKS_PER_SECOND);
    // Check for interval values that are impossibly low. A 29 microsecond
    // interval was seen (from a qpcRefreshPeriod of 60).
    if interval < VSYNC_INTERVAL_THRESHOLD {
        Ok(retrieve_duration(
            timing_info.rateRefresh.uiDenominator as u64,
            timing_info.rateRefresh.uiNumerator as u64,
        ))
    } else {
        Ok(interval)
    }
}

#[inline]
fn retrieve_duration(counts: u64, ticks_per_second: u64) -> Duration {
    let ticks_per_microsecond = ticks_per_second / 1_000_000;
    Duration::from_micros(counts / ticks_per_microsecond)
}

/// HERDR: parks the Windows VSync thread while every window is idle and wakes
/// it as soon as any window requests a frame, device recovery, or shutdown.
#[derive(Default)]
pub(crate) struct VSyncWake {
    signaled: Mutex<bool>,
    condvar: Condvar,
}

impl VSyncWake {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn wake(&self) {
        let mut signaled = self.signaled.lock();
        if !*signaled {
            *signaled = true;
            self.condvar.notify_one();
        }
    }

    /// Waits until woken or `has_work()` returns true. Returns `true` if the
    /// thread actually parked on the condvar before waking.
    pub(crate) fn wait_for_work(&self, mut has_work: impl FnMut() -> bool) -> bool {
        let mut signaled = self.signaled.lock();
        let mut parked = false;
        while !*signaled && !has_work() {
            parked = true;
            self.condvar.wait(&mut signaled);
        }
        *signaled = false;
        parked
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    #[test]
    fn successful_compositor_wait_reports_native_callback() {
        let provider = VSyncProvider {
            interval: Duration::ZERO,
            f: Box::new(|| {
                std::thread::sleep(VSYNC_INTERVAL_THRESHOLD * 2);
                true
            }),
        };

        assert_eq!(
            provider.wait_for_vsync(),
            FrameRequestSource::NativeCallback
        );
    }

    #[test]
    fn failed_compositor_wait_reports_local_schedule_even_after_threshold() {
        let provider = VSyncProvider {
            interval: Duration::ZERO,
            f: Box::new(|| {
                std::thread::sleep(VSYNC_INTERVAL_THRESHOLD * 2);
                false
            }),
        };

        assert_eq!(provider.wait_for_vsync(), FrameRequestSource::LocalSchedule);
    }

    #[test]
    fn vsync_wake_parks_when_idle_and_wakes_on_demand() {
        let wake = Arc::new(VSyncWake::new());
        let has_work = Arc::new(AtomicBool::new(false));

        let wake_bg = wake.clone();
        let has_work_bg = has_work.clone();
        let handle = std::thread::spawn(move || {
            wake_bg.wait_for_work(|| has_work_bg.load(Ordering::Acquire))
        });

        std::thread::sleep(Duration::from_millis(10));
        has_work.store(true, Ordering::Release);
        wake.wake();

        assert!(
            handle.join().unwrap(),
            "idle VSync thread must park until demand arrives"
        );
    }

    #[test]
    fn vsync_wake_does_not_lose_wake_sent_before_wait() {
        let wake = VSyncWake::new();
        wake.wake();
        assert!(
            !wake.wait_for_work(|| false),
            "a wake signaled before waiting must be observed without parking"
        );
    }

    #[test]
    fn vsync_wake_skips_park_when_work_is_already_pending() {
        let wake = VSyncWake::new();
        assert!(
            !wake.wait_for_work(|| true),
            "pending demand must not park the VSync thread"
        );
    }
}
