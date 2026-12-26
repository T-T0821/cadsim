use super::super::model::{Failure, KindTag, sample_line};
use super::*;

/// 生成 → 工程 × n → 排出 (ばらつきなし)
fn line(interval: f64, cycles: &[f64]) -> FlowModel {
    let mut m = FlowModel::default();
    let s = m.append(KindTag::Source);
    if let ElementKind::Source { interval: i, .. } = &mut m.get_mut(s).unwrap().kind {
        *i = interval;
    }
    for &c in cycles {
        let p = m.append(KindTag::Process);
        if let ElementKind::Process { cycle_time, .. } = &mut m.get_mut(p).unwrap().kind {
            *cycle_time = c;
        }
    }
    m.append(KindTag::Sink);
    m.settings.duration = 3600.0;
    m
}

fn close(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol
}

#[test]
fn slowest_process_sets_the_pace_and_is_the_bottleneck() {
    // 10 秒ごとに投入、20 秒 → 30 秒 → 5 秒の工程。30 秒の工程が律速する。
    let m = line(10.0, &[20.0, 30.0, 5.0]);
    let r = Simulation::run(&m).unwrap();
    // 最初の1個は 55 秒で出て、あとは 30 秒ごと
    assert_eq!(r.output, 1 + ((3600.0 - 55.0) / 30.0) as u32);
    let slow = m.elements[2].id;
    assert_eq!(r.bottleneck, Some(slow));
    let stats = r.element(slow).unwrap();
    assert!(stats.times.ratio(State::Working) > 0.98);
    // 前の工程は詰まり、後ろの工程は待つ
    let before = r.element(m.elements[1].id).unwrap();
    assert!(before.times.ratio(State::Blocked) > 0.3, "{before:?}");
    let after = r.element(m.elements[3].id).unwrap();
    assert!(after.times.ratio(State::Waiting) > 0.8, "{after:?}");
    assert!(close(r.cycle_time.unwrap(), 30.0, 0.5));
    // 生成も詰まる
    let source = r.element(m.elements[0].id).unwrap();
    assert!(source.times.ratio(State::Blocked) > 0.5);
}

#[test]
fn a_fast_line_follows_the_source() {
    let m = line(60.0, &[10.0]);
    let r = Simulation::run(&m).unwrap();
    // 0, 60, ..., 3540 秒に投入。3600 秒の投入は 10 秒後に終わらないので数えない。
    assert_eq!(r.output, 60);
    let p = r.element(m.elements[1].id).unwrap();
    assert!(close(p.times.ratio(State::Working), 1.0 / 6.0, 0.01));
    assert!(close(p.average_cycle.unwrap(), 10.0, 1e-9));
    assert!(close(r.lead_time.unwrap(), 10.0, 1e-9));
    // 仕掛はほとんどの時間 0 か 1
    assert!(close(r.wip_average, 1.0 / 6.0, 0.01));
    assert_eq!(r.wip_max, 1);
}

#[test]
fn source_limit_stops_generation() {
    let mut m = line(1.0, &[1.0]);
    if let ElementKind::Source { limit, .. } = &mut m.elements[0].kind {
        *limit = Some(7);
    }
    let r = Simulation::run(&m).unwrap();
    assert_eq!(r.output, 7);
}

#[test]
fn buffer_absorbs_and_counts_contents() {
    // 生成 5 秒、工程 10 秒の前に容量 3 のバッファ。バッファはすぐ満杯になる。
    let mut m = FlowModel::default();
    m.append(KindTag::Source);
    let b = m.append(KindTag::Buffer);
    m.append(KindTag::Process);
    m.append(KindTag::Sink);
    if let ElementKind::Source { interval, .. } = &mut m.elements[0].kind {
        *interval = 5.0;
    }
    if let ElementKind::Buffer { capacity } = &mut m.get_mut(b).unwrap().kind {
        *capacity = 3;
    }
    if let ElementKind::Process { cycle_time, .. } = &mut m.elements[2].kind {
        *cycle_time = 10.0;
    }
    m.settings.duration = 3600.0;
    let r = Simulation::run(&m).unwrap();
    let buffer = r.element(b).unwrap();
    assert_eq!(buffer.content_max, 3);
    assert!(buffer.content_average > 2.9, "{buffer:?}");
    // 工程の中の1個 + バッファの3個 (+ 生成が持っている1個は数えない)
    assert_eq!(r.wip_max, 4);
}

