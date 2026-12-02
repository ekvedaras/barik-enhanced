//! Views the host owns: the bar layout, settings menu, configurator,
//! what's-new banner and changelog. Portable so layout is testable.

use crate::config::{Config, WidgetItem};
use crate::theme::{Color, Theme};
use crate::ui::*;
use crate::widgets::CATALOG;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const CHANGELOG: &str = include_str!("../../CHANGELOG.md");

/// Host-level messages (taps with no widget scope).
pub mod msg {
    pub const BANNER_CHANGELOG: &str = "banner.changelog";
    pub const BANNER_DISMISS: &str = "banner.dismiss";
    pub const CFG_UP: &str = "cfg.up";
    pub const CFG_DOWN: &str = "cfg.down";
    pub const CFG_REMOVE: &str = "cfg.remove";
    pub const CFG_ADD: &str = "cfg.add";
    pub const OVERFLOW: &str = "overflow";
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Banner {
    pub whats_new: bool,
}

/// What one widget puts on the bar.
pub enum BarView {
    Whole(Node),
    /// Pieces that may hide behind the `+N` pill, see [`crate::widgets::OverflowPart`].
    Parts(Vec<crate::widgets::OverflowPart>),
}

/// The screen a bar is composed for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BarScreen {
    pub width: f64,
    /// None on screens without a camera notch.
    pub notch: Option<Notch>,
}

/// Where the camera notch covers the bar, in points from the screen's left edge.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Notch {
    pub start: f64,
    pub end: f64,
}

/// A composed bar and the popup rows of what its `+N` pill hides, each with its widget's index.
pub struct Composed {
    pub node: Node,
    pub hidden: Vec<(usize, Node)>,
}

/// Animation key of a widget: its id, numbered from the second instance of the same id on.
fn widget_key(seen: &mut std::collections::HashMap<String, usize>, id: &str) -> String {
    let n = seen.entry(id.to_owned()).or_insert(0);
    *n += 1;
    if *n == 1 {
        format!("widget:{id}")
    } else {
        format!("widget:{id}#{n}")
    }
}

/// Room kept for the `+N` pill once anything overflows.
const BADGE_RESERVE: f64 = 48.0;

