//! `navigator.mediaDevices.ondevicechange` for the microphone list: the platform says when audio
//! devices come and go, so the list refreshes without polling. Linux hears the kernel's (or
//! udev's) uevents for sound cards, which is where ALSA's devices come from; macOS listens to
//! CoreAudio's device list; Windows registers an MMDevice endpoint callback.

/// A receiver that wakes when audio devices may have changed, or `None` when the platform cannot
/// say. Bursts coalesce into one wake-up.
pub fn watch() -> Option<async_channel::Receiver<()>> {
    let (tx, rx) = async_channel::bounded(1);
    platform::start(tx).then_some(rx)
}

/// Whether a uevent is about a sound device: its `SUBSYSTEM=sound` field, in the kernel's
/// `ACTION@DEVPATH` form or udev's `libudev` form, whose properties are NUL-separated alike.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn is_sound_event(message: &[u8]) -> bool {
    message.split(|b| *b == 0).any(|field| field == b"SUBSYSTEM=sound")
}

#[cfg(target_os = "linux")]
mod platform {
    /// A netlink uevent socket on a thread of its own, blocked in `recv` until an event arrives.
    /// udev's group fires after its rules ran, when the new device nodes can be opened; without
    /// udev the kernel's group is all there is.
    pub fn start(tx: async_channel::Sender<()>) -> bool {
        // SAFETY: plain socket calls on a descriptor this function owns.
        let fd = unsafe {
            libc::socket(
                libc::AF_NETLINK,
                libc::SOCK_DGRAM | libc::SOCK_CLOEXEC,
                libc::NETLINK_KOBJECT_UEVENT,
            )
        };
        if fd < 0 {
            return false;
        }
        // SAFETY: an all-zero `sockaddr_nl` is valid; the fields set are its family and groups.
        let mut address: libc::sockaddr_nl = unsafe { std::mem::zeroed() };
        address.nl_family = libc::AF_NETLINK as libc::sa_family_t;
        address.nl_groups = if std::path::Path::new("/run/udev/control").exists() { 2 } else { 1 };
        // SAFETY: `address` outlives the call and its size is passed with it.
        let bound = unsafe {
            libc::bind(
                fd,
                (&raw const address).cast(),
                std::mem::size_of::<libc::sockaddr_nl>() as libc::socklen_t,
            )
        };
        let spawned = bound == 0
            && std::thread::Builder::new()
                .name("voice-device-watch".into())
                .spawn(move || {
                    let mut buffer = vec![0u8; 8192];
                    loop {
                        // SAFETY: `buffer` is valid for its length for the whole call.
                        let read = unsafe { libc::recv(fd, buffer.as_mut_ptr().cast(), buffer.len(), 0) };
                        if read < 0 {
                            if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                                continue;
                            }
                            break;
                        }
                        if super::is_sound_event(&buffer[..read as usize])
                            && matches!(tx.try_send(()), Err(async_channel::TrySendError::Closed(_)))
                        {
                            break;
                        }
                    }
                    // SAFETY: the thread owns the descriptor and nothing else closes it.
                    unsafe { libc::close(fd) };
                })
                .is_ok();
        if !spawned {
            // SAFETY: the descriptor is still owned here.
            unsafe { libc::close(fd) };
        }
        spawned
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use std::ffi::c_void;

    #[repr(C)]
    struct Address {
        selector: u32,
        scope: u32,
        element: u32,
    }

    type Listener = unsafe extern "C" fn(u32, u32, *const Address, *mut c_void) -> i32;

    #[link(name = "CoreAudio", kind = "framework")]
    unsafe extern "C" {
        fn AudioObjectAddPropertyListener(object: u32, address: *const Address, listener: Listener, data: *mut c_void) -> i32;
    }

    const SYSTEM_OBJECT: u32 = 1;

