//! `CanvasView`: draws a laid-out [`Scene`] and turns mouse input into
//! actions for the app. One class serves the bars, the popup and the
//! configurator window.

use crate::theme::Color;
use crate::ui::transition::{self, Frames};
use crate::ui::{
    Action, Align, Animation, Design, Draw, Effect, Font, Hit, ImageSrc, Measure, Rect, Scene, Shape, Size, Weight,
};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::sel;
use objc2::{define_class, msg_send, AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSAttributedStringNSExtendedStringDrawing, NSBezierPath, NSColor, NSCompositingOperation, NSEvent, NSFont,
    NSFontAttributeName, NSFontDescriptorSystemDesignRounded, NSFontWeight, NSFontWeightBold, NSFontWeightLight,
    NSFontWeightMedium, NSFontWeightRegular, NSFontWeightSemibold, NSForegroundColorAttributeName, NSGraphicsContext,
    NSImage, NSImageSymbolConfiguration, NSLineBreakMode, NSLineCapStyle, NSLineJoinStyle, NSMutableParagraphStyle,
    NSParagraphStyleAttributeName, NSStringDrawingOptions, NSTextAlignment, NSView, NSWorkspace,
};
use objc2_app_kit::{NSTrackingArea, NSTrackingAreaOptions};
use objc2_core_graphics::CGContext;
use objc2_foundation::{NSAttributedString, NSData, NSDictionary, NSPoint, NSRect, NSSize, NSString, NSZeroRect};
use objc2_foundation::{NSRunLoop, NSRunLoopCommonModes};
use objc2_quartz_core::CADisplayLink;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Bar(usize),
    Popup,
    Configurator,
}

/// A layout animation in progress, see [`crate::ui::transition`].
struct Moving {
    start: Instant,
    from: Frames,
    removed: Vec<transition::Removed>,
}

pub struct Ivars {
    kind: Cell<Kind>,
    scene: RefCell<Scene>,
    moving: RefCell<Option<Moving>>,
    /// Where keyed groups were drawn last, so a new animation starts from what is on screen.
    drawn: RefCell<Frames>,
    /// Paces animation frames to the display's refresh; paused while nothing animates.
    link: RefCell<Option<Retained<CADisplayLink>>>,
    /// Pointer position over a popup, for hover highlights.
    hover: Cell<Option<(f64, f64)>>,
    pressed: RefCell<Option<Hit>>,
    tooltips: RefCell<Vec<Retained<NSString>>>,
}

