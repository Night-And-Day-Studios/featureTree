#![allow(non_snake_case, non_upper_case_globals)]

use clap::Parser;
use notify::{RecursiveMode, Watcher};
use notify_debouncer_mini::{new_debouncer, DebouncedEvent};
use serde::Serialize;
use serde_json::{Map, Value};
use std::collections::HashSet;
use std::env;
use std::fs::{self, OpenOptions};
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};
use walkdir::WalkDir;

const LuauExtension: &str = ".luau";
const LuauBareExtension: &str = "luau";
const ServerSuffix: &str = "@server";
const ClientSuffix: &str = "@client";
const InitFileStem: &str = "init";
const PosixSeparator: &str = "/";
const DebounceMilliseconds: u64 = 200;
const MaxFailureDetailLines: usize = 6;
const MillisecondsPerSecond: u128 = 1000;

const ProjectFileName: &str = "default.project.json";
const SourcemapFileName: &str = "sourcemap.json";
const GitignoreFileName: &str = ".gitignore";
const RokitConfigFileName: &str = "rokit.toml";
const GitkeepFileName: &str = ".gitkeep";

const SourceDirectoryName: &str = "src";
const StartupDirectoryName: &str = "startup";
const PackagesDirectoryName: &str = "Packages";
const ServerPackagesDirectoryName: &str = "ServerPackages";
const PackageDirectoryNames: &[&str] = &[PackagesDirectoryName, ServerPackagesDirectoryName];

const MountUiPath: &str = "src/startup/MountUI.luau";
const ClientEntryPath: &str = "src/startup/Client.client.luau"; // these stay as .client so that it can be properly be ran as a client script and vice versa
const ServerEntryPath: &str = "src/startup/Server.server.luau"; 

const ClassNameKey: &str = "$className";
const PathKey: &str = "$path";
const FolderClassName: &str = "Folder";
const DataModelClassName: &str = "DataModel";
const ReplicatedStorageName: &str = "ReplicatedStorage";
const ServerScriptServiceName: &str = "ServerScriptService";
const SourceFolderName: &str = "Source";
const StartupFolderName: &str = "Startup";
const TopLevelFolderNames: &[&str] = &["Features", "Core", "Game"];

const DefaultProjectName: &str = "roblox-project";
const DefaultWallyScope: &str = "scope";
const UnixUsernameVariable: &str = "USER";
const WindowsUsernameVariable: &str = "USERNAME";
const NoColorVariable: &str = "NO_COLOR";
const UiFolderName: &str = "ui";
const UiInstanceName: &str = "UI";

const ProgramRokit: &str = "rokit";
const ProgramRojo: &str = "rojo";
const ProgramWally: &str = "wally";
const RokitInstallUrl: &str = "https://github.com/rojo-rbx/rokit";
const RokitTools: &[&str] = &["rojo-rbx/rojo", "UpliftGames/wally"];
const GenericFileNames: &[&str] = &["server", "client", "utils", "types"];
const GitignoreEntries: &[&str] = &[
    "Packages/",
    "ServerPackages/",
    "sourcemap.json",
    "*.rbxl",
    "*.rbxlx",
    "*.rbxl.lock",
    "*.rbxlx.lock",
];

const AnsiBold: u8 = 1;
const AnsiDim: u8 = 2;
const AnsiRed: u8 = 31;
const AnsiGreen: u8 = 32;
const AnsiYellow: u8 = 33;
const AnsiCyan: u8 = 36;

const SuccessIcon: &str = "✔";
const SkipIcon: &str = "○";
const FailureIcon: &str = "✖";
const WarningIcon: &str = "!";

const MountUiTemplate: &str =
    "--!strict\n-- Mount your UI here (called from Client.client.luau)\nreturn function() end\n";
const WallyRegistryUrl: &str = "https://github.com/UpliftGames/wally-index";

#[derive(Parser, Debug)]
#[command(
    name = "featureTree",
    version,
    about = "Rojo + Wally project initializer and tree syncer"
)]
struct CliArguments {
    #[arg(help = "Project name (defaults to current folder name)")]
    Name: Option<String>,

    #[arg(long = "scope", help = "Wally package scope (defaults to OS username)")]
    Scope: Option<String>,

    #[arg(
        long = "sync",
        help = "Only regenerate default.project.json (+ sourcemap) from src/"
    )]
    Sync: bool,

    #[arg(
        long = "watch",
        help = "Like --sync, then keep regenerating on added/removed/renamed files"
    )]
    Watch: bool,

    #[arg(long = "force", help = "Overwrite scaffold files that already exist")]
    Force: bool,

    #[arg(
        long = "skip-install",
        help = "Don't run `rokit`, `wally install`, or `rojo sourcemap`"
    )]
    SkipInstall: bool,
}

