//! Unbrowse fork: what sessions sharing a browser, each in its own tab, need of the manager
//! (`actions/session_tabs.rs` uses it).

use super::{is_valid_label, BrowserManager};

impl BrowserManager {
    /// The active tab's label, if it has one.
    pub fn active_label(&self) -> Option<&str> {
        self.pages.get(self.active_page_index).and_then(|p| p.label.as_deref())
    }

    /// Names the active tab `label` when nobody has it yet: an unlabelled tab showing
    /// nothing (the blank page a browser starts with). True when it did.
    pub fn adopt_blank_active(&mut self, label: &str) -> bool {
        if !is_valid_label(label) || self.has_label(label) {
            return false;
        }
        let Some(page) = self.pages.get_mut(self.active_page_index) else { return false };
        let blank = matches!(page.url.as_str(), "" | "about:blank" | "chrome://newtab/" | "chrome://new-tab-page/");
        if page.label.is_some() || !blank {
            return false;
        }
        page.label = Some(label.to_string());
        true
    }

    /// Makes the tab `tab_id` the active one again, without switching to it over DevTools: a page
    /// found by event (a popup) while sessions share the browser never takes the page from under another
    /// session's command; the session it belongs to enters it with its own next command.
    pub fn keep_active(&mut self, tab_id: u32) {
        if let Some(index) = self.pages.iter().position(|p| p.tab_id == tab_id) {
            self.active_page_index = index;
            self.bind_active_target();
        }
    }
}
