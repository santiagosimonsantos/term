use crate::geom::{Rect, Size};

/// A place where one component instance lives; `term-app` maps it to the instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SlotId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    /// Children side by side, left to right.
    Horizontal,
    /// Children stacked, top to bottom.
    Vertical,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Slot(SlotId),
    /// Weights are relative; they need not add up to 1.
    Split {
        axis: Axis,
        children: Vec<(f32, Node)>,
    },
    /// Tabs: only `active` gets an area, below the optional header (the tab strip).
    Stack {
        active: usize,
        children: Vec<Node>,
        header: Option<Header>,
    },
}

/// Band of `size` pixels on top of a `Stack` for the component that draws its tabs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Header {
    pub slot: SlotId,
    pub size: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZoneSide {
    Left,
    Right,
    Top,
    Bottom,
}

/// Fixed band at a window edge (`sidebar`, `statusbar`), `size` pixels thick.
#[derive(Clone, Debug, PartialEq)]
pub struct Zone {
    pub name: String,
    pub side: ZoneSide,
    pub size: f32,
    pub visible: bool,
    pub node: Node,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum OverlayArea {
    Full,
    Centered(Size),
}

/// Full-screen or floating layer above everything, closed with `esc`.
#[derive(Clone, Debug, PartialEq)]
pub struct Overlay {
    pub name: String,
    pub area: OverlayArea,
    pub node: Node,
}

/// Zones carve the window in order (so the first zone spans the full edge),
/// `center` takes what is left, and the overlay is drawn last, on top.
#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub zones: Vec<Zone>,
    pub center: Node,
    pub overlay: Option<Overlay>,
}

impl Layout {
    pub fn new(center: Node) -> Layout {
        Layout {
            zones: Vec::new(),
            center,
            overlay: None,
        }
    }

    /// Visible slots with their areas, in paint order (back to front).
    pub fn compute(&self, window: Rect) -> Vec<(SlotId, Rect)> {
        let mut out = Vec::new();
        let mut rest = window;
        for z in self.zones.iter().filter(|z| z.visible) {
            let s = z.size.min(match z.side {
                ZoneSide::Left | ZoneSide::Right => rest.w,
                ZoneSide::Top | ZoneSide::Bottom => rest.h,
            });
            let area = match z.side {
                ZoneSide::Left => {
                    rest.x += s;
                    rest.w -= s;
                    Rect::new(rest.x - s, rest.y, s, rest.h)
                }
                ZoneSide::Right => {
                    rest.w -= s;
                    Rect::new(rest.x + rest.w, rest.y, s, rest.h)
                }
                ZoneSide::Top => {
                    rest.y += s;
                    rest.h -= s;
                    Rect::new(rest.x, rest.y - s, rest.w, s)
                }
                ZoneSide::Bottom => {
                    rest.h -= s;
                    Rect::new(rest.x, rest.y + rest.h, rest.w, s)
                }
            };
            place(&z.node, area, &mut out);
        }
        place(&self.center, rest, &mut out);
        if let Some(o) = &self.overlay {
            let area = match o.area {
                OverlayArea::Full => window,
                OverlayArea::Centered(size) => window.centered(size),
            };
            place(&o.node, area, &mut out);
        }
        out
    }

    /// Topmost slot under `p`: the overlay wins over zones and center.
    pub fn hit(&self, window: Rect, p: crate::geom::Point) -> Option<(SlotId, Rect)> {
        self.compute(window)
            .into_iter()
            .rev()
            .find(|(_, r)| r.contains(p))
    }

    /// Shows or hides the zone called `name`; `None` if there is no such zone.
    pub fn toggle(&mut self, name: &str) -> Option<bool> {
        let z = self.zones.iter_mut().find(|z| z.name == name)?;
        z.visible = !z.visible;
        Some(z.visible)
    }

    pub fn open_overlay(&mut self, o: Overlay) -> Option<Overlay> {
        self.overlay.replace(o)
    }

    pub fn close_overlay(&mut self) -> Option<Overlay> {
        self.overlay.take()
    }
}

