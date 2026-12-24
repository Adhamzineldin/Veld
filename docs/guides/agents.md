# AI agents and MCP

Two things: an agent that **writes code** with Veld, and an agent that **uses the API** you built with it.

# An agent that works on your contracts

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

The `example` blocks are the acceptance tests. `veld test` runs them against the rules of the contract. `veld test --live <url>` sends them to your handlers, through a server that mounts the generated test handler ([testing guide](testing.md)). The loaders, the auth hook and what you store are not part of it.

## Keep it off the generated files

`veld guard <path>` exits 1 when Veld owns the file, and names the contracts folder to edit instead. Call it from the hook your agent runs before an edit. `veld guard --staged` does the same for a commit:

```bash
# .git/hooks/pre-commit
veld guard --staged
```

# An agent that uses your API

Your endpoints can be the tools of an AI agent. [`spec/mcp.md`](../../spec/mcp.md) is the reference.

```bash
veld export mcp -o tools.json      # names, arguments, rules and errors in words
```

To run them, ask the TypeScript client for a server:

```toml
[client.options]
mcp = true
```

```ts
// mcp.ts: started by the agent host, with the token of the user it works for
import { BookingsClient, serveMcp } from '@veld/web';

const bookings = new BookingsClient({ baseUrl, auth: { bearer: () => process.env.BOOKINGS_TOKEN! } });
serveMcp({ bookings }, { name: 'bookings' });
```

```json
{
  "mcpServers": {
    "bookings": { "command": "npx", "args": ["tsx", "mcp.ts"], "env": { "BOOKINGS_TOKEN": "…" } }
  }
}
```

The agent reads the rules before it calls ("the party must fit the room, otherwise RoomFull"), and when it breaks one it gets the same typed error as your app and can correct itself. Your server checks everything again, whoever calls.

- **One server is one user.** Never give a server for several users a shared token.
- **Everything but a `get` is marked destructive**, so a careful host asks the user first. That is a hint, not a protection.
- **`@agent(hidden)`** on an endpoint or a service keeps it out of the list. It forbids nothing: use a policy for that.
- Streams and WebSockets are not offered.

[`examples/bookings`](../../examples/bookings) has one: `npm run mcp` in `web/`, and `web/test/agent.ts` drives it. [`demo/`](../../examples/bookings/demo/README.md) shows both kinds of agent on it, to present.
