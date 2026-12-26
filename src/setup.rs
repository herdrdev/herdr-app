//! The frame's core screens, shown instead of the main window until a core
//! that can serve this app runs:
//! - none found (core_bin.rs): install it for me (the core's own installer),
//!   or point at one;
//! - too old (or missing a method the app calls): update it (`hc update`,
//!   terminals kept);
//! - a newer generation than this app speaks: update the app.
//! Then the main window opens.

use crate::hc::{Core, Mismatch};
use crate::mods::Request;
use crate::settings::{self, color as c};
use gpui::prelude::FluentBuilder as _;
use gpui::*;
use std::path::PathBuf;
use std::sync::Arc;

const ICON: &[u8] = include_bytes!("../assets/icons/herdr-ui-icon-clean.png");
#[cfg(not(windows))]
const APP_INSTALL: &str = "curl -fsSL https://releases.herdr.dev/app/install.sh | sh";
#[cfg(windows)]
const APP_INSTALL: &str = "powershell -c \"irm https://releases.herdr.dev/app/install.ps1 | iex\"";
const LINUX_CORE_INSTALL: &str = "curl -fsSL https://releases.herdr.dev/core/install.sh | sh";
#[cfg(not(windows))]
const CORE_INSTALL: &str = LINUX_CORE_INSTALL;
#[cfg(windows)]
const CORE_INSTALL: &str = "powershell -c \"irm https://releases.herdr.dev/core/install.ps1 | iex\"";
const CORE_PLACE: &str = if cfg!(windows) { r"%LOCALAPPDATA%\Programs\herdr-core" } else { "~/.local/bin" };

/// What's missing before the main window can open.
pub enum Need {
    Install,
    Connect(String),
    Fix(Mismatch),
}

impl Need {
    pub fn connection(error: anyhow::Error) -> Self {
        match error.downcast_ref::<crate::hc::ConnectError>() {
            Some(error) => Self::Connect(error.to_string()),
            None => Self::Install,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Need, RemoteFormKind, format_remote_fix_command, remote_form_from_choices};
    use crate::settings::{ConnectionChoices, RemoteEntry, RemoteEntryError};

    #[test]
    fn unreadable_core_connections_offer_installation_instead_of_retry() {
        let error = anyhow::anyhow!("bad hello reply from core: EOF");
        assert!(matches!(Need::connection(error), Need::Install));
    }

    #[test]
    fn structured_core_errors_keep_the_recovery_hint_and_retry() {
        let message = "the core pipe cannot be accessed\n\ntry again without elevation";
        let error = anyhow::Error::new(crate::hc::ConnectError(message.into())).context("connecting");
        assert!(matches!(Need::connection(error), Need::Connect(text) if text == message));
    }

    #[test]
    fn remote_fix_command_formats_ssh_and_docker_targets() {
        let ssh = RemoteEntry::Ssh {
            name: "prod".into(),
            host: "example.com".into(),
            port: 2222,
            user: "alice".into(),
            key: "~/.ssh/id_rsa".into(),
        };
        assert_eq!(format_remote_fix_command(&ssh), "ssh -p 2222 alice@example.com hc update");

        let docker_no_user = RemoteEntry::Docker {
            name: "dev".into(),
            container: "dev-box".into(),
            user: None,
        };
        assert_eq!(format_remote_fix_command(&docker_no_user), "docker exec -i dev-box hc update");

        let docker_with_user = RemoteEntry::Docker {
            name: "dev".into(),
            container: "dev-box".into(),
            user: Some("1000:1000".into()),
        };
        assert_eq!(format_remote_fix_command(&docker_with_user), "docker exec -i -u 1000:1000 dev-box hc update");
    }

    #[test]
    fn remote_form_prefills_active_and_malformed_docker_entries() {
        let choices = ConnectionChoices {
            remotes: vec![RemoteEntry::Docker {
                name: "dev".into(),
                container: "dev-box".into(),
                user: Some("alice".into()),
            }],
            active_remote: Some("dev".into()),
            ..Default::default()
        };
        let (form, editing) = remote_form_from_choices(&choices, &Need::Connect("failed".into()));
        assert_eq!(form.kind, RemoteFormKind::Docker);
        assert_eq!(form.name, "dev");
        assert_eq!(form.container, "dev-box");
        assert_eq!(form.docker_user, "alice");
        assert_eq!(editing.as_deref(), Some("dev"));

        let err_choices = ConnectionChoices {
            remote_errors: vec![RemoteEntryError {
                raw_name: Some("broken-doc".into()),
                raw_value: serde_json::json!({"kind": "docker", "name": "broken-doc", "container": "-bad", "user": "1000"}),
                detail: "invalid container".into(),
            }],
            active_remote: Some("broken-doc".into()),
            ..Default::default()
        };
        let (err_form, err_editing) = remote_form_from_choices(&err_choices, &Need::Connect("Active remote 'broken-doc' is invalid".into()));
        assert_eq!(err_form.kind, RemoteFormKind::Docker);
        assert_eq!(err_form.name, "broken-doc");
        assert_eq!(err_form.container, "-bad");
        assert_eq!(err_form.docker_user, "1000");
        assert_eq!(err_editing.as_deref(), Some("broken-doc"));
    }
}

enum State {
    Ready,
    Busy(&'static str),
    Failed(String),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum RemoteFormKind {
    #[default]
    Ssh,
    Docker,
}

#[derive(Clone, Default)]
struct RemoteForm {
    kind: RemoteFormKind,
    name: String,
    host: String,
    port: String,
    user: String,
    key: String,
    container: String,
    docker_user: String,
    error: Option<String>,
}

pub struct Setup {
    need: Need,
    state: State,
    requests: Option<async_channel::Receiver<Request>>,
    icon: Arc<Image>,
    remote_form: Option<RemoteForm>,
    remote_editing: Option<String>,
    name_input: Option<Entity<gpui_base::input::InputState>>,
    host_input: Option<Entity<gpui_base::input::InputState>>,
    port_input: Option<Entity<gpui_base::input::InputState>>,
    user_input: Option<Entity<gpui_base::input::InputState>>,
    key_input: Option<Entity<gpui_base::input::InputState>>,
    container_input: Option<Entity<gpui_base::input::InputState>>,
    docker_user_input: Option<Entity<gpui_base::input::InputState>>,
}

pub fn open(need: Need, requests: async_channel::Receiver<Request>, cx: &mut App) {
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(620.0), px(520.0)), cx))),
        titlebar: Some(TitlebarOptions { title: Some("Herdr".into()), ..Default::default() }),
        app_id: Some("herdr-app".into()),
        ..Default::default()
    };
    let icon = Arc::new(Image::from_bytes(ImageFormat::Png, ICON.to_vec()));
    cx.open_window(options, |_, cx| cx.new(|_| Setup {
        need,
        state: State::Ready,
        requests: Some(requests),
        icon,
        remote_form: None,
        remote_editing: None,
        name_input: None,
        host_input: None,
        port_input: None,
        user_input: None,
        key_input: None,
        container_input: None,
        docker_user_input: None,
    }))
        .expect("cannot open the Herdr window");
    cx.activate(true);
}

