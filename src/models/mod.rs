//! Domain models shared across service and UI layers.

mod dependency;
mod settings;
mod system_info;
mod unit;

pub use dependency::{
    is_relation_property, DependencyMap, Neighbour, RelationKind, RelationProperties, StopWalk,
};
pub use settings::AppTheme;
pub use system_info::SystemInfo;
pub use unit::{
    ServiceAction, StateTone, UnitCategory, UnitDetail, UnitId, UnitKind, UnitProps, UnitScope,
    UnitSummary,
};
