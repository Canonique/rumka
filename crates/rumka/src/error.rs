// SPDX-FileCopyrightText: 2026 Canonique <contact@canonique.co>
// SPDX-License-Identifier: BSD-3-Clause OR CC0-1.0

//! What can go wrong, and where.

use std::error::Error as StdError;
use std::fmt;
use std::sync::Arc;

/// The result of an operation of this crate.
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// What sort of failure an [`Error`] is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ErrorKind {
    /// The program did not compile.
    Compile,
    /// The program failed while running.
    Runtime,
    /// The program called `exit()`; see [`Error::exit_code`].
    Exit,
    /// A host function returned an error or panicked.
    Host,
    /// A value could not be converted between Rust and Umka.
    Conversion,
    /// There is no such function.
    NotFound,
    /// A hook stopped the program.
    Interrupted,
    /// The interpreter had already terminated: an earlier error or `exit()`
    /// ends it for good.
    Terminated,
    /// The call was refused before anything ran, such as one made from a hook,
    /// from a fiber or with an argument the builder cannot accept.
    Refused,
}

/// A place in a program.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Location {
    /// The file, as it was named to the builder; `import`ed files are shown
    /// relative to the current folder when they are under it.
    pub file: String,
    /// The line, from 1.
    pub line: u32,
    /// The column, from 1. Umka records it for compile errors and warnings only.
    pub column: Option<u32>,
    /// The function, when there is one.
    pub function: Option<String>,
}

impl fmt::Display for Location {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.file, self.line)?;
        if let Some(column) = self.column {
            write!(f, ":{column}")?;
        }
        Ok(())
    }
}

/// One entry of a call stack.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    /// The file, shown as in [`Location::file`].
    pub file: String,
    /// The function.
    pub function: String,
    /// The line, from 1.
    pub line: u32,
}

impl fmt::Display for Frame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}: in {}", self.file, self.line, self.function)
    }
}

/// A diagnostic of the compiler that does not stop it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Warning {
    /// What Umka reports.
    pub message: String,
    /// Where.
    pub location: Location,
}

impl fmt::Display for Warning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: warning: {}", self.location, self.message)
    }
}

/// `count` things, in the plural unless there is one.
pub(crate) fn counted(count: usize, thing: &str) -> String {
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} {thing}{plural}")
}

#[derive(Clone, Debug)]
struct Details {
    kind: ErrorKind,
    message: String,
    location: Option<Location>,
    stack: Vec<Frame>,
    exit_code: Option<i32>,
    source: Option<Arc<dyn StdError + Send + Sync>>,
}

/// A failure of the compiler, of a program or of the host side of a call.
///
/// Displayed as `file:line:column: message`, without the parts that are not
/// known.
#[derive(Clone, Debug)]
pub struct Error(Box<Details>);

