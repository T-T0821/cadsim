//! 3D 上の寸法と注記
//!
//! 3D ビュー右下の「寸法・注記」パネルで道具を選び、ビュー上をクリックして置く。
//! - 点間距離: 2点をクリック。頂点・辺の中点・面の中心の近くでは吸着する
//! - 辺の長さ: 辺をクリック (円弧などの曲線は線に沿った長さ)
//! - 面間距離: 面を2つクリック。平行な平面なら距離、平行でなければ面どうしの角度
//! - 注記: 部品の上をクリックして文字を置く (文字はパネルで編集)
//!
//! 寸法は「どの部品のどこか」で覚えるので、部品を動かすと寸法線も付いて動く。
//! 箱の点は箱の半寸法で割った -1..1 の値で覚えるので、箱の寸法を変えても同じ頂点や面に付いたまま。
//! 値は B-rep をテッセレーションした f64 のメッシュから計算し、表示のときだけ f32 にする。
//!
//! 寸法と注記はプロジェクトファイル (.plantwright) に保存され、追加・削除・文字の編集は
//! 元に戻す (Ctrl+Z) の対象になる。部品を消しても寸法は消さずに隠すだけなので、
//! 部品の削除を元に戻せば寸法も戻る (保存するときは部品のない寸法を書かない)。

mod geometry;
mod panel;
mod systems;
mod view;

pub use systems::{AnnotateTool, annotate_tool_off};

use crate::ui::dock::{self, Dock};
use plantwright_core::workspace::Tool;
use std::collections::HashMap;
use std::sync::Arc;

use bevy::{
    math::{DMat4, DVec3},
    prelude::*,
    window::PrimaryWindow,
};
use bevy_egui::{EguiContexts, EguiPrimaryContextPass, egui};
use plantwright_core::kernel::FaceMesh;
use plantwright_core::shape::tessellate_breps;
use serde::{Deserialize, Serialize};

use crate::document::history::{Command, History};
use crate::document::selection::Selection;
use crate::features::simulation::measure::MeasureTool;
use crate::ui::font::install_japanese_font;
use crate::ui::widgets::length;
use crate::viewport::camera::{ViewportRect, alt_pressed, keyboard_free};
use crate::viewport::gizmo::transform_gizmo_system;
use crate::viewport::picking::PartUnderPointer;
use plantwright_core::math::euler_deg_to_quat;
use plantwright_core::model::BoxPart;
use plantwright_core::model::Model;
use plantwright_core::model::NodeId;
use plantwright_core::model::NodeKind;

use geometry::{GeometryCache, forget_missing_picks, update_geometry_cache, yield_to_measure};
use panel::annotation_panel;
use systems::{annotate_input, cancel_with_escape};
use view::{AnnotationGizmos, configure_gizmos, draw_annotations, draw_labels};

/// 吸着する距離 (画面上のピクセル)
const SNAP_PX: f32 = 12.0;
/// 辺を拾う距離 (画面上のピクセル)
const EDGE_PICK_PX: f32 = 10.0;
/// これより角度差が小さい面は平行とみなす (ラジアン)
const PARALLEL_TOL: f64 = 1e-6;

const DIM_COLOR: Color = Color::srgb(0.10, 0.80, 0.90);
const SELECTED_COLOR: Color = Color::srgb(1.0, 0.35, 0.80);
const NOTE_COLOR: Color = Color::srgb(0.95, 0.80, 0.25);
const PREVIEW_COLOR: Color = Color::srgb(0.40, 1.0, 0.45);

pub struct AnnotationPlugin;

impl Plugin for AnnotationPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Annotations>()
            .init_resource::<AnnotateTool>()
            .init_resource::<GeometryCache>()
            .init_gizmo_group::<AnnotationGizmos>()
            .add_systems(Startup, configure_gizmos)
            .add_systems(
                EguiPrimaryContextPass,
                (annotation_panel, draw_labels)
                    .chain()
                    .after(install_japanese_font)
                    // UI がビューの領域とカーソルの位置を決めた後で描く
                    .after(transform_gizmo_system),
            )
            .add_systems(
                Update,
                (
                    update_geometry_cache,
                    forget_missing_picks,
                    yield_to_measure,
                    cancel_with_escape.run_if(keyboard_free),
                    annotate_input,
                    draw_annotations,
                )
                    .chain(),
            );
    }
}

