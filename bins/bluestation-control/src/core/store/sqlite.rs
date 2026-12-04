//! SQLite implementation of [`Store`]: one writer thread that batches writes into
//! transactions, and a separate connection for reads (WAL mode lets both run concurrently).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, TrySendError, bounded};
use rusqlite::types::Value;
use rusqlite::{Connection, OptionalExtension, Transaction, params, params_from_iter};
use tetra_core::TdmaTime;
use tetra_netcom::protocols::netcom::NETCOM_SUBPROTOCOL;
use tetra_netcom::protocols::netcom::convert::FromWire;
use tetra_netcom::protocols::netcom::node::NodeType;
use tetra_netcom::protocols::netcom::telemetry::EndpointKind;
use tracing::{error, warn};

use super::{
    COMMAND_CATEGORY, CommandRecord, HistoryFacets, HistoryMark, HistoryPage, HistoryQuery, HistoryRow, NodeFilter, Store, StoreHealth,
    StoredLink, StoredNode, WriteOp,
};

/// Writes queued beyond this are dropped and recorded as a gap.
pub const WRITE_QUEUE_CAPACITY: usize = 10_000;
/// Longest a write waits in a batch before the batch is committed.
const BATCH_WINDOW: Duration = Duration::from_millis(250);
/// Most writes per transaction.
const BATCH_MAX: usize = 1000;
/// How long a command intent may wait for room in the queue before it is refused.
const COMMAND_ENQUEUE_TIMEOUT: Duration = Duration::from_secs(2);
const COMMAND_COMMIT_TIMEOUT: Duration = Duration::from_secs(5);

/// Schema migrations, applied in order; `PRAGMA user_version` is the number applied.
const MIGRATIONS: &[&str] = &[
    r#"
    CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
    CREATE TABLE nodes (
        node_key TEXT PRIMARY KEY,
        declared_type TEXT,
        label TEXT NOT NULL,
        declared INTEGER NOT NULL DEFAULT 1,
        first_seen_ms INTEGER,
        last_seen_ms INTEGER,
        last_boot_id INTEGER,
        last_version TEXT,
        last_capabilities TEXT
    );
    CREATE TABLE sessions (
        session_id TEXT PRIMARY KEY,
        node_key TEXT NOT NULL,
        peer TEXT NOT NULL,
        boot_id INTEGER,
        version TEXT,
        connected_ms INTEGER NOT NULL,
        identified_ms INTEGER,
        disconnected_ms INTEGER,
        end_reason TEXT
    );
    CREATE INDEX sessions_node ON sessions (node_key, connected_ms);
    CREATE TABLE events (
        seq INTEGER PRIMARY KEY,
        ts_ms INTEGER NOT NULL,
        node_key TEXT,
        session_id TEXT,
        category TEXT NOT NULL,
        kind TEXT NOT NULL,
        proto_version TEXT NOT NULL,
        payload TEXT NOT NULL
    );
    CREATE INDEX events_node_seq ON events (node_key, seq);
    CREATE INDEX events_category ON events (category, kind, ts_ms);
    CREATE TABLE system_samples (
        node_key TEXT NOT NULL,
        session_id TEXT,
        ts_ms INTEGER NOT NULL,
        tdma_time TEXT,
        interval_ms INTEGER NOT NULL,
        uptime_s INTEGER NOT NULL,
        proc_cpu_pct REAL NOT NULL,
        sys_cpu_pct REAL NOT NULL,
        load_1 REAL NOT NULL,
        load_5 REAL NOT NULL,
        load_15 REAL NOT NULL,
        proc_rss_bytes INTEGER NOT NULL,
        mem_total_bytes INTEGER NOT NULL,
        mem_available_bytes INTEGER NOT NULL
    );
    CREATE INDEX system_samples_node_ts ON system_samples (node_key, ts_ms);
    CREATE TABLE commands (
        cmd_id TEXT PRIMARY KEY,
        requested_ms INTEGER NOT NULL,
        origin TEXT NOT NULL,
        operator TEXT,
        node_key TEXT NOT NULL,
        session_id TEXT,
        action TEXT NOT NULL,
        request_type TEXT NOT NULL,
        handle INTEGER,
        status TEXT NOT NULL,
        completed_ms INTEGER,
        result TEXT,
        error TEXT
    );
    CREATE INDEX commands_node ON commands (node_key, requested_ms);
    CREATE TABLE store_gaps (
        ts_ms INTEGER NOT NULL,
        dropped INTEGER NOT NULL,
        first_seq INTEGER,
        last_seq INTEGER
    );
"#,
    r#"
    CREATE TABLE link_matches (
        source_key TEXT NOT NULL,
        kind TEXT NOT NULL,
        address TEXT NOT NULL,
        username TEXT NOT NULL,
        target_key TEXT NOT NULL,
        matched_ms INTEGER NOT NULL,
        PRIMARY KEY (source_key, kind, address)
    );
"#,
];

enum Msg {
    Op(WriteOp),
    Command(CommandRecord, Sender<Result<(), String>>),
    Close(Sender<()>),
}

