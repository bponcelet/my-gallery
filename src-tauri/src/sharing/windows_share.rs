//! The Windows share sheet (DataTransferManager) for a desktop window.
//! WhatsApp Desktop, Mail, Nearby sharing… appear as targets.

use std::{cell::RefCell, path::PathBuf};
use windows::{
    core::{factory, Interface, HSTRING},
    ApplicationModel::DataTransfer::{DataRequestedEventArgs, DataTransferManager},
    Foundation::TypedEventHandler,
    Storage::{IStorageItem, StorageFile},
    Win32::{Foundation::HWND, UI::Shell::IDataTransferManagerInterop},
};
use windows_collections::IIterable;

thread_local! {
    /// The window's manager and the handler registered for the last share
    /// (UI thread), removed before the next one.
    static REGISTERED: RefCell<Option<(DataTransferManager, i64)>> = const { RefCell::new(None) };
}

/// Storage items opened on a background thread for the UI thread.
pub struct StorageItems(Vec<IStorageItem>);

// SAFETY: StorageFile objects are agile (they implement IAgileObject), so
// they may be used from any thread.
unsafe impl Send for StorageItems {}

impl StorageItems {
    fn list(&self) -> IIterable<IStorageItem> {
        IIterable::from(self.0.iter().cloned().map(Some).collect::<Vec<_>>())
    }
}

/// Opens the files as storage items (blocking; not on the UI thread).
pub fn load_items(files: &[PathBuf]) -> Result<StorageItems, String> {
    files
        .iter()
        .map(|path| {
            StorageFile::GetFileFromPathAsync(&HSTRING::from(path.as_os_str()))
                .and_then(|operation| operation.get())
                .and_then(|file| file.cast::<IStorageItem>())
                .map_err(|e| format!("Share {}: {e}", path.display()))
        })
        .collect::<Result<_, _>>()
        .map(StorageItems)
}

/// Shows the share sheet of the window (call on the UI thread).
pub fn show(hwnd: isize, title: &str, items: StorageItems) -> Result<(), String> {
    let error = |e: windows::core::Error| format!("Open share sheet: {e}");
    let interop = factory::<DataTransferManager, IDataTransferManagerInterop>().map_err(error)?;
    let window = HWND(hwnd as *mut core::ffi::c_void);
    let manager: DataTransferManager = unsafe { interop.GetForWindow(window) }.map_err(error)?;

    REGISTERED.with_borrow_mut(|registered| {
        if let Some((previous, token)) = registered.take() {
            let _ = previous.RemoveDataRequested(token);
        }
    });
    let title = HSTRING::from(title);
    let handler = TypedEventHandler::<DataTransferManager, DataRequestedEventArgs>::new(move |_, args| {
        let Some(args) = args.as_ref() else { return Ok(()) };
        let data = args.Request()?.Data()?;
        data.Properties()?.SetTitle(&title)?;
        data.SetStorageItemsReadOnly(&items.list())?;
        Ok(())
    });
    let token = manager.DataRequested(&handler).map_err(error)?;
    REGISTERED.with_borrow_mut(|registered| *registered = Some((manager, token)));
    unsafe { interop.ShowShareUIForWindow(window) }.map_err(error)
}
