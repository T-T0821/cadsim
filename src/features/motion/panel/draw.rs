//! チャートの描画 (アクチュエータ・センサーの行、速度、条件待ち)

use super::*;

/// 値の表示範囲 (0 と全目標値を含む。ロボットの移動で決まった値も含める)
/// 行の中に速度のグラフを重ねる (行の真ん中が 0、上下の端がいちばん速いとき)
fn draw_velocity(
    painter: &egui::Painter,
    layout: &ChartLayout,
    schedule: &Schedule,
    actuator: &Actuator,
    top: f32,
    labels: &mut Vec<(egui::Pos2, String)>,
) {
    // シリンダは 0〜1 の値なので、ストロークを掛けて実際の速さにする
    let scale = if actuator.kind == ActuatorKind::Cylinder {
        actuator.stroke
    } else {
        1.0
    };
    let mut samples = Vec::new();
    for span in &schedule.steps {
        const SAMPLES: usize = 48;
        for k in 0..=SAMPLES {
            let t = span.start + (span.end - span.start) * k as f64 / SAMPLES as f64;
            samples.push((t, schedule.velocity_at(actuator, t) * scale));
        }
    }
    let peak = samples.iter().map(|(_, v)| v.abs()).fold(0.0, f64::max);
    if peak <= 1e-9 {
        return;
    }
    let middle = top + ROW_HEIGHT / 2.0;
    let half = ROW_HEIGHT / 2.0 - 4.0;
    let points: Vec<egui::Pos2> = samples
        .iter()
        .map(|&(t, v)| {
            egui::pos2(
                layout.time_to_x(schedule, t),
                middle - (v / peak) as f32 * half,
            )
        })
        .collect();
    painter.add(egui::Shape::line(
        points,
        egui::Stroke::new(1.5, VELOCITY_COLOR),
    ));
    let unit = if actuator.kind == ActuatorKind::RotaryTable {
        "°/s"
    } else {
        "/s"
    };
    labels.push((
        egui::pos2(
            layout.column_x(schedule.steps.len()) - 3.0,
            top + ROW_HEIGHT - 14.0,
        ),
        format!("最大 {peak:.1} {unit}"),
    ));
}

