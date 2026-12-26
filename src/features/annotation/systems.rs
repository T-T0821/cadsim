//! 置くときの操作 (道具の状態とビュー上のクリック)

use super::geometry::{part_ids, polyline_midpoint};
use super::*;

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Mode {
    #[default]
    Off,
    PointDistance,
    EdgeLength,
    FaceDistance,
    Note,
}

impl Mode {
    pub(super) const ALL: [Mode; 5] = [
        Mode::Off,
        Mode::PointDistance,
        Mode::EdgeLength,
        Mode::FaceDistance,
        Mode::Note,
    ];

    pub(super) fn label(self) -> &'static str {
        match self {
            Mode::Off => "選択",
            Mode::PointDistance => "点間距離",
            Mode::EdgeLength => "辺の長さ",
            Mode::FaceDistance => "面間距離",
            Mode::Note => "注記",
        }
    }
}

/// カーソルの下で拾えたもの
#[derive(Clone, Copy, Debug)]
pub(super) enum Pick {
    Point {
        anchor: Anchor,
        world: DVec3,
        /// 頂点などに吸着したか
        snapped: bool,
    },
    Edge(EdgeRef),
    Face(FaceRef),
}

impl Pick {
    pub(super) fn node(&self) -> NodeId {
        match self {
            Pick::Point { anchor, .. } => anchor.node,
            Pick::Edge(e) => e.node,
            Pick::Face(f) => f.node,
        }
    }
}

#[derive(Resource, Default)]
pub struct AnnotateTool {
    pub mode: Mode,
    /// 2つ選ぶ寸法の1つ目
    pub(super) first: Option<Pick>,
    /// カーソルの下にあるもの (吸着の目印と仮の寸法を出す)
    pub(super) hover: Option<Pick>,
    /// 置いたばかりの注記の文字入力にフォーカスを移す
    pub(super) focus_note: bool,
    /// 注記の文字を打ち始めたときの一覧 (元に戻す用)
    pub(super) note_before: Option<Vec<Annotation>>,
}

/// 寸法を置いている間は、クリックで部品を選択しない
pub fn annotate_tool_off(tool: Res<AnnotateTool>) -> bool {
    tool.mode == Mode::Off
}

pub(super) fn cancel_with_escape(keys: Res<ButtonInput<KeyCode>>, mut tool: ResMut<AnnotateTool>) {
    if keys.just_pressed(KeyCode::Escape) {
        if tool.first.is_some() {
            tool.first = None;
        } else {
            tool.mode = Mode::Off;
        }
    }
}

