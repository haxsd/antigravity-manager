//! HTTP 路由装配与共享状态。

use std::sync::Arc;

use axum::Router;

use crate::state::BridgeManager;

/// 共享给所有 HTTP handler 的状态。
#[derive(Clone)]
pub struct ApiState {
    pub manager: Arc<BridgeManager>,
}

impl ApiState {
    pub fn new(manager: BridgeManager) -> Self {
        Self {
            manager: Arc::new(manager),
        }
    }
}

/// 装配完整路由：MCP + OAuth 2.1 + health。
pub fn build_router(state: ApiState) -> Router {
    Router::new()
        .merge(crate::mcp::mcp_routes())
        .merge(crate::oauth::oauth_routes())
        .with_state(state)
}
