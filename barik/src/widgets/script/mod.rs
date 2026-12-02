//! `script.<name>`: draws what a user script printed last. Hidden while it has no items.
//! See `model` for the contract.

mod model;
mod runner;

use super::{bar_item_padded, Ctx, Shared, Widget};
use crate::events::{self, Subscription};
use crate::poll::Poller;
use crate::theme::{rgba, Color, Theme};
use crate::ui::*;
use model::{Icon, Item, Mode, PopupRow, ScriptColor, Settings, Style};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use toml::Table;

pub use model::{Item as ScriptItem, ScriptColor as ScriptItemColor};

/// Items of script widgets with `space = "<id>"`, drawn by `default.spaces`.
static SPACE_BADGES: Mutex<Vec<(u64, String, Shared<Vec<Item>>)>> = Mutex::new(Vec::new());
static NEXT_WIDGET: AtomicU64 = AtomicU64::new(1);

pub fn space_badges(space_id: &str) -> Vec<Item> {
    let all = SPACE_BADGES.lock().unwrap_or_else(|e| e.into_inner());
    all.iter().filter(|(_, s, _)| s == space_id).flat_map(|(_, _, items)| items.lock().clone()).collect()
}

pub const ID_PREFIX: &str = "script.";
/// Joins an item id and a popup row index in a row's action argument.
const ROW_SEPARATOR: char = '\u{1f}';

pub fn create(name: &str, cfg: &Table) -> Box<dyn Widget> {
    let home = crate::config::home().to_string_lossy().into_owned();
    let Some(settings) = Settings::from_config(cfg, &home) else {
        eprintln!("barik: [{ID_PREFIX}{name}] has no command in [widgets.{ID_PREFIX}{name}]");
        return Box::new(ScriptWidget::idle(name));
    };
    let items = Shared::new(Vec::new());
    let receive = {
        let (items, name, home) = (items.clone(), name.to_owned(), home.clone());
        move |data: &[u8], source: &str| match model::parse_document(data, &home) {
            Ok(parsed) => items.set(parsed),
            Err(e) => {
                let text = String::from_utf8_lossy(&data[..data.len().min(200)]).into_owned();
                eprintln!(
                    "barik: [{ID_PREFIX}{name}] bad JSON from {source}, keeping the last items: {e}. Output: {text}"
                );
            }
        }
    };
    let (source, subscription) = match settings.mode {
        Mode::Stream => {
            let stream =
                runner::Stream::start(name.to_owned(), settings.command.clone(), move |line| receive(line, "stream"));
            (Source::Stream(stream), None)
        }
        Mode::Poll => {
            let interval = settings.interval.unwrap_or(Duration::from_secs(365 * 24 * 3600));
            let (n, command) = (name.to_owned(), settings.command.clone());
            let poller = Poller::spawn(
                &format!("script-{name}"),
                move || interval,
                move || {
                    if let Some(out) = runner::poll(&n, &command) {
                        receive(&out, "poll");
                    }
                },
            );
            let subscription = (!settings.events.is_empty()).then(|| {
                let (poker, wanted) = (poller.poker(), settings.events.clone());
                events::subscribe(move |event| {
                    if wanted.iter().any(|e| e == event) {
                        poker.poke();
                    }
                })
            });
            (Source::Poll(poller), subscription)
        }
    };
    let key = NEXT_WIDGET.fetch_add(1, Ordering::Relaxed);
    if let Some(space) = &settings.space {
        SPACE_BADGES.lock().unwrap_or_else(|e| e.into_inner()).push((key, space.clone(), items.clone()));
    }
    Box::new(ScriptWidget {
        key,
        name: name.to_owned(),
        space: settings.space.clone(),
        items,
        popup_item: None,
        _source: Some(source),
        _events: subscription,
    })
}

