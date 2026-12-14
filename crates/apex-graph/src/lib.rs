//! A directed graph over a generational arena, with the traversals a scheduler needs.
//!
//! [`Graph<N, W>`] stores node data `N` and edge data `W` in arenas addressed by
//! [`thunderdome::Index`], keeps incoming and outgoing adjacency lists per node, and offers
//! breadth-first and depth-first traversal, path queries, a cached topological sort, cycle
//! detection and grouping into parallel levels. Removing a node or an edge leaves its slot free
//! for reuse; every algorithm works over the slots that are live, so removals never invalidate
//! the indices of the remaining nodes and edges.
//!
//! In this workspace `apex-scheduler` keeps the dependency graph of its systems in a
//! [`Graph`]: one node per system, one edge per ordering constraint or access conflict. It uses
//! [`Graph::has_path`] to avoid adding an edge that would close a cycle, and
//! [`Graph::parallel_levels`] to group systems into batches that may run at the same time.
//!
//! The main types are [`Graph`], [`EdgeData`] (the endpoints and weight of one edge) and
//! [`GraphError`].
#![warn(missing_docs)]

/// Traversals and orderings of a [`Graph`]: path queries, topological sort, BFS, DFS and
/// parallel levels.
pub mod algorithms;

use smallvec::SmallVec;
use thiserror::Error;
use thunderdome::{Arena, Index};

/// A directed graph with node data `N` and edge data `W`.
///
/// Nodes and edges are addressed by [`Index`] values returned when they are added. Several
/// edges between the same pair of nodes, and self-loops, are allowed. Removing a node or an
/// edge frees its slot for reuse; the indices of the other nodes and edges stay valid, and an
/// index of a removed item no longer resolves (its generation no longer matches).
pub struct Graph<N, W> {
    pub(crate) nodes: Arena<N>,
    pub(crate) edges: Arena<EdgeData<W>>,

    /// Outgoing edges for each node slot (we store edge indices).
    pub(crate) adjacency_out: Vec<SmallVec<[Index; 4]>>,
    /// Incoming edges for each node slot (we store edge indices).
    pub(crate) adjacency_in: Vec<SmallVec<[Index; 4]>>,

    /// Cache of the topological sort.
    pub(crate) cached_topological: Option<Vec<Index>>,
    /// Graph-modification flag.
    pub(crate) dirty: bool,

    // ── Reusable buffers for BFS/DFS ──────────────────────
    /// visited buffer for has_path/bfs — avoids an allocation on each call.
    pub(crate) bfs_visited: Vec<bool>,
    /// queue buffer for has_path/bfs — avoids an allocation on each call.
    pub(crate) bfs_queue: Vec<Index>,

    /// visited buffer for dfs — avoids an allocation on each call.
    pub(crate) dfs_visited: Vec<bool>,
    /// stack buffer for dfs — avoids an allocation on each call.
    pub(crate) dfs_stack: Vec<Index>,
}

/// One directed edge of a [`Graph`]: its endpoints and its weight.
#[derive(Clone)]
pub struct EdgeData<W> {
    /// The node the edge starts at.
    pub from: Index,
    /// The node the edge points to.
    pub to: Index,
    /// The data carried by the edge.
    pub weight: W,
}

/// An error returned by the fallible operations of a [`Graph`].
#[derive(Debug, Error)]
pub enum GraphError {
    /// The graph contains a cycle, so it has no topological order.
    #[error("Cycle detected in graph")]
    CycleDetected,
    /// A node index does not name a live node.
    #[error("Node not found")]
    NodeNotFound,
    /// An edge index does not name a live edge.
    #[error("Edge not found")]
    EdgeNotFound,
}

impl<N, W> Default for Graph<N, W> {
    fn default() -> Self {
        Self::new()
    }
}

impl<N, W> Graph<N, W> {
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
            dfs_visited: Vec::new(),
            dfs_stack: Vec::new(),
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

        // Remove the edges.
        for e in incident {
            let _ = self.remove_edge(e);
        }

        // Clear the slot's adjacency lists.
        self.adjacency_out[slot].clear();
        self.adjacency_in[slot].clear();

