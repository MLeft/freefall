//! Freefall client for Windows.
//!
//! The session, protocol, safety and privacy rules come from
//! `freefall-client-core`. This crate adds the Windows backends:
//!
//! - capture: Windows.Graphics.Capture. Full screen (the default): one
//!   monitor item. Private mode (opt-in): one item per top-level window of
//!   the bound process (pid plus creation time), composited on black; no
//!   window, no frame ([`frame`], [`winlist`], `win::capture`).
//! - accessibility: UI Automation, one cache request on the target's own
//!   windows; password fields are never read, only listed by role and frame
//!   and focused by element ([`uia`], `win::ax`).
//! - input: UIA patterns (Invoke, Toggle, Select, Value, SetFocus) for
//!   element lines and posted window messages for raw lines in background
//!   mode, never moving the pointer ([`background`]); SendInput tagged with
//!   EVENT_TAG only in drive mode, refused while a modifier is held ([`keys`]).
//! - user monitor: low-level keyboard and mouse hooks; Esc twice stops
//!   everything, user input takes over ([`hooks`], `win::monitor`).
//!
//! Everything that decides something is OS-neutral and tested on any OS.
//! The `win` module only calls the Windows APIs and is compiled on Windows
//! (checked from a Mac with `make check-windows`).

pub mod audio;
pub mod background;
pub mod brain;
pub mod frame;
pub mod hooks;
pub mod keys;
pub mod live;
pub mod uia;
pub mod winlist;

#[cfg(windows)]
pub mod win;

use freefall_client_core::consent::Gate;
use freefall_client_core::fakes;
use freefall_client_core::protocol::Mode;
use freefall_client_core::runner::{self, Args, FAKE_TARGET, RunHooks};

pub const CLIENT_NAME: &str = concat!(
    "freefall-windows/",
    env!("CARGO_PKG_VERSION_MAJOR"),
    ".",
    env!("CARGO_PKG_VERSION_MINOR")
);

/// Shown before the first frame: what is shared, with whom, and how to stop.
pub fn disclosure(a: &Args) -> String {
    let what = match &a.private {
        Some(name) => format!("only the windows of {name} (Private mode)"),
        None => "your full screen (display 1)".into(),
    };
    format!(
        "Freefall is sharing {what} with the brain at {} until this run ends. \
         Windows draws a yellow border around what is shared. Press Esc twice to stop everything. \
         Esc twice may not reach Freefall while a window running as administrator has focus; \
         click another window first, or close this terminal to stop.",
        a.brain
    )
}

/// The binary: `--fake` runs the fake backends on any OS; otherwise the real
/// Windows backends (Windows only).
pub fn main() -> i32 {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (flags, rest) = match split_windows_flags(&args) {
        Ok(parsed) => parsed,
        Err(e) => {
            eprintln!("{e}\n{WINDOWS_USAGE}");
            return 2;
        }
    };
    let a = match runner::parse_args(&rest) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            if e.starts_with("usage:") || e.contains("\nusage:") {
                eprintln!("{WINDOWS_USAGE}");
            }
            return 2;
        }
    };
    let print = |line: String| println!("{line}");
    if let Err(e) = validate_live(&a, &flags) {
        eprintln!("{e}");
        return 2;
    }
    let result = if flags.live {
        run_live_session(&a, &flags, print)
    } else if a.fake {
        // --fake never starts a brain: it is the Start menu entry's check
        // for one that already answers.
        let backends = fakes::backends(a.private.as_ref().map(|_| FAKE_TARGET)).0;
        runner::run_with_output(CLIENT_NAME, &a, backends, RunHooks::fake(), print).map_err(explain)
    } else {
        run_real(&a, print)
    };
    runner::exit_code(result)
}

/// Flags only the Windows client takes, taken out of the arguments before the
/// shared parser reads the rest.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct WindowsFlags {
    /// Keep one Live session open: microphone and screen in, the Live agent acts.
    pub live: bool,
    /// Live model for `--live` (the brain's configured one when unset).
    pub live_provider: Option<String>,
    /// `--seconds` was given (Live runs until stopped, so it is refused there).
    pub seconds_given: bool,
}

