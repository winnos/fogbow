//! The split tree and independent views onto shared documents.
use super::{
    documents::{Document, DocumentId, Documents},
    editor::Viewport,
    folds::{Fold, FoldCache, Folds},
};
use std::{cell::RefCell, collections::BTreeMap, mem, rc::Rc};
use tempest_text::{AppliedEdit, AppliedTransaction, SelectionSet};

pub type GroupId = u32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    Horizontal,
    Vertical,
}

#[derive(Debug, PartialEq)]
pub enum Node {
    Leaf(GroupId),
    Split {
        axis: Axis,
        children: Vec<Node>,
        ratios: Vec<f32>,
    },
}

impl Node {
    fn order(&self, leaves: &mut Vec<GroupId>) {
        match self {
            Self::Leaf(id) => leaves.push(*id),
            Self::Split { children, .. } => {
                for child in children {
                    child.order(leaves);
                }
            }
        }
    }

    fn split(&mut self, at: GroupId, axis: Axis, new: GroupId) -> bool {
        match self {
            Self::Leaf(id) if *id == at => {
                *self = Self::Split {
                    axis,
                    children: vec![Self::Leaf(at), Self::Leaf(new)],
                    ratios: vec![0.5; 2],
                };
                true
            }
            Self::Leaf(_) => false,
            Self::Split {
                axis: parent,
                children,
                ratios,
            } => {
                if *parent == axis
                    && let Some(index) = children.iter().position(|child| *child == Self::Leaf(at))
                {
                    children.insert(index + 1, Self::Leaf(new));
                    *ratios = vec![1. / children.len() as f32; children.len()];
                    return true;
                }
                children.iter_mut().any(|child| child.split(at, axis, new))
            }
        }
    }

    fn remove(&mut self, id: GroupId) -> bool {
        let Self::Split {
            children, ratios, ..
        } = self
        else {
            return false;
        };
        let Some(index) = children.iter().position(|child| *child == Self::Leaf(id)) else {
            return children.iter_mut().any(|child| child.remove(id));
        };
        children.remove(index);
        ratios.remove(index);
        if children.len() == 1 {
            *self = children.pop().unwrap();
        } else {
            let sum: f32 = ratios.iter().sum();
            let even = 1. / ratios.len() as f32;
            for ratio in ratios {
                *ratio = if sum > 0. { *ratio / sum } else { even };
            }
        }
        true
    }
}

#[derive(Debug)]
pub struct Group {
    pub id: GroupId,
    pub tabs: Vec<DocumentId>,
    pub active: Option<DocumentId>,
}

impl Group {
    fn new(id: GroupId) -> Self {
        Self {
            id,
            tabs: Vec::new(),
            active: None,
        }
    }

    fn add_tab(&mut self, doc: DocumentId) {
        if let Err(index) = self.tabs.binary_search(&doc) {
            self.tabs.insert(index, doc);
            self.active.get_or_insert(doc);
        }
    }
}

#[derive(Debug)]
pub struct Removal {
    pub next_active: Option<DocumentId>,
    pub group_removed: bool,
    pub focus: GroupId,
}

pub struct EditorGroups {
    root: Node,
    groups: BTreeMap<GroupId, Group>,
    focused: GroupId,
    next: GroupId,
}

impl Default for EditorGroups {
    fn default() -> Self {
        Self {
            root: Node::Leaf(0),
            groups: BTreeMap::from([(0, Group::new(0))]),
            focused: 0,
            next: 1,
        }
    }
}

impl EditorGroups {
    pub fn is_split(&self) -> bool {
        self.groups.len() > 1
    }

    pub fn focused(&self) -> GroupId {
        self.focused
    }

    pub fn group(&self, id: GroupId) -> Option<&Group> {
        self.groups.get(&id)
    }

    pub fn root(&self) -> &Node {
        &self.root
    }

    pub fn order(&self) -> Vec<GroupId> {
        let mut leaves = Vec::with_capacity(self.groups.len());
        self.root.order(&mut leaves);
        leaves
    }

    pub fn step(&self, from: GroupId, forward: bool) -> GroupId {
        let order = self.order();
        let Some(index) = order.iter().position(|id| *id == from) else {
            return self.focused;
        };
        let len = order.len();
        order[if forward {
            (index + 1) % len
        } else {
            (index + len - 1) % len
        }]
    }

    pub fn other(&self, from: GroupId) -> Option<GroupId> {
        self.is_split().then(|| self.step(from, true))
    }

