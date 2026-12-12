//! Network status and Wi-Fi on Windows (added on slint-rebuild, owner's
//! request, 7 December 2026). The network agent's file.
//!
//! - **Status:** `GetAdaptersAddresses` (an adapter that is up and has a
//!   gateway: Ethernet = cable, 802.11 = Wi-Fi; a cable wins), the Wi-Fi
//!   connection's name and signal from the WLAN API, and "is there internet"
//!   from the Network List Manager (`INetworkListManager::IsConnectedToInternet`,
//!   Windows' own connectivity check). Without the Network List Manager (a
//!   trimmed Windows), a connection with a gateway counts as internet.
//! - **Wi-Fi:** the native WLAN API. `wlanapi.dll` is loaded at run time, so a
//!   Windows without it still starts the daemon (it reports no Wi-Fi). A new
//!   network is joined with a temporary profile; once joined, the profile is
//!   saved so the TV joins it again by itself after a restart.
//!
//! Every call opens its own WLAN handle: the daemon calls this from the
//! watcher thread and from background jobs, never from the run loop.
//! Needs device test (docs/STATUS.md): joining, wrong-password detection and
//! a Windows without the WLAN service have run only on the fake.

#![allow(unsafe_code)] // WLAN, IP Helper and COM calls; each block has a SAFETY comment.

use std::ffi::c_void;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use launcher_core::protocol::{ConnectionKind, NetworkStatus, WifiNetwork};
use windows_sys::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_NOT_FOUND, ERROR_SERVICE_NOT_ACTIVE, HANDLE};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST,
    GetAdaptersAddresses, IF_TYPE_ETHERNET_CSMACD, IF_TYPE_IEEE80211, IP_ADAPTER_ADDRESSES_LH,
};
use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows_sys::Win32::NetworkManagement::WiFi::{
    DOT11_AUTH_ALGO_80211_OPEN, DOT11_AUTH_ALGO_RSNA_PSK, DOT11_AUTH_ALGO_WPA_PSK, DOT11_AUTH_ALGO_WPA3_SAE,
    DOT11_CIPHER_ALGO_CCMP, DOT11_CIPHER_ALGO_NONE, DOT11_CIPHER_ALGO_TKIP, DOT11_SSID, L2_NOTIFICATION_DATA,
    WLAN_AVAILABLE_NETWORK_CONNECTED, WLAN_AVAILABLE_NETWORK_HAS_PROFILE, WLAN_AVAILABLE_NETWORK_LIST,
    WLAN_CONNECTION_ATTRIBUTES, WLAN_CONNECTION_NOTIFICATION_DATA, WLAN_CONNECTION_PARAMETERS,
    WLAN_INTERFACE_INFO_LIST, WLAN_NOTIFICATION_CALLBACK, WLAN_NOTIFICATION_SOURCE_ACM, WLAN_NOTIFICATION_SOURCE_NONE,
    WLAN_RAW_DATA, WLAN_REASON_CODE_MSMSEC_PSK_MISMATCH_SUSPECTED, WLAN_REASON_CODE_SUCCESS,
    dot11_BSS_type_infrastructure, wlan_connection_mode_profile, wlan_connection_mode_temporary_profile,
    wlan_interface_state_connected, wlan_intf_opcode_current_connection, wlan_notification_acm_connection_attempt_fail,
    wlan_notification_acm_connection_complete, wlan_notification_acm_scan_complete, wlan_notification_acm_scan_fail,
};
use windows_sys::Win32::Networking::WinSock::AF_UNSPEC;
use windows_sys::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows_sys::core::GUID;

use crate::platform::{NetworkControl, WifiError};
use crate::supervisor::missing_line;

/// How long a scan may take before the list is read anyway.
const SCAN_WAIT: Duration = Duration::from_secs(6);
/// How long joining may take.
const CONNECT_WAIT: Duration = Duration::from_secs(25);
/// WLAN API version 2 (Vista and later).
const WLAN_CLIENT_VERSION: u32 = 2;
/// Security failures (wrong key, handshake) share this reason-code range (`MSMSEC`).
const MSMSEC_FIRST: u32 = 0x0004_8000;
const MSMSEC_LAST: u32 = 0x0004_bfff;
/// `ERROR_NDIS_DOT11_POWER_STATE_INVALID`: the Wi-Fi radio is off.
const RADIO_OFF: u32 = 0x8034_2002;

/// A WLAN call's failure as a `WifiError`.
fn wlan_error(rc: u32, doing: &str) -> WifiError {
    match rc {
        RADIO_OFF => WifiError::RadioOff,
        ERROR_SERVICE_NOT_ACTIVE => WifiError::ServiceMissing,
        rc => WifiError::Failed(format!("Windows error {rc:#x} {doing}")),
    }
}

