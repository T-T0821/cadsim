//! 部品の形状 (頂点・稜線・面) と、寸法の値と描く位置 (ワールド座標)

use super::systems::Mode;
use super::*;

/// アンカー座標系 → ワールド。
/// 箱は「箱の中心・箱の向き・半寸法で割った」座標系なので、寸法を変えても同じ頂点に付いて行く。
/// 取り込んだ部品は部品の座標系そのもの。
fn anchor_frame(model: &Model, node: NodeId) -> Option<DMat4> {
    let world = model.world_matrix(node);
    match &model.get(node)?.kind {
        NodeKind::Box(part) => Some(world * box_frame(part)),
        NodeKind::Imported { .. } | NodeKind::StandardBody { .. } => Some(world),
        NodeKind::Assembly { .. } | NodeKind::Standard(_) => None,
    }
}

fn box_frame(part: &BoxPart) -> DMat4 {
    DMat4::from_scale_rotation_translation(
        DVec3::from(part.size) / 2.0,
        euler_deg_to_quat(part.rotation_deg),
        DVec3::from(part.position),
    )
}

impl Anchor {
    pub(super) fn world(&self, model: &Model) -> Option<DVec3> {
        Some(anchor_frame(model, self.node)?.transform_point3(DVec3::from(self.local)))
    }

    pub(super) fn from_world(model: &Model, node: NodeId, world: DVec3) -> Option<Self> {
        let frame = anchor_frame(model, node)?;
        Some(Self {
            node,
            local: frame.inverse().transform_point3(world).to_array(),
        })
    }
}

#[derive(Clone, Debug)]
pub(super) struct FaceGeometry {
    /// 面の輪郭の線分 (強調表示用)
    pub(super) outline: Vec<[DVec3; 2]>,
    /// 面積で重み付けした中心
    pub(super) center: DVec3,
    /// 単位法線 (向きは問わない)
    pub(super) normal: DVec3,
    /// 平面か (曲面なら面間距離は中心どうしで測る)
    pub(super) planar: bool,
}

/// 部品の座標系 (ノードの配置を掛ける前) での頂点・稜線・面
#[derive(Clone, Debug, Default)]
pub(super) struct PartGeometry {
    pub(super) vertices: Vec<DVec3>,
    /// 稜線のポリライン
    pub(super) edges: Vec<Vec<DVec3>>,
    pub(super) faces: Vec<FaceGeometry>,
}

pub(super) fn polyline_length(points: &[DVec3]) -> f64 {
    points.windows(2).map(|w| w[0].distance(w[1])).sum()
}

/// 線に沿って半分の長さの位置
pub(super) fn polyline_midpoint(points: &[DVec3]) -> DVec3 {
    let half = polyline_length(points) / 2.0;
    let mut walked = 0.0;
    for w in points.windows(2) {
        let step = w[0].distance(w[1]);
        if walked + step >= half && step > 0.0 {
            return w[0].lerp(w[1], (half - walked) / step);
        }
        walked += step;
    }
    points.first().copied().unwrap_or_default()
}

fn same_point(a: DVec3, b: DVec3) -> bool {
    a.distance_squared(b) < 1e-18
}

fn push_unique(points: &mut Vec<DVec3>, p: DVec3) {
    if !points.iter().any(|&q| same_point(q, p)) {
        points.push(p);
    }
}

/// 箱の許容誤差 (平面だけなので三角形の数には効かない)
const BOX_TOL: f64 = 0.005;

/// 三角形メッシュの面から中心・法線・輪郭を求める
pub(super) fn mesh_face_geometry(poly: &FaceMesh) -> FaceGeometry {
    let positions = &poly.positions;
    let mut area_sum = 0.0;
    let mut center = DVec3::ZERO;
    let mut normal_sum = DVec3::ZERO;
    let mut normals = Vec::new();
    // 1つの三角形にしか使われていない辺が輪郭
    let mut edge_use: HashMap<(usize, usize), (usize, [DVec3; 2])> = HashMap::new();
    for tri in &poly.triangles {
        let idx = tri.map(|v| v as usize);
        let [a, b, c] = idx.map(|i| positions[i]);
        let cross = (b - a).cross(c - a);
        let area = cross.length() / 2.0;
        area_sum += area;
        center += (a + b + c) / 3.0 * area;
        normal_sum += cross;
        normals.push(cross.normalize_or_zero());
        for (i, j) in [(0, 1), (1, 2), (2, 0)] {
            let key = (idx[i].min(idx[j]), idx[i].max(idx[j]));
            edge_use
                .entry(key)
                .or_insert((0, [positions[idx[i]], positions[idx[j]]]))
                .0 += 1;
        }
    }
    let normal = normal_sum.normalize_or_zero();
    let planar = normals
        .iter()
        .all(|n| *n == DVec3::ZERO || n.dot(normal) > 1.0 - 1e-6);
    FaceGeometry {
        outline: edge_use
            .into_values()
            .filter(|(count, _)| *count == 1)
            .map(|(_, seg)| seg)
            .collect(),
        center: if area_sum > 0.0 {
            center / area_sum
        } else {
            positions.iter().copied().sum::<DVec3>() / positions.len().max(1) as f64
        },
        normal,
        planar,
    }
}