    pub fn showing(&self, doc: DocumentId) -> Vec<GroupId> {
        self.order()
            .into_iter()
            .filter(|id| self.groups[id].tabs.binary_search(&doc).is_ok())
            .collect()
    }

    pub fn split(&mut self, at: GroupId, axis: Axis) -> GroupId {
        let new = self.next;
        assert!(self.root.split(at, axis, new), "missing split group {at}");
        self.next += 1;
        self.groups.insert(new, Group::new(new));
        new
    }

    pub fn add_tab(&mut self, group: GroupId, doc: DocumentId) {
        self.groups.get_mut(&group).unwrap().add_tab(doc);
    }

    pub fn remove_tab(&mut self, group: GroupId, doc: DocumentId) -> Removal {
        let tab_group = self.groups.get_mut(&group).unwrap();
        let mut group_removed = false;
        if let Ok(index) = tab_group.tabs.binary_search(&doc) {
            tab_group.tabs.remove(index);
            if tab_group.active == Some(doc) {
                tab_group.active = tab_group
                    .tabs
                    .get(index)
                    .or_else(|| tab_group.tabs.last())
                    .copied();
            }
            if tab_group.tabs.is_empty() && self.is_split() {
                self.remove_group(group);
                group_removed = true;
            }
        }
        let next_active = self
            .groups
            .get(&group)
            .unwrap_or(&self.groups[&self.focused])
            .active;
        Removal {
            next_active,
            group_removed,
            focus: self.focused,
        }
    }

    pub fn activate(&mut self, group: GroupId, doc: DocumentId) {
        let group = self.groups.get_mut(&group).unwrap();
        assert!(
            group.tabs.binary_search(&doc).is_ok(),
            "missing tab {doc} in group {}",
            group.id
        );
        group.active = Some(doc);
    }

    pub fn focus(&mut self, group: GroupId) -> bool {
        if group == self.focused || !self.groups.contains_key(&group) {
            return false;
        }
        self.focused = group;
        true
    }

    pub fn unsplit(&mut self, group: GroupId) -> GroupId {
        let Some(target) = self
            .other(group)
            .filter(|_| self.groups.contains_key(&group))
        else {
            return self.focused;
        };
        self.merge_group(group, target);
        target
    }

    pub fn unsplit_all(&mut self) -> GroupId {
        let order = self.order();
        let first = order[0];
        for &id in &order[1..] {
            self.merge_group(id, first);
        }
        first
    }

    pub fn document_closed(&mut self, doc: DocumentId) {
        let focused = self.focused;
        // Choose a surviving neighbour after removing the other memberships.
        if self.is_split() {
            for id in self.showing(doc).into_iter().filter(|id| *id != focused) {
                self.remove_tab(id, doc);
            }
        }
        self.remove_tab(focused, doc);
    }

    /// Resize the children on either side of a splitter. The ratio is measured
    /// against the whole split, and other children's shares stay the same.
    pub fn set_ratio(&mut self, path: &[usize], index: usize, ratio: f32) {
        let mut node = &mut self.root;
        for &child in path {
            let Node::Split { children, .. } = node else {
                return;
            };
            let Some(next) = children.get_mut(child) else {
                return;
            };
            node = next;
        }
        if let Node::Split { ratios, .. } = node
            && index < ratios.len().saturating_sub(1)
            && ratio.is_finite()
        {
            let total = ratios[index] + ratios[index + 1];
            let ratio = ratio.clamp(0., total);
            ratios[index] = ratio;
            ratios[index + 1] = total - ratio;
        }
    }

    fn remove_group(&mut self, group: GroupId) -> Group {
        if self.focused == group {
            let order = self.order();
            let index = order.iter().position(|id| *id == group).unwrap();
            self.focused = order
                .get(index + 1)
                .copied()
                .unwrap_or_else(|| order[index - 1]);
        }
        self.root.remove(group);
        self.groups.remove(&group).unwrap()
    }

    fn merge_group(&mut self, source: GroupId, target: GroupId) {
        let was_focused = self.focused == source;
        let removed = self.remove_group(source);
        let target = self.groups.get_mut(&target).unwrap();
        let active = target.active.or(removed.active);
        for doc in removed.tabs {
            target.add_tab(doc);
        }
        target.active = active;
        if was_focused {
            self.focused = target.id;
        }
    }
}

#[derive(Clone, Default)]
pub struct ViewExtras {
    pub column: super::column::ColumnState,
    pub wrap: ViewWrap,
}

