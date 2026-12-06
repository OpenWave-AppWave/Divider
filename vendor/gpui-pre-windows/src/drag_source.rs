// Divider patch: drag-out (vendor/README.md patch 3; spec 015 contracts/drag-out-windows.md).
//
// `start_external_drag` stores the payload and posts `WM_DIVIDER_DRAG_OUT`; the window procedure
// then runs `SHDoDragDrop` with the data object below (OLE's modal loop must not start inside
// GPUI's event dispatch, which holds the window's state). The data object offers `CF_HDROP`
// and "Preferred DropEffect" (copy), keeps the shell's private formats (drag image) and supports
// `IDataObjectAsyncCapability` so Explorer can extract on its own thread after the drop.
//
// The paths may still be arriving: the application writes a `.pending` file beside each path
// while it downloads and replaces it with `.failed` (holding the reason) on failure. `GetData`
// waits for them: up to 30 minutes in an asynchronous operation, at most 1 s otherwise, after
// which the drop is refused and, when the drag ends without a drop, `.late` is written beside
// the paths so the application can tell the user. Those marker files are the only coupling with
// the application; this module knows nothing else about it.

use std::{
    cell::RefCell,
    mem::ManuallyDrop,
    os::windows::ffi::OsStrExt,
    path::PathBuf,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use gpui::{ExternalDragPayload, FileDropEvent, PlatformInput};
use windows::{
    Win32::{
        Foundation::*,
        System::{
            Com::{Marshal::*, *},
            DataExchange::RegisterClipboardFormatW,
            Memory::*,
            Ole::*,
            Threading::GetCurrentThreadId,
        },
        UI::{Input::KeyboardAndMouse::ReleaseCapture, Shell::*, WindowsAndMessaging::*},
    },
    core::*,
};

use crate::WindowsWindowInner;

/// Posted by `start_external_drag`; handled in the window procedure.
pub(crate) const WM_DIVIDER_DRAG_OUT: u32 = WM_USER + 30;

const PENDING: &str = ".pending";
const FAILED: &str = ".failed";
const LATE: &str = ".late";
const SYNC_WAIT: Duration = Duration::from_secs(1);
const ASYNC_WAIT: Duration = Duration::from_secs(30 * 60);
const POLL: Duration = Duration::from_millis(50);

/// Per-window drag-out state.
#[derive(Default)]
pub(crate) struct DragOut {
    /// Set by `start_external_drag`, taken by `WM_DIVIDER_DRAG_OUT`.
    pending: RefCell<Option<Vec<PathBuf>>>,
    /// The paths of the running drag: the window's own drop target uses them instead of
    /// asking the data object (which could wait for a download on the UI thread).
    active: RefCell<Option<Vec<PathBuf>>>,
}

impl DragOut {
    pub(crate) fn start(
        &self,
        hwnd: HWND,
        validation: usize,
        payload: &ExternalDragPayload,
    ) -> bool {
        let paths: Vec<PathBuf> = match payload {
            ExternalDragPayload::Files(files) => files
                .entries()
                .iter()
                .map(|(path, _)| path.clone())
                .collect(),
        };
        if paths.is_empty() {
            return false;
        }
        self.pending.replace(Some(paths));
        let posted = unsafe {
            PostMessageW(
                Some(hwnd),
                WM_DIVIDER_DRAG_OUT,
                WPARAM(validation),
                LPARAM(0),
            )
        };
        if posted.is_err() {
            self.pending.take();
            return false;
        }
        true
    }

    pub(crate) fn active_paths(&self) -> Option<Vec<PathBuf>> {
        self.active.borrow().clone()
    }
}

impl WindowsWindowInner {
    pub(crate) fn handle_drag_out_msg(&self, handle: HWND, wparam: WPARAM) -> Option<isize> {
        if wparam.0 != self.validation_number {
            return None;
        }
        let paths = self.drag_out.pending.take()?;
        // The button is still down: OLE takes the mouse from here.
        unsafe { ReleaseCapture() }.ok();
        match DataSource::create(paths.clone()) {
            Ok(source) => {
                let data: IDataObject = source.to_interface();
                self.drag_out.active.replace(Some(paths.clone()));
                let result = unsafe { SHDoDragDrop(Some(handle), &data, None, DROPEFFECT_COPY) };
                self.drag_out.active.take();
                let effect = result.as_ref().copied().unwrap_or(DROPEFFECT_NONE);
                log::debug!(
                    "drag-out: SHDoDragDrop returned {result:?}; async {}, refused {}",
                    source.started.load(Ordering::SeqCst),
                    source.refused.load(Ordering::SeqCst)
                );
                if effect == DROPEFFECT_NONE && source.refused.load(Ordering::SeqCst) {
                    for dir in paths.iter().filter_map(|path| path.parent()) {
                        std::fs::write(dir.join(LATE), b"").ok();
                    }
                }
            }
            Err(error) => log::error!("drag-out: cannot create the data object: {error}"),
        }
        // GPUI: the platform drag is over (`App::end_platform_drag`).
        if let Some(mut input) = self.state.callbacks.input.take() {
            input(PlatformInput::FileDrop(FileDropEvent::Ended));
            self.state.callbacks.input.set(Some(input));
        }
        Some(0)
    }
}

/// What the marker files beside the payload paths say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Markers {
    Ready,
    Pending,
    Failed,
}

