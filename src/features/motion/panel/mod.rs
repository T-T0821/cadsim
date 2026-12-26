//! タイミングチャートの編集画面と再生コントロール
//!
//! 画面下のウィンドウに、行 = アクチュエータ・センサー、列 = ステップのチャートを描く。
//! 列の幅はステップごとに同じで、列の中では時間に比例して波形 (各アクチュエータの値、
//! センサーの ON / OFF) を描く。インターロックの条件待ちの時間は列の左側に橙色で出る。
//!
//! - セルをクリック: そのステップ × アクチュエータ (センサー) を選び、右側で動作 (開始条件) を編集
//! - セルをダブルクリック: シリンダは 出 → 戻 → なし を切り替え、軸は動作を追加。
//!   センサーは開始条件を ON 待ち → OFF 待ち → なし で切り替え
//! - チャート上をドラッグ: 再生位置を動かす (スクラブ)
//!
//! アクチュエータの行の下に、ロボットの行 (教示点への移動) を並べる。

mod actuator;
mod chart;
mod draw;
mod properties;
pub mod robot;
pub mod ur;

use bevy::{ecs::system::SystemParam, prelude::*};
use bevy_egui::egui;

use super::sensor::SensorKind;
use super::{ChartSchedule, JogPose, Playback, SensorStates, SensorTimeline, SimulationPose};
use crate::document::history::History;
use crate::document::selection::Selection;
use crate::features::conveyor::ConveyorConfigRes;
use crate::features::video::recording::Recorder;
use crate::viewport::camera::CameraRequest;
use chart::chart_view;
use plantwright_core::model::Model;
use plantwright_core::model::NodeId;
use plantwright_core::motion::chart::Action;
use plantwright_core::motion::chart::Actuator;
use plantwright_core::motion::chart::ActuatorKind;
use plantwright_core::motion::chart::Axis;
use plantwright_core::motion::chart::Easing;
use plantwright_core::motion::chart::INTERLOCK_TIMEOUT;
use plantwright_core::motion::chart::MoveKind;
use plantwright_core::motion::chart::RobotMove;
use plantwright_core::motion::chart::Schedule;
use plantwright_core::motion::chart::Step;
use plantwright_core::motion::chart::TimingChart;
use plantwright_core::motion::demo;
use properties::properties;
use robot::RobotUiState;

const NAME_WIDTH: f32 = 150.0;
const HEADER_HEIGHT: f32 = 34.0;
const ROW_HEIGHT: f32 = 32.0;
const MIN_COLUMN_WIDTH: f32 = 64.0;
const PROPERTIES_WIDTH: f32 = 330.0;
const PANEL_HEIGHT: f32 = 220.0;

const PLAYHEAD_COLOR: egui::Color32 = egui::Color32::from_rgb(230, 70, 60);
const WAVE_COLOR: egui::Color32 = egui::Color32::from_rgb(90, 170, 255);
const VELOCITY_COLOR: egui::Color32 = egui::Color32::from_rgb(255, 150, 60);
const ACTION_FILL: egui::Color32 = egui::Color32::from_rgba_premultiplied(60, 110, 170, 70);
const SELECT_COLOR: egui::Color32 = egui::Color32::from_rgb(255, 170, 60);
const SENSOR_ON_COLOR: egui::Color32 = egui::Color32::from_rgb(80, 200, 100);
const WAIT_FILL: egui::Color32 = egui::Color32::from_rgba_premultiplied(120, 80, 20, 60);
const INTERLOCK_COLOR: egui::Color32 = egui::Color32::from_rgb(240, 170, 60);
const STOP_COLOR: egui::Color32 = egui::Color32::from_rgb(240, 80, 70);
const MOVE_FILL: egui::Color32 = egui::Color32::from_rgba_premultiplied(150, 90, 30, 80);
pub(super) const WARN_COLOR: egui::Color32 = egui::Color32::from_rgb(240, 180, 60);
pub(super) const ERROR_COLOR: egui::Color32 = egui::Color32::from_rgb(235, 80, 70);

#[derive(Resource, Default)]
pub struct ChartUiState {
    pub(super) selected_actuator: Option<u32>,
    selected_sensor: Option<u32>,
    pub(super) selected_step: Option<usize>,
    /// ロボットの行またはロボット画面で選んだロボット
    pub(super) selected_robot: Option<u32>,
    /// パネルをツールバーだけに畳んでいる
    collapsed: bool,
    /// 各行に速度のグラフを重ねる
    show_velocity: bool,
}

impl ChartUiState {
    /// チャートで選んでいるセンサー (3D ビューで強調する)
    pub fn selected_sensor(&self) -> Option<u32> {
        self.selected_sensor
    }