#[test]
fn failures_stop_the_process_for_about_the_mttr_ratio() {
    let mut m = line(1.0, &[10.0]);
    m.settings.duration = 200.0 * 3600.0;
    if let ElementKind::Process { failure, .. } = &mut m.elements[1].kind {
        *failure = Some(Failure {
            mtbf: 900.0,
            mttr: 100.0,
        });
    }
    let r = Simulation::run(&m).unwrap();
    let p = r.element(m.elements[1].id).unwrap();
    // 稼働 900 : 故障 100 の割合に近づく
    assert!(close(p.times.ratio(State::Down), 0.1, 0.01), "{p:?}");
    assert!(p.failures > 500);
    assert!(close(r.throughput_per_hour, 360.0 * 0.9, 5.0));
}

#[test]
fn same_seed_gives_the_same_result() {
    let m = sample_line();
    assert_eq!(Simulation::run(&m), Simulation::run(&m));
    let mut other = m.clone();
    other.settings.seed = 2;
    assert_ne!(
        Simulation::run(&m).unwrap().output,
        Simulation::run(&other).unwrap().output
    );
}

#[test]
fn warmup_is_excluded_from_the_statistics() {
    let mut m = line(10.0, &[20.0]);
    m.settings.warmup = 600.0;
    let r = Simulation::run(&m).unwrap();
    assert!(close(r.measured, 3000.0, 1e-9));
    // 600, 620, …, 3600 秒に排出 (両端を含む)
    assert_eq!(r.output, 151);
    let p = r.element(m.elements[1].id).unwrap();
    assert!(close(p.times.total(), 3000.0, 1e-6));
}

#[test]
fn stepping_matches_a_full_run() {
    let m = sample_line();
    let full = Simulation::run(&m).unwrap();
    let mut sim = Simulation::new(&m).unwrap();
    let mut t = 0.0;
    while !sim.finished() {
        t = sim.advance(t + 123.4, 50);
    }
    assert_eq!(sim.report(), full);
    assert_eq!(full.samples.len(), SAMPLE_COUNT + 1);
    assert_eq!(full.samples.last().unwrap().time, m.settings.duration);
}

#[test]
fn energy_uses_rated_power_while_working() {
    let mut m = line(60.0, &[30.0]);
    m.elements[1].energy = super::super::model::Energy {
        rated_kw: 2.0,
        standby_kw: 1.0,
        air_l_per_min: 100.0,
    };
    let r = Simulation::run(&m).unwrap();
    // 1 時間の半分が稼働: 2 kW × 0.5 h + 1 kW × 0.5 h
    assert!(close(r.energy_kwh, 1.5, 0.01), "{}", r.energy_kwh);
    // 100 L/min × 30 分 = 3 m³
    assert!(close(r.air_m3, 3.0, 0.05), "{}", r.air_m3);
    assert!(close(r.energy_per_work_kwh.unwrap(), 1.5 / 60.0, 0.001));
}

#[test]
fn invalid_models_are_rejected() {
    assert!(Simulation::new(&FlowModel::default()).is_err());
}

// --- 人員配置 ---------------------------------------------------------------

use crate::staffing::model::{Break, Shift};

/// 工程ごとに人の要否を決め、`workers` 人 (全員が全工程をできる、速さ 1.0) を入れる
fn staffed(mut m: FlowModel, labor: &[Labor], workers: usize) -> FlowModel {
    let processes: Vec<ElementId> = m
        .elements
        .iter()
        .filter(|e| e.kind.tag() == KindTag::Process)
        .map(|e| e.id)
        .collect();
    for (&id, &l) in processes.iter().zip(labor) {
        m.get_mut(id).unwrap().labor = l;
    }
    for _ in 0..workers {
        let w = m.staffing.add_worker();
        for &p in &processes {
            m.staffing.worker_mut(w).unwrap().set_skill(p, true);
        }
    }
    m
}

