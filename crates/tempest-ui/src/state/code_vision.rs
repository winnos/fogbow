use super::{lsp::SymbolNode, outline::Outline};
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    sync::Arc,
};
use tempest_text::Buffer;

pub(super) fn eligible(node: &SymbolNode) -> bool {
    // The TypeScript bridge also reports top-level type aliases as Variable (13).
    matches!(node.kind, 5..=12) || (matches!(node.kind, 13 | 14) && node.depth == 0)
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct Identity {
    path: Vec<(String, u32)>,
    occurrence: usize,
}

pub(crate) struct Declaration {
    identity: Arc<Identity>,
    pub(crate) byte: usize,
    pub(crate) start: usize,
}

pub(crate) fn declarations(
    outline: &Outline,
    buffer: &Buffer,
) -> BTreeMap<usize, Vec<Declaration>> {
    let mut occurrences = HashMap::new();
    let mut lines = BTreeMap::<_, Vec<_>>::new();
    for (index, node) in outline.data.nodes.iter().enumerate() {
        if !eligible(node) {
            continue;
        }
        let mut path = Vec::new();
        let mut parent = Some(index);
        while let Some(index) = parent {
            let node = &outline.data.nodes[index];
            path.push((node.name.clone(), node.kind));
            parent = outline.data.parent[index].map(|index| index as usize);
        }
        path.reverse();
        let occurrence = occurrences.entry(path.clone()).or_insert(0);
        let identity = Arc::new(Identity {
            path,
            occurrence: *occurrence,
        });
        *occurrence += 1;
        let start = outline.live_byte(node.range.start).min(buffer.len_bytes());
        let byte = outline
            .live_byte(node.selection.start)
            .min(buffer.len_bytes());
        lines
            .entry(buffer.byte_to_line(start))
            .or_default()
            .push(Declaration {
                identity,
                byte,
                start,
            });
    }
    lines
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum QueryKind {
    Usages,
    Implementations,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) struct Job {
    identity: Arc<Identity>,
    pub(crate) kind: QueryKind,
    pub(crate) byte: usize,
    pub(crate) start: usize,
}

impl Declaration {
    pub(crate) fn jobs(&self, implementations: bool) -> impl Iterator<Item = Job> + '_ {
        let kind = self.identity.path.last().unwrap().1;
        let implementations = implementations && matches!(kind, 5 | 11);
        [
            Some(QueryKind::Usages),
            implementations.then_some(QueryKind::Implementations),
        ]
        .into_iter()
        .flatten()
        .map(|kind| Job {
            identity: self.identity.clone(),
            kind,
            byte: self.byte,
            start: self.start,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Stamp {
    pub(crate) version: u64,
    pub(crate) generation: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Count {
    pub(crate) total: usize,
    pub(crate) capped: bool,
}

impl Count {
    pub(crate) fn label(self, kind: QueryKind) -> Option<String> {
        match (kind, self.total, self.capped) {
            (QueryKind::Usages, _, true) => Some("20,000+ usages".into()),
            (QueryKind::Usages, 0, _) => Some("no usages".into()),
            (QueryKind::Usages, 1, _) => Some("1 usage".into()),
            (QueryKind::Usages, n, _) => Some(format!("{n} usages")),
            (QueryKind::Implementations, 0, _) => None,
            (QueryKind::Implementations, 1, _) => Some("1 implementation".into()),
            (QueryKind::Implementations, n, _) => Some(format!("{n} implementations")),
        }
    }
}

#[derive(Default)]
pub(crate) struct Cache {
    entries: HashMap<(Arc<Identity>, QueryKind), Entry>,
}

struct Entry {
    attempted: Stamp,
    answer: Option<(Stamp, Count)>,
}

impl Cache {
    pub(crate) fn record(&mut self, job: &Job, stamp: Stamp, count: Option<Count>) {
        let entry = self
            .entries
            .entry((job.identity.clone(), job.kind))
            .or_insert(Entry {
                attempted: stamp,
                answer: None,
            });
        entry.attempted = stamp;
        if let Some(count) = count {
            entry.answer = Some((stamp, count));
        }
    }

    pub(crate) fn retain(&mut self, declarations: &BTreeMap<usize, Vec<Declaration>>) {
        let identities: HashSet<_> = declarations
            .values()
            .flatten()
            .map(|decl| &decl.identity)
            .collect();
        self.entries
            .retain(|(identity, _), _| identities.contains(identity));
    }

    pub(crate) fn attempted(&self, job: &Job, stamp: Stamp) -> bool {
        self.entries
            .get(&(job.identity.clone(), job.kind))
            .is_some_and(|entry| entry.attempted == stamp)
    }

    pub(crate) fn count(&self, job: &Job, stamp: Option<Stamp>) -> Option<Count> {
        let (answered, count) = self
            .entries
            .get(&(job.identity.clone(), job.kind))?
            .answer?;
        stamp.is_none_or(|stamp| stamp == answered).then_some(count)
    }
}

#[derive(Default)]
pub(crate) struct Queue {
    pending: VecDeque<Job>,
    in_flight: usize,
}

impl Queue {
    pub(crate) fn replace(&mut self, jobs: impl IntoIterator<Item = Job>) {
        self.pending = jobs.into_iter().collect();
        self.in_flight = 0;
    }

    pub(crate) fn take(&mut self) -> Option<Job> {
        if self.in_flight >= 2 {
            return None;
        }
        let job = self.pending.pop_front()?;
        self.in_flight += 1;
        Some(job)
    }

    pub(crate) fn finish(&mut self) {
        self.in_flight -= 1;
    }

    pub(crate) fn is_idle(&self) -> bool {
        self.in_flight == 0 && self.pending.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::outline::OutlineData;

    fn symbol(name: &str, kind: u32, depth: u16, byte: usize) -> SymbolNode {
        SymbolNode {
            name: name.into(),
            kind,
            depth,
            range: byte..byte + 1,
            selection: byte..byte + 1,
            detail: None,
            deprecated: false,
        }
    }

    fn jobs() -> Vec<Job> {
        let outline = Outline {
            version: 1,
            generation: 1,
            data: Arc::new(OutlineData::new(
                vec![
                    symbol("A", 5, 0, 0),
                    symbol("item", 7, 1, 2),
                    symbol("variant", 13, 0, 4),
                ],
                false,
            )),
            shifts: Vec::new(),
        };
        declarations(&outline, &Buffer::new("A\ni\nv\n"))
            .values()
            .flatten()
            .flat_map(|decl| decl.jobs(true))
            .collect()
    }

    #[test]
    fn code_vision_eligibility_by_kind_and_depth() {
        for kind in 1..=26 {
            assert_eq!(
                eligible(&symbol("a", kind, 0, 0)),
                (5..=14).contains(&kind),
                "kind {kind}"
            );
            assert_eq!(
                eligible(&symbol("a", kind, 1, 0)),
                (5..=12).contains(&kind),
                "kind {kind}"
            );
        }
        let work = jobs();
        assert_eq!(
            work.iter()
                .map(|job| (job.byte, job.kind))
                .collect::<Vec<_>>(),
            [
                (0, QueryKind::Usages),
                (0, QueryKind::Implementations),
                (2, QueryKind::Usages),
                (4, QueryKind::Usages),
            ]
        );
    }

    #[test]
    fn code_vision_labels_handle_zero_singular_plural_and_capped_counts() {
        let label = |kind, total, capped| Count { total, capped }.label(kind);
        use QueryKind::*;
        assert_eq!(label(Usages, 0, false).as_deref(), Some("no usages"));
        assert_eq!(label(Usages, 1, false).as_deref(), Some("1 usage"));
        assert_eq!(label(Usages, 2, false).as_deref(), Some("2 usages"));
        assert_eq!(
            label(Usages, 20_000, true).as_deref(),
            Some("20,000+ usages")
        );
        assert_eq!(label(Implementations, 0, false), None);
        assert_eq!(
            label(Implementations, 1, false).as_deref(),
            Some("1 implementation")
        );
        assert_eq!(
            label(Implementations, 2, false).as_deref(),
            Some("2 implementations")
        );
    }

    #[test]
    fn code_vision_cache_retains_stale_count_after_version_or_generation_change() {
        let job = &jobs()[0];
        let mut cache = Cache::default();
        let first = Stamp {
            version: 1,
            generation: 1,
        };
        let count = Count {
            total: 1,
            capped: false,
        };
        cache.record(job, first, Some(count));
        assert!(cache.attempted(job, first));
        for stamp in [
            Stamp {
                version: 2,
                ..first
            },
            Stamp {
                generation: 2,
                ..first
            },
        ] {
            assert!(!cache.attempted(job, stamp));
            assert_eq!(cache.count(job, Some(stamp)), None);
            assert_eq!(cache.count(job, None), Some(count));
        }
        let refresh = Stamp {
            version: 2,
            generation: 2,
        };
        cache.record(job, refresh, None);
        assert!(cache.attempted(job, refresh));
        assert_eq!(cache.count(job, Some(refresh)), None);
        assert_eq!(cache.count(job, None), Some(count));
        let updated = Count {
            total: 2,
            capped: false,
        };
        cache.record(job, refresh, Some(updated));
        assert_eq!(cache.count(job, Some(refresh)), Some(updated));
    }

    #[test]
    fn code_vision_queue_is_ordered_bounded_and_replaced_on_viewport_change() {
        let jobs = jobs();
        let mut queue = Queue::default();
        queue.replace(jobs.clone());
        assert_eq!(queue.take().as_ref(), Some(&jobs[0]));
        assert_eq!(queue.take().as_ref(), Some(&jobs[1]));
        assert!(queue.take().is_none());
        queue.finish();
        assert_eq!(queue.take().as_ref(), Some(&jobs[2]));
        queue.replace([jobs[0].clone()]);
        assert_eq!(queue.take().as_ref(), Some(&jobs[0]));
        assert!(queue.take().is_none());
        queue.finish();
        assert!(queue.is_idle());
    }
}