    fn select_actuator(&mut self, id: u32) {
        self.selected_actuator = Some(id);
        self.selected_sensor = None;
        self.selected_robot = None;
    }

    fn select_sensor(&mut self, id: u32) {
        self.selected_sensor = Some(id);
        self.selected_actuator = None;
        self.selected_robot = None;
    }

    fn select_robot(&mut self, id: u32) {
        self.selected_robot = Some(id);
        self.selected_actuator = None;
        self.selected_sensor = None;
    }
}

/// チャートの1行: アクチュエータ、センサー、ロボットの順に並べる
#[derive(Clone, Copy, PartialEq)]
enum Row {
    Actuator(u32),
    Sensor(u32),
    Robot(u32),
}

fn rows(chart: &TimingChart) -> Vec<Row> {
    let actuators = chart.actuators.iter().map(|a| Row::Actuator(a.id));
    let sensors = chart.sensors.iter().map(|s| Row::Sensor(s.id));
    let robots = chart.robots.iter().map(|r| Row::Robot(r.id));
    actuators.chain(sensors).chain(robots).collect()
}

fn row_count(chart: &TimingChart) -> usize {
    chart.actuators.len() + chart.sensors.len() + chart.robots.len()
}

/// タイミングチャートのパネルが読み書きするもの一式
#[derive(SystemParam)]
pub struct MotionUi<'w> {
    pub(super) chart: ResMut<'w, TimingChart>,
    pub(super) schedule: Res<'w, ChartSchedule>,
    timeline: Res<'w, SensorTimeline>,
    sensor_states: Res<'w, SensorStates>,
    playback: ResMut<'w, Playback>,
    pub(super) state: ResMut<'w, ChartUiState>,
    /// サンプル装置を読み込むときに、コンベアとグリッパも置き換える
    conveyors: ResMut<'w, ConveyorConfigRes>,
    recorder: Res<'w, Recorder>,
    pub(super) pose: Res<'w, SimulationPose>,
    pub(super) jog: ResMut<'w, JogPose>,
    pub(super) robot: ResMut<'w, RobotUiState>,
}

impl MotionUi<'_> {
    pub fn chart(&self) -> &TimingChart {
        &self.chart
    }

    /// 書き換えるときだけ呼ぶ (呼ぶとチャートが変わった扱いになる)
    pub fn chart_mut(&mut self) -> &mut TimingChart {
        &mut self.chart
    }

    /// ワーク搬送の設定 (書き換えるときは `chart_and_conveyors_mut`)
    pub fn conveyors(&self) -> &plantwright_core::conveyor::ConveyorConfig {
        &self.conveyors
    }

    /// チャートと書き換え用のワーク搬送の設定を一度に借りる
    pub fn chart_and_conveyors_mut(
        &mut self,
    ) -> (
        &mut TimingChart,
        &mut plantwright_core::conveyor::ConveyorConfig,
    ) {
        (&mut self.chart, &mut self.conveyors)
    }

    /// チャートでアクチュエータの行を選ぶ (部品の役割から開いたとき)
    pub fn focus_actuator(&mut self, id: u32) {
        self.state.select_actuator(id);
    }

    /// チャートでセンサーの行を選ぶ
    pub fn focus_sensor(&mut self, id: u32) {
        self.state.select_sensor(id);
    }
}