#[test]
fn one_person_for_two_manual_processes_halves_the_pace() {
    // 1 秒ごとに投入、10 秒の手作業が 2 つ。1 人だと 20 秒に 1 個、2 人なら 10 秒に 1 個。
    let base = line(1.0, &[10.0, 10.0]);
    let one = Simulation::run(&staffed(base.clone(), &[Labor::Full, Labor::Full], 1)).unwrap();
    let two = Simulation::run(&staffed(base, &[Labor::Full, Labor::Full], 2)).unwrap();
    assert!(
        close(one.throughput_per_hour, 180.0, 3.0),
        "{}",
        one.throughput_per_hour
    );
    assert!(
        close(two.throughput_per_hour, 360.0, 3.0),
        "{}",
        two.throughput_per_hour
    );
    // 1 人のときはどちらの工程も半分くらい人待ち
    let p = one.element(one.elements[1].id).unwrap();
    assert!(p.times.ratio(State::NoOperator) > 0.3, "{p:?}");
    assert!(one.workers[0].utilization() > 0.99);
    assert_eq!(two.workers.len(), 2);
}

#[test]
fn load_only_frees_the_operator_while_the_machine_runs() {
    // 投入 5 秒 + 自動 25 秒の機械が直列に 2 台。1 人で両方の投入を回せるが、
    // 2 台が同時に空くので片方は 5 秒人待ちになり、35 秒に 1 個になる。
    let m = staffed(
        line(1.0, &[30.0, 30.0]),
        &[Labor::Load { seconds: 5.0 }, Labor::Load { seconds: 5.0 }],
        1,
    );
    let r = Simulation::run(&m).unwrap();
    assert!(
        close(r.throughput_per_hour, 3600.0 / 35.0, 2.0),
        "{}",
        r.throughput_per_hour
    );
    let w = &r.workers[0];
    // 35 秒ごとに 5 秒 × 2 台の作業
    assert!(
        close(w.times.ratio(WorkerState::Working), 10.0 / 35.0, 0.03),
        "{w:?}"
    );
    // 人が加工中ずっと付く場合 (30 秒 × 2 台を 1 人) よりずっと速い
    let full = staffed(line(1.0, &[30.0, 30.0]), &[Labor::Full, Labor::Full], 1);
    assert!(Simulation::run(&full).unwrap().throughput_per_hour < 61.0);
}

#[test]
fn faster_workers_shorten_manual_work() {
    let mut m = staffed(line(1.0, &[10.0]), &[Labor::Full], 1);
    let p = m.elements[1].id;
    m.staffing.workers[0].skills[0] = crate::staffing::model::Skill {
        element: p,
        speed: 2.0,
    };
    let r = Simulation::run(&m).unwrap();
    assert!(
        close(r.throughput_per_hour, 720.0, 3.0),
        "{}",
        r.throughput_per_hour
    );
}

#[test]
fn walking_between_stations_costs_time() {
    let mut m = staffed(line(1.0, &[10.0, 10.0]), &[Labor::Full, Labor::Full], 1);
    m.staffing.walk_seconds = 5.0;
    let r = Simulation::run(&m).unwrap();
    // 10 秒 + 歩行 5 秒 を 2 回で 30 秒に 1 個
    assert!(
        close(r.throughput_per_hour, 120.0, 3.0),
        "{}",
        r.throughput_per_hour
    );
    let w = &r.workers[0];
    assert!(
        close(w.times.ratio(WorkerState::Walking), 1.0 / 3.0, 0.03),
        "{w:?}"
    );
    assert!(w.walks > 200);
}

