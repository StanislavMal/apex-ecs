//! A directed graph over a generational arena, with the traversals a scheduler needs.
//!
//! [`Graph<N>`] stores node data `N` in an arena addressed by [`thunderdome::Index`], keeps
//! incoming and outgoing adjacency lists per node, and offers path queries, a cached topological
//! sort and grouping into parallel levels. Removing a node leaves its slot free for reuse; every
//! algorithm works over the slots that are live, so removals never invalidate the indices of the
//! remaining nodes.
//!
//! The scheduler keeps the dependency graph of its systems in a [`Graph`]: one node per system,
//! one edge per ordering constraint or access conflict (why an edge exists is kept beside the
//! graph, in the scheduler's edge list). It uses [`Graph::has_path`] to avoid adding an edge that
//! would close a cycle, and [`Graph::parallel_levels`] to group systems into batches that may run
//! at the same time.

/// Traversals and orderings of a [`Graph`]: path queries, topological sort and parallel levels.
pub(crate) mod algorithms;

use smallvec::SmallVec;
use thiserror::Error;
use thunderdome::{Arena, Index};

/// A directed graph with node data `N`.
///
/// Nodes and edges are addressed by [`Index`] values returned when they are added. Several
/// edges between the same pair of nodes, and self-loops, are allowed. Removing a node frees its
/// slot for reuse; the indices of the other nodes stay valid, and an index of a removed node no
/// longer resolves (its generation no longer matches).
pub(crate) struct Graph<N> {
    pub(crate) nodes: Arena<N>,
    pub(crate) edges: Arena<EdgeData>,

    /// Outgoing edges for each node slot (we store edge indices).
    pub(crate) adjacency_out: Vec<SmallVec<[Index; 4]>>,
    /// Incoming edges for each node slot (we store edge indices).
    pub(crate) adjacency_in: Vec<SmallVec<[Index; 4]>>,

    /// Cache of the topological sort.
    pub(crate) cached_topological: Option<Vec<Index>>,
    /// Graph-modification flag.
    pub(crate) dirty: bool,

    /// visited buffer for has_path - avoids an allocation on each call.
    pub(crate) bfs_visited: Vec<bool>,
    /// queue buffer for has_path - avoids an allocation on each call.
    pub(crate) bfs_queue: Vec<Index>,
}

/// One directed edge of a [`Graph`]: its endpoints.
#[derive(Clone)]
pub(crate) struct EdgeData {
    /// The node the edge starts at.
    pub from: Index,
    /// The node the edge points to.
    pub to: Index,
}

/// An error returned by the fallible operations of a [`Graph`].
#[derive(Debug, Error)]
pub(crate) enum GraphError {
    /// The graph contains a cycle, so it has no topological order.
    #[error("Cycle detected in graph")]
    CycleDetected,
}

impl<N> Default for Graph<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<N> Graph<N> {
    /// Creates an empty graph.
    pub fn new() -> Self {
        Self {
            nodes: Arena::new(),
            edges: Arena::new(),
            adjacency_out: Vec::new(),
            adjacency_in: Vec::new(),
            cached_topological: None,
            dirty: false,
            bfs_visited: Vec::new(),
            bfs_queue: Vec::new(),
        }
    }

    #[inline]
    fn index_to_usize(&self, idx: Index) -> usize {
        idx.slot() as usize
    }

    #[inline]
    fn ensure_slot_capacity(&mut self, slot: usize) {
        if slot >= self.adjacency_out.len() {
            self.adjacency_out.resize(slot + 1, SmallVec::new());
            self.adjacency_in.resize(slot + 1, SmallVec::new());
        }
    }

    #[inline]
    fn mark_dirty(&mut self) {
        self.dirty = true;
        self.cached_topological = None;
    }

    // ── Nodes ─────────────────────────────────────────────────────────────

    /// Adds a node with `data` and returns its index.
    pub fn add_node(&mut self, data: N) -> Index {
        self.mark_dirty();
        let idx = self.nodes.insert(data);
        let slot = self.index_to_usize(idx);
        self.ensure_slot_capacity(slot);

        // If the slot was reused after removal — guarantee clean adjacency.
        self.adjacency_out[slot].clear();
        self.adjacency_in[slot].clear();

        idx
    }

