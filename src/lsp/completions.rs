//! What the user may want to write, as a server answers it: the best of it, with its documentation.

use super::wire::{Units, shortened};
use ferrus::bridge::{Completion, Fit, Spot, TextChange, fit, is_in_name, word_before};
use serde_json::{Value, json};

/// The list is asked for again with each letter.
const ITEMS: usize = 80;
/// The server looks for each of them once more.
const IMPORTS: usize = 20;
const LABEL_CHARS: usize = 100;
/// Of a type.
const DETAIL_CHARS: usize = 200;
/// Beside a list there is room for the beginning. The whole text is in the hover.
const DOCUMENTATION_CHARS: usize = 300;

/// The items that fit what is typed before `at`, the best first.
pub(super) fn best<'a>(answer: &'a Value, text: &str, at: Spot) -> Vec<&'a Value> {
    let line = text.lines().nth(at.line as usize).unwrap_or_default();
    let typed = word_before(line, at.character);
    let items = answer["items"].as_array().or(answer.as_array());
    // A snippet has places to fill in, and was not asked for.
    let items = items.into_iter().flatten();
    let items = items.filter(|item| item["insertTextFormat"] != 2);
    let mut found: Vec<(Fit, String, &Value)> = items
        .filter_map(|item| {
            let (label, name) = names(item)?;
            let (how, _) = fit(typed, name)?;
            let order = item["sortText"].as_str().unwrap_or(label);
            Some((how, order.to_lowercase(), item))
        })
        .collect();
    found.sort_by(|(a, first, _), (b, second, _)| (a, first).cmp(&(b, second)));
    let mut imports = 0;
    let found = found.into_iter().map(|(_, _, item)| item);
    let found = found.filter(|item| {
        imports += usize::from(is_import(item));
        !is_import(item) || imports <= IMPORTS
    });
    found.take(ITEMS).collect()
}

/// How an item is shown, and what the user types to get it.
fn names(item: &Value) -> Option<(&str, &str)> {
    // clangd puts a space or a dot before it.
    let label = item["label"].as_str()?;
    let label = label.trim_start_matches([' ', '\u{2022}']);
    let name = item["filterText"].as_str().unwrap_or(label);
    // Some have the dot after which the user writes.
    let bare = name.trim_start_matches(|letter| !is_in_name(letter));
    Some((label, if bare.is_empty() { name } else { bare }))
}

/// The server knows more about this one, but was not asked for it yet.
pub(super) fn is_open(item: &Value) -> bool {
    !item["data"].is_null() && item["additionalTextEdits"].is_null()
}

/// What it has not said is what the item changes elsewhere: all the rest is there. A server that says
/// only the names at first can mean anything.
pub(super) fn is_import(item: &Value) -> bool {
    is_open(item) && !(item["detail"].is_null() && item["documentation"].is_null())
}

