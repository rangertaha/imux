//! Shell integration: each command a pane's shell runs tells imux how
//! it ended, so a failure can weigh the tree (`Component::failures`).
//!
//! A program's exit status goes to its parent (the shell, by `waitpid`),
//! never through the terminal, so the shell is asked to say it: after
//! each command, a prompt hook writes `OSC 133;D;<status>` (`FinalTerm`'s
//! sequence, as kitty, `WezTerm`, `iTerm2` and VS Code read it), which the
//! pane reads from the output like a title. Only when a command ran:
//! Enter on an empty line says nothing.
//!
//! Installed by the environment alone, as kitty does, the person's own
//! files never written: zsh through `ZDOTDIR` (imux's `.zshenv` puts it
//! back and reads theirs first), bash through `PROMPT_COMMAND`, fish
//! through a `vendor_conf.d` on `XDG_DATA_DIRS` (put back as it loads).
//! `shell-integration off` in the config leaves shells as they are.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// imux's `.zshenv`: `ZDOTDIR` put back, the person's `.zshenv` read,
/// then the hooks, in an interactive shell only.
const ZSHENV: &str = r"# imux's shell integration: each command's exit status told to the
# pane (OSC 133;D). Your own files are read as ever.
if [[ -n ${IMUX_ZDOTDIR+x} ]]; then ZDOTDIR=$IMUX_ZDOTDIR; else unset ZDOTDIR; fi
unset IMUX_ZDOTDIR
[[ -f ${ZDOTDIR:-$HOME}/.zshenv ]] && source ${ZDOTDIR:-$HOME}/.zshenv
if [[ -o interactive ]]; then
  _imux_preexec() { _imux_ran=1 }
  _imux_precmd() {
    local s=$?
    (( ${_imux_ran:-0} )) && printf '\e]133;D;%d\a' $s
    _imux_ran=0
  }
  autoload -Uz add-zsh-hook
  add-zsh-hook preexec _imux_preexec
  add-zsh-hook precmd _imux_precmd
fi
";

/// bash's hook, as `PROMPT_COMMAND`: the status, said when the
/// command number moved (a command ran; bash 4.4 and later), and given
/// back for the prompt (`$?` in PS1).
const BASH: &str = r#"_imux_s=$?; if (( BASH_VERSINFO[0] * 100 + BASH_VERSINFO[1] >= 404 )); then _imux_n='\#'; _imux_n=${_imux_n@P}; [[ -n $_imux_last && $_imux_n != "$_imux_last" ]] && printf '\e]133;D;%d\a' "$_imux_s"; _imux_last=$_imux_n; fi; (exit $_imux_s)"#;

/// fish's hook, a `vendor_conf.d` file: `fish_postexec` comes only after
/// a command ran.
const FISH: &str = r"# imux's shell integration: each command's exit status told to the
# pane (OSC 133;D).
if set -q IMUX_XDG_DATA_DIRS
    set -gx XDG_DATA_DIRS $IMUX_XDG_DATA_DIRS
else
    set -e XDG_DATA_DIRS
end
set -e IMUX_XDG_DATA_DIRS
if status is-interactive
    function __imux_postexec --on-event fish_postexec
        printf '\e]133;D;%d\a' $status
    end
end
";

/// The shells imux hooks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Shell {
    Zsh,
    Bash,
    Fish,
}

impl Shell {
    /// The shell `program` is, by its file name (`/bin/zsh`, `-zsh`).
    pub(crate) fn of(program: &str) -> Option<Self> {
        let name = program.rsplit('/').next().unwrap_or(program);
        match name.trim_start_matches('-') {
            "zsh" => Some(Self::Zsh),
            "bash" => Some(Self::Bash),
            "fish" => Some(Self::Fish),
            _ => None,
        }
    }
}

