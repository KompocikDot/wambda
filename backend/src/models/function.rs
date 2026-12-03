use sea_orm::{ExprTrait, entity::prelude::*};

#[sea_orm::model]
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "functions")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i32,
    pub name: String,
    #[sea_orm(unique)]
    pub uuid: Uuid,
    pub memory_limit: i32,
    pub timeout: i32,
    pub envs: String,

    pub wasm_hash: String,

    #[sea_orm(default_value = true)]
    pub enabled: bool,

    pub owner_id: i32,
    #[sea_orm(belongs_to, from = "owner_id", to = "id", on_delete="Cascade")]
    pub owner: HasOne<super::user::Entity>,

    #[sea_orm(has_many)]
    pub runs: HasMany<super::run::Entity>,
}

impl ActiveModelBehavior for ActiveModel {}

// disabled - function turned off
// degraded - >=50% of runs in last 24h failed
// active - set by default
pub const STATUS_SQL: &str = "CASE \
    WHEN NOT functions.enabled THEN 'disabled' \
    WHEN COUNT(runs.id) FILTER (WHERE runs.triggered_at >= (EXTRACT(EPOCH FROM NOW()) * 1000)::BIGINT - 86400000) > 0 \
     AND 2 * COUNT(runs.id) FILTER (WHERE runs.status = 'failure'::status \
         AND runs.triggered_at >= (EXTRACT(EPOCH FROM NOW()) * 1000)::BIGINT - 86400000) \
      >= COUNT(runs.id) FILTER (WHERE runs.triggered_at >= (EXTRACT(EPOCH FROM NOW()) * 1000)::BIGINT - 86400000) \
     THEN 'degraded' \
    ELSE 'active' \
END";

#[derive(DerivePartialModel)]
#[sea_orm(entity = "Entity")]
pub struct MainPageFunctionQuery {
    pub uuid: Uuid,
    pub name: String,
    #[sea_orm(from_expr = "Expr::cust(STATUS_SQL)")]
    pub status: String,
    #[sea_orm(from_expr = "Expr::col((super::run::Entity, super::run::Column::Id)).count()")]
    pub invocations: i64,
    #[sea_orm(
        from_expr = "Expr::col((super::run::Entity, super::run::Column::FinishTime))
            .sub(Expr::col((super::run::Entity, super::run::Column::TriggeredAt)))
            .avg()
            .cast_as(\"float8\")"
    )]
    pub avg_latency: Option<f64>,
}
