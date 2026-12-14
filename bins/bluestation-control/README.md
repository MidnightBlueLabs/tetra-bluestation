# Control service

## Purpose

The control service is the operator's view of a BlueStation network. Base stations, subscriber
services and network cores connect to it over Netcom and feed it telemetry. It keeps the state
of every node, logs history to SQLite, and lets operators inspect the network and send
commands from a web dashboard. Without a `[web]` section it runs headless, only logging to the
database. The executable is called `bluestation-control-service`.

## Basic usage

Start it with one TOML configuration file; log output goes to stdout (`RUST_LOG` selects the
level, default `info`) and it runs until Ctrl-C or SIGTERM:

```sh
bluestation-control-service /path/to/control.toml
bluestation-control-service --list-themes [control.toml]   # dashboard themes found, then exit
```

or from the source tree: `cargo run --release -p bluestation-control -- control.toml`.
Relative file paths in the config, including the database, resolve from the directory of the
config file. The dashboard is a cargo feature (`web`, on by default); a build without it can
only run headless.

**Generating a config.** `infra_helper` is the recommended way to set up the service as part
of a network. `infra_helper init` offers to create the control service and asks for a password
for the dashboard user `admin` (leave it empty for a headless service); `infra_helper add
control` adds it later. `generate-configs` writes the node folder (`ctl01/`) with
`control.toml`, `authorized-clients.toml` (every node the helper linked to it), its TLS
certificate and key, the dashboard certificate, and a `RUN.txt` with the start command and the
dashboard URL. Import `ca-cert.pem` into your browser to trust the dashboard. The `control.toml`
itself is only seeded from the example, so your edits are kept; the authorized clients file and
certificates are regenerated. See the [infra_helper README](../infra_helper/README.md).
Without the helper, copy the
[example config](../../example_configs/control/control.toml) and
[example clients file](../../example_configs/control/authorized-clients.toml), and create
entries with:

```sh
infra_helper generate-credential                   # username:<argon2 hash> line for [web] users
infra_helper generate-credential --format client   # [[client]] entry for the authorized clients file
```

## Connectivity

The control service only serves; it makes no outgoing connections.

- **Nodes (Netcom server, `listen`):** base stations, subscriber services and network cores
  connect to it with a `[[netcom]]` entry pointing at it. They authenticate with HTTP Basic Auth
  against the Argon2 hashes in the authorized clients file, over TLS when `cert` and `key` are
  set (the nodes then need `use_tls = true`, and `ca_cert` for a private CA). A node that sends
  nothing for 45 seconds is dropped. What the service may do at a node is decided by the node:
  its `[[netcom]] authorizations` must grant `Telemetry`, for a base station optionally
  `ControlSendSds` and `ControlLst`, and for the subscriber service
  `SubscriberProvisioningQuery` (to show the subscriber provisioning) and
  `SubscriberProvisioningManage` (to edit it, set and wipe MS keys, see TEIs, and list and
  generate CCKs). The control service itself grants its peers nothing.
- **Operators (web dashboard, `[web] listen`):** HTTPS when `[web] cert` and `key` are set,
  plain HTTP otherwise (then keep it on a loopback address or behind a TLS-terminating proxy).
  Users sign in with a username and password from `[web] users`.
- **Storage:** a SQLite database file.

## Configuration

An annotated example is in
[example_configs/control/control.toml](../../example_configs/control/control.toml). Unknown
fields are rejected. Relative paths (`authorized_clients_file`, `cert`, `key`, `database.path`,
`web.cert`, `web.key` and `web.themes_dir`) resolve from the directory of the config file,
absolute paths are kept.

### Main config

| Field | Default | Purpose |
| --- | --- | --- |
| `listen` | `"127.0.0.1:9002"` | Address (`host:port`) on which nodes connect. Use `0.0.0.0:<port>` to accept remote nodes. |
| `authorized_clients_file` | none | Nodes that may connect (see below). Exactly one of this and `allow_anonymous` must be set. |
| `allow_anonymous` | `false` | Development only, instead of the clients file: accept any node without credentials. Such nodes are forgotten when they disconnect. |
| `cert`, `key` | none | PEM server certificate chain and private key for the node listener. Both or neither; setting them serves TLS (`wss`). |
| `[database]` | see below | Optional table. |
| `[web]` | absent | Optional table; without it the service runs headless. |

