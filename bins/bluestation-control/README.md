# bluestation-control

Control service of a BlueStation network. Base stations, subscriber services and network cores
connect to it over Netcom and feed it telemetry. The service keeps the state of every node, logs
history to SQLite, and lets operators inspect and control the network from a web dashboard.
Without a `[web]` section the service runs headless, only logging to the database.

```
bluestation-control-service control.toml
bluestation-control-service --list-themes [control.toml]   # dashboard themes found
infra_helper generate-credential                   # username:<argon2 hash> line for [web] users
infra_helper generate-credential --format client   # [[client]] entry for the authorized clients file
```

See [`example_configs/control/control.toml`](../../example_configs/control/control.toml) and
[`example_configs/control/authorized-clients.toml`](../../example_configs/control/authorized-clients.toml).

## Nodes

Nodes are declared in the authorized clients file (`authorized_clients_file`), the format shared by
all servers, with a Basic Auth username, password hash, node type and `authorizations = []`: the
control service grants its peers nothing.
The username is the node's permanent key. A node that reports a different type in
`GetCapabilities` is refused. When a declared node connects again, the newer connection replaces
the older one.

When a node connects, the service asks for its capabilities, subscribes to all telemetry the node
allows, and fetches its MS, call and connectivity snapshots. A node's state is one of:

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
refused.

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
  - **Actions:** the browser can only send the closed set of `WebAction`s, never Netcom requests.
  - **Reading data:** the browser reads views from `GET /api/v1/overview`,
    `GET /api/v1/nodes/{key}`, `GET /api/v1/calls` and `GET /api/v1/history`. The event stream at
    `/api/v1/events` (WebSocket, subscribed per topic: `overview`, `calls`, `history`,
    `node:<key>`) tells it when to
    re-read them, so node state is only computed on the server. Dashboard sign-in events are
    never streamed. Event streams are capped per session and in total, and close on logout or
    session expiry.
  - **Views:** views live in `static/views/`, one per node type, built from shared components
    in `static/components/`. Every node view shows the node's connectivity: its outbound
    endpoints (for a base station also its Brew link) and the peers connected to it. The base
    station view adds registered radios and ongoing calls. The overview draws the network graph
    (`static/components/graph.js`) from the links computed in `src/core/topology.rs`. The
    history view (`static/views/history.js`) describes each row with
    `static/components/event_summary.js`. The call overview (`static/views/calls.js`) shows the
    network calls joined in `src/core/calls.rs`.
