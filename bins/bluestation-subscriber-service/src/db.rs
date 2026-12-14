//! The SQLite database of the subscriber service: the subscriber provisioning, the
//! authentication keys K and the CCKs.
//!
//! The service is the only user of the database. It creates the database when it is missing,
//! from the `[bootstrap]` section of its config, reads everything into memory at startup and
//! writes every change through, together with the new revision, in one transaction.

use std::path::Path;

use rusqlite::{Connection, Transaction, params};
use tetra_crypto::random;
use tetra_netcom::protocols::netcom::convert::ToWire;
use tetra_netcom::protocols::netcom::subscriber_provisioning::{
    DefaultTgProfile, Ms, MsProfile, ProvisioningError, SubscriberProvisioning, SubscriberProvisioningChange,
    SubscriberProvisioningSnapshot, SubscriberProvisioningVersion, TgEncryption, TgProfile,
};
use tetra_netcom::protocols::netcom::subscriber_service::{CckInfo, CckRecord};
use tetra_netcom::protocols::netcom::tetra::AieAlg as WireAieAlg;

use crate::config::Bootstrap;

/// Version of the schema below, stored as the database's `user_version`
const SCHEMA_VERSION: i64 = 2;

const SCHEMA: &str = "
CREATE TABLE settings (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    generation INTEGER NOT NULL,
    revision INTEGER NOT NULL,
    unknown_ms_profile INTEGER REFERENCES ms_profile(id),
    default_tg_label TEXT,
    default_tg_aie_alg TEXT,
    default_tg_gck_n INTEGER,
    default_tg_etee INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE tg_profile (
    gssi INTEGER PRIMARY KEY,
    label TEXT NOT NULL,
    aie_alg TEXT,
    gck_n INTEGER,
    etee INTEGER NOT NULL,
    enabled INTEGER NOT NULL
);
CREATE TABLE ms_profile (
    id INTEGER PRIMARY KEY,
    label TEXT NOT NULL
);
CREATE TABLE ms_profile_range (
    ms_profile INTEGER NOT NULL REFERENCES ms_profile(id) ON DELETE CASCADE,
    first_gssi INTEGER NOT NULL,
    last_gssi INTEGER NOT NULL,
    PRIMARY KEY (ms_profile, first_gssi)
);
CREATE TABLE ms (
    issi INTEGER PRIMARY KEY,
    label TEXT,
    tei INTEGER,
    enabled INTEGER NOT NULL,
    aie_alg TEXT,
    key_k BLOB
);
CREATE TABLE ms_ms_profile (
    issi INTEGER NOT NULL REFERENCES ms(issi) ON DELETE CASCADE,
    ms_profile INTEGER NOT NULL REFERENCES ms_profile(id),
    PRIMARY KEY (issi, ms_profile)
);
CREATE TABLE cck (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    cck_id INTEGER NOT NULL,
    key BLOB NOT NULL,
    created_unix_ms INTEGER NOT NULL
);
";

/// Label of the MS profile created for unknown MSes from `[bootstrap]`
const BOOTSTRAP_MS_PROFILE: &str = "Default";

#[derive(Debug)]
pub enum DbError {
    Sqlite(rusqlite::Error),
    /// The database holds something the service can't use
    Invalid(String),
}

impl std::fmt::Display for DbError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DbError::Sqlite(e) => write!(f, "database error: {e}"),
            DbError::Invalid(e) => write!(f, "invalid database: {e}"),
        }
    }
}

impl std::error::Error for DbError {}

impl From<rusqlite::Error> for DbError {
    fn from(e: rusqlite::Error) -> Self {
        DbError::Sqlite(e)
    }
}

impl From<ProvisioningError> for DbError {
    fn from(e: ProvisioningError) -> Self {
        DbError::Invalid(e.to_string())
    }
}

/// One CCK with its key
#[derive(Clone)]
pub struct StoredCck {
    pub record: CckRecord,
    pub created_unix_ms: u64,
}

impl StoredCck {
    pub fn info(&self) -> CckInfo {
        CckInfo {
            cck_id: self.record.cck_id,
            created_unix_ms: self.created_unix_ms,
        }
    }
}

/// Everything the database holds
pub struct Contents {
    pub provisioning: SubscriberProvisioning,
    /// Authentication keys K by ISSI
    pub keys: Vec<(u32, [u8; 16])>,
    /// CCKs, oldest first
    pub ccks: Vec<StoredCck>,
}

/// Change to the authentication key K of an MS, made together with a provisioning change
#[derive(Clone, Copy)]
pub enum KeyChange {
    Keep,
    Set([u8; 16]),
    Wipe,
}

