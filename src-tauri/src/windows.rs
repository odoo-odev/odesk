//! Project windows: besides the main one, a window per folder that only lists the
//! conversations working in it (`index.html?project=<path>`).

use std::hash::{DefaultHasher, Hash, Hasher};
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};

/// Whether `url` is Odesk's own page. Anything else shown in the window would look like Odesk,
/// with no address to tell it apart.
pub(crate) fn is_own_page(url: &tauri::Url) -> bool {
    match url.scheme() {
        "tauri" => url.host_str() == Some("localhost"),
        "about" => url.path() == "blank",
        // `npm run dev` serves the page from this machine.
        "http" => {
            cfg!(debug_assertions) && matches!(url.host_str(), Some("localhost" | "127.0.0.1"))
        }
        _ => false,
    }
}

/// No window ever leaves Odesk's page: a link clicked in an answer or a preview opens in the
/// browser (the page asks for it), and one the page did not catch goes nowhere.
pub fn stay_home<R: tauri::Runtime>() -> tauri::plugin::TauriPlugin<R> {
    tauri::plugin::Builder::new("stay-home")
        .on_navigation(|_, url| is_own_page(url))
        .build()
}

/// Percent-encode `s` for a URL query value.
fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_.~/".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

/// Open the window of the folder `path`, or bring it forward when it is open already.
/// Async: creating a window from a synchronous command can deadlock on some platforms.
#[tauri::command]
pub async fn open_project_window(app: AppHandle, path: String) -> Result<(), String> {
    let path = path.trim_end_matches('/').to_string();
    let mut hasher = DefaultHasher::new();
    path.hash(&mut hasher);
    let label = format!("project-{:x}", hasher.finish());
    if let Some(window) = app.get_webview_window(&label) {
        let _ = window.unminimize();
        let _ = window.show();
        return window.set_focus().map_err(|e| e.to_string());
    }
    let name = path
        .rsplit('/')
        .next()
        .filter(|n| !n.is_empty())
        .unwrap_or("~");
    let url = WebviewUrl::App(format!("index.html?project={}", encode(&path)).into());
    let builder = WebviewWindowBuilder::new(&app, label, url)
        .title(format!("{name} — Odesk"))
        .inner_size(1100.0, 760.0)
        .min_inner_size(820.0, 520.0);
    // As the main window (tauri.conf.json); macOS needs the private API feature for it.
    #[cfg(not(target_os = "macos"))]
    let builder = builder.transparent(true);
    builder.build().map(|_| ()).map_err(|e| e.to_string())
}

/// Open a window scoped to the profile `id` (`index.html?profile=<id>`), or bring it
/// forward when it is open already.
#[tauri::command]
pub async fn open_profile_window(
    app: AppHandle,
    id: String,
    name: Option<String>,
) -> Result<(), String> {
    let id = id.trim().to_string();
    if id.is_empty() {
        return Err("empty profile id".into());
    }
    let mut hasher = DefaultHasher::new();
    id.hash(&mut hasher);
    let label = format!("profile-{:x}", hasher.finish());
    if let Some(window) = app.get_webview_window(&label) {
        let _ = window.unminimize();
        let _ = window.show();
        return window.set_focus().map_err(|e| e.to_string());
    }
    let title = name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&id);
    let url = WebviewUrl::App(format!("index.html?profile={}", encode(&id)).into());
    let builder = WebviewWindowBuilder::new(&app, label, url)
        .title(format!("{title} — Odesk"))
        .inner_size(1100.0, 760.0)
        .min_inner_size(820.0, 520.0);
    #[cfg(not(target_os = "macos"))]
    let builder = builder.transparent(true);
    builder.build().map(|_| ()).map_err(|e| e.to_string())
}

/// Bring the window `label` forward: a conversation that runs there was asked for elsewhere.
#[tauri::command]
pub fn focus_window(app: AppHandle, label: String) -> Result<(), String> {
    let window = app
        .get_webview_window(&label)
        .ok_or_else(|| format!("no window {label}"))?;
    let _ = window.unminimize();
    let _ = window.show();
    window.set_focus().map_err(|e| e.to_string())
}

