//! Contracts shared by every crate and module of the terminal.
//!
//! `term-core` depends on nothing of ours. Modules talk to each other only through
//! [`Command`]s and [`BusEvent`]s, draw into a [`Scene`] and read colors from a [`Theme`].

mod color;
mod command;
mod event;
mod geom;
mod layout;
mod module;
mod scene;
mod theme;

pub use color::Color;
pub use command::{Command, CommandSpec};
pub use event::{
    BusEvent, Event, Handled, Key, KeyChord, KeyEvent, Mods, MouseButton, MouseEvent, MouseKind,
    NamedKey, ScrollUnit,
};
pub use geom::{Point, Rect, Size};
pub use layout::{Axis, Header, Layout, Node, Overlay, OverlayArea, SlotId, Zone, ZoneSide};
pub use module::{Component, Ctx, Effect, Module, ModuleRegistry, Registry, Waker};
pub use scene::{
    Border, Cell, CellAttrs, CellGrid, Image, ImageId, Prim, Scene, TextStyle, Weight,
};
pub use theme::{Theme, ThemeValue, TokenDecl};
