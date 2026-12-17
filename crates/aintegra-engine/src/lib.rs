//! Workflow engine: executes an agentic graph (agents + control flow), records consolidated
//! per-task runs and streams ordered events (PRD §6.1, §6.5).
pub mod events;
pub mod model;
mod run;
pub mod store;

pub use events::EventHub;
pub use model::{Edge, Issue, MockCfg, Mode, Node, RetryPolicy, Workflow};
pub use run::{Engine, ExecutionOutcome, RunRequest, Started};
pub use store::{ExecStatus, Execution, Persist, RunStore, TaskRun, TaskStatus};
