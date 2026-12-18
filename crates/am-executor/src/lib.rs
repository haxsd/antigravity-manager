//! 极简高安全「自定义执行模型（Executor-Only BYOM）」网关。
//!
//! 设计边界：
//! - 默认关闭，仅监听 `127.0.0.1:<port>` 并拒绝跨站/非回环请求；
//! - 只向 Antigravity 设置页的「Executor Model」注入自定义模型，不污染主模型推荐列表与 `orchestrators`；
//! - 发往客户端的 `thoughtSignature` 永远只使用标准占位符 `c2tpcF90aG91Z2h0X3NpZ25hdHVyZV92YWxpZGF0b3I=`，
//!   多轮思考/加密推理状态仅保存在本地内存 `ReplayCache`（零落盘）；
//! - 主动吞掉包含自定义模型的遥测上报、清洗 `setUserSettings` 与 CloudCode 生成历史，关闭开关时自动清残留。

pub mod catalog;
pub mod cleanup;
pub mod discovery;
pub mod gateway;
pub mod replay_cache;
pub mod security;
pub mod state;
pub mod translate;
pub mod upstream;
pub mod wire;

pub use cleanup::{
    antigravity_user_config_path, cleanup_custom_executor_settings,
    cleanup_custom_executor_settings_at, has_residual_executor_config,
    has_residual_executor_config_at, is_custom_model_marker,
};
pub use discovery::{DiscoveredModel, FetchModelsResult};
pub use state::{ExecutorError, ExecutorManager, ExecutorStatus, TestConnectionResult};
