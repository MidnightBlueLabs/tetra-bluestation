//! Network-wide calls, for the call overview.
//!
//! Every base station reports only its own part of a call. A call that spans several base
//! stations is reported by each of them with the same kind and `callee`: the GSSI of a group
//! call, the called ISSI of an individual call. Calls with the same (kind, callee) are taken to
//! be one network call. Brew session UUIDs cannot link them, as the network core gives every
//! base station its own session.

use std::collections::BTreeMap;

use serde::Serialize;
use tetra_netcom::protocols::netcom::telemetry::{CallInfo, CallKind, CallPhase};
use tetra_netcom::protocols::netcom::tetra::AieAlg;

use crate::core::identity::NodeKey;
use crate::core::registry::{Freshness, Network};
use crate::core::state::{AspectKind, KindState, MsMap};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NodeRef {
    pub key: NodeKey,
    pub label: String,
}

/// One base station's part of a call.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CallLeg {
    pub node: NodeRef,
    pub freshness: Freshness,
    pub call: CallInfo,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Party {
    pub issi: u32,
    /// Base station the party is on; None if no base station in the call has it registered
    pub node: Option<NodeRef>,
}

/// The radios attached to the group on one base station in the call.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Listeners {
    pub node: NodeRef,
    pub issis: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Parties {
    Individual {
        initiator: Party,
        peer: Party,
    },
    Group {
        /// None in hangtime
        speaker: Option<Party>,
        /// Every base station in the call, without the speaker
        listeners: Vec<Listeners>,
    },
}

/// Whether the base stations in a call agree on a crypto setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Agreement {
    On,
    Off,
    Mixed,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NetworkCall {
    pub kind: CallKind,
    /// GSSI of a group call, called ISSI of an individual call
    pub ssi: u32,
    /// The most active phase of any leg
    pub phase: CallPhase,
    /// Earliest start of any leg, 0 if none reported one
    pub started_unix_ms: u64,
    pub aie: Agreement,
    /// Air interface encryption algorithm, if every leg uses the same one
    pub aie_alg: Option<AieAlg>,
    pub e2ee: Agreement,
    /// Live only if the call data of every leg is live
    pub freshness: Freshness,
    pub parties: Parties,
    pub legs: Vec<CallLeg>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CallOverview {
    pub seq: u64,
    pub calls: Vec<NetworkCall>,
}

/// One base station's calls and radios, as input to [`join`].
pub struct Station<'a> {
    pub node: NodeRef,
    pub freshness: Freshness,
    pub calls: Vec<CallInfo>,
    pub mses: &'a MsMap,
}

pub fn compute(net: &Network, now_ms: u64) -> Vec<NetworkCall> {
    let stations: Vec<Station> = net
        .nodes
        .values()
        .filter_map(|n| {
            let KindState::BaseStation(bs) = &n.state.kind else {
                return None;
            };
            Some(Station {
                node: NodeRef {
                    key: n.key.clone(),
                    label: n.label.clone(),
                },
                freshness: n.freshness(AspectKind::Calls, now_ms),
                calls: bs.calls.calls(),
                mses: &bs.mses,
            })
        })
        .collect();
    join(&stations)
}

type Leg<'a> = (&'a Station<'a>, &'a CallInfo);

/// Group the stations' calls into network calls, oldest first.
pub fn join<'a>(stations: &'a [Station<'a>]) -> Vec<NetworkCall> {
    let mut grouped: BTreeMap<(bool, u32), Vec<Leg<'a>>> = BTreeMap::new();
    for station in stations {
        for call in &station.calls {
            let is_group = call.kind == CallKind::Group;
            grouped.entry((is_group, call.callee)).or_default().push((station, call));
        }
    }
    let mut calls: Vec<NetworkCall> = grouped.into_values().map(|legs| build(&legs)).collect();
    calls.sort_by_key(|c| (c.started_unix_ms, c.kind == CallKind::Individual, c.ssi));
    calls
}

