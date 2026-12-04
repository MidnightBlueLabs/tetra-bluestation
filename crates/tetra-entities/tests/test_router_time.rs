mod common;

use std::{cell::RefCell, rc::Rc};

use tetra_config::bluestation_bs::{StackMode, StackState};
use tetra_core::{TdmaTime, tetra_entities::TetraEntity};
use tetra_entities::{MessageQueue, TetraEntityTrait};
use tetra_saps::{Sap, SapMsg, SapMsgInner, tmv::TmvConfigureReq};

use common::ComponentTest;

struct TickObserver {
    state: StackState,
    observations: Rc<RefCell<Vec<(&'static str, TdmaTime)>>>,
}

impl TetraEntityTrait for TickObserver {
    fn entity(&self) -> TetraEntity {
        TetraEntity::Mle
    }

    fn rx_prim(&mut self, _queue: &mut MessageQueue, _message: SapMsg) {
        self.observations.borrow_mut().push(("message", self.state.get_dl_time()));
    }

    fn tick_start(&mut self, _queue: &mut MessageQueue) {
        self.observations.borrow_mut().push(("start", self.state.get_dl_time()));
    }

    fn tick_end(&mut self, queue: &mut MessageQueue) {
        self.observations.borrow_mut().push(("end", self.state.get_dl_time()));
        queue.push_back(SapMsg {
            sap: Sap::TmvSap,
            src: self.entity(),
            dest: self.entity(),
            msg: SapMsgInner::TmvConfigureReq(TmvConfigureReq::default()),
        });
    }
}

#[test]
fn shared_time_advances_only_after_end_of_tick_messages() {
    // Cross a hyperframe boundary to exercise the router's TDMA increment.
    let start = TdmaTime { h: 2, m: 60, f: 18, t: 4 };
    let mut stack = ComponentTest::new(StackMode::Bs, Some(start));
    let observations = Rc::new(RefCell::new(Vec::new()));
    stack.register_entity(TickObserver {
        state: stack.state.clone(),
        observations: observations.clone(),
    });

    stack.run_stack(Some(2));
    let next = TdmaTime { h: 3, m: 1, f: 1, t: 1 };
    assert_eq!(
        *observations.borrow(),
        vec![
            ("start", start),
            ("end", start),
            ("message", start),
            ("start", next),
            ("end", next),
            ("message", next)
        ]
    );
    assert_eq!(stack.state.get_dl_time(), next.add_timeslots(1));

    // Both external state updates and the monitor-facing router setter update
    // the same clock observed by entities, with no separate router time.
    let reset = TdmaTime::default();
    stack.state.set_dl_time(reset);
    observations.borrow_mut().clear();
    stack.run_stack(Some(1));
    assert_eq!(*observations.borrow(), vec![("start", reset), ("end", reset), ("message", reset)]);
    assert_eq!(stack.state.get_dl_time(), reset.add_timeslots(1));

    stack.router.set_dl_time(start);
    assert_eq!(stack.state.with_global_state(|s| s.dl_time), start);
}