/// Swift `MenuBarView`: items before the first spacer/divider are the left section;
/// the rest, then time items, banner and gear, are pinned right. The left section yields
/// to the right one: script pieces that do not fit hide behind a `+N` pill.
///
/// A `notch` item keeps the camera notch clear: left items before it end left of the notch,
/// left items after it start right of it, and right items that do not fit right of the notch
/// move left of it.
#[allow(clippy::too_many_arguments)]
pub fn compose(
    config: &Config,
    items: &[(usize, &WidgetItem, BarView)],
    banner: &Banner,
    theme: &Theme,
    reservation: f64,
    screen: BarScreen,
    m: &dyn Measure,
) -> Composed {
    let spacing = config.foreground.spacing;
    let bar_h = config.foreground.resolved_height().max(1.0);
    let mut left: Vec<(usize, BarView)> = Vec::new();
    let mut left_after_notch = None;
    let mut notch_marked = false;
    let mut right = Vec::new();
    let mut time = Vec::new();
    let mut split = false;
    let mut banner_shown = false;
    let mut seen = std::collections::HashMap::new();
    for (idx, item, view) in items {
        let node = match (item.id.as_str(), view) {
            ("spacer" | "divider", _) if !split => {
                split = true;
                continue;
            }
            ("spacer", _) => Node::Spacer(8.0),
            ("divider", _) => capsule(2.0, 15.0, theme.active),
            ("notch", _) => {
                notch_marked = true;
                if !split {
                    left_after_notch = Some(left.len());
                }
                continue;
            }
            ("system-banner", _) => {
                banner_shown = true;
                banner_view(banner)
            }
            (_, BarView::Parts(parts)) if !split => {
                let parts = parts
                    .iter()
                    .map(|p| crate::widgets::OverflowPart { node: p.node.clone().scope(*idx), rows: p.rows.clone() })
                    .collect();
                left.push((*idx, BarView::Parts(parts)));
                continue;
            }
            (_, BarView::Parts(parts)) => hstack(4.0, parts.iter().map(|p| p.node.clone()).collect()).scope(*idx),
            (_, BarView::Whole(node)) => node.clone().scope(*idx),
        }
        // By id, not position: zen mode hides widgets before it, which must not make it look new.
        .keyed(widget_key(&mut seen, &item.id));
        if item.id == "default.time" {
            time.push(node);
        } else if split {
            right.push(node);
        } else {
            left.push((*idx, BarView::Whole(node)));
        }
    }

    let mut pinned = right;
    let time_at = pinned.len()..pinned.len() + time.len();
    pinned.extend(time);
    if !banner_shown {
        pinned.push(banner_view(banner));
    }
    pinned.push(
        symbol("gearshape.fill")
            .size(12.0)
            .color(Color::WHITE.opacity(0.4))
            .fill_h()
            .on_tap(Action::App(AppAction::ShowSettings))
            .pad_edges(0.0, 8.0, 0.0, 0.0),
    );
    let measure = |n: &Node, w: f64| render(n, m, Size::new(w, bar_h), &ScrollOffsets::new(), Color::WHITE).size.w;
    let hp = config.foreground.horizontal_padding;
    let notch = screen.notch.filter(|_| notch_marked);
    let widths: Vec<f64> = pinned.iter().map(|n| measure(n, INF)).collect();
    // Only the clock gives up width: its inline event shortens.
    let narrowest: Vec<f64> = pinned
        .iter()
        .zip(&widths)
        .enumerate()
        .map(|(i, (n, w))| if time_at.contains(&i) { measure(n, 0.0).min(*w) } else { *w })
        .collect();
    let (right_node, right_start) =
        right_section(pinned, &widths, &narrowest, screen.width - reservation, notch, spacing);
    let room = right_start - spacing - hp;

    let mut segments = vec![LeftSegment { items: left, start: 0.0, end: room }];
    if let Some(n) = notch {
        let after_start = n.end + spacing - hp;
        let before = &mut segments[0];
        before.end = before.end.min(n.start - spacing - hp);
        if let Some(at) = left_after_notch.filter(|_| after_start < room) {
            let after = before.items.split_off(at);
            segments.push(LeftSegment { items: after, start: after_start, end: room });
        }
    }

    let mut hiding = false;
    let mut hidden = Vec::new();
    let mut badge_in = None;
    let mut fitted: Vec<(Vec<Node>, f64)> = Vec::new();
    for (i, segment) in segments.into_iter().enumerate() {
        let was_hiding = hiding;
        let start = segment.start;
        let (nodes, rows) = fit_segment(segment, spacing, &mut hiding, &measure);
        if hiding && !was_hiding {
            badge_in = Some(i);
        }
        hidden.extend(rows);
        fitted.push((nodes, start));
    }
    if let Some(i) = badge_in.filter(|_| !hidden.is_empty()) {
        fitted[i].0.push(overflow_badge(hidden.len(), bar_h, theme));
    }
    let left_node = match fitted.len() {
        1 => hstack(spacing, fitted.pop().unwrap().0),
        _ => {
            let (after, after_start) = fitted.pop().unwrap();
            let (before, _) = fitted.pop().unwrap();
            hstack(
                0.0,
                vec![
                    hstack(spacing, before).frame_spec(FrameSpec {
                        w: Some(after_start),
                        align_h: Align::Start,
                        ..Default::default()
                    }),
                    hstack(spacing, after),
                ],
            )
        }
    };
    let node = hstack(0.0, vec![left_node.clip(), spacer(), right_node])
        .fill_h()
        .height(bar_h)
        .pad_edges(0.0, hp, 0.0, reservation)
        .fg(theme.foreground_outside);
    Composed { node, hidden }
}

/// The pinned right section, ending at `end`, and its left edge. With a notch, when the items
/// do not fit between the notch and `end`, they first shrink towards `narrowest`; the items that
/// still do not fit move left of the notch, in order.
fn right_section(
    pinned: Vec<Node>,
    ideal: &[f64],
    narrowest: &[f64],
    end: f64,
    notch: Option<Notch>,
    spacing: f64,
) -> (Node, f64) {
    let span = |ws: &[f64]| if ws.is_empty() { 0.0 } else { ws.iter().sum::<f64>() + spacing * (ws.len() - 1) as f64 };
    let Some(notch) = notch.filter(|n| end - span(ideal) < n.end + spacing) else {
        return (hstack(spacing, pinned), end - span(ideal));
    };
    let mut excess = span(ideal) - (end - notch.end - spacing);
    let widths: Vec<f64> = ideal
        .iter()
        .zip(narrowest)
        .map(|(w, min)| {
            let cut = (w - min).min(excess).max(0.0);
            excess -= cut;
            w - cut
        })
        .collect();
    let pinned: Vec<Node> = pinned
        .into_iter()
        .zip(ideal.iter().zip(&widths))
        .map(|(n, (i, w))| if w < i { n.width(*w) } else { n })
        .collect();
    let first_right =
        (0..=widths.len()).find(|&i| end - span(&widths[i..]) >= notch.end + spacing).unwrap_or(widths.len());
    if first_right == 0 {
        return (hstack(spacing, pinned), end - span(&widths));
    }
    let right_start = end - span(&widths[first_right..]);
    let left_end = notch.start - spacing;
    let mut right = pinned;
    let left: Vec<Node> = right.drain(..first_right).collect();
    let node =
        hstack(0.0, vec![hstack(spacing, left), Node::Empty.width(right_start - left_end), hstack(spacing, right)]);
    (node, left_end - span(&widths[..first_right]))
}

