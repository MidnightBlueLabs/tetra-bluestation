//! [`CryptoState`]: the cell's security class and its current and next CCK.
//!
//! It starts in class 1 without a CCK. `bluestation-bs` applies the configured class and CCK at
//! startup; CCKs retrieved from the subscriber service replace the configured one.

use tetra_core::SecurityClass;
use tetra_core::TdmaTime;
use tetra_crypto::components::aie::keys::Cck;
use tetra_netcom::protocols::netcom::convert::FromWire;
use tetra_netcom::protocols::netcom::subscriber_service::CckRecord;

#[derive(Debug, PartialEq)]
pub enum CryptoStateErr {
    RequiredKeyNotSet { key: &'static str },
    NotImplemented { function: Option<&'static str> },
    IllegalInCurrentClass { class: SecurityClass },
}

#[derive(Debug)]
pub struct CryptoState {
    security_class: SecurityClass,
    // pub keystore2: Option<KeystoreClass2>,
    // pub keystore3: Option<KeystoreClass3>,
    /// The currently used cck. When operating in class3 mode; guaranteed to be present
    cck_current: Option<Cck>,
    /// The CCK that takes over from `cck_current`, with the time from which it is valid
    cck_next: Option<(Cck, TdmaTime)>,
    /// CCKs were retrieved from the subscriber service
    ccks_retrieved: bool,
}

impl Default for CryptoState {
    fn default() -> Self {
        Self {
            security_class: SecurityClass::Class1,
            // keystore2: None,
            // keystore3: None,
            cck_current: None,
            cck_next: None,
            ccks_retrieved: false,
        }
    }
}

impl CryptoState {
    pub fn get_security_class(&self) -> SecurityClass {
        self.security_class
    }
    pub fn is_class1(&self) -> bool {
        self.security_class == SecurityClass::Class1
    }
    pub fn is_class2(&self) -> bool {
        self.security_class == SecurityClass::Class2
    }
    pub fn is_class3(&self) -> bool {
        self.security_class == SecurityClass::Class3
    }

    pub fn class_switch(&mut self, new_class: SecurityClass) -> Result<(), CryptoStateErr> {
        match new_class {
            SecurityClass::Class1 => {
                self.security_class = SecurityClass::Class1;
                Ok(())
            }
            SecurityClass::Class2 => Err(CryptoStateErr::NotImplemented { function: Some("class2") }),
            SecurityClass::Class3 => {
                if self.cck_current.is_some() {
                    self.security_class = SecurityClass::Class3;
                    Ok(())
                } else {
                    Err(CryptoStateErr::RequiredKeyNotSet { key: "cck" })
                }
            }
        }
    }

    /// Sets the current cck. Can be done from any security class
    pub fn cck_set_current(&mut self, cck: Cck) {
        self.cck_current = Some(cck);
    }

    /// Clears the current CCK. Only possible outside of class3
    /// Returns true if cleared (also if no CCK was set)
    /// Returns false if we're in class3 and clear could not be performed
    pub fn cck_clear_current(&mut self) -> bool {
        if !self.is_class3() {
            self.cck_current = None;
            true
        } else {
            false
        }
    }

    /// Borrows the current CCK. Only returns a key when operating in class3 mode
    pub fn cck_current(&self) -> Option<&Cck> {
        if self.is_class3() { self.cck_current.as_ref() } else { None }
    }

    /// Clones the current CCK, guaranteed successful when operating in class3 mode
    pub fn cck_get_current(&self) -> Result<Cck, CryptoStateErr> {
        if self.is_class3() {
            let cck = self.cck_current.as_ref().unwrap().clone();
            Ok(cck)
        } else {
            Err(CryptoStateErr::IllegalInCurrentClass {
                class: self.security_class,
            })
        }
    }

    /// The CCK that takes over from the current one, with the time from which it is valid
    pub fn cck_next(&self) -> Option<&(Cck, TdmaTime)> {
        self.cck_next.as_ref()
    }

    /// CCKs were retrieved from the subscriber service
    pub fn ccks_retrieved(&self) -> bool {
        self.ccks_retrieved
    }

    /// Takes the current and next CCK at time `now` from the CCKs retrieved from the subscriber
    /// service. The current CCK is the one most recently valid (no `valid_from` means valid from
    /// the start) and replaces any CCK set before, e.g. from the config. The next CCK is the one
    /// that becomes valid first after `now`.
    pub fn set_retrieved_ccks(&mut self, ccks: &[CckRecord], now: TdmaTime) {
        let now = now.to_int();
        let valid_from = |c: &CckRecord| Option::<TdmaTime>::from_wire(&c.valid_from);
        let start = |c: &CckRecord| valid_from(c).map_or(i32::MIN, TdmaTime::to_int);
        let to_cck = |c: &CckRecord| Cck {
            cck_id: c.cck_id,
            key: c.key,
        };

        if let Some(current) = ccks.iter().filter(|c| start(c) <= now).max_by_key(|c| start(c)) {
            self.cck_current = Some(to_cck(current));
        }
        self.cck_next = ccks
            .iter()
            .filter_map(|c| valid_from(c).filter(|t| t.to_int() > now).map(|t| (to_cck(c), t)))
            .min_by_key(|(_, t)| t.to_int());
        self.ccks_retrieved = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tetra_netcom::protocols::netcom::convert::ToWire;

    fn record(cck_id: u16, valid_from: Option<TdmaTime>) -> CckRecord {
        CckRecord {
            cck_id,
            key: [cck_id as u8; 10],
            valid_from: valid_from.to_wire(),
        }
    }

    fn at(h: u16) -> TdmaTime {
        TdmaTime { h, m: 1, f: 1, t: 1 }
    }

    #[test]
    fn test_retrieved_ccks_select_current_and_next() {
        let mut cs = CryptoState::default();
        cs.cck_set_current(Cck { cck_id: 99, key: [0; 10] });
        let ccks = [
            record(3, Some(at(2000))),
            record(1, None),
            record(2, Some(at(10))),
            record(4, Some(at(1000))),
        ];

        cs.set_retrieved_ccks(&ccks, at(500));
        assert!(cs.ccks_retrieved());
        assert_eq!(cs.cck_current.as_ref().map(|c| c.cck_id), Some(2), "replaces the config CCK");
        assert_eq!(cs.cck_next().map(|(c, t)| (c.cck_id, t.h)), Some((4, 1000)));

        cs.set_retrieved_ccks(&ccks, TdmaTime::default());
        assert_eq!(cs.cck_current.as_ref().map(|c| c.cck_id), Some(1));
        assert_eq!(cs.cck_next().map(|(c, _)| c.cck_id), Some(2));

        cs.set_retrieved_ccks(&ccks, at(3000));
        assert_eq!(cs.cck_current.as_ref().map(|c| c.cck_id), Some(3));
        assert!(cs.cck_next().is_none());
    }

    #[test]
    fn test_config_cck_kept_when_none_retrieved_is_valid_yet() {
        let mut cs = CryptoState::default();
        cs.cck_set_current(Cck { cck_id: 99, key: [0; 10] });
        cs.set_retrieved_ccks(&[record(4, Some(at(1000)))], TdmaTime::default());
        assert_eq!(cs.cck_current.as_ref().map(|c| c.cck_id), Some(99));
        assert_eq!(cs.cck_next().map(|(c, _)| c.cck_id), Some(4));
        assert!(cs.class_switch(SecurityClass::Class3).is_ok());
    }
}
