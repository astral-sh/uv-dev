@REM Copyright (c) 2020-202x The virtualenv developers
@REM
@REM Permission is hereby granted, free of charge, to any person obtaining
@REM a copy of this software and associated documentation files (the
@REM "Software"), to deal in the Software without restriction, including
@REM without limitation the rights to use, copy, modify, merge, publish,
@REM distribute, sublicense, and/or sell copies of the Software, and to
@REM permit persons to whom the Software is furnished to do so, subject to
@REM the following conditions:
@REM
@REM The above copyright notice and this permission notice shall be
@REM included in all copies or substantial portions of the Software.
@REM
@REM THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
@REM EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
@REM MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
@REM NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE
@REM LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION
@REM OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION
@REM WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.

@REM FOR /F transfers one line per assignment. Reject multiline values before
@REM changing the caller's environment. Keep empty and comment lines visible.
@setlocal EnableDelayedExpansion
@for %%v in (PATH PROMPT PYTHONHOME _OLD_VIRTUAL_PATH _OLD_VIRTUAL_PROMPT _OLD_VIRTUAL_PYTHONHOME) do (
    @for /f "skip=1 delims=" %%a in ("x!%%v:;=x!x") do (
        @echo Cannot activate with multiline environment variables. >&2
        @exit /b 1
    )
)
@endlocal

@REM This file is UTF-8 encoded, so we need to update the current code page while executing it
@set "_OLD_CODEPAGE="
@for /f "tokens=2 delims=:." %%a in ('"%SystemRoot%\System32\chcp.com"') do @set _OLD_CODEPAGE=%%a

@if defined _OLD_CODEPAGE (
    @"%SystemRoot%\System32\chcp.com" 65001 > nul
)

@REM Resolve the path with delayed expansion off so literal ! and ^ survive.
@if "!"=="" (
    @setlocal DisableDelayedExpansion
    @set "_UV_DELAYED=1"
) else (
    @setlocal DisableDelayedExpansion
    @set "_UV_DELAYED="
)
@for %%i in ("{{ VIRTUAL_ENV_DIR }}") do @set "VIRTUAL_ENV=%%~fi"
@if not "%VIRTUAL_ENV:;=%"=="%VIRTUAL_ENV%" (
    @endlocal
    @echo Cannot activate a directory containing a semicolon in PATH. >&2
    @call :restore_codepage
    @exit /b 1
)
@for %%i in ("%VIRTUAL_ENV%") do @set "VIRTUAL_ENV_PROMPT=%%~nxi"

@REM If the caller expands !, protect both ^ and ! on the way out of setlocal.
@REM A final unmatched ! makes cmd process the carets even in a path without !.
@if not defined _UV_DELAYED goto :path_ready
@set "VIRTUAL_ENV=%VIRTUAL_ENV:^=^^%"
@set "VIRTUAL_ENV=%VIRTUAL_ENV:!=^!%!"
@set "VIRTUAL_ENV_PROMPT=%VIRTUAL_ENV_PROMPT:^=^^%"
@set "VIRTUAL_ENV_PROMPT=%VIRTUAL_ENV_PROMPT:!=^!%!"
:path_ready
@endlocal & @set "VIRTUAL_ENV=%VIRTUAL_ENV%" & @set "VIRTUAL_ENV_PROMPT=%VIRTUAL_ENV_PROMPT%"

@if "!"=="" (
    @call :activate
    @goto :restore_codepage
)

@REM Delayed expansion inserts values after cmd parses operators and quotes.
@REM If the caller has it off, carry the assignments across endlocal in FOR
@REM variables, which cmd also substitutes after parsing the command.
@setlocal EnableDelayedExpansion
@call :activate
@for /f "delims=" %%a in ("PATH=!PATH!") do (
  @for /f "delims=" %%b in ("PROMPT=!PROMPT!") do (
    @for /f "delims=" %%c in ("VIRTUAL_ENV_PROMPT=!VIRTUAL_ENV_PROMPT!") do (
      @for /f "delims=" %%d in ("_OLD_VIRTUAL_PATH=!_OLD_VIRTUAL_PATH!") do (
        @for /f "delims=" %%e in ("_OLD_VIRTUAL_PROMPT=!_OLD_VIRTUAL_PROMPT!") do (
          @for /f "delims=" %%f in ("_OLD_VIRTUAL_PYTHONHOME=!_OLD_VIRTUAL_PYTHONHOME!") do (
            @endlocal
            @set "%%a"
            @set "%%b"
            @set "%%c"
            @set "%%d"
            @set "%%e"
            @set "%%f"
            @set "PYTHONHOME="
            @goto :restore_codepage
          )
        )
      )
    )
  )
)

:restore_codepage
@if defined _OLD_CODEPAGE (
    @"%SystemRoot%\System32\chcp.com" %_OLD_CODEPAGE% > nul
    @set _OLD_CODEPAGE=
)
@exit /b 0

:activate
@set _UV_QUOTE=^"
@REM The unmatched ! makes cmd process caret escapes even without other bangs.
@set "_UV_PROMPT={{ VIRTUAL_PROMPT }}!"
@if defined _UV_PROMPT @set "VIRTUAL_ENV_PROMPT=!_UV_PROMPT!"
@set "_UV_PROMPT="
@set "_UV_QUOTE="

@if defined _OLD_VIRTUAL_PROMPT @set "PROMPT=!_OLD_VIRTUAL_PROMPT!"
@if not defined VIRTUAL_ENV_DISABLE_PROMPT (
    @if not defined PROMPT @set "PROMPT=$P$G"
    @set "_OLD_VIRTUAL_PROMPT=!PROMPT!"
    @REM cmd interprets dollar escapes when displaying the prompt.
    @set "PROMPT=(!VIRTUAL_ENV_PROMPT:$=$$!) !PROMPT!"
)

@if not defined _OLD_VIRTUAL_PYTHONHOME @set "_OLD_VIRTUAL_PYTHONHOME=!PYTHONHOME!"
@set "PYTHONHOME="

@if not defined _OLD_VIRTUAL_PATH @set "_OLD_VIRTUAL_PATH=!PATH!"
@set "PATH=!VIRTUAL_ENV!\{{ BIN_NAME }};!_OLD_VIRTUAL_PATH!"