/// A run of the left section's items and the span they get, in points from the section's start.
struct LeftSegment {
    items: Vec<(usize, BarView)>,
    start: f64,
    end: f64,
}

/// Lays out part of the left section within its span: whole widgets always show (a widget that can
/// shrink, like spaces dropping window titles, gets the room the whole widgets after it leave),
/// pieces that end past the room left for the `+N` pill hide from the first that does not fit,
/// here and in every later part.
fn fit_segment(
    LeftSegment { items, start, end }: LeftSegment,
    spacing: f64,
    hiding: &mut bool,
    measure: &dyn Fn(&Node, f64) -> f64,
) -> (Vec<Node>, Vec<(usize, Node)>) {
    let natural_of = |v: &BarView| match v {
        BarView::Whole(n) => measure(n, INF) + spacing,
        BarView::Parts(parts) => parts.iter().map(|p| measure(&p.node, INF) + spacing).sum(),
    };
    let room = end - start;
    let natural: f64 = items.iter().map(|(_, v)| natural_of(v)).sum::<f64>() - spacing;
    let limit = if natural > room { room - BADGE_RESERVE - spacing } else { room };
    let mut wholes_after = vec![0.0; items.len() + 1];
    for (i, (_, v)) in items.iter().enumerate().rev() {
        wholes_after[i] = wholes_after[i + 1] + if matches!(v, BarView::Whole(_)) { natural_of(v) } else { 0.0 };
    }
    let mut x = 0.0;
    let mut nodes = Vec::new();
    let mut hidden = Vec::new();
    for (i, (idx, view)) in items.into_iter().enumerate() {
        let edge = limit - wholes_after[i + 1];
        match view {
            BarView::Whole(n) => {
                x += measure(&n, (edge - x).max(0.0)) + spacing;
                nodes.push(n);
            }
            BarView::Parts(parts) => {
                for p in parts {
                    let w = measure(&p.node, INF);
                    if *hiding || x + w > edge {
                        *hiding = true;
                        hidden.extend(p.rows.into_iter().map(|r| (idx, r.scope(idx))));
                    } else {
                        x += w + spacing;
                        nodes.push(p.node);
                    }
                }
            }
        }
    }
    (nodes, hidden)
}

fn overflow_badge(count: usize, bar_h: f64, theme: &Theme) -> Node {
    let pill_h = (bar_h - 8.0).clamp(16.0, 26.0);
    text(format!("+{count}"))
        .size(12.0)
        .weight(Weight::Semibold)
        .color(theme.foreground)
        .pad_h(8.0)
        .height(pill_h)
        .bg(theme.no_active, Shape::Rounded(pill_h * 0.3))
        .msg(msg::OVERFLOW, Arg::None)
        .keyed("overflow")
}

/// Space between the bar and a popup.
pub const POPUP_GAP_BELOW_BAR: f64 = 6.0;
/// Closest a popup gets to the screen's left or right edge.
pub const POPUP_SCREEN_MARGIN: f64 = 8.0;

/// A popup of `size` centred under the widget at `anchor_x` (above it for a bottom bar),
/// clamped to the screen. Screen coordinates, origin bottom left.
pub fn popup_placement(screen: Rect, anchor_x: f64, bar_h: f64, at_bottom: bool, size: Size) -> Rect {
    let min_x = screen.x + POPUP_SCREEN_MARGIN;
    let max_x = (screen.x + screen.w - POPUP_SCREEN_MARGIN - size.w).max(min_x);
    let x = (anchor_x - size.w / 2.0).clamp(min_x, max_x);
    let y = if at_bottom {
        screen.y + bar_h + POPUP_GAP_BELOW_BAR
    } else {
        screen.y + screen.h - bar_h - POPUP_GAP_BELOW_BAR - size.h
    };
    Rect::new(x, y, size.w, size.h)
}