pub const WINDOWS_USAGE: &str = "Windows only: --live [--live-provider SPEC] keeps a hands-free Live session open \
     (microphone + screen, text transcripts) until you stop it (background mode needs --private)";

/// Take the Windows-only flags out of `args` (a value of another flag, such as
/// `--text --live`, stays a value).
pub fn split_windows_flags(args: &[String]) -> Result<(WindowsFlags, Vec<String>), String> {
    const TAKES_VALUE: [&str; 6] = [
        "--brain",
        "--text",
        "--mode",
        "--private",
        "--seconds",
        "--live-provider",
    ];
    let mut flags = WindowsFlags::default();
    let mut rest = Vec::new();
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--live" => flags.live = true,
            "--live-provider" => {
                let value = it.next().ok_or("--live-provider needs a value")?;
                if value.trim().is_empty() || value.starts_with("--") {
                    return Err("--live-provider needs a provider such as qwen:qwen3.8-omni-flash-realtime".into());
                }
                flags.live_provider = Some(value.clone());
            }
            flag => {
                if flag == "--seconds" {
                    flags.seconds_given = true;
                }
                rest.push(arg.clone());
                if TAKES_VALUE.contains(&flag)
                    && let Some(value) = it.next()
                {
                    rest.push(value.clone());
                }
            }
        }
    }
    Ok((flags, rest))
}

/// Refuse Live flag combinations that make no sense, before anything is
/// captured. Drive mode is refused earlier by the shared parser.
pub fn validate_live(a: &Args, flags: &WindowsFlags) -> Result<(), String> {
    if !flags.live {
        return match flags.live_provider {
            Some(_) => Err("--live-provider needs --live".into()),
            None => Ok(()),
        };
    }
    if a.text.is_some() {
        return Err("--live and --text are different kinds of session; use one".into());
    }
    if flags.seconds_given {
        return Err("--live runs until you stop it (Esc twice); --seconds does not apply".into());
    }
    if a.mode == Mode::Background && a.private.is_none() {
        return Err("--live in background mode acts in one app only: add --private APP".into());
    }
    Ok(())
}

/// The provider spec sent in `live.start`. `fake-live` is shorthand for the
/// brain's offline scripted provider.
pub fn live_provider_spec(flags: &WindowsFlags) -> Option<String> {
    flags.live_provider.as_ref().map(|p| match p.as_str() {
        "fake-live" => "fake:fixture".to_string(),
        other => other.to_string(),
    })
}

/// What a real Live session shares, shown before anything is captured.
pub fn live_disclosure(a: &Args, provider: Option<&str>) -> String {
    let screen = match &a.private {
        Some(name) => format!("only the windows of {name} (Private mode)"),
        None => "your full screen (display 1)".into(),
    };
    let model = match provider {
        Some(p) => format!("the Live model {p}"),
        None => "the Live model the brain is configured with".into(),
    };
    format!(
        "Live mode keeps the microphone open and shares {screen} with the brain at {} until you stop it. \
         The brain may forward your voice and the screen to {model}, and screenshots to its configured \
         grounding and decision models. What you say is shown here as transcript lines. \
         Actions run in {} mode. Press Esc twice to stop (closing this terminal also ends it).",
        a.brain,
        a.mode.as_str()
    )
}

/// Ask on the terminal. Anything but an explicit yes, no terminal, or end of
/// input is a no, because a microphone must never open without one.
pub fn confirm_live(
    interactive: bool,
    read_line: impl FnOnce() -> Option<String>,
    mut write: impl FnMut(&str),
) -> Result<(), String> {
    if !interactive {
        return Err("Live mode asks for your yes on a terminal, and none is attached".into());
    }
    write("Start Live mode? [y/N] ");
    match read_line().map(|l| l.trim().to_ascii_lowercase()) {
        Some(answer) if answer == "y" || answer == "yes" => Ok(()),
        _ => Err("Live mode not started".into()),
    }
}

type MicStart = Box<dyn FnOnce() -> Result<Box<dyn audio::AudioSource>, String>>;

