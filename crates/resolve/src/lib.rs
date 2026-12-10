//! [`load`] finds the packages of a repository from its manifests, and [`surface()`] lists what
//! a consumer reaches from a package's entry `return`, plus the types it exports or names.
//! Requires follow Rojo rules; whatever cannot be followed is [`Unresolved`], never a guess.

mod modules;
mod project;
mod surface;

pub use project::{Note, Package, Project, Source, SourceKind, load};
pub use surface::{
    CommentRun, DeclRef, FieldRef, ItemKind, Location, Overlay, PublicItem, Reason, Surface, TypeName, Unresolved,
    Via, surface, surface_with, type_names,
};
