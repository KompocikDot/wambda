use axum::body::Bytes;
use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use axum_typed_multipart::{FieldData, TryFromMultipart};
use serde::Serialize;
use uuid::Uuid;
use validator::Validate;

pub const MAX_MEMORY_LIMIT_MB: i32 = 2048;
// nginx uses 600s timeout (proxy_read_timeout)
pub const MAX_TIMEOUT_S: i32 = 600;

use crate::models::function::{
    MainPageFunctionQuery, Model as FunctionModel,
};


#[derive(Validate, TryFromMultipart)]
#[try_from_multipart(rename_all = "camelCase")]
pub struct CreateFunctionPayload {
    #[validate(length(min = 1, message = "function name is required"))]
    pub name: String,
    #[validate(range(min = 1, max = MAX_MEMORY_LIMIT_MB))]
    pub memory_limit: i32,
    #[validate(range(min = 1, max = MAX_TIMEOUT_S))]
    pub timeout: i32,
    pub envs_stringified: String,
    pub enabled: Option<bool>,

    #[form_data(limit = "250MB")]
    pub wasm: FieldData<Bytes>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateFunctionResponse {
    pub uuid: Uuid,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Env {
    pub key: String,
    pub value: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SingleFunctionResponse {
    pub uuid: Uuid,
    pub name: String,
    pub memory_limit: i32,
    pub timeout: i32,
    pub envs: Vec<Env>,
    pub enabled: bool,
}

fn decode_b64(s: &str) -> Option<String> {
    String::from_utf8(BASE64.decode(s).ok()?).ok()
}

pub fn unstringify_envs(stringified_envs: &str) -> Vec<Env> {
    stringified_envs
        .split(',')
        .filter_map(|key_val| {
            let (key, value) = key_val.split_once(':')?;
            Some(Env {
                key: decode_b64(key)?,
                value: decode_b64(value)?,
            })
        })
        .collect()
}

impl From<FunctionModel> for SingleFunctionResponse {
    fn from(value: FunctionModel) -> Self {
        Self {
            uuid: value.uuid,
            name: value.name,
            memory_limit: value.memory_limit,
            timeout: value.timeout,
            envs: unstringify_envs(&value.envs),
            enabled: value.enabled,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MainPageFunction {
    pub uuid: Uuid,
    pub name: String,
    pub status: String,
    pub invocations: i64,
    pub avg_latency: Option<f64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase", transparent)]
pub struct MainPageFunctionsResponse {
    #[serde(flatten)]
    pub functions: Vec<MainPageFunction>,
}

impl From<Vec<MainPageFunctionQuery>> for MainPageFunctionsResponse {
    fn from(models: Vec<MainPageFunctionQuery>) -> Self {
        Self {
            functions: models
                .into_iter()
                .map(|m| MainPageFunction {
                    uuid: m.uuid,
                    name: m.name,
                    status: m.status,
                    invocations: m.invocations,
                    avg_latency: m.avg_latency,
                })
                .collect(),
        }
    }
}

#[derive(Validate, TryFromMultipart)]
#[try_from_multipart(rename_all = "camelCase")]
pub struct UpdateFunctionPayload {
    #[validate(length(min = 1, message = "function name is required"))]
    pub name: String,
    #[validate(range(min = 1, max = MAX_MEMORY_LIMIT_MB))]
    pub memory_limit: i32,
    #[validate(range(min = 1, max = MAX_TIMEOUT_S))]
    pub timeout: i32,
    pub envs_stringified: String,
    pub enabled: Option<bool>,

    #[form_data(limit = "250MB")]
    pub wasm: Option<FieldData<Bytes>>,
}
