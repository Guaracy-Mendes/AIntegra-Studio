//! API catalog: OpenAPI import → normalized operations, version diff with breaking-change
//! detection, schema-based mock generation, and the `api.catalog` agent (PRD §8).
mod agent;
mod diff;
mod mock;
mod openapi;

pub use agent::{ApiCatalogAgent, CatalogLookup};
pub use diff::{diff_catalogs, CatalogDiff};
pub use mock::mock_from_schema;
pub use openapi::{import_openapi, Catalog, Operation, Param};
