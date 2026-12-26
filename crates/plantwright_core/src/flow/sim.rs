//! 工程モデルの離散事象シミュレーション (Bevy に依存しない)
//!
//! 「ワークが届いた」「加工が終わった」「故障した」「直った」の事象を時刻順に処理し、
//! 事象のたびに、送り出せるワークを下流へ動かせるだけ動かす。時刻は事象から事象へ飛ぶので、
//! 数時間分のラインでも一瞬で回せる。[`Simulation::advance`] で少しずつ進めれば、
//! 3D ビューで状態の色を見ながら早送りもできる。
//!
//! 乱数は種から決まる自前の SplitMix64 なので、同じ種なら必ず同じ結果になる。
//!
//! ライン連携 ([`Simulation::link`]) をすると、ワークの移動を [`FlowEvent`] として記録し、
//! AGV で運ぶ要素は自分では送り出さずに運び手を待つ ([`Simulation::pick_up`] /
//! [`Simulation::deliver`])。
//!
//! 人が要る工程 ([`Labor`]) は、ワークが届くと「人待ち」になり、その工程ができて手の空いている
//! 出勤中の作業者を呼ぶ。来られる人が複数いれば、割り当てのルール ([`AssignRule`]) で選ぶ
//! (速い人 / いちばん長く手待ちしている人 / 持ち場の人)。
//! 作業者は手が空くと、人待ちの工程のうちいちばん長く待っているところへ行く
//! (「持ち場の人が先」なら自分の持ち場を先に見る)。
//! 別の工程へ移るときは歩行時間がかかる。シフトの終わりや休憩に入るときは、
//! 今の作業を終えてから抜ける (作業の途中では抜けない)。

use std::cmp::Ordering;
use std::collections::{BTreeMap, BinaryHeap, VecDeque};

use super::model::{ElementId, ElementKind, FlowModel, Labor, ProductId, RunSettings};
use super::plan::{OrderStats, OrderStatus};
use crate::staffing::model::{AssignRule, WorkerId};

mod link;
mod report;
mod transfer;
mod workers;

pub use report::{ElementStats, Report, WorkerStats};

/// 設備の状態
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum State {
    /// 加工中 (生成は使わない。バッファはワークがあるとき)
    Working,
    /// ワーク待ち (前の工程から来ない・生成の間隔待ち)
    Waiting,
    /// 詰まり (加工は終わったが、送り先がいっぱいで出せない)
    Blocked,
    /// 故障で停止中
    Down,
    /// 人待ち (ワークはあるが、作業者が来ない)
    NoOperator,
}

impl State {
    pub const ALL: [State; 5] = [
        State::Working,
        State::Waiting,
        State::Blocked,
        State::Down,
        State::NoOperator,
    ];

    pub fn label(self) -> &'static str {
        match self {
            State::Working => "稼働",
            State::Waiting => "待ち",
            State::Blocked => "詰まり",
            State::Down => "故障",
            State::NoOperator => "人待ち",
        }
    }

    fn index(self) -> usize {
        self as usize
    }
}

/// 状態ごとの時間 (秒)。[`State::ALL`] の順。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StateTimes(pub [f64; 5]);

impl StateTimes {
    pub fn get(&self, state: State) -> f64 {
        self.0[state.index()]
    }

    pub fn total(&self) -> f64 {
        self.0.iter().sum()
    }

