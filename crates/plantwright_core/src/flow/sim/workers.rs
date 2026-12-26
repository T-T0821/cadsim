//! 作業者 (出勤・シフト・呼び出し・割り当て) と生産計画の投入

use super::*;

impl Simulation {
    // --- 作業者 --------------------------------------------------------------

    /// 出勤する作業者を並べ、シフトの切り替えを入れる
    pub(super) fn start_workers(&mut self) {
        let staffing = self.model.staffing.clone();
        let clock = staffing.start_clock;
        for w in staffing.workers.iter().filter(|w| !w.absent) {
            let shift = w.shift.and_then(|s| staffing.shift(s)).cloned();
            let on_duty = shift.as_ref().is_none_or(|s| s.on_duty_at(clock));
            let speed = self
                .model
                .elements
                .iter()
                .map(|e| w.speed_for(e.id))
                .collect();
            self.workers.push(WorkerRt {
                id: w.id,
                name: w.name.clone(),
                state: if on_duty {
                    WorkerState::Idle
                } else {
                    WorkerState::OffDuty
                },
                since: 0.0,
                times: WorkerTimes::default(),
                on_duty,
                at: None,
                shift,
                speed,
                primary: w.primary.and_then(|p| self.model.index_of(p)),
                home_line: w.primary.and_then(|p| self.model.get(p)?.line),
                tasks: 0,
                support_tasks: 0,
                walks: 0,
            });
        }
        for w in 0..self.workers.len() {
            self.schedule_shift_change(w);
        }
    }

    /// 注文を投入する生成に割り振る (数量 0 の注文は投入しない)
    pub(super) fn start_plan(&mut self) {
        for (k, order) in self.model.orders.iter().enumerate() {
            let Some(i) = self
                .model
                .order_source(order)
                .and_then(|id| self.model.index_of(id))
            else {
                continue;
            };
            let rt = &mut self.runtime[i];
            rt.planned = true;
            if order.quantity > 0 {
                rt.plan.push_back(k);
            }
        }
        for i in 0..self.runtime.len() {
            self.runtime[i].plan_left = self.runtime[i]
                .plan
                .front()
                .map_or(0, |&k| self.model.orders[k].quantity);
        }
    }

    /// 生成が次に投入する注文。注文が残っていなければ None。
    pub(super) fn next_planned(&mut self, i: usize) -> Option<usize> {
        let orders = &self.model.orders;
        let rt = &mut self.runtime[i];
        let k = *rt.plan.front()?;
        rt.plan_left = rt.plan_left.saturating_sub(1);
        if rt.plan_left == 0 {
            rt.plan.pop_front();
            rt.plan_left = rt.plan.front().map_or(0, |&n| orders[n].quantity);
        }
        self.order_released[k] += 1;
        Some(k)
    }

    fn clock(&self) -> f64 {
        self.model.staffing.start_clock + self.now
    }

    fn schedule_shift_change(&mut self, w: usize) {
        if let Some(shift) = &self.workers[w].shift {
            let after = shift.next_change_after(self.clock());
            self.schedule(self.now + after, w, EventKind::WorkerShift);
        }
    }

    fn set_worker_state(&mut self, w: usize, state: WorkerState) {
        let span = self.measured_span(self.workers[w].since);
        let wr = &mut self.workers[w];
        wr.times.0[wr.state.index()] += span;
        wr.state = state;
        wr.since = self.now;
    }

    /// シフト・休憩の切り替え。作業中・歩行中なら、その作業が終わったときに抜ける。
    pub(super) fn shift_change(&mut self, w: usize) {
        let clock = self.clock();
        let on_duty = self.workers[w]
            .shift
            .as_ref()
            .is_none_or(|s| s.on_duty_at(clock));
        self.workers[w].on_duty = on_duty;
        match (on_duty, self.workers[w].state) {
            (true, WorkerState::OffDuty) => {
                self.set_worker_state(w, WorkerState::Idle);
                self.find_work(w);
            }
            (false, WorkerState::Idle) => self.set_worker_state(w, WorkerState::OffDuty),
            _ => {}
        }
        self.schedule_shift_change(w);
    }

