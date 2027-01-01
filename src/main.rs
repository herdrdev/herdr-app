// Windows: a window app, but tests inherit Cargo's console for their child processes.
#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

mod alert;
mod badge;
mod bench;
mod commands;
mod control;
mod core_bin;
mod files;
mod hc;
mod keys;
mod layout;
mod layout_sync;
mod links;
mod model;
mod mirror;
mod mirror_sync;
mod place;
mod persist;
#[cfg(any(target_os = "macos", test))]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod macos;
#[cfg(target_os = "macos")]
mod macos_check;
mod mods;
mod mod_files;
mod process_cwd;
mod programs;
mod project_mods;
mod remote_shell;
mod settings;
mod setup;
mod sound;
mod spawn;
mod sprites;
mod telemetry;
mod feedback;
mod terminal;
mod update;
mod update_notes;
mod vt;
mod win32_keys;
mod window;
mod wsl;

use gpui::*;

const PANIC_RECORD_LIMIT: usize = 64 * 1024;
const PANIC_THREAD_NAME_LIMIT: usize = 256;
static PANIC_LOG_TEMP_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn bound_panic_record(mut record: String) -> String {
    let content_limit = PANIC_RECORD_LIMIT - 1;
    if record.len() > content_limit {
        let mut boundary = content_limit;
        while !record.is_char_boundary(boundary) {
            boundary -= 1;
        }
        record.truncate(boundary);
    }
    record.push('\n');
    record
}

fn format_panic_record(payload: &str, location: &str, thread_name: &str) -> String {
    let mut message = payload.chars().take(8192).collect::<String>();
    if payload.chars().count() > 8192 { message.push_str("…"); }
    let thread_name = thread_name.chars().take(PANIC_THREAD_NAME_LIMIT).collect::<String>();
    let location = location.chars().take(2048).collect::<String>();
    let record = format!("timestamp: {:?}\nversion: {}\nthread: {}\nmessage: {}\nlocation: {}\nbacktrace:\n{}",
        std::time::SystemTime::now(), env!("CARGO_PKG_VERSION"), thread_name, message, location,
        std::backtrace::Backtrace::force_capture());
    bound_panic_record(record)
}

fn write_panic_record(path: &std::path::Path, record: &str) -> std::io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| std::path::Path::new("."));
    std::fs::create_dir_all(parent)?;
    let name = path.file_name().unwrap_or_else(|| std::ffi::OsStr::new("last-panic.log"));
    let temp = parent.join(format!(".{}.{}.{}.tmp", name.to_string_lossy(), std::process::id(),
        PANIC_LOG_TEMP_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    write_panic_record_via_temp(path, &temp, record)
}

fn write_panic_record_via_temp(path: &std::path::Path, temp: &std::path::Path, record: &str) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut options = std::fs::OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    { use std::os::unix::fs::OpenOptionsExt as _; options.mode(0o600); }
    let mut file = options.open(temp)?;
    let result = (|| {
        file.write_all(record.as_bytes())?;
        drop(file);
        std::fs::rename(&temp, path)
    })();
    if result.is_err() { let _ = std::fs::remove_file(temp); }
    result
}

fn install_panic_log_hook() {
    let log_path = mods::app_dir().join("last-panic.log");
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        previous(info);
        let payload = info.payload().downcast_ref::<&str>().copied()
            .or_else(|| info.payload().downcast_ref::<String>().map(String::as_str))
            .unwrap_or("non-string panic payload");
        let location = info.location().map_or_else(|| "<unknown>".to_owned(), |l| format!("{}:{}:{}", l.file(), l.line(), l.column()));
        let thread = std::thread::current();
        let record = format_panic_record(payload, &location, thread.name().unwrap_or("<unnamed>"));
        let _ = write_panic_record(&log_path, &record);
    }));
}

const HELP: &str = "\
herdr-app: the Herdr desktop app. With no arguments it opens the window.

Usage:
  herdr-app                        open the window
  herdr-app ls                     spaces, their tabs and terminals, in the open window
  herdr-app do <command> [args]    run a command: --name api --argv '[\"pi\"]', or one JSON object
  herdr-app feedback <text>        draft feedback for the person to review and send
  herdr-app commands               every command, its arguments, what it does
  herdr-app status                 what the window shows, and any errors
  herdr-app shot [file.png]        save the current window frame (default: herdr-shot.png)
  herdr-app check <mod folder>     load a mod once and report what's wrong
  herdr-app --skill                Agent Skill: driving the window, and where hc fits
  herdr-app --version

