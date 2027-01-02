//! A native `WKWebView` embedded in a GPUI window via GPUI's native-view API.
//!
//! A real web page can't be drawn by GPUI or a mod, so we hand a `WKWebView` to
//! GPUI through [`gpui::NativeView`]. GPUI composites it beneath its own Metal
//! view, punching a hole where the [`NativeView`] element is painted, and takes
//! care of the view's frame, visibility, z-order (dialogs/menus show above it),
//! cursor, focus, and keyboard routing. This module only owns the `WKWebView`
//! for control (load, history, current URL) and shows an error page on failure.
//!
//! Written against objc2 0.6 / objc2-app-kit 0.3 / objc2-web-kit 0.3.
//! Everything here must run on the main thread.

use std::cell::Cell;
use std::cell::RefCell;
use std::ffi::c_void;
use std::ptr::NonNull;
use std::rc::Rc;

use gpui::{App, NativeView, Window};
use objc2::rc::Retained;
use objc2::runtime::{Bool, ProtocolObject};
use objc2::{define_class, msg_send, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSAlert, NSOpenPanel, NSSecureTextField, NSTextField};
use objc2_foundation::{
    NSArray, NSError, NSObject, NSObjectProtocol, NSRect, NSPoint, NSSize, NSString, NSURL,
    NSURLAuthenticationChallenge, NSURLAuthenticationMethodHTTPBasic,
    NSURLAuthenticationMethodHTTPDigest, NSURLAuthenticationMethodNTLM, NSURLCredential,
    NSURLCredentialPersistence, NSURLRequest, NSURLResponse, NSURLSessionAuthChallengeDisposition,
};
use objc2_web_kit::{
    WKContentWorld, WKDownload, WKDownloadDelegate, WKFrameInfo, WKNavigation, WKNavigationAction,
    WKNavigationActionPolicy, WKNavigationDelegate, WKNavigationResponse, WKNavigationResponsePolicy,
    WKNavigationType, WKOpenPanelParameters, WKScriptMessage, WKScriptMessageHandler, WKUIDelegate,
    WKUserContentController, WKUserScript, WKUserScriptInjectionTime, WKWebView,
    WKWebViewConfiguration, WKWindowFeatures,
};

/// Injected at document start: force a responsive viewport so pages lay out to
/// the panel's width instead of a fixed desktop width that scrolls sideways.
const VIEWPORT_JS: &str = "(function(){function f(){var m=document.querySelector('meta[name=viewport]');\
if(!m){m=document.createElement('meta');m.setAttribute('name','viewport');\
var h=document.head||document.documentElement;h.insertBefore(m,h.firstChild);}\
m.setAttribute('content','width=device-width, initial-scale=1');}\
f();document.addEventListener('DOMContentLoaded',f);})();";

/// The user's Downloads folder (where screenshots are saved), or a temp dir.
fn dirs_downloads() -> std::path::PathBuf {
    std::env::var_os("HOME")
        .map(std::path::PathBuf::from)
        .map(|h| h.join("Downloads"))
        .filter(|p| p.is_dir())
        .unwrap_or_else(std::env::temp_dir)
}

/// The NSAlert first-button response (OK); the open panel's OK is `1`.
const ALERT_OK: isize = 1000;
const PANEL_OK: isize = 1;

/// A native alert with one OK button (JavaScript `alert`).
fn run_alert(message: &str) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(message));
    let _ = alert.addButtonWithTitle(&NSString::from_str("OK"));
    alert.runModal();
}

/// A native OK/Cancel alert returning the choice (JavaScript `confirm`).
fn run_confirm(message: &str) -> bool {
    let Some(mtm) = MainThreadMarker::new() else { return false };
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(message));
    let _ = alert.addButtonWithTitle(&NSString::from_str("OK"));
    let _ = alert.addButtonWithTitle(&NSString::from_str("Cancel"));
    alert.runModal() == ALERT_OK
}

/// A native prompt with a (optionally secure) text field (JavaScript `prompt`,
/// and username/password entry for auth). `None` on Cancel.
fn run_prompt(message: &str, default: &str, secure: bool) -> Option<String> {
    let mtm = MainThreadMarker::new()?;
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(message));
    let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(260.0, 24.0));
    let field: Retained<NSTextField> = {
        if secure {
            Retained::into_super(NSSecureTextField::initWithFrame(NSSecureTextField::alloc(mtm), frame))
        } else {
            let f = NSTextField::initWithFrame(NSTextField::alloc(mtm), frame);
            if !default.is_empty() {
                f.setStringValue(&NSString::from_str(default));
            }
            f
        }
    };
    alert.setAccessoryView(Some(&field));
    let _ = alert.addButtonWithTitle(&NSString::from_str("OK"));
    let _ = alert.addButtonWithTitle(&NSString::from_str("Cancel"));
    (alert.runModal() == ALERT_OK).then(|| field.stringValue().to_string())
}

/// A native open panel for `<input type=file>`. `None` on Cancel.
fn open_files(multiple: bool) -> Option<Retained<NSArray<NSURL>>> {
    let mtm = MainThreadMarker::new()?;
    let panel = NSOpenPanel::openPanel(mtm);
    panel.setCanChooseFiles(true);
    panel.setAllowsMultipleSelection(multiple);
    (panel.runModal() == PANEL_OK).then(|| panel.URLs())
}

/// A non-existing path in Downloads for `filename` (WKDownload requires a fresh
/// file), adding " (n)" before the extension on a collision.
fn unique_download_path(filename: &str) -> std::path::PathBuf {
    let dir = dirs_downloads();
    let name = filename.trim();
    let name = if name.is_empty() { "download" } else { name };
    let base = dir.join(name);
    if !base.exists() {
        return base;
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (name.to_string(), String::new()),
    };
    for i in 1..1000 {
        let p = dir.join(format!("{stem} ({i}){ext}"));
        if !p.exists() {
            return p;
        }
    }
    base
}

/// A download lifecycle event, as JSON the window drains and turns into a toast:
/// `{"state":"start"|"done"|"fail","name":"<file or path>"}`.
fn download_event(state: &str, name: &str) -> String {
    serde_json::json!({ "state": state, "name": name }).to_string()
}

/// Shared slot for the URL most recently asked to load, so the navigation
/// delegate can name the site in an error page.
type LastLoad = Rc<RefCell<Option<String>>>;

/// Shared slot for the URL whose error page is currently shown, so repeated
/// failure callbacks for one navigation don't each push a new history entry.
type ErrorFor = Rc<RefCell<Option<String>>>;

/// Shared slot for an error page the delegate wants shown. Loading HTML *inside*
/// the failure callback is ignored by WKWebView (reentrancy), so the delegate
/// records it here and `WebView::apply_pending_error` loads it on the next frame.
type PendingError = Rc<RefCell<Option<(String, isize)>>>;

/// Shared slot for a string posted from the page's injected JS, or a finished
/// download's path — drained by the window.
type PointMsg = Rc<RefCell<Option<String>>>;

struct NavDelegateIvars {
    last_load: LastLoad,
    error_for: ErrorFor,
    pending_error: PendingError,
    /// The destination chosen for the in-progress download (drives `is_downloading`;
    /// its basename names the download in start/fail toasts).
    download_dest: RefCell<Option<String>>,
    /// The latest download lifecycle event (`download_event` JSON), drained by the
    /// window to show a start / complete / failed toast.
    download_msg: PointMsg,
    /// A URL a page asked to open in a new window/tab (`target=_blank`, `window.open`),
    /// drained by the window to open a new browser tab.
    new_window: PointMsg,
    /// A page navigation the allow-list cancelled, drained by the window to toast it.
    blocked: PointMsg,
    /// Whether the "point" picker is active: re-injected after each navigation so
    /// the picker survives redirects and refreshes while it's on.
    point_on: Rc<Cell<bool>>,
}

