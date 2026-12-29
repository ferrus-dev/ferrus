//! What a model gets for a place in a text, and what of its answer fits there.

/// The longest suggestion.
const LINES: usize = 10;
/// Where an answer ends, whatever the server makes of them. The marks of [`Marks`] are among these.
const ENDS: [&str; 16] = [
    "<|fim_prefix|>",
    "<|fim_suffix|>",
    "<|fim_middle|>",
    "<|fim_pad|>",
    "<|file_sep|>",
    "<|file_separator|>",
    "<|endoftext|>",
    "<|im_end|>",
    "<fim_prefix>",
    "<fim_suffix>",
    "<fim_middle>",
    "<file_sep>",
    "<EOT>",
    "[PREFIX]",
    "[SUFFIX]",
    "</s>",
];
/// Where the cursor is, for a chat model.
const CURSOR: &str = "<cursor/>";

pub(super) const INSTRUCTIONS: &str = "You complete text in an editor. The user sends a part of a file, with <cursor/> where the cursor is. Answer with the text to insert there and nothing else: no explanation, no code fence, and nothing that stands in the file already.

- Keep to the style and the indentation of the file
- End with the statement, the block, or the sentence, after ten lines at most
- When nothing should follow, answer with nothing";

/// The place of the cursor.
#[derive(Debug, Clone, Copy)]
pub(super) struct Gap<'a> {
    pub before: &'a str,
    pub after: &'a str,
}

/// How a model that fills in the middle was taught where that is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Marks {
    Qwen,
    StarCoder,
    CodeLlama,
    DeepSeek,
    Codestral,
}

impl Marks {
    /// By the name of the model, which may have its publisher, size, and format around it.
    pub(super) fn of(model: &str) -> Option<Self> {
        let model = model.to_ascii_lowercase();
        let has = |part: &str| model.contains(part);
        // The first one of Qwen was taught as StarCoder was.
        if has("starcoder") || has("codeqwen") {
            Some(Self::StarCoder)
        } else if has("qwen") && has("coder") || has("codegemma") {
            Some(Self::Qwen)
        } else if has("codellama") || has("code-llama") {
            Some(Self::CodeLlama)
        } else if has("deepseek-coder") {
            Some(Self::DeepSeek)
        } else if has("codestral") {
            Some(Self::Codestral)
        } else {
            None
        }
    }

    pub(super) fn prompt(self, gap: Gap) -> String {
        let Gap { before, after } = gap;
        match self {
            Self::Qwen => format!("<|fim_prefix|>{before}<|fim_suffix|>{after}<|fim_middle|>"),
            Self::StarCoder => format!("<fim_prefix>{before}<fim_suffix>{after}<fim_middle>"),
            Self::CodeLlama => format!("<PRE> {before} <SUF>{after} <MID>"),
            Self::DeepSeek => format!(
                "<\u{ff5c}fim\u{2581}begin\u{ff5c}>{before}<\u{ff5c}fim\u{2581}hole\u{ff5c}>{after}<\u{ff5c}fim\u{2581}end\u{ff5c}>"
            ),
            Self::Codestral => format!("[SUFFIX]{after}[PREFIX]{before}"),
        }
    }

    /// At most four, since some servers refuse more.
    pub(super) fn stops(self) -> &'static [&'static str] {
        match self {
            Self::Qwen => &[
                "<|endoftext|>",
                "<|fim_prefix|>",
                "<|file_sep|>",
                "<|file_separator|>",
            ],
            Self::StarCoder => &["<|endoftext|>", "<fim_prefix>", "<file_sep>"],
            Self::CodeLlama => &["<EOT>", "<PRE>", "<SUF>", "<MID>"],
            Self::DeepSeek => &[
                "<\u{ff5c}fim\u{2581}begin\u{ff5c}>",
                "<\u{ff5c}end\u{2581}of\u{2581}sentence\u{ff5c}>",
            ],
            Self::Codestral => &["[PREFIX]", "[SUFFIX]"],
        }
    }
}

/// Line ends as models know them.
pub(super) fn plain(text: &str) -> String {
    text.replace("\r\n", "\n")
}

pub(super) fn message(path: &str, gap: Gap) -> String {
    format!("File: {path}\n\n{}{CURSOR}{}", gap.before, gap.after)
}

