//! What Nano used for a task or a specification: how much, for what, and in which part of the work.

use crate::{
    project::{Project, ask},
    theme::Colors,
    ui,
};
use ferrus::bridge::{
    Answer, Command, ConversationKind, UsageOf, UsageReport, UsageSource, UsageTotals, UsedBy,
};
use gpui::{
    AnyElement, App, Context, Entity, SharedString, Subscription, Task, Window, div, prelude::*,
    px, relative,
};
use std::time::Duration;

/// How often the numbers of running work are read.
const REFRESH: Duration = Duration::from_secs(5);
/// Shares with a line of their own.
const SHARES: usize = 8;

pub struct UsageView {
    project: Entity<Project>,
    of: UsageOf,
    report: Option<UsageReport>,
    open: bool,
    /// The runs and conversations as they were when the report was asked for.
    seen: Vec<(String, String)>,
    _project: Subscription,
    _refresh: Task<()>,
}

impl UsageView {
    pub fn new(
        project: Entity<Project>,
        of: UsageOf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self {
            _project: cx.observe_in(&project, window, |this, _, window, cx| {
                if this.work(cx) != this.seen {
                    this.read(window, cx);
                }
            }),
            _refresh: cx.spawn_in(window, async move |this, cx| {
                loop {
                    cx.background_executor().timer(REFRESH).await;
                    let read = this.update_in(cx, |this, window, cx| {
                        if this.is_working(cx) {
                            this.read(window, cx);
                        }
                    });
                    if read.is_err() {
                        return;
                    }
                }
            }),
            project,
            of,
            report: None,
            open: false,
            seen: Vec::new(),
        };
        view.read(window, cx);
        view
    }

    fn read(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.seen = self.work(cx);
        let of = self.of.clone();
        ask(
            &self.project,
            Command::ReadUsage { of },
            window,
            cx,
            |this, answer, _, _| {
                // The rest of the page says what is wrong with the project.
                if let Ok(Answer::Usage { usage }) = answer {
                    this.report = Some(usage);
                }
            },
        );
    }

    fn work(&self, cx: &App) -> Vec<(String, String)> {
        let state = self.project.read(cx).state.as_ref();
        let runs = state.into_iter().flat_map(|state| &state.runs);
        let chats = state.into_iter().flat_map(|state| &state.conversations);
        runs.map(|run| (run.id.clone(), run.status.clone()))
            .chain(chats.map(|chat| (chat.run_id.clone(), chat.live.to_string())))
            .collect()
    }

    fn is_working(&self, cx: &App) -> bool {
        let work = self.work(cx);
        work.iter().any(|(_, status)| {
            matches!(
                status.as_str(),
                "running" | "checking" | "reviewing" | "true"
            )
        })
    }

    fn part_name(&self, by: &UsedBy, cx: &App) -> SharedString {
        let state = self.project.read(cx).state.as_ref();
        match by {
            UsedBy::Run { id } => {
                let run = state.and_then(|state| state.runs.iter().find(|run| run.id == *id));
                let Some(run) = run else {
                    return id.clone().into();
                };
                let role = ui::role_name(&run.role);
                format!("{role}, {}", ui::short_time(&run.started_at)).into()
            }
            UsedBy::Task { id } => {
                let task = state.and_then(|state| state.tasks.iter().find(|task| task.id == *id));
                let title = task.map(|task| ui::plain(&task.title));
                format!("{id}  {}", title.unwrap_or_default()).into()
            }
            UsedBy::Conversations { kind } => match kind {
                ConversationKind::Work => "Chats",
                ConversationKind::Spec => "Writing the specification",
                ConversationKind::Tasks => "Preparing the tasks",
                ConversationKind::Review => "Reviews",
                ConversationKind::Archive => "Archiving",
            }
            .into(),
        }
    }