define_class!(
    // SAFETY: NSView has no subclassing requirements; CanvasView does not implement Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "BarikCanvasView"]
    #[ivars = Ivars]
    pub struct CanvasView;

    impl CanvasView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, dirty: NSRect) {
            let frame_start = Instant::now();
            let scene = self.ivars().scene.borrow();
            let progress = self.ivars().moving.borrow().as_ref().map(|m| m.start.elapsed().as_secs_f64() / transition::DURATION);
            if progress.is_some_and(|t| t >= 1.0) {
                *self.ivars().moving.borrow_mut() = None;
            }
            let moving = self.ivars().moving.borrow();
            let mut drawn = Frames::default();
            match moving.as_ref() {
                Some(m) => {
                    let p = transition::ease(progress.unwrap_or(1.0));
                    draw_scene_moving(&scene, Some((&m.from, p)), &mut drawn);
                    for gone in &m.removed {
                        draw_removed(gone, &m.from, &drawn, 1.0 - p);
                    }
                }
                None => {
                    let dirty = Rect::new(dirty.origin.x, dirty.origin.y, dirty.size.width, dirty.size.height);
                    HOVER.with(|h| h.set(self.hovered(&scene)));
                    draw_scene_in(&scene, Some(dirty), None, &mut drawn);
                    HOVER.with(|h| h.set(None));
                }
            }
            *self.ivars().drawn.borrow_mut() = drawn;
            if debug_frames() && moving.is_some() {
                let since = self.ivars().moving.borrow().as_ref().map_or(0.0, |m| m.start.elapsed().as_secs_f64() * 1000.0);
                eprintln!("frame {:.2} ms at {since:.1} dirty {:.0}x{:.0}", frame_start.elapsed().as_secs_f64() * 1000.0, dirty.size.width, dirty.size.height);
            }
            if moving.is_some() || scene.animated() {
                self.run_frames(true);
            }
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            let (x, y) = self.point(event);
            let hit = self.ivars().scene.borrow().hit(x, y).cloned();
            if let Some(h) = &hit {
                if let Action::Slide(name) = h.action {
                    self.slide(h, name, x);
                }
            } else if let Kind::Bar(_) = self.ivars().kind.get() {
                // A click on the bar outside any widget closes an open popup.
                super::app::close_popup();
            }
            *self.ivars().pressed.borrow_mut() = hit;
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            let (x, _) = self.point(event);
            let pressed = self.ivars().pressed.borrow().clone();
            if let Some(h) = pressed {
                if let Action::Slide(name) = h.action {
                    self.slide(&h, name, x);
                }
            }
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) {
            let (x, y) = self.point(event);
            let pressed = self.ivars().pressed.borrow_mut().take();
            if let Some(h) = pressed {
                if !matches!(h.action, Action::Slide(_)) && h.rect.contains(x, y) {
                    let anchor = self.screen_rect(h.rect);
                    super::app::dispatch(self.ivars().kind.get(), h.scope, h.action, anchor);
                }
            }
        }

        #[unsafe(method(rightMouseDown:))]
        fn right_mouse_down(&self, event: &NSEvent) {
            let (x, y) = self.point(event);
            let hit = self.ivars().scene.borrow().secondary_hit(x, y).cloned();
            if let Some(h) = hit {
                let anchor = self.screen_rect(h.rect);
                super::app::dispatch(self.ivars().kind.get(), h.scope, h.action, anchor);
            } else if let Kind::Bar(_) = self.ivars().kind.get() {
                super::menu::show_context_menu(event, self);
            }
        }

        /// Display-link tick: draws the next animation frame, or stops ticking when idle.
        #[unsafe(method(step:))]
        fn step(&self, _link: Option<&AnyObject>) {
            let busy = self.ivars().moving.borrow().is_some() || self.ivars().scene.borrow().animated();
            if busy {
                self.draw_animation_frame();
            } else {
                self.run_frames(false);
            }
        }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, event: &NSEvent) {
            self.set_hover(Some(self.point(event)));
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            self.set_hover(None);
        }

        #[unsafe(method(updateTrackingAreas))]
        fn update_tracking_areas(&self) {
            unsafe {
                let _: () = msg_send![super(self), updateTrackingAreas];
            }
            if self.ivars().kind.get() != Kind::Popup || !self.trackingAreas().is_empty() {
                return;
            }
            let options = NSTrackingAreaOptions::MouseMoved
                | NSTrackingAreaOptions::MouseEnteredAndExited
                | NSTrackingAreaOptions::ActiveAlways
                | NSTrackingAreaOptions::InVisibleRect;
            let area = unsafe {
                NSTrackingArea::initWithRect_options_owner_userInfo(
                    NSTrackingArea::alloc(),
                    NSZeroRect,
                    options,
                    Some(self),
                    None,
                )
            };
            self.addTrackingArea(&area);
        }

        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            self.ivars().kind.get() == Kind::Popup
        }

        /// Escape closes the popup.
        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            const ESCAPE: u16 = 53;
            if event.keyCode() == ESCAPE {
                super::app::close_popup();
            }
        }

        #[unsafe(method(scrollWheel:))]
        fn scroll_wheel(&self, event: &NSEvent) {
            let (x, y) = self.point(event);
            let area = self.ivars().scene.borrow().scroll_at(x, y).cloned();
            if let Some(a) = area {
                let dy = event.scrollingDeltaY() * if event.hasPreciseScrollingDeltas() { 1.0 } else { 10.0 };
                super::app::scroll(self.ivars().kind.get(), a.id, -dy, a.max_offset);
            }
        }
    }
);