The terminals run in herdr-core (`hc`), which keeps them alive when the
window closes. `hc --help`: start, read, wait on and talk to terminals and
agents. The app shows them and arranges them in spaces and tabs.

Home: ~/.config/herdr-app (HERDR_APP_HOME picks another).
";

/// The folder tests put their scratch data in: `HERDR_TEST_TMPDIR` if set, else /var/tmp.
#[cfg(test)]
fn test_tmp() -> std::path::PathBuf {
    std::env::var_os("HERDR_TEST_TMPDIR").map_or_else(|| "/var/tmp".into(), Into::into)
}

/// A Windows window app has no console: answers to `herdr-app ls` and the
/// like go to the terminal it was started from. Output already piped (agents,
/// scripts) keeps its pipes.
#[cfg(windows)]
fn attach_console() {
    use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_OUTPUT_HANDLE};
    // Attaching would point the output at the console instead of the pipe or file.
    let out = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) };
    if out.is_null() || out == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
        unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
    }
}

fn link_check_path(args: &[String]) -> Option<&std::path::Path> {
    let mut paths = args.iter().filter(|arg| !matches!(arg.as_str(), "--print-spec" | "--watch" | "--dev"));
    let path = paths.next()?;
    (!path.starts_with('-') && paths.next().is_none()).then(|| std::path::Path::new(path))
}

fn prepare_wsl_check() -> Result<(), String> {
    if !cfg!(windows) || !settings::path().try_exists().map_err(|e| e.to_string())? { return Ok(()); }
    let Ok(choices) = settings::load_connection_choices() else { return Ok(()) };
    wsl::init(choices.wsl);
    if let Some(distro) = wsl::active() {
        // A check runs real mod operations. Never fall back to an unvalidated `hc`.
        let bin = core_bin::find(choices.core.as_deref())?.ok_or_else(|| format!("No guest herdr-core found in WSL ({distro}); install it in Setup before checking mods."))?;
        core_bin::use_core(bin);
    }
    Ok(())
}

