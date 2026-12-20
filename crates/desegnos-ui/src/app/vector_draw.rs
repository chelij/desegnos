use super::*;
use desegnos_core::{ElementKind, ElementPatch, PathNode, Rect, VectorPath, empty_element};
use gpui::{Modifiers, PathBuilder, Pixels, Point, point, px};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NodeDragTarget {
    Anchor(usize),
    InHandle(usize),
    OutHandle(usize),
    ConvertAnchor { index: usize, dragged: bool },
}

#[derive(Clone, Debug)]
pub(super) enum VectorEditMode {
    /// Drawing a new custom vector shape (Pen tool).
    DrawPen {
        page_id: Option<Uuid>,
        size_id: Option<Uuid>,
        boundary_origin: (f64, f64),
        nodes: Vec<PathNode>,
        dragging_handle: bool,
        /// True when the user pressed on node 0 to close (allows pulling closing Bézier handles).
        closing_drag: bool,
        cursor: Option<(f64, f64)>,
        shift_held: bool,
    },
    /// Drawing a closed clip outline onto a selected element (`Insert → Shape → Clip Shape`).
    DrawClip {
        page_id: Uuid,
        size_id: Uuid,
        element_id: Uuid,
        element_rect: Rect,
        nodes: Vec<PathNode>,
        dragging_handle: bool,
        closing_drag: bool,
        cursor: Option<(f64, f64)>,
        shift_held: bool,
    },
    /// Editing points and Bézier handles of an existing `ElementKind::Path` or `ElementStyle.clip_path`.
    EditNodes {
        project_id: Uuid,
        synced_revision: u64,
        synced_history_pos: usize,
        page_id: Uuid,
        size_id: Uuid,
        element_id: Uuid,
        is_clip: bool,
        element_rect: Rect,
        parent_origin: (f64, f64),
        rotation: f64,
        flip_x: bool,
        flip_y: bool,
        nodes: Vec<PathNode>,
        closed: bool,
        selected_node: Option<usize>,
        active_drag: Option<NodeDragTarget>,
        /// Anchor starting position for Shift-constrained drag.
        drag_origin: Option<(f64, f64)>,
        /// Hovered point on a segment `(seg_index, t, world_xy)` for click-to-insert.
        hover_segment: Option<(usize, f64, [f64; 2])>,
        dirty: bool,
    },
}

const CLOSE_SNAP_PX: f64 = 12.0;
const HANDLE_HIT_PX: f64 = 9.0;
const SEGMENT_HIT_PX: f64 = 8.0;
const DRAG_HANDLE_THRESHOLD_PX: f64 = 3.0;

fn lerp2(a: [f64; 2], b: [f64; 2], t: f64) -> [f64; 2] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

fn cubic_point(a: [f64; 2], c1: [f64; 2], c2: [f64; 2], b: [f64; 2], t: f64) -> [f64; 2] {
    let mt = 1.0 - t;
    let x = mt * mt * mt * a[0]
        + 3.0 * mt * mt * t * c1[0]
        + 3.0 * mt * t * t * c2[0]
        + t * t * t * b[0];
    let y = mt * mt * mt * a[1]
        + 3.0 * mt * mt * t * c1[1]
        + 3.0 * mt * t * t * c2[1]
        + t * t * t * b[1];
    [x, y]
}

/// Constrains `pt` to the nearest 45° angle from `origin` while preserving distance.
fn constrain_angle_45(origin: (f64, f64), pt: (f64, f64)) -> (f64, f64) {
    let dx = pt.0 - origin.0;
    let dy = pt.1 - origin.1;
    let dist = dx.hypot(dy);
    if dist < 1e-6 {
        return pt;
    }
    let step = std::f64::consts::FRAC_PI_4;
    let snapped = (dy.atan2(dx) / step).round() * step;
    (origin.0 + dist * snapped.cos(), origin.1 + dist * snapped.sin())
}

/// Inserts a new point on segment `seg_idx` at parameter `t` using exact De Casteljau subdivision.
fn insert_point_on_segment(nodes: &mut Vec<PathNode>, closed: bool, seg_idx: usize, t: f64) -> Option<usize> {
    if nodes.len() < 2 || nodes.len() >= 512 {
        return None;
    }
    let next_idx = if seg_idx + 1 < nodes.len() {
        seg_idx + 1
    } else if closed {
        0
    } else {
        return None;
    };
    let a = nodes[seg_idx];
    let b = nodes[next_idx];
    let t = t.clamp(0.01, 0.99);
    let insert_at = seg_idx + 1;

    if a.out_handle.is_none() && b.in_handle.is_none() {
        let mid = lerp2([a.x, a.y], [b.x, b.y], t);
        nodes.insert(insert_at, PathNode::corner(mid[0], mid[1]));
        return Some(insert_at);
    }

    let c1 = a.out_handle.unwrap_or([a.x, a.y]);
    let c2 = b.in_handle.unwrap_or([b.x, b.y]);
    let p01 = lerp2([a.x, a.y], c1, t);
    let p12 = lerp2(c1, c2, t);
    let p23 = lerp2(c2, [b.x, b.y], t);
    let p012 = lerp2(p01, p12, t);
    let p123 = lerp2(p12, p23, t);
    let mid = lerp2(p012, p123, t);

    const ZERO_HANDLE_EPS: f64 = 1e-4;
    let non_zero_handle = |anchor: [f64; 2], handle: [f64; 2]| {
        ((handle[0] - anchor[0]).hypot(handle[1] - anchor[1]) > ZERO_HANDLE_EPS).then_some(handle)
    };

    nodes[seg_idx].out_handle = a
        .out_handle
        .and_then(|_| non_zero_handle([a.x, a.y], p01));
    nodes[next_idx].in_handle = b
        .in_handle
        .and_then(|_| non_zero_handle([b.x, b.y], p23));
    nodes.insert(
        insert_at,
        PathNode {
            x: mid[0],
            y: mid[1],
            in_handle: non_zero_handle(mid, p012),
            out_handle: non_zero_handle(mid, p123),
        },
    );
    Some(insert_at)
}

/// Hit-tests anchors and visible (non-coincident) Bézier handles in `EditNodes`,
/// preferring whichever hit target is closest to the pointer so a collapsed or
/// zero-length handle can never steal a click from its own anchor.
fn hit_test_edit_nodes(
    nodes: &[PathNode],
    raw_world: (f64, f64),
    zoom: f64,
) -> Option<NodeDragTarget> {
    const MIN_HANDLE_OFFSET_PX: f64 = 2.0;
    let mut best: Option<(f64, NodeDragTarget)> = None;
    let mut consider = |dist: f64, target: NodeDragTarget| {
        if dist <= HANDLE_HIT_PX && best.is_none_or(|(b, _)| dist < b) {
            best = Some((dist, target));
        }
    };
    for (i, n) in nodes.iter().enumerate() {
        consider(
            screen_dist(raw_world, (n.x, n.y), zoom),
            NodeDragTarget::Anchor(i),
        );
        if let Some(h) = n.out_handle
            && screen_dist((n.x, n.y), (h[0], h[1]), zoom) >= MIN_HANDLE_OFFSET_PX
        {
            consider(
                screen_dist(raw_world, (h[0], h[1]), zoom),
                NodeDragTarget::OutHandle(i),
            );
        }
        if let Some(h) = n.in_handle
            && screen_dist((n.x, n.y), (h[0], h[1]), zoom) >= MIN_HANDLE_OFFSET_PX
        {
            consider(
                screen_dist(raw_world, (h[0], h[1]), zoom),
                NodeDragTarget::InHandle(i),
            );
        }
    }
    best.map(|(_, target)| target)
}

/// Converts a sharp corner into a smooth Bézier node (or a curved node back into a sharp corner).
fn toggle_node_smooth(nodes: &mut [PathNode], idx: usize, closed: bool) {
    let len = nodes.len();
    if idx >= len || len < 2 {
        return;
    }
    if nodes[idx].in_handle.is_some() || nodes[idx].out_handle.is_some() {
        nodes[idx].in_handle = None;
        nodes[idx].out_handle = None;
        return;
    }
    let prev = if idx > 0 {
        Some(nodes[idx - 1])
    } else if closed {
        Some(nodes[len - 1])
    } else {
        None
    };
    let next = if idx + 1 < len {
        Some(nodes[idx + 1])
    } else if closed {
        Some(nodes[0])
    } else {
        None
    };
    let cur = nodes[idx];
    match (prev, next) {
        (Some(p), Some(n)) => {
            let tx = (n.x - p.x) * 0.2;
            let ty = (n.y - p.y) * 0.2;
            nodes[idx].in_handle = Some([cur.x - tx, cur.y - ty]);
            nodes[idx].out_handle = Some([cur.x + tx, cur.y + ty]);
        }
        (None, Some(n)) => {
            nodes[idx].out_handle = Some([cur.x + (n.x - cur.x) * 0.25, cur.y + (n.y - cur.y) * 0.25]);
        }
        (Some(p), None) => {
            nodes[idx].in_handle = Some([cur.x + (p.x - cur.x) * 0.25, cur.y + (p.y - cur.y) * 0.25]);
        }
        (None, None) => {}
    }
}