define_class!(
    // SAFETY: `NSObject` has no subclassing requirements; main-thread only.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = NavDelegateIvars]
    #[name = "HerdrWebNavDelegate"]
    struct NavDelegate;

    unsafe impl NSObjectProtocol for NavDelegate {}

    // SAFETY: selectors and signatures match WKNavigationDelegate's optional methods.
    unsafe impl WKNavigationDelegate for NavDelegate {
        #[unsafe(method(webView:didFailProvisionalNavigation:withError:))]
        fn did_fail_provisional(&self, web_view: &WKWebView, _nav: Option<&WKNavigation>, error: &NSError) {
            self.show_error(web_view, error);
        }
        #[unsafe(method(webView:didFailNavigation:withError:))]
        fn did_fail(&self, web_view: &WKWebView, _nav: Option<&WKNavigation>, error: &NSError) {
            self.show_error(web_view, error);
        }
        // A response the view can't display (an attachment or unknown type) becomes
        // a download instead of a blank page.
        // Cmd-click or middle-click a link → open it in a new tab (like a browser),
        // by cancelling the in-place navigation and posting the URL as a new window.
        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        fn decide_action(&self, _web_view: &WKWebView, action: &WKNavigationAction, handler: &block2::DynBlock<dyn Fn(WKNavigationActionPolicy)>) {
            let to_new_tab = unsafe {
                action.navigationType() == WKNavigationType::LinkActivated
                    && (action.modifierFlags().0 & objc2_app_kit::NSEventModifierFlags::Command.0 != 0
                        || action.buttonNumber() == 2)
            };
            if to_new_tab
                && let Some(url) = unsafe { action.request().URL().and_then(|u| u.absoluteString()) }
            {
                self.ivars().new_window.replace(Some(url.to_string()));
                handler.call((WKNavigationActionPolicy::Cancel,));
                return;
            }
            // The allow-list covers the page's own navigations (links, redirects,
            // scripts), not only addresses typed into the bar.
            let main_frame_url = unsafe {
                action
                    .targetFrame()
                    .filter(|f| f.isMainFrame())
                    .and_then(|_| action.request().URL())
                    .and_then(|u| u.absoluteString())
                    .map(|u| u.to_string())
            };
            if let Some(url) = main_frame_url
                && (url.starts_with("http://") || url.starts_with("https://"))
                && !crate::window::web_host_allowed(&url)
            {
                self.ivars().blocked.replace(Some(url));
                handler.call((WKNavigationActionPolicy::Cancel,));
                return;
            }
            handler.call((WKNavigationActionPolicy::Allow,));
        }
        // Refresh the favicon after every completed navigation — including Back/
        // Forward bfcache restores, where injected user scripts don't re-run.
        #[unsafe(method(webView:didFinishNavigation:))]
        fn did_finish(&self, web_view: &WKWebView, _navigation: Option<&WKNavigation>) {
            unsafe { web_view.evaluateJavaScript_completionHandler(&NSString::from_str(FAVICON_JS), None) };
            if self.ivars().point_on.get() {
                eval_in_point_world(web_view, &point_on_js());
            }
        }
        #[unsafe(method(webView:decidePolicyForNavigationResponse:decisionHandler:))]
        fn decide_response(&self, _web_view: &WKWebView, response: &WKNavigationResponse, handler: &block2::DynBlock<dyn Fn(WKNavigationResponsePolicy)>) {
            let policy = if unsafe { response.canShowMIMEType() } {
                WKNavigationResponsePolicy::Allow
            } else {
                WKNavigationResponsePolicy::Download
            };
            handler.call((policy,));
        }
        #[unsafe(method(webView:navigationResponse:didBecomeDownload:))]
        fn response_became_download(&self, _web_view: &WKWebView, _response: &WKNavigationResponse, download: &WKDownload) {
            unsafe { download.setDelegate(Some(ProtocolObject::from_ref(self))) };
        }
        #[unsafe(method(webView:navigationAction:didBecomeDownload:))]
        fn action_became_download(&self, _web_view: &WKWebView, _action: &WKNavigationAction, download: &WKDownload) {
            unsafe { download.setDelegate(Some(ProtocolObject::from_ref(self))) };
        }
        // HTTP basic/digest/NTLM auth: prompt for a username and password. Anything
        // else (server trust, etc.) uses the default handling.
        #[unsafe(method(webView:didReceiveAuthenticationChallenge:completionHandler:))]
        fn auth_challenge(&self, _web_view: &WKWebView, challenge: &NSURLAuthenticationChallenge, handler: &block2::DynBlock<dyn Fn(NSURLSessionAuthChallengeDisposition, *mut NSURLCredential)>) {
            let space = challenge.protectionSpace();
            let method = space.authenticationMethod().to_string();
            let password_based = unsafe {
                [NSURLAuthenticationMethodHTTPBasic, NSURLAuthenticationMethodHTTPDigest, NSURLAuthenticationMethodNTLM]
                    .iter().any(|c| c.to_string() == method)
            };
            if password_based && challenge.previousFailureCount() == 0 {
                let host = space.host().to_string();
                if let (Some(user), Some(pass)) = (run_prompt(&format!("Sign in to {host}"), "", false), run_prompt("Password", "", true)) {
                    let cred = NSURLCredential::credentialWithUser_password_persistence(
                        &NSString::from_str(&user), &NSString::from_str(&pass), NSURLCredentialPersistence::ForSession,
                    );
                    handler.call((NSURLSessionAuthChallengeDisposition::UseCredential, Retained::as_ptr(&cred) as *mut NSURLCredential));
                    return;
                }
                handler.call((NSURLSessionAuthChallengeDisposition::CancelAuthenticationChallenge, std::ptr::null_mut()));
                return;
            }
            handler.call((NSURLSessionAuthChallengeDisposition::PerformDefaultHandling, std::ptr::null_mut()));
        }
    }

    // SAFETY: selectors/signatures match WKUIDelegate. These give the page the UI it
    // expects: new-window links, JS dialogs, and file pickers.
    unsafe impl WKUIDelegate for NavDelegate {
        // `target=_blank` / `window.open`: open the URL in a new browser tab instead of
        // a native window (return nil cancels the native one).
        #[unsafe(method(webView:createWebViewWithConfiguration:forNavigationAction:windowFeatures:))]
        fn create_web_view(&self, _web_view: &WKWebView, _config: &WKWebViewConfiguration, action: &WKNavigationAction, _features: &WKWindowFeatures) -> *mut WKWebView {
            if let Some(url) = unsafe { action.request().URL().and_then(|u| u.absoluteString()) } {
                self.ivars().new_window.replace(Some(url.to_string()));
            }
            // Returning nil cancels the native new window; we open our own tab instead.
            std::ptr::null_mut()
        }
        #[unsafe(method(webView:runJavaScriptAlertPanelWithMessage:initiatedByFrame:completionHandler:))]
        fn js_alert(&self, _web_view: &WKWebView, message: &NSString, _frame: &WKFrameInfo, handler: &block2::DynBlock<dyn Fn()>) {
            run_alert(&message.to_string());
            handler.call(());
        }
        #[unsafe(method(webView:runJavaScriptConfirmPanelWithMessage:initiatedByFrame:completionHandler:))]
        fn js_confirm(&self, _web_view: &WKWebView, message: &NSString, _frame: &WKFrameInfo, handler: &block2::DynBlock<dyn Fn(Bool)>) {
            handler.call((Bool::new(run_confirm(&message.to_string())),));
        }
        #[unsafe(method(webView:runJavaScriptTextInputPanelWithPrompt:defaultText:initiatedByFrame:completionHandler:))]
        fn js_prompt(&self, _web_view: &WKWebView, prompt: &NSString, default_text: Option<&NSString>, _frame: &WKFrameInfo, handler: &block2::DynBlock<dyn Fn(*mut NSString)>) {
            let def = default_text.map(|s| s.to_string()).unwrap_or_default();
            match run_prompt(&prompt.to_string(), &def, false) {
                Some(s) => { let ns = NSString::from_str(&s); handler.call((Retained::as_ptr(&ns) as *mut NSString,)); }
                None => handler.call((std::ptr::null_mut(),)),
            }
        }
        #[unsafe(method(webView:runOpenPanelWithParameters:initiatedByFrame:completionHandler:))]
        fn open_panel(&self, _web_view: &WKWebView, params: &WKOpenPanelParameters, _frame: &WKFrameInfo, handler: &block2::DynBlock<dyn Fn(*mut NSArray<NSURL>)>) {
            let multiple = unsafe { params.allowsMultipleSelection() };
            let urls = open_files(multiple);
            let ptr = urls.as_ref().map_or(std::ptr::null_mut(), |a| Retained::as_ptr(a) as *mut NSArray<NSURL>);
            handler.call((ptr,));
        }
    }

    // SAFETY: selectors/signatures match WKDownloadDelegate.
    unsafe impl WKDownloadDelegate for NavDelegate {
        #[unsafe(method(download:decideDestinationUsingResponse:suggestedFilename:completionHandler:))]
        fn decide_destination(&self, _download: &WKDownload, _response: &NSURLResponse, suggested: &NSString, handler: &block2::DynBlock<dyn Fn(*mut NSURL)>) {
            let path = unique_download_path(&suggested.to_string());
            let s = path.to_string_lossy().into_owned();
            self.ivars().download_dest.replace(Some(s.clone()));
            // Announce the start so the window shows a "Downloading…" toast — clicking
            // a download link otherwise gives no feedback until the file lands.
            let name = path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_else(|| s.clone());
            self.ivars().download_msg.replace(Some(download_event("start", &name)));
            let url = NSURL::fileURLWithPath(&NSString::from_str(&s));
            handler.call((Retained::as_ptr(&url) as *mut NSURL,));
        }
        #[unsafe(method(downloadDidFinish:))]
        fn download_finished(&self, _download: &WKDownload) {
            if let Some(path) = self.ivars().download_dest.borrow_mut().take() {
                self.ivars().download_msg.replace(Some(download_event("done", &path)));
            }
        }
        // A download that fails midway must say so: without this the toast never
        // comes and the user can't tell a stalled download from a finished one.
        #[unsafe(method(download:didFailWithError:resumeData:))]
        fn download_failed(&self, _download: &WKDownload, _error: &NSError, _resume: *mut objc2_foundation::NSData) {
            let dest = self.ivars().download_dest.borrow_mut().take();
            let name = dest
                .as_deref()
                .and_then(|p| std::path::Path::new(p).file_name().map(|f| f.to_string_lossy().into_owned()))
                .unwrap_or_else(|| "A file".to_owned());
            self.ivars().download_msg.replace(Some(download_event("fail", &name)));
        }
    }
);

