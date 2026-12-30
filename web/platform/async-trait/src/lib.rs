//! `async_trait` for the browser build: browser futures are not `Send`, so this is
//! `#[async_trait(?Send)]`. In browsers, upstream crates see this crate under the name
//! `async_trait` (`extern crate liana_web_async_trait as async_trait;` in their `lib.rs`), so their
//! `#[async_trait]` attributes stay as upstream wrote them.

use proc_macro::TokenStream;

#[proc_macro_attribute]
pub fn async_trait(_args: TokenStream, item: TokenStream) -> TokenStream {
    let mut out: TokenStream = "#[::liana_web_std::web::async_trait(?Send)]"
        .parse()
        .expect("a valid attribute");
    out.extend(item);
    out
}