#[derive(Clone, Default)]
pub struct ViewWrap {
    pub override_on: Option<bool>,
}

pub struct EditorView {
    pub selections: SelectionSet,
    pub viewport: Rc<RefCell<Viewport>>,
    pub folds: Folds,
    pub fold_cache: FoldCache,
    pub extras: ViewExtras,
}

pub struct Views {
    pub live: GroupId,
    pub extras: ViewExtras,
    pub parked: Vec<(GroupId, EditorView)>,
    /// Shared by every pane: the unit depends only on the text and its configuration.
    pub indent_unit: super::indent_guides::UnitCache,
}

impl Views {
    pub(crate) fn new(group: GroupId) -> Self {
        Self {
            live: group,
            extras: ViewExtras::default(),
            parked: Vec::new(),
            indent_unit: Default::default(),
        }
    }

    fn parked_index(&self, group: GroupId) -> Option<usize> {
        self.parked.iter().position(|(id, _)| *id == group)
    }
}

pub struct ViewRef<'a> {
    pub selections: &'a SelectionSet,
    pub viewport: &'a Rc<RefCell<Viewport>>,
    pub folds: &'a Folds,
    pub fold_cache: &'a FoldCache,
    pub extras: &'a ViewExtras,
}

impl Document {
    pub(crate) fn make_live(&mut self, group: GroupId) {
        if self.views.live == group {
            return;
        }
        let view = self
            .views
            .parked_index(group)
            .map(|index| self.views.parked.swap_remove(index).1)
            .unwrap_or_else(|| self.clone_live_view());
        let EditorView {
            selections,
            viewport,
            folds,
            fold_cache,
            extras,
        } = view;
        let previous = EditorView {
            selections: mem::replace(&mut self.selections, selections),
            viewport: mem::replace(&mut self.viewport, viewport),
            folds: mem::replace(&mut self.folds, folds),
            fold_cache: mem::replace(&mut self.fold_cache, fold_cache),
            extras: mem::replace(&mut self.views.extras, extras),
        };
        let previous_group = mem::replace(&mut self.views.live, group);
        self.views.parked.push((previous_group, previous));
    }

    pub(crate) fn park_clone(&mut self, group: GroupId) {
        if group != self.views.live && self.views.parked_index(group).is_none() {
            self.views.parked.push((group, self.clone_live_view()));
        }
    }

    fn clone_live_view(&self) -> EditorView {
        self.clone_group_view(self.views.live)
    }

    pub(crate) fn park_clone_from(&mut self, source: GroupId, target: GroupId) {
        let view = self.clone_group_view(source);
        self.views.parked.push((target, view));
    }

    fn clone_group_view(&self, group: GroupId) -> EditorView {
        let view = self.view_of(group);
        let mut viewport = view.viewport.borrow().clone();
        viewport.hovered = false;
        viewport.scrolling = false;
        EditorView {
            selections: view.selections.clone(),
            viewport: Rc::new(RefCell::new(viewport)),
            folds: view.folds.clone(),
            fold_cache: FoldCache::default(),
            extras: view.extras.clone(),
        }
    }

    /// Keep the destination's view when both groups already show the tab.
    pub(crate) fn move_view(&mut self, source: GroupId, target: GroupId) {
        if self.views.live == target || self.views.parked_index(target).is_some() {
            self.drop_view(source, &[target]);
        } else if self.views.live == source {
            self.views.live = target;
        } else if let Some(index) = self.views.parked_index(source) {
            self.views.parked[index].0 = target;
        }
    }

    pub(crate) fn drop_view(&mut self, group: GroupId, remaining: &[GroupId]) {
        if self.views.live == group
            && let Some(&next) = remaining.first()
        {
            self.make_live(next);
        }
        if let Some(index) = self.views.parked_index(group) {
            self.views.parked.swap_remove(index);
        }
    }