impl CanvasView {
    pub fn new(mtm: MainThreadMarker, kind: Kind, frame: NSRect) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(Ivars {
            kind: Cell::new(kind),
            scene: RefCell::new(Scene::default()),
            moving: RefCell::new(None),
            drawn: RefCell::new(Frames::default()),
            link: RefCell::new(None),
            hover: Cell::new(None),
            pressed: RefCell::new(None),
            tooltips: RefCell::new(Vec::new()),
        });
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }

    /// Replaces the scene, redrawing only when it changed.
    pub fn set_scene(&self, scene: Scene) {
        let old = self.ivars().scene.borrow();
        if *old == scene {
            return;
        }
        // Reinstalling cancels a pending tooltip, so only do it when they changed;
        // the bar's text changes every few seconds.
        let tooltips_changed = old.tooltips != scene.tooltips;
        drop(old);
        if tooltips_changed {
            self.removeAllToolTips();
            let mut owners = self.ivars().tooltips.borrow_mut();
            owners.clear();
            for t in &scene.tooltips {
                // An NSString owner supplies its own description as the tooltip text.
                let s = NSString::from_str(&t.text);
                unsafe {
                    self.addToolTipRect_owner_userData(ns_rect(t.rect), &s, std::ptr::null_mut());
                }
                owners.push(s);
            }
        }
        if matches!(self.ivars().kind.get(), Kind::Bar(_)) {
            self.start_moving(&scene);
        }
        *self.ivars().scene.borrow_mut() = scene;
        self.setNeedsDisplay(true);
    }

    /// Animates keyed groups from where they are on screen to their place in `next`.
    fn start_moving(&self, next: &Scene) {
        let old = self.ivars().scene.borrow();
        if old.draws.is_empty() {
            return;
        }
        let from = self.ivars().drawn.borrow().clone();
        let to = Frames::of(next);
        if !transition::changes(&from, &to) {
            return;
        }
        let removed = transition::removed_groups(&old, &to);
        *self.ivars().moving.borrow_mut() = Some(Moving { start: Instant::now(), from, removed });
    }

    fn set_hover(&self, at: Option<(f64, f64)>) {
        let scene = self.ivars().scene.borrow();
        let before = self.ivars().hover.get().and_then(|(x, y)| scene.hit(x, y).map(|h| h.draw_at));
        let after = at.and_then(|(x, y)| scene.hit(x, y).map(|h| h.draw_at));
        drop(scene);
        self.ivars().hover.set(at);
        if before != after {
            self.setNeedsDisplay(true);
        }
    }

    /// The tap region under the pointer, highlighted like a menu item: accent on a full-width
    /// row, a light fill on a small button. Sliders show none.
    fn hovered(&self, scene: &Scene) -> Option<(usize, Rect, Color)> {
        let (x, y) = self.ivars().hover.get()?;
        let h = scene.hit(x, y)?;
        if matches!(h.action, Action::Slide(_)) {
            return None;
        }
        let row = h.rect.w >= scene.size.w * 0.6;
        if row {
            // Inset like a macOS menu item, so the highlight floats inside the popup's edges.
            let inset = (6.0 - h.rect.x).max(0.0).max(6.0 - (scene.size.w - h.rect.x - h.rect.w));
            let r = Rect::new(h.rect.x + inset, h.rect.y, h.rect.w - 2.0 * inset, h.rect.h);
            return Some((h.draw_at, r, super::app::accent()));
        }
        Some((h.draw_at, h.rect, Color::WHITE.opacity(0.12)))
    }

    fn run_frames(&self, on: bool) {
        let mut link = self.ivars().link.borrow_mut();
        if let Some(l) = link.as_ref() {
            l.setPaused(!on);
            return;
        }
        if !on {
            return;
        }
        let l = unsafe { self.displayLinkWithTarget_selector(self, sel!(step:)) };
        unsafe { l.addToRunLoop_forMode(&NSRunLoop::mainRunLoop(), NSRunLoopCommonModes) };
        *link = Some(l);
    }

    /// Next animation frame: the whole view while groups move, else only animated areas.
    pub fn draw_animation_frame(&self) {
        if self.ivars().moving.borrow().is_some() {
            self.setNeedsDisplay(true);
            return;
        }
        let rects = self.ivars().scene.borrow().animated_rects();
        for r in rects {
            self.setNeedsDisplayInRect(ns_rect(r));
        }
    }

    fn point(&self, event: &NSEvent) -> (f64, f64) {
        let p = self.convertPoint_fromView(event.locationInWindow(), None);
        (p.x, p.y)
    }

    fn slide(&self, h: &Hit, name: &'static str, x: f64) {
        // The knob centre travels from x + r to x + w - r (see `ui::place`).
        let r = crate::ui::SLIDER_KNOB / 2.0;
        let travel = h.rect.w - 2.0 * r;
        let v = if travel > 0.0 { ((x - h.rect.x - r) / travel).clamp(0.0, 1.0) } else { 0.0 };
        super::app::dispatch(
            self.ivars().kind.get(),
            h.scope,
            Action::Msg(name, crate::ui::Arg::Num(v)),
            self.screen_rect(h.rect),
        );
    }

    /// View rect to screen coordinates (bottom-left origin).
    pub fn screen_rect(&self, r: Rect) -> Rect {
        let in_window = self.convertRect_toView(ns_rect(r), None);
        let s = match self.window() {
            Some(w) => w.convertRectToScreen(in_window),
            None => in_window,
        };
        Rect::new(s.origin.x, s.origin.y, s.size.width, s.size.height)
    }
}

pub fn ns_rect(r: Rect) -> NSRect {
    NSRect::new(NSPoint::new(r.x, r.y), NSSize::new(r.w, r.h))
}

fn ns_color(c: Color) -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(c.r, c.g, c.b, c.a)
}

fn ns_weight(w: Weight) -> NSFontWeight {
    unsafe {
        match w {
            Weight::Light => NSFontWeightLight,
            Weight::Regular => NSFontWeightRegular,
            Weight::Medium => NSFontWeightMedium,
            Weight::Semibold => NSFontWeightSemibold,
            Weight::Bold => NSFontWeightBold,
        }
    }
}

// MARK: caches (main thread only; all bounded)

const SYMBOL_CACHE_LIMIT: usize = 512;
const ICON_CACHE_LIMIT: usize = 256;
const ICON_MISS_RETRY: Duration = Duration::from_secs(10);

type FontKey = (u64, Weight, Design);
type SymbolKey = (String, u64, Weight);
/// Decoded image keyed by its bytes' address; holding the `Arc` keeps that address unique.
/// Icon (or a miss) and when it was looked up.
type AppIcon = (Option<Retained<NSImage>>, Instant);
type DataImage = (Arc<Vec<u8>>, Option<Retained<NSImage>>);

