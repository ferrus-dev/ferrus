//! MCP servers: what is connected, and a form that checks a server before it is saved.

use super::{choices, field};
use crate::{
    project::{Project, ask},
    theme::Colors,
    ui,
};
use ferrus::bridge::{Answer, Command, Endpoint, McpServer, McpTool};
use gpui::{AnyElement, App, Context, Entity, SharedString, Window, div, prelude::*, px};
use gpui_component::{
    Disableable, Sizable,
    checkbox::Checkbox,
    input::{Input, InputState, Textarea, TextareaState},
    switch::Switch,
};
use std::collections::{BTreeMap, BTreeSet};

pub struct ServerSettings {
    project: Entity<Project>,
    servers: Vec<McpServer>,
    form: Option<Form>,
    /// The server whose removal waits for a second click.
    removing: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Transport {
    Http,
    Program,
}

struct Form {
    /// The saved server being edited.
    replaces: Option<String>,
    enabled: bool,
    transport: Transport,
    name: Entity<InputState>,
    url: Entity<InputState>,
    command: Entity<InputState>,
    arguments: Entity<TextareaState>,
    environment: Entity<TextareaState>,
    tools: Option<Result<Vec<McpTool>, String>>,
    allowed: BTreeSet<String>,
    busy: bool,
}

impl ServerSettings {
    pub fn new(project: Entity<Project>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        ask(
            &project,
            Command::ListServers,
            window,
            cx,
            |this, answer, window, cx| {
                this.listed(answer, window, cx);
            },
        );
        Self {
            project,
            servers: Vec::new(),
            form: None,
            removing: None,
        }
    }

    fn listed(
        &mut self,
        answer: crate::link::Reply,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match answer {
            Ok(Answer::Servers { servers }) => {
                self.servers = servers;
                true
            }
            Ok(_) => false,
            Err(error) => {
                ui::complain(error, window, cx);
                false
            }
        }
    }

    fn order(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        ask(
            &self.project,
            command,
            window,
            cx,
            |this, answer, window, cx| {
                this.listed(answer, window, cx);
            },
        );
    }

    fn edit(&mut self, server: Option<McpServer>, window: &mut Window, cx: &mut Context<Self>) {
        self.form = Some(Form::new(server, window, cx));
        cx.notify();
    }

    fn check(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &mut self.form else {
            return;
        };
        let server = match form.server(cx) {
            Ok(server) => server,
            Err(error) => {
                form.tools = Some(Err(error));
                cx.notify();
                return;
            }
        };
        form.busy = true;
        ask(
            &self.project,
            Command::ProbeServer { server },
            window,
            cx,
            |this, answer, _, _| {
                let Some(form) = &mut this.form else {
                    return;
                };
                form.busy = false;
                form.tools = Some(match answer {
                    Ok(Answer::Tools { tools }) => {
                        form.offer(&tools);
                        Ok(tools)
                    }
                    Ok(_) => Err("ferrus did not list the tools".into()),
                    Err(error) => Err(error),
                });
            },
        );
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &mut self.form else {
            return;
        };
        let server = match form.server(cx) {
            Ok(server) => server,
            Err(error) => return ui::complain(error, window, cx),
        };
        form.busy = true;
        let command = Command::SaveServer {
            server,
            replaces: form.replaces.clone(),
        };
        ask(
            &self.project,
            command,
            window,
            cx,
            |this, answer, window, cx| {
                if this.listed(answer, window, cx) {
                    this.form = None;
                } else if let Some(form) = &mut this.form {
                    form.busy = false;
                }
            },
        );
        cx.notify();
    }

