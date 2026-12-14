# farai-protocol

This crate defines the "types" for the protocol used by farai CLI, which includes both "internal types" for communication between `farai-core` and `farai-tui`, as well as "external types" used with `farai app-server`.

This crate should have minimal dependencies.

Ideally, we should avoid "material business logic" in this crate, as we can always introduce `Ext`-style traits to add functionality to types in other crates.