/// 点 p から線分 ab までの距離 (画面上)
fn segment_distance(p: Vec2, a: Vec2, b: Vec2) -> f32 {
    let ab = b - a;
    let t = ((p - a).dot(ab) / ab.length_squared().max(f32::EPSILON)).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn annotate_input(
    buttons: Res<ButtonInput<MouseButton>>,
    keys: Res<ButtonInput<KeyCode>>,
    viewport: Res<ViewportRect>,
    window: Single<&Window, With<PrimaryWindow>>,
    camera: Single<(&Camera, &GlobalTransform), With<Camera3d>>,
    under_pointer: PartUnderPointer,
    model: Res<Model>,
    cache: Res<GeometryCache>,
    mut tool: ResMut<AnnotateTool>,
    mut annotations: ResMut<Annotations>,
    mut history: ResMut<History>,
) {
    if tool.mode == Mode::Off {
        tool.hover = None;
        tool.first = None;
        return;
    }
    let cursor = window
        .cursor_position()
        .filter(|&c| viewport.contains(c) && !viewport.pointer_on_ui);
    let Some(cursor) = cursor else {
        tool.hover = None;
        return;
    };
    let (camera, camera_transform) = *camera;
    let to_screen = |p: DVec3| camera.world_to_viewport(camera_transform, p.as_vec3()).ok();

    let hit = under_pointer.hit().map(|hit| (hit, hit.point));

    // 吸着や辺の候補は、画面上でカーソルの近くにある部品だけから探す
    let near_cursor = |id: NodeId| {
        let Some(bounds) = model.world_bounds(id) else {
            return false;
        };
        let corners: Vec<Vec2> = bounds.corners().into_iter().filter_map(to_screen).collect();
        let min = corners.iter().copied().reduce(Vec2::min);
        let max = corners.iter().copied().reduce(Vec2::max);
        min.zip(max).is_some_and(|(min, max)| {
            let margin = Vec2::splat(SNAP_PX);
            Rect::from_corners(min - margin, max + margin).contains(cursor)
        })
    };
    let candidates: Vec<NodeId> = part_ids(&model)
        .into_iter()
        .filter(|&id| model.is_shown(id) && near_cursor(id))
        .collect();

    tool.hover = match tool.mode {
        Mode::Off => None,
        Mode::PointDistance | Mode::Note => {
            // 頂点・辺の中点・(当たった面の) 中心のうち、カーソルに一番近いものに吸着する
            let mut best: Option<(f32, NodeId, DVec3)> = None;
            for &id in &candidates {
                let Some(geometry) = cache.get(id) else {
                    continue;
                };
                let m = model.world_matrix(id);
                let mut points = geometry.vertices.clone();
                points.extend(geometry.edges.iter().map(|e| polyline_midpoint(e)));
                if let Some((tag, _)) = hit
                    && tag.node == id
                    && let Some(face) = geometry.faces.get(tag.face)
                {
                    points.push(face.center);
                }
                for p in points {
                    let p = m.transform_point3(p);
                    if let Some(s) = to_screen(p) {
                        let d = s.distance(cursor);
                        if d < SNAP_PX && best.is_none_or(|(bd, ..)| d < bd) {
                            best = Some((d, id, p));
                        }
                    }
                }
            }
            let snapped = best.map(|(_, id, p)| (id, p, true));
            let free = hit.map(|(tag, p)| (tag.node, p.as_dvec3(), false));
            snapped.or(free).and_then(|(id, world, snapped)| {
                Some(Pick::Point {
                    anchor: Anchor::from_world(&model, id, world)?,
                    world,
                    snapped,
                })
            })
        }
        Mode::EdgeLength => {
            let mut best: Option<(f32, EdgeRef)> = None;
            for &id in &candidates {
                let Some(geometry) = cache.get(id) else {
                    continue;
                };
                let m = model.world_matrix(id);
                for (index, edge) in geometry.edges.iter().enumerate() {
                    let screen: Vec<Option<Vec2>> = edge
                        .iter()
                        .map(|&p| to_screen(m.transform_point3(p)))
                        .collect();
                    for w in screen.windows(2) {
                        let (Some(a), Some(b)) = (w[0], w[1]) else {
                            continue;
                        };
                        let d = segment_distance(cursor, a, b);
                        if d < EDGE_PICK_PX && best.is_none_or(|(bd, _)| d < bd) {
                            best = Some((
                                d,
                                EdgeRef {
                                    node: id,
                                    edge: index,
                                },
                            ));
                        }
                    }
                }
            }
            best.map(|(_, edge)| Pick::Edge(edge))
        }
        Mode::FaceDistance => hit.map(|(tag, _)| {
            Pick::Face(FaceRef {
                node: tag.node,
                face: tag.face,
            })
        }),
    };

    if !buttons.just_pressed(MouseButton::Left) || alt_pressed(&keys) {
        return;
    }
    let Some(pick) = tool.hover else {
        return;
    };
    let created = match (tool.mode, tool.first, pick) {
        (Mode::PointDistance, None, Pick::Point { .. })
        | (Mode::FaceDistance, None, Pick::Face(_)) => {
            tool.first = Some(pick);
            None
        }
        (
            Mode::PointDistance,
            Some(Pick::Point {
                anchor: a,
                world: wa,
                ..
            }),
            Pick::Point {
                anchor: b,
                world: wb,
                ..
            },
        ) if wa.distance(wb) > 1e-9 => {
            tool.first = None;
            Some(AnnotationKind::PointDistance { a, b })
        }
        (Mode::FaceDistance, Some(Pick::Face(a)), Pick::Face(b)) if a != b => {
            tool.first = None;
            Some(AnnotationKind::FaceDistance { a, b })
        }
        (Mode::EdgeLength, _, Pick::Edge(edge)) => Some(AnnotationKind::EdgeLength { edge }),
        (Mode::Note, _, Pick::Point { anchor, .. }) => {
            tool.focus_note = true;
            Some(AnnotationKind::Note {
                at: anchor,
                text: "メモ".to_string(),
            })
        }
        _ => None,
    };
    if let Some(kind) = created {
        let before = annotations.items.clone();
        let label = format!("{}を追加", kind.label());
        let id = annotations.add(kind);
        annotations.selected = Some(id);
        record_change(&mut history, &label, before, &annotations.items);
    }
}