impl Setup {
    /// All discovery, version probes and connection handshakes run off the UI thread.
    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.run("Connecting to herdr-core…", || Ok((None, None)), window, cx);
    }

    /// Runs `work` and reconnects off the UI thread, then applies the result once.
    fn run(&mut self, label: &'static str, work: impl FnOnce() -> Result<(Option<PathBuf>, Option<String>), String> + Send + 'static, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.state, State::Busy(_)) { return; }
        self.state = State::Busy(label);
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx.background_executor().spawn(async move {
                work().map(|(bin, warning)| {
                    let res = connect(bin);
                    match res {
                        Ok((core, target)) => (Ok((core, target)), warning),
                        Err(need) => (Err(need), warning),
                    }
                })
            }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                match result {
                    Ok((Ok((core, target)), warning)) => {
                        crate::remote::publish_connection_atomic(&core, target);
                        let Some(requests) = this.requests.take() else { return; };
                        window.remove_window();
                        crate::open_main(core, requests, cx);
                        if let Some(error) = warning {
                            crate::mods::request(Request::OpenOverlay {
                                id: crate::mods::new_overlay_id(),
                                spec: serde_json::json!({
                                    "kind": "toast",
                                    "notification": {
                                        "title": "Core choice could not be saved",
                                        "body": format!("Herdr is using the selected core for this launch. {error}"),
                                        "level": "warning",
                                    }
                                }),
                            });
                        }
                        return;
                    }
                    Ok((Err(need), warning)) => {
                        this.need = need;
                        this.state = warning.map_or(State::Ready, State::Failed);
                    }
                    Err(error) => this.state = State::Failed(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn install(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.run("Installing herdr-core…", || crate::core_bin::install().map(|bin| (Some(bin), None)), window, cx);
    }

    fn update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Remote core: run hc update over SSH, not local. Fail closed if remote expected but not valid.
        match settings::load_connection_choices() {
            Ok(choices) => {
                if let Some(err) = &choices.active_remote_error {
                    self.state = State::Failed(format!("Cannot update: active remote invalid: {}", err.detail));
                    cx.notify();
                    return;
                }
                if let Some(name) = choices.active_remote.as_deref() {
                    if let Some(entry) = choices.remotes.iter().find(|r| r.name() == name).cloned() {
                        self.run("Updating remote herdr-core…", move || {
                            let transport = entry.kind();
                            let mut cmd = crate::remote::remote_command(&entry, &["update".into(), "--json".into()]).map_err(|e| e.to_string())?;
                            let out = cmd.output().map_err(|e| format!("cannot run {transport}: {e}"))?;
                            if !out.status.success() {
                                let err: serde_json::Value = serde_json::from_slice(&out.stderr).unwrap_or_default();
                                let msg = err.pointer("/error/message").and_then(|v| v.as_str()).unwrap_or("remote update failed");
                                return Err(msg.to_owned());
                            }
                            Ok((None, None))
                        }, window, cx);
                        return;
                    } else {
                        // active_remote set but entry missing (malformed or not found) -> fail closed
                        self.state = State::Failed(format!("Cannot update: active remote '{}' not found or invalid", name));
                        cx.notify();
                        return;
                    }
                }
            },
            Err(e) => {
                // Settings cannot be read; check if active_remote was intended (raw has key)
                if let Ok(text) = std::fs::read_to_string(settings::path()) {
                    if let Ok(raw) = serde_json::from_str::<serde_json::Value>(&text) {
                        if raw.get("active_remote").is_some() {
                            self.state = State::Failed(format!("Cannot update: settings error: {e}"));
                            cx.notify();
                            return;
                        }
                    }
                }
            }
        }
        self.run("Updating herdr-core… your terminals keep running.", || crate::core_bin::update().map(|_| (None, None)), window, cx);
    }

    fn choose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.state, State::Busy(_)) { return; }
        self.state = State::Busy("Choosing herdr-core…");
        cx.notify();
        let paths = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Use this herdr-core".into()) });
        cx.spawn_in(window, async move |this, cx| {
            let paths = paths.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.state = State::Ready;
                cx.notify();
                let Ok(Ok(Some(paths))) = paths else { return; };
                let Some(bin) = paths.into_iter().next() else { return; };
                this.run("Checking herdr-core…", move || choose_core(bin).map(|(bin, warning)| (Some(bin), warning)), window, cx);
            });
        })
        .detach();
    }

    fn use_windows(&mut self, cx: &mut Context<Self>) {
        if let Err(e) = settings::clear_wsl() {
            self.state = State::Failed(format!("Cannot save settings: {e}"));
            cx.notify();
            return;
        }
        if !crate::update::relaunch() {
            self.state = State::Failed("Cannot restart Herdr. Close and reopen it to continue without WSL.".into());
            cx.notify();
            return;
        }
        cx.quit();
    }

    fn open_remote_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (form, editing) = if let Ok(choices) = settings::load_connection_choices() {
            remote_form_from_choices(&choices, &self.need)
        } else {
            (RemoteForm { port: "22".into(), ..Default::default() }, None)
        };
        // Init InputStates with current form values
        let mk_input = |val: &str, placeholder: &str, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| {
                let mut s = gpui_base::input::InputState::new(window, cx).placeholder(placeholder);
                if !val.is_empty() { s.set_value(gpui::SharedString::from(val.to_owned()), window, cx); }
                s
            })
        };
        self.name_input = Some(mk_input(&form.name, "e.g. prod", window, cx));
        self.host_input = Some(mk_input(&form.host, "example.com", window, cx));
        self.port_input = Some(mk_input(&form.port, "22", window, cx));
        self.user_input = Some(mk_input(&form.user, "alice", window, cx));
        self.key_input = Some(mk_input(&form.key, "~/.ssh/id_rsa", window, cx));
        self.container_input = Some(mk_input(&form.container, "dev-box", window, cx));
        self.docker_user_input = Some(mk_input(&form.docker_user, "alice or 1000:1000", window, cx));
        self.remote_form = Some(form);
        self.remote_editing = editing;
        cx.notify();
    }

    fn set_remote_kind(&mut self, kind: RemoteFormKind, cx: &mut Context<Self>) {
        if let Some(form) = &mut self.remote_form {
            if form.kind != kind {
                form.kind = kind;
                form.error = None;
                cx.notify();
            }
        }
    }

    fn browse_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let prompt = cx.prompt_for_paths(gpui::PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Select SSH key".into()) });
        cx.spawn_in(window, async move |this, cx| {
            let paths = prompt.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let Ok(Ok(Some(paths))) = paths {
                    if let Some(path) = paths.into_iter().next() {
                        let val = path.to_string_lossy().into_owned();
                        if let Some(form) = &mut this.remote_form { form.key = val.clone(); }
                        if let Some(input) = &this.key_input { let v: gpui::SharedString = val.clone().into(); input.update(cx, |s, cx| s.set_value(v.clone(), window, cx)); }
                    }
                }
                cx.notify();
            });
        }).detach();
    }

    fn save_remote(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Sync form from InputStates before validation
        if let Some(form) = &mut self.remote_form {
            if let Some(s) = &self.name_input { form.name = s.read(cx).value().to_string(); }
            if let Some(s) = &self.host_input { form.host = s.read(cx).value().to_string(); }
            if let Some(s) = &self.port_input { form.port = s.read(cx).value().to_string(); }
            if let Some(s) = &self.user_input { form.user = s.read(cx).value().to_string(); }
            if let Some(s) = &self.key_input { form.key = s.read(cx).value().to_string(); }
            if let Some(s) = &self.container_input { form.container = s.read(cx).value().to_string(); }
            if let Some(s) = &self.docker_user_input { form.docker_user = s.read(cx).value().to_string(); }
        }
        let Some(form) = self.remote_form.clone() else { return };
        // Validation mirroring settings.rs: check whitespace before trim, port empty -> 22
        let validate = || -> Result<settings::RemoteEntry, String> {
            if form.name != form.name.trim() { return Err("name must not have leading or trailing whitespace".into()); }
            let entry = match form.kind {
                RemoteFormKind::Ssh => {
                    if form.host != form.host.trim() { return Err("host must not have leading or trailing whitespace".into()); }
                    if form.user != form.user.trim() { return Err("user must not have leading or trailing whitespace".into()); }
                    if form.key != form.key.trim() { return Err("key must not have leading or trailing whitespace".into()); }
                    let port: u16 = if form.port.trim().is_empty() { 22 } else { form.port.trim().parse().map_err(|_| "port must be 1-65535".to_owned())? };
                    settings::RemoteEntry::Ssh {
                        name: form.name.trim().to_owned(),
                        host: form.host.trim().to_owned(),
                        port,
                        user: form.user.trim().to_owned(),
                        key: form.key.trim().to_owned(),
                    }
                }
                RemoteFormKind::Docker => {
                    if form.container != form.container.trim() { return Err("container must not have leading or trailing whitespace".into()); }
                    if !form.docker_user.is_empty() && form.docker_user != form.docker_user.trim() {
                        return Err("user must not have leading or trailing whitespace".into());
                    }
                    let container = form.container.trim().to_owned();
                    let name = if form.name.trim().is_empty() { container.clone() } else { form.name.trim().to_owned() };
                    let user = if form.docker_user.is_empty() { None } else { Some(form.docker_user.clone()) };
                    settings::RemoteEntry::Docker { name, container, user }
                }
            };
            settings::validate_remote_entry(&entry).map(|_| entry)
        };
        let entry = match validate() {
            Ok(e) => e,
            Err(msg) => {
                if let Some(f) = &mut self.remote_form { f.error = Some(msg); }
                cx.notify();
                return;
            }
        };
        self.state = State::Busy("Saving remote…");
        cx.notify();
        let editing = self.remote_editing.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx.background_executor().spawn(async move {
                // Single CAS that validates destination and commits rename + active choice together
                settings::save_remote_and_activate(editing.as_deref(), &entry)?;
                Ok::<(), std::io::Error>(())
            }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                match result {
                    Ok(()) => {
                        if !crate::update::relaunch() {
                            this.state = State::Failed("Cannot restart Herdr. Close and reopen it.".into());
                            cx.notify();
                            return;
                        }
                        window.remove_window();
                        cx.quit();
                    },
                    Err(e) => { this.state = State::Failed(format!("Cannot save: {e}")); cx.notify(); },
                }
            });
        }).detach();
    }

    fn clear_remote(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if let Err(e) = settings::set_active_remote(None) {
            self.state = State::Failed(format!("Cannot clear: {e}"));
            cx.notify();
            return;
        }
        self.run("Connecting…", || Ok((None, None)), _window, cx);
    }

    fn cancel_remote_form(&mut self, cx: &mut Context<Self>) {
        self.remote_form = None;
        self.remote_editing = None;
        cx.notify();
    }

    fn remote_field(&self, label: &str, value: &str, placeholder: &str, _on_change: impl Fn(&str, &mut Window, &mut Context<Self>) + 'static) -> impl IntoElement {
        div().flex().flex_col().gap(px(4.0))
            .child(div().text_size(px(12.0)).text_color(c("muted")).child(label.to_owned()))
            .child(div().px(px(10.0)).py(px(8.0)).bg(c("input")).rounded(px(6.0)).border_1().border_color(c("border"))
                .child(if value.is_empty() { placeholder.to_owned() } else { value.to_owned() }).text_color(if value.is_empty() { c("dim") } else { c("foreground") }))
    }

    fn remote_fix_command(&self) -> Option<(String, bool)> {
        let choices = settings::load_connection_choices().ok()?;
        let name = choices.active_remote.as_deref()?;
        let entry = choices.remotes.iter().find(|r| r.name() == name)?;
        Some((format_remote_fix_command(entry), entry.is_docker()))
    }

    /// Title, what's going on, and the line under the buttons.
    fn words(&self) -> (String, String, String) {
        let wsl = crate::wsl::active();
        let (place, installer) = if wsl.is_some() { ("~/.local/bin", LINUX_CORE_INSTALL) } else { (CORE_PLACE, CORE_INSTALL) };
        // Remote Fix takes precedence over WSL, but not for Newer (requires Herdr update, not core)
        if let Need::Fix(mismatch) = &self.need {
            if !matches!(mismatch, Mismatch::Newer { .. }) {
                if let Some((cmd, is_docker)) = self.remote_fix_command() {
                    return if is_docker {
                        (
                            "Remote herdr-core needs update".into(),
                            "The container core is too old or incompatible. Update it inside the container.".into(),
                            format!("Run on the host: {cmd}"),
                        )
                    } else {
                        (
                            "Remote herdr-core needs update".into(),
                            "The remote core is too old or incompatible. Update it on the remote host.".into(),
                            format!("Run on the remote: {cmd} (copy includes -p/-i when needed)"),
                        )
                    };
                }
            }
        }
        match &self.need {
            Need::Install => (
                match wsl {
                    Some(d) => format!("Herdr needs herdr-core in {d}"),
                    None => "Herdr needs herdr-core".into(),
                },
                match wsl {
                    Some(d) => format!("herdr-core runs your terminals and agents, and keeps them alive when this window closes. Herdr couldn't find it in WSL ({d})."),
                    None => "herdr-core runs your terminals and agents, and keeps them alive when this window closes. Herdr couldn't find it on this computer.".into(),
                },
                format!("Install it for me puts it in {place} (with hc), like its own installer: {installer}"),
            ),
            Need::Connect(error) => (
                wsl.map_or_else(|| "Herdr can't connect to herdr-core".into(), |d| format!("Herdr can't reach WSL ({d}) or its herdr-core")),
                error.clone(),
                "Once you've resolved this, try again.".into(),
            ),
            Need::Fix(Mismatch::TooOld { have, need }) => (
                "Herdr needs a newer herdr-core".into(),
                format!("Yours is {have}; this Herdr needs {need} or newer. Updating keeps your terminals running."),
                "Or update it yourself: hc update".into(),
            ),
            Need::Fix(Mismatch::Missing(methods)) => (
                "Herdr needs a newer herdr-core".into(),
                format!("Your herdr-core can't do everything this Herdr needs ({}). Updating keeps your terminals running.", methods.join(", ")),
                "Or update it yourself: hc update".into(),
            ),
            Need::Fix(Mismatch::Newer { generation }) => (
                "This Herdr is older than your herdr-core".into(),
                format!("Your herdr-core speaks a newer protocol (generation {generation}) than this Herdr understands. Update Herdr; your terminals keep running."),
                format!("Update Herdr: {APP_INSTALL}"),
            ),
        }
    }
}