/// Finds the closest point on any path segment within `SEGMENT_HIT_PX` screen pixels.
fn closest_point_on_path(
    nodes: &[PathNode],
    closed: bool,
    target: (f64, f64),
    zoom: f64,
) -> Option<(usize, f64, [f64; 2])> {
    if nodes.len() < 2 {
        return None;
    }
    let seg_count = if closed { nodes.len() } else { nodes.len() - 1 };
    let mut best: Option<(f64, usize, f64, [f64; 2])> = None;

    for i in 0..seg_count {
        let a = nodes[i];
        let b = nodes[(i + 1) % nodes.len()];
        if a.out_handle.is_none() && b.in_handle.is_none() {
            let dx = b.x - a.x;
            let dy = b.y - a.y;
            let len_sq = dx * dx + dy * dy;
            if len_sq < 1e-6 {
                continue;
            }
            let t = (((target.0 - a.x) * dx + (target.1 - a.y) * dy) / len_sq).clamp(0.05, 0.95);
            let pt = [a.x + dx * t, a.y + dy * t];
            let dist = screen_dist(target, (pt[0], pt[1]), zoom);
            if dist <= SEGMENT_HIT_PX && best.is_none_or(|b| dist < b.0) {
                best = Some((dist, i, t, pt));
            }
        } else {
            let c1 = a.out_handle.unwrap_or([a.x, a.y]);
            let c2 = b.in_handle.unwrap_or([b.x, b.y]);
            for step in 1..24 {
                let t = f64::from(step) / 24.0;
                let pt = cubic_point([a.x, a.y], c1, c2, [b.x, b.y], t);
                let dist = screen_dist(target, (pt[0], pt[1]), zoom);
                if dist <= SEGMENT_HIT_PX && best.is_none_or(|b| dist < b.0) {
                    best = Some((dist, i, t, pt));
                }
            }
        }
    }
    best.map(|(_, seg, t, pt)| (seg, t, pt))
}

fn append_path_segments(
    builder: &mut PathBuilder,
    nodes: &[PathNode],
    closed: bool,
    to_screen: &impl Fn(f64, f64) -> Point<Pixels>,
) {
    if nodes.is_empty() {
        return;
    }
    let first = nodes[0];
    builder.move_to(to_screen(first.x, first.y));
    let seg_count = if closed {
        nodes.len()
    } else {
        nodes.len().saturating_sub(1)
    };
    for i in 0..seg_count {
        let a = nodes[i];
        let b = nodes[(i + 1) % nodes.len()];
        if a.out_handle.is_some() || b.in_handle.is_some() {
            let c1 = a.out_handle.unwrap_or([a.x, a.y]);
            let c2 = b.in_handle.unwrap_or([b.x, b.y]);
            for step in 1..=16 {
                let t = f64::from(step) / 16.0;
                let p = cubic_point([a.x, a.y], c1, c2, [b.x, b.y], t);
                builder.line_to(to_screen(p[0], p[1]));
            }
        } else {
            builder.line_to(to_screen(b.x, b.y));
        }
    }
    if closed {
        builder.close();
    }
}

fn screen_dist(a: (f64, f64), b: (f64, f64), zoom: f64) -> f64 {
    ((a.0 - b.0).hypot(a.1 - b.1)) * zoom
}

fn find_element_world_rect(
    elements: &[Element],
    target_id: Uuid,
    parent_origin: (f64, f64),
) -> Option<(&Element, Rect, (f64, f64))> {
    for el in elements {
        let world_rect = Rect {
            x: parent_origin.0 + el.rect.x,
            y: parent_origin.1 + el.rect.y,
            width: el.rect.width,
            height: el.rect.height,
        };
        if el.id == target_id {
            return Some((el, world_rect, parent_origin));
        }
        if let Some(found) =
            find_element_world_rect(&el.children, target_id, (world_rect.x, world_rect.y))
        {
            return Some(found);
        }
    }
    None
}

fn transform_point_to_visual(
    pt: (f64, f64),
    center: (f64, f64),
    rotation: f64,
    flip_x: bool,
    flip_y: bool,
) -> (f64, f64) {
    let fx = if flip_x { 2.0 * center.0 - pt.0 } else { pt.0 };
    let fy = if flip_y { 2.0 * center.1 - pt.1 } else { pt.1 };
    super::selection_items::rotate_point_deg((fx, fy), center, rotation)
}

fn transform_point_from_visual(
    pt: (f64, f64),
    center: (f64, f64),
    rotation: f64,
    flip_x: bool,
    flip_y: bool,
) -> (f64, f64) {
    let (ux, uy) = super::selection_items::rotate_point_deg(pt, center, -rotation);
    let fx = if flip_x { 2.0 * center.0 - ux } else { ux };
    let fy = if flip_y { 2.0 * center.1 - uy } else { uy };
    (fx, fy)
}

fn transform_nodes_to_visual(
    nodes: Vec<PathNode>,
    rect: Rect,
    rotation: f64,
    flip_x: bool,
    flip_y: bool,
) -> Vec<PathNode> {
    if rotation.abs() < 1e-4 && !flip_x && !flip_y {
        return nodes;
    }
    let center = (rect.x + rect.width * 0.5, rect.y + rect.height * 0.5);
    nodes
        .into_iter()
        .map(|n| {
            let (x, y) = transform_point_to_visual((n.x, n.y), center, rotation, flip_x, flip_y);
            let in_handle = n.in_handle.map(|h| {
                let (hx, hy) =
                    transform_point_to_visual((h[0], h[1]), center, rotation, flip_x, flip_y);
                [hx, hy]
            });
            let out_handle = n.out_handle.map(|h| {
                let (hx, hy) =
                    transform_point_to_visual((h[0], h[1]), center, rotation, flip_x, flip_y);
                [hx, hy]
            });
            PathNode {
                x,
                y,
                in_handle,
                out_handle,
            }
        })
        .collect()
}

fn transform_nodes_from_visual(
    nodes: &[PathNode],
    rect: Rect,
    rotation: f64,
    flip_x: bool,
    flip_y: bool,
) -> Vec<PathNode> {
    if rotation.abs() < 1e-4 && !flip_x && !flip_y {
        return nodes.to_vec();
    }
    let center = (rect.x + rect.width * 0.5, rect.y + rect.height * 0.5);
    nodes
        .iter()
        .map(|n| {
            let (x, y) = transform_point_from_visual((n.x, n.y), center, rotation, flip_x, flip_y);
            let in_handle = n.in_handle.map(|h| {
                let (hx, hy) =
                    transform_point_from_visual((h[0], h[1]), center, rotation, flip_x, flip_y);
                [hx, hy]
            });
            let out_handle = n.out_handle.map(|h| {
                let (hx, hy) =
                    transform_point_from_visual((h[0], h[1]), center, rotation, flip_x, flip_y);
                [hx, hy]
            });
            PathNode {
                x,
                y,
                in_handle,
                out_handle,
            }
        })
        .collect()
}

fn sync_edit_nodes_from_project(
    project: &Project,
    history_pos: usize,
    mode: &mut Option<VectorEditMode>,
) {
    let cur_project_id = project.id;
    let cur_revision = project.revision;
    let Some(VectorEditMode::EditNodes {
        project_id,
        synced_revision,
        synced_history_pos,
        page_id,
        size_id,
        element_id,
        is_clip,
        element_rect,
        parent_origin,
        rotation,
        flip_x,
        flip_y,
        nodes,
        closed,
        selected_node,
        active_drag,
        hover_segment,
        dirty,
        ..
    }) = mode.as_mut()
    else {
        return;
    };
    if active_drag.is_some() || *dirty {
        return;
    }
    if *project_id != cur_project_id {
        *mode = None;
        return;
    }
    if *synced_revision == cur_revision && *synced_history_pos == history_pos {
        return;
    }
    let refreshed = project
        .page(*page_id)
        .ok()
        .and_then(|page| page.size(*size_id))
        .and_then(|size| find_element_world_rect(&size.elements, *element_id, (size.x, size.y)))
        .and_then(|(el, world_rect, p_origin)| {
            let (vp, is_closed) = if *is_clip {
                (el.style.clip_path.clone()?, true)
            } else {
                match &el.kind {
                    ElementKind::Path { path } => (path.clone(), path.closed),
                    _ => return None,
                }
            };
            let rot = el.rotation;
            let fx = el.style.flip_x;
            let fy = el.style.flip_y;
            let visual_nodes =
                transform_nodes_to_visual(vp.to_world_nodes(world_rect), world_rect, rot, fx, fy);
            Some((visual_nodes, world_rect, p_origin, is_closed, rot, fx, fy))
        });
    let Some((fresh_nodes, fresh_rect, fresh_origin, fresh_closed, rot, fx, fy)) = refreshed else {
        *mode = None;
        return;
    };
    *nodes = fresh_nodes;
    *element_rect = fresh_rect;
    *parent_origin = fresh_origin;
    *closed = fresh_closed;
    *rotation = rot;
    *flip_x = fx;
    *flip_y = fy;
    *hover_segment = None;
    *selected_node = (*selected_node)
        .filter(|_| !nodes.is_empty())
        .map(|idx| idx.min(nodes.len() - 1));
    *synced_revision = cur_revision;
    *synced_history_pos = history_pos;
}

fn patch_for_toggle_vector_path_closed(el: &Element, size_id: Uuid) -> Option<ElementPatch> {
    let ElementKind::Path { path } = &el.kind else {
        return None;
    };
    let mut next_path = path.clone();
    next_path.closed = !next_path.closed;
    let has_fill = el.style.references.fill.is_some()
        || el
            .style
            .fill
            .as_deref()
            .is_some_and(|f| !f.trim().is_empty() && !f.eq_ignore_ascii_case("transparent"));
    let has_stroke = el.style.stroke.width > 0.0
        && (el.style.references.stroke.is_some()
            || el
                .style
                .stroke
                .color
                .as_deref()
                .is_some_and(|c| !c.trim().is_empty() && !c.eq_ignore_ascii_case("transparent")));
    let style = (next_path.closed && !has_fill && !has_stroke).then(|| {
        let mut s = el.style.clone();
        s.fill = Some("#d9d9d9".into());
        s
    });
    Some(ElementPatch {
        id: el.id,
        style,
        path: Some(next_path),
        size_id: Some(size_id),
        ..Default::default()
    })
}

