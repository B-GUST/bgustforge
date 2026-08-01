use axum::{
    body::Body,
    extract::{Path, Request, State},
    http::{HeaderValue, Response, StatusCode},
    Json,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::default::Default;
use bollard::container::{Config, CreateContainerOptions, StartContainerOptions, StopContainerOptions, RemoveContainerOptions};
use bollard::Docker;
use tracing::{info, error};
use utoipa::ToSchema;

use crate::AppState;

#[derive(Debug, Deserialize, Serialize, ToSchema)]
pub struct CreateContainerRequest {
    pub name: String,
    pub image: String,
    pub cmd: Option<Vec<String>>,
    pub env: Option<Vec<String>>,
}

pub async fn proxy_handler(
    State(state): State<AppState>,
    mut req: Request<Body>,
) -> Result<Response<Body>, StatusCode> {
    let path = req.uri().path().to_string();
    let query = req.uri().query().unwrap_or("").to_string();
    
    // Resolve target microservice based on route
    let target_port = if path.starts_with("/v1/flows") || path.starts_with("/v1/threads") {
        state.bgustflow_port
    } else if path.starts_with("/v1/models") || path.starts_with("/v1/predict") {
        state.bgustserver_port
    } else {
        return Err(StatusCode::NOT_FOUND);
    };

    // 1. Resolve Multi-tenancy Context (auth validation)
    let tenant_id = extract_tenant_id(req.headers());
    let user_id = extract_user_id(req.headers());

    // Inject headers
    req.headers_mut().insert("X-Bgust-Tenant-ID", HeaderValue::from_str(&tenant_id).unwrap());
    req.headers_mut().insert("X-Bgust-User-ID", HeaderValue::from_str(&user_id).unwrap());

    // 2. Build target URI
    let target_uri = if query.is_empty() {
        format!("http://127.0.0.1:{}{}", target_port, path)
    } else {
        format!("http://127.0.0.1:{}{}?{}", target_port, path, query)
    };

    // 3. Forward request using reqwest Client
    let method = req.method().clone();
    let mut client_req = state.http_client.request(
        reqwest::Method::from_bytes(method.as_str().as_bytes()).unwrap(),
        &target_uri
    );

    // Forward headers
    for (key, val) in req.headers() {
        if key.as_str().to_lowercase() != "host" {
            client_req = client_req.header(key.as_str(), val.as_ref());
        }
    }

    // Forward body
    let body_bytes = axum::body::to_bytes(req.into_body(), 1024 * 1024 * 50).await
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    client_req = client_req.body(body_bytes);

    // Send the request
    let client_resp = client_req.send().await
        .map_err(|e| {
            error!("Proxy error forwarding to {}: {:?}", target_uri, e);
            StatusCode::BAD_GATEWAY
        })?;

    // 4. Build response back
    let mut resp_builder = Response::builder()
        .status(client_resp.status().as_u16());

    // Copy response headers
    if let Some(headers_mut) = resp_builder.headers_mut() {
        for (key, val) in client_resp.headers() {
            headers_mut.insert(
                axum::http::header::HeaderName::from_bytes(key.as_str().as_bytes()).unwrap(),
                HeaderValue::from_bytes(val.as_ref()).unwrap()
            );
        }
    }

    // Copy response body
    let resp_bytes = client_resp.bytes().await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let resp = resp_builder.body(Body::from(resp_bytes))
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    Ok(resp)
}

#[utoipa::path(
    post,
    path = "/v1/jobs/containers",
    request_body = CreateContainerRequest,
    responses(
        (status = 200, description = "Container created and started", body = Value),
        (status = 500, description = "Internal server error")
    ),
    tag = "Jobs"
)]
pub async fn create_container_job(
    State(_state): State<AppState>,
    Json(payload): Json<CreateContainerRequest>,
) -> Result<Json<Value>, (StatusCode, String)> {
    let docker = Docker::connect_with_local_defaults()
        .map_err(|e| {
            error!("Failed to connect to Docker daemon: {:?}", e);
            (StatusCode::INTERNAL_SERVER_ERROR, format!("Failed to connect to Docker: {:?}", e))
        })?;

    let cmd_refs: Option<Vec<&str>> = payload.cmd.as_ref().map(|v| v.iter().map(|s| s.as_str()).collect());
    let env_refs: Option<Vec<&str>> = payload.env.as_ref().map(|v| v.iter().map(|s| s.as_str()).collect());

    // Build configuration
    let config = Config {
        image: Some(payload.image.as_str()),
        cmd: cmd_refs,
        env: env_refs,
        ..Default::default()
    };

    let options = CreateContainerOptions {
        name: payload.name.clone(),
        ..Default::default()
    };

    info!("🐳 [Docker Orquestador] Creating container '{}' with image '{}'...", payload.name, payload.image);
    
    // Create container
    let container = docker.create_container(Some(options), config).await
        .map_err(|e| {
            error!("Failed to create container: {:?}", e);
            (StatusCode::INTERNAL_SERVER_ERROR, format!("Failed to create container: {:?}", e))
        })?;

    // Start container
    docker.start_container(&container.id, None::<StartContainerOptions<String>>).await
        .map_err(|e| {
            error!("Failed to start container: {:?}", e);
            (StatusCode::INTERNAL_SERVER_ERROR, format!("Failed to start container: {:?}", e))
        })?;

    info!("🐳 [Docker Orquestador] Container '{}' started successfully (ID: {})", payload.name, container.id);

    // Log the transaction (WAL simulation)
    log_transaction("CREATE_CONTAINER", &container.id, &payload.name).await;

    Ok(Json(serde_json::json!({
        "status": "Created & Started",
        "container_id": container.id,
        "name": payload.name
    })))
}