/// `--live`: one persistent Live session until a stop.
pub fn run_live_session(a: &Args, flags: &WindowsFlags, mut output: impl FnMut(String)) -> Result<(), String> {
    validate_live(a, flags)?;
    let provider = live_provider_spec(flags);
    if a.fake {
        let backends = fakes::backends(a.private.as_ref().map(|_| FAKE_TARGET)).0;
        let mut hooks = RunHooks::fake();
        let mic: MicStart =
            Box::new(|| Ok(Box::new(audio::SyntheticMic::utterances(300, 400, 2)) as Box<dyn audio::AudioSource>));
        let mut c = runner::connect_client(CLIENT_NAME, a, backends, &mut hooks, true)?;
        let created = c.start(std::time::Duration::from_secs(5))?;
        output(format!("session {} with {}", created.session, created.brain));
        let result = live::run_live(&mut c, provider, mic, live::LiveTimings::default(), &mut output);
        let released = c.release_input();
        if !released.is_empty() {
            output(format!("released: {}", released.join(", ")));
        }
        return result;
    }
    #[cfg(windows)]
    {
        run_real_live(a, provider, output)
    }
    #[cfg(not(windows))]
    {
        let _ = (&provider, &mut output);
        Err("the real Windows backends run on Windows only; use --fake here".into())
    }
}

#[cfg(windows)]
fn run_real_live(a: &Args, provider: Option<String>, mut output: impl FnMut(String)) -> Result<(), String> {
    // Refuse a brain that is not on this machine before anything is asked or opened.
    freefall_client_core::transport::loopback_addr(&a.brain)?;
    let exe = std::env::current_exe().unwrap_or_default();
    let ensured = brain::ensure(&a.brain, &exe, brain::START_WAIT)?;
    let mut started = ensured.started;
    if let Some(b) = &started {
        for note in b.notes() {
            eprintln!("brain: {note}");
        }
    }
    let a = &Args {
        brain: ensured.url,
        ..a.clone()
    };
    let owner_token = ensured.owner_token;
    let result = real_live(a, owner_token, provider, &mut output);
    match &mut started {
        Some(b) => result.map_err(|e| match b.exited() {
            Some(why) => format!("{e}\n{why}"),
            None => e,
        }),
        None => result.map_err(explain),
    }
}

#[cfg(windows)]
fn real_live(
    a: &Args,
    owner_token: Option<String>,
    provider: Option<String>,
    output: &mut impl FnMut(String),
) -> Result<(), String> {
    use std::io::{IsTerminal, Write};
    eprintln!("{}", live_disclosure(a, provider.as_deref()));
    if !a.yes {
        confirm_live(
            // Both: the disclosure and the question go to stderr, the answer comes from stdin.
            std::io::stdin().is_terminal() && std::io::stderr().is_terminal(),
            || {
                let mut line = String::new();
                match std::io::stdin().read_line(&mut line) {
                    Ok(0) | Err(_) => None,
                    Ok(_) => Some(line),
                }
            },
            |prompt| {
                eprint!("{prompt}");
                let _ = std::io::stderr().flush();
            },
        )?;
    }
    win::init()?;
    let target = a.private.as_deref().map(win::find_target).transpose()?;
    let backends = win::backends(target, a.mode == Mode::Background)?;
    let monitor = win::monitor::Monitor::start()?;
    let mut hooks = RunHooks {
        // Unused without --private (full screen binds nothing).
        target: target.unwrap_or(FAKE_TARGET),
        // The session owns the monitor; the hooks come off when it ends.
        user_events: Box::new(move || monitor.drain()),
        // The typed yes above is this run's consent.
        consent: None,
        owner_token,
    };
    let mut c = runner::connect_client(CLIENT_NAME, a, backends, &mut hooks, true)?;
    let created = c.start(std::time::Duration::from_secs(5))?;
    output(format!("session {} with {}", created.session, created.brain));
    output(freefall_client_core::disclosure::line(
        &created,
        &freefall_client_core::disclosure::env_base_url,
    ));
    let mic: MicStart = Box::new(audio::start_mic);
    let result = live::run_live(&mut c, provider, mic, live::LiveTimings::default(), &mut *output);
    let released = c.release_input();
    if !released.is_empty() {
        output(format!("released: {}", released.join(", ")));
    }
    result
}

