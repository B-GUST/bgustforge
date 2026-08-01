mod dashboard;
mod forge;
mod gateway;

use axum::{
    response::Html,
    routing::{get, post, delete, any},
    Router,
};
use tower_http::cors::CorsLayer;
use tower_http::trace::TraceLayer;
use tracing::info;
use utoipa::OpenApi;

use crate::gateway::{proxy_handler, create_container_job, delete_container_job};

#[derive(Clone)]
pub struct AppState {
    pub bgustflow_port: u16,
    pub bgustserver_port: u16,
    pub http_client: reqwest::Client,
}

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

    let state = AppState {
        bgustflow_port: 5005,
        bgustserver_port: 8000,
        http_client: reqwest::Client::new(),
    };

    // Build routes
    let swagger = utoipa_swagger_ui::SwaggerUi::new("/docs")
        .url("/api/openapi.json", ApiDoc::openapi());

    let app = Router::new()
        .merge(swagger)
        .route("/", get(dashboard))
        .route("/dashboard", get(dashboard))
        .route("/health", get(health))
        .route("/v1/jobs/containers", post(create_container_job))
        .route("/v1/jobs/containers/:id", delete(delete_container_job))
        .route("/v1/forge/recipes", get(crate::gateway::forge_list_recipes))
        .route("/v1/forge/adapters", get(crate::gateway::forge_list_adapters))
        .route("/v1/forge/recipes/plan", post(crate::gateway::forge_plan_recipe))
        .fallback(any(proxy_handler))
        .layer(TraceLayer::new_for_http())
        .layer(CorsLayer::permissive())
        .with_state(state);

    let port = 8080;
    let listener = tokio::net::TcpListener::bind(format!("0.0.0.0:{}", port)).await?;
    info!("📡 Gateway listening on http://localhost:{} (proxying internal ports)", port);
    
    axum::serve(listener, app).await?;
    Ok(())
}

#[utoipa::path(
    get,
    path = "/health",
    responses(
        (status = 200, description = "Service health check", body = String)
    )
)]
async fn health() -> &'static str {
    "{\"status\":\"ok\",\"service\":\"bgustforge-gateway\"}"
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
