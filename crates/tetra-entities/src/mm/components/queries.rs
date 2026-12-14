//! Queries MM sends to the subscriber service.
//!
//! MM allocates the handle of every query it sends and remembers which component sent it, so that
//! answers, which all arrive on MM's single response channel, reach that component. The netcom
//! broker answers every query exactly once, with a timeout error if no endpoint did so in time,
//! so every entry is eventually removed by its answer.

use std::collections::HashMap;

use tetra_netcom::protocols::netcom::{request::NetcomRequest, response::NetcomResponse};

use crate::netcom::entity::NetcomEntityLink;

/// Component that sent a query
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueryOwner {
    Auth,
    Provisioning,
}

pub struct MmQueries {
    link: NetcomEntityLink,
    next_handle: u32,
    pending: HashMap<u32, QueryOwner>,
}

impl MmQueries {
    pub fn new(link: NetcomEntityLink) -> Self {
        Self {
            link,
            next_handle: 0,
            pending: HashMap::new(),
        }
    }

    pub fn link(&self) -> &NetcomEntityLink {
        &self.link
    }

    /// Sends the query built for a newly allocated handle, and returns that handle.
    pub fn send(&mut self, owner: QueryOwner, build: impl FnOnce(u32) -> NetcomRequest) -> u32 {
        self.next_handle = self.next_handle.wrapping_add(1);
        let handle = self.next_handle;
        self.pending.insert(handle, owner);
        self.link.put_query(build(handle));
        handle
    }

    /// Next answer, with the component that sent the query. Answers to unknown queries are dropped.
    pub fn recv(&mut self) -> Option<(QueryOwner, NetcomResponse)> {
        while let Some(response) = self.link.try_recv_query_response() {
            match self.pending.remove(&response.get_handle()) {
                Some(owner) => return Some((owner, response)),
                None => tracing::warn!("dropping answer to unknown query: {:?}", response),
            }
        }
        None
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crossbeam_channel::{Receiver, Sender};
    use tetra_core::tetra_entities::TetraEntity;

    use crate::netcom::helpers;

    /// MM queries plus the broker side of its channels
    pub(crate) fn mm_queries() -> (MmQueries, Receiver<NetcomRequest>, Sender<NetcomResponse>) {
        let mut links = helpers::build_all_links();
        (
            MmQueries::new(links.endpoints.remove(&TetraEntity::Mm).unwrap()),
            links.query_receivers.remove(&TetraEntity::Mm).unwrap(),
            links.query_resp_senders.remove(&TetraEntity::Mm).unwrap(),
        )
    }

    fn ok(handle: u32) -> NetcomResponse {
        NetcomResponse::Ok { handle }
    }

    #[test]
    fn test_answers_reach_their_sender() {
        let (mut queries, query_rx, resp_tx) = mm_queries();
        let auth = queries.send(QueryOwner::Auth, |handle| NetcomRequest::AuthAuthorizeMs { handle, issi: 1 });
        let groups = queries.send(QueryOwner::Provisioning, |handle| NetcomRequest::GetSubscriberProvisioning {
            handle,
            known: None,
        });
        assert_ne!(auth, groups);
        assert_eq!(query_rx.try_recv().unwrap().get_handle(), auth);
        assert_eq!(query_rx.try_recv().unwrap().get_handle(), groups);

        resp_tx.send(ok(groups)).unwrap();
        resp_tx.send(ok(auth)).unwrap();
        assert_eq!(
            queries.recv().map(|(owner, r)| (owner, r.get_handle())),
            Some((QueryOwner::Provisioning, groups))
        );
        assert_eq!(
            queries.recv().map(|(owner, r)| (owner, r.get_handle())),
            Some((QueryOwner::Auth, auth))
        );
        assert!(queries.recv().is_none());
        assert!(queries.pending.is_empty());
    }

    #[test]
    fn test_unknown_and_duplicate_answers_are_dropped() {
        let (mut queries, _query_rx, resp_tx) = mm_queries();
        let handle = queries.send(QueryOwner::Auth, |handle| NetcomRequest::AuthAuthorizeMs { handle, issi: 1 });
        resp_tx.send(ok(handle + 100)).unwrap();
        resp_tx.send(ok(handle)).unwrap();
        resp_tx.send(ok(handle)).unwrap();
        assert_eq!(queries.recv().map(|(owner, _)| owner), Some(QueryOwner::Auth));
        assert!(queries.recv().is_none(), "duplicate answer");
    }
}
