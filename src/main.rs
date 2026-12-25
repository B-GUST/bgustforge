use axum::{
    middleware,
    response::Html,
    routing::{get, post, delete, any},
    Router,
};
use serde_json::Value;
use tower_http::trace::TraceLayer;
use tracing::info;
use utoipa::OpenApi;
use bgustforge::{dashboard, forge, gateway, AppState};
use crate::gateway::{proxy_handler, create_container_job, delete_container_job};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // Initialize logging
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,bgustforge=debug".into()),
        )
        .init();

    info!("🚀 Starting bgustforge (Ecosystem API Gateway & Orquestador) microservice...");

    let registry = bgust_common::registry::RegistryStore::default();
    let bgustflow_port = resolve_port(&registry, "bgustflow", 5005);
    let bgustserver_port = resolve_port(&registry, "bgustserver", 3000);

    let state = AppState {
        bgustflow_port,
        bgustserver_port,
        registry,
        http_client: reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(30))
            .build()?,
    };

    info!(
        "🔗 Resolved internal ports: flow={} server={}",
        bgustflow_port, bgustserver_port
    );

    // Build routes
    let swagger = utoipa_swagger_ui::SwaggerUi::new("/docs")
        .url("/api/openapi.json", ApiDoc::openapi());

    // Protected surface: every route below (including the proxy fallback) requires
    // a valid JWT validated by bgust-common.
    let protected = Router::new()
        .route("/v1/jobs/containers", post(create_container_job))
        .route("/v1/jobs/containers/:id", delete(delete_container_job))
        .route("/v1/forge/recipes", get(crate::gateway::forge_list_recipes))
        .route("/v1/forge/adapters", get(crate::gateway::forge_list_adapters))
        .route("/v1/forge/recipes/plan", post(crate::gateway::forge_plan_recipe))
        .route("/v1/inference/chat", post(crate::gateway::inference_chat_handler))
        .route("/v1/inference/cache/stats", get(crate::gateway::inference_cache_stats_handler))
        .fallback(any(proxy_handler))
        .layer(middleware::from_fn(bgust_common::auth::auth_middleware));

    // MLOps Local-First router (D019 Fase 6.1): SurrealDB HTTP when SURREALDB_ENDPOINT
    // is configured, or in-memory fallback when running isolated.
    let mlops_backend = match bgustforge::mlops::MlopsBackend::surreal_from_env() {
        Ok(b) => std::sync::Arc::new(b),
        Err(_) => std::sync::Arc::new(bgustforge::mlops::MlopsBackend::memory()),
    };
    let mlops_routes = bgustforge::mlops::mlops_router(mlops_backend)
        .layer(middleware::from_fn(bgust_common::auth::auth_middleware));

    // Public surface: dashboard, health check and the OpenAPI docs.
    let app = Router::new()
        .merge(swagger)
        .route("/", get(dashboard))
        .route("/dashboard", get(dashboard))
        .route("/health", get(health))
        .merge(protected)
        .with_state(state)
        .merge(mlops_routes)
        .layer(TraceLayer::new_for_http())
        .layer(bgust_common::config::cors_layer());

    let preferred = bgust_common::config::env_or("BGUST_FORGE_PORT", "8080")
        .parse::<u16>()
        .unwrap_or(8080);
    let port = bgust_common::registry::bind_available(preferred, 100);
    let _ = bgust_common::registry::register_service(
        "bgustforge",
        &format!("http://127.0.0.1:{port}"),
        "/health",
        "/api/openapi.json",
        "Ecosystem API Gateway & Orchestrator",
        &["forge", "gateway", "jobs"],
    );

    let listener = tokio::net::TcpListener::bind(format!("0.0.0.0:{}", port)).await?;
    info!("📡 Gateway listening on http://localhost:{} (proxying internal ports)", port);

    axum::serve(listener, app).await?;
    Ok(())
}

#[utoipa::path(
    get,
    path = "/health",
    responses(
        (status = 200, description = "Service health check", body = Value)
    )
)]
async fn health() -> axum::Json<Value> {
    axum::Json(serde_json::json!({
        "status": "ok",
        "service": "bgustforge-gateway"
    }))
}

fn resolve_port(registry: &bgust_common::registry::RegistryStore, name: &str, fallback: u16) -> u16 {
    registry
        .get(name)
        .ok()
        .flatten()
        .and_then(|svc| {
            svc.base_url
                .split(':')
                .last()
                .and_then(|p| p.trim_end_matches('/').parse::<u16>().ok())
        })
        .unwrap_or(fallback)
}

async fn dashboard() -> Html<&'static str> {
    Html(dashboard::DASHBOARD_HTML)
}

#[derive(OpenApi)]
#[openapi(
    paths(
        health,
        gateway::create_container_job,
        gateway::delete_container_job,
        gateway::forge_list_recipes,
        gateway::forge_list_adapters,
        gateway::forge_plan_recipe,
    ),
    components(
        schemas(
            gateway::CreateContainerRequest,
            forge::CreateRecipeRequest,
            forge::RecipePlan,
            forge::AdapterSummary,
        )
    ),
    info(
        title = "bgustforge — Ecosystem API Gateway & Orchestrator",
        description = "API Gateway and Docker container orchestrator. Routes requests to internal microservices (bgustflow, bgustserver) and manages container job lifecycle. Also exposes the Forge recipe planner for Transformer→SSM distillation, BERT+Mamba hybrid sequencing, and Procrustes/K-Means/DecisionTree adapters — 100% local, no runtime downloads.",
        version = "0.2.0",
        contact(name = "B-GUST", email = "augustbenitogroup@gmail.com", url = "https://bgustops.com")
    ),
    servers(
        (url = "http://localhost:8080", description = "Local development"),
    ),
    tags(
        (name = "Health", description = "Service health endpoints"),
        (name = "Jobs", description = "Container job management"),
        (name = "Forge", description = "Model distillation & hybrid sequencing recipes"),
    ),
)]
struct ApiDoc;
