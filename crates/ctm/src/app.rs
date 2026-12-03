//! The application ctm runs for: what its components may send it.
//!
//! A component asks the application for something of its own with
//! [`crate::Outcome::Send`], carrying the application's [`App::Msg`]; the
//! [`crate::Manager`] hands it back as [`crate::Effect::Send`]. The
//! messages are the application's type, so the compiler checks every one:
//! nothing is written as text to be read back.
//!
//! ```
//! use ctm::{App, Outcome};
//!
//! /// An application's own requests.
//! #[derive(Debug)]
//! enum Msg {
//!     Load(String),
//! }
//!
//! struct Mine;
//! impl App for Mine {
//!     type Msg = Msg;
//! }
//!
//! let asked: Outcome<Mine> = Outcome::Send(Msg::Load("energy.json".into()));
//! assert!(matches!(asked, Outcome::Send(Msg::Load(_))));
//! ```

/// An application: the type of the messages its components send it.
pub trait App: 'static {
    /// What a component may ask of the application.
    type Msg: std::fmt::Debug + Send + 'static;
}

/// An application whose components send it nothing: the default, for
/// tests and applications with no requests of their own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoApp {}

impl App for NoApp {
    type Msg = std::convert::Infallible;
}
