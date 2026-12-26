//! 右側の設定欄 (ステップ・センサー・セル・インターロック)

use super::actuator::actuator_editor;
use super::chart::{add_robot_move, new_action};
use super::*;

pub(super) fn properties(
    ui: &mut egui::Ui,
    chart: &mut TimingChart,
    schedule: &Schedule,
    model: &Model,
    selection: &Selection,
    state: &mut ChartUiState,
) {
    // 消されたものを選んだままにしない
    if state.selected_step.is_some_and(|i| i >= chart.steps.len()) {
        state.selected_step = None;
    }
    if state
        .selected_actuator
        .is_some_and(|id| chart.actuator(id).is_none())
    {
        state.selected_actuator = None;
    }
    if state
        .selected_sensor
        .is_some_and(|id| chart.sensor(id).is_none())
    {
        state.selected_sensor = None;
    }
    if state
        .selected_robot
        .is_some_and(|id| chart.robot(id).is_none())
    {
        state.selected_robot = None;
    }

    if let (Some(step), Some(id)) = (state.selected_step, state.selected_actuator) {
        cell_editor(ui, chart, schedule, step, id);
        ui.separator();
    }
    if let (Some(step), Some(id)) = (state.selected_step, state.selected_sensor) {
        interlock_editor(ui, chart, step, id);
        ui.separator();
    }
    if let (Some(step), Some(id)) = (state.selected_step, state.selected_robot) {
        robot_cell_editor(ui, chart, schedule, step, id);
        ui.separator();
    }
    if let Some(step) = state.selected_step {
        step_editor(ui, chart, step, state);
        ui.separator();
    }
    if let Some(id) = state.selected_actuator {
        actuator_editor(ui, chart, model, selection, id, state);
    }
    if let Some(id) = state.selected_sensor {
        sensor_editor(ui, chart, id, state);
    }
    if state.selected_robot.is_some() && state.selected_step.is_none() {
        ui.label("ロボットの設定・ジョグ・教示点は右のプロパティ欄の「ロボット」で行います。");
    }
    if state.selected_step.is_none()
        && state.selected_actuator.is_none()
        && state.selected_sensor.is_none()
        && state.selected_robot.is_none()
    {
        ui.label("セルをクリックで編集。\nダブルクリック: シリンダは 出→戻→なし、\n軸は動作を追加、センサーは開始条件を\nON待→OFF待→なし。\nチャート上をドラッグで再生位置を移動。");
    }
}

/// 選択中のセル (ステップ × センサー) の開始条件
fn interlock_editor(ui: &mut egui::Ui, chart: &mut TimingChart, step: usize, sensor: u32) {
    let Some(name) = chart.sensor(sensor).map(|s| s.name.clone()) else {
        return;
    };
    ui.strong(format!("S{} × {name}", step + 1));
    let step = &mut chart.steps[step];
    let mut condition = step.interlock(sensor).map(|i| i.on);
    ui.label("開始条件 (インターロック)");
    ui.horizontal(|ui| {
        ui.selectable_value(&mut condition, None, "なし");
        ui.selectable_value(&mut condition, Some(true), "ON を待つ");
        ui.selectable_value(&mut condition, Some(false), "OFF を待つ");
    });
    if condition != step.interlock(sensor).map(|i| i.on) {
        step.set_interlock(sensor, condition);
    }
    ui.weak(format!(
        "前のステップの完了後、条件が成立するまで動作を始めません。\n{INTERLOCK_TIMEOUT:.0} 秒で成立しなければ異常停止します。"
    ));
}

