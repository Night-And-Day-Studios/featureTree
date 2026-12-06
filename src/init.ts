#!/usr/bin/env node
/**
 * Rojo + Wally initializer.
 *
 * Usage (Node 22.6+):  node --experimental-strip-types init.ts [name] [flags]
 * Or anywhere:         npx tsx init.ts [name] [flags]
 *
 * Flags:
 *   --scope <scope>   Wally scope (default: your OS username)
 *   --sync            Only regenerate default.project.json (+ sourcemap) from src/
 *   --watch           Like --sync, then keep regenerating on added/removed/renamed files
 *   --force           Overwrite scaffold files that already exist
 *   --skip-install    Don't run `rokit`, `wally install` or `rojo sourcemap`
 */
import { spawn } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { parseArgs } from "node:util";

// =============================================================================
// Configuration
// =============================================================================

const { values: flags, positionals } = parseArgs({
	allowPositionals: true,
	options: {
		scope: { type: "string" },
		sync: { type: "boolean", default: false },
		watch: { type: "boolean", default: false },
		force: { type: "boolean", default: false },
		"skip-install": { type: "boolean", default: false },
	},
});

const ROOT = process.cwd();
const SRC = path.join(ROOT, "src");
const LUAU_EXT = ".luau";

const PROJECT_NAME = positionals[0] ?? path.basename(ROOT);
const WALLY_SCOPE = toSlug(flags.scope ?? os.userInfo().username) || "scope";

/** `--sync` and `--watch` only touch default.project.json, never the scaffold or toolchain. */
const SYNC_ONLY = flags.sync || flags.watch;

/** Tools that `rokit add` installs into rokit.toml. */
const ROKIT_TOOLS = ["rojo-rbx/rojo", "UpliftGames/wally"];

function toSlug(text: string): string {
	return text
		.toLowerCase()
		.replace(/[^a-z0-9_-]+/g, "-")
		.replace(/^-+|-+$/g, "");
}

function errorMessage(error: unknown): string {
	return error instanceof Error ? error.message : String(error);
}

// =============================================================================
// Terminal output
// =============================================================================

const isTTY = Boolean(process.stdout.isTTY);
const colorEnabled = isTTY && !process.env.NO_COLOR;

function paint(ansiCode: number) {
	return (text: string) => (colorEnabled ? `\x1b[${ansiCode}m${text}\x1b[0m` : text);
}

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
	/** Short text shown after the label. */
	note?: string;
	/** Extra lines printed indented under the result. */
	detail?: string[];
}

const STATUS_ICON: Record<StepStatus, string> = {
	ok: green("✔"),
	skip: dim("○"),
	fail: red("✖"),
};

const OK: StepResult = { status: "ok" };

function skipped(note: string): StepResult {
	return { status: "skip", note };
}

function formatDuration(ms: number): string {
	return ms < 1000 ? `${Math.round(ms)}ms` : `${(ms / 1000).toFixed(1)}s`;
}

/** Starts a terminal spinner and returns a function that stops and clears it. */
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

/**
 * Runs one task and prints a single result line.
 * Pass `spinner: false` for tasks that need the terminal (e.g. interactive prompts).
 */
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
// Shell commands
// =============================================================================

interface CommandOutput {
	exitCode: number;
	output: string;
}

/**
 * Runs a command string through the shell (this handles Windows .cmd shims).
 * All command strings are constants defined in this file.
 * With `inherit`, the child uses our terminal so it can prompt the user.
 */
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

/** Converts a command result into a step result, keeping the last few output lines on failure. */
function toStepResult({ exitCode, output }: CommandOutput): StepResult {
	if (exitCode === 0) return OK;

	const lastLines = output.trim().split(/\r?\n/).filter(Boolean).slice(-6);
	return { status: "fail", detail: lastLines };
}

const toolChecks = new Map<string, Promise<boolean>>();

/** Whether `<tool> --version` succeeds. Each tool is only probed once. */
function isToolAvailable(tool: string): Promise<boolean> {
	let check = toolChecks.get(tool);
	if (!check) {
		check = runCommand(`${tool} --version`).then(({ exitCode }) => exitCode === 0);
		toolChecks.set(tool, check);
	}
	return check;
}