#[utoipa::path(
    delete,
    path = "/v1/jobs/containers/{id}",
    params(
        ("id" = String, Path, description = "Container ID")
    ),
    responses(
        (status = 200, description = "Container stopped and removed", body = Value),
        (status = 500, description = "Internal server error")
    ),
    tag = "Jobs"
)]
pub async fn delete_container_job(
    Path(container_id): Path<String>,
) -> Result<Json<Value>, (StatusCode, String)> {
    let docker = Docker::connect_with_local_defaults()
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, format!("Failed to connect to Docker: {:?}", e)))?;

    info!("🐳 [Docker Orquestador] Stopping and removing container '{}'...", container_id);

    // Stop container
    let stop_opts = StopContainerOptions { t: 10 };
    let _ = docker.stop_container(&container_id, Some(stop_opts)).await;

    // Remove container
    let remove_opts = RemoveContainerOptions {
        force: true,
        ..Default::default()
    };
    docker.remove_container(&container_id, Some(remove_opts)).await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, format!("Failed to remove container: {:?}", e)))?;

    info!("🐳 [Docker Orquestador] Container '{}' removed successfully.", container_id);

    // Log transaction (WAL simulation)
    log_transaction("DELETE_CONTAINER", &container_id, "deleted").await;

    Ok(Json(serde_json::json!({
        "status": "Stopped & Removed",
        "container_id": container_id
    })))
}

async fn log_transaction(action: &str, resource_id: &str, name: &str) {
    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let log_line = serde_json::json!({
        "timestamp": timestamp,
        "action": action,
        "resource_id": resource_id,
        "name": name
    });

    if let Ok(log_str) = serde_json::to_string(&log_line) {
        // Simple append to a local file (WAL)
        if let Ok(mut file) = tokio::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open("ecosystem_wal.log")
            .await 
        {
            use tokio::io::AsyncWriteExt;
            let _ = file.write_all(format!("{}\n", log_str).as_bytes()).await;
            info!("💾 [WAL] Transaction logged: {}", action);
        }
    }
}

fn extract_tenant_id(headers: &axum::http::HeaderMap) -> String {
    if let Some(auth) = headers.get(axum::http::header::AUTHORIZATION) {
        if let Ok(auth_str) = auth.to_str() {
            if auth_str.starts_with("Bearer ") {
                return auth_str["Bearer ".len()..].trim().to_string();
            }
        }
    }
    "default_tenant".to_string()
}

fn extract_user_id(headers: &axum::http::HeaderMap) -> String {
    if let Some(user) = headers.get("X-User-ID") {
        if let Ok(user_str) = user.to_str() {
            return user_str.to_string();
        }
    }
    "default_user".to_string()
}

use crate::forge::{plan_recipe, recipe_stats, summarise_adapters, CreateRecipeRequest, RecipePlan};

#[utoipa::path(
    get,
    path = "/v1/forge/recipes",
    responses(
        (status = 200, description = "List available backbones, adapters, hybrid orders, and local-only policy", body = Value),
    ),
    tag = "Forge"
)]
pub async fn forge_list_recipes() -> Json<Value> {
    Json(crate::forge::list_recipes())
}

#[utoipa::path(
    get,
    path = "/v1/forge/adapters",
    responses(
        (status = 200, description = "Catalogue of supported embedding adapters", body = Vec<crate::forge::AdapterSummary>),
    ),
    tag = "Forge"
)]
pub async fn forge_list_adapters() -> Json<Vec<crate::forge::AdapterSummary>> {
    Json(summarise_adapters())
}

#[utoipa::path(
    post,
    path = "/v1/forge/recipes/plan",
    request_body = CreateRecipeRequest,
    responses(
        (status = 200, description = "Recipe plan with estimated steps and validation", body = RecipePlan),
        (status = 500, description = "Internal server error")
    ),
    tag = "Forge"
)]
pub async fn forge_plan_recipe(
    Json(payload): Json<CreateRecipeRequest>,
) -> Result<Json<RecipePlan>, (StatusCode, String)> {
    let recipes = vec![payload.clone()];
    let _ = recipe_stats(&recipes);
    Ok(Json(plan_recipe(&payload)))
}