    /// 人待ちになった工程に作業者を呼ぶ。来られる人がいなければ人待ちのまま。
    pub(super) fn call_operator(&mut self, i: usize) {
        let rule = self.model.staffing.rule;
        let workers = &self.workers;
        let best = (0..workers.len())
            .filter(|&w| workers[w].state == WorkerState::Idle)
            .filter_map(|w| Some((w, workers[w].speed[i]?)))
            .max_by(|&(a, sa), &(b, sb)| {
                let (wa, wb) = (&workers[a], &workers[b]);
                let first = match rule {
                    AssignRule::Fastest => std::cmp::Ordering::Equal,
                    // 手待ちに入った時刻が早い人ほど優先
                    AssignRule::LongestIdle => wb.since.total_cmp(&wa.since),
                    AssignRule::Primary => (wa.primary == Some(i)).cmp(&(wb.primary == Some(i))),
                };
                first
                    .then(sa.total_cmp(&sb))
                    // 同じなら、今その工程にいる人 → 名簿の上の人
                    .then((wa.at == Some(i)).cmp(&(wb.at == Some(i))))
                    .then(b.cmp(&a))
            })
            .map(|(w, _)| w);
        if let Some(w) = best {
            self.assign(w, i);
        }
    }

    /// 手の空いた作業者に、いちばん長く人待ちしている工程を割り当てる
    fn find_work(&mut self, w: usize) {
        let waiting = |i: usize| {
            let rt = &self.runtime[i];
            rt.state == State::NoOperator
                && rt.operator.is_none()
                && self.workers[w].speed[i].is_some()
        };
        let own = self.workers[w]
            .primary
            .filter(|&p| self.model.staffing.rule == AssignRule::Primary && waiting(p));
        let target = own.or_else(|| {
            (0..self.runtime.len())
                .filter(|&i| waiting(i))
                .min_by(|&a, &b| self.runtime[a].since.total_cmp(&self.runtime[b].since))
        });
        if let Some(i) = target {
            self.assign(w, i);
        }
    }

    fn assign(&mut self, w: usize, i: usize) {
        self.runtime[i].operator = Some(w);
        let walk = self.model.staffing.walk_seconds;
        if self.workers[w].at == Some(i) || walk <= 0.0 {
            self.workers[w].at = Some(i);
            self.begin_task(i);
        } else {
            if self.measuring() {
                self.workers[w].walks += 1;
            }
            self.set_worker_state(w, WorkerState::Walking);
            self.schedule(self.now + walk, i, EventKind::WorkerArrive);
        }
    }

    /// 作業者が工程に着いたので加工を始める
    pub(super) fn begin_task(&mut self, i: usize) {
        let Some(w) = self.runtime[i].operator else {
            return;
        };
        let Some(duration) = self.runtime[i].pending.take() else {
            return;
        };
        let setup = std::mem::take(&mut self.runtime[i].pending_setup);
        let speed = self.workers[w].speed[i].unwrap_or(1.0);
        self.set_worker_state(w, WorkerState::Working);
        match self.model.elements[i].labor {
            Labor::Full => self.start_work(i, (setup + duration) / speed),
            Labor::Load { seconds } => {
                // 段取り替えと最初の `seconds` 秒が人の作業。人が速ければその分だけ短くなる。
                let hand = seconds.min(duration);
                let manual = (setup + hand) / speed;
                self.schedule(self.now + manual, i, EventKind::OperatorRelease);
                self.start_work(i, duration - hand + manual);
            }
            Labor::None => {
                self.start_work(i, setup + duration);
                self.release_operator(i);
            }
        }
    }

    /// 工程の作業者の手が空いた。次の人待ちへ行くか、勤務時間外なら抜ける。
    pub(super) fn release_operator(&mut self, i: usize) {
        let Some(w) = self.runtime[i].operator.take() else {
            return;
        };
        if self.measuring() {
            let line = self.model.elements[i].line;
            let wr = &mut self.workers[w];
            wr.tasks += 1;
            if wr.home_line.is_some() && line != wr.home_line {
                wr.support_tasks += 1;
            }
        }
        if self.workers[w].on_duty {
            self.set_worker_state(w, WorkerState::Idle);
            self.find_work(w);
        } else {
            self.set_worker_state(w, WorkerState::OffDuty);
        }
    }
}
