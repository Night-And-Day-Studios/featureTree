use crate::Routing::{parseStem, ClientTarget, ScriptTarget};
use serde::Serialize;
use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

const LUAU_EXTENSION: &str = ".luau";
const INIT_FILE_STEM: &str = "init";
const POSIX_SEPARATOR: &str = "/";
const GLOB_METACHARACTERS: &str = "*?[]{}";
const GITKEEP_FILE_NAME: &str = ".gitkeep";

const SOURCE_DIRECTORY_NAME: &str = "src";
const STARTUP_DIRECTORY_NAME: &str = "startup";
const PACKAGES_DIRECTORY_NAME: &str = "Packages";
const SERVER_PACKAGES_DIRECTORY_NAME: &str = "ServerPackages";

const CLASS_NAME_KEY: &str = "$className";
const PATH_KEY: &str = "$path";
const FOLDER_CLASS_NAME: &str = "Folder";
const DATA_MODEL_CLASS_NAME: &str = "DataModel";
const STARTER_PLAYER_CLASS_NAME: &str = "StarterPlayer";
const STARTER_PLAYER_SCRIPTS_CLASS_NAME: &str = "StarterPlayerScripts";
const REPLICATED_STORAGE_NAME: &str = "ReplicatedStorage";
const REPLICATED_FIRST_NAME: &str = "ReplicatedFirst";
const SERVER_SCRIPT_SERVICE_NAME: &str = "ServerScriptService";
const SOURCE_FOLDER_NAME: &str = "Source";
const STARTUP_FOLDER_NAME: &str = "Startup";
const TOP_LEVEL_FOLDER_NAMES: &[&str] = &["Features", "Core", "Game"];
const GENERIC_FILE_NAMES: &[&str] = &["server", "client", "utils", "types"];
const UI_FOLDER_NAME: &str = "ui";
const UI_INSTANCE_NAME: &str = "UI";

pub struct TreeOptions {
	pub root: PathBuf,
	pub sourceDirectory: PathBuf,
	pub projectName: String,
	pub clientTarget: ClientTarget,
	pub sharedStartupScripts: Vec<(String, String)>,
	pub serverStartupScripts: Vec<(String, String)>,
}

#[derive(Serialize)]
pub struct SyncRule {
	pattern: String,
	#[serde(rename = "use")]
	useType: String,
}

#[derive(Serialize)]
pub struct RojoProject {
	name: String,
	emitLegacyScripts: bool,
	#[serde(skip_serializing_if = "Vec::is_empty")]
	syncRules: Vec<SyncRule>,
	tree: Value,
}

pub struct BuildOutput {
	pub project: RojoProject,
	pub warnings: Vec<String>,
}

struct SourceFile {
	projectPath: String,
	fileName: String,
	directories: Vec<String>,
	folders: Vec<String>,
	instanceName: String,
	isInit: bool,
	target: ScriptTarget,
}

struct Trees {
	shared: Value,
	server: Value,
	client: Value,
}

impl Trees {
	fn treeFor(&mut self, target: ScriptTarget) -> &mut Value {
		match target {
			ScriptTarget::Shared => &mut self.shared,
			ScriptTarget::Server => &mut self.server,
			ScriptTarget::Client => &mut self.client,
		}
	}
}

fn objectNode(entries: Vec<(&str, Value)>) -> Value {
	let mut node = Map::new();
	for (key, child) in entries {
		node.insert(key.to_string(), child);
	}
	Value::Object(node)
}

fn classNode(className: &str) -> Value {
	objectNode(vec![(CLASS_NAME_KEY, Value::String(className.to_string()))])
}

fn folderNode() -> Value {
	classNode(FOLDER_CLASS_NAME)
}

fn pathNode(targetPath: &str) -> Value {
	objectNode(vec![(PATH_KEY, Value::String(targetPath.to_string()))])
}

fn packagesNode(root: &Path, directoryName: &str) -> Value {
	let hasPackages = fs::read_dir(root.join(directoryName))
		.ok()
		.map(|entries| {
			entries
				.flatten()
				.any(|entry| entry.file_name().to_string_lossy() != GITKEEP_FILE_NAME)
		})
		.unwrap_or(false);

	if hasPackages {
		pathNode(directoryName)
	} else {
		folderNode()
	}
}

fn toPascalCase(text: &str) -> String {
	if text.eq_ignore_ascii_case(UI_FOLDER_NAME) {
		return UI_INSTANCE_NAME.to_string();
	}

	let mut characters = text.chars();
	match characters.next() {
		None => String::new(),
		Some(first) => first.to_uppercase().collect::<String>() + characters.as_str(),
	}
}

