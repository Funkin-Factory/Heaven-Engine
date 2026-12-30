//! How much of a title the window's title bar has room for (`window_title_columns`).
//!
//! Windows is asked for the room and the text is measured with the font of the bar. On the other
//! systems the desktop usually draws the bar and does not say how, so it is a low estimate.

use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use bevy::prelude::*;
use bevy::window::{PrimaryWindow, RawHandleWrapper, WindowMode};

use super::window_title::{MAX_TITLE_CHARS, breaks_title_line};

/// What winit sends on Wayland.
const MAX_TITLE_BYTES: usize = 1024;
/// Answers a [`TitleBar`] remembers. A script asks for a few texts, over and over.
const MAX_ANSWERS: usize = 32;

/// The title bar of the game window; `None` in fullscreen and where windows have none. There is
/// one window for the whole run.
static TITLE_BAR: Mutex<Option<Arc<TitleBar>>> = Mutex::new(None);

pub(crate) fn current_title_bar() -> Option<Arc<TitleBar>> {
    TITLE_BAR
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// What the room for the title depends on.
#[derive(Clone, Copy, Debug, PartialEq)]
struct BarWindow {
    size_px: UVec2,
    scale: f32,
    /// `HWND` on Windows, once the window exists.
    native: Option<isize>,
}

/// The bar of a window that has not changed size, scale or mode. Nothing is measured until a
/// script asks, and each text only once.
#[derive(Debug)]
pub(crate) struct TitleBar {
    window: BarWindow,
    ruler: OnceLock<Ruler>,
    answers: Mutex<Vec<(String, usize)>>,
}

impl TitleBar {
    fn new(window: BarWindow) -> Self {
        Self {
            window,
            ruler: OnceLock::new(),
            answers: Mutex::new(Vec::new()),
        }
    }

    /// A bar of a window `width` logical pixels wide, always estimated.
    #[cfg(test)]
    pub(crate) fn estimated(width: u32) -> Self {
        Self::new(BarWindow {
            size_px: UVec2::new(width, 720),
            scale: 1.0,
            native: None,
        })
    }

    /// How many copies of `text` in a row fit.
    pub(crate) fn columns(&self, text: &str) -> usize {
        if text.is_empty() || text.len() > MAX_TITLE_BYTES {
            return 0;
        }
        let mut answers = self.answers.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, columns)) = answers.iter().find(|(known, _)| known == text) {
            return *columns;
        }
        let ruler = self.ruler.get_or_init(|| Ruler::new(self.window));
        let columns = ruler.columns(text);
        if answers.len() == MAX_ANSWERS {
            answers.clear();
        }
        answers.push((text.to_string(), columns));
        columns
    }

    #[cfg(test)]
    pub(crate) fn remembered(&self) -> usize {
        self.answers.lock().unwrap().len()
    }
}

/// Checks the text a script asks about.
pub(crate) fn check_columns_text(text: &str) -> Result<(), String> {
    if text.is_empty() {
        return Err("expected a character, got an empty text".to_string());
    }
    if text.chars().any(breaks_title_line) {
        return Err("a title cannot have line breaks or control characters".to_string());
    }
    Ok(())
}

#[derive(Debug)]
enum Ruler {
    #[cfg(windows)]
    Windows(windows_bar::Measured),
    Estimate {
        room: f32,
    },
}

impl Ruler {
    fn new(window: BarWindow) -> Self {
        #[cfg(windows)]
        if let Some(measured) = windows_bar::Measured::new(window) {
            return Self::Windows(measured);
        }
        Self::Estimate {
            room: estimated_room(window.size_px.x as f32 / window.scale),
        }
    }

    fn columns(&self, text: &str) -> usize {
        match self {
            #[cfg(windows)]
            Self::Windows(measured) => {
                let width = measured
                    .text_width(text)
                    .unwrap_or_else(|| estimated_width(text) * measured.scale);
                copies_that_fit(text, width, measured.room)
                    .min(windows_bar::MAX_DRAWN_UNITS / text.encode_utf16().count())
            }
            Self::Estimate { room } => copies_that_fit(text, estimated_width(text), *room),
        }
    }
}

