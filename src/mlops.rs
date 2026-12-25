// SPDX-License-Identifier: AGPL-3.0-only OR LicenseRef-Commercial
//! Capa MLOps Local-First (D019 Fase 6.1) para el ecosistema B-GUST.
//!
//! Expone el Quality Gate automatico y la gestion de modelos (runs, compare,
//! promote, rollback) montada como router Axum en el mismo proceso, sin
//! microservicio extra, y respaldada por SurrealDB HTTP.
//!
//! Rutas expuestas por [`mlops_router`]:
//! - `GET  /api/mlops/runs`
//! - `GET  /api/mlops/compare`
//! - `POST /api/mlops/models/:name/promote`
//! - `POST /api/mlops/models/:name/rollback`
//!
//! Politica del Quality Gate: el retador debe igualar o superar al campeon
//! vigente en `eval_pass_rate` (mayor o igual) y en `perplexity` (menor o
//! igual). Codigos de error:
//! - `404`: el modelo retador no tiene evaluacion registrada.
//! - `409`: conflicto de estado (promocion sobre el campeon vigente o
//!   rollback sin campeon previo en el historial).
//! - `422`: el retador no cumple el Quality Gate.
//!
//! Configuracion por entorno (nunca rutas hardcoded): `SURREALDB_ENDPOINT`,
//! `SURREAL_NAMESPACE`, `SURREAL_DATABASE`, `SURREALDB_TOKEN`.

use axum::response::IntoResponse;
use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// Tabla de corridas de entrenamiento/evaluacion (D019: mlops_run).
pub const RUNS_TABLE: &str = "mlops_run";
/// Tabla de evaluaciones por modelo (pass_rate y perplexity).
pub const EVALS_TABLE: &str = "mlops_eval";
/// Tabla de campeon vigente (un solo registro).
pub const CHAMPION_TABLE: &str = "mlops_champion";
/// Historial de campeones para rollback.
pub const CHAMPION_HISTORY_TABLE: &str = "mlops_champion_history";

pub const MLOPS_RUNS_PATH: &str = "/api/mlops/runs";
pub const MLOPS_COMPARE_PATH: &str = "/api/mlops/compare";
pub const MLOPS_PROMOTE_PATH: &str = "/api/mlops/models/:name/promote";
pub const MLOPS_ROLLBACK_PATH: &str = "/api/mlops/models/:name/rollback";

// ---------------------------------------------------------------------------
// Quality Gate (logica pura, testeable offline)
// ---------------------------------------------------------------------------

/// Evaluacion de un modelo: pass_rate del eval y perplexity (menor es mejor).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelEval {
    pub model: String,
    pub eval_pass_rate: f64,
    pub perplexity: f64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GateFailure {
    PassRateBelowChampion,
    PerplexityAboveChampion,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GateDecision {
    Pass,
    Fail(Vec<GateFailure>),
}

/// Quality Gate automatico: el retador se promueve solo si iguala o supera
/// al campeon en pass_rate (>=) y en perplexity (<=). NaN nunca pasa.
pub fn evaluate_quality_gate(champion: &ModelEval, challenger: &ModelEval) -> GateDecision {
    let mut failures = Vec::new();
    if !(challenger.eval_pass_rate >= champion.eval_pass_rate) {
        failures.push(GateFailure::PassRateBelowChampion);
    }
    if !(challenger.perplexity <= champion.perplexity) {
        failures.push(GateFailure::PerplexityAboveChampion);
    }
    if failures.is_empty() {
        GateDecision::Pass
    } else {
        GateDecision::Fail(failures)
    }
}

fn gate_failure_labels(champion: &ModelEval, challenger: &ModelEval, failures: &[GateFailure]) -> Vec<String> {
    failures
        .iter()
        .map(|failure| match failure {
            GateFailure::PassRateBelowChampion => format!(
                "eval_pass_rate {} inferior al campeon {}",
                challenger.eval_pass_rate, champion.eval_pass_rate
            ),
            GateFailure::PerplexityAboveChampion => format!(
                "perplexity {} superior al campeon {}",
                challenger.perplexity, champion.perplexity
            ),
        })
        .collect()
}

/// Valida un nombre de modelo antes de interpolarlo en SurrealQL (anti-inyeccion).
pub fn validate_model_name(name: &str) -> Result<()> {
    if name.is_empty() {
        bail!("el nombre de modelo no puede estar vacio");
    }
    if name.len() > 64 {
        bail!("el nombre de modelo excede 64 caracteres");
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
    {
        bail!("el nombre de modelo solo admite ASCII alfanumerico, '-', '_' o '.'");
    }
    Ok(())
}

/// Valida el id de registro SurrealDB antes de interpolarlo en un DELETE.
pub fn validated_record_id(id: &str) -> Result<String> {
    let prefix = format!("{CHAMPION_HISTORY_TABLE}:");
    let local = id
        .strip_prefix(&prefix)
        .ok_or_else(|| anyhow!("id de registro inesperado: {id}"))?;
    if local.is_empty() || !local.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        bail!("id de registro inseguro: {id}");
    }
    Ok(id.to_string())
}

// ---------------------------------------------------------------------------
// Errores de la capa MLOps con codigo HTTP explicito
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub struct MlopsError {
    pub status: u16,
    pub message: String,
}

impl MlopsError {
    pub fn not_found(message: impl Into<String>) -> Self {
        Self { status: 404, message: message.into() }
    }
    pub fn conflict(message: impl Into<String>) -> Self {
        Self { status: 409, message: message.into() }
    }
    pub fn unprocessable(message: impl Into<String>) -> Self {
        Self { status: 422, message: message.into() }
    }
    pub fn internal(message: impl Into<String>) -> Self {
        Self { status: 500, message: message.into() }
    }
}

impl std::fmt::Display for MlopsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "error MLOps (HTTP {}): {}", self.status, self.message)
    }
}