pub struct Db {
    conn: Connection,
}

impl Db {
    /// Opens the database at `path`, or creates it from `bootstrap` if there is no file.
    /// Returns whether it was created.
    pub fn open_or_create(path: &str, bootstrap: &Bootstrap) -> Result<(Self, bool), DbError> {
        let exists = Path::new(path).exists();
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "foreign_keys", true)?;
        let mut db = Self { conn };
        if !exists {
            db.create(bootstrap)?;
        }
        let version: i64 = db.conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version != SCHEMA_VERSION {
            return Err(DbError::Invalid(format!(
                "{path} has schema version {version}, this service uses version {SCHEMA_VERSION}"
            )));
        }
        Ok((db, !exists))
    }

    fn create(&mut self, bootstrap: &Bootstrap) -> Result<(), DbError> {
        let tx = self.conn.transaction()?;
        tx.execute_batch(SCHEMA)?;
        tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        let generation = u64::from_le_bytes(random::gen_cs_rand80()[..8].try_into().unwrap());
        tx.execute(
            "INSERT INTO settings (id, generation, revision) VALUES (1, ?1, 0)",
            params![generation as i64],
        )?;
        if let Some(groups) = &bootstrap.unknown_ms_groups {
            let profile = MsProfile {
                id: 1,
                label: BOOTSTRAP_MS_PROFILE.to_string(),
                groups: groups.ranges().to_vec(),
            };
            put_ms_profile(&tx, &profile)?;
            tx.execute("UPDATE settings SET unknown_ms_profile = 1", [])?;
        }
        if let Some(default) = &bootstrap.default_tg_profile {
            let profile = DefaultTgProfile {
                label: default.label.clone(),
                encryption: default.aie_alg.map(|alg| TgEncryption {
                    alg: alg.to_wire(),
                    gck_n: None,
                }),
                etee: default.etee,
            };
            set_default_tg_profile(&tx, Some(&profile))?;
        }
        let rand = random::gen_cs_rand80();
        insert_cck(&tx, u16::from_le_bytes([rand[0], rand[1]]), random::gen_cs_rand80())?;
        tx.commit()?;
        Ok(())
    }

    /// Reads everything into memory, checking it against the provisioning rules.
    pub fn load(&self) -> Result<Contents, DbError> {
        let (generation, revision, unknown_ms_profile, label, alg, gck_n, etee) = self.conn.query_row(
            "SELECT generation, revision, unknown_ms_profile, default_tg_label, default_tg_aie_alg, default_tg_gck_n, \
             default_tg_etee FROM settings WHERE id = 1",
            [],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, Option<u32>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, Option<u16>>(5)?,
                    row.get::<_, bool>(6)?,
                ))
            },
        )?;
        let default_tg_profile = match label {
            Some(label) => Some(DefaultTgProfile {
                label,
                encryption: encryption(alg, gck_n)?,
                etee,
            }),
            None => None,
        };

        let mut tg_profiles = Vec::new();
        let mut stmt = self
            .conn
            .prepare("SELECT gssi, label, aie_alg, gck_n, etee, enabled FROM tg_profile ORDER BY gssi")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            tg_profiles.push(TgProfile {
                gssi: row.get(0)?,
                label: row.get(1)?,
                encryption: encryption(row.get(2)?, row.get(3)?)?,
                etee: row.get(4)?,
                enabled: row.get(5)?,
            });
        }

        let mut ms_profiles: Vec<MsProfile> = Vec::new();
        let mut stmt = self.conn.prepare("SELECT id, label FROM ms_profile ORDER BY id")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            ms_profiles.push(MsProfile {
                id: row.get(0)?,
                label: row.get(1)?,
                groups: Vec::new(),
            });
        }
        let mut stmt = self
            .conn
            .prepare("SELECT ms_profile, first_gssi, last_gssi FROM ms_profile_range ORDER BY ms_profile, first_gssi")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let id: u32 = row.get(0)?;
            if let Some(profile) = ms_profiles.iter_mut().find(|p| p.id == id) {
                profile.groups.push((row.get(1)?, row.get(2)?));
            }
        }

        let mut mses: Vec<Ms> = Vec::new();
        let mut keys = Vec::new();
        let mut stmt = self
            .conn
            .prepare("SELECT issi, label, tei, enabled, key_k, aie_alg FROM ms ORDER BY issi")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let issi: u32 = row.get(0)?;
            let key: Option<Vec<u8>> = row.get(4)?;
            if let Some(key) = key {
                let key: [u8; 16] = key
                    .try_into()
                    .map_err(|_| DbError::Invalid(format!("MS {issi}: key K is not 16 bytes")))?;
                keys.push((issi, key));
            }
            mses.push(Ms {
                issi,
                label: row.get(1)?,
                tei: row.get::<_, Option<i64>>(2)?.map(|tei| tei as u64),
                enabled: row.get(3)?,
                has_key: keys.last().is_some_and(|(k, _)| *k == issi),
                profiles: Vec::new(),
                aie_alg: row
                    .get::<_, Option<String>>(5)?
                    .map(|name| alg_from_name(&name).ok_or_else(|| DbError::Invalid(format!("MS {issi}: unknown algorithm {name}"))))
                    .transpose()?,
            });
        }
        let mut stmt = self
            .conn
            .prepare("SELECT issi, ms_profile FROM ms_ms_profile ORDER BY issi, ms_profile")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let issi: u32 = row.get(0)?;
            if let Some(ms) = mses.iter_mut().find(|ms| ms.issi == issi) {
                ms.profiles.push(row.get(1)?);
            }
        }

        let provisioning = SubscriberProvisioning::from_snapshot(SubscriberProvisioningSnapshot {
            version: SubscriberProvisioningVersion {
                generation: generation as u64,
                revision: revision as u64,
            },
            unknown_ms_profile,
            default_tg_profile,
            tg_profiles,
            ms_profiles,
            mses,
        })?;
        Ok(Contents {
            provisioning,
            keys,
            ccks: self.ccks()?,
        })
    }

    fn ccks(&self) -> Result<Vec<StoredCck>, DbError> {
        let mut stmt = self.conn.prepare("SELECT cck_id, key, created_unix_ms FROM cck ORDER BY seq")?;
        let mut rows = stmt.query([])?;
        let mut ccks = Vec::new();
        while let Some(row) = rows.next()? {
            let cck_id: u16 = row.get(0)?;
            let key: Vec<u8> = row.get(1)?;
            let key: [u8; 10] = key
                .try_into()
                .map_err(|_| DbError::Invalid(format!("CCK {cck_id} is not 10 bytes")))?;
            ccks.push(StoredCck {
                record: CckRecord { cck_id, key },
                created_unix_ms: row.get::<_, i64>(2)? as u64,
            });
        }
        Ok(ccks)
    }

    /// Writes `change`, the change `key` to the key of the MS it concerns, and `revision`.
    pub fn commit(&mut self, change: &SubscriberProvisioningChange, key: KeyChange, revision: u64) -> Result<(), DbError> {
        let tx = self.conn.transaction()?;
        match change {
            SubscriberProvisioningChange::PutTgProfile(profile) => {
                let (alg, gck_n) = encryption_columns(profile.encryption.as_ref());
                tx.execute(
                    "INSERT OR REPLACE INTO tg_profile (gssi, label, aie_alg, gck_n, etee, enabled) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![profile.gssi, profile.label, alg, gck_n, profile.etee, profile.enabled],
                )?;
            }
            SubscriberProvisioningChange::DeleteTgProfile { gssi } => {
                tx.execute("DELETE FROM tg_profile WHERE gssi = ?1", params![gssi])?;
            }
            SubscriberProvisioningChange::PutMsProfile(profile) => put_ms_profile(&tx, profile)?,
            SubscriberProvisioningChange::DeleteMsProfile { id } => {
                tx.execute("DELETE FROM ms_profile WHERE id = ?1", params![id])?;
            }
            SubscriberProvisioningChange::PutMs(ms) => {
                tx.execute(
                    "INSERT INTO ms (issi, label, tei, enabled, aie_alg) VALUES (?1, ?2, ?3, ?4, ?5) \
                     ON CONFLICT(issi) DO UPDATE SET label = excluded.label, tei = excluded.tei, enabled = excluded.enabled, \
                     aie_alg = excluded.aie_alg",
                    params![
                        ms.issi,
                        ms.label,
                        ms.tei.map(|tei| tei as i64),
                        ms.enabled,
                        ms.aie_alg.map(alg_name)
                    ],
                )?;
                tx.execute("DELETE FROM ms_ms_profile WHERE issi = ?1", params![ms.issi])?;
                for profile in &ms.profiles {
                    tx.execute(
                        "INSERT INTO ms_ms_profile (issi, ms_profile) VALUES (?1, ?2)",
                        params![ms.issi, profile],
                    )?;
                }
                match key {
                    KeyChange::Keep => {}
                    KeyChange::Set(key) => {
                        tx.execute("UPDATE ms SET key_k = ?2 WHERE issi = ?1", params![ms.issi, key.as_slice()])?;
                    }
                    KeyChange::Wipe => {
                        tx.execute("UPDATE ms SET key_k = NULL WHERE issi = ?1", params![ms.issi])?;
                    }
                }
            }
            SubscriberProvisioningChange::DeleteMs { issi } => {
                tx.execute("DELETE FROM ms WHERE issi = ?1", params![issi])?;
            }
            SubscriberProvisioningChange::SetUnknownMsProfile { id } => {
                tx.execute("UPDATE settings SET unknown_ms_profile = ?1", params![id])?;
            }
            SubscriberProvisioningChange::SetDefaultTgProfile { profile } => set_default_tg_profile(&tx, profile.as_ref())?,
        }
        tx.execute("UPDATE settings SET revision = ?1", params![revision as i64])?;
        tx.commit()?;
        Ok(())
    }

    /// Adds a CCK with a random key and `cck_id`, and returns it.
    pub fn add_cck(&mut self, cck_id: u16) -> Result<StoredCck, DbError> {
        let tx = self.conn.transaction()?;
        let cck = insert_cck(&tx, cck_id, random::gen_cs_rand80())?;
        tx.commit()?;
        Ok(cck)
    }
}