    fn row(&self, index: usize, server: &McpServer, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.colors();
        let place = match &server.endpoint {
            Endpoint::Http { url } => url.clone(),
            Endpoint::Stdio { command, args, .. } => {
                let mut line = vec![command.as_str()];
                line.extend(args.iter().map(String::as_str));
                line.join(" ")
            }
        };
        let head = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                ui::mono(server.id.clone(), cx)
                    .text_size(px(13.))
                    .text_color(if server.enabled {
                        colors.bright
                    } else {
                        colors.dim
                    }),
            )
            .when(server.global, |head| {
                head.child(ui::badge("every project", colors.accent, cx))
            })
            .child(div().flex_1())
            .when(!server.global, |head| {
                let toggled = server.clone();
                let edited = server.clone();
                let removed = server.id.clone();
                let sure = self.removing.as_ref() == Some(&server.id);
                head.child(
                    ui::small_button(("edit", index), "Edit").on_click(cx.listener(
                        move |this, _, window, cx| this.edit(Some(edited.clone()), window, cx),
                    )),
                )
                .child(
                    ui::small_button(("remove", index), if sure { "Sure?" } else { "Remove" })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if this.removing.as_ref() == Some(&removed) {
                                this.removing = None;
                                let id = removed.clone();
                                this.order(Command::RemoveServer { id }, window, cx);
                            } else {
                                this.removing = Some(removed.clone());
                            }
                            cx.notify();
                        })),
                )
                .child(
                    Switch::new(("enabled", index))
                        .small()
                        .checked(server.enabled)
                        .accessibility_label(format!("Use {}", server.id))
                        .on_change(cx.listener(move |this, enabled: &bool, window, cx| {
                            let server = McpServer {
                                enabled: *enabled,
                                ..toggled.clone()
                            };
                            let replaces = Some(server.id.clone());
                            this.order(Command::SaveServer { server, replaces }, window, cx);
                        })),
                )
            });
        ui::card(cx)
            .child(head)
            .child(
                ui::mono(place, cx)
                    .text_size(px(11.5))
                    .text_color(colors.dim),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .children(server.allow.iter().map(|tool| {
                        ui::mono(tool.clone(), cx)
                            .text_size(px(11.))
                            .px(px(6.))
                            .py(px(1.))
                            .rounded(px(5.))
                            .bg(colors.elevated)
                    })),
            )
            .into_any_element()
    }

    fn form(&self, form: &Form, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.colors();
        let title = match &form.replaces {
            Some(id) => format!("Edit {id}"),
            None => "Add a server".into(),
        };
        let transports = [
            (Transport::Http, SharedString::from("HTTP")),
            (Transport::Program, "program on this computer".into()),
        ];
        let endpoint = match form.transport {
            Transport::Http => vec![field(
                "URL",
                Input::new(&form.url),
                Some(
                    "Streamable HTTP. HTTPS, or HTTP on this computer. Servers that ask for sign-in are not supported yet.",
                ),
                cx,
            )],
            Transport::Program => vec![
                field(
                    "Command",
                    Input::new(&form.command),
                    Some("A program on your PATH, such as npx or uvx, or its full path."),
                    cx,
                ),
                field(
                    "Arguments",
                    Textarea::new(&form.arguments),
                    Some("One on each line."),
                    cx,
                ),
                field(
                    "Environment",
                    Textarea::new(&form.environment),
                    Some(
                        "NAME=value on each line. The program sees only these, PATH, and HOME. Saved values are not shown: leave one empty to keep it.",
                    ),
                    cx,
                ),
            ],
        };
        let tools = form.tools.as_ref().map(|tools| match tools {
            Err(error) => ui::callout(colors.danger, cx).child(error.clone()),
            Ok(tools) if tools.is_empty() => {
                ui::callout(colors.amber, cx).child("The server answered, and it has no tools.")
            }
            Ok(tools) => div()
                .flex()
                .flex_col()
                .gap_2()
                .child(ui::caption("Tools Nano may call", cx))
                .children(
                    tools
                        .iter()
                        .enumerate()
                        .map(|(index, tool)| tool_row(index, tool, &form.allowed, cx)),
                ),
        });
        ui::card(cx)
            .gap_4()
            .child(ui::heading(title, cx))
            .child(field(
                "Name",
                Input::new(&form.name),
                Some("Up to 24 lowercase letters, digits, and _. The model sees it in the names of the tools."),
                cx,
            ))
            .child(field(
                "Reached over",
                choices(
                    "transport",
                    transports,
                    &form.transport,
                    cx,
                    |this: &mut Self, transport, _, _| {
                        if let Some(form) = &mut this.form {
                            form.transport = transport;
                            form.tools = None;
                        }
                    },
                ),
                None,
                cx,
            ))
            .children(endpoint)
            .children(tools)
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(ui::small_button("cancel", "Cancel").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.form = None;
                            cx.notify();
                        },
                    )))
                    .child(
                        ui::small_button("check", "Check")
                            .loading(form.busy)
                            .disabled(form.busy)
                            .on_click(cx.listener(|this, _, window, cx| this.check(window, cx))),
                    )
                    .child(
                        ui::main_button("save-server", "Save")
                            .disabled(form.busy || form.allowed.is_empty())
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    ),
            )
            .into_any_element()
    }
}

fn tool_row(
    index: usize,
    tool: &McpTool,
    allowed: &BTreeSet<String>,
    cx: &mut Context<ServerSettings>,
) -> AnyElement {
    let name = tool.name.clone();
    let explanation = tool.problem.clone().unwrap_or(tool.description.clone());
    div()
        .flex()
        .gap_2()
        .child(
            Checkbox::new(("allow", index))
                .checked(allowed.contains(&tool.name))
                .disabled(tool.problem.is_some())
                .accessibility_label(tool.name.clone())
                .on_change(cx.listener(move |this, checked: &bool, _, cx| {
                    if let Some(form) = &mut this.form {
                        if *checked {
                            form.allowed.insert(name.clone());
                        } else {
                            form.allowed.remove(&name);
                        }
                    }
                    cx.notify();
                })),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(ui::mono(tool.name.clone(), cx).text_color(cx.colors().bright))
                .child(
                    ui::hint(explanation, cx)
                        .text_size(px(12.))
                        .line_clamp(2)
                        .when(tool.problem.is_some(), |text| {
                            text.text_color(cx.colors().danger)
                        }),
                ),
        )
        .into_any_element()
}

