//! Images drawn in the terminal (the `images` feature), with
//! ratatui-image: kitty's, iTerm2's or sixel graphics where the terminal
//! has them, half blocks elsewhere.
//!
//! [`Pictures`] knows how the terminal draws images: from what the
//! terminal says of itself in the environment ([`Pictures::from_env`]),
//! or half blocks ([`Pictures::halfblocks`]). It does not ask the
//! terminal on stdin: a terminal that does not answer (tmux) leaves the
//! asking thread reading, and it takes the keys meant for the app. [`Pictures::open`] reads an image into a
//! [`Picture`], which [`PictureView`] draws fitted to an area, its sides
//! kept in proportion.

use std::path::Path;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::widgets::StatefulWidget;
use ratatui_image::StatefulImage;
use ratatui_image::picker::{Picker, ProtocolType};
use ratatui_image::protocol::StatefulProtocol;

/// How the terminal draws images.
pub struct Pictures {
    picker: Picker,
}

impl Pictures {
    /// How the terminal draws images, from its environment: kitty's
    /// graphics (`KITTY_WINDOW_ID`, `TERM=xterm-kitty`), iTerm2's
    /// (`TERM_PROGRAM` iTerm.app or `WezTerm`, `LC_TERMINAL=iTerm2`),
    /// sixel (foot), else half blocks. Its cell's size is ratatui-image's
    /// guess (10 by 20 pixels): an image drawn by kitty's or iTerm2's
    /// protocol fits its area near enough.
    #[must_use]
    pub fn from_env() -> Self {
        let var = |name: &str| std::env::var(name).unwrap_or_default();
        let protocol = if !var("KITTY_WINDOW_ID").is_empty() || var("TERM") == "xterm-kitty" {
            ProtocolType::Kitty
        } else if ["iTerm.app", "WezTerm"].contains(&var("TERM_PROGRAM").as_str())
            || var("LC_TERMINAL") == "iTerm2"
        {
            ProtocolType::Iterm2
        } else if var("TERM").starts_with("foot") {
            ProtocolType::Sixel
        } else {
            ProtocolType::Halfblocks
        };
        let mut picker = Picker::halfblocks();
        picker.set_protocol_type(protocol);
        Self { picker }
    }

    /// Half blocks: two pixels a cell, in any terminal with colour.
    #[must_use]
    pub fn halfblocks() -> Self {
        Self {
            picker: Picker::halfblocks(),
        }
    }

    /// The image at `path`, read and ready to draw.
    ///
    /// # Errors
    ///
    /// Why it cannot be read or decoded.
    pub fn open(&self, path: &Path) -> Result<Picture, String> {
        let decoded = ::image::ImageReader::open(path)
            .map_err(|err| err.to_string())?
            .with_guessed_format()
            .map_err(|err| err.to_string())?
            .decode()
            .map_err(|err| err.to_string())?;
        Ok(Picture {
            protocol: self.picker.new_resize_protocol(decoded),
        })
    }

    /// `image`, ready to draw.
    #[must_use]
    pub fn of(&self, image: ::image::DynamicImage) -> Picture {
        Picture {
            protocol: self.picker.new_resize_protocol(image),
        }
    }
}

/// An image read, ready to draw at any size.
pub struct Picture {
    protocol: StatefulProtocol,
}

/// Draws a [`Picture`] fitted to an area.
pub struct PictureView<'a> {
    picture: &'a mut Picture,
}

impl<'a> PictureView<'a> {
    /// `picture`.
    #[must_use]
    pub const fn new(picture: &'a mut Picture) -> Self {
        Self { picture }
    }

    /// Draws it in `area`.
    pub fn render(self, area: Rect, buf: &mut Buffer) {
        StatefulImage::default().render(area, buf, &mut self.picture.protocol);
    }
}

/// Whether file `name` is an image this module reads, by its extension.
#[must_use]
pub fn is_image(name: &str) -> bool {
    let lower = name.to_lowercase();
    [".png", ".jpg", ".jpeg", ".gif", ".webp"]
        .iter()
        .any(|extension| lower.ends_with(extension))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_drawn_in_half_blocks_fitted_to_its_area() {
        let pictures = Pictures::halfblocks();
        let image = ::image::RgbImage::from_fn(8, 8, |x, _| {
            if x < 4 {
                ::image::Rgb([255, 0, 0])
            } else {
                ::image::Rgb([0, 0, 255])
            }
        });
        let mut picture = pictures.of(::image::DynamicImage::ImageRgb8(image));
        let mut buf = Buffer::empty(Rect::new(0, 0, 8, 4));
        PictureView::new(&mut picture).render(buf.area, &mut buf);
        let drawn = (0..8).filter(|x| buf[(*x, 0)].symbol() != " ").count();
        assert!(drawn > 0, "{buf:?}");
        assert!(is_image("Photo.JPG") && !is_image("notes.txt"));
    }
}