fn markers(paths: &[PathBuf]) -> Markers {
    let mut state = Markers::Ready;
    for dir in paths.iter().filter_map(|path| path.parent()) {
        if dir.join(FAILED).exists() {
            return Markers::Failed;
        }
        if dir.join(PENDING).exists() {
            state = Markers::Pending;
        }
    }
    state
}

/// Polls the markers until nothing is pending or `limit` passes; `idle` waits one poll interval
/// and returns `false` to give up early.
fn wait_markers(
    paths: &[PathBuf],
    limit: Duration,
    mut idle: impl FnMut(Duration) -> bool,
) -> Markers {
    let start = Instant::now();
    loop {
        let state = markers(paths);
        if state != Markers::Pending || start.elapsed() >= limit || !idle(POLL) {
            return state;
        }
    }
}

/// Waits on the UI thread while keeping the window responsive; `false` when the application
/// is quitting.
fn pump(timeout: Duration) -> bool {
    unsafe {
        MsgWaitForMultipleObjects(None, false, timeout.as_millis() as u32, QS_ALLINPUT);
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            if msg.message == WM_QUIT {
                PostQuitMessage(msg.wParam.0 as i32);
                return false;
            }
            _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    true
}

/// `(cfFormat, dwAspect, lindex)` of a stored private format.
type FormatKey = (u16, u32, i32);

#[implement(IDataObject, IDataObjectAsyncCapability, IMarshal)]
struct DataSource {
    paths: Vec<PathBuf>,
    hdrop: Vec<u8>,
    preferred_effect: u16,
    private: Mutex<Vec<(FormatKey, Vec<u8>)>>,
    async_mode: AtomicBool,
    started: AtomicBool,
    in_operation: AtomicBool,
    refused: AtomicBool,
    ui_thread: u32,
    /// The free-threaded marshaler created with this object as its outer unknown; `IMarshal`
    /// forwards to it so Explorer's extraction thread can call in directly.
    marshaler: OnceLock<IUnknown>,
}

impl DataSource {
    fn create(paths: Vec<PathBuf>) -> Result<ComObject<DataSource>> {
        let source = ComObject::new(DataSource {
            hdrop: drop_files(&paths),
            paths,
            preferred_effect: unsafe { RegisterClipboardFormatW(CFSTR_PREFERREDDROPEFFECT) } as u16,
            private: Mutex::new(Vec::new()),
            async_mode: AtomicBool::new(true),
            started: AtomicBool::new(false),
            in_operation: AtomicBool::new(false),
            refused: AtomicBool::new(false),
            ui_thread: unsafe { GetCurrentThreadId() },
            marshaler: OnceLock::new(),
        });
        let outer: IUnknown = source.to_interface();
        let marshaler = unsafe { CoCreateFreeThreadedMarshaler(&outer) }?;
        source.marshaler.set(marshaler).ok();
        Ok(source)
    }

    fn marshal(&self) -> Result<IMarshal> {
        self.marshaler
            .get()
            .ok_or_else(|| Error::from(E_NOINTERFACE))?
            .cast()
    }

    fn formats(&self) -> [FORMATETC; 2] {
        [
            hglobal_format(CF_HDROP.0),
            hglobal_format(self.preferred_effect),
        ]
    }

    /// `CF_HDROP` is answered once the copies are complete (see the module comment).
    fn wait_for_copies(&self) -> Result<()> {
        let asynchronous = self.in_operation.load(Ordering::SeqCst);
        let on_ui_thread = unsafe { GetCurrentThreadId() } == self.ui_thread;
        log::debug!("drag-out: GetData(CF_HDROP), async {asynchronous}, UI thread {on_ui_thread}");
        let state = if asynchronous {
            wait_markers(&self.paths, ASYNC_WAIT, |interval| {
                if on_ui_thread {
                    pump(interval)
                } else {
                    std::thread::sleep(interval);
                    true
                }
            })
        } else {
            wait_markers(&self.paths, SYNC_WAIT, |interval| {
                std::thread::sleep(interval);
                true
            })
        };
        match state {
            Markers::Ready => Ok(()),
            Markers::Failed => Err(E_FAIL.into()),
            Markers::Pending => {
                if !asynchronous {
                    self.refused.store(true, Ordering::SeqCst);
                }
                Err(DV_E_FORMATETC.into())
            }
        }
    }
}

fn hglobal_format(format: u16) -> FORMATETC {
    FORMATETC {
        cfFormat: format,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    }
}

/// A `DROPFILES` block followed by the wide, double-NUL-terminated path list.
fn drop_files(paths: &[PathBuf]) -> Vec<u8> {
    let header = std::mem::size_of::<DROPFILES>();
    let block = DROPFILES {
        pFiles: header as u32,
        pt: POINT::default(),
        fNC: false.into(),
        fWide: true.into(),
    };
    let mut bytes = Vec::with_capacity(header + 2 * (paths.len() + 1) * 64);
    // SAFETY: `DROPFILES` is a plain `repr(C)` struct of integers.
    bytes.extend_from_slice(unsafe {
        std::slice::from_raw_parts((&raw const block).cast::<u8>(), header)
    });
    for path in paths {
        for unit in path.as_os_str().encode_wide().chain([0]) {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
    }
    bytes.extend_from_slice(&[0, 0]);
    bytes
}

fn hglobal(bytes: &[u8]) -> Result<STGMEDIUM> {
    unsafe {
        let handle = GlobalAlloc(GMEM_MOVEABLE, bytes.len())?;
        let target = GlobalLock(handle);
        if target.is_null() {
            GlobalFree(Some(handle)).ok();
            return Err(E_OUTOFMEMORY.into());
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), target.cast::<u8>(), bytes.len());
        GlobalUnlock(handle).ok();
        Ok(STGMEDIUM {
            tymed: TYMED_HGLOBAL.0 as u32,
            u: STGMEDIUM_0 { hGlobal: handle },
            pUnkForRelease: ManuallyDrop::new(None),
        })
    }
}

fn is_hglobal(format: &FORMATETC) -> bool {
    format.tymed & TYMED_HGLOBAL.0 as u32 != 0
}

#[allow(non_snake_case)]
impl IDataObject_Impl for DataSource_Impl {
    fn GetData(&self, pformatetcin: *const FORMATETC) -> Result<STGMEDIUM> {
        let format = unsafe { pformatetcin.as_ref() }.ok_or_else(|| Error::from(E_POINTER))?;
        if !is_hglobal(format) {
            return Err(DV_E_TYMED.into());
        }
        if format.cfFormat == CF_HDROP.0 {
            self.wait_for_copies()?;
            return hglobal(&self.hdrop);
        }
        if format.cfFormat == self.preferred_effect {
            return hglobal(&DROPEFFECT_COPY.0.to_le_bytes());
        }
        let key = (format.cfFormat, format.dwAspect, format.lindex);
        let private = self.private.lock().map_err(|_| Error::from(E_UNEXPECTED))?;
        match private.iter().find(|(k, _)| *k == key) {
            Some((_, bytes)) => hglobal(bytes),
            None => Err(DV_E_FORMATETC.into()),
        }
    }

    fn GetDataHere(&self, _: *const FORMATETC, _: *mut STGMEDIUM) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn QueryGetData(&self, pformatetc: *const FORMATETC) -> HRESULT {
        let Some(format) = (unsafe { pformatetc.as_ref() }) else {
            return E_POINTER;
        };
        if !is_hglobal(format) {
            return DV_E_TYMED;
        }
        let key = (format.cfFormat, format.dwAspect, format.lindex);
        let known = format.cfFormat == CF_HDROP.0
            || format.cfFormat == self.preferred_effect
            || self
                .private
                .lock()
                .is_ok_and(|private| private.iter().any(|(k, _)| *k == key));
        if known { S_OK } else { DV_E_FORMATETC }
    }

    fn GetCanonicalFormatEtc(
        &self,
        pformatectin: *const FORMATETC,
        pformatetcout: *mut FORMATETC,
    ) -> HRESULT {
        let (Some(input), Some(output)) = (unsafe { pformatectin.as_ref() }, unsafe {
            pformatetcout.as_mut()
        }) else {
            return E_POINTER;
        };
        *output = *input;
        output.ptd = std::ptr::null_mut();
        DATA_S_SAMEFORMATETC
    }

    /// Keeps the shell's private formats (drag image, drop description) as bytes.
    fn SetData(
        &self,
        pformatetc: *const FORMATETC,
        pmedium: *const STGMEDIUM,
        frelease: BOOL,
    ) -> Result<()> {
        let (Some(format), Some(medium)) =
            (unsafe { pformatetc.as_ref() }, unsafe { pmedium.as_ref() })
        else {
            return Err(E_POINTER.into());
        };
        if medium.tymed != TYMED_HGLOBAL.0 as u32 {
            return Err(DV_E_TYMED.into());
        }
        let bytes = unsafe {
            let handle = medium.u.hGlobal;
            let size = GlobalSize(handle);
            let source = GlobalLock(handle);
            if source.is_null() {
                return Err(E_OUTOFMEMORY.into());
            }
            let bytes = std::slice::from_raw_parts(source.cast::<u8>(), size).to_vec();
            GlobalUnlock(handle).ok();
            bytes
        };
        if frelease.as_bool() {
            unsafe { ReleaseStgMedium(pmedium.cast_mut()) };
        }
        let key = (format.cfFormat, format.dwAspect, format.lindex);
        let mut private = self.private.lock().map_err(|_| Error::from(E_UNEXPECTED))?;
        private.retain(|(k, _)| *k != key);
        private.push((key, bytes));
        Ok(())
    }

    fn EnumFormatEtc(&self, dwdirection: u32) -> Result<IEnumFORMATETC> {
        if dwdirection != DATADIR_GET.0 as u32 {
            return Err(E_NOTIMPL.into());
        }
        unsafe { SHCreateStdEnumFmtEtc(&self.formats()) }
    }

    fn DAdvise(&self, _: *const FORMATETC, _: u32, _: Ref<IAdviseSink>) -> Result<u32> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }

    fn DUnadvise(&self, _: u32) -> Result<()> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }

    fn EnumDAdvise(&self) -> Result<IEnumSTATDATA> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }
}