// ----- wlanapi.dll, loaded at run time ---------------------------------------------

type OpenHandle = unsafe extern "system" fn(u32, *const c_void, *mut u32, *mut HANDLE) -> u32;
type CloseHandle = unsafe extern "system" fn(HANDLE, *const c_void) -> u32;
type EnumInterfaces = unsafe extern "system" fn(HANDLE, *const c_void, *mut *mut WLAN_INTERFACE_INFO_LIST) -> u32;
type Scan =
    unsafe extern "system" fn(HANDLE, *const GUID, *const DOT11_SSID, *const WLAN_RAW_DATA, *const c_void) -> u32;
type AvailableList =
    unsafe extern "system" fn(HANDLE, *const GUID, u32, *const c_void, *mut *mut WLAN_AVAILABLE_NETWORK_LIST) -> u32;
type QueryInterface =
    unsafe extern "system" fn(HANDLE, *const GUID, i32, *const c_void, *mut u32, *mut *mut c_void, *mut i32) -> u32;
type Connect = unsafe extern "system" fn(HANDLE, *const GUID, *const WLAN_CONNECTION_PARAMETERS, *const c_void) -> u32;
type SetProfile =
    unsafe extern "system" fn(HANDLE, *const GUID, u32, *const u16, *const u16, i32, *const c_void, *mut u32) -> u32;
type DeleteProfile = unsafe extern "system" fn(HANDLE, *const GUID, *const u16, *const c_void) -> u32;
type Disconnect = unsafe extern "system" fn(HANDLE, *const GUID, *const c_void) -> u32;
type RegisterNotification = unsafe extern "system" fn(
    HANDLE,
    u32,
    i32,
    WLAN_NOTIFICATION_CALLBACK,
    *const c_void,
    *const c_void,
    *mut u32,
) -> u32;
type FreeMemory = unsafe extern "system" fn(*const c_void);

struct Wlan {
    open: OpenHandle,
    close: CloseHandle,
    enum_interfaces: EnumInterfaces,
    scan: Scan,
    available: AvailableList,
    query: QueryInterface,
    connect: Connect,
    set_profile: SetProfile,
    delete_profile: DeleteProfile,
    disconnect: Disconnect,
    register: RegisterNotification,
    free: FreeMemory,
}

/// The WLAN API, or `None` when `wlanapi.dll` is not on this Windows.
fn wlan() -> Option<&'static Wlan> {
    static API: OnceLock<Option<Wlan>> = OnceLock::new();
    API.get_or_init(load_wlan).as_ref()
}

fn load_wlan() -> Option<Wlan> {
    let name: Vec<u16> = "wlanapi.dll".encode_utf16().chain(Some(0)).collect();
    // SAFETY: a NUL-terminated UTF-16 name; the module stays loaded for the
    // life of the process (never freed), so the pointers below stay valid.
    let module = unsafe { LoadLibraryW(name.as_ptr()) };
    if module.is_null() {
        return None;
    }
    macro_rules! get {
        ($name:literal, $ty:ty) => {{
            // SAFETY: `module` is a loaded module and the name is a
            // NUL-terminated ASCII string.
            let proc = unsafe { GetProcAddress(module, concat!($name, "\0").as_ptr()) }?;
            // SAFETY: the export has exactly this signature (wlanapi.h,
            // matching windows-sys' own declaration of the function).
            unsafe { std::mem::transmute::<unsafe extern "system" fn() -> isize, $ty>(proc) }
        }};
    }
    Some(Wlan {
        open: get!("WlanOpenHandle", OpenHandle),
        close: get!("WlanCloseHandle", CloseHandle),
        enum_interfaces: get!("WlanEnumInterfaces", EnumInterfaces),
        scan: get!("WlanScan", Scan),
        available: get!("WlanGetAvailableNetworkList", AvailableList),
        query: get!("WlanQueryInterface", QueryInterface),
        connect: get!("WlanConnect", Connect),
        set_profile: get!("WlanSetProfile", SetProfile),
        delete_profile: get!("WlanDeleteProfile", DeleteProfile),
        disconnect: get!("WlanDisconnect", Disconnect),
        register: get!("WlanRegisterNotification", RegisterNotification),
        free: get!("WlanFreeMemory", FreeMemory),
    })
}

/// One WLAN notification: (code, interface, reason, SSID) for connection
/// notifications; reason 0 and an empty SSID otherwise.
type Note = (u32, GUID, u32, String);

