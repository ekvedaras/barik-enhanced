//! The script widget contract: `[widgets.script.<name>]` settings and the JSON a script prints.

use crate::config::{get_f64, get_str, get_str_list};
use serde_json::{Map, Value};
use std::time::Duration;
use toml::Table;

pub const DEFAULT_PATH: &str = "/run/current-system/sw/bin:/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin";
const DEFAULT_INTERVAL: f64 = 60.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Runs the script every `interval` and on its `events`; each run prints one document.
    Poll,
    /// Keeps the script running; every stdout line is one document.
    Stream,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub command: String,
    pub mode: Mode,
    /// `None`: the script runs only at start and on its events (`interval = 0`).
    pub interval: Option<Duration>,
    pub events: Vec<String>,
    /// Workspace whose pill of `default.spaces` draws the items instead of the widget itself.
    pub space: Option<String>,
}

impl Settings {
    /// `None` when the table has no `command`.
    pub fn from_config(cfg: &Table, home: &str) -> Option<Settings> {
        let raw = get_str(cfg, "command")?.trim();
        if raw.is_empty() {
            return None;
        }
        let seconds = get_f64(cfg, "interval").unwrap_or(DEFAULT_INTERVAL).max(0.0);
        Some(Settings {
            command: expand_home(raw, home),
            mode: if get_str(cfg, "mode") == Some("stream") { Mode::Stream } else { Mode::Poll },
            interval: (seconds > 0.0).then(|| Duration::from_secs_f64(seconds)),
            events: get_str_list(cfg, "events"),
            space: get_str(cfg, "space").filter(|s| !s.is_empty()).map(str::to_owned),
        })
    }
}