fn resolveInstanceName(baseName: &str, parentFolder: &str, isInit: bool) -> String {
	if isInit {
		return parentFolder.to_string();
	}

	let isGenericName = GENERIC_FILE_NAMES.contains(&baseName.to_lowercase().as_str());
	if isGenericName {
		format!("{parentFolder}{}", toPascalCase(baseName))
	} else {
		baseName.to_string()
	}
}

fn parseSourceFile(relativePath: &Path, warnings: &mut Vec<String>) -> Option<SourceFile> {
	let mut directories: Vec<String> = relativePath
		.iter()
		.map(|pathPart| pathPart.to_string_lossy().to_string())
		.collect();

	let fileName = directories.pop()?;
	let fileStem = fileName.strip_suffix(LUAU_EXTENSION)?;

	let posixRelativePath = directories
		.iter()
		.map(String::as_str)
		.chain(std::iter::once(fileName.as_str()))
		.collect::<Vec<&str>>()
		.join(POSIX_SEPARATOR);
	let projectPath = format!("{SOURCE_DIRECTORY_NAME}{POSIX_SEPARATOR}{posixRelativePath}");

	let parsedStem = parseStem(fileStem);
	if let Some(warning) = &parsedStem.warning {
		warnings.push(format!("{projectPath}: {warning}"));
	}
	if parsedStem.baseName.is_empty() {
		return None;
	}

	let folders: Vec<String> = directories.iter().map(|directory| toPascalCase(directory)).collect();
	let parentFolder = folders.last().cloned().unwrap_or_default();
	let isInit = parsedStem.baseName == INIT_FILE_STEM;

	let instanceName = resolveInstanceName(&parsedStem.baseName, &parentFolder, isInit);
	if instanceName.is_empty() {
		return None;
	}

	Some(SourceFile {
		projectPath,
		fileName,
		directories,
		folders,
		instanceName,
		isInit,
		target: parsedStem.target,
	})
}

fn isMappableSourcePath(relativePath: &Path) -> bool {
	let topFolder = relativePath
		.iter()
		.next()
		.and_then(|pathPart| pathPart.to_str())
		.unwrap_or("");

	topFolder != STARTUP_DIRECTORY_NAME && relativePath.to_string_lossy().ends_with(LUAU_EXTENSION)
}

fn compareSourceFiles(left: &SourceFile, right: &SourceFile) -> std::cmp::Ordering {
	right
		.isInit
		.cmp(&left.isInit)
		.then_with(|| left.directories.len().cmp(&right.directories.len()))
		.then_with(|| left.projectPath.cmp(&right.projectPath))
}

fn listSourceFiles(sourceDirectory: &Path, warnings: &mut Vec<String>) -> Vec<SourceFile> {
	if !sourceDirectory.exists() {
		return Vec::new();
	}

	let relativePaths: Vec<PathBuf> = WalkDir::new(sourceDirectory)
		.into_iter()
		.flatten()
		.filter(|entry| entry.file_type().is_file())
		.filter_map(|entry| entry.path().strip_prefix(sourceDirectory).ok().map(Path::to_path_buf))
		.filter(|relativePath| isMappableSourcePath(relativePath))
		.collect();

	let mut files: Vec<SourceFile> = relativePaths
		.iter()
		.filter_map(|relativePath| parseSourceFile(relativePath, warnings))
		.collect();

	files.sort_by(compareSourceFiles);
	files
}

fn escapeGlob(fileName: &str) -> String {
	let mut escaped = String::with_capacity(fileName.len());
	for character in fileName.chars() {
		if GLOB_METACHARACTERS.contains(character) {
			escaped.push('[');
			escaped.push(character);
			escaped.push(']');
		} else {
			escaped.push(character);
		}
	}
	escaped
}

fn collectSyncRules(files: &[SourceFile]) -> Vec<SyncRule> {
	let mut ruleByFileName: BTreeMap<&str, &'static str> = BTreeMap::new();
	for file in files {
		if let Some(useType) = file.target.syncRuleUse() {
			ruleByFileName.insert(file.fileName.as_str(), useType);
		}
	}

	ruleByFileName
		.into_iter()
		.map(|(fileName, useType)| SyncRule {
			pattern: escapeGlob(fileName),
			useType: useType.to_string(),
		})
		.collect()
}

fn ensureFolder<'a>(
	treeRoot: &'a mut Value,
	folderNames: &[String],
) -> Result<&'a mut Map<String, Value>, String> {
	let mut current = treeRoot;
	for folderName in folderNames {
		let children = current.as_object_mut().expect("Rojo node must be an object");
		let child = children.entry(folderName.clone()).or_insert_with(folderNode);
		if child.get(PATH_KEY).is_some() {
			return Err(format!("folder `{folderName}` collides with a script of the same name"));
		}
		current = child;
	}
	Ok(current.as_object_mut().expect("Rojo node must be an object"))
}

