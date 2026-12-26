//! 集計 (状態の時間・試料・結果のまとめ)

use super::*;

impl Simulation {
    // --- 集計 ---------------------------------------------------------------

    pub(super) fn measuring(&self) -> bool {
        self.now >= self.model.settings.warmup
    }

    /// 集計期間に入っている時間 (`from` から今まで)
    pub(super) fn measured_span(&self, from: f64) -> f64 {
        (self.now - from.max(self.model.settings.warmup)).max(0.0)
    }

    pub(super) fn set_state(&mut self, i: usize, state: State) {
        let span = self.measured_span(self.runtime[i].since);
        let rt = &mut self.runtime[i];
        rt.times.0[rt.state.index()] += span;
        rt.state = state;
        rt.since = self.now;
    }

    /// 中身の数が変わる直前に呼び、それまでの積分を足す
    pub(super) fn track_content(&mut self, i: usize) {
        let span = self.measured_span(self.runtime[i].content_since);
        let rt = &mut self.runtime[i];
        rt.content_area += rt.content() as f64 * span;
        rt.content_since = self.now;
    }

    pub(super) fn change_wip(&mut self, delta: isize) {
        self.wip_area += self.wip as f64 * self.measured_span(self.wip_since);
        self.wip_since = self.now;
        self.wip = self.wip.saturating_add_signed(delta);
        if self.measuring() {
            self.wip_max = self.wip_max.max(self.wip);
        }
    }

    pub(super) fn record_samples(&mut self, upto: f64) {
        while self.next_sample < upto && self.next_sample < self.model.settings.duration {
            self.push_sample(self.next_sample);
        }
    }

    pub(super) fn push_sample(&mut self, time: f64) {
        if self.samples.last().is_some_and(|s| s.time >= time) {
            return;
        }
        self.samples.push(Sample {
            time,
            wip: self.wip,
            output: self.output_total,
            states: self.runtime.iter().map(|r| r.state).collect(),
        });
        self.next_sample = time + self.sample_interval;
    }

    /// 今の時刻までに記録した推移 (時刻の早い順)
    pub fn samples(&self) -> &[Sample] {
        &self.samples
    }

    /// 今の時刻までの集計
    pub fn report(&self) -> Report {
        let settings = self.model.settings;
        let measured = (self.now - settings.warmup).max(0.0);
        let elements: Vec<ElementStats> = self
            .model
            .elements
            .iter()
            .zip(&self.runtime)
            .map(|(e, rt)| {
                let mut times = rt.times;
                times.0[rt.state.index()] += self.measured_span(rt.since);
                let content_area =
                    rt.content_area + rt.content() as f64 * self.measured_span(rt.content_since);
                let hours = |s: f64| s / 3600.0;
                let working = times.get(State::Working);
                let energy_kwh = e.energy.rated_kw * hours(working)
                    + e.energy.standby_kw * hours(times.total() - working);
                let air_m3 = e.energy.air_l_per_min * working / 60.0 / 1000.0;
                ElementStats {
                    id: e.id,
                    name: e.name.clone(),
                    kind: e.kind.tag(),
                    part: e.part,
                    times,
                    count: rt.count,
                    failures: rt.failures,
                    average_cycle: (rt.count > 0 && matches!(e.kind, ElementKind::Process { .. }))
                        .then_some(working / rt.count as f64),
                    content_average: if measured > 0.0 {
                        content_area / measured
                    } else {
                        0.0
                    },
                    content_max: rt.content_max,
                    lead_time: (rt.count > 0 && matches!(e.kind, ElementKind::Sink))
                        .then_some(rt.lead_sum / rt.count as f64),
                    energy_kwh,
                    air_m3,
                    setups: rt.setups,
                    setup_seconds: rt.setup_seconds,
                }
            })
            .collect();
        let output: u32 = elements
            .iter()
            .filter(|e| e.kind == super::super::model::KindTag::Sink)
            .map(|e| e.count)
            .sum();
        let lead_sum: f64 = elements
            .iter()
            .filter_map(|e| Some(e.lead_time? * e.count as f64))
            .sum();
        let workers = self
            .workers
            .iter()
            .map(|w| {
                let mut times = w.times;
                times.0[w.state.index()] += self.measured_span(w.since);
                WorkerStats {
                    id: w.id,
                    name: w.name.clone(),
                    times,
                    tasks: w.tasks,
                    support_tasks: w.support_tasks,
                    walks: w.walks,
                }
            })
            .collect();
        let orders = self
            .model
            .orders
            .iter()
            .enumerate()
            .map(|(k, o)| {
                let finished = self.order_finished[k];
                let status = match finished {
                    Some(t) if t <= o.due => OrderStatus::OnTime,
                    Some(_) => OrderStatus::Late,
                    None if self.now > o.due => OrderStatus::Late,
                    None => OrderStatus::Open,
                };
                OrderStats {
                    name: o.name.clone(),
                    product: o.product,
                    quantity: o.quantity,
                    released: self.order_released[k],
                    done: self.order_done[k],
                    finished,
                    due: o.due,
                    status,
                }
            })
            .collect();
        // 品種の並び順、最後に品種なし
        let mut product_output: Vec<(Option<ProductId>, u32)> = self
            .model
            .products
            .iter()
            .map(|p| Some(p.id))
            .chain([None])
            .filter_map(|p| {
                let n = self
                    .product_output
                    .iter()
                    .find(|(q, _)| *q == p)
                    .map_or(0, |(_, n)| *n);
                (n > 0).then_some((p, n))
            })
            .collect();
        // 消した品種のワークが残っていた場合も数える
        for &(p, n) in &self.product_output {
            if !product_output.iter().any(|(q, _)| *q == p) {
                product_output.push((p, n));
            }
        }
        let wip_area = self.wip_area + self.wip as f64 * self.measured_span(self.wip_since);
        let energy_kwh = elements.iter().map(|e| e.energy_kwh).sum();
        let air_m3 = elements.iter().map(|e| e.air_m3).sum();
        Report {
            time: self.now,
            measured,
            output,
            throughput_per_hour: if measured > 0.0 {
                output as f64 * 3600.0 / measured
            } else {
                0.0
            },
            cycle_time: (output > 0).then_some(measured / output as f64),
            lead_time: (output > 0).then_some(lead_sum / output as f64),
            wip_average: if measured > 0.0 {
                wip_area / measured
            } else {
                0.0
            },
            wip_max: self.wip_max,
            bottleneck: bottleneck(&elements),
            energy_kwh,
            air_m3,
            energy_per_work_kwh: (output > 0).then_some(energy_kwh / output as f64),
            elements,
            workers,
            orders,
            product_output,
            samples: self.samples.clone(),
        }
    }
}

