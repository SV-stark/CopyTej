use windows::Win32::Foundation::HINSTANCE;
use windows::core::HRESULT;

// SAFETY: DllMain is called by the OS loader during process/thread attachment.
// It performs no operations and returns true to signal successful load.
#[unsafe(no_mangle)]
#[allow(non_snake_case)]
pub extern "system" fn DllMain(
    _hmodule: HINSTANCE,
    _ul_reason_for_call: u32,
    _lp_reserved: *mut std::ffi::c_void,
) -> bool {
    true
}

// SAFETY: DllGetClassObject is called by Windows COM loader to retrieve class factory.
// It safely returns E_NOINTERFACE without dereferencing parameters.
#[unsafe(no_mangle)]
#[allow(non_snake_case)]
pub extern "system" fn DllGetClassObject(
    _rclsid: *const windows::core::GUID,
    _riid: *const windows::core::GUID,
    _ppv: *mut *mut std::ffi::c_void,
) -> HRESULT {
    HRESULT(-2147467262) // E_NOINTERFACE
}

// SAFETY: DllCanUnloadNow is called by Windows COM runtime to check if DLL can be unloaded.
// It performs no side effects and returns S_FALSE to indicate the DLL should stay loaded.
#[unsafe(no_mangle)]
#[allow(non_snake_case)]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    HRESULT(1) // S_FALSE
}
