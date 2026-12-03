use std::sync::Arc;

use anyhow::{Context, Result, anyhow};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, State},
    http::StatusCode,
    middleware::from_extractor,
    routing::{get, patch, post},
};
use axum_typed_multipart::TypedMultipart;
use s3::serde_types::ObjectIdentifier;
use sea_orm::{ActiveModelTrait, ActiveValue::Set, EntityTrait, QueryFilter, QuerySelect};
use tokio::task;
use uuid::Uuid;
use validator::Validate;
use wasmtime::Engine;

use crate::{
    errors::AppError,
    exctractors::AuthUser,
    models::{
        function::{self, Entity as Function, MainPageFunctionQuery},
        run,
    },
    schemas::functions::{
        CreateFunctionPayload, CreateFunctionResponse, MainPageFunctionsResponse,
        SingleFunctionResponse, UpdateFunctionPayload,
    },
    state::AppState,
};

pub fn functions_router() -> Router<Arc<AppState>> {
    return Router::new()
        .route("/", post(create_function))
        .route_layer(DefaultBodyLimit::max(1024 * 1024 * 512)) // 512MB limit for routes above it
        .route("/", get(list_functions))
        .route(
            "/{function_id}",
            patch(update_function).route_layer(DefaultBodyLimit::max(1024 * 1024 * 512)),
        )
        .route("/{function_id}", get(get_function).delete(delete_function))
        .layer(from_extractor::<AuthUser>());
}

fn validate_payload(payload: &impl Validate) -> Result<(), AppError> {
    payload.validate().map_err(|e| {
        AppError::InvalidRequest(serde_json::to_value(&e).unwrap_or(serde_json::json!({})))
    })
}

async fn precopmile_wasm(engine: Arc<Engine>, bytes: &[u8]) -> Result<Vec<u8>, AppError> {
    let bytes = bytes.to_vec();
    let compiled_module = task::spawn_blocking(move || {
        // Generates native ELF machine code bytes (.cwasm)
        engine.precompile_component(&bytes)
    })
    .await
    .context("could not compile wasm")?
    .map_err(|e| AppError::Internal(anyhow!("could not precompile wasm: {e}")))?;

    Ok(compiled_module)
}

async fn create_function(
    State(state): State<Arc<AppState>>,
    user: AuthUser,
    payload: TypedMultipart<CreateFunctionPayload>,
) -> Result<(StatusCode, Json<CreateFunctionResponse>), AppError> {
    validate_payload(&*payload)?;

    let uuid = Uuid::now_v7();

    let wasm_hash = sha256::digest(payload.wasm.contents.as_ref());

    let new_fn = function::ActiveModel {
        name: Set(payload.name.clone()),
        uuid: Set(uuid),
        memory_limit: Set(payload.memory_limit),
        timeout: Set(payload.timeout),
        envs: Set(payload.envs_stringified.clone()),
        owner_id: Set(user.id),
        wasm_hash: Set(wasm_hash),
        enabled: Set(payload.enabled.unwrap_or(true)),
        ..Default::default()
    };

    new_fn
        .insert(&state.db)
        .await
        .context("could not insert function in the db")?;

    let wasm = precopmile_wasm(state.wasmtime_engine.clone(), &payload.wasm.contents).await?;

    state
        .blob_bucket
        .put_object(uuid.to_string(), wasm.as_slice())
        .await
        .context("could not write wasm to bucket")?;

    Ok((StatusCode::CREATED, Json(CreateFunctionResponse { uuid })))
}

async fn get_function(
    State(state): State<Arc<AppState>>,
    Path(function_id): Path<Uuid>,
    user: AuthUser,
) -> Result<(StatusCode, Json<SingleFunctionResponse>), AppError> {
    let function = Function::find_by_uuid(function_id)
        .filter(function::COLUMN.owner_id.eq(user.id))
        .one(&state.db)
        .await
        .context("could not get function")?;

    match function {
        Some(f) => Ok((StatusCode::OK, Json(f.into()))),
        None => Err(AppError::NotFound),
    }
}

