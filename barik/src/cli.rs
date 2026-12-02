//! `barik trigger <event>`, `barik reload` and `barik zen [on|off]`: the app binary run with
//! arguments posts a distributed notification to the running bar and exits. Scripts and window
//! manager hooks use it to make the bar refresh now instead of on its next poll.

pub const TRIGGER: &str = "com.ekvedaras.barik.trigger";
pub const RELOAD: &str = "com.ekvedaras.barik.reload";
pub const ZEN: &str = "com.ekvedaras.barik.zen";

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Trigger(String),
    Reload,
    /// `None` toggles.
    Zen(Option<ZenState>),
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum ZenState {
    On,
    Off,
}

impl ZenState {
    pub fn as_str(self) -> &'static str {
        match self {
            ZenState::On => "on",
            ZenState::Off => "off",
        }
    }

    pub fn parse(s: &str) -> Option<ZenState> {
        match s {
            "on" => Some(ZenState::On),
            "off" => Some(ZenState::Off),
            _ => None,
        }
    }
}

impl Command {
    /// (notification name, object)
    pub fn notification(&self) -> (&'static str, Option<&str>) {
        match self {
            Command::Trigger(event) => (TRIGGER, Some(event)),
            Command::Reload => (RELOAD, None),
            Command::Zen(state) => (ZEN, state.map(ZenState::as_str)),
        }
    }
}

/// `Ok(None)`: no CLI command, start the bar. `Err`: the usage line to print.
pub fn parse(args: &[String]) -> Result<Option<Command>, &'static str> {
    let rest: Vec<&str> = args.iter().skip(1).map(String::as_str).collect();
    match rest.as_slice() {
        ["trigger", event] if !event.is_empty() => Ok(Some(Command::Trigger((*event).to_owned()))),
        ["trigger", ..] => Err("usage: barik trigger <event>"),
        ["reload"] => Ok(Some(Command::Reload)),
        ["zen"] => Ok(Some(Command::Zen(None))),
        ["zen", state] => {
            ZenState::parse(state).map(|s| Some(Command::Zen(Some(s)))).ok_or("usage: barik zen [on|off]")
        }
        ["zen", ..] => Err("usage: barik zen [on|off]"),
        _ => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Vec<String> {
        std::iter::once("Barik").chain(a.iter().copied()).map(String::from).collect()
    }

    #[test]
    fn commands() {
        assert_eq!(
            parse(&args(&["trigger", "github_prs_change"])),
            Ok(Some(Command::Trigger("github_prs_change".into())))
        );
        assert_eq!(parse(&args(&["reload"])), Ok(Some(Command::Reload)));
        assert_eq!(parse(&args(&["zen"])), Ok(Some(Command::Zen(None))));
        assert_eq!(parse(&args(&["zen", "on"])), Ok(Some(Command::Zen(Some(ZenState::On)))));
        assert_eq!(parse(&args(&["zen", "off"])), Ok(Some(Command::Zen(Some(ZenState::Off)))));
    }

    #[test]
    fn no_arguments_or_launch_services_arguments_start_the_bar() {
        assert_eq!(parse(&args(&[])), Ok(None));
        assert_eq!(parse(&args(&["-psn_0_12345"])), Ok(None));
    }

    #[test]
    fn bad_arguments_give_usage() {
        assert_eq!(parse(&args(&["trigger"])), Err("usage: barik trigger <event>"));
        assert_eq!(parse(&args(&["trigger", ""])), Err("usage: barik trigger <event>"));
        assert_eq!(parse(&args(&["trigger", "a", "b"])), Err("usage: barik trigger <event>"));
        assert_eq!(parse(&args(&["zen", "maybe"])), Err("usage: barik zen [on|off]"));
    }

    #[test]
    fn notifications() {
        assert_eq!(Command::Trigger("x".into()).notification(), (TRIGGER, Some("x")));
        assert_eq!(Command::Reload.notification(), (RELOAD, None));
        assert_eq!(Command::Zen(None).notification(), (ZEN, None));
        assert_eq!(Command::Zen(Some(ZenState::Off)).notification(), (ZEN, Some("off")));
    }
}