/// The `+N` popup: one row per hidden item.
pub fn overflow_popup(rows: &[(usize, Node)]) -> Node {
    vstack(2.0, rows.iter().map(|(_, r)| r.clone()).collect())
        .align(Align::Start)
        .pad(10.0)
        .min_w(220.0)
        .fg(Color::WHITE)
}

fn banner_button(content: Node, color: Color) -> Node {
    content.pad_v(5.0).pad_h(10.0).bg(color, Shape::Capsule).fg(Color::WHITE)
}

pub fn banner_view(b: &Banner) -> Node {
    let mut parts = Vec::new();
    if b.whats_new {
        parts.push(banner_button(
            hstack(
                6.0,
                vec![
                    text("What's new").weight(Weight::Semibold).msg(msg::BANNER_CHANGELOG, Arg::None),
                    symbol("xmark.circle.fill").msg(msg::BANNER_DISMISS, Arg::None),
                ],
            ),
            Color::GREEN.opacity(0.8),
        ));
    }
    hstack(8.0, parts)
}

fn menu_row(icon: &str, icon_color: Color, title: &str, action: Action) -> Node {
    hstack(10.0, vec![symbol(icon).size(13.0).color(icon_color).width(20.0), text(title).size(13.0), spacer()])
        .pad_h(12.0)
        .pad_v(8.0)
        .on_tap(action)
}

fn toggle_row(on: bool, title: &str, action: AppAction) -> Node {
    let (icon, color) =
        if on { ("checkmark.circle.fill", Color::GREEN) } else { ("circle", Color::WHITE.opacity(0.4)) };
    menu_row(icon, color, title, Action::App(action))
}

/// Swift `SettingsMenuView`.
pub fn settings_popup(background_blur: bool, launch_at_login: bool) -> Node {
    let dim = Color::WHITE.opacity(0.5);
    vstack(
        2.0,
        vec![
            menu_row("square.grid.2x2", dim, "Configure Widgets", Action::App(AppAction::Configure)),
            toggle_row(background_blur, "Blur Background", AppAction::ToggleBackgroundBlur),
            toggle_row(launch_at_login, "Launch at Login", AppAction::ToggleLaunchAtLogin),
            divider(Color::WHITE.opacity(0.15)).pad_h(12.0).pad_v(2.0),
            menu_row("info.circle", dim, "About Barik Enhanced", Action::App(AppAction::About)),
            menu_row("power", dim, "Quit", Action::App(AppAction::Quit)),
        ],
    )
    .align(Align::Start)
    .pad_v(6.0)
    .width(200.0)
}

fn catalog_entry(id: &str) -> (&str, &str) {
    CATALOG
        .iter()
        .find(|(i, _, _)| *i == id)
        .map(|(_, name, icon)| (*name, *icon))
        .unwrap_or((id, "questionmark.square"))
}

fn icon_button(icon: &str, name: &'static str, idx: usize, enabled: bool) -> Node {
    let s = symbol(icon).size(12.0).color(Color::WHITE.opacity(if enabled { 0.8 } else { 0.2 })).frame(22.0, 22.0);
    if enabled {
        s.msg(name, Arg::Num(idx as f64))
    } else {
        s
    }
}

