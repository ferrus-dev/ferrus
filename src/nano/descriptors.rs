//! Shared native instruction and context tool schemas.

use super::{context_request as context, tools::ToolDescriptor};
use serde_json::json;

pub(super) const MANAGED_NAMES: &[&str] = &["check", "submit", "consult", "ask_human"];

pub(super) fn descriptor(name: &str) -> ToolDescriptor {
    let schema = if name == "load_instructions" {
        json!({"type":"object","properties":{
            "paths":{"type":"array","maxItems":16,"items":{"type":"string","maxLength":256}},
            "skills":{"type":"array","maxItems":8,"items":{"type":"string","maxLength":64}}
        },"additionalProperties":false})
    } else if name == "repository_fallback" {
        // The properties of both operations, once. The tool checks which of them go together.
        json!({"type":"object","properties":{
            "operation":{"type":"string","enum":["read","search"]},
            "reason":{"type":"string","enum":["missing","disabled","stale","ambiguous","unsupported"]},
            "input":{"type":"object","description":"To read: path, and optionally start_line, max_lines, max_bytes. To search: query, and optionally paths, max_results.","properties":{
                "path":{"type":"string"},"start_line":{"type":"integer","minimum":1},"max_lines":{"type":"integer","minimum":1},"max_bytes":{"type":"integer","minimum":1},
                "query":{"type":"string"},"paths":{"type":"array","items":{"type":"string"}},"max_results":{"type":"integer","minimum":1}
            },"additionalProperties":false}
        },"required":["operation","reason","input"],"additionalProperties":false})
    } else {
        let mut properties = serde_json::Map::new();
        properties.insert(
            "domain".into(),
            json!({"type":"string","enum":["repository","memory","all"]}),
        );
        properties.insert(
            "query".into(),
            json!({"type":"string","minLength":1,"maxLength":512}),
        );
        properties.insert(
            "paths".into(),
            json!({"type":"array","maxItems":32,"items":{"type":"string","maxLength":512}}),
        );
        properties.insert(
            "kinds".into(),
            json!({"type":"array","maxItems":32,"items":{"type":"string","maxLength":512}}),
        );
        properties.insert("seeds".into(), json!({"type":"array","maxItems":32,"items":{"type":"object","properties":{"type":{"type":"string","enum":["node","symbol","path","memory_entity","milestone","task","run"]},"value":{"type":"string","minLength":1,"maxLength":512}},"required":["type","value"],"additionalProperties":false}}));
        properties.insert(
            "cursor".into(),
            json!({"type":"string","minLength":1,"maxLength":16384}),
        );
        properties.insert("max_results".into(), json!({"type":"integer","minimum":1}));
        properties.insert("max_bytes".into(), json!({"type":"integer","minimum":1}));
        properties.insert("max_depth".into(), json!({"type":"integer","minimum":1}));
        properties.insert(
            "max_duration_ms".into(),
            json!({"type":"integer","minimum":1}),
        );
        properties.insert(
            "max_diagnostics".into(),
            json!({"type":"integer","minimum":1}),
        );
        properties.insert(
            "max_snippet_bytes".into(),
            json!({"type":"integer","minimum":1}),
        );
        properties.insert("include_snippets".into(), json!({"type":"boolean"}));
        properties.insert("include_unresolved".into(), json!({"type":"boolean"}));
        properties.insert("include_stale".into(), json!({"type":"boolean"}));
        properties.insert(
            "direction".into(),
            json!({"type":"string","enum":["incoming","outgoing","both"]}),
        );

        let mut required = vec![];
        if name.starts_with("project_context") {
            required.push("domain");
        } else {
            properties.remove("domain");
        }

        if name.ends_with("search") {
            required.push("query");
        }

        if name.ends_with("context") {
            required.push("seeds");
        }

        properties.retain(|key, _| context::fields(name).contains(&key.as_str()));
        json!({"type":"object", "properties":properties, "required":required, "additionalProperties":false})
    };

    ToolDescriptor { name: name.into(), input_schema: schema, description: match name {
        "load_instructions" => "Reload scoped AGENTS.md guidance and explicit skills. Root AGENTS.md is automatic; task and rejection instructions are also loaded for managed sessions. Do not put .ferrus paths in paths. Paths select workspace file scopes, e.g. {\"paths\":[\"src/main.rs\"],\"skills\":[\"ferrus-executor\"]}. Skills are explicit names under .agents/skills. A skill with a next_line is cut there: read on from that line with read_file. Supporting documents cannot override runtime policy.",
        "repository_fallback" => "Read or search the bound workspace when graph coverage is missing, disabled, stale, ambiguous, or unsupported. Label the requested reason; returned bytes are current workspace evidence, not graph facts. Routing failures remain errors.",
        "repository_graph_status" => "Read repository graph availability, snapshot, freshness and coverage diagnostics. Direct sessions use canonical context; managed sessions include the bound task baseline/overlay. Never builds an index.",
        "repository_search" => "Search the bound repository snapshot under result/time/byte caps. Missing relationships are unknown. Use repository_fallback for incomplete coverage.",
        "repository_context" => "Retrieve bounded structural context. Optional source snippets are hash-verified against the snapshot. Never changes task/review prompts.",
        "project_memory_status" => "Read independent project memory revision, freshness, source policy and availability. Never authors or indexes memory.",
        "project_context_search" => "Search an explicit repository, memory, or all domain through native local adapters. Each domain retains independent revision and freshness.",
        _ => "Retrieve bounded context in an explicit domain. Cross-domain links must belong to the exact memory revision/repository snapshot pair; optional snippets require verified content.",
    }.into() }
}