thread_local! {
    static FONTS: RefCell<HashMap<FontKey, Retained<NSFont>>> = RefCell::new(HashMap::new());
    static SYMBOLS: RefCell<HashMap<SymbolKey, Option<Retained<NSImage>>>> = RefCell::new(HashMap::new());
    static DATA_IMAGES: RefCell<HashMap<usize, DataImage>> = RefCell::new(HashMap::new());
    static ICONS: RefCell<HashMap<String, AppIcon>> = RefCell::new(HashMap::new());
    static TEXT_SIZES: RefCell<HashMap<(String, FontKey, u64), Size>> = RefCell::new(HashMap::new());
}

const TEXT_CACHE_LIMIT: usize = 2048;

fn font(f: &Font) -> Retained<NSFont> {
    let key = (f.size.to_bits(), f.weight, f.design);
    FONTS.with(|c| {
        c.borrow_mut()
            .entry(key)
            .or_insert_with(|| {
                let w = ns_weight(f.weight);
                match f.design {
                    Design::Default => NSFont::systemFontOfSize_weight(f.size, w),
                    Design::Mono => NSFont::monospacedSystemFontOfSize_weight(f.size, w),
                    Design::MonoDigits => NSFont::monospacedDigitSystemFontOfSize_weight(f.size, w),
                    Design::Rounded => {
                        let base = NSFont::systemFontOfSize_weight(f.size, w);
                        base.fontDescriptor()
                            .fontDescriptorWithDesign(unsafe { NSFontDescriptorSystemDesignRounded })
                            .and_then(|d| NSFont::fontWithDescriptor_size(&d, f.size))
                            .unwrap_or(base)
                    }
                }
            })
            .clone()
    })
}

fn attributed(text: &str, f: &Font, color: Color, lines: u16, align: Align) -> Retained<NSAttributedString> {
    let para = NSMutableParagraphStyle::new();
    para.setLineBreakMode(if lines == 1 { NSLineBreakMode::ByTruncatingTail } else { NSLineBreakMode::ByWordWrapping });
    para.setAlignment(match align {
        Align::Start => NSTextAlignment::Left,
        Align::Center => NSTextAlignment::Center,
        Align::End => NSTextAlignment::Right,
    });
    let font = font(f);
    let color = ns_color(color);
    let keys: [&NSString; 3] =
        unsafe { [NSFontAttributeName, NSForegroundColorAttributeName, NSParagraphStyleAttributeName] };
    let values: [&AnyObject; 3] = [&font, &color, &para];
    let attrs = NSDictionary::from_slices(&keys, &values);
    unsafe {
        NSAttributedString::initWithString_attributes(
            NSAttributedString::alloc(),
            &NSString::from_str(text),
            Some(&attrs),
        )
    }
}

/// Monochrome, like SwiftUI's default for `foregroundStyle`: inner marks (the tick in
/// `checkmark.circle.fill`) stay cut out. [`draw_tinted`] colours it.
fn symbol_image(name: &str, size: f64, weight: Weight) -> Option<Retained<NSImage>> {
    let key = (name.to_owned(), size.to_bits(), weight);
    SYMBOLS.with(|c| {
        let mut c = c.borrow_mut();
        if let Some(img) = c.get(&key) {
            return img.clone();
        }
        if c.len() >= SYMBOL_CACHE_LIMIT {
            c.clear();
        }
        let img = NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(name), None)
            .and_then(|img| {
                let sized = NSImageSymbolConfiguration::configurationWithPointSize_weight(size, ns_weight(weight));
                img.imageWithSymbolConfiguration(&sized.configurationByApplyingConfiguration(
                    &NSImageSymbolConfiguration::configurationPreferringMonochrome(),
                ))
            });
        c.insert(key, img.clone());
        img
    })
}

fn draw_tinted(img: &NSImage, r: Rect, color: Color) {
    let Some(ctx) = NSGraphicsContext::currentContext() else { return };
    let cg = ctx.CGContext();
    save();
    unsafe { CGContext::begin_transparency_layer(Some(&cg), None) };
    draw_image(img, r, 0.0);
    ctx.setCompositingOperation(NSCompositingOperation::SourceAtop);
    ns_color(color).setFill();
    NSBezierPath::bezierPathWithRect(ns_rect(r)).fill();
    CGContext::end_transparency_layer(Some(&cg));
    restore();
}

fn data_image(bytes: &Arc<Vec<u8>>) -> Option<Retained<NSImage>> {
    let key = Arc::as_ptr(bytes) as usize;
    DATA_IMAGES.with(|c| {
        let mut c = c.borrow_mut();
        // Drop entries whose bytes no widget references any more.
        c.retain(|_, (arc, _)| Arc::strong_count(arc) > 1);
        c.entry(key)
            .or_insert_with(|| {
                let data = NSData::with_bytes(bytes);
                (bytes.clone(), NSImage::initWithData(NSImage::alloc(), &data))
            })
            .1
            .clone()
    })
}

