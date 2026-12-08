//! The tools an outside app gets: the built-in agent's own (`actions::tools()`), minus what only
//! makes sense in the browser's own UI or reaches past the pages (spaces, the window, the
//! user's files, hand-offs), plus `run_task`. Names, descriptions and schemas come from the same
//! table as the agent's, so they never drift.

use serde_json::{Value, json};

use crate::actions;

/// The built-in actions an app may call. Not `activate_tab` (an app shouldn't move the user's
/// view), nothing about spaces, the sidebar, the window or the archive, not the files tools
/// (they reach the user's folders) and not `ask_user_to`.
pub const EXPOSED: &[&str] = &[
    "get_browser_state",
    "open_tab",
    "close_tab",
    "navigate",
    "read_page",
    "find",
    "read_list",
    "act",
    "click",
    "type_text",
    "press_key",
    "scroll",
    "select_option",
    "screenshot",
    "wait_for",
    "search_history",
    "search_bookmarks",
];

/// Hands a whole task to the built-in agent (as `browser --task` does).
pub const RUN_TASK: &str = "run_task";

/// What `run_task` says about itself.
const RUN_TASK_DOC: &str = "Hand a whole task to the browser's own agent, which works in the user's signed-in browser and asks the user before anything risky. Returns JSON: task, outcome (done, partial, stopped, needs_attention or failed), answer, steps, error. It runs on the provider the user chose for the browser's agent.";

pub fn exposed(name: &str) -> bool {
    name == RUN_TASK || EXPOSED.contains(&name)
}

/// The tools for MCP's `tools/list`.
pub fn list() -> Vec<Value> {
    let mut out: Vec<Value> = EXPOSED
        .iter()
        .filter_map(|name| actions::find(name))
        .map(|a| {
            json!({
                "name": a.name,
                "title": a.label,
                "description": a.doc,
                "inputSchema": actions::input_schema(a),
                "annotations": {
                    "readOnlyHint": a.risk == actions::Risk::Read,
                    "destructiveHint": false,
                    "openWorldHint": true,
                },
            })
        })
        .collect();
    out.push(json!({
        "name": RUN_TASK,
        "title": "Run a task in the browser",
        "description": RUN_TASK_DOC,
        "inputSchema": {
            "type": "object",
            "properties": { "prompt": { "type": "string", "description": "What to do, in plain words, as you'd ask a person." } },
            "required": ["prompt"],
            "additionalProperties": false,
        },
        "annotations": { "readOnlyHint": false, "destructiveHint": false, "openWorldHint": true },
    }));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_exposed_tool_is_one_of_the_agents_own() {
        for name in EXPOSED {
            let a = actions::find(name).unwrap_or_else(|| panic!("{name} isn't an action"));
            assert!(a.tool, "{name} is offered to the agent");
        }
    }

    #[test]
    fn what_only_the_browser_ui_needs_is_never_exposed() {
        for name in [
            "activate_tab",
            "delete_space",
            "new_space",
            "switch_space",
            "split_with",
            "toggle_sidebar",
            "toggle_fullscreen",
            "toggle_agent",
            "clear_today",
            "reopen_closed_tab",
            "move_tab_to_space",
            "save_file",
            "read_file",
            "list_files",
            "upload_file",
            "wait_for_download",
            "ask_user_to",
            "no_such_tool",
            "",
        ] {
            assert!(!exposed(name), "{name}");
        }
        assert!(exposed("read_page") && exposed(RUN_TASK));
    }

    #[test]
    fn the_list_comes_from_the_action_table_with_every_parameter() {
        let tools = list();
        let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(names.len(), EXPOSED.len() + 1);
        assert!(names.contains(&RUN_TASK));
        for t in &tools {
            let name = t["name"].as_str().unwrap();
            assert!(exposed(name), "{name}");
            assert_eq!(t["inputSchema"]["type"], "object", "{name}");
            assert!(t["description"].as_str().is_some_and(|d| !d.is_empty()), "{name}");
            if let Some(a) = actions::find(name) {
                assert_eq!(t["description"], a.doc);
                let props = t["inputSchema"]["properties"].as_object().unwrap();
                assert_eq!(props.len(), a.params.len(), "{name}: every parameter listed");
                let read_only = t["annotations"]["readOnlyHint"].as_bool().unwrap();
                assert_eq!(read_only, a.risk == actions::Risk::Read, "{name}");
            }
        }
        let run = tools.iter().find(|t| t["name"] == RUN_TASK).unwrap();
        assert_eq!(run["inputSchema"]["required"], json!(["prompt"]));
    }
}