impl NavDelegate {
    fn new(mtm: MainThreadMarker, last_load: LastLoad, error_for: ErrorFor, pending_error: PendingError, download_msg: PointMsg, new_window: PointMsg, blocked: PointMsg, point_on: Rc<Cell<bool>>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(NavDelegateIvars {
            last_load,
            error_for,
            pending_error,
            download_dest: RefCell::new(None),
            download_msg,
            new_window,
            blocked,
            point_on,
        });
        // SAFETY: `NSObject`'s `init` is its designated initializer.
        unsafe { msg_send![super(this), init] }
    }

    /// Note a failed load so `apply_pending_error` can show a "can't be reached"
    /// page next frame — loading it here (inside the failure callback) is ignored.
    fn show_error(&self, web_view: &WKWebView, error: &NSError) {
        // NSURLErrorCancelled (-999) isn't a real failure: it fires when a load is
        // superseded — navigating away, or a server redirect (e.g. google.com →
        // www.google.com) while going Back. Showing an error here would hijack the
        // navigation (loading a stale error page), so ignore it.
        if error.code() == -999 {
            return;
        }
        // If a newer navigation is already loading, this stale failure isn't a dead
        // end worth showing.
        if unsafe { web_view.isLoading() } {
            return;
        }
        let url = failing_url(error).or_else(|| self.ivars().last_load.borrow().clone());
        // One failed navigation fires several callbacks (-999, -1005, …); queue the
        // error page once so it adds a single history entry, not one per callback.
        // `load`/`back`/`forward`/`reload` clear this so the error can show again.
        if *self.ivars().error_for.borrow() == url {
            return;
        }
        self.ivars().error_for.replace(url.clone());
        if let Some(url) = url {
            self.ivars().pending_error.replace(Some((url, error.code())));
        }
    }
}

struct PointIvars {
    /// The latest element the "point" picker posted.
    point: PointMsg,
    /// The latest favicon data URL the page posted.
    favicon: PointMsg,
    /// The latest `{current,total}` the find JS posted.
    find: PointMsg,
}

define_class!(
    // SAFETY: `NSObject` has no subclassing requirements; main-thread only.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = PointIvars]
    #[name = "HerdrPointHandler"]
    struct PointHandler;

    unsafe impl NSObjectProtocol for PointHandler {}

    // SAFETY: selector/signature match WKScriptMessageHandler's required method.
    unsafe impl WKScriptMessageHandler for PointHandler {
        #[unsafe(method(userContentController:didReceiveScriptMessage:))]
        fn did_receive(&self, _ucc: &WKUserContentController, message: &WKScriptMessage) {
            let (name, body) = unsafe { (message.name().to_string(), message.body()) };
            if let Ok(s) = body.downcast::<NSString>() {
                let slot = match name.as_str() {
                    "herdrFavicon" => &self.ivars().favicon,
                    "herdrFind" => &self.ivars().find,
                    _ => &self.ivars().point,
                };
                slot.replace(Some(s.to_string()));
            }
        }
    }
);

impl PointHandler {
    fn new(mtm: MainThreadMarker, point: PointMsg, favicon: PointMsg, find: PointMsg) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(PointIvars { point, favicon, find });
        // SAFETY: `NSObject`'s `init` is its designated initializer.
        unsafe { msg_send![super(this), init] }
    }
}

/// Let frames requesting the automatic colour scheme inherit both system appearances.
/// Leave explicit light and dark choices alone.
const FRAME_SCHEME_JS: &str = r#"(function () {
    try {
        const sheet = new CSSStyleSheet();
        sheet.replaceSync('iframe[style*="color-scheme: auto"], iframe[style*="color-scheme:auto"] { color-scheme: light dark !important; }');
        document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet];
    } catch (_) {}
})();"#;

/// Injected at document start: clear the tab's favicon as each navigation begins,
/// so a page whose icon can't be fetched shows the globe rather than keeping the
/// previous page's favicon. The document-end `FAVICON_JS` then posts the real one.
const FAVICON_CLEAR_JS: &str = r#"(function(){try{window.webkit.messageHandlers.herdrFavicon.postMessage("");}catch(_){}})();"#;

/// Evaluated on every `didFinishNavigation` (so it also runs on Back/Forward
/// bfcache restores, where injected user scripts don't re-run): first clear the
/// tab's favicon, then report the current page's as a data URL. Reading it via
/// `<img>`+`<canvas>` (not `fetch`, which strict-CSP sites like google block);
/// `crossOrigin` lets a CORS-enabled cross-origin icon avoid tainting the canvas.
const FAVICON_JS: &str = r#"(function(){
try{window.webkit.messageHandlers.herdrFavicon.postMessage("");}catch(_){}
try{
var l=document.querySelector('link[rel~="icon"],link[rel="shortcut icon"],link[rel="apple-touch-icon"]');
var href=l&&l.href?l.href:(location.origin+'/favicon.ico');
// Load via <img> (img-src) rather than fetch (connect-src), which strict-CSP
// sites like google.com block; draw to a canvas and post PNG. Same-origin icons
// don't taint the canvas; a cross-origin one that does just posts nothing.
var img=new Image();
// Request with CORS so a cross-origin icon that allows it (e.g. google's on
// gstatic) doesn't taint the canvas; same-origin icons are unaffected.
img.crossOrigin='anonymous';
img.onload=function(){try{
var w=img.naturalWidth||32,h=img.naturalHeight||32;
var cv=document.createElement('canvas');cv.width=w;cv.height=h;
cv.getContext('2d').drawImage(img,0,0,w,h);
window.webkit.messageHandlers.herdrFavicon.postMessage(cv.toDataURL('image/png'));
}catch(_){}};
img.onerror=function(){};
img.src=href;
}catch(_){}
})();"#;