fn bundle_icon(bundle_id: &str) -> Option<Retained<NSImage>> {
    let key = format!("bundle:{bundle_id}");
    ICONS.with(|c| {
        let mut c = c.borrow_mut();
        if let Some((img, at)) = c.get(&key) {
            if img.is_some() || at.elapsed() < ICON_MISS_RETRY {
                return img.clone();
            }
        }
        if c.len() >= ICON_CACHE_LIMIT {
            c.clear();
        }
        let ws = NSWorkspace::sharedWorkspace();
        let img = ws
            .URLForApplicationWithBundleIdentifier(&NSString::from_str(bundle_id))
            .and_then(|url| url.path())
            .map(|path| ws.iconForFile(&path));
        c.insert(key, (img.clone(), Instant::now()));
        img
    })
}

/// Keyed by modification time, so a script can rewrite the same file.
fn file_image(path: &str) -> Option<Retained<NSImage>> {
    let modified = std::fs::metadata(path).and_then(|m| m.modified()).ok()?;
    let key = format!("file:{path}@{modified:?}");
    ICONS.with(|c| {
        let mut c = c.borrow_mut();
        if let Some((img, _)) = c.get(&key) {
            return img.clone();
        }
        if c.len() >= ICON_CACHE_LIMIT {
            c.clear();
        }
        let img = NSImage::initWithContentsOfFile(NSImage::alloc(), &NSString::from_str(path));
        c.insert(key, (img.clone(), Instant::now()));
        img
    })
}

fn app_icon(name: &str) -> Option<Retained<NSImage>> {
    ICONS.with(|c| {
        let mut c = c.borrow_mut();
        if let Some((img, at)) = c.get(name) {
            // A miss is retried after a while: the app may have launched since.
            if img.is_some() || at.elapsed() < ICON_MISS_RETRY {
                return img.clone();
            }
        }
        if c.len() >= ICON_CACHE_LIMIT {
            c.clear();
        }
        let ws = NSWorkspace::sharedWorkspace();
        let img = ws
            .runningApplications()
            .iter()
            .find(|app| app.localizedName().is_some_and(|n| n.to_string() == name))
            .and_then(|app| app.bundleURL())
            .and_then(|url| url.path())
            .map(|path| ws.iconForFile(&path));
        c.insert(name.to_owned(), (img.clone(), Instant::now()));
        img
    })
}

// MARK: measurement

pub struct AppKitMeasure;

impl Measure for AppKitMeasure {
    fn text(&self, text: &str, font: &Font, wrap_w: Option<f64>) -> Size {
        let key =
            (text.to_owned(), (font.size.to_bits(), font.weight, font.design), wrap_w.map_or(u64::MAX, f64::to_bits));
        if let Some(s) = TEXT_SIZES.with(|c| c.borrow().get(&key).copied()) {
            return s;
        }
        let size = measure_text(text, font, wrap_w);
        TEXT_SIZES.with(|c| {
            let mut c = c.borrow_mut();
            if c.len() >= TEXT_CACHE_LIMIT {
                c.clear();
            }
            c.insert(key, size);
        });
        size
    }

    fn symbol(&self, name: &str, size: f64, weight: Weight) -> Size {
        symbol_image(name, size, weight).map_or(Size::default(), |img| {
            let s = img.size();
            Size::new(s.width, s.height)
        })
    }
}

fn measure_text(text: &str, font: &Font, wrap_w: Option<f64>) -> Size {
    let s = attributed(text, font, Color::WHITE, if wrap_w.is_some() { 0 } else { 1 }, Align::Start);
    let bound = NSSize::new(wrap_w.unwrap_or(f64::MAX), f64::MAX);
    let r = s.boundingRectWithSize_options_context(
        bound,
        NSStringDrawingOptions::UsesLineFragmentOrigin | NSStringDrawingOptions::UsesFontLeading,
        None,
    );
    Size::new(r.size.width.ceil(), r.size.height.ceil())
}

// MARK: drawing

fn path_for(shape: Shape, r: Rect) -> Retained<NSBezierPath> {
    let rect = ns_rect(r);
    match shape {
        Shape::Rect => NSBezierPath::bezierPathWithRect(rect),
        Shape::Rounded(radius) => NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(rect, radius, radius),
        Shape::RoundedSides { leading, trailing } => rounded_sides(r, leading, trailing),
        Shape::Capsule => {
            let radius = r.w.min(r.h) / 2.0;
            NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(rect, radius, radius)
        }
        Shape::Circle => NSBezierPath::bezierPathWithOvalInRect(rect),
    }
}

fn save() {
    NSGraphicsContext::saveGraphicsState_class();
}