#[allow(non_snake_case)]
impl IDataObjectAsyncCapability_Impl for DataSource_Impl {
    fn SetAsyncMode(&self, fdoopasync: BOOL) -> Result<()> {
        self.async_mode
            .store(fdoopasync.as_bool(), Ordering::SeqCst);
        Ok(())
    }

    fn GetAsyncMode(&self) -> Result<BOOL> {
        Ok(self.async_mode.load(Ordering::SeqCst).into())
    }

    fn StartOperation(&self, _: Ref<IBindCtx>) -> Result<()> {
        log::debug!("drag-out: StartOperation on thread {}", unsafe {
            GetCurrentThreadId()
        });
        self.started.store(true, Ordering::SeqCst);
        self.in_operation.store(true, Ordering::SeqCst);
        Ok(())
    }

    fn InOperation(&self) -> Result<BOOL> {
        Ok(self.in_operation.load(Ordering::SeqCst).into())
    }

    fn EndOperation(&self, hresult: HRESULT, _: Ref<IBindCtx>, dweffects: u32) -> Result<()> {
        log::debug!("drag-out: EndOperation {hresult:?}, effects {dweffects}");
        self.in_operation.store(false, Ordering::SeqCst);
        Ok(())
    }
}

#[allow(non_snake_case)]
impl IMarshal_Impl for DataSource_Impl {
    fn GetUnmarshalClass(
        &self,
        riid: *const GUID,
        pv: *const core::ffi::c_void,
        dwdestcontext: u32,
        pvdestcontext: *const core::ffi::c_void,
        mshlflags: u32,
    ) -> Result<GUID> {
        unsafe {
            self.marshal()?.GetUnmarshalClass(
                riid,
                Some(pv),
                dwdestcontext,
                Some(pvdestcontext),
                mshlflags,
            )
        }
    }

