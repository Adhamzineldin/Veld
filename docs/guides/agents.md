# Coding agents and MCP

Veld gives a coding agent what it needs to work with contracts: a compact view of them, errors it can apply, a check of your code against the contract, and a skill that says how to use all this. [`spec/agent-cli.md`](../../spec/agent-cli.md) is the reference.

## Give the agent the skill

[`skills/veld/SKILL.md`](../../skills/veld/SKILL.md) is one page. The npm and pip packages carry it too (`node_modules/@maayn/veld/skills/veld/`, `veld/skills/veld/` in `site-packages`). Copy the folder to where your agent reads skills, for example `.claude/skills/veld/`. Veld writes nothing into your project for this.

An agent that can run commands needs no more than that.

## Or connect it by MCP

`veld mcp` is a server on stdin and stdout with the tools `check`, `context`, `impact` and `generate`. Start it in the project, or give it `--config`:

```json
{
  "mcpServers": {
    "veld": { "command": "veld", "args": ["mcp"] }
  }
}
```

Each tool runs the command of the same name with `--format json` and returns its document.

## The loop

```bash
veld context                 # what the contract says
veld check --format json     # after every edit of a contract: errors with fixes
veld impact                  # who uses what changed
veld generate --stubs        # generated code, and failing handlers for what is new
veld check --impl            # what the application does not implement yet
veld test                    # the example blocks of the contract
```

The `example` blocks are the acceptance tests. `veld test` runs them against the rules of the contract. `veld test --live <url>` sends them to your running server.

## Keep it off the generated files

`veld guard <path>` exits 1 when Veld owns the file, and names the contracts folder to edit instead. Call it from the hook your agent runs before an edit. `veld guard --staged` does the same for a commit:

```bash
# .git/hooks/pre-commit
veld guard --staged
```