fn restore() {
    NSGraphicsContext::restoreGraphicsState_class();
}

fn draw_scene_moving(scene: &Scene, moving: Option<(&Frames, f64)>, drawn: &mut Frames) {
    draw_scene_in(scene, None, moving, drawn);
}

/// Fades a removed group out. Inside a parent that is still there, it moves and clips with
/// the parent, so a vanishing title shrinks away inside its pill instead of floating over its neighbours.
fn draw_removed(gone: &transition::Removed, from: &Frames, drawn: &Frames, alpha: f64) {
    let scene = Scene { draws: gone.draws.clone(), ..Default::default() };
    let parent = gone.parent.as_deref().and_then(|k| Some((from.rect(k)?, drawn.rect(k)?)));
    save();
    if let Some((old, cur)) = parent {
        if let Some(ctx) = NSGraphicsContext::currentContext() {
            CGContext::translate_ctm(Some(&ctx.CGContext()), cur.x - old.x, cur.y - old.y);
        }
        NSBezierPath::bezierPathWithRect(ns_rect(Rect::new(old.x, old.y, cur.w, cur.h))).addClip();
    }
    with_opacity(alpha, || draw_scene_moving(&scene, None, &mut Frames::default()));
    restore();
}

/// `BARIK_DEBUG_FRAMES=1` logs how long each animation frame and each layout takes.
pub fn debug_frames() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("BARIK_DEBUG_FRAMES").is_some())
}

fn with_opacity(alpha: f64, f: impl FnOnce()) {
    let Some(ctx) = NSGraphicsContext::currentContext() else { return };
    let cg = ctx.CGContext();
    save();
    CGContext::set_alpha(Some(&cg), alpha);
    unsafe { CGContext::begin_transparency_layer(Some(&cg), None) };
    f();
    CGContext::end_transparency_layer(Some(&cg));
    restore();
}

/// A keyed group being drawn: its frame in the new layout and where it is drawn now.
struct GroupFrame {
    key: String,
    new: Rect,
    cur: Rect,
    faded_in: bool,
}

thread_local! {
    static GROUPS: RefCell<Vec<GroupFrame>> = const { RefCell::new(Vec::new()) };
}

fn begin_group(key: &str, rect: Rect, moving: Option<(&Frames, f64)>, drawn: &mut Frames) {
    save();
    let parent = GROUPS.with(|g| g.borrow().last().map(|f| (f.key.clone(), f.new, f.cur)));
    // Offset the parent already applies to everything inside it.
    let (px, py) = parent.as_ref().map_or((0.0, 0.0), |(_, n, c)| (c.x - n.x, c.y - n.y));
    let mut faded_in = false;
    let cur = match moving {
        None => Rect::new(rect.x + px, rect.y + py, rect.w, rect.h),
        Some((from, p)) => {
            let parent_ref = parent.as_ref().map(|(k, n, c)| (k.as_str(), *n, *c));
            match transition::current(key, rect, parent_ref, from, p) {
                Some(cur) => {
                    if let Some(ctx) = NSGraphicsContext::currentContext() {
                        let cg = ctx.CGContext();
                        CGContext::translate_ctm(Some(&cg), cur.x - rect.x - px, cur.y - rect.y - py);
                    }
                    // A growing group reveals its new content; one more point keeps strokes whole.
                    NSBezierPath::bezierPathWithRect(ns_rect(Rect::new(
                        rect.x - 1.0,
                        rect.y - 1.0,
                        cur.w + 2.0,
                        cur.h + 2.0,
                    )))
                    .addClip();
                    cur
                }
                None => {
                    if let Some(ctx) = NSGraphicsContext::currentContext() {
                        let cg = ctx.CGContext();
                        CGContext::set_alpha(Some(&cg), p);
                        unsafe { CGContext::begin_transparency_layer(Some(&cg), None) };
                        faded_in = true;
                    }
                    Rect::new(rect.x + px, rect.y + py, rect.w, rect.h)
                }
            }
        }
    };
    drawn.0.insert(key.to_owned(), (cur, parent.map(|(k, _, _)| k)));
    GROUPS.with(|g| g.borrow_mut().push(GroupFrame { key: key.to_owned(), new: rect, cur, faded_in }));
}

fn end_group() {
    let frame = GROUPS.with(|g| g.borrow_mut().pop());
    if frame.is_some_and(|f| f.faded_in) {
        if let Some(ctx) = NSGraphicsContext::currentContext() {
            CGContext::end_transparency_layer(Some(&ctx.CGContext()));
        }
    }
    restore();
}

/// A shape that fills its group (a pill's background) stretches with the group's animated size.
fn stretched(rect: Rect) -> Rect {
    GROUPS.with(|g| match g.borrow().last() {
        Some(f)
            if (f.new.x - rect.x).abs() < 0.5
                && (f.new.y - rect.y).abs() < 0.5
                && (f.new.w - rect.w).abs() < 0.5
                && (f.new.h - rect.h).abs() < 0.5 =>
        {
            Rect::new(rect.x, rect.y, f.cur.w, f.cur.h)
        }
        _ => rect,
    })
}

