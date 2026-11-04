//! The values a walk's requests carry: the walk as HTTP exchanges plus what was typed (`trace`), every value and where
//! it sits (`slots`), where it came from (`provenance`), ids the page makes up per call (`fresh`), and which site a
//! host belongs to (`identity`).

pub mod fresh;
pub mod identity;
pub mod provenance;
pub mod slots;
pub mod trace;