pub(super) fn completion(
    item: &Value,
    units: Units,
    text: &str,
    at: Spot,
    language: &str,
) -> Option<Completion> {
    let lines: Vec<_> = text.lines().collect();
    let change = |edit: &Value| {
        let (start, end) = units.range(&lines, &edit["range"])?;
        let text = edit["newText"].as_str()?.to_owned();
        Some(TextChange { start, end, text })
    };
    let (label, name) = names(item)?;
    let line = lines.get(at.line as usize).copied().unwrap_or_default();
    let typed = word_before(line, at.character).chars().count() as u32;
    let start = Spot {
        character: at.character - typed,
        ..at
    };
    let main = match change(&item["textEdit"]) {
        Some(change) => from_name(change, start, line),
        None => TextChange {
            start,
            end: at,
            text: item["insertText"].as_str().unwrap_or(label).to_owned(),
        },
    };
    let others = item["additionalTextEdits"].as_array();
    // Without one of them the rest would be wrong.
    let others = others.into_iter().flatten().map(change);
    let others = others.collect::<Option<Vec<_>>>()?;

    let about = &item["documentation"];
    let about = about.as_str().or(about["value"].as_str());
    let about = about.unwrap_or_default();
    let is_rust = language == "rust";
    let (signature, about) = match signature(about).filter(|_| !is_rust) {
        Some((signature, about)) => (Some(signature), about),
        None => (None, about),
    };
    let kind = item["detail"].as_str();
    let kind = kind.filter(|kind| !kind.is_empty() && *kind != label);
    let beside = item["labelDetails"]["detail"].as_str().map(str::trim);
    let beside = beside.filter(|beside| beside.starts_with('('));
    // Such as `(use std::fmt)`. Without the brackets it is the value of a constant.
    let origin = beside.filter(|_| is_rust);
    let origin = origin.and_then(|origin| origin.strip_prefix('(')?.strip_suffix(')'));
    // For others these are the arguments, and the type may have them already.
    let arguments =
        beside.filter(|beside| !is_rust && kind.is_none_or(|kind| !kind.contains(beside)));
    let mut code: Vec<String> = Vec::new();
    code.extend(
        origin
            .filter(|origin| origin.starts_with("use "))
            .map(|import| format!("{import};")),
    );
    match (signature, arguments) {
        (Some(signature), _) => code.push(signature.into()),
        (None, Some(arguments)) => {
            let kind = kind.map(|kind| format!("{kind} ")).unwrap_or_default();
            code.push(format!("{kind}{name}{arguments}"));
        }
        // The first part of several says where it comes from.
        (None, None) => code.extend(
            kind.iter()
                .flat_map(|kind| kind.split("\n\n"))
                .map(str::to_owned),
        ),
    }
    let detail = origin.or(code.first().map(|code| without_kind(code)));
    let block = match language {
        "typescriptreact" => "tsx",
        "javascriptreact" => "jsx",
        language => language,
    };
    let one_line = |text: &str| {
        let words: Vec<_> = text.split_whitespace().collect();
        shortened(&words.join(" "), DETAIL_CHARS)
    };
    let blocks = code
        .iter()
        .map(|code| format!("```{block}\n{}\n```", one_line(code)));
    let about = Some(beginning(about)).filter(|about| !about.is_empty());
    let documentation: Vec<_> = blocks.chain(about).collect();
    let tags = item["tags"].as_array();
    Some(Completion {
        label: shortened(label, LABEL_CHARS),
        name: name.to_owned(),
        detail: detail.map(one_line),
        documentation: (!documentation.is_empty()).then(|| documentation.join("\n\n")),
        deprecated: item["deprecated"] == true || tags.is_some_and(|tags| tags.contains(&json!(1))),
        change: main,
        others,
    })
}

/// In a list there is no room for what TypeScript puts first, such as `(method) `.
fn without_kind(code: &str) -> &str {
    let kind = code
        .strip_prefix('(')
        .and_then(|code| code.split_once(") "));
    let is_kind = |kind: &str| kind.chars().all(|next| next.is_alphabetic() || next == ' ');
    kind.filter(|(kind, _)| is_kind(kind))
        .map_or(code, |(_, code)| code)
}

/// The change without what it repeats before the name, such as the dot.
fn from_name(change: TextChange, name: Spot, line: &str) -> TextChange {
    if change.start.line != name.line || change.start >= name {
        return change;
    }

    let repeated = (name.character - change.start.character) as usize;
    let repeated = line
        .chars()
        .skip(change.start.character as usize)
        .take(repeated);
    match change.text.strip_prefix(&repeated.collect::<String>()) {
        Some(text) => TextChange {
            start: name,
            end: change.end,
            text: text.into(),
        },
        None => change,
    }
}

/// The code that the documentation begins with, which is the name with its type, and what follows.
fn signature(markdown: &str) -> Option<(&str, &str)> {
    let (_, block) = markdown
        .trim_start()
        .strip_prefix("```")?
        .split_once('\n')?;
    let (code, rest) = block.split_once("\n```")?;
    let rest = rest.trim_start();
    Some((code, rest.strip_prefix("---").unwrap_or(rest)))
}

/// The text before the first heading or example, which says what a thing is for. As many paragraphs
/// as have room.
fn beginning(markdown: &str) -> String {
    let is_further = |line: &str| {
        ["#", "```", "~~~"]
            .iter()
            .any(|mark| line.starts_with(mark))
    };
    let lines = markdown.trim().lines();
    let lines = lines.take_while(|line| !is_further(line.trim_start()));
    // This only says where a link leads.
    let lines = lines.filter(|line| !(line.starts_with('[') && line.contains("]: ")));
    let lines = lines.map(|line| without_references(line, markdown));
    let text = lines.collect::<Vec<_>>().join("\n");
    let mut paragraphs = text.trim().split("\n\n");
    let mut text = shortened(paragraphs.next().unwrap_or_default(), DOCUMENTATION_CHARS);
    for paragraph in paragraphs {
        if text.chars().count() + paragraph.chars().count() > DOCUMENTATION_CHARS {
            break;
        }
        text = text + "\n\n" + paragraph;
    }
    text
}