fn build(legs: &[Leg]) -> NetworkCall {
    let kind = legs[0].1.kind;
    let ssi = legs[0].1.callee;
    let (aie, aie_alg) = match agreement(legs.iter().map(|(_, c)| c.aie)) {
        Some(Some(alg)) => (Agreement::On, Some(alg)),
        Some(None) => (Agreement::Off, None),
        None => (Agreement::Mixed, None),
    };
    let e2ee = match agreement(legs.iter().map(|(_, c)| c.e2ee)) {
        Some(true) => Agreement::On,
        Some(false) => Agreement::Off,
        None => Agreement::Mixed,
    };
    let freshness = if legs.iter().all(|(s, _)| s.freshness == Freshness::Live) {
        Freshness::Live
    } else {
        Freshness::Stale
    };
    NetworkCall {
        kind,
        ssi,
        phase: combined_phase(legs),
        started_unix_ms: legs.iter().map(|(_, c)| c.started_unix_ms).filter(|&t| t > 0).min().unwrap_or(0),
        aie,
        aie_alg,
        e2ee,
        freshness,
        parties: match kind {
            CallKind::Group => group_parties(ssi, legs),
            CallKind::Individual => individual_parties(ssi, legs),
        },
        legs: legs
            .iter()
            .map(|(s, c)| CallLeg {
                node: s.node.clone(),
                freshness: s.freshness,
                call: (*c).clone(),
            })
            .collect(),
    }
}

/// The common value, or None if the values differ.
fn agreement<T: PartialEq>(mut values: impl Iterator<Item = T>) -> Option<T> {
    let first = values.next()?;
    values.all(|v| v == first).then_some(first)
}

fn combined_phase(legs: &[Leg]) -> CallPhase {
    let rank = |p: &CallPhase| match p {
        CallPhase::Tx => 3,
        CallPhase::Hangtime => 2,
        CallPhase::Alerting { .. } => 1,
        CallPhase::Releasing => 0,
    };
    let phase = legs.iter().map(|(_, c)| c.phase).max_by_key(rank).expect("a call has legs");
    match phase {
        CallPhase::Alerting { .. } => CallPhase::Alerting {
            has_alerted: legs
                .iter()
                .any(|(_, c)| matches!(c.phase, CallPhase::Alerting { has_alerted: true })),
        },
        other => other,
    }
}

/// Live legs first, so stale data only decides when nothing current does.
fn by_freshness<'a>(legs: &'a [Leg<'a>]) -> impl Iterator<Item = &'a Leg<'a>> {
    let live = legs.iter().filter(|(s, _)| s.freshness == Freshness::Live);
    live.chain(legs.iter().filter(|(s, _)| s.freshness != Freshness::Live))
}

/// The base station in the call that has the ISSI registered.
fn registered_at(legs: &[Leg], issi: u32) -> Option<NodeRef> {
    by_freshness(legs).find(|(s, _)| s.mses.contains(issi)).map(|(s, _)| s.node.clone())
}

fn individual_parties(called: u32, legs: &[Leg]) -> Parties {
    let origin = by_freshness(legs).find(|(_, c)| c.local_origin);
    let calling = origin
        .map(|(_, c)| c.caller)
        .or_else(|| by_freshness(legs).map(|(_, c)| c.caller).find(|&issi| issi != 0))
        .unwrap_or(0);
    let terminating = by_freshness(legs).find(|(_, c)| c.mobile_terminated);
    Parties::Individual {
        initiator: Party {
            issi: calling,
            node: origin.map(|(s, _)| s.node.clone()).or_else(|| registered_at(legs, calling)),
        },
        // A call between two radios of one base station has no terminating leg.
        peer: Party {
            issi: called,
            node: terminating.map(|(s, _)| s.node.clone()).or_else(|| registered_at(legs, called)),
        },
    }
}