fn main() {
    install_panic_log_hook();
    let args: Vec<String> = std::env::args().collect();
    #[cfg(target_os = "macos")]
    macos_check::startup(&args);
    #[cfg(windows)]
    if args.len() > 1 {
        attach_console();
    }
    // `herdr-app check <mod>` / `herdr-app types <mod>`: gpui-shell's own checker, with Herdr's module installed.
    if matches!(args.get(1).map(String::as_str), Some("check" | "types")) {
        if args[1] == "check" && let Err(error) = prepare_wsl_check() {
            eprintln!("herdr-app check: {error}");
            std::process::exit(1);
        }
        mods::install_check_policy();
        if args[1] == "check" && let Some(path) = link_check_path(&args[2..]) {
            let dir = if path.is_file() { path.parent().unwrap_or(path) } else { path };
            match mods::check_link_mod(dir) {
                Ok(true) if dir.join("link.js").is_file() && !dir.join("main.js").is_file() => {
                    println!("check passed: {}", dir.display());
                    return;
                }
                Ok(_) => {}
                Err(error) => {
                    eprintln!("herdr-app check: {error:#}");
                    std::process::exit(1);
                }
            }
        }
        herdr_shell::host::main_with_components(herdr_shell::FrozenComponentRegistry::default());
        return;
    }
    if matches!(args.get(1).map(String::as_str), Some("do" | "status" | "ls" | "commands" | "feedback" | "shot")) {
        std::process::exit(control::client(&args[1..]));
    }
    // Anything else from a shell answers in the shell; only a bare launch opens the window.
    match args.get(1).map(String::as_str) {
        // Already open on this home: that window comes to the front.
        None if control::raise_running() => return,
        None => {}
        Some("-h" | "--help" | "help") => return print!("{HELP}"),
        Some("--skill") => return print!("{}", include_str!("SKILL.md")),
        Some("-V" | "--version" | "version") => return println!("herdr-app {}", env!("CARGO_PKG_VERSION")),
        Some(other) => {
            eprint!("herdr-app: unknown argument {other:?}\n\n{HELP}");
            std::process::exit(2);
        }
    }

    #[cfg(target_os = "macos")]
    core_bin::fill_path();
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("HERDR_APP_LOG")
                // Keep gpui_shell=info for JS console logs (SCRIPT_TARGET = "gpui_shell::script").
                .unwrap_or_else(|_| "warn,herdr_app=info,herdr_shell=info,gpui_shell=info".into()),
        )
        .init();

    update::leave_install_folder();
    // A first start sizes the app to the screen and the system's text size.
    let fresh = !settings::path().exists();
    let person = settings::load_person();
    update::set_mode(settings::updates_setting(&person).unwrap_or_default());
    if update::apply_on_startup() {
        return;
    }

    telemetry::clock();
    // The core people installed; without one, the setup screen installs it.
    let choices = settings::load_connection_choices().unwrap_or_default();
    wsl::init(choices.wsl);
    let core: Result<std::sync::Arc<hc::Core>, setup::Need> = match core_bin::find(choices.core.as_deref()) {
        Err(error) => Err(setup::Need::Connect(error)),
        Ok(None) => Err(setup::Need::Install),
        Ok(Some(bin)) => {
            core_bin::use_core(bin);
            match hc::Core::connect() {
                // One that can't serve this app gets the screen that fixes it.
                Ok(core) => hc::check(&core.hello).map(|()| core).map_err(setup::Need::Fix),
                Err(e) => {
                    eprintln!("herdr-app: {e:#}");
                    Err(setup::Need::connection(e))
                }
            }
        }
    };
    #[cfg(target_os = "macos")]
    core_bin::install_cli_link();
    if let Ok(core) = &core {
        update::after_update(core.clone());
    }
    update::start();
    telemetry::start(settings::telemetry_setting(&person));
    bench::start();
    if let Err(e) = mods::write_workspace() {
        eprintln!("herdr-app: cannot write {}: {e}", mods::app_dir().display());
    }

    gpui_platform::application()
        // Mods run programs already; the user's own links (dotfiles, Nix) may point out.
        .with_assets(herdr_shell::AppAssets::new(mods::app_dir()).following_links())
        .run(move |cx| {
            cx.set_app_identity("dev.herdr.app", "Herdr");
            let fonts = settings::BUNDLED_FONTS.iter().map(|f| std::borrow::Cow::Borrowed(*f)).collect();
            if let Err(e) = cx.text_system().add_fonts(fonts) {
                tracing::warn!("bundled fonts not loaded: {e:#}");
            }
            settings::note_fonts(cx.text_system().all_font_names());
            settings::load_home_fonts(cx);
            mods::init(cx);
            // Not restarted for it: the update goes in when the app quits.
            cx.on_app_quit(|cx| {
                if let Some(active) = wsl::active()
                    && settings::load_connection_choices().is_ok_and(|choices| choices.wsl.as_deref() != Some(active))
                {
                    wsl::keep_awake(false);
                }
                let deadline = std::time::Instant::now() + std::time::Duration::from_millis(250);
                // Where the window was, for the next start (a quit never asks the window).
                for w in cx.windows() {
                    if let Some(w) = w.downcast::<window::AppWindow>() {
                        let _ = w.update(cx, |this, window, cx| {
                            this.drain_documents(window, cx);
                            this.close_mods_now(deadline, window, cx);
                            place::save(window, cx);
                        });
                    }
                }
                mods::finish_shared();
                telemetry::quit();
                let _ = update::apply(update::Apply::Automatic);
                async {}
            })
            .detach();
            #[cfg(target_os = "macos")]
            macos::init(cx);
            window::follow_notification_clicks(cx);
            if fresh {
                let width = cx.primary_display().map(|d| f32::from(d.bounds().size.width));
                let zoom = settings::first_zoom(width);
                if zoom != 1.0 {
                    let _ = settings::write_person(&settings::Person { zoom, ..Default::default() });
                }
            }
            let requests = mods::install_policy();
            if let Some(tx) = mods::request_sender() {
                control::listen(tx);
            }
            match core {
                Ok(core) => open_main(core, requests, cx),
                Err(need) => setup::open(need, requests, cx),
            }
        });
}

