//! Checks that a `match` handles every case.

use crate::ast::{Pat, PatKind, Path};
use crate::compile::EnumInfo;
use crate::types::{Type, Unifier};

/// One way to build a value, and the types of what it holds.
struct Case<'s> {
    owner: Option<&'s str>,
    name: &'s str,
    payload: Vec<Type>,
}

/// Returns an example that no row matches, or `None` if all are covered.
///
/// Each row is a list of patterns, one per type in `types`.
pub fn missing(
    types: &Unifier,
    enums: &[EnumInfo],
    rows: Vec<Vec<&Pat>>,
    columns: &[Type],
) -> Option<Vec<String>> {
    let Some((first, rest)) = columns.split_first() else {
        return rows.is_empty().then(Vec::new);
    };
    let mut flat = Vec::with_capacity(rows.len());
    for row in rows {
        expand(row, &mut flat);
    }

    let is_any = |pat: &Pat| matches!(pat.kind, PatKind::Wild | PatKind::Bind(_));
    let cases = if flat.iter().all(|row| is_any(row[0])) {
        // Nothing looks inside, so there is no need to list the cases. This
        // also ends the search for types that contain themselves.
        None
    } else {
        cases(&types.resolve(first), enums)
    };
    let Some(cases) = cases else {
        let others = flat.iter().filter(|row| is_any(row[0]));
        let others = others.map(|row| row[1..].to_vec()).collect();
        let mut example = missing(types, enums, others, rest)?;
        example.insert(0, "_".to_owned());
        return Some(example);
    };

    const ANY: &Pat = &Pat {
        span: crate::diag::Span { start: 0, end: 0 },
        kind: PatKind::Wild,
    };
    for case in cases {
        let mut inner = Vec::new();
        for row in &flat {
            let mut held: Vec<&Pat> = match &row[0].kind {
                PatKind::Wild | PatKind::Bind(_) => vec![ANY; case.payload.len()],
                PatKind::Bool(value) if value.to_string() == case.name => Vec::new(),
                PatKind::Variant(Path { name, .. }, args)
                    if name.text == case.name && args.len() == case.payload.len() =>
                {
                    args.iter().collect()
                }
                _ => continue,
            };
            held.extend(&row[1..]);
            inner.push(held);
        }
        let size = case.payload.len();
        let mut columns = case.payload;
        columns.extend_from_slice(rest);
        if let Some(example) = missing(types, enums, inner, &columns) {
            let (held, others) = example.split_at(size);
            let mut text = match case.owner {
                Some(owner) => format!("{owner}::{}", case.name),
                None => case.name.to_owned(),
            };
            if size > 0 {
                text = format!("{text}({})", held.join(", "));
            }
            let mut example = vec![text];
            example.extend_from_slice(others);
            return Some(example);
        }
    }
    None
}

/// Splits `a | b` into one row for each choice.
fn expand<'a, 's>(row: Vec<&'a Pat<'s>>, out: &mut Vec<Vec<&'a Pat<'s>>>) {
    if let PatKind::Or(choices) = &row[0].kind {
        for choice in choices {
            let mut row = row.clone();
            row[0] = choice;
            expand(row, out);
        }
    } else {
        out.push(row);
    }
}

/// Every way to build a type, or `None` if there are too many, as for `int`.
fn cases<'s>(ty: &Type, enums: &[EnumInfo<'s>]) -> Option<Vec<Case<'s>>> {
    let case = |name, payload| Case {
        owner: None,
        name,
        payload,
    };
    Some(match ty {
        Type::Bool => vec![case("true", vec![]), case("false", vec![])],
        Type::Option(t) => vec![case("None", vec![]), case("Some", vec![Type::clone(t)])],
        Type::Result(t) => vec![
            case("Ok", vec![Type::clone(t)]),
            case("Err", vec![Type::Error]),
        ],
        Type::Enum(i) => {
            let info = &enums[*i as usize];
            let variants = info.variants.iter().map(|variant| Case {
                owner: Some(info.name),
                name: variant.name,
                payload: variant.payload.clone(),
            });
            variants.collect()
        }
        _ => return None,
    })
}
