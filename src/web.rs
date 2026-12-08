//! A web page is a real pane of a Herdr tab, with a platform view owned by that pane.
//! No JavaScript bridge into the trusted mod runtime is installed.
use gpui::*;
use serde::{Deserialize, Serialize};

#[cfg(target_os = "macos")]
mod macos;
mod cookies;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Config {
    pub url: String,
    /// Cookie jar path only; cookie values never enter layout data or the mod runtime.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cookie_jar: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// Trusted mod bootstrap, evaluated only in the original origin's main frame.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<String>,
}

impl Config {
    pub fn validate(&self) -> Result<(), String> {
        let url = url::Url::parse(&self.url).map_err(|_| "web.open needs a valid HTTP(S) URL")?;
        if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() || !url.username().is_empty() || url.password().is_some() {
            return Err("web.open accepts only HTTP(S) URLs without embedded credentials".into());
        }
        if self.script.as_ref().is_some_and(|s| s.len() > 65536) {
            return Err("web.open script exceeds 64 KiB".into());
        }
        if self.key.as_ref().is_some_and(|s| s.is_empty() || s.len() > 1024) {
            return Err("web.open key must contain 1 to 1024 bytes".into());
        }
        Ok(())
    }
}

pub struct Pane {
    config: Config,
    #[cfg(target_os = "macos")]
    native: Option<macos::Browser>,
    error: Option<String>,
}

impl Pane {
    pub fn new(config: Config) -> Self {
        Self { error: config.validate().err(), config, #[cfg(target_os = "macos")] native: None }
    }

    pub fn config(&self) -> &Config { &self.config }

    pub fn focus(&self, cx: &App) -> Option<FocusHandle> {
        #[cfg(target_os = "macos")]
        { self.native.as_ref().map(|native| native.view.focus_handle(cx)) }
        #[cfg(not(target_os = "macos"))]
        { let _ = cx; None }
    }
}

impl Render for Pane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(target_os = "macos")]
        {
            if self.native.is_none() && self.error.is_none() {
                match macos::Browser::new(&self.config, window, cx) {
                    Ok(browser) => {
                        browser.view.focus_handle(cx).focus(window, cx);
                        self.native = Some(browser);
                    },
                    Err(_) => self.error = Some("The embedded web page could not be created".into()),
                }
            }
            if let Some(native) = &self.native { return native.view.clone().into_any_element(); }
        }
        #[cfg(not(target_os = "macos"))]
        let _ = (window, cx);
        div().size_full().flex().items_center().justify_center()
            .child(self.error.clone().unwrap_or_else(|| "Embedded web pages require macOS".into())).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::Config;

    #[test]
    fn web_panes_reject_active_content_and_url_credentials() {
        for url in ["file:///etc/passwd", "javascript:alert(1)", "data:text/html,x", "https://u:p@example.test", "not a url"] {
            assert!(Config { url: url.into(), key: None, script: None, cookie_jar: None }.validate().is_err());
        }
        assert!(Config { url: "http://omb.fixture.localhost:8430/".into(), key: Some("bot-a".into()), script: None, cookie_jar: None }.validate().is_ok());
    }
}