async fn list_functions(
    State(state): State<Arc<AppState>>,
    user: AuthUser,
) -> Result<(StatusCode, Json<MainPageFunctionsResponse>), AppError> {
    let functions = Function::find()
        .filter(function::COLUMN.owner_id.eq(user.id))
        .left_join(run::Entity)
        .group_by(function::Column::Id)
        .into_partial_model::<MainPageFunctionQuery>()
        .all(&state.db)
        .await
        .context("could not retrieve functions")?;

    Ok((StatusCode::OK, Json(functions.into())))
}

pub async fn purge_function_objects(
    state: &AppState,
    function_uuid: Uuid,
    run_uuids: &[Uuid],
) -> Result<(), AppError> {
    let keys: Vec<ObjectIdentifier> = run_uuids
        .iter()
        .flat_map(|run_id| {
            ["stdout", "stderr", "payload", "response"]
                .map(|typ| ObjectIdentifier::new(format!("/{function_uuid}/{run_id}:{typ}")))
        })
        .collect();

    for chunk in keys.chunks(1000) {
        state
            .io_executions_bucket
            .delete_objects(chunk.to_vec())
            .await
            .context("could not delete io-execution objects")?;
    }

    state
        .blob_bucket
        .delete_object(function_uuid.to_string())
        .await
        .context("could not delete function binary from s3")?;
    state.invalidate_binary(function_uuid).await;

    Ok(())
}

async fn delete_function(
    State(state): State<Arc<AppState>>,
    user: AuthUser,
    Path(function_id): Path<Uuid>,
) -> Result<(), AppError> {
    let function_instance: Option<function::Model> = Function::find()
        .filter(Function::COLUMN.owner_id.eq(user.id))
        .filter(Function::COLUMN.uuid.eq(function_id))
        .one(&state.db)
        .await
        .context("could not fetch function to delete it")?;

    let function_db_id = match function_instance {
        Some(func) => func.id,
        None => return Err(AppError::NotFound),
    };

    let run_uuids: Vec<Uuid> = run::Entity::find()
        .filter(run::COLUMN.function_id.eq(function_db_id))
        .select_only()
        .column(run::Column::Uuid)
        .into_tuple()
        .all(&state.db)
        .await
        .context("could not retrieve run ids to later remove them")?;

    purge_function_objects(&state, function_id, &run_uuids).await?;

    Function::delete_by_id(function_db_id)
        .exec(&state.db)
        .await
        .context("could not delete function from db")?;

    Ok(())
}

async fn update_function(
    State(state): State<Arc<AppState>>,
    user: AuthUser,
    Path(function_id): Path<Uuid>,
    payload: TypedMultipart<UpdateFunctionPayload>,
) -> Result<StatusCode, AppError> {
    validate_payload(&*payload)?;

    let fn_to_update = Function::find_by_uuid(function_id)
        .filter(function::COLUMN.owner_id.eq(user.id))
        .one(&state.db)
        .await
        .context("could not get function to update")?
        .ok_or(AppError::NotFound)?;

    let mut update_function: function::ActiveModel = fn_to_update.clone().into();
    update_function.name = Set(payload.name.clone());
    update_function.memory_limit = Set(payload.memory_limit);
    update_function.timeout = Set(payload.timeout);
    update_function.envs = Set(payload.envs_stringified.clone());
    if let Some(enabled) = payload.enabled {
        update_function.enabled = Set(enabled);
    }

    if let Some(wasm) = &payload.wasm {
        let wasm_hash = sha256::digest(wasm.contents.as_ref());
        if fn_to_update.wasm_hash != wasm_hash {
            let compiled = precopmile_wasm(state.wasmtime_engine.clone(), &wasm.contents).await?;

            state
                .blob_bucket
                .put_object(function_id.to_string(), compiled.as_slice())
                .await
                .context("could not write wasm to bucket")?;

            update_function.wasm_hash = Set(wasm_hash);
            state.invalidate_binary(function_id).await;
        }
    }

    update_function
        .update(&state.db)
        .await
        .context("could not update function")?;

    Ok(StatusCode::OK)
}
