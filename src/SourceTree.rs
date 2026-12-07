use crate::ConfigFile::{destinationSegments, Settings, DEFAULT_ROUTE_NAME};
use crate::Routing::{parseStem, syncRuleUse};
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
const NATIVE_SCRIPT_SUFFIXES: &[&str] = &[".server", ".client"];

const SOURCE_DIRECTORY_NAME: &str = "src";
const STARTUP_DIRECTORY_NAME: &str = "startup";

const CLASS_NAME_KEY: &str = "$className";
const PATH_KEY: &str = "$path";
const FOLDER_CLASS_NAME: &str = "Folder";
const DATA_MODEL_CLASS_NAME: &str = "DataModel";
const STARTER_PLAYER_CLASS_NAME: &str = "StarterPlayer";
const STARTER_PLAYER_CHILDREN: &[&str] = &["StarterPlayerScripts", "StarterCharacterScripts"];
const SOURCE_FOLDER_NAME: &str = "Source";
const STARTUP_FOLDER_NAME: &str = "Startup";
const GENERIC_FILE_NAMES: &[&str] = &["server", "client", "utils", "types"];
const UI_FOLDER_NAME: &str = "ui";
const UI_INSTANCE_NAME: &str = "UI";

pub struct TreeOptions {
	pub root: PathBuf,
	pub sourceDirectory: PathBuf,
	pub projectName: String,
	pub settings: Settings,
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
	route: String,
	taggedRoute: Option<String>,
}

struct Trees {
	destinationByRoute: BTreeMap<String, String>,
	byDestination: BTreeMap<String, Value>,
}