// ---------------------------------------------------------------------------
// データ (保存の対象)
// ---------------------------------------------------------------------------

/// 部品上の1点。`local` は部品の「アンカー座標系」での位置 (`anchor_frame` を参照)。
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Anchor {
    pub node: NodeId,
    pub local: [f64; 3],
}

/// 部品の面。番号はビューのピッキング (`PartHit::face`) と同じ並び。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct FaceRef {
    pub node: NodeId,
    pub face: usize,
}

/// 部品の稜線。番号は `PartGeometry::edges` の並び。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct EdgeRef {
    pub node: NodeId,
    pub edge: usize,
}

#[derive(Clone, PartialEq, Debug)]
pub enum AnnotationKind {
    PointDistance { a: Anchor, b: Anchor },
    EdgeLength { edge: EdgeRef },
    FaceDistance { a: FaceRef, b: FaceRef },
    Note { at: Anchor, text: String },
}

impl AnnotationKind {
    fn label(&self) -> &'static str {
        match self {
            AnnotationKind::PointDistance { .. } => "点間距離",
            AnnotationKind::EdgeLength { .. } => "辺の長さ",
            AnnotationKind::FaceDistance { .. } => "面間距離",
            AnnotationKind::Note { .. } => "注記",
        }
    }

    fn nodes(&self) -> Vec<NodeId> {
        match self {
            AnnotationKind::PointDistance { a, b } => vec![a.node, b.node],
            AnnotationKind::EdgeLength { edge } => vec![edge.node],
            AnnotationKind::FaceDistance { a, b } => vec![a.node, b.node],
            AnnotationKind::Note { at, .. } => vec![at.node],
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Annotation {
    pub id: u32,
    pub kind: AnnotationKind,
}

#[derive(Resource)]
pub struct Annotations {
    pub items: Vec<Annotation>,
    pub next_id: u32,
    /// false なら寸法と注記をまとめて隠す
    pub visible: bool,
    /// パネルやラベルで選ばれている寸法・注記
    pub selected: Option<u32>,
}

impl Default for Annotations {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            next_id: 1,
            visible: true,
            selected: None,
        }
    }
}

impl Annotations {
    pub fn add(&mut self, kind: AnnotationKind) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        self.items.push(Annotation { id, kind });
        id
    }

    /// 寸法・注記の一覧を差し替える (元に戻す・やり直し)
    fn set_items(&mut self, items: Vec<Annotation>) {
        self.next_id = self
            .next_id
            .max(items.iter().map(|a| a.id + 1).max().unwrap_or(1));
        self.items = items;
        let selected = self.selected;
        if !self.items.iter().any(|a| Some(a.id) == selected) {
            self.selected = None;
        }
    }
}

/// 寸法・注記の変更1回分 (変更前と変更後の一覧)
struct AnnotationChange {
    label: String,
    before: Vec<Annotation>,
    after: Vec<Annotation>,
}

impl Command for AnnotationChange {
    fn label(&self) -> String {
        self.label.clone()
    }

    fn undo(&self, world: &mut World) {
        world
            .resource_mut::<Annotations>()
            .set_items(self.before.clone());
    }

    fn redo(&self, world: &mut World) {
        world
            .resource_mut::<Annotations>()
            .set_items(self.after.clone());
    }
}

fn record_change(
    history: &mut History,
    label: &str,
    before: Vec<Annotation>,
    after: &[Annotation],
) {
    if before != after {
        history.push(AnnotationChange {
            label: label.to_string(),
            before,
            after: after.to_vec(),
        });
    }
}

// ---------------------------------------------------------------------------
// ファイルに書く形 (.plantwright の "annotations")
// ---------------------------------------------------------------------------

/// 部品はアセンブリの木の中の位置 (最上位から順にたどる子の番号) で指す。
/// ノードの id は開き直すと変わるため。
pub type NodePath = Vec<usize>;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct AnchorRecord {
    pub node: NodePath,
    /// 箱なら半寸法で割った値 (-1..1)、取り込んだ部品なら部品の座標系
    pub local: [f64; 3],
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct FaceRecord {
    pub node: NodePath,
    pub face: usize,
}

/// 寸法・注記1つ分。JSON では `"type"` で見分ける。
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "type")]
pub enum AnnotationRecord {
    PointDistance { a: AnchorRecord, b: AnchorRecord },
    EdgeLength { node: NodePath, edge: usize },
    FaceDistance { a: FaceRecord, b: FaceRecord },
    Note { at: AnchorRecord, text: String },
}

