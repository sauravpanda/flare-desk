//! How much memory this process may still take. Phones end an app that passes
//! its limit without a word, so the on-device engine asks first.

/// Bytes the app can still take before iOS ends it. `None` where the system
/// sets no such limit or doesn't say.
pub fn available() -> Option<u64> {
    #[cfg(target_os = "ios")]
    {
        extern "C" {
            // <os/proc.h>, since iOS 13.
            fn os_proc_available_memory() -> usize;
        }
        // SAFETY: takes nothing and has no side effects. Zero means that the
        // process has no limit, as in the simulator.
        let bytes = unsafe { os_proc_available_memory() } as u64;
        (bytes > 0).then_some(bytes)
    }
    #[cfg(not(target_os = "ios"))]
    None
}

/// The device's memory in bytes, where it decides something: on iPhones and
/// iPads. `None` elsewhere.
pub fn physical() -> Option<u64> {
    #[cfg(target_os = "ios")]
    {
        use objc2::{class, msg_send, runtime::AnyObject};
        // SAFETY: a property without side effects, which any thread may read.
        let bytes: u64 = unsafe {
            let process: *mut AnyObject = msg_send![class!(NSProcessInfo), processInfo];
            msg_send![process, physicalMemory]
        };
        Some(bytes)
    }
    #[cfg(not(target_os = "ios"))]
    None
}

/// Calls `warned` on the main thread each time iOS asks for memory back.
#[cfg(target_os = "ios")]
pub fn on_warning(warned: impl Fn() + 'static) {
    use objc2::{class, msg_send, runtime::AnyObject};
    let block = block2::RcBlock::new(move |_: *mut AnyObject| warned());
    // SAFETY: the notification center copies the block and keeps it, as the app
    // does for as long as it runs. No queue means the thread that posts it,
    // which is the main thread for this notification.
    unsafe {
        let name: *mut AnyObject = msg_send![
            class!(NSString),
            stringWithUTF8String: c"UIApplicationDidReceiveMemoryWarningNotification".as_ptr()
        ];
        let center: *mut AnyObject = msg_send![class!(NSNotificationCenter), defaultCenter];
        let nothing: *mut AnyObject = std::ptr::null_mut();
        let _: *mut AnyObject = msg_send![
            center,
            addObserverForName: name,
            object: nothing,
            queue: nothing,
            usingBlock: &*block
        ];
    }
}

/// Physical footprint, the number that iOS holds against the app's limit: now,
/// and at its highest since the app started.
#[cfg(any(test, debug_assertions))]
#[cfg(target_vendor = "apple")]
#[allow(dead_code)]
pub fn footprint() -> Option<(u64, u64)> {
    // `task_vm_info` in <mach/task_info.h>, as 64-bit words.
    const TASK_VM_INFO: u32 = 22;
    const WORDS: usize = 42;
    const FOOTPRINT: usize = 18;
    const HIGHEST: usize = 21;
    extern "C" {
        static mach_task_self_: u32;
        fn task_info(task: u32, flavor: u32, out: *mut u64, count: *mut u32) -> i32;
    }
    let mut info = [0u64; WORDS];
    // The count is in 32-bit units, and comes back as what was filled in.
    let mut count = (WORDS * 2) as u32;
    // SAFETY: `info` has room for `count` units, and the kernel writes no more.
    let result = unsafe { task_info(mach_task_self_, TASK_VM_INFO, info.as_mut_ptr(), &mut count) };
    (result == 0 && count as usize == WORDS * 2).then(|| (info[FOOTPRINT], info[HIGHEST]))
}

#[cfg(all(test, target_vendor = "apple"))]
mod tests {
    #[test]
    fn the_footprint_follows_what_the_process_takes() {
        const SIZE: usize = 256 << 20;
        let (before, _) = super::footprint().unwrap();
        let taken = std::hint::black_box(vec![1u8; SIZE]);
        let (now, highest) = super::footprint().unwrap();
        drop(taken);
        // Other tests run at the same time, so only roughly.
        assert!(now > before + (SIZE / 2) as u64, "{before} {now}");
        assert!(highest >= now, "{highest} {now}");
    }
}