    unsafe extern "C" fn changed(_: u32, _: u32, _: *const Address, data: *mut c_void) -> i32 {
        // SAFETY: `data` is the sender `start` leaked, which lives as long as the process.
        let tx = unsafe { &*data.cast::<async_channel::Sender<()>>() };
        let _ = tx.try_send(());
        0
    }

    /// `kAudioHardwarePropertyDevices` on the system object; the HAL calls back on its own
    /// notification thread. The listener stays for the app's lifetime.
    pub fn start(tx: async_channel::Sender<()>) -> bool {
        let address = Address {
            selector: u32::from_be_bytes(*b"dev#"),
            scope: u32::from_be_bytes(*b"glob"),
            element: 0,
        };
        let data = Box::into_raw(Box::new(tx)).cast::<c_void>();
        // SAFETY: `address` outlives the call; `data` stays valid because it is never freed.
        unsafe { AudioObjectAddPropertyListener(SYSTEM_OBJECT, &address, changed, data) == 0 }
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use windows::Win32::Foundation::PROPERTYKEY;
    use windows::Win32::Media::Audio::{
        DEVICE_STATE, EDataFlow, ERole, IMMDeviceEnumerator, IMMNotificationClient, IMMNotificationClient_Impl,
        MMDeviceEnumerator,
    };
    use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
    use windows::core::{PCWSTR, Result, implement};

    #[implement(IMMNotificationClient)]
    struct Client(async_channel::Sender<()>);

    impl IMMNotificationClient_Impl for Client_Impl {
        fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> Result<()> {
            let _ = self.0.try_send(());
            Ok(())
        }

        fn OnDeviceAdded(&self, _: &PCWSTR) -> Result<()> {
            let _ = self.0.try_send(());
            Ok(())
        }

        fn OnDeviceRemoved(&self, _: &PCWSTR) -> Result<()> {
            let _ = self.0.try_send(());
            Ok(())
        }

        fn OnDefaultDeviceChanged(&self, _: EDataFlow, _: ERole, _: &PCWSTR) -> Result<()> {
            Ok(())
        }

        fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> Result<()> {
            Ok(())
        }
    }

    /// The registration lives on a parked thread of its own in the multithreaded apartment, so
    /// the callbacks never wait on the UI thread's.
    pub fn start(tx: async_channel::Sender<()>) -> bool {
        let (ready, registered) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new().name("voice-device-watch".into()).spawn(move || {
            // SAFETY: COM is initialized on this thread before any call, and the objects stay
            // alive while it is parked.
            let held = unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL).and_then(|enumerator| {
                    let client: IMMNotificationClient = Client(tx).into();
                    enumerator.RegisterEndpointNotificationCallback(&client).map(|()| (enumerator, client))
                })
            };
            let _ = ready.send(held.is_ok());
            if held.is_ok() {
                loop {
                    std::thread::park();
                }
            }
        });
        spawned.is_ok() && registered.recv().unwrap_or(false)
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
mod platform {
    pub fn start(_: async_channel::Sender<()>) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::is_sound_event;

    #[test]
    fn only_sound_uevents_refresh_the_list() {
        let kernel = b"add@/devices/pci0000:00/0000:00:14.0/usb1/1-2/1-2:1.0/sound/card2\0ACTION=add\0DEVPATH=/devices/pci0000:00/0000:00:14.0/usb1/1-2/1-2:1.0/sound/card2\0SUBSYSTEM=sound\0SEQNUM=4242\0";
        assert!(is_sound_event(kernel));
        let usb = b"add@/devices/pci0000:00/usb1/1-2\0ACTION=add\0SUBSYSTEM=usb\0DEVTYPE=usb_device\0";
        assert!(!is_sound_event(usb));
        let mut udev = b"libudev\0\xfe\xed\xca\xfe".to_vec();
        udev.extend_from_slice(b"\0\0\0\0ACTION=remove\0SUBSYSTEM=sound\0DEVNAME=/dev/snd/pcmC2D0c\0");
        assert!(is_sound_event(&udev));
    }
}