impl AppView {
    /// Resynchronizes active `EditNodes` point/handle state whenever the project
    /// revision or undo/redo history position changes so visible handles stay
    /// accurate and later drags never reapply undone moves.
    pub(super) fn sync_vector_edit_from_project(&mut self) {
        let history_pos = self.session.history().position;
        sync_edit_nodes_from_project(self.session.project(), history_pos, &mut self.vector_edit);
    }

    pub(super) fn is_editing_vector_target(&self, element_id: Uuid, is_clip: bool) -> bool {
        matches!(
            self.vector_edit,
            Some(VectorEditMode::EditNodes {
                element_id: id,
                is_clip: clip,
                ..
            }) if id == element_id && clip == is_clip
        )
    }

    pub(super) fn toggle_vector_path_closed(
        &mut self,
        target: (Uuid, Uuid, Uuid),
        cx: &mut Context<Self>,
    ) {
        let Some((_, el)) = self.session.project().element(target.1) else {
            return;
        };
        let ElementKind::Path { path } = &el.kind else {
            return;
        };
        if !path.closed && path.nodes.len() < 3 {
            self.set_notice("A closed shape needs at least 3 points.", false, cx);
            cx.notify();
            return;
        }
        let Some(patch) = patch_for_toggle_vector_path_closed(el, target.2) else {
            return;
        };
        self.execute(
            Command::UpdateElements {
                page_id: target.0,
                patches: vec![patch],
            },
            cx,
        );
        self.sync_vector_edit_from_project();
        cx.notify();
    }

    pub(super) fn begin_point_editor_tool(&mut self, cx: &mut Context<Self>) {
        self.panel = None;
        self.cache.remove("insert-kind");
        self.cache.remove("insert-sub");
        let sel = self.selection();
        if sel.len() == 1 && sel[0].editable && !self.request_locks_layer(sel[0].element.id) {
            let hit = &sel[0];
            let target = (hit.page, hit.element.id, hit.size);
            if matches!(hit.element.kind, ElementKind::Path { .. }) {
                self.begin_vector_node_edit(target, false, cx);
                return;
            }
            if hit.element.style.clip_path.is_some() {
                self.begin_vector_node_edit(target, true, cx);
                return;
            }
        }
        self.set_tool("points");
        self.vector_edit = None;
        cx.notify();
    }

    pub(super) fn pick_vector_target_at(
        &self,
        world: (f64, f64),
        browser_hit: Option<Option<(Uuid, Uuid, Uuid)>>,
    ) -> Option<((Uuid, Uuid, Uuid), bool)> {
        self.hits
            .iter()
            .rev()
            .find(|h| {
                h.editable
                    && !self.request_locks_layer(h.element.id)
                    && (matches!(h.element.kind, ElementKind::Path { .. })
                        || h.element.style.clip_path.is_some())
                    && browser_hit.map_or_else(
                        || h.contains_world(world),
                        |hit| hit == Some((h.page, h.element.id, h.size)),
                    )
            })
            .map(|h| {
                let is_clip = !matches!(h.element.kind, ElementKind::Path { .. });
                ((h.page, h.element.id, h.size), is_clip)
            })
    }

    pub(super) fn begin_pen_tool(&mut self, cx: &mut Context<Self>) {
        self.panel = None;
        self.cache.remove("insert-kind");
        self.cache.remove("insert-sub");
        self.set_tool("pen");
        self.vector_edit = Some(VectorEditMode::DrawPen {
            page_id: None,
            size_id: None,
            boundary_origin: (0.0, 0.0),
            nodes: Vec::new(),
            dragging_handle: false,
            closing_drag: false,
            cursor: None,
            shift_held: false,
        });
        cx.notify();
    }

    pub(super) fn begin_clip_shape_tool(&mut self, cx: &mut Context<Self>) {
        self.panel = None;
        self.cache.remove("insert-kind");
        self.cache.remove("insert-sub");
        let sel = self.selection();
        let hit = (sel.len() == 1).then(|| sel[0].clone());
        let Some(hit) = hit else {
            self.set_notice("Select one element to draw a clip shape.", false, cx);
            cx.notify();
            return;
        };
        if !hit.editable {
            self.set_notice("This element is locked and cannot be clipped.", false, cx);
            cx.notify();
            return;
        }
        self.set_tool("clip-shape");
        self.vector_edit = Some(VectorEditMode::DrawClip {
            page_id: hit.page,
            size_id: hit.size,
            element_id: hit.element.id,
            element_rect: hit.rect,
            nodes: Vec::new(),
            dragging_handle: false,
            closing_drag: false,
            cursor: None,
            shift_held: false,
        });
        cx.notify();
    }

    pub(super) fn begin_vector_node_edit(
        &mut self,
        target: (Uuid, Uuid, Uuid),
        is_clip: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(hit) = self.hit_for_target(target) else {
            return;
        };
        let (vp, closed) = if is_clip {
            let Some(clip) = hit.element.style.clip_path.clone() else {
                return;
            };
            (clip, true)
        } else {
            let ElementKind::Path { path } = &hit.element.kind else {
                return;
            };
            (path.clone(), path.closed)
        };
        let unrotated = self.unrotated_world_rect_for(hit);
        let rotation = hit.element.rotation;
        let flip_x = hit.element.style.flip_x;
        let flip_y = hit.element.style.flip_y;
        let world_nodes = transform_nodes_to_visual(
            vp.to_world_nodes(unrotated),
            unrotated,
            rotation,
            flip_x,
            flip_y,
        );
        let parent_origin = (
            unrotated.x - hit.element.rect.x,
            unrotated.y - hit.element.rect.y,
        );
        let project_id = self.session.project().id;
        let synced_revision = self.session.project().revision;
        let synced_history_pos = self.session.history().position;
        self.set_selected_element(target);
        self.boundary = Some((target.0, target.2));
        self.set_tool("points");
        self.vector_edit = Some(VectorEditMode::EditNodes {
            project_id,
            synced_revision,
            synced_history_pos,
            page_id: target.0,
            size_id: target.2,
            element_id: target.1,
            is_clip,
            element_rect: unrotated,
            parent_origin,
            rotation,
            flip_x,
            flip_y,
            nodes: world_nodes,
            closed,
            selected_node: Some(0),
            active_drag: None,
            drag_origin: None,
            hover_segment: None,
            dirty: false,
        });
        cx.notify();
    }

    pub(super) fn cancel_vector_edit(&mut self, cx: &mut Context<Self>) {
        if self.vector_edit.take().is_some() {
            if matches!(self.tool, "pen" | "clip-shape" | "points") {
                self.tool = "select";
            }
            cx.notify();
        }
    }

    fn commit_pen_shape(&mut self, closed: bool, cx: &mut Context<Self>) {
        let Some(VectorEditMode::DrawPen {
            page_id,
            size_id,
            boundary_origin,
            nodes,
            ..
        }) = self.vector_edit.take()
        else {
            return;
        };
        self.tool = "select";
        let min_nodes = if closed { 3 } else { 2 };
        let (Some(page_id), Some(size_id)) = (page_id, size_id) else {
            cx.notify();
            return;
        };
        if nodes.len() < min_nodes {
            cx.notify();
            return;
        }
        let local_nodes: Vec<PathNode> = nodes
            .iter()
            .map(|n| PathNode {
                x: n.x - boundary_origin.0,
                y: n.y - boundary_origin.1,
                in_handle: n
                    .in_handle
                    .map(|h| [h[0] - boundary_origin.0, h[1] - boundary_origin.1]),
                out_handle: n
                    .out_handle
                    .map(|h| [h[0] - boundary_origin.0, h[1] - boundary_origin.1]),
            })
            .collect();
        let Some((rect, path)) = VectorPath::from_world_nodes(&local_nodes, closed) else {
            cx.notify();
            return;
        };
        let background = self
            .session
            .project()
            .page(page_id)
            .ok()
            .map(|p| p.background.clone())
            .unwrap_or_else(|| "#ffffff".into());
        let mut element = empty_element(ElementKind::Path { path }, rect);
        if closed {
            element.style.fill = self.shape_fill(&background).or_else(|| Some("#3b82f6".into()));
            element.style.stroke.color = None;
            element.style.stroke.width = 0.0;
        } else {
            element.style.fill = None;
            element.style.stroke.color = Some("#111111".into());
            element.style.stroke.width = 2.0;
        }
        let elem_id = element.id;
        let index = self
            .session
            .project()
            .page(page_id)
            .ok()
            .and_then(|p| p.size(size_id))
            .map(|s| s.elements.len())
            .unwrap_or(0);
        self.execute(
            Command::InsertElements {
                page_id,
                parent_id: None,
                index,
                elements: vec![element],
                picture_data_uri: None,
                size_id: Some(size_id),
            },
            cx,
        );
        self.set_selected_element((page_id, elem_id, size_id));
        self.boundary = Some((page_id, size_id));
        cx.notify();
    }

    fn commit_clip_shape(&mut self, cx: &mut Context<Self>) {
        let Some(VectorEditMode::DrawClip {
            page_id,
            size_id,
            element_id,
            element_rect,
            nodes,
            ..
        }) = self.vector_edit.take()
        else {
            return;
        };
        self.tool = "select";
        if nodes.len() < 3 {
            cx.notify();
            return;
        }
        let Some(clip_path) = VectorPath::normalized_to_rect(&nodes, element_rect, true) else {
            cx.notify();
            return;
        };
        let Some((_, existing)) = self.session.project().element(element_id) else {
            cx.notify();
            return;
        };
        let mut style = existing.style.clone();
        style.clip_path = Some(clip_path);
        self.execute(
            Command::UpdateElements {
                page_id,
                patches: vec![ElementPatch {
                    id: element_id,
                    style: Some(style),
                    size_id: Some(size_id),
                    ..Default::default()
                }],
            },
            cx,
        );
        self.set_selected_element((page_id, element_id, size_id));
        cx.notify();
    }

