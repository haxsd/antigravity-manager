//! 远程网页桥接（MCP over HTTPS）核心库。
//!
//! 纯 Rust 实现，面向 Gemini Web / Claude Web 等云端 AI 网页端，
//! 通过标准 OAuth 2.1 + MCP Streamable HTTP 协议读写本机工作区文件。
//!
//! 设计要点：
//! - 默认关闭，仅在用户显式开启后绑定 `127.0.0.1:<port>`；
//! - 三档安全模式（readonly / standard / power）动态裁剪工具列表；
//! - 所有写操作前自动留存快照，可在桌面端一键回滚；
//! - 完全隔离的存储目录，便于单元测试使用临时目录。

pub mod api;
pub mod checkpoint;
pub mod mcp;
pub mod oauth;
pub mod security;
pub mod state;
pub mod store;
pub mod tools;
pub mod tunnel;

pub use api::{build_router, ApiState};
pub use checkpoint::{ChangeAction, CheckpointDiff, CheckpointMeta, CheckpointSummary};
pub use state::{
    BridgeError, BridgeManager, BridgeStatus, PairingCode, PublicBaseUrl, ServerHandle,
};
pub use store::{AuditEntry, OAuthGrant, PairingCodeRecord};
pub use tunnel::{
    EnableFunnelResult, FunnelActivationSnapshot, PublicProbeResult, QuickTunnelStatus,
    StartQuickTunnelResult, TunnelHealthSnapshot, TunnelProvider, TunnelStatus,
};

// 便于宿主（am-gui）直接引用命令层数据结构，避免重复定义。
pub use checkpoint::CheckpointDiff as BridgeCheckpointDiff;
pub use checkpoint::CheckpointSummary as BridgeCheckpointSummary;
