#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum FocusRegion {
    #[default]
    Tree,
    Editor,
    Query,
    Find,
    Dock,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct FocusState {
    owner: FocusRegion,
}

impl FocusState {
    pub fn set(&mut self, region: FocusRegion) {
        self.owner = region;
    }
    pub fn owns(&self, region: FocusRegion) -> bool {
        self.owner == region
    }
    pub fn owner(&self) -> FocusRegion {
        self.owner
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exactly_one_region_owns_focus_at_a_time() {
        let mut state = FocusState::default();
        for region in [
            FocusRegion::Tree,
            FocusRegion::Editor,
            FocusRegion::Query,
            FocusRegion::Find,
            FocusRegion::Dock,
            FocusRegion::Tree,
        ] {
            state.set(region);
            assert!(state.owns(region));
            assert_eq!(
                [
                    FocusRegion::Tree,
                    FocusRegion::Editor,
                    FocusRegion::Query,
                    FocusRegion::Find,
                    FocusRegion::Dock,
                ]
                .into_iter()
                .filter(|r| state.owns(*r))
                .count(),
                1
            );
        }
    }
}
