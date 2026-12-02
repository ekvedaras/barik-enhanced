//! Implicit layout animation between two scenes: keyed groups (`Node::Keyed`) move and
//! resize from where they were to where they are, new groups fade in, removed ones fade out.
//! Portable maths; the platform layer draws with it.

use super::{Draw, Rect, Scene};
use std::collections::HashMap;

pub const DURATION: f64 = 0.35;

/// Where each keyed group was drawn, with its parent group.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Frames(pub HashMap<String, (Rect, Option<String>)>);

impl Frames {
    pub fn of(scene: &Scene) -> Frames {
        let mut map = HashMap::new();
        let mut stack: Vec<String> = Vec::new();
        for d in &scene.draws {
            match d {
                Draw::BeginGroup { key, rect } => {
                    map.insert(key.clone(), (*rect, stack.last().cloned()));
                    stack.push(key.clone());
                }
                Draw::EndGroup => {
                    stack.pop();
                }
                _ => {}
            }
        }
        Frames(map)
    }

    pub fn rect(&self, key: &str) -> Option<Rect> {
        self.0.get(key).map(|(r, _)| *r)
    }
}

/// Whether going from `old` to `new` moves, adds or removes any keyed group.
pub fn changes(old: &Frames, new: &Frames) -> bool {
    old.0.len() != new.0.len() || new.0.iter().any(|(k, (r, _))| old.rect(k).is_none_or(|o| !close(&o, r)))
}

fn close(a: &Rect, b: &Rect) -> bool {
    (a.x - b.x).abs() < 0.25 && (a.y - b.y).abs() < 0.25 && (a.w - b.w).abs() < 0.25 && (a.h - b.h).abs() < 0.25
}