fn sensor_editor(ui: &mut egui::Ui, chart: &mut TimingChart, id: u32, state: &mut ChartUiState) {
    let mounts: Vec<(u32, String)> = chart
        .actuators
        .iter()
        .map(|a| (a.id, a.name.clone()))
        .collect();
    let mount_name = |mount: Option<u32>| {
        mount
            .and_then(|m| mounts.iter().find(|(c, _)| *c == m))
            .map_or("(固定)".to_string(), |(_, name)| name.clone())
    };
    let Some(sensor) = chart.sensor_mut(id) else {
        return;
    };

    ui.strong("センサー");
    egui::Grid::new("sensor_editor")
        .num_columns(2)
        .show(ui, |ui| {
            ui.label("名前");
            ui.text_edit_singleline(&mut sensor.name);
            ui.end_row();

            ui.label("種類");
            egui::ComboBox::from_id_salt("sensor_kind")
                .selected_text(sensor.kind.label())
                .show_ui(ui, |ui| {
                    for kind in SensorKind::ALL {
                        ui.selectable_value(&mut sensor.kind, kind, kind.label());
                    }
                });
            ui.end_row();

            ui.label(match sensor.kind {
                SensorKind::Photoelectric => "投光位置 X/Y/Z",
                SensorKind::Proximity => "検出面 X/Y/Z",
            });
            ui.horizontal(|ui| {
                // 1ピクセルのドラッグで 0.5 (mm など) 動かす
                for v in &mut sensor.position {
                    ui.add(egui::DragValue::new(v).speed(0.5));
                }
            });
            ui.end_row();

            if sensor.kind == SensorKind::Photoelectric {
                ui.label("光軸の向き");
                ui.horizontal(|ui| {
                    for axis in Axis::ALL {
                        ui.selectable_value(&mut sensor.axis, axis, axis.label());
                    }
                    ui.checkbox(&mut sensor.reversed, "逆向き");
                });
                ui.end_row();
            }

            ui.label(match sensor.kind {
                SensorKind::Photoelectric => "光軸の長さ",
                SensorKind::Proximity => "検出距離",
            });
            ui.add(
                egui::DragValue::new(&mut sensor.range)
                    .speed(0.5)
                    .range(0.0..=100_000.0),
            );
            ui.end_row();

            ui.label("取り付け先");
            egui::ComboBox::from_id_salt("sensor_mount")
                .selected_text(mount_name(sensor.mounted_on))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut sensor.mounted_on, None, "(固定)");
                    for (candidate, name) in &mounts {
                        ui.selectable_value(&mut sensor.mounted_on, Some(*candidate), name);
                    }
                });
            ui.end_row();

            ui.label("強制");
            ui.horizontal(|ui| {
                ui.selectable_value(&mut sensor.force, None, "自動");
                ui.selectable_value(&mut sensor.force, Some(true), "ON");
                ui.selectable_value(&mut sensor.force, Some(false), "OFF");
            });
            ui.end_row();
        });
    ui.weak("取り付け先と一緒に動きます。取り付け先が動かす部品は検知しません。");

    ui.horizontal(|ui| {
        let index = chart.sensors.iter().position(|s| s.id == id).unwrap_or(0);
        if ui.button("▲ 上へ").clicked() && index > 0 {
            chart.sensors.swap(index, index - 1);
        }
        if ui.button("▼ 下へ").clicked() && index + 1 < chart.sensors.len() {
            chart.sensors.swap(index, index + 1);
        }
        if ui.button("センサーを削除").clicked() {
            chart.remove_sensor(id);
            state.selected_sensor = None;
        }
    });
}

/// 選択中のセル (ステップ × アクチュエータ) の動作
fn cell_editor(
    ui: &mut egui::Ui,
    chart: &mut TimingChart,
    schedule: &Schedule,
    step: usize,
    id: u32,
) {
    let Some(actuator) = chart.actuator(id).cloned() else {
        return;
    };
    ui.strong(format!("S{} × {}", step + 1, actuator.name));
    let cell = &mut chart.steps[step];
    let Some(action) = cell.action_mut(id) else {
        ui.horizontal(|ui| {
            if actuator.kind == ActuatorKind::Cylinder {
                for (label, target) in [("出 を追加", 1.0), ("戻 を追加", 0.0)] {
                    if ui.button(label).clicked() {
                        cell.actions.push(new_action(&actuator, target));
                    }
                }
            } else if ui.button("動作を追加").clicked() {
                let current = schedule.value_at(&actuator, schedule.steps[step].start);
                cell.actions.push(new_action(&actuator, current));
            }
        });
        return;
    };

    egui::Grid::new("cell_editor")
        .num_columns(2)
        .show(ui, |ui| {
            ui.label("目標");
            match actuator.kind {
                ActuatorKind::Cylinder => {
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut action.target, 1.0, "出 (前進端)");
                        ui.selectable_value(&mut action.target, 0.0, "戻 (後退端)");
                    });
                }
                kind => {
                    // 1ピクセルのドラッグで 0.5 (mm など) / 1° 動かす。正確な値はクリックして入力する。
                    let speed = if kind == ActuatorKind::RotaryTable {
                        1.0
                    } else {
                        0.5
                    };
                    ui.add(
                        egui::DragValue::new(&mut action.target)
                            .speed(speed)
                            .suffix(kind.unit()),
                    );
                }
            }
            ui.end_row();
            ui.label("動作時間");
            ui.add(
                egui::DragValue::new(&mut action.duration)
                    .speed(0.01)
                    .range(0.0..=60.0)
                    .suffix(" s"),
            );
            ui.end_row();
        });
    if ui.button("動作を削除").clicked() {
        cell.actions.retain(|a| a.actuator != id);
    }
}