/// Where the notification callback sends what it sees.
struct Waiter {
    tx: Mutex<Sender<Note>>,
}

/// Runs on a WLAN service thread.
unsafe extern "system" fn on_notification(data: *mut L2_NOTIFICATION_DATA, context: *mut c_void) {
    if data.is_null() || context.is_null() {
        return;
    }
    // SAFETY: the WLAN service passes a valid notification for the length of
    // this call; `context` is the `Waiter` registered with it, which outlives
    // the handle (see `Session`'s drop order).
    let (data, waiter) = unsafe { (&*data, &*(context as *const Waiter)) };
    if data.NotificationSource != WLAN_NOTIFICATION_SOURCE_ACM {
        return;
    }
    let code = data.NotificationCode;
    let mut reason = WLAN_REASON_CODE_SUCCESS;
    let mut ssid = String::new();
    let is_connection = code == wlan_notification_acm_connection_complete as u32
        || code == wlan_notification_acm_connection_attempt_fail as u32;
    if is_connection
        && !data.pData.is_null()
        && data.dwDataSize as usize >= std::mem::size_of::<WLAN_CONNECTION_NOTIFICATION_DATA>()
    {
        // SAFETY: for these two codes `pData` points to a connection
        // notification of at least the size checked just above.
        let info = unsafe { &*(data.pData as *const WLAN_CONNECTION_NOTIFICATION_DATA) };
        reason = info.wlanReasonCode;
        ssid = ssid_text(&info.dot11Ssid);
    }
    if let Ok(tx) = waiter.tx.lock() {
        let _ = tx.send((code, data.InterfaceGuid, reason, ssid));
    }
}

/// An open WLAN handle with its first Wi-Fi interface.
struct Session {
    api: &'static Wlan,
    handle: HANDLE,
    interface: Option<(GUID, i32)>,
    /// Freed after the handle is closed (fields drop after `Drop::drop`).
    waiter: Option<Box<Waiter>>,
    notes: Option<Receiver<Note>>,
}

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: `handle` came from WlanOpenHandle and is closed once. Closing
        // it unregisters the callback and waits for any running callback, so
        // the `Waiter` is freed only afterwards.
        unsafe { (self.api.close)(self.handle, std::ptr::null()) };
    }
}

/// The network name's own bytes: not always UTF-8 (older routers use other
/// encodings), and the profile must name exactly these bytes.
fn ssid_bytes(ssid: &DOT11_SSID) -> &[u8] {
    let len = (ssid.uSSIDLength as usize).min(ssid.ucSSID.len());
    &ssid.ucSSID[..len]
}