/// 部品の形状のメッシュから取り出す。面の並びは `ImportedShape::faces` の並び
/// (= ビューのピッキングの面番号)。
fn imported_geometry(faces: &[FaceMesh], edges: &[Vec<DVec3>]) -> PartGeometry {
    let mut g = PartGeometry {
        faces: faces.iter().map(mesh_face_geometry).collect(),
        ..default()
    };
    for line in edges {
        let points = line.clone();
        if let (Some(&first), Some(&last)) = (points.first(), points.last()) {
            push_unique(&mut g.vertices, first);
            push_unique(&mut g.vertices, last);
            g.edges.push(points);
        }
    }
    g
}

pub(super) fn node_geometry(kind: &NodeKind) -> Option<PartGeometry> {
    match kind {
        NodeKind::Box(part) => {
            let (faces, edges) = tessellate_breps(&[part.build_solid().ok()?], BOX_TOL);
            Some(imported_geometry(&faces, &edges))
        }
        NodeKind::Imported { shape, .. } | NodeKind::StandardBody { shape, .. } => {
            Some(imported_geometry(&shape.faces, &shape.edges))
        }
        NodeKind::Assembly { .. } | NodeKind::Standard(_) => None,
    }
}

#[derive(PartialEq)]
enum CacheKey {
    Box([[f64; 3]; 3]),
    Shape(usize),
}

/// 部品ごとの形状のキャッシュ。箱はパラメータが変わったときだけ作り直し、
/// 取り込んだ部品は同じ形状のインスタンスで共有する。
#[derive(Resource, Default)]
pub(super) struct GeometryCache {
    nodes: HashMap<NodeId, (CacheKey, Arc<PartGeometry>)>,
    shapes: HashMap<usize, Arc<PartGeometry>>,
}

impl GeometryCache {
    pub(super) fn get(&self, node: NodeId) -> Option<&PartGeometry> {
        self.nodes.get(&node).map(|(_, g)| g.as_ref())
    }

    pub(super) fn face(&self, f: FaceRef) -> Option<&FaceGeometry> {
        self.get(f.node)?.faces.get(f.face)
    }

    pub(super) fn edge(&self, e: EdgeRef) -> Option<&[DVec3]> {
        self.get(e.node)?.edges.get(e.edge).map(Vec::as_slice)
    }

    /// モデルの変更に合わせて、変わった部品の形状だけ作り直す
    pub(super) fn update(&mut self, model: &Model) {
        let ids = part_ids(model);
        self.nodes.retain(|id, _| ids.contains(id));
        for id in ids {
            let Some(node) = model.get(id) else {
                continue;
            };
            let key = match &node.kind {
                NodeKind::Box(part) => CacheKey::Box([part.size, part.position, part.rotation_deg]),
                NodeKind::Imported { shape, .. } | NodeKind::StandardBody { shape, .. } => {
                    CacheKey::Shape(shape.id)
                }
                NodeKind::Assembly { .. } | NodeKind::Standard(_) => continue,
            };
            if self.nodes.get(&id).is_some_and(|(k, _)| *k == key) {
                continue;
            }
            let geometry = match (&node.kind, &key) {
                (
                    NodeKind::Imported { .. } | NodeKind::StandardBody { .. },
                    CacheKey::Shape(shape),
                ) => self
                    .shapes
                    .entry(*shape)
                    .or_insert_with(|| Arc::new(node_geometry(&node.kind).unwrap_or_default()))
                    .clone(),
                _ => Arc::new(node_geometry(&node.kind).unwrap_or_default()),
            };
            self.nodes.insert(id, (key, geometry));
        }
    }
}

/// モデル中のすべての部品 (アセンブリを除く)
pub(super) fn part_ids(model: &Model) -> Vec<NodeId> {
    model
        .roots
        .iter()
        .flat_map(|&r| model.subtree(r))
        .filter(|&id| model.get(id).is_some_and(|n| n.kind.is_part()))
        .collect()
}

pub(super) fn update_geometry_cache(model: Res<Model>, mut cache: ResMut<GeometryCache>) {
    if model.is_changed() {
        cache.update(&model);
    }
}

/// 部品がすべてあるか (部品を消した寸法は、元に戻すときのために残して隠す)
pub(super) fn parts_exist(kind: &AnnotationKind, model: &Model, cache: &GeometryCache) -> bool {
    let refs_ok = match *kind {
        AnnotationKind::FaceDistance { a, b } => cache.face(a).is_some() && cache.face(b).is_some(),
        AnnotationKind::EdgeLength { edge } => cache.edge(edge).is_some(),
        _ => true,
    };
    refs_ok
        && kind
            .nodes()
            .into_iter()
            .all(|id| model.get(id).is_some_and(|n| n.kind.is_part()))
}

/// 置いている途中の1点目の部品が消えたら取り消す
pub(super) fn forget_missing_picks(model: Res<Model>, mut tool: ResMut<AnnotateTool>) {
    if model.is_changed() && tool.first.is_some_and(|p| model.get(p.node()).is_none()) {
        tool.first = None;
    }
}

