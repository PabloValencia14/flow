# FlowHub Rust

Build: cargo build -p flow-hub --release. Run target/release/flow-hub (or .exe). The HTTP listener defaults to loopback port 8790. A non-loopback listener requires `FLOW_HUB_APP_TOKEN`. Set the token when exposing a loopback listener through a TLS reverse proxy. Uses existing FLOW_HUB_* environment names and appsettings.json.

The server supports SQLite v1, REST, WebSocket events, authenticated endpoints, meeting exports and streamed audio uploads with incremental SHA-256. FLOW_HUB_MAX_AUDIO_BYTES limits individual uploads (default 4 GiB). Temporary uploads are discarded on errors; completed files use content-addressed paths. The original filenames may differ. Exports and DB are not a single atomic transaction.

For a separate Windows service: run FlowHub/install-flowhub-rust-service.ps1 -Binary target/release/flow-hub.exe in an elevated PowerShell. It creates a separate service and data directory on port 8791. Never point a test instance at production storage. The existing .NET service stays unchanged. See docs/rust-migration.md and tests/flow-hub/verify.py for verification.
