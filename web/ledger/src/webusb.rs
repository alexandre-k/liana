//! WebUSB transport to a Ledger device (browser only).
//!
//! Follows Ledger's own `@ledgerhq/hw-transport-webusb`: Ledger's USB vendor id, the vendor
//! specific interface (class 0xff), and 64-byte interrupt transfers framed by [`crate::framing`].
//!
//! WebUSB exists in Chrome on Android and in desktop Chrome and Edge, not in Safari or Firefox.
//! [`WebUsbTransport::request`] must be called from a user gesture (a button press).

use crate::framing::{wrap, Unwrapper, PACKET_SIZE};
use ledger_bitcoin_client::{
    apdu::{APDUCommand, StatusWord},
    async_client::Transport,
};
use send_wrapper::SendWrapper;
use std::convert::TryFrom;
use wasm_bindgen::{prelude::*, JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;

// Minimal WebUSB bindings. web-sys only offers WebUSB behind `--cfg web_sys_unstable_apis`,
// which also changes other web-sys signatures and breaks iced's canvas renderer.
#[wasm_bindgen]
extern "C" {
    type Usb;
    #[wasm_bindgen(method, js_name = requestDevice)]
    fn request_device(this: &Usb, options: &JsValue) -> js_sys::Promise;
    #[wasm_bindgen(method, js_name = getDevices)]
    fn get_devices(this: &Usb) -> js_sys::Promise;

    type UsbDevice;
    #[wasm_bindgen(method, getter, js_name = vendorId)]
    fn vendor_id(this: &UsbDevice) -> u16;
    #[wasm_bindgen(method, getter, js_name = productId)]
    fn product_id(this: &UsbDevice) -> u16;
    #[wasm_bindgen(method, getter)]
    fn configuration(this: &UsbDevice) -> Option<UsbConfiguration>;
    #[wasm_bindgen(method)]
    fn open(this: &UsbDevice) -> js_sys::Promise;
    #[wasm_bindgen(method)]
    fn close(this: &UsbDevice) -> js_sys::Promise;
    #[wasm_bindgen(method, js_name = selectConfiguration)]
    fn select_configuration(this: &UsbDevice, value: u8) -> js_sys::Promise;
    #[wasm_bindgen(method, js_name = claimInterface)]
    fn claim_interface(this: &UsbDevice, number: u8) -> js_sys::Promise;
    #[wasm_bindgen(method, js_name = transferOut)]
    fn transfer_out(this: &UsbDevice, endpoint: u8, data: &js_sys::Uint8Array) -> js_sys::Promise;
    #[wasm_bindgen(method, js_name = transferIn)]
    fn transfer_in(this: &UsbDevice, endpoint: u8, length: u32) -> js_sys::Promise;

    type UsbConfiguration;
    #[wasm_bindgen(method, getter)]
    fn interfaces(this: &UsbConfiguration) -> js_sys::Array;

    type UsbInterface;
    #[wasm_bindgen(method, getter, js_name = interfaceNumber)]
    fn interface_number(this: &UsbInterface) -> u8;
    #[wasm_bindgen(method, getter)]
    fn alternate(this: &UsbInterface) -> UsbAlternateInterface;

    type UsbAlternateInterface;
    #[wasm_bindgen(method, getter, js_name = interfaceClass)]
    fn interface_class(this: &UsbAlternateInterface) -> u8;
    #[wasm_bindgen(method, getter)]
    fn endpoints(this: &UsbAlternateInterface) -> js_sys::Array;

    type UsbEndpoint;
    #[wasm_bindgen(method, getter, js_name = endpointNumber)]
    fn endpoint_number(this: &UsbEndpoint) -> u8;
    #[wasm_bindgen(method, getter)]
    fn direction(this: &UsbEndpoint) -> String;

    type UsbInTransferResult;
    #[wasm_bindgen(method, getter)]
    fn data(this: &UsbInTransferResult) -> Option<js_sys::DataView>;
}

/// Ledger's USB vendor id.
pub const LEDGER_VENDOR_ID: u16 = 0x2c97;
const VENDOR_INTERFACE_CLASS: u8 = 0xff;
/// Channel id used by Ledger's transports.
const CHANNEL: u16 = 0x0101;

#[derive(Debug)]
pub enum WebUsbError {
    /// The browser has no WebUSB (Safari, Firefox, iOS).
    Unsupported,
    /// The user closed the device picker, or the device could not be opened.
    Js(String),
    /// The device has no Ledger interface, or answered in an unexpected way.
    Device(&'static str),
}

impl From<JsValue> for WebUsbError {
    fn from(e: JsValue) -> Self {
        Self::Js(format!("{e:?}"))
    }
}

pub struct WebUsbTransport {
    // WebUSB objects can't cross threads, and there is only one thread in the browser.
    // `ledger_bitcoin_client`'s `Transport` trait requires `Send`, hence the wrapper.
    device: SendWrapper<UsbDevice>,
    endpoint_in: u8,
    endpoint_out: u8,
}

fn usb() -> Result<Usb, WebUsbError> {
    let navigator = web_sys::window()
        .ok_or(WebUsbError::Unsupported)?
        .navigator();
    let usb = js_sys::Reflect::get(&navigator, &JsValue::from_str("usb"))
        .map_err(|_| WebUsbError::Unsupported)?;
    if usb.is_undefined() || usb.is_null() {
        return Err(WebUsbError::Unsupported);
    }
    Ok(usb.unchecked_into())
}

impl WebUsbTransport {
    /// Whether this browser can talk to a Ledger over USB.
    pub fn is_supported() -> bool {
        usb().is_ok()
    }

    /// Show the browser's device picker, filtered on Ledger devices, and open the chosen one.
    pub async fn request() -> Result<Self, WebUsbError> {
        let filter = js_sys::Object::new();
        js_sys::Reflect::set(&filter, &"vendorId".into(), &LEDGER_VENDOR_ID.into())?;
        let options = js_sys::Object::new();
        js_sys::Reflect::set(&options, &"filters".into(), &js_sys::Array::of1(&filter))?;
        let device: UsbDevice = JsFuture::from(usb()?.request_device(&options))
            .await?
            .unchecked_into();
        Self::open(device).await
    }

    /// Open a Ledger the user already allowed this site to use, if one is plugged in.
    pub async fn reconnect() -> Result<Option<Self>, WebUsbError> {
        let devices: js_sys::Array = JsFuture::from(usb()?.get_devices()).await?.unchecked_into();
        for value in devices.iter() {
            let device: UsbDevice = value.unchecked_into();
            if device.vendor_id() == LEDGER_VENDOR_ID {
                return Self::open(device).await.map(Some);
            }
        }
        Ok(None)
    }

    /// The Ledger devices plugged in that the user already allowed this site to use, as stable
    /// ids for [`WebUsbTransport::open_id`].
    pub async fn connected_ids() -> Result<Vec<String>, WebUsbError> {
        Ok(Self::connected()
            .await?
            .into_iter()
            .map(|(id, _)| id)
            .collect())
    }

    /// Open the device with this id (see [`WebUsbTransport::connected_ids`]).
    pub async fn open_id(id: &str) -> Result<Self, WebUsbError> {
        let device = Self::connected()
            .await?
            .into_iter()
            .find(|(i, _)| i == id)
            .map(|(_, d)| d)
            .ok_or(WebUsbError::Device("the Ledger was unplugged"))?;
        Self::open(device).await
    }

    async fn connected() -> Result<Vec<(String, UsbDevice)>, WebUsbError> {
        let devices: js_sys::Array = JsFuture::from(usb()?.get_devices()).await?.unchecked_into();
        Ok(devices
            .iter()
            .map(|value| value.unchecked_into::<UsbDevice>())
            .filter(|device| device.vendor_id() == LEDGER_VENDOR_ID)
            .enumerate()
            .map(|(i, device)| (format!("webusb-ledger-{}-{}", device.product_id(), i), device))
            .collect())
    }

    async fn open(device: UsbDevice) -> Result<Self, WebUsbError> {
        JsFuture::from(device.open()).await?;
        if device.configuration().is_none() {
            JsFuture::from(device.select_configuration(1)).await?;
        }
        let configuration = device
            .configuration()
            .ok_or(WebUsbError::Device("no USB configuration"))?;

        // Find the vendor-specific interface and its interrupt endpoints.
        let mut found = None;
        for value in configuration.interfaces().iter() {
            let interface: UsbInterface = value.unchecked_into();
            let alternate = interface.alternate();
            if alternate.interface_class() != VENDOR_INTERFACE_CLASS {
                continue;
            }
            let (mut ep_in, mut ep_out) = (None, None);
            for ep in alternate.endpoints().iter() {
                let ep: UsbEndpoint = ep.unchecked_into();
                match ep.direction().as_str() {
                    "in" => ep_in = Some(ep.endpoint_number()),
                    "out" => ep_out = Some(ep.endpoint_number()),
                    _ => {}
                }
            }
            if let (Some(i), Some(o)) = (ep_in, ep_out) {
                found = Some((interface.interface_number(), i, o));
                break;
            }
        }
        let (interface_number, endpoint_in, endpoint_out) =
            found.ok_or(WebUsbError::Device("no Ledger interface on this device"))?;
        JsFuture::from(device.claim_interface(interface_number)).await?;

        Ok(WebUsbTransport {
            device: SendWrapper::new(device),
            endpoint_in,
            endpoint_out,
        })
    }

    async fn exchange_raw(&self, apdu: &[u8]) -> Result<(Vec<u8>, u16), WebUsbError> {
        let packets = wrap(CHANNEL, apdu).map_err(|_| WebUsbError::Device("APDU too long"))?;
        for packet in packets {
            let data = js_sys::Uint8Array::from(&packet[..]);
            JsFuture::from(self.device.transfer_out(self.endpoint_out, &data)).await?;
        }
        let mut unwrapper = Unwrapper::new(CHANNEL);
        loop {
            let result: UsbInTransferResult = JsFuture::from(
                self.device
                    .transfer_in(self.endpoint_in, PACKET_SIZE as u32),
            )
            .await?
            .unchecked_into();
            let view = result
                .data()
                .ok_or(WebUsbError::Device("empty USB transfer"))?;
            let bytes = js_sys::Uint8Array::new_with_byte_offset_and_length(
                &view.buffer(),
                view.byte_offset() as u32,
                view.byte_length() as u32,
            )
            .to_vec();
            if let Some(response) = unwrapper
                .push(&bytes)
                .map_err(|_| WebUsbError::Device("unexpected USB packet"))?
            {
                return Ok(response);
            }
        }
    }

    /// Release the device so that other tabs or apps can use it.
    pub async fn close(&self) -> Result<(), WebUsbError> {
        JsFuture::from(self.device.close()).await?;
        Ok(())
    }
}

#[async_trait::async_trait]
impl Transport for WebUsbTransport {
    type Error = String;

    async fn exchange(&self, cmd: &APDUCommand) -> Result<(StatusWord, Vec<u8>), String> {
        let apdu = cmd.encode();
        // The future holds browser objects; it never leaves the browser's single thread.
        SendWrapper::new(async move {
            let (data, sw) = self
                .exchange_raw(&apdu)
                .await
                .map_err(|e| format!("{e:?}"))?;
            Ok((
                StatusWord::try_from(sw).unwrap_or(StatusWord::Unknown),
                data,
            ))
        })
        .await
    }
}
