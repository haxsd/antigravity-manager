//! HTTP 路由装配与共享状态。

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Router;

use crate::state::BridgeManager;

/// 轻量内存滑动窗口限流器：记录最近一次窗口内的请求时刻。
#[derive(Default)]
pub struct RateLimiter {
    hits: Mutex<VecDeque<Instant>>,
}

impl RateLimiter {
    pub fn new() -> Self {
        Self::default()
    }

    /// 记录一次请求；返回 `true` 表示允许，`false` 表示超限。
    pub fn check(&self, limit: usize, window: Duration) -> bool {
        let now = Instant::now();
        let mut hits = self.hits.lock().unwrap_or_else(|e| e.into_inner());
        while let Some(front) = hits.front() {
            if now.duration_since(*front) > window {
                hits.pop_front();
            } else {
                break;
            }
        }
        if hits.len() >= limit {
            return false;
        }
        hits.push_back(now);
        true
    }
}

/// 共享给所有 HTTP handler 的状态。
#[derive(Clone)]
pub struct ApiState {
    pub manager: Arc<BridgeManager>,
    /// `/oauth/register`：20 次 / 60s
    pub register_limiter: Arc<RateLimiter>,
    /// `/oauth/authorize` POST：30 次 / 60s
    pub authorize_limiter: Arc<RateLimiter>,
}

impl ApiState {
    pub fn new(manager: BridgeManager) -> Self {
        Self {
            manager: Arc::new(manager),
            register_limiter: Arc::new(RateLimiter::new()),
            authorize_limiter: Arc::new(RateLimiter::new()),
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