fn remote_form_from_raw(obj: &serde_json::Map<String, serde_json::Value>) -> RemoteForm {
    if obj.get("kind").and_then(|v| v.as_str()) == Some("docker") {
        RemoteForm {
            kind: RemoteFormKind::Docker,
            name: obj.get("name").and_then(|v| v.as_str()).unwrap_or("").to_owned(),
            port: "22".into(),
            container: obj.get("container").and_then(|v| v.as_str()).unwrap_or("").to_owned(),
            docker_user: obj.get("user").and_then(|v| v.as_str()).unwrap_or("").to_owned(),
            ..Default::default()
        }
    } else {
        RemoteForm {
            kind: RemoteFormKind::Ssh,
            name: obj.get("name").and_then(|v| v.as_str()).unwrap_or("").to_owned(),
            host: obj.get("host").and_then(|v| v.as_str()).unwrap_or("").to_owned(),
            port: obj.get("port").and_then(|v| v.as_u64()).map(|n| n.to_string()).unwrap_or_else(|| "22".to_owned()),
            user: obj.get("user").and_then(|v| v.as_str()).unwrap_or("").to_owned(),
            key: obj.get("key").and_then(|v| v.as_str()).unwrap_or("").to_owned(),
            ..Default::default()
        }
    }
}

fn remote_form_from_choices(choices: &settings::ConnectionChoices, need: &Need) -> (RemoteForm, Option<String>) {
    if let Some(active) = choices.active_remote.as_deref() {
        if let Some(entry) = choices.remotes.iter().find(|r| r.name() == active) {
            let form = match entry {
                settings::RemoteEntry::Ssh { name, host, port, user, key } => RemoteForm {
                    kind: RemoteFormKind::Ssh,
                    name: name.clone(),
                    host: host.clone(),
                    port: port.to_string(),
                    user: user.clone(),
                    key: key.clone(),
                    ..Default::default()
                },
                settings::RemoteEntry::Docker { name, container, user } => RemoteForm {
                    kind: RemoteFormKind::Docker,
                    name: name.clone(),
                    port: "22".into(),
                    container: container.clone(),
                    docker_user: user.clone().unwrap_or_default(),
                    ..Default::default()
                },
            };
            return (form, Some(active.to_owned()));
        }
        if let Some(err) = choices.remote_errors.iter().find(|e| e.raw_name.as_deref() == Some(active))
            && let Some(obj) = err.raw_value.as_object()
        {
            return (remote_form_from_raw(obj), Some(active.to_owned()));
        }
        return (RemoteForm { port: "22".into(), ..Default::default() }, Some(active.to_owned()));
    } else {
        let need_str = match need { Need::Connect(s) => s.as_str(), _ => "" };
        for err in &choices.remote_errors {
            if let Some(raw_name) = &err.raw_name
                && need_str.contains(raw_name)
                && let Some(obj) = err.raw_value.as_object()
            {
                return (remote_form_from_raw(obj), Some(raw_name.clone()));
            }
        }
    }
    (RemoteForm { port: "22".into(), ..Default::default() }, None)
}

