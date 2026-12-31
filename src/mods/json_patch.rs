//! JSON Patch (RFC 6902), the format of the `_merge/*.json` files of V-Slice mods.
//!
//! Like the library V-Slice uses, a path is a JSON Pointer (`/animations/0/prefix`) or, when it
//! starts with `$`, a JSONPath that can match several values
//! (`$.animations[?(@.name=='idle')].prefix`), and `replace` also adds a missing key.

use serde_json::Value;

/// Keys from the root to one value; array indices are written as numbers.
type Keys = Vec<String>;

/// Internal inconsistency. The caller must discard the working document.
#[derive(Debug, thiserror::Error)]
#[error("could not undo a JSON edit: {0}")]
pub(crate) struct RollbackError(String);

/// Each independent patch has its own undo log. A failed operation (including a
/// partially applied wildcard) rolls back only that patch, in reverse order.
pub(crate) fn apply(
    target: &mut Value,
    patch: &Value,
) -> Result<(bool, Vec<String>), RollbackError> {
    let Value::Array(items) = patch else {
        return Ok((
            false,
            vec!["a patch must be a list of operations".to_string()],
        ));
    };
    let mut changed = false;
    let mut errors = Vec::new();
    let mut undo = Vec::new();
    let mut run = |operations: &[Value]| {
        for (i, op) in operations.iter().enumerate() {
            if let Err(err) = apply_operation(target, op, &mut undo) {
                errors.push(format!("operation {}: {err}", i + 1));
                while let Some((keys, edit)) = undo.pop() {
                    // Later edits have already been undone, so the parent and
                    // index are exactly as they were after the original edit.
                    edit.execute(target, keys).map_err(RollbackError)?;
                }
                return Ok(());
            }
        }
        changed |= !undo.is_empty();
        undo.clear();
        Ok::<(), RollbackError>(())
    };
    if items.iter().all(Value::is_array) {
        for patch in items {
            if let Value::Array(ops) = patch {
                run(ops)?;
            }
        }
    } else {
        run(items)?;
    }
    Ok((changed, errors))
}

type Undo = Vec<(Keys, Edit)>;

fn apply_operation(doc: &mut Value, operation: &Value, undo: &mut Undo) -> Result<(), String> {
    let text = |key: &str| {
        operation
            .get(key)
            .and_then(Value::as_str)
            .ok_or_else(|| format!("needs \"{key}\""))
    };
    let value = || {
        operation
            .get("value")
            .ok_or_else(|| "needs \"value\"".to_string())
    };
    let path = text("path")?;
    let op = text("op")?;
    let inverse = op == "test" && operation.get("inverse").and_then(Value::as_bool) == Some(true);
    let targets = find_paths(doc, path)?;
    if targets.is_empty() && !inverse {
        return Err(format!("nothing matches '{path}'"));
    }
    match op {
        "add" | "replace" | "copy" | "move" => {
            let data = if matches!(op, "move" | "copy") {
                let from = text("from")?;
                let mut sources = find_paths(doc, from)?.into_iter();
                let (Some(source), None) = (sources.next(), sources.next()) else {
                    return Err(format!("'from' must match one value: '{from}'"));
                };
                if op == "move" {
                    if targets
                        .iter()
                        .any(|dest| dest.len() > source.len() && dest.starts_with(&source))
                    {
                        return Err("cannot move a value into itself".to_string());
                    }
                    let removed = remove(doc, &source)?;
                    undo.push((source, Edit::Add(removed.clone())));
                    removed
                } else {
                    get(doc, &source)
                        .cloned()
                        .ok_or_else(|| format!("nothing at '{from}'"))?
                }
            } else {
                value()?.clone()
            };
            // Inserting at several positions must not shift later matches.
            let mut targets = targets.into_iter();
            if let Some(first) = targets.next() {
                let edit = |value| {
                    if op == "replace" {
                        Edit::Set(value)
                    } else {
                        Edit::Add(value)
                    }
                };
                for keys in targets.rev() {
                    undo.push(edit(data.clone()).execute(doc, keys)?);
                }
                undo.push(edit(data).execute(doc, first)?);
            }
        }
        "remove" => {
            for keys in targets.into_iter().rev() {
                undo.push(Edit::Remove.execute(doc, keys)?);
            }
        }
        "test" => {
            let expected = value()?;
            for keys in &targets {
                let passes = get(doc, keys).is_some_and(|actual| same(actual, expected));
                if passes == inverse {
                    return Err(format!("the test of '{path}' failed"));
                }
            }
        }
        other => return Err(format!("unknown \"op\": '{other}'")),
    }
    Ok(())
}

