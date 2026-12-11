//! System notifications over the XDG notifications D-Bus interface, via
//! `notify-rust`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::panic::AssertUnwindSafe;
use std::rc::Rc;
use std::sync::Arc;

use futures::channel::{mpsc, oneshot};
use futures::{FutureExt as _, StreamExt as _};
use gpui::{
    BackgroundExecutor, ForegroundExecutor, SharedString, SystemNotification,
    SystemNotificationResponse, Task,
};
use notify_rust::{Notification, NotificationHandle, NotificationResponse};

const DEFAULT_ACTION: &str = "default";

type ResponseCallback = Rc<RefCell<Option<Box<dyn FnMut(SystemNotificationResponse)>>>>;

enum Request {
    Show(SystemNotification, Option<String>),
    Dismiss(String, oneshot::Sender<()>),
    Finished(SharedString, u64, Option<SystemNotificationResponse>),
}

struct ActiveNotification {
    generation: u64,
    handle: Arc<NotificationHandle>,
    _wait: Task<()>,
}

pub(crate) struct SystemNotificationState {
    requests: mpsc::UnboundedSender<Request>,
    callback: ResponseCallback,
    _task: Task<()>,
}

impl SystemNotificationState {
    pub(crate) fn new(foreground: &ForegroundExecutor, background: &BackgroundExecutor) -> Self {
        let (requests, receiver) = mpsc::unbounded();
        let callback = ResponseCallback::default();
        let task = foreground.spawn(run(
            receiver,
            requests.clone(),
            callback.clone(),
            background.clone(),
        ));
        Self {
            requests,
            callback,
            _task: task,
        }
    }

    pub(crate) fn show(&self, app_name: Option<&str>, notification: SystemNotification) {
        let _ = self
            .requests
            .unbounded_send(Request::Show(notification, app_name.map(str::to_owned)));
    }

    pub(crate) fn dismiss(&self, executor: &ForegroundExecutor, tag: &str) -> Task<()> {
        let (done, wait) = oneshot::channel();
        let _ = self
            .requests
            .unbounded_send(Request::Dismiss(tag.to_owned(), done));
        executor.spawn(async move {
            let _ = wait.await;
        })
    }

    pub(crate) fn on_response(&mut self, callback: Box<dyn FnMut(SystemNotificationResponse)>) {
        *self.callback.borrow_mut() = Some(callback);
    }
}

async fn run(
    mut receiver: mpsc::UnboundedReceiver<Request>,
    requests: mpsc::UnboundedSender<Request>,
    callback: ResponseCallback,
    background: BackgroundExecutor,
) {
    let mut active = HashMap::<SharedString, ActiveNotification>::new();
    let mut generation = 0;
    // Process posts and withdrawals in call order, including a withdrawal
    // made before D-Bus has assigned an id to the corresponding post.
    while let Some(request) = receiver.next().await {
        match request {
            Request::Show(notification, app_name) => {
                let tag = notification.tag;
                let mut builder = Notification::new();
                if let Some(app_name) = &app_name {
                    builder.appname(app_name);
                }
                if let Some(previous) = active.get(&tag) {
                    builder.id(previous.handle.id());
                }
                builder
                    .summary(&notification.title)
                    .body(&notification.body)
                    .action(DEFAULT_ACTION, DEFAULT_ACTION);
                let mut action_ids = HashMap::new();
                for (index, action) in notification.actions.into_iter().enumerate() {
                    let transport_id = format!("gpui-action-{index}");
                    builder.action(&transport_id, &action.label);
                    action_ids.insert(transport_id, action.id);
                }
                let handle = match builder.show_async().await {
                    Ok(handle) => Arc::new(handle),
                    Err(error) => {
                        log::warn!("failed to show system notification: {error}");
                        continue;
                    }
                };
                generation += 1;
                let current = generation;
                let wait = background.spawn({
                    let requests = requests.clone();
                    let handle = handle.clone();
                    let tag = tag.clone();
                    async move {
                        let mut response = None;
                        // notify-rust can panic when a disappearing session bus rejects its match rules.
                        let wait = handle.wait_for_action_async(|action| {
                            let transport_id = match action {
                                NotificationResponse::Default => DEFAULT_ACTION,
                                NotificationResponse::Action(transport_id) => transport_id,
                                _ => return,
                            };
                            let Some(action_id) = response_action_id(transport_id, &action_ids)
                            else {
                                log::warn!(
                                    "system notification returned unknown action {transport_id:?}"
                                );
                                return;
                            };
                            response = Some(SystemNotificationResponse {
                                tag: tag.clone(),
                                action_id,
                            });
                        });
                        if AssertUnwindSafe(wait).catch_unwind().await.is_err() {
                            log::warn!("system notification action listener stopped unexpectedly");
                        }
                        let _ = requests.unbounded_send(Request::Finished(tag, current, response));
                    }
                });
                active.insert(
                    tag,
                    ActiveNotification {
                        generation,
                        handle,
                        _wait: wait,
                    },
                );
            }
            Request::Dismiss(tag, done) => {
                if let Some(previous) = active.remove(tag.as_str()) {
                    previous.handle.close_async().await;
                }
                let _ = done.send(());
            }
            Request::Finished(tag, generation, response) => {
                if active
                    .get(&tag)
                    .is_some_and(|current| current.generation == generation)
                {
                    active.remove(&tag);
                    if let Some(response) = response {
                        // The callback can call on_response again.
                        let handler = callback.borrow_mut().take();
                        if let Some(mut handler) = handler {
                            handler(response);
                            callback.borrow_mut().get_or_insert(handler);
                        }
                    }
                }
            }
        }
    }
}

fn response_action_id(
    transport_id: &str,
    action_ids: &HashMap<String, SharedString>,
) -> Option<Option<SharedString>> {
    if transport_id == DEFAULT_ACTION {
        Some(None)
    } else {
        action_ids.get(transport_id).cloned().map(Some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caller_action_ids_do_not_collide_with_transport_action_ids() {
        let action_ids = HashMap::from([
            ("gpui-action-0".to_string(), SharedString::from("default")),
            ("gpui-action-1".to_string(), SharedString::from("__closed")),
        ]);

        assert_eq!(response_action_id(DEFAULT_ACTION, &action_ids), Some(None));
        assert_eq!(
            response_action_id("gpui-action-0", &action_ids),
            Some(Some("default".into()))
        );
        assert_eq!(
            response_action_id("gpui-action-1", &action_ids),
            Some(Some("__closed".into()))
        );
        assert_eq!(response_action_id("unknown", &action_ids), None);
    }
}
