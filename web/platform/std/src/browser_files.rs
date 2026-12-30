//! Files from and to the user's device, for import and export: browsers give no file paths.

use crate::fs;
use futures_channel::oneshot;
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
};
use wasm_bindgen::{closure::Closure, JsCast, JsValue};

/// Files written under this directory are downloaded by the browser (see `fs::File`).
pub const DOWNLOADS: &str = "/downloads";
/// Files picked by the user are copied under this directory.
pub const UPLOADS: &str = "/uploads";

/// Hand these bytes to the browser as a download named `name`.
pub fn download(name: &str, bytes: &[u8]) {
    if let Err(e) = try_download(name, bytes) {
        log::error!("Download of {} failed: {:?}", name, e);
    }
}

fn try_download(name: &str, bytes: &[u8]) -> Result<(), JsValue> {
    let window = web_sys::window().ok_or("no window")?;
    let document = window.document().ok_or("no document")?;
    let parts = js_sys::Array::of1(&js_sys::Uint8Array::from(bytes));
    let blob = web_sys::Blob::new_with_u8_array_sequence(&parts)?;
    let url = web_sys::Url::create_object_url_with_blob(&blob)?;
    let a: web_sys::HtmlAnchorElement = document.create_element("a")?.dyn_into()?;
    a.set_href(&url);
    a.set_download(name);
    a.style().set_property("display", "none")?;
    document.body().ok_or("no body")?.append_child(&a)?;
    a.click();
    a.remove();
    let revoke = Closure::once_into_js(move || {
        let _ = web_sys::Url::revoke_object_url(&url);
    });
    window.set_timeout_with_callback_and_timeout_and_arguments_0(revoke.unchecked_ref(), 60_000)?;
    Ok(())
}

/// Ask the user for a file, copy it into the virtual file system and return its path.
/// `None` if the user cancelled.
pub async fn pick() -> Option<PathBuf> {
    match try_pick().await {
        Ok(path) => path,
        Err(e) => {
            log::error!("Picking a file failed: {:?}", e);
            None
        }
    }
}

thread_local! {
    static NEXT_PICK_FROM_CLOUD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The cloud drive bridge of the page (`window.lianaCloud`, see web/app/static/cloud.js),
/// if the page has one and it is configured.
fn cloud() -> Option<JsValue> {
    let window: JsValue = web_sys::window()?.into();
    let cloud = js_sys::Reflect::get(&window, &"lianaCloud".into()).ok()?;
    let available = call(&cloud, "available", &[]).ok()?;
    available.is_truthy().then_some(cloud)
}

fn call(target: &JsValue, method: &str, args: &[JsValue]) -> Result<JsValue, JsValue> {
    let f: js_sys::Function = js_sys::Reflect::get(target, &method.into())?.dyn_into()?;
    f.apply(target, &args.iter().collect::<js_sys::Array>())
}

/// Whether wallet backups can be kept in a cloud drive from this page.
pub fn cloud_available() -> bool {
    cloud().is_some()
}

/// Title of the wallet import screen's entry restoring from the cloud drives the page
/// offers (Google Drive, iCloud Drive or both).
pub fn cloud_restore_label() -> String {
    cloud()
        .and_then(|cloud| call(&cloud, "restoreLabel", &[]).ok())
        .and_then(|label| label.as_string())
        .unwrap_or_else(|| "Restore from a cloud backup".to_string())
}

/// Make the next [`pick`] choose a backup from the cloud drive instead of a local file.
pub fn pick_next_from_cloud() {
    NEXT_PICK_FROM_CLOUD.with(|c| c.set(true));
}

/// Hand the latest backup of a wallet to the cloud drive bridge, which keeps it synced.
pub fn cloud_backup_changed(wallet_id: &str, name: &str, network: &str, json: &str) {
    if let Some(cloud) = cloud() {
        if let Err(e) = call(
            &cloud,
            "backupChanged",
            &[wallet_id.into(), name.into(), network.into(), json.into()],
        ) {
            log::error!("Cloud backup bridge failed: {:?}", e);
        }
    }
}

async fn pick_from_cloud() -> Result<Option<PathBuf>, JsValue> {
    let cloud = cloud().ok_or("no cloud drive configured")?;
    let promise: js_sys::Promise = call(&cloud, "pick", &[])?.dyn_into()?;
    let picked = js_sys::futures::JsFuture::from(promise).await?;
    if picked.is_null() || picked.is_undefined() {
        return Ok(None);
    }
    let name = js_sys::Reflect::get(&picked, &"name".into())?
        .as_string()
        .unwrap_or_else(|| "backup.json".to_string());
    let bytes = js_sys::Uint8Array::new(&js_sys::Reflect::get(&picked, &"bytes".into())?).to_vec();
    let _ = fs::remove_dir_all(UPLOADS);
    let path = Path::new(UPLOADS).join(name.replace('/', "_"));
    fs::write(&path, bytes).map_err(|e| JsValue::from_str(&e.to_string()))?;
    Ok(Some(path))
}

async fn try_pick() -> Result<Option<PathBuf>, JsValue> {
    if NEXT_PICK_FROM_CLOUD.with(|c| c.replace(false)) {
        return pick_from_cloud().await;
    }
    let document = web_sys::window()
        .and_then(|w| w.document())
        .ok_or("no document")?;
    let input: web_sys::HtmlInputElement = document.create_element("input")?.dyn_into()?;
    input.set_type("file");
    input.style().set_property("display", "none")?;
    document.body().ok_or("no body")?.append_child(&input)?;

    let (sender, receiver) = oneshot::channel::<()>();
    let sender = std::rc::Rc::new(RefCell::new(Some(sender)));
    for event in ["change", "cancel"] {
        let sender = sender.clone();
        let done = Closure::<dyn FnMut()>::new(move || {
            if let Some(s) = sender.borrow_mut().take() {
                let _ = s.send(());
            }
        });
        input.add_event_listener_with_callback(event, done.as_ref().unchecked_ref())?;
        done.forget();
    }
    input.click();
    let _ = receiver.await;
    input.remove();

    let Some(file) = input.files().and_then(|files| files.get(0)) else {
        return Ok(None);
    };
    let buffer = js_sys::futures::JsFuture::from(file.array_buffer()).await?;
    let bytes = js_sys::Uint8Array::new(&buffer).to_vec();
    let _ = fs::remove_dir_all(UPLOADS);
    let path = Path::new(UPLOADS).join(file.name().replace('/', "_"));
    fs::write(&path, bytes).map_err(|e| JsValue::from_str(&e.to_string()))?;
    Ok(Some(path))
}
