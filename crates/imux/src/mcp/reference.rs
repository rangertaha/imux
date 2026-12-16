//! The book's MCP tools page (`docs/reference/mcp-tools.md`), made from
//! [`super::tools`] by a test: it fails while the page is out of date,
//! and writes it with `BLESS=1` (`BLESS=1 cargo test -p imux mcp_tools_page`).

use std::fmt::Write as _;

use serde_json::Value;

/// Which part of the page a tool goes in, by its name.
fn part(name: &str) -> usize {
    if name.starts_with("mesh_") {
        1
    } else if name.contains("agent") {
        2
    } else if name.starts_with("perf_") {
        3
    } else {
        0
    }
}

/// A table cell: `|` kept out of the table, lines joined.
fn cell(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace('|', "\\|")
}

/// The page.
pub(super) fn page() -> String {
    let mut out = String::from(
        "# MCP tools\n\n\
         Every tool `imux mcp` gives an agent, with its parameters (`name` is\n\
         required, `name?` may be left out). How to connect an agent, and\n\
         what each part is for, is in [MCP](../mcp.md).\n\n\
         <!-- Made from the code (mcp.rs, tools()): BLESS=1 cargo test -p imux mcp_tools_page -->\n",
    );
    let parts = ["The session", "Across machines", "Agents", "Performance"];
    let tools = super::tools();
    for (at, title) in parts.iter().enumerate() {
        let _ = write!(
            out,
            "\n## {title}\n\n| tool | does | parameters |\n|---|---|---|\n"
        );
        for tool in tools
            .iter()
            .filter(|tool| part(tool["name"].as_str().unwrap_or_default()) == at)
        {
            let required: Vec<&str> = tool["inputSchema"]["required"]
                .as_array()
                .map(|names| names.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            let params: Vec<String> = tool["inputSchema"]["properties"]
                .as_object()
                .map(|props| {
                    props
                        .keys()
                        .map(|name| {
                            if required.contains(&name.as_str()) {
                                format!("`{name}`")
                            } else {
                                format!("`{name}?`")
                            }
                        })
                        .collect()
                })
                .unwrap_or_default();
            let _ = writeln!(
                out,
                "| `{}` | {} | {} |",
                tool["name"].as_str().unwrap_or_default(),
                cell(tool["description"].as_str().unwrap_or_default()),
                params.join(", ")
            );
        }
    }
    out.push_str("\n**Next:** [MCP](../mcp.md), or the [commands](commands.md).\n");
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn mcp_tools_page_is_the_code_s() {
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../docs/reference/mcp-tools.md");
        let made = super::page();
        if std::env::var_os("BLESS").is_some() {
            std::fs::write(&path, &made).unwrap_or_else(|err| panic!("{}: {err}", path.display()));
            return;
        }
        let held = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(
            held == made,
            "docs/reference/mcp-tools.md is out of date: BLESS=1 cargo test -p imux mcp_tools_page"
        );
    }
}