/// The network name as text, for the screen.
fn ssid_text(ssid: &DOT11_SSID) -> String {
    String::from_utf8_lossy(ssid_bytes(ssid)).into_owned()
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

fn wide_text(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

fn same_guid(a: &GUID, b: &GUID) -> bool {
    a.data1 == b.data1 && a.data2 == b.data2 && a.data3 == b.data3 && a.data4 == b.data4
}

/// A network as the WLAN API lists it, with what joining it needs.
struct Entry {
    network: WifiNetwork,
    /// The name's own bytes (`network.ssid` may have lost some as text).
    raw_ssid: Vec<u8>,
    profile: String,
    auth: i32,
    cipher: i32,
}

impl Session {
    fn open() -> Result<Session, WifiError> {
        let api = wlan().ok_or(WifiError::ServiceMissing)?;
        let mut version = 0;
        let mut handle: HANDLE = std::ptr::null_mut();
        // SAFETY: out-pointers to locals; the reserved argument is null.
        let rc = unsafe { (api.open)(WLAN_CLIENT_VERSION, std::ptr::null(), &mut version, &mut handle) };
        if rc == ERROR_SERVICE_NOT_ACTIVE {
            return Err(WifiError::ServiceMissing);
        }
        if rc != 0 {
            return Err(WifiError::Failed(format!("Windows error {rc} opening Wi-Fi")));
        }
        let mut session = Session { api, handle, interface: None, waiter: None, notes: None };
        session.interface = session.first_interface();
        Ok(session)
    }

    fn first_interface(&self) -> Option<(GUID, i32)> {
        let mut list: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
        // SAFETY: a valid handle and an out-pointer the API fills with memory
        // it allocates (freed below with WlanFreeMemory).
        let rc = unsafe { (self.api.enum_interfaces)(self.handle, std::ptr::null(), &mut list) };
        if rc != 0 || list.is_null() {
            return None;
        }
        // SAFETY: `list` is a valid interface list of `dwNumberOfItems` items
        // laid out after the header, until freed.
        unsafe {
            let count = (*list).dwNumberOfItems as usize;
            let items = std::ptr::addr_of!((*list).InterfaceInfo)
                .cast::<windows_sys::Win32::NetworkManagement::WiFi::WLAN_INTERFACE_INFO>();
            let first = (count > 0).then(|| {
                let info = &*items;
                (info.InterfaceGuid, info.isState)
            });
            (self.api.free)(list.cast());
            first
        }
    }

    fn interface(&self) -> Result<GUID, WifiError> {
        self.interface.map(|(guid, _)| guid).ok_or(WifiError::NoAdapter)
    }

    /// Starts listening to the WLAN service's connection and scan notifications.
    fn listen(&mut self) -> Result<(), WifiError> {
        let (tx, rx) = channel();
        let waiter = Box::new(Waiter { tx: Mutex::new(tx) });
        let context = std::ptr::addr_of!(*waiter).cast::<c_void>();
        let mut previous = 0;
        // SAFETY: a valid handle; the callback matches WLAN_NOTIFICATION_CALLBACK
        // and `context` points to the boxed `Waiter`, kept in `self` until the
        // handle is closed.
        let rc = unsafe {
            (self.api.register)(
                self.handle,
                WLAN_NOTIFICATION_SOURCE_ACM,
                1,
                Some(on_notification),
                context,
                std::ptr::null(),
                &mut previous,
            )
        };
        if rc != 0 {
            return Err(WifiError::Failed(format!("Windows error {rc} listening to Wi-Fi")));
        }
        self.waiter = Some(waiter);
        self.notes = Some(rx);
        Ok(())
    }

    fn stop_listening(&mut self) {
        let mut previous = 0;
        // SAFETY: a valid handle; source NONE unregisters the callback.
        unsafe {
            (self.api.register)(
                self.handle,
                WLAN_NOTIFICATION_SOURCE_NONE,
                1,
                None,
                std::ptr::null(),
                std::ptr::null(),
                &mut previous,
            )
        };
    }

    /// Waits for the first notification `pick` accepts, until `deadline`.
    fn wait_for<T>(&self, deadline: Instant, mut pick: impl FnMut(&Note) -> Option<T>) -> Option<T> {
        let rx = self.notes.as_ref()?;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            match rx.recv_timeout(left) {
                Ok(note) => {
                    if let Some(found) = pick(&note) {
                        return Some(found);
                    }
                }
                Err(_) => return None,
            }
        }
    }

    fn entries(&self) -> Result<Vec<Entry>, WifiError> {
        let guid = self.interface()?;
        let mut list: *mut WLAN_AVAILABLE_NETWORK_LIST = std::ptr::null_mut();
        // SAFETY: a valid handle and interface; the API allocates the list
        // (freed below).
        let rc = unsafe { (self.api.available)(self.handle, &guid, 0, std::ptr::null(), &mut list) };
        if rc != 0 || list.is_null() {
            return Err(wlan_error(rc, "listing networks"));
        }
        let mut out = Vec::new();
        // SAFETY: `list` holds `dwNumberOfItems` entries after its header
        // until it is freed at the end of this block.
        unsafe {
            let count = (*list).dwNumberOfItems as usize;
            let items = std::ptr::addr_of!((*list).Network)
                .cast::<windows_sys::Win32::NetworkManagement::WiFi::WLAN_AVAILABLE_NETWORK>();
            for i in 0..count {
                let n = &*items.add(i);
                if n.dot11BssType != dot11_BSS_type_infrastructure {
                    continue;
                }
                out.push(Entry {
                    network: WifiNetwork {
                        ssid: ssid_text(&n.dot11Ssid),
                        signal: n.wlanSignalQuality.min(100) as u8,
                        secure: n.bSecurityEnabled != 0,
                        known: n.dwFlags & WLAN_AVAILABLE_NETWORK_HAS_PROFILE != 0,
                        connected: n.dwFlags & WLAN_AVAILABLE_NETWORK_CONNECTED != 0,
                    },
                    raw_ssid: ssid_bytes(&n.dot11Ssid).to_vec(),
                    profile: wide_text(&n.strProfileName),
                    auth: n.dot11DefaultAuthAlgorithm,
                    cipher: n.dot11DefaultCipherAlgorithm,
                });
            }
            (self.api.free)(list.cast());
        }
        Ok(out)
    }

    /// The Wi-Fi network joined now: (name, signal).
    fn current(&self) -> Option<(String, u8)> {
        let (guid, state) = self.interface?;
        if state != wlan_interface_state_connected {
            return None;
        }
        let mut size = 0;
        let mut data: *mut c_void = std::ptr::null_mut();
        let mut kind = 0;
        // SAFETY: a valid handle and interface; the API allocates `data`
        // (freed below).
        let rc = unsafe {
            (self.api.query)(
                self.handle,
                &guid,
                wlan_intf_opcode_current_connection,
                std::ptr::null(),
                &mut size,
                &mut data,
                &mut kind,
            )
        };
        if rc != 0 || data.is_null() {
            return None;
        }
        if (size as usize) < std::mem::size_of::<WLAN_CONNECTION_ATTRIBUTES>() {
            // SAFETY: memory the API allocated, freed once.
            unsafe { (self.api.free)(data) };
            return None;
        }
        // SAFETY: for this opcode `data` is a WLAN_CONNECTION_ATTRIBUTES of the
        // size checked above; freed once after reading.
        let found = unsafe {
            let attrs = &*(data as *const WLAN_CONNECTION_ATTRIBUTES);
            let a = &attrs.wlanAssociationAttributes;
            let found = (ssid_text(&a.dot11Ssid), a.wlanSignalQuality.min(100) as u8);
            (self.api.free)(data);
            found
        };
        Some(found)
    }
}

// ----- profiles -----------------------------------------------------------------

fn xml_escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

/// The WLAN profile XML for a network, or why it cannot be joined. `ssid`:
/// the name's own bytes (the profile matches them exactly).
pub fn profile_xml(ssid: &[u8], auth: i32, cipher: i32, password: Option<&str>) -> Result<String, WifiError> {
    let (authentication, encryption) = match (auth, cipher) {
        (DOT11_AUTH_ALGO_80211_OPEN, DOT11_CIPHER_ALGO_NONE) => ("open", "none"),
        (DOT11_AUTH_ALGO_RSNA_PSK, DOT11_CIPHER_ALGO_TKIP) => ("WPA2PSK", "TKIP"),
        (DOT11_AUTH_ALGO_RSNA_PSK, _) => ("WPA2PSK", "AES"),
        (DOT11_AUTH_ALGO_WPA3_SAE, _) => ("WPA3SAE", "AES"),
        (DOT11_AUTH_ALGO_WPA_PSK, DOT11_CIPHER_ALGO_TKIP) => ("WPAPSK", "TKIP"),
        (DOT11_AUTH_ALGO_WPA_PSK, DOT11_CIPHER_ALGO_CCMP) => ("WPAPSK", "AES"),
        (DOT11_AUTH_ALGO_80211_OPEN, _) | (2, _) => {
            return Err(WifiError::Unsupported("an old kind of security (WEP)".into()));
        }
        _ => return Err(WifiError::Unsupported("a company sign-in".into())),
    };
    let hex: String = ssid.iter().map(|b| format!("{b:02X}")).collect();
    let name = xml_escape(&String::from_utf8_lossy(ssid));
    let security = if authentication == "open" {
        String::new()
    } else {
        let Some(key) = password else { return Err(WifiError::NeedsPassword) };
        // WPA keys: 8-63 characters, or 64 hexadecimal digits.
        let hex_key = key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit());
        if !hex_key && !(8..=63).contains(&key.chars().count()) {
            return Err(WifiError::WrongPassword);
        }
        let key_type = if hex_key { "networkKey" } else { "passPhrase" };
        format!(
            "<sharedKey><keyType>{key_type}</keyType><protected>false</protected><keyMaterial>{}</keyMaterial></sharedKey>",
            xml_escape(key)
        )
    };
    Ok(format!(
        r#"<?xml version="1.0"?><WLANProfile xmlns="http://www.microsoft.com/networking/WLAN/profile/v1"><name>{name}</name><SSIDConfig><SSID><hex>{hex}</hex><name>{name}</name></SSID></SSIDConfig><connectionType>ESS</connectionType><connectionMode>auto</connectionMode><MSM><security><authEncryption><authentication>{authentication}</authentication><encryption>{encryption}</encryption><useOneX>false</useOneX></authEncryption>{security}</security></MSM></WLANProfile>"#
    ))
}