#[derive(Default)]
struct Gap {
    dropped: u64,
    first_seq: Option<u64>,
    last_seq: Option<u64>,
}

impl Gap {
    fn add(&mut self, seq: Option<u64>) {
        self.dropped += 1;
        if let Some(seq) = seq {
            self.first_seq = Some(self.first_seq.map_or(seq, |s| s.min(seq)));
            self.last_seq = Some(self.last_seq.map_or(seq, |s| s.max(seq)));
        }
    }
}

#[derive(Default)]
struct Shared {
    gap: Mutex<Gap>,
    dropped_total: AtomicU64,
    last_error: Mutex<Option<String>>,
}

impl Shared {
    fn drop_write(&self, seq: Option<u64>) {
        self.gap.lock().unwrap().add(seq);
        self.dropped_total.fetch_add(1, Ordering::Relaxed);
    }

    fn fail(&self, what: &str, e: impl std::fmt::Display) {
        let msg = format!("{what}: {e}");
        error!("database {msg}");
        *self.last_error.lock().unwrap() = Some(msg);
    }
}

pub struct SqliteStore {
    tx: Mutex<Option<Sender<Msg>>>,
    reader: Mutex<Connection>,
    shared: Arc<Shared>,
    writer: Mutex<Option<JoinHandle<()>>>,
}

fn open_connection(path: &str) -> Result<Connection, String> {
    let conn = Connection::open(path).map_err(|e| format!("cannot open database '{path}': {e}"))?;
    conn.busy_timeout(Duration::from_secs(5)).map_err(|e| e.to_string())?;
    conn.pragma_update(None, "journal_mode", "WAL").map_err(|e| e.to_string())?;
    conn.pragma_update(None, "synchronous", "NORMAL").map_err(|e| e.to_string())?;
    Ok(conn)
}

