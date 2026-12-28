use super::{input_router::VectorDrawHandleDrag, *};
use desegnos_core::{ElementKind, ElementPatch, PathNode, Rect, VectorPath, VectorHandleMode, empty_element};
use gpui::{Modifiers, PathBuilder, Pixels, Point, point, px};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum NodeDragTarget {
    Anchor(usize),
    InHandle(usize),
    OutHandle(usize),
    ConvertAnchor { index: usize, dragged: bool },
    Segment { index:usize,t:f64,grab:[f64;2] },
    Marquee,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PenHoverKind {
    AnchorDrag,
    SegmentInsert,
    SelectPath,
}

#[derive(Clone, Debug)]
pub(super) struct PenHoverCue {
    pub(super) kind: PenHoverKind,
    pub(super) nodes: Vec<PathNode>,
    pub(super) closed: bool,
    pub(super) point: Option<[f64; 2]>,
}

type AnchorKey=(usize,usize); // contour, anchor index
#[derive(Clone,Debug,Default,PartialEq)]
pub(super) struct PointSelection {
    pub(super) anchors:BTreeSet<AnchorKey>,
    modes:BTreeMap<AnchorKey,VectorHandleMode>,
    marquee:Option<Rect>,
}
impl PointSelection {
    pub(super) fn single(index:usize)->Self{Self{anchors:BTreeSet::from([(0,index)]),..Self::default()}}
    fn select_only(&mut self,key:AnchorKey){self.anchors.clear();self.anchors.insert(key);}
    fn explicit_modes(&self)->desegnos_core::VectorHandleModes{self.modes.iter().map(|(&(c,i),&m)|(c,i,m)).collect()}
    fn load_modes(&mut self,modes:desegnos_core::VectorHandleModes){self.modes=modes.into_iter().map(|(c,i,m)|((c,i),m)).collect();}
    fn mode(&self,key:AnchorKey,node:&PathNode)->VectorHandleMode{self.modes.get(&key).copied().unwrap_or_else(||infer_handle_mode(node))}
}
fn active_contour(compound:&Option<(usize,Vec<Vec<PathNode>>)>) -> usize {compound.as_ref().map_or(0,|(i,_)|*i)}
fn contour_nodes<'a>(nodes:&'a [PathNode],compound:&'a Option<(usize,Vec<Vec<PathNode>>)>,contour:usize)->Option<&'a [PathNode]>{
    if contour==active_contour(compound){Some(nodes)}else{compound.as_ref()?.1.get(contour).map(Vec::as_slice)}
}
fn contour_nodes_mut<'a>(nodes:&'a mut Vec<PathNode>,compound:&'a mut Option<(usize,Vec<Vec<PathNode>>)>,contour:usize)->Option<&'a mut Vec<PathNode>>{
    if contour==active_contour(compound){Some(nodes)}else{compound.as_mut()?.1.get_mut(contour)}
}
fn contour_count(compound:&Option<(usize,Vec<Vec<PathNode>>)>) -> usize {compound.as_ref().map_or(1,|(_,all)|all.len())}
fn retain_valid_selection(selection:&mut PointSelection,nodes:&[PathNode],compound:&Option<(usize,Vec<Vec<PathNode>>)>) {
    let valid=|(c,i):&AnchorKey|contour_nodes(nodes,compound,*c).is_some_and(|n|*i<n.len());
    selection.anchors.retain(valid);selection.modes.retain(|k,_|valid(k));selection.marquee=None;
}
fn infer_handle_mode(node:&PathNode)->VectorHandleMode{
    let (Some(a),Some(b))=(node.in_handle,node.out_handle)else{return VectorHandleMode::Disconnected};
    let a=[a[0]-node.x,a[1]-node.y];let b=[b[0]-node.x,b[1]-node.y];
    let la=a[0].hypot(a[1]);let lb=b[0].hypot(b[1]);
    if la<1e-9||lb<1e-9{return VectorHandleMode::Disconnected}
    if (a[0]*b[1]-a[1]*b[0]).abs()>1e-6*la*lb||a[0]*b[0]+a[1]*b[1]>=0.{return VectorHandleMode::Disconnected}
    if (la-lb).abs()<=1e-6*la.max(lb){VectorHandleMode::Mirrored}else{VectorHandleMode::AngleOnly}
}
fn apply_coupled_handle(node:&mut PathNode,outgoing:bool,to:[f64;2],mode:VectorHandleMode){
    let (changed,opposite)=if outgoing{(&mut node.out_handle,&mut node.in_handle)}else{(&mut node.in_handle,&mut node.out_handle)};
    let anchor=[node.x,node.y];let old=*opposite;*changed=Some(to);
    if mode==VectorHandleMode::Disconnected{return}
    let Some(other)=old else{return};
    let dx=to[0]-anchor[0];let dy=to[1]-anchor[1];let len=dx.hypot(dy);
    if mode==VectorHandleMode::Mirrored{*opposite=Some([anchor[0]-dx,anchor[1]-dy]);}
    else if len>1e-9{let old_len=(other[0]-anchor[0]).hypot(other[1]-anchor[1]);*opposite=Some([anchor[0]-dx*old_len/len,anchor[1]-dy*old_len/len]);}
}
fn translated_node(mut node:PathNode,dx:f64,dy:f64)->PathNode{
    node.x+=dx;node.y+=dy;
    for p in [&mut node.in_handle,&mut node.out_handle].into_iter().flatten(){p[0]+=dx;p[1]+=dy;}
    node
}
fn bend_segment(nodes:&mut [PathNode],baseline:&[PathNode],index:usize,t:f64,delta:[f64;2],selection:&PointSelection,contour:usize){
    let n=baseline.len();if n<2||index>=n{return}
    let next=(index+1)%n;let a=baseline[index];let b=baseline[next];
    let p=[a.x,a.y];let q=[b.x,b.y];
    let (h1,h2)=if a.out_handle.is_none()&&b.in_handle.is_none(){(lerp2(p,q,1./3.),lerp2(p,q,2./3.))}
        else{(a.out_handle.unwrap_or(p),b.in_handle.unwrap_or(q))};
    let w1=3.*(1.-t)*(1.-t)*t;let w2=3.*(1.-t)*t*t;let den=w1*w1+w2*w2;
    if den<1e-10{return}
    let move_by=|h:[f64;2],w:f64|[h[0]+delta[0]*w/den,h[1]+delta[1]*w/den];
    // Recompute from frozen press geometry on every motion. No cumulative
    // drift, no insertion, and neighboring tangents obey their coupling.
    nodes[index]=a;nodes[next]=b;
    if delta[0].abs()+delta[1].abs()<1e-9{return}
    apply_coupled_handle(&mut nodes[index],true,move_by(h1,w1),selection.mode((contour,index),&a));
    apply_coupled_handle(&mut nodes[next],false,move_by(h2,w2),selection.mode((contour,next),&b));
}
#[derive(Clone, Debug)]
pub(super) enum VectorEditMode {
    /// Drawing a new custom vector shape (Pen tool).
    DrawPen {
        page_id: Option<Uuid>,
        size_id: Option<Uuid>,
        boundary_origin: (f64, f64),
        nodes: Vec<PathNode>,
        history: super::undo_router::DraftHistory<Vec<PathNode>>,
        cursor: Option<(f64, f64)>,
        shift_held: bool,
        /// Hovered existing Path/Line cue when `nodes` is empty (clicking edits that path).
        hover_target: Option<PenHoverCue>,
        /// Active snap guide coordinates `[x, y]` for visual feedback while placing points.
        snap_guides: [Option<f64>; 2],
    },
    /// Drawing a closed clip outline onto a selected element (`Insert → Shape → Clip Shape`).
    DrawClip {
        page_id: Uuid,
        size_id: Uuid,
        element_id: Uuid,
        element_rect: Rect,
        nodes: Vec<PathNode>,
        history: super::undo_router::DraftHistory<Vec<PathNode>>,
        cursor: Option<(f64, f64)>,
        shift_held: bool,
        snap_guides: [Option<f64>; 2],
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
        document_quad: Option<super::scene_quad::SceneQuad>,
        rotation: f64,
        flip_x: bool,
        flip_y: bool,
        nodes: Vec<PathNode>,
        // Other contours are real world-space anchors; active contour lives in nodes.
        compound: Option<(usize,Vec<Vec<PathNode>>)>,
        closed: bool,
        point_selection: PointSelection,
        /// True when the pointer hovers an anchor or Bézier handle.
        hover_node: bool,
        /// Hovered point on a segment `(seg_index, t, world_xy)` for click-to-insert.
        hover_segment: Option<(usize, f64, [f64; 2])>,
        /// Active snap guide coordinates `[x, y]` while dragging an anchor.
        snap_guides: [Option<f64>; 2],
        dirty: bool,
    },
}

const CLOSE_SNAP_PX: f64 = 12.0;
const HANDLE_HIT_PX: f64 = 9.0;
const SEGMENT_HIT_PX: f64 = 8.0;
const DRAW_HANDLE_DEADZONE_PX: f64 = 8.0;
const CONVERT_ANCHOR_DRAG_THRESHOLD_PX: f64 = 3.0;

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

fn apply_draw_handle_drag(
    nodes: &mut [PathNode],
    drag: &VectorDrawHandleDrag,
    position: Point<Pixels>,
    zoom: f64,
    modifiers: Modifiers,
) -> Option<(f64, f64)> {
    let node = if drag.was_closing {
        nodes.first_mut()
    } else {
        nodes.last_mut()
    }?;
    // The anchor may have snapped away from the cursor. The pull starts at the
    // physical press point and its first eight screen pixels contribute no curve.
    let dx = f64::from(position.x) - f64::from(drag.press_screen_pos.x);
    let dy = f64::from(position.y) - f64::from(drag.press_screen_pos.y);
    let distance = dx.hypot(dy);
    let anchor = (node.x, node.y);
    let out = (distance > DRAW_HANDLE_DEADZONE_PX).then(|| {
        let scale = (distance - DRAW_HANDLE_DEADZONE_PX) / (distance * zoom);
        let point = (anchor.0 + dx * scale, anchor.1 + dy * scale);
        let point = if modifiers.shift {
            constrain_angle_45(anchor, point)
        } else {
            point
        };
        [point.0, point.1]
    });
    node.out_handle = if drag.was_closing && out.is_none() {
        // A short close gesture must preserve the curve of the first segment.
        drag.prev_nodes.first().and_then(|node| node.out_handle)
    } else {
        out
    };
    node.in_handle = if modifiers.alt && drag.was_closing {
        // On closure, an independent pull leaves the existing incoming handle alone.
        drag.prev_nodes.first().and_then(|node| node.in_handle)
    } else if modifiers.alt {
        None
    } else {
        out.map(|[x, y]| [2.0 * anchor.0 - x, 2.0 * anchor.1 - y])
    };
    Some(out.map(|[x, y]| (x, y)).unwrap_or(anchor))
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

/// Finds the closest point on any path segment within `max_screen_dist` screen pixels.
fn closest_point_on_path_within(
    nodes: &[PathNode],
    closed: bool,
    target: (f64, f64),
    zoom: f64,
    max_screen_dist: f64,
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
            if dist <= max_screen_dist && best.is_none_or(|b| dist < b.0) {
                best = Some((dist, i, t, pt));
            }
        } else {
            let c1 = a.out_handle.unwrap_or([a.x, a.y]);
            let c2 = b.in_handle.unwrap_or([b.x, b.y]);
            // Adaptive subdivision based on control-polygon length in screen pixels,
            // testing true point-to-segment distance on each chord so long curves have zero gaps.
            let poly_len = (c1[0] - a.x).hypot(c1[1] - a.y)
                + (c2[0] - c1[0]).hypot(c2[1] - c1[1])
                + (b.x - c2[0]).hypot(b.y - c2[1]);
            let steps = ((poly_len * zoom.max(0.05) / 4.0).ceil() as usize).clamp(24, 256);
            let mut prev_t = 0.0_f64;
            let mut prev = [a.x, a.y];
            for step in 1..=steps {
                let curr_t = (step as f64) / (steps as f64);
                let curr = cubic_point([a.x, a.y], c1, c2, [b.x, b.y], curr_t);
                let dx = curr[0] - prev[0];
                let dy = curr[1] - prev[1];
                let len_sq = dx * dx + dy * dy;
                let frac = if len_sq > 1e-9 {
                    (((target.0 - prev[0]) * dx + (target.1 - prev[1]) * dy) / len_sq)
                        .clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let t = (prev_t + (curr_t - prev_t) * frac).clamp(0.02, 0.98);
                let pt = cubic_point([a.x, a.y], c1, c2, [b.x, b.y], t);
                let dist = screen_dist(target, (pt[0], pt[1]), zoom);
                if dist <= max_screen_dist && best.is_none_or(|b| dist < b.0) {
                    best = Some((dist, i, t, pt));
                }
                prev_t = curr_t;
                prev = curr;
            }
        }
    }
    best.map(|(_, seg, t, pt)| (seg, t, pt))
}

/// Finds the closest point on any path segment within `SEGMENT_HIT_PX` screen pixels.
fn closest_point_on_path(
    nodes: &[PathNode],
    closed: bool,
    target: (f64, f64),
    zoom: f64,
) -> Option<(usize, f64, [f64; 2])> {
    closest_point_on_path_within(nodes, closed, target, zoom, SEGMENT_HIT_PX)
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

fn line_to_vector_path() -> VectorPath {
    VectorPath {
        nodes: vec![PathNode::corner(0.0, 0.5), PathNode::corner(1.0, 0.5)],
        closed: false,
    }
}

fn style_has_visible_fill(style: &desegnos_core::ElementStyle) -> bool {
    style.references.fill.is_some()
        || style
            .fill
            .as_deref()
            .is_some_and(|f| !f.trim().is_empty() && !f.eq_ignore_ascii_case("transparent"))
}

fn point_in_closed_path(nodes: &[PathNode], pt: (f64, f64)) -> bool {
    if nodes.len() < 2 {
        return false;
    }
    let mut poly: Vec<[f64; 2]> = Vec::with_capacity(nodes.len() * 4);
    for i in 0..nodes.len() {
        let a = nodes[i];
        let b = nodes[(i + 1) % nodes.len()];
        poly.push([a.x, a.y]);
        if a.out_handle.is_some() || b.in_handle.is_some() {
            let c1 = a.out_handle.unwrap_or([a.x, a.y]);
            let c2 = b.in_handle.unwrap_or([b.x, b.y]);
            for step in 1..12 {
                let t = f64::from(step) / 12.0;
                poly.push(cubic_point([a.x, a.y], c1, c2, [b.x, b.y], t));
            }
        }
    }
    let mut inside = false;
    let n = poly.len();
    let mut j = n - 1;
    for i in 0..n {
        let yi = poly[i][1];
        let yj = poly[j][1];
        if (yi > pt.1) != (yj > pt.1) {
            let x_int = poly[i][0] + (pt.1 - yi) * (poly[j][0] - poly[i][0]) / (yj - yi);
            if pt.0 < x_int {
                inside = !inside;
            }
        }
        j = i;
    }
    inside
}

/// Geometry-accurate hit test for Pen/Points editing of existing `Path` and `Line` shapes.
/// Matches nodes or stroke segments within screen tolerance, and only matches the interior of
/// closed paths that actually have a visible fill (so clicking empty space inside an open V-shaped
/// or unfilled path starts a new path instead of hijacking into Edit Points).
fn hit_test_pen_editable_path(
    unrotated_rect: Rect,
    kind: &ElementKind,
    style: &desegnos_core::ElementStyle,
    rotation: f64,
    world: (f64, f64),
    zoom: f64,
) -> Option<PenHoverCue> {
    let (vp, closed) = match kind {
        ElementKind::Path { path } => (path.clone(), path.closed),
        ElementKind::Line => (line_to_vector_path(), false),
        _ => return None,
    };
    let visual_nodes = transform_nodes_to_visual(
        vp.to_world_nodes(unrotated_rect),
        unrotated_rect,
        rotation,
        style.flip_x,
        style.flip_y,
    );
    hit_test_pen_visual_nodes(visual_nodes, closed, style, world, zoom)
}

fn hit_test_pen_visual_nodes(
    visual_nodes: Vec<PathNode>, closed: bool, style: &desegnos_core::ElementStyle,
    world: (f64, f64), zoom: f64,
) -> Option<PenHoverCue> {
    if visual_nodes.is_empty() {
        return None;
    }
    if let Some(pt) = visual_nodes
        .iter()
        .find(|n| screen_dist(world, (n.x, n.y), zoom) <= HANDLE_HIT_PX)
        .map(|n| [n.x, n.y])
    {
        return Some(PenHoverCue {
            kind: PenHoverKind::AnchorDrag,
            nodes: visual_nodes,
            closed,
            point: Some(pt),
        });
    }
    let stroke_tol = SEGMENT_HIT_PX.max(style.stroke.width * 0.5 * zoom + 2.0);
    if let Some((_, _, pt)) =
        closest_point_on_path_within(&visual_nodes, closed, world, zoom, stroke_tol)
    {
        return Some(PenHoverCue {
            kind: PenHoverKind::SegmentInsert,
            nodes: visual_nodes,
            closed,
            point: Some(pt),
        });
    }
    if closed && style_has_visible_fill(style) && point_in_closed_path(&visual_nodes, world) {
        return Some(PenHoverCue {
            kind: PenHoverKind::SelectPath,
            nodes: visual_nodes,
            closed,
            point: None,
        });
    }
    None
}

fn hit_contains_vector_shape(rect: Rect, kind: &ElementKind, world: (f64, f64), zoom: f64) -> bool {
    let pad = if *kind == ElementKind::Line {
        (8.0 / zoom.max(0.05)).max(4.0)
    } else {
        (4.0 / zoom.max(0.05)).max(2.0)
    };
    world.0 >= rect.x - pad
        && world.0 <= rect.x + rect.width + pad
        && world.1 >= rect.y - pad
        && world.1 <= rect.y + rect.height + pad
}

fn sync_edit_nodes_from_project(
    project: &Project,
    history_pos: usize,
    has_active_drag: bool,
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
        point_selection,
        compound,
        hover_segment,
        dirty,
        ..
    }) = mode.as_mut()
    else {
        return;
    };
    if has_active_drag || *dirty {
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
        .and_then(|size| find_element_world_rect(&size.elements(), *element_id, (size.x, size.y)))
        .and_then(|(el, world_rect, p_origin)| {
            let (vp, is_closed) = if *is_clip {
                (el.style.clip_path.clone()?, true)
            } else {
                match &el.kind {
                    ElementKind::Path { path } => (path.clone(), path.closed),
                    ElementKind::Line => (line_to_vector_path(), false),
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
    retain_valid_selection(point_selection,nodes,compound);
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

fn map_document_nodes(
    nodes: &[PathNode], transform: impl Fn((f64, f64)) -> (f64, f64),
) -> Vec<PathNode> {
    nodes.iter().map(|node| {
        let (x, y) = transform((node.x, node.y));
        let map_handle = |[x, y]: [f64; 2]| {
            let (x, y) = transform((x, y));
            [x, y]
        };
        PathNode { x, y, in_handle: node.in_handle.map(map_handle), out_handle: node.out_handle.map(map_handle) }
    }).collect()
}

fn document_vector_world_nodes(path: &VectorPath, quad: super::scene_quad::SceneQuad) -> Vec<PathNode> {
    map_document_nodes(&path.to_world_nodes(quad.local_rect()), |(x, y)| quad.map_local_point(x, y))
}

fn document_reframe_rect(
    quad: super::scene_quad::SceneQuad, next: Rect,
) -> Rect {
    let [sa, sb, sc, sd] = quad.self_linear;
    let (ox, oy) = quad.origin_frac;
    let rx = (next.width - quad.local_size.0) * ox;
    let ry = (next.height - quad.local_size.1) * oy;
    Rect {
        x: sa * (next.x + rx) + sc * (next.y + ry) - rx,
        y: sb * (next.x + rx) + sd * (next.y + ry) - ry,
        ..next
    }
}

impl AppView {
    /// Resynchronizes active `EditNodes` point/handle state whenever the project
    /// revision or undo/redo history position changes so visible handles stay
    /// accurate and later drags never reapply undone moves.
    fn document_vector_source(&self, page: Uuid, size: Uuid, id: Uuid) -> Option<(desegnos_core::SharedPageCode, f64)> {
        let layout = self.session.project().page(page).ok()?.size(size)?;
        let code = layout.document_source()?;
        code.layer_index().ok()?.get(id).is_some()
            .then(|| (code.clone(), f64::from(layout.width)))
    }

    fn apply_document_vector_code(
        &mut self, page_id: Uuid, size_id: Uuid, code: desegnos_core::Result<desegnos_core::PageCode>,
        cx: &mut Context<Self>,
    ) {
        match code {
            Ok(code) => {
                if let Some(before) = self.session.project().page(page_id).ok()
                    .and_then(|page| page.size(size_id)).and_then(|layout| layout.document_source())
                {
                    let command = desegnos_core::document_vector_command(page_id, size_id, before, code);
                    self.execute(command, cx);
                }
            }
            Err(error) => self.set_notice(&error.to_string(), true, cx),
        }
    }

    pub(super) fn sync_vector_edit_from_project(&mut self) {
        let history_pos = self.session.history().position;
        let document_target = match &self.vector_edit {
            Some(VectorEditMode::EditNodes {
                page_id, size_id, element_id, is_clip, synced_revision, synced_history_pos,
                dirty, document_quad, ..
            }) if !*dirty && !self.input_router.vector_node_drag().is_some()
                && (*synced_revision != self.session.project().revision || *synced_history_pos != history_pos
                    || (document_quad.is_some() && *document_quad != self.cef_canvas.live_quad((*page_id, *size_id), *element_id)))
                => Some((*page_id, *size_id, *element_id, *is_clip)),
            _ => None,
        };
        if let Some((page, size, id, is_clip)) = document_target
            && let Some((code, _)) = self.document_vector_source(page, size, id)
        {
            if !is_clip && desegnos_core::document_parametric_shape(&code,id).is_some(){
                self.vector_edit=None;self.tool="select";return;
            }
            let compound_paths=(!is_clip).then(||desegnos_core::document_compound_paths(&code,id).ok().flatten()).flatten();
            let path = if let Some(paths)=&compound_paths {Ok(paths.first().cloned())} else if is_clip {
                desegnos_core::document_vector_path(&code, id, desegnos_core::DocumentVector::Clip)
            } else {
                desegnos_core::document_vector_path(&code, id, desegnos_core::DocumentVector::Pen)
                    .and_then(|path| if path.is_some() { Ok(path) } else { desegnos_core::document_vector_line(&code, id) })
            }.ok().flatten();
            let Some(path) = path else { self.vector_edit = None; return };
            let Some(quad) = self.cef_canvas.live_quad((page, size), id) else { return };
            if quad.visual_matrix().inverse().is_none() { self.vector_edit = None; return; }
            let rect = quad.aabb();
            if let Some(VectorEditMode::EditNodes {
                element_rect, nodes, closed, point_selection, hover_segment, compound,
                synced_revision, synced_history_pos, document_quad, ..
            }) = self.vector_edit.as_mut() {
                *element_rect = rect;
                *nodes = document_vector_world_nodes(&path, quad);
                if let Some(paths)=compound_paths{
                    let active=compound.as_ref().map_or(0,|(i,_)|*i).min(paths.len().saturating_sub(1));
                    let mut world=paths.iter().map(|p|document_vector_world_nodes(p,quad)).collect::<Vec<_>>();
                    *nodes=std::mem::take(&mut world[active]);
                    *compound=Some((active,world));
                }else{*compound=None;}
                *document_quad = Some(quad);
                *closed = path.closed;
                point_selection.load_modes(desegnos_core::document_vector_handle_modes(&code,id,is_clip).unwrap_or_default());
                retain_valid_selection(point_selection,nodes,compound);
                *hover_segment = None;
                *synced_revision = self.session.project().revision;
                *synced_history_pos = history_pos;
            }
            return;
        }
        if let Some(VectorEditMode::EditNodes { page_id, size_id, element_id, .. }) = &self.vector_edit
            && self.document_vector_source(*page_id, *size_id, *element_id).is_some()
        {
            return;
        }
        sync_edit_nodes_from_project(
            self.session.project(),
            history_pos,
            self.input_router.vector_node_drag().is_some(),
            &mut self.vector_edit,
        );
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
        if let Some((code, width)) = self.document_vector_source(target.0, target.2, target.1) {
            if let Ok(Some(mut path)) = desegnos_core::document_vector_path(&code, target.1, desegnos_core::DocumentVector::Pen) {
                if !path.closed && path.nodes.len() < 3 {
                    self.set_notice("A closed shape needs at least 3 points.", false, cx);
                    return;
                }
                if let Some(quad) = self.cef_canvas.live_quad((target.0, target.2), target.1) {
                    path.closed = !path.closed;
                    let rect = quad.aabb();
                    self.apply_document_vector_code(target.0, target.2,
                        desegnos_core::update_document_pen(&code, target.1, rect, rect, &path, width), cx);
                }
            }
            return;
        }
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
        self.prepare_mode_or_tool_transition(cx);
        self.panel = None;
        self.cache.remove("insert-kind");
        self.cache.remove("insert-sub");
        let sel = self.selection();
        if sel.len() == 1 && sel[0].editable && !self.request_locks_layer(sel[0].page, sel[0].size, sel[0].element.id) {
            let hit = &sel[0];
            let target = (hit.page, hit.element.id, hit.size);
            if matches!(hit.element.kind, ElementKind::Path { .. } | ElementKind::Line) {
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
        let zoom = self.camera[2];
        self.hits
            .iter()
            .rev()
            .find(|h| {
                h.editable
                    && h.painted
                    && !self.request_locks_layer(h.page, h.size, h.element.id)
                    && (matches!(h.element.kind, ElementKind::Path { .. } | ElementKind::Line)
                        || h.element.style.clip_path.is_some())
                    && if matches!(h.element.kind, ElementKind::Path { .. } | ElementKind::Line) {
                        // Always enforce zoom-scaled stroke/anchor hit-testing for Path/Line
                        // even when CEF browser_hit reports the enclosing <svg> bounding box (DES-261).
                        self.hit_test_pen_view(h, world, zoom).is_some()
                    } else {
                        browser_hit.map_or_else(
                            || {
                                let r = self.effective_hit_rect(h);
                                hit_contains_vector_shape(r, &h.element.kind, world, zoom)
                            },
                            |hit| hit == Some((h.page, h.element.id, h.size)),
                        )
                    }
            })
            .map(|h| {
                let is_clip = !matches!(h.element.kind, ElementKind::Path { .. } | ElementKind::Line);
                ((h.page, h.element.id, h.size), is_clip)
            })
    }

    pub(super) fn hit_test_pen_view(&self, hit: &Hit, world: (f64, f64), zoom: f64) -> Option<PenHoverCue> {
        if self.is_document_hit(hit) {
            let quad = self.cef_canvas.live_quad((hit.page, hit.size), hit.element.id)?;
            if hit.element.meta.document_compound{
                let (code,_)=self.document_vector_source(hit.page,hit.size,hit.element.id)?;
                let paths=desegnos_core::document_compound_paths(&code,hit.element.id).ok().flatten()?;
                let worlds=paths.iter().map(|p|document_vector_world_nodes(p,quad)).collect::<Vec<_>>();
                // All contour handles/segments take precedence over the even-odd filled region.
                let mut interior=None;let mut inside=false;
                for nodes in worlds{
                    let contains=point_in_closed_path(&nodes,world);
                    inside^=contains;
                    if let Some(cue)=hit_test_pen_visual_nodes(nodes,true,&hit.element.style,world,zoom){
                        if cue.kind!=PenHoverKind::SelectPath{return Some(cue)}
                        if contains{interior=Some(cue)}
                    }
                }
                return if inside{interior}else{None};
            }
            let path = match &hit.element.kind {
                ElementKind::Path { path } => path.clone(),
                ElementKind::Line => {
                    let (code, _) = self.document_vector_source(hit.page, hit.size, hit.element.id)?;
                    desegnos_core::document_vector_line(&code, hit.element.id).ok().flatten()?
                }
                _ => return None,
            };
            return hit_test_pen_visual_nodes(
                document_vector_world_nodes(&path, quad), path.closed, &hit.element.style, world, zoom,
            );
        }
        hit_test_pen_editable_path(
            self.unrotated_world_rect_for(hit), &hit.element.kind, &hit.element.style,
            hit.element.rotation, world, zoom,
        )
    }

    fn hover_pen_editable_target_at(
        &self,
        world: (f64, f64),
        zoom: f64,
    ) -> Option<((Uuid, Uuid, Uuid), PenHoverCue)> {
        self.hits.iter().rev().find_map(|h| {
            if !(h.editable
                && h.painted
                && !self.request_locks_layer(h.page, h.size, h.element.id)
                && matches!(h.element.kind, ElementKind::Path { .. } | ElementKind::Line))
            {
                return None;
            }
            let cue = self.hit_test_pen_view(h, world, zoom)?;
            Some(((h.page, h.element.id, h.size), cue))
        })
    }

    fn pick_pen_editable_target_at(
        &self,
        world: (f64, f64),
        zoom: f64,
    ) -> Option<(Uuid, Uuid, Uuid)> {
        self.hover_pen_editable_target_at(world, zoom)
            .map(|(target, _)| target)
    }

    pub(super) fn begin_pen_tool(&mut self, cx: &mut Context<Self>) {
        self.prepare_mode_or_tool_transition(cx);
        self.panel = None;
        self.cache.remove("insert-kind");
        self.cache.remove("insert-sub");
        self.set_tool("pen");
        self.vector_edit = Some(VectorEditMode::DrawPen {
            page_id: None,
            size_id: None,
            boundary_origin: (0.0, 0.0),
            nodes: Vec::new(),
            history: Default::default(),
            cursor: None,
            shift_held: false,
            hover_target: None,
            snap_guides: [None, None],
        });
        cx.notify();
    }

    pub(super) fn begin_clip_shape_tool(&mut self, cx: &mut Context<Self>) {
        self.prepare_mode_or_tool_transition(cx);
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
            history: Default::default(),
            cursor: None,
            shift_held: false,
            snap_guides: [None, None],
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
        let is_document = self.is_document_hit(hit);
        let document_quad = is_document.then(|| self.cef_canvas.live_quad((hit.page, hit.size), hit.element.id))
            .flatten().filter(|quad| quad.visual_matrix().inverse().is_some());
        if is_document && document_quad.is_none() {
            self.set_notice("This layer has no measurable shape yet.", false, cx);
            return;
        }
        let conversion=if !is_clip && hit.element.meta.document_parametric.is_some(){
            let Some((code,_))=self.document_vector_source(hit.page,hit.size,hit.element.id)else{return};
            match desegnos_core::convert_document_parametric_shape(&code,hit.element.id){
                Ok(next)=>Some(desegnos_core::document_vector_command(hit.page,hit.size,&code,next)),
                Err(error)=>{self.set_notice(&error.to_string(),true,cx);return;}
            }
        }else{None};
        let (vp, closed) = if is_clip {
            let Some(clip) = hit.element.style.clip_path.clone() else {
                return;
            };
            (clip, true)
        } else {
            match &hit.element.kind {
                ElementKind::Path { path } => (path.clone(), path.closed),
                ElementKind::Line => {
                    let path = self.document_vector_source(hit.page, hit.size, hit.element.id)
                        .and_then(|(code, _)| desegnos_core::document_vector_line(&code, hit.element.id).ok().flatten())
                        .unwrap_or_else(line_to_vector_path);
                    (path, false)
                },
                _ => return,
            }
        };
        let unrotated = self.unrotated_world_rect_for(hit);
        let rotation = hit.element.rotation;
        let flip_x = hit.element.style.flip_x;
        let flip_y = hit.element.style.flip_y;
        let world_nodes = if let Some(quad) = document_quad {
            document_vector_world_nodes(&vp, quad)
        } else {
            transform_nodes_to_visual(vp.to_world_nodes(unrotated), unrotated, rotation, flip_x, flip_y)
        };
        let compound=if !is_clip{document_quad.and_then(|quad|self.document_vector_source(hit.page,hit.size,hit.element.id)
            .and_then(|(code,_)|desegnos_core::document_compound_paths(&code,hit.element.id).ok().flatten())
            .map(|paths|{let mut all=paths.iter().map(|p|document_vector_world_nodes(p,quad)).collect::<Vec<_>>();all[0].clear();(0,all)}))}else{None};
        let mut point_selection=PointSelection::single(0);
        if let Some((code,_))=self.document_vector_source(hit.page,hit.size,hit.element.id){
            point_selection.load_modes(desegnos_core::document_vector_handle_modes(&code,hit.element.id,is_clip).unwrap_or_default());
        }
        retain_valid_selection(&mut point_selection,&world_nodes,&compound);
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
            document_quad,
            rotation,
            flip_x,
            flip_y,
            nodes: world_nodes,
            compound,
            closed,
            point_selection,
            hover_node: false,
            hover_segment: None,
            snap_guides: [None, None],
            dirty: false,
        });
        if let Some(command)=conversion{self.execute(command,cx);}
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
        let index = self.insertion_index(page_id, size_id);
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
        if let Some((code, _)) = self.document_vector_source(page_id, size_id, element_id) {
            let Some(quad) = self.cef_canvas.live_quad((page_id, size_id), element_id) else { return; };
            let Some(inverse) = quad.visual_matrix().inverse() else { return; };
            let nodes = map_document_nodes(&nodes, |point| inverse.point(point));
            let Some(path) = VectorPath::normalized_to_rect(&nodes, quad.local_rect(), true) else { return; };
            self.apply_document_vector_code(page_id, size_id,
                desegnos_core::set_document_clip(&code, element_id, Some(&path)), cx);
            self.set_selected_element((page_id, element_id, size_id));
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
            document_quad,
            rotation,
            flip_x,
            flip_y,
            nodes,
            compound,
            point_selection,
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
        let document_quad = *document_quad;
        let nodes_snapshot = if let Some(inverse) = document_quad.and_then(|quad| quad.visual_matrix().inverse()) {
            map_document_nodes(nodes, |point| inverse.point(point))
        } else {
            transform_nodes_from_visual(nodes, element_rect, rotation, flip_x, flip_y)
        };
        let closed = *closed;
        let explicit_modes=point_selection.explicit_modes();
        let compound_paths=compound.as_ref().and_then(|(active,all)| {
            let inverse=document_quad?.visual_matrix().inverse()?;
            Some(all.iter().enumerate().map(|(i,n)|VectorPath{closed:true,nodes:if i==*active{nodes_snapshot.clone()}else{map_document_nodes(n,|p|inverse.point(p))}}).collect::<Vec<_>>())
        });
        if let Some((code, width)) = self.document_vector_source(page_id, size_id, element_id)
            && let Some(quad) = document_quad
        {
            let base = quad.local_rect();
            let next = if let Some(paths)=compound_paths {
                desegnos_core::normalize_compound_paths(&paths).and_then(|(rect,paths)|
                    desegnos_core::update_document_compound(&code,element_id,base,document_reframe_rect(quad,rect),&paths,width))
            }else if is_clip {
                let Some(path) = VectorPath::normalized_to_rect(&nodes_snapshot, base, true) else { return; };
                desegnos_core::set_document_clip(&code, element_id, Some(&path))
            } else {
                let Some((rect, path)) = VectorPath::from_world_nodes(&nodes_snapshot, closed) else { return; };
                desegnos_core::update_document_pen(&code, element_id, base, document_reframe_rect(quad, rect), &path, width)
            };
            let next=next.and_then(|draft|desegnos_core::set_document_vector_handle_modes(&draft,element_id,is_clip,&explicit_modes));
            self.apply_document_vector_code(page_id, size_id, next, cx);
            return;
        }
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

    fn switch_compound_contour(&mut self,world:(f64,f64),zoom:f64)->bool{
        let Some(VectorEditMode::EditNodes{nodes,compound:Some((active,all)),hover_node,hover_segment,dirty,..})=self.vector_edit.as_mut()else{return false};
        if *dirty||hit_test_edit_nodes(nodes,world,zoom).is_some()||closest_point_on_path(nodes,true,world,zoom).is_some(){return false}
        let Some(i)=all.iter().enumerate().find_map(|(i,other)|(i!=*active&&
            (hit_test_edit_nodes(other,world,zoom).is_some()||closest_point_on_path(other,true,world,zoom).is_some())).then_some(i)) else{return false};
        all[*active]=std::mem::take(nodes);*nodes=std::mem::take(&mut all[i]);*active=i;
        *hover_node=false;*hover_segment=None;true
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
        self.switch_compound_contour(raw_world,zoom);
        let shift = e.modifiers.shift;
        let alt = e.modifiers.alt;
        let active_size = match &self.vector_edit {
            Some(VectorEditMode::DrawPen { size_id, nodes, .. }) => (!nodes.is_empty()).then_some(*size_id).flatten()
                .or_else(|| self.boundary_at(raw_world.0, raw_world.1).map(|(_, s)| s.id))
                .or_else(|| self.boundary.map(|(_, s)| s)),
            Some(VectorEditMode::DrawClip { size_id, .. })
            | Some(VectorEditMode::EditNodes { size_id, .. }) => Some(*size_id),
            None => None,
        };
        let exclude_element = match &self.vector_edit {
            Some(VectorEditMode::EditNodes { element_id, .. }) => Some(*element_id),
            _ => None,
        };
        let bypass_snap = alt || e.modifiers.control || e.modifiers.platform;
        let ((wx, wy), snap_guides_hit) = if bypass_snap {
            (raw_world, [None, None])
        } else {
            self.snap_point_with_guides(raw_world, active_size, exclude_element)
        };

        enum Outcome {
            None,
            CommitNow,
        }
        let mut outcome = Outcome::None;
        let boundary_hit = self.boundary_at(wx, wy);

        if matches!(
            &self.vector_edit,
            Some(VectorEditMode::DrawPen { nodes, .. }) if nodes.is_empty()
        ) && let Some(target) = self.pick_pen_editable_target_at(raw_world, zoom)
        {
            self.begin_vector_node_edit(target, false, cx);
            return;
        }

        let mut start_gesture_kind: Option<super::input_router::GestureKind> = None;
        match self.vector_edit.as_mut() {
            Some(VectorEditMode::DrawPen {
                page_id,
                size_id,
                boundary_origin,
                nodes,
                cursor,
                shift_held,
                hover_target,
                snap_guides,
                history,
            }) => {
                *shift_held = shift;
                *hover_target = None;
                *snap_guides = if shift { [None, None] } else { snap_guides_hit };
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
                    start_gesture_kind = Some(super::input_router::GestureKind::VectorDrawHandle(
                        VectorDrawHandleDrag {
                            prev_nodes: nodes.clone(),
                            press_screen_pos: e.position,
                            was_closing: true,
                        },
                    ));
                } else if nodes.last().is_some_and(|last| last.out_handle.is_some()
                    && screen_dist(raw_world, (last.x, last.y), zoom) <= CLOSE_SNAP_PX)
                {
                    let before = nodes.clone();
                    // Clicking the last anchor retracts its outgoing handle (smooth -> straight).
                    nodes.last_mut().expect("checked last node").out_handle = None;
                    history.record(before, nodes);
                } else {
                    // Undo-to-empty retains the prior owner for Redo. A fresh
                    // stroke may instead start in any visible boundary.
                    if nodes.is_empty() {
                        *page_id = None;
                        *size_id = None;
                    }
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
                        let prev_nodes = nodes.clone();
                        nodes.push(PathNode::corner(placed.0, placed.1));
                        start_gesture_kind =
                            Some(super::input_router::GestureKind::VectorDrawHandle(
                                VectorDrawHandleDrag {
                                    prev_nodes,
                                    press_screen_pos: e.position,
                                    was_closing: false,
                                },
                            ));
                    }
                }
            }
            Some(VectorEditMode::DrawClip {
                nodes,
                cursor,
                shift_held,
                history,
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
                    start_gesture_kind = Some(super::input_router::GestureKind::VectorDrawHandle(
                        VectorDrawHandleDrag {
                            prev_nodes: nodes.clone(),
                            press_screen_pos: e.position,
                            was_closing: true,
                        },
                    ));
                } else if nodes.last().is_some_and(|last| last.out_handle.is_some()
                    && screen_dist(raw_world, (last.x, last.y), zoom) <= CLOSE_SNAP_PX)
                {
                    let before = nodes.clone();
                    nodes.last_mut().expect("checked last node").out_handle = None;
                    history.record(before, nodes);
                } else if nodes.len() < 512 {
                    let prev_nodes = nodes.clone();
                    nodes.push(PathNode::corner(placed.0, placed.1));
                    start_gesture_kind = Some(super::input_router::GestureKind::VectorDrawHandle(
                        VectorDrawHandleDrag {
                            prev_nodes,
                            press_screen_pos: e.position,
                            was_closing: false,
                        },
                    ));
                }
            }
            Some(VectorEditMode::EditNodes {
                nodes,compound,closed,point_selection,hover_segment,dirty,..
            }) => {
                let contour=active_contour(compound);
                let snapshot=point_selection.clone();
                let prev_nodes=nodes.clone();let prev_compound=compound.clone();let prev_dirty=*dirty;
                let found=hit_test_edit_nodes(nodes,raw_world,zoom);
                let mut target=None;let mut drag_origin=raw_world;
                if let Some(found)=found{
                    match found{
                        NodeDragTarget::Anchor(i) if e.click_count>=2=>{
                            toggle_node_smooth(nodes,i,*closed);
                            point_selection.select_only((contour,i));
                            point_selection.modes.remove(&(contour,i));
                            *dirty=true;outcome=Outcome::CommitNow;
                        }
                        NodeDragTarget::Anchor(i) if alt=>{
                            point_selection.select_only((contour,i));
                            target=Some(NodeDragTarget::ConvertAnchor{index:i,dragged:false});
                            drag_origin=(nodes[i].x,nodes[i].y);
                        }
                        NodeDragTarget::Anchor(i)=>{
                            let key=(contour,i);
                            if shift{point_selection.anchors.insert(key);}
                            else if !point_selection.anchors.contains(&key){point_selection.select_only(key);}
                            target=Some(found);drag_origin=(nodes[i].x,nodes[i].y);
                        }
                        NodeDragTarget::InHandle(i)|NodeDragTarget::OutHandle(i)=>{
                            if !point_selection.anchors.contains(&(contour,i)){point_selection.select_only((contour,i));}
                            let h=if matches!(found,NodeDragTarget::InHandle(_)){nodes[i].in_handle}else{nodes[i].out_handle};
                            drag_origin=h.map(|p|(p[0],p[1])).unwrap_or(raw_world);
                            target=Some(found);
                        }
                        _=>{}
                    }
                }else if let Some((i,t,grab))=closest_point_on_path(nodes,*closed,raw_world,zoom){
                    *hover_segment=None;
                    target=Some(NodeDragTarget::Segment{index:i,t,grab});
                    drag_origin=(grab[0],grab[1]);
                }else{
                    // Empty press becomes a marquee only after movement.
                    // An ordinary click still exits Edit Points as before.
                    target=Some(NodeDragTarget::Marquee);
                }
                if let Some(target)=target{
                    start_gesture_kind=Some(super::input_router::GestureKind::VectorNode(super::input_router::VectorNodeDrag{
                        target,drag_origin,prev_nodes,prev_compound,prev_selection:snapshot,
                        press_world:raw_world,shift_press:shift,moved:false,prev_dirty,
                    }));
                }
            }
            None => {}
        }
        if let Some(kind) = start_gesture_kind {
            if let super::input_router::GestureKind::VectorDrawHandle(drag) = &kind
                && drag.was_closing
                && let Some(VectorEditMode::DrawPen { nodes, cursor, .. }
                    | VectorEditMode::DrawClip { nodes, cursor, .. }) = self.vector_edit.as_mut()
            {
                *cursor = apply_draw_handle_drag(nodes, drag, e.position, zoom, e.modifiers);
            }
            self.start_gesture(MouseButton::Left, kind);
        }

        match outcome {
            Outcome::CommitNow => {
                self.commit_node_edit_changes(cx);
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
            Some(VectorEditMode::DrawPen { size_id, nodes, .. }) => (!nodes.is_empty()).then_some(*size_id).flatten()
                .or_else(|| self.boundary_at(raw_world.0, raw_world.1).map(|(_, s)| s.id))
                .or_else(|| self.boundary.map(|(_, s)| s)),
            Some(VectorEditMode::DrawClip { size_id, .. })
            | Some(VectorEditMode::EditNodes { size_id, .. }) => Some(*size_id),
            None => None,
        };
        let exclude_element = match &self.vector_edit {
            Some(VectorEditMode::EditNodes { element_id, .. }) => Some(*element_id),
            _ => None,
        };
        let bypass_snap = alt || e.modifiers.control || e.modifiers.platform;
        let aimed_world=self.input_router.vector_node_drag().map_or(raw_world,|d|{
            if matches!(d.target,NodeDragTarget::Marquee){raw_world}
            else{(d.drag_origin.0+raw_world.0-d.press_world.0,d.drag_origin.1+raw_world.1-d.press_world.1)}
        });
        let (snapped_world, snap_guides_hit) = if bypass_snap {
            (aimed_world, [None, None])
        } else {
            self.snap_point_with_guides(aimed_world, active_size, exclude_element)
        };
        if self.input_router.vector_node_drag().is_none()&&self.switch_compound_contour(raw_world,zoom){cx.notify();}
        let draw_handle_drag = self.input_router.vector_draw_handle_drag();
        let hovered_pen = if draw_handle_drag.is_none()
            && matches!(
                &self.vector_edit,
                Some(VectorEditMode::DrawPen { nodes, .. }) if nodes.is_empty()
            )
        {
            self.hover_pen_editable_target_at(raw_world, zoom)
                .map(|(_, cue)| cue)
        } else {
            None
        };

        let active_node_drag=self.input_router.vector_node_drag();
        let mut mark_moved=false;

        match self.vector_edit.as_mut() {
            Some(VectorEditMode::DrawPen {
                nodes,
                cursor,
                shift_held,
                hover_target,
                snap_guides,
                ..
            }) => {
                *shift_held = shift;
                if let Some(drag) = draw_handle_drag {
                    *hover_target = None;
                    *snap_guides = [None, None];
                    *cursor = apply_draw_handle_drag(nodes, drag, e.position, zoom, e.modifiers);
                } else if nodes.is_empty() && hovered_pen.is_some() {
                    *hover_target = hovered_pen;
                    *snap_guides = [None, None];
                    *cursor = None;
                } else {
                    *hover_target = None;
                    let preview = if shift
                        && let Some(prev) = nodes.last()
                    {
                        *snap_guides = [None, None];
                        constrain_angle_45((prev.x, prev.y), snapped_world)
                    } else {
                        *snap_guides = snap_guides_hit;
                        snapped_world
                    };
                    *cursor = Some(preview);
                }
                cx.notify();
            }
            Some(VectorEditMode::DrawClip {
                nodes,
                cursor,
                shift_held,
                snap_guides,
                ..
            }) => {
                *shift_held = shift;
                if let Some(drag) = draw_handle_drag {
                    *snap_guides = [None, None];
                    *cursor = apply_draw_handle_drag(nodes, drag, e.position, zoom, e.modifiers);
                } else {
                    let preview = if shift
                        && let Some(prev) = nodes.last()
                    {
                        *snap_guides = [None, None];
                        constrain_angle_45((prev.x, prev.y), snapped_world)
                    } else {
                        *snap_guides = snap_guides_hit;
                        snapped_world
                    };
                    *cursor = Some(preview);
                }
                cx.notify();
            }
            Some(VectorEditMode::EditNodes {
                nodes,compound,point_selection,closed,hover_node,hover_segment,snap_guides,dirty,..
            }) => {
                let Some(drag)=active_node_drag else{
                    *snap_guides=[None,None];
                    let next_node=hit_test_edit_nodes(nodes,raw_world,zoom).is_some();
                    let next_hover=if next_node{None}else{closest_point_on_path(nodes,*closed,raw_world,zoom)};
                    if *hover_node!=next_node||*hover_segment!=next_hover{*hover_node=next_node;*hover_segment=next_hover;cx.notify();}
                    return;
                };
                *hover_node=false;*hover_segment=None;
                if !drag.moved&&screen_dist(drag.press_world,raw_world,zoom)<CONVERT_ANCHOR_DRAG_THRESHOLD_PX{return}
                mark_moved=true;
                let contour=active_contour(compound);
                match drag.target{
                    NodeDragTarget::Anchor(_)=>{
                        let dest=if shift{*snap_guides=[None,None];constrain_angle_45(drag.drag_origin,snapped_world)}
                            else{*snap_guides=snap_guides_hit;snapped_world};
                        let dx=dest.0-drag.drag_origin.0;let dy=dest.1-drag.drag_origin.1;
                        for &(c,i) in &point_selection.anchors{
                            let Some(original)=contour_nodes(&drag.prev_nodes,&drag.prev_compound,c).and_then(|n|n.get(i)).copied()else{continue};
                            if let Some(node)=contour_nodes_mut(nodes,compound,c).and_then(|n|n.get_mut(i)){*node=translated_node(original,dx,dy);}
                        }
                        *dirty=drag.prev_dirty||dx.abs()+dy.abs()>1e-9;
                    }
                    NodeDragTarget::InHandle(i)|NodeDragTarget::OutHandle(i)=>{
                        *snap_guides=[None,None];
                        if let Some(original)=drag.prev_nodes.get(i).copied()&&let Some(node)=nodes.get_mut(i){
                            let key=(contour,i);let outgoing=matches!(drag.target,NodeDragTarget::OutHandle(_));
                            if alt{point_selection.modes.insert(key,VectorHandleMode::Disconnected);}
                            let mode=point_selection.mode(key,&original);
                            let dest=if shift{constrain_angle_45((original.x,original.y),aimed_world)}else{aimed_world};
                            *node=original;apply_coupled_handle(node,outgoing,[dest.0,dest.1],mode);
                            *dirty=drag.prev_dirty||*node!=original||point_selection.modes!=drag.prev_selection.modes;
                        }
                    }
                    NodeDragTarget::ConvertAnchor{index:i,..}=>{
                        *snap_guides=[None,None];
                        if let Some(n)=nodes.get_mut(i){
                            let dest=if shift{constrain_angle_45((n.x,n.y),aimed_world)}else{aimed_world};
                            let anchor=(n.x,n.y);
                            // Open endpoints only have an adjacent segment on one side.
                            n.out_handle=(*closed||i+1<drag.prev_nodes.len()).then_some([dest.0,dest.1]);
                            n.in_handle=(*closed||i>0).then_some([2.*anchor.0-dest.0,2.*anchor.1-dest.1]);
                            point_selection.modes.insert((contour,i),VectorHandleMode::Mirrored);
                            *dirty=true;
                        }
                    }
                    NodeDragTarget::Segment{index,t,grab}=>{
                        let dest=if shift{*snap_guides=[None,None];constrain_angle_45(drag.drag_origin,snapped_world)}
                            else{*snap_guides=snap_guides_hit;snapped_world};
                        let delta=[dest.0-grab[0],dest.1-grab[1]];
                        bend_segment(nodes,&drag.prev_nodes,index,t,delta,point_selection,contour);
                        point_selection.anchors=BTreeSet::from([(contour,index),(contour,(index+1)%nodes.len())]);
                        *dirty=drag.prev_dirty||*nodes!=drag.prev_nodes;
                    }
                    NodeDragTarget::Marquee=>{
                        *snap_guides=[None,None];
                        let x=drag.press_world.0.min(raw_world.0);let y=drag.press_world.1.min(raw_world.1);
                        let right=drag.press_world.0.max(raw_world.0);let bottom=drag.press_world.1.max(raw_world.1);
                        let r=Rect{x,y,width:right-x,height:bottom-y};
                        point_selection.marquee=Some(r);
                        point_selection.anchors=if drag.shift_press{drag.prev_selection.anchors.clone()}else{BTreeSet::new()};
                        for c in 0..contour_count(compound){
                            if let Some(list)=contour_nodes(nodes,compound,c){
                                for (i,n) in list.iter().enumerate(){if n.x>=x&&n.x<=right&&n.y>=y&&n.y<=bottom{point_selection.anchors.insert((c,i));}}
                            }
                        }
                    }
                }
                cx.notify();
            }
            None => {}
        }
        if mark_moved&&let Some(drag)=self.input_router.vector_node_drag_mut(){
            drag.moved=true;
            if let NodeDragTarget::ConvertAnchor{index,..}=drag.target{drag.target=NodeDragTarget::ConvertAnchor{index,dragged:true};}
        }
    }

    pub(super) fn cancel_vector_node_drag(
        &mut self,
        drag: super::input_router::VectorNodeDrag,
        cx: &mut Context<Self>,
    ) {
        if let Some(VectorEditMode::EditNodes {
            nodes,
            compound,
            point_selection,
            snap_guides,
            dirty,
            ..
        }) = self.vector_edit.as_mut()
        {
            *nodes = drag.prev_nodes;
            *compound=drag.prev_compound;
            *point_selection=drag.prev_selection;
            *snap_guides = [None, None];
            *dirty = drag.prev_dirty;
            cx.notify();
        }
    }

    pub(super) fn cancel_vector_draw_handle_drag(
        &mut self,
        drag: super::input_router::VectorDrawHandleDrag,
        cx: &mut Context<Self>,
    ) {
        match self.vector_edit.as_mut() {
            Some(VectorEditMode::DrawPen {
                nodes,
                snap_guides,
                ..
            })
            | Some(VectorEditMode::DrawClip {
                nodes,
                snap_guides,
                ..
            }) => {
                *nodes = drag.prev_nodes;
                *snap_guides = [None, None];
                cx.notify();
            }
            _ => {}
        }
    }

    pub(super) fn vector_edit_mouse_up(&mut self, e: &MouseUpEvent, cx: &mut Context<Self>) {
        self.finish_vector_edit_gesture(Some(e), cx);
    }

    pub(super) fn finish_vector_edit_gesture(
        &mut self,
        release: Option<&MouseUpEvent>,
        cx: &mut Context<Self>,
    ) {
        enum Finish {
            None,
            ClosePen,
            CloseClip,
            CommitEdit,
            ExitEdit((f64,f64)),
        }
        if let Some(e)=release&&self.input_router.vector_node_drag().is_some(){
            self.vector_edit_mouse_move(&MouseMoveEvent{position:e.position,pressed_button:Some(MouseButton::Left),modifiers:e.modifiers,..Default::default()},cx);
        }
        let gesture = if self.input_router.vector_node_drag().is_some()
            || self.input_router.vector_draw_handle_drag().is_some()
        {
            self.input_router.take_gesture()
        } else {
            None
        };
        let mut finish = Finish::None;
        match self.vector_edit.as_mut() {
            Some(VectorEditMode::DrawPen { nodes, cursor, history, .. }) => {
                if let Some(session) = gesture
                    && let super::input_router::GestureKind::VectorDrawHandle(drag) = session.kind
                {
                    if let Some(e) = release {
                        *cursor =
                            apply_draw_handle_drag(nodes, &drag, e.position, self.camera[2], e.modifiers);
                    }
                    if drag.was_closing {
                        finish = Finish::ClosePen;
                    } else {
                        history.record(drag.prev_nodes, nodes);
                        cx.notify();
                    }
                }
            }
            Some(VectorEditMode::DrawClip { nodes, cursor, history, .. }) => {
                if let Some(session) = gesture
                    && let super::input_router::GestureKind::VectorDrawHandle(drag) = session.kind
                {
                    if let Some(e) = release {
                        *cursor =
                            apply_draw_handle_drag(nodes, &drag, e.position, self.camera[2], e.modifiers);
                    }
                    if drag.was_closing {
                        finish = Finish::CloseClip;
                    } else {
                        history.record(drag.prev_nodes, nodes);
                        cx.notify();
                    }
                }
            }
            Some(VectorEditMode::EditNodes {
                nodes,compound,point_selection,closed,snap_guides,dirty,..
            })=>{
                if let Some(session)=gesture&&let super::input_router::GestureKind::VectorNode(drag)=session.kind{
                    let contour=active_contour(compound);
                    if !drag.moved{
                        if release.is_none(){
                            // No actual click release, no click-to-insert or
                            // conversion on lost capture.
                            *nodes=drag.prev_nodes;*compound=drag.prev_compound;
                            *point_selection=drag.prev_selection;*dirty=drag.prev_dirty;
                        }else{match drag.target{
                            NodeDragTarget::Anchor(i) if drag.shift_press=>{
                                let key=(contour,i);
                                if drag.prev_selection.anchors.contains(&key){point_selection.anchors.remove(&key);}
                            }
                            NodeDragTarget::Anchor(i)=>{point_selection.select_only((contour,i));}
                            NodeDragTarget::ConvertAnchor{index,..}=>{
                                toggle_node_smooth(nodes,index,*closed);
                                point_selection.modes.remove(&(contour,index));
                                *dirty=true;
                            }
                            NodeDragTarget::Segment{index,t,..}=>{
                                if let Some(new_idx)=insert_point_on_segment(nodes,*closed,index,t){
                                    point_selection.modes=std::mem::take(&mut point_selection.modes).into_iter().map(|((c,i),m)|((c,if c==contour&&i>=new_idx{i+1}else{i}),m)).collect();
                                    point_selection.select_only((contour,new_idx));*dirty=true;
                                }
                            }
                            NodeDragTarget::Marquee if !drag.shift_press=>{
                                finish=Finish::ExitEdit(drag.press_world);
                            }
                            _=>{}
                        }}
                    }
                }
                point_selection.marquee=None;*snap_guides=[None,None];
                if *dirty{finish=Finish::CommitEdit;}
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
            Finish::ExitEdit(world)=>{
                self.vector_edit=None;
                if self.tool=="points"{
                    if let Some((target,is_clip))=self.pick_vector_target_at(world,None){self.begin_vector_node_edit(target,is_clip,cx);return;}
                    self.tool="select";
                }
                cx.notify();
            }
            Finish::None => cx.notify(),
        }
    }

    pub(super) fn vector_edit_key(
        &mut self,
        keystroke:&Keystroke,
        cx: &mut Context<Self>,
    ) -> bool {
        let key=super::actions::normalized(&keystroke.key);
        let key=key.as_str();
        let modifiers=keystroke.modifiers;
        if !["cancel","delete","selectChild","selectAll","nudge","nudgeFar"].iter().any(|a|super::actions::action_matches(a,keystroke)){return false;}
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
                if let Some(VectorEditMode::DrawPen { nodes, history, .. }) = self.vector_edit.as_mut() {
                    let before = nodes.clone();
                    nodes.pop();
                    history.record(before, nodes);
                    cx.notify();
                }
                true
            }
            (VectorEditMode::DrawClip { .. }, "backspace" | "delete") => {
                if let Some(VectorEditMode::DrawClip { nodes, history, .. }) = self.vector_edit.as_mut() {
                    let before = nodes.clone();
                    nodes.pop();
                    history.record(before, nodes);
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
            (VectorEditMode::EditNodes{..},"a") if super::actions::action_matches("selectAll",keystroke)=>{
                if let Some(VectorEditMode::EditNodes{nodes,compound,point_selection,..})=self.vector_edit.as_mut(){
                    point_selection.anchors.clear();
                    for c in 0..contour_count(compound){if let Some(list)=contour_nodes(nodes,compound,c){for i in 0..list.len(){point_selection.anchors.insert((c,i));}}}
                    cx.notify();
                }
                true
            }
            (VectorEditMode::EditNodes { .. }, "backspace" | "delete") => {
                let mut deleted=false;let mut refused=false;
                if let Some(VectorEditMode::EditNodes{nodes,compound,closed,point_selection,dirty,..})=self.vector_edit.as_mut(){
                    if !point_selection.anchors.is_empty(){
                        let count=contour_count(compound);let old_active=active_contour(compound);let is_compound=compound.is_some();
                        let sizes=(0..count).map(|c|{
                            let n=contour_nodes(nodes,compound,c).map_or(0,|list|list.len());
                            let removed=point_selection.anchors.iter().filter(|(k,i)|*k==c&&*i<n).count();
                            (n,removed)
                        }).collect::<Vec<_>>();
                        let whole=sizes.iter().filter(|(n,r)|*r>0&&n==r).count();
                        refused=sizes.iter().any(|(n,r)|*r>0&&n-r<if *closed{3.min(*n)}else{2}&&!(is_compound&&n==r))||whole==count;
                        if !refused{
                            let mut next_contours=Vec::new();let mut next_modes=BTreeMap::new();let mut next_active=0;
                            for c in 0..count{
                                let list=contour_nodes(nodes,compound,c).unwrap_or_default();let mut next=Vec::new();
                                let next_c=next_contours.len();
                                for (i,n) in list.iter().enumerate(){
                                    if point_selection.anchors.contains(&(c,i)){continue}
                                    if let Some(m)=point_selection.modes.get(&(c,i)){next_modes.insert((next_c,next.len()),*m);}
                                    next.push(*n);
                                }
                                if !next.is_empty(){if c==old_active{next_active=next_c;}next_contours.push(next);}
                            }
                            *nodes=std::mem::take(&mut next_contours[next_active]);
                            *compound=is_compound.then_some((next_active,next_contours));
                            point_selection.modes=next_modes;point_selection.anchors.clear();*dirty=true;deleted=true;
                        }
                    }
                }
                if refused{self.set_notice("Keep enough anchors for each open or closed contour.",false,cx);}
                if deleted{self.commit_node_edit_changes(cx);cx.notify();}
                true
            }
            (VectorEditMode::EditNodes { .. }, "left" | "right" | "up" | "down")
                if !modifiers.control && !modifiers.platform && !modifiers.alt =>
            {
                let step=if modifiers.shift{10.}else{1.};
                let (dx,dy)=match key{"left"=>(-step,0.),"right"=>(step,0.),"up"=>(0.,-step),_=>(0.,step)};
                let mut nudged=false;
                if let Some(VectorEditMode::EditNodes{nodes,compound,point_selection,dirty,..})=self.vector_edit.as_mut(){
                    for &(c,i) in &point_selection.anchors{
                        if let Some(n)=contour_nodes_mut(nodes,compound,c).and_then(|list|list.get_mut(i)){*n=translated_node(*n,dx,dy);nudged=true;}
                    }
                    *dirty|=nudged;
                }
                if nudged{self.commit_node_edit_changes(cx);cx.notify();}
                true
            }
            _ => false,
        }
    }

    pub(super) fn vector_handle_mode_row(&mut self,cx:&mut Context<Self>)->Option<gpui::Stateful<Div>>{
        let VectorEditMode::EditNodes{nodes,compound,point_selection,..}=self.vector_edit.as_ref()? else{return None};
        let count=point_selection.anchors.len();if count==0{return None}
        let mut modes=point_selection.anchors.iter().filter_map(|&(c,i)|contour_nodes(nodes,compound,c).and_then(|n|n.get(i)).map(|n|point_selection.mode((c,i),n)));
        let first=modes.next()?;let value=modes.all(|m|m==first).then_some(match first{VectorHandleMode::Mirrored=>"mirror",VectorHandleMode::AngleOnly=>"angle",VectorHandleMode::Disconnected=>"free"});
        let t=crate::theme::tokens(cx);
        Some(div().id("vector-handle-mode-row").w_full().flex().flex_col().gap_1()
            .child(div().text_size(px(crate::theme::TEXT_XS)).text_color(t.muted).flex().justify_between()
                .child("Handle mode").child(format!("{count} selected")))
            .child(self.field_choice("vector-handle-mode","",value,&[("mirror","Mirrored"),("angle","Angle only"),("free","Disconnected")],
                |s,id,cx|s.change_vector_handle_mode(match id{"mirror"=>VectorHandleMode::Mirrored,"angle"=>VectorHandleMode::AngleOnly,_=>VectorHandleMode::Disconnected},cx),cx))
            .tooltip(crate::ui::tip("Angle only mirrors direction, not length. Alt-drag a handle to disconnect it.")))
    }
    fn change_vector_handle_mode(&mut self,mode:VectorHandleMode,cx:&mut Context<Self>){
        if self.input_router.has_active_gesture()||self.properties_busy(){return}
        let Some(VectorEditMode::EditNodes{page_id,size_id,element_id,is_clip,nodes,compound,closed,point_selection,dirty,..})=self.vector_edit.as_mut()else{return};
        let (page,size,id,is_clip)=(*page_id,*size_id,*element_id,*is_clip);
        let mut geometry_changed=false;let mut changed=false;
        for &(c,i) in &point_selection.anchors{
            let Some(list)=contour_nodes_mut(nodes,compound,c)else{continue};let Some(old)=list.get(i).copied()else{continue};
            if point_selection.mode((c,i),&old)!=mode||point_selection.modes.get(&(c,i))!=Some(&mode){
                point_selection.modes.insert((c,i),mode);changed=true;
            }
            if mode!=VectorHandleMode::Disconnected{
                if old.in_handle.is_none()&&old.out_handle.is_none(){toggle_node_smooth(list,i,*closed);}
                let can_pair=*closed||i>0&&i+1<list.len();
                let n=&mut list[i];let anchor=[n.x,n.y];
                // Prefer outgoing tangent, preserving opposite length for
                // Angle only. Endpoints keep their one real segment handle.
                if let (Some(out),Some(_))=(n.out_handle,n.in_handle){apply_coupled_handle(n,true,out,mode);}
                else if can_pair{
                    let n=&mut list[i];if let Some(out)=n.out_handle{n.in_handle=Some([2.*anchor[0]-out[0],2.*anchor[1]-out[1]]);}
                    else if let Some(incoming)=n.in_handle{n.out_handle=Some([2.*anchor[0]-incoming[0],2.*anchor[1]-incoming[1]]);}
                }
            }
            geometry_changed|=old!=list[i];
        }
        let modes=point_selection.explicit_modes();
        if geometry_changed{*dirty=true;self.commit_node_edit_changes(cx);}
        else if changed&&let Some((code,_))=self.document_vector_source(page,size,id){
            let next=desegnos_core::set_document_vector_handle_modes(&code,id,is_clip,&modes);
            self.apply_document_vector_code(page,size,next,cx);
        }
        cx.notify();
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
        let snap_line_color = Hsla {
            a: 0.6,
            ..accent.into()
        };
        let surface = t.surface_raised;
        let muted = t.muted;
        let closing_drag = self
            .input_router
            .vector_draw_handle_drag()
            .is_some_and(|d| d.was_closing);

        Some(
            div().absolute().size_full().child(
                gpui::canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        let to_screen = |wx: f64, wy: f64| {
                            point(
                                px((cam_x + wx * zoom) as f32),
                                px((cam_y + wy * zoom) as f32),
                            )
                        };
                        let (
                            nodes,
                            closed,
                            cursor,
                            selected_node,
                            close_snap,
                            hover_seg,
                            hover_pen,
                            snap_guides,
                        ) = match &mode {
                            VectorEditMode::DrawPen {
                                nodes,
                                cursor,
                                hover_target,
                                snap_guides,
                                ..
                            } => {
                                let snap = closing_drag
                                    || (nodes.len() >= 3
                                        && cursor.is_some_and(|c| {
                                            screen_dist(c, (nodes[0].x, nodes[0].y), zoom)
                                                <= CLOSE_SNAP_PX
                                        }));
                                (
                                    nodes.as_slice(),
                                    closing_drag,
                                    if closing_drag { None } else { *cursor },
                                    if closing_drag {
                                        Some(0)
                                    } else {
                                        nodes.len().checked_sub(1)
                                    },
                                    snap,
                                    None,
                                    hover_target.as_ref(),
                                    *snap_guides,
                                )
                            }
                            VectorEditMode::DrawClip {
                                nodes,
                                cursor,
                                snap_guides,
                                ..
                            } => {
                                let snap = closing_drag
                                    || (nodes.len() >= 3
                                        && cursor.is_some_and(|c| {
                                            screen_dist(c, (nodes[0].x, nodes[0].y), zoom)
                                                <= CLOSE_SNAP_PX
                                        }));
                                (
                                    nodes.as_slice(),
                                    closing_drag,
                                    if closing_drag { None } else { *cursor },
                                    if closing_drag {
                                        Some(0)
                                    } else {
                                        nodes.len().checked_sub(1)
                                    },
                                    snap,
                                    None,
                                    None,
                                    *snap_guides,
                                )
                            }
                            VectorEditMode::EditNodes {
                                nodes,
                                closed,
                                hover_segment,
                                snap_guides,
                                ..
                            } => (
                                nodes.as_slice(),
                                *closed,
                                None,
                                None,
                                false,
                                *hover_segment,
                                None,
                                *snap_guides,
                            ),
                        };

                        if let VectorEditMode::EditNodes{compound:Some((active,all)),point_selection,..}=&mode {
                            for (c,other) in all.iter().enumerate().filter(|(c,n)|*c!=*active&&!n.is_empty()){
                                let mut stroke=PathBuilder::stroke(px(1.25));
                                append_path_segments(&mut stroke,other,true,&to_screen);
                                if let Ok(p)=stroke.build(){window.paint_path(p,accent);}
                                for (i,n) in other.iter().enumerate(){
                                    let p=to_screen(n.x,n.y);let r=px(3.5);
                                    let selected=point_selection.anchors.contains(&(c,i));
                                    let mut dot=if selected{PathBuilder::fill()}else{PathBuilder::stroke(px(1.))};
                                    dot.move_to(point(p.x-r,p.y-r));dot.line_to(point(p.x+r,p.y-r));dot.line_to(point(p.x+r,p.y+r));dot.line_to(point(p.x-r,p.y+r));dot.close();
                                    if let Ok(p)=dot.build(){window.paint_path(p,accent);}
                                }
                            }
                        }
                        if let VectorEditMode::EditNodes{point_selection,..}=&mode{
                            if let Some(r)=point_selection.marquee {
                                let a=to_screen(r.x,r.y);let b=to_screen(r.x+r.width,r.y+r.height);
                                for fill in [true,false] {
                                    let mut path=if fill{PathBuilder::fill()}else{PathBuilder::stroke(px(1.))};
                                    path.move_to(a);path.line_to(point(b.x,a.y));path.line_to(b);path.line_to(point(a.x,b.y));path.close();
                                    if let Ok(p)=path.build(){window.paint_path(p,if fill{accent_fill}else{accent.into()});}
                                }
                            }
                        }
                        // Snap guide lines for Pen anchor placement and EditNodes anchor drag.
                        if let Some(gx) = snap_guides[0] {
                            let sx = to_screen(gx, 0.0).x;
                            let mut line = PathBuilder::stroke(px(1.0));
                            line.move_to(point(sx, bounds.top()));
                            line.line_to(point(sx, bounds.bottom()));
                            if let Ok(p) = line.build() {
                                window.paint_path(p, snap_line_color);
                            }
                        }
                        if let Some(gy) = snap_guides[1] {
                            let sy = to_screen(0.0, gy).y;
                            let mut line = PathBuilder::stroke(px(1.0));
                            line.move_to(point(bounds.left(), sy));
                            line.line_to(point(bounds.right(), sy));
                            if let Ok(p) = line.build() {
                                window.paint_path(p, snap_line_color);
                            }
                        }

                        // Hover cue on an existing Path/Line when Pen is ready to edit it.
                        if nodes.is_empty()
                            && let Some(cue) = hover_pen
                        {
                            if cue.nodes.len() >= 2 {
                                let mut stroke = PathBuilder::stroke(px(1.75));
                                append_path_segments(&mut stroke, &cue.nodes, cue.closed, &to_screen);
                                if let Ok(p) = stroke.build() {
                                    window.paint_path(p, accent);
                                }
                            }
                            if let Some(pt) = cue.point {
                                let hp = to_screen(pt[0], pt[1]);
                                let r = 4.5f32;
                                let mut dot = PathBuilder::fill();
                                let mut ring = PathBuilder::stroke(px(1.5));
                                if cue.kind == PenHoverKind::SegmentInsert {
                                    // Diamond insertion cue on segment hover.
                                    dot.move_to(point(hp.x, hp.y - px(r)));
                                    dot.line_to(point(hp.x + px(r), hp.y));
                                    dot.line_to(point(hp.x, hp.y + px(r)));
                                    dot.line_to(point(hp.x - px(r), hp.y));
                                    dot.close();
                                    ring.move_to(point(hp.x, hp.y - px(r)));
                                    ring.line_to(point(hp.x + px(r), hp.y));
                                    ring.line_to(point(hp.x, hp.y + px(r)));
                                    ring.line_to(point(hp.x - px(r), hp.y));
                                    ring.close();
                                } else {
                                    // Square anchor cue on anchor hover.
                                    dot.move_to(point(hp.x - px(r), hp.y - px(r)));
                                    dot.line_to(point(hp.x + px(r), hp.y - px(r)));
                                    dot.line_to(point(hp.x + px(r), hp.y + px(r)));
                                    dot.line_to(point(hp.x - px(r), hp.y + px(r)));
                                    dot.close();
                                    ring.move_to(point(hp.x - px(r), hp.y - px(r)));
                                    ring.line_to(point(hp.x + px(r), hp.y - px(r)));
                                    ring.line_to(point(hp.x + px(r), hp.y + px(r)));
                                    ring.line_to(point(hp.x - px(r), hp.y + px(r)));
                                    ring.close();
                                }
                                if let Ok(p) = dot.build() {
                                    window.paint_path(p, surface);
                                }
                                if let Ok(p) = ring.build() {
                                    window.paint_path(p, accent);
                                }
                            }
                        } else if let Some(cur) = cursor
                            && !close_snap
                        {
                            // Preview anchor marker at the exact (snapped) placement coordinate.
                            let snapped = snap_guides[0].is_some() || snap_guides[1].is_some();
                            let hp = to_screen(cur.0, cur.1);
                            let r = if snapped { 4.5f32 } else { 3.5f32 };
                            let mut dot = PathBuilder::fill();
                            dot.move_to(point(hp.x - px(r), hp.y - px(r)));
                            dot.line_to(point(hp.x + px(r), hp.y - px(r)));
                            dot.line_to(point(hp.x + px(r), hp.y + px(r)));
                            dot.line_to(point(hp.x - px(r), hp.y + px(r)));
                            dot.close();
                            if let Ok(p) = dot.build() {
                                window.paint_path(p, if snapped { accent } else { surface });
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

                        // Hover insert-point indicator (`+` marker) on segment in EditNodes mode.
                        if let Some((_, _, pt)) = hover_seg {
                            let hp = to_screen(pt[0], pt[1]);
                            let r = 5.5f32;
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
                            let arm = 3.0f32;
                            let mut plus = PathBuilder::stroke(px(1.5));
                            plus.move_to(point(hp.x - px(arm), hp.y));
                            plus.line_to(point(hp.x + px(arm), hp.y));
                            plus.move_to(point(hp.x, hp.y - px(arm)));
                            plus.line_to(point(hp.x, hp.y + px(arm)));
                            if let Ok(p) = plus.build() {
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
                            let is_sel = if let VectorEditMode::EditNodes{point_selection,compound,..}=&mode{
                                point_selection.anchors.contains(&(active_contour(compound),idx))
                            }else{selected_node==Some(idx)};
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
        NodeDragTarget, VectorDrawHandleDrag, VectorEditMode, PointSelection, bend_segment, apply_coupled_handle, infer_handle_mode, apply_draw_handle_drag,
        constrain_angle_45, cubic_point, hit_test_edit_nodes, insert_point_on_segment,
        patch_for_toggle_vector_path_closed, sync_edit_nodes_from_project, toggle_node_smooth,
    };
    use desegnos_core::{
        Appearance, Command, ElementKind, ElementPatch, PathNode, Project, Session, VectorPath,
        Viewport, empty_element,
    };
    use gpui::{Modifiers, point, px};

    #[test]
    fn segment_bend_displaces_grab_exactly_and_preserves_anchors_and_count() {
        let before=vec![PathNode::corner(0.,0.),PathNode::corner(180.,0.),PathNode::corner(180.,100.)];
        let mut after=before.clone();
        for t in [0.15,0.5,0.82] {
            bend_segment(&mut after,&before,0,t,[8.,36.],&PointSelection::default(),0);
            assert_eq!(after.len(),3);
            for (a,b) in after.iter().zip(&before){assert_eq!((a.x,a.y),(b.x,b.y));}
            let grab=cubic_point([0.,0.],after[0].out_handle.unwrap(),after[1].in_handle.unwrap(),[180.,0.],t);
            assert!((grab[0]-180.*t-8.).abs()<1e-8);
            assert!((grab[1]-36.).abs()<1e-8);
            assert_eq!(after[2],before[2]);
        }
        bend_segment(&mut after,&before,0,0.5,[0.,0.],&PointSelection::default(),0);
        assert_eq!(after,before);
    }
    #[test]
    fn handle_modes_preserve_opposite_direction_or_length_explicitly() {
        use desegnos_core::VectorHandleMode::*;
        let start=PathNode{x:10.,y:10.,in_handle:Some([0.,10.]),out_handle:Some([30.,10.])};
        assert_eq!(infer_handle_mode(&start),AngleOnly);
        let mut n=start;apply_coupled_handle(&mut n,true,[10.,40.],AngleOnly);
        assert_eq!(n.in_handle,Some([10.,0.]));assert_eq!(n.out_handle,Some([10.,40.]));
        apply_coupled_handle(&mut n,true,[25.,10.],Mirrored);
        assert_eq!(n.in_handle,Some([-5.,10.]));assert_eq!(infer_handle_mode(&n),Mirrored);
        apply_coupled_handle(&mut n,true,[12.,40.],Disconnected);
        assert_eq!(n.in_handle,Some([-5.,10.]));assert_eq!(infer_handle_mode(&n),Disconnected);
    }

    #[test]
    fn draw_handle_deadzone_ignores_snap_and_grows_from_zero_at_every_zoom() {
        for zoom in [0.25, 1.0, 2.0] {
            let press = |x, y| point(px(x), px(y));
            let drag = VectorDrawHandleDrag {
                prev_nodes: vec![],
                press_screen_pos: press(104.0, 100.0),
                was_closing: false,
            };
            // Anchor snapped six screen pixels to the left of the physical press.
            let x = 98.0 / zoom;
            let y = 100.0 / zoom;
            let mut nodes = [PathNode::corner(x, y)];
            let mods = Modifiers::default();

            for displacement in [0.5, 7.0, 8.0] {
                apply_draw_handle_drag(
                    &mut nodes,
                    &drag,
                    press(104.0 + displacement, 100.0),
                    zoom,
                    mods,
                );
                assert_eq!((nodes[0].in_handle, nodes[0].out_handle), (None, None));
            }
            apply_draw_handle_drag(&mut nodes, &drag, press(112.25, 100.0), zoom, mods);
            assert_eq!(nodes[0].out_handle, Some([x + 0.25 / zoom, y]));
            assert_eq!(nodes[0].in_handle, Some([x - 0.25 / zoom, y]));
            apply_draw_handle_drag(&mut nodes, &drag, press(116.0, 100.0), zoom, mods);
            assert_eq!(nodes[0].out_handle, Some([x + 4.0 / zoom, y]));
            apply_draw_handle_drag(&mut nodes, &drag, press(105.0, 100.0), zoom, mods);
            assert_eq!(nodes[0], PathNode::corner(x, y));
        }
    }

    #[test]
    fn closing_handle_uses_same_deadzone_and_respects_shift_and_alt() {
        let mut first = PathNode::corner(40.0, 40.0);
        first.in_handle = Some([38.0, 43.0]);
        let last = PathNode::corner(97.0, 90.0);
        let mut nodes = [first, PathNode::corner(120.0, 40.0), last];
        // The close target and press need not coincide.
        let screen = |x, y| point(px(x), px(y));
        let drag = VectorDrawHandleDrag {
            prev_nodes: nodes.to_vec(),
            press_screen_pos: screen(46.0, 45.0),
            was_closing: true,
        };
        let mods = Modifiers::default();
        apply_draw_handle_drag(&mut nodes, &drag, screen(46.0, 45.0), 1.0, mods);
        assert_eq!(nodes[0], PathNode::corner(40.0, 40.0));
        apply_draw_handle_drag(
            &mut nodes,
            &drag,
            screen(58.0, 54.0),
            1.0,
            Modifiers { shift: true, ..mods },
        );
        let [x, y] = nodes[0].out_handle.unwrap();
        assert!((x - y).abs() < 1e-6);
        assert!(((x - 40.0).hypot(y - 40.0) - 7.0).abs() < 1e-6);
        assert_eq!(nodes[0].in_handle, Some([80.0 - x, 80.0 - y]));
        apply_draw_handle_drag(
            &mut nodes,
            &drag,
            screen(58.0, 45.0),
            1.0,
            Modifiers { alt: true, ..mods },
        );
        assert_eq!(nodes[0].out_handle, Some([44.0, 40.0]));
        assert_eq!(nodes[0].in_handle, first.in_handle);
        apply_draw_handle_drag(&mut nodes, &drag, screen(46.0, 49.0), 1.0, mods);
        assert_eq!(nodes[0], PathNode::corner(40.0, 40.0));
        assert_eq!(nodes[2], last);
    }

    #[test]
    fn short_close_preserves_the_first_segments_outgoing_handle() {
        let first = PathNode {
            x: 40.0,
            y: 40.0,
            in_handle: Some([34.0, 46.0]),
            out_handle: Some([46.0, 34.0]),
        };
        let mut nodes = [
            first,
            PathNode::corner(120.0, 40.0),
            PathNode::corner(97.0, 90.0),
        ];
        let press = point(px(40.0), px(40.0));
        let drag = VectorDrawHandleDrag {
            prev_nodes: nodes.to_vec(),
            press_screen_pos: press,
            was_closing: true,
        };
        let mods = Modifiers::default();
        let corner_close = PathNode {
            in_handle: None,
            ..first
        };

        apply_draw_handle_drag(&mut nodes, &drag, press, 1.0, mods);
        assert_eq!(nodes[0], corner_close);
        apply_draw_handle_drag(&mut nodes, &drag, point(px(60.0), px(40.0)), 1.0, mods);
        assert_eq!(nodes[0].out_handle, Some([52.0, 40.0]));
        assert_eq!(nodes[0].in_handle, Some([28.0, 40.0]));
        apply_draw_handle_drag(&mut nodes, &drag, point(px(47.0), px(40.0)), 1.0, mods);
        assert_eq!(nodes[0], corner_close);
        apply_draw_handle_drag(&mut nodes, &drag, press, 1.0, Modifiers { alt: true, ..mods });
        assert_eq!(nodes[0], first);
    }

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
            document_quad: None,
            parent_origin: (0.0, 0.0),
            rotation: 0.0,
            flip_x: false,
            flip_y: false,
            nodes: initial_nodes.clone(),
            compound:None,
            closed: true,
            point_selection:PointSelection::single(0),
            hover_node: false,
            hover_segment: None,
            snap_guides: [None, None],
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
        sync_edit_nodes_from_project(session.project(), session.history().position, false, &mut mode);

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
        sync_edit_nodes_from_project(session.project(), session.history().position, false, &mut mode);
        let Some(VectorEditMode::EditNodes { nodes, .. }) = mode.as_ref() else {
            panic!("expected EditNodes");
        };
        assert!((nodes[1].x - 560.0).abs() < 1e-4);

        session.redo().unwrap();
        sync_edit_nodes_from_project(session.project(), session.history().position, false, &mut mode);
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
            seen.get(&("p".into(), false, false, false)).map(String::as_str),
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

    #[test]
    fn pen_hit_test_ignores_empty_interior_of_open_v_path_and_unfilled_closed_path() {
        // Open V-shaped path with large empty interior inside its bounding box (DES-261 repro).
        let v_nodes = vec![
            PathNode::corner(200.0, 200.0),
            PathNode::corner(500.0, 500.0),
            PathNode::corner(800.0, 200.0),
        ];
        let (v_rect, v_path) = VectorPath::from_world_nodes(&v_nodes, false).unwrap();
        let mut style = empty_element(ElementKind::Path { path: v_path.clone() }, v_rect).style;
        style.fill = None;
        style.stroke.color = Some("#111111".to_owned());
        style.stroke.width = 2.0;
        let kind = ElementKind::Path { path: v_path };
        let zoom = 0.31;

        // Empty space inside the V's bounding box must NOT hit the open path.
        assert!(
            super::hit_test_pen_editable_path(v_rect, &kind, &style, 0.0, (500.0, 260.0), zoom)
                .is_none(),
            "clicking empty interior of open V path at 31% zoom must start a new path"
        );
        // Clicking directly on the left diagonal stroke MUST hit and return a hover point.
        let hit_stroke =
            super::hit_test_pen_editable_path(v_rect, &kind, &style, 0.0, (350.0, 350.0), zoom);
        assert!(
            hit_stroke.as_ref().and_then(|c| c.point).is_some(),
            "clicking on the V stroke must hit with a marker point"
        );
        // Clicking directly on a vertex MUST hit.
        assert!(
            super::hit_test_pen_editable_path(v_rect, &kind, &style, 0.0, (500.0, 500.0), zoom)
                .is_some()
        );

        // Closed unfilled path: interior empty space must NOT hit, stroke MUST hit.
        let (closed_rect, closed_path) = VectorPath::from_world_nodes(&v_nodes, true).unwrap();
        let closed_kind = ElementKind::Path { path: closed_path };
        assert!(
            super::hit_test_pen_editable_path(
                closed_rect,
                &closed_kind,
                &style,
                0.0,
                (500.0, 300.0),
                zoom
            )
            .is_none(),
            "unfilled closed path interior must not steal clicks"
        );
        assert!(
            super::hit_test_pen_editable_path(
                closed_rect,
                &closed_kind,
                &style,
                0.0,
                (500.0, 200.0),
                zoom
            )
            .is_some(),
            "top closing segment must hit"
        );

        // Closed filled path: interior MUST hit.
        let mut filled_style = style;
        filled_style.fill = Some("#3b82f6".to_owned());
        assert!(
            super::hit_test_pen_editable_path(
                closed_rect,
                &closed_kind,
                &filled_style,
                0.0,
                (500.0, 300.0),
                zoom
            )
            .is_some(),
            "filled closed path interior should remain editable"
        );
    }
}
