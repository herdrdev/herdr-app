// HERDR: from gpui #728 (acquire Metal drawables off the main thread).
//! Keep at most one drawable ahead of each window. `nextDrawable` can block
//! for a second and has no nonblocking variant or configurable timeout.
use crate::renderer::MetalRenderer;
use gpui::BackgroundExecutor;
use objc2::{
    rc::{Retained, autoreleasepool},
    runtime::ProtocolObject,
};
use objc2_quartz_core::{CAMetalDrawable, CAMetalLayer};
use scheduler::DedicatedExecutor;
use std::{cell::OnceCell, sync::Arc, time::Duration};

type Drawable = Retained<ProtocolObject<dyn CAMetalDrawable>>;
const COLD_BUDGET: Duration = Duration::from_millis(2);

pub(crate) enum Acquired {
    Drawable(Drawable),
    Synchronous,
    Pending,
    Failed,
}

/// Encapsulates all mailbox state transitions so no caller outside this module
/// can remove an in-flight request while an [`Acquisition`] guard holds it.
mod mailbox {
    use super::{Acquired, Drawable};
    use objc2::{Message, rc::Retained};
    use objc2_foundation::NSSize;
    use objc2_metal::MTLTexture;
    use objc2_quartz_core::{CAMetalDrawable, CAMetalLayer};
    use parking_lot::{Condvar, Mutex};
    use std::{sync::Arc, time::Duration};

    struct Layer(Retained<CAMetalLayer>);
    struct AcquiredDrawable(Drawable);

    // SAFETY: Only nextDrawable runs on the render thread, never AppKit or layer
    // configuration. The layer is retained through that call, including if the
    // window closes. This relies on Core Animation synchronizing acquisition with
    // changes to drawableSize, contentsScale, opaque and presentsWithTransaction,
    // and allowing release of the retained Metal layer on the worker.
    unsafe impl Send for Layer {}
    // SAFETY: Metal allows cross-thread drawable handoff. The worker relinquishes
    // the retained drawable under the mutex before the window uses it.
    unsafe impl Send for AcquiredDrawable {}

    #[derive(Default)]
    enum State {
        #[default]
        Idle,
        Queued {
            size: NSSize,
            layer: Layer,
        },
        Acquiring {
            size: NSSize,
            discard: bool,
        },
        Complete {
            size: NSSize,
            drawable: Option<AcquiredDrawable>,
        },
    }

    impl State {
        fn requested_size(&self) -> Option<NSSize> {
            match self {
                Self::Idle => None,
                Self::Queued { size, .. }
                | Self::Acquiring { size, .. }
                | Self::Complete { size, .. } => Some(*size),
            }
        }
    }

    #[derive(Default)]
    pub(super) struct Mailbox {
        state: Mutex<State>,
        completed: Condvar,
    }

    /// Owns the only transition out of `Acquiring`. An early return or Rust
    /// unwind publishes failure and wakes any waiting transaction.
    pub(super) struct Acquisition {
        mailbox: Arc<Mailbox>,
        layer: Layer,
        result: Option<AcquiredDrawable>,
    }

    impl Acquisition {
        pub(super) fn run(mut self) {
            self.result = self.layer.0.nextDrawable().map(AcquiredDrawable);
        }

        #[cfg(test)]
        pub(super) fn is_discarded(&self) -> bool {
            matches!(
                *self.mailbox.state.lock(),
                State::Acquiring { discard: true, .. }
            )
        }
    }

    impl Drop for Acquisition {
        fn drop(&mut self) {
            let unwanted = self.mailbox.finish(self.result.take());
            drop(unwanted);
        }
    }

    impl Mailbox {
        pub(super) fn queue_if_idle(&self, layer: &CAMetalLayer, spawn_worker: impl FnOnce()) {
            let mut state = self.state.lock();
            if matches!(*state, State::Idle) {
                *state = State::Queued {
                    size: layer.drawableSize(),
                    layer: Layer(layer.retain()),
                };
                spawn_worker();
            }
        }

        pub(super) fn begin(self: &Arc<Self>) -> Option<Acquisition> {
            let mut state = self.state.lock();
            // A transaction can cancel queued work before the worker runs.
            match std::mem::replace(&mut *state, State::Idle) {
                State::Queued { size, layer } => {
                    *state = State::Acquiring {
                        size,
                        discard: false,
                    };
                    Some(Acquisition {
                        mailbox: self.clone(),
                        layer,
                        result: None,
                    })
                }
                other => {
                    *state = other;
                    None
                }
            }
        }

