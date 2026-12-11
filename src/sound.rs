//! Attention sounds, as Herdr plays them: one when an agent needs you, one
//! when it finished while you weren't looking. Bundled sounds (Herdr's), or a
//! file from settings.json; played with whichever MP3-capable player exists
//! (Windows plays them itself).

use std::path::{Path, PathBuf};
#[cfg(not(windows))]
use std::process::Stdio;
#[cfg(not(windows))]
use std::time::{Duration, Instant};

const DONE: &[u8] = include_bytes!("../assets/sounds/done.mp3");
const BLOCKED: &[u8] = include_bytes!("../assets/sounds/request.mp3");

/// Players that decode MP3, tried in order (never bare `aplay`: it plays MP3 bytes as noise).
#[cfg(not(windows))]
const PLAYERS: &[(&str, &[&str])] = &[
    #[cfg(target_os = "macos")]
    ("afplay", &[]),
    ("paplay", &[]),
    ("pw-play", &[]),
    ("ffplay", &["-nodisp", "-autoexit", "-loglevel", "quiet"]),
    ("mpg123", &["-q"]),
    ("mpv", &["--no-video", "--really-quiet"]),
];
#[cfg(not(windows))]
const PLAYER_LIMIT: Duration = Duration::from_secs(15);

/// `done`, `blocked`, or a file (absolute, or relative to ~/.config/herdr-app). Off the UI thread.
pub fn play(sound: &str) {
    if std::env::var_os("HERDR_APP_NO_SOUND").is_some() {
        return;
    }
    let level = crate::settings::get().sounds.level();
    if level.is_some_and(|l| l <= 0.0) {
        return;
    }
    let sound = sound.to_owned();
    let attention = matches!(sound.as_str(), "done" | "blocked");
    // Settings are local to the UI thread; resolve them before handing playback off.
    let chosen = if attention { custom(&sound) } else { Some(resolve(&sound)) };
    std::thread::spawn(move || {
        if let Some(path) = chosen {
            match play_file(&path, level) {
                Ok(()) => return,
                Err(e) => tracing::warn!("sound {}: {e}", path.display()),
            }
        }
        // A custom attention sound that can't play (moved, other OS) falls back to the bundled one.
        if attention && let Err(e) = bundled(&sound).and_then(|p| play_file(&p, level)) {
            tracing::warn!("sound {sound}: {e}");
        }
    });
}

fn resolve(path: &str) -> PathBuf {
    let p = PathBuf::from(path);
    if p.is_absolute() { p } else { crate::mods::app_dir().join(p) }
}

/// The file settings.json names for `done` / `blocked`, if any.
fn custom(sound: &str) -> Option<PathBuf> {
    let s = crate::settings::get();
    let path = if sound == "done" { &s.sounds.done } else { &s.sounds.blocked };
    path.as_deref().filter(|p| !p.is_empty()).map(resolve)
}

/// The bundled sound, written once to a temp file players can open.
fn bundled(sound: &str) -> Result<PathBuf, String> {
    let (name, bytes) = if sound == "done" { ("done", DONE) } else { ("blocked", BLOCKED) };
    let path = std::env::temp_dir().join(format!("herdr-app-{}-{name}.mp3", std::process::id()));
    if !path.exists() {
        std::fs::write(&path, bytes).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    }
    Ok(path)
}

/// Windows plays MP3 itself (MCI): no player to find.
#[cfg(windows)]
fn play_file(path: &Path, level: Option<f32>) -> Result<(), String> {
    use std::sync::atomic::{AtomicU32, Ordering};
    use windows_sys::Win32::Media::Multimedia::mciSendStringW;
    static NEXT: AtomicU32 = AtomicU32::new(0);
    // Its own alias, so two sounds can overlap.
    let alias = format!("herdr{}", NEXT.fetch_add(1, Ordering::Relaxed));
    let mci = |cmd: String| {
        let wide: Vec<u16> = cmd.encode_utf16().chain([0]).collect();
        match unsafe { mciSendStringW(wide.as_ptr(), std::ptr::null_mut(), 0, std::ptr::null_mut()) } {
            0 => Ok(()),
            code => Err(format!("MCI error {code}")),
        }
    };
    mci(format!("open \"{}\" type mpegvideo alias {alias}", path.display()))?;
    // MCI volume runs 0..=1000.
    let volumed = match level {
        Some(l) => mci(format!("setaudio {alias} volume to {}", (l * 1000.0).round() as u32)),
        None => Ok(()),
    };
    let played = volumed.and_then(|()| mci(format!("play {alias} wait")));
    let _ = mci(format!("close {alias}"));
    played
}

