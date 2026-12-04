//! The [`SapMsg`] envelope and [`SapMsgInner`], the list of all routable primitives.

use core::fmt::Display;

use crate::Sap;
use tetra_core::tetra_entities::TetraEntity;

use crate::control::call_signal::{BrewEvent, CmceEvent};
use crate::control::sds::CmceSdsData;
use crate::control::subscriber::MmSubscriberEvent;
use crate::tmd::TmdCircuitDataInd;
use crate::tmd::TmdCircuitDataReq;
use crate::tnmm::TnmmTestDemand;
use crate::tnmm::TnmmTestResponse;

use crate::lcmc::*;
use crate::lmm::*;
use crate::ltpd::*;
use crate::tla::*;
use crate::tlmb::*;
use crate::tlmc::*;
use crate::tma::*;
use crate::tmv::*;
use crate::tp::*;

/// Exhaustive list of SapMsgType structs for use in the SapMsg struct
/// See Clause 19.2.1 for an overview of all lower-layer SAPs
#[derive(Debug, Clone)]
pub enum SapMsgInner {
    // TODO FIXME and all that stuff
    // PhyControlUpdateNetinfo(PhyControlUpdateNetinfo),

    // LmacControlUpdateNetinfo(LmacControlUpdateNetinfo),
    /// TP-SAP (Contents not defined in standard)
    TpUnitdataInd(TpUnitdataInd),
    /// TP-SAP: one timeslot of blocks to transmit, see [`TpUnitdataReqSlot`].
    TpUnitdataReq(TpUnitdataReqSlot),

    // TMV-SAP
    /// TMV-UNITDATA request for one timeslot, see [`TmvUnitdataReqSlot`].
    TmvUnitdataReq(TmvUnitdataReqSlot),
    /// TMV-UNITDATA indication, see [`TmvUnitdataInd`].
    TmvUnitdataInd(TmvUnitdataInd),
    /// TMV-CONFIGURE request, see [`TmvConfigureReq`].
    TmvConfigureReq(TmvConfigureReq),
    /// TMV-CONFIGURE confirm, see [`TmvConfigureConf`].
    TmvConfigureConf(TmvConfigureConf),

    // TMA-SAP
    /// TMA-UNITDATA indication, see [`TmaUnitdataInd`].
    TmaUnitdataInd(TmaUnitdataInd),
    /// TMA-UNITDATA request, see [`TmaUnitdataReq`].
    TmaUnitdataReq(TmaUnitdataReq),
    /// TMA-REPORT indication, see [`TmaReportInd`].
    TmaReportInd(TmaReportInd),

    // TMB-SAP / TLB-SAP (merged to TLMB-SAP)
    /// TL-SYNC / TMB-SYNC indication, see [`TlmbSyncInd`].
    TlmbSyncInd(TlmbSyncInd),
    /// TL-SYSINFO / TMB-SYSINFO indication, see [`TlmbSysinfoInd`].
    TlmbSysinfoInd(TlmbSysinfoInd),

    // TMC-SAP
    /// TL-CONFIGURE / TMC-CONFIGURE request, see [`TlmcConfigureReq`].
    TlmcConfigureReq(TlmcConfigureReq),

    // TMD-SAP (Uplane traffic and signalling)
    /// Circuit mode traffic to transmit, see [`TmdCircuitDataReq`].
    TmdCircuitDataReq(TmdCircuitDataReq),
    /// Received circuit mode traffic, see [`TmdCircuitDataInd`].
    TmdCircuitDataInd(TmdCircuitDataInd),

    // TLB-SAP
    // TlmbSyncInd(TlmbSyncInd),
    // TlmbSysinfoInd(TlmbSysinfoInd),

    // TLA-SAP
    /// TL-DATA indication on the basic link, see [`TlaTlDataIndBl`].
    TlaTlDataIndBl(TlaTlDataIndBl),
    /// TL-DATA request on the basic link, see [`TlaTlDataReqBl`].
    TlaTlDataReqBl(TlaTlDataReqBl),
    /// TL-REPORT indication, see [`TlaTlReportInd`].
    TlaTlReportInd(TlaTlReportInd),
    /// TL-UNITDATA indication on the basic link, see [`TlaTlUnitdataIndBl`].
    TlaTlUnitdataIndBl(TlaTlUnitdataIndBl),
    /// TL-UNITDATA request on the basic link, see [`TlaTlUnitdataReqBl`].
    TlaTlUnitdataReqBl(TlaTlUnitdataReqBl),

    // LMM-SAP (MLE-MM)
    /// MLE-UNITDATA indication to MM, see [`LmmMleUnitdataInd`].
    LmmMleUnitdataInd(LmmMleUnitdataInd),
    /// MLE-UNITDATA request from MM, see [`LmmMleUnitdataReq`].
    LmmMleUnitdataReq(LmmMleUnitdataReq),
    /// Non-standard prim, to ask the MM to send a D-LOCATION UPDATE COMMAND
    LmmMleUnregisteredInd(LmmMleUnregisteredInd),

    // LCMC-SAP (MLE-CMCE)
    /// MLE-UNITDATA indication to CMCE, see [`LcmcMleUnitdataInd`].
    LcmcMleUnitdataInd(LcmcMleUnitdataInd),
    /// MLE-UNITDATA request from CMCE, see [`LcmcMleUnitdataReq`].
    LcmcMleUnitdataReq(LcmcMleUnitdataReq),

    // Brew -> CMCE call signalling
    /// Brew to CMCE call signalling, see [`BrewEvent`].
    BrewCallEvent(BrewEvent),

