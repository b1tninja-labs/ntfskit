//! Hand-written argument parsing: no third-party crate.

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::PathBuf;

use crate::Failure;
use crate::source::{PartSel, Selector};

/// The default cap on one file written by `cat` or `extract`.
pub const DEFAULT_MAX: u64 = 64 * 1024 * 1024;
/// The default cap on the bytes `extract` writes in all.
pub const DEFAULT_MAX_TOTAL: u64 = 1024 * 1024 * 1024;
/// The default cap on the files and directories `extract` creates.
pub const DEFAULT_MAX_FILES: u64 = 100_000;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Info,
    Ls,
    Stat,
    Cat,
    Extract,
}

impl Command {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Ls => "ls",
            Self::Stat => "stat",
            Self::Cat => "cat",
            Self::Extract => "extract",
        }
    }

    fn allows(self, option: &str) -> bool {
        match option {
            "--offset" | "--vhdx" | "--partition" => true,
            "--length" => self == Self::Info,
            "--json" => self != Self::Cat,
            "--stream" => self == Self::Cat,
            "--max" => matches!(self, Self::Cat | Self::Extract),
            "--max-total" | "--max-files" | "--force" | "--streams" => self == Self::Extract,
            _ => false,
        }
    }

    /// Positional arguments besides the image: the path, and for `extract` the output directory.
    const fn positionals(self) -> usize {
        match self {
            Self::Info => 0,
            Self::Ls | Self::Stat | Self::Cat => 1,
            Self::Extract => 2,
        }
    }
}

pub struct Parsed {
    pub command: Command,
    pub selector: Selector,
    pub path: String,
    pub outdir: PathBuf,
    pub json: bool,
    pub force: bool,
    pub streams: bool,
    /// The `--stream` name as UTF-16 units; empty names the unnamed stream.
    pub stream: Vec<u16>,
    pub max: u64,
    pub max_total: u64,
    pub max_files: u64,
}

/// What the command line asks for.
pub enum Request {
    Help,
    Version,
    Run(Box<Parsed>),
}

fn number(option: &str, value: &str) -> Result<u64, Failure> {
    value
        .parse()
        .map_err(|_| Failure::usage(format!("{option} needs a non-negative whole number")))
}

fn text(arg: &OsString) -> Result<&str, Failure> {
    arg.to_str()
        .ok_or_else(|| Failure::usage("arguments other than file paths must be UTF-8"))
}

/// A stream name as UTF-16 units. A Windows command line is UTF-16, so there it may hold an
/// unpaired surrogate, as a name on the volume may; elsewhere it must be UTF-8.
#[cfg(windows)]
#[allow(clippy::unnecessary_wraps)] // the other hosts' version can fail
fn units(arg: &OsString) -> Result<Vec<u16>, Failure> {
    use std::os::windows::ffi::OsStrExt as _;
    Ok(arg.encode_wide().collect())
}

#[cfg(not(windows))]
fn units(arg: &OsString) -> Result<Vec<u16>, Failure> {
    text(arg).map(|s| s.encode_utf16().collect())
}

const FLAGS: [&str; 3] = ["--json", "--force", "--streams"];

