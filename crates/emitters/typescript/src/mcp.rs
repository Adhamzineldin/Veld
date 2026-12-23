//! `mcp.ts`: the endpoints of the target as a server of the Model Context Protocol
//! (`spec/mcp.md` section 5).
//!
//! Enabled by the target option `mcp = true`. The definitions of the tools are those of `veld
//! export mcp` (`veld_codegen::mcp`); this file adds how each one is called through the generated
//! client. `runtime/mcp.ts` holds the protocol.

use veld_codegen::mcp::{self, IDEMPOTENCY_KEY, IF_MATCH, Tool};
use veld_codegen::{CodeWriter, FileSet, GenDiagnostic};
use veld_ir::Constraints;

use crate::client::RequestNames;
use crate::clients;
use crate::tree::{FileCtx, Tree};
use crate::util::{add_file, method_key, prop_key, ts_str};
use crate::validate::schema_expr;

/// The embedded `runtime/mcp.ts`.
pub const SOURCE: &str = include_str!("../runtime/mcp.ts");

/// Module path of the generated file, without extension.
pub const MODULE: &str = "mcp";

/// Module path of the protocol, without extension.
const RUNTIME: &str = "runtime/mcp";

/// Writes `mcp.ts` and `runtime/mcp.ts` and returns the module path of the first. `package` is the
/// name the server gives itself.
pub fn emit(
    files: &mut FileSet,
    tree: &Tree<'_>,
    package: &str,
) -> Result<String, Vec<GenDiagnostic>> {
    let mut fc = FileCtx::new(tree, MODULE);
    let mut w = CodeWriter::new();
    let entries = clients::entries(tree);
    for name in ["McpInfo", "McpServer", "McpStdio", "McpTool", "McpEntry"] {
        fc.import(RUNTIME, name, false);
    }
    fc.import(RUNTIME, "serve", true);
    fc.import(RUNTIME, "server", true);
    w.line("/** The clients the tools call. They hold the address and the token, so a server acts as the user of its clients. */");
    w.open_with("export interface McpClients", " {");
    for e in &entries {
        fc.import(&e.module, &e.class, false);
        w.line(format!("readonly {}: {};", prop_key(&e.key), e.class));
    }
    w.close();
    w.blank();
    let names = RequestNames::new(tree.ir, &tree.services);
    w.open_with("const entries: readonly McpEntry<McpClients>[] =", " [");
    for tool in mcp::tools(tree.ir, &tree.services) {
        if let Some(e) = entries.iter().find(|e| e.service == tool.service) {
            entry(&mut w, &mut fc, &tool, &e.key, &names)?;
        }
    }
    w.close_with("];");
    w.blank();
    w.line("/** The tools as `tools/list` answers them. */");
    w.line("export const mcpTools: readonly McpTool[] = entries.map((e) => e.tool);");
    w.blank();
    w.line("/** A server for a transport of your own: give it the clients of the user whose messages it handles. */");
    w.open_with(
        "export function mcpServer(clients: McpClients, info: McpInfo = {}): McpServer",
        " {",
    );
    w.line(format!(
        "return server(entries, clients, {{ name: info.name ?? {}, version: info.version ?? '0.0.0' }});",
        ts_str(package)
    ));
    w.close();
    w.blank();
    w.line("/** Serves over standard input and output until the input ends. Write logs to standard error. */");
    w.open_with("export function serveMcp(clients: McpClients, info: McpInfo = {}, io?: McpStdio): Promise<void>", " {");
    w.line("return serve(mcpServer(clients, info), io);");
    w.close();
    add_file(files, &format!("{MODULE}.ts"), fc.finish(&w.finish()))?;
    add_file(files, &format!("{RUNTIME}.ts"), SOURCE.to_string())?;
    Ok(MODULE.to_string())
}

fn entry(
    w: &mut CodeWriter,
    fc: &mut FileCtx<'_, '_>,
    tool: &Tool<'_>,
    key: &str,
    names: &RequestNames,
) -> Result<(), Vec<GenDiagnostic>> {
    let ep = tool.endpoint;
    let module = fc
        .tree
        .client_module(fc.tree.ir.service(tool.service).package);
    let request = names.get(tool.service, &ep.name);
    fc.import(&module, &request, false);
    let json = serde_json::to_string_pretty(&tool.definition)
        .map_err(|e| vec![GenDiagnostic::new("E0899", e.to_string())])?;
    w.open_with("", "{");
    let mut lines = json.lines();
    w.line(format!("tool: {}", lines.next().unwrap_or("{}")));
    let rest: Vec<&str> = lines.collect();
    for (i, line) in rest.iter().enumerate() {
        let comma = if i + 1 == rest.len() { "," } else { "" };
        w.line(format!("{line}{comma}"));
    }
    w.open_with("args:", " {");
    for p in &ep.params {
        let schema = schema_expr(fc, &p.ty, &p.constraints);
        w.line(format!("{}: {schema},", prop_key(&p.name)));
    }
    if ep.rules.version.is_some() {
        w.line(format!("{IF_MATCH}: null,"));
    }
    if ep.idempotency.is_some() {
        w.line(format!("{IDEMPOTENCY_KEY}: null,"));
    }
    w.close_with("},");
    let result = match &ep.success.ty {
        Some(t) => schema_expr(fc, t, &Constraints::default()),
        None => "null".to_string(),
    };
    w.line(format!("result: {result},"));
    w.line(format!(
        "run: (clients, request: {request}) => clients.{}.{}(request),",
        method_key(key),
        method_key(&ep.name)
    ));
    w.close_with("},");
    Ok(())
}