/// 画面下のタイミングチャートのパネル。ステータスバーの上、左右のパネルより外側に置く。
pub fn show_panel(
    root: &mut egui::Ui,
    motion: &mut MotionUi,
    // 読むだけのフレームで「変わった」扱いにしないよう、書くとき (サンプルの読み込み) だけ可変で借りる
    model: &mut ResMut<Model>,
    selection: &Selection,
    camera: &mut MessageWriter<CameraRequest>,
    history: &mut History,
) {
    // 編集はコピーに対して行い、変わったときだけ書き戻す (毎フレーム変更扱いにしないため)
    let mut edited = motion.chart.clone();
    let mut play = *motion.playback;
    let schedule = &motion.schedule;
    let state = &mut *motion.state;
    let mut load_demo = None;

    // 畳んだときと開いたときで別のパネルにする (開いたときの高さを覚えておくため)
    let panel = if state.collapsed {
        egui::Panel::bottom("timing_chart_collapsed").resizable(false)
    } else {
        egui::Panel::bottom("timing_chart")
            .resizable(true)
            .default_size(PANEL_HEIGHT)
            .min_size(120.0)
    };
    panel.show(root, |ui| {
        ui.add_space(2.0);
        load_demo = toolbar(ui, &mut edited, schedule, &mut play, state);
        if state.collapsed {
            return;
        }
        ui.separator();
        ui.horizontal_top(|ui| {
            let chart_width = (ui.available_width() - PROPERTIES_WIDTH - 12.0).max(200.0);
            ui.allocate_ui(egui::vec2(chart_width, ui.available_height()), |ui| {
                egui::ScrollArea::both()
                    .id_salt("timing_chart")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let view = ChartView {
                            schedule,
                            timeline: &motion.timeline,
                            states: &motion.sensor_states,
                        };
                        chart_view(ui, &mut edited, &view, &mut play, state);
                    });
            });
            ui.separator();
            egui::ScrollArea::vertical()
                .id_salt("timing_properties")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.vertical(|ui| {
                        ui.set_width(PROPERTIES_WIDTH - 16.0);
                        properties(ui, &mut edited, schedule, model, selection, state);
                    });
                });
        });
    });

    // 動画の書き出し中は表示だけして、チャートや再生位置の操作は反映しない
    if motion.recorder.is_capturing() {
        return;
    }
    if let Some(which) = load_demo {
        // 部品の入れ替えは1件の履歴にする (チャートの入れ替えは見張りが別の1件にする)
        let conveyors = &mut motion.conveyors;
        history.replace_all(
            model,
            "サンプル装置を読み込み".into(),
            |model| match which {
                Demo::Gantry => demo::load_demo(model, &mut edited, conveyors),
                Demo::Robot => demo::load_robot_demo(model, &mut edited),
            },
        );
        camera.write(CameraRequest::FitAll);
        play = Playback::default();
        *state = ChartUiState::default();
    }
    if edited != *motion.chart {
        *motion.chart = edited;
    }
    motion.playback.set_if_neq(play);
}

// ---------------------------------------------------------------------------
// 上部のツールバー (再生ボタンなど)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum Demo {
    Gantry,
    Robot,
}

/// サンプルのボタンが押されたら、読み込むサンプルを返す
fn toolbar(
    ui: &mut egui::Ui,
    chart: &mut TimingChart,
    schedule: &Schedule,
    play: &mut Playback,
    state: &mut ChartUiState,
) -> Option<Demo> {
    let mut load_demo = None;
    ui.horizontal(|ui| {
        let arrow = if state.collapsed { "▶" } else { "▼" };
        if ui
            .button(format!("{arrow} タイミングチャート"))
            .on_hover_text("パネルを開く / 畳む")
            .clicked()
        {
            state.collapsed = !state.collapsed;
        }
        ui.separator();
        if ui.button("⏮ 先頭へ").clicked() {
            play.time = 0.0;
            play.playing = false;
        }
        let label = if play.playing {
            "⏸ 一時停止"
        } else {
            "▶ 再生"
        };
        if ui.button(label).clicked() {
            if !play.playing && play.time >= schedule.cycle_time {
                play.time = 0.0;
            }
            play.playing = !play.playing;
        }
        ui.checkbox(&mut play.looping, "繰り返し");
        ui.checkbox(&mut state.show_velocity, "速度")
            .on_hover_text("各行に速度のグラフ (オレンジ) を重ねます");
        egui::ComboBox::from_id_salt("speed")
            .width(60.0)
            .selected_text(format!("x{}", play.speed))
            .show_ui(ui, |ui| {
                for speed in [0.1, 0.25, 0.5, 1.0, 2.0] {
                    ui.selectable_value(&mut play.speed, speed, format!("x{speed}"));
                }
            });

        let step = schedule
            .step_at(play.time)
            .map_or("-".to_string(), |i| format!("S{}", i + 1));
        ui.monospace(format!(
            "t = {:5.2} s / サイクル {:.2} s   ステップ {step}",
            play.time, schedule.cycle_time
        ));

        ui.separator();
        if ui.button("+ ステップ").clicked() {
            let at = state.selected_step.map_or(chart.steps.len(), |i| i + 1);
            chart.steps.insert(at, Step::default());
            state.selected_step = Some(at);
        }
        ui.menu_button("+ アクチュエータ", |ui| {
            for kind in ActuatorKind::ALL {
                if ui.button(kind.label()).clicked() {
                    state.select_actuator(chart.add_actuator(kind));
                }
            }
        });
        ui.menu_button("+ センサー", |ui| {
            for kind in SensorKind::ALL {
                if ui.button(kind.label()).clicked() {
                    state.select_sensor(chart.add_sensor(kind));
                }
            }
        });
        if ui.button("サンプル装置").clicked() {
            load_demo = Some(Demo::Gantry);
        }
        if ui.button("ロボットのサンプル").clicked() {
            load_demo = Some(Demo::Robot);
        }
    });

    // サイクルの最後で原点に戻っていないと、繰り返し再生で位置が飛ぶので知らせる
    let not_home: Vec<&str> = chart
        .actuators
        .iter()
        .filter(|a| schedule.final_value(a).abs() > 1e-9)
        .map(|a| a.name.as_str())
        .collect();
    interlock_status(ui, chart, schedule, play);
    if !not_home.is_empty() && schedule.stop.is_none() {
        ui.colored_label(
            WARN_COLOR,
            format!(
                "⚠ サイクル終了時に原点へ戻っていません: {}",
                not_home.join(", ")
            ),
        );
    }
    let unreachable: Vec<String> = schedule
        .moves
        .iter()
        .filter(|m| !m.reached)
        .filter_map(|m| {
            let robot = chart.robot(m.robot)?;
            let point = robot.point(m.point)?;
            Some(format!("S{} {}", m.step + 1, point.name))
        })
        .collect();
    if !unreachable.is_empty() {
        ui.colored_label(
            ERROR_COLOR,
            format!(
                "⚠ ロボットが届かない教示点があります (可動範囲か腕の長さが足りません): {}",
                unreachable.join(", ")
            ),
        );
    }
    load_demo
}

