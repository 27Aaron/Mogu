//! Core media download infrastructure.

pub mod error;
pub mod i18n;
pub mod media;
pub mod model;

pub use error::{Error, Result};
pub use i18n::{Locale, current_locale, init_locale_from_env, set_locale, t, tf};
pub use model::{ContentKind, MediaItem, MediaSource, MediaSourceKind, ResolvedPost, VideoCodec};