    pub(crate) fn view_of(&self, group: GroupId) -> ViewRef<'_> {
        if self.views.live == group {
            return ViewRef {
                selections: &self.selections,
                viewport: &self.viewport,
                folds: &self.folds,
                fold_cache: &self.fold_cache,
                extras: &self.views.extras,
            };
        }
        let view =
            &self.views.parked[self.views.parked_index(group).expect("missing parked view")].1;
        ViewRef {
            selections: &view.selections,
            viewport: &view.viewport,
            folds: &view.folds,
            fold_cache: &view.fold_cache,
            extras: &view.extras,
        }
    }

    pub(crate) fn view_folds_mut(&mut self, group: GroupId) -> &mut Folds {
        if self.views.live == group {
            return &mut self.folds;
        }
        let index = self.views.parked_index(group).expect("missing parked view");
        &mut self.views.parked[index].1.folds
    }

    pub(crate) fn views_edited(&mut self, records: &[AppliedTransaction], preserve_headers: bool) {
        for viewport in std::iter::once(&self.viewport)
            .chain(self.views.parked.iter().map(|(_, view)| &view.viewport))
        {
            let mut viewport = viewport.borrow_mut();
            if let Some(map) = &mut viewport.wrap {
                Rc::make_mut(map).edited(records);
            }
            viewport.sticky.edited(records);
        }
        for (_, view) in &mut self.views.parked {
            let mut viewport = view.viewport.borrow_mut();
            let old_head = Some(view.selections.selections[0].head);
            let last_was_primary = viewport.last_head == old_head;
            let settled_was_primary = viewport.settled_input_head == old_head;
            // A parked block keeps its virtual carets while every edit stays outside it.
            let mut block_span = view
                .extras
                .column
                .block_for(&view.selections)
                .map(|block| block_bytes(&block.set));
            let had_block = block_span.is_some();
            for edit in records.iter().flat_map(|record| &record.edits) {
                for selection in &mut view.selections.selections {
                    selection.anchor = shift_anchor(selection.anchor, edit);
                    selection.head = shift_anchor(selection.head, edit);
                }
                block_span = block_span
                    .filter(|span| {
                        edit.old_range.start > span.end || edit.old_range.end < span.start
                    })
                    .map(|span| shift_anchor(span.start, edit)..shift_anchor(span.end, edit));
                let shift = |byte| shift_anchor(byte, edit);
                viewport.last_head = viewport.last_head.map(shift);
                viewport.settled_input_head = viewport.settled_input_head.map(shift);
                viewport.settled_input_find = viewport.settled_input_find.map(shift);
                if let Some((byte, remainder)) = viewport.top_text {
                    viewport.top_text = Some((shift(byte), remainder));
                    viewport.restore_top = true;
                }
            }
            view.selections.normalize();
            // A merge can move the primary head beyond either mapped endpoint.
            let head = Some(view.selections.selections[0].head);
            if last_was_primary {
                viewport.last_head = head;
            }
            if settled_was_primary {
                viewport.settled_input_head = head;
            }
            if had_block {
                let column = &mut view.extras.column;
                match column.block.as_mut() {
                    Some(block)
                        if block_span.is_some()
                            && block.set.selections.len() == view.selections.selections.len() =>
                    {
                        block.set = view.selections.clone();
                        block.remeasure_corners = true;
                    }
                    _ => column.block = None,
                }
            }
            view.folds
                .edited_with_header_policy(records, preserve_headers);
        }
    }

    pub(crate) fn sync_view_language(&mut self, language: Option<&'static str>) -> bool {
        let parked = self
            .views
            .parked
            .iter_mut()
            .map(|(_, view)| &mut view.folds);
        self.syntax.sync_language(&mut self.folds, parked, language)
    }

    pub(crate) fn view_folds(&self) -> impl Iterator<Item = &Folds> {
        std::iter::once(&self.folds).chain(self.views.parked.iter().map(|(_, view)| &view.folds))
    }

    pub(crate) fn validate_view_folds(&mut self, candidates: &[Fold]) -> bool {
        let parked = self
            .views
            .parked
            .iter_mut()
            .map(|(_, view)| &mut view.folds);
        let mut changed = false;
        for folds in std::iter::once(&mut self.folds).chain(parked) {
            let generation = folds.generation;
            folds.validate(candidates);
            changed |= generation != folds.generation;
        }
        changed
    }
}

fn block_bytes(set: &SelectionSet) -> std::ops::Range<usize> {
    let start = set.selections.iter().map(|s| s.range().start).min();
    let end = set.selections.iter().map(|s| s.range().end).max();
    start.unwrap_or(0)..end.unwrap_or(0)
}

pub(crate) fn shift_anchor(byte: usize, edit: &AppliedEdit) -> usize {
    if byte < edit.old_range.start {
        byte
    } else {
        // Keep an anchor attached to the original text after an insertion.
        edit.new_range.end + byte.saturating_sub(edit.old_range.end)
    }
}