/// 作業者1人分の集計
#[derive(Clone, Debug, PartialEq)]
pub struct WorkerStats {
    pub id: WorkerId,
    pub name: String,
    /// 集計期間の状態ごとの時間
    pub times: WorkerTimes,
    /// 終えた作業の数
    pub tasks: u32,
    /// そのうち、持ち場のライン以外 (応援) での作業の数
    pub support_tasks: u32,
    /// 別の工程へ歩いた回数
    pub walks: u32,
}

impl WorkerStats {
    /// 稼働率: 出勤している時間のうち、作業と歩行の割合
    pub fn utilization(&self) -> f64 {
        self.times.ratio(WorkerState::Working) + self.times.ratio(WorkerState::Walking)
    }
}

/// 要素1つ分の集計
#[derive(Clone, Debug, PartialEq)]
pub struct ElementStats {
    pub id: ElementId,
    pub name: String,
    pub kind: super::super::model::KindTag,
    pub part: Option<u32>,
    /// 集計期間の状態ごとの時間
    pub times: StateTimes,
    /// 送り出した数 (排出は受け取った数)
    pub count: u32,
    pub failures: u32,
    /// 工程: 1個あたりの実際の加工時間の平均 (秒)
    pub average_cycle: Option<f64>,
    /// 中のワーク数の時間平均と最大
    pub content_average: f64,
    pub content_max: usize,
    /// 排出: 生成から排出までの平均時間 (秒)
    pub lead_time: Option<f64>,
    pub energy_kwh: f64,
    pub air_m3: f64,
    /// 工程: 段取り替えの回数と時間 (秒)
    pub setups: u32,
    pub setup_seconds: f64,
}

impl ElementStats {
    /// 稼働と故障を合わせた割合。いちばん高い工程がボトルネック。
    pub fn busy_ratio(&self) -> f64 {
        self.times.ratio(State::Working) + self.times.ratio(State::Down)
    }
}

/// 集計結果
#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    /// どこまで回したか (秒)
    pub time: f64,
    /// 集計した時間 (立ち上がりを除く, 秒)
    pub measured: f64,
    /// 集計期間の排出数
    pub output: u32,
    pub throughput_per_hour: f64,
    /// ラインのサイクルタイム (集計時間 / 排出数, 秒)
    pub cycle_time: Option<f64>,
    /// 生成から排出までの平均時間 (秒)
    pub lead_time: Option<f64>,
    /// 仕掛数 (ライン内のワーク数) の時間平均と最大
    pub wip_average: f64,
    pub wip_max: usize,
    pub bottleneck: Option<ElementId>,
    pub energy_kwh: f64,
    pub air_m3: f64,
    pub energy_per_work_kwh: Option<f64>,
    pub elements: Vec<ElementStats>,
    /// 出勤した作業者 (欠勤の人は入らない)
    pub workers: Vec<WorkerStats>,
    /// 生産計画の注文ごとの結果 (計画の並び順)
    pub orders: Vec<OrderStats>,
    /// 集計期間の排出数 (品種ごと。品種の並び順で、最後に品種なし。0 の品種は入れない)
    pub product_output: Vec<(Option<ProductId>, u32)>,
    pub samples: Vec<Sample>,
}

impl Report {
    pub fn element(&self, id: ElementId) -> Option<&ElementStats> {
        self.elements.iter().find(|e| e.id == id)
    }

    /// 作業者の稼働率の平均。作業者がいなければ None。
    pub fn worker_utilization(&self) -> Option<f64> {
        (!self.workers.is_empty()).then(|| {
            self.workers
                .iter()
                .map(WorkerStats::utilization)
                .sum::<f64>()
                / self.workers.len() as f64
        })
    }

    /// 人が要る工程の「人待ち」の割合の平均。人が要る工程がなければ None。
    pub fn no_operator_ratio(&self, model: &FlowModel) -> Option<f64> {
        let ratios: Vec<f64> = self
            .elements
            .iter()
            .filter(|e| model.get(e.id).is_some_and(|m| m.labor.needs_operator()))
            .map(|e| e.times.ratio(State::NoOperator))
            .collect();
        (!ratios.is_empty()).then(|| ratios.iter().sum::<f64>() / ratios.len() as f64)
    }
}

/// 稼働 + 故障の割合がいちばん高い工程。どれも 0 なら None。
fn bottleneck(elements: &[ElementStats]) -> Option<ElementId> {
    elements
        .iter()
        .filter(|e| e.kind == super::super::model::KindTag::Process && e.busy_ratio() > 0.0)
        .max_by(|a, b| a.busy_ratio().total_cmp(&b.busy_ratio()))
        .map(|e| e.id)
}
