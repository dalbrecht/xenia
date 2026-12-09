//! Local machine policy. The controller can reduce usage, never grant rights.
use serde::Serialize;
use serde_json::Value;
#[derive(Serialize)]
pub struct Policy {
    pub project_checkout: bool,
    pub setup_scripts: bool,
    pub containers: bool,
    /// Remote terminal sessions from the controller; off unless the machine's owner allows it.
    pub terminal: bool,
    pub runners: Vec<String>,
    pub projects: Vec<String>,
    pub max_workers: u64,
    pub platform: &'static str,
}
impl Policy {
    /// The machine's policy: `policy` in worker.json, with environment variables overriding it.
    pub fn load() -> Result<Self, String> {
        let saved = crate::enrollment::saved_policy()?;
        Self::from_sources(&|name| std::env::var(name).ok(), &saved)
    }

    /// This policy as worker.json's `policy` object, so a worker started without this
    /// process's environment (a service) enforces the same limits.
    pub fn to_saved(&self) -> Value {
        serde_json::json!({
            "allowed_projects": self.projects,
            "allow_project_checkout": self.project_checkout,
            "allow_setup_scripts": self.setup_scripts,
            "allow_containers": self.containers,
            "allow_terminal": self.terminal,
            "allow_codex": self.runners.iter().any(|r| r == "codex"),
            "allow_claude": self.runners.iter().any(|r| r == "claude"),
            "max_workers": self.max_workers,
        })
    }

