//! `live_image(feed)`: a picture a mod keeps replacing, such as a simulator's screen.
//!
//! A feed holds only its newest frame. Frames come from the script (`put`) or
//! from a Unix socket read on a thread of its own (`connect`), so they never pass
//! through the script. A new frame redraws only the views showing the feed,
//! without running their script, and the frame it replaced leaves the sprite atlas.
//!
//! The socket protocol, one message per frame:
//!
//! ```text
//! u32 width, u32 height, u32 length   (little endian)
//! length bytes                        BGRA, tightly packed, when length == width * height * 4;
//!                                     otherwise an encoded image (PNG, JPEG, ...)
//! ```

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use gpui::{App, EntityId, RenderImage, Window};

/// Frames bigger than this are refused: 8K BGRA.
const MAX_BYTES: usize = 7680 * 4320 * 4;

/// The part of a feed its reader thread shares.
struct Shared {
    latest: Mutex<Option<Arc<RenderImage>>>,
    received: AtomicU64,
    closed: AtomicBool,
    /// Bounded to one: a wake already queued covers every frame behind it.
    wake: async_channel::Sender<()>,
    /// The connected socket, so releasing the feed can end a blocked read.
    stream: Mutex<Option<socket::Stream>>,
    /// Bumped by every `connect` and `disconnect`: a reader from an older one stops.
    connection: AtomicU64,
}

impl Shared {
    /// Ends the current connection and returns the next one's number.
    fn next_connection(&self) -> u64 {
        let n = self.connection.fetch_add(1, Ordering::SeqCst) + 1;
        if let Some(stream) = self.stream.lock().unwrap().take() {
            socket::close(stream);
        }
        n
    }

    fn publish(&self, frame: RenderImage) {
        *self.latest.lock().unwrap() = Some(Arc::new(frame));
        self.received.fetch_add(1, Ordering::Relaxed);
        let _ = self.wake.try_send(());
    }
}

struct Feed {
    shared: Arc<Shared>,
    /// Taken by the task that redraws viewers, started when the feed is first shown.
    wake: Option<async_channel::Receiver<()>>,
    task: Option<gpui::Task<()>>,
    viewers: HashSet<EntityId>,
    /// The frame the views last drew: dropped from the atlas when replaced.
    shown: Option<Arc<RenderImage>>,
    shown_count: u64,
}

thread_local! {
    static FEEDS: RefCell<HashMap<u64, Feed>> = RefCell::new(HashMap::new());
    static NEXT: Cell<u64> = const { Cell::new(1) };
    /// Frames of feeds released where no `App` was at hand, freed from the atlas at the next show.
    static PENDING_DROPS: RefCell<Vec<Arc<RenderImage>>> = const { RefCell::new(Vec::new()) };
}

/// Ends its feed when dropped. The entity record behind a script's `LiveImage` holds one.
pub(crate) struct FeedGuard(u64);

impl FeedGuard {
    pub(crate) fn new() -> Self {
        Self(create())
    }

    pub(crate) fn id(&self) -> u64 {
        self.0
    }
}

impl Drop for FeedGuard {
    fn drop(&mut self) {
        release(self.0, None);
    }
}

/// How many feeds are alive (tests).
#[allow(dead_code)]
pub(crate) fn live_count() -> usize {
    FEEDS.with(|f| f.borrow().len())
}

pub(crate) fn create() -> u64 {
    let id = NEXT.with(|n| {
        let id = n.get();
        n.set(id + 1);
        id
    });
    let (tx, rx) = async_channel::bounded(1);
    let shared = Arc::new(Shared {
        latest: Mutex::new(None),
        received: AtomicU64::new(0),
        closed: AtomicBool::new(false),
        wake: tx,
        stream: Mutex::new(None),
        connection: AtomicU64::new(0),
    });
    FEEDS.with(|f| {
        f.borrow_mut().insert(
            id,
            Feed {
                shared,
                wake: Some(rx),
                task: None,
                viewers: HashSet::new(),
                shown: None,
                shown_count: 0,
            },
        )
    });
    id
}

fn shared(id: u64) -> Result<Arc<Shared>, String> {
    FEEDS
        .with(|f| f.borrow().get(&id).map(|feed| feed.shared.clone()))
        .ok_or_else(|| "this LiveImage has been released".to_owned())
}

/// Raw pixels from the script: `bgra` (GPUI's own order, copied once) or `rgba`.
pub(crate) fn put_raw(id: u64, bytes: &[u8], width: u32, height: u32, rgba: bool) -> Result<(), String> {
    let shared = shared(id)?;
    let frame = raw_frame(bytes.to_vec(), width, height, rgba)?;
    shared.publish(frame);
    Ok(())
}

