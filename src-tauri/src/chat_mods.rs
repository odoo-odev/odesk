//! What the chat page may ask Claude Code about its mods (plugins that draw panels, a row above
//! the message box, buttons…). The page draws them as Claude's desktop app does: it attaches as
//! a `desktop` surface, asks for a drawing (`ui_render`) and passes on the user's clicks, typing
//! and picks. Each of these only runs what an installed mod itself offers; the page answers none
//! of Claude's own asks (clipboard, composer…), so none is let through here.

use serde_json::{Map, Value};

/// The one client Odesk attaches as, on the one surface it draws.
const CLIENT: &str = "odesk";
const SURFACE: &str = "desktop";
/// Where a mod draws in Odesk: a panel beside the conversation, a row above the message box.
const SITES: [&str; 2] = ["Pane", "AbovePrompt"];
/// The elements Odesk draws beyond Box and Text (`ui_attach`'s `draws`).
const DRAWS: [&str; 3] = ["Input", "Select", "Progress"];

/// Whether `request` (a `control_request`'s body whose subtype starts with `ui_`) may reach
/// Claude.
pub fn allowed(request: &Value) -> bool {
    let Some(r) = request.as_object() else {
        return false;
    };
    match r.get("subtype").and_then(Value::as_str) {
        Some("ui_attach") => attach(r),
        Some("ui_detach") => only(r, &["client_id"]) && r.get("client_id") == Some(&CLIENT.into()),
        Some("ui_panes") => only(r, &["client_id"]) && client(r),
        Some("ui_render") => render(r),
        Some("ui_press") => press(r),
        Some("ui_input") => input(r),
        Some("ui_select") => select(r),
        Some("ui_close" | "ui_pane_show") => {
            only(r, &["id", "surface", "client_id"])
                && pane_id(r.get("id"))
                && surface(r)
                && client(r)
        }
        _ => false,
    }
}

/// `r` holds `subtype` and no field outside `keys`.
fn only(r: &Map<String, Value>, keys: &[&str]) -> bool {
    r.keys()
        .all(|k| k == "subtype" || keys.contains(&k.as_str()))
}

/// A field left out, or `value`.
fn absent_or(r: &Map<String, Value>, key: &str, value: &str) -> bool {
    r.get(key).is_none_or(|v| v == value)
}

fn surface(r: &Map<String, Value>) -> bool {
    absent_or(r, "surface", SURFACE)
}

fn client(r: &Map<String, Value>) -> bool {
    absent_or(r, "client_id", CLIENT)
}

/// A string of at most `max` characters.
fn text(v: Option<&Value>, max: usize) -> bool {
    v.and_then(Value::as_str)
        .is_some_and(|s| s.chars().count() <= max)
}

fn opt_text(r: &Map<String, Value>, key: &str, max: usize) -> bool {
    r.get(key).is_none_or(|v| text(Some(v), max))
}

/// A pane's id as a mod opens it: 1 to 64 of letters, digits, `_` and `-`.
fn pane_id(v: Option<&Value>) -> bool {
    v.and_then(Value::as_str).is_some_and(|s| {
        (1..=64).contains(&s.len())
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    })
}

fn site(v: Option<&Value>) -> bool {
    v.and_then(Value::as_str)
        .is_some_and(|s| SITES.contains(&s))
}

/// The room the page draws in, in cells.
fn viewport(r: &Map<String, Value>) -> bool {
    let Some(v) = r.get("viewport") else {
        return true;
    };
    let Some(v) = v.as_object() else {
        return false;
    };
    let cells = |k: &str| {
        v.get(k)
            .and_then(Value::as_u64)
            .is_some_and(|n| (1..=2000).contains(&n))
    };
    v.keys()
        .all(|k| ["columns", "rows", "isFullscreen"].contains(&k.as_str()))
        && cells("columns")
        && cells("rows")
        && v.get("isFullscreen").is_none_or(Value::is_boolean)
}