impl Trees {
	fn treeFor(&mut self, route: &str) -> Result<&mut Value, String> {
		let destination = self
			.destinationByRoute
			.get(route)
			.ok_or_else(|| format!("no route named `{route}`"))?;
		self.byDestination
			.get_mut(destination)
			.ok_or_else(|| format!("no destination for route `{route}`"))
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

fn stripNativeScriptSuffix(baseName: &str) -> String {
	for suffix in NATIVE_SCRIPT_SUFFIXES {
		if let Some(stripped) = baseName.strip_suffix(suffix) {
			if !stripped.is_empty() {
				return stripped.to_string();
			}
		}
	}
	baseName.to_string()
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

fn toProjectPath(relativePath: &Path) -> String {
	let parts: Vec<String> = relativePath
		.iter()
		.map(|pathPart| pathPart.to_string_lossy().to_string())
		.collect();
	format!("{SOURCE_DIRECTORY_NAME}{POSIX_SEPARATOR}{}", parts.join(POSIX_SEPARATOR))
}

fn findFolderRoute(directories: &[String], settings: &Settings) -> Option<String> {
	directories
		.first()
		.map(|directory| directory.to_lowercase())
		.filter(|name| name != DEFAULT_ROUTE_NAME && settings.routes.contains_key(name.as_str()))
}

fn parseSourceFile(
	relativePath: &Path,
	settings: &Settings,
	warnings: &mut Vec<String>,
) -> Option<SourceFile> {
	let projectPath = toProjectPath(relativePath);
	let mut directories: Vec<String> = relativePath
		.iter()
		.map(|pathPart| pathPart.to_string_lossy().to_string())
		.collect();

	let fileName = directories.pop()?;
	let fileStem = fileName.strip_suffix(LUAU_EXTENSION)?;

	let isKnownRoute = |tag: &str| tag != DEFAULT_ROUTE_NAME && settings.routes.contains_key(tag);
	let parsedStem = parseStem(fileStem, &isKnownRoute);
	if let Some(warning) = &parsedStem.warning {
		warnings.push(format!("{projectPath}: {warning}"));
	}
	if parsedStem.baseName.is_empty() {
		return None;
	}

	let baseName = stripNativeScriptSuffix(&parsedStem.baseName);
	let folderRoute = findFolderRoute(&directories, settings);
	let routeFolderCount = usize::from(folderRoute.is_some());
	let folders: Vec<String> = directories
		.iter()
		.skip(routeFolderCount)
		.map(|directory| toPascalCase(directory))
		.collect();

	let parentFolder = folders.last().cloned().unwrap_or_default();
	let isInit = baseName == INIT_FILE_STEM;
	let instanceName = resolveInstanceName(&baseName, &parentFolder, isInit);
	if instanceName.is_empty() {
		return None;
	}

	let route = parsedStem
		.route
		.clone()
		.or(folderRoute)
		.unwrap_or_else(|| DEFAULT_ROUTE_NAME.to_string());

	Some(SourceFile {
		projectPath,
		fileName,
		directories,
		folders,
		instanceName,
		isInit,
		route,
		taggedRoute: parsedStem.route,
	})
}

fn isMappableSourcePath(relativePath: &Path, startupPaths: &HashSet<&str>) -> bool {
	let topFolder = relativePath
		.iter()
		.next()
		.and_then(|pathPart| pathPart.to_str())
		.unwrap_or("");

	let isLuauFile = relativePath.to_string_lossy().ends_with(LUAU_EXTENSION);
	let isStartupFile = topFolder == STARTUP_DIRECTORY_NAME
		|| startupPaths.contains(toProjectPath(relativePath).as_str());

	isLuauFile && !isStartupFile
}

fn compareSourceFiles(left: &SourceFile, right: &SourceFile) -> std::cmp::Ordering {
	right
		.isInit
		.cmp(&left.isInit)
		.then_with(|| left.directories.len().cmp(&right.directories.len()))
		.then_with(|| left.projectPath.cmp(&right.projectPath))
}

fn listSourceFiles(
	sourceDirectory: &Path,
	settings: &Settings,
	warnings: &mut Vec<String>,
) -> Vec<SourceFile> {
	if !sourceDirectory.exists() {
		return Vec::new();
	}

	let startupPaths: HashSet<&str> = settings.startup.iter().map(|script| script.path.as_str()).collect();

	let relativePaths: Vec<PathBuf> = WalkDir::new(sourceDirectory)
		.into_iter()
		.flatten()
		.filter(|entry| entry.file_type().is_file())
		.filter_map(|entry| entry.path().strip_prefix(sourceDirectory).ok().map(Path::to_path_buf))
		.filter(|relativePath| isMappableSourcePath(relativePath, &startupPaths))
		.collect();

	let mut files: Vec<SourceFile> = relativePaths
		.iter()
		.filter_map(|relativePath| parseSourceFile(relativePath, settings, warnings))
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
		let useType = file.taggedRoute.as_deref().and_then(syncRuleUse);
		if let Some(useType) = useType {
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
			if file.taggedRoute.is_some() {
				warnings.push(format!(
					"{}: tag is not routed because an init file claims this directory",
					file.projectPath
				));
			}
			continue;
		}

		let outcome = match trees.treeFor(&file.route) {
			Ok(targetTree) if file.isInit => insertInitFile(file, targetTree, &mut claimedDirectories),
			Ok(targetTree) => insertPlainFile(file, targetTree),
			Err(message) => Err(message),
		};

		if let Err(message) = outcome {
			errors.push(format!("{}: {message}", file.projectPath));
		}
	}
}

fn buildSourceTree(folders: &[String], startupScripts: &[(&str, &str)]) -> Value {
	let mut treeEntries = vec![(CLASS_NAME_KEY, Value::String(FOLDER_CLASS_NAME.to_string()))];
	for folderName in folders {
		treeEntries.push((folderName.as_str(), folderNode()));
	}

	if !startupScripts.is_empty() {
		let mut startupEntries = vec![(CLASS_NAME_KEY, Value::String(FOLDER_CLASS_NAME.to_string()))];
		for (instanceName, scriptPath) in startupScripts {
			startupEntries.push((*instanceName, pathNode(scriptPath)));
		}
		treeEntries.push((STARTUP_FOLDER_NAME, objectNode(startupEntries)));
	}

	objectNode(treeEntries)
}

fn buildTrees(settings: &Settings) -> Trees {
	let destinationByRoute: BTreeMap<String, String> = settings
		.routes
		.iter()
		.map(|(route, destination)| {
			(route.clone(), destinationSegments(destination).join(POSIX_SEPARATOR))
		})
		.collect();

	let mut byDestination: BTreeMap<String, Value> = BTreeMap::new();
	for destination in destinationByRoute.values() {
		if byDestination.contains_key(destination) {
			continue;
		}

		let startupScripts: Vec<(&str, &str)> = settings
			.startup
			.iter()
			.filter(|script| {
				destinationByRoute.get(&script.route).map(String::as_str) == Some(destination.as_str())
			})
			.map(|script| (script.name.as_str(), script.path.as_str()))
			.collect();

		byDestination.insert(destination.clone(), buildSourceTree(&settings.folders, &startupScripts));
	}

	Trees {
		destinationByRoute,
		byDestination,
	}
}

fn containerNode(index: usize, parentSegment: Option<&str>, segment: &str) -> Value {
	let isStarterPlayer = index == 0 && segment == STARTER_PLAYER_CLASS_NAME;
	let isStarterPlayerChild =
		parentSegment == Some(STARTER_PLAYER_CLASS_NAME) && STARTER_PLAYER_CHILDREN.contains(&segment);

	if isStarterPlayer || isStarterPlayerChild {
		classNode(segment)
	} else if index == 0 {
		objectNode(Vec::new())
	} else {
		folderNode()
	}
}

fn ensureContainer<'a>(root: &'a mut Value, segments: &[&str]) -> &'a mut Map<String, Value> {
	let mut current = root;
	let mut parentSegment: Option<&str> = None;
	for (index, segment) in segments.iter().enumerate() {
		let children = current.as_object_mut().expect("Rojo node must be an object");
		let child = children
			.entry(segment.to_string())
			.or_insert_with(|| containerNode(index, parentSegment, segment));
		current = child;
		parentSegment = Some(*segment);
	}
	current.as_object_mut().expect("Rojo node must be an object")
}

