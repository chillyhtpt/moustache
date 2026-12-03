//! Default audio device change signals for meeting capture.
//!
//! On Windows, [`register_device_events`] registers an `IMMNotificationClient`.
//! Its callbacks only set atomic flags in a [`DeviceChangeSignal`]. The capture
//! threads poll the flags and reopen their streams on the new default endpoint.
//! Callbacks run on a COM thread, so they never touch audio streams. On other
//! platforms registration is a no-op and the flags are only set by stream errors.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Flags set by device notifications and read by the capture threads.
#[derive(Debug, Default)]
pub struct DeviceChangeSignal {
    render_changed: AtomicBool,
    capture_changed: AtomicBool,
}

impl DeviceChangeSignal {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Marks that the default render (playback) device changed or was removed.
    pub fn mark_render_changed(&self) {
        self.render_changed.store(true, Ordering::Release);
    }

    /// Marks that the default capture (microphone) device changed or was removed.
    pub fn mark_capture_changed(&self) {
        self.capture_changed.store(true, Ordering::Release);
    }

    /// Returns and clears the render change flag.
    pub fn take_render_changed(&self) -> bool {
        self.render_changed.swap(false, Ordering::AcqRel)
    }

    /// Returns and clears the capture change flag.
    pub fn take_capture_changed(&self) -> bool {
        self.capture_changed.swap(false, Ordering::AcqRel)
    }
}

/// Keeps the device notification client registered while it lives.
pub struct DeviceEventGuard {
    #[cfg(windows)]
    _registration: windows_impl::Registration,
}