/// インターロックの条件待ち・異常停止を知らせる
fn interlock_status(ui: &mut egui::Ui, chart: &TimingChart, schedule: &Schedule, play: &Playback) {
    let describe = |interlocks: &[plantwright_core::motion::chart::Interlock]| {
        interlocks
            .iter()
            .map(|i| {
                let name = chart
                    .sensor(i.sensor)
                    .map_or("(削除済み)", |s| s.name.as_str());
                format!("{name} が {}", if i.on { "ON" } else { "OFF" })
            })
            .collect::<Vec<_>>()
            .join(", ")
    };
    if let Some(stop) = &schedule.stop {
        let text = format!(
            "⚠ S{} のインターロックが {INTERLOCK_TIMEOUT:.0} 秒たっても成立せず、異常停止します: {} にならない",
            stop.step + 1,
            describe(&stop.unmet)
        );
        ui.colored_label(STOP_COLOR, text);
        return;
    }
    // 再生位置がちょうど条件待ちのところなら、何を待っているかを出す
    let Some(index) = schedule.step_at(play.time) else {
        return;
    };
    let (Some(span), Some(step)) = (schedule.steps.get(index), chart.steps.get(index)) else {
        return;
    };
    if play.time < span.action_start {
        ui.colored_label(
            INTERLOCK_COLOR,
            format!("S{} 条件待ち: {}", index + 1, describe(&step.interlocks)),
        );
    }
}

// ---------------------------------------------------------------------------
// チャート本体
// ---------------------------------------------------------------------------

/// チャートを描くのに使う、再生前に計算済みのデータ
struct ChartView<'a> {
    schedule: &'a Schedule,
    timeline: &'a SensorTimeline,
    states: &'a SensorStates,
}

/// チャート上の座標と時刻の対応 (列 = ステップ、列の中は時間に比例)
struct ChartLayout {
    origin: egui::Pos2,
    column_width: f32,
}

impl ChartLayout {
    fn column_x(&self, step: usize) -> f32 {
        self.origin.x + NAME_WIDTH + step as f32 * self.column_width
    }

    fn row_top(&self, row: usize) -> f32 {
        self.origin.y + HEADER_HEIGHT + row as f32 * ROW_HEIGHT
    }

    fn time_to_x(&self, schedule: &Schedule, t: f64) -> f32 {
        // 異常停止したときは、止まったステップより後の列 (長さ 0) には進まない
        let last = schedule.last_step().unwrap_or(0);
        for (i, span) in schedule.steps.iter().enumerate() {
            if t < span.end || i == last {
                let length = span.end - span.start;
                let fraction = if length > 0.0 {
                    ((t - span.start) / length).clamp(0.0, 1.0)
                } else {
                    // 時間 0 のステップは、そこを過ぎていれば列の右端に置く
                    if t >= span.end { 1.0 } else { 0.0 }
                };
                return self.column_x(i) + fraction as f32 * self.column_width;
            }
        }
        self.column_x(0)
    }

    fn x_to_time(&self, schedule: &Schedule, x: f32) -> f64 {
        let Some(last) = schedule.last_step() else {
            return 0.0;
        };
        let column = (x - self.column_x(0)) / self.column_width;
        let step = (column.floor().max(0.0) as usize).min(last);
        let fraction = (column - step as f32).clamp(0.0, 1.0) as f64;
        let span = schedule.steps[step];
        span.start + fraction * (span.end - span.start)
    }

    /// 座標がどのステップ列にあるか
    fn step_at_x(&self, x: f32, step_count: usize) -> Option<usize> {
        let column = (x - self.column_x(0)) / self.column_width;
        (column >= 0.0 && (column as usize) < step_count).then_some(column as usize)
    }
}