/// What a failed connection's reason code means for the viewer.
fn reason_error(reason: u32, gave_password: bool) -> WifiError {
    if reason == WLAN_REASON_CODE_MSMSEC_PSK_MISMATCH_SUSPECTED
        || (gave_password && (MSMSEC_FIRST..=MSMSEC_LAST).contains(&reason))
    {
        WifiError::WrongPassword
    } else {
        WifiError::Failed(format!("Windows reason {reason}"))
    }
}

// ----- connectivity ---------------------------------------------------------------

/// The cable and Wi-Fi adapters that are up with a gateway: (wired, wifi).
fn links() -> (bool, bool) {
    let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER | GAA_FLAG_INCLUDE_GATEWAYS;
    let mut size: u32 = 16 * 1024;
    for _ in 0..3 {
        // u64 keeps the buffer aligned for the adapter structures.
        let mut buf = vec![0u64; (size as usize).div_ceil(8)];
        let first = buf.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        // SAFETY: `buf` is `size` bytes, aligned, and outlives the walk below.
        let rc = unsafe { GetAdaptersAddresses(u32::from(AF_UNSPEC), flags, std::ptr::null(), first, &mut size) };
        if rc == ERROR_BUFFER_OVERFLOW {
            continue;
        }
        if rc != 0 {
            return (false, false);
        }
        let (mut wired, mut wifi) = (false, false);
        let mut next = first;
        while !next.is_null() {
            // SAFETY: a node of the list GetAdaptersAddresses wrote into `buf`.
            let a = unsafe { &*next };
            if a.OperStatus == IfOperStatusUp && !a.FirstGatewayAddress.is_null() {
                wired |= a.IfType == IF_TYPE_ETHERNET_CSMACD;
                wifi |= a.IfType == IF_TYPE_IEEE80211;
            }
            next = a.Next;
        }
        return (wired, wifi);
    }
    (false, false)
}