pub fn node_path(model: &Model, id: NodeId) -> Option<NodePath> {
    model
        .ancestors(id)
        .iter()
        .map(|&a| {
            let siblings = match model.get(a)?.parent {
                Some(parent) => &model.get(parent)?.children,
                None => &model.roots,
            };
            siblings.iter().position(|&s| s == a)
        })
        .collect()
}

pub fn node_at_path(model: &Model, path: &[usize]) -> Option<NodeId> {
    let (&first, rest) = path.split_first()?;
    let mut id = *model.roots[..].get(first)?;
    for &index in rest {
        id = *model.get(id)?.children[..].get(index)?;
    }
    Some(id)
}

/// 保存する形にする。部品が消えている寸法・注記は書かない。
pub fn to_records(annotations: &Annotations, model: &Model) -> Vec<AnnotationRecord> {
    let path = |id: NodeId| {
        model
            .get(id)
            .is_some_and(|n| n.kind.is_part())
            .then(|| node_path(model, id))
            .flatten()
    };
    let anchor = |a: &Anchor| {
        Some(AnchorRecord {
            node: path(a.node)?,
            local: a.local,
        })
    };
    let face = |f: &FaceRef| {
        Some(FaceRecord {
            node: path(f.node)?,
            face: f.face,
        })
    };
    annotations
        .items
        .iter()
        .filter_map(|a| match &a.kind {
            AnnotationKind::PointDistance { a, b } => Some(AnnotationRecord::PointDistance {
                a: anchor(a)?,
                b: anchor(b)?,
            }),
            AnnotationKind::EdgeLength { edge } => Some(AnnotationRecord::EdgeLength {
                node: path(edge.node)?,
                edge: edge.edge,
            }),
            AnnotationKind::FaceDistance { a, b } => Some(AnnotationRecord::FaceDistance {
                a: face(a)?,
                b: face(b)?,
            }),
            AnnotationKind::Note { at, text } => Some(AnnotationRecord::Note {
                at: anchor(at)?,
                text: text.clone(),
            }),
        })
        .collect()
}

impl Annotations {
    /// ファイルから読む。指している部品が見つからないものは飛ばし、その件数を返す。
    pub fn from_records(records: &[AnnotationRecord], model: &Model) -> (Self, usize) {
        let part = |path: &NodePath| {
            node_at_path(model, path).filter(|&id| model.get(id).is_some_and(|n| n.kind.is_part()))
        };
        let anchor = |a: &AnchorRecord| {
            Some(Anchor {
                node: part(&a.node)?,
                local: a.local,
            })
            .filter(|a| a.local.iter().all(|v| v.is_finite()))
        };
        let face = |f: &FaceRecord| {
            Some(FaceRef {
                node: part(&f.node)?,
                face: f.face,
            })
        };
        let mut annotations = Self::default();
        let mut skipped = 0;
        for record in records {
            let kind = match record {
                AnnotationRecord::PointDistance { a, b } => anchor(a)
                    .zip(anchor(b))
                    .map(|(a, b)| AnnotationKind::PointDistance { a, b }),
                AnnotationRecord::EdgeLength { node, edge } => {
                    part(node).map(|node| AnnotationKind::EdgeLength {
                        edge: EdgeRef { node, edge: *edge },
                    })
                }
                AnnotationRecord::FaceDistance { a, b } => face(a)
                    .zip(face(b))
                    .map(|(a, b)| AnnotationKind::FaceDistance { a, b }),
                AnnotationRecord::Note { at, text } => anchor(at).map(|at| AnnotationKind::Note {
                    at,
                    text: text.clone(),
                }),
            };
            match kind {
                Some(kind) => {
                    annotations.add(kind);
                }
                None => skipped += 1,
            }
        }
        (annotations, skipped)
    }
}

#[cfg(test)]
mod tests;
