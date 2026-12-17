//! Connector agent types that appear in the palette but have no runtime yet (PRD §8 waves W2/W3,
//! plus Camel-backed W1 connectors). Declared so the designer and `/v1/agents` list the full catalog.
use aintegra_agent_sdk::{AgentDescriptor, Registry};

const PLANNED: &[(&str, &str, &str, bool)] = &[
    ("trigger.kafka", "Kafka consumer", "Triggers", true), ("trigger.file", "File / FTP poll", "Triggers", true),
    
    ("db.jdbc", "JDBC", "Connectors", true), ("mongo", "MongoDB", "Connectors", true), 
    ("jms", "ActiveMQ / JMS", "Connectors", true), ("ftp", "FTP / FTPS / SFTP", "Connectors", true),
    
    ("grpc", "gRPC", "Connectors", false), ("ldap", "LDAP", "Connectors", true),
    
    ("xdm", "X / Twitter DM", "Connectors", true), ("smpp", "SMPP", "Connectors", true), ("asterisk", "Asterisk", "Connectors", true), ("reactive", "Reactive Streams", "Connectors", false),
    
];

pub fn declare_all(r: &mut Registry) {
    for (id, label, cat, camel) in PLANNED {
        let mut d = AgentDescriptor::new(id, label, cat, "Planned — not implemented yet");
        if *camel { d = d.camel(); }
        r.declare(d);
    }
}
