//! The drawing side. Containers live in the system compositor, which animates them on its own;
//! what is inside them is painted with Direct2D only when it changes.
pub mod effect;
pub mod gfx;
pub mod glass;
pub mod painter;
pub mod parts;
pub mod sprites;

pub use gfx::{Gfx, Layer};
pub use glass::{Backdrop, Glass, GlassStyle, Shape};
pub use painter::{Align, Bitmap, Face, Painter, Paragraph, TextStyle};
pub use sprites::{EmojiFont, Sprites};
