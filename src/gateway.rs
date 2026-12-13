use axum::{
    body::Body,
    extract::{Path, Request, State},
    http::{HeaderValue, Response, StatusCode},
    Json,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::default::Default;
use bollard::container::{Config, CreateContainerOptions, StartContainerOptions, StopContainerOptions, RemoveContainerOptions};
use bollard::models::HostConfig;
use bollard::Docker;
use tracing::{info, error};
use utoipa::ToSchema;
use bgust_common::auth::validate_jwt;

use crate::AppState;

/// Label attached to every container created through this gateway.
const MANAGED_BY_LABEL: &str = "managed-by";
/// Value of the `managed-by` label for bgustforge-managed containers.
const MANAGED_BY_VALUE: &str = "bgustforge";
/// Env var that must be set to "true" to enable the container management API.
const DOCKER_API_ENV: &str = "BGUST_ENABLE_DOCKER_API";
/// Env var holding the CSV allowlist of container images.
const ALLOWED_IMAGES_ENV: &str = "BGUST_ALLOWED_DOCKER_IMAGES";
/// Hard memory limit (1 GiB) enforced on managed containers.
const CONTAINER_MEMORY_LIMIT_BYTES: i64 = 1024 * 1024 * 1024;
/// Hard CPU limit (1 CPU) enforced on managed containers.
const CONTAINER_NANO_CPUS: i64 = 1_000_000_000;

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

    // Resolve target port dynamically from RegistryStore for 12 microservices
    let target_port = if path.starts_with("/v1/flows") || path.starts_with("/v1/threads") {
        resolve_service_port(&state, "bgustflow", state.bgustflow_port)
    } else if path.starts_with("/v1/chat") || path.starts_with("/v1/completions") || path.starts_with("/v1/infer") {
        resolve_service_port(&state, "bgustinfer", 8000)
    } else if path.starts_with("/v1/models") || path.starts_with("/v1/predict") || path.starts_with("/v1/execute") || path.starts_with("/v1/projects") {
        resolve_service_port(&state, "bgustserver", state.bgustserver_port)
    } else if path.starts_with("/v1/swarm") {
        resolve_service_port(&state, "bgustswarm", 5006)
    } else if path.starts_with("/v1/algorithms") {
        resolve_service_port(&state, "bgustalgorithms", 8088)
    } else if path.starts_with("/v1/scraper") {
        resolve_service_port(&state, "bgustscraper", 5002)
    } else if path.starts_with("/v1/crawler") {
        resolve_service_port(&state, "bgustcrawler", 5004)
    } else if path.starts_with("/v1/engineer") {
        resolve_service_port(&state, "bgustengineer", 5007)
    } else if path.starts_with("/v1/trainer") {
        resolve_service_port(&state, "bgusttrainer", 5008)
    } else if path.starts_with("/v1/simulator") {
        resolve_service_port(&state, "bgustsimulator", 8002)
    } else if path.starts_with("/v1/readimg") {
        resolve_service_port(&state, "bgustreadimg", 5009)
    } else if path.starts_with("/v1/down") {
        resolve_service_port(&state, "bgustdown", 5010)
    } else {
        return Err(StatusCode::NOT_FOUND);
    };

    // 1. Resolve Multi-tenancy Context & Real JWT Verification
    let (tenant_id, user_id) = extract_auth_context(req.headers())?;

    // Inject headers
    req.headers_mut().insert(
        "X-Bgust-Tenant-ID",
        HeaderValue::from_str(&tenant_id).map_err(|_| StatusCode::BAD_REQUEST)?,
    );
    req.headers_mut().insert(
        "X-Bgust-User-ID",
        HeaderValue::from_str(&user_id).map_err(|_| StatusCode::BAD_REQUEST)?,
    );

    // 2. Build target URI
    let target_uri = if query.is_empty() {
        format!("http://127.0.0.1:{}{}", target_port, path)
    } else {
        format!("http://127.0.0.1:{}{}?{}", target_port, path, query)
    };

    // 3. Forward request using reqwest Client
    let method = req.method().clone();
    let mut client_req = state.http_client.request(
        reqwest::Method::from_bytes(method.as_str().as_bytes()).map_err(|_| StatusCode::BAD_REQUEST)?,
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
                axum::http::header::HeaderName::from_bytes(key.as_str().as_bytes())
                    .map_err(|_| StatusCode::BAD_GATEWAY)?,
                HeaderValue::from_bytes(val.as_ref())
                    .map_err(|_| StatusCode::BAD_GATEWAY)?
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

fn resolve_service_port(state: &AppState, name: &str, default_port: u16) -> u16 {
    if let Ok(Some(reg)) = state.registry.get(name) {
        if let Some(port_str) = reg.base_url.split(':').last() {
            if let Ok(p) = port_str.parse::<u16>() {
                return p;
            }
        }
    }
    default_port
}

/// Extracts the tenant/user context from a validated bearer token.
///
/// There is no anonymous fallback: a missing, malformed or invalid
/// `Authorization: Bearer <jwt>` header is rejected with `401 Unauthorized`.
fn extract_auth_context(headers: &axum::http::HeaderMap) -> Result<(String, String), StatusCode> {
    let auth_str = headers
        .get(axum::http::header::AUTHORIZATION)
        .ok_or(StatusCode::UNAUTHORIZED)?
        .to_str()
        .map_err(|_| StatusCode::UNAUTHORIZED)?;

    let token = auth_str
        .strip_prefix("Bearer ")
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .ok_or(StatusCode::UNAUTHORIZED)?;

    // Validate JWT token using bgust-common validation
    let claims = validate_jwt(token).map_err(|_| StatusCode::UNAUTHORIZED)?;

    Ok((claims.sub.clone(), claims.sub))
}

/// Returns true when the container management API is explicitly enabled.
fn docker_api_enabled() -> bool {
    std::env::var(DOCKER_API_ENV).ok().as_deref() == Some("true")
}

/// Returns the configured image allowlist (empty when `BGUST_ALLOWED_DOCKER_IMAGES` is unset).
fn allowed_docker_images() -> Vec<String> {
    std::env::var(ALLOWED_IMAGES_ENV)
        .unwrap_or_default()
        .split(',')
        .map(|image| image.trim().to_string())
        .filter(|image| !image.is_empty())
        .collect()
}

/// Returns true when `image` is present in the allowlist.
///
/// An empty allowlist rejects every image.
fn is_allowed_image(image: &str, allowed: &[String]) -> bool {
    !allowed.is_empty() && allowed.iter().any(|candidate| candidate == image)
}

/// Returns true when `name` matches `^[a-zA-Z0-9][a-zA-Z0-9_.-]{1,63}$`.
fn is_valid_container_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    if bytes.len() < 2 || bytes.len() > 64 {
        return false;
    }
    if !bytes[0].is_ascii_alphanumeric() {
        return false;
    }
    bytes[1..]
        .iter()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(*byte, b'_' | b'.' | b'-'))
}