    fn commit_node_edit_changes(&mut self, cx: &mut Context<Self>) {
        let Some(VectorEditMode::EditNodes {
            page_id,
            size_id,
            element_id,
            is_clip,
            element_rect,
            parent_origin,
            rotation,
            flip_x,
            flip_y,
            nodes,
            closed,
            dirty,
            ..
        }) = self.vector_edit.as_mut()
        else {
            return;
        };
        if !*dirty {
            return;
        }
        *dirty = false;
        let page_id = *page_id;
        let size_id = *size_id;
        let element_id = *element_id;
        let is_clip = *is_clip;
        let element_rect = *element_rect;
        let parent_origin = *parent_origin;
        let rotation = *rotation;
        let flip_x = *flip_x;
        let flip_y = *flip_y;
        let nodes_snapshot =
            transform_nodes_from_visual(nodes, element_rect, rotation, flip_x, flip_y);
        let closed = *closed;

        if is_clip {
            let Some(clip_path) =
                VectorPath::normalized_to_rect(&nodes_snapshot, element_rect, true)
            else {
                return;
            };
            let Some((_, existing)) = self.session.project().element(element_id) else {
                return;
            };
            let mut style = existing.style.clone();
            style.clip_path = Some(clip_path);
            self.execute(
                Command::UpdateElements {
                    page_id,
                    patches: vec![ElementPatch {
                        id: element_id,
                        style: Some(style),
                        size_id: Some(size_id),
                        ..Default::default()
                    }],
                },
                cx,
            );
            let rev = self.session.project().revision;
            let hist = self.session.history().position;
            if let Some(VectorEditMode::EditNodes {
                synced_revision,
                synced_history_pos,
                ..
            }) = self.vector_edit.as_mut()
            {
                *synced_revision = rev;
                *synced_history_pos = hist;
            }
        } else {
            let Some((unrot_rect, new_path)) =
                VectorPath::from_world_nodes(&nodes_snapshot, closed)
            else {
                return;
            };
            let world_rect = if rotation.abs() < 1e-4 && !flip_x && !flip_y {
                unrot_rect
            } else {
                let old_c = (
                    element_rect.x + element_rect.width * 0.5,
                    element_rect.y + element_rect.height * 0.5,
                );
                let new_local_c = (
                    unrot_rect.x + unrot_rect.width * 0.5,
                    unrot_rect.y + unrot_rect.height * 0.5,
                );
                let new_world_c =
                    transform_point_to_visual(new_local_c, old_c, rotation, flip_x, flip_y);
                Rect {
                    x: new_world_c.0 - unrot_rect.width * 0.5,
                    y: new_world_c.1 - unrot_rect.height * 0.5,
                    width: unrot_rect.width,
                    height: unrot_rect.height,
                }
            };
            let local_rect = Rect {
                x: world_rect.x - parent_origin.0,
                y: world_rect.y - parent_origin.1,
                width: world_rect.width,
                height: world_rect.height,
            };
            if let Some(VectorEditMode::EditNodes { element_rect, .. }) = self.vector_edit.as_mut()
            {
                *element_rect = world_rect;
            }
            self.execute(
                Command::UpdateElements {
                    page_id,
                    patches: vec![ElementPatch {
                        id: element_id,
                        rect: Some(local_rect),
                        path: Some(new_path),
                        size_id: Some(size_id),
                        ..Default::default()
                    }],
                },
                cx,
            );
            let rev = self.session.project().revision;
            let hist = self.session.history().position;
            if let Some(VectorEditMode::EditNodes {
                synced_revision,
                synced_history_pos,
                ..
            }) = self.vector_edit.as_mut()
            {
                *synced_revision = rev;
                *synced_history_pos = hist;
            }
        }
    }

    pub(super) fn vector_edit_mouse_down(
        &mut self,
        e: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sync_vector_edit_from_project();
        window.focus(&self.focus);
        let raw_world = transform::camera_world(self.camera, e.position);
        let zoom = self.camera[2];
        let shift = e.modifiers.shift;
        let alt = e.modifiers.alt;
        let active_size = match &self.vector_edit {
            Some(VectorEditMode::DrawPen { size_id, .. }) => *size_id,
            Some(VectorEditMode::DrawClip { size_id, .. })
            | Some(VectorEditMode::EditNodes { size_id, .. }) => Some(*size_id),
            None => None,
        };
        let (wx, wy) = if alt {
            raw_world
        } else {
            self.snap_point(raw_world, active_size)
        };

        enum Outcome {
            None,
            CommitNow,
            ExitEdit,
        }
        let mut outcome = Outcome::None;
        let boundary_hit = self.boundary_at(wx, wy);

        match self.vector_edit.as_mut() {
            Some(VectorEditMode::DrawPen {
                page_id,
                size_id,
                boundary_origin,
                nodes,
                dragging_handle,
                closing_drag,
                cursor,
                shift_held,
            }) => {
                *shift_held = shift;
                let placed = if shift
                    && let Some(prev) = nodes.last()
                {
                    constrain_angle_45((prev.x, prev.y), (wx, wy))
                } else {
                    (wx, wy)
                };
                *cursor = Some(placed);

                if nodes.len() >= 3
                    && screen_dist(raw_world, (nodes[0].x, nodes[0].y), zoom) <= CLOSE_SNAP_PX
                {
                    // Allow click-release to close as a corner, or click-drag to pull closing handles.
                    *closing_drag = true;
                    *dragging_handle = true;
                } else if let Some(last) = nodes.last_mut()
                    && last.out_handle.is_some()
                    && screen_dist(raw_world, (last.x, last.y), zoom) <= CLOSE_SNAP_PX
                {
                    // Clicking the last anchor retracts its outgoing handle (smooth -> straight).
                    last.out_handle = None;
                } else {
                    if page_id.is_none() {
                        if let Some((pid, size)) = boundary_hit {
                            *page_id = Some(pid);
                            *size_id = Some(size.id);
                            *boundary_origin = (size.x, size.y);
                        } else if let Some((pid, sid)) = self.boundary
                            && let Some(size) = self
                                .session
                                .project()
                                .page(pid)
                                .ok()
                                .and_then(|p| p.size(sid))
                        {
                            *page_id = Some(pid);
                            *size_id = Some(sid);
                            *boundary_origin = (size.x, size.y);
                        } else if let Some(p) = self.session.project().pages.first()
                            && let Some(size) = p.sizes.first()
                        {
                            *page_id = Some(p.id);
                            *size_id = Some(size.id);
                            *boundary_origin = (size.x, size.y);
                        }
                    }
                    if nodes.len() < 512 {
                        nodes.push(PathNode::corner(placed.0, placed.1));
                        *dragging_handle = true;
                    }
                }
            }
            Some(VectorEditMode::DrawClip {
                nodes,
                dragging_handle,
                closing_drag,
                cursor,
                shift_held,
                ..
            }) => {
                *shift_held = shift;
                let placed = if shift
                    && let Some(prev) = nodes.last()
                {
                    constrain_angle_45((prev.x, prev.y), (wx, wy))
                } else {
                    (wx, wy)
                };
                *cursor = Some(placed);

                if nodes.len() >= 3
                    && screen_dist(raw_world, (nodes[0].x, nodes[0].y), zoom) <= CLOSE_SNAP_PX
                {
                    *closing_drag = true;
                    *dragging_handle = true;
                } else if let Some(last) = nodes.last_mut()
                    && last.out_handle.is_some()
                    && screen_dist(raw_world, (last.x, last.y), zoom) <= CLOSE_SNAP_PX
                {
                    last.out_handle = None;
                } else if nodes.len() < 512 {
                    nodes.push(PathNode::corner(placed.0, placed.1));
                    *dragging_handle = true;
                }
            }
            Some(VectorEditMode::EditNodes {
                nodes,
                closed,
                selected_node,
                active_drag,
                drag_origin,
                hover_segment,
                dirty,
                ..
            }) => {
                let found = hit_test_edit_nodes(nodes, raw_world, zoom);
                if let Some(target) = found {
                    match target {
                        NodeDragTarget::Anchor(i) if e.click_count >= 2 => {
                            // Double-click toggles Corner <-> Smooth curve immediately.
                            toggle_node_smooth(nodes, i, *closed);
                            *selected_node = Some(i);
                            *active_drag = None;
                            *dirty = true;
                            outcome = Outcome::CommitNow;
                        }
                        NodeDragTarget::Anchor(i) if alt => {
                            // Alt+click toggles Corner <-> Smooth; Alt+drag pulls out symmetric handles.
                            *selected_node = Some(i);
                            *active_drag = Some(NodeDragTarget::ConvertAnchor {
                                index: i,
                                dragged: false,
                            });
                            *drag_origin = Some((nodes[i].x, nodes[i].y));
                        }
                        NodeDragTarget::Anchor(i) => {
                            *selected_node = Some(i);
                            *active_drag = Some(target);
                            *drag_origin = Some((nodes[i].x, nodes[i].y));
                        }
                        NodeDragTarget::InHandle(i)
                        | NodeDragTarget::OutHandle(i)
                        | NodeDragTarget::ConvertAnchor { index: i, .. } => {
                            *selected_node = Some(i);
                            *active_drag = Some(target);
                            *drag_origin = Some((nodes[i].x, nodes[i].y));
                        }
                    }
                } else if let Some((seg_idx, t, _)) =
                    closest_point_on_path(nodes, *closed, raw_world, zoom)
                {
                    // Clicking on any segment inserts a new point via De Casteljau subdivision!
                    if let Some(new_idx) = insert_point_on_segment(nodes, *closed, seg_idx, t) {
                        *selected_node = Some(new_idx);
                        *active_drag = Some(NodeDragTarget::Anchor(new_idx));
                        *drag_origin = Some((nodes[new_idx].x, nodes[new_idx].y));
                        *hover_segment = None;
                        *dirty = true;
                    }
                } else {
                    outcome = Outcome::ExitEdit;
                }
            }
            None => {}
        }

        match outcome {
            Outcome::CommitNow => {
                self.commit_node_edit_changes(cx);
                cx.notify();
            }
            Outcome::ExitEdit => {
                self.commit_node_edit_changes(cx);
                self.vector_edit = None;
                if self.tool == "points" {
                    if let Some((next_target, is_clip)) = self.pick_vector_target_at(raw_world, None) {
                        self.begin_vector_node_edit(next_target, is_clip, cx);
                        return;
                    }
                }
                cx.notify();
            }
            Outcome::None => cx.notify(),
        }
    }