impl Gap<'_> {
    /// The line of the cursor on both sides of it.
    fn line(&self) -> (&str, &str) {
        let before = self.before.rsplit('\n').next().unwrap_or_default();
        let after = self.after.split('\n').next().unwrap_or_default();
        (before, after)
    }

    /// Whether more of the answer changes nothing.
    pub(super) fn has_enough(&self, answer: &str) -> bool {
        self.end(answer).is_some()
    }

    /// The part of an answer that fits here. Empty when nothing does.
    pub(super) fn fit(&self, answer: &str) -> String {
        let text = &answer[..self.end(answer).unwrap_or(answer.len())];
        self.without_the_rest(text).trim_end().to_owned()
    }

    /// Where the statement, or the block of statements, ends. `None` when it may go on.
    fn end(&self, answer: &str) -> Option<usize> {
        let found = ENDS.iter().filter_map(|end| answer.find(end)).min();
        let text = &answer[..found.unwrap_or(answer.len())];
        let (start, rest) = self.line();
        let has_start = !start.trim().is_empty();
        let base = indentation(start);
        let mut open = 0;
        let mut at = 0;
        for (number, line) in text.split_inclusive('\n').enumerate() {
            let is_blank = line.trim().is_empty();
            if number > 0 {
                if number == LINES || !rest.trim().is_empty() {
                    return Some(at);
                }
                // What is still being written may get a letter, or become deeper.
                if is_blank && !line.ends_with('\n') {
                    break;
                }
                let indent = indentation(line);
                let is_after = is_blank || indent < base || has_start && indent == base;
                let has_text = !text[..at].trim().is_empty();
                if open <= 0 && is_after && has_text {
                    return Some(at);
                }
            }
            open += opened(line);
            at += line.len();
        }
        found
    }

    /// Models like to write once more what follows the cursor.
    fn without_the_rest<'t>(&self, text: &'t str) -> &'t str {
        let (start, rest) = self.line();
        let rest = rest.trim();
        if !rest.is_empty() {
            let ends = rest.char_indices().map(|(at, next)| at + next.len_utf8());
            let ends: Vec<_> = ends.collect();
            let same = ends.into_iter().rev().find_map(|end| {
                let text = text.trim_end().strip_suffix(&rest[..end])?;
                // `b()` before a `)` has a bracket of its own.
                is_closed(text).then_some(text)
            });
            return same.unwrap_or(text);
        }

        let mut following = self.after.lines().skip(1);
        let Some(next) = following.find(|line| !line.trim().is_empty()) else {
            return text;
        };
        let mut at = 0;
        for line in text.split_inclusive('\n') {
            let is_same = match at {
                0 => format!("{start}{line}").trim_end() == next.trim_end(),
                _ => line.trim_end() == next.trim_end(),
            };
            if is_same && is_closed(&text[..at]) {
                return &text[..at];
            }
            at += line.len();
        }
        text
    }

    /// What a chat model meant: it explains, and begins with what is there already.
    pub(super) fn insertion<'t>(&self, answer: &'t str) -> &'t str {
        let answer = match answer.trim_start().strip_prefix("<think>") {
            Some(thoughts) => thoughts
                .split_once("</think>")
                .map_or("", |(_, answer)| answer.trim_start_matches('\n')),
            None => answer,
        };
        let answer = match answer.split_once("```") {
            Some((_, fenced)) => {
                let code = fenced.split_once('\n').map_or("", |(_, code)| code);
                let code = code.split_once("```").map_or(code, |(code, _)| code);
                code.strip_suffix('\n').unwrap_or(code)
            }
            None => answer,
        };
        let answer = answer.split(CURSOR).next().unwrap_or_default();
        let (start, _) = self.line();
        if start.trim().is_empty() {
            // It has indented the first line, or began a new one.
            let answer = answer.trim_start_matches('\n');
            return answer.strip_prefix(start).unwrap_or(answer);
        }

        let repeated = answer.trim_start().strip_prefix(start.trim());
        // One letter says little.
        let repeated = repeated.filter(|_| start.trim().len() > 2);
        let answer = repeated.unwrap_or(answer);
        match start.ends_with(' ') {
            true => answer.trim_start_matches(' '),
            false => answer,
        }
    }
}

fn indentation(line: &str) -> usize {
    line.len() - line.trim_start_matches([' ', '\t']).len()
}

/// How many brackets stay open, or how many more are closed.
fn opened(text: &str) -> i32 {
    let count = |next| match next {
        '(' | '[' | '{' => 1,
        ')' | ']' | '}' => -1,
        _ => 0,
    };
    text.chars().map(count).sum()
}

