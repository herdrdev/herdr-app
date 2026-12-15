//! A Mac cannot wait for its own exit. Run a short-lived, non-GUI child
//! from this same executable, before GPUI's normal quit. No PID is signalled.
use super::*;
use std::ffi::CString;
use std::fs::File;
use std::io;
use std::os::fd::AsFd;
use std::os::unix::{fs::MetadataExt, process::CommandExt};
use std::sync::OnceLock;

const HANDOFF: &str = "--mac-update-handoff";
const CHECK: &str = "--mac-check-replacement";
const TIMEOUT: Duration = Duration::from_secs(15);

#[derive(serde::Serialize, serde::Deserialize, PartialEq, Eq)]
struct Identity {
    exe: PathBuf,
    device: u64,
    inode: u64,
}

impl Identity {
    fn read(exe: &Path) -> io::Result<Self> {
        let file = exe.symlink_metadata()?;
        if !file.is_file() || exe.canonicalize()? != exe {
            return Err(io::Error::other(format!("not a regular installed executable: {}", exe.display())));
        }
        Ok(Self { exe: exe.to_owned(), device: file.dev(), inode: file.ino() })
    }

    fn matches_file(&self, file: &File) -> io::Result<bool> {
        let meta = file.metadata()?;
        Ok(meta.dev() == self.device && meta.ino() == self.inode)
    }

    fn recheck(&self) -> io::Result<()> {
        if Self::read(&self.exe)? != *self {
            return Err(io::Error::other(format!("{} changed; reopen Megamind and retry", self.exe.display())));
        }
        Ok(())
    }
}

// Capture at root discovery, not after an external installer might have
// replaced the file underneath the running desktop.
static ORIGINAL: OnceLock<io::Result<Identity>> = OnceLock::new();

pub(super) fn remember(exe: &Path) {
    ORIGINAL.get_or_init(|| Identity::read(exe));
}

fn native_bundle(root: &Path) -> io::Result<Identity> {
    let plist = root.join("Contents/Info.plist");
    let matches = |key: &str, expected: &str| {
        Command::new("/usr/bin/plutil").args(["-extract", key, "raw", "-o", "-"]).arg(&plist)
            .output().is_ok_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == expected)
    };
    if !matches("CFBundleIdentifier", "br.com.ogtecnologia.megamind") || !matches("CFBundleExecutable", "Megamind")
        || root.join("Contents/Frameworks/Electron Framework.framework").try_exists()?
    {
        return Err(io::Error::other(format!("cannot confirm native Megamind at {}; quit and move the previous app manually before retrying", root.display())));
    }
    Identity::read(&exe_in(root))
}

// Darwin libproc: query references to this exact file, not a name, argv,
// bundle ID or process tree. Even an ambiguous reference blocks the swap.
fn in_use(exe: &Path) -> io::Result<bool> {
    unsafe extern "C" {
        fn proc_listpidspath(kind: u32, info: u32, path: *const libc::c_char, flags: u32, buffer: *mut libc::c_void, size: i32) -> i32;
    }
    const PROC_ALL_PIDS: u32 = 1;
    const EXCLUDE_EVTONLY: u32 = 2;
    let path = CString::new(exe.as_os_str().as_encoded_bytes())?;
    let mut pids = [0i32; 32];
    let size = std::mem::size_of_val(&pids) as i32;
    // SAFETY: NUL-terminated path and a writable, aligned buffer of `size` bytes.
    let bytes = unsafe { proc_listpidspath(PROC_ALL_PIDS, 0, path.as_ptr(), EXCLUDE_EVTONLY, pids.as_mut_ptr().cast(), size) };
    if bytes < 0 { return Err(io::Error::last_os_error()); }
    let width = std::mem::size_of::<i32>();
    if bytes >= size || bytes as usize % width != 0 {
        return Err(io::Error::other("incomplete executable reference check"));
    }
    Ok(pids[..bytes as usize / width].iter().any(|&pid| pid != std::process::id() as i32))
}