/// シミュレーションの距離計測 (M) を始めたら、寸法の道具はやめる
pub(super) fn yield_to_measure(measure: Res<MeasureTool>, mut tool: ResMut<AnnotateTool>) {
    if measure.is_changed() && measure.active && tool.mode != Mode::Off {
        tool.mode = Mode::Off;
    }
}

// ---------------------------------------------------------------------------
// 寸法の値と描く位置 (ワールド座標)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Measure {
    Length(f64),
    /// 度
    Angle(f64),
}

impl Measure {
    pub(super) fn text(self, unit: &str) -> String {
        match self {
            Measure::Length(v) => length(v, unit),
            Measure::Angle(v) => format!("{v:.1}°"),
        }
    }
}

/// ワールド座標に置いた面
pub(super) struct WorldFace {
    center: DVec3,
    normal: DVec3,
    planar: bool,
}

pub(super) fn world_face(model: &Model, cache: &GeometryCache, f: FaceRef) -> Option<WorldFace> {
    let face = cache.face(f)?;
    let m = model.world_matrix(f.node);
    Some(WorldFace {
        center: m.transform_point3(face.center),
        normal: m.transform_vector3(face.normal).normalize_or_zero(),
        planar: face.planar,
    })
}

/// 2つの面の関係。平行な平面なら面 a の中心から面 b へ下ろした垂線の長さ、
/// 平行でない平面なら角度、曲面を含むなら中心どうしの距離。
pub(super) fn face_measure(a: &WorldFace, b: &WorldFace) -> (Measure, DVec3, DVec3) {
    if !(a.planar && b.planar) {
        return (
            Measure::Length(a.center.distance(b.center)),
            a.center,
            b.center,
        );
    }
    let angle = a.normal.dot(b.normal).abs().min(1.0).acos();
    if angle < PARALLEL_TOL {
        let d = (a.center - b.center).dot(b.normal);
        (Measure::Length(d.abs()), a.center, a.center - d * b.normal)
    } else {
        (Measure::Angle(angle.to_degrees()), a.center, b.center)
    }
}

/// 描画用に、寸法・注記をワールド座標に解決したもの
pub(super) struct Resolved {
    pub(super) measure: Option<Measure>,
    /// 寸法線 (始点, 終点)
    pub(super) line: Option<(DVec3, DVec3)>,
    /// 曲がった辺の形 (辺の長さで、辺が直線でないとき)
    pub(super) curve: Option<Vec<DVec3>>,
    /// ラベルを置く位置 (注記なら注記の付く点)
    pub(super) label_at: DVec3,
}

pub(super) fn resolve(
    kind: &AnnotationKind,
    model: &Model,
    cache: &GeometryCache,
) -> Option<Resolved> {
    if !parts_exist(kind, model, cache) || !kind.nodes().into_iter().all(|n| model.is_shown(n)) {
        return None;
    }
    match kind {
        AnnotationKind::PointDistance { a, b } => {
            let (a, b) = (a.world(model)?, b.world(model)?);
            Some(Resolved {
                measure: Some(Measure::Length(a.distance(b))),
                line: Some((a, b)),
                curve: None,
                label_at: (a + b) / 2.0,
            })
        }
        AnnotationKind::EdgeLength { edge } => {
            let m = model.world_matrix(edge.node);
            let points: Vec<DVec3> = cache
                .edge(*edge)?
                .iter()
                .map(|&p| m.transform_point3(p))
                .collect();
            let (first, last) = (*points.first()?, *points.last()?);
            let length = polyline_length(&points);
            let straight = (length - first.distance(last)).abs() < 1e-9 * length.max(1.0);
            Some(Resolved {
                measure: Some(Measure::Length(length)),
                line: straight.then_some((first, last)),
                label_at: polyline_midpoint(&points),
                curve: (!straight).then_some(points),
            })
        }
        AnnotationKind::FaceDistance { a, b } => {
            let (a, b) = (world_face(model, cache, *a)?, world_face(model, cache, *b)?);
            let (measure, start, end) = face_measure(&a, &b);
            Some(Resolved {
                measure: Some(measure),
                line: Some((start, end)),
                curve: None,
                label_at: (start + end) / 2.0,
            })
        }
        AnnotationKind::Note { at, .. } => Some(Resolved {
            measure: None,
            line: None,
            curve: None,
            label_at: at.world(model)?,
        }),
    }
}

/// 一覧に出す値の文字列
pub(super) fn value_text(kind: &AnnotationKind, model: &Model, cache: &GeometryCache) -> String {
    if let AnnotationKind::Note { text, .. } = kind {
        // 一覧の幅が広がりすぎないよう、1行目の先頭だけ出す
        let first = text.lines().next().unwrap_or("");
        let mut short: String = first.chars().take(12).collect();
        if short.len() < first.len() {
            short.push('…');
        }
        return short;
    }
    resolve(kind, model, cache)
        .and_then(|r| r.measure)
        .map_or("-".to_string(), |m| m.text(&model.unit))
}
