# Casterm starts zsh with ZDOTDIR here, so this runs before the user's files. It gives ZDOTDIR back, reads the user's
# .zshenv, and marks prompts and commands (OSC 133), which Casterm jumps between and times.
if [[ -n "${CASTERM_ZDOTDIR+x}" ]]; then
  export ZDOTDIR="$CASTERM_ZDOTDIR"
  unset CASTERM_ZDOTDIR
else
  unset ZDOTDIR
fi
[[ -f "${ZDOTDIR:-$HOME}/.zshenv" ]] && source "${ZDOTDIR:-$HOME}/.zshenv"

if [[ -o interactive && -z "$CASTERM_SHELL_MARKS" ]]; then
  CASTERM_SHELL_MARKS=1
  autoload -Uz add-zsh-hook
  _casterm_precmd() {
    local code=$?
    [[ -n "$_casterm_running" ]] && print -nr -- $'\e]133;D;'"$code"$'\a'
    unset _casterm_running
    print -nr -- $'\e]133;A\a'
  }
  _casterm_preexec() {
    _casterm_running=1
    print -nr -- $'\e]133;C\a'
  }
  add-zsh-hook precmd _casterm_precmd
  add-zsh-hook preexec _casterm_preexec
fi
