//! Browsers: the page's clipboard, through functions that web/app/static/textbridge.js defines.
//!
//! Writing uses `navigator.clipboard.writeText`. Reading can't be synchronous in browsers, so it
//! returns the last text copied from or pasted into the page.

use crate::ClipboardProvider;

use raw_window_handle::HasDisplayHandle;
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = window, js_name = lianaClipboardWrite, catch)]
    fn clipboard_write(text: &str) -> Result<(), JsValue>;
    #[wasm_bindgen(js_namespace = window, js_name = lianaClipboardRead, catch)]
    fn clipboard_read() -> Result<Option<String>, JsValue>;
}

struct Web;

pub fn connect<W: HasDisplayHandle>(
    _window: &W,
) -> Result<Box<dyn ClipboardProvider>, Box<dyn std::error::Error>> {
    Ok(Box::new(Web))
}

impl ClipboardProvider for Web {
    fn read(&self) -> Result<String, Box<dyn std::error::Error>> {
        match clipboard_read() {
            Ok(Some(text)) => Ok(text),
            _ => Err(Box::new(Error::Empty)),
        }
    }

    fn write(&mut self, contents: String) -> Result<(), Box<dyn std::error::Error>> {
        clipboard_write(&contents)
            .map_err(|_| -> Box<dyn std::error::Error> { Box::new(Error::Unavailable) })
    }
}

#[derive(Debug, Clone, Copy, thiserror::Error)]
enum Error {
    #[error("nothing was copied or pasted in this page yet")]
    Empty,
    #[error("the page's clipboard is unavailable")]
    Unavailable,
}
