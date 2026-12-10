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
# The history read now, while waiting to be shown, not when shown (bash 4.4
# and later, with history on and HISTFILE an existing, readable file;
# otherwise all is left as bash does it: before 4.4, `history -r` and `-n`
# count the file by entries in memory, not lines read, so `-n` reads from
# the wrong line with timestamps, multi-line entries or a small HISTSIZE).
#
# It's read from a copy (ARGUS_HISTSNAP), so what's in memory is exactly
# that copy, and HISTFILE's name is left beside it for argus. bash's own
# read after this file finds HISTFILE blank: nothing is read, and nothing
# is written while it's blank. When the shell's shown, argus copies the
# history file again (ARGUS_HISTSNAP.now) and compares the two, and sends
# what it found before the directory: `u`, the same; `n`, only added to
# (the new copy starts with the first, byte for byte: a line half written
# then wasn't read, bash reading only whole lines, so it's read now);
# `r`, anything else. The first prompt puts HISTFILE back and, for
# `n`, reads the added lines from the new copy (with histappend on for it,
# or bash counts them as this session's and writes them again on exit);
# for `r` (or anything else) it reads the file again whole, as bash would.
# No command run there forks: with a large history in memory, a fork of
# the shell takes tens of milliseconds.
if (( BASH_VERSINFO[0] > 4 || (BASH_VERSINFO[0] == 4 && BASH_VERSINFO[1] >= 4) )) &&
  [[ -o history && -n ${HISTFILE-} && -f $HISTFILE && -r $HISTFILE && -n ${ARGUS_HISTSNAP-} ]] &&
  { command cp -c -- "$HISTFILE" "$ARGUS_HISTSNAP" ||
    command cp --reflink=auto -- "$HISTFILE" "$ARGUS_HISTSNAP" ||
    command cp -- "$HISTFILE" "$ARGUS_HISTSNAP"; } 2>/dev/null &&
  printf '%s' "$HISTFILE" > "$ARGUS_HISTSNAP.file"; then
  history -r "$ARGUS_HISTSNAP"
  __argus_histfile=$HISTFILE
  HISTFILE=
  __argus_hist() {
    HISTFILE=$__argus_histfile
    case $__argus_histmode in
      u) ;;
      n)
        if shopt -q histappend; then
          history -n "$ARGUS_HISTSNAP.now"
        else
          shopt -s histappend
          history -n "$ARGUS_HISTSNAP.now"
          shopt -u histappend
        fi
        ;;
      *)
        history -c
        history -r
        ;;
    esac
    : > "$ARGUS_HISTSNAP.done"
    unset __argus_histfile __argus_histmode ARGUS_HISTSNAP
    if [[ ${PROMPT_COMMAND@a} == *a* ]]; then
      PROMPT_COMMAND=("${PROMPT_COMMAND[@]:1}")
    else
      PROMPT_COMMAND=$__argus_pc
    fi
    unset __argus_pc
    unset -f __argus_hist
  }
  if [[ ${PROMPT_COMMAND@a} == *a* ]]; then
    PROMPT_COMMAND=(__argus_hist "${PROMPT_COMMAND[@]}")
  else
    __argus_pc=${PROMPT_COMMAND-}
    PROMPT_COMMAND="__argus_hist${PROMPT_COMMAND:+; $PROMPT_COMMAND}"
  fi
else
  unset ARGUS_HISTSNAP
fi
# what argus sends: the history's mode (a letter, or `-`), then the directory
IFS= read -r -d '' __argus_dir < "$ARGUS_WAKE"
# (nothing: argus is done with this shell before showing it)
[[ -n $__argus_dir ]] || exit 0
__argus_histmode=${__argus_dir:0:1}
__argus_dir=${__argus_dir:1}
cd -- "$__argus_dir" || true
unset __argus_dir ARGUS_WAKE