// getppid follows the actual parent relationship, not a reusable PID.
fn parent_running(expected: i32, actual: i32) -> io::Result<bool> {
    match actual {
        1 if expected > 1 => Ok(false), // reparented to launchd
        pid if pid == expected && pid > 1 => Ok(true),
        _ => Err(io::Error::other("unexpected updater parent; reopen Megamind and retry")),
    }
}

fn wait_for_exit(old: &Identity, timeout: Duration, mut busy: impl FnMut() -> io::Result<bool>) -> io::Result<()> {
    let deadline = Instant::now() + timeout;
    loop {
        old.recheck()?;
        let waiting = busy()?;
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::Error::new(io::ErrorKind::TimedOut, format!("could not confirm exit for {}. Quit Megamind normally (⌘Q), then retry the update. Leave herdr-core and terminals running.", old.exe.display())));
        }
        if !waiting { return old.recheck(); }
        std::thread::sleep(remaining.min(Duration::from_millis(200)));
    }
}

fn check_replacement(path: &Path) -> io::Result<()> {
    let old = native_bundle(path)?;
    let mut prompted = false;
    wait_for_exit(&old, TIMEOUT, || {
        let busy = in_use(&old.exe)?;
        if busy && !prompted {
            eprintln!("Quit Megamind normally (⌘Q) to continue installing; waiting up to 15 seconds.");
            prompted = true;
        }
        Ok(busy)
    })
}

#[derive(serde::Serialize, serde::Deserialize)]
pub(super) enum Launch { Quit, Restart, Startup }

#[derive(serde::Serialize, serde::Deserialize)]
struct Job {
    parent: i32,
    old: Identity,
    update: Option<(String, UpdateMode, Identity)>,
    launch: Launch,
}

pub(super) fn schedule(update: Option<(&str, UpdateMode)>, launch: Launch) -> io::Result<()> {
    let root = root();
    let exe = relaunch_exe(root.clone(), None).ok_or_else(|| io::Error::other("cannot locate Megamind"))?.canonicalize()?;
    let old = Identity::read(&exe)?;
    if !matches!(ORIGINAL.get(), Some(Ok(id)) if id == &old) {
        return Err(io::Error::other("Megamind installation changed; quit and reopen it before updating"));
    }
    let update = if let Some((version, mode)) = update {
        let root = root.as_deref().ok_or_else(|| io::Error::other("missing installed bundle"))?;
        if native_bundle(root)? != old { return Err(io::Error::other("unexpected installed executable")); }
        Some((version.to_owned(), mode, native_bundle(&beside(root, ".new"))?))
    } else { None };
    // Pin the old file across spawn. A path or PID supplied on argv alone
    // must never authorize a swap.
    let pinned = File::open(&exe)?;
    if !old.matches_file(&pinned)? { return Err(io::Error::other("Megamind changed before handoff")); }
    let job = Job { parent: std::process::id() as i32, old, update, launch };
    Command::new(exe).arg(HANDOFF).arg(serde_json::to_string(&job)?)
        .stdin(pinned).stdout(Stdio::null()).process_group(0).spawn()?;
    Ok(())
}

pub(super) fn restart() -> io::Result<()> {
    let mut state = UPDATER.state.lock().unwrap();
    if state.applied { return Ok(()); } // app.update already scheduled the one restart
    let mode = state.mode;
    if let Some(root) = checks_app()
        && apply_ready(&root, &mut state, disabled_by_env(), Apply::Automatic, |v| schedule(Some((v, mode)), Launch::Restart))?
    {
        return Ok(());
    }
    schedule(None, Launch::Restart)?;
    state.applied = true; // don't race a second helper in on_app_quit
    Ok(())
}