fn expand_home(s: &str, home: &str) -> String {
    match s.strip_prefix("~/") {
        Some(rest) => format!("{home}/{rest}"),
        None => s.to_owned(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Pill,
    Plain,
    Separator,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Animation {
    Pulse,
    Shake,
    Spin,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Icon {
    Symbol(String),
    App { bundle_id: String },
    File { path: String },
    Text(String),
}

impl Icon {
    pub fn parse(raw: &str, home: &str) -> Option<Icon> {
        let (kind, value) = raw.split_once(':')?;
        if value.is_empty() {
            return None;
        }
        Some(match kind {
            "sf" => Icon::Symbol(value.to_owned()),
            "app" => Icon::App { bundle_id: value.to_owned() },
            "file" => Icon::File { path: expand_home(value, home) },
            "text" => Icon::Text(value.to_owned()),
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ScriptColor {
    Accent,
    Primary,
    Secondary,
    Red,
    Orange,
    Yellow,
    Green,
    Blue,
    Purple,
    Pink,
    Rgb(f64, f64, f64),
}

impl ScriptColor {
    pub fn parse(raw: &str) -> Option<ScriptColor> {
        Some(match raw.to_lowercase().as_str() {
            "accent" => ScriptColor::Accent,
            "primary" => ScriptColor::Primary,
            "secondary" => ScriptColor::Secondary,
            "red" => ScriptColor::Red,
            "orange" => ScriptColor::Orange,
            "yellow" => ScriptColor::Yellow,
            "green" => ScriptColor::Green,
            "blue" => ScriptColor::Blue,
            "purple" => ScriptColor::Purple,
            "pink" => ScriptColor::Pink,
            _ => {
                let hex = raw.strip_prefix('#').filter(|h| h.len() == 6)?;
                let v = u32::from_str_radix(hex, 16).ok()?;
                let channel = |shift: u32| ((v >> shift) & 0xFF) as f64 / 255.0;
                ScriptColor::Rgb(channel(16), channel(8), channel(0))
            }
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PopupRow {
    pub icon: Option<Icon>,
    pub label: Option<String>,
    pub color: Option<ScriptColor>,
    pub click: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub id: String,
    pub icon: Option<Icon>,
    pub label: Option<String>,
    pub color: Option<ScriptColor>,
    pub style: Style,
    pub outline: bool,
    pub joined: bool,
    pub animation: Option<Animation>,
    pub tooltip: Option<String>,
    pub click: Option<String>,
    pub right_click: Option<String>,
    pub popup: Vec<PopupRow>,
}

#[cfg(test)]
impl Item {
    pub fn plain(id: &str) -> Item {
        Item {
            id: id.to_owned(),
            icon: None,
            label: None,
            color: None,
            style: Style::Pill,
            outline: false,
            joined: false,
            animation: None,
            tooltip: None,
            click: None,
            right_click: None,
            popup: Vec::new(),
        }
    }
}

impl Item {
    pub fn pulses(&self) -> bool {
        self.animation == Some(Animation::Pulse)
    }
}

/// Parses one document, `{"items": [...]}`. Unknown or mistyped optional fields fall back
/// to their defaults, so one odd value does not blank the whole widget.
pub fn parse_document(data: &[u8], home: &str) -> Result<Vec<Item>, String> {
    let doc: Value = serde_json::from_slice(data).map_err(|e| e.to_string())?;
    let items = doc.get("items").and_then(Value::as_array).ok_or("no \"items\" array")?;
    let mut seen = std::collections::HashSet::new();
    Ok(items
        .iter()
        .enumerate()
        .map(|(index, v)| {
            let empty = Map::new();
            let mut item = parse_item(v.as_object().unwrap_or(&empty), home);
            if item.id.is_empty() {
                item.id = format!("item-{index}");
            }
            if seen.contains(&item.id) {
                item.id = format!("{}#{index}", item.id);
            }
            seen.insert(item.id.clone());
            item
        })
        .collect())
}

fn string(o: &Map<String, Value>, key: &str) -> Option<String> {
    o.get(key).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned)
}

fn parse_item(o: &Map<String, Value>, home: &str) -> Item {
    let flag = |key: &str| o.get(key).and_then(Value::as_bool).unwrap_or(false);
    Item {
        id: string(o, "id").unwrap_or_default(),
        icon: string(o, "icon").and_then(|s| Icon::parse(&s, home)),
        label: string(o, "label"),
        color: string(o, "color").and_then(|s| ScriptColor::parse(&s)),
        style: match string(o, "style").as_deref() {
            Some("plain") => Style::Plain,
            Some("separator") => Style::Separator,
            _ => Style::Pill,
        },
        outline: flag("outline"),
        joined: flag("joined"),
        animation: match string(o, "animation").as_deref() {
            Some("pulse") => Some(Animation::Pulse),
            Some("shake") => Some(Animation::Shake),
            Some("spin") => Some(Animation::Spin),
            _ => None,
        },
        tooltip: string(o, "tooltip"),
        click: string(o, "click"),
        right_click: string(o, "right_click"),
        popup: o
            .get("popup")
            .and_then(Value::as_array)
            .map(|rows| {
                rows.iter()
                    .filter_map(Value::as_object)
                    .map(|r| PopupRow {
                        icon: string(r, "icon").and_then(|s| Icon::parse(&s, home)),
                        label: string(r, "label"),
                        color: string(r, "color").and_then(|s| ScriptColor::parse(&s)),
                        click: string(r, "click"),
                    })
                    .collect()
            })
            .unwrap_or_default(),
    }
}

/// Consecutive items linked by `joined` draw as one segmented pill.
pub fn runs(items: &[Item]) -> Vec<&[Item]> {
    let mut runs = Vec::new();
    let mut start = 0;
    for (i, item) in items.iter().enumerate() {
        if !item.joined {
            runs.push(&items[start..=i]);
            start = i + 1;
        }
    }
    if start < items.len() {
        runs.push(&items[start..]);
    }
    runs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(json: &str) -> Vec<Item> {
        parse_document(json.as_bytes(), "/Users/me").unwrap()
    }

    #[test]
    fn decodes_every_contract_field() {
        let items = parse(
            r##"{"items": [{
              "id": "pr-525", "icon": "sf:arrow.triangle.pull", "label": "acme/widgets #525",
              "color": "green", "style": "plain", "outline": true, "joined": true,
              "animation": "pulse", "tooltip": "Fix import", "click": "open x",
              "right_click": "echo r",
              "popup": [{"icon": "sf:checkmark", "label": "CI passed", "color": "#ff8000", "click": "echo p"}]
            }]}"##,
        );
        assert_eq!(
            items,
            vec![Item {
                id: "pr-525".into(),
                icon: Some(Icon::Symbol("arrow.triangle.pull".into())),
                label: Some("acme/widgets #525".into()),
                color: Some(ScriptColor::Green),
                style: Style::Plain,
                outline: true,
                joined: true,
                animation: Some(Animation::Pulse),
                tooltip: Some("Fix import".into()),
                click: Some("open x".into()),
                right_click: Some("echo r".into()),
                popup: vec![PopupRow {
                    icon: Some(Icon::Symbol("checkmark".into())),
                    label: Some("CI passed".into()),
                    color: Some(ScriptColor::Rgb(1.0, 128.0 / 255.0, 0.0)),
                    click: Some("echo p".into()),
                }],
            }]
        );
    }

    #[test]
    fn missing_and_unknown_fields_fall_back_to_defaults() {
        let items = parse(
            r#"{"items": [{"label": "a", "style": "fancy", "animation": "wobble", "color": "teal",
                           "icon": "nope", "joined": "yes", "extra": 1}]}"#,
        );
        assert_eq!(items, vec![Item { label: Some("a".into()), ..Item::plain("item-0") }]);
    }

    #[test]
    fn separator_style() {
        assert_eq!(parse(r#"{"items": [{"id": "sep", "style": "separator"}]}"#)[0].style, Style::Separator);
    }

    #[test]
    fn duplicate_ids_are_made_unique() {
        let ids: Vec<String> =
            parse(r#"{"items": [{"id": "a"}, {"id": "a"}, {}]}"#).into_iter().map(|i| i.id).collect();
        assert_eq!(ids, vec!["a", "a#1", "item-2"]);
    }

    #[test]
    fn empty_items_is_valid_and_a_document_without_items_is_not() {
        assert_eq!(parse(r#"{"items": []}"#), vec![]);
        assert!(parse_document(br#"{"foo": 1}"#, "/").is_err());
        assert!(parse_document(b"not json", "/").is_err());
    }

    #[test]
    fn icon_prefixes() {
        let home = "/Users/me";
        assert_eq!(Icon::parse("sf:bell", home), Some(Icon::Symbol("bell".into())));
        assert_eq!(Icon::parse("app:com.apple.Safari", home), Some(Icon::App { bundle_id: "com.apple.Safari".into() }));
        assert_eq!(Icon::parse("file:/tmp/a.png", home), Some(Icon::File { path: "/tmp/a.png".into() }));
        assert_eq!(Icon::parse("file:~/a.png", home), Some(Icon::File { path: "/Users/me/a.png".into() }));
        assert_eq!(Icon::parse("text:🎧", home), Some(Icon::Text("🎧".into())));
        assert_eq!(Icon::parse("text:a:b", home), Some(Icon::Text("a:b".into())));
        assert_eq!(Icon::parse("sf:", home), None);
    }

    fn table(src: &str) -> Table {
        src.parse().unwrap()
    }

    #[test]
    fn stream_settings() {
        let s = Settings::from_config(
            &table(
                r#"
command = "~/.config/barik/scripts/claude.sh"
mode = "stream"
events = ["claude", "system_woke"]
"#,
            ),
            "/Users/me",
        );
        assert_eq!(
            s,
            Some(Settings {
                command: "/Users/me/.config/barik/scripts/claude.sh".into(),
                mode: Mode::Stream,
                interval: Some(Duration::from_secs(60)),
                events: vec!["claude".into(), "system_woke".into()],
                space: None,
            })
        );
    }

    #[test]
    fn poll_defaults_zero_interval_and_space() {
        let s = Settings::from_config(&table("command = \"gh pr list\"\ninterval = 0\nspace = \"A\""), "/h").unwrap();
        assert_eq!(s.mode, Mode::Poll);
        assert_eq!(s.interval, None);
        assert_eq!(s.events, Vec::<String>::new());
        assert_eq!(s.space.as_deref(), Some("A"));
        let s = Settings::from_config(&table("command = \"x\"\ninterval = 2.5"), "/h").unwrap();
        assert_eq!(s.interval, Some(Duration::from_millis(2500)));
    }

    #[test]
    fn table_without_command_is_rejected() {
        assert_eq!(Settings::from_config(&table("mode = \"poll\""), "/h"), None);
        assert_eq!(Settings::from_config(&table("command = \"  \""), "/h"), None);
    }

    #[test]
    fn joined_items_form_runs() {
        let joined = |id: &str| Item { joined: true, ..Item::plain(id) };
        let items = vec![joined("a"), Item::plain("b"), Item::plain("c"), joined("d")];
        let ids: Vec<Vec<&str>> = runs(&items).iter().map(|r| r.iter().map(|i| i.id.as_str()).collect()).collect();
        assert_eq!(ids, vec![vec!["a", "b"], vec!["c"], vec!["d"]]);
    }
}
