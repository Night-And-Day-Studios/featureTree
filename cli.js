#!/usr/bin/env node
const { spawnSync } = require("node:child_process");
const path = require("node:path");

const tsx = require.resolve("tsx/cli");
const script = path.join(__dirname, "src/", "init.ts");
const r = spawnSync(process.execPath, [tsx, script, ...process.argv.slice(2)], { stdio: "inherit" });
process.exit(r.status ?? 1);