fn migrate(conn: &mut Connection) -> Result<(), String> {
    let version: usize = conn
        .pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
        .map_err(|e| e.to_string())? as usize;
    if version > MIGRATIONS.len() {
        return Err(format!(
            "database schema version {version} is newer than this build supports ({})",
            MIGRATIONS.len()
        ));
    }
    for (i, sql) in MIGRATIONS.iter().enumerate().skip(version) {
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        tx.execute_batch(sql).map_err(|e| format!("migration {}: {e}", i + 1))?;
        tx.pragma_update(None, "user_version", (i + 1) as i64).map_err(|e| e.to_string())?;
        if i == 0 {
            tx.execute(
                "INSERT INTO meta (key, value) VALUES ('created_ms', ?1)",
                params![crate::core::now_ms().to_string()],
            )
            .map_err(|e| e.to_string())?;
        }
        tx.commit().map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// One table's share of a history query: its rows as (src, id, ts_ms, node_key, category,
/// kind, payload), the filter on them, and the indexed column that orders them by age.
struct HistoryPart {
    columns: &'static str,
    table: &'static str,
    order: &'static str,
    filter: String,
    params: Vec<Value>,
}

fn placeholders(n: usize) -> String {
    vec!["?"; n].join(", ")
}

fn node_clause(filter: &NodeFilter, params: &mut Vec<Value>) -> String {
    let mut terms = Vec::new();
    if !filter.keys.is_empty() {
        terms.push(format!("node_key IN ({})", placeholders(filter.keys.len())));
        params.extend(filter.keys.iter().cloned().map(Value::Text));
    }
    if filter.without_node {
        terms.push("node_key IS NULL".to_string());
    }
    if terms.is_empty() {
        "0".to_string()
    } else {
        format!("({})", terms.join(" OR "))
    }
}

/// The parts of the history a query reads; a table none of the selected types is in is left out.
fn history_parts(query: &HistoryQuery, upto: HistoryMark) -> Vec<HistoryPart> {
    // None: the part is not filtered by type; empty: the part is left out.
    type Selection<'a, T> = Option<Vec<&'a T>>;
    let (event_types, command_kinds): (Selection<(String, String)>, Selection<String>) = match &query.types {
        None => (None, None),
        Some(types) => {
            let (commands, events): (Vec<_>, Vec<_>) = types.iter().partition(|(category, _)| category == COMMAND_CATEGORY);
            (Some(events), Some(commands.into_iter().map(|(_, kind)| kind).collect::<Vec<_>>()))
        }
    };
    let mut parts = Vec::new();
    if event_types.as_ref().is_none_or(|t| !t.is_empty()) {
        let mut params = vec![Value::Integer(upto.event_seq as i64)];
        let mut filter = "seq <= ?".to_string();
        if let Some(nodes) = &query.nodes {
            filter += &format!(" AND {}", node_clause(nodes, &mut params));
        }
        if let Some(types) = &event_types {
            let terms = vec!["(category = ? AND kind = ?)"; types.len()].join(" OR ");
            filter += &format!(" AND ({terms})");
            for (category, kind) in types {
                params.extend([Value::Text(category.clone()), Value::Text(kind.clone())]);
            }
        }
        parts.push(HistoryPart {
            columns: "0, seq, ts_ms, node_key, category, kind, payload",
            table: "events",
            order: "seq",
            filter,
            params,
        });
    }
    if command_kinds.as_ref().is_none_or(|k| !k.is_empty()) {
        let mut params = vec![Value::Integer(upto.command_row as i64)];
        let mut filter = "rowid <= ?".to_string();
        if let Some(nodes) = &query.nodes {
            filter += &format!(" AND {}", node_clause(nodes, &mut params));
        }
        if let Some(kinds) = &command_kinds {
            filter += &format!(" AND status IN ({})", placeholders(kinds.len()));
            params.extend(kinds.iter().map(|k| Value::Text(k.to_string())));
        }
        parts.push(HistoryPart {
            columns: "1, rowid, requested_ms, node_key, 'command', status, json_object(\
                      'cmd_id', cmd_id, 'origin', origin, 'operator', operator, \
                      'action', CASE WHEN json_valid(action) THEN json(action) ELSE action END, \
                      'request_type', request_type, 'handle', handle, 'completed_ms', completed_ms, \
                      'result', result, 'error', error)",
            table: "commands",
            order: "rowid",
            filter,
            params,
        });
    }
    parts
}

fn history_head(conn: &Connection) -> rusqlite::Result<HistoryMark> {
    let max = |sql: &str| conn.query_row(sql, [], |r| r.get::<_, i64>(0)).map(|v| v as u64);
    Ok(HistoryMark {
        event_seq: max("SELECT COALESCE(MAX(seq), 0) FROM events")?,
        command_row: max("SELECT COALESCE(MAX(rowid), 0) FROM commands")?,
    })
}

fn read_history(conn: &Connection, query: &HistoryQuery) -> rusqlite::Result<HistoryPage> {
    let head = history_head(conn)?;
    let parts = history_parts(query, query.upto.unwrap_or(head));
    if parts.is_empty() {
        return Ok(HistoryPage {
            head,
            ..Default::default()
        });
    }
    let params: Vec<Value> = parts.iter().flat_map(|p| p.params.iter().cloned()).collect();

    let counts = parts
        .iter()
        .map(|p| format!("SELECT COUNT(*) AS n FROM {} WHERE {}", p.table, p.filter))
        .collect::<Vec<_>>()
        .join(" UNION ALL ");
    let total: i64 = conn.query_row(
        &format!("SELECT COALESCE(SUM(n), 0) FROM ({counts})"),
        params_from_iter(params.iter()),
        |r| r.get(0),
    )?;

    // Each table is read newest first along its primary key, which is in time order, and only
    // as far as this page reaches; then the two are merged by time. Sorting the whole history
    // by time instead would read every matching row for every page.
    let window = Value::Integer(query.offset.saturating_add(query.limit) as i64);
    let selects = parts
        .iter()
        .map(|p| {
            format!(
                "SELECT * FROM (SELECT {} FROM {} WHERE {} ORDER BY {} DESC LIMIT ?)",
                p.columns, p.table, p.filter, p.order
            )
        })
        .collect::<Vec<_>>()
        .join(" UNION ALL ");
    let sql = format!("SELECT * FROM ({selects}) ORDER BY 3 DESC, 1 DESC, 2 DESC LIMIT ? OFFSET ?");
    let mut page_params = Vec::new();
    for part in &parts {
        page_params.extend(part.params.iter().cloned());
        page_params.push(window.clone());
    }
    page_params.extend([Value::Integer(query.limit as i64), Value::Integer(query.offset as i64)]);
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(page_params.iter()), |r| {
        let payload: String = r.get(6)?;
        Ok(HistoryRow {
            source: if r.get::<_, i64>(0)? == 0 { "event" } else { "command" },
            id: r.get::<_, i64>(1)? as u64,
            ts_ms: r.get::<_, i64>(2)? as u64,
            node: r.get(3)?,
            category: r.get(4)?,
            kind: r.get(5)?,
            payload: serde_json::from_str(&payload).unwrap_or(serde_json::Value::String(payload)),
        })
    })?;
    Ok(HistoryPage {
        rows: rows.collect::<Result<_, _>>()?,
        total: total as u64,
        head,
    })
}

fn read_history_facets(conn: &Connection) -> rusqlite::Result<HistoryFacets> {
    let strings = |sql: &str| -> rusqlite::Result<Vec<String>> {
        let mut stmt = conn.prepare(sql)?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        rows.collect()
    };
    let mut stmt = conn.prepare("SELECT DISTINCT category, kind FROM events")?;
    let mut types: Vec<(String, String)> = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
    for status in strings("SELECT DISTINCT status FROM commands")? {
        types.push((COMMAND_CATEGORY.to_string(), status));
    }
    types.sort();
    types.dedup();
    Ok(HistoryFacets {
        nodes: strings("SELECT node_key FROM events WHERE node_key IS NOT NULL UNION SELECT node_key FROM commands ORDER BY 1")?,
        without_node: conn.query_row("SELECT EXISTS (SELECT 1 FROM events WHERE node_key IS NULL)", [], |r| r.get(0))?,
        types,
    })
}

impl SqliteStore {
    pub fn open(path: &str) -> Result<Self, String> {
        let mut writer_conn = open_connection(path)?;
        migrate(&mut writer_conn)?;
        let reader = open_connection(path)?;

        let (tx, rx) = bounded(WRITE_QUEUE_CAPACITY);
        let shared = Arc::new(Shared::default());
        let writer_shared = shared.clone();
        let writer = std::thread::Builder::new()
            .name("store-writer".into())
            .spawn(move || run_writer(writer_conn, rx, writer_shared))
            .map_err(|e| e.to_string())?;

        Ok(Self {
            tx: Mutex::new(Some(tx)),
            reader: Mutex::new(reader),
            shared,
            writer: Mutex::new(Some(writer)),
        })
    }

    fn sender(&self) -> Option<Sender<Msg>> {
        self.tx.lock().unwrap().clone()
    }
}

impl Store for SqliteStore {
    fn load_nodes(&self) -> Result<Vec<StoredNode>, String> {
        let conn = self.reader.lock().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT node_key, declared_type, label, first_seen_ms, last_seen_ms, last_boot_id, last_version \
                 FROM nodes ORDER BY node_key",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok(StoredNode {
                    key: r.get(0)?,
                    declared_type: r.get::<_, Option<String>>(1)?.as_deref().and_then(parse_node_type),
                    label: r.get(2)?,
                    first_seen_ms: r.get::<_, Option<i64>>(3)?.map(|v| v as u64),
                    last_seen_ms: r.get::<_, Option<i64>>(4)?.map(|v| v as u64),
                    last_boot_id: r.get::<_, Option<i64>>(5)?.map(|v| v as u64),
                    last_version: r.get(6)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<_, _>>().map_err(|e| e.to_string())
    }

    fn load_links(&self, limit: usize) -> Result<Vec<StoredLink>, String> {
        let conn = self.reader.lock().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT source_key, kind, address, username, target_key, matched_ms FROM link_matches \
                 ORDER BY matched_ms DESC LIMIT ?1",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![limit as i64], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, i64>(5)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        let mut links = Vec::new();
        for row in rows {
            let (source, kind, address, username, target, matched_ms) = row.map_err(|e| e.to_string())?;
            // Rows of an unknown kind (written by a newer build) are skipped.
            if let Some(kind) = parse_endpoint_kind(&kind) {
                links.push(StoredLink {
                    source,
                    kind,
                    address,
                    username,
                    target,
                    matched_ms: matched_ms as u64,
                });
            }
        }
        Ok(links)
    }

    fn last_seq(&self) -> Result<u64, String> {
        let conn = self.reader.lock().unwrap();
        let seq: Option<i64> = conn
            .query_row("SELECT MAX(seq) FROM events", [], |r| r.get(0))
            .optional()
            .map_err(|e| e.to_string())?
            .flatten();
        let gap_seq: Option<i64> = conn
            .query_row("SELECT MAX(last_seq) FROM store_gaps", [], |r| r.get(0))
            .optional()
            .map_err(|e| e.to_string())?
            .flatten();
        Ok(seq.max(gap_seq).unwrap_or(0) as u64)
    }

    fn history(&self, query: &HistoryQuery) -> Result<HistoryPage, String> {
        read_history(&self.reader.lock().unwrap(), query).map_err(|e| e.to_string())
    }

    fn history_facets(&self) -> Result<HistoryFacets, String> {
        read_history_facets(&self.reader.lock().unwrap()).map_err(|e| e.to_string())
    }

    fn submit(&self, op: WriteOp) {
        let seq = op.seq();
        let Some(tx) = self.sender() else {
            self.shared.drop_write(seq);
            return;
        };
        match tx.try_send(Msg::Op(op)) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => self.shared.drop_write(seq),
        }
    }

    fn begin_command(&self, record: CommandRecord) -> Result<(), String> {
        let tx = self.sender().ok_or_else(|| "store closed".to_string())?;
        let cmd_id = record.cmd_id.clone();
        let (ack_tx, ack_rx) = bounded(1);
        tx.send_timeout(Msg::Command(record, ack_tx), COMMAND_ENQUEUE_TIMEOUT)
            .map_err(|_| "write queue full".to_string())?;
        ack_rx.recv_timeout(COMMAND_COMMIT_TIMEOUT).unwrap_or_else(|_| {
            // The intent may still be committed later; it must not stay pending, as the
            // command is refused and never sent.
            let error = "command log commit timed out".to_string();
            self.submit(WriteOp::CommandCompleted {
                cmd_id,
                ts_ms: crate::core::now_ms(),
                status: crate::core::event::CommandStatus::Rejected,
                handle: None,
                result: None,
                error: Some(error.clone()),
            });
            Err(error)
        })
    }

    fn health(&self) -> StoreHealth {
        StoreHealth {
            queued: self.sender().map_or(0, |tx| tx.len()),
            dropped_total: self.shared.dropped_total.load(Ordering::Relaxed),
            last_error: self.shared.last_error.lock().unwrap().clone(),
        }
    }

    fn close(&self) {
        let Some(tx) = self.tx.lock().unwrap().take() else {
            return;
        };
        let (ack_tx, ack_rx) = bounded(1);
        if tx.send(Msg::Close(ack_tx)).is_ok() {
            let _ = ack_rx.recv_timeout(Duration::from_secs(10));
        }
        if let Some(writer) = self.writer.lock().unwrap().take() {
            let _ = writer.join();
        }
    }
}

