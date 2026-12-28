//! `steward mcp` (the tools for agents, on stdio) and `steward root`
//! (the one thing pkexec runs).

use crate::out;
use anyhow::{Result, bail};
use steward::config::Config;
use steward::paths::Paths;
use steward::prune::mcp::Server;
use steward::prune::mcp::tools::Machine;
use steward::prune::places::Places;

/// The most verbs one root call takes.
const MAX_VERBS: usize = 32;

/// `steward mcp`.
pub fn mcp(args: &[String]) -> Result<()> {
    if !args.is_empty() {
        bail!("mcp takes no arguments; an agent runs it and talks to it on stdio");
    }
    let paths = Paths::from_process()?;
    let mut machine = Machine {
        places: Places::from_process()?,
        config: Config::load(&paths.config_file())?.prune,
    };
    let mut server = Server::new(&mut machine);
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    server.serve(&mut stdin.lock(), &mut stdout.lock())?;
    Ok(())
}

/// The verbs of `VERB ARGS... [-- VERB ARGS...]`.
fn verbs(args: &[String]) -> Result<Vec<(String, Vec<String>)>> {
    let mut verbs = Vec::new();
    for group in args.split(|arg| arg == "--") {
        let Some((verb, rest)) = group.split_first() else {
            bail!("usage: steward root VERB ARGS... [-- VERB ARGS...]");
        };
        verbs.push((verb.clone(), rest.to_vec()));
        if verbs.len() > MAX_VERBS {
            bail!("at most {MAX_VERBS} verbs at a time");
        }
    }
    Ok(verbs)
}

/// `steward root VERB ARGS... [-- VERB ARGS...]`: run by pkexec, it does
/// sweep's fixed root verbs and nothing else, and prints what each did.
pub fn root(args: &[String]) -> Result<()> {
    let verbs = verbs(args)?;
    let outcomes = sweep::run_root(&verbs);
    Ok(out::line(serde_json::to_string(&outcomes)?)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str) -> Vec<String> {
        text.split(' ').map(str::to_owned).collect()
    }

    #[test]
    fn root_verbs_are_split_at_double_dashes() {
        let parsed = verbs(&words("pacman-cache 3 -- remove-packages a b -- trim")).unwrap();
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed[1], ("remove-packages".to_owned(), words("a b")));
        assert_eq!(parsed[2], ("trim".to_owned(), Vec::new()));
        assert!(verbs(&words("trim -- -- dns-flush")).is_err());
        assert!(verbs(&[]).is_err());
    }
}
