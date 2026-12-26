//! ワークを下流へ動かす (取り出し・受け入れ・状態の更新)

use super::*;

impl Simulation {
    /// 送り出せるワークを、動かなくなるまで下流へ動かす
    pub(super) fn settle(&mut self) {
        loop {
            let mut moved = self.place_deliveries();
            for i in 0..self.runtime.len() {
                if !self.has_outgoing(i) || self.is_external(i) {
                    continue;
                }
                let product = self.outgoing_product(i);
                let Some(target) = self.next[i].iter().copied().find(|&t| {
                    self.can_accept(t) && self.model.elements[t].accepts_product(product)
                }) else {
                    continue;
                };
                let work = self.take(i);
                self.accept(target, work);
                if self.link.is_some() {
                    self.log(FlowEvent::Moved {
                        time: self.now,
                        from: self.model.elements[i].id,
                        to: self.model.elements[target].id,
                        carried: false,
                    });
                }
                moved = true;
            }
            if !moved {
                break;
            }
        }
        self.request_carriers();
    }

    /// 送り出すワークの品種
    fn outgoing_product(&self, i: usize) -> Option<ProductId> {
        let rt = &self.runtime[i];
        let work = match self.model.elements[i].kind {
            ElementKind::Source { .. } | ElementKind::Process { .. } => rt.slot,
            ElementKind::Buffer { .. } | ElementKind::Transport { .. } => rt.queue.front().copied(),
            ElementKind::Sink => None,
        };
        work.and_then(|w| w.product)
    }

    fn has_outgoing(&self, i: usize) -> bool {
        let rt = &self.runtime[i];
        match self.model.elements[i].kind {
            ElementKind::Source { .. } => rt.slot.is_some(),
            ElementKind::Process { .. } => rt.done,
            ElementKind::Buffer { .. } => !rt.queue.is_empty(),
            ElementKind::Transport { .. } => rt.ready.front().is_some_and(|&t| t <= self.now),
            ElementKind::Sink => false,
        }
    }

    /// 搬送の状態: 空なら待ち、先頭が届いていて送れなければ詰まり、それ以外は運搬中 (稼働)
    pub(super) fn update_transport_state(&mut self, i: usize) {
        let state = match self.runtime[i].ready.front() {
            None => State::Waiting,
            Some(&t) if t <= self.now => State::Blocked,
            Some(_) => State::Working,
        };
        if self.runtime[i].state != state {
            self.set_state(i, state);
        }
    }

    pub(super) fn can_accept(&self, i: usize) -> bool {
        let rt = &self.runtime[i];
        match self.model.elements[i].kind {
            ElementKind::Source { .. } => false,
            ElementKind::Process { .. } => rt.slot.is_none(),
            ElementKind::Buffer { capacity } | ElementKind::Transport { capacity, .. } => {
                rt.queue.len() < capacity as usize
            }
            ElementKind::Sink => true,
        }
    }

    pub(super) fn take(&mut self, i: usize) -> Work {
        let measuring = self.measuring();
        self.track_content(i);
        let kind = self.model.elements[i].kind.clone();
        let rt = &mut self.runtime[i];
        if measuring {
            rt.count += 1;
        }
        match kind {
            ElementKind::Source {
                interval,
                spread,
                limit,
            } => {
                let work = rt.slot.take().expect("source holds a work");
                let more =
                    limit.is_none_or(|l| rt.created < l) && (!rt.planned || !rt.plan.is_empty());
                self.set_state(i, State::Waiting);
                // ワークがラインに入った
                self.change_wip(1);
                if more {
                    let wait = self.rng.around(interval, spread);
                    self.schedule(self.now + wait, i, EventKind::Arrival);
                }
                work
            }
            ElementKind::Process { .. } => {
                rt.done = false;
                let work = rt.slot.take().expect("process holds a work");
                self.set_state(i, State::Waiting);
                work
            }
            ElementKind::Buffer { .. } => {
                let work = rt.queue.pop_front().expect("buffer is not empty");
                if rt.queue.is_empty() {
                    self.set_state(i, State::Waiting);
                }
                work
            }
            ElementKind::Transport { .. } => {
                let work = rt.queue.pop_front().expect("transport carries a work");
                rt.ready.pop_front();
                self.update_transport_state(i);
                work
            }
            ElementKind::Sink => unreachable!("sink never sends"),
        }
    }

    pub(super) fn accept(&mut self, i: usize, work: Work) {
        self.track_content(i);
        let measuring = self.measuring();
        match self.model.elements[i].kind.clone() {
            ElementKind::Process {
                cycle_time, spread, ..
            } => {
                let e = &self.model.elements[i];
                let base = e.cycle_for(work.product, cycle_time);
                let rt = &mut self.runtime[i];
                // 品種が変わったら段取り替え (最初の1個はしない)
                let setup = if e.setup_time > 0.0
                    && rt.last_product.is_some_and(|last| last != work.product)
                {
                    e.setup_time
                } else {
                    0.0
                };
                rt.last_product = Some(work.product);
                if setup > 0.0 && measuring {
                    rt.setups += 1;
                    rt.setup_seconds += setup;
                }
                rt.slot = Some(work);
                let duration = self.rng.around(base, spread);
                if self.model.elements[i].labor.needs_operator() {
                    self.runtime[i].pending = Some(duration);
                    self.runtime[i].pending_setup = setup;
                    self.set_state(i, State::NoOperator);
                    self.call_operator(i);
                } else {
                    self.start_work(i, setup + duration);
                }
            }
            ElementKind::Buffer { .. } => {
                self.runtime[i].queue.push_back(work);
                self.set_state(i, State::Working);
            }
            ElementKind::Transport { travel_time, .. } => {
                let at = self.now + travel_time;
                self.runtime[i].queue.push_back(work);
                self.runtime[i].ready.push_back(at);
                self.schedule(at, i, EventKind::TransportArrive);
                self.update_transport_state(i);
            }
            ElementKind::Sink => {
                self.output_total += 1;
                self.change_wip(-1);
                if let Some(k) = work.order {
                    self.order_done[k] += 1;
                    if self.order_done[k] == self.model.orders[k].quantity {
                        self.order_finished[k] = Some(self.now);
                    }
                }
                if measuring {
                    match self
                        .product_output
                        .iter_mut()
                        .find(|(p, _)| *p == work.product)
                    {
                        Some((_, n)) => *n += 1,
                        None => self.product_output.push((work.product, 1)),
                    }
                    let rt = &mut self.runtime[i];
                    rt.count += 1;
                    rt.lead_sum += self.now - work.created;
                }
            }
            ElementKind::Source { .. } => unreachable!("source never receives"),
        }
        let rt = &mut self.runtime[i];
        rt.content_max = rt.content_max.max(rt.content());
    }
}
