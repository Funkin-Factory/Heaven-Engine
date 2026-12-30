//! JSON Patch (RFC 6902), the format of the `_merge/*.json` files of V-Slice mods.
//!
//! Like the library V-Slice uses, a path is a JSON Pointer (`/animations/0/prefix`) or, when it
//! starts with `$`, a JSONPath that can match several values
//! (`$.animations[?(@.name=='idle')].prefix`), and `replace` also adds a missing key.

use serde_json::Value;

/// Keys from the root to one value; array indices are written as numbers.
type Keys = Vec<String>;

/// Whether `value` is a patch (a list of operations) or a list of patches.
pub(super) fn is_patch(value: &Value) -> bool {
    let is_operation = |v: &Value| v.get("op").is_some_and(Value::is_string);
    let Value::Array(items) = value else {
        return false;
    };
    let is_operations = |items: &[Value]| !items.is_empty() && items.iter().all(is_operation);
    is_operations(items)
        || (!items.is_empty()
            && items
                .iter()
                .all(|item| item.as_array().is_some_and(|ops| is_operations(ops))))
}

/// Applies a patch, or each patch of a list, to `target`. A patch with an operation that fails
/// changes nothing; the others still apply. Returns why each failed one did.
pub(super) fn apply(target: &mut Value, patch: &Value) -> Vec<String> {
    let Value::Array(items) = patch else {
        return vec!["a patch must be a list of operations".to_string()];
    };
    let patches: Vec<&[Value]> = if items.iter().all(Value::is_array) {
        items
            .iter()
            .filter_map(|item| item.as_array().map(Vec::as_slice))
            .collect()
    } else {
        vec![items]
    };
    let mut errors = Vec::new();
    for operations in patches {
        let mut patched = target.clone();
        let result = operations.iter().enumerate().try_for_each(|(i, op)| {
            apply_operation(&mut patched, op).map_err(|err| format!("operation {}: {err}", i + 1))
        });
        match result {
            Ok(()) => *target = patched,
            Err(err) => errors.push(err),
        }
    }
    errors
}

fn apply_operation(doc: &mut Value, operation: &Value) -> Result<(), String> {
    let text = |key: &str| {
        operation
            .get(key)
            .and_then(Value::as_str)
            .ok_or_else(|| format!("needs \"{key}\""))
    };
    let value = || {
        operation
            .get("value")
            .cloned()
            .ok_or_else(|| "needs \"value\"".to_string())
    };
    let path = text("path")?;
    let targets = find_paths(doc, path)?;
    match text("op")? {
        "add" => {
            let value = value()?;
            for keys in &targets {
                add(doc, keys, value.clone())?;
            }
        }
        "replace" => {
            let value = value()?;
            for keys in &targets {
                replace(doc, keys, value.clone())?;
            }
        }
        "remove" => {
            // Backwards, so removing one item of a list does not move the next ones.
            for keys in targets.iter().rev() {
                remove(doc, keys)?;
            }
        }
        op @ ("move" | "copy") => {
            let from = text("from")?;
            let sources = find_paths(doc, from)?;
            let [source] = sources.as_slice() else {
                return Err(format!("\"from\" must match one value: '{from}'"));
            };
            let value = if op == "move" {
                remove(doc, source)?
            } else {
                get(doc, source)
                    .cloned()
                    .ok_or_else(|| format!("nothing at '{from}'"))?
            };
            for keys in &targets {
                add(doc, keys, value.clone())?;
            }
        }
        "test" => {
            let inverse = operation.get("inverse").and_then(Value::as_bool) == Some(true);
            let expected = operation.get("value");
            for keys in &targets {
                let passes = match (get(doc, keys), expected) {
                    (Some(actual), Some(expected)) => same(actual, expected),
                    (found, _) => found.is_some(),
                };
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

fn add(doc: &mut Value, keys: &[String], value: Value) -> Result<(), String> {
    let Some((last, parents)) = keys.split_last() else {
        *doc = value;
        return Ok(());
    };
    match parent(doc, parents)? {
        Value::Object(map) => {
            map.insert(last.clone(), value);
            Ok(())
        }
        Value::Array(items) if last == "-" => {
            items.push(value);
            Ok(())
        }
        Value::Array(items) => match array_index(last) {
            Some(i) if i <= items.len() => {
                items.insert(i, value);
                Ok(())
            }
            _ => Err(format!("bad list position '{last}'")),
        },
        _ => Err(missing(keys)),
    }
}

fn replace(doc: &mut Value, keys: &[String], value: Value) -> Result<(), String> {
    let Some((last, parents)) = keys.split_last() else {
        *doc = value;
        return Ok(());
    };
    match parent(doc, parents)? {
        Value::Object(map) => {
            map.insert(last.clone(), value);
            Ok(())
        }
        Value::Array(items) => {
            let slot = array_index(last).and_then(|i| items.get_mut(i));
            *slot.ok_or_else(|| format!("bad list position '{last}'"))? = value;
            Ok(())
        }
        _ => Err(missing(keys)),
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
    let unescape = |key: &str| key.replace("~1", "/").replace("~0", "~");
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