impl Error {
    pub(crate) fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Error(Box::new(Details {
            kind,
            message: message.into(),
            location: None,
            stack: Vec::new(),
            exit_code: None,
            source: None,
        }))
    }

    pub(crate) fn refused(message: impl Into<String>) -> Self {
        Error::new(ErrorKind::Refused, message)
    }

    pub(crate) fn conversion(message: impl Into<String>) -> Self {
        Error::new(ErrorKind::Conversion, message)
    }

    /// An error of the host, to be returned from a host function. The script
    /// stops at the line that called the function.
    ///
    /// An [`Error`] of this crate, such as one that came out of a call back into
    /// the script, is passed on as it is.
    pub fn host(error: impl Into<Box<dyn StdError + Send + Sync>>) -> Self {
        match error.into().downcast::<Error>() {
            Ok(error) => *error,
            Err(error) => {
                let mut outer = Error::new(ErrorKind::Host, error.to_string());
                outer.0.source = Some(Arc::from(error));
                outer
            }
        }
    }

    /// Sets the place, unless the error already has one.
    pub(crate) fn with_location(mut self, location: Option<Location>, stack: Vec<Frame>) -> Self {
        if self.0.location.is_none() {
            self.0.location = location;
            self.0.stack = stack;
        }
        self
    }

    pub(crate) fn with_exit_code(mut self, code: i32) -> Self {
        self.0.exit_code = Some(code);
        self
    }

    /// What sort of failure this is.
    #[must_use]
    pub fn kind(&self) -> ErrorKind {
        self.0.kind
    }

    /// The message alone, without the place.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.0.message
    }

    /// Where it happened. For a failing host function this is the line of the
    /// script that called it.
    #[must_use]
    pub fn location(&self) -> Option<&Location> {
        self.0.location.as_ref()
    }

    /// The calls that led to the failure, the innermost first. Empty for compile
    /// errors and for failures outside the script.
    #[must_use]
    pub fn call_stack(&self) -> &[Frame] {
        &self.0.stack
    }

    /// The code given to `exit()`, when [`kind`](Self::kind) is
    /// [`ErrorKind::Exit`].
    #[must_use]
    pub fn exit_code(&self) -> Option<i32> {
        self.0.exit_code
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(location) = &self.0.location {
            write!(f, "{location}: ")?;
        }
        if let Some(code) = self.0.exit_code {
            write!(f, "exit({code})")?;
            if !self.0.message.is_empty() {
                write!(f, ": {}", self.0.message)?;
            }
            Ok(())
        } else {
            f.write_str(&self.0.message)
        }
    }
}

impl StdError for Error {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        self.0.source.as_ref().map(|source| &**source as _)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(column: Option<u32>) -> Location {
        Location {
            file: "a.um".into(),
            line: 3,
            column,
            function: None,
        }
    }

    #[test]
    fn display_names_the_place_that_is_known() {
        let error = Error::new(ErrorKind::Runtime, "boom");
        assert_eq!(error.to_string(), "boom");
        assert_eq!(
            error
                .clone()
                .with_location(Some(place(None)), Vec::new())
                .to_string(),
            "a.um:3: boom"
        );
        assert_eq!(
            error
                .with_location(Some(place(Some(7))), Vec::new())
                .to_string(),
            "a.um:3:7: boom"
        );
    }

    #[test]
    fn display_of_an_exit_gives_the_code() {
        let quiet = Error::new(ErrorKind::Exit, "").with_exit_code(2);
        assert_eq!(quiet.to_string(), "exit(2)");
        let loud = Error::new(ErrorKind::Exit, "done").with_exit_code(0);
        assert_eq!(loud.to_string(), "exit(0): done");
    }

    #[test]
    fn the_first_place_stays() {
        let error = Error::new(ErrorKind::Host, "x")
            .with_location(Some(place(None)), Vec::new())
            .with_location(Some(place(Some(1))), Vec::new());
        assert_eq!(error.location(), Some(&place(None)));
    }

    #[test]
    fn a_host_error_keeps_its_source() {
        let error = Error::host(std::io::Error::other("disk"));
        assert_eq!(error.kind(), ErrorKind::Host);
        assert_eq!(error.message(), "disk");
        assert!(
            error
                .source()
                .is_some_and(<dyn StdError>::is::<std::io::Error>)
        );
    }

    #[test]
    fn an_error_of_this_crate_passes_through_the_host() {
        let error = Error::host(Error::new(ErrorKind::Runtime, "inner"));
        assert_eq!(error.kind(), ErrorKind::Runtime);
        assert!(error.source().is_none());
    }

    #[test]
    fn counts_are_plural_but_for_one() {
        assert_eq!(counted(0, "argument"), "0 arguments");
        assert_eq!(counted(1, "argument"), "1 argument");
        assert_eq!(counted(2, "argument"), "2 arguments");
    }

    #[test]
    fn errors_cross_threads() {
        fn check<T: Send + Sync + 'static>() {}
        check::<Error>();
        check::<Warning>();
    }
}