struct ProjectConfig {
    Root: PathBuf,
    SourceDirectory: PathBuf,
    ProjectName: String,
    WallyScope: String,
    IsSyncOnly: bool,
    IsWatching: bool,
    ShouldForce: bool,
    ShouldSkipInstall: bool,
}

impl ProjectConfig {
    fn FromArguments(Arguments: CliArguments) -> io::Result<Self> {
        let Root = env::current_dir()?;
        let SourceDirectory = Root.join(SourceDirectoryName);

        let FolderName = Root
            .file_name()
            .and_then(|Name| Name.to_str())
            .unwrap_or(DefaultProjectName)
            .to_string();
        let ProjectName = Arguments.Name.unwrap_or(FolderName);

        let RawScope = Arguments.Scope.unwrap_or_else(ReadUsername);
        let ScopeSlug = ToSlug(&RawScope);
        let WallyScope = if ScopeSlug.is_empty() {
            DefaultWallyScope.to_string()
        } else {
            ScopeSlug
        };

        Ok(Self {
            Root,
            SourceDirectory,
            ProjectName,
            WallyScope,
            IsSyncOnly: Arguments.Sync || Arguments.Watch,
            IsWatching: Arguments.Watch,
            ShouldForce: Arguments.Force,
            ShouldSkipInstall: Arguments.SkipInstall,
        })
    }
}

fn ReadUsername() -> String {
    env::var(UnixUsernameVariable)
        .or_else(|_| env::var(WindowsUsernameVariable))
        .unwrap_or_else(|_| DefaultWallyScope.to_string())
}

fn ToSlug(Text: &str) -> String {
    let mut Slug = String::new();
    let mut EndsWithDash = false;

    for Character in Text.to_lowercase().chars() {
        let IsAllowed = Character.is_ascii_alphanumeric() || Character == '_' || Character == '-';
        if IsAllowed {
            Slug.push(Character);
            EndsWithDash = false;
        } else if !EndsWithDash && !Slug.is_empty() {
            Slug.push('-');
            EndsWithDash = true;
        }
    }

    Slug.trim_matches('-').to_string()
}

fn ToPascalCase(Text: &str) -> String {
    if Text.eq_ignore_ascii_case(UiFolderName) {
        return UiInstanceName.to_string();
    }

    let mut Characters = Text.chars();
    match Characters.next() {
        None => String::new(),
        Some(First) => First.to_uppercase().collect::<String>() + Characters.as_str(),
    }
}

struct TerminalStyle {
    IsColorEnabled: bool,
}

impl TerminalStyle {
    fn Detect() -> Self {
        let IsTerminal = io::stdout().is_terminal();
        let IsColorDisabled = env::var_os(NoColorVariable).is_some();
        Self {
            IsColorEnabled: IsTerminal && !IsColorDisabled,
        }
    }

    fn Paint(&self, Code: u8, Text: &str) -> String {
        if self.IsColorEnabled {
            format!("\x1b[{Code}m{Text}\x1b[0m")
        } else {
            Text.to_string()
        }
    }

    fn Bold(&self, Text: &str) -> String {
        self.Paint(AnsiBold, Text)
    }

    fn Dim(&self, Text: &str) -> String {
        self.Paint(AnsiDim, Text)
    }

    fn Red(&self, Text: &str) -> String {
        self.Paint(AnsiRed, Text)
    }

    fn Green(&self, Text: &str) -> String {
        self.Paint(AnsiGreen, Text)
    }

    fn Yellow(&self, Text: &str) -> String {
        self.Paint(AnsiYellow, Text)
    }

