//! [`CryptoState`]: the cell's security class and its CCK.
//!
//! It starts in class 1 without a CCK. `bluestation-bs` sets the newest CCK of the subscriber
//! service and then applies the configured class.

use tetra_core::SecurityClass;
use tetra_crypto::components::aie::keys::Cck;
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
}

impl Default for CryptoState {
    fn default() -> Self {
        Self {
            security_class: SecurityClass::Class1,
            // keystore2: None,
            // keystore3: None,
            cck_current: None,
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

    /// Takes the newest of the CCKs retrieved from the subscriber service, which lists them
    /// oldest first, as the current CCK. Keeps the current one if `ccks` is empty.
    pub fn set_retrieved_ccks(&mut self, ccks: &[CckRecord]) {
        if let Some(newest) = ccks.last() {
            self.cck_current = Some(Cck {
                cck_id: newest.cck_id,
                key: newest.key,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(cck_id: u16) -> CckRecord {
        CckRecord {
            cck_id,
            key: [cck_id as u8; 10],
        }
    }

    #[test]
    fn test_newest_retrieved_cck_is_current() {
        let mut cs = CryptoState::default();
        assert_eq!(
            cs.class_switch(SecurityClass::Class3),
            Err(CryptoStateErr::RequiredKeyNotSet { key: "cck" })
        );
        cs.set_retrieved_ccks(&[]);
        assert!(cs.cck_current.is_none());
        cs.set_retrieved_ccks(&[record(65535), record(0)]);
        assert_eq!(
            cs.cck_current.as_ref().map(|c| c.cck_id),
            Some(0),
            "the last one, even after wrapping"
        );
        assert!(cs.class_switch(SecurityClass::Class3).is_ok());
    }
}