/// Configurator window: reorder, remove and add widgets. Replaces the Swift
/// drag-and-drop grid with explicit buttons.
pub fn configurator(displayed: &[WidgetItem]) -> Node {
    let row_bg = Color::WHITE.opacity(0.06);
    let n = displayed.len();
    let active: Vec<Node> = displayed
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let (name, icon) = catalog_entry(&item.id);
            hstack(
                8.0,
                vec![
                    symbol(icon).size(13.0).width(20.0),
                    text(name).size(13.0),
                    spacer(),
                    icon_button("chevron.up", msg::CFG_UP, i, i > 0),
                    icon_button("chevron.down", msg::CFG_DOWN, i, i + 1 < n),
                    icon_button("minus.circle.fill", msg::CFG_REMOVE, i, true),
                ],
            )
            .pad_h(10.0)
            .pad_v(4.0)
            .bg(row_bg, Shape::Rounded(8.0))
        })
        .collect();
    let available: Vec<Node> = CATALOG
        .iter()
        .enumerate()
        .filter(|(_, (id, _, _))| matches!(*id, "spacer" | "divider") || !displayed.iter().any(|d| d.id == *id))
        .map(|(i, (_, name, icon))| {
            hstack(
                8.0,
                vec![
                    symbol(*icon).size(13.0).width(20.0),
                    text(*name).size(13.0),
                    spacer(),
                    icon_button("plus.circle.fill", msg::CFG_ADD, i, true),
                ],
            )
            .pad_h(10.0)
            .pad_v(4.0)
            .bg(row_bg, Shape::Rounded(8.0))
        })
        .collect();
    let column = |title: &str, rows: Vec<Node>, id: &'static str| {
        vstack(
            8.0,
            vec![
                text(title).size(12.0).weight(Weight::Semibold).color(Color::WHITE.opacity(0.6)).fill_w(Align::Start),
                vstack(4.0, rows).scroll(id, 460.0),
            ],
        )
        .width(300.0)
        .align(Align::Start)
    };
    hstack(
        20.0,
        vec![column("ACTIVE (left to right)", active, "cfg.active"), column("AVAILABLE", available, "cfg.available")],
    )
    .align(Align::Start)
    .pad(20.0)
    .fg(Color::WHITE)
}

/// Applies a configurator message to the displayed entries (id, inline params).
pub fn configurator_apply(ids: &mut Vec<(String, toml::Table)>, name: &str, idx: usize) {
    match name {
        msg::CFG_UP if idx > 0 && idx < ids.len() => ids.swap(idx, idx - 1),
        msg::CFG_DOWN if idx + 1 < ids.len() => ids.swap(idx, idx + 1),
        msg::CFG_REMOVE if idx < ids.len() => {
            ids.remove(idx);
        }
        msg::CFG_ADD => {
            if let Some((id, _, _)) = CATALOG.get(idx) {
                ids.push(((*id).to_owned(), toml::Table::new()));
            }
        }
        _ => {}
    }
}

/// The CHANGELOG.md section for `version` (`## [x.y.z]` or `## x.y.z`).
pub fn changelog_section(changelog: &str, version: &str) -> String {
    let mut out = Vec::new();
    let mut inside = false;
    for line in changelog.lines() {
        if let Some(title) = line.strip_prefix("## ") {
            if inside {
                break;
            }
            inside = title.contains(&format!("[{version}]")) || title.trim().starts_with(version);
        }
        if inside {
            out.push(line);
        }
    }
    out.join("\n").trim().to_owned()
}

/// Whether CHANGELOG.md has a section for this build's version.
pub fn has_changelog_entry() -> bool {
    !changelog_section(CHANGELOG, VERSION).is_empty()
}

/// Minimal Markdown: headings, bullets and paragraphs.
pub fn markdown(src: &str) -> Node {
    let rows = src
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let t = l.trim_start();
            let clean = |s: &str| s.replace("**", "").replace('`', "");
            if let Some(h) = t.strip_prefix("### ") {
                text(clean(h)).size(13.0).weight(Weight::Semibold).lines(0).pad_edges(8.0, 0.0, 0.0, 0.0)
            } else if let Some(h) = t.strip_prefix("## ") {
                text(clean(h)).size(15.0).weight(Weight::Bold).lines(0)
            } else if let Some(b) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")) {
                hstack(6.0, vec![text("•").size(12.0), text(clean(b)).size(12.0).lines(0)]).align(Align::Start)
            } else {
                text(clean(t)).size(12.0).lines(0)
            }
        })
        .map(|n| n.fill_w(Align::Start))
        .collect();
    vstack(6.0, rows).align(Align::Start)
}