// =============================================================================
// File helpers (all paths are relative to ROOT)
// =============================================================================

function readFile(relativePath: string): string | undefined {
	const fullPath = path.join(ROOT, relativePath);
	return fs.existsSync(fullPath) ? fs.readFileSync(fullPath, "utf8") : undefined;
}

/**
 * Writes a file only if its content would change.
 * An existing file with different content is kept unless `overwrite` is set.
 * Returns true when the file was written.
 */
function writeFile(relativePath: string, content: string, overwrite = flags.force): boolean {
	const existing = readFile(relativePath);
	const unchanged = existing === content;
	const mustKeep = existing !== undefined && !overwrite;
	if (unchanged || mustKeep) return false;

	const fullPath = path.join(ROOT, relativePath);
	fs.mkdirSync(path.dirname(fullPath), { recursive: true });
	fs.writeFileSync(fullPath, content);
	return true;
}

/** Appends any of the given lines that .gitignore doesn't already contain. */
function addToGitignore(lines: string[]): void {
	const existing = readFile(".gitignore") ?? "";
	const present = new Set(existing.split(/\r?\n/).map((line) => line.trim()));
	const missing = lines.filter((line) => !present.has(line));
	if (missing.length === 0) return;

	const needsLeadingNewline = existing !== "" && !existing.endsWith("\n");
	const addition = (needsLeadingNewline ? "\n" : "") + missing.join("\n") + "\n";
	fs.appendFileSync(path.join(ROOT, ".gitignore"), addition);
}

// =============================================================================
// Scaffold
// =============================================================================

function scaffoldFiles(): Array<[path: string, content: string]> {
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
	const files = scaffoldFiles();

	for (const dir of ["Packages", "ServerPackages"]) {
		fs.mkdirSync(path.join(ROOT, dir), { recursive: true });
	}

	const created = files.filter(([file, content]) => writeFile(file, content)).map(([file]) => file);
	const keptCount = files.length - created.length;

	addToGitignore(["Packages/", "ServerPackages/", "sourcemap.json", "*.rbxl.lock", "*.rbxlx.lock"]);

	return {
		status: created.length > 0 ? "ok" : "skip",
		note: `${created.length} created${keptCount > 0 ? `, ${keptCount} kept` : ""}`,
		detail: created.filter((file) => !file.endsWith(".gitkeep")),
	};
}

// =============================================================================
// Rojo project tree
// =============================================================================

/** A node of default.project.json's "tree" (Rojo's schema is open-ended, so values are loose). */
type RojoNode = { [key: string]: any };

/** Words that would make poor instance names alone, so they get the folder name prefixed (shop/server -> ShopServer). */
const GENERIC_NAMES = new Set(["server", "client", "utils", "types"]);

function folderNode(children: RojoNode = {}): RojoNode {
	return { $className: "Folder", ...children };
}

function toPascalCase(text: string): string {
	if (text.toLowerCase() === "ui") return "UI";
	return text.charAt(0).toUpperCase() + text.slice(1);
}

/**
 * Rojo can't snapshot an empty or missing directory, which is what Packages/ is
 * until a dependency is installed. Use a plain Folder until then.
 */
function packagesNode(dir: string): RojoNode {
	const fullPath = path.join(ROOT, dir);
	const hasPackages = fs.existsSync(fullPath) && fs.readdirSync(fullPath).some((file) => file !== ".gitkeep");
	return hasPackages ? { $path: dir } : folderNode();
}

interface SourceFile {
	/** Path from the project root, posix style: "src/features/shop/init.luau". */
	projectPath: string;
	/** Parent directory names exactly as on disk: ["features", "shop"]. */
	directories: string[];
	/** Same directories, PascalCased, used as instance names: ["Features", "Shop"]. */
	folders: string[];
	instanceName: string;
	isInit: boolean;
	isServer: boolean;
}