    fn details(&self, report: &UsageReport, cx: &App) -> Vec<AnyElement> {
        let mut rows = vec![
            ui::caption("What filled the requests", cx)
                .pt_2()
                .into_any_element(),
        ];
        let shares = shares(&report.total);
        let largest = shares.first().map_or(0, |(_, tokens)| *tokens);
        rows.extend(
            shares
                .into_iter()
                .map(|(name, tokens)| share(name, tokens, largest, &report.total, cx)),
        );
        rows.push(
            ui::hint(
                "Every request sends the whole history again, so the same text counts many times. The tokens are divided by the length of the text.",
                cx,
            )
            .text_size(px(12.))
            .into_any_element(),
        );
        if report.parts.len() > 1 {
            let caption = match self.of {
                UsageOf::Task { .. } => "By run",
                UsageOf::Spec { .. } => "By part of the work",
            };
            rows.push(ui::caption(caption, cx).pt_2().into_any_element());
            rows.extend(report.parts.iter().map(|part| {
                let usage = &part.usage;
                line(self.part_name(&part.by, cx), cx)
                    .child(number(format!("{} in", ui::tokens(usage.input_tokens)), cx))
                    .child(number(
                        format!("{} out", ui::tokens(usage.output_tokens)),
                        cx,
                    ))
                    .child(number(format!("{} requests", usage.requests), cx).w(px(96.)))
                    .into_any_element()
            }));
        }
        rows
    }
}

fn line(name: SharedString, cx: &App) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap_3()
        .text_size(px(12.5))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(cx.colors().text)
                .child(name),
        )
}

fn number(text: String, cx: &App) -> gpui::Div {
    ui::mono(text, cx)
        .flex_none()
        .w(px(72.))
        .text_right()
        .text_color(cx.colors().dim)
}

/// The largest parts of the input, with all others as one.
fn shares(usage: &UsageTotals) -> Vec<(SharedString, u64)> {
    let name = |source: &UsageSource| match source {
        UsageSource::Tools => "Descriptions of the tools".into(),
        UsageSource::SystemPrompt => "Instructions of Nano".into(),
        UsageSource::Messages => "Task and messages".into(),
        UsageSource::Answers => "Answers and tool calls, with the code in them".into(),
        UsageSource::Reasoning => "Reasoning".into(),
        UsageSource::Results { tool } => format!("Results of {tool}").into(),
    };
    let mut shares: Vec<(SharedString, u64)> = usage
        .shares
        .iter()
        .take(SHARES)
        .map(|share| (name(&share.source), share.tokens))
        .collect();
    let rest = usage.shares.iter().skip(SHARES);
    let rest: u64 = rest.map(|share| share.tokens).sum();
    if rest > 0 {
        shares.push(("Everything else".into(), rest));
    }
    shares
}

fn share(
    name: SharedString,
    tokens: u64,
    largest: u64,
    total: &UsageTotals,
    cx: &App,
) -> AnyElement {
    let colors = cx.colors();
    let width = tokens as f32 / largest.max(1) as f32;
    line(name, cx)
        .child(
            div().flex_none().w(px(220.)).h(px(8.)).child(
                div()
                    .h_full()
                    .w(relative(width))
                    .min_w(px(2.))
                    .rounded_r(px(4.))
                    .bg(colors.accent),
            ),
        )
        .child(number(ui::tokens(tokens), cx))
        .child(number(percent(tokens, total.input_tokens), cx).w(px(40.)))
        .into_any_element()
}

fn percent(part: u64, whole: u64) -> String {
    match part as f64 * 100. / whole.max(1) as f64 {
        share if share > 0. && share < 1. => "<1%".into(),
        share => format!("{share:.0}%"),
    }
}

/// A number, what it counts, and what belongs to it.
fn figure(name: &'static str, value: String, more: Option<String>, cx: &App) -> AnyElement {
    div()
        .flex_1()
        .min_w(px(110.))
        .child(ui::hint(name, cx).text_size(px(12.)))
        .child(ui::heading(value, cx).text_size(px(17.)))
        .children(more.map(|more| ui::hint(more, cx).text_size(px(12.))))
        .into_any_element()
}