#[utoipa::path(
    post,
    path = "/v1/jobs/containers",
    request_body = CreateContainerRequest,
    responses(
        (status = 200, description = "Container job started successfully", body = Value),
        (status = 400, description = "Invalid container name", body = String),
        (status = 403, description = "Docker API disabled or image not in the allowlist", body = String),
        (status = 500, description = "Docker API failure or connection error")
    ),
    tag = "Container Management"
)]
pub async fn create_container_job(
    Json(payload): Json<CreateContainerRequest>,
) -> Result<Json<Value>, (StatusCode, String)> {
    if !docker_api_enabled() {
        return Err((
            StatusCode::FORBIDDEN,
            format!("Docker API is disabled: set {}=true to enable container management", DOCKER_API_ENV),
        ));
    }

    if !is_valid_container_name(&payload.name) {
        return Err((
            StatusCode::BAD_REQUEST,
            format!("Invalid container name: '{}'", payload.name),
        ));
    }

    let allowed_images = allowed_docker_images();
    if !is_allowed_image(&payload.image, &allowed_images) {
        return Err((
            StatusCode::FORBIDDEN,
            format!("Image '{}' is not allowed by {}", payload.image, ALLOWED_IMAGES_ENV),
        ));
    }

    let docker = Docker::connect_with_local_defaults()
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, format!("Docker connection failed: {:?}", e)))?;

    let options = Some(CreateContainerOptions {
        name: payload.name.as_str(),
        platform: None,
    });

    let mut labels: HashMap<&str, &str> = HashMap::new();
    labels.insert(MANAGED_BY_LABEL, MANAGED_BY_VALUE);

    let config = Config {
        image: Some(payload.image.as_str()),
        cmd: payload.cmd.as_ref().map(|v| v.iter().map(|s| s.as_str()).collect()),
        env: payload.env.as_ref().map(|v| v.iter().map(|s| s.as_str()).collect()),
        labels: Some(labels),
        host_config: Some(HostConfig {
            memory: Some(CONTAINER_MEMORY_LIMIT_BYTES),
            nano_cpus: Some(CONTAINER_NANO_CPUS),
            ..Default::default()
        }),
        ..Default::default()
    };

    let res = docker.create_container(options, config).await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, format!("Container creation failed: {:?}", e)))?;

    docker.start_container(&res.id, None::<StartContainerOptions<String>>).await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, format!("Container start failed: {:?}", e)))?;

    log_wal_transaction("CREATE_CONTAINER", &res.id, &payload.name).await;

    Ok(Json(serde_json::json!({
        "status": "started",
        "container_id": res.id,
        "name": payload.name
    })))
}