    /// Removes a node and every edge that starts or ends at it.
    ///
    /// Returns the node data, or `None` if `node` is not a live node.
    pub fn remove_node(&mut self, node: Index) -> Option<N> {
        self.nodes.get(node)?;

        self.mark_dirty();

        let slot = self.index_to_usize(node);
        self.ensure_slot_capacity(slot);

        // Collect all incident edges. Duplicates are possible (self-loop),
        // so we dedup via FxHashSet.
        use rustc_hash::FxHashSet;
        let mut incident: FxHashSet<Index> = FxHashSet::default();

        for &e in &self.adjacency_out[slot] {
            incident.insert(e);
        }
        for &e in &self.adjacency_in[slot] {
            incident.insert(e);
        }

        for e in incident {
            self.remove_edge(e);
        }

        // Clear the slot's adjacency lists.
        self.adjacency_out[slot].clear();
        self.adjacency_in[slot].clear();

        // Remove the node itself.
        self.nodes.remove(node)
    }

    /// Returns the data of node `idx`, or `None` if it is not a live node.
    pub fn node_data(&self, idx: Index) -> Option<&N> {
        self.nodes.get(idx)
    }

    // ── Edges ────────────────────────────────────────────────────────────

    /// Adds a directed edge `from -> to` and returns its index.
    ///
    /// Does not check for cycles; see [`Self::has_path`].
    ///
    /// # Panics
    ///
    /// Panics if either endpoint is not a live node.
    pub fn add_edge(&mut self, from: Index, to: Index) -> Index {
        assert!(
            self.nodes.get(from).is_some() && self.nodes.get(to).is_some(),
            "add_edge: node not found"
        );
        self.mark_dirty();

        let edge = self.edges.insert(EdgeData { from, to });

        let from_slot = self.index_to_usize(from);
        let to_slot = self.index_to_usize(to);
        self.ensure_slot_capacity(from_slot.max(to_slot));

        self.adjacency_out[from_slot].push(edge);
        self.adjacency_in[to_slot].push(edge);

        edge
    }

    /// Removes an edge; nothing happens if `edge` is not a live edge.
    fn remove_edge(&mut self, edge: Index) {
        let Some(&EdgeData { from, to }) = self.edges.get(edge) else {
            return;
        };
        self.mark_dirty();

        let from_slot = self.index_to_usize(from);
        let to_slot = self.index_to_usize(to);

        if from_slot < self.adjacency_out.len() {
            remove_edge_from_list(&mut self.adjacency_out[from_slot], edge);
        }
        if to_slot < self.adjacency_in.len() {
            remove_edge_from_list(&mut self.adjacency_in[to_slot], edge);
        }

        self.edges.remove(edge);
    }

    /// Returns the number of node slots tracked by the adjacency lists, including free slots.
    ///
    /// This is an upper bound on the slot of every live node, not the number of live nodes.
    #[inline]
    pub fn slot_capacity(&self) -> usize {
        self.adjacency_out.len().max(self.adjacency_in.len())
    }
}

#[inline]
fn remove_edge_from_list(list: &mut SmallVec<[Index; 4]>, edge: Index) {
    if let Some(pos) = list.iter().position(|&e| e == edge) {
        list.swap_remove(pos);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remove_node_removes_incident_edges() {
        let mut g: Graph<&str> = Graph::new();
        let a = g.add_node("A");
        let b = g.add_node("B");
        let c = g.add_node("C");

        g.add_edge(a, b);
        g.add_edge(b, c);
        g.add_edge(a, c);
        assert_eq!(g.edges.len(), 3);

        let removed = g.remove_node(b);
        assert_eq!(removed, Some("B"));
        // Only the A->C edge remains
        assert_eq!(g.nodes.len(), 2);
        assert_eq!(g.edges.len(), 1);
        assert!(g.has_path(a, c));
        assert!(!g.has_path(a, b));
    }

    #[test]
    fn a_self_loop_is_removed_once_with_its_node() {
        let mut g: Graph<&str> = Graph::new();
        let a = g.add_node("A");
        g.add_edge(a, a);
        assert_eq!(g.remove_node(a), Some("A"));
        assert_eq!(g.edges.len(), 0);
    }
}
