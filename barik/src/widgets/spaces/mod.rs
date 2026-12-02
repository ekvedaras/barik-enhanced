//! Spaces: one chip per workspace with the app icons of its windows, backed
//! by yabai, AeroSpace or OmniWM, whichever is running.
//!
//! A single poller owns the provider: it detects the window manager, runs
//! queued focus requests and fetches spaces, so fetches never overlap and the
//! provider is never touched from two threads.

mod aerospace;
mod omniwm;
mod runner;
mod yabai;

use super::script::{self, ScriptItem, ScriptItemColor};
use super::*;
use crate::config::{get_bool, get_i64, get_str_list};
use crate::events::{self, Subscription};
use crate::perf::{self, Source};
use crate::poll::Poller;
use runner::{Breaker, Cli};
use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::Duration;

#[derive(Clone, Debug, PartialEq)]
pub struct Window {
    pub id: i64,
    pub title: String,
    pub app_name: Option<String>,
    /// Finds the icon of apps whose process name differs from the app name (Zen runs as "zen").
    pub bundle_id: Option<String>,
    pub is_focused: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Space {
    pub id: String,
    pub is_focused: bool,
    pub windows: Vec<Window>,
}

/// Appends each `(space id, window)` to its space, keeping window order.
/// Unknown space ids are ignored; [`arrange`] decides which spaces show.
fn group_windows(mut spaces: Vec<Space>, windows: impl IntoIterator<Item = (String, Window)>) -> Vec<Space> {
    let mut index: HashMap<String, usize> = HashMap::new();
    for (i, s) in spaces.iter().enumerate() {
        index.entry(s.id.clone()).or_insert(i);
    }
    for (space_id, w) in windows {
        if let Some(&i) = index.get(&space_id) {
            spaces[i].windows.push(w);
        }
    }
    spaces
}

/// `space.order` comes first, the rest alphabetically. Spaces without windows
/// show only with `space.show-empty`, or while focused.
fn arrange(spaces: &[Space], settings: &Settings) -> Vec<Space> {
    let rank = |s: &Space| settings.order.iter().position(|id| *id == s.id).unwrap_or(settings.order.len());
    let mut shown: Vec<Space> =
        spaces.iter().filter(|s| settings.show_empty || !s.windows.is_empty() || s.is_focused).cloned().collect();
    shown.sort_by(|a, b| (rank(a), &a.id).cmp(&(rank(b), &b.id)));
    shown
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Yabai,
    Aerospace,
    OmniWM,
}

/// yabai wins over OmniWM, which wins over AeroSpace.
fn detect_kind<S: AsRef<str>>(running_lowercased: &[S]) -> Option<Kind> {
    let has = |name: &str| running_lowercased.iter().any(|n| n.as_ref() == name);
    if has("yabai") {
        Some(Kind::Yabai)
    } else if has("omniwm") {
        Some(Kind::OmniWM)
    } else if has("aerospace") {
        Some(Kind::Aerospace)
    } else {
        None
    }
}

#[cfg(target_os = "macos")]
fn running_app_names() -> Vec<String> {
    use objc2_app_kit::NSWorkspace;
    // Documented as thread-safe; the pool drains autoreleased names on this
    // poller thread, which has no pool of its own.
    objc2::rc::autoreleasepool(|_| {
        NSWorkspace::sharedWorkspace()
            .runningApplications()
            .iter()
            .filter_map(|app| app.localizedName())
            .map(|name| name.to_string().to_lowercase())
            .collect()
    })
}

#[cfg(not(target_os = "macos"))]
fn running_app_names() -> Vec<String> {
    Vec::new()
}

struct Paths {
    yabai: String,
    aerospace: String,
    omniwm: String,
}

enum Provider {
    Yabai(yabai::Yabai),
    Aerospace(aerospace::Aerospace),
    OmniWM(omniwm::OmniWM),
}

impl Provider {
    fn new(kind: Kind, paths: &Paths) -> Provider {
        match kind {
            Kind::Yabai => Provider::Yabai(yabai::Yabai { run: Box::new(Cli { path: paths.yabai.clone() }) }),
            Kind::Aerospace => Provider::Aerospace(aerospace::Aerospace {
                run: Box::new(Cli { path: paths.aerospace.clone() }),
                breaker: Breaker::default(),
            }),
            Kind::OmniWM => Provider::OmniWM(omniwm::OmniWM {
                run: Box::new(Cli { path: paths.omniwm.clone() }),
                breaker: Breaker::default(),
                opaque_ids: HashMap::new(),
            }),
        }
    }