/// `INetworkListManager`'s table, up to `GetConnectivity` (netlistmgr.h).
#[repr(C)]
struct NlmVtbl {
    query_interface: usize,
    add_ref: usize,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    get_type_info_count: usize,
    get_type_info: usize,
    get_ids_of_names: usize,
    invoke: usize,
    get_networks: usize,
    get_network: usize,
    get_network_connections: usize,
    get_network_connection: usize,
    is_connected_to_internet: unsafe extern "system" fn(*mut c_void, *mut i16) -> i32,
}

const CLSID_NETWORK_LIST_MANAGER: GUID = GUID::from_u128(0xdcb00c01_570f_4a9b_8d69_199fdba5723b);
const IID_INETWORK_LIST_MANAGER: GUID = GUID::from_u128(0xdcb00000_570f_4a9b_8d69_199fdba5723b);

/// Windows' own "connected to the internet", or `None` without the Network List Manager.
fn internet() -> Option<bool> {
    // SAFETY: initialises COM on this (background) thread; balanced below
    // when it succeeded. A thread already in another mode still works.
    let init = unsafe { CoInitializeEx(std::ptr::null(), COINIT_MULTITHREADED as u32) };
    let mut object: *mut c_void = std::ptr::null_mut();
    // SAFETY: valid GUIDs and an out-pointer to a local.
    let hr = unsafe {
        CoCreateInstance(
            &CLSID_NETWORK_LIST_MANAGER,
            std::ptr::null_mut(),
            CLSCTX_ALL,
            &IID_INETWORK_LIST_MANAGER,
            &mut object,
        )
    };
    let mut answer = None;
    if hr >= 0 && !object.is_null() {
        // SAFETY: `object` is an INetworkListManager; its first field is the
        // table above, whose slots follow netlistmgr.h. Released once.
        unsafe {
            let table = &**(object as *const *const NlmVtbl);
            let mut connected: i16 = 0;
            if (table.is_connected_to_internet)(object, &mut connected) >= 0 {
                answer = Some(connected != 0);
            }
            (table.release)(object);
        }
    }
    if init >= 0 {
        // SAFETY: balances the successful CoInitializeEx above.
        unsafe { CoUninitialize() };
    }
    answer
}

// ----- the platform trait -------------------------------------------------------

/// Network status and Wi-Fi through the Windows APIs above.
pub struct WinNetwork;

impl WinNetwork {
    pub fn new() -> WinNetwork {
        WinNetwork
    }
}

impl Default for WinNetwork {
    fn default() -> Self {
        WinNetwork::new()
    }
}

fn find(entries: &[Entry], ssid: &str) -> Option<usize> {
    // A saved profile first: joining it needs no password.
    entries
        .iter()
        .position(|e| e.network.ssid == ssid && e.network.known)
        .or_else(|| entries.iter().position(|e| e.network.ssid == ssid))
}

impl NetworkControl for WinNetwork {
    fn status(&self) -> NetworkStatus {
        let (wired, wifi_up) = links();
        let session = Session::open().ok();
        let wifi_adapter = session.as_ref().is_some_and(|s| s.interface.is_some());
        let current = session.as_ref().and_then(Session::current);
        let kind = if wired {
            ConnectionKind::Wired
        } else if wifi_up || current.is_some() {
            ConnectionKind::Wifi
        } else {
            ConnectionKind::None
        };
        let internet = match kind {
            ConnectionKind::None => false,
            _ => internet().unwrap_or(true),
        };
        let (ssid, signal) = match (kind, current) {
            (ConnectionKind::Wifi, Some((ssid, signal))) => (Some(ssid), Some(signal)),
            _ => (None, None),
        };
        NetworkStatus { kind, internet, ssid, signal, wifi_adapter }
    }

