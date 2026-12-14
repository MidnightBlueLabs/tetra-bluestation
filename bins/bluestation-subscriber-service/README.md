# Subscriber service

## Purpose

The subscriber service decides which radios may use a BlueStation network and what they may
do there. Base stations connect to it, and it serves them:

- **Authentication**: it is the authentication centre (AuC). It holds each radio's
  authentication key K. For every registration it tells the base station whether to accept
  the radio and, if the radio has a K, how to authenticate it (see
  [authentication](#authentication)).
- **Subscriber provisioning**: which radios may register, which groups they may use, and
  which groups require air interface encryption (see [the model](#subscriber-provisioning)).
  Base stations retrieve it before their radio starts, and the service pushes every later
  change to them.
- **Common Cipher Keys (CCKs)**: the keys class 3 cells encrypt group traffic with. The
  service generates them; base stations retrieve them when they start.

All of this lives in one SQLite database, which the service creates itself. Operators view
and edit the provisioning in the [control service](../bluestation-control/README.md)
dashboard: talkgroup profiles, MS profiles and MSes, authentication keys (which can be set
and wiped, never read back) and CCKs (only their IDs are shown).

The network has one subscriber service. A base station without one accepts every radio and
every group, all in clear.

## Basic usage

Start it with one TOML configuration file; all output goes to the log (`RUST_LOG` selects
the level, default `info`):

```sh
bluestation-subscriber-service /path/to/subscriber-service.toml
```

On its first start, the service creates the database named by `database`, from the
`[bootstrap]` section of the config, with one CCK.

**Generating a config.** `infra_helper` is the recommended way to set up a network with a
subscriber service. `infra_helper init` offers to create one, and `infra_helper add
subscriber-service` adds one later; both ask how radios without an MS record are admitted
and write the answers as `[bootstrap]`. `generate-configs` then writes the node's folder
(`ss01/`) with `subscriber-service.toml`, `authorized-clients.toml` (one entry per base
station), `remote-servers.toml` (the link to the control service), the TLS certificate and
key, and a `RUN.txt` with the start command. It never touches the database. See the
[infra_helper README](../infra_helper/README.md). Without the helper, copy the
[example config](../../example_configs/subscriber-service/subscriber-service.toml) and
[example clients file](../../example_configs/subscriber-service/authorized-clients.toml) and
create client entries with `infra_helper generate-credential --format client`.

## Subscriber provisioning

The provisioning consists of:

- **Talkgroup profiles**, one per GSSI: a label, optionally the air interface encryption
  algorithm (TEA1, TEA2 or TEA3) the group's calls require, and whether its calls are
  end-to-end encrypted (`etee`, off by default), and whether it is enabled. A disabled
  talkgroup can't be used, not even through the default talkgroup profile. A GCK number can be
  stored with it, but is not used yet.
- **An optional default talkgroup profile**, with the same settings, which every
  GSSI without a talkgroup profile of its own inherits.
- **MS profiles**: a label and a set of GSSIs, given as single GSSIs and ranges, or all
  GSSIs.
- **MSes**, one per ISSI: an optional label and TEI, whether the MS is enabled, its MS
  profiles (at least one), the air interface encryption algorithm the radio supports (none
  for a clear-only radio, or one of `aie_enabled_algs`; a radio supports at most one) and,
  optionally, its authentication key K.
- **An optional unknown-MS profile**: the MS profile of radios without an MS record.

The rules a base station applies:

| Question | Answer |
| --- | --- |
| May a radio register? | An MS that is enabled may. A disabled MS may not. A radio without an MS record may if an unknown-MS profile is set. |
| May it attach to (and call) a group? | If the GSSI is in one of its MS profiles and has an enabled talkgroup profile of its own, or none and a default one. An MS profile with all GSSIs therefore still only covers the GSSIs that have a profile, unless a default talkgroup profile is set. |
| Must a group's calls be encrypted? | If its talkgroup profile names an algorithm. A cell that can't provide it (security class 1, or the algorithm is not enabled on that base station) rejects calls to the group rather than run them in clear. |
| Must a group's calls be end-to-end encrypted? | If its talkgroup profile sets `etee`. Then a call set up without the end-to-end encryption flag is rejected ("called party requires encryption"); on any other group a call set up with it is rejected ("called party does not support encryption"). The base station signals a group's calls, including those from the network, as end-to-end encrypted in their D-SETUP. Without a subscriber service, the calling radio decides. |

These cover, for example:

| Network | Provisioning |
| --- | --- |
| Every radio, every group | Unknown-MS profile with all GSSIs, and a default talkgroup profile. |
| Every radio, some groups | Unknown-MS profile with those GSSIs, and talkgroup profiles for them (or a default one). |
| Only listed radios | No unknown-MS profile; an MS record per radio. |

Disabled MSes are refused in every case, and MSes with a key must authenticate.

**Versions and updates.** The provisioning has a version: a random generation, chosen when
the database is created, and a revision, raised by every change. A base station with a
subscriber service retrieves the provisioning before it starts its radio, and keeps
retrying until it has it. The service then pushes every change to the base stations that
subscribed, as one small update. A base station applies an update only if it follows on
the revision it holds. Otherwise, for example after a lost connection or a replaced
database, it retrieves the provisioning again. Right after a base station subscribes, the
service tells it the current version, so a reconnecting base station catches up straight
away. A change applies to the next registration or group attachment; MSes already
registered keep their groups until then.

**Edits.** Every edit is one transaction in the database, and the last edit wins. An MS can
be added together with its key. A talkgroup may only require an algorithm of
`aie_enabled_algs`, and end-to-end encryption only while that list is not empty: with no
algorithm enabled, encryption is disabled and talkgroups are clear. Deleting
an MS profile that an MS or the unknown-MS setting still uses is refused.

**Bootstrap.** The `[bootstrap]` section only seeds a new database: the unknown-MS profile
(an MS profile "Default" with the given groups) and the default talkgroup profile. Once the
database exists, the section is ignored (the log says so) and settings change through the
dashboard.

## Authentication

For each registration the base station asks `AuthAuthorizeMs`. The service accepts a radio
that may register, as above, and hands out authentication material for an MS with a key K:

- by default, session keys KS and KS' for a random seed, so the base station challenges the
  radio itself;
- with `never_send_keys = true`, a challenge only, so no key material reaches the base
  station; the base station then forwards the radio's answer (`AuthVerifyMsResponse`) and
  the service checks it and returns the DCK.

An MS without a key registers without authentication (class 1). Security class 3 requires
authentication. When a base station can't reach the service, it decides on class 1
registrations itself: it accepts a radio its copy of the provisioning admits and that has
no key.

## CCKs

When the service creates its database, it generates one CCK with a random CCK-id. The
dashboard can generate a new one, numbered after the newest (after 65535 comes 0). Base
stations in class 3 retrieve the CCKs when they start and use the newest one; a CCK
generated later is taken into use when a base station restarts. Radios get the CCK over the
air, sealed with their DCK, when they register. CCK keys only go to base stations granted
`CckQuery`; the dashboard only sees their IDs.

## Connectivity

**Served: base stations (Netcom).** The service listens on `listen`. A base station uses it
through a `[[netcom]]` entry with `usage = ["SubscriberService"]`. Peers authenticate with
HTTP Basic Auth, checked against the Argon2 `password_hash` of the matching `[[client]]` in
the authorized clients file, whose `authorizations` say what each may do:

| Authorization | Allows |
| --- | --- |
| `MsAuthQuery` | Authenticating radios (`AuthAuthorizeMs`, `AuthVerifyMsResponse`). |
| `SubscriberProvisioningQuery` | Retrieving the provisioning, without TEIs, and following its changes. |
| `CckQuery` | Retrieving the CCKs, key material included. |
| `SubscriberProvisioningManage` | Editing the provisioning, setting and wiping keys, seeing TEIs, and listing and generating CCKs (without their keys). |
| `CustomRequest` | Custom requests of a modified service. |

A base station needs `MsAuthQuery` and `SubscriberProvisioningQuery`, and `CckQuery` in
class 3. Enable TLS (`cert` and `key`), otherwise passwords and keys are sent in the clear.
`allow_anonymous = true` instead of an authorized clients file accepts any peer without
credentials and grants it everything; use it only for development.

**Connected: Netcom endpoints.** The service optionally connects out to the `[[netcom]]`
endpoints it is configured with, typically the control service. Such an endpoint can query
the service's capabilities and connectivity and subscribe to its `SystemState` telemetry if
granted `Telemetry`. With `SubscriberProvisioningQuery` and `SubscriberProvisioningManage`,
the control service shows and edits the provisioning and the CCKs, and follows the changes.
The service sends no queries, so `usage` has no effect.

## Configuration

An annotated example is in
[example_configs/subscriber-service/subscriber-service.toml](../../example_configs/subscriber-service/subscriber-service.toml),
with the clients file in
[authorized-clients.toml](../../example_configs/subscriber-service/authorized-clients.toml).

Unknown fields are rejected. Relative file paths (`database`, `authorized_clients_file`,
`remote_servers_file`, `cert`, `key` and Netcom `ca_cert`) resolve from the directory of the
config file, absolute paths are kept.

### Main config

| Field | Default | Purpose |
| --- | --- | --- |
| `listen` | `"127.0.0.1:9003"` | Address (`host:port`) on which base stations connect. Use `0.0.0.0:<port>` to accept remote base stations. |
| `database` | required | SQLite database file. Created when missing; its directory must exist. |
| `authorized_clients_file` | required, unless `allow_anonymous` | Peers that may connect (see below). |
| `allow_anonymous` | `false` | Development only: accept any peer without credentials, with every authorization. Excludes `authorized_clients_file`. |
| `never_send_keys` | `false` | Never send session keys to base stations; authenticate in secure mode instead. |
| `aie_enabled_algs` | `[]` | Air interface encryption algorithms talkgroups may require and MSes may support: `"TEA1"`, `"TEA2"`, `"TEA3"`. Empty disables encryption: no talkgroup may require air interface or end-to-end encryption, no MS may have an algorithm, and the control dashboard shows them as "clear". Existing profiles that require more are kept, but base stations reject their calls where they can't provide the encryption. `infra_helper generate-configs` sets it to the algorithms approved with `approve-aie`. |
| `remote_servers_file` | none | Separate file with further `[[netcom]]` sections, appended to those in the main config. Must not contain `[brew]`. `infra_helper` keeps its generated links here. |
| `cert`, `key` | none | PEM server certificate chain and private key. Both or neither; setting them serves TLS (`wss`). Base stations set `use_tls = true` and, for a private CA, `ca_cert`. |
| `[bootstrap]` | none | Initial settings of a new database (see below). |
| `[[netcom]]` | none | Netcom endpoints to connect to (see below). |

### `[bootstrap]`

Only used when the service creates its database.

| Field | Default | Purpose |
| --- | --- | --- |
| `unknown_ms_groups` | none | Groups radios without an MS record may use: `"all"`, or a list of GSSIs and `[start, end]` ranges, e.g. `[91, [2000000, 2000099]]`. Creates the MS profile "Default" with them as the unknown-MS profile. Without it, such radios are refused. |
| `default_tg_profile` | none | Settings of GSSIs without a talkgroup profile: `{ label = "...", aie_alg = "Tea2", etee = true }`, with `aie_alg` (`"Tea1"`, `"Tea2"` or `"Tea3"`, one of `aie_enabled_algs`) and `etee` (end-to-end encryption, default `false`; needs `aie_enabled_algs`) optional. Without it, only GSSIs with a talkgroup profile can be used. |

### `[[netcom]]`

Same format as the `[[netcom]]` entries of a base station. Endpoints must be unique by host
and port.

| Field | Default | Purpose |
| --- | --- | --- |
| `host`, `port` | required | Address of the endpoint. |
| `use_tls` | `false` | Connect with TLS (`wss`). |
| `ca_cert` | none | PEM CA certificate for a private CA; requires `use_tls = true`. |
| `username`, `password` | none | HTTP Basic Auth credentials at the endpoint; set both or neither. |
| `authorizations` | `[]` | What the endpoint may ask of this service: `Telemetry`, `SubscriberProvisioningQuery`, `SubscriberProvisioningManage` and, for a modified service, `CustomRequest`. |
| `usage` | `[]` | Ignored (logged as a warning): the service queries nothing. |

### Authorized clients file

A list of `[[client]]` entries, the format shared by all servers.

| Field | Default | Purpose |
| --- | --- | --- |
| `username` | required | Basic Auth username of the peer's `[[netcom]]` entry for this service. Non-empty, without `:`, unique. |
| `password_hash` | required | Salted Argon2 hash (`$argon2id$...`) of that password. |
| `label` | the username | Name used in logs. |
| `node_type` | required | What the peer is, normally `"BaseStation"`. |
| `authorizations` | required | Subset of the [authorizations](#connectivity) above. |

### Database

The database is the service's own: it reads it at startup and writes every change through.
Edit it through the control service, not by hand, as a running service does not see
external changes. Back it up like any SQLite file, preferably while the service is
stopped. Restoring an older copy is safe: base stations notice the changed version and
retrieve the provisioning again. The database holds the authentication keys and CCKs in
the clear, so restrict access to it.
