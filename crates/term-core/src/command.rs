/// A namespaced command: `layout.toggle sidebar`, `theme.set nord`.
/// Keys, `termctl` and scripts all produce the same `Command`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Command {
    pub name: String,
    pub args: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandSpec {
    pub name: &'static str,
    pub help: &'static str,
}

impl Command {
    pub fn new(name: impl Into<String>, args: Vec<String>) -> Self {
        Self {
            name: name.into(),
            args,
        }
    }

    /// Whitespace-separated; the name must be `namespace.action`.
    pub fn parse(s: &str) -> Option<Command> {
        let mut it = s.split_whitespace();
        let name = it.next()?;
        let (ns, action) = name.split_once('.')?;
        if ns.is_empty() || action.is_empty() {
            return None;
        }
        Some(Command::new(name, it.map(str::to_owned).collect()))
    }

    pub fn namespace(&self) -> &str {
        self.name.split_once('.').map_or("", |(ns, _)| ns)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_name_and_args() {
        let c = Command::parse("  layout.toggle   sidebar ").unwrap();
        assert_eq!(c.name, "layout.toggle");
        assert_eq!(c.args, ["sidebar"]);
        assert_eq!(c.namespace(), "layout");
    }

    #[test]
    fn rejects_names_without_namespace() {
        assert!(Command::parse("toggle sidebar").is_none());
        assert!(Command::parse(".x").is_none());
        assert!(Command::parse("").is_none());
    }
}