    pub(super) fn vector_edit_mouse_move(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        let raw_world = transform::camera_world(self.camera, e.position);
        let zoom = self.camera[2];
        let alt = e.modifiers.alt;
        let shift = e.modifiers.shift;
        let active_size = match &self.vector_edit {
            Some(VectorEditMode::DrawPen { size_id, .. }) => *size_id,
            Some(VectorEditMode::DrawClip { size_id, .. })
            | Some(VectorEditMode::EditNodes { size_id, .. }) => Some(*size_id),
            None => None,
        };
        let snapped_world = if alt {
            raw_world
        } else {
            self.snap_point(raw_world, active_size)
        };

        match self.vector_edit.as_mut() {
            Some(
                VectorEditMode::DrawPen {
                    nodes,
                    dragging_handle,
                    closing_drag,
                    cursor,
                    shift_held,
                    ..
                }
                | VectorEditMode::DrawClip {
                    nodes,
                    dragging_handle,
                    closing_drag,
                    cursor,
                    shift_held,
                    ..
                },
            ) => {
                *shift_held = shift;
                if *dragging_handle {
                    let node_opt = if *closing_drag {
                        nodes.first_mut()
                    } else {
                        nodes.last_mut()
                    };
                    if let Some(node) = node_opt {
                        let target = if shift {
                            constrain_angle_45((node.x, node.y), raw_world)
                        } else {
                            raw_world
                        };
                        if screen_dist(target, (node.x, node.y), zoom) >= DRAG_HANDLE_THRESHOLD_PX {
                            node.out_handle = Some([target.0, target.1]);
                            if !alt {
                                node.in_handle = Some([2.0 * node.x - target.0, 2.0 * node.y - target.1]);
                            }
                        }
                        *cursor = Some(target);
                    }
                } else {
                    let preview = if shift
                        && let Some(prev) = nodes.last()
                    {
                        constrain_angle_45((prev.x, prev.y), snapped_world)
                    } else {
                        snapped_world
                    };
                    *cursor = Some(preview);
                }
                cx.notify();
            }
            Some(VectorEditMode::EditNodes {
                nodes,
                closed,
                active_drag,
                drag_origin,
                hover_segment,
                dirty,
                ..
            }) => {
                let Some(target) = *active_drag else {
                    let next_hover = closest_point_on_path(nodes, *closed, raw_world, zoom);
                    if *hover_segment != next_hover {
                        *hover_segment = next_hover;
                        cx.notify();
                    }
                    return;
                };
                *hover_segment = None;
                match target {
                    NodeDragTarget::Anchor(i) => {
                        if let Some(n) = nodes.get_mut(i) {
                            let dest = if shift
                                && let Some(orig) = *drag_origin
                            {
                                constrain_angle_45(orig, snapped_world)
                            } else {
                                snapped_world
                            };
                            let dx = dest.0 - n.x;
                            let dy = dest.1 - n.y;
                            n.x = dest.0;
                            n.y = dest.1;
                            if let Some(h) = &mut n.in_handle {
                                h[0] += dx;
                                h[1] += dy;
                            }
                            if let Some(h) = &mut n.out_handle {
                                h[0] += dx;
                                h[1] += dy;
                            }
                            *dirty = true;
                        }
                    }
                    NodeDragTarget::OutHandle(i) => {
                        if let Some(n) = nodes.get_mut(i) {
                            let dest = if shift {
                                constrain_angle_45((n.x, n.y), raw_world)
                            } else {
                                raw_world
                            };
                            n.out_handle = Some([dest.0, dest.1]);
                            if !alt && n.in_handle.is_some() {
                                n.in_handle = Some([2.0 * n.x - dest.0, 2.0 * n.y - dest.1]);
                            }
                            *dirty = true;
                        }
                    }
                    NodeDragTarget::InHandle(i) => {
                        if let Some(n) = nodes.get_mut(i) {
                            let dest = if shift {
                                constrain_angle_45((n.x, n.y), raw_world)
                            } else {
                                raw_world
                            };
                            n.in_handle = Some([dest.0, dest.1]);
                            if !alt && n.out_handle.is_some() {
                                n.out_handle = Some([2.0 * n.x - dest.0, 2.0 * n.y - dest.1]);
                            }
                            *dirty = true;
                        }
                    }
                    NodeDragTarget::ConvertAnchor { index: i, dragged } => {
                        if let Some(n) = nodes.get_mut(i) {
                            let dist = screen_dist((n.x, n.y), raw_world, zoom);
                            if dragged || dist >= DRAG_HANDLE_THRESHOLD_PX {
                                *active_drag = Some(NodeDragTarget::ConvertAnchor {
                                    index: i,
                                    dragged: true,
                                });
                                let dest = if shift {
                                    constrain_angle_45((n.x, n.y), raw_world)
                                } else {
                                    raw_world
                                };
                                n.out_handle = Some([dest.0, dest.1]);
                                n.in_handle = Some([2.0 * n.x - dest.0, 2.0 * n.y - dest.1]);
                                *dirty = true;
                            }
                        }
                    }
                }
                cx.notify();
            }
            None => {}
        }
    }

    pub(super) fn vector_edit_mouse_up(&mut self, _e: &MouseUpEvent, cx: &mut Context<Self>) {
        enum Finish {
            None,
            ClosePen,
            CloseClip,
            CommitEdit,
        }
        let mut finish = Finish::None;
        match self.vector_edit.as_mut() {
            Some(VectorEditMode::DrawPen {
                dragging_handle,
                closing_drag,
                ..
            }) => {
                *dragging_handle = false;
                if *closing_drag {
                    *closing_drag = false;
                    finish = Finish::ClosePen;
                }
            }
            Some(VectorEditMode::DrawClip {
                dragging_handle,
                closing_drag,
                ..
            }) => {
                *dragging_handle = false;
                if *closing_drag {
                    *closing_drag = false;
                    finish = Finish::CloseClip;
                }
            }
            Some(VectorEditMode::EditNodes {
                nodes,
                closed,
                active_drag,
                drag_origin,
                dirty,
                ..
            }) => {
                if let Some(NodeDragTarget::ConvertAnchor {
                    index,
                    dragged: false,
                }) = *active_drag
                {
                    toggle_node_smooth(nodes, index, *closed);
                    *dirty = true;
                }
                *active_drag = None;
                *drag_origin = None;
                if *dirty {
                    finish = Finish::CommitEdit;
                }
            }
            None => {}
        }
        match finish {
            Finish::ClosePen => self.commit_pen_shape(true, cx),
            Finish::CloseClip => self.commit_clip_shape(cx),
            Finish::CommitEdit => {
                self.commit_node_edit_changes(cx);
                cx.notify();
            }
            Finish::None => cx.notify(),
        }
    }