impl Form {
    fn new(
        server: Option<McpServer>,
        window: &mut Window,
        cx: &mut Context<ServerSettings>,
    ) -> Self {
        let (mut url, mut command, mut arguments, mut environment) = Default::default();
        let mut transport = Transport::Http;
        match server.as_ref().map(|server| &server.endpoint) {
            Some(Endpoint::Http { url: saved }) => url = saved.clone(),
            Some(Endpoint::Stdio {
                command: saved,
                args,
                env,
            }) => {
                transport = Transport::Program;
                command = saved.clone();
                arguments = args.join("\n");
                environment = env
                    .keys()
                    .filter(|name| !matches!(name.as_str(), "PATH" | "HOME"))
                    .map(|name| format!("{name}="))
                    .collect::<Vec<_>>()
                    .join("\n");
            }
            None => {}
        }

        let mut input = |value: String, hint: &'static str| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(hint)
                    .default_value(value)
            })
        };
        let name = input(
            server
                .as_ref()
                .map(|server| server.id.clone())
                .unwrap_or_default(),
            "docs",
        );
        let url: Entity<InputState> = input(url, "https://example.com/mcp");
        let command: Entity<InputState> = input(command, "npx");
        let mut area = |value: String, hint: &'static str| {
            cx.new(|cx| {
                TextareaState::new(window, cx)
                    .auto_grow(2, 8)
                    .placeholder(hint)
                    .default_value(value)
            })
        };
        Self {
            arguments: area(arguments, "-y\n@example/mcp-server"),
            environment: area(environment, "EXAMPLE_MODE=read-only"),
            name,
            url,
            command,
            transport,
            enabled: server.as_ref().is_none_or(|server| server.enabled),
            allowed: server
                .as_ref()
                .map(|server| server.allow.iter().cloned().collect())
                .unwrap_or_default(),
            replaces: server.map(|server| server.id),
            tools: None,
            busy: false,
        }
    }

    /// Everything usable is allowed at first; a saved choice is kept where its tools still exist.
    fn offer(&mut self, tools: &[McpTool]) {
        let usable: BTreeSet<_> = tools
            .iter()
            .filter(|tool| tool.problem.is_none())
            .map(|tool| tool.name.clone())
            .collect();
        self.allowed.retain(|tool| usable.contains(tool));
        if self.allowed.is_empty() {
            self.allowed = usable;
        }
    }

    fn server(&self, cx: &App) -> Result<McpServer, String> {
        let endpoint = match self.transport {
            Transport::Http => Endpoint::Http {
                url: self.url.read(cx).value().trim().into(),
            },
            Transport::Program => Endpoint::Stdio {
                command: self.command.read(cx).value().trim().into(),
                args: lines(&self.arguments.read(cx).value()),
                env: environment(&self.environment.read(cx).value())?,
            },
        };
        Ok(McpServer {
            id: self.name.read(cx).value().trim().into(),
            endpoint,
            enabled: self.enabled,
            allow: self.allowed.iter().cloned().collect(),
            global: false,
        })
    }
}

fn lines(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

fn environment(text: &str) -> Result<BTreeMap<String, String>, String> {
    lines(text)
        .into_iter()
        .map(|line| {
            line.split_once('=')
                .map(|(name, value)| (name.trim().to_owned(), value.trim().to_owned()))
                .filter(|(name, _)| !name.is_empty())
                .ok_or_else(|| format!("{line:?} is not NAME=value"))
        })
        .collect()
}

impl Render for ServerSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows: Vec<_> = self
            .servers
            .iter()
            .enumerate()
            .map(|(index, server)| self.row(index, server, cx))
            .collect();
        let empty = rows.is_empty();
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(ui::hint(
                "Tools from other programs and services. They are kept on this computer for this project, not in the repository, and new chats and tasks get them.",
                cx,
            ))
            .children(rows)
            .when(empty && self.form.is_none(), |list| {
                list.child(ui::hint("No servers yet.", cx))
            })
            .child(match &self.form {
                Some(form) => self.form(form, cx),
                None => div()
                    .flex()
                    .child(
                        ui::main_button("add-server", "Add a server").on_click(cx.listener(
                            |this, _, window, cx| this.edit(None, window, cx),
                        )),
                    )
                    .into_any_element(),
            })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn arguments_and_variables_are_read_by_line() {
        assert_eq!(lines(" -y \n\n@a/b c\n"), ["-y", "@a/b c"]);
        let variables = environment("A=1=2\nEMPTY=\n").unwrap();
        assert_eq!(variables["A"], "1=2");
        assert_eq!(variables["EMPTY"], "");
        assert!(environment("oops").is_err());
        assert!(environment("=x").is_err());
    }
}