/// SwiftUI `.smooth`: fast start, gentle stop.
pub fn ease(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

fn lerp(a: f64, b: f64, p: f64) -> f64 {
    a + (b - a) * p
}

/// A group gone from the new scene, faded out where it was (inside its parent, when the
/// parent is still there).
#[derive(Clone, Debug, PartialEq)]
pub struct Removed {
    pub parent: Option<String>,
    pub draws: Vec<Draw>,
}

/// Groups gone from `new`, only the outermost of each removed subtree.
pub fn removed_groups(old: &Scene, new: &Frames) -> Vec<Removed> {
    let mut out: Vec<Removed> = Vec::new();
    let mut stack: Vec<String> = Vec::new();
    let mut depth_in_removed = 0usize;
    for d in &old.draws {
        match d {
            Draw::BeginGroup { key, .. } if depth_in_removed == 0 && !new.0.contains_key(key) => {
                depth_in_removed = 1;
                out.push(Removed { parent: stack.last().cloned(), draws: vec![d.clone()] });
                stack.push(key.clone());
            }
            Draw::BeginGroup { key, .. } => {
                if depth_in_removed > 0 {
                    depth_in_removed += 1;
                    out.last_mut().expect("open removal").draws.push(d.clone());
                }
                stack.push(key.clone());
            }
            Draw::EndGroup => {
                stack.pop();
                if depth_in_removed > 0 {
                    depth_in_removed -= 1;
                    out.last_mut().expect("open removal").draws.push(d.clone());
                }
            }
            _ if depth_in_removed > 0 => out.last_mut().expect("open removal").draws.push(d.clone()),
            _ => {}
        }
    }
    out
}

/// A group's frame during the transition at eased progress `p`, in absolute coordinates.
/// `parent` is the enclosing group's (new frame, current frame). A group moves with its
/// parent and, inside it, from its old offset to its new one. `None`: the group is new.
pub fn current(key: &str, new_rect: Rect, parent: Option<(&str, Rect, Rect)>, from: &Frames, p: f64) -> Option<Rect> {
    let (old_rect, old_parent) = from.0.get(key)?;
    let (old_origin, new_origin, cur_origin) = match (parent, old_parent) {
        (Some((pk, pn, pc)), Some(op)) if op == pk => {
            let po = from.rect(pk).unwrap_or(pn);
            ((po.x, po.y), (pn.x, pn.y), (pc.x, pc.y))
        }
        _ => ((0.0, 0.0), (0.0, 0.0), (0.0, 0.0)),
    };
    let rel_x = lerp(old_rect.x - old_origin.0, new_rect.x - new_origin.0, p);
    let rel_y = lerp(old_rect.y - old_origin.1, new_rect.y - new_origin.1, p);
    Some(Rect::new(
        cur_origin.0 + rel_x,
        cur_origin.1 + rel_y,
        lerp(old_rect.w, new_rect.w, p),
        lerp(old_rect.h, new_rect.h, p),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::*;

    fn scene(node: &Node) -> Scene {
        render(
            node,
            &crate::ui::tests::FakeMeasure,
            Size::new(400.0, 20.0),
            &ScrollOffsets::new(),
            crate::theme::Color::WHITE,
        )
    }

    fn row(titles: &[&str]) -> Node {
        hstack(0.0, titles.iter().map(|t| text(*t).keyed(*t)).collect())
    }

    #[test]
    fn frames_record_parents() {
        let s = scene(&hstack(0.0, vec![text("ab").keyed("inner")]).keyed("outer"));
        let f = Frames::of(&s);
        assert_eq!(f.0["inner"].1.as_deref(), Some("outer"));
        assert_eq!(f.0["outer"].1, None);
    }

    #[test]
    fn a_group_slides_from_its_old_place() {
        let old = Frames::of(&scene(&row(&["a", "bb"])));
        let new_s = scene(&row(&["bb"]));
        let new_rect = Frames::of(&new_s).rect("bb").unwrap();
        assert_eq!(current("bb", new_rect, None, &old, 0.0).unwrap().x, 7.0);
        assert_eq!(current("bb", new_rect, None, &old, 0.5).unwrap().x, 3.5);
        assert_eq!(current("bb", new_rect, None, &old, 1.0).unwrap().x, 0.0);
        assert_eq!(current("new", new_rect, None, &old, 0.5), None);
    }

    #[test]
    fn a_child_moves_with_its_parent() {
        let old = Frames::of(&scene(&hstack(0.0, vec![text("x").keyed("child")]).keyed("parent")));
        // The parent is drawn 10pt right of its new place, the child keeps its offset.
        let cur = current(
            "child",
            Rect::new(0.0, 0.0, 7.0, 15.6),
            Some(("parent", Rect::new(0.0, 0.0, 7.0, 15.6), Rect::new(10.0, 0.0, 7.0, 15.6))),
            &old,
            0.3,
        )
        .unwrap();
        assert_eq!(cur.x, 10.0);
    }

    #[test]
    fn removed_groups_keep_their_draws() {
        let old = scene(&row(&["a", "bb"]));
        let new = Frames::of(&scene(&row(&["bb"])));
        let gone = removed_groups(&old, &new);
        assert_eq!(gone.len(), 1);
        assert_eq!(gone[0].parent, None);
        assert!(matches!(&gone[0].draws[0], Draw::BeginGroup { key, .. } if key == "a"));
        assert!(gone[0].draws.iter().any(|d| matches!(d, Draw::Text { text, .. } if text == "a")));
        assert!(!gone[0].draws.iter().any(|d| matches!(d, Draw::Text { text, .. } if text == "bb")));
        let nested_old = scene(&hstack(0.0, vec![text("t").keyed("title"), text("i").keyed("icon")]).keyed("pill"));
        let nested_new = Frames::of(&scene(&hstack(0.0, vec![text("i").keyed("icon")]).keyed("pill")));
        assert_eq!(removed_groups(&nested_old, &nested_new)[0].parent.as_deref(), Some("pill"));
        assert!(changes(&Frames::of(&old), &new));
        assert!(!changes(&new, &new));
    }

    #[test]
    fn ease_starts_fast_and_lands_on_one() {
        assert_eq!(ease(0.0), 0.0);
        assert_eq!(ease(1.0), 1.0);
        assert!(ease(0.5) > 0.8);
    }
}