### `[database]`

| Field | Default | Purpose |
| --- | --- | --- |
| `path` | `"./control.sqlite"` | SQLite database with the telemetry, connection and command history. Created if missing. |
| `dont_log_client_systemstate` | `false` | Do not store the periodic `SystemState` samples of the nodes (one per node every 5 s). The dashboard then only shows the samples received since startup. |

### `[web]`

| Field | Default | Purpose |
| --- | --- | --- |
| `listen` | `"127.0.0.1:8443"` | Address of the dashboard. |
| `cert`, `key` | none | PEM certificate chain and private key for HTTPS. Both or neither. With them the session cookie is `Secure`. |
| `users` | required | Dashboard users as `"username:<argon2 hash>"` strings, at least one, unique usernames. Print one with `infra_helper generate-credential`. |
| `session_idle_timeout_secs` | `1800` | A session ends after this much inactivity. At least 1. |
| `session_max_lifetime_secs` | `43200` | A session ends after this time at the latest. At least 1. |
| `theme` | `"daylight"` | Dashboard theme by name (lowercase letters, digits and `-`): built in `daylight` or `classic`, or one in `themes_dir`. See [Themes](#themes). |
| `themes_dir` | none | Folder of additional themes, one sub-folder per theme. A theme there overrides a built-in theme of the same name. |

### Authorized clients file

A list of `[[client]]` entries, the format shared by all servers. Every declared node is shown
on the dashboard from startup on and remembered in the database.

| Field | Default | Purpose |
| --- | --- | --- |
| `username` | required | Basic Auth username of the node's `[[netcom]]` entry for this service; also the node's permanent key in the dashboard and database. Non-empty, without `:`, unique. A number is accepted. |
| `password_hash` | required | Salted Argon2 hash (`$argon2id$...`) of the node's password. |
| `label` | the username | Display name. |
| `node_type` | required | `"BaseStation"`, `"SubscriberService"` or `"NetworkCore"`. A node reporting another type is refused; `"Control"` is rejected. |
| `authorizations` | required | Must be `[]`: the control service grants its peers nothing. |

## Nodes

Nodes are declared in the authorized clients file (`authorized_clients_file`), the format shared by
all servers, with a Basic Auth username, password hash, node type and `authorizations = []`: the
control service grants its peers nothing.
The username is the node's permanent key. A node that reports a different type in
`GetCapabilities` is refused. When a declared node connects again, the newer connection replaces
the older one.

When a node connects, the service asks for its capabilities, subscribes to all telemetry the node
allows, and fetches its MS, call and connectivity snapshots; from a subscriber service also the
subscriber provisioning and the CCK list (see [Subscribers and groups](#subscribers-and-groups)).
A node's state is one of:

- **unknown**: not connected since the service started;
- **online**: connected (connecting, then syncing, then live);
- **stale**: was connected in this run; its last known state is kept and marked stale.

Each part of a node's state (capabilities, system, MSes, calls, connectivity) carries its own
freshness and "as of" time. Live state is not restored after a restart: it is fetched again from
the nodes when they reconnect. History is read from the database.

## Database

SQLite (`[database] path`), written in batches by one thread. Tables:

| Table | Contents |
|---|---|
| `nodes` | Declared nodes; last boot id, version and capabilities |
| `sessions` | One row per connection |
| `events` | Lifecycle, telemetry, snapshots, alerts and dashboard logins, numbered by a `seq` that continues across restarts |
| `system_samples` | `SystemState` samples, unless `dont_log_client_systemstate = true` |
| `commands` | Every command with its origin, operator and outcome, including refused ones |
| `store_gaps` | Writes dropped because the write queue was full |
| `link_matches` | Which node is at the far end of each link, as last matched (see below) |

A command is committed to `commands` before it is sent. If that write fails, the command is
refused. Authentication keys never reach the log: setting or wiping an MS key is recorded with
the ISSI and whether a key was set.

## Event history

The dashboard's **Event history** page (`#/history`) lists the `events` and `commands` tables,
newest first. Commands appear with category `command` and their status as the kind. Like the
other views, it reads committed writes only; rows still queued for the writer appear on the next
read.

- **Filters:**
  - Nodes, including "No node" for rows not tied to a node, such as dashboard sign-ins.
  - Event types, by category and kind.
  - Each list has select all / select none, and checkboxes.
  - The choices offered come from what the history holds (`GET /api/v1/history/facets`).
- **Pages:** numbered, 100 rows by default (1 to 1000, set in the "Rows per page" box).
- **Live and frozen:**
  - Unfrozen, the page re-reads as rows are stored, so rows move down the pages.
  - **Freeze** pins the view to the newest event `seq` and command row it had, so the pages stay
    put. A notice tells when newer rows exist.
- **URL:** filters, page size, page and freeze mark are kept in the URL, so a reload or a bookmark
  keeps them.

`GET /api/v1/history` takes the following parameters. Anything else is refused with 400.

- `nodes=all|list`, with `node=<key>`… and `no_node=1`;
- `types=all|list`, with `type=<category>:<kind>`…;
- `limit`, `offset`;
- `upto=<event seq>.<command row>`.

## Network overview

The top bar of every dashboard page shows the network's key figures: nodes online, registered
MSes, Brew and Netcom links up, external endpoints and the health of the history store. Hovering
a figure shows its details, a figure that needs attention is highlighted, and clicking the figures
opens the network overview. On narrow screens, external endpoints and a healthy history store
are left out.

The dashboard's overview page draws every node, this control service, and the links between
them:

- **Node colour:** connected to this service, not connected, or never connected.
- **Base stations:** labelled with their number of registered MSes.
- **Nodes:** clicking one opens its view, and dragging any node (this service included) pins it
  in place ("Reset layout" undoes that).
- **Default layout:** subscriber services in a row at the top, network cores in a row at the
  bottom, unknown-type nodes and external endpoints in a column on the left, this service on the
  right, and base stations in a grid in the middle (at most 4 per row, alternate rows offset).
  Within each band, nodes are ordered by the positions of the nodes they link to, then swapped
  while that reduces crossing links. A link that would pass through another node curves around
  it.

Links between nodes are found by matching the authentication username at both ends. Each node
reports the endpoints it connects to (kind, address, the username it logs in with). Network cores
and subscriber services also report the peers connected to their own servers, with the username
each peer authenticated as. An endpoint and an inbound session of the same kind and username are
one link; if one username is used at several servers of the same kind, the address breaks the tie.

A match is remembered in `link_matches`, so a link that is down, or whose nodes have not reported
since a restart, is still drawn to the right node. Endpoints and sessions that match no declared
node, e.g. a TetraPack Brew server or an undeclared client, are drawn as external nodes. Links
without credentials cannot be matched and show as external.

## Call overview

The dashboard's **Call overview** page (`#/calls`, `GET /api/v1/calls`) lists every ongoing call in
the network, built from the call and MS state the base stations report.

- **Linking:** a call that spans several base stations is reported by each of them. Calls of the
  same type to the same GSSI (group) or called ISSI (individual) are taken to be one call. Brew
  session UUIDs cannot link them: the network core gives every base station its own session.
- **Individual calls:** the initiator and the peer, each with the base station it is on: the
  one that reports opening the call, or the one that reports terminating it. A party that no
  base station in the call reports, or has registered, is shown as outside (e.g. reached over
  TetraPack).
- **Group calls:** the GSSI, the current speaker (none in hangtime) with the base station it is
  registered at, and every base station in the call with the radios attached to the group there.
  Those radios are attached to the group, not confirmed listeners.
- **Encryption:** air interface encryption (AIE) and end-to-end encryption (E2EE) each show as yes
  or no, or WARN when the base stations in the call disagree (for AIE, also on the algorithm).
  The tooltip lists what each base station reports.
- **Freshness:** a call on a base station whose call data is not live is marked stale.
- **Filter:** all, individual or group calls, kept in the URL (`#/calls?kind=group`).

## Subscribers and groups

The dashboard's **Subscribers and groups** page (`#/provisioning`, `GET /api/v1/provisioning`)
shows and edits what the subscriber service holds. Above the tabs, the provisioning status is
always shown; the tabs (kept in the URL, e.g. `#/provisioning?tab=radios`) are:

| Tab | Shows |
|---|---|
| Talkgroups | The default talkgroup profile, then the talkgroup profiles |
| Radios | The MS profiles with the profile of unknown ISSIs, then the MSes |
| Security | The air interface encryption algorithms and the CCKs; only shown once encryption is approved for the subscriber service (its `aie_enabled_algs` is not empty, see `infra_helper approve-aie`) |

Disabled talkgroup profiles and MSes are drawn subdued.

- **Mirror:** the control service keeps a copy of the provisioning in memory only, retrieved when
  the subscriber service connects and kept current through its `SubscriberProvisioning`
  telemetry. If a change does not follow the copy's version (a gap, another database), the
  provisioning is retrieved again. The copy is dropped when the service disconnects.
- **Single authority:** the provisioning is managed at exactly one subscriber service. With
  none connected, or with more than one connected that allows editing, the page shows why and
  every edit and CCK generation is refused (and logged as refused).
- **Talkgroup profiles:** GSSI, label, air interface encryption (AIE: clear or one of the
  algorithms the subscriber service enables), whether calls must be end-to-end encrypted (E2EE),
  and whether the profile is enabled; a disabled talkgroup can't be used, not even through the
  default profile. The default talkgroup profile (label, AIE and E2EE) applies to every GSSI
  without a profile of its own; without one, such GSSIs can't be used. While the subscriber
  service enables no algorithm (its `aie_enabled_algs` is empty), the editors show AIE and E2EE
  as a fixed "clear", and the subscriber service refuses anything else.
- **MS profiles:** a label and the groups, `all` or GSSIs and ranges (`100, 200-210`). The
  unknown-ISSI selector lets ISSIs without an MS record register with one MS profile, or refuses
  them. A profile still in use can't be deleted.
- **MSes:** ISSI, optional label and TEI, enabled, the AIE algorithm the radio supports
  (clear, or one enabled algorithm: a radio supports at most one; a fixed "clear" while the
  subscriber service enables none), at least one MS profile and, when adding the MS,
  optionally its authentication key K, stored together with it in one change. The editor
  shows the AIE of the groups each MS profile can use (the enabled talkgroup profiles in its
  groups, and the default talkgroup profile if its groups include GSSIs without a profile),
  and refuses a profile with groups of another algorithm: a clear MS only takes profiles with
  clear groups, a TEA2 MS profiles with clear and TEA2 groups. The MS profiles table shows the
  same AIE per profile. The
  "Auth key" column shows whether a key is set. "Edit auth key" sets or replaces it, or removes
  it when saved empty. A key is 128 bits, entered as 32 hexadecimal digits; the field checks it
  while it is typed and refuses anything else. Keys are never shown, nor logged.
- **Air interface encryption** (Security tab): which of TEA1, TEA2 and TEA3 the subscriber
  service enables, the talkgroup profiles requiring each and the MSes supporting each.
- **CCKs** (Security tab): identifiers and generation times; the key column always says
  "hidden". "Generate new CCK" asks the subscriber service for a new one; base stations take
  the newest CCK when they start.
- **Provisioning status:** every subscriber service, with its role and the version mirrored from
  it: *source* (the provisioning shown comes from it), *conflict* (one of several connected
  services offering the provisioning, so none is shown) or *unavailable* (not connected, or not
  offering it to this control service). Then every base station, which reports the provisioning
  version it applied in its `SystemState`. Its badge (here, and on the base station's page)
  reads *in sync*, *behind*, *not provisioned* (it uses no subscriber service) or *unknown* (no
  live `SystemState`, or nothing to compare with).

Edits are sent with `POST /api/v1/provisioning/actions`, as dashboard actions (see below), to
the authoritative subscriber service, which checks and applies them; the page follows the
resulting telemetry.

## Themes

The dashboard's look comes from a theme, selected by name in `[web] theme` (default `daylight`).
Every folder under [`themes/`](themes/) is compiled into the binary (see `build.rs`). More themes
can be added at runtime in a folder set by `[web] themes_dir`, with one sub-folder per theme. A
theme there overrides a built-in theme of the same name. `--list-themes` lists the themes found,
their source, and any errors.

| Theme | Look |
|---|---|
| `daylight` | Warm paper tones, ink text, one petrol accent; IBM Plex Sans and Mono (SIL OFL 1.1); the BlueStation logo (`contrib/logo`) as brand mark and favicon |
| `classic` | The original blue top bar and system fonts |

A theme is a folder named after the theme (lowercase letters, digits and `-`) containing
`theme.toml`:

```toml
name = "daylight"                # must equal the folder name
title = "Daylight"
description = "…"                # optional, as are version and author
color_scheme = "light"           # light | dark
stylesheets = ["theme.css"]      # loaded in order, after the shared base.css
logo = "logo.svg"                # optional: brand mark in the top bar and on the sign-in page
favicon = "favicon.svg"          # optional
```

### Theme files

- **Served files:** `.css`, `.woff2`, `.woff`, `.svg`, `.png`, `.jpg`, `.webp` and `.ico` are
  served at `/theme/<path>`. Reference them from the theme's CSS with relative URLs, e.g.
  `url("fonts/x.woff2")`.
- **Documents:** `.txt` and `.md` files (e.g. font licences) may be included but are not served.
- **Anything else** (scripts, HTML) is refused: themes cannot change what the dashboard does.

### Limits and loading

- File names may only use letters, digits, `.`, `_` and `-`, at most 4 levels deep.
- Symbolic links are refused.
- A file may be at most 2 MiB, and a theme at most 8 MiB and 256 files.
- The selected theme is checked and loaded into memory at startup. A missing or invalid theme
  stops the service.
- Theme files are public, as the sign-in page uses them.

### Writing a theme

The page structure is shared: the layout is in `src/frontends/web/static/base.css`. A theme
restyles it by setting the custom properties declared at the top of that file, and may add rules
of its own. The custom properties cover:

- fonts;
- surfaces and text (`--bg`, `--surface`, `--text`, …);
- the accent colour;
- the top bar and sidebar;
- status colours, each as a colour, a `-soft` fill and an `-ink` text colour (`--online`,
  `--stale`, `--unknown`, `--error`);
- network graph colours (`--link-control`, `--link-brew`, `--link-netcom`, `--graph-bg`,
  `--graph-grid`);
- radii and shadow.

To start a theme, copy a built-in one into `themes_dir` under a new name.

## Source layout

- `src/core/`: node sessions, state, actions, the event bus, views and the store. Frontends use
  only the `ControlCore` facade.
- `src/frontends/web/`: the web dashboard (cargo feature `web`, on by default). Served over
  HTTPS when `[web] cert` and `key` are set (the session cookie is then `Secure`), plain HTTP
  otherwise.
  - **Routes:** all routes are registered in one `RouteTable`. Only the login page with its
    assets (the selected theme's files included) and the login call are public; everything else
    requires a session.
  - **Requests:** state-changing requests must be same-origin JSON.
  - **Actions:** the browser can only send the closed set of `WebAction`s, never Netcom requests:
    to a node at `POST /api/v1/nodes/{key}/actions`, and the subscriber provisioning actions
    (put/delete talkgroup profile, MS profile and MS, set/remove MS auth key, set/clear the unknown-MS
    profile and the default talkgroup profile, generate CCK) at
    `POST /api/v1/provisioning/actions`. The server validates them and turns them into core
    actions; provisioning actions only go to the authoritative subscriber service.
  - **Reading data:** the browser reads views from `GET /api/v1/overview`,
    `GET /api/v1/nodes/{key}`, `GET /api/v1/calls`, `GET /api/v1/provisioning` and
    `GET /api/v1/history`. The event stream at
    `/api/v1/events` (WebSocket, subscribed per topic: `overview`, `calls`, `history`,
    `provisioning`, `node:<key>`) tells it when to
    re-read them, so node state is only computed on the server. Dashboard sign-in events are
    never streamed. Event streams are capped per session and in total, and close on logout or
    session expiry.
  - **Views:** views live in `static/views/`, one per node type, built from shared components
    in `static/components/`. Every node view shows the node's connectivity: its outbound
    endpoints (for a base station also its Brew link) and the peers connected to it. The base
    station view adds registered radios and ongoing calls, and the subscriber service view a
    summary of the provisioning mirrored from it. The overview draws the network graph
    (`static/components/graph.js`) from the links computed in `src/core/topology.rs`. The
    top bar shows the network's key figures on every page (`static/components/network_status.js`).
    The history view (`static/views/history.js`) describes each row with
    `static/components/event_summary.js`. The call overview (`static/views/calls.js`) shows the
    network calls joined in `src/core/calls.rs`. The subscriber provisioning page
    (`static/views/provisioning.js`) shows the view built in `src/core/provisioning.rs` from
    the mirror in `src/core/state/provisioning.rs`.