/// Scale the whole calling window, text, buttons and terminal alike (Settings → Interface
/// → Interface size). Bounded so a stray value cannot make the window unusable.
#[tauri::command]
pub fn set_ui_zoom(window: tauri::WebviewWindow, scale: f64) -> Result<(), String> {
    window
        .set_zoom(scale.clamp(0.8, 1.6))
        .map_err(|e| e.to_string())
}

/// Tracks live desktop notifications so a new alert for the same tab replaces the old one instead
/// of stacking duplicates, and clicking one carries its Wayland/X11 activation token back to the
/// window that sent it.
#[cfg(any(target_os = "linux", test))]
mod notif_store {
    use std::collections::HashMap;

    pub(super) struct Entry<T> {
        pub(super) window: String,
        pub(super) key: String,
        pub(super) token: Option<String>,
        pub(super) payload: T,
    }

    pub(super) struct Store<T> {
        by_id: HashMap<u32, Entry<T>>,
        by_key: HashMap<(String, String), u32>,
    }

    impl<T> Default for Store<T> {
        fn default() -> Self {
            Self {
                by_id: HashMap::new(),
                by_key: HashMap::new(),
            }
        }
    }

    impl<T> Store<T> {
        pub(super) fn previous_id(&self, window: &str, key: &str) -> u32 {
            if key.is_empty() {
                return 0;
            }
            self.by_key
                .get(&(window.to_string(), key.to_string()))
                .copied()
                .unwrap_or(0)
        }

        pub(super) fn record(
            &mut self,
            id: u32,
            replaced: u32,
            window: String,
            key: String,
            payload: T,
        ) {
            if replaced != 0 && replaced != id {
                self.by_id.remove(&replaced);
            }
            if !key.is_empty() {
                self.by_key.insert((window.clone(), key.clone()), id);
            }
            self.by_id.insert(
                id,
                Entry {
                    window,
                    key,
                    token: None,
                    payload,
                },
            );
        }

        pub(super) fn set_token(&mut self, id: u32, token: String) {
            if let Some(entry) = self.by_id.get_mut(&id) {
                entry.token = Some(token);
            }
        }

        pub(super) fn take_id(&mut self, id: u32) -> Option<Entry<T>> {
            let entry = self.by_id.remove(&id)?;
            if !entry.key.is_empty() {
                let k = (entry.window.clone(), entry.key.clone());
                if self.by_key.get(&k) == Some(&id) {
                    self.by_key.remove(&k);
                }
            }
            Some(entry)
        }

        pub(super) fn take_key(&mut self, window: &str, key: &str) -> Option<u32> {
            if key.is_empty() {
                return None;
            }
            let id = self.by_key.remove(&(window.to_string(), key.to_string()))?;
            self.by_id.remove(&id);
            Some(id)
        }
    }
}

#[cfg(target_os = "linux")]
mod linux_notify {
    use super::notif_store::Store;
    use gtk::gio;
    use gtk::glib::{self, variant::ToVariant};
    use gtk::prelude::GtkWindowExt;
    use std::collections::HashMap;
    use std::sync::{mpsc, Mutex, MutexGuard, OnceLock};
    use tauri::{AppHandle, Emitter, Manager, WebviewWindow};

    const BUS: &str = "org.freedesktop.Notifications";
    const PATH: &str = "/org/freedesktop/Notifications";