    fn GetMarshalSizeMax(
        &self,
        riid: *const GUID,
        pv: *const core::ffi::c_void,
        dwdestcontext: u32,
        pvdestcontext: *const core::ffi::c_void,
        mshlflags: u32,
    ) -> Result<u32> {
        unsafe {
            self.marshal()?.GetMarshalSizeMax(
                riid,
                Some(pv),
                dwdestcontext,
                Some(pvdestcontext),
                mshlflags,
            )
        }
    }

    fn MarshalInterface(
        &self,
        pstm: Ref<IStream>,
        riid: *const GUID,
        pv: *const core::ffi::c_void,
        dwdestcontext: u32,
        pvdestcontext: *const core::ffi::c_void,
        mshlflags: u32,
    ) -> Result<()> {
        unsafe {
            self.marshal()?.MarshalInterface(
                pstm.as_ref(),
                riid,
                Some(pv),
                dwdestcontext,
                Some(pvdestcontext),
                mshlflags,
            )
        }
    }

    fn UnmarshalInterface(
        &self,
        pstm: Ref<IStream>,
        riid: *const GUID,
        ppv: *mut *mut core::ffi::c_void,
    ) -> Result<()> {
        unsafe { self.marshal()?.UnmarshalInterface(pstm.as_ref(), riid, ppv) }
    }

