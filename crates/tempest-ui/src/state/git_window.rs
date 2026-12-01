//! Tab selection for the Git tool window.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Log,
    Stash,
    History,
}

#[derive(Default)]
pub struct GitWindow {
    pub tab: Tab,
}

impl GitWindow {
    pub fn tabs(has_history: bool) -> Vec<Tab> {
        let mut tabs = vec![Tab::Log, Tab::Stash];
        if has_history {
            tabs.push(Tab::History);
        }
        tabs
    }

    pub fn select(&mut self, tab: Tab, has_history: bool) -> bool {
        if tab == Tab::History && !has_history {
            return false;
        }
        self.tab = tab;
        true
    }

    pub fn close_history(&mut self) {
        if self.tab == Tab::History {
            self.tab = Tab::Log;
        }
    }

    pub fn title(tab: Tab) -> &'static str {
        match tab {
            Tab::Log => "Log",
            Tab::Stash => "Stash",
            Tab::History => "History",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_is_listed_only_while_a_result_is_held() {
        let mut window = GitWindow::default();
        assert_eq!(GitWindow::tabs(false), [Tab::Log, Tab::Stash]);
        assert!(!window.select(Tab::History, false));
        assert_eq!(window.tab, Tab::Log);
        assert_eq!(GitWindow::tabs(true), [Tab::Log, Tab::Stash, Tab::History]);
        assert!(window.select(Tab::History, true));
        assert_eq!(window.tab, Tab::History);
    }

    #[test]
    fn closing_history_falls_back_to_log() {
        let mut window = GitWindow::default();
        assert!(window.select(Tab::History, true));
        window.close_history();
        assert_eq!(window.tab, Tab::Log);
        assert!(window.select(Tab::Stash, true));
        window.close_history();
        assert_eq!(window.tab, Tab::Stash);
    }
}