#[utoipa::path(
    delete,
    path = "/v1/jobs/containers/{id}",
    responses(
        (status = 200, description = "Container job stopped and removed successfully", body = Value),
        (status = 403, description = "Docker API disabled or container not managed by bgustforge", body = String),
        (status = 404, description = "Container not found"),
        (status = 500, description = "Docker API failure")
    ),
    tag = "Container Management"
)]
pub async fn delete_container_job(
    Path(container_id): Path<String>,
) -> Result<Json<Value>, (StatusCode, String)> {
    if !docker_api_enabled() {
        return Err((
            StatusCode::FORBIDDEN,
            format!("Docker API is disabled: set {}=true to enable container management", DOCKER_API_ENV),
        ));
    }

    let docker = Docker::connect_with_local_defaults()
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, format!("Docker connection failed: {:?}", e)))?;

    // Only containers created by bgustforge may be stopped/removed through this API.
    let inspected = docker.inspect_container(&container_id, None).await
        .map_err(|e| (StatusCode::NOT_FOUND, format!("Container '{}' not found: {:?}", container_id, e)))?;

    let managed_by = inspected
        .config
        .and_then(|config| config.labels)
        .and_then(|labels| labels.get(MANAGED_BY_LABEL).cloned())
        .unwrap_or_default();

    if managed_by != MANAGED_BY_VALUE {
        return Err((
            StatusCode::FORBIDDEN,
            format!("Container '{}' is not managed by bgustforge: refusing to remove it", container_id),
        ));
    }

    let stop_opts = Some(StopContainerOptions { t: 5 });
    let _ = docker.stop_container(&container_id, stop_opts).await;

    let remove_opts = Some(RemoveContainerOptions {
        force: true,
        ..Default::default()
    });

    docker.remove_container(&container_id, remove_opts).await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, format!("Container removal failed: {:?}", e)))?;

    log_wal_transaction("DELETE_CONTAINER", &container_id, "unknown").await;

    Ok(Json(serde_json::json!({
        "status": "removed",
        "container_id": container_id
    })))
}

async fn log_wal_transaction(action: &str, resource_id: &str, name: &str) {
    let log_line = serde_json::json!({
        "action": action,
        "resource_id": resource_id,
        "name": name
    });

    if let Ok(log_str) = serde_json::to_string(&log_line) {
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
        (status = 200, description = "Validate recipe parameters and produce an execution plan", body = RecipePlan),
        (status = 400, description = "Invalid recipe parameter (e.g. non-positive epochs, negative temperature)")
    ),
    tag = "Forge"
)]
pub async fn forge_plan_recipe(
    Json(req): Json<CreateRecipeRequest>,
) -> Json<RecipePlan> {
    Json(plan_recipe(&req))
}

#[utoipa::path(
    get,
    path = "/v1/forge/stats",
    responses(
        (status = 200, description = "Aggregate statistics across available backbones and adapters", body = Value),
    ),
    tag = "Forge"
)]
pub async fn forge_stats() -> Json<Value> {
    Json(serde_json::to_value(recipe_stats(&[])).unwrap_or_default())
}

#[derive(Debug, Deserialize, Serialize, ToSchema)]
pub struct ChatInferenceRequest {
    pub prompt: String,
    pub model: Option<String>,
}

#[utoipa::path(
    post,
    path = "/v1/inference/chat",
    request_body = ChatInferenceRequest,
    responses(
        (status = 200, description = "Inference generated by the bgustinfer engine", body = Value),
        (status = 502, description = "The bgustinfer engine is unreachable or returned an error", body = String)
    ),
    tag = "Inference Engine"
)]
pub async fn inference_chat_handler(
    State(state): State<AppState>,
    Json(payload): Json<ChatInferenceRequest>,
) -> Result<Json<Value>, (StatusCode, String)> {
    let port = resolve_service_port(&state, "bgustinfer", 8000);
    let target_uri = format!("http://127.0.0.1:{}/v1/chat/completions", port);

    let mut request_body = serde_json::json!({
        "messages": [{ "role": "user", "content": payload.prompt }],
    });
    if let Some(model) = payload.model {
        request_body["model"] = serde_json::json!(model);
    }

    let upstream = state
        .http_client
        .post(&target_uri)
        .json(&request_body)
        .send()
        .await
        .map_err(|e| {
            error!("bgustinfer chat request to {} failed: {:?}", target_uri, e);
            (StatusCode::BAD_GATEWAY, format!("bgustinfer engine unavailable at {}: {}", target_uri, e))
        })?;

    let status = upstream.status();
    if !status.is_success() {
        return Err((
            StatusCode::BAD_GATEWAY,
            format!("bgustinfer engine returned status {}", status),
        ));
    }

    let value: Value = upstream.json().await.map_err(|e| {
        error!("Invalid bgustinfer chat response: {:?}", e);
        (StatusCode::BAD_GATEWAY, format!("Invalid bgustinfer chat response: {}", e))
    })?;

    Ok(Json(value))
}