fn format_remote_fix_command(entry: &settings::RemoteEntry) -> String {
    match entry {
        settings::RemoteEntry::Ssh { host, port, user, key, .. } => {
            let mut cmd = String::from("ssh");
            if key != "~/.ssh/id_rsa" && !key.is_empty() {
                let expanded = crate::remote::expand_tilde(key);
                let key_display = crate::remote::quote_remote_arg(&expanded);
                cmd.push_str(&format!(" -i {key_display}"));
            }
            if *port != 22 {
                cmd.push_str(&format!(" -p {port}"));
            }
            cmd.push_str(&format!(" {user}@{host} hc update"));
            cmd
        }
        settings::RemoteEntry::Docker { container, user, .. } => {
            let mut cmd = String::from("docker exec -i");
            if let Some(u) = user.as_deref().filter(|s| !s.is_empty()) {
                cmd.push_str(&format!(" -u {}", crate::remote::quote_remote_arg(u)));
            }
            cmd.push_str(&format!(" {} hc update", crate::remote::quote_remote_arg(container)));
            cmd
        }
    }
}

/// Blocking setup work, shared by retry, install, update and file selection.
fn connect(bin: Option<PathBuf>) -> Result<(Arc<Core>, crate::remote::ConnectedTarget), Need> {
    if let Some(bin) = bin {
        crate::core_bin::use_core(bin);
        let core = Core::connect().map_err(Need::connection)?;
        crate::hc::check(&core.hello).map_err(Need::Fix)?;
        return Ok((core, crate::remote::ConnectedTarget::Local));
    }
    crate::remote::connect_target()
}