fn intersects(a: &Rect, b: &Rect) -> bool {
    a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h
}

thread_local! {
    /// The hover highlight of the scene being drawn: (draw index, rect, colour).
    static HOVER: Cell<Option<(usize, Rect, Color)>> = const { Cell::new(None) };
}

/// Draws the scene, skipping what lies outside `dirty`: animation frames redraw small areas.
fn draw_scene_in(scene: &Scene, dirty: Option<Rect>, moving: Option<(&Frames, f64)>, drawn: &mut Frames) {
    let outside = |r: &Rect| dirty.is_some_and(|d| !intersects(r, &d));
    let hover = HOVER.with(Cell::get);
    for (i, d) in scene.draws.iter().enumerate() {
        if let Some((_, rect, color)) = hover.filter(|(at, _, _)| *at == i) {
            ns_color(color).setFill();
            path_for(Shape::Rounded(10.0), rect).fill();
        }
        match d {
            Draw::Text { rect, .. }
            | Draw::Symbol { rect, .. }
            | Draw::Image { rect, .. }
            | Draw::Shape { rect, .. }
            | Draw::Chart { rect, .. }
            | Draw::Arc { rect, .. }
                if outside(rect) => {}
            Draw::Text { rect, text, font, color, lines, align } => {
                let s = attributed(text, font, *color, *lines, *align);
                let mut opts = NSStringDrawingOptions::UsesLineFragmentOrigin | NSStringDrawingOptions::UsesFontLeading;
                if *lines != 0 {
                    opts |= NSStringDrawingOptions::TruncatesLastVisibleLine;
                }
                s.drawWithRect_options_context(ns_rect(*rect), opts, None);
            }
            Draw::Symbol { rect, name, size, weight, color } => {
                if let Some(img) = symbol_image(name, *size, *weight) {
                    draw_tinted(&img, *rect, *color);
                }
            }
            Draw::Image { rect, src, radius } => {
                let img = match src {
                    ImageSrc::Bytes(b) => data_image(b),
                    ImageSrc::AppIcon(name) => app_icon(name),
                    ImageSrc::BundleIcon { bundle_id, app_name } => {
                        bundle_icon(bundle_id).or_else(|| app_name.as_deref().and_then(app_icon))
                    }
                    ImageSrc::File(path) => file_image(path),
                };
                if let Some(img) = img {
                    draw_image(&img, *rect, *radius);
                }
            }
            Draw::Shape { rect, shape, fill, stroke } => {
                let rect = &stretched(*rect);
                let path = path_for(*shape, *rect);
                if fill.a > 0.0 {
                    ns_color(*fill).setFill();
                    path.fill();
                }
                if let Some((c, w)) = stroke {
                    let inset = Rect::new(rect.x + w / 2.0, rect.y + w / 2.0, rect.w - w, rect.h - w);
                    let p = path_for(*shape, inset);
                    p.setLineWidth(*w);
                    ns_color(*c).setStroke();
                    p.stroke();
                }
            }
            Draw::Chart { rect, values, max, color, fill } => draw_chart(*rect, values, *max, *color, *fill),
            Draw::Arc { rect, line_width, start, sweep, color } => draw_arc(*rect, *line_width, *start, *sweep, *color),
            Draw::Clip(r) => {
                save();
                NSBezierPath::bezierPathWithRect(ns_rect(*r)).addClip();
            }
            Draw::Unclip => restore(),
            Draw::BeginEffect { rect, effect } => begin_effect(*rect, *effect),
            Draw::EndEffect => end_effect(),
            Draw::BeginGroup { key, rect } => begin_group(key, *rect, moving, drawn),
            Draw::EndGroup => end_group(),
        }
    }
}

fn rounded_sides(r: Rect, leading: f64, trailing: f64) -> Retained<NSBezierPath> {
    let limit = r.w.min(r.h) / 2.0;
    let (l, t) = (leading.min(limit), trailing.min(limit));
    let p = NSBezierPath::bezierPath();
    let pt = NSPoint::new;
    let (x0, y0, x1, y1) = (r.x, r.y, r.x + r.w, r.y + r.h);
    p.moveToPoint(pt(x0 + l, y0));
    p.appendBezierPathWithArcFromPoint_toPoint_radius(pt(x1, y0), pt(x1, y1), t);
    p.appendBezierPathWithArcFromPoint_toPoint_radius(pt(x1, y1), pt(x0, y1), t);
    p.appendBezierPathWithArcFromPoint_toPoint_radius(pt(x0, y1), pt(x0, y0), l);
    p.appendBezierPathWithArcFromPoint_toPoint_radius(pt(x0, y0), pt(x1, y0), l);
    p.closePath();
    p
}

// MARK: animation

fn animation_clock() -> f64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs_f64()
}

