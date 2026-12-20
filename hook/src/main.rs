//! `vibebuddy-hook codex` / `vibebuddy-hook claude`: reads the hook payload from stdin, minimizes it and
//! POSTs it to the local daemon; a missing daemon, invalid input or network failure all exit 0 silently, so it never
//! holds up the agent. The app copies it into the bin directory under Application Support and the hook config points
//! there (ADR-0005), so it doesn't depend on python3 and survives the app being moved. Where there is no app (Linux),
//! `vibebuddy-hook install` writes the hook config itself.

mod brief;
mod claude;
mod cli_agents;
mod codex;
mod filter;
mod install;
mod surface;

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::time::Duration;

use serde_json::{Map, Value};

const TIMEOUT: Duration = Duration::from_millis(500);

/// Posts `payload` and returns the daemon's answer, when it gave one that is JSON.
fn post_json(endpoint: &str, payload: &Map<String, Value>) -> std::io::Result<Option<Value>> {
    let rest = endpoint.strip_prefix("http://").unwrap_or(endpoint);
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let address: SocketAddr = host.parse().map_err(std::io::Error::other)?;
    let body = serde_json::to_vec(payload)?;
    let mut stream = TcpStream::connect_timeout(&address, TIMEOUT)?;
    stream.set_write_timeout(Some(TIMEOUT))?;
    stream.set_read_timeout(Some(TIMEOUT))?;
    let request = format!(
        "POST /{path} HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(request.as_bytes())?;
    stream.write_all(&body)?;
    let mut answer = Vec::new();
    let _ = stream.take(4096).read_to_end(&mut answer);
    Ok(answer_body(&answer))
}

/// The JSON body of an HTTP answer; None when there is none or it isn't JSON.
fn answer_body(answer: &[u8]) -> Option<Value> {
    let text = std::str::from_utf8(answer).ok()?;
    let (_, body) = text.split_once("\r\n\r\n")?;
    serde_json::from_str(body.trim()).ok()
}

fn log_dir() -> Option<PathBuf> {
    if cfg!(windows) {
        return std::env::var_os("LOCALAPPDATA").map(PathBuf::from).filter(|dir| dir.is_absolute()).map(|dir| dir.join("VibeBuddy"));
    }
    let home = std::env::home_dir();
    if cfg!(target_os = "macos") {
        return home.map(|home| home.join("Library/Logs/VibeBuddy"));
    }
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .or_else(|| home.map(|home| home.join(".local/state")))
        .map(|dir| dir.join("vibebuddy"))
}

fn main() {
    let agent = std::env::args().nth(1).unwrap_or_default();
    // Setting up the agents where there is no app to do it, and the Linux app's Agents tab:
    // `install|uninstall [agent]`, `status`, and `plan install|uninstall <agent>` (the change, unwritten).
    let setup = match agent.as_str() {
        "install" | "uninstall" => Some(install::run(agent == "install", std::env::args().nth(2).as_deref())),
        "status" => Some(install::status().map(|json| println!("{json}"))),
        "plan" => Some(match (std::env::args().nth(2).as_deref(), std::env::args().nth(3)) {
            (Some(action @ ("install" | "uninstall")), Some(target)) => {
                install::preview(action == "install", &target).map(|json| println!("{json}"))
            }
            _ => Err("usage: vibebuddy-hook plan install|uninstall <agent>".to_owned()),
        }),
        _ => None,
    };
    if let Some(result) = setup {
        if let Err(error) = result {
            eprintln!("vibebuddy-hook: {error}");
            std::process::exit(1);
        }
        return;
    }
    // `vibebuddy-hook agent-file opencode [hook path]`: prints what VibeBuddy owns in that agent's config (the whole
    // file, or for Antigravity the value of its key), for the Mac app to show and write. The hook path defaults to this binary.
    if agent == "agent-file" {
        let mut args = std::env::args().skip(2);
        let Some(target) = args.next().as_deref().and_then(cli_agents::Agent::from_argument) else {
            eprintln!("usage: vibebuddy-hook agent-file opencode|copilot|pi|antigravity [hook path]");
            std::process::exit(2);
        };
        let hook = args.next().or_else(|| std::env::current_exe().ok().map(|path| path.display().to_string()));
        print!("{}", target.file_contents(&hook.unwrap_or_default()));
        return;
    }
    // Antigravity reads the answer to a tool event as its decision, and an empty one blocks the tool: answer first.
    if agent == "antigravity" {
        let event = std::env::args().nth(2).unwrap_or_default();
        println!("{}", cli_agents::antigravity_answer(&event));
        let _ = std::io::stdout().flush();
    }
    let mut input = String::new();
    if std::io::stdin().read_to_string(&mut input).is_err() {
        return;
    }
    let Ok(source) = serde_json::from_str::<Value>(&input) else {
        return;
    };
    let (endpoint, payload) = match agent.as_str() {
        "codex" => {
            let Some(payload) = codex::sanitized_payload(&source) else {
                return;
            };
            if let Some(log_dir) = log_dir() {
                codex::trace(&source, &payload, &log_dir);
            }
            (codex::ENDPOINT, payload)
        }
        "claude" => match claude::sanitized_payload(&source) {
            Some(payload) => (claude::ENDPOINT, payload),
            None => return,
        },
        "opencode" | "pi" => {
            let plugin = cli_agents::Agent::from_argument(&agent).expect("a plugin agent");
            match cli_agents::plugin_payload(plugin, &source) {
                Some(payload) => (cli_agents::ENDPOINT, payload),
                None => return,
            }
        }
        "copilot" => match std::env::args().nth(2).and_then(|event| cli_agents::copilot_payload(&event, &source)) {
            Some(payload) => (cli_agents::ENDPOINT, payload),
            None => return,
        },
        "antigravity" => match std::env::args().nth(2).and_then(|event| cli_agents::antigravity_payload(&event, &source)) {
            Some(payload) => (cli_agents::ENDPOINT, payload),
            None => return,
        },
        _ => {
            eprintln!("usage: vibebuddy-hook codex|claude|opencode|copilot|pi|antigravity <event>  (reads the hook payload from stdin)");
            eprintln!("       vibebuddy-hook agent-file opencode|copilot|pi|antigravity [hook path]  (prints what VibeBuddy owns there)");
            eprintln!("       vibebuddy-hook install|uninstall  (adds or removes the hooks, where there is no app)");
            return;
        }
    };
    let answer = post_json(endpoint, &payload).ok().flatten();
    // Only when the daemon asks: the user turned spoken briefs on and the box can play them (docs/briefs.md).
    if answer.as_ref().and_then(|answer| answer.get("brief")).and_then(Value::as_bool) == Some(true)
        && let Some(brief) = brief::payload(&agent, &source)
    {
        let _ = post_json(brief::ENDPOINT, &brief);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_daemons_answer_is_read_from_the_http_response() {
        let answer = b"HTTP/1.1 202 Accepted\r\ncontent-type: application/json\r\ncontent-length: 43\r\n\r\n{\"accepted\":true,\"message\":\"\",\"brief\":true}";
        assert_eq!(answer_body(answer).unwrap()["brief"], true);
        assert!(answer_body(b"HTTP/1.1 202 Accepted\r\n\r\n").is_none());
        assert!(answer_body(b"").is_none());
    }
}
