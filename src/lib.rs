pub mod dashboard;
pub mod forge;
pub mod gateway;
pub mod mlops;
pub mod paged_kv_cache;
pub mod radix_attention;

#[derive(Clone)]
pub struct AppState {
    pub bgustflow_port: u16,
    pub bgustserver_port: u16,
    pub registry: bgust_common::registry::RegistryStore,
    pub http_client: reqwest::Client,
}