        fn finish(&self, result: Option<AcquiredDrawable>) -> Option<AcquiredDrawable> {
            let mut state = self.state.lock();
            let unwanted = match std::mem::replace(&mut *state, State::Idle) {
                State::Acquiring { discard: true, .. } => result,
                State::Acquiring {
                    size,
                    discard: false,
                } => {
                    *state = State::Complete {
                        size,
                        drawable: result,
                    };
                    None
                }
                other => {
                    *state = other;
                    unreachable!("Acquisition owns the only transition out of Acquiring")
                }
            };
            drop(state);
            self.completed.notify_one();
            unwanted
        }

        pub(super) fn discard(&self) {
            let mut state = self.state.lock();
            if let State::Acquiring { discard, .. } = &mut *state {
                // Metal can't cancel the call. A new draw may still reclaim it.
                *discard = true;
            } else {
                let unused = std::mem::take(&mut *state);
                drop(state);
                drop(unused);
            }
        }

        pub(super) fn take_for_draw(
            &self,
            layer: &CAMetalLayer,
            presents_with_transaction: bool,
            cold_budget: Option<Duration>,
            spawn_worker: impl FnOnce(),
        ) -> Acquired {
            let size = layer.drawableSize();
            let mut state = self.state.lock();
            // A resize must cover the new bounds in this refresh, even if the
            // display link beats AppKit's transaction callback to the draw.
            let synchronous =
                presents_with_transaction || state.requested_size().is_some_and(|req| req != size);
            let cold = match &mut *state {
                State::Idle if synchronous => return Acquired::Synchronous,
                State::Idle => {
                    *state = State::Queued {
                        size,
                        layer: Layer(layer.retain()),
                    };
                    spawn_worker();
                    true
                }
                State::Acquiring { discard, .. } => std::mem::take(discard),
                State::Queued { .. } | State::Complete { .. } => false,
            };
            if synchronous {
                // Cancel queued work, but never race an acquisition already in Metal.
                while matches!(*state, State::Acquiring { .. }) {
                    self.completed.wait(&mut state);
                }
            } else {
                // Only wait after idle. A pending prefetch never blocks animation.
                if cold && let Some(budget) = cold_budget {
                    self.completed.wait_for(&mut state, budget);
                }
                if !matches!(*state, State::Complete { .. }) {
                    return Acquired::Pending;
                }
            }
            let taken = std::mem::take(&mut *state);
            drop(state);
            match taken {
                State::Complete {
                    drawable: Some(AcquiredDrawable(drawable)),
                    ..
                } => {
                    let texture = drawable.texture();
                    if texture.width() == size.width as usize
                        && texture.height() == size.height as usize
                    {
                        Acquired::Drawable(drawable)
                    } else {
                        Acquired::Synchronous
                    }
                }
                // Metal already attempted this frame. Don't pay a second timeout
                // during a transaction or keep retrying a static scene every tick.
                // The last image remains visible until the next invalidation.
                State::Complete { drawable: None, .. } => Acquired::Failed,
                State::Queued { .. } => Acquired::Synchronous,
                State::Idle | State::Acquiring { .. } => {
                    unreachable!("waited for completion; request cannot be discarded during a draw")
                }
            }
        }

        #[cfg(test)]
        pub(super) fn is_idle(&self) -> bool {
            matches!(*self.state.lock(), State::Idle)
        }

        #[cfg(test)]
        pub(super) fn is_failed(&self) -> bool {
            matches!(*self.state.lock(), State::Complete { drawable: None, .. })
        }
    }
}

use mailbox::Mailbox;

#[derive(Default)]
pub(crate) struct DrawableRequest {
    worker: OnceCell<DedicatedExecutor>,
    mailbox: Arc<Mailbox>,
}

impl DrawableRequest {
    fn spawn_worker(&self, executor: &BackgroundExecutor) {
        let worker = self.worker.get_or_init(|| {
            let worker = DedicatedExecutor::new(&executor.scheduler_executor());
            if !executor.is_test() {
                // HERDR: `gpui-pre-scheduler` 0.3.14 cannot name or prioritize a
                // dedicated thread, so its first task sets both.
                worker
                    .spawn(async {
                        // SAFETY: Both calls only affect the current thread, and the
                        // name is a valid C string.
                        unsafe {
                            libc::pthread_setname_np(c"gpui-metal-drawable".as_ptr());
                            libc::pthread_set_qos_class_self_np(
                                libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE,
                                0,
                            );
                        }
                    })
                    .detach();
            }
            worker
        });
        let mailbox = self.mailbox.clone();
        worker
            .spawn(async move {
                // Include the release of the layer and any unwanted drawable.
                autoreleasepool(move |_| {
                    if let Some(acquisition) = mailbox.begin() {
                        acquisition.run();
                    }
                });
            })
            .detach();
    }

