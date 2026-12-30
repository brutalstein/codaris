//! Sums of small decision trees, written out as tables by `validation/harness/fit_functions.py` and `fit_files.py`.

/// A step: the signal it asks, its limit, and where to go below or up to the limit and above it.
/// A negative step is the leaf `!step`.
pub(super) type Node = (u8, f32, i16, i16);

pub(super) struct Trees {
    pub roots: &'static [u16],
    pub nodes: &'static [Node],
    pub leaves: &'static [f32],
}

impl Trees {
    /// What the trees say of a candidate whose signals `value` gives.
    pub fn sum(&self, value: impl Fn(usize) -> f32) -> f32 {
        let mut sum = 0.0;
        for root in self.roots {
            let mut at = *root as usize;
            // Every step goes to a later node, so this ends.
            while let Some((signal, limit, low, high)) = self.nodes.get(at) {
                let above = value(usize::from(*signal)) > *limit;
                let next = if above { *high } else { *low };
                match usize::try_from(next) {
                    Ok(node) => at = node,
                    Err(_) => {
                        sum += self.leaves[!next as usize];
                        break;
                    }
                }
            }
        }
        sum
    }

    /// Every step leads on, or to a leaf.
    #[cfg(test)]
    pub fn check(&self, signals: usize) {
        assert!(self
            .roots
            .iter()
            .all(|r| usize::from(*r) < self.nodes.len()));
        for (at, (signal, limit, low, high)) in self.nodes.iter().enumerate() {
            assert!(usize::from(*signal) < signals);
            assert!(limit.is_finite());
            for next in [*low, *high] {
                match usize::try_from(next) {
                    Ok(node) => assert!(node > at && node < self.nodes.len()),
                    Err(_) => assert!((!next as usize) < self.leaves.len()),
                }
            }
        }
    }
}
