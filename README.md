# `bgustforge`

[![Crates.io](https://img.shields.io/crates/v/bgustforge.svg)](https://crates.io/crates/bgustforge) [![Docs.rs](https://docs.rs/bgustforge/badge.svg)](https://docs.rs/bgustforge) [![License](https://img.shields.io/badge/license-AGPL--3.0%20%7C%20Commercial-orange.svg)](./LICENSE) [![Rust](https://img.shields.io/badge/rust-1.85%2B-orange.svg)](https://www.rust-lang.org) [![GitHub](https://img.shields.io/badge/github-B--GUST%2Fbgustforge-181717.svg)](https://github.com/B-GUST/bgustforge) [![Showcase](https://img.shields.io/badge/showcase-bgustops.com-f97316.svg)](https://bgustops.com/portfolio/bgustforge) [![Docs](https://img.shields.io/badge/docs-mdBook-blue.svg)](https://bgustops.com/docs)

**Local-First Ecosystem API Gateway, Docker Container Orchestrator (`Bollard`), Forge Recipe Planner, and MLOps Quality-Gate Control Plane built in Rust (`Axum`).**

---

## Features

- **Unified API Gateway** — Routes authenticated requests across ecosystem microservices with CORS, JWT middleware, and Swagger UI (`utoipa`).
- **Docker Container Orchestration (`Bollard`)** — Native Rust Docker daemon control for launching, inspecting, and recycling service containers.
- **MLOps Quality Gate & Rollback** — Evaluates candidate `.bssm` models against quality thresholds before triggering zero-downtime hot-swaps on `bgustinfer`.

## Installation & Quickstart

```bash
cargo install bgustforge
bgustforge
```

## Configuration (Environment Variables)

| Variable | Default | Description |
|---|---|---|
| `JWT_SECRET` | — | Secret key used for JWT authentication (required in production) |
| `DOCKER_HOST` | `unix:///var/run/docker.sock` | Docker Engine socket or TCP URI |
| `ALLOWED_ORIGINS` | `http://localhost:3000` | Comma-separated CORS allowed origins |
| `RUST_LOG` | `info,bgustforge=debug` | Structured log filter |

## Attributions & Credits

- [`bollard`](https://github.com/fussybeaver/bollard) (Apache-2.0) — Asynchronous Docker API client in Rust
- [`axum`](https://github.com/tokio-rs/axum), [`tower-http`](https://github.com/tower-rs/tower-http), [`utoipa`](https://github.com/juhaku/utoipa), [`bgust-common`](https://github.com/B-GUST/bgust-common) (MIT / Apache-2.0)

---

## Contributing

Contributions from the open-source community are warmly welcome!

1. Fork this repository and create a branch (`git checkout -b feat/your-improvement`).
2. Run formatting, linting, and tests before opening a PR:
   ```bash
   cargo fmt --check
   CARGO_BUILD_JOBS=2 cargo clippy -j 2 --all-targets
   CARGO_BUILD_JOBS=2 cargo test -j 2
   ```
3. Follow the guidelines in [`CONTRIBUTING.md`](./CONTRIBUTING.md) and never commit `.env` files, credentials, or binary model weights.
4. Open a Pull Request describing **why** the change matters, **what** changed, and **how** it was tested.

---

## License

Dual-licensed under **AGPL-3.0-only** ([`LICENSE`](./LICENSE)) and the optional **B-GUST Commercial License** ([`COMMERCIAL_LICENSE.md`](./COMMERCIAL_LICENSE.md)).