fn attach(r: &Map<String, Value>) -> bool {
    let draws = r.get("draws").is_none_or(|d| {
        d.as_array().is_some_and(|l| {
            l.iter()
                .all(|x| x.as_str().is_some_and(|s| DRAWS.contains(&s)))
        })
    });
    only(r, &["surface", "client_id", "viewport", "draws"])
        && r.get("surface") == Some(&SURFACE.into())
        && r.get("client_id") == Some(&CLIENT.into())
        && viewport(r)
        && draws
}

/// A count of cells or rows the page measured.
fn count(v: &Value) -> bool {
    v.as_u64().is_some_and(|n| n <= 100_000)
}

/// What the page tells a mod of the site it draws in, as Claude's desktop app does: its room
/// (`bodyColumns`, `maxRows`, `scroll`), where it sits and whether it has the keyboard. Facts
/// for the drawing alone, each of the type the engine reads.
fn site_prop(key: &str, v: &Value) -> bool {
    match key {
        "bodyColumns" | "maxRows" => count(v),
        "isFocused" | "isWorking" | "hasSurvey" | "isCollapsed" => v.is_boolean(),
        "title" => text(Some(v), 256),
        "placement" => matches!(v.as_str(), Some("dock" | "inline" | "full")),
        "scroll" => v.as_object().is_some_and(|o| {
            o.len() == 2
                && o.get("offset").is_some_and(count)
                && o.get("bodyRows").is_some_and(count)
        }),
        "view" => v.as_object().is_some_and(Map::is_empty),
        _ => false,
    }
}

/// A drawing of one site, with the props the page measured for it.
fn render(r: &Map<String, Value>) -> bool {
    only(
        r,
        &[
            "surface",
            "component",
            "instance_id",
            "props",
            "client_id",
            "viewport",
        ],
    ) && r.get("surface") == Some(&SURFACE.into())
        && site(r.get("component"))
        && text(r.get("instance_id"), 256)
        && r.get("props").is_some_and(|p| {
            p.as_object()
                .is_some_and(|o| o.iter().all(|(k, v)| site_prop(k, v)))
        })
        && client(r)
        && viewport(r)
}

/// The element a click, an edit or a pick names: the mod that drew it and the handle it gave.
fn element(r: &Map<String, Value>) -> bool {
    text(r.get("plugin"), 256)
        && r.get("handle").is_some_and(|h| h.is_u64() || h.is_i64())
        && opt_text(r, "key", 256)
        && surface(r)
        && client(r)
}

/// Where an edit or a pick happened, when the page names it.
fn place(r: &Map<String, Value>) -> bool {
    r.get("component").is_none_or(|c| site(Some(c))) && opt_text(r, "instance_id", 256)
}

/// A click on a mod's button, or on a link it asked to answer itself (`href`, a web address).
fn press(r: &Map<String, Value>) -> bool {
    let href = r.get("href").is_none_or(|h| {
        h.as_str().is_some_and(|s| {
            s.len() <= 2048 && (s.starts_with("https://") || s.starts_with("http://"))
        })
    });
    only(
        r,
        &["plugin", "handle", "key", "surface", "client_id", "href"],
    ) && element(r)
        && href
}

fn input(r: &Map<String, Value>) -> bool {
    let kind = matches!(
        r.get("kind").and_then(Value::as_str),
        Some("change" | "submit")
    );
    only(
        r,
        &[
            "plugin",
            "handle",
            "key",
            "surface",
            "client_id",
            "kind",
            "value",
            "component",
            "instance_id",
        ],
    ) && element(r)
        && kind
        && text(r.get("value"), 16384)
        && place(r)
}

