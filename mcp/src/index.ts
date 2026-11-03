#!/usr/bin/env node
/**
 * Merk MCP server (stdio).
 *
 * Tools:
 *   get_record   - a wallet's published performance record
 *   prove_claim  - a self-contained bundle proving a claim about a wallet
 *   verify_claim - check a bundle independently (leaf, Merkle path, root, claim)
 *
 * Env:
 *   MERK_API_URL              REST API base (default https://api.merk.sh)
 *   MERK_RPC_URL              optional; with MERK_COMMITMENT_ADDRESS, roots are
 *   MERK_COMMITMENT_ADDRESS   read from chain instead of trusted from the bundle
 */
import { McpServer } from "@modelcontextprotocol/sdk/server/mcp.js";
import { StdioServerTransport } from "@modelcontextprotocol/sdk/server/stdio.js";

import { MerkApi } from "./api.js";
import { registerTools } from "./tools.js";

const server = new McpServer({ name: "merk", version: "0.0.1" });

registerTools(server, {
  records: new MerkApi(process.env.MERK_API_URL ?? "https://api.merk.sh"),
  rpcUrl: process.env.MERK_RPC_URL,
  commitment: process.env.MERK_COMMITMENT_ADDRESS,
});

await server.connect(new StdioServerTransport());
