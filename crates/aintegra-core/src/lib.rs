//! AIntegra core contracts: envelope, errors, ids, events, expression engine, masking.
pub mod envelope;
pub mod error;
pub mod event;
pub mod expr;
pub mod ids;
pub mod mask;
pub mod script;

pub use envelope::{Envelope, Meta, Source};
pub use error::{AgentError, CauseItem, ErrorShape};
pub use event::{EventKind, ExecEvent, Level};
pub use ids::new_id;
pub use serde_json::{Map, Value};
