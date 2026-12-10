# argus's startup file for a bash it starts ahead (see shell.rs): a login
# shell's files run now, then it waits on a FIFO for the directory to start
# in. argus holds the FIFO open, so opening it never blocks; when argus is
# done with a shell it never showed, it closes it, and the shell reads
# nothing and exits (history untouched: see below).
[ -r /etc/profile ] && . /etc/profile
for __argus_f in ~/.bash_profile ~/.bash_login ~/.profile; do
  [ -r "$__argus_f" ] && { . "$__argus_f"; break; }
done
unset __argus_f
# The history read now, while waiting to be shown, not when shown (bash 5
# and later, with history on and HISTFILE an existing, readable file;
# otherwise all is left as bash does it). bash's own read after this file
# finds HISTFILE blank: nothing is read, and nothing is written while it's
# blank. The first prompt puts it back, and if the file isn't exactly as it
# was when read (its inode, size and modification time), reads it again
# whole, as bash would have: lines other shells saved meanwhile are there.
__argus_histid() {
  stat -L -c '%d %i %s %.9Y' -- "$1" 2>/dev/null ||
    stat -L -f '%d %i %z %Fm' -- "$1" 2>/dev/null
}
if (( BASH_VERSINFO[0] >= 5 )) && [[ -o history && -n ${HISTFILE-} && -f $HISTFILE && -r $HISTFILE ]] &&
  __argus_histwas=$(__argus_histid "$HISTFILE") && [[ -n $__argus_histwas ]]; then
  history -r
  __argus_histfile=$HISTFILE
  HISTFILE=
  __argus_hist() {
    HISTFILE=$__argus_histfile
    local now
    now=$(__argus_histid "$HISTFILE")
    if [[ -z $now || $now != "$__argus_histwas" ]]; then
      history -c
      history -r
    fi
    unset __argus_histfile __argus_histwas
    if [[ $(declare -p PROMPT_COMMAND 2>/dev/null) == "declare -a"* ]]; then
      PROMPT_COMMAND=("${PROMPT_COMMAND[@]:1}")
    else
      PROMPT_COMMAND=$__argus_pc
    fi
    unset __argus_pc
    unset -f __argus_hist __argus_histid
  }
  if [[ $(declare -p PROMPT_COMMAND 2>/dev/null) == "declare -a"* ]]; then
    PROMPT_COMMAND=(__argus_hist "${PROMPT_COMMAND[@]}")
  else
    __argus_pc=${PROMPT_COMMAND-}
    PROMPT_COMMAND="__argus_hist${PROMPT_COMMAND:+; $PROMPT_COMMAND}"
  fi
else
  unset __argus_histwas
  unset -f __argus_histid
fi
IFS= read -r -d '' __argus_dir < "$ARGUS_WAKE"
# (no directory: argus is done with this shell before showing it)
[[ -n $__argus_dir ]] || exit 0
cd -- "$__argus_dir" || true
unset __argus_dir ARGUS_WAKE