    pub(super) fn vector_edit_key(
        &mut self,
        key: &str,
        modifiers: Modifiers,
        cx: &mut Context<Self>,
    ) -> bool {
        self.sync_vector_edit_from_project();
        let Some(mode) = self.vector_edit.as_ref() else {
            return false;
        };
        match (mode, key) {
            (VectorEditMode::DrawPen { .. }, "escape")
            | (VectorEditMode::DrawClip { .. }, "escape") => {
                self.cancel_vector_edit(cx);
                true
            }
            (VectorEditMode::DrawPen { .. }, "backspace" | "delete") => {
                if let Some(VectorEditMode::DrawPen { nodes, .. }) = self.vector_edit.as_mut() {
                    nodes.pop();
                    cx.notify();
                }
                true
            }
            (VectorEditMode::DrawClip { .. }, "backspace" | "delete") => {
                if let Some(VectorEditMode::DrawClip { nodes, .. }) = self.vector_edit.as_mut() {
                    nodes.pop();
                    cx.notify();
                }
                true
            }
            (VectorEditMode::DrawPen { .. }, "enter" | "return") => {
                self.commit_pen_shape(false, cx);
                true
            }
            (VectorEditMode::DrawClip { .. }, "enter" | "return") => {
                self.commit_clip_shape(cx);
                true
            }
            (VectorEditMode::EditNodes { .. }, "escape" | "enter" | "return") => {
                self.commit_node_edit_changes(cx);
                self.vector_edit = None;
                cx.notify();
                true
            }
            (VectorEditMode::EditNodes { .. }, "backspace" | "delete") => {
                let mut deleted = false;
                if let Some(VectorEditMode::EditNodes {
                    nodes,
                    closed,
                    selected_node,
                    dirty,
                    ..
                }) = self.vector_edit.as_mut()
                {
                    let min_nodes = if *closed { 3 } else { 2 };
                    if let Some(idx) = *selected_node
                        && nodes.len() > min_nodes
                        && idx < nodes.len()
                    {
                        nodes.remove(idx);
                        *selected_node = Some(idx.min(nodes.len() - 1));
                        *dirty = true;
                        deleted = true;
                    }
                }
                if deleted {
                    self.commit_node_edit_changes(cx);
                    cx.notify();
                }
                true
            }
            (VectorEditMode::EditNodes { .. }, "left" | "right" | "up" | "down")
                if !modifiers.control && !modifiers.platform && !modifiers.alt =>
            {
                let step = if modifiers.shift { 10.0 } else { 1.0 };
                let (dx, dy) = match key {
                    "left" => (-step, 0.0),
                    "right" => (step, 0.0),
                    "up" => (0.0, -step),
                    _ => (0.0, step),
                };
                let mut nudged = false;
                if let Some(VectorEditMode::EditNodes {
                    nodes,
                    selected_node,
                    dirty,
                    ..
                }) = self.vector_edit.as_mut()
                    && let Some(idx) = *selected_node
                    && let Some(n) = nodes.get_mut(idx)
                {
                    n.x += dx;
                    n.y += dy;
                    if let Some(h) = &mut n.in_handle {
                        h[0] += dx;
                        h[1] += dy;
                    }
                    if let Some(h) = &mut n.out_handle {
                        h[0] += dx;
                        h[1] += dy;
                    }
                    *dirty = true;
                    nudged = true;
                }
                if nudged {
                    self.commit_node_edit_changes(cx);
                    cx.notify();
                }
                true
            }
            _ => false,
        }
    }