#[allow(clippy::too_many_lines)] // one flat match over the options reads better than a table
pub fn parse(args: &[OsString]) -> Result<Request, Failure> {
    let Some(first) = args.first() else {
        return Err(Failure::usage(
            "no command given (try: ntfskit info|ls|stat|cat|extract, or --help)",
        ));
    };
    let command = match first.to_str() {
        Some("--help" | "-h") => return Ok(Request::Help),
        Some("--version") => return Ok(Request::Version),
        Some("info") => Command::Info,
        Some("ls") => Command::Ls,
        Some("stat") => Command::Stat,
        Some("cat") => Command::Cat,
        Some("extract") => Command::Extract,
        _ => {
            return Err(Failure::usage(format!(
                "unknown command {} (try: ntfskit info|ls|stat|cat|extract, or --help)",
                first.to_string_lossy()
            )));
        }
    };
    let mut parsed = Parsed {
        command,
        selector: Selector {
            image: None,
            vhdx: None,
            partition: None,
            offset: 0,
            length: None,
        },
        path: String::new(),
        outdir: PathBuf::new(),
        json: false,
        force: false,
        streams: false,
        stream: Vec::new(),
        max: DEFAULT_MAX,
        max_total: DEFAULT_MAX_TOTAL,
        max_files: DEFAULT_MAX_FILES,
    };
    let mut positional: Vec<&OsString> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut rest = args[1..].iter();
    let mut options_done = false;
    while let Some(arg) = rest.next() {
        let Some(s) = arg
            .to_str()
            .filter(|s| !options_done && s.starts_with("--") && s.len() > 2)
        else {
            if arg.to_str() == Some("--") && !options_done {
                options_done = true;
            } else {
                positional.push(arg);
            }
            continue;
        };
        let (name, inline) = match s.split_once('=') {
            Some((name, value)) => (name, Some(value.to_owned())),
            None => (s, None),
        };
        if name == "--help" {
            return Ok(Request::Help);
        }
        if !command.allows(name) {
            return Err(Failure::usage(format!(
                "option {name} is not valid for {}",
                command.name()
            )));
        }
        if !seen.insert(name.to_owned()) {
            return Err(Failure::usage(format!("{name} given twice")));
        }
        if FLAGS.contains(&name) {
            if inline.is_some() {
                return Err(Failure::usage(format!("{name} takes no value")));
            }
            match name {
                "--json" => parsed.json = true,
                "--streams" => parsed.streams = true,
                _ => parsed.force = true,
            }
            continue;
        }
        let path_value = matches!(name, "--vhdx");
        let value_arg: OsString = match inline {
            Some(value) => OsString::from(value),
            None => rest
                .next()
                .ok_or_else(|| Failure::usage(format!("{name} needs a value")))?
                .clone(),
        };
        if path_value {
            parsed.selector.vhdx = Some(PathBuf::from(value_arg));
            continue;
        }
        if name == "--stream" {
            parsed.stream = units(&value_arg)?;
            continue;
        }
        let value = text(&value_arg)?;
        match name {
            "--offset" => parsed.selector.offset = number(name, value)?,
            "--length" => parsed.selector.length = Some(number(name, value)?),
            "--max" => parsed.max = number(name, value)?,
            "--max-total" => parsed.max_total = number(name, value)?,
            "--max-files" => parsed.max_files = number(name, value)?,
            // `--partition`, the only option left.
            _ => {
                parsed.selector.partition = Some(if value == "largest" {
                    PartSel::Largest
                } else {
                    match value.parse::<u32>() {
                        Ok(n) if n >= 1 => PartSel::Nth(n),
                        _ => {
                            return Err(Failure::usage(
                                "--partition needs a number from 1, or `largest`",
                            ));
                        }
                    }
                });
            }
        }
    }
    let uses_vhdx = parsed.selector.vhdx.is_some();
    if (uses_vhdx || parsed.selector.partition.is_some()) && !cfg!(feature = "image") {
        return Err(Failure::usage(
            "--vhdx and --partition need a build with the `image` feature",
        ));
    }
    if parsed.selector.partition.is_some() && !uses_vhdx {
        return Err(Failure::usage("--partition needs --vhdx"));
    }
    if uses_vhdx && (seen.contains("--offset") || seen.contains("--length")) {
        return Err(Failure::usage(
            "--offset and --length do not combine with --vhdx",
        ));
    }
    let wanted = command.positionals() + usize::from(!uses_vhdx);
    if positional.len() != wanted {
        return Err(Failure::usage(format!(
            "{} takes {wanted} argument(s) besides options, got {}",
            command.name(),
            positional.len()
        )));
    }
    let mut positional = positional.into_iter();
    if !uses_vhdx {
        parsed.selector.image = positional.next().map(PathBuf::from);
    }
    if command.positionals() >= 1 {
        positional
            .next()
            .map_or(Ok(""), |p| text(p))?
            .clone_into(&mut parsed.path);
    }
    if command == Command::Extract {
        parsed.outdir = positional.next().map(PathBuf::from).unwrap_or_default();
    }
    Ok(Request::Run(Box::new(parsed)))
}