fn select(r: &Map<String, Value>) -> bool {
    only(
        r,
        &[
            "plugin",
            "handle",
            "key",
            "surface",
            "client_id",
            "value",
            "component",
            "instance_id",
        ],
    ) && element(r)
        && text(r.get("value"), 16384)
        && place(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn attach_as_odesk_on_the_desktop_only() {
        let ok = json!({"subtype": "ui_attach", "surface": "desktop", "client_id": "odesk",
            "viewport": {"columns": 60, "rows": 40, "isFullscreen": true}, "draws": ["Input", "Select"]});
        assert!(allowed(&ok));
        assert!(!allowed(
            &json!({"subtype": "ui_attach", "surface": "mobile", "client_id": "odesk"})
        ));
        assert!(!allowed(
            &json!({"subtype": "ui_attach", "surface": "desktop", "client_id": "other"})
        ));
        // The page answers none of Claude's asks (clipboard, composer…).
        assert!(!allowed(
            &json!({"subtype": "ui_attach", "surface": "desktop", "client_id": "odesk",
            "answers": ["ui_copy"]})
        ));
        // Client runs a mod's own code in the page: never asked for.
        assert!(!allowed(
            &json!({"subtype": "ui_attach", "surface": "desktop", "client_id": "odesk",
            "draws": ["Client"]})
        ));
        assert!(!allowed(
            &json!({"subtype": "ui_attach", "surface": "desktop", "client_id": "odesk",
            "viewport": {"columns": 0, "rows": 40}})
        ));
    }

    #[test]
    fn render_a_pane_or_the_band_without_props() {
        let pane = json!({"subtype": "ui_render", "surface": "desktop", "component": "Pane",
            "instance_id": "probe", "props": {}, "client_id": "odesk"});
        assert!(allowed(&pane));
        let mut tool = pane.clone();
        tool["component"] = json!("ToolUse");
        assert!(!allowed(&tool));
        let mut props = pane.clone();
        props["props"] = json!({"bodyColumns": 45, "placement": "dock", "isFocused": false,
            "title": "#1", "scroll": {"offset": 0, "bodyRows": 40}, "view": {}});
        assert!(allowed(&props));
        props["props"] = json!({"text": "x"});
        assert!(!allowed(&props));
        props["props"] = json!({"bodyColumns": -1});
        assert!(!allowed(&props));
        props["props"] = json!({"view": {"agentId": "a"}});
        assert!(!allowed(&props));
        let mut extra = pane;
        extra["held"] = json!([]);
        assert!(!allowed(&extra));
    }

    #[test]
    fn press_type_and_pick() {
        assert!(allowed(
            &json!({"subtype": "ui_press", "plugin": "p", "handle": 12, "key": "Go",
            "surface": "desktop", "client_id": "odesk"})
        ));
        assert!(!allowed(
            &json!({"subtype": "ui_press", "plugin": "p", "handle": "12"})
        ));
        assert!(!allowed(
            &json!({"subtype": "ui_press", "plugin": "p", "handle": 1,
            "href": "file:///etc/passwd"})
        ));
        assert!(allowed(
            &json!({"subtype": "ui_input", "plugin": "p", "handle": 3, "kind": "submit",
            "value": "bob", "key": "name", "component": "Pane", "instance_id": "probe"})
        ));
        assert!(!allowed(
            &json!({"subtype": "ui_input", "plugin": "p", "handle": 3, "kind": "paste",
            "value": "bob"})
        ));
        assert!(allowed(
            &json!({"subtype": "ui_select", "plugin": "p", "handle": 4, "value": "b",
            "key": "pick"})
        ));
    }

    #[test]
    fn panes_roster_show_and_close() {
        assert!(allowed(
            &json!({"subtype": "ui_panes", "client_id": "odesk"})
        ));
        assert!(allowed(&json!({"subtype": "ui_pane_show", "id": "probe"})));
        assert!(allowed(&json!({"subtype": "ui_close", "id": "probe"})));
        assert!(!allowed(&json!({"subtype": "ui_close", "id": "a b"})));
        assert!(!allowed(
            &json!({"subtype": "ui_client_module", "plugin": "p"})
        ));
        assert!(!allowed(&json!({"subtype": "ui_copy"})));
    }
}