impl Documents {
    pub(crate) fn groups_transition(
        &mut self,
        active: Option<DocumentId>,
        remove: Option<DocumentId>,
    ) -> Option<DocumentId> {
        let active = if let Some(id) = remove {
            self.groups.document_closed(id);
            self.groups.group(self.groups.focused()).unwrap().active
        } else {
            active
        };
        let focused = self.groups.focused();
        if let Some(id) = active {
            self.groups.add_tab(focused, id);
            self.groups.activate(focused, id);
            self.get_mut(id).unwrap().make_live(focused);
        }
        active
    }

    /// A loading tab can resolve to a document already open under another path.
    pub(crate) fn redirect_group_tabs(&mut self, alias: DocumentId, canonical: DocumentId) {
        for group in self.groups.showing(alias) {
            let was_active = self.groups.group(group).unwrap().active == Some(alias);
            self.groups.add_tab(group, canonical);
            if was_active {
                self.groups.activate(group, canonical);
            }
            self.get_mut(canonical).unwrap().park_clone(group);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::documents::DocumentEdit;
    use std::time::Duration;
    use tempest_text::{Buffer, Change, EditKind, Selection, Transaction};

    fn open(documents: &mut Documents, name: &str) -> DocumentId {
        documents.request_open(name.into(), None).unwrap().id
    }

    #[test]
    fn a_single_group_owns_every_tab_in_id_order() {
        let mut documents = Documents::default();
        let ids = ["z.ts", "a.ts", "b.ts"].map(|name| open(&mut documents, name));
        documents.switch(ids[0]);
        let groups = &documents.groups;
        let group = groups.group(groups.focused()).unwrap();
        assert_eq!(groups.order(), [group.id]);
        assert_eq!(group.tabs, ids);
        assert_eq!(group.active, Some(ids[0]));
        assert_eq!(documents.active, group.active);
    }

    #[test]
    fn split_right_then_down_nests_two_levels() {
        let mut groups = EditorGroups::default();
        let a = groups.focused();
        let b = groups.split(a, Axis::Horizontal);
        let c = groups.split(b, Axis::Vertical);
        assert_eq!(groups.order(), [a, b, c]);
        assert_eq!(
            groups.root(),
            &Node::Split {
                axis: Axis::Horizontal,
                children: vec![
                    Node::Leaf(a),
                    Node::Split {
                        axis: Axis::Vertical,
                        children: vec![Node::Leaf(b), Node::Leaf(c)],
                        ratios: vec![0.5; 2],
                    },
                ],
                ratios: vec![0.5; 2],
            }
        );
        groups.set_ratio(&[1], 0, 0.75);
        let Node::Split {
            children, ratios, ..
        } = groups.root()
        else {
            panic!("root split")
        };
        let Node::Split { ratios: nested, .. } = &children[1] else {
            panic!("nested split")
        };
        assert_eq!(ratios, &[0.5, 0.5]);
        assert_eq!(nested, &[0.75, 0.25]);
    }

    #[test]
    fn splitting_along_the_parent_axis_adds_a_sibling() {
        let mut groups = EditorGroups::default();
        let a = groups.focused();
        let b = groups.split(a, Axis::Horizontal);
        groups.set_ratio(&[], 0, 0.75);
        let c = groups.split(a, Axis::Horizontal);
        assert_eq!(
            groups.root(),
            &Node::Split {
                axis: Axis::Horizontal,
                children: vec![Node::Leaf(a), Node::Leaf(c), Node::Leaf(b)],
                ratios: vec![1. / 3.; 3],
            }
        );
    }

    #[test]
    fn closing_a_groups_last_tab_removes_it_and_collapses_the_parent() {
        let mut groups = EditorGroups::default();
        let a = groups.focused();
        let b = groups.split(a, Axis::Vertical);
        groups.add_tab(a, 1);
        groups.add_tab(b, 2);
        assert!(!groups.focus(a));
        let removal = groups.remove_tab(a, 1);
        assert!(removal.group_removed);
        assert_eq!(removal.focus, b);
        assert_eq!(removal.next_active, Some(2));
        assert_eq!(groups.root(), &Node::Leaf(b));
    }

    #[test]
    fn the_last_group_survives_without_tabs() {
        let mut documents = Documents::default();
        let group = documents.groups.focused();
        let doc = open(&mut documents, "a.ts");
        documents.close(doc);
        assert_eq!(documents.groups.root(), &Node::Leaf(group));
        assert!(documents.groups.group(group).unwrap().tabs.is_empty());
        assert_eq!(documents.groups.group(group).unwrap().active, None);
        assert_eq!(documents.active, None);
    }

    #[test]
    fn step_wraps_in_depth_first_order() {
        let mut groups = EditorGroups::default();
        let a = groups.focused();
        assert_eq!(groups.other(a), None);
        let b = groups.split(a, Axis::Horizontal);
        let c = groups.split(a, Axis::Vertical);
        assert_eq!(groups.order(), [a, c, b]);
        for (from, next, previous) in [(a, c, b), (c, b, a), (b, a, c)] {
            assert_eq!(groups.step(from, true), next);
            assert_eq!(groups.step(from, false), previous);
            assert_eq!(groups.other(from), Some(next));
        }
    }

    #[test]
    fn unsplit_merges_tabs_into_the_neighbour_without_duplicates() {
        let mut groups = EditorGroups::default();
        let a = groups.focused();
        let b = groups.split(a, Axis::Horizontal);
        let c = groups.split(b, Axis::Vertical);
        groups.add_tab(a, 1);
        groups.add_tab(a, 3);
        groups.add_tab(b, 2);
        groups.add_tab(b, 1);
        groups.add_tab(c, 4);
        assert_eq!(groups.unsplit(a), b);
        assert_eq!(groups.focused(), b);
        assert_eq!(groups.group(b).unwrap().tabs, [1, 2, 3]);
        assert_eq!(groups.group(b).unwrap().active, Some(2));
        assert_eq!(groups.unsplit_all(), b);
        assert_eq!(groups.root(), &Node::Leaf(b));
        assert_eq!(groups.group(b).unwrap().tabs, [1, 2, 3, 4]);
    }

    const SOURCE: &str = "pre\nhead\nbody\n}\npost\n";

    fn two_views() -> (Documents, DocumentId, GroupId, GroupId) {
        let mut documents = Documents::default();
        let id = open(&mut documents, "a.ts");
        let a = documents.groups.focused();
        let b = documents.groups.split(a, Axis::Horizontal);
        documents.groups.add_tab(b, id);
        documents.get_mut(id).unwrap().buffer = Some(Buffer::new(SOURCE));
        (documents, id, a, b)
    }

    fn fold(doc: &mut Document) {
        assert!(doc.folds.insert(
            doc.buffer.as_ref().unwrap(),
            Fold {
                start: SOURCE.find("\nbody").unwrap(),
                end: SOURCE.find("\npost").unwrap(),
                closer: None,
            },
        ));
    }

    fn insert_line(doc: &mut Document) -> Vec<AppliedTransaction> {
        let caret = doc.selections.clone();
        let transaction = Transaction::new(
            vec![Change::new(0..0, "up\n")],
            caret,
            SelectionSet::caret(3),
        );
        doc.apply(&transaction, EditKind::Isolated, Duration::ZERO)
            .unwrap()
    }

    #[test]
    fn make_live_moves_every_view_field() {
        let (mut documents, id, a, b) = two_views();
        let doc = documents.get_mut(id).unwrap();
        doc.selections = SelectionSet::caret(2);
        doc.viewport.borrow_mut().y = 24.;
        fold(doc);
        let a_viewport = doc.viewport.clone();
        let record = Transaction::new(Vec::new(), doc.selections.clone(), doc.selections.clone())
            .apply(doc.buffer.as_mut().unwrap(), &mut doc.selections)
            .unwrap();
        let cache = doc.fold_cache.previewed(&doc.folds, 0, 0, &record);
        doc.make_live(b);
        assert_eq!(doc.views.live, b);
        assert!(doc.folds.header(1).is_some());
        assert!(!Rc::ptr_eq(&a_viewport, &doc.viewport));
        assert!(!Rc::ptr_eq(
            &cache,
            &doc.fold_cache.previewed(&doc.folds, 0, 0, &record)
        ));
        doc.selections = SelectionSet::caret(0);
        doc.viewport.borrow_mut().y = 8.;
        doc.view_folds_mut(b).clear();
        doc.make_live(a);
        assert_eq!(doc.views.live, a);
        assert_eq!(doc.selections, SelectionSet::caret(2));
        assert!(Rc::ptr_eq(&a_viewport, &doc.viewport));
        assert_eq!(doc.viewport.borrow().y, 24.);
        assert!(doc.folds.header(1).is_some());
        assert!(Rc::ptr_eq(
            &cache,
            &doc.fold_cache.previewed(&doc.folds, 0, 0, &record)
        ));
        let parked = doc.view_of(b);
        assert_eq!(*parked.selections, SelectionSet::caret(0));
        assert_eq!(parked.viewport.borrow().y, 8.);
        assert!(parked.folds.is_empty());
    }

    #[test]
    fn a_new_pane_starts_from_the_live_view() {
        let (mut documents, id, a, b) = two_views();
        let doc = documents.get_mut(id).unwrap();
        doc.selections = SelectionSet::caret(3);
        doc.viewport.borrow_mut().y = 17.;
        doc.park_clone(b);
        assert_eq!(*doc.view_of(b).selections, doc.selections);
        assert_eq!(doc.view_of(b).viewport.borrow().y, 17.);
        assert!(!Rc::ptr_eq(
            doc.view_of(a).viewport,
            doc.view_of(b).viewport
        ));
        doc.make_live(b);
        doc.drop_view(b, &[a]);
        assert_eq!(doc.views.live, a);
        assert!(doc.views.parked.is_empty());
    }

    #[test]
    fn edits_shift_parked_selections_and_folds() {
        let (mut documents, id, a, b) = two_views();
        let doc = documents.get_mut(id).unwrap();
        doc.selections = SelectionSet::caret(5);
        fold(doc);
        let start = doc.folds.header(1).unwrap().start;
        doc.make_live(b);
        insert_line(doc);
        let parked = doc.view_of(a);
        assert_eq!(*parked.selections, SelectionSet::caret(8));
        assert_eq!(parked.folds.header(2).unwrap().start, start + 3);
    }

    #[test]
    fn edits_shift_parked_viewport_anchors_without_requesting_a_reveal() {
        let (mut documents, id, a, b) = two_views();
        let doc = documents.get_mut(id).unwrap();
        doc.selections = SelectionSet::caret(5);
        {
            let mut viewport = doc.viewport.borrow_mut();
            viewport.y = 60.;
            viewport.height = 20.;
            viewport.last_head = Some(5);
            viewport.settled_input_head = Some(5);
            viewport.settled_input_find = Some(10);
        }
        doc.make_live(b);
        insert_line(doc);
        let parked = doc.view_of(a);
        let viewport = parked.viewport.borrow();
        assert_eq!(
            viewport.last_head,
            Some(parked.selections.selections[0].head)
        );
        assert_eq!(viewport.settled_input_head, Some(8));
        assert_eq!(viewport.settled_input_find, Some(13));
        assert_eq!(viewport.y, 60.);
        assert!(!viewport.reveal_caret);
    }

    #[test]
    fn a_joined_accept_shifts_the_parked_view() {
        let (mut documents, id, a, b) = two_views();
        let doc = documents.get_mut(id).unwrap();
        doc.selections = SelectionSet::caret(5);
        fold(doc);
        let start = doc.folds.header(1).unwrap().start;
        doc.viewport.borrow_mut().top_text = Some((5, 2.));
        doc.make_live(b);
        let transaction = Transaction::new(
            vec![Change::new(0..0, "up\n")],
            doc.selections.clone(),
            SelectionSet::caret(3),
        );
        let mut group = None;
        doc.apply(
            DocumentEdit::JoinedAccept(&transaction, &[None], &mut group),
            EditKind::Isolated,
            Duration::ZERO,
        )
        .unwrap();
        assert!(group.is_some());
        let parked = doc.view_of(a);
        assert_eq!(*parked.selections, SelectionSet::caret(8));
        assert_eq!(parked.folds.header(2).unwrap().start, start + 3);
        let viewport = parked.viewport.borrow();
        assert_eq!(viewport.top_text, Some((8, 2.)));
        assert!(viewport.restore_top);
    }

    #[test]
    fn the_parked_viewport_tracks_the_primary_head_when_selections_merge() {
        let (mut documents, id, a, b) = two_views();
        let doc = documents.get_mut(id).unwrap();
        doc.selections = SelectionSet {
            selections: vec![Selection::caret(0), Selection { anchor: 3, head: 5 }],
        };
        doc.viewport.borrow_mut().last_head = Some(0);
        doc.make_live(b);
        let transaction = Transaction::new(
            vec![Change::new(0..3, "")],
            doc.selections.clone(),
            SelectionSet::caret(0),
        );
        doc.apply(&transaction, EditKind::Isolated, Duration::ZERO)
            .unwrap();
        let parked = doc.view_of(a);
        assert_eq!(
            parked.selections.selections,
            [Selection { anchor: 0, head: 2 }]
        );
        assert_eq!(parked.viewport.borrow().last_head, Some(2));
    }

    #[test]
    fn changing_the_syntax_language_clears_the_parked_folds() {
        let (mut documents, id, _, b) = two_views();
        let doc = documents.get_mut(id).unwrap();
        doc.sync_view_language(Some("typescript"));
        fold(doc);
        doc.park_clone(b);
        assert!(!doc.view_of(b).folds.is_empty());
        assert!(doc.sync_view_language(Some("tsx")));
        assert!(doc.view_of(b).folds.is_empty());
        assert!(
            !doc.folds
                .suspect_windows(doc.buffer.as_ref().unwrap())
                .is_empty()
        );
    }

    #[test]
    fn undo_restores_selections_into_the_live_view_only() {
        let (mut documents, id, a, b) = two_views();
        let doc = documents.get_mut(id).unwrap();
        doc.selections = SelectionSet::caret(5);
        doc.make_live(b);
        doc.selections = SelectionSet::caret(2);
        insert_line(doc);
        assert_eq!(*doc.view_of(a).selections, SelectionSet::caret(8));
        doc.apply(DocumentEdit::Undo, EditKind::Isolated, Duration::ZERO)
            .unwrap();
        assert_eq!(*doc.view_of(b).selections, SelectionSet::caret(2));
        assert_eq!(*doc.view_of(a).selections, SelectionSet::caret(5));
        doc.apply(DocumentEdit::Redo, EditKind::Isolated, Duration::ZERO)
            .unwrap();
        assert_eq!(*doc.view_of(b).selections, SelectionSet::caret(3));
        assert_eq!(*doc.view_of(a).selections, SelectionSet::caret(8));
    }

    #[test]
    fn closing_a_document_removes_it_from_every_group() {
        let (mut documents, id, a, b) = two_views();
        let doc = documents.get_mut(id).unwrap();
        doc.park_clone(b);
        let parked = Rc::downgrade(doc.view_of(b).viewport);
        documents.close(id);
        assert!(documents.groups.showing(id).is_empty());
        assert_eq!(documents.groups.root(), &Node::Leaf(a));
        assert!(documents.get(id).is_none());
        assert!(parked.upgrade().is_none());
    }

    #[test]
    fn closing_a_tab_never_pulls_a_tab_from_another_group() {
        let mut documents = Documents::default();
        let a = documents.groups.focused();
        let first = open(&mut documents, "first.ts");
        let second = open(&mut documents, "second.ts");
        let b = documents.groups.split(a, Axis::Horizontal);
        assert!(documents.groups.focus(b));
        let third = open(&mut documents, "third.ts");
        assert!(documents.groups.focus(a));
        documents.switch(second);
        documents.close(second);
        assert_eq!(documents.active, Some(first));
        assert_eq!(documents.groups.focused(), a);
        assert_eq!(documents.groups.group(a).unwrap().tabs, [first]);
        assert_eq!(documents.groups.group(b).unwrap().tabs, [third]);
    }

    #[test]
    fn a_pending_alias_resolves_to_the_shared_document_in_its_original_group() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("a.ts");
        let alias = temp.path().join("alias.ts");
        std::fs::write(&path, "const value = 1;").unwrap();
        std::os::unix::fs::symlink(&path, &alias).unwrap();
        let mut documents = Documents::default();
        let a = documents.groups.focused();
        let request = documents.request_open(path.clone(), None).unwrap();
        documents.complete_open(request.id, Ok(tempest_project::open_file(path).unwrap()));
        let b = documents.groups.split(a, Axis::Horizontal);
        documents.groups.focus(b);
        let duplicate = documents.request_open(alias.clone(), None).unwrap();
        documents.groups.focus(a);
        documents.switch(request.id);
        documents.complete_open(duplicate.id, Ok(tempest_project::open_file(alias).unwrap()));
        assert_eq!(documents.tabs.len(), 1);
        assert_eq!(documents.active, Some(request.id));
        assert_eq!(documents.groups.showing(request.id), [a, b]);
        assert_eq!(documents.groups.group(b).unwrap().active, Some(request.id));
        let doc = documents.get(request.id).unwrap();
        assert!(!Rc::ptr_eq(
            doc.view_of(a).viewport,
            doc.view_of(b).viewport
        ));
    }
}