fn place(node: &Node, area: Rect, out: &mut Vec<(SlotId, Rect)>) {
    match node {
        Node::Slot(id) => out.push((*id, area)),
        Node::Stack {
            active,
            children,
            header,
        } => {
            let mut body = area;
            if let Some(h) = header {
                let s = h.size.min(area.h);
                out.push((h.slot, Rect::new(area.x, area.y, area.w, s)));
                body.y += s;
                body.h -= s;
            }
            if let Some(c) = children.get(*active) {
                place(c, body, out);
            }
        }
        Node::Split { axis, children } => {
            let total: f32 = children.iter().map(|(w, _)| w.max(0.0)).sum();
            if total <= 0.0 {
                return;
            }
            let len = match axis {
                Axis::Horizontal => area.w,
                Axis::Vertical => area.h,
            };
            let mut at = 0.0;
            let mut acc = 0.0;
            for (i, (w, c)) in children.iter().enumerate() {
                acc += w.max(0.0);
                // whole pixels, last child absorbs rounding
                let end = if i + 1 == children.len() {
                    len
                } else {
                    (len * acc / total).round()
                };
                let r = match axis {
                    Axis::Horizontal => Rect::new(area.x + at, area.y, end - at, area.h),
                    Axis::Vertical => Rect::new(area.x, area.y + at, area.w, end - at),
                };
                place(c, r, out);
                at = end;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::Point;

    const W: Rect = Rect::new(0.0, 0.0, 1000.0, 600.0);

    fn layout() -> Layout {
        let mut l = Layout::new(Node::Split {
            axis: Axis::Horizontal,
            children: vec![(1.0, Node::Slot(SlotId(1))), (2.0, Node::Slot(SlotId(2)))],
        });
        l.zones.push(Zone {
            name: "statusbar".into(),
            side: ZoneSide::Bottom,
            size: 24.0,
            visible: true,
            node: Node::Slot(SlotId(10)),
        });
        l.zones.push(Zone {
            name: "sidebar".into(),
            side: ZoneSide::Left,
            size: 260.0,
            visible: true,
            node: Node::Slot(SlotId(11)),
        });
        l
    }

    fn area(v: &[(SlotId, Rect)], id: u64) -> Rect {
        v.iter().find(|(s, _)| s.0 == id).unwrap().1
    }

    #[test]
    fn zones_carve_in_order_and_center_splits_by_weight() {
        let v = layout().compute(W);
        assert_eq!(area(&v, 10), Rect::new(0.0, 576.0, 1000.0, 24.0));
        assert_eq!(area(&v, 11), Rect::new(0.0, 0.0, 260.0, 576.0));
        assert_eq!(area(&v, 1), Rect::new(260.0, 0.0, 247.0, 576.0));
        assert_eq!(area(&v, 2), Rect::new(507.0, 0.0, 493.0, 576.0));
    }

    #[test]
    fn toggle_hides_zone_and_center_grows() {
        let mut l = layout();
        assert_eq!(l.toggle("sidebar"), Some(false));
        assert_eq!(l.toggle("nope"), None);
        let v = l.compute(W);
        assert!(v.iter().all(|(s, _)| s.0 != 11));
        assert_eq!(area(&v, 1).x, 0.0);
    }

    #[test]
    fn stack_shows_only_active() {
        let l = Layout::new(Node::Stack {
            active: 1,
            children: vec![Node::Slot(SlotId(1)), Node::Slot(SlotId(2))],
            header: None,
        });
        assert_eq!(l.compute(W), vec![(SlotId(2), W)]);
    }

    #[test]
    fn each_split_side_gets_its_own_tab_header() {
        let stack = |h, a| Node::Stack {
            active: 0,
            children: vec![Node::Slot(SlotId(a))],
            header: Some(Header {
                slot: SlotId(h),
                size: 28.0,
            }),
        };
        let l = Layout::new(Node::Split {
            axis: Axis::Horizontal,
            children: vec![(1.0, stack(10, 1)), (1.0, stack(20, 2))],
        });
        let v = l.compute(W);
        assert_eq!(area(&v, 10), Rect::new(0.0, 0.0, 500.0, 28.0));
        assert_eq!(area(&v, 1), Rect::new(0.0, 28.0, 500.0, 572.0));
        assert_eq!(area(&v, 20), Rect::new(500.0, 0.0, 500.0, 28.0));
        assert_eq!(area(&v, 2), Rect::new(500.0, 28.0, 500.0, 572.0));
    }

    #[test]
    fn overlay_is_on_top_for_hits_and_closes() {
        let mut l = layout();
        l.open_overlay(Overlay {
            name: "usage".into(),
            area: OverlayArea::Centered(Size::new(400.0, 200.0)),
            node: Node::Slot(SlotId(99)),
        });
        let p = Point::new(600.0, 300.0);
        assert_eq!(l.hit(W, p).unwrap().0, SlotId(99));
        assert_eq!(l.hit(W, Point::new(5.0, 5.0)).unwrap().0, SlotId(11));
        l.close_overlay();
        assert_eq!(l.hit(W, p).unwrap().0, SlotId(2));
    }
}
