//! 寸法線と注記の描画 (3D のギズモと画面上の文字)

use super::geometry::{Measure, face_measure, resolve, world_face};
use super::systems::Pick;
use super::*;

/// 寸法線用のギズモ。形状に隠れないよう手前に描く。
#[derive(Default, Reflect, GizmoConfigGroup)]
pub(super) struct AnnotationGizmos;

pub(super) fn configure_gizmos(mut store: ResMut<GizmoConfigStore>) {
    let (config, _) = store.config_mut::<AnnotationGizmos>();
    config.depth_bias = -1.0;
    config.line.width = 2.5;
}

fn dimension_line(gizmos: &mut Gizmos<AnnotationGizmos>, a: DVec3, b: DVec3, color: Color) {
    let (a, b) = (a.as_vec3(), b.as_vec3());
    let length = a.distance(b);
    if length < 1e-6 {
        return;
    }
    // 矢じりは寸法線の長さに対して控えめな大きさにする
    gizmos
        .arrow(a, b, color)
        .with_double_end()
        .with_tip_length(length * 0.08);
}

fn draw_face(
    gizmos: &mut Gizmos<AnnotationGizmos>,
    model: &Model,
    cache: &GeometryCache,
    f: FaceRef,
    color: Color,
) {
    let Some(face) = cache.face(f) else {
        return;
    };
    let m = model.world_matrix(f.node);
    for [a, b] in &face.outline {
        gizmos.line(
            m.transform_point3(*a).as_vec3(),
            m.transform_point3(*b).as_vec3(),
            color,
        );
    }
}

fn draw_edge(
    gizmos: &mut Gizmos<AnnotationGizmos>,
    model: &Model,
    cache: &GeometryCache,
    e: EdgeRef,
    color: Color,
) {
    if let Some(points) = cache.edge(e) {
        let m = model.world_matrix(e.node);
        gizmos.linestrip(
            points.iter().map(|&p| m.transform_point3(p).as_vec3()),
            color,
        );
    }
}

pub(super) fn draw_annotations(
    mut gizmos: Gizmos<AnnotationGizmos>,
    model: Res<Model>,
    cache: Res<GeometryCache>,
    annotations: Res<Annotations>,
    tool: Res<AnnotateTool>,
) {
    if annotations.visible {
        for annotation in &annotations.items {
            let Some(r) = resolve(&annotation.kind, &model, &cache) else {
                continue;
            };
            let selected = annotations.selected == Some(annotation.id);
            let color = if selected { SELECTED_COLOR } else { DIM_COLOR };
            match (r.line, r.measure) {
                // 平行でない面の角度は、中心どうしを細い線で結ぶだけ
                (Some((a, b)), Some(Measure::Angle(_))) => {
                    gizmos.line(a.as_vec3(), b.as_vec3(), color.with_alpha(0.6));
                }
                (Some((a, b)), _) => dimension_line(&mut gizmos, a, b, color),
                _ => {}
            }
            if let Some(curve) = &r.curve {
                gizmos.linestrip(curve.iter().map(|p| p.as_vec3()), color);
            }
            if selected && let AnnotationKind::FaceDistance { a, b } = annotation.kind {
                draw_face(&mut gizmos, &model, &cache, a, color);
                draw_face(&mut gizmos, &model, &cache, b, color);
            }
        }
    }

    // 置いている途中の仮表示
    for pick in [tool.first, tool.hover].into_iter().flatten() {
        match pick {
            Pick::Edge(e) => draw_edge(&mut gizmos, &model, &cache, e, PREVIEW_COLOR),
            Pick::Face(f) => draw_face(&mut gizmos, &model, &cache, f, PREVIEW_COLOR),
            Pick::Point { .. } => {}
        }
    }
    if let Some((_, a, b)) = preview_measure(&tool, &model, &cache) {
        dimension_line(&mut gizmos, a, b, PREVIEW_COLOR);
    }
}

/// 置いている途中の寸法 (値, 始点, 終点)
fn preview_measure(
    tool: &AnnotateTool,
    model: &Model,
    cache: &GeometryCache,
) -> Option<(Measure, DVec3, DVec3)> {
    match (tool.first, tool.hover?) {
        (Some(Pick::Point { world: a, .. }), Pick::Point { world: b, .. }) => {
            Some((Measure::Length(a.distance(b)), a, b))
        }
        (_, Pick::Edge(edge)) => {
            let r = resolve(&AnnotationKind::EdgeLength { edge }, model, cache)?;
            let (a, b) = r.line.unwrap_or((r.label_at, r.label_at));
            Some((r.measure?, a, b))
        }
        (Some(Pick::Face(a)), Pick::Face(b)) if a != b => {
            let (a, b) = (world_face(model, cache, a)?, world_face(model, cache, b)?);
            Some(face_measure(&a, &b))
        }
        _ => None,
    }
}

fn to_egui(c: Color) -> egui::Color32 {
    let [r, g, b, a] = c.to_srgba().to_u8_array();
    egui::Color32::from_rgba_unmultiplied(r, g, b, a)
}