/// Registers device notifications that update `signal`. Returns `None` when
/// registration is unavailable; capture then relies on stream error reports only.
pub fn register_device_events(signal: Arc<DeviceChangeSignal>) -> Option<DeviceEventGuard> {
    #[cfg(windows)]
    {
        match windows_impl::Registration::new(signal) {
            Ok(registration) => Some(DeviceEventGuard {
                _registration: registration,
            }),
            Err(err) => {
                tracing::warn!("audio device notifications unavailable: {err}");
                None
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = signal;
        None
    }
}

#[cfg(windows)]
mod windows_impl {
    use std::sync::Arc;
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::thread::JoinHandle;

    use windows::Win32::Foundation::{E_FAIL, PROPERTYKEY};
    use windows::Win32::Media::Audio::{
        DEVICE_STATE, EDataFlow, ERole, IMMDeviceEnumerator, IMMNotificationClient,
        IMMNotificationClient_Impl, MMDeviceEnumerator, eRender,
    };
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
    };
    use windows::core::{HRESULT, PCWSTR, implement};

    use super::DeviceChangeSignal;

    #[implement(IMMNotificationClient)]
    struct NotificationSink {
        signal: Arc<DeviceChangeSignal>,
    }

    impl IMMNotificationClient_Impl for NotificationSink_Impl {
        fn OnDeviceStateChanged(
            &self,
            _pwstrdeviceid: &PCWSTR,
            _dwnewstate: DEVICE_STATE,
        ) -> windows::core::Result<()> {
            Ok(())
        }

        fn OnDeviceAdded(&self, _pwstrdeviceid: &PCWSTR) -> windows::core::Result<()> {
            Ok(())
        }

        fn OnDeviceRemoved(&self, _pwstrdeviceid: &PCWSTR) -> windows::core::Result<()> {
            Ok(())
        }

        fn OnDefaultDeviceChanged(
            &self,
            flow: EDataFlow,
            _role: ERole,
            _pwstrdefaultdeviceid: &PCWSTR,
        ) -> windows::core::Result<()> {
            if flow == eRender {
                self.signal.mark_render_changed();
            } else {
                self.signal.mark_capture_changed();
            }
            Ok(())
        }

        fn OnPropertyValueChanged(
            &self,
            _pwstrdeviceid: &PCWSTR,
            _key: &PROPERTYKEY,
        ) -> windows::core::Result<()> {
            Ok(())
        }
    }

    /// Owns the thread that holds the COM notification objects. The COM objects
    /// are not `Send`, so they never leave that thread. This struct holds only
    /// `Send + Sync` parts.
    pub(super) struct Registration {
        stop: Option<Sender<()>>,
        thread: Option<JoinHandle<()>>,
    }

    impl Registration {
        pub(super) fn new(signal: Arc<DeviceChangeSignal>) -> windows::core::Result<Self> {
            let (stop_tx, stop_rx) = mpsc::channel::<()>();
            // The HRESULT code is sent back, not `Error`, which is not `Send`.
            let (ready_tx, ready_rx) = mpsc::channel::<Result<(), i32>>();
            let thread = std::thread::Builder::new()
                .name("audio-device-events".into())
                .spawn(move || run_registration(signal, ready_tx, stop_rx))
                .map_err(|_| windows::core::Error::from_hresult(E_FAIL))?;
            match ready_rx.recv() {
                Ok(Ok(())) => Ok(Self {
                    stop: Some(stop_tx),
                    thread: Some(thread),
                }),
                Ok(Err(code)) => {
                    let _ = thread.join();
                    Err(windows::core::Error::from_hresult(HRESULT(code)))
                }
                Err(_) => {
                    let _ = thread.join();
                    Err(windows::core::Error::from_hresult(E_FAIL))
                }
            }
        }
    }

    impl Drop for Registration {
        fn drop(&mut self) {
            if let Some(stop) = self.stop.take() {
                let _ = stop.send(());
            }
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    /// Body of the `audio-device-events` thread. Creates and registers the COM
    /// objects, reports the result, then waits until the stop signal arrives.
    fn run_registration(
        signal: Arc<DeviceChangeSignal>,
        ready: Sender<Result<(), i32>>,
        stop: Receiver<()>,
    ) {
        // Initialize COM on this thread. An existing STA or MTA setting is kept
        // (`RPC_E_CHANGED_MODE`), and the free-threaded enumerator works in both.
        // SAFETY: balanced by `CoUninitialize` below, only when this call succeeded.
        let com_initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
        match setup(signal) {
            Ok((enumerator, client)) => {
                let _ = ready.send(Ok(()));
                // Returns when `Registration` sends the stop signal or drops the sender.
                let _ = stop.recv();
                // SAFETY: paired with the successful registration in `setup`.
                let _ = unsafe { enumerator.UnregisterEndpointNotificationCallback(&client) };
                drop(client);
                drop(enumerator);
            }
            Err(err) => {
                let _ = ready.send(Err(err.code().0));
            }
        }
        if com_initialized {
            // SAFETY: COM was initialized on this thread, and all COM objects
            // created here were dropped above.
            unsafe { CoUninitialize() };
        }
    }

    /// Creates the enumerator and registers the notification client on this thread.
    fn setup(
        signal: Arc<DeviceChangeSignal>,
    ) -> windows::core::Result<(IMMDeviceEnumerator, IMMNotificationClient)> {
        // SAFETY: COM is initialized on this thread by `run_registration`.
        let enumerator: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? };
        let client: IMMNotificationClient = NotificationSink { signal }.into();
        // SAFETY: `client` is returned to the caller, which unregisters it before drop.
        unsafe { enumerator.RegisterEndpointNotificationCallback(&client)? };
        Ok((enumerator, client))
    }
}

#[cfg(test)]
mod tests {
    use super::DeviceChangeSignal;

    #[test]
    fn change_flags_are_taken_once() {
        let s = DeviceChangeSignal::new();
        assert!(!s.take_render_changed());
        s.mark_render_changed();
        s.mark_capture_changed();
        assert!(s.take_render_changed());
        assert!(!s.take_render_changed());
        assert!(s.take_capture_changed());
        assert!(!s.take_capture_changed());
    }
}