fn reduce_motion() -> bool {
    NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
}

fn begin_effect(r: Rect, effect: Effect) {
    save();
    let opacity = |cg: &CGContext, a: f64| {
        CGContext::set_alpha(Some(cg), a);
        unsafe { CGContext::begin_transparency_layer(Some(cg), None) };
        LAYER_STACK.with(|n| n.set((n.get() << 1) | 1));
    };
    let Some(ctx) = NSGraphicsContext::currentContext() else {
        LAYER_STACK.with(|n| n.set(n.get() << 1));
        return;
    };
    let cg: Retained<CGContext> = ctx.CGContext();
    let animation = match effect {
        Effect::Opacity(a) => return opacity(&cg, a),
        Effect::Animation(a) => a,
    };
    let t = animation_clock();
    let still = reduce_motion();
    match animation {
        Animation::Pulse if still => {}
        Animation::Pulse => return opacity(&cg, crate::ui::animation::pulse_opacity(t)),
        Animation::Blink => return opacity(&cg, if still { 0.4 } else { crate::ui::animation::blink_opacity(t) }),
        _ if still => {}
        Animation::Shake => CGContext::translate_ctm(Some(&cg), crate::ui::animation::shake_offset(t), 0.0),
        Animation::Spin => {
            let (cx, cy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
            CGContext::translate_ctm(Some(&cg), cx, cy);
            CGContext::rotate_ctm(Some(&cg), crate::ui::animation::spin_angle(t));
            CGContext::translate_ctm(Some(&cg), -cx, -cy);
        }
    }
    LAYER_STACK.with(|n| n.set(n.get() << 1));
}

fn end_effect() {
    // Low bit per nesting level: 1 when that level opened a transparency layer.
    let opened_layer = LAYER_STACK.with(|n| {
        let v = n.get();
        n.set(v >> 1);
        v & 1 == 1
    });
    if opened_layer {
        if let Some(ctx) = NSGraphicsContext::currentContext() {
            CGContext::end_transparency_layer(Some(&ctx.CGContext()));
        }
    }
    restore();
}

thread_local! {
    static LAYER_STACK: Cell<u64> = const { Cell::new(0) };
}

fn draw_image(img: &NSImage, r: Rect, radius: f64) {
    if radius > 0.0 {
        save();
        path_for(Shape::Rounded(radius), r).addClip();
    }
    unsafe {
        img.drawInRect_fromRect_operation_fraction_respectFlipped_hints(
            ns_rect(r),
            NSZeroRect,
            NSCompositingOperation::SourceOver,
            1.0,
            true,
            None,
        );
    }
    if radius > 0.0 {
        restore();
    }
}

/// Arc as a polyline at <=2 degree steps; computing points directly keeps it
/// independent of AppKit's flipped-coordinate angle conventions.
fn draw_arc(r: Rect, line_width: f64, start: f64, sweep: f64, color: Color) {
    let (cx, cy, radius) = (r.x + r.w / 2.0, r.y + r.h / 2.0, r.w.min(r.h) / 2.0);
    let steps = ((sweep * 180.0).ceil() as usize).max(1);
    let point = |turns: f64| {
        let a = std::f64::consts::TAU * turns - std::f64::consts::FRAC_PI_2;
        NSPoint::new(cx + radius * a.cos(), cy + radius * a.sin())
    };
    let path = NSBezierPath::bezierPath();
    path.moveToPoint(point(start));
    for i in 1..=steps {
        path.lineToPoint(point(start + sweep * i as f64 / steps as f64));
    }
    path.setLineWidth(line_width);
    path.setLineCapStyle(NSLineCapStyle::Round);
    path.setLineJoinStyle(NSLineJoinStyle::Round);
    ns_color(color).setStroke();
    path.stroke();
}

fn draw_chart(r: Rect, values: &[f64], max: f64, color: Color, fill: bool) {
    if values.len() < 2 || max <= 0.0 {
        return;
    }
    let step = r.w / (values.len() - 1) as f64;
    let point = |i: usize, v: f64| NSPoint::new(r.x + step * i as f64, r.y + r.h - (v / max).clamp(0.0, 1.0) * r.h);
    let line = NSBezierPath::bezierPath();
    line.moveToPoint(point(0, values[0]));
    for (i, v) in values.iter().enumerate().skip(1) {
        line.lineToPoint(point(i, *v));
    }
    if fill {
        let area = NSBezierPath::bezierPath();
        area.moveToPoint(NSPoint::new(r.x, r.y + r.h));
        for (i, v) in values.iter().enumerate() {
            area.lineToPoint(point(i, *v));
        }
        area.lineToPoint(NSPoint::new(r.x + r.w, r.y + r.h));
        area.closePath();
        ns_color(color.opacity(0.25)).setFill();
        area.fill();
    }
    line.setLineWidth(1.5);
    ns_color(color).setStroke();
    line.stroke();
}
