#!/usr/bin/env node
/**
 * Rojo + Wally project initializer & tree syncer.
 *
 * Usage (Node 22.6+):  node --experimental-strip-types init.ts [name] [flags]
 * Or anywhere:         npx tsx init.ts [name] [flags]
 *
 * Flags:
 *   --scope <scope>   Wally scope (default: your OS username)
 *   --sync            Only regenerate default.project.json (+ sourcemap) from src/
 *   --watch           Like --sync, then keep regenerating on added/removed/renamed files
 *   --force           Overwrite scaffold files that already exist
 *   --skip-install    Don't run `rokit`, `wally install`, or `rojo sourcemap`
 *   -h, --help        Show this help message
 */
import { spawn } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { parseArgs } from "node:util";

// =============================================================================
// CLI & Configuration
// =============================================================================

const { values: flags, positionals } = parseArgs({
	allowPositionals: true,
	options: {
		scope: { type: "string" },
		sync: { type: "boolean", default: false },
		watch: { type: "boolean", default: false },
		force: { type: "boolean", default: false },
		"skip-install": { type: "boolean", default: false },
		help: { type: "boolean", short: "h", default: false },
	},
});

if (flags.help) {
	console.log(`Usage: init.ts [project-name] [options]

Options:
  --scope <scope>   Wally package scope (default: OS username)
  --sync            Regenerate default.project.json and sourcemap.json only
  --watch           Watch src/ and Packages/ and auto-regenerate on file changes
  --force           Overwrite existing scaffold files
  --skip-install    Skip Rokit, Wally, and Rojo sourcemap steps
  -h, --help        Show this help message`);
	process.exit(0);
}

const ROOT = process.cwd();
const SRC = path.join(ROOT, "src");
const LUAU_EXT = ".luau";
const DEBOUNCE_MS = 200;

const PROJECT_NAME = positionals[0] ?? path.basename(ROOT);
const WALLY_SCOPE = toSlug(flags.scope ?? safeUsername()) || "scope";
const SYNC_ONLY = flags.sync || flags.watch;

const ROKIT_TOOLS = ["rojo-rbx/rojo", "UpliftGames/wally"] as const;
const GENERIC_NAMES = new Set(["server", "client", "utils", "types"]);
const GITIGNORE_ENTRIES = [
	"Packages/",
	"ServerPackages/",
	"sourcemap.json",
	"*.rbxl",
	"*.rbxlx",
	"*.rbxl.lock",
	"*.rbxlx.lock",
];

function safeUsername(): string {
	try {
		return os.userInfo().username;
	} catch {
		return process.env.USER ?? process.env.USERNAME ?? "scope";
	}
}

function toSlug(text: string): string {
	return text
		.toLowerCase()
		.replace(/[^a-z0-9_-]+/g, "-")
		.replace(/^-+|-+$/g, "");
}

function toPascalCase(text: string): string {
	if (text.toLowerCase() === "ui") return "UI";
	return text.charAt(0).toUpperCase() + text.slice(1);
}

function errorMessage(error: unknown): string {
	return error instanceof Error ? error.message : String(error);
}

// =============================================================================
// Terminal Output
// =============================================================================

const isTTY = Boolean(process.stdout.isTTY);
const colorEnabled = isTTY && !process.env.NO_COLOR;

const paint = (code: number) => (text: string) =>
	colorEnabled ? `\x1b[${code}m${text}\x1b[0m` : text;

const bold = paint(1);
const dim = paint(2);
const red = paint(31);
const green = paint(32);
const yellow = paint(33);
const cyan = paint(36);

const SPINNER_FRAMES = Array.from("⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏");

type StepStatus = "ok" | "skip" | "fail";

interface StepResult {
	status: StepStatus;
	note?: string;
	detail?: string[];
}

const STATUS_ICON: Record<StepStatus, string> = {
	ok: green("✔"),
	skip: dim("○"),
	fail: red("✖"),
};

const OK: StepResult = { status: "ok" };
const skipped = (note: string): StepResult => ({ status: "skip", note });

function formatDuration(ms: number): string {
	return ms < 1000 ? `${Math.round(ms)}ms` : `${(ms / 1000).toFixed(1)}s`;
}