    /// 全体に対する割合 (0〜1)。時間が 0 なら 0。
    pub fn ratio(&self, state: State) -> f64 {
        let total = self.total();
        if total > 0.0 {
            self.get(state) / total
        } else {
            0.0
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Work {
    /// 生成された時刻
    created: f64,
    product: Option<ProductId>,
    /// 生産計画の注文 (注文の並びの添字)
    order: Option<usize>,
}

/// 実行中の要素1つ分
#[derive(Clone, Debug)]
struct Runtime {
    state: State,
    since: f64,
    times: StateTimes,
    /// 工程: 機械の中のワーク。生成: 出せずに持っているワーク。
    slot: Option<Work>,
    /// 工程: 加工が終わっていて送り出すのを待っている
    done: bool,
    /// 工程: 故障で止まったときの残りの加工時間
    remaining: f64,
    /// 工程: 次の故障までの加工時間
    time_to_failure: f64,
    /// バッファ・搬送 (搬送は運んでいるワーク)
    queue: VecDeque<Work>,
    /// 搬送: `queue` の各ワークが届く時刻 (先頭ほど早い)
    ready: VecDeque<f64>,
    /// 生成した数 (上限の判定用。立ち上がりも含む)
    created: u32,
    /// 集計期間に送り出した数 (排出は受け取った数)
    count: u32,
    failures: u32,
    /// 中身の数 × 時間の積分と最大 (バッファ・工程)
    content_area: f64,
    content_since: f64,
    content_max: usize,
    /// 排出: 生成から排出までの時間の合計
    lead_sum: f64,
    /// 人が要る工程: 付いている (向かっている) 作業者 (作業者の並びの添字)
    operator: Option<usize>,
    /// 人が要る工程: 人が来たら始める加工時間 (秒、人の速さで割る前)
    pending: Option<f64>,
    /// 人が要る工程: 人が来たら加工の前にする段取り替えの時間 (秒)
    pending_setup: f64,
    /// 工程: 最後に加工した品種 (まだ何も加工していなければ None)
    last_product: Option<Option<ProductId>>,
    /// 工程: 集計期間の段取り替えの回数と時間
    setups: u32,
    setup_seconds: f64,
    /// 生成: 生産計画で投入する注文 (先頭から) と、先頭の注文の残り
    plan: VecDeque<usize>,
    plan_left: u32,
    /// 生成: 注文を受け持つ (注文がなくなったら止まる)
    planned: bool,
}

impl Runtime {
    fn new() -> Self {
        Self {
            state: State::Waiting,
            since: 0.0,
            times: StateTimes::default(),
            slot: None,
            done: false,
            remaining: 0.0,
            time_to_failure: f64::INFINITY,
            queue: VecDeque::new(),
            ready: VecDeque::new(),
            created: 0,
            count: 0,
            failures: 0,
            content_area: 0.0,
            content_since: 0.0,
            content_max: 0,
            lead_sum: 0.0,
            operator: None,
            pending: None,
            pending_setup: 0.0,
            last_product: None,
            setups: 0,
            setup_seconds: 0.0,
            plan: VecDeque::new(),
            plan_left: 0,
            planned: false,
        }
    }

    fn content(&self) -> usize {
        self.queue.len() + usize::from(self.slot.is_some())
    }
}

/// 作業者の状態
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WorkerState {
    /// 工程で作業中
    Working,
    /// 工程へ歩いている
    Walking,
    /// 出勤しているが手が空いている
    Idle,
    /// 勤務時間外・休憩中
    OffDuty,
}

impl WorkerState {
    pub const ALL: [WorkerState; 4] = [
        WorkerState::Working,
        WorkerState::Walking,
        WorkerState::Idle,
        WorkerState::OffDuty,
    ];

    pub fn label(self) -> &'static str {
        match self {
            WorkerState::Working => "作業",
            WorkerState::Walking => "歩行",
            WorkerState::Idle => "手待ち",
            WorkerState::OffDuty => "休み",
        }
    }

    fn index(self) -> usize {
        self as usize
    }
}

/// 作業者の状態ごとの時間 (秒)。[`WorkerState::ALL`] の順。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WorkerTimes(pub [f64; 4]);

impl WorkerTimes {
    pub fn get(&self, state: WorkerState) -> f64 {
        self.0[state.index()]
    }

    /// 出勤している時間 (休み以外)
    pub fn on_duty(&self) -> f64 {
        self.0.iter().sum::<f64>() - self.get(WorkerState::OffDuty)
    }

    /// 出勤している時間に対する割合 (0〜1)
    pub fn ratio(&self, state: WorkerState) -> f64 {
        let on = self.on_duty();
        if on > 0.0 && state != WorkerState::OffDuty {
            self.get(state) / on
        } else {
            0.0
        }
    }
}

/// 実行中の作業者1人分 (欠勤の人は入れない)
#[derive(Clone, Debug)]
struct WorkerRt {
    id: WorkerId,
    name: String,
    state: WorkerState,
    since: f64,
    times: WorkerTimes,
    /// シフト上、今働く時間か
    on_duty: bool,
    /// 最後にいた工程 (要素の添字)。歩行時間の判定に使う。
    at: Option<usize>,
    /// シフトがあれば次の切り替えを入れる
    shift: Option<crate::staffing::model::Shift>,
    /// 要素ごとの作業の速さ (できない工程は None)
    speed: Vec<Option<f64>>,
    /// 持ち場 (要素の添字)
    primary: Option<usize>,
    /// 持ち場のライン。ほかのラインの作業は応援として数える
    home_line: Option<super::model::LineId>,
    /// 集計期間に終えた作業の数
    tasks: u32,
    /// そのうち、持ち場のライン以外での作業の数
    support_tasks: u32,
    /// 集計期間に歩いた回数
    walks: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EventKind {
    /// 生成がワークを出す
    Arrival,
    /// 工程の加工が終わる
    Done,
    /// 工程が故障する
    Fail,
    /// 工程の修理が終わる
    Repair,
    /// 作業者 (`element` は作業者の添字) のシフト・休憩が切り替わる
    WorkerShift,
    /// 工程に作業者が歩いて着く
    WorkerArrive,
    /// 投入・段取りが終わって、工程の作業者の手が空く
    OperatorRelease,
    /// 搬送しているワークが届く
    TransportArrive,
}

#[derive(Clone, Copy, Debug)]
struct Event {
    time: f64,
    /// 同じ時刻の事象は入れた順に処理する
    seq: u64,
    element: usize,
    kind: EventKind,
}

impl PartialEq for Event {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl Eq for Event {}
impl PartialOrd for Event {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Event {
    /// BinaryHeap は大きい方から出すので、早い事象ほど大きくする
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .time
            .total_cmp(&self.time)
            .then(other.seq.cmp(&self.seq))
    }
}

/// 種から決まる乱数 (SplitMix64)
#[derive(Clone, Debug)]
struct Rng(u64);

impl Rng {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// [0, 1) の一様乱数
    fn uniform(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }

    /// 平均 `mean` の指数分布
    fn exponential(&mut self, mean: f64) -> f64 {
        -mean * (1.0 - self.uniform()).ln()
    }

    /// `mean` の ± `spread` 割合の一様分布
    fn around(&mut self, mean: f64, spread: f64) -> f64 {
        if spread <= 0.0 {
            mean
        } else {
            mean * (1.0 + spread * (2.0 * self.uniform() - 1.0))
        }
    }
}

/// ライン連携で記録する出来事
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FlowEvent {
    /// ワークが `from` から `to` へ移った。`carried` は AGV が運んで降ろしたもの。
    Moved {
        time: f64,
        from: ElementId,
        to: ElementId,
        carried: bool,
    },
    /// AGV で送り出す要素に、運んでもらうワークが1個できた
    CarrierNeeded { time: f64, element: ElementId },
}

/// AGV に積まれて運ばれている途中のワークの荷札
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LoadId(pub u64);

/// ライン連携の状態
#[derive(Clone, Debug, Default)]
struct Link {
    /// 送り出しを外 (AGV) に任せる要素 (要素の並びの添字)
    external: Vec<bool>,
    /// 運び手を頼んだが、まだ積まれていない数
    requested: Vec<usize>,
    /// 運ばれている途中のワーク: 荷札 → (積んだ要素, ワーク)
    transit: BTreeMap<LoadId, (usize, Work)>,
    next_load: u64,
    /// 降ろされたが、送り先が空かずにまだ入れていないワーク
    deliveries: VecDeque<(usize, Work)>,
    events: Vec<FlowEvent>,
    /// 投入を止めている生成
    held_sources: Vec<bool>,
    /// 投入を止めている間に来た「出す時刻」(再開したらすぐ出す)
    held_arrivals: Vec<bool>,
}

/// グラフ用に一定間隔で記録する値
#[derive(Clone, Debug, PartialEq)]
pub struct Sample {
    pub time: f64,
    /// ライン内のワーク数 (仕掛数)
    pub wip: usize,
    /// 開始からの排出数の合計
    pub output: u32,
    /// 要素ごとの状態 (要素の並び順)
    pub states: Vec<State>,
}

/// 記録する点の数
const SAMPLE_COUNT: usize = 240;

/// 実行中のシミュレーション
#[derive(Clone, Debug)]
pub struct Simulation {
    model: FlowModel,
    /// 要素ごとの送り先 (要素の並びの添字)
    next: Vec<Vec<usize>>,
    runtime: Vec<Runtime>,
    events: BinaryHeap<Event>,
    seq: u64,
    rng: Rng,
    now: f64,
    /// ライン内のワーク数と、その時間積分 (集計期間のみ)
    wip: usize,
    wip_area: f64,
    wip_since: f64,
    wip_max: usize,
    output_total: u32,
    samples: Vec<Sample>,
    sample_interval: f64,
    next_sample: f64,
    /// ライン連携 (しないときは None)
    link: Option<Link>,
    /// 出勤する作業者
    workers: Vec<WorkerRt>,
    /// 注文ごとの投入数・排出数・排出し終えた時刻
    order_released: Vec<u32>,
    order_done: Vec<u32>,
    order_finished: Vec<Option<f64>>,
    /// 集計期間に排出した数 (品種ごと)
    product_output: Vec<(Option<ProductId>, u32)>,
}

impl Simulation {
    /// モデルから作る。回せないモデルなら理由を返す。
    pub fn new(model: &FlowModel) -> Result<Self, Vec<String>> {
        let problems = model.problems();
        if !problems.is_empty() {
            return Err(problems);
        }
        let next = model
            .elements
            .iter()
            .map(|e| e.next.iter().filter_map(|&n| model.index_of(n)).collect())
            .collect();
        let settings = model.settings;
        let mut sim = Self {
            model: model.clone(),
            next,
            runtime: vec![Runtime::new(); model.elements.len()],
            events: BinaryHeap::new(),
            seq: 0,
            rng: Rng(settings.seed),
            now: 0.0,
            wip: 0,
            wip_area: 0.0,
            wip_since: 0.0,
            wip_max: 0,
            output_total: 0,
            samples: Vec::new(),
            sample_interval: settings.duration / SAMPLE_COUNT as f64,
            next_sample: 0.0,
            link: None,
            workers: Vec::new(),
            order_released: vec![0; model.orders.len()],
            order_done: vec![0; model.orders.len()],
            order_finished: model
                .orders
                .iter()
                .map(|o| (o.quantity == 0).then_some(0.0))
                .collect(),
            product_output: Vec::new(),
        };
        sim.start_workers();
        sim.start_plan();
        for i in 0..sim.runtime.len() {
            match sim.model.elements[i].kind {
                ElementKind::Source { .. } => {
                    let rt = &sim.runtime[i];
                    if !rt.planned || !rt.plan.is_empty() {
                        sim.schedule(0.0, i, EventKind::Arrival);
                    }
                }
                ElementKind::Process {
                    failure: Some(f), ..
                } => sim.runtime[i].time_to_failure = sim.rng.exponential(f.mtbf),
                _ => {}
            }
        }
        Ok(sim)
    }

    pub fn settings(&self) -> RunSettings {
        self.model.settings
    }

    pub fn now(&self) -> f64 {
        self.now
    }

    pub fn finished(&self) -> bool {
        self.now >= self.model.settings.duration
    }

    /// 要素の今の状態 (要素の並び順)
    pub fn state_of(&self, id: ElementId) -> Option<State> {
        let i = self.model.index_of(id)?;
        Some(self.runtime[i].state)
    }

    /// 要素の中にあるワーク数
    pub fn content_of(&self, id: ElementId) -> Option<usize> {
        let i = self.model.index_of(id)?;
        Some(self.runtime[i].content())
    }

    /// 時刻 `until` (回す時間で頭打ち) まで進める。1回に処理する事象は `max_events` まで。
    /// 届いた時刻を返す (事象が多すぎて途中で止めたときは `until` より前)。
    pub fn advance(&mut self, until: f64, max_events: usize) -> f64 {
        let until = until.min(self.model.settings.duration);
        let mut handled = 0;
        while let Some(event) = self.events.peek().copied() {
            if event.time > until {
                break;
            }
            if handled >= max_events {
                self.record_samples(event.time);
                self.now = self.now.max(event.time);
                return self.now;
            }
            self.events.pop();
            self.record_samples(event.time);
            self.now = event.time;
            self.handle(event);
            self.settle();
            handled += 1;
        }
        self.record_samples(until);
        self.now = until;
        if self.finished() {
            // 最後の点 (回す時間ちょうど) も記録する
            self.next_sample = self.next_sample.min(until);
            self.push_sample(until);
        }
        self.now
    }

    /// 最後まで回して結果を返す
    pub fn run(model: &FlowModel) -> Result<Report, Vec<String>> {
        let mut sim = Self::new(model)?;
        sim.advance(f64::INFINITY, usize::MAX);
        Ok(sim.report())
    }

    // --- 事象の処理 ------------------------------------------------------------

    fn schedule(&mut self, time: f64, element: usize, kind: EventKind) {
        self.seq += 1;
        self.events.push(Event {
            time,
            seq: self.seq,
            element,
            kind,
        });
    }

    fn handle(&mut self, event: Event) {
        let i = event.element;
        match event.kind {
            EventKind::Arrival => {
                if let Some(link) = self.link.as_mut()
                    && link.held_sources[i]
                {
                    link.held_arrivals[i] = true;
                    return;
                }
                let (product, order) = if self.runtime[i].planned {
                    let Some(k) = self.next_planned(i) else {
                        return;
                    };
                    (Some(self.model.orders[k].product), Some(k))
                } else {
                    (self.model.elements[i].product, None)
                };
                self.runtime[i].slot = Some(Work {
                    created: self.now,
                    product,
                    order,
                });
                self.runtime[i].created += 1;
                // 下流に送れなければそのまま詰まり。送れたら settle で待ちに戻る。
                self.set_state(i, State::Blocked);
            }
            EventKind::Done => {
                self.runtime[i].done = true;
                self.set_state(i, State::Blocked);
                if self.model.elements[i].labor == Labor::Full {
                    self.release_operator(i);
                }
            }
            EventKind::Fail => {
                if self.measuring() {
                    self.runtime[i].failures += 1;
                }
                self.set_state(i, State::Down);
                let mttr = self.failure_of(i).map_or(0.0, |f| f.mttr);
                let repair = self.rng.exponential(mttr);
                self.schedule(self.now + repair, i, EventKind::Repair);
            }
            EventKind::Repair => {
                if let Some(f) = self.failure_of(i) {
                    self.runtime[i].time_to_failure = self.rng.exponential(f.mtbf);
                }
                let remaining = self.runtime[i].remaining;
                self.start_work(i, remaining);
            }
            EventKind::WorkerShift => self.shift_change(i),
            EventKind::WorkerArrive => {
                if let Some(w) = self.runtime[i].operator {
                    self.workers[w].at = Some(i);
                    self.begin_task(i);
                }
            }
            EventKind::OperatorRelease => self.release_operator(i),
            EventKind::TransportArrive => self.update_transport_state(i),
        }
    }

    fn failure_of(&self, i: usize) -> Option<super::model::Failure> {
        match self.model.elements[i].kind {
            ElementKind::Process { failure, .. } => failure,
            _ => None,
        }
    }

    /// 工程で `duration` 秒の加工を始める (故障するならその時刻に故障を入れる)
    fn start_work(&mut self, i: usize, duration: f64) {
        self.set_state(i, State::Working);
        let rt = &mut self.runtime[i];
        if rt.time_to_failure < duration {
            let at = self.now + rt.time_to_failure;
            rt.remaining = duration - rt.time_to_failure;
            rt.time_to_failure = 0.0;
            self.schedule(at, i, EventKind::Fail);
        } else {
            rt.time_to_failure -= duration;
            self.schedule(self.now + duration, i, EventKind::Done);
        }
    }
}

#[cfg(test)]
mod tests;
