// The guard lives on the DSP thread for its entire lifetime.
#[cfg(target_os = "windows")]
#[link(name = "avrt")]
unsafe extern "system" {
    fn AvSetMmThreadCharacteristicsW(task: *const u16, index: *mut u32) -> *mut std::ffi::c_void;
    fn AvRevertMmThreadCharacteristics(handle: *mut std::ffi::c_void) -> i32;
}
#[cfg(target_os = "windows")]
pub struct Priority(*mut std::ffi::c_void);
#[cfg(target_os = "windows")]
impl Drop for Priority {
    fn drop(&mut self) {
        unsafe {
            AvRevertMmThreadCharacteristics(self.0);
        }
    }
}
#[cfg(target_os = "windows")]
pub fn raise() -> Option<Priority> {
    let name: Vec<_> = "Pro Audio\0".encode_utf16().collect();
    let handle = unsafe { AvSetMmThreadCharacteristicsW(name.as_ptr(), &mut 0) };
    if handle.is_null() {
        None
    } else {
        Some(Priority(handle))
    }
}
#[cfg(target_os = "macos")]
pub fn raise() -> Option<()> {
    unsafe extern "C" {
        fn pthread_set_qos_class_self_np(class: u32, relative_priority: i32) -> i32;
    }
    // QOS_CLASS_USER_INTERACTIVE
    (unsafe { pthread_set_qos_class_self_np(0x21, 0) } == 0).then_some(())
}
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn raise() -> Option<()> {
    None
}
