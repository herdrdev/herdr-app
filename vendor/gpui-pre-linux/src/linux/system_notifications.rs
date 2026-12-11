//! System notifications over the XDG notifications D-Bus interface.

use std::cell::RefCell;
use std::rc::Rc;

pub(crate) type PendingActivationToken = Rc<RefCell<Option<String>>>;

#[cfg(any(feature = "wayland", feature = "x11"))]
mod dbus {
    use std::collections::HashMap;
    use std::io::ErrorKind;
    use std::time::Duration;

    use ashpd::zbus::message::Sequence;
    use ashpd::zbus::zvariant::Value;
    use ashpd::zbus::{Connection, Proxy};
    use futures::channel::{mpsc, oneshot};
    use futures::{FutureExt as _, StreamExt as _};
    use gpui::{
        BackgroundExecutor, ForegroundExecutor, SharedString, SystemNotification,
        SystemNotificationResponse, Task,
    };

    use super::PendingActivationToken;

    const BUS_NAME: &str = "org.freedesktop.Notifications";
    const OBJECT_PATH: &str = "/org/freedesktop/Notifications";
    const INTERFACE: &str = "org.freedesktop.Notifications";
    const DBUS_BUS_NAME: &str = "org.freedesktop.DBus";
    const DBUS_OBJECT_PATH: &str = "/org/freedesktop/DBus";
    const DBUS_INTERFACE: &str = "org.freedesktop.DBus";
    const DEFAULT_ACTION: &str = "default";
    const METHOD_TIMEOUT: Duration = Duration::from_secs(10);

    type ResponseCallback =
        std::rc::Rc<std::cell::RefCell<Option<Box<dyn FnMut(SystemNotificationResponse)>>>>;

    enum Request {
        Show(SystemNotification, Option<String>),
        Dismiss(String, oneshot::Sender<()>),
    }

    enum SignalEvent<P = Sequence> {
        OwnerChanged {
            recv_pos: P,
            new_owner: Option<String>,
        },
        ActivationToken {
            owner: Option<String>,
            recv_pos: P,
            id: u32,
            token: String,
        },
        ActionInvoked {
            owner: Option<String>,
            recv_pos: P,
            id: u32,
            transport_id: String,
        },
        NotificationClosed {
            owner: Option<String>,
            recv_pos: P,
            id: u32,
        },
    }

    struct Activated {
        response: SystemNotificationResponse,
        activation_token: Option<String>,
    }

    #[derive(Debug)]
    struct ActiveNotification<P = Sequence> {
        tag: SharedString,
        owner: Option<String>,
        reply_recv_pos: P,
        action_ids: HashMap<String, SharedString>,
        activation_token: Option<String>,
    }

    struct ActiveMap<P = Sequence> {
        owner: Option<String>,
        owner_recv_pos: Option<P>,
        by_id: HashMap<u32, ActiveNotification<P>>,
        id_by_tag: HashMap<SharedString, u32>,
    }

    impl<P> Default for ActiveMap<P> {
        fn default() -> Self {
            Self {
                owner: None,
                owner_recv_pos: None,
                by_id: HashMap::new(),
                id_by_tag: HashMap::new(),
            }
        }
    }

    impl<P: Copy + Ord> ActiveMap<P> {
        fn record_show(
            &mut self,
            tag: SharedString,
            owner: Option<String>,
            reply_recv_pos: P,
            id: u32,
            action_ids: HashMap<String, SharedString>,
        ) {
            if owner.is_some() && self.owner != owner {
                self.by_id.clear();
                self.id_by_tag.clear();
                self.owner = owner.clone();
            }
            if self.owner_recv_pos.is_none_or(|pos| reply_recv_pos > pos) {
                self.owner_recv_pos = Some(reply_recv_pos);
            }
            if let Some(previous) = self.by_id.remove(&id)
                && previous.tag != tag
                && self.id_by_tag.get(&previous.tag) == Some(&id)
            {
                self.id_by_tag.remove(&previous.tag);
            }
            if let Some(old_id) = self.id_by_tag.insert(tag.clone(), id)
                && old_id != id
            {
                self.by_id.remove(&old_id);
            }
            self.by_id.insert(
                id,
                ActiveNotification {
                    tag,
                    owner,
                    reply_recv_pos,
                    action_ids,
                    activation_token: None,
                },
            );
        }

