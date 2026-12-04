# Subscriber service

Start the service with one TOML configuration file:

```sh
bluestation-subscriber-service /path/to/subscriber-service.toml
```

The main config names the subscriber, group and Common Cipher Key databases:

```toml
listen = "127.0.0.1:9003"
database = "./subscriber-service-db.toml"
groups = "./subscriber-service-groups.toml"
keys = "./subscriber-service-keys.toml"
```

All three database references are required. An empty TOML database represents an
empty store. Relative paths resolve from the main config's directory, including
`database`, `groups`, `keys`, `authorized_clients_file`, optional `cert`, `key`,
`remote_servers_file`, and Netcom `ca_cert` paths. Absolute paths are used as
supplied. The working directory does not determine where these files are loaded.

Connecting nodes are listed in the authorized clients file, the `[[client]]` format
shared by all servers (see the
[example](../../example_configs/subscriber-service/authorized-clients.toml)). Each
entry has a Basic Auth username and Argon2 `password_hash`, its `node_type`, and the
queries it may make in `authorizations`, such as `["MsAuthQuery", "GroupStoreQuery"]`;
other queries are refused. For development only, `allow_anonymous = true` replaces
the file and lets any peer query everything, including key material.

The service no longer takes `--database`, `--groups`, or `--keys` arguments.
See the [main config example](../../example_configs/subscriber-service/subscriber-service.toml)
and accompanying databases. `infra_helper generate-configs` writes these file
references and supplies a single-config startup command in `RUN.txt`.