impl Drop for SqliteStore {
    fn drop(&mut self) {
        self.close();
    }
}

fn run_writer(mut conn: Connection, rx: Receiver<Msg>, shared: Arc<Shared>) {
    let mut batch: Vec<WriteOp> = Vec::new();
    let mut deadline: Option<Instant> = None;
    loop {
        let wait = deadline.map_or(BATCH_WINDOW, |d| d.saturating_duration_since(Instant::now()));
        match rx.recv_timeout(wait) {
            Ok(Msg::Op(op)) => {
                batch.push(op);
                deadline.get_or_insert_with(|| Instant::now() + BATCH_WINDOW);
                if batch.len() >= BATCH_MAX {
                    commit(&mut conn, &mut batch, &shared);
                    deadline = None;
                }
            }
            Ok(Msg::Command(record, ack)) => {
                // Earlier writes go first, so the log keeps its order.
                commit(&mut conn, &mut batch, &shared);
                deadline = None;
                let result = (|| {
                    let tx = conn.transaction()?;
                    insert_command(&tx, &record)?;
                    tx.commit()
                })()
                .map_err(|e| {
                    shared.fail("command write failed", &e);
                    e.to_string()
                });
                let _ = ack.send(result);
            }
            Ok(Msg::Close(ack)) => {
                commit(&mut conn, &mut batch, &shared);
                let _ = ack.send(());
                return;
            }
            Err(RecvTimeoutError::Timeout) => {
                commit(&mut conn, &mut batch, &shared);
                deadline = None;
            }
            Err(RecvTimeoutError::Disconnected) => {
                commit(&mut conn, &mut batch, &shared);
                return;
            }
        }
    }
}