fn value_range(actuator: &Actuator, schedule: &Schedule) -> (f64, f64) {
    if actuator.kind == ActuatorKind::Cylinder {
        return (0.0, 1.0);
    }
    let targets = schedule
        .segments
        .get(&actuator.id)
        .into_iter()
        .flatten()
        .map(|s| s.target);
    let (lo, hi) = targets.fold((0.0f64, 0.0f64), |(lo, hi), v| (lo.min(v), hi.max(v)));
    if hi - lo < 1e-9 {
        (lo, lo + 1.0)
    } else {
        (lo, hi)
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_chart(
    painter: &egui::Painter,
    layout: &ChartLayout,
    chart: &TimingChart,
    view: &ChartView,
    play: &Playback,
    state: &ChartUiState,
    visuals: &egui::Visuals,
) {
    let schedule = view.schedule;
    let text_color = visuals.text_color();
    let weak = visuals.weak_text_color();
    let grid = egui::Stroke::new(1.0, visuals.widgets.noninteractive.bg_stroke.color);
    let small = egui::FontId::proportional(11.0);
    let normal = egui::FontId::proportional(13.0);
    let left = layout.origin.x;
    let right = layout.column_x(chart.steps.len());
    let bottom = layout.row_top(row_count(chart));
    let current_step = schedule.step_at(play.time);

    // 見出し: ステップ番号と、そのステップにかかる時間
    for (i, step) in chart.steps.iter().enumerate() {
        let x = layout.column_x(i);
        let rect = egui::Rect::from_min_max(
            egui::pos2(x, layout.origin.y),
            egui::pos2(x + layout.column_width, layout.row_top(0)),
        );
        if current_step == Some(i) {
            painter.rect_filled(
                rect,
                0.0,
                egui::Color32::from_rgba_unmultiplied(230, 70, 60, 40),
            );
        }
        if state.selected_step == Some(i) {
            painter.rect_stroke(
                rect.shrink(1.0),
                2.0,
                (1.5, SELECT_COLOR),
                egui::StrokeKind::Inside,
            );
        }
        painter.text(
            egui::pos2(x + 4.0, layout.origin.y + 2.0),
            egui::Align2::LEFT_TOP,
            format!("S{}", i + 1),
            normal.clone(),
            text_color,
        );
        // 条件待ちを含めた実際の時間。異常停止したステップとその後は印を出す
        // (チャートを編集した直後は時刻表がまだ古いことがあるので get で引く)
        let length = schedule
            .steps
            .get(i)
            .map_or(0.0, |span| span.end - span.start);
        let (time_text, time_color) = match &schedule.stop {
            Some(stop) if stop.step == i => ("停止".to_string(), STOP_COLOR),
            Some(stop) if stop.step < i => ("未実行".to_string(), weak),
            _ => (format!("{length:.2}s"), weak),
        };
        painter.text(
            egui::pos2(x + 4.0, layout.origin.y + 18.0),
            egui::Align2::LEFT_TOP,
            time_text,
            small.clone(),
            time_color,
        );
        if !step.interlocks.is_empty() {
            painter.text(
                egui::pos2(x + layout.column_width - 4.0, layout.origin.y + 2.0),
                egui::Align2::RIGHT_TOP,
                "条件",
                small.clone(),
                INTERLOCK_COLOR,
            );
        }
    }

    // 行: アクチュエータ名・現在値・動作の帯・波形
    for (row, actuator) in chart.actuators.iter().enumerate() {
        let top = layout.row_top(row);
        let row_rect =
            egui::Rect::from_min_max(egui::pos2(left, top), egui::pos2(right, top + ROW_HEIGHT));
        if row % 2 == 1 {
            painter.rect_filled(row_rect, 0.0, visuals.faint_bg_color);
        }
        if state.selected_actuator == Some(actuator.id) {
            painter.rect_filled(
                egui::Rect::from_min_max(
                    row_rect.min,
                    egui::pos2(left + NAME_WIDTH, row_rect.max.y),
                ),
                0.0,
                visuals.selection.bg_fill.gamma_multiply(0.5),
            );
        }
        painter.text(
            egui::pos2(left + 4.0, top + 1.0),
            egui::Align2::LEFT_TOP,
            &actuator.name,
            normal.clone(),
            text_color,
        );
        painter.text(
            egui::pos2(left + 4.0, top + 17.5),
            egui::Align2::LEFT_TOP,
            format!(
                "{}  {}",
                actuator.kind.label(),
                actuator.format_value(schedule.value_at(actuator, play.time))
            ),
            small.clone(),
            weak,
        );

        // 動作の帯 (動いている時間の範囲) と目標値
        let mut labels = Vec::new();
        for (i, step) in chart.steps.iter().enumerate() {
            let cell = egui::Rect::from_min_max(
                egui::pos2(layout.column_x(i), top),
                egui::pos2(layout.column_x(i) + layout.column_width, top + ROW_HEIGHT),
            );
            // 異常停止で実行されない動作は帯を描かない (目標値の文字だけ出す)
            let executed = schedule.stop.as_ref().is_none_or(|stop| i < stop.step);
            let span = schedule.steps.get(i).filter(|_| executed);
            if let Some(action) = step.action(actuator.id) {
                if let Some(span) = span {
                    // 条件待ちがあれば、帯は動作を始めた時刻から
                    let start_x = layout.time_to_x(schedule, span.action_start);
                    let end_x = layout.time_to_x(schedule, span.action_start + action.duration);
                    let end_x = end_x.clamp(start_x + 3.0, cell.max.x);
                    painter.rect_filled(
                        egui::Rect::from_min_max(
                            egui::pos2(start_x + 1.0, cell.min.y + 2.0),
                            egui::pos2(end_x - 1.0, cell.max.y - 2.0),
                        ),
                        2.0,
                        ACTION_FILL,
                    );
                }
                // 目標値は波形の上に重ねるので、描くのは波形の後
                labels.push((
                    egui::pos2(cell.max.x - 3.0, cell.min.y + 2.0),
                    actuator.format_value(action.target),
                ));
            }
            if state.selected_step == Some(i) && state.selected_actuator == Some(actuator.id) {
                painter.rect_stroke(
                    cell.shrink(1.0),
                    2.0,
                    (1.5, SELECT_COLOR),
                    egui::StrokeKind::Inside,
                );
            }
        }

        // 波形: 各列を時間で細かく区切って値をなぞる
        let (lo, hi) = value_range(actuator, schedule);
        let y_of = |v: f64| {
            let fraction = ((v - lo) / (hi - lo)) as f32;
            top + ROW_HEIGHT - 5.0 - fraction * (ROW_HEIGHT - 10.0)
        };
        let mut points = Vec::new();
        for span in &schedule.steps {
            const SAMPLES: usize = 16;
            for k in 0..=SAMPLES {
                let t = span.start + (span.end - span.start) * k as f64 / SAMPLES as f64;
                let x = layout.time_to_x(schedule, t);
                points.push(egui::pos2(x, y_of(schedule.value_at(actuator, t))));
            }
        }
        if points.len() >= 2 {
            painter.add(egui::Shape::line(
                points,
                egui::Stroke::new(2.0, WAVE_COLOR),
            ));
        }
        if state.show_velocity {
            draw_velocity(painter, layout, schedule, actuator, top, &mut labels);
        }
        for (pos, text) in labels {
            let galley = painter.layout_no_wrap(text, small.clone(), text_color);
            let rect = egui::Align2::RIGHT_TOP.anchor_size(pos, galley.size());
            painter.rect_filled(rect.expand(1.0), 2.0, visuals.extreme_bg_color);
            painter.galley(rect.min, galley, text_color);
        }
        painter.line_segment(
            [
                egui::pos2(left, top + ROW_HEIGHT),
                egui::pos2(right, top + ROW_HEIGHT),
            ],
            grid,
        );
    }

    draw_sensor_rows(painter, layout, chart, view, state, visuals);
    draw_waits_and_stop(painter, layout, schedule, bottom);

    // ロボットの行: 教示点への移動の帯と、移動先の点の名前
    for (index, robot) in chart.robots.iter().enumerate() {
        let row = chart.actuators.len() + chart.sensors.len() + index;
        let top = layout.row_top(row);
        let row_rect =
            egui::Rect::from_min_max(egui::pos2(left, top), egui::pos2(right, top + ROW_HEIGHT));
        if row % 2 == 1 {
            painter.rect_filled(row_rect, 0.0, visuals.faint_bg_color);
        }
        if state.selected_robot == Some(robot.id) {
            painter.rect_filled(
                egui::Rect::from_min_max(
                    row_rect.min,
                    egui::pos2(left + NAME_WIDTH, row_rect.max.y),
                ),
                0.0,
                visuals.selection.bg_fill.gamma_multiply(0.5),
            );
        }
        painter.text(
            egui::pos2(left + 4.0, top + 1.0),
            egui::Align2::LEFT_TOP,
            &robot.name,
            normal.clone(),
            text_color,
        );
        painter.text(
            egui::pos2(left + 4.0, top + 17.5),
            egui::Align2::LEFT_TOP,
            format!("ロボット  教示点 {}", robot.points.len()),
            small.clone(),
            weak,
        );
        for (i, step) in chart.steps.iter().enumerate() {
            let cell = egui::Rect::from_min_max(
                egui::pos2(layout.column_x(i), top),
                egui::pos2(layout.column_x(i) + layout.column_width, top + ROW_HEIGHT),
            );
            if let Some(robot_move) = step.robot_move(robot.id) {
                // 異常停止で実行されない移動は帯を描かない。条件待ちがあれば帯は動作開始から
                let executed = schedule.stop.as_ref().is_none_or(|stop| i < stop.step);
                if let Some(span) = schedule.steps.get(i).filter(|_| executed) {
                    let start_x = layout.time_to_x(schedule, span.action_start);
                    let end_x = layout.time_to_x(schedule, span.action_start + robot_move.duration);
                    let end_x = end_x.clamp(start_x + 3.0, cell.max.x);
                    let band = egui::Rect::from_min_max(
                        egui::pos2(start_x + 1.0, cell.min.y + 2.0),
                        egui::pos2(end_x - 1.0, cell.max.y - 2.0),
                    );
                    painter.rect_filled(band, 2.0, MOVE_FILL);
                }
                let solved = schedule.solved_move(i, robot.id);
                let name = robot
                    .point(robot_move.point)
                    .map_or("?", |p| p.name.as_str());
                // 直線補間は「L→」。届かない点は赤、特異点の近くを通るときは黄色の ⚠
                let arrow = match robot_move.kind {
                    MoveKind::Joint => "→",
                    MoveKind::Linear => "L→",
                };
                let (text, color) = match solved {
                    Some(m) if !m.reached || !m.path_reached => (format!("⚠ {name}"), ERROR_COLOR),
                    Some(m) if m.singular => (format!("⚠ {arrow} {name}"), WARN_COLOR),
                    _ => (format!("{arrow} {name}"), text_color),
                };
                painter.text(
                    cell.min + egui::vec2(4.0, ROW_HEIGHT / 2.0),
                    egui::Align2::LEFT_CENTER,
                    text,
                    small.clone(),
                    color,
                );
            }
            if state.selected_step == Some(i) && state.selected_robot == Some(robot.id) {
                painter.rect_stroke(
                    cell.shrink(1.0),
                    2.0,
                    (1.5, SELECT_COLOR),
                    egui::StrokeKind::Inside,
                );
            }
        }
        painter.line_segment(
            [
                egui::pos2(left, top + ROW_HEIGHT),
                egui::pos2(right, top + ROW_HEIGHT),
            ],
            grid,
        );
    }

    // 縦の区切り線
    for i in 0..=chart.steps.len() {
        let x = layout.column_x(i);
        painter.line_segment(
            [egui::pos2(x, layout.origin.y), egui::pos2(x, bottom)],
            grid,
        );
    }
    painter.line_segment(
        [
            egui::pos2(left, layout.row_top(0)),
            egui::pos2(right, layout.row_top(0)),
        ],
        grid,
    );

    // 再生位置
    if !chart.steps.is_empty() {
        let x = layout.time_to_x(schedule, play.time);
        painter.line_segment(
            [egui::pos2(x, layout.origin.y), egui::pos2(x, bottom)],
            egui::Stroke::new(2.0, PLAYHEAD_COLOR),
        );
        let tip = egui::pos2(x, layout.row_top(0));
        painter.add(egui::Shape::convex_polygon(
            vec![
                tip,
                tip + egui::vec2(-5.0, -7.0),
                tip + egui::vec2(5.0, -7.0),
            ],
            PLAYHEAD_COLOR,
            egui::Stroke::NONE,
        ));
    }
}

/// センサーの行: 名前・現在の ON / OFF・波形・開始条件の印
fn draw_sensor_rows(
    painter: &egui::Painter,
    layout: &ChartLayout,
    chart: &TimingChart,
    view: &ChartView,
    state: &ChartUiState,
    visuals: &egui::Visuals,
) {
    let schedule = view.schedule;
    let text_color = visuals.text_color();
    let weak = visuals.weak_text_color();
    let grid = egui::Stroke::new(1.0, visuals.widgets.noninteractive.bg_stroke.color);
    let small = egui::FontId::proportional(11.0);
    let normal = egui::FontId::proportional(13.0);
    let left = layout.origin.x;
    let right = layout.column_x(chart.steps.len());

    for (k, sensor) in chart.sensors.iter().enumerate() {
        let row = chart.actuators.len() + k;
        let top = layout.row_top(row);
        let row_rect =
            egui::Rect::from_min_max(egui::pos2(left, top), egui::pos2(right, top + ROW_HEIGHT));
        if row % 2 == 1 {
            painter.rect_filled(row_rect, 0.0, visuals.faint_bg_color);
        }
        if state.selected_sensor == Some(sensor.id) {
            painter.rect_filled(
                egui::Rect::from_min_max(
                    row_rect.min,
                    egui::pos2(left + NAME_WIDTH, row_rect.max.y),
                ),
                0.0,
                visuals.selection.bg_fill.gamma_multiply(0.5),
            );
        }
        painter.text(
            egui::pos2(left + 4.0, top + 1.0),
            egui::Align2::LEFT_TOP,
            &sensor.name,
            normal.clone(),
            text_color,
        );
        let on = view.states.is_on(sensor.id);
        let forced = match sensor.force {
            Some(true) => " (強制ON)",
            Some(false) => " (強制OFF)",
            None => "",
        };
        painter.text(
            egui::pos2(left + 4.0, top + 17.5),
            egui::Align2::LEFT_TOP,
            format!(
                "{}  {}{forced}",
                sensor.kind.label(),
                if on { "ON" } else { "OFF" }
            ),
            small.clone(),
            if on { SENSOR_ON_COLOR } else { weak },
        );

        // 波形: ON の区間を塗り、ON / OFF の2段で線を引く
        let high = top + 7.0;
        let low = top + ROW_HEIGHT - 6.0;
        let samples = view.timeline.samples.get(&sensor.id);
        let mut points: Vec<egui::Pos2> = Vec::new();
        for &(t, on) in samples.into_iter().flatten() {
            if t > schedule.cycle_time {
                break;
            }
            let x = layout.time_to_x(schedule, t);
            let y = if on { high } else { low };
            if let Some(&last) = points.last()
                && last.y != y
            {
                points.push(egui::pos2(x, last.y));
            }
            points.push(egui::pos2(x, y));
        }
        for pair in points.windows(2) {
            if pair[0].y == high && pair[1].y == high && pair[1].x > pair[0].x {
                painter.rect_filled(
                    egui::Rect::from_min_max(pair[0], egui::pos2(pair[1].x, low)),
                    0.0,
                    SENSOR_ON_COLOR.gamma_multiply(0.25),
                );
            }
        }
        if points.len() >= 2 {
            painter.add(egui::Shape::line(
                points,
                egui::Stroke::new(2.0, SENSOR_ON_COLOR),
            ));
        }

        // 開始条件の印 (列の左端に「ON待」「OFF待」)
        for (i, step) in chart.steps.iter().enumerate() {
            let cell = egui::Rect::from_min_max(
                egui::pos2(layout.column_x(i), top),
                egui::pos2(layout.column_x(i) + layout.column_width, top + ROW_HEIGHT),
            );
            if let Some(interlock) = step.interlock(sensor.id) {
                let text = if interlock.on { "ON待" } else { "OFF待" };
                let galley =
                    painter.layout_no_wrap(text.into(), small.clone(), egui::Color32::BLACK);
                let rect = egui::Align2::LEFT_TOP
                    .anchor_size(cell.min + egui::vec2(3.0, 2.0), galley.size())
                    .expand(1.0);
                painter.rect_filled(rect, 2.0, INTERLOCK_COLOR);
                painter.galley(
                    rect.min + egui::vec2(1.0, 1.0),
                    galley,
                    egui::Color32::BLACK,
                );
            }
            if state.selected_step == Some(i) && state.selected_sensor == Some(sensor.id) {
                painter.rect_stroke(
                    cell.shrink(1.0),
                    2.0,
                    (1.5, SELECT_COLOR),
                    egui::StrokeKind::Inside,
                );
            }
        }
        painter.line_segment(
            [
                egui::pos2(left, top + ROW_HEIGHT),
                egui::pos2(right, top + ROW_HEIGHT),
            ],
            grid,
        );
    }
}

/// 条件待ちの時間 (列の左側) を橙色に、異常停止で実行されない列を灰色に塗る
fn draw_waits_and_stop(
    painter: &egui::Painter,
    layout: &ChartLayout,
    schedule: &Schedule,
    bottom: f32,
) {
    let top = layout.row_top(0);
    for (i, span) in schedule.steps.iter().enumerate() {
        let skipped = schedule.stop.as_ref().is_some_and(|stop| i > stop.step);
        if skipped {
            let x = layout.column_x(i);
            painter.rect_filled(
                egui::Rect::from_min_max(
                    egui::pos2(x, top),
                    egui::pos2(x + layout.column_width, bottom),
                ),
                0.0,
                egui::Color32::from_black_alpha(90),
            );
        } else if span.wait() > 0.0 {
            let fill = if schedule.stop.as_ref().is_some_and(|stop| stop.step == i) {
                STOP_COLOR.gamma_multiply(0.25)
            } else {
                WAIT_FILL
            };
            let x0 = layout.column_x(i);
            let x1 = layout.time_to_x(schedule, span.action_start).max(x0 + 2.0);
            painter.rect_filled(
                egui::Rect::from_min_max(egui::pos2(x0, top), egui::pos2(x1, bottom)),
                0.0,
                fill,
            );
        }
    }
}
