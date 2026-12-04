use std::env;
use std::fmt::{Display, Formatter};
use std::io;
use std::path::PathBuf;
use std::process::ExitStatus;

use crate::PythonRunnerOutput;
use owo_colors::OwoColorize;
use regex::regex;
use thiserror::Error;
use uv_configuration::BuildOutput;
use uv_distribution_types::IsBuildBackendError;
use uv_errors::{Hinted, Hints};
use uv_normalize::PackageName;
use uv_pep440::Version;
use uv_pep508::RejectedPath;
use uv_types::AnyErrorBuild;

#[derive(Error, Debug, uv_errors::TransparentError)]
pub enum Error {
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Lowering(#[from] uv_distribution::MetadataError),
    #[error(
        "`{0}` does not appear to be a Python project, as neither `pyproject.toml` nor `setup.py` are present in the directory"
    )]
    InvalidSourceDist(RejectedPath),
    #[error("Invalid `pyproject.toml`")]
    InvalidPyprojectTomlSyntax(#[from] toml_edit::TomlError),
    #[error(
        "`pyproject.toml` does not match the required schema. When the `[project]` table is present, `project.name` must be present and non-empty."
    )]
    InvalidPyprojectTomlSchema(#[from] toml_edit::de::Error),
    #[error("`backend-path` entry `{0}` does not exist or is not a directory")]
    InvalidBackendPath(String),
    #[error("`backend-path` entry `{0}` must be a relative path within the source tree")]
    BackendPathOutsideSourceTree(String),
    #[error("Failed to resolve requirements from {0}")]
    RequirementsResolve(&'static str, #[source] AnyErrorBuild),
    #[error("Failed to install requirements from {0}")]
    RequirementsInstall(&'static str, #[source] AnyErrorBuild),
    #[error("Failed to create temporary virtualenv")]
    Virtualenv(#[from] uv_virtualenv::Error),
    // Build backend errors
    #[error("Failed to run `{0}`")]
    CommandFailed(PathBuf, #[source] io::Error),
    #[error("The build backend returned an error")]
    BuildBackend(#[from] BuildBackendError),
    #[error("The build backend returned an error")]
    MissingHeader(#[from] Box<MissingHeaderError>),
    #[error("Failed to build PATH for build script")]
    BuildScriptPath(#[source] env::JoinPathsError),
    #[error("Cyclic build dependency detected for `{0}`")]
    CyclicBuildDependency(PackageName),
    #[error(
        "Extra build requirement `{0}` was declared with `match-runtime = true`, but `{1}` does not declare static metadata, making runtime-matching impossible"
    )]
    UnmatchedRuntime(PackageName, PackageName),
}

impl IsBuildBackendError for Error {
    fn is_user_failure(&self) -> bool {
        match self {
            Self::InvalidSourceDist(_)
            | Self::InvalidPyprojectTomlSyntax(_)
            | Self::InvalidPyprojectTomlSchema(_)
            | Self::InvalidBackendPath(_)
            | Self::BackendPathOutsideSourceTree(_)
            | Self::CommandFailed(..)
            | Self::BuildBackend(_)
            | Self::MissingHeader(_)
            | Self::BuildScriptPath(_)
            | Self::CyclicBuildDependency(_)
            | Self::UnmatchedRuntime(..)
            | Self::Lowering(_) => true,
            Self::RequirementsResolve(_, error) | Self::RequirementsInstall(_, error) => {
                error.is_user_failure()
            }
            Self::Io(_) | Self::Virtualenv(_) => false,
        }
    }

    fn is_build_backend_error(&self) -> bool {
        match self {
            Self::Io(_)
            | Self::Lowering(_)
            | Self::InvalidSourceDist(_)
            | Self::InvalidPyprojectTomlSyntax(_)
            | Self::InvalidPyprojectTomlSchema(_)
            | Self::InvalidBackendPath(_)
            | Self::BackendPathOutsideSourceTree(_)
            | Self::RequirementsResolve(_, _)
            | Self::RequirementsInstall(_, _)
            | Self::Virtualenv(_)
            | Self::CyclicBuildDependency(_)
            | Self::UnmatchedRuntime(_, _) => false,
            Self::CommandFailed(_, _)
            | Self::BuildBackend(_)
            | Self::MissingHeader(_)
            | Self::BuildScriptPath(_) => true,
        }
    }
}

impl Hinted for Error {
    fn hints(&self) -> Hints<'_> {
        match self {
            Self::BuildBackend(_) => Hints::explanation(
                "Build failures usually indicate a problem with the package or the build environment",
            ),
            Self::MissingHeader(err) => {
                let mut hints = Hints::explanation(err.cause.context_message());
                hints.push(err.cause.hint_message());
                hints
            }
            Self::Lowering(err) => err.hints(),
            Self::RequirementsResolve(_, err) | Self::RequirementsInstall(_, err) => err.hints(),
            _ => Hints::none(),
        }
    }
}

#[derive(Debug)]
enum MissingLibrary {
    Header(String),
    Linker(String),
    BuildDependency(String),
    DeprecatedModule(String, Version),
}

#[derive(Debug, Error)]
pub struct MissingHeaderCause {
    missing_library: MissingLibrary,
    package_name: Option<PackageName>,
    package_version: Option<Version>,
    version_id: Option<String>,
}

impl MissingHeaderCause {
    fn display_name(&self) -> Option<String> {
        if let Some(package_name) = &self.package_name {
            Some(if let Some(package_version) = &self.package_version {
                format!("{package_name}@{package_version}")
            } else {
                package_name.to_string()
            })
        } else {
            self.version_id.clone()
        }
    }

    fn context_message(&self) -> String {
        let display_name = self.display_name();
        match &self.missing_library {
            MissingLibrary::Header(header) => format!(
                "The build could not find the \"{}\" header{}",
                header.cyan(),
                display_name.map_or_else(String::new, |name| { format!(" for `{}`", name.cyan()) }),
            ),
            MissingLibrary::Linker(library) => format!(
                "The linker could not find the `{}` library{}",
                library.cyan(),
                display_name.map_or_else(String::new, |name| { format!(" for `{}`", name.cyan()) }),
            ),
            MissingLibrary::BuildDependency(package) => {
                let subject = display_name.map_or_else(
                    || "a package".to_owned(),
                    |name| format!("`{}`", name.cyan()),
                );
                format!(
                    "This error likely indicates that {subject} depends on `{}`, but doesn't declare it as a build dependency",
                    package.cyan(),
                )
            }
            MissingLibrary::DeprecatedModule(package, version) => format!(
                "`{}` was removed from the standard library in Python {version}",
                package.cyan(),
            ),
        }
    }

    fn hint_message(&self) -> String {
        match &self.missing_library {
            MissingLibrary::Header(header) => format!(
                "Install the development package that provides `{}`",
                header.cyan()
            ),
            MissingLibrary::Linker(library) => format!(
                "Install the development package for `{}` (e.g., `{}`)",
                library.cyan(),
                format!("lib{library}-dev").cyan(),
            ),
            MissingLibrary::BuildDependency(package) => {
                hint_build_dependency(self.package_name.as_ref(), package)
            }
            MissingLibrary::DeprecatedModule(package, _) => match &self.package_name {
                Some(package_name) => {
                    let example =
                        self.package_version
                            .as_ref()
                            .map_or_else(String::new, |version| {
                                format!(
                                    " (like `{}`)",
                                    format!("{package_name} >{version}").green()
                                )
                            });
                    format!(
                        "Consider adding a constraint{example} to avoid building a version of `{}` that depends on `{}`.",
                        package_name.cyan(),
                        package.cyan(),
                    )
                }
                None => format!(
                    "Consider adding a constraint to avoid building a package that depends on `{}`.",
                    package.cyan(),
                ),
            },
        }
    }
}

/// Suggest a build dependency without deriving configuration keys from a display identifier.
fn hint_build_dependency(package_name: Option<&PackageName>, package: &str) -> String {
    let first_party = package_name.map_or_else(
        || "the package".to_owned(),
        |name| format!("`{}`", name.cyan()),
    );
    let message = format!(
        "If {first_party} is a first-party package, add `{}` to its `{}`.",
        package.cyan(),
        "build-system.requires".green(),
    );
    if let Some(package_name) = package_name {
        format!(
            "{message} Otherwise, add it to the project's `pyproject.toml` or the script's inline metadata under:\n\
            \n\
                [tool.uv.extra-build-dependencies]\n\
                {} = [\"{}\"]\n\
            \n\
            Alternatively, install `{}` into the environment used by the original command and re-run that command with `{}`.",
            package_name.cyan(),
            package.cyan(),
            package.cyan(),
            "--no-build-isolation".green(),
        )
    } else {
        format!(
            "{message} Otherwise, install `{}` into the environment used by the original command and re-run that command with `{}`.",
            package.cyan(),
            "--no-build-isolation".green(),
        )
    }
}

impl Display for MissingHeaderCause {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}. {}", self.context_message(), self.hint_message())
    }
}

#[derive(Debug, Error)]
pub struct BuildBackendError {
    message: String,
    exit_code: ExitStatus,
    stdout: Vec<String>,
    stderr: Vec<String>,
}

impl Display for BuildBackendError {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({})", self.message, self.exit_code)?;

        let mut non_empty = false;

        if self.stdout.iter().any(|line| !line.trim().is_empty()) {
            write!(f, "\n\n{}\n{}", "[stdout]".red(), self.stdout.join("\n"))?;
            non_empty = true;
        }

        if self.stderr.iter().any(|line| !line.trim().is_empty()) {
            write!(f, "\n\n{}\n{}", "[stderr]".red(), self.stderr.join("\n"))?;
            non_empty = true;
        }

        if non_empty {
            writeln!(f)?;
        }

        Ok(())
    }
}

#[derive(Debug, Error)]
pub struct MissingHeaderError {
    message: String,
    exit_code: ExitStatus,
    stdout: Vec<String>,
    stderr: Vec<String>,
    cause: MissingHeaderCause,
}

impl Display for MissingHeaderError {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({})", self.message, self.exit_code)?;

        if self.stdout.iter().any(|line| !line.trim().is_empty()) {
            write!(f, "\n\n{}\n{}", "[stdout]".red(), self.stdout.join("\n"))?;
        }

        if self.stderr.iter().any(|line| !line.trim().is_empty()) {
            write!(f, "\n\n{}\n{}", "[stderr]".red(), self.stderr.join("\n"))?;
        }

        Ok(())
    }
}

