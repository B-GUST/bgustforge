# `bgustforge`

**Ecosystem API Gateway, Docker Container Orchestrator, Forge Recipe Planner & Local-First MLOps Control Plane (Quality Gate + Rollback) built in Rust (`Axum` + `Bollard`).**

---

## Core Capabilities

1. **Local-First MLOps Control Plane (`/api/mlops/*`, backed by SurrealDB v3)**:
   - **`GET /api/mlops/runs`**: lists distillation/evaluation runs (`mlops_run`).
   - **`GET /api/mlops/compare[?challenger=<name>]`**: evaluates the automated Quality Gate comparing `@challenger` against the active `@champion`.
   - **`POST /api/mlops/models/:name/promote`**: promotes `@challenger` to `@champion` only if `eval_pass_rate >= champion.eval_pass_rate` AND `perplexity <= champion.perplexity` (`NaN` always fails). Returns `404` (missing eval), `409` (already champion), or `422` (Quality Gate rejection), archiving the previous champion into `mlops_champion_history`.
   - **`POST /api/mlops/models/:name/rollback`**: restores the last archived champion from `mlops_champion_history` (`409` if no history).
   - **SurrealDB v3 Auto-Schema & Auth**: automatically bootstraps `DEFINE TABLE IF NOT EXISTS` for all `mlops_*` tables, supports both Bearer (`SURREALDB_TOKEN`) and Basic Auth (`SURREALDB_USER`/`SURREALDB_PASS`) with `SURREAL_NAMESPACE`/`SURREALDB_NS` (`bgust`) and `SURREAL_DATABASE`/`SURREALDB_DB` (`ecosystem`), and falls back cleanly to in-memory storage when run isolated.
2. **JWT-Protected Multi-Tenant Reverse Proxy & OpenAPI (`/docs`, `/api/openapi.json`)**:
   - Validates HS256 JWTs via `bgust-common::auth::auth_middleware`, propagates tenant headers, and routes `/v1/flows/*`, `/v1/threads/*` (`bgustflow`) and `/v1/models/*`, `/v1/predict/*` (`bgustserver`).
3. **Docker Job Orchestration & Forge Planner**:
   - Allowlisted Docker container job management (`/v1/jobs/containers`), Forge distillation/adapter recipe planning (`/v1/forge/recipes`, `/v1/forge/adapters`), and Paged/Radix inference proxy (`/v1/inference/chat`).

---

## Quickstart

```bash
# Build & test
CARGO_BUILD_JOBS=2 cargo test -j 2 -p bgustforge
CARGO_BUILD_JOBS=2 cargo build -j 2 --release -p bgustforge

# Run connected to local SurrealDB
BGUST_FORGE_PORT=8080 \
SURREALDB_ENDPOINT=http://127.0.0.1:8000 \
SURREALDB_NS=bgust SURREALDB_DB=ecosystem \
SURREALDB_USER=root SURREALDB_PASS=root \
JWT_SECRET="replace-with-32-plus-char-secret-key!!" \
  ./target/release/bgustforge
```

---

## License (Dual Open Source + Commercial)

`bgustforge` is dual-licensed under:
1. **GNU AGPL-3.0-only** — see [LICENSE](./LICENSE).
2. **B-GUST Commercial License** — see [COMMERCIAL_LICENSE.md](./COMMERCIAL_LICENSE.md) (`services@bgustops.com` · <https://bgustops.com>).

Third-party attributions are listed in [NOTICE](./NOTICE).
