//! Relations between units, as shown in the dependency graph.

use std::collections::{HashMap, HashSet, VecDeque};

use super::UnitId;

/// How strongly two units are tied together, strongest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RelationKind {
    /// One cannot run without the other.
    Required,
    /// One pulls the other in, but runs without it.
    Wanted,
    /// Stopped together, or one activates the other.
    Associated,
    /// They cannot run at the same time.
    Conflict,
}

/// A D-Bus property of a unit that lists related units.
type Relation = (&'static str, RelationKind);

/// Units that need or activate this one.
const DEPENDENTS: &[Relation] = &[
    ("RequiredBy", RelationKind::Required),
    ("RequisiteOf", RelationKind::Required),
    ("BoundBy", RelationKind::Required),
    ("WantedBy", RelationKind::Wanted),
    ("UpheldBy", RelationKind::Wanted),
    ("ConsistsOf", RelationKind::Associated),
    ("TriggeredBy", RelationKind::Associated),
    ("ConflictedBy", RelationKind::Conflict),
];

/// Units this one needs or activates. `After`/`Before` only order start-up, so
/// they are not dependencies.
const DEPENDENCIES: &[Relation] = &[
    ("Requires", RelationKind::Required),
    ("Requisite", RelationKind::Required),
    ("BindsTo", RelationKind::Required),
    ("Wants", RelationKind::Wanted),
    ("Upholds", RelationKind::Wanted),
    ("PartOf", RelationKind::Associated),
    ("Triggers", RelationKind::Associated),
    ("Conflicts", RelationKind::Conflict),
];

/// Properties through which systemd passes a stop or restart on to other units.
const STOP_PROPAGATION: &[&str] = &[
    "RequiredBy",
    "RequisiteOf",
    "BoundBy",
    "ConsistsOf",
    "PropagatesStopTo",
];

/// Related unit names by D-Bus property name.
pub type RelationProperties = HashMap<String, Vec<String>>;

/// Whether the graph or the stop check uses this property.
pub fn is_relation_property(name: &str) -> bool {
    DEPENDENTS
        .iter()
        .chain(DEPENDENCIES)
        .any(|(property, _)| *property == name)
        || STOP_PROPAGATION.contains(&name)
}

/// A unit directly related to the one in the middle of the graph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Neighbour {
    pub name: String,
    /// Strongest of `properties`.
    pub kind: RelationKind,
    /// Every relation to the centre, e.g. `Requires` and `BindsTo`.
    pub properties: Vec<&'static str>,
    pub active_state: String,
}

impl Neighbour {
    /// Targets and slices group units; most units relate to several.
    pub fn is_grouping(&self) -> bool {
        self.name.ends_with(".target") || self.name.ends_with(".slice")
    }
}

/// A unit and its direct relations, strongest first, then by name.
#[derive(Debug, Clone)]
pub struct DependencyMap {
    pub id: UnitId,
    pub active_state: String,
    pub dependents: Vec<Neighbour>,
    pub dependencies: Vec<Neighbour>,
}

impl DependencyMap {
    /// `states` maps unit names to their ActiveState.
    pub fn new(
        id: UnitId,
        properties: &RelationProperties,
        states: &HashMap<String, String>,
    ) -> Self {
        let neighbours = |relations| collect_neighbours(&id.name, relations, properties, states);
        Self {
            active_state: state_of(&id.name, states),
            dependents: neighbours(DEPENDENTS),
            dependencies: neighbours(DEPENDENCIES),
            id,
        }
    }
}

fn state_of(name: &str, states: &HashMap<String, String>) -> String {
    states.get(name).map_or("inactive", String::as_str).into()
}

fn collect_neighbours(
    center: &str,
    relations: &[Relation],
    properties: &RelationProperties,
    states: &HashMap<String, String>,
) -> Vec<Neighbour> {
    let mut by_name: HashMap<&str, Neighbour> = HashMap::new();
    for (property, kind) in relations {
        for name in properties.get(*property).into_iter().flatten() {
            if name == center {
                continue;
            }
            let neighbour = by_name.entry(name).or_insert_with(|| Neighbour {
                name: name.clone(),
                kind: *kind,
                properties: Vec::new(),
                active_state: state_of(name, states),
            });
            neighbour.kind = neighbour.kind.min(*kind);
            neighbour.properties.push(property);
        }
    }
    let mut neighbours: Vec<Neighbour> = by_name.into_values().collect();
    neighbours.sort_by_cached_key(|n| (n.kind, n.name.to_lowercase()));
    neighbours
}

