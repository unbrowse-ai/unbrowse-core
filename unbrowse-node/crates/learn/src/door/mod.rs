//! The site's door: one call browserless first with the walk as the fallback (`site`), the challenge solver
//! (`solver`), robots.txt policy (`robots`) and checks on automated decisions (`decision`).

pub mod decision;
pub mod robots;
pub mod site;
pub mod solver;