fn finish(job: Job) -> io::Result<()> {
    let root = root();
    let pinned = File::from(io::stdin().as_fd().try_clone_to_owned()?);
    if !job.old.matches_file(&pinned)? || std::env::current_exe()?.canonicalize()? != job.old.exe {
        return Err(io::Error::other("updater executable moved; reopen Megamind and retry"));
    }
    wait_for_exit(&job.old, TIMEOUT, || {
        if parent_running(job.parent, unsafe { libc::getppid() })? { return Ok(true); }
        if job.update.is_some() { in_use(&job.old.exe) } else { Ok(false) }
    })?;
    if let Some((version, mode, staged)) = &job.update {
        let root = root.as_deref().ok_or_else(|| io::Error::other("missing installed bundle"))?;
        if native_bundle(root)? != job.old || native_bundle(&beside(root, ".new"))? != *staged
            || verified_stage(root).as_ref() != Some(version)
        {
            return Err(io::Error::other("installed or staged Megamind changed; reopen and check for updates"));
        }
        staged.recheck()?;
        if in_use(&job.old.exe)? { return Err(io::Error::other("Megamind is in use again; quit it normally and retry")); }
        job.old.recheck()?;
        swap(root)?;
        mark_updated(*mode);
    }
    // exec releases the old executable even before Launch Services reopens us.
    match (job.launch, root) {
        (Launch::Quit, _) => Ok(()),
        (Launch::Restart, Some(bundle)) => {
            let mut open = Command::new("/usr/bin/open");
            if let Some(value) = std::env::var_os("HERDR_APP_NO_UPDATE") {
                let mut assignment = std::ffi::OsString::from("HERDR_APP_NO_UPDATE=");
                assignment.push(value);
                open.arg("--env").arg(assignment);
            }
            Err(open.arg(bundle).stdin(Stdio::null()).exec())
        }
        _ => {
            let mut cmd = Command::new(job.old.exe);
            if let Some((version, ..)) = job.update { cmd.env("HERDR_APP_UPDATE_EXPECTED", version); }
            Err(cmd.stdin(Stdio::null()).exec())
        }
    }
}

/// Private modes run before control sockets, GUI, core or terminal setup.
pub(crate) fn helper(args: &[String]) {
    let Some(flag) = args.get(1).map(String::as_str) else { return };
    let result = match (flag, args.get(2)) {
        (CHECK, Some(path)) => check_replacement(Path::new(path)),
        (HANDOFF, Some(json)) => serde_json::from_str(json).map_err(io::Error::other).and_then(finish),
        _ => return,
    };
    if let Err(error) = result {
        let message = format!("Megamind update stopped: {error}. Check the installation, then reopen Megamind and retry.");
        eprintln!("{message}");
        if flag == HANDOFF {
            let _ = std::fs::write(crate::mods::app_dir().join("update-error.log"), message);
        }
        std::process::exit(1);
    }
    std::process::exit(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_reparenting_confirms_exit() {
        assert!(parent_running(42, 42).unwrap());
        assert!(!parent_running(42, 1).unwrap());
        assert!(parent_running(42, 43).is_err());
        assert!(parent_running(1, 1).is_err());
    }

    #[test]
    fn timeout_probe_error_and_changed_file_block_replacement() {
        let dir = std::env::temp_dir().canonicalize().unwrap().join(format!("mm-guard-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let exe = dir.join("fixture");
        let pinned = File::create(&exe).unwrap();
        let old = Identity::read(&exe).unwrap();
        assert!(old.matches_file(&pinned).unwrap());
        let mut observations = [true, false].into_iter();
        wait_for_exit(&old, TIMEOUT, || Ok(observations.next().unwrap())).unwrap();
        assert_eq!(observations.len(), 0);
        let error = wait_for_exit(&old, Duration::ZERO, || Ok(true)).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(error.to_string().contains("Quit Megamind normally"));
        assert!(wait_for_exit(&old, TIMEOUT, || Err(io::Error::other("unknown"))).is_err());
        assert!(wait_for_exit(&old, TIMEOUT, || {
            std::fs::rename(&exe, dir.join("moved"))?;
            File::create(&exe)?;
            Ok(false)
        }).is_err());
        assert!(!old.matches_file(&File::open(&exe).unwrap()).unwrap());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
