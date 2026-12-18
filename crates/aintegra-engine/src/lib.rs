//! Workflow engine: executes an agentic graph (agents + control flow), records consolidated
//! per-task runs and streams ordered events (PRD §6.1, §6.5).
pub mod events;
pub mod model;
mod run;
pub mod store;

pub use events::EventHub;
pub use model::{CircuitCfg, Edge, Issue, MockCfg, Mode, Node, RetryPolicy, Workflow, CONTAINER_TYPES, CONTROL_TYPES};
pub use run::{truthy, Engine, ExecutionOutcome, RunRequest, Started, SubflowLoader};
pub use store::{ExecStatus, Execution, Persist, RunStore, TaskRun, TaskStatus};
