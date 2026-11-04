//! Capturing a walk: walking a page in the engine and reading the capture log (`walk`, `session`), passing the site's
//! front door so plain calls carry the session it issues (`mint`), the page's interactive elements (`snapshot`) and
//! the files a walk uploads (`upload`).

pub mod mint;
pub mod session;
pub mod snapshot;
pub mod upload;
pub mod walk;
