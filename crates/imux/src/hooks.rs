//! Shell integration: each command a pane's shell runs tells imux when
//! it started (`OSC 133;C`) and how it ended (`OSC 133;D;<status>`), so a
//! failure can weigh the tree (`Component::failures`), a running
//! command's time shows on its title and a long one's end is a notice;
//! and at each prompt the folder it is in (`OSC 7`), which follows the
//! shell over ssh where `/proc` cannot. zsh's and bash's prompt itself
//! starts with a mark (`OSC 133;A`), so a prompt drawn again (after a
//! job's notice, a list of completions) says where it begins now, and an
//! iterm shows what was written above it.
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
//! `service shell-integration off` in the config leaves shells as they are.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// imux's `.zshenv`: `ZDOTDIR` put back, the pane's secret taken from
/// its file (the file removed) before any of the person's files run, the
/// person's `.zshenv` read, then the hooks, in an interactive shell only.
///
/// The secret is first in each mark (`133;D;imux_token=…;0`), so a long
/// command line cut short by the terminal's limit on an escape's length
/// never cuts it off; every control character in a command or folder is
/// written as something else (a CAN or SUB would end the escape there,
/// showing the rest). The hooks run with tracing off (`set -x` would
/// print the secret).
const ZSHENV: &str = r#"# imux's shell integration: each command's exit status told to the
# pane (OSC 133;D). Your own files are read as ever.
if [[ -n ${IMUX_ZDOTDIR+x} ]]; then ZDOTDIR=$IMUX_ZDOTDIR; else unset ZDOTDIR; fi
unset IMUX_ZDOTDIR
# The pane's secret, kept in the shell alone (never exported), its file
# removed once read: what the shell says is told apart from a program's
# output saying the same.
if [[ -n ${IMUX_HOOK_FILE-} && -r $IMUX_HOOK_FILE ]]; then
  typeset -g _imux_t="$(<$IMUX_HOOK_FILE)"
  command rm -f -- "$IMUX_HOOK_FILE"