    fn scan(&self) -> Result<Vec<WifiNetwork>, WifiError> {
        let mut session = Session::open()?;
        let guid = session.interface()?;
        let listening = session.listen().is_ok();
        // SAFETY: a valid handle and interface; no SSID or extra data.
        let rc =
            unsafe { (session.api.scan)(session.handle, &guid, std::ptr::null(), std::ptr::null(), std::ptr::null()) };
        if rc == 0 && listening {
            let done = [wlan_notification_acm_scan_complete as u32, wlan_notification_acm_scan_fail as u32];
            session.wait_for(Instant::now() + SCAN_WAIT, |(code, iface, _, _)| {
                (done.contains(code) && same_guid(iface, &guid)).then_some(())
            });
        }
        session.stop_listening();
        if rc == RADIO_OFF {
            return Err(WifiError::RadioOff);
        }
        // Even a refused scan lists what Windows already saw.
        Ok(session.entries()?.into_iter().map(|e| e.network).collect())
    }

    fn networks(&self) -> Result<Vec<WifiNetwork>, WifiError> {
        let session = Session::open()?;
        Ok(session.entries()?.into_iter().map(|e| e.network).collect())
    }

    fn connect(&self, ssid: &str, password: Option<&str>) -> Result<(), WifiError> {
        let mut session = Session::open()?;
        let guid = session.interface()?;
        let entries = session.entries()?;
        let entry = find(&entries, ssid).map(|i| &entries[i]).ok_or(WifiError::NotFound)?;
        // A known network joins with its saved profile; a new one (or a new
        // password) with a temporary profile, saved once it works.
        let xml = if entry.network.known && password.is_none() {
            None
        } else {
            Some(profile_xml(&entry.raw_ssid, entry.auth, entry.cipher, password)?)
        };
        let profile_name = if entry.profile.is_empty() { ssid.to_string() } else { entry.profile.clone() };
        let text = wide(xml.as_deref().unwrap_or(&profile_name));
        let params = WLAN_CONNECTION_PARAMETERS {
            wlanConnectionMode: if xml.is_some() {
                wlan_connection_mode_temporary_profile
            } else {
                wlan_connection_mode_profile
            },
            strProfile: text.as_ptr(),
            pDot11Ssid: std::ptr::null_mut(),
            pDesiredBssidList: std::ptr::null_mut(),
            dot11BssType: dot11_BSS_type_infrastructure,
            dwFlags: 0,
        };
        session.listen()?;
        // SAFETY: a valid handle and interface; `params` and the profile text
        // it points to live until the call returns.
        let rc = unsafe { (session.api.connect)(session.handle, &guid, &params, std::ptr::null()) };
        if rc != 0 {
            session.stop_listening();
            return Err(wlan_error(rc, "joining"));
        }
        let complete = wlan_notification_acm_connection_complete as u32;
        let failed = wlan_notification_acm_connection_attempt_fail as u32;
        let outcome = session.wait_for(Instant::now() + CONNECT_WAIT, |(code, iface, reason, name)| {
            let ours = same_guid(iface, &guid) && (name.is_empty() || name == ssid);
            (ours && (*code == complete || *code == failed)).then_some(*reason)
        });
        session.stop_listening();
        match outcome {
            None => Err(WifiError::TimedOut),
            Some(WLAN_REASON_CODE_SUCCESS) => {
                if let Some(xml) = &xml {
                    let xml = wide(xml);
                    let mut reason = 0;
                    // SAFETY: a valid handle and interface; the XML is
                    // NUL-terminated and lives across the call.
                    let rc = unsafe {
                        (session.api.set_profile)(
                            session.handle,
                            &guid,
                            0,
                            xml.as_ptr(),
                            std::ptr::null(),
                            1,
                            std::ptr::null(),
                            &mut reason,
                        )
                    };
                    if rc != 0 {
                        eprintln!(
                            "launcherd: joined, but Windows did not save the network (error {rc}, reason {reason})"
                        );
                    }
                }
                Ok(())
            }
            Some(reason) => Err(reason_error(reason, password.is_some())),
        }
    }