fn insertNode(folder: &mut Map<String, Value>, instanceName: &str, node: Value) -> Result<(), String> {
	if folder.contains_key(instanceName) {
		return Err(format!("`{instanceName}` is already taken by another file or folder"));
	}
	folder.insert(instanceName.to_string(), node);
	Ok(())
}

fn isInsideClaimedDirectory(directories: &[String], claimedDirectories: &HashSet<String>) -> bool {
	(1..=directories.len()).any(|depth| {
		let ancestorPath = directories[..depth].join(POSIX_SEPARATOR);
		claimedDirectories.contains(&ancestorPath)
	})
}

fn insertInitFile(
	file: &SourceFile,
	targetTree: &mut Value,
	claimedDirectories: &mut HashSet<String>,
) -> Result<(), String> {
	let parentFolders = &file.folders[..file.folders.len().saturating_sub(1)];
	let parentFolder = ensureFolder(targetTree, parentFolders)?;
	let directoryPath = file
		.projectPath
		.rsplit_once(POSIX_SEPARATOR)
		.map(|(directory, _)| directory)
		.unwrap_or(SOURCE_DIRECTORY_NAME);

	insertNode(parentFolder, &file.instanceName, pathNode(directoryPath))?;
	claimedDirectories.insert(file.directories.join(POSIX_SEPARATOR));
	Ok(())
}

fn insertPlainFile(file: &SourceFile, targetTree: &mut Value) -> Result<(), String> {
	let parentFolder = ensureFolder(targetTree, &file.folders)?;
	insertNode(parentFolder, &file.instanceName, pathNode(&file.projectPath))
}

fn mapSourceFiles(
	files: &[SourceFile],
	trees: &mut Trees,
	warnings: &mut Vec<String>,
	errors: &mut Vec<String>,
) {
	let mut claimedDirectories: HashSet<String> = HashSet::new();

	for file in files {
		if isInsideClaimedDirectory(&file.directories, &claimedDirectories) {
			if file.target != ScriptTarget::Shared {
				warnings.push(format!(
					"{}: tag is not routed because an init file claims this directory",
					file.projectPath
				));
			}
			continue;
		}

		let targetTree = trees.treeFor(file.target);
		let outcome = if file.isInit {
			insertInitFile(file, targetTree, &mut claimedDirectories)
		} else {
			insertPlainFile(file, targetTree)
		};

		if let Err(message) = outcome {
			errors.push(format!("{}: {message}", file.projectPath));
		}
	}
}

fn buildSourceTree(startupScripts: &[(String, String)]) -> Value {
	let mut treeEntries = vec![(CLASS_NAME_KEY, Value::String(FOLDER_CLASS_NAME.to_string()))];
	for folderName in TOP_LEVEL_FOLDER_NAMES {
		treeEntries.push((*folderName, folderNode()));
	}

	if !startupScripts.is_empty() {
		let mut startupEntries = vec![(CLASS_NAME_KEY, Value::String(FOLDER_CLASS_NAME.to_string()))];
		for (instanceName, scriptPath) in startupScripts {
			startupEntries.push((instanceName.as_str(), pathNode(scriptPath)));
		}
		treeEntries.push((STARTUP_FOLDER_NAME, objectNode(startupEntries)));
	}

	objectNode(treeEntries)
}

fn buildClientContainer(clientTarget: ClientTarget, clientTree: Value) -> (&'static str, Value) {
	match clientTarget {
		ClientTarget::ReplicatedFirst => (
			REPLICATED_FIRST_NAME,
			objectNode(vec![(SOURCE_FOLDER_NAME, clientTree)]),
		),
		ClientTarget::StarterPlayerScripts => (
			STARTER_PLAYER_CLASS_NAME,
			objectNode(vec![
				(CLASS_NAME_KEY, Value::String(STARTER_PLAYER_CLASS_NAME.to_string())),
				(
					STARTER_PLAYER_SCRIPTS_CLASS_NAME,
					objectNode(vec![
						(CLASS_NAME_KEY, Value::String(STARTER_PLAYER_SCRIPTS_CLASS_NAME.to_string())),
						(SOURCE_FOLDER_NAME, clientTree),
					]),
				),
			]),
		),
	}
}