function startSpinner(label: string): () => void {
	if (!isTTY) return () => {};

	let frame = 0;
	const timer = setInterval(() => {
		const symbol = SPINNER_FRAMES[frame++ % SPINNER_FRAMES.length]!;
		process.stdout.write(`\r${cyan(symbol)} ${label}`);
	}, 80);

	return () => {
		clearInterval(timer);
		process.stdout.write("\r\x1b[K");
	};
}

let failureCount = 0;

async function step(
	label: string,
	task: () => Promise<StepResult> | StepResult,
	{ spinner = true } = {},
): Promise<StepResult> {
	const startedAt = performance.now();
	const stopSpinner = spinner ? startSpinner(label) : () => {};

	let result: StepResult;
	try {
		result = await task();
	} finally {
		stopSpinner();
	}

	if (result.status === "fail") failureCount++;

	const note = result.note ? ` ${dim(result.note)}` : "";
	const elapsed = dim(formatDuration(performance.now() - startedAt));
	console.log(`${STATUS_ICON[result.status]} ${label}${note} ${elapsed}`);

	for (const line of result.detail ?? []) {
		console.log(`  ${dim(line)}`);
	}
	return result;
}

// =============================================================================
// Shell Commands
// =============================================================================

interface CommandOutput {
	exitCode: number;
	output: string;
}

function runCommand(command: string, { inherit = false } = {}): Promise<CommandOutput> {
	return new Promise((resolve) => {
		const child = spawn(command, {
			shell: true,
			cwd: ROOT,
			stdio: inherit ? "inherit" : ["ignore", "pipe", "pipe"],
		});

		let output = "";
		child.stdout?.on("data", (chunk) => (output += chunk));
		child.stderr?.on("data", (chunk) => (output += chunk));
		child.on("error", (error) => resolve({ exitCode: 1, output: String(error) }));
		child.on("close", (code) => resolve({ exitCode: code ?? 1, output }));
	});
}

function toStepResult({ exitCode, output }: CommandOutput): StepResult {
	if (exitCode === 0) return OK;
	const lastLines = output.trim().split(/\r?\n/).filter(Boolean).slice(-6);
	return { status: "fail", detail: lastLines };
}

const toolChecks = new Map<string, Promise<boolean>>();

function isToolAvailable(tool: string): Promise<boolean> {
	let check = toolChecks.get(tool);
	if (!check) {
		check = runCommand(`${tool} --version`).then(({ exitCode }) => exitCode === 0);
		toolChecks.set(tool, check);
	}
	return check;
}

// =============================================================================
// File Helpers
// =============================================================================

function readFile(relativePath: string): string | undefined {
	const fullPath = path.join(ROOT, relativePath);
	return fs.existsSync(fullPath) ? fs.readFileSync(fullPath, "utf8") : undefined;
}

function writeFile(relativePath: string, content: string, overwrite = flags.force): boolean {
	const existing = readFile(relativePath);
	if (existing === content || (existing !== undefined && !overwrite)) {
		return false;
	}

	const fullPath = path.join(ROOT, relativePath);
	fs.mkdirSync(path.dirname(fullPath), { recursive: true });
	fs.writeFileSync(fullPath, content);
	return true;
}

function appendUniqueLines(relativePath: string, lines: string[]): void {
	const existing = readFile(relativePath) ?? "";
	const present = new Set(existing.split(/\r?\n/).map((line) => line.trim()));
	const missing = lines.filter((line) => !present.has(line));
	if (missing.length === 0) return;

	const prefix = existing !== "" && !existing.endsWith("\n") ? "\n" : "";
	fs.appendFileSync(path.join(ROOT, relativePath), `${prefix}${missing.join("\n")}\n`);
}

// =============================================================================
// Scaffold
// =============================================================================

