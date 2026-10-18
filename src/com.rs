//! COM initialisation for the current thread, undone when the guard drops.

use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};

pub struct Com(bool);

impl Com {
    pub fn mta() -> Com {
        Com(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() })
    }

    pub fn sta() -> Com {
        Com(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok() })
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}
