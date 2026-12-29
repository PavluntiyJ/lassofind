//! XDG GlobalShortcuts. The desktop owns the binding and may override
//! preferred_trigger. Keep the session connection alive while listening.
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use crate::i18n::tr;
use futures_util::{StreamExt, future};
use tauri::{AppHandle, Emitter, Manager};
use vs_core::platform::Accelerator;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};
use zbus::{Connection, Proxy};

const SERVICE: &str = "org.freedesktop.portal.Desktop";
const PATH: &str = "/org/freedesktop/portal/desktop";
const INTERFACE: &str = "org.freedesktop.portal.GlobalShortcuts";
/// Error text of a dialog the user closed; compared, not shown.
const DECLINED: &str = "declined";
const ID: &str = "capture";
const RECONNECT_ATTEMPTS: u32 = 5;
const RECONNECT_DELAY: Duration = Duration::from_secs(3);
/// Name of the installed `.desktop` file (packaging/linux).
const APP_ID: &str = "lassofind";
type Properties = HashMap<String, OwnedValue>;
type Shortcuts = Vec<(String, Properties)>;
type Session = (Proxy<'static>, OwnedObjectPath);

#[derive(Default)]
struct Portal(Mutex<Option<Session>>);

fn trigger(acc: &Accelerator) -> String {
    let mut keys = Vec::new();
    for (enabled, modifier) in [
        (acc.ctrl, "CTRL"),
        (acc.alt, "ALT"),
        (acc.shift, "SHIFT"),
        (acc.meta, "LOGO"),
    ] {
        if enabled {
            keys.push(modifier);
        }
    }
    let lower = acc.key.to_ascii_lowercase();
    keys.push(match acc.key.as_str() {
        "Space" => "space",
        "PrintScreen" => "Print",
        "PageUp" => "Page_Up",
        "PageDown" => "Page_Down",
        k if k.len() == 1 => &lower,
        k => k,
    });
    keys.join("+")
}

fn token() -> String {
    format!("vs_{}", gtk::glib::uuid_string_random().replace('-', "_"))
}

// Subscribe before sending the request: the portal may respond immediately.
async fn request<B: serde::Serialize + zbus::zvariant::Type>(
    proxy: &Proxy<'_>,
    method: &str,
    token: &str,
    body: &B,
) -> Result<Properties, Box<dyn std::error::Error + Send + Sync>> {
    let bus = proxy.connection();
    let sender = bus
        .unique_name()
        .ok_or("Missing bus name")?
        .as_str()
        .trim_start_matches(':')
        .replace('.', "_");
    let path = format!("{PATH}/request/{sender}/{token}");
    let req = Proxy::new(
        bus,
        SERVICE,
        path.as_str(),
        "org.freedesktop.portal.Request",
    )
    .await?;
    let mut responses = req.receive_signal("Response").await?;
    let handle: OwnedObjectPath = proxy.call(method, body).await?;
    if handle.as_str() != path {
        return Err("Unexpected portal request handle".into());
    }
    let timeout = async_io::Timer::after(Duration::from_secs(120));
    let future::Either::Left((Some(response), _)) = future::select(responses.next(), timeout).await
    else {
        return Err(tr!(
            "The hotkey portal did not reply",
            "Портал горячих клавиш не ответил"
        )
        .into());
    };
    let (code, results): (u32, Properties) = response.body().deserialize()?;
    match code {
        0 => Ok(results),
        1 => Err(DECLINED.into()),
        _ => Err(tr!(
            "The system refused the hotkey request",
            "Система отклонила запрос горячей клавиши"
        )
        .into()),
    }
}

fn description(shortcuts: Shortcuts) -> Option<String> {
    let (_, mut props) = shortcuts.into_iter().find(|(id, _)| id == ID)?;
    String::try_from(props.remove("trigger_description")?)
        .ok()
        .filter(|s| !s.trim().is_empty())
}

fn publish(app: &AppHandle, current: Option<String>, error: Option<String>) {
    if let Ok(mut inner) = app.state::<super::HotkeyState>().inner.lock() {
        inner.current = current;
        inner.last_error = error;
    }
    crate::tray::refresh(app);
    let _ = app.emit("hotkey:changed", ());
}

fn bound(app: &AppHandle, shortcuts: Shortcuts) {
    let key = description(shortcuts);
    let error = key.is_none().then(|| {
        tr!(
            "Assign a shortcut in the system settings.",
            "Назначьте сочетание клавиш в настройках системы."
        )
    });
    publish(app, key, error);
}

/// Started from a terminal or by another program, the process has no app id and
/// the portal refuses it. Names our installed `.desktop` file; must be the first
/// portal call on the connection. Older portals lack the interface.
async fn register_app_id(bus: &Connection) {
    let options: HashMap<&str, Value<'_>> = HashMap::new();
    if let Err(e) = bus
        .call_method(
            Some(SERVICE),
            PATH,
            Some("org.freedesktop.host.portal.Registry"),
            "Register",
            &(APP_ID, options),
        )
        .await
    {
        eprintln!("lassofind: portal registry: {e}");
    }
}

async fn listen(
    app: &AppHandle,
    hotkey: &str,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let preferred = trigger(&hotkey.parse()?);
    let bus = Connection::session().await?;
    register_app_id(&bus).await;
    let proxy = Proxy::new(&bus, SERVICE, PATH, INTERFACE).await?;
    let session_token = token();
    let create_token = token();
    let options = HashMap::from([
        ("handle_token", Value::from(create_token.as_str())),
        ("session_handle_token", Value::from(session_token.as_str())),
    ]);
    let mut created = request(&proxy, "CreateSession", &create_token, &(options,)).await?;
    // The portal returns a string here, but expects an object path in later calls.
    let path = String::try_from(created.remove("session_handle").ok_or("Missing session")?)?;
    let session = OwnedObjectPath::try_from(path)?;
    let owner = Proxy::new(
        &bus,
        SERVICE,
        session.clone(),
        "org.freedesktop.portal.Session",
    )
    .await?;
    let mut closed = owner.receive_signal("Closed").await?;
    let mut signals = proxy.receive_all_signals().await?;
    // A restarted portal has forgotten the session and never says so.
    let mut restarted = proxy.receive_owner_changed().await?;
    let bind_token = token();
    let shortcut = HashMap::from([
        (
            "description",
            Value::from(tr!("Search the screen", "Найти на экране")),
        ),
        ("preferred_trigger", Value::from(preferred.as_str())),
    ]);
    let options = HashMap::from([("handle_token", Value::from(bind_token.as_str()))]);
    let params = (&session, vec![(ID, shortcut)], "", options);
    let mut result = request(&proxy, "BindShortcuts", &bind_token, &params).await?;
    let shortcuts = Shortcuts::try_from(result.remove("shortcuts").ok_or("Missing shortcuts")?)?;
    if let Ok(mut live) = app.state::<Portal>().0.lock() {
        *live = Some((proxy.clone(), session.clone()));
    }
    bound(app, shortcuts);
    while let future::Either::Left((Some(msg), _)) = future::select(
        signals.next(),
        future::select(closed.next(), restarted.next()),
    )
    .await
    {
        match msg.header().member().map(|name| name.as_str()) {
            Some("Activated") => {
                let (source, id, _, _): (OwnedObjectPath, String, u64, Properties) =
                    msg.body().deserialize()?;
                if source == session && id == ID {
                    crate::request_capture(app);
                }
            }
            Some("ShortcutsChanged") => {
                let (source, shortcuts): (OwnedObjectPath, Shortcuts) = msg.body().deserialize()?;
                if source == session {
                    bound(app, shortcuts);
                }
            }
            _ => {}
        }
    }
    Err(tr!(
        "The hotkey session has ended",
        "Сеанс горячих клавиш завершён"
    )
    .into())
}

pub(super) fn init(app: &AppHandle, hotkey: String) {
    app.manage(Portal::default());
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        // Reconnect to a portal that went away, but do not nag one that
        // refused, nor a user who declined.
        let mut attempts_left = 0;
        while let Err(e) = listen(&app, &hotkey).await {
            eprintln!("lassofind: GlobalShortcuts: {e}");
            let was_connected = match app.state::<Portal>().0.lock() {
                Ok(mut live) => live.take().is_some(),
                Err(_) => false,
            };
            let declined = e.to_string() == DECLINED;
            let message = if declined {
                tr!(
                    "The hotkey was not assigned",
                    "Назначение горячей клавиши отменено"
                )
            } else {
                format!("GlobalShortcuts: {e}")
            };
            publish(&app, None, Some(message));
            if was_connected {
                attempts_left = RECONNECT_ATTEMPTS;
            }
            if attempts_left == 0 || declined {
                break;
            }
            attempts_left -= 1;
            async_io::Timer::after(RECONNECT_DELAY).await;
        }
    });
}

