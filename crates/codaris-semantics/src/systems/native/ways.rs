//! What C++ weighs beside the types of a call: `const`, and values against references.

use super::super::{field, kids, text};
use crate::lower::has_token;
use tree_sitter::Node;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum By {
    #[default]
    Value,
    /// `T &`
    Left,
    /// `T &&`
    Right,
}

/// How something is declared. `steady`: the value, or what the pointer or reference leads to, is `const`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Way {
    pub steady: bool,
    pub by: By,
}

/// What is known of a value in an expression.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Held {
    pub steady: Option<bool>,
    /// It has a place that lasts; false for one that is made on the spot.
    pub stays: Option<bool>,
}

impl Held {
    pub const MADE: Self = Held {
        steady: Some(false),
        stays: Some(false),
    };

    /// What a name declared this way holds.
    pub fn named(way: Way) -> Self {
        Held {
            steady: Some(way.steady),
            stays: Some(true),
        }
    }

    pub fn fixed(steady: Option<bool>) -> Self {
        Held {
            steady,
            stays: Some(true),
        }
    }

    /// What a function that returns this way gives.
    pub fn given_back(way: Way) -> Self {
        Held {
            steady: Some(way.steady),
            stays: Some(way.by == By::Left),
        }
    }

    pub fn or(self, other: Self) -> Self {
        Held {
            steady: self.steady.filter(|_| self.steady == other.steady),
            stays: self.stays.filter(|_| self.stays == other.stays),
        }
    }
}

/// Reads `const`, `&` and `&&` from a declaration and one declarator of it.
pub(super) fn way(node: Node, one: Option<Node>, source: &str) -> Way {
    let says = |word: &str| kids(node).iter().any(|n| text(*n, source) == word);
    let mut by = match says("mutable") {
        // Stays open to change in a `const` value, as what a reference leads to does.
        true => By::Left,
        false => By::Value,
    };
    let mut at = one;
    while let Some(node) = at {
        let kind = node.kind();
        if kind == "function_declarator" {
            // What stands around it belongs to the result.
            break;
        }
        if kind.ends_with("reference_declarator") {
            by = match has_token(node, "&&") {
                true => By::Right,
                false => By::Left,
            };
        }
        at = field(node, "declarator").or_else(|| {
            let inner = kids(node).into_iter();
            let mut inner = inner.filter(|n| n.kind().ends_with("_declarator"));
            inner.next()
        });
    }
    Way {
        steady: says("const") || says("constexpr"),
        by,
    }
}

/// How well an argument goes with the way a parameter is declared; `None` where C++ does not allow it.
/// `any`: a bare `T &&` of a template, which takes everything as it is.
pub(super) fn weigh(way: Way, given: Held, pointer: bool, any: bool) -> Option<u32> {
    if pointer && way.by != By::Right {
        return match (way.steady, given.steady) {
            (false, Some(true)) => None,
            (_, None) | (true, Some(false)) => Some(1),
            _ => Some(2),
        };
    }
    match (way.by, way.steady) {
        (By::Value, _) => Some(2),
        (By::Right, _) if any => Some(2),
        (By::Right, _) => match given.stays {
            Some(true) => None,
            Some(false) => Some(2),
            None => Some(1),
        },
        (By::Left, false) => match (given.stays, given.steady) {
            (Some(false), _) | (_, Some(true)) => None,
            (Some(true), Some(false)) => Some(2),
            _ => Some(1),
        },
        (By::Left, true) => match (given.stays, given.steady) {
            (Some(true), Some(true)) => Some(2),
            _ => Some(1),
        },
    }
}