/// The shell a pane running `command` is, when it is a shell asked for
/// nothing else (the person's shell, or one named alone): the one to
/// hook. A shell given a script or `-c` runs no prompt.
pub(crate) fn shell_of(command: &[String]) -> Option<Shell> {
    match command {
        [] => Shell::of(&std::env::var("SHELL").unwrap_or_default()),
        [program] => Shell::of(program),
        [program, flag] if flag == "-l" || flag == "-i" || flag == "--login" => Shell::of(program),
        _ => None,
    }
}

/// The folder imux's hook files are in, written once a run.
fn folder() -> Option<&'static Path> {
    static FOLDER: OnceLock<Option<PathBuf>> = OnceLock::new();
    FOLDER
        .get_or_init(|| {
            let dir = crate::paths::socket_dir().ok()?.join("shell");
            write(&dir).ok()?;
            Some(dir)
        })
        .as_deref()
}

/// Writes the hook files under `dir`, the person's alone.
fn write(dir: &Path) -> std::io::Result<()> {
    use imux_kernel::dirs::{Private, private_dir, private_file};
    use std::io::Write as _;
    for (path, text) in [
        (dir.join("zsh").join(".zshenv"), ZSHENV),
        (
            dir.join("fish").join("vendor_conf.d").join("imux.fish"),
            FISH,
        ),
    ] {
        if let Some(parent) = path.parent() {
            private_dir(parent)?;
        }
        private_file(&path, Private::Replace)?.write_all(text.as_bytes())?;
    }
    Ok(())
}

/// What to add to the environment of `shell`, its hook files in `dir`,
/// given the environment it inherits (`inherited`): the variables, and
/// their values. A folder variable read here (`ZDOTDIR`,
/// `XDG_DATA_DIRS`) is only handed on to the shell to be put back, never
/// a folder imux reaches.
pub(crate) fn env_for(
    shell: Shell,
    dir: &Path,
    inherited: impl Fn(&str) -> Option<String>,
) -> Vec<(String, String)> {
    let mut env = vec![("IMUX_SHELL_INTEGRATION".to_owned(), "1".to_owned())];
    match shell {
        Shell::Zsh => {
            if let Some(was) = inherited("ZDOTDIR") {
                env.push(("IMUX_ZDOTDIR".to_owned(), was));
            }
            env.push(("ZDOTDIR".to_owned(), dir.join("zsh").display().to_string()));
        }
        Shell::Bash => {
            let command = match inherited("PROMPT_COMMAND").filter(|was| !was.trim().is_empty()) {
                Some(was) => format!("{BASH}; {was}"),
                None => BASH.to_owned(),
            };
            env.push(("PROMPT_COMMAND".to_owned(), command));
        }
        Shell::Fish => {
            let was = inherited("XDG_DATA_DIRS");
            if let Some(was) = &was {
                env.push(("IMUX_XDG_DATA_DIRS".to_owned(), was.clone()));
            }
            let rest = was.unwrap_or_else(|| "/usr/local/share:/usr/share".to_owned());
            env.push((
                "XDG_DATA_DIRS".to_owned(),
                format!("{}:{rest}", dir.display()),
            ));
        }
    }
    env
}

/// The hook's environment for a pane running `command`, when it is a
/// shell imux hooks: none when it is not, or the files cannot be
/// written.
pub(crate) fn env(command: &[String]) -> Option<Vec<(String, String)>> {
    let shell = shell_of(command)?;
    Some(env_for(shell, folder()?, |key| std::env::var(key).ok()))
}

