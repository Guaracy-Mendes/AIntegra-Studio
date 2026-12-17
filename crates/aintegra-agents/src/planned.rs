//! Connector agent types that appear in the palette but have no runtime yet (PRD §8 waves W2/W3,
//! plus Camel-backed W1 connectors). Declared so the designer and `/v1/agents` list the full catalog.
use aintegra_agent_sdk::{AgentDescriptor, Registry};

const PLANNED: &[(&str, &str, &str, bool)] = &[
    ("trigger.kafka", "Kafka consumer", "Triggers", true), ("trigger.rabbit", "RabbitMQ consumer", "Triggers", false), ("trigger.file", "File / FTP poll", "Triggers", true),
    ("kafka.produce", "Kafka produce", "Connectors", false), ("rabbit.publish", "RabbitMQ publish", "Connectors", false), ("db.postgres", "PostgreSQL", "Connectors", false),
    ("db.jdbc", "JDBC", "Connectors", true), ("redis", "Redis", "Connectors", false), ("mongo", "MongoDB", "Connectors", true), ("elastic", "Elasticsearch", "Connectors", true),
    ("neo4j", "Neo4j", "Connectors", true), ("pgvector", "PGVector", "Connectors", false), ("jms", "ActiveMQ / JMS", "Connectors", true), ("ftp", "FTP / FTPS / SFTP", "Connectors", true),
    ("aws", "AWS", "Connectors", true), ("azure", "Azure", "Connectors", true), ("gcp", "Google Cloud", "Connectors", true), ("graphql", "GraphQL", "Connectors", false),
    ("grpc", "gRPC", "Connectors", false), ("soap", "SOAP / WSDL", "Connectors", true), ("keycloak", "Keycloak", "Connectors", true), ("ldap", "LDAP", "Connectors", true),
    ("servicenow", "ServiceNow", "Connectors", true), ("zendesk", "Zendesk", "Connectors", true), ("stripe", "Stripe", "Connectors", true), ("whatsapp", "WhatsApp", "Connectors", true),
    ("xdm", "X / Twitter DM", "Connectors", true), ("smpp", "SMPP", "Connectors", true), ("asterisk", "Asterisk", "Connectors", true), ("reactive", "Reactive Streams", "Connectors", false),
    ("api.catalog", "Catalog API call", "API calls", false), ("data.transform", "Transform (JSONata)", "Data", false), ("ai.agent", "AI Agent (tools)", "AI & Agents", false), ("ai.rag", "RAG query", "AI & Agents", false),
];

pub fn declare_all(r: &mut Registry) {
    for (id, label, cat, camel) in PLANNED {
        let mut d = AgentDescriptor::new(id, label, cat, "Planned — not implemented yet");
        if *camel { d = d.camel(); }
        r.declare(d);
    }
}
