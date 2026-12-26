//! 右側の設定欄のうち、アクチュエータと動きの形

use super::*;

pub(super) fn actuator_editor(
    ui: &mut egui::Ui,
    chart: &mut TimingChart,
    model: &Model,
    selection: &Selection,
    id: u32,
    state: &mut ChartUiState,
) {
    // 載せ先の候補: 自分自身と、自分の上に載っているもの以外
    let mount_candidates: Vec<(u32, String)> = chart
        .actuators
        .iter()
        .filter(|a| a.id != id && !chart.is_mounted_under(a.id, id))
        .map(|a| (a.id, a.name.clone()))
        .collect();
    let mount_name = |mount: Option<u32>| {
        mount
            .and_then(|m| mount_candidates.iter().find(|(c, _)| *c == m))
            .map_or("(固定)".to_string(), |(_, name)| name.clone())
    };
    let cams: Vec<(u32, String)> = chart.cams.iter().map(|c| (c.id, c.name.clone())).collect();
    let Some(actuator) = chart.actuator_mut(id) else {
        return;
    };

    ui.strong("アクチュエータ");
    // 動かす部品: ツリーやビューで選んだノードを追加する。アセンブリを追加すると子孫がまとめて動く。
    // 作ったらまず部品を割り当てるので、設定欄の下に隠れないよう名前や寸法より先に出す。
    ui.label("動かす部品:");
    let mut remove: Option<NodeId> = None;
    for &node in &actuator.parts {
        ui.horizontal(|ui| {
            if ui.small_button("✖").on_hover_text("外す").clicked() {
                remove = Some(node);
            }
            match model.get(node) {
                Some(_) => ui.label(model.path_label(node)),
                None => ui.weak(format!("(削除された部品 #{node})")),
            };
        });
    }
    if let Some(node) = remove {
        actuator.parts.retain(|p| *p != node);
    }
    let selected = selection.node.filter(|n| model.get(*n).is_some());
    let can_add = selected.is_some_and(|n| !actuator.parts.contains(&n));
    let add_label = match selected {
        Some(n) => format!(
            "+ 選択中の「{}」を追加",
            model.get(n).map_or("", |n| n.name.as_str())
        ),
        None => "+ 選択中の部品を追加 (ツリーかビューで選択)".to_string(),
    };
    if ui
        .add_enabled(can_add, egui::Button::new(add_label))
        .clicked()
        && let Some(node) = selected
    {
        actuator.parts.push(node);
    }
    ui.add_space(4.0);
    egui::Grid::new("actuator_editor")
        .num_columns(2)
        .show(ui, |ui| {
            ui.label("名前");
            ui.text_edit_singleline(&mut actuator.name);
            ui.end_row();

            ui.label("種類");
            egui::ComboBox::from_id_salt("actuator_kind")
                .selected_text(actuator.kind.label())
                .show_ui(ui, |ui| {
                    for kind in ActuatorKind::ALL {
                        ui.selectable_value(&mut actuator.kind, kind, kind.label());
                    }
                });
            ui.end_row();

            ui.label(if actuator.kind == ActuatorKind::RotaryTable {
                "回転軸"
            } else {
                "方向"
            });
            ui.horizontal(|ui| {
                for axis in Axis::ALL {
                    let selected = actuator.custom_axis.is_none() && actuator.axis == axis;
                    if ui.selectable_label(selected, axis.label()).clicked() {
                        actuator.axis = axis;
                        actuator.custom_axis = None;
                    }
                }
                if let Some([x, y, z]) = actuator.custom_axis {
                    let _ = ui
                        .selectable_label(true, "斜め")
                        .on_hover_text(format!(
                            "URDF などから読み込んだ斜めの軸 ({x:.3}, {y:.3}, {z:.3})。\nX / Y / Z を押すとそちらに変わります"
                        ));
                }
                ui.checkbox(&mut actuator.reversed, "逆向き");
            });
            ui.end_row();

            match actuator.kind {
                ActuatorKind::Cylinder => {
                    ui.label("ストローク");
                    ui.add(
                        egui::DragValue::new(&mut actuator.stroke)
                            .speed(0.01)
                            .range(0.0..=100.0),
                    );
                    ui.end_row();
                }
                ActuatorKind::RotaryTable => {
                    ui.label("回転中心 X/Y/Z");
                    ui.horizontal(|ui| {
                        for v in &mut actuator.pivot {
                            ui.add(egui::DragValue::new(v).speed(0.05));
                        }
                    });
                    ui.end_row();
                }
                ActuatorKind::LinearAxis => {}
            }

            ui.label("加減速");
            let current = match actuator.easing {
                Easing::Cam(cam) => cams
                    .iter()
                    .find(|(c, _)| *c == cam)
                    .map_or("電子カム".to_string(), |(_, name)| {
                        format!("電子カム: {name}")
                    }),
                easing => easing.label().to_string(),
            };
            egui::ComboBox::from_id_salt("easing")
                .selected_text(current)
                .show_ui(ui, |ui| {
                    for easing in Easing::BASIC {
                        let selected = actuator.easing.same_kind(easing);
                        if ui.selectable_label(selected, easing.label()).clicked() && !selected {
                            actuator.easing = easing;
                        }
                    }
                    for (cam, name) in &cams {
                        ui.selectable_value(
                            &mut actuator.easing,
                            Easing::Cam(*cam),
                            format!("電子カム: {name}"),
                        );
                    }
                });
            ui.end_row();
            if let Easing::Trapezoid { accel } = &mut actuator.easing {
                ui.label("加速の割合");
                let mut percent = *accel * 100.0;
                if ui
                    .add(
                        egui::DragValue::new(&mut percent)
                            .speed(0.5)
                            .range(1.0..=50.0)
                            .suffix(" %"),
                    )
                    .on_hover_text("動作時間のうち、加速 (と減速) にかける時間の割合")
                    .changed()
                {
                    *accel = percent / 100.0;
                }
                ui.end_row();
            }

            ui.label("標準動作時間");
            ui.add(
                egui::DragValue::new(&mut actuator.default_duration)
                    .speed(0.01)
                    .range(0.0..=60.0)
                    .suffix(" s"),
            );
            ui.end_row();

            ui.label("載せ先");
            egui::ComboBox::from_id_salt("mounted_on")
                .selected_text(mount_name(actuator.mounted_on))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut actuator.mounted_on, None, "(固定)");
                    for (candidate, name) in &mount_candidates {
                        ui.selectable_value(&mut actuator.mounted_on, Some(*candidate), name);
                    }
                });
            ui.end_row();

            if actuator.is_joint() {
                ui.label("可動範囲");
                ui.horizontal(|ui| {
                    let mut limited = actuator.limits.is_some();
                    if ui.checkbox(&mut limited, "").changed() {
                        actuator.limits = limited.then_some(match actuator.kind {
                            ActuatorKind::RotaryTable => [-180.0, 180.0],
                            _ => [-1.0, 1.0],
                        });
                    }
                    if let Some([lo, hi]) = &mut actuator.limits {
                        let unit = actuator.kind.unit();
                        ui.add(egui::DragValue::new(lo).speed(0.05).suffix(unit));
                        ui.label("〜");
                        ui.add(egui::DragValue::new(hi).speed(0.05).suffix(unit));
                        *hi = hi.max(*lo);
                    }
                });
                ui.end_row();
            }
        });

    ui.horizontal(|ui| {
        let index = chart.actuators.iter().position(|a| a.id == id).unwrap_or(0);
        if ui.button("▲ 上へ").clicked() && index > 0 {
            chart.actuators.swap(index, index - 1);
        }
        if ui.button("▼ 下へ").clicked() && index + 1 < chart.actuators.len() {
            chart.actuators.swap(index, index + 1);
        }
        if ui.button("アクチュエータを削除").clicked() {
            chart.remove_actuator(id);
            state.selected_actuator = None;
        }
    });

    if let Some(easing) = chart.actuator(id).map(|a| a.easing) {
        ui.separator();
        motion_profile(ui, chart, id, easing);
    }
}