/// A real run, with the bundled brain started first when none listens
/// (public #1213), before anything is shared.
fn run_real(a: &Args, print: impl FnMut(String)) -> Result<(), String> {
    let exe = std::env::current_exe().unwrap_or_default();
    let ensured = brain::ensure(&a.brain, &exe, brain::START_WAIT)?;
    let mut started = ensured.started;
    if let Some(b) = &started {
        for note in b.notes() {
            eprintln!("brain: {note}");
        }
    }
    // The brain may listen on the next free port (another program held the asked one).
    let a = &Args {
        brain: ensured.url,
        ..a.clone()
    };
    let owner_token = ensured.owner_token;
    // A run without --text only checks the connection: no capture backend,
    // no input hooks; the fake ones stand in and no frame is sent. It still
    // proves the token of the brain this run started.
    let result = if a.text.is_none() {
        let backends = fakes::backends(None).0;
        let hooks = RunHooks {
            owner_token,
            ..RunHooks::fake()
        };
        runner::run_with_output(CLIENT_NAME, a, backends, hooks, print)
    } else {
        real(a, owner_token, print)
    };
    match &mut started {
        // The brain this run started: if it died, its own output says why.
        Some(b) => result.map_err(|e| match b.exited() {
            Some(why) => format!("{e}\n{why}"),
            None => e,
        }),
        None => result.map_err(explain),
    }
}

/// "cannot reach the brain" alone does not say what to do: add how to start
/// one. Only for a brain this run did not start.
pub fn explain(error: String) -> String {
    if error.starts_with("cannot reach the brain:") {
        format!("{error}\n{}", brain::START_HINT)
    } else {
        error
    }
}

#[cfg(windows)]
fn real(a: &Args, owner_token: Option<String>, output: impl FnMut(String)) -> Result<(), String> {
    win::init()?;
    let target = a.private.as_deref().map(win::find_target).transpose()?;
    let backends = win::backends(target, a.mode == freefall_client_core::protocol::Mode::Background)?;
    let monitor = win::monitor::Monitor::start()?;
    let hooks = RunHooks {
        // Unused without --private (full screen binds nothing).
        target: target.unwrap_or(FAKE_TARGET),
        // The session owns the monitor; the hooks come off when it ends.
        user_events: Box::new(move || monitor.drain()),
        // What is shared, printed once the user said yes.
        consent: Some(Gate::terminal(a.yes).sharing(disclosure(a))),
        owner_token,
    };
    runner::run_with_output(CLIENT_NAME, a, backends, hooks, output)
}