    fn store() -> MutexGuard<'static, Store<AppHandle>> {
        static STORE: OnceLock<Mutex<Store<AppHandle>>> = OnceLock::new();
        STORE
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    fn bus() -> Option<gio::DBusConnection> {
        static BUS_CONN: OnceLock<Option<gio::DBusConnection>> = OnceLock::new();
        BUS_CONN
            .get_or_init(|| gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).ok())
            .clone()
    }

    /// Focus `window` on the GTK main thread, handing Wayland / X11 the daemon's activation token
    /// so GNOME / KDE raises Odesk on the first click instead of showing an "Odesk is ready" alert.
    fn focus_with_token(window: &WebviewWindow, token: Option<&str>) {
        if let Ok(gtk_win) = window.gtk_window() {
            gtk_win.deiconify();
            if let Some(tok) = token.filter(|t| !t.is_empty()) {
                gtk_win.set_startup_id(tok);
            }
            gtk_win.present();
            return;
        }
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }

    fn on_activation_token(params: &glib::Variant) {
        let Some(id) = params.try_child_value(0).and_then(|v| v.get::<u32>()) else {
            return;
        };
        let Some(token) = params.try_child_value(1).and_then(|v| v.get::<String>()) else {
            return;
        };
        store().set_token(id, token);
    }

    fn on_action_invoked(params: &glib::Variant) {
        let Some(id) = params.try_child_value(0).and_then(|v| v.get::<u32>()) else {
            return;
        };
        let Some(action) = params.try_child_value(1).and_then(|v| v.get::<String>()) else {
            return;
        };
        if action != "default" {
            return;
        }
        let Some(entry) = store().take_id(id) else {
            return;
        };
        if let Some(window) = entry.payload.get_webview_window(&entry.window) {
            focus_with_token(&window, entry.token.as_deref());
            if !entry.key.is_empty() {
                let _ = entry
                    .payload
                    .emit_to(entry.window.as_str(), "notif-clicked", entry.key);
            }
        }
    }

    fn on_closed(params: &glib::Variant) {
        if let Some(id) = params.try_child_value(0).and_then(|v| v.get::<u32>()) {
            store().take_id(id);
        }
    }

    /// Subscribe once on the GTK main loop so signal callbacks run on the GTK main thread.
    fn ensure_subscribed(app: &AppHandle, conn: &gio::DBusConnection) -> bool {
        static SUBSCRIBED: OnceLock<bool> = OnceLock::new();
        *SUBSCRIBED.get_or_init(|| {
            let conn = conn.clone();
            let (tx, rx) = mpsc::sync_channel(1);
            let ok = app
                .run_on_main_thread(move || {
                    conn.signal_subscribe(
                        Some(BUS),
                        Some(BUS),
                        Some("ActivationToken"),
                        Some(PATH),
                        None,
                        gio::DBusSignalFlags::NONE,
                        move |_, _, _, _, _, params| on_activation_token(params),
                    );
                    conn.signal_subscribe(
                        Some(BUS),
                        Some(BUS),
                        Some("ActionInvoked"),
                        Some(PATH),
                        None,
                        gio::DBusSignalFlags::NONE,
                        move |_, _, _, _, _, params| on_action_invoked(params),
                    );
                    conn.signal_subscribe(
                        Some(BUS),
                        Some(BUS),
                        Some("NotificationClosed"),
                        Some(PATH),
                        None,
                        gio::DBusSignalFlags::NONE,
                        move |_, _, _, _, _, params| on_closed(params),
                    );
                    let _ = tx.send(true);
                })
                .is_ok();
            ok && rx.recv().unwrap_or(false)
        })
    }

    pub(super) fn send(
        app: AppHandle,
        window: WebviewWindow,
        key: String,
        title: String,
        body: String,
    ) -> bool {
        let Some(conn) = bus() else {
            return false;
        };
        if !ensure_subscribed(&app, &conn) {
            return false;
        }
        let label = window.label().to_string();
        let replaces_id = store().previous_id(&label, &key);
        let actions: Vec<&str> = vec!["default", "Open"];
        let mut hints: HashMap<&str, glib::Variant> = HashMap::new();
        hints.insert("desktop-entry", "Odesk".to_variant());
        let args = (
            "Odesk",
            replaces_id,
            "odesk",
            title.as_str(),
            body.as_str(),
            actions,
            hints,
            -1_i32,
        )
            .to_variant();
        let reply_ty = glib::VariantTy::new("(u)").ok();
        let Ok(reply) = conn.call_sync(
            Some(BUS),
            PATH,
            BUS,
            "Notify",
            Some(&args),
            reply_ty,
            gio::DBusCallFlags::NONE,
            2000,
            gio::Cancellable::NONE,
        ) else {
            return false;
        };
        let Some(id) = reply.try_child_value(0).and_then(|v| v.get::<u32>()) else {
            return false;
        };
        store().record(id, replaces_id, label, key, app);
        true
    }

    pub(super) fn clear(window: &WebviewWindow, key: &str) {
        let Some(id) = store().take_key(window.label(), key) else {
            return;
        };
        let Some(conn) = bus() else {
            return;
        };
        let _ = conn.call_sync(
            Some(BUS),
            PATH,
            BUS,
            "CloseNotification",
            Some(&(id,).to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            1000,
            gio::Cancellable::NONE,
        );
    }
}