fn group_parties(gssi: u32, legs: &[Leg]) -> Parties {
    // Every base station in the call reports the speaker as holding the floor, so the
    // speaker's own base station is the one it is registered at.
    let speaker = by_freshness(legs).find_map(|(_, c)| c.floor).map(|issi| Party {
        issi,
        node: registered_at(legs, issi).or_else(|| {
            legs.iter()
                .find(|(_, c)| c.local_origin && c.caller == issi)
                .map(|(s, _)| s.node.clone())
        }),
    });
    let speaker_issi = speaker.as_ref().map(|p| p.issi);
    Parties::Group {
        speaker,
        listeners: legs
            .iter()
            .map(|(s, _)| Listeners {
                node: s.node.clone(),
                issis: s.mses.attached_to(gssi).into_iter().filter(|&i| Some(i) != speaker_issi).collect(),
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tetra_netcom::protocols::netcom::telemetry::MsInfo;

    const GSSI: u32 = 9000;

    fn call(kind: CallKind, caller: u32, callee: u32) -> CallInfo {
        CallInfo {
            call_id: 1,
            kind,
            phase: CallPhase::Tx,
            caller,
            callee,
            floor: None,
            local_origin: false,
            mobile_terminated: false,
            duplex: false,
            hook_on_off: false,
            dl_slots: vec![2],
            ul_slots: vec![2],
            aie: None,
            e2ee: false,
            started_unix_ms: 1000,
        }
    }

    fn group(caller: u32, floor: Option<u32>, local_origin: bool) -> CallInfo {
        CallInfo {
            floor,
            local_origin,
            ..call(CallKind::Group, caller, GSSI)
        }
    }

    fn mses(list: &[(u32, &[u32])]) -> MsMap {
        let mut map = MsMap::default();
        let infos: Vec<MsInfo> = list
            .iter()
            .map(|(issi, groups)| MsInfo {
                issi: *issi,
                authenticated: false,
                cipher: None,
                attached_groups: groups.to_vec(),
                registered_unix_ms: 0,
            })
            .collect();
        map.replace(&infos);
        map
    }

    fn station<'a>(key: &str, calls: Vec<CallInfo>, mses: &'a MsMap) -> Station<'a> {
        Station {
            node: node(key),
            freshness: Freshness::Live,
            calls,
            mses,
        }
    }

    fn node(key: &str) -> NodeRef {
        NodeRef {
            key: key.to_string(),
            label: format!("label-{key}"),
        }
    }

    fn party(issi: u32, key: Option<&str>) -> Party {
        Party { issi, node: key.map(node) }
    }

    #[test]
    fn group_call_over_three_base_stations() {
        let (a, b, c) = (
            mses(&[(100, &[GSSI]), (101, &[GSSI]), (102, &[])]),
            mses(&[(200, &[GSSI, 1])]),
            mses(&[(300, &[1])]),
        );
        // The call was opened on A, but the floor has passed to 200 on B.
        let stations = [
            station("a", vec![group(100, Some(200), true)], &a),
            station("b", vec![group(0, Some(200), false)], &b),
            station("c", vec![group(0, Some(200), false)], &c),
        ];
        let calls = join(&stations);
        assert_eq!(calls.len(), 1);
        assert_eq!((calls[0].kind, calls[0].ssi, calls[0].legs.len()), (CallKind::Group, GSSI, 3));
        let Parties::Group { speaker, listeners } = &calls[0].parties else {
            panic!("expected group parties");
        };
        assert_eq!(speaker, &Some(party(200, Some("b"))));
        let listeners: Vec<(&str, &[u32])> = listeners.iter().map(|l| (l.node.key.as_str(), l.issis.as_slice())).collect();
        assert_eq!(listeners, [("a", &[100, 101][..]), ("b", &[][..]), ("c", &[][..])]);
    }

    #[test]
    fn group_call_in_hangtime_has_no_speaker() {
        let a = mses(&[(100, &[GSSI])]);
        let mut hang = group(100, None, true);
        hang.phase = CallPhase::Hangtime;
        let stations = [station("a", vec![hang], &a)];
        let calls = join(&stations);
        assert_eq!(calls[0].phase, CallPhase::Hangtime);
        assert!(matches!(&calls[0].parties, Parties::Group { speaker: None, listeners } if listeners[0].issis == [100]));
    }

    #[test]
    fn individual_call_across_two_base_stations() {
        let (a, b) = (mses(&[(100, &[])]), mses(&[(200, &[])]));
        let origin = CallInfo {
            local_origin: true,
            phase: CallPhase::Alerting { has_alerted: false },
            ..call(CallKind::Individual, 100, 200)
        };
        let terminating = CallInfo {
            mobile_terminated: true,
            phase: CallPhase::Alerting { has_alerted: true },
            started_unix_ms: 1200,
            ..call(CallKind::Individual, 100, 200)
        };
        let stations = [station("a", vec![origin], &a), station("b", vec![terminating], &b)];
        let calls = join(&stations);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].phase, CallPhase::Alerting { has_alerted: true });
        assert_eq!(calls[0].started_unix_ms, 1000);
        assert_eq!(
            calls[0].parties,
            Parties::Individual {
                initiator: party(100, Some("a")),
                peer: party(200, Some("b")),
            }
        );
    }

    #[test]
    fn individual_call_on_one_base_station_and_to_outside() {
        let a = mses(&[(100, &[]), (101, &[]), (102, &[])]);
        let local = CallInfo {
            local_origin: true,
            ..call(CallKind::Individual, 100, 101)
        };
        let outside = CallInfo {
            local_origin: true,
            started_unix_ms: 2000,
            ..call(CallKind::Individual, 102, 555)
        };
        let stations = [station("a", vec![local, outside], &a)];
        let calls = join(&stations);
        assert_eq!(calls.len(), 2, "different called ISSIs are different calls");
        assert_eq!(
            calls[0].parties,
            Parties::Individual {
                initiator: party(100, Some("a")),
                peer: party(101, Some("a")),
            }
        );
        assert_eq!(
            calls[1].parties,
            Parties::Individual {
                initiator: party(102, Some("a")),
                peer: party(555, None),
            }
        );
    }

    #[test]
    fn concurrent_group_calls_stay_apart() {
        let a = mses(&[]);
        let other = CallInfo {
            callee: GSSI + 1,
            ..group(100, Some(100), true)
        };
        let stations = [station("a", vec![group(101, Some(101), true), other], &a)];
        let ssis: Vec<u32> = join(&stations).iter().map(|c| c.ssi).collect();
        assert_eq!(ssis, [GSSI, GSSI + 1]);
    }

    #[test]
    fn crypto_must_agree_across_base_stations() {
        let empty = mses(&[]);
        let crypto = |aie, e2ee| CallInfo {
            aie,
            e2ee,
            ..group(0, None, false)
        };
        let joined = |a: CallInfo, b: CallInfo| {
            let stations = [station("a", vec![a], &empty), station("b", vec![b], &empty)];
            let c = join(&stations).remove(0);
            (c.aie, c.aie_alg, c.e2ee)
        };
        assert_eq!(
            joined(crypto(Some(AieAlg::Tea2), true), crypto(Some(AieAlg::Tea2), true)),
            (Agreement::On, Some(AieAlg::Tea2), Agreement::On)
        );
        assert_eq!(
            joined(crypto(None, false), crypto(None, false)),
            (Agreement::Off, None, Agreement::Off)
        );
        assert_eq!(
            joined(crypto(Some(AieAlg::Tea2), false), crypto(None, true)),
            (Agreement::Mixed, None, Agreement::Mixed)
        );
        assert_eq!(
            joined(crypto(Some(AieAlg::Tea1), false), crypto(Some(AieAlg::Tea2), false)).0,
            Agreement::Mixed,
            "different algorithms disagree"
        );
    }

    #[test]
    fn a_stale_leg_makes_the_call_stale_and_live_data_decides() {
        // 200 still shows as registered on the stale base station, but is now on B.
        let (a, b) = (mses(&[(200, &[GSSI])]), mses(&[(200, &[GSSI])]));
        let mut stale = station("a", vec![group(0, Some(200), false)], &a);
        stale.freshness = Freshness::Stale;
        let stations = [stale, station("b", vec![group(200, Some(200), true)], &b)];
        let calls = join(&stations);
        assert_eq!(calls[0].freshness, Freshness::Stale);
        assert_eq!(calls[0].legs[0].freshness, Freshness::Stale);
        assert!(matches!(&calls[0].parties, Parties::Group { speaker: Some(p), .. } if p.node == Some(node("b"))));
    }
}