        fn remove_by_id(&mut self, id: u32) -> Option<ActiveNotification<P>> {
            let entry = self.by_id.remove(&id)?;
            if self.id_by_tag.get(&entry.tag) == Some(&id) {
                self.id_by_tag.remove(&entry.tag);
            }
            Some(entry)
        }

        fn remove_by_tag(&mut self, tag: &str) -> Option<(u32, Option<String>)> {
            let id = self.id_by_tag.remove(tag)?;
            let owner = self.by_id.remove(&id).and_then(|entry| entry.owner);
            Some((id, owner))
        }

        fn target_for_tag(&self, tag: &str) -> Option<(u32, Option<String>)> {
            let &id = self.id_by_tag.get(tag)?;
            let owner = self.by_id.get(&id).and_then(|entry| entry.owner.clone());
            Some((id, owner))
        }

        fn matches_entry(
            entry: &ActiveNotification<P>,
            owner: &Option<String>,
            recv_pos: P,
        ) -> bool {
            if entry.owner.is_some() && owner.is_some() && entry.owner != *owner {
                return false;
            }
            recv_pos > entry.reply_recv_pos
        }

        fn handle_signal(&mut self, event: SignalEvent<P>) -> Option<Activated> {
            match event {
                SignalEvent::OwnerChanged {
                    recv_pos,
                    new_owner,
                } => {
                    if self.owner_recv_pos.is_some_and(|pos| recv_pos <= pos) {
                        return None;
                    }
                    self.owner_recv_pos = Some(recv_pos);
                    if self.owner != new_owner {
                        self.by_id.clear();
                        self.id_by_tag.clear();
                        self.owner = new_owner;
                    }
                    None
                }
                SignalEvent::ActivationToken {
                    owner,
                    recv_pos,
                    id,
                    token,
                } => {
                    if let Some(entry) = self.by_id.get_mut(&id)
                        && Self::matches_entry(entry, &owner, recv_pos)
                    {
                        entry.activation_token = Some(token);
                    }
                    None
                }
                SignalEvent::ActionInvoked {
                    owner,
                    recv_pos,
                    id,
                    transport_id,
                } => {
                    let matches = self
                        .by_id
                        .get(&id)
                        .is_some_and(|entry| Self::matches_entry(entry, &owner, recv_pos));
                    if !matches {
                        return None;
                    }
                    let entry = self.remove_by_id(id)?;
                    if let Some(action_id) = response_action_id(&transport_id, &entry.action_ids) {
                        Some(Activated {
                            response: SystemNotificationResponse {
                                tag: entry.tag,
                                action_id,
                            },
                            activation_token: entry.activation_token,
                        })
                    } else {
                        log::warn!("system notification returned unknown action {transport_id:?}");
                        None
                    }
                }
                SignalEvent::NotificationClosed {
                    owner,
                    recv_pos,
                    id,
                } => {
                    let matches = self
                        .by_id
                        .get(&id)
                        .is_some_and(|entry| Self::matches_entry(entry, &owner, recv_pos));
                    if matches {
                        self.remove_by_id(id);
                    }
                    None
                }
            }
        }
    }

    pub(crate) struct SystemNotificationState {
        requests: mpsc::UnboundedSender<Request>,
        callback: ResponseCallback,
        _foreground_task: Task<()>,
        _background_task: Task<()>,
    }