/// The player's own volume flag for `level` (0.0..1.0), also at 1.0: PipeWire and PulseAudio
/// restore a level they stored for the player when no flag is given. Each player scales differently.
/// paplay and pw-play also get `state.restore-props=false`: WirePlumber would otherwise store the
/// level under the player's key and give it to the next stream with that key (other programs).
/// paplay's flag is on PulseAudio's cubic scale; pw-play's, ffplay's and mpg123's are linear, so
/// they get `level^3`. mpv's `--volume` is cubic already. afplay's scale is undocumented: unchanged.
#[cfg(not(windows))]
fn volume_args(program: &str, level: f32) -> Vec<String> {
    let scaled = |max: f32| (level * max).round() as u32;
    let scaled_cubic = |max: f32| (level.powi(3) * max).round() as u32;
    match program {
        "afplay" => vec!["-v".into(), format!("{level:.3}")],
        "paplay" => vec![
            format!("--volume={}", scaled(65536.0)),
            "--property=state.restore-props=false".into(),
        ],
        "pw-play" => vec![
            format!("--volume={:.6}", level.powi(3)),
            "-P".into(),
            "{ state.restore-props = false }".into(),
        ],
        "ffplay" => vec!["-volume".into(), scaled_cubic(100.0).to_string()],
        "mpg123" => vec!["-f".into(), scaled_cubic(32768.0).to_string()],
        "mpv" => vec![format!("--volume={}", scaled(100.0))],
        _ => Vec::new(),
    }
}

#[cfg(not(windows))]
fn play_file(path: &Path, level: Option<f32>) -> Result<(), String> {
    let mut errors = Vec::new();
    for (program, args) in PLAYERS {
        let mut args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
        if let Some(level) = level {
            args.extend(volume_args(program, level));
        }
        match run(program, &args, path) {
            Ok(()) => return Ok(()),
            Err(e) => errors.push(format!("{program}: {e}")),
        }
    }
    Err(format!("no MP3 player worked ({})", errors.join("; ")))
}

#[cfg(not(windows))]
fn run(program: &str, args: &[String], path: &Path) -> Result<(), String> {
    let mut cmd = crate::spawn::command(program);
    // pw-play reads a decimal --volume in the user's locale: "0.500" parses as 0 where the separator is ",".
    // LC_ALL overrides LC_NUMERIC, so it is the variable that always applies.
    if program == "pw-play" {
        cmd.env("LC_ALL", "C");
    }
    let mut child = cmd
        .args(args)
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => return Err(format!("exited with {status}")),
            Ok(None) if start.elapsed() > PLAYER_LIMIT => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("took too long".into());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(e) => return Err(e.to_string()),
        }
    }
}

#[cfg(all(test, not(windows)))]
mod tests {
    use super::volume_args;

    const NO_STORE_PA: &str = "--property=state.restore-props=false";
    const NO_STORE_PW: &str = "{ state.restore-props = false }";

    #[test]
    fn full_volume_is_passed_explicitly() {
        assert_eq!(volume_args("afplay", 1.0), ["-v", "1.000"]);
        assert_eq!(volume_args("paplay", 1.0), ["--volume=65536", NO_STORE_PA]);
        assert_eq!(volume_args("pw-play", 1.0), ["--volume=1.000000", "-P", NO_STORE_PW]);
        assert_eq!(volume_args("ffplay", 1.0), ["-volume", "100"]);
        assert_eq!(volume_args("mpg123", 1.0), ["-f", "32768"]);
        assert_eq!(volume_args("mpv", 1.0), ["--volume=100"]);
    }

    #[test]
    fn half_volume_uses_each_players_scale() {
        assert_eq!(volume_args("afplay", 0.5), ["-v", "0.500"]);
        assert_eq!(volume_args("paplay", 0.5), ["--volume=32768", NO_STORE_PA]);
        assert_eq!(volume_args("pw-play", 0.5), ["--volume=0.125000", "-P", NO_STORE_PW]);
        assert_eq!(volume_args("ffplay", 0.5), ["-volume", "13"]);
        assert_eq!(volume_args("mpg123", 0.5), ["-f", "4096"]);
        assert_eq!(volume_args("mpv", 0.5), ["--volume=50"]);
    }

    #[test]
    fn pw_play_gain_equals_paplay_gain_at_quarter_volume() {
        // PulseAudio cubic scale: (16384 / 65536)^3 = 0.015625, the gain pw-play gets as a linear value.
        assert_eq!(volume_args("paplay", 0.25)[0], "--volume=16384");
        assert_eq!(volume_args("pw-play", 0.25)[0], "--volume=0.015625");
    }

    #[test]
    fn linear_players_match_paplay_gain_at_quarter_volume() {
        // paplay 16384 is a gain of (16384 / 65536)^3 = 0.015625; mpg123 32768 * 0.015625 = 512.
        assert_eq!(volume_args("paplay", 0.25)[0], "--volume=16384");
        assert_eq!(volume_args("mpg123", 0.25), ["-f", "512"]);
        assert_eq!(volume_args("ffplay", 0.25), ["-volume", "2"]);
        assert_eq!(volume_args("mpv", 0.25), ["--volume=25"]);
    }

    #[test]
    fn near_silent_and_unknown_player() {
        assert_eq!(volume_args("paplay", 0.0), ["--volume=0", NO_STORE_PA]);
        assert_eq!(volume_args("pw-play", 0.0), ["--volume=0.000000", "-P", NO_STORE_PW]);
        assert_eq!(volume_args("mpv", 0.004), ["--volume=0"]);
        assert!(volume_args("unknown", 0.5).is_empty());
    }
}
