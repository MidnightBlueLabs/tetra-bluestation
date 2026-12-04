//! Conversions between stack types and their wire forms in `tetra-netcom-wire`, which
//! cannot depend on the stack.

use tetra_netcom_wire::tetra as wire;

/// A stack value that has a wire form.
pub trait ToWire {
    type Wire;
    fn to_wire(&self) -> Self::Wire;
}

/// A stack value that can be built from its wire form.
pub trait FromWire<W>: Sized {
    fn from_wire(wire: &W) -> Self;
}

impl<T: ToWire> ToWire for Option<T> {
    type Wire = Option<T::Wire>;
    fn to_wire(&self) -> Self::Wire {
        self.as_ref().map(T::to_wire)
    }
}

impl<W, T: FromWire<W>> FromWire<Option<W>> for Option<T> {
    fn from_wire(wire: &Option<W>) -> Self {
        wire.as_ref().map(T::from_wire)
    }
}

impl ToWire for tetra_core::AieAlg {
    type Wire = wire::AieAlg;
    fn to_wire(&self) -> wire::AieAlg {
        use tetra_core::AieAlg::*;
        match self {
            Tea1 => wire::AieAlg::Tea1,
            Tea2 => wire::AieAlg::Tea2,
            Tea3 => wire::AieAlg::Tea3,
            Tea4 => wire::AieAlg::Tea4,
            Tea5 => wire::AieAlg::Tea5,
            Tea6 => wire::AieAlg::Tea6,
            Tea7 => wire::AieAlg::Tea7,
        }
    }
}

impl FromWire<wire::AieAlg> for tetra_core::AieAlg {
    fn from_wire(wire: &wire::AieAlg) -> Self {
        use tetra_core::AieAlg::*;
        match wire {
            wire::AieAlg::Tea1 => Tea1,
            wire::AieAlg::Tea2 => Tea2,
            wire::AieAlg::Tea3 => Tea3,
            wire::AieAlg::Tea4 => Tea4,
            wire::AieAlg::Tea5 => Tea5,
            wire::AieAlg::Tea6 => Tea6,
            wire::AieAlg::Tea7 => Tea7,
        }
    }
}

impl ToWire for tetra_core::TdmaTime {
    type Wire = wire::TdmaTime;
    fn to_wire(&self) -> wire::TdmaTime {
        wire::TdmaTime {
            t: self.t,
            f: self.f,
            m: self.m,
            h: self.h,
        }
    }
}

impl FromWire<wire::TdmaTime> for tetra_core::TdmaTime {
    fn from_wire(wire: &wire::TdmaTime) -> Self {
        tetra_core::TdmaTime {
            t: wire.t,
            f: wire.f,
            m: wire.m,
            h: wire.h,
        }
    }
}