/// 寸法の値と注記の文字を、ビュー上にラベルとして描く。ラベルをクリックすると選択できる。
pub(super) fn draw_labels(
    mut contexts: EguiContexts,
    camera: Single<(&Camera, &GlobalTransform), With<Camera3d>>,
    mut viewport: ResMut<ViewportRect>,
    model: Res<Model>,
    cache: Res<GeometryCache>,
    mut annotations: ResMut<Annotations>,
    tool: Res<AnnotateTool>,
) -> Result {
    let ctx = contexts.ctx_mut()?;
    let (camera, camera_transform) = *camera;
    let view = viewport.rect.map(|r| {
        egui::Rect::from_min_max(egui::pos2(r.min.x, r.min.y), egui::pos2(r.max.x, r.max.y))
    });
    let to_screen = |p: DVec3| {
        camera
            .world_to_viewport(camera_transform, p.as_vec3())
            .ok()
            .map(|v| egui::pos2(v.x, v.y))
            .filter(|p| view.is_none_or(|r| r.contains(*p)))
    };
    let mut painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Background,
        egui::Id::new("annotation_leaders"),
    ));
    if let Some(view) = view {
        painter.set_clip_rect(view);
    }

    let mut clicked = None;
    if annotations.visible {
        for annotation in &annotations.items {
            let Some(r) = resolve(&annotation.kind, &model, &cache) else {
                continue;
            };
            let Some(at) = to_screen(r.label_at) else {
                continue;
            };
            let selected = annotations.selected == Some(annotation.id);
            let accent = to_egui(if selected { SELECTED_COLOR } else { DIM_COLOR });
            let (text, fill, text_color, pos, pivot) = match (&annotation.kind, r.measure) {
                (AnnotationKind::Note { text, .. }, _) => {
                    // 注記は付く点から右上に引き出して置く
                    let pos = at + egui::vec2(36.0, -36.0);
                    let leader = to_egui(if selected { SELECTED_COLOR } else { NOTE_COLOR });
                    painter.line_segment([at, pos], egui::Stroke::new(1.5, leader));
                    painter.circle_filled(at, 3.5, leader);
                    let fill = egui::Color32::from_rgb(255, 243, 170);
                    let text_color = egui::Color32::from_gray(20);
                    (
                        text.clone(),
                        fill,
                        text_color,
                        pos,
                        egui::Align2::LEFT_BOTTOM,
                    )
                }
                (_, Some(m)) => {
                    let fill = egui::Color32::from_rgba_unmultiplied(20, 24, 30, 230);
                    let text = m.text(&model.unit);
                    let pivot = egui::Align2::CENTER_CENTER;
                    (text, fill, egui::Color32::WHITE, at, pivot)
                }
                _ => continue,
            };
            // ラベルはパネルより奥に描き、ラベルの上ではビューのクリックが効かないようにする (下で)
            let response = egui::Area::new(egui::Id::new(("annotation_label", annotation.id)))
                .fixed_pos(pos)
                .pivot(pivot)
                .order(egui::Order::Background)
                .constrain(false)
                .show(ctx, |ui| {
                    egui::Frame::new()
                        .fill(fill)
                        .stroke(egui::Stroke::new(if selected { 2.0 } else { 1.0 }, accent))
                        .corner_radius(4.0)
                        .inner_margin(egui::Margin::symmetric(6, 3))
                        .show(ui, |ui| {
                            let text = egui::RichText::new(text).color(text_color);
                            let label = egui::Label::new(text)
                                .wrap_mode(egui::TextWrapMode::Extend)
                                .selectable(false)
                                .sense(egui::Sense::click());
                            ui.add(label).clicked()
                        })
                        .inner
                });
            if response.inner {
                clicked = Some(annotation.id);
            }
            if response.response.contains_pointer() {
                viewport.pointer_on_ui = true;
            }
        }
    }
    if clicked.is_some() {
        annotations.selected = clicked;
    }

    // 吸着の目印と、置いている途中の値
    if let Some(Pick::Point { world, snapped, .. }) = tool.hover
        && let Some(p) = to_screen(world)
    {
        let stroke = egui::Stroke::new(2.0, to_egui(PREVIEW_COLOR));
        if snapped {
            let rect = egui::Rect::from_center_size(p, egui::vec2(11.0, 11.0));
            painter.rect_stroke(rect, 0.0, stroke, egui::StrokeKind::Middle);
        } else {
            painter.circle_stroke(p, 4.0, stroke);
        }
    }
    if let Some((measure, a, b)) = preview_measure(&tool, &model, &cache)
        && let Some(p) = to_screen((a + b) / 2.0)
    {
        let galley = painter.layout_no_wrap(
            measure.text(&model.unit),
            egui::FontId::proportional(15.0),
            to_egui(PREVIEW_COLOR),
        );
        let rect = egui::Align2::CENTER_BOTTOM
            .anchor_size(p + egui::vec2(0.0, -12.0), galley.size())
            .expand2(egui::vec2(6.0, 3.0));
        let fill = egui::Color32::from_rgba_unmultiplied(20, 24, 30, 230);
        painter.rect_filled(rect, 4.0, fill);
        painter.galley(
            rect.shrink2(egui::vec2(6.0, 3.0)).min,
            galley,
            egui::Color32::WHITE,
        );
    }
    Ok(())
}