fn choose_core(bin: PathBuf) -> Result<(PathBuf, Option<String>), String> {
    let bin = PathBuf::from(crate::wsl::linux_path_if_active(&bin)?);
    let version = if crate::wsl::active().is_some() {
        crate::wsl::version(&bin)?
    } else {
        crate::core_bin::version(&bin)
    };
    if version.is_none() {
        return Err(format!("{} isn't herdr-core (it should answer `--version` with `hc …`)", bin.display()));
    }
    let warning = settings::remember_core(&bin.to_string_lossy()).err().map(|e| format!("Cannot save settings: {e}"));
    Ok((bin, warning))
}

fn button(id: &'static str, label: &'static str, primary: bool) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(38.0))
        .px(px(18.0))
        .flex()
        .items_center()
        .rounded(px(9.0))
        .cursor_pointer()
        .text_size(px(14.0))
        .font_weight(FontWeight::SEMIBOLD)
        .when(primary, |d| d.bg(c("accent")).text_color(c("accent_foreground")).hover(|s| s.opacity(0.9)))
        .when(!primary, |d| d.border_1().border_color(c("border")).text_color(c("foreground")).hover(|s| s.bg(c("raised"))))
        .child(label)
}

impl Render for Setup {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = matches!(self.state, State::Busy(_));
        // Remote form takes over the whole view
        if let Some(form) = &self.remote_form {
            let kind = form.kind;
            let err = form.error.clone();
            let name_input = self.name_input.clone();
            let host_input = self.host_input.clone();
            let port_input = self.port_input.clone();
            let user_input = self.user_input.clone();
            let key_input = self.key_input.clone();
            let container_input = self.container_input.clone();
            let docker_user_input = self.docker_user_input.clone();
            let kind_tab = |id: &'static str, label: &'static str, target: RemoteFormKind| {
                let active = kind == target;
                div()
                    .id(id)
                    .flex_1()
                    .h(px(30.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.0))
                    .text_size(px(13.0))
                    .font_weight(FontWeight::MEDIUM)
                    .cursor_pointer()
                    .when(active, |d| d.bg(c("raised")).text_color(c("foreground")))
                    .when(!active, |d| d.text_color(c("muted")).hover(|s| s.bg(c("hover"))))
                    .when(!busy, |d| d.on_click(cx.listener(move |this, _, _, cx| this.set_remote_kind(target, cx))))
                    .child(label)
            };
            let subtitle = if kind == RemoteFormKind::Docker {
                "Connect to herdr-core inside a running local Docker container via docker exec -i."
            } else {
                "Enter SSH details for the remote herdr-core. Uses BatchMode, accept-new host key, and keepalive."
            };
            let mut body = div().w(px(520.0)).flex().flex_col().gap(px(12.0))
                .child(div().text_size(px(18.0)).font_weight(FontWeight::SEMIBOLD).child("Connect to a remote core"))
                .child(div().flex().gap(px(4.0)).p(px(3.0)).rounded(px(8.0)).bg(c("input"))
                    .child(kind_tab("setup-kind-ssh", "SSH", RemoteFormKind::Ssh))
                    .child(kind_tab("setup-kind-docker", "Docker", RemoteFormKind::Docker)))
                .child(div().text_size(px(13.0)).text_color(c("muted")).child(subtitle));
            if kind == RemoteFormKind::Docker {
                body = body
                    .child(div().flex().flex_col().gap(px(4.0))
                        .child(div().text_size(px(12.0)).text_color(c("muted")).child("Container"))
                        .child(container_input.map(|s| gpui_base::input::Input::new(&s).into_any_element()).unwrap_or_else(|| div().child("").into_any_element())))
                    .child(div().flex().flex_col().gap(px(4.0))
                        .child(div().text_size(px(12.0)).text_color(c("muted")).child("User (optional)"))
                        .child(docker_user_input.map(|s| gpui_base::input::Input::new(&s).into_any_element()).unwrap_or_else(|| div().child("").into_any_element())))
                    .child(div().flex().flex_col().gap(px(4.0))
                        .child(div().text_size(px(12.0)).text_color(c("muted")).child("Name"))
                        .child(name_input.map(|s| gpui_base::input::Input::new(&s).into_any_element()).unwrap_or_else(|| div().child("").into_any_element())));
            } else {
                body = body
                    .child(div().flex().flex_col().gap(px(4.0))
                        .child(div().text_size(px(12.0)).text_color(c("muted")).child("Name"))
                        .child(name_input.map(|s| gpui_base::input::Input::new(&s).into_any_element()).unwrap_or_else(|| div().child("").into_any_element())))
                    .child(div().flex().flex_col().gap(px(4.0))
                        .child(div().text_size(px(12.0)).text_color(c("muted")).child("Host"))
                        .child(host_input.map(|s| gpui_base::input::Input::new(&s).into_any_element()).unwrap_or_else(|| div().child("").into_any_element())))
                    .child(div().flex().flex_col().gap(px(4.0))
                        .child(div().text_size(px(12.0)).text_color(c("muted")).child("Port"))
                        .child(port_input.map(|s| gpui_base::input::Input::new(&s).into_any_element()).unwrap_or_else(|| div().child("").into_any_element())))
                    .child(div().flex().flex_col().gap(px(4.0))
                        .child(div().text_size(px(12.0)).text_color(c("muted")).child("User"))
                        .child(user_input.map(|s| gpui_base::input::Input::new(&s).into_any_element()).unwrap_or_else(|| div().child("").into_any_element())))
                    .child(
                        div().flex().flex_col().gap(px(4.0))
                            .child(div().text_size(px(12.0)).text_color(c("muted")).child("Key (SSH private key path)"))
                            .child(div().flex().gap(px(8.0)).items_center()
                                .child(div().flex_1().child(key_input.map(|s| gpui_base::input::Input::new(&s).into_any_element()).unwrap_or_else(|| div().child("").into_any_element())))
                                .child(button("browse", "Browse…", false).when(!busy, |d| d.on_click(cx.listener(|this, _, w, cx| this.browse_key(w, cx))))))
                    );
            }
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(c("background"))
                .text_color(c("foreground"))
                .child(
                    body
                        .when_some(err, |d, e| d.child(div().text_size(px(12.0)).text_color(c("blocked")).child(e)))
                        .child(div().flex().gap(px(8.0))
                            .child(button("save-remote", "Save & Connect", true).when(!busy, |d| d.on_click(cx.listener(|this, _, w, cx| this.save_remote(w, cx)))))
                            .child(button("cancel-remote", "Cancel", false).on_click(cx.listener(|this, _, _, cx| this.cancel_remote_form(cx)))))
                        .child(match &self.state { State::Failed(e) => div().text_color(c("blocked")).child(e.clone()), State::Busy(m) => div().text_color(c("accent")).child(*m), _ => div() })
                );
        }
        let (title, body, foot) = self.words();
        let wsl = crate::wsl::active().is_some();
        let fix_cmd = self.remote_fix_command();
        let is_docker_fix = fix_cmd.as_ref().is_some_and(|(_, is_docker)| *is_docker);
        let is_remote = settings::load_connection_choices().ok().map(|c| c.active_remote.is_some() || c.active_remote_error.is_some()).unwrap_or(false) || fix_cmd.is_some();
        let actions = match &self.need {
            Need::Install => div()
                .flex()
                .flex_wrap()
                .gap(px(10.0))
                .child(button("install", "Install it for me", true).when(!busy, |d| d.on_click(cx.listener(|this, _, w, cx| this.install(w, cx)))))
                .child(button("choose", "I have it somewhere…", false).when(!busy, |d| d.on_click(cx.listener(|this, _, w, cx| this.choose(w, cx)))))
                .child(button("remote", "Connect to a remote core", false).when(!busy, |d| d.on_click(cx.listener(|this, _, w, cx| this.open_remote_form(w, cx)))))
                .when(wsl, |d| d.child(button("use-windows", "Continue without WSL", false).when(!busy, |d| d.on_click(cx.listener(|this, _, _, cx| this.use_windows(cx)))))),
            Need::Connect(_) => {
                let mut row = div().flex().flex_wrap().gap(px(10.0))
                    .child(button("retry", "Retry", true).when(!busy, |d| d.on_click(cx.listener(|this, _, w, cx| this.start(w, cx)))));
                if is_remote {
                    row = row.child(button("edit-remote", "Edit remote", false).when(!busy, |d| d.on_click(cx.listener(|this, _, w, cx| this.open_remote_form(w, cx)))))
                        .child(button("clear-remote", "Use This Computer", false).when(!busy, |d| d.on_click(cx.listener(|this, _, w, cx| this.clear_remote(w, cx)))));
                }
                row.when(wsl, |d| d.child(button("use-windows", "Continue without WSL", false).when(!busy, |d| d.on_click(cx.listener(|this, _, _, cx| this.use_windows(cx))))))
            },
            Need::Fix(Mismatch::Newer { .. }) => div()
                .flex()
                .gap(px(10.0))
                .child(button("quit", "Quit", false).on_click(cx.listener(|_, _, _, cx| cx.quit())))
                .when(wsl, |d| d.child(button("use-windows", "Continue without WSL", false).on_click(cx.listener(|this, _, _, cx| this.use_windows(cx))))),
            Need::Fix(_) if is_remote => div()
                .flex()
                .gap(px(10.0))
                .child(button("update-remote", "Update remote core", true).when(!busy, |d| d.on_click(cx.listener(|this, _, w, cx| this.update(w, cx)))))
                .child(button("copy-remote-cmd", if is_docker_fix { "Copy Docker command" } else { "Copy SSH command" }, false).on_click(cx.listener(|this, _, _, cx| {
                    if let Some((cmd, _)) = this.remote_fix_command() { cx.write_to_clipboard(gpui::ClipboardItem::new_string(cmd)); }
                }))),
            Need::Fix(_) => div()
                .flex()
                .gap(px(10.0))
                .child(button("update", "Update herdr-core", true).when(!busy, |d| d.on_click(cx.listener(|this, _, w, cx| this.update(w, cx)))))
                .when(wsl, |d| d.child(button("use-windows", "Continue without WSL", false).when(!busy, |d| d.on_click(cx.listener(|this, _, _, cx| this.use_windows(cx)))))),
        };
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(c("background"))
            .text_color(c("foreground"))
            .font_family(settings::get().ui_font_family.clone())
            .child(
                div()
                    .w(px(520.0))
                    .flex()
                    .flex_col()
                    .gap(px(18.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(14.0))
                            .child(img(self.icon.clone()).w(px(48.0)).h(px(48.0)).flex_shrink_0())
                            // Constrain the title to the space beside the icon so long
                            // WSL distro names wrap instead of widening the whole row.
                            .child(div().flex_1().min_w_0().text_size(px(22.0)).font_weight(FontWeight::SEMIBOLD).child(title)),
                    )
                    .child(div().text_size(px(14.0)).line_height(px(21.0)).text_color(c("muted")).child(body))
                    .child(actions)
                    .child(div().text_size(px(12.5)).line_height(px(19.0)).text_color(c("dim")).child(foot))
                    .child(match &self.state {
                        State::Ready => div(),
                        State::Busy(what) => div().text_size(px(13.0)).text_color(c("accent")).child(*what),
                        State::Failed(e) => div().text_size(px(13.0)).text_color(c("blocked")).child(e.clone()),
                    }),
            )
    }
}
