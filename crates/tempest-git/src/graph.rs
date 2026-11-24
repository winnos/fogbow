use crate::GitError;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edge {
    pub from: u16,
    pub to: u16,
    pub kind: EdgeKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EdgeKind {
    FirstParent,
    MergeParent,
    Through,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Lanes {
    slots: Vec<Option<String>>,
}

pub(crate) struct Placed {
    pub lane: u16,
    pub width: u16,
    parents: Vec<(usize, EdgeKind, bool)>,
}

impl Lanes {
    pub(crate) fn place(&mut self, oid: &str, parents: &[String]) -> Result<Placed, GitError> {
        let before = self.slots.len();
        let lane = self.waiting_for(oid).unwrap_or_else(|| self.free());
        for slot in &mut self.slots {
            if slot.as_deref() == Some(oid) {
                *slot = None;
            }
        }

        let mut parent_slots = Vec::with_capacity(parents.len());
        if let Some((first, rest)) = parents.split_first() {
            self.reserve(lane, first);
            parent_slots.push((lane, EdgeKind::FirstParent, false));
            for parent in rest {
                let waiting = self.waiting_for(parent);
                let slot = waiting.unwrap_or_else(|| self.free());
                self.reserve(slot, parent);
                parent_slots.push((slot, EdgeKind::MergeParent, waiting.is_some()));
            }
        }

        while self.slots.last() == Some(&None) {
            self.slots.pop();
        }
        let width = before.max(self.slots.len()).max(lane + 1);
        let width = u16::try_from(width)
            .map_err(|_| GitError::Parse("commit graph exceeds the lane limit".into()))?;
        Ok(Placed {
            lane: lane as u16,
            width,
            parents: parent_slots,
        })
    }

    pub(crate) fn edges_to(&self, placed: &Placed, next: Option<&str>) -> Vec<Edge> {
        let target = next.and_then(|oid| self.waiting_for(oid));
        let mut edges = Vec::new();
        for (slot, oid) in self.slots.iter().enumerate() {
            let Some(oid) = oid.as_deref() else {
                continue;
            };
            let to = if next == Some(oid) {
                target.unwrap_or(slot)
            } else {
                slot
            } as u16;
            let parent = placed.parents.iter().find(|(index, _, _)| *index == slot);
            if let Some(&(_, kind, _)) = parent {
                edges.push(Edge {
                    from: placed.lane,
                    to,
                    kind,
                });
            }
            if parent.is_none_or(|&(_, _, reused)| reused) {
                edges.push(Edge {
                    from: slot as u16,
                    to,
                    kind: EdgeKind::Through,
                });
            }
        }
        edges
    }

    fn waiting_for(&self, oid: &str) -> Option<usize> {
        self.slots
            .iter()
            .position(|slot| slot.as_deref() == Some(oid))
    }

    fn free(&self) -> usize {
        self.slots
            .iter()
            .position(Option::is_none)
            .unwrap_or(self.slots.len())
    }

    fn reserve(&mut self, slot: usize, oid: &str) {
        if slot == self.slots.len() {
            self.slots.push(Some(oid.to_owned()));
        } else {
            self.slots[slot] = Some(oid.to_owned());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use EdgeKind::{FirstParent, MergeParent, Through};

    fn walk(commits: &[(&str, &[&str])]) -> Vec<(u16, u16, Vec<Edge>)> {
        let mut lanes = Lanes::default();
        commits
            .iter()
            .enumerate()
            .map(|(index, (oid, parents))| {
                let parents = parents
                    .iter()
                    .map(|parent| (*parent).into())
                    .collect::<Vec<_>>();
                let placed = lanes.place(oid, &parents).unwrap();
                let next = commits.get(index + 1).map(|(oid, _)| *oid);
                (placed.lane, placed.width, lanes.edges_to(&placed, next))
            })
            .collect()
    }

    fn edge(from: u16, to: u16, kind: EdgeKind) -> Edge {
        Edge { from, to, kind }
    }

    #[test]
    fn linear_history() {
        assert_eq!(
            walk(&[("b", &["a"]), ("a", &[])]),
            [(0, 1, vec![edge(0, 0, FirstParent)]), (0, 1, vec![])]
        );
    }

    #[test]
    fn fork_then_merge_connects_both_parents() {
        let rows = walk(&[("m", &["b", "c"]), ("c", &["a"]), ("b", &["a"]), ("a", &[])]);
        assert_eq!(
            rows[0],
            (0, 2, vec![edge(0, 0, FirstParent), edge(0, 1, MergeParent)])
        );
        assert_eq!(rows[1].0, 1);
        assert_eq!(rows[2].0, 0);
        assert_eq!(rows[3].0, 0);
    }

    #[test]
    fn octopus_connects_every_parent_from_the_commit_lane() {
        let rows = walk(&[("m", &["a", "b", "c"]), ("a", &[]), ("b", &[]), ("c", &[])]);
        assert_eq!(
            rows[0],
            (
                0,
                3,
                vec![
                    edge(0, 0, FirstParent),
                    edge(0, 1, MergeParent),
                    edge(0, 2, MergeParent)
                ]
            )
        );
    }

    #[test]
    fn criss_cross_reuses_an_existing_merge_parent_slot() {
        let rows = walk(&[
            ("top", &["left", "right"]),
            ("left", &["a", "b"]),
            ("right", &["b", "a"]),
            ("a", &[]),
            ("b", &[]),
        ]);
        assert_eq!(
            rows[2],
            (
                1,
                3,
                vec![
                    edge(1, 0, MergeParent),
                    edge(0, 0, Through),
                    edge(1, 1, FirstParent),
                    edge(2, 2, Through)
                ]
            )
        );
    }

    #[test]
    fn disconnected_roots_need_only_one_lane() {
        assert_eq!(
            walk(&[("a", &[]), ("b", &[])]),
            [(0, 1, vec![]), (0, 1, vec![])]
        );
    }

    #[test]
    fn a_long_edge_passes_through_consecutive_rows() {
        let rows = walk(&[
            ("m", &["c", "side"]),
            ("c", &["b"]),
            ("b", &["a"]),
            ("a", &[]),
            ("side", &[]),
        ]);
        assert_eq!(rows[1].2[1], edge(1, 1, Through));
        assert_eq!(rows[2].2[1], edge(1, 1, Through));
    }

    #[test]
    fn slots_waiting_for_the_same_next_commit_converge() {
        let rows = walk(&[("m", &["b", "a"]), ("b", &["a"]), ("a", &[])]);
        assert_eq!(rows[1].2, [edge(0, 0, FirstParent), edge(1, 0, Through)]);
        assert_eq!(rows[2], (0, 2, vec![]));
    }

    #[test]
    fn an_unrelated_commit_takes_the_leftmost_available_slot() {
        let rows = walk(&[
            ("m", &["a", "b"]),
            ("a", &[]),
            ("unrelated", &[]),
            ("b", &[]),
        ]);
        assert_eq!(rows[2], (0, 2, vec![edge(1, 1, Through)]));
    }

    #[test]
    fn a_shallow_boundary_with_no_listed_parent_leaves_no_open_slot() {
        let rows = walk(&[("tip", &["boundary"]), ("boundary", &[])]);
        assert!(rows[1].2.is_empty());
    }
}