/// Commit the batch and any pending gap record. A failing write is dropped and counted;
/// the rest of the batch still commits.
fn commit(conn: &mut Connection, batch: &mut Vec<WriteOp>, shared: &Shared) {
    let gap = std::mem::take(&mut *shared.gap.lock().unwrap());
    if batch.is_empty() && gap.dropped == 0 {
        return;
    }
    let tx = match conn.transaction() {
        Ok(tx) => tx,
        Err(e) => {
            shared.fail("cannot start transaction", e);
            for op in batch.drain(..) {
                shared.drop_write(op.seq());
            }
            return;
        }
    };
    for op in batch.drain(..) {
        let seq = op.seq();
        if let Err(e) = apply(&tx, op) {
            shared.fail("write failed", e);
            shared.drop_write(seq);
        }
    }
    if gap.dropped > 0 {
        warn!("database write queue overflowed: {} writes dropped", gap.dropped);
        if let Err(e) = tx.execute(
            "INSERT INTO store_gaps (ts_ms, dropped, first_seq, last_seq) VALUES (?1, ?2, ?3, ?4)",
            params![
                crate::core::now_ms() as i64,
                gap.dropped as i64,
                gap.first_seq.map(|s| s as i64),
                gap.last_seq.map(|s| s as i64)
            ],
        ) {
            shared.fail("gap write failed", e);
        }
    }
    if let Err(e) = tx.commit() {
        shared.fail("commit failed", e);
    }
}

fn node_type_name(t: NodeType) -> String {
    format!("{t:?}")
}

fn parse_node_type(s: &str) -> Option<NodeType> {
    match s {
        "BaseStation" => Some(NodeType::BaseStation),
        "SubscriberService" => Some(NodeType::SubscriberService),
        "NetworkCore" => Some(NodeType::NetworkCore),
        "Control" => Some(NodeType::Control),
        _ => None,
    }
}

fn parse_endpoint_kind(s: &str) -> Option<EndpointKind> {
    match s {
        "Brew" => Some(EndpointKind::Brew),
        "Netcom" => Some(EndpointKind::Netcom),
        _ => None,
    }
}

fn insert_command(tx: &Transaction, r: &CommandRecord) -> rusqlite::Result<usize> {
    tx.execute(
        "INSERT INTO commands (cmd_id, requested_ms, origin, operator, node_key, session_id, action, request_type, status, error) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            r.cmd_id,
            r.requested_ms as i64,
            r.origin,
            r.operator,
            r.node_key,
            r.session_id.map(|s| s.to_string()),
            r.action,
            r.request_type,
            r.status.as_str(),
            r.error
        ],
    )
}