#[test]
fn lunch_break_stops_manual_work() {
    // 8:00 から 4 時間回す。11:00〜12:00 は休憩なので 3 時間分しか作れない。
    let mut m = staffed(line(1.0, &[10.0]), &[Labor::Full], 1);
    m.settings.duration = 4.0 * 3600.0;
    let shift = m.staffing.insert_shift(Shift {
        id: 0,
        name: "日勤".into(),
        start: 8.0 * 3600.0,
        end: 17.0 * 3600.0,
        breaks: vec![Break {
            start: 11.0 * 3600.0,
            end: 12.0 * 3600.0,
        }],
    });
    m.staffing.workers[0].shift = Some(shift);
    let r = Simulation::run(&m).unwrap();
    assert!((1078..=1081).contains(&r.output), "{}", r.output);
    let w = &r.workers[0];
    assert!(
        close(w.times.get(WorkerState::OffDuty), 3600.0, 10.0),
        "{w:?}"
    );
    assert!(close(w.utilization(), 1.0, 0.01));
}

#[test]
fn absent_workers_do_not_come() {
    let mut m = staffed(line(1.0, &[10.0, 10.0]), &[Labor::Full, Labor::Full], 2);
    m.staffing.workers[1].absent = true;
    let r = Simulation::run(&m).unwrap();
    assert_eq!(r.workers.len(), 1);
    assert!(close(r.throughput_per_hour, 180.0, 3.0));
}

#[test]
fn longest_idle_spreads_work_evenly() {
    // 3 人とも同じ速さで 1 工程だけ。速い人ルールでは名簿の上の人に偏るが、
    // 手待ちの長い人ルールでは均等になる。
    let base = staffed(line(15.0, &[10.0]), &[Labor::Full], 3);
    let fastest = Simulation::run(&base).unwrap();
    let mut even = base.clone();
    even.staffing.rule = AssignRule::LongestIdle;
    let even = Simulation::run(&even).unwrap();
    let tasks = |r: &Report| r.workers.iter().map(|w| w.tasks).collect::<Vec<_>>();
    assert_eq!(fastest.output, even.output);
    let f = tasks(&fastest);
    assert!(f[0] > f[1] + f[2], "{f:?}");
    let e = tasks(&even);
    let (lo, hi) = (e.iter().min().unwrap(), e.iter().max().unwrap());
    assert!(hi - lo <= 1, "{e:?}");
}

#[test]
fn primary_rule_keeps_people_at_their_stations() {
    // 2 人とも 2 工程できるが、持ち場を分けると歩かなくて済む
    let mut m = staffed(line(1.0, &[10.0, 10.0]), &[Labor::Full, Labor::Full], 2);
    m.staffing.walk_seconds = 5.0;
    let (p1, p2) = (m.elements[1].id, m.elements[2].id);
    let walks_fastest: u32 = Simulation::run(&m)
        .unwrap()
        .workers
        .iter()
        .map(|w| w.walks)
        .sum();
    m.staffing.rule = AssignRule::Primary;
    m.staffing.workers[0].primary = Some(p1);
    m.staffing.workers[1].primary = Some(p2);
    let r = Simulation::run(&m).unwrap();
    let walks: u32 = r.workers.iter().map(|w| w.walks).sum();
    assert!(walks <= 2, "{walks}");
    assert!(walks_fastest > walks, "{walks_fastest}");
    assert!(close(r.throughput_per_hour, 360.0, 3.0));
}

#[test]
fn staffed_sample_is_deterministic_and_steppable() {
    let mut m = sample_line();
    crate::flow::model::apply_sample_staffing(&mut m);
    let full = Simulation::run(&m).unwrap();
    let mut sim = Simulation::new(&m).unwrap();
    let mut t = 0.0;
    while !sim.finished() {
        t = sim.advance(t + 77.7, 40);
    }
    assert_eq!(sim.report(), full);
    assert_eq!(full.workers.len(), 3);
    // 昼休みがあるので、人のいないラインより少ない
    let unstaffed = Simulation::run(&sample_line()).unwrap();
    assert!(
        full.output < unstaffed.output,
        "{} {}",
        full.output,
        unstaffed.output
    );
}