fn insert_cck(tx: &Transaction, cck_id: u16, key: [u8; 10]) -> Result<StoredCck, DbError> {
    let created_unix_ms = tetra_netcom::client::system_state::unix_time_ms();
    tx.execute(
        "INSERT INTO cck (cck_id, key, created_unix_ms) VALUES (?1, ?2, ?3)",
        params![cck_id, key.as_slice(), created_unix_ms as i64],
    )?;
    Ok(StoredCck {
        record: CckRecord { cck_id, key },
        created_unix_ms,
    })
}

fn put_ms_profile(tx: &Transaction, profile: &MsProfile) -> Result<(), DbError> {
    tx.execute(
        "INSERT INTO ms_profile (id, label) VALUES (?1, ?2) ON CONFLICT(id) DO UPDATE SET label = excluded.label",
        params![profile.id, profile.label],
    )?;
    tx.execute("DELETE FROM ms_profile_range WHERE ms_profile = ?1", params![profile.id])?;
    for (first, last) in &profile.groups {
        tx.execute(
            "INSERT INTO ms_profile_range (ms_profile, first_gssi, last_gssi) VALUES (?1, ?2, ?3)",
            params![profile.id, first, last],
        )?;
    }
    Ok(())
}

fn set_default_tg_profile(tx: &Transaction, profile: Option<&DefaultTgProfile>) -> Result<(), DbError> {
    let (alg, gck_n) = encryption_columns(profile.and_then(|p| p.encryption.as_ref()));
    tx.execute(
        "UPDATE settings SET default_tg_label = ?1, default_tg_aie_alg = ?2, default_tg_gck_n = ?3, default_tg_etee = ?4",
        params![profile.map(|p| p.label.as_str()), alg, gck_n, profile.is_some_and(|p| p.etee)],
    )?;
    Ok(())
}