    fn kind(&self) -> Kind {
        match self {
            Provider::Yabai(_) => Kind::Yabai,
            Provider::Aerospace(_) => Kind::Aerospace,
            Provider::OmniWM(_) => Kind::OmniWM,
        }
    }

    fn spaces(&mut self) -> Option<Vec<Space>> {
        match self {
            Provider::Yabai(p) => p.spaces(),
            Provider::Aerospace(p) => p.spaces(),
            Provider::OmniWM(p) => p.spaces(),
        }
    }

    fn focus_space(&mut self, id: &str, need_window_focus: bool) {
        match self {
            Provider::Yabai(p) => p.focus_space(id, need_window_focus),
            Provider::Aerospace(p) => p.focus_space(id),
            Provider::OmniWM(p) => p.focus_space(id),
        }
    }

    fn focus_window(&mut self, id: i64) {
        match self {
            Provider::Yabai(p) => p.focus_window(id),
            Provider::Aerospace(p) => p.focus_window(id),
            Provider::OmniWM(p) => p.focus_window(id),
        }
    }

    fn handle(&mut self, req: Request) {
        match req {
            Request::Space(id) => self.focus_space(&id, true),
            Request::Window { space_id, window_id } => {
                self.focus_space(&space_id, false);
                std::thread::sleep(Duration::from_millis(100));
                self.focus_window(window_id);
            }
        }
    }
}

#[derive(Debug, PartialEq)]
enum Request {
    Space(String),
    Window { space_id: String, window_id: i64 },
}

/// Window tap argument: `"<window id>:<space id>"` (space ids may hold colons).
fn parse_window_arg(arg: &str) -> Option<Request> {
    let (wid, space_id) = arg.split_once(':')?;
    Some(Request::Window { space_id: space_id.to_owned(), window_id: wid.parse().ok()? })
}

struct Engine {
    paths: Paths,
    provider: Option<Provider>,
    requests: Receiver<Request>,
    state: Shared<Vec<Space>>,
}

impl Engine {
    fn tick(&mut self) {
        let kind = detect_kind(&running_app_names());
        if self.provider.as_ref().map(Provider::kind) != kind {
            self.provider = kind.map(|k| Provider::new(k, &self.paths));
        }
        let Some(provider) = self.provider.as_mut() else {
            while self.requests.try_recv().is_ok() {}
            self.state.set(Vec::new());
            return;
        };
        while let Ok(req) = self.requests.try_recv() {
            provider.handle(req);
        }
        // On failure the last good spaces stay visible, as in the Swift app.
        if let Some(spaces) = provider.spaces() {
            self.state.set(spaces);
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Settings {
    show_key: bool,
    show_title: bool,
    title_max_length: i64,
    always_display_app_name_for: Vec<String>,
    order: Vec<String>,
    show_empty: bool,
}

impl Settings {
    fn from(cfg: &Table) -> Settings {
        Settings {
            show_key: get_bool(cfg, "space.show-key").unwrap_or(true),
            show_title: get_bool(cfg, "window.show-title").unwrap_or(true),
            title_max_length: get_i64(cfg, "window.title.max-length").unwrap_or(50),
            always_display_app_name_for: get_str_list(cfg, "window.title.always-display-app-name-for"),
            order: get_str_list(cfg, "space.order"),
            show_empty: get_bool(cfg, "space.show-empty").unwrap_or(false),
        }
    }
}

/// Title next to the focused window's icon: the window title when the space
/// holds several windows of the same app (unless that app is listed in
/// `always-display-app-name-for`), the app name otherwise.
fn window_label(space: &Space, window: &Window, settings: &Settings) -> String {
    let same_app = space.windows.iter().filter(|w| w.app_name == window.app_name).count();
    let always_app =
        window.app_name.as_ref().is_some_and(|a| settings.always_display_app_name_for.iter().any(|x| x == a));
    let title =
        if same_app > 1 && !always_app { window.title.clone() } else { window.app_name.clone().unwrap_or_default() };
    let max = if space.windows.len() > 3 { settings.title_max_length.min(20) } else { settings.title_max_length };
    truncate(&title, max.max(0) as usize)
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() > max {
        format!("{}...", s.chars().take(max).collect::<String>())
    } else {
        s.to_owned()
    }
}

fn gap(w: f64) -> Node {
    Node::Empty.width(w)
}

const ICON_SIZE: f64 = 16.0;

fn window_view(space: &Space, window: &Window, settings: &Settings, cx: &Ctx) -> Node {
    let space_focused = space.windows.iter().any(|w| w.is_focused);
    let dimmed = space_focused && !window.is_focused;
    let icon = match (&window.bundle_id, &window.app_name) {
        (Some(id), name) if !id.is_empty() => {
            image(ImageSrc::BundleIcon { bundle_id: id.clone(), app_name: name.clone() }, ICON_SIZE, ICON_SIZE)
        }
        (_, Some(app)) => image(ImageSrc::AppIcon(app.clone()), ICON_SIZE, ICON_SIZE),
        _ => symbol("questionmark.circle").size(14.0).frame(ICON_SIZE, ICON_SIZE),
    };
    let title = window_label(space, window, settings);
    let title_view = if window.is_focused && !title.is_empty() && settings.show_title {
        text(title).size(13.0).keyed(format!("title:{}", window.id))
    } else {
        Node::Empty
    };
    let selected = !settings.show_title && window.is_focused;
    hstack(4.0, vec![icon.opacity(if dimmed { 0.5 } else { 1.0 }), title_view])
        .pad(2.0)
        .bg(if selected { cx.theme.selected } else { Color::CLEAR }, Shape::Rounded(4.0))
        .msg("window", Arg::Str(format!("{}:{}", window.id, space.id)))
        .keyed(format!("window:{}", window.id))
}

/// Items of a `script.<name>` widget configured with `space = "<id>"`.
fn badge_view(item: &ScriptItem, cx: &Ctx) -> Node {
    let primary = cx.theme.foreground;
    let tint = item.color.map(|c| script::color(c, cx.theme, primary));
    let mut cells = Vec::new();
    if let Some(icon) = &item.icon {
        cells
            .push(script::icon_view(icon, script::BarStyle::ICON_SIZE, Weight::Regular).color(tint.unwrap_or(primary)));
    }
    if let Some(label) = &item.label {
        let dim = item.color == Some(ScriptItemColor::Secondary);
        cells.push(text(label.clone()).size(13.0).color(if dim { primary.opacity(0.5) } else { primary }));
    }
    let n = hstack(3.0, cells).pad_edges(0.0, 0.0, 0.0, 5.0);
    let n = match &item.tooltip {
        Some(t) => n.tooltip(t.clone()),
        None => n,
    };
    n.keyed(format!("badge:{}", item.id))
}

fn space_view(space: &Space, settings: &Settings, cx: &Ctx) -> Node {
    let style = script::BarStyle::new(cx);
    let focused = space.is_focused || space.windows.iter().any(|w| w.is_focused);
    let compact = cx.bar_height() < 30.0;
    let badges = script::space_badges(&space.id);
    let mut row = vec![gap(script::BarStyle::PILL_PADDING)];
    if settings.show_key {
        row.push(text(space.id.clone()).size(13.0).min_w(10.0));
        row.push(gap(5.0));
    }
    row.extend(badges.iter().map(|b| badge_view(b, cx)));
    row.push(hstack(2.0, space.windows.iter().map(|w| window_view(space, w, settings, cx)).collect()));
    row.push(gap(script::BarStyle::PILL_PADDING));
    let (fill, shape) = if compact {
        (if focused { cx.theme.no_active } else { Color::CLEAR }, Shape::Rect)
    } else {
        (if focused { cx.theme.active } else { cx.theme.no_active }, Shape::Rounded(style.radius))
    };
    let mut pill = hstack(0.0, row).height(style.pill_height);
    // A badge with `animation = "pulse"` pulses the whole pill in its colour, like SketchyBar's blinking workspace.
    if let Some(item) = badges.iter().find(|b| b.pulses()) {
        let c = item.color.map_or(cx.theme.accent, |c| script::color(c, cx.theme, cx.theme.foreground));
        pill = pill.behind(shape_node(shape, c).animate(Animation::Blink));
    }
    pill.bg(fill, shape).msg("space", Arg::Str(space.id.clone())).keyed(format!("space:{}", space.id))
}

fn shape_node(s: Shape, fill: Color) -> Node {
    Node::Shape { shape: s, fill, stroke: None, w: None, h: None }
}

/// Pushed by AeroSpace's `exec-on-workspace-change` through `barik trigger`.
const WORKSPACE_CHANGE_EVENT: &str = "aerospace_workspace_change";

struct SpacesWidget {
    _refresh_on: Subscription,
    state: Shared<Vec<Space>>,
    settings: Settings,
    requests: Sender<Request>,
    poller: Poller,
}

pub fn create(cfg: &Table, root: &Config) -> Box<dyn Widget> {
    let state = Shared::new(Vec::new());
    let (tx, rx) = channel();
    let mut engine = Engine {
        paths: Paths {
            yabai: root.yabai_path.clone(),
            aerospace: root.aerospace_path.clone(),
            omniwm: root.omniwm_path.clone(),
        },
        provider: None,
        requests: rx,
        state: state.clone(),
    };
    let poller = Poller::spawn("spaces", || perf::interval(Source::Spaces), move || engine.tick());
    let poker = poller.poker();
    let refresh_on = events::subscribe(move |e| {
        if e == WORKSPACE_CHANGE_EVENT || e == events::APPS_CHANGED {
            poker.poke();
        }
    });
    Box::new(SpacesWidget { _refresh_on: refresh_on, state, settings: Settings::from(cfg), requests: tx, poller })
}

impl Widget for SpacesWidget {
    fn view(&self, cx: &Ctx) -> Node {
        let spaces = arrange(&self.state.lock(), &self.settings);
        let pills = |settings: &Settings| {
            let items = spaces.iter().map(|s| space_view(s, settings, cx)).collect();
            hstack(if cx.bar_height() < 30.0 { 0.0 } else { script::BarStyle::PILL_SPACING }, items)
        };
        // Short of room (the bar's left section is full), pills drop their window titles before anything overlaps.
        let untitled = Settings { show_title: false, ..self.settings.clone() };
        let content = Node::FirstFitting(vec![pills(&self.settings), pills(&untitled)]);
        bar_item_padded(content, cx, 5.0).fg(cx.theme.foreground)
    }

    /// Zen mode changes `window.show-title`: keep the fetched spaces instead of starting empty.
    fn reconfigure(&mut self, cfg: &Table) -> bool {
        self.settings = Settings::from(cfg);
        true
    }

    fn on_action(&mut self, name: &str, arg: &Arg) {
        let req = match name {
            "space" => Request::Space(arg.str().to_owned()),
            "window" => match parse_window_arg(arg.str()) {
                Some(r) => r,
                None => return,
            },
            _ => return,
        };
        if self.requests.send(req).is_ok() {
            self.poller.poke();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Theme;
    use crate::ui::tests::FakeMeasure;

    fn win(id: i64, app: Option<&str>, title: &str, focused: bool) -> Window {
        Window { id, title: title.into(), app_name: app.map(Into::into), bundle_id: None, is_focused: focused }
    }

    fn settings() -> Settings {
        Settings::from(&Table::new())
    }

    #[test]
    fn settings_defaults_and_config_keys() {
        assert_eq!(
            settings(),
            Settings {
                show_key: true,
                show_title: true,
                title_max_length: 50,
                always_display_app_name_for: vec![],
                order: vec![],
                show_empty: false
            }
        );
        let cfg: Table = r#"
            space.show-key = false
            window.show-title = false
            window.title.max-length = 12
            window.title.always-display-app-name-for = ["Safari", 3]
        "#
        .parse()
        .unwrap();
        assert_eq!(
            Settings::from(&cfg),
            Settings {
                show_key: false,
                show_title: false,
                title_max_length: 12,
                always_display_app_name_for: vec!["Safari".into()],
                order: vec![],
                show_empty: false
            }
        );
    }

    #[test]
    fn arrange_puts_configured_order_first_and_hides_empty_unfocused_spaces() {
        let space = |id: &str, windows: usize, focused: bool| Space {
            id: id.into(),
            is_focused: focused,
            windows: (0..windows as i64).map(|i| win(i, None, "w", false)).collect(),
        };
        let spaces = vec![
            space("B", 1, false),
            space("T", 1, false),
            space("A", 1, false),
            space("X", 0, false),
            space("Z", 0, true),
        ];
        let s = Settings { order: vec!["T".into(), "A".into()], ..settings() };
        let ids = |v: Vec<Space>| v.into_iter().map(|s| s.id).collect::<Vec<_>>();
        assert_eq!(ids(arrange(&spaces, &s)), vec!["T", "A", "B", "Z"]);
        let all = Settings { show_empty: true, ..s };
        assert_eq!(ids(arrange(&spaces, &all)), vec!["T", "A", "B", "X", "Z"]);
    }

    #[test]
    fn detection_priority_is_yabai_then_omniwm_then_aerospace() {
        assert_eq!(detect_kind(&["aerospace", "omniwm", "yabai"]), Some(Kind::Yabai));
        assert_eq!(detect_kind(&["aerospace", "omniwm"]), Some(Kind::OmniWM));
        assert_eq!(detect_kind(&["finder", "aerospace"]), Some(Kind::Aerospace));
        assert_eq!(detect_kind(&["finder", "AeroSpace"]), None);
        assert_eq!(detect_kind::<&str>(&[]), None);
    }

    #[test]
    fn label_prefers_app_name_unless_app_repeats() {
        let s = settings();
        let space = Space {
            id: "1".into(),
            is_focused: false,
            windows: vec![
                win(1, Some("Safari"), "Docs", true),
                win(2, Some("Safari"), "Mail web", false),
                win(3, Some("Mail"), "Inbox", false),
            ],
        };
        assert_eq!(window_label(&space, &space.windows[0], &s), "Docs");
        assert_eq!(window_label(&space, &space.windows[2], &s), "Mail");
        let always = Settings { always_display_app_name_for: vec!["Safari".into()], ..s.clone() };
        assert_eq!(window_label(&space, &space.windows[0], &always), "Safari");
        let none = Space { id: "2".into(), is_focused: false, windows: vec![win(4, None, "x", true)] };
        assert_eq!(window_label(&none, &none.windows[0], &s), "");
    }

    #[test]
    fn label_truncates_and_caps_at_20_with_more_than_3_windows() {
        let s = Settings { title_max_length: 5, ..settings() };
        let one = Space { id: "1".into(), is_focused: false, windows: vec![win(1, Some("Terminal"), "t", true)] };
        assert_eq!(window_label(&one, &one.windows[0], &s), "Termi...");
        let long = "A".repeat(30);
        let many = Space {
            id: "1".into(),
            is_focused: false,
            windows: (0..4).map(|i| win(i, Some(&long), "t", i == 0)).collect(),
        };
        let mut s50 = settings();
        s50.always_display_app_name_for = vec![long.clone()];
        assert_eq!(window_label(&many, &many.windows[0], &s50), format!("{}...", "A".repeat(20)));
        assert_eq!(truncate("héllo", 5), "héllo");
    }

    #[test]
    fn grouping_keeps_order_and_empty_spaces_and_drops_unknown() {
        let spaces = vec![
            Space { id: "a".into(), is_focused: false, windows: vec![] },
            Space { id: "b".into(), is_focused: true, windows: vec![] },
        ];
        let out = group_windows(
            spaces,
            vec![
                ("b".into(), win(2, None, "x", false)),
                ("z".into(), win(3, None, "y", false)),
                ("b".into(), win(1, None, "w", false)),
            ],
        );
        assert_eq!(out.len(), 2);
        assert!(out[0].windows.is_empty());
        assert_eq!(out[1].windows.iter().map(|w| w.id).collect::<Vec<_>>(), vec![2, 1]);
    }

    #[test]
    fn window_arg_round_trips_space_ids_with_colons() {
        assert_eq!(parse_window_arg("-37:dev:2"), Some(Request::Window { space_id: "dev:2".into(), window_id: -37 }));
        assert_eq!(parse_window_arg("x:1"), None);
        assert_eq!(parse_window_arg("12"), None);
    }

    #[test]
    fn space_chip_layout_and_taps() {
        let theme = Theme::new(true);
        let config = Config::default();
        let cx = Ctx { theme: &theme, config: &config };
        let space = Space {
            id: "2".into(),
            is_focused: false,
            windows: vec![win(7, Some("Safari"), "Docs", true), win(8, Some("Mail"), "Inbox", false)],
        };
        let node = space_view(&space, &settings(), &cx);
        let scene = render(&node, &FakeMeasure, Size::new(INF, 30.0), &ScrollOffsets::new(), Color::WHITE);
        // 8 + key 10 (min) + 5 + [2+16+4+(Safari 42)+2] + 2 + [2+16+2] + 8, in a 26pt pill
        assert_eq!(scene.size, Size::new(8.0 + 10.0 + 5.0 + 66.0 + 2.0 + 20.0 + 8.0, 26.0));
        let actions: Vec<_> = scene.hits.iter().map(|h| h.action.clone()).collect();
        assert_eq!(
            actions,
            vec![
                Action::Msg("space", Arg::Str("2".into())),
                Action::Msg("window", Arg::Str("7:2".into())),
                Action::Msg("window", Arg::Str("8:2".into())),
            ]
        );
        assert!(scene.draws.iter().any(|d| matches!(d, Draw::Shape { fill, .. } if *fill == theme.active)));
        assert!(scene.draws.iter().any(|d| matches!(d, Draw::Text { text, .. } if text == "Safari")));
        assert!(!scene.draws.iter().any(|d| matches!(d, Draw::Text { text, .. } if text == "Mail")));
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn engine_without_window_manager_clears_spaces_and_drains_requests() {
        let state = Shared::new(vec![Space { id: "1".into(), is_focused: true, windows: vec![] }]);
        let (tx, rx) = channel();
        tx.send(Request::Space("1".into())).unwrap();
        let mut engine = Engine {
            paths: Paths { yabai: String::new(), aerospace: String::new(), omniwm: String::new() },
            provider: None,
            requests: rx,
            state: state.clone(),
        };
        engine.tick();
        assert!(state.lock().is_empty());
        assert!(engine.requests.try_recv().is_err());
    }
}