/// Walks everything a stop is passed on to, visiting each unit once.
pub struct StopWalk {
    seen: HashSet<String>,
    queue: VecDeque<String>,
}

impl StopWalk {
    pub fn new(start: &str) -> Self {
        Self {
            seen: HashSet::from([start.to_string()]),
            queue: VecDeque::from([start.to_string()]),
        }
    }

    /// Next unit whose relations should be passed to [`Self::expand`].
    pub fn next_unit(&mut self) -> Option<String> {
        self.queue.pop_front()
    }

    pub fn expand(&mut self, properties: &RelationProperties) {
        for property in STOP_PROPAGATION {
            for name in properties.get(*property).into_iter().flatten() {
                if self.seen.insert(name.clone()) {
                    self.queue.push_back(name.clone());
                }
            }
        }
    }

    /// Units reached, except the one being stopped, that are currently up.
    pub fn running(self, start: &str, states: &HashMap<String, String>) -> Vec<String> {
        let mut names: Vec<String> = self
            .seen
            .into_iter()
            .filter(|name| name != start)
            .filter(|name| {
                matches!(
                    states.get(name).map(String::as_str),
                    Some("active" | "activating" | "reloading")
                )
            })
            .collect();
        names.sort_by_key(|name| name.to_lowercase());
        names
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::UnitScope;

    fn properties(entries: &[(&str, &[&str])]) -> RelationProperties {
        entries
            .iter()
            .map(|(key, names)| {
                let names = names.iter().map(|n| n.to_string()).collect();
                (key.to_string(), names)
            })
            .collect()
    }

    fn states(active: &[&str]) -> HashMap<String, String> {
        active
            .iter()
            .map(|name| (name.to_string(), "active".to_string()))
            .collect()
    }

    fn map(entries: &[(&str, &[&str])]) -> DependencyMap {
        let id = UnitId {
            scope: UnitScope::System,
            name: "a.service".into(),
        };
        DependencyMap::new(
            id,
            &properties(entries),
            &states(&["a.service", "b.socket"]),
        )
    }

    #[test]
    fn several_relations_to_one_unit_become_one_neighbour() {
        let map = map(&[
            ("Wants", &["b.socket"]),
            ("Requires", &["b.socket"]),
            ("Conflicts", &["b.socket"]),
        ]);
        assert_eq!(map.dependencies.len(), 1);
        let neighbour = &map.dependencies[0];
        assert_eq!(neighbour.kind, RelationKind::Required);
        assert_eq!(neighbour.properties, ["Requires", "Wants", "Conflicts"]);
        assert_eq!(neighbour.active_state, "active");
    }

    #[test]
    fn neighbours_are_split_by_direction_and_sorted_by_strength() {
        let map = map(&[
            ("Wants", &["z.service", "C.service"]),
            ("Requires", &["x.service"]),
            ("TriggeredBy", &["b.socket"]),
            ("After", &["ignored.service"]),
        ]);
        let names =
            |list: &[Neighbour]| -> Vec<String> { list.iter().map(|n| n.name.clone()).collect() };
        assert_eq!(
            names(&map.dependencies),
            ["x.service", "C.service", "z.service"]
        );
        assert_eq!(names(&map.dependents), ["b.socket"]);
        assert_eq!(map.dependencies[0].active_state, "inactive");
    }

    #[test]
    fn stop_walk_follows_several_levels_and_survives_cycles() {
        let mut walk = StopWalk::new("a");
        while let Some(name) = walk.next_unit() {
            walk.expand(&match name.as_str() {
                "a" => properties(&[("RequiredBy", &["b"]), ("WantedBy", &["wanted"])]),
                "b" => properties(&[("BoundBy", &["c"]), ("ConsistsOf", &["stopped"])]),
                "c" => properties(&[("RequiredBy", &["a", "b"])]),
                _ => properties(&[]),
            });
        }
        let running = walk.running("a", &states(&["a", "b", "c", "wanted"]));
        assert_eq!(running, ["b", "c"]);
    }
}
