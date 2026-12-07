//! The frame's core screens, shown instead of the main window until a core
//! that can serve this app runs:
//! - none found (core_bin.rs): install it for me (the core's own installer),
//!   or point at one;
//! - too old (or missing a method the app calls): update it (`hc update`,
//!   terminals kept);
//! - a newer generation than this app speaks: update the app.
//! Then the main window opens.

use crate::hc::{Core, Mismatch};
use crate::i18n::{t, t_with};
use crate::mods::Request;
use crate::settings::{self, color as c};
use gpui::prelude::FluentBuilder as _;
use gpui::*;
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;

const ICON: &[u8] = include_bytes!("../assets/icons/herdr-ui-icon-clean.png");
#[cfg(not(windows))]
const APP_INSTALL: &str = "curl -fsSL https://raw.githubusercontent.com/bond-labs-hq/bond-app/main/distribution/install.sh | sh";
#[cfg(windows)]
const APP_INSTALL: &str = "powershell -c \"irm https://raw.githubusercontent.com/bond-labs-hq/bond-app/main/distribution/install.ps1 | iex\"";
// bond-app: the core installer, pinned to brand::CORE_VERSION.
fn linux_core_install() -> String {
    format!("curl -fsSL https://releases.herdr.dev/core/install.sh | HC_VERSION={} sh", crate::brand::CORE_VERSION)
}
#[cfg(not(windows))]
fn core_install() -> String {
    linux_core_install()
}
#[cfg(windows)]
fn core_install() -> String {
    format!("powershell -c \"$env:HC_VERSION='{}'; irm https://releases.herdr.dev/core/install.ps1 | iex\"", crate::brand::CORE_VERSION)
}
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
    use super::Need;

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
}

enum State {
    Ready,
    /// What's under way, as a text key.
    Busy(&'static str),
    Failed(String),
}

pub struct Setup {
    need: Need,
    state: State,
    requests: Option<async_channel::Receiver<Request>>,
    icon: Arc<Image>,
}

pub fn open(need: Need, requests: async_channel::Receiver<Request>, cx: &mut App) {
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(620.0), px(460.0)), cx))),
        titlebar: Some(TitlebarOptions { title: Some(crate::brand::NAME.into()), ..Default::default() }),
        app_id: Some(crate::brand::BIN.into()),
        ..Default::default()
    };
    let icon = Arc::new(Image::from_bytes(ImageFormat::Png, ICON.to_vec()));
    cx.open_window(options, |_, cx| cx.new(|_| Setup { need, state: State::Ready, requests: Some(requests), icon }))
        .expect("cannot open the Bond window");
    cx.activate(true);
}

impl Setup {
    /// All discovery, version probes and connection handshakes run off the UI thread.
    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.run("app.setup.busy.connecting", || Ok((None, None)), window, cx);
    }

    /// Runs `work` and reconnects off the UI thread, then applies the result once.
    fn run(&mut self, label: &'static str, work: impl FnOnce() -> Result<(Option<PathBuf>, Option<String>), String> + Send + 'static, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.state, State::Busy(_)) { return; }
        self.state = State::Busy(label);
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx.background_executor().spawn(async move {
                work().map(|(bin, warning)| (connect(bin), warning))
            }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                match result {
                    Ok((Ok(core), warning)) => {
                        let Some(requests) = this.requests.take() else { return; };
                        window.remove_window();
                        crate::open_main(core, requests, cx);
                        if let Some(error) = warning {
                            crate::mods::request(Request::OpenOverlay {
                                id: crate::mods::new_overlay_id(),
                                spec: serde_json::json!({
                                    "kind": "toast",
                                    "notification": {
                                        "title": t("app.setup.core_not_saved.title"),
                                        "body": t_with("app.setup.core_not_saved.body", json!({ "error": error })),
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
        self.run("app.setup.busy.installing", || crate::core_bin::install().map(|bin| (Some(bin), None)), window, cx);
    }

    fn update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.run("app.setup.busy.updating", || crate::core_bin::update().map(|_| (None, None)), window, cx);
    }

    fn choose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.state, State::Busy(_)) { return; }
        self.state = State::Busy("app.setup.busy.choosing");
        cx.notify();
        let paths = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some(t("app.setup.choose_prompt").into()) });
        cx.spawn_in(window, async move |this, cx| {
            let paths = paths.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.state = State::Ready;
                cx.notify();
                let Ok(Ok(Some(paths))) = paths else { return; };
                let Some(bin) = paths.into_iter().next() else { return; };
                let language = settings::get().language.clone();
                this.run("app.setup.busy.checking", move || choose_core(&language, bin).map(|(bin, warning)| (Some(bin), warning)), window, cx);
            });
        })
        .detach();
    }

    fn use_windows(&mut self, cx: &mut Context<Self>) {
        if let Err(e) = settings::clear_wsl() {
            self.state = State::Failed(t_with("app.setup.cannot_save", json!({ "error": e.to_string() })));
            cx.notify();
            return;
        }
        if !crate::update::relaunch() {
            self.state = State::Failed(t("app.setup.cannot_restart"));
            cx.notify();
            return;
        }
        cx.quit();
    }

    /// Title, what's going on, and the line under the buttons.
    fn words(&self) -> (String, String, String) {
        let wsl = crate::wsl::active();
        let (place, installer) = if wsl.is_some() { ("~/.local/bin", linux_core_install()) } else { (CORE_PLACE, core_install()) };
        match &self.need {
            Need::Install => (
                match wsl {
                    Some(d) => t_with("app.setup.install.title_wsl", json!({ "distro": d })),
                    None => t("app.setup.install.title"),
                },
                match wsl {
                    Some(d) => t_with("app.setup.install.body_wsl", json!({ "distro": d })),
                    None => t("app.setup.install.body"),
                },
                t_with("app.setup.install.foot", json!({ "place": place, "installer": installer })),
            ),
            Need::Connect(error) => (
                wsl.map_or_else(|| t("app.setup.connect.title"), |d| t_with("app.setup.connect.title_wsl", json!({ "distro": d }))),
                error.clone(),
                t("app.setup.connect.foot"),
            ),
            Need::Fix(Mismatch::TooOld { have, need }) => (
                t("app.setup.too_old.title"),
                t_with("app.setup.too_old.body", json!({ "have": have.to_string(), "need": need.to_string() })),
                t("app.setup.too_old.foot"),
            ),
            Need::Fix(Mismatch::Missing(methods)) => (
                t("app.setup.too_old.title"),
                t_with("app.setup.missing.body", json!({ "methods": methods.join(", ") })),
                t("app.setup.too_old.foot"),
            ),
            Need::Fix(Mismatch::Newer { generation }) => (
                t("app.setup.newer.title"),
                t_with("app.setup.newer.body", json!({ "generation": generation.to_string() })),
                t_with("app.setup.newer.foot", json!({ "install": APP_INSTALL })),
            ),
        }
    }
}

