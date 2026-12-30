//! What the methods of Ruby's own classes hand back and hand to their blocks, as far as it keeps values in sight.

use super::Ty;

fn list(of: &Ty) -> Ty {
    Ty::List(Box::new(of.clone()))
}

fn map(of: &Ty) -> Ty {
    Ty::Map(Box::new(of.clone()), Vec::new())
}

/// Methods that hand back what they are called on, whatever it is.
pub(super) fn itself(name: &str) -> bool {
    matches!(
        name,
        "dup" | "clone" | "freeze" | "tap" | "itself" | "taint" | "untaint" | "extend" | "to_enum"
    )
}

/// The items of a list, by a method that hands back one of them, a list of them, or what the block makes of them.
pub(super) fn of_list(name: &str, item: &Ty, back: &Ty) -> Option<Ty> {
    Some(match name {
        "first" | "last" | "[]" | "at" | "fetch" | "find" | "detect" | "min_by" | "max_by"
        | "pop" | "shift" | "sample" | "min" | "max" | "slice" | "dig" | "delete" | "delete_at"
        | "next" | "peek" | "sum" | "deq" => {
            // `all[1..]` and `first(3)` are lists; a call on one is told apart by what the method is.
            super::join([item.clone(), Ty::Unknown])
        }
        "each" | "each_with_index" | "reverse_each" | "select" | "filter" | "reject" | "sort"
        | "sort_by" | "uniq" | "compact" | "reverse" | "take" | "drop" | "take_while"
        | "drop_while" | "to_a" | "entries" | "rotate" | "shuffle" | "+" | "-" | "|" | "&"
        | "concat" | "push" | "append" | "unshift" | "prepend" | "<<" | "insert" | "select!"
        | "reject!" | "sort!" | "sort_by!" | "uniq!" | "compact!" | "reverse!" | "keep_if"
        | "delete_if" | "lazy" | "each_entry" | "to_set" | "add" | "merge" | "union"
        | "intersection" | "difference" | "values_at" | "find_all" | "grep" | "grep_v"
        | "with_index" | "each_with_object" | "flatten" | "slice!" | "last_n" | "force"
        | "replace" | "clear" | "fill" => list(&flat(name, item)),
        "map" | "collect" | "filter_map" | "map!" | "collect!" => list(back),
        "flat_map" | "collect_concat" => list(&flat("flatten", back)),
        "partition" | "each_slice" | "each_cons" | "zip" | "product" | "combination"
        | "permutation" | "transpose" | "chunk_while" | "slice_when" => list(&list(item)),
        "group_by" => map(&list(item)),
        "inject" | "reduce" => super::join([item.clone(), back.clone()]),
        "to_h" | "index_by" => map(item),
        "join" | "inspect" | "to_s" | "pack" => Ty::Core("String"),
        "size" | "length" | "count" | "index" => Ty::Core("Integer"),
        _ => return None,
    })
}

fn flat(name: &str, item: &Ty) -> Ty {
    match name {
        "flatten" => super::join(item.parts().iter().map(|t| match t {
            Ty::List(of) => (**of).clone(),
            other => other.clone(),
        })),
        _ => item.clone(),
    }
}

pub(super) fn of_map(name: &str, on: &Ty, back: &Ty) -> Option<Ty> {
    let value = &on.under(None);
    Some(match name {
        "[]" | "fetch" | "delete" | "dig" | "store" | "[]=" => value.clone(),
        "values" | "values_at" | "fetch_values" => list(value),
        "keys" | "to_a" | "sort" | "sort_by" => list(&Ty::Unknown),
        "each"
        | "each_pair"
        | "each_value"
        | "each_key"
        | "select"
        | "filter"
        | "reject"
        | "merge"
        | "merge!"
        | "update"
        | "slice"
        | "except"
        | "compact"
        | "to_h"
        | "delete_if"
        | "keep_if"
        | "select!"
        | "reject!"
        | "sort_by!"
        | "compare_by_identity" => on.clone(),
        "transform_keys" | "transform_keys!" => map(value),
        "transform_values" | "transform_values!" => map(back),
        "map" | "collect" | "filter_map" | "flat_map" => list(back),
        "inspect" | "to_s" => Ty::Core("String"),
        "size" | "length" | "count" => Ty::Core("Integer"),
        _ => return None,
    })
}

/// What a value of one of Ruby's plain classes hands back.
pub(super) fn of_core(name: &str) -> Ty {
    match name {
        "split" | "lines" | "chars" | "scan" | "bytes" => list(&Ty::Core("String")),
        "to_i" | "size" | "length" | "hash" | "ord" | "<=>" => Ty::Core("Integer"),
        "to_sym" | "intern" => Ty::Core("Symbol"),
        "to_f" => Ty::Core("Float"),
        "==" | "!=" | "<" | ">" | "<=" | ">=" | "!" | "eql?" | "equal?" => Ty::Core("Boolean"),
        "to_s" | "inspect" | "strip" | "chomp" | "sub" | "gsub" | "downcase" | "upcase" | "+"
        | "%" | "join" | "capitalize" | "tr" | "encode" | "b" | "center" | "ljust" | "rjust"
        | "name" => Ty::Core("String"),
        _ => Ty::Outside,
    }
}

/// What a method of a list or a hash hands to its block at a place.
pub(super) fn handed(on: &Ty, name: &str, at: u32, several: bool) -> Ty {
    match on {
        Ty::List(item) => match (name, at) {
            ("inject" | "reduce", 0 | 1)
            | ("sort" | "sort!" | "min" | "max" | "chunk_while" | "slice_when", 0 | 1) => {
                (**item).clone()
            }
            ("each_slice" | "each_cons" | "combination" | "permutation", 0) => list(item),
            ("each_index" | "fetch" | "fill", _) => Ty::Unknown,
            // `[[order, owner]].each { |order, owner| }`
            (_, at) => super::join(item.parts().iter().map(|one| match one {
                Ty::List(of) if several && !name.ends_with("with_index") => (**of).clone(),
                one if at == 0 => one.clone(),
                _ => Ty::Unknown,
            })),
        },
        Ty::Map(..) => match (name, at) {
            ("each_value" | "transform_values" | "transform_values!", 0) => on.under(None),
            ("each_key" | "transform_keys" | "transform_keys!" | "fetch" | "delete", _) => {
                Ty::Unknown
            }
            ("merge" | "merge!" | "update", 1 | 2) | (_, 1) => on.under(None),
            _ => Ty::Unknown,
        },
        _ => Ty::Unknown,
    }
}
