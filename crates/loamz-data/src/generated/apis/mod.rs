pub use loamz_core::encode_path;

pub fn parse_deep_object(prefix: &str, value: &serde_json::Value) -> Vec<(String, String)> {
    if let serde_json::Value::Object(object) = value {
        let mut params = vec![];

        for (key, value) in object {
            match value {
                serde_json::Value::Object(_) => params.append(&mut parse_deep_object(
                    &format!("{}[{}]", prefix, key),
                    value,
                )),
                serde_json::Value::Array(array) => {
                    for (i, value) in array.iter().enumerate() {
                        params.append(&mut parse_deep_object(
                            &format!("{}[{}][{}]", prefix, key, i),
                            value,
                        ));
                    }
                }
                serde_json::Value::String(s) => {
                    params.push((format!("{}[{}]", prefix, key), s.clone()))
                }
                _ => params.push((format!("{}[{}]", prefix, key), value.to_string())),
            }
        }

        return params;
    }

    unimplemented!("Only objects are supported with style=deepObject")
}

pub mod alerts_api;
pub mod audit_api;
pub mod catalogs_api;
pub mod compute_api;
pub mod connections_api;
pub mod features_api;
pub mod functions_api;
pub mod gateway_api;
pub mod iam_api;
pub mod iceberg_api;
pub mod ide_api;
pub mod knowledge_api;
pub mod lifecycle_api;
pub mod lineage_api;
pub mod mcp_api;
pub mod metrics_api;
pub mod organizations_api;
pub mod pipelines_api;
pub mod secrets_api;
pub mod serving_api;
pub mod storage_api;
pub mod system_api;
pub mod tables_api;
pub mod volumes_api;
pub mod workspaces_api;

pub mod configuration;