/// Swift `ChangelogPopup`.
pub fn changelog_popup() -> Node {
    let section = changelog_section(CHANGELOG, VERSION);
    let body = if section.is_empty() { format!("No changelog entry for {VERSION}.") } else { section };
    vstack(
        0.0,
        vec![
            text(format!("v{VERSION} Changelog")).size(14.0).weight(Weight::Medium).pad(15.0),
            divider(Color::WHITE.opacity(0.2)),
            markdown(&body).pad_edges(20.0, 20.0, 20.0, 20.0).scroll("changelog", 540.0),
        ],
    )
    .width(500.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::tests::FakeMeasure;

    fn item(id: &str, pos: usize) -> WidgetItem {
        WidgetItem { id: id.into(), inline: Default::default(), instance_id: format!("{id}-{pos}") }
    }

    fn scopes_in_order(scene: &Scene) -> Vec<usize> {
        let mut v: Vec<(f64, usize)> = scene.hits.iter().filter_map(|h| h.scope.map(|s| (h.rect.x, s))).collect();
        v.sort_by(|a, b| a.0.total_cmp(&b.0));
        v.into_iter().map(|(_, s)| s).collect()
    }

    #[test]
    fn splits_left_and_right_and_pins_time_last() {
        let config = Config::default();
        let ids = ["default.spaces", "default.time", "spacer", "default.battery", "default.cpuram"];
        let items: Vec<WidgetItem> = ids.iter().enumerate().map(|(i, id)| item(id, i)).collect();
        let views: Vec<(usize, &WidgetItem, BarView)> =
            items.iter().enumerate().map(|(i, it)| (i, it, BarView::Whole(text(&it.id).popup_on_tap()))).collect();
        let theme = Theme::new(true);
        let screen = BarScreen { width: 2000.0, notch: None };
        let node = compose(&config, &views, &Banner::default(), &theme, 25.0, screen, &FakeMeasure).node;
        let scene = render(&node, &FakeMeasure, Size::new(2000.0, 55.0), &Default::default(), Color::WHITE);
        assert_eq!(scopes_in_order(&scene), vec![0, 3, 4, 1]);
        let spaces = scene.hits.iter().find(|h| h.scope == Some(0)).unwrap();
        assert_eq!(spaces.rect.x, 25.0);
        let gear = scene.hits.iter().find(|h| h.action == Action::App(AppAction::ShowSettings)).unwrap();
        assert!(gear.rect.x + gear.rect.w <= 2000.0 - 25.0 + 0.5);
        assert!(gear.rect.x > 1900.0);
    }

    fn parts(labels: &[&str]) -> BarView {
        BarView::Parts(
            labels
                .iter()
                .map(|l| crate::widgets::OverflowPart { node: text(*l).width(100.0), rows: vec![text(*l)] })
                .collect(),
        )
    }

    fn texts(scene: &Scene) -> Vec<String> {
        scene
            .draws
            .iter()
            .filter_map(|d| if let Draw::Text { text, .. } = d { Some(text.clone()) } else { None })
            .collect()
    }

    #[test]
    fn script_pieces_that_do_not_fit_hide_behind_a_counted_pill() {
        let config =
            Config::parse("[widgets]\ndisplayed = []\n[experimental.foreground]\nspacing = 10\nhorizontal-padding = 0")
                .unwrap();
        let ids = ["default.spaces", "script.a", "spacer", "default.battery"];
        let items: Vec<WidgetItem> = ids.iter().enumerate().map(|(i, id)| item(id, i)).collect();
        let views = vec![
            (0, &items[0], BarView::Whole(text("spaces").width(200.0))),
            (1, &items[1], parts(&["one", "two", "three", "four"])),
            (2, &items[2], BarView::Whole(Node::Empty)),
            (3, &items[3], BarView::Whole(text("battery").width(100.0))),
        ];
        let theme = Theme::new(true);
        let compose_at = |w: f64| {
            compose(&config, &views, &Banner::default(), &theme, 0.0, BarScreen { width: w, notch: None }, &FakeMeasure)
        };
        // Everything fits: 200 + 4 x (100 + 10) on the left, battery and gear on the right.
        let roomy = compose_at(1200.0);
        assert!(roomy.hidden.is_empty());
        // 700 wide: right is battery 100 + banner 0 + gear 20 with spacing, room for the left ~560,
        // minus the pill's 48 + 10: spaces and two pieces fit.
        let tight = compose_at(700.0);
        let shown =
            texts(&render(&tight.node, &FakeMeasure, Size::new(700.0, 24.0), &Default::default(), Color::WHITE));
        assert!(shown.contains(&"two".to_string()) && !shown.contains(&"three".to_string()));
        assert!(shown.contains(&"+2".to_string()));
        assert_eq!(tight.hidden.iter().map(|(i, _)| *i).collect::<Vec<_>>(), vec![1, 1]);
    }

    fn notched_bar(ids: &[&str], views: Vec<BarView>, width: f64) -> (Composed, Scene) {
        let config =
            Config::parse("[widgets]\ndisplayed = []\n[experimental.foreground]\nspacing = 10\nhorizontal-padding = 0")
                .unwrap();
        let items: Vec<WidgetItem> = ids.iter().enumerate().map(|(i, id)| item(id, i)).collect();
        let views: Vec<(usize, &WidgetItem, BarView)> =
            views.into_iter().enumerate().map(|(i, v)| (i, &items[i], v)).collect();
        let notch = Notch { start: width / 2.0 - 100.0, end: width / 2.0 + 100.0 };
        let screen = BarScreen { width, notch: Some(notch) };
        let composed = compose(&config, &views, &Banner::default(), &Theme::new(true), 0.0, screen, &FakeMeasure);
        let scene = render(&composed.node, &FakeMeasure, Size::new(width, 24.0), &Default::default(), Color::WHITE);
        (composed, scene)
    }

    fn whole(label: &str, w: f64) -> BarView {
        BarView::Whole(text(label).width(w).popup_on_tap())
    }

    fn span_of(scene: &Scene, scope: usize) -> (f64, f64) {
        let r = scene.hits.iter().find(|h| h.scope == Some(scope)).unwrap().rect;
        (r.x, r.x + r.w)
    }

    fn clear_of_notch(span: (f64, f64), width: f64) -> bool {
        span.1 <= width / 2.0 - 100.0 || span.0 >= width / 2.0 + 100.0
    }

    #[test]
    fn left_items_around_the_notch_marker_sit_on_either_side_of_the_notch() {
        let ids = ["a", "notch", "b", "spacer", "c"];
        let views = vec![
            whole("a", 100.0),
            BarView::Whole(Node::Empty),
            whole("b", 100.0),
            BarView::Whole(Node::Empty),
            whole("c", 100.0),
        ];
        let (_, scene) = notched_bar(&ids, views, 1500.0);
        assert_eq!(span_of(&scene, 0), (0.0, 100.0));
        assert_eq!(span_of(&scene, 2).0, 850.0 + 10.0);
    }

    #[test]
    fn script_pieces_hide_before_the_notch_and_the_pill_stays_left_of_it() {
        let ids = ["default.spaces", "script.a", "notch", "spacer", "default.battery"];
        let views = vec![
            whole("spaces", 400.0),
            parts(&["one", "two", "three", "four"]),
            BarView::Whole(Node::Empty),
            BarView::Whole(Node::Empty),
            whole("battery", 100.0),
        ];
        let (composed, scene) = notched_bar(&ids, views, 1500.0);
        // Left of the notch (650): spaces 400, then the pill's 48 + 10: one piece fits.
        assert_eq!(composed.hidden.len(), 3);
        let shown = texts(&scene);
        assert!(shown.contains(&"one".to_string()) && !shown.contains(&"two".to_string()));
        let pill = scene.hits.iter().find(|h| matches!(h.action, Action::Msg(msg::OVERFLOW, _)));
        assert!(pill.unwrap().rect.x + pill.unwrap().rect.w <= 650.0);
    }

    #[test]
    fn right_items_that_do_not_fit_right_of_the_notch_move_left_of_it() {
        let ids = ["default.spaces", "notch", "spacer", "x", "y", "z"];
        let views = vec![
            whole("spaces", 200.0),
            BarView::Whole(Node::Empty),
            BarView::Whole(Node::Empty),
            whole("x", 200.0),
            whole("y", 200.0),
            whole("z", 200.0),
        ];
        let (_, scene) = notched_bar(&ids, views, 1500.0);
        for scope in [0, 3, 4, 5] {
            assert!(clear_of_notch(span_of(&scene, scope), 1500.0), "{scope} at {:?}", span_of(&scene, scope));
        }
        // Right of the notch (860 to 1500) holds y, z and the gear; x moves left of it.
        assert_eq!(span_of(&scene, 3), (440.0, 640.0));
        assert!(span_of(&scene, 4).0 >= 860.0);
        let gear = scene.hits.iter().find(|h| h.action == Action::App(AppAction::ShowSettings)).unwrap();
        assert!(gear.rect.x + gear.rect.w <= 1500.0 + 0.5);
    }

    #[test]
    fn right_items_shrink_towards_their_narrowest_before_any_moves_left_of_the_notch() {
        let notch = Some(Notch { start: 650.0, end: 850.0 });
        let start_with = |narrowest: &[f64]| {
            let pinned: Vec<Node> = (0..3).map(|i| text(i.to_string())).collect();
            right_section(pinned, &[200.0, 350.0, 100.0], narrowest, 1500.0, notch, 10.0).1
        };
        // 670 wide, 640 right of the notch: the 350 shrinks to 320 and nothing moves.
        assert_eq!(start_with(&[200.0, 100.0, 100.0]), 860.0);
        // It shrinks no narrower than 330, so the 200 moves left of the notch.
        assert_eq!(start_with(&[200.0, 330.0, 100.0]), 640.0 - 200.0);
    }

    #[test]
    fn widgets_after_hidden_pieces_keep_their_room_and_push_nothing_off_screen() {
        let config =
            Config::parse("[widgets]\ndisplayed = []\n[experimental.foreground]\nspacing = 10\nhorizontal-padding = 0")
                .unwrap();
        let ids = ["default.spaces", "script.a", "default.x", "spacer", "default.battery"];
        let items: Vec<WidgetItem> = ids.iter().enumerate().map(|(i, id)| item(id, i)).collect();
        let views = vec![
            (0, &items[0], whole("spaces", 200.0)),
            (1, &items[1], parts(&["one", "two", "three", "four"])),
            (2, &items[2], whole("x", 150.0)),
            (3, &items[3], BarView::Whole(Node::Empty)),
            (4, &items[4], whole("battery", 100.0)),
        ];
        let screen = BarScreen { width: 700.0, notch: None };
        let composed = compose(&config, &views, &Banner::default(), &Theme::new(true), 0.0, screen, &FakeMeasure);
        let scene = render(&composed.node, &FakeMeasure, Size::new(700.0, 24.0), &Default::default(), Color::WHITE);
        let x = span_of(&scene, 2);
        assert_eq!(x.1 - x.0, 150.0);
        assert!(x.1 <= span_of(&scene, 4).0);
        let gear = scene.hits.iter().find(|h| h.action == Action::App(AppAction::ShowSettings)).unwrap();
        assert!(gear.rect.x + gear.rect.w <= 700.0 + 0.5);
    }

    #[test]
    fn notch_marker_takes_no_room_on_screens_without_a_notch() {
        let config = Config::default();
        let items = [item("notch", 0), item("default.spaces", 1)];
        let views =
            vec![(0, &items[0], BarView::Whole(Node::Empty)), (1, &items[1], BarView::Whole(text("x").popup_on_tap()))];
        let screen = BarScreen { width: 1500.0, notch: None };
        let node = compose(&config, &views, &Banner::default(), &Theme::new(true), 0.0, screen, &FakeMeasure).node;
        let scene = render(&node, &FakeMeasure, Size::new(1500.0, 24.0), &Default::default(), Color::WHITE);
        assert_eq!(span_of(&scene, 1).0, config.foreground.horizontal_padding);
    }

    #[test]
    fn popups_centre_under_their_widget_and_stay_on_screen() {
        let screen = Rect::new(0.0, 0.0, 1440.0, 900.0);
        let popup = Size::new(200.0, 100.0);
        let at = |x: f64, bottom: bool| popup_placement(screen, x, 30.0, bottom, popup);
        assert_eq!(at(700.0, false), Rect::new(600.0, 900.0 - 30.0 - 6.0 - 100.0, 200.0, 100.0));
        assert_eq!(at(1430.0, false).x + 200.0, 1440.0 - 8.0);
        assert_eq!(at(10.0, false).x, 8.0);
        assert_eq!(at(700.0, true).y, 36.0);
    }

    #[test]
    fn configurator_edits_id_list() {
        let entry = |id: &str| (id.to_owned(), toml::Table::new());
        let mut list: Vec<(String, toml::Table)> = ["a", "b", "c"].map(entry).to_vec();
        let ids = |l: &[(String, toml::Table)]| l.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>();
        configurator_apply(&mut list, msg::CFG_UP, 2);
        assert_eq!(ids(&list), ["a", "c", "b"]);
        configurator_apply(&mut list, msg::CFG_DOWN, 0);
        assert_eq!(ids(&list), ["c", "a", "b"]);
        configurator_apply(&mut list, msg::CFG_REMOVE, 1);
        assert_eq!(ids(&list), ["c", "b"]);
        configurator_apply(&mut list, msg::CFG_ADD, 0);
        assert_eq!(ids(&list), ["c", "b", "default.spaces"]);
        configurator_apply(&mut list, msg::CFG_UP, 0);
        assert_eq!(ids(&list), ["c", "b", "default.spaces"]);
    }

    #[test]
    fn changelog_section_by_version() {
        let log = "# Changelog\n\n## [2.0.0] - 2026\n- Rust\n\n## [1.9.1]\n- old";
        assert_eq!(changelog_section(log, "2.0.0"), "## [2.0.0] - 2026\n- Rust");
        assert_eq!(changelog_section(log, "3.0.0"), "");
    }
}