    fn forget(&self, ssid: &str) -> Result<(), WifiError> {
        let session = Session::open()?;
        let guid = session.interface()?;
        let profile = session
            .entries()
            .ok()
            .and_then(|e| e.into_iter().find(|e| e.network.ssid == ssid && e.network.known))
            .map(|e| e.profile)
            .filter(|p| !p.is_empty())
            .unwrap_or_else(|| ssid.to_string());
        let name = wide(&profile);
        // SAFETY: a valid handle and interface; `name` is NUL-terminated.
        let rc = unsafe { (session.api.delete_profile)(session.handle, &guid, name.as_ptr(), std::ptr::null()) };
        match rc {
            0 => Ok(()),
            ERROR_NOT_FOUND => Err(WifiError::NotFound),
            rc => Err(wlan_error(rc, "forgetting")),
        }
    }

    fn disconnect(&self) -> Result<(), WifiError> {
        let session = Session::open()?;
        let guid = session.interface()?;
        // SAFETY: a valid handle and interface.
        let rc = unsafe { (session.api.disconnect)(session.handle, &guid, std::ptr::null()) };
        if rc == 0 { Ok(()) } else { Err(wlan_error(rc, "leaving")) }
    }

    fn missing(&self) -> Option<String> {
        match Session::open() {
            Err(WifiError::ServiceMissing) if wlan().is_none() => Some(missing_line(
                "Wi-Fi support (wlanapi.dll)",
                "use a network cable, or a Windows that includes Wi-Fi",
            )),
            Err(WifiError::ServiceMissing) => Some(missing_line(
                "the Windows WLAN service (WLAN AutoConfig)",
                "for Wi-Fi, set WLAN AutoConfig to Automatic in Services and start it, or use a network cable",
            )),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_for_each_kind_of_network() {
        let wpa2 = profile_xml(b"Home & Co", DOT11_AUTH_ALGO_RSNA_PSK, DOT11_CIPHER_ALGO_CCMP, Some("pa<ss>word"));
        let wpa2 = wpa2.unwrap();
        assert!(wpa2.contains("<name>Home &amp; Co</name>"));
        assert!(wpa2.contains("<hex>486F6D65202620436F</hex>"));
        assert!(wpa2.contains("<authentication>WPA2PSK</authentication><encryption>AES</encryption>"));
        assert!(wpa2.contains("<keyMaterial>pa&lt;ss&gt;word</keyMaterial>"));
        let open = profile_xml(b"Cafe", DOT11_AUTH_ALGO_80211_OPEN, DOT11_CIPHER_ALGO_NONE, None).unwrap();
        assert!(open.contains("<authentication>open</authentication>") && !open.contains("sharedKey"));
        assert_eq!(
            profile_xml(b"X", DOT11_AUTH_ALGO_RSNA_PSK, DOT11_CIPHER_ALGO_CCMP, None),
            Err(WifiError::NeedsPassword)
        );
        assert_eq!(
            profile_xml(b"X", DOT11_AUTH_ALGO_RSNA_PSK, DOT11_CIPHER_ALGO_CCMP, Some("short")),
            Err(WifiError::WrongPassword)
        );
        let hex = "ab".repeat(32);
        assert!(
            profile_xml(b"X", DOT11_AUTH_ALGO_WPA3_SAE, DOT11_CIPHER_ALGO_CCMP, Some(&hex))
                .unwrap()
                .contains("networkKey")
        );
        assert!(matches!(profile_xml(b"X", 2, 1, Some("12345678")), Err(WifiError::Unsupported(_))));
    }

    #[test]
    fn a_name_that_is_not_utf8_keeps_its_own_bytes() {
        // "Caf\xe9" in Latin-1, from an older router.
        let xml = profile_xml(b"Caf\xe9", DOT11_AUTH_ALGO_RSNA_PSK, DOT11_CIPHER_ALGO_CCMP, Some("12345678")).unwrap();
        assert!(xml.contains("<hex>436166E9</hex>"), "{xml}");
    }

    #[test]
    fn wpa2_with_tkip_is_joined_as_tkip() {
        let xml = profile_xml(b"Old", DOT11_AUTH_ALGO_RSNA_PSK, DOT11_CIPHER_ALGO_TKIP, Some("12345678")).unwrap();
        assert!(xml.contains("<authentication>WPA2PSK</authentication><encryption>TKIP</encryption>"));
    }

    #[test]
    fn wrong_password_reasons() {
        assert_eq!(reason_error(WLAN_REASON_CODE_MSMSEC_PSK_MISMATCH_SUSPECTED, false), WifiError::WrongPassword);
        assert_eq!(reason_error(MSMSEC_FIRST + 7, true), WifiError::WrongPassword);
        assert!(matches!(reason_error(MSMSEC_FIRST + 7, false), WifiError::Failed(_)));
    }
}