/// 選択中のセル (ステップ × ロボット) の移動
fn robot_cell_editor(
    ui: &mut egui::Ui,
    chart: &mut TimingChart,
    schedule: &Schedule,
    step: usize,
    id: u32,
) {
    let Some(robot) = chart.robot(id).cloned() else {
        return;
    };
    ui.strong(format!("S{} × {}", step + 1, robot.name));
    if robot.points.is_empty() {
        ui.label("教示点がありません。「ロボット」画面で登録してください。");
        return;
    }
    if chart.steps[step].robot_move(id).is_none() {
        if ui.button("教示点への移動を追加").clicked() {
            add_robot_move(chart, step, id);
        }
        return;
    }
    let robot_move = chart.steps[step].robot_move_mut(id).unwrap();
    egui::Grid::new("robot_cell_editor")
        .num_columns(2)
        .show(ui, |ui| {
            ui.label("移動先");
            let current = robot
                .point(robot_move.point)
                .map_or("?".to_string(), |p| p.name.clone());
            egui::ComboBox::from_id_salt("move_point")
                .selected_text(current)
                .show_ui(ui, |ui| {
                    for point in &robot.points {
                        ui.selectable_value(&mut robot_move.point, point.id, &point.name);
                    }
                });
            ui.end_row();
            ui.label("補間");
            egui::ComboBox::from_id_salt("move_kind")
                .selected_text(robot_move.kind.label())
                .show_ui(ui, |ui| {
                    for kind in [MoveKind::Joint, MoveKind::Linear] {
                        ui.selectable_value(&mut robot_move.kind, kind, kind.label());
                    }
                });
            ui.end_row();
            ui.label("動作時間");
            ui.add(
                egui::DragValue::new(&mut robot_move.duration)
                    .speed(0.01)
                    .range(0.0..=60.0)
                    .suffix(" s"),
            );
            ui.end_row();
        });
    if let Some(solved) = schedule.solved_move(step, id) {
        let fastest = super::super::robot_time::min_move_time(chart, &robot, solved);
        let duration = chart.steps[step].robot_move(id).map_or(0.0, |m| m.duration);
        ui.horizontal(|ui| {
            let text = format!("速度の上限での最短 {fastest:.2} s");
            if fastest > duration + 1e-6 {
                ui.colored_label(WARN_COLOR, format!("⚠ {text} (速すぎます)"));
            } else {
                ui.weak(text);
            }
            if ui.small_button("最短にする").clicked()
                && let Some(m) = chart.steps[step].robot_move_mut(id)
            {
                m.duration = super::super::robot_time::round_up(fastest);
            }
        });
        if solved.ok() {
            ui.weak(match solved.kind {
                MoveKind::Joint => "各関節を同時に動かして教示点へ移動します。",
                MoveKind::Linear => "TCP をまっすぐ教示点へ動かします。",
            });
        }
        if !solved.reached {
            ui.colored_label(
                ERROR_COLOR,
                format!(
                    "⚠ 届きません (位置 {:.3} / 向き {:.1}° ずれ)",
                    solved.position_error, solved.angle_error_deg
                ),
            );
        } else if !solved.path_reached {
            ui.colored_label(ERROR_COLOR, "⚠ 直線の途中に届かないところがあります");
        }
        if solved.singular {
            ui.colored_label(
                WARN_COLOR,
                format!(
                    "⚠ 特異点の近くを通ります (動かしやすさ {:.2})。関節が急に大きく回ることがあります",
                    solved.min_dexterity
                ),
            );
        }
    }
    if ui.button("移動を削除").clicked() {
        chart.steps[step].moves.retain(|m| m.robot != id);
    }
}

fn step_editor(ui: &mut egui::Ui, chart: &mut TimingChart, index: usize, state: &mut ChartUiState) {
    ui.strong(format!("ステップ S{}", index + 1));
    let step = &mut chart.steps[index];
    egui::Grid::new("step_editor")
        .num_columns(2)
        .show(ui, |ui| {
            ui.label("コメント");
            ui.text_edit_singleline(&mut step.comment);
            ui.end_row();
            ui.label("タイマー");
            ui.add(
                egui::DragValue::new(&mut step.dwell)
                    .speed(0.01)
                    .range(0.0..=60.0)
                    .suffix(" s"),
            );
            ui.end_row();
        });
    ui.horizontal(|ui| {
        if ui.button("◀ 前へ").clicked() && index > 0 {
            chart.steps.swap(index, index - 1);
            state.selected_step = Some(index - 1);
        }
        if ui.button("後へ ▶").clicked() && index + 1 < chart.steps.len() {
            chart.steps.swap(index, index + 1);
            state.selected_step = Some(index + 1);
        }
        if ui.button("複製").clicked() {
            let copy = chart.steps[index].clone();
            chart.steps.insert(index + 1, copy);
            state.selected_step = Some(index + 1);
        }
        if ui.button("ステップを削除").clicked() {
            chart.steps.remove(index);
            state.selected_step = None;
        }
    });
}