/// Desktop notification on Linux over `org.freedesktop.Notifications`: replaces any earlier
/// notification for the same tab, captures the daemon's `ActivationToken` so clicking brings this
/// window straight forward on Wayland/X11 without a second "Odesk is ready" prompt, and emits
/// `notif-clicked` with `key`. Returns `false` when D-Bus notifications are unavailable (or on
/// non-Linux), so the UI falls back to Tauri's notification plugin.
#[tauri::command]
pub async fn notify_tab(
    app: AppHandle,
    window: tauri::WebviewWindow,
    key: String,
    title: String,
    body: String,
) -> bool {
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (app, window, key, title, body);
        false
    }
    #[cfg(target_os = "linux")]
    {
        tauri::async_runtime::spawn_blocking(move || {
            linux_notify::send(app, window, key, title, body)
        })
        .await
        .unwrap_or(false)
    }
}

/// Dismiss the active desktop notification for tab `key` once the user views it.
#[tauri::command]
pub async fn clear_notif(window: tauri::WebviewWindow, key: String) {
    #[cfg(not(target_os = "linux"))]
    let _ = (window, key);
    #[cfg(target_os = "linux")]
    {
        let _ =
            tauri::async_runtime::spawn_blocking(move || linux_notify::clear(&window, &key)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_odesk_s_own_page_is_shown() {
        let own = |u: &str| is_own_page(&u.parse().unwrap());
        assert!(own("tauri://localhost/index.html?project=%2Fhome%2Fme"));
        assert!(own("about:blank"));
        assert!(!own("https://example.com/"));
        assert!(!own("https://localhost.example.com/"));
        assert!(!own("tauri://example.com/"));
        assert!(!own("file:///etc/passwd"));
        assert!(!own("javascript:alert(1)"));
        assert!(!own("data:text/html,x"));
    }

    #[test]
    fn notifications_replace_by_tab_and_carry_activation_tokens() {
        let mut store = notif_store::Store::default();
        assert_eq!(store.previous_id("main", "c1"), 0);
        store.record(10, 0, "main".into(), "c1".into(), "first");
        assert_eq!(store.previous_id("main", "c1"), 10);
        // Replacing a tab's notification with a new id drops the old entry.
        store.record(11, 10, "main".into(), "c1".into(), "second");
        assert!(store.take_id(10).is_none());
        assert_eq!(store.previous_id("main", "c1"), 11);

        store.set_token(11, "xdg-tok-1".into());
        let clicked = store.take_id(11).unwrap();
        assert_eq!(clicked.window, "main");
        assert_eq!(clicked.key, "c1");
        assert_eq!(clicked.token.as_deref(), Some("xdg-tok-1"));
        assert_eq!(clicked.payload, "second");
        assert_eq!(store.previous_id("main", "c1"), 0);

        // Clearing a viewed tab removes both mappings.
        store.record(12, 0, "main".into(), "c2".into(), "third");
        assert_eq!(store.take_key("main", "c2"), Some(12));
        assert!(store.take_id(12).is_none());

        // Anonymous notifications (empty key) never collide or replace each other.
        store.record(20, 0, "main".into(), String::new(), "fourth");
        assert_eq!(store.previous_id("main", ""), 0);
        store.record(21, 0, "main".into(), String::new(), "fifth");
        assert!(store.take_id(20).is_some());
        assert!(store.take_id(21).is_some());
    }
}
