# Pingora HTTP dates

Gateway uses the library source and license from [pingora-core 0.9.0](https://crates.io/crates/pingora-core/0.9.0).
The published crate has SHA-256 `7fd4d1ddc6d6dbc1a97164ce13c301980c25c35422aab87b512c4c8b5123729b`.
The normalized manifest omits examples, benches, development dependencies and
`chrono`. Only `src/protocols/http/date.rs` changes in the library. It formats
the existing cached Unix second with Pingora’s existing `httpdate` dependency.
The thread-local cache and update interval are unchanged.

Remove the Cargo patch and this directory once a released Pingora removes
`chrono` ([upstream tracking](https://github.com/cloudflare/pingora/issues/1131)).
When updating Pingora, review its security releases and refresh this copy if
the patch is still needed.
