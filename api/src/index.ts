/**
 * Merk API service.
 *
 * Env:
 *   DATABASE_URL   Postgres written by merk-indexer (read-only access is enough)
 *   PORT           default 8080
 */
import { createServer } from "node:http";

import { createHandler } from "./server.js";
import { Store } from "./store.js";

const url = process.env.DATABASE_URL;
if (!url) {
  console.error("DATABASE_URL is required");
  process.exit(1);
}

const store = Store.connect(url);
const port = Number(process.env.PORT ?? 8080);
const server = createServer(createHandler(store));

server.listen(port, () => console.log(`merk api listening on :${port}`));

for (const sig of ["SIGINT", "SIGTERM"] as const) {
  process.on(sig, () => {
    server.close();
    void store.close().then(() => process.exit(0));
  });
}
