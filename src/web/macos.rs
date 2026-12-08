//! WKWebView is attached to GPUI's existing native-view compositor. GPUI owns its placement,
//! clipping, hit testing and keyboard focus; closing the pane drops the attachment.
use super::Config;
use anyhow::{Context, Result};
use gpui::{App, NativeView, Window};
use objc2::{define_class, msg_send, MainThreadMarker, MainThreadOnly, rc::Retained, runtime::ProtocolObject, Message};
use objc2_app_kit::{NSOpenPanel, NSModalResponseOK};
use objc2_foundation::{NSArray, NSDictionary, NSHTTPCookie, NSObject, NSObjectProtocol, NSRect, NSString, NSURL, NSURLRequest};
use objc2_web_kit::{WKWebView, WKWebViewConfiguration, WKUserContentController, WKUserScript, WKUserScriptInjectionTime, WKUIDelegate, WKNavigationAction, WKWindowFeatures, WKOpenPanelParameters, WKFrameInfo};
use std::ptr::NonNull;

pub(super) struct Browser {
    pub view: NativeView,
    _browser: Retained<WKWebView>,
    _ui: Retained<WebUi>,
}

impl Browser {
    pub fn new(config: &Config, window: &mut Window, cx: &mut App) -> Result<Self> {
        config.validate().map_err(anyhow::Error::msg)?;
        let mtm = MainThreadMarker::new().context("web panes must be created on the main thread")?;
        // SAFETY: all WebKit objects are made and retained on AppKit's main thread. No script
        // message handler is registered, so a web page has no route into Herdr's trusted API.
        let settings = unsafe { WKWebViewConfiguration::new(mtm) };
        if let Some(script) = &config.script {
            let origin = url::Url::parse(&config.url)?.origin().ascii_serialization();
            let source = NSString::from_str(&format!("if (location.origin === {}) {{\n{}\n}}", serde_json::to_string(&origin)?, script));
            unsafe {
                let controller = WKUserContentController::new(mtm);
                let script = WKUserScript::initWithSource_injectionTime_forMainFrameOnly(
                    mtm.alloc(), &source, WKUserScriptInjectionTime::AtDocumentStart, true);
                controller.addUserScript(&script);
                settings.setUserContentController(&controller);
            }
        }
        let browser = unsafe { WKWebView::initWithFrame_configuration(mtm.alloc(), NSRect::ZERO, &settings) };
        let ui: Retained<WebUi> = unsafe { msg_send![mtm.alloc::<WebUi>(), init] };
        unsafe { browser.setUIDelegate(Some(ProtocolObject::from_ref(&*ui))); }
        // SAFETY: WKWebView is an NSView not yet attached to a hierarchy; GPUI retains it.
        let view = unsafe { NativeView::new(NonNull::from(&*browser).cast(), window, cx) }?;
        let url = NSURL::URLWithString(&NSString::from_str(&config.url)).context("invalid web URL")?;
        let request = NSURLRequest::requestWithURL(&url);
        let mut cookies = Vec::new();
        if let Some(path) = &config.cookie_jar {
            let jar = std::fs::read_to_string(path).context("web session is unavailable")?;
            anyhow::ensure!(jar.len() <= 1024 * 1024, "web session jar is too large");
            let destination = url::Url::parse(&config.url)?;
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_secs();
            for header in super::cookies::headers(&jar, destination.host_str().unwrap_or_default(), destination.scheme() == "https", now) {
                let name = NSString::from_str("Set-Cookie");
                let value = NSString::from_str(&header);
                let fields = NSDictionary::from_slices(&[&*name], &[&*value]);
                cookies.extend(NSHTTPCookie::cookiesWithResponseHeaderFields_forURL(&fields, &url).iter().map(|cookie| cookie.retain()));
            }
        }
        // WebKit writes cookies asynchronously. Navigate only after every write completes.
        if cookies.is_empty() {
            unsafe { browser.loadRequest(&request); }
        } else {
            let remaining = std::rc::Rc::new(std::cell::Cell::new(cookies.len()));
            let store = unsafe { settings.websiteDataStore().httpCookieStore() };
            for cookie in cookies {
                let remaining = remaining.clone();
                let browser = browser.clone();
                let request = request.clone();
                let done = block2::RcBlock::new(move || {
                    remaining.set(remaining.get() - 1);
                    if remaining.get() == 0 { unsafe { browser.loadRequest(&request); } }
                });
                unsafe { store.setCookie_completionHandler(&cookie, Some(&done)); }
            }
        }
        Ok(Self { view, _browser: browser, _ui: ui })
    }
}

// SAFETY: NSObject has no subclassing obligations. This main-thread delegate owns no borrowed
// WebKit state and copies the upload completion block before returning to WebKit.
define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "HerdrWebUiDelegate"]
    struct WebUi;

    unsafe impl NSObjectProtocol for WebUi {}
    unsafe impl WKUIDelegate for WebUi {
        #[unsafe(method_id(webView:createWebViewWithConfiguration:forNavigationAction:windowFeatures:))]
        fn new_page(&self, browser: &WKWebView, _config: &WKWebViewConfiguration,
            action: &WKNavigationAction, _features: &WKWindowFeatures) -> Option<Retained<WKWebView>> {
            // Keep target=_blank links in the pane rather than creating an external app window.
            unsafe { browser.loadRequest(&action.request()); }
            None
        }

        #[unsafe(method(webView:runOpenPanelWithParameters:initiatedByFrame:completionHandler:))]
        fn upload(&self, browser: &WKWebView, parameters: &WKOpenPanelParameters, _frame: &WKFrameInfo,
            completion: &block2::DynBlock<dyn Fn(*mut NSArray<NSURL>)>) {
            let panel = NSOpenPanel::openPanel(self.mtm());
            panel.setCanChooseFiles(true);
            unsafe {
                panel.setCanChooseDirectories(parameters.allowsDirectories());
                panel.setAllowsMultipleSelection(parameters.allowsMultipleSelection());
            }
            let done = completion.copy();
            let chosen = panel.clone();
            let handler = block2::RcBlock::new(move |response| {
                if response == NSModalResponseOK {
                    let urls = chosen.URLs();
                    done.call((Retained::as_ptr(&urls) as *mut _,));
                } else { done.call((std::ptr::null_mut(),)); }
            });
            if let Some(window) = browser.window() {
                panel.beginSheetModalForWindow_completionHandler(&window, &handler);
            } else { panel.beginWithCompletionHandler(&handler); }
        }
    }
);