/// Injected at document end: an in-page finder using the CSS Custom Highlight API
/// (so it highlights without mutating the DOM) that reports `{current,total}` to
/// the `herdrFind` handler. `window.__herdrFind(query, "next"|"prev"|"clear")`.
const FIND_JS: &str = r#"(function(){
if(window.__herdrFind)return;
var ranges=[],idx=-1,lastQ=null;
var st=document.createElement('style');
st.textContent='::highlight(herdr-find){background:#ffd54a;color:#000}::highlight(herdr-find-current){background:#ff8a3d;color:#000}';
(document.head||document.documentElement).appendChild(st);
function post(){try{window.webkit.messageHandlers.herdrFind.postMessage(JSON.stringify({current:ranges.length?idx+1:0,total:ranges.length}));}catch(_){}}
function clearHi(){if(window.CSS&&CSS.highlights){CSS.highlights.delete('herdr-find');CSS.highlights.delete('herdr-find-current');}}
function paint(){if(!(window.CSS&&CSS.highlights))return;clearHi();if(!ranges.length)return;var rest=ranges.slice();var cur=rest.splice(idx,1)[0];if(rest.length)CSS.highlights.set('herdr-find',new Highlight(...rest));if(cur){CSS.highlights.set('herdr-find-current',new Highlight(cur));try{var el=cur.startContainer.parentElement;if(el)el.scrollIntoView({block:'center'});}catch(_){}}}
window.__herdrFind=function(q,dir){
if(dir==='clear'||!q){ranges=[];idx=-1;lastQ=null;clearHi();post();return;}
if(q!==lastQ){lastQ=q;ranges=[];idx=-1;
var w=document.createTreeWalker(document.body,NodeFilter.SHOW_TEXT,{acceptNode:function(n){var p=n.parentNode;if(!p)return NodeFilter.FILTER_REJECT;var t=p.nodeName;if(t==='SCRIPT'||t==='STYLE'||t==='NOSCRIPT')return NodeFilter.FILTER_REJECT;return n.nodeValue&&n.nodeValue.trim()?NodeFilter.FILTER_ACCEPT:NodeFilter.FILTER_REJECT;}});
var ql=q.toLowerCase(),node;
while(node=w.nextNode()){var tv=node.nodeValue,tl=tv.toLowerCase(),i=0;while((i=tl.indexOf(ql,i))!==-1){try{var r=document.createRange();r.setStart(node,i);r.setEnd(node,i+q.length);ranges.push(r);}catch(_){}i+=q.length;}}
idx=ranges.length?0:-1;
}else if(dir==='start'){idx=ranges.length?0:-1;}
else if(ranges.length){idx=(idx+(dir==='prev'?-1:1)+ranges.length)%ranges.length;}
paint();post();
};
})();"#;

/// Enters "point" mode in the page: hover outlines the element under the cursor
/// and names it in a label pinned to the viewport's top-left; a click captures its
/// context and posts it to the `herdrPoint` handler, then exits. Injected on demand
/// (not at document start). A template — `point_on_js` fills the `__…__` colors from
/// the live theme so the outline and label match the app (and aren't a stray blue).
const POINT_ON_TMPL: &str = r#"(function(){
if(window.__herdrPick)return;
var box=document.createElement('div');
box.style.cssText='position:fixed;z-index:2147483647;pointer-events:none;border:1px solid __ACCENT__;background:__ACCENT_FILL__;border-radius:3px;display:none';
(document.body||document.documentElement).appendChild(box);
// A label naming the hovered element, anchored to its outline's top-left corner
// (DevTools-style), flipping just inside when there's no room above or to the left.
var lbl=document.createElement('div');
lbl.style.cssText='position:fixed;z-index:2147483647;pointer-events:none;box-sizing:border-box;max-width:calc(100vw - 16px);overflow:hidden;text-overflow:ellipsis;white-space:nowrap;background:__LBG__;color:__LFG__;border:1px solid __LBORDER__;border-radius:6px;padding:3px 8px;font:12px/1.4 -apple-system,BlinkMacSystemFont,system-ui,sans-serif;box-shadow:0 1px 4px rgba(0,0,0,0.28);display:none';
(document.body||document.documentElement).appendChild(lbl);
var cur=null,lx=0,ly=0;
// A precise CSS selector (tag plus id or classes, DevTools' `h1#entry-title` form)
// — sent to the agent so it can target the exact element.
function sel(el){if(!el||el===document.body)return 'body';var n=el.tagName.toLowerCase();if(el.id){n+='#'+el.id;}else if(el.className&&typeof el.className==='string'){var c=el.className.trim().split(/\s+/).slice(0,2).filter(Boolean);if(c.length)n+='.'+c.join('.');}return n;}
// The label: a leaf reads as its tag plus its own text (`h1 "Title"`), while a
// container — where the tag alone (`div`) says little — reads as its selector
// (`header.entry-header`) to tell it apart from its neighbours.
function desc(el){if(el.children&&el.children.length)return sel(el);var n=(el===document.body)?'body':el.tagName.toLowerCase();var t=(el.textContent||'').replace(/\s+/g,' ').trim();if(t&&t.length<=60)return n+' "'+t+'"';return n;}
function at(x,y){var el=document.elementFromPoint(x,y);if(!el||el===box||el===lbl){box.style.display='none';lbl.style.display='none';cur=null;return;}cur=el;var r=el.getBoundingClientRect();box.style.display='block';box.style.left=r.left+'px';box.style.top=r.top+'px';box.style.width=r.width+'px';box.style.height=r.height+'px';lbl.textContent=desc(el);lbl.style.display='block';var lw=lbl.offsetWidth,lh=lbl.offsetHeight;var lt=r.top-lh-2;if(lt<2)lt=r.top+2;if(lt<2)lt=2;var bot=window.innerHeight-lh-2;if(lt>bot)lt=Math.max(2,bot);var ll=r.left;if(ll<2)ll=2;var mx=window.innerWidth-lw-2;if(ll>mx)ll=Math.max(2,mx);lbl.style.left=ll+'px';lbl.style.top=lt+'px';}
function mv(e){lx=e.clientX;ly=e.clientY;at(lx,ly);}
// Scrolling moves elements under a stationary cursor: re-hit-test at the last
// pointer so the outline tracks what's actually there, not a stale rect.
function scl(){at(lx,ly);}
function styles(el){try{var cs=getComputedStyle(el);var props=['display','position','width','height','margin','padding','color','background-color','font-size','font-weight','line-height','border','border-radius','box-shadow','flex','gap','align-items','justify-content','text-align','opacity','z-index','overflow'];var out=[];for(var i=0;i<props.length;i++){var v=cs.getPropertyValue(props[i]);if(v&&v!=='none'&&v!=='normal'&&v!=='auto'&&v!=='0px'&&v!=='rgba(0, 0, 0, 0)')out.push(props[i]+': '+v);}return out.join('; ');}catch(_){return '';}}
function stop(e){e.preventDefault();e.stopPropagation();if(e.stopImmediatePropagation)e.stopImmediatePropagation();}
function clk(e){stop(e);var el=cur||e.target;var info={url:location.href,title:document.title,tag:el.tagName.toLowerCase(),selector:sel(el),text:(el.innerText||el.textContent||'').trim().slice(0,600),html:(el.outerHTML||'').slice(0,2000),css:styles(el)};try{window.webkit.messageHandlers.herdrPoint.postMessage(JSON.stringify(info));}catch(_){}
if(window.__herdrPickOff)window.__herdrPickOff();}
function esc(e){if(e.key==='Escape'){stop(e);try{window.webkit.messageHandlers.herdrPoint.postMessage('__cancel__');}catch(_){}if(window.__herdrPickOff)window.__herdrPickOff();}}
// Clickable components often navigate on mousedown/pointerdown, which fire
// before click: swallow every pointer/mouse event in the capture phase so the
// page's own handlers never run. We still capture the element on click.
var ls=[['mousemove',mv],['scroll',scl],['click',clk],['keydown',esc]];
var swallow=['mousedown','mouseup','pointerdown','pointerup','auxclick','dblclick','contextmenu'];
for(var i=0;i<swallow.length;i++)ls.push([swallow[i],stop]);
// A stylesheet beats per-element cursor rules: buttons/links keep their
// pointer cursor otherwise, so hovering one would switch away from crosshair.
var sty=document.createElement('style');sty.textContent='*{cursor:crosshair!important}';
(document.head||document.documentElement).appendChild(sty);
window.__herdrPick={ls:ls,box:box,lbl:lbl,sty:sty};
window.__herdrPickOff=function(){var p=window.__herdrPick;if(!p)return;for(var i=0;i<p.ls.length;i++)document.removeEventListener(p.ls[i][0],p.ls[i][1],true);if(p.box&&p.box.parentNode)p.box.parentNode.removeChild(p.box);if(p.lbl&&p.lbl.parentNode)p.lbl.parentNode.removeChild(p.lbl);if(p.sty&&p.sty.parentNode)p.sty.parentNode.removeChild(p.sty);window.__herdrPick=null;};
for(var j=0;j<ls.length;j++)document.addEventListener(ls[j][0],ls[j][1],true);
})();"#;