impl std::error::Error for MlopsError {}

fn internal_of(err: anyhow::Error) -> MlopsError {
    MlopsError::internal(err.to_string())
}

// ---------------------------------------------------------------------------
// Backend en memoria (mock para pruebas offline)
// ---------------------------------------------------------------------------

#[derive(Default)]
struct MemoryInner {
    runs: Vec<Value>,
    evals: Vec<ModelEval>,
    champion: Option<ModelEval>,
    history: Vec<ModelEval>,
}

/// Store in-memory: mock HTTP/in-memory para pruebas offline del gate y rollback.
#[derive(Default)]
pub struct InMemoryMlopsStore {
    inner: Mutex<MemoryInner>,
}

impl InMemoryMlopsStore {
    pub fn new() -> Self {
        Self { inner: Mutex::new(MemoryInner::default()) }
    }

    /// Registra una corrida de mlops_run.
    pub fn add_run(&self, run: Value) {
        self.lock().runs.push(run);
    }

    /// Registra una evaluacion (la mas reciente queda al final).
    pub fn add_eval(&self, eval: ModelEval) {
        self.lock().evals.push(eval);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, MemoryInner> {
        self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

// ---------------------------------------------------------------------------
// Cliente SurrealDB HTTP (transporte real, helpers puros testeables)
// ---------------------------------------------------------------------------

/// Cliente HTTP hacia SurrealDB (`POST /sql` con SurrealQL).
#[derive(Debug, Clone)]
pub struct SurrealDbClient {
    endpoint: String,
    namespace: String,
    database: String,
    token: Option<String>,
    basic_user: Option<String>,
    basic_pass: Option<String>,
}

impl SurrealDbClient {
    /// Construye el cliente desde variables de entorno; sin endpoint declarado
    /// falla rapido en vez de caer a una ruta hardcoded.
    pub fn from_env() -> Result<Self> {
        let endpoint = std::env::var("SURREALDB_ENDPOINT")
            .map_err(|_| anyhow!("SURREALDB_ENDPOINT no esta definido; no se asume ninguna ruta por defecto"))?
            .trim_end_matches('/')
            .to_string();
        let namespace = std::env::var("SURREAL_NAMESPACE")
            .or_else(|_| std::env::var("SURREALDB_NS"))
            .unwrap_or_else(|_| "bgust".to_string());
        let database = std::env::var("SURREAL_DATABASE")
            .or_else(|_| std::env::var("SURREALDB_DB"))
            .unwrap_or_else(|_| "ecosystem".to_string());
        let token = std::env::var("SURREALDB_TOKEN")
            .ok()
            .filter(|t| !t.trim().is_empty());
        let basic_user = std::env::var("SURREALDB_USER")
            .ok()
            .filter(|u| !u.trim().is_empty());
        let basic_pass = std::env::var("SURREALDB_PASS").ok();
        Ok(Self { endpoint, namespace, database, token, basic_user, basic_pass })
    }

    /// Ejecuta SurrealQL sobre el endpoint HTTP declarado (asegurando tablas D019 en SurrealDB v3).
    pub async fn execute_sql(&self, query: &str) -> Result<Vec<Value>> {
        let client = reqwest::Client::builder().timeout(std::time::Duration::from_secs(30)).build().context("creando cliente HTTP SurrealDB")?;
        let url = format!("{}/sql", self.endpoint);
        let full_query = format!(
            "DEFINE TABLE IF NOT EXISTS {RUNS_TABLE}; DEFINE TABLE IF NOT EXISTS {EVALS_TABLE}; DEFINE TABLE IF NOT EXISTS {CHAMPION_TABLE}; DEFINE TABLE IF NOT EXISTS {CHAMPION_HISTORY_TABLE}; {query}"
        );
        let mut request = client
            .post(&url)
            .header("surreal-ns", &self.namespace)
            .header("surreal-db", &self.database)
            .header("accept", "application/json")
            .body(full_query);
        if let Some(token) = &self.token {
            request = request.bearer_auth(token);
        } else if let Some(user) = &self.basic_user {
            request = request.basic_auth(user, self.basic_pass.as_deref());
        }
        let response = request
            .send()
            .await
            .context("llamada a SurrealDB /sql (esta la infraestructura levantada? ejecuta `bgustcli up`)")?;
        let status = response.status();
        let text = response.text().await.context("leyendo respuesta SurrealDB /sql")?;
        if !status.is_success() {
            bail!("SurrealDB /sql fallo ({status}): {text}");
        }
        let body: Value = serde_json::from_str(&text).context("decodificando JSON de SurrealDB /sql")?;
        parse_surreal_result(&body)
    }

    pub async fn list_runs(&self) -> Result<Vec<Value>> {
        self.execute_sql(&sql_list_runs()).await
    }

    pub async fn list_evals(&self) -> Result<Vec<ModelEval>> {
        let rows = self.execute_sql(&sql_list_evals()).await?;
        Ok(rows.iter().filter_map(eval_from_row).collect())
    }

    pub async fn get_eval(&self, model: &str) -> Result<Option<ModelEval>> {
        let query = sql_get_eval(model)?;
        let rows = self.execute_sql(&query).await?;
        Ok(rows.first().and_then(eval_from_row))
    }

    pub async fn get_champion(&self) -> Result<Option<ModelEval>> {
        let rows = self.execute_sql(&sql_get_champion()).await?;
        Ok(rows.first().and_then(eval_from_row))
    }

    pub async fn set_champion(&self, eval: &ModelEval) -> Result<()> {
        let query = sql_set_champion(eval)?;
        self.execute_sql(&query).await?;
        Ok(())
    }

    pub async fn push_history(&self, eval: &ModelEval) -> Result<()> {
        let query = sql_push_history(eval)?;
        self.execute_sql(&query).await?;
        Ok(())
    }

    pub async fn pop_history(&self) -> Result<Option<ModelEval>> {
        let rows = self.execute_sql(&sql_pop_last_history()).await?;
        let Some(row) = rows.into_iter().next() else {
            return Ok(None);
        };
        let id = row
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("fila de historial sin id"))?;
        self.execute_sql(&sql_delete_history_record(id)?).await?;
        Ok(eval_from_row(&row))
    }
}

/// Parsea la respuesta SurrealDB HTTP: arreglo de sentencias con `status`,
/// `result` y `detail`. La primera sentencia con status distinto de OK falla.
pub fn parse_surreal_result(body: &Value) -> Result<Vec<Value>> {
    let statements = body
        .as_array()
        .ok_or_else(|| anyhow!("la respuesta de SurrealDB no es un arreglo JSON"))?;
    let mut rows = Vec::new();
    for statement in statements {
        let status = statement.get("status").and_then(Value::as_str).unwrap_or_default();
        if status != "OK" {
            let detail = statement
                .get("detail")
                .and_then(Value::as_str)
                .or_else(|| statement.get("result").and_then(Value::as_str))
                .unwrap_or("error desconocido de SurrealDB");
            bail!("sentencia SurrealDB fallo ({status}): {detail}");
        }
        if let Some(result) = statement.get("result") {
            match result.as_array() {
                Some(items) => rows.extend(items.iter().cloned()),
                None if result.is_null() => {}
                None => rows.push(result.clone()),
            }
        }
    }
    Ok(rows)
}

/// Extrae una evaluacion de una fila SurrealDB.
pub fn eval_from_row(row: &Value) -> Option<ModelEval> {
    let model = row.get("model").and_then(Value::as_str)?;
    let eval_pass_rate = row.get("eval_pass_rate").and_then(Value::as_f64)?;
    let perplexity = row.get("perplexity").and_then(Value::as_f64)?;
    Some(ModelEval { model: model.to_string(), eval_pass_rate, perplexity })
}

pub fn sql_list_runs() -> String {
    format!("SELECT * FROM {RUNS_TABLE} ORDER BY started_at DESC LIMIT 200;")
}

pub fn sql_list_evals() -> String {
    format!("SELECT * FROM {EVALS_TABLE} ORDER BY created_at DESC LIMIT 100;")
}

pub fn sql_get_eval(model: &str) -> Result<String> {
    validate_model_name(model)?;
    Ok(format!(
        "SELECT * FROM {EVALS_TABLE} WHERE model = '{model}' ORDER BY created_at DESC LIMIT 1;"
    ))
}

pub fn sql_get_champion() -> String {
    format!("SELECT * FROM {CHAMPION_TABLE} LIMIT 1;")
}

pub fn sql_set_champion(eval: &ModelEval) -> Result<String> {
    validate_model_name(&eval.model)?;
    Ok(format!(
        "DELETE {CHAMPION_TABLE}; CREATE {CHAMPION_TABLE} SET model = '{}', eval_pass_rate = {:?}, perplexity = {:?}, promoted_at = time::now();",
        eval.model, eval.eval_pass_rate, eval.perplexity
    ))
}

pub fn sql_push_history(eval: &ModelEval) -> Result<String> {
    validate_model_name(&eval.model)?;
    Ok(format!(
        "CREATE {CHAMPION_HISTORY_TABLE} SET model = '{}', eval_pass_rate = {:?}, perplexity = {:?}, archived_at = time::now();",
        eval.model, eval.eval_pass_rate, eval.perplexity
    ))
}

pub fn sql_pop_last_history() -> String {
    format!("SELECT * FROM {CHAMPION_HISTORY_TABLE} ORDER BY archived_at DESC LIMIT 1;")
}

pub fn sql_delete_history_record(id: &str) -> Result<String> {
    let id = validated_record_id(id)?;
    Ok(format!("DELETE {id};"))
}

// ---------------------------------------------------------------------------
// Backend unificado (memoria para pruebas, SurrealDB en produccion)
// ---------------------------------------------------------------------------

/// Backend MLOps: memoria (mock offline) o SurrealDB HTTP.
pub enum MlopsBackend {
    Memory(InMemoryMlopsStore),
    Surreal(SurrealDbClient),
}

impl MlopsBackend {
    /// Backend de produccion: SurrealDB configurado por entorno.
    pub fn surreal_from_env() -> Result<Self> {
        Ok(MlopsBackend::Surreal(SurrealDbClient::from_env()?))
    }

    /// Mock in-memory para pruebas offline.
    pub fn memory() -> Self {
        MlopsBackend::Memory(InMemoryMlopsStore::new())
    }

    pub fn add_run(&self, run: Value) {
        if let MlopsBackend::Memory(store) = self {
            store.add_run(run);
        }
    }

    pub fn add_eval(&self, eval: ModelEval) {
        if let MlopsBackend::Memory(store) = self {
            store.add_eval(eval);
        }
    }

    /// Corridas registradas, mas recientes primero.
    pub async fn list_runs(&self) -> Result<Vec<Value>> {
        match self {
            MlopsBackend::Memory(store) => {
                let mut runs = store.lock().runs.clone();
                runs.reverse();
                Ok(runs)
            }
            MlopsBackend::Surreal(client) => client.list_runs().await,
        }
    }

    /// Evaluaciones, mas recientes primero.
    pub async fn latest_evals(&self) -> Result<Vec<ModelEval>> {
        match self {
            MlopsBackend::Memory(store) => {
                let mut evals = store.lock().evals.clone();
                evals.reverse();
                Ok(evals)
            }
            MlopsBackend::Surreal(client) => client.list_evals().await,
        }
    }

    pub async fn get_eval(&self, model: &str) -> Result<Option<ModelEval>> {
        validate_model_name(model)?;
        match self {
            MlopsBackend::Memory(store) => Ok(store
                .lock()
                .evals
                .iter()
                .rev()
                .find(|e| e.model == model)
                .cloned()),
            MlopsBackend::Surreal(client) => client.get_eval(model).await,
        }
    }

    pub async fn get_champion(&self) -> Result<Option<ModelEval>> {
        match self {
            MlopsBackend::Memory(store) => Ok(store.lock().champion.clone()),
            MlopsBackend::Surreal(client) => client.get_champion().await,
        }
    }

    pub async fn set_champion(&self, eval: &ModelEval) -> Result<()> {
        match self {
            MlopsBackend::Memory(store) => {
                store.lock().champion = Some(eval.clone());
                Ok(())
            }
            MlopsBackend::Surreal(client) => client.set_champion(eval).await,
        }
    }

    pub async fn push_history(&self, eval: &ModelEval) -> Result<()> {
        match self {
            MlopsBackend::Memory(store) => {
                store.lock().history.push(eval.clone());
                Ok(())
            }
            MlopsBackend::Surreal(client) => client.push_history(eval).await,
        }
    }

    /// Recupera y elimina el ultimo campeon archivado (rollback).
    pub async fn pop_history(&self) -> Result<Option<ModelEval>> {
        match self {
            MlopsBackend::Memory(store) => Ok(store.lock().history.pop()),
            MlopsBackend::Surreal(client) => client.pop_history().await,
        }
    }
}

// ---------------------------------------------------------------------------
// Logica de servicio (pura sobre el backend, testeable offline)
// ---------------------------------------------------------------------------

/// Respuesta de `GET /api/mlops/runs`.
pub async fn list_runs_response(store: &MlopsBackend) -> Result<Value, MlopsError> {
    let runs = store.list_runs().await.map_err(internal_of)?;
    let count = runs.len();
    Ok(json!({ "runs": runs, "count": count }))
}

/// Respuesta de `GET /api/mlops/compare` con el Quality Gate evaluado.
///
/// `challenger` opcional: si se omite se toma la evaluacion mas reciente que
/// no sea el campeon vigente.
pub async fn compare_response(
    store: &MlopsBackend,
    challenger_name: Option<&str>,
) -> Result<Value, MlopsError> {
    let champion = store.get_champion().await.map_err(internal_of)?;
    let challenger = match challenger_name {
        Some(name) => {
            if let Err(err) = validate_model_name(name) {
                return Err(MlopsError::unprocessable(err.to_string()));
            }
            store
                .get_eval(name)
                .await
                .map_err(internal_of)?
                .ok_or_else(|| MlopsError::not_found(format!("sin evaluacion registrada para el modelo {name}")))?
        }
        None => {
            let evals = store.latest_evals().await.map_err(internal_of)?;
            let challenger = match &champion {
                Some(current) => evals.into_iter().find(|e| e.model != current.model),
                None => evals.into_iter().next(),
            };
            challenger.ok_or_else(|| {
                MlopsError::not_found("sin evaluaciones de retador para comparar")
            })?
        }
    };
    let (gate, failures) = match &champion {
        Some(current) => match evaluate_quality_gate(current, &challenger) {
            GateDecision::Pass => ("pass".to_string(), Vec::new()),
            GateDecision::Fail(items) => (
                "fail".to_string(),
                gate_failure_labels(current, &challenger, &items),
            ),
        },
        None => ("no_champion_to_compare".to_string(), Vec::new()),
    };
    Ok(json!({
        "champion": champion,
        "challenger": challenger,
        "gate": gate,
        "failures": failures,
    }))
}

/// Respuesta de `POST /api/mlops/models/:name/promote`.
///
/// Primera promocion (sin campeon vigente) no pasa por el gate; el resto
/// exige superar o igualar al campeon (422 si no cumple, 409 si el nombre ya
/// es el campeon vigente).
pub async fn promote_response(store: &MlopsBackend, name: &str) -> Result<Value, MlopsError> {
    if let Err(err) = validate_model_name(name) {
        return Err(MlopsError::unprocessable(err.to_string()));
    }
    let challenger = store
        .get_eval(name)
        .await
        .map_err(internal_of)?
        .ok_or_else(|| MlopsError::not_found(format!("sin evaluacion registrada para el modelo {name}")))?;
    let champion = store.get_champion().await.map_err(internal_of)?;
    if let Some(current) = &champion {
        if current.model == challenger.model {
            return Err(MlopsError::conflict(format!(
                "{name} ya es el campeon vigente"
            )));
        }
        match evaluate_quality_gate(current, &challenger) {
            GateDecision::Pass => {}
            GateDecision::Fail(failures) => {
                let labels = gate_failure_labels(current, &challenger, &failures);
                return Err(MlopsError::unprocessable(format!(
                    "quality gate rechazo {name}: {}",
                    labels.join("; ")
                )));
            }
        }
        store.push_history(current).await.map_err(internal_of)?;
    }
    store.set_champion(&challenger).await.map_err(internal_of)?;
    let previous = champion.map(|c| c.model);
    Ok(json!({
        "promoted": challenger.model,
        "gate": "pass",
        "previous_champion": previous,
    }))
}

/// Respuesta de `POST /api/mlops/models/:name/rollback` (409 sin historial).
pub async fn rollback_response(store: &MlopsBackend) -> Result<Value, MlopsError> {
    let previous = store
        .pop_history()
        .await
        .map_err(internal_of)?
        .ok_or_else(|| {
            MlopsError::conflict("rollback sin campeon previo en el historial")
        })?;
    store.set_champion(&previous).await.map_err(internal_of)?;
    Ok(json!({
        "rolled_back_to": previous.model,
        "eval_pass_rate": previous.eval_pass_rate,
        "perplexity": previous.perplexity,
    }))
}

// ---------------------------------------------------------------------------
// Router Axum (mismo proceso, sin microservicio extra)
// ---------------------------------------------------------------------------

fn to_response(result: Result<Value, MlopsError>) -> axum::response::Response {
    match result {
        Ok(value) => axum::Json(value).into_response(),
        Err(err) => {
            let status = axum::http::StatusCode::from_u16(err.status)
                .unwrap_or(axum::http::StatusCode::INTERNAL_SERVER_ERROR);
            (status, axum::Json(json!({ "error": err.message, "status": err.status })))
                .into_response()
        }
    }
}

async fn list_runs_handler(
    axum::extract::State(store): axum::extract::State<Arc<MlopsBackend>>,
) -> axum::response::Response {
    to_response(list_runs_response(store.as_ref()).await)
}

async fn compare_handler(
    axum::extract::State(store): axum::extract::State<Arc<MlopsBackend>>,
    axum::extract::Query(params): axum::extract::Query<HashMap<String, String>>,
) -> axum::response::Response {
    to_response(compare_response(store.as_ref(), params.get("challenger").map(String::as_str)).await)
}

async fn promote_handler(
    axum::extract::State(store): axum::extract::State<Arc<MlopsBackend>>,
    axum::extract::Path(name): axum::extract::Path<String>,
) -> axum::response::Response {
    to_response(promote_response(store.as_ref(), &name).await)
}

async fn rollback_handler(
    axum::extract::State(store): axum::extract::State<Arc<MlopsBackend>>,
) -> axum::response::Response {
    to_response(rollback_response(store.as_ref()).await)
}

/// Router Axum de la capa MLOps; se monta en el proceso servidor vigente.
pub fn mlops_router(store: Arc<MlopsBackend>) -> axum::Router {
    axum::Router::new()
        .route(MLOPS_RUNS_PATH, axum::routing::get(list_runs_handler))
        .route(MLOPS_COMPARE_PATH, axum::routing::get(compare_handler))
        .route(MLOPS_PROMOTE_PATH, axum::routing::post(promote_handler))
        .route(MLOPS_ROLLBACK_PATH, axum::routing::post(rollback_handler))
        .with_state(store)
}

/// Sirve el router MLOps en el puerto explicito indicado (local-first).
pub async fn serve(port: u16) -> Result<()> {
    let backend = MlopsBackend::surreal_from_env()?;
    let app = mlops_router(Arc::new(backend));
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let listener = tokio::net::TcpListener::bind(addr).await?;
    println!("-> router MLOps escuchando en el puerto {port}");
    axum::serve(listener, app).await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Unit tests offline (mock in-memory + respuestas SurrealDB simuladas)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn eval(model: &str, pass_rate: f64, perplexity: f64) -> ModelEval {
        ModelEval { model: model.to_string(), eval_pass_rate: pass_rate, perplexity }
    }

    #[test]
    fn quality_gate_pasa_cuando_el_retador_iguala_o_supera() {
        assert_eq!(
            evaluate_quality_gate(&eval("champ", 0.9, 10.0), &eval("chall", 0.9, 10.0)),
            GateDecision::Pass
        );
        assert_eq!(
            evaluate_quality_gate(&eval("champ", 0.9, 10.0), &eval("chall", 0.95, 8.5)),
            GateDecision::Pass
        );
    }

    #[test]
    fn quality_gate_falla_por_pass_rate() {
        assert_eq!(
            evaluate_quality_gate(&eval("champ", 0.9, 10.0), &eval("chall", 0.89, 8.0)),
            GateDecision::Fail(vec![GateFailure::PassRateBelowChampion])
        );
    }

    #[test]
    fn quality_gate_falla_por_perplexity() {
        assert_eq!(
            evaluate_quality_gate(&eval("champ", 0.9, 10.0), &eval("chall", 0.95, 10.1)),
            GateDecision::Fail(vec![GateFailure::PerplexityAboveChampion])
        );
    }

    #[test]
    fn quality_gate_falla_por_ambos_y_nan_nunca_pasa() {
        assert_eq!(
            evaluate_quality_gate(&eval("champ", 0.9, 10.0), &eval("chall", 0.5, 12.0)),
            GateDecision::Fail(vec![
                GateFailure::PassRateBelowChampion,
                GateFailure::PerplexityAboveChampion
            ])
        );
        assert_eq!(
            evaluate_quality_gate(&eval("champ", 0.9, 10.0), &eval("chall", f64::NAN, f64::NAN)),
            GateDecision::Fail(vec![
                GateFailure::PassRateBelowChampion,
                GateFailure::PerplexityAboveChampion
            ])
        );
    }

    #[test]
    fn validate_model_name_rechaza_vacio_inyeccion_y_largo() {
        assert!(validate_model_name("").is_err());
        assert!(validate_model_name("model'; DELETE *;").is_err());
        assert!(validate_model_name(&"a".repeat(65)).is_err());
        assert!(validate_model_name("bgust-base_0.1").is_ok());
    }

    #[test]
    fn validated_record_id_rechaza_ids_ajenos_o_inseguros() {
        let safe = format!("{CHAMPION_HISTORY_TABLE}:abc_123");
        assert!(validated_record_id(&safe).is_ok());
        assert!(validated_record_id("other_table:abc").is_err());
        let injection = format!("{CHAMPION_HISTORY_TABLE}:x'; DELETE *;");
        assert!(validated_record_id(&injection).is_err());
    }

    #[tokio::test]
    async fn primera_promocion_sin_campeon_pasa_sin_gate() {
        let store = MlopsBackend::memory();
        store.add_eval(eval("base", 0.8, 12.0));
        let response = promote_response(&store, "base").await.unwrap();
        assert_eq!(response["promoted"], "base");
        assert_eq!(response["previous_champion"], Value::Null);
        let champion = store.get_champion().await.unwrap().unwrap();
        assert_eq!(champion.model, "base");
    }

    #[tokio::test]
    async fn promote_rechaza_retador_mas_debil_con_422() {
        let store = MlopsBackend::memory();
        store.add_eval(eval("champ", 0.9, 10.0));
        store.add_eval(eval("weak", 0.85, 12.0));
        promote_response(&store, "champ").await.unwrap();
        let error = promote_response(&store, "weak").await.unwrap_err();
        assert_eq!(error.status, 422);
        assert!(error.message.contains("quality gate rechazo weak"));
    }

    #[tokio::test]
    async fn promote_acepta_retador_mas_fuerte_y_archiva_al_campeon() {
        let store = MlopsBackend::memory();
        store.add_eval(eval("champ", 0.9, 10.0));
        store.add_eval(eval("better", 0.95, 9.0));
        promote_response(&store, "champ").await.unwrap();
        let response = promote_response(&store, "better").await.unwrap();
        assert_eq!(response["previous_champion"], "champ");
        assert_eq!(store.get_champion().await.unwrap().unwrap().model, "better");
        let previous = store.pop_history().await.unwrap().unwrap();
        assert_eq!(previous.model, "champ");
    }

    #[tokio::test]
    async fn promote_conflict_cuando_el_nombre_ya_es_campeon() {
        let store = MlopsBackend::memory();
        store.add_eval(eval("champ", 0.9, 10.0));
        promote_response(&store, "champ").await.unwrap();
        let error = promote_response(&store, "champ").await.unwrap_err();
        assert_eq!(error.status, 409);
    }

    #[tokio::test]
    async fn promote_404_sin_evaluacion() {
        let store = MlopsBackend::memory();
        let error = promote_response(&store, "ghost").await.unwrap_err();
        assert_eq!(error.status, 404);
    }

    #[tokio::test]
    async fn rollback_sin_historial_es_409() {
        let store = MlopsBackend::memory();
        let error = rollback_response(&store).await.unwrap_err();
        assert_eq!(error.status, 409);
    }

    #[tokio::test]
    async fn rollback_restaura_al_campeon_anterior() {
        let store = MlopsBackend::memory();
        store.add_eval(eval("v1", 0.9, 10.0));
        store.add_eval(eval("v2", 0.95, 9.0));
        promote_response(&store, "v1").await.unwrap();
        promote_response(&store, "v2").await.unwrap();
        assert_eq!(store.get_champion().await.unwrap().unwrap().model, "v2");
        let response = rollback_response(&store).await.unwrap();
        assert_eq!(response["rolled_back_to"], "v1");
        assert_eq!(store.get_champion().await.unwrap().unwrap().model, "v1");
        // Segundo rollback: v1 fue el primer campeon, no hay historial previo.
        let error = rollback_response(&store).await.unwrap_err();
        assert_eq!(error.status, 409);
    }

    #[tokio::test]
    async fn compare_reporta_decision_y_fallas_del_gate() {
        let store = MlopsBackend::memory();
        store.add_eval(eval("champ", 0.9, 10.0));
        store.add_eval(eval("weak", 0.85, 12.0));
        promote_response(&store, "champ").await.unwrap();
        let response = compare_response(&store, Some("weak")).await.unwrap();
        assert_eq!(response["champion"]["model"], "champ");
        assert_eq!(response["challenger"]["model"], "weak");
        assert_eq!(response["gate"], "fail");
        assert_eq!(response["failures"].as_array().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn compare_sin_retador_toma_la_evaluacion_reciente_no_campeona() {
        let store = MlopsBackend::memory();
        store.add_eval(eval("champ", 0.9, 10.0));
        store.add_eval(eval("newest", 0.95, 9.0));
        promote_response(&store, "champ").await.unwrap();
        let response = compare_response(&store, None).await.unwrap();
        assert_eq!(response["challenger"]["model"], "newest");
        assert_eq!(response["gate"], "pass");
    }

    #[tokio::test]
    async fn compare_404_para_retador_desconocido() {
        let store = MlopsBackend::memory();
        let error = compare_response(&store, Some("ghost")).await.unwrap_err();
        assert_eq!(error.status, 404);
    }

    #[tokio::test]
    async fn list_runs_cuenta_las_corridas_en_orden_reciente() {
        let store = MlopsBackend::memory();
        assert_eq!(list_runs_response(&store).await.unwrap()["count"], 0);
        store.add_run(json!({ "id": "run_1" }));
        store.add_run(json!({ "id": "run_2" }));
        let response = list_runs_response(&store).await.unwrap();
        assert_eq!(response["count"], 2);
        assert_eq!(response["runs"][0]["id"], "run_2");
    }

    #[tokio::test]
    async fn latest_evals_devuelve_orden_reciente_primero() {
        let store = MlopsBackend::memory();
        store.add_eval(eval("old", 0.8, 12.0));
        store.add_eval(eval("new", 0.9, 10.0));
        let evals = store.latest_evals().await.unwrap();
        assert_eq!(evals[0].model, "new");
        assert_eq!(evals[1].model, "old");
    }

    // ---- mock HTTP: contratos de SurrealQL y parsing de respuestas ----

    #[test]
    fn parse_surreal_result_extrae_filas_de_la_respuesta_simulada() {
        // Respuesta simulada de POST /sql (mock HTTP, sin red).
        let body: Value = serde_json::from_str(
            r#"[{"result":[{"model":"champ","eval_pass_rate":0.9,"perplexity":10.0}],"status":"OK","time":"1ms"}]"#,
        )
        .unwrap();
        let rows = parse_surreal_result(&body).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(eval_from_row(&rows[0]), Some(eval("champ", 0.9, 10.0)));
    }

    #[test]
    fn parse_surreal_result_falla_en_sentencias_erroneas() {
        let body: Value = serde_json::from_str(
            r#"[{"result":[] ,"status":"ERR","detail":"table not found"}]"#,
        )
        .unwrap();
        let error = parse_surreal_result(&body).unwrap_err();
        assert!(error.to_string().contains("table not found"));
    }

    #[test]
    fn sql_queries_usan_las_tablas_d019_y_sanitizan_el_nombre() {
        assert!(sql_list_runs().contains(RUNS_TABLE));
        assert!(sql_list_evals().contains(EVALS_TABLE));
        assert!(sql_get_champion().contains(CHAMPION_TABLE));
        assert!(sql_get_eval("bgust-base").unwrap().contains("'bgust-base'"));
        assert!(sql_get_eval("injection'; DROP TABLE x;").is_err());
        let champion_query = sql_set_champion(&eval("m1", 0.9, 10.0)).unwrap();
        assert!(champion_query.contains(CHAMPION_TABLE));
        assert!(champion_query.contains("time::now()"));
        let history_query = sql_push_history(&eval("m1", 0.9, 10.0)).unwrap();
        assert!(history_query.contains(CHAMPION_HISTORY_TABLE));
        let delete = sql_delete_history_record(&format!("{CHAMPION_HISTORY_TABLE}:abc1")).unwrap();
        assert!(delete.starts_with("DELETE "));
        assert!(sql_delete_history_record("otra:tabla").is_err());
    }

    #[test]
    fn eval_from_row_requiere_todos_los_campos() {
        let row = json!({ "model": "m1", "eval_pass_rate": 0.9 });
        assert!(eval_from_row(&row).is_none());
        let row = json!({ "model": 42, "eval_pass_rate": 0.9, "perplexity": 10.0 });
        assert!(eval_from_row(&row).is_none());
    }
}