fn apply(tx: &Transaction, op: WriteOp) -> rusqlite::Result<()> {
    match op {
        WriteOp::SyncDeclared { nodes } => {
            tx.execute("UPDATE nodes SET declared = 0", [])?;
            for (key, node_type, label) in nodes {
                tx.execute(
                    "INSERT INTO nodes (node_key, declared_type, label, declared) VALUES (?1, ?2, ?3, 1) \
                     ON CONFLICT (node_key) DO UPDATE SET declared_type = ?2, label = ?3, declared = 1",
                    params![key, node_type_name(node_type), label],
                )?;
            }
        }
        WriteOp::NodeIdentified {
            key,
            ts_ms,
            boot_id,
            version,
            capabilities,
        } => {
            tx.execute(
                "UPDATE nodes SET first_seen_ms = COALESCE(first_seen_ms, ?2), last_seen_ms = ?2, \
                 last_boot_id = ?3, last_version = ?4, last_capabilities = ?5 WHERE node_key = ?1",
                params![key, ts_ms as i64, boot_id as i64, version, capabilities],
            )?;
        }
        WriteOp::NodeSeen { key, ts_ms } => {
            tx.execute("UPDATE nodes SET last_seen_ms = ?2 WHERE node_key = ?1", params![key, ts_ms as i64])?;
        }
        WriteOp::SessionOpened {
            session_id,
            key,
            peer,
            ts_ms,
        } => {
            tx.execute(
                "INSERT INTO sessions (session_id, node_key, peer, connected_ms) VALUES (?1, ?2, ?3, ?4)",
                params![session_id.to_string(), key, peer, ts_ms as i64],
            )?;
        }
        WriteOp::SessionIdentified {
            session_id,
            ts_ms,
            boot_id,
            version,
        } => {
            tx.execute(
                "UPDATE sessions SET identified_ms = ?2, boot_id = ?3, version = ?4 WHERE session_id = ?1",
                params![session_id.to_string(), ts_ms as i64, boot_id as i64, version],
            )?;
        }
        WriteOp::SessionClosed { session_id, ts_ms, reason } => {
            tx.execute(
                "UPDATE sessions SET disconnected_ms = ?2, end_reason = ?3 WHERE session_id = ?1 AND disconnected_ms IS NULL",
                params![session_id.to_string(), ts_ms as i64, reason],
            )?;
        }
        WriteOp::CloseDanglingSessions { ts_ms } => {
            tx.execute(
                "UPDATE sessions SET disconnected_ms = ?1, end_reason = 'control service stopped unexpectedly' \
                 WHERE disconnected_ms IS NULL",
                params![ts_ms as i64],
            )?;
        }
        WriteOp::Event {
            seq,
            ts_ms,
            key,
            session_id,
            category,
            kind,
            payload,
        } => {
            tx.execute(
                "INSERT INTO events (seq, ts_ms, node_key, session_id, category, kind, proto_version, payload) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    seq as i64,
                    ts_ms as i64,
                    key,
                    session_id.map(|s| s.to_string()),
                    category,
                    kind,
                    NETCOM_SUBPROTOCOL,
                    payload
                ],
            )?;
        }
        WriteOp::SystemSample { key, session_id, sample } => {
            tx.execute(
                "INSERT INTO system_samples (node_key, session_id, ts_ms, tdma_time, interval_ms, uptime_s, proc_cpu_pct, \
                 sys_cpu_pct, load_1, load_5, load_15, proc_rss_bytes, mem_total_bytes, mem_available_bytes) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
                params![
                    key,
                    session_id.to_string(),
                    sample.ts_unix_ms as i64,
                    sample.tdma_time.map(|t| TdmaTime::from_wire(&t).to_string()),
                    sample.interval_ms as i64,
                    sample.uptime_s as i64,
                    sample.proc_cpu_pct as f64,
                    sample.sys_cpu_pct as f64,
                    sample.load_avg[0] as f64,
                    sample.load_avg[1] as f64,
                    sample.load_avg[2] as f64,
                    sample.proc_rss_bytes as i64,
                    sample.mem_total_bytes as i64,
                    sample.mem_available_bytes as i64
                ],
            )?;
        }
        WriteOp::Command(record) => {
            insert_command(tx, &record)?;
        }
        WriteOp::LinkMatched(link) => {
            tx.execute(
                "INSERT INTO link_matches (source_key, kind, address, username, target_key, matched_ms) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
                 ON CONFLICT (source_key, kind, address) DO UPDATE SET username = ?4, target_key = ?5, matched_ms = ?6",
                params![
                    link.source,
                    format!("{:?}", link.kind),
                    link.address,
                    link.username,
                    link.target,
                    link.matched_ms as i64
                ],
            )?;
        }
        WriteOp::CommandCompleted {
            cmd_id,
            ts_ms,
            status,
            handle,
            result,
            error,
        } => {
            tx.execute(
                "UPDATE commands SET status = ?2, completed_ms = ?3, handle = ?4, result = ?5, error = ?6 WHERE cmd_id = ?1",
                params![cmd_id, status.as_str(), ts_ms as i64, handle.map(i64::from), result, error],
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::core::event::CommandStatus;
    use crate::core::identity::SessionId;

    /// Database file in the temp dir, removed (with its WAL files) on drop.
    pub(crate) struct TempDb(pub String);

    impl TempDb {
        pub(crate) fn new() -> Self {
            Self(
                std::env::temp_dir()
                    .join(format!("bsc-test-{}.sqlite", uuid::Uuid::new_v4()))
                    .to_string_lossy()
                    .into_owned(),
            )
        }
    }

    impl Drop for TempDb {
        fn drop(&mut self) {
            for suffix in ["", "-wal", "-shm"] {
                let _ = std::fs::remove_file(format!("{}{suffix}", self.0));
            }
        }
    }

    fn count(path: &str, sql: &str) -> i64 {
        Connection::open(path).unwrap().query_row(sql, [], |r| r.get(0)).unwrap()
    }

    fn event(seq: u64) -> WriteOp {
        WriteOp::Event {
            seq,
            ts_ms: 1,
            key: Some("bs1".into()),
            session_id: None,
            category: "telemetry",
            kind: "ms_deregistration",
            payload: "{}".into(),
        }
    }

    fn command(id: &str) -> CommandRecord {
        CommandRecord {
            cmd_id: id.into(),
            requested_ms: 1,
            origin: "web",
            operator: Some("alice".into()),
            node_key: "bs1".into(),
            session_id: Some(SessionId::new()),
            action: "{}".into(),
            request_type: "ControlLst".into(),
            status: CommandStatus::Pending,
            error: None,
        }
    }

    #[test]
    fn migrates_persists_and_reopens() {
        let db = TempDb::new();
        {
            let store = SqliteStore::open(&db.0).unwrap();
            store.submit(WriteOp::SyncDeclared {
                nodes: vec![("bs1".into(), NodeType::BaseStation, "Site 1".into())],
            });
            store.submit(WriteOp::NodeIdentified {
                key: "bs1".into(),
                ts_ms: 10,
                boot_id: u64::MAX,
                version: "0.6".into(),
                capabilities: "{}".into(),
            });
            // Anonymous nodes have no row, and identification must not create one.
            store.submit(WriteOp::NodeIdentified {
                key: "anonymous@x".into(),
                ts_ms: 10,
                boot_id: 1,
                version: "0.6".into(),
                capabilities: "{}".into(),
            });
            store.submit(event(41));
            store.submit(event(42));
            store.close();
        }
        let store = SqliteStore::open(&db.0).unwrap();
        assert_eq!(store.last_seq().unwrap(), 42);
        assert_eq!(
            store.load_nodes().unwrap(),
            vec![StoredNode {
                key: "bs1".into(),
                declared_type: Some(NodeType::BaseStation),
                label: "Site 1".into(),
                first_seen_ms: Some(10),
                last_seen_ms: Some(10),
                last_boot_id: Some(u64::MAX),
                last_version: Some("0.6".into()),
            }]
        );
    }

    #[test]
    fn command_intent_is_committed_before_begin_returns() {
        let db = TempDb::new();
        let store = SqliteStore::open(&db.0).unwrap();
        store.begin_command(command("c1")).unwrap();
        assert_eq!(count(&db.0, "SELECT COUNT(*) FROM commands WHERE status = 'pending'"), 1);

        store.submit(WriteOp::CommandCompleted {
            cmd_id: "c1".into(),
            ts_ms: 2,
            status: CommandStatus::Ok,
            handle: Some(5),
            result: Some("{}".into()),
            error: None,
        });
        store.close();
        assert_eq!(count(&db.0, "SELECT COUNT(*) FROM commands WHERE status = 'ok' AND handle = 5"), 1);
    }

    #[test]
    fn history_is_filtered_paged_and_frozen() {
        let db = TempDb::new();
        let store = SqliteStore::open(&db.0).unwrap();
        let ev = |seq: u64, ts_ms: u64, key: Option<&str>, category: &'static str, kind: &'static str| WriteOp::Event {
            seq,
            ts_ms,
            key: key.map(str::to_string),
            session_id: None,
            category,
            kind,
            payload: format!("{{\"n\":{seq}}}"),
        };
        store.submit(ev(1, 100, Some("bs1"), "lifecycle", "connected"));
        store.submit(ev(2, 200, Some("bs2"), "lifecycle", "connected"));
        store.submit(ev(3, 300, None, "auth", "login_ok"));
        store.submit(ev(4, 400, Some("bs1"), "telemetry", "ms_registration"));
        let mut cmd = command("c1");
        cmd.requested_ms = 350;
        cmd.action = r#"{"ControlLst":{"enter_lst":true}}"#.into();
        store.begin_command(cmd).unwrap();
        store.close();

        let query = |nodes: Option<NodeFilter>, types: Option<Vec<(&str, &str)>>, limit, offset, upto| HistoryQuery {
            nodes,
            types: types.map(|t| t.into_iter().map(|(c, k)| (c.to_string(), k.to_string())).collect()),
            limit,
            offset,
            upto,
        };
        let ids = |page: &HistoryPage| page.rows.iter().map(|r| (r.source, r.id)).collect::<Vec<_>>();

        let all = store.history(&query(None, None, 10, 0, None)).unwrap();
        assert_eq!(all.total, 5);
        assert_eq!(
            all.head,
            HistoryMark {
                event_seq: 4,
                command_row: 1
            }
        );
        assert_eq!(
            ids(&all),
            [("event", 4), ("command", 1), ("event", 3), ("event", 2), ("event", 1)],
            "newest first, events and commands merged"
        );
        let command = &all.rows[1];
        assert_eq!((command.category.as_str(), command.kind.as_str()), ("command", "pending"));
        assert_eq!(command.payload["action"]["ControlLst"]["enter_lst"], true);
        assert_eq!(command.payload["operator"], "alice");
        assert_eq!(all.rows[0].payload["n"], 4);

        let page2 = store.history(&query(None, None, 2, 2, None)).unwrap();
        assert_eq!((ids(&page2), page2.total), (vec![("event", 3), ("event", 2)], 5));

        let bs1 = NodeFilter {
            keys: vec!["bs1".into()],
            without_node: false,
        };
        let page = store.history(&query(Some(bs1.clone()), None, 10, 0, None)).unwrap();
        assert_eq!(ids(&page), [("event", 4), ("command", 1), ("event", 1)]);
        let page = store
            .history(&query(
                Some(NodeFilter { without_node: true, ..bs1 }),
                Some(vec![("auth", "login_ok"), ("lifecycle", "connected")]),
                10,
                0,
                None,
            ))
            .unwrap();
        assert_eq!((ids(&page), page.total), (vec![("event", 3), ("event", 1)], 2));
        let page = store
            .history(&query(None, Some(vec![("command", "pending")]), 10, 0, None))
            .unwrap();
        assert_eq!(ids(&page), [("command", 1)], "commands by status");
        let none = store.history(&query(Some(NodeFilter::default()), None, 10, 0, None)).unwrap();
        assert_eq!((none.total, none.rows.len()), (0, 0));
        let none = store.history(&query(None, Some(vec![]), 10, 0, None)).unwrap();
        assert_eq!((none.total, none.head.event_seq), (0, 4));

        let frozen = store
            .history(&query(
                None,
                None,
                10,
                0,
                Some(HistoryMark {
                    event_seq: 2,
                    command_row: 0,
                }),
            ))
            .unwrap();
        assert_eq!((ids(&frozen), frozen.total), (vec![("event", 2), ("event", 1)], 2));
        assert_eq!(frozen.head.event_seq, 4, "the head shows what is newer");

        let facets = store.history_facets().unwrap();
        assert_eq!(facets.nodes, ["bs1", "bs2"]);
        assert!(facets.without_node);
        let pair = |c: &str, k: &str| (c.to_string(), k.to_string());
        assert_eq!(
            facets.types,
            [
                pair("auth", "login_ok"),
                pair("command", "pending"),
                pair("lifecycle", "connected"),
                pair("telemetry", "ms_registration")
            ]
        );
    }

    #[test]
    fn closed_store_refuses_commands_and_counts_drops() {
        let db = TempDb::new();
        let store = SqliteStore::open(&db.0).unwrap();
        store.close();
        assert!(store.begin_command(command("c1")).is_err());
        store.submit(event(1));
        assert_eq!(store.health().dropped_total, 1);
    }

    #[test]
    fn failing_write_is_counted_without_losing_the_batch() {
        let db = TempDb::new();
        let store = SqliteStore::open(&db.0).unwrap();
        store.submit(event(1));
        store.submit(event(1)); // duplicate seq
        store.submit(event(2));
        store.close();
        assert_eq!(count(&db.0, "SELECT COUNT(*) FROM events"), 2);
        let health = store.health();
        assert_eq!(health.dropped_total, 1);
        assert!(health.last_error.is_some());
    }

    #[test]
    fn gaps_are_recorded_and_advance_the_sequence() {
        let db = TempDb::new();
        let store = SqliteStore::open(&db.0).unwrap();
        store.shared.drop_write(Some(7));
        store.shared.drop_write(Some(9));
        store.submit(event(3));
        store.close();
        assert_eq!(
            count(
                &db.0,
                "SELECT COUNT(*) FROM store_gaps WHERE dropped = 2 AND first_seq = 7 AND last_seq = 9"
            ),
            1
        );
        assert_eq!(SqliteStore::open(&db.0).unwrap().last_seq().unwrap(), 9);
    }

    #[test]
    fn link_matches_are_upserted_and_loaded_newest_first() {
        let db = TempDb::new();
        let link = |source: &str, target: &str, ms| StoredLink {
            source: source.into(),
            kind: EndpointKind::Brew,
            address: "core:443".into(),
            username: "u".into(),
            target: target.into(),
            matched_ms: ms,
        };
        {
            let store = SqliteStore::open(&db.0).unwrap();
            store.submit(WriteOp::LinkMatched(link("bs1", "core_a", 1)));
            store.submit(WriteOp::LinkMatched(link("bs2", "core_a", 2)));
            store.submit(WriteOp::LinkMatched(link("bs1", "core_b", 3)));
            store.close();
        }
        let store = SqliteStore::open(&db.0).unwrap();
        assert_eq!(
            store.load_links(10).unwrap(),
            vec![link("bs1", "core_b", 3), link("bs2", "core_a", 2)]
        );
        assert_eq!(store.load_links(1).unwrap().len(), 1);
    }

    #[test]
    fn newer_schema_is_refused() {
        let db = TempDb::new();
        Connection::open(&db.0).unwrap().pragma_update(None, "user_version", 99).unwrap();
        assert!(SqliteStore::open(&db.0).is_err());
    }
}