/// Fill `POINT_ON_TMPL`'s color placeholders from the live theme: the outline uses
/// the app's `accent` (the blue the address bar and the rest of the UI use), and the
/// label uses the popover/foreground/border tokens.
fn point_on_js() -> String {
    let t = crate::settings::theme();
    let col = |name: &str, fallback: &str| t.get(name).cloned().unwrap_or_else(|| fallback.to_owned());
    let accent = col("accent", "#61afef");
    let fill = accent_fill(&accent);
    POINT_ON_TMPL
        .replace("__ACCENT_FILL__", &fill)
        .replace("__ACCENT__", &accent)
        .replace("__LBG__", &col("popover", "#2b2f36"))
        .replace("__LFG__", &col("foreground", "#eeeeef"))
        .replace("__LBORDER__", &col("border", "#ffffff24"))
}

/// A `rgba(...)` fill at ~14% from a `#rrggbb` hex, for the picker's wash. Falls
/// back to the default accent wash if the color can't be parsed.
fn accent_fill(hex: &str) -> String {
    let h = hex.trim_start_matches('#');
    if h.len() >= 6
        && let (Ok(r), Ok(g), Ok(b)) = (
            u8::from_str_radix(&h[0..2], 16),
            u8::from_str_radix(&h[2..4], 16),
            u8::from_str_radix(&h[4..6], 16),
        )
    {
        return format!("rgba({r},{g},{b},0.14)");
    }
    "rgba(97,175,239,0.14)".to_owned()
}

const POINT_OFF_JS: &str = "if(window.__herdrPickOff)window.__herdrPickOff();";

/// Run picker script in herdr's isolated content world: it shares the page's DOM
/// but not its JavaScript, so the page can't reach the `herdrPoint` handler.
fn eval_in_point_world(web_view: &WKWebView, js: &str) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    // SAFETY: main thread; fire-and-forget script evaluation in the main frame.
    unsafe {
        web_view.evaluateJavaScript_inFrame_inContentWorld_completionHandler(
            &NSString::from_str(js),
            None,
            &WKContentWorld::defaultClientWorld(mtm),
            None,
        );
    }
}

/// The URL that failed, pulled from the error (so we can tell this navigation's
/// failure apart from a stale cancellation).
fn failing_url(error: &NSError) -> Option<String> {
    let info = error.userInfo();
    let key = NSString::from_str("NSErrorFailingURLStringKey");
    let obj = info.objectForKey(&key)?;
    let s = obj.downcast_ref::<NSString>()?;
    Some(s.to_string())
}

/// A short, Chrome-like name for a URL-loading error code.
fn err_name(code: isize) -> &'static str {
    match code {
        -1001 => "ERR_TIMED_OUT",
        -1003 => "ERR_NAME_NOT_RESOLVED",
        -1004 => "ERR_CONNECTION_REFUSED",
        -1005 | -999 => "ERR_CONNECTION_RESET",
        -1009 => "ERR_INTERNET_DISCONNECTED",
        -1200 | -1201 | -1202 => "ERR_SSL_PROTOCOL_ERROR",
        _ => "ERR_FAILED",
    }
}

/// The herdr-styled error page shown when a page can't load, drawn from the live
/// theme so it matches the app in light and dark. A crossed-out Lucide globe (the
/// browser's own icon) and a herdr primary button for Reload. The "proxy,
/// firewall, and DNS" line toggles a detail panel, like Chrome/Codex.
fn error_html(host: &str, code: isize) -> String {
    let err = err_name(code);
    // The host comes from a URL, so escape it before interpolating into the page
    // (a malformed host like `a<b` would otherwise inject markup).
    let host = host
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    // Follow the live theme (adapts to light/dark); fall back to the dark palette
    // if a color is missing. The Reload button mirrors herdr's secondary button
    // (a `raised` fill with a faint `border`), not a heavy solid one.
    let t = crate::settings::theme();
    let col = |name: &str, fallback: &str| t.get(name).cloned().unwrap_or_else(|| fallback.to_owned());
    let bg = col("background", "#21252b");
    let fg = col("foreground", "#eeeeef");
    let muted = col("muted", "#8b919c");
    let dim = col("dim", "#5a616d");
    let accent = col("accent", "#61afef");
    let raised = col("raised", "#30343b");
    let border = col("border", "#ffffff24");
    format!(
        r##"<!doctype html><html><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<style>
 html,body{{margin:0;height:100%;background:{bg};color:{fg};
  font-family:-apple-system,BlinkMacSystemFont,"SF Pro Text",system-ui,sans-serif;-webkit-font-smoothing:antialiased;}}
 .wrap{{max-width:560px;margin:0 auto;padding:15vh 40px 40px;}}
 .icon{{display:block;color:{dim};margin-bottom:20px;}}
 h1{{font-size:20px;font-weight:600;letter-spacing:-.01em;margin:0 0 10px;color:{fg};}}
 p{{color:{muted};font-size:13.5px;line-height:1.5;margin:4px 0;}}
 ul{{color:{muted};font-size:13.5px;margin:12px 0 0 2px;padding-left:20px;}}
 li{{margin:5px 0;}}
 a{{color:{accent};text-decoration:none;cursor:pointer;}}
 a:hover{{text-decoration:underline;}}
 .code{{color:{dim};font-size:11.5px;margin-top:22px;letter-spacing:.3px;
  font-family:ui-monospace,SFMono-Regular,Menlo,monospace;}}
 .btn{{display:inline-flex;align-items:center;gap:7px;margin-top:22px;
  background:{raised};color:{fg};border:1px solid {border};border-radius:8px;padding:0 13px;height:32px;
  font-size:12.5px;font-weight:500;cursor:pointer;-webkit-user-select:none;user-select:none;
  transition:opacity .12s;}}
 .btn:hover{{opacity:.82;}}
 .btn svg{{width:14px;height:14px;color:{muted};}}
 #more{{display:none;margin-top:22px;}}
 #more h3{{font-size:13.5px;font-weight:600;color:{fg};margin:18px 0 4px;}}
 #more p{{margin:0;font-size:13px;}}
</style></head><body><div class="wrap">
 <svg class="icon" width="34" height="34" viewBox="0 0 24 24" fill="none" stroke="currentColor"
  stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
  <circle cx="12" cy="12" r="10"/>
  <path d="M12 2a14.5 14.5 0 0 0 0 20 14.5 14.5 0 0 0 0-20"/>
  <path d="M2 12h20"/>
  <path d="m4 4 16 16"/></svg>
 <h1>This site can't be reached</h1>
 <p>{host} could not be loaded</p>
 <ul><li>Checking the connection</li>
 <li><a onclick="var m=document.getElementById('more');m.style.display=m.style.display==='block'?'none':'block'">Checking the proxy, firewall, and DNS configuration</a></li></ul>
 <div class="code">{err}</div>
 <button class="btn" onclick="location.reload()"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8"/><path d="M3 3v5h5"/></svg>Reload</button>
 <div id="more">
  <h3>Check your Internet connection</h3>
  <p>Check any cables and restart any routers, modems, or other network devices you may be using</p>
  <h3>Check your DNS settings</h3>
  <p>Contact your network administrator if you are not sure what this means</p>
  <h3>Allow herdr to access the network in your firewall or security settings</h3>
  <p>If herdr is already listed as an allowed app, try removing it from the list and adding it again</p>
  <h3>If you use a proxy server</h3>
  <p>Open your system network settings and check whether a proxy has been configured for the active network</p>
 </div>
</div></body></html>"##
    )
}