/// An encoded image from the script (PNG, JPEG, ...), decoded off the main thread.
pub(crate) fn put_encoded(id: u64, bytes: Vec<u8>) -> Result<(), String> {
    let shared = shared(id)?;
    std::thread::Builder::new()
        .name("live-image-decode".into())
        .spawn(move || match decode(&bytes) {
            Ok(frame) => shared.publish(frame),
            Err(error) => tracing::warn!("live image: {error}"),
        })
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Reads frames from the Unix socket at `path` on a thread of its own, and
/// reconnects while the feed lives, until `disconnect` or another `connect`.
pub(crate) fn connect(id: u64, path: String) -> Result<(), String> {
    let shared = shared(id)?;
    let connection = shared.next_connection();
    socket::read(shared, PathBuf::from(path), connection)
}

/// Stops reading the socket; the newest frame stays shown.
pub(crate) fn disconnect(id: u64) {
    if let Ok(shared) = shared(id) {
        shared.next_connection();
    }
}

/// Whether the feed has a frame to show (tests).
#[allow(dead_code)]
pub(crate) fn has_frame(id: u64) -> bool {
    shared(id).is_ok_and(|shared| shared.latest.lock().unwrap().is_some())
}

/// Rust's standard library has no Unix sockets on Windows, so `connect` is refused there.
#[cfg(unix)]
mod socket {
    use super::*;
    use std::io::Read;
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    pub(super) type Stream = UnixStream;

    pub(super) fn close(stream: Stream) {
        let _ = stream.shutdown(std::net::Shutdown::Both);
    }

    impl Shared {
        /// Whether a reader of `connection` should go on.
        fn current(&self, connection: u64) -> bool {
            !self.closed.load(Ordering::Relaxed) && self.connection.load(Ordering::SeqCst) == connection
        }
    }

    /// Reads and reconnects until `connection` is replaced or the feed is released.
    pub(super) fn read(shared: Arc<Shared>, path: PathBuf, connection: u64) -> Result<(), String> {
        std::thread::Builder::new()
            .name("live-image-socket".into())
            .spawn(move || {
                let mut warned = false;
                while shared.current(connection) {
                    match UnixStream::connect(&path) {
                        Ok(stream) => {
                            warned = false;
                            *shared.stream.lock().unwrap() = stream.try_clone().ok();
                            // Released or disconnected between connecting and storing the stream:
                            // nobody else will shut it down.
                            if !shared.current(connection) {
                                close(stream);
                                return;
                            }
                            if let Err(error) = read_frames(stream, &shared)
                                && shared.current(connection)
                            {
                                tracing::info!("live image {}: {error}", path.display());
                            }
                            if shared.current(connection) {
                                *shared.stream.lock().unwrap() = None;
                            }
                        }
                        Err(error) if !warned => {
                            warned = true;
                            tracing::info!("live image {}: {error}; retrying", path.display());
                        }
                        Err(_) => {}
                    }
                    std::thread::sleep(Duration::from_millis(250));
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    fn read_frames(mut stream: UnixStream, shared: &Shared) -> std::io::Result<()> {
        let mut header = [0u8; 12];
        loop {
            stream.read_exact(&mut header)?;
            let word = |i: usize| u32::from_le_bytes(header[i..i + 4].try_into().unwrap());
            let (width, height, len) = (word(0), word(4), word(8) as usize);
            if len > MAX_BYTES {
                return Err(std::io::Error::other(format!("frame of {len} bytes is too big")));
            }
            let mut bytes = vec![0u8; len];
            stream.read_exact(&mut bytes)?;
            let frame = if len == width as usize * height as usize * 4 {
                raw_frame(bytes, width, height, false)
            } else {
                decode(&bytes)
            };
            match frame {
                Ok(frame) => shared.publish(frame),
                Err(error) => tracing::warn!("live image: {error}"),
            }
        }
    }
}

#[cfg(not(unix))]
mod socket {
    use super::*;

    pub(super) type Stream = std::convert::Infallible;

    pub(super) fn close(stream: Stream) {
        match stream {}
    }

    pub(super) fn read(_: Arc<Shared>, _: PathBuf, _: u64) -> Result<(), String> {
        Err("LiveImage.connect() needs a Unix socket, which this platform doesn't have; use put()".to_owned())
    }
}

fn raw_frame(mut bytes: Vec<u8>, width: u32, height: u32, rgba: bool) -> Result<RenderImage, String> {
    let want = width as usize * height as usize * 4;
    if width == 0 || height == 0 || bytes.len() != want || want > MAX_BYTES {
        return Err(format!("{width}x{height} needs {want} bytes of pixels, got {}", bytes.len()));
    }
    if rgba {
        for pixel in bytes.chunks_exact_mut(4) {
            pixel.swap(0, 2);
        }
    }
    let buffer = image::RgbaImage::from_raw(width, height, bytes).ok_or("bad pixel buffer")?;
    Ok(RenderImage::new([image::Frame::new(buffer)]))
}

fn decode(bytes: &[u8]) -> Result<RenderImage, String> {
    let mut data = image::load_from_memory(bytes).map_err(|e| e.to_string())?.into_rgba8();
    for pixel in data.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    Ok(RenderImage::new([image::Frame::new(data)]))
}

/// The feed's newest frame for the view being drawn. The view is woken by later
/// frames, and the frame this one replaced leaves the atlas.
pub(crate) fn show(id: u64, window: &mut Window, cx: &mut App) -> Option<Arc<RenderImage>> {
    let view = window.current_view();
    let mut stale = None;
    let frame = FEEDS.with(|f| {
        let mut feeds = f.borrow_mut();
        let feed = feeds.get_mut(&id)?;
        feed.viewers.insert(view);
        if let Some(rx) = feed.wake.take() {
            feed.task = Some(cx.spawn(async move |cx| {
                while rx.recv().await.is_ok() {
                    // Taken, not copied: a view still showing the feed adds itself back when it
                    // draws (show), so views that stopped showing it drop out.
                    let viewers = FEEDS.with(|f| f.borrow_mut().get_mut(&id).map(|feed| std::mem::take(&mut feed.viewers).into_iter().collect::<Vec<_>>()));
                    let Some(viewers) = viewers else { break };
                    cx.update(|cx| {
                        for view in viewers {
                            cx.notify(view);
                        }
                    });
                }
            }));
        }
        let latest = feed.shared.latest.lock().unwrap().clone();
        let changed = match (&feed.shown, &latest) {
            (Some(a), Some(b)) => !Arc::ptr_eq(a, b),
            (None, None) => false,
            _ => true,
        };
        if changed {
            stale = std::mem::replace(&mut feed.shown, latest.clone());
            feed.shown_count += 1;
        }
        latest
    });
    if let Some(stale) = stale {
        cx.drop_image(stale, Some(window));
    }
    for orphan in PENDING_DROPS.with(|p| std::mem::take(&mut *p.borrow_mut())) {
        cx.drop_image(orphan, Some(window));
    }
    frame
}

/// `[received, shown]` since the feed was made.
pub(crate) fn stats(id: u64) -> Vec<f64> {
    FEEDS.with(|f| {
        f.borrow().get(&id).map_or_else(Vec::new, |feed| {
            vec![feed.shared.received.load(Ordering::Relaxed) as f64, feed.shown_count as f64]
        })
    })
}

/// Ends the feed: its reader stops, its last frame leaves the atlas.
pub(crate) fn release(id: u64, cx: Option<&mut App>) -> bool {
    let Some(feed) = FEEDS.with(|f| f.borrow_mut().remove(&id)) else {
        return false;
    };
    feed.shared.closed.store(true, Ordering::Relaxed);
    if let Some(stream) = feed.shared.stream.lock().unwrap().take() {
        socket::close(stream);
    }
    if let Some(frame) = feed.shown {
        match cx {
            Some(cx) => cx.drop_image(frame, None),
            None => PENDING_DROPS.with(|p| p.borrow_mut().push(frame)),
        }
    }
    true
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::io::Read;
    use std::os::unix::net::UnixListener;
    use std::time::{Duration, Instant};

    #[test]
    fn dropping_the_guard_stops_the_reader() {
        let path = format!("/tmp/hli-{}-drop.sock", std::process::id());
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let guard = FeedGuard::new();
        connect(guard.id(), path.clone()).unwrap();
        let (mut stream, _) = listener.accept().unwrap();
        assert_eq!(live_count(), 1);
        drop(guard);
        assert_eq!(live_count(), 0);
        // macOS refuses the option (EINVAL) once the peer has shut down: fine, the read below answers.
        let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
        let mut byte = [0u8; 1];
        assert_eq!(stream.read(&mut byte).unwrap(), 0, "the reader closed its end");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn disconnect_keeps_the_frame_and_closes_the_socket() {
        use std::io::Write;
        let path = format!("/tmp/hli-{}-disc.sock", std::process::id());
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let guard = FeedGuard::new();
        let id = guard.id();
        connect(id, path.clone()).unwrap();
        let (mut stream, _) = listener.accept().unwrap();
        let mut frame = Vec::new();
        for word in [2u32, 2, 16] {
            frame.extend_from_slice(&word.to_le_bytes());
        }
        frame.extend_from_slice(&[0x80; 16]);
        stream.write_all(&frame).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while stats(id).first() != Some(&1.0) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(stats(id).first(), Some(&1.0), "the frame arrived");
        disconnect(id);
        let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
        let mut byte = [0u8; 1];
        assert_eq!(stream.read(&mut byte).unwrap_or(0), 0, "the reader closed its end");
        assert!(has_frame(id), "the newest frame stays");
        connect(id, path.clone()).unwrap();
        listener.set_nonblocking(false).unwrap();
        let (_again, _) = listener.accept().expect("connect() reads again");
        drop(guard);
        let _ = std::fs::remove_file(&path);
    }
}