/// The main window, on a connected core.
pub fn open_main(core: std::sync::Arc<hc::Core>, requests: async_channel::Receiver<mods::Request>, cx: &mut App) {
            let (window_bounds, display_id) = place::initial(cx);
            let options = WindowOptions {
                window_bounds: Some(window_bounds),
                display_id,
                // macOS: always see-through, so a layout can draw its own title bar
                // live; the app drags the window (window/titlebar.rs).
                titlebar: Some(TitlebarOptions {
                    title: Some("Herdr".into()),
                    // Windows: hidden for good (it can't change live); the app draws it.
                    appears_transparent: cfg!(any(target_os = "macos", windows)),
                    traffic_light_position: cfg!(target_os = "macos").then(|| point(px(12.0), px(7.0))),
                }),
                app_owns_titlebar_drag: cfg!(target_os = "macos"),
                // Linux: open with the title bar the shipped layouts draw. Turning the
                // system's off on the first render, while KWin maps the window, shrinks
                // it to 20x20; turning it on later (a "system" layout) is fine.
                window_decorations: Some(WindowDecorations::Client),
                // Herdr Dev and other side-by-side builds get their own dock icon.
                app_id: Some(std::env::var("HERDR_APP_ID").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "herdr-app".into())),
                ..Default::default()
            };
            cx.open_window(options, |window, cx| cx.new(|cx| window::AppWindow::new(core, requests, window, cx)))
                .expect("cannot open the Herdr window");
            cx.activate(true);
}

#[cfg(test)]
mod panic_log_tests {
    use super::{
        PANIC_RECORD_LIMIT, bound_panic_record, format_panic_record, test_tmp,
        write_panic_record, write_panic_record_via_temp,
    };

    #[test]
    fn writes_bounded_panic_record_and_ignores_unwritable_directory() {
        let dir = test_tmp().join(format!("herdr-panic-log-{}-{:?}", std::process::id(), std::time::SystemTime::now()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("last-panic.log");
        let record = format_panic_record("example panic", "src/example.rs:12:3", "test-thread");
        assert!(record.len() <= PANIC_RECORD_LIMIT);
        assert!(record.ends_with('\n'));
        write_panic_record(&path, &record).unwrap();
        let written = std::fs::read_to_string(&path).unwrap();
        assert!(written.contains("message: example panic"));
        assert!(written.contains("location: src/example.rs:12:3"));
        assert!(written.contains("backtrace:"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let blocked = dir.join("file");
        std::fs::write(&blocked, "x").unwrap();
        assert!(write_panic_record(&blocked.join("last-panic.log"), &record).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn bounds_long_ascii_record_including_newline() {
        let record = bound_panic_record("x".repeat(PANIC_RECORD_LIMIT + 1));
        assert_eq!(record.len(), PANIC_RECORD_LIMIT);
        assert!(record.ends_with('\n'));
    }

    #[test]
    fn bounds_record_without_splitting_utf8() {
        let record = bound_panic_record(format!("{}é", "x".repeat(PANIC_RECORD_LIMIT - 2)));
        assert!(record.len() <= PANIC_RECORD_LIMIT);
        assert!(record.is_char_boundary(record.len()));
        assert!(record.ends_with('\n'));
        assert!(!record.contains('é'));
    }

    #[cfg(unix)]
    #[test]
    fn replaces_symlink_without_touching_its_target() {
        use std::os::unix::fs::symlink;
        let dir = test_tmp().join(format!("herdr-panic-link-{}-{:?}", std::process::id(), std::time::SystemTime::now()));
        std::fs::create_dir_all(&dir).unwrap();
        let sentinel = dir.join("sentinel");
        let path = dir.join("last-panic.log");
        std::fs::write(&sentinel, "keep me").unwrap();
        symlink(&sentinel, &path).unwrap();
        write_panic_record(&path, "replacement\n").unwrap();
        assert_eq!(std::fs::read_to_string(sentinel).unwrap(), "keep me");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "replacement\n");
        assert!(!std::fs::symlink_metadata(path).unwrap().file_type().is_symlink());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn preserves_existing_temp_sibling_when_exclusive_create_fails() {
        let dir = test_tmp().join(format!("herdr-panic-temp-{}-{:?}", std::process::id(), std::time::SystemTime::now()));
        std::fs::create_dir_all(&dir).unwrap();
        let destination = dir.join("last-panic.log");
        let temp = dir.join("existing-sibling.tmp");
        std::fs::write(&temp, "keep me").unwrap();
        assert!(write_panic_record_via_temp(&destination, &temp, "replacement\n").is_err());
        assert_eq!(std::fs::read_to_string(temp).unwrap(), "keep me");
        let _ = std::fs::remove_dir_all(dir);
    }
}
