//! Typing, copy and paste for Liana's text fields in browsers, phones included.
//!
//! iced draws everything on a canvas and its browser backend has no on-screen keyboard support:
//! a phone never shows its keyboard for a canvas. So after every update (and twice a second, for
//! scrolling) this collects where the text fields are and which one has the focus, and hands it
//! to `static/textbridge.js`. When a tap lands on a text field, that script focuses a hidden
//! textarea, which brings up the keyboard, and forwards what is typed or pasted in it to the
//! canvas as key presses. Nothing of Liana's own screens changes.

use iced::advanced::widget::operation::{Focusable, Operation, Outcome, Scrollable, TextInput};
use iced::advanced::widget::{operate, Id};
use iced::{Rectangle, Task, Vector};
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = window, js_name = lianaTextFields, catch)]
    fn text_fields(rects: &[f32], focused: i32, scale: f32) -> Result<(), JsValue>;
}

/// The text fields on screen, in logical pixels, and the index of the focused one.
#[derive(Debug, Clone, Default)]
pub struct Fields {
    rects: Vec<f32>,
    focused: Option<usize>,
}

/// Find the text fields on screen.
pub fn scan() -> Task<Fields> {
    operate(Scan::default())
}

/// Hand them to the page's script. `scale` is the app's scale factor (logical to CSS pixels).
pub fn publish(fields: &Fields, scale: f32) {
    let focused = fields.focused.map(|i| i as i32).unwrap_or(-1);
    let _ = text_fields(&fields.rects, focused, scale);
}

#[derive(Default)]
struct Scan {
    fields: Fields,
    /// Scroll offsets of the enclosing scrollables.
    offsets: Vec<Vector>,
    /// The offset of a scrollable, for the traversal of its content that follows.
    pending: Vector,
    /// The last text field and focusable widget seen: a text field reports both, in either
    /// order depending on the iced version.
    last_text: Option<Rectangle>,
    last_focusable: Option<(Rectangle, bool)>,
}

impl Scan {
    fn offset(&self) -> Vector {
        self.offsets.last().copied().unwrap_or(Vector::ZERO)
    }
}

impl Operation<Fields> for Scan {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<Fields>)) {
        let offset = self.offset() + std::mem::replace(&mut self.pending, Vector::ZERO);
        self.offsets.push(offset);
        operate(self);
        self.offsets.pop();
    }

    fn container(&mut self, _id: Option<&Id>, _bounds: Rectangle) {
        self.pending = Vector::ZERO;
    }

    fn scrollable(
        &mut self,
        _id: Option<&Id>,
        _bounds: Rectangle,
        _content_bounds: Rectangle,
        translation: Vector,
        _state: &mut dyn Scrollable,
    ) {
        self.pending = translation;
    }

    fn text_input(&mut self, _id: Option<&Id>, bounds: Rectangle, _state: &mut dyn TextInput) {
        let offset = self.offset();
        self.fields.rects.extend([
            bounds.x - offset.x,
            bounds.y - offset.y,
            bounds.width,
            bounds.height,
        ]);
        self.last_text = Some(bounds);
        if self.last_focusable == Some((bounds, true)) {
            self.fields.focused = Some(self.fields.rects.len() / 4 - 1);
        }
    }

    fn focusable(&mut self, _id: Option<&Id>, bounds: Rectangle, state: &mut dyn Focusable) {
        let focused = state.is_focused();
        self.last_focusable = Some((bounds, focused));
        if focused && self.last_text == Some(bounds) {
            self.fields.focused = Some(self.fields.rects.len() / 4 - 1);
        }
    }

    fn finish(&self) -> Outcome<Fields> {
        Outcome::Some(self.fields.clone())
    }
}