/// 加減速のパターンの位置・速度のグラフと、電子カム表の編集
fn motion_profile(ui: &mut egui::Ui, chart: &mut TimingChart, id: u32, easing: Easing) {
    ui.horizontal(|ui| {
        ui.strong("動きのパターン");
        ui.colored_label(WAVE_COLOR, "━ 位置");
        ui.colored_label(VELOCITY_COLOR, "━ 速度");
    });
    let cams = chart.cams.clone();
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width().min(260.0), 70.0),
        egui::Sense::hover(),
    );
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 2.0, ui.visuals().extreme_bg_color);
    const SAMPLES: usize = 80;
    let position = |x: f64| easing.apply_with(x, &cams);
    let velocities: Vec<f64> = (0..=SAMPLES)
        .map(|k| super::super::profile::velocity(position, k as f64 / SAMPLES as f64))
        .collect();
    let peak = velocities.iter().map(|v| v.abs()).fold(1.0, f64::max);
    let to_screen = |x: f64, y: f64| {
        egui::pos2(
            rect.left() + 4.0 + (x as f32) * (rect.width() - 8.0),
            rect.bottom() - 4.0 - (y as f32) * (rect.height() - 8.0),
        )
    };
    let positions: Vec<egui::Pos2> = (0..=SAMPLES)
        .map(|k| {
            let x = k as f64 / SAMPLES as f64;
            to_screen(x, position(x))
        })
        .collect();
    let speeds: Vec<egui::Pos2> = velocities
        .iter()
        .enumerate()
        .map(|(k, v)| to_screen(k as f64 / SAMPLES as f64, v / peak))
        .collect();
    painter.add(egui::Shape::line(
        positions,
        egui::Stroke::new(2.0, WAVE_COLOR),
    ));
    painter.add(egui::Shape::line(
        speeds,
        egui::Stroke::new(1.5, VELOCITY_COLOR),
    ));
    ui.weak(format!("最高速度は平均の {:.2} 倍", peak));

    let Easing::Cam(cam) = easing else {
        if ui.button("+ 電子カム表を作る").clicked() {
            let cam = chart.add_cam();
            if let Some(a) = chart.actuator_mut(id) {
                a.easing = Easing::Cam(cam);
            }
        }
        return;
    };
    let Some(table) = chart.cam_mut(cam) else {
        return;
    };
    ui.horizontal(|ui| {
        ui.label("カム表の名前");
        ui.text_edit_singleline(&mut table.name);
    });
    ui.weak("時間 % (動作時間に対して) と位置 % (移動量に対して) の点。始めと終わりの 0 % / 100 % は自動で通ります。");
    let mut remove = None;
    egui::Grid::new("cam_points").num_columns(3).show(ui, |ui| {
        ui.label("時間");
        ui.label("位置");
        ui.end_row();
        for (i, point) in table.points.iter_mut().enumerate() {
            for v in point.iter_mut() {
                let mut percent = *v * 100.0;
                if ui
                    .add(
                        egui::DragValue::new(&mut percent)
                            .speed(0.5)
                            .range(0.0..=100.0)
                            .suffix(" %"),
                    )
                    .changed()
                {
                    *v = percent / 100.0;
                }
            }
            if ui.small_button("✕").clicked() {
                remove = Some(i);
            }
            ui.end_row();
        }
    });
    if let Some(i) = remove {
        table.points.remove(i);
    }
    let mut delete = false;
    ui.horizontal(|ui| {
        if ui.button("+ 点を追加").clicked() {
            // いちばん間の空いた 2 点の真ん中に足す
            let knots = table.knots();
            let gap = knots
                .windows(2)
                .max_by(|a, b| (a[1][0] - a[0][0]).total_cmp(&(b[1][0] - b[0][0])))
                .map_or([0.5, 0.5], |w| {
                    [(w[0][0] + w[1][0]) / 2.0, (w[0][1] + w[1][1]) / 2.0]
                });
            table.points.push(gap);
            table.points.sort_by(|a, b| a[0].total_cmp(&b[0]));
        }
        if ui.button("カム表を削除").clicked() {
            delete = true;
        }
    });
    if delete {
        chart.remove_cam(cam);
    }
}