    impl SystemNotificationState {
        pub(crate) fn new(
            foreground: &ForegroundExecutor,
            background: &BackgroundExecutor,
            pending_activation_token: PendingActivationToken,
        ) -> Self {
            let (requests, request_rx) = mpsc::unbounded();
            let (activated_tx, mut activated_rx) = mpsc::unbounded::<Activated>();
            let callback = ResponseCallback::default();
            let foreground_callback = callback.clone();
            let foreground_task = foreground.spawn(async move {
                while let Some(Activated {
                    response,
                    activation_token,
                }) = activated_rx.next().await
                {
                    let _token_guard =
                        ActivationTokenGuard::set(&pending_activation_token, activation_token);
                    // The callback can call on_response again.
                    let handler = foreground_callback.borrow_mut().take();
                    if let Some(mut handler) = handler {
                        handler(response);
                        foreground_callback.borrow_mut().get_or_insert(handler);
                    }
                }
            });
            let bg = background.clone();
            let background_task = background.spawn(run_background(bg, request_rx, activated_tx));
            Self {
                requests,
                callback,
                _foreground_task: foreground_task,
                _background_task: background_task,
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

        pub(crate) fn on_response(
            &mut self,
            callback: Box<dyn FnMut(SystemNotificationResponse)>,
        ) {
            *self.callback.borrow_mut() = Some(callback);
        }
    }

    struct ActivationTokenGuard<'a> {
        slot: &'a PendingActivationToken,
    }

    impl<'a> ActivationTokenGuard<'a> {
        fn set(slot: &'a PendingActivationToken, token: Option<String>) -> Self {
            *slot.borrow_mut() = token.filter(|token| !token.is_empty());
            Self { slot }
        }
    }

    impl Drop for ActivationTokenGuard<'_> {
        fn drop(&mut self) {
            *self.slot.borrow_mut() = None;
        }
    }

    struct NotificationSession {
        connection: Connection,
        signals: mpsc::UnboundedReceiver<SignalEvent>,
        _signal_reader: Task<()>,
        active: ActiveMap,
    }

    impl NotificationSession {
        async fn connect_on(
            background: &BackgroundExecutor,
            connection: Connection,
        ) -> ashpd::zbus::Result<Self> {
            let proxy = Proxy::new(&connection, BUS_NAME, OBJECT_PATH, INTERFACE).await?;
            let dbus_proxy =
                Proxy::new(&connection, DBUS_BUS_NAME, DBUS_OBJECT_PATH, DBUS_INTERFACE).await?;
            // Drain zbus's bounded signal streams continuously in a dedicated task so a burst
            // of signals while a Notify/CloseNotification reply is in flight cannot block
            // the zbus socket reader. Each message carries its connection recv_position() so
            // owner changes and notification signals stay strictly ordered against replies.
            let mut stream = proxy.receive_all_signals().await?;
            let mut owner_changes = dbus_proxy
                .receive_signal_with_args("NameOwnerChanged", &[(0, BUS_NAME)])
                .await?;
            let (signal_tx, signals) = mpsc::unbounded();
            let signal_reader = background.spawn(async move {
                loop {
                    let event = futures::select! {
                        message = owner_changes.next().fuse() => {
                            let Some(message) = message else { break };
                            let recv_pos = message.recv_position();
                            message
                                .body()
                                .deserialize::<(String, String, String)>()
                                .ok()
                                .map(|(_name, _old_owner, new_owner)| SignalEvent::OwnerChanged {
                                    recv_pos,
                                    new_owner: (!new_owner.is_empty()).then_some(new_owner),
                                })
                        }
                        message = stream.next().fuse() => {
                            let Some(message) = message else { break };
                            let header = message.header();
                            let owner = header.sender().map(|sender| sender.as_str().to_owned());
                            let recv_pos = message.recv_position();
                            match header.member().map(|member| member.as_str()) {
                                Some("ActivationToken") => message
                                    .body()
                                    .deserialize::<(u32, String)>()
                                    .ok()
                                    .map(|(id, token)| SignalEvent::ActivationToken {
                                        owner,
                                        recv_pos,
                                        id,
                                        token,
                                    }),
                                Some("ActionInvoked") => message
                                    .body()
                                    .deserialize::<(u32, String)>()
                                    .ok()
                                    .map(|(id, transport_id)| SignalEvent::ActionInvoked {
                                        owner,
                                        recv_pos,
                                        id,
                                        transport_id,
                                    }),
                                Some("NotificationClosed") => message
                                    .body()
                                    .deserialize::<(u32, u32)>()
                                    .ok()
                                    .map(|(id, _reason)| SignalEvent::NotificationClosed {
                                        owner,
                                        recv_pos,
                                        id,
                                    }),
                                _ => None,
                            }
                        }
                    };
                    if let Some(event) = event
                        && signal_tx.unbounded_send(event).is_err()
                    {
                        break;
                    }
                }
            });
            Ok(Self {
                connection,
                signals,
                _signal_reader: signal_reader,
                active: ActiveMap::default(),
            })
        }