pub(super) fn connected(app: &AppHandle) -> bool {
    app.try_state::<Portal>()
        .is_some_and(|p| p.0.lock().is_ok_and(|s| s.is_some()))
}

pub(super) async fn configure(app: &AppHandle) -> Result<(), String> {
    let (proxy, session) = app
        .try_state::<Portal>()
        .and_then(|p| p.0.lock().ok()?.clone())
        .ok_or_else(|| {
            tr!(
                "There is no active hotkey session",
                "Нет активного сеанса горячих клавиш"
            )
        })?;
    proxy
        .call::<_, _, ()>("ConfigureShortcuts", &(session, "", Properties::new()))
        .await
        .map_err(|_| {
            tr!(
                "Open the shortcut settings of your system and choose Lassofind.",
                "Откройте настройки сочетаний клавиш в системе и выберите Lassofind."
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn uses_xdg_modifiers_and_keysyms() {
        for (input, expected) in [
            ("Alt+S", "ALT+s"),
            ("Ctrl+Super+Shift+PageUp", "CTRL+SHIFT+LOGO+Page_Up"),
            ("PrintScreen", "Print"),
            ("Ctrl+Space", "CTRL+space"),
            ("F12", "F12"),
        ] {
            assert_eq!(trigger(&input.parse().unwrap()), expected);
        }
    }
    #[test]
    fn reads_shortcuts_from_a_portal_response() {
        let props = HashMap::from([("trigger_description", Value::from("Alt+S"))]);
        let results = HashMap::from([("shortcuts", Value::from(vec![(ID, props)]))]);
        let message = zbus::Message::signal(PATH, "org.freedesktop.portal.Request", "Response")
            .unwrap()
            .build(&(0u32, results))
            .unwrap();
        let (_, mut decoded): (u32, Properties) = message.body().deserialize().unwrap();
        let shortcuts = Shortcuts::try_from(decoded.remove("shortcuts").unwrap()).unwrap();
        assert_eq!(description(shortcuts).as_deref(), Some("Alt+S"));
    }

    #[test]
    fn reports_only_the_capture_binding() {
        let properties = || {
            HashMap::from([(
                "trigger_description".into(),
                OwnedValue::try_from(Value::from("Alt+X")).unwrap(),
            )])
        };
        assert_eq!(description(vec![("other".into(), properties())]), None);
        assert_eq!(
            description(vec![(ID.into(), properties())]).as_deref(),
            Some("Alt+X")
        );
        assert_eq!(description(vec![(ID.into(), Properties::new())]), None);
    }
}