impl Error {
    /// Construct an [`Error`] from the output of a failed command.
    pub(crate) fn from_command_output(
        message: String,
        output: PythonRunnerOutput,
        level: BuildOutput,
        name: Option<&PackageName>,
        version: Option<&Version>,
        version_id: Option<&str>,
    ) -> Self {
        // e.g. `pygraphviz/graphviz_wrap.c:3020:10: fatal error: graphviz/cgraph.h: No such file or directory`
        let missing_header_re_gcc = regex!(
            r".*\.(?:c|c..|h|h..):\d+:\d+: fatal error: (.*\.(?:h|h..)): No such file or directory"
        );
        // e.g. `pygraphviz/graphviz_wrap.c:3023:10: fatal error: 'graphviz/cgraph.h' file not found`
        let missing_header_re_clang =
            regex!(r".*\.(?:c|c..|h|h..):\d+:\d+: fatal error: '(.*\.(?:h|h..))' file not found");
        // e.g. `pygraphviz/graphviz_wrap.c(3023): fatal error C1083: Cannot open include file: 'graphviz/cgraph.h': No such file or directory`
        let missing_header_re_msvc = regex!(
            r".*\.(?:c|c..|h|h..)\(\d+\): fatal error C1083: Cannot open include file: '(.*\.(?:h|h..))': No such file or directory"
        );
        // e.g. `/usr/bin/ld: cannot find -lncurses: No such file or directory`
        let ld_not_found_re =
            regex!(r"/usr/bin/ld: cannot find -l([a-zA-Z10-9]+): No such file or directory");
        // e.g. `error: invalid command 'bdist_wheel'`
        let wheel_not_found_re = regex!(r"error: invalid command 'bdist_wheel'");
        // e.g. `ModuleNotFoundError: No module named 'distutils'`
        let distutils_not_found_re = regex!(r"ModuleNotFoundError: No module named 'distutils'");
        // e.g. `ModuleNotFoundError`
        let module_not_found = regex!(r#"ModuleNotFoundError: No module named ['"]([^'"]+)['"]"#);

        // In the cases I've seen it was the 5th and 3rd last line (see test case), 10 seems like a reasonable cutoff.
        let missing_library = output.stderr.iter().rev().take(10).find_map(|line| {
            if let Some((_, [header])) = missing_header_re_gcc
                .captures(line.trim())
                .or(missing_header_re_clang.captures(line.trim()))
                .or(missing_header_re_msvc.captures(line.trim()))
                .map(|c| c.extract())
            {
                Some(MissingLibrary::Header(header.to_string()))
            } else if let Some((_, [library])) =
                ld_not_found_re.captures(line.trim()).map(|c| c.extract())
            {
                Some(MissingLibrary::Linker(library.to_string()))
            } else if wheel_not_found_re.is_match(line.trim()) {
                Some(MissingLibrary::BuildDependency("wheel".to_string()))
            } else if distutils_not_found_re.is_match(line.trim()) {
                Some(MissingLibrary::DeprecatedModule(
                    "distutils".to_string(),
                    Version::new([3, 12]),
                ))
            } else if let Some(caps) = module_not_found.captures(line.trim()) {
                if let Some(module_match) = caps.get(1) {
                    let module_name = module_match.as_str();
                    let package_name = match crate::pipreqs::MODULE_MAPPING.lookup(module_name) {
                        Some(package) => package.to_string(),
                        None => module_name.to_string(),
                    };
                    Some(MissingLibrary::BuildDependency(package_name))
                } else {
                    None
                }
            } else {
                None
            }
        });

        if let Some(missing_library) = missing_library {
            return match level {
                BuildOutput::Stderr | BuildOutput::Quiet => {
                    Self::MissingHeader(Box::new(MissingHeaderError {
                        message,
                        exit_code: output.status,
                        stdout: vec![],
                        stderr: vec![],
                        cause: MissingHeaderCause {
                            missing_library,
                            package_name: name.cloned(),
                            package_version: version.cloned(),
                            version_id: version_id.map(ToString::to_string),
                        },
                    }))
                }
                BuildOutput::Debug => Self::MissingHeader(Box::new(MissingHeaderError {
                    message,
                    exit_code: output.status,
                    stdout: output.stdout,
                    stderr: output.stderr,
                    cause: MissingHeaderCause {
                        missing_library,
                        package_name: name.cloned(),
                        package_version: version.cloned(),
                        version_id: version_id.map(ToString::to_string),
                    },
                })),
            };
        }

        match level {
            BuildOutput::Stderr | BuildOutput::Quiet => Self::BuildBackend(BuildBackendError {
                message,
                exit_code: output.status,
                stdout: vec![],
                stderr: vec![],
            }),
            BuildOutput::Debug => Self::BuildBackend(BuildBackendError {
                message,
                exit_code: output.status,
                stdout: output.stdout,
                stderr: output.stderr,
            }),
        }
    }
}

#[cfg(test)]
mod test {
    use std::assert_matches;