    pub(super) fn render_vector_edit_overlay(&self, cx: &mut Context<Self>) -> Option<Div> {
        let mode = self.vector_edit.as_ref()?.clone();
        let [cam_x, cam_y, zoom] = self.camera;
        let t = crate::theme::tokens(cx);
        let accent = t.accent;
        let accent_fill = Hsla {
            a: 0.12,
            ..accent.into()
        };
        let surface = t.surface_raised;
        let muted = t.muted;

        Some(
            div().absolute().size_full().child(
                gpui::canvas(
                    |_, _, _| {},
                    move |_, _, window, _| {
                        let to_screen = |wx: f64, wy: f64| {
                            point(
                                px((cam_x + wx * zoom) as f32),
                                px((cam_y + wy * zoom) as f32),
                            )
                        };
                        let (nodes, closed, cursor, selected_node, close_snap, hover_seg) =
                            match &mode {
                                VectorEditMode::DrawPen {
                                    nodes,
                                    cursor,
                                    closing_drag,
                                    ..
                                }
                                | VectorEditMode::DrawClip {
                                    nodes,
                                    cursor,
                                    closing_drag,
                                    ..
                                } => {
                                    let snap = *closing_drag
                                        || (nodes.len() >= 3
                                            && cursor.is_some_and(|c| {
                                                screen_dist(c, (nodes[0].x, nodes[0].y), zoom)
                                                    <= CLOSE_SNAP_PX
                                            }));
                                    (
                                        nodes.as_slice(),
                                        *closing_drag,
                                        if *closing_drag { None } else { *cursor },
                                        if *closing_drag {
                                            Some(0)
                                        } else {
                                            nodes.len().checked_sub(1)
                                        },
                                        snap,
                                        None,
                                    )
                                }
                                VectorEditMode::EditNodes {
                                    nodes,
                                    closed,
                                    selected_node,
                                    hover_segment,
                                    ..
                                } => (
                                    nodes.as_slice(),
                                    *closed,
                                    None,
                                    *selected_node,
                                    false,
                                    *hover_segment,
                                ),
                            };

                        // Subtle translucent fill preview when hovering node 0 to close.
                        if close_snap && nodes.len() >= 3 {
                            let mut fill = PathBuilder::fill();
                            append_path_segments(&mut fill, nodes, true, &to_screen);
                            if let Ok(p) = fill.build() {
                                window.paint_path(p, accent_fill);
                            }
                        }

                        if nodes.len() >= 2 {
                            let mut stroke = PathBuilder::stroke(px(1.75));
                            append_path_segments(&mut stroke, nodes, closed, &to_screen);
                            if let Ok(p) = stroke.build() {
                                window.paint_path(p, accent);
                            }
                        }

                        if let (Some(last), Some(cur)) = (nodes.last(), cursor) {
                            let mut rubber =
                                PathBuilder::stroke(px(1.25)).dash_array(&[px(4.), px(4.)]);
                            let target = if close_snap {
                                (nodes[0].x, nodes[0].y)
                            } else {
                                cur
                            };
                            rubber.move_to(to_screen(last.x, last.y));
                            let c2 = if close_snap {
                                nodes[0].in_handle.unwrap_or([target.0, target.1])
                            } else {
                                [target.0, target.1]
                            };
                            if last.out_handle.is_some() || (close_snap && nodes[0].in_handle.is_some()) {
                                let c1 = last.out_handle.unwrap_or([last.x, last.y]);
                                for step in 1..=14 {
                                    let t = f64::from(step) / 14.0;
                                    let p = cubic_point(
                                        [last.x, last.y],
                                        c1,
                                        c2,
                                        [target.0, target.1],
                                        t,
                                    );
                                    rubber.line_to(to_screen(p[0], p[1]));
                                }
                            } else {
                                rubber.line_to(to_screen(target.0, target.1));
                            }
                            if let Ok(p) = rubber.build() {
                                window.paint_path(p, accent);
                            }
                        }

                        // Hover insert-point indicator on segment in EditNodes mode.
                        if let Some((_, _, pt)) = hover_seg {
                            let hp = to_screen(pt[0], pt[1]);
                            let r = 4.0f32;
                            let mut dot = PathBuilder::fill();
                            dot.move_to(point(hp.x - px(r), hp.y - px(r)));
                            dot.line_to(point(hp.x + px(r), hp.y - px(r)));
                            dot.line_to(point(hp.x + px(r), hp.y + px(r)));
                            dot.line_to(point(hp.x - px(r), hp.y + px(r)));
                            dot.close();
                            if let Ok(p) = dot.build() {
                                window.paint_path(p, surface);
                            }
                            let mut ring = PathBuilder::stroke(px(1.5));
                            ring.move_to(point(hp.x - px(r), hp.y - px(r)));
                            ring.line_to(point(hp.x + px(r), hp.y - px(r)));
                            ring.line_to(point(hp.x + px(r), hp.y + px(r)));
                            ring.line_to(point(hp.x - px(r), hp.y + px(r)));
                            ring.close();
                            if let Ok(p) = ring.build() {
                                window.paint_path(p, accent);
                            }
                        }

                        // Draw Bézier handles and anchor squares.
                        for (idx, node) in nodes.iter().enumerate() {
                            let anchor = to_screen(node.x, node.y);
                            for handle in [node.in_handle, node.out_handle].into_iter().flatten() {
                                let hp = to_screen(handle[0], handle[1]);
                                let mut line = PathBuilder::stroke(px(1.0));
                                line.move_to(anchor);
                                line.line_to(hp);
                                if let Ok(p) = line.build() {
                                    window.paint_path(p, muted);
                                }
                                let mut dot = PathBuilder::fill();
                                let r = 3.5f32;
                                dot.move_to(point(hp.x - px(r), hp.y - px(r)));
                                dot.line_to(point(hp.x + px(r), hp.y - px(r)));
                                dot.line_to(point(hp.x + px(r), hp.y + px(r)));
                                dot.line_to(point(hp.x - px(r), hp.y + px(r)));
                                dot.close();
                                if let Ok(p) = dot.build() {
                                    window.paint_path(p, accent);
                                }
                            }
                            let is_sel = selected_node == Some(idx);
                            let r = if idx == 0 && close_snap { 5.5f32 } else { 4.0f32 };
                            let mut fill = PathBuilder::fill();
                            fill.move_to(point(anchor.x - px(r), anchor.y - px(r)));
                            fill.line_to(point(anchor.x + px(r), anchor.y - px(r)));
                            fill.line_to(point(anchor.x + px(r), anchor.y + px(r)));
                            fill.line_to(point(anchor.x - px(r), anchor.y + px(r)));
                            fill.close();
                            if let Ok(p) = fill.build() {
                                window.paint_path(p, if is_sel { accent } else { surface });
                            }
                            let mut outline = PathBuilder::stroke(px(1.5));
                            outline.move_to(point(anchor.x - px(r), anchor.y - px(r)));
                            outline.line_to(point(anchor.x + px(r), anchor.y - px(r)));
                            outline.line_to(point(anchor.x + px(r), anchor.y + px(r)));
                            outline.line_to(point(anchor.x - px(r), anchor.y + px(r)));
                            outline.close();
                            if let Ok(p) = outline.build() {
                                window.paint_path(p, accent);
                            }
                        }
                    },
                )
                .size_full(),
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{
        NodeDragTarget, VectorEditMode, constrain_angle_45, cubic_point, hit_test_edit_nodes,
        insert_point_on_segment, patch_for_toggle_vector_path_closed,
        sync_edit_nodes_from_project, toggle_node_smooth,
    };
    use desegnos_core::{
        Appearance, Command, ElementKind, ElementPatch, PathNode, Project, Session, VectorPath,
        Viewport, empty_element,
    };

    #[test]
    fn de_casteljau_insert_preserves_cubic_curve_geometry_and_45deg_constraints() {
        let mut nodes = vec![
            PathNode {
                x: 0.0,
                y: 0.0,
                in_handle: None,
                out_handle: Some([40.0, 120.0]),
            },
            PathNode {
                x: 200.0,
                y: 0.0,
                in_handle: Some([160.0, 120.0]),
                out_handle: None,
            },
        ];
        let orig_mid = cubic_point([0.0, 0.0], [40.0, 120.0], [160.0, 120.0], [200.0, 0.0], 0.5);
        let orig_quarter =
            cubic_point([0.0, 0.0], [40.0, 120.0], [160.0, 120.0], [200.0, 0.0], 0.25);

        let inserted = insert_point_on_segment(&mut nodes, false, 0, 0.5).unwrap();
        assert_eq!(inserted, 1);
        assert_eq!(nodes.len(), 3);
        assert!((nodes[1].x - orig_mid[0]).abs() < 1e-6);
        assert!((nodes[1].y - orig_mid[1]).abs() < 1e-6);

        // Midpoint of the left sub-curve (t=0.5) must match original t=0.25!
        let sub_q = cubic_point(
            [nodes[0].x, nodes[0].y],
            nodes[0].out_handle.unwrap(),
            nodes[1].in_handle.unwrap(),
            [nodes[1].x, nodes[1].y],
            0.5,
        );
        assert!((sub_q[0] - orig_quarter[0]).abs() < 1e-6);
        assert!((sub_q[1] - orig_quarter[1]).abs() < 1e-6);

        // Corner <-> Smooth toggle adds symmetric handles then clears them back to a corner.
        let mut tri = vec![
            PathNode::corner(0.0, 0.0),
            PathNode::corner(100.0, 0.0),
            PathNode::corner(50.0, 100.0),
        ];
        toggle_node_smooth(&mut tri, 1, true);
        assert!(tri[1].in_handle.is_some() && tri[1].out_handle.is_some());
        toggle_node_smooth(&mut tri, 1, true);
        assert!(tri[1].in_handle.is_none() && tri[1].out_handle.is_none());

        // 45° angle constraint snaps ~43° to exact 45°.
        let snapped = constrain_angle_45((10.0, 10.0), (110.0, 103.0));
        assert!(((snapped.0 - 10.0) - (snapped.1 - 10.0)).abs() < 1e-6);
    }

    #[test]
    fn undo_and_redo_refresh_edit_nodes_so_later_drags_never_reapply_undone_points() {
        let project = Project::new(
            "Point Sync".into(),
            Viewport { width: 1280, height: 800 },
            Appearance::Light,
        )
        .unwrap();
        let mut session = Session::new(project).unwrap();
        let page_id = session.project().pages[0].id;
        let size_id = session.project().pages[0].sizes[0].id;

        let initial_nodes = vec![
            PathNode::corner(260.0, 220.0),
            PathNode::corner(560.0, 220.0),
            PathNode::corner(560.0, 420.0),
            PathNode::corner(260.0, 420.0),
        ];
        let (init_rect, init_path) = VectorPath::from_world_nodes(&initial_nodes, true).unwrap();
        let shape = empty_element(ElementKind::Path { path: init_path }, init_rect);
        let shape_id = shape.id;
        session
            .execute(
                session.project().revision,
                Command::InsertElements {
                    page_id,
                    parent_id: None,
                    index: 0,
                    elements: vec![shape],
                    picture_data_uri: None,
                    size_id: Some(size_id),
                },
            )
            .unwrap();

        let mut mode = Some(VectorEditMode::EditNodes {
            project_id: session.project().id,
            synced_revision: session.project().revision,
            synced_history_pos: session.history().position,
            page_id,
            size_id,
            element_id: shape_id,
            is_clip: false,
            element_rect: init_rect,
            parent_origin: (0.0, 0.0),
            rotation: 0.0,
            flip_x: false,
            flip_y: false,
            nodes: initial_nodes.clone(),
            closed: true,
            selected_node: Some(0),
            active_drag: None,
            drag_origin: None,
            hover_segment: None,
            dirty: false,
        });

        // 1. Drag top-left point inward to (412, 333) and commit.
        let mut moved_tl = initial_nodes.clone();
        moved_tl[0] = PathNode::corner(412.0, 333.0);
        let (tl_rect, tl_path) = VectorPath::from_world_nodes(&moved_tl, true).unwrap();
        session
            .execute(
                session.project().revision,
                Command::UpdateElements {
                    page_id,
                    patches: vec![ElementPatch {
                        id: shape_id,
                        rect: Some(tl_rect),
                        path: Some(tl_path),
                        size_id: Some(size_id),
                        ..Default::default()
                    }],
                },
            )
            .unwrap();
        if let Some(VectorEditMode::EditNodes {
            nodes,
            element_rect,
            synced_revision,
            synced_history_pos,
            ..
        }) = mode.as_mut()
        {
            *nodes = moved_tl;
            *element_rect = tl_rect;
            *synced_revision = session.project().revision;
            *synced_history_pos = session.history().position;
        }

        // 2. Press Ctrl+Z (Undo) while still in EditNodes mode.
        session.undo().unwrap();
        sync_edit_nodes_from_project(session.project(), session.history().position, &mut mode);

        let Some(VectorEditMode::EditNodes { nodes, .. }) = mode.as_mut() else {
            panic!("EditNodes should stay open after Undo of point move");
        };
        assert!((nodes[0].x - 260.0).abs() < 1e-4 && (nodes[0].y - 220.0).abs() < 1e-4);

        // 3. Drag ONLY top-right point to (610, 200) and commit.
        nodes[1] = PathNode::corner(610.0, 200.0);
        let (tr_rect, tr_path) = VectorPath::from_world_nodes(nodes, true).unwrap();
        session
            .execute(
                session.project().revision,
                Command::UpdateElements {
                    page_id,
                    patches: vec![ElementPatch {
                        id: shape_id,
                        rect: Some(tr_rect),
                        path: Some(tr_path),
                        size_id: Some(size_id),
                        ..Default::default()
                    }],
                },
            )
            .unwrap();

        let (_, saved) = session.project().element(shape_id).unwrap();
        let ElementKind::Path { path: saved_path } = &saved.kind else {
            panic!("expected Path");
        };
        let world = saved_path.to_world_nodes(saved.rect);
        assert!(
            (world[0].x - 260.0).abs() < 1e-4 && (world[0].y - 220.0).abs() < 1e-4,
            "undone top-left must not reappear, got {:?}",
            world[0]
        );
        assert!(
            (world[1].x - 610.0).abs() < 1e-4 && (world[1].y - 200.0).abs() < 1e-4,
            "top-right should reflect new drag, got {:?}",
            world[1]
        );

        // 4. Undoing and Redoing again refreshes EditNodes both ways.
        session.undo().unwrap();
        sync_edit_nodes_from_project(session.project(), session.history().position, &mut mode);
        let Some(VectorEditMode::EditNodes { nodes, .. }) = mode.as_ref() else {
            panic!("expected EditNodes");
        };
        assert!((nodes[1].x - 560.0).abs() < 1e-4);

        session.redo().unwrap();
        sync_edit_nodes_from_project(session.project(), session.history().position, &mut mode);
        let Some(VectorEditMode::EditNodes { nodes, .. }) = mode.as_ref() else {
            panic!("expected EditNodes");
        };
        assert!((nodes[1].x - 610.0).abs() < 1e-4);
    }

    #[test]
    fn inserting_point_on_corner_to_smooth_segment_keeps_corner_draggable_without_zero_length_handle()
    {
        for closed in [false, true] {
            // 4-corner path with top-right (index 1) smoothed via toggle_node_smooth.
            let mut nodes = vec![
                PathNode::corner(100.0, 100.0),
                PathNode::corner(300.0, 100.0),
                PathNode::corner(300.0, 260.0),
                PathNode::corner(100.0, 260.0),
            ];
            toggle_node_smooth(&mut nodes, 1, closed);
            assert!(nodes[0].out_handle.is_none(), "top-left starts as a corner");
            assert!(nodes[1].in_handle.is_some(), "top-right is now smooth");

            // Sample original top curve at t = 0.25 and t = 0.75 before subdivision.
            let orig_q1 = cubic_point(
                [nodes[0].x, nodes[0].y],
                nodes[0].out_handle.unwrap_or([nodes[0].x, nodes[0].y]),
                nodes[1].in_handle.unwrap_or([nodes[1].x, nodes[1].y]),
                [nodes[1].x, nodes[1].y],
                0.25,
            );
            let orig_q3 = cubic_point(
                [nodes[0].x, nodes[0].y],
                nodes[0].out_handle.unwrap_or([nodes[0].x, nodes[0].y]),
                nodes[1].in_handle.unwrap_or([nodes[1].x, nodes[1].y]),
                [nodes[1].x, nodes[1].y],
                0.75,
            );

            let inserted = insert_point_on_segment(&mut nodes, closed, 0, 0.5).unwrap();
            assert_eq!(inserted, 1);

            // Original corner must keep out_handle == None (no zero-length hidden handle).
            assert!(
                nodes[0].out_handle.is_none(),
                "closed={closed}: corner out_handle should remain None after subdivision, got {:?}",
                nodes[0].out_handle
            );

            // Curve geometry must remain identical on both halves.
            let new_q1 = cubic_point(
                [nodes[0].x, nodes[0].y],
                nodes[0].out_handle.unwrap_or([nodes[0].x, nodes[0].y]),
                nodes[1].in_handle.unwrap_or([nodes[1].x, nodes[1].y]),
                [nodes[1].x, nodes[1].y],
                0.5,
            );
            let new_q3 = cubic_point(
                [nodes[1].x, nodes[1].y],
                nodes[1].out_handle.unwrap_or([nodes[1].x, nodes[1].y]),
                nodes[2].in_handle.unwrap_or([nodes[2].x, nodes[2].y]),
                [nodes[2].x, nodes[2].y],
                0.5,
            );
            assert!((orig_q1[0] - new_q1[0]).abs() < 1e-6 && (orig_q1[1] - new_q1[1]).abs() < 1e-6);
            assert!((orig_q3[0] - new_q3[0]).abs() < 1e-6 && (orig_q3[1] - new_q3[1]).abs() < 1e-6);

            // Clicking the original top-left corner must hit Anchor(0), never OutHandle(0).
            assert_eq!(
                hit_test_edit_nodes(&nodes, (100.0, 100.0), 1.0),
                Some(NodeDragTarget::Anchor(0))
            );
            // Clicking the original top-right anchor must hit Anchor(2).
            assert_eq!(
                hit_test_edit_nodes(&nodes, (300.0, 100.0), 1.0),
                Some(NodeDragTarget::Anchor(2))
            );
            // Clicking an intentional non-zero Bézier handle still grabs that handle.
            let h = nodes[2].in_handle.expect("top-right keeps its incoming handle");
            assert_eq!(
                hit_test_edit_nodes(&nodes, (h[0], h[1]), 1.0),
                Some(NodeDragTarget::InHandle(2))
            );
        }

        // Even if a persisted path somehow contains a zero-length handle on an anchor,
        // hit_test_edit_nodes still selects the anchor instead of the collapsed handle.
        let degenerate = vec![
            PathNode {
                x: 50.0,
                y: 50.0,
                in_handle: None,
                out_handle: Some([50.0, 50.0]),
            },
            PathNode::corner(200.0, 50.0),
        ];
        assert_eq!(
            hit_test_edit_nodes(&degenerate, (50.0, 50.0), 1.0),
            Some(NodeDragTarget::Anchor(0))
        );
    }

    #[test]
    fn keymap_tools_have_no_duplicate_shortcuts() {
        let raw = include_str!("../../assets/keymap.json");
        let entries: Vec<serde_json::Value> = serde_json::from_str(raw).unwrap();
        let mut seen = std::collections::HashMap::<(String, bool, bool, bool), String>::new();
        for entry in entries {
            if entry.get("group").and_then(|v| v.as_str()) != Some("Tools") {
                continue;
            }
            let action = entry["action"].as_str().unwrap().to_string();
            for k in entry["keys"].as_array().into_iter().flatten() {
                let Some(key) = k.get("key").and_then(|v| v.as_str()) else {
                    continue;
                };
                let sig = (
                    key.to_ascii_lowercase(),
                    k.get("mod").and_then(|v| v.as_bool()).unwrap_or(false),
                    k.get("shift").and_then(|v| v.as_bool()).unwrap_or(false),
                    k.get("alt").and_then(|v| v.as_bool()).unwrap_or(false),
                );
                if let Some(prev) = seen.insert(sig.clone(), action.clone()) {
                    panic!(
                        "Duplicate Tools shortcut {:?} bound to both {} and {}",
                        sig, prev, action
                    );
                }
            }
        }
        assert_eq!(
            seen.get(&("d".into(), false, false, false)).map(String::as_str),
            Some("penTool")
        );
        assert_eq!(
            seen.get(&("b".into(), false, false, false)).map(String::as_str),
            Some("boundaryTool")
        );
    }

    #[test]
    fn toggle_path_open_and_close_preserves_custom_fill_pinned_colour_and_stroke_state() {
        let project = Project::new(
            "Toggle Path Style".to_owned(),
            Viewport {
                width: 1440,
                height: 900,
            },
            Appearance::Light,
        )
        .unwrap();
        let mut session = Session::new(project).unwrap();
        let page_id = session.project().pages[0].id;
        let size_id = session.project().pages[0].sizes[0].id;

        // 1. Add a project colour pin "#f1269b".
        let pin = desegnos_core::ColourStyle {
            id: uuid::Uuid::new_v4(),
            name: "Brand Pink".to_owned(),
            value: "#f1269b".to_owned(),
        };
        let pin_id = pin.id;
        session
            .execute(
                session.project().revision,
                Command::AddColourStyle { style: pin },
            )
            .unwrap();

        // 2. Create a closed, stroke-free path linked to the colour pin.
        let nodes = vec![
            PathNode::corner(40.0, 40.0),
            PathNode::corner(200.0, 40.0),
            PathNode::corner(120.0, 180.0),
        ];
        let (rect, vp) = VectorPath::from_world_nodes(&nodes, true).unwrap();
        let mut shape = empty_element(ElementKind::Path { path: vp }, rect);
        shape.style.fill = Some("#f1269b".to_owned());
        shape.style.references.fill = Some(pin_id);
        shape.style.stroke.color = None;
        shape.style.stroke.width = 0.0;
        let shape_id = shape.id;

        session
            .execute(
                session.project().revision,
                Command::InsertElements {
                    page_id,
                    parent_id: None,
                    index: 0,
                    elements: vec![shape],
                    size_id: Some(size_id),
                    picture_data_uri: None,
                },
            )
            .unwrap();

        // 3. Open path: must keep fill, pin reference, and stroke-free state intact.
        let open_patch = patch_for_toggle_vector_path_closed(
            session.project().element(shape_id).unwrap().1,
            size_id,
        )
        .unwrap();
        assert!(open_patch.style.is_none(), "opening a path must not mutate style");
        session
            .execute(
                session.project().revision,
                Command::UpdateElements {
                    page_id,
                    patches: vec![open_patch],
                },
            )
            .unwrap();
        let el_open = session.project().element(shape_id).unwrap().1;
        assert!(matches!(&el_open.kind, ElementKind::Path { path } if !path.closed));
        assert_eq!(el_open.style.references.fill, Some(pin_id));
        assert_eq!(el_open.style.fill.as_deref(), Some("#f1269b"));
        assert!(el_open.style.stroke.color.is_none() && el_open.style.stroke.width == 0.0);

        // 4. Update the colour pin while the path is open.
        session
            .execute(
                session.project().revision,
                Command::UpdateColourStyle {
                    style: desegnos_core::ColourStyle {
                        id: pin_id,
                        name: "Brand Pink".to_owned(),
                        value: "#22c55e".to_owned(),
                    },
                },
            )
            .unwrap();

        // 5. Close path: restores updated pin colour and stays stroke-free.
        let close_patch = patch_for_toggle_vector_path_closed(
            session.project().element(shape_id).unwrap().1,
            size_id,
        )
        .unwrap();
        assert!(close_patch.style.is_none(), "reclosing with preserved fill must not overwrite fill");
        session
            .execute(
                session.project().revision,
                Command::UpdateElements {
                    page_id,
                    patches: vec![close_patch],
                },
            )
            .unwrap();
        let el_closed = session.project().element(shape_id).unwrap().1;
        assert!(matches!(&el_closed.kind, ElementKind::Path { path } if path.closed));
        assert_eq!(el_closed.style.references.fill, Some(pin_id));
        let mut resolved_closed = el_closed.style.clone();
        session.project().styles.resolve(&mut resolved_closed);
        assert_eq!(resolved_closed.fill.as_deref(), Some("#22c55e"));
        assert!(el_closed.style.stroke.color.is_none() && el_closed.style.stroke.width == 0.0);

        // 6. One Undo reopens the path cleanly.
        session.undo().unwrap();
        let el_undone = session.project().element(shape_id).unwrap().1;
        assert!(matches!(&el_undone.kind, ElementKind::Path { path } if !path.closed));
        assert_eq!(el_undone.style.references.fill, Some(pin_id));

        // 7. A closed outline-only vector (Fill: None, 6px pink stroke) stays unfilled across Open -> Close.
        let (outline_rect, outline_vp) = VectorPath::from_world_nodes(&nodes, true).unwrap();
        let mut outline_el = empty_element(ElementKind::Path { path: outline_vp }, outline_rect);
        outline_el.style.fill = None;
        outline_el.style.stroke.color = Some("#f1269b".to_owned());
        outline_el.style.stroke.width = 6.0;
        let open_outline = patch_for_toggle_vector_path_closed(&outline_el, size_id).unwrap();
        assert!(open_outline.style.is_none());
        if let Some(p) = open_outline.path {
            outline_el.kind = ElementKind::Path { path: p };
        }
        let close_outline = patch_for_toggle_vector_path_closed(&outline_el, size_id).unwrap();
        assert!(
            close_outline.style.is_none(),
            "closing an outline-only stroked shape must preserve Fill: None"
        );
        assert!(matches!(close_outline.path, Some(p) if p.closed));

        // 8. A path drawn open (Fill: None, 2px #111111 stroke) closes cleanly without overwriting Fill: None.
        let (open_rect, open_vp) = VectorPath::from_world_nodes(&nodes, false).unwrap();
        let open_el = empty_element(ElementKind::Path { path: open_vp }, open_rect);
        let close_drawn_open = patch_for_toggle_vector_path_closed(&open_el, size_id).unwrap();
        assert!(close_drawn_open.style.is_none());
        assert!(matches!(close_drawn_open.path, Some(p) if p.closed));

        // 9. Only a completely unstyled open path (neither fill nor stroke) receives a fallback fill on close.
        let mut invisible_open = open_el;
        invisible_open.style.stroke.color = None;
        invisible_open.style.stroke.width = 0.0;
        let close_invisible = patch_for_toggle_vector_path_closed(&invisible_open, size_id).unwrap();
        assert_eq!(
            close_invisible.style.as_ref().and_then(|s| s.fill.as_deref()),
            Some("#d9d9d9")
        );
    }
}