fn same(a: &Value, b: &Value) -> bool {
    a == b || (a.is_number() && a.as_f64() == b.as_f64())
}

fn array_index(key: &str) -> Option<usize> {
    let plain = key == "0" || (!key.starts_with('0') && key.bytes().all(|b| b.is_ascii_digit()));
    plain.then(|| key.parse().ok()).flatten()
}

fn child<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    match value {
        Value::Object(map) => map.get(key),
        Value::Array(items) => items.get(array_index(key)?),
        _ => None,
    }
}

fn get<'a>(doc: &'a Value, keys: &[String]) -> Option<&'a Value> {
    keys.iter().try_fold(doc, |value, key| child(value, key))
}

fn missing(keys: &[String]) -> String {
    format!("nothing at '/{}'", keys.join("/"))
}

/// The object or list that holds the last key of `keys`.
fn parent<'a>(doc: &'a mut Value, keys: &[String]) -> Result<&'a mut Value, String> {
    let mut value = doc;
    for (depth, key) in keys.iter().enumerate() {
        let next = match value {
            Value::Object(map) => map.get_mut(key),
            Value::Array(items) => array_index(key).and_then(|i| items.get_mut(i)),
            _ => None,
        };
        value = next.ok_or_else(|| missing(keys.get(..=depth).unwrap_or(keys)))?;
    }
    Ok(value)
}

enum Edit {
    Add(Value),
    Set(Value),
    Remove,
}

impl Edit {
    /// Apply one edit and return its inverse. Keep the displaced value by ownership.
    fn execute(self, doc: &mut Value, mut keys: Keys) -> Result<(Keys, Self), String> {
        let insert = matches!(self, Self::Add(_));
        let value = match self {
            Self::Add(value) | Self::Set(value) => value,
            Self::Remove => {
                let old = remove(doc, &keys)?;
                return Ok((keys, Self::Add(old)));
            }
        };
        let Some((last, parents)) = keys.split_last_mut() else {
            return Ok((keys, Self::Set(std::mem::replace(doc, value))));
        };
        let inverse = match parent(doc, parents)? {
            Value::Object(map) => map
                .insert(last.clone(), value)
                .map_or(Self::Remove, Self::Set),
            Value::Array(items) => {
                let bad_index = || format!("bad list position '{last}'");
                if insert {
                    let i = if last == "-" {
                        *last = items.len().to_string();
                        items.len()
                    } else {
                        array_index(last)
                            .filter(|i| *i <= items.len())
                            .ok_or_else(bad_index)?
                    };
                    items.insert(i, value);
                    Self::Remove
                } else {
                    let slot = array_index(last)
                        .and_then(|i| items.get_mut(i))
                        .ok_or_else(bad_index)?;
                    Self::Set(std::mem::replace(slot, value))
                }
            }
            _ => return Err(missing(&keys)),
        };
        Ok((keys, inverse))
    }
}

fn remove(doc: &mut Value, keys: &[String]) -> Result<Value, String> {
    let Some((last, parents)) = keys.split_last() else {
        return Err("cannot remove the whole file".to_string());
    };
    let removed = match parent(doc, parents)? {
        Value::Object(map) => map.remove(last),
        Value::Array(items) => array_index(last)
            .filter(|i| *i < items.len())
            .map(|i| items.remove(i)),
        _ => None,
    };
    removed.ok_or_else(|| missing(keys))
}

/// Values `path` points to. A JSON Pointer gives one, which may not exist yet.
fn find_paths(doc: &Value, path: &str) -> Result<Vec<Keys>, String> {
    if let Some(query) = path.strip_prefix('$') {
        return query_paths(doc, query).map_err(|err| format!("{err} in '{path}'"));
    }
    if path.is_empty() {
        return Ok(vec![Vec::new()]);
    }
    let Some(keys) = path.strip_prefix('/') else {
        return Err(format!("a path starts with '/' or '$': '{path}'"));
    };
    let unescape = |key: &str| {
        if key.contains('~') {
            key.replace("~1", "/").replace("~0", "~")
        } else {
            key.to_owned()
        }
    };
    Ok(vec![keys.split('/').map(unescape).collect()])
}

enum Step<'a> {
    Key(String),
    /// Position in a list; negative ones count from its end.
    Index(i64),
    All,
    Filter(&'a str),
}