#[utoipa::path(
    get,
    path = "/v1/inference/cache/stats",
    responses(
        (status = 200, description = "Memory KV blocks and Radix tree stats reported by bgustinfer", body = Value),
        (status = 502, description = "The bgustinfer engine is unreachable or returned an error", body = String)
    ),
    tag = "Inference Engine"
)]
pub async fn inference_cache_stats_handler(
    State(state): State<AppState>,
) -> Result<Json<Value>, (StatusCode, String)> {
    let port = resolve_service_port(&state, "bgustinfer", 8000);
    let target_uri = format!("http://127.0.0.1:{}/v1/infer/stats", port);

    let upstream = state
        .http_client
        .get(&target_uri)
        .send()
        .await
        .map_err(|e| {
            error!("bgustinfer stats request to {} failed: {:?}", target_uri, e);
            (StatusCode::BAD_GATEWAY, format!("bgustinfer engine unavailable at {}: {}", target_uri, e))
        })?;

    let status = upstream.status();
    if !status.is_success() {
        return Err((
            StatusCode::BAD_GATEWAY,
            format!("bgustinfer engine returned status {}", status),
        ));
    }

    let value: Value = upstream.json().await.map_err(|e| {
        error!("Invalid bgustinfer stats response: {:?}", e);
        (StatusCode::BAD_GATEWAY, format!("Invalid bgustinfer stats response: {}", e))
    })?;

    Ok(Json(value))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderMap;
    use axum::http::HeaderValue;

    fn headers_with_authorization(value: &'static str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(axum::http::header::AUTHORIZATION, HeaderValue::from_static(value));
        headers
    }

    #[test]
    fn extract_auth_context_rejects_missing_header() {
        let headers = HeaderMap::new();
        assert_eq!(
            extract_auth_context(&headers).unwrap_err(),
            StatusCode::UNAUTHORIZED
        );
    }

    #[test]
    fn extract_auth_context_rejects_malformed_header() {
        let headers = headers_with_authorization("Basic dXNlcjpwYXNz");
        assert_eq!(
            extract_auth_context(&headers).unwrap_err(),
            StatusCode::UNAUTHORIZED
        );
    }

    #[test]
    fn extract_auth_context_rejects_empty_bearer_token() {
        let headers = headers_with_authorization("Bearer ");
        assert_eq!(
            extract_auth_context(&headers).unwrap_err(),
            StatusCode::UNAUTHORIZED
        );
    }

    #[test]
    fn extract_auth_context_rejects_invalid_token() {
        let headers = headers_with_authorization("Bearer not-a-valid-jwt");
        assert_eq!(
            extract_auth_context(&headers).unwrap_err(),
            StatusCode::UNAUTHORIZED
        );
    }

    #[test]
    fn image_allowlist_rejects_unlisted_and_empty_allowlists() {
        let allowed = vec!["alpine:3.19".to_string(), "busybox:latest".to_string()];
        assert!(is_allowed_image("alpine:3.19", &allowed));
        assert!(is_allowed_image("busybox:latest", &allowed));
        assert!(!is_allowed_image("evil:latest", &allowed));
        assert!(!is_allowed_image("alpine:3.19", &[]));
    }

    #[test]
    fn container_name_must_match_docker_naming_rules() {
        assert!(is_valid_container_name("job-1"));
        assert!(is_valid_container_name("a.b_c"));
        assert!(!is_valid_container_name("a"));
        assert!(!is_valid_container_name("-job"));
        assert!(!is_valid_container_name(".job"));
        assert!(!is_valid_container_name("job 1"));
        assert!(!is_valid_container_name("job/1"));
        assert!(!is_valid_container_name(&"a".repeat(65)));
        assert!(is_valid_container_name(&"a".repeat(64)));
    }
}
