# Copyright (c) 2020-202x The virtualenv developers
#
# Permission is hereby granted, free of charge, to any person obtaining
# a copy of this software and associated documentation files (the
# "Software"), to deal in the Software without restriction, including
# without limitation the rights to use, copy, modify, merge, publish,
# distribute, sublicense, and/or sell copies of the Software, and to
# permit persons to whom the Software is furnished to do so, subject to
# the following conditions:
#
# The above copyright notice and this permission notice shall be
# included in all copies or substantial portions of the Software.
#
# THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
# EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
# MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
# NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE
# LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION
# OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION
# WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.

# This file must be used with "source bin/activate.csh" *from csh*.
# You cannot run it directly.
# Created by Davide Di Blasi <davidedb@gmail.com>.

# History expansion applies even inside single quotes. Use the default
# history character that the embedded strings escape.
if ( $?histchars ) then
    set _OLD_VIRTUAL_HISTCHARS=$histchars:q
    unset histchars
endif

set _uv_dir={{ VIRTUAL_ENV_DIR }}
if ( $_uv_dir:q =~ *:* || $_uv_dir:q =~ *%func* ) goto uv_done

set newline='\
'

alias deactivate 'test $?_OLD_VIRTUAL_PATH != 0 && setenv PATH $_OLD_VIRTUAL_PATH:q && unset _OLD_VIRTUAL_PATH; rehash; test $?_OLD_VIRTUAL_PROMPT != 0 && set prompt=$_OLD_VIRTUAL_PROMPT:q && unset _OLD_VIRTUAL_PROMPT; unsetenv VIRTUAL_ENV; unsetenv VIRTUAL_ENV_PROMPT; test "\!:*" != "nondestructive" && unalias deactivate && unalias pydoc'

# Unset irrelevant variables.
deactivate nondestructive

setenv VIRTUAL_ENV $_uv_dir:q
unset _uv_dir

set _OLD_VIRTUAL_PATH=$PATH:q
setenv PATH $VIRTUAL_ENV:q/{{ BIN_NAME }}:$PATH:q

setenv VIRTUAL_ENV_PROMPT {{ VIRTUAL_PROMPT }}
if ( "$VIRTUAL_ENV_PROMPT:q" == "" ) then
    setenv VIRTUAL_ENV_PROMPT $VIRTUAL_ENV:t:q
endif

if ( $?VIRTUAL_ENV_DISABLE_PROMPT ) then
    if ( "$VIRTUAL_ENV_DISABLE_PROMPT:q" == "" ) then
        set do_prompt = "1"
    else
        set do_prompt = "0"
    endif
else
    set do_prompt = "1"
endif

if ( $do_prompt == "1" ) then
    # Could be in a non-interactive environment,
    # in which case, $prompt is undefined and we wouldn't
    # care about the prompt anyway.
    if ( $?prompt ) then
        set _OLD_VIRTUAL_PROMPT=$prompt:q
        if ( $prompt:q =~ *"$newline:q"* ) then
            :
        else if ( $?tcsh ) then
            # Expand the value when displaying the prompt so tcsh treats prompt
            # escapes in the environment name (such as %n) as literal text.
            set prompt = '(%$VIRTUAL_ENV_PROMPT) '$prompt:q
        else if ( ! $?_OLD_VIRTUAL_HISTCHARS && x$VIRTUAL_ENV_PROMPT:q !~ *%m* && \
                  x$VIRTUAL_ENV_PROMPT:q !~ *\!* ) then
            # Classic csh has no literal escape for every prompt sequence.
            set prompt = '('$VIRTUAL_ENV_PROMPT:q') '$prompt:q
        endif
    endif
endif

unset do_prompt

alias pydoc python -m pydoc

rehash

uv_done:
if ( $?_OLD_VIRTUAL_HISTCHARS ) then
    set histchars=$_OLD_VIRTUAL_HISTCHARS:q
    unset _OLD_VIRTUAL_HISTCHARS
endif
if ( $?_uv_dir ) then
    unset _uv_dir
    /bin/sh -c 'echo "Cannot safely add a directory containing a colon or %func to PATH." >&2'
    exit 1
endif
