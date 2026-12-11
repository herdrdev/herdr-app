//! `herdr-app do <command> [--arg value ... | json]`, `herdr-app ls`, `herdr-app commands`
//! and `herdr-app status`: drive a running window from a shell (agents, tests)
//! over `$HERDR_APP_HOME/herdr-app.sock`, one JSON line each way.

use crate::mods::{self, Request};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
#[cfg(unix)]
use std::os::unix::net::{UnixListener, UnixStream};
#[cfg(windows)]
use uds_windows::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::time::Duration;

fn reply_timeout(cmd: &Value) -> Duration {
    if cmd.get("shot").is_some() {
        return Duration::from_secs(30);
    }
    if let Some(name) = cmd.get("do").and_then(Value::as_str) {
        let name = crate::keys::current(name);
        let action = name.split_once(':').map_or(name.as_str(), |(action, _)| action);
        if matches!(action, "space.new" | "tab.new" | "pane.split" | "terminal.open") {
            // Two folders, each with a possible shell fallback, at up to 10s per call.
            return Duration::from_secs(45);
        }
    }
    Duration::from_secs(5)
}

fn socket() -> PathBuf {
    mods::app_dir().join("herdr-app.sock")
}

/// Serves the socket for this window. A live socket means another window owns this home.
pub fn listen(tx: async_channel::Sender<Request>) {
    let path = socket();
    if UnixStream::connect(&path).is_ok() {
        tracing::warn!("another Herdr is serving {}; `herdr-app do` goes there", path.display());
        return;
    }
    let _ = std::fs::remove_file(&path);
    let listener = match UnixListener::bind(&path) {
        Ok(l) => l,
        Err(e) => return tracing::warn!("cannot serve {}: {e}", path.display()),
    };
    let _ = std::thread::Builder::new().name("herdr-app-control".into()).spawn(move || {
        for stream in listener.incoming().flatten() {
            let tx = tx.clone();
            std::thread::spawn(move || serve(stream, tx));
        }
    });
}

fn serve(stream: UnixStream, tx: async_channel::Sender<Request>) {
    let mut line = String::new();
    if BufReader::new(&stream).read_line(&mut line).is_err() {
        return;
    }
    let reply = match serde_json::from_str::<Value>(&line) {
        Ok(cmd) => {
            let timeout = reply_timeout(&cmd);
            let (reply_tx, reply_rx) = std::sync::mpsc::channel();
            let _ = tx.send_blocking(Request::Control { cmd, reply: reply_tx });
            reply_rx.recv_timeout(timeout).unwrap_or_else(|_| json!({ "error": "the window did not answer" }))
        }
        Err(e) => json!({ "error": format!("bad request: {e}") }),
    };
    let _ = (&stream).write_all(format!("{reply}\n").as_bytes());
}

/// One Herdr per home: a second launch brings the running window to the
/// front and quits. True when one is running (even one too busy to answer:
/// a second window would ring every alert twice).
pub fn raise_running() -> bool {
    raise_running_at(&socket())
}

fn raise_running_at(path: &std::path::Path) -> bool {
    let Ok(mut stream) = UnixStream::connect(path) else { return false };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    if stream.write_all(format!("{}\n", json!({ "raise": true })).as_bytes()).is_ok() {
        let _ = BufReader::new(&stream).read_line(&mut String::new());
    }
    true
}

/// The client side; returns the process exit code.
pub fn client(args: &[String]) -> i32 {
    if args == ["commands"] {
        println!("{}", serde_json::to_string_pretty(&crate::commands::listing()).unwrap());
        return 0;
    }
    let cmd = match args {
        [verb, rest @ ..] if verb == "shot" && rest.len() <= 1 => {
            let path = PathBuf::from(rest.first().map(String::as_str).unwrap_or("herdr-shot.png"));
            let path = match std::path::absolute(path) {
                Ok(path) => path,
                Err(e) => return fail(&format!("cannot resolve screenshot path: {e}")),
            };
            if path.extension().is_none_or(|ext| !ext.eq_ignore_ascii_case("png")) {
                return fail("screenshot path must end in .png");
            }
            json!({ "shot": path })
        },
        [verb] if verb == "status" => json!({ "status": true }),
        [verb] if verb == "ls" => json!({ "ls": true }),
        [verb, message] if verb == "feedback" => json!({ "do": "app.feedback", "args": { "message": message, "from": "agent" } }),
        [verb, command, rest @ ..] if verb == "do" => match parse_args(command, rest) {
            Ok(a) => json!({ "do": command, "args": a }),
            Err(e) => return fail(&e),
        },
        _ => return fail("usage: herdr-app ls | herdr-app commands | herdr-app status | herdr-app shot [file.png] | herdr-app do <command> [--arg value ... | json]"),
    };
    let mut stream = match UnixStream::connect(socket()) {
        Ok(s) => s,
        Err(_) if args.first().is_some_and(|v| v == "feedback") => {
            let body = crate::feedback::draft(&args[1], "", 0, "agent", "other");
            println!("{}", serde_json::to_string_pretty(&body).unwrap_or_default());
            eprintln!("Herdr must be open to review and send this feedback. Nothing was sent; core version and layout will reflect the open window.");
            return 1;
        }
        Err(e) => return fail(&format!("no Herdr window at {}: {e}", socket().display())),
    };
    let _ = stream.set_read_timeout(Some(reply_timeout(&cmd) + Duration::from_secs(5)));
    let mut line = String::new();
    if stream.write_all(format!("{cmd}\n").as_bytes()).is_err() || BufReader::new(&stream).read_line(&mut line).is_err() {
        return fail("the window hung up");
    }
    let reply: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
    if args.first().is_some_and(|v| v == "shot") {
        if let Some(error) = reply.get("error") {
            return fail(error.as_str().unwrap_or("screenshot failed"));
        }
        let Some(path) = reply.get("path").and_then(Value::as_str) else {
            return fail("the window returned no screenshot path");
        };
        println!("{path}");
    } else {
        println!("{}", serde_json::to_string_pretty(&reply).unwrap_or_default());
    }
    if reply.get("error").is_some() { 1 } else { 0 }
}

