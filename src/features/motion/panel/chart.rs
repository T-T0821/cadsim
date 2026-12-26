//! チャート本体 (入力と、セルのダブルクリックでの切り替え)

use super::draw::draw_chart;
use super::*;

pub(super) fn chart_view(
    ui: &mut egui::Ui,
    chart: &mut TimingChart,
    view: &ChartView,
    play: &mut Playback,
    state: &mut ChartUiState,
) {
    let schedule = view.schedule;
    if chart.steps.is_empty() || row_count(chart) == 0 {
        ui.label(
            "上のボタンでアクチュエータとステップを追加するか、「サンプル装置」を押してください。",
        );
        if chart.steps.is_empty() && row_count(chart) == 0 {
            return;
        }
    }
    let step_count = chart.steps.len().max(1);
    let column_width =
        ((ui.available_width() - NAME_WIDTH) / step_count as f32).max(MIN_COLUMN_WIDTH);
    let size = egui::vec2(
        NAME_WIDTH + column_width * step_count as f32,
        HEADER_HEIGHT + ROW_HEIGHT * row_count(chart) as f32 + 2.0,
    );
    let (response, painter) = ui.allocate_painter(size, egui::Sense::click_and_drag());
    let layout = ChartLayout {
        origin: response.rect.min,
        column_width,
    };

    handle_chart_input(&response, &layout, chart, schedule, play, state);
    draw_chart(&painter, &layout, chart, view, play, state, ui.visuals());
}

fn handle_chart_input(
    response: &egui::Response,
    layout: &ChartLayout,
    chart: &mut TimingChart,
    schedule: &Schedule,
    play: &mut Playback,
    state: &mut ChartUiState,
) {
    let Some(pos) = response.interact_pointer_pos() else {
        return;
    };
    let in_steps = pos.x >= layout.column_x(0);

    // ドラッグ: 再生位置を動かす
    if response.dragged() && in_steps {
        play.time = layout.x_to_time(schedule, pos.x);
        play.playing = false;
        return;
    }
    if !(response.clicked() || response.double_clicked()) {
        return;
    }

    let step = layout.step_at_x(pos.x, chart.steps.len());
    let row = ((pos.y - layout.row_top(0)) / ROW_HEIGHT).floor();
    let row = (row >= 0.0)
        .then(|| rows(chart).get(row as usize).copied())
        .flatten();

    if pos.y < layout.row_top(0) {
        // 見出しのクリック: そのステップを選び、ステップの開始へ移動
        if let Some(step) = step {
            state.selected_step = Some(step);
            play.time = schedule.steps[step].start;
            play.playing = false;
        }
        return;
    }
    match row {
        Some(Row::Actuator(id)) => state.select_actuator(id),
        Some(Row::Sensor(id)) => state.select_sensor(id),
        Some(Row::Robot(id)) => state.select_robot(id),
        None => {}
    }
    if in_steps {
        state.selected_step = step;
    }
    if !response.double_clicked() {
        return;
    }
    match (step, row) {
        (Some(step), Some(Row::Actuator(id))) => quick_toggle_action(chart, schedule, step, id),
        (Some(step), Some(Row::Sensor(id))) => quick_toggle_interlock(&mut chart.steps[step], id),
        (Some(step), Some(Row::Robot(id))) => add_robot_move(chart, step, id),
        _ => {}
    }
}

/// センサーのセルのダブルクリック: 開始条件を ON 待ち → OFF 待ち → なし の順に切り替える
fn quick_toggle_interlock(step: &mut Step, sensor: u32) {
    let next = match step.interlock(sensor).map(|i| i.on) {
        None => Some(true),
        Some(true) => Some(false),
        Some(false) => None,
    };
    step.set_interlock(sensor, next);
}

/// ロボットの移動を置く。教示点は、直前に移動した点の次 (なければ最初の点)。
pub(super) fn add_robot_move(chart: &mut TimingChart, step: usize, robot: u32) {
    if chart.steps[step].robot_move(robot).is_some() {
        return;
    }
    let Some(r) = chart.robot(robot) else {
        return;
    };
    let previous = chart.steps[..step]
        .iter()
        .rev()
        .find_map(|s| s.robot_move(robot))
        .and_then(|m| r.points.iter().position(|p| p.id == m.point));
    let index = previous.map_or(0, |i| (i + 1) % r.points.len().max(1));
    let Some(point) = r.points.get(index) else {
        return;
    };
    let point = point.id;
    chart.steps[step].moves.push(RobotMove {
        robot,
        point,
        duration: 1.0,
        kind: Default::default(),
    });
}

/// セルのダブルクリック: シリンダは 出 → 戻 → なし、軸は (なければ) 動作を追加
fn quick_toggle_action(chart: &mut TimingChart, schedule: &Schedule, step: usize, id: u32) {
    let Some(actuator) = chart.actuator(id).cloned() else {
        return;
    };
    let start = schedule.steps[step].start;
    let current = schedule.value_at(&actuator, start);
    let cell = &mut chart.steps[step];
    match (actuator.kind, cell.action(id).map(|a| a.target)) {
        (ActuatorKind::Cylinder, None) => {
            let target = if current >= 0.5 { 0.0 } else { 1.0 };
            cell.actions.push(new_action(&actuator, target));
        }
        (ActuatorKind::Cylinder, Some(target)) if target >= 0.5 => {
            cell.action_mut(id).unwrap().target = 0.0;
        }
        (ActuatorKind::Cylinder, Some(_)) => cell.actions.retain(|a| a.actuator != id),
        (_, None) => cell.actions.push(new_action(&actuator, current)),
        (_, Some(_)) => {}
    }
}

pub(super) fn new_action(actuator: &Actuator, target: f64) -> Action {
    Action {
        actuator: actuator.id,
        target,
        duration: actuator.default_duration,
    }
}