function getScaffoldTemplates(): Array<[filePath: string, content: string]> {
	const entryScript = (kind: string, message: string) =>
		`--!strict\n-- ${kind} entry point\nprint("[${PROJECT_NAME}] ${message}")\n`;

	return [
		["src/features/.gitkeep", ""],
		["src/core/.gitkeep", ""],
		["src/game/.gitkeep", ""],
		["src/startup/Server.server.luau", entryScript("Server", "server started")],
		["src/startup/Client.client.luau", entryScript("Client", "client started")],
		[
			"src/startup/MountUI.luau",
			`--!strict\n-- Mount your UI here (called from Client.client.luau)\nreturn function() end\n`,
		],
		["stylua.toml", `indent_type = "Tabs"\n`],
		["selene.toml", `std = "roblox"\n`],
		[
			"wally.toml",
			`[package]
name = "${WALLY_SCOPE}/${toSlug(PROJECT_NAME)}"
version = "1.0.0"
registry = "https://github.com/UpliftGames/wally-index"
realm = "shared"
private = true

[dependencies]

[server-dependencies]
`,
		],
	];
}

function scaffold(): StepResult {
	for (const dir of ["Packages", "ServerPackages"]) {
		fs.mkdirSync(path.join(ROOT, dir), { recursive: true });
	}

	const templates = getScaffoldTemplates();
	const created = templates
		.filter(([filePath, content]) => writeFile(filePath, content))
		.map(([filePath]) => filePath);

	const keptCount = templates.length - created.length;
	appendUniqueLines(".gitignore", GITIGNORE_ENTRIES);

	return {
		status: created.length > 0 ? "ok" : "skip",
		note: `${created.length} created${keptCount > 0 ? `, ${keptCount} kept` : ""}`,
		detail: created.filter((filePath) => !filePath.endsWith(".gitkeep")),
	};
}

// =============================================================================
// Rojo Project Tree Builder
// =============================================================================

type RojoNode = {
	$className?: string;
	$path?: string;
	[child: string]: RojoNode | string | boolean | undefined;
};

interface SourceFile {
	projectPath: string;
	directories: string[];
	folders: string[];
	instanceName: string;
	isInit: boolean;
	isServer: boolean;
}

const folderNode = (children: RojoNode = {}): RojoNode => ({
	$className: "Folder",
	...children,
});

function packagesNode(dir: string): RojoNode {
	const fullPath = path.join(ROOT, dir);
	const hasPackages =
		fs.existsSync(fullPath) && fs.readdirSync(fullPath).some((file) => file !== ".gitkeep");
	return hasPackages ? { $path: dir } : folderNode();
}

function parseSourceFile(relativePath: string): SourceFile {
	const segments = relativePath.split(path.sep);
	const fileName = segments.pop()!;

	const stem = fileName.slice(0, -LUAU_EXT.length);
	const isServer = stem.endsWith(".server");
	const baseName = stem.replace(/\.(server|client)$/, "");

	const folders = segments.map(toPascalCase);
	const parentFolder = folders.at(-1) ?? "";
	const isInit = baseName === "init";

	let instanceName = baseName;
	if (isInit) {
		instanceName = parentFolder;
	} else if (GENERIC_NAMES.has(baseName.toLowerCase())) {
		instanceName = parentFolder + toPascalCase(baseName);
	}

	return {
		projectPath: `src/${relativePath.split(path.sep).join("/")}`,
		directories: segments,
		folders,
		instanceName,
		isInit,
		isServer,
	};
}

function listSourceFiles(): SourceFile[] {
	if (!fs.existsSync(SRC)) return [];

	const entries = fs.readdirSync(SRC, { recursive: true }) as string[];

	return entries
		.filter((file) => file.endsWith(LUAU_EXT) && file.split(path.sep)[0] !== "startup")
		.map(parseSourceFile)
		.filter((file) => file.instanceName !== "")
		.sort(
			(a, b) =>
				Number(b.isInit) - Number(a.isInit) ||
				a.directories.length - b.directories.length ||
				a.projectPath.localeCompare(b.projectPath),
		);
}

function ensureFolderPath(root: RojoNode, names: string[]): RojoNode {
	let current = root;
	for (const name of names) {
		if (!current[name] || typeof current[name] !== "object") {
			current[name] = folderNode();
		}
		current = current[name] as RojoNode;
	}
	return current;
}

