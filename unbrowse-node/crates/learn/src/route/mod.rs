//! The route: the dependency graph from the page to the target call (`graph`), value-free schemas of its answers
//! (`schema`), whether an answer is one and holds the goal (`answer`, `goal`, `fields`, `shown`, `page`), and the
//! judgment layer (`judge`).

pub mod answer;
pub mod fields;
pub mod goal;
pub mod graph;
pub mod judge;
pub mod page;
pub mod schema;
pub mod shown;
