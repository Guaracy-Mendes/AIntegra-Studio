//! Native Rust agents (format, data, http, flow, ai) and the default registry.
pub mod ai;
pub mod aws;
pub mod data;
pub mod db;
pub mod email;
pub mod flow;
pub mod grpc;
pub mod mongo;
pub mod mysql;
pub mod format;
pub mod http;
pub mod jdbc;
pub mod jms;
pub mod kafka;
pub mod ldap;
pub mod planned;
pub mod preset;
pub mod rag;
pub mod reactive;
pub mod rabbit;
pub mod webapis;
pub mod redis_agent;
pub mod smpp;
pub mod sftp;

use aintegra_agent_sdk::Registry;

pub fn default_registry() -> Registry {
    let mut r = Registry::new();
    format::register(&mut r);
    data::register(&mut r);
    http::register(&mut r);
    flow::register(&mut r);
    ai::register(&mut r);
    db::register(&mut r);
    redis_agent::register(&mut r);
    rabbit::register(&mut r);
    webapis::register(&mut r);
    preset::register(&mut r);
    aws::register(&mut r);
    mongo::register(&mut r);
    email::register(&mut r);
    reactive::register(&mut r);
    grpc::register(&mut r);
    smpp::register(&mut r);
    jms::register(&mut r);
    sftp::register(&mut r);
    ldap::register(&mut r);
    mysql::register(&mut r);
    kafka::register(&mut r);
    jdbc::register(&mut r);
    rag::register(&mut r);
    planned::declare_all(&mut r);
    r
}

#[cfg(test)]
pub(crate) mod testutil {
    use aintegra_agent_sdk::{AgentCtx, NullSink};
    use aintegra_script::QuickJs;
    use serde_json::{json, Value};
    use std::sync::Arc;
    pub fn ctx(config: Value) -> AgentCtx {
        AgentCtx { task_id: "t".into(), attempt: 1, config, vars: json!({}), props: json!({}), scope: json!({}), log: Arc::new(NullSink), script: Arc::new(QuickJs::default()), tools: None }
    }
}