fn buildDataModelTree(options: &TreeOptions, trees: Trees) -> Value {
	let mut dataModel = classNode(DATA_MODEL_CLASS_NAME);
	let Trees {
		destinationByRoute,
		byDestination,
	} = trees;

	for (packageDirectory, route) in &options.settings.packages {
		let Some(destination) = destinationByRoute.get(route) else {
			continue;
		};
		let segments: Vec<&str> = destination.split(POSIX_SEPARATOR).collect();
		ensureContainer(&mut dataModel, &segments).insert(
			packageDirectory.clone(),
			packagesNode(&options.root, packageDirectory),
		);
	}

	for (destination, sourceTree) in byDestination {
		let segments: Vec<&str> = destination.split(POSIX_SEPARATOR).collect();
		ensureContainer(&mut dataModel, &segments).insert(SOURCE_FOLDER_NAME.to_string(), sourceTree);
	}

	dataModel
}

pub fn buildProject(options: &TreeOptions) -> Result<BuildOutput, Vec<String>> {
	let mut warnings: Vec<String> = Vec::new();
	let mut errors: Vec<String> = Vec::new();

	let files = listSourceFiles(&options.sourceDirectory, &options.settings, &mut warnings);
	let syncRules = collectSyncRules(&files);

	let mut trees = buildTrees(&options.settings);
	mapSourceFiles(&files, &mut trees, &mut warnings, &mut errors);

	if !errors.is_empty() {
		errors.sort();
		return Err(errors);
	}

	warnings.sort();
	warnings.dedup();

	let project = RojoProject {
		name: options.projectName.clone(),
		emitLegacyScripts: options.settings.emitLegacyScripts,
		syncRules,
		tree: buildDataModelTree(options, trees),
	};

	Ok(BuildOutput { project, warnings })
}

#[cfg(test)]
mod tests {
	use super::*;

	fn sourceFile(directories: &[&str], fileName: &str, route: &str, tagged: bool) -> SourceFile {
		let directoryNames: Vec<String> = directories.iter().map(|name| name.to_string()).collect();
		let folders = directoryNames.iter().map(|name| toPascalCase(name)).collect::<Vec<String>>();
		let instanceName = fileName.trim_end_matches(".luau").split('@').next().unwrap_or(fileName).trim().to_string();
		SourceFile {
			projectPath: format!("src/{}/{fileName}", directoryNames.join("/")),
			fileName: fileName.to_string(),
			directories: directoryNames,
			folders,
			instanceName,
			isInit: false,
			route: route.to_string(),
			taggedRoute: tagged.then(|| route.to_string()),
		}
	}

	fn mapFiles(files: &[SourceFile]) -> (Vec<String>, Vec<String>) {
		let mut trees = buildTrees(&Settings::default());
		let mut warnings = Vec::new();
		let mut errors = Vec::new();
		mapSourceFiles(files, &mut trees, &mut warnings, &mut errors);
		(warnings, errors)
	}

	#[test]
	fn globEscapingWrapsMetacharacters() {
		assert_eq!(escapeGlob("a[1]@server.luau"), "a[[]1[]]@server.luau");
		assert_eq!(escapeGlob("name@ client.luau"), "name@ client.luau");
	}

	#[test]
	fn sameNameInSameTreeIsACollision() {
		let files = vec![
			sourceFile(&["features"], "a@server.luau", "server", true),
			sourceFile(&["features"], "a @server.luau", "server", true),
		];
		assert_eq!(mapFiles(&files).1.len(), 1);
	}

	#[test]
	fn sameNameInDifferentTreesIsFine() {
		let files = vec![
			sourceFile(&["features"], "a@server.luau", "server", true),
			sourceFile(&["features"], "a@client.luau", "client", true),
			sourceFile(&["features"], "a.luau", "*", false),
		];
		assert!(mapFiles(&files).1.is_empty());
	}

	#[test]
	fn routesSharingADestinationShareATree() {
		let mut settings = Settings::default();
		settings.routes.insert("gui".to_string(), "ReplicatedStorage".to_string());
		let mut trees = buildTrees(&settings);
		let files = vec![
			sourceFile(&["features"], "a@gui.luau", "gui", true),
			sourceFile(&["features"], "a.luau", "*", false),
		];
		let mut warnings = Vec::new();
		let mut errors = Vec::new();
		mapSourceFiles(&files, &mut trees, &mut warnings, &mut errors);
		assert_eq!(errors.len(), 1);
	}

	#[test]
	fn syncRulesAreDeduplicatedByFileName() {
		let files = vec![
			sourceFile(&["a"], "x@server.luau", "server", true),
			sourceFile(&["b"], "x@server.luau", "server", true),
			sourceFile(&["b"], "y.luau", "*", false),
			sourceFile(&["b"], "z@gui.luau", "gui", true),
		];
		assert_eq!(collectSyncRules(&files).len(), 1);
	}

	#[test]
	fn nativeScriptSuffixIsStripped() {
		assert_eq!(stripNativeScriptSuffix("combat.server"), "combat");
		assert_eq!(stripNativeScriptSuffix("combat"), "combat");
	}
}