/// Copies of a `text` (not empty) of this width that fit in `room` and in the longest title.
pub(crate) fn copies_that_fit(text: &str, width: f32, room: f32) -> usize {
    let longest = (MAX_TITLE_CHARS / text.chars().count()).min(MAX_TITLE_BYTES / text.len());
    if width <= 0.0 {
        return longest;
    }
    // Past the largest integer it stays there, and below zero it is zero.
    ((room / width) as usize).min(longest)
}

/// Room for the title in a window `width` logical pixels wide: three buttons with their margins,
/// and the same on the other side, because many desktops center the title.
fn estimated_room(width: f32) -> f32 {
    const SIDE: f32 = 120.0;
    (width - 2.0 * SIDE).max(0.0)
}

/// Logical pixels `text` takes at most in the fonts that desktops use, which are up to 11 pt bold.
fn estimated_width(text: &str) -> f32 {
    text.chars()
        .map(|c| match c {
            'W' | 'M' | 'm' | 'w' | '@' | '%' | '&' => 16.0,
            ' '..='~' => 11.0,
            // Accented letters, other alphabets, symbols, Chinese or Japanese, emojis.
            _ => 20.0,
        })
        .sum()
}

/// Replaces [`TITLE_BAR`] when the window changes size, scale or mode. It runs before the scripts.
pub(crate) fn track_title_bar(
    windows: Query<(&Window, Option<&RawHandleWrapper>), With<PrimaryWindow>>,
) {
    let Ok((window, handle)) = windows.single() else {
        return;
    };
    let native = handle.and_then(native_window);
    let mut bar = TITLE_BAR.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(changed) = changed_bar(bar.as_deref(), window, native) {
        *bar = changed;
    }
}

/// The bar `window` has now, if it is not `bar`.
#[expect(
    clippy::option_option,
    reason = "the outer one is whether it changed; the inner one, whether there is a bar"
)]
pub(crate) fn changed_bar(
    bar: Option<&TitleBar>,
    window: &Window,
    native: Option<isize>,
) -> Option<Option<Arc<TitleBar>>> {
    let has_bar = window.mode == WindowMode::Windowed
        && window.decorations
        && !cfg!(any(target_os = "android", target_os = "ios"));
    if !has_bar {
        return bar.is_some().then_some(None);
    }
    let now = BarWindow {
        size_px: window.physical_size(),
        scale: window.resolution.base_scale_factor(),
        native,
    };
    // A minimized window has no size: keep what it had.
    if now.size_px.x == 0 || bar.is_some_and(|bar| bar.window == now) {
        return None;
    }
    Some(Some(Arc::new(TitleBar::new(now))))
}

#[cfg(windows)]
fn native_window(handle: &RawHandleWrapper) -> Option<isize> {
    match handle.get_window_handle() {
        raw_window_handle::RawWindowHandle::Win32(handle) => Some(handle.hwnd.get()),
        _ => None,
    }
}

#[cfg(not(windows))]
fn native_window(_: &RawHandleWrapper) -> Option<isize> {
    None
}

#[cfg(windows)]
mod windows_bar {
    use std::ffi::c_void;

    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::Graphics::DirectWrite::{
        DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_ITALIC,
        DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT, DWRITE_TEXT_METRICS, DWriteCreateFactory,
        IDWriteFactory, IDWriteTextFormat,
    };
    use windows::Win32::Graphics::Dwm::{DWMWA_CAPTION_BUTTON_BOUNDS, DwmGetWindowAttribute};
    use windows::Win32::UI::HiDpi::{GetSystemMetricsForDpi, SystemParametersInfoForDpi};
    use windows::Win32::UI::WindowsAndMessaging::{
        NONCLIENTMETRICSW, SM_CXSMICON, SPI_GETNONCLIENTMETRICS,
    };
    use windows::core::{HSTRING, PCWSTR, w};

    use super::BarWindow;

    /// UTF-16 units that Windows 11 draws of a title, however wide the bar is.
    pub(super) const MAX_DRAWN_UNITS: usize = 254;

    /// Copies measured together, so that the space between two of them counts.
    const MEASURED_COPIES: usize = 16;