fn encryption_columns(encryption: Option<&TgEncryption>) -> (Option<&'static str>, Option<u16>) {
    match encryption {
        Some(e) => (Some(alg_name(e.alg)), e.gck_n),
        None => (None, None),
    }
}

fn encryption(alg: Option<String>, gck_n: Option<u16>) -> Result<Option<TgEncryption>, DbError> {
    let Some(alg) = alg else {
        return Ok(None);
    };
    let alg = alg_from_name(&alg).ok_or_else(|| DbError::Invalid(format!("unknown algorithm {alg}")))?;
    Ok(Some(TgEncryption { alg, gck_n }))
}

const ALGS: [(WireAieAlg, &str); 7] = [
    (WireAieAlg::Tea1, "TEA1"),
    (WireAieAlg::Tea2, "TEA2"),
    (WireAieAlg::Tea3, "TEA3"),
    (WireAieAlg::Tea4, "TEA4"),
    (WireAieAlg::Tea5, "TEA5"),
    (WireAieAlg::Tea6, "TEA6"),
    (WireAieAlg::Tea7, "TEA7"),
];

fn alg_name(alg: WireAieAlg) -> &'static str {
    ALGS.iter().find(|(a, _)| *a == alg).map(|(_, name)| *name).unwrap()
}

fn alg_from_name(name: &str) -> Option<WireAieAlg> {
    ALGS.iter().find(|(_, n)| *n == name).map(|(alg, _)| *alg)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::config::BootstrapTgProfile;
    use tetra_core::AieAlg;
    use tetra_core::ssiset::SsiSet;

    /// Path of a fresh database file in a new temporary directory, removed on drop
    pub(crate) struct TempDb(pub std::path::PathBuf);

    impl TempDb {
        pub(crate) fn new() -> Self {
            let dir = std::env::temp_dir().join(format!(
                "subscriber-db-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            std::fs::create_dir(&dir).unwrap();
            Self(dir.join("subscribers.sqlite"))
        }

        pub(crate) fn path(&self) -> &str {
            self.0.to_str().unwrap()
        }
    }

    impl Drop for TempDb {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(self.0.parent().unwrap());
        }
    }

    #[test]
    fn test_created_from_bootstrap_with_one_cck() {
        let tmp = TempDb::new();
        let bootstrap = Bootstrap {
            unknown_ms_groups: Some(SsiSet::from_ranges([(91, 91), (100, 199)])),
            default_tg_profile: Some(BootstrapTgProfile {
                label: "Default".into(),
                aie_alg: Some(AieAlg::Tea2),
                etee: true,
            }),
        };
        let (db, created) = Db::open_or_create(tmp.path(), &bootstrap).unwrap();
        assert!(created);
        let contents = db.load().unwrap();
        let p = &contents.provisioning;
        assert_eq!(p.version().revision, 0);
        assert_eq!(p.unknown_ms_profile(), Some(1));
        assert_eq!(p.ms_profile(1).unwrap().groups, vec![(91, 91), (100, 199)]);
        assert_eq!(p.default_tg_profile().unwrap().encryption.as_ref().unwrap().alg, WireAieAlg::Tea2);
        assert!(p.default_tg_profile().unwrap().etee);
        assert_eq!(contents.ccks.len(), 1);
        drop(db);

        // Opening it again ignores the bootstrap section
        let (db, created) = Db::open_or_create(tmp.path(), &Bootstrap::default()).unwrap();
        assert!(!created);
        let again = db.load().unwrap();
        assert_eq!(&again.provisioning, p);
        assert_eq!(again.ccks[0].record.key, contents.ccks[0].record.key);
    }

    #[test]
    fn test_changes_and_keys_persist() {
        let tmp = TempDb::new();
        let (mut db, _) = Db::open_or_create(tmp.path(), &Bootstrap::default()).unwrap();
        let mut p = db.load().unwrap().provisioning;
        let changes = [
            (
                SubscriberProvisioningChange::PutTgProfile(TgProfile {
                    gssi: 91,
                    label: "Ops".into(),
                    encryption: Some(TgEncryption {
                        alg: WireAieAlg::Tea3,
                        gck_n: Some(4),
                    }),
                    etee: true,
                    enabled: false,
                }),
                KeyChange::Keep,
            ),
            (
                SubscriberProvisioningChange::PutMsProfile(MsProfile {
                    id: 3,
                    label: "Field".into(),
                    groups: vec![(91, 91)],
                }),
                KeyChange::Keep,
            ),
            (
                SubscriberProvisioningChange::PutMs(Ms {
                    issi: 1001,
                    label: Some("Unit".into()),
                    tei: Some(u64::MAX),
                    enabled: true,
                    has_key: true,
                    profiles: vec![3],
                    aie_alg: Some(WireAieAlg::Tea2),
                }),
                KeyChange::Set([7; 16]),
            ),
            (SubscriberProvisioningChange::SetUnknownMsProfile { id: Some(3) }, KeyChange::Keep),
        ];
        for (change, key) in changes {
            db.commit(&change, key, p.version().revision + 1).unwrap();
            p.apply(change).unwrap();
        }
        let cck = db.add_cck(9).unwrap();
        drop(db);

        let (db, _) = Db::open_or_create(tmp.path(), &Bootstrap::default()).unwrap();
        let contents = db.load().unwrap();
        assert_eq!(contents.provisioning, p);
        assert_eq!(contents.keys, vec![(1001, [7; 16])]);
        assert_eq!(contents.ccks.last().unwrap().record.cck_id, cck.record.cck_id);

        let mut db = db;
        let wipe = SubscriberProvisioningChange::PutMs(Ms {
            has_key: false,
            ..p.ms(1001).unwrap().clone()
        });
        db.commit(&wipe, KeyChange::Wipe, p.version().revision + 1).unwrap();
        assert!(db.load().unwrap().keys.is_empty());
    }

    #[test]
    fn test_other_schema_version_is_refused() {
        let tmp = TempDb::new();
        let conn = Connection::open(tmp.path()).unwrap();
        conn.pragma_update(None, "user_version", 99).unwrap();
        drop(conn);
        assert!(matches!(
            Db::open_or_create(tmp.path(), &Bootstrap::default()),
            Err(DbError::Invalid(_))
        ));
    }
}