/// The exit status a shell said, when `params` (an OSC's, split at `;`)
/// are OSC 133;D;<status>: a command ended.
pub(crate) fn status_of(params: &[&[u8]]) -> Option<u32> {
    match params {
        [b"133", d, status, ..] if d.first() == Some(&b'D') => {
            std::str::from_utf8(status).ok()?.trim().parse().ok()
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shell_alone_is_hooked_one_running_a_script_is_not() {
        let words = |line: &str| line.split(' ').map(str::to_owned).collect::<Vec<_>>();
        assert_eq!(shell_of(&words("/bin/zsh")), Some(Shell::Zsh));
        assert_eq!(shell_of(&words("bash -l")), Some(Shell::Bash));
        assert_eq!(shell_of(&words("fish")), Some(Shell::Fish));
        assert_eq!(shell_of(&words("sh -c make")), None);
        assert_eq!(shell_of(&words("bash build.sh")), None);
        assert_eq!(shell_of(&words("vim")), None);
    }

    #[test]
    fn the_hooks_go_in_by_the_environment_and_put_it_back() {
        let dir = Path::new("/run/imux/shell");
        let zsh = env_for(Shell::Zsh, dir, |key| {
            (key == "ZDOTDIR").then(|| "/home/me/.config/zsh".to_owned())
        });
        assert!(zsh.contains(&("ZDOTDIR".to_owned(), "/run/imux/shell/zsh".to_owned())));
        assert!(zsh.contains(&("IMUX_ZDOTDIR".to_owned(), "/home/me/.config/zsh".to_owned())));
        let bash = env_for(Shell::Bash, dir, |key| {
            (key == "PROMPT_COMMAND").then(|| "history -a".to_owned())
        });
        let prompt = bash.iter().find(|(key, _)| key == "PROMPT_COMMAND");
        assert!(
            prompt.is_some_and(
                |(_, value)| value.starts_with("_imux_s=$?") && value.ends_with("; history -a")
            ),
            "imux's first, to read $?: {bash:?}"
        );
        let fish = env_for(Shell::Fish, dir, |_| None);
        assert!(fish.contains(&(
            "XDG_DATA_DIRS".to_owned(),
            "/run/imux/shell:/usr/local/share:/usr/share".to_owned()
        )));
    }

    #[test]
    fn osc_133_d_says_a_status() {
        assert_eq!(status_of(&[b"133", b"D", b"2"]), Some(2));
        assert_eq!(status_of(&[b"133", b"D", b"0"]), Some(0));
        assert_eq!(status_of(&[b"133", b"A"]), None);
        assert_eq!(status_of(&[b"133", b"D"]), None, "no status, nothing said");
        assert_eq!(status_of(&[b"7", b"file://h/x"]), None);
    }

    /// Runs `shell` with its hooks on `script` and gives what it wrote.
    fn hooked(shell: Shell, program: &str, args: &[&str], script: &str) -> Option<String> {
        use std::io::Write as _;
        let dir = std::env::temp_dir().join(format!("imux-hooks-{}-{program}", std::process::id()));
        write(&dir).ok()?;
        let home = dir.join("home");
        std::fs::create_dir_all(&home).ok()?;
        let mut command = std::process::Command::new(program);
        command
            .args(args)
            .env_clear()
            .env("HOME", &home)
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("TERM", "dumb")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        for (key, value) in env_for(shell, &dir, |_| None) {
            command.env(key, value);
        }
        let mut child = command.spawn().ok()?;
        child.stdin.take()?.write_all(script.as_bytes()).ok()?;
        let out = child.wait_with_output().ok()?;
        let _ = std::fs::remove_dir_all(&dir);
        Some(format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ))
    }

    /// The statuses a shell said, in order.
    fn said(out: &str) -> Vec<String> {
        out.split("\x1b]133;D;")
            .skip(1)
            .filter_map(|rest| rest.split('\x07').next().map(str::to_owned))
            .collect()
    }

    #[test]
    fn zsh_says_each_command_s_status_and_nothing_for_an_empty_line() {
        let Some(out) = hooked(
            Shell::Zsh,
            "zsh",
            &["-i"],
            "true\nfalse\n\n(exit 3)\nexit\n",
        ) else {
            return; // No zsh here.
        };
        assert_eq!(said(&out), ["0", "1", "3"], "{out:?}");
    }

    #[test]
    fn bash_says_each_command_s_status_and_nothing_for_an_empty_line() {
        let Some(out) = hooked(
            Shell::Bash,
            "bash",
            &["--norc", "-i"],
            "true\nfalse\n\n(exit 3)\nexit\n",
        ) else {
            return; // No bash here.
        };
        assert_eq!(said(&out), ["0", "1", "3"], "{out:?}");
    }
}
