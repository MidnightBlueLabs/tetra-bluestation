//! Stands in for MM, which a virtual cell does not run: its subscribers are registered from the
//! config at startup rather than over the air. Towards netcom it reports their state like MM in
//! a base station does, so endpoints see the cell's radios in the same way.

use tetra_config::bluestation_bs::StackState;
use tetra_core::tetra_entities::TetraEntity;
use tetra_entities::mm::components::client_state::MmClientMgr;
use tetra_entities::netcom::entity::NetcomEntityLink;
use tetra_entities::{MessageQueue, TetraEntityTrait};
use tetra_netcom::protocols::netcom::request::NetcomRequest;
use tetra_netcom::protocols::netcom::response::NetcomResponse;
use tetra_saps::SapMsg;

/// Answers `GetMsStates` from the subscriber store. The registrations do not change while the
/// stack runs, so there is no `MsState` telemetry to send.
pub struct VirtualMm {
    clients: MmClientMgr,
    control: Option<NetcomEntityLink>,
}

impl VirtualMm {
    pub fn new(state: StackState, control: Option<NetcomEntityLink>) -> Self {
        Self {
            clients: MmClientMgr::new(state, None),
            control,
        }
    }
}

impl TetraEntityTrait for VirtualMm {
    fn entity(&self) -> TetraEntity {
        TetraEntity::Mm
    }

    fn tick_start(&mut self, _queue: &mut MessageQueue) {
        let Some(control) = &self.control else {
            return;
        };
        while let Some(cmd) = control.try_recv() {
            match cmd {
                NetcomRequest::GetMsStates { handle } => {
                    let mses = self.clients.ms_infos();
                    control.put_response(NetcomResponse::MsStates { handle, mses });
                }
                // The broker routes no other request to MM
                other => tracing::warn!("virtual MM: ignoring unsupported request {:?}", other),
            }
        }
    }

    fn rx_prim(&mut self, _queue: &mut MessageQueue, message: SapMsg) {
        tracing::trace!(
            "no air interface, discarding {:?} -> {:?}",
            message.get_source(),
            message.get_dest()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tetra_entities::netcom::helpers;

    #[test]
    fn test_ms_states_are_the_registered_subscribers() {
        let mut links = helpers::build_all_links();
        let cmd_tx = links.cmd_senders.remove(&TetraEntity::Mm).unwrap();
        let resp_rx = links.cmd_resp_receivers.remove(&TetraEntity::Mm).unwrap();
        let link = links.endpoints.remove(&TetraEntity::Mm).unwrap();

        let state = StackState::new();
        state.with_subscribers(|s| {
            for issi in [1000102, 1000101] {
                s.register(issi, None, None);
            }
            s.group_attach(1000101, 92);
            s.group_attach(1000101, 91);
        });
        let mut mm = VirtualMm::new(state, Some(link));

        cmd_tx.send(NetcomRequest::GetMsStates { handle: 7 }).unwrap();
        mm.tick_start(&mut MessageQueue::new());

        let Ok(NetcomResponse::MsStates { handle: 7, mses }) = resp_rx.try_recv() else {
            panic!("expected MsStates");
        };
        let mses: Vec<(u32, Vec<u32>, bool)> = mses.into_iter().map(|ms| (ms.issi, ms.attached_groups, ms.authenticated)).collect();
        assert_eq!(mses, vec![(1000101, vec![91, 92], false), (1000102, vec![], false)]);
    }
}