/// Whether the text closes what it opens, and nothing else.
fn is_closed(text: &str) -> bool {
    opened(text) == 0 && text.matches('"').count() % 2 == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The place of `|`, and what an answer becomes there.
    fn fit(place: &str, answer: &str) -> String {
        let (before, after) = place.split_once('|').unwrap();
        Gap { before, after }.fit(answer)
    }

    fn insertion(place: &str, answer: &str) -> String {
        let (before, after) = place.split_once('|').unwrap();
        let gap = Gap { before, after };
        gap.fit(gap.insertion(answer))
    }

    #[test]
    fn a_model_is_asked_as_it_was_taught() {
        let marks = [
            ("qwen/Qwen2.5-Coder-1.5B-GGUF", Some(Marks::Qwen)),
            ("qwen3-coder:30b", Some(Marks::Qwen)),
            ("codegemma:2b", Some(Marks::Qwen)),
            ("CodeQwen1.5-7B", Some(Marks::StarCoder)),
            ("starcoder2-3b", Some(Marks::StarCoder)),
            ("CodeLlama-7b-hf", Some(Marks::CodeLlama)),
            ("deepseek-coder-v2-lite", Some(Marks::DeepSeek)),
            ("codestral-latest", Some(Marks::Codestral)),
            ("qwen3-4b", None),
            ("deepseek-chat", None),
        ];
        for (model, expected) in marks {
            assert_eq!(Marks::of(model), expected, "{model}");
        }
        let gap = Gap {
            before: "a",
            after: "b",
        };
        assert_eq!(Marks::Codestral.prompt(gap), "[SUFFIX]b[PREFIX]a");
        assert_eq!(Marks::CodeLlama.prompt(gap), "<PRE> a <SUF>b <MID>");
        for marks in [Marks::Qwen, Marks::StarCoder, Marks::DeepSeek] {
            let prompt = marks.prompt(gap);
            assert!(prompt.find('a') < prompt.rfind('b'), "{prompt}");
            assert!(marks.stops().len() <= 4);
        }
    }

    #[test]
    fn a_suggestion_ends_with_its_statement() {
        let line = "fn a() {\n    let b = |\n}\n";
        assert_eq!(fit(line, "c(1);\n    let d = 2;"), "c(1);");
        assert_eq!(
            fit(line, "c(\n        1,\n    );\n    d();"),
            "c(\n        1,\n    );"
        );
        assert_eq!(fit(line, "c<|endoftext|>more"), "c");
        // A blank line lets it write several.
        let blank = "fn a() {\n    |\n}\n";
        assert_eq!(fit(blank, "b();\n    c();\n}"), "b();\n    c();");
        assert_eq!(fit(blank, "b();\n\n    c();"), "b();");
        assert_eq!(fit(blank, &"b();\n    ".repeat(30)).lines().count(), LINES);
        // Without brackets the indentation says it.
        let python = "def a():|\n";
        assert_eq!(fit(python, "\n    b()\n    c()\nd()"), "\n    b()\n    c()");
        for nothing in ["", "  \n\n", "<|endoftext|>"] {
            assert_eq!(fit(blank, nothing), "", "{nothing:?}");
        }
    }

    #[test]
    fn an_answer_is_cut_off_only_when_it_is_complete() {
        let has_enough = |place: &str, answer: &str| {
            let (before, after) = place.split_once('|').unwrap();
            Gap { before, after }.has_enough(answer)
        };
        let line = "  a = |\n";
        assert!(!has_enough(line, "b") && !has_enough(line, "b\n"));
        // It may still become deeper than the line before it.
        assert!(!has_enough(line, "b\n  ") && has_enough(line, "b\n  c"));
        assert!(!has_enough(line, "b(\n  c"));
        assert!(has_enough("a(|)", "b\nc") && !has_enough("a(|)", "b"));
    }

    #[test]
    fn what_follows_is_not_written_twice() {
        assert_eq!(fit("a(|)", "b, c)"), "b, c");
        assert_eq!(fit("a(|);", "b);"), "b");
        assert_eq!(fit("a(|)", "b()"), "b()");
        assert_eq!(fit("a(|)", "b())"), "b()");
        assert_eq!(fit("a(\"|\")", "b\")"), "b");
        assert_eq!(fit("a(|)", "\"b\""), "\"b\"");
        // The last line of the block is there already, and so is the next statement.
        assert_eq!(fit("{\n  |\n}\n", "a\n}"), "a");
        assert_eq!(fit("{\n  |\n  b;\n}\n", "a;\n  b;\n}"), "a;");
        assert_eq!(fit("{\n  |\n  b;\n}\n", "b;"), "");
        assert_eq!(
            fit("{\n  |\n}\n", "if a {\n    b\n  }"),
            "if a {\n    b\n  }"
        );
    }

    #[test]
    fn a_chat_model_is_taken_at_its_code() {
        let line = "fn a() {\n    let b = |\n}\n";
        for answer in [
            "c;",
            "let b = c;",
            "    let b = c;",
            " c;",
            "```rust\nc;\n```",
            "Here it is:\n```\nlet b = c;\n```\nIt is short.",
            "<think>\nc or d?\n</think>\n\nc;",
            "c;<cursor/>",
        ] {
            assert_eq!(insertion(line, answer), "c;", "{answer:?}");
        }
        assert_eq!(insertion(line, "<think>\nc"), "");
        let blank = "fn a() {\n    |\n}\n";
        assert_eq!(insertion(blank, "    b();\n    c();"), "b();\n    c();");
        assert_eq!(insertion("a|", "a"), "a");
    }
}