/// A native web page embedded in the window through GPUI's native-view API.
/// Dropping it (when the last clone of its [`NativeView`] element is gone too)
/// removes the view from the window.
pub struct WebView {
    webview: Retained<WKWebView>,
    /// GPUI's handle to the embedded view: render it as an element to show and
    /// position the page; GPUI owns its frame, visibility, order, and focus.
    native: NativeView,
    /// The URL last asked to load, shared with the navigation delegate so its
    /// error page can name the site and offer a retry.
    last_load: LastLoad,
    /// The URL whose error page is showing; cleared on a fresh navigation so the
    /// delegate shows the error once per navigation, not once per failure callback.
    error_for: ErrorFor,
    /// A failed load queued by the delegate for `apply_pending_error` to show.
    pending_error: PendingError,
    /// The latest element posted by the page's "point" picker, drained by the window.
    point_msg: PointMsg,
    /// The latest favicon data URL the page posted, drained by the window.
    favicon_msg: PointMsg,
    /// The latest find `{current,total}` the page posted, drained by the window.
    find_msg: PointMsg,
    /// The latest download lifecycle event (`download_event` JSON), drained by the window.
    download_msg: PointMsg,
    /// A URL a page asked to open in a new window/tab, drained by the window.
    new_window_msg: PointMsg,
    blocked_msg: PointMsg,
    /// Whether the "point" picker is active; shared with the delegate so it re-injects
    /// the picker after each navigation.
    point_on: Rc<Cell<bool>>,
    /// Kept alive so the web view's weak navigation-delegate reference stays valid.
    _nav_delegate: Retained<NavDelegate>,
    /// Kept alive so the user-content controller's script-message handler stays valid.
    _point_handler: Retained<PointHandler>,
}

/// A standard edit command, as the Edit menu sends it.
#[derive(Clone, Copy)]
pub enum Edit {
    SelectAll,
    Copy,
    Cut,
    Paste,
    Undo,
    Redo,
}

/// Accept regular HTML files in a directory narrower than the filesystem root.
pub fn html_url(path: &str) -> Option<String> {
    let input = std::path::Path::new(path);
    if !input.is_absolute() || input.is_symlink() || !input.is_file() { return None; }
    let file = input.canonicalize().ok()?;
    file.parent()?.parent()?;
    if !matches!(file.extension()?.to_str()?.to_ascii_lowercase().as_str(), "htm" | "html") { return None; }
    let url = NSURL::fileURLWithPath_isDirectory(&NSString::from_str(file.to_str()?), false);
    Some(url.absoluteString()?.to_string())
}

impl WebView {
    /// Performs an edit command in the page if it has the keyboard. Undo and redo
    /// are the window's own commands, found further along the responder chain.
    pub fn edit(&self, edit: Edit, window: &Window, cx: &App) -> bool {
        if !gpui::Focusable::focus_handle(&self.native, cx).is_focused(window) {
            return false;
        }
        let command = match edit {
            Edit::SelectAll => objc2::sel!(selectAll:),
            Edit::Copy => objc2::sel!(copy:),
            Edit::Cut => objc2::sel!(cut:),
            Edit::Paste => objc2::sel!(paste:),
            Edit::Undo => objc2::sel!(undo:),
            Edit::Redo => objc2::sel!(redo:),
        };
        // SAFETY: main thread; each command takes one sender, which may be nil.
        unsafe { self.webview.tryToPerform_with(command, None) }
    }

    /// Create a `WKWebView`, hand it to GPUI as a native view, and load `url`.
    /// Returns `None` off the main thread or where native views aren't supported.
    pub fn new(window: &mut Window, cx: &mut App, url: &str, preview: bool) -> Option<Self> {
        let mtm = MainThreadMarker::new()?;

        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(0.0, 0.0));
        // SAFETY: main thread; standard WKWebView construction with a viewport
        // script so pages fit the panel width.
        // The "point" picker, favicon reporter, and finder post through this handler.
        let point_msg: PointMsg = Rc::new(RefCell::new(None));
        let favicon_msg: PointMsg = Rc::new(RefCell::new(None));
        let find_msg: PointMsg = Rc::new(RefCell::new(None));
        let point_handler = PointHandler::new(mtm, point_msg.clone(), favicon_msg.clone(), find_msg.clone());
        let webview = unsafe {
            let config = WKWebViewConfiguration::new(mtm);
            let script = WKUserScript::initWithSource_injectionTime_forMainFrameOnly(
                WKUserScript::alloc(mtm),
                &NSString::from_str(VIEWPORT_JS),
                WKUserScriptInjectionTime::AtDocumentStart,
                false,
            );
            let fav_clear = WKUserScript::initWithSource_injectionTime_forMainFrameOnly(
                WKUserScript::alloc(mtm),
                &NSString::from_str(FAVICON_CLEAR_JS),
                WKUserScriptInjectionTime::AtDocumentStart,
                true,
            );
            let frame_scheme = WKUserScript::initWithSource_injectionTime_forMainFrameOnly(
                WKUserScript::alloc(mtm),
                &NSString::from_str(FRAME_SCHEME_JS),
                WKUserScriptInjectionTime::AtDocumentStart,
                true,
            );
            // The favicon is refreshed in didFinishNavigation (so Back/Forward
            // bfcache restores update it too), not via a document-end user script.
            let finder = WKUserScript::initWithSource_injectionTime_forMainFrameOnly(
                WKUserScript::alloc(mtm),
                &NSString::from_str(FIND_JS),
                WKUserScriptInjectionTime::AtDocumentEnd,
                true,
            );
            let ucc = config.userContentController();
            ucc.addUserScript(&script);
            ucc.addUserScript(&fav_clear);
            ucc.addUserScript(&frame_scheme);
            ucc.addUserScript(&finder);
            let handler = ProtocolObject::from_ref(&*point_handler);
            // The picker runs in herdr's own content world, so only its script can
            // post a picked element: the page's scripts can't see this handler.
            ucc.addScriptMessageHandler_contentWorld_name(handler, &WKContentWorld::defaultClientWorld(mtm), &NSString::from_str("herdrPoint"));
            ucc.addScriptMessageHandler_name(handler, &NSString::from_str("herdrFavicon"));
            ucc.addScriptMessageHandler_name(handler, &NSString::from_str("herdrFind"));
            WKWebView::initWithFrame_configuration(WKWebView::alloc(mtm), frame, &config)
        };
        // Present as a current desktop browser so sites serve their modern,
        // responsive layout (and don't fall back to an old/basic page). Also enable
        // two-finger back/forward swipes and the Web Inspector (Develop menu /
        // right-click → Inspect Element).
        unsafe {
            webview.setCustomUserAgent(Some(&NSString::from_str(
                "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 \
                 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
            )));
            webview.setAllowsBackForwardNavigationGestures(true);
            webview.setInspectable(true);
        }
        // Replace failed loads with a readable error page (network down, bad
        // host, etc.). The delegate is retained by `WebView`; the web view holds
        // only a weak reference. The same object is the UI delegate (new windows,
        // JS dialogs, file pickers).
        let last_load: LastLoad = Rc::new(RefCell::new(None));
        let error_for: ErrorFor = Rc::new(RefCell::new(None));
        let pending_error: PendingError = Rc::new(RefCell::new(None));
        let download_msg: PointMsg = Rc::new(RefCell::new(None));
        let new_window_msg: PointMsg = Rc::new(RefCell::new(None));
        let blocked_msg: PointMsg = Rc::new(RefCell::new(None));
        let point_on: Rc<Cell<bool>> = Rc::new(Cell::new(false));
        let nav_delegate =
            NavDelegate::new(mtm, last_load.clone(), error_for.clone(), pending_error.clone(), download_msg.clone(), new_window_msg.clone(), blocked_msg.clone(), point_on.clone());
        unsafe {
            webview.setNavigationDelegate(Some(ProtocolObject::from_ref(&*nav_delegate)));
            webview.setUIDelegate(Some(ProtocolObject::from_ref(&*nav_delegate)));
        }
        // Hand the view to GPUI. It must have no superview yet; GPUI retains it,
        // reparents it, and from here on owns its frame, visibility, and order.
        let ptr = NonNull::new(Retained::as_ptr(&webview) as *mut c_void)?;
        // SAFETY: `ptr` is a live `NSView` (a `WKWebView`) with no superview.
        let native = unsafe { NativeView::new(ptr, window, cx).ok()? };