        // Remove the node itself.
        self.nodes.remove(node)
    }

    /// Returns `true` if `node` names a live node.
    #[inline]
    pub fn contains_node(&self, node: Index) -> bool {
        self.nodes.get(node).is_some()
    }

    /// Returns the data of node `idx`, or `None` if it is not a live node.
    pub fn node_data(&self, idx: Index) -> Option<&N> {
        self.nodes.get(idx)
    }

    /// Returns the data of node `idx` mutably, or `None` if it is not a live node.
    ///
    /// Invalidates the cached topological sort, even when the node is not found.
    pub fn node_data_mut(&mut self, idx: Index) -> Option<&mut N> {
        self.mark_dirty();
        self.nodes.get_mut(idx)
    }

    // ── Edges ────────────────────────────────────────────────────────────

    /// Adds a directed edge `from -> to` carrying `weight` and returns its index.
    ///
    /// Returns [`GraphError::NodeNotFound`] if either endpoint is not a live node. Does not
    /// check for cycles; see [`Self::has_path`].
    pub fn try_add_edge(&mut self, from: Index, to: Index, weight: W) -> Result<Index, GraphError> {
        if self.nodes.get(from).is_none() || self.nodes.get(to).is_none() {
            return Err(GraphError::NodeNotFound);
        }

        self.mark_dirty();

        let edge = self.edges.insert(EdgeData { from, to, weight });

        let from_slot = self.index_to_usize(from);
        let to_slot = self.index_to_usize(to);
        self.ensure_slot_capacity(from_slot.max(to_slot));

        self.adjacency_out[from_slot].push(edge);
        self.adjacency_in[to_slot].push(edge);

        Ok(edge)
    }

    /// Adds a directed edge `from -> to` carrying `weight` and returns its index.
    ///
    /// Does not check for cycles; see [`Self::has_path`].
    ///
    /// # Panics
    ///
    /// Panics if either endpoint is not a live node; [`Self::try_add_edge`] returns an error
    /// instead.
    pub fn add_edge(&mut self, from: Index, to: Index, weight: W) -> Index {
        self.try_add_edge(from, to, weight)
            .expect("add_edge: node not found")
    }

    /// Removes an edge and returns its data, or `None` if `edge` is not a live edge.
    pub fn remove_edge(&mut self, edge: Index) -> Option<EdgeData<W>> {
        // First copy the edge data to break the borrow
        let (from, to) = {
            let e = self.edges.get(edge)?;
            (e.from, e.to)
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

        self.edges.remove(edge)
    }

    /// Moves an edge to new endpoints, keeping its index and weight.
    ///
    /// Returns [`GraphError::EdgeNotFound`] if `edge` is not a live edge and
    /// [`GraphError::NodeNotFound`] if either new endpoint is not a live node.
    pub fn update_edge_endpoints(
        &mut self,
        edge: Index,
        new_from: Index,
        new_to: Index,
    ) -> Result<(), GraphError> {
        if self.edges.get(edge).is_none() {
            return Err(GraphError::EdgeNotFound);
        }
        if self.nodes.get(new_from).is_none() || self.nodes.get(new_to).is_none() {
            return Err(GraphError::NodeNotFound);
        }

        self.mark_dirty();

        // Old values.
        let (old_from, old_to) = {
            let e = self.edges.get(edge).ok_or(GraphError::EdgeNotFound)?;
            (e.from, e.to)
        };

        let old_from_slot = self.index_to_usize(old_from);
        let old_to_slot = self.index_to_usize(old_to);

        if old_from_slot < self.adjacency_out.len() {
            remove_edge_from_list(&mut self.adjacency_out[old_from_slot], edge);
        }
        if old_to_slot < self.adjacency_in.len() {
            remove_edge_from_list(&mut self.adjacency_in[old_to_slot], edge);
        }

        let new_from_slot = self.index_to_usize(new_from);
        let new_to_slot = self.index_to_usize(new_to);
        self.ensure_slot_capacity(new_from_slot.max(new_to_slot));

        self.adjacency_out[new_from_slot].push(edge);
        self.adjacency_in[new_to_slot].push(edge);

        // Update the edge data in the arena.
        let e_mut = self.edges.get_mut(edge).ok_or(GraphError::EdgeNotFound)?;
        e_mut.from = new_from;
        e_mut.to = new_to;

        Ok(())
    }

    /// Replaces the weight of an edge.
    ///
    /// Returns [`GraphError::EdgeNotFound`] if `edge` is not a live edge.
    pub fn update_edge_weight(&mut self, edge: Index, new_weight: W) -> Result<(), GraphError> {
        self.mark_dirty();
        let e = self.edges.get_mut(edge).ok_or(GraphError::EdgeNotFound)?;
        e.weight = new_weight;
        Ok(())
    }

    /// Returns `true` if `edge` names a live edge.
    #[inline]
    pub fn contains_edge(&self, edge: Index) -> bool {
        self.edges.get(edge).is_some()
    }

    /// Returns edge `idx` (endpoints and weight), or `None` if it is not a live edge.
    pub fn edge_data(&self, idx: Index) -> Option<&EdgeData<W>> {
        self.edges.get(idx)
    }

    /// Returns edge `idx` mutably, or `None` if it is not a live edge.
    ///
    /// Changing `from` or `to` through this reference does not update the adjacency lists;
    /// use [`Self::update_edge_endpoints`] for that. Invalidates the cached topological sort.
    pub fn edge_data_mut(&mut self, idx: Index) -> Option<&mut EdgeData<W>> {
        self.mark_dirty();
        self.edges.get_mut(idx)
    }

    /// Returns the weight of edge `idx`, or `None` if it is not a live edge.
    pub fn edge_weight(&self, idx: Index) -> Option<&W> {
        self.edges.get(idx).map(|e| &e.weight)
    }

    /// Returns the weight of edge `idx` mutably, or `None` if it is not a live edge.
    ///
    /// Invalidates the cached topological sort.
    pub fn edge_weight_mut(&mut self, idx: Index) -> Option<&mut W> {
        self.mark_dirty();
        self.edges.get_mut(idx).map(|e| &mut e.weight)
    }

    // ── Navigation ─────────────────────────────────────────────────────────

    /// Iterates over the nodes that have an edge into `node`, once per edge.
    pub fn predecessors(&self, node: Index) -> impl Iterator<Item = Index> + '_ {
        let slot = self.index_to_usize(node);
        self.adjacency_in
            .get(slot)
            .into_iter()
            .flat_map(|edges| edges.iter().copied())
            .filter_map(|edge_idx| self.edges.get(edge_idx).map(|e| e.from))
            .filter(move |&pred| self.nodes.get(pred).is_some())
    }

    /// Iterates over the nodes that `node` has an edge to, once per edge.
    pub fn successors(&self, node: Index) -> impl Iterator<Item = Index> + '_ {
        let slot = self.index_to_usize(node);
        self.adjacency_out
            .get(slot)
            .into_iter()
            .flat_map(|edges| edges.iter().copied())
            .filter_map(|edge_idx| self.edges.get(edge_idx).map(|e| e.to))
            .filter(move |&succ| self.nodes.get(succ).is_some())
    }

    // ── Statistics/iterators ──────────────────────────────────────────────

    /// Returns the number of live nodes.
    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    /// Returns the number of live edges.
    pub fn edge_count(&self) -> usize {
        self.edges.len()
    }

    /// Iterates over all live nodes with their data.
    pub fn nodes(&self) -> impl Iterator<Item = (Index, &N)> {
        self.nodes.iter()
    }

    /// Iterates over all live edges with their data.
    pub fn edges(&self) -> impl Iterator<Item = (Index, &EdgeData<W>)> {
        self.edges.iter()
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
    fn add_remove_edge() {
        let mut g: Graph<&str, i32> = Graph::new();
        let a = g.add_node("A");
        let b = g.add_node("B");

        let e = g.add_edge(a, b, 10);
        assert_eq!(g.edge_count(), 1);
        assert!(g.contains_edge(e));
        assert_eq!(g.edge_weight(e), Some(&10));

        let removed = g.remove_edge(e).unwrap();
        assert_eq!(removed.weight, 10);
        assert_eq!(g.edge_count(), 0);
        assert!(!g.contains_edge(e));
    }

    #[test]
    fn remove_node_removes_incident_edges() {
        let mut g: Graph<&str, ()> = Graph::new();
        let a = g.add_node("A");
        let b = g.add_node("B");
        let c = g.add_node("C");

        let _e1 = g.add_edge(a, b, ());
        let _e2 = g.add_edge(b, c, ());
        let _e3 = g.add_edge(a, c, ());
        assert_eq!(g.edge_count(), 3);

        let removed = g.remove_node(b);
        assert_eq!(removed, Some("B"));
        // Only the A->C edge remains
        assert_eq!(g.node_count(), 2);
        assert_eq!(g.edge_count(), 1);
    }

    #[test]
    fn update_edge_endpoints_updates_adjacency() {
        let mut g: Graph<&str, ()> = Graph::new();
        let a = g.add_node("A");
        let b = g.add_node("B");
        let c = g.add_node("C");

        let e = g.add_edge(a, b, ());
        assert_eq!(g.successors(a).collect::<Vec<_>>(), vec![b]);

        g.update_edge_endpoints(e, a, c).unwrap();

        assert_eq!(g.successors(a).collect::<Vec<_>>(), vec![c]);
        assert_eq!(g.predecessors(c).collect::<Vec<_>>(), vec![a]);
        assert_eq!(g.predecessors(b).collect::<Vec<_>>(), Vec::<Index>::new());
    }
}