    // CMCE -> Brew call signalling
    /// CMCE to Brew call signalling, see [`CmceEvent`].
    CmceCallEvent(CmceEvent),

    // MM -> Brew/CMCE subscriber signalling
    /// MM to CMCE and Brew subscriber signalling, see [`MmSubscriberEvent`].
    MmSubscriberEvent(MmSubscriberEvent),

    // CMCE SDS <-> Brew SDS routing
    /// SDS between the CMCE and Brew, see [`CmceSdsData`].
    CmceSdsData(CmceSdsData),

    // LTPD-SAP (MLE-LTPD)
    /// MLE-UNITDATA indication to SNDCP, see [`LtpdMleUnitdataInd`].
    LtpdMleUnitdataInd(LtpdMleUnitdataInd),

    // TNMM-SAP (MM-User)
    /// Test placeholder, see [`TnmmTestDemand`].
    TnmmTestDemand(TnmmTestDemand),
    /// Test placeholder, see [`TnmmTestResponse`].
    TnmmTestResponse(TnmmTestResponse),
}

impl SapMsgInner {
    /// The name of the primitive, which is the name of its variant.
    pub fn name(&self) -> &'static str {
        match self {
            SapMsgInner::TpUnitdataInd(_) => "TpUnitdataInd",
            SapMsgInner::TpUnitdataReq(_) => "TpUnitdataReq",
            SapMsgInner::TmvUnitdataReq(_) => "TmvUnitdataReq",
            SapMsgInner::TmvUnitdataInd(_) => "TmvUnitdataInd",
            SapMsgInner::TmvConfigureReq(_) => "TmvConfigureReq",
            SapMsgInner::TmvConfigureConf(_) => "TmvConfigureConf",
            SapMsgInner::TmaUnitdataInd(_) => "TmaUnitdataInd",
            SapMsgInner::TmaUnitdataReq(_) => "TmaUnitdataReq",
            SapMsgInner::TmaReportInd(_) => "TmaReportInd",
            SapMsgInner::TlmbSyncInd(_) => "TlmbSyncInd",
            SapMsgInner::TlmbSysinfoInd(_) => "TlmbSysinfoInd",
            SapMsgInner::TlmcConfigureReq(_) => "TlmcConfigureReq",
            SapMsgInner::TmdCircuitDataReq(_) => "TmdCircuitDataReq",
            SapMsgInner::TmdCircuitDataInd(_) => "TmdCircuitDataInd",
            SapMsgInner::TlaTlDataIndBl(_) => "TlaTlDataIndBl",
            SapMsgInner::TlaTlDataReqBl(_) => "TlaTlDataReqBl",
            SapMsgInner::TlaTlReportInd(_) => "TlaTlReportInd",
            SapMsgInner::TlaTlUnitdataIndBl(_) => "TlaTlUnitdataIndBl",
            SapMsgInner::TlaTlUnitdataReqBl(_) => "TlaTlUnitdataReqBl",
            SapMsgInner::LmmMleUnitdataInd(_) => "LmmMleUnitdataInd",
            SapMsgInner::LmmMleUnitdataReq(_) => "LmmMleUnitdataReq",
            SapMsgInner::LmmMleUnregisteredInd(_) => "LmmMleUnregisteredInd",
            SapMsgInner::LcmcMleUnitdataInd(_) => "LcmcMleUnitdataInd",
            SapMsgInner::LcmcMleUnitdataReq(_) => "LcmcMleUnitdataReq",
            SapMsgInner::BrewCallEvent(_) => "BrewCallEvent",
            SapMsgInner::CmceCallEvent(_) => "CmceCallEvent",
            SapMsgInner::MmSubscriberEvent(_) => "MmSubscriberEvent",
            SapMsgInner::CmceSdsData(_) => "CmceSdsData",
            SapMsgInner::LtpdMleUnitdataInd(_) => "LtpdMleUnitdataInd",
            SapMsgInner::TnmmTestDemand(_) => "TnmmTestDemand",
            SapMsgInner::TnmmTestResponse(_) => "TnmmTestResponse",
        }
    }
}

/// Writes the primitive name, without its contents (see [`SapMsgInner::name`]).
impl Display for SapMsgInner {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.name())
    }
}

/// A primitive on its way from one entity to another. The router delivers it to the entity
/// named in [`dest`](Self::dest).
#[derive(Debug, Clone)]
pub struct SapMsg {
    /// SAP the primitive belongs to.
    pub sap: Sap,
    /// Sending entity.
    pub src: TetraEntity,
    /// Receiving entity.
    pub dest: TetraEntity,
    /// The primitive.
    pub msg: SapMsgInner,
}

impl SapMsg {
    /// Creates a message carrying `msg` on `sap` from `src` to `dest`.
    pub fn new(sap: Sap, src: TetraEntity, dest: TetraEntity, msg: SapMsgInner) -> Self {
        Self { sap, src, dest, msg }
    }

    /// Sending entity.
    pub fn get_source(&self) -> &TetraEntity {
        &self.src
    }
    /// Receiving entity.
    pub fn get_dest(&self) -> &TetraEntity {
        &self.dest
    }
    /// SAP the primitive belongs to.
    pub fn get_sap(&self) -> &Sap {
        &self.sap
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_writes_variant_name() {
        let msg = SapMsgInner::TnmmTestDemand(TnmmTestDemand { issi: 1 });
        assert_eq!(msg.to_string(), "TnmmTestDemand");
        let msg = SapMsgInner::TlmbSyncInd(TlmbSyncInd {
            endpoint_id: 0,
            tl_sdu: tetra_core::BitBuffer::new(0),
        });
        assert_eq!(msg.to_string(), "TlmbSyncInd");
    }
}