/// Blocking setup work, shared by retry, install, update and file selection.
fn connect(bin: Option<PathBuf>) -> Result<Arc<Core>, Need> {
    if let Some(bin) = bin {
        crate::core_bin::use_core(bin);
    } else if crate::wsl::active().is_some() {
        let configured = settings::load_connection_choices().ok().and_then(|p| p.core);
        let bin = crate::core_bin::find(configured.as_deref())
            .map_err(Need::Connect)?.ok_or(Need::Install)?;
        crate::core_bin::use_core(bin);
    }
    let core = Core::connect().map_err(Need::connection)?;
    crate::hc::check(&core.hello).map_err(Need::Fix)?;
    Ok(core)
}

/// `language`: it runs off the main thread, where the settings aren't.
fn choose_core(language: &str, bin: PathBuf) -> Result<(PathBuf, Option<String>), String> {
    let bin = PathBuf::from(crate::wsl::linux_path_if_active(&bin)?);
    let version = if crate::wsl::active().is_some() {
        crate::wsl::version(&bin)?
    } else {
        crate::core_bin::version(&bin)
    };
    if version.is_none() {
        return Err(crate::i18n::text(language, "app.setup.not_core", &json!({ "path": bin.display().to_string() })));
    }
    let warning = settings::remember_core(&bin.to_string_lossy()).err().map(|e| crate::i18n::text(language, "app.setup.cannot_save", &json!({ "error": e.to_string() })));
    Ok((bin, warning))
}

fn button(id: &'static str, label: String, primary: bool) -> Stateful<Div> {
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
        let (title, body, foot) = self.words();
        let wsl = crate::wsl::active().is_some();
        let actions = match &self.need {
            Need::Install => div()
                .flex()
                .gap(px(10.0))
                .child(button("install", t("app.setup.button.install"), true).when(!busy, |d| d.on_click(cx.listener(|this, _, w, cx| this.install(w, cx)))))
                .child(button("choose", t("app.setup.button.choose"), false).when(!busy, |d| d.on_click(cx.listener(|this, _, w, cx| this.choose(w, cx)))))
                .when(wsl, |d| d.child(button("use-windows", t("app.setup.button.without_wsl"), false).when(!busy, |d| d.on_click(cx.listener(|this, _, _, cx| this.use_windows(cx)))))),
            Need::Connect(_) => div()
                .flex()
                .gap(px(10.0))
                .child(button("retry", t("app.setup.button.retry"), true).when(!busy, |d| d.on_click(cx.listener(|this, _, w, cx| this.start(w, cx)))))
                .when(wsl, |d| d.child(button("use-windows", t("app.setup.button.without_wsl"), false).when(!busy, |d| d.on_click(cx.listener(|this, _, _, cx| this.use_windows(cx)))))),
            Need::Fix(Mismatch::Newer { .. }) => div()
                .flex()
                .gap(px(10.0))
                .child(button("quit", t("app.setup.button.quit"), false).on_click(cx.listener(|_, _, _, cx| cx.quit())))
                .when(wsl, |d| d.child(button("use-windows", t("app.setup.button.without_wsl"), false).on_click(cx.listener(|this, _, _, cx| this.use_windows(cx))))),
            Need::Fix(_) => div()
                .flex()
                .gap(px(10.0))
                .child(button("update", t("app.setup.button.update"), true).when(!busy, |d| d.on_click(cx.listener(|this, _, w, cx| this.update(w, cx)))))
                .when(wsl, |d| d.child(button("use-windows", t("app.setup.button.without_wsl"), false).when(!busy, |d| d.on_click(cx.listener(|this, _, _, cx| this.use_windows(cx)))))),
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
                        State::Busy(what) => div().text_size(px(13.0)).text_color(c("accent")).child(t(what)),
                        State::Failed(e) => div().text_size(px(13.0)).text_color(c("blocked")).child(e.clone()),
                    }),
            )
    }
}
