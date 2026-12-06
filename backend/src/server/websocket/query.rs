//! `query` 消息：前端按需查询的状态（原来走 HTTP 轮询的接口），数据和对应 HTTP 接口一致。

use serde_json::Value;

use crate::server::AppState;

pub async fn query(state: &AppState, topic: &str) -> Value {
    match topic {
        "task_summary" => {
            serde_json::to_value(crate::server::handlers::task_summary::current(state).await).unwrap_or_default()
        }
        "file_jobs" => data(crate::server::handlers::file_ops::list_jobs().await.0),
        #[cfg(feature = "archive")]
        "archive_jobs" => data(crate::server::handlers::archive::list_jobs().await.0),
        #[cfg(feature = "ps5")]
        "pkg_jobs" => data(crate::server::handlers::pkg::list_installs().await.0),
        _ => Value::Null,
    }
}

fn data<T: serde::Serialize>(resp: crate::server::handlers::ApiResponse<T>) -> Value {
    resp.data.map(|d| serde_json::to_value(d).unwrap_or_default()).unwrap_or(Value::Null)
}