fi
# Never exported, even under allexport (which exports each one set): a
# program the shell runs could read it and say what the shell says.
_imux_noexport() { typeset -g +x _imux_t _imux_e _imux_ran _imux_sp; }
_imux_noexport
unset IMUX_HOOK_FILE
[[ -f ${ZDOTDIR:-$HOME}/.zshenv ]] && source ${ZDOTDIR:-$HOME}/.zshenv
if [[ -o interactive && -n ${_imux_t-} ]]; then
  _imux_enc() {
    _imux_e=${1//\%/%25}
    _imux_e=${_imux_e//;/%3B}
    _imux_e=${_imux_e//$'\n'/%0A}
    _imux_e=${_imux_e//[[:cntrl:]]/?}
  }
  # Each runs under options of its own: arrays whole and from 1, nothing
  # exported or matched as a pattern unasked, no warnings.
  _imux_own=(localoptions noxtrace noksharrays noallexport noglobsubst noshwordsplit)
  _imux_own+=(unset nowarncreateglobal)
  [[ -n ${options[warnnestedvar]-} ]] && _imux_own+=(nowarnnestedvar)
  # A file sourced may have set the lists anew, or away: the hooks put
  # back in both, the prompt's mark last. Fails where a prompt runs none
  # of them (a list made readonly, or no list).
  _imux_lists() {
    setopt ${_imux_own[@]}
    local -a l
    if [[ ${(t)preexec_functions} != *readonly* && ${(t)preexec_functions} != assoc* ]]; then
      l=(${preexec_functions[@]})
      (( ${l[(Ie)_imux_preexec]} )) || preexec_functions=(_imux_preexec $l)
    fi
    [[ ${(t)precmd_functions} != assoc* ]] || return 1
    l=(${precmd_functions[@]})
    if [[ ${(t)precmd_functions} != *readonly* ]]; then
      l=(${l:#_imux_mark})
      (( ${l[(Ie)_imux_precmd]} )) || l=(_imux_precmd _imux_nosp $l)
      l+=(_imux_mark)
      [[ "${precmd_functions[*]}" == "${l[*]}" ]] || precmd_functions=($l)
    fi
    (( ${l[(Ie)_imux_precmd]} ))
  }
  _imux_preexec() {
    setopt ${_imux_own[@]}
    # Nothing said of a start whose end would go unsaid.
    _imux_lists || return 0
    _imux_ran=1
    _imux_enc "$1"
    printf '\e]133;C;imux_token=%s;cmdline_url=%s\a' "$_imux_t" "$_imux_e"
    _imux_noexport
  }
  _imux_precmd() {
    local s=$?
    setopt ${_imux_own[@]}
    (( ${_imux_ran:-0} )) && printf '\e]133;D;imux_token=%s;%d\a' "$_imux_t" $s
    _imux_ran=0
    # zsh marks a line a command left unended (PROMPT_SP) before this
    # runs, so the mark would be taken for its output: drawn here
    # instead, after the end is said, as zsh draws it.
    if [[ -o promptsp ]]; then
      _imux_sp=1
    elif (( ${_imux_sp:-0} )) && [[ -o promptcr ]]; then
      setopt localoptions promptpercent extendedglob
      local m=${(%%)${PROMPT_EOL_MARK-%B%S%#%s%b}} w
      w=${(m)#${m//$'\e'\[[0-9;?]#[@-~]/}}
      printf '%s%*s\r%*s\r' "$m" $(( ${COLUMNS:-80} > w ? ${COLUMNS:-80} - w : 0 )) '' $w ''
    fi
    _imux_enc "$PWD"
    printf '\e]7;imux_token=%s;file://%s%s\a' "$_imux_t" "${HOST-}" "$_imux_e"
    _imux_noexport
  }
  # zsh's own PROMPT_SP turned off once the person's files have set it
  # (a function of its own: localoptions would put it back).
  _imux_nosp() { [[ -o promptsp ]] && unsetopt promptsp; return 0; }
  # The prompt marked where it is drawn (133;A), each time it is: one
  # drawn again (after a job's notice, a list of completions) says where
  # it begins now, and what was written above it is output. First in
  # PS1, put there by the last precmd hook, after a theme's has made it
  # (it puts itself last for the next prompt); never in an exported PS1,
  # which a program could read the secret from: taken out of one
  # exported since.
  _imux_mark() {
    setopt ${_imux_own[@]}
    _imux_lists
    # Readonly, or its letters made capitals: left as it is.
    [[ ${(t)PS1} != *readonly* && ${(t)PS1} != *upper* && ${(t)PS1} != *lower* ]] || return 0
    local m=$'%{\e]133;A;imux_token='$_imux_t$'\a%}'
    local p=${PS1//"$m"/}
    [[ -o promptpercent && ${(t)PS1} != *export* ]] && p=$m$p
    [[ $PS1 == "$p" ]] || PS1=$p
    return 0
  }
  autoload -Uz add-zsh-hook
  add-zsh-hook preexec _imux_preexec
  add-zsh-hook precmd _imux_precmd
  add-zsh-hook precmd _imux_nosp
  add-zsh-hook precmd _imux_mark
fi
"#;

/// bash's hook, a function handed in the environment as bash takes one
/// (`BASH_FUNC_<name>%%`), run as `PROMPT_COMMAND`. Its first run takes
/// the pane's secret from its file and removes it. `PS0`, shown as a
/// command starts (bash 4.4 and later), says so (`133;C`) and marks that
/// one ran (its `${_imux_ran:=1}` sets it in the shell itself, written
/// inside the escape so nothing shows); the prompt then says its status
/// with the command, from the history when it was kept there (`HISTCMD`
/// moved: a line led by a space under `ignorespace` is not), the folder,
/// and gives `$?` back for PS1. It puts itself back first in
/// `PROMPT_COMMAND` each time, what the person's files put before it
/// kept after it (a string kept a string, so it is still handed on to a
/// bash started from this one; an array, bash 5.1's, its first): run
/// after another command, its `$?` would be that command's. A bash
/// started from this one (`exec bash`, a nested one) finds the function
/// and, a string, `PROMPT_COMMAND`, but no secret: it says once,
/// unsigned, that a prompt of its own is drawn (`133;A`), so the pane
/// knows the hooked shell no longer speaks, and nothing more (an array
/// is never handed on: that bash says nothing). A file sourced that sets
/// `PROMPT_COMMAND` anew drops it: `PS0`, finding that one ran and no
/// prompt said so, looks (in a subshell: several lines pasted say so
/// too), and unless the variable is readonly, set or not, where bash would
/// drop the command or crash, puts it back as a last command of the array (bash 5.1
/// runs each), and the hook makes that the string it was. Its variables are never
/// exported, even under `set -a` (which exports each one set): a program
/// it runs could read the secret and say what the shell says (the one
/// `PS0` sets as a command starts is an array, which bash never hands
/// on). It puts the prompt's mark (`133;A`, signed) first in `PS1`
/// unless it is there, or `PS1` is exported (a program could read the
/// secret there), readonly, or its letters made capitals or small. Tracing
/// is off while it runs, and `set -a` (it would export `PS1`, the secret in
/// it), `-e` and `-u`, its own to turn off (`local -`): a Ctrl+C in it leaves
/// the person's as they were. Under `set -e` it gives
/// no status back, which would end the shell.
const BASH: &str = r#"() { local s=$? x=$- a= b= z=; if (( BASH_VERSINFO[0] * 100 + BASH_VERSINFO[1] >= 404 )); then local -; set +aeux; a=${PROMPT_COMMAND@a} b=${PS1+${PS1@a}} z=${PS0+${PS0@a}}; else set +aeux; fi; if [[ -z ${_imux_t+x} ]]; then _imux_t=; if [[ -n ${IMUX_HOOK_FILE-} && -r $IMUX_HOOK_FILE ]]; then _imux_t=$(< "$IMUX_HOOK_FILE"); command rm -f -- "$IMUX_HOOK_FILE"; fi; unset IMUX_HOOK_FILE; [[ -n $_imux_t ]] || builtin printf '\e]133;A\a'; fi; if [[ -n $_imux_t ]]; then if [[ $a == *r* ]]; then :; elif [[ -n ${PROMPT_COMMAND[999]-} ]]; then unset 'PROMPT_COMMAND[999]'; local k="${!PROMPT_COMMAND[*]}"; if [[ -z $k || $k == 0 ]]; then local q=${PROMPT_COMMAND-} e=; [[ -z $k ]] || e=${PROMPT_COMMAND@a}; unset PROMPT_COMMAND; PROMPT_COMMAND=$q; [[ $e != *x* ]] || export PROMPT_COMMAND; fi; fi; if [[ $a != *r* && ${PROMPT_COMMAND-} != _imux_hook && ${PROMPT_COMMAND-} != '_imux_hook;'* && ${PROMPT_COMMAND-} != _imux_hook[[:space:]]* ]]; then local i p; if (( BASH_VERSINFO[0] * 100 + BASH_VERSINFO[1] >= 501 )) && [[ ${PROMPT_COMMAND@a} == *a* ]]; then for i in "${!PROMPT_COMMAND[@]}"; do p=${PROMPT_COMMAND[i]//_imux_hook; /}; p=${p//_imux_hook;/}; PROMPT_COMMAND[i]=${p//_imux_hook/}; done; PROMPT_COMMAND=(_imux_hook "${PROMPT_COMMAND[@]}"); else p=${PROMPT_COMMAND-}; p=${p//_imux_hook; /}; p=${p//_imux_hook;/}; p=${p//_imux_hook/}; if [[ -n ${p//[[:space:];]/} ]]; then PROMPT_COMMAND="_imux_hook; $p"; else PROMPT_COMMAND=_imux_hook; fi; fi; fi; if [[ -n ${_imux_ran-} ]]; then local c=; if [[ $HISTCMD != "${_imux_h-}" ]]; then c=$(HISTTIMEFORMAT= builtin history 1); c=${c#*[0-9]  }; c=${c//\%/%25}; c=${c//;/%3B}; c=${c//$'\n'/%0A}; c=${c//[[:cntrl:]]/?}; fi; builtin printf '\e]133;D;imux_token=%s;%d;cmdline_url=%s\a' "$_imux_t" "$s" "$c"; fi; _imux_h=$HISTCMD; _imux_ran=(); if (( BASH_VERSINFO[0] * 100 + BASH_VERSINFO[1] >= 501 )); then _imux_back=([1]=1); fi; [[ ${PS0-} == *'133;C'* || $z == *[rul]* ]] || PS0=$'\e]133;C;imux_token=${_imux_t};h=${_imux_back[0${_imux_ran:+$({ set +ux; shopt -u nocasematch; [[ ${PROMPT_COMMAND[*]} == *_imux_hook* || ${PROMPT_COMMAND@a} == *[Acilnru]* || $(declare -p PROMPT_COMMAND) == "declare -n"* ]] || builtin echo 1 >&3; } 3>&1 >&- 2>&-)}]:+${PROMPT_COMMAND[999]:=_imux_hook}};r=${_imux_ran:=1}\a'"${PS0-}"; local d=${PWD//\%/%25}; d=${d//;/%3B}; d=${d//[[:cntrl:]]/?}; builtin printf '\e]7;imux_token=%s;file://%s%s\a' "$_imux_t" "${HOSTNAME-}" "$d"; local m='\[\e]133;A;imux_token='"$_imux_t"'\a\]'; if [[ $b == *[rul]* ]]; then :; elif [[ $b == *x* ]]; then [[ $PS1 != *"$m"* ]] || PS1=${PS1//"$m"/}; elif [[ ${PS1-} != *'133;A;imux_token='* ]]; then PS1=$m${PS1-}; fi; fi; export -n _imux_t _imux_h _imux_ran; [[ $x != *a* ]] || set -a; [[ $x != *u* ]] || set -u; [[ $x == *x* ]] && set -x; [[ $x == *e* ]] && { set -e; return 0; }; return "$s"; }"#;

/// fish's hook, a `vendor_conf.d` file: `fish_postexec` comes only after
/// a command ran.
const FISH: &str = r#"# imux's shell integration: each command's exit status told to the
# pane (OSC 133;D).
if set -q IMUX_XDG_DATA_DIRS
    set -gx XDG_DATA_DIRS $IMUX_XDG_DATA_DIRS
else
    set -e XDG_DATA_DIRS
end
set -e IMUX_XDG_DATA_DIRS
# The pane's secret, kept in the shell alone (never exported), its file
# removed once read.
if set -q IMUX_HOOK_FILE; and test -r "$IMUX_HOOK_FILE"
    read -g __imux_t < "$IMUX_HOOK_FILE"
    command rm -f -- "$IMUX_HOOK_FILE"
end
set -e IMUX_HOOK_FILE
if status is-interactive; and test -n "$__imux_t"
    function __imux_preexec --on-event fish_preexec
        printf '\e]133;C;imux_token=%s;cmdline_url=%s\a' $__imux_t (string escape --style=url -- $argv)
    end
    function __imux_postexec --on-event fish_postexec
        printf '\e]133;D;imux_token=%s;%d\a' $__imux_t $status
    end
    function __imux_cwd --on-event fish_prompt
        printf '\e]7;imux_token=%s;file://%s%s\a' $__imux_t (hostname) (string escape --style=url -- $PWD)
    end
end
"#;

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

/// The folder imux's hook files are in, written once a run, and again
/// when they have gone (a cleaner of old files in /tmp).
fn folder() -> Option<&'static Path> {
    static FOLDER: OnceLock<Option<PathBuf>> = OnceLock::new();
    let dir = FOLDER
        .get_or_init(|| {
            let dir = crate::paths::socket_dir().ok()?.join("shell");
            write(&dir).ok()?;
            Some(dir)
        })
        .as_deref()?;
    if !files(dir).iter().all(|(path, _)| path.exists()) {
        write(dir).ok()?;
    }
    Some(dir)
}

/// The hook files under `dir`, and what each holds.
fn files(dir: &Path) -> [(PathBuf, &'static str); 2] {
    [
        (dir.join("zsh").join(".zshenv"), ZSHENV),
        (
            dir.join("fish").join("vendor_conf.d").join("imux.fish"),
            FISH,
        ),
    ]
}

/// Writes the hook files under `dir`, the person's alone.
fn write(dir: &Path) -> std::io::Result<()> {
    use imux_kernel::dirs::private_dir;
    for (path, text) in files(dir) {
        if let Some(parent) = path.parent() {
            private_dir(parent)?;
        }
        imux_kernel::dirs::write_whole(&path, text.as_bytes())?;
    }
    Ok(())
}

/// What to add to the environment of `shell`, its hook files in `dir`,
/// its secret in the file `secret` (read and removed by the shell before
/// anything else runs: the secret itself is never in an environment a
/// program could read, `/proc/PID/environ` keeping a process's first
/// one), given the environment it inherits (`inherited`): the variables,
/// and their values. A folder variable read here (`ZDOTDIR`,
/// `XDG_DATA_DIRS`) is only handed on to the shell to be put back, never
/// a folder imux reaches.
pub(crate) fn env_for(
    shell: Shell,
    dir: &Path,
    secret: &Path,
    inherited: impl Fn(&str) -> Option<String>,
) -> Vec<(String, String)> {
    let mut env = vec![
        ("IMUX_SHELL_INTEGRATION".to_owned(), "1".to_owned()),
        ("IMUX_HOOK_FILE".to_owned(), secret.display().to_string()),
    ];
    match shell {
        Shell::Zsh => {
            if let Some(was) = inherited("ZDOTDIR") {
                env.push(("IMUX_ZDOTDIR".to_owned(), was));
            }
            env.push(("ZDOTDIR".to_owned(), dir.join("zsh").display().to_string()));
        }
        Shell::Bash => {
            env.push(("BASH_FUNC__imux_hook%%".to_owned(), BASH.to_owned()));
            let command = match inherited("PROMPT_COMMAND").filter(|was| !was.trim().is_empty()) {
                Some(was) => format!("_imux_hook; {was}"),
                None => "_imux_hook".to_owned(),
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

/// A hooked shell's secret, in a file of its own the shell reads and
/// removes as it starts: removed here too when it is dropped (the pane
/// ended, or the shell said something signed: it has read it), so a
/// shell that never read it (its hook taken out by the person's files)
/// leaves it no longer than its pane.
#[derive(Debug)]
pub(crate) struct Secret(PathBuf);

impl Drop for Secret {
    fn drop(&mut self) {
        // Gone already when the shell read it.
        let _ = std::fs::remove_file(&self.0);
    }
}

/// The hook's environment for a pane `id` running `command`, its marks
/// signed with `token` (written to the file the shell reads it from),
/// when it is a shell imux hooks: none when it is not, or the files
/// cannot be written.
pub(crate) fn env(
    command: &[String],
    id: u64,
    token: &str,
) -> Option<(Vec<(String, String)>, Secret)> {
    use std::io::Write as _;
    let shell = shell_of(command)?;
    let dir = folder()?;
    // Named by a secret of its own: no other process guesses it to put a
    // file of theirs in its place first (the folder is the person's
    // alone besides).
    let name = crate::ext::token(&format!("hook file {id}"));
    let path = dir.join(format!("secret-{id}-{}", &name[..16.min(name.len())]));
    let mut file = imux_kernel::dirs::private_file(&path, imux_kernel::dirs::Private::New).ok()?;
    let secret = Secret(path);
    file.write_all(format!("{token}\n").as_bytes()).ok()?;
    Some((
        env_for(shell, dir, &secret.0, |key| std::env::var(key).ok()),
        secret,
    ))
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
        let secret = Path::new("/run/imux/shell/secret-1");
        let zsh = env_for(Shell::Zsh, dir, secret, |key| {
            (key == "ZDOTDIR").then(|| "/home/me/.config/zsh".to_owned())
        });
        let zdotdir = dir.join("zsh").display().to_string();
        assert!(zsh.contains(&("ZDOTDIR".to_owned(), zdotdir)));
        assert!(zsh.contains(&("IMUX_ZDOTDIR".to_owned(), "/home/me/.config/zsh".to_owned())));
        let bash = env_for(Shell::Bash, dir, secret, |key| {
            (key == "PROMPT_COMMAND").then(|| "history -a".to_owned())
        });
        assert!(
            bash.contains(&(
                "PROMPT_COMMAND".to_owned(),
                "_imux_hook; history -a".to_owned()
            )),
            "imux's first, to read $?: {bash:?}"
        );
        assert!(
            bash.iter()
                .any(|(key, value)| key == "BASH_FUNC__imux_hook%%" && value.starts_with("() {")),
            "the hook handed as a function: {bash:?}"
        );
        let fish = env_for(Shell::Fish, dir, secret, |_| None);
        // The secret's file named, never the secret.
        assert!(fish.contains(&(
            "IMUX_HOOK_FILE".to_owned(),
            "/run/imux/shell/secret-1".to_owned()
        )));
        assert!(fish.contains(&(
            "XDG_DATA_DIRS".to_owned(),
            "/run/imux/shell:/usr/local/share:/usr/share".to_owned()
        )));
    }

    /// Runs `shell` with its hooks on `script` and gives what it wrote.
    fn hooked(shell: Shell, program: &str, args: &[&str], script: &str) -> Option<String> {
        hooked_with(shell, program, args, script, &[])
    }

    /// Whether the bash on PATH is 4.4 or later, with `PS0`.
    fn bash_has_ps0() -> bool {
        std::process::Command::new("bash")
            .args(["-c", "echo $((BASH_VERSINFO[0] * 100 + BASH_VERSINFO[1]))"])
            .output()
            .ok()
            .and_then(|out| {
                String::from_utf8_lossy(&out.stdout)
                    .trim()
                    .parse::<u32>()
                    .ok()
            })
            .is_some_and(|version| version >= 404)
    }

    /// [`hooked`], the person's `files` (name, text) in its home.
    fn hooked_with(
        shell: Shell,
        program: &str,
        args: &[&str],
        script: &str,
        files: &[(&str, &str)],
    ) -> Option<String> {
        use std::io::Write as _;
        // A folder each run: the tests run at once, two of one shell too.
        static RUNS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let run = RUNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        // bash's hook hears a command start by PS0, which bash has from
        // 4.4 on (macOS's own is 3.2): an older one says no statuses.
        if program == "bash" && !bash_has_ps0() {
            return None;
        }
        let dir =
            std::env::temp_dir().join(format!("imux-hooks-{}-{program}-{run}", std::process::id()));
        write(&dir).ok()?;
        let home = dir.join("home");
        std::fs::create_dir_all(&home).ok()?;
        for (name, text) in files {
            std::fs::write(home.join(name), text).ok()?;
        }
        let mut command = std::process::Command::new(program);
        command
            .args(args)
            // What a script makes goes with the rest.
            .current_dir(&home)
            .env_clear()
            .env("HOME", &home)
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("TERM", "dumb")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let secret = dir.join("secret");
        std::fs::write(&secret, "s3cret\n").ok()?;
        for (key, value) in env_for(shell, &dir, &secret, |_| None) {
            command.env(key, value);
        }
        let mut child = command.spawn().ok()?;
        child.stdin.take()?.write_all(script.as_bytes()).ok()?;
        let out = child.wait_with_output().ok()?;
        let left = secret.exists();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!left, "the shell removed its secret's file");
        Some(format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ))
    }

    /// Whether every mark (133 and 7) `out` holds is signed with the
    /// tests' secret.
    fn signed(out: &str) -> bool {
        ["\x1b]133;", "\x1b]7;"].iter().all(|mark| {
            out.split(mark).skip(1).all(|rest| {
                rest.split('\x07').next().is_some_and(|said| {
                    said.starts_with("imux_token=s3cret;")
                        || said.contains(";imux_token=s3cret;")
                        || said.ends_with(";imux_token=s3cret")
                })
            })
        })
    }

    /// The statuses a shell said, in order.
    fn said(out: &str) -> Vec<String> {
        out.split("\x1b]133;D;")
            .skip(1)
            .filter_map(|rest| {
                rest.split(['\x07', ';'])
                    .find(|part| !part.starts_with("imux_token="))
                    .map(str::to_owned)
            })
            .collect()
    }

    #[test]
    fn zsh_says_each_command_s_status_and_nothing_for_an_empty_line() {
        let Some(out) = hooked(
            Shell::Zsh,
            "zsh",
            &["-i"],
            "true\nfalse\n\n(exit 3)\nprintenv IMUX_HOOK_FILE\nexit\n",
        ) else {
            return; // No zsh here.
        };
        // printenv found no file named: the shell kept it to itself.
        assert_eq!(said(&out), ["0", "1", "3", "1"], "{out:?}");
        assert!(signed(&out), "every mark signed: {out:?}");
        assert!(out.contains("\x1b]133;C"), "a start said: {out:?}");
        assert!(
            out.contains("cmdline_url=(exit 3)"),
            "the command said: {out:?}"
        );
        assert!(
            out.contains("\x1b]7;imux_token=s3cret;file://"),
            "the folder said: {out:?}"
        );
    }

    #[test]
    fn bash_says_each_command_s_status_and_nothing_for_an_empty_line() {
        let Some(out) = hooked(
            Shell::Bash,
            "bash",
            &["--norc", "-i"],
            "true\nfalse\n\n(exit 3)\nprintenv IMUX_HOOK_FILE\nexit\n",
        ) else {
            return; // No bash here.
        };
        // printenv found no file named: the shell kept it to itself.
        assert_eq!(said(&out), ["0", "1", "3", "1"], "{out:?}");
        assert!(signed(&out), "every mark signed: {out:?}");
        assert!(out.contains("\x1b]133;C"), "a start said: {out:?}");
        assert!(
            out.contains("cmdline_url=(exit 3)"),
            "the command said: {out:?}"
        );
        assert!(
            out.contains("\x1b]7;imux_token=s3cret;file://"),
            "the folder said: {out:?}"
        );
    }

    /// Whether `out` shows the tests' secret only in marks (never traced,
    /// never on the screen).
    fn only_in_marks(out: &str) -> bool {
        out.matches("s3cret").count() == out.matches("imux_token=s3cret").count()
    }

    #[test]
    fn traced_long_and_odd_the_marks_stay_signed_and_the_secret_unseen() {
        let long = format!("echo {}", "x".repeat(1500));
        let script = format!(
            "set -x\ntrue\nset +x\nmkdir -p 'a\x18b' && cd 'a\x18b'\n{long}\nfalse\nexit\n"
        );
        for (shell, program, args) in [
            (Shell::Zsh, "zsh", &["-i"][..]),
            (Shell::Bash, "bash", &["--norc", "-i"][..]),
        ] {
            let Some(out) = hooked(shell, program, args, &script) else {
                continue; // Not here.
            };
            assert!(only_in_marks(&out), "{program}: {out:?}");
            assert!(signed(&out), "{program}: every mark signed: {out:?}");
            // The CAN in the folder's name written as something else.
            assert!(!out.contains("b;imux_token"), "{program}: {out:?}");
            assert_eq!(
                said(&out).last().map(String::as_str),
                Some("1"),
                "{program}"
            );
        }
    }

    #[test]
    fn bash_puts_its_hook_back_first_when_the_person_s_files_prepend() {
        // As `PROMPT_COMMAND="history -a; $PROMPT_COMMAND"` in a .bashrc:
        // run after it, the hook would read its status, never the
        // command's.
        let out = hooked_with(
            Shell::Bash,
            "bash",
            &["-i"],
            "false\nfalse\necho \"[$PROMPT_COMMAND]\"\nprintenv PROMPT_COMMAND | sed 's/.*/<&>/'\nexit\n",
            &[(".bashrc", "PROMPT_COMMAND=\"true; $PROMPT_COMMAND\"\n")],
        );
        // An array, as bash 5.1 runs one: the hook made its first.
        let array = hooked(
            Shell::Bash,
            "bash",
            &["--norc", "-i"],
            "PROMPT_COMMAND=(true \"$PROMPT_COMMAND\")\nfalse\nfalse\ndeclare -p PROMPT_COMMAND\nexit\n",
        );
        let (Some(out), Some(array)) = (out, array) else {
            return; // No bash here.
        };
        assert_eq!(said(&out)[..2], ["1", "1"], "{out:?}");
        assert!(out.contains("[_imux_hook; true; ]"), "theirs kept: {out:?}");
        assert!(
            out.contains("<_imux_hook; true; >"),
            "still handed on, a string: {out:?}"
        );
        assert_eq!(said(&array)[1..3], ["1", "1"], "{array:?}");
        assert!(
            array.contains(r#"PROMPT_COMMAND=([0]="_imux_hook" [1]="true" [2]="")"#),
            "{array:?}"
        );
    }

    /// `PROMPT_COMMAND` set anew drops the hook, and the next command puts
    /// it back; made readonly, the hook stays out and every command runs.
    #[test]
    fn bash_puts_its_hook_back_only_where_it_may() {
        let run = |script: &str| hooked(Shell::Bash, "bash", &["--norc", "-i"], script);
        let modern =
            run("(( BASH_VERSINFO[0] * 100 + BASH_VERSINFO[1] >= 501 )) && echo 5''1\nexit\n")
                .is_some_and(|out| out.contains("51"));
        if !modern {
            return;
        }
        for set in ["", "set -u; ", "set -o posix; ", "set -x; ", "IFS=31; "] {
            let out = run(&format!(
                "{set}PROMPT_COMMAND=true\necho a\n(exit 3)\necho \"<$?>\"\nexit\n"
            ))
            .unwrap_or_default();
            assert_eq!(said(&out)[..3], ["0", "3", "0"], "{set}: {out:?}");
            assert!(out.contains("<3>"), "{set}: {out:?}");
        }
        for set in [
            "PROMPT_COMMAND=true; readonly PROMPT_COMMAND",
            "PROMPT_COMMAND=true\nreadonly PROMPT_COMMAND",
            "unset PROMPT_COMMAND; readonly PROMPT_COMMAND",
            "set -u; unset PROMPT_COMMAND; readonly PROMPT_COMMAND",
            "PROMPT_COMMAND=(); readonly PROMPT_COMMAND",
            "PROMPT_COMMAND=\"$PROMPT_COMMAND; true\"; readonly PROMPT_COMMAND",
        ] {
            let out = run(&format!("{set}\necho a''b\necho c''d\nexit\n")).unwrap_or_default();
            assert!(out.contains("ab") && out.contains("cd"), "{out:?}");
            assert!(
                !out.contains("readonly variable") && !out.contains("cannot unset"),
                "{out:?}"
            );
        }
    }

    /// zsh's prompt is marked once however often it is drawn, the
    /// person's own hooks kept whatever options arrays go by, and the end
    /// of each command said after a file sets the hooks' list anew.
    #[test]
    fn zsh_s_hooks_stand_under_the_person_s_options() {
        let run = |script: &str, rc: &str| {
            hooked_with(Shell::Zsh, "zsh", &["-i"], script, &[(".zshrc", rc)])
        };
        let rc = "PS1='P> '\nmine() { : }\nprecmd_functions+=(mine)\n";
        let Some(out) = run(
            "true\ntrue\necho len-${#PS1}\nsetopt ksharrays\ntrue\nunsetopt ksharrays\necho list-$precmd_functions\nexit\n",
            rc,
        ) else {
            return;
        };
        let mark = "%{\u{1b}]133;A;imux_token=s3cret\u{7}%}P> ".len();
        assert!(out.contains(&format!("len-{mark}\n")), "{out:?}");
        let list = out.lines().find(|line| line.contains("list-"));
        assert!(list.is_some_and(|list| list.contains(" mine ")), "{out:?}");
        for rc in [
            "precmd_functions=()\n",
            "unset precmd_functions\n",
            "preexec_functions=()\n",
            "typeset -r PS1\n",
        ] {
            let out = run("(exit 3)\n(exit 4)\nexit\n", rc).unwrap_or_default();
            assert_eq!(said(&out)[..2], ["3", "4"], "{rc}: {out:?}");
            assert!(
                !out.contains("read-only") && !out.contains("bad math"),
                "{rc}: {out:?}"
            );
        }
    }

    /// The secret stays out of the environment where the shell exports
    /// what is set, `PS1` with it.
    #[test]
    fn ps1_exported_has_no_secret_in_it() {
        let look = "env | grep -q s3''cret && echo leak-$((1+1)) || echo clean-$((1+1))\n";
        for (shell, program, args, on) in [
            (Shell::Bash, "bash", &["--norc", "-i"][..], "set -a"),
            (Shell::Zsh, "zsh", &["-i"][..], "setopt allexport"),
        ] {
            let script = format!(
                "{on}\ntrue\n{look}PS1='x> '\ntrue\n{look}PS1=\"y$PS1\"\ntrue\n{look}exit\n"
            );
            let Some(out) = hooked(shell, program, args, &script) else {
                continue;
            };
            assert_eq!(out.matches("clean-2").count(), 3, "{program}: {out:?}");
            assert!(!out.contains("leak-2"), "{program}: {out:?}");
        }
    }

    /// Under `set -e` a status that ends no shell on its own ends none
    /// for the hook's having it either; the options are left as they were.
    #[test]
    fn bash_under_set_e_outlives_a_status() {
        let Some(out) = hooked(
            Shell::Bash,
            "bash",
            &["--norc", "-i"],
            "set -eu\n[ -f /nonexist ] && true\n! true\necho \"<$?>\"\necho \"still $-\"\nexit\n",
        ) else {
            return;
        };
        assert_eq!(said(&out)[..3], ["0", "1", "1"], "{out:?}");
        assert!(out.contains("<1>"), "{out:?}");
        let on = out.lines().find_map(|line| line.split_once("still "));
        let on = on.map(|(_, on)| on).unwrap_or_default();
        assert!(on.contains('e') && on.contains('u'), "{out:?}");
    }

    /// Under `set -a` (zsh's allexport), which exports each variable set,
    /// the hooks' own are never exported: a program run reads no secret,
    /// and a bash `exec`ed takes none with it.
    #[test]
    fn the_hooks_variables_are_never_exported_under_allexport() {
        let script = "true\nenv | grep '^_imux' || echo none-$((1+1))\n";
        if let Some(out) = hooked(
            Shell::Bash,
            "bash",
            &["--norc", "-i"],
            &format!("set -a\n{script}exec bash --norc -i\ntrue\nexit\n"),
        ) {
            assert!(out.contains("none-2"), "{out:?}");
            assert!(only_in_marks(&out), "{out:?}");
            // The new bash says once that it has no secret.
            assert_eq!(out.matches("\x1b]133;A\x07").count(), 1, "{out:?}");
        }
        if let Some(out) = hooked(
            Shell::Zsh,
            "zsh",
            &["-i"],
            &format!("setopt allexport\n{script}exit\n"),
        ) {
            assert!(out.contains("none-2"), "{out:?}");
            assert!(only_in_marks(&out), "{out:?}");
        }
    }

    #[test]
    fn a_bash_that_inherited_the_hook_without_its_secret_says_so_once() {
        // `exec bash`: the new one finds the function, not the secret.
        let Some(out) = hooked(
            Shell::Bash,
            "bash",
            &["--norc", "-i"],
            // Its hook put back first before: still handed on.
            "PROMPT_COMMAND=\"true; $PROMPT_COMMAND\"\ntrue\nexec bash --norc -i\ntrue\nfalse\nexit\n",
        ) else {
            return;
        };
        assert_eq!(out.matches("\x1b]133;A\x07").count(), 1, "{out:?}");
        // Only the first shell's command said: the new one says nothing signed.
        assert_eq!(said(&out), ["0", "0"], "{out:?}");
        assert!(only_in_marks(&out), "{out:?}");
    }

    #[test]
    fn zsh_marks_a_line_left_unended_after_saying_its_end() {
        let Some(out) = hooked(
            Shell::Zsh,
            "zsh",
            &["-i"],
            // zsh draws its marks on stderr when it has no terminal.
            "exec 2>&1\nprintf abc\nprintf def\nexit\n",
        ) else {
            return;
        };
        for output in ["abc", "def"] {
            assert!(
                out.contains(&format!("{output}\x1b]133;D;imux_token=s3cret;0\x07%")),
                "the end said before the mark: {out:?}"
            );
        }
        // The person's own mark kept.
        let Some(out) = hooked_with(
            Shell::Zsh,
            "zsh",
            &["-i"],
            "exec 2>&1\nprintf abc\nexit\n",
            &[(".zshrc", "PROMPT_EOL_MARK='<eol>'\n")],
        ) else {
            return;
        };
        assert!(
            out.contains("abc\x1b]133;D;imux_token=s3cret;0\x07<eol>"),
            "{out:?}"
        );
    }

    #[test]
    fn zsh_draws_no_mark_where_the_person_turned_it_off() {
        let Some(out) = hooked_with(
            Shell::Zsh,
            "zsh",
            &["-i"],
            "exec 2>&1\nprintf abc\nexit\n",
            &[(".zshrc", "unsetopt promptsp\n")],
        ) else {
            return;
        };
        assert!(
            out.contains("abc\x1b]133;D;imux_token=s3cret;0\x07\x1b]7;"),
            "{out:?}"
        );
    }

    #[test]
    fn bash_under_set_u_still_says() {
        let Some(out) = hooked(
            Shell::Bash,
            "bash",
            &["--norc", "-i"],
            "set -u\ntrue\nfalse\nexit\n",
        ) else {
            return;
        };
        assert!(!out.contains("unbound"), "{out:?}");
        assert_eq!(said(&out), ["0", "0", "1"], "{out:?}");
    }

    /// The prompt marked (133;A, signed) each time it is drawn, a
    /// theme's rewritten at each prompt too; never in an exported PS1.
    #[test]
    fn zsh_marks_each_prompt_drawn_a_theme_s_too() {
        let mark = "\x1b]133;A;imux_token=s3cret\x07";
        let theme =
            "autoload -Uz add-zsh-hook\n_theme() { PS1='mine> ' }\nadd-zsh-hook precmd _theme\n";
        let Some(out) = hooked_with(
            Shell::Zsh,
            "zsh",
            &["-i"],
            "exec 2>&1\ntrue\ntrue\nexit\n",
            &[(".zshrc", theme)],
        ) else {
            return;
        };
        assert!(
            out.matches(&format!("{mark}mine> ")).count() >= 2,
            "{out:?}"
        );
        assert!(signed(&out), "{out:?}");
        let Some(out) = hooked_with(
            Shell::Zsh,
            "zsh",
            &["-i"],
            "exec 2>&1\ntrue\nexit\n",
            &[(".zshrc", "export PS1='x> '\n")],
        ) else {
            return;
        };
        assert!(out.contains("x> "), "{out:?}");
        assert!(!out.contains("133;A;"), "{out:?}");
    }

    #[test]
    fn bash_marks_each_prompt_drawn_unless_ps1_is_exported() {
        let Some(out) = hooked(Shell::Bash, "bash", &["--norc", "-i"], "true\ntrue\nexit\n") else {
            return;
        };
        assert!(
            out.matches("\x1b]133;A;imux_token=s3cret\x07").count() >= 2,
            "{out:?}"
        );
        assert!(signed(&out), "{out:?}");
        let Some(out) = hooked(
            Shell::Bash,
            "bash",
            &["--norc", "-i"],
            "export PS1='x> '\ntrue\nexit\n",
        ) else {
            return;
        };
        assert!(out.contains("x> "), "{out:?}");
        assert!(
            !out.contains("imux_token=s3cret\x07x> "),
            "no mark in it: {out:?}"
        );
    }
}