/// Links like [`Vec`] and [`new`](Self::new) lead nowhere here, and are only their names.
fn without_references(line: &str, markdown: &str) -> String {
    let mut text = String::new();
    let mut rest = line;
    while let Some((before, link)) = rest.split_once('[') {
        text.push_str(before);
        let Some((name, after)) = link.split_once(']') else {
            return text + "[" + link;
        };
        let target = after
            .strip_prefix('(')
            .and_then(|link| link.split_once(')'));
        let target = target.or(after
            .strip_prefix('[')
            .and_then(|link| link.split_once(']')));
        let is_reference = || {
            name.starts_with('`')
                || markdown.lines().any(|line| {
                    let line = line
                        .strip_prefix('[')
                        .and_then(|line| line.strip_prefix(name));
                    line.is_some_and(|line| line.starts_with("]: "))
                })
        };
        (text, rest) = match target {
            Some((target, after)) if !target.starts_with("http") => (text + name, after),
            None if is_reference() => (text + name, after),
            _ => (format!("{text}[{name}]"), after),
        };
    }
    text + rest
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels<'a>(items: &[&'a Value]) -> Vec<&'a str> {
        items
            .iter()
            .filter_map(|item| item["label"].as_str())
            .collect()
    }

    #[test]
    fn the_best_items_come_first_and_few_of_them_need_an_import() {
        let item = |label: &str, order: &str| json!({"label":label, "sortText":order});
        let answer = json!({"isIncomplete":true, "items":[
            item("inspect", "1"),
            item("push_str", "3"),
            item("push", "2"),
            item("Pull", "1"),
            {"label":"pub fn", "insertTextFormat":2},
            {"label":"shown", "filterText":"pushed", "sortText":"9"},
            {"sortText":"0"},
        ]});
        let at = |character| Spot { line: 1, character };
        let text = "a\n\u{e9}.pu";
        let all = best(&answer, text, at(4));
        assert_eq!(labels(&all), ["push", "push_str", "shown", "Pull"]);
        // Nothing is typed yet, so the server decides.
        assert_eq!(best(&answer, text, at(2)).len(), 5);
        assert!(best(&Value::Null, text, at(2)).is_empty());

        let import = |at: usize| json!({"label":format!("p{at}"), "detail":"u8", "data":{}});
        let mut items: Vec<_> = (0..ITEMS).map(import).collect();
        items.push(json!({"label":"pz", "data":{}, "additionalTextEdits":[]}));
        let some = best(
            &Value::Array(items),
            "p",
            Spot {
                line: 0,
                character: 1,
            },
        )
        .len();
        assert_eq!(some, IMPORTS + 1);
        // A server that says only the names is asked about all.
        let many = (0..=ITEMS).map(|at| json!({"label":format!("p{at}"), "data":{}}));
        assert_eq!(best(&many.collect(), "", Spot::default()).len(), ITEMS);
    }

    #[test]
    fn an_item_has_all_that_is_needed_to_show_and_to_apply_it() {
        let place = |line, character| json!({"line":line, "character":character});
        let range = |line, from, to| json!({"start":place(line, from), "end":place(line, to)});
        let spot = |line, character| Spot { line, character };
        let text = "\n\u{1f600} Ha";
        let read = |item: Value| completion(&item, Units::Utf16, text, spot(1, 4), "rust");
        let map = read(json!({
            "label": "HashMap",
            "labelDetails": {"detail":"(use std::collections::HashMap)", "description":"HashMap<K, V>"},
            "detail": "HashMap<K, V>",
            "documentation": {"kind":"markdown", "value":"A [hash map].\n\n# Examples\n\nNo."},
            "textEdit": {"range":range(1, 3, 5), "newText":"HashMap"},
            "additionalTextEdits": [{"range":range(0, 0, 0), "newText":"use std::collections::HashMap;\n"}],
            "tags": [1],
        }));
        let change = |start, end, text: &str| TextChange {
            start,
            end,
            text: text.into(),
        };
        let expected = Completion {
            label: "HashMap".into(),
            name: "HashMap".into(),
            detail: Some("use std::collections::HashMap".into()),
            documentation: Some(
                "```rust\nuse std::collections::HashMap;\n```\n\n```rust\nHashMap<K, V>\n```\n\nA [hash map]."
                    .into(),
            ),
            deprecated: true,
            change: change(spot(1, 2), spot(1, 4), "HashMap"),
            others: vec![change(
                spot(0, 0),
                spot(0, 0),
                "use std::collections::HashMap;\n",
            )],
        };
        assert_eq!(map, Some(expected));

        // The least that a server has to say.
        let plain = json!({"label":"Has", "detail":"Has", "labelDetails":{"detail":" = 1"}});
        let plain = read(plain).unwrap();
        assert_eq!(plain.change, change(spot(1, 2), spot(1, 4), "Has"));
        assert_eq!((plain.detail, plain.documentation), (None, None));
        // It cannot be applied.
        let broken = json!({"label":"Has", "additionalTextEdits":[{"newText":"a"}]});
        assert_eq!(read(broken), None);
    }

    #[test]
    fn the_beginning_of_a_documentation_says_what_a_thing_is_for() {
        let cases = [
            (
                "See [`Vec`], [`new`](Self::new), [all][crate::all], [the map] and [1].\n\n[the map]: a\n# Panics\nOften.",
                "See `Vec`, `new`, all, the map and [1].",
            ),
            (
                "[The book](https://doc.rust-lang.org) [open\n```\nlet a = 1;\n```\nMore.",
                "[The book](https://doc.rust-lang.org) [open",
            ),
            ("\n", ""),
        ];
        for (markdown, expected) in cases {
            assert_eq!(beginning(markdown), expected);
        }
        let long = beginning(&"a".repeat(2 * DOCUMENTATION_CHARS));
        assert_eq!(long.len(), DOCUMENTATION_CHARS + "...".len());
        let long = "a".repeat(DOCUMENTATION_CHARS);
        assert_eq!(beginning(&format!("a\n\nb\n\n{long}\n\nc")), "a\n\nb");
    }

    #[test]
    fn other_servers_describe_a_name_in_other_ways() {
        let range = |from, to| json!({"start":{"line":0, "character":from}, "end":{"line":0, "character":to}});
        let read = |language: &str, item: Value| {
            let at = Spot {
                line: 0,
                character: 4,
            };
            let answer = json!([item]);
            let found = best(&answer, "a.pu", at);
            let item = completion(found[0], Units::Utf16, "a.pu", at, language).unwrap();
            assert_eq!(item.change.start.character, 2);
            assert_eq!((&*item.name, &*item.change.text), ("push", "push"));
            let documentation = item.documentation.unwrap_or_default();
            (item.label, item.detail.unwrap_or_default(), documentation)
        };
        let expected = |label: &str, detail: &str, documentation: &str| {
            (
                label.to_owned(),
                detail.to_owned(),
                documentation.to_owned(),
            )
        };

        // vtsls repeats the dot, and says first where the name comes from.
        let typescript = json!({"label":"push", "filterText":".push", "detail":"Add import from \"./a\"\n\nfunction push(\n  a: A\n): B",
            "documentation":{"kind":"markdown", "value":"Adds.\n\n@param a"}, "textEdit":{"range":range(1, 4), "newText":".push"}});
        assert_eq!(
            read("typescript", typescript),
            expected(
                "push",
                "Add import from \"./a\"",
                "```typescript\nAdd import from \"./a\"\n```\n\n```typescript\nfunction push( a: A ): B\n```\n\nAdds.\n\n@param a"
            )
        );
        let method = json!({"label":"push", "detail":"(method) A.push(a: A): B"});
        let block = "```typescript\n(method) A.push(a: A): B\n```";
        assert_eq!(
            read("typescript", method),
            expected("push", "A.push(a: A): B", block)
        );
        let python = json!({"label":"push", "detail":"Auto-import", "documentation":{"value":"```python\ndef push(a: A) -> B\n```\n---\nAdds."}});
        let block = "```python\ndef push(a: A) -> B\n```\n\nAdds.";
        assert_eq!(
            read("python", python),
            expected("push", "def push(a: A) -> B", block)
        );
        let c = json!({"label":"\u{2022}push", "filterText":"push", "insertText":"push", "detail":"int", "labelDetails":{"detail":"(struct a a)"}});
        let block = "```c\nint push(struct a a)\n```";
        assert_eq!(
            read("c", c),
            expected("push", "int push(struct a a)", block)
        );
        let zig =
            json!({"label":"push", "detail":"fn (a: A) B", "labelDetails":{"detail":"(a: A)"}});
        assert_eq!(read("zig", zig).1, "fn (a: A) B");
    }
}