fn figures(usage: &UsageTotals, cx: &App) -> gpui::Div {
    let about = |tokens: u64| {
        let sign = if usage.estimated { "up to " } else { "" };
        format!("{sign}{}", ui::tokens(tokens))
    };
    // A share of an estimate would say nothing.
    let known = |tokens: Option<u64>| tokens.filter(|_| !usage.estimated);
    let cached = known(usage.cached_tokens).map(|tokens| {
        let share = percent(tokens, usage.input_tokens);
        format!("{share} from the cache")
    });
    let reasoning = known(usage.reasoning_tokens).map(|tokens| {
        let share = percent(tokens, usage.output_tokens);
        format!("{share} reasoning")
    });
    let window = usage.context_window.map(|window| {
        let share = percent(usage.largest_request, window);
        format!("{share} of {}", ui::tokens(window))
    });
    let time = format!(
        "model {}, tools {}",
        ui::duration(usage.model_seconds),
        ui::duration(usage.tool_seconds)
    );
    div()
        .flex()
        .flex_wrap()
        .gap_3()
        .child(figure(
            "Input tokens",
            about(usage.input_tokens),
            cached,
            cx,
        ))
        .child(figure(
            "Output tokens",
            about(usage.output_tokens),
            reasoning,
            cx,
        ))
        .child(figure(
            "Requests",
            usage.requests.to_string(),
            Some(format!("{} tool calls", usage.tool_calls)),
            cx,
        ))
        .child(figure(
            "Largest request",
            ui::tokens(usage.largest_request),
            window,
            cx,
        ))
        .child(figure(
            "Time",
            ui::duration(usage.model_seconds + usage.tool_seconds),
            Some(time),
            cx,
        ))
}

/// What the numbers hide.
fn remarks(report: &UsageReport) -> Vec<String> {
    let usage = &report.total;
    let mut remarks = Vec::new();
    if usage.empty_answers > 0 {
        remarks.push(format!(
            "The model answered with nothing {} of {} times. Those requests used {} input tokens.",
            usage.empty_answers,
            usage.requests,
            ui::tokens(usage.empty_answer_tokens)
        ));
    }
    if usage.failed_requests > 0 {
        remarks.push(format!(
            "Failed requests: {}. What they used is not known, and is not counted.",
            usage.failed_requests
        ));
    }
    if report.uncounted_runs > 0 {
        remarks.push(format!(
            "Runs that are not counted: {}. They have no journal of Nano.",
            report.uncounted_runs
        ));
    }
    if usage.estimated {
        remarks.push(
            "The server left out some of its numbers. High estimates of Nano stand for them."
                .into(),
        );
    }
    remarks
}

impl Render for UsageView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let report = self.report.clone().filter(|report| {
            report.total.requests + report.total.failed_requests + report.uncounted_runs > 0
        });
        // Nothing was used yet, so there is nothing to show.
        let Some(report) = report else {
            return div();
        };
        let label = if self.open {
            "Show less"
        } else {
            "Where it went..."
        };
        let toggle =
            ui::small_button("usage-details", label).on_click(cx.listener(|this, _, _, cx| {
                this.open = !this.open;
                cx.notify();
            }));
        let colors = cx.colors();
        ui::card(cx)
            .child(ui::caption("Usage", cx))
            .child(figures(&report.total, cx))
            .children(
                remarks(&report)
                    .into_iter()
                    .map(|remark| ui::hint(remark, cx).text_color(colors.amber)),
            )
            .when(self.open, |card| card.children(self.details(&report, cx)))
            .when(report.total.requests > 0, |card| {
                card.child(div().flex().pt_1().child(toggle))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrus::bridge::UsageShare;

    #[test]
    fn small_shares_become_one_line() {
        let shares_of = |count: u64| UsageTotals {
            input_tokens: 100,
            shares: (0..count)
                .map(|index| UsageShare {
                    source: UsageSource::Results {
                        tool: format!("tool-{index}"),
                    },
                    tokens: 10,
                })
                .collect(),
            ..UsageTotals::default()
        };
        assert_eq!(shares(&shares_of(8)).len(), 8);
        let folded = shares(&shares_of(11));
        assert_eq!(folded.len(), 9);
        assert_eq!(folded[8], ("Everything else".into(), 30));
        assert_eq!(folded[0].0, "Results of tool-0");
    }

    #[test]
    fn shares_are_never_shown_as_nothing() {
        assert_eq!(percent(0, 10), "0%");
        assert_eq!(percent(1, 1_000), "<1%");
        assert_eq!(percent(1, 3), "33%");
        assert_eq!(percent(0, 0), "0%");
    }

    #[test]
    fn what_is_missing_from_the_numbers_is_said() {
        let mut report = UsageReport::default();
        assert!(remarks(&report).is_empty());
        report.total = UsageTotals {
            requests: 30,
            empty_answers: 7,
            empty_answer_tokens: 140_721,
            failed_requests: 1,
            estimated: true,
            ..UsageTotals::default()
        };
        report.uncounted_runs = 2;
        let remarks = remarks(&report);
        assert_eq!(remarks.len(), 4);
        assert!(remarks[0].contains("7 of 30") && remarks[0].contains("140k"));
    }
}