enum Source {
    Poll(#[allow(dead_code)] Poller),
    Stream(#[allow(dead_code)] runner::Stream),
}

struct ScriptWidget {
    key: u64,
    name: String,
    space: Option<String>,
    items: Shared<Vec<Item>>,
    /// Id of the item whose popup is open.
    popup_item: Option<String>,
    _source: Option<Source>,
    _events: Option<Subscription>,
}

impl ScriptWidget {
    fn idle(name: &str) -> ScriptWidget {
        ScriptWidget {
            key: 0,
            name: name.to_owned(),
            space: None,
            items: Shared::new(Vec::new()),
            popup_item: None,
            _source: None,
            _events: None,
        }
    }

    fn item(&self, id: &str) -> Option<Item> {
        self.items.lock().iter().find(|i| i.id == id).cloned()
    }
}

impl Drop for ScriptWidget {
    fn drop(&mut self) {
        SPACE_BADGES.lock().unwrap_or_else(|e| e.into_inner()).retain(|(k, _, _)| *k != self.key);
    }
}

impl Widget for ScriptWidget {
    fn view(&self, cx: &Ctx) -> Node {
        let items = self.items.lock();
        if items.is_empty() || self.space.is_some() {
            return Node::Empty;
        }
        let style = BarStyle::new(cx);
        let runs = model::runs(&items)
            .into_iter()
            .map(|run| {
                let last = run.len() - 1;
                hstack(
                    1.0,
                    run.iter()
                        .enumerate()
                        .map(|(i, item)| item_view(&self.name, item, i > 0, i < last, &style))
                        .collect(),
                )
            })
            .collect();
        bar_item_padded(hstack(BarStyle::PILL_SPACING, runs), cx, 5.0)
    }

    fn overflow_parts(&self, cx: &Ctx) -> Option<Vec<super::OverflowPart>> {
        let items = self.items.lock();
        if self.space.is_some() {
            return Some(Vec::new());
        }
        let style = BarStyle::new(cx);
        Some(
            model::runs(&items)
                .into_iter()
                .map(|run| {
                    let last = run.len() - 1;
                    let node = hstack(
                        1.0,
                        run.iter()
                            .enumerate()
                            .map(|(i, item)| item_view(&self.name, item, i > 0, i < last, &style))
                            .collect(),
                    );
                    // A bare mark (a group's leading icon) hides without a row.
                    let rows = run.iter().filter(|i| i.label.is_some()).map(overflow_row).collect();
                    super::OverflowPart { node, rows }
                })
                .collect(),
        )
    }

    fn popup(&self, _cx: &Ctx) -> Option<Node> {
        let item = self.item(self.popup_item.as_deref()?)?;
        Some(popup_view(&item))
    }

    fn on_action(&mut self, name: &str, arg: &Arg) {
        match name {
            "popup" => self.popup_item = Some(arg.str().to_owned()),
            "click" => {
                if let Some(click) = self.item(arg.str()).and_then(|i| i.click) {
                    runner::run_detached(&click);
                }
            }
            "right_click" => {
                if let Some(command) = self.item(arg.str()).and_then(|i| i.right_click) {
                    runner::run_detached(&command);
                }
            }
            "row" => {
                let Some((id, index)) = arg.str().split_once(ROW_SEPARATOR) else { return };
                let row = self.item(id).and_then(|i| index.parse::<usize>().ok().and_then(|n| i.popup.get(n).cloned()));
                if let Some(click) = row.and_then(|r| r.click) {
                    runner::run_detached(&click);
                }
            }
            _ => eprintln!("barik: [{ID_PREFIX}{}] unknown action {name}", self.name),
        }
    }
}

/// One look for every pill on the bar, modelled on the macOS menu bar.
pub struct BarStyle {
    pub pill_height: f64,
    pub radius: f64,
    theme: Theme,
}

impl BarStyle {
    pub const ICON_SIZE: f64 = 13.0;
    pub const PILL_PADDING: f64 = 8.0;
    /// Between pills of one widget; widgets are `experimental.foreground.spacing` apart.
    pub const PILL_SPACING: f64 = 4.0;

    pub fn new(cx: &Ctx) -> BarStyle {
        let pill_height = (cx.bar_height() - 8.0).clamp(16.0, 26.0);
        BarStyle { pill_height, radius: pill_height * 0.3, theme: *cx.theme }
    }

    /// A thin, short, low-contrast divider between groups, like the macOS menu bar uses.
    pub fn separator(&self) -> Node {
        capsule(1.0, 14.0, self.theme.foreground_outside.opacity(0.25)).pad_h(2.0).height(self.pill_height)
    }
}

pub fn color(c: ScriptColor, theme: &Theme, primary: Color) -> Color {
    match c {
        ScriptColor::Accent => theme.accent,
        ScriptColor::Primary => primary,
        ScriptColor::Secondary => primary.opacity(0.5),
        ScriptColor::Red => Color::RED,
        ScriptColor::Orange => Color::ORANGE,
        ScriptColor::Yellow => Color::YELLOW,
        ScriptColor::Green => Color::GREEN,
        ScriptColor::Blue => Color::BLUE,
        ScriptColor::Purple => Color::PURPLE,
        ScriptColor::Pink => rgba(1.0, 0.216, 0.373, 1.0),
        ScriptColor::Rgb(r, g, b) => rgba(r, g, b, 1.0),
    }
}

pub fn icon_view(icon: &Icon, size: f64, weight: Weight) -> Node {
    match icon {
        Icon::Symbol(name) => symbol(name.clone()).size(size).weight(weight),
        Icon::Text(t) => text(t.clone()).size(size).weight(weight),
        Icon::App { bundle_id } => {
            image(ImageSrc::BundleIcon { bundle_id: bundle_id.clone(), app_name: None }, size + 4.0, size + 4.0)
        }
        Icon::File { path } => image(ImageSrc::File(path.clone()), size + 4.0, size + 4.0),
    }
}

fn item_view(widget: &str, item: &Item, joined_leading: bool, joined_trailing: bool, style: &BarStyle) -> Node {
    item_node(item, joined_leading, joined_trailing, style).keyed(format!("script:{widget}:{}", item.id))
}

fn item_node(item: &Item, joined_leading: bool, joined_trailing: bool, style: &BarStyle) -> Node {
    let tooltip = |n: Node| match &item.tooltip {
        Some(t) => n.tooltip(t.clone()),
        None => n,
    };
    if item.style == Style::Separator {
        return tooltip(style.separator());
    }
    let pill = item.style == Style::Pill;
    let primary = if pill { style.theme.foreground } else { style.theme.foreground_outside };
    let tint = item.color.map(|c| color(c, &style.theme, primary));

    let mut content = Vec::new();
    if let Some(icon) = &item.icon {
        let mut n = icon_view(icon, BarStyle::ICON_SIZE, Weight::Regular).color(tint.unwrap_or(primary));
        if item.animation == Some(model::Animation::Spin) {
            n = n.animate(Animation::Spin);
        }
        content.push(n);
    }
    if let Some(label) = &item.label {
        // A colour marks state on the icon; the label stays primary so it reads on any
        // wallpaper. Only `secondary` dims the label too: the whole item is inactive.
        let dim = item.color == Some(ScriptColor::Secondary);
        content.push(text(label.clone()).size(13.0).color(if dim { primary.opacity(0.5) } else { primary }));
    }
    let mut n = hstack(4.0, content);
    if item.animation == Some(model::Animation::Pulse) {
        n = n.animate(Animation::Pulse);
    }
    let inner = 2.0;
    let shape = Shape::RoundedSides {
        leading: if joined_leading { inner } else { style.radius },
        trailing: if joined_trailing { inner } else { style.radius },
    };
    n = n.pad_h(if pill { BarStyle::PILL_PADDING } else { 2.0 }).height(style.pill_height);
    if pill {
        n = n.bg(style.theme.no_active, shape);
    }
    if item.outline {
        n = n.border(tint.unwrap_or(style.theme.foreground), 1.0, shape);
    }
    if item.animation == Some(model::Animation::Shake) {
        n = n.animate(Animation::Shake);
    }
    let id = Arg::Str(item.id.clone());
    if item.click.is_some() {
        n = n.on_tap(Action::Msg("click", id.clone()));
    } else if !item.popup.is_empty() {
        n = n.on_tap(Action::PopupFor(id.clone()));
    }
    // Without a right-click action the bar's own context menu opens.
    if item.right_click.is_some() {
        n = n.on_secondary_tap(Action::Msg("right_click", id));
    } else if item.click.is_some() && !item.popup.is_empty() {
        n = n.on_secondary_tap(Action::PopupFor(id));
    }
    tooltip(n)
}

/// Rows of an item's `popup`, kept live while the script keeps printing.
fn popup_view(item: &Item) -> Node {
    let mut sections = Vec::new();
    if item.icon.is_some() || item.label.is_some() {
        let mut header = Vec::new();
        if let Some(icon) = &item.icon {
            let c = item.color.map_or(Color::WHITE, |c| color(c, &Theme::new(true), Color::WHITE));
            header.push(icon_view(icon, 18.0, Weight::Semibold).color(c));
        }
        if let Some(label) = &item.label {
            header.push(text(label.clone()).size(15.0).weight(Weight::Semibold));
        }
        sections.push(hstack(10.0, header).pad_edges(6.0, 10.0, 0.0, 10.0));
    }
    let rows = item.popup.iter().enumerate().map(|(i, row)| popup_row(&item.id, i, row)).collect();
    sections.push(vstack(2.0, rows).align(Align::Start));
    vstack(8.0, sections).align(Align::Start).pad(10.0).min_w(220.0).fg(Color::WHITE)
}

/// The item as a row of the bar's `+N` popup; a click runs the item's `click`.
fn overflow_row(item: &Item) -> Node {
    let row = PopupRow { icon: item.icon.clone(), label: item.label.clone(), color: item.color, click: None };
    let n = popup_row(&item.id, 0, &row);
    match item.click {
        Some(_) => n.msg("click", Arg::Str(item.id.clone())),
        None => n,
    }
}

fn popup_row(item_id: &str, index: usize, row: &PopupRow) -> Node {
    let mut cells = Vec::new();
    if let Some(icon) = &row.icon {
        let c = row.color.map_or(Color::WHITE, |c| color(c, &Theme::new(true), Color::WHITE));
        cells.push(icon_view(icon, 14.0, Weight::Semibold).color(c).width(18.0));
    }
    if let Some(label) = &row.label {
        cells.push(text(label.clone()));
    }
    cells.push(spacer());
    let n = hstack(10.0, cells).pad_edges(5.0, 10.0, 5.0, 10.0).fill_w(Align::Start);
    match row.click {
        Some(_) => n.msg("row", Arg::Str(format!("{item_id}{ROW_SEPARATOR}{index}"))),
        None => n,
    }
}