/// `--name api --argv '["pi"]'` (string arguments stay strings; JSON arguments
/// and unknown/mod commands parse JSON values), or one JSON object.
fn parse_args(command: &str, rest: &[String]) -> Result<Value, String> {
    match rest {
        [] => Ok(Value::Null),
        [raw] if raw.trim_start().starts_with('{') => serde_json::from_str(raw).map_err(|e| format!("args are not JSON: {e}")),
        _ => {
            let name = crate::keys::current(command);
            let action = name.split_once(':').map_or(name.as_str(), |(action, _)| action);
            let cmd = crate::commands::find(action);
            let mut out = serde_json::Map::new();
            let mut it = rest.iter();
            while let Some(flag) = it.next() {
                let key = flag.strip_prefix("--").ok_or_else(|| format!("expected --<arg>, got {flag:?}"))?;
                let value = it.next().ok_or_else(|| format!("--{key} needs a value"))?;
                let is_string = cmd
                    .and_then(|c| c.args.iter().find(|a| a.name == key))
                    .is_some_and(|a| a.kind == crate::commands::ArgKind::String);
                let v = if is_string {
                    Value::String(value.clone())
                } else {
                    serde_json::from_str::<Value>(value).ok().filter(|v| !v.is_string()).unwrap_or_else(|| Value::String(value.clone()))
                };
                out.insert(key.to_owned(), v);
            }
            Ok(Value::Object(out))
        }
    }
}