    /// `env` reads an environment variable; `saved` is worker.json's `policy` object (or null).
    pub fn from_sources(
        env: &dyn Fn(&str) -> Option<String>,
        saved: &Value,
    ) -> Result<Self, String> {
        let enabled = |name: &str, key: &str, default: bool| -> Result<bool, String> {
            match env(name).as_deref() {
                Some("1") => Ok(true),
                Some("0") => Ok(false),
                Some(_) => Err(format!("{name} must be 0 or 1")),
                None => match &saved[key] {
                    Value::Null => Ok(default),
                    Value::Bool(b) => Ok(*b),
                    _ => Err(format!("worker.json policy.{key} must be true or false")),
                },
            }
        };
        let projects = match env("XENIA_ALLOWED_PROJECTS") {
            Some(list) => list
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect::<Vec<_>>(),
            None => match &saved["allowed_projects"] {
                Value::Null => Vec::new(),
                Value::Array(list) => list
                    .iter()
                    .map(|p| p.as_str().map(str::to_owned))
                    .collect::<Option<Vec<_>>>()
                    .ok_or("worker.json policy.allowed_projects must be a list of names")?,
                _ => {
                    return Err(
                        "worker.json policy.allowed_projects must be a list of names".into(),
                    )
                }
            },
        };
        if projects.len() > 128
            || projects
                .iter()
                .any(|p| !crate::component(p) || p.len() > 128)
        {
            return Err("Allowed projects must be comma-separated project directory names".into());
        }
        let mut runners = Vec::new();
        if enabled("XENIA_ALLOW_CODEX", "allow_codex", true)? {
            runners.push("codex".into());
        }
        if enabled("XENIA_ALLOW_CLAUDE", "allow_claude", true)? {
            runners.push("claude".into());
        }
        let max_workers = match env("XENIA_CAPACITY") {
            Some(raw) => raw.parse::<u64>().map_err(|_| "Invalid maximum workers")?,
            None => match &saved["max_workers"] {
                Value::Null => 1,
                v => v
                    .as_u64()
                    .ok_or("worker.json policy.max_workers must be a number")?,
            },
        };
        if !(1..=64).contains(&max_workers) {
            return Err("Maximum workers must be 1–64".into());
        }
        Ok(Self {
            project_checkout: enabled(
                "XENIA_ALLOW_PROJECT_CHECKOUT",
                "allow_project_checkout",
                false,
            )?,
            setup_scripts: enabled("XENIA_ALLOW_SETUP_SCRIPTS", "allow_setup_scripts", false)?,
            containers: enabled("XENIA_ALLOW_CONTAINERS", "allow_containers", false)?,
            terminal: enabled("XENIA_ALLOW_TERMINAL", "allow_terminal", false)?,
            runners,
            projects,
            max_workers,
            platform: std::env::consts::OS,
        })
    }
    pub fn project(&self, project: &str) -> Result<(), String> {
        if !self.projects.is_empty() && !self.projects.iter().any(|p| p == project) {
            return Err("This project is not allowed by the node's local policy".into());
        }
        Ok(())
    }
    pub fn environment(&self, project: &str, config: &Value, checkout: bool) -> Result<(), String> {
        self.project(project)?;
        if checkout && !self.project_checkout {
            return Err(
                "Automatic project checkouts are disabled in this node's desktop app".into(),
            );
        }
        if matches!(config["mode"].as_str(), Some("container" | "hybrid")) && !self.containers {
            return Err("Docker environments are disabled in this node's desktop app".into());
        }
        let key = if config["mode"] == "container" || self.platform != "windows" {
            "unix_setup"
        } else {
            "windows_setup"
        };
        if config[key].as_str().is_some_and(|s| !s.is_empty()) && !self.setup_scripts {
            return Err("Repository setup scripts are disabled in this node's desktop app".into());
        }
        Ok(())
    }
}
pub fn permits_reported(policy: &Value, project: &str, config: &Value) -> Result<(), String> {
    if policy["project_checkout"] != true {
        return Err("Enable automatic project checkouts in the node's desktop app first".into());
    }
    if let Some(projects) = policy["projects"].as_array() {
        if !projects.is_empty() && !projects.iter().any(|p| p == project) {
            return Err("Project is outside the node's locally allowed projects".into());
        }
    }
    if matches!(config["mode"].as_str(), Some("container" | "hybrid"))
        && policy["containers"] != true
    {
        return Err("Enable Docker environments in the node's desktop app first".into());
    }
    let key = if config["mode"] == "container" || policy["platform"] != "windows" {
        "unix_setup"
    } else {
        "windows_setup"
    };
    if config[key].as_str().is_some_and(|s| !s.is_empty()) && policy["setup_scripts"] != true {
        return Err("Enable setup scripts in the node's desktop app first".into());
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    fn policy() -> Policy {
        Policy {
            project_checkout: false,
            setup_scripts: false,
            containers: false,
            terminal: false,
            runners: vec!["codex".into()],
            projects: vec!["example".into()],
            max_workers: 1,
            platform: "windows",
        }
    }
    #[test]
    fn worker_json_sets_the_policy_and_environment_variables_override_it() {
        let saved = serde_json::json!({"allowed_projects":["monti","xenia"],"allow_project_checkout":true,"allow_codex":false,"max_workers":3});
        let none = |_: &str| None;
        let p = Policy::from_sources(&none, &saved).unwrap();
        assert_eq!(p.projects, vec!["monti", "xenia"]);
        assert!(p.project_checkout && !p.setup_scripts);
        assert_eq!(p.runners, vec!["claude"]);
        assert_eq!(p.max_workers, 3);
        let env = |k: &str| match k {
            "XENIA_ALLOWED_PROJECTS" => Some("monti".to_owned()),
            "XENIA_ALLOW_PROJECT_CHECKOUT" => Some("0".to_owned()),
            _ => None,
        };
        let p = Policy::from_sources(&env, &saved).unwrap();
        assert_eq!(p.projects, vec!["monti"]);
        assert!(!p.project_checkout);
        let defaults = Policy::from_sources(&none, &Value::Null).unwrap();
        assert!(defaults.projects.is_empty() && defaults.max_workers == 1);
        assert_eq!(defaults.runners, vec!["codex", "claude"]);
        for bad in [
            serde_json::json!({"allowed_projects":"monti"}),
            serde_json::json!({"allowed_projects":["../x"]}),
            serde_json::json!({"allow_containers":"yes"}),
            serde_json::json!({"max_workers":0}),
        ] {
            assert!(Policy::from_sources(&none, &bad).is_err(), "{bad}");
        }
    }
    #[test]
    fn local_denials() {
        let p = policy();
        let native = serde_json::json!({"mode":"native","windows_setup":""});
        assert!(p.environment("example", &native, false).is_ok());
        assert!(p.environment("other", &native, false).is_err());
        assert!(p.environment("example", &native, true).is_err());
        assert!(p
            .environment("example", &serde_json::json!({"mode":"container"}), false)
            .is_err());
        assert!(p
            .environment(
                "example",
                &serde_json::json!({"mode":"native","windows_setup":"setup.ps1"}),
                false
            )
            .is_err());
    }
}

pub fn validate_reported(value: &Value) -> Result<(), String> {
    for key in ["project_checkout", "setup_scripts", "containers"] {
        if !value[key].is_boolean() {
            return Err("Invalid local permission report".into());
        }
    }
    // Older workers do not report it; they never allow a terminal.
    if !(value["terminal"].is_null() || value["terminal"].is_boolean()) {
        return Err("Invalid local permission report".into());
    }
    if !matches!(
        value["platform"].as_str(),
        Some("windows" | "macos" | "linux")
    ) {
        return Err("Unsupported node platform".into());
    }
    let runners = value["runners"]
        .as_array()
        .ok_or("Invalid allowed runners")?;
    if runners.len() > 2
        || runners
            .iter()
            .any(|r| !matches!(r.as_str(), Some("codex" | "claude")))
    {
        return Err("Invalid allowed runners".into());
    }
    let projects = value["projects"]
        .as_array()
        .ok_or("Invalid allowed projects")?;
    if projects.len() > 128
        || projects.iter().any(|p| {
            p.as_str()
                .is_none_or(|p| !crate::component(p) || p.len() > 128)
        })
    {
        return Err("Invalid allowed projects".into());
    }
    if value["max_workers"]
        .as_u64()
        .is_none_or(|n| !(1..=64).contains(&n))
    {
        return Err("Invalid local maximum workers".into());
    }
    Ok(())
}