    use crate::{Error, PythonRunnerOutput};
    use indoc::indoc;
    use std::process::ExitStatus;
    use std::str::FromStr;
    use uv_configuration::BuildOutput;
    use uv_errors::{ErrorWithHints, Hinted};
    use uv_normalize::PackageName;
    use uv_pep440::Version;

    fn format_error_with_hints(err: &Error) -> String {
        // Unix uses exit status, Windows uses exit code.
        let formatted = std::error::Error::source(err)
            .unwrap()
            .to_string()
            .replace("exit status: ", "exit code: ");
        let formatted = ErrorWithHints::new(formatted, err.hints()).to_string();
        anstream::adapter::strip_str(&formatted).to_string()
    }

    #[test]
    fn missing_header() {
        let output = PythonRunnerOutput {
            status: ExitStatus::default(), // This is wrong but `from_raw` is platform-gated.
            stdout: indoc!(r"
                running bdist_wheel
                running build
                [...]
                creating build/temp.linux-x86_64-cpython-39/pygraphviz
                gcc -Wno-unused-result -Wsign-compare -DNDEBUG -g -fwrapv -O3 -Wall -DOPENSSL_NO_SSL3 -fPIC -DSWIG_PYTHON_STRICT_BYTE_CHAR -I/tmp/.tmpy6vVes/.venv/include -I/home/konsti/.pyenv/versions/3.9.18/include/python3.9 -c pygraphviz/graphviz_wrap.c -o build/temp.linux-x86_64-cpython-39/pygraphviz/graphviz_wrap.o
                "
            ).lines().map(ToString::to_string).collect(),
            stderr: indoc!(r#"
                warning: no files found matching '*.png' under directory 'doc'
                warning: no files found matching '*.txt' under directory 'doc'
                [...]
                no previously-included directories found matching 'doc/build'
                pygraphviz/graphviz_wrap.c:3020:10: fatal error: graphviz/cgraph.h: No such file or directory
                 3020 | #include "graphviz/cgraph.h"
                      |          ^~~~~~~~~~~~~~~~~~~
                compilation terminated.
                error: command '/usr/bin/gcc' failed with exit code 1
                "#
            ).lines().map(ToString::to_string).collect(),
        };

        let err = Error::from_command_output(
            "Failed building wheel through setup.py".to_string(),
            output,
            BuildOutput::Debug,
            None,
            None,
            Some("pygraphviz-1.11"),
        );

        assert_matches!(err, Error::MissingHeader { .. });
        let formatted = format_error_with_hints(&err);
        insta::assert_snapshot!(formatted, @r#"
        Failed building wheel through setup.py (exit code: 0)

        [stdout]
        running bdist_wheel
        running build
        [...]
        creating build/temp.linux-x86_64-cpython-39/pygraphviz
        gcc -Wno-unused-result -Wsign-compare -DNDEBUG -g -fwrapv -O3 -Wall -DOPENSSL_NO_SSL3 -fPIC -DSWIG_PYTHON_STRICT_BYTE_CHAR -I/tmp/.tmpy6vVes/.venv/include -I/home/konsti/.pyenv/versions/3.9.18/include/python3.9 -c pygraphviz/graphviz_wrap.c -o build/temp.linux-x86_64-cpython-39/pygraphviz/graphviz_wrap.o

        [stderr]
        warning: no files found matching '*.png' under directory 'doc'
        warning: no files found matching '*.txt' under directory 'doc'
        [...]
        no previously-included directories found matching 'doc/build'
        pygraphviz/graphviz_wrap.c:3020:10: fatal error: graphviz/cgraph.h: No such file or directory
         3020 | #include "graphviz/cgraph.h"
              |          ^~~~~~~~~~~~~~~~~~~
        compilation terminated.
        error: command '/usr/bin/gcc' failed with exit code 1

        info: The build could not find the "graphviz/cgraph.h" header for `pygraphviz-1.11`
        hint: Install the development package that provides `graphviz/cgraph.h`
        "#);
    }

    #[test]
    fn missing_linker_library() {
        let output = PythonRunnerOutput {
            status: ExitStatus::default(), // This is wrong but `from_raw` is platform-gated.
            stdout: Vec::new(),
            stderr: indoc!(
                r"
               1099 |     n = strlen(p);
                    |         ^~~~~~~~~
               /usr/bin/ld: cannot find -lncurses: No such file or directory
               collect2: error: ld returned 1 exit status
               error: command '/usr/bin/x86_64-linux-gnu-gcc' failed with exit code 1"
            )
            .lines()
            .map(ToString::to_string)
            .collect(),
        };

        let err = Error::from_command_output(
            "Failed building wheel through setup.py".to_string(),
            output,
            BuildOutput::Debug,
            None,
            None,
            Some("pygraphviz-1.11"),
        );
        assert_matches!(err, Error::MissingHeader { .. });
        let formatted = format_error_with_hints(&err);
        insta::assert_snapshot!(formatted, @"
        Failed building wheel through setup.py (exit code: 0)

        [stderr]
        1099 |     n = strlen(p);
             |         ^~~~~~~~~
        /usr/bin/ld: cannot find -lncurses: No such file or directory
        collect2: error: ld returned 1 exit status
        error: command '/usr/bin/x86_64-linux-gnu-gcc' failed with exit code 1

        info: The linker could not find the `ncurses` library for `pygraphviz-1.11`
        hint: Install the development package for `ncurses` (e.g., `libncurses-dev`)
        ");
    }

    #[test]
    fn missing_wheel_package() {
        let output = PythonRunnerOutput {
            status: ExitStatus::default(), // This is wrong but `from_raw` is platform-gated.
            stdout: Vec::new(),
            stderr: indoc!(
                r"
            usage: setup.py [global_opts] cmd1 [cmd1_opts] [cmd2 [cmd2_opts] ...]
               or: setup.py --help [cmd1 cmd2 ...]
               or: setup.py --help-commands
               or: setup.py cmd --help

            error: invalid command 'bdist_wheel'"
            )
            .lines()
            .map(ToString::to_string)
            .collect(),
        };

        let err = Error::from_command_output(
            "Failed building wheel through setup.py".to_string(),
            output,
            BuildOutput::Debug,
            None,
            None,
            Some("pygraphviz-1.11"),
        );
        assert_matches!(err, Error::MissingHeader { .. });
        let formatted = format_error_with_hints(&err);
        insta::assert_snapshot!(formatted, @"
        Failed building wheel through setup.py (exit code: 0)

        [stderr]
        usage: setup.py [global_opts] cmd1 [cmd1_opts] [cmd2 [cmd2_opts] ...]
           or: setup.py --help [cmd1 cmd2 ...]
           or: setup.py --help-commands
           or: setup.py cmd --help

        error: invalid command 'bdist_wheel'

        info: This error likely indicates that `pygraphviz-1.11` depends on `wheel`, but doesn't declare it as a build dependency
        hint: If the package is a first-party package, add `wheel` to its `build-system.requires`. Otherwise, install `wheel` into the environment used by the original command and re-run that command with `--no-build-isolation`.
        ");
    }

    #[test]
    fn missing_distutils() {
        let output = PythonRunnerOutput {
            status: ExitStatus::default(), // This is wrong but `from_raw` is platform-gated.
            stdout: Vec::new(),
            stderr: indoc!(
                r"
                import distutils.core
                ModuleNotFoundError: No module named 'distutils'
                "
            )
            .lines()
            .map(ToString::to_string)
            .collect(),
        };

        let err = Error::from_command_output(
            "Failed building wheel through setup.py".to_string(),
            output,
            BuildOutput::Debug,
            Some(&PackageName::from_str("pygraphviz").unwrap()),
            Some(&Version::new([1, 11])),
            Some("pygraphviz-1.11"),
        );
        assert_matches!(err, Error::MissingHeader { .. });
        let formatted = format_error_with_hints(&err);
        insta::assert_snapshot!(formatted, @"
        Failed building wheel through setup.py (exit code: 0)

        [stderr]
        import distutils.core
        ModuleNotFoundError: No module named 'distutils'

        info: `distutils` was removed from the standard library in Python 3.12
        hint: Consider adding a constraint (like `pygraphviz >1.11`) to avoid building a version of `pygraphviz` that depends on `distutils`.
        ");
    }
}
