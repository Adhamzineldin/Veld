// The bookings API as tools for an AI agent: a Model Context Protocol server on stdin and stdout.
// The agent acts as the user whose token it is given, and meets the same rules as the web app.
// Usage: VELD_BOOKINGS_URL=http://127.0.0.1:3000 VELD_BOOKINGS_TOKEN=token-ann npm run mcp
import { BookingsClient, serveMcp } from '@veld/web';

const baseUrl = process.env.VELD_BOOKINGS_URL;
if (!baseUrl) throw new Error('set VELD_BOOKINGS_URL to the running server');
const token = process.env.VELD_BOOKINGS_TOKEN;

const bookings = new BookingsClient({ baseUrl, ...(token ? { auth: { bearer: () => token } } : {}) });
serveMcp({ bookings }, { name: 'bookings' }).catch((e) => {
  console.error(e);
  process.exit(1);
});
