//! An MCP server on stdio with one tool, `echo`, that goes wrong in the way its mode says.
//!
//! A test program that includes this file plays the server itself, in a process of its own. So there is no other
//! program to build and to find. The test harness writes a line or two before the server begins, which is no message:
//! clients pass over it.

use neva::prelude::{App, CallToolResponse, Content, MwContext, Next, Response, Tool, ToolSchema};
use serde_json::{Value, json};
use std::{
    io::Write,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

const NAME: &str = "plays_an_mcp_server";

/// The program and its arguments. `mode` is the mode and what belongs to it: the harness takes them for the names of
/// tests that do not exist.
pub fn command(mode: &[&str]) -> (PathBuf, Vec<String>) {
    // The harness leaves out the name of the program.
    let (_, module) = module_path!().split_once("::").unwrap();
    let name = format!("{module}::{NAME}");
    let options = ["--exact", "--ignored", "--nocapture", &name];
    let arguments = options.iter().chain(mode).map(|text| text.to_string());
    (std::env::current_exe().unwrap(), arguments.collect())
}

/// The same as lines of the settings of an MCP server.
#[allow(
    dead_code,
    reason = "Not every program that includes this writes settings"
)]
pub fn settings(mode: &[&str]) -> String {
    let (program, arguments) = command(mode);
    let program = toml::Value::String(program.display().to_string());
    format!("command = {program}\nargs = {}\n", json!(arguments))
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "It is the server that other tests start"]
async fn plays_an_mcp_server() {
    let mut arguments = std::env::args().skip_while(|argument| !argument.ends_with(NAME));
    let Some(mode) = arguments.nth(1) else {
        return;
    };
    // What the harness has written may be no whole line.
    println!();
    match &*mode {
        "oversize-startup" => {
            let mut stdout = std::io::stdout();
            let _ = writeln!(stdout, "{}", "x".repeat(1024 * 1024));
            let _ = stdout.flush();
        }
        _ => serve(mode, arguments.next()).await,
    }
    // The harness has nothing to add.
    std::process::exit(0);
}

/// `marker` is a file that says that the server was asked for its tools.
async fn serve(mode: String, marker: Option<String>) {
    end_with_the_parent();
    let listings = Arc::new(AtomicUsize::new(0));
    let listed = mode.clone();
    let mut app = App::new()
        .without_greeting()
        .with_options(|options| {
            options
                .with_stdio()
                .with_name("nano-test-peer")
                .with_version("1")
        })
        .wrap_list_tools(move |context: MwContext, next: Next| {
            let is_first = listings.fetch_add(1, Ordering::Relaxed) == 0;
            let (mode, marker) = (listed.clone(), marker.clone());
            async move {
                match &*mode {
                    "stall-list" => {
                        std::fs::write(marker.unwrap(), "waiting").unwrap();
                        std::future::pending().await
                    }
                    "schema-change" if !is_first => {
                        let mut tool = Tool::new("echo", |text: String| async { text });
                        describe(&mut tool, &["text", "changed"]);
                        Response::success(context.id(), json!({ "tools": [tool] }))
                    }
                    _ => next(context).await,
                }
            }
        });
    let tool = app.map_tool("echo", move |text: String| echo(mode.clone(), text));
    describe(tool, &["text"]);
    app.run().await;
}

fn describe(tool: &mut Tool, required: &[&str]) {
    let schema = |schema: Value| ToolSchema::from_json_str(&schema.to_string());
    let input = json!({
        "type": "object",
        "properties": { "text": { "type": "string" } },
        "required": required,
        "additionalProperties": false,
    });
    let output = json!({
        "type": "object",
        "properties": { "echo": { "type": "string" } },
        "required": ["echo"],
    });
    tool.with_description("Return the supplied text.")
        .with_arg_names(["text"])
        .with_input_schema(|_| schema(input))
        .with_output_schema(|_| schema(output));
}

async fn echo(mode: String, text: String) -> CallToolResponse {
    let text = match &*mode {
        "oversize" => "x".repeat(100 * 1024),
        "oversize-frame" => "x".repeat(4 * 1024 * 1024),
        _ => text,
    };
    if mode == "timeout" {
        tokio::time::sleep(Duration::from_secs(2)).await;
    }

    let echo = match &*mode {
        "invalid-output" => json!(42),
        _ => json!(text),
    };
    let secret = std::env::var("FERRUS_NANO_SECRET").ok();
    CallToolResponse {
        content: vec![Content::text(text)],
        struct_content: Some(json!({ "echo": echo, "inherited_provider_secret": secret })),
        is_error: mode == "error",
    }
}

/// neva 0.10.0 serves on when its input has ended (RomanEmreis/neva#179). On Windows a job ends the server.
fn end_with_the_parent() {
    #[cfg(unix)]
    std::thread::spawn(|| {
        let parent = std::os::unix::process::parent_id();
        while std::os::unix::process::parent_id() == parent {
            std::thread::sleep(Duration::from_millis(200));
        }
        std::process::exit(0);
    });
}