    fn Cyan(&self, Text: &str) -> String {
        self.Paint(AnsiCyan, Text)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StepStatus {
    Succeeded,
    Skipped,
    Failed,
}

struct StepResult {
    Status: StepStatus,
    Note: Option<String>,
    Details: Vec<String>,
}

impl StepResult {
    fn Succeeded() -> Self {
        Self {
            Status: StepStatus::Succeeded,
            Note: None,
            Details: Vec::new(),
        }
    }

    fn Skipped(Note: impl Into<String>) -> Self {
        Self {
            Status: StepStatus::Skipped,
            Note: Some(Note.into()),
            Details: Vec::new(),
        }
    }

    fn Failed(Note: Option<String>, Details: Vec<String>) -> Self {
        Self {
            Status: StepStatus::Failed,
            Note,
            Details,
        }
    }

    fn FailedWithError(Note: impl Into<String>, Error: impl ToString) -> Self {
        Self::Failed(Some(Note.into()), vec![Error.to_string()])
    }
}

fn FormatDuration(Elapsed: Duration) -> String {
    let Milliseconds = Elapsed.as_millis();
    if Milliseconds < MillisecondsPerSecond {
        format!("{Milliseconds}ms")
    } else {
        format!("{:.1}s", Elapsed.as_secs_f64())
    }
}

fn RunStep<TaskFn>(
    Label: &str,
    Style: &TerminalStyle,
    FailureCount: &mut usize,
    Task: TaskFn,
) -> StepResult
where
    TaskFn: FnOnce() -> StepResult,
{
    let StartedAt = Instant::now();
    let Outcome = Task();
    let Elapsed = Style.Dim(&FormatDuration(StartedAt.elapsed()));

    if Outcome.Status == StepStatus::Failed {
        *FailureCount += 1;
    }

    let Icon = match Outcome.Status {
        StepStatus::Succeeded => Style.Green(SuccessIcon),
        StepStatus::Skipped => Style.Dim(SkipIcon),
        StepStatus::Failed => Style.Red(FailureIcon),
    };

    let NoteText = match &Outcome.Note {
        Some(Note) => format!(" {}", Style.Dim(Note)),
        None => String::new(),
    };

    println!("{Icon} {Label}{NoteText} {Elapsed}");
    for Line in &Outcome.Details {
        println!("  {}", Style.Dim(Line));
    }

    Outcome
}

struct CommandOutput {
    IsSuccess: bool,
    Text: String,
}

#[cfg(target_os = "windows")]
fn BuildCommand(Program: &str, Arguments: &[&str]) -> Command {
    // cmd /C lets .cmd shims (rokit, wally, rojo) resolve
    let mut ShellCommand = Command::new("cmd");
    ShellCommand.arg("/C").arg(Program).args(Arguments);
    ShellCommand
}

#[cfg(not(target_os = "windows"))]
fn BuildCommand(Program: &str, Arguments: &[&str]) -> Command {
    let mut DirectCommand = Command::new(Program);
    DirectCommand.args(Arguments);
    DirectCommand
}

fn RunCommand(
    Program: &str,
    Arguments: &[&str],
    WorkingDirectory: &Path,
    ShouldInheritOutput: bool,
) -> CommandOutput {
    let mut ChildCommand = BuildCommand(Program, Arguments);
    ChildCommand.current_dir(WorkingDirectory);

    if ShouldInheritOutput {
        RunInheritingOutput(ChildCommand)
    } else {
        RunCapturingOutput(ChildCommand)
    }
}

fn RunInheritingOutput(mut ChildCommand: Command) -> CommandOutput {
    ChildCommand
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());

    match ChildCommand.status() {
        Ok(ExitStatus) => CommandOutput {
            IsSuccess: ExitStatus.success(),
            Text: String::new(),
        },
        Err(RunError) => CommandOutput {
            IsSuccess: false,
            Text: RunError.to_string(),
        },
    }
}

fn RunCapturingOutput(mut ChildCommand: Command) -> CommandOutput {
    match ChildCommand.output() {
        Ok(Captured) => {
            let mut CombinedText = String::from_utf8_lossy(&Captured.stdout).to_string();
            CombinedText.push_str(&String::from_utf8_lossy(&Captured.stderr));
            CommandOutput {
                IsSuccess: Captured.status.success(),
                Text: CombinedText,
            }
        }
        Err(RunError) => CommandOutput {
            IsSuccess: false,
            Text: RunError.to_string(),
        },
    }
}

fn ToStepResult(Output: CommandOutput) -> StepResult {
    if Output.IsSuccess {
        return StepResult::Succeeded();
    }

    let NonEmptyLines: Vec<String> = Output
        .Text
        .lines()
        .map(str::trim)
        .filter(|Line| !Line.is_empty())
        .map(String::from)
        .collect();

    let SkippedLineCount = NonEmptyLines.len().saturating_sub(MaxFailureDetailLines);
    let LastLines = NonEmptyLines.into_iter().skip(SkippedLineCount).collect();

    StepResult::Failed(None, LastLines)
}

fn IsToolAvailable(Tool: &str, WorkingDirectory: &Path) -> bool {
    RunCommand(Tool, &["--version"], WorkingDirectory, false).IsSuccess
}

fn ReadRelative(Root: &Path, RelativePath: &str) -> Option<String> {
    fs::read_to_string(Root.join(RelativePath)).ok()
}

fn WriteRelative(
    Root: &Path,
    RelativePath: &str,
    Content: &str,
    ShouldOverwrite: bool,
) -> io::Result<bool> {
    if let Some(ExistingContent) = ReadRelative(Root, RelativePath) {
        if ExistingContent == Content || !ShouldOverwrite {
            return Ok(false);
        }
    }

    let FullPath = Root.join(RelativePath);
    if let Some(ParentDirectory) = FullPath.parent() {
        fs::create_dir_all(ParentDirectory)?;
    }
    fs::write(FullPath, Content)?;
    Ok(true)
}

fn AppendToGitignore(Root: &Path, Entries: &[&str]) -> io::Result<()> {
    let ExistingContent = ReadRelative(Root, GitignoreFileName).unwrap_or_default();
    let PresentLines: HashSet<&str> = ExistingContent.lines().map(str::trim).collect();

    let MissingEntries: Vec<&str> = Entries
        .iter()
        .copied()
        .filter(|Entry| !PresentLines.contains(Entry))
        .collect();

    if MissingEntries.is_empty() {
        return Ok(());
    }

    let mut GitignoreFile = OpenOptions::new()
        .create(true)
        .append(true)
        .open(Root.join(GitignoreFileName))?;

    let NeedsLeadingNewline = !ExistingContent.is_empty() && !ExistingContent.ends_with('\n');
    if NeedsLeadingNewline {
        writeln!(GitignoreFile)?;
    }
    for Entry in MissingEntries {
        writeln!(GitignoreFile, "{Entry}")?;
    }

    Ok(())
}

fn BuildScaffoldFiles(Config: &ProjectConfig) -> Vec<(&'static str, String)> {
    let ProjectName = &Config.ProjectName;

    let ServerEntry = format!(
        "--!strict\n-- Server entry point\nprint(\"[{ProjectName}] server started\")\n"
    );
    let ClientEntry = format!(
        "--!strict\n-- Client entry point\nprint(\"[{ProjectName}] client started\")\n"
    );
    let WallyManifest = format!(
        "[package]\nname = \"{}/{}\"\nversion = \"1.0.0\"\nregistry = \"{WallyRegistryUrl}\"\nrealm = \"shared\"\nprivate = true\n\n[dependencies]\n\n[server-dependencies]\n",
        Config.WallyScope,
        ToSlug(ProjectName)
    );

    vec![
        ("src/features/.gitkeep", String::new()),
        ("src/core/.gitkeep", String::new()),
        ("src/game/.gitkeep", String::new()),
        (ServerEntryPath, ServerEntry),
        (ClientEntryPath, ClientEntry),
        (MountUiPath, MountUiTemplate.to_string()),
        ("stylua.toml", "indent_type = \"Tabs\"\n".to_string()),
        ("selene.toml", "std = \"roblox\"\n".to_string()),
        ("wally.toml", WallyManifest),
    ]
}

struct ScaffoldTally {
    CreatedPaths: Vec<String>,
    KeptCount: usize,
}

fn CreatePackageDirectories(Root: &Path) -> io::Result<()> {
    for DirectoryName in PackageDirectoryNames {
        fs::create_dir_all(Root.join(DirectoryName))?;
    }
    Ok(())
}

fn WriteScaffoldFiles(Config: &ProjectConfig) -> Result<ScaffoldTally, StepResult> {
    let mut Tally = ScaffoldTally {
        CreatedPaths: Vec::new(),
        KeptCount: 0,
    };

    for (RelativePath, Content) in BuildScaffoldFiles(Config) {
        match WriteRelative(&Config.Root, RelativePath, &Content, Config.ShouldForce) {
            Ok(true) => Tally.CreatedPaths.push(RelativePath.to_string()),
            Ok(false) => Tally.KeptCount += 1,
            Err(WriteError) => {
                return Err(StepResult::FailedWithError(
                    format!("failed writing {RelativePath}"),
                    WriteError,
                ));
            }
        }
    }

    Ok(Tally)
}

fn Scaffold(Config: &ProjectConfig) -> StepResult {
    if let Err(DirectoryError) = CreatePackageDirectories(&Config.Root) {
        return StepResult::FailedWithError("mkdir failed", DirectoryError);
    }

    let Tally = match WriteScaffoldFiles(Config) {
        Ok(WrittenTally) => WrittenTally,
        Err(Failure) => return Failure,
    };

    if let Err(GitignoreError) = AppendToGitignore(&Config.Root, GitignoreEntries) {
        return StepResult::FailedWithError(
            format!("failed updating {GitignoreFileName}"),
            GitignoreError,
        );
    }

    SummarizeScaffold(Tally)
}

fn SummarizeScaffold(Tally: ScaffoldTally) -> StepResult {
    let Status = if Tally.CreatedPaths.is_empty() {
        StepStatus::Skipped
    } else {
        StepStatus::Succeeded
    };

    let Note = if Tally.KeptCount > 0 {
        format!("{} created, {} kept", Tally.CreatedPaths.len(), Tally.KeptCount)
    } else {
        format!("{} created", Tally.CreatedPaths.len())
    };

    let Details: Vec<String> = Tally
        .CreatedPaths
        .into_iter()
        .filter(|CreatedPath| !CreatedPath.ends_with(GitkeepFileName))
        .collect();

    StepResult {
        Status,
        Note: Some(Note),
        Details,
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RojoProject {
    Name: String,
    EmitLegacyScripts: bool,
    Tree: Value,
}

struct SourceFile {
    ProjectPath: String,
    Directories: Vec<String>,
    Folders: Vec<String>,
    InstanceName: String,
    IsInit: bool,
    IsServer: bool,
}

fn ObjectNode(Entries: Vec<(&str, Value)>) -> Value {
    let mut Node = Map::new();
    for (Key, Child) in Entries {
        Node.insert(Key.to_string(), Child);
    }
    Value::Object(Node)
}

fn FolderNode() -> Value {
    ObjectNode(vec![(ClassNameKey, Value::String(FolderClassName.to_string()))])
}

fn PathNode(TargetPath: &str) -> Value {
    ObjectNode(vec![(PathKey, Value::String(TargetPath.to_string()))])
}

fn PackagesNode(Root: &Path, DirectoryName: &str) -> Value {
    let HasPackages = fs::read_dir(Root.join(DirectoryName))
        .ok()
        .map(|Entries| {
            Entries
                .flatten()
                .any(|Entry| Entry.file_name().to_string_lossy() != GitkeepFileName)
        })
        .unwrap_or(false);

    if HasPackages {
        PathNode(DirectoryName)
    } else {
        FolderNode()
    }
}

fn SplitScriptSuffix(FileStem: &str) -> (&str, bool) {
    let IsServer = FileStem.ends_with(ServerSuffix);
    let BaseName = FileStem
        .strip_suffix(ServerSuffix)
        .or_else(|| FileStem.strip_suffix(ClientSuffix))
        .unwrap_or(FileStem);
    (BaseName, IsServer)
}

fn ResolveInstanceName(BaseName: &str, ParentFolder: &str, IsInit: bool) -> String {
    if IsInit {
        return ParentFolder.to_string();
    }

    let IsGenericName = GenericFileNames.contains(&BaseName.to_lowercase().as_str());
    if IsGenericName {
        format!("{ParentFolder}{}", ToPascalCase(BaseName))
    } else {
        BaseName.to_string()
    }
}

fn ParseSourceFile(RelativePath: &Path) -> Option<SourceFile> {
    let mut Directories: Vec<String> = RelativePath
        .iter()
        .map(|PathPart| PathPart.to_string_lossy().to_string())
        .collect();

    let FileName = Directories.pop()?;
    let FileStem = FileName.strip_suffix(LuauExtension)?;
    let (BaseName, IsServer) = SplitScriptSuffix(FileStem);

    let Folders: Vec<String> = Directories.iter().map(|Directory| ToPascalCase(Directory)).collect();
    let ParentFolder = Folders.last().cloned().unwrap_or_default();
    let IsInit = BaseName == InitFileStem;

    let InstanceName = ResolveInstanceName(BaseName, &ParentFolder, IsInit);
    if InstanceName.is_empty() {
        return None;
    }

    let PathParts: Vec<&str> = Directories
        .iter()
        .map(String::as_str)
        .chain(std::iter::once(FileName.as_str()))
        .collect();
    let PosixRelativePath = PathParts.join(PosixSeparator);

    Some(SourceFile {
        ProjectPath: format!("{SourceDirectoryName}{PosixSeparator}{PosixRelativePath}"),
        Directories,
        Folders,
        InstanceName,
        IsInit,
        IsServer,
    })
}

fn IsMappableSourcePath(RelativePath: &Path) -> bool {
    let TopFolder = RelativePath
        .iter()
        .next()
        .and_then(|PathPart| PathPart.to_str())
        .unwrap_or("");

    TopFolder != StartupDirectoryName && RelativePath.to_string_lossy().ends_with(LuauExtension)
}

fn CompareSourceFiles(Left: &SourceFile, Right: &SourceFile) -> std::cmp::Ordering {
    Right
        .IsInit
        .cmp(&Left.IsInit)
        .then_with(|| Left.Directories.len().cmp(&Right.Directories.len()))
        .then_with(|| Left.ProjectPath.cmp(&Right.ProjectPath))
}

fn ListSourceFiles(SourceDirectory: &Path) -> Vec<SourceFile> {
    if !SourceDirectory.exists() {
        return Vec::new();
    }

    let mut Files: Vec<SourceFile> = WalkDir::new(SourceDirectory)
        .into_iter()
        .flatten()
        .filter(|Entry| Entry.file_type().is_file())
        .filter_map(|Entry| {
            Entry
                .path()
                .strip_prefix(SourceDirectory)
                .ok()
                .map(Path::to_path_buf)
        })
        .filter(|RelativePath| IsMappableSourcePath(RelativePath))
        .filter_map(|RelativePath| ParseSourceFile(&RelativePath))
        .collect();

    Files.sort_by(CompareSourceFiles);
    Files
}

fn EnsureFolder<'a>(TreeRoot: &'a mut Value, FolderNames: &[String]) -> &'a mut Map<String, Value> {
    let mut Current = TreeRoot;
    for FolderName in FolderNames {
        Current = Current
            .as_object_mut()
            .expect("Rojo node must be an object")
            .entry(FolderName.clone())
            .or_insert_with(FolderNode);
    }
    Current.as_object_mut().expect("Rojo node must be an object")
}

fn IsInsideClaimedDirectory(Directories: &[String], ClaimedDirectories: &HashSet<String>) -> bool {
    (1..=Directories.len()).any(|Depth| {
        let AncestorPath = Directories[..Depth].join(PosixSeparator);
        ClaimedDirectories.contains(&AncestorPath)
    })
}

fn InsertInitFile(File: &SourceFile, TargetTree: &mut Value, ClaimedDirectories: &mut HashSet<String>) {
    let ParentFolders = &File.Folders[..File.Folders.len().saturating_sub(1)];
    let ParentFolder = EnsureFolder(TargetTree, ParentFolders);
    let DirectoryPath = File
        .ProjectPath
        .rsplit_once(PosixSeparator)
        .map(|(Directory, _)| Directory)
        .unwrap_or(SourceDirectoryName);

    ParentFolder.insert(File.InstanceName.clone(), PathNode(DirectoryPath));
    ClaimedDirectories.insert(File.Directories.join(PosixSeparator));
}

fn InsertPlainFile(File: &SourceFile, TargetTree: &mut Value) {
    let ParentFolder = EnsureFolder(TargetTree, &File.Folders);
    ParentFolder.insert(File.InstanceName.clone(), PathNode(&File.ProjectPath));
}

fn MapSourceFiles(Files: &[SourceFile], SharedTree: &mut Value, ServerTree: &mut Value) {
    let mut ClaimedDirectories: HashSet<String> = HashSet::new();

    for File in Files {
        if IsInsideClaimedDirectory(&File.Directories, &ClaimedDirectories) {
            continue;
        }

        let TargetTree: &mut Value = if File.IsServer {
            &mut *ServerTree
        } else {
            &mut *SharedTree
        };

        if File.IsInit {
            InsertInitFile(File, TargetTree, &mut ClaimedDirectories);
        } else {
            InsertPlainFile(File, TargetTree);
        }
    }
}

fn BuildSourceTree(StartupScripts: &[(&str, &str)]) -> Value {
    let mut StartupEntries = vec![(ClassNameKey, Value::String(FolderClassName.to_string()))];
    for (InstanceName, ScriptPath) in StartupScripts {
        StartupEntries.push((*InstanceName, PathNode(ScriptPath)));
    }

    let mut TreeEntries = vec![(ClassNameKey, Value::String(FolderClassName.to_string()))];
    for FolderName in TopLevelFolderNames {
        TreeEntries.push((*FolderName, FolderNode()));
    }
    TreeEntries.push((StartupFolderName, ObjectNode(StartupEntries)));

    ObjectNode(TreeEntries)
}

fn BuildDataModelTree(Config: &ProjectConfig, SharedTree: Value, ServerTree: Value) -> Value {
    ObjectNode(vec![
        (ClassNameKey, Value::String(DataModelClassName.to_string())),
        (
            ReplicatedStorageName,
            ObjectNode(vec![
                (SourceFolderName, SharedTree),
                (PackagesDirectoryName, PackagesNode(&Config.Root, PackagesDirectoryName)),
            ]),
        ),
        (
            ServerScriptServiceName,
            ObjectNode(vec![
                (SourceFolderName, ServerTree),
                (
                    ServerPackagesDirectoryName,
                    PackagesNode(&Config.Root, ServerPackagesDirectoryName),
                ),
            ]),
        ),
    ])
}

fn BuildProjectTree(Config: &ProjectConfig) -> RojoProject {
    let mut SharedTree = BuildSourceTree(&[("MountUI", MountUiPath), ("Client", ClientEntryPath)]);
    let mut ServerTree = BuildSourceTree(&[("Server", ServerEntryPath)]);

    let Files = ListSourceFiles(&Config.SourceDirectory);
    MapSourceFiles(&Files, &mut SharedTree, &mut ServerTree);

    RojoProject {
        Name: Config.ProjectName.clone(),
        EmitLegacyScripts: false,
        Tree: BuildDataModelTree(Config, SharedTree, ServerTree),
    }
}

fn WriteProjectFile(Config: &ProjectConfig) -> StepResult {
    let Project = BuildProjectTree(Config);
    let mut Serialized = match serde_json::to_string_pretty(&Project) {
        Ok(Json) => Json,
        Err(JsonError) => return StepResult::FailedWithError("JSON error", JsonError),
    };
    Serialized.push('\n');

    match WriteRelative(&Config.Root, ProjectFileName, &Serialized, true) {
        Ok(true) => StepResult::Succeeded(),
        Ok(false) => StepResult::Skipped("unchanged"),
        Err(WriteError) => StepResult::FailedWithError(
            format!("failed writing {ProjectFileName}"),
            WriteError,
        ),
    }
}

fn GenerateSourcemap(Config: &ProjectConfig) -> StepResult {
    ToStepResult(RunCommand(
        ProgramRojo,
        &["sourcemap", ProjectFileName, "--output", SourcemapFileName],
        &Config.Root,
        false,
    ))
}

fn IsToolInRokitConfig(Config: &ProjectConfig, Tool: &str) -> bool {
    ReadRelative(&Config.Root, RokitConfigFileName)
        .map(|RokitConfig| RokitConfig.contains(Tool))
        .unwrap_or(false)
}

fn EnsureRokitInitialized(Config: &ProjectConfig, Style: &TerminalStyle, FailureCount: &mut usize) {
    if ReadRelative(&Config.Root, RokitConfigFileName).is_some() {
        return;
    }

    RunStep("rokit init", Style, FailureCount, || {
        ToStepResult(RunCommand(ProgramRokit, &["init"], &Config.Root, true))
    });
}

fn AddRokitTool(Tool: &str, Config: &ProjectConfig, Style: &TerminalStyle, FailureCount: &mut usize) {
    let Label = format!("rokit add {Tool}");
    RunStep(&Label, Style, FailureCount, || {
        if IsToolInRokitConfig(Config, Tool) {
            return StepResult::Skipped(format!("already in {RokitConfigFileName}"));
        }
        ToStepResult(RunCommand(ProgramRokit, &["add", Tool], &Config.Root, true))
    });
}

fn InstallWallyPackages(Config: &ProjectConfig, Style: &TerminalStyle, FailureCount: &mut usize) {
    let IsWallyAvailable = IsToolAvailable(ProgramWally, &Config.Root);

    RunStep("wally install", Style, FailureCount, || {
        if !IsWallyAvailable {
            return StepResult::Skipped("wally not available");
        }
        ToStepResult(RunCommand(ProgramWally, &["install"], &Config.Root, false))
    });

    if IsWallyAvailable {
        let _ = WriteProjectFile(Config);
    }
}

fn SetupToolchain(Config: &ProjectConfig, Style: &TerminalStyle, FailureCount: &mut usize) {
    if !IsToolAvailable(ProgramRokit, &Config.Root) {
        RunStep("Rokit", Style, FailureCount, || {
            StepResult::Failed(
                Some("not found".into()),
                vec![format!("Install it from {RokitInstallUrl}, then re-run.")],
            )
        });
        return;
    }

    EnsureRokitInitialized(Config, Style, FailureCount);
    for Tool in RokitTools {
        AddRokitTool(Tool, Config, Style, FailureCount);
    }

    InstallWallyPackages(Config, Style, FailureCount);

    let IsRojoAvailable = IsToolAvailable(ProgramRojo, &Config.Root);
    RunStep("rojo sourcemap", Style, FailureCount, || {
        if IsRojoAvailable {
            GenerateSourcemap(Config)
        } else {
            StepResult::Skipped("rojo not available")
        }
    });
}

fn IsRelevantPath(ChangedPath: &Path, SourceDirectory: &Path) -> bool {
    if !ChangedPath.starts_with(SourceDirectory) {
        return true;
    }

    let Extension = ChangedPath.extension().and_then(|ExtensionText| ExtensionText.to_str());
    let IsLuauFile = Extension == Some(LuauBareExtension);
    let IsDirectory = Extension.is_none();
    IsLuauFile || IsDirectory
}

fn HasRelevantEvent(Events: &[DebouncedEvent], SourceDirectory: &Path) -> bool {
    Events
        .iter()
        .any(|Event| IsRelevantPath(&Event.path, SourceDirectory))
}

fn RegisterWatchTargets(
    FileWatcher: &mut dyn Watcher,
    Config: &ProjectConfig,
    Style: &TerminalStyle,
) {
    let WatchTargets = [
        (Config.SourceDirectory.clone(), RecursiveMode::Recursive),
        (Config.Root.join(PackagesDirectoryName), RecursiveMode::NonRecursive),
        (Config.Root.join(ServerPackagesDirectoryName), RecursiveMode::NonRecursive),
    ];

    for (Directory, Mode) in WatchTargets {
        if !Directory.exists() {
            continue;
        }
        if let Err(WatchError) = FileWatcher.watch(&Directory, Mode) {
            println!(
                "{} could not watch {}: {WatchError}",
                Style.Yellow(WarningIcon),
                Directory.display()
            );
        }
    }
}

fn RegenerateAfterChange(
    Config: &ProjectConfig,
    Style: &TerminalStyle,
    FailureCount: &mut usize,
    IsRojoAvailable: bool,
) {
    let Outcome = WriteProjectFile(Config);
    if Outcome.Status == StepStatus::Skipped {
        return;
    }

    println!("\n{}", Style.Dim("src changed"));
    RunStep(
        &format!("Regenerate {ProjectFileName}"),
        Style,
        FailureCount,
        || Outcome,
    );

    if IsRojoAvailable {
        RunStep("rojo sourcemap", Style, FailureCount, || GenerateSourcemap(Config));
    }
}

fn WatchProject(Config: &ProjectConfig, Style: &TerminalStyle, FailureCount: &mut usize) {
    let IsRojoAvailable = IsToolAvailable(ProgramRojo, &Config.Root);
    if IsRojoAvailable {
        RunStep("rojo sourcemap", Style, FailureCount, || GenerateSourcemap(Config));
    } else {
        println!(
            "{} rojo not found, sourcemap will not be updated",
            Style.Yellow(WarningIcon)
        );
    }

    let (Sender, Receiver) = channel();
    let mut Debouncer = match new_debouncer(Duration::from_millis(DebounceMilliseconds), Sender) {
        Ok(CreatedDebouncer) => CreatedDebouncer,
        Err(DebouncerError) => {
            eprintln!(
                "{} Failed to initialize watcher: {DebouncerError}",
                Style.Red(FailureIcon)
            );
            return;
        }
    };

    RegisterWatchTargets(Debouncer.watcher(), Config, Style);

    println!(
        "\n{} Watching {} {}",
        Style.Cyan("●"),
        Style.Bold("src/"),
        Style.Dim("(Ctrl+C to stop)")
    );

    for Batch in Receiver {
        let Events = match Batch {
            Ok(DebouncedEvents) => DebouncedEvents,
            Err(WatchError) => {
                println!("{} Watch error: {WatchError:?}", Style.Red(FailureIcon));
                continue;
            }
        };

        if HasRelevantEvent(&Events, &Config.SourceDirectory) {
            RegenerateAfterChange(Config, Style, FailureCount, IsRojoAvailable);
        }
    }
}

fn PrintHeader(Config: &ProjectConfig, Style: &TerminalStyle) {
    println!(
        "\n{} {} {}  {}\n",
        Style.Bold(&Style.Cyan("rojo-init")),
        Style.Dim("›"),
        Style.Bold(&Config.ProjectName),
        Style.Dim(&Config.Root.display().to_string())
    );
}

fn PrintSummary(Config: &ProjectConfig, Style: &TerminalStyle, FailureCount: usize, Elapsed: &str) {
    if FailureCount > 0 {
        let Plural = if FailureCount > 1 { "s" } else { "" };
        println!(
            "\n{} Finished with {FailureCount} problem{Plural} in {Elapsed}",
            Style.Yellow(WarningIcon)
        );
    } else {
        println!("\n{} {} in {Elapsed}", Style.Green(SuccessIcon), Style.Bold("Done"));
    }

    if !Config.IsSyncOnly {
        println!("  {}  {}", Style.Dim("next"), Style.Cyan("rojo serve"));
        println!(
            "  {}  re-run with {} or {} after adding or removing .luau files",
            Style.Dim("tip "),
            Style.Cyan("--sync"),
            Style.Cyan("--watch")
        );
    }
    println!();
}

fn main() -> ExitCode {
    let StartedAt = Instant::now();
    let Style = TerminalStyle::Detect();
    let mut FailureCount: usize = 0;

    let Config = match ProjectConfig::FromArguments(CliArguments::parse()) {
        Ok(LoadedConfig) => LoadedConfig,
        Err(ConfigError) => {
            eprintln!("\n{} {ConfigError}", Style.Red(FailureIcon));
            return ExitCode::FAILURE;
        }
    };

    PrintHeader(&Config, &Style);

    if !Config.IsSyncOnly {
        RunStep("Scaffold project", &Style, &mut FailureCount, || Scaffold(&Config));
    }

    RunStep(
        &format!("Generate {ProjectFileName}"),
        &Style,
        &mut FailureCount,
        || WriteProjectFile(&Config),
    );

    if Config.IsWatching {
        WatchProject(&Config, &Style, &mut FailureCount);
        return ExitCode::SUCCESS;
    }

    if Config.IsSyncOnly && IsToolAvailable(ProgramRojo, &Config.Root) {
        RunStep("rojo sourcemap", &Style, &mut FailureCount, || GenerateSourcemap(&Config));
    }

    let ShouldInstallTools = !Config.IsSyncOnly && !Config.ShouldSkipInstall;
    if ShouldInstallTools {
        SetupToolchain(&Config, &Style, &mut FailureCount);
    }

    PrintSummary(&Config, &Style, FailureCount, &FormatDuration(StartedAt.elapsed()));

    if FailureCount > 0 {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}