# The agent demo

Two agents and one contract, in about ten minutes. It is the same every time.

```bash
cargo build -p veld --release                      # once, from the root of the repository
node examples/bookings/demo/agent-demo.mjs --pause
```

`--pause` waits for Enter before each step, so that you can talk. Without it the demo runs through in about half a minute, prints `demo ok` and exits with 0; any answer that is not the expected one ends it with 1.

It needs Node 20 or newer, git, and the network for the first run only (`npm ci`). **Run it once before the meeting, on the same computer.** It works on a copy in `target/agent-demo`, made new each time: the repository does not change.

**The agents are scripted, and you should say so.** No AI model decides anything here, so there is no key and nothing to go wrong on stage. The two MCP servers, the bookings server and every answer are real.

## What it shows

| Step | What to say |
|---|---|
| **Act 1.** The agent connects as Ann and lists the tools | Nobody wrote these tools. The rules in the description are the rules of the contract |
| Three people in the double room: `RoomFull {"capacity":2}` | The refusal is data. The agent reads the capacity and takes another room |
| It pays twice: `InvalidTransition` | The state machine is in the contract. The server has no code for this |
| Eve is suspended: `Forbidden` | An agent has the rights of its user, no more |
| **Act 2.** Another agent reads the contract through `veld mcp` | One compact answer instead of the whole code |
| It writes an endpoint with a mistake: `E0205`, with a fix | The fix is exact: which bytes, and what replaces them |
| `impact` | Before the change is final: does it break anybody, and which files change |
| `generate`, then `check --impl`: `E1401` | The only thing left is the business logic, and the agent is told where |
| **Epilogue.** The server starts again and Ann's agent calls `changeGuests` | A new endpoint is a new tool, with its rules |

## The same with a real agent

For a question such as "does it work with a real model?". The result differs from run to run, so try it before and keep the script as the way back.

1. Start the server: `cd examples/bookings/server && npm ci && npm start`, and `npm ci` in `examples/bookings/web`.
2. Give the agent host both servers, with absolute paths. Claude Code reads them from `.mcp.json` in the folder where it starts:

   ```json
   {
     "mcpServers": {
       "bookings": {
         "command": "npm",
         "args": ["--silent", "--prefix", "/path/to/examples/bookings/web", "run", "mcp"],
         "env": { "VELD_BOOKINGS_URL": "http://127.0.0.1:3000", "VELD_BOOKINGS_TOKEN": "token-ann" }
       },
       "veld": { "command": "veld", "args": ["mcp", "--config", "/path/to/examples/bookings/veld.toml"] }
     }
   }
   ```

3. Ask: "Book the double room for three people from 10 to 12 June 2031." It should read `RoomFull` and offer the family suite.
4. Ask: "Guests must be able to change the size of their party. Change the contract with the veld tools and write the handler." This changes the files of the example, so use a copy or `git restore examples/bookings` afterwards.