    /// Room and font of the title bar, in physical pixels.
    ///
    /// Windows draws the title with DirectWrite: GDI rounds each character to whole pixels and
    /// takes other fonts for those that the bar's lacks.
    #[derive(Debug)]
    pub(super) struct Measured {
        pub(super) room: f32,
        pub(super) scale: f32,
        factory: IDWriteFactory,
        format: IDWriteTextFormat,
    }

    impl Measured {
        /// It must not send messages to the window: scripts run in other threads and it would wait
        /// for the main one.
        pub(super) fn new(window: BarWindow) -> Option<Self> {
            let dpi = (window.scale * 96.0).round() as u32;
            let hwnd = HWND(window.native? as *mut c_void);
            let room = title_room(hwnd, window, dpi)?;
            let (factory, format) = caption_font(dpi)?;
            Some(Self {
                room,
                scale: window.scale,
                factory,
                format,
            })
        }

        /// Width of one copy of `text` among others.
        pub(super) fn text_width(&self, text: &str) -> Option<f32> {
            let copies: Vec<u16> = text.repeat(MEASURED_COPIES).encode_utf16().collect();
            let mut metrics = DWRITE_TEXT_METRICS::default();
            // SAFETY: the format and the factory are live COM objects, `copies` outlives the call
            // that copies it and `metrics` is a valid place for the result.
            unsafe {
                self.factory
                    .CreateTextLayout(&copies, &self.format, f32::MAX, f32::MAX)
                    .and_then(|layout| layout.GetMetrics(&mut metrics))
            }
            .ok()?;
            Some(metrics.widthIncludingTrailingWhitespace / MEASURED_COPIES as f32)
        }
    }

    /// From the end of the icon to the first button.
    fn title_room(hwnd: HWND, window: BarWindow, dpi: u32) -> Option<f32> {
        /// Logical pixels around the icon, measured on Windows 11.
        const ICON_MARGINS: f32 = 13.0;

        let mut buttons = RECT::default();
        // SAFETY: this attribute is a RECT, and the size passed is that of `buttons`. An old
        // handle only makes it fail.
        unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_CAPTION_BUTTON_BOUNDS,
                (&raw mut buttons).cast(),
                size_of::<RECT>() as u32,
            )
        }
        .ok()?;
        // Only their width: right after a change of size they may still be where they were.
        let buttons_width = buttons.right - buttons.left;
        if buttons_width <= 0 {
            return None;
        }
        // SAFETY: it takes no pointers.
        let icon = unsafe { GetSystemMetricsForDpi(SM_CXSMICON, dpi) };
        let taken = (buttons_width + icon) as f32 + (ICON_MARGINS * window.scale).ceil();
        Some((window.size_px.x as f32 - taken).max(0.0))
    }

    /// The font that the user's Windows has for title bars at this scale.
    fn caption_font(dpi: u32) -> Option<(IDWriteFactory, IDWriteTextFormat)> {
        let mut metrics = NONCLIENTMETRICSW {
            cbSize: size_of::<NONCLIENTMETRICSW>() as u32,
            ..Default::default()
        };
        // SAFETY: `metrics` is the structure this action fills, with its size set.
        unsafe {
            SystemParametersInfoForDpi(
                SPI_GETNONCLIENTMETRICS.0,
                metrics.cbSize,
                Some((&raw mut metrics).cast()),
                0,
                dpi,
            )
        }
        .ok()?;
        let font = metrics.lfCaptionFont;
        let name_len = font.lfFaceName.iter().position(|&unit| unit == 0);
        let name = font
            .lfFaceName
            .get(..name_len.unwrap_or(font.lfFaceName.len()))?;
        let name = HSTRING::from_wide(name);
        let style = if font.lfItalic == 0 {
            DWRITE_FONT_STYLE_NORMAL
        } else {
            DWRITE_FONT_STYLE_ITALIC
        };
        // SAFETY: the strings are NUL-terminated and outlive the calls, which copy them.
        unsafe {
            let factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok()?;
            let format = factory
                .CreateTextFormat(
                    PCWSTR(name.as_ptr()),
                    None,
                    DWRITE_FONT_WEIGHT(font.lfWeight.clamp(1, 950)),
                    style,
                    DWRITE_FONT_STRETCH_NORMAL,
                    font.lfHeight.unsigned_abs() as f32,
                    w!(""),
                )
                .ok()?;
            Some((factory, format))
        }
    }
}
