use std::{
    sync::{
        LazyLock,
        atomic::{AtomicBool, Ordering},
    },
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

// HERDR: track session display power state so the VSync thread parks while displays are off.
#[derive(Default)]
pub(crate) struct DisplayPowerState {
    display_off: Mutex<bool>,
    changed: Condvar,
}

impl DisplayPowerState {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn set_display_off(&self, off: bool) {
        let mut display_off = self.display_off.lock();
        if *display_off != off {
            *display_off = off;
            self.changed.notify_all();
        }
    }

    pub(crate) fn is_display_off(&self) -> bool {
        *self.display_off.lock()
    }

    pub(crate) fn wait_until_display_on(&self, stop: &AtomicBool) -> bool {
        let mut display_off = self.display_off.lock();
        while *display_off && !stop.load(Ordering::Acquire) {
            self.changed.wait(&mut display_off);
        }
        !stop.load(Ordering::Acquire)
    }

    pub(crate) fn wake_for_stop(&self, stop: &AtomicBool) {
        let _guard = self.display_off.lock();
        stop.store(true, Ordering::Release);
        self.changed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, mpsc};

    use super::*;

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
    fn display_power_state_parks_while_display_off_and_resumes_when_on() {
        let state = Arc::new(DisplayPowerState::new());
        let stop = Arc::new(AtomicBool::new(false));

        assert!(state.wait_until_display_on(&stop));

        state.set_display_off(true);
        let (tx, rx) = mpsc::channel();
        let state_thread = Arc::clone(&state);
        let stop_thread = Arc::clone(&stop);
        let handle = std::thread::spawn(move || {
            let resumed = state_thread.wait_until_display_on(&stop_thread);
            let _ = tx.send(resumed);
        });

        assert!(rx.recv_timeout(Duration::from_millis(20)).is_err());
        state.set_display_off(false);
        assert_eq!(rx.recv_timeout(Duration::from_secs(1)), Ok(true));
        handle.join().unwrap();
    }

    #[test]
    fn display_power_state_wakes_and_stops_when_stopped_while_display_off() {
        let state = Arc::new(DisplayPowerState::new());
        let stop = Arc::new(AtomicBool::new(false));

        state.set_display_off(true);
        let (tx, rx) = mpsc::channel();
        let state_thread = Arc::clone(&state);
        let stop_thread = Arc::clone(&stop);
        let handle = std::thread::spawn(move || {
            let resumed = state_thread.wait_until_display_on(&stop_thread);
            let _ = tx.send(resumed);
        });

        assert!(rx.recv_timeout(Duration::from_millis(20)).is_err());
        state.wake_for_stop(&stop);
        assert_eq!(rx.recv_timeout(Duration::from_secs(1)), Ok(false));
        handle.join().unwrap();
    }
}