    fn ReleaseMarshalData(&self, pstm: Ref<IStream>) -> Result<()> {
        unsafe { self.marshal()?.ReleaseMarshalData(pstm.as_ref()) }
    }

    fn DisconnectObject(&self, dwreserved: u32) -> Result<()> {
        unsafe { self.marshal()?.DisconnectObject(dwreserved) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("gpui-drag-{name}-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn marker_wait() {
        let dir = folder("wait");
        let paths = vec![dir.join("a.txt")];
        assert_eq!(wait_markers(&paths, SYNC_WAIT, |_| true), Markers::Ready);

        std::fs::write(dir.join(PENDING), b"").unwrap();
        let start = Instant::now();
        let state = wait_markers(&paths, Duration::from_millis(120), |interval| {
            std::thread::sleep(interval);
            true
        });
        assert_eq!(state, Markers::Pending);
        assert!(start.elapsed() >= Duration::from_millis(120));
        assert_eq!(
            wait_markers(&paths, ASYNC_WAIT, |_| false),
            Markers::Pending,
            "idle gives up"
        );

        let mut polls = 0;
        let state = wait_markers(&paths, ASYNC_WAIT, |_| {
            polls += 1;
            if polls == 3 {
                std::fs::remove_file(dir.join(PENDING)).unwrap();
            }
            true
        });
        assert_eq!((state, polls), (Markers::Ready, 3));

        std::fs::write(dir.join(PENDING), b"").unwrap();
        std::fs::write(dir.join(FAILED), b"the host disconnected").unwrap();
        assert_eq!(wait_markers(&paths, ASYNC_WAIT, |_| true), Markers::Failed);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn drop_files_block() {
        let bytes = drop_files(&[PathBuf::from(r"C:\t\a"), PathBuf::from(r"C:\t\b")]);
        let header = std::mem::size_of::<DROPFILES>();
        assert_eq!(
            u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize,
            header
        );
        let units: Vec<u16> = bytes[header..]
            .chunks(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        let text: String = String::from_utf16(&units).unwrap();
        assert_eq!(text, "C:\\t\\a\0C:\\t\\b\0\0");
    }
}