/// Encode before opening the destination: GPU errors must not truncate a good shot.
pub fn save_shot<C: gpui::AppContext>(
    window: gpui::AnyWindowHandle,
    cx: &mut C,
    path: &std::path::Path,
) -> anyhow::Result<()> {
    let image = window.render_current_to_image(cx)?;
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, image.width(), image.height());
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
        encoder.write_header()?.write_image_data(image.as_raw())?;
    }
    // A sibling temporary file keeps publication on the same filesystem.
    let temporary = path.with_file_name(format!(".herdr-shot-{}.png", std::process::id()));
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&temporary)?;
    let result = (|| -> anyhow::Result<()> {
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temporary, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

fn fail(message: &str) -> i32 {
    eprintln!("herdr-app: {message}");
    2
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flags(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn flag_values_that_parse_as_json_are_json() {
        let args = flags(&["--name", "eng-123", "--focus", "false", "--argv", r#"["claude"]"#]);
        assert_eq!(parse_args("space.new", &args).unwrap(), json!({ "name": "eng-123", "focus": false, "argv": ["claude"] }));
    }

    #[test]
    fn string_arguments_stay_strings_when_values_look_like_json() {
        assert_eq!(parse_args("terminal.send_key", &flags(&["--keys", "1"])).unwrap(), json!({ "keys": "1" }));
        assert_eq!(parse_args("terminal.send_key", &flags(&["--keys", "true"])).unwrap(), json!({ "keys": "true" }));
        assert_eq!(parse_args("terminal.send_key", &flags(&["--keys", "null"])).unwrap(), json!({ "keys": "null" }));
        assert_eq!(parse_args("terminal.send_key", &flags(&["--keys", "[1]"])).unwrap(), json!({ "keys": "[1]" }));
        assert_eq!(parse_args("terminal.send_key", &flags(&["--keys", "{}"])).unwrap(), json!({ "keys": "{}" }));
        assert_eq!(
            parse_args("space.new", &flags(&["--name", "1234", "--tab", "0", "--task", "42", "--focus", "false"])).unwrap(),
            json!({ "name": "1234", "tab": "0", "task": "42", "focus": false })
        );
        assert_eq!(parse_args("pane.rename", &flags(&["--pane", "10", "--name", "42"])).unwrap(), json!({ "pane": "10", "name": "42" }));
        assert_eq!(parse_args("space.rename", &flags(&["--id", "1", "--name", "true"])).unwrap(), json!({ "id": "1", "name": "true" }));
        assert_eq!(parse_args("tab.rename", &flags(&["--id", "2", "--name", "null"])).unwrap(), json!({ "id": "2", "name": "null" }));
        assert_eq!(parse_args("app.feedback", &flags(&["--message", "404"])).unwrap(), json!({ "message": "404" }));
    }

    #[test]
    fn json_arguments_and_per_command_overloads_keep_json_parsing() {
        assert_eq!(parse_args("space.close", &flags(&["--id", "123", "--confirmed", "true"])).unwrap(), json!({ "id": "123", "confirmed": true }));
        assert_eq!(parse_args("terminal.pin", &flags(&["--terminal", "1", "--pinned", "true"])).unwrap(), json!({ "terminal": "1", "pinned": true }));
        assert_eq!(parse_args("tab.move", &flags(&["--id", "9", "--index", "2", "--by", "-1"])).unwrap(), json!({ "id": "9", "index": 2, "by": -1 }));
        assert_eq!(parse_args("layout.resize", &flags(&["--id", "7", "--px", "240", "--weight", "0.5"])).unwrap(), json!({ "id": "7", "px": 240, "weight": 0.5 }));
        assert_eq!(
            parse_args("tab.new", &flags(&["--mod", "board", "--props", r#"{"filter":1}"#, "--focus", "true"])).unwrap(),
            json!({ "mod": "board", "props": { "filter": 1 }, "focus": true })
        );
        // `to` is an object on `terminal.select` and a string on `terminal.scroll` / `terminal.right_click`.
        assert_eq!(
            parse_args("terminal.select", &flags(&["--at", "cursor", "--to", r#"{"row":0,"col":5}"#, "--mode", "line"])).unwrap(),
            json!({ "at": "cursor", "to": { "row": 0, "col": 5 }, "mode": "line" })
        );
        assert_eq!(parse_args("terminal.select", &flags(&["--at", r#"{"row":1,"col":2}"#])).unwrap(), json!({ "at": { "row": 1, "col": 2 } }));
        assert_eq!(parse_args("terminal.scroll", &flags(&["--lines", "-5"])).unwrap(), json!({ "lines": -5 }));
        assert_eq!(parse_args("terminal.scroll", &flags(&["--pages", "0.5"])).unwrap(), json!({ "pages": 0.5 }));
        assert_eq!(parse_args("terminal.scroll", &flags(&["--to", "top"])).unwrap(), json!({ "to": "top" }));
        assert_eq!(parse_args("terminal.scroll", &flags(&["--to", "1"])).unwrap(), json!({ "to": "1" }));
        assert_eq!(parse_args("terminal.right_click", &flags(&["--to", "1"])).unwrap(), json!({ "to": "1" }));
    }

    #[test]
    fn aliases_shorthand_mod_commands_and_raw_json_behave_as_expected() {
        assert_eq!(parse_args("project.new", &flags(&["--name", "1234", "--focus", "false"])).unwrap(), json!({ "name": "1234", "focus": false }));
        assert_eq!(parse_args("space.new:work", &flags(&["--name", "123"])).unwrap(), json!({ "name": "123" }));
        assert_eq!(
            parse_args("mymod.action", &flags(&["--count", "3", "--enabled", "true", "--label", "hi", "--items", "[1,2]"])).unwrap(),
            json!({ "count": 3, "enabled": true, "label": "hi", "items": [1, 2] })
        );
        assert_eq!(parse_args("space.new", &flags(&[r#"{"name":"eng","focus":false}"#])).unwrap(), json!({ "name": "eng", "focus": false }));
        assert_eq!(parse_args("space.new", &[]).unwrap(), Value::Null);
        assert!(parse_args("space.new", &flags(&["name", "eng"])).is_err());
        assert!(parse_args("space.new", &flags(&["--name"])).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_second_launch_raises_the_running_window() {
        let dir = std::env::temp_dir().join(format!("herdr-app-raise-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("herdr-app.sock");
        // Nothing running: this launch opens its own window.
        assert!(!raise_running_at(&path));
        // One running: it gets asked to come to the front.
        let listener = UnixListener::bind(&path).unwrap();
        let asked = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut line = String::new();
            BufReader::new(&stream).read_line(&mut line).unwrap();
            (&stream).write_all(b"{\"ok\":true}\n").unwrap();
            serde_json::from_str::<Value>(&line).unwrap()
        });
        assert!(raise_running_at(&path));
        assert_eq!(asked.join().unwrap(), json!({ "raise": true }));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