    pub(crate) fn prefetch(&self, layer: &CAMetalLayer, executor: &BackgroundExecutor) {
        self.mailbox
            .queue_if_idle(layer, || self.spawn_worker(executor));
    }

    pub(crate) fn discard(&self) {
        self.mailbox.discard();
    }

    pub(crate) fn for_draw(
        &self,
        renderer: &MetalRenderer,
        executor: &BackgroundExecutor,
    ) -> Acquired {
        let layer = renderer.layer().expect("window renderer has a layer");
        let cold_budget = (!executor.is_test()).then_some(COLD_BUDGET);
        self.mailbox.take_for_draw(
            layer,
            renderer.presents_with_transaction(),
            cold_budget,
            || self.spawn_worker(executor),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{DevicePixels, TestAppContext, size};
    use objc2::Message;
    use objc2_foundation::NSSize;
    use objc2_metal::MTLTexture;

    #[gpui::test]
    fn drawable_lifecycle(cx: &mut TestAppContext) {
        let mut renderer = MetalRenderer::new(Default::default(), false, false).unwrap();
        renderer.update_drawable_size(size(DevicePixels(64), DevicePixels(64)));
        let layer = renderer.layer().unwrap().retain();
        let executor = &cx.background_executor;
        let request = DrawableRequest::default();
        let prefetch = || request.prefetch(&layer, executor);
        let draw = |renderer: &MetalRenderer| request.for_draw(renderer, executor);
        let resize = |width| layer.setDrawableSize(NSSize::new(width, 64.));
        let check_drawable = |renderer: &MetalRenderer, width| {
            let Acquired::Drawable(drawable) = draw(renderer) else {
                panic!("expected a drawable of width {width}");
            };
            assert_eq!(drawable.texture().width(), width);
        };

        // The first tick is too early. The next consumes the same request.
        prefetch();
        assert!(matches!(draw(&renderer), Acquired::Pending));
        cx.run_until_parked();
        check_drawable(&renderer, 64);

        // Resize both after the worker finishes and before it starts.
        prefetch();
        cx.run_until_parked();
        resize(80.);
        assert!(matches!(draw(&renderer), Acquired::Synchronous));
        prefetch();
        resize(96.);
        assert!(matches!(draw(&renderer), Acquired::Synchronous));
        prefetch();
        cx.run_until_parked();
        check_drawable(&renderer, 96);

        // Stand in for Metal returning nil. Report it once, then recover.
        prefetch();
        drop(request.mailbox.begin().unwrap());
        assert!(matches!(draw(&renderer), Acquired::Failed));
        assert!(matches!(draw(&renderer), Acquired::Pending));
        cx.run_until_parked();
        check_drawable(&renderer, 96);

        // Occlusion while inside Metal must discard the late result and
        // prevent a second acquisition until the first one returns.
        prefetch();
        let acquiring = request.mailbox.begin().unwrap();
        request.discard();
        prefetch();
        cx.run_until_parked();
        autoreleasepool(move |_| acquiring.run());
        assert!(request.mailbox.is_idle());

        renderer.set_presents_with_transaction(true);
        // Dropping an unfinished acquisition must publish failure, even for
        // a transaction. Check before drawing so a missing guard fails rather
        // than leaving the test waiting forever.
        prefetch();
        drop(request.mailbox.begin().unwrap());
        assert!(request.mailbox.is_failed());
        assert!(matches!(draw(&renderer), Acquired::Failed));

        prefetch();
        cx.run_until_parked();
        check_drawable(&renderer, 96);
        prefetch();
        cx.run_until_parked();
        resize(112.);
        assert!(matches!(draw(&renderer), Acquired::Synchronous));
        prefetch();
        assert!(matches!(draw(&renderer), Acquired::Synchronous));
        cx.run_until_parked();
        assert!(request.mailbox.is_idle());

        // AppKit stops the link before a transaction. Finish only after the
        // transaction reclaims the call. Both outcomes must wake the waiter.
        for fail in [false, true] {
            prefetch();
            let acquiring = request.mailbox.begin().unwrap();
            request.discard();
            let worker = std::thread::spawn(move || {
                while acquiring.is_discarded() {
                    std::thread::yield_now();
                }
                autoreleasepool(move |_| {
                    if fail {
                        drop(acquiring);
                    } else {
                        acquiring.run();
                    }
                });
            });
            if fail {
                assert!(matches!(draw(&renderer), Acquired::Failed));
            } else {
                check_drawable(&renderer, 112);
            }
            worker.join().unwrap();
        }
    }
}