        async fn connect(background: &BackgroundExecutor) -> ashpd::zbus::Result<Self> {
            let connection = ashpd::zbus::connection::Builder::session()?
                .method_timeout(METHOD_TIMEOUT)
                .build()
                .await?;
            Self::connect_on(background, connection).await
        }

        async fn call_notify(
            &self,
            destination: &str,
            app_name: &str,
            replaces_id: u32,
            title: &str,
            body: &str,
            action_refs: &[&str],
        ) -> ashpd::zbus::Result<ashpd::zbus::Message> {
            let hints: HashMap<&str, Value<'_>> = HashMap::new();
            self.connection
                .call_method(
                    Some(destination),
                    OBJECT_PATH,
                    Some(INTERFACE),
                    "Notify",
                    &(
                        app_name,
                        replaces_id,
                        "",
                        title,
                        body,
                        action_refs,
                        hints,
                        -1i32,
                    ),
                )
                .await
        }

        /// Returns `true` if the session connection is broken and should be dropped.
        async fn handle_request(&mut self, request: Request) -> bool {
            match request {
                Request::Show(notification, app_name) => {
                    let tag = notification.tag;
                    let mut actions: Vec<String> =
                        Vec::with_capacity(2 + notification.actions.len() * 2);
                    actions.push(DEFAULT_ACTION.to_owned());
                    actions.push(DEFAULT_ACTION.to_owned());
                    let mut action_ids = HashMap::new();
                    for (index, action) in notification.actions.into_iter().enumerate() {
                        let transport_id = format!("gpui-action-{index}");
                        actions.push(transport_id.clone());
                        actions.push(action.label.to_string());
                        action_ids.insert(transport_id, action.id);
                    }
                    let action_refs: Vec<&str> = actions.iter().map(String::as_str).collect();
                    let app_name = app_name.as_deref().unwrap_or("");
                    let reply = match self.active.target_for_tag(&tag) {
                        Some((replaces_id, Some(owner))) => {
                            // Address replacements to the unique owner that issued replaces_id
                            // so a restarted daemon cannot replace an unrelated alert.
                            match self
                                .call_notify(
                                    &owner,
                                    app_name,
                                    replaces_id,
                                    notification.title.as_ref(),
                                    notification.body.as_ref(),
                                    &action_refs,
                                )
                                .await
                            {
                                Err(error) if is_missing_owner_error(&error) => {
                                    self.call_notify(
                                        BUS_NAME,
                                        app_name,
                                        0,
                                        notification.title.as_ref(),
                                        notification.body.as_ref(),
                                        &action_refs,
                                    )
                                    .await
                                }
                                other => other,
                            }
                        }
                        _ => {
                            self.call_notify(
                                BUS_NAME,
                                app_name,
                                0,
                                notification.title.as_ref(),
                                notification.body.as_ref(),
                                &action_refs,
                            )
                            .await
                        }
                    };
                    match reply {
                        Ok(message) => {
                            let owner = message
                                .header()
                                .sender()
                                .map(|sender| sender.as_str().to_owned());
                            let reply_recv_pos = message.recv_position();
                            match message.body().deserialize::<u32>() {
                                Ok(id) => {
                                    self.active.record_show(
                                        tag,
                                        owner,
                                        reply_recv_pos,
                                        id,
                                        action_ids,
                                    );
                                }
                                Err(error) => {
                                    log::warn!("unexpected Notify reply payload: {error}");
                                }
                            }
                            false
                        }
                        Err(error) => {
                            if is_timeout_dbus_error(&error) {
                                // A timed-out replacement may still have been applied by the
                                // daemon; drop only this uncertain tag so old actions cannot
                                // misdispatch on the new notification while keeping other tags.
                                self.active.remove_by_tag(&tag);
                            }
                            log::warn!("failed to show system notification: {error}");
                            is_fatal_dbus_error(&error)
                        }
                    }
                }
                Request::Dismiss(tag, done) => {
                    let fatal = if let Some((id, owner)) = self.active.remove_by_tag(&tag) {
                        // Only withdraw via the unique owner that issued this ID; if no owner
                        // was recorded or the owner is gone, do not risk closing another daemon's
                        // alert with the same numeric ID.
                        if let Some(owner) = owner {
                            match self
                                .connection
                                .call_method(
                                    Some(owner.as_str()),
                                    OBJECT_PATH,
                                    Some(INTERFACE),
                                    "CloseNotification",
                                    &(id,),
                                )
                                .await
                            {
                                Ok(_) => false,
                                Err(error) if is_missing_owner_error(&error) => false,
                                Err(error) => {
                                    log::warn!("failed to dismiss system notification: {error}");
                                    is_fatal_dbus_error(&error)
                                }
                            }
                        } else {
                            false
                        }
                    } else {
                        false
                    };
                    let _ = done.send(());
                    fatal
                }
            }
        }
    }

