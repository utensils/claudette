# Restore startup lookup before user configuration, including an unset ZDOTDIR.
if (( ${+_CLAUDETTE_ORIGINAL_ZDOTDIR} )); then
    export ZDOTDIR="$_CLAUDETTE_ORIGINAL_ZDOTDIR"
    unset _CLAUDETTE_ORIGINAL_ZDOTDIR
else
    unset ZDOTDIR
fi
if [[ -f ${ZDOTDIR-$HOME}/.zshenv && -r ${ZDOTDIR-$HOME}/.zshenv ]]; then
    builtin source "${ZDOTDIR-$HOME}/.zshenv"
fi
[[ -o interactive && -o rcs && -t 1 ]] || return 0

# Put the boundaries *in* PS1. ZLE reprints it on every SIGWINCH
# without calling precmd again. %{} keeps the cursor columns accurate.
_claudette_prompt() {
    local code=$?
    if (( ${+_claudette_executing} )); then
        builtin printf '\e]133;D;%d\a' "$code"
        unset _claudette_executing
    fi
    [[ -o promptpercent && -o zle && ${CLAUDETTE_SHELL_INTEGRATION-} != 0 ]] || return 0
    emulate -L zsh
    [[ $PROMPT != *']133;'* && ${precmd_functions[(I)*ghostty*]} == 0 ]] || return 0
    PROMPT=$'%{\e]133;A;redraw=1\a%}'"$PROMPT"$'%{\e]133;B\a%}'
}

_claudette_execute() {
    emulate -L zsh
    local start=$'%{\e]133;A;redraw=1\a%}' end=$'%{\e]133;B\a%}'
    if [[ $PROMPT == "$start"*"$end" ]]; then
        PROMPT=${PROMPT#"$start"}
        PROMPT=${PROMPT%"$end"}
        builtin printf '\e]133;C\a'
        typeset -g _claudette_executing=1
    fi
}
precmd_functions+=(_claudette_prompt)
preexec_functions+=(_claudette_execute)
