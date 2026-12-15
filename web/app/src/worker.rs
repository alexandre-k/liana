//! Connects the daemon Web Worker (static/worker.js) to liana-gui.

use std::{cell::RefCell, collections::HashMap, rc::Rc};

use iced::futures::channel::oneshot;
use liana_gui::daemon::embedded::{set_transport, WorkerCall};
use wasm_bindgen::{closure::Closure, JsCast, JsValue};

type Pending = Rc<RefCell<HashMap<u32, oneshot::Sender<Result<String, String>>>>>;

fn kind(call: WorkerCall) -> u32 {
    match call {
        WorkerCall::Start => 0,
        WorkerCall::Stop => 1,
        WorkerCall::Rpc => 2,
    }
}

fn get_str(obj: &JsValue, key: &str) -> Option<String> {
    js_sys::Reflect::get(obj, &key.into())
        .ok()
        .and_then(|v| v.as_string())
}

/// The worker index.html started before the app (`window.lianaWorker`), or a new one.
fn worker() -> Result<web_sys::Worker, JsValue> {
    let started = web_sys::window()
        .map(|w| js_sys::Reflect::get(&w, &"lianaWorker".into()))
        .transpose()?
        .and_then(|w| w.dyn_into::<web_sys::Worker>().ok());
    if let Some(worker) = started {
        return Ok(worker);
    }
    let options = web_sys::WorkerOptions::new();
    options.set_type(web_sys::WorkerType::Module);
    web_sys::Worker::new_with_options("./worker.js", &options)
}

/// Connect to the daemon worker and register it as liana-gui's daemon transport.
pub fn connect() -> Result<(), JsValue> {
    let worker = worker()?;

    let pending: Pending = Rc::new(RefCell::new(HashMap::new()));
    let on_message = {
        let pending = pending.clone();
        Closure::<dyn FnMut(web_sys::MessageEvent)>::new(move |event: web_sys::MessageEvent| {
            let data = event.data();
            let id = js_sys::Reflect::get(&data, &"id".into())
                .ok()
                .and_then(|v| v.as_f64())
                .map(|v| v as u32);
            let Some(id) = id else { return };
            let answer = match get_str(&data, "ok") {
                Some(ok) => Ok(ok),
                None => Err(get_str(&data, "err").unwrap_or_else(|| "no answer".into())),
            };
            if let Some(sender) = pending.borrow_mut().remove(&id) {
                let _ = sender.send(answer);
            }
        })
    };
    worker.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
    on_message.forget();

    let next_id = Rc::new(RefCell::new(0u32));
    set_transport(Box::new(move |call, body| {
        let id = {
            let mut n = next_id.borrow_mut();
            *n += 1;
            *n
        };
        let (sender, receiver) = oneshot::channel();
        pending.borrow_mut().insert(id, sender);
        let message = js_sys::Object::new();
        let _ = js_sys::Reflect::set(&message, &"id".into(), &id.into());
        let _ = js_sys::Reflect::set(&message, &"kind".into(), &kind(call).into());
        let _ = js_sys::Reflect::set(&message, &"body".into(), &body.into());
        let posted = worker.post_message(&message);
        Box::pin(async move {
            posted.map_err(|e| format!("{e:?}"))?;
            receiver
                .await
                .map_err(|_| "the daemon worker stopped".to_string())?
        })
    }));
    Ok(())
}
