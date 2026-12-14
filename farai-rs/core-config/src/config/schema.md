# Config JSON Schema

We generate a JSON Schema for `~/.config/farai/config.toml` from the `ConfigToml` type
and commit it at `farai-rs/core/config.schema.json` for editor integration.

When you change any fields included in `ConfigToml` (or nested config types),
regenerate the committed fixture from the `write_config_schema` helper and run
`config_schema_matches_fixture` to verify it.