/** Describes one .luau file under src/, given its path relative to src/. */
function parseSourceFile(relativePath: string): SourceFile {
	const directories = relativePath.split(path.sep);
	const fileName = directories.pop()!;

	const stem = fileName.slice(0, -LUAU_EXT.length); // "Shop.server"
	const baseName = stem.replace(/\.(server|client)$/, ""); // "Shop"
	const folders = directories.map(toPascalCase);
	const parentFolder = folders.at(-1) ?? "";
	const isInit = baseName === "init";

	let instanceName = baseName;
	if (isInit) instanceName = parentFolder;
	else if (GENERIC_NAMES.has(baseName.toLowerCase())) instanceName = parentFolder + toPascalCase(baseName);

	return {
		projectPath: "src/" + relativePath.split(path.sep).join("/"),
		directories,
		folders,
		instanceName,
		isInit,
		isServer: stem.toLowerCase().includes("server"),
	};
}

/**
 * Lists the .luau files under src/ (except startup/, which is wired by hand).
 * Sorted so the output is deterministic: init files first, then shallowest, then A-Z.
 * Init files must come first because they claim their whole folder.
 */
function listSourceFiles(): SourceFile[] {
	if (!fs.existsSync(SRC)) return [];

	const relativePaths = fs.readdirSync(SRC, { recursive: true }) as string[];

	return relativePaths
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

/** Places each source file in the shared or server tree, creating folders as needed. */
function mapSourceFiles(files: SourceFile[], shared: RojoNode, server: RojoNode): void {
	/** Directories already mapped by an init file; everything inside them is skipped. */
	const claimedDirectories = new Set<string>();

	const isClaimed = (directories: string[]) =>
		directories.some((_, index) => claimedDirectories.has(directories.slice(0, index + 1).join("/")));

	const ensureFolders = (root: RojoNode, names: string[]) =>
		names.reduce<RojoNode>((parent, name) => (parent[name] ??= folderNode()), root);

	for (const file of files) {
		if (isClaimed(file.directories)) continue;

		const root = file.isServer ? server : shared;

		if (file.isInit) {
			// init.luau turns its folder into the module: map the whole directory.
			const parent = ensureFolders(root, file.folders.slice(0, -1));
			parent[file.instanceName] = { $path: path.posix.dirname(file.projectPath) };
			claimedDirectories.add(file.directories.join("/"));
		} else {
			const parent = ensureFolders(root, file.folders);
			parent[file.instanceName] = { $path: file.projectPath };
		}
	}
}

function buildProjectTree(): RojoNode {
	const sourceFolders = () => ({ Features: folderNode(), Core: folderNode(), Game: folderNode() });

	const shared = folderNode({
		...sourceFolders(),
		Startup: folderNode({
			MountUI: { $path: "src/startup/MountUI.luau" },
			Client: { $path: "src/startup/Client.client.luau" },
		}),
	});

	const server = folderNode({
		...sourceFolders(),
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

/** Writes default.project.json. Left untouched when unchanged so `rojo serve` doesn't reload for nothing. */
function writeProjectFile(): StepResult {
	const json = JSON.stringify(buildProjectTree(), null, 2) + "\n";
	const written = writeFile("default.project.json", json, true);
	return written ? OK : skipped("unchanged");
}

async function generateSourcemap(): Promise<StepResult> {
	const result = await runCommand("rojo sourcemap default.project.json --output sourcemap.json");
	return toStepResult(result);
}

// =============================================================================
// Toolchain (Rokit, Wally, Rojo)
// =============================================================================

async function installRokitTools(): Promise<void> {
	// Interactive steps use `inherit` and no spinner: Rokit may ask you to trust a tool.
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
}

async function setupToolchain(rokitAvailable: Promise<boolean>): Promise<void> {
	if (!(await rokitAvailable)) {
		await step("Rokit", () => ({
			status: "fail",
			note: "not found",
			detail: ["Install it from https://github.com/rojo-rbx/rokit, then re-run."],
		}));
		return;
	}

	await installRokitTools();

	const [rojoAvailable, wallyAvailable] = await Promise.all([isToolAvailable("rojo"), isToolAvailable("wally")]);

	await step("wally install", async () => {
		if (!wallyAvailable) return skipped("wally not available");
		return toStepResult(await runCommand("wally install"));
	});
	if (wallyAvailable) writeProjectFile(); // pick up Packages/ if wally filled it

	await step("rojo sourcemap", () => (rojoAvailable ? generateSourcemap() : skipped("rojo not available")));
}

// =============================================================================
// Watch mode
// =============================================================================

const DEBOUNCE_MS = 200;

async function watchProject(): Promise<void> {
	const rojoAvailable = await isToolAvailable("rojo");
	if (rojoAvailable) {
		await step("rojo sourcemap", generateSourcemap);
	} else {
		console.log(`${yellow("!")} rojo not found, sourcemap will not be updated`);
	}

	let debounceTimer: NodeJS.Timeout | undefined;
	let regenerating = false;
	let changedWhileRegenerating = false;

	function scheduleRegenerate(): void {
		clearTimeout(debounceTimer);
		debounceTimer = setTimeout(regenerate, DEBOUNCE_MS); // batches saves, moves and git checkouts
	}

	async function regenerate(): Promise<void> {
		if (regenerating) {
			changedWhileRegenerating = true;
			return;
		}

		regenerating = true;
		try {
			const result = writeProjectFile();
			if (result.status === "skip") return; // tree didn't change (e.g. editor temp files)

			console.log(dim(`\n${new Date().toLocaleTimeString()}  src changed`));
			await step("Regenerate default.project.json", () => result);
			if (rojoAvailable) await step("rojo sourcemap", generateSourcemap);
		} catch (error) {
			console.log(`${STATUS_ICON.fail} ${errorMessage(error)}`);
		} finally {
			regenerating = false;
			if (changedWhileRegenerating) {
				changedWhileRegenerating = false;
				scheduleRegenerate();
			}
		}
	}

	/**
	 * Editing a file's content never changes the tree; only adds, removes and renames do.
	 * Inside src/ only .luau files and folders (no extension) matter.
	 * Packages change after `wally install`.
	 */
	const targets = [
		{ dir: SRC, recursive: true },
		{ dir: path.join(ROOT, "Packages"), recursive: false },
		{ dir: path.join(ROOT, "ServerPackages"), recursive: false },
	];

	const isRelevant = (filename: string | null, recursive: boolean) =>
		!filename || !recursive || filename.endsWith(LUAU_EXT) || path.extname(filename) === "";

	const watchers: fs.FSWatcher[] = [];
	for (const { dir, recursive } of targets) {
		if (!fs.existsSync(dir)) continue;

		try {
			const watcher = fs.watch(dir, { recursive }, (event, filename) => {
				if (event === "rename" && isRelevant(filename, recursive)) scheduleRegenerate();
			});
			watcher.on("error", () => {});
			watchers.push(watcher);
		} catch (error) {
			console.log(`${yellow("!")} could not watch ${dir}: ${errorMessage(error)}`);
		}
	}

	console.log(`\n${cyan("●")} Watching ${bold("src/")} ${dim("(Ctrl+C to stop)")}`);

	process.on("SIGINT", () => {
		for (const watcher of watchers) watcher.close();
		console.log(dim("\nStopped watching."));
		process.exit(0);
	});
}

// =============================================================================
// Main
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
		console.log(`  ${dim("tip ")}  re-run with ${cyan("--sync")} or ${cyan("--watch")} after adding or removing .luau files`);
	}
	console.log();
}

async function main(): Promise<void> {
	const startedAt = performance.now();
	console.log(`\n${bold(cyan("rojo-init"))} ${dim("›")} ${bold(PROJECT_NAME)}  ${dim(ROOT)}\n`);

	const installTools = !SYNC_ONLY && !flags["skip-install"];

	// Start the slowest probe now so it runs while we write files.
	const rokitAvailable = installTools ? isToolAvailable("rokit") : Promise.resolve(false);

	if (!SYNC_ONLY) await step("Scaffold project", scaffold);
	await step("Generate default.project.json", writeProjectFile);

	if (flags.watch) {
		await watchProject(); // the file watchers keep the process alive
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