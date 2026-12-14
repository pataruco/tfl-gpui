//! A union-find that also tracks one parity bit per element (rule 9).
//!
//! Each element `x` has an unknown bit `f[x]`. A constraint says `f[a] xor f[b] = odd`. Adding
//! constraints one at a time, heaviest first, keeps a maximum spanning forest of them: a
//! constraint that contradicts the ones already added is refused, and the caller reports it.

/// Union-find with parity: solves `f[a] xor f[b] = odd` constraints greedily.
#[derive(Debug, Clone)]
pub struct ParityUnionFind {
    parent: Vec<usize>,
    /// Parity of each element relative to its parent.
    parity: Vec<bool>,
}

impl ParityUnionFind {
    /// Creates `n` elements, each in its own set with bit 0.
    #[must_use]
    pub fn new(n: usize) -> Self {
        Self {
            parent: (0..n).collect(),
            parity: vec![false; n],
        }
    }

    /// Returns `x`'s root and `x`'s bit relative to the root's.
    ///
    /// # Panics
    ///
    /// Panics if `x` is out of range.
    pub fn find(&mut self, x: usize) -> (usize, bool) {
        let mut path = Vec::new();
        let mut root = x;
        while self.parent[root] != root {
            path.push(root);
            root = self.parent[root];
        }
        // Walk back from the element nearest the root, making each parity relative to the root.
        let mut acc = false;
        for &node in path.iter().rev() {
            acc ^= self.parity[node];
            self.parity[node] = acc;
            self.parent[node] = root;
        }
        (root, x != root && self.parity[x])
    }

    /// Adds the constraint `f[a] xor f[b] = odd`. Returns `false`, changing nothing, if it
    /// contradicts the constraints already added.
    ///
    /// # Panics
    ///
    /// Panics if `a` or `b` is out of range.
    pub fn union(&mut self, a: usize, b: usize, odd: bool) -> bool {
        let (root_a, parity_a) = self.find(a);
        let (root_b, parity_b) = self.find(b);
        if root_a == root_b {
            return (parity_a ^ parity_b) == odd;
        }
        self.parent[root_a] = root_b;
        self.parity[root_a] = parity_a ^ parity_b ^ odd;
        true
    }
}