/// The part of JSONPath mods need: `.key`, `['key']`, `[0]`, `[-1]`, `[*]`, `.*` and filters
/// that compare or look for a field, `[?(@.name=='idle')]`.
fn query_paths(doc: &Value, query: &str) -> Result<Vec<Keys>, String> {
    let mut found: Vec<Keys> = vec![Vec::new()];
    let mut rest = query;
    while !rest.is_empty() {
        let (step, after) = next_step(rest)?;
        rest = after;
        let last = rest.is_empty();
        let mut next = Vec::new();
        for keys in found {
            let Some(value) = get(doc, &keys) else {
                continue;
            };
            let with = |key: String| {
                let mut keys = keys.clone();
                keys.push(key);
                keys
            };
            match &step {
                // The last key may be one to add.
                Step::Key(key) => {
                    if child(value, key).is_some() || (last && value.is_object()) {
                        next.push(with(key.clone()));
                    }
                }
                Step::Index(index) => {
                    let len = value.as_array().map_or(0, Vec::len);
                    let index = if *index < 0 {
                        len.checked_sub(index.unsigned_abs() as usize)
                    } else {
                        usize::try_from(*index).ok()
                    };
                    next.extend(index.filter(|i| *i < len).map(|i| with(i.to_string())));
                }
                Step::All => next.extend(children(value).map(|(key, _)| with(key))),
                Step::Filter(test) => {
                    for (key, item) in children(value) {
                        if matches_filter(item, test)? {
                            next.push(with(key));
                        }
                    }
                }
            }
        }
        found = next;
    }
    Ok(found)
}

fn children(value: &Value) -> Box<dyn Iterator<Item = (String, &Value)> + '_> {
    match value {
        Value::Object(map) => Box::new(map.iter().map(|(key, item)| (key.clone(), item))),
        Value::Array(items) => Box::new(
            items
                .iter()
                .enumerate()
                .map(|(i, item)| (i.to_string(), item)),
        ),
        _ => Box::new(std::iter::empty()),
    }
}

fn next_step(path: &str) -> Result<(Step<'_>, &str), String> {
    if let Some(rest) = path.strip_prefix('.') {
        let end = rest.find(['.', '[']).unwrap_or(rest.len());
        let (key, after) = rest.split_at(end);
        return match key {
            "" => Err("a key is missing".to_string()),
            "*" => Ok((Step::All, after)),
            _ => Ok((Step::Key(key.to_string()), after)),
        };
    }
    let Some(rest) = path.strip_prefix('[') else {
        return Err("expected '.' or '['".to_string());
    };
    let end = closing_bracket(rest).ok_or("']' is missing")?;
    let (inside, after) = rest.split_at(end);
    let (inside, after) = (inside.trim(), after.get(1..).unwrap_or_default());
    let step = if let Some(test) = inside.strip_prefix('?') {
        Step::Filter(test.trim())
    } else if inside == "*" {
        Step::All
    } else if let Some(key) = quoted(inside) {
        Step::Key(key.to_string())
    } else {
        let index = inside
            .parse()
            .map_err(|_| format!("cannot use '[{inside}]'"))?;
        Step::Index(index)
    };
    Ok((step, after))
}

/// Where the `]` that closes the step is, skipping the ones inside quotes.
fn closing_bracket(text: &str) -> Option<usize> {
    let mut quote = None;
    for (at, c) in text.char_indices() {
        match (quote, c) {
            (Some(open), _) if open == c => quote = None,
            (Some(_), _) => {}
            (None, '\'' | '"') => quote = Some(c),
            (None, ']') => return Some(at),
            _ => {}
        }
    }
    None
}

fn quoted(text: &str) -> Option<&str> {
    ['\'', '"']
        .into_iter()
        .find_map(|quote| text.strip_prefix(quote)?.strip_suffix(quote))
}

fn matches_filter(item: &Value, test: &str) -> Result<bool, String> {
    let bare = test
        .strip_prefix('(')
        .and_then(|t| t.strip_suffix(')'))
        .unwrap_or(test)
        .trim();
    let field = |path: &str| -> Result<Option<Value>, String> {
        let path = path.trim();
        let Some(query) = path.strip_prefix('@') else {
            return Err(format!("a filter starts with '@': '{test}'"));
        };
        let found = query_paths(item, query)?;
        Ok(found.first().and_then(|keys| get(item, keys)).cloned())
    };
    for (operator, equal) in [("==", true), ("!=", false)] {
        let Some((path, literal)) = bare.split_once(operator) else {
            continue;
        };
        let literal = literal.trim();
        let expected = match quoted(literal) {
            Some(text) => Value::String(text.to_string()),
            None => serde_json::from_str(literal)
                .map_err(|_| format!("cannot compare with '{literal}'"))?,
        };
        let actual = field(path)?;
        return Ok(actual.is_some_and(|actual| same(&actual, &expected)) == equal);
    }
    Ok(field(bare)?.is_some())
}