        let view = WebView {
            webview,
            native,
            last_load,
            error_for,
            pending_error,
            point_msg,
            favicon_msg,
            find_msg,
            download_msg,
            new_window_msg,
            blocked_msg,
            point_on,
            _nav_delegate: nav_delegate,
            _point_handler: point_handler,
        };
        view.load_page(url, preview);
        Some(view)
    }

    /// The element that shows and positions the page. Render it where the page
    /// should appear; GPUI moves the native view to match and hides it otherwise.
    pub fn element(&self) -> NativeView {
        self.native.clone()
    }

    /// The page's title, for a tab label. `None` when the page has no title yet.
    pub fn title(&self) -> Option<String> {
        // SAFETY: main thread; plain property read.
        let t = unsafe { self.webview.title() }?.to_string();
        if t.trim().is_empty() { None } else { Some(t) }
    }

    /// The page's current URL (reflecting link clicks and redirects), for the
    /// address bar. `None` for a blank page.
    pub fn current_url(&self) -> Option<String> {
        // SAFETY: main thread; plain property reads.
        unsafe {
            let url = self.webview.URL()?;
            let s = url.absoluteString()?;
            let s = s.to_string();
            if s.is_empty() || s == "about:blank" {
                None
            } else {
                Some(s)
            }
        }
    }

    /// Whether there's a history entry to go back to (for a toolbar button).
    pub fn can_back(&self) -> bool {
        // SAFETY: main thread; a plain property read.
        unsafe { self.webview.canGoBack() }
    }

    /// Whether there's a history entry to go forward to (for a toolbar button).
    pub fn can_forward(&self) -> bool {
        // SAFETY: main thread; a plain property read.
        unsafe { self.webview.canGoForward() }
    }

    /// Go back one entry in the page's history (no-op if there is none).
    pub fn back(&self) {
        self.error_for.replace(None);
        // SAFETY: main thread; returns None (ignored) when there's no entry.
        unsafe {
            let _ = self.webview.goBack();
        }
    }

    /// Go forward one entry in the page's history (no-op if there is none).
    pub fn forward(&self) {
        self.error_for.replace(None);
        // SAFETY: main thread; returns None (ignored) when there's no entry.
        unsafe {
            let _ = self.webview.goForward();
        }
    }

    /// Reload the current page.
    pub fn reload(&self) {
        self.error_for.replace(None);
        // SAFETY: main thread.
        unsafe {
            let _ = self.webview.reload();
        }
    }

    /// Reload the page end-to-end, bypassing the cache (⌘⇧R).
    pub fn hard_reload(&self) {
        self.error_for.replace(None);
        // SAFETY: main thread.
        unsafe {
            let _ = self.webview.reloadFromOrigin();
        }
    }

    /// Stop the current load (the reload button becomes a stop button while loading).
    pub fn stop(&self) {
        // SAFETY: main thread.
        unsafe { self.webview.stopLoading() }
    }

    /// Whether a navigation is in progress (drives the loading bar).
    pub fn is_loading(&self) -> bool {
        // SAFETY: main thread; property read.
        unsafe { self.webview.isLoading() }
    }

    /// Estimated load progress in 0.0..=1.0.
    pub fn loading_progress(&self) -> f64 {
        // SAFETY: main thread; property read.
        unsafe { self.webview.estimatedProgress() }
    }

    /// Whether the pane is showing a built-in error page (or one is queued). Tools
    /// that act on real page content, like the element picker, disable here —
    /// there's nothing on the error page worth pointing at. Cleared by the next
    /// `load`/`back`/`forward`/`reload`.
    pub fn is_error_showing(&self) -> bool {
        self.error_for.borrow().is_some()
    }

    /// Take the latest favicon data URL the page posted, if any.
    pub fn take_favicon(&self) -> Option<String> {
        self.favicon_msg.borrow_mut().take()
    }

    /// The current page zoom factor (1.0 = 100%).
    pub fn zoom(&self) -> f64 {
        // SAFETY: main thread.
        unsafe { self.webview.pageZoom() }
    }

    /// Set the page zoom factor, clamped to a sane range.
    pub fn set_zoom(&self, factor: f64) {
        let factor = factor.clamp(0.25, 5.0);
        // SAFETY: main thread.
        unsafe { self.webview.setPageZoom(factor) }
    }

    /// Clear this browser's cookies, caches, and local storage (all origins).
    pub fn clear_data(&self) {
        let Some(mtm) = MainThreadMarker::new() else { return };
        // SAFETY: main thread.
        unsafe {
            let store = objc2_web_kit::WKWebsiteDataStore::defaultDataStore(mtm);
            let types = objc2_web_kit::WKWebsiteDataStore::allWebsiteDataTypes(mtm);
            let since = objc2_foundation::NSDate::distantPast();
            let done = block2::RcBlock::new(|| {});
            store.removeDataOfTypes_modifiedSince_completionHandler(&types, &since, &done);
        }
    }

    /// Find `query` on the page: highlight all matches, step to the next/previous
    /// one, and report `{current,total}` back to the `herdrFind` handler. Uses the
    /// injected JS finder (native `findString` can't report a match count).
    pub fn find(&self, query: &str, backwards: bool) {
        let q = serde_json::to_string(query).unwrap_or_else(|_| "\"\"".into());
        let dir = if backwards { "prev" } else { "next" };
        self.eval(&format!("window.__herdrFind&&window.__herdrFind({q},\"{dir}\")"));
    }

    /// Search for `query` and highlight its first match without advancing — for
    /// live find as the person types (Enter then steps through with `find`).
    pub fn find_from_start(&self, query: &str) {
        let q = serde_json::to_string(query).unwrap_or_else(|_| "\"\"".into());
        self.eval(&format!("window.__herdrFind&&window.__herdrFind({q},\"start\")"));
    }

    /// Clear the find highlights (when the find bar closes).
    pub fn find_clear(&self) {
        self.eval("window.__herdrFind&&window.__herdrFind(\"\",\"clear\")");
    }

    /// Take the latest `{current,total}` the find JS reported, if any.
    pub fn take_find(&self) -> Option<String> {
        self.find_msg.borrow_mut().take()
    }

    /// Take the latest download lifecycle event (`download_event` JSON), if any.
    pub fn take_download(&self) -> Option<String> {
        self.download_msg.borrow_mut().take()
    }

    /// Take a page navigation the allow-list cancelled, if any.
    pub fn take_blocked(&self) -> Option<String> {
        self.blocked_msg.borrow_mut().take()
    }

    /// Take a URL a page asked to open in a new window/tab, if any.
    pub fn take_new_window(&self) -> Option<String> {
        self.new_window_msg.borrow_mut().take()
    }

    /// Whether a download is currently in progress.
    pub fn is_downloading(&self) -> bool {
        self._nav_delegate.ivars().download_dest.borrow().is_some()
    }

    /// Whether anything is waiting for the window to render (loading, a download, or
    /// a message the injected JS / delegates posted). Lets a light poll re-render
    /// only when there's work, so spontaneous events (favicons, new-window links)
    /// aren't stuck until the next unrelated frame.
    pub fn has_pending(&self) -> bool {
        self.is_loading()
            || self.is_downloading()
            || self.point_msg.borrow().is_some()
            || self.favicon_msg.borrow().is_some()
            || self.find_msg.borrow().is_some()
            || self.download_msg.borrow().is_some()
            || self.new_window_msg.borrow().is_some()
            || self.blocked_msg.borrow().is_some()
    }

    /// Capture the visible page as a PNG and save it; returns the saved path.
    pub fn screenshot(&self) -> Option<std::path::PathBuf> {
        let dir = dirs_downloads();
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let path = dir.join(format!("herdr-screenshot-{stamp}.png"));
        let out = path.clone();
        // SAFETY: main thread. The snapshot completes asynchronously; encode to PNG
        // in the handler and write it to disk.
        unsafe {
            let done = block2::RcBlock::new(move |image: *mut objc2_app_kit::NSImage, _err: *mut NSError| {
                let Some(image) = (!image.is_null()).then(|| &*image) else { return };
                let Some(tiff) = image.TIFFRepresentation() else { return };
                let Some(rep) = objc2_app_kit::NSBitmapImageRep::imageRepWithData(&tiff) else { return };
                let props = objc2_foundation::NSDictionary::new();
                let Some(png) = rep.representationUsingType_properties(objc2_app_kit::NSBitmapImageFileType::PNG, &props) else { return };
                let url = objc2_foundation::NSURL::fileURLWithPath(&NSString::from_str(&out.to_string_lossy()));
                let _ = png.writeToURL_atomically(&url, true);
            });
            self.webview.takeSnapshotWithConfiguration_completionHandler(None, &done);
        }
        Some(path)
    }

    /// Turn the page's "point at an element" picker on or off.
    pub fn set_point_mode(&self, on: bool) {
        self.point_on.set(on);
        self.point_msg.borrow_mut().take();
        let js = if on { point_on_js() } else { POINT_OFF_JS.to_owned() };
        eval_in_point_world(&self.webview, &js);
    }

    /// Take the most recent element the picker posted, if any.
    pub fn take_point_message(&self) -> Option<String> {
        self.point_msg.borrow_mut().take()
    }

    fn eval(&self, js: &str) {
        // SAFETY: main thread; fire-and-forget script evaluation.
        unsafe {
            self.webview.evaluateJavaScript_completionHandler(&NSString::from_str(js), None);
        }
    }

    /// If a load failed, show its error page now (called from the render loop, so
    /// it runs outside WKWebView's failure callback where a load is ignored).
    /// Returns true if an error page was loaded. The error URL is the page's base
    /// URL, so its Reload button retries the origin.
    pub fn apply_pending_error(&self) -> bool {
        let Some((url, code)) = self.pending_error.borrow_mut().take() else {
            return false;
        };
        let host = {
            let after = url.split_once("://").map_or(url.as_str(), |(_, r)| r);
            let h = after.split(['/', '?', '#']).next().unwrap_or(after);
            if h.is_empty() { "This site".to_owned() } else { h.to_owned() }
        };
        let html = error_html(&host, code);
        // SAFETY: main thread. `loadSimulatedRequest` commits the error page as a
        // proper history entry for the failed URL (unlike `loadHTMLString`, which
        // corrupts the back/forward list), and its Reload retries that URL.
        unsafe {
            if let Some(nsurl) = NSURL::URLWithString(&NSString::from_str(&url)) {
                let req = NSURLRequest::requestWithURL(&nsurl);
                let s = NSString::from_str(&html);
                let _ = self.webview.loadSimulatedRequest_responseHTMLString(&req, &s);
            }
        }
        true
    }

    /// Navigate to `url`.
    pub fn load(&self, url: &str) {
        self.load_page(url, false);
    }

    fn load_page(&self, url: &str, preview: bool) {
        *self.last_load.borrow_mut() = Some(url.to_owned());
        self.error_for.replace(None);
        self.pending_error.replace(None);
        let s = NSString::from_str(url);
        // SAFETY: main thread; URL may be rejected (returns None) for bad input.
        unsafe {
            if let Some(nsurl) = NSURL::URLWithString(&s) {
                if preview && nsurl.isFileURL() && let Some(folder) = nsurl.URLByDeletingLastPathComponent() {
                    let _ = self.webview.loadFileURL_allowingReadAccessToURL(&nsurl, &folder);
                    return;
                }
                let req = NSURLRequest::requestWithURL(&nsurl);
                let _ = self.webview.loadRequest(&req);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::html_url;
    use std::fs;
    use std::path::PathBuf;

    /// A fresh, uniquely named directory nested well below the filesystem root,
    /// so accepted files always have a grandparent for the read-access grant.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir()
            .join(format!("herdr-html-url-{}", std::process::id()))
            .join(name);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn accepts_an_absolute_html_file_and_returns_a_file_url() {
        let dir = scratch("accepts");
        let file = dir.join("index.html");
        fs::write(&file, "<h1>hi</h1>").unwrap();
        let url = html_url(file.to_str().unwrap()).expect("a valid html file");
        assert!(url.starts_with("file://"), "{url}");
        assert!(url.ends_with("index.html"), "{url}");
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn accepts_htm_and_uppercase_extensions() {
        let dir = scratch("ext");
        for leaf in ["page.htm", "PAGE.HTML", "mixed.HtMl"] {
            let file = dir.join(leaf);
            fs::write(&file, "x").unwrap();
            assert!(html_url(file.to_str().unwrap()).is_some(), "{leaf}");
        }
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn rejects_relative_paths() {
        assert_eq!(html_url("index.html"), None);
        assert_eq!(html_url("./index.html"), None);
        assert_eq!(html_url("../index.html"), None);
    }

    #[test]
    fn rejects_a_missing_file() {
        let dir = scratch("missing");
        assert_eq!(html_url(dir.join("nope.html").to_str().unwrap()), None);
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn rejects_a_directory() {
        let dir = scratch("adir");
        assert_eq!(html_url(dir.to_str().unwrap()), None);
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn rejects_non_html_extensions_even_with_html_content() {
        let dir = scratch("notes");
        let txt = dir.join("notes.txt");
        fs::write(&txt, "<html></html>").unwrap();
        assert_eq!(html_url(txt.to_str().unwrap()), None);
        let script = dir.join("evil.sh");
        fs::write(&script, "<html></html>").unwrap();
        assert_eq!(html_url(script.to_str().unwrap()), None);
        let bare = dir.join("index");
        fs::write(&bare, "<html></html>").unwrap();
        assert_eq!(html_url(bare.to_str().unwrap()), None);
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn rejects_a_symlink_but_accepts_its_target() {
        use std::os::unix::fs::symlink;
        let dir = scratch("symlink");
        let target = dir.join("real.html");
        fs::write(&target, "<h1>hi</h1>").unwrap();
        let link = dir.join("link.html");
        symlink(&target, &link).unwrap();
        // A symlink is refused even though it points at a real HTML file, so a
        // preview can't be aimed through a link at a file elsewhere.
        assert_eq!(html_url(link.to_str().unwrap()), None);
        // The real file itself is still accepted.
        assert!(html_url(target.to_str().unwrap()).is_some());
        fs::remove_dir_all(&dir).ok();
    }
}