    fn is_missing_owner_error(error: &ashpd::zbus::Error) -> bool {
        matches!(
            error,
            ashpd::zbus::Error::MethodError(name, _, _)
                if matches!(
                    name.as_str(),
                    "org.freedesktop.DBus.Error.ServiceUnknown"
                        | "org.freedesktop.DBus.Error.NameHasNoOwner"
                )
        )
    }

    fn is_timeout_dbus_error(error: &ashpd::zbus::Error) -> bool {
        matches!(
            error,
            ashpd::zbus::Error::InputOutput(io) if io.kind() == ErrorKind::TimedOut
        )
    }

    fn is_fatal_dbus_error(error: &ashpd::zbus::Error) -> bool {
        match error {
            ashpd::zbus::Error::InputOutput(io) => io.kind() != ErrorKind::TimedOut,
            ashpd::zbus::Error::InterfaceNotFound => true,
            _ => false,
        }
    }

    async fn run_background(
        background: BackgroundExecutor,
        mut requests: mpsc::UnboundedReceiver<Request>,
        activated: mpsc::UnboundedSender<Activated>,
    ) {
        let mut session: Option<NotificationSession> = None;

        loop {
            if let Some(active) = session.as_mut() {
                let mut drop_session = false;
                futures::select_biased! {
                    signal = active.signals.next().fuse() => {
                        match signal {
                            Some(event) => {
                                if let Some(result) = active.active.handle_signal(event) {
                                    let _ = activated.unbounded_send(result);
                                }
                            }
                            None => drop_session = true,
                        }
                    }
                    request = requests.next().fuse() => {
                        let Some(request) = request else { break };
                        drop_session = active.handle_request(request).await;
                    }
                }
                if drop_session {
                    session = None;
                }
            } else {
                let Some(request) = requests.next().await else {
                    break;
                };
                match request {
                    Request::Dismiss(_tag, done) => {
                        let _ = done.send(());
                    }
                    request @ Request::Show(_, _) => {
                        match NotificationSession::connect(&background).await {
                            Ok(mut connected) => {
                                if !connected.handle_request(request).await {
                                    session = Some(connected);
                                }
                            }
                            Err(error) => {
                                log::warn!(
                                    "failed to connect to system notification service: {error}"
                                );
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

        #[test]
        fn activation_token_guard_clears_slot_on_drop() {
            let slot: PendingActivationToken = std::rc::Rc::new(std::cell::RefCell::new(None));
            {
                let _guard = ActivationTokenGuard::set(&slot, Some("token-123".to_string()));
                assert_eq!(slot.borrow().as_deref(), Some("token-123"));
            }
            assert_eq!(*slot.borrow(), None);

            {
                let _guard = ActivationTokenGuard::set(&slot, Some(String::new()));
                assert_eq!(*slot.borrow(), None);
            }
        }

        #[test]
        fn same_id_replacement_orders_by_recv_position() {
            let mut active = ActiveMap::<usize>::default();
            let owner = Some(":1.10".to_string());
            active.record_show("t".into(), owner.clone(), 10, 1, HashMap::new());
            // Replacement returns same id=1 at recv_pos 20.
            active.record_show("t".into(), owner.clone(), 20, 1, HashMap::new());

            // Pre-reply signals (recv_pos <= 20) are discarded.
            assert!(active
                .handle_signal(SignalEvent::ActivationToken {
                    owner: owner.clone(),
                    recv_pos: 18,
                    id: 1,
                    token: "stale-token".into(),
                })
                .is_none());
            assert!(active
                .handle_signal(SignalEvent::ActionInvoked {
                    owner: owner.clone(),
                    recv_pos: 19,
                    id: 1,
                    transport_id: DEFAULT_ACTION.into(),
                })
                .is_none());
            assert!(active
                .handle_signal(SignalEvent::NotificationClosed {
                    owner: owner.clone(),
                    recv_pos: 20,
                    id: 1,
                })
                .is_none());

            // Post-reply signals (recv_pos > 20) fire with the new token.
            assert!(active
                .handle_signal(SignalEvent::ActivationToken {
                    owner: owner.clone(),
                    recv_pos: 21,
                    id: 1,
                    token: "fresh-token".into(),
                })
                .is_none());
            let activated = active
                .handle_signal(SignalEvent::ActionInvoked {
                    owner,
                    recv_pos: 22,
                    id: 1,
                    transport_id: DEFAULT_ACTION.into(),
                })
                .expect("fresh click should fire");
            assert_eq!(activated.response.tag, "t");
            assert_eq!(activated.activation_token.as_deref(), Some("fresh-token"));
        }

        #[test]
        fn queued_owner_transitions_older_than_reply_do_not_erase_new_alert() {
            let mut active = ActiveMap::<usize>::default();
            active.record_show("a".into(), Some(":1.10".into()), 5, 1, HashMap::new());
            // Daemon restarts at recv_pos 12 (None) and 13 (:1.99), then replies to B at 15.
            active.record_show("b".into(), Some(":1.99".into()), 15, 1, HashMap::new());

            // Replaying earlier queued owner changes must not clear B.
            active.handle_signal(SignalEvent::OwnerChanged {
                recv_pos: 12,
                new_owner: None,
            });
            active.handle_signal(SignalEvent::OwnerChanged {
                recv_pos: 13,
                new_owner: Some(":1.99".into()),
            });
            assert_eq!(
                active.target_for_tag("b"),
                Some((1, Some(":1.99".to_string())))
            );
            assert_eq!(active.target_for_tag("a"), None);

            // A genuine later departure (recv_pos 20) does clear B.
            active.handle_signal(SignalEvent::OwnerChanged {
                recv_pos: 20,
                new_owner: None,
            });
            assert_eq!(active.target_for_tag("b"), None);
        }

        #[test]
        fn method_timeout_is_not_fatal_to_session() {
            let timeout = ashpd::zbus::Error::InputOutput(std::sync::Arc::new(
                std::io::Error::new(ErrorKind::TimedOut, "method timed out"),
            ));
            assert!(!is_fatal_dbus_error(&timeout));

            let broken = ashpd::zbus::Error::InputOutput(std::sync::Arc::new(
                std::io::Error::new(ErrorKind::BrokenPipe, "disconnected"),
            ));
            assert!(is_fatal_dbus_error(&broken));
        }
    }
}

#[cfg(any(feature = "wayland", feature = "x11"))]
pub(crate) use dbus::SystemNotificationState;

#[cfg(not(any(feature = "wayland", feature = "x11")))]
pub(crate) struct SystemNotificationState;

#[cfg(not(any(feature = "wayland", feature = "x11")))]
impl SystemNotificationState {
    pub(crate) fn new(
        _foreground: &gpui::ForegroundExecutor,
        _background: &gpui::BackgroundExecutor,
        _pending_activation_token: PendingActivationToken,
    ) -> Self {
        Self
    }

    pub(crate) fn show(&self, _app_name: Option<&str>, _notification: gpui::SystemNotification) {}

    pub(crate) fn dismiss(
        &self,
        executor: &gpui::ForegroundExecutor,
        _tag: &str,
    ) -> gpui::Task<()> {
        executor.spawn(async {})
    }

    pub(crate) fn on_response(
        &mut self,
        _callback: Box<dyn FnMut(gpui::SystemNotificationResponse)>,
    ) {
    }
}