function mapSourceFiles(files: SourceFile[], shared: RojoNode, server: RojoNode): void {
	const claimedDirectories = new Set<string>();

	const isClaimed = (dirs: string[]) =>
		dirs.some((_, i) => claimedDirectories.has(dirs.slice(0, i + 1).join("/")));

	for (const file of files) {
		if (isClaimed(file.directories)) continue;

		const targetRoot = file.isServer ? server : shared;

		if (file.isInit) {
			const parent = ensureFolderPath(targetRoot, file.folders.slice(0, -1));
			parent[file.instanceName] = { $path: path.posix.dirname(file.projectPath) };
			claimedDirectories.add(file.directories.join("/"));
		} else {
			const parent = ensureFolderPath(targetRoot, file.folders);
			parent[file.instanceName] = { $path: file.projectPath };
		}
	}
}

function buildProjectTree(): Record<string, unknown> {
	const createBuckets = (): RojoNode => ({
		Features: folderNode(),
		Core: folderNode(),
		Game: folderNode(),
	});

	const shared = folderNode({
		...createBuckets(),
		Startup: folderNode({
			MountUI: { $path: "src/startup/MountUI.luau" },
			Client: { $path: "src/startup/Client.client.luau" },
		}),
	});

	const server = folderNode({
		...createBuckets(),
		Startup: folderNode({
			Server: { $path: "src/startup/Server.server.luau" },
		}),
	});

	mapSourceFiles(listSourceFiles(), shared, server);

	return {
		name: PROJECT_NAME,
		emitLegacyScripts: false,
		tree: {
			$className: "DataModel",
			ReplicatedStorage: {
				Source: shared,
				Packages: packagesNode("Packages"),
			},
			ServerScriptService: {
				Source: server,
				ServerPackages: packagesNode("ServerPackages"),
			},
		},
	};
}

function writeProjectFile(): StepResult {
	const json = `${JSON.stringify(buildProjectTree(), null, 2)}\n`;
	return writeFile("default.project.json", json, true) ? OK : skipped("unchanged");
}

async function generateSourcemap(): Promise<StepResult> {
	return toStepResult(await runCommand("rojo sourcemap default.project.json --output sourcemap.json"));
}

// =============================================================================
// Toolchain Setup
// =============================================================================

async function setupToolchain(rokitAvailable: Promise<boolean>): Promise<void> {
	if (!(await rokitAvailable)) {
		await step("Rokit", () => ({
			status: "fail",
			note: "not found",
			detail: ["Install from https://github.com/rojo-rbx/rokit, then re-run."],
		}));
		return;
	}

	if (readFile("rokit.toml") === undefined) {
		await step("rokit init", async () => toStepResult(await runCommand("rokit init", { inherit: true })), {
			spinner: false,
		});
	}

	for (const tool of ROKIT_TOOLS) {
		await step(
			`rokit add ${tool}`,
			async () => {
				if (readFile("rokit.toml")?.includes(tool)) return skipped("already in rokit.toml");
				return toStepResult(await runCommand(`rokit add ${tool}`, { inherit: true }));
			},
			{ spinner: false },
		);
	}

	const [rojoAvailable, wallyAvailable] = await Promise.all([
		isToolAvailable("rojo"),
		isToolAvailable("wally"),
	]);

	await step("wally install", async () => {
		if (!wallyAvailable) return skipped("wally not available");
		return toStepResult(await runCommand("wally install"));
	});

	if (wallyAvailable) writeProjectFile();

	await step("rojo sourcemap", () =>
		rojoAvailable ? generateSourcemap() : skipped("rojo not available"),
	);
}

// =============================================================================
// Watch Mode
// =============================================================================

function attachWatchers(
	dir: string,
	recursive: boolean,
	onRelevantChange: () => void,
	watchers: fs.FSWatcher[],
): void {
	if (!fs.existsSync(dir)) return;

	const isRelevant = (filename: string | null) =>
		!filename || !recursive || filename.endsWith(LUAU_EXT) || path.extname(filename) === "";

	try {
		const watcher = fs.watch(dir, { recursive }, (event, filename) => {
			if (event === "rename" && isRelevant(filename)) onRelevantChange();
		});
		watcher.on("error", () => {});
		watchers.push(watcher);
	} catch {
		// Fallback for platforms where recursive fs.watch is unsupported (e.g. Linux)
		const watcher = fs.watch(dir, (event, filename) => {
			if (event === "rename" && isRelevant(filename)) onRelevantChange();
		});
		watcher.on("error", () => {});
		watchers.push(watcher);

		if (recursive) {
			for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
				if (entry.isDirectory()) {
					attachWatchers(path.join(dir, entry.name), true, onRelevantChange, watchers);
				}
			}
		}
	}
}

