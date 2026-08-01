use bgust_common::forged_backbone::{DistillationRecipe, BackboneFamily};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use utoipa::ToSchema;
use std::collections::HashMap;

#[derive(Debug, Deserialize, Serialize, ToSchema, Clone)]
pub struct CreateRecipeRequest {
    pub teacher_name: String,
    pub student_family: BackboneFamily,
    pub temperature: f32,
    pub epochs: u32,
    pub batch_size: u32,
    pub lr: f32,
    pub adapter_kind: Option<String>,
    pub hybrid_order: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct RecipePlan {
    pub recipe_id: String,
    pub status: String,
    pub teacher: String,
    pub student_family: String,
    pub adapter: Option<String>,
    pub hybrid_order: Option<String>,
    pub estimated_steps: u64,
    pub config: Value,
}

pub fn plan_recipe(req: &CreateRecipeRequest) -> RecipePlan {
    let recipe = DistillationRecipe {
        teacher_name: req.teacher_name.clone(),
        student_family: req.student_family,
        temperature: req.temperature,
        epochs: req.epochs,
        batch_size: req.batch_size,
        lr: req.lr,
    };

    let validated = recipe.validate().is_ok();

    let estimated_steps: u64 = if validated {
        let steps_per_epoch: u64 = 1000 / (req.batch_size as u64).max(1);
        steps_per_epoch * (req.epochs as u64)
    } else {
        0
    };

    RecipePlan {
        recipe_id: generate_id(&req.teacher_name, req.student_family),
        status: if validated { "Planned".to_string() } else { "Invalid".to_string() },
        teacher: req.teacher_name.clone(),
        student_family: req.student_family.as_str().to_string(),
        adapter: req.adapter_kind.clone(),
        hybrid_order: req.hybrid_order.clone(),
        estimated_steps,
        config: json!({
            "temperature": req.temperature,
            "epochs": req.epochs,
            "batch_size": req.batch_size,
            "lr": req.lr,
        }),
    }
}

fn generate_id(teacher: &str, family: BackboneFamily) -> String {
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let suffix: String = teacher.chars().filter(|c| c.is_alphanumeric()).take(8).collect();
    format!("forge_{}_{}_{}", family.as_str().to_lowercase(), suffix, ts)
}

#[derive(Debug, Serialize, ToSchema)]
pub struct AdapterSummary {
    pub kind: String,
    pub source_dim: usize,
    pub target_dim: usize,
    pub fitted: bool,
    pub note: &'static str,
}

pub fn summarise_adapters() -> Vec<AdapterSummary> {
    vec![
        AdapterSummary {
            kind: "Procrustes".into(),
            source_dim: 0,
            target_dim: 0,
            fitted: false,
            note: "Rotación ortogonal entre espacios; preserva distancias entre embeddings alineados",
        },
        AdapterSummary {
            kind: "KMeans".into(),
            source_dim: 0,
            target_dim: 0,
            fitted: false,
            note: "Cuantización de embeddings teacher al espacio del student",
        },
        AdapterSummary {
            kind: "DecisionTree".into(),
            source_dim: 0,
            target_dim: 0,
            fitted: false,
            note: "Proyección simbólica para interpretabilidad",
        },
    ]
}

pub fn list_recipes() -> Value {
    json!({
        "available_backbones": ["Transformer", "SSM", "Hybrid"],
        "available_adapters": ["Procrustes", "KMeans", "DecisionTree"],
        "hybrid_orders": ["Transformer→SSM", "SSM→Transformer"],
        "policy": {
            "local_only": true,
            "runtime_downloads": false,
            "model_directory": "$MODELS_DIR",
        }
    })
}

pub fn recipe_stats(recipes: &[CreateRecipeRequest]) -> HashMap<String, usize> {
    let mut stats: HashMap<String, usize> = HashMap::new();
    for r in recipes {
        *stats.entry(r.student_family.as_str().to_string()).or_insert(0) += 1;
        if let Some(a) = &r.adapter_kind {
            *stats.entry(format!("adapter:{}", a)).or_insert(0) += 1;
        }
        if let Some(h) = &r.hybrid_order {
            *stats.entry(format!("hybrid:{}", h)).or_insert(0) += 1;
        }
    }
    stats
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> CreateRecipeRequest {
        CreateRecipeRequest {
            teacher_name: "bert-legal".into(),
            student_family: BackboneFamily::SSM,
            temperature: 2.0,
            epochs: 3,
            batch_size: 16,
            lr: 1e-4,
            adapter_kind: Some("Procrustes".into()),
            hybrid_order: Some("Transformer→SSM".into()),
        }
    }

    #[test]
    fn plan_valid_recipe() {
        let p = plan_recipe(&sample());
        assert_eq!(p.status, "Planned");
        assert!(p.estimated_steps > 0);
        assert!(p.recipe_id.starts_with("forge_ssm_"));
        assert_eq!(p.student_family, "SSM");
    }

    #[test]
    fn plan_invalid_recipe_zero_epochs() {
        let mut r = sample();
        r.epochs = 0;
        let p = plan_recipe(&r);
        assert_eq!(p.status, "Invalid");
        assert_eq!(p.estimated_steps, 0);
    }

    #[test]
    fn plan_invalid_recipe_negative_temperature() {
        let mut r = sample();
        r.temperature = -1.0;
        let p = plan_recipe(&r);
        assert_eq!(p.status, "Invalid");
    }

    #[test]
    fn summarise_adapters_returns_three() {
        let list = summarise_adapters();
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].kind, "Procrustes");
    }

    #[test]
    fn list_recipes_payload_keys() {
        let v = list_recipes();
        assert!(v.get("available_backbones").is_some());
        assert!(v.get("available_adapters").is_some());
        assert!(v.get("hybrid_orders").is_some());
        assert!(v["policy"]["local_only"].as_bool().unwrap_or(false));
    }

    #[test]
    fn recipe_stats_counts() {
        let rs = vec![sample(), sample()];
        let s = recipe_stats(&rs);
        assert_eq!(s.get("SSM").copied().unwrap_or(0), 2);
        assert_eq!(s.get("adapter:Procrustes").copied().unwrap_or(0), 2);
        assert_eq!(s.get("hybrid:Transformer→SSM").copied().unwrap_or(0), 2);
    }
}