#[cfg(not(windows))]
fn real(a: &Args, owner_token: Option<String>, _: impl FnMut(String)) -> Result<(), String> {
    let _ = RunHooks {
        target: FAKE_TARGET,
        user_events: Box::new(Vec::new),
        consent: Some(Gate::terminal(a.yes)),
        owner_token,
    };
    Err("the real Windows backends run on Windows only; use --fake here".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_name_reports_the_package_release() {
        let release = CLIENT_NAME.strip_prefix("freefall-windows/").unwrap();
        assert!(release.split('.').eq(env!("CARGO_PKG_VERSION").split('.').take(2)));
    }

    #[test]
    fn the_disclosure_names_what_is_shared() {
        let full = runner::parse_args(&["--fake".to_string()]).unwrap();
        assert!(disclosure(&full).contains("full screen"));
        assert!(disclosure(&full).contains("Esc twice"));
        assert!(
            disclosure(&full).contains("running as administrator has focus"),
            "the hooks' known gap is said"
        );
        let private = runner::parse_args(&["--private".to_string(), "notepad".to_string()]).unwrap();
        assert!(disclosure(&private).contains("only the windows of notepad"));
    }

    #[test]
    fn a_refused_brain_says_how_to_start_one() {
        let refused = "cannot reach the brain: connection refused (os error 10061)".to_string();
        let explained = explain(refused.clone());
        assert!(explained.starts_with(&refused));
        assert!(explained.contains("freefall-brain.cmd"), "{explained}");
        assert!(explained.contains("--port"), "{explained}");
        let other = "handshake failed: bad response".to_string();
        assert_eq!(explain(other.clone()), other);
    }

    #[test]
    fn real_backends_say_where_they_run() {
        #[cfg(not(windows))]
        assert!(
            real(&runner::parse_args(&[]).unwrap(), None, |_| {})
                .unwrap_err()
                .contains("Windows only")
        );
    }

    fn argv(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    fn live_args(a: &[&str]) -> Result<(Args, WindowsFlags), String> {
        let (flags, rest) = split_windows_flags(&argv(a))?;
        let args = runner::parse_args(&rest)?;
        validate_live(&args, &flags)?;
        Ok((args, flags))
    }

    #[test]
    fn parses_live_flags_and_keeps_flag_like_values() {
        let (flags, rest) =
            split_windows_flags(&argv(&["--live", "--live-provider", "gemini-live:x", "--fake"])).unwrap();
        assert!(flags.live && !flags.seconds_given);
        assert_eq!(flags.live_provider.as_deref(), Some("gemini-live:x"));
        assert_eq!(rest, argv(&["--fake"]));
        // A value that looks like a flag stays a value of its own flag.
        let (flags, rest) = split_windows_flags(&argv(&["--text", "--live"])).unwrap();
        assert!(!flags.live);
        assert_eq!(rest, argv(&["--text", "--live"]));
        assert!(split_windows_flags(&argv(&["--live-provider"])).is_err());
        assert!(split_windows_flags(&argv(&["--live-provider", "--fake"])).is_err());
        let (flags, _) = split_windows_flags(&argv(&["--seconds", "5"])).unwrap();
        assert!(flags.seconds_given);
    }

    #[test]
    fn live_refuses_flag_combinations_that_make_no_sense() {
        assert!(live_args(&["--live", "--fake"]).is_ok());
        assert!(live_args(&["--live", "--mode", "guide"]).is_ok());
        assert!(live_args(&["--live", "--mode", "background", "--private", "notepad"]).is_ok());
        assert!(live_args(&["--live", "--text", "hi"]).unwrap_err().contains("--text"));
        assert!(
            live_args(&["--live", "--seconds", "5"])
                .unwrap_err()
                .contains("--seconds")
        );
        assert!(
            live_args(&["--live", "--mode", "background"])
                .unwrap_err()
                .contains("--private")
        );
        assert!(live_args(&["--live", "--mode", "drive"]).unwrap_err().contains("drive"));
        assert!(
            live_args(&["--live-provider", "x"])
                .unwrap_err()
                .contains("needs --live")
        );
        // Without --live nothing changes.
        assert!(live_args(&["--text", "hi", "--fake"]).is_ok());
    }

    #[test]
    fn fake_live_is_the_scripted_offline_provider() {
        let flags = |p: Option<&str>| WindowsFlags {
            live: true,
            live_provider: p.map(str::to_string),
            ..WindowsFlags::default()
        };
        assert_eq!(
            live_provider_spec(&flags(Some("fake-live"))).as_deref(),
            Some("fake:fixture")
        );
        assert_eq!(
            live_provider_spec(&flags(Some("gemini-live:m"))).as_deref(),
            Some("gemini-live:m")
        );
        assert_eq!(live_provider_spec(&flags(None)), None);
    }

    #[test]
    fn live_needs_an_explicit_yes_on_a_terminal() {
        let ask = |interactive: bool, answer: Option<&str>| {
            let mut shown = String::new();
            let r = confirm_live(interactive, || answer.map(str::to_string), |p| shown.push_str(p));
            (r, shown)
        };
        assert!(ask(true, Some("y\n")).0.is_ok());
        assert!(ask(true, Some(" YES ")).0.is_ok());
        for no in [Some("n"), Some(""), Some("yess"), Some("sure"), None] {
            assert!(ask(true, no).0.is_err(), "{no:?}");
        }
        let (r, shown) = ask(false, Some("y"));
        assert!(r.unwrap_err().contains("terminal"), "no terminal means no");
        assert!(shown.is_empty(), "nothing is asked when it cannot be answered");
        let a = runner::parse_args(&argv(&["--private", "notepad"])).unwrap();
        let text = live_disclosure(&a, Some("qwen:qwen3.8-omni-flash-realtime"));
        assert!(text.contains("microphone") && text.contains("notepad") && text.contains("Esc twice"));
        assert!(text.contains("qwen:qwen3.8-omni-flash-realtime") && text.contains("transcript"));
    }
}
