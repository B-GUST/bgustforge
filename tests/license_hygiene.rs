// SPDX-License-Identifier: AGPL-3.0-only OR LicenseRef-Commercial
//! Guardas de higiene de licencia (D019 Fase 0.3/0.4): doble licencia
//! AGPL-3.0 / comercial, SPDX en Cargo.toml, archivos NOTICE y
//! COMMERCIAL_LICENSE.md, y cero rutas hardcoded en la capa MLOps.

use std::fs;
use std::path::PathBuf;

const SPDX_DUAL: &str = "AGPL-3.0-only OR LicenseRef-Commercial";

fn workspace_file(relative: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(relative)
}

fn read(relative: &str) -> String {
    fs::read_to_string(workspace_file(relative))
        .unwrap_or_else(|err| panic!("no se pudo leer {relative}: {err}"))
}

#[test]
fn cargo_toml_declara_spdx_dual() {
    let manifest = read("Cargo.toml");
    let needle = "license = \"AGPL-3.0-only\"".to_string();
    assert!(
        manifest.contains(&needle),
        "Cargo.toml debe declarar el SPDX dual: {needle}"
    );
    assert!(workspace_file("LICENSE").exists(), "falta LICENSE AGPL-3.0");
    assert!(workspace_file("COMMERCIAL_LICENSE.md").exists(), "falta COMMERCIAL_LICENSE.md");
    assert!(workspace_file("NOTICE").exists(), "falta NOTICE");
}

#[test]
fn commercial_license_declara_terminos_comerciales() {
    let document = read("COMMERCIAL_LICENSE.md");
    assert!(document.contains("LicenseRef-Commercial"), "falta el identificador SPDX comercial");
    assert!(document.contains("AGPL-3.0"), "la licencia comercial debe citar la relacion con la AGPL-3.0");
    assert!(document.contains("services@bgustops.com"), "falta el contacto de licencias");
}

#[test]
fn notice_declara_doble_licencia() {
    let notice = read("NOTICE");
    assert!(notice.contains("AGPL-3.0-only"), "NOTICE debe citar AGPL-3.0-only");
    assert!(notice.contains("LicenseRef-Commercial"), "NOTICE debe citar la licencia comercial");
    assert!(notice.contains("COMMERCIAL_LICENSE.md"), "NOTICE debe referenciar el documento comercial");
}

#[test]
fn modulos_nuevos_llevan_encabezado_spdx() {
    for path in ["src/mlops.rs", "tests/license_hygiene.rs"] {
        let source = read(path);
        let header = format!("// SPDX-License-Identifier: {SPDX_DUAL}");
        assert!(
            source.starts_with(&header),
            "{path} debe comenzar con el encabezado SPDX dual"
        );
    }
}

#[test]
fn mlops_no_declara_rutas_hardcoded() {
    let source = read("src/mlops.rs");
    assert!(!source.contains("http://"), "src/mlops.rs no debe contener rutas http:// hardcoded");
    assert!(!source.contains("https://"), "src/mlops.rs no debe contener rutas https:// hardcoded");
    for route in [
        "/api/mlops/runs",
        "/api/mlops/compare",
        "/api/mlops/models/:name/promote",
        "/api/mlops/models/:name/rollback",
    ] {
        assert!(
            source.contains(&format!("\"{route}\"")),
            "la ruta {route} debe declararse como constante"
        );
    }
    assert!(
        source.contains("SURREALDB_ENDPOINT"),
        "el endpoint de SurrealDB debe venir de SURREALDB_ENDPOINT"
    );
}

#[test]
fn mlops_no_embede_secretos() {
    let source = read("src/mlops.rs");
    assert!(!source.contains("eyJ"), "src/mlops.rs no debe embeder tokens JWT");
    assert!(!source.contains("sk-"), "src/mlops.rs no debe embeder claves de API");
    assert!(
        !source.contains("Bearer \""),
        "src/mlops.rs no debe embeder cabeceras Bearer literales"
    );
}

#[test]
fn el_router_mlops_usa_axum_sin_microservicio_extra() {
    let source = read("src/mlops.rs");
    assert!(source.contains("axum::Router::new()"), "el router MLOps debe construirse con axum");
    assert!(
        source.contains("pub fn mlops_router("),
        "debe existir mlops_router para montar en el proceso vigente"
    );
    assert!(
        source.contains("axum::serve("),
        "el modo serve debe usar axum::serve en el mismo proceso"
    );
}