fn buildDataModelTree(options: &TreeOptions, trees: Trees) -> Value {
	let (clientContainerName, clientContainer) = buildClientContainer(options.clientTarget, trees.client);

	objectNode(vec![
		(CLASS_NAME_KEY, Value::String(DATA_MODEL_CLASS_NAME.to_string())),
		(
			REPLICATED_STORAGE_NAME,
			objectNode(vec![
				(SOURCE_FOLDER_NAME, trees.shared),
				(PACKAGES_DIRECTORY_NAME, packagesNode(&options.root, PACKAGES_DIRECTORY_NAME)),
			]),
		),
		(
			SERVER_SCRIPT_SERVICE_NAME,
			objectNode(vec![
				(SOURCE_FOLDER_NAME, trees.server),
				(
					SERVER_PACKAGES_DIRECTORY_NAME,
					packagesNode(&options.root, SERVER_PACKAGES_DIRECTORY_NAME),
				),
			]),
		),
		(clientContainerName, clientContainer),
	])
}

pub fn buildProject(options: &TreeOptions) -> Result<BuildOutput, Vec<String>> {
	let mut warnings: Vec<String> = Vec::new();
	let mut errors: Vec<String> = Vec::new();

	let files = listSourceFiles(&options.sourceDirectory, &mut warnings);
	let syncRules = collectSyncRules(&files);

	let mut trees = Trees {
		shared: buildSourceTree(&options.sharedStartupScripts),
		server: buildSourceTree(&options.serverStartupScripts),
		client: buildSourceTree(&[]),
	};
	mapSourceFiles(&files, &mut trees, &mut warnings, &mut errors);

	if !errors.is_empty() {
		errors.sort();
		return Err(errors);
	}

	warnings.sort();
	warnings.dedup();

	let project = RojoProject {
		name: options.projectName.clone(),
		emitLegacyScripts: false,
		syncRules,
		tree: buildDataModelTree(options, trees),
	};

	Ok(BuildOutput { project, warnings })
}

#[cfg(test)]
mod tests {
	use super::*;

	fn sourceFile(directories: &[&str], fileName: &str, target: ScriptTarget, isInit: bool) -> SourceFile {
		let directoryNames: Vec<String> = directories.iter().map(|name| name.to_string()).collect();
		let folders = directoryNames.iter().map(|name| toPascalCase(name)).collect::<Vec<String>>();
		let instanceName = fileName.split('@').next().unwrap_or(fileName).trim().to_string();
		SourceFile {
			projectPath: format!("src/{}/{fileName}", directoryNames.join("/")),
			fileName: fileName.to_string(),
			directories: directoryNames,
			folders,
			instanceName,
			isInit,
			target,
		}
	}

	#[test]
	fn globEscapingWrapsMetacharacters() {
		assert_eq!(escapeGlob("a[1]@server.luau"), "a[[]1[]]@server.luau");
		assert_eq!(escapeGlob("name@ client.luau"), "name@ client.luau");
	}

	#[test]
	fn sameNameInSameTreeIsACollision() {
		let files = vec![
			sourceFile(&["features"], "a@server.luau", ScriptTarget::Server, false),
			sourceFile(&["features"], "a @server.luau", ScriptTarget::Server, false),
		];
		let mut trees = Trees {
			shared: buildSourceTree(&[]),
			server: buildSourceTree(&[]),
			client: buildSourceTree(&[]),
		};
		let mut warnings = Vec::new();
		let mut errors = Vec::new();
		mapSourceFiles(&files, &mut trees, &mut warnings, &mut errors);
		assert_eq!(errors.len(), 1);
	}

	#[test]
	fn sameNameInDifferentTreesIsFine() {
		let files = vec![
			sourceFile(&["features"], "a@server.luau", ScriptTarget::Server, false),
			sourceFile(&["features"], "a@client.luau", ScriptTarget::Client, false),
			sourceFile(&["features"], "a.luau", ScriptTarget::Shared, false),
		];
		let mut trees = Trees {
			shared: buildSourceTree(&[]),
			server: buildSourceTree(&[]),
			client: buildSourceTree(&[]),
		};
		let mut warnings = Vec::new();
		let mut errors = Vec::new();
		mapSourceFiles(&files, &mut trees, &mut warnings, &mut errors);
		assert!(errors.is_empty());
	}

	#[test]
	fn syncRulesAreDeduplicatedByFileName() {
		let files = vec![
			sourceFile(&["a"], "x@server.luau", ScriptTarget::Server, false),
			sourceFile(&["b"], "x@server.luau", ScriptTarget::Server, false),
			sourceFile(&["b"], "y.luau", ScriptTarget::Shared, false),
		];
		assert_eq!(collectSyncRules(&files).len(), 1);
	}
}