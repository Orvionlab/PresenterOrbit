use super::{ui, view::SettingsView};
use gpui::{prelude::*, AnyElement, Context};
use orbit_host::{
    soundboard::{
        oauth::{self, LoginError, Session},
        SearchError,
    },
    Host,
};
use orbit_ui::{controls::ActionButton, Translator};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

#[derive(Default)]
pub(crate) enum Account {
    #[default]
    Unloaded,
    Updating,
    SignedOut,
    Pending(Arc<AtomicBool>),
    Connected(Session, Result<String, SearchError>),
    DeleteFailed(Session),
    Failed(LoginError),
}

impl Account {
    pub(crate) fn session(&self) -> Option<Session> {
        match self {
            Self::Connected(session, _) => Some(session.clone()),
            _ => None,
        }
    }

    fn identify(session: Session) -> Self {
        let username = session.username();
        if matches!(username, Err(SearchError::SignedOut)) {
            return match session.forget() {
                Ok(()) => Self::SignedOut,
                Err(_) => Self::DeleteFailed(session),
            };
        }
        Self::Connected(session, username)
    }

    // Only consult the OS credential store when the user opens a Freesound surface.
    pub(crate) fn restore(&mut self, host: Host, cx: &mut Context<Self>) {
        if !matches!(self, Self::Unloaded) {
            return;
        }
        *self = Self::Updating;
        cx.notify();
        cx.spawn(async move |account, cx| {
            let result = cx
                .background_spawn(async move {
                    oauth::restore(&host).map(|session| session.map(Self::identify))
                })
                .await;
            let _ = account.update(cx, |account, cx| {
                *account = match result {
                    Ok(Some(connected)) => connected,
                    Ok(None) => Self::SignedOut,
                    Err(error) => Self::Failed(error),
                };
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn disconnect(&mut self, cx: &mut Context<Self>) {
        let session = match self {
            Self::Pending(cancel) => {
                cancel.store(true, Ordering::Release);
                *self = Self::SignedOut;
                cx.notify();
                return;
            }
            Self::Connected(session, _) | Self::DeleteFailed(session) => session.clone(),
            _ => return,
        };
        *self = Self::Updating;
        cx.notify();
        cx.spawn(async move |account, cx| {
            let worker = session.clone();
            let result = cx.background_spawn(async move { worker.forget() }).await;
            let _ = account.update(cx, |account, cx| {
                *account = if result.is_ok() {
                    Self::SignedOut
                } else {
                    Self::DeleteFailed(session)
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle(&mut self, host: Host, cx: &mut Context<Self>) {
        match self {
            Self::Pending(_) | Self::Connected(..) | Self::DeleteFailed(_) => {
                return self.disconnect(cx)
            }
            Self::Unloaded | Self::Updating => return,
            Self::SignedOut | Self::Failed(_) => {}
        }
        let cancel = Arc::new(AtomicBool::new(false));
        *self = Self::Pending(cancel.clone());
        cx.notify();
        let message = cx.global::<Translator>().t("freesound.browser");
        cx.spawn(async move |account, cx| {
            let worker = cancel.clone();
            let result = cx
                .background_spawn(async move { oauth::login(&host, &worker, &message) })
                .await;
            if cancel.load(Ordering::Acquire) {
                return;
            }
            let result = match result {
                Ok(session) => {
                    // Once the browser response is accepted, finish saving before allowing sign-out.
                    if account
                        .update(cx, |account, cx| {
                            *account = Self::Updating;
                            cx.notify();
                        })
                        .is_err()
                    {
                        return;
                    }
                    cx.background_spawn(async move {
                        session.remember().map(|()| Self::identify(session))
                    })
                    .await
                }
                Err(error) => Err(error),
            };
            let _ = account.update(cx, |account, cx| {
                *account = match result {
                    Ok(connected) => connected,
                    Err(error) => Self::Failed(error),
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn labels(&self) -> (Option<&'static str>, &'static str) {
        let status = match self {
            Self::Connected(_, Ok(_)) => return (None, "freesound.logout"),
            Self::Connected(_, Err(error)) => {
                return (
                    Some(match error {
                        SearchError::RateLimited => "soundboard.rateLimited",
                        SearchError::Storage => "freesound.storage",
                        SearchError::Refresh => "freesound.refreshFailed",
                        _ => "freesound.profileFailed",
                    }),
                    "freesound.logout",
                )
            }
            Self::DeleteFailed(_) => return (Some("freesound.deleteFailed"), "freesound.logout"),
            Self::Pending(_) => return (Some("freesound.waiting"), "common.cancel"),
            Self::Unloaded
            | Self::Updating
            | Self::SignedOut
            | Self::Failed(LoginError::Cancelled) => return (None, "freesound.login"),
            Self::Failed(LoginError::Configuration) => "freesound.configuration",
            Self::Failed(LoginError::Browser) => "freesound.browserFailed",
            Self::Failed(LoginError::Listener) => "freesound.listener",
            Self::Failed(LoginError::TimedOut) => "freesound.timeout",
            Self::Failed(LoginError::Denied) => "freesound.denied",
            Self::Failed(LoginError::Storage) => "freesound.storage",
            Self::Failed(LoginError::Exchange | LoginError::Revoked) => "freesound.failed",
        };
        (Some(status), "freesound.login")
    }
}

impl SettingsView {
    pub(super) fn integrations_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.global::<Translator>();
        let account = self.runtime.freesound.clone();
        let host = self.runtime.host.clone();
        let (status, action) = account.read(cx).labels();
        let name = match account.read(cx) {
            Account::Connected(_, Ok(username)) => Some(username.clone()),
            _ => None,
        };
        let busy = matches!(account.read(cx), Account::Updating | Account::Unloaded);
        ui::stack(cx)
            .child(ui::title(t.t("settings.nav.integrations"), cx))
            .child(ui::heading(t.t("soundboard.freesound"), cx))
            .child(
                ui::action_row(cx)
                    .child(
                        ActionButton::new("freesound-login", t.t(action))
                            .disabled(busy)
                            .on_click(move |_, _, cx| {
                                account.update(cx, |account, cx| account.toggle(host.clone(), cx));
                            }),
                    )
                    .when_some(name, |row, username| row.child(ui::muted(username, cx)))
                    .when_some(status, |row, key| row.child(ui::muted(t.t(key), cx))),
            )
            .into_any_element()
    }
}
