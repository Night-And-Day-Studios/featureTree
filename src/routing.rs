use clap::ValueEnum;

const TAG_DELIMITER: char = '@';
const SERVER_TAG: &str = "server";
const CLIENT_TAG: &str = "client";
const SERVER_RULE_USE: &str = "serverScript";
const CLIENT_RULE_USE: &str = "clientScript";

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum ClientTarget {
	#[value(name = "starter-player-scripts")]
	StarterPlayerScripts,
	#[value(name = "replicated-first")]
	ReplicatedFirst,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScriptTarget {
	Shared,
	Server,
	Client,
}

impl ScriptTarget {
	pub fn syncRuleUse(self) -> Option<&'static str> {
		match self {
			ScriptTarget::Shared => None,
			ScriptTarget::Server => Some(SERVER_RULE_USE),
			ScriptTarget::Client => Some(CLIENT_RULE_USE),
		}
	}
}

#[derive(Debug, PartialEq, Eq)]
pub struct ParsedStem {
	pub baseName: String,
	pub target: ScriptTarget,
	pub warning: Option<String>,
}

pub fn parseStem(fileStem: &str) -> ParsedStem {
	let untagged = |warning: Option<String>| ParsedStem {
		baseName: fileStem.trim().to_string(),
		target: ScriptTarget::Shared,
		warning,
	};

	let Some((rawBaseName, rawTag)) = fileStem.rsplit_once(TAG_DELIMITER) else {
		return untagged(None);
	};

	let tag = rawTag.trim().to_ascii_lowercase();
	let target = match tag.as_str() {
		SERVER_TAG => ScriptTarget::Server,
		CLIENT_TAG => ScriptTarget::Client,
		_ => {
			return untagged(Some(format!(
				"unknown tag @{}, treating the file as untagged",
				rawTag.trim()
			)));
		}
	};

	let baseName = rawBaseName.trim().to_string();
	let warning = baseName
		.is_empty()
		.then(|| format!("missing a name before @{tag}, file ignored"));

	ParsedStem {
		baseName,
		target,
		warning,
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn parsed(fileStem: &str) -> (String, ScriptTarget) {
		let result = parseStem(fileStem);
		(result.baseName, result.target)
	}

	#[test]
	fn untaggedStemIsShared() {
		assert_eq!(parsed("combat"), ("combat".into(), ScriptTarget::Shared));
	}

	#[test]
	fn serverAndClientTagsAreStripped() {
		assert_eq!(parsed("combat@server"), ("combat".into(), ScriptTarget::Server));
		assert_eq!(parsed("hud@client"), ("hud".into(), ScriptTarget::Client));
	}

	#[test]
	fn whitespaceAndCaseAreTolerated() {
		assert_eq!(parsed("name@ client"), ("name".into(), ScriptTarget::Client));
		assert_eq!(parsed("name @server"), ("name".into(), ScriptTarget::Server));
		assert_eq!(parsed("name@CLIENT "), ("name".into(), ScriptTarget::Client));
	}

	#[test]
	fn lastDelimiterWins() {
		assert_eq!(parsed("a@b@server"), ("a@b".into(), ScriptTarget::Server));
	}

	#[test]
	fn unknownTagKeepsFullNameAndWarns() {
		let result = parseStem("name@foo");
		assert_eq!(result.baseName, "name@foo");
		assert_eq!(result.target, ScriptTarget::Shared);
		assert!(result.warning.is_some());
	}

	#[test]
	fn missingNameWarnsWithEmptyBase() {
		let result = parseStem("@server");
		assert!(result.baseName.is_empty());
		assert!(result.warning.is_some());
	}
}