async function watchProject(): Promise<void> {
	const rojoAvailable = await isToolAvailable("rojo");
	if (rojoAvailable) {
		await step("rojo sourcemap", generateSourcemap);
	} else {
		console.log(`${yellow("!")} rojo not found, sourcemap will not be updated`);
	}

	let debounceTimer: NodeJS.Timeout | undefined;
	let regenerating = false;
	let queuedRun = false;

	const scheduleRegenerate = () => {
		clearTimeout(debounceTimer);
		debounceTimer = setTimeout(regenerate, DEBOUNCE_MS);
	};

	async function regenerate(): Promise<void> {
		if (regenerating) {
			queuedRun = true;
			return;
		}

		regenerating = true;
		try {
			const result = writeProjectFile();
			if (result.status === "skip") return;

			console.log(dim(`\n${new Date().toLocaleTimeString()}  src changed`));
			await step("Regenerate default.project.json", () => result);
			if (rojoAvailable) await step("rojo sourcemap", generateSourcemap);
		} catch (error) {
			console.log(`${STATUS_ICON.fail} ${errorMessage(error)}`);
		} finally {
			regenerating = false;
			if (queuedRun) {
				queuedRun = false;
				scheduleRegenerate();
			}
		}
	}

	const watchers: fs.FSWatcher[] = [];
	attachWatchers(SRC, true, scheduleRegenerate, watchers);
	attachWatchers(path.join(ROOT, "Packages"), false, scheduleRegenerate, watchers);
	attachWatchers(path.join(ROOT, "ServerPackages"), false, scheduleRegenerate, watchers);

	console.log(`\n${cyan("●")} Watching ${bold("src/")} ${dim("(Ctrl+C to stop)")}`);

	process.on("SIGINT", () => {
		for (const watcher of watchers) watcher.close();
		console.log(dim("\nStopped watching."));
		process.exit(0);
	});
}

// =============================================================================
// Entry Point
// =============================================================================

function printSummary(elapsed: string): void {
	if (failureCount > 0) {
		const plural = failureCount > 1 ? "s" : "";
		console.log(`\n${yellow("!")} Finished with ${failureCount} problem${plural} in ${elapsed}`);
	} else {
		console.log(`\n${green("✔")} ${bold("Done")} in ${elapsed}`);
	}

	if (!flags.sync) {
		console.log(`  ${dim("next")}  ${cyan("rojo serve")}`);
		console.log(
			`  ${dim("tip ")}  re-run with ${cyan("--sync")} or ${cyan("--watch")} after adding or removing .luau files`,
		);
	}
	console.log();
}

async function main(): Promise<void> {
	const startedAt = performance.now();
	console.log(`\n${bold(cyan("rojo-init"))} ${dim("›")} ${bold(PROJECT_NAME)}  ${dim(ROOT)}\n`);

	const installTools = !SYNC_ONLY && !flags["skip-install"];
	const rokitAvailable = installTools ? isToolAvailable("rokit") : Promise.resolve(false);

	if (!SYNC_ONLY) await step("Scaffold project", scaffold);
	await step("Generate default.project.json", writeProjectFile);

	if (flags.watch) {
		await watchProject();
		return;
	}

	if (flags.sync && (await isToolAvailable("rojo"))) {
		await step("rojo sourcemap", generateSourcemap);
	}

	if (installTools) await setupToolchain(rokitAvailable);

	printSummary(formatDuration(performance.now() - startedAt));
	if (failureCount > 0) process.exitCode = 1;
}

main().catch((error) => {
	console.error(red(`\n✖ ${errorMessage(error)}`));
	process.exit(1);
});